# 2D parity crosswalk: C# Horizon against the Rust port

For the December 20 assertion review, frozen run and isolated reproduction, see the [review snapshot](crosswalk/review-snapshot.md). The original inventory below retains its earlier scope and counts.

This is the reading of the generated data in [crosswalk/](crosswalk/). The tables are in [crosswalk/report.md](crosswalk/report.md) and are rewritten by `scripts/coverage-2d.ps1`; this file is written by hand and holds the judgments the script cannot make. It reconciles section 5 of [phase1.md](phase1.md), which was written earlier and counted by file, against the tree as it stands now.

The numbers below are from the run at 2026-12-20 15:10. Rerun the script and read `report.md` for current ones.

## What this is and is not

It is a static inventory. Nothing here ran cargo, a GPU, a browser or the C# tests. Run results come only from logs and reports that already exist under `target/`.

It does not claim parity for any C# test. Each test method is put in one of these tiers by evidence, never by the file name or a count alone:

| Tier | Meaning |
| --- | --- |
| `values` | A Rust test with the same name or in the cited file shares at least three of the literal numbers and strings the C# test checks, and at least 60 percent of them. This is the strongest static evidence the script can give. It still does not prove the same behaviour. |
| `named` | A Rust test has the same name or the same words, but the literals are too few or too different to confirm. |
| `diverges` | The name matches but the C# test checks many values and the Rust test shares under a third of them. These are the candidates for a test that checks something else. |
| `cited` | The C# class is named in a Rust file, but no Rust test matches the method. |
| `none` | Nothing found. This means "no evidence", not "missing": the Rust port may test the behaviour under another name and with other values. |
| `out-of-scope` | See the scope section. |

"Mapped" means a Rust test was found by the tiers `values`, `named` or `diverges`. "Run" is a separate question: it is answered only by a cargo log that contains that Rust test, and the run state is `pass`, `fail` or `not-in-logs`. A test that is mapped and passed in a log is still stale when its source file was modified after the log, and the report counts those.

Two flags are weak and are caveated wherever they are quoted. The `Thin` flag (fewer Rust assertions than half the C# ones) is unreliable when asserts live in helper functions or macros. The fuzzy word match can produce false positives, so it requires at least four matched words covering 80 percent of the C# words.

## Scope

C# test classes are assigned a scope by folder rules in `scripts/coverage-2d/scope.psd1`, by a word rule for 3D vocabulary, by the production file the class's subject type lives in, and by hand rows in `crosswalk/judgments.csv`.

| Scope | Classes | Methods | Why it is not counted as 2D |
| --- | ---: | ---: | --- |
| 2d | 295 | 1982 | Counted. |
| 3d | 282 | 2150 | Gameplay, foliage, weather, navigation, 3D rendering, meshes, ray tracing, first person. Out of the task. |
| platform-os | 39 | 225 | Win32, Mac, Wayland, native PTY and processes, power, IME. Not portable. |
| upscaler | 24 | 163 | FSR and other 3D-path upscalers. |
| tooling | 6 | 42 | Shader pack and manifest tooling, hot path timing. |
| gpu-backend | 3 | 22 | Vulkan descriptor, sampler and command state internals. |

Hand overrides with their reasons are in `judgments.csv` (rows of kind `scope`). Two that matter: `EntityTickCaptureTests` and `GraphicsMenuTests` are 2D although they sit in folders that look 3D, and `GraphicsLaunchValuesTests` and `ImageFileToneMapTests` are 3D although their names do not say so.

Not verified is a separate category from excluded. Features whose C# is portable but whose Rust counterpart I could not confirm either way have the verdict `unverified` in `judgments.csv` and are listed below. They are not hidden in the excluded numbers.

## Reconciling phase1.md section 5

Section 5 of phase1.md gave a family table and the statement that 203 of 262 test classes in the 2D and UI families were not named in any Rust source. Against the current tree:

| Family | phase1.md | Now | Reading |
| --- | --- | --- | --- |
| C# UI methods | 1,063 | 1,063 across 147 classes | Unchanged. The C# side did not move. |
| `horizon-ui` Rust tests | 302 | 589 (145 in `src`, 444 in `tests/`) | Roughly doubled. |
| `horizon-terminal` | 71 | 95 | Smart blocks, minimap, ligatures and dropped paths now have tests (`tests/terminal_features.rs`). The output colour rules and the problem matchers are still not there (below). |
| `horizon-hidl` | 136 | 156 | |
| `horizon-content` | 9 | 107 (9 in `src`, 98 in `tests/`) | The thinnest family in phase1 is no longer thin by count. Counts alone are not evidence. See the content classes in the report. |
| `horizon-input` | 26 | 47 | |
| `horizon-audio` | 20 | 23 | |
| `horizon-core` | 25 | 27 | |
| `horizon-syntax` | not listed | 127 | Blocker 6 (grammars) and the HIDL colouring port. |
| `horizon-lighting` | 0 | 53 (14 ignored) | Was listed as a module with no tests. |
| `horizon` root crate | 127 | 511 | Includes 37 inside examples. |
| `src/desktop` | 0 | 0 in `src/desktop`; 4 in `tests/desktop_workflows.rs`; `src/secondary` 5, `src/platform.rs` 12 | Still no unit test inside `src/desktop` (about 8,000 lines in phase1). Only four workflow tests reach it from outside. |
| Modules with no test | `src/loading`, `src/sound.rs`, `src/scene2d.rs`, `src/presentation*` | still 0 | Unchanged. `src/pipeline2d*` now has 5. |

The statement "203 of 262 not named" was a file-name count. The script recomputes it two ways. The class is "named in Rust source" when its class name or its subject type name appears in a Rust file: 80 of the 295 in-scope classes (UI 39 of 147, Scripting 12 of 52, Core 9 of 34, Rendering 6 of 24, Physics 5 of 5, Platform 4 of 9, Content 3 of 4, and a few single ones). By test evidence, 30 classes (249 methods) are fully mapped, 42 (401 methods) are partly mapped, 20 (108 methods) are only cited and 203 (1,224 methods) have no Rust test found. The 203 matches phase1.md's figure only by coincidence, because the two definitions differ and the in-scope set is not the same one.

By method, over the 1,982 in-scope methods: 279 `values`, 74 `named`, 15 `diverges`, 353 `cited`, 1,387 `none`. So at most 368 methods (19 percent) have a Rust test found by name or values. That is a floor for what the script could show, not a measure of the port: Rust tests cover many behaviours in fewer, larger tests, and a C# `[Theory]` with many rows is one method.

### Section 2 blockers against the current tree

| Blocker | Now |
| --- | --- |
| 1 Nothing run | Partly changed. Logs from 2026-12-20 exist (26 cargo test logs, verify summaries, gallery reports), so a run has happened. They are older than the newest Rust source, so every pass is stale (see below). |
| 2 Gamepad | In `default` features (`Cargo.toml` line 52). |
| 3 Gallery verification | `scripts/verify-gallery.ps1` has 16 cases (phase1 said 10). |
| 5 Art assets | `include_bytes!` of `input/art.png` and `transitions/art.png` is present in `examples2d.rs` and `lessons.rs`. |
| 6 Grammars | Done; see [syntax.md](syntax.md). `cargo test -p horizon-syntax` gave 40 unit and 87 `reference_highlight` passing at the time. |
| 7 Terminal extras | Smart blocks, minimap, dropped paths and ligatures exist (`smart_blocks.rs`, `minimap.rs`, `dropped.rs`, `terminal_widget/{features,ligatures}.rs`). Feature `F-TERM-EXTRAS` is `present`. |
| 8 Browser | `web/examples.csv` has 10 rows (was 7). A browser report from 14:25 exists. |
| 9 UI controls check | `checks/ui_controls_check.rs` exists and is in the catalog. |

Blockers 4, and any not listed, were not re-checked by this crosswalk.

## Functional gaps, by priority

These are judged by reading the C# and probing the Rust production source for the identifiers that implement the behaviour. The probe is a regular expression stored with each judgment, rerun by the script every time. The script flags a row for re-judging when a `missing` row's probe starts to hit, or a `present` row's probe stops hitting. All of the rows below have 0 probe hits except where noted.

### Missing or partial portable production features

| Id | Priority | Verdict | C# | C# tests | Rust today |
| --- | --- | --- | --- | --- | --- |
| F-TERM-OUTPUT-RULES | 1 | missing | `Horizon.Terminal/TerminalOutputHighlighter.cs`, `Horizon.Terminal/TerminalView.Output.cs` | `TerminalOutputTests` (6) | Nothing. Rules: diff added, removed and hunk; stack frame; json key; number; timestamp; success, warning, error; path; url. Colours only plain cells, never on the alternate screen, plugin rules on top. |
| F-TERM-PROBLEMS | 1 | partial | `Horizon.Terminal/Hosting/TerminalProblems.cs`, `TerminalProblems.Wraps.cs` | `TerminalLinksAndProblemsTests` (12), `TerminalProblemWrapsTests` (9) | Only the generic single-row `find_problem_in_row` (`crates/horizon-terminal/src/features.rs`). No dotnet, msbuild, two-line python and rust, gcc, msvc, slang, d, exception or hidl matchers, and no repair of lines that arrive in pieces or wrap at the edge. |
| F-TERM-PROFILES | 2 | missing | `Horizon.Terminal/TerminalProfile.cs` (`TerminalProfiles.Discover`) | `TerminalProfilesTests` (6) | Nothing. pwsh, Git Bash, WSL distributions (list read as UTF-16 or not), login shell, profile ids, new-tab menu. The discovery is platform-conditional, but the Unix half and the menu are portable. |
| F-EDITOR-BLOCK-SPACE | 2 | missing | `Horizon.UI/Components/Controls/CodeEditor.Blocks.cs` | `Pass4CodeEditorTests` (about 13 methods) | Nothing. A gap kept open between code lines for something a program puts there, and every row-based place steps over it. |
| F-EDITOR-JUMP-MARKERS | 3 | missing | `Horizon.UI/Components/Controls/CodeEditor.Jumps.cs` | none found | Nothing. May be agent-coupled. |
| F-EDITOR-AGENT-HINTS | 3 | missing | `Horizon.UI/Components/Controls/CodeEditor.AgentHints.cs` | none found | Nothing. May be agent-coupled. |

The two priority 3 rows serve an agent-driven editor. If that product is outside the Rust port's scope the owner can change the verdict to `out-of-scope` in `judgments.csv` with a reason.

### Features that exist, but whose tests are thin

`F-ENTITY-LIFECYCLE` (priority 1). The production code exists in `horizon-scene` (45 probe hits). The C# side has 94 test methods in eight `Entity*` classes (`EntityComponentRemovalDuringUpdateTests`, `EntityHierarchyLifecycleEdgeTests`, `EntityParentOwnershipTests` and others) about removal during an update pass, moving a component between owners, re-adding and enabling during an update, capture of frames past 64 components, and no allocation on warm turns. `horizon-scene` has 7 tests. No Rust test names any of these behaviours. Many C# cases are about object identity and threads and do not carry over directly, so this needs a decision about which semantics the port promises, then tests.

### Unverified: portable C# whose Rust counterpart I could not confirm

These have no probe hit and no test mapping, but their subject may live under a name I did not search for. Each needs an owner who knows the port.

| Id | C# | Note |
| --- | --- | --- |
| F-GRAPHICS-MENU (P2) | `GraphicsMenuTests` (34 methods, the largest unmapped class), render scale preference persistence | No Rust type with the subject name. Staged changes applied to the running game, a skin of its own, preferences stored as HIDL. |
| F-UI-PROPERTY-HELP (P3) | `Horizon.UI/**/UIPropertyHelp.cs` | One or two sentences per layout property, for an editor to show. |
| F-TERM-SESSIONS (P3) | `Horizon.Terminal/TerminalSessions.cs` | Saved profile per pane, folder, split layout. App-level; may belong to the host application. |
| F-TERM-TUI (P3) | `Horizon.Terminal/TerminalTui.cs` | Programs that own the screen with host services. Likely tied to the editor host. |
| F-LOOP-TIMING (P3) | `LoopTiming.cs` | Precise waits on a thread. |

### Present under a different name

Found by reading what the C# does rather than by name. `GridPanel` and `StackPanel` are `Layout::Grid` and `Layout::Wrap` in `horizon-layout`. `WaveFile` is `horizon-audio/src/wave.rs`. `MarchingSquares` is `horizon-core/src/marching_squares.rs`. Gamepad is `horizon-input/src/gamepad.rs`. `ComputeParticleSimulator2D` is `horizon-particles/src/gpu.rs`. Backdrop blur is the glass effect. A test mapped by name will miss all of these.

### Portable C# with no Rust equivalent, and deliberately so

Terminal files, file knowledge, API description, commands and plugin hosting (`TerminalFiles`, `TerminalFileKnowledge`, `TerminalApiDescription`, `TerminalCommands`, `TerminalPlugin`, settings) belong to the Hex and Dusk hosts, not the engine. Native PTY, child processes and process environment are `platform-os`. Slang shader pack tooling and Vulkan backend internals are `tooling` and `gpu-backend`.

## Largest in-scope classes with no mapped Rust test

From `csharp-classes.csv` filtered to `Scope = 2d`, `Status = unmapped`. Each is a worklist item, not a verdict.

| Class | Area | Methods |
| --- | --- | ---: |
| GraphicsMenuTests | UI | 34 |
| EntityHierarchyLifecycleEdgeTests | Core | 22 |
| EntityComponentRemovalDuringUpdateTests | Core | 21 |
| UISkinPackTests | UI | 19 |
| UITouchRoutingTests | UI | 19 |
| EntityParentOwnershipTests | Core | 18 |
| Pass5TerminalTests | UI | 18 |
| LanguageServerTests | Scripting | 17 |
| HdrPipelineTests | Graphics | 17 |
| GameGraphicsTests | Graphics | 16 |
| HorizonUIUpstreamFixesTests, AppleSpringsAndSheetsTests, FluidMotionTests, SurfaceTests | UI, Platform | 15 each |

Per area the unmapped method count is largest in UI (667 of 1,063), Core (165 of 243), Scripting (131 of 258) and Rendering (92 of 131). Graphics has 54 methods and none mapped; `GameGraphicsTests` and `HdrPipelineTests` need a decision on whether HDR and the game graphics wrapper are in the port at all. The families in phase1.md that were the strongest unmapped list (terminal line editor and links, code editor, completion, chooser, menu, UI commands, glass, in-between, file browser, recent list) are still the bulk of it.

## Tests that cover different semantics

The 15 `diverges` methods are listed in `report.md` under "Same name, different values". They are the highest-value checks for hidden differences. The ones worth reading first are `GameAgentProtocolTests.ReadOnly_command_succeeds_without_generation_and_while_paused` (8 C# literals, 1 shared), `CharacterControllerTests.Something_pushed_gets_going_and_slows_whoever_pushed_it` (the Rust test adds "three times as heavy" and has no assertions in the matched test body), `HidlPreprocessorTests.Only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were` (6 C# asserts against 1) and `ContentSourceTests.LooseFilesWinOverPackedOnesAndTheRestComeFromThePackage` (14 literals, 0 shared). A shared name with unshared values means one of the two tests asserts something else, not that the Rust behaviour is wrong.

A `Thin` flag is on mapped tests with fewer than half the C# assertions. Treat it as a pointer only.

## Run evidence

Sources read, in the order the script prefers newest first:

- 26 cargo test logs (`target/astra-integration/native-baseline/*.log` and others), 2026-12-20 13:45 to 14:39.
- `verify.ps1` summaries under `target/verify`, `verify-gpu`, `astra-integration/*/verify`.
- Gallery check reports (`*report*.json`) under `target/web-evidence` and `target/astra-integration`.
- Compiler "never used" warnings in those logs.

Of the 368 in-scope methods mapped, 340 have a passing Rust test in a log, 23 have a failing one and 5 are not in any log. Of the 340 passes, 95 are in a Rust file edited after the log. Those passes predate the code and are not evidence about it.

The 23 mapped failures are in the newest log containing each test. They are mostly `horizon-hidl` (library, shorthand, language), `HidlHighlighter` in `horizon-syntax`, `horizon-ui` `reference_windows`, `horizon-layout` virtual stack, `horizon-text` and `horizon-docking`. The `horizon-syntax` ones were fixed after that log (see [syntax.md](syntax.md)), but no newer log exists in the tree to show it, so the crosswalk still reports them as failing. The per-test run state, the log it came from and whether the source is newer than the log (`RunStale`) are columns of `rust-tests.csv`.

Native GPU: `verify.ps1` summaries show, for each of DX12 and Vulkan, `canvas`, `particles` and `physics` passing and `cells`, `effects`, `material` and `pipeline` failing with exit 101 (2 failed in each, 1 in `pipeline`). Static builds (`static-native`, `static-root-minimal`, wasm libs and 10 wasm examples, WGSL build and check) pass, and 3 wasm examples are not in the default browser set.

Browser: the newest report, `target/web-evidence/final-c/checks-report.json` (14:25), has 16 checks and 1,317 assertions, 0 failed, with `check-ui-apple` skipping 1 and `check-ui-parts` skipping 2. Earlier reports in the same folder have failures that this one replaces, so read the report with the newest time per check (the script does).

Opt-in cases are in `rust-tests.csv`: 14 ignored GPU tests in `horizon-graphics`, 14 in `horizon-lighting`, 8 each in `horizon-physics2d` and `horizon-bridge`, 40 in the root crate, and the real shell, language server and debug adapter transport tests. These never run in a default `cargo test`, so a log with no failures says nothing about them unless the flags in phase1.md section 7 were used.

The gallery ids: 39 are in both the C# catalog and the Rust one. C# only: `check-environment-probe`, `check-geometry-visibility`, `meshes`, `pathtraced` (the last two are 3D). Rust only: `check-particles`, `render-scale`. `check-environment-probe` and `check-geometry-visibility` were not read, so they are unverified as 2D or 3D and are not counted as gaps.

## Missing callers

`rust-unreferenced.csv` lists public Rust items that no other file refers to by name (comments and strings are not counted): 1,385 in all, of which 494 are reached only from tests. Name matching means a trait method called through a trait object, or an item re-exported under another name, can be missed, so check an item before deleting or wiring it. Where they are:

| Where | Items | Only tests reach them |
| --- | ---: | ---: |
| `crates/horizon-ui` | 549 | 175 |
| `crates/horizon-graphics` | 82 | 46 |
| `src/desktop` | 54 | 25 |
| `crates/horizon-core` | 51 | 15 |
| `crates/horizon-physics2d` | 50 | 17 |
| `crates/horizon-terminal` | 44 | 13 |
| `crates/horizon-tooling` | 41 | 15 |
| `crates/horizon-input` | 38 | 14 |

`horizon-ui` is a framework, and much of its public surface is for applications, so 549 there is not alarming. The ones that deserve a look are items only a test reaches, which means the production path never calls them: 494 across the tree, of which `horizon-graphics` (46), `src/desktop` (25) and `horizon-syntax` (20) are the biggest groups after `horizon-ui`. `compiler-never-used.csv` has the 76 `never used` warnings the compiler itself raised, which are certain rather than name based.

## Rerunning

From `rust/`, with Windows PowerShell 5.1:

```
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\coverage-2d.ps1
```

It takes about 70 seconds and writes `docs/coverage/crosswalk/` and nothing else. Options: `-OutDir` to write elsewhere (used for experiments), `-EvidenceRoot` to read logs from another folder, `-Stage tests,evidence,product,callers,catalog` to run part of it, `-NoWrite` to only print. It builds no Rust and runs no tests; to refresh run evidence, run cargo or `verify.ps1` yourself so a new log lands under `target/` (the script reads `target/astra-integration`, `verify`, `verify-gpu`, `web-evidence`, `transport-verification`, `native-verification`, `compare-2d/runs`, `ui-evidence`, `port-interface` and `scratch-ui`; add roots in `scripts/coverage-2d/scope.psd1`). A log is attributed to the newest file with the same package, target and test path, and a source edited after it is marked stale.

To change a judgment, edit `docs/coverage/crosswalk/judgments.csv`. The script never overwrites it. A `scope` row moves a test class between scopes. A `feature` row has a verdict, a priority, C# paths, a Rust probe regex and the evidence behind it. When a feature gets implemented the probe starts to hit and the script prints `REJUDGE` for the row; change the verdict to `present` and say where. When a C# path moves it prints `STALE`.

Layout of the files:

| File | Content |
| --- | --- |
| `report.md`, `summary.json` | The generated tables and totals. |
| `csharp-tests.csv` | One row per C# test method with scope, tier, matched Rust test, run state. |
| `csharp-classes.csv`, `csharp-families.csv`, `csharp-areas.csv` | Roll-ups. |
| `csharp-types.csv`, `csharp-production-files.csv` | C# public types and production files with their `<summary>`, and whether the type name appears in Rust. |
| `rust-tests.csv`, `rust-crates.csv` | Every Rust test and its run state, and per-crate totals. |
| `features.csv`, `judgments.csv` | Judged features with probe results; the hand-written judgments. |
| `rust-unreferenced.csv`, `compiler-never-used.csv` | Callers. |
| `gallery-catalog.csv`, `check-reports.csv`, `verify-steps.csv`, `evidence-files.csv` | Evidence. |

## What would raise confidence next

1. Run the scoped native suites again so logs are newer than the source, then rerun the script. 95 passes and the syntax failures change state.
2. Route the five missing or partial features above to owners, and decide the unverified list.
3. Decide which entity lifecycle semantics the port promises, and write the Rust tests for them.
4. Read the 15 `diverges` tests side by side.
5. Replace `unmapped` with a Rust test name or an excluded reason in `judgments.csv` for the large classes, in the order of the table above, so the table shrinks by judgment and not by renaming.

## 2026-12-20 classification pass (scope boundaries)

Safety: script inspected (`scripts/coverage-2d.ps1` static read-only scan; writes only to `-OutDir`/report/summary files). One source census regeneration was run after a concrete scope-rule fix (`scope.psd1`: portable platform/display/input contracts `DisplayColorInfo`, `DisplayTimingInfo`, `TextInputContext`, `IPlatformInput` moved from `platform-os` blanket to `2d`; Vulkan/OS hosts remain platform-os). Manual human judgments preserved (`crosswalk-reviewed.csv`, `crosswalk-review.md`, existing `judgments.csv` rows unchanged). Large generated outputs were written only to C (`C:\Users\bogdan\AppData\Local\HorizonNativePhase1\crosswalk`); D `docs/coverage/crosswalk/*` generated files left untouched.

Exact reproducible PowerShell 5.1 command (run from `horizon/rust`):

```
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\coverage-2d.ps1 -OutDir C:\Users\bogdan\AppData\Local\HorizonNativePhase1\crosswalk -JudgmentsDir .\docs\coverage\crosswalk
```

Relevant scope counts from that run (`summary.json`): C# test classes 649 / methods 4584; scope classes/methods = 2d 295/1982, 3d 282/2150, gpu-backend 3/22, platform-os 39/225, tooling 6/42, upscaler 24/163; 2D class status = mapped 39/358, partial 57/573, cited-only 21/120, unmapped 178/931; 2D method tiers = values 384, named 127, diverges 16, cited 477, none 1104; 2D public types 1154 (411 not found in Rust names). Evidence: [crosswalk-classification.md](crosswalk-classification.md).
