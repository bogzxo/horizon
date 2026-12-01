using System.Globalization;
using System.Numerics;
using System.Text;

using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;

using ThreeBody.Rendering;
using ThreeBody.Simulation;

using Button = Horizon.UI.Components.Button;

namespace ThreeBody.UI;

/// <summary>
/// Preset buttons, pause, speed, the readouts in the units of the preset, what happened, and the inspector of the
/// selected body. Callbacks only set intents, the scene applies them.
/// </summary>
public sealed class Hud
{
    public Action<Preset>? OnPreset;
    public Action? OnTogglePause;
    public Action? OnReset;
    public Action<double>? OnSpeed;
    public Action? OnFrame;
    public Action? OnCollisions;

    public const float MinSpeedLog2 = -4.0f, MaxSpeedLog2 = 8.0f;   // 1/16x .. 256x

    private readonly Button pauseButton, frameButton, collisionButton;
    private readonly Label readout, speedLabel, title, description, log, scale;
    private readonly Slider speedSlider;
    private readonly StackPanel inspector;
    private readonly Label swatch, inspectorText, scenarioText;

    // The panel is two columns and the gap between them inside its padding, 298 wide in all
    private const float PADDING = 12.0f;
    private const float GAP = 6.0f;
    private const float COLUMN = 134.0f;

    // Text is never laid straight over the sky: every label sits on a panel dark and solid enough that white on it
    // keeps a contrast of 12 to 1 or better whatever glows behind, and the dimmest text used is 9 to 1
    private static readonly Vector4 Glass = new(0.015f, 0.025f, 0.05f, 0.88f);
    private static readonly Vector4 Bright = new(1.0f, 1.0f, 1.0f, 1.0f);
    private static readonly Vector4 Soft = new(0.82f, 0.88f, 0.97f, 1.0f);
    private static readonly Vector4 Warm = new(1.0f, 0.86f, 0.5f, 1.0f);

    private static StackPanel Card(Origin anchor, Vector2 position) => new()
    {
        Anchor = anchor, Position = position, Color = Glass, Radius = 10.0f, Padding = new UIEdges(10.0f), Spacing = 4.0f
    };

    private static StackPanel Row() => new() { Direction = UIDirection.Horizontal, Spacing = GAP };

    private static Button Cell(string label, Action pressed) => new(label) { Size = new Vector2(COLUMN, 0), OnPressed = pressed };

    private static string F(FormattableString text) => text.ToString(CultureInfo.InvariantCulture);

    public Hud(UICompositor ui)
    {
        var module = ui.CreateModule();

        var panel = module.AddComponent(new StackPanel
        {
            Anchor = Origin.TopLeft,
            Position = new Vector2(16, -16),
            Color = Glass,
            Radius = 12.0f,
            Padding = new UIEdges(PADDING),
            Spacing = GAP,
            Stretch = true
        });

        panel.Add(new Label("Three Body") { TextScale = 0.4f });

        // The presets two to a row, every button one column wide so the rows line up as a grid
        StackPanel? row = null;
        for (int i = 0; i < Presets.All.Count; i++)
        {
            if (i % 2 == 0) row = panel.Add(Row());
            var info = Presets.All[i];
            row!.Add(Cell($"{info.Key} {info.Label}", () => OnPreset?.Invoke(info.Preset)));
        }

        var actions = panel.Add(Row());
        pauseButton = actions.Add(Cell("Pause", () => OnTogglePause?.Invoke()));
        actions.Add(Cell("Reset (R)", () => OnReset?.Invoke()));

        var views = panel.Add(Row());
        frameButton = views.Add(Cell("View: fixed", () => OnFrame?.Invoke()));
        collisionButton = views.Add(Cell("Touch: pass", () => OnCollisions?.Invoke()));

        speedLabel = panel.Add(new Label("Speed 1x") { TextScale = 0.25f, Color = Bright });
        // Log scale: the slider holds log2 of the speed
        speedSlider = panel.Add(new Slider
        {
            Min = MinSpeedLog2,
            Max = MaxSpeedLog2,
            Step = 0.25f,
            Value = 0.0f,
            Size = new Vector2(COLUMN * 2 + GAP, 20),
            OnChanged = v => OnSpeed?.Invoke(Math.Pow(2.0, v))
        });

        // What is being looked at, top middle
        var about = module.AddComponent(Card(Origin.Top, new Vector2(150, -16)));
        title = about.Add(new Label("") { TextScale = 0.36f, Color = Bright });
        description = about.Add(new Label("") { TextScale = 0.24f, Color = Soft });
        log = about.Add(new Label("") { TextScale = 0.25f, Color = Warm });

        // Inspector panel, top right, empty and invisible until a body is selected
        inspector = module.AddComponent(new StackPanel
        {
            Anchor = Origin.TopRight,
            Position = new Vector2(-16, -16),
            Color = new Vector4(0, 0, 0, 0),
            Radius = 12.0f,
            Padding = new UIEdges(PADDING),
            Spacing = GAP,
            Stretch = true
        });
        swatch = inspector.Add(new Label("") { TextScale = 0.3f });
        inspectorText = inspector.Add(new Label("") { TextScale = 0.24f, Color = Bright });

        var numbers = module.AddComponent(Card(Origin.BottomLeft, new Vector2(16, 16)));
        readout = numbers.Add(new Label { TextScale = 0.24f, Color = Bright });

        var bar = module.AddComponent(Card(Origin.Bottom, new Vector2(150, 16)));
        scale = bar.Add(new Label { TextScale = 0.24f, Color = Bright });
        scenarioText = module.AddComponent(new Label { Anchor = Origin.TopRight, Position = new Vector2(-16, -360), TextScale = 0.24f, Color = Bright });

        var help = module.AddComponent(Card(Origin.BottomRight, new Vector2(-16, 16)));
        help.Add(new Label(
            "Left drag: throw a body (Up/Down: its mass)\n" +
            "Click: inspect   Right click: delete\n" +
            "Wheel: zoom   Right/middle drag: pan   F: fit\n" +
            "H: ride with the selected body   O: turn with the pair\n" +
            "J: Lagrange points   Space: pause   .: step\n" +
            "[ ]: speed   T: reverse time   I: integrator\n" +
            "M: collisions   C: recentre   V G K N: overlays\n" +
            "S: save scenario   L: scenario list   P: screenshot")
        {
            TextScale = 0.22f,
            Color = Soft
        });
    }

    /* Shapes drawn over the world but fixed on screen: the energy graph and the scale bar */

    private const int HistoryLength = 300;
    private const float SparkWidthPixels = 300.0f, SparkHeightPixels = 36.0f, BarRoomPixels = 260.0f;
    private const float SparkLeftPixels = 26.0f, SparkBottomPixels = 132.0f, BarPixels = 66.0f;
    private readonly Queue<float> history = new();
    private int lastResetCount = -1;

    public void DescribeOverlay(Horizon.Rendering.Primitives.ShapeList shapes, NBodySystem sim, double zoom, Vector2 centre, float span, Vector2 viewport)
    {
        float upp = span / MathF.Max(1.0f, viewport.Y);
        Vector2 ToView(float px, float py) => centre + new Vector2(px - viewport.X * 0.5f, py - viewport.Y * 0.5f) * upp;

        // The panels of the HUD are drawn over the world, so what is drawn here sits clear of them on a dark plate of its own
        var plate = new Vector4(0.015f, 0.025f, 0.05f, 0.88f);

        // Energy drift over the last seconds, on its own scale: flat is good
        if (history.Count >= 2)
        {
            shapes.FillRectangle(ToView(SparkLeftPixels - 10, SparkBottomPixels - 8), ToView(SparkLeftPixels + SparkWidthPixels + 10, SparkBottomPixels + SparkHeightPixels + 8), plate, upp * 8.0f);
            float min = float.MaxValue, max = float.MinValue;
            foreach (var v in history) { min = MathF.Min(min, v); max = MathF.Max(max, v); }
            float range = MathF.Max(max - min, 1e-16f);
            shapes.Line(ToView(SparkLeftPixels, SparkBottomPixels), ToView(SparkLeftPixels + SparkWidthPixels, SparkBottomPixels), upp, new Vector4(1, 1, 1, 0.45f));
            Vector2? prev = null;
            int i = 0;
            foreach (var v in history)
            {
                var p = ToView(SparkLeftPixels + SparkWidthPixels * i++ / (HistoryLength - 1), SparkBottomPixels + SparkHeightPixels * (v - min) / range);
                if (prev is { } q) shapes.Line(q, p, upp * 1.3f, new Vector4(0.45f, 0.9f, 1.0f, 1.0f));
                prev = p;
            }
        }

        // A bar of a round length, about a sixth of the height of the window
        var (length, text) = RoundLength(sim.Units, BarRoomPixels / zoom);
        float half = (float)(length * zoom * 0.5), x = viewport.X * 0.5f + 150.0f, y = BarPixels;
        var white = new Vector4(1, 1, 1, 1.0f);
        shapes.FillRectangle(ToView(x - half - 12, y - 10), ToView(x + half + 12, y + 10), plate, upp * 8.0f);
        shapes.Line(ToView(x - half, y), ToView(x + half, y), upp * 1.5f, white);
        shapes.Line(ToView(x - half, y - 4), ToView(x - half, y + 4), upp * 1.5f, white);
        shapes.Line(ToView(x + half, y - 4), ToView(x + half, y + 4), upp * 1.5f, white);
        scale.Text = text;
    }

    // The round number (1, 2 or 5 times a power of ten, in the unit it will be read in) nearest under a length
    private static (double Length, string Text) RoundLength(UnitSystem? units, double about)
    {
        double per = 1.0;   // world units in one of the unit the bar is labelled in
        string name = "";
        if (units != null)
        {
            bool au = about * units.Metres >= 0.02 * UnitSystem.AU;
            per = (au ? UnitSystem.AU : 1000.0) / units.Metres;
            name = au ? " AU" : " km";
        }
        double value = about / per;
        double power = Math.Pow(10.0, Math.Floor(Math.Log10(Math.Max(value, 1e-300))));
        double lead = value / power;
        double round = (lead >= 5.0 ? 5.0 : lead >= 2.0 ? 2.0 : 1.0) * power;
        return (round * per, round.ToString(round >= 1000.0 ? "#,0" : "0.#####", CultureInfo.InvariantCulture) + name);
    }

    /* What happened */

    private readonly List<(string Text, float Age)> events = new();
    private const float EventSeconds = 14.0f;

    public void ClearLog() => events.Clear();

    public void Log(in SimEvent ev, UnitSystem? units)
    {
        string text = ev.Kind switch
        {
            SimEventKind.Merge => $"{ev.A} swallowed {ev.B}, meeting at {UnitSystem.Speed(units, ev.Speed)}",
            SimEventKind.Escape => $"{ev.A} is thrown out for good, leaving at {UnitSystem.Speed(units, ev.Speed)}",
            _ => ""
        };
        if (text.Length == 0) return;
        events.Add(($"{UnitSystem.Time(units, ev.Time)}:  {text}", 0.0f));
        if (events.Count > 4) events.RemoveAt(0);
    }

    /* The inspector */

    /// <summary>What the selected body is and the orbit it is on, nothing when null.</summary>
    public void ShowInspector(NBodySystem sim, Body? body)
    {
        if (body == null)
        {
            inspector.Color = new Vector4(0, 0, 0, 0);
            swatch.Text = "";
            inspectorText.Text = "";
            return;
        }

        var units = sim.Units;
        var text = new StringBuilder();
        string kind = body.Kind switch { BodyKind.BlackHole => "Black hole", BodyKind.Body => "Body", _ => body.Kind.ToString() };
        text.Append(kind).Append('\n');
        text.Append("Mass  ").Append(UnitSystem.Mass(units, body.Mass)).Append('\n');
        text.Append("Radius  ").Append(UnitSystem.Length(units, body.Radius)).Append('\n');
        text.Append("Speed  ").Append(UnitSystem.Speed(units, Math.Sqrt(body.VX * body.VX + body.VY * body.VY))).Append('\n');

        if (Orbits.Centre(sim.Bodies, body) is { } centre)
        {
            var orbit = Orbits.Of(body, centre);
            double dx = body.X - centre.X, dy = body.Y - centre.Y;
            text.Append('\n').Append("Round ").Append(centre.Name).Append('\n');
            text.Append("Distance  ").Append(UnitSystem.Length(units, Math.Sqrt(dx * dx + dy * dy))).Append('\n');
            if (orbit.Bound)
            {
                text.Append("Half axis  ").Append(UnitSystem.Length(units, orbit.SemiMajor)).Append('\n');
                text.Append(F($"Eccentricity  {orbit.Eccentricity:0.0000}\n"));
                text.Append("Period  ").Append(UnitSystem.Time(units, orbit.Period)).Append('\n');
                text.Append("Nearest  ").Append(UnitSystem.Length(units, orbit.Periapsis)).Append('\n');
                text.Append("Furthest  ").Append(UnitSystem.Length(units, orbit.Apoapsis)).Append('\n');
            }
            else
            {
                text.Append(F($"Not bound, eccentricity {orbit.Eccentricity:0.000}\n"));
                text.Append("Nearest  ").Append(UnitSystem.Length(units, orbit.Periapsis)).Append('\n');
                text.Append("Speed far away  ").Append(UnitSystem.Speed(units, orbit.SpeedAtInfinity)).Append('\n');
            }
        }
        else
        {
            text.Append("\nThe heaviest body, the others go round it\n");
        }

        // What the stars do to it: light as a multiple of what the Earth gets, and the temperature a bare rock settles at
        if (units != null && !body.Shines && body.Kind != BodyKind.BlackHole)
        {
            double light = 0.0;
            foreach (var star in sim.Bodies)
            {
                if (star.Luminosity <= 0.0 || ReferenceEquals(star, body)) continue;
                double dx = (star.X - body.X) * units.Metres / UnitSystem.AU, dy = (star.Y - body.Y) * units.Metres / UnitSystem.AU;
                light += star.Luminosity / Math.Max(dx * dx + dy * dy, 1e-30);
            }
            if (light > 0.0)
            {
                double kelvin = 254.8 * Math.Pow(light, 0.25);   // the Earth's 255 K at its own light, albedo 0.3
                text.Append(F($"\nStarlight  {light:0.00} x Earth's\nSettles at  {kelvin:0} K ({kelvin - 273.15:0} C)\n"));
            }
        }
        if (body.Escaped) text.Append("\nThrown out, not coming back\n");
        text.Append("\nH: ride along   Esc: let go");

        inspector.Color = Glass;
        swatch.Color = new Vector4(body.Color.X, body.Color.Y, body.Color.Z, 1.0f);
        swatch.Text = body.Name;
        inspectorText.Text = text.ToString();
    }

    /// <summary>The scenario list, numbered; null hides it. status is a one line message under the list.</summary>
    public void ShowScenarios(IReadOnlyList<string>? names, string status)
    {
        if (names == null)
        {
            scenarioText.Text = status;
            return;
        }

        var text = new StringBuilder("Scenarios (press the number to load, L closes):\n");
        if (names.Count == 0) text.Append("  none saved yet, press S\n");
        for (int i = 0; i < names.Count && i < 9; i++) text.Append($"  {i + 1}  {names[i]}\n");
        text.Append(status);
        scenarioText.Text = text.ToString();
    }

    /* Every tick */

    private Preset? shownPreset;

    public void Refresh(NBodySystem sim, FrameView frame, double throwMass, float dt)
    {
        if (sim.ResetCount != lastResetCount) { history.Clear(); lastResetCount = sim.ResetCount; }
        if (!sim.Paused)
        {
            history.Enqueue((float)sim.EnergyDrift);
            while (history.Count > HistoryLength) history.Dequeue();
        }

        var units = sim.Units;
        if (shownPreset != sim.CurrentPreset)
        {
            var info = Presets.Info(sim.CurrentPreset);
            title.Text = info.Title;
            description.Text = Wrapped(info.Description, 92);
            shownPreset = sim.CurrentPreset;
        }

        // The log, each line fading out
        var lines = new StringBuilder();
        for (int i = events.Count - 1; i >= 0; i--)
        {
            var e = events[i];
            e.Age += dt;
            if (e.Age > EventSeconds) { events.RemoveAt(i); continue; }
            events[i] = e;
        }
        foreach (var e in events) lines.Append(e.Text).Append('\n');
        log.Text = lines.ToString();

        pauseButton.Label = sim.Paused ? "Resume" : "Pause";
        frameButton.Label = frame.Effective switch
        {
            FrameKind.Follow => "View: riding",
            FrameKind.Turning => "View: turning",
            _ => "View: fixed"
        };
        collisionButton.Label = sim.Collisions switch { CollisionMode.Merge => "Touch: merge", CollisionMode.Bounce => "Touch: bounce", _ => "Touch: pass" };

        // How much time of the system goes by in a second of yours
        string rate = units == null ? "" : "   1 s = " + UnitSystem.Time(units, sim.TimeScale);
        speedLabel.Text = F($"Speed {sim.TimeScale:0.###}x{rate}");
        float log2 = Math.Clamp(MathF.Log2((float)sim.TimeScale), MinSpeedLog2, MaxSpeedLog2);
        if (MathF.Abs(speedSlider.Value - log2) > 1e-3f) speedSlider.Value = log2;

        string limited = sim.SpeedLimited ? "   SPEED LIMITED BY CPU" : "";
        string rebase = sim.Rebaselines > 0 ? F($"   (baseline reset x{sim.Rebaselines})") : "";
        string integrator = sim.Integrator switch
        {
            Integrator.Regularized => "regularized, 6th order",
            Integrator.Yoshida4 => "Yoshida, 4th order",
            _ => "velocity Verlet, 2nd order"
        };
        string momentum = Math.Abs(sim.InitialAngularMomentum) > 1e-12
            ? F($"{(sim.AngularMomentum - sim.InitialAngularMomentum) / Math.Abs(sim.InitialAngularMomentum):+0.0e+0;-0.0e+0}")
            : F($"{sim.AngularMomentum:+0.0e+0;-0.0e+0} (from 0)");
        string view = frame.Effective switch
        {
            FrameKind.Follow => "riding with " + frame.Focus!.Name,
            FrameKind.Turning => "turning with " + frame.Heavy!.Name + " and " + frame.Light!.Name,
            _ => "at rest with the centre of mass"
        };
        readout.Text =
            F($"Energy drift {sim.EnergyDrift:+0.0e+0;-0.0e+0} (graph: its last seconds){rebase}\nAngular momentum drift {momentum}\n") +
            $"Time {UnitSystem.Time(units, sim.Time)}   bodies {sim.Bodies.Count}   seen {view}\n" +
            F($"Integrator {integrator}   {sim.LastSteps} steps a tick of {UnitSystem.Time(units, sim.LastStepDt)}{limited}\n") +
            $"Throwing {UnitSystem.Mass(units, throwMass)}" + (units == null ? "" : "   units: " + units.Name);
    }

    private static string Wrapped(string text, int width)
    {
        var result = new StringBuilder();
        int line = 0;
        foreach (string word in text.Split(' '))
        {
            if (line > 0 && line + word.Length + 1 > width) { result.Append('\n'); line = 0; }
            if (line > 0) { result.Append(' '); line++; }
            result.Append(word);
            line += word.Length;
        }
        return result.ToString();
    }
}
