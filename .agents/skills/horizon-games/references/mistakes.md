# Common mistakes in games

For language-level diagnostics see `references/mistakes.md` in the `hidl` skill.

## Silent or runtime traps

| Written | Effect | Fix |
| --- | --- | --- |
| `scene.Door.door.needed = 2;` in `on ready` above `Door` | Runtime `V004` (later behaviours not ready yet) | `await 1fr;` first |
| `spawn(prefabs.ball, at: p); world.query(ball)` | Spawned entity missing from query | `await 1fr;` before querying (`spawn` returns nothing) |
| `me.body.velocity = …` in `on ready` of spawned body | Initial velocity dropped | `await 1fr;` first |
| `scene.B.fuse.light()` starts `async func`, then `destroy(me)` | Task belongs to caller and cancels on `destroy` | Set a `bool` on `B` and trigger `once this.is_lit { this.burn(); }` in `B`'s `fixed_tick` |
| `scene.Hero.hero.coins` after `destroy(scene.Hero)` | Runtime null error (`scene.Hero` is `null`) | `scene.Hero?.hero.coins ?? 0` or `if scene.Hero != null` |
| Shadow-casting `OmniLight3D` inside a glowing sphere | Sphere shadows its own lamp | Place light `20 cm` below the bulb |
| `layer: world` on entity only, raycasting `layer: world` | Unlayered collider/block uses first `layers` entry in `project.hor` | Give `Collider3D` an explicit `layer` and set `collision: false` on `PrototypeBlock3D` |
| `save("score", 3)` in headless or `@scene` run | Nothing persisted to disk | Test saved values in memory, not persistence |
| `await` inside `on fixed_tick` | Resumes on a later tick after physics moved | Start an `async func` guarded by a `bool` or `Task?` |

## Compile-time diagnostics

| Written | Code | Fix |
| --- | --- | --- |
| `on update(dt)`, `on _process(dt)` | P004 | `on fixed_tick(dt)` (movement) or `on tick(dt)` (follow) |
| `on contact(other) { … }` | P004 | `func on_contact(contact) { … }` |
| `input.is_action_pressed("jump")`, `input.pressed("jump")` | T019, P007 | `input.held(jump)` (held) or `input.pressed(jump)` (edge) |
| `me.get_component(Camera3D).fov` | R001 | `me.camera.fov` (component instance name) |
| `me.destroy()` | T019 | `destroy(me)` |
| `spawn("Ball", …)`, `change_scene("Main")` | T010 | `spawn(prefabs.ball, …)`, `change_scene(scenes.Main)` |
| `me.forward` | T019 | `me.transform.forward` |
| `me.rotation.y = 90deg`, `me.rotation = quat.from_euler(…)` | T010 | `me.rotation.y = 90` (3D `rotation` is plain-degree `vec3`) |
| `scene.Game.game.mood == calm` | T010 | `scene.Game.game.mood == Mood.calm` |
| `try await reached(goal) within 5s;` | P003 | `try await reached(goal) within 5s else null;` |
| `input` or `scene` outside behaviour or `@scene` test | R001 | Pass the entity or value as a parameter |
| `PrototypeBlock3D { … }`, `Door {}` in scene | P004 | Name every component (`PrototypeBlock3D block { … }`, `Door door {}`) |
| `PrototypeBlock3D block { color: 0xff0000 }` | T003 | Add sibling `Material3D paint { base_color: 0xff0000 }` |
| `world.all(Hero)` with a behaviour | T019 | `scene.Hero`, or tag + `world.query(player)` |
| `func level(): Scene` | R001 | Store scene refs in a list (`let levels = [scenes.One, scenes.Two];`) |
| `for i in 0..3 { … }` in layout | T011 | `for i in [0, 1, 2] { … }` |
| Action named after a keyword such as `throw` | R001 | Choose a non-keyword name such as `fire` |
| `Sprite2D` without `asset` | W020 | Set `asset`, or generate `box.png`/`dot.png` ([game-2d.md](game-2d.md)) |
| `scene.Game.game.mood: calm` in `@preview` | T011 | Quote enum cases in `@preview` (`"calm"`) |
| `button play { ...warm }` where `warm` sets `color` | T011 | Only spread style fields valid on `button` |
| `hero.Pivot.Eye.position` on `hero: Entity` parameter | T019 | Pass `scene.Hero.Pivot.Eye` directly (only direct children known on `Entity`) |
| `size: 2` on block, `mass: 2kg` | T010, L002 | `size: (2, 2, 2)`, `mass: 2` |
| Two root elements in one layout | P004 | Wrap in one `group` with `fill: both` |
