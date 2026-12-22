//! Root diff rendering helper supporting unified and side-by-side layouts with intra-line spans.

use crate::Theme;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

/// Classification of a diff line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Context,
    Added,
    Deleted,
    Header,
    /// Subtle filler row placed opposite an unmatched addition or deletion in side-by-side mode.
    Filler,
}

/// Byte span within a line's text emphasized as an intra-line change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiffSpan {
    pub start: usize,
    pub end: usize,
}

impl DiffSpan {
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// One row of a unified diff view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
    pub emphasis: Vec<DiffSpan>,
}

impl DiffLine {
    #[must_use]
    pub fn context(old_line: u32, new_line: u32, text: impl Into<String>) -> Self {
        Self {
            kind: DiffLineKind::Context,
            old_line: Some(old_line),
            new_line: Some(new_line),
            text: text.into(),
            emphasis: Vec::new(),
        }
    }

    #[must_use]
    pub fn added(new_line: u32, text: impl Into<String>) -> Self {
        Self {
            kind: DiffLineKind::Added,
            old_line: None,
            new_line: Some(new_line),
            text: text.into(),
            emphasis: Vec::new(),
        }
    }

    #[must_use]
    pub fn deleted(old_line: u32, text: impl Into<String>) -> Self {
        Self {
            kind: DiffLineKind::Deleted,
            old_line: Some(old_line),
            new_line: None,
            text: text.into(),
            emphasis: Vec::new(),
        }
    }

    #[must_use]
    pub fn header(text: impl Into<String>) -> Self {
        Self {
            kind: DiffLineKind::Header,
            old_line: None,
            new_line: None,
            text: text.into(),
            emphasis: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_emphasis(mut self, emphasis: Vec<DiffSpan>) -> Self {
        self.emphasis = emphasis;
        self
    }
}

/// Paired left/right row for side-by-side diff rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideBySideRow {
    pub left: Option<DiffLine>,
    pub right: Option<DiffLine>,
}

/// Display layout mode for [`DiffHunkView`] and [`paint_diff_rows`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffMode {
    #[default]
    Unified,
    SideBySide,
}

/// Stateless configuration + rows for painting a diff hunk cleanly.
#[derive(Clone, Debug, Default)]
pub struct DiffHunkView {
    pub lines: Vec<DiffLine>,
    pub mode: DiffMode,
    pub code_px: f32,
}

impl DiffHunkView {
    #[must_use]
    pub fn new(lines: Vec<DiffLine>) -> Self {
        Self {
            lines,
            mode: DiffMode::Unified,
            code_px: crate::theme::TypeScale::DEFAULT.code.size,
        }
    }

    #[must_use]
    pub fn with_mode(mut self, mode: DiffMode) -> Self {
        self.mode = mode;
        self
    }

    #[must_use]
    pub fn with_code_px(mut self, px: f32) -> Self {
        if px.is_finite() && px >= 8.0 {
            self.code_px = px;
        }
        self
    }

    /// Pairs consecutive deleted/added runs into side-by-side rows, emitting filler slots for leftovers.
    #[must_use]
    pub fn pair_side_by_side(lines: &[DiffLine]) -> Vec<SideBySideRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            match lines[i].kind {
                DiffLineKind::Header => {
                    rows.push(SideBySideRow {
                        left: Some(lines[i].clone()),
                        right: None,
                    });
                    i += 1;
                }
                DiffLineKind::Deleted => {
                    let del_start = i;
                    while i < lines.len() && lines[i].kind == DiffLineKind::Deleted {
                        i += 1;
                    }
                    let add_start = i;
                    while i < lines.len() && lines[i].kind == DiffLineKind::Added {
                        i += 1;
                    }
                    let dels = &lines[del_start..add_start];
                    let adds = &lines[add_start..i];
                    let pairs = dels.len().max(adds.len());
                    for k in 0..pairs {
                        let (mut l, mut r) = (dels.get(k).cloned(), adds.get(k).cloned());
                        if let (Some(ld), Some(ra)) = (&mut l, &mut r) {
                            if ld.emphasis.is_empty() && ra.emphasis.is_empty() {
                                let (le, re) = compute_intraline_spans(&ld.text, &ra.text);
                                ld.emphasis = le;
                                ra.emphasis = re;
                            }
                        }
                        rows.push(SideBySideRow { left: l, right: r });
                    }
                }
                DiffLineKind::Added => {
                    rows.push(SideBySideRow {
                        left: None,
                        right: Some(lines[i].clone()),
                    });
                    i += 1;
                }
                DiffLineKind::Context | DiffLineKind::Filler => {
                    rows.push(SideBySideRow {
                        left: Some(lines[i].clone()),
                        right: Some(lines[i].clone()),
                    });
                    i += 1;
                }
            }
        }
        rows
    }

    /// Total painted height in pixels.
    #[must_use]
    pub fn height(&self, mono: &Font) -> f32 {
        let row_h = mono.line_height(self.code_px).ceil().max(18.0);
        let count = match self.mode {
            DiffMode::Unified => self.lines.len(),
            DiffMode::SideBySide => Self::pair_side_by_side(&self.lines).len(),
        };
        count as f32 * row_h
    }

    /// Paints this hunk inside `rect`.
    pub fn paint(&self, canvas: &mut Canvas, rect: Rect, mono: &Font, theme: &Theme) {
        paint_diff_rows(canvas, rect, mono, theme, &self.lines, self.mode, self.code_px);
    }
}

/// Computes common-prefix / common-suffix intra-line changed spans between two lines.
#[must_use]
pub fn compute_intraline_spans(old: &str, new: &str) -> (Vec<DiffSpan>, Vec<DiffSpan>) {
    if old == new {
        return (Vec::new(), Vec::new());
    }
    let old_b = old.as_bytes();
    let new_b = new.as_bytes();
    let mut prefix = 0usize;
    let max_pre = old_b.len().min(new_b.len());
    while prefix < max_pre && old_b[prefix] == new_b[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!old.is_char_boundary(prefix) || !new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut old_end = old_b.len();
    let mut new_end = new_b.len();
    while old_end > prefix && new_end > prefix && old_b[old_end - 1] == new_b[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    while old_end < old_b.len() && !old.is_char_boundary(old_end) {
        old_end += 1;
    }
    while new_end < new_b.len() && !new.is_char_boundary(new_end) {
        new_end += 1;
    }
    let oe = if old_end > prefix {
        vec![DiffSpan::new(prefix, old_end)]
    } else {
        Vec::new()
    };
    let ne = if new_end > prefix {
        vec![DiffSpan::new(prefix, new_end)]
    } else {
        Vec::new()
    };
    (oe, ne)
}

/// Paints unified or side-by-side diff rows inside `rect` with dual/single line-number gutters,
/// `success @ 0.14` / `danger @ 0.14` bands, and `0.28` alpha intra-line changed-token emphasis.
pub fn paint_diff_rows(
    canvas: &mut Canvas,
    rect: Rect,
    mono: &Font,
    theme: &Theme,
    lines: &[DiffLine],
    mode: DiffMode,
    code_px: f32,
) {
    if rect.is_empty() || lines.is_empty() {
        return;
    }
    let row_h = mono.line_height(code_px).ceil().max(18.0);
    let digit_w = mono.measure("0", (code_px - 1.0).max(10.0)).x.max(6.0);
    let max_num = lines
        .iter()
        .flat_map(|l| [l.old_line.unwrap_or(0), l.new_line.unwrap_or(0)])
        .max()
        .unwrap_or(1);
    let digits = max_num.to_string().len().max(2) as f32;
    let num_col_w = (digits * digit_w + 12.0).ceil();

    let add_bg = theme.success.with_alpha(0.14);
    let add_hi = theme.success.with_alpha(0.28);
    let del_bg = theme.danger.with_alpha(0.14);
    let del_hi = theme.danger.with_alpha(0.28);
    let filler_bg = theme.text.with_alpha(0.03);
    let num_px = (code_px - 1.5).max(10.0);

    canvas.clipped(rect, |canvas| match mode {
        DiffMode::Unified => {
            let gutter_w = num_col_w * 2.0 + 18.0;
            let mut y = rect.y;
            for line in lines {
                if y + row_h < rect.y {
                    y += row_h;
                    continue;
                }
                if y > rect.bottom() {
                    break;
                }
                let row = Rect::new(rect.x, y, rect.width, row_h);
                let (bg, hi, sign, sign_color) = match line.kind {
                    DiffLineKind::Added => (Some(add_bg), add_hi, "+", theme.success),
                    DiffLineKind::Deleted => (Some(del_bg), del_hi, "-", theme.danger),
                    DiffLineKind::Header => (Some(theme.raised()), Color::TRANSPARENT, "", theme.text_dim()),
                    DiffLineKind::Filler => (Some(filler_bg), Color::TRANSPARENT, "", theme.text_faint()),
                    DiffLineKind::Context => (None, Color::TRANSPARENT, " ", theme.text_faint()),
                };
                if let Some(fill) = bg {
                    canvas.fill_rect(row, fill);
                }
                let ty = y + (row_h - mono.line_height(code_px)) * 0.5;
                if line.kind != DiffLineKind::Header {
                    let ny = y + (row_h - mono.line_height(num_px)) * 0.5;
                    if let Some(old_n) = line.old_line {
                        let s = old_n.to_string();
                        let w = mono.measure(&s, num_px).x;
                        canvas.text(
                            mono,
                            &s,
                            Vec2::new(rect.x + num_col_w - 6.0 - w, ny),
                            num_px,
                            theme.text_faint(),
                        );
                    }
                    if let Some(new_n) = line.new_line {
                        let s = new_n.to_string();
                        let w = mono.measure(&s, num_px).x;
                        canvas.text(
                            mono,
                            &s,
                            Vec2::new(rect.x + num_col_w * 2.0 - 6.0 - w, ny),
                            num_px,
                            theme.text_faint(),
                        );
                    }
                    if !sign.is_empty() {
                        canvas.text(
                            mono,
                            sign,
                            Vec2::new(rect.x + num_col_w * 2.0 + 4.0, ty),
                            code_px,
                            sign_color,
                        );
                    }
                    let tx = rect.x + gutter_w;
                    paint_emphasis(canvas, mono, &line.text, &line.emphasis, tx, y, row_h, code_px, hi);
                    canvas.text(mono, &line.text, Vec2::new(tx, ty), code_px, theme.text);
                } else {
                    canvas.text(
                        mono,
                        &line.text,
                        Vec2::new(rect.x + 10.0, ty),
                        num_px,
                        theme.text_dim(),
                    );
                }
                y += row_h;
            }
        }
        DiffMode::SideBySide => {
            let pairs = DiffHunkView::pair_side_by_side(lines);
            let half_w = (rect.width * 0.5).floor();
            let gutter_w = num_col_w + 18.0;
            let mut y = rect.y;
            for pair in &pairs {
                if y > rect.bottom() {
                    break;
                }
                if pair.left.as_ref().is_some_and(|l| l.kind == DiffLineKind::Header) {
                    let row = Rect::new(rect.x, y, rect.width, row_h);
                    canvas.fill_rect(row, theme.raised());
                    let ty = y + (row_h - mono.line_height(num_px)) * 0.5;
                    canvas.text(
                        mono,
                        &pair.left.as_ref().unwrap().text,
                        Vec2::new(rect.x + 10.0, ty),
                        num_px,
                        theme.text_dim(),
                    );
                    y += row_h;
                    continue;
                }
                let left_rect = Rect::new(rect.x, y, half_w, row_h);
                let right_rect = Rect::new(rect.x + half_w, y, rect.width - half_w, row_h);
                paint_half(
                    canvas,
                    left_rect,
                    pair.left.as_ref(),
                    false,
                    num_col_w,
                    gutter_w,
                    mono,
                    theme,
                    code_px,
                    num_px,
                    add_bg,
                    add_hi,
                    del_bg,
                    del_hi,
                    filler_bg,
                );
                paint_half(
                    canvas,
                    right_rect,
                    pair.right.as_ref(),
                    true,
                    num_col_w,
                    gutter_w,
                    mono,
                    theme,
                    code_px,
                    num_px,
                    add_bg,
                    add_hi,
                    del_bg,
                    del_hi,
                    filler_bg,
                );
                canvas.fill_rect(Rect::new(rect.x + half_w, y, 1.0, row_h), theme.hairline());
                y += row_h;
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_half(
    canvas: &mut Canvas,
    rect: Rect,
    line: Option<&DiffLine>,
    is_right: bool,
    num_col_w: f32,
    gutter_w: f32,
    mono: &Font,
    theme: &Theme,
    code_px: f32,
    num_px: f32,
    add_bg: Color,
    add_hi: Color,
    del_bg: Color,
    del_hi: Color,
    filler_bg: Color,
) {
    let Some(line) = line else {
        canvas.fill_rect(rect, filler_bg);
        return;
    };
    let (bg, hi, sign, sign_color) = match line.kind {
        DiffLineKind::Added => (Some(add_bg), add_hi, "+", theme.success),
        DiffLineKind::Deleted => (Some(del_bg), del_hi, "-", theme.danger),
        DiffLineKind::Filler => (Some(filler_bg), Color::TRANSPARENT, "", theme.text_faint()),
        DiffLineKind::Context | DiffLineKind::Header => (None, Color::TRANSPARENT, " ", theme.text_faint()),
    };
    if let Some(fill) = bg {
        canvas.fill_rect(rect, fill);
    }
    let num = if is_right { line.new_line } else { line.old_line };
    if let Some(n) = num {
        let s = n.to_string();
        let w = mono.measure(&s, num_px).x;
        let ny = rect.y + (rect.height - mono.line_height(num_px)) * 0.5;
        canvas.text(
            mono,
            &s,
            Vec2::new(rect.x + num_col_w - 6.0 - w, ny),
            num_px,
            theme.text_faint(),
        );
    }
    let ty = rect.y + (rect.height - mono.line_height(code_px)) * 0.5;
    if !sign.is_empty() {
        canvas.text(
            mono,
            sign,
            Vec2::new(rect.x + num_col_w + 4.0, ty),
            code_px,
            sign_color,
        );
    }
    let tx = rect.x + gutter_w;
    canvas.clipped(Rect::new(tx, rect.y, (rect.right() - tx).max(0.0), rect.height), |canvas| {
        paint_emphasis(canvas, mono, &line.text, &line.emphasis, tx, rect.y, rect.height, code_px, hi);
        canvas.text(mono, &line.text, Vec2::new(tx, ty), code_px, theme.text);
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_emphasis(
    canvas: &mut Canvas,
    mono: &Font,
    text: &str,
    spans: &[DiffSpan],
    origin_x: f32,
    y: f32,
    row_h: f32,
    code_px: f32,
    color: Color,
) {
    if spans.is_empty() || color.a <= 0.0 {
        return;
    }
    for span in spans {
        let s = span.start.min(text.len());
        let e = span.end.min(text.len());
        if e <= s {
            continue;
        }
        let x0 = origin_x + mono.offset_of(text, s, code_px);
        let x1 = origin_x + mono.offset_of(text, e, code_px);
        if x1 > x0 {
            canvas.rounded_rect(Rect::new(x0, y + 1.0, x1 - x0, (row_h - 2.0).max(2.0)), 3.0, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intraline_spans_isolate_changed_token() {
        let (old_s, new_s) = compute_intraline_spans("let x = 1;", "let x = 42;");
        assert_eq!(old_s, vec![DiffSpan::new(8, 9)]);
        assert_eq!(new_s, vec![DiffSpan::new(8, 10)]);
    }

    #[test]
    fn pair_side_by_side_adds_fillers_for_unmatched_rows() {
        let lines = vec![
            DiffLine::context(1, 1, "a"),
            DiffLine::deleted(2, "old"),
            DiffLine::added(2, "new1"),
            DiffLine::added(3, "new2"),
        ];
        let pairs = DiffHunkView::pair_side_by_side(&lines);
        assert_eq!(pairs.len(), 3);
        assert!(pairs[1].left.is_some() && pairs[1].right.is_some());
        assert!(pairs[2].left.is_none() && pairs[2].right.is_some());
    }
}
