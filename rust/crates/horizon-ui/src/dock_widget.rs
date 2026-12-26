use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use glam::Vec2;
use horizon_core::Rect;
use horizon_docking::{
    DockDropTarget, DockDropZone, DockExternalZone, DockHit, DockPane, DockSide, DockWorkspace,
};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, InputState, Key, Modifiers, MouseButton, Phase};

use crate::display::{codicon_char, draw_codicon};
use crate::{Action, EventCtx, Paint, Theme, Ui, Widget, WidgetId};

const HEADER_H: f32 = 28.0;
const SPLITTER_SIZE: f32 = 4.0;
const MIN_HEADER_H: f32 = 18.0;
const MIN_SPLITTER: f32 = 1.0;
const MAX_SPLITTER: f32 = 16.0;
const TAB_PAD_X: f32 = 10.0;
const BTN_SIZE: f32 = 18.0;
const TAB_FONT: f32 = 12.0;
const TITLE_FONT: f32 = 13.0;
const CARD_INSET_DEFAULT: f32 = 0.0;

/// Visual chrome style for [DockHost], mirroring C# DockChromeStyle.
///
/// Auto resolves to Flat in this Rust host because the C# skin/surface-context
/// signals it uses are not exposed here; callers can select a concrete style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DockChromeStyle {
    /// Resolves from context; currently falls back to [Flat](Self::Flat).
    #[default]
    Auto,
    /// No dock chrome.
    None,
    /// Flat header/body chrome.
    Flat,
    /// Embedded in a host surface (no double-fill background slab).
    Embedded,
    /// Carded group surface with inset content.
    Carded,
}

#[derive(Clone, Copy, Debug)]
struct DockChromeMetrics {
    style: DockChromeStyle,
    card_inset: f32,
    radius: f32,
}

fn inset_rect(rect: Rect, inset: f32) -> Rect {
    let inset = if inset.is_finite() {
        inset.max(0.0)
    } else {
        0.0
    };
    let w = (rect.width - inset * 2.0).max(0.0);
    let h = (rect.height - inset * 2.0).max(0.0);
    Rect::new(rect.x + inset, rect.y + inset, w, h)
}

/// Callback used to paint pane content inside a docked/floating pane body.
pub type PanePainter = Box<dyn Fn(&mut Paint<'_>, &str, Rect)>;
/// Callback used to forward input events to pane content. Return true if consumed.
pub type PaneEventHandler = Box<dyn Fn(&mut EventCtx, &Event, &str, Rect) -> bool>;

/// Visual metadata for a dock pane.
pub struct DockPaneView {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub closable: bool,
    pub can_float: bool,
    pub painter: Option<PanePainter>,
    pub event_handler: Option<PaneEventHandler>,
}

impl DockPaneView {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: None,
            closable: true,
            can_float: true,
            painter: None,
            event_handler: None,
        }
    }

    pub fn with_painter(mut self, painter: impl Fn(&mut Paint<'_>, &str, Rect) + 'static) -> Self {
        self.painter = Some(Box::new(painter));
        self
    }

    pub fn with_event_handler(
        mut self,
        handler: impl Fn(&mut EventCtx, &Event, &str, Rect) -> bool + 'static,
    ) -> Self {
        self.event_handler = Some(Box::new(handler));
        self
    }
}

/// External dock-zone attachment descriptor for shell/host overlays.
#[derive(Clone, Debug)]
pub struct DockZoneAttachment {
    pub zone_id: String,
    pub bounds: Rect,
}

/// Stable identifier assigned by [`DockHost`] for each popped-out pane window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DockPopoutId(pub u64);

impl DockPopoutId {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for DockPopoutId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Why a pane popout request was generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockPopoutReason {
    Button,
    DragOut,
    Programmatic,
}

/// Request emitted by [`DockHost`] for the shell/host to open a secondary OS window.
#[derive(Clone, Debug, PartialEq)]
pub struct DockPopoutRequest {
    pub id: DockPopoutId,
    pub pane_id: String,
    pub title: String,
    pub icon: Option<String>,
    pub suggested_bounds: Option<Rect>,
    pub reason: DockPopoutReason,
}

/// Lifecycle/focus event emitted by [`DockHost`] for active host popout windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockPopoutEvent {
    FocusRequested { id: DockPopoutId, pane_id: String },
    CloseRequested { id: DockPopoutId, pane_id: String },
    Redocked { id: DockPopoutId, pane_id: String },
}

#[derive(Clone, Debug)]
struct DragVisual {
    pane_id: String,
    pointer: Vec2,
    target: Option<DockDropTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderButtonKind {
    Close,
    Float,
    Collapse,
}

#[derive(Clone, Debug)]
struct PressedButton {
    pane_id: String,
    kind: HeaderButtonKind,
    from_floating: bool,
}

const DRAG_THRESHOLD_PX: f32 = 4.0;

/// The most actions of pane widgets kept for the host between two drains.
const RETAINED_ACTIONS_MAX: usize = 1024;

/// The actions of the widgets inside the panes, kept with the pane and widget that raised them for a host
/// that asked ([`DockHost::set_retain_pane_actions`]).
#[derive(Default)]
struct Retained {
    on: bool,
    queue: VecDeque<(String, WidgetId, Action)>,
    dropped: usize,
}

impl Retained {
    fn push(&mut self, pane: &str, id: WidgetId, action: Action) {
        if self.queue.len() >= RETAINED_ACTIONS_MAX {
            self.queue.pop_front();
            self.dropped += 1;
        }
        self.queue.push_back((pane.to_owned(), id, action));
    }
}

/// How long a tool pane takes to arrive, and to go.
const PANE_ARRIVE_TIME: f32 = 0.16;
const PANE_LEAVE_TIME: f32 = 0.12;
/// How far a side bar slides in from, and how far a panel drops in from, and how small it starts.
const PANE_SLIDE: f32 = 12.0;
const PANE_DROP: f32 = 6.0;
const PANE_START_SCALE: f32 = 0.985;

/// A group of panes arriving (it was not on screen before) or leaving (it is gone, painted a moment more from what
/// was last seen of it).
struct PaneMotion {
    started: std::time::Instant,
    gone: Option<horizon_docking::ArrangedGroup>,
}

impl PaneMotion {
    fn new(gone: Option<horizon_docking::ArrangedGroup>) -> Self {
        Self {
            started: std::time::Instant::now(),
            gone,
        }
    }

    /// How long it takes.
    fn time(&self) -> f32 {
        if self.gone.is_some() {
            PANE_LEAVE_TIME
        } else {
            PANE_ARRIVE_TIME
        }
    }

    /// Seconds into it by the clock, as fast as the UI moves; all of it with motion off.
    fn age(&self, speed: f32) -> f32 {
        if speed > 0.0 {
            self.started.elapsed().as_secs_f32() * speed
        } else {
            self.time()
        }
    }
}

struct PaneReveal {
    side: DockSide,
    body: Rect,
    extent: f32,
    reveal_t: f32,
    velocity: f32,
    open: bool,
}

impl PaneReveal {
    fn step(&mut self, dt: f32, speed: f32) -> bool {
        let target = if self.open { 1.0 } else { 0.0 };
        if speed <= 0.0 {
            self.reveal_t = target;
            return true;
        }
        let dt = dt.max(0.0) * speed;
        let omega = if self.open { 52.0 } else { 66.0 };
        let displacement = self.reveal_t - target;
        let impulse = (self.velocity + omega * displacement) * dt;
        let decay = (-omega * dt).exp();
        self.velocity = (self.velocity - omega * impulse) * decay;
        self.reveal_t = (target + (displacement + impulse) * decay).clamp(0.0, 1.0);
        (self.reveal_t - target).abs() <= 0.001
    }

    fn offset(&self, slot: Rect) -> Vec2 {
        let x = if self.side == DockSide::Left {
            slot.right() - self.body.width
        } else {
            slot.x
        };
        Vec2::new(x - self.body.x, slot.y - self.body.y)
    }
}

#[derive(Default)]
struct Inner {
    reveals: HashMap<String, PaneReveal>,
    skip_presence_motion: HashSet<String>,
    release_pane_capture: bool,
    /// The panes seen in groups last paint, and those groups, for what has come or gone since; `motion_ready` is
    /// false until the first paint so what is there from the start does not arrive.
    motion_seen: HashSet<String>,
    motion_prev: Vec<horizon_docking::ArrangedGroup>,
    motion_ready: bool,
    motions: HashMap<String, PaneMotion>,
    retained: Retained,
    workspace: DockWorkspace,
    last_bounds: Rect,
    drag: Option<DragVisual>,
    drag_press: Option<(String, Vec2)>,
    pressed_button: Option<PressedButton>,
    dragging_chrome: bool,
    hovered_splitter: Option<usize>,
    hovered_collapse: Option<String>,
    focused_pane: Option<String>,
    captured_pane: Option<String>,
    last_modifiers: Modifiers,
    pane_uis: HashMap<String, Ui>,
    pane_inputs: HashMap<String, InputState>,
    popout_enabled: bool,
    next_popout_id: u64,
    popouts: HashMap<DockPopoutId, String>,
    pane_popouts: HashMap<String, DockPopoutId>,
    /// For a pane UI taken out for a secondary window while it took the host's theme: the theme it had then. One
    /// at most per pane; gone when the UI is returned, the popout is closed or the pane is no longer registered.
    detached_themes: HashMap<String, Theme>,
    popout_requests: VecDeque<DockPopoutRequest>,
    popout_events: VecDeque<DockPopoutEvent>,
}

/// Dock host widget wrapping [`horizon_docking::DockWorkspace`].
///
/// The widget owns dock layout/state and paints themed docking chrome. Pane body
/// content is rendered through registered per-pane callbacks with the resolved
/// content [`Rect`], and callers can also query content bounds for external UI.
pub struct DockHost {
    observed: Option<(horizon_docking::DockLayoutState, Option<String>)>,
    /// The header height in use: what was set, else the skin's pane header height, else the default.
    header_height: f32,
    /// What was set, raw, apart from what the skin would give, so a theme change neither loses nor compounds it.
    header_height_set: Option<f32>,
    /// The theme last seen by [`Widget::theme_changed`], which the pane UIs that don't have a theme of their own
    /// inherit.
    theme: Option<Theme>,
    /// The UI and display scales last seen by [`Widget::scale_changed`], put on every pane UI, those made later
    /// and those returned from a secondary window.
    scales: Option<(f32, f32)>,
    splitter_size: f32,
    /// Raw explicit splitter size, if set by API/script. When unset, Carded style derives from theme card inset.
    splitter_size_set: Option<f32>,
    chrome: bool,
    host_surface: Option<crate::SurfaceContext>,
    chrome_style: DockChromeStyle,
    /// The chrome of the panes without the keyboard steps back.
    quiet_neighbours: bool,
    /// The document in the middle has the keyboard, so no pane is the one being worked in.
    center_working: std::cell::Cell<bool>,
    /// The window has the keyboard outside the dock and its document.
    keyboard_elsewhere: std::cell::Cell<bool>,
    inner: RefCell<Inner>,
    views: RefCell<HashMap<String, DockPaneView>>,
}

impl Default for DockHost {
    fn default() -> Self {
        Self::new()
    }
}

impl DockHost {
    pub fn new() -> Self {
        Self {
            observed: None,
            header_height: HEADER_H,
            header_height_set: None,
            theme: None,
            scales: None,
            splitter_size: SPLITTER_SIZE,
            splitter_size_set: None,
            chrome: true,
            host_surface: None,
            chrome_style: DockChromeStyle::Auto,
            quiet_neighbours: false,
            center_working: std::cell::Cell::new(false),
            keyboard_elsewhere: std::cell::Cell::new(false),
            inner: RefCell::new(Inner::default()),
            views: RefCell::new(HashMap::new()),
        }
    }

    /// Observe the final state once per UI tick, coalescing changes during a drag.
    pub fn observe_changes(&mut self) {
        if self.observed.is_none() {
            let workspace = &self.inner.get_mut().workspace;
            self.observed = Some((
                workspace.layout_state().clone(),
                workspace.active_pane_id().map(str::to_owned),
            ));
        }
    }

    fn emit_changes(&mut self, ctx: &mut EventCtx) {
        let Some((layout, active)) = self.observed.as_mut() else {
            return;
        };
        let inner = self.inner.get_mut();
        let workspace = &inner.workspace;
        if workspace.active_pane_id() != active.as_deref() {
            *active = workspace.active_pane_id().map(str::to_owned);
            ctx.emit(Action::Custom(format!(
                "dock.active:{}",
                active.as_deref().unwrap_or("")
            )));
        }
        let now = workspace.layout_state();
        if layout == now {
            return;
        }
        for pane in workspace.panes() {
            let visible = workspace.is_pane_visible(&pane.id);
            if layout.visibility.get(&pane.id).copied().unwrap_or(false) != visible {
                ctx.emit(Action::Custom(format!(
                    "dock.visibility:{}:{}",
                    u8::from(visible),
                    pane.id
                )));
            }
        }
        layout.clone_from(now);
        inner.last_bounds = Rect::default();
        ctx.emit(Action::Custom("dock.layout".into()));
        ctx.redraw();
    }

    pub fn workspace_mut(&mut self) -> &mut DockWorkspace {
        &mut self.inner.get_mut().workspace
    }

    pub fn workspace(&self) -> std::cell::Ref<'_, DockWorkspace> {
        std::cell::Ref::map(self.inner.borrow(), |i| &i.workspace)
    }

    pub fn register_pane(&self, mut pane: DockPane, mut view: DockPaneView) -> Result<(), String> {
        if pane.id.trim().is_empty() {
            return Err("dock pane id must not be empty".into());
        }
        if view.id.is_empty() {
            view.id = pane.id.clone();
        }
        if view.id != pane.id {
            return Err("dock pane view id must match pane id".into());
        }
        pane.closable = view.closable;
        pane.can_float = view.can_float;
        let id = view.id.clone();
        self.inner.borrow_mut().workspace.register_pane(pane)?;
        self.views.borrow_mut().insert(id, view);
        Ok(())
    }

    pub fn set_pane_painter(
        &self,
        id: &str,
        painter: impl Fn(&mut Paint<'_>, &str, Rect) + 'static,
    ) {
        if let Some(view) = self.views.borrow_mut().get_mut(id) {
            view.painter = Some(Box::new(painter));
        }
    }

    pub fn pane_content_bounds(&self, id: &str) -> Option<Rect> {
        let inner = self.inner.borrow();
        let theme = self.theme.clone().unwrap_or_default();
        for group in inner.workspace.arranged_groups() {
            if group.active_pane_id.as_deref() == Some(id) {
                return Some(self.inset_group_body(group.body_rect, &theme));
            }
        }
        for floating in inner.workspace.arranged_floating() {
            if floating.pane_id == id {
                return Some(self.inset_floating_body(floating.body_rect, &theme));
            }
        }
        None
    }

    pub fn pane_header_bounds(&self, id: &str) -> Option<Rect> {
        let inner = self.inner.borrow();
        for group in inner.workspace.arranged_groups() {
            if group.active_pane_id.as_deref() == Some(id) {
                return Some(group.header_rect);
            }
        }
        for floating in inner.workspace.arranged_floating() {
            if floating.pane_id == id {
                return Some(floating.title_rect);
            }
        }
        None
    }

    /// Show or hide an edge pane, optionally sliding its split to the settled extent.
    /// Tabs in a shared slot and floating panes change visibility immediately.
    pub fn set_pane_open(&mut self, pane_id: &str, open: bool, animated: bool) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.workspace.pane(pane_id).is_none() {
            return false;
        }
        let animate = animated
            && crate::Appearance::motion_speed() > 0.0
            && !inner.last_bounds.is_empty()
            && !inner.pane_popouts.contains_key(pane_id);
        if !animate {
            if inner.workspace.is_pane_visible(pane_id) != open
                || inner.reveals.contains_key(pane_id)
            {
                inner.skip_presence_motion.insert(pane_id.to_owned());
            }
            drop(inner);
            return self.set_visible(pane_id, open);
        }
        if let Some(reveal) = inner.reveals.get_mut(pane_id) {
            if reveal.open != open {
                reveal.open = open;
                reveal.velocity = 0.0;
            }
            return true;
        }
        if inner.workspace.is_pane_visible(pane_id) == open {
            return true;
        }
        // Restore the saved placement and measure the open slot. The pane keeps
        // this content viewport during its slide.
        if open {
            inner.workspace.set_pane_visible(pane_id, true);
        }
        let side = inner.workspace.pane_split_side(pane_id);
        let mut open_layout = inner.workspace.clone();
        open_layout.arrange(
            inner.last_bounds,
            self.arranged_header_height(),
            self.resolve_splitter_size(),
        );
        let group = open_layout
            .arranged_groups()
            .iter()
            .find(|group| group.active_pane_id.as_deref() == Some(pane_id));
        if let (Some(side @ (DockSide::Left | DockSide::Right | DockSide::Bottom)), Some(group)) =
            (side, group)
        {
            let extent = if side == DockSide::Bottom {
                group.rect.height
            } else {
                group.rect.width
            };
            inner.reveals.insert(
                pane_id.to_owned(),
                PaneReveal {
                    side,
                    extent,
                    body: inset_rect(group.body_rect, self.card_inset_px()),
                    reveal_t: if open { 0.0 } else { 1.0 },
                    velocity: 0.0,
                    open,
                },
            );
            inner.motions.remove(pane_id);
            self.relayout(&mut inner);
            true
        } else {
            inner.skip_presence_motion.insert(pane_id.to_owned());
            drop(inner);
            self.set_visible(pane_id, open)
        }
    }

    pub fn any_pane_animating(&self) -> bool {
        !self.inner.borrow().reveals.is_empty()
    }

    /// The center slot after all in-flight pane changes complete, in host coordinates.
    pub fn target_center_rect(&self, bounds: Rect) -> Option<Rect> {
        let inner = self.inner.borrow();
        if inner.reveals.is_empty() && inner.last_bounds == bounds {
            return inner.workspace.arranged_center();
        }
        let mut settled = inner.workspace.clone();
        for pane in inner.workspace.panes() {
            if inner
                .reveals
                .get(&pane.id)
                .is_some_and(|reveal| !reveal.open)
            {
                settled.set_pane_visible(&pane.id, false);
            }
        }
        settled.arrange(
            bounds,
            self.arranged_header_height(),
            self.resolve_splitter_size(),
        );
        settled.arranged_center()
    }

    pub fn set_visible(&self, id: &str, visible: bool) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.reveals.remove(id).is_some() {
            inner.skip_presence_motion.insert(id.to_owned());
        }
        if !visible {
            if let Some(&popout_id) = inner.pane_popouts.get(id) {
                inner
                    .popout_events
                    .push_back(DockPopoutEvent::CloseRequested {
                        id: popout_id,
                        pane_id: id.to_owned(),
                    });
                return true;
            }
            if inner.captured_pane.as_deref() == Some(id) {
                inner.captured_pane = None;
                inner.release_pane_capture = true;
            }
            if let Some(ui) = inner.pane_uis.get_mut(id) {
                ui.cancel_capture();
            }
            if inner.focused_pane.as_deref() == Some(id) {
                Self::switch_pane_focus(&mut inner, None, self.card_inset_px());
            }
        }
        let ok = inner.workspace.set_pane_visible(id, visible);
        self.relayout(&mut inner);
        ok
    }

    pub fn focus_pane(&self, id: &str) -> bool {
        let mut inner = self.inner.borrow_mut();
        if let Some(&popout_id) = inner.pane_popouts.get(id) {
            inner
                .popout_events
                .push_back(DockPopoutEvent::FocusRequested {
                    id: popout_id,
                    pane_id: id.to_owned(),
                });
            return true;
        }
        let ok = inner.workspace.focus_pane(id);
        if ok {
            Self::switch_pane_focus(&mut inner, Some(id), self.card_inset_px());
            self.relayout(&mut inner);
        }
        ok
    }

    pub fn dock_to(&self, pane_id: &str, side: DockSide, target: Option<&str>, ratio: f32) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.reveals.remove(pane_id).is_some() {
            inner.skip_presence_motion.insert(pane_id.to_owned());
        }
        let ok = inner.workspace.dock_pane_to(pane_id, side, target, ratio);
        self.relayout(&mut inner);
        ok
    }

    pub fn save_layout_json(&self) -> Result<String, String> {
        self.inner
            .borrow()
            .workspace
            .save_layout_json()
            .map_err(|e| e.to_string())
    }

    pub fn load_layout_json(&self, json: &str) -> bool {
        let mut inner = self.inner.borrow_mut();
        if !inner.workspace.load_layout_json(json) {
            return false;
        }
        inner.reveals.clear();
        inner.workspace.cancel_drag();
        inner.drag = None;
        inner.drag_press = None;
        inner.dragging_chrome = false;
        inner.hovered_splitter = None;
        // A pane the restored layout doesn't show can keep neither the keyboard focus nor the pointer.
        if inner
            .focused_pane
            .as_deref()
            .is_some_and(|id| !inner.workspace.is_pane_visible(id))
        {
            Self::switch_pane_focus(&mut inner, None, self.card_inset_px());
        }
        if inner
            .captured_pane
            .as_deref()
            .is_some_and(|id| !inner.workspace.is_pane_visible(id))
        {
            inner.captured_pane = None;
        }
        self.relayout(&mut inner);
        true
    }

    /// Arranges again, now, in the area the layout was last arranged in, so the rectangles that hit tests and
    /// readbacks use follow a change made through the API even when the area itself didn't move. Before the first
    /// layout there is no area, and the first layout does it.
    fn relayout(&self, inner: &mut Inner) {
        let bounds = std::mem::take(&mut inner.last_bounds);
        self.ensure_layout(inner, bounds);
    }

    pub fn set_chrome(&mut self, visible: bool, header_height: f32, splitter_size: f32) {
        self.header_height_set = Some(if header_height.is_finite() {
            header_height.max(0.0)
        } else {
            0.0
        });
        let size = if splitter_size.is_finite() {
            splitter_size.clamp(MIN_SPLITTER, MAX_SPLITTER)
        } else {
            SPLITTER_SIZE
        };
        self.splitter_size = size;
        self.splitter_size_set = Some(size);
        self.chrome = visible;
        if visible && self.chrome_style == DockChromeStyle::None {
            self.chrome_style = DockChromeStyle::Auto;
        } else if !visible {
            // Preserve bool behavior; keep style value but effective style resolves to None.
        }
        self.refresh_header_height();
        self.inner.get_mut().last_bounds = Rect::default();
    }

    /// Works the header height in use out again from what was set, the skin and the default, so a repeated theme
    /// change lands on the same number. Forces a new arrangement when it moves.
    fn refresh_header_height(&mut self) {
        let skin = self.theme.as_ref().map_or(HEADER_H, |theme| {
            let height = theme.pane_header_height(HEADER_H);
            if height.is_finite() {
                height.max(MIN_HEADER_H)
            } else {
                HEADER_H
            }
        });
        let height = self.header_height_set.unwrap_or(skin);
        if self.header_height != height {
            self.header_height = height;
            self.inner.get_mut().last_bounds = Rect::default();
        }
    }

    /// The header height that was set, if one was; the skin's and the default are not it.
    #[must_use]
    pub fn header_height_override(&self) -> Option<f32> {
        self.header_height_set
    }

    /// Takes back what [`Self::set_header_height`] said: the skin's pane header height, else 28.
    pub fn clear_header_height(&mut self) {
        self.header_height_set = None;
        self.refresh_header_height();
    }

    /// Whether the headers and splitters are drawn. Without chrome a group has no header
    /// strip, so [`effective_header_height`](Self::effective_header_height) is 0.
    #[must_use]
    pub fn chrome(&self) -> bool {
        self.chrome
    }

    /// Height of a pane header in use (set, else the skin's, else 28), whether or not chrome shows it.
    #[must_use]
    pub fn header_height(&self) -> f32 {
        self.header_height
    }

    /// Thickness of a splitter as set.
    #[must_use]
    pub fn splitter_size(&self) -> f32 {
        self.splitter_size
    }

    /// The header height the layout uses, 0 when chrome is off.
    #[must_use]
    pub fn effective_header_height(&self) -> f32 {
        if self.chrome { self.header_height } else { 0.0 }
    }

    /// Shows or hides the chrome, re-arranging at the next layout.
    pub fn set_chrome_visible(&mut self, visible: bool) {
        if visible && self.chrome_style == DockChromeStyle::None {
            self.chrome_style = DockChromeStyle::Auto;
        }
        if self.chrome != visible {
            self.chrome = visible;
            self.inner.get_mut().last_bounds = Rect::default();
        }
    }

    /// Sets the header height the way the C# `header_height` property does: at least 18. A value that isn't
    /// finite takes the setting back, as [`Self::clear_header_height`].
    pub fn set_header_height(&mut self, height: f32) {
        self.header_height_set = height.is_finite().then(|| height.max(MIN_HEADER_H));
        self.refresh_header_height();
    }

    /// Sets the splitter thickness the way the C# `splitter_size` property does: between 1 and 16.
    pub fn set_splitter_size(&mut self, size: f32) {
        let size = if size.is_finite() {
            size.clamp(MIN_SPLITTER, MAX_SPLITTER)
        } else {
            SPLITTER_SIZE
        };
        self.splitter_size = size;
        self.splitter_size_set = Some(size);
        self.inner.get_mut().last_bounds = Rect::default();
    }

    /// Visual chrome style (C# DockChromeStyle). Auto follows the enclosing surface and skin corners.
    #[must_use]
    pub fn chrome_style(&self) -> DockChromeStyle {
        self.chrome_style
    }

    /// Sets the chrome style. DockChromeStyle::None also hides chrome; other styles show chrome.
    /// Soften the headers of the panes that are not being worked in ([`Theme::quiet_chrome`]): quieter titles
    /// and no accent. Their contents are painted as they are. Off unless asked for.
    pub fn set_quiet_neighbours(&mut self, quiet: bool) {
        self.quiet_neighbours = quiet;
    }

    /// Says that the host's own document has the keyboard. The dock cannot see that, and keeps
    /// its last focused pane meanwhile. With [`Self::set_quiet_neighbours`] every header is then
    /// softened.
    pub fn set_center_working(&self, working: bool) {
        self.center_working.set(working);
    }

    /// Says that something outside the dock has the keyboard, such as a palette over it. No pane shows a
    /// caret meanwhile.
    pub fn set_keyboard_elsewhere(&self, elsewhere: bool) {
        self.keyboard_elsewhere.set(elsewhere);
    }

    /// Tells the UI of each pane whether it's the one with the keyboard.
    fn tell_who_has_the_keyboard(&self, inner: &mut Inner) {
        let nobody = self.center_working.get() || self.keyboard_elsewhere.get();
        let Inner { pane_uis, focused_pane, .. } = inner;
        for (id, ui) in pane_uis {
            ui.set_keyboard_elsewhere(nobody || focused_pane.as_ref().is_some_and(|focused| focused != id));
        }
    }

    pub fn quiet_neighbours(&self) -> bool {
        self.quiet_neighbours
    }

    pub fn set_chrome_style(&mut self, style: DockChromeStyle) {
        self.chrome_style = style;
        self.chrome = style != DockChromeStyle::None;
        if self.chrome {
            self.refresh_header_height();
        }
        self.inner.get_mut().last_bounds = Rect::default();
    }

    pub fn effective_chrome_style(&self) -> DockChromeStyle {
        if !self.chrome {
            return DockChromeStyle::None;
        }
        match self.chrome_style {
            DockChromeStyle::Auto if self.theme.is_some_and(|t| t.radius(6.) <= 0.) => {
                DockChromeStyle::Flat
            }
            DockChromeStyle::Auto
                if self
                    .host_surface
                    .is_some_and(crate::SurfaceContext::prefers_embedded_chrome) =>
            {
                DockChromeStyle::Embedded
            }
            DockChromeStyle::Auto => DockChromeStyle::Carded,
            other => other,
        }
    }

    fn chrome_metrics(&self, theme: &Theme) -> DockChromeMetrics {
        let style = self.effective_chrome_style();
        let card_inset = if style == DockChromeStyle::Carded {
            theme.card_inset(CARD_INSET_DEFAULT).max(0.0)
        } else {
            0.0
        };
        let radius = if style == DockChromeStyle::Carded {
            theme.card_radius(theme.radius(6.0)).max(0.0)
        } else {
            0.0
        };
        DockChromeMetrics {
            style,
            card_inset,
            radius,
        }
    }

    fn effective_splitter_size_for_theme(&self, theme: &Theme, style: DockChromeStyle) -> f32 {
        if let Some(size) = self.splitter_size_set {
            return size.clamp(MIN_SPLITTER, MAX_SPLITTER);
        }
        if style == DockChromeStyle::Carded {
            let inset = theme.card_inset(CARD_INSET_DEFAULT).max(0.0);
            return (inset * 2.0).max(2.0).clamp(MIN_SPLITTER, MAX_SPLITTER);
        }
        self.splitter_size.clamp(MIN_SPLITTER, MAX_SPLITTER)
    }

    pub fn effective_splitter_size(&self) -> f32 {
        self.resolve_splitter_size()
    }

    fn resolve_splitter_size(&self) -> f32 {
        let style = self.effective_chrome_style();
        if let Some(theme) = self.theme.as_ref() {
            self.effective_splitter_size_for_theme(theme, style)
        } else {
            if let Some(size) = self.splitter_size_set {
                return size.clamp(MIN_SPLITTER, MAX_SPLITTER);
            }
            if style == DockChromeStyle::Carded {
                return 2.0;
            }
            self.splitter_size.clamp(MIN_SPLITTER, MAX_SPLITTER)
        }
    }

    fn card_inset_px(&self) -> f32 {
        self.chrome_metrics(&self.theme.clone().unwrap_or_default())
            .card_inset
    }

    fn inset_group_body(&self, rect: Rect, theme: &Theme) -> Rect {
        let inset = self.chrome_metrics(theme).card_inset;
        inset_rect(rect, inset)
    }

    fn inset_floating_body(&self, rect: Rect, theme: &Theme) -> Rect {
        let inset = self.chrome_metrics(theme).card_inset;
        inset_rect(rect, inset)
    }

    /// The area the layout was last arranged in, empty before the first layout.
    #[must_use]
    pub fn arranged_bounds(&self) -> Rect {
        self.inner.borrow().last_bounds
    }

    fn arranged_header_height(&self) -> f32 {
        if self.chrome { self.header_height } else { 0.0 }
    }

    fn ensure_layout(&self, inner: &mut Inner, bounds: Rect) {
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        if inner.last_bounds != bounds
            || (inner.workspace.arranged_groups().is_empty()
                && inner.workspace.arranged_floating().is_empty()
                && inner.workspace.layout_state().root.is_some())
        {
            let Inner {
                workspace, reveals, ..
            } = inner;
            workspace.arrange_with_reveals(
                bounds,
                self.arranged_header_height(),
                self.resolve_splitter_size(),
                |id| reveals.get(id).map(|r| (r.reveal_t, r.extent)),
            );
            inner.last_bounds = bounds;
        }
    }

    /// The groups to paint, each with how it is moved and faded right now (none at rest), groups that are on their
    /// way out last. A pane group that appears since the last paint comes in (a side bar slides from its edge, a
    /// panel drops in a little smaller), one that disappears is painted going, as C#'s Dawn does.
    fn pane_motion(
        inner: &mut Inner,
        groups: &[horizon_docking::ArrangedGroup],
        bounds: Rect,
    ) -> Vec<(horizon_docking::ArrangedGroup, Option<(glam::Affine2, f32)>)> {
        let live: Vec<&horizon_docking::ArrangedGroup> =
            groups.iter().filter(|g| !g.is_center_slot).collect();
        let now: HashSet<String> = live
            .iter()
            .flat_map(|g| g.pane_ids.iter().cloned())
            .collect();
        let speed = crate::Appearance::motion_speed();
        // What is over is dropped, by the clock, so it goes even when nothing ticked the host (a modal is up).
        inner.motions.retain(|_, m| m.age(speed) < m.time());
        if inner.motion_ready && speed > 0.0 {
            let prev = std::mem::take(&mut inner.motion_prev);
            for group in &live {
                let Some(key) = group.pane_ids.first() else {
                    continue;
                };
                let fresh = group
                    .pane_ids
                    .iter()
                    .all(|id| !inner.motion_seen.contains(id));
                // A group that took the place of one that was there (its panes changed, a tab went) is the
                // same slot carrying on, not an arrival; drawing it with an offset beside the old one doubled it.
                let replaces = prev.iter().any(|p| Self::same_slot(p.rect, group.rect));
                if fresh
                    && !replaces
                    && !inner.motions.contains_key(key)
                    && !inner.reveals.contains_key(key)
                    && !inner.skip_presence_motion.contains(key)
                {
                    inner.motions.insert(key.clone(), PaneMotion::new(None));
                }
            }
            for group in prev {
                let Some(key) = group.pane_ids.first().cloned() else {
                    continue;
                };
                let gone = group.pane_ids.iter().all(|id| !now.contains(id));
                let replaced = live.iter().any(|l| Self::same_slot(group.rect, l.rect));
                if gone
                    && !replaced
                    && !inner.motions.contains_key(&key)
                    && !inner.reveals.contains_key(&key)
                    && !inner.skip_presence_motion.contains(&key)
                {
                    inner.motions.insert(key, PaneMotion::new(Some(group)));
                }
            }
        }
        // A leaving group whose place a live group has taken is not painted any more.
        inner.motions.retain(|_, m| {
            m.gone
                .as_ref()
                .is_none_or(|g| !live.iter().any(|l| Self::same_slot(g.rect, l.rect)))
        });
        inner.skip_presence_motion.clear();
        inner.motion_ready = true;
        inner.motion_seen = now;
        inner.motion_prev = live.iter().map(|g| (*g).clone()).collect();

        let mut out = Vec::with_capacity(live.len() + inner.motions.len());
        for group in live {
            let pose = group
                .pane_ids
                .first()
                .and_then(|key| inner.motions.get(key))
                .filter(|m| m.gone.is_none())
                .map(|m| Self::pane_pose(group.rect, bounds, m.age(speed), false));
            out.push((group.clone(), pose));
        }
        for motion in inner.motions.values() {
            if let Some(group) = &motion.gone {
                out.push((
                    group.clone(),
                    Some(Self::pane_pose(group.rect, bounds, motion.age(speed), true)),
                ));
            }
        }
        out
    }

    /// Whether two group rects are the same place on screen: most of the smaller lies inside the other.
    fn same_slot(a: Rect, b: Rect) -> bool {
        let w = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
        let h = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
        let smaller = (a.width * a.height).min(b.width * b.height);
        smaller > 0.0 && w * h >= smaller * 0.5
    }

    /// How a group at `rect` in a host of `bounds` is moved and how opaque it is `age` seconds into its arrival, or
    /// into its leaving: a side bar along the left slides, anything else drops, a little smaller.
    fn pane_pose(rect: Rect, bounds: Rect, age: f32, leaving: bool) -> (glam::Affine2, f32) {
        let time = if leaving {
            PANE_LEAVE_TIME
        } else {
            PANE_ARRIVE_TIME
        };
        let t = (age / time).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        // How far it is from its resting place: 1 at the far end, 0 at rest.
        let away = if leaving { eased } else { 1.0 - eased };
        let side =
            rect.right() <= bounds.x + bounds.width * 0.35 && rect.height > bounds.height * 0.5;
        let (shift, scale) = if side {
            (Vec2::new(-PANE_SLIDE * away, 0.0), 1.0)
        } else {
            (
                Vec2::new(0.0, -PANE_DROP * away),
                1.0 - (1.0 - PANE_START_SCALE) * away,
            )
        };
        let middle = rect.center();
        let matrix = glam::Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            middle * (1.0 - scale) + shift,
        );
        (matrix, if leaving { 1.0 - eased } else { eased })
    }

    fn pane_title<'a>(views: &'a HashMap<String, DockPaneView>, id: &'a str) -> &'a str {
        views.get(id).map(|v| v.title.as_str()).unwrap_or(id)
    }

    fn button_size(theme: &Theme) -> f32 {
        // C# uses skin IconButtonSize (>=22 logical). Keep existing 18 default but honor theme icon scale.
        (BTN_SIZE * theme.icon_scale().max(0.5)).clamp(16.0, 32.0)
    }

    fn collapse_button_rect(header: Rect) -> Rect {
        let side = 24.0_f32.min((header.height - 2.0).max(16.0));
        let pad = 4.0;
        let cy = header.center().y;
        Rect::new(header.max().x - pad - side, cy - side * 0.5, side, side)
    }

    fn button_rects(header: Rect, btn_size: f32) -> (Rect, Rect) {
        let cy = header.center().y;
        let pad = 4.0;
        let close = Rect::new(
            header.max().x - pad - btn_size,
            cy - btn_size * 0.5,
            btn_size,
            btn_size,
        );
        let float_r = Rect::new(
            close.x - pad - btn_size,
            cy - btn_size * 0.5,
            btn_size,
            btn_size,
        );
        (float_r, close)
    }

    fn group_button_rects(
        header: Rect,
        btn_size: f32,
        collapsible_bottom: bool,
    ) -> (Rect, Rect, Option<Rect>) {
        if collapsible_bottom {
            let collapse_r = Self::collapse_button_rect(header);
            let inner = Rect::new(
                header.x,
                header.y,
                (collapse_r.x - header.x).max(0.0),
                header.height,
            );
            let (float_r, close_r) = Self::button_rects(inner, btn_size);
            (float_r, close_r, Some(collapse_r))
        } else {
            let (float_r, close_r) = Self::button_rects(header, btn_size);
            (float_r, close_r, None)
        }
    }

    fn draw_collapse_button(
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        rect: Rect,
        hovered: bool,
        scale: f32,
    ) {
        if hovered {
            canvas.rounded_rect(rect, 6.0, theme.hover);
        }
        let ink = if hovered { theme.text } else { theme.muted };
        if let Some(ch) = codicon_char("chevron-down") {
            let icon_rect = rect.inset(horizon_core::Insets::all(4.0));
            draw_codicon(canvas, ch, icon_rect, ink, scale);
        } else {
            let cx = rect.center().x;
            let cy = rect.center().y;
            let half = 4.0;
            canvas.stroke_polyline(
                &[
                    Vec2::new(cx - half, cy - 2.0),
                    Vec2::new(cx, cy + 2.5),
                    Vec2::new(cx + half, cy - 2.0),
                ],
                1.5,
                ink,
                false,
            );
            let _ = font;
        }
    }

    fn draw_chrome_icon(
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        rect: Rect,
        codicon: &str,
        fallback: &str,
        scale: f32,
    ) {
        canvas.rounded_rect(rect, 3.0, theme.hover);
        if let Some(ch) = codicon_char(codicon) {
            let icon_rect = rect.inset(horizon_core::Insets::all(2.0));
            draw_codicon(canvas, ch, icon_rect, theme.muted, scale);
        } else {
            canvas.text(
                font,
                fallback,
                Vec2::new(rect.x + 5.0, rect.y + 3.0),
                10.0,
                theme.muted,
            );
        }
    }

    fn draw_header(
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        rect: Rect,
        _pane_id: &str,
        title: &str,
        active: bool,
        floating: bool,
        closable: bool,
        can_float: bool,
        scale: f32,
        style: DockChromeStyle,
    ) {
        let bg = if active {
            theme.elevated
        } else {
            theme.surface
        };
        match style {
            DockChromeStyle::Flat | DockChromeStyle::Auto | DockChromeStyle::None => {
                canvas.fill_rect(rect, bg);
                canvas.stroke_rect(rect, 0.0, 1.0, theme.border);
            }
            DockChromeStyle::Carded => {
                // Card surface is already painted by caller; keep header band subtle.
                canvas.fill_rect(rect, bg);
            }
            DockChromeStyle::Embedded => {
                // Transparent header on embedded host.
            }
        }

        let btn_size = Self::button_size(theme);
        let (float_r, close_r) = Self::button_rects(rect, btn_size);
        let text_x = rect.x + 8.0;
        let max_w = (float_r.x - text_x - 8.0).max(20.0);
        let mut shown = title.to_string();
        while !shown.is_empty() && font.measure(&shown, TITLE_FONT).x > max_w {
            shown.pop();
        }
        if shown.len() < title.len() && !shown.is_empty() {
            shown.push('\u{2026}');
        }
        let text_y = rect.y + (rect.height - TITLE_FONT).max(0.0) * 0.5;
        canvas.text(
            font,
            &shown,
            Vec2::new(text_x, text_y),
            TITLE_FONT,
            if active { theme.text } else { theme.muted },
        );

        if can_float {
            let (icon_name, fallback) = if floating {
                ("editor-layout", "D")
            } else {
                ("multiple-windows", "F")
            };
            Self::draw_chrome_icon(canvas, font, theme, float_r, icon_name, fallback, scale);
        }
        if closable {
            Self::draw_chrome_icon(canvas, font, theme, close_r, "close", "X", scale);
        }
    }

    fn draw_drop_target(
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        target: &DockDropTarget,
    ) {
        let r = target.preview_rect;
        if r.width <= 0.0 || r.height <= 0.0 {
            return;
        }
        let mut fill = theme.accent;
        fill.a = 0.20;
        let mut stroke = theme.accent;
        stroke.a = 0.9;
        canvas.fill_rect(r, fill);
        canvas.stroke_rect(r, 4.0, 2.0, stroke);
        if target.zone == DockDropZone::ExternalZone {
            let label = target
                .external_label
                .as_deref()
                .or(target.external_zone_id.as_deref())
                .unwrap_or("");
            if !label.is_empty() && r.width >= 36.0 && r.height >= 24.0 {
                let text_size = font.measure(label, 12.0);
                let badge_w = (text_size.x + 16.0).min((r.width - 8.0).max(24.0));
                let badge_h = 22.0;
                let badge = Rect::new(
                    r.x + (r.width - badge_w) * 0.5,
                    r.y + (r.height - badge_h) * 0.5,
                    badge_w,
                    badge_h,
                );
                let mut bg = theme.elevated;
                bg.a = 0.94;
                canvas.rounded_rect(badge, 4.0, bg);
                canvas.stroke_rect(badge, 4.0, 1.0, stroke);
                canvas.clipped(badge, |c| {
                    c.text(
                        font,
                        label,
                        Vec2::new(
                            badge.x + (badge.width - text_size.x) * 0.5,
                            badge.y + (badge.height - font.line_height(12.0)) * 0.5,
                        ),
                        12.0,
                        theme.text,
                    );
                });
            }
        }
    }

    fn draw_group_tabs(
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        tabs: &[horizon_docking::ArrangedTab],
        header: Rect,
        active_id: Option<&str>,
        views: &HashMap<String, DockPaneView>,
        style: DockChromeStyle,
        clip_right: f32,
    ) {
        match style {
            DockChromeStyle::Flat | DockChromeStyle::Auto | DockChromeStyle::None => {
                canvas.fill_rect(header, theme.surface);
                canvas.stroke_rect(header, 0.0, 1.0, theme.border);
            }
            DockChromeStyle::Carded => {
                // Card/header already painted.
            }
            DockChromeStyle::Embedded => {
                // transparent header band
            }
        }
        let clip_rect = Rect::new(
            header.x,
            header.y,
            (clip_right - header.x).max(0.0),
            header.height,
        );
        let locale = crate::localization::current();
        canvas.clipped(clip_rect, |canvas| {
            for tab in tabs {
                let active = active_id == Some(tab.pane_id.as_str());
                let bg = if active {
                    theme.raised()
                } else {
                    theme.surface
                };
                canvas.fill_rect(tab.rect, bg);
                canvas.stroke_rect(tab.rect, 0.0, 1.0, theme.hairline());
                if active {
                    canvas.fill_rect(
                        Rect::new(tab.rect.x, tab.rect.y, tab.rect.width, 2.0),
                        theme.accent,
                    );
                }
                let title = locale.resolve_text(Self::pane_title(views, &tab.pane_id));
                let max_w = (tab.rect.width - TAB_PAD_X * 2.0).max(10.0);
                let mut shown = title.to_string();
                while !shown.is_empty() && font.measure(&shown, TAB_FONT).x > max_w {
                    shown.pop();
                }
                if shown.len() < title.len() && !shown.is_empty() {
                    shown.push('\u{2026}');
                }
                let ty = tab.rect.y + (tab.rect.height - TAB_FONT).max(0.0) * 0.5;
                let ink = if active {
                    crate::theme::ensure_contrast(theme.text, bg, 7.5)
                } else {
                    theme.readable_muted()
                };
                canvas.text(
                    font,
                    &shown,
                    Vec2::new(tab.rect.x + TAB_PAD_X, ty),
                    TAB_FONT,
                    ink,
                );
            }
        });
    }
}

impl Widget for DockHost {
    fn uses_host_surface(&self) -> bool {
        true
    }

    fn set_host_surface(&mut self, host: Option<crate::SurfaceContext>) -> bool {
        if self.host_surface == host {
            return false;
        }
        let previous = self.effective_chrome_style();
        self.host_surface = host;
        if previous != self.effective_chrome_style() {
            self.inner.get_mut().last_bounds = Rect::default();
        }
        true
    }

    fn theme_changed(&mut self, theme: &Theme) {
        let previous = self.theme.replace(*theme);
        self.refresh_header_height();
        // A square-corner theme can switch Auto away from Carded as well as into it.
        if previous != Some(*theme) {
            self.inner.get_mut().last_bounds = Rect::default();
        }
        // Every pane UI that took the host's theme (or none) takes the new one; one given a theme of its own
        // through `Ui::set_theme` keeps it.
        for ui in self.inner.get_mut().pane_uis.values_mut() {
            if Self::inherits_theme(ui, previous.as_ref()) {
                ui.set_theme(*theme);
            }
        }
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.scales = Some((ui_scale, display_scale));
        for ui in self.inner.get_mut().pane_uis.values_mut() {
            ui.set_scales(ui_scale, display_scale);
        }
    }
    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<crate::Cursor> {
        let inner = self.inner.borrow();
        if inner.drag.is_some() {
            return Some(crate::Cursor::Grabbing);
        }
        if let Some(ui) = inner
            .captured_pane
            .as_ref()
            .and_then(|id| inner.pane_uis.get(id))
            && ui.autoscroll_origin().is_some()
        {
            return Some(ui.cursor());
        }
        let theme = self.theme.unwrap_or_default();
        let btn_size = Self::button_size(&theme);
        let views = self.views.borrow();
        // 1. Floating windows front-to-back.
        for win in inner.workspace.arranged_floating().iter().rev() {
            if !win.window_rect.contains(point) {
                continue;
            }
            if self.chrome && win.title_rect.contains(point) {
                let (float_r, close_r) = Self::button_rects(win.title_rect, btn_size);
                let v = views.get(&win.pane_id);
                let closable = v.map(|vv| vv.closable).unwrap_or(true);
                let can_float = v.map(|vv| vv.can_float).unwrap_or(true);
                if (closable && close_r.contains(point)) || (can_float && float_r.contains(point)) {
                    return Some(crate::Cursor::Pointer);
                }
                if inner.dragging_chrome {
                    return Some(crate::Cursor::Grabbing);
                }
                return None;
            }
            if win.grip_rect.contains(point) {
                return Some(crate::Cursor::ResizeNwSe);
            }
            let body = inset_rect(win.body_rect, self.card_inset_px());
            if body.contains(point) {
                return inner.pane_uis.get(&win.pane_id).map(Ui::cursor);
            }
            return None;
        }
        // 2. Splitters.
        for splitter in inner.workspace.arranged_splitters() {
            if splitter.hit_rect.contains(point) {
                return Some(match splitter.orientation {
                    horizon_docking::DockSplitOrientation::Horizontal => {
                        crate::Cursor::ResizeHorizontal
                    }
                    horizon_docking::DockSplitOrientation::Vertical => {
                        crate::Cursor::ResizeVertical
                    }
                });
            }
        }
        // 3. Docked group header buttons.
        if self.chrome {
            for group in inner.workspace.arranged_groups() {
                if group.is_center_slot || !group.header_rect.contains(point) {
                    continue;
                }
                if let Some(active) = &group.active_pane_id {
                    let collapsible_bottom =
                        inner.workspace.pane_split_side(active) == Some(DockSide::Bottom);
                    let (float_r, close_r, collapse_r) =
                        Self::group_button_rects(group.header_rect, btn_size, collapsible_bottom);
                    let v = views.get(active);
                    let closable = v.map(|vv| vv.closable).unwrap_or(true);
                    let can_float = v.map(|vv| vv.can_float).unwrap_or(true);
                    if collapse_r.is_some_and(|r| r.contains(point))
                        || (closable && close_r.contains(point))
                        || (can_float && float_r.contains(point))
                    {
                        return Some(crate::Cursor::Pointer);
                    }
                }
                return None;
            }
        }
        let (id, _) = Self::captured_target_pane(&inner, self.card_inset_px())
            .or_else(|| Self::pane_body_at(&inner, point, self.card_inset_px()))?;
        inner.pane_uis.get(&id).map(Ui::cursor)
    }
    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        if !self.chrome {
            return None;
        }
        let inner = self.inner.borrow();
        for group in inner.workspace.arranged_groups() {
            if group.is_center_slot || !group.header_rect.contains(point) {
                continue;
            }
            if let Some(active) = &group.active_pane_id
                && inner.workspace.pane_split_side(active) == Some(DockSide::Bottom)
                && Self::collapse_button_rect(group.header_rect).contains(point)
            {
                return Some("Hide Panel".to_owned());
            }
        }
        None
    }
    fn wants_tab(&self) -> bool {
        let inner = self.inner.borrow();
        Self::active_target_pane(&inner)
            .and_then(|id| inner.pane_uis.get(&id))
            .is_some_and(|ui| ui.wants_tab_input() || !ui.tab_stops().is_empty())
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(240.0), available.y.max(160.0))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let locale = crate::localization::current();
        let mut inner = self.inner.borrow_mut();
        self.ensure_layout(&mut inner, ctx.bounds);
        self.tell_who_has_the_keyboard(&mut inner);
        let metrics = self.chrome_metrics(ctx.theme);
        let style = metrics.style;
        let show_chrome = self.chrome && style != DockChromeStyle::None;

        if style != DockChromeStyle::Embedded {
            ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
        }

        // Docked groups
        let groups = inner.workspace.arranged_groups().to_vec();
        let views = self.views.borrow();
        // Panes that came or went since the last frame arrive and leave with a short move and fade.
        let poses = Self::pane_motion(&mut inner, &groups, ctx.bounds);
        let mut paint_group = |gp: &mut Paint<'_>, group: &horizon_docking::ArrangedGroup| {
            let body_rect = inset_rect(group.body_rect, metrics.card_inset);
            let group_radius = if style == DockChromeStyle::Carded {
                metrics.radius
            } else {
                0.0
            };

            match style {
                DockChromeStyle::Carded => {
                    gp.canvas
                        .rounded_rect(group.rect, group_radius, gp.theme.surface);
                    gp.canvas
                        .stroke_rect(group.rect, group_radius, 1.0, gp.theme.border);
                    // Header band (opaque carded header).
                    if show_chrome && group.header_rect.height > 0.0 {
                        gp.canvas.fill_rect(group.header_rect, gp.theme.surface);
                    }
                }
                DockChromeStyle::Flat => {
                    // legacy flat: body fill/border drawn below (kept for compatibility)
                }
                DockChromeStyle::Embedded => {
                    // no double-fill slab; header/body inherit host
                }
                DockChromeStyle::None | DockChromeStyle::Auto => {
                    // Auto resolves before here; None means no chrome/background card.
                }
            }

            // Tabs / header
            if show_chrome && group.header_rect.height > 0.0 {
                let mut header_theme = *gp.theme;
                if self.quiet_neighbours
                    && (self.center_working.get()
                        || inner.focused_pane.is_some()
                            && inner.focused_pane != group.active_pane_id)
                {
                    let quiet = gp.theme.quiet_chrome();
                    header_theme.text = quiet.title;
                    header_theme.muted = quiet.icon;
                    header_theme.accent = quiet.accent;
                }
                let collapsible_bottom = group
                    .active_pane_id
                    .as_deref()
                    .is_some_and(|id| inner.workspace.pane_split_side(id) == Some(DockSide::Bottom));
                let btn_size = Self::button_size(gp.theme);
                let (float_r, close_r, collapse_r) =
                    Self::group_button_rects(group.header_rect, btn_size, collapsible_bottom);
                if group.tabs.len() > 1 {
                    let mut clip_right = collapse_r
                        .map(|r| r.x - 4.0)
                        .unwrap_or_else(|| group.header_rect.max().x);
                    if let Some(active) = &group.active_pane_id {
                        let closable = views.get(active).map(|v| v.closable).unwrap_or(true);
                        let can_float = views.get(active).map(|v| v.can_float).unwrap_or(true);
                        if can_float {
                            clip_right = float_r.x - 4.0;
                        } else if closable {
                            clip_right = close_r.x - 4.0;
                        }
                    }
                    Self::draw_group_tabs(
                        gp.canvas,
                        gp.font,
                        &header_theme,
                        &group.tabs,
                        group.header_rect,
                        group.active_pane_id.as_deref(),
                        &views,
                        style,
                        clip_right,
                    );
                    // action buttons on active area (right side of header)
                    if let Some(active) = &group.active_pane_id {
                        let closable = views.get(active).map(|v| v.closable).unwrap_or(true);
                        let can_float = views.get(active).map(|v| v.can_float).unwrap_or(true);
                        if can_float {
                            Self::draw_chrome_icon(
                                gp.canvas,
                                gp.font,
                                &header_theme,
                                float_r,
                                "multiple-windows",
                                "F",
                                gp.scale,
                            );
                        }
                        if closable {
                            Self::draw_chrome_icon(
                                gp.canvas, gp.font, &header_theme, close_r, "close", "X", gp.scale,
                            );
                        }
                        if let Some(cr) = collapse_r {
                            let hovered =
                                inner.hovered_collapse.as_deref() == Some(active.as_str());
                            Self::draw_collapse_button(
                                gp.canvas, gp.font, &header_theme, cr, hovered, gp.scale,
                            );
                        }
                    }
                } else if let Some(active) = &group.active_pane_id {
                    let view = views.get(active);
                    let title = locale
                        .resolve_text(view.map(|v| v.title.as_str()).unwrap_or(active.as_str()));
                    let closable = view.map(|v| v.closable).unwrap_or(true);
                    let can_float = view.map(|v| v.can_float).unwrap_or(true);
                    let header_for_draw = if let Some(cr) = collapse_r {
                        Rect::new(
                            group.header_rect.x,
                            group.header_rect.y,
                            (cr.x - group.header_rect.x).max(0.0),
                            group.header_rect.height,
                        )
                    } else {
                        group.header_rect
                    };
                    Self::draw_header(
                        gp.canvas,
                        gp.font,
                        &header_theme,
                        header_for_draw,
                        active,
                        title,
                        inner.workspace.active_pane_id() == Some(active.as_str()),
                        false,
                        closable,
                        can_float,
                        gp.scale,
                        style,
                    );
                    if let Some(cr) = collapse_r {
                        let hovered = inner.hovered_collapse.as_deref() == Some(active.as_str());
                        Self::draw_collapse_button(
                            gp.canvas, gp.font, &header_theme, cr, hovered, gp.scale,
                        );
                    }
                }
                // Separator line under header (style-specific visibility).
                if group.header_rect.height > 0.0 {
                    let line_y = (group.header_rect.max().y - 1.0).floor();
                    let sep = Rect::new(group.header_rect.x, line_y, group.header_rect.width, 1.0);
                    gp.canvas.fill_rect(sep, gp.theme.border);
                }
            }

            // Body
            match style {
                DockChromeStyle::Carded => {
                    if body_rect.width > 0.0 && body_rect.height > 0.0 {
                        gp.canvas.fill_rect(body_rect, gp.theme.background);
                    }
                }
                DockChromeStyle::Flat | DockChromeStyle::Auto | DockChromeStyle::None => {
                    gp.canvas.fill_rect(group.body_rect, gp.theme.background);
                    gp.canvas
                        .stroke_rect(group.body_rect, 0.0, 1.0, gp.theme.border);
                }
                DockChromeStyle::Embedded => {
                    if body_rect.width > 0.0 && body_rect.height > 0.0 {
                        gp.canvas.fill_rect(body_rect, gp.theme.background);
                    }
                }
            }
            if let Some(active) = &group.active_pane_id {
                let (content, offset) = Self::pane_geometry(&inner, active, body_rect);
                let transform = glam::Affine2::from_translation(offset);
                let sliding = inner.reveals.contains_key(active);
                if let Some(ui) = inner.pane_uis.get_mut(active) {
                    if self.theme.is_none() {
                        ui.theme = *gp.theme;
                    }
                    gp.canvas.clipped(body_rect, |canvas| {
                        if sliding {
                            canvas.transformed(transform, |canvas| ui.draw(canvas, gp.scale));
                        } else {
                            ui.draw(canvas, gp.scale);
                        }
                    });
                } else if let Some(painter) =
                    views.get(active).and_then(|view| view.painter.as_ref())
                {
                    let paint_content = |canvas: &mut horizon_graphics::Canvas| {
                        let mut sub = Paint {
                            canvas,
                            font: gp.font,
                            theme: gp.theme,
                            bounds: content,
                            viewport: gp.viewport,
                            scale: gp.scale,
                            focused: gp.focused,
                            hovered: gp.hovered,
                            pressed: gp.pressed,
                            enabled: gp.enabled,
                        };
                        painter(&mut sub, active, content);
                    };
                    if sliding {
                        gp.canvas.clipped(body_rect, |canvas| {
                            canvas.transformed(transform, paint_content)
                        });
                    } else {
                        paint_content(gp.canvas);
                    }
                }
            }
        };
        for (group, pose) in &poses {
            match pose {
                None => paint_group(ctx, group),
                Some((matrix, alpha)) => {
                    let (font, theme, bounds, viewport, scale) =
                        (ctx.font, ctx.theme, ctx.bounds, ctx.viewport, ctx.scale);
                    let (focused, hovered, pressed, enabled) =
                        (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
                    ctx.canvas.transformed(*matrix, |c| {
                        c.with_opacity(*alpha, |c| {
                            let mut sub = Paint {
                                canvas: c,
                                font,
                                theme,
                                bounds,
                                viewport,
                                scale,
                                focused,
                                hovered,
                                pressed,
                                enabled,
                            };
                            paint_group(&mut sub, group);
                        })
                    });
                }
            }
        }

        // Splitters: slim 1px hairline at rest (with 8px hit_rect), 2px accent when hovered/dragged.
        let dragging_idx = inner.workspace.dragging_splitter_index();
        for (idx, splitter) in inner.workspace.arranged_splitters().iter().enumerate() {
            let active = dragging_idx == Some(idx);
            let hovered = dragging_idx.is_none() && inner.hovered_splitter == Some(idx);
            let (thickness, color) = if active || hovered {
                (2.0, ctx.theme.accent)
            } else {
                (1.0, ctx.theme.hairline())
            };
            let vr = splitter.visual_rect;
            let line = match splitter.orientation {
                horizon_docking::DockSplitOrientation::Horizontal => {
                    let x = (vr.center().x - thickness * 0.5).round();
                    Rect::new(x, vr.y, thickness, vr.height)
                }
                horizon_docking::DockSplitOrientation::Vertical => {
                    let y = (vr.center().y - thickness * 0.5).round();
                    Rect::new(vr.x, y, vr.width, thickness)
                }
            };
            ctx.canvas.fill_rect(line, color);
        }

        // Floating windows
        let floating = inner.workspace.arranged_floating().to_vec();
        for win in &floating {
            let body_rect = inset_rect(win.body_rect, metrics.card_inset);
            let radius = if style == DockChromeStyle::Carded {
                metrics.radius.max(2.0)
            } else {
                2.0
            };
            match style {
                DockChromeStyle::Carded => {
                    ctx.canvas
                        .rounded_rect(win.window_rect, radius, ctx.theme.surface);
                    ctx.canvas
                        .stroke_rect(win.window_rect, radius, 1.0, ctx.theme.border);
                }
                DockChromeStyle::Embedded => {
                    ctx.canvas.fill_rect(win.window_rect, ctx.theme.surface);
                    ctx.canvas
                        .stroke_rect(win.window_rect, 0.0, 1.0, ctx.theme.border);
                }
                DockChromeStyle::Flat | DockChromeStyle::Auto | DockChromeStyle::None => {
                    ctx.canvas.fill_rect(win.window_rect, ctx.theme.background);
                    ctx.canvas
                        .stroke_rect(win.window_rect, 2.0, 1.0, ctx.theme.border);
                }
            }
            let view = views.get(&win.pane_id);
            let title = locale.resolve_text(
                view.map(|v| v.title.as_str())
                    .unwrap_or(win.pane_id.as_str()),
            );
            let closable = view.map(|v| v.closable).unwrap_or(true);
            let can_float = view.map(|v| v.can_float).unwrap_or(true);
            if show_chrome {
                Self::draw_header(
                    ctx.canvas,
                    ctx.font,
                    ctx.theme,
                    win.title_rect,
                    &win.pane_id,
                    title,
                    inner.workspace.active_pane_id() == Some(win.pane_id.as_str()),
                    true,
                    closable,
                    can_float,
                    ctx.scale,
                    style,
                );
                let line_y = (win.title_rect.max().y - 1.0).floor();
                let sep = Rect::new(win.title_rect.x, line_y, win.title_rect.width, 1.0);
                ctx.canvas.fill_rect(sep, ctx.theme.border);
            }
            if body_rect.width > 0.0 && body_rect.height > 0.0 {
                ctx.canvas.fill_rect(body_rect, ctx.theme.background);
            }
            let mut drawn = false;
            if let Some(ui) = inner.pane_uis.get_mut(&win.pane_id) {
                if self.theme.is_none() {
                    ui.theme = *ctx.theme;
                }
                ctx.canvas.clipped(body_rect, |canvas| {
                    ui.draw(canvas, ctx.scale);
                });
                drawn = true;
            }
            if !drawn {
                if let Some(view) = views.get(&win.pane_id) {
                    if let Some(painter) = &view.painter {
                        let mut sub = Paint {
                            canvas: ctx.canvas,
                            font: ctx.font,
                            theme: ctx.theme,
                            bounds: body_rect,
                            viewport: ctx.viewport,
                            scale: ctx.scale,
                            focused: ctx.focused,
                            hovered: ctx.hovered,
                            pressed: ctx.pressed,
                            enabled: ctx.enabled,
                        };
                        painter(&mut sub, &win.pane_id, body_rect);
                    }
                }
            }
            // resize grip
            let grip = win.grip_rect;
            if grip.width > 0.0 && grip.height > 0.0 {
                match style {
                    DockChromeStyle::Carded | DockChromeStyle::Embedded => {
                        ctx.canvas.fill_rect(grip, ctx.theme.border.with_alpha(0.6));
                    }
                    _ => {
                        ctx.canvas.fill_rect(grip, ctx.theme.border);
                    }
                }
            }
        }

        // Drop hint overlay
        if let Some(drag) = &inner.drag {
            if let Some(target) = &drag.target {
                Self::draw_drop_target(ctx.canvas, ctx.font, ctx.theme, target);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let mut inner = self.inner.borrow_mut();
        self.ensure_layout(&mut inner, ctx.bounds);
        inner.last_modifiers = event.modifiers;

        if let Some((id, bounds)) = Self::captured_target_pane(&inner, self.card_inset_px())
            && inner
                .pane_uis
                .get(&id)
                .is_some_and(|ui| ui.autoscroll_origin().is_some())
            && matches!(
                event.event,
                InputEvent::Pointer(_)
                    | InputEvent::MouseMotion(_)
                    | InputEvent::Key {
                        key: Key::Escape,
                        down: true,
                        ..
                    }
            )
        {
            Self::forward_to_pane_ui(ctx, &mut inner, &id, bounds, event, 0.0);
            if inner.captured_pane.is_none() {
                ctx.release();
            }
            ctx.consume();
            ctx.redraw();
            return;
        }

        let InputEvent::Pointer(pointer) = &event.event else {
            match &event.event {
                InputEvent::Focus(focused) => {
                    if !focused {
                        inner.workspace.cancel_drag();
                        inner.drag = None;
                        inner.drag_press = None;
                        inner.pressed_button = None;
                        inner.dragging_chrome = false;
                        let release_pane = inner
                            .captured_pane
                            .take()
                            .or_else(|| inner.focused_pane.clone());
                        ctx.release();
                        if let Some(pane_id) = release_pane {
                            if let Some(bounds) =
                                Self::pane_body_bounds(&inner, &pane_id, self.card_inset_px())
                            {
                                let _ = Self::forward_pane_event_inner(
                                    ctx,
                                    &mut inner,
                                    &self.views,
                                    &pane_id,
                                    bounds,
                                    event,
                                    0.0,
                                );
                            }
                        }
                        ctx.redraw();
                    } else if let Some(pane_id) = Self::active_target_pane(&inner) {
                        if let Some(bounds) =
                            Self::pane_body_bounds(&inner, &pane_id, self.card_inset_px())
                        {
                            if Self::forward_pane_event_inner(
                                ctx,
                                &mut inner,
                                &self.views,
                                &pane_id,
                                bounds,
                                event,
                                0.0,
                            ) {
                                ctx.redraw();
                            }
                        }
                    }
                    return;
                }
                InputEvent::Modifiers(mods) => {
                    for input in inner.pane_inputs.values_mut() {
                        input.modifiers = *mods;
                    }
                    if let Some(pane_id) = Self::active_target_pane(&inner) {
                        if let Some(bounds) =
                            Self::pane_body_bounds(&inner, &pane_id, self.card_inset_px())
                        {
                            if Self::forward_pane_event_inner(
                                ctx,
                                &mut inner,
                                &self.views,
                                &pane_id,
                                bounds,
                                event,
                                0.0,
                            ) {
                                ctx.redraw();
                            }
                        }
                    }
                    return;
                }
                _ => {}
            }

            let pointer_routed = matches!(
                event.event,
                InputEvent::Scroll(_)
                    | InputEvent::Magnify(_)
                    | InputEvent::SmartMagnify
                    | InputEvent::Swipe(_)
                    | InputEvent::Rotate(_)
                    | InputEvent::Pressure { .. }
                    | InputEvent::ForceClick
                    | InputEvent::MouseMotion(_)
            );
            let target_pane = if pointer_routed {
                Self::captured_target_pane(&inner, self.card_inset_px())
                    .or_else(|| Self::pane_body_at(&inner, event.mouse, self.card_inset_px()))
                    .or_else(|| {
                        Self::active_target_pane(&inner).and_then(|id| {
                            Self::pane_body_bounds(&inner, &id, self.card_inset_px())
                                .map(|bounds| (id, bounds))
                        })
                    })
            } else {
                Self::active_target_pane(&inner).and_then(|id| {
                    Self::pane_body_bounds(&inner, &id, self.card_inset_px())
                        .map(|bounds| (id, bounds))
                })
            };

            if let Some((pane_id, bounds)) = target_pane {
                if Self::forward_pane_event_inner(
                    ctx,
                    &mut inner,
                    &self.views,
                    &pane_id,
                    bounds,
                    event,
                    0.0,
                ) {
                    if !matches!(event.event, InputEvent::MouseMotion(_)) {
                        ctx.consume();
                    }
                    ctx.redraw();
                }
            }
            return;
        };
        let point = pointer.position;

        match pointer.phase {
            Phase::Down => {
                // Only handle non-Left pointer down inside pane bodies (e.g., Right-click menus).
                if pointer.button != MouseButton::Left {
                    if let Some((pane_id, bounds)) =
                        Self::pane_body_at(&inner, point, self.card_inset_px())
                    {
                        let _ = inner.workspace.focus_pane(&pane_id);
                        Self::switch_pane_focus(&mut inner, Some(&pane_id), self.card_inset_px());
                        ctx.focus();
                        let forwarded = Self::forward_pane_event_inner(
                            ctx,
                            &mut inner,
                            &self.views,
                            &pane_id,
                            bounds,
                            event,
                            0.0,
                        );
                        if inner.captured_pane.is_some() {
                            ctx.capture();
                        }
                        if forwarded {
                            ctx.consume();
                        }
                        ctx.redraw();
                    }
                    return;
                }

                // Check close/float buttons front-to-back: floating windows first, then docked groups.
                // Arm on Phase::Down and execute on Phase::Up when released inside the button (C# DockWorkspace.Drag).
                let btn_size = Self::button_size(&self.theme.clone().unwrap_or_default());
                let floating = inner.workspace.arranged_floating().to_vec();
                let mut hit_floating_window = false;
                for win in floating.iter().rev() {
                    if !win.window_rect.contains(point) {
                        continue;
                    }
                    hit_floating_window = true;
                    if self.chrome && win.title_rect.contains(point) {
                        let (float_r, close_r) = Self::button_rects(win.title_rect, btn_size);
                        let (closable, can_float) = {
                            let views = self.views.borrow();
                            let v = views.get(&win.pane_id);
                            (
                                v.map(|vv| vv.closable).unwrap_or(true),
                                v.map(|vv| vv.can_float).unwrap_or(true),
                            )
                        };
                        if closable && close_r.contains(point) {
                            inner.pressed_button = Some(PressedButton {
                                pane_id: win.pane_id.clone(),
                                kind: HeaderButtonKind::Close,
                                from_floating: true,
                            });
                            inner.drag_press = None;
                            inner.dragging_chrome = true;
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        if can_float && float_r.contains(point) {
                            inner.pressed_button = Some(PressedButton {
                                pane_id: win.pane_id.clone(),
                                kind: HeaderButtonKind::Float,
                                from_floating: true,
                            });
                            inner.drag_press = None;
                            inner.dragging_chrome = true;
                            ctx.capture();
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                    }
                    break;
                }
                if !hit_floating_window {
                    let groups = inner.workspace.arranged_groups().to_vec();
                    for group in &groups {
                        if group.is_center_slot {
                            continue;
                        }
                        if self.chrome && group.header_rect.contains(point) {
                            if let Some(active) = group.active_pane_id.clone() {
                                let collapsible_bottom = inner.workspace.pane_split_side(&active)
                                    == Some(DockSide::Bottom);
                                let (float_r, close_r, collapse_r) = Self::group_button_rects(
                                    group.header_rect,
                                    btn_size,
                                    collapsible_bottom,
                                );
                                if collapse_r.is_some_and(|r| r.contains(point)) {
                                    inner.pressed_button = Some(PressedButton {
                                        pane_id: active,
                                        kind: HeaderButtonKind::Collapse,
                                        from_floating: false,
                                    });
                                    inner.drag_press = None;
                                    inner.dragging_chrome = true;
                                    ctx.capture();
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                                let (closable, can_float) = {
                                    let views = self.views.borrow();
                                    let v = views.get(&active);
                                    (
                                        v.map(|vv| vv.closable).unwrap_or(true),
                                        v.map(|vv| vv.can_float).unwrap_or(true),
                                    )
                                };
                                if closable && close_r.contains(point) {
                                    inner.pressed_button = Some(PressedButton {
                                        pane_id: active,
                                        kind: HeaderButtonKind::Close,
                                        from_floating: false,
                                    });
                                    inner.drag_press = None;
                                    inner.dragging_chrome = true;
                                    ctx.capture();
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                                if can_float && float_r.contains(point) {
                                    inner.pressed_button = Some(PressedButton {
                                        pane_id: active,
                                        kind: HeaderButtonKind::Float,
                                        from_floating: false,
                                    });
                                    inner.drag_press = None;
                                    inner.dragging_chrome = true;
                                    ctx.capture();
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                            }
                        }
                    }
                }

                let hit = inner.workspace.pointer_down(point);
                match &hit {
                    DockHit::Tab { pane_id, .. }
                    | DockHit::GroupHeader { pane_id, .. }
                    | DockHit::FloatingTitle { pane_id, .. } => {
                        if matches!(hit, DockHit::Tab { .. }) {
                            inner.last_bounds = Rect::ZERO;
                            self.ensure_layout(&mut inner, ctx.bounds);
                        }
                        Self::switch_pane_focus(&mut inner, Some(pane_id), self.card_inset_px());
                        inner.drag_press = Some((pane_id.clone(), point));
                        inner.dragging_chrome = true;
                        ctx.emit(Action::Custom(format!("dock.activate:{pane_id}")));
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    DockHit::GroupBody { pane_id, .. } | DockHit::FloatingBody { pane_id, .. } => {
                        inner.dragging_chrome = false;
                        inner.drag_press = None;
                        let _ = inner.workspace.focus_pane(pane_id);
                        Self::switch_pane_focus(&mut inner, Some(pane_id), self.card_inset_px());
                        ctx.focus();
                        let forwarded = if let Some(bounds) =
                            Self::pane_body_bounds(&inner, pane_id, self.card_inset_px())
                        {
                            Self::forward_pane_event_inner(
                                ctx,
                                &mut inner,
                                &self.views,
                                pane_id,
                                bounds,
                                event,
                                0.0,
                            )
                        } else {
                            false
                        };
                        if inner.captured_pane.is_some() {
                            ctx.capture();
                        }
                        ctx.emit(Action::Custom(format!("dock.activate:{pane_id}")));
                        if !forwarded {
                            ctx.consume();
                        }
                        ctx.redraw();
                    }
                    DockHit::Splitter { .. } | DockHit::FloatingGrip { .. } => {
                        inner.dragging_chrome = true;
                        inner.drag_press = None;
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    DockHit::Center | DockHit::None => {
                        inner.dragging_chrome = false;
                        inner.drag_press = None;
                        if let Some((cap_id, bounds)) =
                            Self::captured_target_pane(&inner, self.card_inset_px())
                        {
                            let _ = Self::forward_pane_event_inner(
                                ctx,
                                &mut inner,
                                &self.views,
                                &cap_id,
                                bounds,
                                event,
                                0.0,
                            );
                            if inner.captured_pane.is_none() {
                                ctx.release();
                            }
                            ctx.redraw();
                        }
                    }
                }
            }
            Phase::Move => {
                if inner.pressed_button.is_some() {
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if !inner.dragging_chrome && inner.drag.is_none() {
                    let hovered_splitter = inner
                        .workspace
                        .arranged_splitters()
                        .iter()
                        .position(|s| s.hit_rect.contains(point));
                    if hovered_splitter != inner.hovered_splitter {
                        inner.hovered_splitter = hovered_splitter;
                        ctx.redraw();
                    }
                    let hovered_collapse = if self.chrome {
                        inner
                            .workspace
                            .arranged_groups()
                            .iter()
                            .find_map(|group| {
                                if group.is_center_slot || !group.header_rect.contains(point) {
                                    return None;
                                }
                                let active = group.active_pane_id.as_deref()?;
                                if inner.workspace.pane_split_side(active) != Some(DockSide::Bottom)
                                {
                                    return None;
                                }
                                Self::collapse_button_rect(group.header_rect)
                                    .contains(point)
                                    .then(|| active.to_owned())
                            })
                    } else {
                        None
                    };
                    if hovered_collapse != inner.hovered_collapse {
                        inner.hovered_collapse = hovered_collapse;
                        ctx.redraw();
                    }
                    if let Some((cap_id, bounds)) =
                        Self::captured_target_pane(&inner, self.card_inset_px())
                    {
                        let _ = Self::forward_pane_event_inner(
                            ctx,
                            &mut inner,
                            &self.views,
                            &cap_id,
                            bounds,
                            event,
                            0.0,
                        );
                        if inner.captured_pane.is_none() {
                            ctx.release();
                        }
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                    if let Some((pane_id, bounds)) =
                        Self::pane_body_at(&inner, point, self.card_inset_px())
                    {
                        let _ = Self::forward_pane_event_inner(
                            ctx,
                            &mut inner,
                            &self.views,
                            &pane_id,
                            bounds,
                            event,
                            0.0,
                        );
                        ctx.redraw();
                    }
                    return;
                }

                let target = inner.workspace.pointer_drag(point);
                let pane_dragging = inner.drag.is_some()
                    || inner.drag_press.as_ref().is_some_and(|(_, start)| {
                        point.distance(*start) >= DRAG_THRESHOLD_PX || target.is_some()
                    });
                if pane_dragging {
                    let pane_id = inner
                        .drag
                        .as_ref()
                        .map(|d| d.pane_id.clone())
                        .or_else(|| inner.drag_press.as_ref().map(|(id, _)| id.clone()))
                        .or_else(|| inner.workspace.active_pane_id().map(ToOwned::to_owned))
                        .unwrap_or_default();
                    // Keep floating window geometry live while moving toward a dock drop target.
                    if inner
                        .workspace
                        .arranged_floating()
                        .iter()
                        .any(|w| w.pane_id == pane_id)
                    {
                        inner.last_bounds = Rect::ZERO;
                        self.ensure_layout(&mut inner, ctx.bounds);
                    }
                    inner.drag = Some(DragVisual {
                        pane_id,
                        pointer: point,
                        target,
                    });
                    ctx.consume();
                    ctx.redraw();
                } else if inner.dragging_chrome {
                    // Splitter or floating move/resize updates layout directly; relayout immediately for live feedback.
                    inner.last_bounds = Rect::ZERO;
                    self.ensure_layout(&mut inner, ctx.bounds);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            Phase::Up | Phase::Cancel => {
                if let Some(btn) = inner.pressed_button.take() {
                    inner.dragging_chrome = false;
                    inner.drag_press = None;
                    if inner.captured_pane.is_none() {
                        ctx.release();
                    }
                    if pointer.phase == Phase::Up && self.chrome {
                        let btn_size = Self::button_size(&self.theme.clone().unwrap_or_default());
                        let live_header = if btn.from_floating {
                            inner
                                .workspace
                                .arranged_floating()
                                .iter()
                                .find(|w| w.pane_id == btn.pane_id)
                                .map(|w| (w.title_rect, Some(w.window_rect)))
                        } else {
                            inner
                                .workspace
                                .arranged_groups()
                                .iter()
                                .find(|g| {
                                    !g.is_center_slot
                                        && g.active_pane_id.as_deref() == Some(btn.pane_id.as_str())
                                })
                                .map(|g| (g.header_rect, None))
                        };
                        if let Some((header_rect, win_rect)) = live_header {
                            let collapsible_bottom = !btn.from_floating
                                && inner.workspace.pane_split_side(&btn.pane_id)
                                    == Some(DockSide::Bottom);
                            let (float_r, close_r, collapse_r) =
                                Self::group_button_rects(header_rect, btn_size, collapsible_bottom);
                            let inside = match btn.kind {
                                HeaderButtonKind::Float => float_r.contains(point),
                                HeaderButtonKind::Close => close_r.contains(point),
                                HeaderButtonKind::Collapse => {
                                    collapse_r.is_some_and(|r| r.contains(point))
                                }
                            };
                            if inside {
                                if btn.kind == HeaderButtonKind::Collapse {
                                    let pane_id = btn.pane_id.clone();
                                    drop(inner);
                                    self.set_pane_open(&pane_id, false, true);
                                    ctx.emit(Action::Custom(format!("dock.collapse:{pane_id}")));
                                    ctx.emit(Action::Changed);
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                } else if btn.kind == HeaderButtonKind::Close {
                                    Self::close_pane_inner(
                                        &mut inner,
                                        &btn.pane_id,
                                        self.card_inset_px(),
                                    );
                                    ctx.emit(Action::Custom(format!("dock.close:{}", btn.pane_id)));
                                    inner.last_bounds = Rect::ZERO;
                                    self.ensure_layout(&mut inner, ctx.bounds);
                                } else if inner.popout_enabled {
                                    let views = self.views.borrow();
                                    if let Some(popout_id) = Self::popout_pane_inner(
                                        &mut inner,
                                        &views,
                                        &btn.pane_id,
                                        win_rect,
                                        DockPopoutReason::Button,
                                        self.card_inset_px(),
                                    ) {
                                        ctx.emit(Action::Custom(format!(
                                            "dock.popout:{}:{}",
                                            btn.pane_id,
                                            popout_id.raw()
                                        )));
                                    }
                                    inner.last_bounds = Rect::ZERO;
                                    self.ensure_layout(&mut inner, ctx.bounds);
                                } else if btn.from_floating {
                                    inner.workspace.redock_floating_pane(&btn.pane_id);
                                    ctx.emit(Action::Custom(format!(
                                        "dock.redock:{}",
                                        btn.pane_id
                                    )));
                                    inner.last_bounds = Rect::ZERO;
                                    self.ensure_layout(&mut inner, ctx.bounds);
                                } else {
                                    inner.workspace.float_pane(&btn.pane_id, None);
                                    ctx.emit(Action::Custom(format!("dock.float:{}", btn.pane_id)));
                                    inner.last_bounds = Rect::ZERO;
                                    self.ensure_layout(&mut inner, ctx.bounds);
                                }
                                ctx.emit(Action::Changed);
                            }
                        }
                    }
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                inner.drag_press = None;
                let was_chrome_drag = std::mem::replace(&mut inner.dragging_chrome, false);
                if !was_chrome_drag && inner.drag.is_none() {
                    if let Some((target_id, bounds)) =
                        Self::captured_target_pane(&inner, self.card_inset_px()).or_else(|| {
                            inner.focused_pane.clone().and_then(|id| {
                                Self::pane_body_bounds(&inner, &id, self.card_inset_px())
                                    .map(|b| (id, b))
                            })
                        })
                    {
                        let _ = Self::forward_pane_event_inner(
                            ctx,
                            &mut inner,
                            &self.views,
                            &target_id,
                            bounds,
                            event,
                            0.0,
                        );
                    }
                }
                let drag = inner.drag.take();
                // Dropped on an attached zone: the workspace's own drop (a float, say) must not be applied first.
                let on_zone = pointer.phase == Phase::Up
                    && drag.as_ref().is_some_and(|d| {
                        d.target
                            .as_ref()
                            .is_some_and(|t| t.zone == DockDropZone::ExternalZone)
                    });
                // Let go of a docked pane outside the widget with popouts on: the host opens a window for it. The
                // workspace would float the pane inside itself (its fallback whenever nothing docks), and has
                // to be told not to, or the popout below could never be reached. A pane that already floats,
                // or whose view can't float, is the workspace's to move.
                let drag_out = pointer.phase == Phase::Up
                    && inner.popout_enabled
                    && !ctx.bounds.contains(point)
                    && drag.as_ref().is_some_and(|d| {
                        !d.pane_id.is_empty()
                            && d.target
                                .as_ref()
                                .is_none_or(|t| t.zone == DockDropZone::Float)
                            && !inner
                                .workspace
                                .layout_state()
                                .floating
                                .iter()
                                .any(|f| f.pane_id == d.pane_id)
                            && self
                                .views
                                .borrow()
                                .get(&d.pane_id)
                                .is_none_or(|v| v.can_float)
                    });
                let mut changed = if pointer.phase == Phase::Cancel || drag_out {
                    inner.workspace.cancel_drag();
                    false
                } else {
                    inner.workspace.pointer_up(point)
                };
                let mut external_docked = None;
                let mut popped_out = None;
                if pointer.phase == Phase::Up {
                    if on_zone && changed {
                        if let Some(drag) = &drag {
                            if let Some(zone_id) = drag
                                .target
                                .as_ref()
                                .and_then(|t| t.external_zone_id.as_deref())
                            {
                                external_docked = Some((drag.pane_id.clone(), zone_id.to_owned()));
                            }
                        }
                    } else if !changed && drag_out {
                        if let Some(drag) = &drag {
                            let suggested =
                                Rect::new(point.x - 160.0, point.y - 20.0, 480.0, 320.0);
                            let views = self.views.borrow();
                            if let Some(id) = Self::popout_pane_inner(
                                &mut inner,
                                &views,
                                &drag.pane_id,
                                Some(suggested),
                                DockPopoutReason::DragOut,
                                self.card_inset_px(),
                            ) {
                                changed = true;
                                popped_out = Some((drag.pane_id.clone(), id));
                            }
                        }
                    }
                }
                if let Some((pane_id, zone_id)) = external_docked {
                    ctx.emit(Action::Custom(format!("dock.external:{pane_id}:{zone_id}")));
                }
                if let Some((pane_id, popout_id)) = popped_out {
                    ctx.emit(Action::Custom(format!(
                        "dock.popout:{pane_id}:{}",
                        popout_id.raw()
                    )));
                }
                if inner.captured_pane.is_none() {
                    ctx.release();
                }
                if changed || drag.is_some() {
                    inner.last_bounds = Rect::ZERO;
                    self.ensure_layout(&mut inner, ctx.bounds);
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                } else {
                    ctx.redraw();
                }
            }
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        // A host nobody asked to watch is watched from its first tick, so the active pane,
        // visibility and layout actions of the C# events reach every user of the widget.
        self.observe_changes();
        self.emit_changes(ctx);
        let mut inner = self.inner.borrow_mut();
        self.ensure_layout(&mut inner, ctx.bounds);
        let inner = &mut *inner;
        self.tell_who_has_the_keyboard(inner);
        let speed = crate::Appearance::motion_speed();
        let card_inset = self.card_inset_px();
        if !inner.reveals.is_empty() {
            let mut settled = Vec::new();
            for pane in inner.workspace.panes() {
                if let Some(reveal) = inner.reveals.get_mut(&pane.id)
                    && (inner.workspace.pane_split_side(&pane.id) != Some(reveal.side)
                        || reveal.step(dt, speed))
                {
                    settled.push((pane.id.clone(), reveal.open));
                }
            }
            inner
                .reveals
                .retain(|id, _| inner.workspace.pane(id).is_some());
            for (id, open) in settled {
                if !open {
                    Self::close_pane_inner(inner, &id, card_inset);
                }
                inner.reveals.remove(&id);
                inner.skip_presence_motion.insert(id);
            }
            inner.last_bounds = Rect::ZERO;
            self.ensure_layout(inner, ctx.bounds);
            ctx.redraw();
            if !inner.reveals.is_empty() {
                ctx.request_smooth();
            }
        }
        if !inner.motions.is_empty() {
            inner.motions.retain(|_, m| m.age(speed) < m.time());
            ctx.redraw();
            if !inner.motions.is_empty() {
                ctx.request_smooth();
            }
        }
        let pane_ids: Vec<(String, Rect)> = inner
            .pane_uis
            .keys()
            .filter_map(|id| {
                Self::pane_body_bounds(&inner, id, card_inset).map(|r| (id.clone(), r))
            })
            .collect();
        let mods = inner.last_modifiers;
        let mut released_capture = std::mem::take(&mut inner.release_pane_capture);
        for (id, rect) in pane_ids {
            let (rect, _) = Self::pane_geometry(inner, &id, rect);
            let mut input = inner.pane_inputs.remove(&id).unwrap_or_default();
            input.modifiers = mods;
            if let Some(ui) = inner.pane_uis.get_mut(&id) {
                ui.update(&input, rect, dt);
                input.end_frame();
                let captured_now = Self::absorb_pane_ui(ctx, ui, &id, &mut inner.retained);
                if captured_now {
                    inner.captured_pane = Some(id.clone());
                } else if inner.captured_pane.as_deref() == Some(id.as_str()) {
                    inner.captured_pane = None;
                    released_capture = true;
                }
            }
            inner.pane_inputs.insert(id, input);
        }
        if released_capture && !inner.dragging_chrome {
            ctx.release();
        }
    }

    fn overlay_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
        let inner = self.inner.borrow();
        let drag = inner.drag.as_ref()?;
        let mut overlay = bounds;
        if let Some(target) = &drag.target {
            if target.preview_rect.width > 0.0 && target.preview_rect.height > 0.0 {
                overlay = overlay.union(target.preview_rect);
            }
        }
        let ghost = Rect::new(drag.pointer.x + 12.0, drag.pointer.y + 12.0, 220.0, 28.0);
        overlay = overlay.union(ghost);
        Some(overlay)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let inner = self.inner.borrow();
        if let Some(drag) = &inner.drag {
            if let Some(target) = &drag.target {
                Self::draw_drop_target(ctx.canvas, ctx.font, ctx.theme, target);
            }
            // ghost label
            let views = self.views.borrow();
            let locale = crate::localization::current();
            let label = locale.resolve_text(Self::pane_title(&views, &drag.pane_id));
            let size = ctx.font.measure(label, 12.0);
            let rect = Rect::new(
                drag.pointer.x + 12.0,
                drag.pointer.y + 12.0,
                size.x + 16.0,
                24.0,
            );
            let mut bg = ctx.theme.elevated;
            bg.a = 0.95;
            ctx.canvas.rounded_rect(rect, 6.0, bg);
            ctx.canvas.stroke_rect(rect, 6.0, 1.0, ctx.theme.border);
            ctx.canvas.text(
                ctx.font,
                label,
                Vec2::new(rect.x + 8.0, rect.y + 5.0),
                12.0,
                ctx.theme.text,
            );
        }
    }
}

impl DockHost {
    pub fn set_pane_event_handler(
        &self,
        id: &str,
        handler: impl Fn(&mut EventCtx, &Event, &str, Rect) -> bool + 'static,
    ) {
        if let Some(view) = self.views.borrow_mut().get_mut(id) {
            view.event_handler = Some(Box::new(handler));
        }
    }

    pub fn focused_pane_id(&self) -> Option<String> {
        self.inner.borrow().focused_pane.clone()
    }

    pub fn attach_zone(&self, zone: DockExternalZone) {
        self.inner.borrow_mut().workspace.attach_zone(zone);
    }

    pub fn detach_zone(&self, zone_id: &str) -> bool {
        self.inner.borrow_mut().workspace.detach_zone(zone_id)
    }

    pub fn attached_zone(&self, zone_id: &str) -> Option<DockExternalZone> {
        self.inner
            .borrow()
            .workspace
            .attached_zone(zone_id)
            .cloned()
    }

    pub fn attached_zones(&self) -> Vec<DockExternalZone> {
        self.inner.borrow().workspace.attached_zones().to_vec()
    }

    pub fn set_zone_bounds(&self, zone_id: impl Into<String>, bounds: Rect) {
        let zone_id = zone_id.into();
        let mut inner = self.inner.borrow_mut();
        let zone = match inner.workspace.attached_zone(&zone_id).cloned() {
            Some(mut existing) => {
                existing.bounds = bounds;
                existing
            }
            None => DockExternalZone::new(zone_id.clone(), zone_id, DockSide::Center, bounds),
        };
        inner.workspace.attach_zone(zone);
    }

    pub fn clear_zone(&self, zone_id: &str) {
        self.inner.borrow_mut().workspace.detach_zone(zone_id);
    }

    pub fn zone_bounds(&self, zone_id: &str) -> Option<Rect> {
        self.inner
            .borrow()
            .workspace
            .attached_zone(zone_id)
            .map(|z| z.bounds)
    }

    pub fn zone_hit(&self, point: Vec2) -> Option<DockZoneAttachment> {
        self.inner
            .borrow()
            .workspace
            .external_zone_at(point)
            .map(|z| DockZoneAttachment {
                zone_id: z.zone_id.clone(),
                bounds: z.bounds,
            })
    }

    /// Resolves the drop target at `point` for `dragging_pane_id` (C# `ResolveDropTarget`).
    pub fn resolve_drop_target(
        &self,
        point: Vec2,
        dragging_pane_id: Option<&str>,
        allow_float_fallback: bool,
    ) -> Option<DockDropTarget> {
        self.inner.borrow().workspace.resolve_drop_target(
            point,
            dragging_pane_id,
            allow_float_fallback,
        )
    }

    /// Returns the currently active drag drop target, if any.
    pub fn active_drop_target(&self) -> Option<DockDropTarget> {
        self.inner.borrow().workspace.active_drop_target().cloned()
    }

    /// Returns the id of the pane currently being dragged, if any.
    pub fn dragging_pane_id(&self) -> Option<String> {
        self.inner
            .borrow()
            .workspace
            .dragging_pane_id()
            .map(ToOwned::to_owned)
    }

    /// Returns true while a pane drag (same-host or external) is active.
    pub fn is_dragging_pane(&self) -> bool {
        self.inner.borrow().workspace.is_dragging_pane()
    }

    /// Returns true while a dock splitter drag is active/captured.
    pub fn is_dragging_splitter(&self) -> bool {
        self.inner.borrow().workspace.is_dragging_splitter()
    }

    /// Begins dragging `pane_id` from an external host region (e.g. a shell `DockZoneHost`) into
    /// this workspace or another attached external zone (C# `BeginExternalPaneDrag`).
    pub fn begin_external_pane_drag(&self, pane_id: &str, pointer: Vec2) -> bool {
        let mut inner = self.inner.borrow_mut();
        if !inner.workspace.begin_external_pane_drag(pane_id, pointer) {
            return false;
        }
        let target = inner.workspace.active_drop_target().cloned();
        inner.drag_press = None;
        inner.pressed_button = None;
        inner.dragging_chrome = false;
        inner.drag = Some(DragVisual {
            pane_id: pane_id.to_owned(),
            pointer,
            target,
        });
        true
    }

    /// Updates the live drop target and overlay preview during an external pane drag
    /// (C# `UpdateExternalPaneDrag`).
    pub fn update_external_pane_drag(&self, pointer: Vec2) -> Option<DockDropTarget> {
        let mut inner = self.inner.borrow_mut();
        let target = inner.workspace.update_external_pane_drag(pointer);
        if let Some(pane_id) = inner.workspace.dragging_pane_id().map(ToOwned::to_owned) {
            inner.drag = Some(DragVisual {
                pane_id,
                pointer,
                target: target.clone(),
            });
        } else {
            inner.drag = None;
        }
        target
    }

    /// Completes an external pane drag at `pointer` (C# `EndExternalPaneDrag`).
    /// Returns `true` when the pane moved, docked, or floated; dropping back onto the same
    /// external zone returns `false`.
    pub fn end_external_pane_drag(&self, pointer: Vec2) -> bool {
        let mut inner = self.inner.borrow_mut();
        inner.drag = None;
        inner.drag_press = None;
        let changed = inner.workspace.end_external_pane_drag(pointer);
        if changed {
            inner.last_bounds = Rect::ZERO;
        }
        changed
    }

    /// Cancels an active external pane drag without modifying layout
    /// (C# `CancelExternalPaneDrag`).
    pub fn cancel_external_pane_drag(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.workspace.cancel_external_pane_drag();
        inner.drag = None;
        inner.drag_press = None;
    }
}

impl DockHost {
    pub fn is_externally_docked(&self, pane_id: &str) -> bool {
        self.inner.borrow().workspace.is_externally_docked(pane_id)
    }

    pub fn external_zone(&self, pane_id: &str) -> Option<String> {
        self.inner
            .borrow()
            .workspace
            .external_zone(pane_id)
            .map(ToOwned::to_owned)
    }

    pub fn dock_to_external_zone(&self, pane_id: &str, zone_id: &str) -> bool {
        let mut inner = self.inner.borrow_mut();
        let ok = inner.workspace.dock_pane_to_external_zone(pane_id, zone_id);
        self.relayout(&mut inner);
        ok
    }

    pub fn release_external_pane(&self, pane_id: &str) -> bool {
        let mut inner = self.inner.borrow_mut();
        let ok = inner.workspace.release_external_pane(pane_id);
        self.relayout(&mut inner);
        ok
    }
}

impl DockHost {
    /// Controls whether the float button and dragging outside host bounds emit OS popout requests.
    pub fn set_popout_enabled(&self, enabled: bool) {
        self.inner.borrow_mut().popout_enabled = enabled;
    }

    pub fn is_popout_enabled(&self) -> bool {
        self.inner.borrow().popout_enabled
    }

    /// Requests secondary window presentation for `pane_id`, hiding it from in-host chrome.
    pub fn popout_pane(
        &self,
        pane_id: &str,
        suggested_bounds: Option<Rect>,
    ) -> Option<DockPopoutId> {
        let mut inner = self.inner.borrow_mut();
        let views = self.views.borrow();
        Self::popout_pane_inner(
            &mut inner,
            &views,
            pane_id,
            suggested_bounds,
            DockPopoutReason::Programmatic,
            self.card_inset_px(),
        )
    }

    pub fn drain_popout_requests(&self) -> Vec<DockPopoutRequest> {
        self.inner.borrow_mut().popout_requests.drain(..).collect()
    }

    pub fn drain_popout_events(&self) -> Vec<DockPopoutEvent> {
        self.inner.borrow_mut().popout_events.drain(..).collect()
    }

    pub fn popout_id(&self, pane_id: &str) -> Option<DockPopoutId> {
        self.inner.borrow().pane_popouts.get(pane_id).copied()
    }

    pub fn popout_pane_id(&self, id: DockPopoutId) -> Option<String> {
        self.inner.borrow().popouts.get(&id).cloned()
    }

    pub fn is_popped_out(&self, pane_id: &str) -> bool {
        self.inner.borrow().pane_popouts.contains_key(pane_id)
    }

    pub fn active_popouts(&self) -> Vec<(DockPopoutId, String)> {
        self.inner
            .borrow()
            .popouts
            .iter()
            .map(|(id, pane_id)| (*id, pane_id.clone()))
            .collect()
    }

    pub fn focus_popout(&self, id: DockPopoutId) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(pane_id) = inner.popouts.get(&id).cloned() else {
            return false;
        };
        inner
            .popout_events
            .push_back(DockPopoutEvent::FocusRequested { id, pane_id });
        true
    }

    /// Re-attaches a popped-out pane to the host dock tree and notifies listeners.
    pub fn redock_popout(&self, id: DockPopoutId, visible: bool) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(pane_id) = inner.popouts.remove(&id) else {
            return false;
        };
        inner.pane_popouts.remove(&pane_id);
        inner.workspace.set_pane_visible(&pane_id, visible);
        if visible {
            let _ = inner.workspace.focus_pane(&pane_id);
            Self::switch_pane_focus(&mut inner, Some(&pane_id), self.card_inset_px());
        }
        inner.last_bounds = Rect::ZERO;
        inner
            .popout_events
            .push_back(DockPopoutEvent::Redocked { id, pane_id });
        true
    }

    /// Clears popout tracking when the secondary OS window was closed directly by the host.
    pub fn notify_popout_closed(&self, id: DockPopoutId) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(pane_id) = inner.popouts.remove(&id) else {
            return false;
        };
        inner.pane_popouts.remove(&pane_id);
        inner.detached_themes.remove(&pane_id);
        inner.workspace.set_pane_visible(&pane_id, false);
        true
    }

    /// Detaches an embedded pane [`Ui`] so a host secondary window can update and render it.
    /// Whether the actions of the widgets inside the panes are kept for [`drain_pane_actions`](Self::drain_pane_actions)
    /// instead of being emitted from the host as plain [`Action`]s, which drop the widget that raised them. Off
    /// by default, and then nothing changes. On, every action is delivered once, through the drain only (never
    /// both), together with the pane and the widget id inside that pane's [`Ui`]. Turning it off drops what is
    /// still kept.
    pub fn set_retain_pane_actions(&self, on: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.retained.on = on;
        if !on {
            inner.retained.queue.clear();
        }
    }

    pub fn retains_pane_actions(&self) -> bool {
        self.inner.borrow().retained.on
    }

    /// What the widgets inside the panes raised since the last call, oldest first, as `(pane id, widget id in
    /// that pane's Ui, action)`. Empty unless [`set_retain_pane_actions`](Self::set_retain_pane_actions) is on.
    /// Call it after the frame's update: the host keeps at most 1024 and drops the oldest beyond that
    /// (counted by [`dropped_pane_actions`](Self::dropped_pane_actions)).
    pub fn drain_pane_actions(&self) -> Vec<(String, WidgetId, Action)> {
        self.inner.borrow_mut().retained.queue.drain(..).collect()
    }

    /// How many retained actions were dropped for being too many since the last time this was asked.
    pub fn dropped_pane_actions(&self) -> usize {
        std::mem::take(&mut self.inner.borrow_mut().retained.dropped)
    }

    pub fn take_pane_ui(&self, pane_id: &str) -> Option<Ui> {
        let mut inner = self.inner.borrow_mut();
        if inner.captured_pane.as_deref() == Some(pane_id) {
            inner.captured_pane = None;
        }
        inner.pane_inputs.remove(pane_id);
        let mut ui = inner.pane_uis.remove(pane_id);
        if let Some(ui) = &mut ui {
            ui.set_keyboard_elsewhere(false);
        }
        // Whoever is left over from panes that went away
        let Inner {
            workspace,
            detached_themes,
            ..
        } = &mut *inner;
        detached_themes.retain(|id, _| workspace.panes().iter().any(|pane| pane.id == *id));
        match &ui {
            Some(ui) if Self::inherits_theme(ui, self.theme.as_ref()) => {
                detached_themes.insert(pane_id.to_owned(), ui.base_theme());
            }
            _ => {
                detached_themes.remove(pane_id);
            }
        }
        ui
    }

    /// Returns a detached pane [`Ui`] back to this host when redocking from a secondary window.
    pub fn restore_pane_ui(&self, pane_id: &str, mut ui: Ui) {
        let mut inner = self.inner.borrow_mut();
        // It was away in a window of its own, perhaps on another display or under another theme. One that took the
        // host's theme when it left and still has that one has not been given a theme there: it takes the host's
        // current theme. One that was changed there keeps what it was given.
        let inheriting = match inner.detached_themes.remove(pane_id) {
            Some(had) => ui.base_theme() == had,
            None => Self::inherits_theme(&ui, self.theme.as_ref()),
        };
        if let (true, Some(theme)) = (inheriting, &self.theme) {
            ui.set_theme(*theme);
        }
        if let Some((scale, display)) = self.scales {
            ui.set_scales(scale, display);
        }
        inner.pane_inputs.remove(pane_id);
        inner.pane_uis.insert(pane_id.to_owned(), ui);
    }

    /// Returns a mutable embedded UI for a pane, creating it if missing.
    pub fn pane_ui_mut(&mut self, id: &str) -> &mut Ui {
        let (theme, scales) = (self.theme, self.scales);
        let inner = self.inner.get_mut();
        inner
            .pane_uis
            .entry(id.to_owned())
            .or_insert_with(|| Self::new_pane_ui(theme, scales))
    }

    /// Returns a mutable embedded UI for a pane, creating it if missing (shared access).
    pub fn ensure_pane_ui(&self, id: &str) -> std::cell::RefMut<'_, Ui> {
        let (theme, scales) = (self.theme, self.scales);
        std::cell::RefMut::map(self.inner.borrow_mut(), |inner| {
            inner
                .pane_uis
                .entry(id.to_owned())
                .or_insert_with(|| Self::new_pane_ui(theme, scales))
        })
    }

    /// Returns true when a pane has an embedded UI.
    pub fn has_pane_ui(&self, id: &str) -> bool {
        self.inner.borrow().pane_uis.contains_key(id)
    }
}

impl DockHost {
    /// A pane UI made after the host was attached starts out in the host's theme and scales.
    fn new_pane_ui(theme: Option<Theme>, scales: Option<(f32, f32)>) -> Ui {
        let mut ui = Ui::new();
        if let Some(theme) = theme {
            ui.set_theme(theme);
        }
        if let Some((scale, display)) = scales {
            ui.set_scales(scale, display);
        }
        ui
    }

    /// Whether a pane UI takes the host's theme: its own theme is the default one nobody changed or the one the
    /// host gave it last. A theme set on it by the program (`Ui::set_theme`) is its own and is left alone.
    fn inherits_theme(ui: &Ui, given: Option<&Theme>) -> bool {
        let own = ui.base_theme();
        own == Theme::default() || given == Some(&own)
    }

    fn active_target_pane(inner: &Inner) -> Option<String> {
        inner
            .focused_pane
            .clone()
            .or_else(|| inner.workspace.active_pane_id().map(ToOwned::to_owned))
    }

    fn captured_target_pane(inner: &Inner, card_inset: f32) -> Option<(String, Rect)> {
        let cap_id = inner.captured_pane.as_ref()?;
        Self::pane_body_bounds(inner, cap_id, card_inset).map(|b| (cap_id.clone(), b))
    }

    fn popout_pane_inner(
        inner: &mut Inner,
        views: &HashMap<String, DockPaneView>,
        pane_id: &str,
        suggested_bounds: Option<Rect>,
        reason: DockPopoutReason,
        card_inset: f32,
    ) -> Option<DockPopoutId> {
        if let Some(&existing) = inner.pane_popouts.get(pane_id) {
            inner
                .popout_events
                .push_back(DockPopoutEvent::FocusRequested {
                    id: existing,
                    pane_id: pane_id.to_owned(),
                });
            return Some(existing);
        }
        let view = views.get(pane_id)?;
        inner.next_popout_id = inner.next_popout_id.wrapping_add(1).max(1);
        let id = DockPopoutId::new(inner.next_popout_id);
        Self::close_pane_inner(inner, pane_id, card_inset);
        inner.popouts.insert(id, pane_id.to_owned());
        inner.pane_popouts.insert(pane_id.to_owned(), id);
        inner.popout_requests.push_back(DockPopoutRequest {
            id,
            pane_id: pane_id.to_owned(),
            title: view.title.clone(),
            icon: view.icon.clone(),
            suggested_bounds,
            reason,
        });
        inner.last_bounds = Rect::ZERO;
        Some(id)
    }

    fn close_pane_inner(inner: &mut Inner, pane_id: &str, card_inset: f32) {
        if inner.captured_pane.as_deref() == Some(pane_id) {
            inner.captured_pane = None;
            inner.release_pane_capture = true;
        }
        if let Some(ui) = inner.pane_uis.get_mut(pane_id) {
            ui.cancel_capture();
        }
        if inner.focused_pane.as_deref() == Some(pane_id) {
            Self::switch_pane_focus(inner, None, card_inset);
        }
        inner.workspace.set_pane_visible(pane_id, false);
        inner.last_bounds = Rect::ZERO;
    }

    fn switch_pane_focus(inner: &mut Inner, next: Option<&str>, card_inset: f32) {
        let prev = inner.focused_pane.clone();
        if prev.as_deref() == next {
            return;
        }
        if let Some(old_id) = prev.as_deref() {
            if let Some(bounds) = Self::pane_body_bounds(inner, old_id, card_inset) {
                let (bounds, _) = Self::pane_geometry(inner, old_id, bounds);
                let mut input = inner.pane_inputs.remove(old_id).unwrap_or_default();
                input.push_at(0.0, InputEvent::Focus(false));
                if let Some(ui) = inner.pane_uis.get_mut(old_id) {
                    ui.update(&input, bounds, 0.0);
                }
                input.end_frame();
                inner.pane_inputs.insert(old_id.to_owned(), input);
            } else if let Some(input) = inner.pane_inputs.get_mut(old_id) {
                input.push_at(0.0, InputEvent::Focus(false));
                input.end_frame();
            }
        }
        inner.focused_pane = next.map(ToOwned::to_owned);
        if let Some(new_id) = next {
            if let Some(bounds) = Self::pane_body_bounds(inner, new_id, card_inset) {
                let (bounds, _) = Self::pane_geometry(inner, new_id, bounds);
                let mut input = inner.pane_inputs.remove(new_id).unwrap_or_default();
                input.modifiers = inner.last_modifiers;
                input.push_at(0.0, InputEvent::Focus(true));
                if let Some(ui) = inner.pane_uis.get_mut(new_id) {
                    ui.update(&input, bounds, 0.0);
                }
                input.end_frame();
                inner.pane_inputs.insert(new_id.to_owned(), input);
            }
        }
    }

    fn pane_geometry(inner: &Inner, pane_id: &str, slot: Rect) -> (Rect, Vec2) {
        inner
            .reveals
            .get(pane_id)
            .map_or((slot, Vec2::ZERO), |reveal| {
                (reveal.body, reveal.offset(slot))
            })
    }

    fn pane_body_bounds(inner: &Inner, pane_id: &str, card_inset: f32) -> Option<Rect> {
        inner
            .workspace
            .arranged_groups()
            .iter()
            .find(|g| g.active_pane_id.as_deref() == Some(pane_id))
            .map(|g| inset_rect(g.body_rect, card_inset))
            .or_else(|| {
                inner
                    .workspace
                    .arranged_floating()
                    .iter()
                    .find(|f| f.pane_id == pane_id)
                    .map(|f| inset_rect(f.body_rect, card_inset))
            })
    }

    fn pane_body_at(inner: &Inner, point: Vec2, card_inset: f32) -> Option<(String, Rect)> {
        // Floating windows sit above docked groups; check them in reverse draw order first.
        for win in inner.workspace.arranged_floating().iter().rev() {
            let body = inset_rect(win.body_rect, card_inset);
            if body.contains(point) {
                return Some((win.pane_id.clone(), body));
            }
        }
        for group in inner.workspace.arranged_groups() {
            let body = inset_rect(group.body_rect, card_inset);
            if !group.is_center_slot && body.contains(point) {
                if let Some(active) = &group.active_pane_id {
                    return Some((active.clone(), body));
                }
            }
        }
        None
    }

    fn absorb_pane_ui(
        ctx: &mut EventCtx,
        ui: &mut Ui,
        pane_id: &str,
        retained: &mut Retained,
    ) -> bool {
        for (id, action) in ui.drain_actions() {
            if retained.on {
                retained.push(pane_id, id, action);
            } else {
                ctx.emit(action);
            }
        }
        if let Some(text) = ui.take_clipboard() {
            ctx.copy_text(text);
        }
        if ui.needs_redraw() {
            ctx.redraw();
        }
        if ui.take_smooth_requested() {
            ctx.request_smooth();
        }
        if let Some(seconds) = ui.redraw_after_seconds() {
            ctx.redraw_after(seconds);
        }
        ui.captured().is_some()
    }

    fn forward_pane_event_inner(
        ctx: &mut EventCtx,
        inner: &mut Inner,
        views: &RefCell<HashMap<String, DockPaneView>>,
        pane_id: &str,
        bounds: Rect,
        event: &Event,
        dt: f32,
    ) -> bool {
        if Self::forward_to_pane_ui(ctx, inner, pane_id, bounds, event, dt) {
            return true;
        }
        let mut views = views.borrow_mut();
        views
            .get_mut(pane_id)
            .and_then(|v| v.event_handler.as_mut())
            .is_some_and(|handler| handler(ctx, event, pane_id, bounds))
    }

    fn forward_to_pane_ui(
        ctx: &mut EventCtx,
        inner: &mut Inner,
        pane_id: &str,
        bounds: Rect,
        event: &Event,
        dt: f32,
    ) -> bool {
        if !inner.pane_uis.contains_key(pane_id) {
            return false;
        }
        let (bounds, offset) = Self::pane_geometry(inner, pane_id, bounds);
        let mut input = inner.pane_inputs.remove(pane_id).unwrap_or_default();
        input.mouse = event.mouse - offset;
        input.modifiers = event.modifiers;
        let mut input_event = event.event.clone();
        match &mut input_event {
            InputEvent::Pointer(pointer) => pointer.position -= offset,
            InputEvent::MouseMotion(point) => *point -= offset,
            _ => {}
        }
        input.push_at(event.time, input_event);
        let captured = if let Some(ui) = inner.pane_uis.get_mut(pane_id) {
            ui.update(&input, bounds, dt);
            Self::absorb_pane_ui(ctx, ui, pane_id, &mut inner.retained)
        } else {
            false
        };
        input.end_frame();
        inner.pane_inputs.insert(pane_id.to_owned(), input);
        if captured {
            inner.captured_pane = Some(pane_id.to_owned());
        } else if inner.captured_pane.as_deref() == Some(pane_id) {
            inner.captured_pane = None;
        }
        true
    }
}

#[cfg(test)]
mod splitter_tests {
    use super::*;
    use horizon_docking::DockPane;
    use horizon_input::{InputEvent, Pointer};

    #[test]
    fn pane_reveal_resizes_center_and_keeps_a_fixed_content_viewport() {
        let _appearance = crate::Appearance::default().enter();
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
        for side in [DockSide::Left, DockSide::Right, DockSide::Bottom] {
            let mut dock = DockHost::new();
            dock.workspace_mut().set_has_center_slot(true);
            let mut pane = DockPane::new("tool");
            pane.default_side = side;
            pane.default_visible = false;
            dock.register_pane(pane, DockPaneView::new("tool", "Tool"))
                .unwrap();
            dock.ensure_layout(&mut dock.inner.borrow_mut(), bounds);
            assert_eq!(dock.target_center_rect(bounds), Some(bounds));
            assert!(dock.set_pane_open("tool", true, true));
            assert!(dock.any_pane_animating());
            let target = dock.target_center_rect(bounds).unwrap();
            let extent = |r: Rect| {
                if side == DockSide::Bottom {
                    r.height
                } else {
                    r.width
                }
            };
            assert!(extent(target) < extent(bounds));
            assert_eq!(dock.workspace().arranged_center(), Some(bounds));
            let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::inter());
            dock.tick(&mut ctx, 1.0 / 120.0);
            assert!(ctx.smooth_requested());
            let first = dock.workspace().arranged_center().unwrap();
            assert!(extent(target) < extent(first) && extent(first) < extent(bounds));
            let body = dock.pane_content_bounds("tool").unwrap();
            let fixed = DockHost::pane_geometry(&dock.inner.borrow(), "tool", body).0;
            dock.tick(&mut ctx, 1.0 / 120.0);
            let body = dock.pane_content_bounds("tool").unwrap();
            assert_eq!(
                DockHost::pane_geometry(&dock.inner.borrow(), "tool", body).0,
                fixed
            );
            for _ in 0..44 {
                dock.tick(&mut ctx, 1.0 / 240.0);
            }
            assert!(!dock.any_pane_animating());
            assert_eq!(dock.workspace().arranged_center(), Some(target));

            assert!(dock.set_pane_open("tool", false, true));
            assert_eq!(dock.target_center_rect(bounds), Some(bounds));
            for _ in 0..36 {
                dock.tick(&mut ctx, 1.0 / 240.0);
            }
            assert!(!dock.any_pane_animating());
            assert!(!dock.workspace().is_pane_visible("tool"));
            assert!(dock.pane_content_bounds("tool").is_none());
            assert_eq!(dock.workspace().arranged_center(), Some(bounds));
        }
    }

    #[test]
    fn reversing_a_pane_slide_preserves_its_current_geometry_and_reduced_motion_snaps() {
        let _appearance = crate::Appearance::default().enter();
        let mut dock = DockHost::new();
        dock.workspace_mut().set_has_center_slot(true);
        dock.register_pane(DockPane::new("tool"), DockPaneView::new("tool", "Tool"))
            .unwrap();
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
        dock.ensure_layout(&mut dock.inner.borrow_mut(), bounds);
        let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::inter());
        assert!(dock.set_pane_open("tool", false, true));
        dock.tick(&mut ctx, 1.0 / 120.0);
        let before = dock.workspace().arranged_center();
        assert!(dock.set_pane_open("tool", true, true));
        assert_eq!(dock.workspace().arranged_center(), before);
        let _reduced = crate::Appearance {
            reduce_motion: true,
            ..Default::default()
        }
        .enter();
        assert!(dock.set_pane_open("tool", false, true));
        assert!(!dock.any_pane_animating());
        assert_eq!(dock.workspace().arranged_center(), Some(bounds));
        assert!(!dock.set_pane_open("missing", true, true));
        assert!(dock.set_pane_open("tool", true, false));
        assert!(!dock.any_pane_animating());
        assert!(dock.workspace().is_pane_visible("tool"));
    }

    #[test]
    fn is_dragging_splitter_tracks_splitter_drag_lifecycle() {
        let mut host = DockHost::new();
        host.register_pane(DockPane::new("left"), DockPaneView::new("left", "Left"))
            .unwrap();
        host.register_pane(DockPane::new("right"), DockPaneView::new("right", "Right"))
            .unwrap();
        host.dock_to("right", DockSide::Right, Some("left"), 0.5);
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
        host.ensure_layout(&mut host.inner.borrow_mut(), bounds);
        let hit_center = host
            .inner
            .borrow()
            .workspace
            .arranged_splitters()
            .first()
            .expect("split layout must produce a splitter")
            .hit_rect
            .center();
        assert!(!host.is_dragging_splitter());

        let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::inter());
        let down = Event {
            time: 0.0,
            event: InputEvent::Pointer(Pointer {
                id: 0,
                kind: horizon_input::PointerKind::Mouse,
                phase: Phase::Down,
                position: hit_center,
                button: MouseButton::Left,
                pressure: 1.0,
                tilt: Vec2::ZERO,
                eraser: false,
            }),
            modifiers: Modifiers::default(),
            mouse: hit_center,
        };
        host.event(&mut ctx, &down);
        assert!(host.is_dragging_splitter());

        let up_pos = hit_center + Vec2::new(20.0, 0.0);
        let up = Event {
            time: 0.016,
            event: InputEvent::Pointer(Pointer {
                id: 0,
                kind: horizon_input::PointerKind::Mouse,
                phase: Phase::Up,
                position: up_pos,
                button: MouseButton::Left,
                pressure: 0.0,
                tilt: Vec2::ZERO,
                eraser: false,
            }),
            modifiers: Modifiers::default(),
            mouse: up_pos,
        };
        host.event(&mut ctx, &up);
        assert!(!host.is_dragging_splitter());
    }
}
