# Horizon

Horizon is a game engine for 2D and 3D with a retained UI library, Horizon UI. It is written in Rust and renders through WebGPU (`wgpu`) with WGSL shaders, on the desktop and in the browser. Games are scripted in [HIDL](https://github.com/bogzxo/hidl) and edited in [Hex](https://github.com/bogzxo/hex), which is itself an application of Horizon UI. The engine can also be used from Rust alone, as described below.

The C# projects in the parent directory (`Horizon/`, `Horizon.UI/`, `samples/`) are the previous version of the engine.

## Layout

| Path | Contents |
| --- | --- |
| `src/` | The crate `horizon`: engine, frame loop, window, scenes, scripting and re-exports of the crates below |
| `src/bin/` | The players: `horizon-player` runs games and renders frames, `horizon-page` runs them in the browser |
| `crates/horizon-*` | One crate per area, for example `horizon-render3d`, `horizon-physics3d`, `horizon-ui`, `horizon-audio` and `horizon-terrain` |
| `examples/` | Examples for the engine, the UI and the 3D renderer |
| `web/` | Browser page and packaging scripts, see [web/README.md](web/README.md) |
| `mobile/` | Device checks for Android and iOS |
| `scripts/verify.ps1` | Runs checks, tests, format and Wasm builds |

## Requirements

- A stable Rust toolchain with edition 2024.
- The repository of HIDL next to this one, because the engine uses its crates from `../../hidl/rust`:

```sh
git clone https://github.com/bogzxo/horizon
git clone https://github.com/bogzxo/hidl
cd horizon/rust
```

- For browser builds, the Wasm target: `rustup target add wasm32-unknown-unknown`.

## Examples

```sh
cargo run --example hello_game
cargo run --example hello_desktop_app
cargo run --release --features nanite --example show3d -- PROJECT OUTPUT_FOLDER
```

The 3D renderer is the feature `nanite`, which is off by default in the library. The default features are `gameplay`, `assets`, `tools`, `audio`, `editor`, `effects`, `gamepad`, `scripting` and `network`.

To build an example for the browser, use `web/build.ps1` on Windows or `web/build.sh` elsewhere. The output is in `target/web/` and requires a browser with WebGPU:

```sh
./web/build.sh hello_game
./web/build.sh --all
```

## First Scene

```rust
use horizon::prelude::*;

struct Hello;

impl Scene for Hello {
    fn update(&mut self, ctx: &mut SceneContext<'_>, _dt: f32) {
        if ctx.input.pressed(Key::Escape) {
            ctx.exit();
        }
    }

    fn draw(&mut self, _ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        // Coordinates are logical pixels, +Y points down.
        frame.fill_rect(Rect::new(40., 40., 200., 80.), Color::rgb8(80, 160, 255));
        frame.circle(vec2(300., 80.), 30., Color::WHITE);
    }
}

fn main() -> Result<(), horizon::RunError> {
    GameEngine::new(EngineConfig::new("Hello", 960, 540)).run(Hello)
}
```

`EngineConfig::new(title, width, height)` redraws continuously, for games. With `.application()`, the window only redraws on input, animations and timers.

## UI

```rust
use horizon::ui::{Action, Ui, controls::{Button, Label}};

let mut ui = Ui::new();
let label = ui.add(Label::new("Score: 0"));
let button = ui.add(Button::new("Reset"));

// In `update`
ctx.update_ui(&mut ui, dt);
let actions: Vec<_> = ui.drain_actions().collect();
for (source, action) in actions {
    if source == button && action == Action::Pressed { /* ... */ }
}

// In `draw`
frame.draw_ui(&mut ui);
```

`ui.set_style(id, style)` places a widget with a `horizon::layout::Style`. `ui.load_layout(source)` loads a layout written in HIDL.

## Documentation

- [Guide to HIDL](https://github.com/bogzxo/hidl/tree/master/docs/guide), including a 2D and a 3D game
- [Contributing](CONTRIBUTING.md)
- [Changes](../CHANGELOG.md)

Horizon is under the [MIT License](../LICENSE).
