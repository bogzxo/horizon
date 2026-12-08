using System.Buffers;
using System.Buffers.Binary;
using System.Diagnostics;
using System.IO.Pipes;
using System.Net.Sockets;
using System.Reflection;
using System.Reflection.Metadata;
using System.Text.Json;
using System.Text.Json.Nodes;

/// <summary>
/// Universal .NET 11 startup hook (<c>DOTNET_STARTUP_HOOKS</c>) that listens for Roslyn EnC metadata/IL/PDB deltas
/// over <c>HEX_HOT_RELOAD_PIPE</c> (named pipe on Windows, Unix domain socket or named pipe on macOS/Linux) and
/// applies them live via <see cref="MetadataUpdater.ApplyUpdate"/> + <see cref="MetadataUpdateHandlerAttribute"/>.
/// </summary>
internal static class StartupHook
{
    public const string PIPE_ENVIRONMENT_VARIABLE = "HEX_HOT_RELOAD_PIPE";
    public const string WAIT_FOR_DEBUGGER_ENVIRONMENT_VARIABLE = "HEX_WAIT_FOR_DEBUGGER";
    private const int MAX_MESSAGE_BYTES = 16 * 1024 * 1024;
    private const double STARTUP_DEBUGGER_WAIT_MS = 8000.0;
    private const double APPLY_DETACH_WAIT_MS = 600.0;

    private static int started;
    private static long generation;

    public static void Initialize()
    {
        string? endpoint = Environment.GetEnvironmentVariable(PIPE_ENVIRONMENT_VARIABLE);
        if (string.IsNullOrWhiteSpace(endpoint))
            return;

        if (Interlocked.Exchange(ref started, 1) != 0)
            return;

        string targetEndpoint = endpoint.Trim();
        bool waitForDebugger = string.Equals(
            Environment.GetEnvironmentVariable(WAIT_FOR_DEBUGGER_ENVIRONMENT_VARIABLE),
            "1",
            StringComparison.Ordinal);

        TaskCompletionSource? helloSentTcs = waitForDebugger
            ? new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously)
            : null;
        TaskCompletionSource? continueStartupTcs = waitForDebugger
            ? new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously)
            : null;

        var thread = new Thread(() => RunLoop(targetEndpoint, helloSentTcs, continueStartupTcs))
        {
            Name = "HexHotReloadHook",
            IsBackground = true
        };
        thread.Start();

        if (waitForDebugger)
            WaitForDebuggerOrContinue(helloSentTcs!, continueStartupTcs!);
    }

    private static void WaitForDebuggerOrContinue(TaskCompletionSource helloSentTcs, TaskCompletionSource continueStartupTcs)
    {
        // Wait for the initial pipe connection + hook_hello handshake before starting the 8s attach/continue window.
        try
        {
            helloSentTcs.Task.Wait((int)STARTUP_DEBUGGER_WAIT_MS);
        }
        catch
        {
            return;
        }

        if (!helloSentTcs.Task.IsCompleted)
            return;

        long waitStart = Stopwatch.GetTimestamp();
        while (!Debugger.IsAttached && !continueStartupTcs.Task.IsCompleted && ElapsedMs(waitStart) < STARTUP_DEBUGGER_WAIT_MS)
        {
            try
            {
                if (continueStartupTcs.Task.Wait(10))
                    break;
            }
            catch
            {
                break;
            }
        }
    }

    private static void RunLoop(
        string endpoint,
        TaskCompletionSource? helloSentTcs = null,
        TaskCompletionSource? continueStartupTcs = null)
    {
        using var cts = new CancellationTokenSource();
        AppDomain.CurrentDomain.ProcessExit += (_, _) =>
        {
            try { cts.Cancel(); } catch { }
        };

        while (!cts.IsCancellationRequested)
        {
            try
            {
                using Stream stream = ConnectTransport(endpoint, cts.Token);
                WriteFrame(stream, CreateHookHello());
                helloSentTcs?.TrySetResult();
                ServeStream(stream, cts.Token, continueStartupTcs is null ? null : () => continueStartupTcs.TrySetResult());
                break;
            }
            catch (OperationCanceledException)
            {
                break;
            }
            catch
            {
                if (cts.IsCancellationRequested)
                    break;
                Thread.Sleep(150);
            }
        }
    }

    private static JsonObject CreateHookHello() => new()
    {
        ["type"] = "hook_hello",
        ["pid"] = Environment.ProcessId
    };

    internal static void ServeStream(Stream stream, CancellationToken ct, Action? onContinueStartup = null)
    {
        while (!ct.IsCancellationRequested)
        {
            JsonObject? msg = ReadFrame(stream, ct);
            if (msg is null)
                break;

            string? type = TryGetString(msg, "type");
            long? requestId = TryGetInt64(msg, "requestId");

            if (string.Equals(type, "continue_startup", StringComparison.OrdinalIgnoreCase))
            {
                onContinueStartup?.Invoke();
                continue;
            }

            if (string.Equals(type, "ping", StringComparison.OrdinalIgnoreCase))
            {
                var pong = new JsonObject { ["type"] = "pong" };
                if (requestId.HasValue) pong["requestId"] = requestId.Value;
                WriteFrame(stream, pong);
                continue;
            }

            if (string.Equals(type, "apply_delta", StringComparison.OrdinalIgnoreCase))
            {
                JsonObject result = ApplyDeltaMessage(msg, requestId);
                WriteFrame(stream, result);
            }
        }
    }

    internal static JsonObject ApplyDeltaMessage(JsonObject msg, long? requestId)
    {
        long start = Stopwatch.GetTimestamp();
        try
        {
            if (!MetadataUpdater.IsSupported)
                return CreateDeltaResult(requestId, ok: false, Volatile.Read(ref generation), ElapsedMs(start), "MetadataUpdater.IsSupported is false (launch with DOTNET_MODIFIABLE_ASSEMBLIES=debug).");

            string? moduleIdStr = TryGetString(msg, "moduleId");
            if (!Guid.TryParse(moduleIdStr, out Guid moduleId))
                return CreateDeltaResult(requestId, ok: false, Volatile.Read(ref generation), ElapsedMs(start), $"Invalid moduleId '{moduleIdStr}'.");

            Assembly? targetAsm = FindAssemblyByModuleId(moduleId);
            if (targetAsm is null && TryGetString(msg, "assemblyName") is { Length: > 0 } asmName)
                targetAsm = FindAssemblyByName(asmName);
            if (targetAsm is null)
                return CreateDeltaResult(requestId, ok: false, Volatile.Read(ref generation), ElapsedMs(start), $"Loaded assembly with ModuleVersionId '{moduleId}' was not found.");

            byte[] metadataDelta = Convert.FromBase64String(TryGetString(msg, "metadataDeltaBase64") ?? string.Empty);
            byte[] ilDelta = Convert.FromBase64String(TryGetString(msg, "ilDeltaBase64") ?? string.Empty);
            byte[] pdbDelta = Convert.FromBase64String(TryGetString(msg, "pdbDeltaBase64") ?? string.Empty);

            // CoreCLR blocks MetadataUpdater.ApplyUpdate while ICorDebug is attached; allow brief detach race to settle.
            if (Debugger.IsAttached)
            {
                long waitStart = Stopwatch.GetTimestamp();
                while (Debugger.IsAttached && ElapsedMs(waitStart) < APPLY_DETACH_WAIT_MS)
                    Thread.Sleep(10);
            }

            MetadataUpdater.ApplyUpdate(targetAsm, metadataDelta, ilDelta, pdbDelta);

            Type[]? updatedTypes = ResolveUpdatedTypes(targetAsm, msg["updatedTypes"] as JsonArray);
            string? handlerErrors = InvokeMetadataUpdateHandlers(updatedTypes);

            long gen = Interlocked.Increment(ref generation);
            return CreateDeltaResult(requestId, ok: true, gen, ElapsedMs(start), handlerErrors);
        }
        catch (Exception ex)
        {
            return CreateDeltaResult(requestId, ok: false, Volatile.Read(ref generation), ElapsedMs(start), ex.Message);
        }
    }

    private static Assembly? FindAssemblyByModuleId(Guid moduleId)
    {
        foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            try
            {
                if (!asm.IsDynamic && asm.ManifestModule.ModuleVersionId == moduleId)
                    return asm;
            }
            catch
            {
                // Ignore dynamic/collectible assembly inspection failures.
            }
        }
        return null;
    }

    private static Assembly? FindAssemblyByName(string assemblyName)
    {
        foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            try
            {
                if (!asm.IsDynamic && string.Equals(asm.GetName().Name, assemblyName, StringComparison.OrdinalIgnoreCase))
                    return asm;
            }
            catch
            {
                // Ignore dynamic/collectible assembly inspection failures.
            }
        }
        return null;
    }

    private static Type[]? ResolveUpdatedTypes(Assembly targetAsm, JsonArray? typeNames)
    {
        if (typeNames is null || typeNames.Count == 0)
            return null;

        var list = new List<Type>(typeNames.Count);
        for (int i = 0; i < typeNames.Count; i++)
        {
            if (typeNames[i] is not JsonValue val || !val.TryGetValue<string>(out string? fullName) || string.IsNullOrWhiteSpace(fullName))
                continue;

            Type? resolved = targetAsm.GetType(fullName, throwOnError: false);
            if (resolved is null)
            {
                foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
                {
                    if (asm.IsDynamic) continue;
                    resolved = asm.GetType(fullName, throwOnError: false);
                    if (resolved is not null) break;
                }
            }

            if (resolved is not null)
                list.Add(resolved);
        }

        return list.Count > 0 ? [.. list] : null;
    }

    private static string? InvokeMetadataUpdateHandlers(Type[]? updatedTypes)
    {
        var handlers = new List<Type>();
        var seen = new HashSet<Type>();

        foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            if (asm.IsDynamic)
                continue;

            try
            {
                foreach (MetadataUpdateHandlerAttribute attr in asm.GetCustomAttributes<MetadataUpdateHandlerAttribute>())
                {
                    if (attr.HandlerType is not null && seen.Add(attr.HandlerType))
                        handlers.Add(attr.HandlerType);
                }
            }
            catch
            {
                // Ignore assemblies whose custom attributes cannot be read.
            }
        }

        List<string>? errors = null;
        object?[] args = [updatedTypes];
        const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;

        for (int i = 0; i < handlers.Count; i++)
        {
            try
            {
                MethodInfo? clear = handlers[i].GetMethod("ClearCache", flags, [typeof(Type[])]);
                clear?.Invoke(null, args);
            }
            catch (Exception ex)
            {
                (errors ??= []).Add($"{handlers[i].Name}.ClearCache: {(ex.InnerException ?? ex).Message}");
            }
        }

        for (int i = 0; i < handlers.Count; i++)
        {
            try
            {
                MethodInfo? update = handlers[i].GetMethod("UpdateApplication", flags, [typeof(Type[])]);
                update?.Invoke(null, args);
            }
            catch (Exception ex)
            {
                (errors ??= []).Add($"{handlers[i].Name}.UpdateApplication: {(ex.InnerException ?? ex).Message}");
            }
        }

        return errors is { Count: > 0 } ? string.Join("; ", errors) : null;
    }

    private static JsonObject CreateDeltaResult(long? requestId, bool ok, long gen, double elapsedMs, string? error)
    {
        var obj = new JsonObject
        {
            ["type"] = "delta_result",
            ["ok"] = ok,
            ["generation"] = gen,
            ["elapsedMs"] = elapsedMs
        };
        if (requestId.HasValue) obj["requestId"] = requestId.Value;
        if (!string.IsNullOrEmpty(error)) obj["error"] = error;
        return obj;
    }

    private static double ElapsedMs(long startTicks) =>
        (Stopwatch.GetTimestamp() - startTicks) * 1000.0 / Stopwatch.Frequency;

    private static Stream ConnectTransport(string endpoint, CancellationToken ct)
    {
        if (IsUnixSocketEndpoint(endpoint, out string socketPath))
        {
            var socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
            try
            {
                socket.ConnectAsync(new UnixDomainSocketEndPoint(socketPath), ct).AsTask().GetAwaiter().GetResult();
                return new NetworkStream(socket, ownsSocket: true);
            }
            catch
            {
                socket.Dispose();
                throw;
            }
        }

        const string winPrefix = @"\\.\pipe\";
        string pipeName = endpoint.StartsWith(winPrefix, StringComparison.OrdinalIgnoreCase)
            ? endpoint[winPrefix.Length..]
            : endpoint;

        var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        try
        {
            pipe.ConnectAsync(1000, ct).GetAwaiter().GetResult();
            return pipe;
        }
        catch
        {
            pipe.Dispose();
            throw;
        }
    }

    private static bool IsUnixSocketEndpoint(string endpoint, out string socketPath)
    {
        if (endpoint.StartsWith("unix:", StringComparison.OrdinalIgnoreCase))
        {
            socketPath = endpoint["unix:".Length..];
            return true;
        }

        if (!OperatingSystem.IsWindows() &&
            (endpoint.StartsWith('/') || endpoint.StartsWith("./", StringComparison.Ordinal) || endpoint.EndsWith(".sock", StringComparison.OrdinalIgnoreCase)))
        {
            socketPath = endpoint;
            return true;
        }

        socketPath = string.Empty;
        return false;
    }

    private static void WriteFrame(Stream stream, JsonObject message)
    {
        var buffer = new ArrayBufferWriter<byte>(256);
        buffer.GetSpan(4);
        buffer.Advance(4);

        using (var writer = new Utf8JsonWriter(buffer))
            message.WriteTo(writer);

        int payloadLength = buffer.WrittenCount - 4;
        byte[] frame = buffer.WrittenSpan.ToArray();
        BinaryPrimitives.WriteInt32LittleEndian(frame.AsSpan(0, 4), payloadLength);
        // Never call synchronous Flush() on NamedPipeClientStream on Windows (FlushFileBuffers blocks until peer reads).
        stream.WriteAsync(frame, 0, frame.Length).GetAwaiter().GetResult();
    }

    private static JsonObject? ReadFrame(Stream stream, CancellationToken ct = default)
    {
        byte[] lenBuf = new byte[4];
        int total = 0;
        while (total < 4)
        {
            int n = stream.ReadAsync(lenBuf, total, 4 - total, ct).GetAwaiter().GetResult();
            if (n == 0)
            {
                if (total == 0) return null;
                throw new EndOfStreamException("Unexpected EOF reading hot reload frame length.");
            }
            total += n;
        }

        int length = BinaryPrimitives.ReadInt32LittleEndian(lenBuf);
        if (length <= 0 || length > MAX_MESSAGE_BYTES)
            throw new InvalidDataException($"Invalid hot reload frame length {length}.");

        byte[] payload = ArrayPool<byte>.Shared.Rent(length);
        try
        {
            stream.ReadExactlyAsync(payload.AsMemory(0, length), ct).AsTask().GetAwaiter().GetResult();
            return JsonNode.Parse(payload.AsSpan(0, length)) as JsonObject
                ?? throw new InvalidDataException("Hot reload frame root JSON must be an object.");
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(payload);
        }
    }

    private static string? TryGetString(JsonObject obj, string property) =>
        obj.TryGetPropertyValue(property, out JsonNode? node) && node is JsonValue v && v.TryGetValue<string>(out string? s) ? s : null;

    private static long? TryGetInt64(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue v)
            return null;
        if (v.TryGetValue<long>(out long l)) return l;
        if (v.TryGetValue<int>(out int i)) return i;
        return null;
    }
}
