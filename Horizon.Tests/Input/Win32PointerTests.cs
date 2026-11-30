using System.Numerics;

using Horizon.Input;
using Horizon.Platform;
using Horizon.Platform.Desktop;

using Xunit;

namespace Horizon.Tests.Input;

public sealed class Win32PointerTests
{
    [Theory]
    [InlineData(1, true, false)]
    [InlineData(2, false, true)]
    [InlineData(4, false, true)]
    [InlineData(5, true, true)]
    [InlineData(0, false, false)]
    public void PenFlagsAndPressureAreDecoded(int flags, bool barrel, bool eraser)
    {
        var sample = Win32PenSample.Decode((uint)flags, 1 | 4 | 8, 512, -35, 48, inContact: true);
        Assert.Equal(0.5f, sample.Pressure);
        Assert.Equal(-35, sample.TiltX);
        Assert.Equal(48, sample.TiltY);
        Assert.Equal(barrel, sample.Barrel);
        Assert.Equal(eraser, sample.Eraser);

        var input = sample.Event(InputEventKind.PointerDown, new Vector2(10, 20), 38);
        Assert.Equal(PointerKind.Pen, input.PointerKind);
        Assert.Equal(38, input.PointerId);
        Assert.Equal(sample.Pressure, input.Pressure);
        Assert.Equal(barrel ? MouseButton.Right : MouseButton.Left, input.Button);
    }

    [Fact]
    public void PenHoverHasNoPressureAndMissingAxesAreIgnored()
    {
        Assert.Equal(0, Win32PenSample.Decode(0, 1, 1024, 0, 0, inContact: false).Pressure);
        Assert.Equal(default, Win32PenSample.Decode(0, 0, 512, 15, -25, inContact: true));
        var clamped = Win32PenSample.Decode(0, 1 | 4 | 8, 2000, 100, -200, inContact: true);
        Assert.Equal(1, clamped.Pressure);
        Assert.Equal(90, clamped.TiltX);
        Assert.Equal(-90, clamped.TiltY);
    }

    [Fact]
    public void TouchpadReportsTouchingReleaseAndInertiaInOrder()
    {
        var phases = new List<ScrollPhase>();
        var motion = new Win32TouchpadMotion();
        void Capture(InputEvent input) => phases.Add(input.ScrollPhase);

        motion.ChangeStatus(Win32TouchpadStatus.Running, Capture);
        motion.ChangeStatus(Win32TouchpadStatus.Running, Capture);
        var pan = motion.Transform(1, new Vector2(24, -48), pointsPerPixel: 0.5f)!.Value;
        Assert.Equal(0.25f, pan.ScrollX);
        Assert.Equal(0.5f, pan.ScrollY);
        Assert.True(pan.ScrollPrecise);
        Assert.Equal(ScrollPhase.Touching, pan.ScrollPhase);

        motion.ChangeStatus(Win32TouchpadStatus.Inertia, Capture);
        var glide = motion.Transform(1, new Vector2(24, -72), pointsPerPixel: 0.5f)!.Value;
        Assert.Equal(0.25f, glide.ScrollY);
        Assert.Equal(ScrollPhase.Momentum, glide.ScrollPhase);
        motion.ChangeStatus(Win32TouchpadStatus.Ready, Capture);
        Assert.Null(motion.Transform(1, Vector2.Zero, 1));

        Assert.Equal([ScrollPhase.Touching, ScrollPhase.Released, ScrollPhase.MomentumEnded], phases);
    }

    [Fact]
    public void TouchpadPinchUsesAnIncrementalRatioAndIgnoresAnchorTranslation()
    {
        var motion = new Win32TouchpadMotion();
        motion.ChangeStatus(Win32TouchpadStatus.Running, _ => { });

        Assert.Null(motion.Transform(float.NaN, Vector2.Zero, 1));
        var first = motion.Transform(1.25f, new Vector2(10, 10), 1)!.Value;
        var second = motion.Transform(1.5625f, new Vector2(30, 30), 1)!.Value;
        Assert.Equal(InputEventKind.Magnify, first.Kind);
        Assert.Equal(0.25f, first.Magnification);
        Assert.Equal(0.25f, second.Magnification);
        Assert.Null(motion.Transform(1.5625f, new Vector2(40, 40), 1));

        motion.ChangeStatus(Win32TouchpadStatus.Ready, _ => { });
        motion.Reset();
        motion.ChangeStatus(Win32TouchpadStatus.Running, _ => { });
        Assert.Equal(InputEventKind.Scroll, motion.Transform(1, new Vector2(12, 0), 1)!.Value.Kind);
    }

    [Theory]
    [InlineData(HapticPattern.Generic, 103, 101, 0, 1.0)]
    [InlineData(HapticPattern.Alignment, 103, 103, 101, 1.0)]
    [InlineData(HapticPattern.Alignment, 0, 101, 0, 0.55)]
    [InlineData(HapticPattern.LevelChange, 103, 102, 101, 1.0)]
    public void HapticPatternsSendTheExpectedWaveform(HapticPattern pattern, int align, int expected, int fallback, double intensity)
    {
        var calls = new List<(ushort, ushort, double)>();
        int hr = new Win32HapticWaveforms(101, 102, (ushort)align).Play(pattern, (waveform, other, strength) =>
        {
            calls.Add((waveform, other, strength));
            return 0;
        });

        Assert.Equal(0, hr);
        Assert.Equal(((ushort)expected, (ushort)fallback, intensity), Assert.Single(calls));
    }
}
