using System.Diagnostics;

using Horizon.Core;
using Horizon.Platform;

namespace Horizon.Tests;

public class FramePacerTests
{
    [Theory]
    [InlineData((int)FrameDemand.Interactive, 120, 120)]
    [InlineData((int)FrameDemand.Animating, 120, 120)]
    [InlineData((int)FrameDemand.Streaming, 120, 30)]
    [InlineData((int)FrameDemand.UnfocusedStreaming, 120, 10)]
    [InlineData((int)FrameDemand.Idle, 120, 0)]
    [InlineData((int)FrameDemand.Hidden, 120, 0)]
    [InlineData((int)FrameDemand.Streaming, 60, 30)]
    [InlineData((int)FrameDemand.UnfocusedStreaming, 60, 10)]
    [InlineData((int)FrameDemand.Interactive, 59.94, 59.94)]
    [InlineData((int)FrameDemand.Interactive, 165, 165)]
    [InlineData((int)FrameDemand.Animating, 240, 240)]
    [InlineData((int)FrameDemand.Streaming, 144, 28.8)]
    [InlineData((int)FrameDemand.UnfocusedStreaming, 144, 9.6)]
    public void Demand_chooses_an_even_divisor_of_the_reported_refresh(int demand, double refresh, double expected)
    {
        double result = FramePacer.TargetRate((FrameDemand)demand, refresh, 0, false, false, ThermalLevel.Nominal);
        Assert.Equal(expected, result, 6);
    }

    [Theory]
    [InlineData(false, true, ThermalLevel.Nominal, 120, 15, 5)]
    [InlineData(false, false, ThermalLevel.Fair, 120, 30, 10)]
    [InlineData(true, false, ThermalLevel.Nominal, 60, 15, 5)]
    [InlineData(false, false, ThermalLevel.Serious, 60, 20, 5)]
    [InlineData(true, false, ThermalLevel.Serious, 60, 15, 5)]
    [InlineData(false, false, ThermalLevel.Critical, 30, 10, 5)]
    [InlineData(true, true, ThermalLevel.Critical, 30, 10, 5)]
    public void Power_and_thermal_limit_demand_without_slowing_interaction_on_battery_alone(
        bool lowPower, bool battery, ThermalLevel thermal, double interactive, double streaming, double unfocused)
    {
        Assert.Equal(interactive, FramePacer.TargetRate(FrameDemand.Interactive, 120, 0, lowPower, battery, thermal));
        Assert.Equal(interactive, FramePacer.TargetRate(FrameDemand.Animating, 120, 0, lowPower, battery, thermal));
        Assert.Equal(streaming, FramePacer.TargetRate(FrameDemand.Streaming, 120, 0, lowPower, battery, thermal));
        Assert.Equal(unfocused, FramePacer.TargetRate(FrameDemand.UnfocusedStreaming, 120, 0, lowPower, battery, thermal));
    }

    [Theory]
    [InlineData(0, 0, 120)]
    [InlineData(0, 30, 30)]
    [InlineData(60, 120, 60)]
    [InlineData(144, 60, 48)]
    [InlineData(240, 30, 30)]
    public void Configured_rate_is_a_ceiling_when_display_timing_is_known(double display, double configured, double expected) =>
        Assert.Equal(expected, FramePacer.TargetRate(FrameDemand.Interactive, display, configured, false, false, ThermalLevel.Nominal));

    [Fact]
    public void Raises_demand_now_and_holds_it_for_150_ms_after_the_last_request()
    {
        var pacer = new FramePacer();
        FramePacing At(int ms, FrameDemand demand) =>
            pacer.Update(Stopwatch.Frequency * ms / 1000, demand, 120, 0, false, false, ThermalLevel.Nominal);

        Assert.Equal(FrameDemand.Streaming, At(0, FrameDemand.Streaming).Demand);
        Assert.Equal(FrameDemand.Interactive, At(50, FrameDemand.Interactive).Demand);
        Assert.Equal(FrameDemand.Interactive, At(100, FrameDemand.Interactive).Demand);
        Assert.Equal(FrameDemand.Interactive, At(249, FrameDemand.Streaming).Demand);
        Assert.Equal(FrameDemand.Streaming, At(250, FrameDemand.Streaming).Demand);
        Assert.Equal(FrameDemand.Hidden, At(251, FrameDemand.Hidden).Demand);
        Assert.Equal(FrameDemand.Animating, At(252, FrameDemand.Animating).Demand);
    }

    [Fact]
    public void Sustained_streaming_survives_long_gaps_and_lowers_after_it_ends()
    {
        var pacer = new FramePacer();
        long Milliseconds(int ms) => Stopwatch.Frequency * ms / 1000;

        Assert.False(pacer.HasStreamingDemand(0));
        Assert.True(pacer.SetStreaming(true, 0));
        Assert.True(pacer.HasStreamingDemand(Milliseconds(500)));
        Assert.False(pacer.SetStreaming(true, Milliseconds(600)));
        Assert.True(pacer.SetStreaming(false, Milliseconds(800)));
        Assert.False(pacer.SetStreaming(false, Milliseconds(900)));
        Assert.True(pacer.HasStreamingDemand(Milliseconds(949)));
        Assert.False(pacer.HasStreamingDemand(Milliseconds(950)));
    }

    [Fact]
    public void Power_cap_changes_immediately_even_during_the_lowering_delay()
    {
        var pacer = new FramePacer();
        Assert.Equal(120, pacer.Update(0, FrameDemand.Interactive, 120, 0, false, false, ThermalLevel.Nominal).TargetHz);
        var cooler = pacer.Update(1, FrameDemand.Streaming, 120, 0, false, false, ThermalLevel.Serious);
        Assert.Equal(FrameDemand.Interactive, cooler.Demand);
        Assert.Equal(60, cooler.TargetHz);
    }

    [Fact]
    public void Motion_leases_coalesce_renewals_and_expire_without_explicit_release()
    {
        var count = new MotionLease.Counter();
        MotionLease first = default, second = default;

        first.Renew(count, 500);
        first.Renew(count, 500);
        Assert.Equal(1, count.ActiveAt(500));
        second.Renew(count, 501);
        Assert.Equal(2, count.ActiveAt(501));
        Assert.Equal(1, count.ActiveAt(502));
        first.Renew(count, 502);
        Assert.Equal(1, count.ActiveAt(503));
        Assert.Equal(0, count.ActiveAt(504));
    }
}
