//! Bridge connecting [`DockHost`] popout requests/events with [`SecondaryWindowQueue`].
//!
//! Moves the live embedded pane [`Ui`] between the primary [`DockHost`] and
//! secondary native OS windows (`SecondaryWindowRegistry`) while preserving
//! portable intra-window floating on browsers (`wasm32`), reporting unsupported
//! browser popouts cleanly, forwarding child actions/focus/clipboard, and
//! restoring live pane UIs on OS window close or host shutdown.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::presentation::Presentation2D;
use crate::secondary::{
    ClosePolicy, SecondaryCloseReason, SecondaryWindowBounds, SecondaryWindowEvent,
    SecondaryWindowId, SecondaryWindowQueue, SecondaryWindowRequest,
};
use crate::ui::dock_widget::{DockHost, DockPopoutEvent, DockPopoutId, DockPopoutRequest};
use crate::ui::{Action, Theme, Ui, WidgetId};

static NEXT_POPOUT_TAG: AtomicU64 = AtomicU64::new(1);

/// Returns `true` when secondary OS desktop windows can host popped-out panes.
pub const fn supports_os_popouts() -> bool {
    SecondaryWindowQueue::supports_secondary_windows()
}

/// Configuration for secondary OS windows spawned by [`PopoutRunner`].
#[derive(Clone, Debug)]
pub struct PopoutConfig {
    pub default_size: [u32; 2],
    pub min_size: Option<[u32; 2]>,
    pub resizable: bool,
    pub decorations: bool,
    pub vsync: bool,
    pub redock_on_os_close: bool,
    pub close_policy: ClosePolicy,
    pub presentation: Option<Presentation2D>,
}

impl Default for PopoutConfig {
    fn default() -> Self {
        Self {
            default_size: [540, 380],
            min_size: Some([280, 200]),
            resizable: true,
            decorations: true,
            vsync: true,
            redock_on_os_close: true,
            close_policy: ClosePolicy::AutoClose,
            presentation: None,
        }
    }
}

/// High-level notification emitted by [`PopoutRunner::pump`] for host scenes/menus.
#[derive(Clone, Debug, PartialEq)]
pub enum PopoutNotice {
    Opened {
        popout_id: DockPopoutId,
        pane_id: String,
        window_id: SecondaryWindowId,
    },
    FocusChanged {
        popout_id: DockPopoutId,
        pane_id: String,
        focused: bool,
    },
    ClipboardCopied {
        popout_id: DockPopoutId,
        pane_id: String,
        text: String,
    },
    ChildAction {
        popout_id: DockPopoutId,
        pane_id: String,
        source: WidgetId,
        action: Action,
    },
    BoundsChanged {
        popout_id: DockPopoutId,
        pane_id: String,
        bounds: SecondaryWindowBounds,
    },
    Closed {
        popout_id: DockPopoutId,
        pane_id: String,
        reason: SecondaryCloseReason,
        redocked: bool,
    },
    UnsupportedBrowserPopout {
        popout_id: DockPopoutId,
        pane_id: String,
    },
    OpenFailed {
        popout_id: DockPopoutId,
        pane_id: String,
        error: String,
    },
}

struct ActivePopout {
    authored_title: String,
    displayed_title: String,
    popout_id: DockPopoutId,
    pane_id: String,
    tag: u64,
    window_id: Option<SecondaryWindowId>,
    focused: bool,
    last_bounds: Option<SecondaryWindowBounds>,
    pending_mutations: Vec<Box<dyn FnOnce(&mut Ui)>>,
    pending_focus: bool,
    pending_close: bool,
}

/// Host controller that syncs [`DockHost`] popouts with [`SecondaryWindowQueue`].
///
/// Each active popout retains a globally unique tag so multiple [`PopoutRunner`]
/// instances (including nested secondary windows containing another [`DockHost`])
/// can share the same [`SecondaryWindowQueue`] without colliding.
pub struct PopoutRunner {
    config: PopoutConfig,
    by_tag: HashMap<u64, ActivePopout>,
    tag_by_popout: HashMap<DockPopoutId, u64>,
    tag_by_pane: HashMap<String, u64>,
    tag_by_window: HashMap<SecondaryWindowId, u64>,
}

impl Default for PopoutRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl PopoutRunner {
    pub fn new() -> Self {
        Self::with_config(PopoutConfig::default())
    }

    pub fn with_config(config: PopoutConfig) -> Self {
        Self {
            config,
            by_tag: HashMap::new(),
            tag_by_popout: HashMap::new(),
            tag_by_pane: HashMap::new(),
            tag_by_window: HashMap::new(),
        }
    }

    pub fn config(&self) -> &PopoutConfig {
        &self.config
    }

    /// Configures `dock` for OS popouts when supported and backed by `queue`.
    ///
    /// On `wasm32` (or when `queue` is `None`), OS popout promotion stays disabled
    /// so intra-window docking/floating remains fully functional.
    pub fn attach(&self, dock: &DockHost, queue: Option<&SecondaryWindowQueue>) -> bool {
        let enabled = supports_os_popouts() && queue.is_some();
        dock.set_popout_enabled(enabled);
        enabled
    }

    /// Updates presentation synced into newly opened and currently active secondary windows.
    pub fn set_presentation(
        &mut self,
        presentation: Option<Presentation2D>,
        queue: Option<&SecondaryWindowQueue>,
    ) {
        self.config.presentation = presentation.clone();
        if let (Some(pres), Some(q)) = (presentation, queue) {
            for win_id in self.tag_by_window.keys().copied() {
                q.set_presentation(win_id, pres.clone());
            }
        }
    }

    pub fn active_count(&self) -> usize {
        self.by_tag.len()
    }

    pub fn is_popped_out(&self, pane_id: &str) -> bool {
        self.tag_by_pane.contains_key(pane_id)
    }

    pub fn window_id(&self, pane_id: &str) -> Option<SecondaryWindowId> {
        let tag = self.tag_by_pane.get(pane_id)?;
        self.by_tag.get(tag).and_then(|p| p.window_id)
    }

    pub fn popout_id_for_window(&self, id: SecondaryWindowId) -> Option<DockPopoutId> {
        let tag = self.tag_by_window.get(&id)?;
        self.by_tag.get(tag).map(|p| p.popout_id)
    }

    pub fn focused_pane(&self) -> Option<&str> {
        self.by_tag
            .values()
            .find(|p| p.focused)
            .map(|p| p.pane_id.as_str())
    }

    /// Runs `f` on `pane_id`'s live [`Ui`] whether docked inside `dock` or hosted in a secondary OS window.
    pub fn with_pane_ui(
        &mut self,
        dock: &DockHost,
        queue: Option<&SecondaryWindowQueue>,
        pane_id: &str,
        f: impl FnOnce(&mut Ui) + 'static,
    ) {
        if let Some(&tag) = self.tag_by_pane.get(pane_id)
            && let Some(entry) = self.by_tag.get_mut(&tag)
        {
            match (entry.window_id, queue) {
                (Some(win_id), Some(q)) => {
                    q.mutate_ui(win_id, f);
                    return;
                }
                (None, _) => {
                    entry.pending_mutations.push(Box::new(f));
                    return;
                }
                (Some(_), None) => {}
            }
        }
        let mut ui = dock.ensure_pane_ui(pane_id);
        f(&mut ui);
    }

    /// Updates `theme` on every listed pane whether currently docked or popped out.
    pub fn set_theme(
        &mut self,
        dock: &DockHost,
        queue: Option<&SecondaryWindowQueue>,
        pane_ids: &[&str],
        theme: Theme,
    ) {
        for &pane_id in pane_ids {
            self.with_pane_ui(dock, queue, pane_id, move |ui| {
                ui.theme = theme;
            });
        }
    }

    /// Drives one pump step across `DockHost` and `SecondaryWindowQueue`.
    pub fn pump(
        &mut self,
        dock: &DockHost,
        queue: Option<&SecondaryWindowQueue>,
    ) -> Vec<PopoutNotice> {
        let mut notices = Vec::new();

        for req in dock.drain_popout_requests() {
            self.handle_popout_request(dock, queue, req, &mut notices);
        }

        for ev in dock.drain_popout_events() {
            self.handle_dock_event(queue, ev);
        }

        if let Some(q) = queue {
            for ev in q.drain_events() {
                self.handle_secondary_event(dock, q, ev, &mut notices);
            }
            // Preserve authored keys across language changes, including those
            // received while the OS window was still opening.
            let locale = crate::ui::localization::current();
            for entry in self.by_tag.values_mut() {
                if let Some(id) = entry.window_id {
                    let caption = locale.resolve_text(&entry.authored_title);
                    if caption != entry.displayed_title {
                        q.set_title(id, caption);
                        caption.clone_into(&mut entry.displayed_title);
                    }
                }
            }
        }

        notices
    }

    /// Requests closing all secondary windows tracked by this runner and drains any available UIs.
    pub fn redock_all(
        &mut self,
        dock: &DockHost,
        queue: Option<&SecondaryWindowQueue>,
    ) -> Vec<PopoutNotice> {
        let mut notices = Vec::new();
        if let Some(q) = queue {
            for entry in self.by_tag.values_mut() {
                if let Some(win_id) = entry.window_id {
                    q.close(win_id);
                } else {
                    entry.pending_close = true;
                }
            }
            for ev in q.drain_events() {
                self.handle_secondary_event(dock, q, ev, &mut notices);
            }
        }
        notices
    }

    fn build_request(&self, req: &DockPopoutRequest) -> SecondaryWindowRequest {
        let (width, height, pos) = match req.suggested_bounds {
            Some(r) if r.width > 1.0 && r.height > 1.0 => (
                (r.width.round() as u32).max(280),
                (r.height.round() as u32).max(200),
                Some([r.x.round() as i32, r.y.round() as i32]),
            ),
            _ => (
                self.config.default_size[0],
                self.config.default_size[1],
                None,
            ),
        };
        let mut win_req = SecondaryWindowRequest::new(
            crate::ui::localization::current().resolve_text(&req.title),
            width,
            height,
        );
        if let Some([x, y]) = pos {
            win_req = win_req.with_position(x, y);
        }
        win_req.min_size = self.config.min_size;
        win_req.resizable = self.config.resizable;
        win_req.decorations = self.config.decorations;
        win_req.vsync = self.config.vsync;
        win_req.close_policy = self.config.close_policy;
        win_req.presentation = self.config.presentation.clone();
        win_req
    }

    fn handle_popout_request(
        &mut self,
        dock: &DockHost,
        queue: Option<&SecondaryWindowQueue>,
        req: DockPopoutRequest,
        notices: &mut Vec<PopoutNotice>,
    ) {
        if !supports_os_popouts() || queue.is_none() {
            if let Some(ui) = dock.take_pane_ui(&req.pane_id) {
                dock.restore_pane_ui(&req.pane_id, ui);
            }
            let _ = dock.redock_popout(req.id, true);
            notices.push(PopoutNotice::UnsupportedBrowserPopout {
                popout_id: req.id,
                pane_id: req.pane_id,
            });
            return;
        }
        let Some(q) = queue else {
            return;
        };

        let tag = NEXT_POPOUT_TAG.fetch_add(1, Ordering::Relaxed);
        let ui = dock.take_pane_ui(&req.pane_id).unwrap_or_else(Ui::new);
        let win_req = self.build_request(&req);

        self.tag_by_popout.insert(req.id, tag);
        self.tag_by_pane.insert(req.pane_id.clone(), tag);
        self.by_tag.insert(
            tag,
            ActivePopout {
                authored_title: req.title,
                displayed_title: win_req.title.clone(),
                popout_id: req.id,
                pane_id: req.pane_id,
                tag,
                window_id: None,
                focused: false,
                last_bounds: None,
                pending_mutations: Vec::new(),
                pending_focus: false,
                pending_close: false,
            },
        );
        q.open_ui_local(tag, win_req, ui);
    }

    fn handle_dock_event(&mut self, queue: Option<&SecondaryWindowQueue>, ev: DockPopoutEvent) {
        match ev {
            DockPopoutEvent::FocusRequested { id, .. } => {
                if let Some(&tag) = self.tag_by_popout.get(&id)
                    && let Some(entry) = self.by_tag.get_mut(&tag)
                {
                    if let (Some(win_id), Some(q)) = (entry.window_id, queue) {
                        q.focus(win_id);
                        q.request_redraw(win_id);
                    } else {
                        entry.pending_focus = true;
                    }
                }
            }
            DockPopoutEvent::CloseRequested { id, .. } | DockPopoutEvent::Redocked { id, .. } => {
                if let Some(&tag) = self.tag_by_popout.get(&id)
                    && let Some(entry) = self.by_tag.get_mut(&tag)
                {
                    if let (Some(win_id), Some(q)) = (entry.window_id, queue) {
                        q.close(win_id);
                    } else {
                        entry.pending_close = true;
                    }
                }
            }
        }
    }

    fn remove_entry(&mut self, tag: u64) -> Option<ActivePopout> {
        let entry = self.by_tag.remove(&tag)?;
        self.tag_by_popout.remove(&entry.popout_id);
        self.tag_by_pane.remove(&entry.pane_id);
        if let Some(wid) = entry.window_id {
            self.tag_by_window.remove(&wid);
        }
        Some(entry)
    }

    fn handle_secondary_event(
        &mut self,
        dock: &DockHost,
        queue: &SecondaryWindowQueue,
        ev: SecondaryWindowEvent,
        notices: &mut Vec<PopoutNotice>,
    ) {
        match ev {
            SecondaryWindowEvent::Opened { tag, id } => {
                if let Some(entry) = self.by_tag.get_mut(&tag) {
                    entry.window_id = Some(id);
                    entry.focused = true;
                    self.tag_by_window.insert(id, entry.tag);
                    if let Some(bounds) = entry.last_bounds.filter(|b| b.is_valid()) {
                        queue.set_bounds(id, bounds);
                    }
                    for mutate in entry.pending_mutations.drain(..) {
                        queue.mutate_ui(id, mutate);
                    }
                    if entry.pending_focus {
                        entry.pending_focus = false;
                        queue.focus(id);
                    }
                    if entry.pending_close {
                        entry.pending_close = false;
                        queue.close(id);
                    }
                    notices.push(PopoutNotice::Opened {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id.clone(),
                        window_id: id,
                    });
                }
            }
            SecondaryWindowEvent::FocusChanged { tag, focused, .. } => {
                if let Some(entry) = self.by_tag.get_mut(&tag) {
                    entry.focused = focused;
                    notices.push(PopoutNotice::FocusChanged {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id.clone(),
                        focused,
                    });
                }
            }
            // A popout is drawn or not as its window is, nothing of the dock cares about minimizing.
            SecondaryWindowEvent::MinimizedChanged { .. } => {}
            SecondaryWindowEvent::BoundsChanged { tag, bounds, .. } => {
                if let Some(entry) = self.by_tag.get_mut(&tag) {
                    entry.last_bounds = Some(bounds);
                    notices.push(PopoutNotice::BoundsChanged {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id.clone(),
                        bounds,
                    });
                }
            }
            SecondaryWindowEvent::ClipboardCopied { tag, text, .. } => {
                if let Some(entry) = self.by_tag.get(&tag) {
                    notices.push(PopoutNotice::ClipboardCopied {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id.clone(),
                        text,
                    });
                }
            }
            SecondaryWindowEvent::UiActions { tag, actions, .. } => {
                if let Some(entry) = self.by_tag.get(&tag) {
                    for (source, action) in actions {
                        notices.push(PopoutNotice::ChildAction {
                            popout_id: entry.popout_id,
                            pane_id: entry.pane_id.clone(),
                            source,
                            action,
                        });
                    }
                }
            }
            SecondaryWindowEvent::CloseRequested { tag, id } => {
                if self.by_tag.contains_key(&tag) {
                    queue.close(id);
                }
            }
            SecondaryWindowEvent::Closed {
                tag, reason, ui, ..
            } => {
                if let Some(entry) = self.remove_entry(tag) {
                    if let Some(pane_ui) = ui {
                        dock.restore_pane_ui(&entry.pane_id, pane_ui);
                    }
                    let redocked = matches!(
                        reason,
                        SecondaryCloseReason::UserClose
                            | SecondaryCloseReason::ProgrammaticClose
                            | SecondaryCloseReason::SurfaceLost
                            | SecondaryCloseReason::SceneExit
                            | SecondaryCloseReason::HostShutdown
                    ) && (self.config.redock_on_os_close
                        || reason == SecondaryCloseReason::HostShutdown);
                    if redocked {
                        let _ = dock.redock_popout(entry.popout_id, true);
                    } else {
                        let _ = dock.notify_popout_closed(entry.popout_id);
                    }
                    notices.push(PopoutNotice::Closed {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id,
                        reason,
                        redocked,
                    });
                }
            }
            SecondaryWindowEvent::UnsupportedPlatform { tag, ui } => {
                if let Some(entry) = self.remove_entry(tag) {
                    if let Some(pane_ui) = ui {
                        dock.restore_pane_ui(&entry.pane_id, pane_ui);
                    }
                    let _ = dock.redock_popout(entry.popout_id, true);
                    notices.push(PopoutNotice::UnsupportedBrowserPopout {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id,
                    });
                }
            }
            SecondaryWindowEvent::OpenFailed { tag, error, ui } => {
                if let Some(entry) = self.remove_entry(tag) {
                    if let Some(pane_ui) = ui {
                        dock.restore_pane_ui(&entry.pane_id, pane_ui);
                    }
                    let _ = dock.redock_popout(entry.popout_id, true);
                    notices.push(PopoutNotice::OpenFailed {
                        popout_id: entry.popout_id,
                        pane_id: entry.pane_id,
                        error,
                    });
                }
            }
        }
    }
}
