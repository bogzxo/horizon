# Native post-repair integrated verification

Date: 2026-12-20 17:38:27 +02:00 (report generated)
Run root: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243
CWD: D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust
Git HEAD (before): b836fc4da375e79f6b0ddab14467a55828926d4a

## Environment / metadata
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

## Source fingerprint (Rust/WGSL/manifests/build scripts/tests/examples/included data; excludes docs/artifacts/generated dirs)
- Before: 01906b6e0d7cc12115046ee278242d05e86758bde597e798099b026e7fbb6a94 (917 files) manifest: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\meta\source-fingerprint-before.sha256.txt
- After:  83b017864f574ccf063303122d3ab59e49ef0922999f7095aa4f4359ff7bf755 (917 files) manifest: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\meta\source-fingerprint-after.sha256.txt
- Changed during run: True

## Tasks (serial)
- static: exit=0 seconds=147.7 stdout=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\static.stdout.log stderr=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\static.stderr.log
- test-workspace-all-features: exit=101 seconds=94 stdout=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-all-features.stdout.log stderr=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-all-features.stderr.log
- test-workspace-default: exit=101 seconds=109.6 stdout=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-default.stdout.log stderr=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-default.stderr.log
- test-horizon-examples: exit=0 seconds=27.3 stdout=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-horizon-examples.stdout.log stderr=C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-horizon-examples.stderr.log

## Static (Task A)
- Summary: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\static\summary.txt
- Diagnostics: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\static\static-diagnostics.txt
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

## test-workspace-all-features
- Exit: 101
- Stdout: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-all-features.stdout.log
- Stderr: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-all-features.stderr.log
- Raw result lines (includes ignored/filtered counts as reported by harness):
- Doc-test harness lines: 0
- Failed test names (unique): 0
- Compile errors (first 20 unique): 2
  - error[E0689]: can't call method `floor` on ambiguous numeric type `{float}`
  - error: could not compile `horizon-ui` (test "reference_list_scroll") due to 1 previous error; 1 warning emitted

## test-workspace-default
- Exit: 101
- Stdout: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-default.stdout.log
- Stderr: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-workspace-default.stderr.log
- Raw result lines (includes ignored/filtered counts as reported by harness):
- Doc-test harness lines: 0
- Failed test names (unique): 0
- Compile errors (first 20 unique): 2
  - error[E0308]: mismatched types
  - error: could not compile `horizon-ui` (test "tooling_reference") due to 1 previous error

## test-horizon-examples
- Exit: 0
- Stdout: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-horizon-examples.stdout.log
- Stderr: C:\Users\bogdan\AppData\Local\HorizonNativePhase1\postrepair-20261220-172243\logs\test-horizon-examples.stderr.log
- Raw result lines (includes ignored/filtered counts as reported by harness):
  - test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s
  - test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
  - test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  - test result: ok. 0 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.01s
  - test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.41s
  - test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s
  - test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
  - test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
  - test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s
  - test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
  - test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
  - test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s
  - test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
- Doc-test harness lines: 0
- Failed test names (unique): 0
- Compile errors (first 20 unique): 0

## Baseline comparison
- Baseline all-failures: D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\target\astra-integration\native-baseline\all-failures.tsv (count=89)
- Baseline default-failures: D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\target\astra-integration\native-baseline\default-failures.tsv (count=90)
- All-features new failures vs baseline: 0
- All-features baseline failures not seen now: 89
  - Package
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon-atlas
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-docking
  - horizon-docking
  - horizon-graphics
  - horizon-graphics
  - horizon-graphics
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-layout
  - horizon-layout
  - horizon-lighting
  - horizon-lighting
  - horizon-lighting
  - horizon-physics2d
  - horizon-physics2d
  - horizon-physics2d
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-text
  - horizon-tilemap
  - horizon-tilemap
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
- Default new failures vs baseline: 0
- Default baseline failures not seen now: 90
  - Package
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon
  - horizon-atlas
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-bridge
  - horizon-docking
  - horizon-docking
  - horizon-graphics
  - horizon-graphics
  - horizon-graphics
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-hidl
  - horizon-layout
  - horizon-layout
  - horizon-lighting
  - horizon-lighting
  - horizon-lighting
  - horizon-physics2d
  - horizon-physics2d
  - horizon-physics2d
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-syntax
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-terminal
  - horizon-text
  - horizon-tilemap
  - horizon-tilemap
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui
  - horizon-ui

## Notes
- No source/tests/scripts/deps/lockfiles modified by this run.
- No GPU/desktop/PTY opt-ins or benchmarking.
- Compile failures / harness errors are reported; no silent skips.
- Compile passes do not equal runtime or functional parity.
