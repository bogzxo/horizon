# Horizon 2D for Rust

A Rust port of the Horizon 2D engine and Horizon.UI. It targets native desktop and the browser from one code base, drawing through WebGPU (`wgpu`) with WGSL shaders. The C# projects in the parent directory (`Horizon/`, `Horizon.UI/`, `samples/`) are the reference for behavior.

Status: work in progress. Several crates are still being filled in and the workspace does not yet check clean (see [PORTING.md](PORTING.md#known-compile-state)). Nothing here claims test or feature parity with the C# engine.

## Layout

| Path | What it is |
| --- | --- |
| `src/` | The `horizon` crate: `GameEngine`, `Scene`, frame loop, window/surface host, re-exports of every crate below |
| `crates/horizon-*` | One crate per area (core types, input, graphics, scene, UI, layout, ...). Map in [PORTING.md](PORTING.md) |
| `examples/` | `web_canvas`, `hello_desktop_app`, `hello_game`, `surface_probe` |
| `web/` | Browser entry page and Wasm packaging scripts |
| `scripts/verify.ps1` | Repeatable check/format/Wasm runner |

## Toolchain

You need a stable Rust toolchain (edition 2024) and the Wasm target for browser builds:

```sh
rustup target add wasm32-unknown-unknown
```

### Windows when `cargo` is not on `PATH`

Rustup installs to `%USERPROFILE%\.cargo\bin`. If a fresh shell cannot find `cargo`, add it for the session:

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo --version
```

Git Bash:

```sh
export PATH="$USERPROFILE/.cargo/bin:$PATH"
```

`web/build.ps1` and `scripts/verify.ps1` do this themselves (they also honor `CARGO_HOME`).

## Commands

Run from `horizon/rust`.

```sh
# Native
cargo check --workspace --lib --keep-going --message-format short
cargo build --release
cargo run --example hello_game
cargo run --example hello_desktop_app
cargo run --no-default-features --example web_canvas

# WebGPU on Wasm
cargo check --workspace --lib --keep-going --target wasm32-unknown-unknown --message-format short
cargo check -p horizon-core --lib --target wasm32-unknown-unknown

# Format
cargo fmt --all -- --check
rustfmt --edition 2024 path/to/file.rs
```

Browser package (output goes to git-ignored `target/web/`, needs a WebGPU-capable browser):

```powershell
.\web\build.ps1                      # web_canvas
.\web\build.ps1 hello_desktop_app
.\web\build.ps1 -All                 # web_canvas, hello_desktop_app, hello_game
.\web\build.ps1 -InstallTools        # installs the wasm32 target and a matching wasm-bindgen-cli
```

POSIX: `./web/build.sh [example] [--all] [--install-tools]`. Details are in [web/README.md](web/README.md). `scripts/verify.ps1` wraps the check, format and Wasm steps; see its header for switches.

## A first scene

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
        // Frame derefs to the world Canvas. Coordinates are logical pixels, +Y down.
        frame.fill_rect(Rect::new(40., 40., 200., 80.), Color::rgb8(80, 160, 255));
        frame.circle(vec2(300., 80.), 30., Color::WHITE);
    }
}

fn main() -> Result<(), horizon::RunError> {
    GameEngine::new(EngineConfig::new("Hello", 960, 540)).run(Hello)
}
```

`EngineConfig::new(title, w, h)` is a continuously redrawing game loop. Append `.application()` for an event-driven app that only redraws on input, animation or a requested timer. On the web, set `config.window.canvas_id = Some("horizon-canvas".into())` to render into an existing canvas (see `examples/web_canvas.rs`).

## UI

```rust
use horizon::ui::{Action, Ui, controls::{Button, Label}};

// in the scene
let mut ui = Ui::new();
let label = ui.add(Label::new("Score: 0"));
let button = ui.add(Button::new("Reset"));
ui.set_name(button, "reset");

// update
ctx.update_ui(&mut ui, dt);
let actions: Vec<_> = ui.drain_actions().collect();
for (source, action) in actions {
    if source == button && matches!(action, Action::Pressed) { /* ... */ }
}

// draw
frame.draw_ui(&mut ui);
```

Placement is a `horizon::layout::Style` set with `ui.set_style(id, style)`. A HIDL layout file loads with `ui.load_layout(source)`. Full widget and layout mapping is in [PORTING.md](PORTING.md).

## More

- [PORTING.md](PORTING.md): C# to Rust API map and what is still partial
- [CONTRIBUTING.md](CONTRIBUTING.md): conventions for changing this workspace
