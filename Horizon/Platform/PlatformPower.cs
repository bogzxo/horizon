namespace Horizon.Platform;

/// <summary>
/// Coarse thermal pressure level reported by the host OS (matches macOS <c>NSProcessInfoThermalState</c>).
/// </summary>
public enum ThermalLevel
{
    Nominal = 0,
    Fair = 1,
    Serious = 2,
    Critical = 3
}

/// <summary>
/// Reports the host machine's power source, energy-saving state, and thermal pressure so the engine can pace idle
/// and calm work more aggressively on battery, in Low Power Mode / Battery Saver, or under thermal pressure.
/// </summary>
public interface IPlatformPower
{
    /// <summary>Whether the device is currently running on battery power rather than AC.</summary>
    bool IsOnBattery { get; }

    /// <summary>Whether the OS energy-saving mode (macOS Low Power Mode, Windows Battery/Energy Saver, Linux low-power profile) is active.</summary>
    bool IsLowPowerMode { get; }

    /// <summary>Current thermal pressure level reported by the OS. Defaults to <see cref="ThermalLevel.Nominal"/>.</summary>
    ThermalLevel Thermal => ThermalLevel.Nominal;

    /// <summary>Raised when <see cref="IsOnBattery"/>, <see cref="IsLowPowerMode"/>, or <see cref="Thermal"/> changes. May fire on any thread.</summary>
    event Action? Changed;
}

/// <summary>
/// Global access point for the active <see cref="IPlatformPower"/> implementation. Defaults to a no-op AC provider
/// until a platform package (such as <c>Horizon.Platform.Desktop</c>) registers its native implementation.
/// </summary>
public static class PlatformPower
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformPower current = NoopPower.Instance;

    /// <summary>The active platform power provider.</summary>
    public static IPlatformPower Current => current;

    /// <summary>Whether the device is currently running on battery power.</summary>
    public static bool IsOnBattery => current.IsOnBattery;

    /// <summary>Whether the OS Low Power Mode / Battery Saver is currently active.</summary>
    public static bool IsLowPowerMode => current.IsLowPowerMode;

    /// <summary>The environment variable that forces <see cref="Thermal"/>, 0 to 3, for checks that can't heat a machine.</summary>
    public const string THERMAL_VARIABLE = "HORIZON_THERMAL";

    private static readonly Lazy<ThermalLevel?> ThermalOverride = new(() => ParseThermalOverride(Environment.GetEnvironmentVariable(THERMAL_VARIABLE)));

    /// <summary>
    /// Current thermal pressure level reported by the active provider, or the level <c>HORIZON_THERMAL</c> forces
    /// when it is set to 0 (nominal) to 3 (critical).
    /// </summary>
    public static ThermalLevel Thermal => ThermalOverride.Value ?? current.Thermal;

    /// <summary>The level a <c>HORIZON_THERMAL</c> value forces: 0 to 3, or a level's name; null for unset or anything else.</summary>
    public static ThermalLevel? ParseThermalOverride(string? value)
    {
        if (string.IsNullOrWhiteSpace(value))
            return null;

        string text = value.Trim();
        if (int.TryParse(text, System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out int number))
            return number is >= 0 and <= 3 ? (ThermalLevel)number : null;

        return Enum.TryParse(text, ignoreCase: true, out ThermalLevel level) && Enum.IsDefined(level) ? level : null;
    }

    /// <summary>Whether the engine should conserve energy (either Low Power Mode is active or the machine is on battery).</summary>
    public static bool SavesEnergy
    {
        get
        {
            IPlatformPower provider = current;
            return provider.IsLowPowerMode || provider.IsOnBattery;
        }
    }

    /// <summary>Raised when the active provider reports a power-state transition.</summary>
    public static event Action? Changed;

    /// <summary>Replaces the active power provider and forwards its <see cref="IPlatformPower.Changed"/> notifications.</summary>
    public static void Register(IPlatformPower provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        Swap(provider);
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformPower? overrideProvider)
    {
        IPlatformPower previous = Swap(overrideProvider ?? NoopPower.Instance);
        return new TestingScope(previous);
    }

    private static IPlatformPower Swap(IPlatformPower next)
    {
        lock (Gate)
        {
            IPlatformPower previous = current;
            if (ReferenceEquals(previous, next))
                return previous;

            previous.Changed -= OnProviderChanged;
            current = next;
            next.Changed += OnProviderChanged;
            return previous;
        }
    }

    private static void OnProviderChanged() => Changed?.Invoke();

    private sealed class TestingScope(IPlatformPower previous) : IDisposable
    {
        private IPlatformPower? restore = previous;

        public void Dispose()
        {
            IPlatformPower? target = Interlocked.Exchange(ref restore, null);
            if (target is not null)
                Swap(target);
        }
    }

    private sealed class NoopPower : IPlatformPower
    {
        public static readonly NoopPower Instance = new();
        public bool IsOnBattery => false;
        public bool IsLowPowerMode => false;
        public event Action? Changed
        {
            add { }
            remove { }
        }
    }
}
