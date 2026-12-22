# Mixed-direction editor geometry: what is checked and what is not

Fills the gap `ui.md` names for CodeEditor (bidi seams with mixed inlays, combining marks at IME boundaries, native
composition event order, wrapped selection motion). The checks are `crates/horizon-ui/tests/editor_bidi_workflows.rs`,
which use the real `CodeEditor` (alone, and inside `Ui` for the composition cases) with the shipped Inter font, no GPU,
no window and no platform IME. Run: `cargo test -p horizon-ui --test editor_bidi_workflows` on
`CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`.

## References

The C# editor has no bidirectional text, so there is no C# reference for the direction cases. Their reference is the
shaped layout the editor itself shares (`TextLayout::x_at`, `hit`, `selection_rects`) and UAX #9 for the paragraph level.
Where C# does have the case, it is the reference: `CodeEditorInlaysTests.cs` and `CodeEditor.Inlays.cs` (inlays through
edits), `CodeEditorPredictionTests.cs` (one undo for an accepted prediction), `Pass4CodeEditorTests.cs` (wrapped pieces).
Already covered in `editor_geometry_contracts.rs` and not repeated: a wrapped preedit that does not touch undo, one
hint hit in mixed text, the prediction island kept through a full replacement.

## What each test settles

Logical and visual results are kept apart: a click is judged by where the caret is drawn, the arrow keys by the columns
they visit.

| Test | Settles |
| --- | --- |
| `a_click_inside_either_edge_of_every_cluster_lands_on_the_stop_it_is_nearest_to` | For every cluster of three mixed rows (Hebrew inside Latin, Hebrew first, Arabic), a click 0.5 inside each edge gives the logical column the direction of that cluster says (LTR left edge = start, RTL left edge = end) and the stop on the returned side is drawn where the click was. |
| `the_seams_are_two_places_for_one_column` | The fixture has a column with two places (`TextLayout::x_at` differs upstream and downstream). A click on each keeps its side, and the caret is drawn at the clicked one. Affinities are read off the layout, not assumed. |
| `a_click_on_either_side_of_a_seam_puts_the_caret_where_it_was_clicked` | The same for every stop of the three rows, through real pointer events. |
| `the_right_arrow_walks_the_text_in_logical_order_whatever_way_the_run_is_drawn` | One stop per grapheme in logical order; inside a run the caret moves the way the run is drawn. Keyboard is logical, drawing is visual. |
| `combining_and_supplementary_text_is_one_stop_and_a_hit_never_lands_inside_it` | Combining marks, Hebrew points, an emoji, a CJK character outside the BMP, a ZWJ family: columns inside a cluster draw at its start, a 0.25 px sweep only returns grapheme boundaries, the arrow keys cross a cluster in one press. |
| `an_inlay_pushes_what_is_drawn_to_the_right_of_its_anchor_in_either_direction` | Hint at the start of the Hebrew word, inside it, at its end and at both ends of the line: exactly what is drawn right of the anchor moves by the pill width, nothing stands inside the pill, a click in it is the anchor on the downstream side. |
| `clicks_around_inlays_in_mixed_text_keep_their_side`, `wrapped_rows_with_inlays_put_every_column_on_one_row_in_order` | Seam clicks with one or several hints, unwrapped and wrapped at three widths. |
| `a_wrapped_row_that_opens_in_...` (two) | The stops of a wrapped row against the same row shaped with the line's paragraph direction. Both directions passed. |
| `a_selection_across_directions_paints_one_box_per_visual_run` | Quads painted for a selection against the runs `selection_rects` gives, calibrated on a Latin selection. This integration case compares counts. The editor unit suite separately inspects emitted geometry with `Canvas::quad_geometry`. |
| `typing_before_a_hint_...`, `an_edit_in_mixed_text_...` | Inlays through document edits, C# `CodeEditorInlaysTests`. Both edit cases passed. |
| `a_prediction_of_edits_in_mixed_text_is_one_undo_...`, `a_prediction_that_a_hit_has_made_stale_...` | Three edits over two lines of Hebrew, combining and supplementary text accepted at once: text, caret after the last edit, one undo, one redo; a stale prediction is refused and changes nothing. |
| three composition tests through `Ui` | A preedit of Hebrew, Latin and a combining mark wraps over several rows: text and version untouched, the next line pushed down, the candidate window (`Ui::ime_area`) at the caret on the wrapped row. Cancelled: everything back as it was. Committed (`Text` after the preedit): one insertion, caret after it, one undo. Focus lost in the middle: dropped without a trace. |

## Native evidence on 20 December 2026

All 18 `editor_bidi_workflows` cases passed in `%LOCALAPPDATA%\HorizonNativePhase1\gallery-evidence\editor-terminal-native1.log`. The same log records 26 passing editor contracts and nine passing geometry contracts. The original failures were retained in the suite.

- `editor/shaped.rs` now takes the paragraph direction from the complete logical line when shaping wrapped rows. Both the Hebrew-opening continuation of a left-to-right paragraph and the Latin-opening continuation of a right-to-left paragraph passed. Mixed Hebrew and Arabic cluster-edge clicks, caret affinity and grapheme movement also passed.
- `editor/inlays.rs` maps anchors through a bounded edit journal in `horizon-text`. The original typing-before and typing-after case and the mixed-text edit case passed. Rewrites and history changes can fall back to common prefix and suffix matching. A hint inside an ambiguous replacement can still be dropped until the language service refreshes it.
- `a_selection_across_directions_paints_one_box_per_visual_run` passed its count comparison. The separate `mixed_direction_selected_quads_match_shaped_positions_and_widths` unit test passed in `editor-rt7.log` (98 passing focused units). It subtracts the caret-only canvas from the selected canvas for three byte ranges in each of two mixed Latin/Hebrew and Latin/Arabic lines. It compares each remaining row-height quad against the shaped visual runs, including absolute origin, horizontal position, width and the editor's two-pixel minimum. These checks cover the specified unwrapped fixtures.

## Not verified

- **Native IME.** The composition tests feed `InputEvent::Composition` and `Text` as a platform would. They show what the
  editor does with those events, not that any IME sends them in that order, nor candidate window placement by a real
  platform, nor dead-key or Korean/Japanese commit sequences. Needs the native shell.
- **Wrapped selections with multiple hints.** The direct quad comparison covers unwrapped rows without pills. Wrapped caret movement and inlay hit tests provide separate evidence.
- **Inter's own Hebrew and Arabic glyphs.** The tests judge geometry (advances and clusters). Whether a fallback face
  draws a given glyph is a rendering check.
- **Visual comparison with C#**, which does not shape these scripts.
