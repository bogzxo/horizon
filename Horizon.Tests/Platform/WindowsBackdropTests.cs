using Horizon.Platform;

namespace Horizon.Tests.Platform;

public sealed class WindowsBackdropTests
{
    [Theory]
    [InlineData(null, WindowsBackdrop.Kind.None)]
    [InlineData("off", WindowsBackdrop.Kind.None)]
    [InlineData("unknown", WindowsBackdrop.Kind.None)]
    [InlineData("mica", WindowsBackdrop.Kind.Mica)]
    [InlineData("mica_alt", WindowsBackdrop.Kind.MicaAlt)]
    [InlineData("acrylic", WindowsBackdrop.Kind.Acrylic)]
    public void Only_explicit_backdrop_materials_are_enabled(string? value, WindowsBackdrop.Kind expected) =>
        Assert.Equal(expected, WindowsBackdrop.Parse(value));

    [Theory]
    [InlineData(false, false, false, true)]
    [InlineData(true, false, false, false)]
    [InlineData(false, true, false, false)]
    [InlineData(false, false, true, false)]
    public void Transparency_contrast_and_energy_preferences_can_each_disable_the_backdrop(
        bool reduceTransparency, bool highContrast, bool savesEnergy, bool expected) =>
        Assert.Equal(expected, WindowsBackdrop.IsAllowed(reduceTransparency, highContrast, savesEnergy));
}
