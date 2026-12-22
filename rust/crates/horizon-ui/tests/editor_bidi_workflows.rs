//! Mixed-direction geometry of the real `CodeEditor`, with the shipped fonts and no GPU, window or platform IME.
//!
//! What it adds to `editor_geometry_contracts.rs` (one hint-hit case and one wrapped preedit case): every caret stop of
//! mixed Hebrew/Arabic/Latin rows, with a click on each side of every stop, with inlays in either direction, wrapped,
//! and with combining and supplementary text; the logical walk of the arrow keys against where the caret is drawn; the
//! base direction of wrapped rows; multi-edit prediction with one undo; and a composition across a wrap, cancelled
//! and committed through `Ui`.
//!
//! The C# editor has no bidirectional text, so the reference for a stop is the shaped layout the editor itself shares
//! (`TextLayout::x_at`, `hit`, `selection_rects`) and the C# cases that do apply (`CodeEditorInlaysTests`,
//! `CodeEditorPredictionTests`, `Pass4CodeEditorTests` wrapped pieces). Visual and logical results are kept apart:
//! a click is judged by where the caret is drawn, the arrow keys by the columns they visit.
//!
//! A simulated composition says what the editor does with the events it is given. It does not show that a platform
//! IME sends them in that order, see `docs/coverage/editor-bidi.md`.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{
    Affinity, Canvas, Font, FontFeatures, TextDirection, TextLayout, TextOptions, TextWrap,
};
use horizon_input::{Event, InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_text::{TextEdit, TextPosition as P};
use horizon_ui::{
    EventCtx, Paint, Theme, Ui, Widget, editor::CodeEditor, editor_services::InlayHint,
};
use unicode_segmentation::UnicodeSegmentation;

const MIXED: &str = "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz";
const HEBREW_FIRST: &str = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc \u{5e2}\u{5d5}\u{5dc}\u{5dd}";
const ARABIC: &str = "abc \u{645}\u{631}\u{62d}\u{628}\u{627} def";

struct Rig {
    e: CodeEditor,
    b: Rect,
    font: Font,
    ctx: EventCtx,
    t: f64,
}

impl Rig {
    fn new(text: &str, width: f32) -> Self {
        let font = Font::inter();
        let b = Rect::new(0., 0., width, 400.);
        Self {
            e: CodeEditor::new(text),
            ctx: EventCtx::new(b, b, true, false, false, true, font.clone()),
            b,
            font,
            t: 0.,
        }
    }
    fn wrapped(text: &str, width: f32) -> Self {
        let mut rig = Self::new(text, width);
        rig.e.set_word_wrap(true);
        rig
    }
    fn with_inlays(mut self, columns: &[usize]) -> Self {
        self.e.services_mut().set_inlays(
            columns
                .iter()
                .map(|&column| InlayHint {
                    position: P::new(0, column),
                    label: "type".into(),
                    padding_left: true,
                    padding_right: true,
                })
                .collect(),
        );
        self
    }
    fn row_h(&self) -> f32 {
        let px = self.e.font_size();
        self.font.line_height(px).max(px * 1.25).ceil()
    }
    fn at(&self, line: usize, column: usize) -> Vec2 {
        self.e
            .position_screen_pos(self.b, &self.font, P::new(line, column))
            .unwrap_or_else(|| panic!("no place for {line}:{column}"))
    }
    fn pos(&self, column: usize) -> Vec2 {
        self.at(0, column)
    }
    /// The point in the middle of the row whose bottom is `y`.
    fn mid(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y - self.row_h() / 2.)
    }
    fn caret(&self) -> Vec2 {
        self.e.caret_screen_pos(self.b, &self.font).unwrap()
    }
    fn event(&mut self, event: InputEvent, mouse: Vec2) {
        self.t += 1.;
        let event = Event {
            time: self.t,
            mouse,
            modifiers: Modifiers::default(),
            event,
        };
        self.e.event(&mut self.ctx, &event);
    }
    fn click(&mut self, at: Vec2) {
        for phase in [Phase::Down, Phase::Up] {
            self.event(
                InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
                at,
            );
        }
    }
    fn key(&mut self, key: Key) {
        self.event(
            InputEvent::Key {
                key,
                down: true,
                repeat: false,
            },
            Vec2::ZERO,
        );
    }
    /// Where column 0 of a left to right row is, the left edge of the text.
    fn origin(&self) -> f32 {
        Rig::new("a", 600.).pos(0).x
    }
}

fn boundaries(text: &str) -> Vec<usize> {
    let mut all: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
    all.push(text.len());
    all
}

fn shaped(font: &Font, text: &str, px: f32, direction: TextDirection) -> Arc<TextLayout> {
    font.with_features(FontFeatures::plain()).layout_shared(
        text,
        px,
        &TextOptions {
            wrap: TextWrap::None,
            direction,
            ..TextOptions::default()
        },
    )
}

/// The width an inlay takes, read off the row it is on: what it pushes the end of a left to right row by.
fn pill_width(text: &str) -> f32 {
    let end = text.len();
    let plain = Rig::new(text, 600.).pos(end).x;
    plain_to_pill(text, plain)
}
fn plain_to_pill(text: &str, plain_end: f32) -> f32 {
    Rig::new(text, 600.).with_inlays(&[0]).pos(text.len()).x - plain_end
}

// ---- stops, hits and the side of a stop ------------------------------------------------------------------------

#[test]
fn a_click_inside_either_edge_of_every_cluster_lands_on_the_stop_it_is_nearest_to() {
    for text in [MIXED, HEBREW_FIRST, ARABIC] {
        let rig = Rig::new(text, 600.);
        let origin = rig.origin();
        let layout = shaped(&rig.font, text, rig.e.font_size(), TextDirection::Auto);
        let y = rig.pos(0).y;
        assert!(
            layout.clusters.iter().any(|c| c.rtl) && layout.clusters.iter().any(|c| !c.rtl),
            "{text:?} has both directions"
        );
        for c in &layout.clusters {
            for (inside, left) in [(c.x + 0.5, true), (c.x + c.width - 0.5, false)] {
                let at = rig.mid(origin + inside, y);
                let (hit, side) = rig.e.hit_position(rig.b, &rig.font, at);
                // The logical column of an edge follows the direction of the cluster it is an edge of
                let logical = if left != c.rtl {
                    c.range.start
                } else {
                    c.range.end
                };
                assert_eq!(
                    hit.column, logical,
                    "{text:?} cluster {:?} rtl {} left edge {left}",
                    c.range, c.rtl
                );
                // and the stop it names, on the side the hit says, is drawn where the click was
                let drawn = origin + layout.x_at(hit.column, side);
                assert!(
                    (drawn - at.x).abs() <= 0.6,
                    "{text:?} {:?} left {left}: click {} stop {drawn} ({side:?})",
                    c.range,
                    at.x
                );
            }
        }
    }
}

/// The caret after a click is drawn where it was clicked, whichever side of a seam that is.
fn clicks_keep_the_side(rig: &mut Rig, label: &str, pills: &[(usize, f32)]) {
    let text = rig.e.document().line_at(0).to_string();
    let rows = (0..rig.e.document().line_count()).count();
    assert_eq!(rows, 1);
    let holes: Vec<(f32, f32, f32)> = pills
        .iter()
        .map(|&(column, w)| {
            let p = rig.pos(column);
            (p.x, p.x + w, p.y)
        })
        .collect();
    let origin = rig.origin();
    for column in boundaries(&text) {
        let stop = rig.pos(column);
        for dx in [-0.5f32, 0.5] {
            let at = rig.mid(stop.x + dx, stop.y);
            // left of the text is the gutter, a click there selects a line
            if at.x < origin {
                continue;
            }
            if holes
                .iter()
                .any(|&(a, b, y)| y == stop.y && at.x > a + 0.01 && at.x < b - 0.01)
            {
                continue;
            }
            rig.t += 100.;
            rig.click(at);
            let caret = rig.caret();
            assert!(
                (caret.x - at.x).abs() <= 0.75 && caret.y == stop.y,
                "{label}: column {column} click {at:?} -> caret {caret:?} at {:?}",
                rig.e.caret_position()
            );
        }
    }
}

#[test]
fn a_click_on_either_side_of_a_seam_puts_the_caret_where_it_was_clicked() {
    for text in [MIXED, HEBREW_FIRST, ARABIC] {
        let mut rig = Rig::new(text, 600.);
        clicks_keep_the_side(&mut rig, text, &[]);
    }
}

#[test]
fn the_seams_are_two_places_for_one_column() {
    // The fixture really has a column with two places: the end of the Hebrew word and the start of the space after it
    let rig = Rig::new(MIXED, 600.);
    let layout = shaped(&rig.font, MIXED, rig.e.font_size(), TextDirection::Auto);
    let seam = MIXED.find(' ').unwrap() + 1;
    assert_ne!(
        layout.x_at(seam, Affinity::Upstream),
        layout.x_at(seam, Affinity::Downstream),
        "column {seam} is a seam"
    );
    // A click on the far one keeps it: the caret is where the pointer was, not at the near place of the column
    let origin = rig.origin();
    for side in [Affinity::Upstream, Affinity::Downstream] {
        let at = rig.mid(origin + layout.x_at(seam, side), rig.pos(0).y);
        let mut rig = Rig::new(MIXED, 600.);
        let hit = rig.e.hit_position(rig.b, &rig.font, at);
        assert_eq!(hit, (P::new(0, seam), side), "{side:?}");
        rig.click(at);
        assert_eq!(rig.e.caret_position(), P::new(0, seam));
        assert!((rig.caret().x - at.x).abs() <= 0.01, "{side:?}");
    }
}

// ---- keyboard: logical, not visual ------------------------------------------------------------------------------

#[test]
fn the_right_arrow_walks_the_text_in_logical_order_whatever_way_the_run_is_drawn() {
    let mut rig = Rig::new(MIXED, 600.);
    let layout = shaped(&rig.font, MIXED, rig.e.font_size(), TextDirection::Auto);
    rig.e.document_mut().move_to(P::new(0, 0), false);
    let mut seen = vec![0usize];
    let mut drawn = vec![rig.caret().x];
    for _ in 0..boundaries(MIXED).len() - 1 {
        rig.key(Key::Right);
        seen.push(rig.e.caret_position().column);
        drawn.push(rig.caret().x);
    }
    assert_eq!(
        seen,
        boundaries(MIXED),
        "one stop per grapheme, in logical order"
    );
    // Inside a run the caret goes the way the run is drawn: right in Latin, left in Hebrew
    for (i, pair) in seen.windows(2).enumerate() {
        let crossed: Vec<_> = layout
            .clusters
            .iter()
            .filter(|c| c.range.start >= pair[0] && c.range.end <= pair[1])
            .collect();
        let [one] = crossed[..] else { continue };
        let before = layout.clusters.iter().find(|c| c.range.end == pair[0]);
        let after = layout.clusters.iter().find(|c| c.range.start == pair[1]);
        let same_run =
            before.is_none_or(|c| c.rtl == one.rtl) && after.is_none_or(|c| c.rtl == one.rtl);
        if !same_run {
            continue;
        }
        let dx = drawn[i + 1] - drawn[i];
        assert!(
            if one.rtl { dx < 0. } else { dx > 0. },
            "step {pair:?} over a {} cluster moved the caret by {dx}",
            if one.rtl {
                "right to left"
            } else {
                "left to right"
            }
        );
    }
}

#[test]
fn combining_and_supplementary_text_is_one_stop_and_a_hit_never_lands_inside_it() {
    // e + acute, Hebrew with points, an emoji and a CJK character outside the BMP, a family of ZWJ emoji, a + two marks
    let text = "e\u{301}x \u{5e9}\u{5c1}\u{5dc}\u{5b9}\u{5dd} \u{1f600} \u{20000} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} a\u{308}\u{301}b";
    let stops = boundaries(text);
    let mut rig = Rig::new(text, 900.);
    // Every column of a character boundary inside a cluster is drawn where its cluster starts
    for column in 0..=text.len() {
        if !text.is_char_boundary(column) {
            continue;
        }
        let start = stops.iter().rev().find(|&&s| s <= column).copied().unwrap();
        assert_eq!(
            rig.pos(column),
            rig.pos(start),
            "column {column} inside the stop {start}"
        );
    }
    // A sweep across the row only ever lands on a grapheme boundary
    let y = rig.pos(0).y;
    let right = rig.pos(text.len()).x.max(rig.pos(0).x) + 40.;
    let mut x = -5.;
    while x < right {
        let (hit, _) = rig.e.hit_position(rig.b, &rig.font, rig.mid(x, y));
        assert!(
            stops.contains(&hit.column),
            "x {x}: column {} is inside a cluster",
            hit.column
        );
        x += 0.25;
    }
    // and the arrow keys cross a cluster in one press
    rig.e.document_mut().move_to(P::new(0, 0), false);
    let mut visited = vec![0];
    for _ in 1..stops.len() {
        rig.key(Key::Right);
        visited.push(rig.e.caret_position().column);
    }
    assert_eq!(visited, stops);
    rig.key(Key::Right);
    assert_eq!(
        rig.e.caret_position().column,
        text.len(),
        "and stay at the end"
    );
    clicks_keep_the_side(&mut rig, "combining and supplementary", &[]);
}

// ---- inlays in either direction --------------------------------------------------------------------------------

#[test]
fn an_inlay_pushes_what_is_drawn_to_the_right_of_its_anchor_in_either_direction() {
    let plain = Rig::new(MIXED, 600.);
    let w = pill_width(MIXED);
    assert!(w > 20., "the hint has a width: {w}");
    let stops = boundaries(MIXED);
    // before the Hebrew word, in it, after it, and at both ends
    for anchor in [0, 4, 8, 12, MIXED.len()] {
        let rig = Rig::new(MIXED, 600.).with_inlays(&[anchor]);
        let base_anchor = plain.pos(anchor).x;
        let mut shifted = Vec::new();
        for &c in &stops {
            let (before, after) = (plain.pos(c).x, rig.pos(c).x);
            let moved = after - before;
            let pushed = before > base_anchor + 0.01;
            assert!(
                (moved - if pushed { w } else { 0. }).abs() <= 0.01,
                "anchor {anchor}: column {c} was {before} and is {after}, the pill is {w} and the anchor was at {base_anchor}"
            );
            if pushed {
                shifted.push(after);
            }
        }
        // The pill's room is the gap before the first pushed stop, and the anchor's own stop is at its start
        let own = rig.pos(anchor).x;
        assert!((own - base_anchor).abs() <= 0.01, "anchor {anchor} stays");
        let others: Vec<f32> = stops.iter().map(|&c| rig.pos(c).x).collect();
        if let Some(first) = shifted.iter().copied().reduce(f32::min) {
            let left = others
                .iter()
                .copied()
                .filter(|x| *x < first - 0.01)
                .reduce(f32::max)
                .unwrap_or(own);
            assert!(
                first - left >= w - 0.01,
                "anchor {anchor}: nothing stands in the pill, {left} {first}"
            );
            assert!(
                (left - own).abs() <= 0.01 || left >= own,
                "anchor {anchor}: the pill starts at the anchor"
            );
            // A click in the middle of the pill is the anchor, on the side the pill belongs to
            let y = rig.pos(anchor).y;
            let mid = rig.mid(own + w / 2., y);
            let (hit, side) = rig.e.hit_position(rig.b, &rig.font, mid);
            assert_eq!(hit, P::new(0, anchor), "anchor {anchor}");
            assert_eq!(
                side,
                Affinity::Downstream,
                "anchor {anchor}: the pill is before the stop that follows"
            );
        }
    }
}

#[test]
fn clicks_around_inlays_in_mixed_text_keep_their_side() {
    let w = pill_width(MIXED);
    for anchors in [&[4usize][..], &[8], &[12], &[4, 8, 12], &[0, MIXED.len()]] {
        let mut rig = Rig::new(MIXED, 600.).with_inlays(anchors);
        let pills: Vec<_> = anchors.iter().map(|&a| (a, w)).collect();
        clicks_keep_the_side(&mut rig, &format!("inlays at {anchors:?}"), &pills);
    }
}

#[test]
fn wrapped_rows_with_inlays_put_every_column_on_one_row_in_order() {
    let text = "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz \u{5e2}\u{5d5}\u{5dc}\u{5dd} def \u{5e9}\u{5dc}\u{5d5}\u{5dd} ghi";
    let anchors = [4usize, 12, 21, 30];
    let w = pill_width(MIXED);
    for width in [140., 200., 260.] {
        let mut rig = Rig::wrapped(text, width).with_inlays(&anchors);
        let ys: Vec<f32> = boundaries(text).iter().map(|&c| rig.pos(c).y).collect();
        assert!(
            ys.windows(2).all(|p| p[0] <= p[1]),
            "{width}: rows go down with the text: {ys:?}"
        );
        assert!(ys.last() > ys.first(), "{width}: it wraps");
        let pills: Vec<_> = anchors.iter().map(|&a| (a, w)).collect();
        clicks_keep_the_side(&mut rig, &format!("wrapped {width} with inlays"), &pills);
    }
}

// ---- wrapped rows ------------------------------------------------------------------------------------------------

/// The rows of a wrapped line: the first column and the end of each, by where the columns are drawn.
fn rows_of(rig: &Rig, text: &str) -> Vec<(usize, usize)> {
    let stops = boundaries(text);
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut y = f32::NAN;
    for &c in &stops[..stops.len() - 1] {
        let now = rig.pos(c).y;
        if now != y {
            if let Some(last) = rows.last_mut() {
                last.1 = c;
            }
            rows.push((c, text.len()));
            y = now;
        }
    }
    rows
}

/// A row that begins in the other script than the line does: its stops must be where the paragraph puts them, which is
/// where the row would be drawn unwrapped.
fn wrapped_row_in_paragraph(text: &str, paragraph: TextDirection, strong: fn(char) -> bool) {
    let mut found = None;
    for width in (80..=400).step_by(5) {
        let rig = Rig::wrapped(text, width as f32);
        for (a, b) in rows_of(&rig, text).into_iter().skip(1) {
            let slice = &text[a..b];
            let opens_other = slice
                .chars()
                .next()
                .is_some_and(|c| !strong(c) && c.is_alphabetic());
            if opens_other && slice.chars().any(strong) {
                found = Some((width as f32, a, b));
            }
        }
        if found.is_some() {
            break;
        }
    }
    let (width, a, b) = found
        .unwrap_or_else(|| panic!("{text:?}: no width wraps a row that opens in the other script"));
    let rig = Rig::wrapped(text, width);
    let origin = rig.origin();
    let slice = &text[a..b];
    let layout = shaped(&rig.font, slice, rig.e.font_size(), paragraph);
    let mut bad = Vec::new();
    for c in boundaries(slice) {
        if c == slice.len() {
            continue;
        }
        let drawn = rig.pos(a + c).x;
        let expected = origin + layout.x_at(c, Affinity::Downstream);
        if (drawn - expected).abs() > 0.6 {
            bad.push((a + c, drawn, expected));
        }
    }
    assert!(
        bad.is_empty(),
        "{text:?} at width {width}: the row {slice:?} ({a}..{b}) in a {paragraph:?} paragraph has stops (column, drawn, expected) {bad:?}"
    );
}

#[test]
fn a_wrapped_row_that_opens_in_hebrew_keeps_a_left_to_right_paragraph() {
    wrapped_row_in_paragraph(
        "aaaa \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz bbbb \u{5e2}\u{5d5}\u{5dc}\u{5dd} cccc dddd",
        TextDirection::Ltr,
        |c| c.is_ascii_alphabetic(),
    );
}

#[test]
fn a_wrapped_row_that_opens_in_latin_keeps_a_right_to_left_paragraph() {
    wrapped_row_in_paragraph(
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc \u{5e2}\u{5d5}\u{5dc}\u{5dd} \u{5d0}\u{5d1}\u{5d2} def \u{5d3}\u{5d4}\u{5d5}",
        TextDirection::Rtl,
        |c| ('\u{5d0}'..='\u{5ea}').contains(&c),
    );
}

// ---- selection --------------------------------------------------------------------------------------------------

#[test]
fn a_selection_across_directions_paints_one_box_per_visual_run() {
    let text = MIXED;
    let font = Font::inter();
    let theme = Theme::default();
    let paint = |e: &CodeEditor| {
        let mut canvas = Canvas::new();
        let b = Rect::new(0., 0., 600., 120.);
        e.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: b,
            viewport: b,
            scale: 1.,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.len()
    };
    // What a selection adds to a painted row besides its boxes is measured on one run of Latin, which has one box
    let mut latin = CodeEditor::new("abcdef");
    latin.document_mut().select(P::new(0, 1), P::new(0, 4));
    let selected_latin = paint(&latin);
    latin.document_mut().select(P::new(0, 4), P::new(0, 4));
    let extra = (selected_latin - paint(&latin)) - 1;
    let mut e = CodeEditor::new(text);
    let px = e.font_size();
    let layout_px = shaped(&font, text, px, TextDirection::Auto);
    let mut wrong = Vec::new();
    for (a, b) in [
        (1usize, 6usize),
        (2, 14),
        (5, 10),
        (0, text.len()),
        (6, 9),
        (4, 12),
        (0, 3),
        (13, 16),
    ] {
        e.document_mut().select(P::new(0, a), P::new(0, b));
        let selected = paint(&e);
        e.document_mut().select(P::new(0, b), P::new(0, b));
        let caret_only = paint(&e);
        let runs = layout_px.selection_rects(a..b).len();
        if selected - caret_only != runs + extra {
            wrong.push((a, b, runs + extra, selected - caret_only));
        }
    }
    assert!(
        wrong.is_empty(),
        "selections (start, end, boxes by the shaped layout, quads painted more than for the caret alone): {wrong:?}"
    );
}

// ---- inlays and document edits (C# CodeEditorInlaysTests) ---------------------------------------------------------

fn hint(column: usize, label: &str) -> InlayHint {
    InlayHint {
        position: P::new(0, column),
        label: label.into(),
        padding_left: false,
        padding_right: false,
    }
}
fn columns(e: &CodeEditor) -> Vec<usize> {
    e.services()
        .inlays()
        .iter()
        .map(|h| h.position.column)
        .collect()
}

#[test]
fn typing_before_a_hint_moves_it_along_and_typing_after_it_does_not() {
    // CodeEditorInlaysTests.Typing_before_a_hint_moves_it_along_with_the_text / ..._after_a_hint_leaves_it_where_it_is
    let mut e = CodeEditor::new("grow(1, 2)\n");
    e.services_mut()
        .set_inlays(vec![hint(5, "size:"), hint(8, "step:")]);
    e.document_mut().move_to(P::new(0, 0), false);
    e.document_mut().insert("sdf");
    assert_eq!(columns(&e), [8, 11]);
    e.document_mut().move_to(P::new(0, 13), false);
    e.document_mut().insert("sdf");
    assert_eq!(columns(&e), [8, 11], "after the hints");
}

#[test]
fn an_edit_in_mixed_text_takes_the_hint_inside_it_and_moves_the_one_after() {
    let text = "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz";
    let mut e = CodeEditor::new(text);
    e.services_mut()
        .set_inlays(vec![hint(2, "a:"), hint(8, "b:"), hint(13, "c:")]);
    // the middle of the word replaced by one letter: the hint in it goes, the one after is nearer by the bytes lost
    let edit = TextEdit {
        start: P::new(0, 6),
        end: P::new(0, 10),
        text: "\u{5e2}".into(),
    };
    e.apply_edit(&edit);
    assert_eq!(
        columns(&e),
        [2, 13 - 2],
        "the hint inside the edit is gone, the other two follow the text"
    );
}

// ---- prediction ---------------------------------------------------------------------------------------------------

fn replace(l: usize, a: usize, b: usize, text: &str) -> TextEdit {
    TextEdit {
        start: P::new(l, a),
        end: P::new(l, b),
        text: text.into(),
    }
}

#[test]
fn a_prediction_of_edits_in_mixed_text_is_one_undo_and_leaves_the_caret_after_the_last() {
    let original =
        "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz\n\u{5e9}\u{5dc}\u{5d5}\u{5dd} e\u{301} \u{1f600} end";
    let line1_end = original.lines().nth(1).unwrap().len();
    let edits = vec![
        replace(0, 4, 12, "\u{5e2}"),
        replace(1, line1_end, line1_end, " \u{1f468}\u{200d}\u{1f469}"),
        replace(1, 9, 12, "o\u{308}"),
    ];
    let mut e = CodeEditor::new(original);
    e.document_mut().move_to(P::new(0, 0), false);
    assert!(e.set_prediction(edits, None));
    let version = e.document().version();
    assert!(e.accept_prediction());
    let expected = "abc \u{5e2} xyz\n\u{5e9}\u{5dc}\u{5d5}\u{5dd} o\u{308} \u{1f600} end \u{1f468}\u{200d}\u{1f469}";
    assert_eq!(e.document().text(), expected);
    let last = expected.lines().nth(1).unwrap().len();
    assert_eq!(e.caret_position(), P::new(1, last), "after the last edit");
    assert!(e.prediction_edits().is_none());
    // one step takes all of it back, and one brings all of it again
    assert_ne!(e.document().version(), version);
    e.document_mut().undo();
    assert_eq!(e.document().text(), original);
    e.document_mut().redo();
    assert_eq!(e.document().text(), expected);
}

#[test]
fn a_prediction_that_a_hit_has_made_stale_is_dropped_and_changes_nothing() {
    let original = "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} xyz";
    let mut rig = Rig::new(original, 600.);
    assert!(rig.e.set_prediction(vec![replace(0, 4, 12, "x")], None));
    // a click somewhere else leaves it, typing makes it stale
    rig.e.document_mut().move_to(P::new(0, 0), false);
    rig.e.type_character('q');
    assert!(!rig.e.accept_prediction());
    assert_eq!(rig.e.document().text(), format!("q{original}"));
}

// ---- composition across a wrap, through Ui ------------------------------------------------------------------------

struct Session {
    ui: Ui,
    id: horizon_ui::WidgetId,
    input: InputState,
    time: f64,
}

const SCREEN: Rect = Rect::new(0., 0., 800., 600.);

impl Session {
    fn new(text: &str) -> Self {
        let mut ui = Ui::new();
        let mut editor = CodeEditor::new(text);
        editor.set_word_wrap(true);
        let id = ui.add(editor);
        ui.set_style(
            id,
            Style {
                size: Vec2::new(240., 300.),
                ..Default::default()
            },
        );
        let mut s = Self {
            ui,
            id,
            input: InputState::default(),
            time: 0.,
        };
        s.frame(None);
        s
    }
    fn frame(&mut self, event: Option<InputEvent>) {
        self.input.end_frame();
        self.time += 0.02;
        if let Some(event) = event {
            self.input.push_at(self.time, event);
        }
        self.ui.update(&self.input, SCREEN, 1. / 60.);
    }
    fn editor(&self) -> &CodeEditor {
        self.ui.get::<CodeEditor>(self.id).unwrap()
    }
    fn editor_mut(&mut self) -> &mut CodeEditor {
        self.ui.get_mut::<CodeEditor>(self.id).unwrap()
    }
    fn focus(&mut self) {
        let at = self.ui.bounds(self.id).unwrap().center();
        self.frame(Some(InputEvent::moved(at)));
        self.frame(Some(InputEvent::mouse(MouseButton::Left, true, at)));
        self.frame(Some(InputEvent::mouse(MouseButton::Left, false, at)));
        assert_eq!(self.ui.focused(), Some(self.id));
    }
    fn place(&self, line: usize, column: usize) -> Vec2 {
        let bounds = self.ui.bounds(self.id).unwrap();
        self.editor()
            .position_screen_pos(bounds, &self.ui.font, P::new(line, column))
            .unwrap()
    }
    fn compose(&mut self, text: &str) {
        self.frame(Some(InputEvent::Composition {
            text: text.into(),
            cursor: Some(text.len()..text.len()),
        }));
    }
}

/// Hebrew, Latin and a combining mark, long enough to wrap the 240 wide editor more than once.
fn preedit() -> String {
    "\u{5e9}\u{5dc}\u{5d5}\u{5dd} wor\u{301}d ".repeat(9)
}

#[test]
fn a_composition_across_a_wrap_is_drawn_on_the_wrapped_row_and_cancels_to_nothing() {
    let original = "abc tail\nnext";
    let mut s = Session::new(original);
    s.focus();
    s.editor_mut().document_mut().move_to(P::new(0, 3), false);
    s.frame(None);
    let next = P::new(1, 0);
    let before = s.place(1, 0);
    let version = s.editor().document().version();
    let caret_before = s.editor().caret_position();

    s.compose(&preedit());
    assert_eq!(
        s.editor().document().text(),
        original,
        "a composition is not text"
    );
    assert_eq!(s.editor().document().version(), version);
    assert!(
        s.place(1, 0).y > before.y + 2. * 14.,
        "the next line is pushed down by the wrapped preedit"
    );
    let bounds = s.ui.bounds(s.id).unwrap();
    let caret = s.editor().caret_screen_pos(bounds, &s.ui.font).unwrap();
    assert!(
        caret.y > before.y,
        "the caret is on a wrapped row: {caret:?}"
    );
    let area = s.ui.ime_area().expect("the candidate window is placed");
    assert!(
        (area.bottom() - caret.y).abs() <= 0.01 && (area.x - caret.x).abs() <= 0.01,
        "the candidate window {area:?} is at the caret {caret:?}"
    );

    // Cancelled: nothing of it is left, the next line is where it was and so is the caret
    s.compose("");
    assert_eq!(s.editor().document().text(), original);
    assert_eq!(s.editor().document().version(), version);
    assert_eq!(s.editor().caret_position(), caret_before);
    assert_eq!(s.place(next.line, next.column), before);
}

#[test]
fn a_composition_committed_across_a_wrap_is_one_insertion_and_one_undo() {
    let original = "abc tail\nnext";
    let mut s = Session::new(original);
    s.focus();
    s.editor_mut().document_mut().move_to(P::new(0, 3), false);
    s.frame(None);
    let committed = preedit();
    s.compose(&committed);
    s.frame(Some(InputEvent::Text(committed.clone())));
    let expected = format!("abc{committed} tail\nnext");
    assert_eq!(s.editor().document().text(), expected);
    assert_eq!(
        s.editor().caret_position(),
        P::new(0, 3 + committed.len()),
        "the caret is after the committed text"
    );
    // no preedit is left to push the next line down: it is where the text puts it
    let at = s.place(1, 0);
    let bounds = s.ui.bounds(s.id).unwrap();
    assert!(s.editor().caret_screen_pos(bounds, &s.ui.font).unwrap().y <= at.y);
    s.editor_mut().document_mut().undo();
    assert_eq!(
        s.editor().document().text(),
        original,
        "one undo takes the whole commit back"
    );
}

#[test]
fn losing_focus_in_the_middle_of_a_composition_drops_it_without_a_trace() {
    let original = "abc tail\nnext";
    let mut s = Session::new(original);
    s.focus();
    s.editor_mut().document_mut().move_to(P::new(0, 3), false);
    s.frame(None);
    let version = s.editor().document().version();
    let before = s.place(1, 0);
    s.compose(&preedit());
    assert!(s.place(1, 0).y > before.y);
    s.ui.set_keyboard_focus(None);
    s.frame(None);
    assert_eq!(s.editor().document().text(), original);
    assert_eq!(s.editor().document().version(), version);
    assert_eq!(s.place(1, 0), before);
}
