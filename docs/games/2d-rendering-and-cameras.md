# 2D Rendering & Cameras

Horizon renders 2D scenes on Vulkan using bindless textures, instanced SDF primitives, and snapshot-interpolated sprite batches. You can either subclass `Scene2D` (which pre-wires a camera, renderer, sprites, shapes, and UI) or compose `Camera2D`, `Renderer2D` / `DeferredRenderer2D`, `SpriteBatch`, and `PrimitiveRenderer` manually on any `Scene`.

---

## Quick Start: `Scene2D` vs Manual `Renderer2D`

For most 2D games, `Scene2D` gives you everything immediately:

```csharp
using Horizon.Engine;

public sealed class MyGameScene : Scene2D
{
    public MyGameScene() : base(lit: true, fancy: false)
    {
        // Pre-wired properties available right away:
        // Camera (Camera2D), Renderer (Renderer2D), Lighting (DeferredRenderer2D?),
        // Sprites (SpriteBatch), Shapes (PrimitiveRenderer), UI (UICompositor)
    }
}
```

When you need custom layering—such as a tile map below a sprite batch, multiple particle layers, a foreground tile layer above players, and a UI compositor outside post-processing—inherit `Scene` and build the render tree directly (the pattern used by `Fighter2D` and `TownExample`):

```csharp
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.Rendering.Lighting;
using Horizon.Rendering.Spriting;

public sealed class CustomScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }
    private readonly DeferredRenderer2D renderer;
    private readonly SpriteBatch sprites;

    public CustomScene()
    {
        ActiveCamera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));
        renderer = AddEntity(new DeferredRenderer2D { FollowWindow = true });
        sprites = renderer.AddEntity(new SpriteBatch());
    }
}
```

> **Rule:** Anything added as a child of `DeferredRenderer2D` is lit and passes through its post-processing stack. Place `UICompositor` on the `Scene` itself (outside `DeferredRenderer2D`) so UI renders sharp at native resolution on top of bloom, blur, or CRT effects.

---

## Drawing Shapes (`PrimitiveRenderer` & `Mesh2D`)

`PrimitiveRenderer` draws instanced signed-distance-field (SDF) shapes—rectangles, circles, lines, triangles, and arrows—in a single GPU draw call. It automatically snapshots and interpolates between simulation ticks.

Set `Shapes.Describe` once in `Initialize()` to describe the shapes to draw each tick:

```csharp
using System.Numerics;

public override void Initialize()
{
    base.Initialize();

    Shapes.Describe = shapes =>
    {
        shapes.FillRectangle(new Vector2(-200, -120), new Vector2(200, -100), new Vector3(0.4f, 0.5f, 0.6f));
        shapes.FillCircle(playerPosition, 16.0f, new Vector3(0.3f, 0.9f, 1.0f));
        shapes.Line(playerPosition, targetPosition, 2.0f, new Vector3(1.0f, 0.8f, 0.2f));
    };
}
```

For custom polygon geometry or custom shaders, use `Mesh2D` with a `Technique` (see `Horizon.Testing/Examples/FirstSteps/ShapesExample.cs` and [Lighting, Effects & Shaders](lighting-effects-and-shaders.md)).

---

## Drawing Sprites (`SpriteBatch`, `Sprite`, `SpriteSheet`, `TextureAtlas`)

`SpriteBatch` uses Vulkan bindless textures (`BindlessTextures`), so sprites using different textures still batch into a single draw call. It supports two modes:

### 1. Retained `Sprite` Entities (Recommended for Game Objects)

Add `Sprite` objects to a `SpriteBatch`. Each `Sprite` has a `TransformComponent2D`, automatic snapshot interpolation, animation playback, `Tint`, `Flipped`, `Smooth`, and `CastsShadows` (when inside `DeferredRenderer2D`):

```csharp
using Horizon.Rendering;
using Horizon.Rendering.Spriting;

public override void Initialize()
{
    base.Initialize();

    var sheet = SpriteSheet.FromTexture(Texture.Load("Assets/hero.png"), cellWidth: 32, cellHeight: 32);
    var hero = new Sprite(sheet)
    {
        CastsShadows = true,
        Flipped = false
    };
    hero.Transform.Position = new Vector2(0, 0);
    hero.Transform.Scale = new Vector2(2.0f);

    Sprites.Add(hero);
}
```

If your game drives animation frames deterministically from a combat or state machine (as `Fighter2D` does), set `hero.Animated = false` and call `hero.ShowFrame(...)` explicitly.

### 2. Immediate Drawing (`Draw` / `BeginItems` / `EndItems`)

For large numbers of transient sprites (projectiles, tiles, debug markers), emit `SpriteItem`s directly inside `SpriteBatch` without creating per-object entities. Horizon caches the GPU buffer across ticks when the item revision does not change.

### Aseprite Files & Worker-Packed Atlases

Horizon natively decodes `.ase` / `.aseprite` files (`AsepriteDocument` / `SpriteSheetDefinition.Open`). For larger games with many characters or palette swaps, pack trimmed frames into a shared `TextureAtlas` on a background worker:

```csharp
var atlas = new TextureAtlas(width: 2048, height: 1024, shared: true)
{
    Trim = true,
    PacksOnWorker = true,
    // Optional: recolor pixels during atlas upload for alternate palettes
    Recolour = (rgba, x, y) => ShiftHue(rgba)
};
```

See `Fighter2D/Fighters/CharacterArt.cs` for a production example of warming atlases on worker threads during character select before uploading on the render thread.

---

## Cameras (`Camera2D`)

`Camera2D` provides an orthographic Y-up view with dual simulation/interpolated render state.

| Property / Method | Purpose |
|---|---|
| `ViewSize` | Logical viewport size (often synced to `Engine.WindowManager.ViewportSize`). |
| `Position` | Camera center in 2D world coordinates. |
| `Zoom` | Zoom factor (`2.0f` = 2× magnified). |
| `Bounds` | Optional world-space rectangle clamping camera movement. |
| `ScreenToWorld(Vector2)` | Converts Y-down `Mouse.Position` into Y-up 2D world space. |
| `PixelSnap` & `PixelSnapAnchor` | Snaps camera translation to whole screen pixels to eliminate 1px pixel-art shimmer. |
| `Snap()` | Disables render interpolation for one tick (call after teleports or camera cuts). |

### Smooth Follow Without Pixel Shimmer

Update camera tracking right after physics so camera movement stays locked to the character's resolved position:

```csharp
public override void UpdatePhysics(float dt)
{
    base.UpdatePhysics(dt);

    Vector2 target = player.Transform.Position;
    Camera.Position = Vector2.Lerp(Camera.Position, target, 1.0f - MathF.Exp(-8.0f * dt));
    Camera.PixelSnap = true;
}
```

### Minimaps & Split Views

Any `SpriteBatch` can render through a secondary camera by setting `SpriteBatch.CustomCamera` (demonstrated in `Horizon.Testing/Examples/FirstSteps/CameraExample.cs`).

---

## Related Examples

Run these in `Horizon.Testing`:

- `dotnet run -- quickstart` (`QuickStartExample.cs`) — `Scene2D`, `Shapes.Describe`, and `Light2D`
- `dotnet run -- sprites` (`SpritesExample.cs`) — `SpriteBatch`, `SpriteSheet`, `TextureAtlas`, and `SpriteTweens`
- `dotnet run -- shapes` (`ShapesExample.cs`) — `PrimitiveRenderer`, `ShapeList`, and `Mesh2D`
- `dotnet run -- camera` (`CameraExample.cs`) — `Camera2D` smooth follow, `PixelSnap`, `Bounds`, and minimap
