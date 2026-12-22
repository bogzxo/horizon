# Tree and dock host: scripted state, columns, ellipsis, drag

Scope: `TreeWidget` / `TreeView` and `DockHost` in `crates/horizon-ui`, compared with the C# `TreeView` and
`DockWorkspace`. This note closes the tree and dock gaps listed in `scripted-properties.md` ("TreeWidget: setters for
indent, colour, radius and `takes_keys`", "DockHost: getters for chrome, header height and splitter size").

## C# references

- `Horizon.UI/Components/Controls/TreeView.cs` (properties, `Focusable => TakesKeys`, `FocusLine`, key handling).
- `TreeView.Columns.cs` (`ColumnLeft`, `HeaderBounds`, `CellBounds`, `Cell`, `FitCell`, `PressHeader`, header paint).
- `TreeView.Drag.cs` (`DRAG_START`, `EDGE_ROWS`, `EDGE_SPEED`, `CopyHeld`, `CancelDrag`, `UpdateDrag`).
- `Horizon.UI/Components/Docking/DockWorkspace*.cs` (`Chrome`, `HeaderHeight`, `SplitterSize`, pane events).

## Rust paths

| Area | File |
| --- | --- |
| Tree widget: properties, columns, cells, ellipsis, drag, focus | `src/tree_widget.rs` |
| Tree model/controller (sort state, keys, rows) | `src/tree.rs` (no change needed) |
| Dock host: chrome readback, events | `src/dock_widget.rs` |
| Regression sources (type-checked, not run) | `tests/tree_dock_contracts.rs` |

## Script-ready API

`TreeWidget` (all additive; `TreeWidget::new` keeps the old look):

```rust
fn indent(&self) -> f32;            fn set_indent(&mut self, f32);          // finite -> clamp 0..=64, else ignored
fn color(&self) -> Option<Color>;   fn set_color(&mut self, Option<Color>); // None = theme surface, alpha 0 = no box
fn radius(&self) -> f32;            fn set_radius(&mut self, f32);          // <0 or not finite -> 0 (skin's)
fn takes_keys(&self) -> bool;       fn set_takes_keys(&mut self, bool);     // default true, ends an edit when turned off
fn focus_line(&self) -> bool;       fn set_focus_line(&mut self, bool);
fn row_height(&self) -> f32;        // setter already: set_row_height (16..=48)
fn font_size(&self) -> f32;         // setter already: set_font_size (10..=32), script `text_scale`
fn show_guides(&self) -> bool;      // setter already: set_show_guides, script `guides`
fn arrows_press(&self) -> bool;     // setter already: set_arrows_press
fn scroll_offset(&self) -> f32;     fn is_dragging(&self) -> bool;          fn hovered_header(&self) -> Option<usize>;
fn header_height(&self) -> f32;     fn rows_area(&self, Rect) -> Rect;
fn header_bounds(&self, Rect, usize) -> Option<Rect>;   fn header_at(&self, Rect, Vec2) -> Option<usize>;
fn row_bounds(&self, Rect, TreeNodeId) -> Option<Rect>;
fn cell_bounds(&self, Rect, &Font, TreeNodeId, usize) -> Option<Rect>;
fn press_header(&mut self, &mut EventCtx, usize) -> bool;   // emits Custom("tree.header:{col}")
fn cancel_drag(&mut self, &mut EventCtx) -> bool;
fn set_on_key(&mut self, Option<TreeKeyHandler>);   // C# OnKey: Box<dyn FnMut(TreeNodeId, &TreeKeyInput) -> bool>
fn key_events(&self) -> bool;  fn set_key_events(&mut self, bool);   fn wants_keys(&self) -> bool;
fn row_height_override(&self) -> Option<f32>;   fn clear_row_height(&mut self);
fn font_size_override(&self) -> Option<f32>;    fn clear_font_size(&mut self);
```

`TreeKeyInput` is `Char(char) | Paste(String) | Escape`. With `set_key_events(true)` the same are said as actions for a
script that can't hand a closure over: `tree.key:{id}:char:{c}`, `tree.key:{id}:paste`, `tree.key:{id}:escape`
(the action is said whether or not a handler used the key).

Free functions in `tree_widget`: `column_left(&[TreeColumn], col, left, right)`, `fit_text(&Font, text, px, room)`,
`fit_text_by(text, room, measure)`, `copy_key_held(Modifiers)`, `copy_key_for(Modifiers, mac)`.

`DockHost`:

```rust
fn chrome(&self) -> bool;           fn set_chrome_visible(&mut self, bool);
fn header_height(&self) -> f32;     fn set_header_height(&mut self, f32);   // >= 18, not finite -> 28
fn effective_header_height(&self) -> f32;  // 0 without chrome: what the C# `header_height` getter returns
fn splitter_size(&self) -> f32;     fn set_splitter_size(&mut self, f32);   // clamp 1..=16, not finite -> 4
fn arranged_bounds(&self) -> Rect;  // bounds of the last arrangement, default Rect before the first
fn header_height_override(&self) -> Option<f32>;   fn clear_header_height(&mut self);
```

Script wiring for the owner of `layout_script/*` (not touched here): drop the `reject` for `indent`, `color`, `radius`
and `takes_keys` in `kinds.rs::make_tree_view` and route them (and a `focus_line` property) through the setters in
`live.rs`; add `row_height`, `text_scale`, `guides`, `indent`, `color`, `radius`, `takes_keys` reads from the getters
above; the dock `header_height` read is `effective_header_height()`, `splitter_size` is `splitter_size()`, `chrome` is
`chrome()`. `tree.header:{col}` is the script's `on_header_pressed(col)`.

## C# behaviour mapped

| C# | Rust now |
| --- | --- |
| `Indent`, `Color` (null = no box), `Radius` (0 = skin's), `TakesKeys`, `FocusLine` | typed getters/setters above; paint uses them. `color: None` keeps `theme.surface` (the former look), a transparent colour draws no box. |
| `Focusable => TakesKeys`; keys only when focused and `TakesKeys` | `focusable()` is `takes_keys`; a press doesn't focus a tree that doesn't take keys; key and text input return early. |
| Selection is the theme's while the tree has the keyboard, quiet while not | row selection tone is `theme.selection` when keyed, `theme.hover` otherwise; the row ring needs the keyboard too. |
| `FocusLine` | 2 px accent line along the top while keyed. |
| `ColumnLeft`: share of the sum of `max(0,width)`; zero sum leaves columns at the left | `column_left`, used by header, cell and hit tests. (Was `width.max(40)` shares.) |
| `HeaderBounds`, `CellBounds`, `RowBounds` | `header_bounds`, `cell_bounds`, `row_bounds`, `rows_area`, `header_height`. |
| Row text/detail/note/badge go in columns 0-3, left aligned `LEFT_PAD` (6) in from the column, cut with `...` | `TreeWidget::cell` (one routine for paint and `cell_bounds`). Before, only the label was drawn and detail/badge were right aligned whatever the columns. Rows without columns keep the right aligned detail/badge. |
| Cut: dots when too long, nothing when two lots of dots do not fit | `fit_text_by`; used for labels (room is what the badge/detail/actions leave), details, cells and titles. A row that wraps keeps its text. |
| Titles: cut to room, hover tone, arrow on the sorted column, rule between columns and under the strip | painted in `paint`; hover through `hovered_header`; sort state is the model's `sort_column`/`sort_descending`. |
| `OnHeaderPressed(int)`, `PressHeader(int)`: the owner sorts | `Custom("tree.header:{col}")`; the tree does not sort by itself (the model's `toggle_sort` stays for owners that want it). A press on a title picks no row. |
| `DRAG_START` 6 | 6 (was 4). |
| Copy key: Ctrl, Option on a Mac; read live | `copy_key_held`; read at every move and at the drop (was Ctrl or Alt anywhere, and sticky). |
| Escape drops a drag (`CancelDrag`) | `handle_key` Escape cancels a held or started drag first (needs the keyboard, as in C#). |
| `UpdateDrag`: edge scroll `EDGE_ROWS` 1.5 rows, `EDGE_SPEED` 14 rows/s, aim again after | `Widget::tick` scrolls by `dt`, then `aim_drag`. |
| Drag tag by the pointer: "N items" or the text | painted in the rows clip (see the tag row below for the art). |
| `OnKey` (owner first at a typed character, `PASTE`, `ESCAPE`); `TakesEmptyPaste => OnKey is not null` | `set_on_key` / `set_key_events`. A character goes to the owner before type-to-find and a used one stops there; a paste goes to the owner for the picked row (into the name when one is being edited); Escape reaches the owner only after a drag, an edit and a find have each had their turn (the model's order, same as C# `OnEscape`). Without a listener or a picked row nothing is taken. |
| Drag tag: plus when copying, icon of what is carried (a stack of files for several) only when it has one, text lit and border in the accent when there is a place to drop | `drag_tag` and its paint; placed up and right of the pointer like C#, kept inside the rows. |
| Skin metrics | `Widget::theme_changed`: the tree's row height is `theme.row_height(22)` and text size `theme.text_size(14, Body)` unless set; the dock header is `theme.pane_header_height(28)` (never under 18) unless set. The raw settings are kept apart from what the skin gives (`*_override`), so repeating a theme change lands on the same numbers and `clear_*` goes back to the skin. Corner radius default is `theme.radius(4.0)` when `radius` is 0. A model whose row height was changed before `TreeWidget::new` counts as set. |
| `DockWorkspace` `Chrome`, `HeaderHeight` (>= 18), `SplitterSize` (1..16) | getters/setters above; setters re-arrange. |
| (engine) pane UIs under theme and scale changes | Found: paint overwrote every pane `Ui`'s theme each frame (so a pane's own `Ui::set_theme` never lasted) and nothing gave panes the display scale, a late-made pane, or a pane back from a secondary window anything. Now `DockHost::theme_changed` gives the new theme to each pane UI whose base theme is the default or the one the host gave it last (a theme set on the pane is its own and stays), `scale_changed` puts both scales on every pane UI, and panes made by `pane_ui_mut` / `ensure_pane_ui` or returned by `restore_pane_ui` start in the host's theme and scales. The only state added is the last scales (a pane made later needs them); the theme was already kept. The paint-time assignment remains only for a host never told a theme (not attached to a `Ui`). A pane `Ui` styled through its public `theme` field instead of `set_theme` counts as unstyled until it has updated once. A pane `Ui` taken out for a secondary window while it took the host's theme is recorded with the theme it had (`Inner::detached_themes`, one per pane; dropped when the `Ui` is returned, when `notify_popout_closed` runs, and for panes no longer registered at the next `take_pane_ui`). On `restore_pane_ui` a `Ui` that still has that theme was not given one in the popout and takes the host's current theme; one whose theme changed there keeps it. A redock that never returns the `Ui` leaves at most that one record until the pane is taken again or unregistered. |
| `OnActivePaneChanged`, `OnPaneVisibilityChanged`, `OnLayoutChanged` | `dock.active:{id}`, `dock.visibility:{0|1}:{id}`, `dock.layout`. `DockHost::tick` now starts observing itself, so a host the script did not watch emits them after its first tick; before it emitted nothing unless `observe_changes` had been called. |

## Intentional differences and gaps

- Header height is the row height (C#: the line height of the font); first title is aligned over the label of a
  root row without icon (C#: over icon + chevron room).
- Resizing: C# columns have no drag handle either, widths are the owner's `Width` shares; none was added.
- Keyboard: the Rust model also has Home/End/PageUp/PageDown/Space/Backspace/type-to-find, a superset of C#
  Up/Down/Left/Right/Enter/Escape. The paste event carries its text to the owner (C# gives the owner no text).
  An owner's answer can only stop a key through the closure; the `tree.key:` action can't.
- Splitter thickness has no skin metric, so it stays as set (default 4).
- No scrollbar width is subtracted from the columns (the tree has no scrollbar quads).
- The dock host's focus and retained geometry readbacks were already there (`pane_content_bounds`,
  `pane_header_bounds`); `arranged_bounds` is new.

## Checks

- `cargo check -p horizon-ui --lib --tests` passes natively and for `wasm32-unknown-unknown`, with no warning in
  `tree.rs`, `tree_widget.rs`, `dock_widget.rs` or the test source (the unused `text_origin` and `selected_index`
  were removed).
- Nothing was run: `tests/tree_dock_contracts.rs` is type-checked only. It covers property read-back and clamps,
  `focusable` and key routing with `takes_keys`, column shares, header/row/cell geometry, header press action, the
  ellipsis cut (also with a real font), the copy key per platform, the dock chrome readbacks, the arrows, Enter and
  Escape through `Ui::update`, paste and typed characters to the owner (and the paste not taken without the keyboard or a
  picked row), the 6 px drag boundary, Escape dropping a drag, the edge scroll, and the skin-driven row height, text size
  and dock header with set values kept, and the pane UIs of a dock: theme and scales on attach, on change and for a
  pane made late or returned from a window, with a pane's own theme kept, and a pane away in a popout while the theme changed (follows on return) or given a theme there (keeps it).

## Phase 1 baseline (native `cargo test --workspace --all-features --no-fail-fast`, 88 failures)

My rows: `horizon-docking` `reference_docking` (2), `horizon-ui` `tree_dock_contracts` (3), and the embedded
`DockHost` row of `reference_windows` (1, the test is the runtime owner's).

| Row | Cause | Fix |
| --- | --- | --- |
| `reference_docking::register_pane_and_center_content_arrange_regions_with_min_size_clamping`, `::floating_window_supports_resize_grip_and_z_order_bring_to_front` | Production: `horizon-docking` arranged in the C# y-up system (the header at the bottom of its group, the first half of a vertical split above the second at higher y, a floating title at the bottom of its window, the grip bottom-left, Top/Bottom edges swapped) while `DockHost` paints the rects straight onto the y-down screen: every dock header sat under its body and a console docked at the bottom started at the top. | `src/lib.rs` now arranges top left, y down: header on top, vertical split first above second, floating title on top and grip at the bottom right, resize grows down and right with the top left fixed, splitter drag down grows the upper pane, Top/Bottom edge zones and previews, workspace top/bottom edges, float drop target under the pointer, cascading float placement goes down. New `tests/top_left_origin.rs` (7 tests) pins each of these independently of the reference tests. |
| `reference_windows::dock_host_embedded_ui_...external_zones` | Production: while dragging out of the dock the workspace's own float fallback won over an attached zone, and `pointer_up` applied the float before the zone was looked at. | `dock_widget.rs`: an attached zone under the pointer replaces a `Float` (or no) target, as C# `UpdateActiveDropTarget` asks the zones before the float fallback; on release over a zone the workspace drag is cancelled so its own drop is not applied first; float stays the fallback outside zones. The real test passes unchanged. |
| `tree_dock_contracts::text_is_cut_with_dots_and_nothing_when_the_dots_do_not_fit` | Test: hand arithmetic was wrong (at 60 px, two lots of dots, three letters plus the dots fit: C# `CutLength` gives `any...`, never the dots alone while a letter fits); the guard at 59 px stays asserted. Production gap found while checking C#: `CutLength` trims whitespace left before the dots. | `fit_text_by` trims; the test now asserts `any...`, `ab...` for `"ab cdefgh"` and the `é` cases with the right counts. Nothing weakened: same inputs, corrected and added expectations, each from `TreeView.cs` `CutLength`. |
| `tree_dock_contracts::the_arrows_enter_and_space_walk_the_rows_like_the_c_keys`, `::a_tree_that_takes_keys_moves_with_them` | Test fixture: the press that gave the tree the keyboard landed on an open root, and `ToggleOnClick` (C# default true, `TreeView.cs:547`) closed it, leaving one row for Down to walk. | The fixtures set `toggle_on_click(false)` and say why; the C# behaviour is now its own test (`a_press_on_an_open_row_closes_it_unless_toggle_on_click_is_off`, with the double-click window stepped over). |

Counts after (native, shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`): `horizon-docking` 8 reference
tests pass (+7 in `top_left_origin`), `tree_dock_contracts` 33 pass, `reference_windows` 6 pass (the DockHost row
included). Remaining failures in my rows: none. Wasm: `cargo check -p horizon-docking -p horizon-ui --lib --tests
--target wasm32-unknown-unknown` passes.

Reproduce (PowerShell, `horizon/rust`, `$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1';
$env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'`):
`cargo test -p horizon-docking`, `cargo test -p horizon-ui --test tree_dock_contracts`,
`cargo test -p horizon-ui --test reference_windows`.

Not changed: C# `PaneHeader`/`Card` surface roles for the dock header. C# paints the `PaneHeader` fill only in the
`Carded` chrome style on an opaque host; `DockHost` has no chrome style (only `chrome: bool`) and fills headers with
`theme.surface`, so adopting the role would change every dock's look without the style that selects it. Left for a
`DockChromeStyle` port.

### Follow-ups after the baseline (popout drag-out, restore at the same size, titles in the language)

| Item | Cause | Fix |
| --- | --- | --- |
| A header dragged out of the host never opened a popout | The workspace answers a drag of a float-capable pane with a `Float` drop target, so `pointer_up` floated it inside the workspace and the branch that asked for an OS popout (no target, popouts on) could not be reached. | `dock_widget.rs`: with popouts on, a release outside the host's bounds of a pane that is not already floating and whose view `can_float` cancels the workspace drag and asks for a `DockPopoutReason::DragOut` popout (`dock.popout:{pane}:{id}` action, suggested bounds under the pointer). Explicit external zones still win, floating inside the workspace, the popout opt-out (the default) and a view with `can_float` off behave as before. Tests: `a_header_let_go_outside_the_host_opens_a_popout_when_popouts_are_on`, `..._floats_without_popouts_and_keeps_the_pane_when_it_cannot_float`, `a_header_let_go_inside_the_host_never_opens_a_popout`. |
| A layout loaded at the same size left the old rectangles | `load_layout_json`, `set_visible`, `focus_pane`, `dock_to`, `dock_to_external_zone` and `release_external_pane` changed the workspace but not the arrangement; `ensure_layout` only arranges when the area moves, and the change observer compares against the layout seen at the last event, so a narrow, wide, restore sequence between two events left the narrow rectangles for hit tests and readbacks. Confirmed: with the fix switched off the new test reads a 140 px pane where the saved layout has 248 px. | `DockHost::relayout` arranges again at once in the last area after each of those calls; `load_layout_json` also lets go of a focused or captured pane the loaded layout no longer shows. Test: `a_layout_loaded_at_the_same_size_arranges_again_and_lets_go_of_what_is_gone`. A live Windows probe by the host owner agrees: restored layouts and a second redock keep their sizes. |
| Pane titles with an authored `@key` | C# `DockWorkspace` resolves `pane.Title` for the tab strip, the group header, the floating title and the drag label (`Resolve(...)`), and `Subtitle`/`Context` which Rust panes do not have. Tooltips (`Close`, `Float pane`, `Dock pane`) and drop-zone labels are not resolved in C#, and Rust has no drop-zone label. | `dock_widget.rs` resolves the title with `crate::localization::current().resolve_text` at paint for the tabs, the header, the floating title and the drag label; the authored key stays in `DockPaneView::title`, a title that is not a key (a user's file, pane contents) is painted as it is, and no string is allocated for plain text. The popout request keeps the authored title for the shell's own window title. Tests: `tests/dock_pane_title_locale.rs` (4: the scene has a tab strip, a header and a floating title; keys paint as their text and a language change repaints and no language is the key again; the UI dictionary beats the game language; non-keys and `@@` are untouched). The comparison counts the primitives the host paints (a glyph each), as the canvas does not expose its text. |

Counts: `tree_dock_contracts` 37, `dock_pane_title_locale` 4, `reference_windows` 6, `horizon-docking` 8 + 7, all pass on the shared target.
