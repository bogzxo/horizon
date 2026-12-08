using System.Drawing;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Core;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

public sealed partial class DesktopWindow
{
    private const uint DWM_COLOR_DEFAULT = 0xFFFFFFFF;
    private const uint DWM_ROUND = 2, DWM_DONOTROUND = 1;
    private const int HTCLIENT = 1;
    private const int SM_CYSIZEFRAME = 33, SM_CXPADDEDBORDER = 92;
    private const uint WM_SYSCHAR = 0x0106, WM_INITMENUPOPUP = 0x0117;
    private const int SC_KEYMENU = 0xF100, VK_SPACE = 0x20;

    private readonly bool windowsCaption = Environment.GetEnvironmentVariable("HORIZON_WIN_CAPTION") != "ui";
    private readonly bool windowsInsetFrame = Environment.GetEnvironmentVariable("HORIZON_WIN_FRAME") == "inset";
    private bool cornersFailed, darkFrameFailed, borderFailed;
    private uint? cornerPreference, borderColor;
    private bool? darkFrame;

    [SupportedOSPlatform("windows")]
    internal void InitializeWindowsChrome()
    {
        if (!SystemFrame)
            return;

        WatchWindowsBackdrop();
        Win32Report.Set("chrome.caption", windowsCaption ? "native" : "ui");
        Win32Report.Set("chrome.frame", windowsInsetFrame ? "inset" : "full");
        Win32Report.Set("chrome.system_menu_shown", 0L);
        Win32Report.Set("chrome.max_right_clicks", 0L);
        if (Win32Version.Build >= 22000)
            SetWindowsCorners(DWM_ROUND);
        else
            Win32Report.Set("chrome.corners", "legacy");
    }

    /// <summary>Applies the theme's dark flag and optional sRGB border to the Windows frame. From any thread.</summary>
    public void SetFrameAppearance(PlatformFrameAppearance appearance)
    {
        if (CustomFrame && OperatingSystem.IsWindows())
            PostToWindow(() =>
            {
                if (OperatingSystem.IsWindows())
                    ApplyWindowsFrameAppearance(appearance);
            });
    }

    [SupportedOSPlatform("windows")]
    private void ApplyWindowsFrameAppearance(PlatformFrameAppearance appearance)
    {
        if (!SystemFrame || Win32Version.Build < 22000)
            return;

        if (!darkFrameFailed && darkFrame != appearance.Dark)
        {
            darkFrameFailed = !SetDwmAttribute(Win32.DWMWA_USE_IMMERSIVE_DARK_MODE, appearance.Dark ? 1u : 0u);
            if (!darkFrameFailed)
            {
                darkFrame = appearance.Dark;
                Win32Report.Set("chrome.dark", appearance.Dark);
            }
        }

        uint color = appearance.Border is { } rgb ? EncodeBorder(rgb) : DWM_COLOR_DEFAULT;
        if (!borderFailed && borderColor != color)
        {
            borderFailed = !SetDwmAttribute(Win32.DWMWA_BORDER_COLOR, color);
            if (!borderFailed)
            {
                borderColor = color;
                if (Win32Report.Enabled)
                    Win32Report.Set("chrome.border", color == DWM_COLOR_DEFAULT ? "default" : $"#{color & 0xFF:x2}{(color >> 8) & 0xFF:x2}{color >> 16:x2}");
            }
        }

        RefreshWindowsBackdrop();
    }

    internal static uint EncodeBorder((float R, float G, float B) rgb)
    {
        static uint Channel(float value) => (uint)MathF.Round(float.IsFinite(value) ? Math.Clamp(value, 0f, 1f) * 255f : 0f);
        return Channel(rgb.R) | (Channel(rgb.G) << 8) | (Channel(rgb.B) << 16);
    }

    [SupportedOSPlatform("windows")]
    private void SetWindowsCorners(uint preference)
    {
        if (cornersFailed || cornerPreference == preference)
            return;

        cornersFailed = !SetDwmAttribute(Win32.DWMWA_WINDOW_CORNER_PREFERENCE, preference);
        if (!cornersFailed)
        {
            cornerPreference = preference;
            Win32Report.Set("chrome.corners", preference == DWM_ROUND ? "dwm_round" : "dwm_square");
        }
    }

    [SupportedOSPlatform("windows")]
    private unsafe bool SetDwmAttribute(int attribute, uint value)
    {
        int hr = Win32.DwmSetWindowAttribute(frameHandle, attribute, &value, sizeof(uint));
        if (Win32.Succeeded(hr))
            return true;

        Log.Warning($"[Windows] DWM frame attribute {attribute} failed ({Win32.Hr(hr)}).");
        return false;
    }

    [SupportedOSPlatform("windows")]
    private bool HasInsetFrame(nint window) => windowsInsetFrame &&
        (GetWindowLongPtr(window, GWL_STYLE) & FRAME_STYLES) == FRAME_STYLES;

    [SupportedOSPlatform("windows")]
    private int WindowsHitTest(nint window, nint lParam)
    {
        if (IsFullscreen())
            return HTCLIENT;

        var screen = UnpackPoint(lParam);
        var client = screen;
        if (!ScreenToClient(window, ref client) || !GetClientRect(window, out NativeRect inside))
            return HTCLIENT;

        bool isMaximized = IsZoomed(window);
        WindowEdges edges = WindowEdges.None;
        if (!isMaximized)
        {
            if (HasInsetFrame(window))
            {
                uint dpi = Win32.GetDpiForWindow(window);
                int top = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                if (GetWindowRect(window, out NativeRect outside))
                    edges = InsetEdges(ToRectangle(outside), new Point(screen.X, screen.Y),
                        new Point(client.X, client.Y), inside.Right, inside.Bottom, top);
            }
            else
            {
                edges = EdgesAt(new Vector2(client.X, client.Y), new Vector2(inside.Right, inside.Bottom), displayScale);
            }
        }

        var at = new Vector2(client.X, client.Y);
        return ChromeHitTest(edges, maximizeButton?.Value.Contains(client.X, client.Y) == true, windowsCaption && OnBar(frameArea, at));
    }

    internal static int ChromeHitTest(WindowEdges edges, bool maximizeButton, bool caption) =>
        maximizeButton ? HTMAXBUTTON : edges != WindowEdges.None ? HitTestOf(edges) : caption ? HTCAPTION : HTCLIENT;

    /// <summary>
    /// Whether a <c>WM_SYSCOMMAND</c> message is an Alt+Space system-menu request (<c>SC_KEYMENU</c> with
    /// <c>lParam == VK_SPACE</c>). Bare Alt and F10 send <c>SC_KEYMENU</c> with <c>lParam == 0</c> and must stay
    /// suppressed by GLFW so Step Over (F10) and in-app menus are not hijacked by Windows' modal menu loop.
    /// </summary>
    internal static bool ShouldForwardKeyMenu(nint wParam, nint lParam) =>
        (wParam & 0xFFF0) == SC_KEYMENU && lParam == VK_SPACE;

    internal static WindowEdges InsetEdges(Rectangle outside, Point screen, Point client, int width, int height, int top)
    {
        if (!outside.Contains(screen))
            return WindowEdges.None;

        WindowEdges horizontal = client.X < 0 ? WindowEdges.Left
            : client.X >= width ? WindowEdges.Right : WindowEdges.None;
        WindowEdges vertical = client.Y < top ? WindowEdges.Top
            : client.Y >= height ? WindowEdges.Bottom : WindowEdges.None;
        return horizontal | vertical;
    }

    // Keep the standard sizing strips below and beside the client area. The app paints the caption from the top edge.
    internal static Rectangle InsetClient(Rectangle proposed, Rectangle standard) =>
        Rectangle.FromLTRB(standard.Left, proposed.Top, standard.Right, standard.Bottom);

    private static Rectangle ToRectangle(NativeRect rect) => Rectangle.FromLTRB(rect.Left, rect.Top, rect.Right, rect.Bottom);
    private static NativeRect ToNative(Rectangle rect) => new() { Left = rect.Left, Top = rect.Top, Right = rect.Right, Bottom = rect.Bottom };

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern int GetSystemMetricsForDpi(int index, uint dpi);
}
