//! The card that says what a name is, over its line.
use horizon_input::ScrollUnit;

use super::*;

const WIDEST: f32 = 520.0;
const TALLEST: f32 = 300.0;
const PAD: Vec2 = Vec2::new(10.0, 8.0);
const BUTTON: f32 = 24.0;
const TEXT: f32 = 12.5;

impl EditorServices {
    pub(super) fn paint_hover(
        &self,
        ctx: &mut Paint<'_>,
        anchor: Vec2,
        line_h: f32,
        container: Rect,
        code_top: f32,
    ) {
        let Some(hover) = &self.hover else {
            return;
        };
        // The font of the editor is the one of the code, what is said about it is in the other.
        let (mono, theme, small) = (ctx.font, ctx.theme, Font::ui());
        let doc = &self.hover_doc;
        let most = (WIDEST.min(container.width - 16.0) - 2.0 * PAD.x).max(120.0);
        let mut width = doc.card_width(most, &small, mono, theme).max(60.0);
        let mut foot = 0.0;
        if !hover.action.is_empty() {
            foot = BUTTON + PAD.y;
            width = width
                .max(small.measure(&hover.action, TEXT).x + 20.0)
                .min(most);
        }
        let text_h = doc.measure_card(width, &small, mono, theme);
        let size = Vec2::new(width, text_h.min(TALLEST) + foot) + 2.0 * PAD;
        let mut card = over_line(anchor, size, line_h, container, code_top);
        if let Some(room) = self.keep_clear.get() {
            card = rect_clear_of(card, anchor, line_h, container, room);
        }
        let c = &mut *ctx.canvas;
        c.shadow(card, 8.0, 18.0, Color::BLACK.with_alpha(0.32));
        c.rounded_rect(card, 8.0, theme.elevated);
        c.stroke_rect(card, 8.0, 1.0, theme.border);
        let page = Rect::new(
            card.x + PAD.x,
            card.y + PAD.y,
            width,
            (card.height - foot - 2.0 * PAD.y).max(0.0),
        );
        let most = (text_h - page.height).max(0.0);
        let scroll = self.hover_scroll.get().min(most);
        self.hover_scroll.set(scroll);
        c.clipped(page, |c| {
            let area = Rect::new(page.x, page.y - scroll, page.width, page.height);
            doc.paint_card(c, area, &small, mono, theme);
        });
        if most > 0.5 {
            let tall = (page.height * page.height / text_h).max(18.0);
            let down = (page.height - tall) * scroll / most;
            let thumb = Rect::new(card.right() - 6.0, page.y + down, 3.0, tall);
            c.rounded_rect(thumb, 1.5, theme.text.with_alpha(0.28));
        }
        let mut button = Rect::ZERO;
        if !hover.action.is_empty() {
            let text = small.measure(&hover.action, TEXT).x;
            let top = card.bottom() - BUTTON - PAD.y;
            button = Rect::new(page.x, top, (text + 20.0).min(width), BUTTON);
            c.rounded_rect(button, 5.0, theme.accent);
            let down = (BUTTON - small.line_height(TEXT)) * 0.5;
            let at = Vec2::new(button.x + 10.0, button.y + down);
            c.text(&small, &hover.action, at, TEXT, theme.on_accent);
        }
        self.hover_card.set((card, button));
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
        let small = Font::ui();
        let most = (WIDEST.min(container.width - 16.0) - 2.0 * PAD.x).max(120.0);
        let row_h = small.line_height(TEXT).max(16.0);
        let mut lines = wrap_text_with_font(&small, &diag.message, TEXT, most);
        lines.truncate(9);
        let widest = lines.iter().map(|line| small.measure(line, TEXT).x);
        let width = widest.fold(0.0, f32::max);
        let size = Vec2::new(width, lines.len() as f32 * row_h) + 2.0 * PAD;
        let card = over_line(anchor, size, line_h, container, code_top);
        let (c, theme) = (&mut *ctx.canvas, ctx.theme);
        c.shadow(card, 8.0, 18.0, Color::BLACK.with_alpha(0.32));
        c.rounded_rect(card, 8.0, theme.elevated);
        c.stroke_rect(
            card,
            8.0,
            1.0,
            severity_color(diag.severity).with_alpha(0.6),
        );
        for (row, line) in lines.iter().enumerate() {
            let at = Vec2::new(card.x + PAD.x, card.y + PAD.y + row as f32 * row_h);
            c.text(&small, line, at, TEXT, theme.text);
        }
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
                let row = 18.0;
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
