# 2D games

The project on this page is complete by itself: a platformer with a hero, a slime and a coin. `Text2D` stands in for images here, and floors aren't drawn.
With an image it is `Sprite2D look { asset: "assets/sprites/hero.png" }`, drawn as large as the `size` of the entity.

One unit is one pixel, x goes right, y goes up. `position` is a `vec2` and the middle of the entity unless `origin` says otherwise.
`rotation` is one angle, `90deg`, counter-clockwise.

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

## Blocks and circles without images

There is no block for 2D. A `Sprite2D` without an `asset` shows nothing. Save this as `shapes.hor` beside the folder of the project and run it once from inside: `hidl run ../shapes.hor`.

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

Then a brick is an entity with `size: (36, 10)` and `Sprite2D look { asset: "assets/box.png", tint: 0xff5d5d }`, a ball one with `dot.png` and `smooth: true`.

## What moves and what touches

| For | Component |
| --- | --- |
| Walls and floors | `Collider2D`. `one_way: true` lets a jump through from below. `sensor: true` stops nothing |
| Hero and enemies that walk | `CharacterBody2D`: a script sets `velocity`, the `gravity` of the scene pulls it. `on_floor()`, `on_wall()` |
| A game seen from above | `top_down: true` at the body, and `gravity: (0, 0)` in the scene |
| Crates, balls | `RigidBody2D` with `box_size`, pushed with `apply_impulse(vec2(…))` |
| Damage | `Hitbox2D` hurts a `Hurtbox2D`. The behaviour beside the `Hurtbox2D` gets `func on_hit(hit)` with `damage`, `knockback`, `source` |
| Something to pick up | `distance(…)` in `fixed_tick`, as above. There is no `on_contact` in 2D |
| A shot, a line of sight | `physics2d.raycast(from, direction, distance, layer)`, `physics2d.overlap(at, radius, layer)` |

- A ball that bounces and breaks things is quickest as arithmetic in `fixed_tick`: move, compare boxes, turn the direction round. The physics tells no script what a
  `RigidBody2D` met.
- `me` has no `size` in a script. Keep a size that the script needs as a parameter of the behaviour or a `const`.
- Arm a `Hitbox2D` only for the blow: `me.blade.active = true; await 100ms; me.blade.active = false;`.
- A small fast body needs `continuous: true`, or it passes through a thin wall.

## Images, maps and light

- `Animator2D` beside a `Sprite2D` plays the animations of an Aseprite file or a sheet: `me.motion.play("run")`. The clip that plays already goes
  on, so it can be called in every tick. `loop: false` calls `func on_finished(clip)` at the end.
- `sorting_layer` and `order_in_layer` decide what is in front, after the `layer` of the entity. A child doesn't take over the `layer` of its
  parent, so an eye on a hero with `layer: actors` needs it too. `y_sort: true` puts what stands lower in front, for a view from above.
- `tiled: true` repeats an image over the `size` instead of stretching it. `nine_slice_border` keeps corners.
- `Tilemap2D { asset: "assets/maps/cave.tmx", collision: true }` shows a map from Tiled, and its tiles are walls.
- Light needs one `RenderPipeline2D` in the scene, then `Light2D` is a lamp. Without a `RenderPipeline2D` everything is evenly bright.
- `ParticleEmitter2D` has `burst(20)`.

## Camera

`viewport` is how much of the world is seen. A window of another shape stretches it, so give it the shape of the window, 16:9 as a rule. `follow: "Hero"` goes after an entity at the top of the scene, `world_bounds` is
x, y, width and height of the part it never leaves. `me.camera.shake(4, time: 200ms)` shakes it.
`me.camera.screen_to_world(input.pointer())` is where the mouse points.

`debug.line(from, to)`, `debug.circle(at, radius)` and `debug.text(at, value)` draw for one tick while you work on the game.

All fields: [api-2d-components.md](api-2d-components.md), [api-2d-effects.md](api-2d-effects.md). Scripts: [api-2d-scripts.md](api-2d-scripts.md).
