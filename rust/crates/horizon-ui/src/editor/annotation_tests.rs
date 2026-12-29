//! Real editor row, input and paint paths. Coordinates and document columns are
//! respectively logical pixels and UTF-8 byte offsets.
use super::*;
use horizon_input::{Modifiers, Pointer};
use std::rc::Rc;

fn view() -> Rect {
    Rect::new(20., 30., 800., 420.)
}
fn context(bounds: Rect) -> EventCtx {
    EventCtx::new(bounds, bounds, true, true, false, true, Font::mono())
}
fn paint(ed: &CodeEditor, bounds: Rect) {
    ed.paint(&mut Paint {
        canvas: &mut Canvas::new(),
        font: &Font::mono(),
        theme: &crate::Theme::dark(),
        bounds,
        viewport: bounds,
        scale: 1.,
        focused: true,
        hovered: true,
        pressed: false,
        enabled: true,
    });
}
/// The colours of the letters whose top is above `y`, as they are painted.
fn inks_above(ed: &CodeEditor, bounds: Rect, y: f32) -> std::collections::BTreeSet<String> {
    let mut canvas = Canvas::new();
    ed.paint(&mut Paint {
        canvas: &mut canvas,
        font: &Font::mono(),
        theme: &crate::Theme::dark(),
        bounds,
        viewport: bounds,
        scale: 1.,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    let part = |line: &str, key: &str| {
        let from = line.find(key).unwrap() + key.len();
        line[from..].split(']').next().unwrap().to_owned()
    };
    let snapshot = Canvas::render_snapshots([&canvas]);
    let quads = snapshot[0].iter().filter(|l| l.starts_with("quads Quad "));
    quads
        .filter(|l| part(l, "uv: [").split(',').any(|v| v.trim() != "0.0"))
        .filter(|l| {
            let origin = part(l, "origin: [");
            let mut at = origin.split(',').map(|v| v.trim().parse::<f32>().unwrap());
            // Past the numbers of the lines.
            at.next().unwrap() > bounds.x + 80. && at.next().unwrap() < y
        })
        .map(|l| part(l, "start: ["))
        .collect()
}
/// How many shapes go from one side of the editor to the other.
fn as_wide_as_the_editor(ed: &CodeEditor) -> usize {
    let mut canvas = Canvas::new();
    ed.paint(&mut Paint {
        canvas: &mut canvas,
        font: &Font::mono(),
        theme: &crate::Theme::dark(),
        bounds: view(),
        viewport: view(),
        scale: 1.,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    canvas.quad_geometry().filter(|(_, quad)| quad.width > view().width * 0.9).count()
}
#[test]
fn an_editor_in_a_field_has_no_frame_of_its_own() {
    let mut ed = CodeEditor::new("one line");
    ed.line_numbers = false;
    ed.set_minimap(false);
    ed.set_gutter_interactive(false);
    assert!(as_wide_as_the_editor(&ed) > 1);
    ed.set_in_a_field(true);
    assert_eq!(as_wide_as_the_editor(&ed), 1, "only the background is left");
}
fn pointer(ed: &mut CodeEditor, phase: Phase, point: Vec2) {
    ed.event(
        &mut context(view()),
        &Event {
            time: 1.,
            event: InputEvent::Pointer(Pointer::mouse(phase, point, MouseButton::Left)),
            modifiers: Modifiers::default(),
            mouse: point,
        },
    );
}
fn pos(l: usize, c: usize) -> TextPosition {
    TextPosition::new(l, c)
}
fn hint(id: &str, line: usize, column: usize, text: &str) -> AgentHint {
    AgentHint {
        id: id.into(),
        line,
        column,
        text: text.into(),
    }
}

#[test]
fn block_height_rounding_and_owner_replacement() {
    assert_eq!(BlockSpace::rows_for(0., 16.), 1);
    assert_eq!(BlockSpace::rows_for(33., 0.), 1);
    assert_eq!(BlockSpace::rows_for(32.01, 16.), 2);
    assert_eq!(BlockSpace::rows_for(32.1, 16.), 3);
    let mut ed = CodeEditor::new("one\ntwo");
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.set_block_space("a", 0, true, h + 1.);
    ed.set_block_space("a", 0, true, h + 1.);
    ed.set_block_space("b", 0, true, 0.);
    assert_eq!(ed.block_row_count(&f), 3);
    let a = ed.block_space_bounds("a", view(), &f).unwrap();
    let b = ed.block_space_bounds("b", view(), &f).unwrap();
    assert_eq!(a.y, view().y);
    assert_eq!(a.bottom(), b.y);
    assert_eq!(b.bottom() + h, ed.caret_screen_pos(view(), &f).unwrap().y);
    ed.set_block_space("a", 1, false, h);
    assert_eq!(ed.block_spaces().len(), 2);
    assert_eq!(ed.block_row_count(&f), 2);
    ed.clear_block_space("a");
    assert!(ed.block_space_bounds("a", view(), &f).is_none());
}

#[test]
fn hidden_lines_have_no_rows_and_keep_the_space_between() {
    for wrap in [false, true] {
        let mut ed = CodeEditor::new("# %%\none\n\n# %%\n# words\n\n# %%\ntwo\n");
        ed.word_wrap = wrap;
        let f = Font::mono();
        let h = ed.effective_line_height(&f);
        ed.set_hidden_lines(&[0..1, 2..7, 8..9]);
        assert_eq!(ed.total_visual_rows(view(), &f), 2);
        let room = |line, rows| BlankRows { line, above: false, rows };
        ed.set_blank_rows("page", &[room(0, 1), room(2, 3), room(8, 2)]);
        assert_eq!(ed.total_visual_rows(view(), &f), 8);
        assert_eq!(ed.block_row_count(&f), 6);
        paint(&ed, view());
        let shown = ed.blank_rows_shown("page");
        let places: Vec<_> = shown.iter().map(|(_, place)| ((place.y - view().y) / h, place.height / h)).collect();
        assert_eq!(places, [(0., 1.), (2., 3.), (6., 2.)], "wrap {wrap}");
        assert_eq!(ed.doc.caret(), pos(1, 0));
        ed.move_visual_rows(view(), &f, 1, false);
        assert_eq!(ed.doc.caret(), pos(7, 0));
        ed.move_visual_rows(view(), &f, 1, false);
        assert_eq!(ed.doc.caret(), pos(7, 0));
        assert_eq!(ed.caret_screen_pos(view(), &f).unwrap().y, view().y + 6. * h);
        ed.move_visual_rows(view(), &f, -1, false);
        assert_eq!(ed.doc.caret(), pos(1, 0));
        ed.set_hidden_lines(&[]);
        assert_eq!(ed.total_visual_rows(view(), &f), 15);
    }
}

#[test]
fn gaps_do_not_capture_selection_caret_or_ime() {
    let mut ed = CodeEditor::new("abc\ndef");
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.set_block_space("host", 0, false, h * 4.);
    let gap = ed.block_space_bounds("host", view(), &f).unwrap();
    assert_eq!(ed.point_to_position(view(), &f, gap.center()), pos(0, 3));
    ed.move_visual_rows(view(), &f, 1, true);
    assert_eq!(ed.doc.caret(), pos(1, 0));
    assert_eq!(ed.doc.selection().anchor, pos(0, 0));
    let bottom = ed.caret_screen_pos(view(), &f).unwrap();
    assert_eq!(bottom.y, gap.bottom() + h);
    assert_eq!(
        ed.point_to_position(view(), &f, bottom - Vec2::Y * h * 0.5),
        pos(1, 0)
    );
    let mut ctx = context(view());
    ed.update_ime_area(&mut ctx, view(), &f);
    assert_eq!(ctx.take_ime_area().unwrap().y, gap.bottom());
    paint(&ed, view());
    ed.move_visual_rows(view(), &f, -1, false);
    assert_eq!(ed.doc.caret(), pos(0, 0));
}

#[test]
fn folds_hide_above_slots_and_keep_below_slots_on_the_header() {
    let mut ed = CodeEditor::new("head\n  nested\n  inner\nafter");
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.set_block_space("hidden", 1, true, h);
    ed.set_block_space("retained", 2, false, h);
    ed.collapse_range(0, 2);
    assert_eq!(ed.block_row_count(&f), 1);
    assert!(ed.block_space_bounds("hidden", view(), &f).is_none());
    assert_eq!(
        ed.block_space_bounds("retained", view(), &f).unwrap().y,
        view().y + h
    );
    ed.move_visual_rows(view(), &f, 1, false);
    assert_eq!(ed.doc.caret(), pos(3, 0));
    ed.unfold_all();
    assert_eq!(ed.block_row_count(&f), 2);
}

#[test]
fn a_level_or_all_inside_of_one_range_is_folded() {
    let text = "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1\n    }\n  },\n  \"d\": {\n    \"e\": 2\n  }\n}\n";
    let mut ed = CodeEditor::new(text);
    ed.set_language(Language::Json);
    ed.fold_all(1);
    assert_eq!(ed.folded_lines(), [0, 1, 2, 6]);
    ed.unfold_all();
    ed.fold_level(2);
    assert_eq!(ed.folded_lines(), [1, 6]);
    ed.unfold_all();
    // The range that is being worked in stays open.
    ed.doc.move_to(pos(3, 0), false);
    ed.fold_level(2);
    assert_eq!(ed.folded_lines(), [6]);
    ed.fold_level(3);
    assert_eq!(ed.folded_lines(), [6]);
    ed.doc.move_to(pos(1, 0), false);
    ed.fold_at_caret_and_inside();
    assert_eq!(ed.folded_lines(), [1, 2, 6]);
    ed.unfold_at_caret_and_inside();
    assert_eq!(ed.folded_lines(), [6]);
}

#[test]
fn all_but_the_range_with_the_caret_is_folded_and_opened() {
    let text = "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1\n    }\n  },\n  \"d\": {\n    \"e\": 2\n  }\n}\n";
    let mut ed = CodeEditor::new(text);
    ed.set_language(Language::Json);
    ed.doc.move_to(pos(1, 4), false);
    ed.fold_all_but_here();
    assert_eq!(ed.folded_lines(), [6], "what is around it and in it stays");
    ed.unfold_all();
    ed.fold_level(3);
    ed.fold_level(2);
    assert_eq!(ed.folded_lines(), [2, 6]);
    ed.unfold_all_but_here();
    assert_eq!(ed.folded_lines(), [2]);
}

#[test]
fn the_caret_goes_out_from_fold_to_fold() {
    let text = "{\n  \"a\": {\n    \"b\": {\n      \"c\": 1\n    }\n  }\n}\n";
    let mut ed = CodeEditor::new(text);
    ed.set_language(Language::Json);
    ed.doc.move_to(pos(3, 8), false);
    for at in [pos(2, 4), pos(1, 2), pos(0, 0)] {
        assert!(ed.go_to_parent_fold());
        assert_eq!(ed.doc.caret(), at);
    }
    assert!(!ed.go_to_parent_fold());
}

#[test]
fn wrapped_text_and_lenses_keep_their_own_rows() {
    let mut ed =
        CodeEditor::new("a long line of words that must wrap several times before ending\nnext");
    ed.set_word_wrap(true);
    ed.set_lenses(vec![CodeLensItem {
        line: 0,
        title: "title".into(),
        above: true,
        command: "run".into(),
    }]);
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    let b = Rect::new(10., 20., 165., 500.);
    let old = ed.position_screen_pos(b, &f, pos(1, 0)).unwrap();
    assert!(old.y > b.y + 3. * h);
    ed.set_block_space("before", 0, true, h);
    ed.set_block_space("after", 0, false, h * 2.);
    let now = ed.position_screen_pos(b, &f, pos(1, 0)).unwrap();
    assert_eq!(now.y, old.y + 3. * h);
    assert_eq!(ed.caret_screen_pos(b, &f).unwrap().y, b.y + 3. * h);
    assert_eq!(
        ed.block_space_bounds("after", b, &f).unwrap().bottom(),
        now.y - h
    );
    paint(&ed, b);
}

#[test]
fn prediction_rows_precede_the_trailing_slot() {
    let mut ed = CodeEditor::new("a\nb");
    ed.doc.move_to(pos(0, 1), false);
    assert!(ed.set_prediction(
        vec![horizon_text::TextEdit {
            start: pos(0, 1),
            end: pos(0, 1),
            text: "\nnew".into()
        }],
        None
    ));
    assert_eq!(ed.prediction_last_line(), Some(0));
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.set_block_space("after", 0, false, h);
    let gap = ed.block_space_bounds("after", view(), &f).unwrap();
    assert_eq!(gap.y, view().y + 2. * h);
    assert_eq!(
        ed.position_screen_pos(view(), &f, pos(1, 0)).unwrap().y,
        gap.bottom() + h
    );
    ed.clear_prediction();
    assert_eq!(ed.prediction_last_line(), None);
    assert_eq!(
        ed.block_space_bounds("after", view(), &f).unwrap().y,
        gap.y - h
    );
}

#[test]
fn insert_delete_and_undo_move_slots_with_their_source() {
    let mut ed = CodeEditor::new("one\ntwo\nthree");
    ed.set_block_space("a", 0, true, 10.);
    ed.set_block_space("b", 2, false, 10.);
    ed.insert_text("\n");
    assert_eq!(ed.block_spaces()[0].line, 1);
    assert_eq!(ed.block_spaces()[1].line, 3);
    ed.document_mut().backspace();
    assert_eq!(ed.block_spaces()[0].line, 0);
    assert_eq!(ed.block_spaces()[1].line, 2);
    ed.document_mut().undo();
    assert_eq!(ed.block_spaces()[1].line, 3);
}

#[test]
fn reveal_restores_scroll_unless_the_user_moved() {
    let mut ed = CodeEditor::new("line\n".repeat(80));
    let mut ctx = context(view());
    for manual in [false, true] {
        ed.set_block_space("a", 60, false, 50.);
        ed.reveal_block_space("a");
        ed.tick(&mut ctx, 0.);
        let gap = ed.block_space_bounds("a", view(), &ctx.font).unwrap();
        assert!(view().contains_rect(gap));
        if manual {
            ed.scroll.get_mut().y = 36.;
        }
        ed.clear_block_space("a");
        assert_eq!(ed.scroll.get().y, if manual { 36. } else { 0. });
    }
}

#[test]
fn opening_a_slot_above_the_scrolled_view_keeps_the_top_line_stationary() {
    let mut ed = CodeEditor::new("a\n".repeat(80));
    let f = Font::mono();
    ed.scroll_to_range(view(), &f, 50, 0);
    paint(&ed, view());
    let before = ed.caret_screen_pos(view(), &f);
    ed.set_block_space("a", 0, true, 60.);
    assert_eq!(before, ed.caret_screen_pos(view(), &f));
    ed.clear_block_space("a");
    assert_eq!(before, ed.caret_screen_pos(view(), &f));
}

#[test]
fn agent_close_stays_in_view_reports_id_and_preserves_the_source() {
    let mut ed = CodeEditor::new("abc".repeat(250));
    ed.set_minimap(true);
    let long = "a\r\nb".repeat(60);
    ed.set_agent_hints(vec![hint("id", 0, 10, &long)]);
    let dismissed = Rc::new(RefCell::new(String::new()));
    let target = dismissed.clone();
    ed.on_agent_hint_dismissed = Some(Box::new(move |id| id.clone_into(&mut target.borrow_mut())));
    let version = ed.doc.version();
    paint(&ed, view());
    let close = ed.agent_hint_dismiss_bounds("id").unwrap();
    assert!(view().contains_rect(close));
    // Short single-line document auto-hides the minimap, so keep close inside the text viewport (or minimap if shown).
    let content_h = ed.effective_line_height(&Font::inter()) * ed.doc.line_count().max(1) as f32;
    let right_limit = minimap_rect_for_content(view(), true, content_h)
        .map_or(view().right(), |r| r.x);
    assert!(close.right() <= right_limit);
    pointer(&mut ed, Phase::Move, close.center());
    assert_eq!(ed.tooltip(), Some(long.as_str()));
    pointer(&mut ed, Phase::Down, close.center());
    assert_eq!(&*dismissed.borrow(), "id");
    assert_eq!(ed.doc.version(), version);
    assert!(ed.agent_hints().is_empty());
    assert!(!ed.dismiss_agent_hint("id"));
}

#[test]
fn marker_versions_do_not_resurrect_after_an_edit() {
    let mut ed = CodeEditor::new("alpha\nbeta");
    ed.set_jump_markers(vec![JumpMarker {
        line: 1,
        start_column: 0,
        end_column: 4,
        tooltip: "rename".into(),
    }]);
    ed.set_jump_hint(0, Some("Tab down"));
    ed.set_agent_hints(vec![hint("test", 0, 0, "help")]);
    ed.set_block_space("gap", 0, false, 32.);
    paint(&ed, view());
    let f = Font::mono();
    let point = ed.position_screen_pos(view(), &f, pos(1, 2)).unwrap() - Vec2::Y * 5.;
    pointer(&mut ed, Phase::Move, point);
    assert_eq!(ed.tooltip(), Some("rename"));
    ed.insert_text("x");
    assert_eq!(ed.jump_hint(), None);
    assert!(ed.jump_markers().is_empty());
    assert!(ed.agent_hints().is_empty());
    assert_eq!(ed.tooltip(), None);
    assert!(ed.agent_hint_dismiss_bounds("test").is_none());
    ed.set_jump_hint(0, Some("new"));
    assert!(ed.jump_markers().is_empty());
    ed.set_jump_hint(0, None);
    assert_eq!(ed.jump_hint(), None);
}

#[test]
fn multiple_hints_share_the_visible_row_and_folded_hints_have_no_hit() {
    let mut ed = CodeEditor::new("top\n    child\nend");
    let b = Rect::new(30., 10., 240., 200.);
    ed.set_agent_hints(vec![
        hint("a", 0, 0, &"wide ".repeat(40)),
        hint("b", 0, 1, "other"),
        hint("c", 1, 4, "nested"),
    ]);
    paint(&ed, b);
    let a = ed.agent_hint_dismiss_bounds("a").unwrap();
    let other = ed.agent_hint_dismiss_bounds("b").unwrap();
    assert!(a.right() < other.x && b.contains_rect(other));
    assert!(ed.agent_hint_dismiss_bounds("c").is_some());
    ed.collapse_range(0, 1);
    paint(&ed, b);
    assert!(ed.agent_hint_dismiss_bounds("c").is_none());
}

#[test]
fn minimap_rows_keep_lens_gap_and_fold_offsets() {
    let mut ed = CodeEditor::new("top\nchild\nend");
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.set_block_space("a", 0, true, h * 2.);
    ed.set_block_space("b", 1, false, h);
    ed.set_lenses(vec![CodeLensItem {
        line: 0,
        title: "run".into(),
        above: true,
        command: "run".into(),
    }]);
    ed.collapse_range(0, 1);
    let mut rows = Vec::new();
    ed.minimap_source_rows(h, &mut rows);
    assert_eq!(rows, [3, usize::MAX, 5]);
    assert_eq!(ed.total_visual_rows(view(), &f), 6);
    ed.set_minimap(true);
    paint(&ed, view());
}

#[test]
fn jumping_clamps_utf8_and_centers_the_unfolded_source_row() {
    let mut ed = CodeEditor::new("a\u{00e9}x\n".repeat(90));
    let f = Font::mono();
    let h = ed.effective_line_height(&f);
    ed.collapse_range(20, 50);
    ed.set_block_space("above", 33, true, 2. * h);
    ed.scroll_to_range(view(), &f, 40, 2);
    assert_eq!(ed.doc.caret(), pos(40, 1));
    let screen = ed.caret_screen_pos(view(), &f).unwrap();
    assert!((screen.y - h * 0.5 - view().center().y).abs() < 0.1);
    assert_eq!(
        ed.point_to_position(view(), &f, screen - Vec2::Y * h * 0.5),
        pos(40, 1)
    );
}

#[test]
fn wrapped_preedit_at_column_zero_moves_the_trailing_slot_but_not_the_leading_one() {
    let b = Rect::new(10., 20., 200., 1000.);
    let mut ctx = context(b);
    let mut ed = CodeEditor::new("tail\nnext");
    ed.set_word_wrap(true);
    ed.set_block_space("above", 0, true, 12.);
    ed.set_block_space("below", 0, false, 12.);
    let before = ed.block_space_bounds("below", b, &ctx.font).unwrap();
    let text = "e\u{301}x".repeat(40);
    ed.event(
        &mut ctx,
        &Event {
            time: 1.,
            mouse: Vec2::ZERO,
            modifiers: Default::default(),
            event: InputEvent::Composition {
                cursor: Some(text.len()..text.len()),
                text,
            },
        },
    );
    assert_eq!(ed.block_space_bounds("above", b, &ctx.font).unwrap().y, b.y);
    let below = ed.block_space_bounds("below", b, &ctx.font).unwrap();
    assert!(below.y > before.y);
    assert_eq!(
        below.bottom() + ed.effective_line_height(&ctx.font),
        ed.position_screen_pos(b, &ctx.font, pos(1, 0)).unwrap().y
    );
    assert_eq!(ed.doc.text(), "tail\nnext");
    paint(&ed, b);
}

#[test]
fn external_scroll_survives_first_paint_and_reclamps_on_resize_and_replacement() {
    let mut ed = CodeEditor::new(&"line\n".repeat(100));
    ed.sticky_scroll = false;
    let font = Font::mono();
    let h = ed.effective_line_height(&font);
    ed.document_mut().select(pos(12, 0), pos(12, 3));
    ed.set_scroll_pixels(10. * h);
    paint(&ed, view());
    assert_eq!(ed.scroll_pixels(), 10. * h);
    assert_eq!(
        ed.point_to_position(view(), &font, view().min() + Vec2::new(125., h * 0.5))
            .line,
        10
    );
    assert_eq!(ed.document().selected_text(), "lin");
    ed.set_scroll_pixels(f32::MAX);
    assert_eq!(ed.scroll_pixels(), ed.max_scroll(view(), &font).y);
    let taller = Rect::new(20., 30., 800., 620.);
    paint(&ed, taller);
    assert_eq!(ed.scroll_pixels(), ed.max_scroll(taller, &font).y);
    ed.document_mut().replace("one line");
    paint(&ed, taller);
    assert_eq!(ed.scroll_pixels(), 0.);
}

#[test]
fn authored_text_quads_keep_identity_across_scroll_selection_and_append() {
    let mut ed = CodeEditor::new(&"xxxxxxxxxxxxxxxxxxxxxxxx\n".repeat(80));
    ed.sticky_scroll = false;
    ed.set_minimap(false);
    let font = Font::mono();
    let h = ed.effective_line_height(&font);
    let draw = |editor: &CodeEditor| {
        let mut canvas = Canvas::new();
        editor.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &crate::Theme::dark(),
            bounds: view(),
            viewport: view(),
            scale: 1.,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        let mut appended = Canvas::new();
        appended.append(&canvas);
        let quads: Vec<_> = canvas.quad_geometry().collect();
        assert_eq!(quads, appended.quad_geometry().collect::<Vec<_>>());
        quads
    };
    let before = draw(&ed);
    ed.document_mut().select(pos(2, 3), pos(8, 12));
    ed.set_scroll_pixels(h * 2.);
    let after = draw(&ed);
    let mut stable = std::collections::HashSet::new();
    for (id, b) in before {
        if b.x > 130.
            && b.width < h
            && b.y > view().y + h * 3.
            && b.y < view().y + h * 9.
            && after.iter().any(|(other, a)| {
                id == *other && (a.x - b.x).abs() < 0.01 && (a.y - b.y + 2. * h).abs() < 0.1
            })
        {
            stable.insert(id);
        }
    }
    assert!(
        stable.len() >= 48,
        "only {} distinct stable glyphs",
        stable.len()
    );
}

#[test]
fn minimap_syntax_cells_keep_distinct_keys_when_selection_changes() {
    let mut ed = CodeEditor::new(&"let x = 1;\n".repeat(64));
    ed.set_language(Language::Rust);
    ed.set_minimap(true);
    ed.ensure_highlight();
    let font = Font::mono();
    let map = minimap_rect(view(), true).unwrap();
    let cells = |editor: &CodeEditor| {
        let mut canvas = Canvas::new();
        editor.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &crate::Theme::dark(),
            bounds: view(),
            viewport: view(),
            scale: 1.,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas
            .quad_geometry()
            .filter(|(_, r)| {
                r.x >= map.x + 4.
                    && r.right() <= map.right() - 3.
                    && r.height <= 2.1
                    && r.width <= 3.
            })
            .collect::<Vec<_>>()
    };
    let before = cells(&ed);
    assert!(before.len() >= 64, "expected repeated small syntax cells");
    assert_eq!(
        before
            .iter()
            .map(|(key, _)| *key)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        before.len()
    );
    ed.document_mut().select(pos(0, 0), pos(10, 8));
    assert_eq!(before, cells(&ed));
}

#[test]
fn retained_editor_interpolates_current_content_then_reuses_the_stationary_layer() {
    use crate::compositor::UiCompositor;
    use horizon_input::InputState;
    let mut compositor = UiCompositor::new();
    let module = compositor.create_module();
    let layer = compositor.module_mut(module).unwrap();
    layer.retained = true;
    let mut editor = CodeEditor::new(&"xxxxxxxxxxxxxxxxxxxxxxxx\n".repeat(120));
    editor.sticky_scroll = false;
    editor.set_minimap(false);
    editor.set_agent_hints(vec![hint("note", 7, 2, "Review")]);
    let id = layer.ui.add(editor);
    layer.ui.set_style(
        id,
        horizon_layout::Style {
            size: Vec2::new(650., 300.),
            ..Default::default()
        },
    );
    let screen = Rect::new(0., 0., 800., 600.);
    let update = |c: &mut UiCompositor| c.update(&InputState::default(), screen, 0.016);
    let draw = |c: &mut UiCompositor, f: f32| {
        let frame = c.draw_retained_between(f);
        let geometry = frame
            .layers
            .iter()
            .flat_map(|l| l.quad_geometry())
            .collect::<Vec<_>>();
        (frame.repainted, geometry)
    };
    update(&mut compositor);
    let (_, old) = draw(&mut compositor, 1.);
    assert_eq!(draw(&mut compositor, 0.25).0, 0);
    let scroll = |c: &mut UiCompositor, y| {
        let ed = c
            .module_mut(module)
            .unwrap()
            .ui
            .get_mut::<CodeEditor>(id)
            .unwrap();
        ed.set_scroll_pixels(y);
        ed.document_mut().select(pos(3, 0), pos(6, 10));
        update(c);
    };
    let close = |c: &UiCompositor| {
        c.module(module)
            .unwrap()
            .ui
            .get::<CodeEditor>(id)
            .unwrap()
            .agent_hint_dismiss_bounds("note")
            .unwrap()
    };
    let initial_hit = close(&compositor);
    scroll(&mut compositor, 40.);
    let (count, half) = draw(&mut compositor, 0.5);
    assert_eq!(count, 1);
    assert_eq!(draw(&mut compositor, 0.5).0, 0);
    let middle_hit = close(&compositor);
    assert!((initial_hit.y - middle_hit.y - 40.).abs() < 0.1);
    let (count, new) = draw(&mut compositor, 1.);
    assert_eq!(count, 1);
    assert_eq!(middle_hit, close(&compositor));
    let stable = old
        .iter()
        .filter(|(key, b)| {
            let at = |quads: &[(u64, Rect)], dy: f32| {
                quads.iter().any(|(id, q)| {
                    key == id && (q.y - b.y + dy).abs() < 0.1 && (q.x - b.x).abs() < 0.1
                })
            };
            at(&half, 20.) && at(&new, 40.)
        })
        .count();
    assert!(stable >= 48, "only {stable} glyphs moved with the content");
    let ed = compositor
        .module(module)
        .unwrap()
        .ui
        .get::<CodeEditor>(id)
        .unwrap();
    assert_eq!(ed.scroll_pixels(), 40.);
    assert_eq!(ed.document().selection_end(), pos(6, 10));
    update(&mut compositor);
    draw(&mut compositor, 0.);
    assert_eq!(draw(&mut compositor, 0.75).0, 0);
    scroll(&mut compositor, 500.);
    assert_eq!(draw(&mut compositor, 0.25).1, draw(&mut compositor, 1.).1);
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let previous = ui.appearance();
    let mut appearance = previous;
    appearance.reduce_motion = true;
    ui.set_appearance(appearance);
    scroll(&mut compositor, 520.);
    assert_eq!(draw(&mut compositor, 0.25).1, draw(&mut compositor, 1.).1);
    assert_eq!(draw(&mut compositor, 0.5).0, 0);
    compositor
        .module_mut(module)
        .unwrap()
        .ui
        .set_appearance(previous);
}

#[test]
fn find_pulses_a_shaped_match_and_settles_without_changing_selection() {
    let _normal = crate::Appearance::default().enter();
    let mut ed = CodeEditor::new("abc target abc");
    ed.set_find_query("target", "", Default::default(), false);
    assert!(ed.find_next(true));
    assert!(ed.match_pulse.is_some());
    let selection = ed.document().selection_end();
    let draw = |editor: &CodeEditor| {
        let mut canvas = Canvas::new();
        editor.paint(&mut Paint {
            canvas: &mut canvas,
            font: &Font::mono(),
            theme: &crate::Theme::dark(),
            bounds: view(),
            viewport: view(),
            scale: 1.,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.quad_geometry().count()
    };
    let active = draw(&ed);
    let mut ctx = context(view());
    for _ in 0..120 {
        ed.tick(&mut ctx, 1. / 60.);
    }
    assert!(ed.match_pulse.is_none());
    assert!(active >= draw(&ed) + 2);
    assert_eq!(ed.document().selection_end(), selection);
    ed.trigger_match_pulse(0, usize::MAX, usize::MAX);
    assert!(ed.match_pulse.is_some());
    let _guard = crate::Appearance {
        reduce_motion: true,
        ..Default::default()
    }
    .enter();
    ed.tick(&mut ctx, 0.01);
    assert!(ed.match_pulse.is_none());
    ed.trigger_match_pulse(0, 0, 2);
    assert!(ed.match_pulse.is_none());
}

#[test]
fn mixed_direction_selected_quads_match_shaped_positions_and_widths() {
    let font = Font::inter();
    let bounds = view();
    for text in [
        "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz",
        "abc \u{645}\u{631}\u{62d}\u{628}\u{627} def",
    ] {
        let mut ed = CodeEditor::new(text);
        let code = ed.editor_font(&font);
        let layout = code.layout_shared(text, ed.font_size(), &ed.text_options(None));
        let origin = ed.text_origin_x(bounds, &code);
        let h = ed.effective_line_height(&code);
        let paint = |e: &CodeEditor| {
            let mut canvas = Canvas::new();
            e.paint(&mut Paint {
                canvas: &mut canvas,
                font: &font,
                theme: &crate::Theme::default(),
                bounds,
                viewport: bounds,
                scale: 1.,
                focused: false,
                hovered: false,
                pressed: false,
                enabled: true,
            });
            canvas.quad_geometry().map(|(_, r)| r).collect::<Vec<_>>()
        };
        for range in [1..6, 6..text.len() - 1, 0..text.len()] {
            ed.document_mut()
                .select(pos(0, range.end), pos(0, range.end));
            let plain = paint(&ed);
            ed.document_mut()
                .select(pos(0, range.start), pos(0, range.end));
            let mut added: Vec<_> = paint(&ed)
                .into_iter()
                .filter(|r| {
                    !plain.contains(r)
                        && (r.height - h).abs() < 0.01
                        && (r.y - bounds.y).abs() < 0.01
                        && r.x >= origin - 0.01
                })
                .collect();
            let expected = layout.selection_rects(range.clone());
            assert_eq!(added.len(), expected.len(), "{text} {range:?}: {added:?}");
            for rect in expected {
                let index = added
                    .iter()
                    .position(|r| {
                        (r.x - origin - rect.x).abs() < 0.01
                            && (r.width - rect.width.max(2.)).abs() < 0.01
                    })
                    .unwrap_or_else(|| {
                        panic!("missing {rect:?} in {added:?} relative to {origin}")
                    });
                added.swap_remove(index);
            }
        }
    }
}

#[test]
fn the_lines_held_at_the_top_keep_their_colours() {
    let mut text = String::from("pub fn outer(count: usize) -> bool { // why\n");
    for i in 0..80 {
        text.push_str(&format!("    call({i});\n"));
    }
    text.push('}');
    let mut ed = CodeEditor::new(text);
    assert!(ed.set_language_id("rust"));
    let bounds = view();
    paint(&ed, bounds);
    let line = bounds.y + 20.;
    let there = inks_above(&ed, bounds, line);
    assert!(there.len() > 2, "{there:?}");
    ed.set_scroll_offset(Vec2::new(0., 600.));
    paint(&ed, bounds);
    assert!(!ed.sticky_lines(40).is_empty());
    // Those of the lines that slide under it are there as well.
    assert!(inks_above(&ed, bounds, line).is_superset(&there));
}

#[test]
fn a_long_text_is_looked_through_over_several_frames() {
    let mut text = "fn a() {\n    b();\n}\n".repeat(20_000);
    text.push_str(&"long ".repeat(200));
    let mut ed = CodeEditor::new(text);
    ed.set_textmate_highlighter(None);
    let (bounds, font) = (view(), Font::mono());
    let asks = |ed: &mut CodeEditor| {
        let mut ctx = context(bounds);
        ed.tick(&mut ctx, 0.);
        ctx.needs_redraw()
    };
    let known = |ed: &CodeEditor| {
        let cache = ed.cache.borrow();
        (cache.folds.ranges.len(), cache.max_line_px)
    };
    asks(&mut ed);
    paint(&ed, bounds);
    let (folds, width) = known(&ed);
    assert!(folds > 1_000 && folds < 20_000, "{folds}");
    // One that nobody draws does not keep the window awake.
    assert!(asks(&mut ed) && !asks(&mut ed));

    // Edits in between, in the part that is read and below it.
    for line in [10, 50_000] {
        ed.document_mut()
            .set_caret(TextPosition::new(line, 0), TextPosition::new(line, 0));
        ed.insert_text("{\n\n}\n");
        paint(&ed, bounds);
    }
    let mut frames = 0;
    let asks = |ed: &mut CodeEditor| {
        ed.cache.borrow().folder.wait();
        asks(ed)
    };
    while asks(&mut ed) {
        paint(&ed, bounds);
        frames += 1;
        assert!(frames < 10, "it does not end");
    }
    let whole = CodeEditor::new(ed.document().text());
    whole.ensure_syntax_folds();
    assert_eq!(
        ed.cache.borrow().folds.ranges,
        whole.cache.borrow().folds.ranges
    );
    assert!(known(&ed).1 > width * 5.);
    assert!(ed.max_scroll(bounds, &font).x > 1_000.);
}

/// How far the caret's row is from the top of the view.
fn caret_from_top(ed: &CodeEditor) -> f32 {
    let font = ed.painted().expect("a painted editor").1;
    let row = ed.visual_row_of_pos(view(), &font, ed.doc.caret());
    row as f32 * ed.effective_line_height(&font) - ed.scroll_pixels()
}

/// The server's answer comes a while after a file is opened. The text jumped under the eyes then.
#[test]
fn code_lenses_that_come_in_leave_the_text_where_it_is() {
    let lenses = |lines: &[usize]| {
        let lens = |&line| CodeLensItem { line, title: "1 reference".into(), above: true, command: String::new() };
        lines.iter().map(lens).collect::<Vec<_>>()
    };
    let mut ed = CodeEditor::new("some words\n".repeat(300));
    ed.document_mut().move_to(TextPosition::new(150, 2), false);
    paint(&ed, view());
    let row = ed.effective_line_height(&ed.painted().expect("a painted editor").1);
    ed.set_scroll_pixels(146. * row);
    paint(&ed, view());
    let before = caret_from_top(&ed);
    // They come in above the view and in it, and go again.
    for lines in [&[3, 40, 90, 148][..], &[3, 148, 151], &[]] {
        ed.set_lenses(lenses(lines));
        paint(&ed, view());
        assert!((caret_from_top(&ed) - before).abs() < 1., "{lines:?}");
    }

    // With the caret somewhere else, the line at the top stays there.
    ed.set_scroll_pixels(60. * row);
    paint(&ed, view());
    ed.set_lenses(lenses(&[3, 40]));
    paint(&ed, view());
    assert_eq!(ed.first_visible_line(), 60);

    // At the start of the file the first one is seen.
    ed.set_lenses(Vec::new());
    ed.set_scroll_pixels(0.);
    paint(&ed, view());
    ed.set_lenses(lenses(&[0, 7]));
    paint(&ed, view());
    assert_eq!(ed.scroll_pixels(), 0.);
}

#[test]
fn another_size_of_the_text_leaves_the_caret_where_it_is() {
    let line = "some words that go on for a while ".repeat(9);
    for wrap in [false, true] {
        let mut ed = CodeEditor::new(format!("{line}\n").repeat(300));
        ed.set_word_wrap(wrap);
        ed.document_mut()
            .move_to(TextPosition::new(150, 200), false);
        paint(&ed, view());
        let font = ed.painted().expect("a painted editor").1;
        let row = ed.visual_row_of_pos(view(), &font, ed.doc.caret()) as f32;
        ed.set_scroll_pixels((row - 8.) * ed.effective_line_height(&font));
        paint(&ed, view());
        let (before, scroll) = (caret_from_top(&ed), ed.scroll_pixels());
        for size in [15., 16., 24., 40., 9., 14.] {
            ed.set_font_size(size);
            paint(&ed, view());
            assert!((caret_from_top(&ed) - before).abs() < 1., "{size}, {wrap}");
            assert!(!ed.interpolating(), "nothing slides to the new size");
        }
        assert!((ed.scroll_pixels() - scroll).abs() < 1.);

        // At the lower edge its row is still shown whole.
        ed.set_scroll_pixels(ed.scroll_pixels() - (view().height - before - 25.));
        ed.set_font_size(40.);
        paint(&ed, view());
        let row = ed.effective_line_height(&font);
        assert!((caret_from_top(&ed) + row - view().height).abs() < 1.);

        // A caret out of the view doesn't pull the text to itself.
        ed.set_font_size(14.);
        ed.set_scroll_pixels(1000.);
        paint(&ed, view());
        let top = ed.first_visible_line();
        ed.set_font_size(30.);
        paint(&ed, view());
        assert_eq!(ed.first_visible_line(), top);

        // Two sizes before a paint, and a jump between a size and its paint.
        ed.set_font_size(20.);
        ed.set_font_size(12.);
        paint(&ed, view());
        assert_eq!(ed.first_visible_line(), top);
        ed.set_font_size(20.);
        ed.set_scroll_pixels(3000.);
        paint(&ed, view());
        assert_eq!(ed.scroll_pixels(), 3000.);
    }
}

#[test]
fn rows_stand_as_far_apart_as_was_asked_for_and_the_caret_stays_where_it_is() {
    let mut ed = CodeEditor::new("some words\n".repeat(300));
    ed.document_mut().move_to(TextPosition::new(150, 4), false);
    paint(&ed, view());
    let font = ed.painted().expect("a painted editor").1;
    let usual = ed.effective_line_height(&font);
    assert_eq!(usual, (ed.font_size() * LINE_SPACING).round());
    ed.set_scroll_pixels(142. * usual);
    paint(&ed, view());
    let before = caret_from_top(&ed);
    for spacing in [1.8, 1.3, 2.4, LINE_SPACING] {
        ed.set_line_spacing(spacing);
        paint(&ed, view());
        assert_eq!(ed.effective_line_height(&font), (ed.font_size() * spacing).round());
        assert!((caret_from_top(&ed) - before).abs() < 1., "{spacing}");
    }
    ed.set_line_spacing(0.2);
    assert!(ed.effective_line_height(&font) >= font.line_height(ed.font_size()), "no row is cut off");
    ed.set_line_spacing(f32::NAN);
    assert_eq!(ed.effective_line_height(&font), usual);
}

/// With word wrap every line is walked over, and lines this short are one row there too, so both have to say the same.
#[test]
fn rows_are_found_without_a_walk_over_every_line() {
    let f = Font::mono();
    let text = |n: usize| (0..n).map(|at| format!("line {at}")).collect::<Vec<_>>().join("\n");
    let blank = |line: usize, above: bool, rows: usize| BlankRows { line, above, rows };
    let folds: [&[(usize, usize)]; 4] = [&[], &[(0, 3)], &[(2, 9), (4, 6), (30, 38)], &[(35, 39)]];
    let blanks: [&[BlankRows]; 4] =
        [&[], &[blank(0, true, 2)], &[blank(3, false, 1), blank(5, true, 4), blank(5, false, 2), blank(20, true, 1)], &[blank(39, false, 3)]];
    for folds in folds {
        for blanks in blanks {
            for lenses in [vec![], vec![1, 20, 33]] {
                let mut editors = [CodeEditor::new(text(40)), CodeEditor::new(text(40))];
                for ed in &mut editors {
                    ed.set_blank_rows("host", blanks);
                    ed.set_block_space("other", 12, true, ed.effective_line_height(&f) * 1.5);
                    let lens = |line: usize| CodeLensItem { line, title: "a lens".into(), above: true, command: String::new() };
                    ed.set_lenses(lenses.iter().copied().map(lens).collect());
                    ed.fold_lines(folds);
                }
                editors[1].set_word_wrap(true);
                let [quick, walked] = &editors;
                let said = format!("{folds:?} {blanks:?} {lenses:?}");
                assert_eq!(quick.total_visual_rows(view(), &f), walked.total_visual_rows(view(), &f), "{said}");
                for line in 0..40 {
                    assert_eq!(quick.first_row_of_line(view(), &f, line), walked.first_row_of_line(view(), &f, line), "line {line} {said}");
                }
                for first in 0..60 {
                    let rows = |ed: &CodeEditor| -> Vec<_> {
                        let rows = ed.visible_rows_in_window(view(), &f, first, 7).1;
                        rows.iter().map(|row| (row.line, row.block.clone(), row.above_lens)).collect()
                    };
                    assert_eq!(rows(quick), rows(walked), "row {first} {said}");
                }
            }
        }
    }
}

#[test]
fn without_folding_only_the_host_folds() {
    let mut ed = CodeEditor::new("fn a() {\n    b();\n    c();\n}\nend");
    ed.set_language(Language::Rust);
    ed.set_folding(false);
    assert!(!ed.can_fold(0) && !ed.fold_at_caret());
    ed.toggle_fold_at(0);
    ed.fold_all(1);
    assert!(ed.folded_lines().is_empty());
    ed.fold_lines(&[(0, 2)]);
    assert!(ed.is_folded(0));
    ed.toggle_fold_at(0);
    assert!(ed.folded_lines().is_empty(), "what is folded can be opened");
    ed.set_folding(true);
    assert!(ed.can_fold(0));
}

/// A comparison has a bar of its own between the lines, so nothing in the gutter or behind the text says it once more.
#[test]
fn what_the_host_folds_is_shown_by_the_host() {
    let shapes = |ed: &CodeEditor| {
        let mut canvas = Canvas::new();
        ed.paint(&mut Paint {
            canvas: &mut canvas,
            font: &Font::mono(),
            theme: &crate::Theme::dark(),
            bounds: view(),
            viewport: view(),
            scale: 1.,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.quad_geometry().count()
    };
    let mut ed = CodeEditor::new("a\nb\nc\nd");
    ed.set_folding(false);
    ed.fold_lines(&[(0, 2)]);
    let mut two = CodeEditor::new("a\nd");
    two.set_folding(false);
    assert_eq!(shapes(&ed), shapes(&two), "two lines with their numbers");
    ed.set_folding(true);
    assert!(ed.is_folded(0) && shapes(&ed) > shapes(&CodeEditor::new("a\nd")));
}

/// It left lines out by the number of all lines, folded ones too, and so skipped some that are shown.
#[test]
fn the_minimap_has_every_line_that_is_shown() {
    let bars = |folds: &[(usize, usize)]| {
        let mut ed = CodeEditor::new("word\n".repeat(39) + "word");
        ed.fold_lines(folds);
        ed.paint(&mut Paint {
            canvas: &mut Canvas::new(),
            font: &Font::mono(),
            theme: &crate::Theme::dark(),
            bounds: view(),
            viewport: view(),
            scale: 1.,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        ed.cache.get_mut().minimap_bars.len()
    };
    assert_eq!(bars(&[]), 40);
    assert_eq!(bars(&[(1, 30)]), 11, "the first two and the last nine");
    assert_eq!(bars(&[(0, 5), (10, 38)]), 40 - 5 - 28);
}

#[test]
fn blank_rows_are_whole_rows_at_every_size_and_follow_the_text() {
    let mut ed = CodeEditor::new("a\nb\nc\nd\ne\n");
    let f = Font::mono();
    ed.cache.get_mut().painted_view = Some((view(), f.clone()));
    let places = [BlankRows { line: 1, above: false, rows: 3 }, BlankRows { line: 3, above: true, rows: 1 }];
    ed.set_blank_rows("other side", &places);
    for size in [12.0, 23.0] {
        ed.set_font_size(size);
        let h = ed.effective_line_height(&f);
        let shown = ed.blank_rows_shown("other side");
        assert_eq!(shown.iter().map(|(place, _)| *place).collect::<Vec<_>>(), places);
        let at: Vec<_> = shown.iter().map(|(_, room)| (((room.y - view().y) / h).round(), (room.height / h).round())).collect();
        assert_eq!(at, [(2.0, 3.0), (6.0, 1.0)], "size {size}");
        assert_eq!(ed.row_height(), Some(h));
        assert_eq!([1, 2, 3].map(|line| ((ed.line_top(line).unwrap() - view().y) / h).round()), [1.0, 5.0, 7.0]);
    }
    assert!(ed.blank_rows_shown("someone else").is_empty());
    // A line that comes in above moves them along with their lines.
    ed.apply_external_edit(&horizon_text::TextEdit { start: pos(0, 0), end: pos(0, 0), text: "new\n".into() });
    assert_eq!(ed.block_spaces().iter().map(|space| space.line).collect::<Vec<_>>(), [2, 4]);
    ed.set_blank_rows("other side", &[]);
    assert!(ed.block_spaces().is_empty());
}
