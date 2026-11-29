namespace Horizon.UI;

/// <summary>
/// Pure allocation-free cosine-bell magnification helper for dock-style icon strips and launchers.
/// </summary>
public static class UIDockMagnifier
{
    /// <summary>
    /// Computes a smooth cosine-bell scale factor for an item at <paramref name="distancePx"/> from the pointer.
    /// Returns <c>1.0f</c> outside <paramref name="radiusPx"/> or when magnification is disabled.
    /// </summary>
    public static float ScaleForDistance(float distancePx, float radiusPx = 68.0f, float maxBoost = 0.24f)
    {
        float distance = MathF.Abs(distancePx);
        if (!(radiusPx > 0.0f) || !(maxBoost > 0.0f) || !(distance < radiusPx))
            return 1.0f;

        return 1.0f + maxBoost * (0.5f * (1.0f + MathF.Cos(MathF.PI * (distance / radiusPx))));
    }
}
