# Horizon 2D Rust port: source-level reference checklist (phase 1)

Scope: 2D behavior families of C# `Horizon/`, `Horizon.UI/`, `Horizon.Tests/` and `Horizon.Testing/`, paired to Rust in `horizon/rust`. Excluded: all 3D, ray tracing, platform-exclusive upscalers, Hex (and Hex-only hot reload, `Horizon.Tests/Bridge` 3D parts).

Updated 2026-12-20. This is the application and integration checklist. [Engine](engine.md) and [UI](ui.md) hold the detailed production inventories. The entries below supersede earlier statements about missing gallery and browser consumers. Paths under Rust are relative to `horizon/rust`. C# paths start at `horizon`.

## 1. Phase gate

| State | Meaning here | Evidence |
| --- | --- | --- |
| Compiler-only | Rust has an implemented route through the example or check. No behavior is certified. | Section 4 commands, plus the separate crate commands in the engine and UI ledgers. |
| Missing production | An applicable behavior has no complete implementation in this path. | Section 2 exceptions and the individual source rows below. |
| Missing assertion | An implementation exists but an equivalent scripted observation is missing or narrower. | Sections 4 and 5. Omitted assertions are not counted as skips. |
| Unsupported platform | This host cannot do the operation. | OS secondary windows, native PTYs and native allocation counters on wasm. Resizes constrained by a host are reported separately. |
| Runtime-verified | Requires an executed scenario, host details and retained results. | The original source audit ran no applications or tests. See [browser verification](web-verification.md) for subsequent runtime evidence and open failures. |

Catalog coverage alone cannot clear the phase gate. First reconcile compiler errors across concurrent owners. Then review the platform-specific exceptions and the missing production and assertion rows with the engine and UI owners. Use the separate runtime record to distinguish the executed subset from planned checks in section 6.

## 2. Reconciled production coverage

| C# family | Rust production and consumer | Gaps before parity |
| --- | --- | --- |
| Engine lifecycle, scenes, commands, fixed timing, diagnostics, scheduler and localization | `src/engine.rs`, `src/platform.rs`, `src/scene2d.rs`, `horizon-scene`, `horizon-core`, `horizon-content`. Gallery transitions and pacing, SystemMonitor, lifecycle sources in section 5. | FramePolicy, thermal behavior and installed localization need end-to-end observations. No OS power probe is enabled by these examples. Scheduler execution differs from the C# threads. |
| HIDL, asset documents, prefabs and runtime registry | `horizon-hidl`, `horizon-content`, `src/assets2d`, `src/loading`. Gallery worlds instantiate registered map, camera, listener and sound sources. The canvas fetches a staged brush preset. | Scene serialization excludes runtime handles, callbacks and transient playback state. Language test equivalence belongs to the HIDL fixture audit. The gallery uses a bounded embedded source. Arbitrary external asset deployments still require an application manifest. |
| Sprite, camera, tile maps, lighting, particles, physics and spatial audio | `src/components2d`, `src/sound.rs`, `horizon-camera`, `horizon-tilemap`, `horizon-lighting`, `horizon-particles`, `horizon-physics2d`, `horizon-audio`. Gallery, gameplay2d and hello_game consume these paths. | Orthogonal TMX only. Check GPU readback, blend and shadow fidelity, authoring round trips and device recovery on hardware. Record the particle backend for each run. CPU fallback cannot establish GPU collision or compute coverage. |
| Render routing, window, input and browser | `src/pipeline2d`, `src/presentation`, `src/platform.rs`, `horizon-input`, `src/desktop`, `src/secondary`. Live resize requests, submitted-frame resources, captures, visibility, drop, audio and document window routes have consumers. | The default build and the gallery2d and gameplay2d browser rows enable gamepad. Browser clipboard, device loss, hidden-tab behavior, IME, controller permissions and window-manager constraints require target checks. |
| UI scripting, controls, layout, themes, graphics and dialogs | `horizon-ui/src/layout_script`, `compositor.rs`, `runtime.rs`, `skin`, `display.rs`, `dialogs.rs`, `horizon-layout`. Original HIDL is used by the desktop and gallery consumers. | Readback and mutation of every component property, every handler, full UI skin inheritance and custom surface art remain partial. The desktop samples apply the HIDL palettes. Four-stop surface styles still need a renderer comparison. Card and rail alpha and the native backdrop clear now follow the C# desktop samples. |
| Text, editors, terminal, docking and language services | `horizon-text`, `horizon-syntax`, `horizon-terminal`, `horizon-tooling`, `horizon-docking`, UI editor and terminal widgets. Modal editing, prediction, completion revision checks and workspace edit preflight now exist. | Remaining production gaps include complete bidi and inlay layout, prediction decorations and full server interaction dialogs. The browser terminal uses an attached HIDL REPL. It cannot host a native PTY. |

## 3. User workflows

| Entry point | Source and interaction | Evidence still needed |
| --- | --- | --- |
| hello_desktop_app | `samples/HelloDesktopApp/NotesScene.cs` and `Assets/notes.layout.hor`. Enter adds tasks, Sync posts a worker or timer result. File > Save tasks (Ctrl+S) and Restore tasks (Ctrl+O) use PlatformStorage and a confirmation before replacing the list. These commands and optional native window placement extend the C# sample. | Test saved empty lists, Unicode and multiline values, cancelled restore, unavailable storage, worker wake, restart and platform appearance. |
| acrylic_bank | `samples/AcrylicBank/BankScene.cs` and `bank.layout.hor`. Menu, account choices, filters, transaction table, graph, transfer validation and delayed settlement. | Verify the transfer posts once, context menu selection, status, actual host backdrop and reduced-transparency fallback. |
| sales_dashboard | `samples/SalesDashboard/DashboardScene.cs` and `dashboard.layout.hor`. HIDL selectors, tabs, region and search filters, live deals, charts, table and modal inspection. | Verify theme changes, live wake and row identity after filtering and sorting. In both data apps a styled TableView occupies the scripted table's final stack slot. No generated layout replaces failed HIDL. |
| system_monitor | `samples/SystemMonitor/MonitorScene.cs`, `monitor.layout.hor`, `aero_utility.hor`, F3 performance overlay. Uses the engine diagnostics resource and rejects unknown themes. | Rust exposes frame time and available CPUs in place of CLR metrics. Resident memory comes from procfs on Linux and Android. Other hosts display unavailable readings. |
| document_tabs | `examples/document_tabs.rs` and `document_tabs/model.rs`. Edit a tab, reorder, drag vertically, edit in the child and close it or press F6 in the parent. A document icon lists ancestors. Opening a folder requires an explicit selection. | Check focus, live child edits, simultaneous detached tabs, reclaim during creation, failure and host shutdown. The deterministic no-queue rollback has test source. External OS drag-and-drop is not asserted. |
| three_body | `samples/ThreeBody` and `examples/three_body`. Planar orbit simulation, preset keys, S/L scenario save and load, numbered selection, P native capture request. The browser row enables HIDL and attempts scenario and index writes through PlatformStorage. Persistence is unverified. | Validate integrator drift, rendering, preset and scenario round trips, unavailable storage and capture files. Browser screenshots require the browser. |
| editor_tools and dock_workspace | `examples/editor_tools.rs`, `editor_tools/editors.rs`, `dock_workspace.rs`, `dock_workspace/panes.rs`. Tooling pump, language and debug shutdown, saved layout snapshot, popout, close and redock notices. Compare to the UI and tooling families in [ui.md](ui.md). | Actual server and adapter sessions, dialog handling, IME, OS popouts and focus remain unverified. The workspace snapshot is held in memory. The editor_tools browser row has no native language server or adapter launch. |
| web_canvas and gallery2d | `web/index.html`, `web/examples.csv`, `web/brush.txt`, `examples/web_canvas.rs`, `examples/gallery2d.rs`. Fetch, drop, brush change, audio gesture, visibility, query selection and completion report. | Static packaging inspection does not exercise the browser. See [browser workflow](../../web/README.md#browser-workflows). |

## 4. Horizon.Testing mapping, 2026-12-20

The native and wasm32 catalogs contain 25 examples and 16 checks. Comparing literal IDs in `Host/TestCatalog.cs` and `catalog.rs` gives 39 shared IDs. The four excluded C# entries are meshes, pathtraced, check-geometry-visibility and check-environment-probe. Rust adds render-scale for interactive scale changes and the Rust-only check-particles. Checks/ParticlesCheck.cs exists but has no C# TestCatalog registration. Exclude it from paired results. Paths below are relative to `Horizon.Testing/` and `rust/examples/gallery2d/`. The table maps source coverage. See the focused runtime evidence below and comparisons.md for executed subsets.

| Gallery id | C# source | Rust implementation and limits |
| --- | --- | --- |
| Host | Program.cs, Host/TestHost.cs, TestCatalog.cs, TestDefinition.cs, CheckReport.cs | ../gallery2d.rs, catalog.rs, selector.rs, harness.rs, report.rs. The host cancels the enclosing Scene2D camera transform before examples apply their own. |
| quickstart, shapes, input, camera | Examples/FirstSteps/{QuickStart,Shapes,KeyboardMouse,Camera}Example.cs | examples2d.rs. The ghost types Horizon, Hello and Wasd with Shift chords, then the arrow and B/A sequence. Click timing, figure-eight pointer and wheel follow the reference. Camera cuts whiten the current hero cell through its alpha mask. The input ring, disc and grid pixel use examples/input/art.png. Shape shader still differs. |
| sprites, pacing | Examples/FirstSteps/SpritesExample.cs, Examples/Internals/PacingExample.cs | sprites.rs, pacing.rs. Sprites retains the ground in SpriteBatchMesh and draws the readout through HudTextLayer. Space combines punch, shake, tint, rotation, a warm flash and staggered coin pop-in. The extra coin burst, counts and seeds are gallery options. The HIDL props sheet resolves named regions and coin frames. The blob uses GridSpriteSheet from the texture and seeded GridAnimationManager instances, matching C# FromTexture plus AddAnimation. The hopper manually picks its six frames and resumes automatic idle at each end. F and N act on the big blob. Timing needs runtime comparison. |
| entities | Examples/FirstSteps/EntitiesExample.cs | workbench.rs. Drag a parent, spawn children, inspect positions and observe retirement. No thread timing display. |
| tilemap | Examples/Game/TileMapExample.cs and Checks/TileMapChecks.cs | workbench.rs. Starts on examples/world/town.tmx with the shared tileset, clouds, parallax origin, clamped pan, foreground toggle, tile inspection, object marks, collider boxes and solid crate edits. M opens the smaller check fixture and switches back. Switching reloads the map. |
| particles, fluid | Examples/Game/{Particle,Fluid}Example.cs | workbench.rs, gpu.rs, fluid.rs. ParticleExample uses 65,536 slots per side. Left click bursts 8,000 and held right emits 64 each update on the selected side. G toggles gravity. F pairs 4,000 every 1.5 seconds and Space requests one pair. GPU emissions upload into a ring. The 500-particle expiry check is a separate workload. Fluid uses a fixed-step PhysicsWorld with the three basins, 400/s spout and pour, 7,000 cutoff, sand, water, 300/s rain, shockwave and crate. Rain uses weather.rs and the 8,192-slot physics bridge with radius 2, restitution 0.45 and friction 4. |
| gamepads, tweens, transitions | Examples/FirstSteps/GamepadExample.cs and Examples/Game/{Tween,Transitions}Example.cs | lessons.rs. Physical pads and keyboard, ten tween tracks and sequences. Home pushes Night, replaces with Workshop and pops back via scene preloading, cut, fade, blur and rotation. Timed setup avoids blocking the event loop. The transition glow and disc use examples/transitions/art.png for the orbiting sun, moon and stars, comets and 12 by 6 light wave. Comet wrap timing differs. |
| lighting, post, render-scale | Examples/Lighting/{Lighting,PostProcess}Example.cs, Examples/Shared/World.cs and host scale controls | worlds.rs. Registered scenes with TileMapComponent, camera, cellar and street lighting, shadows, ambient occlusion, positional audio, post controls and F4 scale cycling. |
| town | Examples/Showcase/TownExample.cs | town.rs. Street colliders, animated hero, rain, HUD, landing squash, signs, camera and tube effects. SpriteQueue sorts the hero between the back and front map passes. Rain draws over both using the 4,096-slot physics bridge, radius 1, restitution 0.25 and friction 6. |
| dungeon | Examples/Showcase/DungeonExample*.cs | dungeon.rs pushes the shared gameplay2d scene with its original HUD, gamepad support, bloom and gallery return. |
| village | Examples/Showcase/VillageExample*.cs | village.rs. Five rooms, doors, clock, skies, lamps, seeded pathfinding, dialogue, villager sprites and pond fireflies. The 512-slot emissive compute pool uses 3.2 s lifetime, upward gravity 3 and the reference colours. NPC histories reset on room entry. Lighting and material effects differ. Showcases use the first connected pad. |
| ui, ui-layouts, ui-controls | Examples/Game/{UIBasics,UILayouts,UIControls}Example.cs | examples2d.rs, ui_layouts.rs, ui_controls.rs and art.rs. Embedded panel.layout.hor, settings.layout.hor with mate.layout.hor, gallery.layout.hor with gallery_row.layout.hor. Load errors are visible and do not substitute another layout. |
| ui-skin, touch-input | Examples/Game/{UISkin,TouchInput}Example.cs | workbench.rs. Eight embedded packs, S/T selection, ArtPicker previews, drifting sprites, tap and double click, hold or right-click menu, list drag, pressure and pinch readouts. The touch log records pointer transitions, wheel, chord modifiers, Unicode text, drag length, submitted text and control changes. Reset clears the counters. Physical gestures and host log capture remain unverified. |
| terminal | Examples/Internals/TerminalExample.cs | workbench.rs. Native PtyTerminalProcess sends shell output to TerminalWidget, forwards input and resizes the PTY. GalleryApp forwards native hover, cancellation and path drops to the active scene. Shell hit-tests the connected pane outside gallery chrome, uses shell-aware quoted paste and focuses on acceptance. The browser HIDL REPL ignores byte drops because they carry no native path. |
| check-tilemap | Checks/TileMapChecks.cs | probes.rs. MemorySource packs town, endless, slanted, TSX, template and PNGs. Checks dimensions, layer order and flags, image references, parallax, coordinates, writing and erasing. Also covers object handlers, template properties, marker relocation, animation durations, colliders and shadow geometry. |
| check-physics | Checks/PhysicsCheck.cs | probes.rs, physics.rs. Gravity, landing, impulse, removal, physics particles, full and half gravity caps, bounce, jumps, slab and wall contact, radial impulse and conservation and basin bounds after six pours of 100 fluid particles each. |
| check-particles | Checks/ParticlesCheck.cs | probes.rs, gpu.rs. CPU motion, 2,048-slot capacity with 4,096 requested, expiry and publication. The C# floor-count loop is commented out. The Rust check observes 300 seeded grains after 2.5 seconds of fixed steps and requires all 300 retained and over 250 between y = -345 and -300. This last assertion uses the CPU physics group. GPU submission through presentation, asynchronous alive counts after emission and maximum age with timeout. |
| check-surface | Checks/SurfaceCheck.cs | surface.rs. Three detach and restore cycles, repeated requests, five detached submissions per cycle, resize, identity and readback checks. Rust captures the detached offscreen target where the C# window is blank. |
| check-render-pipeline-2d | Checks/RenderPipeline2DCheck.cs | pictures.rs, gpu.rs. Submitted fast, lit and fast paths, idle sprite and label pixels, lamp luma change. Gallery controls are hidden during capture to avoid contaminating the sample. |
| check-render-scale, check-render-scale-quality | Checks/RenderScaleCheck.cs and Checks/RenderScaleQualityCheck.cs | pictures.rs. Submitted plans and frame captures for point, linear, CAS, automatic scaling, fallback and prepass. Lines and dots alongside multiline text, two-axis luma gradients, native overlay versus whole-frame UI pixel error, and stripe readbacks compared with `checks/cas_reference.rs`. Frozen cellar with overlay at 75%, 50% and automatic scales, an unlit control and a separate brickwork probe. Independent checks/spatial_reference.rs translates Horizon/Rendering/Scaling/SpatialReference.cs for EASU plus RCAS and GSR1. checks/scaler_gpu.rs renders C# Pattern on the presentation device, checks uploaded texels, reads the output of each scaler and compares per-channel and per-pixel distances. FSR1 uses a prepass at 40%. GSR1 scales directly. |
| check-crt-resolution | Checks/RenderScaleQualityCheck.Crt.cs | pictures.rs. Flat and warped grids at 100%, 75% and 45%, cellar zoom and explicit 320 x 180 resolution. Compares logical resolution, submitted dimensions and captures. No shader-context instrumentation. |
| check-ui | Checks/UIBasicsCheck.cs | checks/ui_basics.rs. Scripted and native panels, slider handlers and show_text. |
| check-ui-layout | Checks/UILayoutCheck.cs | checks/ui_layout.rs. Grid and script templates, numeric display and both stepper targets. |
| check-ui-controls | Checks/UIControlsCheck.cs | checks/ui_controls_check.rs. Intro card, slide, fade, stagger, dropdown row hit tests and wheel, stepped sliders with exact midpoint, colour picker, RGB to HSV round trip and scripted dropdown row limit. |
| check-ui-navigation | Checks/UINavigationCheck.cs | checks/ui_navigation.rs. Menu, selection versus keyboard focus, grid, text input, stable 380 px wrapped and plain labels, long words, list reveal and three-row wheel, row click, tooltip, overlap and modal focus restoration. |
| check-ui-parts | Checks/UIPartsCheck.cs | checks/ui_parts.rs. Resize grips, drag clamps, button hit tests and scripted readout, graph, meter and segments. Readout and performance overlay loops use the optional allocator counter. Editor begin/drag/end snaps to 8 units with pointer grips disabled. TextBox button side and focus, filtering of the art picker and outside cancellation, Dialog body checkbox and modal blocking, host skin requests and linked theme options, local override, and short/tall performance columns are asserted. Keyboard input cycles through all packs and the themes of Blocks and checks applied host selections. An unknown pack must leave the picker unchanged. The host explicitly synchronizes the external theme change. Loading-screen dismissal is covered separately in the root scene tests. |
| check-ui-apple | Checks/AppleUiCheck.cs | checks/apple.rs. Spring velocity, corners, drawer, sheet, document title proxy, Escape cancellation, drag and click handling, tab reorder and tear-off. Native opt-in spring allocation probe. |
| check-ui-text | Checks/UITextCheck.cs | checks/ui_text.rs. Markup, Markdown, link hits, selection, wrapping, syntax, paste, focused editor indentation, undo, stale and current completions, prediction acceptance, Vim and Helix input. Caret movement must dismiss an explicit completion. Tab and four-space positions must align and map back to the right columns. A measured label wraps around a panel using its observed bounds and returns to its original height when released. Checks compare bold and plain advances, symbol aliases and retained Hack and Codicon atlas pixels. text_geometry.rs measures submitted editor quads across scrolling and deletion. |
| check-ui-skins | Checks/UISkinsCheck.cs | checks/ui_skins.rs. Eight reference packs, declared themes and defaults, button art or palette, panel containment, C# text contrast and click delivery. Checks cover the 24 Wanted regions, nine Icons and eleven Sized names against the C# 1.35 line limit. Resolution follows the pack icon binding and renderer sprite bounds. Global persistence and inline text rasterization are unverified. |

`gameplay2d` separately consumes `Examples/Showcase/DungeonExample.cs` assets. It embeds the original `Assets/examples/ui/dungeon_hud.layout.hor` including show_text and y-up positions. Only the script loader converts these positions. Programmatic UI positions remain y-down.

### Reports and omissions

Native `--checks` runs the catalog queue, and `--check <id>` selects one. The native exit status is the failure count. An interrupted run without a report, a scene without assertions, a timeout or failed output write produces a failure. Text and JSON include the seed, with decimal strings in JSON to preserve all u64 bits. `--seed` accepts decimal and hex. It controls gallery random streams, including hive, bursts and fluid. The C# host has no global seed flag. Native scripted UI advances per frame. The Rust physics setting of 240 Hz during checks does not guarantee 240 UI updates per second.

Native checks request 1280 x 720 during scaling, 1200 x 900 and 900 x 1000 during CRT checks. They wait for request identity and observed viewport size, with deadlines. The browser changes CSS dimensions and waits for the scene viewport. On completion or interruption the original size is requested again. Constrained and unsupported native observations are explicit skips. Allocation probes skip without native `allocation-counts`. They check the actual counts and bytes when enabled. The overlay and Readout paths may still allocate and fail. No allocation result has been collected. The omitted cases in the table are coverage gaps outside the assertion counts. The native PTY has no browser equivalent. GPU observations use submitted frame data and asynchronous callbacks with timeouts. After the port phase, validate report failures and skips, asset resolution, detached surface recovery, frame timing and screenshot regions on both hosts before comparing output. No vendor upscaling, 3D or ray tracing is covered.

### Isolated verification paths

For later runtime verification, `scripts/verify-gallery.ps1 -Execute -Executable <absolute-path-to-gallery2d.exe>` defaults to all 16 Rust checks and starts one process per case in separate directories below `target/gallery-runs/<guid>`. Select a subset with `-Cases` and set `-Seed`, `-Resolution` and `-Seconds` as needed. Each run keeps stdout, stderr and both reports. The script requires positive assertion counts, a matching id and seed, complete totals, zero failures and zero skips. Use an allocation-counts binary for the UI parts case. No runtime verification was performed.

Native acrylic_bank, sales_dashboard and hello_desktop_app use application pacing and the common capture schedule. Pass `--quit-after <seconds>` or `--shot <file> --after <seconds>` as separate arguments. AcrylicBank and SalesDashboard use the reference card, rail, toolbar and border colors and premultiplied native Acrylic clear. Host translucency remains unverified.

### Particle and pixel-art comparisons

Town, Village and Dungeon each request one world unit per lighting cell as in the C# showcases. The lighting pipeline uses LightCells when lights or AO are active. The per-pixel pipeline check retains its original settings. Village uses the reference shadow softness of five world units.

In Fluid and Town, the fixed world publishes collider shapes, moving bodies and impulses through a particle feed. Draw uploads new drops into the resident ring and advances it through `GpuPhysicsParticleBridge::simulate_feed` in substeps of at most 1/120 s. Each draw uses the latest collider snapshot for all its substeps. The shared simulator goes to presentation without a second gravity step. Village stages only new fireflies on the CPU and requests the standard compute step and emissive pass. All three submit through the common particle renderer.

For later runtime comparison, keep the scene HUD and stdout or browser console alongside the capture. `pending` means the scene has yet to submit a nonempty pool. `GPU physics` means collision compute owns rain motion. `GPU compute` means presentation owns firefly motion. `CPU` identifies fallback and the log reports its cause. Replacing a device starts a fresh GPU pool and logs discarded slots. Rain resets its write cursor and uploads pending emissions to the replacement bridge. Fireflies restart from the next staged emission. Both omit empty pools and create each submission from the current simulator. A previously live pool is not replayed. Slot counts include expired particles and are never used as live counts. A submission does not confirm successful draw or collision response.

The following are future interactive commands from the Rust root, using a previously built gallery executable. For the browser use `?example=gallery2d&scene=fluid&seed=0x5eed` and substitute the other scene IDs.

```powershell
.\target\debug\examples\gallery2d.exe --scene fluid --seed 0x5eed
.\target\debug\examples\gallery2d.exe --scene town --seed 0x5eed
.\target\debug\examples\gallery2d.exe --scene village --seed 0x5eed
```

In Fluid, drop a crate with B, fire a shockwave with Space and stop emission with R. In Town, compare rain above roofs and under shelter, then stop emission with R. In Village, advance to night with N outside near the pond. Observe upward drift and expiry. Record any backend transition separately from the pixel comparison. No such observations have been made.

### Native opt-in groups for later verification

`./scripts/verify.ps1 -Gpu -Backends vulkan,dx12` selects 60 named cases across eight groups per backend. Canvas (3), effects (11), light cells (7), lighting materials (6), pipeline (4), adapter paths (25), particles (1) and shared physics simulator (3) use exact libtest filters. The runner scopes `WGPU_BACKEND` and `HORIZON_GPU_TEST=1` to these calls. The canvas log must identify the requested backend. A failed process, skip diagnostic, missing test or mismatched pass count fails the step. Use `-Package horizon-physics2d` to isolate the physics group, which does not print the canvas adapter identification. PTY, language servers, debugger adapters, platform discrepancies and timing workloads stay outside the GPU group. The default static mode does not invoke these native tests.

The root `adapter_paths` integration target uses `--all-features` and 25 exact names from its four modules (9 canvas, 3 effects, 4 particles and 9 pipeline). The names were checked against the ignored declarations. The GPU inventory also includes the retained Canvas fade and deferred coverage tests, seven LightCells cases, six material highlight and receiver tests, the pipeline restore and conditional material replay cases and all three `gpu_shared_simulator` device cases. The runner checks GPU-labelled ignored declarations under the selected packages' src and tests directories against the explicit case names. Unlisted cases fail inventory review and never become automatic test inputs. This check recognizes Rust `#[ignore = "..."]` reasons mentioning GPU, WebGPU or HORIZON_GPU_TEST. Keep those labels when adding adapter tests.

Deferred Windows commands from the Rust root, for execution only in the runtime phase. The first isolates the shared simulator. The second runs LightCells and materials. The third adds Canvas, effects and the main pipeline. The last runs the complete inventory, including particle compute. These are alternative scopes. Use a separate log directory for each run to preserve the summaries.

```powershell
.\scripts\verify.ps1 -Gpu -Package horizon-physics2d -Backends vulkan,dx12 -LogDir target\verify-physics
.\scripts\verify.ps1 -Gpu -Package horizon-lighting -Backends vulkan,dx12 -LogDir target\verify-lighting
.\scripts\verify.ps1 -Gpu -Package horizon-graphics,horizon-lighting,horizon -Backends vulkan,dx12 -LogDir target\verify-pixels
.\scripts\verify.ps1 -Gpu -Backends vulkan,dx12 -LogDir target\verify-gpu
```

For later terminal verification, open `gallery2d.exe --scene terminal` on native. Hover a path containing spaces over the terminal and move over the controls. Confirm the border clears on leave or cancellation. A drop over the terminal should put a quoted path and trailing space at the prompt with no Enter. Do not execute the text. A drop on chrome or outside the pane should leave the prompt unchanged. Browser drops provide bytes and names only. No sample writes them to disk to manufacture a terminal path.

### Runtime preparation snapshot

On 2026-12-20 the Windows machine reported 12 logical processors, about 32 GiB RAM, an RTX 3060 with driver 32.0.16.2114 and about 32.4 GiB free on D and 108.6 GiB on C. The Rust root's native debug directory held about 8.6 GiB and its Wasm target directory about 5.7 GiB. These are existing caches. Additional linking and packaging space is unknown. Run batches serially and check free space between batches. The web packager now respects CARGO_TARGET_DIR. See [subsequent browser runs](web-verification.md) for the isolated C drive build.

The native and Wasm Rust target directories, MSVC 14.51 x64 linker, Windows SDK 10.0.26100.0 and local wasm-bindgen CLI installation matching Cargo.lock 0.2.130 were present. This snapshot preceded the hardware Edge runs. The native GPU groups require a working driver for each selected API. Browser tests require a WebGPU-capable browser and a secure origin or localhost.

The original native and browser commands from the Rust root follow. The native test command leaves ignored groups disabled. Packaging checks the outputs of each of the ten browser matrix entries. Browser execution is separate and follows the [browser workflows](../../web/README.md#browser-workflows).

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
.\scripts\verify.ps1 -Test -Jobs 4 -LogDir target\verify-native
.\web\build.ps1 -All
```

The previous cached gallery-only type checks took 27.20 s native and 19.25 s Wasm, including any lock waits. They do not estimate build, GPU or packaging time. The default isolated gallery runner allows 240 s plus 30 s per process, up to 72 minutes of process waits for 16 cases. The GPU runner has no per-suite timeout. No runtime or packaging duration has been measured here.

The gallery terminal currently has no settings consumer for `terminal_minimap`. No new settings sample was introduced.

### Compiler evidence

From `horizon/rust` with `%USERPROFILE%\.cargo\bin` first on PATH, the root package was checked using the following commands. Both commands finished successfully with warnings on 2026-12-20 after the sprite atlas, tile map, UI parts, desktop deadline, transition and scene workflow changes. Neither command executes a test or starts an example.

```powershell
cargo check --tests --examples --message-format short
cargo check --target wasm32-unknown-unknown --tests --examples --message-format short
```

Additional checks passed for `cargo check --features allocation-counts --tests --examples --message-format short` and the ten rows of `web/examples.csv` with `cargo check --target wasm32-unknown-unknown --no-default-features --features <comma-separated features> --example <example> --message-format short`. The shell and PowerShell packagers share this matrix. The rows were checked separately as the shared crates changed. Earlier attempts hit transient compiler failures in the graphics, HIDL, tooling and dialog code. Each passing rerun refers to its own compilation snapshot.

The particle and LightCells follow-up was scoped to gallery2d and gameplay2d. Both target-specific checks below passed. The gallery was checked again after terminal routing. PowerShell parsing succeeded for the GPU runner, which was not executed. The root gameplay feature enables the physics GPU bridge on both targets. The gallery keeps editor, audio and tools in addition to the gameplay2d features. Gamepad is explicit for both browser targets because default features are disabled. The other eight rows retain their earlier compiler evidence.

```powershell
cargo check --example gallery2d --example gameplay2d --message-format short
cargo check --features gameplay,assets,effects --example gallery2d --example gameplay2d --message-format short
cargo check --target wasm32-unknown-unknown --features gameplay,assets,effects --example gallery2d --message-format short
cargo check --target wasm32-unknown-unknown --no-default-features --features assets,gameplay,effects,editor,audio,tools,gamepad --example gallery2d --message-format short
cargo check --target wasm32-unknown-unknown --no-default-features --features assets,gameplay,effects,gamepad --example gameplay2d --message-format short
```

To reproduce the complete source matrix later, run the following from the Rust root. The matrix is maintained in [web/examples.csv](../../web/examples.csv).

```powershell
foreach ($row in (Import-Csv .\web\examples.csv)) {
    $features = $row.features.Replace('+', ',')
    cargo check --target wasm32-unknown-unknown --no-default-features --features $features --example $row.example --message-format short
    if ($LASTEXITCODE -ne 0) { throw "Failed to check $($row.example)" }
}
```

The source audit counted 41 Rust entries and 43 C# entries, 39 shared. All Rust selector source paths exist, and all 16 Rust check IDs occur once in the default verification list. The extra `check-particles` is for Rust regression coverage only. The gallery checks share the same embedded art and shader consumers as the examples where listed. Source correspondence does not establish equal frame costs or equal pixels. PowerShell parser, Bash syntax, inline ES module syntax and rustfmt checks apply to the changed files only.

## 5. Assertion map

| Reference family | Rust assertion source | Missing observation |
| --- | --- | --- |
| SceneReplacement, Entity, FixedStepClock, LoopTimingWait, PlatformInput | `tests/runtime.rs`, `tests/reference_runtime/{fixtures,lifecycle,fixed_step}.rs` and engine tests. `tests/scene_replacement.rs` covers failed draw, rejected validation, successful warmup, held load activation, CLI deadlines, HIDL replacement and feature-gated local bridge reload and detach. `tests/document_tabs.rs` exercises accepted and declined host drag handoff. `tests/gallery_input.rs` feeds timed mouse, modifier, Unicode and cancelled touch sequences to the gallery observer. | Concurrent host, actual presentation and timing. |
| BodyGravity, CharacterController, OneWayPlatform, TileMapRooms, HIDL fixtures | Physics and tile map crate tests, gallery probes and physics | Full solver and fixture equivalence, rotated and moving colliders. |
| Core timing, camera, content, audio, input, localization, tween and lighting | Crate and engine regression inventory in [engine.md](engine.md), section 4 above | Physical devices, audio output, power policy and browser permissions. |
| Rendering, CRT, CAS, RenderScalePlan and surface | `examples/gallery2d/{pictures,surface,gpu}.rs` and pipeline tests | See the scoped scale and quality readbacks below. Those runs alone do not establish CRT or surface restore behavior. |
| UI controls, settings, text, prediction, modal editing, terminal, touch and skins | [ui.md](ui.md), `examples/gallery2d/checks/`, gallery harness | IME, full cross-file actions, automatic language completions on Ctrl+Space, global skin version and persistence, layout kind enumeration, cache invalidation and idle terminal wake. |
| Desktop sample workflows | `tests/desktop_workflows.rs`, `tests/document_tabs.rs`, HelloDesktopApp example tests | HIDL typed control binding, transfer conservation, dashboard filtering, monitor graph, task codec, document rollback, order and focus have unexecuted test sources. Native window, shell and clipboard outcomes require live checks. |

## 6. Deferred execution

1. Recheck integrated workspace and platform features at the same revision, then run the unit and integration suites once authorized. Compile errors are blockers distinct from failed or skipped assertions.
2. Run the native checks with and without allocation instrumentation. Retain text and JSON, inspect each failure and skip, and verify nonzero error exits. Run hardware-gated captures on an actual adapter.
3. Package the browser matrix, inspect artifacts and serve over a secure origin. Check staged assets, hidden-tab behavior and WebGPU errors. A browser run requires terminal state and the JSON report. A page that only initialized has no passing evidence.
4. Exercise the section 3 workflows, recovery and host exceptions. Record actual platform, features, adapter, seed and artifacts. Complete [comparison prerequisites](comparisons.md) before interpreting any timing.

## 7. Design differences

The Rust engine uses deferred commands and registered component factories. Desktop and browser examples share input and scene code. Browser drops provide bytes and names. Application persistence goes through PlatformStorage where appropriate. CLI seed and extra sprite counts are Rust controls. Separate host limits from parity gaps and keep the allocation counter out of timing baselines.


### Focused gallery readbacks, Windows x86_64, seed 24301

The focused debug executable came from `cargo build --locked --example gallery2d` under `%LOCALAPPDATA%/HorizonNativePhase1`. Each case ran at 1600x900 in its own process under the desktop mutex. Local artifacts under `%LOCALAPPDATA%/HorizonGames/gallery-scoped/` include report.txt, report.json and stdout.log. The direct process runs also recorded exit.txt. These are individual revisions in a shared checkout.

* `76fed8dea4174e548aceda09b1f39715` retained the first navigation 42/44 and text 43/44 failures. The list missed reveal and wheel expectations. Bold measured the same width as plain.
* `8dccdb47a11c4269b2204870aa81b650` produced passing scale reports but Windows PowerShell lost the process exit codes. The next run collected those codes directly.
* `c6b5885ea5674cc8886875bb4c5f7f80` passed scale 475/475 and quality 214/214 with exit 0 and zero skips. Every tested FSR1 and GSR1 texel was within two byte values of the independent CPU result. The C# GSR1 threshold counts channels within 3/255. The gallery additionally requires 98% of pixels within 3/255 in all channels. Direct GSR1 from 18x9 to 40x20 at implicit default (0), 0, 0.5 and 1 measured 24/255 maximum RGB change from the GPU bilinear pass, within the 23/255 correction cap plus two levels of rounding. Each matched all 800 pixels against the CPU reference within 2/255.
* `5766e095cd2246978d14322a85873fa5` passed navigation 44/44 with exit 0. Text 47/49 matched 303 interior quads moving exactly one line, 18 px. Deletion exposed repeated minimap material keys, and bold width remained equal to plain. The shared font capture counted 2864 Hack and 1094 Codicon bright pixels both before and after reacquisition.

These runs do not establish WebGPU runtime parity for the new spatial modes.

### Focused Windows rerun on 20 December 2026

Native debug captures and reports under `%LOCALAPPDATA%/HorizonGames/gallery-scoped/b9b4a1ed6f1a4f66abb129051796e371` recorded exit 0 and zero skips for navigation 44/44, text 49/49, render scale 549/549 and quality 214/214. Navigation moved three rows (72 px). Bold width reached 58.292576 px against plain 56.64258 px. A one-line scroll moved 303 matched editor quads by exactly -18 px. Selection removal matched 1,462 quads, maximum displacement 21.144 px against 23.144 allowed. Reacquiring the font resources retained 2,864 bright Hack pixels and 1,094 Codicon pixels. Scale checks include byte-for-byte identity and explicit bilinear fallback for FSR1.

The three spatial reference tests and two sorted, filtered, scrolled table popup tests passed with `cargo test --locked -p horizon --example acrylic_bank --example sales_dashboard --example gallery2d --message-format short -- live_table_tests spatial_reference`. The scoped wasm32 check compiled the example code. Browser execution remains separate.
