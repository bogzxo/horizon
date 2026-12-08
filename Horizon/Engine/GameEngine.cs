using System.Numerics;
using System.Runtime.InteropServices;

using Horizon.Logging;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Engine.Components;
using Horizon.Graphics;
using Horizon.Input;



namespace Horizon.Engine;

/// <summary>
/// The engine. It opens the window, keeps the scene that is on screen updated and drawn, and has everything a game reaches for.
/// A whole game starts like this.
/// <code><![CDATA[
/// using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with { WindowTitle = "My game" });
/// engine.Run<MainMenuScene>();
/// ]]></code>
/// Everything in a scene gets at it through <see cref="GameObject.Engine"/>, everything else through <see cref="Instance"/>.
/// </summary>
public class GameEngine : Entity
{
    /// <summary>
    /// What the engine was told to be when it was made.
    /// </summary>
    public GameEngineConfiguration Configuration { get; init; }

    /// <summary>
    /// The GPU as the engine draws with it, see <see cref="Horizon.Graphics.GraphicsDevice"/>. Everything that draws goes through this.
    /// </summary>
    public Horizon.Graphics.GraphicsDevice Graphics => Horizon.Graphics.GraphicsDevice.Current;

    public static GameEngine Instance { get; private set; } = null!;

    /// <summary>
    /// The camera of the scene that is on screen, or the one of the engine if the scene hasn't got one.
    /// </summary>
    public Camera ActiveCamera => SceneManager.ActiveScene?.ActiveCamera ?? DefaultCamera;

    /// <summary>
    /// The camera that is used while no scene says otherwise. It looks at the middle of the world, a unit a pixel.
    /// </summary>
    public Camera DefaultCamera { get; private set; } = null!;

    /// <summary>
    /// How long (in seconds) frames have been drawn for. This is the clock for anything that only animates what is seen.
    /// Kept in double precision, in single precision a clock in seconds can't tell milliseconds apart any more after a few hours.
    /// </summary>
    public double TotalTime { get; private set; }

    /// <summary>
    /// How long (in seconds) the game has been updated for. It stands still whenever the updates do.
    /// </summary>
    public double Runtime { get; private set; }

    public EngineEventHandler EventManager { get; }
    public ObjectManager ObjectManager { get; }
    public WindowManager WindowManager { get; }
    public SceneManager SceneManager { get; }

    /// <summary>
    /// Active IPC bridge to Hex when launched with <c>HORIZON_EDITOR_BRIDGE</c> set, null otherwise.
    /// </summary>
    public Bridge.HorizonBridgeAgent? BridgeAgent { get; }

    /// <summary>
    /// What the window shows until the first scene has something to draw, see <see cref="Engine.LoadingScreen"/>.
    /// Set it up before <see cref="Run()"/>.
    /// </summary>
    public LoadingScreen LoadingScreen { get; } = new();

    /// <summary>
    /// The keyboard, the mouse and the gamepads.
    /// </summary>
    public InputManager Input { get; }

    /// <summary>
    /// The speakers and what's playing on them, <c>Audio.Mixer.Play(sound)</c>. There whether or not there's a device,
    /// see <see cref="Horizon.Audio.AudioDevice"/>.
    /// </summary>
    public Horizon.Audio.AudioDevice Audio { get; }

    /// <summary>
    /// The scene that is on screen, null before the first one has been set.
    /// </summary>
    public Scene? Scene => SceneManager.CurrentInstance;

    /// <summary>
    /// How big what is drawn into is, in pixels.
    /// </summary>
    public Vector2 ViewportSize => WindowManager.ViewportSize;

    // Set this in the environment to "some/file.png@3" and a screenshot is saved three seconds in, for runs nobody is
    // watching (a headless test box, say). Without the @ it's two seconds
    private const string SCREENSHOT_VARIABLE = "HORIZON_SCREENSHOT";

    private string? scheduledScreenshot;
    private double scheduledScreenshotAt, scheduledScreenshotEvery;
    private int scheduledScreenshotsLeft, scheduledScreenshotsTaken;
    private string? requestedScreenshot;

    /// <summary>Where screenshots taken with <see cref="ScreenshotKey"/> go. Made if it isn't there.</summary>
    public string ScreenshotDirectory { get; set; } = "screenshots";

    /// <summary>The key that saves a screenshot of the window, null for none.</summary>
    public Horizon.Input.Key? ScreenshotKey { get; set; } = Horizon.Input.Key.F12;

    /// <summary>
    /// How long (in milliseconds) the GPU spent on the last frame it finished, as measured by a timer query around
    /// everything the engine drew. Zero until the first frame has been timed, and where the driver doesn't say.
    /// </summary>
    public double GpuFrameMs => Graphics.GpuFrameMilliseconds;

#if DEBUG
    /// <summary>
    /// The Skyline debugger, the menu bar over the game with the scene tree, the inspector and the rest behind it
    /// (Horizon.UI's SkylineDebugger). Only in a Debug build, a Release one hasn't got it at all, so whatever talks to it
    /// goes inside of an #if DEBUG as well. Null for a game without the UI.
    /// </summary>
    public IGameDebugger? Debugger { get; }

    /// <summary>
    /// How the debugger is made, said by Horizon.UI as it loads, the engine can't name it. The engine has the UI load
    /// for it to be said before it makes one.
    /// </summary>
    public static Func<GameObject>? DebuggerMaker { get; set; }

    // The debugger, if the UI is there to make one. Loading the UI's assembly runs its module initializer, which is
    // where it says how. Debug only, a Release build (and so an AOT one) never gets here
    [System.Diagnostics.CodeAnalysis.UnconditionalSuppressMessage("Trimming", "IL2026", Justification = "Debug builds only, never trimmed")]
    private static GameObject? MakeDebugger()
    {
        if (DebuggerMaker is null)
        {
            try
            {
                System.Runtime.CompilerServices.RuntimeHelpers.RunModuleConstructor(System.Reflection.Assembly.Load("Horizon.UI").ManifestModule.ModuleHandle);
            }
            catch (Exception e) when (e is FileNotFoundException or FileLoadException or BadImageFormatException)
            {
                // a game without the UI has no debugger
            }
        }

        return DebuggerMaker?.Invoke();
    }
#endif

    public GameEngine()
        : this(GameEngineConfiguration.Default) { }

    /// <summary>
    /// An engine with a window made the way a configuration says and everything else left as it comes.
    /// </summary>
    public GameEngine(in WindowManagerConfiguration window)
        : this(new GameEngineConfiguration { WindowConfiguration = window }) { }

    public GameEngine(in GameEngineConfiguration engineConfiguration)
    {
        Name = "Engine";

        Instance = GameObject.Engine = this;
        Configuration = engineConfiguration;

        // Before anything is compiled or loaded, the shaders' cache is the first to ask where things go
        if (Configuration.FilesBesideProgram)
            Horizon.Core.Platform.PlatformPaths.BesideProgram = true;

        Enabled = true;

        // What an entity makes on the GPU while it is set up belongs to the scene it is in, and to nobody if
        // it isn't in one. See Scene.Assets
        EntityLifecycle.Scope = static entity =>
        {
            for (Entity? at = entity; at is not null; at = at.Parent)
            {
                if (at is Scene scene)
                    return scene.Assets.Enter();
            }

            return Horizon.Content.AssetScope.EnterGlobal();
        };

        // In the order they get their turns. The input comes before anything that reads it
        EventManager = AddComponent<EngineEventHandler>();
        ObjectManager = AddComponent<ObjectManager>();
        // The platform first, a host of its own for this engine, which the audio is asked of and the window runs on.
        // When HORIZON_EDITOR_BRIDGE is set (and no custom IPlatform was explicitly injected), automatically boot
        // into the headless HexPreviewHost and attach HorizonBridgeAgent.
        var request = new Horizon.Platform.PlatformHostRequest(Configuration.WindowConfiguration, WindowManager.BehaviourOf(Configuration.WindowConfiguration), Configuration.Gamepads);
        Bridge.HexPreviewHost? previewHost = null;
        Horizon.Platform.IPlatformHost host;
        string? bridgeEndpoint = Configuration.Platform is null
            ? Environment.GetEnvironmentVariable(Bridge.HorizonBridgeAgent.ENVIRONMENT_VARIABLE)
            : null;
        if (!string.IsNullOrWhiteSpace(bridgeEndpoint))
        {
            previewHost = new Bridge.HexPreviewHost(request, Horizon.Platform.PlatformInstallation.Current);
            host = previewHost;
        }
        else
        {
            host = Horizon.Platform.PlatformInstallation.CreateHost(Horizon.Platform.PlatformInstallation.Resolve(Configuration.Platform), request);
        }

        Input = AddComponent<InputManager>(new() { ReadsGamepads = Configuration.Gamepads });
        Audio = Horizon.Audio.AudioDevice.For(open: Configuration.WindowConfiguration.Mode != RunMode.Application, host, openAsync: true);

#if DEBUG
        // Before the scenes, so it has had its say about the mouse and the keys by the time a scene reads them
        if (MakeDebugger() is { } debugger)
            Debugger = (IGameDebugger)AddEntity(debugger);
#endif

        SceneManager = AddEntity<SceneManager>();

        // The window manager bootstraps the lot. It calls Initialize(), Render(), UpdateState() and UpdatePhysics()
        WindowManager = AddComponent<WindowManager>(new(Configuration.WindowConfiguration, host));
        WindowManager.DeviceReady = ShowLoadingScreen;

        if (previewHost is not null && !string.IsNullOrWhiteSpace(bridgeEndpoint))
        {
            BridgeAgent = new Bridge.HorizonBridgeAgent(this, previewHost, bridgeEndpoint);
            BridgeAgent.Start();
        }

        // An application (an editor, a tool) is up in a fraction of a second, its loading screen a frame or two: the
        // engine's picture was read, decoded and kept decoded in the cache for that, the colour alone does as well. A
        // program that wants a picture still says so
        if (Configuration.WindowConfiguration.Mode == RunMode.Application)
            LoadingScreen.Image = null;

        if (Environment.GetEnvironmentVariable(SCREENSHOT_VARIABLE) is { Length: > 0 } wanted)
        {
            // file.png@3 for one at three seconds, file.png@3+8x0.5 for eight of them half a second apart from
            // three seconds on, numbered before the extension, which is how a flicker gets caught in the act
            int at = wanted.LastIndexOf('@');
            scheduledScreenshot = at > 0 ? wanted[..at] : wanted;
            string when = at > 0 ? wanted[(at + 1)..] : "2";
            int plus = when.IndexOf('+');
            string start = plus > 0 ? when[..plus] : when;
            scheduledScreenshotAt = double.TryParse(start, System.Globalization.CultureInfo.InvariantCulture, out double seconds) ? seconds : 2.0;
            if (plus > 0 && when[(plus + 1)..].Split('x') is { Length: 2 } series &&
                int.TryParse(series[0], out scheduledScreenshotsLeft) &&
                double.TryParse(series[1], System.Globalization.CultureInfo.InvariantCulture, out scheduledScreenshotEvery))
            {
                scheduledScreenshotsLeft = Math.Max(scheduledScreenshotsLeft, 1);
            }
            else
            {
                scheduledScreenshotsLeft = 1;
            }
        }
    }

    /// <summary>
    /// Saves what the window shows at the end of the next frame as a PNG. From any thread, the file is written off
    /// the render thread once the pixels are read.
    /// </summary>
    public void CaptureScreenshot(string path) => Interlocked.Exchange(ref requestedScreenshot, path);

    // Who's waiting for the pixels of the next frame, see CapturePixels
    private readonly System.Collections.Concurrent.ConcurrentQueue<TaskCompletionSource<ImagePixels>> pixelsWanted = new();

    /// <summary>
    /// What the window shows at the end of the next frame, as its pixels top row first, for whoever wants them in memory
    /// rather than in a file (Hex's tools for agents send them down a pipe). From any thread. A frame is asked for, so an
    /// application that only draws on a change still draws one.
    /// </summary>
    public Task<ImagePixels> CapturePixels()
    {
        var waiting = new TaskCompletionSource<ImagePixels>(TaskCreationOptions.RunContinuationsAsynchronously);
        pixelsWanted.Enqueue(waiting);
        WindowManager.RequestFrames(0.2);
        WindowManager.Wake();
        return waiting.Task;
    }

    /// <summary>Helper method to read the frame back for everybody waiting on CapturePixels, at the end of a frame on the render thread.</summary>
    private void HandOverPixels()
    {
        int width = (int)WindowManager.ViewportSize.X, height = (int)WindowManager.ViewportSize.Y;
        if (width <= 0 || height <= 0)
            return;

        var waiting = new List<TaskCompletionSource<ImagePixels>>();
        while (pixelsWanted.TryDequeue(out var one))
            waiting.Add(one);

        if (waiting.Count == 0)
            return;

        var pixels = new byte[width * height * 4];
        WindowManager.Scaling.FinishScene();
        Graphics.BindWindow();
        Graphics.ReadPixels(0, 0, (uint)width, (uint)height, pixels);

        // Turned the right way up in place off the render thread, the pixels come out bottom row first
        Task.Run(() =>
        {
            FlipRowsInPlace(pixels, width, height);

            var picture = new ImagePixels(width, height, pixels);
            foreach (var one in waiting)
                one.TrySetResult(picture);
        });
    }

    /// <summary>
    /// Helper method to flip an RGBA8 pixel buffer vertically in place using a single pooled scratch row,
    /// avoiding a second full-frame allocation.
    /// </summary>
    internal static void FlipRowsInPlace(byte[] pixels, int width, int height)
    {
        if (width <= 0 || height <= 1)
            return;

        int row = width * 4;
        if (pixels.Length < row * height)
            return;

        byte[] scratch = System.Buffers.ArrayPool<byte>.Shared.Rent(row);
        try
        {
            int half = height / 2;
            for (int y = 0; y < half; y++)
            {
                int top = y * row;
                int bottom = (height - 1 - y) * row;
                Buffer.BlockCopy(pixels, top, scratch, 0, row);
                Buffer.BlockCopy(pixels, bottom, pixels, top, row);
                Buffer.BlockCopy(scratch, 0, pixels, bottom, row);
            }
        }
        finally
        {
            System.Buffers.ArrayPool<byte>.Shared.Return(scratch);
        }
    }

    /// <summary>
    /// Helper method to read the frame back and write it out, at the end of a frame on the render thread.
    /// </summary>
    private void TakeScreenshot(string path)
    {
        int width = (int)WindowManager.ViewportSize.X, height = (int)WindowManager.ViewportSize.Y;
        if (width <= 0 || height <= 0) return;

        var pixels = new byte[width * height * 4];
        WindowManager.Scaling.FinishScene();
        Graphics.BindWindow();
        Graphics.ReadPixels(0, 0, (uint)width, (uint)height, pixels);

        // Encoding a PNG takes a while, which is not the render thread's problem
        Task.Run(() =>
        {
            try
            {
                string? directory = Path.GetDirectoryName(path);
                if (!string.IsNullOrEmpty(directory)) Directory.CreateDirectory(directory);

                // The pixels come out bottom row first, a picture starts at the top
                ImageFile.SavePng(path, pixels, (int)width, (int)height, bottomUp: true);
                Log.Info($"[Engine] Screenshot saved to {path}.");
            }
            catch (Exception e)
            {
                Log.Error($"[Engine] The screenshot couldn't be saved to {path}: {e.Message}");
            }
        });
    }

    /// <summary>
    /// Helper method to put the loading screen in the window, the moment there is a device to draw it with.
    /// </summary>
    private void ShowLoadingScreen() => LoadingScreen.Present(Graphics, WindowManager.ViewportSize);

    /// <summary>
    /// Has a scene take over from the one that is on screen, the way the scene manager is set to do it. From any thread.
    /// </summary>
    public void SetScene(Scene scene)
    {
        SceneManager.SetScene(scene);
    }

    /// <summary>
    /// Changes the scene through a transition of its own (or with a hard cut, for null), whatever the scene manager is set to.
    /// </summary>
    public void SetScene(Scene scene, SceneTransition? transition)
    {
        SceneManager.SetScene(scene, transition);
    }

    /// <summary>
    /// Has a new scene of a kind take over from the one that is on screen.
    /// </summary>
    public void SetScene<TScene>() where TScene : Scene, new()
    {
        SceneManager.SetScene(new TScene());
    }

    public override void Initialize()
    {
        base.Initialize();
        DefaultCamera = AddEntity(new Camera2D(WindowManager.ViewportSize));

        Graphics.OnDebugMessage(OnDebugMessage);
    }

    /// <summary>
    /// Called by the graphics backend when it has something to say about what it was asked to do.
    /// </summary>
    private static void OnDebugMessage(string message, DebugLevel severity, int id)
    {
        if (severity == DebugLevel.Note)
            return;

        LogLevel level = severity switch
        {
            DebugLevel.High => LogLevel.Error,
            DebugLevel.Medium => LogLevel.Warning,
            _ => LogLevel.Info
        };

        Log.Write(level, $"{message} ({severity}, {id})");
    }

    public override void UpdatePhysics(float dt)
    {
        EventManager.PrePhysics?.Invoke(dt);
        base.UpdatePhysics(dt);
        EventManager.PostPhysics?.Invoke(dt);
    }

    private float _pendingStepRenderDt;

    internal void AdvanceRuntime(float dt, bool steppedWhilePaused = false)
    {
        Runtime += dt;
        if (steppedWhilePaused)
        {
            TotalTime += dt;
            _pendingStepRenderDt += dt;
        }
    }

    internal void ClearPendingStepRenderDt() => _pendingStepRenderDt = 0.0f;

    public override void UpdateState(float dt)
    {
        if (ScreenshotKey is { } key && Input.Keyboard.WasPressed(key))
            CaptureScreenshot(Path.Combine(ScreenshotDirectory, $"{DateTime.Now:yyyyMMdd-HHmmss-fff}.png"));

        EventManager.PreState?.Invoke(dt);
        base.UpdateState(dt);
        EventManager.PostState?.Invoke(dt);
    }

    public override void Render(float dt)
    {
        float sceneRenderDt = SceneManager.Paused ? 0.0f : dt * SceneManager.TimeScale;
        TotalTime += sceneRenderDt;
        float cameraDt = sceneRenderDt;
        if (SceneManager.Paused && _pendingStepRenderDt > 0.0f)
        {
            cameraDt = _pendingStepRenderDt;
            _pendingStepRenderDt = 0.0f;
        }

        EventManager.PreRender?.Invoke(dt);

        var graphics = Graphics;
        Vector2 drawn = WindowManager.Scaling.TargetSize;
        graphics.SetViewport(0, 0, (uint)drawn.X, (uint)drawn.Y);
        graphics.Clear(Horizon.Graphics.ClearTargets.All);

        // The camera every shader draws through, bound for the frame. Whoever draws says which camera, see CameraBlock.Use
        Horizon.Rendering.CameraBlock.BeginFrame(drawn, cameraDt);

        // Still under everything until the first scene draws. The frame a scene is set up on and the ones before
        // it has had a tick have nothing of it in them, and would be a blink of black between the two
        if (LoadingScreen.IsUp)
        {
            if (SceneManager.IsStarting)
                LoadingScreen.Draw(drawn);
            else
                LoadingScreen.IsUp = false;
        }

        // Whatever is drawn outside of a scene makes what it makes on the GPU for everybody, the same as when it's
        // set up (see EntityLifecycle.Scope above). An overlay on the engine that makes its layer the first time it's
        // drawn mustn't have it count as a leftover of whichever scene was on then. Scenes draw in their own scope
        using (Horizon.Content.AssetScope.EnterGlobal())
            base.Render(dt);

#if DEBUG
        // Over everything, the debugger draws last whatever was added to the engine after it. While it is up
        // it takes the frame as it is now and shows it in a part of the window
        Debugger?.Draw(dt);
#endif

        Horizon.Rendering.CameraBlock.EndFrame();

        if (scheduledScreenshot is { } scheduled && TotalTime >= scheduledScreenshotAt)
        {
            if (scheduledScreenshotsLeft > 1)
            {
                // One of a series, numbered, the next one is due a little later
                string numbered = Path.Combine(Path.GetDirectoryName(scheduled) ?? string.Empty, $"{Path.GetFileNameWithoutExtension(scheduled)}_{scheduledScreenshotsTaken:000}{Path.GetExtension(scheduled)}");
                scheduledScreenshotsTaken++;
                scheduledScreenshotsLeft--;
                scheduledScreenshotAt += scheduledScreenshotEvery;
                CaptureScreenshot(numbered);
            }
            else
            {
                scheduledScreenshot = null;
                CaptureScreenshot(scheduledScreenshotsTaken > 0 ? Path.Combine(Path.GetDirectoryName(scheduled) ?? string.Empty, $"{Path.GetFileNameWithoutExtension(scheduled)}_{scheduledScreenshotsTaken:000}{Path.GetExtension(scheduled)}") : scheduled);
            }
        }

        if (Interlocked.Exchange(ref requestedScreenshot, null) is { } path)
            TakeScreenshot(path);

        if (!pixelsWanted.IsEmpty)
            HandOverPixels();

        EventManager.PostRender?.Invoke(dt);
    }

    protected override void DisposeOther()
    {
        try
        {
            BridgeAgent?.Dispose();
            Audio.Dispose();
            Logger.Dispose();
            Horizon.Rendering.Text.GlyphAtlas.Shared.ResetForShutdown();
            Horizon.Rendering.Text.GlyphAtlas.Subpixel.ResetForShutdown();
        }
        finally
        {
            if (ReferenceEquals(Instance, this))
                Instance = null!;
            if (ReferenceEquals(GameObject.Engine, this))
                GameObject.Engine = null!;
        }
    }

    /// <summary>
    /// Opens the window and runs the game until it is closed.
    /// </summary>
    public virtual void Run() => WindowManager.Run();

    /// <summary>
    /// Opens the window with a scene on screen and runs the game until it is closed.
    /// </summary>
    /// <param name="transition">How the scene comes in, null for a hard cut.</param>
    public void Run(Scene scene, SceneTransition? transition = null)
    {
        SceneManager.SetScene(scene, transition ?? SceneManager.Transition);
        Run();
    }

    /// <summary>
    /// Opens the window with a new scene of a kind on screen and runs the game until it is closed.
    /// </summary>
    public void Run<TScene>() where TScene : Scene, new() => Run(new TScene());

    /// <summary>
    /// Gets the game going on a platform that's called back by its system (an Android activity) and returns, the
    /// calling thread being the platform's. <see cref="StopAsync"/> stops it again, see <see cref="WindowManager.Start"/>.
    /// </summary>
    public void Start(Scene scene, SceneTransition? transition = null)
    {
        SceneManager.SetScene(scene, transition ?? SceneManager.Transition);
        WindowManager.Start();
    }

    /// <summary>
    /// Stops the frames and the simulation without blocking whoever asks, see <see cref="WindowManager.StopAsync"/>. The
    /// engine is disposed on the platform's thread once it is done.
    /// </summary>
    public Task StopAsync() => WindowManager.StopAsync();

    /// <summary>
    /// Closes the window, which is the end of <see cref="Run()"/>. From any thread.
    /// </summary>
    public void Exit() => WindowManager.Close();

}
