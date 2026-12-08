using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Graphics;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

public sealed partial class DesktopWindow
{
    private WindowsBackdrop.Kind appliedBackdrop = WindowsBackdrop.Kind.None;
    private uint appliedAcrylicGradient;
    private bool appliedCleanAcrylic;
    private bool backdropFailed;

    private bool watchingBackdrop;

    [SupportedOSPlatform("windows")]
    private void WatchWindowsBackdrop()
    {
        watchingBackdrop = true;
        WindowsBackdrop.Changed += QueueWindowsBackdrop;
        WindowsBackdrop.SetWindowFocus(GetForegroundWindow() == frameHandle);
        RefreshWindowsBackdrop();
    }

    private void StopWatchingWindowsBackdrop()
    {
        if (!watchingBackdrop)
            return;
        WindowsBackdrop.Changed -= QueueWindowsBackdrop;
        watchingBackdrop = false;
    }

    private void QueueWindowsBackdrop() => PostToWindow(RefreshWindowsBackdropOnWindow);

    private void RefreshWindowsBackdropOnWindow()
    {
        if (watchingBackdrop && OperatingSystem.IsWindows())
            RefreshWindowsBackdrop();
    }

    private static void ReportWindowsBackdrop()
    {
        if (!Win32Report.Enabled)
            return;
        Win32Report.Set("chrome.backdrop_requested", WindowsBackdrop.Requested.ToString());
        Win32Report.Set("chrome.backdrop_state", WindowsBackdrop.State.ToString());
        if (GraphicsDevice.IsAvailable)
            Win32Report.Set("chrome.swapchain_creations", GraphicsDevice.Current.SwapchainGeneration);
    }

    [SupportedOSPlatform("windows")]
    private unsafe void RefreshWindowsBackdrop()
    {
        // A refusal is tried again once WindowsBackdrop says so (a change of request or of look), from nothing applied
        if (backdropFailed && !WindowsBackdrop.FrameFailed)
            backdropFailed = false;
        if (backdropFailed || !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621))
        {
            ReportWindowsBackdrop();
            return;
        }

        WindowsBackdrop.Kind next = WindowsBackdrop.Desired ? WindowsBackdrop.Requested : WindowsBackdrop.Kind.None;
        bool acrylic = next == WindowsBackdrop.Kind.Acrylic;
        bool dark = darkFrame == true;
        // The tint is the look's own (WindowsBackdrop.AcrylicTint), applied again whenever it changes, not only light and dark
        bool clean = acrylic && WindowsBackdrop.CleanAcrylic;
        uint gradient = clean ? 0 : WindowsBackdrop.GradientNow(dark);
        if (appliedBackdrop == next && (!acrylic || appliedAcrylicGradient == gradient && appliedCleanAcrylic == clean))
        {
            ReportWindowsBackdrop();
            return;
        }

        bool translucent = next != WindowsBackdrop.Kind.None;
        bool wasAcrylic = appliedBackdrop == WindowsBackdrop.Kind.Acrylic;
        int alpha = acrylic != wasAcrylic ? SetWindowsBackdropAlpha(acrylic) : 0;

        // The transient system backdrop draws an opaque tint behind Vulkan on some hosts.
        // With acrylic, leave the frame clear so the window's live accent blur can supply the material.
        var margins = translucent && !acrylic ? new FrameMargins(-1, -1, -1, -1) : default;
        int extended = DwmExtendFrameIntoClientArea(frameHandle, in margins);
        var systemBackdrop = acrylic ? WindowsBackdrop.Kind.None : next;
        int changed = Win32.DwmSetWindowAttribute(frameHandle, Win32.DWMWA_SYSTEMBACKDROP_TYPE, &systemBackdrop, sizeof(WindowsBackdrop.Kind));

        bool accent = acrylic || wasAcrylic
            ? SetWindowsAcrylicAccent(acrylic, gradient, clean)
            : true;
        if (!Win32.Succeeded(extended) || !Win32.Succeeded(changed) || !Win32.Succeeded(alpha) || !accent)
        {
            backdropFailed = true;
            appliedBackdrop = WindowsBackdrop.Kind.None;
            WindowsBackdrop.SetFrameFailed();
            if (acrylic || wasAcrylic)
            {
                SetWindowsAcrylicAccent(false, gradient);
                SetWindowsBackdropAlpha(false);
            }
            var off = WindowsBackdrop.Kind.None;
            margins = default;
            DwmExtendFrameIntoClientArea(frameHandle, in margins);
            Win32.DwmSetWindowAttribute(frameHandle, Win32.DWMWA_SYSTEMBACKDROP_TYPE, &off, sizeof(WindowsBackdrop.Kind));
            Log.Warning($"[Windows] DWM backdrop unavailable: frame {Win32.Hr(extended)}, material {Win32.Hr(changed)}, alpha {Win32.Hr(alpha)}, acrylic accent {accent}.");
            Win32Report.Set("chrome.backdrop", "unavailable");
            ReportWindowsBackdrop();
            return;
        }

        appliedBackdrop = next;
        appliedAcrylicGradient = gradient;
        appliedCleanAcrylic = clean;
        WindowsBackdrop.SetFrameReady(next);
        Win32Report.Set("chrome.backdrop", next.ToString());
        Win32Report.Set("chrome.acrylic_accent", acrylic);
        Win32Report.Set("chrome.acrylic_clean", clean);
        ReportWindowsBackdrop();
    }

    [SupportedOSPlatform("windows")]
    private int SetWindowsBackdropAlpha(bool enabled)
    {
        const uint DWM_BB_ENABLE = 1, DWM_BB_BLURREGION = 2;
        // A pixel outside the client enables DWM's alpha composition without adding another blur.
        nint region = enabled ? CreateRectRgn(-1, -1, 0, 0) : 0;
        if (enabled && region == 0)
            return Win32.E_FAIL;
        try
        {
            var blur = new BackdropBlur(DWM_BB_ENABLE | (enabled ? DWM_BB_BLURREGION : 0), enabled ? 1 : 0, region, 0);
            return DwmEnableBlurBehindWindow(frameHandle, in blur);
        }
        finally
        {
            if (region != 0)
                CornerDeleteObject(region);
        }
    }

    [SupportedOSPlatform("windows")]
    private unsafe bool SetWindowsAcrylicAccent(bool enabled, uint tint, bool clean = false)
    {
        const uint ACCENT_ENABLE_BLUR_BEHIND = 3, ACCENT_ENABLE_ACRYLIC_BLUR_BEHIND = 4, ACCENT_USE_TINT = 2;
        const int WCA_ACCENT_POLICY = 19;
        // The gradient uses ABGR, including the opacity of the system's own tint layer (WindowsBackdrop.GradientNow).
        var policy = !enabled ? default : clean
            ? new AcrylicAccent(ACCENT_ENABLE_BLUR_BEHIND, 0, 0, 0)
            : new AcrylicAccent(ACCENT_ENABLE_ACRYLIC_BLUR_BEHIND, ACCENT_USE_TINT, tint, 0);
        var data = new WindowCompositionAttribute(WCA_ACCENT_POLICY, (nint)(&policy), (nuint)sizeof(AcrylicAccent));
        try
        {
            return SetWindowCompositionAttribute(frameHandle, in data) != 0;
        }
        catch (EntryPointNotFoundException)
        {
            return false;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct FrameMargins(int Left, int Right, int Top, int Bottom);

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct BackdropBlur(uint Flags, int Enabled, nint Region, int TransitionOnMaximized);

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct AcrylicAccent(uint State, uint Flags, uint GradientColor, uint AnimationId);

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct WindowCompositionAttribute(int Attribute, nint Data, nuint Size);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern nint GetForegroundWindow();

    [DllImport("dwmapi.dll", ExactSpelling = true)]
    private static extern int DwmExtendFrameIntoClientArea(nint window, in FrameMargins margins);

    [DllImport("dwmapi.dll", ExactSpelling = true)]
    private static extern int DwmEnableBlurBehindWindow(nint window, in BackdropBlur blur);

    [DllImport("gdi32.dll", ExactSpelling = true)]
    private static extern nint CreateRectRgn(int left, int top, int right, int bottom);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern int SetWindowCompositionAttribute(nint window, in WindowCompositionAttribute data);
}
