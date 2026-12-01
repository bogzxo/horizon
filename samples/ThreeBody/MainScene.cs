using System.Collections.Concurrent;
using System.Numerics;

using Horizon.Engine;
using Horizon.Input;
using Horizon.Rendering.PostProcessing;
using Horizon.Rendering.Primitives;

using ThreeBody.Rendering;
using ThreeBody.Simulation;
using ThreeBody.UI;

namespace ThreeBody;

/// <summary>The three body problem: the simulation, the frame it is looked at through, the drawing, the HUD and the input wired together.</summary>
public sealed class MainScene : Scene2D
{
    private const float PanThresholdPixels = 6.0f;
    private const float HudWidthPixels = 330.0f;   // left panel plus its margin, the automatic camera keeps bodies clear of it

    private readonly NBodySystem sim = new(Options.Preset ?? Preset.FigureEight);
    private readonly BodyRenderer bodies = new();
    private readonly FrameView frame = new();
    private readonly CameraFit fit = new();
    private readonly Effects effects = new();
    private readonly NameLabels labels;
    private readonly Hud hud;

    // Trails are written afresh every tick and never blended, bodies glide between ticks, so they are two renderers over the backdrop
    private PrimitiveRenderer trailLayer = null!, bodyLayer = null!;
    private int lastBodyShapes = -1, lastBackShapes = -1;
    private bool jumped = true;   // the picture changed all at once, nothing is to be blended across it

    // Everything that changes the simulation runs on the physics tick, where Update runs
    private readonly ConcurrentQueue<Action> simActions = new();

    // Intents set by UI callbacks, applied on the next update
    private Preset? pendingPreset = Options.Preset ?? Preset.FigureEight;
    private bool pendingReset, pendingPause, pendingFrame, pendingCollisions;
    private double? pendingSpeed;

    // Manual camera (zoom and pan), F hands it back to the automatic fit
    private bool manualCamera;
    private double manualX, manualY, manualSpan = 4.0;

    // Inspector: a click without a drag on a body selects it, Escape clears
    private Body? selected;
    private Vector2 pressScreen;

    // Placing a body: press sets the position, drag sets the velocity, the dots show where it would go
    private bool placing;
    private Vector2 placeStart, placeNow;
    private double throwMass = 1.0;
    private readonly List<Vector2> predicted = new();

    // Panning with middle button or a right drag, a right click without moving deletes
    private bool rightDown, middleDown, panning;
    private Vector2 rightStartScreen;

    // The simulation's thread. Until it runs the engine has the render thread describe the shapes, and for a moment
    // both do: what is described reads the simulation and is kept for the one thread that owns it.
    private int simulationThread = -1;
    private bool OnSimulation => Environment.CurrentManagedThreadId == simulationThread;

    private float elapsed;
    private bool shotTaken;

    public MainScene()
    {
        labels = new NameLabels(UI);
        hud = new Hud(UI)
        {
            OnPreset = p => pendingPreset = p,
            OnReset = () => pendingReset = true,
            OnTogglePause = () => pendingPause = true,
            OnSpeed = s => pendingSpeed = s,
            OnFrame = () => pendingFrame = true,
            OnCollisions = () => pendingCollisions = true
        };
    }

    public override void UpdatePhysics(float dt)
    {
        base.UpdatePhysics(dt);
        while (simActions.TryDequeue(out var action)) action();
        sim.Update(dt);
    }

    public override void Initialize()
    {
        base.Initialize();
        Engine.Graphics.ClearColor = new Vector4(0.004f, 0.006f, 0.016f, 1.0f);

        trailLayer = Renderer.AddEntity(new PrimitiveRenderer { Emissive = 0.0f });
        bodyLayer = Renderer.AddEntity(new PrimitiveRenderer { Emissive = 0.0f });

        // Whatever is bright glows: the stars, the heads of the trails, the ring of the black hole
        Renderer.PostProcessing.Add(new BloomEffect { Threshold = 0.6f, Intensity = 0.8f, Levels = 7 });

        Shapes.Describe = shapes =>
        {
            if (!OnSimulation) return;
            var (centre, span, viewport) = View();
            // The physics has stepped since the update: the frame is taken again from where the bodies are now, or a
            // body ridden along with at 30 km/s would be drawn a tick behind itself, far from the middle
            frame.Update(sim);
            labels.Update(sim, frame, Vector2.Zero, span, viewport);
            bodies.DescribeBackdrop(shapes, sim, frame, centre, span, viewport);
            if (jumped || shapes.Count != lastBackShapes) Shapes.Break();
            lastBackShapes = shapes.Count;
        };

        trailLayer.Describe = shapes =>
        {
            if (!OnSimulation) return;
            var (centre, span, viewport) = View();
            float upp = span / MathF.Max(1.0f, viewport.Y);
            bodies.DescribeTrails(shapes, sim, frame, upp, Selected());
            DescribePrediction(shapes, upp);
            hud.DescribeOverlay(shapes, sim, frame.Now.Zoom, centre, span, viewport);
            trailLayer.Break();
        };

        bodyLayer.Describe = shapes =>
        {
            if (!OnSimulation) return;
            var (_, span, viewport) = View();
            float upp = span / MathF.Max(1.0f, viewport.Y);
            bodies.DescribeBodies(shapes, sim, frame, upp);
            effects.Describe(shapes, frame.Now, upp);
            DescribePlacement(shapes, upp);
            DescribeSelection(shapes, upp);
            // Blending pairs the shapes of two ticks up by their place in the list, so a list that changed length isn't blended
            if (jumped || shapes.Count != lastBodyShapes) bodyLayer.Break();
            lastBodyShapes = shapes.Count;
            jumped = false;
        };
    }

    // The camera never moves: it shows a unit a pixel, the middle of the window at zero, and the frame's lens does the
    // looking (see Frame). So what is drawn is in pixels, and a pixel is the unit every width and size below is in.
    private (Vector2 Centre, float Span, Vector2 Viewport) View() =>
        (Vector2.Zero, Engine.WindowManager.ViewportSize.Y, Engine.WindowManager.ViewportSize);

    private Body? Selected() => selected is { } s && sim.Bodies.Contains(s) ? s : null;

    private void DescribeSelection(ShapeList shapes, float upp)
    {
        if (Selected() is not { } body) return;
        float radius = BodyRenderer.DrawRadius(body, frame.Now.Zoom) * 1.6f + upp * 5.0f;
        shapes.Circle(frame.Now.ToView(body.X, body.Y), radius, upp * 2.0f, new Vector4(1.0f, 1.0f, 1.0f, 1.0f));
    }

    private void DescribePlacement(ShapeList shapes, float upp)
    {
        if (!placing) return;
        shapes.FillCircle(placeStart, upp * 5.0f, new Vector4(1.0f, 1.0f, 1.0f, 0.5f));
        shapes.Arrow(placeStart, placeNow, upp * 2.0f, new Vector4(1.0f, 1.0f, 1.0f, 0.85f), upp * 10.0f);
    }

    // Where the body being thrown would go, as dots
    private void DescribePrediction(ShapeList shapes, float upp)
    {
        if (!placing) return;
        for (int i = 0; i < predicted.Count; i++)
        {
            float fade = 1.0f - (float)i / predicted.Count;
            shapes.FillCircle(predicted[i], upp * 1.6f, new Vector4(1.0f, 1.0f, 1.0f, 0.15f + 0.6f * fade));
        }
    }

    private void Predict()
    {
        predicted.Clear();
        var (x, y) = frame.Now.ToWorld(placeStart);
        var (vx, vy) = frame.Now.VelocityToWorld(x, y, (placeNow - placeStart) / MathF.Max(bodies.ArrowScale, 1e-30f));

        // About an orbit and a half of whatever pulls hardest there
        Body? pull = null;
        double strongest = 0.0, far = 0.0;
        foreach (var b in sim.Bodies)
        {
            double dx = b.X - x, dy = b.Y - y, d = Math.Sqrt(dx * dx + dy * dy);
            double strength = b.Mass / Math.Max(d * d * d, 1e-300);
            if (strength > strongest) { strongest = strength; pull = b; far = d; }
        }
        if (pull == null || !(strongest > 0.0)) return;
        double horizon = 1.5 * 2.0 * Math.PI * Math.Sqrt(far * far * far / (pull.Mass + throwMass));

        float upp = Camera.ViewSize.Y / MathF.Max(1.0f, Engine.WindowManager.ViewportSize.Y);
        var last = placeStart;
        sim.Predict(x, y, vx, vy, throwMass, horizon, 700, (ahead, probe) =>
        {
            var p = frame.ViewAhead(sim.Bodies, ahead, probe.X, probe.Y);
            if (Vector2.Distance(p, last) < upp * 9.0f || predicted.Count >= 400) return;
            predicted.Add(p);
            last = p;
        });
    }

    private void StartPreset(Preset preset)
    {
        sim.Reset(preset);
        var info = Presets.Info(preset);
        sim.TimeScale = Options.Speed ?? info.TimeScale;
        sim.Collisions = Options.Merge ? CollisionMode.Merge : CollisionMode.None;
        frame.Kind = FrameKind.Inertial;
        frame.Focus = null;
        selected = null;
        bodies.ShowLagrange = false;
        manualCamera = false;
        effects.Clear();
        hud.ClearLog();

        // What gets thrown in is of the size of what is already there, the lightest of them
        throwMass = double.MaxValue;
        foreach (var b in sim.Bodies) throwMass = Math.Min(throwMass, b.Mass);
        if (throwMass == double.MaxValue) throwMass = 1.0;

        // The command line's view, once
        if (Options.Select is { } select) selected = Named(select);
        if (Options.Follow is { } follow && Named(follow) is { } body) { selected ??= body; Ride(body); }
        if (Options.Turning) Turn(true);
        if (Options.Span is { } span) { manualCamera = true; manualSpan = span; manualX = manualY = 0.0; }
        Options.Select = Options.Follow = null; Options.Turning = false; Options.Span = null; Options.Speed = null;

        Jump();
    }

    private Body? Named(string name)
    {
        foreach (var b in sim.Bodies) if (string.Equals(b.Name, name, StringComparison.OrdinalIgnoreCase)) return b;
        return null;
    }

    // The picture is about to change all at once
    private void Jump()
    {
        fit.Snap();
        jumped = true;
    }

    // Seen from a body: it stays in the middle, with whatever goes round it filling the view
    private void Ride(Body body)
    {
        frame.Kind = FrameKind.Follow;
        frame.Focus = body;

        double reach = 0.0, nearest = double.MaxValue;
        foreach (var other in sim.Bodies)
        {
            if (ReferenceEquals(other, body)) continue;
            double dx = other.X - body.X, dy = other.Y - body.Y, d = Math.Sqrt(dx * dx + dy * dy);
            nearest = Math.Min(nearest, d);
            if (ReferenceEquals(Orbits.Parent(sim.Bodies, other), body)) reach = Math.Max(reach, d);
        }
        if (reach <= 0.0) reach = nearest == double.MaxValue ? 1.0 : nearest;

        manualCamera = true;
        manualX = manualY = 0.0;
        manualSpan = reach * 3.2;
        Jump();
    }

    private void Turn(bool on)
    {
        frame.Kind = on ? FrameKind.Turning : FrameKind.Inertial;
        bodies.ShowLagrange = on;
        manualCamera = false;
        Jump();
    }

    private void CycleFrame()
    {
        if (frame.Kind == FrameKind.Inertial) Turn(true);
        else if (frame.Kind == FrameKind.Turning && Selected() is { } body) { bodies.ShowLagrange = false; Ride(body); }
        else Turn(false);
    }

    public override void UpdateState(float dt)
    {
        simulationThread = Environment.CurrentManagedThreadId;
        var kb = Engine.Input.Keyboard;
        if (kb.WasPressed(Key.Space)) pendingPause = true;
        if (kb.WasPressed(Key.R)) pendingReset = true;
        if (kb.WasPressed(Key.S)) SaveScenario();
        if (kb.WasPressed(Key.L)) ToggleScenarioList();

        Key[] numberKeys = [Key.Number1, Key.Number2, Key.Number3, Key.Number4, Key.Number5, Key.Number6, Key.Number7, Key.Number8, Key.Number9, Key.Number0];
        for (int i = 0; i < numberKeys.Length; i++)
        {
            if (!kb.WasPressed(numberKeys[i])) continue;
            // With the scenario list open the number keys pick a scenario instead of a preset
            if (scenarioNames != null) { if (i < scenarioNames.Count && i < 9) LoadScenario(scenarioNames[i]); }
            else if (i < Presets.All.Count) pendingPreset = Presets.All[i].Preset;
        }

        if (kb.WasPressed(Key.LeftBracket)) pendingSpeed = Math.Max(Math.Pow(2.0, Hud.MinSpeedLog2), (pendingSpeed ?? sim.TimeScale) * 0.5);
        if (kb.WasPressed(Key.RightBracket)) pendingSpeed = Math.Min(Math.Pow(2.0, Hud.MaxSpeedLog2), (pendingSpeed ?? sim.TimeScale) * 2.0);
        if (kb.WasPressed(Key.Up)) throwMass *= 10.0;
        if (kb.WasPressed(Key.Down)) throwMass /= 10.0;

        if (kb.WasPressed(Key.T)) simActions.Enqueue(sim.ReverseTime);
        if (kb.WasPressed(Key.I)) simActions.Enqueue(() => sim.Integrator = (Integrator)(((int)sim.Integrator + 1) % 3));
        if (kb.WasPressed(Key.M)) pendingCollisions = true;
        if (kb.WasPressed(Key.C)) { simActions.Enqueue(sim.CenterOfMassFrame); Jump(); }
        if (kb.WasPressed(Key.V)) bodies.ShowVelocity = !bodies.ShowVelocity;
        if (kb.WasPressed(Key.G)) bodies.ShowGrid = !bodies.ShowGrid;
        if (kb.WasPressed(Key.K)) bodies.ShowCentreOfMass = !bodies.ShowCentreOfMass;
        if (kb.WasPressed(Key.J)) bodies.ShowLagrange = !bodies.ShowLagrange;
        if (kb.WasPressed(Key.N)) labels.Visible = !labels.Visible;
        if (kb.WasPressed(Key.P))
        {
            Directory.CreateDirectory("screenshots");
            Engine.CaptureScreenshot(Path.Combine("screenshots", $"threebody-{DateTime.Now:yyyyMMdd-HHmmss}.png"));
        }
        if (kb.WasPressed(Key.Period) && sim.Paused) simActions.Enqueue(sim.StepOnce);
        if (kb.WasPressed(Key.F)) { manualCamera = false; if (frame.Kind == FrameKind.Follow) Turn(false); }
        if (kb.WasPressed(Key.Escape)) selected = null;
        if (kb.WasPressed(Key.O)) Turn(frame.Kind != FrameKind.Turning);
        if (kb.WasPressed(Key.H))
        {
            if (frame.Kind == FrameKind.Follow) Turn(false);
            else if (Selected() is { } body) Ride(body);
        }

        // Paused simulations don't run the physics tick, so the actions are applied here too
        if (sim.Paused) while (simActions.TryDequeue(out var action)) action();

        if (pendingPause) { sim.Paused = !sim.Paused; pendingPause = false; }
        if (pendingSpeed is { } speed) { sim.TimeScale = speed; pendingSpeed = null; }
        if (pendingCollisions) { sim.Collisions = (CollisionMode)(((int)sim.Collisions + 1) % 3); pendingCollisions = false; }
        if (pendingFrame) { CycleFrame(); pendingFrame = false; }
        if (pendingPreset is { } preset) { StartPreset(preset); pendingPreset = null; pendingReset = false; }
        if (pendingReset)
        {
            double speedNow = sim.TimeScale;
            var collisions = sim.Collisions;
            var kind = frame.Kind;
            string? focus = frame.Focus?.Name, chosen = selected?.Name;
            sim.Reset();
            sim.TimeScale = speedNow;
            sim.Collisions = collisions;
            // The bodies are new ones, whoever was looked at is found again by name
            selected = chosen == null ? null : Named(chosen);
            frame.Focus = focus == null ? null : Named(focus);
            frame.Kind = kind;
            effects.Clear();
            hud.ClearLog();
            Jump();
            pendingReset = false;
        }

        frame.Update(sim);
        HandleMouse();

        base.UpdateState(dt);

        var viewport = Engine.WindowManager.ViewportSize;
        if (manualCamera)
        {
            frame.Look(manualX, manualY, manualSpan, viewport.Y);
        }
        else if (!placing || jumped)
        {
            fit.Update(sim, frame, viewport, dt, HudWidthPixels);
            var (lookX, lookY) = fit.Looking(viewport, HudWidthPixels);
            frame.Look(lookX, lookY, fit.Span, viewport.Y);
        }
        // Otherwise a body is being aimed and the view holds still under the drag, or the arrow, the speed it stands
        // for and the path it promises would all slide about while the bodies move

        float span = viewport.Y, upp = 1.0f;
        bodies.Update(sim, frame, (float)frame.Span, upp, dt, jumped, hold: placing);
        if (placing) Predict();

        effects.Update(dt);
        while (sim.Events.TryDequeue(out var ev))
        {
            effects.Add(ev);
            hud.Log(ev, sim.Units);
        }

        hud.Refresh(sim, frame, throwMass, dt);
        hud.ShowInspector(sim, Selected());

        // A picture asked for on the command line, then out
        elapsed += dt;
        if (Options.Shot is { } shot)
        {
            if (!shotTaken && elapsed >= Options.After) { Engine.CaptureScreenshot(shot); shotTaken = true; }
            if (shotTaken && elapsed >= Options.After + 1.0f) Engine.Exit();
        }
    }

    // Scenarios: S saves next to the exe and in the project's Scenarios folder, L lists them and the number keys load one
    private IReadOnlyList<string>? scenarioNames;
    private string scenarioStatus = "";
    private int saveCount;

    private static string ExeScenarioDir => Path.Combine(AppContext.BaseDirectory, "Scenarios");

    /// <summary>The Scenarios folder of the source project, found by walking up from the exe, or null when run elsewhere.</summary>
    private static string? ProjectScenarioDir()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (File.Exists(Path.Combine(dir.FullName, "ThreeBody.csproj"))) return Path.Combine(dir.FullName, "Scenarios");
        return null;
    }

    private void SaveScenario()
    {
        string name = $"saved-{DateTime.Now:yyyyMMdd-HHmmss}-{++saveCount}";
        var data = ScenarioStore.Capture(name, sim);
        ScenarioStore.Save(Path.Combine(ExeScenarioDir, name + ".json"), data);
        if (ProjectScenarioDir() is { } projectDir) ScenarioStore.Save(Path.Combine(projectDir, name + ".json"), data);
        scenarioStatus = $"Saved {name}";
        if (scenarioNames != null) scenarioNames = ScenarioStore.List(ExeScenarioDir);
        hud.ShowScenarios(scenarioNames, scenarioStatus);
    }

    private void ToggleScenarioList()
    {
        scenarioNames = scenarioNames == null ? ScenarioStore.List(ExeScenarioDir) : null;
        if (scenarioNames != null) scenarioStatus = "";
        hud.ShowScenarios(scenarioNames, scenarioStatus);
    }

    private void LoadScenario(string name)
    {
        var data = ScenarioStore.Load(Path.Combine(ExeScenarioDir, name + ".json"));
        if (data == null) { scenarioStatus = $"Could not read {name}"; hud.ShowScenarios(scenarioNames, scenarioStatus); return; }
        simActions.Enqueue(() => sim.LoadScenario(data));
        pendingReset = false;
        frame.Kind = FrameKind.Inertial;
        manualCamera = false;
        selected = null;
        effects.Clear();
        hud.ClearLog();
        Jump();
        scenarioStatus = $"Loaded {name}";
        hud.ShowScenarios(scenarioNames, scenarioStatus);
    }

    private void TakeManualCamera()
    {
        if (manualCamera) return;
        manualCamera = true;
        manualX = frame.CentreX; manualY = frame.CentreY;
        manualSpan = frame.Span;
    }

    // The body drawn under a point of the view, the nearest of them, with some pixels to spare
    private Body? BodyAt(Vector2 view)
    {
        float upp = Camera.ViewSize.Y / MathF.Max(1.0f, Engine.WindowManager.ViewportSize.Y);
        Body? best = null;
        float bestDistance = float.MaxValue;
        foreach (var b in sim.Bodies)
        {
            float d = Vector2.Distance(frame.Now.ToView(b.X, b.Y), view);
            if (d <= BodyRenderer.DrawRadius(b, frame.Now.Zoom) + upp * 8.0f && d < bestDistance) { best = b; bestDistance = d; }
        }
        return best;
    }

    private void HandleMouse()
    {
        var mouse = Engine.Input.Mouse;
        var pos = mouse.Position;
        bool overUi = UI.IsPointerOverUI;

        // Wheel zoom, keeping the point under the pointer where it is
        float scroll = mouse.Scroll;
        if (scroll != 0.0f && !overUi)
        {
            TakeManualCamera();
            var pointer = Camera.ScreenToWorld(pos);
            double zoom = frame.Now.Zoom;
            double bx = frame.CentreX + pointer.X / zoom, by = frame.CentreY + pointer.Y / zoom;
            double factor = Math.Exp(-scroll * 0.15);
            manualX = bx + (manualX - bx) * factor;
            manualY = by + (manualY - by) * factor;
            manualSpan *= factor;
        }

        // Left: place a body, drag to set the velocity
        if (mouse.WasPressed(MouseButton.Left) && !overUi)
        {
            placing = true;
            pressScreen = pos;
            placeStart = placeNow = Camera.ScreenToWorld(pos);
        }
        if (placing)
        {
            placeNow = Camera.ScreenToWorld(pos);
            if (mouse.WasReleased(MouseButton.Left) || !mouse.IsDown(MouseButton.Left))
            {
                placing = false;
                predicted.Clear();
                Body? hit = Vector2.Distance(pos, pressScreen) <= PanThresholdPixels ? BodyAt(placeStart) : null;
                if (hit != null) selected = hit;
                else
                {
                    var (x, y) = frame.Now.ToWorld(placeStart);
                    var (vx, vy) = frame.Now.VelocityToWorld(x, y, (placeNow - placeStart) / MathF.Max(bodies.ArrowScale, 1e-30f));
                    double mass = throwMass;
                    simActions.Enqueue(() => sim.AddBody(x, y, vx, vy, mass));
                }
            }
        }

        // Right: click deletes, drag pans. Middle: drag pans.
        if (mouse.WasPressed(MouseButton.Right) && !overUi) { rightDown = true; rightStartScreen = pos; panning = false; }
        if (mouse.WasPressed(MouseButton.Middle) && !overUi) { middleDown = true; panning = true; }

        if (rightDown && !panning && Vector2.Distance(pos, rightStartScreen) > PanThresholdPixels) panning = true;
        if ((rightDown || middleDown) && panning && (mouse.IsDown(MouseButton.Right) || mouse.IsDown(MouseButton.Middle)))
        {
            TakeManualCamera();
            // Keep the point that was grabbed under the pointer
            var moved = Camera.ScreenToWorld(pos - mouse.Delta) - Camera.ScreenToWorld(pos);
            manualX += moved.X / frame.Now.Zoom;
            manualY += moved.Y / frame.Now.Zoom;
        }

        if (rightDown && !mouse.IsDown(MouseButton.Right))
        {
            if (!panning && BodyAt(Camera.ScreenToWorld(pos)) is { } doomed)
                simActions.Enqueue(() => sim.Remove(doomed));
            rightDown = false; panning = false;
        }
        if (middleDown && !mouse.IsDown(MouseButton.Middle)) { middleDown = false; panning = false; }
    }
}
