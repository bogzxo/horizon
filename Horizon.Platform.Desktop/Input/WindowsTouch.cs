using System.Collections.Concurrent;
using System.Diagnostics;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Fingers on a Windows touch screen, as the engine's touch events. GLFW only knows the mouse, and Windows turns a
/// finger into one for a window that doesn't say otherwise, which would have every tap be a click of the mouse and every
/// swipe a drag of it. So the window is subclassed (SetWindowSubclass, which sits in front of whatever procedure it has,
/// GLFW's or the custom frame's) and hears WM_POINTER itself. A finger's messages are taken and never go on, which is what
/// keeps Windows from making a mouse of them, and the mouse and touchpad go on. Pen input can opt in to native pointer events.
/// <para>
/// Windows hands out pointer ids again as soon as a finger lifts, so every contact gets one of its own that's never used
/// again, the way the Android host does. Positions come in screen pixels and go out in the pixels drawn into, the same
/// way the mouse's do. A cancelled contact (WM_POINTERCAPTURECHANGED, a cancelled up, the window losing the focus) is a
/// cancel, never an up, so nothing it held is clicked.
/// </para>
/// </summary>
[SupportedOSPlatform("windows")]
internal sealed class WindowsTouch : IInputSource, IDisposable
{
    private const uint WM_POINTERUPDATE = 0x0245, WM_POINTERDOWN = 0x0246, WM_POINTERUP = 0x0247, WM_POINTERCAPTURECHANGED = 0x024C;
    private const uint WM_KILLFOCUS = 0x0008, WM_ACTIVATEAPP = 0x001C, WM_CANCELMODE = 0x001F;
    private const int PT_TOUCH = 2;
    private const int POINTER_MESSAGE_FLAG_CANCELED = 0x8000;

    // Every live one by its window, so the other Windows integrations can raise their events through the source
    // DesktopInput already listens to (Win32Services.RaiseInput)
    private static readonly ConcurrentDictionary<nint, WindowsTouch> byWindow = new();

    private readonly nint window;
    private readonly Func<Vector2, Vector2> toPixels;
    private readonly Win32Subclass? subclass;
    private readonly Win32Pen? pen;
    private readonly Dictionary<uint, (int Id, Vector2 Position)> contacts = [];
    private int nextId = 1;

    public event Action<InputEvent>? EventReceived;

    /// <summary>How many fingers are down right now, for a check.</summary>
    public int Contacts => contacts.Count;

    /// <param name="window">The window's handle. Thread of the window, which is the only one its messages come on.</param>
    /// <param name="toPixels">From the window's points to the pixels drawn into, the mouse's conversion.</param>
    public WindowsTouch(nint window, Func<Vector2, Vector2> toPixels)
    {
        this.window = window;
        this.toPixels = toPixels;
        if (string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_PEN"), "on", StringComparison.OrdinalIgnoreCase))
            pen = new Win32Pen(input => EventReceived?.Invoke(input));

        subclass = Win32Subclass.Install(window, Win32Subclass.Ids.Touch, "touch and pen input", Procedure);
        Win32Report.Set("pen.enabled", pen is not null && Installed);
        if (window != 0)
            byWindow[window] = this;
    }

    /// <summary>
    /// Raises an event made by another integration from a window message to whoever listens to this window's touch,
    /// which is DesktopInput. Thread of the window. False when there's no such window or nobody listens yet.
    /// </summary>
    internal static bool TryRaise(nint window, InputEvent input)
    {
        if (!byWindow.TryGetValue(window, out WindowsTouch? touch) || touch.EventReceived is not { } listeners)
            return false;

        listeners(input);
        return true;
    }

    /// <summary>Whether the window is heard, false where Windows wouldn't have the subclass.</summary>
    public bool Installed => subclass?.Installed == true;

    private bool Procedure(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        switch (message)
        {
            case WM_POINTERDOWN or WM_POINTERUPDATE or WM_POINTERUP or WM_POINTERCAPTURECHANGED:
                uint pointer = (uint)(wParam & 0xFFFF);
                if (message == WM_POINTERCAPTURECHANGED)
                {
                    if (pen?.Cancel(pointer) == true)
                        return true;
                    if (!contacts.ContainsKey(pointer))
                        break;
                    End(pointer, cancelled: true, null, Stopwatch.GetTimestamp());
                    return true;
                }

                // A posted message without an active system pointer has no native touch or pen sample.
                if (!GetPointerType(pointer, out int type))
                    break;

                int flags = Win32.HiWord(wParam);
                if (type == Win32Pen.PointerType && pen is not null && TryClientPixels(lParam, out var position))
                    return pen.Handle(message, pointer, flags, position, NextContactId);
                if (type != PT_TOUCH || !TryClientPixels(lParam, out position))
                    break;

                Heard(message, pointer, flags, position);
                return true;

            // The window lost the keyboard or the app went to the back, the ups would never come
            case WM_KILLFOCUS:
            case WM_ACTIVATEAPP when wParam == 0:
            case WM_CANCELMODE:
                CancelAll();
                break;
        }

        return false;
    }

    private void Heard(uint message, uint pointer, int flags, Vector2 position)
    {
        long stamp = Stopwatch.GetTimestamp();
        switch (message)
        {
            case WM_POINTERDOWN:
                // A down for an id still held means its up got lost, it's ended first
                if (contacts.ContainsKey(pointer)) End(pointer, cancelled: true, position, stamp);
                int contact = NextContactId();
                contacts[pointer] = (contact, position);
                Publish(InputEventKind.PointerDown, position, contact, stamp);
                break;

            case WM_POINTERUPDATE:
                if (!contacts.TryGetValue(pointer, out var moved) || moved.Position == position) break;
                contacts[pointer] = (moved.Id, position);
                Publish(InputEventKind.PointerMove, position, moved.Id, stamp);
                break;

            case WM_POINTERUP:
                End(pointer, (flags & POINTER_MESSAGE_FLAG_CANCELED) != 0, position, stamp);
                break;
        }
    }

    private int NextContactId()
    {
        int id = nextId++;
        if (nextId == int.MaxValue) nextId = 1;
        return id;
    }

    private void End(uint pointer, bool cancelled, Vector2? position, long stamp)
    {
        if (!contacts.Remove(pointer, out var contact)) return;
        Publish(cancelled ? InputEventKind.PointerCancel : InputEventKind.PointerUp, position ?? contact.Position, contact.Id, stamp);
    }

    /// <summary>Every finger cancelled. Thread of the window.</summary>
    public void CancelAll()
    {
        long stamp = Stopwatch.GetTimestamp();
        foreach (uint pointer in contacts.Keys.ToArray())
            End(pointer, cancelled: true, null, stamp);
        pen?.CancelAll();
    }

    private void Publish(InputEventKind kind, Vector2 position, int id, long stamp) =>
        EventReceived?.Invoke(InputEvent.Pointer(kind, position, PointerKind.Touch, id) with { Timestamp = stamp });

    // A pointer message says where in screen pixels, which is turned into the window's and then the pixels drawn into
    private unsafe bool TryClientPixels(nint lParam, out Vector2 position)
    {
        var at = new Win32.POINT { X = (short)Win32.LoWord(lParam), Y = (short)Win32.HiWord(lParam) };
        if (!Win32.ScreenToClient(window, &at))
        {
            position = default;
            return false;
        }

        position = toPixels(new Vector2(at.X, at.Y));
        return true;
    }

    /// <summary>Lets go of the window. Thread of the window.</summary>
    public void Dispose()
    {
        CancelAll();
        byWindow.TryRemove(new KeyValuePair<nint, WindowsTouch>(window, this));
        subclass?.Dispose();
        EventReceived = null;
    }

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool GetPointerType(uint pointer, out int type);
}
