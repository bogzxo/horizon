# Static verification after the six-target repair, 20 December 2026

The verifier passed 17 steps and exited 0 at 2026-12-20T18:08:52+02:00. The default and all-feature native workspace checks included test sources and examples. The minimal root configuration and all-feature Wasm library and test-source check were included. The three N/A examples are outside the default browser set. Warning counts can repeat across steps.

The run started at 2026-12-20T18:06:47+02:00 in `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust` with HEAD `b836fc4da375e79f6b0ddab14467a55828926d4a`. The initial source manifest covered 1032 files and had SHA-256 `b2f0c8417f3792a05036e2f43de018c1796e41bf732af32b4d6da6661e417175`. The verifier SHA-256 was `47e80f7d08acc72d5707c139d2775f9a950c4cce1c14531b0274491feae56e82`. Tools were cargo 1.100.1 (3acc79c0c 2026-11-05) and rustc 1.100.1 (20ddd0171 2026-11-25) on x86_64-pc-windows-msvc.

Evidence is in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647`. Each process had its own scratch profile under `profiles/<run>` for HOME, USERPROFILE, roaming and local application data, XDG directories and temporary files. CARGO_HOME and RUSTUP_HOME were pinned to the existing installations, and the shared C target was reused. No Horizon opt-ins were set.

```text
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -Static -Jobs 3 -KeepGoing -LogDir C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647\static
== verify summary ==
PASS  static-native-default                 22,1s  26 warning(s)
PASS  static-native                         10,3s  27 warning(s)
PASS  static-root-minimal                   10,4s  13 warning(s)
PASS  static-wasm-libs                      15,5s  31 warning(s)
PASS  static-wasm-example-web_canvas        10,8s  18 warning(s)
PASS  static-wasm-example-hello_desktop_app    11,4s  18 warning(s)
PASS  static-wasm-example-hello_game         9,2s  23 warning(s)
PASS  static-wasm-example-acrylic_bank       0,6s  18 warning(s)
PASS  static-wasm-example-sales_dashboard     0,6s  18 warning(s)
PASS  static-wasm-example-system_monitor     0,5s  18 warning(s)
PASS  static-wasm-example-gallery2d          4,5s  19 warning(s)
PASS  static-wasm-example-three_body         3,4s  24 warning(s)
PASS  static-wasm-example-editor_tools       9,2s  18 warning(s)
PASS  static-wasm-example-gameplay2d        11,8s  18 warning(s)
N/A   static-wasm-example-dock_workspace       0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-document_tabs        0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-surface_probe        0s  outside the default browser set (-WasmExamples all)
PASS  static-wgsl-build                      0,1s  
PASS  static-wgsl-check                      0,7s  
PASS  gpu-inventory                            0s  96 ignored, 66 declared GPU opt-ins = 66 listed

Static errors by owner (unique, per step):
  none parsed (a failed step with no parsed errors is still FAIL, see its log)
diagnostics: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647\static\static-diagnostics.txt
RESULT: PASS; 3 N/A
```

Naga validated 36 WGSL sources with 86 entry points. Three WGSL-like literals outside constants were excluded. The static subdirectory contains individual command logs, static-diagnostics.txt and opt-in-inventory.csv. See [the second native run](native-frozen.md#second-frozen-run) for reproduction. Earlier evidence below remains unchanged.

---

# Frozen static verification, 20 December 2026

**Passed** from 2026-12-20T17:43:42+02:00 to 2026-12-20T17:45:48+02:00 with exit 0. The 17 successful steps include the inventory audit. Three examples are outside the default browser set. Warning counts below are per step and can repeat across builds.

The native workspace checks include libraries, tests and examples in default and all-feature configurations. The minimal root check includes the library and web_canvas. The Wasm workspace check includes libraries and test sources with all features. Ten browser examples were checked individually. The inventory found 96 ignored tests, including 66 declared GPU cases and 30 other cases. No ignored tests were run.

Naga validated 36 discovered WGSL sources with 86 entry points and no diagnostics. Three WGSL-like literals outside constants were excluded. Driver compilation and rendering remain unverified by this check.

The previous native test builds stopped at E0689 in `crates/horizon-ui/tests/reference_list_scroll.rs:101:39` (ambiguous float for floor) and E0308 in `crates/horizon-ui/tests/tooling_reference.rs:1420:19` (borrowed string passed where String was expected). Both test sources now type-check. See [native verification](native-frozen.md) for execution and [prior evidence](native-postrepair.md) for the earlier failures.

## Reproduction and evidence

Run from `horizon/rust` on x86_64-pc-windows-msvc with cargo 1.100.1 (3acc79c0c 2026-11-05) and rustc 1.100.1 (20ddd0171 2026-11-25). The starting HEAD was `b836fc4da375e79f6b0ddab14467a55828926d4a`. The 1,020-file manifest SHA-256 was `0e248644301b88d4e17345a4646ec5682706461541ffe02f0d6c8b575c89da7f`. The verifier SHA-256 was `47e80f7d08acc72d5707c139d2775f9a950c4cce1c14531b0274491feae56e82`.

```powershell
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$logs = Join-Path $env:CARGO_TARGET_DIR ("native-frozen-" + (Get-Date -Format yyyyMMdd-HHmmss))
New-Item -ItemType Directory -Path "$logs\static", "$logs\logs" | Out-Null
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -Static -Jobs 3 -KeepGoing -LogDir "$logs\static"
```

The run directory was `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-174342`. See `logs/static.stdout.log`, `logs/static.stderr.log`, `static/summary.txt`, `static/static-diagnostics.txt`, `static/opt-in-inventory.csv` and individual step logs under `static`.

```text
== verify summary ==
PASS  static-native-default                 26,2s  24 warning(s)
PASS  static-native                          9,8s  25 warning(s)
PASS  static-root-minimal                    8,9s  13 warning(s)
PASS  static-wasm-libs                        20s  29 warning(s)
PASS  static-wasm-example-web_canvas         9,7s  18 warning(s)
PASS  static-wasm-example-hello_desktop_app    10,1s  18 warning(s)
PASS  static-wasm-example-hello_game         8,9s  23 warning(s)
PASS  static-wasm-example-acrylic_bank       0,7s  18 warning(s)
PASS  static-wasm-example-sales_dashboard     0,7s  18 warning(s)
PASS  static-wasm-example-system_monitor     0,6s  18 warning(s)
PASS  static-wasm-example-gallery2d          4,5s  19 warning(s)
PASS  static-wasm-example-three_body           3s  24 warning(s)
PASS  static-wasm-example-editor_tools       9,3s  18 warning(s)
PASS  static-wasm-example-gameplay2d         9,8s  18 warning(s)
N/A   static-wasm-example-dock_workspace       0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-document_tabs        0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-surface_probe        0s  outside the default browser set (-WasmExamples all)
PASS  static-wgsl-build                      0,5s  
PASS  static-wgsl-check                      0,7s  
PASS  gpu-inventory                            0s  96 ignored, 66 declared GPU opt-ins = 66 listed

Static errors by owner (unique, per step):
  none parsed (a failed step with no parsed errors is still FAIL, see its log)
diagnostics: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-174342\static\static-diagnostics.txt
RESULT: PASS; 3 N/A
```

---

The following report is historical. Its commands and outcomes belong to the earlier checkout state.

# Current integrated static verification (post-repair rerun)

Date: 2026-12-20 17:38:27 +02:00 (report generated)
Run root: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243
Static log dir: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\static

## Command
- powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -Static -Jobs 3 -KeepGoing -LogDir 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\static'

## Environment
```text
time_local=2026-12-20 17:22:44 +02:00
git_head=b836fc4da375e79f6b0ddab14467a55828926d4a
cargo_target_dir=C:\Users\bogdan\AppData\Local\HorizonNativePhase1
cargo_build_jobs=3
cargo_incremental=0
path_prefix=C:\Users\bogdan\.cargo\bin
pwd=D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust
free_c_gib=80.96
```

## Source fingerprint
- before: 01906b6e0d7cc12115046ee278242d05e86758bde597e798099b026e7fbb6a94 (917 files)
- after:  83b017864f574ccf063303122d3ab59e49ef0922999f7095aa4f4359ff7bf755 (917 files)
- changed: True

## Result (this run)
Exit code: 0

### summary.txt
```text

== verify summary ==
PASS  static-native                           24s  13 warning(s)
PASS  static-root-minimal                   13,9s  13 warning(s)
PASS  static-wasm-libs                      16,3s  18 warning(s)
PASS  static-wasm-example-web_canvas        17,1s  18 warning(s)
PASS  static-wasm-example-hello_desktop_app    12,4s  18 warning(s)
PASS  static-wasm-example-hello_game        13,2s  23 warning(s)
PASS  static-wasm-example-acrylic_bank       0,9s  18 warning(s)
PASS  static-wasm-example-sales_dashboard     0,8s  18 warning(s)
PASS  static-wasm-example-system_monitor     0,8s  18 warning(s)
PASS  static-wasm-example-gallery2d          7,7s  19 warning(s)
PASS  static-wasm-example-three_body           5s  24 warning(s)
PASS  static-wasm-example-editor_tools      13,4s  18 warning(s)
PASS  static-wasm-example-gameplay2d        17,4s  18 warning(s)
N/A   static-wasm-example-dock_workspace       0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-document_tabs        0s  outside the default browser set (-WasmExamples all)
N/A   static-wasm-example-surface_probe        0s  outside the default browser set (-WasmExamples all)
PASS  static-wgsl-build                      0,3s  
PASS  static-wgsl-check                      1,6s  

Static errors by owner (unique, per step):
  none parsed (a failed step with no parsed errors is still FAIL, see its log)
diagnostics: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\static\static-diagnostics.txt
RESULT: PASS; 3 N/A

```

### static-diagnostics.txt
```text
Horizon static verification diagnostics, 2026-12-20 17:25:22
root: D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust

== static-native: PASS, 0 unique error(s), 13 unique warning(s)  13 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   examples/gallery2d                                0        1
   examples/hello_game                               0        2
   examples/three_body                               0        2
   horizon [src]                                     0        2

== static-root-minimal: PASS, 0 unique error(s), 13 unique warning(s)  13 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   examples/web_canvas                               0        1
   horizon [src]                                     0        6

== static-wasm-libs: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-web_canvas: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-hello_desktop_app: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-hello_game: PASS, 0 unique error(s), 23 unique warning(s)  23 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   examples/hello_game                               0        1
   horizon [src]                                     0       16

== static-wasm-example-acrylic_bank: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-sales_dashboard: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-system_monitor: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-gallery2d: PASS, 0 unique error(s), 19 unique warning(s)  19 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   examples/gallery2d                                0        1
   horizon [src]                                     0       12

== static-wasm-example-three_body: PASS, 0 unique error(s), 24 unique warning(s)  24 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   examples/three_body                               0        6
   horizon [src]                                     0       12

== static-wasm-example-editor_tools: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-gameplay2d: PASS, 0 unique error(s), 18 unique warning(s)  18 warning(s)
   owner                                        errors warnings
   crates/horizon-ui                                 0        6
   horizon [src]                                     0       12

== static-wasm-example-dock_workspace: N/A, 0 unique error(s), 0 unique warning(s)  outside the default browser set (-WasmExamples all)

== static-wasm-example-document_tabs: N/A, 0 unique error(s), 0 unique warning(s)  outside the default browser set (-WasmExamples all)

== static-wasm-example-surface_probe: N/A, 0 unique error(s), 0 unique warning(s)  outside the default browser set (-WasmExamples all)

== static-wgsl-build: PASS, 0 unique error(s), 0 unique warning(s)  

== static-wgsl-check: PASS, 0 unique error(s), 0 unique warning(s)  

```

## Historical evidence (preserved)
- Previous static run (2026-12-20): C:\Users\bogdan\AppData\Local\HorizonNativePhase1\verify-static-20261220-164749 (FAIL; horizon-bridge windows_pipe E0061/E0425; horizon-ui work_cards E0063 swipe_detent_fired; horizon-ui dock_widget E0424). See prior report history.

*Compile passes do not equal runtime or functional parity.*