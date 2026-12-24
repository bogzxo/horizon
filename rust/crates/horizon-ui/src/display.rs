use crate::draw_list::SharedPaint;
use crate::theme::{READABLE_CONTRAST, Tokens, Tone, ensure_contrast};
use crate::{Action, EventCtx, Paint, Theme, Widget};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Font, Image, TextOptions};
use horizon_input::{Event, InputEvent, Key, MouseButton, NOTCH_POINTS, Phase, Scroll};
use horizon_syntax::SyntaxKind;
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU64, Ordering};

// ============================================================================
// Shared Display Helpers
// ============================================================================

fn place_rect(size: Vec2, area: Rect, align: Origin) -> Rect {
    let f = align.factor();
    let offset = (area.size() - size) * f;
    Rect::from_min_size(area.min() + offset, size)
}

fn disabled_color(color: Color, enabled: bool) -> Color {
    if enabled {
        color
    } else {
        color.with_alpha(color.a * 0.45)
    }
}

fn scroll_notches(scroll: Scroll, viewport_size: Vec2) -> f32 {
    scroll.pixels(viewport_size).y / NOTCH_POINTS
}

fn zoom_around_point(
    pointer: Vec2,
    anchor: Vec2,
    old_zoom: f32,
    new_zoom: f32,
    old_pan: Vec2,
) -> Vec2 {
    if old_zoom <= f32::EPSILON {
        return old_pan;
    }
    let world = (pointer - anchor - old_pan) / old_zoom;
    pointer - anchor - world * new_zoom
}

fn resolved_tone_color(theme: &Theme, tone: Tone, explicit: Option<Color>) -> Color {
    explicit.unwrap_or_else(|| theme.tone(tone))
}

fn badge_readable_ink(theme: &Theme, tone_color: Color, fill_alpha: f32) -> Color {
    let bg = crate::theme::composite(tone_color.with_alpha(fill_alpha), theme.surface);
    ensure_contrast(tone_color.with_alpha(1.0), bg, READABLE_CONTRAST)
}

pub(crate) fn draw_codicon<D: Draw2D>(
    canvas: &mut D,
    ch: char,
    rect: Rect,
    color: Color,
    scale: f32,
) {
    if rect.is_empty() {
        return;
    }
    let mut buf = [0u8; 4];
    let glyph = ch.encode_utf8(&mut buf);
    let px = rect.width.min(rect.height).max(1.0);
    let icons = Font::icons();
    let layout = icons.layout_shared(glyph, px, &TextOptions::default());
    let pos = rect.min() + (rect.size() - layout.size) * 0.5;
    canvas.draw_text(&icons, &layout, pos, px, scale.max(1.0), color);
}

pub use crate::rich_text::{
    GraphemeHit, LinkRect, RichText, TextRun, TextTrimming, has_tags, markdown_literal,
    rich_literal, rich_plain, syntax_color, trim_text,
};

// ============================================================================
// Image & Viewport Scaling / Zoom
// ============================================================================

/// How an image or content rectangle scales to fit a destination container.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageFit {
    /// Preserve aspect ratio and fit entirely inside bounds.
    #[default]
    Contain,
    /// Preserve aspect ratio and cover the entire bounds (may clip).
    Cover,
    /// Stretch non-uniformly to fill bounds.
    Stretch,
    /// Draw at intrinsic 1:1 size, aligned inside bounds.
    Center,
    /// Like `Contain`, but never scales larger than intrinsic size.
    ScaleDown,
}

impl ImageFit {
    /// Computes the fitted target rectangle for `content` inside `bounds`.
    pub fn fit_rect(self, content: Vec2, bounds: Rect, align: Origin) -> Rect {
        if content.x <= 0.0 || content.y <= 0.0 || bounds.is_empty() {
            return Rect::ZERO;
        }
        let size = match self {
            Self::Stretch => bounds.size(),
            Self::Center => content,
            Self::Contain => {
                let s = (bounds.width / content.x).min(bounds.height / content.y);
                content * s
            }
            Self::Cover => {
                let s = (bounds.width / content.x).max(bounds.height / content.y);
                content * s
            }
            Self::ScaleDown => {
                let s = (bounds.width / content.x)
                    .min(bounds.height / content.y)
                    .min(1.0);
                content * s
            }
        };
        place_rect(size, bounds, align)
    }
}

/// Image display widget supporting source sub-rects, 9-slice borders, mirroring,
/// aspect-preserving scaling modes, and optional interactive zoom/pan.
pub struct ImageView {
    pub image: Option<Image>,
    pub source: Option<Rect>,
    pub fit: ImageFit,
    pub align: Origin,
    pub tint: Color,
    pub nine_slice: Option<Insets>,
    pub mirrored: bool,
    pub zoom: f32,
    pub min_zoom: f32,
    pub max_zoom: f32,
    pub pan: Vec2,
    pub interactive: bool,
    pub background: Option<Color>,
    pub border: Option<Color>,
    dragging: bool,
    drag_start: Vec2,
    pan_start: Vec2,
}

impl Default for ImageView {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ImageView {
    pub fn new(image: Option<Image>) -> Self {
        Self {
            image,
            source: None,
            fit: ImageFit::Contain,
            align: Origin::Center,
            tint: Color::WHITE,
            nine_slice: None,
            mirrored: false,
            zoom: 1.0,
            min_zoom: 0.1,
            max_zoom: 32.0,
            pan: Vec2::ZERO,
            interactive: false,
            background: None,
            border: None,
            dragging: false,
            drag_start: Vec2::ZERO,
            pan_start: Vec2::ZERO,
        }
    }

    pub fn from_image(image: Image) -> Self {
        Self::new(Some(image))
    }

    pub fn with_fit(mut self, fit: ImageFit) -> Self {
        self.fit = fit;
        self
    }

    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    pub fn with_interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    pub fn content_size(&self) -> Vec2 {
        if let Some(src) = self.source {
            return src.size().abs();
        }
        self.image
            .as_ref()
            .map_or(Vec2::new(64.0, 64.0), Image::size)
    }

    /// Destination rectangle inside `bounds` after applying `fit`, `zoom`, and `pan`.
    pub fn target_rect(&self, bounds: Rect) -> Rect {
        let base = self.fit.fit_rect(self.content_size(), bounds, self.align);
        if base.is_empty() {
            return Rect::ZERO;
        }
        let z = self.zoom.clamp(self.min_zoom.max(0.001), self.max_zoom);
        let scaled = base.size() * z;
        let center = base.center() + self.pan;
        Rect::from_min_size(center - scaled * 0.5, scaled)
    }

    fn apply_zoom(&mut self, bounds: Rect, pointer: Vec2, factor: f32) -> bool {
        let old = self.zoom;
        let new = (old * factor).clamp(self.min_zoom, self.max_zoom);
        if (new - old).abs() <= f32::EPSILON {
            return false;
        }
        let base_center = self
            .fit
            .fit_rect(self.content_size(), bounds, self.align)
            .center();
        self.pan = zoom_around_point(pointer, base_center, old, new, self.pan);
        self.zoom = new;
        true
    }
}

impl Widget for ImageView {
    fn hit_test_visible(&self) -> bool {
        self.interactive
    }
    fn focusable(&self) -> bool {
        self.interactive
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.content_size()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        if let Some(bg) = self.background {
            ctx.canvas.fill_rect(ctx.bounds, bg);
        }

        let target = self.target_rect(ctx.bounds);
        let tint = disabled_color(self.tint, ctx.enabled);

        ctx.canvas.clipped(ctx.bounds, |canvas| {
            if let Some(img) = &self.image {
                let mut src = self
                    .source
                    .unwrap_or_else(|| Rect::from_min_size(Vec2::ZERO, img.size()));
                if self.mirrored {
                    src = Rect::new(src.right(), src.y, -src.width, src.height);
                }
                if let Some(border) = self.nine_slice {
                    canvas.nine_slice(img, src, target, border, tint);
                } else if self.source.is_some() || self.mirrored {
                    canvas.sprite(img, src, target, tint);
                } else {
                    canvas.image(img, target, tint);
                }
            } else {
                let pad = ctx.bounds.inset(Insets::all(4.0));
                canvas.fill_rect(pad, ctx.theme.elevated);
                canvas.line(pad.min(), pad.max(), 1.0, ctx.theme.border);
                canvas.line(
                    Vec2::new(pad.right(), pad.top()),
                    Vec2::new(pad.left(), pad.bottom()),
                    1.0,
                    ctx.theme.border,
                );
            }
        });

        if let Some(border) = self.border {
            ctx.canvas.stroke_rect(ctx.bounds, 0.0, 1.0, border);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.interactive || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let notches = scroll_notches(*scroll, ctx.bounds.size());
                if !scroll.glides() && notches.abs() > f32::EPSILON
                    && self.apply_zoom(ctx.bounds, event.mouse, 1.15f32.powf(notches))
                {
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Magnify(amount) if ctx.bounds.contains(event.mouse) => {
                let factor = (1.0 + *amount).clamp(0.25, 4.0);
                if self.apply_zoom(ctx.bounds, event.mouse, factor) {
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down
                    if matches!(p.button, MouseButton::Left | MouseButton::Middle)
                        && ctx.bounds.contains(p.position) =>
                {
                    self.dragging = true;
                    self.drag_start = p.position;
                    self.pan_start = self.pan;
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                }
                Phase::Move if self.dragging => {
                    self.pan = self.pan_start + (p.position - self.drag_start);
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
                Phase::Up | Phase::Cancel if self.dragging => {
                    self.dragging = false;
                    ctx.release();
                }
                _ => {}
            },
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => match key {
                Key::R | Key::Number0 | Key::Keypad0 => {
                    self.reset_view();
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Equal | Key::KeypadAdd => {
                    if self.apply_zoom(ctx.bounds, ctx.bounds.center(), 1.15) {
                        ctx.emit(Action::Changed);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::Minus | Key::KeypadSubtract => {
                    if self.apply_zoom(ctx.bounds, ctx.bounds.center(), 1.0 / 1.15) {
                        ctx.emit(Action::Changed);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Retained primitive inside a [`Viewport`].
#[derive(Clone, Debug)]
pub enum ViewportItem {
    Rect {
        min: Vec2,
        max: Vec2,
        color: Color,
    },
    Frame {
        min: Vec2,
        max: Vec2,
        thickness: f32,
        color: Color,
    },
    Circle {
        center: Vec2,
        radius: f32,
        color: Color,
    },
    Line {
        from: Vec2,
        to: Vec2,
        thickness: f32,
        color: Color,
    },
    Polyline {
        points: Vec<Vec2>,
        thickness: f32,
        color: Color,
    },
    Text {
        text: String,
        at: Vec2,
        px: f32,
        color: Color,
    },
    Image {
        image: Image,
        rect: Rect,
        tint: Color,
    },
}

/// Interactive 2D scaled/zoomable viewport matching C# `DrawingPanel` coordinates and controls.
pub struct Viewport {
    items: Vec<ViewportItem>,
    pub zoom: f32,
    pub min_zoom: f32,
    pub max_zoom: f32,
    pub pan: Vec2,
    pub pannable: bool,
    pub pan_with_left_drag: bool,
    pub background: Option<Color>,
    pub border: Option<Color>,
    pub show_grid: bool,
    pub grid_spacing: f32,
    pub default_size: Vec2,
    pub last_pointer_world: Option<Vec2>,
    panning: bool,
    pan_from: Vec2,
    pan_start: Vec2,
}

impl Default for Viewport {
    fn default() -> Self {
        Self::new()
    }
}

impl Viewport {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            zoom: 1.0,
            min_zoom: 0.05,
            max_zoom: 64.0,
            pan: Vec2::ZERO,
            pannable: true,
            pan_with_left_drag: false,
            background: None,
            border: None,
            show_grid: false,
            grid_spacing: 32.0,
            default_size: Vec2::new(400.0, 300.0),
            last_pointer_world: None,
            panning: false,
            pan_from: Vec2::ZERO,
            pan_start: Vec2::ZERO,
        }
    }

    pub fn items(&self) -> &[ViewportItem] {
        &self.items
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn push(&mut self, item: ViewportItem) {
        self.items.push(item);
    }

    pub fn add_rect(&mut self, min: Vec2, max: Vec2, color: Color) {
        self.items.push(ViewportItem::Rect { min, max, color });
    }

    pub fn add_frame(&mut self, min: Vec2, max: Vec2, thickness: f32, color: Color) {
        self.items.push(ViewportItem::Frame {
            min,
            max,
            thickness,
            color,
        });
    }

    pub fn add_circle(&mut self, center: Vec2, radius: f32, color: Color) {
        self.items.push(ViewportItem::Circle {
            center,
            radius,
            color,
        });
    }

    pub fn add_line(&mut self, from: Vec2, to: Vec2, thickness: f32, color: Color) {
        self.items.push(ViewportItem::Line {
            from,
            to,
            thickness,
            color,
        });
    }

    pub fn add_polyline(&mut self, points: Vec<Vec2>, thickness: f32, color: Color) {
        self.items.push(ViewportItem::Polyline {
            points,
            thickness,
            color,
        });
    }

    pub fn add_text(&mut self, text: impl Into<String>, at: Vec2, px: f32, color: Color) {
        self.items.push(ViewportItem::Text {
            text: text.into(),
            at,
            px,
            color,
        });
    }

    pub fn add_image(&mut self, image: Image, rect: Rect, tint: Color) {
        self.items.push(ViewportItem::Image { image, rect, tint });
    }

    /// Converts a world-space coordinate into screen/layout coordinates inside `bounds`.
    pub fn to_screen(&self, bounds: Rect, world: Vec2) -> Vec2 {
        bounds.center() + self.pan + world * self.zoom.max(0.001)
    }

    /// Converts a screen/layout coordinate into world-space coordinates inside `bounds`.
    pub fn from_screen(&self, bounds: Rect, screen: Vec2) -> Vec2 {
        (screen - bounds.center() - self.pan) / self.zoom.max(0.001)
    }

    /// Zooms and pans so `[min, max]` fits inside `bounds` with `margin` pixels of padding.
    pub fn fit(&mut self, bounds: Rect, min: Vec2, max: Vec2, margin: f32) {
        if bounds.is_empty() {
            return;
        }
        let lo = min.min(max);
        let hi = min.max(max);
        let size = (hi - lo).max(Vec2::ONE);
        let avail_w = (bounds.width - margin * 2.0).max(1.0);
        let avail_h = (bounds.height - margin * 2.0).max(1.0);
        self.zoom = (avail_w / size.x)
            .min(avail_h / size.y)
            .clamp(self.min_zoom, self.max_zoom);
        self.pan = -(lo + hi) * 0.5 * self.zoom;
    }

    /// Current visible world bounds inside `bounds`.
    pub fn visible_world_rect(&self, bounds: Rect) -> Rect {
        let a = self.from_screen(bounds, bounds.min());
        let b = self.from_screen(bounds, bounds.max());
        Rect::from_corners(a, b)
    }

    fn apply_zoom(&mut self, bounds: Rect, pointer: Vec2, factor: f32) -> bool {
        let old = self.zoom;
        let new = (old * factor).clamp(self.min_zoom, self.max_zoom);
        if (new - old).abs() <= f32::EPSILON {
            return false;
        }
        self.pan = zoom_around_point(pointer, bounds.center(), old, new, self.pan);
        self.zoom = new;
        true
    }
}

impl Widget for Viewport {
    fn focusable(&self) -> bool {
        true
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.default_size
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let bg = self.background.unwrap_or_else(|| ctx.theme.field());
        ctx.canvas.fill_rect(ctx.bounds, bg);

        ctx.canvas.clipped(ctx.bounds, |canvas| {
            if self.show_grid && self.grid_spacing > 1.0 {
                let mut step = self.grid_spacing;
                while step * self.zoom < 12.0 {
                    step *= 2.0;
                }
                let world = self.visible_world_rect(ctx.bounds);
                let grid_col = ctx.theme.border.with_alpha(ctx.theme.border.a * 0.65);
                let mut x = (world.left() / step).floor() * step;
                while x <= world.right() {
                    let sx = self.to_screen(ctx.bounds, Vec2::new(x, 0.0)).x;
                    canvas.fill_rect(
                        Rect::new(sx, ctx.bounds.top(), 1.0, ctx.bounds.height),
                        grid_col,
                    );
                    x += step;
                }
                let mut y = (world.top() / step).floor() * step;
                while y <= world.bottom() {
                    let sy = self.to_screen(ctx.bounds, Vec2::new(0.0, y)).y;
                    canvas.fill_rect(
                        Rect::new(ctx.bounds.left(), sy, ctx.bounds.width, 1.0),
                        grid_col,
                    );
                    y += step;
                }
                // Origin axes
                let origin = self.to_screen(ctx.bounds, Vec2::ZERO);
                let axis_col = ctx
                    .theme
                    .border
                    .with_alpha((ctx.theme.border.a * 1.8).min(0.6));
                canvas.fill_rect(
                    Rect::new(origin.x, ctx.bounds.top(), 1.0, ctx.bounds.height),
                    axis_col,
                );
                canvas.fill_rect(
                    Rect::new(ctx.bounds.left(), origin.y, ctx.bounds.width, 1.0),
                    axis_col,
                );
            }

            for item in &self.items {
                match item {
                    ViewportItem::Rect { min, max, color } => {
                        let a = self.to_screen(ctx.bounds, *min);
                        let b = self.to_screen(ctx.bounds, *max);
                        canvas.fill_rect(Rect::from_corners(a, b), *color);
                    }
                    ViewportItem::Frame {
                        min,
                        max,
                        thickness,
                        color,
                    } => {
                        let a = self.to_screen(ctx.bounds, *min);
                        let b = self.to_screen(ctx.bounds, *max);
                        canvas.stroke_rect(Rect::from_corners(a, b), 0.0, *thickness, *color);
                    }
                    ViewportItem::Circle {
                        center,
                        radius,
                        color,
                    } => {
                        let c = self.to_screen(ctx.bounds, *center);
                        canvas.circle(c, (*radius * self.zoom).max(0.5), *color);
                    }
                    ViewportItem::Line {
                        from,
                        to,
                        thickness,
                        color,
                    } => {
                        let a = self.to_screen(ctx.bounds, *from);
                        let b = self.to_screen(ctx.bounds, *to);
                        canvas.line(a, b, *thickness, *color);
                    }
                    ViewportItem::Polyline {
                        points,
                        thickness,
                        color,
                    } => {
                        let pts: Vec<Vec2> = points
                            .iter()
                            .map(|p| self.to_screen(ctx.bounds, *p))
                            .collect();
                        canvas.polyline(&pts, *thickness, *color);
                    }
                    ViewportItem::Text {
                        text,
                        at,
                        px,
                        color,
                    } => {
                        let pos = self.to_screen(ctx.bounds, *at);
                        let scaled_px = (*px * self.zoom).clamp(4.0, 256.0);
                        canvas.text(ctx.font, text, pos, scaled_px, *color);
                    }
                    ViewportItem::Image { image, rect, tint } => {
                        let a = self.to_screen(ctx.bounds, rect.min());
                        let b = self.to_screen(ctx.bounds, rect.max());
                        canvas.image(image, Rect::from_corners(a, b), *tint);
                    }
                }
            }
        });

        let border = self.border.unwrap_or(ctx.theme.border);
        ctx.canvas.stroke_rect(ctx.bounds, 0.0, 1.0, border);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Scroll(scroll) if self.pannable && ctx.bounds.contains(event.mouse) => {
                let notches = scroll_notches(*scroll, ctx.bounds.size());
                if !scroll.glides() && notches.abs() > f32::EPSILON
                    && self.apply_zoom(ctx.bounds, event.mouse, 1.15f32.powf(notches))
                {
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Magnify(amount) if self.pannable && ctx.bounds.contains(event.mouse) => {
                let factor = (1.0 + *amount).clamp(0.25, 4.0);
                if self.apply_zoom(ctx.bounds, event.mouse, factor) {
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Pointer(p) => {
                let pan_button = matches!(p.button, MouseButton::Middle | MouseButton::Right)
                    || (self.pan_with_left_drag && p.button == MouseButton::Left);
                match p.phase {
                    Phase::Down if ctx.bounds.contains(p.position) => {
                        let world = self.from_screen(ctx.bounds, p.position);
                        self.last_pointer_world = Some(world);
                        if self.pannable && pan_button {
                            self.panning = true;
                            self.pan_from = p.position;
                            self.pan_start = self.pan;
                            ctx.capture();
                        } else if p.button == MouseButton::Left {
                            ctx.emit(Action::Custom(format!(
                                "pointer:{:.2},{:.2}",
                                world.x, world.y
                            )));
                        }
                        ctx.focus();
                        ctx.consume();
                    }
                    Phase::Move => {
                        if ctx.bounds.contains(p.position) || self.panning {
                            self.last_pointer_world =
                                Some(self.from_screen(ctx.bounds, p.position));
                        }
                        if self.panning {
                            self.pan = self.pan_start + (p.position - self.pan_from);
                            ctx.emit(Action::Changed);
                            ctx.redraw();
                            ctx.consume();
                        }
                    }
                    Phase::Up | Phase::Cancel if self.panning => {
                        self.panning = false;
                        ctx.release();
                    }
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => match key {
                Key::Number0 | Key::Keypad0 => {
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Equal | Key::KeypadAdd => {
                    if self.apply_zoom(ctx.bounds, ctx.bounds.center(), 1.15) {
                        ctx.emit(Action::Changed);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::Minus | Key::KeypadSubtract => {
                    if self.apply_zoom(ctx.bounds, ctx.bounds.center(), 1.0 / 1.15) {
                        ctx.emit(Action::Changed);
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Key::Left | Key::Right | Key::Up | Key::Down if self.pannable => {
                    let step = 24.0;
                    match key {
                        Key::Left => self.pan.x += step,
                        Key::Right => self.pan.x -= step,
                        Key::Up => self.pan.y += step,
                        Key::Down => self.pan.y -= step,
                        _ => {}
                    }
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }
}

// ============================================================================
// Icons (Codicons) & Icon Motion
// ============================================================================

/// Animation applied to an [`Icon`], matching C# `UIIconMotion`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconMotion {
    #[default]
    None,
    Spin,
    Pulse,
    Breathe,
    Bounce,
    Blink,
    Shake,
    Beat,
}

/// Looks up a Codicon character by name (`"git-branch"` or `"git_branch"`).
pub fn codicon_char(name: &str) -> Option<char> {
    let idx = CODICONS
        .binary_search_by(|(entry, _)| {
            let mut a = name.bytes().map(|b| {
                if b == b'-' {
                    b'_'
                } else {
                    b.to_ascii_lowercase()
                }
            });
            let mut b = entry.bytes();
            // `binary_search_by` wants the order of the entry against the name searched for.
            loop {
                match (b.next(), a.next()) {
                    (Some(y), Some(x)) => match y.cmp(&x) {
                        std::cmp::Ordering::Equal => continue,
                        ord => return ord,
                    },
                    (None, None) => return std::cmp::Ordering::Equal,
                    (None, Some(_)) => return std::cmp::Ordering::Less,
                    (Some(_), None) => return std::cmp::Ordering::Greater,
                }
            }
        })
        .ok()?;
    char::from_u32(u32::from(CODICONS[idx].1))
}

/// Returns all built-in Codicon `(name, codepoint)` pairs.
pub fn codicon_entries() -> &'static [(&'static str, u16)] {
    CODICONS
}

// ----------------------------------------------------------------------------
// Animated icons: one clock, the C# curves, the drawn icons
// ----------------------------------------------------------------------------

/// Code point a drawn spinner icon travels under in text and in an [`Icon`]. The three drawn icons have no glyph in
/// the icon font, so they take Unicode noncharacters, which are never assigned and never in a real string.
pub const SPINNER_GLYPH: char = '\u{FDD0}';
/// Code point of the drawn three-dot typing icon, see [`SPINNER_GLYPH`].
pub const DOTS_GLYPH: char = '\u{FDD1}';
/// Code point of the drawn pulsing dot icon, see [`SPINNER_GLYPH`].
pub const PULSE_DOT_GLYPH: char = '\u{FDD2}';

/// Seconds of the shared animated-icon clock, as the bits of an `f64`. Positive floats order like their bits, so
/// `fetch_max` keeps the largest time any widget has reached.
static ICON_CLOCK: AtomicU64 = AtomicU64::new(0);

/// The shared animated-icon time in seconds. Every animated icon on screen reads its phase from this one clock, so a
/// column of spinners turns in step the way the C# `UIAnimatedIcons` clock keeps them, however many widgets tick it.
/// It counts widget time (the `dt` of ticks), not wall time, so it needs no platform clock and works on `wasm32`.
pub fn icon_clock() -> f64 {
    f64::from_bits(ICON_CLOCK.load(Ordering::Relaxed))
}

/// Moves a widget's own time on by `dt` and the shared clock up to it. Each widget runs ahead of the clock by at most
/// one tick and the clock is only ever raised to the largest widget, so many widgets ticking in one frame count that
/// frame's `dt` once, not once each.
pub(crate) fn advance_icon_clock(own: &mut f64, dt: f32) {
    *own = (*own + f64::from(dt)).max(icon_clock());
    ICON_CLOCK.fetch_max(own.to_bits(), Ordering::Relaxed);
}

/// The easings the icon motions use, from C# `Ease`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ease {
    Linear,
    OutQuad,
    InQuad,
    InOutSine,
    OutCubic,
}

impl Ease {
    fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::InQuad => t * t,
            Ease::InOutSine => -((PI * t).cos() - 1.0) * 0.5,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
        }
    }
}

/// A value that starts at 0 and moves through `(target, seconds, ease)` steps in turn, holding the last target once
/// they are over. The caller wraps `t` to the motion's period. This is how the C# hop, blink, shake and beat tweens
/// are built.
fn sequence(t: f64, steps: &[(f32, f32, Ease)]) -> f32 {
    let mut from = 0.0f32;
    let mut start = 0.0f64;
    for &(target, seconds, ease) in steps {
        let end = start + f64::from(seconds);
        if t < end {
            let u = ((t - start) / f64::from(seconds)) as f32;
            return from + (target - from) * ease.apply(u);
        }
        from = target;
        start = end;
    }
    from
}

/// The hop of a bouncing icon and of each typing dot: up, down and a rest, 0.9 s.
fn hop(t: f64) -> f32 {
    const STEPS: [(f32, f32, Ease); 3] = [
        (1.0, 0.27, Ease::OutQuad),
        (0.0, 0.315, Ease::InQuad),
        (0.0, 0.315, Ease::Linear),
    ];
    sequence(t.rem_euclid(0.9), &STEPS)
}

/// 0 to 1 and back, each way 0.6 s on an in-out sine, what a pulse and a breath follow.
fn wave(t: f64) -> f32 {
    let p = (t / 0.6).rem_euclid(2.0) as f32;
    Ease::InOutSine.apply(if p < 1.0 { p } else { 2.0 - p })
}

/// How an icon is drawn at one moment under a motion. The rotation is in radians in the Y-down space of the UI
/// (C# is Y-up, so the signs of its rotations are flipped here), the offset in shares of the icon's side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconPose {
    pub rotation: f32,
    pub scale: f32,
    pub offset: Vec2,
    pub alpha: f32,
}

impl IconPose {
    /// An icon at rest.
    pub const REST: Self = Self {
        rotation: 0.0,
        scale: 1.0,
        offset: Vec2::ZERO,
        alpha: 1.0,
    };
}

/// The pose of an icon `time` seconds into a motion, from the C# `UIAnimatedIcons` periods and easings.
pub fn icon_pose(motion: IconMotion, time: f64) -> IconPose {
    let mut pose = IconPose::REST;
    match motion {
        IconMotion::None => {}
        IconMotion::Spin => pose.rotation = TAU * time.rem_euclid(1.0) as f32,
        IconMotion::Pulse => pose.scale = 1.0 + 0.12 * wave(time),
        IconMotion::Breathe => pose.alpha = 1.0 - 0.6 * wave(time),
        IconMotion::Bounce => pose.offset = Vec2::new(0.0, -hop(time) * 0.22),
        IconMotion::Blink => {
            const STEPS: [(f32, f32, Ease); 3] = [
                (0.0, 1.19, Ease::Linear),
                (1.0, 0.06, Ease::OutQuad),
                (0.0, 0.15, Ease::InQuad),
            ];
            pose.alpha = 1.0 - 0.85 * sequence(time.rem_euclid(1.4), &STEPS);
        }
        IconMotion::Shake => {
            const STEPS: [(f32, f32, Ease); 5] = [
                (1.0, 0.07, Ease::InOutSine),
                (-0.8, 0.09, Ease::InOutSine),
                (0.5, 0.09, Ease::InOutSine),
                (-0.25, 0.08, Ease::InOutSine),
                (0.0, 0.07, Ease::InOutSine),
            ];
            let shake = sequence(time.rem_euclid(1.6), &STEPS);
            pose.rotation = -shake * 0.25;
            pose.offset = Vec2::new(shake * 0.08, 0.0);
        }
        IconMotion::Beat => {
            const STEPS: [(f32, f32, Ease); 4] = [
                (1.0, 0.08, Ease::OutQuad),
                (0.0, 0.10, Ease::InQuad),
                (0.7, 0.08, Ease::OutQuad),
                (0.0, 0.12, Ease::InQuad),
            ];
            pose.scale = 1.0 + 0.16 * sequence(time.rem_euclid(1.3), &STEPS);
        }
    }
    pose
}

/// The motion a name stands for (`"spin"`, `"pulse"`, `"breathe"`, `"bounce"`, `"blink"`, `"shake"`, `"beat"`).
pub fn icon_motion_named(name: &str) -> Option<IconMotion> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "spin" => IconMotion::Spin,
        "pulse" => IconMotion::Pulse,
        "breathe" => IconMotion::Breathe,
        "bounce" => IconMotion::Bounce,
        "blink" => IconMotion::Blink,
        "shake" => IconMotion::Shake,
        "beat" => IconMotion::Beat,
        _ => return None,
    })
}

/// The names an icon can be given a motion by after a `~`.
pub const ICON_MOTION_NAMES: [&str; 7] = [
    "spin", "pulse", "breathe", "bounce", "blink", "shake", "beat",
];

/// Splits `"sync~spin"` into the icon name and its motion. A suffix that is no motion is dropped, the way C# reads it
/// as no motion rather than as part of the name.
pub fn split_icon_name(name: &str) -> (&str, Option<IconMotion>) {
    match name.rfind('~') {
        Some(at) => (&name[..at], icon_motion_named(&name[at + 1..])),
        None => (name, None),
    }
}

/// An icon the UI draws itself, with no glyph in the icon font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawnIcon {
    /// Eight dots chasing round a ring.
    Spinner,
    /// Three hopping dots, a typing indicator.
    Dots,
    /// A dot with a halo going out from it.
    PulseDot,
}

impl DrawnIcon {
    /// The name of an icon, `spinner`, `loading-dots`, `dots`, `typing`, `pulse-dot`, with `-` or `_`.
    pub fn named(name: &str) -> Option<Self> {
        Some(
            match name.trim().to_ascii_lowercase().replace('_', "-").as_str() {
                "spinner" | "loading-dots" => DrawnIcon::Spinner,
                "dots" | "typing" => DrawnIcon::Dots,
                "pulse-dot" => DrawnIcon::PulseDot,
                _ => return None,
            },
        )
    }

    /// The noncharacter the icon travels under in text.
    pub const fn glyph(self) -> char {
        match self {
            DrawnIcon::Spinner => SPINNER_GLYPH,
            DrawnIcon::Dots => DOTS_GLYPH,
            DrawnIcon::PulseDot => PULSE_DOT_GLYPH,
        }
    }

    /// The icon a character stands for, if it is one of the three noncharacters.
    pub fn of_glyph(ch: char) -> Option<Self> {
        match ch {
            SPINNER_GLYPH => Some(DrawnIcon::Spinner),
            DOTS_GLYPH => Some(DrawnIcon::Dots),
            PULSE_DOT_GLYPH => Some(DrawnIcon::PulseDot),
            _ => None,
        }
    }
}

/// The character that stands for an icon name, a Codicon or one of the drawn icons, with an optional `~motion`.
pub fn icon_glyph(name: &str) -> Option<char> {
    let (base, _) = split_icon_name(name);
    DrawnIcon::named(base)
        .map(DrawnIcon::glyph)
        .or_else(|| codicon_char(base))
}

/// Whether a name is an icon (a Codicon or a drawn one) once its `~motion` is taken off.
pub fn icon_known(name: &str) -> bool {
    icon_glyph(name).is_some()
}

/// Paints a drawn icon `time` seconds into its loop, in a square of `side` round `center`. `active` false holds a
/// resting frame, what a stopped [`Spinner`] shows.
pub fn paint_drawn_icon<D: Draw2D>(
    c: &mut D,
    kind: DrawnIcon,
    center: Vec2,
    side: f32,
    color: Color,
    time: f64,
    active: bool,
) {
    match kind {
        DrawnIcon::Spinner => {
            const COUNT: usize = 8;
            let ring_r = side * 0.36;
            let dot_d = (side * 0.15).max(1.5);
            let head = if active {
                time.rem_euclid(0.9) as f32 / 0.9 * COUNT as f32
            } else {
                0.0
            };
            for i in 0..COUNT {
                let angle = -PI * 0.5 + TAU * (i as f32) / (COUNT as f32);
                let pos = center + Vec2::new(angle.cos(), angle.sin()) * ring_r;
                let behind = ((head - i as f32).rem_euclid(COUNT as f32)) / COUNT as f32;
                let (alpha, grown) = if active {
                    (1.0 - behind * 0.85, 0.75 + 0.25 * (1.0 - behind))
                } else {
                    (0.55, 0.9)
                };
                c.circle(pos, dot_d * grown * 0.5, color.with_alpha(color.a * alpha));
            }
        }
        DrawnIcon::Dots => {
            let dot_r = (side * 0.2).max(1.5) * 0.5;
            let gap = side * 0.3;
            for i in 0..3 {
                let up = if active {
                    hop(time - 0.15 * i as f64)
                } else {
                    0.0
                };
                let pos =
                    center + Vec2::new((i as f32 - 1.0) * gap, side * 0.05 - up * side * 0.18);
                c.circle(pos, dot_r, color.with_alpha(color.a * (0.6 + 0.4 * up)));
            }
        }
        DrawnIcon::PulseDot => {
            let dot_r = side * 0.21;
            if active {
                let ring = Ease::OutCubic.apply(time.rem_euclid(1.2) as f32 / 1.2);
                let halo_r = dot_r * (1.0 + ring * 0.9);
                c.circle(
                    center,
                    halo_r,
                    color.with_alpha(color.a * 0.45 * (1.0 - ring)),
                );
            }
            c.circle(center, dot_r, color);
        }
    }
}

/// Paints the character of an icon, a Codicon from the icon font or one of the drawn icons at `time`.
pub fn paint_icon_glyph<D: Draw2D>(
    c: &mut D,
    ch: char,
    rect: Rect,
    color: Color,
    scale: f32,
    time: f64,
) {
    match DrawnIcon::of_glyph(ch) {
        Some(kind) => paint_drawn_icon(
            c,
            kind,
            rect.center(),
            rect.width.min(rect.height),
            color,
            time,
            true,
        ),
        None => draw_codicon(c, ch, rect, color, scale),
    }
}

/// Codicon symbol widget matching C# `Symbol` + `UIAnimatedIcons`.
///
/// The name may carry a motion after a `~` (`"sync~spin"`) and may be one of the drawn icons (`spinner`, `dots`,
/// `pulse-dot`); [`motion`](Self::motion) set explicitly wins over a suffix. All animated icons read their phase from
/// the one [`icon_clock`].
pub struct Icon {
    pub name: String,
    pub codepoint: Option<char>,
    pub size: f32,
    pub color: Option<Color>,
    pub motion: IconMotion,
    elapsed: f64,
}

/// C# compatibility alias for [`Icon`].
pub type Symbol = Icon;

impl Default for Icon {
    fn default() -> Self {
        Self::new("")
    }
}

impl Icon {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            codepoint: None,
            size: 0.0,
            color: None,
            motion: IconMotion::None,
            elapsed: 0.0,
        }
    }

    pub fn from_char(ch: char) -> Self {
        Self {
            name: String::new(),
            codepoint: Some(ch),
            size: 0.0,
            color: None,
            motion: IconMotion::None,
            elapsed: 0.0,
        }
    }

    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size.max(0.0);
        self
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_motion(mut self, motion: IconMotion) -> Self {
        self.motion = motion;
        self
    }

    /// Resolves the character for this icon: the code point if one was set, else the name's glyph.
    pub fn resolve_char(&self) -> Option<char> {
        self.codepoint.or_else(|| icon_glyph(&self.name))
    }

    /// The motion in force, the set one or else the one the name asks for after a `~`.
    pub fn effective_motion(&self) -> IconMotion {
        if self.motion != IconMotion::None {
            self.motion
        } else {
            split_icon_name(&self.name).1.unwrap_or_default()
        }
    }

    fn animated(&self) -> bool {
        self.effective_motion() != IconMotion::None
            || self.resolve_char().and_then(DrawnIcon::of_glyph).is_some()
    }

    /// Seconds on the icon's clock: its own time, never behind the shared one.
    fn time(&self) -> f64 {
        self.elapsed.max(icon_clock())
    }

    /// Computes `(rotation_rad, scale, offset, alpha)` at the current time, the offset in points for an icon of
    /// `side`.
    pub fn motion_transform(&self, side: f32) -> (f32, f32, Vec2, f32) {
        let pose = icon_pose(self.effective_motion(), self.time());
        (pose.rotation, pose.scale, pose.offset * side, pose.alpha)
    }
}

impl Widget for Icon {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let side = if self.size > 0.0 {
            self.size
        } else {
            font.line_height(14.0).round()
        };
        Vec2::splat(side)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if dt > 0.0 && self.animated() {
            advance_icon_clock(&mut self.elapsed, dt);
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let Some(ch) = self.resolve_char() else {
            return;
        };
        let side = ctx.bounds.width.min(ctx.bounds.height);
        if side <= 0.0 {
            return;
        }
        let time = self.time();
        let (angle, scale, offset, alpha) = self.motion_transform(side);
        let base = self.color.unwrap_or(ctx.theme.text);
        let color = disabled_color(base.with_alpha(base.a * alpha), ctx.enabled);
        let center = ctx.bounds.center();
        let draw_rect = Rect::from_min_size(center - Vec2::splat(side * 0.5), Vec2::splat(side));

        if angle == 0.0 && (scale - 1.0).abs() <= f32::EPSILON && offset == Vec2::ZERO {
            paint_icon_glyph(ctx.canvas, ch, draw_rect, color, ctx.scale, time);
        } else {
            // About the icon's centre: the scale and rotation apply to the point relative to it
            let xform = Affine2::from_translation(center + offset)
                * Affine2::from_scale_angle_translation(Vec2::splat(scale), angle, Vec2::ZERO)
                * Affine2::from_translation(-center);
            let device_scale = ctx.scale;
            ctx.canvas.transformed(xform, |c| {
                paint_icon_glyph(c, ch, draw_rect, color, device_scale, time);
            });
        }
    }
}

// ============================================================================
// Spinner
// ============================================================================

/// Visual style of [`Spinner`], matching C# `UIAnimatedIcons` drawn spinners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpinnerStyle {
    /// Eight dots chasing around a ring.
    #[default]
    Ring,
    /// Three hopping dots.
    Dots,
    /// Breathing pulse dot with expanding halo.
    PulseDot,
    /// Smooth rotating circular arc.
    Arc,
}

/// Animated loading/activity spinner with optional status label.
pub struct Spinner {
    pub style: SpinnerStyle,
    pub size: f32,
    pub color: Option<Color>,
    pub label: Option<String>,
    pub active: bool,
    pub speed: f32,
    elapsed: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl Spinner {
    pub fn new() -> Self {
        Self {
            style: SpinnerStyle::Ring,
            size: 18.0,
            color: None,
            label: None,
            active: true,
            speed: 1.0,
            elapsed: 0.0,
        }
    }

    pub fn with_style(mut self, style: SpinnerStyle) -> Self {
        self.style = style;
        self
    }

    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size.max(6.0);
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }
}

impl Widget for Spinner {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let side = self.size.max(6.0);
        let Some(label) = &self.label else {
            return Vec2::splat(side);
        };
        if label.is_empty() {
            return Vec2::splat(side);
        }
        let text_sz = font.measure(label, 13.0);
        Vec2::new(side + 6.0 + text_sz.x, side.max(text_sz.y))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.active && dt > 0.0 {
            self.elapsed = (self.elapsed + dt * self.speed.max(0.0)) % 3600.0;
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let side = ctx.bounds.height.min(self.size).max(6.0);
        let center = Vec2::new(ctx.bounds.x + side * 0.5, ctx.bounds.center().y);
        let color = disabled_color(self.color.unwrap_or(ctx.theme.accent), ctx.enabled);

        match self.style {
            SpinnerStyle::Ring | SpinnerStyle::Dots | SpinnerStyle::PulseDot => {
                let kind = match self.style {
                    SpinnerStyle::Dots => DrawnIcon::Dots,
                    SpinnerStyle::PulseDot => DrawnIcon::PulseDot,
                    _ => DrawnIcon::Spinner,
                };
                paint_drawn_icon(
                    ctx.canvas,
                    kind,
                    center,
                    side,
                    color,
                    f64::from(self.elapsed),
                    self.active,
                );
            }
            SpinnerStyle::Arc => {
                let r = side * 0.38;
                let thickness = (side * 0.12).max(1.5);
                ctx.canvas
                    .stroke_circle(center, r, thickness, color.with_alpha(color.a * 0.2));
                let start = if self.active {
                    (self.elapsed / 0.9) * TAU - PI * 0.5
                } else {
                    -PI * 0.5
                };
                ctx.canvas
                    .stroke_arc(center, r, start, start + PI * 0.85, thickness, color);
            }
        }

        if let Some(label) = &self.label
            && !label.is_empty()
        {
            let text_sz = ctx.font.measure(label, 13.0);
            let tx = ctx.bounds.x + side + 6.0;
            let ty = ctx.bounds.center().y - text_sz.y * 0.5;
            let ink = disabled_color(ctx.theme.readable_muted(), ctx.enabled);
            ctx.canvas
                .text(ctx.font, label, Vec2::new(tx, ty), 13.0, ink);
        }
    }
}

// ============================================================================
// Keycaps
// ============================================================================

/// Gap between keycaps, matching C# `UIKeycaps.GAP`.
pub const KEYCAP_GAP: f32 = 3.0;
/// Padding either side of a keycap's text, matching C# `UIKeycaps.PAD`.
pub const KEYCAP_PAD: f32 = 6.0;
/// How much smaller a keycap's text is than the row's, matching C# `UIKeycaps.SCALE`.
pub const KEYCAP_SCALE: f32 = 0.82;
/// Largest corner radius of a keycap.
const KEYCAP_RADIUS: f32 = 5.0;

/// Whether this build's shortcuts use Command rather than Control as the primary key. C#
/// `Keyboard.PrimaryIsCommand` reads the OS at run time, this reads the target at build time, so a wasm build
/// running in a browser on a Mac still writes Ctrl; pass `mac` to the `*_for` functions to override.
pub const PRIMARY_IS_COMMAND: bool = cfg!(target_os = "macos");

fn mac_key_name(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "enter" | "return" => "↩".into(),
        "backspace" => "⌫".into(),
        "delete" | "del" => "⌦".into(),
        "escape" | "esc" => "⎋".into(),
        "tab" => "⇥".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "pageup" => "⇞".into(),
        "pagedown" => "⇟".into(),
        "home" => "↖".into(),
        "end" => "↘".into(),
        _ => key.to_string(),
    }
}

fn mac_stroke(text: &str) -> String {
    let (key, held) = if text.len() > 1 && text.ends_with('+') {
        ("+", &text[..text.len() - 1])
    } else {
        match text.rfind('+') {
            Some(last) => (&text[last + 1..], &text[..last]),
            None => (text, ""),
        }
    };
    let (mut control, mut option, mut shift, mut command) = (false, false, false, false);
    for part in held.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "super" | "win" | "cmd" | "command" => command = true,
            "alt" | "option" => option = true,
            "shift" => shift = true,
            "rawctrl" => control = true,
            _ => {}
        }
    }
    let mut built = String::new();
    if control {
        built.push('⌃');
    }
    if option {
        built.push('⌥');
    }
    if shift {
        built.push('⇧');
    }
    if command {
        built.push('⌘');
    }
    built.push_str(&mac_key_name(key.trim()));
    built
}

/// A shortcut as written (`"Ctrl+Shift+S"`) as a Mac's keyboard says it (`"⇧⌘S"`) when `mac`, else as written.
/// Matches C# `UIShortcutText.Shown`: Ctrl is the platform's primary key and so Command there, Alt is Option, the
/// held keys come in Apple's order with no plus, and the caret keys are their symbols.
pub fn shortcut_shown(written: &str, mac: bool) -> String {
    if !mac || written.is_empty() {
        return written.to_string();
    }
    written
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(mac_stroke)
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_mac_modifier(c: char) -> bool {
    matches!(c, '⌃' | '⌥' | '⇧' | '⌘')
}

fn normalize_cap(cap: &str) -> String {
    match cap {
        "⇞" => "PgUp".into(),
        "⇟" => "PgDn".into(),
        "↖" => "Home".into(),
        "↘" => "End".into(),
        _ if cap.eq_ignore_ascii_case("PageUp") => "PgUp".into(),
        _ if cap.eq_ignore_ascii_case("PageDown") => "PgDn".into(),
        _ => cap.to_string(),
    }
}

fn add_stroke_caps(caps: &mut Vec<String>, stroke: &str) {
    let mut rest = stroke;
    while let Some(c) = rest.chars().next().filter(|c| is_mac_modifier(*c)) {
        caps.push(c.to_string());
        rest = &rest[c.len_utf8()..];
    }
    if !rest.is_empty() {
        caps.push(normalize_cap(rest));
    }
}

/// The keycaps of a keys string, a chord split at its spaces and each part at its pluses, a plus that is the key
/// itself kept (`"Ctrl++"` is Ctrl and +). Every modifier and key is a cap of its own, on a Mac as elsewhere
/// (`"⌥Space"` is `["⌥", "Space"]`). Matches C# `UIKeycaps.Split`.
pub fn keycap_split(keys: &str, mac: bool) -> Vec<String> {
    let mut caps = Vec::new();
    if mac {
        for stroke in shortcut_shown(keys, true)
            .split(' ')
            .filter(|s| !s.is_empty())
        {
            add_stroke_caps(&mut caps, stroke);
        }
        return caps;
    }
    for chord in keys.split(' ').filter(|s| !s.is_empty()) {
        let plus_key = chord.len() > 1 && chord.ends_with("++");
        let rest = if plus_key {
            &chord[..chord.len() - 2]
        } else {
            chord
        };
        for part in rest.split('+').filter(|p| !p.is_empty()) {
            add_stroke_caps(&mut caps, part);
        }
        if plus_key || chord == "+" {
            caps.push("+".into());
        }
    }
    caps
}

/// Height of a keycap in an area `area_height` tall for text of `px`.
fn keycap_height(font: &Font, area_height: f32, px: f32) -> f32 {
    (area_height - 6.0).min(font.line_height(px * KEYCAP_SCALE) + 6.0)
}

fn keycap_width(font: &Font, cap: &str, px: f32, height: f32) -> f32 {
    height.max(font.measure(cap, px * KEYCAP_SCALE).x + KEYCAP_PAD * 2.0)
}

/// How wide a row of keycaps is, and how tall one is, for text of `px`.
pub fn keycaps_size(font: &Font, keys: &str, px: f32, mac: bool) -> Vec2 {
    let height = font.line_height(px * KEYCAP_SCALE) + 6.0;
    let caps = keycap_split(keys, mac);
    let width: f32 = caps
        .iter()
        .map(|c| keycap_width(font, c, px, height))
        .sum::<f32>()
        + KEYCAP_GAP * caps.len().saturating_sub(1) as f32;
    Vec2::new(width, height)
}

fn paint_keycap<D: Draw2D>(
    d: &mut D,
    font: &Font,
    theme: &Theme,
    cap: &str,
    boxed: Rect,
    px: f32,
    alpha: f32,
    chosen: bool,
) {
    let alpha = alpha.min(1.0);
    let radius = KEYCAP_RADIUS;
    // Lifted away from both a popup background and a selected row's pill, with a 1 px edge so each cap stays crisp
    let fill_opaque = crate::theme::towards(
        theme.control().with_alpha(1.0),
        theme.text.with_alpha(1.0),
        if chosen { 0.16 } else { 0.10 },
    );
    let fill = fill_opaque.with_alpha(if chosen { 0.92 } else { 0.88 } * alpha);
    let border = theme
        .text
        .with_alpha(if chosen { 0.30 } else { 0.22 } * alpha);
    // The text is the theme's text, nudged to read on the fill where the fill took its colour from the text
    let text = ensure_contrast(theme.text.with_alpha(1.0), fill_opaque, READABLE_CONTRAST)
        .with_alpha(theme.text.a * alpha);
    d.rounded_rect(boxed, radius, fill);
    d.stroke_rect(boxed, radius, 1.0, border);
    let size = font.measure(cap, px * KEYCAP_SCALE);
    d.text(
        font,
        cap,
        boxed.center() - size * 0.5,
        px * KEYCAP_SCALE,
        text,
    );
}

/// Paints keys as keycaps from the right of `area`, giving back where the rest of the row has to stop. `ink` is
/// only read for its alpha, as in C# `UIKeycaps.PaintRight`.
pub fn paint_keycaps_right<D: Draw2D>(
    d: &mut D,
    font: &Font,
    theme: &Theme,
    keys: &str,
    area: Rect,
    px: f32,
    ink: Color,
    chosen: bool,
    mac: bool,
) -> f32 {
    let mut right = area.right();
    if keys.is_empty() {
        return right;
    }
    let caps = keycap_split(keys, mac);
    let height = keycap_height(font, area.height, px);
    for cap in caps.iter().rev() {
        let width = keycap_width(font, cap, px, height);
        let boxed = Rect::from_min_size(
            Vec2::new(right - width, area.center().y - height * 0.5),
            Vec2::new(width, height),
        );
        paint_keycap(d, font, theme, cap, boxed, px, ink.a, chosen);
        right -= width + KEYCAP_GAP;
    }
    right - KEYCAP_PAD * 2.0
}

/// Paints keys as keycaps from the left of `area`, cut off where the area ends, a column of a table.
pub fn paint_keycaps_left<D: Draw2D>(
    d: &mut D,
    font: &Font,
    theme: &Theme,
    keys: &str,
    area: Rect,
    px: f32,
    ink: Color,
    chosen: bool,
    mac: bool,
) {
    if keys.is_empty() {
        return;
    }
    let caps = keycap_split(keys, mac);
    let height = keycap_height(font, area.height, px);
    d.clipped(area, |d| {
        let mut left = area.x;
        for cap in &caps {
            let width = keycap_width(font, cap, px, height);
            let boxed = Rect::from_min_size(
                Vec2::new(left, area.center().y - height * 0.5),
                Vec2::new(width, height),
            );
            paint_keycap(d, font, theme, cap, boxed, px, ink.a, chosen);
            left += width + KEYCAP_GAP;
        }
    });
}

/// A row of keycaps for a keys string such as `"Ctrl+K Ctrl+S"`, the one look the command list and the key table
/// give their shortcuts. Painted from the left of its bounds and cut off at their end.
pub struct Keycaps {
    pub keys: String,
    pub font_size: f32,
    /// Whether the row sits on a chosen row's pill, which lifts the caps a little.
    pub chosen: bool,
    /// Writes the keys the way a Mac does when `Some(true)`, as written when `Some(false)`; `None` is the build's
    /// platform ([`PRIMARY_IS_COMMAND`]).
    pub mac: Option<bool>,
    cache: SharedPaint,
}

impl Keycaps {
    pub fn new(keys: impl Into<String>) -> Self {
        Self {
            keys: keys.into(),
            font_size: 13.0,
            chosen: false,
            mac: None,
            cache: SharedPaint::new(),
        }
    }

    pub fn with_chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    pub fn with_font_size(mut self, px: f32) -> Self {
        self.font_size = px.max(1.0);
        self
    }

    fn is_mac(&self) -> bool {
        self.mac.unwrap_or(PRIMARY_IS_COMMAND)
    }
}

impl Widget for Keycaps {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        keycaps_size(font, &self.keys, self.font_size, self.is_mac())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.keys.is_empty() || ctx.bounds.is_empty() {
            return;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(&self.keys, self.chosen, self.is_mac()), &mut hasher);
        std::hash::Hasher::write_u32(&mut hasher, self.font_size.to_bits());
        let revision = std::hash::Hasher::finish(&hasher);
        let (px, chosen, mac, enabled) = (self.font_size, self.chosen, self.is_mac(), ctx.enabled);
        self.cache
            .paint_widget(ctx, revision, |list, font, theme, bounds| {
                let ink = disabled_color(theme.text, enabled);
                paint_keycaps_left(list, font, theme, &self.keys, bounds, px, ink, chosen, mac);
            });
    }
}

// ============================================================================
// GlowField
// ============================================================================

/// One soft bloom of light in a [`GlowField`], matching C# `GlowBloom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowBloom {
    /// Where its middle is as a share of the field, `(0, 0)` the bottom left and `(1, 1)` the top right as in C#.
    pub at: Vec2,
    /// How far it reaches as a share of the field's longer side.
    pub reach: f32,
    /// Its colour; the alpha is how strong it is.
    pub color: Color,
}

const GLOW_MIN_VISIBLE_ALPHA: f32 = 0.001;
const GLOW_OPAQUE_ALPHA: f32 = 0.999;

fn hash_color(hasher: &mut impl std::hash::Hasher, color: Color) {
    for v in [color.r, color.g, color.b, color.a] {
        hasher.write_u32((v + 0.0).to_bits());
    }
}

fn hash_rect(hasher: &mut impl std::hash::Hasher, rect: Rect) {
    for v in [rect.x, rect.y, rect.width, rect.height] {
        hasher.write_u32((v + 0.0).to_bits());
    }
}

/// A field of soft light, a base colour with big blooms of colour fading out over it, for glass to sit over.
/// Matches C# `GlowField`. Every bloom is a soft disc, a mesh of a few rings, so the field is a few dozen small
/// meshes at any size. Add it as a widget under the others and make its node disabled (`Ui::set_enabled`) so the
/// pointer passes through to what is over it.
///
/// A [`hole`](Self::hole) is left unpainted for whatever is drawn under the module to show through; the field is
/// painted round it in four strips. The painted result is recorded once and replayed while the field, its colours,
/// the hole, the scale and the theme stay as they were.
///
/// Deviation: C# raises the blooms' brightness with the display's HDR headroom (`UIHdr`); this port is SDR only and
/// paints them at their own colour.
pub struct GlowField {
    /// What is under the blooms.
    pub base: Color,
    /// A colour laid over the blooms, quieting them to the window's own tone. An opaque veil hides all else.
    pub veil: Color,
    /// The blooms, painted in this order, the later over the earlier.
    pub blooms: Vec<GlowBloom>,
    /// A part of the field left unpainted, in the same space as the field. The compositor sets it each time the
    /// part it shows through moves.
    pub hole: Option<Rect>,
    /// What the widget measures to, zero to take what the layout gives.
    pub size: Vec2,
    cache: SharedPaint,
}

impl Default for GlowField {
    fn default() -> Self {
        Self::new()
    }
}

impl GlowField {
    pub fn new() -> Self {
        Self {
            base: Color::rgba(0.05, 0.06, 0.09, 1.0),
            veil: Color::rgba(0.0, 0.0, 0.0, 0.0),
            blooms: Vec::new(),
            hole: None,
            size: Vec2::ZERO,
            cache: SharedPaint::new(),
        }
    }

    pub fn with_hole(mut self, hole: Option<Rect>) -> Self {
        self.hole = hole;
        self
    }

    pub fn with_veil(mut self, veil: Color) -> Self {
        self.veil = veil;
        self
    }

    /// Sets the hole, `None` for none. Painting follows with the next frame.
    pub fn set_hole(&mut self, hole: Option<Rect>) {
        self.hole = hole;
    }

    /// The base and the blooms out of a theme's colours, as C# `UseSkin`: a deepened base under six blooms of the
    /// accent and the syntax colours, fainter on a light theme.
    pub fn use_theme(&mut self, theme: &Theme) {
        let strength = if theme.is_dark() { 1.0 } else { 0.55 };
        let under = theme.background.with_alpha(1.0);
        self.base = if theme.is_dark() {
            under.lerp(Color::rgba(0.028, 0.033, 0.058, 1.0), 0.44)
        } else {
            under.lerp(theme.surface.with_alpha(1.0), 0.35)
        };
        let bloom = |at: Vec2, reach: f32, color: Color, alpha: f32| GlowBloom {
            at,
            reach,
            color: color.with_alpha(alpha * strength),
        };
        let type_color = syntax_color(theme, SyntaxKind::Type);
        let keyword = syntax_color(theme, SyntaxKind::Keyword);
        let directive = syntax_color(theme, SyntaxKind::Directive);
        let method = syntax_color(theme, SyntaxKind::Method);
        self.blooms.clear();
        self.blooms.extend([
            bloom(Vec2::new(0.08, -0.05), 0.62, theme.accent, 0.34),
            bloom(Vec2::new(0.95, 1.02), 0.64, type_color, 0.28),
            bloom(Vec2::new(0.14, 0.92), 0.48, keyword, 0.25),
            bloom(Vec2::new(0.96, 0.08), 0.50, directive, 0.22),
            bloom(Vec2::new(0.28, 0.62), 0.56, method, 0.24),
            bloom(Vec2::new(0.74, 0.38), 0.58, type_color, 0.22),
        ]);
    }

    /// A number that is another whenever anything that is painted changed. An opaque veil hides the base and the
    /// blooms, so only the veil, the hole and the field count then, as C# `PaintVersion`.
    pub fn revision(&self, field: Rect) -> u64 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        hash_rect(&mut h, field);
        hash_color(&mut h, self.veil);
        match self.hole_in(field) {
            Some(cut) => {
                h.write_u8(1);
                hash_rect(&mut h, cut);
            }
            None => h.write_u8(0),
        }
        if self.veil.a < GLOW_OPAQUE_ALPHA {
            h.write_u32(horizon_graphics::UiHdr::effective_headroom().to_bits());
            hash_color(&mut h, self.base);
            h.write_usize(self.blooms.len());
            for bloom in &self.blooms {
                h.write_u32((bloom.at.x + 0.0).to_bits());
                h.write_u32((bloom.at.y + 0.0).to_bits());
                h.write_u32((bloom.reach + 0.0).to_bits());
                hash_color(&mut h, bloom.color);
            }
        }
        h.finish()
    }

    fn hole_in(&self, field: Rect) -> Option<Rect> {
        let raw = self.hole.filter(|h| !h.is_empty())?;
        field.intersection(raw).filter(|r| !r.is_empty())
    }

    /// Paints the field into any target, a canvas or a list.
    pub fn paint_into<D: Draw2D>(&self, d: &mut D, field: Rect) {
        if field.is_empty() {
            return;
        }
        let opaque_veil = self.veil.a >= GLOW_OPAQUE_ALPHA;
        let has_veil = self.veil.a > GLOW_MIN_VISIBLE_ALPHA;
        let has_base = !opaque_veil && self.base.a > GLOW_MIN_VISIBLE_ALPHA;
        let has_blooms = !opaque_veil
            && self
                .blooms
                .iter()
                .any(|b| b.color.a > GLOW_MIN_VISIBLE_ALPHA && b.reach > 0.0);
        if !has_veil && !has_base && !has_blooms {
            return;
        }
        let strips = match self.hole_in(field) {
            // The one over the hole, the one under it and the two beside it, the field cut down to each
            Some(cut) => vec![
                Rect::from_corners(field.min(), Vec2::new(field.right(), cut.top())),
                Rect::from_corners(Vec2::new(field.left(), cut.bottom()), field.max()),
                Rect::from_corners(
                    Vec2::new(field.left(), cut.top()),
                    Vec2::new(cut.left(), cut.bottom()),
                ),
                Rect::from_corners(
                    Vec2::new(cut.right(), cut.top()),
                    Vec2::new(field.right(), cut.bottom()),
                ),
            ],
            None => vec![field],
        };
        for area in strips {
            self.paint_in(d, area, field, opaque_veil, has_base, has_blooms, has_veil);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_in<D: Draw2D>(
        &self,
        d: &mut D,
        area: Rect,
        field: Rect,
        opaque_veil: bool,
        has_base: bool,
        has_blooms: bool,
        has_veil: bool,
    ) {
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        if opaque_veil {
            // An opaque veil hides the base and the blooms under it
            d.fill_rect(area, self.veil.clamped());
            return;
        }
        let layers = |d: &mut D| {
            if has_base {
                d.fill_rect(area, self.base.clamped());
            }
            if has_blooms {
                let boost = horizon_graphics::UiHdr::emissive_boost(1.2, 1.75);
                let longest = field.width.max(field.height);
                for bloom in &self.blooms {
                    if bloom.color.a <= GLOW_MIN_VISIBLE_ALPHA || bloom.reach <= 0.0 {
                        continue;
                    }
                    // C# is Y-up, the share is measured up from the field's bottom
                    let middle = Vec2::new(
                        field.x + bloom.at.x * field.width,
                        field.bottom() - bloom.at.y * field.height,
                    );
                    let reach = bloom.reach * longest;
                    let extent = reach + 1.0;
                    if middle.x + extent < area.left()
                        || middle.x - extent > area.right()
                        || middle.y + extent < area.top()
                        || middle.y - extent > area.bottom()
                    {
                        continue;
                    }
                    // A disc with no middle to speak of, fading from its centre out to its reach
                    let ink = horizon_graphics::UiHdr::boost_rgb(bloom.color.clamped(), boost);
                    d.soft_disc(middle, 0.0, reach, ink);
                }
            }
            if has_veil {
                d.fill_rect(area, self.veil.clamped());
            }
        };
        if has_blooms {
            d.clipped(area, layers);
        } else {
            layers(d);
        }
    }
}

impl Widget for GlowField {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.size
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let revision = self.revision(ctx.bounds);
        self.cache
            .paint_widget(ctx, revision, |list, _font, _theme, bounds| {
                self.paint_into(list, bounds);
            });
    }
}

// ============================================================================
// Lights
// ============================================================================

/// Most keyed lights a [`Lights`] keeps, as C#.
pub const MAX_LIGHTS: usize = 16;
/// Most ripples a [`Lights`] keeps, as C#.
pub const MAX_RIPPLES: usize = 24;

#[derive(Clone, Copy, Debug)]
struct Light {
    key: u64,
    at: Vec2,
    radius: f32,
    color: Color,
    target_at: Vec2,
    target_radius: f32,
    target_color: Color,
    level: f32,
    asked: bool,
}

#[derive(Clone, Copy, Debug)]
struct Ripple {
    at: Vec2,
    color: Color,
    reach: f32,
    life: f32,
    thickness: f32,
    age: f32,
}

/// Soft pools of light and expanding rings over a module, matching C# `Lights`: a pool of light under the pointer
/// in a glass panel, a ring where something was pressed. Give it the whole module's bounds and make its node
/// disabled (`Ui::set_enabled`) so the pointer passes through; it never takes input.
///
/// A pool is kept alive by asking for it every frame with [`shine`](Self::shine), before the frame's tick: it eases
/// to where it is asked to be at `follow` per second, fades in at `fade` per second and, once it is not asked for
/// any more, fades out and is dropped. [`ripple`](Self::ripple) starts a ring that grows and fades on its own.
///
/// Painting is recorded and replayed while nothing moves: pools that sit still at full strength cost a replay,
/// rings and pools in motion repaint every frame, which [`Lights::lit`] tells the owner of.
pub struct Lights {
    /// How fast a pool goes to where it is asked to be, per second (exponential), 20 as C#.
    pub follow: f32,
    /// How fast a pool fades in and out, per second (exponential), 10 as C#.
    pub fade: f32,
    lights: Vec<Light>,
    ripples: Vec<Ripple>,
    revision: crate::draw_list::Revision,
    active: bool,
    cache: SharedPaint,
}

impl Default for Lights {
    fn default() -> Self {
        Self::new()
    }
}

/// Distance and level under which a pool counts as arrived.
const LIGHT_EPSILON: f32 = 0.002;

impl Lights {
    pub fn new() -> Self {
        Self {
            follow: 20.0,
            fade: 10.0,
            lights: Vec::new(),
            ripples: Vec::new(),
            revision: Default::default(),
            active: false,
            cache: SharedPaint::new(),
        }
    }

    /// Asks for a pool of light `key` at `at` (the module's space) with the given radius and colour, for this
    /// frame. A new pool appears where it is asked for and fades in; one the table has no room for is ignored.
    pub fn shine(&mut self, key: u64, at: Vec2, radius: f32, color: Color) {
        if let Some(light) = self.lights.iter_mut().find(|l| l.key == key) {
            light.target_at = at;
            light.target_radius = radius;
            light.target_color = color;
            light.asked = true;
            return;
        }
        if self.lights.len() >= MAX_LIGHTS {
            return;
        }
        self.lights.push(Light {
            key,
            at,
            radius,
            color,
            target_at: at,
            target_radius: radius,
            target_color: color,
            level: 0.0,
            asked: true,
        });
    }

    /// Starts a ring at `at` that grows to `reach` and fades over `life` seconds, `thickness` thick at the start.
    /// C#'s defaults are a reach of 48, a life of 0.45 s and a thickness of 2.
    pub fn ripple(&mut self, at: Vec2, color: Color, reach: f32, life: f32, thickness: f32) {
        if self.ripples.len() >= MAX_RIPPLES {
            self.ripples.remove(0);
        }
        self.ripples.push(Ripple {
            at,
            color,
            reach,
            life: life.max(0.01),
            thickness,
            age: 0.0,
        });
        self.revision.bump();
    }

    /// A ring with the C# defaults.
    pub fn ripple_at(&mut self, at: Vec2, color: Color) {
        self.ripple(at, color, 48.0, 0.45, 2.0);
    }

    /// Drops every pool and ring at once.
    pub fn clear(&mut self) {
        self.lights.clear();
        self.ripples.clear();
        self.revision.bump();
    }

    /// Whether anything is lit or moving, for an owner deciding whether to keep the widget in the tree.
    pub fn lit(&self) -> bool {
        !self.lights.is_empty() || !self.ripples.is_empty()
    }

    /// Whether the last tick changed what is painted, a ring alive or a pool on its way, so a following tick will too.
    pub fn animating(&self) -> bool {
        self.active
    }

    fn moving(l: &Light) -> bool {
        let goal = if l.asked { 1.0 } else { 0.0 };
        (l.level - goal).abs() > LIGHT_EPSILON
            || l.at.distance(l.target_at) > LIGHT_EPSILON
            || (l.radius - l.target_radius).abs() > LIGHT_EPSILON
            || l.color != l.target_color
    }

    /// Advances the pools and rings by `dt`, what the widget's tick does. Public so a host can drive it directly.
    pub fn step(&mut self, dt: f32) -> bool {
        if dt <= 0.0 {
            return self.active;
        }
        let follow = 1.0 - (-self.follow.max(0.0) * dt).exp();
        let fade = 1.0 - (-self.fade.max(0.0) * dt).exp();
        let mut changed = false;
        for l in &mut self.lights {
            if Self::moving(l) {
                changed = true;
            }
            l.at += (l.target_at - l.at) * follow;
            l.radius += (l.target_radius - l.radius) * follow;
            l.color = l.color.lerp(l.target_color, follow);
            if l.at.distance(l.target_at) <= LIGHT_EPSILON {
                l.at = l.target_at;
            }
            if (l.radius - l.target_radius).abs() <= LIGHT_EPSILON {
                l.radius = l.target_radius;
            }
            let goal = if l.asked { 1.0 } else { 0.0 };
            l.level += (goal - l.level) * fade;
            if (l.level - goal).abs() <= LIGHT_EPSILON {
                l.level = goal;
            }
            // Asked for again by the owner before the next tick, or not
            l.asked = false;
        }
        let before = self.lights.len();
        self.lights.retain(|l| l.level > 0.0 || l.asked);
        changed |= self.lights.len() != before;
        for r in &mut self.ripples {
            r.age += dt;
        }
        let rings = self.ripples.len();
        self.ripples.retain(|r| r.age < r.life);
        changed |= rings > 0;
        if changed {
            self.revision.bump();
        }
        self.active = changed;
        changed
    }

    /// Paints the pools and rings into any target, a canvas or a list.
    pub fn paint_into<D: Draw2D>(&self, d: &mut D, area: Rect) {
        if area.is_empty() {
            return;
        }
        d.clipped(area, |d| {
            for l in &self.lights {
                let alpha = l.color.a * l.level;
                if alpha <= GLOW_MIN_VISIBLE_ALPHA || l.radius <= 0.0 {
                    continue;
                }
                // A solid middle of a third of the radius, fading out the rest of the way
                let core = l.radius * 0.3;
                d.soft_disc(l.at, core, l.radius - core, l.color.with_alpha(alpha));
            }
            for r in &self.ripples {
                let t = (r.age / r.life).clamp(0.0, 1.0);
                let alpha = r.color.a * (1.0 - t) * (1.0 - t);
                if alpha <= GLOW_MIN_VISIBLE_ALPHA {
                    continue;
                }
                let radius = (r.reach * (1.0 - (1.0 - t).powi(3))).max(1.0);
                let thickness = (r.thickness * (1.0 - 0.6 * t)).max(0.75);
                d.ring(r.at, radius, thickness, r.color.with_alpha(alpha));
            }
        });
    }
}

impl Widget for Lights {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::ZERO
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.step(dt) {
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.lit() {
            return;
        }
        let revision = self.revision.get();
        self.cache
            .paint_widget(ctx, revision, |list, _font, _theme, bounds| {
                self.paint_into(list, bounds);
            });
    }
}

// ============================================================================
// Badge, Chip & Notice
// ============================================================================

/// Status/count pill matching C# `Badge`.
pub struct Badge {
    pub text: String,
    pub icon: String,
    pub tone: Tone,
    pub color: Option<Color>,
    pub dot: bool,
    pub pulse: bool,
    pub font_size: f32,
    /// Opacity multiplier for the pill fill (`0.16` matches C# `Badge.FILL`).
    pub fill_alpha: f32,
    /// Opacity multiplier for the pill outline rim (`0.32` matches C# `Badge.RIM`).
    pub rim_alpha: f32,
    beat: f32,
}

impl Default for Badge {
    fn default() -> Self {
        Self::new("")
    }
}

impl Badge {
    const PAD: f32 = 7.0;
    const INNER_GAP: f32 = 5.0;
    const TALL: f32 = 1.45;
    const FILL_ALPHA: f32 = 0.16;
    const RIM_ALPHA: f32 = 0.32;
    const BEAT_SECONDS: f32 = 2.0;

    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon: String::new(),
            tone: Tone::Neutral,
            color: None,
            dot: false,
            pulse: false,
            font_size: 12.0,
            fill_alpha: Self::FILL_ALPHA,
            rim_alpha: Self::RIM_ALPHA,
            beat: 0.0,
        }
    }

    pub fn with_fill_alpha(mut self, alpha: f32) -> Self {
        self.fill_alpha = alpha.clamp(0.0, 1.0);
        self
    }

    pub fn with_rim_alpha(mut self, alpha: f32) -> Self {
        self.rim_alpha = alpha.clamp(0.0, 1.0);
        self
    }

    pub fn with_tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    pub fn with_dot(mut self, dot: bool, pulse: bool) -> Self {
        self.dot = dot;
        self.pulse = pulse;
        self
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
}

impl Widget for Badge {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let px = if self.font_size > 0.0 {
            self.font_size
        } else {
            12.0
        };
        let line = font.line_height(px);
        let height = (line * Self::TALL).round();
        let mut width = Self::PAD * 2.0
            + if self.text.is_empty() {
                0.0
            } else {
                font.measure(&self.text, px).x
            };
        if !self.icon.is_empty() {
            width += line
                + if self.text.is_empty() {
                    0.0
                } else {
                    Self::INNER_GAP
                };
        }
        if self.dot {
            width += line * 0.45
                + if !self.text.is_empty() || !self.icon.is_empty() {
                    Self::INNER_GAP
                } else {
                    0.0
                };
        }
        Vec2::new(width.max(height).ceil(), height)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.dot && self.pulse && dt > 0.0 {
            self.beat = (self.beat + dt / Self::BEAT_SECONDS) % 1.0;
            ctx.redraw();
        } else if !self.pulse && self.beat != 0.0 {
            self.beat = 0.0;
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let px = if self.font_size > 0.0 {
            self.font_size
        } else {
            12.0
        };
        let line = ctx.font.line_height(px);
        let fill_alpha = self.fill_alpha.clamp(0.0, 1.0);
        let rim_alpha = self.rim_alpha.clamp(0.0, 1.0);
        let base = resolved_tone_color(ctx.theme, self.tone, self.color);
        let ink = if self.color.is_some() {
            base
        } else {
            badge_readable_ink(ctx.theme, base, fill_alpha)
        };
        let fill = disabled_color(base.with_alpha(base.a * fill_alpha), ctx.enabled);
        let rim = disabled_color(base.with_alpha(base.a * rim_alpha), ctx.enabled);
        let ink = disabled_color(ink, ctx.enabled);
        let radius = ctx.bounds.height * 0.5;

        ctx.canvas.rounded_rect(ctx.bounds, radius, fill);
        ctx.canvas.stroke_rect(ctx.bounds, radius, 1.0, rim);

        let mut x = ctx.bounds.x + Self::PAD;
        let cy = ctx.bounds.center().y;

        if !self.icon.is_empty()
            && let Some(ch) = codicon_char(&self.icon)
        {
            let icon_rect = Rect::new(x, cy - line * 0.5, line, line);
            draw_codicon(ctx.canvas, ch, icon_rect, ink, ctx.scale);
            x += line + Self::INNER_GAP;
        }

        if self.dot {
            let r = line * 0.225;
            let dot_center = Vec2::new(x + r, cy);
            if self.pulse {
                let glow_r = r * (1.0 + self.beat * 1.6);
                let glow_alpha = base.a * 0.45 * (1.0 - self.beat);
                ctx.canvas
                    .circle(dot_center, glow_r, base.with_alpha(glow_alpha));
            }
            ctx.canvas.circle(dot_center, r, ink);
            x += r * 2.0 + Self::INNER_GAP;
        }

        if !self.text.is_empty() {
            let text_sz = ctx.font.measure(&self.text, px);
            let avail = (ctx.bounds.right() - Self::PAD - x).max(0.0);
            let shown = trim_text(ctx.font, &self.text, px, avail, TextTrimming::End);
            let ty = cy - text_sz.y * 0.5;
            ctx.canvas.text(ctx.font, &shown, Vec2::new(x, ty), px, ink);
        }
    }
}

/// Interactive/selectable pill matching C# `Chip`.
pub struct Chip {
    pub text: String,
    pub icon: String,
    pub dot_color: Option<Color>,
    pub count: Option<usize>,
    pub selected: bool,
    pub tone: Tone,
    pub interactive: bool,
    pub font_size: f32,
    /// Whether a click or Enter flips [`selected`](Self::selected) itself. C# `Chip` only raises `OnPressed` and the
    /// owner sets `Selected`; this port flipped it itself from the start, so that stays the default and a chip that
    /// follows an owner's state (a filter that may refuse) turns it off. The press is raised either way.
    pub toggles: bool,
}

impl Default for Chip {
    fn default() -> Self {
        Self::new("")
    }
}

impl Chip {
    const PAD_X: f32 = 8.0;
    const GAP: f32 = 5.0;
    const DOT_SIZE: f32 = 6.0;

    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon: String::new(),
            dot_color: None,
            count: None,
            selected: false,
            tone: Tone::Accent,
            interactive: true,
            font_size: 12.0,
            toggles: true,
        }
    }

    /// A chip that only raises a press and leaves [`selected`](Self::selected) to its owner, as C# does.
    pub fn with_toggles(mut self, toggles: bool) -> Self {
        self.toggles = toggles;
        self
    }

    fn display_text(&self) -> String {
        match self.count {
            Some(c) => format!("{}  {}", self.text, c),
            None => self.text.clone(),
        }
    }
}

impl Widget for Chip {
    fn focusable(&self) -> bool {
        self.interactive
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let px = if self.font_size > 0.0 {
            self.font_size
        } else {
            12.0
        };
        let h = (font.line_height(px) * 1.55).max(22.0).round();
        let mut w = Self::PAD_X * 2.0;
        let mut parts = 0usize;
        if self.dot_color.is_some() {
            w += Self::DOT_SIZE;
            parts += 1;
        }
        if !self.icon.is_empty() && codicon_char(&self.icon).is_some() {
            w += (h * 0.52).round();
            parts += 1;
        }
        let text = self.display_text();
        if !text.is_empty() {
            w += font.measure(&text, px).x;
            parts += 1;
        }
        w += parts.saturating_sub(1) as f32 * Self::GAP;
        Vec2::new(w.ceil(), h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let px = if self.font_size > 0.0 {
            self.font_size
        } else {
            12.0
        };
        let tokens = Tokens::new(*ctx.theme);
        let radius = ctx.bounds.height * 0.5;
        let (fill, border, ink) = if self.selected {
            let r = tokens.resolve_tone(self.tone, true);
            (r.fill, r.border, r.ink)
        } else {
            let fill = if ctx.pressed {
                ctx.theme.elevated
            } else if ctx.hovered && self.interactive {
                ctx.theme.control()
            } else {
                ctx.theme.surface
            };
            (fill, ctx.theme.border, ctx.theme.text)
        };

        ctx.canvas
            .rounded_rect(ctx.bounds, radius, disabled_color(fill, ctx.enabled));
        if border.a > 0.0 {
            ctx.canvas
                .stroke_rect(ctx.bounds, radius, 1.0, disabled_color(border, ctx.enabled));
        }

        let mut x = ctx.bounds.x + Self::PAD_X;
        let cy = ctx.bounds.center().y;
        if let Some(dot) = self.dot_color {
            ctx.canvas.circle(
                Vec2::new(x + Self::DOT_SIZE * 0.5, cy),
                Self::DOT_SIZE * 0.5,
                disabled_color(dot, ctx.enabled),
            );
            x += Self::DOT_SIZE + Self::GAP;
        }
        if !self.icon.is_empty()
            && let Some(ch) = codicon_char(&self.icon)
        {
            let side = (ctx.bounds.height * 0.52).round();
            draw_codicon(
                ctx.canvas,
                ch,
                Rect::new(x, cy - side * 0.5, side, side),
                disabled_color(ink, ctx.enabled),
                ctx.scale,
            );
            x += side + Self::GAP;
        }
        let text = self.display_text();
        if !text.is_empty() {
            let avail = (ctx.bounds.right() - Self::PAD_X - x).max(0.0);
            let shown = trim_text(ctx.font, &text, px, avail, TextTrimming::End);
            let sz = ctx.font.measure(&shown, px);
            ctx.canvas.text(
                ctx.font,
                &shown,
                Vec2::new(x, cy - sz.y * 0.5),
                px,
                disabled_color(ink, ctx.enabled),
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.interactive || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p)
                if p.phase == Phase::Up
                    && p.button == MouseButton::Left
                    && ctx.bounds.contains(p.position) =>
            {
                if self.toggles {
                    self.selected = !self.selected;
                }
                ctx.emit(Action::Pressed);
                ctx.redraw();
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && matches!(key, Key::Enter | Key::KeypadEnter | Key::Space) => {
                if self.toggles {
                    self.selected = !self.selected;
                }
                ctx.emit(Action::Pressed);
                ctx.redraw();
                ctx.consume();
            }
            _ => {}
        }
    }
}

/// Semantic callout / banner box matching C# `Notice`.
pub struct Notice {
    pub text: String,
    pub tone: Tone,
    pub icon: String,
    pub accent_stripe: bool,
    pub font_size: f32,
}

impl Default for Notice {
    fn default() -> Self {
        Self::new("", Tone::Info)
    }
}

impl Notice {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            icon: String::new(),
            accent_stripe: true,
            font_size: 13.0,
        }
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    fn inner_rich(&self) -> RichText {
        let mut rt = RichText::new();
        rt.font_size = self.font_size;
        rt.selectable = false;
        // Notice.SyncLabel prepends the icon before Label resolves the whole string.
        // Only an unprefixed message can start with a localization key.
        if self.icon.is_empty() {
            crate::localization::with_text(&self.text, |message| {
                if !message.is_empty() {
                    rt.push_text(message);
                }
            });
        } else {
            rt.push_run(TextRun::icon(&self.icon).with_tone(self.tone));
            if !self.text.is_empty() {
                rt.push_text(&self.text);
            }
        }
        rt
    }
}

impl Widget for Notice {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let stripe = if self.accent_stripe { 6.0 } else { 0.0 };
        let pad_w = 20.0 + stripe;
        let inner_avail = Vec2::new((available.x - pad_w).max(1.0), available.y);
        let measured = self.inner_rich().measure(font, inner_avail);
        Vec2::new(measured.x + pad_w, (measured.y + 12.0).max(28.0))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let tokens = Tokens::new(*ctx.theme);
        let recipe = tokens.resolve_tone(self.tone, true);
        let radius = 6.0;
        ctx.canvas.rounded_rect(ctx.bounds, radius, recipe.fill);
        if recipe.border.a > 0.0 {
            ctx.canvas
                .stroke_rect(ctx.bounds, radius, 1.0, recipe.border);
        }
        if self.accent_stripe && ctx.bounds.height > 8.0 {
            let stripe_col = if self.tone == Tone::Neutral {
                ctx.theme.accent
            } else {
                ctx.theme.tone(self.tone)
            };
            let stripe_rect = Rect::new(
                ctx.bounds.x + 3.0,
                ctx.bounds.y + 4.0,
                3.0,
                ctx.bounds.height - 8.0,
            );
            ctx.canvas.rounded_rect(stripe_rect, 1.5, stripe_col);
        }
        let inset = Insets::new(if self.accent_stripe { 16.0 } else { 10.0 }, 6.0, 10.0, 6.0);
        let rt = self.inner_rich();
        let mut inner_ctx = Paint {
            canvas: ctx.canvas,
            font: ctx.font,
            theme: ctx.theme,
            bounds: ctx.bounds.inset(inset),
            viewport: ctx.viewport,
            scale: ctx.scale,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: ctx.enabled,
        };
        rt.paint(&mut inner_ctx);
    }
}

// ============================================================================
// Graph, Meter, SegmentBar, Sparkline & Readout
// ============================================================================

/// Right-aligned time-series bar + peak spike graph matching C# `Graph`.
pub struct Graph {
    values: Vec<f32>,
    peaks: Vec<f32>,
    pub count: usize,
    pub top: f32,
    pub line: f32,
    pub budget: f32,
    pub unit: String,
    pub boxed: bool,
    pub bar_width: f32,
    pub peaks_only: bool,
    pub color: Option<Color>,
    pub warn_color: Color,
    pub bad_color: Color,
    hovered_bar: Option<usize>,
}

impl Default for Graph {
    fn default() -> Self {
        Self::new(120)
    }
}

impl Graph {
    const INSET: f32 = 4.0;
    const STEPS: [f32; 6] = [1.0, 1.5, 2.0, 3.0, 5.0, 7.5];

    pub fn new(bars: usize) -> Self {
        let bars = bars.clamp(1, 4096);
        Self {
            values: vec![0.0; bars],
            peaks: vec![0.0; bars],
            count: 0,
            top: 1.0,
            line: 0.0,
            budget: 0.0,
            unit: String::new(),
            boxed: true,
            bar_width: 0.0,
            peaks_only: false,
            color: None,
            warn_color: Color::rgb(1.0, 0.74, 0.30),
            bad_color: Color::rgb(1.0, 0.40, 0.42),
            hovered_bar: None,
        }
    }

    pub fn bars(&self) -> usize {
        self.values.len()
    }

    pub fn set_bars(&mut self, bars: usize) {
        let bars = bars.clamp(1, 4096);
        if bars == self.values.len() {
            return;
        }
        self.values.resize(bars, 0.0);
        self.peaks.resize(bars, 0.0);
        self.count = self.count.min(bars);
    }

    /// Sets bar `bar` (0 = oldest, `bars - 1` = newest).
    pub fn set(&mut self, bar: usize, value: f32, peak: f32) {
        if let (Some(v), Some(p)) = (self.values.get_mut(bar), self.peaks.get_mut(bar)) {
            *v = value.max(0.0);
            *p = value.max(peak).max(0.0);
        }
    }

    /// Appends a newest sample on the right, shifting older bars left.
    pub fn push(&mut self, value: f32, peak: f32) {
        let n = self.values.len();
        self.values.copy_within(1..n, 0);
        self.peaks.copy_within(1..n, 0);
        self.values[n - 1] = value.max(0.0);
        self.peaks[n - 1] = value.max(peak).max(0.0);
        self.count = (self.count + 1).min(n);
    }

    pub fn clear(&mut self) {
        self.values.fill(0.0);
        self.peaks.fill(0.0);
        self.count = 0;
        self.hovered_bar = None;
    }

    pub fn value(&self, bar: usize) -> Option<(f32, f32)> {
        Some((*self.values.get(bar)?, *self.peaks.get(bar)?))
    }

    pub fn hovered_bar(&self) -> Option<usize> {
        self.hovered_bar
    }

    /// Rounds `value` up to `1, 1.5, 2, 3, 5, 7.5 * 10^k` matching C# `Graph.RoundUp`.
    pub fn round_up(value: f32) -> f32 {
        for power in -2..=6 {
            let decade = 10.0f32.powi(power);
            for step in Self::STEPS {
                let candidate = decade * step;
                if value <= candidate * 1.0001 {
                    return candidate;
                }
            }
        }
        value
    }

    fn against(&self, value: f32, fine: Color) -> Color {
        if self.budget <= 0.0 || value <= self.budget {
            fine
        } else if value <= self.budget * 2.0 {
            self.warn_color
        } else {
            self.bad_color
        }
    }

    fn layout_bars(&self, bounds: Rect) -> (f32, f32, usize, usize, f32, f32, f32, f32) {
        let inset = if self.boxed { Self::INSET } else { 0.0 };
        let left = bounds.x + inset;
        let span = (bounds.width - inset * 2.0).max(1.0);
        let top_y = bounds.y + inset;
        let bottom = bounds.bottom() - inset;
        let room = (bottom - top_y).max(1.0);
        let bars = self.values.len();
        let step = if self.bar_width > 0.0 {
            self.bar_width
        } else {
            span / bars as f32
        };
        let shown = if self.bar_width > 0.0 {
            bars.min((span / step).floor().max(1.0) as usize)
        } else {
            bars
        };
        let first = bars.saturating_sub(self.count.min(shown));
        let start = left + span - shown as f32 * step;
        (left, span, shown, first, start, step, bottom, room)
    }

    fn bar_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        if !bounds.contains(point) {
            return None;
        }
        let (_, _, shown, first, start, step, _, _) = self.layout_bars(bounds);
        let bars = self.values.len();
        let rel = point.x - start;
        if rel < 0.0 {
            return None;
        }
        let place = (rel / step).floor() as usize;
        if place >= shown {
            return None;
        }
        let idx = (bars - shown) + place;
        (idx >= first && idx < bars && self.peaks[idx] > 0.0).then_some(idx)
    }
}

impl Widget for Graph {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(240.0, 48.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let fine = self.color.unwrap_or(ctx.theme.accent);
        let top_val = self.top.max(0.0001);
        let (left, span, shown, first, start, step, bottom, room) = self.layout_bars(ctx.bounds);
        let bars = self.values.len();

        if self.boxed {
            ctx.canvas
                .rounded_rect(ctx.bounds, 5.0, ctx.theme.text.with_alpha(0.055));
            let mid_y = (bottom - room * 0.5).round();
            ctx.canvas.fill_rect(
                Rect::new(left, mid_y, span, 1.0),
                ctx.theme.text.with_alpha(0.075),
            );
        } else {
            ctx.canvas.fill_rect(
                Rect::new(left, bottom - 1.0, span, 1.0),
                ctx.theme.text.with_alpha(0.075),
            );
        }

        for i in first..bars {
            let mean = self.values[i];
            let peak = self.peaks[i];
            if peak <= 0.0 {
                continue;
            }
            let place = i - (bars - shown);
            let from = (start + place as f32 * step).round();
            let to = (from + 1.0).max((start + (place + 1) as f32 * step).round() - 1.0);
            let w = (to - from).max(1.0);
            let whole = (((peak / top_val).min(1.0) * room).round()).max(1.0);
            let highlighted = self.hovered_bar == Some(i);

            if self.peaks_only {
                let c = self.against(peak, fine);
                let c = if highlighted { c.with_alpha(1.0) } else { c };
                ctx.canvas
                    .fill_rect(Rect::new(from, bottom - whole, w, whole), c);
                continue;
            }

            let solid = (((mean / top_val).min(1.0) * room).round()).max(1.0);
            let solid_col =
                self.against(mean, fine)
                    .with_alpha(if highlighted { 1.0 } else { 0.9 });
            ctx.canvas
                .fill_rect(Rect::new(from, bottom - solid, w, solid), solid_col);

            if whole > solid {
                let spike = self.against(peak, fine);
                let alpha = if spike == fine { 0.36 } else { 0.95 };
                ctx.canvas.fill_rect(
                    Rect::new(from, bottom - whole, w, whole - solid),
                    spike.with_alpha(alpha),
                );
            }
        }

        if self.line > 0.0 && self.line <= top_val {
            let y = (bottom - (self.line / top_val) * room).round();
            ctx.canvas.dashed_line(
                Vec2::new(left, y),
                Vec2::new(left + span, y),
                1.0,
                ctx.theme.text.with_alpha(0.42),
                4.0,
                3.0,
                0.0,
            );
        }

        if self.boxed && (!self.unit.is_empty() || self.hovered_bar.is_some()) {
            let label = if let Some(idx) = self.hovered_bar
                && idx < bars
            {
                let v = self.values[idx];
                if self.unit.is_empty() {
                    format!("{v:.2}")
                } else {
                    format!("{v:.2} {}", self.unit)
                }
            } else {
                format!("{} {}", format_compact(top_val), self.unit)
            };
            let px = 11.0;
            let sz = ctx.font.measure(&label, px);
            let patch = Rect::new(
                ctx.bounds.x + 4.0,
                ctx.bounds.y + 3.0,
                sz.x + 8.0,
                sz.y + 3.0,
            );
            ctx.canvas
                .rounded_rect(patch, 4.0, ctx.theme.surface.with_alpha(0.76));
            ctx.canvas.text(
                ctx.font,
                &label,
                Vec2::new(patch.x + 4.0, patch.y + 1.5),
                px,
                ctx.theme.text.with_alpha(0.72),
            );
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.hovered_bar.is_some() {
            self.hovered_bar = None;
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        if let InputEvent::Pointer(p) = &event.event {
            match p.phase {
                Phase::Move => {
                    let hit = self.bar_at(ctx.bounds, p.position);
                    if hit != self.hovered_bar {
                        self.hovered_bar = hit;
                        ctx.redraw();
                    }
                }
                Phase::Up if p.button == MouseButton::Left => {
                    if let Some(bar) = self.bar_at(ctx.bounds, p.position) {
                        ctx.emit(Action::Selected(bar));
                        ctx.consume();
                    }
                }
                _ => {}
            }
        }
    }
}

fn format_compact(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Thin inline proportion/share bar matching C# `Meter`.
pub struct Meter {
    pub value: f32,
    pub segments: Vec<(f32, Color)>,
    pub color: Option<Color>,
    pub track_color: Option<Color>,
    pub default_size: Vec2,
}

impl Default for Meter {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl Meter {
    pub fn new(value: f32) -> Self {
        Self {
            value: value.clamp(0.0, 1.0),
            segments: Vec::new(),
            color: None,
            track_color: None,
            default_size: Vec2::new(50.0, 4.0),
        }
    }

    pub fn segmented(segments: Vec<(f32, Color)>) -> Self {
        Self {
            segments,
            ..Self::new(0.0)
        }
    }
}

impl Widget for Meter {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.default_size
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let track = ctx.bounds;
        if track.is_empty() {
            return;
        }
        let segmented = !self.segments.is_empty();
        let round = if segmented {
            3.0f32.min(track.height * 0.5)
        } else {
            track.height * 0.5
        };
        let track_col = self
            .track_color
            .unwrap_or_else(|| ctx.theme.text.with_alpha(0.09));
        ctx.canvas.rounded_rect(track, round, track_col);

        if segmented {
            let mut at = track.x;
            for (share, seg_col) in &self.segments {
                let wide = track.width * share.clamp(0.0, 1.0);
                if wide < 1.0 {
                    continue;
                }
                let drawn = (wide - 1.0).max(1.0);
                let end = (at + drawn).min(track.right());
                ctx.canvas.rounded_rect(
                    Rect::new(at, track.y, (end - at).max(0.0), track.height),
                    round,
                    *seg_col,
                );
                at += wide;
            }
        } else {
            let filled = (track.width * self.value.clamp(0.0, 1.0)).round();
            if filled >= 1.0 {
                let w = filled.max(track.height).min(track.width);
                ctx.canvas.rounded_rect(
                    Rect::new(track.x, track.y, w, track.height),
                    round,
                    self.color.unwrap_or(ctx.theme.accent),
                );
            }
        }
    }
}

/// One segment entry in [`SegmentBar`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarSegment {
    pub amount: f32,
    pub color: Color,
    pub id: usize,
}

/// Multi-part proportional bar with optional timeline marker matching C# `SegmentBar`.
pub struct SegmentBar {
    segments: Vec<BarSegment>,
    pub whole: f32,
    pub track_color: Option<Color>,
    pub marker: f32,
    pub marker_color: Option<Color>,
    pub ahead_opacity: f32,
    pub default_size: Vec2,
}

impl Default for SegmentBar {
    fn default() -> Self {
        Self::new()
    }
}

impl SegmentBar {
    pub const MAX_SEGMENTS: usize = 32;

    const SHADES: [Color; 8] = [
        Color::rgb(0.38, 0.62, 1.0),
        Color::rgb(0.27, 0.80, 0.76),
        Color::rgb(0.67, 0.54, 0.98),
        Color::rgb(1.0, 0.74, 0.30),
        Color::rgb(0.98, 0.50, 0.69),
        Color::rgb(0.47, 0.85, 0.47),
        Color::rgb(1.0, 0.59, 0.35),
        Color::rgb(0.60, 0.65, 0.74),
    ];

    pub fn new() -> Self {
        Self {
            segments: Vec::new(),
            whole: 0.0,
            track_color: None,
            marker: -1.0,
            marker_color: None,
            ahead_opacity: 1.0,
            default_size: Vec2::new(200.0, 8.0),
        }
    }

    pub fn shade(index: usize) -> Color {
        Self::SHADES[index % Self::SHADES.len()]
    }

    pub fn clear(&mut self) {
        self.segments.clear();
    }

    pub fn add(&mut self, amount: f32, color: Color, id: Option<usize>) {
        if self.segments.len() >= Self::MAX_SEGMENTS {
            return;
        }
        let next_id = id.unwrap_or(self.segments.len());
        self.segments.push(BarSegment {
            amount: amount.max(0.0),
            color,
            id: next_id,
        });
    }

    pub fn segments(&self) -> &[BarSegment] {
        &self.segments
    }
}

impl Widget for SegmentBar {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.default_size
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bar = ctx.bounds;
        if bar.is_empty() {
            return;
        }
        let track_col = self
            .track_color
            .unwrap_or_else(|| ctx.theme.text.with_alpha(0.055));
        ctx.canvas
            .rounded_rect(bar, 3.0f32.min(bar.height * 0.5), track_col);

        let whole = if self.whole > 0.0 {
            self.whole
        } else {
            self.segments.iter().map(|s| s.amount).sum()
        };
        if whole <= 0.0 {
            return;
        }

        let marked = self.marker >= 0.0;
        let line = if marked {
            ((self.marker / whole).min(1.0) * bar.width).round()
        } else {
            bar.width
        };
        let split = marked && self.ahead_opacity < 1.0;

        let mut along = 0.0f32;
        for seg in &self.segments {
            let from = ((along / whole) * bar.width).round();
            along += seg.amount;
            let to = (((along / whole).min(1.0)) * bar.width).round() - 1.0;
            if to - from < 2.0 {
                continue;
            }
            if !split {
                ctx.canvas.rounded_rect(
                    Rect::new(bar.x + from, bar.y, to - from, bar.height),
                    2.0,
                    seg.color,
                );
                continue;
            }
            let reached = to.min(line);
            if reached - from >= 1.0 {
                ctx.canvas.rounded_rect(
                    Rect::new(bar.x + from, bar.y, reached - from, bar.height),
                    2.0,
                    seg.color,
                );
            }
            let ahead = from.max(line);
            if to - ahead >= 1.0 {
                ctx.canvas.rounded_rect(
                    Rect::new(bar.x + ahead, bar.y, to - ahead, bar.height),
                    2.0,
                    seg.color
                        .with_alpha(seg.color.a * self.ahead_opacity.clamp(0.0, 1.0)),
                );
            }
        }

        if marked {
            ctx.canvas.fill_rect(
                Rect::new(bar.x + line - 1.0, bar.y - 3.0, 2.0, bar.height + 6.0),
                self.marker_color.unwrap_or(ctx.theme.text),
            );
        }
    }
}

/// Smooth polyline time-series sparkline chart.
pub struct Sparkline {
    pub values: Vec<f32>,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub stroke_width: f32,
    pub color: Option<Color>,
    pub show_dots: bool,
    pub boxed: bool,
    pub default_size: Vec2,
}

impl Default for Sparkline {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl Sparkline {
    pub fn new(values: Vec<f32>) -> Self {
        Self {
            values,
            min: None,
            max: None,
            stroke_width: 1.75,
            color: None,
            show_dots: false,
            boxed: true,
            default_size: Vec2::new(160.0, 36.0),
        }
    }

    pub fn push(&mut self, value: f32, max_points: usize) {
        self.values.push(value);
        if max_points > 0 && self.values.len() > max_points {
            let excess = self.values.len() - max_points;
            self.values.drain(..excess);
        }
    }
}

impl Widget for Sparkline {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.default_size
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        if self.boxed {
            ctx.canvas
                .rounded_rect(ctx.bounds, 4.0, ctx.theme.text.with_alpha(0.055));
        }
        if self.values.len() < 2 {
            return;
        }
        let area = ctx.bounds.inset(Insets::all(4.0));
        if area.is_empty() {
            return;
        }
        let lo = self
            .min
            .unwrap_or_else(|| self.values.iter().copied().fold(f32::INFINITY, f32::min));
        let hi = self.max.unwrap_or_else(|| {
            self.values
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max)
        });
        let span = (hi - lo).max(0.0001);
        let col = disabled_color(self.color.unwrap_or(ctx.theme.accent), ctx.enabled);
        let n = self.values.len();
        let pts: Vec<Vec2> = self
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = area.x + area.width * (i as f32 / (n - 1) as f32);
                let t = ((v - lo) / span).clamp(0.0, 1.0);
                let y = area.bottom() - t * area.height;
                Vec2::new(x, y)
            })
            .collect();
        ctx.canvas.polyline(&pts, self.stroke_width, col);
        if self.show_dots {
            for pt in &pts {
                ctx.canvas
                    .circle(*pt, (self.stroke_width * 1.3).max(2.0), col);
            }
        }
    }
}

/// Numeric readout with aligned smaller unit suffix matching C# `Readout`.
pub struct Readout {
    pub value: String,
    pub unit: String,
    pub text_size: f32,
    pub unit_size: f32,
    pub color: Option<Color>,
    pub unit_color: Option<Color>,
    pub align: Origin,
}

impl Default for Readout {
    fn default() -> Self {
        Self::new("0", "")
    }
}

impl Readout {
    const UNIT_GAP: f32 = 3.0;

    pub fn new(value: impl Into<String>, unit: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            unit: unit.into(),
            text_size: 16.0,
            unit_size: 12.0,
            color: None,
            unit_color: None,
            align: Origin::Left,
        }
    }

    pub fn set_number(&mut self, value: f32, decimals: usize) {
        let v = if value.is_finite() { value } else { 0.0 };
        use std::fmt::Write as _;
        self.value.clear();
        // Room for a sign, all 39 integer digits of f32::MAX and the decimal point.
        self.value.reserve(41 + decimals.min(usize::from(u16::MAX)));
        write!(self.value, "{v:.decimals$}").expect("writing to a String cannot fail");
    }
}

impl Widget for Readout {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let num = font.measure(&self.value, self.text_size);
        let lh = font.line_height(self.text_size);
        if self.unit.is_empty() {
            return Vec2::new(num.x, num.y.max(lh));
        }
        let unit = font.measure(&self.unit, self.unit_size);
        Vec2::new(num.x + Self::UNIT_GAP + unit.x, num.y.max(unit.y).max(lh))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let num_col = disabled_color(self.color.unwrap_or(ctx.theme.text), ctx.enabled);
        let num_sz = ctx.font.measure(&self.value, self.text_size);
        if self.unit.is_empty() {
            let pos = place_rect(num_sz, ctx.bounds, self.align).min();
            ctx.canvas
                .text(ctx.font, &self.value, pos, self.text_size, num_col);
            return;
        }

        let unit_col = disabled_color(
            self.unit_color.unwrap_or_else(|| {
                // Pre-blend in sRGB toward the theme surface so linear-space targets
                // don't wash out quiet unit text (C# blends `text` at 0.62 in sRGB).
                crate::theme::towards(
                    ctx.theme.surface.with_alpha(1.0),
                    ctx.theme.text.with_alpha(1.0),
                    0.62,
                )
                .with_alpha(ctx.theme.text.a)
            }),
            ctx.enabled,
        );
        let unit_sz = ctx.font.measure(&self.unit, self.unit_size);
        let whole = Vec2::new(
            num_sz.x + Self::UNIT_GAP + unit_sz.x,
            num_sz.y.max(unit_sz.y),
        );
        let box_rect = place_rect(whole, ctx.bounds, self.align);
        let num_y = box_rect.y + (whole.y - num_sz.y) * 0.5;
        let drop =
            (ctx.font.line_height(self.text_size) - ctx.font.line_height(self.unit_size)) * 0.26;
        let unit_y = box_rect.y + (whole.y - unit_sz.y) * 0.5 + drop;
        ctx.canvas.text(
            ctx.font,
            &self.value,
            Vec2::new(box_rect.x, num_y),
            self.text_size,
            num_col,
        );
        ctx.canvas.text(
            ctx.font,
            &self.unit,
            Vec2::new(box_rect.x + num_sz.x + Self::UNIT_GAP, unit_y),
            self.unit_size,
            unit_col,
        );
    }
}

// ============================================================================
// Sorted Codicon Table (from Assets/fonts/codicons/codicons.hor)
// ============================================================================

const CODICONS: &[(&str, u16)] = &[
    ("account", 60313),
    ("activate_breakpoints", 60055),
    ("add", 60000),
    ("alert", 60012),
    ("archive", 60056),
    ("array", 60042),
    ("arrow_both", 60057),
    ("arrow_circle_down", 60412),
    ("arrow_circle_left", 60413),
    ("arrow_circle_right", 60414),
    ("arrow_circle_up", 60415),
    ("arrow_down", 60058),
    ("arrow_left", 60059),
    ("arrow_right", 60060),
    ("arrow_small_down", 60061),
    ("arrow_small_left", 60062),
    ("arrow_small_right", 60063),
    ("arrow_small_up", 60064),
    ("arrow_swap", 60363),
    ("arrow_up", 60065),
    ("azure", 60376),
    ("azure_devops", 60392),
    ("beaker", 60025),
    ("beaker_stop", 60385),
    ("bell", 60066),
    ("bell_dot", 60314),
    ("bell_slash", 60424),
    ("bell_slash_dot", 60425),
    ("blank", 60419),
    ("bold", 60067),
    ("book", 60068),
    ("bookmark", 60069),
    ("bracket", 60175),
    ("bracket_dot", 60389),
    ("bracket_error", 60390),
    ("briefcase", 60076),
    ("broadcast", 60077),
    ("browser", 60078),
    ("bug", 60079),
    ("calendar", 60080),
    ("call_incoming", 60306),
    ("call_outgoing", 60307),
    ("case_sensitive", 60081),
    ("check", 60082),
    ("check_all", 60337),
    ("checklist", 60083),
    ("chevron_down", 60084),
    ("chevron_left", 60085),
    ("chevron_right", 60086),
    ("chevron_up", 60087),
    ("chip", 60441),
    ("chrome_close", 60088),
    ("chrome_maximize", 60089),
    ("chrome_minimize", 60090),
    ("chrome_restore", 60091),
    ("circle", 60092),
    ("circle_filled", 60017),
    ("circle_large", 60341),
    ("circle_large_filled", 60340),
    ("circle_large_outline", 60341),
    ("circle_outline", 60092),
    ("circle_slash", 60093),
    ("circle_small", 60423),
    ("circle_small_filled", 60298),
    ("circuit_board", 60094),
    ("clear_all", 60095),
    ("clippy", 60096),
    ("clock", 60034),
    ("clone", 60024),
    ("close", 60022),
    ("close_all", 60097),
    ("close_dirty", 60017),
    ("cloud", 60330),
    ("cloud_download", 60098),
    ("cloud_upload", 60099),
    ("code", 60100),
    ("code_oss", 60459),
    ("coffee", 60437),
    ("collapse_all", 60101),
    ("color_mode", 60102),
    ("combine", 60342),
    ("comment", 60011),
    ("comment_add", 60011),
    ("comment_discussion", 60103),
    ("comment_draft", 60430),
    ("comment_unresolved", 60426),
    ("compare_changes", 60157),
    ("compass", 60373),
    ("compass_active", 60375),
    ("compass_dot", 60374),
    ("console", 60037),
    ("copilot", 60446),
    ("copy", 60364),
    ("coverage", 60462),
    ("cpu", 60441),
    ("credit_card", 60105),
    ("dash", 60108),
    ("dashboard", 60109),
    ("database", 60110),
    ("debug", 60120),
    ("debug_all", 60380),
    ("debug_alt", 60305),
    ("debug_alt_small", 60328),
    ("debug_breakpoint", 60017),
    ("debug_breakpoint_conditional", 60071),
    ("debug_breakpoint_conditional_disabled", 60071),
    ("debug_breakpoint_conditional_unverified", 60070),
    ("debug_breakpoint_data", 60073),
    ("debug_breakpoint_data_disabled", 60073),
    ("debug_breakpoint_data_unverified", 60072),
    ("debug_breakpoint_disabled", 60017),
    ("debug_breakpoint_function", 60296),
    ("debug_breakpoint_function_disabled", 60296),
    ("debug_breakpoint_function_unverified", 60295),
    ("debug_breakpoint_log", 60075),
    ("debug_breakpoint_log_disabled", 60075),
    ("debug_breakpoint_log_unverified", 60074),
    ("debug_breakpoint_unsupported", 60300),
    ("debug_breakpoint_unverified", 60092),
    ("debug_console", 60315),
    ("debug_continue", 60111),
    ("debug_continue_small", 60384),
    ("debug_coverage", 60381),
    ("debug_disconnect", 60112),
    ("debug_hint", 60017),
    ("debug_line_by_line", 60368),
    ("debug_pause", 60113),
    ("debug_rerun", 60352),
    ("debug_restart", 60114),
    ("debug_restart_frame", 60304),
    ("debug_reverse_continue", 60302),
    ("debug_stackframe", 60299),
    ("debug_stackframe_active", 60297),
    ("debug_stackframe_dot", 60298),
    ("debug_stackframe_focused", 60299),
    ("debug_start", 60115),
    ("debug_step_back", 60303),
    ("debug_step_into", 60116),
    ("debug_step_out", 60117),
    ("debug_step_over", 60118),
    ("debug_stop", 60119),
    ("desktop_download", 60024),
    ("device_camera", 60122),
    ("device_camera_video", 60121),
    ("device_desktop", 60026),
    ("device_mobile", 60123),
    ("diff", 60129),
    ("diff_added", 60124),
    ("diff_ignored", 60125),
    ("diff_modified", 60126),
    ("diff_multiple", 60451),
    ("diff_removed", 60127),
    ("diff_renamed", 60128),
    ("diff_sidebyside", 60129),
    ("diff_single", 60450),
    ("discard", 60130),
    ("edit", 60019),
    ("editor_layout", 60131),
    ("ellipsis", 60028),
    ("empty_window", 60132),
    ("error", 60039),
    ("error_small", 60411),
    ("exclude", 60133),
    ("expand_all", 60309),
    ("export", 60332),
    ("extensions", 60134),
    ("eye", 60016),
    ("eye_closed", 60135),
    ("eye_unwatch", 60016),
    ("eye_watch", 60016),
    ("feedback", 60310),
    ("file", 60027),
    ("file_add", 60031),
    ("file_binary", 60136),
    ("file_code", 60137),
    ("file_directory", 60035),
    ("file_directory_create", 60032),
    ("file_media", 60138),
    ("file_pdf", 60139),
    ("file_submodule", 60140),
    ("file_symlink_directory", 60141),
    ("file_symlink_file", 60142),
    ("file_text", 60027),
    ("file_zip", 60143),
    ("files", 60144),
    ("filter", 60145),
    ("filter_filled", 60366),
    ("flame", 60146),
    ("fold", 60149),
    ("fold_down", 60147),
    ("fold_horizontal", 60421),
    ("fold_horizontal_filled", 60422),
    ("fold_up", 60148),
    ("fold_vertical", 60464),
    ("fold_vertical_filled", 60465),
    ("folder", 60035),
    ("folder_active", 60150),
    ("folder_library", 60383),
    ("folder_opened", 60151),
    ("game", 60439),
    ("gather", 60342),
    ("gear", 60152),
    ("gift", 60153),
    ("gist", 60155),
    ("gist_fork", 60003),
    ("gist_new", 60000),
    ("gist_private", 60021),
    ("gist_secret", 60154),
    ("git_branch", 60008),
    ("git_branch_create", 60008),
    ("git_branch_delete", 60008),
    ("git_commit", 60156),
    ("git_compare", 60157),
    ("git_fetch", 61697),
    ("git_fork_private", 60021),
    ("git_merge", 60158),
    ("git_pull_request", 60004),
    ("git_pull_request_abandoned", 60004),
    ("git_pull_request_assignee", 60313),
    ("git_pull_request_closed", 60378),
    ("git_pull_request_create", 60348),
    ("git_pull_request_draft", 60379),
    ("git_pull_request_go_to_changes", 60427),
    ("git_pull_request_label", 60006),
    ("git_pull_request_milestone", 60192),
    ("git_pull_request_new_changes", 60428),
    ("git_pull_request_reviewer", 60310),
    ("git_stash", 60454),
    ("git_stash_apply", 60455),
    ("git_stash_pop", 60456),
    ("github", 60036),
    ("github_action", 60159),
    ("github_alt", 60160),
    ("github_inverted", 60321),
    ("github_project", 60463),
    ("globe", 60161),
    ("go_to_file", 60052),
    ("go_to_search", 60466),
    ("grabber", 60162),
    ("graph", 60163),
    ("graph_left", 60333),
    ("graph_line", 60386),
    ("graph_scatter", 60387),
    ("gripper", 60164),
    ("group_by_ref_type", 60311),
    ("heart", 60165),
    ("heart_filled", 60420),
    ("history", 60034),
    ("home", 60166),
    ("horizontal_rule", 60167),
    ("hubot", 60168),
    ("inbox", 60169),
    ("indent", 60409),
    ("info", 60020),
    ("insert", 60433),
    ("inspect", 60369),
    ("issue_closed", 60324),
    ("issue_draft", 60377),
    ("issue_opened", 60020),
    ("issue_reopened", 60171),
    ("issues", 60172),
    ("italic", 60173),
    ("jersey", 60174),
    ("json", 60175),
    ("kebab_horizontal", 60028),
    ("kebab_vertical", 60176),
    ("key", 60177),
    ("keyboard", 60005),
    ("law", 60178),
    ("layers", 60370),
    ("layers_active", 60372),
    ("layers_dot", 60371),
    ("layout", 60395),
    ("layout_activitybar_left", 60396),
    ("layout_activitybar_right", 60397),
    ("layout_centered", 60407),
    ("layout_menubar", 60406),
    ("layout_panel", 60402),
    ("layout_panel_center", 60399),
    ("layout_panel_justify", 60400),
    ("layout_panel_left", 60398),
    ("layout_panel_off", 60417),
    ("layout_panel_right", 60401),
    ("layout_sidebar_left", 60403),
    ("layout_sidebar_left_off", 60418),
    ("layout_sidebar_right", 60404),
    ("layout_sidebar_right_off", 60416),
    ("layout_statusbar", 60405),
    ("library", 60316),
    ("light_bulb", 60001),
    ("lightbulb", 60001),
    ("lightbulb_autofix", 60179),
    ("lightbulb_sparkle", 60447),
    ("link", 60181),
    ("link_external", 60180),
    ("list_filter", 60291),
    ("list_flat", 60292),
    ("list_ordered", 60182),
    ("list_selection", 60293),
    ("list_tree", 60294),
    ("list_unordered", 60183),
    ("live_share", 60184),
    ("loading", 60185),
    ("location", 60186),
    ("lock", 60021),
    ("lock_small", 60391),
    ("log_in", 60015),
    ("log_out", 60014),
    ("logo_github", 60036),
    ("magnet", 60334),
    ("mail", 60188),
    ("mail_read", 60187),
    ("mail_reply", 60029),
    ("map", 60421),
    ("map_filled", 60422),
    ("map_horizontal", 60421),
    ("map_horizontal_filled", 60422),
    ("map_vertical", 60464),
    ("map_vertical_filled", 60465),
    ("mark_github", 60036),
    ("markdown", 60189),
    ("megaphone", 60190),
    ("mention", 60191),
    ("menu", 60308),
    ("merge", 60331),
    ("mic", 60434),
    ("mic_filled", 60444),
    ("microscope", 60025),
    ("milestone", 60192),
    ("mirror", 60009),
    ("mirror_private", 60021),
    ("mirror_public", 60009),
    ("more", 60028),
    ("mortar_board", 60193),
    ("move", 60194),
    ("multiple_windows", 60195),
    ("music", 60443),
    ("mute", 60196),
    ("new_file", 60031),
    ("new_folder", 60032),
    ("newline", 60394),
    ("no_newline", 60197),
    ("note", 60198),
    ("notebook", 60335),
    ("notebook_template", 60351),
    ("octoface", 60199),
    ("open_preview", 60200),
    ("organization", 60030),
    ("organization_filled", 60030),
    ("organization_outline", 60030),
    ("output", 60317),
    ("package", 60201),
    ("paintcan", 60202),
    ("pass", 60324),
    ("pass_filled", 60339),
    ("pencil", 60019),
    ("percentage", 60467),
    ("person", 60007),
    ("person_add", 60365),
    ("person_filled", 60007),
    ("person_follow", 60007),
    ("person_outline", 60007),
    ("piano", 60442),
    ("pie_chart", 60388),
    ("pin", 60203),
    ("pinned", 60320),
    ("pinned_dirty", 60338),
    ("play", 60204),
    ("play_circle", 60326),
    ("plug", 60205),
    ("plus", 60000),
    ("preserve_case", 60206),
    ("preview", 60207),
    ("primitive_dot", 60017),
    ("primitive_square", 60018),
    ("project", 60208),
    ("pulse", 60209),
    ("question", 60210),
    ("quote", 60211),
    ("radio_tower", 60212),
    ("reactions", 60213),
    ("record", 60327),
    ("record_keys", 60005),
    ("record_small", 60410),
    ("redo", 60336),
    ("references", 60214),
    ("refresh", 60215),
    ("regex", 60216),
    ("remote", 60218),
    ("remote_explorer", 60217),
    ("remove", 60219),
    ("remove_close", 60022),
    ("repl", 60037),
    ("replace", 60221),
    ("replace_all", 60220),
    ("reply", 60029),
    ("repo", 60002),
    ("repo_clone", 60222),
    ("repo_create", 60000),
    ("repo_delete", 60002),
    ("repo_fetch", 60445),
    ("repo_force_push", 60223),
    ("repo_forked", 60003),
    ("repo_pull", 60224),
    ("repo_push", 60225),
    ("repo_sync", 60023),
    ("report", 60226),
    ("request_changes", 60227),
    ("robot", 60448),
    ("rocket", 60228),
    ("root_folder", 60230),
    ("root_folder_opened", 60229),
    ("rss", 60231),
    ("ruby", 60232),
    ("run", 60204),
    ("run_above", 60349),
    ("run_all", 60318),
    ("run_all_coverage", 60461),
    ("run_below", 60350),
    ("run_coverage", 60460),
    ("run_errors", 60382),
    ("save", 60235),
    ("save_all", 60233),
    ("save_as", 60234),
    ("screen_full", 60236),
    ("screen_normal", 60237),
    ("search", 60013),
    ("search_fuzzy", 60429),
    ("search_save", 60013),
    ("search_stop", 60238),
    ("selection", 60293),
    ("send", 60431),
    ("server", 60240),
    ("server_environment", 60323),
    ("server_process", 60322),
    ("settings", 60242),
    ("settings_gear", 60241),
    ("share", 60453),
    ("shield", 60243),
    ("sign_in", 60015),
    ("sign_out", 60014),
    ("smiley", 60244),
    ("snake", 60438),
    ("sort_percentage", 60467),
    ("sort_precedence", 60245),
    ("source_control", 60008),
    ("sparkle", 60432),
    ("sparkle_filled", 60449),
    ("split_horizontal", 60246),
    ("split_vertical", 60247),
    ("squirrel", 60248),
    ("star", 60010),
    ("star_add", 60010),
    ("star_delete", 60010),
    ("star_empty", 60010),
    ("star_full", 60249),
    ("star_half", 60250),
    ("stop", 60039),
    ("stop_circle", 60325),
    ("surround_with", 60452),
    ("symbol_array", 60042),
    ("symbol_boolean", 60047),
    ("symbol_class", 60251),
    ("symbol_color", 60252),
    ("symbol_constant", 60253),
    ("symbol_constructor", 60044),
    ("symbol_enum", 60053),
    ("symbol_enum_member", 60254),
    ("symbol_event", 60038),
    ("symbol_field", 60255),
    ("symbol_file", 60256),
    ("symbol_folder", 60035),
    ("symbol_function", 60044),
    ("symbol_interface", 60257),
    ("symbol_key", 60051),
    ("symbol_keyword", 60258),
    ("symbol_method", 60044),
    ("symbol_misc", 60259),
    ("symbol_module", 60043),
    ("symbol_namespace", 60043),
    ("symbol_null", 60047),
    ("symbol_number", 60048),
    ("symbol_numeric", 60048),
    ("symbol_object", 60043),
    ("symbol_operator", 60260),
    ("symbol_package", 60043),
    ("symbol_parameter", 60050),
    ("symbol_property", 60261),
    ("symbol_reference", 60052),
    ("symbol_ruler", 60054),
    ("symbol_snippet", 60262),
    ("symbol_string", 60301),
    ("symbol_struct", 60049),
    ("symbol_structure", 60049),
    ("symbol_text", 60051),
    ("symbol_type_parameter", 60050),
    ("symbol_unit", 60054),
    ("symbol_value", 60053),
    ("symbol_variable", 60040),
    ("sync", 60023),
    ("sync_ignored", 60319),
    ("table", 60343),
    ("tag", 60006),
    ("tag_add", 60006),
    ("tag_remove", 60006),
    ("target", 60408),
    ("tasklist", 60263),
    ("telescope", 60264),
    ("terminal", 60037),
    ("terminal_bash", 60362),
    ("terminal_cmd", 60356),
    ("terminal_debian", 60357),
    ("terminal_decoration_error", 60411),
    ("terminal_decoration_incomplete", 60092),
    ("terminal_decoration_mark", 60298),
    ("terminal_decoration_success", 60017),
    ("terminal_linux", 60358),
    ("terminal_powershell", 60359),
    ("terminal_tmux", 60360),
    ("terminal_ubuntu", 60361),
    ("text_size", 60265),
    ("three_bars", 60266),
    ("thumbsdown", 60267),
    ("thumbsdown_filled", 60435),
    ("thumbsup", 60268),
    ("thumbsup_filled", 60436),
    ("tools", 60269),
    ("trash", 60033),
    ("trashcan", 60033),
    ("triangle_down", 60270),
    ("triangle_left", 60271),
    ("triangle_right", 60272),
    ("triangle_up", 60273),
    ("twitter", 60274),
    ("type_hierarchy", 60345),
    ("type_hierarchy_sub", 60346),
    ("type_hierarchy_super", 60347),
    ("unfold", 60275),
    ("ungroup_by_ref_type", 60312),
    ("unlock", 60276),
    ("unmute", 60277),
    ("unverified", 60278),
    ("variable", 60040),
    ("variable_group", 60344),
    ("verified", 60279),
    ("verified_filled", 60393),
    ("versions", 60280),
    ("vm", 60026),
    ("vm_active", 60281),
    ("vm_connect", 60329),
    ("vm_outline", 60282),
    ("vm_running", 60283),
    ("vr", 60440),
    ("vscode", 60457),
    ("vscode_insiders", 60458),
    ("wand", 60367),
    ("warning", 60012),
    ("watch", 60284),
    ("whitespace", 60285),
    ("whole_word", 60286),
    ("window", 60287),
    ("word_wrap", 60288),
    ("workspace_trusted", 60353),
    ("workspace_unknown", 60355),
    ("workspace_untrusted", 60354),
    ("wrench", 60261),
    ("wrench_subaction", 60261),
    ("x", 60022),
    ("zap", 60038),
    ("zoom_in", 60289),
    ("zoom_out", 60290),
];

#[cfg(test)]
mod readout_tests {
    use super::Readout;

    #[test]
    fn numeric_readout_preserves_sign_precision_and_large_values() {
        let mut r = Readout::new("", "ms");
        for decimals in [0, 2, 8, 64] {
            for value in [
                -0.0,
                -1.875,
                1.125,
                f32::MAX,
                f32::MIN,
                f32::MIN_POSITIVE,
                f32::NAN,
                f32::INFINITY,
            ] {
                r.set_number(value, decimals);
                let finite = if value.is_finite() { value } else { 0.0 };
                assert_eq!(r.value, format!("{finite:.decimals$}"));
                assert_eq!(r.unit, "ms");
            }
        }
    }
}
