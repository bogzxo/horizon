//! A window frame of tinted glass with slanted light on it, as Windows 7 had, or the same frame without the glass. It lies under
//! the title bar and the content, and [`FrameLook::caption`] is how a [`TitleBar`](super::TitleBar) writes over it.

use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::CaptionLook;
use crate::skin::{SurfaceState, paint_style};
use crate::{Paint, Widget};

/// How round the restored frame's corners are.
const FRAME_RADIUS: f32 = 7.0;
/// How far a reflection leans: width gained per unit of height.
const SLOPE: f32 = 0.59;
/// How many soft slices a reflection band is cut into.
const BANDS: usize = 16;
/// Reflection bands: where along the frame (fraction of its width), how wide, how opaque, and how
/// far on from that place.
const REFLECTION_BANDS: [[f32; 4]; 3] = [[0.13, 86.0, 0.09, 0.0], [0.13, 22.0, 0.064, 67.0], [0.52, 58.0, 0.072, 0.0]];

/// What a [`WindowFrame`] is painted with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameLook {
    /// Whether it is glass that shows what is behind the window. Without it the skin's `frame_basic` is painted.
    pub glass: bool,
    /// The window is not the active one.
    pub inactive: bool,
    /// The window fills the screen: square corners, no border, no reflections on the sides.
    pub maximized: bool,
    /// The color of the glass while the window is active, and how strong it is.
    pub active_tint: Color,
    /// The same while it isn't.
    pub inactive_tint: Color,
    /// How high the part of the title bar is, [`WindowFrame::RAIL`] at the usual scale.
    pub rail: f32,
}

impl FrameLook {
    /// The look for a color of the glass and how strong it is, of 100.
    #[must_use]
    pub fn glass(color: Color, intensity: u8, is_glass: bool, inactive: bool, maximized: bool) -> Self {
        let alpha = f32::from(intensity) * 0.0092;
        let frost = color.lerp(Color::rgb(0.84, 0.89, 0.93), 0.60);
        Self {
            glass: is_glass,
            inactive,
            maximized,
            active_tint: Color::rgba(color.r, color.g, color.b, alpha),
            inactive_tint: Color::rgba(frost.r, frost.g, frost.b, alpha * 0.55),
            rail: WindowFrame::RAIL,
        }
    }

    /// How a title bar is written over the frame. On glass everything has a soft light around it, so that it reads over whatever
    /// is behind the window.
    #[must_use]
    pub fn caption(&self) -> CaptionLook {
        CaptionLook {
            height: WindowFrame::RAIL,
            buttons: [27.0, 26.0, 46.0],
            button_height: 20.0,
            end_inset: 0.0,
            button_role: "caption_button".to_owned(),
            close_role: "caption_close".to_owned(),
            ink: Color::rgba(0.063, 0.094, 0.125, 1.0),
            halo: if self.glass { 8.0 } else { 0.0 },
        }
    }
}

/// The frame of a window, under everything else in it. The pointer goes through it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowFrame {
    look: FrameLook,
}

impl WindowFrame {
    /// How high the part of the title bar is.
    pub const RAIL: f32 = 30.0;
    /// How much of the frame shows around the content while the window doesn't fill the screen.
    pub const EDGE: f32 = 8.0;
    /// How high the strip for the menus under the title bar is.
    pub const STRIP: f32 = 26.0;
    /// How far the menus stay from the ends of that strip.
    pub const STRIP_PAD: f32 = 4.0;

    #[must_use]
    pub fn new(look: FrameLook) -> Self {
        Self { look }
    }

    /// The look it is painted with.
    #[must_use]
    pub const fn look(&self) -> FrameLook {
        self.look
    }

    /// Paints with another look, and answers whether that changes anything.
    pub fn set_look(&mut self, look: FrameLook) -> bool {
        if self.look == look {
            return false;
        }
        self.look = look;
        true
    }

    fn paint_frame(&self, ctx: &mut Paint<'_>, frame: Rect) {
        let look = self.look;
        let radius = if look.maximized { 0.0 } else { FRAME_RADIUS };
        let opacity = 1.0 - if look.inactive { 0.6 } else { 0.0 };

        if look.glass {
            let tint = if look.inactive { look.inactive_tint } else { look.active_tint };
            ctx.canvas.rounded_rect(frame, radius, tint);
        } else {
            let state = if look.inactive { SurfaceState::Inactive } else { SurfaceState::Normal };
            if !paint_style(ctx, "frame_basic", state, frame, Color::WHITE, Some(radius), false) {
                let fill = ctx.theme.surface;
                ctx.canvas.rounded_rect(frame, radius, fill);
            }
        }

        // The strip the menu sits in, under the caption rail.
        let edge = if look.maximized { 0.0 } else { Self::EDGE };
        let strip = Rect::new(frame.x + edge, frame.y + look.rail, (frame.width - edge * 2.0).max(0.0), Self::STRIP);
        if !strip.is_empty() {
            let _ = paint_style(ctx, "command_strip", SurfaceState::Normal, strip, Color::WHITE, None, false);
        }

        let c = &mut *ctx.canvas;
        if look.glass {
            let rail = look.rail.min(frame.height);
            let top = Rect::new(frame.x, frame.y, frame.width, rail);
            c.clipped(frame, |c| {
                reflections(c, frame, top, opacity);
                if !look.maximized {
                    let bottom_h = edge.min((frame.height - rail).max(0.0));
                    let bottom = Rect::new(frame.x, frame.bottom() - bottom_h, frame.width, bottom_h);
                    reflections(c, frame, bottom, opacity);
                    let side_w = edge.min(frame.width * 0.5);
                    let side_h = (frame.height - rail - bottom_h).max(0.0);
                    let left = Rect::new(frame.x, frame.y + rail, side_w, side_h);
                    let right = Rect::new(frame.right() - side_w, frame.y + rail, side_w, side_h);
                    reflections_at_side(c, frame, left, opacity);
                    reflections_at_side(c, frame, right, opacity);
                }
            });
        }

        if !look.maximized {
            c.stroke_rect(frame, radius, 1.0, Color::rgba(0.15, 0.27, 0.39, 0.76));
            let inner = Rect::new(frame.x + 1.0, frame.y + 1.0, (frame.width - 2.0).max(0.0), (frame.height - 2.0).max(0.0));
            c.stroke_rect(inner, (radius - 1.0).max(0.0), 1.0, Color::rgba(1.0, 1.0, 1.0, 0.70));
        }
    }
}

impl Widget for WindowFrame {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn hit_test_visible(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let frame = ctx.bounds;
        if frame.is_empty() {
            return;
        }
        self.paint_frame(ctx, frame);
    }
}

/// One slice of a reflection band: white, strongest at the middle of the band.
fn reflection_ink(part: usize, opacity: f32) -> Color {
    let strength = 1.0 - ((part as f32 + 0.5) / BANDS as f32 * 2.0 - 1.0).abs();
    Color::rgba(1.0, 1.0, 1.0, strength * strength * (3.0 - 2.0 * strength) * opacity)
}

/// A parallelogram: `area` sheared about its middle so its top edge leans right by `slope * height`.
fn slanted_rect(c: &mut Canvas, area: Rect, slope: f32, color: Color) {
    if color.a <= 0.0 || area.is_empty() {
        return;
    }
    let lean = slope * area.height * 0.5;
    c.fill_convex_polygon(
        &[
            vec2(area.x + lean, area.y),
            vec2(area.right() + lean, area.y),
            vec2(area.right() - lean, area.bottom()),
            vec2(area.x - lean, area.bottom()),
        ],
        color,
    );
}

/// The slanted light across a strip of the frame (the caption rail, the bottom border).
fn reflections(c: &mut Canvas, frame: Rect, strip: Rect, opacity: f32) {
    if strip.is_empty() {
        return;
    }
    let shift = -(strip.center().y - frame.y) * SLOPE;
    for [place, width, strength, offset] in REFLECTION_BANDS {
        let center = frame.x + frame.width * place + shift + offset;
        let start = center - width / 2.0;
        let step = width / BANDS as f32;
        for part in 0..BANDS {
            let left = start + step * part as f32;
            slanted_rect(c, Rect::new(left, strip.y, step, strip.height), SLOPE, reflection_ink(part, strength * opacity));
        }
    }
}

/// The same bands across a narrow side border, sampled at its middle.
fn reflections_at_side(c: &mut Canvas, frame: Rect, edge: Rect, opacity: f32) {
    if edge.is_empty() {
        return;
    }
    for [place, width, strength, offset] in REFLECTION_BANDS {
        let center = frame.x + frame.width * place + offset;
        let step = width / (BANDS as f32 * SLOPE);
        // Down the frame the bands lean left, so the band's upper end is where it meets the edge's middle.
        let upper = frame.y - (edge.center().x - center + width / 2.0) / SLOPE;
        for part in 0..BANDS {
            let top = upper + part as f32 * step;
            let area = Rect::new(edge.x, top, edge.width, step);
            if let Some(area) = area.intersection(edge) {
                c.fill_rect(area, reflection_ink(part, strength * opacity));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::InputState;
    use horizon_layout::{Fill, Style};

    use super::*;
    use crate::Ui;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

    fn ui(look: FrameLook) -> (Ui, crate::WidgetId) {
        let mut ui = Ui::new();
        let id = ui.add(WindowFrame::new(look));
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        ui.update(&InputState::default(), BOUNDS, 0.0);
        (ui, id)
    }

    /// How many corners of light are on the frame.
    fn light(look: FrameLook) -> usize {
        let (mut ui, _) = ui(look);
        let mut canvas = Canvas::new();
        ui.draw(&mut canvas, 1.0);
        assert!(!canvas.is_empty());
        canvas.mesh_vertex_count()
    }

    #[test]
    fn only_glass_has_light_on_it_and_a_window_that_fills_the_screen_has_no_edges() {
        let look = |is_glass, maximized| FrameLook::glass(Color::rgb(0.4, 0.6, 0.8), 42, is_glass, false, maximized);
        assert_eq!((light(look(false, false)), light(look(false, true))), (0, 0));
        // The foot has light too. It isn't as much as in the title bar, because the bands lean and some of them are beside a
        // small window by then.
        let (with_edges, filled) = (light(look(true, false)), light(look(true, true)));
        assert!(filled > 0 && with_edges > filled, "{with_edges} and {filled}");
        assert_eq!([true, false].map(|glass| look(glass, false).caption().halo > 0.0), [true, false]);
    }

    #[test]
    fn the_pointer_goes_through_the_frame_and_the_same_look_is_no_news() {
        let look = FrameLook::glass(Color::WHITE, 42, true, false, false);
        let (mut ui, id) = ui(look);
        assert_eq!(ui.hit_test(BOUNDS.center()), None);
        let frame = ui.get_mut::<WindowFrame>(id).expect("the frame");
        assert!(!frame.set_look(look));
        assert!(frame.set_look(FrameLook { inactive: true, ..look }));
    }
}
