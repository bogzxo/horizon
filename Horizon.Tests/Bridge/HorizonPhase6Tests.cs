using System.IO.Pipes;
using System.Numerics;
using System.Text.Json.Nodes;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Engine;
using Horizon.Engine.Bridge;
#if DEBUG
using Horizon.Engine.Debugging;
#endif
using Horizon.Graphics;
using Horizon.Graphics.Vulkan;
using Horizon.Platform;

namespace Horizon.Tests.Bridge;

[Trait("Category", "Integration")]
public class HorizonPhase6Tests
{
    private sealed class TestEntity : Entity
    {
        public TestEntity(string name) => Name = name;
        public override string ToString() => Name;
    }

    private sealed class GameplayStatsComponent : GameComponent
    {
        [Inspect(0.0f, 500.0f)]
        public float MoveSpeed = 120.0f;

        [Inspect]
        public int Health { get; set; } = 100;

        [Inspect]
        public string Tag = "player";
    }

#if DEBUG
    private sealed class Phase6DebuggerAdapter : IBridgeDebugger
    {
        public SkylineBridgeService Inner { get; }
        private readonly Entity root;
        private readonly Camera2D camera2D;
        private readonly string sceneName;

        public Phase6DebuggerAdapter(Entity root, Camera2D camera2D, string sceneName)
        {
            this.root = root;
            this.camera2D = camera2D;
            this.sceneName = sceneName;
            Inner = new SkylineBridgeService(root);
        }

        public void AttachBridge(IBridgeDebugSink? sink) => Inner.AttachBridge(sink);
        public JsonObject GetDebugState() => Inner.GetDebugState();
        public int DrainPendingMutations() => Inner.DrainPendingMutations();
        public void EnqueueMutation(Action mutation) => Inner.EnqueueMutation(mutation);
        public void ClearCache() => Inner.ClearCache();
        public JsonObject BuildSceneTree() => Inner.BuildEntityTree(root, sceneName);
        public JsonObject InspectObject(long id, string[]? path = null) => Inner.InspectObject(id, path);
        public JsonObject ApplySetMember(long id, string[]? path, string memberName, JsonNode? value) => Inner.ApplySetMember(id, path, memberName, value);
        public JsonObject SetEntityEnabled(long id, bool enabled) => Inner.SetEntityEnabled(id, enabled);
        public JsonObject CreateEntity(long? parentId, string? name) => Inner.CreateEntity(parentId, name);
        public JsonObject DestroyEntity(long id) => Inner.DestroyEntity(id);
        public JsonObject SelectObject(long id) => Inner.SelectObject(id);
        public JsonObject BuildMetrics() => Inner.BuildMetrics();
        public JsonObject BuildContent() => Inner.BuildContent();
        public JsonObject PickEntity(double x, double y, double viewportWidth, double viewportHeight, long? requestId) =>
            Inner.PickEntity(root, camera2D, x, y, viewportWidth, viewportHeight, requestId);
        public JsonObject GetGizmoState(long id, double viewportWidth, double viewportHeight, long? requestId) =>
            Inner.GetGizmoState(id, camera2D, viewportWidth, viewportHeight, requestId);
        public JsonObject ApplyGizmoTransform(long id, double? worldX, double? worldY, double? worldZ, double? rotation, double? scaleX, double? scaleY, double? scaleZ, long? requestId) =>
            Inner.ApplyGizmoTransform(id, worldX, worldY, worldZ, rotation, scaleX, scaleY, scaleZ, requestId);
        public JsonObject CaptureStateSnapshot() => Inner.CaptureStateSnapshot();
        public int RestoreStateSnapshot(JsonObject snapshot) => Inner.RestoreStateSnapshot(snapshot);
        public JsonObject SaveSceneHor(string path, long? requestId)
        {
            string text = HidlScene.SerializeTree(root, sceneName, "Demo.Phase6Scene", out int count);
            File.WriteAllText(path, text);
            return HorizonBridgeProtocol.CreateSceneSavedResult(true, path, count, requestId: requestId);
        }
        public JsonObject SetDebugOverlay(string overlay, bool? enabled, int? detail = null, long? requestId = null) =>
            Inner.SetDebugOverlay(overlay, enabled, detail, requestId);
        public bool Paused { get => Inner.Paused; set => Inner.Paused = value; }
        public float TimeScale { get => Inner.TimeScale; set => Inner.TimeScale = value; }
        public void Step() => Inner.Step();
    }

    private sealed class Phase6FakeTarget : IBridgeTarget
    {
        public string ProcessName => "Phase6Game";
        public string SceneName => "Phase6Scene";
        public bool Paused { get; set; }
        public float TimeScale { get; set; } = 1.0f;
        public bool Muted { get; set; }
        public double LastFrameMs => 2.5;
        public Phase6DebuggerAdapter DebuggerAdapter { get; }
        public IBridgeDebugger? Debugger => DebuggerAdapter;
        public bool ConfiguredExternal { get; private set; }
        public bool ConfiguredHdr { get; private set; }

        public Entity Root { get; } = new TestEntity("Phase6Scene");
        public Camera2D Camera2D { get; } = new(new Vector2(800, 600)) { Position = new Vector3(400, 300, 10) };

        public Phase6FakeTarget()
        {
            Camera2D.Initialize();
            var player = new TestEntity("Hero");
            var t2 = new TransformComponent2D { Position = new Vector2(400, 300), Size = new Vector2(64, 64), Rotation = 15.0f };
            player.AddComponent(t2);
            player.AddComponent(new GameplayStatsComponent { MoveSpeed = 88.5f, Health = 75, Tag = "vanguard" });
            Root.AddEntity(player);
            Root.InitializeAll();
            DebuggerAdapter = new Phase6DebuggerAdapter(Root, Camera2D, SceneName);
        }

        public void Step() { }
        public void RequestStop() { }
        public void ConfigureOffscreenTransport(bool useExternalMemory, bool hdr)
        {
            ConfiguredExternal = useExternalMemory;
            ConfiguredHdr = hdr;
        }
    }
#endif

    [Fact]
    public void ExternalMemory_protocol_and_handle_serialization_roundtrips()
    {
        var extHandle = new ExternalTextureHandle(
            ExternalMemoryTransportKind.Win32NtHandle,
            (nint)0x1234ABCD,
            SourceProcessId: 4242,
            AllocationSize: 1280UL * 720 * 8,
            Width: 1280,
            Height: 720,
            Format: PixelFormat.Rgba16F,
            Generation: 7);

        Assert.True(extHandle.IsValid);

        JsonObject hello = HorizonBridgeProtocol.CreateHello(
            4242,
            "Game",
            "Scene",
            1280,
            720,
            externalMemoryKind: ExternalMemoryTransportKind.Win32NtHandle,
            hdrSupported: true);
        Assert.Equal("win32_nt_handle", HorizonBridgeProtocol.TryGetString(hello, "externalMemoryKind"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(hello, "hdr", false));

        JsonObject ack = HorizonBridgeProtocol.CreateHelloAck(
            accepted: true,
            width: 1920,
            height: 1080,
            scale: 1.5f,
            transport: "vulkan_shared",
            hdr: true);
        Assert.Equal("vulkan_shared", HorizonBridgeProtocol.TryGetString(ack, "transport"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(ack, "hdr", false));

        JsonObject frameReady = HorizonBridgeProtocol.CreateExternalFrameReady(in extHandle, seq: 99, frameTimeMs: 4.2, fps: 120.0);
        Assert.Equal("frame_ready", HorizonBridgeProtocol.TryGetString(frameReady, "type"));
        Assert.Equal("vulkan_shared", HorizonBridgeProtocol.TryGetString(frameReady, "transport"));
        Assert.True(HorizonBridgeProtocol.TryDeserializeExternalHandle(frameReady["externalHandle"] as JsonObject, out ExternalTextureHandle parsed));
        Assert.Equal(extHandle, parsed);
    }

#if DEBUG
    [Fact]
    public async Task BridgeAgent_negotiates_vulkan_shared_picks_entities_drives_gizmos_and_saves_hidl_scene()
    {
        string pipeName = $"horizon_phase6_test_{Guid.NewGuid().ToString("N")[..8]}";
        string tempHor = Path.Combine(Path.GetTempPath(), $"horizon_phase6_{Guid.NewGuid():N}.scene.hor");
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        var request = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(800, 600) },
            ApplicationBehaviour.None,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(request);
        host.Initialize();

        var target = new Phase6FakeTarget();
        using var agent = new HorizonBridgeAgent(target, host, pipeName);

        try
        {
            Task acceptTask = server.WaitForConnectionAsync();
            agent.Start();
            await acceptTask.WaitAsync(TimeSpan.FromSeconds(5));
            await agent.ConnectedTask.WaitAsync(TimeSpan.FromSeconds(5));

            JsonObject? hello = await ReadUntilTypeAsync(server, "hello");
            Assert.NotNull(hello);

            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateHelloAck(
                accepted: true,
                width: 800,
                height: 600,
                scale: 1.0f,
                transport: "vulkan_shared",
                hdr: true));
            await agent.HandshakeTask.WaitAsync(TimeSpan.FromSeconds(5));
            host.DrainPending();

            Assert.True(host.PreferExternalMemory);
            Assert.True(host.PreferHdr);
            Assert.True(target.ConfiguredExternal);
            Assert.True(target.ConfiguredHdr);

            // External frame handle published -> emits vulkan_shared frame_ready without PreviewFrameRing write
            var exported = new ExternalTextureHandle(
                ExternalMemoryTransportKind.Win32NtHandle,
                (nint)0xBEEF,
                Environment.ProcessId,
                800UL * 600 * 8,
                800,
                600,
                PixelFormat.Rgba16F,
                1);
            ((IPlatformOffscreenSurface)host.Surface).OnExternalFrameCompleted(800, 600, 1, (int)exported.Kind, exported.Handle, exported.SourceProcessId, exported.AllocationSize, (int)exported.Format);

            JsonObject? extFrame = await ReadUntilAsync(server, obj =>
                HorizonBridgeProtocol.TryGetString(obj, "type") == "frame_ready"
                && HorizonBridgeProtocol.TryGetString(obj, "transport") == "vulkan_shared");
            Assert.NotNull(extFrame);
            Assert.True(HorizonBridgeProtocol.TryDeserializeExternalHandle(extFrame!["externalHandle"] as JsonObject, out ExternalTextureHandle receivedHandle));
            Assert.Equal(exported, receivedHandle);

            // Fallback shared_memory path still emits shared_memory frame_ready seamlessly
            byte[] fallbackPixels = new byte[800 * 600 * 4];
            ((IPlatformOffscreenSurface)host.Surface).OnFrameCompleted(800, 600, fallbackPixels);
            JsonObject? shmFrame = await ReadUntilAsync(server, obj =>
                HorizonBridgeProtocol.TryGetString(obj, "type") == "frame_ready"
                && HorizonBridgeProtocol.TryGetString(obj, "transport") == "shared_memory");
            Assert.NotNull(shmFrame);

            // Pick Hero entity at center of 800x600 viewport (camera at 400,300; hero at 400,300)
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreatePickEntity(400, 300, 800, 600, requestId: 21));
            JsonObject? picked = await ReadUntilTypeAsync(server, "entity_picked");
            Assert.NotNull(picked);
            Assert.True(HorizonBridgeProtocol.TryGetBool(picked!, "found", false));
            long pickedId = HorizonBridgeProtocol.TryGetInt64(picked!, "id")!.Value;
            Assert.Equal("Hero", HorizonBridgeProtocol.TryGetString(picked!, "name"));
            Assert.Equal(21L, HorizonBridgeProtocol.TryGetInt64(picked!, "requestId"));

            // Query gizmo state for picked entity
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateGetGizmoState(pickedId, 800, 600, requestId: 22));
            JsonObject? gizmoState = await ReadUntilTypeAsync(server, "gizmo_state");
            Assert.NotNull(gizmoState);
            Assert.True(HorizonBridgeProtocol.TryGetBool(gizmoState!, "found", false));
            Assert.False(HorizonBridgeProtocol.TryGetBool(gizmoState!, "is3D", true));
            Assert.Equal(400.0, HorizonBridgeProtocol.TryGetDouble(gizmoState!, "screenX")!.Value, 1);
            Assert.Equal(300.0, HorizonBridgeProtocol.TryGetDouble(gizmoState!, "screenY")!.Value, 1);
            Assert.Equal(15.0, HorizonBridgeProtocol.TryGetDouble(gizmoState!, "rotation")!.Value, 2);

            // Drag gizmo -> updates transform & bumps Snap() Epoch
            TransformComponent2D heroT2 = target.Root.Children[0].GetComponent<TransformComponent2D>()!;
            int epochBefore = heroT2.Epoch;
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateApplyGizmoTransform(
                pickedId, worldX: 525, worldY: 275, rotation: 90, scaleX: 128, scaleY: 96, requestId: 23));
            JsonObject? applied = await ReadUntilTypeAsync(server, "gizmo_applied");
            Assert.NotNull(applied);
            Assert.True(HorizonBridgeProtocol.TryGetBool(applied!, "ok", false));
            Assert.Equal(new Vector2(525, 275), heroT2.Position);
            Assert.Equal(90.0f, heroT2.Rotation, 2);
            Assert.Equal(new Vector2(128, 96), heroT2.Size);
            Assert.True(heroT2.Epoch > epochBefore);

            // Save edited scene to .scene.hor
            await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateSaveSceneHor(tempHor, requestId: 24));
            JsonObject? saved = await ReadUntilTypeAsync(server, "scene_saved");
            Assert.NotNull(saved);
            Assert.True(HorizonBridgeProtocol.TryGetBool(saved!, "ok", false));
            Assert.Equal(1, HorizonBridgeProtocol.TryGetInt32(saved!, "entityCount"));
            Assert.True(File.Exists(tempHor));
            string horText = await File.ReadAllTextAsync(tempHor);
            Assert.Contains("#define scene", horText);
            Assert.Contains("525", horText);
        }
        finally
        {
            target.Root.Dispose();
            target.Camera2D.Dispose();
            try { if (File.Exists(tempHor)) File.Delete(tempHor); } catch { }
        }
    }

    [Fact]
    public void BridgeInspector_supports_3D_camera_picking_gizmo_projection_and_transform_mutation()
    {
        var root = new TestEntity("World3D");
        var inspector = new SkylineBridgeService(root);
        var cam = new Camera3D(16.0f / 9.0f)
        {
            Position = new Vector3(0, 0, 10),
            Up = Vector3.UnitY
        };
        cam.LookAt(Vector3.Zero);
        cam.Initialize();

        var crate = new TestEntity("Crate");
        var t3 = new TransformComponent3D
        {
            Position = new Vector3(0, 0, 0),
            Scale = new Vector3(2, 2, 2)
        };
        crate.AddComponent(t3);
        root.AddEntity(crate);
        root.InitializeAll();

        try
        {
            // Center of 1280x720 hits Crate at origin
            JsonObject picked = inspector.PickEntity(root, cam, 640, 360, 1280, 720, requestId: 1);
            Assert.True(HorizonBridgeProtocol.TryGetBool(picked, "found", false));
            long crateId = HorizonBridgeProtocol.TryGetInt64(picked, "id")!.Value;
            Assert.Equal("Crate", HorizonBridgeProtocol.TryGetString(picked, "name"));

            // Far corner misses
            JsonObject miss = inspector.PickEntity(root, cam, 10, 10, 1280, 720, requestId: 2);
            Assert.False(HorizonBridgeProtocol.TryGetBool(miss, "found", true));

            JsonObject state = inspector.GetGizmoState(crateId, cam, 1280, 720, requestId: 3);
            Assert.True(HorizonBridgeProtocol.TryGetBool(state, "found", false));
            Assert.True(HorizonBridgeProtocol.TryGetBool(state, "is3D", false));
            Assert.Equal(640.0, HorizonBridgeProtocol.TryGetDouble(state, "screenX")!.Value, 1);
            Assert.Equal(360.0, HorizonBridgeProtocol.TryGetDouble(state, "screenY")!.Value, 1);

            JsonObject applied = inspector.ApplyGizmoTransform(
                crateId, worldX: 3.0, worldY: -1.5, worldZ: 2.0, rotation: 45.0, scaleX: 4.0, scaleY: 5.0, scaleZ: 6.0, requestId: 4);
            Assert.True(HorizonBridgeProtocol.TryGetBool(applied, "ok", false));
            Assert.Equal(new Vector3(3.0f, -1.5f, 2.0f), t3.Position);
            Assert.Equal(new Vector3(4.0f, 5.0f, 6.0f), t3.Scale);
        }
        finally
        {
            root.Dispose();
            cam.Dispose();
        }
    }
#endif

    [Fact]
    public void HidlScene_serialize_parse_and_apply_roundtrips_entities_transforms_and_properties()
    {
        var sourceRoot = new TestEntity("SourceScene");
        var hero = new TestEntity("Hero") { Enabled = true };
        hero.AddComponent(new TransformComponent2D
        {
            Position = new Vector2(120, 240),
            Rotation = 33.5f,
            Size = new Vector2(48, 96),
            ZOffset = 2.0f
        });
        hero.AddComponent(new GameplayStatsComponent { MoveSpeed = 215.5f, Health = 85, Tag = "sentinel" });

        var childProp = new TestEntity("Torch") { Enabled = false };
        childProp.AddComponent(new TransformComponent3D
        {
            Position = new Vector3(1, 2, 3),
            Rotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.5f),
            Scale = new Vector3(2, 3, 4)
        });
        hero.AddEntity(childProp);
        sourceRoot.AddEntity(hero);
        sourceRoot.InitializeAll();
        hero.Enabled = true;
        childProp.Enabled = false;

        try
        {
            string hidlText = HidlScene.SerializeTree(sourceRoot, "Overworld", "Game.OverworldScene", out int savedCount);
            Assert.Equal(2, savedCount);
            Assert.Contains("#define scene", hidlText);

            HidlSceneSpec parsed = HidlScene.Parse(hidlText);
            Assert.Equal("Overworld", parsed.Name);
            Assert.Equal("Game.OverworldScene", parsed.SceneType);
            Assert.Single(parsed.Entities);

            var destRoot = new TestEntity("DestScene");
            try
            {
                var entityFactories = new Dictionary<string, Func<Entity>>(StringComparer.Ordinal)
                {
                    [typeof(TestEntity).FullName!] = () => new TestEntity("Factory")
                };
                var componentFactories = new Dictionary<string, Func<IGameComponent>>(StringComparer.Ordinal)
                {
                    [typeof(GameplayStatsComponent).FullName!] = () => new GameplayStatsComponent()
                };

                HidlScene.ApplyToEntityTree(destRoot, parsed, entityFactories, componentFactories);

                Assert.Single(destRoot.Children);
                Entity loadedHero = destRoot.Children[0];
                Assert.Equal("Hero", loadedHero.Name);
                Assert.True(loadedHero.Enabled);

                TransformComponent2D t2 = loadedHero.GetComponent<TransformComponent2D>()!;
                Assert.NotNull(t2);
                Assert.Equal(new Vector2(120, 240), t2.Position);
                Assert.Equal(33.5f, t2.Rotation, 2);
                Assert.Equal(new Vector2(48, 96), t2.Size);
                Assert.Equal(2.0f, t2.ZOffset, 2);

                GameplayStatsComponent stats = loadedHero.GetComponent<GameplayStatsComponent>()!;
                Assert.NotNull(stats);
                Assert.Equal(215.5f, stats.MoveSpeed, 2);
                Assert.Equal(85, stats.Health);
                Assert.Equal("sentinel", stats.Tag);

                Assert.Single(loadedHero.Children);
                Entity loadedTorch = loadedHero.Children[0];
                Assert.Equal("Torch", loadedTorch.Name);
                Assert.False(loadedTorch.Enabled);

                TransformComponent3D t3 = loadedTorch.GetComponent<TransformComponent3D>()!;
                Assert.NotNull(t3);
                Assert.Equal(new Vector3(1, 2, 3), t3.Position);
                Assert.Equal(new Vector3(2, 3, 4), t3.Scale);
            }
            finally
            {
                destRoot.Dispose();
            }
        }
        finally
        {
            sourceRoot.Dispose();
        }
    }

    [Fact]
    public void Vulkan_external_memory_export_and_import_when_device_available()
    {
        var req = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(64, 64) },
            ApplicationBehaviour.None,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(req);
        host.Initialize();

        VulkanContext context;
        GraphicsDevice device;
        try
        {
            context = new VulkanContext(host.Surface);
            device = new GraphicsDevice(context, host.Surface, 64, 64, false, setAsCurrent: false);
        }
        catch
        {
            // Headless environment with no Vulkan ICD/GPU: skip GPU portion cleanly without failing.
            return;
        }

        try
        {
            if (!device.SupportsExternalMemoryExport || !device.SupportsExternalMemoryImport)
                return;

            Assert.True(device.TryCreateExportedOffscreenTexture(64, 64, PixelFormat.Rgba8, out Texture? exportedTex, out ExternalTextureHandle exported, out string? exportErr), exportErr);
            Assert.NotNull(exportedTex);
            Assert.True(exported.IsValid);
            Assert.Equal(device.ExternalMemoryKind, exported.Kind);
            Assert.Equal(PixelFormat.Rgba8, exported.Format);

            Assert.True(device.TryImportExternalTexture(in exported, out Texture? importedTex, out string? importErr), importErr);
            Assert.NotNull(importedTex);
            Assert.True(importedTex!.IsValid);
            Assert.NotEqual(BindlessTextures.NONE, importedTex.BindlessIndex);
            Assert.Equal(64u, importedTex.Width);
            Assert.Equal(64u, importedTex.Height);

            Assert.True(device.TryCreateExportedOffscreenTexture(32, 32, PixelFormat.Rgba16F, out Texture? hdrExportedTex, out ExternalTextureHandle hdrExported, out string? hdrExportErr), hdrExportErr);
            Assert.NotNull(hdrExportedTex);
            Assert.True(hdrExported.IsValid);
            Assert.True(device.TryImportExternalTexture(in hdrExported, out Texture? hdrImportedTex, out string? hdrImportErr), hdrImportErr);
            Assert.NotNull(hdrImportedTex);

            hdrImportedTex!.Dispose();
            hdrExportedTex!.Dispose();
            importedTex.Dispose();
            exportedTex!.Dispose();
            device.EndFrame();
        }
        finally
        {
            device.Dispose();
        }
    }

    [Fact]
    public void Vulkan_offscreen_renders_top_red_bottom_blue_consistently_across_shared_memory_and_vulkan_shared()
    {
        var req = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(64, 64) },
            ApplicationBehaviour.None,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(req);
        host.Initialize();

        VulkanContext context;
        GraphicsDevice device;
        try
        {
            context = new VulkanContext(host.Surface);
            device = new GraphicsDevice(context, host.Surface, 64, 64, false, setAsCurrent: false);
        }
        catch
        {
            // Headless environment with no Vulkan ICD/GPU: skip GPU portion cleanly.
            return;
        }

        string tempSlang = Path.Combine(Path.GetTempPath(), $"horizon_phase6_orient_{Guid.NewGuid():N}.slang");
        Shader? shader = null;
        try
        {
            // Draw upper half in Horizon Y-up world coords (Y in [0, 1]) transformed by GraphicsDevice.ClipCorrection (M22 = -1)
            // so Vulkan NDC Y becomes [-1, 0] -> top rows 0..31 RED, while cleared background (bottom rows 32..63) stays BLUE.
            const string slangSource = """
struct VsOut { float4 pos : SV_Position; };

[shader("vertex")]
VsOut vsMain(uint id : SV_VertexID)
{
    // Two triangles covering Y in [0, +1] (upper half in Y-up world space)
    float2 corners[6] = {
        float2(-1.0,  0.0), float2( 1.0,  0.0), float2( 1.0,  1.0),
        float2(-1.0,  0.0), float2( 1.0,  1.0), float2(-1.0,  1.0)
    };
    float2 p = corners[id % 6u];
    VsOut o;
    // Apply Horizon ClipCorrection (M22 = -1.0 -> flips Y-up to Vulkan NDC Y-down)
    o.pos = float4(p.x, -p.y, 0.5, 1.0);
    return o;
}

[shader("fragment")]
float4 fsMain(VsOut input) : SV_Target0
{
    return float4(1.0, 0.0, 0.0, 1.0);
}
""";
            File.WriteAllText(tempSlang, slangSource);
            var desc = new ShaderDescription
            {
                Definitions = [new ShaderDefinition(ShaderStage.Vertex | ShaderStage.Fragment, tempSlang)]
            };
            CompiledShader? compiled = ShaderCompiler.CompileForReload(in desc, "phase6_orient", out IReadOnlyList<ShaderDiagnostic> diags);
            Assert.True(compiled is not null, string.Join("; ", diags.Select(d => d.Message)));

            shader = new Shader(device, compiled!, desc, "phase6_orient");

            void RenderSplitFrame()
            {
                device.BindWindow();
                device.ClearColor = new Vector4(0.0f, 0.0f, 1.0f, 1.0f);
                device.Clear(ClearTargets.Color);
                device.SetDepthTest(false);
                device.SetDepthWrite(false);
                device.SetCullMode(CullMode.None);
                device.SetBlend(false, BlendMode.Alpha);
                device.BindShader(shader);
                device.BindVertexArray(null);
                device.Draw(Topology.Triangles, 6);
            }

            // 1. Shared-memory offscreen readback verification (2 frames so FRAMES_IN_FLIGHT=2 completes slot 0 in OpenFrame)
            byte[]? capturedSharedPixels = null;
            uint sharedW = 0, sharedH = 0;
            device.RequestOffscreenTransport(useExternalMemory: false, PixelFormat.Rgba8);
            device.SetOffscreenReadback((w, h, rgba) =>
            {
                sharedW = w;
                sharedH = h;
                capturedSharedPixels = rgba.ToArray();
            });

            for (int f = 0; f < 2; f++)
            {
                device.BeginFrame(64, 64);
                RenderSplitFrame();
                device.EndFrame();
            }

            Assert.NotNull(capturedSharedPixels);
            Assert.Equal(64u, sharedW);
            Assert.Equal(64u, sharedH);

            // Verify top row (y=8) is RED and bottom row (y=56) is BLUE
            int topIdx = (8 * 64 + 32) * 4;
            int botIdx = (56 * 64 + 32) * 4;
            Assert.Equal((255, 0, 0), (capturedSharedPixels![topIdx], capturedSharedPixels[topIdx + 1], capturedSharedPixels[topIdx + 2]));
            Assert.Equal((0, 0, 255), (capturedSharedPixels[botIdx], capturedSharedPixels[botIdx + 1], capturedSharedPixels[botIdx + 2]));

            // 2. Vulkan external-memory 2-slot ring verification
            if (!device.SupportsExternalMemoryExport || !device.SupportsExternalMemoryImport)
                return;

            var exportedHandles = new List<ExternalTextureHandle>();
            device.SetOffscreenReadback(null);
            device.SetOffscreenExternalHandler((in ExternalTextureHandle h) => exportedHandles.Add(h));
            device.RequestOffscreenTransport(useExternalMemory: true, PixelFormat.Rgba8);

            for (int f = 0; f < 2; f++)
            {
                device.BeginFrame(64, 64);
                RenderSplitFrame();
                device.EndFrame();
            }

            // Immediately receives 1 handle per frame AFTER WaitTimeline, and the 2-slot ring yields 2 distinct handles
            Assert.Equal(2, exportedHandles.Count);
            Assert.NotEqual(exportedHandles[0].Handle, exportedHandles[1].Handle);

            // Import latest handle and verify identical top-row-first pixels
            Assert.True(device.TryImportExternalTexture(exportedHandles[^1], out Texture? importedTex, out string? importErr), importErr);
            Assert.NotNull(importedTex);

            var readbackColor = new Texture(device, 64, 64, TextureDefinition.RgbaUnsignedByteNearest with { Usage = TextureUsage.Sampled | TextureUsage.RenderTarget }, default);
            var readbackTarget = new RenderTarget(device, 64, 64, new Dictionary<AttachmentPoint, Texture> { [AttachmentPoint.Color0] = readbackColor });

            device.BeginFrame(64, 64);
            device.CopyTexels(importedTex!, 0, 0, readbackColor, 0, 0, 64, 64);
            device.BindRenderTarget(readbackTarget);
            byte[] importedBottomUp = new byte[64 * 64 * 4];
            device.ReadPixels(0, 0, 64, 64, importedBottomUp);
            GameEngine.FlipRowsInPlace(importedBottomUp, 64, 64); // Convert bottom-up ReadPixels back to top-row-first like GameEngine/Texture
            device.BindWindow();
            device.EndFrame();

            Assert.Equal((255, 0, 0), (importedBottomUp[topIdx], importedBottomUp[topIdx + 1], importedBottomUp[topIdx + 2]));
            Assert.Equal((0, 0, 255), (importedBottomUp[botIdx], importedBottomUp[botIdx + 1], importedBottomUp[botIdx + 2]));

            // 3. Reproduce PhysicsWorld / PrimitiveRenderer (shapes.slang with GBuffer outputs) drawing onto a single-attachment offscreen target
            ShaderDescription shapesDesc = ShaderDescription.FromPath("shaders/primitives", "shapes");
            CompiledShader? compiledShapes = ShaderCompiler.CompileForReload(in shapesDesc, "shapes_offscreen_test", out IReadOnlyList<ShaderDiagnostic> shapeDiags);
            Assert.True(compiledShapes is not null, string.Join("; ", shapeDiags.Select(d => d.Message)));
            Shader shapesShader = new Shader(device, compiledShapes!, shapesDesc, "shapes_offscreen_test");
            GpuBuffer? shapesBuf = null;
            try
            {
                byte[]? shapesPixels = null;
                device.RequestOffscreenTransport(useExternalMemory: false, PixelFormat.Rgba8);
                device.SetOffscreenReadback((w, h, rgba) => shapesPixels = rgba.ToArray());

                var shapeData = Horizon.Rendering.Primitives.ShapeInstance.Box(new Vector2(32, 32), new Vector2(20, 20), 0.0f, Horizon.Rendering.Spriting.SpriteItem.PackColor(new Vector4(1, 0, 0, 1)), thickness: 2.0f);
                shapesBuf = new GpuBuffer(device, new BufferDescription(BufferUsage.Storage, BufferAccess.Dynamic, 64));
                shapesBuf.Update(new ReadOnlySpan<Horizon.Rendering.Primitives.ShapeInstance>(in shapeData));

                for (int f = 0; f < 2; f++)
                {
                    device.BeginFrame(64, 64);
                    device.BindWindow();
                    device.ClearColor = new Vector4(0.0f, 0.0f, 1.0f, 1.0f);
                    device.Clear(ClearTargets.Color);
                    device.SetDepthTest(false);
                    device.SetDepthWrite(false);
                    device.SetCullMode(CullMode.None);
                    device.SetBlend(true, BlendMode.Alpha);
                    device.BindShader(shapesShader);
                    device.BindVertexArray(null);
                    device.BindStorageBuffer(3, shapesBuf);
                    device.DrawQuadInstanced(1);
                    device.EndFrame();
                }

                Assert.NotNull(shapesPixels);
                // Corner pixel (2,2) MUST stay BLUE (0,0,255), not cleared/overwritten solid black!
                int cornerIdx = (2 * 64 + 2) * 4;
                Assert.Equal((0, 0, 255), (shapesPixels![cornerIdx], shapesPixels[cornerIdx + 1], shapesPixels[cornerIdx + 2]));
            }
            finally
            {
                shapesBuf?.Destroy();
                shapesShader.Destroy();
            }

            importedTex!.Dispose();
            readbackTarget.Destroy();
            readbackColor.Dispose();
        }
        finally
        {
            shader?.Destroy();
            device.Dispose();
            try { if (File.Exists(tempSlang)) File.Delete(tempSlang); } catch { }
        }
    }

    private sealed class DelayedGpuBridgeTarget : IBridgeTarget
    {
        public TaskCompletionSource Gate { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public string ProcessName => "DelayedGpu";
        public string SceneName => "BootScene";
        public bool Paused { get; set; }
        public float TimeScale { get; set; } = 1.0f;
        public bool Muted { get; set; }
        public double LastFrameMs => 0.0;
        public void Step() { }
        public void RequestStop() { }
        public Task WaitForGraphicsReadyAsync(CancellationToken cancellationToken) => Gate.Task.WaitAsync(cancellationToken);
    }

    [Fact]
    public async Task BridgeAgent_waits_for_graphics_ready_before_sending_hello()
    {
        string pipeName = $"horizon_phase6_wait_{Guid.NewGuid().ToString("N")[..8]}";
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        var request = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(320, 240) },
            ApplicationBehaviour.None,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(request);
        host.Initialize();

        var delayedTarget = new DelayedGpuBridgeTarget();
        using var agent = new HorizonBridgeAgent(delayedTarget, host, pipeName);

        Task acceptTask = server.WaitForConnectionAsync();
        agent.Start();
        await acceptTask.WaitAsync(TimeSpan.FromSeconds(5));
        await agent.ConnectedTask.WaitAsync(TimeSpan.FromSeconds(5));

        // Pipe connects first, but hello MUST wait until GPU/device readiness signals cleanly
        Task<JsonObject?> readHelloTask = HorizonBridgeProtocol.ReadFrameAsync(server);
        await Task.Delay(100);
        Assert.False(readHelloTask.IsCompleted);

        delayedTarget.Gate.TrySetResult();
        JsonObject? hello = await readHelloTask.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.NotNull(hello);
        Assert.Equal("hello", HorizonBridgeProtocol.TryGetString(hello!, "type"));

        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateHelloAck(accepted: true));
        await agent.HandshakeTask.WaitAsync(TimeSpan.FromSeconds(5));
    }

    [Fact]
    public void External_offscreen_slot_selection_scans_for_aged_slot_and_defers_only_when_all_hot()
    {
        const long ticksPerSec = 1000;
        long now = 1000;

        // Cursor slot 0 is hot (5ms old), but slot 1 is aged (30ms old): must pick slot 1 instead of dropping.
        long[] partiallyHot = [now - 5, now - 30, now - 2, now - 1];
        Assert.Equal(1, GraphicsDevice.SelectExternalSlotIndex(partiallyHot, cursor: 0, now, ticksPerSec, sizeOrFormatChanged: false));

        // Unused slot (0) is always eligible.
        long[] hasUnused = [now - 2, now - 3, 0, now - 1];
        Assert.Equal(2, GraphicsDevice.SelectExternalSlotIndex(hasUnused, cursor: 0, now, ticksPerSec, sizeOrFormatChanged: false));

        // All slots younger than 20ms: returns -1 so WindowManager can schedule a follow-up frame instead of losing the final change.
        long[] allHot = [now - 5, now - 10, now - 15, now - 19];
        Assert.Equal(-1, GraphicsDevice.SelectExternalSlotIndex(allHot, cursor: 0, now, ticksPerSec, sizeOrFormatChanged: false));

        // Size/format change bypasses age guard and returns the cursor slot immediately.
        Assert.Equal(2, GraphicsDevice.SelectExternalSlotIndex(allHot, cursor: 2, now, ticksPerSec, sizeOrFormatChanged: true));
    }

    [Fact]
    public async Task Bridge_agent_coalesces_burst_frame_notifications_without_dropping_final_frame()
    {
        if (!OperatingSystem.IsWindows())
            return;

        string pipeName = $"horizon-bridge-coalesce-{Guid.NewGuid().ToString("N")[..8]}";
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        var request = new PlatformHostRequest(
            WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(16, 16) },
            ApplicationBehaviour.All,
            ReadsGamepads: false);

        using var host = new HexPreviewHost(request);
        host.Initialize();

        var target = new DelayedGpuBridgeTarget();
        target.Gate.TrySetResult();
        using var agent = new HorizonBridgeAgent(target, host, pipeName);

        Task acceptTask = server.WaitForConnectionAsync();
        agent.Start();
        await acceptTask.WaitAsync(TimeSpan.FromSeconds(5));
        await agent.ConnectedTask.WaitAsync(TimeSpan.FromSeconds(5));

        JsonObject? hello = await ReadUntilTypeAsync(server, "hello");
        Assert.NotNull(hello);
        await HorizonBridgeProtocol.WriteFrameAsync(server, HorizonBridgeProtocol.CreateHelloAck(accepted: true));
        await agent.HandshakeTask.WaitAsync(TimeSpan.FromSeconds(5));

        // Burst 12 frames rapidly (more than MAX_PENDING_FRAME_NOTIFICATIONS=4) while reader isn't draining yet.
        var offscreen = (IPlatformOffscreenSurface)host.Surface;
        byte[] pixels = new byte[16 * 16 * 4];
        const int totalFrames = 12;
        for (int i = 1; i <= totalFrames; i++)
        {
            pixels[0] = (byte)i;
            offscreen.OnFrameCompleted(16, 16, pixels);
        }

        // The reader MUST eventually receive the final frame sequence (12), never leaving RunMode.Application stale.
        JsonObject? finalFrame = await ReadUntilAsync(
            server,
            obj => HorizonBridgeProtocol.TryGetString(obj, "type") == "frame_ready"
                && HorizonBridgeProtocol.TryGetInt64(obj, "seq") == totalFrames);
        Assert.NotNull(finalFrame);
        Assert.Equal(totalFrames, HorizonBridgeProtocol.TryGetInt64(finalFrame!, "seq"));
    }

    private static async Task<JsonObject?> ReadUntilTypeAsync(Stream stream, string expectedType) =>
        await ReadUntilAsync(stream, obj => HorizonBridgeProtocol.TryGetString(obj, "type") == expectedType);

    private static async Task<JsonObject?> ReadUntilAsync(Stream stream, Func<JsonObject, bool> predicate)
    {
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        while (!cts.IsCancellationRequested)
        {
            JsonObject? obj = await HorizonBridgeProtocol.ReadFrameAsync(stream, cts.Token);
            if (obj is null)
                return null;
            if (predicate(obj))
                return obj;
        }
        return null;
    }
}
