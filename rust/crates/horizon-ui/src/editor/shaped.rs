//! Geometry shared by rendering, pointer hits, caret anchors and range highlights.
use super::*;
use horizon_graphics::{PositionedGlyph, TextLayout};
pub(super) struct Row {
    pub layout: Arc<TextLayout>,
    pub origin: f32,
    pub start: usize,
    preedit_gap: Option<(f32, f32)>,
    gaps: Vec<(f32, usize, f32, horizon_graphics::Affinity)>,
}
impl Row {
    fn shift(&self, x: f32) -> f32 {
        self.gaps.iter().take_while(|g| g.0 < x).map(|g| g.2).sum()
    }
    /// End of the painted row, including trailing inlays, preedit and inline predictions.
    pub fn trailing_edge(&self) -> f32 {
        self.origin + self.layout.size.x + self.gaps.iter().map(|g| g.2).sum::<f32>()
    }
    pub fn x(&self, col: usize) -> f32 {
        self.x_at(col, Default::default())
    }
    pub fn x_at(&self, col: usize, affinity: horizon_graphics::Affinity) -> f32 {
        let x = self.layout.x_at(
            col.saturating_sub(self.start).min(self.layout.text_len),
            affinity,
        );
        self.origin + x + self.shift(x)
    }
    pub fn inlay_x(&self, col: usize) -> f32 {
        let x = self.x(col);
        x + self
            .preedit_gap
            .filter(|(base, _)| *base == x)
            .map_or(0., |(_, width)| width)
    }
    pub fn hit(&self, screen: f32) -> (usize, horizon_graphics::Affinity) {
        let mut x = screen - self.origin;
        for &(base, col, width, side) in &self.gaps {
            if x < base {
                break;
            }
            if x <= base + width {
                return (col, side);
            }
            x -= width;
        }
        let hit = self.layout.hit(Vec2::new(x, 0.));
        (self.start + hit.index, hit.affinity)
    }
    // A caret at a run boundary may be on the opposite side of the entire
    // run. Use the glyph cluster itself for visible spaces and brackets.
    pub fn cluster_box(&self, col: usize) -> (f32, f32) {
        let local = col.saturating_sub(self.start);
        let i = self
            .layout
            .clusters
            .partition_point(|c| c.range.end <= local);
        if let Some(c) = self.layout.clusters.get(i) {
            let offset: f32 = self
                .gaps
                .iter()
                .take_while(|g| g.0 <= c.x)
                .map(|g| g.2)
                .sum();
            (self.origin + c.x + offset, c.width)
        } else {
            (self.x(col), 0.)
        }
    }
    pub fn boxes(&self, start: usize, end: usize) -> impl Iterator<Item = (f32, f32)> + '_ {
        let mut spans = Scratch::<(f32, f32)>::new();
        for r in self
            .layout
            .selection_rects(start.saturating_sub(self.start)..end.saturating_sub(self.start))
        {
            let mut left = r.x;
            let mut shift = 0.;
            for &(x, _, w, _) in &self.gaps {
                if x >= r.right() {
                    break;
                }
                if x > left {
                    spans.push((self.origin + left + shift, x - left));
                    left = x;
                }
                shift += w;
            }
            if left < r.right() {
                spans.push((self.origin + left + shift, r.right() - left));
            }
        }
        spans.into_iter()
    }
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        px: f32,
        top: f32,
        spans: &[SyntaxSpan],
        rich: &[(
            horizon_syntax::SemanticSpan,
            crate::editor_services::SemanticTokenKind,
        )],
        theme: &crate::Theme,
        ink: &crate::theme::syntax::SyntaxInk,
        clip: Rect,
    ) {
        // Preserve the shaped baselines even when syntax colors change inside a run.
        let mut glyphs = Scratch::<PositionedGlyph>::new();
        let mut run = TextLayout {
            glyphs: std::mem::take(&mut *glyphs),
            ..TextLayout::default()
        };
        let mut style = theme.ink();
        let (mut next, mut coloured) = (style, 0..0);
        let at = Vec2::new(self.origin, top);
        // Glyphs are made at the size of the display's pixels, not stretched up to them.
        let density = canvas.text_density();
        let draw_run = |canvas: &mut Canvas, run: &TextLayout, color| {
            canvas.draw_text(font, run, at, px, density, color);
        };
        // A line of code has a piece for each colour, and they are drawn together.
        canvas.text_row(|canvas| {
            for mut glyph in self.layout.glyphs.iter().copied() {
                let col = self.start + glyph.cluster;
                let edge = if self.gaps.is_empty() {
                    glyph.baseline.x
                } else {
                    let i = self
                        .layout
                        .clusters
                        .partition_point(|c| c.range.end <= glyph.cluster);
                    self.layout
                        .clusters
                        .get(i)
                        .map_or(glyph.baseline.x, |c| c.x)
                };
                glyph.baseline.x += self
                    .gaps
                    .iter()
                    .filter(|g| g.0 <= edge)
                    .map(|g| g.2)
                    .sum::<f32>();
                let x = self.origin + glyph.baseline.x;
                if x + glyph.advance.abs() + px * 2. < clip.x || x - px * 2. > clip.right() {
                    continue;
                }
                // The letters of a word have one colour, so it is looked for once and not for each of them.
                if !coloured.contains(&col) {
                    (next, coloured) = colour_at(col, spans, rich, theme.ink(), ink);
                }
                if style != next {
                    if !run.glyphs.is_empty() {
                        draw_run(canvas, &run, style);
                        run.glyphs.clear();
                    }
                    style = next;
                }
                run.glyphs.push(glyph);
            }
            if !run.glyphs.is_empty() {
                draw_run(canvas, &run, style);
            }
        });
        *glyphs = run.glyphs;
    }
}

type Rich = (horizon_syntax::SemanticSpan, crate::editor_services::SemanticTokenKind);

/// The colour of the letter at `col`, and the columns around it that have the same one for sure.
fn colour_at(
    col: usize,
    spans: &[SyntaxSpan],
    rich: &[Rich],
    plain: Color,
    ink: &crate::theme::syntax::SyntaxInk,
) -> (Color, std::ops::Range<usize>) {
    let i = spans.partition_point(|s| s.end() <= col);
    let before = i.checked_sub(1).map_or(0, |i| spans[i].end());
    let Some(span) = spans.get(i) else {
        return (plain, before..usize::MAX);
    };
    if span.start > col {
        return (plain, before..span.start);
    }
    let (mut from, mut to) = (before.max(span.start), span.end());
    let end = rich.partition_point(|(source, _)| source.start <= col);
    if let Some((next, _)) = rich.get(end) {
        to = to.min(next.start);
    }
    let mut styled = None;
    if let Some((source, kind)) = end.checked_sub(1).map(|i| &rich[i]) {
        let source_end = source.start + source.length;
        if col < source_end {
            (from, to) = (from.max(source.start), to.min(source_end));
            let unit = *kind == crate::editor_services::SemanticTokenKind::Unit
                && span.kind == horizon_syntax::SyntaxKind::Number
                && span.start == source.start
                && span.length == source.length;
            if source.kind == span.kind || unit {
                styled = super::overlays::rich_semantic_ink(*kind, ink);
            }
        } else {
            from = from.max(source_end);
        }
    }
    (styled.unwrap_or_else(|| ink.color(span.kind)), from..to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_services::SemanticTokenKind;
    use horizon_syntax::{SemanticSpan, SyntaxKind};

    /// Whichever letter is asked first, the columns it names have the colour that each of them has when it is asked
    /// on its own, and the letter itself is one of them.
    #[test]
    fn a_colour_counts_for_no_letter_that_has_another() {
        let theme = crate::Theme::default();
        let ink = theme.syntax_ink(theme.window());
        let syntax = |kind, start, length| SyntaxSpan { kind, start, length, modifiers: Default::default() };
        let named = |kind, start, length, is| (SemanticSpan { line: 0, kind, start, length, modifiers: Default::default() }, is);
        let spans = [
            syntax(SyntaxKind::Keyword, 2, 3),
            syntax(SyntaxKind::Name, 6, 8),
            syntax(SyntaxKind::Number, 14, 4),
            syntax(SyntaxKind::Name, 20, 6),
        ];
        let rich = [
            named(SyntaxKind::Name, 6, 3, SemanticTokenKind::Parameter),
            named(SyntaxKind::Name, 10, 2, SemanticTokenKind::Property),
            named(SyntaxKind::Number, 14, 4, SemanticTokenKind::Unit),
            named(SyntaxKind::Keyword, 21, 2, SemanticTokenKind::Parameter),
        ];
        for rich in [&rich[..], &[]] {
            let colour = |col| colour_at(col, &spans, rich, theme.ink(), &ink);
            for col in 0..40 {
                let (is, columns) = colour(col);
                assert!(columns.contains(&col), "{col} in {columns:?}");
                for other in columns.start..columns.end.min(40) {
                    assert_eq!(colour(other).0, is, "{col} and {other}");
                }
            }
        }
        assert_ne!(colour_at(6, &spans, &rich, theme.ink(), &ink).0, theme.ink());
    }
}

impl CodeEditor {
    pub(super) fn editor_font(&self, font: &Font) -> Font {
        let mut cache = self.code_font.borrow_mut();
        if let Some((source, code)) = cache.as_ref()
            && (font.id() == source.id() || font.id() == code.id())
        {
            return code.clone();
        }
        let code = font.with_features(self.font_features.clone());
        *cache = Some((font.clone(), code.clone()));
        code
    }
    pub(super) fn shaped_row(
        &self,
        font: &Font,
        line: usize,
        start: usize,
        end: usize,
        ime: Option<Range<usize>>,
        origin: f32,
    ) -> Row {
        let text = self.doc.line_at(line);
        let caret = self.doc.caret();
        let inside = |p: TextPosition| {
            p.line == line
                && p.column >= start
                && (p.column < end || (p.column == end && end == text.len()))
        };
        let split = (self.split_ligatures_at_caret && inside(caret))
            .then(|| caret.column - start)
            .or_else(|| {
                self.services()
                    .line_inlays(line)
                    .iter()
                    .find(|h| inside(h.position))
                    .map(|h| h.position.column - start)
            });
        let mut options = self.text_options(None);
        // Wrapping cuts a paragraph into rows, not independent bidi paragraphs.
        // Cache the base level across every visible continuation of a long line.
        if start != 0 || end != text.len() {
            let version = self.doc.version();
            let rtl = match self.paragraph_direction.get() {
                Some((v, l, rtl)) if v == version && l == line => rtl,
                _ => {
                    let rtl =
                        !text.is_ascii() && font.layout_shared(text, self.font_px, &options).rtl;
                    self.paragraph_direction.set(Some((version, line, rtl)));
                    rtl
                }
            };
            options.direction = if rtl {
                horizon_graphics::TextDirection::Rtl
            } else {
                horizon_graphics::TextDirection::Ltr
            };
        }
        let layout = font.layout_at_caret(&text[start..end], self.font_px, &options, split);
        let mut gaps = Vec::new();
        let mut gap = |col: usize, width: f32, side: horizon_graphics::Affinity| {
            gaps.push((layout.x_at(col - start, side), col, width, side));
        };
        for h in self
            .services()
            .line_inlays(line)
            .iter()
            .filter(|h| inside(h.position))
        {
            gap(
                h.position.column,
                crate::editor_services::inlay_pill_total_width(font, self.font_px, h),
                Default::default(),
            );
        }
        for edit in self.inline_diffs(line, start, end) {
            gap(
                edit.end.column,
                font.layout_shared(&edit.text, self.font_px, &self.text_options(None))
                    .size
                    .x,
                Default::default(),
            );
        }
        let mut preedit_gap = None;
        if inside(caret) || ime.is_some() {
            let preview = if let Some(part) = ime {
                Some(&self.composition_text[part])
            } else if !self.composition_text.is_empty() {
                None
            } else if self.services.completions().is_empty() {
                self.services
                    .inline_completion()
                    .and_then(|i| i.text.lines().next())
            } else {
                None
            };
            if let Some(text) = preview {
                let width = font
                    .layout_shared(text, self.font_px, &self.text_options(None))
                    .size
                    .x;
                preedit_gap = Some((
                    layout.x_at(caret.column - start, self.affinity(caret)),
                    width,
                ));
                gap(caret.column, width, self.affinity(caret));
            }
        }
        gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((x, _)) = &mut preedit_gap {
            *x += origin
                + gaps
                    .iter()
                    .take_while(|g| g.0 < *x)
                    .map(|g| g.2)
                    .sum::<f32>();
        }
        Row {
            preedit_gap,
            layout,
            origin,
            start,
            gaps,
        }
    }
}

/// How wide every printable ASCII character and every space of a tab is, when that is the same for
/// all of them, whatever stands next to them. `None` for a font whose lines have to be shaped to
/// know how wide they are.
pub(super) fn monospace_cell(font: &Font, px: f32, options: &TextOptions) -> Option<f32> {
    let width = |text: &str| font.layout_shared(text, px, options).size.x;
    let cell = width("M");
    if !(cell.is_finite() && cell > 0.) {
        return None;
    }
    let fits = |text: &str, cells: f32| (width(text) - cells * cell).abs() < 0.01 * cell;
    // Each character for itself, with a space between so no two of them become a ligature.
    let mut apart = String::new();
    let mut together = String::new();
    for c in '!'..='~' {
        apart.push(c);
        apart.push(' ');
        together.push(c);
    }
    let single = font.layout_shared(&apart, px, options);
    (single
        .glyphs
        .iter()
        .all(|glyph| (glyph.advance - cell).abs() < 0.001 * cell)
        && fits(&apart, (together.len() * 2 - 1) as f32)
        && fits(&together, together.len() as f32)
        && fits("a -> b => c != d <= e >= f == g :: h // i ... fi", 48.)
        && fits("\tb", options.tab_width + 1.))
    .then_some(cell)
}

/// How many cells of [`monospace_cell`] a line takes, without the spaces at its end as in
/// [`TextLayout::size`]. `None` when there is more in it than printable ASCII and tabs.
pub(super) fn cells_of(text: &str, tab_size: usize) -> Option<usize> {
    let text = text.trim_end_matches([' ', '\t']).as_bytes();
    let indent = text.iter().take_while(|&&byte| byte == b'\t').count();
    let text = &text[indent..];
    // One loop without a branch in it, since most lines have no tab after their first word.
    let (mut tabs, mut other) = (0, false);
    for &byte in text {
        tabs += usize::from(byte == b'\t');
        other |= !matches!(byte, b' '..=b'~' | b'\t');
    }
    if other {
        return None;
    }
    let cells = if tabs == 0 {
        text.len()
    } else {
        text.iter().fold(0, |cells, &byte| cells + if byte == b'\t' { tab_size - cells % tab_size } else { 1 })
    };
    Some(indent * tab_size + cells)
}

#[cfg(test)]
mod width_tests {
    use super::*;

    #[test]
    fn counted_widths_are_the_shaped_ones() {
        let font = Font::mono();
        let options = TextOptions {
            wrap: TextWrap::None,
            tab_width: 4.,
            ..TextOptions::default()
        };
        for px in [11., 13., 14.5, 27.] {
            let cell = monospace_cell(&font, px, &options).expect("a monospaced font");
            for text in [
                "",
                "    ",
                "let x = 1;",
                "\t\tif a != b && c >= d { return a -> b; } // ...  ",
                "    fn first_office(files: &[File]) => \"fi ffi www\" /* 0xff */;\t",
                "a\tb\tc",
                "\tname\tfour\tseven77\tx",
            ] {
                let cells = cells_of(text, 4).expect("plain text");
                let shaped = font.layout_shared(text, px, &options).size.x;
                assert!(
                    (cells as f32 * cell - shaped).abs() < 0.05,
                    "{text:?} at {px}: {cells} cells of {cell}, shaped {shaped}"
                );
            }
        }
    }

    #[test]
    fn other_text_and_other_fonts_are_shaped() {
        assert_eq!(cells_of("let ä = 1;", 4), None);
        assert_eq!(cells_of("a\u{7f}", 4), None);
        assert_eq!(cells_of("日本", 4), None);
        let options = TextOptions::default();
        assert_eq!(monospace_cell(&Font::default(), 14., &options), None);
    }

    #[test]
    fn a_long_file_scrolls_as_far_as_its_widest_line() {
        let mut lines: Vec<String> = (0..3000).map(|i| format!("let x{i} = {i};")).collect();
        lines[2000] = "x".repeat(300);
        lines[2001] = "日本".repeat(40);
        let mut ed = CodeEditor::new(lines.join("\n"));
        let font = ed.editor_font(&Font::mono());
        let options = ed.text_options(None);
        let shaped = |text: &str| font.layout_shared(text, ed.font_px, &options).size.x;
        let (long, wide) = (shaped(&lines[2000]), shaped(&lines[2001]));
        assert!((ed.cached_max_line_px(&font) - long.max(wide) - 40.).abs() < 0.1);
        // And follows an edit of the line that was the widest.
        ed.document_mut()
            .set_caret(TextPosition::new(2000, 0), TextPosition::new(2000, 0));
        ed.insert_text("yy");
        let longer = font
            .layout_shared(&format!("yy{}", lines[2000]), ed.font_px, &options)
            .size
            .x;
        assert!((ed.cached_max_line_px(&font) - longer.max(wide) - 40.).abs() < 0.1);
    }
}
