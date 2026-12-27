//! The colours written in the code (`vec(r, g, b)` in HIDL, `float4(...)` in a shader, `#rrggbb` in a style sheet), each with a
//! small swatch after the end of its line, and the editing of one: a press on a swatch is handed to
//! the host, which picks another colour and has the literal rewritten.
use std::cell::RefCell;

use horizon_syntax::{
    HidlSwatch, css_color_like, extract_css_swatches_lines, extract_hidl_swatches_lines, extract_shader_swatches_lines,
};

use super::*;
use crate::Theme;

#[derive(Default)]
pub(super) struct Swatches {
    found: RefCell<(Option<(u64, Language)>, Vec<HidlSwatch>)>,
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
    fn sync_swatches(&self) {
        let key = (self.doc.version(), self.language);
        let mut found = self.swatches.found.borrow_mut();
        if found.0 == Some(key) {
            return;
        }
        let lines: Vec<&str> = (0..self.doc.line_count())
            .map(|i| self.doc.line_at(i))
            .collect();
        found.1 = match (self.plain_text, self.language) {
            (false, Language::Hidl) => extract_hidl_swatches_lines(&lines),
            (false, Language::Wgsl | Language::Slang) => extract_shader_swatches_lines(&lines),
            (false, Language::Css) => extract_css_swatches_lines(&lines),
            _ => Vec::new(),
        };
        found.0 = Some(key);
    }

    /// The colours written in the code, in the order of the text, each with a swatch at the end of
    /// its line. They are in HIDL, in the shader languages and in style sheets.
    pub fn swatches(&self) -> std::cell::Ref<'_, [HidlSwatch]> {
        self.sync_swatches();
        std::cell::Ref::map(self.swatches.found.borrow(), |f| f.1.as_slice())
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

    pub(super) fn begin_swatch_paint(&self) {
        self.swatches.boxes.borrow_mut().clear();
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
        let first = found.1.partition_point(|s| s.line < line);
        let count = found.1[first..]
            .iter()
            .take_while(|s| s.line == line)
            .count();
        (first, count)
    }

    /// How far swatches push what follows the end of a line.
    pub(super) fn swatch_width(&self, line: usize, row_h: f32) -> f32 {
        self.sync_swatches();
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
        self.sync_swatches();
        let (first, count) = self.swatch_run(line);
        if count == 0 {
            return text_end;
        }
        let found = self.swatches.found.borrow();
        let side = side_of(row_h);
        let mut boxes = self.swatches.boxes.borrow_mut();
        let mut x = text_end + side * 0.8;
        for index in first..first + count {
            let swatch = &found.1[index];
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

    /// [`replace_swatch_color`](Self::replace_swatch_color) for a picker that is being dragged: `swatch` is
    /// brought up to date with the rewritten literal, so the next colour goes to the same place. Put the whole
    /// pick between [`begin_live_edit`](Self::begin_live_edit) and [`end_live_edit`](Self::end_live_edit) for
    /// one undo step.
    pub fn replace_swatch_color_live(&mut self, swatch: &mut HidlSwatch, color: Color) -> bool {
        if !self.replace_swatch_color(swatch, color) {
            return false;
        }
        let now = self
            .swatches()
            .iter()
            .find(|s| s.line == swatch.line && s.column == swatch.column)
            .copied();
        match now {
            Some(now) => {
                *swatch = now;
                true
            }
            None => false,
        }
    }

    /// Start a run of edits that undo as one. Every call needs its [`end_live_edit`](Self::end_live_edit).
    pub fn begin_live_edit(&mut self) {
        self.doc.begin_undo_group();
    }

    pub fn end_live_edit(&mut self) {
        self.doc.end_undo_group();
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
