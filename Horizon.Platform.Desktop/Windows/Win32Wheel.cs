using System.Diagnostics;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

internal readonly record struct Win32WheelDelta(float Notches, bool Precise)
{
    internal const int UnitsPerNotch = 120;
    internal const uint DefaultCount = 3, PageScroll = uint.MaxValue;

    internal static Win32WheelDelta Decode(nint wParam, bool horizontal, bool touchpad)
    {
        int units = (short)((wParam >> 16) & 0xFFFF);
        // GLFW reverses WM_MOUSEHWHEEL to match the engine's other platforms.
        return new((horizontal ? -units : units) / (float)UnitsPerNotch,
            touchpad || units % UnitsPerNotch != 0);
    }

    // Horizon's discrete scroll consumers already move three lines per notch.
    internal float Scale(uint count, float pagePoints) => count == PageScroll
        ? Notches * pagePoints / PreciseScroll.NotchPoints
        : Notches * count / DefaultCount;
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Wheel(Win32Window window)
{
    internal const uint Vertical = 0x020A, Horizontal = 0x020E;
    private const uint GetScrollLines = 0x0068, GetScrollChars = 0x006C;
    private const int TouchpadDevice = 0x10;

    private uint lines, chars;
    private bool enabled;

    internal void Refresh()
    {
        if (Failed)
            return;

        uint vertical = 0, horizontal = 0;
        if (!SystemParametersInfoW(GetScrollLines, 0, &vertical, 0) ||
            !SystemParametersInfoW(GetScrollChars, 0, &horizontal, 0))
        {
            Disable("SystemParametersInfoW");
            return;
        }

        lines = vertical;
        chars = horizontal;
        enabled = true;
        Win32Report.Set("wheel.lines", lines);
        Win32Report.Set("wheel.chars", chars);
        Win32Report.Set("wheel.provider", "win32");
    }

    internal bool Handle(uint message, nint wParam, nint lParam, bool touchpadHasContact)
    {
        if (!enabled)
            return false;

        // Posted messages have no hardware device. Windows may report an unavailable source.
        bool touchpad = GetCurrentInputMessageSource(out var source) && source.DeviceType == TouchpadDevice;
        if (touchpad && touchpadHasContact)
            return true;

        bool horizontal = message == Horizontal;
        var delta = Win32WheelDelta.Decode(wParam, horizontal, touchpad);
        uint count = horizontal ? chars : lines;
        if (Win32Report.Enabled)
        {
            string axis = horizontal ? "x" : "y";
            Win32Report.Set("wheel.last", FormattableString.Invariant(
                $"{axis}:{delta.Notches:F3} precise:{(delta.Precise ? 1 : 0)}"));
        }

        if (count == 0 || delta.Notches == 0)
            return true;

        var point = new Win32.POINT
        {
            X = (short)Win32.LoWord(lParam),
            Y = (short)Win32.HiWord(lParam)
        };
        if (!Win32.ScreenToClient(window.Handle, &point))
            return Disable("ScreenToClient");

        bool page = count == Win32WheelDelta.PageScroll;
        float pagePoints = 0;
        if (page)
        {
            Win32.RECT client;
            uint dpi = Win32.GetDpiForWindow(window.Handle);
            if (dpi == 0 || !Win32.GetClientRect(window.Handle, &client))
                return Disable("reading the window page size");

            // The input event has no page unit. Use the client extent in layout points.
            pagePoints = (horizontal ? client.Right - client.Left : client.Bottom - client.Top) * (96f / dpi);
        }

        float amount = delta.Scale(count, pagePoints);
        return window.RaiseInput(new InputEvent
        {
            Kind = InputEventKind.Scroll,
            Timestamp = Stopwatch.GetTimestamp(),
            Position = window.Window.PointerToPixels(new Vector2(point.X, point.Y)),
            ScrollX = horizontal ? amount : 0,
            ScrollY = horizontal ? 0 : amount,
            ScrollPrecise = delta.Precise || page
        });
    }

    private bool Disable(string call)
    {
        enabled = false;
        Failed = true;
        Win32Report.Set("wheel.provider", "glfw");
        Log.Warning($"[Windows] Wheel input reverted to GLFW after {call} failed.");
        return false;
    }

    internal bool Failed { get; private set; }

    [StructLayout(LayoutKind.Sequential)]
    private struct InputMessageSource
    {
        public int DeviceType;
        public int OriginId;
    }

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetCurrentInputMessageSource(out InputMessageSource source);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SystemParametersInfoW(uint action, uint param, uint* value, uint flags);
}
