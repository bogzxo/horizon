//! The painter of a semantic surface (C# `UIDrawList.Surface(rect, role, host, state, ...)`): what a component says it
//! is (a card, a panel, a control, a tab, a menu, a tooltip, the status bar) and not what colour it is. The style the
//! skin authored for it in `surface_styles` comes first (the four-stop glossy ramps of a theme such as `aero_utility`),
//! the fill and the edge the theme works out for the role when it has none. Inside a surface that is painted already
//! the corner is concentric with the host's and a section that has no fill of its own (an embedded one, a pane header)
//! does not paint over a translucent host.

use horizon_core::{Color, Rect};
use horizon_graphics::draw_list::Draw2D;

use super::surfaces::{SurfaceState, SurfaceStyles};
use crate::theme::{SurfaceRole, Theme, Tokens};
use crate::widget::{Paint, SurfaceContext, current_skin};

/// The name the skin's `surface_styles` know a role by, `None` for a role that has no style of its own (C#
/// `UISkinTokens.CanonicalStyleName`). The four control roles are all `button`, the state says which one is painted.
#[must_use]
pub const fn canonical_style_name(role: SurfaceRole) -> Option<&'static str> {
    Some(match role {
        SurfaceRole::Card => "card",
        SurfaceRole::Panel => "panel",
        SurfaceRole::Control
        | SurfaceRole::ControlHover
        | SurfaceRole::ControlPressed
        | SurfaceRole::ControlDisabled => "button",
        SurfaceRole::Tab => "tab",
        SurfaceRole::Menu => "menu",
        SurfaceRole::Tooltip => "tooltip",
        SurfaceRole::Status => "status_bar",
        _ => return None,
    })
}

/// The inner corner of a surface inset by `inset` inside one with `outer` (C# `UICorners.Concentric`): none for a
/// square host, else the host's corner less the inset and no tighter than 4.
#[must_use]
pub fn concentric_radius(outer: f32, inset: f32) -> f32 {
    if outer <= 0.0 {
        0.0
    } else {
        (outer - inset.max(0.0)).max(4.0)
    }
}

/// What [`paint_surface`] is asked besides the role.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceRequest<'a> {
    /// The state of the style that is painted (`hover`, `pressed`, ...).
    pub state: SurfaceState,
    /// The corner, over the one the theme gives the role.
    pub radius: Option<f32>,
    /// The fill, over the one the theme gives the role. Frosted glass is done by the caller (the colour it comes
    /// to over the background); a style the skin has for the role still wins.
    pub fill: Option<Color>,
    /// The edge, over the one the theme gives the role, always one line thick or what the skin's border is.
    pub outline: Option<Color>,
    /// The style the skin is asked for instead of the one of the role.
    pub style: Option<&'a str>,
    /// The surface it is painted on, if any.
    pub host: Option<SurfaceContext>,
    /// The corner of a control when the skin says none, which the corners of the roles come from.
    pub corner: f32,
}

impl Default for SurfaceRequest<'_> {
    fn default() -> Self {
        Self {
            state: SurfaceState::Normal,
            radius: None,
            fill: None,
            outline: None,
            style: None,
            host: None,
            corner: 8.0,
        }
    }
}

impl<'a> SurfaceRequest<'a> {
    #[must_use]
    pub fn new(state: SurfaceState) -> Self {
        Self {
            state,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn on(mut self, host: Option<SurfaceContext>) -> Self {
        self.host = host;
        self
    }

    #[must_use]
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    #[must_use]
    pub fn with_fill(mut self, fill: Color) -> Self {
        self.fill = Some(fill);
        self
    }

    #[must_use]
    pub fn with_outline(mut self, outline: Color) -> Self {
        self.outline = Some(outline);
        self
    }

    #[must_use]
    pub fn with_style(mut self, style: &'a str) -> Self {
        self.style = Some(style);
        self
    }
}

/// Paints `role` into `rect` with the styles a skin has (`styles`, none for no skin) over the tokens of `theme`.
/// Nothing is painted for an empty `rect`. Says whether a style of the skin was painted.
pub fn paint_surface_with(
    canvas: &mut impl Draw2D,
    theme: &Theme,
    styles: Option<&SurfaceStyles>,
    rect: Rect,
    role: SurfaceRole,
    request: &SurfaceRequest<'_>,
) -> bool {
    if rect.is_empty() {
        return false;
    }
    let tokens = Tokens::new(*theme);
    let recipe = tokens.resolve_surface(role);
    let shape = tokens.resolve_surface_shape(role, request.corner);
    let mut radius = request.radius.unwrap_or(shape.radius);
    if let Some(host) = request.host
        && host.radius > 0.0
        && radius > 0.0
        && host.inset > 0.0
    {
        radius = radius.min(concentric_radius(host.radius, host.inset));
    }

    let style = request
        .style
        .filter(|name| !name.is_empty())
        .or_else(|| canonical_style_name(role));
    let styled = match (style, styles) {
        (Some(name), Some(styles)) => styles.draw(
            canvas,
            name,
            request.state,
            rect,
            Color::WHITE,
            Some(radius),
        ),
        _ => false,
    };

    if !styled {
        let translucent_host = request.host.is_some_and(|h| h.translucent);
        let suppress =
            translucent_host && matches!(role, SurfaceRole::Embedded | SurfaceRole::PaneHeader);
        let fill = request.fill.unwrap_or(recipe.fill);
        if !suppress && fill.a > 0.0 {
            canvas.rounded_rect(rect, radius, fill);
        }
    }

    let (edge, width) = match request.outline {
        Some(outline) => (Some(outline), shape.border_width.max(1.0)),
        None => (
            (recipe.border.a > 0.0 && shape.border_width > 0.0).then_some(recipe.border),
            shape.border_width,
        ),
    };
    if let Some(edge) = edge.filter(|edge| edge.a > 0.0)
        && width > 0.0
    {
        canvas.stroke_rect(rect, radius, width, edge);
    }
    styled
}

/// [`paint_surface_with`] for the widget being painted, with the styles of the skin of the [`Ui`](crate::Ui) it is
/// in and the theme it paints with: `paint_surface(ctx, ctx.bounds, SurfaceRole::Control, &SurfaceRequest::new(state))`.
/// The host is the surface the widget stands on (`SurfaceContext::current()`) unless the request names one.
pub fn paint_surface(
    ctx: &mut Paint<'_>,
    rect: Rect,
    role: SurfaceRole,
    request: &SurfaceRequest<'_>,
) -> bool {
    let scope = current_skin();
    let styles = scope.as_ref().map(|scope| match &scope.pack {
        Some(pack) => &pack.metrics.surface_styles,
        None => &scope.renderer.surface_styles,
    });
    let mut request = *request;
    if request.host.is_none() {
        request.host = SurfaceContext::current();
    }
    let theme = *ctx.theme;
    paint_surface_with(ctx.canvas, &theme, styles, rect, role, &request)
}

/// Paints the style `role` the skin has in `state`, left to right when `across` (a scroll bar's track and thumb).
/// Says whether the skin has one; nothing is painted when it has none and the widget paints itself.
pub fn paint_style(
    ctx: &mut Paint<'_>,
    role: &str,
    state: SurfaceState,
    rect: Rect,
    tint: Color,
    radius: Option<f32>,
    across: bool,
) -> bool {
    paint_style_on(ctx.canvas, role, state, rect, tint, radius, across)
}

/// [`paint_style`] on a canvas, for a widget that paints a part of itself inside a closure that has the canvas but
/// not the [`Paint`] (a popup clipped to the viewport).
pub fn paint_style_on(
    canvas: &mut impl Draw2D,
    role: &str,
    state: SurfaceState,
    rect: Rect,
    tint: Color,
    radius: Option<f32>,
    across: bool,
) -> bool {
    let Some(scope) = current_skin() else {
        return false;
    };
    let styles = match &scope.pack {
        Some(pack) => &pack.metrics.surface_styles,
        None => &scope.renderer.surface_styles,
    };
    styles.draw_across(canvas, role, state, rect, tint, radius, across)
}

/// Whether the skin of the [`Ui`](crate::Ui) being painted has a style for `role` (C# `UISkin.HasSurface`).
#[must_use]
pub fn has_style(role: &str) -> bool {
    current_skin().is_some_and(|scope| {
        let styles = match &scope.pack {
            Some(pack) => &pack.metrics.surface_styles,
            None => &scope.renderer.surface_styles,
        };
        styles.has(role, SurfaceState::Normal)
    })
}

/// Whether the skin of the [`Ui`](crate::Ui) being painted has a style for `role` in `state`, or its normal one (C#
/// `SurfaceStyles.TryGet`).
#[must_use]
pub fn has_style_in(role: &str, state: SurfaceState) -> bool {
    current_skin().is_some_and(|scope| {
        let styles = match &scope.pack {
            Some(pack) => &pack.metrics.surface_styles,
            None => &scope.renderer.surface_styles,
        };
        styles.has(role, state)
    })
}

/// Where a style's ramp ends, the point of the surface that is `fraction` of the way along it, for a caller that
/// paints something over it (a glint) and wants the colour under it.
#[must_use]
pub fn ramp_color(
    styles: &SurfaceStyles,
    role: &str,
    state: SurfaceState,
    fraction: f32,
) -> Option<Color> {
    styles.get(role, state).map(|paint| paint.ramp_at(fraction))
}
