namespace Horizon.Platform;

/// <summary>
/// What the screen the window is on can do, delivered the way <see cref="DisplayColorInfo"/> is: a snapshot from
/// <see cref="IPlatformWindow.TimingInfo"/> and a change from <see cref="IPlatformEvents.DisplayTimingChanged"/>.
/// </summary>
/// <param name="RefreshHz">The most frames the screen shows a second, 0 when it isn't known.</param>
/// <param name="MinRefreshHz">The least it can drop to, equal to <paramref name="RefreshHz"/> on a fixed-rate screen.</param>
/// <param name="VariableRefresh">Whether the screen changes its own rate to what is drawn (ProMotion, adaptive sync).</param>
public readonly record struct DisplayTimingInfo(double RefreshHz, double MinRefreshHz, bool VariableRefresh)
{
    /// <summary>Nothing known about the screen. A refresh rate of 0 means "use the configured limit".</summary>
    public static DisplayTimingInfo Unknown => new(0.0, 0.0, false);

    /// <summary>Whether the platform reported a refresh rate.</summary>
    public bool IsKnown => RefreshHz > 0.0;
}
