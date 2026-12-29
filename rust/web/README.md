# Horizon 2D WebGPU Browser Packaging

Browser host page (`index.html`) and WebGPU packaging and verification scripts (`build.ps1`, `build.sh`, `verify.ps1`). Output defaults to `horizon/rust/target/web/` (set `CARGO_TARGET_DIR` to an absolute path to relocate both Cargo artifacts and `web/`). Local tool lookup checks `target/tools/bin` first; packaging requires no Node or npm dependencies.

## Build & Package

From `horizon/rust/`:

```powershell
# Default example (web_canvas)
.\web\build.ps1

# Selectable UI / game examples
.\web\build.ps1 hello_desktop_app
.\web\build.ps1 hello_game
.\web\build.ps1 acrylic_bank
.\web\build.ps1 sales_dashboard

# Bundle the complete web/examples.csv matrix
.\web\build.ps1 -All

# Fresh clone auto-install of wasm32 target & matching wasm-bindgen-cli
.\web\build.ps1 -InstallTools
```

POSIX shell:

```sh
./web/build.sh
./web/build.sh hello_desktop_app
./web/build.sh --all --install-tools
```

- The scripts locate Cargo in `$CARGO_HOME/bin` or `~/.cargo/bin`, match `wasm-bindgen-cli` to `Cargo.lock`, build for `wasm32-unknown-unknown`, emit `--target web` JS glue into `target/web/<example>/`, package `target/web/index.html`, and validate Wasm imports, WebGPU glue symbols, and error pages with no fallback renderer.

## Serve Locally

Serve `horizon/rust/target/web/` or `horizon/rust/` over HTTP and open `index.html` with `?example=web_canvas`, `?example=hello_desktop_app`, or `?example=hello_game` in a WebGPU-capable browser.

## Browser workflows

- Both packaging scripts read per-example feature sets from `web/examples.csv` and verify `target/tools/bin/wasm-bindgen` against `Cargo.lock` before searching `PATH`.
- Gallery assets embed at compile time, while `web_canvas` fetches `web_canvas/brush.txt` from the served package.
- In `web_canvas`, a pointer press or `Space` plays a short sound once browser audio is unlocked, dropping a text file sets a brush multiplier in `0.45` to `2.5` (fetch and parse errors appear in the HUD), and `document.documentElement.dataset.visibility` reflects tab visibility.
- `?example=gallery2d&scene=village&seed=0x5eed` selects a gallery scene (see [particle comparison steps](../docs/coverage/reference.md#particle-and-pixel-art-comparisons)).
- `?example=gallery2d&check=check-ui-layout` runs a single check, and `?example=gallery2d&checks` runs the full queue.
- Poll `document.documentElement.dataset.horizonState` for terminal states (`passed`, `failed`, `incomplete` for skips, or `error`), then parse `document.getElementById("horizon-report").textContent` as JSON.
- Automation must enforce its own deadline for hosts that fail to render a first frame (resize checks temporarily alter canvas CSS dimensions and restore them afterward).

### Additional example routes

- `?example=three_body`: includes HIDL scenarios (`S` requests save, `L` lists saves subject to storage permissions and quota, `P` uses native capture only).
- `?example=editor_tools`: runs the editor UI without local language server or debugger processes.
- `?example=gameplay2d`: runs the standalone 2D dungeon with gamepad support (also enabled on `gallery2d`).
- `?example=dock_workspace`: runs Explorer, editor, and inspector with in-window docking and in-memory layout snapshots (OS popouts are native-only).
- `.\web\build.ps1 web3d -Release` builds the standalone 3D viewer (omitted from `examples.csv`), verifiable via `web/picture-3d.cjs` in Edge or natively via `cargo run --features nanite --example web3d -- picture <mesh-folder> <picture.png>`.
- In `web3d`, omit `?check=still` for camera orbit, or pass `?scene=glass,fog,grass` or `evening` for presets.
- Cook a 3D project with `web3d pack <project> <folder>` (`files.txt`, `cooked/`, `packed.json`) and open `?scene=scenes/Hall.scene.hor` over an HTTP server with `Range` support for streaming mesh levels and textures.
- `.\web\build.ps1 horizon-page -Release` builds the published browser game runner, which Hex copies from `targets/web` alongside `game.hpak` and `cooked/` (requires HTTP `Range` support).
- Browser game checks require `playwright-core` and use software rendering unless `HORIZON_ADAPTER=card` is set: `node web/play-keys.cjs <page-dir>` verifies keyboard focus, input-field isolation, scroll prevention, blur release, and resize using `web/key-game`, while `node web/play-game.cjs <published-dir> <shots-dir> "KeyW:8000"` plays a published game and fails on page errors or missing files.
- Packaging and type checks alone don't verify WebGPU, storage, input, or browser launch behavior.

## Optional browser verification

On Windows with packaged output under `CARGO_TARGET_DIR` and `playwright-core` resolvable by Node, `web/verify-edge.ps1` starts a loopback server on an ephemeral port, serializes Edge runs, mutes only the test process, and records package and evidence hashes (each run requires a fresh output directory):

```powershell
$run = Join-Path $env:CARGO_TARGET_DIR ([guid]::NewGuid().ToString('N'))
./web/verify-edge.ps1 -Output $run
./web/verify-edge.ps1 -Output "$run-extra" -Routes ime,audio,device-loss,gamepads
./web/verify-edge.ps1 -Output "$run-tabs" -Visibility
./web/verify-edge.ps1 -Output "$run-design" -DesignView -Routes check-ui-text
node --test web/browser-diagnostics.test.cjs
```

- Default routes cover every `examples.csv` entry, terminal, interactive render scale, and all gallery checks (see [web-verification.md](../docs/coverage/web-verification.md)).
- Strict mode fails on any warning or skip.
- The standalone Node harness launches isolated headless Edge contexts per route (override browser channel with `HORIZON_BROWSER_CHANNEL`) against a loopback-only server:

```powershell
# Shell 1 (from horizon/rust)
python -m http.server 48392 --bind 127.0.0.1 --directory target/web

# Shell 2 (with playwright-core resolvable by Node)
node web/verify-browser.cjs http://127.0.0.1:48392/ target/web-evidence/full
node web/verify-browser.cjs http://127.0.0.1:48392/ target/web-evidence/subset web_canvas hello_desktop_app check-ui-layout
```

- Give a fresh evidence directory per run: each route records adapter, WebGPU surface acquisitions, HTTP responses, errors, focus, input, and screenshots, exiting non-zero on failures, skips, missing cases, or zero assertions.

### Localized WebGPU canvas

- Pressing `L` on the focused `web_canvas` toggles English and French, persisting the choice via Horizon storage when available (language loading runs independently of `brush.txt`).
- `web_canvas/canvas/manifest.txt` lists bundle-relative paths primed by `FetchSource`, with `Localization` reading catalog includes from the content root and each HUD resolving `parts/controls.hor` relative to its own folder.
- A failed switch preserves the last valid text, exposes `data-language-error`, and updates `lang`, `aria-label`, and `aria-description` on the canvas.

Focused checks from `horizon/rust/`:

```powershell
cargo test --locked -p horizon --no-default-features --features assets,audio --example web_canvas
cargo check --locked -p horizon --target wasm32-unknown-unknown --no-default-features --features assets,audio --example web_canvas
```

- Running `verify-browser.cjs` on `web_canvas` verifies English/French titles, reload persistence, missing-manifest fallback (`canvas-fr.png`, `canvas-missing.png`, `web_canvas.json`), focus, resize, painting, audio activation input, and brush drop.
- Setting `HORIZON_CHECK_TABS=1` on Windows runs a headed Edge tab background/resume check in a temporary profile verifying `hidden` -> `visible` events and post-resume WebGPU surface acquisition (clear the variable before running the headless matrix).
