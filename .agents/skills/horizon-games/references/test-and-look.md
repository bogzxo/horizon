# Tests, screenshots and finding errors

The examples belong to the game in [SKILL.md](../SKILL.md).

## Four-step verification

| Command | Checks | Requires |
| --- | --- | --- |
| `hidl check .` | Names, types, fields, asset paths, range bounds | Nothing |
| `hidl test .` | Pure logic tests and `@scene` integration tests | `horizon-player` beside `hidl` or on `PATH` (otherwise `@scene` tests skip) |
| `hidl run . -- --headless-ticks 600` | Runtime script errors and `println` output | Same |
| `horizon-player --project . --render shots …` | Camera framing, lighting, scale, HUD layout | GPU |

Run all four—passing static checks and tests can still render a black screen.

## Unit and `@scene` tests

Keep game rules in pure functions for instant unit tests, and use `@scene` tests to drive scenes headlessly:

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

- `@scene` tests start on tick 1 after all `on ready` hooks run, with `scene`, `world`, `prefabs`, and `input` in scope (no `me`).
- Test-only helpers `input.press(jump)`, `input.release(jump)`, and `input.press(move_x, -1)` hold actions/axes until released.
- `await 1s` advances virtual game time in milliseconds, RNG is deterministic per run, and storage starts empty and resets after the test.
- Wait a tick or two before asserting contacts, `spawn`, or `destroy`, check `entity.enabled` on variables holding destructible entities, and compare positions with tolerances.
- A scene test fails on a false `assert`, any runtime script error, exceeding `limit` (default `60s`), or a `change_scene` call before completion.
- **3D preload rule:** include a `Camera3D` in the tested scene so models, ragdolls, and fracture chunks load before the test begins.
- `Breakable3D` chunks build asynchronously, so loop until broken (`while wall.breaks.broken == 0 { wall.breaks.shatter(); await 1s; }` with `limit: 3600s` on busy hosts).
- `input.pointer()` stays centered in tests, so pass target points explicitly to aiming functions.
- Test multi-scene flows by running a temporary copy with a driver behaviour and `--headless-ticks 2000`, test restarts via in-place state reset, and teleport the player to the test area rather than walking for a minute.
- Filter tests with `hidl test . --only coins`.

## Headless screenshots

```sh
horizon-player --project . --render shots --frames 1 --after 2s --size 1280x720
```

Writes `shots/frame_00000.png` and `shots/sound.wav` with no window (first 3D launch takes ~30 s; `--frames 60 --fps 30` captures 2 s of audio and video).

- Use `--scene scenes/Cave.scene.hor` for non-entry scenes, `--from StartNorth` to place the `player`-tagged entity at that marker, and `--frames 60 --fps 10` (`--fps` from `5` to `1000`) to inspect motion.
- Add dedicated staging scenes (`scenes/Look.scene.hor`) with a light, camera, and optional `on ready` state-setup behaviour to inspect mid/late-game states.
- Pick `--after` long enough for animations or effects to appear on screen.
- Call `horizon-player` directly for `--render`, which rejects `--headless-ticks` and `--watch` (added automatically by `hidl run`).

| Rendered issue | Likely cause |
| --- | --- |
| Black image | Missing light or `Camera3D`, or camera inside a block/facing away (cameras look along `-Z`) |
| Sky only | Camera pitched too high (look-down views need negative X `rotation`) |
| Missing entity | Model still loading, `enabled: false`, below floor, or wrong `asset` |
| Hero gone | Fell through floor due to missing collider or mismatched collider layers |
| Missing HUD | `CanvasLayer` absent or disabled, or layout error printed to stdout/stderr |

## Runtime debugging

- `println($"{me.position} {this.mood}")` prints in both `--headless-ticks` and `hidl test`.
- Script errors print file and line without aborting the game, so always inspect command output.
- Verify simulation determinism with `--headless-ticks 3600 --repeat play.txt` (first run records input/state, second run flags any divergence).
- Visualize positions with `debug.line`, `debug.circle`, and `debug.text` in 2D, or non-colliding `PrototypeBlock3D` markers in 3D.
