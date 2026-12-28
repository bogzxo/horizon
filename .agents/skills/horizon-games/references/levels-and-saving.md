# Levels, saving and connections

The examples belong to the game in [SKILL.md](../SKILL.md).

## From scene to scene

**A variable of a file belongs to the game, a variable of a behaviour to its scene.** Keep the score, settings and progress in a file.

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

- `change_scene(scenes.Tower)` takes effect at the end of the tick. All entities, tasks, sounds and the physics of the old scene end.
- Named values such as `door` go to the behaviour that is written `for scenes.Tower`. The checker knows them.
- `change_scene` to the current scene starts it again.
- `fade: 0s` cuts. Without `fade` there is a short transition.

## Saving

- **Only a game with a window keeps what it saves.** With `--headless-ticks`, `--render` and in a scene test each start is the first one. `load` after `save` in one
  test works, and so do rules that take the loaded value as a parameter.
- `save("name", value)` keeps numbers, text, `bool`, times, vectors, and lists, maps and structs of them. No entities and no objects of
  a class. `save("name", null)` removes it.
- `load("name")` returns the value or `null`. The type it goes to decides how it is read, so give it one: `let best: Best? = load("best");`.
  Data that doesn't fit the type is `null`. A field that the struct got later has its default.
- It is written after the tick, at most once a second, and always before the game ends. Save where something is reached and not only in
  `on quit`: a web page or a crash may give no time for it.
- The folder is named after `name` and `authors` of `project.hor`. Before you rename a published game, write the old folder down with
  `save_folder: "Coin Run (Ann Lee)"`.
- A scene test starts with nothing saved and leaves nothing behind.

## A server

A game reaches the network only through web sockets, and only with `uses: [net]` in `project.hor`:
`let socket = await ws.connect("wss://…");`, `socket.send(value)`, `await socket.receive()`. Messages arrive at the start of a tick.
Keep the socket in a variable of a file if it has to outlive the scene. The skill `hidl` describes `ws` and `json`. A game has no `fs`,
`http`, `process`, `env` or `time`.
