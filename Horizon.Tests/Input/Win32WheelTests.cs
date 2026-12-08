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
    [InlineData(30, true, true)]
    [InlineData(30, false, false)]
    [InlineData(-150, false, false)]
    [InlineData(240, false, false)]
    public void OnlyTouchpadsArePrecise(int units, bool touchpad, bool precise)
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
        Assert.Equal(expected, delta.Scale((uint)count));
    }

    [Fact]
    public void PartialNotchesAccumulateWithoutRounding()
    {
        var delta = Win32WheelDelta.Decode(Pack(-30), horizontal: false, touchpad: false);
        Assert.Equal(-0.25f, delta.Notches);
        Assert.Equal(-2f, Enumerable.Repeat(delta.Scale(6), 4).Sum());
    }

    [Fact]
    public void PageScrollUsesTheViewportExtentAndFraction()
    {
        var vertical = Win32WheelDelta.Decode(Pack(-120), horizontal: false, touchpad: false);
        var horizontal = Win32WheelDelta.Decode(Pack(30), horizontal: true, touchpad: false);
        Assert.Equal(-1f, vertical.Scale(Win32WheelDelta.PageScroll));
        Assert.Equal(-0.25f, horizontal.Scale(Win32WheelDelta.PageScroll));
    }

    [Fact]
    public void FlingSlowScrollingStaysAtOneX()
    {
        var fling = new Win32WheelFling();
        const long freq = 1000; // 1 tick = 1 ms
        long t = 1000;

        // 0.5 notches every 100 ms = 5 notches/sec (below 8 notches/sec threshold).
        for (int i = 0; i < 10; i++)
        {
            float mult = fling.Multiplier(0.5f, t, freq);
            Assert.Equal(1.0f, mult);
            t += 100;
        }
    }

    [Fact]
    public void FlingHighSpeedAcceleratesSmoothlyAndCaps()
    {
        var fling = new Win32WheelFling();
        const long freq = 1000;
        long t = 1000;
        float prev = 1.0f;

        // Fast MagSpeed free-spin: 1 notch every 8 ms (125 notches/sec).
        for (int i = 0; i < 20; i++)
        {
            float mult = fling.Multiplier(-1.0f, t, freq);
            Assert.True(float.IsFinite(mult));
            Assert.InRange(mult, prev, Win32WheelFling.MaxMultiplier);
            prev = mult;
            t += 8;
        }

        Assert.Equal(Win32WheelFling.MaxMultiplier, prev);
    }

    [Fact]
    public void FlingDirectionReversalResetsImmediately()
    {
        var fling = new Win32WheelFling();
        const long freq = 1000;
        long t = 1000;

        float peak = 1.0f;
        for (int i = 0; i < 10; i++)
        {
            peak = fling.Multiplier(-1.0f, t, freq);
            t += 10;
        }
        Assert.True(peak > 1.5f);

        // Reversing direction immediately drops back to 1.0x.
        float reversed = fling.Multiplier(1.0f, t, freq);
        Assert.Equal(1.0f, reversed);
    }

    [Fact]
    public void FlingIdleTimeoutResetsSpeed()
    {
        var fling = new Win32WheelFling();
        const long freq = 1000;
        long t = 1000;

        float peak = 1.0f;
        for (int i = 0; i < 10; i++)
        {
            peak = fling.Multiplier(1.0f, t, freq);
            t += 10;
        }
        Assert.True(peak > 1.5f);

        // Pause longer than IdleTimeoutSeconds (140 ms).
        t += 200;
        Assert.Equal(1.0f, fling.Multiplier(1.0f, t, freq));
    }

    [Fact]
    public void ShouldAccelerateExcludesControlTouchpadAndPageScroll()
    {
        nint normal = Pack(120);
        nint withCtrl = (120 << 16) | Win32WheelFling.MkControl;

        Assert.True(Win32WheelFling.ShouldAccelerate(normal, touchpad: false, page: false));
        Assert.False(Win32WheelFling.ShouldAccelerate(withCtrl, touchpad: false, page: false));
        Assert.False(Win32WheelFling.ShouldAccelerate(normal, touchpad: true, page: false));
        Assert.False(Win32WheelFling.ShouldAccelerate(normal, touchpad: false, page: true));
    }

    private static nint Pack(int units) => (units << 16) | 0x0004; // MK_SHIFT is unrelated to the delta.
}
