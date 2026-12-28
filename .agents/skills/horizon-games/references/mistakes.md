# Common mistakes in games

Those of the language itself are in `references/mistakes.md` of the skill `hidl`.

## Not reported by the check

| Written | What happens | Right |
| --- | --- | --- |
| `scene.Door.door.needed = 2;` in `on ready` of an entity above `Door` in the scene | V004 at run time: the behaviours below don't exist yet | `await 1fr;` first |
| `spawn(prefabs.ball, at: p); world.query(ball)` | The new entity isn't in the list | `await 1fr;` before the query. `spawn` returns nothing |
| `piece.kind == barrel`, a field of a struct or a component beside a bare case | Always false in a game | `piece.kind == Kind.barrel`, or `match` |
| `me.body.velocity = …` in `on ready` of a spawned body | The velocity is lost | `await 1fr;` first |
| `scene.B.fuse.light()` where `light` starts an `async func`, and then `destroy(me)` | The function belongs to the caller and ends with it | `light` sets a `bool`, and `once this.is_lit { this.burn(); }` in the `on fixed_tick` of `B` starts it |
| `scene.Hero` after `destroy(scene.Hero)` | V004 at run time | Keep `let hero = scene.Hero;` and ask `hero.enabled` |
| An `OmniLight3D` with `cast_shadows: true` inside a glowing sphere | The sphere shadows its own lamp, and it lights almost nothing | The light 20 cm below the bulb |
| `layer: world` only at the entity, rays with `layer: world` | A collider or a block without a `layer` of its own is on the first of the `layers` of `project.hor`, whatever its entity says | A `Collider3D` with its own `layer`, and `collision: false` for the block |
| `scene.Game.game.mood: calm` in `@preview` of a layout | The output names `calm` as unknown when the game runs, and the layout is missing | Leave values of an enum out of `@preview` |
| `@design` above a `style` in a layout | It has no effect | `style` first, then `@design` and `@preview`, then the part |
| `Sprite2D` without `asset` | Nothing is drawn | An `asset`, or draw boxes and discs as in [game-2d.md](game-2d.md) |
| `save("score", 3)` in a run without a window | Nothing is kept | Test the values, not the file |
| `await` in `on fixed_tick` | The rest of this tick is done later, after other things have moved | An `async func`, and a `bool` that says it runs |

## Reported by the check

| Written | Message | Right |
| --- | --- | --- |
| `on update(dt)`, `on _process(dt)` | P004 | `on fixed_tick(dt)` for movement, `on tick(dt)` for what follows it |
| `on contact(other) { … }` | P004 | `func on_contact(contact) { … }` |
| `input.is_action_pressed("jump")`, `input.pressed("jump")` | T019, P007 | `input.held(jump)` while it is down, `input.pressed(jump)` in the tick it goes down |
| `me.get_component(Camera3D).fov` | R001 | `me.camera.fov`, by the name it has in the scene |
| `me.destroy()` | T019 | `destroy(me)` |
| `spawn("Ball", …)`, `change_scene("Main")` | T010 | `spawn(prefabs.ball, …)`, `change_scene(scenes.Main)` |
| `me.forward` | T019 | `me.transform.forward` |
| `me.rotation.y = 90deg`, `me.rotation = quat.from_euler(…)` | T010 | `me.rotation.y = 90`, `rotation` is three numbers in degrees |
| `scene.Game.game.mood == calm` in a script | T010 | `scene.Game.game.mood == Mood.calm` |
| `try await reached(goal) within 5s;` | P003 | `try await reached(goal) within 5s else null;` |
| `input` or `scene` in a function outside of a behaviour or a scene test | R001 | Pass the entity or the value |
| `PrototypeBlock3D { … }`, `Door {}` in a scene | P004 | `PrototypeBlock3D block { … }`, `Door door {}` |
| `PrototypeBlock3D block { color: 0xff0000 }` | T003 | `Material3D paint { base_color: 0xff0000 }` beside it |
| `world.all(Hero)` with a behaviour | T019 | `scene.Hero`, or a tag and `world.query(player)` |
| `func level(): Scene` | R001, a scene has no type to write | `let levels = [scenes.One, scenes.Two];` |
| `for i in 0..3 { … }` in a layout | T011 | `for i in [0, 1, 2] { … }` |
| An action with the name of a word of the language, such as `throw` | P003 where it is used | Another name, `fire` |
| `hero.Pivot.Eye.position` with a parameter `hero: Entity` | T019, only the entity right below is known | Pass `scene.Hero.Pivot.Eye` |
| `size: 2` of a block, `mass: 2kg` | T010, L002 | `size: (2, 2, 2)`, `mass: 2` |
| Two parts at the top of a layout | P004 | One `group` with `fill: both` around them |
