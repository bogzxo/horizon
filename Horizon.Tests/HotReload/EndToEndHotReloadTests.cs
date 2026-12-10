using System.Buffers;
using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit.Abstractions;

namespace Horizon.Tests.HotReload;

[Trait("Category", "Integration")]
public class EndToEndHotReloadTests
{
    private readonly ITestOutputHelper output;

    public EndToEndHotReloadTests(ITestOutputHelper output) => this.output = output;
    private const string APP_CSPROJ = """
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net11.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
    <Nullable>enable</Nullable>
    <DebugType>portable</DebugType>
  </PropertyGroup>
</Project>
""";

    private const string PROGRAM_CS = """
using System;
using System.Reflection.Metadata;
using System.Threading;

[assembly: MetadataUpdateHandler(typeof(LiveHotReloadApp.ReloadSpy))]

namespace LiveHotReloadApp;

public static class ReloadSpy
{
    public static void ClearCache(Type[]? updatedTypes) { }

    public static void UpdateApplication(Type[]? updatedTypes)
    {
        Console.WriteLine($"HANDLER_UPDATED={updatedTypes?.Length ?? 0}");
        Console.Out.Flush();
    }
}

internal static class Program
{
    public static int Main(string[] args)
    {
        string? stopFile = args.Length > 0 ? args[0] : null;
        string last = "";
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (sw.Elapsed < TimeSpan.FromSeconds(25))
        {
            if (stopFile is not null && System.IO.File.Exists(stopFile))
                break;

            string current = Worker.Render();
            if (current != last)
            {
                last = current;
                Console.WriteLine($"STATE={current}");
                Console.Out.Flush();
            }

            Thread.Sleep(20);
        }
        return 0;
    }
}
""";

    private const string WORKER_V1 = """
namespace LiveHotReloadApp;

public static class Worker
{
    public static string Render()
    {
        return "v1";
    }
}
""";

    private const string WORKER_V2 = """
namespace LiveHotReloadApp;

public static class Worker
{
    public static string Render()
    {
        return FormatMessage("v2");
    }

    public static string FormatMessage(string tag)
    {
        return $"hot:{tag}";
    }
}
""";

    private const string WORKER_V3 = """
namespace LiveHotReloadApp;

public static class Worker
{
    public static string Render()
    {
        return FormatMessage("v3");
    }

    public static string FormatMessage(string tag)
    {
        return $"hot-reloaded:{tag}";
    }
}
""";

    private const string WORKER_COMPILE_ERROR = """
namespace LiveHotReloadApp;

public static class Worker
{
    public static string Render()
    {
        return undefinedVariable;
    }
}
""";

    private const string WORKER_RUDE_EDIT = """
namespace LiveHotReloadApp;

public static class Worker
{
    public static string Render()
    {
        return "v4";
    }
}
""";

    [Fact]
    public async Task Live_net11_process_receives_multiple_deltas_without_restart_and_reports_compile_and_rude_edits()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"horizon_hr_e2e_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);

        string csprojPath = Path.Combine(tempDir, "LiveHotReloadApp.csproj");
        string programPath = Path.Combine(tempDir, "Program.cs");
        string workerPath = Path.Combine(tempDir, "Worker.cs");
        string stopFile = Path.Combine(tempDir, "stop.flag");

        Process? reloaderProc = null;
        Process? appProc = null;
        NamedPipeServerStream? pipeServer = null;

        try
        {
            await File.WriteAllTextAsync(csprojPath, APP_CSPROJ, Encoding.UTF8);
            await File.WriteAllTextAsync(programPath, PROGRAM_CS, Encoding.UTF8);
            await File.WriteAllTextAsync(workerPath, WORKER_V1, Encoding.UTF8);

            // 1. Build the real target .NET 11 app cleanly
            await RunDotnetBuildAsync(csprojPath);

            string appDll = Path.Combine(tempDir, "bin", "Debug", "net11.0", "LiveHotReloadApp.dll");
            Assert.True(File.Exists(appDll), $"Expected built assembly at '{appDll}'.");

            List<string> sourceFiles = [programPath, workerPath];
            string objDir = Path.Combine(tempDir, "obj", "Debug", "net11.0");
            foreach (string genCs in Directory.GetFiles(objDir, "*.cs", SearchOption.TopDirectoryOnly))
                sourceFiles.Add(genCs);

            // 2. Start named pipe server for Universal Hot Reload Hook
            string pipeName = $"hex-hr-e2e-{Guid.NewGuid().ToString("N")[..8]}";
            pipeServer = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

            // 3. Start the real .NET 11 target process with DOTNET_STARTUP_HOOKS + DOTNET_MODIFIABLE_ASSEMBLIES=debug
            string hookDll = Path.Combine(AppContext.BaseDirectory, "Horizon.HotReload.Hook.dll");
            Assert.True(File.Exists(hookDll), $"Expected hook DLL at '{hookDll}'.");

            var appLines = new ConcurrentQueue<string>();
            appProc = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = "dotnet",
                    Arguments = $"\"{appDll}\" \"{stopFile}\"",
                    WorkingDirectory = tempDir,
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = true,
                }
            };
            appProc.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            appProc.StartInfo.Environment["DOTNET_MODIFIABLE_ASSEMBLIES"] = "debug";
            appProc.StartInfo.Environment["DOTNET_STARTUP_HOOKS"] = hookDll;
            appProc.StartInfo.Environment["HEX_HOT_RELOAD_PIPE"] = pipeName;
            appProc.OutputDataReceived += (_, e) =>
            {
                if (e.Data is not null)
                    appLines.Enqueue(e.Data);
            };
            Assert.True(appProc.Start());
            appProc.BeginOutputReadLine();

            using var connectCts = new CancellationTokenSource(TimeSpan.FromSeconds(15));
            await pipeServer.WaitForConnectionAsync(connectCts.Token);

            // Read initial hook_hello with PID
            JsonObject? hello = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(hello);
            Assert.Equal("hook_hello", hello!["type"]?.GetValue<string>());
            Assert.Equal(appProc.Id, hello["pid"]?.GetValue<int>());

            // Verify ping/pong over pipe
            await WritePipeFrameAsync(pipeServer, new JsonObject { ["type"] = "ping", ["requestId"] = 1 });
            JsonObject? pong = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(pong);
            Assert.Equal("pong", pong!["type"]?.GetValue<string>());

            // Wait for initial v1 output
            await WaitForAppLineAsync(appLines, l => l == "STATE=v1", TimeSpan.FromSeconds(10));

            // 4. Launch out-of-process Horizon.HotReload.Reloader sidecar over stdin/stdout JSONL
            string reloaderDll = Path.Combine(AppContext.BaseDirectory, "Horizon.HotReload.Reloader.dll");
            Assert.True(File.Exists(reloaderDll), $"Expected reloader DLL at '{reloaderDll}'.");

            reloaderProc = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = "dotnet",
                    Arguments = $"\"{reloaderDll}\"",
                    WorkingDirectory = tempDir,
                    UseShellExecute = false,
                    RedirectStandardInput = true,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    StandardInputEncoding = new UTF8Encoding(false),
                    StandardOutputEncoding = new UTF8Encoding(false),
                    CreateNoWindow = true,
                }
            };
            reloaderProc.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            Assert.True(reloaderProc.Start());

            var srcArr = new JsonArray();
            foreach (string sf in sourceFiles)
                srcArr.Add((JsonNode)JsonValue.Create(sf)!);

            JsonObject loadResp = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "load_project",
                ["requestId"] = 1,
                ["assemblyPath"] = appDll,
                ["sourceFiles"] = srcArr
            });
            Assert.True(loadResp["ok"]?.GetValue<bool>() ?? false, loadResp.ToJsonString());
            string moduleId = loadResp["moduleId"]!.GetValue<string>();

            // 5. Delta #1: modify Worker.Render() + add new static helper FormatMessage(string)
            var sw = Stopwatch.StartNew();
            JsonObject delta1 = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "apply_file_edit",
                ["requestId"] = 2,
                ["filePath"] = workerPath,
                ["newText"] = WORKER_V2
            });
            Assert.Equal("delta", delta1["type"]?.GetValue<string>());

            await WritePipeFrameAsync(pipeServer, new JsonObject
            {
                ["type"] = "apply_delta",
                ["requestId"] = 2,
                ["moduleId"] = moduleId,
                ["metadataDeltaBase64"] = delta1["metadataDeltaBase64"]!.GetValue<string>(),
                ["ilDeltaBase64"] = delta1["ilDeltaBase64"]!.GetValue<string>(),
                ["pdbDeltaBase64"] = delta1["pdbDeltaBase64"]!.GetValue<string>(),
                ["updatedTypes"] = delta1["updatedTypes"]?.DeepClone() ?? new JsonArray()
            });

            JsonObject? applyRes1 = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(applyRes1);
            Assert.True(applyRes1!["ok"]?.GetValue<bool>() ?? false, applyRes1.ToJsonString());
            sw.Stop();
            output.WriteLine($"Delta 1 end-to-end (emit+pipe+apply): {sw.Elapsed.TotalMilliseconds:F2} ms (emit={delta1["elapsedMs"]?.GetValue<double>():F2} ms, hookApply={applyRes1["elapsedMs"]?.GetValue<double>():F2} ms)");
            Assert.True(sw.ElapsedMilliseconds < 2000, $"Expected sub-second-class hot reload delta, took {sw.ElapsedMilliseconds}ms.");

            await WaitForAppLineAsync(appLines, l => l.StartsWith("HANDLER_UPDATED=", StringComparison.Ordinal), TimeSpan.FromSeconds(10), appProc);
            await WaitForAppLineAsync(appLines, l => l == "STATE=hot:v2", TimeSpan.FromSeconds(10), appProc);

            // 6. Delta #2: chained second edit on the same already-patched live process!
            JsonObject delta2 = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "apply_file_edit",
                ["requestId"] = 3,
                ["filePath"] = workerPath,
                ["newText"] = WORKER_V3
            });
            Assert.Equal("delta", delta2["type"]?.GetValue<string>());

            await WritePipeFrameAsync(pipeServer, new JsonObject
            {
                ["type"] = "apply_delta",
                ["requestId"] = 3,
                ["moduleId"] = moduleId,
                ["metadataDeltaBase64"] = delta2["metadataDeltaBase64"]!.GetValue<string>(),
                ["ilDeltaBase64"] = delta2["ilDeltaBase64"]!.GetValue<string>(),
                ["pdbDeltaBase64"] = delta2["pdbDeltaBase64"]!.GetValue<string>(),
                ["updatedTypes"] = delta2["updatedTypes"]?.DeepClone() ?? new JsonArray()
            });

            JsonObject? applyRes2 = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(applyRes2);
            Assert.True(applyRes2!["ok"]?.GetValue<bool>() ?? false, applyRes2.ToJsonString());
            Assert.Equal(2L, applyRes2["generation"]?.GetValue<long>());
            output.WriteLine($"Delta 2 emit={delta2["elapsedMs"]?.GetValue<double>():F2} ms, hookApply={applyRes2["elapsedMs"]?.GetValue<double>():F2} ms");

            await WaitForAppLineAsync(appLines, l => l == "STATE=hot-reloaded:v3", TimeSpan.FromSeconds(10), appProc);

            // 7. Compile error keeps baseline clean and returns compile_error
            JsonObject errResp = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "apply_file_edit",
                ["requestId"] = 4,
                ["filePath"] = workerPath,
                ["newText"] = WORKER_COMPILE_ERROR
            });
            Assert.Equal("compile_error", errResp["type"]?.GetValue<string>());
            Assert.NotEmpty((errResp["diagnostics"] as JsonArray)!);

            // 8. Rude edit (signature change) returns rude_edit
            JsonObject rudeResp = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "apply_file_edit",
                ["requestId"] = 5,
                ["filePath"] = workerPath,
                ["newText"] = WORKER_RUDE_EDIT
            });
            Assert.Equal("rude_edit", rudeResp["type"]?.GetValue<string>());

            // Clean shutdown
            JsonObject shutdownResp = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "shutdown",
                ["requestId"] = 6
            });
            Assert.Equal("shutdown_ack", shutdownResp["type"]?.GetValue<string>());

            await File.WriteAllTextAsync(stopFile, "stop", Encoding.UTF8);
        }
        finally
        {
            pipeServer?.Dispose();
            TryTerminate(appProc);
            TryTerminate(reloaderProc);
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }

    private const string SIM_LOOP_PROGRAM_CS = """
using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Threading;

namespace LiveHotReloadSim;

public class BaseScene
{
    public virtual void UpdatePhysics(float dt) { }
}

public sealed class SimCore
{
    public float TimeScale = 1.0f;
    public double SimulatedTime;
    public void Update(float dt) => SimulatedTime += dt * TimeScale;
}

public sealed class MainScene : BaseScene
{
    private readonly ConcurrentQueue<Action> simActions = new();
    private readonly SimCore sim = new();
    private int dummy;

    public float SimulationSpeed
    {
        get => sim.TimeScale;
        set => sim.TimeScale = value;
    }

    public MainScene()
    {
        Action cb = () => { dummy++; };
        cb();
    }

    public void QueueAction() => simActions.Enqueue(() => { dummy++; });

    public override void UpdatePhysics(float dt)
    {
        base.UpdatePhysics(dt);
        while (simActions.TryDequeue(out var action)) action();
        sim.Update(dt);
    }
}

internal static class Program
{
    public static int Main(string[] args)
    {
        string? stopFile = args.Length > 0 ? args[0] : null;
        var scene = new MainScene();
        float lastReported = -1.0f;
        int iter = 0;

        try
        {
            var sw = Stopwatch.StartNew();
            while (sw.Elapsed < TimeSpan.FromSeconds(20))
            {
                if (stopFile is not null && File.Exists(stopFile))
                    break;

                if ((iter++ % 50) == 0)
                    scene.QueueAction();

                scene.UpdatePhysics(0.008f);
                float cur = scene.SimulationSpeed;
                if (MathF.Abs(cur - lastReported) > 1e-4f)
                {
                    lastReported = cur;
                    Console.WriteLine($"SPEED={cur.ToString(System.Globalization.CultureInfo.InvariantCulture)}");
                    Console.Out.Flush();
                }

                Thread.Sleep(2);
            }
            return 0;
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"UNHANDLED:{ex.GetType().FullName}:{ex.Message}\n{ex.StackTrace}");
            Console.Error.Flush();
            return 1;
        }
    }
}
""";

    private const string SIM_LOOP_PROGRAM_EDITED_CS = """
using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Threading;

namespace LiveHotReloadSim;

public class BaseScene
{
    public virtual void UpdatePhysics(float dt) { }
}

public sealed class SimCore
{
    public float TimeScale = 1.0f;
    public double SimulatedTime;
    public void Update(float dt) => SimulatedTime += dt * TimeScale;
}

public sealed class MainScene : BaseScene
{
    private readonly ConcurrentQueue<Action> simActions = new();
    private readonly SimCore sim = new();
    private int dummy;

    public float SimulationSpeed
    {
        get => sim.TimeScale;
        set => sim.TimeScale = value;
    }

    public MainScene()
    {
        Action cb = () => { dummy++; };
        cb();
    }

    public void QueueAction() => simActions.Enqueue(() => { dummy++; });

    public override void UpdatePhysics(float dt)
    {
        base.UpdatePhysics(dt);
        while (simActions.TryDequeue(out var action)) action();
        sim.Update(dt);
        SimulationSpeed = 1.875f;
    }
}

internal static class Program
{
    public static int Main(string[] args)
    {
        string? stopFile = args.Length > 0 ? args[0] : null;
        var scene = new MainScene();
        float lastReported = -1.0f;
        int iter = 0;

        try
        {
            var sw = Stopwatch.StartNew();
            while (sw.Elapsed < TimeSpan.FromSeconds(20))
            {
                if (stopFile is not null && File.Exists(stopFile))
                    break;

                if ((iter++ % 50) == 0)
                    scene.QueueAction();

                scene.UpdatePhysics(0.008f);
                float cur = scene.SimulationSpeed;
                if (MathF.Abs(cur - lastReported) > 1e-4f)
                {
                    lastReported = cur;
                    Console.WriteLine($"SPEED={cur.ToString(System.Globalization.CultureInfo.InvariantCulture)}");
                    Console.Out.Flush();
                }

                Thread.Sleep(2);
            }
            return 0;
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"UNHANDLED:{ex.GetType().FullName}:{ex.Message}\n{ex.StackTrace}");
            Console.Error.Flush();
            return 1;
        }
    }
}
""";

    [Fact]
    public async Task Live_net11_hot_reload_of_active_UpdatePhysics_with_ConcurrentQueue_TryDequeue_executes_without_NRE()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"horizon_hr_nre_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);

        string csprojPath = Path.Combine(tempDir, "LiveHotReloadSim.csproj");
        string programPath = Path.Combine(tempDir, "Program.cs");
        string stopFile = Path.Combine(tempDir, "stop.flag");

        Process? reloaderProc = null;
        Process? appProc = null;
        NamedPipeServerStream? pipeServer = null;

        try
        {
            await File.WriteAllTextAsync(csprojPath, APP_CSPROJ, Encoding.UTF8);
            await File.WriteAllTextAsync(programPath, SIM_LOOP_PROGRAM_CS, Encoding.UTF8);

            await RunDotnetBuildAsync(csprojPath);
            string appDll = Path.Combine(tempDir, "bin", "Debug", "net11.0", "LiveHotReloadSim.dll");
            Assert.True(File.Exists(appDll));

            List<string> sourceFiles = [programPath];
            string objDir = Path.Combine(tempDir, "obj", "Debug", "net11.0");
            foreach (string genCs in Directory.GetFiles(objDir, "*.cs", SearchOption.TopDirectoryOnly))
                sourceFiles.Add(genCs);

            string pipeName = $"hex-hr-nre-{Guid.NewGuid().ToString("N")[..8]}";
            pipeServer = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

            string hookDll = Path.Combine(AppContext.BaseDirectory, "Horizon.HotReload.Hook.dll");
            var appLines = new ConcurrentQueue<string>();
            var appErr = new ConcurrentQueue<string>();

            appProc = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = "dotnet",
                    Arguments = $"\"{appDll}\" \"{stopFile}\"",
                    WorkingDirectory = tempDir,
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = true,
                }
            };
            appProc.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            appProc.StartInfo.Environment["DOTNET_MODIFIABLE_ASSEMBLIES"] = "debug";
            appProc.StartInfo.Environment["DOTNET_STARTUP_HOOKS"] = hookDll;
            appProc.StartInfo.Environment["HEX_HOT_RELOAD_PIPE"] = pipeName;
            appProc.OutputDataReceived += (_, e) => { if (e.Data is not null) appLines.Enqueue(e.Data); };
            appProc.ErrorDataReceived += (_, e) => { if (e.Data is not null) appErr.Enqueue(e.Data); };
            Assert.True(appProc.Start());
            appProc.BeginOutputReadLine();
            appProc.BeginErrorReadLine();

            using var connectCts = new CancellationTokenSource(TimeSpan.FromSeconds(15));
            await pipeServer.WaitForConnectionAsync(connectCts.Token);
            JsonObject? hello = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(hello);
            Assert.Equal("hook_hello", hello!["type"]?.GetValue<string>());

            await WaitForAppLineAsync(appLines, l => l == "SPEED=1", TimeSpan.FromSeconds(10));

            string reloaderDll = Path.Combine(AppContext.BaseDirectory, "Horizon.HotReload.Reloader.dll");
            reloaderProc = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = "dotnet",
                    Arguments = $"\"{reloaderDll}\"",
                    WorkingDirectory = tempDir,
                    UseShellExecute = false,
                    RedirectStandardInput = true,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    StandardInputEncoding = new UTF8Encoding(false),
                    StandardOutputEncoding = new UTF8Encoding(false),
                    CreateNoWindow = true,
                }
            };
            reloaderProc.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            Assert.True(reloaderProc.Start());

            var srcArr = new JsonArray();
            foreach (string sf in sourceFiles)
                srcArr.Add((JsonNode)JsonValue.Create(sf)!);

            JsonObject loadResp = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "load_project",
                ["requestId"] = 1,
                ["assemblyPath"] = appDll,
                ["sourceFiles"] = srcArr
            });
            Assert.True(loadResp["ok"]?.GetValue<bool>() ?? false, loadResp.ToJsonString());
            string moduleId = loadResp["moduleId"]!.GetValue<string>();

            JsonObject delta = await SendReloaderCommandAsync(reloaderProc, new JsonObject
            {
                ["type"] = "apply_file_edit",
                ["requestId"] = 2,
                ["filePath"] = programPath,
                ["newText"] = SIM_LOOP_PROGRAM_EDITED_CS
            });
            Assert.Equal("delta", delta["type"]?.GetValue<string>());

            await WritePipeFrameAsync(pipeServer, new JsonObject
            {
                ["type"] = "apply_delta",
                ["requestId"] = 2,
                ["moduleId"] = moduleId,
                ["metadataDeltaBase64"] = delta["metadataDeltaBase64"]!.GetValue<string>(),
                ["ilDeltaBase64"] = delta["ilDeltaBase64"]!.GetValue<string>(),
                ["pdbDeltaBase64"] = delta["pdbDeltaBase64"]!.GetValue<string>(),
                ["updatedTypes"] = delta["updatedTypes"]?.DeepClone() ?? new JsonArray()
            });

            JsonObject? applyRes = await ReadPipeFrameAsync(pipeServer);
            Assert.NotNull(applyRes);
            Assert.True(applyRes!["ok"]?.GetValue<bool>() ?? false, applyRes.ToJsonString());

            await WaitForAppLineAsync(appLines, l => l == "SPEED=1.875", TimeSpan.FromSeconds(5), appProc, appErr);
            Assert.Empty(appErr);
            Assert.False(appProc.HasExited, "Target process exited prematurely after hot reload.");

            await File.WriteAllTextAsync(stopFile, "stop", Encoding.UTF8);
            await appProc.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(5));
            Assert.Equal(0, appProc.ExitCode);
        }
        finally
        {
            pipeServer?.Dispose();
            TryTerminate(appProc);
            TryTerminate(reloaderProc);
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }

    private static async Task RunDotnetBuildAsync(string csprojPath)
    {
        using var proc = new Process
        {
            StartInfo = new ProcessStartInfo
            {
                FileName = "dotnet",
                Arguments = $"build \"{csprojPath}\" --nologo",
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                CreateNoWindow = true,
            }
        };
        proc.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
        Assert.True(proc.Start());
        string stdout = await proc.StandardOutput.ReadToEndAsync();
        string stderr = await proc.StandardError.ReadToEndAsync();
        await proc.WaitForExitAsync();
        Assert.True(proc.ExitCode == 0, $"dotnet build failed ({proc.ExitCode}):\n{stdout}\n{stderr}");
    }

    private static async Task<JsonObject> SendReloaderCommandAsync(Process proc, JsonObject cmd)
    {
        string json = cmd.ToJsonString(new JsonSerializerOptions { WriteIndented = false });
        await proc.StandardInput.WriteLineAsync(json);
        await proc.StandardInput.FlushAsync();

        string? line = await proc.StandardOutput.ReadLineAsync();
        Assert.False(string.IsNullOrWhiteSpace(line), "Reloader exited or returned empty line.");
        return (JsonNode.Parse(line!) as JsonObject)!;
    }

    private static async Task WaitForAppLineAsync(
        ConcurrentQueue<string> lines,
        Func<string, bool> predicate,
        TimeSpan timeout,
        Process? proc = null,
        ConcurrentQueue<string>? stderr = null)
    {
        var sw = Stopwatch.StartNew();
        var deferred = new List<string>();
        while (sw.Elapsed < timeout)
        {
            while (lines.TryDequeue(out string? line))
            {
                if (predicate(line))
                {
                    foreach (string d in deferred)
                        lines.Enqueue(d);
                    return;
                }
                deferred.Add(line);
            }
            foreach (string d in deferred)
                lines.Enqueue(d);
            deferred.Clear();

            if (proc is { HasExited: true })
            {
                string errText = stderr is not null ? string.Join("\n", stderr) : "";
                Assert.Fail($"Target app exited early with exit code {proc.ExitCode} (0x{proc.ExitCode:X8}) after {sw.Elapsed.TotalMilliseconds:F0}ms.\nStderr:\n{errText}\nStdout:\n{string.Join("\n", lines)}");
            }
            await Task.Delay(20);
        }

        string errOnTimeout = stderr is not null ? string.Join("\n", stderr) : "";
        Assert.Fail($"Timed out waiting for target app stdout predicate after {timeout.TotalSeconds:F1}s.\nStderr:\n{errOnTimeout}\nRemaining stdout:\n{string.Join("\n", lines)}");
    }

    private static async Task WritePipeFrameAsync(Stream stream, JsonObject payload)
    {
        var buffer = new ArrayBufferWriter<byte>(256);
        buffer.GetSpan(4);
        buffer.Advance(4);
        using (var writer = new Utf8JsonWriter(buffer))
            payload.WriteTo(writer);

        int payloadLen = buffer.WrittenCount - 4;
        byte[] frame = buffer.WrittenSpan.ToArray();
        BinaryPrimitives.WriteInt32LittleEndian(frame.AsSpan(0, 4), payloadLen);
        await stream.WriteAsync(frame);
        await stream.FlushAsync();
    }

    private static async Task<JsonObject?> ReadPipeFrameAsync(Stream stream)
    {
        byte[] lenBuf = new byte[4];
        int read = 0;
        while (read < 4)
        {
            int n = await stream.ReadAsync(lenBuf.AsMemory(read, 4 - read));
            if (n == 0)
                return null;
            read += n;
        }

        int len = BinaryPrimitives.ReadInt32LittleEndian(lenBuf);
        byte[] payload = new byte[len];
        await stream.ReadExactlyAsync(payload);
        return JsonNode.Parse(payload) as JsonObject;
    }

    private static void TryTerminate(Process? proc)
    {
        if (proc is null)
            return;

        try
        {
            if (!proc.HasExited)
                proc.Kill(entireProcessTree: true);
        }
        catch { }

        proc.Dispose();
    }
}
