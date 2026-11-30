using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Taskbar(nint hwnd) : IDisposable
{
    private static readonly Guid ClassId = new("56FDF344-FD6D-11D0-958A-006097C9A090");
    private static readonly Guid InterfaceId = new("EA1AFB91-9E28-4B86-90E9-9E9F8A5EEFAF");
    private const int IconSize = 16;
    private const ulong ProgressTotal = 10_000;
    private nint taskbar;
    private (AttentionProgress State, ulong Value) progress;
    private string? badge;
    private bool disabled, progressFailed, badgeFailed;

    internal void Ready()
    {
        if (disabled)
            return;

        // Explorer can recreate the taskbar button. Republish the last state on each creation.
        Win32Com.Release(ref taskbar);
        int hr = Win32Com.CreateInstance(ClassId, InterfaceId, out taskbar);
        if (hr >= 0)
            hr = Win32Com.Call(taskbar, 3); // ITaskbarList::HrInit
        if (hr < 0)
        {
            disabled = true;
            Win32Com.Release(ref taskbar);
            Win32Report.Set("shell.taskbar", $"0x{hr:X8}");
            Log.Warning($"[Windows] Taskbar integration disabled (0x{hr:X8}).");
            return;
        }

        Win32Report.Set("shell.taskbar", "ready");
        ApplyProgress();
        ApplyBadge();
    }

    internal void SetProgress(AttentionProgress state, double fraction)
    {
        var next = (state, ProgressValue(state, fraction));
        if (progress == next)
            return;
        progress = next;
        ApplyProgress();
    }

    internal void SetBadge(string? label)
    {
        if (badge == label)
            return;
        badge = label;
        ApplyBadge();
    }

    internal static ulong ProgressValue(AttentionProgress state, double fraction) =>
        state is AttentionProgress.None or AttentionProgress.Indeterminate || double.IsNaN(fraction)
            ? 0
            : (ulong)Math.Round(Math.Clamp(fraction, 0, 1) * ProgressTotal);

    internal static uint ProgressFlag(AttentionProgress state) => state switch
    {
        AttentionProgress.Indeterminate => 1,
        AttentionProgress.Normal => 2,
        AttentionProgress.Error => 4,
        AttentionProgress.Paused => 8,
        _ => 0,
    };

    private void ApplyProgress()
    {
        if (taskbar == 0 || progressFailed)
            return;

        var (state, value) = progress;
        var setState = (delegate* unmanaged[Stdcall]<nint, nint, uint, int>)Win32Com.Method(taskbar, 10);
        int hr = setState(taskbar, hwnd, ProgressFlag(state));
        if (hr >= 0 && state is AttentionProgress.Normal or AttentionProgress.Error or AttentionProgress.Paused)
        {
            var setValue = (delegate* unmanaged[Stdcall]<nint, nint, ulong, ulong, int>)Win32Com.Method(taskbar, 9);
            hr = setValue(taskbar, hwnd, value, ProgressTotal);
        }

        progressFailed = !Report("progress", hr);
        if (!progressFailed)
        {
            Win32Report.Set("shell.progress.state", state.ToString().ToLowerInvariant());
            Win32Report.Set("shell.progress.completed", (long)value);
        }
    }

    private void ApplyBadge()
    {
        if (taskbar == 0 || badgeFailed)
            return;

        nint icon = string.IsNullOrEmpty(badge) ? 0 : MakeIcon(badge);
        try
        {
            int hr = icon == 0 && !string.IsNullOrEmpty(badge) ? unchecked((int)0x80004005) : 0;
            if (hr >= 0)
            {
                fixed (char* description = badge)
                    hr = Win32Com.Call(taskbar, 18, hwnd, icon, (nint)description);
            }

            badgeFailed = !Report("badge", hr);
            if (!badgeFailed)
                Win32Report.Set("shell.badge.label", badge ?? string.Empty);
        }
        finally
        {
            if (icon != 0)
                DestroyIcon(icon);
        }
    }

    private static bool Report(string feature, int hr)
    {
        Win32Report.Set($"shell.{feature}.hr", $"0x{hr:X}");
        if (hr < 0)
            Log.Warning($"[Windows] Taskbar {feature} disabled (0x{hr:X8}).");
        return hr >= 0;
    }

    internal static uint[] BadgePixels(string label)
    {
        ReadOnlySpan<ushort> digits = [0x7B6F, 0x2C97, 0x73E7, 0x73CF, 0x5BC9, 0x79CF, 0x79EF, 0x7249, 0x7BEF, 0x7BCF, 0x05D0];
        var pixels = new uint[IconSize * IconSize];
        for (int y = 0; y < IconSize; y++)
        {
            for (int x = 0; x < IconSize; x++)
            {
                int dx = 2 * x - 15, dy = 2 * y - 15;
                if (dx * dx + dy * dy <= 250)
                    pixels[y * IconSize + x] = 0xFFAC2638;
            }
        }

        // One digit uses 2x pixels. Two digits fit in the same silhouette at 1x.
        string text = label.Length > 2 ? "9+" : label;
        int scale = text.Length == 1 ? 2 : 1;
        int left = (IconSize - (text.Length * 4 - 1) * scale) / 2;
        int top = (IconSize - 5 * scale) / 2;
        for (int i = 0; i < text.Length; i++)
        {
            char digit = text[i];
            ushort bits = digit is >= '0' and <= '9' ? digits[digit - '0'] : digits[10];
            for (int y = 0; y < 5 * scale; y++)
            {
                for (int x = 0; x < 3 * scale; x++)
                {
                    if ((bits & (1 << (14 - (y / scale * 3 + x / scale)))) != 0)
                        pixels[(top + y) * IconSize + left + i * 4 * scale + x] = 0xFFFFFFFF;
                }
            }
        }
        return pixels;
    }

    private static nint MakeIcon(string label)
    {
        var header = new BitmapHeader
        {
            Size = (uint)sizeof(BitmapHeader),
            Width = IconSize,
            Height = -IconSize,
            Planes = 1,
            Bits = 32,
        };
        uint* bits = null;
        nint colour = CreateDIBSection(0, &header, 0, &bits, 0, 0);
        // Each row of a 16-pixel 1bpp bitmap is word aligned.
        byte* maskBits = stackalloc byte[IconSize * 2];
        new Span<byte>(maskBits, IconSize * 2).Clear();
        nint mask = CreateBitmap(IconSize, IconSize, 1, 1, maskBits);
        try
        {
            if (colour == 0 || bits == null || mask == 0)
                return 0;

            BadgePixels(label).AsSpan().CopyTo(new Span<uint>(bits, IconSize * IconSize));
            var info = new IconInfo { IsIcon = 1, Colour = colour, Mask = mask };
            return CreateIconIndirect(&info);
        }
        finally
        {
            if (mask != 0)
                DeleteObject(mask);
            if (colour != 0)
                DeleteObject(colour);
        }
    }

    public void Dispose() => Win32Com.Release(ref taskbar);

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapHeader
    {
        public uint Size;
        public int Width, Height;
        public ushort Planes, Bits;
        public uint Compression, ImageSize;
        public int XPelsPerMetre, YPelsPerMetre;
        public uint ColoursUsed, ColoursImportant;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IconInfo
    {
        public int IsIcon;
        public uint HotspotX, HotspotY;
        public nint Mask, Colour;
    }

    [LibraryImport("gdi32.dll")]
    private static partial nint CreateDIBSection(nint dc, BitmapHeader* info, uint usage, uint** pixels, nint section, uint offset);

    [LibraryImport("gdi32.dll")]
    private static partial nint CreateBitmap(int width, int height, uint planes, uint bits, byte* data);

    [LibraryImport("gdi32.dll")]
    private static partial int DeleteObject(nint handle);

    [LibraryImport("user32.dll")]
    private static partial nint CreateIconIndirect(IconInfo* info);

    [LibraryImport("user32.dll")]
    private static partial int DestroyIcon(nint icon);
}
