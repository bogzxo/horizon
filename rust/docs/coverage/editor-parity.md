# Code editor behavioral coverage

## 2026-12-20 focused follow-up

The default native run of `cargo test --locked -p horizon-ui --test editor_reference_complete` passed 21 tests. The 20 C# method mappings in `manual-next/owner1editor.csv` include 17 exact assertion matches and three partial matches. Some Rust tests exercise more than one reference method. Counts refer to this batch only.

| C# source under Horizon.Tests/UI | Rust behavior and evidence |
| --- | --- |
| CodeEditorCompletionSelectionTests.cs | `editor/completion.rs` accepts literal edits with optional imports in one undo. Selection offsets count UTF-16 units in the original insertion. The test covers a suffix, CRLF, supplementary characters, invalid endpoints and stale versions. A host predicate retires an open completion without changing the document. The native replacement fixture uses the explicit edit API and only partially covers callback delivery. |
| CodeEditorPredictionTests.cs | `editor.rs` and `editor/prediction.rs` prioritize an open list over a ghost on Tab, consume one word at a time with Ctrl+Right, and preserve a single copy of nested closing delimiters. The 200-line reveal test dispatches two Tab presses directly without a surrounding ScrollPanel. |
| ModalEditorTests.cs | `editor/modal.rs` receives text and key events for Off, Vim insert, visual, line visual and replace modes. Helix regex selection edits two lines together, then comma collapses extra carets. |
| CodeCommentsTests.cs | Editor shortcuts cover line expansion, word versus substring occurrences, Shift+Alt+A in C# and Python, line copy in both directions, multiline undo and copy at three carets. |
| Pass4CodeEditorTests.cs | The editor reconciles collapsed intervals after inserts and deletes, and on external caret changes even without a version change. The test checks the public collapsed intervals and reveal, without inspecting private fold candidate indexes. |
| SnippetAndRainbowTests.cs | The live session responds to typing, Backspace, Tab, Shift+Tab, Escape, End and Alt+Down. The retained focus test passes Tab to the next widget only after the final snippet stop. |

## Integration and limits

- `CodeEditor::completion_bounds(bounds, viewport, font)` shares placement with pointer dispatch and overlay painting. A retained UI test accepts a row outside the editor rectangle and checks a six-pixel margin at widths 800 and 124. Rust uses a capped 360-pixel list width and 20-pixel rows. It does not reproduce the C# skin-dependent widest-item calculation. The separate documentation panel and extremely short frames have no pixel comparison here.
- `CodeEditor::set_completion_available` lets hosts invalidate a provider. The request API snapshots secondary selections alongside the service's primary selection and version. Callers that bypass the editor through direct `EditorServices` mutation do not get the full request contract.
- `CodeEditor::apply_completion_edit` keeps document positions in native UTF-8 byte columns and converts only the inserted selection from UTF-16. An endpoint inside a surrogate pair or CRLF is rejected before editing. Snippet completions continue to use their live placeholder session.
- The IME test rejects late service results during composition, suppresses Enter, commits supplementary and CJK text together, undoes once and rejects disabled input. It uses widget events. Native IME windows, OS key delivery and remote language servers were not exercised.
- Full logs are under `C:/Users/bogdan/AppData/Local/HorizonNativePhase1/manual-next/owner1editor/`. The first two runs stopped in terminal UI compilation before reaching the editor tests. `first.log` and `second.log` retain those errors. `third.log` records the 21 passing default tests.

## Focused all-features validation

`cargo test --locked -p horizon-ui --test editor_reference_complete --test editor_contracts --test editor_geometry_contracts --test editor_bidi_workflows --test reference_modal_commands --all-features --no-fail-fast` exited 0. The 85 passing tests in `native.log` include editor_reference_complete (21), editor_contracts (26), editor_geometry_contracts (9), editor_bidi_workflows (18) and reference_modal_commands (11). These include the 21 cases from the default run.

`cargo check --locked -p horizon-ui --test editor_reference_complete --test editor_contracts --test editor_geometry_contracts --test editor_bidi_workflows --test reference_modal_commands --all-features --target wasm32-unknown-unknown` exited 0 in `wasm.log`. This compiled test sources without executing browser tests.
