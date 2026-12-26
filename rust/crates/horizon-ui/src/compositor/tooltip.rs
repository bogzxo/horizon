//! Tooltips: when one comes up, how long it stays and where it is put.
//!
//! A tooltip is the text of whatever the pointer rests on, the widget under it or the nearest one around it
//! that has something to say. The text comes from [`UiCompositor::set_tooltip`], or from the widgets that know
//! their own ([`StatusBar`](crate::panels::StatusBar) pieces and the title-bar buttons of a
//! [`WindowPanel`](crate::panels::WindowPanel)).
//!
//! Lifecycle, as the C# `UpdateTooltip` has it:
//!
//! - it comes up after the pointer has rested on something for [`UiCompositor::tooltip_delay`];
//! - it goes at once when the pointer moves on, a button is pressed, a key is pressed (until the pointer moves
//!   again), Escape is pressed (until the pointer leaves what it is on), the window loses the keyboard, a menu
//!   opens or a finger starts to scroll;
//! - once up it stays for a grace period when the pointer is on its way to it, and while the pointer is over
//!   the box itself, so that it can be read (and a tooltip that stays when asked to is dismissible, hoverable
//!   and persistent);
//! - a finger that held still for the long-press time has it pinned where the finger went down when it lifts,
//!   until something is pressed or a key is typed;
//! - motion that is reduced shows it without the fade.

use super::{ModuleId, OFFSCREEN, UiCompositor};
use crate::{Appearance, WidgetId};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, TextLayout};
use horizon_input::{Event, InputEvent, Phase};
use std::collections::HashMap;

/// How long the pointer rests before a tooltip comes up, in seconds.
pub(super) const DELAY: f32 = 0.55;
/// How long a tooltip that is up waits for the pointer to come back to it, in seconds.
pub(super) const GRACE: f32 = 0.35;
/// How far the pointer may wander and still be resting, in screen pixels.
const DRIFT: f32 = 3.0;
/// How long the box takes to come in, in seconds.
const ENTRANCE: f32 = 0.12;
/// How far the box rises as it comes in, in layout units.
const RISE: f32 = 4.0;

/// How wide a tooltip is at most before its text wraps, and the room around the text, in layout units.
const MAX_WIDTH: f32 = 320.0;
const PADDING: f32 = 12.0;
const TEXT_PX: f32 = 13.0;
/// How far from the pointer the box sits, how far over the pointer it goes when there is no room under it, and
/// how far in from the edges of the screen it stays.
const OFFSET: Vec2 = Vec2::new(14.0, 22.0);
const ABOVE: f32 = 24.0;
const MARGIN: f32 = 8.0;

type Key2 = (ModuleId, WidgetId);

/// A tooltip that is up (or held, or pinned).
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    key: Key2,
    text: String,
    /// Where the pointer was, in screen pixels.
    at: Vec2,
}

/// What the compositor knows of the tooltips.
#[derive(Debug)]
pub(super) struct Tooltips {
    texts: HashMap<Key2, String>,
    rest_at: Vec2,
    rest_for: f32,
    rest_target: Option<Shown>,
    pub(super) changed: bool,
    /// A press or Escape put the tooltip of this away until the pointer goes off it.
    hushed: Option<(Key2, Vec2)>,
    /// A key put every tooltip away until the pointer leaves this point.
    key_hushed: Option<Vec2>,
    held: Option<Shown>,
    held_for: f32,
    pinned: Option<Shown>,
    shown: Option<Shown>,
    /// Seconds since what is shown came up.
    age: f32,
    area: Option<Rect>,
    down: bool,
    /// The pointer rests on something that has something to say, and the delay is running.
    waiting: bool,
}

impl Default for Tooltips {
    fn default() -> Self {
        Self {
            texts: HashMap::new(),
            rest_at: Vec2::ZERO,
            rest_for: 0.0,
            rest_target: None,
            changed: false,
            hushed: None,
            key_hushed: None,
            held: None,
            held_for: 0.0,
            pinned: None,
            shown: None,
            age: 0.0,
            area: None,
            down: false,
            waiting: false,
        }
    }
}

impl Tooltips {
    fn clear_visible(&mut self) {
        self.changed |= self.shown.is_some();
        self.rest_target = None;
        self.held = None;
        self.shown = None;
        self.area = None;
        self.pinned = None;
        self.waiting = false;
    }
}

impl UiCompositor {
    /// Give a widget a tooltip, the text that comes up when the pointer rests on it (or on what is in it that
    /// has none of its own). Replaces the one it had.
    pub fn set_tooltip(&mut self, module: ModuleId, widget: WidgetId, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            self.tooltips.texts.remove(&(module, widget));
        } else {
            self.tooltips.texts.insert((module, widget), text);
        }
    }

    /// Take away what [`set_tooltip`](Self::set_tooltip) gave a widget.
    pub fn clear_tooltip(&mut self, module: ModuleId, widget: WidgetId) {
        self.tooltips.texts.remove(&(module, widget));
    }

    /// The text set for a widget.
    #[must_use]
    pub fn tooltip_of(&self, module: ModuleId, widget: WidgetId) -> Option<&str> {
        self.tooltips
            .texts
            .get(&(module, widget))
            .map(String::as_str)
            .or_else(|| self.module(module)?.ui.tooltip(widget))
    }

    /// Put a tooltip up at a screen point, not where the pointer is, until the widget takes it down
    /// ([`unpin_tooltip`](Self::unpin_tooltip)), something is pressed, a key is typed, Escape is pressed or it is
    /// hidden: what an editor says of the name at the caret when it is asked with the keyboard.
    pub fn pin_tooltip(
        &mut self,
        module: ModuleId,
        widget: WidgetId,
        text: impl Into<String>,
        at: Vec2,
    ) {
        self.tooltips.pinned = Some(Shown {
            key: (module, widget),
            text: text.into(),
            at,
        });
        self.tooltips.hushed = None;
    }

    /// Take down the tooltip a widget pinned; nothing when another's is up.
    pub fn unpin_tooltip(&mut self, module: ModuleId, widget: WidgetId) {
        if self
            .tooltips
            .pinned
            .as_ref()
            .is_some_and(|p| p.key == (module, widget))
        {
            self.tooltips.pinned = None;
        }
    }

    /// Whether a widget has a tooltip pinned up right now.
    #[must_use]
    pub fn is_tooltip_pinned(&self, module: ModuleId, widget: WidgetId) -> bool {
        self.tooltips
            .pinned
            .as_ref()
            .is_some_and(|p| p.key == (module, widget))
    }

    /// The widget whose tooltip is up right now.
    #[must_use]
    pub fn tooltip_shown(&self) -> Option<(ModuleId, WidgetId)> {
        self.tooltips.shown.as_ref().map(|s| s.key)
    }

    fn tooltip_label<'a>(&'a self, shown: &'a Shown) -> &'a str {
        match self.module(shown.key.0) {
            Some(module) => module.ui.resolve_text(&shown.text),
            None => self.resolve_text(&shown.text),
        }
    }

    /// The text of the tooltip that is up.
    #[must_use]
    pub fn tooltip_text(&self) -> Option<&str> {
        self.tooltips.shown.as_ref().map(|s| self.tooltip_label(s))
    }

    /// Where the tooltip box was last painted, in screen pixels, for a host to keep a hit test off it.
    #[must_use]
    pub fn tooltip_area(&self) -> Option<Rect> {
        self.tooltips.area
    }

    /// The seconds until a tooltip is due, while the pointer rests on something that has one.
    pub(super) fn tooltip_due(&self) -> Option<f32> {
        let t = &self.tooltips;
        if t.shown.is_some() {
            return (t.age < ENTRANCE && Appearance::motion_speed() > 0.0).then_some(0.0);
        }
        t.waiting
            .then(|| (self.tooltip_delay - t.rest_for).max(0.0))
    }

    /// The widget that says something about a screen point, and what: the one on top that has a tooltip, or
    /// the nearest around it. Only the topmost module that has anything there is asked.
    fn tooltip_said_at(&self, point: Vec2) -> Option<Shown> {
        for (id, module) in self.modules.iter().rev() {
            let chain = module.chain_at(point);
            if chain.is_empty() {
                if module.enabled && module.interactive && module.ui.has_open_overlay() {
                    return None;
                }
                continue;
            }
            for widget in chain {
                let text = self
                    .tooltips
                    .texts
                    .get(&(*id, widget))
                    .cloned()
                    .or_else(|| {
                        let text = module.ui.tooltip_at(widget, module.to_local(point))?;
                        Some(text.into_owned())
                    })
                    .filter(|t| !t.is_empty());
                if let Some(text) = text {
                    return Some(Shown {
                        key: (*id, widget),
                        text,
                        at: point,
                    });
                }
            }
            return None;
        }
        None
    }

    pub(super) fn hold_has_tooltip(&self, point: Vec2) -> bool {
        self.tooltips_enabled && self.tooltip_said_at(point).is_some()
    }

    /// Whether a widget a tooltip is about is still there to be shown.
    fn tooltip_owner_shown(&self, key: Key2) -> bool {
        self.module(key.0)
            .is_some_and(|m| m.enabled && m.ui.is_shown(key.1))
    }

    /// Bring the tooltip up, keep it up or take it down for this frame of input.
    pub(super) fn update_tooltip(&mut self, events: &[Event], mouse: Vec2, dt: f32) {
        let mut pressed = false;
        let mut typed = false;
        let mut focus_changed = false;
        let mut scrolled = false;
        for e in events {
            match &e.event {
                InputEvent::Pointer(p) => match p.phase {
                    Phase::Down => {
                        pressed = true;
                        self.tooltips.down = true;
                    }
                    Phase::Up | Phase::Cancel => self.tooltips.down = false,
                    Phase::Move => {}
                },
                InputEvent::Key { down: true, .. }
                | InputEvent::Text(_)
                | InputEvent::Paste(_)
                | InputEvent::Composition { .. } => {
                    typed = true;
                }
                InputEvent::Scroll(_) => scrolled = true,
                InputEvent::Focus(_) => {
                    focus_changed = true;
                    self.tooltips.down = false;
                }
                _ => {}
            }
        }
        let lifted = self.gestures.take_lifted_hold();
        if self.gestures.pointer_hidden() {
            self.tooltips.down = false;
        }
        let gone = mouse.x < OFFSCREEN.x * 0.5;
        let down = self.tooltips.down || pressed;

        for (_, module) in &mut self.modules {
            let requested = module.ui.take_tooltip_dismiss_requested();
            focus_changed |= module.enabled && requested;
        }
        if pressed || typed || scrolled || focus_changed || !self.tooltips_enabled {
            let t = &mut self.tooltips;
            t.clear_visible();
            t.key_hushed = Some(mouse);
            t.hushed = None;
            t.rest_at = mouse;
            t.rest_for = 0.0;
            return;
        }

        // A menu owns the pointer, a finger that scrolls has no use for one
        let menu = self
            .modules
            .iter()
            .any(|(_, m)| m.enabled && m.ui.has_open_overlay());
        if menu || self.gestures.is_touch_panning() {
            let t = &mut self.tooltips;
            t.clear_visible();
            t.rest_at = mouse;
            t.rest_for = 0.0;
            return;
        }

        let over = if gone {
            None
        } else {
            self.tooltip_said_at(mouse)
        };

        // A finger that held still and lifted has the tooltip of what it was on put up where it went down. Not
        // under the finger: it is unreadable there, and it stays when the finger goes
        if let Some(point) = lifted
            && let Some(said) = self.tooltip_said_at(point)
        {
            self.tooltips.pinned = Some(Shown { at: point, ..said });
            self.tooltips.hushed = None;
        }

        // One that was put up stays where it was put until it is taken down or something is pressed
        if let Some(pin) = self.tooltips.pinned.clone() {
            if !pressed && !typed && !down && self.tooltip_owner_shown(pin.key) {
                self.tooltips.held = None;
                self.tooltips.waiting = false;
                self.set_shown(Some(pin), dt);
                return;
            }
            self.tooltips.pinned = None;
            self.tooltips.rest_at = mouse;
            self.tooltips.rest_for = 0.0;
        }

        // A dismissal lasts until the pointer moves on.
        if let Some(at) = self.tooltips.key_hushed
            && at.distance(mouse) > DRIFT
        {
            self.tooltips.key_hushed = None;
        }
        let key_hushed = self.tooltips.key_hushed.is_some();
        let over = if key_hushed { None } else { over };
        let over_key = over.as_ref().map(|o| o.key);

        let same_target = match (&self.tooltips.rest_target, &over) {
            (Some(a), Some(b)) => a.key == b.key && a.text == b.text,
            (None, None) => true,
            _ => false,
        };
        self.tooltips.rest_target.clone_from(&over);
        let still = same_target && !gone && mouse.distance(self.tooltips.rest_at) <= DRIFT && !down;
        if still {
            self.tooltips.rest_for += dt;
        } else {
            self.tooltips.rest_at = mouse;
            self.tooltips.rest_for = 0.0;
        }

        // A press puts the tooltip of what was pressed away until the pointer goes off it, or a little way from
        // where it was pressed (the next row of a list is the same list)
        if down {
            self.tooltips.hushed = over_key.map(|k| (k, mouse));
        } else if let Some((key, at)) = self.tooltips.hushed
            && (over_key != Some(key) || at.distance(mouse) > DRIFT * 3.0)
        {
            self.tooltips.hushed = None;
        }
        let hushed = self.tooltips.hushed.map(|(k, _)| k);

        // The one up stays while the pointer is on what it is about, over the box itself, or on its way between
        if let Some(up) = self.tooltips.held.clone() {
            let owner_there = self.tooltip_owner_shown(up.key);
            if !down && !key_hushed && Some(up.key) != hushed && owner_there {
                let on_it = over
                    .as_ref()
                    .is_some_and(|o| o.key == up.key && o.text == up.text);
                let on_box = self
                    .tooltips
                    .area
                    .is_some_and(|a| a.expand(DRIFT * 4.0).contains(mouse))
                    && !gone;
                let elsewhere = over
                    .as_ref()
                    .is_some_and(|o| o.key != up.key || o.text != up.text);
                let grace = self.tooltip_grace;
                self.tooltips.held_for = if elsewhere {
                    0.0
                } else if on_it || on_box {
                    grace
                } else {
                    self.tooltips.held_for - dt
                };
                if self.tooltips.held_for > 0.0 {
                    self.tooltips.waiting = false;
                    self.set_shown(Some(up), dt);
                    return;
                }
            }
            self.tooltips.held = None;
        }

        // Resting on something with something to say
        let candidate = over.filter(|o| Some(o.key) != hushed);
        self.tooltips.waiting = !gone && !down && candidate.is_some();
        let showing = candidate.filter(|_| still && self.tooltips.rest_for >= self.tooltip_delay);
        self.tooltips.held = showing.clone();
        self.tooltips.held_for = self.tooltip_grace;
        if showing.is_some() {
            self.tooltips.waiting = false;
        }
        self.set_shown(showing, dt);
    }

    /// Make a tooltip the one that is up, keeping the age of the same one and starting over for another.
    fn set_shown(&mut self, next: Option<Shown>, dt: f32) {
        let t = &mut self.tooltips;
        let same = match (&t.shown, &next) {
            (Some(a), Some(b)) => a.key == b.key && a.text == b.text,
            _ => false,
        };
        if same {
            t.age += dt;
            // The box stays where it came up while it is up
            return;
        }
        t.changed |= next.is_some() || t.shown.is_some();
        t.age = 0.0;
        if next.is_none() {
            t.area = None;
        }
        t.shown = next;
    }

    /// Paint the tooltip that is up over everything, in screen pixels.
    pub(super) fn paint_tooltip(&mut self, canvas: &mut Canvas) {
        self.tooltips.changed = false;
        let Some(shown) = self
            .tooltips
            .shown
            .clone()
            .filter(|shown| self.tooltip_owner_shown(shown.key))
        else {
            self.tooltips.area = None;
            return;
        };
        let scale = self.ui_scale.max(0.01);
        let screen = self.screen;
        let theme = self.theme;
        let font = self.font.clone();
        let Some(layout_box) = place(&font, self.tooltip_label(&shown), shown.at, screen, scale)
        else {
            self.tooltips.area = None;
            return;
        };
        let (layout, mut area) = layout_box;

        // Faded in out of the corner it hangs from, unless motion is reduced
        let appearance = self
            .module(shown.key.0)
            .map(|m| m.ui.appearance())
            .unwrap_or_else(Appearance::current);
        let speed = if appearance.reduce_motion {
            0.0
        } else {
            Appearance::motion_speed()
        };
        let progress = if speed <= 0.0 {
            1.0
        } else {
            (self.tooltips.age * speed / ENTRANCE).clamp(0.0, 1.0)
        };
        let eased = 1.0 - (1.0 - progress) * (1.0 - progress);
        area.y += RISE * scale * (1.0 - eased);
        let fade = |c: Color| c.with_alpha(c.a * eased);

        let radius = (6.0 * scale).min(area.height * 0.3);
        // A skin that has a `tooltip` style paints it, the ramp and its edges, in place of the box of the theme
        let styled = self.module(shown.key.0).is_some_and(|m| {
            let styles = match (m.ui.skin(), m.ui.skin_renderer()) {
                (Some(pack), _) => &pack.metrics.surface_styles,
                (None, Some(renderer)) => &renderer.surface_styles,
                (None, None) => return false,
            };
            styles.draw(
                canvas,
                "tooltip",
                crate::skin::SurfaceState::Normal,
                area,
                fade(Color::WHITE),
                None,
            )
        });
        canvas.with_opacity(eased, |canvas| {
            if !styled {
                let fill = if appearance.reduce_transparency {
                    theme.floating().with_alpha(1.0)
                } else {
                    theme.floating()
                };
                crate::theme::paint_elevation(
                    canvas,
                    area,
                    radius,
                    fill,
                    crate::theme::Elevation::E2,
                    &theme,
                );
                if appearance.increase_contrast {
                    canvas.stroke_rect(area, radius, 2.0, theme.hairline_strong());
                }
            }
            // The letters go through the scale of the screen as those of a module do, so both are rasterized the same way.
            let at = area.min() / scale + Vec2::splat(PADDING);
            canvas.transformed(Affine2::from_scale(Vec2::splat(scale)), |canvas| {
                canvas.draw_text(&font, &layout, at, TEXT_PX, canvas.text_density(), theme.text);
            });
        });
        self.tooltips.area = Some(area);
    }
}

/// The wrapped text of a tooltip, before it is scaled, and the box it is in, at a pointer, on a screen: under and to the right of the
/// pointer, over it where there is no room under it, always inside the screen with a margin.
fn place(
    font: &Font,
    text: &str,
    point: Vec2,
    screen: Rect,
    scale: f32,
) -> Option<(TextLayout, Rect)> {
    if text.is_empty() || screen.is_empty() {
        return None;
    }
    let room = (screen.width / scale - (MARGIN + PADDING) * 2.0).max(TEXT_PX);
    let layout = even_lines(font, text, TEXT_PX, MAX_WIDTH.min(room), room);
    let size = (layout.size + Vec2::splat(PADDING * 2.0)) * scale;

    let margin = MARGIN * scale;
    let mut top_left = point + OFFSET * scale;
    if top_left.y + size.y > screen.bottom() - margin {
        top_left.y = point.y - ABOVE * scale - size.y;
    }
    top_left.x = top_left
        .x
        .min(screen.right() - margin - size.x)
        .max(screen.x + margin);
    top_left.y = top_left
        .y
        .min(screen.bottom() - margin - size.y)
        .max(screen.y + margin);
    Some((layout, Rect::from_min_size(top_left, size)))
}

/// The text of a tooltip in lines of at most `width`, or in wider ones up to `room` for a long word.
pub(crate) fn even_lines(font: &Font, text: &str, px: f32, width: f32, room: f32) -> TextLayout {
    // As wide as its longest word when that is wider than a tooltip usually is, so a word is never broken in two,
    // never wider than the screen leaves
    let longest = text
        .split_whitespace()
        .map(|w| font.measure(w, px).x)
        .fold(0.0_f32, f32::max);
    let most = width.max(longest).min(room);
    let layout_at = |w: f32| font.shape(text, px).max_width(w).build();
    let mut layout = layout_at(most);
    // The narrowest width that is as few lines as the widest, so the lines come out about even
    let lines = layout.lines.len();
    if lines > 1 {
        let (mut low, mut high) = (longest.min(most), most);
        for _ in 0..8 {
            if high - low <= 2.0 {
                break;
            }
            let middle = (low + high) * 0.5;
            if layout_at(middle).lines.len() > lines {
                low = middle;
            } else {
                high = middle;
            }
        }
        layout = layout_at(high);
    }
    layout
}
