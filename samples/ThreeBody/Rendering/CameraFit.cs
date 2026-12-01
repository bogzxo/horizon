using System.Numerics;

using ThreeBody.Simulation;

namespace ThreeBody.Rendering;

/// <summary>
/// Keeps the bodies in view by smoothly moving and zooming where the frame is looked at. It looks at their centre
/// of mass and takes in the furthest of them all the way round, so an orbit that is on screen at one end is on
/// screen at the other, and the view only moves when the system really does. A body that has left for good is let
/// go once two others remain to look at, or the view would follow it out forever and the rest would shrink to a dot.
/// </summary>
public sealed class CameraFit
{
    private bool first = true;

    public double CentreX { get; private set; }
    public double CentreY { get; private set; }

    /// <summary>Units of the frame across the height of the window.</summary>
    public double Span { get; private set; } = 4.0;

    public void Snap() => first = true;

    /// <param name="leftInset">Screen pixels on the left covered by the HUD, the bodies are fitted into the rest.</param>
    public void Update(NBodySystem sim, FrameView frame, Vector2 window, float dt, float leftInset = 0.0f)
    {
        float freeWidth = MathF.Max(1.0f, window.X - leftInset), height = MathF.Max(1.0f, window.Y);

        int staying = 0;
        foreach (var b in sim.Bodies) if (!b.Escaped) staying++;
        bool all = staying < 2;

        double mass = 0, cx = 0, cy = 0, largest = 0;
        foreach (var b in sim.Bodies)
        {
            if (b.Escaped && !all) continue;
            var (x, y) = frame.Now.ToFrame(b.X, b.Y);
            mass += b.Mass; cx += b.Mass * x; cy += b.Mass * y;
            largest = Math.Max(largest, b.Radius);
        }
        if (mass > 0) { cx /= mass; cy /= mass; }

        double reach = 0;
        foreach (var b in sim.Bodies)
        {
            if (b.Escaped && !all) continue;
            var (x, y) = frame.Now.ToFrame(b.X, b.Y);
            reach = Math.Max(reach, Math.Sqrt((x - cx) * (x - cx) + (y - cy) * (y - cy)));
        }

        // The furthest body all the way round with a fifth to spare, and never closer than a few of the biggest body across
        double aspect = Math.Min(1.0, freeWidth / height);
        double targetSpan = Math.Max(2.0 * reach * 1.22 / aspect, largest * 12.0);
        if (!(targetSpan > 0.0)) targetSpan = Span;

        if (first)
        {
            CentreX = cx; CentreY = cy; Span = targetSpan;
            first = false;
        }
        else
        {
            double k = 1.0 - Math.Exp(-3.0 * dt);
            CentreX += (cx - CentreX) * k; CentreY += (cy - CentreY) * k;
            // Zoom out fast, in slowly, so a body never leaves the screen and the view doesn't pump with every orbit
            double kz = targetSpan > Span ? 1.0 - Math.Exp(-5.0 * dt) : 1.0 - Math.Exp(-0.5 * dt);
            Span += (targetSpan - Span) * kz;
        }
    }

    /// <summary>The middle of the window when the bodies are to sit in the middle of what the HUD leaves free.</summary>
    public (double X, double Y) Looking(Vector2 window, float leftInset) =>
        (CentreX - leftInset * 0.5 * Span / Math.Max(1.0f, window.Y), CentreY);
}
