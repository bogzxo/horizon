# Table, form panel and tab strip: what C# has and where Rust stands

Scope: `text_scale` and `freeze_first` of the table, `text_scale` and the card grid (`FormKind::Cards`) of the form
panel, `text_scale` and `max_tab_width` of the tab strip. Rust code lives in `crates/horizon-ui/src/{choices,lists,forms}.rs`,
the regression sources in `crates/horizon-ui/tests/table_form_contracts.rs`. Nothing here was executed: the tests,
the app and the GPU were not run. What was run is `cargo check -p horizon-ui --lib --test table_form_contracts` for the
native target and for `wasm32-unknown-unknown` (logs `target/ui-table-forms-check.log` and
`target/ui-table-forms-wasm-check.log`).

C# sources: `Horizon.UI/Components/Controls/Table.cs`, `Form/FormPanel*.cs`, `Settings/SettingRow.Cards.cs`,
`Controls/TabStrip.cs`. The Rust UI is y-down, the C# one y-up; geometry below is in the Rust orientation.

## Signatures for scripting

| Widget | Getter / setter / builder |
| --- | --- |
| `Table<T>` | `text_scale() -> f32`, `scale_of_text() -> f32`, `text_factor() -> f32`, `set_text_scale(f32)`, `freeze_first() -> bool`, `set_freeze_first(bool)`, `set_row_height(f32)`, `set_row_height_auto()`, `has_row_height() -> bool`, `apply_theme(row_height, text_ratio)`, `theme_row_height()` |
| `ListBox<T>` | `set_row_height(f32)`, `set_row_height_auto()`, `has_row_height()`, `apply_theme_row_height(f32)` |
| `TableView` | `text_scale()`, `set_text_scale(f32)`, `with_text_scale(f32)`, `freeze_first()`, `set_freeze_first(bool)`, `with_freeze_first(bool)`, `header_height() -> f32` |
| `FormPanel` | `text_scale()`, `set_text_scale(f32)`, `with_text_scale(f32)`, `row_height() -> f32`, `validate_choices()` |
| `FormKind` | `Cards { choices: Vec<String> }`, `FormKind::cards(iter)`, `choices() -> &[String]` |
| `TabStrip<T>` | `text_scale()`, `scale_of_text()`, `set_text_scale(f32)`, `with_text_scale(f32)`, `max_tab_width()`, `set_max_tab_width(f32)`, `with_max_tab_width(f32)`, `scroll_x()`, `set_scroll_x(f32)`, `tab_height()`, `max_scroll(&Font, Rect)`, `tab_at(&Font, Rect, Vec2)`, `text_factor()`, `apply_theme(f32)`, `hide_clipped_tabs()`, `set_hide_clipped_tabs(bool)`, `with_hide_clipped_tabs(bool)` |
| `TabStripView` | `text_scale()`, `set_text_scale(f32)`, `with_text_scale(f32)`, `max_tab_width()`, `set_max_tab_width(f32)`, `with_max_tab_width(f32)`, `hide_clipped_tabs()`, `set_hide_clipped_tabs(bool)`, `with_hide_clipped_tabs(bool)` |

`text_scale` is a multiplier on the default size. 0, a negative or a non-finite value means the default. A script that
says the size in pixels converts with `text_px(base, scale) / base`. `max_tab_width` of 0 (or negative, or NaN) lifts the limit.

## Table

| C# | Rust | State |
| --- | --- | --- |
| `TextScale` (0 is the skin's) scales header and cell text and the row height | `Table::text_scale`; header text 12.5 and cell text 13 times the scale, header height `round(28 * scale)`, row height `round(28 * scale)` until `set_row_height` is called | done |
| `RowHeight` 0 is automatic | `set_row_height_auto()` returns to the scale-following height; `set_row_height(x)` pins it. The model stores the effective height, so `max_scroll`, `visible_range` and the hit tests all agree | done |
| `FreezeFirst` keeps column 0 at the left edge, drawn over the scrolled columns | `Table::freeze_first`: column 0 stays at the left of the body and the header, the other columns scroll in the room to its right | done |
| Header sort click, resize edge, column hit under a frozen column | `column_at` answers the frozen column first and nothing for a scrolled column that is under it; `resize_edge_at` does not offer an edge hidden under the frozen column; the header height of the scale is used for both | done |
| Horizontal scroll with a frozen column | scroll offset moves only the scrolling columns; the horizontal bar and keyboard scroll step are unchanged; a 1 px line marks the frozen edge while scrolled sideways | done |

Intentional differences:

- `freeze_first` now defaults to **true**, as in C#. It changes nothing while the table is not scrolled sideways
  (column 0 is at the left edge either way), and the script layer already said `true` unless told otherwise. A first
  column that leaves under 60 units to scroll the others in (`FROZEN_MIN_ROOM`) is not frozen for that width, so the
  other columns stay reachable; `freeze_first()` still says what was asked.
- C# paints the frozen column last, opaque, over the scrolled ones. Rust clips the scrolling columns to the room
  right of the frozen column and paints the frozen one afterwards: same picture, no overdraw of text under it, and the
  hit tests follow the clip.
- Row-selection and stripe washes cross the whole row, frozen column included.

Gaps, not ported: cell-level selection (Rust selects rows), eased scroll and overscroll stretch, cell tooltips and the
context menu hook of C# `Table`.

Performance, by code inspection: rows are virtualized by `choices::visible_range` (the rows in sight plus overscroll,
not the rows in the table). `TableView::paint` builds the list of columns in sight once and walks it for every visible
row, so the cost of a frame is rows in view times columns in view, independent of the row and column count. The column
spans are computed once per paint and per event.

## Theme (`Widget::theme_changed`)

`TableView`, `ListBox`, `FormPanel`, `TabStrip` and `TabStripView` take the theme in `theme_changed`. What the theme says
is stored apart from what was set, so a repeat or a change replaces it and never compounds:

- Row height: `theme.row_height(28 * text_ratio)` for a table (24 for a list box); `row_height_set` tables and list
  boxes keep a height that was set. The header grows with the same ratio. The table's row height is the theme's times
  `text_scale`.
- Text: `theme.text_ratio(13, TextRole::Body)` is the theme's size of text over the default; the text drawn is
  `text_scale * ratio` (`text_factor()`), for the table header and cells, the form's rows and editors, and the tab strip's
  titles, height and x.
- Nothing is forwarded further: the form, the table and the strip paint their own parts, and the `TabStripView` hands the
  call to its `TabStrip`.

## Form panel

| C# | Rust | State |
| --- | --- | --- |
| `FormPanel.TextScale` rebuilds the rows | `FormPanel::text_scale`; row height `round(28 * scale)` (never under 16), every font size of the editors, captions, errors and chips goes through `px(base)`; layout, measure and hit tests use the same height | done |
| `UIFormKind.Cards` | `FormKind::Cards { choices }`: a real card grid, as `SettingRow.Cards.cs` draws it. C# `FormPanel` itself maps Cards to its dropdown editor; Rust follows `SettingRow.Cards.cs` because the grid is what the setting shows | done |
| Card grid | columns = `clamp((width + 8) / (108 + 8), 1, count)`, gap 8, card width `min((width - gaps) / columns, 160)`; the row is as tall as the grid, so the form layout, the scroll extent and `measure` grow with the number of grid rows | done |
| Card state | selected card: the theme's selection fill with the accent outline (2 px while focused); hover tint; read-only fields dim the text and do not edit; a field with no choices shows its placeholder | done |
| Editing and events | press selects a card, `Left`/`Right`/`Up`/`Down` move by one or one grid row, `Home`/`End` jump; the value is `FormValue::Text(choice)`, `Action::Changed` and `Action::Custom("changed:{key}")` are emitted, and the field's error is cleared | done |
| Scroll and focus | focusing a field (`focus_field`, `focus_first_error`, `Tab`) scrolls its row into sight, which matters with taller card rows; `accepts_scroll`, `accepts_text` and `cursor` are answered | done |
| Validation | `validate_choices()` flags a Choice, Cards or Flags value that is not one of the choices ("'x' is not one of the choices") and clears the flag when it is | done, additive |

Corner radii use `Theme::radius` and `Theme::card_radius` (a skin's say, the old 4 and 6 otherwise).

Intentional differences and gaps: per-choice help text and disabled reasons of C# cards are not ported (a card is a
label); the caption column stays at `caption_width` while the fonts scale; the metric accessors that change a
height (`row_height`, `text_size`) are not used because `Widget::measure` and the event hooks have no `Theme`, and
drawing from the theme while hit testing from a constant would disagree. Radii are drawing only, so they are used.

## Tab strip

| C# | Rust | State |
| --- | --- | --- |
| `TextScale` | `TabStrip::text_scale`: title and x scale, tab height `round(32 * scale)`, the room for the x and the minimum tab width scale too | done |
| `MaxTabWidth` cuts the title in the middle with dots | `max_tab_width`: the tab is no wider than the limit (never under the padding plus the x), and the title is cut in the middle (`start...end.ext`) by `middle_cut`, found by bisection | done |
| Strips that are too short scroll | tabs scroll along (`scroll_x`): wheel and sideways scroll while the tabs don't fit, never past either end; tabs out of the strip are neither drawn nor hit | done |
| The open tab is always brought into sight | once for each change of the active tab, the tab count or the strip width, on `tick`; the wheel can scroll it away again | done |
| Drag reorder and tear-off | unchanged (`panels::TabDrag`): it works on the scrolled rectangles, so a drag over a scrolled strip reorders by what is on screen; tear-off events keep the 26/22 thresholds | existing, checked |

Intentional fix: the title area reserved the room for the x also on tabs that cannot be closed; it now reserves it only
on closable ones.

| Auto-scroll while dragging near an edge | `TabStrip::autoscroll` follows the pointer during a drag: within `28 * scale` of an edge (at most a quarter of the strip) the strip scrolls up to 600 units a second, faster the nearer the edge, and the tab is dropped where the slots then are (the drag is told with a move at the pointer). | done |
| Motion reduced (`MotionSpeed` 0) | `Appearance::motion_speed() == 0` steps the autoscroll instead: 48 units every 0.25 s at an edge; the tab-reorder springs of the drag already snap | done |
| `HideClippedTabs` | `hide_clipped_tabs`: an inactive tab that is cut off at an edge is neither drawn nor hit (the open one never is); a tab is no wider than the strip; the wheel scrolls by whole tabs | done |
| Reveal and cancel | a drag that ends or is cancelled (Escape, focus lost, pointer cancel) puts the tab back by the drag's own undo, and the open tab is brought into sight again afterwards; no reveal runs during a drag, so it cannot fight the autoscroll | done |

Gaps, not ported: eased tab scroll, overscroll stretch, the sliding active pill, per-tab icon, modified dot, pin, presence
colours and tooltips.

Performance: the autoscroll costs a layout pass and a drag update only on the frames the strip actually moved. Tab widths are measured once per layout pass (paint, hit test); only tabs in sight are drawn; the title is
cut only when a limit is set and the title does not fit.

## Checks

`tests/table_form_contracts.rs` holds the regression sources, none run: text scale of rows and headers, `freeze_first`
header sorting through `Ui::update` with and without the frozen column, form row scale and measure, the card grid's
effect on height, arrow-key editing with its events, read-only cards, `validate_choices`, tab scale, `max_tab_width`,
overflow clamping, hit testing of scrolled tabs and reveal of the active tab by `End`.

Added with the theme and autoscroll work: the default of `freeze_first` and the guard for a first column as wide as the
table, a theme row height that is not added twice or put over a set one (table, list box), the text ratio of a theme
over the form, the table and the tabs, hidden clipped tabs, autoscroll of a drag to the edge with the drop counted
where it went, and cancellation with the open tab brought back into sight.

## Phase 1 baseline failures (native `cargo test --workspace --all-features --no-fail-fast`)

Rows from `target/astra-integration/native-baseline/all-failures.tsv` in this scope: three.

| Test | Cause | Fix |
| --- | --- | --- |
| `horizon-layout` `reference_layout::an_offset_said_outright_is_taken_as_it_is_with_rows_put_in_above` (got 700, expected 500) | `VirtualStack::set_scroll_offset` did not say the offset outright: the anchor shift of the rows put in above was added to it. C# `Offset = ...` sets `offsetSaid`, which the next layout honours before anything else. | `set_scroll_offset` sets `offset_said` (only when it changes the offset, so a caller that clamps every frame says nothing); the layout skips the anchor shift and the held row when it is set. A reveal and a direct `scroll_to` say it too. |
| `horizon-layout` `reference_layout::a_row_held_stays_put_as_rows_estimated_short_come_in_over_it_and_measure_taller` (row 51 not realized) | `anchor_to` made the next layout skip the anchor shift altogether, the opposite of C#, where a held row is the one the shift and the measuring keep in place (`holding`). Row 51 was left at offset 0, far out of the realized window. | A held anchor takes the shift, and stays held through the layouts that take in the measuring of the rows round it (those after a change), until a layout finds nothing new. |
| `horizon-ui` `table_form_contracts::the_active_tab_is_brought_into_sight_by_the_keyboard` | Faulty fixture of mine: it measured the tabs with `Font::mono()` while the `Ui` laid them out with its own font, so the widths disagreed. | Both Rig-based tab tests take `rig.ui.font`. No assertion weakened. |

Test change with source evidence: `a_scroll_between_two_layouts_goes_on_from_where_the_rows_put_in_above_left_it` moved the
view with `set_scroll_offset`, but C# (`VirtualStackTests.cs:341`) uses `stack.Pan(0, -15)`, which does not say the offset
outright. With the two C# behaviours now told apart, it uses the new `VirtualStack::pan_by(f32) -> bool`; the expected
numbers (1010 - 15 + 200, row 60 at +15) are unchanged.

Shared need: `horizon-ui/src/containers.rs` moves the view with `set_scroll_offset` for the wheel ease (line ~569) and for
reveals. The clamp call (`clamp_scroll`) is harmless (same offset says nothing), but the eased wheel step is a pan: it
should call `pan_by(next - before)` so rows put in above during the ease still move the view, as the C# ease does.

Reproduce: `cargo test -p horizon-layout --test reference_layout` (14 passed) and
`cargo test -p horizon-ui --test table_form_contracts` (all passed), on `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`.

## Locale (`@key` text)

Resolved at paint, measure, hit test and selection with the active `LocaleSnapshot` (`crate::controls::shown`, borrows
when the text is plain or has no translation, so plain text does not allocate). Only where C# `Resolve`s:

| Widget | Resolved | Kept as written |
| --- | --- | --- |
| `Label` | text (size, wrap, runs, selection, hit, copy, word/line snap) | `plain_text()` and the setter keep the key |
| `Button` | label (measure, paint) | `Submitted` carries no text |
| `ToggleButton` | label (measure, paint) | |
| `TextBox` | placeholder (measure, paint) and button label | the edited text, always literal |
| `Dropdown` | selected label and the list rows | `Submitted` action and type-to-filter use the authored text; the "Select..." prompt is literal |
| `ListBox` | row labels | `Submitted` action and type-to-filter use the authored text |

Not resolved, as in C#: `Table`, `FormPanel`, `TabStrip(View)` (C# draws their text directly), and `CheckBox`,
`RadioButton`, `Slider`, `NumericBox` (no C# widget or no `Resolve` call). `@@x` shows `@x`. A language change never
rewrites the authored key. Tooltip text is returned borrowed by `Widget::tooltip`, so the runtime has to resolve it.

Test: `a_key_text_is_shown_as_the_locale_has_it_and_stays_the_key` switches `Ui::set_locale` / `set_strings` (UI strings
take precedence) over labels and a button with `@menu.quit` from `MemorySource` + `Localization::load_from_source`; asserts
the width follows the language, the key stays, plain and `@@` text do not change.

## Layout regression coverage

`a_grid_in_a_stack_is_as_big_as_its_cells_and_its_cells_are_pressed_where_they_are` builds the gallery layout scene's grid
headless and asserts the size (as big as three cells by two with the gaps), the relative cell positions, and presses
aimed at the cell bounds. It passes; no timing, no GPU, no sleep. It is not tied to any cause of the gallery
`check-ui-layout` failure, which the later native reruns (38/38, 36/36, both instrumented and default) did not reproduce,
and no mechanism has been shown. The first failed assertion there was the size check, everything after it was aimed at
bounds, so it is a symptom chain, not a second finding.
