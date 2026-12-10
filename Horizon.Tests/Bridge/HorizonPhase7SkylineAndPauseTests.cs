using System.Diagnostics;
using System.Drawing;
using System.IO.Pipes;
using System.Numerics;
using System.Reflection;
using System.Text.Json.Nodes;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Core.Threading;
using Horizon.Engine;
using Horizon.Engine.Bridge;
using Horizon.Engine.Components;
#if DEBUG
using Horizon.Engine.Debugging;
#endif
using Horizon.Graphics;
using Horizon.Logging;
using Horizon.Rendering;
using Horizon.Rendering.Primitives;

namespace Horizon.Tests.Bridge;

[Collection("UI focus restoration")]
[Trait("Category", "Integration")]
public class HorizonPhase7SkylineAndPauseTests
{
    private sealed class TestEntity : Entity
    {
        public TestEntity(string name) => Name = name;
    }

    private sealed class TrackingScene : Scene
    {
        public int StateTicks { get; private set; }
        public int RenderCalls { get; private set; }
        public float LastRenderDt { get; private set; } = -1.0f;

        public override void UpdateState(float dt)
        {
            base.UpdateState(dt);
            StateTicks++;
        }

        public override void Render(float dt)
        {
            base.Render(dt);
            RenderCalls++;
            LastRenderDt = dt;
        }
    }

    private sealed class FakeSimulationHost : ISimulationHost
    {
        public int StateTicks { get; private set; }
        public int PhysicsTicks { get; private set; }
        public float LastStateDt { get; private set; }

        public void BeginTick() { }
        public void EndTick(long tick, long stamp, double time) { }
        public void UpdateState(float dt)
        {
            StateTicks++;
            LastStateDt = dt;
        }
        public void UpdatePhysics(float dt) => PhysicsTicks++;
    }

    private sealed class CapturingDebugSink : IBridgeDebugSink
    {
        public List<(LogLevel Level, string Message)> Logs { get; } = [];
        public List<(long Id, string Name, string TypeName, string Kind)> Selections { get; } = [];
        public List<JsonObject> DebugStates { get; } = [];
        public List<JsonObject> Messages { get; } = [];
        public int StatePushCount { get; private set; }

        public void SendLog(LogLevel level, string message) => Logs.Add((level, message));
        public void SendState() => StatePushCount++;
        public void SendSelectionChanged(long id, string name, string typeName, string kind) =>
            Selections.Add((id, name, typeName, kind));
        public void SendDebugState(JsonObject debugState) => DebugStates.Add(debugState);
        public void SendMessage(JsonObject message) => Messages.Add(message);
    }

    [Fact]
    public void HorizonBridgeProtocol_hello_advertises_debugger_and_debug_messages_roundtrip()
    {
        JsonObject debugHello = HorizonBridgeProtocol.CreateHello(
            100, "MyGame", "Main", 1280, 720, debugger: "skyline");
        Assert.Equal("skyline", HorizonBridgeProtocol.TryGetString(debugHello, "debugger"));

        JsonObject releaseHello = HorizonBridgeProtocol.CreateHello(
            100, "MyGame", "Main", 1280, 720, debugger: "none");
        Assert.Equal("none", HorizonBridgeProtocol.TryGetString(releaseHello, "debugger"));

        JsonObject selChanged = HorizonBridgeProtocol.CreateSelectionChanged(42, "Player", "HeroEntity", "entity");
        Assert.Equal("selection_changed", HorizonBridgeProtocol.TryGetString(selChanged, "type"));
        Assert.Equal(42L, HorizonBridgeProtocol.TryGetInt64(selChanged, "id"));
        Assert.Equal("Player", HorizonBridgeProtocol.TryGetString(selChanged, "name"));
        Assert.Equal("HeroEntity", HorizonBridgeProtocol.TryGetString(selChanged, "objectType"));
        Assert.Equal("entity", HorizonBridgeProtocol.TryGetString(selChanged, "kind"));

        JsonObject dbgState = HorizonBridgeProtocol.CreateDebugState(
            layoutOutlines: true, physicsOutlines: false, performanceOverlayDetail: 2);
        Assert.Equal("debug_state", HorizonBridgeProtocol.TryGetString(dbgState, "type"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(dbgState, "layoutOutlines", false));
        Assert.False(HorizonBridgeProtocol.TryGetBool(dbgState, "physicsOutlines", true));
        Assert.Equal(2, HorizonBridgeProtocol.TryGetInt32(dbgState, "performanceOverlayDetail"));

        JsonObject setOverlay = HorizonBridgeProtocol.CreateSetDebugOverlay("layout_outlines", enabled: true, requestId: 9);
        Assert.Equal("set_debug_overlay", HorizonBridgeProtocol.TryGetString(setOverlay, "type"));
        Assert.Equal("layout_outlines", HorizonBridgeProtocol.TryGetString(setOverlay, "overlay"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(setOverlay, "enabled", false));
        Assert.Equal(9L, HorizonBridgeProtocol.TryGetInt64(setOverlay, "requestId"));

        JsonObject overlayResult = HorizonBridgeProtocol.CreateDebugOverlayResult(
            ok: true, layoutOutlines: true, physicsOutlines: false, performanceOverlayDetail: 1,
            message: "ok", requestId: 9);
        Assert.Equal("debug_overlay_set", HorizonBridgeProtocol.TryGetString(overlayResult, "type"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(overlayResult, "ok", false));
        Assert.True(HorizonBridgeProtocol.TryGetBool(overlayResult, "layoutOutlines", false));
        Assert.Equal(1, HorizonBridgeProtocol.TryGetInt32(overlayResult, "performanceOverlayDetail"));

        JsonObject selectObj = HorizonBridgeProtocol.CreateSelectObject(77, requestId: 12);
        Assert.Equal("select_object", HorizonBridgeProtocol.TryGetString(selectObj, "type"));
        Assert.Equal(77L, HorizonBridgeProtocol.TryGetInt64(selectObj, "id"));
        Assert.Equal(12L, HorizonBridgeProtocol.TryGetInt64(selectObj, "requestId"));
    }

#if DEBUG
    [Fact]
    public void SkylineDebugger_buffers_startup_logs_clears_Shown_on_attach_and_forwards_selection_without_revealing()
    {
        using var skyline = new SkylineDebugger();
        skyline.Shown = true;

        string startupToken = $"[Phase7Log-{Guid.NewGuid():N}]";
        Log.Info(startupToken);

        var sink = new CapturingDebugSink();
        ((IBridgeDebugger)skyline).AttachBridge(sink);

        // Hosting in Hex suppresses Skyline's in-game dock
        Assert.False(skyline.Shown);

        // Startup log buffered before AttachBridge is flushed immediately onto the sink
        Assert.Contains(sink.Logs, entry => entry.Message.Contains(startupToken, StringComparison.Ordinal));

        // Live logs forward directly
        string liveToken = $"[Phase7Live-{Guid.NewGuid():N}]";
        Log.Warning(liveToken);
        Assert.Contains(sink.Logs, entry => entry.Level == LogLevel.Warning && entry.Message.Contains(liveToken, StringComparison.Ordinal));

        // Selecting an object emits selection_changed without forcing Shown = true while bridged
        var entity = new TestEntity("SelectedCrate");
        try
        {
            skyline.Select(entity);
            Assert.False(skyline.Shown);
            Assert.Contains(sink.Selections, sel => sel.Name == "SelectedCrate" && sel.Kind == "entity");

            long entityId = skyline.BridgeService.GetOrAssignId(entity);
            JsonObject selectRes = ((IBridgeDebugger)skyline).SelectObject(entityId);
            Assert.True(HorizonBridgeProtocol.TryGetBool(selectRes, "ok", false));
        }
        finally
        {
            entity.Dispose();
        }
    }

    [Fact]
    public void SkylineDebugger_SetDebugOverlay_toggles_outlines_and_hot_reload_clears_Inspectable_cache()
    {
        using var skyline = new SkylineDebugger();
        var sink = new CapturingDebugSink();
        ((IBridgeDebugger)skyline).AttachBridge(sink);

        JsonObject layoutRes = ((IBridgeDebugger)skyline).SetDebugOverlay("layout_outlines", true, requestId: 5);
        Assert.True(HorizonBridgeProtocol.TryGetBool(layoutRes, "ok", false));
        Assert.True(HorizonBridgeProtocol.TryGetBool(layoutRes, "layoutOutlines", false));
        Assert.Equal(5L, HorizonBridgeProtocol.TryGetInt64(layoutRes, "requestId"));

        JsonObject physicsRes = ((IBridgeDebugger)skyline).SetDebugOverlay("physics_outlines", true, requestId: 6);
        Assert.True(HorizonBridgeProtocol.TryGetBool(physicsRes, "ok", false));
        Assert.True(HorizonBridgeProtocol.TryGetBool(physicsRes, "physicsOutlines", false));
        Assert.Contains("0 physics worlds", HorizonBridgeProtocol.TryGetString(physicsRes, "message")!);

        JsonObject state = ((IBridgeDebugger)skyline).GetDebugState();
        Assert.True(HorizonBridgeProtocol.TryGetBool(state, "layoutOutlines", false));
        Assert.True(HorizonBridgeProtocol.TryGetBool(state, "physicsOutlines", false));

        // Missing PerformanceOverlay cleanly reports ok = false without throwing
        JsonObject missingPerf = ((IBridgeDebugger)skyline).SetDebugOverlay("performance_overlay", true, requestId: 7);
        Assert.False(HorizonBridgeProtocol.TryGetBool(missingPerf, "ok", true));

        // Ensure Inspectable cache warms and responds cleanly to HorizonHotReload.ClearCache
        Assert.NotEmpty(Inspectable.MembersOf(typeof(TestEntity)));
        HorizonHotReload.ClearCache([typeof(TestEntity)]);
        Assert.NotEmpty(Inspectable.MembersOf(typeof(TestEntity)));
    }
#endif

    [Fact]
    public void SimulationLoop_RequestResynchronize_drops_long_pause_catchup_ticks()
    {
        long nowTicks = 0;
        var host = new FakeSimulationHost();
        var loop = new SimulationLoop(120.0, 60.0, host, () => nowTicks);

        // Initial tick establishes 'next' deadline
        loop.Step();
        Assert.Equal(1, host.StateTicks);

        // Simulate 10 seconds elapsing while paused WITHOUT RequestResynchronize -> catches up MAX_CATCH_UP (4) ticks
        nowTicks += Stopwatch.Frequency * 10;
        loop.Step();
        Assert.Equal(5, host.StateTicks);

        // Simulate another 10 seconds elapsing, WITH RequestResynchronize before unpause -> executes only 1 tick
        nowTicks += Stopwatch.Frequency * 10;
        loop.RequestResynchronize();
        loop.Step();
        Assert.Equal(6, host.StateTicks);
        Assert.InRange(host.LastStateDt, 0.008f, 0.009f);
    }

    [Fact]
    public void SceneManager_Paused_freezes_SceneTime_and_RenderDt_then_Step_and_Unpause_behave_cleanly()
    {
        using var manager = new SceneManager();
        var scene = new TrackingScene();
        typeof(SceneManager).GetProperty(nameof(SceneManager.CurrentInstance))!.SetValue(manager, scene);

        // Normal running update & render advances Scene.Time
        manager.TimeScale = 1.0f;
        manager.UpdateState(0.05f);
        manager.Render(0.02f);
        Assert.Equal(1, scene.StateTicks);
        Assert.Equal(0.05, scene.Time, 4);
        Assert.Equal(0.02f, scene.LastRenderDt, 4);

        // Pausing freezes Scene.Time across repeated UpdateState & Render calls and passes dt=0 to Scene.Render
        manager.Paused = true;
        manager.UpdateState(0.50f);
        manager.UpdateState(0.50f);
        manager.Render(0.25f);
        Assert.Equal(1, scene.StateTicks);
        Assert.Equal(0.05, scene.Time, 4);
        Assert.Equal(0.0f, scene.LastRenderDt, 5);

        // Stepping advances exactly one fixed-step (TimeScale-scaled) tick and stays paused
        manager.TimeScale = 2.0f;
        manager.Step();
        manager.UpdateState(0.01f);
        Assert.True(manager.Paused);
        Assert.Equal(2, scene.StateTicks);
        Assert.True(scene.Time > 0.05);

        // Pending step accumulator does NOT leak into unpause catch-up frames
        manager.UpdateState(0.01f);
        double frozenAfterStep = scene.Time;
        Assert.Equal(2, scene.StateTicks);

        // Unpausing clears accumulated step remainders and resumes advancing normally
        manager.TimeScale = 1.0f;
        manager.Paused = false;
        manager.UpdateState(0.01f);
        manager.Render(0.016f);
        Assert.True(scene.Time > frozenAfterStep);
        Assert.Equal(0.016f, scene.LastRenderDt, 4);

        // AdvanceRuntime + TotalTime gating check on GameEngine via WindowManager max render clamp sanity
        MethodInfo? advanceMethod = typeof(GameEngine).GetMethod("AdvanceRuntime", BindingFlags.Instance | BindingFlags.NonPublic);
        Assert.NotNull(advanceMethod);
    }

    [Fact]
    public void ShapeList_CopyTo_snapshots_count_once_without_destination_short_exception()
    {
        var source = new ShapeList();
        var dest = new ShapeList();
        for (int i = 0; i < 128; i++)
            source.Box(new Vector2(i, i), new Vector2(4, 4), 0.0f, Vector4.One);

        source.CopyTo(dest);
        Assert.Equal(128, dest.Count);

        source.Clear();
        for (int i = 0; i < 32; i++)
            source.Box(Vector2.Zero, Vector2.One, 0.0f, Vector4.One);
        source.CopyTo(dest);
        Assert.Equal(32, dest.Count);
    }

    private sealed class InspectableRootScene : Scene
    {
        public InspectableRootScene() => Name = "RootTest";

        [Inspect(0.1f, 32.0f)]
        public float SimulationSpeed { get; set; } = 1.0f;

        [Inspect(Color = true)]
        public Vector4 ClearTint { get; set; } = new(0.1f, 0.2f, 0.3f, 1.0f);

        public bool PauseFlag { get; set; }
    }

    [Fact]
    public void HidlScene_serializes_and_restores_root_scene_Inspect_properties()
    {
        var scene = new InspectableRootScene
        {
            SimulationSpeed = 3.5f,
            ClearTint = new Vector4(0.25f, 0.5f, 0.75f, 1.0f),
            PauseFlag = true
        };
        var child = new TestEntity("Planet");
        scene.AddEntity(child);

        try
        {
            string hidl = HidlScene.Serialize(scene, out int count);
            Assert.Equal(1, count);
            Assert.Contains("SimulationSpeed", hidl);

            HidlSceneSpec spec = HidlScene.Parse(hidl);
            Assert.Equal(3.5f, Assert.IsType<float>(spec.Properties["SimulationSpeed"]), 3);
            Assert.True(Assert.IsType<bool>(spec.Properties["PauseFlag"]));

            var target = new InspectableRootScene();
            try
            {
                HidlScene.ApplyToEntityTree(target, spec);
                Assert.Equal(3.5f, target.SimulationSpeed, 3);
                Assert.Equal(new Vector4(0.25f, 0.5f, 0.75f, 1.0f), target.ClearTint);
                Assert.True(target.PauseFlag);
            }
            finally
            {
                target.Dispose();
            }
        }
        finally
        {
            scene.Dispose();
        }
    }

#if DEBUG
    private sealed class InspectorTestComponent : GameComponent
    {
        [Inspect(0.5f, 10.0f)]
        public float ClampedSpeed = 2.0f;

        [Inspect(Color = true)]
        public Vector4 Tint = new(0.2f, 0.4f, 0.6f, 1.0f);

        public Vector3 Offset = new(1.0f, 2.0f, 3.0f);
        public Color UiColor = Color.FromArgb(255, 10, 20, 30);
        public string? OptionalTag = "initial";

        private string activePreset = "FigureEight";
        public string? QueuedPreset { get; private set; }

        [Inspect]
        public string ActivePreset
        {
            get => activePreset;
            set => QueuedPreset = value; // Deferred application until next simulation step
        }
    }

    [Fact]
    public void SkylineBridgeService_PickEntity_and_Gizmo_unitsPerPixel_work_for_small_world_2D_and_3D_rotation()
    {
        // Small-world 2D camera matching ThreeBody (-2..+2 world units in 1280x720)
        var root = new TestEntity("SmallWorld");
        var cam2D = new Camera2D(new Vector2(4.0f * (1280.0f / 720.0f), 4.0f)) { Position = Vector3.Zero };
        cam2D.Initialize();

        var bodyA = new TestEntity("BodyA");
        bodyA.AddComponent(new TransformComponent2D { Position = new Vector2(-0.8f, 0.0f), Size = new Vector2(0.1f, 0.1f) });
        var bodyB = new TestEntity("BodyB");
        bodyB.AddComponent(new TransformComponent2D { Position = new Vector2(0.8f, 0.0f), Size = new Vector2(0.1f, 0.1f) });
        root.AddEntity(bodyA);
        root.AddEntity(bodyB);
        root.InitializeAll();

        var inspector = new SkylineBridgeService(root);
        try
        {
            // Far corner click (-3.5, +1.8 in world units) MUST miss in pixel-space instead of matching 12-unit floor!
            JsonObject miss = inspector.PickEntity(root, cam2D, 30, 30, 1280, 720, requestId: 1);
            Assert.False(HorizonBridgeProtocol.TryGetBool(miss, "found", true));

            // Click directly over BodyB (world +0.8, 0) hits BodyB specifically
            long bodyBId = inspector.GetOrAssignId(bodyB);
            double bodyBScreenX = 640.0 + (0.8 / (4.0 * (1280.0 / 720.0))) * 1280.0;
            JsonObject hit = inspector.PickEntity(root, cam2D, bodyBScreenX, 360.0, 1280, 720, requestId: 2);
            Assert.True(HorizonBridgeProtocol.TryGetBool(hit, "found", false));
            Assert.Equal("BodyB", HorizonBridgeProtocol.TryGetString(hit, "name"));

            JsonObject gizmo2D = inspector.GetGizmoState(bodyBId, cam2D, 1280, 720, requestId: 3);
            Assert.True(HorizonBridgeProtocol.TryGetBool(gizmo2D, "found", false));
            double expectedUppY = 4.0 / 720.0;
            Assert.Equal(expectedUppY, HorizonBridgeProtocol.TryGetDouble(gizmo2D, "unitsPerPixelY")!.Value, 5);
            Assert.Equal(expectedUppY, HorizonBridgeProtocol.TryGetDouble(gizmo2D, "unitsPerPixelX")!.Value, 5);

            // 3D pitch & roll preservation + Camera3D finite-difference unitsPerPixel
            var cam3D = new Camera3D(16.0f / 9.0f) { Position = new Vector3(0, 0, 10), Up = Vector3.UnitY };
            cam3D.LookAt(Vector3.Zero);
            cam3D.Initialize();
            try
            {
                var meshEnt = new TestEntity("PitchRollObj");
                float pitchRad = float.DegreesToRadians(25.0f);
                float rollRad = float.DegreesToRadians(-15.0f);
                var t3 = meshEnt.AddComponent(new TransformComponent3D
                {
                    Position = Vector3.Zero,
                    Rotation = Quaternion.CreateFromYawPitchRoll(float.DegreesToRadians(30.0f), pitchRad, rollRad),
                    Scale = Vector3.One
                });
                root.AddEntity(meshEnt);
                meshEnt.InitializeAll();
                long meshId = inspector.GetOrAssignId(meshEnt);

                JsonObject gizmo3D = inspector.GetGizmoState(meshId, cam3D, 1280, 720, requestId: 4);
                Assert.True(HorizonBridgeProtocol.TryGetDouble(gizmo3D, "unitsPerPixelX")!.Value > 0.0);
                Assert.True(HorizonBridgeProtocol.TryGetDouble(gizmo3D, "unitsPerPixelX")!.Value < 0.05);

                JsonObject applied = inspector.ApplyGizmoTransform(meshId, null, null, null, rotation: 110.0, null, null, null, requestId: 5);
                Assert.True(HorizonBridgeProtocol.TryGetBool(applied, "ok", false));

                // Re-reading gizmo state returns yaw = 110 while pitch/roll remain preserved
                JsonObject afterRot = inspector.GetGizmoState(meshId, cam3D, 1280, 720, requestId: 6);
                Assert.Equal(110.0, HorizonBridgeProtocol.TryGetDouble(afterRot, "rotation")!.Value, 1);

                Matrix4x4 mat = Matrix4x4.CreateFromQuaternion(t3.Rotation);
                float extractedPitch = MathF.Asin(Math.Clamp(-mat.M32, -1.0f, 1.0f));
                float extractedRoll = MathF.Atan2(mat.M12, mat.M22);
                Assert.Equal(pitchRad, extractedPitch, 2);
                Assert.Equal(rollRad, extractedRoll, 2);
            }
            finally
            {
                cam3D.Dispose();
            }
        }
        finally
        {
            cam2D.Dispose();
            root.Dispose();
        }
    }

    [Fact]
    public void SkylineBridgeService_ApplySetMember_clamps_ranges_parses_colors_partial_vectors_and_distinguishes_missing_vs_dead_ids()
    {
        var root = new TestEntity("Root");
        var comp = root.AddComponent(new InspectorTestComponent());
        var temp = new TestEntity("Ephemeral");
        root.AddEntity(temp);

        var inspector = new SkylineBridgeService(root);
        try
        {
            long compId = inspector.GetOrAssignId(comp);
            long tempId = inspector.GetOrAssignId(temp);

            // Range clamping [0.5, 10.0]
            JsonObject clampedHigh = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.ClampedSpeed), JsonValue.Create(999.0f));
            Assert.True(HorizonBridgeProtocol.TryGetBool(clampedHigh, "ok", false));
            Assert.Equal(10.0f, comp.ClampedSpeed, 3);

            JsonObject clampedLow = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.ClampedSpeed), JsonValue.Create(-5.0f));
            Assert.True(HorizonBridgeProtocol.TryGetBool(clampedLow, "ok", false));
            Assert.Equal(0.5f, comp.ClampedSpeed, 3);

            // Hex string color assignment onto Vector4 and System.Drawing.Color
            JsonObject hexVec = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.Tint), JsonValue.Create("#FF800080"));
            Assert.True(HorizonBridgeProtocol.TryGetBool(hexVec, "ok", false));
            Assert.Equal(1.0f, comp.Tint.X, 2);
            Assert.InRange(comp.Tint.Y, 0.49f, 0.51f);
            Assert.InRange(comp.Tint.W, 0.49f, 0.51f);

            JsonObject rgbaObj = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.Tint), new JsonObject { ["r"] = 0.2f, ["g"] = 0.8f });
            Assert.True(HorizonBridgeProtocol.TryGetBool(rgbaObj, "ok", false));
            Assert.Equal(0.2f, comp.Tint.X, 3);
            Assert.Equal(0.8f, comp.Tint.Y, 3);
            Assert.Equal(0.0f, comp.Tint.Z, 3);

            JsonObject hexCol = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.UiColor), JsonValue.Create("#112233"));
            Assert.True(HorizonBridgeProtocol.TryGetBool(hexCol, "ok", false));
            Assert.Equal((255, 0x11, 0x22, 0x33), (comp.UiColor.A, comp.UiColor.R, comp.UiColor.G, comp.UiColor.B));

            // Partial vector preserves omitted Z
            JsonObject partialV3 = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.Offset), new JsonObject { ["x"] = 42.0f });
            Assert.True(HorizonBridgeProtocol.TryGetBool(partialV3, "ok", false));
            Assert.Equal(new Vector3(42.0f, 2.0f, 3.0f), comp.Offset);

            // Null assignment onto nullable reference type and explicit JSON null
            JsonObject nullRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.OptionalTag), null);
            Assert.True(HorizonBridgeProtocol.TryGetBool(nullRes, "ok", false));
            Assert.Null(comp.OptionalTag);

            JsonObject jsonNullRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.OptionalTag), JsonNode.Parse("null"));
            Assert.True(HorizonBridgeProtocol.TryGetBool(jsonNullRes, "ok", false));
            Assert.Null(comp.OptionalTag);

            JsonObject nonNullableNullRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.ClampedSpeed), JsonNode.Parse("null"));
            Assert.False(HorizonBridgeProtocol.TryGetBool(nonNullableNullRes, "ok", true));

            // 3-element RGB arrays on Vector4 and Color default W/A to 1.0f; over-length arrays are rejected
            JsonObject rgbVecRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.Tint), new JsonArray(0.25f, 0.5f, 0.75f));
            Assert.True(HorizonBridgeProtocol.TryGetBool(rgbVecRes, "ok", false));
            Assert.Equal(new Vector4(0.25f, 0.5f, 0.75f, 1.0f), comp.Tint);

            JsonObject rgbColRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.UiColor), new JsonArray(0.0f, 1.0f, 0.5f));
            Assert.True(HorizonBridgeProtocol.TryGetBool(rgbColRes, "ok", false));
            Assert.Equal(255, comp.UiColor.A);

            JsonObject overLenVecRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.Offset), new JsonArray(1.0f, 2.0f, 3.0f, 4.0f));
            Assert.False(HorizonBridgeProtocol.TryGetBool(overLenVecRes, "ok", true));

            // Numeric 0/1 coercion onto bool (and out-of-range numeric rejection)
            JsonObject boolOneRes = inspector.ApplySetMember(compId, null, nameof(IGameComponent.Enabled), JsonValue.Create(1));
            Assert.True(HorizonBridgeProtocol.TryGetBool(boolOneRes, "ok", false));
            Assert.True(comp.Enabled);
            JsonObject boolZeroRes = inspector.ApplySetMember(compId, null, nameof(IGameComponent.Enabled), JsonValue.Create(0));
            Assert.True(HorizonBridgeProtocol.TryGetBool(boolZeroRes, "ok", false));
            Assert.False(comp.Enabled);
            JsonObject boolInvalidRes = inspector.ApplySetMember(compId, null, nameof(IGameComponent.Enabled), JsonValue.Create(2));
            Assert.False(HorizonBridgeProtocol.TryGetBool(boolInvalidRes, "ok", true));

            // Deferred setter (immediate readback still returns previous value) sets "deferred": true while keeping "ok": true
            JsonObject deferredRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.ActivePreset), JsonValue.Create("Lagrange"));
            Assert.True(HorizonBridgeProtocol.TryGetBool(deferredRes, "ok", false));
            Assert.True(HorizonBridgeProtocol.TryGetBool(deferredRes, "deferred", false));
            Assert.Equal("Lagrange", comp.QueuedPreset);
            Assert.Equal("FigureEight", HorizonBridgeProtocol.TryGetString(deferredRes, "value"));

            // Writing the same current value is NOT flagged as deferred
            JsonObject sameRes = inspector.ApplySetMember(compId, null, nameof(InspectorTestComponent.OptionalTag), null);
            Assert.True(HorizonBridgeProtocol.TryGetBool(sameRes, "ok", false));
            Assert.False(HorizonBridgeProtocol.TryGetBool(sameRes, "deferred", false));

            // Attached component ID becomes dead if parent entity is disposed (even if component itself wasn't IDisposable)
            var childComp = temp.AddComponent(new InspectorTestComponent { Name = "TempComp" });
            long childCompId = inspector.GetOrAssignId(childComp);
            JsonObject childAliveRes = inspector.ApplySetMember(childCompId, null, nameof(InspectorTestComponent.ClampedSpeed), JsonValue.Create(3.0f));
            Assert.True(HorizonBridgeProtocol.TryGetBool(childAliveRes, "ok", false));

            // Never-assigned vs dead/disposed ID distinction
            JsonObject unknownRes = inspector.ApplySetMember(987654321L, null, nameof(InspectorTestComponent.OptionalTag), JsonValue.Create("x"));
            Assert.False(HorizonBridgeProtocol.TryGetBool(unknownRes, "ok", true));
            Assert.Contains("does not exist", HorizonBridgeProtocol.TryGetString(unknownRes, "error")!);

            temp.Dispose();
            JsonObject deadRes = inspector.ApplySetMember(tempId, null, nameof(Entity.Enabled), JsonValue.Create(false));
            Assert.False(HorizonBridgeProtocol.TryGetBool(deadRes, "ok", true));
            Assert.Contains("no longer alive", HorizonBridgeProtocol.TryGetString(deadRes, "error")!);

            JsonObject deadChildCompRes = inspector.ApplySetMember(childCompId, null, nameof(InspectorTestComponent.ClampedSpeed), JsonValue.Create(4.0f));
            Assert.False(HorizonBridgeProtocol.TryGetBool(deadChildCompRes, "ok", true));
            Assert.Contains("no longer alive", HorizonBridgeProtocol.TryGetString(deadChildCompRes, "error")!);
        }
        finally
        {
            root.Dispose();
        }
    }

    [Fact]
    public void GameEngine_AdvanceRuntime_keeps_TotalTime_in_sync_when_stepped_while_paused()
    {
        var engine = (GameEngine)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(GameEngine));
        MethodInfo advanceMethod = typeof(GameEngine).GetMethod("AdvanceRuntime", BindingFlags.Instance | BindingFlags.NonPublic)!;
        MethodInfo clearStepMethod = typeof(GameEngine).GetMethod("ClearPendingStepRenderDt", BindingFlags.Instance | BindingFlags.NonPublic)!;
        FieldInfo pendingField = typeof(GameEngine).GetField("_pendingStepRenderDt", BindingFlags.Instance | BindingFlags.NonPublic)!;

        // Normal unpaused tick advances Runtime only (TotalTime advances on Render thread)
        advanceMethod.Invoke(engine, [0.05f, false]);
        Assert.Equal(0.05, engine.Runtime, 5);
        Assert.Equal(0.0, engine.TotalTime, 5);
        Assert.Equal(0.0f, (float)pendingField.GetValue(engine)!, 5);

        // Stepped tick while paused advances Runtime, TotalTime, and queued camera dt identically
        advanceMethod.Invoke(engine, [0.025f, true]);
        Assert.Equal(0.075, engine.Runtime, 5);
        Assert.Equal(0.025, engine.TotalTime, 5);
        Assert.Equal(0.025f, (float)pendingField.GetValue(engine)!, 5);

        clearStepMethod.Invoke(engine, null);
        Assert.Equal(0.0f, (float)pendingField.GetValue(engine)!, 5);
    }

    private sealed class DualPhysicsRendererScene : Scene
    {
        public override void Initialize()
        {
            Vector2 viewport = Engine.WindowManager.ViewportSize;
            var cam = AddEntity(new Camera2D(viewport / 2.0f));
            ActiveCamera = cam;

            var sceneWorld = AddComponent<Horizon.Physics.PhysicsWorld>();
            var sceneBody = sceneWorld.CreateBody(Horizon.Physics.PhysicsBodySimulationType.Static, Vector2.Zero);
            sceneBody.CreateRectangularFixture(new Vector2(-50, -50), new Vector2(100, 100));

            var canvas = AddEntity(new Renderer2D((uint)viewport.X, (uint)viewport.Y)
            {
                FollowWindow = true,
                ClearColor = new Vector4(0.1f, 0.5f, 0.9f, 1.0f)
            });
            canvas.PostProcessing.Add(new Horizon.Rendering.PostProcessing.CrtEffect { Enabled = true, PixelSize = 2.0f });

            var lit = canvas.AddEntity(new DeferredRenderer2D((uint)viewport.X, (uint)viewport.Y)
            {
                ClearColor = new Vector4(0.1f, 0.5f, 0.9f, 1.0f)
            });

            var holder = canvas.AddEntity<GameObjectPlaceholder>();
            var innerWorld = holder.AddComponent<Horizon.Physics.PhysicsWorld>();
            var innerBody = innerWorld.CreateBody(Horizon.Physics.PhysicsBodySimulationType.Static, Vector2.Zero);
            innerBody.CreateRectangularFixture(new Vector2(-20, -20), new Vector2(40, 40));

            var ui = AddComponent(Horizon.UI.UICompositor.ForScreen());
            var module = ui.CreateModule();
            module.AddComponent(new Horizon.UI.Components.Panel { Size = new Vector2(120, 40), Position = new Vector2(10, 10) });
            base.Initialize();
        }
    }

    private sealed class GameObjectPlaceholder : GameObject;

    [Fact]
    public async Task GameEngine_PhysicsOutlines_on_DualPhysics_Renderer2D_scene_preserves_rendered_frame()
    {
        // The one test here that runs a whole engine and reads back what it drew, which takes a graphics card. GitHub's
        // runners have none: the engine never got as far as saying hello and the test timed out on every one of them
        if (Environment.GetEnvironmentVariable("GITHUB_ACTIONS") == "true")
            return;

        string pipeName = $"horizon_physics_outlines_{Guid.NewGuid().ToString("N")[..8]}";
        string? prevPipe = Environment.GetEnvironmentVariable(HorizonBridgeAgent.ENVIRONMENT_VARIABLE);
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        Environment.SetEnvironmentVariable(HorizonBridgeAgent.ENVIRONMENT_VARIABLE, pipeName);
        GameEngine? engine = null;
        Task? runTask = null;
        try
        {
            var cfg = new GameEngineConfiguration
            {
                WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
                {
                    WindowSize = new Vector2(320, 180),
                    VSync = false,
                    Mode = RunMode.Application
                },
                Gamepads = false
            };

            Task acceptTask = server.WaitForConnectionAsync();
            engine = new GameEngine(cfg);
            runTask = Task.Run(() => engine.Run(new DualPhysicsRendererScene()));

            await acceptTask.WaitAsync(TimeSpan.FromSeconds(15));
            JsonObject? hello = await ReadUntilTypeAsync(server, "hello");
            Assert.NotNull(hello);
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateHelloAck(accepted: true));

            // Capture baseline frame before physics_outlines
            await Task.Delay(150);
            ImagePixels baselineImg = await engine.CapturePixels().WaitAsync(TimeSpan.FromSeconds(10));
            Assert.True(HasNonBlackPixel(baselineImg.Pixels), "Baseline scene itself rendered solid black.");

            // Enable physics_outlines over the bridge
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateSetDebugOverlay("physics_outlines", enabled: true, requestId: 42));
            JsonObject? overlayRes = await ReadUntilTypeAsync(server, "debug_overlay_set");
            Assert.NotNull(overlayRes);
            Assert.True(HorizonBridgeProtocol.TryGetBool(overlayRes!, "ok", false), overlayRes!.ToJsonString());

            // Allow simulation Capture() + render frames with physics_outlines = true, then capture pixels
            await Task.Delay(150);
            ImagePixels outlinedImg = await engine.CapturePixels().WaitAsync(TimeSpan.FromSeconds(10));
            Assert.True(HasNonBlackPixel(outlinedImg.Pixels), "Scene turned SOLID BLACK when physics_outlines was enabled!");

            engine.Exit();
            await runTask.WaitAsync(TimeSpan.FromSeconds(5));
        }
        finally
        {
            Environment.SetEnvironmentVariable(HorizonBridgeAgent.ENVIRONMENT_VARIABLE, prevPipe);
            if (engine is not null)
            {
                try { engine.Exit(); } catch { }
                if (runTask is not null) { try { await runTask.WaitAsync(TimeSpan.FromSeconds(2)); } catch { } }
                engine.Dispose();
            }
        }
    }

    private static bool HasNonBlackPixel(byte[] rgba)
    {
        for (int i = 0; i + 3 < rgba.Length; i += 4)
        {
            if (rgba[i] > 5 || rgba[i + 1] > 5 || rgba[i + 2] > 5)
                return true;
        }
        return false;
    }

    private static async Task<JsonObject?> ReadUntilTypeAsync(Stream stream, string expectedType)
    {
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        while (!cts.IsCancellationRequested)
        {
            JsonObject? obj = await HorizonBridgeProtocol.ReadFrameAsync(stream, cts.Token);
            if (obj is null)
                return null;
            if (HorizonBridgeProtocol.TryGetString(obj, "type") == expectedType)
                return obj;
        }
        return null;
    }
#endif
}
