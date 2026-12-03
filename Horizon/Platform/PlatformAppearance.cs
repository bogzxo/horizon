namespace Horizon.Platform;

/// <summary>
/// Global access point for the active <see cref="IPlatformAppearance"/> implementation. Defaults to a safe no-op
/// light appearance with no accessibility overrides until a platform host registers its native implementation.
/// </summary>
public static class PlatformAppearance
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformAppearance current = NoopAppearance.Instance;

    /// <summary>The active platform appearance provider.</summary>
    public static IPlatformAppearance Current => current;

    /// <summary>
    /// Whether a platform registered a provider of its own, so the values here are the system's and not the light,
    /// do-nothing default's. Something that follows the system's light and dark asks this first.
    /// </summary>
    public static bool IsSupported => current is not NoopAppearance;

    /// <summary>Whether the system is currently in dark appearance.</summary>
    public static bool IsDark => current.IsDark;

    /// <summary>The system's accent colour in sRGB (0..1 per channel), or null when unavailable.</summary>
    public static (float R, float G, float B)? Accent => current.Accent;

    /// <summary>Whether the system accessibility setting requests reduced motion.</summary>
    public static bool ReduceMotion => current.ReduceMotion;

    /// <summary>Whether the system accessibility setting requests reduced transparency.</summary>
    public static bool ReduceTransparency => current.ReduceTransparency;

    /// <summary>Whether the system accessibility setting requests increased contrast.</summary>
    public static bool IncreaseContrast => current.IncreaseContrast;

    /// <summary>Whether the system accessibility setting requests differentiating state without colour alone.</summary>
    public static bool DifferentiateWithoutColor => current.DifferentiateWithoutColor;

    /// <summary>Raised when the active provider reports an appearance, accent, or accessibility option change.</summary>
    public static event Action? Changed;

    /// <summary>Replaces the active appearance provider and forwards its <see cref="IPlatformAppearance.Changed"/> notifications.</summary>
    public static void Register(IPlatformAppearance provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        Swap(provider);
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformAppearance? overrideProvider)
    {
        IPlatformAppearance previous = Swap(overrideProvider ?? NoopAppearance.Instance);
        return new TestingScope(previous);
    }

    private static IPlatformAppearance Swap(IPlatformAppearance next)
    {
        lock (Gate)
        {
            IPlatformAppearance previous = current;
            if (ReferenceEquals(previous, next))
                return previous;

            previous.Changed -= OnProviderChanged;
            current = next;
            next.Changed += OnProviderChanged;
            return previous;
        }
    }

    private static void OnProviderChanged() => Changed?.Invoke();

    private sealed class TestingScope(IPlatformAppearance previous) : IDisposable
    {
        private IPlatformAppearance? restore = previous;

        public void Dispose()
        {
            IPlatformAppearance? target = Interlocked.Exchange(ref restore, null);
            if (target is not null)
                Swap(target);
        }
    }

    private sealed class NoopAppearance : IPlatformAppearance
    {
        public static readonly NoopAppearance Instance = new();
        public bool IsDark => false;
        public (float R, float G, float B)? Accent => null;
        public event Action Changed
        {
            add { }
            remove { }
        }
    }
}
