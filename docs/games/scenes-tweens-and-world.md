# Scenes, Tweens & World Systems

This guide covers moving between scenes, animating values with tweens, loading Tiled `.tmx` maps, running 2D physics, and choosing the right particle simulator.

---

## Scenes & Transitions (`SceneManager`)

`Engine.SceneManager` manages a stack of `Scene` instances with built-in GPU transitions.

### Switching and Stacking Scenes

```csharp
using Horizon.Engine;
using Horizon.Engine.Scenes;

// Replace the active scene with a fade transition
Engine.SceneManager.SetScene(new GameplayScene(), new FadeTransition(duration: 0.35f));

// Push a modal scene (e.g., Options or Pause) over the running scene
Open(new OptionsScene(), new BlurTransition(duration: 0.2f), SceneBelow.Running);

// Return to the previous scene from inside OptionsScene
Return(new BlurTransition(duration: 0.2f));
```

| Operation / Property | Purpose |
|---|---|
| `SetScene<T>()` / `SetScene(scene, transition)` | Replace the current scene. |
| `PushScene(scene, transition, SceneBelow)` / `Open(...)` | Push a modal scene on top. `SceneBelow` controls whether the underlying scene is `Suspended`, `Updated`, or `Drawn`. |
| `PopScene(transition)` / `Return(...)` | Pop the top modal scene and trigger `OnResumed()` on the scene below. |
| `ResetTo(scene, transition)` | Clear the scene stack and replace with `scene`. |
| `Preload(scene)` | Warm up a scene's resources before switching. |
| `Scene.Persistent` | Keep a scene alive across swaps (receives `OnReturned()` when reopened). |
| `Paused`, `TimeScale`, `Step()` | Pause simulation, run slow-motion, or single-step ticks while debugging. |

Built-in transitions: `FadeTransition`, `BlurTransition`, `CrossfadeTransition`, `RotTransition`.

> **NativeAOT Note:** `SetScene<T>()` and `SetScene(new MyScene())` are AOT-safe. If you use `ChangeInstance(Type)`, register each scene factory up front with `SceneManager.RegisterScene<T>(() => new T())`.

---

## Tweens (`Tween` & `Easing`)

Every `Entity` owns a lazy `Tweens` (`TweenContext`) ticked automatically in `UpdateState(float dt)`.

```csharp
using Horizon.Core.Animation;

// Animate a float value over 0.4 seconds with cubic ease-out
Tweens.To(
    from: 0.0f,
    to: 1.0f,
    duration: 0.4f,
    apply: v => overlayAlpha = v,
    easing: Easing.CubicOut);

// Chain animations with Tween.Sequence
Tweens.Sequence()
    .Then(Tweens.To(1.0f, 1.25f, 0.1f, s => scale = s, Easing.QuadOut))
    .Then(Tweens.To(1.25f, 1.0f, 0.2f, s => scale = s, Easing.BounceOut));
```

Sprites also include convenience helpers such as `sprite.TweenTint(...)`, `sprite.Flash(...)`, and `sprite.Punch(...)`.

---

## Tiled Maps (`TileMap`)

Horizon loads orthogonal Tiled `.tmx` maps directly (via `DotTiled`) with 32×32 chunk culling, animated tiles, flipped tiles, parallax layers, and automatic foreground separation.

```csharp
using Horizon.Rendering.Tiling;

public override void Initialize()
{
    base.Initialize();

    var map = TileMap.Load("Assets/maps/town.tmx");
    renderer.AddEntity(map);

    // Build static physics colliders (supports "oneWay" platform properties)
    map.BuildColliders(physicsWorld);

    // Generate light occlusion from tile geometry
    renderer.Occlusion = map.CreateOcclusion();

    // Read Tiled object layers for spawns, lights, or triggers
    map.DispatchObjects(objects =>
    {
        objects.OfClass("spawn", obj => spawnPoint = obj.Position);
        objects.WithProperty("light_radius", (obj, radius) => AddStageLight(obj.Position, radius));
    });

    // Optional: place map.Foreground after players/particles so roofs draw on top
    renderer.AddEntity(map.Foreground);
}
```

### Multi-Room & Pathfinding Helpers

- **Indoor/outdoor transitions:** `TileMapRooms` and `TileMapDoor` manage seamless room switching (`Horizon.Testing/Examples/Showcase/VillageExample.cs`).
- **Grid pathfinding:** `map.CreatePathfinder()` produces a `TileMapPathfinder` for NPC navigation.
- **Async stage loading (from `Fighter2D`):** Heavy maps can call `TileMap.TryLoad` + `Prepare()` + `CreateOcclusion()` on `Task.Run`, then attach to the renderer and physics world on the main/render thread so loading screens stay responsive.

---

## 2D Physics (`PhysicsWorld`)

Attach `PhysicsWorld` as a `GameComponent` on your `Scene`:

```csharp
using System.Numerics;
using Horizon.Physics;

var world = AddComponent(new PhysicsWorld
{
    Gravity = new Vector2(0.0f, -980.0f),
    RenderDebug = false // Toggle true to draw fixture wireframes
});
```

Key physics building blocks:

| Type | Role |
|---|---|
| `PhysicsBodyComponent2D` | Dynamic or static body attached to an `Entity` (`BodyType`, `Velocity`, `CollisionGroup`, `StopsFlush` swept sub-stepping). |
| `RectanglePhysicsFixture` / `CirclePhysicsFixture` | Box and circle colliders (`IsSensor`, `OneWay`, `Restitution`, `DebugColour`). |
| `OutlinePhysicsFixture` | Per-frame pixel silhouette collider traced from sprite art (used by `Fighter2D` so rain and sparks collide with fighter limbs). |
| `CharacterController2D` | Platformer/top-down character movement with wall, slope, and one-way platform handling. |
| `world.ApplyRadialImpulse(...)` | Explosion/shockwave impulse affecting dynamic bodies and/or physics particles (`PhysicsRadialTargets`). |

---

## Particles & Fluids (`ParticleRenderer2D`)

`ParticleRenderer2D` decouples rendering from simulation by plugging in one of four simulators:

| Simulator | Runs On | Best For |
|---|---|---|
| `CpuParticleSimulator2D` | CPU | Small-to-medium custom emitters with per-particle C# logic. |
| `ComputeParticleSimulator2D` | GPU Compute | Thousands of fast visual particles (sparks, mist, dust, embers) without CPU cost. |
| `PhysicsParticleSimulator2D` | CPU + `PhysicsWorld` | Particles that bounce off world geometry and `OutlinePhysicsFixture`s (rain, debris, petals). |
| `PhysicsFluidParticleSimulator2D` | CPU + `PhysicsWorld` | Interactive 2D water, lava, or sand that pools and splashes against rigid bodies. |

```csharp
using Horizon.Rendering.Particles;

var sparks = renderer.AddEntity(new ParticleRenderer2D(new ComputeParticleSimulator2D(maxParticles: 4096)));
```

---

## Related Examples

- `dotnet run -- tweens` (`TweenExample.cs`) — Easing curves and sequences
- `dotnet run -- transitions` (`TransitionsExample.cs`) — `FadeTransition`, `BlurTransition`, `RotTransition`, `Preload`, `Persistent`
- `dotnet run -- tilemap` (`TileMapExample.cs`) — `.tmx` loading, parallax, `DispatchObjects`, `BuildColliders`, `Foreground`
- `dotnet run -- particles` (`ParticleExample.cs`) — CPU vs GPU compute particles
- `dotnet run -- fluid` (`FluidExample.cs`) — `PhysicsWorld`, fluids, rain, and rigid bodies
- `dotnet run -- town` / `village` (`TownExample.cs`, `VillageExample.cs`) — Full world showcases
