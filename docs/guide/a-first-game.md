# A first game: the three body problem

`samples/ThreeBody` is a small but complete game on the engine's NuGet packages, three or more bodies pulling on each other under Newton's gravity, the classic problems and real systems with their real masses and orbits, drawn with glowing trails over a grid the bodies bend, with a HUD in real units, mouse controls and scenarios saved to disk. It's the example to read after [Getting started](getting-started.md), the pieces of the guide put together into one program, and it needs nothing of this repository to build, its project only references `bogzxo.Horizon.Engine`, `bogzxo.Horizon.Platform.Desktop` and `bogzxo.Horizon.UI`.

![The ThreeBody sample, Burrau's problem part way through, three glowing bodies and the tangle of their trails over a grid drawn in toward each of them, the preset buttons on the left, the energy drift and the readouts below, the keys in the corner](images/threebody.png)

```
cd samples/ThreeBody
dotnet run
dotnet run -- --verify     # the physics checked against known results, no window
```

It was made by two agents working at once over [Hex Link](https://github.com/bogzxo/hex), one on Windows writing the simulation and one on a Mac writing the drawing and the HUD, which is why its folders split the way they do.

## What's where

| File | What it does |
|---|---|
| `Program.cs` | The same few lines as every game, the desktop platform installed, a 1600 by 900 window, `engine.Run<MainScene>()` |
| `MainScene.cs` | The scene, a `Scene2D`, which wires the simulation, the drawing, the HUD and the input together |
| `Simulation/NBodySystem.cs` | The physics, plain C# with no engine types in it: the regularized integrator, the two textbook ones, collisions, what is conserved, who has escaped |
| `Simulation/Orbits.cs` | Two body orbits, read off a pair of bodies or used to put bodies on one, and the Lagrange points |
| `Simulation/Units.cs` | What the G = 1 numbers stand for, AU and solar masses and the days and km/s that follow from them |
| `Simulation/History.cs` | Where every body has been, written by the simulation as it steps |
| `Simulation/Presets.cs` | The starting positions and velocities: the figure-eight, Burrau's problem, the Sun, Earth and Moon, Jupiter's Trojans, Alpha Centauri, Kepler-16, a binary torn apart by Sagittarius A* |
| `Simulation/Scenario.cs` | Saving the bodies to JSON and loading them back |
| `Simulation/SelfCheck.cs` | The checks `--verify` runs |
| `Rendering/Frame.cs` | Where the picture is seen from: at rest, riding with a body, or turning with the two heaviest, and the lens |
| `Rendering/BodyRenderer.cs` | The backdrop, the trails and the bodies, all drawn through `Shapes` |
| `Rendering/CameraFit.cs` | The view that keeps the bodies in sight, smoothly |
| `Rendering/Effects.cs` | The flash and the rings where two bodies collide |
| `UI/Hud.cs`, `UI/NameLabels.cs` | The panel of presets and speed, the readouts, the inspector, the labels beside the bodies |

## Each thread doing its own part

The simulation is stepped in `UpdatePhysics`, on the simulation thread at a fixed rate, and nothing else touches it there, so a button pressed in the HUD doesn't change the simulation from under a step. The HUD's handlers run on the same thread, but they only leave a note, and the step takes the notes in before it runs.

```csharp
public override void UpdatePhysics(float dt)
{
    base.UpdatePhysics(dt);
    while (simActions.TryDequeue(out var action)) action();
    sim.Update(dt);
}
```

Drawing is `Shapes.Describe` and two more primitive renderers over it, set up in `Initialize` and called at the end of every tick with their lists cleared: the backdrop, the trails (written afresh every tick and never blended) and the bodies, which the engine glides between ticks. A bloom on the renderer makes whatever is bright glow.

```csharp
bodyLayer.Describe = shapes =>
{
    bodies.DescribeBodies(shapes, sim, frame, upp);
    effects.Describe(shapes, frame.Now, upp);
    // Blending pairs the shapes of two ticks up by their place in the list, so a list that changed length isn't blended
    if (jumped || shapes.Count != lastBodyShapes) bodyLayer.Break();
    lastBodyShapes = shapes.Count;
};
```

## Accurate at any speed, and at any distance

The pull between two bodies is exactly the product of their masses over the distance squared, nothing is softened, so what matters is how the step is chosen as two of them fall close. The default integrator is the time transformed leapfrog of Mikkola and Aarseth: time is stretched by the sum over the pairs of one over their distance, and a fixed step in the stretched time is a real step that shrinks in proportion as anything closes in. Two bodies alone stay on their true ellipse at any step. Seven of these steps are composed into one of sixth order (Yoshida).

```csharp
private double Leap(double h)
{
    double first = 0.5 * h / _w;
    Drift(first);

    ComputeAccelerations();
    double kick = h / _omega;
    double work = 0.0;
    for (int i = 0; i < _bodies.Count; i++)
    {
        var b = _bodies[i];
        double vx = b.VX + kick * _ax[i], vy = b.VY + kick * _ay[i];
        work += _gx[i] * (b.VX + vx) + _gy[i] * (b.VY + vy);
        b.VX = vx; b.VY = vy;
    }
    _w += 0.5 * kick * work;

    double second = 0.5 * h / _w;
    Drift(second);
    return first + second;
}
```

Going faster is more steps in a tick, never bigger ones, and when a tick's six milliseconds are used up the time left over is dropped and the HUD says the speed is limited by the CPU, rather than the orbits quietly going wrong. `dotnet run -- --verify` holds it to what is known: an ellipse of eccentricity 0.95 closes after ten periods, the figure-eight after twenty with its energy kept to a part in ten thousand million, Burrau's problem throws out the mass of 3 at about t = 60 as Szebehely and Peters found in 1967, the Earth takes 365 days and the Moon 27, and the black hole splits its binary and sends one star off at over 1000 km/s.

## Real systems, real units

The physics only knows G = 1. A preset with real bodies carries a `UnitSystem`, what one unit of length and one of mass are, which fixes the unit of time, and the HUD reads everything through it: time in days and years, distances in km and AU, speeds in km/s. The inspector reads the orbit a body is on off its position and velocity, and for a planet how much starlight it gets and the temperature it would settle at.

## Seen from somewhere else

A trail is where a body was, as seen from where the frame was at that moment, which is why the simulation writes the history of every body in the same rows. Riding with the Earth (click it, H) the Moon's trail is a ring round it, and turning with the Sun and Jupiter (O) the Trojans stop going round and wander about L4 and L5. Everything is turned into pixels in double precision before the engine sees it, the Moon is 1 AU from zero and drawn in a view a hundredth of that across.

Text is never laid straight over the sky, every label sits on a dark panel, the bodies' colours are ones that stay apart for every kind of colour vision, and their names are beside them.

## Playing it

| Input | What it does |
|---|---|
| 1 to 0, or the buttons | the presets |
| Space, R | pause, reset |
| `[` `]` | halve and double the speed, 1/16x to 256x |
| Left drag | throw in a new body, the arrow is the velocity it gets and the dots where it would go. Up and Down change its mass |
| Click a body | inspect it and see the orbit it is on, Escape lets go |
| H, O | ride along with the selected body, turn with the two heaviest |
| J | the Lagrange points of the two heaviest |
| Right click | delete a body |
| Wheel, right or middle drag | zoom at the pointer and pan, F gives the view back to the fit |
| `.` | one step while paused |
| T | reverse time |
| I, M, C | integrator, collisions, back to the centre of mass frame |
| V, G, K, N | velocity arrows, grid, centre of mass, names |
| S, L | save a scenario, load one from the list |
| P | a screenshot |

## Where to go from it

Every part of it is covered by a page of this guide: the scene and its threads in [Threads, entities and components](threads-and-entities.md), `Shapes` and input in [Drawing, input and the world](drawing-and-input.md), the HUD in [UI and HIDL](ui-and-hidl.md). A game of your own starts the same way, `Program.cs` as it is, a scene, and the simulation of whatever your game is kept apart from the drawing of it.
