namespace Horizon.UI.Skinning;

/// <summary>Semantic intent colour role resolved through <see cref="UISkin.ToneColor"/>.</summary>
public enum UITone
{
    /// <summary>Default neutral ink of the skin.</summary>
    Neutral = 0,

    /// <summary>The skin's accent colour.</summary>
    Accent,

    /// <summary>Positive confirmation or active completion (green).</summary>
    Success,

    /// <summary>Caution or attention needed (amber).</summary>
    Warning,

    /// <summary>Destructive action or error state (red).</summary>
    Danger,

    /// <summary>Informational or active status (blue).</summary>
    Info
}
