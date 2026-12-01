using System.Numerics;

using ThreeBody.Simulation;

namespace ThreeBody.Rendering;

/// <summary>Where the picture is seen from.</summary>
public enum FrameKind
{
    /// <summary>At rest with the centre of mass, the way the physics is written.</summary>
    Inertial,
    /// <summary>Riding along with one body, which stays in the middle. Not turning.</summary>
    Follow,
    /// <summary>Turning with the two heaviest bodies, which stay where they are, the lighter to the right of the heavier.</summary>
    Turning
}

/// <summary>
/// One way of looking at the world at one moment: an origin that may be moving, axes that may be turning, and a lens,
/// the point looked at and how many pixels a unit of length is. Places and velocities go through it both ways. What
/// comes out is in pixels from the middle of the window, up being up, and it is worked out in double precision all
/// the way: the Moon is drawn exactly although it is 1 AU from zero and the view is a hundredth of that across,
/// which single precision numbers of the world could not do.
/// </summary>
public readonly struct Frame
{
    public static readonly Frame Identity = new(0, 0, 1, 0, 0, 0, 0);

    private readonly double ox, oy, cos, sin, ovx, ovy, spin;
    private readonly double lx, ly, zoom;

    /// <param name="spin">How fast the axes turn, radians per unit of time, anticlockwise.</param>
    public Frame(double ox, double oy, double cos, double sin, double ovx, double ovy, double spin, double lx = 0, double ly = 0, double zoom = 1)
    {
        this.ox = ox; this.oy = oy; this.cos = cos; this.sin = sin; this.ovx = ovx; this.ovy = ovy; this.spin = spin;
        this.lx = lx; this.ly = ly; this.zoom = zoom;
    }

    /// <summary>Pixels in a unit of length.</summary>
    public double Zoom => zoom;

    /// <summary>The same frame looked at through a lens.</summary>
    public Frame Through(double centreX, double centreY, double pixelsPerUnit) => new(ox, oy, cos, sin, ovx, ovy, spin, centreX, centreY, pixelsPerUnit);

    /// <summary>A place of the world in the frame's own coordinates, before the lens.</summary>
    public (double X, double Y) ToFrame(double x, double y)
    {
        double dx = x - ox, dy = y - oy;
        return (cos * dx + sin * dy, -sin * dx + cos * dy);
    }

    /// <summary>A place in the frame's own coordinates as pixels.</summary>
    public Vector2 Lens(double fx, double fy) => new((float)((fx - lx) * zoom), (float)((fy - ly) * zoom));

    public Vector2 ToView(double x, double y)
    {
        var (fx, fy) = ToFrame(x, y);
        return Lens(fx, fy);
    }

    public (double X, double Y) ToWorld(Vector2 view)
    {
        double fx = view.X / zoom + lx, fy = view.Y / zoom + ly;
        return (ox + cos * fx - sin * fy, oy + sin * fx + cos * fy);
    }

    /// <summary>A direction of the world as the view shows it.</summary>
    public Vector2 Turn(double x, double y) => new((float)(cos * x + sin * y), (float)(-sin * x + cos * y));

    /// <summary>The speed something at a place has as seen in the frame, in its own units.</summary>
    public double Speed(double x, double y, double vx, double vy)
    {
        double rx = x - ox, ry = y - oy;
        double ux = vx - ovx + spin * ry, uy = vy - ovy - spin * rx;
        return Math.Sqrt(ux * ux + uy * uy);
    }

    /// <summary>The velocity something at a place has as seen in the view, pixels per unit of time.</summary>
    public Vector2 VelocityToView(double x, double y, double vx, double vy)
    {
        double rx = x - ox, ry = y - oy;
        double ux = vx - ovx + spin * ry, uy = vy - ovy - spin * rx;
        return new Vector2((float)((cos * ux + sin * uy) * zoom), (float)((-sin * ux + cos * uy) * zoom));
    }

    /// <summary>The velocity in the world of something at a place that moves a given way in the view.</summary>
    public (double VX, double VY) VelocityToWorld(double x, double y, Vector2 view)
    {
        double rx = x - ox, ry = y - oy;
        double vx = view.X / zoom, vy = view.Y / zoom;
        double ux = cos * vx - sin * vy, uy = sin * vx + cos * vy;
        return (ux + ovx - spin * ry, uy + ovy + spin * rx);
    }
}

/// <summary>
/// The frame the scene is looked at through, worked out from the bodies every tick, and what it was at any row of
/// the history, which is what a trail is drawn through: where a body was as seen from where the frame was then.
/// </summary>
public sealed class FrameView
{
    /// <summary>What is asked for. What is had can be less, see <see cref="Effective"/>.</summary>
    public FrameKind Kind { get; set; }

    /// <summary>Who is followed.</summary>
    public Body? Focus { get; set; }

    /// <summary>What it comes to: following a body that is gone, or turning with fewer than two bodies, is the inertial frame.</summary>
    public FrameKind Effective { get; private set; }

    /// <summary>The two bodies a turning frame turns with, the heavier first.</summary>
    public Body? Heavy { get; private set; }
    public Body? Light { get; private set; }

    public Frame Now { get; private set; } = Frame.Identity;

    /// <summary>The point of the frame in the middle of the window, and how much of the frame the height of the window shows.</summary>
    public double CentreX { get; private set; }
    public double CentreY { get; private set; }
    public double Span { get; private set; } = 4.0;

    private History.Track? focusTrack, heavyTrack, lightTrack;
    private double heavyShare, lightShare;

    /// <summary>Works the frame out from the bodies as they are, through the lens it had.</summary>
    public void Update(NBodySystem sim)
    {
        var bodies = sim.Bodies;
        Heavy = Light = null;
        foreach (var b in bodies)
        {
            if (Heavy == null || b.Mass > Heavy.Mass) { Light = Heavy; Heavy = b; }
            else if (Light == null || b.Mass > Light.Mass) Light = b;
        }

        Effective = Kind;
        if (Kind == FrameKind.Follow && (Focus == null || !bodies.Contains(Focus))) Effective = FrameKind.Inertial;
        if (Kind == FrameKind.Turning && (Heavy == null || Light == null)) Effective = FrameKind.Inertial;

        focusTrack = heavyTrack = lightTrack = null;
        double zoom = Now.Zoom;
        switch (Effective)
        {
            case FrameKind.Follow:
                var f = Focus!;
                Now = new Frame(f.X, f.Y, 1, 0, f.VX, f.VY, 0, CentreX, CentreY, zoom);
                focusTrack = sim.History.Of(f);
                break;

            case FrameKind.Turning:
                var h = Heavy!; var l = Light!;
                double total = h.Mass + l.Mass;
                heavyShare = h.Mass / total; lightShare = l.Mass / total;
                double dx = l.X - h.X, dy = l.Y - h.Y, d2 = dx * dx + dy * dy;
                if (!(d2 > 0.0)) { Effective = FrameKind.Inertial; Now = Frame.Identity.Through(CentreX, CentreY, zoom); break; }
                double d = Math.Sqrt(d2);
                double turning = (dx * (l.VY - h.VY) - dy * (l.VX - h.VX)) / d2;
                Now = new Frame(
                    heavyShare * h.X + lightShare * l.X, heavyShare * h.Y + lightShare * l.Y, dx / d, dy / d,
                    heavyShare * h.VX + lightShare * l.VX, heavyShare * h.VY + lightShare * l.VY, turning, CentreX, CentreY, zoom);
                heavyTrack = sim.History.Of(h);
                lightTrack = sim.History.Of(l);
                break;

            default:
                Now = Frame.Identity.Through(CentreX, CentreY, zoom);
                break;
        }
    }

    /// <summary>Points the lens: the place of the frame in the middle of the window and how much of it the window's height shows.</summary>
    public void Look(double centreX, double centreY, double span, float windowHeight)
    {
        CentreX = centreX; CentreY = centreY; Span = span;
        Now = Now.Through(centreX, centreY, Math.Max(1.0f, windowHeight) / Math.Max(span, 1e-300));
    }

    /// <summary>
    /// Where a place is in the view as the frame will be once the bodies have moved on: the same frame, read off a
    /// copy of the system that was run ahead (its bodies in the order of the real ones).
    /// </summary>
    public Vector2 ViewAhead(IReadOnlyList<Body> real, IReadOnlyList<Body> ahead, double x, double y)
    {
        static Body? Twin(IReadOnlyList<Body> real, IReadOnlyList<Body> ahead, Body? body)
        {
            for (int i = 0; i < real.Count && i < ahead.Count; i++)
                if (ReferenceEquals(real[i], body)) return ahead[i];
            return null;
        }

        switch (Effective)
        {
            case FrameKind.Follow when Twin(real, ahead, Focus) is { } f:
                return Now.Lens(x - f.X, y - f.Y);

            case FrameKind.Turning when Twin(real, ahead, Heavy) is { } h && Twin(real, ahead, Light) is { } l:
                return Now.Lens(Turned(h.X, h.Y, l.X, l.Y, x, y, out double ty), ty);
        }
        return Now.Lens(x, y);
    }

    /// <summary>The oldest row of the history the frame is known at, later than any when the frame's own bodies have no rows.</summary>
    public long OldestRow(History history) => Effective switch
    {
        FrameKind.Follow => focusTrack == null ? long.MaxValue : history.OldestOf(focusTrack),
        FrameKind.Turning => heavyTrack == null || lightTrack == null ? long.MaxValue : Math.Max(history.OldestOf(heavyTrack), history.OldestOf(lightTrack)),
        _ => history.Oldest
    };

    /// <summary>Where a place of the world at a row of the history is in the view, seen from where the frame was at that row.</summary>
    public Vector2 ViewAt(long row, double x, double y)
    {
        switch (Effective)
        {
            case FrameKind.Follow:
            {
                var (fx, fy) = History.At(focusTrack!, row);
                return Now.Lens(x - fx, y - fy);
            }
            case FrameKind.Turning:
            {
                var (hx, hy) = History.At(heavyTrack!, row);
                var (lx, ly) = History.At(lightTrack!, row);
                return Now.Lens(Turned(hx, hy, lx, ly, x, y, out double ty), ty);
            }
            default:
                return Now.Lens(x, y);
        }
    }

    // A place in the frame that turns with two bodies, given where those were
    private double Turned(double hx, double hy, double lx, double ly, double x, double y, out double fy)
    {
        double dx = lx - hx, dy = ly - hy;
        double d = Math.Sqrt(dx * dx + dy * dy);
        if (!(d > 0.0)) { fy = y; return x; }
        double rx = x - (heavyShare * hx + lightShare * lx), ry = y - (heavyShare * hy + lightShare * ly);
        fy = (-dy * rx + dx * ry) / d;
        return (dx * rx + dy * ry) / d;
    }
}
