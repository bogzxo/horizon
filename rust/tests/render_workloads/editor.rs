//! A long document in the real `CodeEditor`: scrolling it and editing it, with the editor's caches
//! kept from frame to frame against an editor rebuilt from the text.
//!
//! The editor keeps per-document caches (wrap counts, folds, bracket scopes; `EditorCache` in
//! `editor.rs`) that an edit updates by version and a scroll leaves alone. Rebuilding is what a
//! host does without them: a new `CodeEditor` for the text, or `set_text`. The C# counterpart is
//! `CodeEditor` with its line layout cache and `UIInBetween` for the frames between edits.
//!
//! Every frame paints the editor into a canvas through `Widget::paint` with real fonts and the
//! default theme. Edits are spread over the document and mostly lie outside the window, which is
//! what a find and replace or a language server's edits do; they change the text and the caches
//! that the window position depends on.

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Modifiers, Scroll, ScrollPhase, ScrollUnit};
use horizon_text::{TextEdit, TextPosition as P};
use horizon_ui::editor::CodeEditor;
use horizon_ui::{EventCtx, Paint, Theme, Widget};

use super::support::{Candidate, Counts, Lcg, Plan, Report, run_balanced};

pub const BOUNDS: Rect = Rect::new(0.0, 0.0, 900.0, 600.0);

/// Lines of Rust-looking code of different lengths, some past the wrap width. The same text for the
/// same count, every time.
pub fn document(lines: usize) -> String {
    let mut rng = Lcg(0x9e37_79b9);
    let mut text = String::new();
    for i in 0..lines {
        let indent = " ".repeat((i % 4) * 4);
        match rng.below(6) {
            0 => text.push_str(&format!(
                "{indent}fn handler_{i}(input: &str, limit: usize) -> Result<u32, Error> {{"
            )),
            1 => text.push_str(&format!(
                "{indent}let value_{i} = compute(a, b, {}) + offset_{};",
                rng.below(1000),
                i % 13
            )),
            2 => text.push_str(&format!(
                "{indent}// {} {}",
                "a comment that explains what the next lines do and why, at some length,",
                "so the line is wider than the editor when wrapping is on"
            )),
            3 => text.push_str(&format!("{indent}}}")),
            4 => text.push_str(&format!(
                "{indent}if state.{} > {} {{ return Err(Error::Limit({i})); }}",
                ["a", "b", "c"][i % 3],
                rng.below(50)
            )),
            _ => text.push_str(&format!(
                "{indent}println!(\"line {i}: {{}}\", value_{});",
                i / 2
            )),
        }
        text.push('\n');
    }
    text
}

pub struct Rig {
    pub editor: CodeEditor,
    font: Font,
    theme: Theme,
    ctx: EventCtx,
}

impl Rig {
    pub fn new(text: &str, wrap: bool) -> Self {
        let font = Font::mono();
        let mut editor = CodeEditor::new(text);
        editor.set_word_wrap(wrap);
        // An editor that is kept glides its caret to where it went over some frames. A new one has nowhere to glide
        // from, so where the caret is drawn could not be compared.
        editor.set_caret_glide(0.0);
        let ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, font.clone());
        Self {
            editor,
            font,
            theme: Theme::default(),
            ctx,
        }
    }

    /// Scroll down by `lines` wheel lines (up when negative). A wheel's scroll would only move with the ticks that
    /// follow it, and nothing ticks here, so this is a touchpad's, which is there at once.
    pub fn scroll(&mut self, lines: f32) {
        let row = self.editor.effective_line_height(&self.font);
        let event = Event {
            time: 0.0,
            mouse: vec2(300.0, 300.0),
            modifiers: Modifiers::default(),
            event: InputEvent::Scroll(Scroll {
                delta: Vec2::new(0.0, -lines * 3.0 * row),
                unit: ScrollUnit::Pixels,
                phase: ScrollPhase::None,
            }),
        };
        self.editor.event(&mut self.ctx, &event);
    }

    // apply_text_edit collapses the selection at the inserted text's end.
    // set_text and new start at zero, which also moves the minimap marker.
    fn restore_edit_caret(&mut self, frame: usize, lines: usize) {
        let end = P::new((frame / 2 * 37 + 5) % lines, usize::from(frame % 2 == 0));
        self.editor.document_mut().set_caret(end, end);
    }

    pub fn paint(&self, canvas: &mut Canvas) {
        self.editor.paint(&mut Paint {
            canvas,
            font: &self.font,
            theme: &self.theme,
            bounds: BOUNDS,
            viewport: BOUNDS,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
    }

    pub fn frame(&self) -> Canvas {
        let mut c = Canvas::new();
        self.paint(&mut c);
        c
    }
}

pub fn counts(c: &Canvas) -> Counts {
    vec![
        ("quads", c.len() as u64),
        ("batches", c.batch_count() as u64),
        ("mesh_vertices", c.mesh_vertex_count() as u64),
    ]
}

/// The edit of frame `f`: an `x` typed at the start of a line far down the document on an even
/// frame, taken out again on the odd one, so a cycle of an even number of frames ends on the text
/// it started with.
pub fn edit_of(f: usize, lines: usize) -> TextEdit {
    let line = (f / 2 * 37 + 5) % lines;
    if f % 2 == 0 {
        TextEdit {
            start: P::new(line, 0),
            end: P::new(line, 0),
            text: "x".into(),
        }
    } else {
        TextEdit {
            start: P::new(line, 0),
            end: P::new(line, 1),
            text: String::new(),
        }
    }
}

/// The text with the edit of frame `f` applied to a copy of the unedited text, for the candidates
/// that rebuild: the text is the unedited text on even frames' predecessors, so it is always the
/// original with at most one `x` typed in.
pub fn text_after(original: &str, f: usize, lines: usize) -> String {
    if f % 2 == 1 {
        return original.to_owned();
    }
    let line = (f / 2 * 37 + 5) % lines;
    let at: usize = original
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum();
    let mut text = String::with_capacity(original.len() + 1);
    text.push_str(&original[..at]);
    text.push('x');
    text.push_str(&original[at..]);
    text
}

/// A scrolled window: warm editor kept from frame to frame against a new editor for each frame.
/// Frame `f` of the cycle is `f` steps of three wheel lines from the top; the cycle is `inner`
/// frames, back at the top on its first.
pub fn time_scroll(text: &str, wrap: bool, plan: Plan) -> Report {
    let cycle = plan.inner;
    let mut warm = Rig::new(text, wrap);
    let mut f_warm = 0usize;
    let mut f_cold = 0usize;
    let mut canvas_warm = Canvas::new();
    let mut canvas_cold = Canvas::new();
    let mut candidates = vec![
        Candidate::new("warm_editor_scrolled", || {
            let f = f_warm % cycle;
            f_warm += 1;
            if f == 0 {
                warm.scroll(-1e6);
            } else {
                warm.scroll(3.0);
            }
            canvas_warm.clear();
            warm.paint(&mut canvas_warm);
            counts(&canvas_warm)
        }),
        Candidate::new("new_editor_each_frame", || {
            let f = f_cold % cycle;
            f_cold += 1;
            let mut rig = Rig::new(text, wrap);
            rig.scroll(3.0 * f as f32);
            canvas_cold.clear();
            rig.paint(&mut canvas_cold);
            counts(&canvas_cold)
        }),
    ];
    run_balanced(
        if wrap {
            "editor_scroll_wrapped"
        } else {
            "editor_scroll"
        },
        plan,
        &mut candidates,
    )
}

/// An edit and the frame after it: the edit applied to the warm editor, `set_text` of the whole
/// text, and a new editor for the text. The window is a few thousand wheel lines down.
pub fn time_edit(text: &str, lines: usize, wrap: bool, plan: Plan) -> Report {
    assert!(plan.inner % 2 == 0, "an edit cycle is a pair of frames");
    let mut warm = Rig::new(text, wrap);
    warm.scroll(40.0);
    let mut reset = Rig::new(text, wrap);
    reset.scroll(40.0);
    let (mut a, mut b, mut c) = (0usize, 0usize, 0usize);
    let (mut ca, mut cb, mut cc) = (Canvas::new(), Canvas::new(), Canvas::new());
    let mut candidates = vec![
        Candidate::new("edit_warm_editor", || {
            let f = a % plan.inner;
            a += 1;
            warm.editor.apply_edit(&edit_of(f, lines));
            ca.clear();
            warm.paint(&mut ca);
            counts(&ca)
        }),
        Candidate::new("set_text_each_frame", || {
            let f = b % plan.inner;
            b += 1;
            reset.editor.set_text(text_after(text, f, lines));
            reset.restore_edit_caret(f, lines);
            reset.scroll(40.0);
            cb.clear();
            reset.paint(&mut cb);
            counts(&cb)
        }),
        Candidate::new("new_editor_each_frame", || {
            let f = c % plan.inner;
            c += 1;
            let mut rig = Rig::new(&text_after(text, f, lines), wrap);
            rig.restore_edit_caret(f, lines);
            rig.scroll(40.0);
            cc.clear();
            rig.paint(&mut cc);
            counts(&cc)
        }),
    ];
    run_balanced(
        if wrap {
            "editor_edit_wrapped"
        } else {
            "editor_edit"
        },
        plan,
        &mut candidates,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{assert_same, debug_hash};

    const LINES: usize = 400;

    #[test]
    fn the_document_is_deterministic_and_long_enough_to_wrap() {
        let a = document(LINES);
        assert_eq!(a, document(LINES));
        assert_eq!(a.lines().count(), LINES);
        assert!(
            a.lines().any(|l| l.len() > 100),
            "some lines wrap at 900 px"
        );
    }

    #[test]
    fn a_warm_scrolled_editor_paints_what_a_new_editor_paints_at_the_same_place() {
        let text = document(LINES);
        for wrap in [false, true] {
            let mut warm = Rig::new(&text, wrap);
            for step in 0..12 {
                if step > 0 {
                    warm.scroll(3.0);
                }
                let mut cold = Rig::new(&text, wrap);
                cold.scroll(3.0 * step as f32);
                let (w, c) = (warm.frame(), cold.frame());
                assert!(
                    w.len() > 100,
                    "wrap {wrap} step {step}: painted {} quads",
                    w.len()
                );
                assert_eq!(counts(&w), counts(&c), "wrap {wrap} step {step}");
                assert_same(&w, &c, format_args!("wrap {wrap} step {step}"));
            }
        }
    }

    #[test]
    fn scrolling_changes_the_frame() {
        let text = document(LINES);
        let mut rig = Rig::new(&text, false);
        let top = debug_hash(&rig.frame());
        rig.scroll(30.0);
        assert_ne!(top, debug_hash(&rig.frame()));
    }

    #[test]
    fn the_three_ways_of_showing_an_edit_agree() {
        let text = document(LINES);
        for wrap in [false, true] {
            let mut warm = Rig::new(&text, wrap);
            warm.scroll(40.0);
            let mut reset = Rig::new(&text, wrap);
            reset.scroll(40.0);
            for f in 0..10 {
                warm.editor.apply_edit(&edit_of(f, LINES));
                let after = text_after(&text, f, LINES);
                reset.editor.set_text(after.clone());
                reset.restore_edit_caret(f, LINES);
                reset.scroll(40.0);
                let mut fresh = Rig::new(&after, wrap);
                fresh.restore_edit_caret(f, LINES);
                fresh.scroll(40.0);
                assert_eq!(
                    warm.editor.document().text(),
                    after,
                    "wrap {wrap} frame {f}"
                );
                assert_eq!(
                    reset.editor.document().text(),
                    after,
                    "wrap {wrap} frame {f}"
                );
                let (w, r, n) = (warm.frame(), reset.frame(), fresh.frame());
                assert_eq!(counts(&w), counts(&n), "wrap {wrap} frame {f} warm/new");
                assert_eq!(counts(&r), counts(&n), "wrap {wrap} frame {f} set_text/new");
                assert_same(&w, &n, format_args!("wrap {wrap} frame {f} warm/new"));
                assert_same(&r, &n, format_args!("wrap {wrap} frame {f} set_text/new"));
            }
        }
    }

    #[test]
    fn an_even_cycle_of_edits_returns_to_the_original_text() {
        let text = document(LINES);
        let mut warm = Rig::new(&text, false);
        for f in 0..8 {
            warm.editor.apply_edit(&edit_of(f, LINES));
        }
        assert_eq!(warm.editor.document().text(), text);
    }
}
