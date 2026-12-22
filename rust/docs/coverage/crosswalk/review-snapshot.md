# Assertion review on 2026-12-20

[Results by review record](review-snapshot.csv) join to [manual mappings](manual-mappings.csv) by one-based data record, excluding the header. [Log hashes](review-evidence.csv) identify the exact evidence. Older generated reports and pre-existing human decisions remain separate. Unimported and held reviews have no execution credit here.

The scan read 4,584 C# methods and 3,517 Rust test declarations. Method rules put 2,142 methods in the portable work queue (338 manual, 330 matching values, 99 matching names, 10 divergent, 468 citation only and 897 unmatched). The separate class summary reports 1,979 methods in 296 class segments after its subject and judgment overrides. These are different denominators.

**156** methods had explicit exact reviews with a passing, non-stale result. Of 403 reviews, 344 were selected (169 exact, 144 partial, 25 weak and 6 gaps), 11 were alternatives, 23 superseded, 12 outside scope and 13 unresolved C# names. Of the 338 selected mappings, 332 had a passing line including 21 stale results (12 exact). Record 68 failed, 19 required an opt-in run and 111, 359, 369, 370 lacked matching logs. Partial and weak passes remain partial and weak.

## Review decisions

- [GraphicsMenuTests](method-scope.csv) spans 34 methods. Keep 31 portable UI checks including label measurements and navigation with sample provider names. This gives no renderer credit. Partition external editor persistence at line 287, reconstruction and frame-generation dependencies at 324, and vendor availability at 1033. A mixed class appears in multiple scope groups.
- Records 131 through 133 named an obsolete command test. The corrected assertions cover Layout context, binding and hidden or disabled entries. They leave null context, every key use and dynamic CanPick open. Record 217 named a module. Its list, tree and table checks cover separate parts of one touch theory. The alternatives preserve all three keys without counting the theory three times.
- The 13 unavailable C# identities span TerminalLinksAndProblemsTests (8), TerminalProblemWrapsTests (1) and TerminalQueriesTests (4). Names and setups differ. Private mode 2004 alone cannot prove focus, keyboard and mouse queries. The existing TerminalScreenTests mode mapping cannot also stand in for those cases.
- Three terminal gaps remain. Records 14, 33 and 37 need row mutation generations, DEC drawing with tabs and bell, and unfocused blinking. Address these and the divergent automatic matches before promoting citation-only records.
- Script records 280 through 288 carry four exact and five partial decisions. The three chooser cases 289 through 291 and two follow-ups 349 and 350 cover stale selection, query updates, tear-off and deferred Enter. The latter injects results through the provider API and does not establish worker scheduling. Mismatched older records 134 and 135 remain superseded.
- Scene records 292 through 319 use the full lifecycle_tests and held_tests paths in the 78-test scene harness. The owner's nine full grades map to exact. Three EntityTickCaptureTests cases apply to portable snapshots and poses. Do not extend these to ExplorationObject collider synchronization. A captured pose or payload alone cannot prove the complete held-frame contract.
- Graphics records 320 through 326 resolve seven reviews to six tests. Records 347 and 348 assert surface scheduler behavior without creating a lost OS surface. Records 351 through 353 stay in platform-os. The native_window_contracts tests isolated::cache_override_across_portable_sessions and isolated::display_and_backdrop_precedence passed in owner0platform/native.log. Exclude those three reviews from portable totals.
- TerminalLineTests records 51 through 60 were replaced by 327 through 336. File underlining via a supplied lookup stays partial (333). Its separate successor 354 uses SystemHost, a real scratch folder and the three expected file, directory and missing-path markings. TerminalTuiTests records 337 through 346 use terminal_tui with the hidl feature. The ten decisions are four exact, three partial and three weak. The picker and settings use a fixture host, and the process and Git cases test an unavailable host. The previous key-encoding and history-only rows 62 and 67 are superseded along with the earlier gaps 63 through 66.

- Virtual stack records 355 through 373 include three additional gaps for empty padded views, recycling by kind and replacement components. The layout harness passed 14 tests. The UI virtual_stack_reference log ended in E0616 before any test ran. Keep the affected source-only rows unconfirmed, including alternate 358. A model pass cannot prove UI component recycling.

- Records 374 through 383 are the ten window and pacing decisions. All ten full Rust identities have passing lines in owner0more/native-after-atlas.log. Four grades are exact and six partial. Keep OS-specific methods outside the portable count. Records 384 through 403 cover editor completion, selection, modal operations, snippets, lines and folding. The owner supplied 17 exact and three partial grades. Per-record selection and staleness still apply.

## Evidence boundary

The native-frozen-20261220-180647 before and after manifest files both hashed to B2F0C8417F3792A05036E2F43DE018C1796E41BF732AF32B4D6DA6661E417175. All features recorded 2,933 passes, four failures and 94 ignored. Defaults recorded 2,926 passes with the same four failures and 94 ignored. Examples recorded 51 passes and two ignored. Keep the two failed jobs visible. In control_geometry a modal leaked presses, releases and wheel input, and an outside popup press leaked its release. Property help lacked dock_workspace.chrome_style. Icon markup trimming missed the ellipsis. Later changes to UI barriers and title and cell layout postdate this freeze. The subsequent four-example job passed 20 tests including both File positions. It does not supersede any of the four failing integration tests.

## Reproduce from the Rust directory

Keep the adjacent Horizon.Tests sources. Targeted contains completed logs only, including timestamp-preserving copies of owner0more/native-after-atlas.log and owner1editor first, second, third and native logs. The editor Wasm build log was open during collection and is excluded from runtime evidence. The C scratch root is outside the checkout. The repository ignores *.log and the Rust subtree ignores /target/ and /dist/. Set CARGO_TARGET_DIR to the C drive before generating reports. The frozen layout pairs logs/all.stdout.log, default.stdout.log and examples.stdout.log with all-harnesses.tsv, default-harnesses.tsv and examples-harnesses.tsv in the parent directory. Preserve original write times. The loader verifies harness order and totals against the corresponding manifests. Use the same inputs for the snapshot or replace the roots with newly captured logs.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'HorizonNativePhase1'
$t = $env:CARGO_TARGET_DIR
$roots = @("$t/native-frozen-20261220-180647/logs", "$t/draft-a2/ledger/targeted", "$t/manual-next/graphics-20261220-182504", "$t/manual-next/owner5", "$t/manual-next/owner16", "$t/manual-next/owner0platform", "$t/manual-next/heliumStack")
& ./scripts/coverage-2d.ps1 -Stage tests -OnlyEvidenceRoot -EvidenceRoot $roots -OutDir "$t/crosswalk-repeat"
& ./scripts/coverage-2d/tests/manual-collision.ps1 -OutputRoot $t
```

For independent fresh evidence, use an isolated profile and a new empty log directory on C. Run the desired locked test jobs separately. Keep the complete Cargo Running lines, package-bearing paths and libtest lines in the same stream. For example, from an isolated shell with Cargo and Rustup paths already set, capture the four desktop targets as follows.

```powershell
$logs = New-Item -ItemType Directory -Path (Join-Path $t ([guid]::NewGuid().ToString('N')))
cargo test --locked -p horizon --no-fail-fast --example hello_desktop_app --example acrylic_bank --example sales_dashboard --example system_monitor 2>&1 |
    ForEach-Object { $_.ToString() } | Set-Content -Encoding UTF8 "$logs/desktop.log"
$jobExit = $LASTEXITCODE
& ./scripts/coverage-2d.ps1 -Stage tests -OnlyEvidenceRoot -EvidenceRoot $logs.FullName -OutDir "$t/crosswalk-scoped"
if ($jobExit) { throw "Cargo exited $jobExit" }
```

Use separate log names for default and all-feature jobs. Omit unavailable suites from claims. The most recent result for the exact package, harness and module-qualified test is used. RunStale compares the test file modification time with its log, so it cannot detect a changed dependency or a copied log with a new timestamp. Regenerate after relevant changes. Check manual-mappings-audit.csv and manual-mappings-unresolved.csv before updating the compact snapshot. The collision fixture is synthetic and excluded from the evidence roots.
