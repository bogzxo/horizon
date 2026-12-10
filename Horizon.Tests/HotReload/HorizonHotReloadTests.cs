using System.Diagnostics;
using System.IO.Pipes;
using System.Numerics;
using System.Text.Json.Nodes;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Engine;
using Horizon.Engine.Bridge;
using Horizon.HotReload.Reloader;
#if DEBUG
using Horizon.Engine.Debugging;
#endif

namespace Horizon.Tests.HotReload;

[Trait("Category", "Integration")]
public class HorizonHotReloadTests
{
    private sealed class ReloadTrackingComponent : GameComponent
    {
        [Inspect(0.0f, 100.0f)]
        public float Speed = 10.0f;

        [Inspect]
        public string Tag { get; set; } = "initial";

        public int HiddenCounter = 5;

        public int ReloadCount { get; private set; }

        public override void OnHotReload()
        {
            ReloadCount++;
        }
    }

    private sealed class ReloadTrackingEntity : Entity
    {
        public int ReloadCount { get; private set; }

        public ReloadTrackingEntity(string name) => Name = name;

        public override void OnHotReload()
        {
            ReloadCount++;
        }
    }

    [Fact]
    public void HorizonHotReload_ClearCache_and_UpdateApplication_notify_handlers_and_entity_tree()
    {
        var root = new ReloadTrackingEntity("Root");
        var child = new ReloadTrackingEntity("Child");
        var disposedChild = new ReloadTrackingEntity("DisposedChild");
        var rootComp = new ReloadTrackingComponent { Name = "RootComp" };
        var childComp = new ReloadTrackingComponent { Name = "ChildComp" };

        root.AddComponent(rootComp);
        child.AddComponent(childComp);
        root.AddEntity(child);
        root.AddEntity(disposedChild);
        disposedChild.Dispose();

        Type[]? clearedTypes = null;
        Type[]? updatedTypes = null;

        void OnCleared(Type[]? t) => clearedTypes = t;
        void OnUpdated(Type[]? t) => updatedTypes = t;

        HorizonHotReload.CacheCleared += OnCleared;
        HorizonHotReload.ApplicationUpdated += OnUpdated;
        try
        {
            var types = new[] { typeof(ReloadTrackingComponent) };
            HorizonHotReload.ClearCache(types);
            Assert.Same(types, clearedTypes);

            HorizonHotReload.UpdateApplication(types);
            Assert.Same(types, updatedTypes);

            HorizonHotReload.NotifyTree(root);
            Assert.Equal(1, root.ReloadCount);
            Assert.Equal(1, rootComp.ReloadCount);
            Assert.Equal(1, child.ReloadCount);
            Assert.Equal(1, childComp.ReloadCount);
            Assert.Equal(0, disposedChild.ReloadCount);
        }
        finally
        {
            HorizonHotReload.CacheCleared -= OnCleared;
            HorizonHotReload.ApplicationUpdated -= OnUpdated;
            root.Dispose();
        }
    }

#if DEBUG
    [Fact]
    public void BridgeInspector_capture_and_restore_entity_snapshot_roundtrips_camera_and_members()
    {
        var root = new ReloadTrackingEntity("TestScene");
        var inspector = new SkylineBridgeService(root);
        var player = new ReloadTrackingEntity("Player");
        var comp = new ReloadTrackingComponent
        {
            Name = "Movement",
            Speed = 42.5f,
            Tag = "hero",
            HiddenCounter = 5
        };
        player.AddComponent(comp);
        root.AddEntity(player);

        try
        {
            long compId = inspector.GetOrAssignId(comp);
            // Record a non-[Inspect] member override via ApplySetMember so snapshot tracks it too.
            JsonObject setRes = inspector.ApplySetMember(compId, null, nameof(ReloadTrackingComponent.HiddenCounter), JsonValue.Create(99));
            Assert.True(HorizonBridgeProtocol.TryGetBool(setRes, "ok", false));
            Assert.Equal(99, comp.HiddenCounter);

            var camera = new Camera3D
            {
                Position = new Vector3(1.5f, 2.5f, -3.5f),
                Look = new Vector3(0.0f, 0.0f, 1.0f),
                Up = Vector3.UnitY,
                FieldOfView = 1.25f,
                OrthographicSize = 14.0f,
                PixelSnap = 1.0f
            };

            JsonObject snapshot = inspector.CaptureEntityTreeSnapshot(root, "Game.Scenes.MainScene", camera);
            Assert.Equal("Game.Scenes.MainScene", HorizonBridgeProtocol.TryGetString(snapshot, "sceneType"));

            // Mutate values and camera to defaults (simulating fresh restart after rude edit)
            comp.Speed = 1.0f;
            comp.Tag = "reset";
            comp.HiddenCounter = 0;
            camera.Position = Vector3.Zero;
            camera.FieldOfView = 0.8f;
            camera.OrthographicSize = 5.0f;
            camera.PixelSnap = 0.0f;

            int restoredCount = inspector.RestoreEntityTreeSnapshot(root, snapshot, camera);
            Assert.True(restoredCount >= 7);

            Assert.Equal(42.5f, comp.Speed, 3);
            Assert.Equal("hero", comp.Tag);
            Assert.Equal(99, comp.HiddenCounter);
            Assert.Equal(new Vector3(1.5f, 2.5f, -3.5f), camera.Position);
            Assert.Equal(1.25f, camera.FieldOfView, 3);
            Assert.Equal(14.0f, camera.OrthographicSize, 3);
            Assert.Equal(1.0f, camera.PixelSnap, 3);
        }
        finally
        {
            root.Dispose();
        }
    }
#endif

    [Fact]
    public void BridgeProtocol_hot_reload_and_snapshot_messages_roundtrip()
    {
        JsonObject applied = HorizonBridgeProtocol.CreateHotReloadApplied(["Demo.Player", "Demo.Enemy"], 12.34);
        Assert.Equal("hot_reload_applied", HorizonBridgeProtocol.TryGetString(applied, "type"));
        Assert.Equal(["Demo.Player", "Demo.Enemy"], HorizonBridgeProtocol.ReadStringArray(applied, "updatedTypes"));
        Assert.Equal(12.34, HorizonBridgeProtocol.TryGetDouble(applied, "elapsedMs")!.Value, 2);

        JsonObject captureReq = HorizonBridgeProtocol.CreateCaptureStateSnapshot(requestId: 10);
        Assert.Equal("capture_state_snapshot", HorizonBridgeProtocol.TryGetString(captureReq, "type"));
        Assert.Equal(10L, HorizonBridgeProtocol.TryGetInt64(captureReq, "requestId"));

        var snapPayload = new JsonObject { ["sceneType"] = "Demo.MainScene", ["overrides"] = new JsonArray() };
        JsonObject snapRes = HorizonBridgeProtocol.CreateStateSnapshotResult(snapPayload, 10);
        Assert.Equal("state_snapshot", HorizonBridgeProtocol.TryGetString(snapRes, "type"));
        Assert.Equal("Demo.MainScene", HorizonBridgeProtocol.TryGetString((JsonObject)snapRes["snapshot"]!, "sceneType"));

        JsonObject restoreReq = HorizonBridgeProtocol.CreateRestoreStateSnapshot(snapPayload, requestId: 11);
        Assert.Equal("restore_state_snapshot", HorizonBridgeProtocol.TryGetString(restoreReq, "type"));

        JsonObject restoreRes = HorizonBridgeProtocol.CreateStateRestoredResult(true, 4, requestId: 11);
        Assert.Equal("state_restored", HorizonBridgeProtocol.TryGetString(restoreRes, "type"));
        Assert.Equal(4, HorizonBridgeProtocol.TryGetInt32(restoreRes, "restoredCount"));
    }

    [Fact]
    public void StartupHook_Initialize_returns_immediately_when_env_not_set()
    {
        string? prev = Environment.GetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE);
        Environment.SetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE, null);
        try
        {
            StartupHook.Initialize();
        }
        finally
        {
            Environment.SetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE, prev);
        }
    }

    [Fact]
    public async Task StartupHook_Initialize_sends_hook_hello_pid_and_waits_for_continue_startup()
    {
        string pipeName = $"hex_hook_wait_{Guid.NewGuid().ToString("N")[..8]}";
        using var server = new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

        string? prevPipe = Environment.GetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE);
        string? prevWait = Environment.GetEnvironmentVariable(StartupHook.WAIT_FOR_DEBUGGER_ENVIRONMENT_VARIABLE);
        Environment.SetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE, pipeName);
        Environment.SetEnvironmentVariable(StartupHook.WAIT_FOR_DEBUGGER_ENVIRONMENT_VARIABLE, "1");

        try
        {
            Task acceptTask = server.WaitForConnectionAsync();
            Task initTask = Task.Run(StartupHook.Initialize);

            await acceptTask.WaitAsync(TimeSpan.FromSeconds(5));
            JsonObject? hello = await HorizonBridgeProtocol.ReadFrameAsync(server).WaitAsync(TimeSpan.FromSeconds(5));
            Assert.NotNull(hello);
            Assert.Equal("hook_hello", HorizonBridgeProtocol.TryGetString(hello!, "type"));
            Assert.Equal(Environment.ProcessId, HorizonBridgeProtocol.TryGetInt32(hello!, "pid"));

            // Initialize should stay gated until continue_startup (or debugger attach) arrives
            await Task.Delay(80);
            Assert.False(initTask.IsCompleted);

            await HorizonBridgeProtocol.WriteFrameAsync(server, new JsonObject { ["type"] = "continue_startup" });
            await initTask.WaitAsync(TimeSpan.FromSeconds(5));

            // Pipe remains live afterwards for ping / apply_delta messages
            await HorizonBridgeProtocol.WriteFrameAsync(server, new JsonObject { ["type"] = "ping", ["requestId"] = 7 });
            JsonObject? pong = await HorizonBridgeProtocol.ReadFrameAsync(server).WaitAsync(TimeSpan.FromSeconds(5));
            Assert.NotNull(pong);
            Assert.Equal("pong", HorizonBridgeProtocol.TryGetString(pong!, "type"));
            Assert.Equal(7L, HorizonBridgeProtocol.TryGetInt64(pong!, "requestId"));
        }
        finally
        {
            Environment.SetEnvironmentVariable(StartupHook.PIPE_ENVIRONMENT_VARIABLE, prevPipe);
            Environment.SetEnvironmentVariable(StartupHook.WAIT_FOR_DEBUGGER_ENVIRONMENT_VARIABLE, prevWait);
        }
    }

    [Fact]
    public void HotReloadSession_recovers_baseline_from_embedded_pdb_sources_or_snapshot_when_edited_before_load()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), "HorizonHrPreLoadTest_" + Guid.NewGuid().ToString("N")[..8]);
        Directory.CreateDirectory(tempDir);
        try
        {
            string csprojPath = Path.Combine(tempDir, "PreLoadApp.csproj");
            string programPath = Path.Combine(tempDir, "Program.cs");

            const string v1 = """
                namespace PreLoadDemo;
                public static class Greeter
                {
                    public static string Hello() => "v1";
                    public static void Main() { }
                }
                """;
            const string v2 = """
                namespace PreLoadDemo;
                public static class Greeter
                {
                    public static string Hello() => "v2";
                    public static void Main() { }
                }
                """;

            File.WriteAllText(csprojPath, """
                <Project Sdk="Microsoft.NET.Sdk">
                  <PropertyGroup>
                    <OutputType>Exe</OutputType>
                    <TargetFramework>net11.0</TargetFramework>
                    <Nullable>enable</Nullable>
                    <DebugType>portable</DebugType>
                    <EmbedAllSources>true</EmbedAllSources>
                  </PropertyGroup>
                </Project>
                """);
            File.WriteAllText(programPath, v1);

            var build = new Process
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
            build.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            Assert.True(build.Start());
            string buildOut = build.StandardOutput.ReadToEnd();
            string buildErr = build.StandardError.ReadToEnd();
            Assert.True(build.WaitForExit(120_000), "dotnet build timed out");
            Assert.True(build.ExitCode == 0, $"dotnet build failed: {buildOut}\n{buildErr}");

            string appDll = Path.Combine(tempDir, "bin", "Debug", "net11.0", "PreLoadApp.dll");
            Assert.True(File.Exists(appDll), $"Expected {appDll}");

            // Simulate user editing the source file AFTER build completes, BEFORE LoadProject runs.
            File.WriteAllText(programPath, v2);

            using var session = new HotReloadSession();
            JsonObject loadRes = session.LoadProject(new JsonObject
            {
                ["assemblyPath"] = appDll,
                ["sourceFiles"] = new JsonArray(programPath)
            }, requestId: 1);

            Assert.True(HorizonBridgeProtocol.TryGetBool(loadRes, "ok", false), loadRes.ToJsonString());

            // Embedded PDB source recovered v1 cleanly, so ApplyFileEdit(v2) emits a real non-empty EnC delta.
            JsonObject deltaRes = session.ApplyFileEdit(new JsonObject
            {
                ["filePath"] = programPath,
                ["newText"] = v2
            }, requestId: 2);

            Assert.Equal("delta", HorizonBridgeProtocol.TryGetString(deltaRes, "type"));
            string? ilBase64 = HorizonBridgeProtocol.TryGetString(deltaRes, "ilDeltaBase64");
            Assert.False(string.IsNullOrEmpty(ilBase64));

            // Also verify SnapshotSources captures v1 pre-load so an un-embedded project built -> snapshot -> edited before LoadProject emits a valid delta
            using var snapSession = new HotReloadSession();
            File.WriteAllText(programPath, v1);
            JsonObject snapRes = snapSession.SnapshotSources(new JsonObject
            {
                ["sourceFiles"] = new JsonArray(programPath)
            }, requestId: 3);
            Assert.True(HorizonBridgeProtocol.TryGetBool(snapRes, "ok", false));
            Assert.Equal("sources_snapshotted", HorizonBridgeProtocol.TryGetString(snapRes, "type"));
            Assert.Equal(1, HorizonBridgeProtocol.TryGetInt32(snapRes, "count"));

            File.WriteAllText(programPath, v2);
            JsonObject loadSnapRes = snapSession.LoadProject(new JsonObject
            {
                ["assemblyPath"] = appDll,
                ["sourceFiles"] = new JsonArray(programPath)
            }, requestId: 4);
            Assert.True(HorizonBridgeProtocol.TryGetBool(loadSnapRes, "ok", false), loadSnapRes.ToJsonString());

            JsonObject deltaSnapRes = snapSession.ApplyFileEdit(new JsonObject
            {
                ["filePath"] = programPath,
                ["newText"] = v2
            }, requestId: 5);
            Assert.Equal("delta", HorizonBridgeProtocol.TryGetString(deltaSnapRes, "type"));
            Assert.False(string.IsNullOrEmpty(HorizonBridgeProtocol.TryGetString(deltaSnapRes, "ilDeltaBase64")));
        }
        finally
        {
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }

    [Fact]
    public void HotReloadSession_multi_project_ImplicitUsings_EnableDefaultCompileItems_and_baselineSources_work_end_to_end()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), "HorizonHrMultiProjTest_" + Guid.NewGuid().ToString("N")[..8]);
        Directory.CreateDirectory(tempDir);
        try
        {
            string appDir = Path.Combine(tempDir, "EntryApp");
            string libProjDir = Path.Combine(tempDir, "EntryApp.Game");
            string sharedDir = Path.Combine(tempDir, "Shared");
            string excludedDir = Path.Combine(sharedDir, "Excluded");
            Directory.CreateDirectory(appDir);
            Directory.CreateDirectory(libProjDir);
            Directory.CreateDirectory(sharedDir);
            Directory.CreateDirectory(excludedDir);

            string appCsproj = Path.Combine(appDir, "EntryApp.csproj");
            string libCsproj = Path.Combine(libProjDir, "EntryApp.Game.csproj");
            string programPath = Path.Combine(appDir, "Program.cs");
            string workerPath = Path.Combine(sharedDir, "Worker.cs");
            string excludedPath = Path.Combine(excludedDir, "Broken.cs");

            File.WriteAllText(libCsproj, """
                <Project Sdk="Microsoft.NET.Sdk">
                  <PropertyGroup>
                    <TargetFramework>net11.0</TargetFramework>
                    <AssemblyName>EntryApp.Lib</AssemblyName>
                    <ImplicitUsings>enable</ImplicitUsings>
                    <Nullable>enable</Nullable>
                    <DebugType>portable</DebugType>
                    <EnableDefaultCompileItems>false</EnableDefaultCompileItems>
                    <_Root>$(MSBuildThisFileDirectory)..\</_Root>
                  </PropertyGroup>
                  <ItemGroup>
                    <Compile Include="$(_Root)Shared\**\*.cs" Exclude="$(_Root)Shared\Excluded\**" />
                  </ItemGroup>
                </Project>
                """);

            File.WriteAllText(appCsproj, """
                <Project Sdk="Microsoft.NET.Sdk">
                  <PropertyGroup>
                    <OutputType>Exe</OutputType>
                    <TargetFramework>net11.0</TargetFramework>
                    <ImplicitUsings>enable</ImplicitUsings>
                    <Nullable>enable</Nullable>
                    <DebugType>portable</DebugType>
                    <EnableDefaultCompileItems>false</EnableDefaultCompileItems>
                  </PropertyGroup>
                  <ItemGroup>
                    <Compile Include="Program.cs" />
                    <ProjectReference Include="..\EntryApp.Game\EntryApp.Game.csproj" />
                  </ItemGroup>
                </Project>
                """);

            const string programV1 = """
                namespace MultiProjDemo;
                public static class Entry
                {
                    public static async Task<int> Main()
                    {
                        string msg = await Worker.RunAsync();
                        return msg.Length;
                    }
                }
                """;

            // Notice NO explicit `using System.Threading.Tasks;` — relies 100% on <ImplicitUsings>enable</ImplicitUsings>
            const string workerV1 = """
                namespace MultiProjDemo;
                public static class Worker
                {
                    public static Task<string> RunAsync() => Task.FromResult("v1");
                }
                """;

            const string workerV2 = """
                namespace MultiProjDemo;
                public static class Worker
                {
                    public static Task<string> RunAsync() => Task.FromResult("v2-hot");
                }
                """;

            File.WriteAllText(programPath, programV1);
            File.WriteAllText(workerPath, workerV1);
            // Invalid C# inside Excluded folder must NOT be compiled due to Exclude glob
            File.WriteAllText(excludedPath, "THIS IS INTENTIONALLY BROKEN CSHARP FOR EXCLUDE GLOB PROOF");

            var build = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = "dotnet",
                    Arguments = $"build \"{appCsproj}\" --nologo",
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = true,
                }
            };
            build.StartInfo.Environment["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            Assert.True(build.Start());
            string buildOut = build.StandardOutput.ReadToEnd();
            string buildErr = build.StandardError.ReadToEnd();
            Assert.True(build.WaitForExit(120_000), "dotnet build timed out");
            Assert.True(build.ExitCode == 0, $"dotnet build failed: {buildOut}\n{buildErr}");

            string entryDll = Path.Combine(appDir, "bin", "Debug", "net11.0", "EntryApp.dll");
            Assert.True(File.Exists(entryDll), $"Expected {entryDll}");

            // Simulate early edit AFTER build completes, BEFORE LoadProject runs, with NO EmbedAllSources:
            // pre-launch baselineSources preserves v1 so ApplyFileEdit diffs v1 -> v2 accurately!
            File.WriteAllText(workerPath, workerV2);

            using var session = new HotReloadSession();
            JsonObject loadRes = session.LoadProject(new JsonObject
            {
                ["assemblyPath"] = entryDll,
                ["projectPath"] = appCsproj,
                ["baselineSources"] = new JsonObject
                {
                    [programPath] = programV1,
                    [workerPath] = workerV1
                }
            }, requestId: 1);

            Assert.True(HorizonBridgeProtocol.TryGetBool(loadRes, "ok", false), loadRes.ToJsonString());
            string? entryModuleId = HorizonBridgeProtocol.TryGetString(loadRes, "moduleId");
            var modules = loadRes["modules"] as JsonArray;
            Assert.NotNull(modules);
            Assert.Equal(2, modules!.Count);

            // Apply edit to library file (reading newText = v2 from disk!) -> emits delta targeting EntryApp.Lib, NOT EntryApp!
            JsonObject deltaRes = session.ApplyFileEdit(new JsonObject
            {
                ["filePath"] = workerPath
            }, requestId: 2);

            Assert.Equal("delta", HorizonBridgeProtocol.TryGetString(deltaRes, "type"));
            Assert.Equal("EntryApp.Lib", HorizonBridgeProtocol.TryGetString(deltaRes, "assemblyName"));
            Assert.NotEqual(entryModuleId, HorizonBridgeProtocol.TryGetString(deltaRes, "moduleId"));
            Assert.False(string.IsNullOrEmpty(HorizonBridgeProtocol.TryGetString(deltaRes, "ilDeltaBase64")));
        }
        finally
        {
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }
}
