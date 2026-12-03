using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

using Microsoft.Win32;

namespace Horizon.Platform.Desktop;

/// <summary>Reads the Windows app theme, accent and accessibility preferences on the window thread.</summary>
internal sealed partial class Win32Appearance : IPlatformAppearance, IDisposable
{
    private const string PERSONALIZE = @"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    private const string DWM = @"Software\Microsoft\Windows\DWM";
    private const uint WM_SYSCOLORCHANGE = 0x0015, WM_SETTINGCHANGE = 0x001A, WM_THEMECHANGED = 0x031A, WM_DWMCOLORIZATIONCOLORCHANGED = 0x0320;
    private const uint SPI_GETHIGHCONTRAST = 0x0042, SPI_GETCLIENTAREAANIMATION = 0x1042;
    private const uint HCF_HIGHCONTRASTON = 1;
    private readonly IPlatformAppearance previous;
    private volatile State state;
    private bool readContrast = true, readMotion = true, readColorization = true;

    internal sealed record State(bool Dark, (float R, float G, float B)? Accent, bool HighContrast, bool ReduceMotion, bool ReduceTransparency);

    [SupportedOSPlatform("windows")]
    public Win32Appearance()
    {
        previous = PlatformAppearance.Current;
        state = ReadSystem();
        Publish();
    }

    public bool IsDark => state.Dark;
    public (float R, float G, float B)? Accent => state.Accent;
    public bool IncreaseContrast => state.HighContrast;
    public bool ReduceMotion => state.ReduceMotion;
    public bool ReduceTransparency => state.ReduceTransparency;
    public bool DifferentiateWithoutColor => state.HighContrast;

    public event Action? Changed;

    internal static State Read(Func<string, string, object?> registry, Func<uint?> colorization, bool contrast, bool animate)
    {
        object? accent = registry(DWM, "AccentColor");
        var color = accent is int abgr ? DecodeRgb(unchecked((uint)abgr))
            : colorization() is uint argb ? DecodeRgb(argb, redFirst: false) : ((float, float, float)?)null;
        return new(registry(PERSONALIZE, "AppsUseLightTheme") is 0, color, contrast, !animate,
            registry(PERSONALIZE, "EnableTransparency") is 0);
    }

    internal static (float R, float G, float B) DecodeRgb(uint color, bool redFirst = true)
    {
        float low = (color & 0xFF) / 255f;
        float green = ((color >> 8) & 0xFF) / 255f;
        float high = ((color >> 16) & 0xFF) / 255f;
        return redFirst ? (low, green, high) : (high, green, low);
    }

    internal static bool IsAppearanceMessage(uint message, uint action, string? setting) => message switch
    {
        WM_SETTINGCHANGE => action is 0x0043 or 0x1043 || setting is null or "ImmersiveColorSet" or "Accessibility" or "UserPreferencesMask",
        WM_SYSCOLORCHANGE or WM_THEMECHANGED or WM_DWMCOLORIZATIONCOLORCHANGED => true,
        _ => false
    };

    [SupportedOSPlatform("windows")]
    internal bool OnMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        string? setting = message == WM_SETTINGCHANGE && lParam != 0 ? Marshal.PtrToStringUni(lParam) : null;
        if (!IsAppearanceMessage(message, unchecked((uint)wParam), setting))
            return false;

        Win32Report.Increment("appearance.changes");
        State next = ReadSystem();
        if (next != state || (next.HighContrast && message is WM_SYSCOLORCHANGE or WM_THEMECHANGED))
        {
            state = next;
            Publish();
            Changed?.Invoke();
        }

        return false;
    }

    [SupportedOSPlatform("windows")]
    private unsafe State ReadSystem()
    {
        var contrast = new HighContrast { Size = (uint)sizeof(HighContrast) };
        int animation = 1;
        if (readContrast && SystemParametersInfo(SPI_GETHIGHCONTRAST, contrast.Size, &contrast, 0) == 0)
        {
            readContrast = false;
            Log.Warning("[Windows] Reading high contrast failed.");
        }
        if (readMotion && SystemParametersInfo(SPI_GETCLIENTAREAANIMATION, 0, &animation, 0) == 0)
        {
            readMotion = false;
            Log.Warning("[Windows] Reading client area animation failed.");
        }

        return Read(ReadRegistry, ReadColorization, (contrast.Flags & HCF_HIGHCONTRASTON) != 0, animation != 0);
    }

    [SupportedOSPlatform("windows")]
    private static object? ReadRegistry(string key, string name)
    {
        using RegistryKey? entry = Registry.CurrentUser.OpenSubKey(key);
        return entry?.GetValue(name);
    }

    [SupportedOSPlatform("windows")]
    private uint? ReadColorization()
    {
        if (!readColorization)
            return null;
        int hr = DwmGetColorizationColor(out uint color, out _);
        if (Win32.Succeeded(hr))
            return color;

        readColorization = false;
        Log.Warning($"[Windows] Reading the colorization color failed ({Win32.Hr(hr)}).");
        return null;
    }

    private void Publish()
    {
        if (!Win32Report.Enabled)
            return;
        Win32Report.Set("appearance.dark", IsDark);
        Win32Report.Set("appearance.accent", Accent is { } accent
            ? $"#{(int)MathF.Round(accent.R * 255):x2}{(int)MathF.Round(accent.G * 255):x2}{(int)MathF.Round(accent.B * 255):x2}"
            : "none");
        Win32Report.Set("appearance.high_contrast", IncreaseContrast);
        Win32Report.Set("appearance.reduce_motion", ReduceMotion);
        Win32Report.Set("appearance.reduce_transparency", ReduceTransparency);
    }

    public void Dispose()
    {
        if (ReferenceEquals(PlatformAppearance.Current, this))
            PlatformAppearance.Register(previous);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HighContrast
    {
        public uint Size, Flags;
        public nint DefaultScheme;
    }

    [LibraryImport("user32.dll", EntryPoint = "SystemParametersInfoW")]
    private static unsafe partial int SystemParametersInfo(uint action, uint size, void* value, uint flags);

    [LibraryImport("dwmapi.dll")]
    private static partial int DwmGetColorizationColor(out uint color, out int opaque);
}
