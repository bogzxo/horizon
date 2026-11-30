using Horizon.Platform;
using Horizon.Platform.Desktop;
using Xunit;

namespace Horizon.Tests.Platform;

public sealed class Win32BiometricsTests
{
    [Theory]
    [InlineData(0, true)]
    [InlineData(1, false)]
    [InlineData(2, false)]
    [InlineData(3, false)]
    [InlineData(4, false)]
    [InlineData(5, false)]
    [InlineData(6, false)]
    [InlineData(null, false)]
    public async Task Only_a_verified_result_authenticates(int? result, bool expected)
    {
        if (!OperatingSystem.IsWindows())
            return;

        var reported = new TaskCompletionSource<string>();
        using var provider = new Win32Biometrics(PlatformBiometrics.Current,
            _ => Win32Biometrics.Availability.Available, (reason, _) =>
            {
                Assert.Equal("Confirm test operation", reason);
                return result;
            }, report => reported.SetResult(report));

        Assert.Equal("Available", await reported.Task.WaitAsync(TimeSpan.FromSeconds(5)));
        Assert.Equal(expected, await provider.AuthenticateAsync("Confirm test operation"));
        Assert.True(provider.IsAvailable);
    }

    [Fact]
    public async Task An_unconfigured_device_never_requests_verification()
    {
        if (!OperatingSystem.IsWindows())
            return;

        int requests = 0;
        using var provider = new Win32Biometrics(PlatformBiometrics.Current,
            _ => Win32Biometrics.Availability.NotConfiguredForUser, (_, _) => Interlocked.Increment(ref requests), _ => { });

        Assert.False(await provider.AuthenticateAsync("Confirm test operation"));
        Assert.False(provider.IsAvailable);
        Assert.Equal(0, requests);
    }

    [Fact]
    public async Task An_interop_failure_disables_the_provider_for_the_session()
    {
        if (!OperatingSystem.IsWindows())
            return;

        int requests = 0;
        using var provider = new Win32Biometrics(PlatformBiometrics.Current,
            _ => Win32Biometrics.Availability.Available, (_, _) =>
            {
                Interlocked.Increment(ref requests);
                throw new InvalidOperationException("Test interop failure.");
            }, _ => { });

        Assert.False(await provider.AuthenticateAsync("Confirm test operation"));
        Assert.False(provider.IsAvailable);
        Assert.False(await provider.AuthenticateAsync("Confirm test operation"));
        Assert.Equal(1, requests);
    }
}
