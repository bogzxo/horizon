# Horizon 2D WebGPU Browser Packaging

Browser entry point (`index.html`) and portable WebGPU packaging/verification scripts (`build.ps1`, `build.sh`, `verify.ps1`). Generated output defaults to git-ignored `horizon/rust/target/web/`. Set `CARGO_TARGET_DIR` to an absolute directory to place both Cargo artifacts and the packaged `web/` tree on another volume. Local tool discovery still checks `target/tools/bin` in the workspace. Packaging needs no Node or npm dependencies.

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

The scripts discover Cargo in `$CARGO_HOME/bin` / `~/.cargo/bin`, match `wasm-bindgen-cli` to `Cargo.lock`, compile for `wasm32-unknown-unknown`, emit `--target web` glue into `target/web/<example>/`, package `target/web/index.html`, and validate Wasm imports, WebGPU JS glue symbols, and error-page checks without a fallback renderer.

## Serve Locally

Serve either `horizon/rust/target/web/` (standalone package) or `horizon/rust/` over HTTP, then open `index.html` (`?example=web_canvas`, `?example=hello_desktop_app`, or `?example=hello_game`) in a WebGPU-capable browser.

## Browser workflows

Both packaging scripts use `examples.csv` for the feature sets and check the local `target/tools/bin/wasm-bindgen` (or `.exe`) against Cargo.lock before searching the user tool path. The gallery assets are embedded at compile time. The canvas fetches `web_canvas/brush.txt` from the package, including when served through the source index. A pointer press or Space plays a short sound after the browser allows audio. Drop a text file containing one brush multiplier from 0.45 through 2.5. Fetch and parse errors appear in the HUD. Inspect `document.documentElement.dataset.visibility` when switching tabs.

- `?example=gallery2d&scene=village&seed=0x5eed` selects a scene. For particle comparisons record the HUD and console backend in Village, Fluid and Town. See [particle comparison steps](../docs/coverage/reference.md#particle-and-pixel-art-comparisons).
- `?example=gallery2d&check=check-ui-layout` selects a check.
- `?example=gallery2d&checks` starts the queue.

Wait for `document.documentElement.dataset.horizonState`. Terminal states are `passed`, `failed`, `incomplete` (explicit skips) and `error` (launch/runtime failure). Read `JSON.parse(document.getElementById("horizon-report").textContent)` after a completed queue or single check. A loading, initialized or running page alone provides no check evidence. Browser automation needs its own deadline for hosts that never produce a first frame. During resize checks the page changes the canvas CSS dimensions, then restores its original style. Packaging verification only inspects artifacts.

### Additional example routes

- `?example=three_body` includes HIDL scenario support. S requests a save and L shows the list. Storage permissions and quota affect both the file and its index. P uses native capture only.
- `?example=editor_tools` builds the editor UI. The browser cannot start local language server or debugger processes.
- `?example=gameplay2d` opens the standalone dungeon. Both this row and `gallery2d` enable the gamepad feature. Browser device discovery and user activation require a real browser check.

- `?example=dock_workspace` opens the Explorer, editor and inspector with in-window docking and in-memory layout snapshots. OS popouts remain a native workflow.

`.\web\build.ps1 web3d -Release` builds a small scene for the 3D renderer alone, with meshes that are cooked on the PC and fetched by the page. It isn't in `examples.csv`, because the browser workflow below checks 2D pages. `picture-3d.cjs` opens it in Edge, fails on any error of the page and saves its picture, and `cargo run --features nanite --example web3d -- picture <folder of meshes> <picture.png>` draws the same on the PC. Without `?check=still` the camera goes round the scene, and `?scene=glass,fog,grass` or `evening` adds these to it.

`?scene=scenes/Hall.scene.hor` shows a scene of a project the way a game does. `web3d pack <project> <folder>` cooks a project for it: the scenes, a list of them in `files.txt`, and in `cooked` the meshes and textures with their list `packed.json`. The page fetches the coarsest level of a mesh and the sizes of a texture that are seen, and the rest in parts of files when it is needed. So the web server has to answer requests with a `Range`. One that doesn't sends each file whole again and again.

`.\web\build.ps1 horizon-page -Release` builds the page that plays a published game. Hex takes it from `targets/web` beside itself when a game is published for the browser, and puts `game.hpak` and the folder `cooked` beside it. The page takes the scenes, scripts and 2D pictures at once and fetches of the cooked meshes and textures what the picture needs. Its server has to answer requests with a `Range` as well.

Two checks play in Edge with that page, and both need `playwright-core`. `node web/play-keys.cjs <folder of the page>` packs the little game in `web/key-game` by itself and checks that the keys reach it: right after loading, while something else on the page has the focus, but not while somebody types into a field of the page, without scrolling the page, and let go when the page loses the focus. It also checks that the picture follows the size of the window. `node web/play-game.cjs <folder of a published game> <pictures> "KeyW:8000"` plays any game that Hex published and fails on every error of the page and every missing file. Both draw with a software adapter unless `HORIZON_ADAPTER=card`.

These are packaging targets. Type checking alone does not verify WebGPU, storage, input, or launch behavior.

## Optional browser verification

On Windows with packaged output in CARGO_TARGET_DIR and playwright-core resolvable by Node, use the isolated wrapper. It starts a loopback-only server on an ephemeral port, serializes Edge runs, mutes only the test process and records package and evidence hashes. Each invocation requires a new output folder.

~~~powershell
$run = Join-Path $env:CARGO_TARGET_DIR ([guid]::NewGuid().ToString('N'))
./web/verify-edge.ps1 -Output $run
./web/verify-edge.ps1 -Output "$run-extra" -Routes ime,audio,device-loss,gamepads
./web/verify-edge.ps1 -Output "$run-tabs" -Visibility
./web/verify-edge.ps1 -Output "$run-design" -DesignView -Routes check-ui-text
node --test web/browser-diagnostics.test.cjs
~~~

The default includes every CSV row, terminal, interactive render scale and all gallery checks. The additional gamepad route exercises keyboard bindings. The strict exit fails on every warning and every skip. The diagnostic assessment separately identifies the Windows adapter preference message only when browser source, text, platform, served bundle and requestAdapter line agree. See [verification evidence](../docs/coverage/web-verification.md) for tested configurations and gaps.


Packaging itself needs no Node installation. The separate runtime harness uses Node, `playwright-core` and an installed Edge browser. It launches a fresh headless browser with an isolated context per route. Set `HORIZON_BROWSER_CHANNEL` to another locally installed Playwright Chromium channel if required. Serve only the packaged output on a loopback interface.

```powershell
# From the Rust root in one shell
python -m http.server 48392 --bind 127.0.0.1 --directory target/web

# In another shell, with playwright-core resolvable by Node
node web/verify-browser.cjs http://127.0.0.1:48392/ target/web-evidence/full
node web/verify-browser.cjs http://127.0.0.1:48392/ target/web-evidence/subset web_canvas hello_desktop_app check-ui-layout
```

The default runs every CSV route and the gallery queue. Give a new evidence directory per run. Each route records JSON with the adapter, WebGPU surface acquisitions and sizes, HTTP responses, errors, focus and input. The harness captures screenshots of interactive routes. Inspect them to confirm the rendered content. The canvas workflow uses trusted pointer and keyboard input plus a trusted Edge file drop from the isolated test directory. The desktop workflow enters a task, requests a browser job and captures 960x640, 640x480 and restored 1280x800 views. The gallery's own report is saved separately with individual passes, failures and skips. The harness checks the case IDs and reconciles the recorded assertion names against each case and the overall totals. Single checks also capture an early scene image. A queue with failures, skips, no assertions or missing cases exits nonzero. A successful interactive launch only establishes startup and the recorded observations.


### Localized WebGPU canvas

Press **L** on the focused canvas to change the title, controls and brush hint between English and French. The choice is saved through Horizon's platform storage. When persistent storage is unavailable, the browser session can still switch languages. The language pack loads independently of brush.txt so dropping a replacement brush during startup cannot cancel language loading.

The package contains `web_canvas/canvas/manifest.txt`. Its entries are relative to the example bundle. `FetchSource` primes both catalogs, their HUD files and their nested control files. `Localization` reads each catalog's first include from the content root. Each HUD then resolves `parts/controls.hor` relative to its own folder. A failed language switch leaves the last valid text on screen and shows a diagnostic. The canvas exposes the active language, title and controls through `lang`, `aria-label` and `aria-description`.

Run the focused checks from the Rust root. On Windows the following keeps build output on the system drive.

~~~powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\HorizonNativePhase1"
cargo test --locked -p horizon --no-default-features --features assets,audio --example web_canvas
cargo check --locked -p horizon --target wasm32-unknown-unknown --no-default-features --features assets,audio --example web_canvas
~~~

For a browser run, package web_canvas first and serve the packaged web root over loopback. Use the optional browser command above with just the `web_canvas` route. The runner captures the English and French titles, checks both nested HTTP requests, reloads to verify the stored choice when supported, then omits the French controls entry in one manifest response. It requires a visible error with English retained and restores normal routing before checking focus, resize, painting, audio activation input and brush drop. Review `canvas-fr.png` and `canvas-missing.png` alongside `web_canvas.json`. Input alone does not establish audible playback.

For the real tab background/resume case on Windows, set `$env:HORIZON_CHECK_TABS='1'` and select only `web_canvas`. This mode starts a headed Microsoft Edge instance in its own temporary profile, attaches without Playwright focus overrides and opens a second tab. The harness records the browser window identity check, trusted visibility events, page visibility and the number of acquired WebGPU surfaces before and after returning. The page must report hidden followed by visible and acquire another frame. The profile and browser are closed at the end. Clear the variable before running the normal headless matrix.

The 20 December 2026 single-route run saved the report under `%LOCALAPPDATA%\HorizonGames\canvas-edge-01\run5`. The command was `node web/verify-browser.cjs http://127.0.0.1:48397/ <fresh-evidence-directory> web_canvas` with `HORIZON_CHECK_TABS=1` and `HorizonWebPhase1/web` as the server root. Edge 159.0.4402.72 used the NVIDIA Ampere hardware adapter. The report recorded trusted hidden and visible events at the same surface count (77) and another acquisition after returning (88). The French language choice survived reload. Removing one French controls entry preserved English, and the complete manifest restored normal operation. The captured HUD showed a 1.35x brush before input and 1.77x after dropping the test file. The adapter and browser error arrays were empty. Edge warned about ScriptProcessorNode deprecation and ignored power preference. The screenshot predates the shorter on-screen diagnostic. The complete include error is available in `data-language-error`.
