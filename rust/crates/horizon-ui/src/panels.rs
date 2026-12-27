//! Panels and window chrome: [`Panel`], [`TitleBar`], [`StatusBar`], [`WindowPanel`],
//! [`Collapsible`], [`TabPanel`], [`Divider`] and [`ScrollPanel`].
//!
//! These are the Rust counterparts of the `Horizon.UI` container components. Every
//! widget paints through the WebGPU [`Canvas`] with the semantic [`Theme`], keeps its
//! own interaction state and reports intent through [`Action`]s.
//!
//! The retained [`Widget`] trait is leaf-shaped (children are owned and arranged by
//! `Ui`/`horizon_layout`), so container widgets expose the numbers the host needs
//! instead of arranging children themselves: `content_insets` (where children start),
//! `openness`/`shows_children` (folding), `offset`/`set_content_height` (scrolling)
//! and `clips_children`.
//!
//! Window-level requests are `Action::Custom` strings, see [`window_action`].

use crate::motion::ScrollEase;
use crate::skin::SurfaceState;
use crate::skin::renderer::SkinState;
use crate::theme::{
    SurfaceRole, Tokens, Tone, composite, contrast_ratio, opaque_over_black, towards,
};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Theme, Ui, Widget, WidgetId};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::effects::GlassParams;
use horizon_graphics::{Canvas, Filter, Font, Image};
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, PointerKind, Scroll, ScrollPhase, ScrollUnit,
};

/// `Action::Custom` payloads emitted by [`TitleBar`] and [`WindowPanel`].
pub mod window_action {
    /// Minimise the window.
    pub const MINIMIZE: &str = "window.minimize";
    /// Maximise the window (the widget now reports `is_maximized() == true`).
    pub const MAXIMIZE: &str = "window.maximize";
    /// Bring the window back from maximised (`is_maximized() == false`).
    pub const RESTORE: &str = "window.restore";
    /// Close the window. A [`WindowPanel`] that animates out is still painted for a moment
    /// after this; [`CLOSED`] follows when it has gone.
    pub const CLOSE: &str = "window.close";
    /// A [`WindowPanel`] has finished leaving after it was closed and paints nothing any more.
    pub const CLOSED: &str = "window.closed";
    /// A [`TitleBar`] was pressed where the operating system should begin moving the window.
    pub const DRAG: &str = "window.drag";
    /// A [`WindowPanel`] was dragged; read the delta with `WindowPanel::take_move`.
    pub const MOVE: &str = "window.move";
    /// A [`WindowPanel`] grip was dragged; read the size with `WindowPanel::take_resize`.
    pub const RESIZE: &str = "window.resize";
    /// The grip was released.
    pub const RESIZE_END: &str = "window.resize_end";
    /// A [`WindowPanel`] was pressed and wants to be drawn in front of its siblings.
    pub const FRONT: &str = "window.front";
    /// A [`TabPanel`] folded its page away.
    pub const FOLD: &str = "tabs.fold";
    /// A [`TabPanel`] unfolded its page.
    pub const UNFOLD: &str = "tabs.unfold";
}

/// Base text size in logical pixels; widgets multiply it by their `text_scale`.
pub const TEXT_PX: f32 = 13.0;

const DOUBLE_CLICK: f64 = 0.4;
const CLOSE_RED: Color = Color::rgb8(0xE8, 0x11, 0x23);

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Which way a [`Divider`] runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// A line across, for between the sections of a menu.
    #[default]
    Horizontal,
    /// A line down, for between columns.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HAlign {
    Left,
    Center,
}

fn text_px(scale: f32) -> f32 {
    TEXT_PX * if scale > 0.0 { scale } else { 1.0 }
}

fn fade(color: Color, factor: f32) -> Color {
    color.with_alpha((color.a * factor).clamp(0.0, 1.0))
}

/// What a surface paints over a pane of glass: the fill, thinned by how much of the blur is
/// to show through (the pane's clarity). The whole fill while the system asks for less
/// transparency, which also takes the glass away.
pub(crate) fn glass_fill(glass: Option<&GlassParams>, fill: Color) -> Color {
    match glass {
        Some(glass) if !Appearance::current().reduce_transparency => {
            fade(fill, 1.0 - glass.clarity.clamp(0.0, 1.0))
        }
        _ => fill,
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn pointer(event: &Event) -> Option<(Phase, Vec2, MouseButton)> {
    match &event.event {
        InputEvent::Pointer(p) => Some((p.phase, p.position, p.button)),
        _ => None,
    }
}

fn is_primary_down(phase: Phase, button: MouseButton) -> bool {
    phase == Phase::Down && button == MouseButton::Left
}

/// Paint `text` in `area`, vertically centred, cut off at the area's edges.
fn paint_text(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    area: Rect,
    px: f32,
    color: Color,
    align: HAlign,
) {
    if text.is_empty() || area.width <= 0.0 || area.height <= 0.0 {
        return;
    }
    let size = font.measure(text, px);
    let x = match align {
        HAlign::Left => area.x,
        HAlign::Center => area.x + (area.width - size.x) * 0.5,
    };
    let y = area.y + (area.height - size.y) * 0.5;
    let at = Vec2::new(x.round(), y.round());
    canvas.clipped(area, |c| {
        c.text(font, text, at, px, color);
    });
}

/// `text` cut to `room` with an ellipsis, all of it when it fits. Empty when not even the
/// ellipsis fits.
fn fit_text(font: &Font, text: &str, px: f32, room: f32) -> String {
    if font.measure(text, px).x <= room + 1.0 {
        return text.to_owned();
    }
    let dots = font.measure("…", px).x;
    if room <= dots {
        return String::new();
    }
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if font.measure(&text[..ends[mid]], px).x + dots <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let kept = text[..ends[lo]].trim_end();
    if kept.is_empty() {
        String::new()
    } else {
        format!("{kept}…")
    }
}

fn paint_chevron(canvas: &mut Canvas, center: Vec2, half: f32, down: bool, color: Color) {
    let width = (half * 0.28).clamp(1.0, 2.0);
    let points = if down {
        [
            center + Vec2::new(-half, -half * 0.5),
            center + Vec2::new(0.0, half * 0.5),
            center + Vec2::new(half, -half * 0.5),
        ]
    } else {
        [
            center + Vec2::new(-half * 0.5, -half),
            center + Vec2::new(half * 0.5, 0.0),
            center + Vec2::new(-half * 0.5, half),
        ]
    };
    canvas.polyline(&points, width, color);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn paint_glyph(canvas: &mut Canvas, glyph: Glyph, area: Rect, color: Color) {
    let side = (area.height * 0.36).round().clamp(8.0, 12.0);
    let middle = Vec2::new(area.center().x.round(), area.center().y.round());
    let half = side * 0.5;
    let width = 1.0;
    match glyph {
        Glyph::Minimize => canvas.fill_rect(
            Rect::new(middle.x - half, middle.y - width * 0.5, side, width),
            color,
        ),
        Glyph::Maximize => canvas.stroke_rect(
            Rect::new(middle.x - half, middle.y - half, side, side),
            0.0,
            width,
            color,
        ),
        Glyph::Restore => {
            let small = side - 2.0;
            canvas.stroke_rect(
                Rect::new(middle.x - half + 2.0, middle.y - half, small, small),
                0.0,
                width,
                color,
            );
            canvas.stroke_rect(
                Rect::new(middle.x - half, middle.y - half + 2.0, small, small),
                0.0,
                width,
                color,
            );
        }
        Glyph::Close => {
            let a = Vec2::new(middle.x - half, middle.y - half);
            let b = Vec2::new(middle.x + half, middle.y + half);
            canvas.line(a, b, width, color);
            canvas.line(Vec2::new(a.x, b.y), Vec2::new(b.x, a.y), width, color);
        }
    }
}

/// A box with only its top right corner rounded, in three pieces that don't overlap so a
/// translucent fill has no darker seams.
fn corner_rect(canvas: &mut Canvas, area: Rect, radius: f32, fill: Color) {
    let radius = radius.min(area.width.min(area.height) * 0.5);
    if radius <= 0.0 {
        canvas.fill_rect(area, fill);
        return;
    }
    let bend_x = area.right() - radius;
    canvas.fill_rect(
        Rect::new(area.x, area.y, bend_x - area.x, area.height),
        fill,
    );
    canvas.fill_rect(
        Rect::new(bend_x, area.y + radius, radius, area.height - radius),
        fill,
    );
    let corner = Rect::new(bend_x, area.y, radius, radius);
    canvas.clipped(corner, |c| {
        c.rounded_rect(
            Rect::new(bend_x - radius, area.y, radius * 2.0, radius * 2.0),
            radius,
            fill,
        );
    });
}

/// A window button: a box under the pointer (red for a close) with a vector glyph,
/// optionally with a pill under the pointer rounded on every corner.
fn paint_window_button_in(
    paint: &mut Paint<'_>,
    area: Rect,
    glyph: Glyph,
    hovered: bool,
    pressed: bool,
    corner: f32,
    pill: bool,
) {
    let close = glyph == Glyph::Close;
    if hovered {
        let fill = if close {
            CLOSE_RED.with_alpha(if pressed { 0.75 } else { 1.0 })
        } else if pressed {
            fade(paint.theme.hover, 1.6)
        } else {
            paint.theme.hover
        };
        if pill {
            paint.canvas.rounded_rect(area, corner, fill);
        } else {
            corner_rect(paint.canvas, area, corner, fill);
        }
    }
    let ink = if hovered && close {
        Color::WHITE
    } else {
        paint.theme.text
    };
    paint_glyph(paint.canvas, glyph, area, ink);
}

/// What a custom top level title bar is given instead of the system's look (C# `UITitleBarLook`): its metrics, the
/// surface styles of the skin its caption buttons are painted with, and how its words are written. Sizes are in the
/// window's units (pixels), scaled by the bar's [`unit`](TitleBar::unit).
#[derive(Clone, Debug, PartialEq)]
pub struct CaptionLook {
    /// The bar's height.
    pub height: f32,
    /// The widths of the minimise, maximise and close buttons.
    pub buttons: [f32; 3],
    /// How tall the buttons are, from the top edge of the bar.
    pub button_height: f32,
    /// The room past the buttons while the window is restored.
    pub end_inset: f32,
    /// The `surface_styles` role of minimise and maximise.
    pub button_role: String,
    /// The `surface_styles` role of close.
    pub close_role: String,
    /// The title's ink.
    pub ink: Color,
    /// How far the soft halo round the title and caption glyphs reaches, 0 for none.
    pub halo: f32,
}

/// One of the three caption buttons painted with the skin's styles for them, the glow of the pointer under it and the
/// white glyph with a dark edge on it (C# `TitleBar.PaintCaptionButton`). False, with nothing painted, when the skin
/// has no style for the role, and then the button is painted the usual way.
#[allow(clippy::too_many_arguments)]
fn paint_caption_button(
    paint: &mut Paint<'_>,
    look: &CaptionLook,
    unit: f32,
    area: Rect,
    button: usize,
    over: bool,
    pressed: bool,
    maximized: bool,
    inactive: bool,
) -> bool {
    let role = if button == 2 {
        &look.close_role
    } else {
        &look.button_role
    };
    let state = if inactive {
        SurfaceState::Inactive
    } else if pressed {
        SurfaceState::Pressed
    } else if over {
        SurfaceState::Hover
    } else {
        SurfaceState::Normal
    };
    if !crate::skin::has_style_in(role, state) {
        return false;
    }
    if !inactive && over {
        let glow = if button == 2 {
            Color::rgba(1.0, 0.28, 0.12, 0.66)
        } else {
            Color::rgba(0.13, 0.71, 1.0, 0.62)
        };
        let inner = Rect::new(
            area.x + unit,
            area.y + unit,
            (area.width - unit * 2.0).max(0.0),
            (area.height - unit * 2.0).max(0.0),
        );
        paint.canvas.shadow(inner, 2.0 * unit, 5.0 * unit, glow);
    }
    crate::skin::paint_style(paint, role, state, area, Color::WHITE, None, false);

    let middle = Vec2::new(area.center().x.round(), area.center().y.round());
    let edge = Color::rgba(0.10, 0.17, 0.23, if inactive { 0.52 } else { 0.95 });
    let ink = Color::rgba(1.0, 1.0, 1.0, if inactive { 0.63 } else { 1.0 });
    let centred =
        |at: Vec2, size: Vec2| Rect::new(at.x - size.x * 0.5, at.y - size.y * 0.5, size.x, size.y);
    let c = &mut *paint.canvas;
    match button {
        0 => {
            let at = Vec2::new(middle.x, middle.y + 2.0 * unit);
            c.fill_rect(centred(at, Vec2::new(9.0, 3.0) * unit), edge);
            c.fill_rect(centred(at, Vec2::new(7.0, 1.0) * unit), ink);
        }
        1 if maximized => {
            let rear = centred(
                middle + Vec2::new(1.0, -1.0) * unit,
                Vec2::splat(7.0) * unit,
            );
            c.stroke_rect(rear, 0.0, 2.0 * unit, edge);
            c.stroke_rect(rear.inset(Insets::all(0.5 * unit)), 0.0, unit, ink);
            let front = centred(
                middle + Vec2::new(-1.5, 1.5) * unit,
                Vec2::splat(7.0) * unit,
            );
            c.fill_rect(front, edge);
            c.stroke_rect(front.inset(Insets::all(unit)), 0.0, unit, ink);
        }
        1 => {
            let square = centred(middle, Vec2::new(9.0, 8.0) * unit);
            c.stroke_rect(square, 0.0, 2.5 * unit, edge);
            c.stroke_rect(square.inset(Insets::all(0.75 * unit)), 0.0, unit, ink);
        }
        _ => {
            let half = Vec2::new(3.5, 4.0) * unit;
            let (a, b) = (middle - half, middle + half);
            let (up, down) = (Vec2::new(a.x, b.y), Vec2::new(b.x, a.y));
            c.line(a, b, 3.0 * unit, edge);
            c.line(up, down, 3.0 * unit, edge);
            c.line(a, b, 1.5 * unit, ink);
            c.line(up, down, 1.5 * unit, ink);
        }
    }
    true
}

/// A title or caption written the way a [`CaptionLook`] says: a soft white halo round the glyphs (four rings of eight
/// copies, the nearest the faintest) under a white copy, then the ink, so it reads on glass.
fn paint_caption_text(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    area: Rect,
    px: f32,
    look: &CaptionLook,
    unit: f32,
) {
    if look.halo > 0.0 {
        const RINGS: [f32; 4] = [0.014, 0.032, 0.075, 0.33];
        const AXIS: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const DIRECTIONS: [Vec2; 8] = [
            Vec2::new(1.0, 0.0),
            Vec2::new(-1.0, 0.0),
            Vec2::new(0.0, 1.0),
            Vec2::new(0.0, -1.0),
            Vec2::new(AXIS, AXIS),
            Vec2::new(-AXIS, AXIS),
            Vec2::new(AXIS, -AXIS),
            Vec2::new(-AXIS, -AXIS),
        ];
        let reach = look.halo * unit;
        for (ring, alpha) in RINGS.iter().enumerate() {
            let spread = reach * (RINGS.len() - ring) as f32 / RINGS.len() as f32;
            for direction in DIRECTIONS {
                let at = direction * spread;
                let moved = Rect::new(area.x + at.x, area.y + at.y, area.width, area.height);
                paint_text(
                    canvas,
                    font,
                    text,
                    moved,
                    px,
                    Color::rgba(1.0, 1.0, 1.0, *alpha),
                    HAlign::Left,
                );
            }
        }
        paint_text(
            canvas,
            font,
            text,
            area,
            px,
            Color::rgba(1.0, 1.0, 1.0, 0.90),
            HAlign::Left,
        );
    }
    paint_text(canvas, font, text, area, px, look.ink, HAlign::Left);
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// A container. On its own it is invisible and just groups its children. Give it a
/// [`color`](Self::color) or a [`surface`](Self::surface) role and it becomes a backdrop
/// that also stops the pointer from reaching what is behind it.
///
/// Unless given a size it wraps its largest child plus its padding: its intrinsic size is
/// zero, the layout adds the children and `Style::padding`.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    /// A flat fill, or the override of the [`surface`](Self::surface) role's fill.
    pub color: Option<Color>,
    /// A semantic surface role resolved from the live theme at paint time.
    pub surface: Option<SurfaceRole>,
    /// How round the corners are, in pixels. Square when zero.
    pub radius: f32,
    /// A thin line round the panel, the way a card has an edge. Wins over the other outlines.
    pub outline: Option<Color>,
    /// A semantic tone for the outline, resolved live from the theme.
    pub outline_tone: Option<Tone>,
    /// How far in from its bounds the background and outline are drawn.
    pub inset: f32,
    /// A part of the background left unpainted (in the same coordinates as the bounds).
    pub hole: Option<Rect>,
    /// Whether what is in it is cut off at its edges. The host reads [`Panel::clips_children`].
    pub clip: bool,
    /// How many seconds later each child makes its entrance than the one before it.
    pub stagger: f32,
    /// The layout file each item of a templated container is made from.
    pub template: String,
    /// How many items an editor shows for a container that has a template.
    pub preview_count: usize,
    /// Glass the panel sits on: what is behind it is blurred and the backdrop is painted
    /// thinner (by the glass's clarity) over it. The host paints the pane, see
    /// [`Ui::glass_panes`]; it is left out while the system asks for less transparency.
    pub glass: Option<GlassParams>,
    /// Whether pressing this panel or its descendants leaves keyboard focus on whatever
    /// currently holds it (C# `PreserveFocus` / `LeavesFocus`).
    pub preserve_focus: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel {
    /// An invisible grouping container.
    #[must_use]
    pub fn new() -> Self {
        Self {
            color: None,
            surface: None,
            radius: 0.0,
            outline: None,
            outline_tone: None,
            inset: 0.0,
            hole: None,
            clip: false,
            stagger: 0.0,
            template: String::new(),
            preview_count: 0,
            glass: None,
            preserve_focus: false,
        }
    }

    /// Sets whether pressing inside this panel leaves keyboard focus untouched.
    pub fn set_preserve_focus(&mut self, preserve: bool) {
        self.preserve_focus = preserve;
    }

    #[must_use]
    pub fn with_preserve_focus(mut self, preserve: bool) -> Self {
        self.preserve_focus = preserve;
        self
    }

    #[must_use]
    pub fn with_glass(mut self, glass: GlassParams) -> Self {
        self.glass = Some(glass);
        self
    }

    #[must_use]
    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    #[must_use]
    pub fn with_surface(mut self, role: SurfaceRole) -> Self {
        self.surface = Some(role);
        self
    }

    #[must_use]
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius.max(0.0);
        self
    }

    #[must_use]
    pub fn with_outline(mut self, color: Color) -> Self {
        self.outline = Some(color);
        self
    }

    #[must_use]
    pub fn with_outline_tone(mut self, tone: Tone) -> Self {
        self.outline_tone = Some(tone);
        self
    }

    #[must_use]
    pub fn with_inset(mut self, inset: f32) -> Self {
        self.inset = inset.max(0.0);
        self
    }

    #[must_use]
    pub fn with_clip(mut self, clip: bool) -> Self {
        self.clip = clip;
        self
    }

    #[must_use]
    pub fn with_hole(mut self, hole: Rect) -> Self {
        self.hole = Some(hole);
        self
    }

    /// Whether it paints a background (and so blocks the pointer).
    #[must_use]
    pub fn has_backdrop(&self) -> bool {
        self.color.is_some() || self.surface.is_some()
    }

    /// Whether the host should cut its children off at the panel's bounds.
    #[must_use]
    pub fn clips_children(&self) -> bool {
        self.clip
    }

    /// Where the background is drawn within `bounds`.
    #[must_use]
    pub fn surface_bounds(&self, bounds: Rect) -> Rect {
        if self.inset > 0.0 {
            bounds.inset(Insets::all(self.inset))
        } else {
            bounds
        }
    }

    fn fill(&self, theme: &Theme) -> Color {
        let tokens = Tokens::new(*theme);
        let fill = self
            .color
            .or_else(|| self.surface.map(|role| tokens.resolve_surface(role).fill))
            .unwrap_or(theme.surface);
        glass_fill(self.glass.as_ref(), fill)
    }

    fn rim(&self, theme: &Theme) -> Option<Color> {
        let tokens = Tokens::new(*theme);
        self.outline
            .or_else(|| self.outline_tone.map(|tone| theme.tone(tone)))
            .or_else(|| {
                self.surface
                    .map(|role| tokens.resolve_surface(role).border)
                    .filter(|c| c.a > 0.0)
            })
            // Higher contrast asked for: a backdrop gets an edge even when its role has none.
            .or_else(|| {
                (self.has_backdrop() && Appearance::current().increase_contrast)
                    .then_some(theme.border)
            })
            .filter(|c| c.a > 0.0)
    }

    /// Paints the backdrop the way the [`Ui`] being painted wants it: the skin's `panel`
    /// sprite for a surface that has no colour of its own, else the theme's. Reused by the
    /// panels built on top of it.
    pub fn paint_surface(&self, ctx: &mut Paint<'_>) {
        // A role the skin has authored a style for (`card`, `panel`, `button`, `tab`, `menu`, `tooltip`, `status_bar`)
        // is painted as that style, over the corner and edge the panel itself says, as C# does for a panel with a role.
        if let Some(role) = self.surface
            && self.hole.is_none()
            && crate::skin::canonical_style_name(role).is_some_and(crate::skin::has_style)
        {
            let theme = *ctx.theme;
            let mut request =
                crate::skin::SurfaceRequest::new(SurfaceState::Normal).with_fill(self.fill(&theme));
            if self.radius > 0.0 {
                request = request.with_radius(self.radius);
            }
            if let Some(outline) = self
                .outline
                .or_else(|| self.outline_tone.map(|tone| theme.tone(tone)))
            {
                request = request.with_outline(outline);
            }
            let rect = self.surface_bounds(ctx.bounds);
            if crate::skin::paint_surface(ctx, rect, role, &request) {
                return;
            }
        }
        if self.color.is_none()
            && self.glass.is_none()
            && self.has_backdrop()
            && ctx.skin(
                "panel",
                SkinState::Normal,
                self.surface_bounds(ctx.bounds),
                Color::WHITE,
            )
        {
            return;
        }
        self.paint_backdrop(ctx.canvas, ctx.theme, ctx.bounds);
    }

    /// Paint the backdrop and outline into `bounds`. Reused by the panels built on top of it.
    pub fn paint_backdrop(&self, canvas: &mut Canvas, theme: &Theme, bounds: Rect) {
        let surface = self.surface_bounds(bounds);
        if surface.is_empty() {
            return;
        }
        let rim = self.rim(theme);
        if !self.has_backdrop() {
            // An outline with nothing filled in under it is a frame round what is in it.
            if let Some(rim) = rim {
                canvas.stroke_rect(surface, self.radius, 1.0, rim);
            }
            return;
        }
        let fill = self.fill(theme);
        match self.hole.and_then(|h| h.intersection(surface)) {
            Some(hole) => {
                // The rounded box in four strips round the hole, so its corners stay round
                // and the edges of the hole stay square.
                let strips = [
                    Rect::from_corners(surface.min(), Vec2::new(surface.right(), hole.y)),
                    Rect::from_corners(Vec2::new(surface.x, hole.bottom()), surface.max()),
                    Rect::from_corners(
                        Vec2::new(surface.x, hole.y),
                        Vec2::new(hole.x, hole.bottom()),
                    ),
                    Rect::from_corners(
                        Vec2::new(hole.right(), hole.y),
                        Vec2::new(surface.right(), hole.bottom()),
                    ),
                ];
                for strip in strips.into_iter().filter(|s| !s.is_empty()) {
                    canvas.clipped(strip, |c| c.rounded_rect(surface, self.radius, fill));
                }
            }
            None => canvas.rounded_rect(surface, self.radius, fill),
        }
        if let Some(rim) = rim {
            canvas.stroke_rect(surface, self.radius, 1.0, rim);
        }
    }
}

impl Widget for Panel {
    fn provided_surface(&self, theme: &Theme) -> Option<crate::SurfaceContext> {
        if !self.has_backdrop() {
            return None;
        }
        Some(crate::SurfaceContext {
            role: self.surface.unwrap_or(SurfaceRole::Card),
            radius: self.radius,
            inset: self.inset,
            translucent: self.glass.is_some() || self.fill(theme).a < 0.99,
        })
    }

    fn hit_test_visible(&self) -> bool {
        self.has_backdrop()
    }
    fn leaves_focus(&self) -> bool {
        self.preserve_focus
    }
    fn clips_children(&self) -> bool {
        self.clip
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::ZERO
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_surface(ctx);
    }

    fn glass(&self) -> Option<GlassParams> {
        self.glass
            .map(|glass| glass.with_radius(self.radius.max(glass.radius)))
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // A backdrop stops the pointer from reaching what is behind it.
        if !self.has_backdrop() || !ctx.bounds.contains(event.mouse) {
            return;
        }
        if matches!(event.event, InputEvent::Pointer(_) | InputEvent::Scroll(_)) {
            ctx.consume();
        }
    }
}

// ---------------------------------------------------------------------------
// Divider
// ---------------------------------------------------------------------------

/// A line between things, across by default or down for between columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub orientation: Orientation,
    /// How thick the line is, in pixels.
    pub thickness: f32,
    /// The colour of the line, or the theme's border.
    pub color: Option<Color>,
}

impl Divider {
    const DEFAULT_LENGTH: f32 = 160.0;

    #[must_use]
    pub fn new() -> Self {
        Self {
            orientation: Orientation::Horizontal,
            thickness: 1.0,
            color: None,
        }
    }

    #[must_use]
    pub fn vertical() -> Self {
        Self {
            orientation: Orientation::Vertical,
            ..Self::new()
        }
    }

    #[must_use]
    pub fn with_thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness.max(0.0);
        self
    }

    #[must_use]
    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// The line within `bounds`: in the middle of whatever room the divider was given.
    #[must_use]
    pub fn line(&self, bounds: Rect) -> Rect {
        let c = bounds.center();
        match self.orientation {
            Orientation::Horizontal => Rect::new(
                bounds.x,
                c.y - self.thickness * 0.5,
                bounds.width,
                self.thickness,
            ),
            Orientation::Vertical => Rect::new(
                c.x - self.thickness * 0.5,
                bounds.y,
                self.thickness,
                bounds.height,
            ),
        }
    }
}

impl Default for Divider {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for Divider {
    fn hit_test_visible(&self) -> bool {
        false
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        match self.orientation {
            Orientation::Horizontal => Vec2::new(Self::DEFAULT_LENGTH, self.thickness),
            Orientation::Vertical => Vec2::new(self.thickness, Self::DEFAULT_LENGTH),
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let color = self.color.unwrap_or(if ctx.theme.border.a > 0.0 {
            ctx.theme.border
        } else {
            fade(ctx.theme.text, 0.3)
        });
        ctx.canvas.fill_rect(self.line(ctx.bounds), color);
    }
}

// ---------------------------------------------------------------------------
// TitleBar
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarPart {
    Minimize,
    Maximize,
    Close,
    Bar,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProxyEvent {
    Menu(Vec2),
    Drag(String, Vec2),
    Drop(String, Vec2),
    Cancel,
}

/// The title bar of a window that has none of the system's, drawn by the UI: the window's
/// title and caption, its minimise, maximise and close at the right end and whatever a
/// layout puts in it in between (a menu bar).
///
/// Pressing the bar anywhere else emits [`window_action::DRAG`] (the host hands the move to
/// the operating system); a double click toggles maximise. The buttons emit
/// [`window_action::MINIMIZE`], [`MAXIMIZE`](window_action::MAXIMIZE)/[`RESTORE`](window_action::RESTORE)
/// and [`CLOSE`](window_action::CLOSE) when released over the button they were pressed on.
#[derive(Clone, Debug)]
pub struct TitleBar {
    pub proxy_path: String,
    pub proxy_icon: String,
    pub proxy_icon_color: Option<Color>,
    pub center_accessory: Option<WidgetId>,
    accessory_bounds: Option<Rect>,
    proxy_press: Option<(Vec2, bool)>,
    proxy_events: Vec<ProxyEvent>,
    /// What it says.
    pub title: String,
    /// Written after the title, smaller and quieter, giving way first when room is short.
    pub caption: String,
    /// The window's icon at the left end: one codepoint of the icon font ([`Font::icons`]) or
    /// the name of one of its icons ("layout", "git-branch"). Anything else (empty, or a name
    /// the icon font does not have) draws no icon.
    pub icon: String,
    /// An image drawn in place of [`icon`](Self::icon), tinted with
    /// [`icon_color`](Self::icon_color) or the theme's accent. It names a file the program
    /// reads through its own assets ([`load_icon_file`](Self::load_icon_file)), or a sprite of
    /// the skin the bar is painted in.
    pub icon_file: String,
    /// The colour of the icon, or the theme's accent.
    pub icon_color: Option<Color>,
    /// Whether its height, its title and its buttons are in the window's pixels rather than
    /// the UI's units, so a UI that is drawn bigger does not have a title bar that grows with
    /// it. See [`set_scales`](Self::set_scales).
    pub pixel_sized: bool,
    /// How much bigger the UI is drawn than its units, as the program set it.
    ui_scale: f32,
    /// How much bigger the system draws the window's screen than its pixels.
    display_scale: f32,
    /// The image [`icon_file`](Self::icon_file) was loaded as.
    icon_image: Option<Image>,
    /// Whether it has the window's minimise, maximise and close at the right end.
    pub window_buttons: bool,
    /// How tall it is, in pixels.
    pub height: f32,
    /// The colour of the strip, or the theme's surface.
    pub color: Option<Color>,
    /// Whether a hairline runs along its lower edge.
    pub hairline: bool,
    /// Whether the active document has unsaved changes (an accent dot after the title).
    pub document_modified: bool,
    /// Room left empty at the left end (a native frame's controls).
    pub leading_inset: f32,
    /// Width of what a layout put in the bar's left end; the title stays clear of it.
    pub content_width: f32,
    /// The scale of the title.
    pub text_scale: f32,
    /// How round the window's top right corner is, so the close button has the same shape.
    pub window_corner: f32,
    maximized: bool,
    hover: Option<BarPart>,
    pressed: Option<BarPart>,
    last_press: Option<f64>,
    /// A look of its own for a custom top level bar: the metrics, the skin styles of the caption buttons and the way
    /// the words are written (C# `CaptionLook`).
    pub caption_look: Option<CaptionLook>,
    /// Whether the window is not the active one, the caption buttons then use the `inactive` state of their styles.
    pub caption_inactive: bool,
}

impl TitleBar {
    /// Width of each window button.
    pub const BUTTON_WIDTH: f32 = 46.0;
    const CAPTION_SCALE: f32 = 0.86;
    const CAPTION_GAP: f32 = 10.0;
    const CAPTION_LEAST: f32 = 120.0;
    /// Space either side of the icon beyond the bar's own square (10px each side of a 20px icon at 32px).
    const ICON_MARGIN: f32 = 4.0;
    /// Room kept clear to the right of the close button while the window is not maximised.
    const END_INSET: f32 = 6.0;
    /// How much of a caption button's cell its hover pill leaves free on each side, across and down.
    const PILL_INSET: Vec2 = Vec2::new(5.0, 2.0);
    // Give an intrinsic menu a bound before it chooses its overflow items.
    // Reserve a short title and a draggable gap even with many menu entries.
    const MIN_TITLE_ROOM: f32 = 64.;

    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            proxy_path: String::new(),
            proxy_icon: String::new(),
            proxy_icon_color: None,
            center_accessory: None,
            accessory_bounds: None,
            proxy_press: None,
            proxy_events: Vec::new(),
            title: title.into(),
            caption: String::new(),
            icon: String::new(),
            icon_file: String::new(),
            icon_color: None,
            pixel_sized: true,
            ui_scale: 1.0,
            display_scale: 1.0,
            icon_image: None,
            window_buttons: true,
            height: 32.0,
            color: None,
            hairline: true,
            document_modified: false,
            leading_inset: 0.0,
            content_width: 0.0,
            text_scale: 1.0,
            window_corner: 0.0,
            maximized: false,
            hover: None,
            pressed: None,
            last_press: None,
            caption_look: None,
            caption_inactive: false,
        }
    }

    /// Gives the bar a [`CaptionLook`].
    #[must_use]
    pub fn with_caption_look(mut self, look: CaptionLook) -> Self {
        self.caption_look = Some(look);
        self
    }

    #[must_use]
    pub fn with_caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = caption.into();
        self
    }

    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn with_icon_color(mut self, color: Color) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn set_icon_color(&mut self, color: Option<Color>) {
        self.icon_color = color;
    }

    #[must_use]
    pub fn with_window_buttons(mut self, buttons: bool) -> Self {
        self.window_buttons = buttons;
        self
    }

    /// Whether the window is maximised (the maximise button then shows restore).
    #[must_use]
    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    /// Tell the bar the window was maximised or restored from outside.
    pub fn set_maximized(&mut self, maximized: bool) {
        self.maximized = maximized;
    }

    #[must_use]
    pub fn with_icon_file(mut self, file: impl Into<String>) -> Self {
        self.icon_file = file.into();
        self
    }

    #[must_use]
    pub fn with_pixel_sized(mut self, pixel_sized: bool) -> Self {
        self.pixel_sized = pixel_sized;
        self
    }

    /// How many of the UI's units one of the window's pixels is, for a UI drawn `ui_scale`
    /// times bigger than its units on a screen the system scales by `display_scale`: the
    /// display scale over the UI scale, so a bar in the window's pixels is as big as the
    /// system's own there and does not grow with the UI. One when `pixel_sized` is off, or
    /// the UI scale is not a size.
    #[must_use]
    pub fn unit_for(pixel_sized: bool, ui_scale: f32, display_scale: f32) -> f32 {
        if !pixel_sized || !(ui_scale.is_finite() && ui_scale > 0.0) {
            return 1.0;
        }
        let density = if display_scale.is_finite() && display_scale > 0.0 {
            display_scale
        } else {
            1.0
        };
        density / ui_scale
    }

    /// Tells it how big the UI is drawn (`ui_scale`, the size the person asked the interface
    /// to be) and how much the system scales the screen it is on (`display_scale`), which
    /// [`pixel_sized`](Self::pixel_sized) sizes the bar by. Both are one until told, which
    /// leaves the bar in the UI's units. Non-finite or non-positive values are ignored.
    pub fn set_scales(&mut self, ui_scale: f32, display_scale: f32) {
        if ui_scale.is_finite() && ui_scale > 0.0 {
            self.ui_scale = ui_scale;
        }
        if display_scale.is_finite() && display_scale > 0.0 {
            self.display_scale = display_scale;
        }
    }

    /// How many of the UI's units one of the window's pixels is right now, see
    /// [`unit_for`](Self::unit_for).
    #[must_use]
    pub fn unit(&self) -> f32 {
        Self::unit_for(self.pixel_sized, self.ui_scale, self.display_scale)
    }

    /// How tall it is when nothing in it is taller, in the UI's units: its height in the
    /// window's pixels when pixel sized.
    #[must_use]
    pub fn bar_height(&self) -> f32 {
        self.caption_look.as_ref().map_or(self.height, |l| l.height) * self.unit()
    }

    /// How wide each of the window's buttons is, in the UI's units.
    #[must_use]
    pub fn button_width(&self) -> f32 {
        Self::BUTTON_WIDTH * self.unit()
    }

    /// How big the title is written, in the UI's units.
    fn title_px(&self) -> f32 {
        text_px(self.text_scale) * self.unit()
    }

    /// Reads the file [`icon_file`](Self::icon_file) names through `assets` (the program's
    /// embedded assets, a [`ContentResolver`](crate::skin::ContentResolver) over its content
    /// source, or any caller resolver) and keeps the image to draw it. Nothing is read from
    /// anywhere else. An empty `icon_file` clears the image.
    ///
    /// # Errors
    /// When the file is not there or is not an image; the bar then draws no image.
    pub fn load_icon_file(
        &mut self,
        assets: &dyn crate::skin::AssetResolver,
    ) -> Result<(), String> {
        self.icon_image = None;
        if self.icon_file.is_empty() {
            return Ok(());
        }
        let bytes = assets
            .read(&self.icon_file)
            .ok_or_else(|| format!("title bar icon_file '{}' was not found", self.icon_file))?;
        let image = Image::decode(&bytes, Filter::Linear).map_err(|e| {
            format!(
                "title bar icon_file '{}' is not an image: {e}",
                self.icon_file
            )
        })?;
        self.icon_image = Some(image);
        Ok(())
    }

    /// Sets the image drawn in place of the icon, for a program that decoded it itself.
    pub fn set_icon_image(&mut self, image: Option<Image>) {
        self.icon_image = image;
    }

    /// The image drawn in place of the icon, once [`load_icon_file`](Self::load_icon_file) has
    /// read it.
    #[must_use]
    pub fn icon_image(&self) -> Option<&Image> {
        self.icon_image.as_ref()
    }

    fn icon_glyph(&self) -> Option<char> {
        let mut chars = self.icon.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_ascii_alphanumeric() => Some(c),
            (Some(_), _) if !self.icon.is_empty() => crate::display::codicon_char(self.icon.trim()),
            _ => None,
        }
    }

    /// Whether it has an icon to draw: a glyph, or an image it was told the name of.
    fn has_icon(&self) -> bool {
        !self.icon_file.is_empty() || self.icon_glyph().is_some()
    }

    /// Room the icon takes at the left end.
    #[must_use]
    pub fn icon_room(&self) -> f32 {
        if self.has_icon() {
            self.bar_height() + Self::ICON_MARGIN * 2.0 * self.unit()
        } else {
            0.0
        }
    }

    /// Room the bar takes from the right end of what the layout can fill.
    #[must_use]
    pub fn buttons_room(&self) -> f32 {
        if !self.window_buttons {
            return 0.0;
        }
        match &self.caption_look {
            Some(look) => {
                let end = if self.maximized { 0.0 } else { look.end_inset };
                (look.buttons.iter().sum::<f32>() + end) * self.unit()
            }
            None => self.button_width() * 3.0 + self.end_inset(),
        }
    }

    /// Where one of the window's buttons is: 0 minimise, 1 maximise, 2 close.
    #[must_use]
    pub fn button_bounds(&self, bounds: Rect, index: usize) -> Rect {
        if let Some(look) = &self.caption_look {
            let unit = self.unit();
            let index = index.min(2);
            let after: f32 = look.buttons[index + 1..].iter().sum();
            let end_inset = if self.maximized { 0.0 } else { look.end_inset };
            let end = bounds.right() - (after + end_inset) * unit;
            let width = look.buttons[index] * unit;
            let height = (look.button_height * unit).min(bounds.height);
            return Rect::new(end - width, bounds.y, width, height);
        }
        let width = self.button_width();
        let right =
            bounds.right() - self.end_inset() - (2usize.saturating_sub(index)) as f32 * width;
        Rect::new(right - width, bounds.y, width, bounds.height)
    }

    /// Margin right of the close button: the window's edge is not where its hover pill ends.
    fn end_inset(&self) -> f32 {
        if self.maximized {
            0.0
        } else {
            Self::END_INSET * self.unit()
        }
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<BarPart> {
        if !bounds.contains(point) {
            return None;
        }
        if self.window_buttons {
            for (i, part) in [BarPart::Minimize, BarPart::Maximize, BarPart::Close]
                .into_iter()
                .enumerate()
            {
                if self.button_bounds(bounds, i).contains(point) {
                    return Some(part);
                }
            }
        }
        Some(BarPart::Bar)
    }

    /// The text box (title plus caption) the bar paints, for the width it is given.
    pub fn take_proxy_events(&mut self) -> Vec<ProxyEvent> {
        std::mem::take(&mut self.proxy_events)
    }
    fn proxy_width(&self) -> f32 {
        if self.proxy_icon.is_empty() && self.proxy_path.is_empty() {
            0.
        } else {
            24.
        }
    }
    pub fn proxy_bounds(&self, font: &Font, bounds: Rect) -> Rect {
        if self.proxy_width() == 0. {
            return Rect::ZERO;
        }
        self.title_run(font, bounds).map_or(Rect::ZERO, |r| {
            Rect::new(r.left - 24., bounds.y, 22., bounds.height)
        })
    }
    pub fn title_painted_bounds(&self, font: &Font, bounds: Rect) -> Rect {
        self.title_run(font, bounds).map_or(Rect::ZERO, |r| {
            Rect::new(
                r.left,
                bounds.y,
                r.title_w
                    + r.dot
                    + if r.caption.is_empty() {
                        0.
                    } else {
                        Self::CAPTION_GAP + r.caption_w
                    },
                bounds.height,
            )
        })
    }
    fn proxy_input(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let cancel = matches!(
            event.event,
            InputEvent::Focus(false)
                | InputEvent::Key {
                    key: Key::Escape,
                    down: true,
                    ..
                }
        );
        if cancel && self.proxy_press.take().is_some() {
            self.proxy_events.push(ProxyEvent::Cancel);
            ctx.release();
            ctx.consume();
            ctx.redraw();
            return true;
        }
        let Some((phase, at, button)) = pointer(event) else {
            return false;
        };
        if phase == Phase::Down
            && is_primary_down(phase, button)
            && self.proxy_width() > 0.
            && self.proxy_bounds(&ctx.font, ctx.bounds).contains(at)
        {
            self.proxy_press = Some((at, false));
            ctx.capture();
        } else if let Some((start, drag)) = self.proxy_press {
            let moved = drag || start.distance(at) > 4.;
            match phase {
                Phase::Move if moved => {
                    self.proxy_press = Some((start, true));
                    let next = ProxyEvent::Drag(self.proxy_path.clone(), at);
                    if let Some(last @ ProxyEvent::Drag(..)) = self.proxy_events.last_mut() {
                        *last = next;
                    } else {
                        self.proxy_events.push(next);
                    }
                }
                Phase::Up | Phase::Cancel => {
                    self.proxy_press = None;
                    ctx.release();
                    self.proxy_events.push(if phase == Phase::Cancel {
                        ProxyEvent::Cancel
                    } else if moved {
                        ProxyEvent::Drop(self.proxy_path.clone(), at)
                    } else {
                        ProxyEvent::Menu(at)
                    });
                }
                _ => {}
            }
        } else {
            return false;
        }
        ctx.consume();
        ctx.redraw();
        true
    }
    fn title_run(&self, font: &Font, bounds: Rect) -> Option<TitleRun> {
        // C# `TitleBar` shows `Resolve(Title)` and `Resolve(Caption)`; the authored text stays in
        // the fields, so a language change re-resolves it.
        let locale = crate::localization::current();
        let title = locale.resolve_text(&self.title);
        if title.is_empty() {
            return None;
        }
        let px = self.title_px();
        let start = bounds.x
            + self.leading_inset
            + self.icon_room()
            + self.content_width
            + 16.0
            + self.proxy_width();
        let end = (bounds.right() - self.buttons_room())
            .min(self.accessory_bounds.map_or(f32::INFINITY, |r| r.x - 12.));
        let room = (end - start).max(0.0);
        if room <= 0. {
            return None;
        }
        let dot = if self.document_modified { 10.0 } else { 0.0 };
        let shown = fit_text(font, title, px, (room - dot - 1.).max(0.0));
        if shown.is_empty() {
            return None;
        }
        let size = font.measure(&shown, px);
        let caption_px = px * Self::CAPTION_SCALE;
        let mut caption = locale.resolve_text(&self.caption).to_owned();
        let caption_room = room - size.x - dot - Self::CAPTION_GAP;
        let mut caption_w = if caption.is_empty() {
            0.0
        } else {
            font.measure(&caption, caption_px).x
        };
        if !caption.is_empty() && caption_w > caption_room {
            caption = if caption_room >= Self::CAPTION_LEAST {
                fit_text(font, &caption, caption_px, caption_room)
            } else {
                String::new()
            };
            caption_w = if caption.is_empty() {
                0.0
            } else {
                font.measure(&caption, caption_px).x
            };
        }
        let whole = size.x
            + dot
            + if caption.is_empty() {
                0.0
            } else {
                Self::CAPTION_GAP + caption_w
            };
        // Account for kerning at an ellipsis and subpixel rounding.
        if whole > room {
            return None;
        }
        // Centred in the bar, pushed right of the content and left of the buttons.
        let left = (bounds.center().x - (whole - self.proxy_width()) * 0.5)
            .min(end - whole)
            .max(start);
        Some(TitleRun {
            left,
            title: shown,
            title_w: size.x,
            caption,
            caption_w,
            px,
            caption_px,
            dot,
        })
    }

    fn toggle_maximize(&mut self, ctx: &mut EventCtx) {
        self.maximized = !self.maximized;
        ctx.emit(Action::Custom(
            if self.maximized {
                window_action::MAXIMIZE
            } else {
                window_action::RESTORE
            }
            .into(),
        ));
    }
}

struct TitleRun {
    left: f32,
    title: String,
    title_w: f32,
    caption: String,
    caption_w: f32,
    px: f32,
    caption_px: f32,
    dot: f32,
}

impl Widget for TitleBar {
    fn leaves_focus(&self) -> bool {
        true
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        // Set, never multiplied: the same scales again leave the bar as it is.
        self.set_scales(ui_scale, display_scale);
    }

    fn center_accessory(&self) -> Option<WidgetId> {
        self.center_accessory
    }
    fn set_accessory_bounds(&mut self, rect: Option<Rect>, width: f32) {
        self.accessory_bounds = rect;
        self.content_width = width;
    }
    fn child_insets(&self) -> Insets {
        // A centered accessory already partitions the title and child space.
        // Keep its alignment independent of whether a document title is set.
        let reserved = if !self.title.is_empty() && self.center_accessory.is_none() {
            16. + self.proxy_width()
                + Self::MIN_TITLE_ROOM * self.unit()
                + if self.document_modified { 10. } else { 0. }
        } else {
            0.
        };
        Insets::new(
            self.leading_inset + self.icon_room(),
            0.,
            self.buttons_room() + reserved,
            0.,
        )
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let title = crate::localization::with_text(&self.title, |title| {
            font.measure(title, self.title_px()).x
        });
        Vec2::new(
            self.leading_inset
                + self.icon_room()
                + self.content_width
                + title
                + self.buttons_room(),
            self.bar_height().max(font.line_height(self.title_px())),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let theme = *ctx.theme;
        ctx.canvas
            .fill_rect(bounds, self.color.unwrap_or(theme.surface));
        if self.hairline {
            ctx.canvas.fill_rect(
                Rect::new(bounds.x, bounds.bottom() - 1.0, bounds.width, 1.0),
                theme.border,
            );
        }

        if self.has_icon() {
            let room = Rect::new(
                bounds.x + self.leading_inset,
                bounds.y,
                self.icon_room(),
                bounds.height,
            );
            let tint = self.icon_color.unwrap_or(theme.accent);
            if !self.icon_file.is_empty() {
                // A square half the bar's height, in the middle of the icon's room, as the glyph is.
                let side = (self.bar_height() * 0.625).round().max(12.0);
                let area = Rect::new(
                    (room.center().x - side * 0.5).round(),
                    (room.center().y - side * 0.5).round(),
                    side,
                    side,
                );
                if let Some(image) = &self.icon_image {
                    let size = image.size();
                    let fitted =
                        crate::display::ImageFit::Contain.fit_rect(size, area, Origin::Center);
                    ctx.canvas.image(image, fitted, tint);
                } else {
                    // Not read from a file: it may be a sprite the skin has under that name.
                    let _ = ctx.skin(&self.icon_file, SkinState::Normal, area, tint);
                }
            } else if let Some(glyph) = self.icon_glyph() {
                let px = (self.bar_height() * 0.625).round().max(12.0);
                paint_text(
                    ctx.canvas,
                    &Font::icons(),
                    &glyph.to_string(),
                    room,
                    px,
                    tint,
                    HAlign::Center,
                );
            }
        }

        if let Some(run) = self.title_run(ctx.font, bounds) {
            let left = run.left - self.proxy_width();
            let end = (bounds.right() - self.buttons_room())
                .min(self.accessory_bounds.map_or(f32::INFINITY, |r| r.x - 12.));
            ctx.canvas.clipped(
                Rect::new(left, bounds.y, (end - left).max(0.), bounds.height),
                |canvas| {
                    if self.proxy_width() > 0. {
                        let glyph = crate::display::codicon_char(&self.proxy_icon)
                            .or_else(|| crate::display::codicon_char("file"))
                            .unwrap_or('?');
                        paint_text(
                            canvas,
                            &Font::icons(),
                            &glyph.to_string(),
                            Rect::new(run.left - 24., bounds.y, 22., bounds.height),
                            16.,
                            self.proxy_icon_color.unwrap_or(theme.muted),
                            HAlign::Center,
                        );
                    }
                    let ink = fade(theme.text, 0.85);
                    let title_area =
                        Rect::new(run.left, bounds.y, run.title_w + 2.0, bounds.height);
                    if let Some(look) = &self.caption_look {
                        paint_caption_text(
                            canvas,
                            ctx.font,
                            &run.title,
                            title_area,
                            run.px,
                            look,
                            self.unit(),
                        );
                    } else {
                        paint_text(
                            canvas,
                            ctx.font,
                            &run.title,
                            title_area,
                            run.px,
                            ink,
                            HAlign::Left,
                        );
                    }
                    if run.dot > 0.0 {
                        let dot_x = run.left + run.title_w + 5.0 + 2.5;
                        canvas.circle(Vec2::new(dot_x, bounds.center().y), 2.5, theme.accent);
                    }
                    if !run.caption.is_empty() {
                        let at = run.left + run.title_w + run.dot + Self::CAPTION_GAP;
                        let area = Rect::new(at, bounds.y, run.caption_w + 2.0, bounds.height);
                        if let Some(look) = &self.caption_look {
                            let quiet = CaptionLook {
                                ink: theme.readable_muted(),
                                ..look.clone()
                            };
                            paint_caption_text(
                                canvas,
                                ctx.font,
                                &run.caption,
                                area,
                                run.caption_px,
                                &quiet,
                                self.unit(),
                            );
                        } else {
                            paint_text(
                                canvas,
                                ctx.font,
                                &run.caption,
                                area,
                                run.caption_px,
                                theme.readable_muted(),
                                HAlign::Left,
                            );
                        }
                    }
                },
            );
        }

        if self.window_buttons {
            for (i, part) in [BarPart::Minimize, BarPart::Maximize, BarPart::Close]
                .into_iter()
                .enumerate()
            {
                let over = ctx.hovered && self.hover == Some(part);
                let down = over && ctx.pressed && self.pressed == Some(part);
                let glyph = match part {
                    BarPart::Minimize => Glyph::Minimize,
                    BarPart::Maximize if self.maximized => Glyph::Restore,
                    BarPart::Maximize => Glyph::Maximize,
                    _ => Glyph::Close,
                };
                let corner = if part == BarPart::Close && !self.maximized {
                    self.window_corner
                } else {
                    0.0
                };
                let area = self.button_bounds(bounds, i);
                if let Some(look) = &self.caption_look
                    && paint_caption_button(
                        ctx,
                        look,
                        self.unit(),
                        area,
                        i,
                        over,
                        down,
                        self.maximized,
                        self.caption_inactive,
                    )
                {
                    continue;
                }
                let _ = corner;
                let pill = Rect::new(
                    area.x + Self::PILL_INSET.x * self.unit(),
                    area.y + Self::PILL_INSET.y * self.unit(),
                    (area.width - Self::PILL_INSET.x * 2.0 * self.unit()).max(0.0),
                    (area.height - Self::PILL_INSET.y * 2.0 * self.unit()).max(0.0),
                );
                paint_window_button_in(ctx, pill, glyph, over, down, 6.0 * self.unit(), true);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        if self.proxy_input(ctx, event) {
            return;
        }
        let Some((phase, position, button)) = pointer(event) else {
            return;
        };
        match phase {
            Phase::Move => {
                let part = self.part_at(ctx.bounds, position);
                if part != self.hover {
                    self.hover = part;
                    ctx.redraw();
                }
            }
            Phase::Down if is_primary_down(phase, button) => {
                let Some(part) = self.part_at(ctx.bounds, position) else {
                    return;
                };
                self.hover = Some(part);
                ctx.consume();
                ctx.redraw();
                if part != BarPart::Bar {
                    self.pressed = Some(part);
                    ctx.capture();
                    return;
                }
                // A double click maximises it or brings it back, a press moves it.
                if self
                    .last_press
                    .is_some_and(|t| (0.0..DOUBLE_CLICK).contains(&(event.time - t)))
                {
                    self.last_press = None;
                    self.toggle_maximize(ctx);
                } else {
                    self.last_press = Some(event.time);
                    ctx.emit(Action::Custom(window_action::DRAG.into()));
                }
            }
            Phase::Up if button == MouseButton::Left || self.pressed.is_some() => {
                let Some(pressed) = self.pressed.take() else {
                    return;
                };
                ctx.release();
                ctx.redraw();
                if self.part_at(ctx.bounds, position) != Some(pressed) {
                    return;
                }
                match pressed {
                    BarPart::Minimize => ctx.emit(Action::Custom(window_action::MINIMIZE.into())),
                    BarPart::Maximize => self.toggle_maximize(ctx),
                    BarPart::Close => ctx.emit(Action::Custom(window_action::CLOSE.into())),
                    BarPart::Bar => {}
                }
            }
            Phase::Cancel => {
                if self.pressed.take().is_some() {
                    ctx.release();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        match self.pressed.or_else(|| self.part_at(bounds, point)) {
            Some(BarPart::Minimize | BarPart::Maximize | BarPart::Close) => Some(Cursor::Pointer),
            _ => None,
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.pressed.is_none() && self.hover.take().is_some() {
            ctx.redraw();
        }
    }
}

// ---------------------------------------------------------------------------
// StatusBar
// ---------------------------------------------------------------------------

/// Parsed segment of a [`StatusBar`] item's text (`$(name)` Codicon tokens or literal text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusSegment<'a> {
    Text(&'a str),
    Icon(char),
}

fn parse_status_segments(text: &str) -> Vec<StatusSegment<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("$(") {
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty()
            && let Some(glyph) = crate::display::codicon_char(name)
        {
            if start > 0 {
                out.push(StatusSegment::Text(&rest[..start]));
            }
            out.push(StatusSegment::Icon(glyph));
            rest = &after[end + 1..];
            continue;
        }
        // Unknown $(name): emit through "$(" as literal text and keep scanning.
        out.push(StatusSegment::Text(&rest[..start + 2]));
        rest = after;
    }
    if !rest.is_empty() {
        out.push(StatusSegment::Text(rest));
    }
    out
}

/// The width of a piece of a status text with the spaces at its end, which `measure` leaves out. An icon stands
/// behind them.
fn status_piece_width(font: &Font, text: &str, px: f32) -> f32 {
    let words = text.trim_end_matches(' ');
    let spaces = (text.len() - words.len()) as f32;
    let space = font.measure("a a", px).x - font.measure("aa", px).x;
    font.measure(words, px).x + spaces * space
}

fn measure_status_text(font: &Font, text: &str, px: f32) -> f32 {
    if !text.contains("$(") {
        return font.measure(text, px).x;
    }
    let icon_side = (font.line_height(px) * 0.9).round();
    let mut width = 0.0;
    for seg in parse_status_segments(text) {
        match seg {
            StatusSegment::Text(s) => width += status_piece_width(font, s, px),
            StatusSegment::Icon(_) => width += icon_side,
        }
    }
    width
}

fn fit_status_text(font: &Font, text: &str, px: f32, room: f32) -> String {
    // Match C# StatusBar.Fitted: leave text with inline $(icon) tokens whole so tags are never sliced.
    if text.contains("$(") {
        return text.to_owned();
    }
    fit_text(font, text, px, room)
}

fn paint_status_text(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    area: Rect,
    px: f32,
    color: Color,
    scale: f32,
) {
    if !text.contains("$(") {
        paint_text(canvas, font, text, area, px, color, HAlign::Center);
        return;
    }
    let segments = parse_status_segments(text);
    let icon_side = (font.line_height(px) * 0.9).round();
    let total_w: f32 = segments
        .iter()
        .map(|seg| match seg {
            StatusSegment::Text(s) => status_piece_width(font, s, px),
            StatusSegment::Icon(_) => icon_side,
        })
        .sum();
    let mut x = area.x + ((area.width - total_w) * 0.5).max(0.0);
    let line_h = font.line_height(px);
    let text_y = area.y + (area.height - line_h) * 0.5;
    let icon_y = area.y + (area.height - icon_side) * 0.5;
    canvas.clipped(area, |c| {
        for seg in segments {
            match seg {
                StatusSegment::Text(s) => {
                    let _ = c.text(font, s, Vec2::new(x, text_y), px, color);
                    x += status_piece_width(font, s, px);
                }
                StatusSegment::Icon(ch) => {
                    let icon_rect = Rect::new(x.round(), icon_y.round(), icon_side, icon_side);
                    crate::display::draw_codicon(c, ch, icon_rect, color, scale);
                    x += icon_side;
                }
            }
        }
    });
}

/// One piece of a [`StatusBar`]: a few words that can be clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusItem {
    /// What it says. Set it as often as it changes, it is only drawn.
    pub text: String,
    /// What comes up when the pointer rests on it.
    pub tooltip: String,
    /// Whether it goes at the right end of the bar rather than the left.
    pub right: bool,
    /// Whether clicking it emits [`Action::Selected`] with its index.
    pub pressable: bool,
    /// The colour of its words, or the bar's.
    pub color: Option<Color>,
    /// A colour behind it, an error that wants seeing.
    pub background: Option<Color>,
    /// How wide it is at the least, so a number that changes doesn't push everything about.
    pub min_width: f32,
    /// Whether it is there right now.
    pub visible: bool,
}

impl StatusItem {
    fn shown(&self) -> bool {
        self.visible && !self.text.is_empty()
    }
}

/// A part of a [`StatusBar`] a point can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusSlot {
    /// The free `left` text.
    Left,
    /// The free `right` text.
    Right,
    /// An item, by index.
    Item(usize),
}

/// The strip along the bottom of an editor that says where things stand. A free text at
/// each end ([`left`](Self::left), [`right`](Self::right)) and, between them and at either
/// side, any number of [`StatusItem`]s that light under the pointer and emit
/// [`Action::Selected`] with their index when clicked.
#[derive(Clone, Debug)]
pub struct StatusBar {
    /// Text at the left end.
    pub left: String,
    /// Text at the right end.
    pub right: String,
    items: Vec<StatusItem>,
    /// The colour of the strip, or the theme's surface.
    pub color: Option<Color>,
    /// The colour of the words, or whichever of the theme's inks reads best.
    pub text_color: Option<Color>,
    /// The scale of the text; zero for a little smaller than a control's.
    pub text_scale: f32,
    /// Whether a hairline runs along its top.
    pub hairline: bool,
    /// How much bigger or smaller than its own the skin writes its text, derived from the
    /// theme and kept apart from the explicit [`text_scale`](Self::text_scale).
    skin_text: f32,
    hover: Option<StatusSlot>,
    pressed: Option<usize>,
}

impl Default for StatusBar {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusBar {
    const ITEM_PADDING: f32 = 8.0;
    const HEIGHT_PADDING: f32 = 6.0;
    const EDGE: f32 = 12.0;
    /// Air between two neighbouring items, so their hover boxes never touch.
    const ITEM_GAP: f32 = 2.0;
    const LEFT_GAP: f32 = 12.0;
    const TEXT_SHARE: f32 = 0.78;
    const LEAST_CONTRAST: f32 = 3.0;

    #[must_use]
    pub fn new() -> Self {
        Self {
            left: String::new(),
            right: String::new(),
            items: Vec::new(),
            color: None,
            text_color: None,
            text_scale: 0.0,
            hairline: true,
            skin_text: 1.0,
            hover: None,
            pressed: None,
        }
    }

    #[must_use]
    pub fn with_left(mut self, text: impl Into<String>) -> Self {
        self.left = text.into();
        self
    }

    #[must_use]
    pub fn with_right(mut self, text: impl Into<String>) -> Self {
        self.right = text.into();
        self
    }

    pub fn set_left(&mut self, text: impl Into<String>) {
        self.left = text.into();
    }

    pub fn set_right(&mut self, text: impl Into<String>) {
        self.right = text.into();
    }

    /// Add a piece that only says something at the end of the left or the right cluster.
    /// Returns its index.
    pub fn add(&mut self, text: impl Into<String>, right: bool) -> usize {
        self.add_item(text, right, false, "")
    }

    /// Add a piece with a tooltip, optionally pressable (clicking it emits
    /// [`Action::Selected`] with its index). Returns its index.
    pub fn add_item(
        &mut self,
        text: impl Into<String>,
        right: bool,
        pressable: bool,
        tooltip: impl Into<String>,
    ) -> usize {
        self.items.push(StatusItem {
            text: text.into(),
            tooltip: tooltip.into(),
            right,
            pressable,
            color: None,
            background: None,
            min_width: 0.0,
            visible: true,
        });
        self.items.len() - 1
    }

    /// Replace what an item says. Ignored for an index it hasn't got.
    pub fn set_text(&mut self, index: usize, text: impl Into<String>) {
        if let Some(item) = self.items.get_mut(index) {
            item.text = text.into();
        }
    }

    /// What an item says, empty for an index it hasn't got.
    #[must_use]
    pub fn text(&self, index: usize) -> &str {
        self.items.get(index).map_or("", |item| item.text.as_str())
    }

    #[must_use]
    pub fn items(&self) -> &[StatusItem] {
        &self.items
    }

    pub fn item_mut(&mut self, index: usize) -> Option<&mut StatusItem> {
        self.items.get_mut(index)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.hover = None;
        self.pressed = None;
    }

    /// The tooltip of whichever piece the pointer is on.
    #[must_use]
    pub fn hover_tooltip(&self) -> &str {
        match self.hover {
            Some(StatusSlot::Item(i)) => self.items.get(i).map_or("", |item| item.tooltip.as_str()),
            _ => "",
        }
    }

    fn px(&self) -> f32 {
        if self.text_scale > 0.0 {
            TEXT_PX * self.text_scale
        } else {
            TEXT_PX * 0.95 * self.skin_text
        }
    }

    /// Where every shown piece is on a bar of `bounds`.
    #[must_use]
    pub fn layout(&self, font: &Font, bounds: Rect) -> Vec<(StatusSlot, Rect)> {
        let px = self.px();
        let pad = Self::ITEM_PADDING * 2.0;
        let width_of = |text: &str, min: f32| (measure_status_text(font, text, px) + pad).max(min);

        let mut right_pieces: Vec<(StatusSlot, f32)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.shown() && it.right)
            .map(|(i, it)| (StatusSlot::Item(i), width_of(&it.text, it.min_width)))
            .collect();
        if !self.right.is_empty() {
            right_pieces.push((StatusSlot::Right, width_of(&self.right, 0.0)));
        }
        let right_total: f32 = right_pieces.iter().map(|(_, w)| w).sum::<f32>()
            + Self::ITEM_GAP * right_pieces.len().saturating_sub(1) as f32;
        let right_start = bounds.right() - Self::EDGE - right_total;

        let mut out = Vec::new();
        let mut x = bounds.x + Self::EDGE;
        let mut left_pieces: Vec<(StatusSlot, f32)> = Vec::new();
        if !self.left.is_empty() {
            left_pieces.push((StatusSlot::Left, width_of(&self.left, 0.0)));
        }
        left_pieces.extend(
            self.items
                .iter()
                .enumerate()
                .filter(|(_, it)| it.shown() && !it.right)
                .map(|(i, it)| (StatusSlot::Item(i), width_of(&it.text, it.min_width))),
        );
        for (slot, width) in left_pieces {
            let room = right_start - Self::LEFT_GAP - x;
            let clamped = width.min(room);
            if clamped > pad {
                out.push((slot, Rect::new(x, bounds.y, clamped, bounds.height)));
            }
            x += width + Self::ITEM_GAP;
        }
        let mut x = right_start;
        for (slot, width) in right_pieces {
            if width > pad {
                out.push((slot, Rect::new(x, bounds.y, width, bounds.height)));
            }
            x += width + Self::ITEM_GAP;
        }
        out
    }

    /// Where an item is on a bar of `bounds`; empty for one that isn't shown.
    #[must_use]
    pub fn item_bounds(&self, font: &Font, bounds: Rect, index: usize) -> Rect {
        self.layout(font, bounds)
            .into_iter()
            .find(|(slot, _)| *slot == StatusSlot::Item(index))
            .map_or(Rect::ZERO, |(_, r)| r)
    }

    fn slot_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<StatusSlot> {
        self.layout(font, bounds)
            .into_iter()
            .find(|(_, r)| r.contains(point))
            .map(|(slot, _)| slot)
    }

    fn text_of(&self, slot: StatusSlot) -> &str {
        match slot {
            StatusSlot::Left => &self.left,
            StatusSlot::Right => &self.right,
            StatusSlot::Item(i) => self.items.get(i).map_or("", |it| it.text.as_str()),
        }
    }

    fn pressable(&self, slot: StatusSlot) -> bool {
        matches!(slot, StatusSlot::Item(i) if self.items.get(i).is_some_and(|it| it.pressable))
    }
}

impl Widget for StatusBar {
    fn theme_changed(&mut self, theme: &Theme) {
        // Worked out from the base each time, never from what it was, so it cannot compound.
        self.skin_text = theme.text_ratio(TEXT_PX * 0.95, crate::theme::TextRole::Caption);
    }

    fn tooltip(&self) -> Option<&str> {
        let text = self.hover_tooltip();
        (!text.is_empty()).then_some(text)
    }
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(
            0.0,
            (font.line_height(self.px()) + Self::HEIGHT_PADDING * 2.0).round(),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let theme = *ctx.theme;
        let bar = self.color.unwrap_or(theme.surface);
        let ink = self.text_color.unwrap_or_else(|| {
            // Whichever of the theme's text / bar_text reads best on the bar, pre-blended
            // in sRGB so linear-space targets match C#'s sRGB quiet status bar ink.
            let ground = opaque_over_black(bar);
            let best =
                if contrast_ratio(theme.text, ground) >= contrast_ratio(theme.bar_text(), ground) {
                    theme.text
                } else {
                    theme.bar_text()
                };
            towards(ground, best.with_alpha(1.0), Self::TEXT_SHARE).with_alpha(best.a)
        });
        let skinned =
            self.color.is_none() && ctx.skin("status", SkinState::Normal, bounds, Color::WHITE);
        if !skinned {
            ctx.canvas.fill_rect(bounds, bar);
        }
        if self.hairline {
            ctx.canvas.fill_rect(
                Rect::new(bounds.x, bounds.y, bounds.width, 1.0),
                theme.border,
            );
        }
        let px = self.px();
        for (slot, area) in self.layout(ctx.font, bounds) {
            let text = self.text_of(slot);
            let item = match slot {
                StatusSlot::Item(i) => self.items.get(i),
                _ => None,
            };
            // Pills inside the bar, not slabs the bar's height.
            let down = (area.height - 12.0).max(0.0) * 0.5;
            let down = down.min(3.0);
            let pill = Rect::new(
                area.x + 1.0,
                area.y + down,
                area.width - 2.0,
                area.height - down * 2.0,
            );
            let round = pill.height * 0.5;
            if let Some(background) = item.and_then(|it| it.background) {
                ctx.canvas.rounded_rect(pill, round, background);
            }
            if ctx.hovered && self.hover == Some(slot) && self.pressable(slot) {
                ctx.canvas.rounded_rect(pill, round, theme.hover);
            }
            // A colour of its own that can't be read on the bar is the bar's text instead.
            let behind = item
                .and_then(|it| it.background)
                .map_or(bar, |b| composite(b, bar));
            let said = item
                .and_then(|it| it.color)
                .filter(|c| contrast_ratio(composite(*c, behind), behind) >= Self::LEAST_CONTRAST)
                .unwrap_or(ink);
            let room = area.width - Self::ITEM_PADDING * 2.0;
            let shown = fit_status_text(ctx.font, text, px, room);
            paint_status_text(ctx.canvas, ctx.font, &shown, area, px, said, ctx.scale);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        let Some((phase, position, button)) = pointer(event) else {
            return;
        };
        let slot = self.slot_at(&ctx.font, ctx.bounds, position);
        match phase {
            Phase::Move => {
                if slot != self.hover {
                    self.hover = slot;
                    ctx.redraw();
                }
            }
            Phase::Down if is_primary_down(phase, button) => {
                if ctx.bounds.contains(position) {
                    ctx.consume();
                }
                self.pressed = match slot {
                    Some(StatusSlot::Item(i)) if self.pressable(StatusSlot::Item(i)) => Some(i),
                    _ => None,
                };
                if self.pressed.is_some() {
                    ctx.capture();
                    ctx.redraw();
                }
            }
            Phase::Up => {
                if let Some(index) = self.pressed.take() {
                    ctx.release();
                    ctx.redraw();
                    if slot == Some(StatusSlot::Item(index)) {
                        ctx.emit(Action::Selected(index));
                    }
                }
            }
            Phase::Cancel => {
                if self.pressed.take().is_some() {
                    ctx.release();
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.hover.take().is_some() {
            ctx.redraw();
        }
    }
}

// ---------------------------------------------------------------------------
// WindowPanel
// ---------------------------------------------------------------------------

/// A flat button on a [`WindowPanel`]'s title bar, left of the close button.
#[derive(Clone, Debug, PartialEq)]
pub struct TitleAction {
    /// A codepoint of the icon font ([`Font::icons`]).
    pub icon: char,
    /// What it says when the pointer rests on it.
    pub tooltip: String,
    /// What it emits as [`Action::Command`] when pressed.
    pub command: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResizeEdgesMask {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl ResizeEdgesMask {
    const BOTTOM_RIGHT: Self = Self {
        left: false,
        right: true,
        top: false,
        bottom: true,
    };

    fn cursor(self) -> Cursor {
        match (self.left, self.right, self.top, self.bottom) {
            (true, false, true, false) | (false, true, false, true) => Cursor::ResizeNwSe,
            (false, true, true, false) | (true, false, false, true) => Cursor::ResizeNeSw,
            (true, false, false, false) | (false, true, false, false) => Cursor::ResizeHorizontal,
            (false, false, true, false) | (false, false, false, true) => Cursor::ResizeVertical,
            _ => Cursor::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowPart {
    Close,
    Maximize,
    Minimize,
    Action(usize),
    Grip,
    Edge(ResizeEdgesMask),
    Title,
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum WindowDrag {
    Move,
    Resize {
        start: Vec2,
        from: Vec2,
        edges: ResizeEdgesMask,
        applied: Vec2,
    },
    Part(WindowPart),
}

/// A little window inside the UI: a panel with a title bar along its top that drags it
/// about, minimise/maximise/close buttons it may have, flat actions of its own and a grip
/// in its bottom right corner that drags it bigger. What is in it goes under the title bar
/// ([`content_insets`](Self::content_insets) says how far).
///
/// A [`Widget`] cannot move itself, so intent is reported: [`window_action::MOVE`] with
/// [`take_move`](Self::take_move) (pointer delta), [`window_action::RESIZE`] with
/// [`take_resize`](Self::take_resize) (the clamped size wanted), and the minimise,
/// maximise/restore and close actions of [`window_action`]. Pressing anywhere emits
/// [`window_action::FRONT`]. Closing marks the window not [`is_open`](Self::is_open), after
/// which it takes no input and, once it has sunk away ([`LEAVE_TIME`](Self::LEAVE_TIME)),
/// paints nothing and emits [`window_action::CLOSED`]; [`open`](Self::open) shows it again,
/// popping in over [`ENTER_TIME`](Self::ENTER_TIME). A window that is opened or closed
/// part-way through its motion carries on from where it is rather than snapping.
#[derive(Clone, Debug)]
pub struct WindowPanel {
    /// What its title bar says.
    pub title: String,
    /// An icon in front of the title: one codepoint of the icon font ([`Font::icons`]) or the
    /// name of one of its icons ("settings", "git-branch"). Empty, or a name the icon font
    /// does not have, draws none.
    pub icon: String,
    pub closable: bool,
    pub minimizable: bool,
    pub maximizable: bool,
    /// Whether it has a grip in its bottom right corner that drags it bigger.
    pub resize_grip: bool,
    /// Whether its title bar drags it about.
    pub movable: bool,
    /// How tall its title bar is.
    pub title_height: f32,
    /// The scale of the title; zero for a touch bigger than a control's.
    pub text_scale: f32,
    /// The colour of the body, or the theme's elevated surface.
    pub color: Option<Color>,
    /// How round its corners are.
    pub radius: f32,
    /// The least it can be dragged down to.
    pub min_size: Vec2,
    /// The most it can be dragged up to, `None` for no limit.
    pub max_size: Option<Vec2>,
    /// Whether it comes and goes with a little motion rather than at once.
    pub animated: bool,
    /// Glass the window sits on, see [`Panel::glass`].
    pub glass: Option<GlassParams>,
    /// How much bigger or smaller than its own the skin writes the title, derived from the
    /// theme and kept apart from the explicit [`text_scale`](Self::text_scale).
    skin_text: f32,
    actions: Vec<TitleAction>,
    /// Whether to draw a dimmed backdrop scrim behind this floating window.
    scrim: bool,
    scrim_alpha: f32,
    prev_scrim_alpha: f32,
    open: bool,
    springs: [horizon_tween::UISpring; 3],
    previous_motion: [f32; 3],
    moving: bool,
    alpha_t: f32,
    prev_alpha_t: f32,
    maximized: bool,
    drag: Option<WindowDrag>,
    last_pointer: Vec2,
    pending_move: Vec2,
    pending_resize: Option<Vec2>,
    hover: Option<WindowPart>,
    last_title_press: Option<f64>,
}

impl WindowPanel {
    const GRIP: f32 = 14.0;
    const CLOSE_WIDTH: f32 = 30.0;
    const ACTION_WIDTH: f32 = 28.0;
    /// How long a window takes to come in, in seconds.
    pub const ENTER_TIME: f32 = 0.24;
    /// How long a window takes to go, in seconds.
    pub const LEAVE_TIME: f32 = 0.11;
    /// Duration of the group-opacity fade on enter, in seconds.
    const ENTER_OPACITY_TIME: f32 = 0.12;
    /// Duration of the backdrop scrim fade, in seconds.
    const SCRIM_TIME: f32 = 0.16;
    // How much smaller it starts or ends, and how far below where it belongs.
    const ENTER_SCALE: f32 = 0.96;
    const LEAVE_SCALE: f32 = 0.98;
    const ENTER_DROP: f32 = 8.0;
    const LEAVE_DROP: f32 = 5.0;
    /// How much bigger than a control's the title is written (`15px` subtitle).
    pub const TITLE_TEXT: f32 = 15.0 / TEXT_PX;

    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            icon: String::new(),
            closable: true,
            minimizable: false,
            maximizable: false,
            resize_grip: true,
            movable: true,
            title_height: crate::theme::ThemeMetrics::TOP_BAR_H,
            text_scale: 0.0,
            color: None,
            radius: crate::theme::ThemeMetrics::RADIUS_XL,
            min_size: Vec2::new(120.0, 80.0),
            max_size: None,
            animated: true,
            glass: None,
            skin_text: 1.0,
            actions: Vec::new(),
            scrim: false,
            scrim_alpha: 0.0,
            prev_scrim_alpha: 0.0,
            open: true,
            springs: [1., 0., 1.].map(horizon_tween::UISpring::new),
            previous_motion: [1., 0., 1.],
            moving: false,
            alpha_t: 1.0,
            prev_alpha_t: 1.0,
            maximized: false,
            drag: None,
            last_pointer: Vec2::ZERO,
            pending_move: Vec2::ZERO,
            pending_resize: None,
            hover: None,
            last_title_press: None,
        }
    }

    /// Enables or disables the dimmed backdrop scrim painted behind the floating window.
    #[must_use]
    pub fn with_scrim(mut self, scrim: bool) -> Self {
        self.set_scrim(scrim);
        self
    }

    pub fn set_scrim(&mut self, scrim: bool) {
        self.scrim = scrim;
        if self.open && scrim && self.scrim_alpha == 0.0 && !self.moving {
            self.scrim_alpha = 1.0;
            self.prev_scrim_alpha = 1.0;
        } else if !scrim {
            self.scrim_alpha = 0.0;
            self.prev_scrim_alpha = 0.0;
        }
    }

    #[must_use]
    pub fn has_scrim(&self) -> bool {
        self.scrim
    }

    #[must_use]
    pub(crate) fn scrim_alpha_at(&self, t: f32) -> f32 {
        (self.scrim_alpha + (self.prev_scrim_alpha - self.scrim_alpha) * (1.0 - t)).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn with_glass(mut self, glass: GlassParams) -> Self {
        self.glass = Some(glass);
        self
    }

    /// Puts an icon in front of the title, see [`icon`](Self::icon).
    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    /// The glyph of the icon font the icon is, when it names one.
    fn icon_glyph(&self) -> Option<char> {
        let mut chars = self.icon.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_ascii_alphanumeric() => Some(c),
            (Some(_), _) if !self.icon.is_empty() => crate::display::codicon_char(self.icon.trim()),
            _ => None,
        }
    }

    /// How big the icon is drawn, in pixels: a little over half the title bar.
    fn icon_side(&self) -> f32 {
        (self.title_height * 0.6).round()
    }

    /// How far in from the left edge of the bar the icon, and so the title, starts.
    fn title_inset(&self, radius: f32) -> f32 {
        radius.max(10.0) * 0.75 + 4.0
    }

    /// The room the icon takes in front of the title, nothing without one.
    fn icon_room(&self) -> f32 {
        if self.icon_glyph().is_some() {
            self.icon_side() + 6.0
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn with_minimize(mut self) -> Self {
        self.minimizable = true;
        self
    }

    #[must_use]
    pub fn with_maximize(mut self) -> Self {
        self.maximizable = true;
        self
    }

    #[must_use]
    pub fn with_closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    #[must_use]
    pub fn with_resize_grip(mut self, grip: bool) -> Self {
        self.resize_grip = grip;
        self
    }

    #[must_use]
    pub fn with_title_height(mut self, height: f32) -> Self {
        self.set_title_height(height);
        self
    }

    pub fn set_title_height(&mut self, height: f32) {
        if height.is_finite() && height >= 20.0 {
            self.title_height = height;
        }
    }

    #[must_use]
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.set_radius(radius);
        self
    }

    pub fn set_radius(&mut self, radius: f32) {
        if radius.is_finite() && radius >= 0.0 {
            self.radius = radius;
        }
    }

    #[must_use]
    pub fn with_title_action(
        mut self,
        icon: char,
        tooltip: impl Into<String>,
        command: u64,
    ) -> Self {
        self.add_title_action(icon, tooltip, command);
        self
    }

    /// Put a flat button on the title bar, left of the close button and of the ones added
    /// before it. Pressing it emits `Action::Command(command)`.
    pub fn add_title_action(&mut self, icon: char, tooltip: impl Into<String>, command: u64) {
        self.actions.push(TitleAction {
            icon,
            tooltip: tooltip.into(),
            command,
        });
    }

    #[must_use]
    pub fn title_actions(&self) -> &[TitleAction] {
        &self.actions
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Show it again after it was closed. One that was all the way gone pops in; one that
    /// was still on its way out turns round from where it is.
    pub fn open(&mut self) {
        if !self.open && !self.moving && self.animated {
            self.snap_motion([Self::ENTER_SCALE, Self::ENTER_DROP, 0.]);
        }
        self.open = true;
        self.target_motion([1., 0., 1.]);
    }

    #[must_use]
    pub fn with_entrance(mut self) -> Self {
        if self.animated {
            self.snap_motion([Self::ENTER_SCALE, Self::ENTER_DROP, 0.]);
            self.target_motion([1., 0., 1.]);
        }
        self
    }

    pub fn close(&mut self) {
        self.open = false;
        self.drag = None;
        self.hover = None;
        self.target_motion([Self::LEAVE_SCALE, Self::LEAVE_DROP, 0.]);
    }

    fn snap_motion(&mut self, values: [f32; 3]) {
        self.previous_motion = values;
        for (spring, value) in self.springs.iter_mut().zip(values) {
            spring.snap(value);
        }
        let a = values[2].clamp(0.0, 1.0);
        self.alpha_t = a;
        self.prev_alpha_t = a;
        let sa = if self.scrim { a } else { 0.0 };
        self.scrim_alpha = sa;
        self.prev_scrim_alpha = sa;
        self.moving = false;
    }

    fn target_motion(&mut self, values: [f32; 3]) {
        if !self.animated || Appearance::motion_speed() <= 0. {
            self.snap_motion(values);
            return;
        }
        for (spring, target) in self.springs.iter_mut().zip(values) {
            spring.set_target(target);
        }
        self.moving = self.springs.iter().any(|s| !s.is_settled())
            || (self.alpha_t - values[2].clamp(0.0, 1.0)).abs() > 0.001
            || (self.scrim && (self.scrim_alpha - values[2].clamp(0.0, 1.0)).abs() > 0.001);
        if !self.moving {
            self.snap_motion(values);
        }
    }

    pub fn is_leaving(&self) -> bool {
        !self.open && self.moving
    }

    pub fn is_animating(&self) -> bool {
        self.moving
    }

    /// Current painted opacity. Scale and displacement can still be settling.
    pub fn presence(&self) -> f32 {
        self.alpha_t.clamp(0., 1.)
    }

    fn motion(&self) -> (f32, f32, f32) {
        (
            self.springs[0].value(),
            self.springs[1].value(),
            self.presence(),
        )
    }

    fn step_motion(&mut self, dt: f32) {
        self.previous_motion = self.springs.map(|s| s.value());
        self.prev_alpha_t = self.alpha_t;
        self.prev_scrim_alpha = self.scrim_alpha;
        if !self.moving {
            return;
        }
        let speed = if self.animated {
            Appearance::motion_speed()
        } else {
            0.
        };
        if speed <= 0. {
            let target = if self.open {
                [1., 0., 1.]
            } else {
                [Self::LEAVE_SCALE, Self::LEAVE_DROP, 0.]
            };
            self.snap_motion(target);
            return;
        }
        let smooth = crate::motion::MotionTokens::spring_smooth();
        let response = if self.open {
            smooth.response
        } else {
            Self::LEAVE_TIME
        };
        self.moving = false;
        // Scale and Y-drop ride on spring_smooth (enter) or LEAVE_TIME (exit).
        for spring in &mut self.springs[..2] {
            self.moving |= spring.step_with(
                dt,
                response,
                smooth.damping_ratio,
                speed,
                horizon_tween::UISpring::POSITION_EPSILON,
            );
        }
        // Group opacity uses a crisp linear ramp from frame 1 (120ms enter, 110ms exit).
        let target_a = if self.open { 1.0 } else { 0.0 };
        let alpha_dur = if self.open {
            Self::ENTER_OPACITY_TIME
        } else {
            Self::LEAVE_TIME
        };
        let step_a = dt.max(0.0) * speed / alpha_dur.max(0.001);
        self.alpha_t = if self.open {
            (self.alpha_t + step_a).min(1.0)
        } else {
            (self.alpha_t - step_a).max(0.0)
        };
        self.springs[2].snap(self.alpha_t);
        if (self.alpha_t - target_a).abs() > 0.001 {
            self.moving = true;
        }
        if self.scrim {
            let step_s = dt.max(0.0) * speed / Self::SCRIM_TIME.max(0.001);
            self.scrim_alpha = if self.open {
                (self.scrim_alpha + step_s).min(1.0)
            } else {
                (self.scrim_alpha - step_s).max(0.0)
            };
            if (self.scrim_alpha - target_a).abs() > 0.001 {
                self.moving = true;
            }
        } else {
            self.scrim_alpha = 0.0;
        }
    }

    #[must_use]
    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    pub fn set_maximized(&mut self, maximized: bool) {
        self.maximized = maximized;
    }

    /// The delta the window was dragged by since this was last called.
    pub fn take_move(&mut self) -> Option<Vec2> {
        let delta = std::mem::take(&mut self.pending_move);
        (delta != Vec2::ZERO).then_some(delta)
    }

    /// The size the window wants to be, from the last resize drag, clamped to
    /// [`min_size`](Self::min_size) and [`max_size`](Self::max_size). Taken once.
    pub fn take_resize(&mut self) -> Option<Vec2> {
        self.pending_resize.take()
    }

    /// What the title bar's tooltip is for the point the pointer last was on, empty for none.
    #[must_use]
    pub fn hover_tooltip(&self) -> &str {
        match self.hover {
            Some(WindowPart::Action(i)) => self.actions.get(i).map_or("", |a| a.tooltip.as_str()),
            _ => "",
        }
    }

    /// Room the title bar takes from the top of the body: set `Style::padding.top` to it.
    #[must_use]
    pub fn content_insets(&self) -> Insets {
        Insets::new(0.0, self.title_height, 0.0, 0.0)
    }

    fn close_width(&self) -> f32 {
        Self::CLOSE_WIDTH.max((self.title_height * 1.15).round())
    }

    fn action_width(&self) -> f32 {
        Self::ACTION_WIDTH.max((self.title_height * 1.05).round())
    }

    /// The title bar, along the top.
    #[must_use]
    pub fn title_bounds(&self, bounds: Rect) -> Rect {
        Rect::new(bounds.x, bounds.y, bounds.width, self.title_height)
    }

    /// The x that closes it, empty when it has none.
    #[must_use]
    pub fn close_bounds(&self, bounds: Rect) -> Rect {
        if self.closable {
            let w = self.close_width();
            Rect::new(bounds.right() - w, bounds.y, w, self.title_height)
        } else {
            Rect::ZERO
        }
    }

    fn square_button(&self, bounds: Rect, slot: usize) -> Rect {
        let w = self.close_width();
        let right = bounds.right() - if self.closable { w } else { 0.0 } - slot as f32 * w;
        Rect::new(right - w, bounds.y, w, self.title_height)
    }

    /// The maximise button, empty when it has none.
    #[must_use]
    pub fn maximize_bounds(&self, bounds: Rect) -> Rect {
        if self.maximizable {
            self.square_button(bounds, 0)
        } else {
            Rect::ZERO
        }
    }

    /// The minimise button, empty when it has none.
    #[must_use]
    pub fn minimize_bounds(&self, bounds: Rect) -> Rect {
        if self.minimizable {
            self.square_button(bounds, usize::from(self.maximizable))
        } else {
            Rect::ZERO
        }
    }

    fn buttons_width(&self) -> f32 {
        self.close_width()
            * (usize::from(self.closable)
                + usize::from(self.maximizable)
                + usize::from(self.minimizable)) as f32
    }

    /// Where a title action is, empty for an index it hasn't got.
    #[must_use]
    pub fn action_bounds(&self, bounds: Rect, index: usize) -> Rect {
        if index >= self.actions.len() {
            return Rect::ZERO;
        }
        let w = self.action_width();
        let right =
            bounds.right() - self.buttons_width() - (self.actions.len() - 1 - index) as f32 * w;
        Rect::new(right - w, bounds.y, w, self.title_height)
    }

    /// The grip in the bottom right corner, empty when it has none.
    #[must_use]
    pub fn grip_bounds(&self, bounds: Rect) -> Rect {
        if self.resize_grip {
            Rect::new(
                bounds.right() - Self::GRIP,
                bounds.bottom() - Self::GRIP,
                Self::GRIP,
                Self::GRIP,
            )
        } else {
            Rect::ZERO
        }
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<WindowPart> {
        const RESIZE_OUTSIDE: f32 = 6.0;
        const RESIZE_INSIDE: f32 = 6.0;
        const RESIZE_CORNER: f32 = 16.0;
        let can_resize = self.resize_grip && !self.maximized;
        let outer = if can_resize {
            bounds.expand(RESIZE_OUTSIDE)
        } else {
            bounds
        };
        if !outer.contains(point) {
            return None;
        }
        if bounds.contains(point) {
            if self.close_bounds(bounds).contains(point) {
                return Some(WindowPart::Close);
            }
            if self.maximize_bounds(bounds).contains(point) {
                return Some(WindowPart::Maximize);
            }
            if self.minimize_bounds(bounds).contains(point) {
                return Some(WindowPart::Minimize);
            }
            if let Some(i) =
                (0..self.actions.len()).find(|i| self.action_bounds(bounds, *i).contains(point))
            {
                return Some(WindowPart::Action(i));
            }
            if self.grip_bounds(bounds).contains(point) {
                return Some(WindowPart::Grip);
            }
        }
        if can_resize {
            let dx_l = point.x - bounds.x;
            let dx_r = bounds.right() - point.x;
            let dy_t = point.y - bounds.y;
            let dy_b = bounds.bottom() - point.y;
            let near_l = dx_l <= RESIZE_INSIDE;
            let near_r = dx_r <= RESIZE_INSIDE;
            let near_t = dy_t <= RESIZE_INSIDE;
            let near_b = dy_b <= RESIZE_INSIDE;
            let left = near_l || (dx_l <= RESIZE_CORNER && (near_t || near_b));
            let right = near_r || (dx_r <= RESIZE_CORNER && (near_t || near_b));
            let top = near_t || (dy_t <= RESIZE_CORNER && (near_l || near_r));
            let bottom = near_b || (dy_b <= RESIZE_CORNER && (near_l || near_r));
            if left || right || top || bottom {
                return Some(WindowPart::Edge(ResizeEdgesMask {
                    left,
                    right,
                    top,
                    bottom,
                }));
            }
        }
        if !bounds.contains(point) {
            return None;
        }
        if self.title_bounds(bounds).contains(point) {
            return Some(WindowPart::Title);
        }
        Some(WindowPart::Body)
    }

    fn px(&self) -> f32 {
        if self.text_scale > 0.0 {
            TEXT_PX * self.text_scale
        } else {
            TEXT_PX * Self::TITLE_TEXT * self.skin_text
        }
    }

    /// Paints the window itself, settled, into `ctx`.
    pub(crate) fn tree_glass(&self) -> Option<GlassParams> {
        let radius = if self.maximized { 0. } else { self.radius };
        self.glass.map(|glass| glass.with_radius(radius))
    }

    pub(crate) fn motion_at(&self, t: f32) -> (f32, f32, f32) {
        let [scale, drop] = std::array::from_fn(|i| {
            let now = self.springs[i].value();
            now + (self.previous_motion[i] - now) * (1. - t)
        });
        let alpha = self.alpha_t + (self.prev_alpha_t - self.alpha_t) * (1. - t);
        (scale, drop, alpha.clamp(0., 1.))
    }

    pub(crate) fn paint_window(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let theme = *ctx.theme;
        let radius = if self.maximized { 0.0 } else { self.radius };

        let skinned = self.color.is_none()
            && self.glass.is_none()
            && ctx.skin("window", SkinState::Normal, bounds, Color::WHITE);
        if !skinned {
            let fill = glass_fill(
                self.glass.as_ref(),
                self.color.unwrap_or_else(|| theme.floating()),
            );
            if self.maximized {
                ctx.canvas.fill_rect(bounds, fill);
            } else {
                crate::theme::paint_elevation(
                    ctx.canvas,
                    bounds,
                    radius,
                    fill,
                    crate::theme::Elevation::E4,
                    &theme,
                );
            }
        }

        // One surface with the title bar: a delicate hairline under the title.
        let bar = self.title_bounds(bounds);
        let hairline = theme.hairline();
        ctx.canvas.fill_rect(
            Rect::new(
                bar.x + 1.0,
                bar.bottom() - 1.0,
                (bar.width - 2.0).max(0.0),
                1.0,
            ),
            hairline,
        );
        if Appearance::current().increase_contrast {
            ctx.canvas
                .stroke_rect(bounds, radius, 2.0, theme.hairline_strong());
        }

        let px = self.px();
        let reserved = self.buttons_width() + self.actions.len() as f32 * self.action_width();
        let icon_room = self.icon_room();
        if let Some(glyph) = self.icon_glyph() {
            let side = self.icon_side();
            let area = Rect::new(
                bar.x + self.title_inset(radius),
                (bar.center().y - side * 0.5).round(),
                side,
                side,
            );
            paint_text(
                ctx.canvas,
                &Font::icons(),
                &glyph.to_string(),
                area,
                side.max(10.0),
                theme.readable_muted(),
                HAlign::Center,
            );
        }
        let text_area = Rect::new(
            bar.x + self.title_inset(radius) + icon_room,
            bar.y,
            (bar.width - reserved - 14.0 - icon_room).max(0.0),
            bar.height,
        );
        let shown = crate::localization::with_text(&self.title, |title| {
            fit_text(ctx.font, title, px, text_area.width)
        });
        paint_text(
            ctx.canvas,
            &ctx.font.semibold(),
            &shown,
            text_area,
            px,
            theme.text,
            HAlign::Left,
        );

        let (is_hovered, is_pressed) = (ctx.hovered, ctx.pressed);
        let over = |part: WindowPart| is_hovered && self.hover == Some(part);
        let held = |part: WindowPart| is_pressed && self.drag == Some(WindowDrag::Part(part));
        // Rounded pill caption buttons inset from the title bar edges so hover fills never touch corners.
        let pill_rect = |r: Rect| -> Rect {
            let inset_y = ((r.height - 26.0).max(4.0) * 0.5).round().min(6.0);
            let inset_x = ((r.width - 28.0).max(4.0) * 0.5).round().min(6.0);
            Rect::new(
                r.x + inset_x,
                r.y + inset_y,
                (r.width - inset_x * 2.0).max(16.0),
                (r.height - inset_y * 2.0).max(16.0),
            )
        };

        if self.minimizable {
            let part = WindowPart::Minimize;
            paint_window_button_in(
                ctx,
                pill_rect(self.minimize_bounds(bounds)),
                Glyph::Minimize,
                over(part),
                over(part) && held(part),
                6.0,
                true,
            );
        }
        if self.maximizable {
            let part = WindowPart::Maximize;
            let glyph = if self.maximized {
                Glyph::Restore
            } else {
                Glyph::Maximize
            };
            paint_window_button_in(
                ctx,
                pill_rect(self.maximize_bounds(bounds)),
                glyph,
                over(part),
                over(part) && held(part),
                6.0,
                true,
            );
        }
        if self.closable {
            let part = WindowPart::Close;
            paint_window_button_in(
                ctx,
                pill_rect(self.close_bounds(bounds)),
                Glyph::Close,
                over(part),
                over(part) && held(part),
                6.0,
                true,
            );
        }

        // Title actions in the icon font, dim until the pointer is on them.
        let icons = Font::icons();
        for (i, action) in self.actions.iter().enumerate() {
            let area = pill_rect(self.action_bounds(bounds, i));
            let part = WindowPart::Action(i);
            if over(part) {
                let fill = if held(part) {
                    fade(theme.hover, 1.6)
                } else {
                    theme.hover
                };
                ctx.canvas.rounded_rect(area, 6.0, fill);
            }
            let ink = if over(part) {
                theme.text
            } else {
                theme.readable_muted()
            };
            let glyph = action.icon.to_string();
            let icon_px = (self.title_height * 0.42).round().max(10.0);
            paint_text(
                ctx.canvas,
                &icons,
                &glyph,
                area,
                icon_px,
                ink,
                HAlign::Center,
            );
        }

        // The grip, three dots along the curve of the corner, only while the pointer is on
        // it or it is being dragged.
        let resizing = matches!(self.drag, Some(WindowDrag::Resize { .. }));
        if self.resize_grip && (resizing || over(WindowPart::Grip)) {
            let shade = fade(theme.text, if resizing { 0.7 } else { 0.45 });
            let bend = radius.max(8.0);
            let middle = Vec2::new(bounds.right() - bend, bounds.bottom() - bend);
            let reach = bend - 4.0;
            for i in 0..3 {
                let angle = std::f32::consts::PI * (0.4 - 0.15 * i as f32);
                let dot = middle + Vec2::new(angle.cos(), angle.sin()) * reach;
                ctx.canvas.rounded_rect(
                    Rect::new(dot.x - 1.25, dot.y - 1.25, 2.5, 2.5),
                    1.25,
                    shade,
                );
            }
        }
    }

    fn toggle_maximize(&mut self, ctx: &mut EventCtx) {
        self.maximized = !self.maximized;
        ctx.emit(Action::Custom(
            if self.maximized {
                window_action::MAXIMIZE
            } else {
                window_action::RESTORE
            }
            .into(),
        ));
    }

    fn drag_to(&mut self, ctx: &mut EventCtx, position: Vec2) {
        if position == self.last_pointer {
            return;
        }
        match self.drag {
            Some(WindowDrag::Move) => {
                self.pending_move += position - self.last_pointer;
                self.last_pointer = position;
                ctx.emit(Action::Custom(window_action::MOVE.into()));
            }
            Some(WindowDrag::Resize {
                start,
                from,
                edges,
                applied,
            }) => {
                self.last_pointer = position;
                let delta = position - from;
                let mut want_w = start.x;
                let mut want_h = start.y;
                if edges.right {
                    want_w += delta.x;
                }
                if edges.left {
                    want_w -= delta.x;
                }
                if edges.bottom {
                    want_h += delta.y;
                }
                if edges.top {
                    want_h -= delta.y;
                }
                let mut size = Vec2::new(want_w, want_h).max(self.min_size);
                if let Some(most) = self.max_size {
                    size = size.min(most);
                }
                // For left/top edge drags, shift the origin by the actual size change so the opposite edge stays anchored.
                let new_applied = size - start;
                let step = new_applied - applied;
                let mut move_delta = Vec2::ZERO;
                if edges.left {
                    move_delta.x = -step.x;
                }
                if edges.top {
                    move_delta.y = -step.y;
                }
                self.drag = Some(WindowDrag::Resize {
                    start,
                    from,
                    edges,
                    applied: new_applied,
                });
                if move_delta != Vec2::ZERO {
                    self.pending_move += move_delta;
                    ctx.emit(Action::Custom(window_action::MOVE.into()));
                }
                if self.pending_resize != Some(size) {
                    self.pending_resize = Some(size);
                    ctx.emit(Action::Custom(window_action::RESIZE.into()));
                }
            }
            _ => {}
        }
    }

    fn finish_part(&mut self, ctx: &mut EventCtx, part: WindowPart) {
        match part {
            WindowPart::Close => {
                self.close();
                ctx.emit(Action::Custom(window_action::CLOSE.into()));
                ctx.redraw();
            }
            WindowPart::Minimize => ctx.emit(Action::Custom(window_action::MINIMIZE.into())),
            WindowPart::Maximize => self.toggle_maximize(ctx),
            WindowPart::Action(i) => {
                if let Some(action) = self.actions.get(i) {
                    ctx.emit(Action::Command(action.command));
                }
            }
            _ => {}
        }
    }
}

impl Widget for WindowPanel {
    fn hit_test_visible(&self) -> bool {
        self.open
    }
    fn accepts_scroll(&self) -> bool {
        self.open
    }
    fn window_panel(&self) -> Option<&WindowPanel> {
        Some(self)
    }
    fn window_panel_mut(&mut self) -> Option<&mut WindowPanel> {
        Some(self)
    }

    // Ui applies presence to the whole tree. Direct paint still owns its transform.
    fn paint_between(&self, ctx: &mut Paint<'_>, _fraction: f32) {
        self.paint_window(ctx);
    }

    fn interpolating(&self) -> bool {
        self.previous_motion != self.springs.map(|s| s.value())
            || self.prev_alpha_t != self.alpha_t
            || (self.scrim && self.prev_scrim_alpha != self.scrim_alpha)
    }

    fn provided_surface(&self, theme: &Theme) -> Option<crate::SurfaceContext> {
        Some(crate::SurfaceContext {
            role: SurfaceRole::Card,
            radius: if self.maximized { 0. } else { self.radius },
            inset: 0.,
            translucent: self.glass.is_some() || self.color.unwrap_or(theme.elevated).a < 0.99,
        })
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.skin_text =
            theme.text_ratio(TEXT_PX * Self::TITLE_TEXT, crate::theme::TextRole::Heading);
    }

    fn tooltip(&self) -> Option<&str> {
        let text = self.hover_tooltip();
        (!text.is_empty()).then_some(text)
    }
    fn clips_children(&self) -> bool {
        true
    }

    fn child_insets(&self) -> Insets {
        self.content_insets()
    }

    fn visual_outset(&self) -> f32 {
        if self.maximized {
            0.0
        } else {
            crate::theme::Elevation::E4.outset()
        }
    }

    fn hit_outset(&self) -> f32 {
        if self.open && self.resize_grip && !self.maximized {
            6.0
        } else {
            0.0
        }
    }

    fn backdrop_scrim(&self, theme: &Theme) -> Option<Color> {
        if !self.scrim {
            return None;
        }
        let sa = self.scrim_alpha.clamp(0.0, 1.0);
        if sa <= 0.001 {
            return None;
        }
        Some(if theme.is_dark() {
            Color::BLACK.with_alpha(0.45 * sa)
        } else {
            Color::rgb8(0x1B, 0x16, 0x26).with_alpha(0.25 * sa)
        })
    }

    fn glass(&self) -> Option<GlassParams> {
        let glass = self.glass?;
        let (_, _, alpha) = self.motion();
        if alpha <= 0.0 {
            return None;
        }
        let radius = if self.maximized { 0.0 } else { self.radius };
        Some(
            glass
                .with_radius(radius)
                .with_opacity(glass.opacity * alpha),
        )
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.open {
            return None;
        }
        match self.drag {
            Some(WindowDrag::Move) => return Some(Cursor::Grabbing),
            Some(WindowDrag::Resize { edges, .. }) => return Some(edges.cursor()),
            _ => {}
        }
        match self.part_at(bounds, point)? {
            WindowPart::Close
            | WindowPart::Minimize
            | WindowPart::Maximize
            | WindowPart::Action(_) => Some(Cursor::Pointer),
            WindowPart::Grip if self.resize_grip => Some(Cursor::ResizeNwSe),
            WindowPart::Edge(edges) if self.resize_grip => Some(edges.cursor()),
            WindowPart::Title if self.movable && !self.maximized => Some(Cursor::Grab),
            _ => None,
        }
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let title =
            crate::localization::with_text(&self.title, |title| font.measure(title, self.px()).x)
                + 20.0
                + self.icon_room();
        let actions = self.actions.len() as f32 * self.action_width();
        Vec2::new(
            (title + actions + self.buttons_width()).max(self.min_size.x),
            self.title_height.max(self.min_size.y),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.open && self.presence() <= 0.0 {
            return;
        }
        let (scale, drop, alpha) = self.motion();
        if scale == 1.0 && drop == 0.0 && alpha >= 1.0 {
            self.paint_window(ctx);
            return;
        }
        if alpha <= 0.0 {
            return;
        }
        // Scaled about its middle, then lowered, fading as a single group via Canvas::with_opacity.
        let middle = ctx.bounds.center();
        let matrix = Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            middle * (1.0 - scale) + Vec2::new(0.0, drop),
        );
        let (font, theme) = (ctx.font, ctx.theme);
        let (bounds, viewport, density) = (ctx.bounds, ctx.viewport, ctx.scale);
        let (focused, hovered, pressed, enabled) =
            (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
        ctx.canvas.transformed(matrix, |canvas| {
            canvas.with_opacity(alpha, |canvas| {
                let mut inner = Paint {
                    canvas,
                    font,
                    theme,
                    bounds,
                    viewport,
                    scale: density,
                    focused,
                    hovered,
                    pressed,
                    enabled,
                };
                self.paint_window(&mut inner);
            });
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open || !ctx.enabled {
            return;
        }
        if matches!(event.event, InputEvent::Scroll(_)) && ctx.bounds.contains(event.mouse) {
            // Wheel events never leak through a floating window to what is behind it (C# WindowPanel.OnScroll).
            ctx.consume();
            return;
        }
        let Some((phase, position, button)) = pointer(event) else {
            return;
        };
        match phase {
            Phase::Move => {
                self.drag_to(ctx, position);
                let part = self.part_at(ctx.bounds, position);
                if part != self.hover {
                    self.hover = part;
                    ctx.redraw();
                }
            }
            Phase::Down if is_primary_down(phase, button) => {
                let Some(part) = self.part_at(ctx.bounds, position) else {
                    return;
                };
                // A window blocks the pointer from what is behind it and comes to the front.
                ctx.consume();
                ctx.emit(Action::Custom(window_action::FRONT.into()));
                self.last_pointer = position;
                self.hover = Some(part);
                ctx.redraw();
                self.drag = match part {
                    WindowPart::Close
                    | WindowPart::Minimize
                    | WindowPart::Maximize
                    | WindowPart::Action(_) => Some(WindowDrag::Part(part)),
                    WindowPart::Grip => Some(WindowDrag::Resize {
                        start: ctx.bounds.size(),
                        from: position,
                        edges: ResizeEdgesMask::BOTTOM_RIGHT,
                        applied: Vec2::ZERO,
                    }),
                    WindowPart::Edge(edges) if self.resize_grip && !self.maximized => {
                        Some(WindowDrag::Resize {
                            start: ctx.bounds.size(),
                            from: position,
                            edges,
                            applied: Vec2::ZERO,
                        })
                    }
                    WindowPart::Edge(_) => None,
                    WindowPart::Title => {
                        if self.maximizable
                            && self
                                .last_title_press
                                .is_some_and(|t| (0.0..DOUBLE_CLICK).contains(&(event.time - t)))
                        {
                            self.last_title_press = None;
                            self.toggle_maximize(ctx);
                            None
                        } else {
                            self.last_title_press = Some(event.time);
                            (self.movable && !self.maximized).then_some(WindowDrag::Move)
                        }
                    }
                    WindowPart::Body => None,
                };
                if self.drag.is_some() {
                    ctx.capture();
                }
            }
            Phase::Up => {
                // OS event coalescing can leave the final position only on release.
                self.drag_to(ctx, position);
                let Some(drag) = self.drag.take() else {
                    return;
                };
                ctx.release();
                ctx.redraw();
                match drag {
                    WindowDrag::Part(part) if self.part_at(ctx.bounds, position) == Some(part) => {
                        self.finish_part(ctx, part);
                    }
                    WindowDrag::Resize { .. } => {
                        ctx.emit(Action::Custom(window_action::RESIZE_END.into()))
                    }
                    _ => {}
                }
            }
            Phase::Cancel => {
                if self.drag.take().is_some() {
                    ctx.release();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !ctx.hovered && self.drag.is_none() && self.hover.take().is_some() {
            ctx.redraw();
        }
        let leaving = self.is_leaving();
        let moving = self.moving;
        self.step_motion(dt);
        if moving {
            ctx.redraw();
        }
        if leaving && !self.moving {
            ctx.emit(Action::Custom(window_action::CLOSED.into()));
        }
    }
}

// ---------------------------------------------------------------------------
// Collapsible
// ---------------------------------------------------------------------------

/// A stack with a header over it that folds it away and back out again. Click the header (or
/// press Enter/Space on it; Right opens and Left folds) to fold it. It folds smoothly over
/// [`collapse_time`](Self::collapse_time) rather than snapping.
///
/// The host lays the children out below the header ([`content_insets`](Self::content_insets))
/// and reads [`shows_children`](Self::shows_children) and [`clips_children`](Self::clips_children);
/// the widget's own height while folding is [`fold_height`](Self::fold_height) of the full
/// content height, which the host reports with [`set_content_height`](Self::set_content_height).
/// Every toggle emits [`Action::Changed`].
#[derive(Clone, Debug)]
pub struct Collapsible {
    /// What the header says.
    pub title: String,
    /// How many seconds it takes to fold away or out, 0 to snap.
    pub collapse_time: f32,
    /// How tall the header is, 0 for as tall as a line of text needs.
    pub header_height: f32,
    /// How big the title is written, 0 for a control's size.
    pub text_scale: f32,
    /// The colour of the title and chevron, or the theme's muted ink.
    pub title_color: Option<Color>,
    /// A backdrop behind the lot.
    pub backdrop: Panel,
    /// How much bigger or smaller than a control's the skin writes the title, derived from
    /// the theme and kept apart from the explicit [`text_scale`](Self::text_scale).
    skin_text: f32,
    expanded: bool,
    progress: f32,
    settled: bool,
    content_height: f32,
    pressed_header: bool,
    hover_header: bool,
    changed: bool,
    header_cache: std::cell::Cell<f32>,
}

impl Collapsible {
    const HEADER_LINES: f32 = 1.6;

    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            collapse_time: 0.18,
            header_height: 0.0,
            text_scale: 0.0,
            title_color: None,
            backdrop: Panel::new(),
            skin_text: 1.0,
            expanded: true,
            progress: 1.0,
            settled: false,
            content_height: 0.0,
            pressed_header: false,
            hover_header: false,
            changed: false,
            header_cache: std::cell::Cell::new(0.0),
        }
    }

    #[must_use]
    pub fn with_expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self.progress = if expanded { 1.0 } else { 0.0 };
        self
    }

    #[must_use]
    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Fold it away or out. From code, before its first update or with a zero
    /// [`collapse_time`](Self::collapse_time) it snaps; otherwise it eases. Reports
    /// [`Action::Changed`] on the next update.
    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
        self.changed = true;
        if !self.settled || self.collapse_time <= 0.0 {
            self.progress = if expanded { 1.0 } else { 0.0 };
        }
    }

    /// Folds it away if it is open and opens it if it isn't.
    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    /// How far open it is right now, smoothly eased from 0 folded away to 1 all the way out.
    #[must_use]
    pub fn openness(&self) -> f32 {
        smoothstep(self.progress)
    }

    /// Whether anything below the header is showing (open or still folding).
    #[must_use]
    pub fn shows_children(&self) -> bool {
        self.progress > 0.0
    }

    /// Whether the host should cut its children off at the bottom of the widget (folding).
    #[must_use]
    pub fn clips_children(&self) -> bool {
        self.progress < 1.0
    }

    /// Whether it is still moving and wants frames.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.progress != if self.expanded { 1.0 } else { 0.0 }
    }

    /// Tell it how tall what is below the header is at full height.
    pub fn set_content_height(&mut self, height: f32) {
        self.content_height = height.max(0.0);
    }

    /// How tall the widget is for a header of `header` pixels and the content it was told.
    #[must_use]
    pub fn fold_height(&self, header: f32) -> f32 {
        header + self.content_height * self.openness()
    }

    fn px(&self) -> f32 {
        if self.text_scale > 0.0 {
            text_px(self.text_scale)
        } else {
            TEXT_PX * self.skin_text
        }
    }

    /// How tall the header is for `font`.
    #[must_use]
    pub fn header_height_for(&self, font: &Font) -> f32 {
        let height = if self.header_height > 0.0 {
            self.header_height
        } else {
            (font.line_height(self.px()) * Self::HEADER_LINES).round()
        };
        self.header_cache.set(height);
        height
    }

    /// Room the header takes from the top: set `Style::padding.top` to it.
    #[must_use]
    pub fn content_insets(&self, font: &Font) -> Insets {
        Insets::new(0.0, self.header_height_for(font), 0.0, 0.0)
    }

    /// Where the header is within `bounds`.
    #[must_use]
    pub fn header_bounds(&self, font: &Font, bounds: Rect) -> Rect {
        Rect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            self.header_height_for(font).min(bounds.height.max(0.0)),
        )
    }

    fn apply(&mut self, ctx: &mut EventCtx) {
        if self.changed {
            self.changed = false;
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }
}

impl Widget for Collapsible {
    fn theme_changed(&mut self, theme: &Theme) {
        self.skin_text = theme.text_ratio(TEXT_PX, crate::theme::TextRole::Body);
    }

    fn clips_children(&self) -> bool {
        self.progress < 1.0
    }

    fn shows_children(&self) -> bool {
        self.progress > 0.0
    }

    fn child_insets(&self) -> Insets {
        Insets::new(0.0, self.header_cache.get(), 0.0, 0.0)
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let header = self.header_height_for(font);
        let title =
            crate::localization::with_text(&self.title, |title| font.measure(title, self.px()).x)
                + header * 1.5;
        // Layout already measures the children and adds the header via
        // child_insets. Only an explicitly supplied content height is intrinsic.
        // Feeding the arranged viewport back here grows the next measurement.
        Vec2::new(title, self.content_height * self.openness())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let theme = *ctx.theme;
        self.backdrop.paint_surface(ctx);

        let header = self.header_bounds(ctx.font, ctx.bounds);
        if header.is_empty() {
            return;
        }
        let lit = ctx.enabled && (ctx.focused || (ctx.hovered && self.hover_header));
        // Always there, see-through when not lit, so the quads after it don't shift.
        ctx.canvas.rounded_rect(
            header,
            0.0,
            if lit {
                theme.hover
            } else {
                theme.hover.with_alpha(0.0)
            },
        );
        if ctx.focused {
            ctx.canvas
                .stroke_rect(header, 2.0, 1.0, fade(theme.accent, 0.8));
        }

        let mut ink = self.title_color.unwrap_or_else(|| theme.readable_muted());
        if !ctx.enabled {
            ink = fade(ink, 0.5);
        }
        let side = (header.height * 0.6).round();
        let indent = (header.height * 0.4).round();
        let chevron = Vec2::new(header.x + indent + side * 0.5, header.center().y);
        paint_chevron(
            ctx.canvas,
            chevron,
            side * 0.28,
            self.openness() >= 0.5,
            ink,
        );
        let text = Rect::new(
            chevron.x + side * 0.5 + indent * 0.75,
            header.y,
            (header.right() - indent - chevron.x - side * 0.5 - indent * 0.75).max(0.0),
            header.height,
        );
        let shown = crate::localization::with_text(&self.title, |title| {
            fit_text(ctx.font, title, self.px(), text.width)
        });
        paint_text(
            ctx.canvas,
            ctx.font,
            &shown,
            text,
            self.px(),
            ink,
            HAlign::Left,
        );
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) => {
                let header = self.header_bounds(&ctx.font, ctx.bounds);
                let on_header = header.contains(p.position);
                match p.phase {
                    Phase::Move => {
                        if on_header != self.hover_header {
                            self.hover_header = on_header;
                            ctx.redraw();
                        }
                    }
                    Phase::Down if is_primary_down(p.phase, p.button) => {
                        self.pressed_header = on_header;
                        if on_header {
                            ctx.focus();
                            ctx.consume();
                        }
                    }
                    Phase::Up => {
                        if self.pressed_header && on_header {
                            self.toggle();
                            ctx.consume();
                        }
                        self.pressed_header = false;
                    }
                    Phase::Cancel => self.pressed_header = false,
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                match key {
                    Key::Enter | Key::Space | Key::KeypadEnter => self.toggle(),
                    // Right opens it and left folds it, the way a tree does.
                    Key::Right if !self.expanded => self.set_expanded(true),
                    Key::Left if self.expanded => self.set_expanded(false),
                    _ => return,
                }
                ctx.consume();
            }
            _ => {}
        }
        self.apply(ctx);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn glass(&self) -> Option<GlassParams> {
        Widget::glass(&self.backdrop)
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (bounds.contains(point) && point.y - bounds.y < self.header_cache.get())
            .then_some(Cursor::Pointer)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.settled = true;
        if !ctx.hovered && self.hover_header {
            self.hover_header = false;
            ctx.redraw();
        }
        self.apply(ctx);
        let target = if self.expanded { 1.0 } else { 0.0 };
        if self.progress == target {
            return;
        }
        let step = if self.collapse_time > 0.0 && Appearance::motion_speed() > 0.0 {
            dt / self.collapse_time
        } else {
            1.0
        };
        self.progress = if self.expanded {
            (self.progress + step).min(1.0)
        } else {
            (self.progress - step).max(0.0)
        };
        ctx.redraw();
    }
}

// ---------------------------------------------------------------------------
// TabPanel
// ---------------------------------------------------------------------------

mod drag;
pub(crate) use drag::TabDrag;
pub use drag::{TabEvent, TabTearEvent};
/// A row of tab titles over pages, one page showing at a time. Click a tab (or Left/Right,
/// Ctrl+Tab, Ctrl+PageUp/PageDown while focused) to show its page; every change emits
/// [`Action::Selected`] with the tab's index. The selected tab has an accent underline.
///
/// The host shows only the selected child ([`selected`](Self::selected)) below the header
/// ([`content_insets`](Self::content_insets)). With [`fold_on_selected_tab`](Self::fold_on_selected_tab)
/// a click on the already selected tab folds the page away ([`window_action::FOLD`] /
/// [`window_action::UNFOLD`]); [`fold_amount`](Self::fold_amount) says how far.
#[derive(Clone, Debug)]
pub struct TabPanel {
    drag: TabDrag,
    pages: Vec<usize>,
    pub prev_hint: String,
    pub next_hint: String,
    tabs: Vec<String>,
    selected: usize,
    /// How big the titles are written, 0 for a control's size.
    pub text_scale: f32,
    /// How tall the header is, 0 for as tall as a line of text needs.
    pub header_height: f32,
    /// Where the row of tabs sits along the header.
    pub header_align: Origin,
    /// The gap between two tabs.
    pub spacing: f32,
    /// Extra room before and after each title.
    pub tab_padding: f32,
    /// The colour of the selected underline, or the theme's accent.
    pub accent: Option<Color>,
    /// The colour of the selected title, or the theme's text.
    pub color: Option<Color>,
    /// The colour of the titles that aren't selected, or the theme's muted ink.
    pub inactive_color: Option<Color>,
    /// Whether clicking the selected tab folds the page away.
    pub fold_on_selected_tab: bool,
    /// How many seconds folding takes.
    pub fold_time: f32,
    /// The layout a page is made from when the program adds pages of its own with
    /// [`add_tab_page`]. Empty for a panel whose pages are all in its layout.
    pub template: String,
    /// How much bigger or smaller than a control's the skin writes the titles, derived from
    /// the theme and kept apart from the explicit [`text_scale`](Self::text_scale).
    skin_text: f32,
    folded: bool,
    fold: f32,
    hover: Option<usize>,
    pressed: Option<usize>,
    header_cache: std::cell::Cell<f32>,
}

impl Default for TabPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl TabPanel {
    const HEADER_LINES: f32 = 2.0;
    const INDICATOR: f32 = 2.0;

    #[must_use]
    pub fn new() -> Self {
        Self {
            drag: Default::default(),
            pages: Vec::new(),
            tabs: Vec::new(),
            prev_hint: String::new(),
            next_hint: String::new(),
            selected: 0,
            text_scale: 0.0,
            header_height: 0.0,
            header_align: Origin::Left,
            spacing: 28.0,
            tab_padding: 0.0,
            accent: None,
            color: None,
            inactive_color: None,
            fold_on_selected_tab: false,
            fold_time: 0.22,
            template: String::new(),
            skin_text: 1.0,
            folded: false,
            fold: 0.0,
            hover: None,
            pressed: None,
            header_cache: std::cell::Cell::new(0.0),
        }
    }

    #[must_use]
    pub fn with_tabs(mut self, tabs: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.set_tabs(tabs);
        self
    }

    pub fn set_tabs(&mut self, tabs: impl IntoIterator<Item = impl Into<String>>) {
        self.tabs = tabs.into_iter().map(Into::into).collect();
        self.pages = (0..self.tabs.len()).collect();
        self.drag = Default::default();
        self.selected = self.selected.min(self.tabs.len().saturating_sub(1));
        self.hover = None;
        self.pressed = None;
    }

    /// Sets the layout pages added by [`add_tab_page`] are made from.
    #[must_use]
    pub fn with_template(mut self, template: impl Into<String>) -> Self {
        self.template = template.into();
        self
    }

    /// The layout name (or path) that pages added by [`add_tab_page`] are made from.
    #[must_use]
    pub fn template(&self) -> &str {
        &self.template
    }

    /// Sets the layout name (or path) that pages added by [`add_tab_page`] are made from.
    pub fn set_template(&mut self, template: impl Into<String>) {
        self.template = template.into();
    }

    /// Gives every page up to `pages` a tab, naming the ones nobody named "Tab 3" and so on
    /// (counting from one), so pages a layout declared without a title still have one.
    pub fn name_unnamed_pages(&mut self, pages: usize) {
        while self.tabs.len() < pages {
            let number = self.tabs.len() + 1;
            self.add_tab(format!("Tab {number}"));
        }
    }

    /// Add a tab at the end, returning its index.
    pub fn add_tab(&mut self, title: impl Into<String>) -> usize {
        self.pages.push(self.tabs.len());
        self.tabs.push(title.into());
        self.tabs.len() - 1
    }

    #[must_use]
    pub fn take_tab_events(&mut self) -> Vec<TabEvent> {
        std::mem::take(&mut self.drag.events)
    }
    /// Restore child indices atomically, keeping the selected page independent of tab position.
    pub fn restore_page_order(&mut self, order: &[usize], selected_page: usize) -> bool {
        if self.drag.active()
            || order.len() != self.pages.len()
            || !order.contains(&selected_page)
            || order
                .iter()
                .enumerate()
                .any(|(i, id)| order[..i].contains(id) || !self.pages.contains(id))
        {
            return false;
        }
        for (to, page) in order.iter().enumerate() {
            let from = self.pages.iter().position(|p| p == page).unwrap();
            self.move_tab(from, to);
        }
        self.selected = order.iter().position(|p| *p == selected_page).unwrap();
        self.drag = Default::default();
        true
    }
    pub fn page_order(&self) -> &[usize] {
        &self.pages
    }
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.len() || to >= self.len() {
            return false;
        }
        let selected = self.pages[self.selected];
        let page = self.pages.remove(from);
        self.pages.insert(to, page);
        let name = self.tabs.remove(from);
        self.tabs.insert(to, name);
        self.selected = self.pages.iter().position(|p| *p == selected).unwrap();
        true
    }
    pub fn tabs(&self) -> &[String] {
        &self.tabs
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The index of the tab showing; 0 when there are none.
    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Show a tab's page. Returns whether it changed; out-of-range indices are ignored.
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || self.pages.get(self.selected) == Some(&index) {
            return false;
        }
        self.selected = index;
        true
    }

    /// Show the next tab's page, wrapping. Returns the new index when it changed.
    pub fn next(&mut self) -> Option<usize> {
        let n = self.tabs.len();
        (n > 1)
            .then(|| (self.selected + 1) % n)
            .filter(|i| self.select(*i))
    }

    /// Show the previous tab's page, wrapping. Returns the new index when it changed.
    pub fn previous(&mut self) -> Option<usize> {
        let n = self.tabs.len();
        (n > 1)
            .then(|| (self.selected + n - 1) % n)
            .filter(|i| self.select(*i))
    }

    #[must_use]
    pub fn is_folded(&self) -> bool {
        self.folded
    }

    /// Fold the page away or bring it back; it eases over [`fold_time`](Self::fold_time).
    pub fn set_folded(&mut self, folded: bool) {
        self.folded = folded;
    }

    /// How far the page is folded away right now, 0 showing to 1 gone.
    #[must_use]
    pub fn fold_amount(&self) -> f32 {
        smoothstep(self.fold)
    }

    fn hint_width(&self, font: &Font, hint: &str) -> f32 {
        if hint.is_empty() {
            0.0
        } else {
            font.measure(hint, self.px()).x + 16.0
        }
    }
    fn px(&self) -> f32 {
        if self.text_scale > 0.0 {
            text_px(self.text_scale)
        } else {
            TEXT_PX * self.skin_text
        }
    }

    /// How tall the header is for `font`.
    #[must_use]
    pub fn header_height_for(&self, font: &Font) -> f32 {
        let height = if self.header_height > 0.0 {
            self.header_height
        } else {
            (font.line_height(self.px()) * Self::HEADER_LINES).round()
        };
        self.header_cache.set(height);
        height
    }

    /// Room the header takes from the top: set `Style::padding.top` to it.
    #[must_use]
    pub fn content_insets(&self, font: &Font) -> Insets {
        Insets::new(0.0, self.header_height_for(font), 0.0, 0.0)
    }

    /// Where the header is within `bounds`.
    #[must_use]
    pub fn header_bounds(&self, font: &Font, bounds: Rect) -> Rect {
        Rect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            self.header_height_for(font).min(bounds.height.max(0.0)),
        )
    }

    /// Where a tab's title box is within `bounds`; empty for an index it hasn't got.
    #[must_use]
    pub fn tab_bounds(&self, font: &Font, bounds: Rect, index: usize) -> Rect {
        if index >= self.tabs.len() {
            return Rect::ZERO;
        }
        let header = self.header_bounds(font, bounds);
        let px = self.px();
        let locale = crate::localization::current();
        let widths: Vec<f32> = self
            .tabs
            .iter()
            .map(|t| font.measure(locale.resolve_text(t), px).x + self.tab_padding * 2.0)
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + self.spacing * (widths.len() - 1) as f32;
        let left = self.hint_width(font, locale.resolve_text(&self.prev_hint));
        let right = self.hint_width(font, locale.resolve_text(&self.next_hint));
        let free = (header.width - left - right - total).max(0.0);
        let start = header.x + left + free * self.header_align.factor().x;
        let before: f32 = widths[..index].iter().sum::<f32>() + self.spacing * index as f32;
        Rect::new(start + before, header.y, widths[index], header.height)
    }

    /// The tab a point is on, if any. A tab's box includes half the spacing on each side.
    #[must_use]
    pub fn tab_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<usize> {
        (0..self.tabs.len()).find(|i| {
            let r = self.tab_bounds(font, bounds, *i);
            let grown = Rect::new(
                r.x - self.spacing * 0.5,
                r.y,
                r.width + self.spacing,
                r.height,
            );
            grown.contains(point)
        })
    }

    fn emit_select(&mut self, ctx: &mut EventCtx, index: Option<usize>) {
        if let Some(index) = index {
            ctx.emit(Action::Selected(index));
            ctx.redraw();
        }
    }
}

impl Widget for TabPanel {
    fn theme_changed(&mut self, theme: &Theme) {
        self.skin_text = theme.text_ratio(TEXT_PX, crate::theme::TextRole::Body);
    }

    fn clips_children(&self) -> bool {
        self.fold > 0.0
    }

    fn shows_children(&self) -> bool {
        self.fold < 1.0
    }

    /// Only the page of the selected tab shows (the first children are the pages, one per
    /// tab); a child past the pages is not one and always shows.
    fn child_shown(&self, index: usize) -> bool {
        index >= self.tabs.len() || index == self.selected
    }

    fn child_insets(&self) -> Insets {
        Insets::new(0.0, self.header_cache.get(), 0.0, 0.0)
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (bounds.contains(point) && point.y - bounds.y < self.header_cache.get())
            .then_some(Cursor::Pointer)
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let px = self.px();
        let locale = crate::localization::current();
        let titles: f32 = self
            .tabs
            .iter()
            .map(|t| font.measure(locale.resolve_text(t), px).x + self.tab_padding * 2.0)
            .sum();
        let gaps = self.spacing * self.tabs.len().saturating_sub(1) as f32;
        Vec2::new(
            titles
                + gaps
                + self.hint_width(font, locale.resolve_text(&self.prev_hint))
                + self.hint_width(font, locale.resolve_text(&self.next_hint)),
            self.header_height_for(font),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let theme = *ctx.theme;
        let header = self.header_bounds(ctx.font, ctx.bounds);
        if header.is_empty() {
            return;
        }
        // The rule under the header; the selected tab's underline sits on it.
        ctx.canvas.fill_rect(
            Rect::new(header.x, header.bottom() - 1.0, header.width, 1.0),
            theme.border,
        );
        let px = self.px();
        let active = self.color.unwrap_or(theme.text);
        let inactive = self
            .inactive_color
            .unwrap_or_else(|| theme.readable_muted());
        let accent = self.accent.unwrap_or(theme.accent);
        let locale = crate::localization::current();
        for (hint, right) in [
            (locale.resolve_text(&self.prev_hint), false),
            (locale.resolve_text(&self.next_hint), true),
        ] {
            if hint.is_empty() {
                continue;
            }
            let width = self.hint_width(ctx.font, hint);
            let x = if right {
                header.right() - width
            } else {
                header.x
            };
            paint_text(
                ctx.canvas,
                ctx.font,
                hint,
                Rect::new(x, header.y, width, header.height),
                px,
                inactive,
                HAlign::Center,
            );
        }
        for (i, title) in self.tabs.iter().enumerate() {
            let area = self
                .drag
                .display(i, self.tab_bounds(ctx.font, ctx.bounds, i));
            let selected = i == self.selected;
            let hovered = ctx.hovered && self.hover == Some(i);
            let ink = if selected {
                active
            } else if hovered {
                active.with_alpha(inactive.a.max(0.85))
            } else {
                inactive
            };
            let ink = if ctx.enabled { ink } else { fade(ink, 0.5) };
            let state = if !ctx.enabled {
                SkinState::Disabled
            } else if selected {
                SkinState::Selected
            } else if hovered {
                SkinState::Hover
            } else {
                SkinState::Normal
            };
            let skinned = ctx.skin(
                "tab",
                state,
                area.inset(Insets::new(1.0, 2.0, 1.0, 0.0)),
                Color::WHITE,
            );
            paint_text(
                ctx.canvas,
                ctx.font,
                locale.resolve_text(title),
                area,
                px,
                ink,
                HAlign::Center,
            );
            // A tab that says which it is by colour alone also gets its underline when asked.
            if selected && (!skinned || Appearance::current().differentiate_without_color) {
                let width = area.width.max(12.0);
                let bar = Rect::new(
                    area.center().x - width * 0.5,
                    header.bottom() - Self::INDICATOR,
                    width,
                    Self::INDICATOR,
                );
                ctx.canvas.rounded_rect(bar, Self::INDICATOR * 0.5, accent);
            }
        }
        if ctx.focused {
            ctx.canvas.stroke_rect(header, 2.0, 1.0, fade(accent, 0.8));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        if self.drag.active() {
            let slots: Vec<_> = (0..self.len())
                .map(|i| self.tab_bounds(&ctx.font, ctx.bounds, i))
                .collect();
            if let Some((from, to)) = self.drag.track(event, &slots, ctx) {
                self.move_tab(from, to);
                self.pressed = None;
                return;
            }
        }
        match &event.event {
            InputEvent::Pointer(p) => {
                let tab = self.tab_at(&ctx.font, ctx.bounds, p.position);
                match p.phase {
                    Phase::Move => {
                        if tab != self.hover {
                            self.hover = tab;
                            ctx.redraw();
                        }
                    }
                    Phase::Down if is_primary_down(p.phase, p.button) => {
                        self.pressed = tab;
                        if let Some(i) = tab {
                            let rect = self.tab_bounds(&ctx.font, ctx.bounds, i);
                            self.drag.start(i, p.position, rect, ctx);
                            ctx.focus();
                            ctx.consume();
                        }
                    }
                    Phase::Up => {
                        if let Some(pressed) = self.pressed.take().filter(|t| Some(*t) == tab) {
                            if pressed == self.selected {
                                if self.fold_on_selected_tab {
                                    self.folded = !self.folded;
                                    let name = if self.folded {
                                        window_action::FOLD
                                    } else {
                                        window_action::UNFOLD
                                    };
                                    ctx.emit(Action::Custom(name.into()));
                                    ctx.redraw();
                                }
                            } else {
                                self.select(pressed);
                                self.emit_select(ctx, Some(pressed));
                                if self.folded {
                                    self.folded = false;
                                    ctx.emit(Action::Custom(window_action::UNFOLD.into()));
                                }
                            }
                            ctx.consume();
                        }
                    }
                    Phase::Cancel => self.pressed = None,
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let ctrl = event.modifiers.control;
                let changed = match key {
                    Key::Right | Key::PageDown if !matches!(key, Key::PageDown) || ctrl => {
                        self.next()
                    }
                    Key::Left | Key::PageUp if !matches!(key, Key::PageUp) || ctrl => {
                        self.previous()
                    }
                    Key::Tab if ctrl && event.modifiers.shift => self.previous(),
                    Key::Tab if ctrl => self.next(),
                    _ => return,
                };
                self.emit_select(ctx, changed);
                ctx.consume();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.drag.tick(ctx, dt);
        if !ctx.hovered && self.hover.take().is_some() {
            ctx.redraw();
        }
        let target = if self.folded { 1.0 } else { 0.0 };
        if self.fold == target {
            return;
        }
        let step = if self.fold_time > 0.0 && Appearance::motion_speed() > 0.0 {
            dt / self.fold_time
        } else {
            1.0
        };
        self.fold = if self.folded {
            (self.fold + step).min(1.0)
        } else {
            (self.fold - step).max(0.0)
        };
        ctx.redraw();
    }
}

/// The pages of the [`TabPanel`] `tabs` in `ui` (its first children, one per tab, in order)
/// and the index of the one that shows. `None` when `tabs` isn't a tab panel. A host hides
/// every page but the selected one with [`Ui::set_visible`]; see [`sync_tab_pages`].
#[must_use]
pub fn tab_pages(ui: &Ui, tabs: WidgetId) -> Option<(Vec<WidgetId>, usize)> {
    let panel = crate::layout_script::read::<TabPanel>(ui, tabs)?;
    let count = panel.len();
    let pages = ui
        .children(tabs)
        .map(|c| c.iter().copied().take(count).collect())
        .unwrap_or_default();
    Some((
        pages,
        panel
            .page_order()
            .get(panel.selected())
            .copied()
            .unwrap_or(0),
    ))
}

/// The tab panel `id` is, whether the layout made it bare, styled or in a skin's surface.
fn tab_panel_mut(ui: &mut Ui, id: WidgetId) -> Option<&mut TabPanel> {
    use crate::layout_script::LayoutStyled;
    use crate::skin::SkinnedSurface;
    if ui.get::<TabPanel>(id).is_some() {
        return ui.get_mut::<TabPanel>(id);
    }
    if ui.get::<LayoutStyled<TabPanel>>(id).is_some() {
        return ui
            .get_mut::<LayoutStyled<TabPanel>>(id)
            .map(|s| &mut s.inner);
    }
    ui.get_mut::<SkinnedSurface<TabPanel>>(id)
        .map(|s| &mut s.inner)
}

/// Makes a page of the tab panel `tabs` out of its [`template`](TabPanel::template) at the end,
/// with a tab called `title`, and hands back the layout that was made so the program can fill
/// it in. The page is shown when it is the selected one and hidden otherwise.
///
/// `template_source` is the template's own source: the caller reads the file the template names
/// (from its embedded assets, a [`ContentSource`](crate::layout_script) or wherever it keeps
/// them), nothing is read here. `resolver` answers the includes the template makes. `layout`
/// is the layout the panel is in.
///
/// # Errors
/// When `tabs` isn't a tab panel, the panel has no template, the template fails to load (nothing
/// is left behind), or it makes anything but exactly one page.
pub fn add_tab_page(
    ui: &mut Ui,
    tabs: WidgetId,
    layout: &crate::layout_script::UiLayout,
    template_source: &str,
    resolver: Option<&mut crate::layout_script::IncludeResolver<'_>>,
    title: &str,
) -> Result<crate::layout_script::UiLayout, String> {
    let panel = tab_panel_mut(ui, tabs).ok_or("add_tab_page needs a tab panel")?;
    if panel.template.is_empty() {
        return Err(
            "A tab panel has pages added to it but doesn't say what from, it needs a template."
                .into(),
        );
    }
    let before = ui.children(tabs).map_or(0, <[WidgetId]>::len);
    let page = layout.instantiate(ui, template_source, Some(tabs), resolver)?;
    let after = ui.children(tabs).map_or(0, <[WidgetId]>::len);
    if page.roots.len() != 1 || after != before + 1 {
        for root in page.roots.iter().rev() {
            ui.remove(*root);
        }
        return Err(format!(
            "A tab page's template makes one page, this one made {}.",
            page.roots.len()
        ));
    }
    if let Some(panel) = tab_panel_mut(ui, tabs) {
        panel.name_unnamed_pages(before);
        panel.add_tab(title);
    }
    sync_tab_pages(ui, tabs);
    Ok(page)
}

/// Shows the selected page of the [`TabPanel`] `tabs` and hides the others, through
/// [`Ui::set_visible`]. Returns how many pages changed. A page a program hid itself stays
/// hidden when it is selected; use a [`UiModule`](crate::compositor::UiModule) when pages
/// also sit on layers, since it tells the two apart.
pub fn sync_tab_pages(ui: &mut Ui, tabs: WidgetId) -> usize {
    let Some((pages, selected)) = tab_pages(ui, tabs) else {
        return 0;
    };
    let mut changed = 0;
    for (i, page) in pages.into_iter().enumerate() {
        let show = i == selected;
        if ui.is_visible(page) != show {
            ui.set_visible(page, show);
            changed += 1;
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// ScrollPanel
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct BarDrag {
    /// Where on the thumb it was taken hold of, down from its top.
    grab: f32,
}

/// A finger or pen resting on the content, which turns into a scroll once it has moved far
/// enough not to be a tap.
#[derive(Clone, Copy, Debug)]
struct TouchScroll {
    id: u64,
    start_y: f32,
    last_y: f32,
    last_time: f64,
    /// How fast the content is moving with the finger, in pixels a second (down the content
    /// positive).
    velocity: f32,
    dragging: bool,
}

/// A window onto something taller than itself. The host lays its children out at their full
/// height from the top, tells the panel how tall they came to
/// ([`set_content_height`](Self::set_content_height)), moves them up by
/// [`offset`](Self::offset) and cuts them off at the panel's bounds. The panel owns the
/// scrolling: the wheel (notches ease, trackpads move by the pixel), the draggable overlay
/// bar along the right that fades in while scrolling or hovered without reserving layout
/// width, and the programmatic `scroll_*` calls. Every change of offset emits [`Action::Changed`].
///
/// It has to be given a height; a scroll panel as tall as its content has nothing to scroll.
#[derive(Clone, Debug)]
pub struct ScrollPanel {
    /// Permit aggregate label selection via Ui::select_all_text.
    pub selectable_text: bool,
    /// A backdrop behind the lot.
    pub backdrop: Panel,
    /// Room round the viewport the content scrolls in.
    pub padding: Insets,
    /// How far one notch of the wheel moves the content.
    pub wheel_step: f32,
    /// How thick the overlay bar is at rest.
    pub bar_width: f32,
    /// Extra hit-test margin to the left of the bar, and how much it grows under the pointer.
    pub bar_gap: f32,
    /// Whether a panel scrolled to its end stays there as its content grows (a log).
    pub stick_to_end: bool,
    /// How far in from the top and bottom edge the content fades out while there is more of it
    /// past that edge, in pixels. Zero is a hard edge. See [`ScrollPanel::fade_extent`].
    pub fade: f32,
    offset: f32,
    /// An offset that was asked for before the content was tall enough to reach it, kept so the
    /// layout that measures the content can still honour it.
    held: Option<f32>,
    /// How many more layouts the held offset is kept for.
    held_layouts: u8,
    /// Scroll to the end once the next layout has measured the content.
    pending_end: bool,
    /// A span to bring into view (top, bottom, smooth) once the viewport is known.
    pending_view: Option<(f32, f32, bool)>,
    ease: ScrollEase,
    touch: Option<TouchScroll>,
    /// Content speed left after a finger let go, pixels a second, decaying.
    glide: f32,
    /// Whether fingers are on a trackpad right now (its scroll phase says so).
    finger: bool,
    /// Seconds since the trackpad last said so, after which the fingers count as lifted.
    idle: f32,
    /// Seconds since the last scroll activity, for the `1.2s` auto-hide delay.
    quiet_for: f32,
    /// Whether the trackpad's own momentum is running.
    momentum: bool,
    last_scroll: f64,
    content_height: f32,
    viewport_height: f32,
    laid_max: f32,
    scrolls: u32,
    bar_alpha: f32,
    lit: f32,
    over_bar: bool,
    drag: Option<BarDrag>,
}

impl Default for ScrollPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollPanel {
    const MIN_THUMB: f32 = 24.0;
    /// How far a finger has to move before it scrolls instead of tapping.
    const TOUCH_SLOP: f32 = 8.0;
    /// How fast a finger's glide dies away, per second.
    const GLIDE_DECAY: f32 = 3.2;
    /// Slower than this a glide stops, pixels a second.
    const GLIDE_STOP: f32 = 12.0;
    /// A finger that lifts slower than this does not glide, pixels a second.
    const GLIDE_START: f32 = 80.0;
    /// The fastest a glide starts, pixels a second.
    const GLIDE_MAX: f32 = 8000.0;
    const SHOW_RATE: f32 = 12.0;
    const HIDE_RATE: f32 = 3.0;
    /// Delay after the last scroll before the overlay thumb starts fading out, in seconds.
    const HIDE_DELAY: f32 = 1.2;
    /// How many layouts an offset that the content was too short for is kept through.
    const HELD_LAYOUTS: u8 = 2;
    /// How far in the content fades by default, in pixels.
    pub const DEFAULT_FADE: f32 = 18.0;
    /// The most of the viewport's height a fade may take at one edge.
    const MAX_FADE_SHARE: f32 = 0.25;

    #[must_use]
    pub fn new() -> Self {
        Self {
            backdrop: Panel::new(),
            padding: Insets::ZERO,
            wheel_step: 3.0 * 24.0,
            selectable_text: false,
            bar_width: 6.0,
            bar_gap: 6.0,
            stick_to_end: false,
            fade: Self::DEFAULT_FADE,
            offset: 0.0,
            held: None,
            held_layouts: 0,
            pending_end: false,
            pending_view: None,
            ease: ScrollEase::new(),
            touch: None,
            glide: 0.0,
            finger: false,
            idle: 0.0,
            quiet_for: Self::HIDE_DELAY,
            momentum: false,
            last_scroll: 0.0,
            content_height: 0.0,
            viewport_height: 0.0,
            laid_max: 0.0,
            scrolls: 0,
            bar_alpha: 0.0,
            lit: 0.0,
            over_bar: false,
            drag: None,
        }
    }

    #[must_use]
    pub fn with_padding(mut self, padding: Insets) -> Self {
        self.padding = padding;
        self
    }

    /// Sets how far the content fades in from the top and bottom edge, see [`fade`](Self::fade).
    #[must_use]
    pub fn with_fade(mut self, fade: f32) -> Self {
        self.set_fade(fade);
        self
    }

    /// How far the content fades in from an edge that has more content past it, in pixels.
    #[must_use]
    pub fn fade(&self) -> f32 {
        self.fade
    }

    /// Sets the fade distance. Zero, a negative or a non-finite value gives a hard edge.
    pub fn set_fade(&mut self, fade: f32) {
        self.fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
    }

    /// How deep the fade is at the top and bottom edge right now: the fade distance, held to a
    /// quarter of the viewport, and no deeper than the content that is past that edge (so it
    /// grows in as the content is scrolled off the end and is gone at the end itself).
    #[must_use]
    pub fn fade_extent(&self) -> (f32, f32) {
        let limit = self.fade.min(self.viewport_height * Self::MAX_FADE_SHARE);
        if limit <= 0.0 || self.max_offset() <= 0.0 {
            return (0.0, 0.0);
        }
        let max = self.max_offset();
        let at = self.offset.clamp(0.0, max);
        (limit.min(at), limit.min(max - at))
    }

    /// The offset that was asked for before the content was long enough to reach it, while it
    /// is still being kept for the layouts to come.
    #[must_use]
    pub fn held_offset(&self) -> Option<f32> {
        self.held
    }

    /// Whether something was asked of the scroll position that waits for the content to be
    /// measured (an offset past the end, a scroll to the end or a span to bring into view).
    #[must_use]
    pub fn has_pending_scroll(&self) -> bool {
        self.held.is_some() || self.pending_end || self.pending_view.is_some()
    }

    /// How far down the content is scrolled, 0 being the top.
    #[must_use]
    pub fn offset(&self) -> f32 {
        self.offset
    }

    /// Where it is scrolled to or easing to.
    #[must_use]
    pub fn offset_goal(&self) -> f32 {
        self.ease.goal.unwrap_or(self.offset)
    }

    /// How many times somebody has scrolled it themselves, the wheel or its bar.
    #[must_use]
    pub fn scrolls(&self) -> u32 {
        self.scrolls
    }

    /// Whether it is still moving (easing to a place, gliding after a finger, springing back
    /// from an end, or under a finger) and wants frames.
    #[must_use]
    pub fn is_scrolling(&self) -> bool {
        self.ease.goal.is_some()
            || self.ease.coasting()
            || self.glide != 0.0
            || self.ease.over.active()
            || self.touch.is_some_and(|t| t.dragging)
    }

    /// How far past an end the content is pulled right now, in pixels (past the bottom
    /// positive, past the top negative); zero at rest.
    #[must_use]
    pub fn overscroll(&self) -> f32 {
        self.ease.over.stretch
    }

    /// Whether the thumb is being dragged right now.
    #[must_use]
    pub fn is_dragging_bar(&self) -> bool {
        self.drag.is_some()
    }

    /// Scroll panels always cut their content off at their edges.
    #[must_use]
    pub fn clips_children(&self) -> bool {
        true
    }

    #[must_use]
    pub fn content_height(&self) -> f32 {
        self.content_height
    }

    /// Tell it how tall its content is, as laid out at full height. Keeps the offset inside
    /// the content, and at the end if it sticks there.
    pub fn set_content_height(&mut self, height: f32) {
        let at_end = (self.stick_to_end && self.offset >= self.laid_max - 0.5) || self.pending_end;
        self.content_height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
        let max = self.max_offset();
        self.laid_max = max;
        // A held offset is kept for the layouts that follow the request, then let go of.
        if self.held.is_some() {
            if self.held_layouts == 0 {
                self.held = None;
            } else {
                self.held_layouts -= 1;
            }
        }
        let wanted = self.held.unwrap_or(self.offset);
        let reached = if at_end { max } else { wanted.clamp(0.0, max) };
        if self.pending_end && self.content_height > 0.0 {
            self.pending_end = false;
        }
        self.offset = reached;
        self.settle_held(wanted, at_end);
        self.ease.clamp(max);
        self.apply_pending_view();
    }

    /// Keeps `wanted` for a while longer when the content was too short to reach it (it may
    /// be about to grow), and lets go of it once it has been reached.
    fn settle_held(&mut self, wanted: f32, at_end: bool) {
        if !at_end && self.offset < wanted - 0.5 {
            if self.held.is_none() {
                self.held_layouts = Self::HELD_LAYOUTS;
            }
            self.held = Some(wanted);
        } else {
            self.held = None;
        }
    }

    /// Lets go of what was asked of the position and not yet done, once somebody moved it.
    fn release_pending(&mut self) {
        self.held = None;
        self.pending_end = false;
        self.pending_view = None;
    }

    /// Brings the span asked for before the viewport was known into view, now that it is.
    fn apply_pending_view(&mut self) {
        if self.viewport_height <= 0.0 {
            return;
        }
        if let Some((top, bottom, smooth)) = self.pending_view.take() {
            self.scroll_into_view(top, bottom, smooth);
        }
    }

    /// Tell it how tall the viewport is (the widget's bounds less padding). The panel also
    /// learns it from every event and tick.
    pub fn set_viewport_height(&mut self, height: f32) {
        self.viewport_height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
        let max = self.max_offset();
        // A viewport that grows can reach an offset that an earlier, smaller one could not.
        let wanted = self.held.unwrap_or(self.offset);
        self.offset = wanted.clamp(0.0, max);
        self.settle_held(wanted, false);
        self.apply_pending_view();
    }

    /// How far down the content can go, which is what of it doesn't fit.
    #[must_use]
    pub fn max_offset(&self) -> f32 {
        (self.content_height - self.viewport_height).max(0.0)
    }

    /// Say where it is scrolled to, at once. An offset past what the content reaches yet (it
    /// has not been measured, or is still growing) is kept for the next few layouts and taken
    /// up by the first that is tall enough.
    pub fn set_offset(&mut self, offset: f32) {
        self.ease.stop();
        self.glide = 0.0;
        self.pending_end = false;
        self.pending_view = None;
        let wanted = if offset.is_nan() { 0.0 } else { offset };
        let max = self.max_offset();
        if wanted > max + 0.5 && wanted < f32::MAX {
            self.held = Some(wanted);
            self.held_layouts = Self::HELD_LAYOUTS;
        } else {
            self.held = None;
        }
        self.offset = wanted.clamp(0.0, max);
    }

    /// Ease to a place rather than jumping there. Jumps when the system asked for reduced
    /// motion.
    pub fn scroll_to(&mut self, offset: f32) {
        let max = self.max_offset();
        let goal = offset.clamp(0.0, max);
        self.glide = 0.0;
        self.pending_end = false;
        self.pending_view = None;
        if offset > max + 0.5 && offset < f32::MAX {
            // Not measured far enough to ease there yet: it is taken up, at once, once it is.
            self.set_offset(offset);
            return;
        }
        self.held = None;
        if Appearance::motion_speed() <= 0.0 {
            self.set_offset(goal);
        } else if (goal - self.offset).abs() > f32::EPSILON {
            self.ease.to(goal, max);
        } else {
            self.ease.stop();
        }
    }

    /// Scrolls all the way down, for content that grows at its end. Asked before the content
    /// has been measured it goes there as soon as the next layout has.
    pub fn scroll_to_end(&mut self) {
        self.set_offset(f32::MAX);
        self.pending_end = true;
    }

    /// Scrolls back to the top, easing there when `smooth` and motion is allowed.
    pub fn scroll_to_top(&mut self, smooth: bool) {
        self.pending_end = false;
        self.pending_view = None;
        self.held = None;
        if smooth {
            self.scroll_to(0.0);
        } else {
            self.set_offset(0.0);
        }
    }

    /// Align a target's content-relative top with the viewport, even before first layout.
    pub fn scroll_target_to_top(&mut self, top: f32, smooth: bool) {
        if smooth {
            self.scroll_to(top);
        } else {
            self.set_offset(top);
        }
    }

    /// Scrolls just far enough for the content span `top..bottom` (relative to the top of the
    /// content) to be in view. A span taller than the view shows its top.
    pub fn scroll_into_view(&mut self, top: f32, bottom: f32, smooth: bool) {
        if self.viewport_height <= 0.0 {
            // Nothing to be in view of yet: remember it and do it once the viewport is known.
            self.pending_view = Some((top, bottom, smooth));
            return;
        }
        let base = if smooth {
            self.offset_goal()
        } else {
            self.offset
        };
        let wanted = if top < base || bottom - top >= self.viewport_height {
            top
        } else if bottom > base + self.viewport_height {
            bottom - self.viewport_height
        } else {
            return;
        };
        if smooth {
            self.scroll_to(wanted);
        } else {
            self.set_offset(wanted);
        }
    }

    fn content_rect(&self, bounds: Rect) -> Rect {
        bounds.inset(self.padding)
    }

    /// How deep the top and bottom fades are over `content`, or `None` when neither shows.
    /// The depth is held to a quarter of the height the content is actually painted in.
    fn fade_edges(&self, content: Rect) -> Option<(f32, f32)> {
        if self.fade <= 0.0 || self.max_offset() <= 0.0 || content.height <= 0.0 {
            return None;
        }
        let limit = self.fade.min(content.height * Self::MAX_FADE_SHARE);
        let max = self.max_offset();
        let at = self.offset.clamp(0.0, max);
        let (top, bottom) = (limit.min(at), limit.min(max - at));
        (top >= 0.5 || bottom >= 0.5).then_some((top, bottom))
    }

    fn sync_viewport(&mut self, bounds: Rect) {
        let height = self.content_rect(bounds).height.max(0.0);
        if (height - self.viewport_height).abs() > f32::EPSILON {
            self.set_viewport_height(height);
        }
    }

    fn min_thumb(&self) -> f32 {
        Self::MIN_THUMB * self.bar_width / 6.0
    }

    fn has_bar(&self, content: Rect) -> bool {
        self.max_offset() > 0.0
            && content.height >= self.min_thumb() * 1.5
            && self.content_height > 0.0
    }

    /// The track the thumb runs along, empty while there is no bar.
    #[must_use]
    pub fn track_bounds(&self, bounds: Rect) -> Rect {
        let content = self.content_rect(bounds);
        if self.has_bar(content) {
            Rect::new(
                content.right() - self.bar_width,
                content.y,
                self.bar_width,
                content.height,
            )
        } else {
            Rect::ZERO
        }
    }

    fn thumb_len(&self, content: Rect) -> f32 {
        content.height.min(
            self.min_thumb()
                .max(content.height * content.height / self.content_height.max(1.0)),
        )
    }

    /// The thumb as it is now, empty while there is no bar.
    #[must_use]
    pub fn thumb_bounds(&self, bounds: Rect) -> Rect {
        let content = self.content_rect(bounds);
        if !self.has_bar(content) {
            return Rect::ZERO;
        }
        let len = self.thumb_len(content);
        let max = self.max_offset();
        let top =
            content.y + (content.height - len) * if max > 0.0 { self.offset / max } else { 0.0 };
        Rect::new(content.right() - self.bar_width, top, self.bar_width, len)
    }

    /// Where a press or wheel targets the bar: the bar, its forgiving margin to the left and
    /// any padding past it.
    fn grab_zone(&self, bounds: Rect) -> Rect {
        let content = self.content_rect(bounds);
        if !self.has_bar(content) {
            return Rect::ZERO;
        }
        let x = content.right() - self.bar_width - self.bar_gap;
        Rect::new(x, content.y, bounds.right() - x, content.height)
    }

    /// Scrolls by a wheel or trackpad event. Says whether it moved or stretched the content,
    /// so that a panel that has nowhere further to go leaves the event to the one around it.
    fn wheel(&mut self, scroll: &Scroll, time: f64) -> bool {
        let max = self.max_offset();
        let speed = Appearance::motion_speed();
        let dt = (time - self.last_scroll).clamp(1.0 / 240.0, 0.25) as f32;
        self.last_scroll = time;
        self.glide = 0.0;
        self.touch = None;
        self.idle = 0.0;
        let moved = match scroll.unit {
            ScrollUnit::Lines => {
                let by = -scroll.delta.y * self.wheel_step;
                let base = self.offset_goal();
                if (base + by).clamp(0.0, max) == base {
                    false
                } else if speed <= 0.0 {
                    self.ease.stop();
                    self.offset = (self.offset + by).clamp(0.0, max);
                    true
                } else {
                    self.ease.wheel(self.offset, by, max);
                    true
                }
            }
            ScrollUnit::Pixels | ScrollUnit::Pages => {
                // A trackpad moves it by the pixel, the way a finger's drag does, and stretches
                // it past the ends while the fingers are on it.
                let page = scroll.unit == ScrollUnit::Pages;
                let pixels = if page {
                    scroll.delta.y * self.viewport_height
                } else {
                    scroll.delta.y
                };
                self.finger = scroll.phase == ScrollPhase::Touching;
                self.momentum = scroll.phase == ScrollPhase::Momentum;
                let (finger, momentum) = (self.finger, self.momentum);
                let extent = self.viewport_height;
                self.ease.precise(
                    &mut self.offset,
                    -pixels,
                    max,
                    extent,
                    speed,
                    finger,
                    momentum,
                    dt,
                    page,
                )
            }
        };
        if moved {
            self.scrolls += 1;
            self.bar_alpha = 1.0;
            self.quiet_for = 0.0;
        }
        moved
    }

    /// The finger or pen at `position` moved, or lifted: scrolls with it.
    fn touch_move(&mut self, id: u64, position: Vec2, time: f64, ctx: &mut EventCtx) {
        let Some(mut touch) = self.touch.filter(|t| t.id == id) else {
            return;
        };
        let max = self.max_offset();
        if !touch.dragging {
            if (position.y - touch.start_y).abs() < Self::TOUCH_SLOP {
                return;
            }
            touch.dragging = true;
            self.ease.stop();
            self.glide = 0.0;
            self.scrolls += 1;
            self.bar_alpha = 1.0;
            ctx.capture();
        }
        let dy = position.y - touch.last_y;
        let dt = (time - touch.last_time).max(1.0 / 240.0) as f32;
        let speed = Appearance::motion_speed();
        let extent = self.viewport_height;
        self.ease.precise(
            &mut self.offset,
            -dy,
            max,
            extent,
            speed,
            true,
            false,
            dt,
            false,
        );
        let instant = -dy / dt;
        touch.velocity = if touch.velocity == 0.0 {
            instant
        } else {
            touch.velocity * 0.4 + instant * 0.6
        };
        touch.last_y = position.y;
        touch.last_time = time;
        self.touch = Some(touch);
        ctx.consume();
        ctx.redraw();
    }

    fn touch_end(&mut self, id: u64, time: f64, lifted: bool, ctx: &mut EventCtx) {
        let Some(touch) = self.touch.filter(|t| t.id == id) else {
            return;
        };
        self.touch = None;
        if !touch.dragging {
            return;
        }
        ctx.release();
        ctx.consume();
        // A finger that stopped before it lifted leaves the content where it is.
        let moving = time - touch.last_time < 0.1;
        if lifted
            && moving
            && Appearance::motion_speed() > 0.0
            && touch.velocity.abs() >= Self::GLIDE_START
        {
            self.glide = touch.velocity.clamp(-Self::GLIDE_MAX, Self::GLIDE_MAX);
        }
        ctx.redraw();
    }

    fn drag_to(&mut self, bounds: Rect, y: f32, grab: f32) {
        let content = self.content_rect(bounds);
        let len = self.thumb_len(content);
        let travel = content.height - len;
        if travel > 0.0 {
            self.ease.stop();
            self.glide = 0.0;
            self.offset =
                ((y - grab - content.y) / travel * self.max_offset()).clamp(0.0, self.max_offset());
            self.scrolls += 1;
        }
    }
}

// The UI owns the descendant tree. Read current label runs instead of storing
// copies of text or widget pointers across layout and localization changes.
impl Ui {
    fn scroll_labels(&self, root: WidgetId) -> Vec<WidgetId> {
        use crate::controls::{Button, Label, TextBox};
        use crate::layout_script::read;
        fn collect(ui: &Ui, parent: WidgetId, out: &mut Vec<WidgetId>) {
            for &id in ui.children(parent).unwrap_or_default() {
                if !ui.is_shown(id) {
                    continue;
                }
                if let Some(label) = read::<Label>(ui, id) {
                    if label.plain_text_len() != 0 {
                        out.push(id);
                    }
                    continue;
                }
                if read::<Button>(ui, id).is_some()
                    || read::<TextBox>(ui, id).is_some()
                    || read::<crate::editor::CodeEditor>(ui, id).is_some()
                    || read::<crate::lists::TableView>(ui, id).is_some()
                    || read::<crate::choices::Table<Vec<String>>>(ui, id).is_some()
                    || read::<ScrollPanel>(ui, id).is_some()
                {
                    continue;
                }
                collect(ui, id, out);
            }
        }
        let mut labels = Vec::new();
        if read::<ScrollPanel>(self, root).is_some_and(|panel| panel.selectable_text) {
            collect(self, root, &mut labels);
        }
        labels
    }

    fn change_scroll_selection(&mut self, root: WidgetId, select: bool) {
        use crate::{controls::Label, layout_script::LayoutStyled, skin::SkinnedSurface};
        let _locale = self.sync_locale();
        let labels = self.scroll_labels(root);
        for &id in &labels {
            let label = if self.get::<Label>(id).is_some() {
                self.get_mut::<Label>(id)
            } else if self.get::<SkinnedSurface<Label>>(id).is_some() {
                self.get_mut::<SkinnedSurface<Label>>(id)
                    .map(SkinnedSurface::inner_mut)
            } else {
                self.get_mut::<LayoutStyled<Label>>(id)
                    .map(LayoutStyled::inner_mut)
            };
            if let Some(label) = label {
                if select {
                    label.select_all();
                } else {
                    label.clear_selection();
                }
            }
        }
        if !labels.is_empty() {
            self.invalidate();
        }
    }

    pub fn select_all_text(&mut self, panel: WidgetId) {
        self.change_scroll_selection(panel, true);
    }

    pub fn clear_text_selection(&mut self, panel: WidgetId) {
        self.change_scroll_selection(panel, false);
    }

    pub fn has_text_selection(&self, panel: WidgetId) -> bool {
        self.with_locale(|| {
            self.scroll_labels(panel).into_iter().any(|id| {
                crate::layout_script::read::<crate::controls::Label>(self, id)
                    .is_some_and(|label| label.selection().is_some())
            })
        })
    }

    pub fn scroll_selected_text(&self, panel: WidgetId) -> String {
        self.with_locale(|| {
            let mut text = String::new();
            let mut previous: Option<f32> = None;
            for id in self.scroll_labels(panel) {
                let Some(label) = crate::layout_script::read::<crate::controls::Label>(self, id)
                else {
                    continue;
                };
                let selected = label.selected_text();
                if selected.is_empty() {
                    continue;
                }
                let y = self.bounds(id).map(|bounds| bounds.y);
                if !text.is_empty() {
                    let same_row = previous.zip(y).is_some_and(|(a, b)| (a - b).abs() < 4.);
                    text.push(if same_row { '\t' } else { '\n' });
                }
                text.push_str(&selected);
                previous = y;
            }
            text
        })
    }
}

impl Widget for ScrollPanel {
    fn clips_children(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let content = self.content_rect(bounds);
        (
            false,
            content.contains(point) && self.content_height > content.height,
        )
    }

    fn autoscroll_at(&mut self, bounds: Rect, _anchor: Vec2, delta_px: Vec2) -> bool {
        self.sync_viewport(bounds);
        let before = self.offset;
        self.set_offset((before + delta_px.y).clamp(0.0, self.max_offset()));
        if self.offset != before {
            self.quiet_for = 0.0;
        }
        self.offset != before
    }

    fn child_offset(&self) -> Vec2 {
        // Pulled past an end the content stretches away from it, then springs back.
        Vec2::new(0.0, -(self.offset + self.ease.over.stretch))
    }

    fn child_insets(&self) -> Insets {
        self.padding
    }

    fn set_content_size(&mut self, size: Vec2) {
        self.set_content_height(size.y);
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        // As wide as the widest child (the layout's business); the height is whoever uses it to say.
        self.padding.size()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.backdrop.paint_surface(ctx);
    }

    fn glass(&self) -> Option<GlassParams> {
        Widget::glass(&self.backdrop)
    }

    fn popup_overlay(&self) -> bool {
        false
    }
    fn overlay_hit_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
        let track = self.track_bounds(bounds);
        (track.width > 0.).then_some(track)
    }
    fn reveal_descendant(&mut self, bounds: Rect, target: Rect) -> bool {
        self.sync_viewport(bounds);
        let top = target.y - self.content_rect(bounds).y - self.child_offset().y;
        let before = self.offset;
        self.scroll_into_view(top, top + target.height, false);
        before != self.offset
    }
    fn overlay_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
        self.has_bar(self.content_rect(bounds)).then_some(bounds)
    }

    /// How deep the content fades at the top and bottom of the clipped viewport `content`:
    /// the host scopes the children with a vertical alpha fade of these lengths, so the
    /// content dissolves into whatever is behind the panel, as C# `PushFade` does.
    fn child_fade(&self, content: Rect) -> Option<(f32, f32)> {
        self.fade_edges(content)
    }

    /// The overlay bar, painted over the content. Track and thumb quads are emitted while a
    /// bar exists, with alpha 0 when hidden, so the draw-list quad count never shifts.
    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let content = self.content_rect(ctx.bounds);
        if !self.has_bar(content) {
            return;
        }
        let lit = self.lit;
        let visibility = (self.bar_alpha.max(lit)).clamp(0.0, 1.0);
        // 6px thumb at rest, expanding smoothly to 10px on hover.
        let width = self.bar_width + (10.0 - self.bar_width).max(self.bar_gap * 0.5) * lit;
        let thumb = self.thumb_bounds(ctx.bounds);
        let x = content.right() - width;
        let ink = ctx.theme.text;
        let dim = if ctx.enabled { 1.0 } else { 0.5 };
        let track = Rect::new(x, content.y, width, content.height);
        let grip = Rect::new(x, thumb.y, width, thumb.height);
        // A skin's track and thumb are drawn while the bar shows; the plain bar always
        // emits its quads, see-through when hidden, so the draw-list never shifts.
        let (mut skinned_track, mut skinned_thumb) = (false, false);
        if visibility > 0.01 {
            let tint = Color::WHITE.with_alpha(visibility * dim);
            let state = if self.drag.is_some() {
                SkinState::Pressed
            } else if lit > 0.5 {
                SkinState::Hover
            } else {
                SkinState::Normal
            };
            // The skin's ramps run along the bar's thickness, left to right, as C# `UIScrollBar.Paint`
            skinned_track = crate::skin::paint_style(
                ctx,
                "scroll_track",
                SkinState::Normal.surface_state(),
                track,
                tint,
                None,
                true,
            ) || ctx.skin("scroll_track", SkinState::Normal, track, tint);
            skinned_thumb = crate::skin::paint_style(
                ctx,
                "scroll_thumb",
                state.surface_state(),
                grip,
                tint,
                None,
                true,
            ) || ctx.skin("scroll_thumb", state, grip, tint);
        }
        // The thumb of a skin that styles the bar has three grip lines when it is long and thick enough
        if skinned_track && skinned_thumb && grip.height >= 20.0 && width >= 6.0 {
            let shadow = Color::rgba(0.32, 0.42, 0.53, visibility * dim * 0.55);
            let light = Color::rgba(1.0, 1.0, 1.0, visibility * dim * 0.85);
            let centre = grip.center();
            let size = Vec2::new((width - 4.0).max(2.0), 1.0);
            for line in -1..=1 {
                let at = centre + Vec2::new(0.0, line as f32 * 3.0);
                ctx.canvas.fill_rect(
                    Rect::new(at.x - size.x * 0.5, at.y - 0.5, size.x, size.y),
                    shadow,
                );
                ctx.canvas.fill_rect(
                    Rect::new(at.x - size.x * 0.5, at.y - 1.5, size.x, size.y),
                    light,
                );
            }
        }
        if !skinned_track {
            ctx.canvas
                .rounded_rect(track, 3.0, fade(ink, 0.04 * visibility * lit * dim));
        }
        if !skinned_thumb {
            let base_alpha = 0.18 + (0.30 - 0.18) * lit;
            let more = if self.drag.is_some() { 0.12 } else { 0.0 };
            let alpha = (base_alpha + more) * visibility * dim;
            let r = (width * 0.5).min(3.0 + 2.0 * lit);
            ctx.canvas.rounded_rect(grip, r, fade(ink, alpha));
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (self.drag.is_none() && self.touch.is_none() && self.grab_zone(bounds).contains(point))
            .then_some(Cursor::Default)
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        self.sync_viewport(ctx.bounds);
        let before = self.offset;
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Move => {
                    let over = self.grab_zone(ctx.bounds).contains(p.position);
                    if over != self.over_bar {
                        self.over_bar = over;
                        ctx.redraw();
                    }
                    if let Some(BarDrag { grab }) = self.drag {
                        self.drag_to(ctx.bounds, p.position.y, grab);
                    }
                    if p.kind != PointerKind::Mouse {
                        self.touch_move(p.id, p.position, event.time, ctx);
                    }
                }
                Phase::Down if is_primary_down(p.phase, p.button) => {
                    if self.grab_zone(ctx.bounds).contains(p.position) {
                        // Taken by the thumb it keeps where it was taken; anywhere else on the
                        // track the thumb jumps there, its middle under the pointer.
                        let thumb = self.thumb_bounds(ctx.bounds);
                        let grab = if thumb.y <= p.position.y && p.position.y <= thumb.bottom() {
                            p.position.y - thumb.y
                        } else {
                            thumb.height * 0.5
                        };
                        self.drag = Some(BarDrag { grab });
                        self.drag_to(ctx.bounds, p.position.y, grab);
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    } else if p.kind != PointerKind::Mouse
                        && self.max_offset() > 0.0
                        && self.content_rect(ctx.bounds).contains(p.position)
                    {
                        // A finger on the content stops what was gliding and waits to see
                        // whether it is a tap (left to whatever is under it) or a drag.
                        self.ease.stop();
                        self.glide = 0.0;
                        self.touch = Some(TouchScroll {
                            id: p.id,
                            start_y: p.position.y,
                            last_y: p.position.y,
                            last_time: event.time,
                            velocity: 0.0,
                            dragging: false,
                        });
                    }
                }
                Phase::Up | Phase::Cancel => {
                    if self.drag.take().is_some() {
                        ctx.release();
                        ctx.redraw();
                    }
                    self.touch_end(p.id, event.time, p.phase == Phase::Up, ctx);
                }
                _ => {}
            },
            InputEvent::Scroll(scroll) => {
                if self.max_offset() > 0.0
                    && ctx.bounds.contains(event.mouse)
                    && self.wheel(scroll, event.time)
                {
                    ctx.consume();
                    ctx.redraw();
                    if self.ease.goal.is_some() || self.ease.coasting() {
                        ctx.request_smooth();
                    }
                }
            }
            _ => {}
        }
        if self.offset != before {
            self.release_pending();
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.sync_viewport(ctx.bounds);
        let before = self.offset;
        let stretch_before = self.ease.over.stretch;
        let max = self.max_offset();
        let dt = dt.max(0.0);
        let speed = Appearance::motion_speed();
        if !ctx.enabled {
            // Disabled mid-gesture: let go of what was held.
            let dragging_bar = self.drag.take().is_some();
            let dragging_touch = self.touch.take().is_some_and(|t| t.dragging);
            if dragging_bar || dragging_touch {
                ctx.release();
            }
            self.glide = 0.0;
            self.finger = false;
        }
        self.ease.clamp(max);
        if self.finger {
            // A trackpad that went quiet without saying the fingers lifted.
            self.idle += dt;
            if self.idle > 0.3 {
                self.finger = false;
            }
        }
        if speed <= 0.0 {
            // Reduced motion: places are reached at once, nothing glides or springs.
            self.offset = self.ease.step(self.offset, dt, speed).clamp(0.0, max);
            self.glide = 0.0;
            self.ease.stop();
        } else {
            self.offset = self.ease.step(self.offset, dt, speed).clamp(0.0, max);
            if self.glide != 0.0 {
                // A finger's glide: the content coasts on, slowing, until it stops or meets
                // an end and bounces off it.
                let by = self.glide * dt;
                let extent = self.viewport_height;
                self.ease.precise(
                    &mut self.offset,
                    by,
                    max,
                    extent,
                    speed,
                    false,
                    true,
                    dt,
                    false,
                );
                self.glide *= (-Self::GLIDE_DECAY * dt).exp();
                let at_end = (self.offset <= 0.0 && self.glide < 0.0)
                    || (self.offset >= max && self.glide > 0.0);
                if at_end || self.glide.abs() < Self::GLIDE_STOP {
                    self.glide = 0.0;
                }
            }
            let held = self.finger || self.touch.is_some_and(|t| t.dragging);
            let gliding = self.glide != 0.0 || self.momentum;
            self.ease.over.step(dt, speed, held, gliding);
        }
        if !self.finger {
            self.momentum = false;
        }
        let _ = self.ease.take_needs_frame();
        if self.ease.needs_frame() || self.glide != 0.0 {
            ctx.request_smooth();
        }

        // The bar shows while scrolling, dragged or under the pointer and fades out after.
        let content = self.content_rect(ctx.bounds);
        let has_bar = self.has_bar(content);
        let keep_lit = has_bar && (self.drag.is_some() || (ctx.hovered && self.over_bar));
        if !ctx.hovered {
            self.over_bar = false;
        }
        let want_lit = if keep_lit { 1.0 } else { 0.0 };
        let rate = if keep_lit {
            Self::SHOW_RATE
        } else {
            Self::HIDE_RATE
        };
        let lit = self.lit + (want_lit - self.lit) * (1.0 - (-rate * dt.max(0.0)).exp());
        let lit = if (lit - want_lit).abs() < 0.01 {
            want_lit
        } else {
            lit
        };
        let moving = self.is_scrolling() || self.finger;
        if moving || keep_lit {
            self.quiet_for = 0.0;
        } else if self.bar_alpha > 0.0 {
            self.quiet_for += dt.max(0.0);
        }
        let shown = if moving || keep_lit || self.quiet_for < Self::HIDE_DELAY {
            1.0
        } else {
            0.0
        };
        let alpha = if shown > self.bar_alpha {
            shown
        } else {
            let a = self.bar_alpha * (-Self::HIDE_RATE * dt.max(0.0)).exp();
            if a < 0.01 { 0.0 } else { a }
        };
        let waiting =
            !moving && !keep_lit && self.bar_alpha > 0.0 && self.quiet_for < Self::HIDE_DELAY;
        let animating = lit != self.lit || alpha != self.bar_alpha || waiting;
        self.lit = lit;
        self.bar_alpha = if has_bar { alpha } else { 0.0 };
        if self.offset != before {
            self.release_pending();
            ctx.emit(Action::Changed);
        }
        if self.offset != before
            || self.ease.over.stretch != stretch_before
            || self.is_scrolling()
            || animating
        {
            ctx.redraw();
        }
    }
}

#[cfg(test)]
mod navigation_scroll {
    use super::*;
    #[test]
    fn reveal_keeps_the_row_interactive_and_the_scrollbar_separate() {
        let mut panel = ScrollPanel::new();
        let view = Rect::new(0., 0., 200., 100.);
        panel.set_viewport_height(100.);
        panel.set_content_height(400.);
        assert!(panel.reveal_descendant(view, Rect::new(0., 350., 160., 25.)));
        assert_eq!(panel.offset(), 275.);
        assert!(!panel.popup_overlay());
        assert!(
            !panel
                .overlay_hit_bounds(view, view)
                .unwrap()
                .contains(Vec2::new(50., 50.))
        );
        assert!(panel.reveal_descendant(view, Rect::new(0., -275., 160., 25.)));
        assert_eq!(panel.offset(), 0.);
    }
}

/// Action icon button hosted in the right slot of a [`PaneHeader`].
#[derive(Debug, Clone)]
pub struct PaneHeaderAction {
    pub icon: String,
    pub tooltip: String,
    pub command: u64,
}

/// The header of a sidebar is the header of every pane.
pub type SidebarHeader = PaneHeader;

/// Standard `36px` pane header: `subtitle` (`15px` semibold) title with ellipsis elision,
/// right-aligned `28×28` icon action buttons (collapsing cleanly below `220px` width),
/// and a `1px` bottom hairline.
#[derive(Debug, Clone)]
pub struct PaneHeader {
    pub title: String,
    pub actions: Vec<PaneHeaderAction>,
    hovered_action: Option<usize>,
}

impl PaneHeader {
    pub const HEIGHT: f32 = crate::theme::ThemeMetrics::PANE_HEADER_H;
    const ACTION_SIDE: f32 = 28.0;
    const ACTION_GAP: f32 = 2.0;
    const COLLAPSE_WIDTH: f32 = 220.0;

    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            actions: Vec::new(),
            hovered_action: None,
        }
    }

    #[must_use]
    pub fn with_action(
        mut self,
        icon: impl Into<String>,
        tooltip: impl Into<String>,
        command: u64,
    ) -> Self {
        self.actions.push(PaneHeaderAction {
            icon: icon.into(),
            tooltip: tooltip.into(),
            command,
        });
        self
    }

    /// The bar itself: surface, bottom hairline and the title, cut off before `right_limit`. A panel that
    /// paints and hit-tests its own buttons calls this so every sidebar header looks the same.
    /// Returns where the title ends.
    pub fn paint_bar(ctx: &mut Paint<'_>, bar: Rect, title: &str, right_limit: f32) -> f32 {
        let theme = ctx.theme;
        ctx.canvas.fill_rect(bar, theme.surface);
        ctx.canvas.fill_rect(
            Rect::new(bar.x, bar.bottom() - 1.0, bar.width, 1.0),
            theme.hairline(),
        );
        let px = theme.type_scale().subtitle.size;
        let semi = ctx.font.semibold();
        let x = bar.x + 12.0;
        let shown = fit_text(&semi, title, px, (right_limit - x).max(0.0));
        let y = (bar.y + (bar.height - semi.line_height(px)) * 0.5).round();
        ctx.canvas
            .text(&semi, &shown, Vec2::new(x, y), px, theme.text);
        x + semi.measure(&shown, px).x
    }

    fn show_actions(&self, bounds: Rect) -> bool {
        !self.actions.is_empty() && bounds.width >= Self::COLLAPSE_WIDTH
    }

    fn action_rect(&self, bounds: Rect, index: usize) -> Rect {
        let from_right = self.actions.len().saturating_sub(1 + index);
        let x = bounds.right()
            - 8.0
            - Self::ACTION_SIDE
            - from_right as f32 * (Self::ACTION_SIDE + Self::ACTION_GAP);
        Rect::new(
            x,
            bounds.y + (bounds.height - Self::ACTION_SIDE) * 0.5,
            Self::ACTION_SIDE,
            Self::ACTION_SIDE,
        )
    }

    fn action_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        if !self.show_actions(bounds) {
            return None;
        }
        (0..self.actions.len()).find(|&i| self.action_rect(bounds, i).contains(point))
    }
}

impl Widget for PaneHeader {
    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.action_at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip(&self) -> Option<&str> {
        self.hovered_action
            .and_then(|i| self.actions.get(i))
            .map(|a| a.tooltip.as_str())
            .filter(|s| !s.is_empty())
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let px = crate::theme::TypeScale::DEFAULT.subtitle.size;
        let title_w = font.semibold().measure(&self.title, px).x;
        let actions_w = if self.actions.is_empty() {
            0.0
        } else {
            self.actions.len() as f32 * (Self::ACTION_SIDE + Self::ACTION_GAP) + 8.0
        };
        let min_w = (title_w + 24.0 + actions_w).min(available.x.max(120.0));
        Vec2::new(min_w.max(available.x.max(0.0)), Self::HEIGHT)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        let theme = ctx.theme;
        let show_actions = self.show_actions(b);
        let reserved = if show_actions {
            self.actions.len() as f32 * (Self::ACTION_SIDE + Self::ACTION_GAP) + 12.0
        } else {
            12.0
        };
        Self::paint_bar(ctx, b, &self.title, b.right() - reserved);

        if show_actions {
            for (i, action) in self.actions.iter().enumerate() {
                let r = self.action_rect(b, i);
                let hovered = ctx.hovered && self.hovered_action == Some(i);
                if hovered {
                    ctx.canvas.rounded_rect(r, 6.0, theme.hover);
                }
                if let Some(ch) = crate::display::codicon_char(&action.icon) {
                    let side = 15.0;
                    let glyph = Rect::new(
                        (r.x + (r.width - side) * 0.5).round(),
                        (r.y + (r.height - side) * 0.5).round(),
                        side,
                        side,
                    );
                    crate::display::draw_codicon(
                        ctx.canvas,
                        ch,
                        glyph,
                        if hovered {
                            theme.text
                        } else {
                            theme.text_dim()
                        },
                        ctx.scale,
                    );
                }
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Pointer(p) = &event.event {
            match p.phase {
                Phase::Move => {
                    let next = self.action_at(ctx.bounds, p.position);
                    if next != self.hovered_action {
                        self.hovered_action = next;
                        ctx.redraw();
                    }
                }
                Phase::Down if p.button == MouseButton::Left => {
                    if let Some(i) = self.action_at(ctx.bounds, p.position) {
                        if let Some(action) = self.actions.get(i) {
                            ctx.emit(Action::Command(action.command));
                            ctx.consume();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Centered empty-state panel with a `32px` muted Codicon, `headline` title, `body` description,
/// and optional primary CTA button emitting `Action::Pressed`.
#[derive(Debug, Clone)]
pub struct EmptyState {
    pub icon: String,
    pub title: String,
    pub description: String,
    pub action_label: Option<String>,
    hovered_cta: bool,
}

impl EmptyState {
    #[must_use]
    pub fn new(
        icon: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            description: description.into(),
            action_label: None,
            hovered_cta: false,
        }
    }

    #[must_use]
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }

    /// Where the description breaks to fit `width`: the end of the line that starts at `from`.
    fn line_end(&self, font: &Font, from: usize, width: f32) -> usize {
        let px = crate::theme::TypeScale::DEFAULT.body.size;
        let text = &self.description;
        let mut end = from;
        for (at, _) in text[from..]
            .match_indices(' ')
            .chain([(text.len() - from, "")])
        {
            let next = from + at;
            if end > from && font.measure(&text[from..next], px).x > width {
                break;
            }
            end = next;
        }
        end
    }

    fn line_count(&self, font: &Font, width: f32) -> usize {
        let mut from = 0;
        let mut lines = 0;
        while from < self.description.len() {
            from = self.line_end(font, from, width) + 1;
            lines += 1;
        }
        lines.max(1)
    }

    /// The top of the block and the height of one description line.
    fn layout(&self, font: &Font, area: Rect) -> (f32, f32) {
        let ts = crate::theme::TypeScale::DEFAULT;
        let line = (font.line_height(ts.body.size) + 2.0).round();
        let extra = (self.line_count(font, area.width - 24.0) - 1) as f32 * line;
        let lead = if self.action_label.is_some() {
            56.0
        } else {
            40.0
        };
        (
            (area.center().y - lead - extra * 0.5)
                .max(area.y + 8.0)
                .round(),
            line,
        )
    }

    /// Where the button is when the state is painted in `area`, for a widget that hit-tests it itself.
    #[must_use]
    pub fn action_rect(&self, font: &Font, area: Rect) -> Option<Rect> {
        let label = self.action_label.as_deref()?;
        let px = crate::theme::TypeScale::DEFAULT.body_strong.size;
        let (top, line) = self.layout(font, area);
        let w = (font.semibold().measure(label, px).x + 28.0).max(96.0);
        let h = 32.0;
        let y = top + 80.0 + self.line_count(font, area.width - 24.0) as f32 * line;
        Some(Rect::new(
            (area.center().x - w * 0.5).round(),
            y.round(),
            w,
            h,
        ))
    }

    /// Paints the state in `area`, for a widget that shows it in a part of itself.
    pub fn paint_at(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        area: Rect,
        hovered: bool,
        scale: f32,
    ) {
        let ts = t.type_scale();
        let cx = area.center().x;
        let (top_y, line) = self.layout(font, area);

        if let Some(ch) = crate::display::codicon_char(&self.icon) {
            let icon_rect = Rect::new((cx - 16.0).round(), top_y, 32.0, 32.0);
            crate::display::draw_codicon(canvas, ch, icon_rect, t.text_faint(), scale);
        }
        let semi = font.semibold();
        let tw = semi.measure(&self.title, ts.headline.size).x;
        canvas.text(
            &semi,
            &self.title,
            Vec2::new((cx - tw * 0.5).round(), (top_y + 42.0).round()),
            ts.headline.size,
            t.text,
        );
        let mut from = 0;
        let mut y = top_y + 72.0;
        while from < self.description.len() {
            let end = self.line_end(font, from, area.width - 24.0);
            let shown = &self.description[from..end];
            let dw = font.measure(shown, ts.body.size).x;
            canvas.text(
                font,
                shown,
                Vec2::new((cx - dw * 0.5).round(), y.round()),
                ts.body.size,
                t.text_dim(),
            );
            from = end + 1;
            y += line;
        }
        if let Some(label) = self.action_label.as_deref()
            && let Some(rect) = self.action_rect(font, area)
        {
            crate::controls::ButtonFace::new(label, crate::controls::ButtonVariant::Primary)
                .hovered(hovered)
                .px(ts.body_strong.size)
                .paint(canvas, &semi, t, rect);
        }
    }
}

impl Widget for EmptyState {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        (self.hovered_cta && self.action_label.is_some()).then_some(Cursor::Pointer)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(200.0), available.y.max(180.0))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (area, scale, theme) = (ctx.bounds, ctx.scale, ctx.theme);
        self.paint_at(ctx.canvas, ctx.font, theme, area, self.hovered_cta, scale);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Pointer(p) = &event.event {
            let hit = self
                .action_rect(&ctx.font, ctx.bounds)
                .is_some_and(|r| r.contains(p.position));
            match p.phase {
                Phase::Move => {
                    if hit != self.hovered_cta {
                        self.hovered_cta = hit;
                        ctx.redraw();
                    }
                }
                Phase::Down if p.button == MouseButton::Left && hit => {
                    ctx.emit(Action::Pressed);
                    ctx.consume();
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod window_panel_p0_tests {
    use super::*;

    #[test]
    fn window_panel_backdrop_scrim_and_expanded_resize_hitboxes() {
        let mut wp = WindowPanel::new("Settings").with_scrim(true);
        assert!(wp.backdrop_scrim(&Theme::dark()).is_some());
        assert_eq!(wp.hit_outset(), 6.0);

        let bounds = Rect::new(100.0, 100.0, 400.0, 300.0);
        // 5px outside left edge must return ResizeHorizontal.
        assert_eq!(
            wp.cursor(bounds, Vec2::new(95.0, 250.0)),
            Some(Cursor::ResizeHorizontal)
        );
        // 5px inside left edge must return ResizeHorizontal.
        assert_eq!(
            wp.cursor(bounds, Vec2::new(105.0, 250.0)),
            Some(Cursor::ResizeHorizontal)
        );
        // 15px from corner on bottom edge must return diagonal ResizeNwSe.
        assert_eq!(
            wp.cursor(
                bounds,
                Vec2::new(bounds.right() - 15.0, bounds.bottom() + 4.0)
            ),
            Some(Cursor::ResizeNwSe)
        );
        // Top-left corner outside edge returns ResizeNwSe.
        assert_eq!(
            wp.cursor(bounds, Vec2::new(95.0, 95.0)),
            Some(Cursor::ResizeNwSe)
        );
        // Outside > 6px returns None.
        assert_eq!(wp.cursor(bounds, Vec2::new(90.0, 250.0)), None);

        // Maximized disables resize hit_outset.
        wp.set_maximized(true);
        assert_eq!(wp.hit_outset(), 0.0);
    }
}
