using System.Numerics;

using Horizon.Platform.Desktop;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.Platform;

[Collection("UI focus restoration")]
public sealed class Win32AppearanceTests
{
    [Fact]
    public void Registry_values_supply_app_mode_and_the_ABGR_accent()
    {
        var result = Win32Appearance.Read((_, name) => name switch
        {
            "AppsUseLightTheme" => 0,
            "EnableTransparency" => 0,
            "AccentColor" => unchecked((int)0xAC5214AF),
            _ => null
        }, () => throw new InvalidOperationException("The DWM fallback should be unused."), contrast: true, animate: false);

        Assert.True(result.Dark);
        Assert.Equal((0xAF / 255f, 0x14 / 255f, 0x52 / 255f), result.Accent);
        Assert.True(result.HighContrast);
        Assert.True(result.ReduceMotion);
        Assert.True(result.ReduceTransparency);
    }

    [Fact]
    public void Missing_values_fall_back_to_the_ARGB_DWM_accent_and_light_mode()
    {
        var result = Win32Appearance.Read((_, _) => null, () => 0xCCF02080, contrast: false, animate: true);
        Assert.False(result.Dark);
        Assert.Equal((0xF0 / 255f, 0x20 / 255f, 0x80 / 255f), result.Accent);
        Assert.False(result.HighContrast);
        Assert.False(result.ReduceMotion);
        Assert.False(result.ReduceTransparency);
    }

    [Theory]
    [InlineData(0x001A, 0, "ImmersiveColorSet", true)]
    [InlineData(0x001A, 0x43, "Control Panel", true)]
    [InlineData(0x001A, 0x1043, "Control Panel", true)]
    [InlineData(0x001A, 0, "Environment", false)]
    [InlineData(0x0015, 0, null, true)]
    [InlineData(0x031A, 0, null, true)]
    [InlineData(0x0320, 0, null, true)]
    [InlineData(0x0200, 0, null, false)]
    public void Only_appearance_notifications_trigger_a_refresh(uint message, uint action, string? setting, bool expected)
    {
        Assert.Equal(expected, Win32Appearance.IsAppearanceMessage(message, action, setting));
    }

    [Fact]
    public void A_cached_system_skin_refreshes_once_and_a_fixed_skin_is_reused()
    {
        string root = Path.Combine(Path.GetTempPath(), "window-accent-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        Vector4 before = UIPalette.SystemAccent;
        try
        {
            const string fixedSkin = "fixed.hor";
            const string systemSkin = "system.hor";
            string fonts = Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "vcr_mono");
            int fixedLoads = 0, systemLoads = 0;
            UISkin Load(string _, string file, string? __)
            {
                bool system = file == systemSkin;
                if (system) systemLoads++;
                else fixedLoads++;
                Vector4 accent = system ? UIPalette.SystemAccent : new(1, 0, 0, 1);
                return new UISkin(new UIFont(fonts, "vcr_mono.fnt"))
                {
                    LoadedSystemAccent = system ? accent : null,
                    AccentColor = accent
                };
            }

            var original = new Vector4(.2f, .4f, .6f, 1f);
            UISkin.SetSystemAccent(original);
            UISkin fixedBefore = Assert.IsType<UISkin>(UISkin.Shared(root, fixedSkin, null, Load));
            UISkin systemBefore = Assert.IsType<UISkin>(UISkin.Shared(root, systemSkin, null, Load));
            Assert.Equal(original, systemBefore.AccentColor);

            var changed = new Vector4(.8f, .4f, .2f, 1f);
            UISkin.SetSystemAccent(changed);
            Assert.Same(fixedBefore, UISkin.Known(root, fixedSkin));
            Assert.Same(fixedBefore, UISkin.Shared(root, fixedSkin, null, Load));
            Assert.Null(UISkin.Known(root, systemSkin));
            UISkin systemAfter = Assert.IsType<UISkin>(UISkin.Shared(root, systemSkin, null, Load));
            Assert.NotSame(systemBefore, systemAfter);
            Assert.Equal(changed, systemAfter.AccentColor);
            Assert.Equal(original, systemBefore.AccentColor);
            Assert.Same(systemAfter, UISkin.Known(root, systemSkin));
            UISkin.SetSystemAccent(changed);
            Assert.Same(systemAfter, UISkin.Shared(root, systemSkin, null, Load));
            Assert.Equal(1, fixedLoads);
            Assert.Equal(2, systemLoads);
        }
        finally
        {
            UISkin.SetSystemAccent(before);
            Directory.Delete(root, recursive: true);
        }
    }
}
