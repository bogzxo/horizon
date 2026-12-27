//! Code to look at, with its colors and the numbers of its lines.

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Canvas, Font, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key};
use horizon_syntax::{Highlighter, Language, SyntaxKind, SyntaxSpan};

use crate::look::{corner, line, space, text};
use crate::{EventCtx, Paint, Theme, Widget};

/// Read-only syntax-highlighted code preview with line numbers and virtualized scrolling.
pub struct CodePreview {
    text: String,
    lines: Vec<String>,
    spans: Vec<Vec<SyntaxSpan>>,
    language: Option<Language>,
    pub font_size: f32,
    pub line_numbers: bool,
    pub padding: Insets,
    pub highlight_line: Option<usize>,
    pub scroll_y: f32,
    pub scroll_x: f32,
    // Bumped whenever the text or its highlighting changes, what a recording of the paint is held against
    revision: crate::draw_list::Revision,
    paint_cache: crate::draw_list::SharedPaint,
}

impl Default for CodePreview {
    fn default() -> Self {
        Self::new("")
    }
}

impl CodePreview {
    const GUTTER_GAP_CHARS: usize = 2;

    pub fn new(text: impl Into<String>) -> Self {
        let mut s = Self {
            text: String::new(),
            lines: Vec::new(),
            spans: Vec::new(),
            language: Some(Language::Hidl),
            font_size: text::SIDE,
            line_numbers: true,
            padding: Insets::all(space::INNER),
            highlight_line: None,
            scroll_y: 0.0,
            scroll_x: 0.0,
            revision: crate::draw_list::Revision::default(),
            paint_cache: crate::draw_list::SharedPaint::new(),
        };
        s.set_text(text);
        s
    }

    pub fn with_language(mut self, lang_id: &str) -> Self {
        self.language = Language::from_language_id(lang_id);
        self.rehighlight();
        self
    }

    pub fn with_path(mut self, path: &str) -> Self {
        self.language = Language::from_path(path);
        self.rehighlight();
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let raw = text.into().replace("\r\n", "\n");
        self.lines = raw.split('\n').map(str::to_owned).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.text = raw;
        self.scroll_y = 0.0;
        self.scroll_x = 0.0;
        self.rehighlight();
    }

    pub fn set_code(&mut self, text: impl Into<String>, lang_id: &str) {
        self.language = Language::from_language_id(lang_id);
        self.set_text(text);
    }

    pub fn set_path(&mut self, text: impl Into<String>, path: &str) {
        self.language = Language::from_path(path);
        self.set_text(text);
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn rehighlight(&mut self) {
        self.revision.bump();
        let Some(lang) = self.language else {
            self.spans = vec![Vec::new(); self.lines.len()];
            return;
        };
        let result = Highlighter::new(lang).highlight(&self.text);
        self.spans = (0..self.lines.len())
            .map(|i| result.line(i).map_or_else(Vec::new, <[SyntaxSpan]>::to_vec))
            .collect();
    }

    fn gutter_width(&self, mono: &Font, px: f32) -> f32 {
        if !self.line_numbers {
            return 0.0;
        }
        let mut n = self.lines.len().max(1);
        let mut digits = 1usize;
        while n >= 10 {
            n /= 10;
            digits += 1;
        }
        let digits = digits.max(2);
        let zero_w = mono.layout_shared("0", px, &TextOptions::default()).size.x;
        zero_w * (digits + Self::GUTTER_GAP_CHARS) as f32
    }

    pub fn max_scroll_y(&self, bounds: Rect) -> f32 {
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let content_h = self.lines.len().max(1) as f32 * mono.line_height(px);
        let view_h = bounds.inset(self.padding).height;
        (content_h - view_h).max(0.0)
    }

    pub fn scroll_to_line(&mut self, line: usize, bounds: Rect) {
        let mono = Font::mono();
        let lh = mono.line_height(self.font_size.max(6.0));
        let target = line as f32 * lh;
        self.scroll_y = target.clamp(0.0, self.max_scroll_y(bounds));
    }
}

/// What painting a [`CodePreview`] reads of the widget's [`Paint`], so it can run into a recording as well.
struct CodePaint<'a> {
    theme: &'a Theme,
    bounds: Rect,
    scale: f32,
}

impl CodePreview {
    fn paint_into<D: Draw2D>(&self, canvas: &mut D, ctx: &CodePaint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let round = ctx.theme.radius(corner::BUTTON);
        canvas.rounded_rect(ctx.bounds, round, ctx.theme.field());
        canvas.stroke_rect(ctx.bounds, round, line::THIN, ctx.theme.faint_line());

        let content = ctx.bounds.inset(self.padding);
        if content.is_empty() {
            return;
        }
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let lh = mono.line_height(px).max(1.0);
        let gutter = self.gutter_width(&mono, px);
        let zero_w = mono.layout_shared("0", px, &TextOptions::default()).size.x;
        let opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };

        let first = (self.scroll_y / lh).floor().max(0.0) as usize;
        let visible = (content.height / lh).ceil() as usize + 2;
        let end = (first + visible).min(self.lines.len());
        let ink = ctx.theme.syntax_ink(ctx.theme.field());
        let line_num_col = ctx.theme.line_number();

        canvas.clipped(content, |canvas| {
            for i in first..end {
                let top = content.y + i as f32 * lh - self.scroll_y;
                if self.highlight_line == Some(i) {
                    canvas.fill_rect(
                        Rect::new(content.x, top, content.width, lh),
                        ctx.theme.selection.with_alpha(ctx.theme.selection.a * 0.65),
                    );
                }

                if self.line_numbers {
                    let num = format!("{}", i + 1);
                    let right = content.x + gutter - zero_w * Self::GUTTER_GAP_CHARS as f32;
                    let nl = mono.layout_shared(&num, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &nl,
                        Vec2::new(right - nl.size.x, top),
                        px,
                        ctx.scale.max(1.0),
                        line_num_col,
                    );
                }

                let line = &self.lines[i];
                let code_x = content.x + gutter - self.scroll_x;
                let spans = &self.spans[i];
                if spans.is_empty() {
                    let tl = mono.layout_shared(line, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &tl,
                        Vec2::new(code_x, top),
                        px,
                        ctx.scale.max(1.0),
                        ctx.theme.ink(),
                    );
                    continue;
                }

                let mut at = 0usize;
                let mut x = code_x;
                for span in spans {
                    if span.start > at && span.start <= line.len() {
                        let gap = &line[at..span.start];
                        let gl = mono.layout_shared(gap, px, &opts);
                        canvas.draw_shared_text(
                            &mono,
                            &gl,
                            Vec2::new(x, top),
                            px,
                            ctx.scale.max(1.0),
                            ctx.theme.ink(),
                        );
                        x += gl.size.x;
                    }
                    let span_end = (span.start + span.length).min(line.len());
                    if span_end > span.start {
                        let piece = &line[span.start..span_end];
                        let pl = mono.layout_shared(piece, px, &opts);
                        canvas.draw_shared_text(
                            &mono,
                            &pl,
                            Vec2::new(x, top),
                            px,
                            ctx.scale.max(1.0),
                            ink.color(span.kind),
                        );
                        x += pl.size.x;
                        at = span_end;
                    }
                }
                if at < line.len() {
                    let tail = &line[at..];
                    let tl = mono.layout_shared(tail, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &tl,
                        Vec2::new(x, top),
                        px,
                        ctx.scale.max(1.0),
                        ctx.theme.ink(),
                    );
                }
            }
        });
    }
}

impl Widget for CodePreview {
    fn focusable(&self) -> bool {
        true
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };
        let widest = self
            .lines
            .iter()
            .map(|l| mono.layout_shared(l, px, &opts).size.x)
            .fold(0.0f32, f32::max);
        let gutter = self.gutter_width(&mono, px);
        let h = self.lines.len().max(1) as f32 * mono.line_height(px);
        Vec2::new(gutter + widest, h) + self.padding.size()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        // The recording is held against the text and its highlighting, the scroll and the public styling fields,
        // which a setter cannot see. Size, scale, font and theme are in the context. A scroll is another picture,
        // a repaint with nothing changed (a hover elsewhere, an animation next to it) is a replay.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        {
            use std::hash::Hash;
            self.revision.get().hash(&mut hasher);
            for v in [
                self.font_size,
                self.scroll_y,
                self.scroll_x,
                self.padding.left,
                self.padding.top,
                self.padding.right,
                self.padding.bottom,
            ] {
                (v + 0.0).to_bits().hash(&mut hasher);
            }
            (self.line_numbers, self.highlight_line).hash(&mut hasher);
        }
        let revision = std::hash::Hasher::finish(&hasher);
        let context = crate::draw_list::PaintContext::of(ctx).with(&Font::mono().id());
        let args = CodePaint {
            theme: ctx.theme,
            bounds: ctx.bounds,
            scale: ctx.scale,
        };
        self.paint_cache
            .paint(ctx.canvas, revision, &context, |list| {
                self.paint_into(list, &args);
            });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let px = scroll.pixels(ctx.bounds.size());
                let max_y = self.max_scroll_y(ctx.bounds);
                let next_y = (self.scroll_y - px.y).clamp(0.0, max_y);
                let next_x = (self.scroll_x - px.x).max(0.0);
                if (next_y - self.scroll_y).abs() > 0.01 || (next_x - self.scroll_x).abs() > 0.01 {
                    self.scroll_y = next_y;
                    self.scroll_x = next_x;
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let max_y = self.max_scroll_y(ctx.bounds);
                let step = Font::mono().line_height(self.font_size.max(6.0)) * 3.0;
                match key {
                    Key::Down => self.scroll_y = (self.scroll_y + step).min(max_y),
                    Key::Up => self.scroll_y = (self.scroll_y - step).max(0.0),
                    Key::PageDown => {
                        self.scroll_y = (self.scroll_y + ctx.bounds.height * 0.85).min(max_y);
                    }
                    Key::PageUp => {
                        self.scroll_y = (self.scroll_y - ctx.bounds.height * 0.85).max(0.0);
                    }
                    Key::Home => self.scroll_y = 0.0,
                    Key::End => self.scroll_y = max_y,
                    _ => return,
                }
                ctx.redraw();
                ctx.consume();
            }
            _ => {}
        }
    }
}

/// How many letters a tab is as wide as in [`paint_shape`].
const TAB: usize = 4;
/// A bar and a letter of a line, as shares of the height of its row.
const BAR: [f32; 2] = [0.56, 0.58];

/// The words of a line of code as the first letter, how many letters they have, and what they are in the syntax.
fn words_of(line: &str, spans: &[SyntaxSpan]) -> Vec<(usize, usize, SyntaxKind)> {
    let mut words: Vec<(usize, usize, SyntaxKind)> = Vec::new();
    let mut spans = spans.iter().peekable();
    let mut at = 0;
    for (byte, letter) in line.char_indices() {
        while spans
            .next_if(|span| span.start + span.length <= byte)
            .is_some()
        {}
        if letter == '\t' {
            at += TAB;
            continue;
        }
        if !letter.is_whitespace() {
            let kind = spans.peek().filter(|span| span.start <= byte);
            let kind = kind.map_or(SyntaxKind::Name, |span| span.kind);
            match words.last_mut() {
                Some((from, count, of)) if *from + *count == at && *of == kind => *count += 1,
                _ => words.push((at, 1, kind)),
            }
        }
        at += 1;
    }
    words
}

/// The shape of a file that is too small to be read: each line of `lines` a row, and in it a bar for each word in the color of
/// its syntax.
pub fn paint_shape<'a>(
    canvas: &mut Canvas,
    theme: &Theme,
    area: Rect,
    lines: impl IntoIterator<Item = (&'a str, &'a [SyntaxSpan])>,
    row: f32,
) {
    let [high, letter] = BAR.map(|share| share * row);
    for (at, (line, spans)) in lines.into_iter().enumerate() {
        let y = area.y + at as f32 * row;
        if y + high > area.bottom() {
            return;
        }
        for (from, count, kind) in words_of(line, spans) {
            let x = area.x + from as f32 * letter;
            let end = (x + count as f32 * letter - 1.0).min(area.right());
            if end <= x {
                continue;
            }
            let ink = crate::rich_text::syntax_color(theme, kind).with_alpha(0.75);
            canvas.rounded_rect(Rect::new(x, y, end - x, high), high * 0.4, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_of_the_shape_is_as_long_as_it_is_in_the_file_and_has_the_color_of_its_syntax() {
        let line = "\tlet größe = 12;";
        let highlighted = Highlighter::new(Language::Rust).highlight(line);
        let words = words_of(line, highlighted.line(0).unwrap_or_default());
        assert_eq!(words[0], (4, 3, SyntaxKind::Keyword));
        assert_eq!((words[1].0, words[1].1), (8, 5));
        let number = words.iter().find(|word| word.2 == SyntaxKind::Number);
        assert_eq!(number.map(|word| (word.0, word.1)), Some((16, 2)));
        assert!(words_of("   ", &[]).is_empty());
        assert_eq!(words_of("a b", &[]).len(), 2);
    }
}
