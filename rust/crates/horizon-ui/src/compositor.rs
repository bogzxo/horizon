//! The UI compositor: modules, their order, design-size fitting and pointer/keyboard routing.
//!
//! A [`UiModule`] is a self-contained piece of UI (a HUD, a menu, a dialog): one real [`Ui`]
//! plus a position and scale for the lot, an optional design size and fit, layers that can be
//! hidden, and the in-UI windows ([`WindowPanel`]) that live in it. A [`UiCompositor`] owns the
//! modules in paint order (the last is on top), works out how big a unit of layout is on the
//! screen, turns the window's input into each module's own units and hands the pointer to the
//! topmost module under it.
//!
//! Coordinates are logical pixels with +Y down; a module's local point is
//! `(screen - position * unit) / (scale * unit)`.

mod gestures;
mod retained;
mod tooltip;

use crate::panels::{WindowPanel, tab_pages, window_action};
use crate::{Action, Theme, Ui, WidgetId};
use gestures::{Gestures, Settings};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Origin, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, InputState, MouseButton, Phase, Pointer, PointerKind, Scroll, ScrollUnit};
use horizon_layout::{Style, viewport_bounds};
use retained::Retained;
pub use retained::RetainedFrame;
use std::collections::{HashMap, HashSet};
use tooltip::Tooltips;
pub(crate) use tooltip::even_lines;

/// How a module with a design size is put on a screen that is another shape.
pub use horizon_layout::Fit as UiFit;

/// Where a pointer is parked while a module must not see it.
pub(crate) const OFFSCREEN: Vec2 = Vec2::splat(-1.0e9);

/// Whether that is where a pointer is put that is over nothing, also when a widget that scales handed it on.
pub(crate) fn is_offscreen(at: Vec2) -> bool {
    at.x < OFFSCREEN.x * 0.1
}

/// Handle of a module registered with a [`UiCompositor`]. Stable while the module is
/// registered, whatever its position in the paint order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleId(u64);

/// Which of the window's input a module is offered this update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    pointer: bool,
    keys: bool,
}

/// A self-contained piece of UI. See the [module docs](self).
pub struct UiModule {
    /// The retained widget tree of the module.
    pub ui: Ui,
    /// A disabled module is neither updated, drawn nor hit by the pointer.
    pub enabled: bool,
    /// Whether the pointer and keyboard reach the module. Off, it is only looked at.
    pub interactive: bool,
    /// Where the module is, in units of its layout.
    pub position: Vec2,
    /// Scales the whole module; components keep their places relative to the screen.
    pub scale: Vec2,
    /// The screen the module was designed for, in units of its layout.
    pub design_size: Option<Vec2>,
    /// How a module with a [`design_size`](Self::design_size) is put on a screen of another shape.
    pub fit: UiFit,
    /// The screen the module is laid out against, in its own space (an editor showing a
    /// layout made for another resolution). `None` for whatever the compositor's screen is.
    pub viewport: Option<Rect>,
    /// Cuts everything in the module off at a rectangle of its own space.
    pub clip: Option<Rect>,
    /// Draws a box around [`frame`](Self::frame) in this colour, over everything.
    pub frame_color: Option<Color>,
    /// A backing surface for a designer artboard; content paints above it.
    pub frame_background: Option<Color>,
    /// The name it was registered under, for [`UiCompositor::create_named`].
    pub name: Option<String>,
    /// Whether [`UiCompositor::draw_retained`] keeps what the module painted while nothing in it changes. Off for
    /// a module whose look changes without a widget asking for a redraw, it is painted every frame.
    pub retained: bool,
    unit_scale: f32,
    frame: Rect,
    input: InputState,
    had_pointer: bool,
    layer_of: Vec<(WidgetId, String)>,
    hidden_layers: Vec<String>,
    forced_hidden: HashSet<WidgetId>,
    tab_hidden: HashSet<WidgetId>,
    next_z: i32,
    saved_styles: HashMap<WidgetId, Style>,
    minimized: Vec<WidgetId>,
    outgoing: Vec<(WidgetId, Action)>,
    over_ui: bool,
}

impl Default for UiModule {
    fn default() -> Self {
        Self::new()
    }
}

impl UiModule {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ui: Ui::new(),
            enabled: true,
            interactive: true,
            position: Vec2::ZERO,
            scale: Vec2::ONE,
            design_size: None,
            fit: UiFit::Contain,
            viewport: None,
            clip: None,
            frame_color: None,
            frame_background: None,
            name: None,
            retained: true,
            unit_scale: 1.0,
            frame: Rect::ZERO,
            input: InputState::default(),
            had_pointer: false,
            layer_of: Vec::new(),
            hidden_layers: Vec::new(),
            forced_hidden: HashSet::new(),
            tab_hidden: HashSet::new(),
            next_z: 0,
            saved_styles: HashMap::new(),
            minimized: Vec::new(),
            outgoing: Vec::new(),
            over_ui: false,
        }
    }

    /// How many units of the screen a unit of the layout comes to right now.
    #[must_use]
    pub fn unit_scale(&self) -> f32 {
        self.unit_scale
    }

    /// The rectangle (in the module's own units) the components were laid out in last: the
    /// screen as the module sees it, or for a contained design the design in the middle of it.
    #[must_use]
    pub fn frame(&self) -> Rect {
        self.frame
    }

    /// Whether the pointer is over something of the module that takes it (not counting
    /// groups of widgets that paint nothing).
    #[must_use]
    pub fn is_pointer_over(&self) -> bool {
        self.over_ui
    }

    fn total_scale(&self) -> Vec2 {
        (self.scale * self.unit_scale).max(Vec2::splat(1.0e-4))
    }

    /// Turns a point of the screen into the space the components are laid out in.
    #[must_use]
    pub fn to_local(&self, point: Vec2) -> Vec2 {
        (point - self.position * self.unit_scale) / self.total_scale()
    }

    /// Turns a point in the space the components are laid out in into the screen's.
    #[must_use]
    pub fn to_screen(&self, point: Vec2) -> Vec2 {
        point * self.total_scale() + self.position * self.unit_scale
    }

    // ---- layers ---------------------------------------------------------------------

    /// Put a widget (and so everything inside it) on a named layer; an empty name takes it off.
    pub fn set_layer(&mut self, id: WidgetId, layer: &str) {
        self.layer_of.retain(|(w, _)| *w != id);
        if !layer.is_empty() {
            self.layer_of.push((id, layer.to_owned()));
        }
        self.apply_layers();
    }

    /// The layer a widget is on, empty for none.
    #[must_use]
    pub fn layer_of(&self, id: WidgetId) -> &str {
        self.layer_of
            .iter()
            .find(|(w, _)| *w == id)
            .map_or("", |(_, l)| l.as_str())
    }

    /// Every layer the widgets of the module name, in the order they were first named.
    #[must_use]
    pub fn layers(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (_, layer) in &self.layer_of {
            if !out.contains(&layer.as_str()) {
                out.push(layer);
            }
        }
        out
    }

    /// The layers that are hidden right now.
    #[must_use]
    pub fn hidden_layers(&self) -> &[String] {
        &self.hidden_layers
    }

    /// Whether a layer is hidden. One that nobody has hidden is not, whether anything is on it or not.
    #[must_use]
    pub fn is_layer_hidden(&self, layer: &str) -> bool {
        self.hidden_layers.iter().any(|l| l == layer)
    }

    /// Shows or hides everything on a layer. What is hidden this way is neither drawn nor hit.
    /// Nothing about the widgets themselves changes: one the program hid itself stays hidden
    /// when its layer is shown.
    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        if layer.is_empty() || visible == !self.is_layer_hidden(layer) {
            return;
        }
        if visible {
            self.hidden_layers.retain(|l| l != layer);
        } else {
            self.hidden_layers.push(layer.to_owned());
        }
        self.apply_layers();
    }

    /// Shows every layer again.
    pub fn show_all_layers(&mut self) {
        self.hidden_layers.clear();
        self.apply_layers();
    }

    /// Drop everything the module remembers about a widget that was removed from the [`Ui`].
    pub fn forget_widget(&mut self, id: WidgetId) {
        self.layer_of.retain(|(w, _)| *w != id);
        self.forced_hidden.remove(&id);
        self.tab_hidden.remove(&id);
        self.saved_styles.remove(&id);
        self.minimized.retain(|w| *w != id);
    }

    fn apply_layers(&mut self) {
        for (id, layer) in &self.layer_of {
            if self.hidden_layers.iter().any(|l| l == layer) {
                if self.ui.is_visible(*id) && self.forced_hidden.insert(*id) {
                    self.ui.set_visible(*id, false);
                }
            } else if self.forced_hidden.remove(id) && !self.tab_hidden.contains(id) {
                self.ui.set_visible(*id, true);
            }
        }
    }

    /// Shows the page of every [`TabPanel`](crate::panels::TabPanel) that is selected and
    /// hides the others. A page the program hid itself, or a layer did, is left as it is
    /// until it is selected.
    fn sync_tab_pages(&mut self) {
        let mut stack: Vec<WidgetId> = self.ui.roots().to_vec();
        let mut tabs = Vec::new();
        while let Some(id) = stack.pop() {
            if let Some(children) = self.ui.children(id) {
                stack.extend_from_slice(children);
            }
            if let Some(found) = tab_pages(&self.ui, id) {
                tabs.push(found);
            }
        }
        for (pages, selected) in tabs {
            for (index, page) in pages.into_iter().enumerate() {
                if index == selected {
                    if self.tab_hidden.remove(&page) && !self.forced_hidden.contains(&page) {
                        self.ui.set_visible(page, true);
                    }
                } else if self.ui.is_visible(page) && self.tab_hidden.insert(page) {
                    self.ui.set_visible(page, false);
                }
            }
        }
    }

    // ---- windows --------------------------------------------------------------------

    /// Put a window in front of its siblings.
    pub fn bring_to_front(&mut self, id: WidgetId) {
        self.next_z = self.next_z.saturating_add(1);
        self.ui.set_z(id, self.next_z);
    }

    /// Show a window that was minimised, in front.
    pub fn restore_window(&mut self, id: WidgetId) {
        self.minimized.retain(|w| *w != id);
        if let Some(window) = self.ui.window_mut(id) {
            // One that was closed pops in again; one that was only minimised is open already.
            window.open();
        }
        self.ui.set_visible(id, true);
        self.bring_to_front(id);
    }

    /// The windows that were minimised and not restored yet.
    #[must_use]
    pub fn minimized_windows(&self) -> &[WidgetId] {
        &self.minimized
    }

    /// Turn a window's own requests (move, resize, front, maximise, restore, minimise, close)
    /// into changes of its style, and queue every action for [`drain_actions`](Self::drain_actions).
    fn process_actions(&mut self) {
        let actions: Vec<(WidgetId, Action)> = self.ui.drain_actions().collect();
        for (id, action) in actions {
            let Action::Custom(name) = &action else {
                self.outgoing.push((id, action));
                continue;
            };
            if self.ui.window(id).is_none() {
                self.outgoing.push((id, action));
                continue;
            }
            match name.as_str() {
                window_action::MOVE => {
                    let delta = self.ui.window_mut(id).and_then(WindowPanel::take_move);
                    if let (Some(delta), Some(style)) = (delta, self.ui.style_mut(id)) {
                        style.position += delta;
                        self.ui.follow_window_pointer(id);
                    }
                    continue;
                }
                window_action::RESIZE => {
                    let wanted = self.ui.window_mut(id).and_then(WindowPanel::take_resize);
                    let old = self.ui.bounds(id).map_or(Vec2::ZERO, Rect::size);
                    if let (Some(size), Some(style)) = (wanted, self.ui.style_mut(id)) {
                        // The top left corner stays where it is, whichever point of it the window hangs off.
                        let pivot = style.pivot.unwrap_or(style.anchor).factor();
                        style.position += (size - old) * pivot;
                        style.size = size;
                        self.ui.follow_window_pointer(id);
                    }
                    continue;
                }
                window_action::FRONT => {
                    self.bring_to_front(id);
                    continue;
                }
                // A window that sinks away stays up until it says it has gone.
                window_action::CLOSE => {
                    let leaving = self.ui.window(id).is_some_and(WindowPanel::is_leaving);
                    if !leaving {
                        self.ui.set_visible(id, false);
                    }
                }
                window_action::CLOSED => self.ui.set_visible(id, false),
                window_action::MINIMIZE => {
                    self.ui.set_visible(id, false);
                    if !self.minimized.contains(&id) {
                        self.minimized.push(id);
                    }
                }
                window_action::MAXIMIZE => self.maximize(id),
                window_action::RESTORE => self.unmaximize(id),
                _ => {}
            }
            self.outgoing.push((id, action));
        }
        self.refit_maximized();
    }

    fn maximize(&mut self, id: WidgetId) {
        let frame = self.frame;
        let Some(style) = self.ui.style_mut(id) else {
            return;
        };
        self.saved_styles.entry(id).or_insert(*style);
        style.anchor = Origin::TopLeft;
        style.pivot = Some(Origin::TopLeft);
        style.position = frame.min();
        style.size = frame.size();
    }

    fn unmaximize(&mut self, id: WidgetId) {
        if let (Some(saved), Some(style)) = (self.saved_styles.remove(&id), self.ui.style_mut(id)) {
            *style = saved;
        }
    }

    /// A maximised window follows the frame as the screen changes shape.
    fn refit_maximized(&mut self) {
        let frame = self.frame;
        let ids: Vec<WidgetId> = self.saved_styles.keys().copied().collect();
        for id in ids {
            let maximized = self.ui.window(id).is_some_and(WindowPanel::is_maximized);
            if !maximized {
                continue;
            }
            if self
                .ui
                .style(id)
                .is_some_and(|style| style.position != frame.min() || style.size != frame.size())
                && let Some(style) = self.ui.style_mut(id)
            {
                style.position = frame.min();
                style.size = frame.size();
            }
        }
    }

    /// What the module's widgets reported since this was last called, with the windows' own
    /// requests (move, resize, front) already applied and left out.
    pub fn drain_actions(&mut self) -> Vec<(WidgetId, Action)> {
        std::mem::take(&mut self.outgoing)
    }

    // ---- update / paint -------------------------------------------------------------

    /// Works out how big a unit of the layout is on this screen, before the pointer is routed.
    fn fit_to(&mut self, screen: Rect, ui_scale: f32, user_scale: f32) {
        self.unit_scale = match (self.viewport, self.design_size) {
            (None, Some(design)) if design.x > 0.0 && design.y > 0.0 && !screen.is_empty() => {
                // Just fits, whichever way round the screen is, then as big as the player likes.
                let fitted = viewport_bounds(design, screen.size(), UiFit::Contain);
                (fitted.width / design.x * user_scale).max(0.01)
            }
            _ => ui_scale,
        };
    }

    fn convert(&self, event: &InputEvent, scroll_speed: f32) -> InputEvent {
        match event {
            InputEvent::Pointer(p) => InputEvent::Pointer(Pointer {
                position: self.to_local(p.position),
                ..*p
            }),
            InputEvent::MouseMotion(d) => InputEvent::MouseMotion(*d / self.total_scale()),
            InputEvent::Swipe(d) => InputEvent::Swipe(*d / self.total_scale()),
            InputEvent::Scroll(s) => {
                let delta = match s.unit {
                    ScrollUnit::Pixels => s.delta / self.total_scale(),
                    _ => s.delta * scroll_speed,
                };
                InputEvent::Scroll(Scroll { delta, ..*s })
            }
            other => other.clone(),
        }
    }

    /// Whether a screen point is over something of the module that takes the pointer, by the
    /// current fitted layout. A group that paints nothing ([`Panel`](crate::panels::Panel) without a backdrop)
    /// lets the pointer through to what is behind it, as a layout's panels do.
    fn probe(&self, screen_point: Vec2) -> bool {
        if !self.enabled || !self.interactive {
            return false;
        }
        let point = self.to_local(screen_point);
        self.ui.hit_test(point).is_some()
            || self.ui.grip_at(point).is_some()
            || self.ui.has_open_overlay()
    }

    /// Whether a widget scrolls when it is dragged or when the middle button is pressed on it, as the widget
    /// says itself ([`crate::Widget::accepts_scroll`]). A press on one waits for a finger to say what it means.
    fn is_scroller(&self, id: WidgetId) -> bool {
        self.ui.accepts_scroll(id)
    }

    /// The widgets a screen point is on, the one on top first, empty when it is over nothing that takes it.
    fn chain_at(&self, screen_point: Vec2) -> Vec<WidgetId> {
        let mut chain = Vec::new();
        if !self.enabled || !self.interactive {
            return chain;
        }
        let mut current = self.ui.hit_test(self.to_local(screen_point));
        while let Some(id) = current {
            chain.push(id);
            current = self.ui.parent(id);
        }
        chain
    }

    /// Whether the topmost thing of the module under a screen point is, or is inside of, something
    /// that scrolls. `None` when the module has nothing there.
    fn scrolls_at(&self, screen_point: Vec2) -> Option<bool> {
        let chain = self.chain_at(screen_point);
        if chain.is_empty() {
            return None;
        }
        Some(chain.iter().any(|id| self.is_scroller(*id)))
    }

    fn prepare_layout(&mut self, screen: Rect) {
        if !self.enabled {
            return;
        }
        self.apply_layers();

        // The screen as the module sees it once its own scale and that of the whole UI are
        // taken out, so that scaled back up it covers the real screen exactly.
        let total = self.total_scale();
        let seen = self
            .viewport
            .unwrap_or_else(|| Rect::from_corners(screen.min() / total, screen.max() / total));
        // A contained design is its own size whatever the screen, in the middle of it. On an
        // ultrawide the sides are left alone instead of the menu dragged out to the edges.
        self.frame = match self.design_size {
            Some(design) if design.x > 0.0 && design.y > 0.0 && self.fit == UiFit::Contain => {
                Rect::from_min_size(seen.center() - design * 0.5, design)
            }
            _ => seen,
        };

        self.sync_tab_pages();
        self.refit_maximized();
        self.ui.begin_layout_tick();
        self.ui.prepare_layout(self.frame);
    }

    fn update(&mut self, events: &[Event], mouse: Vec2, dt: f32, route: Route, scroll_speed: f32) {
        if !self.enabled {
            return;
        }
        let route = Route {
            pointer: route.pointer && self.interactive,
            keys: route.keys && self.interactive,
        };
        let capturing = self.ui.captured().is_some();
        let pointer_in = route.pointer || (capturing && self.interactive);

        self.input.end_frame();
        for e in events {
            let delivered = match &e.event {
                // Everything that is done with the pointer or on the surface under it: it goes where
                // the pointer is, or to the module that has hold of it
                InputEvent::Pointer(_)
                | InputEvent::MouseMotion(_)
                | InputEvent::Scroll(_)
                | InputEvent::Magnify(_)
                | InputEvent::SmartMagnify
                | InputEvent::Swipe(_)
                | InputEvent::Rotate(_)
                | InputEvent::Pressure { .. }
                | InputEvent::ForceClick => pointer_in,
                InputEvent::Focus(_) | InputEvent::Modifiers(_) => self.interactive,
                _ => route.keys,
            };
            if !delivered {
                continue;
            }
            self.input.mouse = self.to_local(e.mouse);
            let converted = self.convert(&e.event, scroll_speed);
            self.input.push_at(e.time, converted);
        }
        if self.had_pointer && !pointer_in {
            // The pointer went to another module: let go of hover here.
            self.input.push(InputEvent::Pointer(Pointer::mouse(
                Phase::Move,
                OFFSCREEN,
                horizon_input::MouseButton::Unknown,
            )));
        }
        self.had_pointer = pointer_in;
        self.input.mouse = if pointer_in {
            self.to_local(mouse)
        } else {
            OFFSCREEN
        };

        self.ui.update_prepared(&self.input, self.frame, dt);

        self.process_actions();
        self.sync_tab_pages();
        self.ui.prepare_layout(self.frame);
    }

    fn draw(&mut self, canvas: &mut Canvas) {
        if !self.enabled {
            return;
        }
        let total = self.total_scale();
        let matrix =
            Affine2::from_scale_angle_translation(total, 0.0, self.position * self.unit_scale);
        let density = self.unit_scale * self.scale.max_element().max(1.0e-4);
        let frame = self.frame;
        let backing = self
            .frame_background
            .map(|c| (self.viewport.unwrap_or(frame), c));
        let outline = self.frame_color.map(|c| (frame, self.viewport, c));
        let clip = self.clip;
        let ui = &mut self.ui;
        canvas.transformed(matrix, |canvas| {
            let mut paint = |canvas: &mut Canvas| {
                if let Some((rect, color)) = backing {
                    canvas.fill_rect(rect, color);
                }
                ui.draw(canvas, density);
                if let Some((rect, screen, color)) = outline {
                    let width = 2.0 / total.x;
                    canvas.stroke_rect(rect, 0.0, width, color);
                    if let Some(screen) = screen.filter(|s| *s != rect) {
                        canvas.stroke_rect(
                            screen,
                            0.0,
                            width * 0.5,
                            color.with_alpha(color.a * 0.4),
                        );
                    }
                }
            };
            match clip {
                Some(rect) => canvas.clipped(rect, paint),
                None => paint(canvas),
            }
        });
    }
}

/// The modules of a program in paint order, and what is common to all of them.
pub struct UiCompositor {
    locale: crate::localization::Locale,
    active_locale: crate::localization::Locale,
    modules: Vec<(ModuleId, UiModule)>,
    next_id: u64,
    theme: Theme,
    font: Font,
    /// The size of the screen the UI was laid out for. Set, the whole UI is scaled so that a
    /// screen of that size just fits into the real one. Left unset the UI is laid out
    /// against the screen as it is, a unit per pixel.
    pub design_size: Option<Vec2>,
    /// Makes the whole UI bigger or smaller by a factor, on top of design size and display scale.
    pub scale: f32,
    /// How much bigger the screen the window is on wants things drawn (1.5 at 150%). Ignored
    /// when there is a [`design_size`](Self::design_size).
    pub display_scale: f32,
    /// The fewest units of layout the short side of the screen may have, which caps
    /// [`display_scale`](Self::display_scale) when [`caps_display_scale`](Self::caps_display_scale).
    pub minimum_short_edge: f32,
    /// Whether the display scale is capped (a phone or tablet), a desktop is left as the system scales it.
    pub caps_display_scale: bool,
    /// Mouse-wheel distance for content scrolling.
    pub scroll_speed: f32,
    /// How far a finger goes before a press is a drag, in the window's pixels at a display scale of
    /// one (the display scale makes it bigger). A tap that wobbles a few pixels is still a tap.
    pub touch_slop: f32,
    /// How long a finger holds still for what a right click does, in seconds.
    pub long_press_time: f32,
    /// How quickly a scroll that was let go of mid swipe slows down, a share of its speed every second.
    pub fling_friction: f32,
    /// Makes middle-button autoscroll faster or slower (0.25 to 5).
    pub middle_scroll_speed: f32,
    /// Whether tooltips come up at all.
    pub tooltips_enabled: bool,
    /// How long the pointer rests on something before its tooltip comes up, in seconds. A longer time is the
    /// accessible one for a user who does not want text appearing under a pointer that merely passes.
    pub tooltip_delay: f32,
    /// How long a tooltip that is up waits for the pointer to come back to it or to its box, in seconds.
    pub tooltip_grace: f32,
    ui_scale: f32,
    screen: Rect,
    gestures: Gestures,
    pointer_at: Vec2,
    last_mouse: Vec2,
    /// The last press and the module it went to, until it is let go.
    pressed_module: Option<(PointerKind, u64, MouseButton, ModuleId)>,
    tooltips: Tooltips,
    retained: Retained,
    // Restore only live handles after the last modal in another module closes.
    suspended_focus: Vec<(ModuleId, ModuleId, WidgetId)>,
}

impl Default for UiCompositor {
    fn default() -> Self {
        Self::new()
    }
}

impl UiCompositor {
    /// Bind a game language to all modules, including retained layers.
    pub fn set_locale(&mut self, locale: Option<crate::localization::LocaleSnapshot>) {
        self.locale.game = locale;
        self.sync_locale();
    }
    /// Look up this UI's own translations before the game dictionary.
    pub fn set_strings(&mut self, strings: Option<crate::localization::LocaleSnapshot>) {
        self.locale.strings = strings;
        self.sync_locale();
    }
    pub fn resolve_text<'a>(&'a self, text: &'a str) -> &'a str {
        self.active_locale.resolve_text(text)
    }
    fn sync_locale(&mut self) -> crate::localization::Guard {
        let next = self.locale.over(&crate::localization::current());
        let scope = next.enter();
        if !self.active_locale.same(&next) {
            self.active_locale = next;
            for (_, module) in &mut self.modules {
                module.ui.sync_locale();
            }
        }
        scope
    }

    #[must_use]
    pub fn new() -> Self {
        Self {
            locale: Default::default(),
            active_locale: Default::default(),
            modules: Vec::new(),
            next_id: 1,
            theme: Theme::default(),
            font: Font::default(),
            design_size: None,
            scale: 1.0,
            display_scale: 1.0,
            minimum_short_edge: 720.0,
            caps_display_scale: false,
            scroll_speed: 1.0,
            touch_slop: 10.0,
            long_press_time: 0.5,
            fling_friction: 4.0,
            middle_scroll_speed: 1.0,
            tooltips_enabled: true,
            tooltip_delay: tooltip::DELAY,
            tooltip_grace: tooltip::GRACE,
            ui_scale: 1.0,
            screen: Rect::ZERO,
            gestures: Gestures::default(),
            pointer_at: Vec2::ZERO,
            last_mouse: Vec2::ZERO,
            pressed_module: None,
            tooltips: Tooltips::default(),
            retained: Retained::default(),
            suspended_focus: Vec::new(),
        }
    }

    /// How much bigger than it was laid out the UI is drawn right now: [`scale`](Self::scale)
    /// times whatever fitting the design size comes to, times the display scale.
    #[must_use]
    pub fn ui_scale(&self) -> f32 {
        self.ui_scale
    }

    /// The screen of the last update.
    #[must_use]
    pub fn screen(&self) -> Rect {
        self.screen
    }

    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Switch the theme of every module, present and future.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        for (_, module) in &mut self.modules {
            module.ui.set_theme(theme);
        }
    }

    #[must_use]
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// Switch the font of every module, present and future.
    pub fn set_font(&mut self, font: Font) {
        for (_, module) in &mut self.modules {
            module.ui.font = font.clone();
        }
        self.font = font;
    }

    // ---- modules --------------------------------------------------------------------

    fn register(&mut self, mut module: UiModule) -> ModuleId {
        let _language = self.active_locale.enter();
        module.ui.sync_locale();
        let id = ModuleId(self.next_id);
        self.next_id += 1;
        module.ui.set_theme(self.theme);
        module.ui.set_scales(
            self.ui_scale * module.scale.max_element(),
            self.display_scale,
        );
        module.ui.font = self.font.clone();
        self.modules.push((id, module));
        id
    }

    /// Create an empty module on top of the others.
    pub fn create_module(&mut self) -> ModuleId {
        self.register(UiModule::new())
    }

    /// The module registered under `name`, created on top when there is none. A program that
    /// builds its menu twice gets the same module back and reuses it.
    pub fn create_named(&mut self, name: &str) -> ModuleId {
        if let Some(id) = self.find_module(name) {
            return id;
        }
        let mut module = UiModule::new();
        module.name = Some(name.to_owned());
        self.register(module)
    }

    /// Register a module somebody built, on top.
    pub fn add_module(&mut self, module: UiModule) -> ModuleId {
        self.register(module)
    }

    #[must_use]
    pub fn find_module(&self, name: &str) -> Option<ModuleId> {
        self.modules
            .iter()
            .find(|(_, m)| m.name.as_deref() == Some(name))
            .map(|(id, _)| *id)
    }

    #[must_use]
    pub fn module(&self, id: ModuleId) -> Option<&UiModule> {
        self.modules.iter().find(|(i, _)| *i == id).map(|(_, m)| m)
    }

    pub fn module_mut(&mut self, id: ModuleId) -> Option<&mut UiModule> {
        self.modules
            .iter_mut()
            .find(|(i, _)| *i == id)
            .map(|(_, m)| m)
    }

    /// The modules, bottom first.
    pub fn modules(&self) -> impl Iterator<Item = (ModuleId, &UiModule)> {
        self.modules.iter().map(|(id, m)| (*id, m))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.modules.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    /// Where a module is in the paint order, 0 being the bottom.
    #[must_use]
    pub fn order_of(&self, id: ModuleId) -> Option<usize> {
        self.modules.iter().position(|(i, _)| *i == id)
    }

    /// Move a module to a place in the paint order (clamped); false for one that isn't registered.
    pub fn set_order(&mut self, id: ModuleId, index: usize) -> bool {
        let Some(from) = self.order_of(id) else {
            return false;
        };
        let entry = self.modules.remove(from);
        let to = index.min(self.modules.len());
        self.modules.insert(to, entry);
        true
    }

    pub fn bring_to_front(&mut self, id: ModuleId) -> bool {
        self.set_order(id, usize::MAX)
    }

    pub fn send_to_back(&mut self, id: ModuleId) -> bool {
        self.set_order(id, 0)
    }

    /// Replace a registered module in place, keeping its handle and its place in the order.
    /// The retired module is returned disabled; `None` (and the replacement is dropped) for
    /// a handle that isn't registered.
    pub fn replace_module(&mut self, id: ModuleId, mut replacement: UiModule) -> Option<UiModule> {
        let theme = self.theme;
        let font = self.font.clone();
        let slot = self.modules.iter_mut().find(|(i, _)| *i == id)?;
        replacement.ui.set_theme(theme);
        replacement.ui.set_scales(
            self.ui_scale * replacement.scale.max_element(),
            self.display_scale,
        );
        replacement.ui.font = font;
        let mut retired = std::mem::replace(&mut slot.1, replacement);
        retired.ui.cancel_capture();
        retired.enabled = false;
        self.retained.forget(id);
        Some(retired)
    }

    /// Unregister a module and hand it back.
    pub fn remove_module(&mut self, id: ModuleId) -> Option<UiModule> {
        let at = self.order_of(id)?;
        self.retained.forget(id);
        let mut m = self.modules.remove(at).1;
        m.ui.cancel_capture();
        Some(m)
    }

    // ---- update / paint -------------------------------------------------------------

    /// Whether the pointer is over something of the UI (not counting groups that paint
    /// nothing), as of the last update.
    #[must_use]
    pub fn is_pointer_over_ui(&self) -> bool {
        self.modules
            .iter()
            .any(|(_, m)| m.enabled && m.interactive && m.over_ui)
    }

    /// The topmost module the pointer is over, as of the last update.
    #[must_use]
    pub fn pointer_owner(&self) -> Option<ModuleId> {
        self.modules
            .iter()
            .rev()
            .find(|(_, m)| m.enabled && m.interactive && m.ui.captured().is_some())
            .or_else(|| {
                self.modules
                    .iter()
                    .rev()
                    .find(|(_, m)| m.enabled && m.interactive && m.over_ui)
            })
            .map(|(id, _)| *id)
    }

    fn modal_owner(&self) -> Option<ModuleId> {
        self.modules
            .iter()
            .rev()
            .find(|(_, m)| m.enabled && m.interactive && m.ui.topmost_modal().is_some())
            .map(|(id, _)| *id)
    }
    fn sync_modal_owner(&mut self) -> Option<ModuleId> {
        let modal = self.modal_owner();
        while let Some(&(owner, previous, widget)) = self.suspended_focus.last() {
            if self
                .module(owner)
                .is_some_and(|m| m.enabled && m.interactive && m.ui.topmost_modal().is_some())
            {
                break;
            }
            self.suspended_focus.pop();
            if modal.is_none_or(|id| id == previous)
                && let Some(m) = self
                    .module_mut(previous)
                    .filter(|m| m.enabled && m.interactive)
            {
                m.ui.set_keyboard_focus(Some(widget));
            }
        }
        if let Some(owner) = modal {
            for (id, m) in self.modules.iter_mut().rev() {
                if *id == owner || !m.enabled || !m.interactive {
                    continue;
                }
                if let Some(widget) = m.ui.focused() {
                    if self
                        .suspended_focus
                        .last()
                        .is_none_or(|entry| entry.0 != owner)
                    {
                        self.suspended_focus.push((owner, *id, widget));
                    }
                    m.ui.set_keyboard_focus(None);
                }
                m.ui.cancel_capture();
            }
        }
        modal
    }
    pub fn focus_next(&mut self) -> Option<(ModuleId, WidgetId)> {
        self.traverse(false)
    }
    pub fn focus_previous(&mut self) -> Option<(ModuleId, WidgetId)> {
        self.traverse(true)
    }
    fn traverse(&mut self, reverse: bool) -> Option<(ModuleId, WidgetId)> {
        let modal = self.sync_modal_owner();
        let mut stops = Vec::new();
        let mut focus = None;
        for (id, m) in self.modules.iter().rev() {
            if !m.enabled || !m.interactive || modal.is_some_and(|v| v != *id) {
                continue;
            }
            if focus.is_none() {
                focus = m.ui.focused().map(|w| (*id, w));
            }
            stops.extend(m.ui.tab_stops().into_iter().map(|w| (*id, w)));
        }
        // The widget with the keyboard may have somewhere of its own to send it
        if let Some((owner, _)) = focus
            && let Some((_, m)) = self.modules.iter_mut().find(|(id, _)| *id == owner)
            && m.ui.tab_redirect(reverse)
            && let Some(widget) = m.ui.focused()
        {
            return Some((owner, widget));
        }
        if stops.is_empty() {
            return None;
        }
        if reverse {
            stops.reverse();
        }
        let index = stops
            .iter()
            .position(|p| Some(*p) == focus)
            .map_or(0, |n| (n + 1) % stops.len());
        let (owner, widget) = stops[index];
        for (id, m) in &mut self.modules {
            if *id == owner {
                m.ui.tab_focus(widget);
            } else if m.ui.focused().is_some() {
                m.ui.set_keyboard_focus(None);
            }
        }
        Some((owner, widget))
    }

    /// The module that has the keyboard focus, if any.
    #[must_use]
    pub fn focus_owner(&self) -> Option<ModuleId> {
        self.modules
            .iter()
            .rev()
            .find(|(_, m)| m.enabled && m.interactive && m.ui.focused().is_some())
            .map(|(id, _)| *id)
    }

    /// Turn a point of the screen into a module's own units.
    #[must_use]
    pub fn to_local(&self, id: ModuleId, point: Vec2) -> Option<Vec2> {
        self.module(id).map(|m| m.to_local(point))
    }

    /// Whether any module wants another frame, and after how many seconds at the soonest.
    #[must_use]
    pub fn needs_redraw(&self) -> bool {
        self.gestures.active()
            || self.tooltips.changed
            || self.tooltip_due().is_some_and(|due| due <= 0.0)
            || self
                .modules
                .iter()
                .any(|(_, m)| m.enabled && m.ui.needs_redraw())
    }

    /// Whether a finger is scrolling something right now, rather than pressing what it went down on.
    #[must_use]
    pub fn is_touch_panning(&self) -> bool {
        self.gestures.is_touch_panning()
    }

    /// Where middle-button autoscroll began (in screen pixels) while it is on.
    #[must_use]
    pub fn auto_scroll_origin(&self) -> Option<Vec2> {
        self.modules.iter().rev().find_map(|(_, module)| {
            module
                .enabled
                .then(|| module.ui.autoscroll_origin())
                .flatten()
                .map(|point| module.to_screen(point))
        })
    }

    /// Whether a screen point is on something that scrolls, in the topmost module that has anything there.
    #[must_use]
    pub fn scrolls_at(&self, point: Vec2) -> bool {
        scroller_under(&self.modules, point)
    }

    #[must_use]
    pub fn redraw_after_seconds(&self) -> Option<f32> {
        self.modules
            .iter()
            .filter(|(_, m)| m.enabled)
            .filter_map(|(_, m)| m.ui.redraw_after_seconds())
            .chain(self.tooltip_due())
            .reduce(f32::min)
    }

    /// Take all requests for one more display-paced frame.
    pub fn take_smooth_requested(&mut self) -> bool {
        let mut requested = false;
        for (_, module) in &mut self.modules {
            let smooth = module.ui.take_smooth_requested();
            requested |= module.enabled && smooth;
        }
        requested
    }

    /// Every module's pending actions, bottom module first.
    pub fn drain_actions(&mut self) -> Vec<(ModuleId, WidgetId, Action)> {
        let mut out = Vec::new();
        for (id, module) in &mut self.modules {
            out.extend(module.drain_actions().into_iter().map(|(w, a)| (*id, w, a)));
        }
        out
    }

    /// Lay every module out against `screen` and route this frame's input: the pointer goes to
    /// the topmost module it was over last update (or the one holding a drag), the keyboard to
    /// the modal, captured or focused module, falling back to the frontmost module with tab stops.
    pub fn update(&mut self, input: &InputState, screen: Rect, dt: f32) {
        let _language = self.sync_locale();
        self.screen = screen;

        // Worked out before anything uses it: the pointer is scaled the way the layout is.
        let fit = match self.design_size {
            Some(design) if design.x > 0.0 && design.y > 0.0 && !screen.is_empty() => {
                viewport_bounds(design, screen.size(), UiFit::Contain).width / design.x
            }
            _ => 1.0,
        };
        let mut display = if self.design_size.is_some() {
            1.0
        } else {
            self.display_scale.max(1.0e-3)
        };
        // A small, dense screen is small in its own units: give as much as it takes to keep
        // the short side at the minimum, never less than 1.
        if display > 1.0
            && self.caps_display_scale
            && self.minimum_short_edge > 0.0
            && !screen.is_empty()
        {
            display = display
                .min(screen.width.min(screen.height) / self.minimum_short_edge)
                .max(1.0);
        }
        self.ui_scale = (fit * self.scale * display).max(0.01);

        let (ui_scale, user_scale) = (self.ui_scale, self.scale);
        for (_, module) in &mut self.modules {
            module.fit_to(screen, ui_scale, user_scale);
            module
                .ui
                .set_scales(module.total_scale().max_element(), self.display_scale);
            module.prepare_layout(screen);
        }

        // Translate touch gestures before dispatching to each module.
        let settings = Settings {
            slop: self.touch_slop.max(0.0) * self.display_scale.max(1.0),
            long_press: self.long_press_time.max(0.0),
            friction: self.fling_friction.max(0.0),
        };
        let modules = &self.modules;
        let mut events = self.gestures.process(
            input,
            dt,
            settings,
            &|point| scroller_under(modules, point),
            &|point| {
                modules
                    .iter()
                    .rev()
                    .find(|(_, m)| m.probe(point))
                    .and_then(|(id, m)| {
                        let widget = m.ui.hit_test(m.to_local(point))?;
                        Some((*id, widget, m.ui.accepts_text(widget)))
                    })
            },
        );
        if let Some(mut event) = self.gestures.take_context() {
            let modal = self.modal_owner();
            let has_tip = self.hold_has_tooltip(event.mouse);
            if let Some((_, module)) =
                self.modules.iter_mut().rev().find(|(id, m)| {
                    modal.map_or_else(|| m.probe(event.mouse), |owner| *id == owner)
                })
            {
                event.mouse = module.to_local(event.mouse);
                event.event = module.convert(&event.event, self.scroll_speed);
                if module.ui.offer_context(&event) {
                    self.gestures.consume_hold(false);
                } else if has_tip {
                    module.ui.cancel_capture();
                    self.gestures.consume_hold(true);
                }
            }
        }

        // Where the pointer is: the last thing that moved it, a finger that is up is over nothing
        let moved = events.iter().rev().find_map(|e| match &e.event {
            InputEvent::Pointer(p) => Some(p.position),
            _ => None,
        });
        let mouse = moved.unwrap_or(if input.mouse != self.last_mouse {
            input.mouse
        } else {
            self.pointer_at
        });
        self.last_mouse = input.mouse;
        self.pointer_at = mouse;
        let mouse = if input.is_pointer_away() || (moved.is_none() && self.gestures.pointer_hidden()) {
            OFFSCREEN
        } else {
            mouse
        };

        // Where the pointer is is looked at against the layout on screen, for every module.
        for (_, module) in &mut self.modules {
            module.over_ui = module.probe(mouse);
        }
        // A dismissed popup can be gone by the time the release arrives in another module.
        events.retain(|event| {
            let InputEvent::Pointer(pointer) = &event.event else {
                return true;
            };
            let mut blocked = false;
            if let Some((kind, id, button, pressed)) = self.pressed_module
                && pointer.phase == Phase::Up
                && (kind, id, button) == (pointer.kind, pointer.id, pointer.button)
            {
                self.pressed_module = None;
                // A window that closed with the press doesn't leave the release to what was behind it.
                let there = |(id, m): &(ModuleId, UiModule)| *id == pressed && m.enabled && m.interactive;
                blocked = !self.modules.iter().any(there);
            }
            for (_, module) in &mut self.modules {
                let point = module.to_local(pointer.position);
                blocked |= module.ui.finish_blocked_pointer(pointer, point);
            }
            !blocked
        });
        let modal = self.sync_modal_owner();
        let press = events.iter().find_map(|e| match &e.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down => Some(p.position),
            _ => None,
        });
        let captured = self
            .modules
            .iter()
            .rev()
            .find(|(_, m)| m.enabled && m.interactive && m.ui.captured().is_some())
            .map(|(id, _)| *id);
        let pan_route = self.gestures.pan_route;
        // Keep closing modal surfaces in pointer routing only. Keyboard focus has
        // already been restored and must not be stolen by a swallowed press.
        let shield = self
            .modules
            .iter()
            .rev()
            .find(|(_, m)| {
                m.enabled
                    && m.interactive
                    && (m.ui.pointer_shielded() || m.ui.topmost_modal().is_some())
            })
            .filter(|(_, m)| m.ui.pointer_shielded())
            .map(|(id, _)| *id);
        let pointer_owner = shield
            .or(modal)
            .or(captured)
            .or(pan_route.map(|(m, _)| m))
            .or_else(|| {
                if let Some(point) = press.or_else(|| {
                    events
                        .iter()
                        .find_map(|e| matches!(e.event, InputEvent::Scroll(_)).then_some(e.mouse))
                }) {
                    self.modules
                        .iter()
                        .rev()
                        .find(|(_, m)| m.probe(point))
                        .map(|(id, _)| *id)
                } else {
                    self.pointer_owner()
                }
            });
        if press.is_none() {
            events.retain(|event| {
                if matches!(
                    event.event,
                    InputEvent::Key {
                        key: horizon_input::Key::Tab,
                        down: true,
                        ..
                    }
                ) && !event.modifiers.primary()
                    && !event.modifiers.alt
                    && !self
                        .focus_owner()
                        .and_then(|id| self.module(id))
                        .is_some_and(|m| m.ui.wants_tab_input())
                {
                    return self.traverse(event.modifiers.shift).is_none();
                }
                true
            });
        }
        let focus_owner = self.focus_owner();
        // Pressing in a module takes the keyboard from the others.
        let pressed_in = pointer_owner.filter(|_| shield.is_none()).filter(|_| {
            events
                .iter()
                .any(|e| matches!(&e.event, InputEvent::Pointer(p) if p.phase == Phase::Down))
        });
        if let Some(press) = events.iter().rev().find_map(|e| match &e.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down => Some(p),
            _ => None,
        }) {
            self.pressed_module = pressed_in.map(|module| (press.kind, press.id, press.button, module));
        }
        for (id, module) in &mut self.modules {
            if pressed_in.is_some_and(|owner| owner != *id) && module.ui.focused().is_some() {
                module.ui.set_keyboard_focus(None);
            }
        }
        let keys_to = if events.is_empty() {
            None
        } else {
            modal
                .or(captured)
                .or(pressed_in)
                .or_else(|| {
                    self.modules
                        .iter()
                        .rev()
                        .find(|(_, m)| m.enabled && m.interactive && m.ui.has_open_overlay())
                        .map(|(id, _)| *id)
                })
                .or(focus_owner)
                .or_else(|| {
                    self.modules
                        .iter()
                        .rev()
                        .find(|(_, m)| m.enabled && m.interactive && !m.ui.tab_stops().is_empty())
                        .map(|(id, _)| *id)
                })
        };
        let speed = self.scroll_speed;
        for (id, module) in &mut self.modules {
            if module.ui.captured().is_some() && captured != Some(*id) {
                module.ui.cancel_capture();
            }
            let route = Route {
                pointer: pointer_owner == Some(*id),
                keys: keys_to.is_none_or(|owner| owner == *id),
            };
            module.ui.pan_from = pan_route
                .filter(|(module, _)| module == id)
                .map(|(_, widget)| widget);
            module.ui.autoscroll_speed = self.middle_scroll_speed;
            module.update(&events, mouse, dt, route, speed);
            module.ui.pan_from = None;
        }
        self.update_tooltip(&events, mouse, dt);
    }

    /// Paint every enabled module, bottom first, into `canvas` (in screen pixels).
    pub fn draw(&mut self, canvas: &mut Canvas) {
        let _language = self.sync_locale();
        for (_, module) in &mut self.modules {
            module.draw(canvas);
        }
        self.paint_tooltip(canvas);
    }
}

/// Whether a screen point is on something that scrolls, in the topmost module that has anything there.
fn scroller_under(modules: &[(ModuleId, UiModule)], point: Vec2) -> bool {
    modules
        .iter()
        .rev()
        .find_map(|(_, module)| module.scrolls_at(point))
        .unwrap_or(false)
}
