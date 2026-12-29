# Horizon

2D and 3D Rust game engine with the retained Horizon UI library, rendering through WebGPU (`wgpu`) and WGSL shaders on desktop and web. Games are scripted in [HIDL](https://github.com/bogzxo/hidl) and edited in [Hex](https://github.com/bogzxo/hex). The C# projects in the parent directory (`Horizon/`, `Horizon.UI/`, `samples/`) are the legacy implementation.

## Layout

| Path | Contents |
| --- | --- |
| `src/` | Root `horizon` crate: engine, frame loop, windowing, scenes, scripting, and sub-crate re-exports |
| `src/bin/` | Players: `horizon-player` for desktop games and headless rendering, `horizon-page` for browser games |
| `crates/horizon-*` | Modular engine crates (`horizon-render3d`, `horizon-physics3d`, `horizon-ui`, `horizon-audio`, `horizon-terrain`, and others) |
| `examples/` | Engine, UI, and 3D renderer examples |
| `web/` | Browser host page and WebGPU packaging scripts ([web/README.md](web/README.md)) |
| `mobile/` | Device verification harnesses for Android and iOS |
| `scripts/verify.ps1` | Repeatable check, test, format, and Wasm build runner |

## Requirements

- Stable Rust toolchain supporting Edition 2024.
- A sibling checkout of the HIDL repository at `../../hidl/rust`:

```sh
git clone https://github.com/bogzxo/horizon
git clone https://github.com/bogzxo/hidl
cd horizon/rust
```

- For browser builds: `rustup target add wasm32-unknown-unknown`.

## Examples

```sh
cargo run --example hello_game
cargo run --example hello_desktop_app
cargo run --release --features nanite --example show3d -- PROJECT OUTPUT_FOLDER
```

- Default features: `gameplay`, `assets`, `tools`, `audio`, `editor`, `effects`, `gamepad`, `scripting`, and `network`.
- The 3D renderer (`nanite`) is opt-in and disabled by default.
- On Windows, a release build needs `dxcompiler.dll` to draw 3D. Set `HORIZON_DXC` to its folder, or copy the file next to the program (`target/release/examples` for an example):

```powershell
$env:HORIZON_DXC = "crates/horizon-graphics/vendor/dxc/x64"
```

- Package browser examples to `target/web/` (requires a WebGPU-capable browser) with `web/build.ps1` on Windows or `web/build.sh` on POSIX:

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

- `EngineConfig::new(title, width, height)` redraws continuously for games, while `.application()` redraws on demand for input, animations, and timers.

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

- `ui.set_style(id, style)` positions a widget using `horizon::layout::Style`.
- `ui.load_layout(source)` loads a layout written in HIDL.

## Documentation

- [Guide to HIDL](https://github.com/bogzxo/hidl/tree/master/docs/guide), including 2D and 3D game tutorials
- [Contributing](CONTRIBUTING.md)
- [Changes](../CHANGELOG.md)

Licensed under the [MIT License](../LICENSE).
