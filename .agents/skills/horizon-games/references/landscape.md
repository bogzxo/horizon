# Terrain, plants, water and paths

The examples belong to the game in [SKILL.md](../SKILL.md).

```hor file=scenes/Valley.scene.hor
scene 3d
entity Sky {
    Environment3D environment {
        time_of_day: 10,
        wind: { strength: 0.3 },
    },
}
entity View {
    position: (0, 3, 14),
    Camera3D camera {},
}
entity Ground {
    layer: world,
    Terrain3D terrain {
        size: (80, 80),
        heights: "terrain/Valley",
    },
    TerrainLayer3D grass {
        base_color: 0x5a7040,
        tile_size: 3,
    },
    TerrainLayer3D rock {
        paint: red,
        base_color: 0x77736c,
        slope_min: 35deg,
    },
}
entity Meadow {
    PlantField3D field {
        size: (60, 20, 60),
        grows_on: base,
        patch_size: 12,
    },
    PlantKind3D flowers {
        asset: "assets/models/poppy.glb",
        spacing: 1,
        patch_size: 8,
        wind: grass,
    },
}
entity Pond {
    position: (12, 0.1, 0),
    Water3D water {
        size: (14, 2, 10),
        shape: disc,
        visibility: 3,
    },
}
entity Brook {
    position: (-30, 0.4, -8),
    Path3D path {
        points: [(0, 0, 0), (14, -0.1, 3), (30, -0.2, 4)],
        widths: [2, 3],
    },
    River3D water {
        depth: 0.6,
        speed: 1.5,
    },
}
```

- **Terrain:** `heights` names a folder. It is sculpted and painted in Hex. Without files in it the terrain is flat, and it collides either
  way. Up to four `TerrainLayer3D`: `paint: base` everywhere, `red`, `green`, `blue` where painted. `slope_min` lays rock on steep ground by itself.
- **Plants:** `PlantField3D` grows grass on all colliders in its box that stand still, and what each `PlantKind3D` beside it adds. Nothing
  collides with plants. Trees that block the way are entities with a `Mesh3D { wind: tree }` and a `Collider3D`.
- **Water:** the entity is in the middle of the surface. Bodies float by their weight. `func on_water(touch)` tells who falls in or gets out,
  `water3d.at(place)` returns the water at a place with its `depth`, or `null`, and `water3d.surface_height(place)` includes the waves.
- **A river** flows along the `Path3D` beside it from the first point to the last. The points are relative to the entity. It digs its bed
  into a `Terrain3D` by itself (`carves_terrain`). A steep part becomes a waterfall. `turbulence` goes from 0 to 3.

## Along a path

```hor file=prefabs/cart.prefab.hor
prefab 3d
entity Cart {
    Path3D path {
        points: [(0, 0, 0), (8, 0, 2), (12, 2, 10), (2, 1, 12)],
        closed: true,
    },
    entity Deck {
        PrototypeBlock3D block {
            size: (2, 0.3, 2),
            collision: false,
        },
        RigidBody3D body { kind: kinematic },
        Collider3D hull { size: (2, 0.3, 2) },
    },
    Cart cart {},
}
```

```hor file=scripts/Cart.hor
namespace Coins;

/// Goes round and round and takes along whoever stands on it.
behaviour Cart(speed: f32 in 0.1 to 20 = 2) for prefabs.cart {
    var way: f32 = 0;

    on fixed_tick(dt) {
        this.way += this.speed * dt;
        let place = me.path.position_at(this.way);
        if place != null { nodes.Deck.world_position = place; }
    }
}
```

`position_at(meters)` stops at the ends, and a `closed` path goes round. `distance_at(place)` is the way back.

All fields: [api-3d-world.md](api-3d-world.md).
