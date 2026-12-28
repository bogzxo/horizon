# Input, HUD and menus

The examples belong to the game in [SKILL.md](../SKILL.md).

## Actions

Scripts ask for actions, not for keys. The engine has keys and gamepad buttons for `move_x`, `move_y`, `look_x`, `look_y`, `jump`, `run`, `sprint`,
`crouch`, `dash`, `fire`, `attack`, `interact`, `quit` and more ([list](api-actions.md)). In 2D `jump` is also W, Up, Z and K. Others stand in `project.hor`, and
what stands there replaces all keys that the engine has for this action:

```hor file=project.hor
project {
    name: "Coins",
    namespace: Coins,
    version: 0.1.0,
    typing: checked,
    entry_scene: "scenes/Menu.scene.hor",
    layers: [world, actors],
    tags: [player, coin],
    actions: {
        pause: [Escape, Pad.Start],
        zoom: { minus: [Q], plus: [E] },
    },
}
```

| Call | Result |
| --- | --- |
| `input.pressed(jump)` | True in the one tick in which it went down |
| `input.held(sprint)` | True while it is down |
| `input.axis(move_x)` | -1 to 1. A gamepad stick gives values between |
| `input.pointer()` | Mouse in the viewport: `(0, 0)` is the middle, 1 up is the upper edge |
| `input.capture_mouse(true)` | 3D: hides the pointer, `look_x` and `look_y` turn the camera |
| `input.rumble(0.5, time: 200ms)` | Shakes the gamepad |

`E` can be `interact` and `zoom` at once. Then both are pressed.

## A menu

A layout shows values of the scene and names what was pressed. `on_pressed` and `on_changed` of every behaviour in the scene get that name.
`menu: true` at the `CanvasLayer` gives arrows, Enter, Space and the gamepad to the menu while it is visible, and chooses its first button.

```hor file=layouts/menu.layout.hor
layout
@preview { scene.Menu.menu.volume: 0.8, scene.Menu.menu.jump_key: "Space" }
stack menu {
    anchor: center,
    spacing: 12,
    label title {
        text: "Coins",
        bold,
        text_scale: 2,
    },
    button play {
        label: "Play",
        on_pressed: "play",
        primary,
    },
    slider volume {
        value: scene.Menu.menu.volume,
        min: 0,
        max: 1,
        step: 0.1,
        on_changed: "volume",
    },
    button jump_key { label: $"Jump: {scene.Menu.menu.jump_key}", on_pressed: "jump_key" },
    button leave { label: "Quit", on_pressed: "leave" },
}
```

```hor file=scenes/Menu.scene.hor
scene 3d
entity Menu {
    Camera3D camera {},
    CanvasLayer page {
        layout: "layouts/menu.layout.hor",
        menu: true,
    },
    Menu menu {},
}
```

```hor file=scripts/Menu.hor
namespace Coins;

struct Settings {
    volume: f32 in 0 to 1 = 0.8,
    jump_key: text? = null,
}

public var settings: Settings = load("settings") ?? Settings {};

/// Main menu with the volume and the key for jumping.
behaviour Menu for scenes.Menu {
    var volume: f32 = 0;
    var jump_key: text = "";

    on ready {
        this.volume = settings.volume;
        if settings.jump_key != null { input.rebind(jump, settings.jump_key); }
        this.show_key();
    }

    func on_pressed(name) {
        match name {
            "play" => change_scene(scenes.Main),
            "jump_key" => this.ask_key(),
            "leave" => quit(),
            _ => {},
        }
    }

    func on_changed(name, value) {
        if name != "volume" { return; }
        this.volume = value as f32;
        settings = settings with { volume: this.volume };
        save("settings", settings);
    }

    async func ask_key() {
        this.jump_key = "press a key";
        let button = await input.next_button();
        if button != null {
            input.rebind(jump, button);
            settings = settings with { jump_key: button };
            save("settings", settings);
        }
        this.show_key();
    }

    func show_key() { this.jump_key = core.text.join(input.buttons_of(jump), ", "); }
}
```

- `input.next_button()` gives `null` when the player pressed Escape.
- `input.reset(jump)` gives an action the keys of the project back.
- A click on a button or a key that did something in a layout doesn't reach the actions.

## Layouts

```hor file=layouts/status.layout.hor
layout
style warning { color: 0xff6b5e, bold }
@preview { scene.Hero.hero.coins: 0 }
stack status {
    anchor: bottom_left,
    direction: horizontal,
    padding: 12,
    spacing: 8,
    label coins {
        text: $"{scene.Hero.hero.coins} coins",
        if scene.Hero.hero.coins == 0 { ...warning },
    },
    progress_bar goal { progress: clamp(scene.Hero.hero.coins / 10.0, 0, 1), size: (160, 12) },
}
```

- A file holds one part, so put a HUD of several into one `group` with `fill: both`. A menu over it is a layout of its own.
- Every value follows the game by itself. No script sets text in a layout.
- A layout reads fields. It calls no function of a script and reads no member with `=>`. Keep what it shows in a `var`, or calculate it in the layout.
- `anchor` puts a part at the parent's `center`, `top_left`, `bottom` and so on. `stack` is a column, or a row with `direction: horizontal`.
- `if condition { … } else { … }` holds values or parts, `for i in [0, 1, 2] { … }` repeats a part, `...name` puts in a `style`.
- `include hp { file: "hp.layout.hor" }` uses another layout, with a path from this file.
- `@design { size: (1600, 900), fit: contain }` scales the whole layout with the window. Without it a part keeps its size in points.
- A row of lives: `for i in [0, 1, 2] { symbol life { icon: "circle-filled", size: (24, 24), color: i < scene.Hero.hero.lives ? 0xffffff : 0x5a6068 } }`.
- A color with eight digits ends with its opacity, `0x14181ecc`.
- `text_scale: 1.5` is a heading, `2` a title. Without it a text has the size of the skin.
- `@preview` holds numbers, texts and `bool` values for the editor. The game ignores them. A value of an enum there breaks the layout.
- To show one part only at times, write `visible: scene.Menu.menu.is_open`. To switch the whole layer: `me.page.visible = false`.

All parts: [api-layouts.md](api-layouts.md), more of them in [api-layouts-more.md](api-layouts-more.md).
