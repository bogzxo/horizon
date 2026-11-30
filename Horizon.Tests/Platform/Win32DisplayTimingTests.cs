using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

public sealed class Win32DisplayTimingTests
{
    [Theory]
    [InlineData(60000u, 1001u, 59.94005994)]
    [InlineData(144000u, 1000u, 144)]
    [InlineData(240u, 1u, 240)]
    [InlineData(60u, 0u, 0)]
    public void RefreshRateKeepsFractionalAndHighRates(uint numerator, uint denominator, double expected)
    {
        Assert.Equal(expected, Win32DisplayRates.Hertz(numerator, denominator), precision: 7);
    }

    [Theory]
    [InlineData(144, 0, false, 144, 144, false)]
    [InlineData(60, 120, true, 120, 60, true)]
    [InlineData(60, 120, false, 60, 60, false)]
    [InlineData(60, 0, true, 60, 60, false)]
    public void DynamicRefreshRequiresBothRates(double path, double physical, bool boost,
        double expectedMax, double expectedMin, bool variable)
    {
        Assert.Equal(new DisplayTimingInfo(expectedMax, expectedMin, variable),
            Win32DisplayRates.Timing(path, physical, boost));
    }
}
