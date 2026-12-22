# Document tabs (Horizon 2D)

Scope: `examples/document_tabs.rs`, `examples/document_tabs/model.rs`, `examples/document_tabs/probe.rs`,
`tests/document_tabs.rs`, `scripts/verify-document-tabs.ps1`.

## C# reference and what it does not have

- C# has `TabStrip` tear-off callbacks only (`OnTearOffMove`, `OnTearOffCancel`, `OnTearOffDrop`,
  `TabStrip.cs` `OnPointerDrag`/`OnPointerUp`), tested by
  `AppleTabsAndTitleBarTests.TabStrip_tear_off_fires_move_cancel_and_drop_across_vertical_threshold`.
  There is no document-tab sample, no secondary-window tear-off host and no persistence of document tabs or their
  unsaved buffers in C#. The Rust sample is therefore a Rust-side integration of those callbacks; a reopen across
  processes is **not** implemented and not claimed. What is checked instead is that unsaved text, identity, order,
  the active tab and the focus come back when a tab returns to the host.
- The sample uses the UI crate's opt-in `TabStrip::set_tear_off_tracking(true)` (the C# preview callbacks) for the
  "Tearing off tab N" / "Tear-off cancelled" notice. The detach itself stays the one `TabEvent::TearOff` at the drop,
  so a tab is never detached twice. The model rebuilds the strip on every return and turns tracking on again each time.

## Evidence (2026-12-20, shared C target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `--locked`)

- `cargo test --locked -p horizon --test document_tabs`: **9 passed, 0 failed** (log `document-tabs-logs\test1.log`).
- `cargo check --locked -p horizon --test document_tabs --example document_tabs --target wasm32-unknown-unknown`: pass (`wasm2.log`). The first wasm check failed with E0004, a stale `Step::TwoDetachB` variant in the probe; it was a real defect in the sample and is fixed (`wasm1.log` kept).
- `cargo build --locked -p horizon --example document_tabs`: pass (`build1.log`).
- Live probe, `scripts\verify-document-tabs.ps1 -Mode Run` under the mutex `Local\HorizonPhase1LiveDesktop`: **`RESULT PASS`, exit 0**, 86 report lines, no `FAIL`, adapter `NVIDIA GeForce RTX 3060 Dx12` (the script sets `WGPU_BACKEND=dx12`; the report line confirms it took effect). Run folder `document-tabs-live\98b38b7af68c45d6a0258651e19a9022` (`probe\out\report.txt`, `run.log`, `run.err.log` empty); wrapper log `document-tabs-logs\run2.log`. The first script run (`run1.log`) failed before launching anything: `.MyCommand.Path` is empty inside a function; fixed to ``.

## Headless tests (`tests/document_tabs.rs`)

Existing: rejected transfer keeps edit, focus, identity and reordered tabs; proxy ancestors; unavailable secondary
leaves the active document; proxy hand-off consumes only the accepted drag and release; a failed open puts the edit
back in its slot with the tab that was active; folder navigation over owned temporary data; tear-off then reclaim.
Added (run, 9 total): two dirty tabs torn off one after the other each return with their own text, order, active tab and
focus; a window title given for one detach is used once and the tab keeps its title.

Not coverable headlessly: a real window, the OS close request, two live windows, a detach interrupted before its window
opened. `SecondaryWindowId` has no public constructor, so a `Closed` event cannot be built in a test; the live probe
reads that path.

## Live probe (`HORIZON_DOCUMENT_TABS_DIR` set; `scripts/verify-document-tabs.ps1 -Mode Run`)

Scripted events go only to the sample's own UIs and, through `SecondaryWindowQueue::mutate_ui`, its own child windows.
Steps and what each asserts: type into the active editor; reorder by dragging a tab over its neighbour; pull a tab out
of the strip and back (preview `Move`s then a final `Cancel`, no `Drop`, strip unchanged, no window); pull it out and
release (previews, then one `Drop` of that tab, one detach, a window opens, the tab and its UI leave the strip); edit
in the child; return with F6 (reason `ProgrammaticClose`, edit, slot, active tab and focus back); an unsupported
detach rolls back untouched; two tabs detached at once into two distinct windows, each edited with its own text; child
A closed by a real `WM_CLOSE` posted by the script to that window only (found by process id and a randomized title,
identity re-read before posting; reason must read back `UserClose`), child B closed by the app (`ProgrammaticClose`),
each returning its own text in its slot with the other untouched; a detach closed before its window has opened (the
host closes the window when it appears) returns the tab as it was; folder list for an owned path with Cancel opening
nothing; proxy drag ends as a drop. The run ends `RESULT PASS`, exit 0, a 150 s watchdog exits 124.

Folder navigation never launches Explorer: only the list and Cancel are exercised, and `open_document_folder` is not
called. The script runs the sample as a bounded child in a fresh sandbox with its own APPDATA, LOCALAPPDATA, TEMP and
profile folders, under the mutex `Local\HorizonPhase1LiveDesktop`.

## Remaining gaps

- No reopen across processes (no C# counterpart, see above).
- The OS close request is a `WM_CLOSE` posted to the child window from outside the process; it is read back as `UserClose` through the real winit close path. A click on the title bar close button is not driven (no physical input).
- A detach closed before its window opened reads back `ProgrammaticClose`; whether the close landed before or after the window appeared is the host's timing, and either order restores the tab as asserted.
- Folder navigation checks the list and Cancel only; the Explorer hand-off (`open_document_folder`) is deliberately not run.
- The C# test `TabStrip_tear_off_fires_move_cancel_and_drop_across_vertical_threshold` is covered in the UI library by `tab_tear_reference`; this sample only consumes the preview events and asserts the same move, cancel and single-drop order live. No ledger row is proposed for the sample itself.
