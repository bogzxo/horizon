using System.Globalization;

namespace ThreeBody.Simulation;

/// <summary>
/// The physics checked against what is known, without a window: <c>dotnet run -- --verify</c>. Each line is a
/// result that has an answer, an orbit that has to close, a quantity that has to stay put or an outcome from the
/// literature.
/// </summary>
public static class SelfCheck
{
    private static int failed;

    public static int Run()
    {
        failed = 0;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;

        // Two bodies on a very long ellipse come back to where they started after exactly one period
        {
            var a = new Body { Name = "A", Mass = 1.0, Radius = 1e-9 };
            var b = new Body { Name = "B", Mass = 0.5, Radius = 1e-9 };
            Orbits.BindEllipse([a], [b], 1.0, 0.95);
            var sim = Load([a, b]);
            double x = sim.Bodies[1].X, y = sim.Bodies[1].Y;
            sim.RunTo(10.0 * 2.0 * Math.PI / Math.Sqrt(1.5));
            Check("Kepler ellipse, e = 0.95, closes after 10 periods", Distance(sim.Bodies[1], x, y), 1e-6);
            Check("  and keeps its energy", Math.Abs(sim.EnergyDrift), 1e-10);
        }

        // The figure-eight is periodic, 6.32591398 time units
        {
            var sim = new NBodySystem(Preset.FigureEight);
            double x = sim.Bodies[0].X, y = sim.Bodies[0].Y;
            sim.RunTo(6.32591398 * 20.0);
            Check("Figure-eight closes after 20 periods", Distance(sim.Bodies[0], x, y), 1e-4);
            Check("  and keeps its energy", Math.Abs(sim.EnergyDrift), 1e-10);
            Check("  and its angular momentum of zero", Math.Abs(sim.AngularMomentum), 1e-10);
        }

        // Burrau's problem, solved by Szebehely and Peters in 1967: the lightest body leaves for good at about t = 60
        {
            var sim = new NBodySystem(Preset.Pythagorean);
            sim.RunTo(80.0);
            var gone = sim.Bodies.Where(b => b.Escaped).Select(b => b.Name).ToArray();
            Check("Pythagorean problem throws out mass 3 and keeps 4 and 5 as a binary", gone is ["3"] ? 0.0 : 1.0, 0.5);
            Check("  with the energy kept through every close pass", Math.Abs(sim.EnergyDrift), 1e-7);
            var pair = Orbits.Of(sim.Bodies[1], sim.Bodies[2]);
            Check("  the binary bound", pair.Bound ? 0.0 : 1.0, 0.5);
        }

        // Going back the way it came
        {
            var sim = new NBodySystem(Preset.Pythagorean) { Integrator = Integrator.Yoshida4 };
            sim.RunTo(10.0);
            sim.ReverseTime();
            sim.RunTo(20.0);
            Check("Time reversed, the Pythagorean problem returns to rest on its triangle", Distance(sim.Bodies[0], 1.0, 3.0), 1e-6);
        }

        // The Earth takes a year and the Moon a month
        {
            var sim = new NBodySystem(Preset.SunEarthMoon);
            var earth = sim.Bodies[1]; var moon = sim.Bodies[2]; var sun = sim.Bodies[0];
            double year = Orbits.Of(earth, sun).Period * sim.Units!.Seconds / UnitSystem.Day;
            double month = Orbits.Of(moon, earth).Period * sim.Units.Seconds / UnitSystem.Day;
            Check("Earth's year in days", Math.Abs(year - 365.25), 1.5);
            Check("The Moon's month in days", Math.Abs(month - 27.32), 1.0);
            sim.RunTo(2.0 * Math.PI * 5.0);
            Check("  five years on, energy kept", Math.Abs(sim.EnergyDrift), 1e-10);
            var still = Orbits.Of(moon, earth);
            Check("  and the Moon still the Earth's", still.Bound && still.SemiMajor * sim.Units.Metres < 4.2e8 ? 0.0 : 1.0, 0.5);
        }

        // The black hole splits the binary
        {
            var sim = new NBodySystem(Preset.HillsEjection);
            sim.RunTo(80.0);
            var out_ = sim.Bodies.Where(b => b.Escaped).ToArray();
            double kms = out_.Length == 1 ? out_[0].EscapeSpeed * sim.Units!.MetresPerSecond / 1000.0 : 0.0;
            Check("Hills mechanism: one star leaves at over 1000 km/s", kms > 1000.0 ? 0.0 : 1.0, 0.5);
        }

        Console.WriteLine(failed == 0 ? "All checks passed." : $"{failed} check(s) FAILED.");
        return failed == 0 ? 0 : 1;
    }

    private static NBodySystem Load(Body[] bodies)
    {
        var data = new ScenarioData { Integrator = nameof(Integrator.Regularized) };
        foreach (var b in bodies)
            data.Bodies.Add(new BodyData { Name = b.Name, Mass = b.Mass, X = b.X, Y = b.Y, VX = b.VX, VY = b.VY, Radius = b.Radius });
        var sim = new NBodySystem();
        sim.LoadScenario(data);
        return sim;
    }

    private static double Distance(Body b, double x, double y) => Math.Sqrt((b.X - x) * (b.X - x) + (b.Y - y) * (b.Y - y));

    private static void Check(string what, double error, double allowed)
    {
        bool ok = error <= allowed;
        if (!ok) failed++;
        Console.WriteLine($"{(ok ? "ok  " : "FAIL")}  {what}  ({error:0.##e+0}, allowed {allowed:0.##e+0})");
    }
}
