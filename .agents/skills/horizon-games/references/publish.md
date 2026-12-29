# Publishing

Games are published through **Publish...** above the Hex viewport for Windows, macOS, Linux, or browser (there is no CLI game publisher—`hidl build` is for non-scene programs). Prepare the project and ask the user to run **Publish...**.

## Pre-publish checklist

1. `hidl check .` passes with zero warnings and `hidl test .` passes with zero failures or skips.
2. `name`, `version`, and `authors` are set in `project.hor`—save folders derive from `name` and `authors`, so set `save_folder` to the old folder name before renaming a published game.
3. `entry_scene` points to the menu or first level, not a test scene.
4. Debug `println` calls are removed and cheats are gated behind `@if(config.cheats)`.
5. The game provides a quit path (`if input.pressed(quit) { quit(); }` or a menu button).

```hor file=project.hor
project {
    name: "Night Shift",
    namespace: NightShift,
    version: 1.0.0,
    authors: "Ann Lee",
    typing: strict,
    entry_scene: "scenes/Main.scene.hor",
    layers: [world, actors],
    tags: [player],
    keep: ["assets/extra/credits.txt"],
    options: { cheats: false },
    run: { options: { cheats: true } },
}
```

```hor file=scenes/Main.scene.hor
scene 3d
entity Night {
    Camera3D camera {},
    Night night {},
}
```

```hor file=scripts/Night.hor
namespace NightShift;

behaviour Night {
    var lives: int = 3;

    on fixed_tick(dt) {
        if input.pressed(quit) { quit(); }
        @if(config.cheats) this.cheat();
    }

    @if(config.cheats) func cheat() {
        if input.pressed(render_toggle) { this.lives = 99; }
    }
}
```

- `run` overrides apply during development and `build` overrides apply when publishing.
- `@if(…)` strips disabled code completely (`profile.debug` is `false` in published builds, and `target.os` is `"windows"`, `"macos"`, `"linux"`, or `"web"`).
- List dynamically constructed asset paths under `keep` in `project.hor` (statically referenced assets bundle automatically).
- Published games strip tests, guarded `requires ... when ...`, `ensures`, non-deserialization `invariant`, and non-narrowing `assert` (keeping only narrowing `assert` and unguarded `requires` for `!= null`/`== null`/`is`/`in`, plus deserialization invariants), so validate player or file input with `if`.

## Post-publish checklist

- Play through the published build end to end and check `%LOCALAPPDATA%\Horizon\logs` on Windows because script errors log file and line without crashing the game.
- Distribute the entire output folder, placing third-party model licenses beside each model as `name.license.txt` so they ship alongside it.
- **Browser target:** requires WebGPU, HTTPS, and an HTTP server, and `thread func` / `par map` run synchronously on the main thread there (same results, but blocking).
