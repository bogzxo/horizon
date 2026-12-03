using System.Globalization;
using System.Numerics;

namespace ThreeBody.Simulation;

/// <summary>
/// What the numbers of a simulation stand for. The physics runs with G = 1, so choosing what one unit of length and
/// one unit of mass are fixes the unit of time (and of speed) too: with astronomical units and solar masses a year
/// is 2 pi units of time. A preset with real bodies in it carries one of these, the classic ones carry none and
/// show their bare numbers.
/// </summary>
public sealed class UnitSystem
{
    public const double G = 6.67430e-11;                 // m^3 kg^-1 s^-2
    public const double LightSpeed = 2.99792458e8;       // m/s
    public const double AU = 1.495978707e11;             // m
    public const double SolarMass = 1.98847e30;          // kg
    public const double SolarRadius = 6.957e8;           // m
    public const double JupiterMass = 1.89813e27;
    public const double EarthMass = 5.9722e24;
    public const double EarthRadius = 6.371e6;
    public const double Day = 86400.0, Year = 365.25 * Day;

    /// <summary>Astronomical units and solar masses, a unit of time is 58.1 days and a unit of speed 29.8 km/s.</summary>
    public static readonly UnitSystem Solar = new("AU and solar masses", AU, SolarMass);

    /// <summary>Earth radii and Earth masses, a unit of time is 13.4 minutes and a unit of speed 7.9 km/s.</summary>
    public static readonly UnitSystem Earth = new("Earth radii and Earth masses", EarthRadius, EarthMass);

    /// <summary>Tens of AU and millions of solar masses, for the black hole at the centre of the Galaxy. A unit of time is 1.8 days.</summary>
    public static readonly UnitSystem GalacticCentre = new("10 AU and million solar masses", 10.0 * AU, 1.0e6 * SolarMass);

    public string Name { get; }

    /// <summary>Metres in one unit of length.</summary>
    public double Metres { get; }

    /// <summary>Kilograms in one unit of mass.</summary>
    public double Kilograms { get; }

    /// <summary>Seconds in one unit of time, which is what G = 1 makes of the other two.</summary>
    public double Seconds { get; }

    /// <summary>Metres a second in one unit of speed.</summary>
    public double MetresPerSecond => Metres / Seconds;

    public UnitSystem(string name, double metres, double kilograms)
    {
        Name = name;
        Metres = metres;
        Kilograms = kilograms;
        Seconds = Math.Sqrt(metres * metres * metres / (G * kilograms));
    }

    /// <summary>The first unit system of that name, for scenario files. Null for none or an unknown one.</summary>
    public static UnitSystem? Named(string? name)
    {
        foreach (var units in new[] { Solar, Earth, GalacticCentre })
            if (string.Equals(units.Name, name, StringComparison.OrdinalIgnoreCase)) return units;
        return null;
    }

    private static string F(FormattableString text) => text.ToString(CultureInfo.InvariantCulture);

    /* Readouts. Each takes the units or null, and with null says the bare number */

    public static string Time(UnitSystem? units, double time)
    {
        if (units == null) return Math.Abs(time) < 0.1 ? F($"{time:0.0000}") : F($"{time:0.00}");
        double seconds = time * units.Seconds;
        double days = seconds / Day;
        if (Math.Abs(days) < 1.0) return F($"{seconds / 3600.0:0.0} h");
        if (Math.Abs(days) < 730.0) return F($"{days:0.0} d");
        double years = seconds / Year;
        return Math.Abs(years) < 1000.0 ? F($"{years:0.00} yr") : F($"{years:#,0} yr");
    }

    public static string Length(UnitSystem? units, double length)
    {
        if (units == null) return F($"{length:0.000}");
        double metres = length * units.Metres;
        double au = metres / AU;
        if (Math.Abs(au) >= 1000.0) return F($"{au:#,0} AU");
        if (Math.Abs(au) >= 0.01) return F($"{au:0.000} AU");
        double km = metres / 1000.0;
        return Math.Abs(km) >= 100.0 ? F($"{km:#,0} km") : F($"{km:0.0} km");
    }

    public static string Speed(UnitSystem? units, double speed)
    {
        if (units == null) return F($"{speed:0.000}");
        double ms = speed * units.MetresPerSecond;
        double kms = ms / 1000.0;
        if (Math.Abs(kms) < 1.0) return F($"{ms:0} m/s");
        string light = Math.Abs(ms) >= 0.01 * LightSpeed ? F($" ({ms / LightSpeed * 100.0:0.0}% of light)") : "";
        return (Math.Abs(kms) >= 1000.0 ? F($"{kms:#,0} km/s") : F($"{kms:0.00} km/s")) + light;
    }

    public static string Mass(UnitSystem? units, double mass)
    {
        if (units == null) return F($"{mass:0.000}");
        double kg = mass * units.Kilograms;
        double suns = kg / SolarMass;
        if (suns >= 1.0e5) return F($"{suns / 1.0e6:0.00} million Suns");
        if (suns >= 0.01) return F($"{suns:0.000} Suns");
        double jupiters = kg / JupiterMass;
        if (jupiters >= 0.05) return F($"{jupiters:0.00} Jupiters");
        double earths = kg / EarthMass;
        if (earths >= 0.001) return F($"{earths:0.000} Earths");
        if (kg >= 1.0e7) return F($"{kg:0.0e0} kg");
        return F($"{kg / 1000.0:0.#} t");
    }

    /// <summary>
    /// What a body of a mass is taken to be when nothing else is known of it (one thrown in by hand): a star down to
    /// 0.08 Suns, a planet down to a few hundredths of the Moon, an asteroid under that. With the radius such a body
    /// has, how brightly it shines and its colour.
    /// </summary>
    public (BodyKind Kind, double Radius, double Luminosity, Vector4 Color) Classify(double mass)
    {
        double kg = mass * Kilograms;
        double suns = kg / SolarMass, earths = kg / EarthMass;

        if (suns >= 0.08)
        {
            // Main sequence, roughly: R ~ M^0.8, L ~ M^3.5, T ~ M^0.5
            double radius = SolarRadius * Math.Pow(suns, 0.8);
            double temperature = Math.Clamp(5772.0 * Math.Pow(suns, 0.5), 2600.0, 30000.0);
            return (BodyKind.Star, radius / Metres, Math.Pow(suns, 3.5), StarColor.FromTemperature(temperature));
        }

        if (earths >= 0.0005)
        {
            // Rock up to a couple of Earths, then gas that barely grows past Jupiter's size
            double radii = earths < 2.0 ? Math.Pow(earths, 0.28) : Math.Min(11.2, 1.21 * Math.Pow(earths / 2.0, 0.55));
            var color = earths < 2.0 ? new Vector4(0.45f, 0.65f, 1.0f, 1f) : new Vector4(0.9f, 0.75f, 0.55f, 1f);
            return (BodyKind.Planet, radii * EarthRadius / Metres, 0.0, color);
        }

        // Rubble at two tonnes a cubic metre
        double metres = Math.Cbrt(3.0 * kg / (4.0 * Math.PI * 2000.0));
        return (BodyKind.Asteroid, metres / Metres, 0.0, new Vector4(0.75f, 0.72f, 0.68f, 1f));
    }
}

/// <summary>The colour a star glows at, from its temperature.</summary>
public static class StarColor
{
    /// <summary>The colour of a black body at a temperature in kelvin, 1000 to 40000 (Tanner Helland's fit to the CIE curves).</summary>
    public static Vector4 FromTemperature(double kelvin)
    {
        double t = Math.Clamp(kelvin, 1000.0, 40000.0) / 100.0;
        double r, g, b;
        if (t <= 66.0)
        {
            r = 255.0;
            g = 99.4708025861 * Math.Log(t) - 161.1195681661;
            b = t <= 19.0 ? 0.0 : 138.5177312231 * Math.Log(t - 10.0) - 305.0447927307;
        }
        else
        {
            r = 329.698727446 * Math.Pow(t - 60.0, -0.1332047592);
            g = 288.1221695283 * Math.Pow(t - 60.0, -0.0755148492);
            b = 255.0;
        }
        return new Vector4((float)Math.Clamp(r / 255.0, 0, 1), (float)Math.Clamp(g / 255.0, 0, 1), (float)Math.Clamp(b / 255.0, 0, 1), 1f);
    }
}
