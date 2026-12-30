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

- **Terrain:** `heights` points to a Hex sculpt/paint folder (flat with collision if empty), supporting up to four `TerrainLayer3D` entries with `paint` set to `base`, `red`, `green`, or `blue`.
- **Plants:** `PlantField3D` scatters grass and sibling `PlantKind3D` models across static colliders inside its box with no collision (blocking trees need entities with `Mesh3D { wind: tree }` and `Collider3D`).
- **Water:** `Water3D` centers on the water surface, applies buoyancy automatically, fires `func on_water(touch)` on entry/exit, and exposes `water3d.at(place)` (with `.depth` or `null`) and wave-inclusive `water3d.surface_height(place)`.
- **Rivers:** `River3D` flows along a sibling `Path3D` whose points are relative to the entity, carves into `Terrain3D` via `carves_terrain`, turns steep drops into waterfalls, and scales agitation via `turbulence` from `0` to `3`.

- **Roads:** `Road3D` levels and paints the terrain below a sibling `Path3D` as wide as its `width`; `terrain_layer` names the `TerrainLayer3D`, `slope_limit` flattens steep stretches, and terrain below water stays unchanged.
- **Fences and rows:** `PathMesh3D` repeats `model` along a sibling `Path3D` on the ground, also beside a `Road3D` with `side: left | right | both` and `edge_distance`; `spacing: 0` joins sections, `> 0` places single posts, lamps or trees.
- **Rules for layers:** `slope_min`, `altitude_min` and `altitude_max` of a `TerrainLayer3D` cover by slope and height without painting (rock on cliffs, snow above 60 m, sand below 1 m).
- **Openings:** `TerrainHole3D` (`rectangle` or `disc`, `size`) removes terrain rendering and collision for cellars and tunnel entrances.
- **Many objects:** `Scatter3D` stores the settings of a group placed by Hex; see [dressing.md](dressing.md).
- Don't sculpt or paint below roads, rivers and lakes by hand: they shape the ground themselves and follow when a point moves.

## Moving along a path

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

- `me.path.position_at(meters)` clamps at endpoints unless `closed: true`, and `distance_at(place)` projects a point back to path distance.
- All fields: [api-3d-world.md](api-3d-world.md) and [api-3d-plants.md](api-3d-plants.md).
