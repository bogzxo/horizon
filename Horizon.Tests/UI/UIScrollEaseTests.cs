using Horizon.Input;
using Horizon.UI.Components;

using Xunit;

namespace Horizon.Tests.UI;

public sealed class UIScrollEaseTests
{
    [Fact]
    public void StepConvergesMonotonicallyWithoutOvershootAndSettles()
    {
        var ease = new UIScrollEase();
        ease.Wheel(0.0f, 300.0f, 1000.0f);

        float pos = 0.0f;
        float prev = 0.0f;
        const float dt = 1.0f / 120.0f;

        for (int i = 0; i < 120 && ease.Goal is not null; i++)
        {
            pos = ease.Step(pos, dt);
            Assert.True(pos >= prev - 1e-4f, $"Expected monotonic convergence, went from {prev} to {pos}.");
            Assert.True(pos <= 300.0f + 1e-4f, $"Expected no overshoot past 300, got {pos}.");
            prev = pos;
        }

        Assert.Null(ease.Goal);
        Assert.Equal(300.0f, pos);
    }

    [Fact]
    public void WheelDirectionReversalBrakesImmediatelyFromCurrentPosition()
    {
        var ease = new UIScrollEase();
        ease.Wheel(0.0f, 400.0f, 1000.0f);

        // Build downward velocity for several frames.
        float pos = 0.0f;
        for (int i = 0; i < 6; i++)
            pos = ease.Step(pos, 1.0f / 120.0f);

        Assert.True(pos > 10.0f && pos < 350.0f);

        // Reverse direction upward by 50 px: goal must anchor from current pos, not from 400.
        ease.Wheel(pos, -50.0f, 1000.0f);
        Assert.Equal(MathF.Max(0.0f, pos - 50.0f), ease.Goal!.Value, 3);

        // The very next step should move upward immediately (no downward coast from old velocity).
        float next = ease.Step(pos, 1.0f / 120.0f);
        Assert.True(next < pos, $"Expected immediate upward motion on reversal, got {next} from {pos}.");
    }

    [Fact]
    public void StopAndPreciseClearGoalAndVelocity()
    {
        var ease = new UIScrollEase();
        ease.Wheel(0.0f, 300.0f, 1000.0f);
        float pos = 0.0f;
        for (int i = 0; i < 6; i++)
            pos = ease.Step(pos, 1.0f / 120.0f);

        ease.Stop();
        Assert.Null(ease.Goal);

        // After stopping, a small reverse scroll starts cleanly without leftover downward velocity.
        ease.Wheel(pos, -20.0f, 1000.0f);
        float next = ease.Step(pos, 1.0f / 120.0f);
        Assert.True(next < pos);

        // Precise scroll also clears Goal and velocity.
        ease.Wheel(pos, 200.0f, 1000.0f);
        _ = ease.Step(pos, 1.0f / 120.0f);
        float precisePos = pos;
        ease.Precise(ref precisePos, 10.0f, 1000.0f, 500.0f);
        Assert.Null(ease.Goal);
    }

    [Theory]
    [InlineData(0.25f, false, 0.25f)]
    [InlineData(-0.5f, false, -0.5f)]
    [InlineData(0.0f, false, 0.0f)]
    [InlineData(1.0f, false, 1.0f)]
    [InlineData(2.5f, false, 1.0f)]
    [InlineData(-3.0f, false, -1.0f)]
    [InlineData(0.25f, true, 0.25f)]
    [InlineData(2.5f, true, 2.5f)]
    [InlineData(-1.5f, true, -1.5f)]
    public void ZoomStepsPreservesFractionalWheelTicksAndClampsWholeNotches(float notches, bool precise, float expected)
    {
        Assert.Equal(expected, PreciseScroll.ZoomSteps(notches, precise));
    }
}
