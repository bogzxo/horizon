using System.IO.Pipes;
using System.Numerics;
using System.Text.Json.Nodes;

#if DEBUG
using Horizon.Engine.Debugging;
#endif
using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Engine.Bridge;
using Horizon.Input;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Tests.Bridge;

[Trait("Category", "Integration")]
public class HorizonBridgeAgentTests
{
    [Fact]
    public async Task Agent_completes_handshake_handles_controls_input_logs_and_streams_frames_over_named_pipe()
    {
        string pipeName = $"horizon_bridge_test_{Guid.NewGuid().ToString("N")[..8]}";
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        var request = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(640, 360) },
            ApplicationBehaviour.None,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(request);
        var holder = new Holder();
        using var window = holder.AddComponent(new WindowManager(request.Window, host));
        using var input = holder.AddComponent(new InputManager { ReadsGamepads = false });
        host.Initialize();
        input.Initialize();
        input.Enabled = true;

        var target = new FakeBridgeTarget();
        using var agent = new HorizonBridgeAgent(target, host, pipeName);

        Task acceptTask = server.WaitForConnectionAsync();
        agent.Start();
        await acceptTask.WaitAsync(TimeSpan.FromSeconds(5));
        await agent.ConnectedTask.WaitAsync(TimeSpan.FromSeconds(5));

        // 1. Verify outbound hello + initial state from game
        JsonObject? hello = await ReadUntilTypeAsync(server, "hello");
        Assert.NotNull(hello);
        Assert.Equal(HorizonBridgeProtocol.PROTOCOL_VERSION, HorizonBridgeProtocol.TryGetInt32(hello!, "protocolVersion"));
        Assert.Equal("FakeGame", HorizonBridgeProtocol.TryGetString(hello!, "processName"));
        Assert.Equal("TestScene", HorizonBridgeProtocol.TryGetString(hello!, "sceneName"));
        Assert.Equal(640, HorizonBridgeProtocol.TryGetInt32(hello!, "width"));
        Assert.Equal(360, HorizonBridgeProtocol.TryGetInt32(hello!, "height"));

        // 2. Send hello_ack with updated preview dimensions
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateHelloAck(accepted: true, width: 320, height: 180, scale: 1.0f));
        await agent.HandshakeTask.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(agent.IsHandshakeAccepted);
        host.DrainPending();
        Assert.Equal(new SurfaceSize(320, 180), host.Surface.PixelSize);

        // 3. Control commands: pause, step, time_scale, mute, resume
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Pause));
        JsonObject? pausedState = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "state" && HorizonBridgeProtocol.TryGetBool(obj, "paused", false));
        Assert.NotNull(pausedState);
        Assert.True(target.Paused);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Step));
        await WaitUntilAsync(() => target.Steps == 1);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.TimeScale, numericValue: 0.25));
        JsonObject? scaledState = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "state" &&
            MathF.Abs((HorizonBridgeProtocol.TryGetSingle(obj, "timeScale") ?? 0f) - 0.25f) < 0.001f);
        Assert.NotNull(scaledState);
        Assert.Equal(0.25f, target.TimeScale);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Mute, boolValue: true));
        await WaitUntilAsync(() => target.Muted);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Resume));
        await WaitUntilAsync(() => !target.Paused);

        // 4. Input injection over pipe
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateInputBatch([
            InputEvent.KeyChange(Key.Space, true),
            InputEvent.Pointer(InputEventKind.PointerMove, new Vector2(44, 55))
        ]));
        await WaitUntilAsync(() =>
        {
            host.DrainPending();
            input.UpdateState(0.016f);
            return input.Keyboard.IsDown(Key.Space) && input.Mouse.Position == new Vector2(44, 55);
        });

        // 5. Log forwarding
        string uniqueLog = $"[BridgeTest] log-{Guid.NewGuid():N}";
        Log.Warning(uniqueLog);
        JsonObject? forwardedLog = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "log" &&
            HorizonBridgeProtocol.TryGetString(obj, "message") == uniqueLog);
        Assert.NotNull(forwardedLog);
        Assert.Equal("warning", HorizonBridgeProtocol.TryGetString(forwardedLog!, "level"));

        // 6. Frame completion -> PreviewFrameRing + frame_ready -> shared memory readback
        const int fw = 16, fh = 8;
        byte[] rgba = new byte[fw * fh * 4];
        for (int i = 0; i < rgba.Length; i += 4)
        {
            rgba[i] = 0x11;
            rgba[i + 1] = 0x22;
            rgba[i + 2] = 0x33;
            rgba[i + 3] = 0xFF;
        }

        ((IPlatformOffscreenSurface)host.Surface).OnFrameCompleted(fw, fh, rgba);
        JsonObject? frameMsg = await ReadUntilTypeAsync(server, "frame_ready");
        Assert.NotNull(frameMsg);
        string mappingName = HorizonBridgeProtocol.TryGetString(frameMsg!, "mappingName")!;
        int slot = HorizonBridgeProtocol.TryGetInt32(frameMsg!, "slot")!.Value;
        long seq = HorizonBridgeProtocol.TryGetInt64(frameMsg!, "seq")!.Value;
        Assert.Equal(fw, HorizonBridgeProtocol.TryGetInt32(frameMsg!, "width"));
        Assert.Equal(fh, HorizonBridgeProtocol.TryGetInt32(frameMsg!, "height"));

        using (var reader = PreviewFrameRingReader.Open(mappingName))
        {
            byte[] readBack = new byte[rgba.Length];
            Assert.True(reader.TryReadSlot(slot, seq, readBack, out _));
            Assert.Equal(rgba, readBack);
        }

        // 7. Ping / Pong
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreatePing(77));
        JsonObject? pong = await ReadUntilTypeAsync(server, "pong");
        Assert.NotNull(pong);
        Assert.Equal(77L, HorizonBridgeProtocol.TryGetInt64(pong!, "id"));

#if DEBUG
        // 8. Phase 3 & 4: get_scene_tree, inspect_object, set_member, set_entity_enabled, get_metrics, get_content
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateGetSceneTree(requestId: 101));
        JsonObject? treeMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "scene_tree" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 101);
        Assert.NotNull(treeMsg);
        var rootNode = treeMsg!["root"] as JsonObject;
        Assert.NotNull(rootNode);
        long rootId = HorizonBridgeProtocol.TryGetInt64(rootNode!, "id")!.Value;

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateInspectObject(rootId, requestId: 102));
        JsonObject? inspectedMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "object_inspected" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 102);
        Assert.NotNull(inspectedMsg);
        Assert.True(HorizonBridgeProtocol.TryGetBool(inspectedMsg!, "found", false));

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateSetMember(rootId, "CustomValue", JsonValue.Create(99.5f), requestId: 103));
        JsonObject? memberSetMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "member_set" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 103);
        Assert.NotNull(memberSetMsg);
        Assert.True(HorizonBridgeProtocol.TryGetBool(memberSetMsg!, "ok", false));
        Assert.Equal(99.5f, target.RootEntity.CustomValue);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateSetEntityEnabled(rootId, false, requestId: 104));
        JsonObject? enabledMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "entity_enabled" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 104);
        Assert.NotNull(enabledMsg);
        Assert.False(target.RootEntity.Enabled);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateGetMetrics(requestId: 105));
        JsonObject? metricsMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "metrics" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 105);
        Assert.NotNull(metricsMsg);

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateGetContent(requestId: 106));
        JsonObject? contentMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "content" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 106);
        Assert.NotNull(contentMsg);
#endif

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateReloadAsset("Assets/ui/menu.hor", requestId: 107));
        JsonObject? reloadMsg = await ReadUntilAsync(server, obj =>
            HorizonBridgeProtocol.TryGetString(obj, "type") == "reload_result" &&
            HorizonBridgeProtocol.TryGetInt64(obj, "requestId") == 107);
        Assert.NotNull(reloadMsg);
        Assert.True(HorizonBridgeProtocol.TryGetBool(reloadMsg!, "ok", false));
        Assert.Equal("Assets/ui/menu.hor", target.LastReloadedAsset);

        // 9. Stop control + clean disconnect
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateControl(BridgeControlAction.Stop));
        await WaitUntilAsync(() => target.StopRequested);
    }

    private static async Task<JsonObject?> ReadUntilTypeAsync(Stream stream, string expectedType) =>
        await ReadUntilAsync(stream, obj => HorizonBridgeProtocol.TryGetString(obj, "type") == expectedType);

    private static async Task<JsonObject?> ReadUntilAsync(Stream stream, Func<JsonObject, bool> predicate)
    {
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        while (!cts.IsCancellationRequested)
        {
            JsonObject? msg = await HorizonBridgeProtocol.ReadFrameAsync(stream, cts.Token);
            if (msg is null)
                return null;
            if (predicate(msg))
                return msg;
        }
        return null;
    }

    private static async Task WaitUntilAsync(Func<bool> condition)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(5);
        while (!condition())
        {
            if (DateTime.UtcNow > deadline)
                throw new TimeoutException("Condition was not satisfied within timeout.");
            await Task.Delay(10);
        }
    }

    private sealed class Holder : Entity;

    private sealed class SampleRootEntity : Entity
    {
        public float CustomValue { get; set; } = 12.0f;
        public SampleRootEntity() => Name = "SampleRoot";
    }

    private sealed class FakeBridgeTarget : IBridgeTarget
    {
        public SampleRootEntity RootEntity { get; } = new();
#if DEBUG
        public SkylineBridgeService DebuggerService { get; }
        public IBridgeDebugger? Debugger => DebuggerService;
        public FakeBridgeTarget() => DebuggerService = new SkylineBridgeService(RootEntity);
#else
        public IBridgeDebugger? Debugger => null;
#endif
        public string? LastReloadedAsset { get; private set; }

        public string ProcessName => "FakeGame";
        public string SceneName => "TestScene";
        public bool Paused { get; set; }
        public float TimeScale { get; set; } = 1.0f;
        public bool Muted { get; set; }
        public double LastFrameMs => 1.5;
        public int Steps { get; private set; }
        public bool StopRequested { get; private set; }

        public void Step()
        {
            Paused = true;
            Steps++;
        }

        public void RequestStop() => StopRequested = true;

#if DEBUG
        public JsonObject GetSceneTree() => DebuggerService.BuildEntityTree(RootEntity, SceneName);
#endif

        public Task<JsonObject> ReloadAssetAsync(string path, long? requestId, CancellationToken cancellationToken)
        {
            LastReloadedAsset = path;
            return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "layout", ok: true, reloadedCount: 1, requestId: requestId));
        }
    }
}
