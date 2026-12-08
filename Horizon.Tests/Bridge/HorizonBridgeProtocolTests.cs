using System.Numerics;
using System.Text.Json.Nodes;

using Horizon.Engine.Bridge;
using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Tests.Bridge;

public class HorizonBridgeProtocolTests
{
    [Fact]
    public async Task Framing_round_trips_messages_over_chunked_stream_and_handles_clean_eof()
    {
        var hello = HorizonBridgeProtocol.CreateHello(4242, "HelloGame", "MainScene", 1280, 720);
        var state = HorizonBridgeProtocol.CreateState(paused: true, timeScale: 0.5f, sceneName: "MainScene", muted: true);
        var frameReady = HorizonBridgeProtocol.CreateFrameReady(2, "map_name", 1, 1280, 720, 5120, 99, 4.25, 120.0);
        var log = HorizonBridgeProtocol.CreateLog(LogLevel.Warning, "Heads up");
        var err = HorizonBridgeProtocol.CreateError("Boom", "at Line 1");

        await using var ms = new MemoryStream();
        await HorizonBridgeProtocol.WriteFrameAsync(ms, hello);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, state);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, frameReady);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, log);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, err);
        ms.Position = 0;

        await using var chunked = new TrickleStream(ms, maxChunk: 3);

        JsonObject? rHello = await HorizonBridgeProtocol.ReadFrameAsync(chunked);
        Assert.NotNull(rHello);
        Assert.Equal("hello", HorizonBridgeProtocol.TryGetString(rHello!, "type"));
        Assert.Equal(HorizonBridgeProtocol.PROTOCOL_VERSION, HorizonBridgeProtocol.TryGetInt32(rHello!, "protocolVersion"));
        Assert.Equal(4242, HorizonBridgeProtocol.TryGetInt32(rHello!, "pid"));
        Assert.Equal("HelloGame", HorizonBridgeProtocol.TryGetString(rHello!, "processName"));
        Assert.Equal("MainScene", HorizonBridgeProtocol.TryGetString(rHello!, "sceneName"));
        Assert.Equal(1280, HorizonBridgeProtocol.TryGetInt32(rHello!, "width"));
        Assert.Equal(720, HorizonBridgeProtocol.TryGetInt32(rHello!, "height"));

        JsonObject? rState = await HorizonBridgeProtocol.ReadFrameAsync(chunked);
        Assert.NotNull(rState);
        Assert.Equal("state", HorizonBridgeProtocol.TryGetString(rState!, "type"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(rState!, "paused", false));
        Assert.Equal(0.5f, HorizonBridgeProtocol.TryGetSingle(rState!, "timeScale"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(rState!, "muted", false));

        JsonObject? rFrame = await HorizonBridgeProtocol.ReadFrameAsync(chunked);
        Assert.NotNull(rFrame);
        Assert.Equal("frame_ready", HorizonBridgeProtocol.TryGetString(rFrame!, "type"));
        Assert.Equal(2L, HorizonBridgeProtocol.TryGetInt64(rFrame!, "generation"));
        Assert.Equal("map_name", HorizonBridgeProtocol.TryGetString(rFrame!, "mappingName"));
        Assert.Equal(1, HorizonBridgeProtocol.TryGetInt32(rFrame!, "slot"));
        Assert.Equal(99L, HorizonBridgeProtocol.TryGetInt64(rFrame!, "seq"));

        JsonObject? rLog = await HorizonBridgeProtocol.ReadFrameAsync(chunked);
        Assert.NotNull(rLog);
        Assert.Equal("log", HorizonBridgeProtocol.TryGetString(rLog!, "type"));
        Assert.Equal("warning", HorizonBridgeProtocol.TryGetString(rLog!, "level"));
        Assert.Equal("Heads up", HorizonBridgeProtocol.TryGetString(rLog!, "message"));

        JsonObject? rErr = await HorizonBridgeProtocol.ReadFrameAsync(chunked);
        Assert.NotNull(rErr);
        Assert.Equal("error", HorizonBridgeProtocol.TryGetString(rErr!, "type"));
        Assert.Equal("Boom", HorizonBridgeProtocol.TryGetString(rErr!, "message"));
        Assert.Equal("at Line 1", HorizonBridgeProtocol.TryGetString(rErr!, "stack"));

        Assert.Null(await HorizonBridgeProtocol.ReadFrameAsync(chunked));
    }

    [Fact]
    public async Task ReadFrameAsync_rejects_invalid_frame_lengths()
    {
        byte[] invalidHeader = [0xFF, 0xFF, 0xFF, 0x7F]; // > MAX_MESSAGE_BYTES
        await using var ms = new MemoryStream(invalidHeader);
        await Assert.ThrowsAsync<InvalidDataException>(() => HorizonBridgeProtocol.ReadFrameAsync(ms));

        byte[] zeroHeader = [0, 0, 0, 0];
        await using var msZero = new MemoryStream(zeroHeader);
        await Assert.ThrowsAsync<InvalidDataException>(() => HorizonBridgeProtocol.ReadFrameAsync(msZero));
    }

    [Fact]
    public void Input_events_and_control_actions_round_trip()
    {
        InputEvent[] input =
        [
            new InputEvent
            {
                Kind = InputEventKind.KeyDown,
                Key = Key.Space,
                Modifiers = KeyModifiers.Control | KeyModifiers.Shift,
                HasModifierSnapshot = true,
                Timestamp = 1234
            },
            InputEvent.Typed("hi!"),
            InputEvent.Composition("nih", cursor: 2, length: 1),
            InputEvent.Pointer(InputEventKind.PointerDown, new Vector2(150.5f, 240.25f), PointerKind.Mouse, pointerId: 0, button: MouseButton.Right),
            new InputEvent
            {
                Kind = InputEventKind.Scroll,
                ScrollX = -1.5f,
                ScrollY = 3.0f,
                ScrollPrecise = true,
                ScrollPhase = ScrollPhase.Touching,
                Timestamp = 5678
            }
        ];

        JsonObject batch = HorizonBridgeProtocol.CreateInputBatch(input);
        byte[] encoded = HorizonBridgeProtocol.EncodeFrame(batch);
        Assert.True(encoded.Length > 4);

        var arr = batch["events"] as JsonArray;
        Assert.NotNull(arr);
        Assert.Equal(input.Length, arr!.Count);

        for (int i = 0; i < input.Length; i++)
        {
            Assert.True(HorizonBridgeProtocol.TryDeserializeInputEvent((JsonObject)arr[i]!, out InputEvent decoded, out bool? focus));
            Assert.Null(focus);
            Assert.Equal(input[i].Kind, decoded.Kind);
            Assert.Equal(input[i].Key, decoded.Key);
            Assert.Equal(input[i].Modifiers, decoded.Modifiers);
            Assert.Equal(input[i].HasModifierSnapshot, decoded.HasModifierSnapshot);
            Assert.Equal(input[i].Text, decoded.Text);
            Assert.Equal(input[i].Position, decoded.Position);
            Assert.Equal(input[i].Button, decoded.Button);
            Assert.Equal(input[i].ScrollX, decoded.ScrollX);
            Assert.Equal(input[i].ScrollY, decoded.ScrollY);
            Assert.Equal(input[i].ScrollPrecise, decoded.ScrollPrecise);
            Assert.Equal(input[i].ScrollPhase, decoded.ScrollPhase);
            Assert.Equal(input[i].CompositionCursor, decoded.CompositionCursor);
            Assert.Equal(input[i].CompositionLength, decoded.CompositionLength);
        }

        // Focus event inside an input array
        var focusObj = new JsonObject { ["kind"] = "Focus", ["focused"] = false };
        Assert.True(HorizonBridgeProtocol.TryDeserializeInputEvent(focusObj, out _, out bool? focusOut));
        Assert.False(focusOut);

        foreach (BridgeControlAction action in new[]
        {
            BridgeControlAction.Pause,
            BridgeControlAction.Resume,
            BridgeControlAction.Step,
            BridgeControlAction.TimeScale,
            BridgeControlAction.Mute,
            BridgeControlAction.Stop
        })
        {
            JsonObject ctrl = HorizonBridgeProtocol.CreateControl(action, action == BridgeControlAction.TimeScale ? 0.25 : null);
            Assert.Equal(action, HorizonBridgeProtocol.ParseControlAction(HorizonBridgeProtocol.TryGetString(ctrl, "action")));
        }
    }

    [Fact]
    public async Task Phase3_and_Phase4_protocol_messages_round_trip()
    {
        var getTree = HorizonBridgeProtocol.CreateGetSceneTree(requestId: 10);
        var inspect = HorizonBridgeProtocol.CreateInspectObject(42, ["Settings", "Stats"], requestId: 11);
        var setMember = HorizonBridgeProtocol.CreateSetMember(42, "Level", JsonValue.Create(9), ["Settings", "Stats"], requestId: 12);
        var setEnabled = HorizonBridgeProtocol.CreateSetEntityEnabled(42, false, requestId: 13);
        var getMetrics = HorizonBridgeProtocol.CreateGetMetrics(requestId: 14);
        var getContent = HorizonBridgeProtocol.CreateGetContent(requestId: 15);
        var reloadAsset = HorizonBridgeProtocol.CreateReloadAsset("shaders/post/blur.slang", requestId: 16);
        var diags = new JsonArray
        {
            (JsonNode)new JsonObject
            {
                ["file"] = "shaders/post/blur.slang",
                ["line"] = 12,
                ["column"] = 4,
                ["message"] = "syntax error"
            }
        };
        var reloadResult = HorizonBridgeProtocol.CreateReloadResult("shaders/post/blur.slang", "shader", ok: false, reloadedCount: 0, diagnostics: diags, requestId: 16);

        await using var ms = new MemoryStream();
        await HorizonBridgeProtocol.WriteFrameAsync(ms, getTree);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, inspect);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, setMember);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, setEnabled);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, getMetrics);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, getContent);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, reloadAsset);
        await HorizonBridgeProtocol.WriteFrameAsync(ms, reloadResult);
        ms.Position = 0;

        JsonObject? rTree = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("get_scene_tree", HorizonBridgeProtocol.TryGetString(rTree!, "type"));
        Assert.Equal(10L, HorizonBridgeProtocol.TryGetInt64(rTree!, "requestId"));

        JsonObject? rInspect = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("inspect_object", HorizonBridgeProtocol.TryGetString(rInspect!, "type"));
        Assert.Equal(42L, HorizonBridgeProtocol.TryGetInt64(rInspect!, "id"));
        Assert.Equal(["Settings", "Stats"], HorizonBridgeProtocol.ReadStringArray(rInspect!, "path"));

        JsonObject? rSet = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("set_member", HorizonBridgeProtocol.TryGetString(rSet!, "type"));
        Assert.Equal("Level", HorizonBridgeProtocol.TryGetString(rSet!, "member"));
        Assert.Equal(9, rSet!["value"]!.GetValue<int>());

        JsonObject? rEn = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("set_entity_enabled", HorizonBridgeProtocol.TryGetString(rEn!, "type"));
        Assert.False(HorizonBridgeProtocol.TryGetBool(rEn!, "enabled", true));

        JsonObject? rMetrics = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("get_metrics", HorizonBridgeProtocol.TryGetString(rMetrics!, "type"));

        JsonObject? rContent = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("get_content", HorizonBridgeProtocol.TryGetString(rContent!, "type"));

        JsonObject? rReload = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("reload_asset", HorizonBridgeProtocol.TryGetString(rReload!, "type"));
        Assert.Equal("shaders/post/blur.slang", HorizonBridgeProtocol.TryGetString(rReload!, "path"));

        JsonObject? rReloadRes = await HorizonBridgeProtocol.ReadFrameAsync(ms);
        Assert.Equal("reload_result", HorizonBridgeProtocol.TryGetString(rReloadRes!, "type"));
        Assert.False(HorizonBridgeProtocol.TryGetBool(rReloadRes!, "ok", true));
        Assert.Single((rReloadRes!["diagnostics"] as JsonArray)!);
    }

    private sealed class TrickleStream(Stream inner, int maxChunk) : Stream
    {
        public override bool CanRead => inner.CanRead;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => inner.Length;
        public override long Position { get => inner.Position; set => throw new NotSupportedException(); }

        public override int Read(byte[] buffer, int offset, int count) =>
            inner.Read(buffer, offset, Math.Min(count, maxChunk));

        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default) =>
            inner.ReadAsync(buffer[..Math.Min(buffer.Length, maxChunk)], cancellationToken);

        public override void Flush() => inner.Flush();
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    }
}
