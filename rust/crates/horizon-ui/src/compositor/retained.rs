//! Retained painting: the fast path for a UI that is standing still.
//!
//! The C# compositor keeps what a tick painted and shows frames of it between ticks (`UIInBetween`), so a UI that
//! has not changed costs the GPU a replay and the CPU nothing. Here every module paints into a canvas of its own
//! that is kept from one frame to the next and painted again only when something that can change what it looks
//! like has changed; the host draws the canvases in order ([`UiCompositor::draw_retained`]). What goes on top of
//! the modules (the tooltip, the autoscroll marker) is always painted fresh, it moves with the pointer.
//!
//! A module is painted again when
//!
//! - its widgets changed: [`Ui::generation`](crate::Ui::generation) counts moves, hides, restyles, theme changes
//!   and every widget's `redraw` request, and [`Ui::needs_redraw`](crate::Ui::needs_redraw) is set;
//! - what the keyboard and the pointer are on changed (hover, focus and capture are painted into widgets);
//! - the theme, the font or the accessibility flags changed;
//! - the place, scale, frame, viewport, clip, outline or backing of the module changed (which is also what a
//!   change of the window size, the display scale or the design size comes to);
//! - it is not [`retained`](super::UiModule::retained).
//!
//! The contract that makes this safe is the one a host that sleeps between frames already depends on: a widget
//! whose look changes with time or input asks for a redraw (`EventCtx::redraw`, `redraw_after`).

use super::{ModuleId, UiCompositor, UiModule};
use crate::{Appearance, Theme, WidgetId};
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Canvas;
use std::collections::HashMap;

/// Everything a module's painted canvas depends on, to be compared with what it was when the canvas was painted.
#[derive(Clone, Debug, PartialEq)]
struct Signature {
    generation: u64,
    headroom: u32,
    fraction: f32,
    hovered: Option<WidgetId>,
    focused: Option<WidgetId>,
    captured: Option<WidgetId>,
    theme: Theme,
    font: usize,
    appearance: Appearance,
    position: Vec2,
    scale: Vec2,
    unit_scale: f32,
    frame: Rect,
    viewport: Option<Rect>,
    clip: Option<Rect>,
    frame_color: Option<Color>,
    frame_background: Option<Color>,
}

impl UiModule {
    fn signature(&self) -> Signature {
        Signature {
            generation: self.ui.generation(),
            headroom: horizon_graphics::UiHdr::effective_headroom().to_bits(),
            fraction: if self.ui.interpolating {
                self.ui.frame_fraction
            } else {
                1.
            },
            hovered: self.ui.hovered(),
            focused: self.ui.focused(),
            captured: self.ui.captured(),
            theme: self.ui.theme,
            font: self.ui.font.id(),
            appearance: self.ui.appearance(),
            position: self.position,
            scale: self.scale,
            unit_scale: self.unit_scale,
            frame: self.frame,
            viewport: self.viewport,
            clip: self.clip,
            frame_color: self.frame_color,
            frame_background: self.frame_background,
        }
    }
}

#[derive(Debug)]
struct Layer {
    canvas: Canvas,
    signature: Signature,
    glass_pointer: Option<Vec2>,
}

impl Layer {
    fn pointer_changed(&self, module: &UiModule, screen: Rect) -> bool {
        let current = module
            .ui
            .glass_pointer()
            .map(|point| module.to_screen(point));
        glass_pointer_changed(&self.canvas, screen, self.glass_pointer, current)
    }
}

// Canvas markers and module.to_screen are both in output pixels. Compare
// with the last painted position so subpixel motion can accumulate.
fn glass_pointer_changed(
    canvas: &Canvas,
    screen: Rect,
    old: Option<Vec2>,
    now: Option<Vec2>,
) -> bool {
    use horizon_graphics::effects::{GLASS_MAX_BEND, GlassOptics, GlassStyle};
    if old == now
        || old
            .zip(now)
            .is_some_and(|(a, b)| a.distance_squared(b) < 0.25)
    {
        return false;
    }
    canvas.glass_markers().iter().any(|(_, pane)| {
        if pane.opacity <= 0.
            || matches!(
                pane.style,
                GlassStyle::Acrylic | GlassStyle::SeeThroughAcrylic | GlassStyle::Clean
            )
        {
            return false;
        }
        let Some(area) = pane
            .rect
            .intersection(pane.clip.unwrap_or(screen))
            .and_then(|area| area.intersection(screen))
        else {
            return false;
        };
        let lens = pane.lens.unwrap_or(pane.bend / GLASS_MAX_BEND);
        let bevel =
            GlassOptics::compute(pane.bend, lens, pane.rect.size().min_element()).bevel_width;
        if bevel <= 0. {
            return false;
        }
        let reach = (10. * bevel).max(110.);
        let near = |p: Vec2| {
            p.is_finite() && p.distance_squared(p.clamp(area.min(), area.max())) <= reach * reach
        };
        old.is_some_and(near) || now.is_some_and(near)
    })
}

#[cfg(test)]
#[test]
fn glass_replay_tracks_only_visible_bevel_reach() {
    use horizon_graphics::effects::GlassParams;
    let screen = Rect::new(0., 0., 800., 600.);
    let mut canvas = Canvas::new();
    let mut pane = GlassParams::lens(Rect::new(300., 240., 200., 120.), 16., 1., 16.);
    let a = Some(Vec2::new(400., 300.));
    let b = Some(Vec2::new(412., 300.));
    let far = Some(Vec2::new(1100., 960.));
    canvas.mark_glass(pane);
    assert!(glass_pointer_changed(&canvas, screen, a, b));
    assert!(!glass_pointer_changed(
        &canvas,
        screen,
        b,
        Some(Vec2::new(412.2, 300.1))
    ));
    assert!(glass_pointer_changed(&canvas, screen, b, far));
    assert!(!glass_pointer_changed(
        &canvas,
        screen,
        far,
        Some(Vec2::new(1115., 960.))
    ));
    canvas.clear();
    pane.bend = 0.;
    canvas.mark_glass(pane);
    assert!(!glass_pointer_changed(&canvas, screen, a, b));
}

/// The canvases of the modules kept between frames.
#[derive(Debug, Default)]
pub(super) struct Retained {
    layers: HashMap<ModuleId, Layer>,
    overlay: Canvas,
}

impl Retained {
    pub(super) fn forget(&mut self, id: ModuleId) {
        self.layers.remove(&id);
    }
}

/// What [`UiCompositor::draw_retained`] has for a frame.
#[derive(Debug)]
pub struct RetainedFrame<'a> {
    /// The canvases to draw in this order, in screen pixels: the enabled modules bottom first, then what goes
    /// over them.
    pub layers: Vec<&'a Canvas>,
    /// How many of the modules were painted again this frame, the rest are what they were.
    pub repainted: usize,
}

impl UiCompositor {
    /// Paint what changed and hand back the canvases to draw, a module's own kept as it was while nothing has
    /// changed in it. Instead of [`draw`](Self::draw), not as well as it: a host picks one.
    pub fn draw_retained(&mut self) -> RetainedFrame<'_> {
        self.draw_retained_between(1.)
    }
    /// Interpolate moving visuals between the last two updates without advancing input or timers.
    pub fn draw_retained_between(&mut self, fraction: f32) -> RetainedFrame<'_> {
        let _language = self.sync_locale();
        let fraction = if fraction.is_finite() {
            fraction.clamp(0., 1.)
        } else {
            1.
        };
        let mut repainted = 0;
        self.retained.layers.retain(|id, _| {
            self.modules
                .iter()
                .any(|(m, module)| m == id && module.enabled)
        });
        for (id, module) in &mut self.modules {
            if !module.enabled {
                continue;
            }
            // A queued change may resolve a font-dependent fit without changing
            // the measured size. Drain it before deciding to reuse this canvas.
            module.ui.prepare_pending_layout(module.frame);
            module.ui.frame_fraction = if module.ui.appearance().reduce_motion {
                1.
            } else {
                fraction
            };
            let current = module.signature();
            let kept = self.retained.layers.get(id);
            let fresh = module.retained
                && !module.ui.needs_redraw()
                && kept.is_some_and(|layer| {
                    layer.signature == current && !layer.pointer_changed(module, self.screen)
                });
            if fresh {
                module.ui.frame_fraction = 1.;
                continue;
            }
            let mut canvas = self
                .retained
                .layers
                .remove(id)
                .map_or_else(Canvas::new, |layer| layer.canvas);
            canvas.clear();
            module.draw(&mut canvas);
            // Taken after the paint, which lays out and so may count a change of its own
            let signature = module.signature();
            module.ui.frame_fraction = 1.;
            self.retained.layers.insert(
                *id,
                Layer {
                    canvas,
                    signature,
                    glass_pointer: module
                        .ui
                        .glass_pointer()
                        .map(|point| module.to_screen(point)),
                },
            );
            repainted += 1;
        }

        let mut overlay = std::mem::take(&mut self.retained.overlay);
        overlay.clear();
        self.paint_tooltip(&mut overlay);
        self.retained.overlay = overlay;

        let mut layers: Vec<&Canvas> = self
            .modules
            .iter()
            .filter(|(_, m)| m.enabled)
            .filter_map(|(id, _)| self.retained.layers.get(id).map(|l| &l.canvas))
            .collect();
        if !self.retained.overlay.is_empty() {
            layers.push(&self.retained.overlay);
        }
        RetainedFrame { layers, repainted }
    }

    /// Whether [`draw_retained`](Self::draw_retained) would paint a module again, for a host that wants to know
    /// whether there is anything new to put on the screen at all.
    #[must_use]
    pub fn module_needs_repaint(&self, id: ModuleId) -> bool {
        let Some(module) = self.module(id).filter(|m| m.enabled) else {
            return false;
        };
        !module.retained
            || module.ui.needs_redraw()
            || self.retained.layers.get(&id).is_none_or(|layer| {
                layer.signature != module.signature() || layer.pointer_changed(module, self.screen)
            })
    }
}
