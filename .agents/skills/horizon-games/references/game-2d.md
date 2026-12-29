# 2D games

Standalone 2D platformer using `Text2D` placeholders (for sprites use `Sprite2D look { asset: "assets/sprites/hero.png" }`, drawn at the entity's `size`).

- 2D uses pixel units with `+X` right and `+Y` up.
- `position` is a `vec2` at the entity center unless `origin` overrides it, and `rotation` is a counter-clockwise angle such as `90deg`.

```hor file=project.hor
project {
    name: "Burrow",
    namespace: Burrow,
    version: 0.1.0,
    typing: checked,
    entry_scene: "scenes/Main.scene.hor",
    layers: [ground, actors],
    tags: [player, coin],
}
```

```hor file=scenes/Main.scene.hor
scene 2d
settings {
    gravity: (0, -900),
    clear: 0x14131b,
}
entity View {
    Camera2D camera {
        viewport: (320, 180),
        follow: "Hero",
        world_bounds: (-320, -90, 640, 180),
    },
    CanvasLayer hud { layout: "layouts/hud.layout.hor" },
}
entity Floor {
    position: (0, -80),
    size: (640, 20),
    layer: ground,
    Collider2D body { size: (640, 20) },
}
entity Ledge {
    position: (-60, -20),
    size: (60, 8),
    layer: ground,
    Collider2D body {
        size: (60, 8),
        one_way: true,
    },
}
entity Hero: prefabs.hero { position: (-100, -54) }
entity Coin: prefabs.coin { position: (-60, -54) }
entity Slime: prefabs.slime { position: (60, -62) }
```

```hor file=prefabs/hero.prefab.hor
prefab 2d
entity Hero {
    size: (16, 30),
    tags: [player],
    layer: actors,
    Text2D look {
        text: "@",
        size: 30,
        color: 0xffd24a,
    },
    CharacterBody2D body { size: (14, 30) },
    Hurtbox2D skin { size: (12, 26) },
    Hero hero {},
}
```

```hor file=prefabs/slime.prefab.hor
prefab 2d
entity Slime {
    size: (20, 14),
    layer: actors,
    Text2D look {
        text: "~",
        size: 30,
        color: 0x66dd77,
    },
    Hitbox2D bite {
        size: (20, 14),
        damage: 1,
        knockback: (160, 220),
    },
    Slime slime {},
}
```

```hor file=prefabs/coin.prefab.hor
prefab 2d
entity Coin {
    size: (12, 12),
    tags: [coin],
    Text2D look { text: "o" },
    Coin coin {},
}
```

```hor file=scripts/Hero.hor
namespace Burrow;

/// Walks with A and D, jumps with Space.
behaviour Hero(
    speed: f32 in 10 to 400 = 110,
    jump_speed: f32 in 10 to 900 = 330,
) for prefabs.hero {
    expects { body: CharacterBody2D }

    var coins: int = 0;
    var health: int in 0 to 3 = 3;
    var is_stunned: bool = false;

    on fixed_tick(dt) {
        if input.pressed(quit) { quit(); }
        if this.is_stunned { return; }
        let jumps = me.body.on_floor() && input.pressed(jump);
        me.body.velocity = vec2(input.axis(move_x) * this.speed, jumps ? this.jump_speed : me.body.velocity.y);
    }

    func on_hit(hit) {
        if this.is_stunned || this.health == 0 { return; }
        this.health = max(0, this.health - hit.damage);
        if this.health == 0 { change_scene(scenes.Main); }
        this.is_stunned = true;
        me.body.velocity = hit.knockback;
        await 500ms;
        this.is_stunned = false;
    }
}
```

```hor file=scripts/Slime.hor
namespace Burrow;

/// Goes to and fro, and rests at each end.
behaviour Slime(way: f32 = 40, one_way_time: duration = 2s) for prefabs.slime {
    on ready {
        let start = me.position;
        while true {
            await tween(me.position, to: start - vec2(this.way, 0), time: this.one_way_time, ease: linear);
            await 500ms;
            await tween(me.position, to: start, time: this.one_way_time, ease: linear);
            await 500ms;
        }
    }
}
```

```hor file=scripts/Coin.hor
namespace Burrow;

/// Goes to the hero who comes near.
behaviour Coin(reach: f32 = 16) for prefabs.coin {
    on fixed_tick(dt) {
        let hero = scene.Hero;
        if distance(hero.position, me.position) < this.reach {
            hero.hero.coins += 1;
            destroy(me);
        }
    }
}

@scene(scenes.Main)
test "the hero finds the coin and meets the slime" {
    input.press(move_x);
    await 1s;
    assert scene.Hero.hero.coins == 1;
    await 1s;
    assert scene.Hero.hero.health < 3;
}
```

```hor file=layouts/hud.layout.hor
layout
@preview { scene.Hero.hero.coins: 2, scene.Hero.hero.health: 3 }
stack hud {
    anchor: top_left,
    padding: 8,
    label coins { text: $"{scene.Hero.hero.coins} coins" },
    label health { text: $"{scene.Hero.hero.health} lives" },
}
```

## Prototyping rectangles and circles without art

There is no 2D prototype block, and a `Sprite2D` without `asset` draws nothing. Save this script beside the project folder as `shapes.hor` and run `hidl run ../shapes.hor` from inside the project to generate tintable white PNGs (`Sprite2D { asset: "assets/box.png", tint: 0xff5d5d }` or `dot.png` with `smooth: true`):

```hor run
/// Writes a white point and a white circle.
func main() {
    let box = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mP4DwABAQEAHLCMmQAAAABJRU5ErkJggg==";
    let dot = "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAQAAADZc7J/AAAAkUlEQVR42t2VwQ3AIAhF3YzN/mZsRkKbamJpqlXg1M/N6BMBoWgZGima0XjX+zKU9Sk+V5cA0JkwB5CKfknsg9bvHvjhOW4Q3fldkQXINkDuAKhH6ACvGgBuACqA3QCugIiKJ4EmmZEIXFH4BSAcxHAaEwopXMrhz5TwncMNJaGlhZtqQltPGCwJoy1luG6O9wNOJ+r3G2Uv/QAAAABJRU5ErkJggg==";
    fs.mkdir_all("assets");
    fs.write_bytes("assets/box.png", crypto.base64_decode(box));
    fs.write_bytes("assets/dot.png", crypto.base64_decode(dot));
}
```

## Physics, combat and queries

| Need | Component or call |
| --- | --- |
| Walls and floors | `Collider2D` (`one_way: true` for pass-through platforms, `sensor: true` for non-solid) |
| Walking characters | `CharacterBody2D` (script sets `velocity`, scene `gravity` applies; `on_floor()`, `on_wall()`) |
| Top-down movement | `CharacterBody2D { top_down: true }` with scene `gravity: (0, 0)` |
| Physics crates/balls | `RigidBody2D` with `box_size`, pushed via `apply_impulse(vec2(…))` |
| Damage | `Hitbox2D` triggers `func on_hit(hit)` (`damage`, `knockback`, `source`) on sibling of `Hurtbox2D` |
| Pickups | `distance(…)` check in `fixed_tick` (2D has no `on_contact`) |
| Rays and overlaps | `physics2d.raycast(from, direction, distance, layer)` and `physics2d.overlap(at, radius, layer)` |

- Implement arcade bouncing balls with explicit box arithmetic in `fixed_tick` because `RigidBody2D` does not emit contact callbacks to scripts.
- `me` does not expose `size` to scripts, so store needed dimensions in behaviour parameters or constants.
- Enable attack `Hitbox2D` components only during active frames (`me.blade.active = true; await 100ms; me.blade.active = false;`).
- Set `continuous: true` on small fast bodies to prevent tunneling through thin walls.

## Sprites, tilemaps, lighting and camera

- `Animator2D` drives the sibling `Sprite2D` (`me.motion.play("run")` is idempotent per tick, and `loop: false` fires `func on_finished(clip)`).
- Draw order uses `layer`, then `sorting_layer` and `order_in_layer`, and children do not inherit their parent's `layer` (`y_sort: true` sorts top-down entities by vertical position).
- Use `tiled: true` to repeat a sprite across `size` and `nine_slice_border` to preserve UI/frame corners.
- `Tilemap2D { asset: "assets/maps/cave.tmx", collision: true }` renders a Tiled map with wall colliders.
- Add one `RenderPipeline2D` to enable `Light2D` lighting (without it, everything renders unlit), and trigger `ParticleEmitter2D` bursts with `burst(20)`.
- Match `Camera2D` `viewport` aspect ratio to the window (typically 16:9) to avoid stretching, track root entities with `follow: "Hero"`, clamp via `world_bounds: (x, y, width, height)`, shake with `me.camera.shake(4, time: 200ms)`, and convert cursor coordinates with `me.camera.screen_to_world(input.pointer())`.
- Draw one-tick debug overlays with `debug.line(from, to)`, `debug.circle(at, radius)`, and `debug.text(at, value)`.
- References: [api-2d-components.md](api-2d-components.md), [api-2d-effects.md](api-2d-effects.md), [api-2d-scripts.md](api-2d-scripts.md).
