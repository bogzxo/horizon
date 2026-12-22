# Crosswalk classification (evidence)

Scope: classification boundary review for `scripts/coverage-2d.ps1` / `scope.psd1`. Manual human judgments preserved: `docs/coverage/crosswalk-reviewed.csv` and `docs/coverage/crosswalk-review.md` unchanged; existing `docs/coverage/crosswalk/judgments.csv` decisions preserved (no rows removed/edited).

## Rules reviewed (source-backed)

| Case | C# source (behavior) | Old classification | Evidence / boundary | Disposition |
|---|---|---|---|---|
| HDR display policy contract | `Horizon/Platform/DisplayColorInfo.cs` (`DisplayColorInfo` record: HDR active/headroom/SDR white nits/gamut, `EffectiveHeadroom`; no OS calls) | `platform-os` by `Horizon/Platform/` blanket product rule (`csharp-production-files.csv`) | Portable HDR display-policy data used by 2D/HDR tests (`Horizon.Tests/Graphics/HdrPipelineTests.cs` asserts SDR defaults/headroom/gamut). Host computation is OS-side (`Horizon.Platform.Desktop/Window/DesktopWindow.Hdr.Windows.cs` remains platform-os). | **False negative fixed**: scope override to `2d` for this contract. |
| Display timing contract | `Horizon/Platform/DisplayTimingInfo.cs` (display timing data contract) | `platform-os` by platform blanket rule | Portable display timing contract; OS/window hosts remain platform-os. | **False negative fixed**: scope override to `2d`. |
| Platform/input text-input contract | `Horizon/Platform/TextInputContext.cs`, `Horizon/Platform/IPlatformInput.cs` (`IPlatformInput` + `IPlatformGamepads`, clipboard/pointer/capture/text-input rect/context APIs; `TextInputContext` state/range/mark math; no OS host implementation) | `platform-os` by platform blanket rule | Portable input/platform surface used by 2D UI/input paths; desktop/platform implementations are separate (`Horizon.Platform.Desktop/Input/*`, OS services) and remain platform-os. | **False negative fixed**: scope override to `2d`. |
| 2D graphics device readback | `Horizon/Graphics/Device/GraphicsDevice.Commands.cs` (`TryCaptureReadback`/readback staging/capture paths) | `2d` | Graphics device readback is part of 2D-capable graphics device API (used by verification/capture); not vendor/upscaler and not Vulkan-host-only. | Correct (no change). |
| Presentation / swapchain | `Horizon/Graphics/Vulkan/Swapchain.cs` (Vulkan swapchain present/acquire) | `platform-os` (Vulkan backend) | Presentation is relevant, but this file is Vulkan-backend host code; Rust port uses wgpu. Keep excluded as backend host, not counted as portable 2D gap. | Correct (no change). |
| FSR1/GSR1 | No `Fsr1`/`Gsr1` source files found under `Horizon/Graphics` or `Horizon.Tests/Graphics`. Closest: `Horizon/Graphics/Vendors/Amd/FsrResolve.cs` (AMD FidelityFX FSR Vulkan SDK temporal upscaler resolve, auto-exposure/dispatch flags; `AmdFsrUpscaler`/SDK types in same vendor folder). | `upscaler` (`Horizon/Graphics/Vendors/` rule) | These are real vendor temporal-upscaler integrations (3D/upscaler boundary), not a standalone portable FSR1/GSR1 2D pass. `Horizon.Tests/Graphics/FsrResolveTests.cs`/AmdFsrTests are upscaler-scoped. | Correct exclusion (no change); no FSR1/GSR1 portable source to reclassify. |
| Portable bridge (mixed) | `Horizon/Engine/Bridge/HorizonBridgeProtocol.cs`, `PreviewFrameRing.cs`, `PreviewSyntheticInput.cs`, `GameAgent.cs` = 2D protocol/frame/input helpers; `HorizonBridgeAgent.cs` / `IBridgeDebugger.cs` reference Skyline/3D debug surfaces (token/subject classified 3D). | mixed (`2d` / `3d` by content) | Bridge has portable 2D pieces and 3D-coupled agent/debug pieces. Do not fold 3D Skyline/debug agent into 2D parity. | Correct split (no change). |
| CPU/LSP/terminal | `Horizon.Terminal/*` classes/tests mostly `2d` unmapped/cited (terminal runtime/UI behavior). `Horizon/Core/Processes/PseudoTerminal*.cs` production is `2d` but tests `PseudoTerminalTests`/`UnixPseudoTerminalTests` are `platform-os` by test rule. | mixed (portable terminal code 2D; real PTY tests OS-specific) | PTY tests exercise real OS pseudo terminals; keep as platform-os. Terminal/LSP-adjacent editor/terminal behavior remains 2D scope. | Correct boundary (no change). |

## False positives / negatives (current classification)

False negatives (before fix): portable platform contracts misclassified as `platform-os` by folder rule — `DisplayColorInfo.cs`, `DisplayTimingInfo.cs`, `TextInputContext.cs`, `IPlatformInput.cs` (HDR display policy / platform-input contracts).  
False positives to avoid: marking Vulkan `Swapchain.cs` or AMD vendor upscaler SDK files (`AmdFsr*`, `FsrResolve.cs`, FFX/XeSS/Streamline/MetalFX) as 2D; marking Skyline/3D bridge agent/debug (`HorizonBridgeAgent.cs`, `IBridgeDebugger.cs`, exploration/skyline tests) as 2D.  
Unknown/manual review status: preserved separately in `crosswalk-reviewed.csv` / `crosswalk-review.md` (not modified); no new "verified" claims added.

## Concrete unmapped 2D cases not being worked on (evidence; source location + why)

From existing generated `docs/coverage/crosswalk/csharp-classes.csv` (2D, gap>0; not claimed by this pass): 
- `Horizon.Tests/Graphics/HdrPipelineTests.cs` `HdrPipelineTests` (17 methods, unmapped) — HDR/display policy + bloom/tonemap/UI HDR contracts; no matching Rust test/value mapping recorded.
- `Horizon.Tests/UI/Pass5TerminalTests.cs` `Pass5TerminalTests` (18, unmapped) — terminal UI behavior; no Rust mapping.
- `Horizon.Tests/UI/TerminalHostTests.cs` `TerminalHostTests` (17, unmapped) — terminal host behavior; no Rust mapping.
- `Horizon.Tests/UI/TerminalScreenTests.cs` `TerminalScreenTests` (14 methods, gap 13) — terminal screen model; only partial mapping.
- `Horizon.Tests/UI/TerminalLineEditorTests.cs` `TerminalLineEditorTests` (12, unmapped) — line editor behavior; no Rust mapping.
- `Horizon.Tests/UI/TerminalLinksAndProblemsTests.cs` `TerminalLinksAndProblemsTests` (12, unmapped) — links/problems; no Rust mapping.
- `Horizon.Tests/Bridge/GameAgentProtocolTests.cs` `GameAgentProtocolTests` (23, gap 22) — portable bridge protocol; mostly unmapped.

Why not worked here: this scope is crosswalk evidence/classification only (no production/test porting, no Cargo/runtime). Terminal/LSP/bridge/HDR test-port work is outside owned files and would require code changes beyond classification.


## Manual method mappings (generator-owned join contract)

Human-owned input: `docs/coverage/crosswalk/manual-mappings.csv` (read by generator, never overwritten). Use for differently named C#->Rust test mappings.

Schema (CSV columns):
- `kind`: `method-map`
- `cs_file`,`cs_class`,`cs_method`: exact C# test identity (repo-relative file)
- `rust_key`: preferred exact Rust key `package|target|test_path` (from `rust-tests.csv`)
- `rust_file`,`rust_test`: fallback/display (must resolve uniquely when `rust_key` empty)
- `basis`: `read` | `executed` | `read+executed` (real evidence only; do not upgrade read->executed)
- `strength`: `exact` | `partial` | `weak`
- `confidence`: `explicit` only when you inspected assertions and cite a real Rust test key
- `status`: `active` | `superseded` (superseded preserved, not counted)
- `owner`: owning area
- `evidence`: short assertion note + real run/log ref when executed

Rules:
- Generator counts only active rows with `confidence=explicit` that resolve to an existing Rust test key/file+path. Missing/stale rows are reported in `manual-mappings-unresolved.csv` (generated output) and never counted.
- No phantom tests/fixtures: rows only link existing records. Preserve `crosswalk-reviewed.csv`, `crosswalk-review.md`, `scene-clock.csv`, `terminal.csv`, and manual ledgers.
- Add rows by copying an existing row, setting exact C# identity + exact Rust key, then recording inspected assertion differences and real evidence. If unproven, use `basis=read` and do not claim pass.

## December 20 method and execution review

Use [method-scope.csv](crosswalk/method-scope.csv) for mixed classes. A matching file, class and method override only that method. Class summaries count each scope segment. The overall class count counts the class once. Preserve the original file-level decision on methods without overrides.

A manual row with strength `missing` records a reviewed gap. It cannot borrow the automatic candidate's run. The generator keeps superseded rows, alternate matches, unresolvable names and the original automatic choice. Among valid active reviews of a method it chooses conservatively by strength (missing, weak, partial, exact), then by stable key. Execution never breaks ties. A theory contributes one method even when separate Rust cases exercise its variants. Exact confirmation requires a selected explicit exact review and a matching passing test result whose test file is no newer than the log. A later change in a dependency still requires a fresh build.

Use `-OnlyEvidenceRoot` with explicit log roots for publication. Otherwise the tool also searches the configured workstation roots. See [the reproduced corpus](crosswalk/review-snapshot.md) for the frozen failures and current worklist.
