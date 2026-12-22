use horizon_core::Rect;
use horizon_input::{GamepadInput, InputState, Key};

use crate::{Ui, WidgetId};

/// Direction for 2D spatial navigation (logical UI coords: +Y down).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
}

impl NavDirection {
    pub fn from_delta(right: i32, down: i32) -> Option<Self> {
        match (right.signum(), down.signum()) {
            (-1, 0) => Some(Self::Left),
            (1, 0) => Some(Self::Right),
            (0, -1) => Some(Self::Up),
            (0, 1) => Some(Self::Down),
            _ => None,
        }
    }

    fn vector(self) -> (f32, f32) {
        match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            // +Y is down in UI coordinates.
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
        }
    }
}

/// Opaque focus target id supplied by host/UI runtime.
pub type FocusId = WidgetId;

/// Minimal node snapshot for spatial navigation.
#[derive(Clone, Debug)]
pub struct FocusNode {
    pub id: FocusId,
    pub bounds: Rect,
    pub enabled: bool,
    pub visible: bool,
    pub focusable: bool,
    /// Optional group name/id for group traversal (e.g. toolbar row, form section).
    pub group: Option<u64>,
    /// Whether this node handles left/right internally (slider/selector) before nav moves.
    pub handles_horizontal: bool,
    /// Whether this node handles up/down internally (list).
    pub handles_vertical: bool,
}

impl FocusNode {
    pub fn is_navigable(&self) -> bool {
        self.focusable
            && self.enabled
            && self.visible
            && self.bounds.width > 0.0
            && self.bounds.height > 0.0
    }
}

/// Result of a navigation action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavAction {
    FocusChanged {
        from: Option<FocusId>,
        to: Option<FocusId>,
    },
    Activate(FocusId),
    Adjust {
        id: FocusId,
        delta: i32,
    },
    /// Host should route directional input into the focused widget first.
    RouteDirection {
        id: FocusId,
        dir: NavDirection,
    },
}

/// Host integration adapter. Implemented by UI runtime/host layer.
pub trait FocusHost {
    fn nodes(&self) -> &[FocusNode];
    fn current_focus(&self) -> Option<FocusId>;
    fn set_focus(&mut self, id: Option<FocusId>);
    /// Called when activation (Enter/Space/gamepad A) is pressed on focused node.
    fn activate(&mut self, id: FocusId);
    /// Called when horizontal adjust is requested and node opts in; return true if consumed.
    fn adjust(&mut self, _id: FocusId, _delta: i32) -> bool {
        false
    }
    /// Called when node wants to consume directional movement itself; return true if consumed.
    fn route_direction(&mut self, _id: FocusId, _dir: NavDirection) -> bool {
        false
    }
    /// Optional accessibility/focus announcement hook.
    fn announce_focus(&mut self, _id: Option<FocusId>) {}
    /// Modal/scope root id filter: only descendants/allowed nodes should be navigable.
    fn modal_scope(&self) -> Option<FocusId> {
        None
    }
    fn is_in_scope(&self, _id: FocusId, _scope: FocusId) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepeatKind {
    None,
    Direction(NavDirection),
    Next,
    Previous,
}

/// Stateful 2D/gamepad/keyboard navigation controller.
#[derive(Clone, Debug)]
pub struct FocusNavigator {
    pub wrap: bool,
    pub keys_enabled: bool,
    pub gamepad_enabled: bool,
    pub initial_delay: f32,
    pub repeat_delay: f32,
    repeat_kind: RepeatKind,
    repeat_timer: f32,
    repeating: bool,
    last_focus: Option<FocusId>,
    restore_focus: Option<FocusId>,
}

impl Default for FocusNavigator {
    fn default() -> Self {
        Self {
            wrap: true,
            keys_enabled: true,
            gamepad_enabled: true,
            initial_delay: 0.35,
            repeat_delay: 0.08,
            repeat_kind: RepeatKind::None,
            repeat_timer: 0.0,
            repeating: false,
            last_focus: None,
            restore_focus: None,
        }
    }
}

impl FocusNavigator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_repeat(&mut self) {
        self.repeat_kind = RepeatKind::None;
        self.repeat_timer = 0.0;
        self.repeating = false;
    }

    fn start_repeat(&mut self, kind: RepeatKind) {
        self.repeat_kind = kind;
        self.repeat_timer = 0.0;
        self.repeating = false;
    }

    pub fn sync<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        let nodes = host.nodes();
        let cur = host.current_focus();
        let valid = cur.is_some_and(|id| self.is_selectable(host, nodes, id));
        if valid {
            self.last_focus = cur;
            return None;
        }
        if cur.is_some() {
            host.set_focus(None);
            host.announce_focus(None);
            let from = cur;
            self.last_focus = None;
            return Some(NavAction::FocusChanged { from, to: None });
        }
        None
    }

    pub fn select<H: FocusHost>(&mut self, host: &mut H, id: Option<FocusId>) -> Option<NavAction> {
        let nodes = host.nodes();
        let next = id.filter(|nid| self.is_selectable(host, nodes, *nid));
        let from = host.current_focus();
        if from == next {
            return None;
        }
        host.set_focus(next);
        host.announce_focus(next);
        if next.is_some() {
            self.last_focus = next;
        }
        Some(NavAction::FocusChanged { from, to: next })
    }

    /// Save current focus (call before opening modal/menu) so it can be restored later.
    pub fn remember_focus<H: FocusHost>(&mut self, host: &H) {
        self.restore_focus = host.current_focus().or(self.last_focus);
    }

    /// Restore previously remembered focus if still valid.
    pub fn restore_focus<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        let wanted = self.restore_focus;
        self.restore_focus = None;
        if let Some(id) = wanted {
            if self.select(host, Some(id)).is_some() {
                return Some(NavAction::FocusChanged {
                    from: host.current_focus(),
                    to: Some(id),
                });
            }
            // select() already handled; if invalid fall through to first.
        }
        self.select_first(host)
    }

    pub fn select_first<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        let nodes = host.nodes();
        let first = nodes
            .iter()
            .find(|n| self.is_selectable(host, nodes, n.id))
            .map(|n| n.id);
        self.select(host, first)
    }

    pub fn next<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        self.step(host, 1)
    }

    pub fn previous<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        self.step(host, -1)
    }

    fn step<H: FocusHost>(&mut self, host: &mut H, by: i32) -> Option<NavAction> {
        let nodes = host.nodes();
        let selectable: Vec<FocusId> = nodes
            .iter()
            .filter(|n| self.is_selectable(host, nodes, n.id))
            .map(|n| n.id)
            .collect();
        if selectable.is_empty() {
            return self.select(host, None);
        }
        let cur = host.current_focus();
        let idx = cur.and_then(|id| selectable.iter().position(|x| *x == id));
        let next = match idx {
            None => Some(if by > 0 {
                selectable[0]
            } else {
                *selectable.last().unwrap()
            }),
            Some(i) => {
                let ni = i as i32 + by;
                if ni < 0 || ni >= selectable.len() as i32 {
                    if !self.wrap {
                        return None;
                    }
                    let len = selectable.len() as i32;
                    Some(selectable[((ni % len + len) % len) as usize])
                } else {
                    Some(selectable[ni as usize])
                }
            }
        };
        self.select(host, next)
    }

    pub fn move_direction<H: FocusHost>(
        &mut self,
        host: &mut H,
        dir: NavDirection,
    ) -> Option<NavAction> {
        let nodes: Vec<FocusNode> = host.nodes().to_vec();
        let nodes = nodes.as_slice();
        let cur = host
            .current_focus()
            .filter(|id| self.is_selectable(host, nodes, *id));
        let Some(cur_id) = cur else {
            return self.select_first(host);
        };

        // Route to focused control first (slider/list/etc).
        let node = nodes.iter().find(|n| n.id == cur_id).cloned();
        if let Some(n) = node {
            let wants_route = match dir {
                NavDirection::Left | NavDirection::Right => n.handles_horizontal,
                NavDirection::Up | NavDirection::Down => n.handles_vertical,
            };
            if wants_route && host.route_direction(cur_id, dir) {
                return Some(NavAction::RouteDirection { id: cur_id, dir });
            }
            if matches!(dir, NavDirection::Left | NavDirection::Right)
                && host.adjust(cur_id, if dir == NavDirection::Right { 1 } else { -1 })
            {
                return Some(NavAction::Adjust {
                    id: cur_id,
                    delta: if dir == NavDirection::Right { 1 } else { -1 },
                });
            }
        }

        let Some(from) = nodes.iter().find(|n| n.id == cur_id) else {
            return self.select_first(host);
        };
        let (dx, dy) = dir.vector();
        let mut best: Option<(FocusId, f32)> = None;
        let mut wrap_best: Option<(FocusId, f32)> = None;
        for cand in nodes
            .iter()
            .filter(|n| n.id != cur_id && self.is_selectable(host, nodes, n.id))
        {
            let (score, ahead) = spatial_score(from.bounds, cand.bounds, dx, dy);
            if ahead {
                if best.map(|(_, s)| score < s).unwrap_or(true) {
                    best = Some((cand.id, score));
                }
            } else {
                let back = back_score(from.bounds, cand.bounds, dx, dy);
                if wrap_best.map(|(_, s)| back < s).unwrap_or(true) {
                    wrap_best = Some((cand.id, back));
                }
            }
        }
        let target = best
            .or(if self.wrap { wrap_best } else { None })
            .map(|(id, _)| id);
        if let Some(id) = target {
            return self.select(host, Some(id));
        }
        None
    }

    pub fn activate<H: FocusHost>(&mut self, host: &mut H) -> Option<NavAction> {
        let id = host.current_focus()?;
        let nodes = host.nodes();
        if !self.is_selectable(host, nodes, id) {
            return None;
        }
        host.activate(id);
        Some(NavAction::Activate(id))
    }

    /// Handles key down/up state for keyboard navigation. Call on key events.
    pub fn handle_key<H: FocusHost>(
        &mut self,
        host: &mut H,
        key: Key,
        down: bool,
    ) -> Option<NavAction> {
        if !self.keys_enabled {
            return None;
        }
        let dir = match key {
            Key::Left => Some(NavDirection::Left),
            Key::Right => Some(NavDirection::Right),
            Key::Up => Some(NavDirection::Up),
            Key::Down => Some(NavDirection::Down),
            _ => None,
        };
        if let Some(dir) = dir {
            if down {
                self.repeat_kind = RepeatKind::Direction(dir);
                self.repeat_timer = 0.0;
                self.repeating = false;
                return self.move_direction(host, dir);
            } else if self.repeat_kind == RepeatKind::Direction(dir) {
                self.clear_repeat();
            }
            return None;
        }
        match key {
            Key::Tab if down => {
                // Group/linear traversal: Shift+Tab is handled by host via modifiers; default next.
                self.repeat_kind = RepeatKind::Next;
                self.repeat_timer = 0.0;
                self.repeating = false;
                self.next(host)
            }
            Key::Enter | Key::KeypadEnter | Key::Space if down => self.activate(host),
            _ => None,
        }
    }

    /// Call every frame/update with dt seconds for stateful repeat.
    pub fn tick<H: FocusHost>(&mut self, host: &mut H, dt: f32) -> Option<NavAction> {
        let kind = self.repeat_kind;
        if matches!(kind, RepeatKind::None) {
            return None;
        }
        self.repeat_timer += dt.max(0.0);
        let threshold = if self.repeating {
            self.repeat_delay
        } else {
            self.initial_delay
        };
        if self.repeat_timer < threshold {
            return None;
        }
        self.repeat_timer = 0.0;
        self.repeating = true;
        match kind {
            RepeatKind::Direction(dir) => self.move_direction(host, dir),
            RepeatKind::Next => self.next(host),
            RepeatKind::Previous => self.previous(host),
            RepeatKind::None => None,
        }
    }

    fn is_selectable<H: FocusHost>(&self, host: &H, nodes: &[FocusNode], id: FocusId) -> bool {
        let Some(node) = nodes.iter().find(|n| n.id == id) else {
            return false;
        };
        if !node.is_navigable() {
            return false;
        }
        if let Some(scope) = host.modal_scope() {
            if !host.is_in_scope(id, scope) {
                return false;
            }
        }
        true
    }
}

fn extent(rect: Rect, dx: f32, dy: f32) -> f32 {
    (dx.abs() * rect.width + dy.abs() * rect.height) * 0.5
}

fn spatial_score(from: Rect, cand: Rect, dx: f32, dy: f32) -> (f32, bool) {
    let cx = (cand.x + cand.width * 0.5) - (from.x + from.width * 0.5);
    let cy = (cand.y + cand.height * 0.5) - (from.y + from.height * 0.5);
    let forward = cx * dx + cy * dy;
    let along = forward - extent(from, dx, dy) - extent(cand, dx, dy);
    let aside = (cx - forward * dx).hypot(cy - forward * dy);
    let ax = -dy;
    let ay = dx;
    let reach = extent(from, ax, ay) + extent(cand, ax, ay);
    let ahead = forward > 0.0 && aside - reach <= forward;
    let score = along.abs() + aside * 1.0;
    (score, ahead)
}

fn back_score(from: Rect, cand: Rect, dx: f32, dy: f32) -> f32 {
    let cx = (cand.x + cand.width * 0.5) - (from.x + from.width * 0.5);
    let cy = (cand.y + cand.height * 0.5) - (from.y + from.height * 0.5);
    let forward = cx * dx + cy * dy;
    let aside = (cx - forward * dx).hypot(cy - forward * dy);
    forward + aside * 2.5
}

/// Concrete host adapter usable by Ui/runtime without borrowing Ui internals.
#[derive(Clone, Debug, Default)]
pub struct SimpleFocusHost {
    pub nodes: Vec<FocusNode>,
    pub current: Option<FocusId>,
    pub modal_scope_id: Option<FocusId>,
    /// When modal scope is set, only these ids are navigable (plus scope id itself).
    pub modal_members: Vec<FocusId>,
    pub last_activated: Option<FocusId>,
    pub last_adjusted: Option<(FocusId, i32)>,
    pub last_routed: Option<(FocusId, NavDirection)>,
    pub announced: Option<Option<FocusId>>,
}

impl SimpleFocusHost {
    pub fn new(nodes: Vec<FocusNode>, current: Option<FocusId>) -> Self {
        Self {
            nodes,
            current,
            ..Self::default()
        }
    }

    pub fn set_modal_scope(&mut self, scope: Option<FocusId>, members: Vec<FocusId>) {
        self.modal_scope_id = scope;
        self.modal_members = members;
    }

    pub fn clear_modal_scope(&mut self) {
        self.modal_scope_id = None;
        self.modal_members.clear();
    }
}

impl FocusHost for SimpleFocusHost {
    fn nodes(&self) -> &[FocusNode] {
        &self.nodes
    }

    fn current_focus(&self) -> Option<FocusId> {
        self.current
    }

    fn set_focus(&mut self, id: Option<FocusId>) {
        self.current = id;
    }

    fn activate(&mut self, id: FocusId) {
        self.last_activated = Some(id);
    }

    fn adjust(&mut self, id: FocusId, delta: i32) -> bool {
        self.last_adjusted = Some((id, delta));
        // Host/runtime can decide actual handling; returning false lets spatial move happen when not handled.
        // For real integration, host should set handles_horizontal/vertical on nodes or override.
        false
    }

    fn route_direction(&mut self, id: FocusId, dir: NavDirection) -> bool {
        self.last_routed = Some((id, dir));
        false
    }

    fn announce_focus(&mut self, id: Option<FocusId>) {
        self.announced = Some(id);
    }

    fn modal_scope(&self) -> Option<FocusId> {
        self.modal_scope_id
    }

    fn is_in_scope(&self, id: FocusId, scope: FocusId) -> bool {
        id == scope || self.modal_members.is_empty() || self.modal_members.contains(&id)
    }
}

/// One-liner host integration: drive focus nav from real keyboard/gamepad-like input state.
/// Call this from Ui update/tick: `let action = horizon_ui::navigation::handle_input(&mut nav, &mut host, input, dt);`
pub fn handle_input<H: FocusHost>(
    nav: &mut FocusNavigator,
    host: &mut H,
    input: &InputState,
    dt: f32,
) -> Option<NavAction> {
    // Sync stale focus first (disabled/hidden/modal changes).
    let _ = nav.sync(host);

    // A game pad's d-pad steps the focus the way the arrow keys do.
    for (button, dir) in [
        (GamepadInput::DPadLeft, NavDirection::Left),
        (GamepadInput::DPadRight, NavDirection::Right),
        (GamepadInput::DPadUp, NavDirection::Up),
        (GamepadInput::DPadDown, NavDirection::Down),
    ] {
        if input
            .gamepads
            .connected()
            .any(|pad| pad.button(button).pressed || pad.button(button).repeated)
        {
            nav.clear_repeat();
            let action = nav.move_direction(host, dir);
            if action.is_some() {
                return action;
            }
        }
    }

    // Keyboard arrows / d-pad mapped keys.
    let key_dir = [
        (Key::Left, NavDirection::Left),
        (Key::Right, NavDirection::Right),
        (Key::Up, NavDirection::Up),
        (Key::Down, NavDirection::Down),
    ];
    for (key, dir) in key_dir {
        if input.pressed(key) || input.key(key).repeated {
            nav.clear_repeat();
            let action = nav.move_direction(host, dir);
            if input.pressed(key) {
                nav.start_repeat(RepeatKind::Direction(dir));
            }
            if action.is_some() {
                return action;
            }
        }
        if input.released(key) {
            // clear_repeat is safe even if different kind; stateful repeat only tracks one kind.
            // We can't inspect private kind here except via behavior; just clear on release.
            nav.clear_repeat();
        }
    }

    // Activate.
    let pad_pressed = |button: GamepadInput| {
        input
            .gamepads
            .connected()
            .any(|pad| pad.button(button).pressed)
    };
    if input.pressed(Key::Enter)
        || input.pressed(Key::KeypadEnter)
        || input.pressed(Key::Space)
        || pad_pressed(GamepadInput::A)
    {
        if let Some(action) = nav.activate(host) {
            return Some(action);
        }
    }

    // Tab traversal (group/linear fallback).
    if input.pressed(Key::Tab) {
        return if input.modifiers.shift {
            nav.previous(host)
        } else {
            nav.next(host)
        };
    }

    nav.tick(host, dt)
}

/// Real FocusHost adapter over `Ui` focusable geometry/order.
pub struct UiFocusHost<'a> {
    ui: &'a mut Ui,
    nodes: Vec<FocusNode>,
    modal_scope_id: Option<FocusId>,
    activated: Option<FocusId>,
    adjusted: Option<(FocusId, i32)>,
}

impl<'a> UiFocusHost<'a> {
    pub fn new(ui: &'a mut Ui) -> Self {
        let mut host = Self {
            ui,
            nodes: Vec::new(),
            modal_scope_id: None,
            activated: None,
            adjusted: None,
        };
        host.refresh_nodes();
        host
    }

    pub fn with_modal_scope(mut self, scope: Option<FocusId>) -> Self {
        self.modal_scope_id = scope;
        self
    }

    pub fn refresh_nodes(&mut self) {
        self.nodes.clear();
        for id in self.ui.focusable_order() {
            if !self.ui.is_focusable(id) {
                continue;
            }
            let Some(bounds) = self.ui.bounds(id) else {
                continue;
            };
            self.nodes.push(FocusNode {
                id,
                bounds,
                enabled: true,
                visible: true,
                focusable: true,
                group: None,
                handles_horizontal: false,
                handles_vertical: false,
            });
        }
    }

    pub fn into_parts(self) -> (Option<FocusId>, Option<(FocusId, i32)>) {
        (self.activated, self.adjusted)
    }

    pub fn activated(&self) -> Option<FocusId> {
        self.activated
    }

    pub fn take_activated(&mut self) -> Option<FocusId> {
        self.activated.take()
    }
}

impl FocusHost for UiFocusHost<'_> {
    fn nodes(&self) -> &[FocusNode] {
        &self.nodes
    }

    fn current_focus(&self) -> Option<FocusId> {
        self.ui.navigation_selection().or_else(|| self.ui.focused())
    }

    fn set_focus(&mut self, id: Option<FocusId>) {
        self.ui.set_focus(id);
    }

    fn activate(&mut self, id: FocusId) {
        self.activated = Some(id);
    }

    fn adjust(&mut self, id: FocusId, delta: i32) -> bool {
        self.adjusted = Some((id, delta));
        false
    }

    fn modal_scope(&self) -> Option<FocusId> {
        self.modal_scope_id
    }

    fn is_in_scope(&self, id: FocusId, scope: FocusId) -> bool {
        let mut cur = Some(id);
        while let Some(node) = cur {
            if node == scope {
                return true;
            }
            cur = self.ui.parent(node);
        }
        false
    }
}

/// One-liner for Ui: `horizon_ui::navigation::handle_ui_input(&mut nav, &mut ui, input, dt, modal_scope);`
pub fn handle_ui_input(
    nav: &mut FocusNavigator,
    ui: &mut Ui,
    input: &InputState,
    dt: f32,
    modal_scope: Option<WidgetId>,
) -> Option<NavAction> {
    let mut host = UiFocusHost::new(ui).with_modal_scope(modal_scope);
    handle_input(nav, &mut host, input, dt)
}
