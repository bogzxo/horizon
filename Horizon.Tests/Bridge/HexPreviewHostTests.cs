using System.Numerics;

using Horizon.Core;
using Horizon.Engine.Bridge;
using Horizon.Input;
using Horizon.Platform;

namespace Horizon.Tests.Bridge;

public class HexPreviewHostTests
{
    private static PlatformHostRequest DefaultRequest(int w = 800, int h = 600) =>
        new(WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(w, h) }, ApplicationBehaviour.None, ReadsGamepads: false);

    [Fact]
    public void Host_advertises_headless_offscreen_surface_and_no_window()
    {
        using var host = new HexPreviewHost(DefaultRequest(640, 360));
        host.Initialize();

        Assert.Null(host.Window);
        Assert.Null(host.SurfaceAhead);
        Assert.False(host.Surface.IsAvailable);
        Assert.IsAssignableFrom<IPlatformOffscreenSurface>(host.Surface);
        Assert.Empty(host.Surface.VulkanInstanceExtensions);
        Assert.Equal(new SurfaceSize(640, 360), host.Surface.PixelSize);
        Assert.Equal(0UL, host.Surface.CreateVulkanSurface(0, _ => 0));
        Assert.Null(host.CreateAudioOutput());
    }

    [Fact]
    public async Task Host_accepts_thread_safe_input_and_feeds_InputManager()
    {
        using var host = new HexPreviewHost(DefaultRequest(800, 600));
        var holder = new Holder();
        using var window = holder.AddComponent(new WindowManager(WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(800, 600) }, host));
        using var input = holder.AddComponent(new InputManager { ReadsGamepads = false });

        host.Initialize();
        input.Initialize();
        input.Enabled = true;

        var received = new List<InputEvent>();
        input.EventReceived += received.Add;

        // Inject from background thread while platform thread is bound
        await Task.Run(() =>
        {
            host.InjectInputBatch([
                InputEvent.KeyChange(Key.W, true),
                InputEvent.Pointer(InputEventKind.PointerMove, new Vector2(120, 80)),
                InputEvent.Pointer(InputEventKind.PointerDown, new Vector2(120, 80), PointerKind.Mouse, 0, MouseButton.Left),
                InputEvent.Typed("A")
            ]);
        });

        host.DrainPending();
        input.UpdateState(0.016f);

        Assert.True(input.Keyboard.IsDown(Key.W));
        Assert.True(input.Keyboard.WasPressed(Key.W));
        Assert.Equal(new Vector2(120, 80), input.Mouse.Position);
        Assert.True(input.Mouse.IsDown(MouseButton.Left));
        Assert.True(input.Mouse.WasPressed(MouseButton.Left));
        Assert.Contains(received, e => e.Kind == InputEventKind.Text && e.Text == "A");
    }

    [Fact]
    public async Task Host_resize_updates_surface_and_raises_display_changed_on_platform_thread()
    {
        using var host = new HexPreviewHost(DefaultRequest(800, 600));
        using var window = new WindowManager(WindowManagerConfiguration.Default1600x900 with { Mode = RunMode.Application, WindowSize = new Vector2(800, 600) }, host);
        host.Initialize();

        await Task.Run(() => host.Resize(1024, 576, 1.5f));
        host.DrainPending();

        Assert.Equal(new SurfaceSize(1024, 576), host.Surface.PixelSize);
        Assert.Equal(new Vector2(1024, 576), window.ViewportSize);
        Assert.Equal(1.5f, window.DisplayScale);

        await Task.Run(() => host.SetFocus(false));
        host.DrainPending();
        Assert.False(window.IsFocused);
    }

    [Fact]
    public async Task Platform_loop_runs_posted_work_respects_MayClose_and_shuts_down()
    {
        using var host = new HexPreviewHost(DefaultRequest(320, 240));
        using var window = new WindowManager(WindowManagerConfiguration.Default1600x900 with { WindowSize = new Vector2(320, 240) }, host);

        bool allowClose = false;
        window.CloseRequested = () => allowClose;

        int postedRan = 0;
        var loopStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var loopTask = Task.Run(() =>
        {
            host.Initialize();
            loopStarted.SetResult();
            host.Run();
        });

        await loopStarted.Task;
        host.Post(() => Interlocked.Increment(ref postedRan));

        // First close attempt vetoed by MayClose() == false
        host.RequestClose();
        await Task.Delay(30);
        Assert.False(loopTask.IsCompleted);
        Assert.Equal(1, Volatile.Read(ref postedRan));

        allowClose = true;
        host.RequestClose();
        await loopTask.WaitAsync(TimeSpan.FromSeconds(3));
        Assert.True(host.IsStopRequested);

        var done = Task.Delay(20);
        host.PumpUntil(done);
        host.Finish();
    }

    [Fact]
    public void Audio_wrapper_mutes_output_while_preserving_mixer_render()
    {
        var inner = new FakeAudioOutput();
        var request = DefaultRequest();
        using var host = new HexPreviewHost(request, new FakeAudioPlatform(inner));

        using IAudioOutput? output = host.CreateAudioOutput();
        Assert.NotNull(output);

        output!.Open(new AudioFormat(48000, 2, 4));
        output.Start(span =>
        {
            span.Fill(0.5f);
            return true;
        });

        float[] buf = new float[8];
        Assert.True(inner.Render!(buf));
        Assert.All(buf, s => Assert.Equal(0.5f, s));

        host.AudioMuted = true;
        Assert.False(inner.Render!(buf));
        Assert.All(buf, s => Assert.Equal(0.0f, s));

        host.AudioMuted = false;
        Assert.True(inner.Render!(buf));
        Assert.All(buf, s => Assert.Equal(0.5f, s));
    }

    private sealed class Holder : Entity;

    private sealed class FakeAudioPlatform(IAudioOutput output) : IPlatform
    {
        public IPlatformHost CreateHost(PlatformHostRequest request) => throw new NotSupportedException();
        public IAudioOutput? CreateAudioOutput() => output;
    }

    private sealed class FakeAudioOutput : IAudioOutput
    {
        public AudioRender? Render { get; private set; }
        public AudioFormat Open(AudioFormat wanted) => wanted;
        public void Start(AudioRender render) => Render = render;
        public void Pause() { }
        public void Resume() { }
        public void Dispose() { }
    }
}
