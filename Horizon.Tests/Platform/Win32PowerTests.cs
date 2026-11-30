using Horizon.Platform;
using Horizon.Platform.Desktop;
using Horizon.Tests.Core;

namespace Horizon.Tests.Platform;

[Collection(RealProcessesCollection.NAME)]
public sealed class Win32PowerTests
{
    private static readonly Win32PowerState Ac = new(Win32PowerSource.Ac, Win32EnergySaver.Off, Win32DisplayPower.On);

    [Theory]
    [InlineData(0, (int)Win32PowerSource.Ac)]
    [InlineData(1, (int)Win32PowerSource.Battery)]
    [InlineData(2, (int)Win32PowerSource.Ups)]
    [InlineData(3, (int)Win32PowerSource.Ac)]
    public void PowerSourcePayload(uint value, int expected) =>
        Assert.Equal(Ac with { Source = (Win32PowerSource)expected }, Ac.Apply(Win32PowerState.SourceSetting, value));

    [Theory]
    [InlineData(0, false, (int)Win32EnergySaver.Off)]
    [InlineData(1, false, (int)Win32EnergySaver.Standard)]
    [InlineData(2, false, (int)Win32EnergySaver.High)]
    [InlineData(3, false, (int)Win32EnergySaver.Off)]
    [InlineData(0, true, (int)Win32EnergySaver.Off)]
    [InlineData(1, true, (int)Win32EnergySaver.Standard)]
    [InlineData(2, true, (int)Win32EnergySaver.Off)]
    public void EnergySaverPayload(uint value, bool legacy, int expected)
    {
        Guid setting = legacy ? Win32PowerState.LegacySaverSetting : Win32PowerState.EnergySaverSetting;
        Assert.Equal(Ac with { Saver = (Win32EnergySaver)expected }, Ac.Apply(setting, value));
    }

    [Theory]
    [InlineData(0, (int)Win32DisplayPower.Off)]
    [InlineData(1, (int)Win32DisplayPower.On)]
    [InlineData(2, (int)Win32DisplayPower.Dimmed)]
    [InlineData(3, (int)Win32DisplayPower.On)]
    public void ConsoleDisplayPayload(uint value, int expected) =>
        Assert.Equal(Ac with { Display = (Win32DisplayPower)expected }, Ac.Apply(Win32PowerState.DisplaySetting, value));

    [Theory]
    [InlineData(false, false, false, false)]
    [InlineData(false, false, true, true)]
    [InlineData(false, true, false, true)]
    [InlineData(false, true, true, true)]
    [InlineData(true, false, false, true)]
    [InlineData(true, false, true, true)]
    [InlineData(true, true, false, true)]
    [InlineData(true, true, true, true)]
    public void OcclusionTracksCloakLockAndDisplayPower(bool cloaked, bool locked, bool displayOff, bool expected)
    {
        Win32DisplayPower display = displayOff ? Win32DisplayPower.Off : Win32DisplayPower.On;
        Assert.Equal(expected, new Win32VisibilityState(cloaked, locked, display).IsOccluded);
    }

    [Fact]
    public void DimmingDoesNotMakeTheWindowOccluded() =>
        Assert.False(new Win32VisibilityState(false, false, Win32DisplayPower.Dimmed).IsOccluded);

    [Fact]
    public void OnlyDormantAndIdleApplicationsThrottleTheProcess()
    {
        Assert.Equal(new Win32EfficiencyPolicy(false, false), Win32EfficiencyPolicy.For(false, true, true, false));
        Assert.Equal(new Win32EfficiencyPolicy(false, false), Win32EfficiencyPolicy.For(true, false, false, true));
        Assert.Equal(new Win32EfficiencyPolicy(true, false), Win32EfficiencyPolicy.For(true, true, false, false));
        Assert.Equal(new Win32EfficiencyPolicy(true, false), Win32EfficiencyPolicy.For(true, true, true, true));
        Assert.Equal(new Win32EfficiencyPolicy(true, true), Win32EfficiencyPolicy.For(true, true, true, false));
        Assert.Equal(new Win32EfficiencyPolicy(false, false), Win32EfficiencyPolicy.For(true, false, false, false));
    }

    [Fact]
    public void SyntheticNotificationsPublishEachPowerChangeOnce()
    {
        if (!OperatingSystem.IsWindows())
            return;

        using var power = new Win32Power();
        int powerChanges = 0, displayChanges = 0;
        power.Changed += () => powerChanges++;
        power.DisplayChanged += () => displayChanges++;
        power.Apply(Win32PowerState.SourceSetting, 1);
        power.Apply(Win32PowerState.SourceSetting, 1);
        power.Apply(Win32PowerState.EnergySaverSetting, 1);
        power.Apply(Win32PowerState.EnergySaverSetting, 3);
        power.Apply(Win32PowerState.DisplaySetting, 0);

        Assert.Equal(2, powerChanges);
        Assert.Equal(1, displayChanges);
        Assert.True(power.IsOnBattery);
        Assert.True(power.IsLowPowerMode);
        Assert.Equal(Win32DisplayPower.Off, power.State.Display);
    }

    [Fact]
    public void NativeActivityStaysHeldUntilTheLastLeaseEnds()
    {
        if (!OperatingSystem.IsWindows())
            return;

        string path = Path.GetTempFileName();
        try
        {
            using var report = Win32Report.UseForTesting(path);
            using var provider = new Win32Activity();
            provider.Install();

            using (PlatformActivity.Hold("Activity test"))
            {
                using (PlatformActivity.Hold("Overlapping activity test"))
                    Assert.Equal("1", Win32Report.Get("activity.held"));
                Assert.Equal("1", Win32Report.Get("activity.held"));
            }
            Assert.Equal("0", Win32Report.Get("activity.held"));
        }
        finally
        {
            File.Delete(path);
        }
    }
}
