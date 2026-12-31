//! Shared controls for viewport tool panels. The caller assigns actions to the rectangles they return.

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};

use super::parts::{self, Face, Variant};
use super::{Icon, State, height, space, text};
use crate::{Paint, Theme};

/// Draws one row within the visible part of its scrollable body.
pub fn clip_row(ctx: &mut Paint<'_>, area: Rect, draw: impl FnOnce(&mut Paint<'_>)) {
    let (font, theme, bounds, viewport, scale) = (ctx.font, ctx.theme, ctx.bounds, ctx.viewport, ctx.scale);
    let (focused, hovered, pressed, enabled) = (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
    ctx.canvas.clipped(area, |canvas| {
        draw(&mut Paint { canvas, font, theme, bounds, viewport, scale, focused, hovered, pressed, enabled });
    });
}

/// Marks the start of a section in a narrow panel, optionally with a label.
pub fn section(ctx: &mut Paint<'_>, row: Rect, name: &str) {
    ctx.canvas.fill_rect(Rect::new(row.x, row.y, row.width, 1.0), ctx.theme.line());
    if !name.is_empty() {
        let label = Rect::new(row.x, row.y + space::INNER, row.width, height::BADGE);
        parts::word(ctx.canvas, ctx.font, label, name, text::SMALL, ctx.theme.quiet());
    }
}

/// Draws the button for the actions of one item in a list.
pub fn more_button(ctx: &mut Paint<'_>, area: Rect, state: State) {
    parts::button(ctx.canvas, ctx.font, ctx.theme, area, Face::icon(Icon::MORE), Variant::Ghost, state);
}

/// Draws an icon button whose tint reflects whether its toggle or state is active.
pub fn icon_toggle(ctx: &mut Paint<'_>, area: Rect, icon: Icon, active: bool, state: State) {
    let variant = if active { Variant::Lit } else { Variant::Ghost };
    parts::button(ctx.canvas, ctx.font, ctx.theme, area, Face::icon(icon), variant, state);
}

/// Draws a panel title in standard ink, clipped to `area` with an ellipsis if needed.
pub fn title(ctx: &mut Paint<'_>, area: Rect, name: &str) {
    parts::word(ctx.canvas, ctx.font, area, name, text::NAME, ctx.theme.ink());
}

/// Draws a quiet secondary line, clipped to `area` with an ellipsis if needed.
pub fn quiet_line(ctx: &mut Paint<'_>, area: Rect, said: &str) {
    parts::word(ctx.canvas, ctx.font, area, said, text::SIDE, ctx.theme.quiet());
}

/// Draws a compact slider with its value above the track and returns the track rectangle.
pub fn compact_slider(ctx: &mut Paint<'_>, area: Rect, value: &str, share: f32, state: State) -> Rect {
    let half = (area.height * 0.5).max(1.0);
    let label = Rect::new(area.x, area.y, area.width, half);
    let track = Rect::new(area.x, area.y + half, area.width, area.height - half);
    parts::word(ctx.canvas, ctx.font, label, value, text::SMALL, ctx.theme.quiet());
    parts::slider(ctx.canvas, ctx.theme, track, Some(share.clamp(0.0, 1.0)), state);
    track
}

/// Height of the bar drawn by [`progress_row`].
const PROGRESS_BAR: f32 = 5.0;
/// Height of one line of wrapped warning text drawn by [`warning_lines`].
const WARNING_LINE: f32 = 16.0;

/// Draws a label above a progress bar using [`parts::progress`].
pub fn progress_row(ctx: &mut Paint<'_>, area: Rect, label: &str, share: Option<f32>, beat: f32) {
    let heading = Rect::new(area.x, area.y, area.width, height::BADGE);
    parts::word(ctx.canvas, ctx.font, heading, label, text::NAME, ctx.theme.ink());
    let track = Rect::new(area.x, area.y + heading.height + space::INNER, area.width, PROGRESS_BAR);
    parts::progress(ctx.canvas, ctx.theme, track, share, beat);
}

/// Height needed by [`warning_lines`] for `said` wrapped to `width`.
#[must_use]
pub fn warning_height(font: &Font, width: f32, said: &str) -> f32 {
    parts::wrap(font, said, text::SMALL, width).len() as f32 * WARNING_LINE
}

/// Draws a wrapped warning message in small warning ink and returns the height used.
pub fn warning_lines(ctx: &mut Paint<'_>, area: Rect, said: &str) -> f32 {
    let lines = parts::wrap(ctx.font, said, text::SMALL, area.width);
    for (at, line) in lines.iter().enumerate() {
        let row = Rect::new(area.x, area.y + at as f32 * WARNING_LINE, area.width, WARNING_LINE);
        parts::word(ctx.canvas, ctx.font, row, line, text::SMALL, ctx.theme.warning());
    }
    lines.len() as f32 * WARNING_LINE
}

/// Draws a number with a slider and returns the slider and field hit areas.
pub fn number(
    ctx: &mut Paint<'_>, row: Rect, label_width: f32, name: &str, value: &str,
    share: f32, over: impl Fn(Rect) -> State,
) -> (Rect, Rect) {
    let field = Rect::new(row.right() - 58.0, row.y + 2.0, 58.0, row.height - 4.0);
    let track = Rect::new(row.x + label_width, row.y, (field.x - row.x - label_width - space::INNER).max(0.0), row.height);
    parts::word(ctx.canvas, ctx.font, row, name, text::SIDE, ctx.theme.quiet());
    parts::slider(ctx.canvas, ctx.theme, track, Some(share.clamp(0.0, 1.0)), over(track));
    value_field(ctx, field, value, over(field));
    (track, field)
}

/// Draws a number with an action button beside it and returns their hit areas.
pub fn number_action(
    ctx: &mut Paint<'_>, row: Rect, label_width: f32, name: &str, value: &str,
    action: &str, over: impl Fn(Rect) -> State,
) -> (Rect, Rect) {
    let x = row.x + label_width;
    let width = (row.right() - x - space::INNER).max(0.0) * 0.5;
    let field = Rect::new(x, row.y + 2.0, width, row.height - 4.0);
    let button = Rect::new(field.right() + space::INNER, field.y, width, field.height);
    parts::word(ctx.canvas, ctx.font, row, name, text::SIDE, ctx.theme.quiet());
    value_field(ctx, field, value, over(field));
    parts::button(ctx.canvas, ctx.font, ctx.theme, button, Face::text(action), Variant::Secondary, over(button));
    (field, button)
}

fn value_field(ctx: &mut Paint<'_>, field: Rect, value: &str, state: State) {
    let words = field.expand(-space::TIGHT);
    parts::field(ctx.canvas, ctx.theme, field, false, state);
    let value = parts::fit(ctx.font, value, text::SIDE, words.width);
    parts::word(ctx.canvas, ctx.font, words, &value, text::SIDE, ctx.theme.ink());
}

/// Draws the optional label and the segments, then returns the area of the segments.
pub fn pick(
    ctx: &mut Paint<'_>, row: Rect, label: Option<(&str, f32)>, names: &[&str], chosen: usize, pointer: Option<Vec2>,
) -> Rect {
    let mut area = Rect { height: height::BUTTON, ..row };
    if let Some((name, width)) = label {
        parts::word(ctx.canvas, ctx.font, area, name, text::SIDE, ctx.theme.quiet());
        area.x += width;
        area.width -= width;
    }
    parts::segments(ctx.canvas, ctx.font, ctx.theme, area, names, Some(chosen), pointer);
    area
}

/// The height of a row of compact previews, including their names.
pub const SWATCH_ROW: f32 = 64.0;

/// Draws the material previews with their names and returns their hit areas.
pub fn swatches(
    ctx: &mut Paint<'_>, row: Rect, names: &[&str], colors: &[u32], chosen: usize, pointer: Option<Vec2>,
) -> Vec<Rect> {
    let gap = space::TIGHT;
    let width = (row.width - gap * names.len().saturating_sub(1) as f32) / names.len().max(1) as f32;
    names.iter().enumerate().zip(colors).map(|((index, name), color)| {
        let card = Rect::new(row.x + index as f32 * (width + gap), row.y + gap, width, row.height - 2.0 * gap);
        let active = index == chosen;
        let state = State::over(pointer.is_some_and(|point| card.contains(point)));
        parts::field(ctx.canvas, ctx.theme, card, active, state);
        let preview = Rect::new(card.x + 2.0, card.y + 2.0, (card.width - 4.0).max(0.0), card.height - height::BADGE - 2.0);
        let [_, r, g, b] = color.to_be_bytes();
        ctx.canvas.rounded_rect(preview, 3.0, Color::rgba8(r, g, b, 255));
        let words = Rect::new(card.x, preview.bottom(), card.width, height::BADGE);
        let ink = if active { ctx.theme.chosen_ink() } else { ctx.theme.ink() };
        let name = parts::fit(ctx.font, name, text::SMALL, words.width);
        parts::word_in_middle(ctx.canvas, ctx.font, words, &name, text::SMALL, ink);
        card
    }).collect()
}

/// Draws a value that can only be read, with its name on the left and the value at the end of the row.
pub fn readout(ctx: &mut Paint<'_>, row: Rect, name: &str, value: &str) {
    parts::word(ctx.canvas, ctx.font, row, name, text::SMALL, ctx.theme.quiet());
    parts::word_at_end(ctx.canvas, ctx.font, row, value, text::SMALL, ctx.theme.ink());
}

/// A small image in front of a row or in a card, as large as fits into `area`.
pub fn preview(ctx: &mut Paint<'_>, area: Rect, image: &Image) {
    parts::image_in(ctx.canvas, area, image);
}

/// Brief progress text pinned beside the panel actions.
pub fn progress_label(ctx: &mut Paint<'_>, row: Rect, said: &str) {
    parts::word(ctx.canvas, ctx.font, row, said, text::SMALL, ctx.theme.ink());
}

/// Shows where the visible body sits in the whole panel.
pub fn scroll_thumb(ctx: &mut Paint<'_>, body: Rect, total: f32, scroll: f32) {
    let travel = total - body.height;
    if travel > 0.0 && body.height > 0.0 {
        let thumb = (body.height * body.height / total).max(12.0).min(body.height);
        let y = body.y + (body.height - thumb) * (scroll / travel).clamp(0.0, 1.0);
        ctx.canvas.rounded_rect(Rect::new(body.right() - 5.0, y, 2.0, thumb), 1.0, ctx.theme.quiet());
    }
}

/// The quiet accent for outlines other than the one currently edited.
pub fn passive_outline(theme: &Theme) -> Color {
    theme.accent.with_alpha(0.28)
}

/// A short hint centered near the lower edge of a viewport.
pub fn viewport_hint(ctx: &mut Paint<'_>, area: Rect, hint: &str) {
    let room = (area.width - 24.0).max(0.0);
    let label = parts::fit(ctx.font, hint, text::SMALL, room - 16.0);
    let width = (ctx.font.measure(&label, text::SMALL).x + 16.0).min(room);
    if width > 16.0 && area.height >= 36.0 {
        let foot = Rect::new(area.center().x - width * 0.5, area.bottom() - 36.0, width, 26.0);
        parts::plate(ctx.canvas, ctx.theme, foot);
        parts::word(ctx.canvas, ctx.font, foot.expand(-8.0), &label, text::SMALL, ctx.theme.ink());
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::{Canvas, Filter, Font, Image};

    use super::*;

    fn paint_with(draw: impl FnOnce(&mut Paint<'_>)) -> Canvas {
        let mut canvas = Canvas::new();
        let font = Font::ui();
        let theme = Theme::dark();
        let bounds = Rect::new(0.0, 0.0, 320.0, 240.0);
        let mut ctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds,
            viewport: bounds,
            scale: 1.0,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        draw(&mut ctx);
        canvas
    }

    #[test]
    fn title_quiet_line_and_progress_row_each_draw() {
        paint_with(|ctx| {
            let mut drawn = 0;
            let mut grows = |ctx: &Paint<'_>, what| {
                assert!(ctx.canvas.len() > drawn, "{what} draws nothing");
                drawn = ctx.canvas.len();
            };
            title(ctx, Rect::new(10.0, 10.0, 200.0, 20.0), "Import Height Map");
            grows(ctx, "a title");
            quiet_line(ctx, Rect::new(10.0, 32.0, 200.0, 18.0), "terrain.exr · 512 × 512 pixels");
            grows(ctx, "a quiet line");
            progress_row(ctx, Rect::new(10.0, 60.0, 200.0, 40.0), "", Some(0.45), 0.0);
            grows(ctx, "a progress bar without a label");
        });
    }

    #[test]
    fn an_active_toggle_looks_different_and_a_compact_slider_returns_its_track() {
        let toggle = |active| paint_with(|ctx| icon_toggle(ctx, Rect::new(0.0, 0.0, 24.0, 24.0), Icon::EYE, active, State::Rest));
        assert!(!toggle(false).is_empty() && !toggle(true).draws_the_same(&toggle(false)), "an active toggle looks like an inactive one");
        let mut track = Rect::ZERO;
        let slider = paint_with(|ctx| track = compact_slider(ctx, Rect::new(12.0, 20.0, 60.0, 24.0), "75%", 0.75, State::Rest));
        assert_eq!(track, Rect::new(12.0, 32.0, 60.0, 12.0));
        assert!(!slider.is_empty());
    }

    #[test]
    fn warning_lines_wrap_for_narrow_widths_and_preview_fits_image() {
        let message = "The map will stretch to fit this coverage because the aspect ratios differ.";
        let mut narrow_h = 0.0;
        let mut wide_h = 0.0;
        let image = Image::from_rgba(4, 2, vec![255; 4 * 2 * 4], Filter::Linear).unwrap();
        let canvas = paint_with(|ctx| {
            let expected_narrow = warning_height(ctx.font, 120.0, message);
            let expected_wide = warning_height(ctx.font, 600.0, message);
            narrow_h = warning_lines(ctx, Rect::new(0.0, 0.0, 120.0, 80.0), message);
            wide_h = warning_lines(ctx, Rect::new(0.0, 100.0, 600.0, 40.0), message);
            assert_eq!(narrow_h, expected_narrow);
            assert_eq!(wide_h, expected_wide);
            preview(ctx, Rect::new(0.0, 140.0, 100.0, 60.0), &image);
        });
        assert!(narrow_h > wide_h, "narrow warning should wrap into more lines: {narrow_h} vs {wide_h}");
        assert!(wide_h >= WARNING_LINE);
        assert!(!canvas.is_empty());
    }
}
