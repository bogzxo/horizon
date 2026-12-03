using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

internal readonly record struct Win32PenSample(float Pressure, int TiltX, int TiltY, bool Barrel, bool Eraser)
{
    internal static Win32PenSample Decode(uint flags, uint mask, uint pressure, int tiltX, int tiltY, bool inContact) =>
        new(inContact && (mask & 1) != 0 ? Math.Min(pressure, 1024) / 1024f : 0f,
            (mask & 4) != 0 ? Math.Clamp(tiltX, -90, 90) : 0,
            (mask & 8) != 0 ? Math.Clamp(tiltY, -90, 90) : 0,
            (flags & 1) != 0, (flags & (2u | 4u)) != 0);

    internal InputEvent Event(InputEventKind kind, Vector2 position, int contactId) =>
        InputEvent.Pointer(kind, position, PointerKind.Pen, contactId, Barrel ? MouseButton.Right : MouseButton.Left)
            with { Pressure = Pressure, PenTilt = new Vector2(TiltX, TiltY), PenEraser = Eraser };
}

[SupportedOSPlatform("windows")]
internal sealed partial class Win32Pen(Action<InputEvent> publish)
{
    internal const int PointerType = 3;
    internal const uint Update = 0x0245, Down = 0x0246, Up = 0x0247, CaptureChanged = 0x024C;
    internal const int InContact = 0x0004, Cancelled = 0x8000;

    private readonly Dictionary<uint, InputEvent> contacts = [];
    private bool failed;

    internal bool Handle(uint message, uint pointer, int flags, Vector2 position, Func<int> nextContact)
    {
        if (failed)
            return false;

        if ((flags & Cancelled) != 0)
        {
            Cancel(pointer);
            return true;
        }

        if (!GetPointerPenInfo(pointer, out var info))
        {
            CancelAll();
            failed = true;
            Win32Report.Set("pen.enabled", false);
            Log.Warning("[Windows] Pen input reverted to mouse promotion after GetPointerPenInfo failed.");
            return false;
        }

        bool inContact = message == Down || (message != Up && (flags & InContact) != 0);
        var sample = Win32PenSample.Decode(info.PenFlags, info.PenMask, info.Pressure, info.TiltX, info.TiltY, inContact);
        switch (message)
        {
            case Down:
                Cancel(pointer);
                InputEvent down = sample.Event(InputEventKind.PointerDown, position, nextContact());
                contacts.Add(pointer, down);
                publish(down);
                break;
            case Update:
                if (!inContact)
                {
                    Cancel(pointer);
                    // Hover has no contact lifetime. Real contact IDs are positive.
                    publish(sample.Event(InputEventKind.PointerMove, position, -(int)pointer));
                }
                else if (contacts.TryGetValue(pointer, out var held))
                {
                    InputEvent move = sample.Event(InputEventKind.PointerMove, position, held.PointerId);
                    contacts[pointer] = move;
                    publish(move);
                }
                break;
            case Up:
                if (contacts.Remove(pointer, out var released))
                    publish(sample.Event(InputEventKind.PointerUp, position, released.PointerId));
                break;
        }

        if (Win32Report.Enabled)
            Win32Report.Set("pen.last", FormattableString.Invariant(
                $"{message:X4} pressure:{sample.Pressure:F3} tilt:{sample.TiltX},{sample.TiltY} barrel:{(sample.Barrel ? 1 : 0)} eraser:{(sample.Eraser ? 1 : 0)}"));
        return true;
    }

    internal bool Cancel(uint pointer)
    {
        if (!contacts.Remove(pointer, out var held))
            return false;

        publish(held with { Kind = InputEventKind.PointerCancel, Timestamp = System.Diagnostics.Stopwatch.GetTimestamp(), Pressure = 0 });
        return true;
    }

    internal void CancelAll()
    {
        foreach (uint pointer in contacts.Keys.ToArray())
            Cancel(pointer);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PointerInfo
    {
        public uint Type, Id, FrameId, Flags;
        public nint SourceDevice, Window;
        public Win32.POINT Pixel, Himetric, RawPixel, RawHimetric;
        public uint Time, HistoryCount;
        public int InputData;
        public uint KeyStates;
        public ulong PerformanceCount;
        public uint ButtonChangeType;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PointerPenInfo
    {
        public PointerInfo Pointer;
        public uint PenFlags, PenMask, Pressure, Rotation;
        public int TiltX, TiltY;
    }

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetPointerPenInfo(uint pointer, out PointerPenInfo info);
}
