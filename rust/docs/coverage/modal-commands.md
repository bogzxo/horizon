# Modal editor + code comments reference coverage

Scope: supplementary reference cases for C# `ModalEditorTests` / `CodeCommentsTests` parity (horizon-ui 2D editor/text). No production changes.

## Added (supplementary, not duplicated from existing `editor_contracts.rs`)

- Vim mode transitions / caret flags (`Off` unaffected, Normal/Insert/Visual/VisualLine/Replace, block-caret semantics).
- Vim insert entry variants: `a`, `I`, `A`, `o`, `O`.
- Vim count/motions: `3j`, `2w`, `b`, `e`, `0`, `^`, `$`, `gg`, `G`, `f`/`;`, `%` bracket match.
- Vim operators/editing: `dd`, `2dd`, `yy`, `p`, `P` (via yank/put flow), `cw`, `x`, `X`, `r`, `J`, undo/redo.
- Vim text objects: `diw`, `daw`, `di"`, `di(`, `di{`, `dif`, `dic`.
- Vim named registers + marks: `"ayy/"ap/"bp`, `ma/'a/\`a`.
- Vim ex commands: `:3`, `:w`/`:wq` command emission, `:%s/foo/baz/g`.
- Vim visual/visual-line: `v` selection yank/put, `Vjd`.
- Helix selection-first motions/verbs: `w/d/x/gg/ge`, `miw/ma(`/`c...<esc>`.
- Comments (TextDocument-level, C# CodeComments behavior): line-comment toggle by language token, comment/uncomment selection one-way, block-comment wrap/toggle for no-line-comment languages, block selection wrap/unwrap, Python fallback for block comment.

## Intentionally not duplicated

- Existing `editor_contracts.rs` already covers: `vim_repeat_marks_objects_and_ex` (dot repeat cw/., marks, diw/di( subset, :wq), undo) and `helix_regex_selections_edit_together` (regex split + multicursor edit + undo).
- Existing editor contract tests already cover generic selection/edit/undo/multicaret/find-replace behaviors outside modal/comment focus.

## Honest production mismatch / blockers

- Rust `CodeEditor` currently has no confirmed C#-parity modal editor API (`ModalDialect/ModalMode`, modal key handling, registers/marks/ex command buffer, visual modes, text-object operators) in owned production code; modal cases are reference-only and will fail/require editor-owner implementation.
- `CodeEditor` does not expose C# `OnModalCommand`/modal status/caret-shape contract; paint-level block/underline caret assertion from C# is not portable without that API.
- Block comment toggle exists on `TextDocument` as a basic wrap/unwrap, but full C# CodeComments language-table parity (`CodeComments.For(scope)`, VS Code keybinding map, Ctrl+K Ctrl+C/U chord behavior) is not implemented in Rust UI/runtime.
- No tests/builds run in this pass (reserved CPU window 16:08:00–16:14:00 SAST / 14:08–14:14 UTC; also scope requested source-only/reference work).
