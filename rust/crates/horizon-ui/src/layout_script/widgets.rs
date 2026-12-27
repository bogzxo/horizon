//! The few things a layout script can say about a component that the real controls have no field for, done around the
//! control rather than in it: which ink its text is written in, whether it is written heavier, where in its box it sits,
//! and art of the skin drawn on its own.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};

use crate::skin::{SkinRenderer, SkinState};
use crate::theme::{Theme, Tone};
use crate::{Action, EventCtx, Paint, Widget};

/// The colour of text in the theme a script picks by name (`ink_role`, `dim`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text,
    Muted,
    Accent,
    OnAccent,
    Danger,
    Success,
    Warning,
    Info,
}

impl Ink {
    /// The ink for a name a script writes (`"muted"`, `"accent"`).
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "default" | "text" | "primary" | "normal" => Ok(Self::Text),
            "muted" | "dim" | "secondary" | "disabled" => Ok(Self::Muted),
            "accent" => Ok(Self::Accent),
            "on_accent" => Ok(Self::OnAccent),
            "danger" | "error" => Ok(Self::Danger),
            "success" => Ok(Self::Success),
            "warning" => Ok(Self::Warning),
            "info" => Ok(Self::Info),
            other => Err(format!(
                "'{other}' is not an ink role (default, muted, accent, success, warning, danger, info, on_accent)."
            )),
        }
    }

    fn of(self, theme: &Theme) -> Color {
        match self {
            Self::Text => theme.ink(),
            Self::Muted => theme.quiet(),
            Self::Accent => theme.accent,
            Self::OnAccent => theme.on_accent,
            Self::Danger => theme.danger,
            Self::Success => theme.success,
            Self::Warning => theme.tone(Tone::Warning),
            Self::Info => theme.tone(Tone::Info),
        }
    }
}

/// A widget with its ink, weight and place in its box set by a script (`dim`, `ink_role`, `bold`, `align`).
/// Everything else is the widget's own.
pub struct Styled<W> {
    pub inner: W,
    /// The colour the widget's text is written in, when not the theme's.
    pub ink: Option<Ink>,
    /// Written heavier: the text is drawn twice, a fraction of a pixel apart.
    pub bold: bool,
    /// Where in its box the widget sits, for one that is given more room than it needs.
    pub align: Option<Origin>,
}

impl<W> Styled<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            ink: None,
            bold: false,
            align: None,
        }
    }

    pub fn inner(&self) -> &W {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.inner
    }
}

impl<W: crate::Widget> Styled<W> {
    fn paint_decorated(&self, ctx: &mut crate::Paint<'_>, fraction: Option<f32>) {
        let mut theme = *ctx.theme;
        if let Some(ink) = self.ink {
            theme.text = ink.of(ctx.theme);
        }
        let mut bounds = ctx.bounds;
        if let Some(align) = self.align.filter(|_| !self.inner.owns_chrome_bounds()) {
            let wanted = self.inner.measure(ctx.font, ctx.bounds.size());
            let room = Vec2::new(
                (ctx.bounds.width - wanted.x).max(0.0),
                (ctx.bounds.height - wanted.y).max(0.0),
            );
            let at = align.factor() * room;
            bounds = Rect::new(
                ctx.bounds.x + at.x,
                ctx.bounds.y + at.y,
                wanted.x.min(ctx.bounds.width),
                wanted.y.min(ctx.bounds.height),
            );
        }
        let passes: &[f32] = if self.bold && !self.inner.owns_chrome_bounds() {
            &[0.0, 0.6]
        } else {
            &[0.0]
        };
        for shift in passes {
            let mut inner = Paint {
                canvas: &mut *ctx.canvas,
                font: ctx.font,
                theme: &theme,
                bounds: Rect::new(bounds.x + shift, bounds.y, bounds.width, bounds.height),
                viewport: ctx.viewport,
                scale: ctx.scale,
                focused: ctx.focused,
                hovered: ctx.hovered,
                pressed: ctx.pressed,
                enabled: ctx.enabled,
            };
            match fraction {
                Some(t) => self.inner.paint_between(&mut inner, t),
                None => self.inner.paint(&mut inner),
            }
        }
    }
}

impl<W: Widget> Widget for Styled<W> {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.inner.measure(font, available)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_decorated(ctx, None);
    }
    fn paint_between(&self, ctx: &mut crate::Paint<'_>, fraction: f32) {
        self.paint_decorated(ctx, Some(fraction));
    }
    fn interpolating(&self) -> bool {
        self.inner.interpolating()
    }
    fn window_panel(&self) -> Option<&crate::panels::WindowPanel> {
        self.inner.window_panel()
    }
    fn window_panel_mut(&mut self) -> Option<&mut crate::panels::WindowPanel> {
        self.inner.window_panel_mut()
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.inner.event(ctx, event)
    }
    fn shortcut(&mut self, ctx: &mut crate::EventCtx, event: &horizon_input::Event) {
        self.inner.shortcut(ctx, event)
    }
    fn cursor(&self, bounds: Rect, point: glam::Vec2) -> Option<crate::Cursor> {
        self.inner.cursor(bounds, point)
    }
    fn accepts_text(&self) -> bool {
        self.inner.accepts_text()
    }
    fn accepts_scroll(&self) -> bool {
        self.inner.accepts_scroll()
    }
    fn tooltip(&self) -> Option<&str> {
        self.inner.tooltip()
    }
    fn shields_pointer(&self, modal: bool) -> bool {
        self.inner.shields_pointer(modal)
    }
    fn subtree_interactive(&self) -> bool {
        self.inner.subtree_interactive()
    }
    fn contains_hit_point(
        &self,
        bounds: Rect,
        font: &horizon_graphics::Font,
        point: glam::Vec2,
    ) -> bool {
        self.inner.contains_hit_point(bounds, font, point)
    }
    fn hit_test_visible(&self) -> bool {
        self.inner.hit_test_visible()
    }
    fn leaves_focus(&self) -> bool {
        self.inner.leaves_focus()
    }
    fn child_shown(&self, index: usize) -> bool {
        self.inner.child_shown(index)
    }
    fn glass(&self) -> Option<horizon_graphics::effects::GlassParams> {
        self.inner.glass()
    }
    fn focusable(&self) -> bool {
        self.inner.focusable()
    }
    fn wants_tab(&self) -> bool {
        self.inner.wants_tab()
    }
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.inner.tick(ctx, dt)
    }
    fn popup_overlay(&self) -> bool {
        self.inner.popup_overlay()
    }
    fn opens_with_arrows(&self) -> bool {
        self.inner.opens_with_arrows()
    }
    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.inner.overlay_hit_bounds(bounds, viewport)
    }
    fn reveal_descendant(&mut self, bounds: Rect, target: Rect) -> bool {
        self.inner.reveal_descendant(bounds, target)
    }
    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.inner.overlay_bounds(bounds, viewport)
    }
    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        self.inner.paint_overlay(ctx)
    }
    fn clips_children(&self) -> bool {
        self.inner.clips_children()
    }
    fn shows_children(&self) -> bool {
        self.inner.shows_children()
    }
    fn center_accessory(&self) -> Option<crate::WidgetId> {
        self.inner.center_accessory()
    }
    fn set_accessory_bounds(&mut self, area: Option<Rect>, width: f32) {
        self.inner.set_accessory_bounds(area, width);
    }
    fn prepare_measure(&mut self, font: &horizon_graphics::Font) -> bool {
        self.inner.prepare_measure(font)
    }

    fn child_offset(&self) -> Vec2 {
        self.inner.child_offset()
    }
    fn uses_host_surface(&self) -> bool {
        self.inner.uses_host_surface()
    }
    fn set_host_surface(&mut self, host: Option<crate::SurfaceContext>) -> bool {
        self.inner.set_host_surface(host)
    }
    fn provided_surface(&self, theme: &crate::Theme) -> Option<crate::SurfaceContext> {
        self.inner.provided_surface(theme)
    }
    fn child_insets(&self) -> Insets {
        self.inner.child_insets()
    }
    fn set_content_size(&mut self, size: Vec2) {
        self.inner.set_content_size(size)
    }
}

/// A piece of the skin's art shown as it is (`compositor.image({ region: "logo" })`): the sprite called `region`,
/// animated when the art is, tinted by `tint`.
pub struct RegionImage {
    pub region: String,
    pub tint: Color,
    pub animated: bool,
    skin: Option<Arc<SkinRenderer>>,
    clock: f32,
}

impl RegionImage {
    pub fn new(region: impl Into<String>, skin: Option<Arc<SkinRenderer>>) -> Self {
        Self {
            region: region.into(),
            tint: Color::WHITE,
            animated: true,
            skin,
            clock: 0.0,
        }
    }
}

impl Widget for RegionImage {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.skin
            .as_ref()
            .and_then(|skin| skin.region(&self.region, SkinState::Normal))
            .map_or(Vec2::ZERO, |found| found.sprite.logical_size())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if let Some(skin) = &self.skin {
            let clock = if self.animated { self.clock } else { 0.0 };
            skin.draw_at(
                ctx.canvas,
                &self.region,
                SkinState::Normal,
                ctx.bounds,
                self.tint,
                clock,
            );
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // Art that moves holds still on its first frame for someone who asked the system for less motion.
        if !self.animated || crate::Appearance::current().reduce_motion {
            self.clock = 0.0;
            return;
        }
        self.clock = (self.clock + dt.max(0.0)) % 3600.0;
        let wait = self
            .skin
            .as_ref()
            .and_then(|skin| skin.region(&self.region, SkinState::Normal))
            .filter(|found| found.sprite.frames.len() > 1 && found.sprite.frame_time > 0.0)
            .map(|found| found.sprite.frame_time);
        if let Some(wait) = wait {
            ctx.redraw_after(wait);
        }
    }
}

/// The path to where one is, as a row of parts a click goes back to (C# `Breadcrumbs`). The last part is the
/// brightest; when the parts do not fit the ones at the front are given up for an ellipsis. A click on a part says
/// [`Action::Selected`] with its index.
pub struct Breadcrumbs {
    parts: Vec<String>,
    /// How large the text is as a multiple of the default, 0 for the default.
    pub text_scale: f32,
    hover: Option<usize>,
    pressed: Option<usize>,
}

/// One thing drawn in the row: a part of the path (`index` is `Some`) or the ellipsis that stands for the ones that
/// do not fit.
struct Piece {
    index: Option<usize>,
    text: String,
    /// Where it starts, from the left of the row, and how wide it is, padding included.
    x: f32,
    width: f32,
}

impl Breadcrumbs {
    const BASE_PX: f32 = 14.0;
    const PAD: f32 = 4.0;
    const ELLIPSIS: &'static str = "...";

    pub fn new() -> Self {
        Self {
            parts: Vec::new(),
            text_scale: 0.0,
            hover: None,
            pressed: None,
        }
    }

    pub fn with_parts(parts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut crumbs = Self::new();
        crumbs.set(parts);
        crumbs
    }

    /// Replaces the path.
    pub fn set(&mut self, parts: impl IntoIterator<Item = impl Into<String>>) {
        self.parts = parts.into_iter().map(Into::into).collect();
        self.hover = None;
        self.pressed = None;
    }

    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    fn px(&self) -> f32 {
        Self::BASE_PX
            * if self.text_scale > 0.0 {
                self.text_scale
            } else {
                1.0
            }
    }

    fn arrow(&self, font: &Font) -> f32 {
        (font.line_height(self.px()) * 0.7).round()
    }

    /// What is drawn, from the left, for a row `width` wide: all the parts when they fit, the last ones after an
    /// ellipsis when not. The last part is always there, cut short if it has to be.
    fn pieces(&self, font: &Font, width: f32) -> Vec<Piece> {
        let px = self.px();
        let arrow = self.arrow(font);
        let wide = |text: &str| font.measure(text, px).x + Self::PAD * 2.0;
        let widths: Vec<f32> = self.parts.iter().map(|part| wide(part)).collect();
        let ellipsis = wide(Self::ELLIPSIS);
        let mut first = 0;
        loop {
            let shown: f32 = widths[first..].iter().sum::<f32>()
                + arrow * (widths.len() - first).saturating_sub(1) as f32
                + if first > 0 { ellipsis + arrow } else { 0.0 };
            if shown <= width || first + 1 >= widths.len() {
                break;
            }
            first += 1;
        }
        let mut pieces = Vec::new();
        let mut x = 0.0;
        if first > 0 {
            pieces.push(Piece {
                index: None,
                text: Self::ELLIPSIS.to_owned(),
                x,
                width: ellipsis,
            });
            x += ellipsis + arrow;
        }
        for index in first..self.parts.len() {
            pieces.push(Piece {
                index: Some(index),
                text: self.parts[index].clone(),
                x,
                width: widths[index],
            });
            x += widths[index] + arrow;
        }
        pieces
    }

    fn piece_rect(&self, bounds: Rect, piece: &Piece) -> Rect {
        let right = (bounds.x + piece.x + piece.width).min(bounds.right());
        let left = (bounds.x + piece.x).min(right);
        Rect::new(left, bounds.y, right - left, bounds.height)
    }

    fn part_at(&self, font: &Font, bounds: Rect, at: Vec2) -> Option<usize> {
        self.pieces(font, bounds.width)
            .iter()
            .find(|piece| piece.index.is_some() && self.piece_rect(bounds, piece).contains(at))
            .and_then(|piece| piece.index)
    }
}

impl Default for Breadcrumbs {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for Breadcrumbs {
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let px = self.px();
        let arrow = self.arrow(font);
        let width: f32 = self
            .parts
            .iter()
            .map(|part| font.measure(part, px).x + Self::PAD * 2.0)
            .sum::<f32>()
            + arrow * self.parts.len().saturating_sub(1) as f32;
        Vec2::new(width.ceil(), (font.line_height(px) + Self::PAD).ceil())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() || self.parts.is_empty() {
            return;
        }
        let px = self.px();
        let line = ctx.font.line_height(px);
        let arrow = self.arrow(ctx.font);
        let pieces = self.pieces(ctx.font, ctx.bounds.width);
        let last = self.parts.len() - 1;
        let cy = ctx.bounds.center().y;
        let ink = |color: Color| {
            if ctx.enabled {
                color
            } else {
                color.with_alpha(color.a * 0.5)
            }
        };
        ctx.canvas.clipped(ctx.bounds, |canvas| {
            for (at, piece) in pieces.iter().enumerate() {
                let rect = self.piece_rect(ctx.bounds, piece);
                let hovered = ctx.enabled
                    && ctx.hovered
                    && piece.index.is_some()
                    && piece.index == self.hover;
                let color = if hovered {
                    ctx.theme.accent
                } else if piece.index == Some(last) {
                    ctx.theme.ink()
                } else {
                    ctx.theme.quiet()
                };
                if hovered {
                    canvas.rounded_rect(rect, 4.0, ink(ctx.theme.accent.with_alpha(0.16)));
                }
                let shown = crate::rich_text::trim_text(
                    ctx.font,
                    &piece.text,
                    px,
                    (rect.width - Self::PAD * 2.0).max(0.0),
                    crate::rich_text::TextTrimming::End,
                );
                canvas.text(
                    ctx.font,
                    &shown,
                    Vec2::new(rect.x + Self::PAD, cy - line * 0.5),
                    px,
                    ink(color),
                );
                if hovered {
                    // Said by a line as well as by the colour, for those who can't tell the colours apart.
                    let y = cy + line * 0.5;
                    canvas.line(
                        Vec2::new(rect.x + Self::PAD, y),
                        Vec2::new(rect.right() - Self::PAD, y),
                        1.0,
                        ink(color),
                    );
                }
                if at + 1 < pieces.len() {
                    let x = rect.right() + arrow * 0.35;
                    let half = arrow * 0.25;
                    let tip = Vec2::new(x + half, cy);
                    let thickness = 1.5;
                    let color = ink(ctx.theme.quiet());
                    canvas.line(Vec2::new(x, cy - half), tip, thickness, color);
                    canvas.line(Vec2::new(x, cy + half), tip, thickness, color);
                }
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        let InputEvent::Pointer(pointer) = &event.event else {
            return;
        };
        let over = self.part_at(&ctx.font, ctx.bounds, pointer.position);
        match pointer.phase {
            Phase::Move => {
                if self.hover != over {
                    self.hover = over;
                    ctx.redraw();
                }
            }
            Phase::Down if pointer.button == MouseButton::Left => {
                if let Some(index) = over {
                    self.pressed = Some(index);
                    self.hover = over;
                    ctx.capture();
                    ctx.consume();
                    ctx.redraw();
                }
            }
            Phase::Up if pointer.button == MouseButton::Left => {
                if let Some(index) = self.pressed.take() {
                    ctx.release();
                    ctx.consume();
                    if over == Some(index) {
                        ctx.emit(Action::Selected(index));
                    }
                    ctx.redraw();
                }
            }
            Phase::Cancel => {
                self.pressed = None;
                self.hover = None;
                ctx.release();
                ctx.redraw();
            }
            _ => {}
        }
    }
}
