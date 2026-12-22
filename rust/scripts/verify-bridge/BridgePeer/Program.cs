// A disposable editor-side peer for the Rust bridge client. It is the server end of the pipe, as Hex
// is, and speaks through the engine's own HorizonBridgeProtocol, PreviewFrameRingReader and
// GameAgentProtocol sources (linked, unchanged). It checks what the Rust client sends and prints one
// line per check, "PEER OK name" or "PEER FAIL name: why", then "PEER DONE" and exits 0 only when no
// check failed. Every wait is bounded and a watchdog ends the process, so it cannot linger.
//
//   BridgePeer --pipe NAME --mode sync|async --scenario session|reconnect|bounds|stall [--limit-s N]
//
// The pipe is local (a name made by the caller, one instance), the ring is read from the file the
// Rust writer names, nothing is sent anywhere else.

using System.Buffers.Binary;
using System.IO.Pipes;
using System.Text;
using System.Text.Json.Nodes;
using Horizon.Engine.Bridge;
using Horizon.Input;

internal static class Program
{
    private static readonly object Gate = new();
    private static int failures;
    private static TimeSpan step = TimeSpan.FromSeconds(20);
    private static string pipeName = "";
    private static bool asyncMode;

    private static void Say(string status, string name, string? detail = null)
    {
        lock (Gate)
        {
            Console.Out.WriteLine(detail is null ? $"PEER {status} {name}" : $"PEER {status} {name}: {detail}");
            Console.Out.Flush();
        }
    }

    private static void Check(string name, bool ok, string? detail = null)
    {
        if (ok)
        {
            Say("OK", name);
        }
        else
        {
            Interlocked.Increment(ref failures);
            Say("FAIL", name, detail ?? "false");
        }
    }

    private sealed class Stuck(string what) : Exception($"timed out waiting for {what}");

    private static async Task<T> Within<T>(Task<T> task, string what)
    {
        try { return await task.WaitAsync(step); }
        catch (TimeoutException) { throw new Stuck(what); }
    }

    private static async Task Within(Task task, string what)
    {
        try { await task.WaitAsync(step); }
        catch (TimeoutException) { throw new Stuck(what); }
    }

    private static NamedPipeServerStream NewServer() =>
        new(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte,
            asyncMode ? PipeOptions.Asynchronous : PipeOptions.None);

    private static async Task<NamedPipeServerStream> Accept()
    {
        var server = NewServer();
        Say("INFO", "listening", $"{(asyncMode ? "asynchronous" : "synchronous")} server");
        await Within(server.WaitForConnectionAsync(), "the game to connect");
        return server;
    }

    private static Task<JsonObject?> Read(Stream stream) =>
        Within(HorizonBridgeProtocol.ReadFrameAsync(stream), "a frame from the game");

    private static Task Write(Stream stream, JsonObject message) =>
        Within(HorizonBridgeProtocol.WriteFrameAsync(stream, message), "a write to the game");

    /// <summary>Frames read and kept until asked for, so the order the game sends in does not matter.</summary>
    private sealed class Inbox(Stream stream)
    {
        private readonly List<JsonObject> kept = [];

        public async Task<JsonObject> Take(string type, Func<JsonObject, bool>? match = null, int limit = 400)
        {
            for (int tries = 0; tries <= limit; tries++)
            {
                int at = kept.FindIndex(m => HorizonBridgeProtocol.TryGetString(m, "type") == type && (match?.Invoke(m) ?? true));
                if (at >= 0)
                {
                    var found = kept[at];
                    kept.RemoveAt(at);
                    return found;
                }
                var next = await Read(stream) ?? throw new EndOfStreamException($"the game closed while the peer waited for '{type}'");
                kept.Add(next);
            }
            throw new Stuck($"a '{type}' frame");
        }
    }

    private static async Task<int> Main(string[] args)
    {
        string scenario = "session";
        for (int i = 0; i + 1 < args.Length; i += 2)
        {
            switch (args[i])
            {
                case "--pipe": pipeName = args[i + 1]; break;
                case "--mode": asyncMode = args[i + 1] == "async"; break;
                case "--scenario": scenario = args[i + 1]; break;
                case "--limit-s": step = TimeSpan.FromSeconds(int.Parse(args[i + 1])); break;
            }
        }
        if (pipeName.Length == 0 || pipeName.Contains('\\') || pipeName.Contains('/'))
        {
            Console.Error.WriteLine("a --pipe name without separators is needed");
            return 64;
        }

        // The whole run is bounded, whatever a step does
        using var watchdog = new Timer(_ =>
        {
            Say("FAIL", "watchdog", "the peer did not finish in time");
            Environment.Exit(3);
        }, null, TimeSpan.FromSeconds(120), Timeout.InfiniteTimeSpan);

        try
        {
            switch (scenario)
            {
                case "session": await Session(); break;
                case "reconnect": await Reconnect(); break;
                case "bounds": await Bounds(); break;
                case "stall": await Stall(); break;
                default: Check("scenario", false, $"unknown scenario {scenario}"); break;
            }
        }
        catch (Exception e)
        {
            Interlocked.Increment(ref failures);
            Say("FAIL", "exception", $"{e.GetType().Name}: {e.Message}");
        }

        Say("DONE", scenario, failures == 0 ? "all checks passed" : $"{failures} failed");
        return failures == 0 ? 0 : 1;
    }

    /* ---- the handshake every scenario starts with ---- */

    private static async Task<JsonObject> Hello(Stream pipe, string label)
    {
        var hello = await Read(pipe) ?? throw new EndOfStreamException("the game closed before it said hello");
        Check($"{label}hello-type", HorizonBridgeProtocol.TryGetString(hello, "type") == "hello", hello.ToJsonString());
        Check($"{label}hello-version", HorizonBridgeProtocol.TryGetInt32(hello, "protocolVersion") == HorizonBridgeProtocol.PROTOCOL_VERSION);
        Check($"{label}hello-scene", HorizonBridgeProtocol.TryGetString(hello, "sceneName") == "InteropScene");
        Check($"{label}hello-size", HorizonBridgeProtocol.TryGetInt32(hello, "width") == 64 && HorizonBridgeProtocol.TryGetInt32(hello, "height") == 32);
        Check($"{label}hello-process", HorizonBridgeProtocol.TryGetString(hello, "processName") == "RustGame" && (HorizonBridgeProtocol.TryGetInt32(hello, "pid") ?? 0) > 0);
        Check($"{label}hello-hdr", HorizonBridgeProtocol.TryGetBool(hello, "hdr", false));
        return hello;
    }

    private static async Task Ack(Stream pipe, int w = 80, int h = 40) =>
        await Write(pipe, HorizonBridgeProtocol.CreateHelloAck(true, w, h, 1.5f, transport: "shared_memory", hdr: false));

    /* ---- session: hello, state, ack, ping, input, bounds, game agent, ring ---- */

    private static async Task Session()
    {
        await using var pipe = await Accept();
        var inbox = new Inbox(pipe);
        await Hello(pipe, "");
        await Ack(pipe);

        var state = await inbox.Take("state");
        Check("state-fields",
            HorizonBridgeProtocol.TryGetString(state, "sceneName") == "InteropScene"
            && HorizonBridgeProtocol.TryGetBool(state, "paused", true) == false
            && HorizonBridgeProtocol.TryGetInt64(state, "sceneGeneration") == 7
            && HorizonBridgeProtocol.TryGetInt32(state, "agentCommandCount") == 2
            && Math.Abs((HorizonBridgeProtocol.TryGetSingle(state, "timeScale") ?? 0f) - 1f) < 1e-6,
            state.ToJsonString());

        // ping and pong, with the id kept
        await Write(pipe, HorizonBridgeProtocol.CreatePing(41));
        var pong = await inbox.Take("pong");
        Check("pong-id", HorizonBridgeProtocol.TryGetInt64(pong, "id") == 41, pong.ToJsonString());

        // input with modifiers: a snapshot, one without, a pointer, a wheel and text
        var events = new[]
        {
            new InputEvent { Kind = InputEventKind.KeyDown, Key = Key.A, Modifiers = KeyModifiers.Shift | KeyModifiers.Control, HasModifierSnapshot = true, Timestamp = 1_000 },
            new InputEvent { Kind = InputEventKind.KeyDown, Key = Key.B, Modifiers = KeyModifiers.Shift, Timestamp = 2_000 },
            new InputEvent { Kind = InputEventKind.PointerDown, PointerKind = PointerKind.Mouse, Button = MouseButton.Left, Position = new(10.5f, 20.25f), Modifiers = KeyModifiers.Control, Timestamp = 3_000 },
            new InputEvent { Kind = InputEventKind.Scroll, ScrollY = -3f, ScrollX = 0.5f, ScrollPrecise = true, Timestamp = 4_000 },
            new InputEvent { Kind = InputEventKind.Text, Text = "é€", Timestamp = 5_000 },
        };
        await Write(pipe, HorizonBridgeProtocol.CreateInputBatch(events));

        // the largest frame the protocol allows, which the game must read and answer
        var biggest = new JsonObject { ["type"] = "ping", ["id"] = 42L, ["pad"] = "" };
        int fixedBytes = HorizonBridgeProtocol.EncodeFrame(biggest).Length - 4;
        biggest["pad"] = new string('x', HorizonBridgeProtocol.MAX_MESSAGE_BYTES - fixedBytes);
        byte[] frame = HorizonBridgeProtocol.EncodeFrame(biggest);
        Check("max-frame-size", frame.Length - 4 == HorizonBridgeProtocol.MAX_MESSAGE_BYTES, $"payload {frame.Length - 4}");
        await Within(pipe.WriteAsync(frame).AsTask(), "the largest frame to be written");
        await Within(pipe.FlushAsync(), "the flush");
        var pong42 = await inbox.Take("pong", m => HorizonBridgeProtocol.TryGetInt64(m, "id") == 42);
        Check("max-frame-answered", pong42 is not null);

        // what the game sends big: a log of 3.5 MiB, all of it, in order
        var log = await inbox.Take("log");
        string text = HorizonBridgeProtocol.TryGetString(log, "message") ?? "";
        Check("big-log", text.Length == 3_500_000 && text.All(c => c == 'L'), $"length {text.Length}");

        // game agent: the engine's request builder and its own dispatch, against the Rust agent's answers
        var target = new PeerTarget();
        async Task Ask(string name, long requestId, string command, JsonObject input, long? generation, Func<JsonObject, bool> expected)
        {
            var request = GameAgentProtocol.Request(requestId, command, input, generation);
            await Write(pipe, request);
            var reply = await inbox.Take(GameAgentProtocol.ResultType, m => HorizonBridgeProtocol.TryGetInt64(m, "requestId") == requestId);
            Check($"agent-{name}", expected(reply), reply.ToJsonString());
            var local = GameAgentProtocol.Dispatch(target, request, requestId);
            Check($"agent-{name}-same-as-csharp-dispatch", JsonNode.DeepEquals(reply, local), $"rust {reply.ToJsonString()} csharp {local.ToJsonString()}");
        }

        await Ask("echo", 5, "echo", new JsonObject { ["x"] = 1, ["text"] = "é" }, 7, r =>
            HorizonBridgeProtocol.TryGetBool(r, "ok", false)
            && r["result"]?["echo"]?["x"]?.GetValue<int>() == 1
            && r["result"]?["echo"]?["text"]?.GetValue<string>() == "é"
            && HorizonBridgeProtocol.TryGetInt64(r, "generation") == 7);
        await Ask("describe", 6, "describe", new JsonObject(), 7, r =>
            HorizonBridgeProtocol.TryGetBool(r, "ok", false)
            && ((r["commands"] as JsonArray)?.Select(c => c?["name"]?.GetValue<string>()).SequenceEqual(new[] { "echo", "add" }) ?? false));
        await Ask("unknown-command", 7, "nope", new JsonObject(), 7, r =>
            !HorizonBridgeProtocol.TryGetBool(r, "ok", true) && HorizonBridgeProtocol.TryGetString(r, "errorCode") == GameAgentErrorCodes.UnknownCommand);
        await Ask("stale-generation", 8, "add", new JsonObject { ["a"] = 2, ["b"] = 3 }, 6, r =>
            !HorizonBridgeProtocol.TryGetBool(r, "ok", true) && HorizonBridgeProtocol.TryGetString(r, "errorCode") == GameAgentErrorCodes.StaleGeneration);
        await Ask("add", 9, "add", new JsonObject { ["a"] = 2, ["b"] = 3 }, 7, r =>
            HorizonBridgeProtocol.TryGetBool(r, "ok", false) && r["result"]?["sum"]?.GetValue<int>() == 5);
        await Ask("missing-generation", 10, "add", new JsonObject { ["a"] = 2, ["b"] = 3 }, null, r =>
            !HorizonBridgeProtocol.TryGetBool(r, "ok", true) && HorizonBridgeProtocol.TryGetString(r, "errorCode") == GameAgentErrorCodes.MissingGeneration);
        await Ask("invalid-input", 11, "add", new JsonObject { ["a"] = "x", ["b"] = 1 }, 7, r =>
            !HorizonBridgeProtocol.TryGetBool(r, "ok", true) && HorizonBridgeProtocol.TryGetString(r, "errorCode") == GameAgentErrorCodes.InvalidInput);

        // frames through the shared ring: what the game wrote, read by the engine's own reader
        await CheckRingFrame(inbox, 5, 3, seed: 1, label: "ring-1", expectedGeneration: null);
        long firstGeneration = lastGeneration;
        // The ring file is rewritten by the next frame, so the game waits for this ping before it makes one
        await Write(pipe, HorizonBridgeProtocol.CreatePing(100));
        Check("ring-1-released", HorizonBridgeProtocol.TryGetInt64(await inbox.Take("pong", m => HorizonBridgeProtocol.TryGetInt64(m, "id") == 100), "id") == 100);
        await CheckRingFrame(inbox, 8, 4, seed: 2, label: "ring-2", expectedGeneration: null);
        Check("ring-new-generation-on-resize", lastGeneration > firstGeneration, $"{firstGeneration} then {lastGeneration}");

        // the editor may tell the game to stop, and the game says so to its host
        await Write(pipe, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Stop));
        var closed = await Within(Task.Run(async () =>
        {
            // until the game ends the connection, what is left is read and thrown away
            while (await HorizonBridgeProtocol.ReadFrameAsync(pipe) is not null) { }
            return true;
        }), "the game to close the pipe");
        Check("peer-saw-close", closed);
    }

    private static long lastGeneration;

    /// <summary>The scene the Rust client reports (see tests/csharp_interop.rs), as the engine would see it.</summary>
    private sealed class PeerTarget : IBridgeTarget
    {
        private readonly PeerAgent agent = new();
        public string SceneName => "InteropScene";
        public long? SceneGeneration => 7;
        public bool Paused { get; set; }
        public IGameAgent? GameAgent => agent;
    }

    private sealed class PeerAgent : IGameAgent
    {
        public IReadOnlyList<GameAgentCommand> Commands { get; } =
        [
            new("echo", "Gives its input back.", "any object", ReadOnly: true),
            new("add", "Adds two integers.", "a: int, b: int", ReadOnly: false, InputSchema: JsonNode.Parse(
                """{"type":"object","required":["a","b"],"properties":{"a":{"type":"integer"},"b":{"type":"integer"}}}""")!.AsObject()),
        ];

        public JsonObject Execute(string command, JsonObject input) => command switch
        {
            "echo" => new JsonObject { ["echo"] = input.DeepClone() },
            _ => new JsonObject { ["sum"] = input["a"]!.GetValue<int>() + input["b"]!.GetValue<int>() },
        };
    }

    private static byte Expected(int x, int y, int c, int seed) => unchecked((byte)(x * 7 + y * 13 + c * 31 + seed * 61));

    private static async Task CheckRingFrame(Inbox inbox, int w, int h, int seed, string label, long? expectedGeneration)
    {
        var ready = await inbox.Take("frame_ready", m => HorizonBridgeProtocol.TryGetInt32(m, "width") == w && HorizonBridgeProtocol.TryGetInt32(m, "height") == h);
        string mapping = HorizonBridgeProtocol.TryGetString(ready, "mappingName") ?? "";
        int slot = HorizonBridgeProtocol.TryGetInt32(ready, "slot") ?? -1;
        long seq = HorizonBridgeProtocol.TryGetInt64(ready, "seq") ?? -1;
        long generation = HorizonBridgeProtocol.TryGetInt64(ready, "generation") ?? -1;
        int stride = HorizonBridgeProtocol.TryGetInt32(ready, "stride") ?? -1;
        Check($"{label}-notice",
            HorizonBridgeProtocol.TryGetString(ready, "transport") == "shared_memory" && mapping.Length > 0 && Path.IsPathRooted(mapping) && stride == w * 4 && slot >= 0 && seq >= 1,
            ready.ToJsonString());

        using var reader = PreviewFrameRingReader.Open(mapping);
        Check($"{label}-header",
            reader.Width == w && reader.Height == h && reader.Stride == w * 4 && reader.Generation == generation
            && reader.SlotCount >= 2 && reader.SlotSize >= (long)reader.Stride * h && reader.Format == PreviewPixelFormat.Rgba8,
            $"{reader.Width}x{reader.Height} stride {reader.Stride} generation {reader.Generation} slots {reader.SlotCount} slot size {reader.SlotSize}");
        if (expectedGeneration is { } expected)
            Check($"{label}-generation", generation == expected);
        lastGeneration = generation;

        // the pixels, row after row, four bytes each, in the order the notice says
        var bytes = new byte[reader.Stride * reader.Height];
        bool read = reader.TryReadSlot(slot, seq, bytes, out var meta);
        Check($"{label}-read-slot", read && meta.Sequence == seq && meta.Slot == slot && meta.Width == w && meta.Height == h && meta.Stride == stride, read ? meta.ToString() : "not read");
        bool pixels = read;
        string first = "";
        for (int y = 0; y < h && pixels; y++)
        {
            for (int x = 0; x < w && pixels; x++)
            {
                for (int c = 0; c < 4; c++)
                {
                    byte got = bytes[y * reader.Stride + x * 4 + c];
                    if (got != Expected(x, y, c, seed))
                    {
                        pixels = false;
                        first = $"pixel ({x},{y}) channel {c}: got {got}, want {Expected(x, y, c, seed)}";
                        break;
                    }
                }
            }
        }
        Check($"{label}-pixels", pixels, first);

        var latest = new byte[bytes.Length];
        bool gotLatest = reader.TryReadLatest(latest, out var latestMeta);
        Check($"{label}-latest", gotLatest && latestMeta.Sequence >= seq && (latestMeta.Sequence != seq || latest.AsSpan().SequenceEqual(bytes)), gotLatest ? latestMeta.ToString() : "not read");
    }

    /* ---- reconnect: closure seen by the game, a new editor on the same name, the game closing ---- */

    private static async Task Reconnect()
    {
        await using (var first = await Accept())
        {
            var inbox = new Inbox(first);
            await Hello(first, "first-");
            await Ack(first);
            await Write(first, HorizonBridgeProtocol.CreatePing(1));
            Check("first-pong", HorizonBridgeProtocol.TryGetInt64(await inbox.Take("pong"), "id") == 1);
            Say("INFO", "closing-first");
        }

        await using var second = await Accept();
        var inbox2 = new Inbox(second);
        await Hello(second, "second-");
        await Ack(second, 96, 48);
        await Write(second, HorizonBridgeProtocol.CreatePing(2));
        Check("second-pong", HorizonBridgeProtocol.TryGetInt64(await inbox2.Take("pong"), "id") == 2);
        bool eof = await Within(Task.Run(async () =>
        {
            while (await HorizonBridgeProtocol.ReadFrameAsync(second) is not null) { }
            return true;
        }), "the game to close the second connection");
        Check("second-closed-by-game", eof);
    }

    /* ---- bounds: what a game must refuse, and the peer sees it close ---- */

    private static async Task Bounds()
    {
        var cases = new (string Name, Func<Stream, Task> Send)[]
        {
            ("over-the-maximum", async s => await Raw(s, Length(HorizonBridgeProtocol.MAX_MESSAGE_BYTES + 1))),
            ("length-zero", async s => await Raw(s, Length(0))),
            ("not-an-object", async s => await Raw(s, [.. Length(3), .. "[1]"u8.ToArray()])),
            ("not-json", async s => await Raw(s, [.. Length(4), .. "{{{{"u8.ToArray()])),
            ("huge-length", async s => await Raw(s, Length(-1))),
        };
        foreach (var (name, send) in cases)
        {
            await using var pipe = await Accept();
            await Hello(pipe, $"{name}-");
            await Ack(pipe);
            await send(pipe);
            bool closed = await Within(Task.Run(async () =>
            {
                try { while (await HorizonBridgeProtocol.ReadFrameAsync(pipe) is not null) { } }
                catch (IOException) { }
                return true;
            }), $"the game to close after '{name}'");
            Check($"{name}-closed-by-game", closed);
        }

        // a frame cut short by the peer's own end: the game must see the end, not wait
        await using (var pipe = await Accept())
        {
            await Hello(pipe, "cut-");
            await Ack(pipe);
            await Raw(pipe, [.. Length(100), .. new byte[10]]);
            Say("INFO", "cut-frame-sent-and-closing");
        }
    }

    private static byte[] Length(int value)
    {
        var bytes = new byte[4];
        BinaryPrimitives.WriteInt32LittleEndian(bytes, value);
        return bytes;
    }

    private static async Task Raw(Stream pipe, byte[] bytes)
    {
        await Within(pipe.WriteAsync(bytes).AsTask(), "raw bytes to be written");
        await Within(pipe.FlushAsync(), "the flush");
    }

    /* ---- stall: the editor stops reading while the game has output, then reads again ---- */

    private static async Task Stall()
    {
        await using var pipe = await Accept();
        await Hello(pipe, "stall-");
        await Ack(pipe);
        Say("INFO", "not-reading");

        // The game queues output and shuts down while nothing is read. The runner says when to go on.
        string? go = await Within(Console.In.ReadLineAsync(), "the runner to say resume");
        Check("stall-resume-signal", go == "resume", go);

        // Raw bytes: the game's shutdown drops what it had queued, so the last frame may be cut,
        // which is not a fault. What matters is that what the game had begun to write arrives, and
        // that the pipe then ends instead of staying open.
        long bytes = 0;
        bool eof = await Within(Task.Run(async () =>
        {
            var buffer = new byte[64 * 1024];
            while (true)
            {
                int n;
                try { n = await pipe.ReadAsync(buffer); }
                catch (IOException) { return true; }
                if (n == 0) return true;
                bytes += n;
            }
        }), "the end of the pipe after the game shut down");
        Check("stall-pipe-closed-after-reading", eof);
        Check("stall-some-output-arrived", bytes > 0, $"{bytes} bytes");
        Say("INFO", "stall-read", $"{bytes} bytes");
    }
}
