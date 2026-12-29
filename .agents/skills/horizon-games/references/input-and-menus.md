# Input, HUD and menus

The examples belong to the game in [SKILL.md](../SKILL.md).

## Actions

Query named actions rather than raw keys—built-in actions include `move_x`, `move_y`, `look_x`, `look_y`, `jump` (also `W`/`Up`/`Z`/`K` in 2D), `run`, `sprint`, `crouch`, `dash`, `fire`, `attack`, `interact`, and `quit` ([full list](api-actions.md)). Defining an action in `project.hor` replaces all of its default bindings:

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

| Call | Behavior |
| --- | --- |
| `input.pressed(jump)` | `true` on the single tick the action goes down |
| `input.held(sprint)` | `true` while held down |
| `input.axis(move_x)` | `-1` to `1` (analog on gamepad sticks) |
| `input.pointer()` | Viewport mouse coords: `(0, 0)` center, `+1` top edge |
| `input.capture_mouse(true)` | 3D mouse lock for `look_x`/`look_y` |
| `input.rumble(0.5, time: 200ms)` | Gamepad vibration |

- Two actions sharing a key (such as `E` for `interact` and `zoom`) both trigger when pressed.

## Menus and rebinding

`on_pressed` and `on_changed` fire on every behaviour in the scene with the widget's event string. Setting `menu: true` on a `CanvasLayer` routes arrows, Enter, Space, and gamepad navigation to the menu while visible and focuses its first button.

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

- `await input.next_button()` returns the next key or `Mouse.Left`, or `null` if cancelled with `Escape`.
- `input.rebind(jump, button)` lasts until exit, preserves gamepad bindings, and steals the key from any other action (check `button in input.buttons_of(move_x, minus)` to guard essential keys).
- Pass `volume: settings.volume` to `play_sound` (there is no bus-level volume setter).
- Restore default project bindings with `input.reset(jump)`.
- Button clicks and keys consumed by a layout do not pass through to game actions.

## Pausing

Horizon has no global pause call—maintain a shared `is_paused` flag and check it in moving behaviours:

```hor file=layouts/pause.layout.hor
layout
@design { size: (960, 540), fit: contain }
panel shade {
    fill: both,
    color: 0x0b0e15c0,
    stack choices {
        anchor: center,
        spacing: 12,
        button resume { label: "Resume", on_pressed: "resume", primary, size: (240, 40) },
        button to_menu { label: "Menu", on_pressed: "to_menu", size: (240, 40) },
    },
}
```

```hor file=prefabs/pause.prefab.hor
prefab 3d
entity Pause {
    CanvasLayer page {
        layout: "layouts/pause.layout.hor",
        menu: true,
        order: 10,
    },
    Pause pause {},
}
```

```hor file=scripts/Pause.hor
namespace Coins;

/// Everything that moves by itself asks for it.
public var is_paused: bool = false;

/// The menu over a level. The action `pause` opens and closes it.
behaviour Pause for prefabs.pause {
    on ready { this.show(false); }
    on fixed_tick(dt) { if input.pressed(pause) { this.show(!is_paused); } }

    func on_pressed(name) {
        match name {
            "resume" => this.show(false),
            "to_menu" => change_scene(scenes.Menu),
            _ => {},
        }
    }

    func show(is_open: bool) {
        is_paused = is_open;
        me.page.visible = is_open;
    }
}

/// Goes up and down, and stands still in a pause.
behaviour Platform(speed: f32 = 1) {
    var time: f32 = 0;

    on fixed_tick(dt) {
        if is_paused { return; }
        this.time += dt;
        me.position.y = sin(this.time * this.speed * 90deg) as f32;
    }
}
```

- Pause physics bodies with `me.body.enabled = !is_paused;` (preserves velocity).
- `await 2s` continues ticking during a pause, so accumulate `dt` in `fixed_tick` for pause-aware timers.
- `menu: true` consumes arrows, Enter, Space, left stick, and gamepad `A`, leaving `Escape` free for `pause`.

## Layout rules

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

- Each `.layout.hor` file has one root element (wrap multi-part HUDs in `group` with `fill: both`, and keep overlay menus in separate files).
- Layouts reactively read `var` fields only—never script functions or computed `=>` properties—and scripts never push text into layouts.
- Position widgets with `anchor` (`center`, `top_left`, `bottom`), lay out rows/columns with `stack` and `direction: horizontal`, branch with `if ... { ... } else { ... }`, repeat with `for i in [0, 1, 2] { ... }`, and spread styles with `...name`.
- Embed sub-layouts via `include hp { file: "hp.layout.hor" }` using a path relative to the current file.
- `@design { size: (960, 540), fit: contain }` scales the layout to the window (without it the virtual height is `1080`, halving sizes in a `960x540` window).
- Header order is `style`, then `@design`, then `@preview`, immediately above the root element.
- Every property in a spread `style` must be valid on the target widget (`button` has no `color`).
- Life icons pattern: `for i in [0, 1, 2] { symbol life { icon: "circle-filled", size: (24, 24), color: i < scene.Hero.hero.lives ? 0xffffff : 0x5a6068 } }`.
- Eight-digit hex colors such as `0x14181ecc` encode RGBA.
- `text_scale` is absolute (~`0.45` normal, `0.6` large, `1` heading, `1.5` title).
- `@preview` supplies editor-only preview numbers, strings (enum cases as strings like `"calm"`), and booleans.
- Toggle individual widgets via `visible: scene.Menu.menu.is_open` and entire layers via `me.page.visible = false`.
- Widget references: [api-layouts.md](api-layouts.md) and [api-layouts-more.md](api-layouts-more.md).
