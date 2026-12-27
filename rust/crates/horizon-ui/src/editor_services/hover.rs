//! The card that says what a name is, over its line.
use horizon_input::ScrollUnit;

use super::*;

const WIDEST: f32 = 560.0;
const TALLEST: f32 = 300.0;
const PAD: Vec2 = Vec2::new(14.0, 11.0);
const ROUND: f32 = 8.0;
const TEXT: f32 = 14.0;
/// The sign of a problem, and from its left edge to the words beside it.
const SIGN: f32 = 16.0;
const WORDS_AT: f32 = SIGN + 10.0;
/// Between the problem and what is said about the name, with a line in the middle.
const APART: f32 = 21.0;
const FOOT: f32 = 40.0;
const BUTTON: f32 = 28.0;

/// The parts of a card. Each may be missing, but not all of them.
#[derive(Clone, Copy, Default)]
struct Parts<'a> {
    problem: Option<&'a Problem>,
    text: Option<&'a crate::MarkdownDoc>,
    action: &'a str,
    keys: &'a [(String, String)],
    source: &'a str,
}

/// A problem in lines, for the width there is.
struct Lines {
    title: Vec<String>,
    says: Vec<String>,
    size: Vec2,
}

fn lines_of(problem: &Problem, most: f32) -> Lines {
    let (font, title_font) = (Font::ui(), Font::ui().semibold());
    let most = most - WORDS_AT;
    let title = wrap_text_with_font(&title_font, &problem.title, TEXT, most);
    let says = wrap_text_with_font(&font, &problem.says, SMALL, most);
    let wide = |lines: &[String], font: &Font, px| lines.iter().map(|line| font.measure(line, px).x).fold(0.0, f32::max);
    let width = wide(&title, &title_font, TEXT).max(wide(&says, &font, SMALL));
    let height = title.len() as f32 * font.line_height(TEXT) + says.len() as f32 * font.line_height(SMALL);
    let size = Vec2::new(WORDS_AT + width.ceil(), height + if says.is_empty() { 0.0 } else { 2.0 });
    Lines { title, says, size }
}

impl EditorServices {
    pub(super) fn paint_hover(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect, code_top: f32) {
        let Some(hover) = &self.hover else {
            return;
        };
        let parts = Parts {
            problem: hover.problem.as_ref(),
            text: Some(&self.hover_doc).filter(|_| !hover.contents.is_empty()),
            action: &hover.action,
            keys: &hover.keys,
            source: &hover.source,
        };
        self.hover_card.set(self.paint_over_line(ctx, anchor, line_h, container, code_top, parts));
    }

    /// What is wrong with the caret's line, when its message has no room after the text.
    pub(super) fn paint_diagnostic(
        &self,
        ctx: &mut Paint<'_>,
        anchor: Vec2,
        line_h: f32,
        container: Rect,
        code_top: f32,
        diag: &DiagnosticDecoration,
    ) {
        let problem = Problem::new(diag.severity, &diag.message, "");
        let parts = Parts { problem: Some(&problem), ..Parts::default() };
        self.paint_over_line(ctx, anchor, line_h, container, code_top, parts);
    }

    /// Paints a card and returns where it is, and where its button is.
    fn paint_over_line(&self, ctx: &mut Paint<'_>, anchor: Vec2, line_h: f32, container: Rect, code_top: f32, parts: Parts<'_>) -> (Rect, Rect) {
        // The font of the editor is the one of the code, what is said about it is in the other.
        let (mono, theme, small) = (ctx.font, ctx.theme, Font::ui());
        let most = (WIDEST.min(container.width - 16.0) - 2.0 * PAD.x).max(160.0);
        let problem = parts.problem.map(|problem| (problem, lines_of(problem, most)));
        let mut width = problem.as_ref().map_or(60.0, |(_, lines)| lines.size.x);
        if let Some(text) = parts.text {
            width = width.max(text.card_width(most, &small, mono, theme));
        }
        let button_w = if parts.action.is_empty() { 0.0 } else { small.measure(parts.action, TEXT).x + 24.0 };
        let source_w = small.measure(parts.source, SMALL).x;
        let mut foot_w = button_w + source_w + if button_w > 0.0 { BETWEEN_KEYS } else { 0.0 };
        for (keys, does) in parts.keys {
            foot_w += width_of_key(&small, keys, does).0 + BETWEEN_KEYS;
        }
        let foot = if foot_w > 0.0 { FOOT } else { 0.0 };
        let width = width.max(foot_w).min(most);

        let problem_h = problem.as_ref().map_or(0.0, |(_, lines)| lines.size.y);
        let text_h = parts.text.map_or(0.0, |text| text.measure_card(width, &small, mono, theme));
        let between = if problem.is_some() && parts.text.is_some() { APART } else { 0.0 };
        let whole = problem_h + between + text_h;
        let size = Vec2::new(width + 2.0 * PAD.x, whole.min(TALLEST) + 2.0 * PAD.y + foot);
        let mut card = over_line(anchor, size, line_h, container, code_top);
        if let Some(room) = self.keep_clear.get() {
            card = rect_clear_of(card, anchor, line_h, container, room);
        }

        let c = &mut *ctx.canvas;
        c.shadow(card, ROUND, 18.0, Color::BLACK.with_alpha(0.32));
        c.rounded_rect(card, ROUND, theme.elevated);
        c.stroke_rect(card, ROUND, 1.0, theme.border);
        let page = Rect::new(card.x + PAD.x, card.y + PAD.y, width, (card.height - foot - 2.0 * PAD.y).max(0.0));
        let beyond = (whole - page.height).max(0.0);
        let scroll = self.hover_scroll.get().min(beyond);
        self.hover_scroll.set(scroll);
        c.clipped(page, |c| {
            let top = page.y - scroll;
            if let Some((problem, lines)) = &problem {
                paint_problem(c, theme, Vec2::new(page.x, top), problem.severity, lines);
            }
            if between > 0.0 {
                let line = Rect::new(page.x, (top + problem_h + between * 0.5).floor(), width, 1.0);
                c.fill_rect(line, theme.hairline());
            }
            if let Some(text) = parts.text {
                let top = top + problem_h + between;
                text.paint_card(c, Rect::new(page.x, top, width, page.height), &small, mono, theme);
            }
        });
        if beyond > 0.5 {
            let tall = (page.height * page.height / whole).max(18.0);
            let down = (page.height - tall) * scroll / beyond;
            let thumb = Rect::new(card.right() - 6.0, page.y + down, 3.0, tall);
            c.rounded_rect(thumb, 1.5, theme.text.with_alpha(0.28));
        }
        if foot == 0.0 {
            return (card, Rect::ZERO);
        }

        let foot = Rect::new(card.x, card.bottom() - foot, card.width, foot);
        c.fill_rect(Rect::new(foot.x + 1.0, foot.y, foot.width - 2.0, 1.0), theme.hairline());
        let middle = |px: f32| foot.y + (foot.height - small.line_height(px)) * 0.5;
        let mut button = Rect::ZERO;
        let mut x = page.x;
        if button_w > 0.0 {
            button = Rect::new(x, foot.center().y - BUTTON * 0.5, button_w.min(width), BUTTON);
            c.rounded_rect(button, 6.0, theme.accent);
            c.text(&small, parts.action, Vec2::new(button.x + 12.0, middle(TEXT)), TEXT, theme.on_accent);
            x = button.right() + BETWEEN_KEYS;
        }
        let mut end = page.right();
        if source_w > 0.0 && x + source_w <= end {
            end -= source_w;
            c.text(&small, parts.source, Vec2::new(end, middle(SMALL)), SMALL, theme.muted);
        } else {
            // Without a source behind them the keys may go to the edge.
            end += BETWEEN_KEYS;
        }
        let keys = parts.keys.iter().map(|(keys, does)| (keys.as_str(), does.as_str()));
        paint_keys(c, theme, foot, x, end, keys);
        (card, button)
    }

    /// The wheel over the card moves its text and leaves the code where it is.
    pub(super) fn hover_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                self.pointer = pointer.position;
                false
            }
            InputEvent::Scroll(scroll) if self.popup == PopupKind::Hover => {
                if !self.hover_card().is_some_and(|c| c.contains(self.pointer)) {
                    return false;
                }
                let row = 20.0;
                let by = match scroll.unit {
                    ScrollUnit::Lines => scroll.delta.y * 3.0 * row,
                    ScrollUnit::Pixels => scroll.delta.y,
                    ScrollUnit::Pages => scroll.delta.y * TALLEST,
                };
                self.hover_scroll
                    .set((self.hover_scroll.get() - by).max(0.0));
                ctx.consume();
                ctx.redraw();
                true
            }
            _ => false,
        }
    }
}

fn paint_problem(c: &mut Canvas, theme: &crate::Theme, at: Vec2, severity: DiagnosticSeverity, lines: &Lines) {
    let (font, title_font) = (Font::ui(), Font::ui().semibold());
    let (sign, ink) = match severity {
        DiagnosticSeverity::Error => ("error", theme.danger),
        DiagnosticSeverity::Warning => ("warning", severity_color(severity)),
        DiagnosticSeverity::Information => ("info", severity_color(severity)),
        DiagnosticSeverity::Hint => ("lightbulb", severity_color(severity)),
    };
    let row = font.line_height(TEXT);
    if let Some(sign) = crate::display::codicon_char(sign) {
        let place = Rect::new(at.x, at.y + (row - SIGN) * 0.5, SIGN, SIGN);
        crate::display::draw_codicon(c, sign, place, ink, 1.0);
    }
    let mut y = at.y;
    for line in &lines.title {
        c.text(&title_font, line, Vec2::new(at.x + WORDS_AT, y), TEXT, theme.text);
        y += row;
    }
    y += 2.0;
    for line in &lines.says {
        c.text(&font, line, Vec2::new(at.x + WORDS_AT, y), SMALL, theme.muted);
        y += font.line_height(SMALL);
    }
}

/// Where a card goes that belongs to the line which ends at `anchor`: over it, so that it covers nothing
/// of what comes next, and under it where there is no room over the code.
fn over_line(anchor: Vec2, size: Vec2, line_h: f32, container: Rect, code_top: f32) -> Rect {
    let over = anchor.y - line_h - size.y - 2.0;
    let y = if over >= code_top.max(container.y + 4.0) {
        over
    } else {
        (anchor.y + 2.0).min((container.bottom() - size.y - 4.0).max(container.y + 4.0))
    };
    let x = (anchor.x - PAD.x)
        .min(container.right() - size.x - 6.0)
        .max(container.x + 6.0);
    Rect::new(x, y, size.x, size.y)
}
