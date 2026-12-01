namespace ThreeBody.Simulation;

/// <summary>
/// The orbit one body is on about another right now, as if the two were alone (its osculating orbit). Lengths and
/// times in the units of the simulation, angles in radians.
/// </summary>
/// <param name="Mu">The two masses together, G = 1.</param>
/// <param name="SemiMajor">Half the long axis of the ellipse, negative for an orbit that isn't bound.</param>
/// <param name="Periapsis">The nearest the two come.</param>
/// <param name="Apoapsis">The furthest they get, infinite when not bound.</param>
/// <param name="Period">The time once round, infinite when not bound.</param>
/// <param name="Argument">The direction from the parent to the periapsis.</param>
/// <param name="Parameter">The semi-latus rectum, the distance at a right angle to the periapsis.</param>
/// <param name="SpeedAtInfinity">The speed left over far away, for an orbit that isn't bound.</param>
public readonly record struct Elements(
    double Mu, double SemiMajor, double Eccentricity, double Periapsis, double Apoapsis, double Period,
    double Argument, double Parameter, bool Bound, double SpeedAtInfinity);

/// <summary>Two body orbits: reading one off two bodies, and putting bodies on one.</summary>
public static class Orbits
{
    /// <summary>
    /// The body another one is going round: of those at least as heavy, the one that turns it fastest (the largest
    /// mass over distance cubed, which is what makes the Earth and not the Sun the parent of the Moon). Null for the
    /// heaviest body, which goes round nobody.
    /// </summary>
    public static Body? Parent(IReadOnlyList<Body> bodies, Body body)
    {
        Body? best = null;
        double bestPull = 0.0;
        for (int i = 0; i < bodies.Count; i++)
        {
            var other = bodies[i];
            if (ReferenceEquals(other, body) || other.Mass < body.Mass) continue;
            // Of two equal bodies each is the other's, of more it is whoever is nearest
            double dx = other.X - body.X, dy = other.Y - body.Y;
            double d2 = dx * dx + dy * dy;
            if (d2 <= 0.0) continue;
            double pull = other.Mass / (d2 * Math.Sqrt(d2));
            if (pull > bestPull) { bestPull = pull; best = other; }
        }
        return best;
    }

    /// <summary>
    /// What a body goes round, as one body to read its orbit against: its <see cref="Parent"/>, or that together
    /// with whatever heavier bodies sit close beside it, at their centre of mass, which is what a planet of a close
    /// pair of stars goes round. Null for the heaviest body.
    /// </summary>
    public static Body? Centre(IReadOnlyList<Body> bodies, Body body)
    {
        var parent = Parent(bodies, body);
        if (parent == null) return null;

        double px = parent.X - body.X, py = parent.Y - body.Y;
        double reach = 0.5 * Math.Sqrt(px * px + py * py);
        double m = parent.Mass, x = parent.X * m, y = parent.Y * m, vx = parent.VX * m, vy = parent.VY * m;
        string name = parent.Name;
        for (int i = 0; i < bodies.Count; i++)
        {
            var other = bodies[i];
            if (ReferenceEquals(other, body) || ReferenceEquals(other, parent) || other.Mass < body.Mass) continue;
            double dx = other.X - parent.X, dy = other.Y - parent.Y;
            if (dx * dx + dy * dy > reach * reach) continue;
            m += other.Mass; x += other.X * other.Mass; y += other.Y * other.Mass; vx += other.VX * other.Mass; vy += other.VY * other.Mass;
            name += " + " + other.Name;
        }
        return ReferenceEquals(name, parent.Name) ? parent : new Body { Name = name, Mass = m, X = x / m, Y = y / m, VX = vx / m, VY = vy / m, Radius = 0.0 };
    }

    /// <summary>The orbit of a body about another.</summary>
    public static Elements Of(Body body, Body parent)
    {
        double mu = body.Mass + parent.Mass;
        double x = body.X - parent.X, y = body.Y - parent.Y;
        double vx = body.VX - parent.VX, vy = body.VY - parent.VY;
        double r = Math.Sqrt(x * x + y * y), v2 = vx * vx + vy * vy;
        if (r <= 0.0 || mu <= 0.0) return default;

        double energy = 0.5 * v2 - mu / r;
        double h = x * vy - y * vx;
        double p = h * h / mu;

        // The eccentricity vector points from the parent at the periapsis
        double rv = x * vx + y * vy;
        double ex = ((v2 - mu / r) * x - rv * vx) / mu, ey = ((v2 - mu / r) * y - rv * vy) / mu;
        double e = Math.Sqrt(ex * ex + ey * ey);
        double argument = e > 1e-12 ? Math.Atan2(ey, ex) : Math.Atan2(y, x);

        bool bound = energy < 0.0;
        double a = energy != 0.0 ? -mu / (2.0 * energy) : double.PositiveInfinity;
        double periapsis = p / (1.0 + e);
        return new Elements(
            mu, a, e, periapsis,
            bound ? a * (1.0 + e) : double.PositiveInfinity,
            bound ? 2.0 * Math.PI * Math.Sqrt(a * a * a / mu) : double.PositiveInfinity,
            argument, p, bound, bound ? 0.0 : Math.Sqrt(2.0 * energy));
    }

    /// <summary>
    /// Puts two groups of bodies on an orbit about each other. Each group has to be about its own centre of mass
    /// already (a single body at rest at the origin is), and they end up about the common one, so groups can be
    /// built up from the inside out: the Moon bound to the Earth, then the pair of them to the Sun.
    /// </summary>
    /// <param name="periapsis">The nearest the two centres of mass come.</param>
    /// <param name="e">0 for a circle, under 1 for an ellipse, 1 for a parabola, more for a flyby.</param>
    /// <param name="anomaly">Where on the orbit they start, the angle from the periapsis. Negative is on the way in.</param>
    /// <param name="argument">The direction of the periapsis, as seen from the inner group.</param>
    public static void Bind(IReadOnlyList<Body> inner, IReadOnlyList<Body> outer, double periapsis, double e, double anomaly = 0.0, double argument = 0.0)
    {
        double m1 = 0.0, m2 = 0.0;
        foreach (var b in inner) m1 += b.Mass;
        foreach (var b in outer) m2 += b.Mass;
        double mu = m1 + m2;

        double p = periapsis * (1.0 + e);
        double r = p / (1.0 + e * Math.Cos(anomaly));
        double speed = Math.Sqrt(mu / p);

        // Along the orbit's own axes, then turned to where its periapsis points
        double x = r * Math.Cos(anomaly), y = r * Math.Sin(anomaly);
        double vx = -speed * Math.Sin(anomaly), vy = speed * (e + Math.Cos(anomaly));
        double c = Math.Cos(argument), s = Math.Sin(argument);
        (x, y) = (c * x - s * y, s * x + c * y);
        (vx, vy) = (c * vx - s * vy, s * vx + c * vy);

        double f1 = -m2 / mu, f2 = m1 / mu;
        foreach (var b in inner) { b.X += f1 * x; b.Y += f1 * y; b.VX += f1 * vx; b.VY += f1 * vy; }
        foreach (var b in outer) { b.X += f2 * x; b.Y += f2 * y; b.VX += f2 * vx; b.VY += f2 * vy; }
    }

    /// <summary>The same for an ellipse given by its half axis rather than its nearest point.</summary>
    public static void BindEllipse(IReadOnlyList<Body> inner, IReadOnlyList<Body> outer, double semiMajor, double e, double anomaly = 0.0, double argument = 0.0) =>
        Bind(inner, outer, semiMajor * (1.0 - e), e, anomaly, argument);

    /// <summary>
    /// The five points where a small third body keeps its place beside two that circle each other, L1 to L5, as
    /// places in the world. L1 is between the two, L2 beyond the lighter, L3 beyond the heavier, L4 and L5 make
    /// equal triangles with them, L4 ahead of the lighter on its way round. They are exact for a circular orbit and
    /// a guide for any other.
    /// </summary>
    public static void LagrangePoints(Body heavy, Body light, Span<(double X, double Y)> points)
    {
        double total = heavy.Mass + light.Mass;
        double dx = light.X - heavy.X, dy = light.Y - heavy.Y;
        double d = Math.Sqrt(dx * dx + dy * dy);
        if (points.Length < 5 || d <= 0.0 || total <= 0.0) return;

        double mu = light.Mass / total;
        double x1 = -mu, x2 = 1.0 - mu;   // the two bodies along the line through them, from their centre of mass, in separations

        double Balance(double x)
        {
            double a = x - x1, b = x - x2;
            return x - (1.0 - mu) * a / Math.Abs(a * a * a) - mu * b / Math.Abs(b * b * b);
        }

        double Root(double low, double high)
        {
            for (int i = 0; i < 80; i++)
            {
                double mid = 0.5 * (low + high);
                if (Balance(mid) < 0.0) low = mid; else high = mid;
            }
            return 0.5 * (low + high);
        }

        const double Edge = 1e-9;
        double l1 = Root(x1 + Edge, x2 - Edge), l2 = Root(x2 + Edge, x2 + 2.0), l3 = Root(x1 - 2.0, x1 - Edge);

        // Which way round they go decides which of the triangle points is ahead
        double turn = dx * (light.VY - heavy.VY) - dy * (light.VX - heavy.VX);
        double side = turn >= 0.0 ? 1.0 : -1.0;

        double ux = dx / d, uy = dy / d, nx = -uy * side, ny = ux * side;
        double bx = (heavy.Mass * heavy.X + light.Mass * light.X) / total, by = (heavy.Mass * heavy.Y + light.Mass * light.Y) / total;
        (double X, double Y) At(double along, double across) => (bx + d * (along * ux + across * nx), by + d * (along * uy + across * ny));

        double height = Math.Sqrt(3.0) / 2.0;
        points[0] = At(l1, 0.0);
        points[1] = At(l2, 0.0);
        points[2] = At(l3, 0.0);
        points[3] = At(0.5 - mu, height);
        points[4] = At(0.5 - mu, -height);
    }
}
