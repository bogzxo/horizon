using System.Numerics;

using Horizon.Input;

using Silk.NET.Input;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The keyboard, the mouse and the clipboard of a desktop window, as the engine's input. The events come from
/// <see cref="SilkInputSource"/>, the capture and the clipboard are asked of the window's devices on its thread.
/// </summary>
internal sealed class DesktopInput : IPlatformInput, IDisposable
{
    private readonly DesktopHost host;
    private readonly IInputContext context;
    private readonly Func<Vector2, Vector2> toPixels;
    private readonly SilkInputSource source;

    // Fingers on a Windows touch screen, which GLFW would only ever hand over as the mouse
    private readonly WindowsTouch? touch;

    // Native Linux laptop touchpad scroll/phase and gesture monitors (Wayland wl_pointer + zwp_pointer_gestures_v1, or X11 XI 2.4)
    private readonly WaylandTouchpad? waylandTouchpad;
    private readonly X11Touchpad? x11Touchpad;

    private TextInputContext? textInputContext;

    // Last candidate rectangle sent to the platform.
    private int lastImeX = int.MinValue, lastImeY, lastImeW, lastImeH;

    public DesktopInput(DesktopHost host, IInputContext context, Func<Vector2, Vector2> toPixels, nint windowHandle = 0, nint cocoaWindow = 0, nint sdlWindow = 0)
    {
        this.host = host;
        this.context = context;
        this.toPixels = toPixels;
        source = new SilkInputSource(context, toPixels);
        if (OperatingSystem.IsMacOS() && DesktopWindow.UsesSdl && cocoaWindow != 0)
        {
            MacGestures.Install(cocoaWindow, input =>
            {
                source.Raise(input.HasGesturePosition ? input with { Position = toPixels(input.Position) } : input);
                host.Events.InputHeard();
            });
            // Heard as input, as the wheel is, which wakes an application gone quiet. The fingers coming off a stretch
            // held still say nothing to SDL, and without it the spring back waited for the next slow tick and leapt
            source.ScrollHeard = WakeForMacScroll;
            MacScrollWatch.Monitor(cocoaWindow, source.Raise);
        }
        if (OperatingSystem.IsLinux() && DesktopWindow.UsesSdl && sdlWindow != 0)
        {
            Action<InputEvent> onLinuxTouchpad = input =>
            {
                source.Raise(input);
                host.Events.InputHeard();
            };
            waylandTouchpad = WaylandTouchpad.TryCreate(sdlWindow, onLinuxTouchpad);
            if (waylandTouchpad is null)
                x11Touchpad = X11Touchpad.TryCreate(sdlWindow, onLinuxTouchpad);
        }
        if (OperatingSystem.IsWindows() && windowHandle != 0) touch = new WindowsTouch(windowHandle, toPixels);
    }

    private void WakeForMacScroll(ScrollPhase phase)
    {
        if (phase is ScrollPhase.Momentum or ScrollPhase.MomentumEnded)
            host.Events.Wake();
        else
            host.Events.InputHeard();
    }

    public event Action<InputEvent>? EventReceived
    {
        add
        {
            source.EventReceived += value;
            if (touch is not null && OperatingSystem.IsWindows()) touch.EventReceived += value;
        }
        remove
        {
            source.EventReceived -= value;
            if (touch is not null && OperatingSystem.IsWindows()) touch.EventReceived -= value;
        }
    }

    // A Mac says where the pointer is in points, everything in the engine goes by the pixels that are drawn into
    public Vector2 PointerPosition => context.Mice.Count > 0 ? toPixels(context.Mice[0].Position) : Vector2.Zero;

    /// <summary>Locks the pointer or lets it go, raw where the system has that and hidden in the window where not. Thread of the window.</summary>
    public void SetPointerCaptured(bool captured)
    {
        foreach (IMouse mouse in context.Mice)
        {
            ICursor cursor = mouse.Cursor;
            CursorMode mode = !captured ? CursorMode.Normal
                : cursor.IsSupported(CursorMode.Raw) ? CursorMode.Raw
                : CursorMode.Disabled;

            if (cursor.IsSupported(mode)) cursor.CursorMode = mode;
        }
    }

    // Bounded wait for cross-thread clipboard marshalling so shutdown or modal OS loops never deadlock
    private const int CLIPBOARD_TIMEOUT_MS = 250;

    public string ClipboardText
    {
        get
        {
            if (host.IsPlatformThread)
                return ReadClipboardOnPlatformThread();

            return host.TryInvoke(ReadClipboardOnPlatformThread, CLIPBOARD_TIMEOUT_MS, out string? text)
                ? text ?? string.Empty
                : string.Empty;
        }
        set
        {
            string text = value ?? string.Empty;
            if (host.IsPlatformThread)
            {
                WriteClipboardOnPlatformThread(text);
                return;
            }

            WriteClipboardOffThread(text);
        }
    }

    private string ReadClipboardOnPlatformThread()
    {
        if (context.Keyboards.Count == 0)
            return string.Empty;

        try
        {
            return context.Keyboards[0].ClipboardText ?? string.Empty;
        }
        catch
        {
            return string.Empty;
        }
    }

    private void WriteClipboardOnPlatformThread(string value)
    {
        if (context.Keyboards.Count == 0)
            return;

        try
        {
            context.Keyboards[0].ClipboardText = value;
        }
        catch
        {
        }
    }

    private void WriteClipboardOffThread(string value) =>
        host.TryInvoke(() => WriteClipboardOnPlatformThread(value), CLIPBOARD_TIMEOUT_MS);

    public IPlatformGamepads? OpenGamepads() => host.OpenGamepads(context);

    public void SetTextInputContext(object owner, TextInputContext? context)
    {
        if (context is null && !ReferenceEquals(textInputContext?.Owner, owner))
            return;

        textInputContext = context;
        if (context is not null)
            SetCandidateRect(context.Caret);

        if (OperatingSystem.IsMacOS() && DesktopWindow.UsesSdl)
            host.Post(() => { if (OperatingSystem.IsMacOS()) MacTextInputClient.Publish(context); });
    }

    public void SetTextInputActive(bool active)
    {
        if (OperatingSystem.IsWindows())
            Win32Services.TextInputActive?.Invoke(active);
    }

    public bool ShowTextDefinition(string word, Vector2 point)
    {
        if (!OperatingSystem.IsMacOS() || !DesktopWindow.UsesSdl)
            return false;
        host.Post(() => { if (OperatingSystem.IsMacOS()) MacTextInputClient.ShowDefinition(word, point); });
        return true;
    }

    public void DescribeTextInput(Action<string> report)
    {
        if (OperatingSystem.IsMacOS() && DesktopWindow.UsesSdl)
            host.Post(() => { if (OperatingSystem.IsMacOS()) report(MacTextInputClient.Describe()); });
        else
            report("No focused Cocoa text client.");
    }

    public void SetTextInputRect(int x, int y, int width, int height) =>
        SetCandidateRect(new TextInputRect(x, y, width, height));

    private void SetCandidateRect(TextInputRect rect)
    {
        Vector2 origin = new(rect.X, rect.Y);
        Vector2 size = new(rect.Width, rect.Height);
        if (OperatingSystem.IsWindows())
        {
            origin = toPixels(origin);
            size = toPixels(size);
        }

        SetCandidateRect((int)MathF.Round(origin.X), (int)MathF.Round(origin.Y),
            Math.Max(1, (int)MathF.Round(size.X)), Math.Max(1, (int)MathF.Round(size.Y)));
    }

    private void SetCandidateRect(int x, int y, int width, int height)
    {
        if (!DesktopWindow.UsesSdl && !OperatingSystem.IsWindows())
            return;

        if (x == lastImeX && y == lastImeY && width == lastImeW && height == lastImeH)
            return;

        lastImeX = x;
        lastImeY = y;
        lastImeW = width;
        lastImeH = height;

        if (OperatingSystem.IsWindows())
            Win32Services.TextInputRect?.Invoke(x, y, width, height);
        else if (host.IsPlatformThread)
            SdlTextEditing.SetTextInputRect(x, y, width, height);
        else
            host.Post(() => SdlTextEditing.SetTextInputRect(x, y, width, height));
    }

    /// <summary>How many fingers are on a Windows touch screen right now, null where they aren't heard. For a check.</summary>
    public int? TouchContacts => OperatingSystem.IsWindows() && touch?.Installed == true ? touch.Contacts : null;

    public void Dispose()
    {
        if (OperatingSystem.IsLinux())
        {
            waylandTouchpad?.Dispose();
            x11Touchpad?.Dispose();
        }
        source.Dispose();
        if (OperatingSystem.IsWindows()) touch?.Dispose();
    }
}
