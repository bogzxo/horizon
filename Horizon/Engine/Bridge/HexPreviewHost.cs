using System.Numerics;

using Horizon.Core;
using Horizon.Graphics;
using Horizon.Input;
using Horizon.Platform;

namespace Horizon.Engine.Bridge;

/// <summary>
/// Headless embedded platform host for hosting a Horizon game inside Hex without creating an OS window.
/// Implements <see cref="IPlatformHost"/> and <see cref="IPlatformLoop"/>, provides an
/// <see cref="IPlatformOffscreenSurface"/> primary render target, accepts thread-safe input/focus/resize injections
/// from <see cref="HorizonBridgeAgent"/>, and forwards desktop audio with an atomic mute toggle when available.
/// </summary>
public sealed class HexPreviewHost : IPlatformHost, IPlatformLoop
{
    private readonly PlatformDispatcher dispatcher;
    private readonly AutoResetEvent wakeEvent = new(false);
    private readonly PreviewSurface surface;
    private readonly PreviewInput input;
    private readonly IPlatform? audioPlatform;

    private IPlatformEvents? events;
    private volatile bool stopRequested;
    private volatile bool audioMuted;
    private volatile bool disposed;

    private int width;
    private int height;
    private float displayScale = 1.0f;
    private volatile bool preferExternalMemory;
    private volatile bool preferHdr;
    private OffscreenReadbackHandler? frameSink;
    private Action<ExternalTextureHandle>? externalFrameSink;

    public HexPreviewHost(in PlatformHostRequest request, IPlatform? audioPlatform = null)
    {
        this.audioPlatform = audioPlatform;

        int initialW = (int)MathF.Round(request.Window.WindowSize.X);
        int initialH = (int)MathF.Round(request.Window.WindowSize.Y);
        width = initialW > 0 ? initialW : 1280;
        height = initialH > 0 ? initialH : 720;

        dispatcher = new PlatformDispatcher(() =>
        {
            if (!disposed)
                wakeEvent.Set();
        });

        surface = new PreviewSurface(this);
        input = new PreviewInput();
        State = new PlatformState(CurrentDisplay(), Focused: true, Minimized: false);
    }

    /// <summary>Whether audio output is muted for this preview session. Safe from any thread.</summary>
    public bool AudioMuted
    {
        get => audioMuted;
        set => audioMuted = value;
    }

    /// <summary>Whether the host has been asked to stop its <see cref="Run"/> loop.</summary>
    public bool IsStopRequested => stopRequested;

    /// <summary>Current preview pixel dimensions.</summary>
    public SurfaceSize CurrentSize => new((uint)Volatile.Read(ref width), (uint)Volatile.Read(ref height));

    /// <summary>Current display scale factor.</summary>
    public float DisplayScale => Volatile.Read(ref displayScale);

    /// <summary>Whether the host is currently focused.</summary>
    public bool IsFocused { get; private set; } = true;

    public PlatformFeatures Features => PlatformFeatures.FileSystem;
    public IPlatformWindow? Window => null;
    public IPlatformSurfaceAhead? SurfaceAhead => null;
    public IPlatformSurface Surface => surface;
    public IPlatformInput Input => input;
    public PlatformState State { get; }

    public bool IsPlatformThread => dispatcher.IsPlatformThread;

    /// <summary>Whether the preview session prefers zero-copy external Vulkan memory sharing.</summary>
    public bool PreferExternalMemory
    {
        get => preferExternalMemory;
        set => preferExternalMemory = value;
    }

    /// <summary>Whether the preview session prefers HDR (<c>Rgba16F</c>) offscreen targets.</summary>
    public bool PreferHdr
    {
        get => preferHdr;
        set => preferHdr = value;
    }

    /// <summary>Sets the callback invoked on the render thread when a completed offscreen frame is ready.</summary>
    public void SetFrameSink(OffscreenReadbackHandler? sink) =>
        Volatile.Write(ref frameSink, sink);

    /// <summary>Sets the callback invoked on the render thread when a zero-copy external GPU handle is ready.</summary>
    public void SetExternalFrameSink(Action<ExternalTextureHandle>? sink) =>
        Volatile.Write(ref externalFrameSink, sink);

    public IAudioOutput? CreateAudioOutput()
    {
        IAudioOutput? inner = audioPlatform?.CreateAudioOutput();
        return inner is null ? null : new MuteableAudioOutput(inner, () => audioMuted);
    }

    public void Attach(IPlatformEvents platformEvents)
    {
        ArgumentNullException.ThrowIfNull(platformEvents);
        events = platformEvents;
    }

    public void Initialize()
    {
        dispatcher.BindToCurrentThread();
    }

    public void Post(Action work)
    {
        ArgumentNullException.ThrowIfNull(work);
        dispatcher.Post(work);
    }

    public void Invoke(Action work)
    {
        ArgumentNullException.ThrowIfNull(work);
        dispatcher.Invoke(work);
    }

    public void Wake()
    {
        if (!disposed)
            wakeEvent.Set();
    }

    public void RequestClose()
    {
        if (disposed)
            return;

        if (!dispatcher.IsBound || dispatcher.IsPlatformThread)
        {
            CloseOnPlatformThread();
            return;
        }

        dispatcher.Post(CloseOnPlatformThread);
    }

    private void CloseOnPlatformThread()
    {
        if (events is null || events.MayClose())
        {
            stopRequested = true;
            if (!disposed)
                wakeEvent.Set();
        }
    }

    /// <summary>
    /// Injects a single <see cref="InputEvent"/> from any thread, marshalling delivery onto the platform thread in FIFO order.
    /// </summary>
    public void InjectInput(InputEvent ev)
    {
        if (disposed)
            return;

        if (!dispatcher.IsBound || dispatcher.IsPlatformThread)
        {
            DeliverInput(ev);
            return;
        }

        dispatcher.Post(() => DeliverInput(ev));
    }

    /// <summary>
    /// Injects a batch of <see cref="InputEvent"/>s from any thread onto the platform thread in original order.
    /// </summary>
    public void InjectInputBatch(IReadOnlyList<InputEvent> batch)
    {
        ArgumentNullException.ThrowIfNull(batch);
        if (disposed || batch.Count == 0)
            return;

        if (!dispatcher.IsBound || dispatcher.IsPlatformThread)
        {
            DeliverInputBatch(batch);
            return;
        }

        var copy = new InputEvent[batch.Count];
        for (int i = 0; i < batch.Count; i++)
            copy[i] = batch[i];
        dispatcher.Post(() => DeliverInputBatch(copy));
    }

    /// <summary>Updates the preview viewport pixel size and scale factor, raising <see cref="IPlatformEvents.DisplayChanged"/>.</summary>
    public void Resize(int newWidth, int newHeight, float scale = 1.0f)
    {
        if (disposed)
            return;

        int clampedW = Math.Max(1, newWidth);
        int clampedH = Math.Max(1, newHeight);
        float clampedScale = float.IsFinite(scale) ? Math.Clamp(scale, 0.25f, 8.0f) : 1.0f;

        if (!dispatcher.IsBound || dispatcher.IsPlatformThread)
        {
            ApplyResize(clampedW, clampedH, clampedScale);
            return;
        }

        dispatcher.Post(() => ApplyResize(clampedW, clampedH, clampedScale));
    }

    /// <summary>Updates preview focus state, raising <see cref="IPlatformEvents.FocusChanged"/> on the platform thread.</summary>
    public void SetFocus(bool focused)
    {
        if (disposed)
            return;

        if (!dispatcher.IsBound || dispatcher.IsPlatformThread)
        {
            ApplyFocus(focused);
            return;
        }

        dispatcher.Post(() => ApplyFocus(focused));
    }

    /// <summary>Drains all queued platform-thread work immediately. Intended for deterministic unit tests.</summary>
    public int DrainPending() => dispatcher.Drain();

    public void Run()
    {
        while (!stopRequested)
        {
            dispatcher.Drain();
            if (stopRequested)
                break;
            wakeEvent.WaitOne(10);
        }

        dispatcher.Drain();
    }

    public void PumpUntil(Task done)
    {
        ArgumentNullException.ThrowIfNull(done);
        while (!done.IsCompleted)
        {
            dispatcher.Drain();
            if (!done.IsCompleted)
                wakeEvent.WaitOne(5);
        }

        dispatcher.Drain();
    }

    public void Finish()
    {
        dispatcher.Drain();
        dispatcher.Close();
    }

    private void DeliverInput(in InputEvent ev)
    {
        input.Raise(ev);
        events?.InputHeard();
        events?.EventsProcessed();
    }

    private void DeliverInputBatch(IReadOnlyList<InputEvent> batch)
    {
        for (int i = 0; i < batch.Count; i++)
            input.Raise(batch[i]);
        events?.InputHeard();
        events?.EventsProcessed();
    }

    private void ApplyResize(int newWidth, int newHeight, float newScale)
    {
        bool changed = Volatile.Read(ref width) != newWidth
            || Volatile.Read(ref height) != newHeight
            || !Volatile.Read(ref displayScale).Equals(newScale);

        Volatile.Write(ref width, newWidth);
        Volatile.Write(ref height, newHeight);
        Volatile.Write(ref displayScale, newScale);

        if (changed)
            events?.DisplayChanged(CurrentDisplay(), resized: true);
    }

    private void ApplyFocus(bool focused)
    {
        if (IsFocused == focused)
            return;

        IsFocused = focused;
        events?.FocusChanged(focused);
    }

    private PlatformDisplay CurrentDisplay()
    {
        float w = Volatile.Read(ref width);
        float h = Volatile.Read(ref height);
        float scale = Volatile.Read(ref displayScale);
        var pixels = new Vector2(w, h);
        var points = scale > 0.0f ? pixels / scale : pixels;
        return new PlatformDisplay(pixels, pixels, points, pixels, new Vector2(scale, scale), scale);
    }

    public void Dispose()
    {
        if (disposed)
            return;
        disposed = true;
        stopRequested = true;
        dispatcher.Close();
        wakeEvent.Set();
        wakeEvent.Dispose();
    }

    private sealed class PreviewSurface(HexPreviewHost host) : IPlatformOffscreenSurface
    {
        public IReadOnlyList<string> VulkanInstanceExtensions => [];
        public bool IsAvailable => false;
        public SurfaceSize PixelSize => host.CurrentSize;
        public bool PreferExternalMemory => host.PreferExternalMemory;
        public bool PreferHdr => host.PreferHdr;

        public ulong CreateVulkanSurface(nint instance, Func<string, nint> instanceFunction) => 0;

        public void OnFrameCompleted(uint frameWidth, uint frameHeight, ReadOnlySpan<byte> rgbaTopDown) =>
            Volatile.Read(ref host.frameSink)?.Invoke(frameWidth, frameHeight, rgbaTopDown);

        public void OnExternalFrameCompleted(
            uint frameWidth,
            uint frameHeight,
            long generation,
            int transportKind,
            nint nativeHandle,
            int sourceProcessId,
            ulong allocationSize,
            int pixelFormat)
        {
            if (Volatile.Read(ref host.externalFrameSink) is not { } sink)
                return;

            sink(new ExternalTextureHandle(
                (ExternalMemoryTransportKind)transportKind,
                nativeHandle,
                sourceProcessId,
                allocationSize,
                frameWidth,
                frameHeight,
                (PixelFormat)pixelFormat,
                generation));
        }
    }

    private sealed class PreviewInput : IPlatformInput
    {
        private long packedPointer;
        private bool pointerCaptured;

        public event Action<InputEvent>? EventReceived;

        public Vector2 PointerPosition
        {
            get
            {
                long packed = Interlocked.Read(ref packedPointer);
                return new Vector2(BitConverter.Int32BitsToSingle((int)(packed >> 32)), BitConverter.Int32BitsToSingle((int)packed));
            }
        }

        public string ClipboardText { get; set; } = string.Empty;

        public void SetPointerCaptured(bool captured) => pointerCaptured = captured;

        public IPlatformGamepads? OpenGamepads() => null;

        public void Raise(in InputEvent ev)
        {
            if (ev.PointerKind == PointerKind.Mouse &&
                ev.Kind is InputEventKind.PointerDown or InputEventKind.PointerMove or InputEventKind.PointerUp)
            {
                long packed = ((long)BitConverter.SingleToInt32Bits(ev.Position.X) << 32)
                    | (uint)BitConverter.SingleToInt32Bits(ev.Position.Y);
                Interlocked.Exchange(ref packedPointer, packed);
            }

            EventReceived?.Invoke(ev);
        }
    }

    private sealed class MuteableAudioOutput(IAudioOutput inner, Func<bool> isMuted) : IAudioOutput
    {
        public AudioFormat Open(AudioFormat wanted) => inner.Open(wanted);

        public void Start(AudioRender render) => inner.Start(output =>
        {
            bool hasAudio = render(output);
            if (isMuted())
            {
                output.Clear();
                return false;
            }
            return hasAudio;
        });

        public void Pause() => inner.Pause();
        public void Resume() => inner.Resume();
        public void Dispose() => inner.Dispose();
    }
}
