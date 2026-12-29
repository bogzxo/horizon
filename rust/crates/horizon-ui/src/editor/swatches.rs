//! The colours written in the code (`vec(r, g, b)` in HIDL, `float4(...)` in a shader, `#rrggbb` in a style sheet), each with a
//! small swatch after the end of its line, and the editing of one: a press on a swatch is handed to
//! the host, which picks another colour and has the literal rewritten.
use std::cell::RefCell;

use horizon_syntax::{HidlSwatch, SwatchLines, SwatchNotation, css_color_like};

use super::*;
use crate::Theme;

/// How many lines a frame searches for colours, in a text that wasn't searched before or below a comment that was opened.
const SWATCH_LINES: usize = 4_096;

#[derive(Default)]
pub(super) struct Swatches {
    /// The version of the text they are of, `None` in a language without any.
    found: RefCell<Option<(u64, SwatchLines)>>,
    boxes: RefCell<Vec<(Rect, usize)>>,
    presses: bool,
    pressed: Option<HidlSwatch>,
}

/// The width a swatch takes at the end of its line, and the gap between two of them.
fn side_of(row_h: f32) -> f32 {
    (row_h * 0.6).round().max(6.)
}
const GAP: f32 = 4.;

fn channel(value: f32) -> String {
    let text = format!("{:.4}", value.max(0.));
    let text = text.trim_end_matches('0');
    if text.ends_with('.') {
        format!("{text}0")
    } else {
        text.to_owned()
    }
}

impl CodeEditor {
    /// Follows the edits of the text, and reads about `most` of the lines that still have to be read when there were any.
    fn sync_swatches(&self, most: usize) {
        let mut found = self.swatches.found.borrow_mut();
        let Some(notation) = SwatchNotation::of(self.language).filter(|_| !self.plain_text) else {
            *found = None;
            return;
        };
        let (version, count) = (self.doc.version(), self.doc.line_count());
        let known = found.as_mut().filter(|(_, lines)| lines.notation() == notation);
        let follows = known.is_some_and(|(of, lines)| {
            *of == version
                || self.doc.lines_changed_since(*of, lines.line_count()).is_some_and(|edit| {
                    let horizon_text::EditRange { start_line, old_end_line, new_end_line } = edit;
                    lines.follow(SyntaxTextEdit { start_line, old_end_line, new_end_line }, count)
                })
        });
        if !follows {
            *found = Some((version, SwatchLines::new(notation, count)));
        } else if found.as_ref().is_some_and(|(of, _)| *of == version) && most < usize::MAX {
            return;
        }
        if let Some((of, lines)) = found.as_mut() {
            *of = version;
            lines.read_on(self.doc.lines(), most);
        }
    }

    /// The colours written in the code, in the order of the text, each with a swatch at the end of
    /// its line. They are in HIDL, in the shader languages and in style sheets.
    pub fn swatches(&self) -> std::cell::Ref<'_, [HidlSwatch]> {
        self.sync_swatches(usize::MAX);
        std::cell::Ref::map(self.swatches.found.borrow(), |found| found.as_ref().map_or(&[][..], |(_, lines)| lines.found()))
    }

    /// Whether a press on a swatch is the host's (`on_swatch_pressed` or `take_swatch_press`)
    /// instead of the text's. Setting `on_swatch_pressed` does the same.
    pub fn set_swatch_presses(&mut self, on: bool) {
        self.swatches.presses = on;
    }

    pub fn take_swatch_press(&mut self) -> Option<HidlSwatch> {
        self.swatches.pressed.take()
    }

    /// Where a swatch was last painted, `None` when it was not (out of sight, folded away).
    pub fn swatch_bounds(&self, index: usize) -> Option<Rect> {
        self.swatches
            .boxes
            .borrow()
            .iter()
            .find_map(|&(r, i)| (i == index).then_some(r))
    }

    /// The swatch under a point, a little more than its box.
    pub fn swatch_at(&self, point: Vec2) -> Option<HidlSwatch> {
        let boxes = self.swatches.boxes.borrow();
        let &(_, index) = boxes
            .iter()
            .rev()
            .find(|(r, _)| r.expand(2.).contains(point))?;
        drop(boxes);
        self.swatches().get(index).copied()
    }

    fn swatch_pressable(&self) -> bool {
        self.swatches.presses || self.on_swatch_pressed.is_some()
    }

    /// Returns whether the search for colours isn't through the text yet. Each frame does a part of it.
    pub(super) fn begin_swatch_paint(&self) -> bool {
        self.swatches.boxes.borrow_mut().clear();
        self.sync_swatches(SWATCH_LINES);
        let mut found = self.swatches.found.borrow_mut();
        let Some((_, lines)) = found.as_mut() else {
            return false;
        };
        lines.read_on(self.doc.lines(), SWATCH_LINES);
        lines.is_behind()
    }

    pub(super) fn press_swatch(&mut self, point: Vec2) -> bool {
        if !self.swatch_pressable() {
            return false;
        }
        let Some(swatch) = self.swatch_at(point) else {
            return false;
        };
        match &mut self.on_swatch_pressed {
            Some(callback) => callback(swatch),
            None => self.swatches.pressed = Some(swatch),
        }
        true
    }

    pub(super) fn swatch_cursor(&self, point: Vec2) -> bool {
        self.swatch_pressable() && self.swatch_at(point).is_some()
    }

    /// The first and the count of the swatches on a line.
    fn swatch_run(&self, line: usize) -> (usize, usize) {
        let found = self.swatches.found.borrow();
        let Some((_, lines)) = found.as_ref() else {
            return (0, 0);
        };
        let first = lines.found().partition_point(|s| s.line < line);
        let count = lines.found()[first..]
            .iter()
            .take_while(|s| s.line == line)
            .count();
        (first, count)
    }

    /// How far swatches push what follows the end of a line.
    pub(super) fn swatch_width(&self, line: usize, row_h: f32) -> f32 {
        self.sync_swatches(SWATCH_LINES);
        let (_, count) = self.swatch_run(line);
        if count == 0 {
            return 0.;
        }
        let side = side_of(row_h);
        side * 0.8 + count as f32 * (side + GAP)
    }

    /// The swatches of a line after the end of its text, on its last row. Returns where what
    /// follows them can start.
    pub(super) fn paint_swatches(
        &self,
        canvas: &mut Canvas,
        theme: &Theme,
        line: usize,
        text_end: f32,
        y: f32,
        row_h: f32,
        hit_delta: Vec2,
        clip: Rect,
    ) -> f32 {
        self.sync_swatches(SWATCH_LINES);
        let (first, count) = self.swatch_run(line);
        if count == 0 {
            return text_end;
        }
        let found = self.swatches.found.borrow();
        let Some((_, lines)) = found.as_ref() else {
            return text_end;
        };
        let side = side_of(row_h);
        let mut boxes = self.swatches.boxes.borrow_mut();
        let mut x = text_end + side * 0.8;
        for index in first..first + count {
            let swatch = &lines.found()[index];
            let [r, g, b, _] = swatch.color;
            let hdr = r.max(g).max(b) > 1.001;
            let rect = Rect::new(x, (y + (row_h - side) * 0.5).round(), side, side);
            if hdr {
                canvas.stroke_rect(rect.expand(2.), 2.5, 1., theme.accent.with_alpha(0.9));
                canvas.fill_rect(rect.expand(1.), theme.ink().with_alpha(0.65));
            } else {
                canvas.fill_rect(rect.expand(1.), theme.ink().with_alpha(0.5));
            }
            canvas.fill_rect(rect, Color::rgba(r, g, b, 1.));
            let mut hit = rect;
            hit.x += hit_delta.x;
            hit.y += hit_delta.y;
            if let Some(hit) = hit.intersection(clip) {
                boxes.push((hit, index));
            }
            x += side + GAP;
        }
        x - GAP + side * 0.2
    }

    /// Begins to pick another color for `swatch`. `None` when its text is no longer where it said.
    pub fn begin_pick(&self, swatch: HidlSwatch) -> Option<SwatchPick> {
        let line = (swatch.line < self.doc.line_count()).then(|| self.doc.line_at(swatch.line))?;
        let literal = line.get(swatch.column..swatch.column + swatch.length)?.to_owned();
        Some(SwatchPick { swatch, literal, wrote: None })
    }

    /// Writes a color that is being picked. All that one pick writes is one step of undo, unless something else was changed in between.
    /// False when the color is no longer where it was.
    pub fn write_pick(&mut self, pick: &mut SwatchPick, color: Color) -> bool {
        let goes_on = pick.wrote == Some(self.doc.version());
        if goes_on {
            self.doc.continue_undo_group();
        } else {
            self.doc.begin_undo_group();
        }
        let before = self.doc.version();
        let is_written = self.replace_swatch_color(&pick.swatch, color);
        self.doc.end_undo_group();
        if self.doc.version() != before {
            pick.wrote = Some(self.doc.version());
        }
        let now = self.swatches().iter().find(|s| s.line == pick.swatch.line && s.column == pick.swatch.column).copied();
        if let Some(now) = now {
            pick.swatch = now;
        }
        is_written && now.is_some()
    }

    /// Brings back what stood there before the pick, letter by letter, and leaves no step of undo of it.
    pub fn take_pick_back(&mut self, pick: &SwatchPick) {
        if pick.wrote == Some(self.doc.version()) {
            self.doc.forget_last_step();
        } else if pick.wrote.is_some() && self.begin_pick(pick.swatch).is_some() {
            let start = TextPosition::new(pick.swatch.line, pick.swatch.column);
            let end = TextPosition::new(pick.swatch.line, pick.swatch.column + pick.swatch.length);
            self.apply_edit(&horizon_text::TextEdit { start, end, text: pick.literal.clone() });
        }
    }

    /// Rewrites the colour literal of a swatch with another colour: `vec(r, g, b)` stays three
    /// channels while the colour fits (every channel at most 1) and has its alpha only when it
    /// had one, `float4(...)` keeps its name, and a style sheet its notation. One edit, so one undo. False when the literal is
    /// no longer where the swatch said it was.
    pub fn replace_swatch_color(&mut self, swatch: &HidlSwatch, color: Color) -> bool {
        if swatch.line >= self.doc.line_count() {
            return false;
        }
        let end = swatch.column + swatch.length;
        let text = self.doc.line_at(swatch.line);
        let Some(literal) = text.get(swatch.column..end) else {
            return false;
        };
        let replacement = if self.language == Language::Css {
            css_color_like(literal, [color.r, color.g, color.b, color.a])
        } else if let Some(new) = vector_like(literal, color) {
            new
        } else {
            return false;
        };
        if replacement == literal {
            return true;
        }
        self.apply_edit(&horizon_text::TextEdit {
            start: TextPosition::new(swatch.line, swatch.column),
            end: TextPosition::new(swatch.line, end),
            text: replacement,
        });
        true
    }
}

/// A color in the code while somebody picks another one for it.
#[derive(Clone, Debug, PartialEq)]
pub struct SwatchPick {
    pub swatch: HidlSwatch,
    /// What stood there.
    literal: String,
    /// The version of the text after what was written last.
    wrote: Option<u64>,
}

impl SwatchPick {
    /// Whether it says how see-through it is, or could. A `vec(r, g, b)` stays one.
    pub fn takes_opacity(&self) -> bool {
        self.literal.matches(',').count() >= 3 || !self.literal.contains('(') || self.literal.starts_with("rgb") || self.literal.starts_with("hsl")
    }
}

/// `color` as the vector that `literal` is, `None` when it isn't one.
fn vector_like(literal: &str, color: Color) -> Option<String> {
    let (open, close) = (literal.find('(')?, literal.rfind(')')?);
    let had_alpha = literal.get(open + 1..close)?.matches(',').count() >= 3;
    // A bare `vec(r, g, b)` only reads as a colour while every channel is at most 1.
    let hdr = color.r.max(color.g).max(color.b) > 1.;
    let wants_alpha = had_alpha || (hdr && literal[..open].trim() == "vec");
    let limit = |v: f32| v.clamp(0., 16.);
    let mut channels = vec![channel(limit(color.r)), channel(limit(color.g)), channel(limit(color.b))];
    if wants_alpha {
        channels.push(channel(color.a.clamp(0., 1.)));
    }
    Some(format!("{}({})", &literal[..open], channels.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "let sand = vec(1.00, 0.5, 0.25);\nlet moss = vec(0.2, 0.4, 0.3, 0.5);\n";

    fn editor() -> CodeEditor {
        let mut editor = CodeEditor::new(CODE);
        editor.set_file_path("Dune.hor");
        editor
    }

    fn pick(editor: &CodeEditor, at: usize) -> SwatchPick {
        let swatch = editor.swatches()[at];
        editor.begin_pick(swatch).expect("the color is there")
    }

    #[test]
    fn a_whole_pick_is_one_step_of_undo() {
        let mut editor = editor();
        let mut picked = pick(&editor, 0);
        assert!(!picked.takes_opacity() && pick(&editor, 1).takes_opacity());
        for red in [0.9, 0.6, 0.3] {
            assert!(editor.write_pick(&mut picked, Color::rgb(red, 0.5, 0.25)));
        }
        assert!(editor.document().text().starts_with("let sand = vec(0.3, 0.5, 0.25);"));
        editor.document_mut().undo();
        assert_eq!(editor.document().text(), CODE);
    }

    #[test]
    fn a_pick_that_is_taken_back_leaves_nothing() {
        let mut editor = editor();
        let mut picked = pick(&editor, 0);
        editor.take_pick_back(&picked);
        assert_eq!(editor.document().text(), CODE);
        editor.write_pick(&mut picked, Color::BLACK);
        editor.write_pick(&mut picked, Color::WHITE);
        editor.take_pick_back(&picked);
        assert_eq!(editor.document().text(), CODE, "with the noughts that somebody wrote");
        editor.document_mut().undo();
        editor.document_mut().redo();
        assert_eq!(editor.document().text(), CODE, "and no step to take back or to bring again");
    }

    #[test]
    fn a_pick_keeps_what_was_changed_beside_it() {
        let mut editor = editor();
        let mut picked = pick(&editor, 0);
        editor.write_pick(&mut picked, Color::BLACK);
        let end = editor.document().text().len();
        let line = editor.document().line_count() - 1;
        let at = TextPosition::new(line, editor.document().line_at(line).len());
        editor.apply_edit(&horizon_text::TextEdit { start: at, end: at, text: "// dune".into() });
        assert!(editor.document().text().len() > end);
        editor.take_pick_back(&picked);
        assert_eq!(editor.document().text(), format!("{CODE}// dune"));
    }

    #[test]
    fn a_long_text_is_searched_over_several_frames_and_after_an_edit_only_where_it_changed() {
        let mut editor = CodeEditor::new(CODE.repeat(5_000));
        editor.set_file_path("Dune.hor");
        assert!(editor.begin_swatch_paint());
        let found = |editor: &CodeEditor| editor.swatches.found.borrow().as_ref().expect("colours").1.found().len();
        assert!(found(&editor) < 10_000);
        while editor.begin_swatch_paint() {}
        assert_eq!(found(&editor), 10_000);
        editor.insert_text("let more = vec(1, 1, 1);\n");
        assert!(!editor.begin_swatch_paint());
        assert_eq!(found(&editor), 10_001);
        let whole = CodeEditor::new(editor.document().text());
        assert_eq!(editor.swatches()[10_000].line, whole.document().line_count() - 2);
    }
}
