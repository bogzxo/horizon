using System.Numerics;

using Horizon.Rendering.Primitives;

using ThreeBody.Simulation;

namespace ThreeBody.Rendering;

/// <summary>
/// Writes the picture down as shapes, in three lots that are drawn one over the other: the backdrop, the trails and
/// orbits, and the bodies with what is marked on them. Everything is in the coordinates of the view (see
/// <see cref="Frame"/>). All on the simulation thread.
/// </summary>
public sealed class BodyRenderer
{
    private const int StarCount = 260;
    private const int CloudCount = 9;
    private const int GridSegments = 44;            // pieces a grid line is bent in
    private const float TrailStepPixels = 2.5f;     // a trail gets a point every so far on screen, however densely its history was written
    private const float ArrowPixels = 60.0f;        // the length of the velocity arrow of the fastest body

    private readonly Vector4[] stars;    // x, y in 0..1, z depth (parallax), w size/brightness
    private readonly Vector4[] clouds;   // x, y in 0..1, z size, w which colour
    private readonly List<Vector2> points = new();
    private readonly List<(Vector2 At, float Reach, float Depth)> wells = new();
    private float arrowScale;
    private float time;

    /// <summary>Velocity vectors on bodies.</summary>
    public bool ShowVelocity { get; set; } = true;

    /// <summary>Marker at the centre of mass.</summary>
    public bool ShowCentreOfMass { get; set; } = true;

    /// <summary>The grid, pulled in toward every body like a sheet with weights on it.</summary>
    public bool ShowGrid { get; set; } = true;

    /// <summary>The five Lagrange points of the two heaviest bodies.</summary>
    public bool ShowLagrange { get; set; }

    /// <summary>
    /// World length of a velocity arrow per unit of speed. It follows the bodies so the fastest one's arrow is a
    /// fixed length on screen, and a body thrown in by a drag gets the velocity whose arrow the drag was.
    /// </summary>
    public float ArrowScale => arrowScale;

    public BodyRenderer()
    {
        var rng = new Random(7);
        stars = new Vector4[StarCount];
        for (int i = 0; i < StarCount; i++)
        {
            float bright = rng.NextSingle();
            stars[i] = new Vector4(rng.NextSingle(), rng.NextSingle(), 0.03f + 0.2f * rng.NextSingle(), bright * bright * bright);
        }
        clouds = new Vector4[CloudCount];
        for (int i = 0; i < CloudCount; i++)
            clouds[i] = new Vector4(rng.NextSingle(), rng.NextSingle(), 0.25f + 0.35f * rng.NextSingle(), rng.NextSingle());
    }

    /// <summary>
    /// The radius a body is drawn at: its real one, but never under a few pixels, or the Earth would be a
    /// thousandth of a pixel across with the whole of its orbit on screen.
    /// </summary>
    /// <param name="zoom">Pixels in a unit of length, see <see cref="Frame.Zoom"/>.</param>
    public static float DrawRadius(Body body, double zoom)
    {
        float least = body.Kind switch
        {
            BodyKind.Star => 5.5f,
            BodyKind.BlackHole => 6.0f,
            BodyKind.Body => 4.0f,
            BodyKind.Planet => 4.0f,
            BodyKind.Moon => 2.8f,
            _ => 1.8f
        };
        return MathF.Max((float)(body.Radius * zoom), least);
    }

    /// <summary>Brings the arrow scale and the clock of the animations up to date. Once a tick before describing, with snap to jump there.</summary>
    public void Update(NBodySystem sim, FrameView frame, float span, float upp, float dt, bool snap, bool hold = false)
    {
        time += dt;
        if (hold && arrowScale > 0.0f) return;   // a drag is being read against the scale as it is

        float fastest = 0.0f;
        double mass = 0.0;
        foreach (var b in sim.Bodies)
        {
            mass += b.Mass;
            fastest = MathF.Max(fastest, frame.Now.VelocityToView(b.X, b.Y, b.VX, b.VY).Length());
        }
        // Nothing moving (bodies at rest, or seen from a frame they all stand still in): the speed of an orbit the size of the view
        float orbital = (float)(Math.Sqrt(Math.Max(mass, 1e-30) / Math.Max(span, 1e-30)) * frame.Now.Zoom);
        if (fastest < 0.05f * orbital) fastest = orbital;

        float target = ArrowPixels * upp / fastest;
        arrowScale = snap || !(arrowScale > 0.0f) ? target : arrowScale + (target - arrowScale) * 0.08f;
    }

    /* The backdrop */

    /// <param name="cam">The middle of the view.</param>
    /// <param name="span">Units of the view across the height of the window.</param>
    public void DescribeBackdrop(ShapeList shapes, NBodySystem sim, FrameView frame, Vector2 cam, float span, Vector2 window)
    {
        float upp = span / MathF.Max(1.0f, window.Y);
        float aspect = window.X / MathF.Max(1.0f, window.Y);
        float w = span * aspect * 1.1f, h = span * 1.1f;

        // Clouds of gas, fixed to the screen and slowly breathing: a few big discs each, one inside the other, almost clear
        for (int i = 0; i < clouds.Length; i++)
        {
            var c = clouds[i];
            var colour = c.W < 0.3f ? new Vector3(0.38f, 0.10f, 0.75f) : c.W < 0.55f ? new Vector3(0.04f, 0.45f, 0.55f)
                : c.W < 0.8f ? new Vector3(0.70f, 0.08f, 0.42f) : new Vector3(0.10f, 0.22f, 0.80f);
            float breath = 1.0f + 0.08f * MathF.Sin(time * 0.11f + i * 1.7f);
            var p = new Vector2(cam.X + (c.X - 0.5f + 0.02f * MathF.Sin(time * 0.05f + i)) * w, cam.Y + (c.Y - 0.5f + 0.02f * MathF.Cos(time * 0.04f + i * 2.0f)) * h);
            const int Layers = 7;
            for (int k = Layers; k >= 1; k--)
            {
                float t = (float)k / Layers;
                shapes.FillCircle(p, h * c.Z * breath * t, new Vector4(colour, 0.011f));
            }
        }

        foreach (var s in stars)
        {
            // Far away stars: they barely slide as the camera moves, the nearer ones a little more, wrapped round the view
            float u = s.X - (float)(frame.CentreX / frame.Span % 64.0) * s.Z, v = s.Y - (float)(frame.CentreY / frame.Span % 64.0) * s.Z;
            u -= MathF.Floor(u);
            v -= MathF.Floor(v);
            var p = new Vector2(cam.X + (u - 0.5f) * w, cam.Y + (v - 0.5f) * h);
            // A few are warm, a few blue, most white, and they all twinkle at their own pace
            float tint = s.X * 7.0f % 1.0f;
            var colour = tint < 0.15f ? new Vector3(1.0f, 0.75f, 0.6f) : tint > 0.75f ? new Vector3(0.65f, 0.78f, 1.0f) : new Vector3(0.9f, 0.92f, 1.0f);
            float twinkle = 0.75f + 0.25f * MathF.Sin(time * (0.6f + 2.5f * s.Y) + s.X * 40.0f);
            shapes.FillCircle(p, upp * (0.55f + 1.7f * s.W), new Vector4(colour, (0.18f + 0.8f * s.W) * twinkle));
        }

        if (ShowGrid) DescribeGrid(shapes, sim, frame, w, h);
    }

    // The grid as a sheet with the bodies resting on it: every point of it is drawn toward each body, more the nearer
    // and the heavier, and the lines light up where they are pulled. A picture of the potential, not a measurement.
    private void DescribeGrid(ShapeList shapes, NBodySystem sim, FrameView frame, float w, float h)
    {
        // Only what is near the view bends it, each by its share of the heaviest of those
        wells.Clear();
        double heaviest = 0.0;
        foreach (var b in sim.Bodies)
        {
            var p = frame.Now.ToView(b.X, b.Y);
            if (MathF.Abs(p.X) < w && MathF.Abs(p.Y) < h) heaviest = Math.Max(heaviest, b.Mass);
        }
        foreach (var b in sim.Bodies)
        {
            var p = frame.Now.ToView(b.X, b.Y);
            if (!(heaviest > 0.0) || MathF.Abs(p.X) > w * 1.5f || MathF.Abs(p.Y) > h * 1.5f) continue;
            float share = (float)Math.Cbrt(Math.Min(1.0, b.Mass / heaviest));
            if (share < 0.02f || wells.Count >= 12) continue;
            wells.Add((p, h * 0.12f * share, 0.55f + 0.25f * share));
        }

        // Lines of the frame a power of two apart, about twelve up the window, laid out in its units and bent in pixels
        double zoom = frame.Now.Zoom;
        double spacing = Math.Pow(2.0, Math.Round(Math.Log2(frame.Span / 12.0)));
        double halfW = 0.5 * w / zoom, halfH = 0.5 * h / zoom;
        long kx0 = (long)Math.Floor((frame.CentreX - halfW) / spacing), kx1 = (long)Math.Ceiling((frame.CentreX + halfW) / spacing);
        long ky0 = (long)Math.Floor((frame.CentreY - halfH) / spacing), ky1 = (long)Math.Ceiling((frame.CentreY + halfH) / spacing);
        double x0 = kx0 * spacing, x1 = kx1 * spacing, y0 = ky0 * spacing, y1 = ky1 * spacing;

        for (long k = kx0; k <= kx1 && k - kx0 < 48; k++)
            GridLine(shapes, frame.Now.Lens(k * spacing, y0), frame.Now.Lens(k * spacing, y1), 1.0f);
        for (long k = ky0; k <= ky1 && k - ky0 < 48; k++)
            GridLine(shapes, frame.Now.Lens(x0, k * spacing), frame.Now.Lens(x1, k * spacing), 1.0f);
    }

    private void GridLine(ShapeList shapes, Vector2 from, Vector2 to, float upp)
    {
        Vector2 previous = default;
        float previousPull = 0.0f;
        for (int i = 0; i <= GridSegments; i++)
        {
            var p = Vector2.Lerp(from, to, (float)i / GridSegments);
            var moved = p;
            float pull = 0.0f;
            foreach (var (at, reach, depth) in wells)
            {
                var d = at - p;
                float f = depth * reach * reach / (d.LengthSquared() + reach * reach);
                moved += d * f;
                pull += f;
            }
            pull = MathF.Min(pull, 1.0f);
            if (i > 0)
            {
                float lit = 0.5f * (pull + previousPull);
                // Deep blue far from anything, through cyan to nearly white down a well
                var colour = new Vector4(0.22f + 0.6f * lit * lit, 0.38f + 0.55f * lit, 0.85f + 0.15f * lit, 0.07f + 0.5f * lit);
                shapes.Line(previous, moved, upp * (1.0f + 0.8f * lit), colour);
            }
            previous = moved;
            previousPull = pull;
        }
    }

    /* Trails and orbits */

    public void DescribeTrails(ShapeList shapes, NBodySystem sim, FrameView frame, float upp, Body? selected)
    {
        var history = sim.History;
        long newest = history.Total - 1;
        long frameOldest = frame.OldestRow(history);
        int most = Math.Clamp(9000 / Math.Max(1, sim.Bodies.Count), 300, 1500);
        float step2 = TrailStepPixels * upp * (TrailStepPixels * upp);

        foreach (var body in sim.Bodies)
        {
            // From where the body is now back through its history, a point wherever it had moved far enough to see
            points.Clear();
            var last = frame.Now.ToView(body.X, body.Y);
            points.Add(last);
            if (history.Of(body) is { } track)
            {
                long oldest = Math.Max(history.OldestOf(track), frameOldest);
                for (long row = newest; row >= oldest && points.Count < most; row--)
                {
                    var (x, y) = History.At(track, row);
                    var p = frame.ViewAt(row, x, y);
                    if (Vector2.DistanceSquared(p, last) < step2) continue;
                    points.Add(p);
                    last = p;
                }
            }

            var c = Vivid(body.Color);
            float count = points.Count;
            for (int i = 1; i < points.Count; i++)
            {
                float fresh = 1.0f - i / count;   // 1 at the body, 0 at the far end
                float fade = fresh * fresh;
                float width = upp * (0.8f + 2.6f * fresh);
                // A wide soft halo under the newest stretch, then the core, white hot where it has only just been
                if (fresh > 0.4f) shapes.Line(points[i - 1], points[i], width * 3.2f, new Vector4(c, (fresh - 0.4f) * 0.22f));
                float hot = fresh * fresh * fresh * 0.75f;
                shapes.Line(points[i - 1], points[i], width, new Vector4(Mix(c.X, 1, hot), Mix(c.Y, 1, hot), Mix(c.Z, 1, hot), 0.05f + fade * 0.9f));
            }
        }

        if (selected != null) DescribeOrbit(shapes, sim, frame, upp, selected);
        if (ShowLagrange && frame.Heavy is { } heavy && frame.Light is { } light) DescribeLagrange(shapes, frame, upp, heavy, light);
    }

    // The ellipse (or the open curve) the body would follow if only what it goes round pulled on it
    private void DescribeOrbit(ShapeList shapes, NBodySystem sim, FrameView frame, float upp, Body body)
    {
        if (Orbits.Centre(sim.Bodies, body) is not { } centre) return;
        var orbit = Orbits.Of(body, centre);
        if (!(orbit.Parameter > 0.0) || !double.IsFinite(orbit.Eccentricity)) return;

        // Round the whole ellipse, or as far out along an open orbit as a hundred times its nearest point
        double reach = Math.PI;
        if (!orbit.Bound || orbit.Eccentricity >= 1.0)
            reach = Math.Acos(Math.Clamp((orbit.Parameter / (100.0 * orbit.Periapsis) - 1.0) / orbit.Eccentricity, -1.0, 1.0));

        const int Segments = 180;
        var colour = new Vector4(Vivid(body.Color), 0.4f);
        Vector2 previous = default;
        for (int i = 0; i <= Segments; i++)
        {
            double nu = -reach + 2.0 * reach * i / Segments;
            double r = orbit.Parameter / (1.0 + orbit.Eccentricity * Math.Cos(nu));
            var p = frame.Now.ToView(centre.X + r * Math.Cos(nu + orbit.Argument), centre.Y + r * Math.Sin(nu + orbit.Argument));
            // Dashed, to tell it from the trail of where the body really went
            if (i > 0 && (i & 1) == 1) shapes.Line(previous, p, upp * 1.2f, colour);
            previous = p;
        }
    }

    private void DescribeLagrange(ShapeList shapes, FrameView frame, float upp, Body heavy, Body light)
    {
        Span<(double X, double Y)> where = stackalloc (double, double)[5];
        Orbits.LagrangePoints(heavy, light, where);
        float pulse = 0.5f + 0.5f * MathF.Sin(time * 2.0f);
        foreach (var (x, y) in where)
        {
            var p = frame.Now.ToView(x, y);
            shapes.Circle(p, upp * (5.0f + 5.0f * pulse), upp, new Vector4(0.5f, 1.0f, 0.8f, 0.55f * (1.0f - pulse)));
            shapes.Box(p, new Vector2(upp * 7.0f), MathF.PI * 0.25f, new Vector4(0.6f, 1.0f, 0.85f, 0.9f));
        }
    }

    /* The bodies */

    public void DescribeBodies(ShapeList shapes, NBodySystem sim, FrameView frame, float upp)
    {
        int index = 0;
        foreach (var body in sim.Bodies)
        {
            var p = frame.Now.ToView(body.X, body.Y);
            float radius = DrawRadius(body, frame.Now.Zoom);
            float phase = index++ * 2.4f;

            if (body.Kind == BodyKind.BlackHole) DrawBlackHole(shapes, p, radius, upp, phase);
            else if (body.Shines || !TryLight(sim, frame, body, out var light, out var tint)) DrawShining(shapes, p, radius, upp, Vivid(body.Color), phase, body.Kind == BodyKind.Star || body.Kind == BodyKind.Body);
            else DrawLit(shapes, p, radius, upp, body.Color, light, tint);

            if (ShowVelocity)
            {
                var v = frame.Now.VelocityToView(body.X, body.Y, body.VX, body.VY) * arrowScale;
                if (v.Length() > upp * 4.0f)
                    shapes.Arrow(p, p + v, upp * 1.5f, new Vector4(Mix(body.Color.X, 1, 0.4f), Mix(body.Color.Y, 1, 0.4f), Mix(body.Color.Z, 1, 0.4f), 0.55f), upp * 8.0f);
            }
        }

        if (ShowCentreOfMass) DrawCentreOfMass(shapes, sim, frame, upp);
    }

    // A ball of light: a wide glow that breathes, rings of corona drifting out of it, the long thin spikes a bright
    // point gets in a telescope, the disc and its white hot middle. The bloom does the rest.
    private void DrawShining(ShapeList shapes, Vector2 p, float radius, float upp, Vector3 c, float phase, bool spikes)
    {
        float breath = 1.0f + 0.06f * MathF.Sin(time * 1.7f + phase);

        const int Layers = 8;
        for (int i = Layers; i >= 1; i--)
        {
            float t = (float)i / Layers;
            shapes.FillCircle(p, radius * (1.0f + 4.2f * t * t) * breath, new Vector4(c, 0.04f + 0.04f * (1.0f - t)));
        }

        // Three rings on their way out, fading as they go
        for (int k = 0; k < 3; k++)
        {
            float s = (time * 0.22f + phase * 0.13f + k / 3.0f) % 1.0f;
            shapes.Circle(p, radius * (1.15f + 3.6f * s), MathF.Max(upp, radius * 0.05f), new Vector4(c, 0.32f * (1.0f - s) * (1.0f - s)));
        }

        if (spikes)
        {
            // Four spikes, each three pieces thinning and fading outward, turning very slowly
            float turn = 0.25f + 0.05f * MathF.Sin(time * 0.3f + phase);
            float length = radius * (7.0f + 1.0f * MathF.Sin(time * 2.3f + phase));
            for (int k = 0; k < 4; k++)
            {
                float a = turn + k * MathF.PI * 0.5f;
                var dir = new Vector2(MathF.Cos(a), MathF.Sin(a));
                shapes.Line(p + dir * radius * 0.9f, p + dir * length * 0.35f, MathF.Max(upp, radius * 0.16f), new Vector4(Mix(c.X, 1, 0.6f), Mix(c.Y, 1, 0.6f), Mix(c.Z, 1, 0.6f), 0.5f));
                shapes.Line(p + dir * length * 0.35f, p + dir * length * 0.65f, MathF.Max(upp * 0.8f, radius * 0.09f), new Vector4(c, 0.3f));
                shapes.Line(p + dir * length * 0.65f, p + dir * length, MathF.Max(upp * 0.6f, radius * 0.05f), new Vector4(c, 0.13f));
            }
        }

        shapes.FillCircle(p, radius * 1.08f, new Vector4(c, 1.0f));
        shapes.FillCircle(p, radius * 0.8f, new Vector4(Mix(c.X, 1, 0.6f), Mix(c.Y, 1, 0.6f), Mix(c.Z, 1, 0.6f), 1.0f));
        shapes.FillCircle(p, radius * 0.5f, new Vector4(1.0f, 1.0f, 1.0f, 1.0f));
    }

    // A ball lit from one side: dark all over, then brighter and brighter discs that lean toward the light and stay
    // inside its edge, under a thin skin of air that catches the light
    private static void DrawLit(ShapeList shapes, Vector2 p, float radius, float upp, Vector4 c, Vector2 light, Vector3 tint)
    {
        shapes.FillCircle(p, radius * 1.9f, new Vector4(c.X, c.Y, c.Z, 0.07f));
        shapes.FillCircle(p, radius * 1.35f, new Vector4(c.X, c.Y, c.Z, 0.10f));
        shapes.FillCircle(p, radius, new Vector4(c.X * 0.07f, c.Y * 0.07f, c.Z * 0.10f, 1.0f));

        const int Steps = 7;
        for (int i = 1; i <= Steps; i++)
        {
            float t = (float)i / Steps;
            float lean = 0.08f + 0.56f * t;
            float lit = 0.2f + 0.8f * t * t;
            shapes.FillCircle(p + light * (radius * lean), radius * (1.0f - lean),
                new Vector4(MathF.Min(1, c.X * tint.X * lit * 1.2f), MathF.Min(1, c.Y * tint.Y * lit * 1.2f), MathF.Min(1, c.Z * tint.Z * lit * 1.2f), 0.5f));
        }
        // The glint of the star on it
        shapes.FillCircle(p + light * (radius * 0.62f), radius * 0.16f, new Vector4(1.0f, 1.0f, 1.0f, 0.55f));
        shapes.Circle(p, radius * 1.04f, MathF.Max(upp * 0.8f, radius * 0.05f), new Vector4(Mix(c.X, 1, 0.5f), Mix(c.Y, 1, 0.5f), Mix(c.Z, 1, 0.5f), 0.45f));
    }

    // Nothing, with light bent round it: rings of gas from white hot at the inner edge to dull red, knots of it going
    // round faster the nearer in they are, the black disc, and the thin bright ring of light that grazed it
    private void DrawBlackHole(ShapeList shapes, Vector2 p, float radius, float upp, float phase)
    {
        const int Glow = 6;
        for (int i = Glow; i >= 1; i--)
        {
            float t = (float)i / Glow;
            shapes.FillCircle(p, radius * (2.0f + 7.0f * t * t), new Vector4(1.0f, 0.45f + 0.2f * (1 - t), 0.12f, 0.03f + 0.03f * (1.0f - t)));
        }

        const int Rings = 12;
        for (int k = 0; k < Rings; k++)
        {
            float t = (float)k / (Rings - 1);
            float r = radius * (1.9f + 3.6f * t);
            var colour = new Vector3(1.0f, Mix(0.92f, 0.22f, t), Mix(0.7f, 0.05f, MathF.Sqrt(t)));
            float shimmer = 0.75f + 0.25f * MathF.Sin(time * (3.0f - 2.0f * t) + k * 1.3f + phase);
            shapes.Circle(p, r, radius * 0.26f, new Vector4(colour, (0.5f - 0.38f * t) * shimmer));
        }

        // Knots in the gas, each on its own circle, the inner ones lapping the outer
        for (int k = 0; k < 14; k++)
        {
            float t = (k * 0.618f) % 1.0f;
            float r = radius * (1.9f + 3.4f * t);
            float a = phase + k * 2.1f + time * 2.4f / MathF.Pow(1.0f + 2.0f * t, 1.5f);
            var at = p + new Vector2(MathF.Cos(a), MathF.Sin(a)) * r;
            shapes.FillCircle(at, radius * 0.28f, new Vector4(1.0f, Mix(1.0f, 0.5f, t), Mix(0.85f, 0.2f, t), 0.6f));
        }

        shapes.FillCircle(p, radius * 1.5f, new Vector4(0.0f, 0.0f, 0.0f, 1.0f));
        shapes.Circle(p, radius * 1.56f, MathF.Max(upp * 1.4f, radius * 0.1f), new Vector4(1.0f, 0.95f, 0.85f, 1.0f));
    }

    // Which way the light falls on a body and what colour it is: every star by how bright it is there
    private static bool TryLight(NBodySystem sim, FrameView frame, Body body, out Vector2 direction, out Vector3 tint)
    {
        double lx = 0, ly = 0, total = 0;
        var colour = Vector3.Zero;
        foreach (var star in sim.Bodies)
        {
            if (star.Luminosity <= 0.0 || ReferenceEquals(star, body)) continue;
            double dx = star.X - body.X, dy = star.Y - body.Y;
            double d2 = dx * dx + dy * dy;
            if (!(d2 > 0.0)) continue;
            double flux = star.Luminosity / d2, d = Math.Sqrt(d2);
            lx += flux * dx / d; ly += flux * dy / d;
            total += flux;
            colour += new Vector3(star.Color.X, star.Color.Y, star.Color.Z) * (float)flux;
        }

        direction = default;
        tint = Vector3.One;
        if (!(total > 0.0)) return false;

        var turned = frame.Now.Turn(lx / total, ly / total);
        direction = turned.LengthSquared() > 1e-12f ? Vector2.Normalize(turned) * MathF.Min(1.0f, turned.Length() * 1.5f) : Vector2.Zero;
        // Starlight is nearly white, most of what is seen is the body's own colour
        tint = Vector3.Lerp(Vector3.One, colour / (float)total, 0.5f) * 1.25f;
        return true;
    }

    private static void DrawCentreOfMass(ShapeList shapes, NBodySystem sim, FrameView frame, float upp)
    {
        double m = 0, x = 0, y = 0;
        foreach (var b in sim.Bodies) { m += b.Mass; x += b.Mass * b.X; y += b.Mass * b.Y; }
        if (m <= 0) return;

        var p = frame.Now.ToView(x / m, y / m);
        var col = new Vector4(1.0f, 1.0f, 1.0f, 0.4f);
        float arm = upp * 7.0f;
        shapes.Circle(p, arm * 0.6f, upp * 1.2f, col);
        shapes.Line(p - new Vector2(arm, 0), p + new Vector2(arm, 0), upp * 1.2f, col);
        shapes.Line(p - new Vector2(0, arm), p + new Vector2(0, arm), upp * 1.2f, col);
    }

    // A star's true colour is close to white whatever its temperature. Pushed away from grey so an orange dwarf reads as orange.
    private static Vector3 Vivid(Vector4 c)
    {
        float grey = (c.X + c.Y + c.Z) / 3.0f;
        var v = new Vector3(grey + (c.X - grey) * 1.7f, grey + (c.Y - grey) * 1.7f, grey + (c.Z - grey) * 1.7f);
        return Vector3.Clamp(v, Vector3.Zero, Vector3.One);
    }

    private static float Mix(float a, float b, float t) => a + (b - a) * t;
}
