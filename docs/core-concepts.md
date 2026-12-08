# Core Concepts

Horizon is designed to stay predictable and fast under .NET 11. Three foundational concepts govern almost every API in the engine:

1. **The 3-thread model** (Platform, Render, Simulation)
2. **Scenes, Entities, and Components**
3. **Coordinate systems and units**

---

## 1. The 3-Thread Architecture

Horizon splits work across three dedicated threads:

```
┌───────────────────────────┐
│   Platform / Window       │  Owns OS window, event pump, clipboard, cursor, file drops.
│   (Main / OS UI thread)   │  Marshaling: WindowManager.PostToWindow / IPlatformHost.Post
└─────────────┬─────────────┘
              │ input events & wake signals
              ▼
┌───────────────────────────┐        4-slot SnapshotClock        ┌───────────────────────────┐
│   Simulation / UI Thread  │ ─────────── (Snapshot<T>) ───────► │   Render Thread           │
│   UpdateState(dt)         │                                    │   Initialize() / Dispose()│
│   UpdatePhysics(dt)       │ ◄── Exclusive rendezvous flush ──► │   Render(dt)              │
│   Capture()               │     (EntityLifecycle.Flush)        │   GraphicsDevice / Vulkan │
│   All UIComponent state   │                                    │   Textures, Shaders, VBOs │
└───────────────────────────┘                                    └───────────────────────────┘
```

### The Four Golden Rules

1. **Never touch the GPU in a constructor.** Constructors run on whichever thread created the object (often the main or simulation thread). Create `Texture`, `Shader`, `RenderTarget`, `Light2D`, and GPU buffers inside `Initialize()` (which runs on the render thread), and release them in `Dispose()`.
2. **All game state and all `UIComponent` state belong to the simulation thread.** Read input, mutate entity fields, and update UI controls inside `UpdateState(float dt)` or UI callbacks (`OnPressed`, `OnChanged`, etc.), which run on the simulation thread.
3. **Never mutate scene or UI state from a `Task.Run` / I/O worker.** Horizon does not have a WPF/Avalonia `Dispatcher.Invoke`. Instead, enqueue results into a `ConcurrentQueue<T>` (or use `WorkScheduler`), call `Engine.WindowManager.Wake()`, and drain the queue in `UpdateState(float dt)`.
4. **In decoupled `Render(float dt)`, read snapshots—not live simulation fields.** By default (`PresentationMode.Interpolated`), the render thread draws frames between the last two simulation ticks using a 4-slot `SnapshotClock`. Built-in types (`SpriteBatch`, `PrimitiveRenderer`, `Camera2D`, `UICompositor`) handle this automatically. For custom renderable types, publish state in `Capture()` with `Snapshot<T>` and read it in `Render(dt)` via `Snapshot<T>.TryGet` / `TryBlend`. After a teleport or camera cut, call `Transform.Snap()`, `Camera.Snap()`, or `Snapshot<T>.Break()` so the renderer does not interpolate across the jump.

> **Coming from Unity or MonoGame?**
> Think of `Initialize()` as GPU setup on the render thread, `UpdateState(dt)` as fixed-rate game/UI logic (default 120 Hz), `UpdatePhysics(dt)` as the physics step, `Capture()` as publishing a snapshot for rendering, and `Render(dt)` as pure GPU submission.

> **Coming from WPF, Avalonia, or WinForms?**
> `SimulationLoop` installs `SimulationContext` as `SynchronizationContext.Current` on the simulation thread, so `await` calls started *on* the simulation thread resume there on the next tick. However, background threads (`Task.Run`, network callbacks, PTY readers) must explicitly enqueue results and call `Engine.WindowManager.Wake()`—especially in `RunMode.Application`, where the engine sleeps between events.

### Adding and Destroying Entities at Runtime (`EntityLifecycle`)

When you call `AddEntity(...)` or `AddComponent(...)` on a live scene during `UpdateState`, the new object starts disabled until the next rendezvous point. At the end of the simulation tick, the simulation thread briefly parks while the render thread runs `EntityLifecycle.Flush()` to call `Initialize()` on new objects and `Dispose()` on retired ones.

To perform custom GPU work safely on the render thread (for example, uploading a texture decoded on a background thread), subscribe to `Engine.WindowManager.Exclusive` and call `Engine.WindowManager.RequestExclusive()`.

---

## 2. Scenes, Entities, and Components

Horizon uses a lightweight tree of `Entity` nodes and `GameComponent`s:

| Type | Namespace | Role |
|---|---|---|
| `GameEngine` | `Horizon.Engine` | Root entity and single-window runtime host (`GameEngine.Instance`). Owns `WindowManager`, `SceneManager`, `Input`, `Audio`, `Graphics`, and `ObjectManager`. |
| `Scene` | `Horizon.Engine` | Active screen or game level. Exposes `ActiveCamera`, `Assets` (`AssetScope`), `Time`, `Persistent`, and navigation helpers (`GoTo`, `Open`, `Return`). |
| `Scene2D` | `Horizon.Engine` *(in `Horizon.UI`)* | Convenience `Scene` subclass that pre-wires `Camera2D`, `Renderer2D`/`DeferredRenderer2D`, `SpriteBatch`, `PrimitiveRenderer`, and `UICompositor`. |
| `GameObject` | `Horizon.Engine` | `Entity` subclass with a static `Engine` shortcut property. |
| `Entity` | `Horizon.Core` | Tree node with `Children` (`AddEntity`, `RemoveEntity`, `FindEntity<T>`) and `Components` (`AddComponent`, `GetComponent<T>`). |
| `GameComponent` | `Horizon.Core.Components` | Reusable behavior attached to an `Entity` (e.g., `TransformComponent2D`, `PhysicsWorld`, `UICompositor`). |

### Lifecycle Methods

| Method | Thread | When it runs |
|---|---|---|
| Constructor | Caller | Object allocation, field setup, and creating `UIComponent`s (no GPU calls). |
| `Initialize()` | Render | Once before first render. **Always call `base.Initialize()`** so `PostInit()` runs and children initialize. |
| `PostInit()` | Render | Called once at the end of `base.Initialize()`. |
| `UpdateState(float dt)` | Simulation | Fixed-rate logic and UI updates (default 120 Hz in `RunMode.Game`, event-driven in `RunMode.Application`). |
| `UpdatePhysics(float dt)` | Simulation | Fixed-rate physics step (only walked on subtrees containing physics components). |
| `Capture()` | Simulation | End of tick: snapshot state into `Snapshot<T>` for decoupled rendering. |
| `Render(float dt)` | Render | Submit GPU draw commands using captured snapshot state. |
| `Destroy()` / `Dispose()` | Sim → Render | `Destroy()` disables immediately and queues retirement; `Dispose()` frees GPU resources on the render thread. |

### Skipping Unused Walks (`ComponentCapabilities`)

Custom `GameComponent`s can override `Capabilities` (`ComponentCapabilities.UpdateState`, `UpdatePhysics`, `Capture`, `None`, or `All`) so `Entity` skips calling empty lifecycle hooks without reflection overhead:

```csharp
using Horizon.Core.Components;

public sealed class SpinComponent(float degreesPerSecond) : GameComponent
{
    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    public override void UpdateState(float dt)
    {
        if (Parent?.TryGetComponent<TransformComponent2D>(out var transform) == true)
            transform.Rotation += degreesPerSecond * dt;
    }
}
```

### Automatic GPU Resource Cleanup (`AssetScope`)

Every `Scene` owns an `AssetScope` (`Scene.Assets`). Any GPU resource (`Texture`, `RenderTarget`, `GpuBuffer`, `VertexArray`) created during a scene's `Initialize()` or `Render()` is automatically tracked in that scene's scope and freed when the scene is unloaded.

- Compiled `Shader`s are **global** (`Scoped = false`) and stay cached for the lifetime of the process.
- To create a shared texture or buffer that outlives the current scene (such as a global atlas), wrap its creation in `using (AssetScope.EnterGlobal()) { ... }`.

---

## 3. Coordinate Systems & Units

Horizon uses standard **`System.Numerics`** types (`Vector2`, `Vector3`, `Vector4`, `Matrix4x4`, `Quaternion`) everywhere—there are no custom vector or matrix types to convert between.

| Space | Origin & Axes | Notes |
|---|---|---|
| **2D World (`Camera2D`, `SpriteBatch`, `PrimitiveRenderer`, `PhysicsWorld`)** | **Y-up** (`+X` right, `+Y` up). `(0, 0)` is the center of the default `Camera2D` view. | `Camera2D.ScreenToWorld(mouse.Position)` converts raw screen coordinates to 2D world space. |
| **UIX (`UIComponent`, `UIRect`)** | **Y-up** (`Min` = bottom-left, `Max` = top-right). | Moving *down* from `Origin.TopLeft` uses a **negative Y** offset, e.g., `new Vector2(24, -24)`. |
| **Raw Window / OS Input (`Mouse.Position`)** | **Y-down** (`(0, 0)` at top-left of window). | Use `Camera2D.ScreenToWorld` for game world clicks; `UICompositor` converts automatically for UI hit-testing. |
| **3D World (`Camera3D`, `Mesh3D`)** | Right-handed **Y-up** (`+X` right, `+Y` up, `-Z` forward). | `GraphicsDevice.ClipCorrection` automatically adapts projections to Vulkan clip space. |

### `Origin` Anchors & Pivots

`Horizon.Rendering.Origin` defines 9 anchor points (`TopLeft`, `Top`, `TopRight`, `Left`, `Center`, `Right`, `BottomLeft`, `Bottom`, `BottomRight`) used by both `TransformComponent2D` and `UIComponent`:

- In UIX, `Anchor` chooses the reference point on the **parent** (`Origin.TopRight` = top-right corner of parent).
- `Pivot` chooses the reference point on the **child** (defaults to matching `Anchor`, so a `TopRight`-anchored button automatically aligns its own top-right corner to the parent's top-right corner).

## Common Pitfalls

- **One `GameEngine` per process:** `GameEngine.Instance`, `GraphicsDevice.Current`, and `ObjectManager.Instance` are process-wide singletons supporting one window per process.
- **Forgetting `base.Initialize()`:** If you override `Initialize()` and omit `base.Initialize()`, `PostInit()` will never run and child entities will never initialize.
- **Forgetting `Camera.Snap()` on scene cuts or teleports:** Because rendering interpolates between ticks, teleporting an object or camera without calling `Snap()` causes a visible 1-frame streak across the screen.
