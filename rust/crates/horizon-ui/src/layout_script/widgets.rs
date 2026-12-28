//! The few things a layout script can say about a component that the real controls have no field for, done around the
//! control rather than in it: which ink its text is written in, whether it is written heavier, where in its box it sits,
//! and art of the skin drawn on its own.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::Font;

use crate::skin::{SkinRenderer, SkinState};
use crate::theme::{Theme, Tone};
use crate::{EventCtx, Paint, Widget};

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
    fn access_node(&self, bounds: horizon_core::Rect) -> Option<crate::accessibility::AccessNode> {
        self.inner.access_node(bounds)
    }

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
    fn event(&mut self, ctx: &mut EventCtx, event: &horizon_input::Event) {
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
    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        self.inner.accepts_scroll_in(bounds)
    }
    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        self.inner.can_autoscroll_at(bounds, point)
    }
    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        self.inner.autoscroll_at(bounds, anchor, delta_px)
    }
    fn scroll_area_hovered(&mut self, is_over: bool) -> bool {
        self.inner.scroll_area_hovered(is_over)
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

