using Horizon.Graphics.Vulkan;
using Horizon.Platform;

using Silk.NET.Vulkan;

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
    [InlineData(false, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.None)]
    [InlineData(false, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.Acrylic, WindowsBackdrop.Kind.Acrylic)]
    [InlineData(false, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.Mica, WindowsBackdrop.Kind.Mica)]
    [InlineData(false, WindowsBackdrop.Kind.Mica, WindowsBackdrop.Kind.Acrylic, WindowsBackdrop.Kind.Mica)]
    [InlineData(false, WindowsBackdrop.Kind.Acrylic, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.Acrylic)]
    [InlineData(true, WindowsBackdrop.Kind.None, WindowsBackdrop.Kind.Mica, WindowsBackdrop.Kind.None)]
    public void The_application_can_request_any_material_and_the_environment_override_takes_priority(
        bool forceOff, WindowsBackdrop.Kind forced, WindowsBackdrop.Kind selected, WindowsBackdrop.Kind expected) =>
        Assert.Equal(expected, WindowsBackdrop.ResolveRequest(forceOff, forced, selected));

    [Fact]
    public void A_backdrop_can_prefer_compatible_sdr_and_hdr_remains_available_without_it()
    {
        var hdr = new SurfaceFormatKHR(Format.R16G16B16A16Sfloat, ColorSpaceKHR.SpaceExtendedSrgbLinearExt);
        var sdr = new SurfaceFormatKHR(Format.B8G8R8A8Unorm, ColorSpaceKHR.SpaceSrgbNonlinearKhr);
        var rgba = new SurfaceFormatKHR(Format.R8G8B8A8Unorm, ColorSpaceKHR.SpaceSrgbNonlinearKhr);

        Assert.Equal(hdr, Swapchain.ChooseSurfaceFormat([hdr, rgba, sdr], true, true, "on"));
        Assert.Equal(sdr, Swapchain.ChooseSurfaceFormat([hdr, rgba, sdr], true, true, "on", preferBackdropSdr: true));
        Assert.Equal(hdr, Swapchain.ChooseSurfaceFormat([hdr, rgba], true, true, "on", preferBackdropSdr: true));
    }
}
