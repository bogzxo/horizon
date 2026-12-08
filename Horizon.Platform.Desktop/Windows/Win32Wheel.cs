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
        // Only touchpads are flagged precise; high-resolution and free-spin mouse wheels keep
        // their exact fractional notches while still routing through smooth wheel easing.
        return new((horizontal ? -units : units) / (float)UnitsPerNotch, touchpad);
    }

    // Horizon's discrete scroll consumers already move three lines per notch.
    internal float Scale(uint count) => count == PageScroll ? Notches : Notches * count / DefaultCount;
}

/// <summary>
/// Per-axis scroll speed tracker for fast-flung mouse wheels (such as free-spin MagSpeed wheels).
/// Returns 1x below <see cref="ThresholdNotchesPerSecond"/> so slow scrolling stays exact, and
/// smoothly accelerates above that threshold up to <see cref="MaxMultiplier"/>.
/// </summary>
internal struct Win32WheelFling
{
    internal const float ThresholdNotchesPerSecond = 8.0f;
    internal const float MaxMultiplier = 4.5f;
    internal const double IdleTimeoutSeconds = 0.14;
    internal const nint MkControl = 0x0008;

    private const float WindowSeconds = 0.08f;
    private const float MinDtSeconds = 0.004f;

    private long lastTicks;
    private float lastDelta;
    private float speed;

    internal static bool ShouldAccelerate(nint wParam, bool touchpad, bool page) =>
        !touchpad && !page && (wParam & MkControl) == 0;

    internal float Multiplier(float notches, long timestampTicks) =>
        Multiplier(notches, timestampTicks, Stopwatch.Frequency);

    internal float Multiplier(float notches, long timestampTicks, long frequency)
    {
        if (!float.IsFinite(notches) || notches == 0.0f || frequency <= 0)
            return 1.0f;

        if (lastTicks == 0)
        {
            lastTicks = timestampTicks;
            lastDelta = notches;
            speed = 0.0f;
            return 1.0f;
        }

        double dt = (timestampTicks - lastTicks) / (double)frequency;
        if (dt < 0.0 || dt > IdleTimeoutSeconds || notches * lastDelta < 0.0f)
        {
            lastTicks = timestampTicks;
            lastDelta = notches;
            speed = 0.0f;
            return 1.0f;
        }

        float clampedDt = MathF.Max((float)dt, MinDtSeconds);
        float instantSpeed = MathF.Abs(notches) / clampedDt;
        float alpha = 1.0f - MathF.Exp(-clampedDt / WindowSeconds);
        speed += (instantSpeed - speed) * alpha;
        lastTicks = timestampTicks;
        lastDelta = notches;

        if (speed <= ThresholdNotchesPerSecond)
            return 1.0f;

        float multiplier = 1.0f + 0.12f * MathF.Pow(speed - ThresholdNotchesPerSecond, 1.15f);
        return float.IsFinite(multiplier) ? Math.Clamp(multiplier, 1.0f, MaxMultiplier) : MaxMultiplier;
    }

    internal void Reset()
    {
        lastTicks = 0;
        lastDelta = 0.0f;
        speed = 0.0f;
    }
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Wheel(Win32Window window)
{
    internal const uint Vertical = 0x020A, Horizontal = 0x020E;
    private const uint GetScrollLines = 0x0068, GetScrollChars = 0x006C;
    private const int TouchpadDevice = 0x10;

    private uint lines, chars;
    private bool enabled;
    private Win32WheelFling verticalFling, horizontalFling;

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
        long timestamp = Stopwatch.GetTimestamp();
        float amount = delta.Scale(count);
        if (Win32WheelFling.ShouldAccelerate(wParam, touchpad, page))
        {
            ref Win32WheelFling fling = ref horizontal ? ref horizontalFling : ref verticalFling;
            amount *= fling.Multiplier(delta.Notches, timestamp);
        }

        return window.RaiseInput(new InputEvent
        {
            Kind = InputEventKind.Scroll,
            Timestamp = timestamp,
            Position = window.Window.PointerToPixels(new Vector2(point.X, point.Y)),
            ScrollX = horizontal ? amount : 0,
            ScrollY = horizontal ? 0 : amount,
            ScrollPrecise = delta.Precise && !page,
            ScrollByPage = page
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
