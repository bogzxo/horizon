# 3D Rendering & Voxels

While Horizon is primarily a 2D game engine and UI framework, it also includes a forward 3D mesh pipeline (`Renderer3D` + `Mesh3D`), a 3D collision/character controller (`CollisionWorld3D`), and a GPU compute path-traced sparse voxel renderer (`VoxelRenderer`).

---

## 3D Meshes (`Renderer3D`, `Camera3D`, `Mesh3D`)

`Renderer3D` extends `Renderer2D` with depth testing enabled (`DepthForChildren => true`). Attach `Camera3D` as `ActiveCamera` and add `Mesh3D` entities under `Renderer3D`:

```csharp
using System.Numerics;
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.Rendering.Models;

public sealed class Simple3DScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }
    private readonly Renderer3D renderer;
    private Mesh3D? cube;

    public Simple3DScene()
    {
        ActiveCamera = AddEntity(new Camera3D
        {
            Position = new Vector3(0.0f, 2.0f, 5.0f),
            FieldOfView = 60.0f
        });

        renderer = AddEntity(new Renderer3D { FollowWindow = true });
    }

    public override void Initialize()
    {
        base.Initialize();

        cube = renderer.AddEntity(Mesh3D.Cube(size: 1.5f));
        cube.Tint = new Vector4(0.3f, 0.75f, 1.0f, 1.0f);
    }

    public override void UpdateState(float dt)
    {
        base.UpdateState(dt);

        if (cube is not null)
            cube.Transform.Rotation *= Quaternion.CreateFromAxisAngle(Vector3.UnitY, 1.2f * dt);
    }
}
```

### Key 3D Types

| Type | Key Members |
|---|---|
| `Camera3D` | `Position`, `FieldOfView`, `OrthographicSize`, `LiveLook` (render-thread low-latency mouse look), `Ray(screenPos)` for 3D picking. |
| `TransformComponent3D` | `Position` (`Vector3`), `Rotation` (`Quaternion`), `Scale` (`Vector3`), `Forward`/`Up`/`Right`, `LookAt(...)`, lazy `Model` matrix. |
| `Mesh3D` | Built-in primitives (`Cube`, `Sphere`, `Plane`, `Cylinder`) or custom `Vertex3D` (position, normal, UV, color); `Tint`, `Emissive`, `Texture`, `Cull`; shared directional lighting via `Mesh3D.Sun`, `SunColor`, `Ambient`. |

---

## 3D Collision & Character Movement

Horizon provides **static AABB and voxel collision** for 3D worlds—it does **not** include a 3D rigid-body physics engine.

- **`CollisionWorld3D`** (`Horizon.Physics`): Holds static `Box3` / `BoxCollider3D` volumes and any `ICollisionField` (such as `VoxelTree`).
- **`CharacterController3D`**: First-person / third-person movement with walk, sprint, crouch, swim, fly, and noclip modes against `CollisionWorld3D`.

---

## Sparse Voxel Path Tracing (`VoxelTree` & `VoxelRenderer`)

For voxel worlds, Horizon includes a dedicated GPU compute path tracer:

- **`VoxelTree`**: Sparse 64-tree voxel storage supporting large streaming worlds (up to 8K / 64 km² in `AutoVoxel`) and implementing `ICollisionField` for `CollisionWorld3D`.
- **`VoxelRenderer`**: Streams dirty chunks to the GPU (up to 48 MB/frame) and executes a full multi-pass compute pipeline: primary rays, surface attributes, sunlight, half-res indirect bounce + temporal/à-trous denoising, composite, TAA, auto-exposure, 6-level bloom, and tonemapping.

### Reference Project: `AutoVoxel`

The `AutoVoxel` project in this repository (`horizon/AutoVoxel/`) is a complete playable voxel game and stress test built on `VoxelTree`, `VoxelRenderer`, `CollisionWorld3D`, `Camera3D`, and `Horizon.UI`:

```powershell
cd AutoVoxel
dotnet run                  # Main menu
dotnet run -- --play 512    # Jump straight into a world
dotnet run -- --tour out/   # Automated screenshot tour
```

## Related Examples

- `dotnet run -- meshes` (`MeshesExample.cs`) — `Renderer3D`, `Mesh3D`, `Camera3D`, `TransformComponent3D`
- `horizon/AutoVoxel/` — Full path-traced 3D voxel game
