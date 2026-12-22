# Phase 1 source readiness: independent static review (status reconciled 2026-12-20 19:10 SAST)

> **Reconciliation note (2026-12-20 ~19:10 SAST):** The original 12:30–12:45 static review is preserved below verbatim in **Historical snapshot (12:42 SAST)**. Live-tree re-check found that **7 of the 10 original blockers are resolved/superseded**, **1 remains open**, **1 is partially superseded (platform-unavailable)**, and **new post-18:14 integration gaps** now dominate. Current actionable release status lives in [`readiness.md`](readiness.md) and [`opt-in-inventory.md`](opt-in-inventory.md) — do not maintain a duplicate release ledger here.

## Live-tree reconciliation of original 10 blockers (19:10 SAST)

| # | Original 12:42 blocker | Current status (verified in tree) | Exact live path / evidence |
| --- | --- | --- | --- |
| 1 | No compile evidence for revision | **SUPERSEDED (needs fresh freeze for post-18:14 edits)** | Freeze 2 (`native-frozen-20261220-180647`) passed static 17/17 + 3 N/A at 18:08 SAST, but edits landed after 18:14 SAST. |
| 2 | `gamepad` off in default & web rows | **RESOLVED** | `Cargo.toml:52` includes `"gamepad"` in `default`; `web/examples.csv` includes `+gamepad` for `gallery2d` and `gameplay2d`. |
| 3 | `verify-gallery.ps1` skips 6 of 16 checks | **RESOLVED** | `scripts/verify-gallery.ps1:6-9` now lists all 16 checks. |
| 4 | `check-particles` has no C# baseline | **STILL OPEN** | `Horizon.Testing/Checks/ParticlesCheck.cs:21,40` exists and is only self-referenced; still unregistered in `Horizon.Testing/Host/TestCatalog.cs`. Keep excluded from paired `compare-2d` results. |
| 5 | `input/art.png` and `transitions/art.png` missing | **RESOLVED** | Embedded via `include_bytes!` in `examples/gallery2d/examples2d.rs:1130` and `examples/gallery2d/lessons.rs:339`. |
| 6 | `horizon-syntax` only 3 TextMate grammars | **SUPERSEDED (engine caveats remain)** | `crates/horizon-syntax/grammars/vscode/` now ships 51 grammar dirs (179 files), loaded by `crates/horizon-syntax/src/registry.rs`. Remaining caveat: `textmate_regex.rs` limits vs Oniguruma native regex (no recursion/conditionals/unbounded lookbehind). |
| 7 | Terminal smart blocks/minimap/ligatures/dropped paths missing | **SUPERSEDED (partial design deltas)** | Implemented across `crates/horizon-terminal/src/{smart_blocks,minimap,dropped}.rs` and `crates/horizon-ui/src/terminal_widget/{features,ligatures}.rs`. Remaining deltas: `TerminalLigatures` relies on font shaping (no C# OpenType table data; Cascadia Mono lacks programming ligatures); `LocalTuiHost` denies by default (`kill` returns `false`, self-process only). |
| 8 | `web/examples.csv` has only 7 rows | **RESOLVED (3 examples still outside default set)** | `web/examples.csv` now has **10** rows (`three_body`, `editor_tools`, `gameplay2d` added). `dock_workspace`, `document_tabs`, `surface_probe` remain N/A outside `-WasmExamples all`. |
| 9 | `catalog.rs` names nonexistent `checks/ui_controls.rs` | **RESOLVED** | `examples/gallery2d/catalog.rs:657` now names `"checks/ui_controls_check.rs"` (`examples/gallery2d/ui_controls.rs` at line 307 also exists). |
| 10 | Mobile hosts have no Rust counterpart | **PARTIALLY SUPERSEDED (external SDK unavailable)** | `mobile/android/` and `mobile/ios/` exist as standalone workspace crates outside root `Cargo.toml` (holding the only `unsafe`). No Android NDK / Xcode / device runtime evidence ([`mobile.md`](mobile.md)). |

## High-impact remaining gaps by domain (live tree, 19:10 SAST)

Distinguished strictly as **Missing production code / unwired**, **Untested live support**, or **Unavailable platform / OS restriction**.

| Domain | Classification | Concrete gap & exact C# / Rust refs |
| --- | --- | --- |
| Graphics / presentation | **Missing wiring** | `RenderScaleEnvironment` & `RenderScaleStepper` (`src/presentation/scaling/{environment,stepper}.rs`) have 0 refs in `src/platform.rs` and `src/pipeline2d.rs`. Note: `src/graphics_menu/prefs.rs:125-133` already maps `Adaptive => "Adaptive"` (sibling doc [`scale-policy.md`](scale-policy.md) line 54-55 is stale). `src/graphics_menu/rows.rs:196-198` still folds `Adaptive` into index 3 with `Density`. |
| Graphics / upscaling | **Missing production code** | No custom `ISpatialUpscaler` runtime trait/shader pass; `HORIZON_UPSCALER=custom` falls back honestly to CAS/bilinear. |
| Graphics / backend | **Platform/driver limit** | OpenGL (`wgpu-hal 31.0.1` GLES) reports `type=Other` -> `Unverified` under strict hardware check ([`native-host.md`](native-host.md)). Single-run Vulkan+DX12 GPU matrix predates post-17:08 edits. |
| Asset / scene | **Intentional divergence / parity check** | `horizon-tilemap` object-layer `one_way` OR-extension diverges from C# `TileMap.BuildColliders` (`oneWay = false` on object layers). `horizon-atlas` external Aseprite tilesets are an extension beyond C# `AsepriteDocument.cs`. 8 `horizon` doctests (assets2d/components2d/loading) stay `ignore`d. |
| UI / editor / controls | **Partial delta + untested live** | `CodeEditor` completion popup uses capped 360 px width / 20 px rows vs C# skin widest-item calc; `NotificationFeed` full C# `MotionTime` parity for arrival/fade/ring incomplete; `notify:{id}:haptic:alignment` needs host wiring; native OS IME composition unverified; `document-tabs` lacks cross-process reopen (no C# counterpart) and Explorer hand-off (`open_document_folder`). |
| Input / host / desktop | **Untested live** | `tests/native_window_contracts.rs:171` (`owned_window_smoke`) newly added after freeze 2; DX12 19/19 desktop matrix passed, Vulkan/default 19-workflow matrix not yet run; 4 earlier `owclient.dll+0x13518c` (`0xc0000409`) overlay crashes unattributed; live OS driver reset, physical HDR, multi-monitor DPI transitions, physical title-bar click unverified. |
| Terminal | **Missing production code / delta** | `crates/horizon-terminal/src/tui/host.rs` `LocalTuiHost`: `kill` always `false`, `processes` self-only (no OS process enum); `TerminalLigatures` has no C# OpenType table data; Unix PTY untested. |
| Bridge / tooling | **Missing production code + untested** | `horizon-bridge`: no editor-side server (Hex), no debugger/hot-reload/gizmo/entity-edit/scene-tree messages, no Unix transport, `CancelIoEx` impossible under `#![forbid(unsafe_code)]`, admission-cap race on last slot, >16 simultaneous pipes untested. `tooling_transport::native_debug_adapter_lifecycle` does not assert breakpoints/stepping/variables. |
| Mobile / OS-specific | **Unavailable platform** | Android NDK (`oboe-sys`), Xcode/iOS SDK (`coreaudio-sys`), Mac/Wayland/Win32 OS-specific services (`Horizon.Tests/Platform/{Mac,Wayland,Win32}*`), Oniguruma native regex, CLR GC metrics in `SystemMonitor`, OS compositor Acrylic/Mica proof, Wasm `allocation-counts` (3 skipped gallery probes), native PTY/`cpal`/secondary OS windows in browsers. |

## Spurious / broken claims flagged during live review

- **`horizon-scripting` / `nethost` / `docs/coverage/scripting.md`:** Does NOT exist anywhere in `horizon/rust` (`crates/` has 22 crates; zero hits in `.rs`/`.toml`/`.ps1`/`.sh`/`.csv`; `scripting.md` absent). Removed from [`opt-in-inventory.md`](opt-in-inventory.md).
- **`scale-policy.md:54-55` (sibling note, untouched here):** Claims `src/graphics_menu/prefs.rs:103` maps `Adaptive` to `"Density"`. Live `prefs.rs:125-133` maps `Adaptive => "Adaptive"`.
- **`horizon-graphics` `Font::cascadia_mono` doc comment (cited in `terminal.md:119`):** Says font has `calt` programming ligatures; shipped Cascadia Mono does not.

---

## Historical snapshot (2026-12-20 12:30–12:45 local, preserved verbatim)

Audited 2026-12-20 12:30 to 12:45 local, against the live tree. Method: reading and `grep` only. No build, `cargo check`, test, app, GPU or browser ran, and no file other than this one was written. The other coverage notes ([engine](engine.md), [ui](ui.md), [reference](reference.md), [comparisons](comparisons.md), and the topic notes) were read for their claims and each claim used below was re-read in source. Class counts, earlier reports and "compiles" were not taken as parity.

Scope: C# `Horizon/` 2D, `Horizon.UI/`, `Horizon.Testing/`, `Horizon.Tests/` and the non-3D `samples/` against `horizon/rust`. Excluded: 3D, ray tracing, upscaler vendors, Hex, and the separate HIDL project (the v1 compatibility crate `horizon-hidl` is only cited).

### 1. Readiness in one paragraph (12:42 snapshot)

The production routes now exist for almost everything the earlier notes listed as missing (presentation and post effects, audio host hooks, physics auto-step, tilemap component, loading, `FetchSource`, hidl library, GPU lighting in `hello_game`). What blocks release to testing is not a missing engine feature. It is (a) no compile evidence that is newer than the tree, (b) a default feature set that turns off a whole input class, (c) the test harness covering fewer checks than the catalog, and (d) a handful of C# behaviors with no Rust code at all (terminal extras, VS Code grammars, two example pictures, mobile hosts). Nothing is runtime-verified anywhere.

In-flight evidence: 235 `.rs` files under `horizon/rust` (excluding `target`) changed in the last 60 minutes and 273 in the last 4 hours (horizon-ui 54, gallery2d 25, horizon-hidl 21, horizon-graphics 18, horizon-physics2d 17, horizon-bridge 11, horizon-tooling 9, horizon-atlas 9, horizon-tilemap 8, `src/assets2d` 5, editor_tools 4). Every "passed `cargo check`" statement in the other notes predates part of that. Treat them as history, not as the state of this revision.

### 2. Current source blockers (12:42 snapshot, ranked — see table above for current status)

Each fix is a separate file set so owners do not collide. C# paths start at `horizon/`, Rust paths at `horizon/rust/`.

| # | Blocker and strongest evidence | C# reference | Rust location | Disjoint suggested fix |
| --- | --- | --- | --- | --- |
| 1 | **No compile evidence for this revision.** 235 files changed within the hour; `target/verify/summary.txt` from the last static pass predates it. `reference.md` section 4 and `ui.md` quote passing checks from earlier revisions. | n/a | `scripts/verify.ps1` | Stop edits, run `scripts/verify.ps1 -Static` once, and accept only a `summary.txt` newer than the newest source file. Record every FAIL by owner from `static-diagnostics.txt`. A process step, no code change. |
| 2 | **Physical gamepads are off in every default build.** `gamepad = ["horizon-input/hardware"]` is not in `default` (`Cargo.toml:52,59`); the host polls pads only under `#[cfg(feature = "gamepad")]` (`src/platform.rs` 1077, 1086, 1162, 1209, 1380, 1680); `web/examples.csv` gallery row has no `gamepad`. Gallery `gamepads`, the town and village showcases, and `src/desktop/commands.rs:102` (`gamepads: cfg!(feature = "gamepad")`) all see no hardware pad in the shipped configuration. Keyboard and virtual pads still work. | `Horizon.Testing/Examples/FirstSteps/GamepadExample.cs`; `Horizon.Tests/Core/InputManagerGamepadsTests.cs`, `QueuedGamepadTests.cs` | `Cargo.toml` (`[features]`), `web/examples.csv` | Add `gamepad` to `default` (or to the gallery and sample rows), and add it to the browser rows so the Gamepad API path is built. Then record that `static-wasm-example-*` still passes. |
| 3 | **The runtime harness skips 6 of the 16 Rust checks by default.** `scripts/verify-gallery.ps1` `$Cases` lists 10 ids; absent are `check-ui`, `check-ui-layout`, `check-surface`, `check-render-scale`, `check-render-scale-quality`, `check-crt-resolution`. Nothing says the omission is intended. | `Horizon.Testing/Checks/{UIBasicsCheck,UILayoutCheck,SurfaceCheck,RenderScaleCheck,RenderScaleQualityCheck(.Crt)}.cs` | `scripts/verify-gallery.ps1` | Add the six ids (give the resize-driven ones a longer `-Seconds`) or print the omitted ids and the reason. A script-only change. |
| 4 | **`check-particles` has no C# baseline.** `Horizon.Testing/Checks/ParticlesCheck.cs` (111 lines) exists but is not in `Host/TestCatalog.cs` and nothing constructs it (grep over `Horizon.Testing` finds no reference outside the file), so `Horizon.Testing --checks` never runs it. `reference.md` section 4 words it as "for the separate C# check". | `Horizon.Testing/Checks/ParticlesCheck.cs`, `Host/TestCatalog.cs` | `examples/gallery2d/catalog.rs` (`CheckParticles`), `docs/coverage/reference.md` | Register the C# check (C# owner's decision) or state in `reference.md` that it is Rust-only, and keep it out of `compare-2d` paired results. |
| 5 | **Two example pictures are not in the Rust build.** Of 73 files in `Horizon.Testing/Assets`, only `examples/input/art.png` and `examples/transitions/art.png` are not referenced anywhere in Rust source. C# loads them at `Examples/FirstSteps/KeyboardMouseExample.cs:103` and `Examples/Game/TransitionsExample.cs:67-69`. Rust `input` and `transitions` therefore draw substitutes, which `reference.md` already calls "simplified artwork". The two examples cannot be called equal. | as left | `examples/gallery2d/{examples2d.rs,lessons.rs,art.rs}` | Embed both files with `include_bytes!` and draw them as C# does. Then the "Shape shader and pointer art differ" and "simplified artwork" caveats can shrink. |
| 6 | **Syntax colouring is a different engine for 15 of 18 languages.** C# registers VS Code's grammars through TextMateSharp and Oniguruma (`Horizon.UI/Horizon.UI.csproj:41`, `Scripting/CodeLanguages.cs`). Rust registers three TextMate grammars (D, TOML, HIDL: `crates/horizon-syntax/src/registry.rs:82-84`) and colours the other 15 `Language` variants with hand lexers; `textmate_regex.rs` refuses recursion, conditionals and unbounded lookbehind, with a 50,000 step budget and 4,096 backtracks. Token scopes, and so theme colours, will differ for Rust, C#, JSON, Markdown, Python and the rest. | `Horizon.UI/Scripting/{CodeLanguages*,TextMateHighlighter,SyntaxScopes}.cs`; `Horizon.Tests/UI/{TextMateHighlighterTests,CodeLanguagesFilesTests,ColouringAgainTests,DGrammarTests,TomlGrammarTests}.cs` | `crates/horizon-syntax/src/{registry,lib,textmate_regex}.rs` | Ship the grammar JSON for each `Language` and compare scopes on a fixture per language, or declare hand lexers the product choice and drop the TextMate parity claim from `ui.md`. |
| 7 | **Terminal features with no Rust code.** No hit in `crates/horizon-terminal/src` or `crates/horizon-ui/src/terminal_widget*` for smart blocks, minimap, ligatures or dropped paths. Partial or in flight: profiles, secrets, symbols and intellisense (a new `intellisense/` module). | `Horizon.Terminal/{TerminalSmartBlocks,TerminalLigatures,TerminalDroppedPaths}.cs`, `TerminalView.Minimap.cs`; `Horizon.Tests/UI/{TerminalDroppedPathsTests,TerminalTuiTests,TerminalFileKnowledgeTests}.cs` | `crates/horizon-terminal/src/`, `crates/horizon-ui/src/terminal_widget/` | Port in that order: dropped paths (small, testable), smart blocks, ligatures, minimap. Or list them as not in phase 1. |
| 8 | **Browser matrix is narrower than the claims.** `web/examples.csv` has 7 rows. `examples/three_body.rs` (wasm arms at 610, 903) and `examples/editor_tools.rs` (675, 740) have browser code but no row, so `verify.ps1` reports them N/A, while `reference.md` section 3 says ThreeBody saves in the browser. `gameplay2d` is only reachable through the gallery. | `samples/ThreeBody/*` | `web/examples.csv`, `web/build.{ps1,sh}` | Add rows with the feature list each example needs (derive it with one `cargo check --target wasm32-unknown-unknown` per row), or delete the browser claim. |
| 9 | **Selector text points at a file that does not exist.** `catalog.rs` names `checks/ui_controls.rs`; the file is `checks/ui_controls_check.rs`. It is the only one of the catalog's Rust and C# source strings that does not resolve. | `Horizon.Testing/Checks/UIControlsCheck.cs` | `examples/gallery2d/catalog.rs` | Fix the string. |
| 10 | **Mobile hosts have no Rust counterpart and no tracking.** C# has `Horizon.Platform.Android`, `Horizon.Platform.iOS`, `Horizon.Testing.Android/iOS` (with `Checks/DeviceChecks.cs`) and `Horizon.Android.Probe`. Rust has no Android or iOS entry point or package, and no coverage note lists the gap (`android` appears only in an unrelated `system_monitor` row). | `Horizon.Testing.Android/README.md` | none | Decide whether phase 1 includes mobile. If not, add a line to `reference.md` section 2. |

Not listed as blockers because they are already stated honestly in the other notes: WebGPU readback and blend fidelity, device-loss recovery, IME, bidi and inlay layout, platform pickers, and every runtime-validation item in section 7.

### 3. Reconciliation of the gallery and check counts (12:42 snapshot)

Counted live at 12:42 from `Horizon.Testing/Host/TestCatalog.cs` and `rust/examples/gallery2d/catalog.rs` (by `Level`).

| Group | C# | Rust | Shared | Only in C# | Only in Rust |
| --- | ---: | ---: | ---: | --- | --- |
| Examples (levels below Checks) | 26 | 25 | 24 | `meshes`, `pathtraced` (3D) | `render-scale` |
| Checks | 17 | 16 | 15 | `check-geometry-visibility`, `check-environment-probe` (3D) | `check-particles` |
| Total ids | 43 | 41 | 39 | 4, all 3D | 2 |

`reference.md` (25 examples, 16 checks, 39 shared) and `comparisons.md` (43 C# ids, 41 Rust ids, 24 shared examples) are both right and agree. The only wording to correct is that `check-particles` is Rust-only because the C# class is unregistered (blocker 4), not because C# has a "separate" check. Further 3D entries outside the catalog, all out of scope: `Checks/FoliageVisibilityCheck.cs` (1,577 lines, `Program.cs:76` `--foliage-check`), the standalone `--geometry-visibility` and `--probe-gpu` modes (`Program.cs:68-81`). `Horizon.Testing --checks` has no id filter and queues all 17 Checks-level scenes including the two 3D ones (`TestHost.cs:282`), which `matrix.psd1` `CSharpChecks3D` already keeps out of 2D results. No Rust catalog entry sets `unsupported`, so the "explicit unsupported scene" path (`unsupported.rs`) exists but is unused.

### 4. 3D and other out-of-scope C# items seen in this review (12:42 snapshot)

Samples with 3D code: CrateStack, FirstPerson, House, KineticGallery, LightLab (and LightLab.Tests), MarbleLab, Meadow, VehicleDepot, Workshop (and Workshop.Tests). In scope and ported: HelloGame, HelloDesktopApp, AcrylicBank, SalesDashboard, SystemMonitor, ThreeBody (planar; no 3D symbols in its 22 files). Test classes under `Horizon.Tests/{Rendering (3D), Physics (3D, Bepu), Foliage, Weather, Navigation, Gameplay (exploration)}` are out. `PathTracedLighting2D` and the C# GPU frame history are ray or tooling adjacent and have no Rust name; not counted as blockers.

### 5. Where the Rust side was thin against C# tests (12:42 snapshot; counts are rows, not parity)

| Family | C# `[Fact]`/`[Theory]` | Rust `#[test]` | Reading |
| --- | ---: | ---: | --- |
| `Horizon.Tests/UI` (all) | 1,063 | `horizon-ui` 302 | Largest gap at 12:42 (expanded significantly since; see freeze 2 totals in `native-frozen.md`). |
| `Core` | 291 | `horizon-core` 25 + root 127 | Mostly engine behavior, partly Win32/Unix process tests. |
| `Platform` | 217 | `src/desktop` 0, `src/secondary` 4, `src/platform.rs` 8 | `src/desktop` is about 8,000 lines with no unit tests. A large part of C# `Platform` is genuinely OS specific (section 6). |
| `Scripting` (HIDL 109) | 258 | `horizon-hidl` 136, `horizon-tooling` 14 | HIDL has real tests. LSP and DAP files (about 150 rows) face 14 Rust tests plus `ui` transport tests. |
| `Content` / `Audio` / `Input` | 29 / 31 / 28 | 9 / 20 / 26 | Content is the thinnest. |
| Modules with no test | | `src/loading`, `src/sound.rs`, `src/scene2d.rs`, `src/presentation*`, `src/pipeline2d/*` (3 in `pipeline2d.rs`), `horizon-lighting` 0 | C# `RenderPipeline2DTests`, `AutomaticRenderScaleTests`, `SpatialUpscalerTests`, `SystemEmojiFontTests`, `WorkSchedulerTests` were not named at 12:42 (note `tests/render_scale_policy.rs` now covers 31 scale-policy tests). |

### 6. Genuine OS or target restrictions (not missing production code)

Biometrics, haptics, Mac services, gestures, dialogs and caption actions, Windows backdrop and shell, Wayland title bar, Vulkan device status, Win32 IME and power (all under `Horizon.Tests/Platform/Mac*`, `Win32*`, `Wayland*`); native PTY and `cpal` audio in a browser; secondary OS windows in a browser; momentum scroll phases winit does not report; file paths on a browser drop; CLR metrics in `SystemMonitor` (Rust shows frame time and CPUs); native allocation counters on wasm; Oniguruma native regex.

### 7. Limits of the 12:42 snapshot

Read from source at 12:30 to 12:45 on 2026-12-20 while hundreds of files were changing. No result here says anything about visual fidelity, throughput, interaction, device behavior or browser behavior. Name and `grep` evidence shows the absence of a construct, not a difference in its behavior.
