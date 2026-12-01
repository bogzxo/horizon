using System.Numerics;

namespace ThreeBody.Simulation;

public enum Preset
{
    FigureEight, Lagrange, Chaotic, Pythagorean, Butterfly,
    SunEarthMoon, Trojans, AlphaCentauri, Kepler16, HillsEjection
}

/// <summary>What a preset is called, what it shows, the units its numbers are in and the speed it runs at to begin with.</summary>
public sealed record PresetInfo(Preset Preset, string Key, string Label, string Title, string Description, UnitSystem? Units, double TimeScale);

/// <summary>
/// Initial conditions for each preset, G = 1. The first five are the classic problems in bare numbers, the rest are
/// real systems with the published masses, sizes and orbits, in units where G = 1 still holds.
/// </summary>
public static class Presets
{
    // Colours that stay apart for every kind of colour vision (after Okabe and Ito), and differ in brightness too
    private static readonly Vector4 Red = new(1.0f, 0.42f, 0.12f, 1f);
    private static readonly Vector4 Green = new(0.95f, 0.9f, 0.25f, 1f);
    private static readonly Vector4 Blue = new(0.3f, 0.7f, 1.0f, 1f);
    private static readonly Vector4 Yellow = new(1.0f, 0.9f, 0.4f, 1f);

    private const double Msun = UnitSystem.SolarMass, Mjup = UnitSystem.JupiterMass, Mearth = UnitSystem.EarthMass;
    private const double Rsun = UnitSystem.SolarRadius, Rearth = UnitSystem.EarthRadius, Au = UnitSystem.AU;

    public static readonly IReadOnlyList<PresetInfo> All =
    [
        new(Preset.FigureEight, "1", "Eight", "Figure-eight",
            "Three equal masses chasing each other round one figure eight (Chenciner and Montgomery 2000). Stable, and found in a computer first.", null, 1),
        new(Preset.Lagrange, "2", "Lagrange", "Lagrange's triangle",
            "An equilateral triangle turning rigidly (1772). Exact, but unstable for equal masses: the rounding of the numbers grows until it breaks up.", null, 1),
        new(Preset.Chaotic, "3", "Chaos", "Random start",
            "Three bodies thrown together at random. Almost every three body system ends like this: a close binary and one body flung away.", null, 1),
        new(Preset.Pythagorean, "4", "Pythag", "Burrau's problem",
            "Masses 3, 4 and 5 at rest on a 3-4-5 triangle (1913). Decades of close passes later, 4 and 5 leave as a binary and 3 is thrown out the other way.", null, 2),
        new(Preset.Butterfly, "5", "Flutter", "Butterfly I",
            "A periodic orbit of equal masses found by Suvakov and Dmitrasinovic (2013), period 6.24.", null, 1),
        new(Preset.SunEarthMoon, "6", "Moon", "Sun, Earth and Moon",
            "The real masses and orbits. A year is 6.3 time units. Follow the Earth (click it, then H) to see the Moon go round it, and how its path round the Sun never loops.", UnitSystem.Solar, 1),
        new(Preset.Trojans, "7", "Trojans", "Jupiter's Trojans",
            "The Sun, Jupiter and asteroids led and trailed by it 60 degrees round its orbit, at L4 and L5. Press O for the frame turning with Jupiter: they wander on tadpoles about the points.", UnitSystem.Solar, 8),
        new(Preset.AlphaCentauri, "8", "A Cen", "Alpha Centauri A and B",
            "The nearest stars, 1.08 and 0.91 Suns, on an 80 year ellipse 11 to 36 AU apart, with an Earth-like planet in A's habitable zone. B pulls at it every pass.", UnitSystem.Solar, 16),
        new(Preset.Kepler16, "9", "Kepler", "Kepler-16, a real Tatooine",
            "An orange and a red dwarf 0.22 AU apart, and a Saturn-sized planet going round both every 229 days (Doyle et al. 2011).", UnitSystem.Solar, 1),
        new(Preset.HillsEjection, "0", "Hole", "Sagittarius A* splits a binary",
            "Two 3 Sun stars bound together fall at the 4.3 million Sun black hole in the centre of the Galaxy. Tides pull them apart: one is caught on a tight orbit, the other leaves at thousands of km/s (Hills 1988).", UnitSystem.GalacticCentre, 4),
    ];

    public static PresetInfo Info(Preset preset)
    {
        foreach (var info in All) if (info.Preset == preset) return info;
        return All[0];
    }

    public static Body[] Create(Preset preset, Random rng) => preset switch
    {
        Preset.FigureEight => FigureEight(),
        Preset.Lagrange => Lagrange(),
        Preset.Chaotic => Chaotic(rng),
        Preset.Pythagorean => Pythagorean(),
        Preset.Butterfly => Butterfly(),
        Preset.SunEarthMoon => SunEarthMoon(),
        Preset.Trojans => Trojans(rng),
        Preset.AlphaCentauri => AlphaCentauri(),
        Preset.Kepler16 => Kepler16(),
        Preset.HillsEjection => HillsEjection(),
        _ => FigureEight(),
    };

    /* The classics */

    private static Body Classic(string name, double mass, Vector4 color) =>
        new() { Name = name, Mass = mass, Color = color, Radius = Body.DefaultRadius(mass) };

    // Chenciner-Montgomery, Moore's initial conditions, period about 6.3259
    private static Body[] FigureEight()
    {
        const double x = 0.97000436, y = -0.24308753, vx = 0.4662036850, vy = 0.4323657300;
        var a = Classic("A", 1, Red); a.X = x; a.Y = y; a.VX = vx; a.VY = vy;
        var b = Classic("B", 1, Green); b.X = -x; b.Y = -y; b.VX = vx; b.VY = vy;
        var c = Classic("C", 1, Blue); c.VX = -2 * vx; c.VY = -2 * vy;
        return [a, b, c];
    }

    // Equilateral triangle rotating rigidly about the centre of mass
    private static Body[] Lagrange()
    {
        const double side = 2.0, m = 1.0;
        double r = side / Math.Sqrt(3.0);
        double omega = Math.Sqrt(3.0 * m / (side * side * side));
        Vector4[] cols = [Red, Green, Blue];
        var bodies = new Body[3];
        for (int i = 0; i < 3; i++)
        {
            double a = i * 2.0 * Math.PI / 3.0 + Math.PI / 2;
            bodies[i] = Classic(((char)('A' + i)).ToString(), m, cols[i]);
            bodies[i].X = r * Math.Cos(a); bodies[i].Y = r * Math.Sin(a);
            bodies[i].VX = -omega * r * Math.Sin(a); bodies[i].VY = omega * r * Math.Cos(a);
        }
        return bodies;
    }

    private static Body[] Chaotic(Random rng)
    {
        Vector4[] cols = [Red, Green, Blue];
        var bodies = new Body[3];
        for (int i = 0; i < 3; i++)
        {
            double m = 0.8 + rng.NextDouble() * 0.8;
            double a = rng.NextDouble() * Math.PI * 2, d = 0.6 + rng.NextDouble() * 1.2;
            double va = rng.NextDouble() * Math.PI * 2, sp = 0.2 + rng.NextDouble() * 0.5;
            bodies[i] = Classic(((char)('A' + i)).ToString(), m, cols[i]);
            bodies[i].X = d * Math.Cos(a); bodies[i].Y = d * Math.Sin(a);
            bodies[i].VX = sp * Math.Cos(va); bodies[i].VY = sp * Math.Sin(va);
        }
        return bodies;
    }

    // Burrau's problem: masses 3, 4, 5 at rest on the corners of a 3-4-5 right triangle, opposite their sides
    private static Body[] Pythagorean()
    {
        var a = Classic("3", 3, Red); a.X = 1; a.Y = 3;
        var b = Classic("4", 4, Green); b.X = -2; b.Y = -1;
        var c = Classic("5", 5, Blue); c.X = 1; c.Y = -1;
        return [a, b, c];
    }

    // Suvakov-Dmitrasinovic "butterfly I" periodic orbit, period about 6.2356
    private static Body[] Butterfly()
    {
        const double vx = 0.30689, vy = 0.12551;
        var a = Classic("A", 1, Red); a.X = -1; a.VX = vx; a.VY = vy;
        var b = Classic("B", 1, Green); b.X = 1; b.VX = vx; b.VY = vy;
        var c = Classic("C", 1, Blue); c.VX = -2 * vx; c.VY = -2 * vy;
        return [a, b, c];
    }

    /* Real systems, solar units unless said: lengths in AU, masses in Suns */

    private static Body Star(string name, double suns, double radiusSuns, double kelvin, double luminosity) => new()
    {
        Name = name, Kind = BodyKind.Star, Mass = suns, Radius = radiusSuns * Rsun / Au,
        Luminosity = luminosity, Color = StarColor.FromTemperature(kelvin),
    };

    private static Body Rock(string name, BodyKind kind, double kg, double metres, Vector4 color) => new()
    {
        Name = name, Kind = kind, Mass = kg / Msun, Radius = metres / Au, Color = color,
    };

    private static Body[] SunEarthMoon()
    {
        var sun = Star("Sun", 1.0, 1.0, 5772, 1.0);
        var earth = Rock("Earth", BodyKind.Planet, Mearth, Rearth, new Vector4(0.35f, 0.6f, 1.0f, 1f));
        var moon = Rock("Moon", BodyKind.Moon, 7.342e22, 1.7374e6, new Vector4(0.78f, 0.77f, 0.75f, 1f));
        // The Moon about the Earth (384,400 km, e = 0.0549), then the pair about the Sun (1 AU, e = 0.0167)
        Orbits.BindEllipse([earth], [moon], 3.844e8 / Au, 0.0549, 0.0, 0.3);
        Orbits.BindEllipse([sun], [earth, moon], 1.0, 0.0167, 0.0, 1.8);
        return [sun, earth, moon];
    }

    private static Body[] Trojans(Random rng)
    {
        var sun = Star("Sun", 1.0, 1.0, 5772, 1.0);
        var jupiter = Rock("Jupiter", BodyKind.Planet, Mjup, 6.9911e7, new Vector4(0.92f, 0.78f, 0.6f, 1f));
        Orbits.BindEllipse([sun], [jupiter], 5.2038, 0.0489);

        // Asteroids near L4 and L5, each nudged off the point a little so it librates round it. Rough sizes of the
        // real ones (Hektor is 225 km across), masses at 1.5 tonnes a cubic metre, too light to pull on anything.
        var bodies = new List<Body> { sun, jupiter };
        Span<(double X, double Y)> points = stackalloc (double, double)[5];
        Orbits.LagrangePoints(sun, jupiter, points);
        string[] names = ["Hektor", "Achilles", "Agamemnon", "Patroclus", "Aeneas", "Anchises", "Priamus", "Troilus"];
        double jx = jupiter.X - sun.X, jy = jupiter.Y - sun.Y;
        double omega = (jx * (jupiter.VY - sun.VY) - jy * (jupiter.VX - sun.VX)) / (jx * jx + jy * jy);   // how fast the line from the Sun to Jupiter turns
        for (int i = 0; i < names.Length; i++)
        {
            var (px, py) = points[i < 4 ? 3 : 4];
            double radius = (60 + 80 * rng.NextDouble()) * 1000.0;
            double mass = 1500.0 * 4.0 / 3.0 * Math.PI * radius * radius * radius;
            var a = Rock(names[i], BodyKind.Asteroid, mass, radius, new Vector4(0.72f, 0.66f, 0.6f, 1f));
            // Off the point by up to 0.35 AU along the orbit and 0.03 AU across it
            double d = Math.Sqrt(px * px + py * py), ux = px / d, uy = py / d;
            double along = (rng.NextDouble() - 0.5) * 0.7, across = (rng.NextDouble() - 0.5) * 0.06;
            a.X = px + ux * across - uy * along;
            a.Y = py + uy * across + ux * along;
            // Turning with Jupiter, round the centre of mass
            double cx = sun.X * sun.Mass / (sun.Mass + jupiter.Mass) + jupiter.X * jupiter.Mass / (sun.Mass + jupiter.Mass);
            double cy = sun.Y * sun.Mass / (sun.Mass + jupiter.Mass) + jupiter.Y * jupiter.Mass / (sun.Mass + jupiter.Mass);
            double cvx = (sun.VX * sun.Mass + jupiter.VX * jupiter.Mass) / (sun.Mass + jupiter.Mass);
            double cvy = (sun.VY * sun.Mass + jupiter.VY * jupiter.Mass) / (sun.Mass + jupiter.Mass);
            a.VX = cvx - omega * (a.Y - cy);
            a.VY = cvy + omega * (a.X - cx);
            bodies.Add(a);
        }
        return bodies.ToArray();
    }

    private static Body[] AlphaCentauri()
    {
        var a = Star("Alpha Cen A", 1.0788, 1.2175, 5801, 1.5059);
        var b = Star("Alpha Cen B", 0.9092, 0.8591, 5178, 0.4981);
        // A planet where A's light is the Earth's, 1.23 AU out, a hypothetical one (none has been confirmed)
        var planet = Rock("Planet", BodyKind.Planet, Mearth, Rearth, new Vector4(0.35f, 0.65f, 1.0f, 1f));
        Orbits.BindEllipse([a], [planet], 1.23, 0.0);
        // The pair: a = 23.3 AU, e = 0.524, period 79.9 years, started near apastron
        Orbits.BindEllipse([a, planet], [b], 23.3, 0.524, 2.6, 0.4);
        return [a, b, planet];
    }

    private static Body[] Kepler16()
    {
        var a = Star("Kepler-16 A", 0.6897, 0.6489, 4450, 0.148);
        var b = Star("Kepler-16 B", 0.20255, 0.22623, 3311, 0.0054);
        var planet = Rock("Kepler-16b", BodyKind.Planet, 0.333 * Mjup, 0.7538 * 6.9911e7, new Vector4(0.85f, 0.75f, 0.6f, 1f));
        Orbits.BindEllipse([a], [b], 0.22431, 0.15944, 0.0, 4.6);
        Orbits.BindEllipse([a, b], [planet], 0.7048, 0.0069, 0.0, 5.4);
        return [a, b, planet];
    }

    // Galactic centre units: lengths of 10 AU, masses of a million Suns
    private static Body[] HillsEjection()
    {
        const double L = 10.0 * Au, M = 1.0e6 * Msun;
        double schwarzschild = 2.0 * UnitSystem.G * 4.297e6 * Msun / (UnitSystem.LightSpeed * UnitSystem.LightSpeed);
        var hole = new Body
        {
            Name = "Sgr A*", Kind = BodyKind.BlackHole, Mass = 4.297, Radius = schwarzschild / L,
            Color = new Vector4(1.0f, 0.6f, 0.25f, 1f),
        };
        Body BStar(string name) => new()
        {
            Name = name, Kind = BodyKind.Star, Mass = 3.0 * Msun / M, Radius = 2.5 * Rsun / L,
            Luminosity = 80.0, Color = StarColor.FromTemperature(12500),
        };
        var s1 = BStar("Star 1");
        var s2 = BStar("Star 2");
        // The binary 0.5 AU wide, falling on a parabola that comes within 12 AU of the hole, well inside the
        // distance its tides tear a pair that wide apart (about 45 AU)
        Orbits.Bind([s1], [s2], 0.05, 0.0, 0.0, 1.5);
        Orbits.Bind([hole], [s1, s2], 1.2, 1.0, -2.25, 0.0);
        return [hole, s1, s2];
    }
}
