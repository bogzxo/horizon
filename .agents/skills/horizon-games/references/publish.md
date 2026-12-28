# Publishing

**Publish...** in Hex, above the viewport, makes a folder with the finished game for Windows, macOS, Linux or a browser. There is no command for it: `hidl build` is
for programs without scenes. Prepare the project, then ask the person to press the button.

## Before

1. `hidl check .` without a warning, `hidl test .` without a failed or skipped test.
2. `name`, `version` and `authors` in `project.hor`. The folder of saved games is named after `name` and `authors`. To change the name later without losing
   what players saved, set `save_folder` to the old folder name.
3. `entry_scene` is the menu or the first level, not the scene you tested last.
4. `println` that nobody needs is gone, and cheats are left out of the build, as below.
5. The scene has a way to quit: `if input.pressed(quit) { quit(); }` or a button.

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

- `run` counts while you work on the game, `build` in the published one. `@if(…)` leaves a statement or a declaration out completely.
  `profile.debug` is true only while you work on it, `target.os` is `"windows"`, `"macos"`, `"linux"` or `"web"`.
- `keep` names files that a script loads by a name it puts together. Everything that a scene, prefab, layout or script names as a whole is taken along by itself.
- Tests, `assert`, `requires`, `ensures` and `invariant` aren't in a published game. Handle what a player or a file can do with `if`.

## After

- Start the published game once and play it to the end. An error in a script doesn't end it: the error stands with its file and line in
  `%LOCALAPPDATA%\Horizon\logs` on Windows.
- Give away the whole folder, not only the program in it. Licenses of models belong beside the model as `name.license.txt`, and go along.
- **Browser:** needs WebGPU, an address with `https://` and a web server. `thread func` and `par map` give the same results there, but block the
  game while they work.
