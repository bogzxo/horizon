# Levels, saving and connections

The examples belong to the game in [SKILL.md](../SKILL.md).

## Scene transitions and cross-scene state

**File-level `var` persists across scenes; behaviour `var` resets with its scene.** Store score, settings, and progress at file level.

```hor file=scripts/Progress.hor
namespace Coins;

struct Progress {
    level: int = 0,
    coins: int = 0,
    best_time: duration? = null,
}

let levels = [scenes.Main, scenes.Tower];

/// Loaded when the game starts, kept from scene to scene.
public var progress: Progress = load("progress") ?? Progress {};

/// Saves and goes to the next level, or back to the first one after the last.
public func level_done(coins: int) {
    let next = progress.level + 1;
    progress = progress with { level: next < levels.length ? next : 0, coins: progress.coins + coins };
    save("progress", progress);
    change_scene(levels[progress.level], fade: 500ms);
}

test "a new game has nothing" {
    assert Progress {}.coins == 0;
}
```

```hor file=scenes/Tower.scene.hor
scene 3d
entity Tower {
    Camera3D camera {},
    Tower tower {},
}
```

```hor file=scripts/Tower.hor
namespace Coins;

/// `door` comes along with `change_scene(scenes.Tower, door: "roof")`.
behaviour Tower(door: text = "gate") for scenes.Tower {
    on ready { println($"in by the {this.door}"); }
}
```

- `change_scene(scenes.Tower)` takes effect at tick end, destroying all entities, tasks, sounds, and physics state of the current scene.
- Named parameters such as `door: "roof"` pass to the behaviour declared `for scenes.Tower` and are type-checked.
- Calling `change_scene` with the active scene reloads it, `fade: 0s` cuts immediately, and omitting `fade` uses a short transition.

## Saving

- **Persistence works in windowed runs only:** `--headless-ticks`, `--render`, and `@scene` tests start with empty storage and discard saves on exit (within one test, `load` reads what `save` wrote).
- `save("name", value)` accepts numbers, `text`, `bool`, durations, vectors, and lists/maps/structs of them—never entities or class instances (`save("name", null)` deletes a key).
- Annotate `load("name")` with a target type (`let best: Best? = load("best");`): incompatible data yields `null`, and newly added struct fields use defaults.
- Saves flush after the tick at most once per second and on exit, so save at milestones rather than relying on `on quit` (crashes or closing a browser tab skip `on quit`).
- **Rename warning:** save folders derive from `name` and `authors` in `project.hor`, so before renaming a published game set `save_folder: "Coin Run (Ann Lee)"` to keep player saves.

## Networking

- Games support WebSockets only when `uses: [net]` is declared in `project.hor`: `let socket = await ws.connect("wss://…");`, `socket.send(value)`, `await socket.receive()`.
- Incoming messages deliver at tick start, and storing the socket in a file-level `var` keeps it alive across scene transitions (see `hidl` skill for `ws` and `json`).
- Games do not have access to `fs`, `http`, `process`, `env`, or `time`.
