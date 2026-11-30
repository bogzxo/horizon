using Horizon.Platform.Desktop;

using Xunit;

namespace Horizon.Tests.Input;

public sealed class Win32WheelTests
{
    [Theory]
    [InlineData(120, false, 1f)]
    [InlineData(-120, false, -1f)]
    [InlineData(120, true, -1f)]
    [InlineData(-240, true, 2f)]
    public void WholeNotchesMatchGlfwSigns(int units, bool horizontal, float expected)
    {
        var delta = Win32WheelDelta.Decode(Pack(units), horizontal, touchpad: false);
        Assert.Equal(expected, delta.Notches);
        Assert.False(delta.Precise);
    }

    [Theory]
    [InlineData(120, true, true)]
    [InlineData(30, false, true)]
    [InlineData(-150, false, true)]
    [InlineData(240, false, false)]
    public void TouchpadsAndPartialNotchesArePrecise(int units, bool touchpad, bool precise)
    {
        Assert.Equal(precise, Win32WheelDelta.Decode(Pack(units), horizontal: false, touchpad).Precise);
    }

    [Theory]
    [InlineData(0, 0f)]
    [InlineData(1, 1f / 3f)]
    [InlineData(3, 1f)]
    [InlineData(6, 2f)]
    public void NotchesScaleWithTheSystemCount(int count, float expected)
    {
        var delta = Win32WheelDelta.Decode(Pack(120), horizontal: false, touchpad: false);
        Assert.Equal(expected, delta.Scale((uint)count, pagePoints: 0));
    }

    [Fact]
    public void PartialNotchesAccumulateWithoutRounding()
    {
        var delta = Win32WheelDelta.Decode(Pack(-30), horizontal: false, touchpad: false);
        Assert.Equal(-0.25f, delta.Notches);
        Assert.Equal(-2f, Enumerable.Repeat(delta.Scale(6, pagePoints: 0), 4).Sum());
    }

    [Fact]
    public void PageScrollUsesTheViewportExtentAndFraction()
    {
        var vertical = Win32WheelDelta.Decode(Pack(-120), horizontal: false, touchpad: false);
        var horizontal = Win32WheelDelta.Decode(Pack(30), horizontal: true, touchpad: false);
        Assert.Equal(-20f, vertical.Scale(Win32WheelDelta.PageScroll, pagePoints: 960));
        Assert.Equal(-4f, horizontal.Scale(Win32WheelDelta.PageScroll, pagePoints: 768));
    }

    private static nint Pack(int units) => (units << 16) | 0x0004; // MK_SHIFT is unrelated to the delta.
}
