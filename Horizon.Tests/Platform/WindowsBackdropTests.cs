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
    [InlineData(true, false, false, false, WindowsBackdrop.Status.WaitingForSurface)]
    [InlineData(false, false, false, false, WindowsBackdrop.Status.UnsupportedSystem)]
    [InlineData(true, true, false, false, WindowsBackdrop.Status.TransparencyDisabled)]
    [InlineData(true, false, true, false, WindowsBackdrop.Status.HighContrast)]
    [InlineData(true, false, false, true, WindowsBackdrop.Status.EnergySaver)]
    public void Fallback_reasons_are_resolved_before_the_presentation_surface(
        bool supported, bool reduceTransparency, bool highContrast, bool savesEnergy, WindowsBackdrop.Status expected) =>
        Assert.Equal(expected, WindowsBackdrop.ResolvePolicy(WindowsBackdrop.Kind.Mica, false, supported,
            reduceTransparency, highContrast, savesEnergy, active: true));

    [Theory]
    [InlineData(WindowsBackdrop.Kind.Acrylic, WindowsBackdrop.Status.Inactive)]
    [InlineData(WindowsBackdrop.Kind.Mica, WindowsBackdrop.Status.WaitingForSurface)]
    public void Losing_focus_uses_the_solid_fallback_for_acrylic(WindowsBackdrop.Kind requested, WindowsBackdrop.Status expected) =>
        Assert.Equal(expected, WindowsBackdrop.ResolvePolicy(requested, false, true, false, false, false, active: false));

    [Theory]
    [InlineData(WindowsBackdrop.Status.Inactive, true, true)]
    [InlineData(WindowsBackdrop.Status.Inactive, false, false)]
    [InlineData(WindowsBackdrop.Status.WaitingForSurface, true, true)]
    [InlineData(WindowsBackdrop.Status.EnergySaver, true, false)]
    [InlineData(WindowsBackdrop.Status.TransparencyDisabled, true, false)]
    public void Acrylic_keeps_a_working_surface_across_focus_changes(
        WindowsBackdrop.Status policy, bool surfaceReady, bool expected) =>
        Assert.Equal(expected, WindowsBackdrop.ResolveWantsAlpha(WindowsBackdrop.Kind.Acrylic, policy, surfaceReady));

    [Theory]
    [InlineData(false, WindowsBackdrop.Kind.None, false, WindowsBackdrop.Kind.None)]
    [InlineData(false, WindowsBackdrop.Kind.None, true, WindowsBackdrop.Kind.Acrylic)]
    [InlineData(false, WindowsBackdrop.Kind.Mica, true, WindowsBackdrop.Kind.Mica)]
    [InlineData(true, WindowsBackdrop.Kind.None, true, WindowsBackdrop.Kind.None)]
    public void The_selected_look_requests_acrylic_and_an_explicit_override_takes_priority(
        bool forceOff, WindowsBackdrop.Kind forced, bool selected, WindowsBackdrop.Kind expected) =>
        Assert.Equal(expected, WindowsBackdrop.ResolveRequest(forceOff, forced, selected));
}
