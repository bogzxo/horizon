# Tests, screenshots and finding errors

The examples belong to the game in [SKILL.md](../SKILL.md).

## Which check finds what

| Command | Finds | Needs |
| --- | --- | --- |
| `hidl check .` | Wrong names, types, fields, files, values outside a range | Nothing |
| `hidl test .` | Wrong rules and a game that doesn't go as it should | `horizon-player` beside `hidl` or in the `PATH`. Without it scene tests are skipped, and the output says so |
| `hidl run . -- --headless-ticks 600` | Errors of scripts at run time, output of `println` | The same |
| `horizon-player --project . --render shots …` | What nobody can see in the text: camera, light, sizes, overlapping HUD | A GPU |

Use all four. A game that passes the first two can still show a black screen.

## Tests

Put rules into functions that take only values, and test them without a scene. A test with `@scene` plays a scene like a player:

```hor file=scripts/Tests.hor
namespace Coins;

func score(coins: int, seconds: f32): int => max(0, coins * 100 - round(seconds) as int);

test "time costs points" {
    assert score(2, 30) == 170;
    assert score(0, 30) == 0;
}

@scene(scenes.Main)
test "a jump leaves the floor and comes back" {
    let hero = scene.Hero;
    await 200ms;
    let floor = hero.position.y;
    input.press(jump);
    await 200ms;
    input.release(jump);
    assert hero.position.y > floor + 0.5;
    await 1s;
    assert abs(hero.position.y - floor) < 0.05;
}

@scene(scenes.Main, limit: 20s)
test "both coins are there at the start" {
    assert world.query(coin).length == 2;
    let hero = scene.Hero;
    hero.position = vec3(3, 0.1, -4);
    await 200ms;
    assert hero.hero.coins == 5;
}
```

- The test starts in the first tick, after `on ready` of all entities. It knows `scene`, `world`, `prefabs`, `input`, but no `me`.
- `input.press(jump)` holds an action until `input.release(jump)`. `input.press(move_x, -1)` sets an axis. Both work only in a test.
- `await 1s` is game time and takes a few milliseconds. The random numbers are the same in each run. `load` finds nothing, `save` is undone.
- Wait for something to happen before you `assert` it: contacts, spawned entities and `destroy` need a tick or two.
- Keep an entity in a variable if it may be destroyed, and ask `one.enabled`.
- Positions aren't exact. Compare with a tolerance.
- A test fails on a false `assert`, an error in any script of the scene, after its `limit` (60 s), and when the scene changes before its end.
- **The scene needs a `Camera3D` for models, ragdolls and chunks to be loaded before the test starts.**
- The chunks of a `Breakable3D` are made beside the game, and until then a blow breaks nothing. Repeat it:
  `while wall.breaks.broken == 0 { wall.breaks.shatter(); await 1s; }`, with `limit: 3600s` for a busy computer.
- `input.pointer()` is the middle of the view in a test. Give a function that aims the point as a parameter.
- To follow a game through several scenes, copy the project, add a behaviour that calls `on_pressed` and prints with `println`, and run it with
  `--headless-ticks 2000`.
- To test a restart, let it reset the state in place. `change_scene` ends the test.
- Move the player to the place of interest instead of walking there for a minute.
- `hidl test . --only coins` runs the tests with this word in their name.

## Screenshots

```sh
horizon-player --project . --render shots --frames 1 --after 2s --size 1280x720
```

writes `shots/frame_00000.png` and the sound as `shots/sound.wav`. No window opens. With `--frames 1` the sound has the
length of one frame, `--frames 60 --fps 30` gives two seconds. The first start of a 3D game takes about half a minute.

- `--scene scenes/Cave.scene.hor` renders another scene, `--from StartNorth` lets the entity with the tag `player` start at that entity.
- `--frames 60 --fps 10` makes a series. `--fps` goes from 5 to 1000. Look at a few of them to judge a movement.
- To look from another place, add a scene for it: `scenes/Look.scene.hor` with the prefabs in question, a light and a camera.
- To see the middle or the end of a game, add such a scene with one more entity, whose behaviour sets the state in `on ready`: `scene.Game.game.points = 990;`.
- An animation or an effect needs its time: choose `--after` so that it is on screen.
- With `--render` the options `--headless-ticks` and `--watch` aren't allowed. `hidl run` adds `--watch`, so call `horizon-player` itself.

What to check in an image: Is the subject in view and lit? Do feet touch the floor? Is something cut by a wall? Is text readable at this size?

| Image | Usual cause |
| --- | --- |
| Black | No light, no `Camera3D`, or the camera is inside a block or looks away. It looks along its -Z |
| Only the sky | The camera looks too high. For a view from above it needs a negative first number in `rotation` |
| An entity is missing | Model still loading, `enabled: false`, below the floor, or the `asset` is wrong |
| The hero is gone | It fell: no collider below it, or the layers of the colliders don't meet |
| No HUD | The `CanvasLayer` isn't in this scene, or its entity is off. Read the output: a wrong line in a layout is reported there |

## Finding an error

- `println($"{me.position} {this.mood}")` appears in the output of `--headless-ticks` and of a test.
- An error of a script names file and line. The game goes on without that call, so read the output of a run even if the game seems to work.
- `--headless-ticks 3600 --repeat play.txt` lets a made-up player press keys for a minute. The first run writes the file, the second one compares,
  and a difference means that the game doesn't repeat itself.
- `debug.line`, `debug.circle` and `debug.text` draw over a 2D game. In 3D spawn a small `PrototypeBlock3D` with `collision: false`.
