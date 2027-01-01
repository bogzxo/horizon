//! Native secondary desktop window host for 2D Horizon applications and UI.
//!
//! Mirrors C# `WindowManager.SecondaryWindows`, `IPlatformSecondaryWindow`, and
//! `UICompositor.SecondaryWindow` on top of `winit 0.30` and `wgpu`, sharing the
//! host's single event loop (`WindowLoop` + `WindowEvent`) and [`GraphicsDevice`].
//! On `wasm32`, the registry exposes safe no-op stubs reporting unsupported status.

#[cfg(not(target_arch = "wasm32"))]
#[path = "secondary/router.rs"]
mod router;

mod document;
use crate::capture::{CaptureOptions, Sink};
use crate::core::{Color, Rect};
use crate::graphics::{GraphicsDevice, GraphicsError};
use crate::input::{InputEvent, InputState};
use crate::presentation::Presentation2D;
use crate::ui::{Action, Ui, WidgetId};
use crate::{
    EngineConfig, Frame, GameEngine, RunError, RunMode, Scene, SceneContext, WakeHandle,
    WindowConfig,
};
pub use document::{DocumentProxyDrag, DocumentWindow, document_ancestors, open_document_folder};
use glam::Vec2;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;
use thiserror::Error;
use web_time::Instant;
use winit::event::WindowEvent;
use crate::platform::WindowLoop;
use winit::window::WindowId;

#[cfg(not(target_arch = "wasm32"))]
use crate::platform::{
    Clipboard, Pacer, Presenter, Wake, apply_window_commands, display_refresh_hz,
};
#[cfg(not(target_arch = "wasm32"))]
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
#[cfg(not(target_arch = "wasm32"))]
use winit::window::{Window, WindowAttributes};

/// Stable handle identifying an open secondary window inside [`SecondaryWindowRegistry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SecondaryWindowId(u64);

impl SecondaryWindowId {
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for SecondaryWindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecondaryWindow({})", self.0)
    }
}

#[derive(Debug, Error)]
pub enum SecondaryError {
    #[error(transparent)]
    Graphics(#[from] GraphicsError),
    #[error(transparent)]
    Surface(#[from] horizon_gpu::CreateSurfaceError),
    #[error(transparent)]
    Window(#[from] winit::error::OsError),
    #[error("the display doesn't support presentation with this GPU")]
    UnsupportedDisplay,
    #[error("WebGPU surface validation failed")]
    Validation,
    #[error("secondary windows aren't supported on this platform")]
    UnsupportedPlatform,
    #[error("the limit of {0} secondary windows is reached")]
    LimitReached(usize),
    #[error("secondary window host has no attached GraphicsDevice")]
    MissingGraphics,
    #[error("secondary window not found: {0}")]
    NotFound(SecondaryWindowId),
    #[error(transparent)]
    Presenter(RunError),
}
impl From<RunError> for SecondaryError {
    fn from(error: RunError) -> Self {
        match error {
            RunError::Graphics(e) => Self::Graphics(e),
            RunError::Surface(e) => Self::Surface(e),
            RunError::Window(e) => Self::Window(e),
            RunError::UnsupportedDisplay => Self::UnsupportedDisplay,
            RunError::Validation => Self::Validation,
            other => Self::Presenter(other),
        }
    }
}

/// Controls how OS close requests (`WindowEvent::CloseRequested`) affect a secondary window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClosePolicy {
    /// Immediately mark the window for bounded teardown when the user clicks close.
    #[default]
    AutoClose,
    /// Record the close request for the owner to inspect (`take_close_requests`) without closing yet.
    NotifyOwner,
}

/// Why a secondary OS window closed or tore down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecondaryCloseReason {
    UserClose,
    ProgrammaticClose,
    SurfaceLost,
    SceneExit,
    HostShutdown,
}

/// Lifecycle and UI feedback events delivered back to callers through [`SecondaryWindowQueue::drain_events`].
pub enum SecondaryWindowEvent {
    Opened {
        tag: u64,
        id: SecondaryWindowId,
    },
    OpenFailed {
        tag: u64,
        error: String,
        ui: Option<Ui>,
    },
    UnsupportedPlatform {
        tag: u64,
        ui: Option<Ui>,
    },
    FocusChanged {
        tag: u64,
        id: SecondaryWindowId,
        focused: bool,
    },
    /// The window was put down to the taskbar or brought back (C# `MinimizedChanged`).
    MinimizedChanged {
        tag: u64,
        id: SecondaryWindowId,
        minimized: bool,
    },
    BoundsChanged {
        tag: u64,
        id: SecondaryWindowId,
        bounds: SecondaryWindowBounds,
    },
    ClipboardCopied {
        tag: u64,
        id: SecondaryWindowId,
        text: String,
    },
    UiActions {
        tag: u64,
        id: SecondaryWindowId,
        actions: Vec<(WidgetId, Action)>,
    },
    CloseRequested {
        tag: u64,
        id: SecondaryWindowId,
    },
    Closed {
        tag: u64,
        id: SecondaryWindowId,
        reason: SecondaryCloseReason,
        ui: Option<Ui>,
    },
}

/// What a [`Ui`] shows of itself in `Debug` output: its size, scale, roots, focus and redraw
/// state. The widget tree itself has no `Debug`, and printing the metadata is what a log needs.
struct UiMetadata<'a>(Option<&'a Ui>);

impl fmt::Debug for UiMetadata<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => f.write_str("None"),
            Some(ui) => f
                .debug_struct("Ui")
                .field("viewport", &ui.viewport())
                .field("scale", &ui.scale())
                .field("roots", &ui.roots().len())
                .field("focused", &ui.focused())
                .field("needs_redraw", &ui.needs_redraw())
                .finish_non_exhaustive(),
        }
    }
}

impl fmt::Debug for SecondaryWindowEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opened { tag, id } => f
                .debug_struct("Opened")
                .field("tag", tag)
                .field("id", id)
                .finish(),
            Self::OpenFailed { tag, error, ui } => f
                .debug_struct("OpenFailed")
                .field("tag", tag)
                .field("error", error)
                .field("ui", &UiMetadata(ui.as_ref()))
                .finish(),
            Self::UnsupportedPlatform { tag, ui } => f
                .debug_struct("UnsupportedPlatform")
                .field("tag", tag)
                .field("ui", &UiMetadata(ui.as_ref()))
                .finish(),
            Self::FocusChanged { tag, id, focused } => f
                .debug_struct("FocusChanged")
                .field("tag", tag)
                .field("id", id)
                .field("focused", focused)
                .finish(),
            Self::MinimizedChanged { tag, id, minimized } => f
                .debug_struct("MinimizedChanged")
                .field("tag", tag)
                .field("id", id)
                .field("minimized", minimized)
                .finish(),
            Self::BoundsChanged { tag, id, bounds } => f
                .debug_struct("BoundsChanged")
                .field("tag", tag)
                .field("id", id)
                .field("bounds", bounds)
                .finish(),
            Self::ClipboardCopied { tag, id, text } => f
                .debug_struct("ClipboardCopied")
                .field("tag", tag)
                .field("id", id)
                .field("text", text)
                .finish(),
            Self::UiActions { tag, id, actions } => f
                .debug_struct("UiActions")
                .field("tag", tag)
                .field("id", id)
                .field("actions", actions)
                .finish(),
            Self::CloseRequested { tag, id } => f
                .debug_struct("CloseRequested")
                .field("tag", tag)
                .field("id", id)
                .finish(),
            Self::Closed {
                tag,
                id,
                reason,
                ui,
            } => f
                .debug_struct("Closed")
                .field("tag", tag)
                .field("id", id)
                .field("reason", reason)
                .field("ui", &UiMetadata(ui.as_ref()))
                .finish(),
        }
    }
}

/// Parameters for opening a secondary top-level OS window, mirroring C# `SecondaryWindowRequest`.
#[derive(Clone, Debug)]
pub struct SecondaryWindowRequest {
    pub title: String,
    pub size: [u32; 2],
    pub position: Option<[i32; 2]>,
    pub min_size: Option<[u32; 2]>,
    pub max_size: Option<[u32; 2]>,
    pub resizable: bool,
    pub decorations: bool,
    pub start_hidden: bool,
    /// Whether the window has the keyboard as soon as it is there, as one does that somebody has just asked for.
    pub takes_keyboard: bool,
    pub maximized: bool,
    pub vsync: bool,
    pub clear_color: Color,
    pub mode: RunMode,
    pub physics_hz: u32,
    pub close_policy: ClosePolicy,
    pub presentation: Option<Presentation2D>,
    /// Where a window like this one was the last time, see [`SecondaryWindow::bounds`]. This goes before `size`, `position` and
    /// `maximized`. If that display is gone, the window comes up wholly on one that is there.
    pub bounds: Option<SecondaryWindowBounds>,
    /// Whether the 3D renderer of the program's own window moves into this one, with the meshes, textures and pipelines it has on
    /// the graphics card, and back when this window closes. For a 3D view that is taken out of the window: nothing is loaded or
    /// compiled again, and nothing is there twice.
    pub takes_renderer_3d: bool,
}

impl Default for SecondaryWindowRequest {
    fn default() -> Self {
        Self {
            title: "Horizon Secondary".into(),
            size: [800, 600],
            position: None,
            min_size: None,
            max_size: None,
            resizable: true,
            decorations: true,
            start_hidden: false,
            takes_keyboard: true,
            maximized: false,
            vsync: true,
            clear_color: Color::rgba(0.05, 0.055, 0.065, 1.0),
            mode: RunMode::Application,
            physics_hz: 60,
            close_policy: ClosePolicy::AutoClose,
            presentation: None,
            bounds: None,
            takes_renderer_3d: false,
        }
    }
}

impl SecondaryWindowRequest {
    pub fn new(title: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            title: title.into(),
            size: [width.max(1), height.max(1)],
            ..Default::default()
        }
    }

    pub fn with_position(mut self, x: i32, y: i32) -> Self {
        self.position = Some([x, y]);
        self
    }

    pub fn with_mode(mut self, mode: RunMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn with_close_policy(mut self, policy: ClosePolicy) -> Self {
        self.close_policy = policy;
        self
    }

    pub fn with_presentation(mut self, presentation: Presentation2D) -> Self {
        self.presentation = Some(presentation);
        self
    }

    pub fn with_bounds(mut self, bounds: Option<SecondaryWindowBounds>) -> Self {
        self.bounds = bounds.filter(|bounds| bounds.is_valid());
        self
    }

    pub fn with_renderer_3d(mut self) -> Self {
        self.takes_renderer_3d = true;
        self
    }
}

/// Normal/restored bounds for saving and restoring detached windows. The position
/// is the outer corner on the desktop and the size the inner area, both in physical
/// pixels so a restore lands where it was saved whatever the display's scale.
/// While maximized these are the bounds it will return to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecondaryWindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl SecondaryWindowBounds {
    pub const fn is_valid(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// High-DPI geometry and logical viewport metrics for a secondary window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondaryWindowMetrics {
    pub physical_size: [u32; 2],
    pub logical_size: Vec2,
    pub scale_factor: f32,
    pub viewport: Rect,
    pub bounds: SecondaryWindowBounds,
}

impl Default for SecondaryWindowMetrics {
    fn default() -> Self {
        Self {
            physical_size: [0, 0],
            logical_size: Vec2::ZERO,
            scale_factor: 1.0,
            viewport: Rect::ZERO,
            bounds: SecondaryWindowBounds::default(),
        }
    }
}

/// Built-in [`Scene`] adapter that hosts an independent [`Ui`] tree inside a secondary window.
pub struct UiScene {
    pub ui: Ui,
    queue_id: Option<u64>,
    tag: u64,
    window_id: Option<SecondaryWindowId>,
    taken: bool,
    last_viewport: Rect,
}

impl UiScene {
    pub fn new(ui: Ui) -> Self {
        Self {
            ui,
            queue_id: None,
            tag: 0,
            window_id: None,
            taken: false,
            last_viewport: Rect::ZERO,
        }
    }

    fn bind_link(&mut self, queue_id: u64, tag: u64, window_id: SecondaryWindowId) {
        self.queue_id = Some(queue_id);
        self.tag = tag;
        self.window_id = Some(window_id);
    }

    /// Takes ownership of the live [`Ui`] once, clearing transient pointer/key focus state.
    pub fn take_ui(&mut self) -> Option<Ui> {
        if self.taken {
            return None;
        }
        self.taken = true;
        let mut ui = std::mem::replace(&mut self.ui, Ui::new());
        ui.cancel_capture();
        let mut reset = InputState::default();
        reset.push_at(0.0, InputEvent::Focus(false));
        let bounds = if self.last_viewport.is_empty() {
            Rect::new(0.0, 0.0, 540.0, 380.0)
        } else {
            self.last_viewport
        };
        ui.update(&reset, bounds, 0.0);
        let _ = ui.drain_actions();
        Some(ui)
    }
}

impl Scene for UiScene {
    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        if self.taken {
            return;
        }
        self.last_viewport = ctx.viewport;
        ctx.update_ui(&mut self.ui, dt);
        if let Some(text) = self.ui.take_clipboard() {
            ctx.commands.copy_text(text.clone());
            if let (Some(qid), Some(wid)) = (self.queue_id, self.window_id) {
                push_local_event(
                    qid,
                    SecondaryWindowEvent::ClipboardCopied {
                        tag: self.tag,
                        id: wid,
                        text,
                    },
                );
            }
        }
        ctx.commands
            .set_ui_ime(self.ui.ime_enabled(), self.ui.soft_keyboard_requested());
        if let Some(area) = self.ui.ime_area() {
            ctx.commands.set_ime_cursor_area(area, area);
        }
        let actions: Vec<(WidgetId, Action)> = self.ui.drain_actions().collect();
        for (_id, action) in &actions {
            let _ = ctx.apply_ui_action(action);
        }
        if !actions.is_empty()
            && let (Some(qid), Some(wid)) = (self.queue_id, self.window_id)
        {
            push_local_event(
                qid,
                SecondaryWindowEvent::UiActions {
                    tag: self.tag,
                    id: wid,
                    actions,
                },
            );
        }
    }

    fn draw(&mut self, _ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        if self.taken {
            return;
        }
        frame.clear_color = self.ui.theme.background;
        frame.draw_ui(&mut self.ui);
    }
}

static NEXT_QUEUE_ID: AtomicU64 = AtomicU64::new(1);

enum LocalCommand {
    OpenScene {
        tag: Option<u64>,
        request: SecondaryWindowRequest,
        scene: Box<dyn FnOnce() -> Box<dyn Scene>>,
    },
    OpenUi {
        reply: u64,
        tag: u64,
        request: SecondaryWindowRequest,
        ui: Ui,
    },
    MutateUi {
        id: SecondaryWindowId,
        f: Box<dyn FnOnce(&mut Ui)>,
    },
}

thread_local! {
    static LOCAL_COMMANDS: RefCell<HashMap<u64, VecDeque<LocalCommand>>> = RefCell::new(HashMap::new());
    static LOCAL_EVENTS: RefCell<HashMap<u64, VecDeque<SecondaryWindowEvent>>> = RefCell::new(HashMap::new());
}

fn push_local_command(queue_id: u64, cmd: LocalCommand) {
    LOCAL_COMMANDS.with(|map| {
        map.borrow_mut().entry(queue_id).or_default().push_back(cmd);
    });
}

fn drain_local_commands(queue_id: u64) -> Vec<LocalCommand> {
    LOCAL_COMMANDS.with(|map| {
        map.borrow_mut()
            .remove(&queue_id)
            .map(|q| q.into_iter().collect())
            .unwrap_or_default()
    })
}

fn push_local_event(queue_id: u64, event: SecondaryWindowEvent) {
    let Some(event) = document::route(queue_id, event) else {
        return;
    };
    LOCAL_EVENTS.with(|map| {
        map.borrow_mut()
            .entry(queue_id)
            .or_default()
            .push_back(event);
    });
}

fn drain_local_events(queue_id: u64) -> Vec<SecondaryWindowEvent> {
    LOCAL_EVENTS.with(|map| {
        map.borrow_mut()
            .remove(&queue_id)
            .map(|q| q.into_iter().collect())
            .unwrap_or_default()
    })
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum QueuedCommand {
    OpenScene {
        tag: Option<u64>,
        request: SecondaryWindowRequest,
        scene: Box<dyn FnOnce() -> Box<dyn Scene> + Send>,
    },
    OpenUi {
        tag: Option<u64>,
        request: SecondaryWindowRequest,
        build: Box<dyn FnOnce() -> Ui + Send>,
    },
    Close(SecondaryWindowId),
    SetTitle(SecondaryWindowId, String),
    SetBounds(SecondaryWindowId, SecondaryWindowBounds),
    SetPresentation(SecondaryWindowId, Presentation2D),
    RequestRedraw(SecondaryWindowId),
    Focus(SecondaryWindowId),
    Show(SecondaryWindowId),
    Hide(SecondaryWindowId),
    BringToFront(SecondaryWindowId),
    SetMinimized(SecondaryWindowId, bool),
    SetMaximized(SecondaryWindowId, bool),
    SetDocumentEdited(SecondaryWindowId, bool),
}

/// Thread-safe command queue allowing scenes or UI callbacks to open/control secondary windows
/// without holding a `WindowLoop` directly.
#[derive(Clone)]
pub struct SecondaryWindowQueue {
    queue_id: u64,
    commands: Arc<Mutex<VecDeque<QueuedCommand>>>,
    wake: Option<WakeHandle>,
}

impl Default for SecondaryWindowQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl SecondaryWindowQueue {
    /// Whether a window is to be opened, moved or closed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_commands(&self) -> bool {
        LOCAL_COMMANDS.with(|map| map.borrow().contains_key(&self.queue_id)) || self.commands.lock().is_ok_and(|queue| !queue.is_empty())
    }

    pub fn new() -> Self {
        Self {
            queue_id: NEXT_QUEUE_ID.fetch_add(1, Ordering::Relaxed),
            commands: Arc::new(Mutex::new(VecDeque::new())),
            wake: None,
        }
    }

    pub fn with_wake(wake: WakeHandle) -> Self {
        Self {
            queue_id: NEXT_QUEUE_ID.fetch_add(1, Ordering::Relaxed),
            commands: Arc::new(Mutex::new(VecDeque::new())),
            wake: Some(wake),
        }
    }

    pub const fn supports_secondary_windows() -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            true
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    fn nudge(&self) {
        if let Some(wake) = &self.wake {
            wake.nudge();
        }
    }

    fn push(&self, cmd: QueuedCommand) {
        if let Ok(mut queue) = self.commands.lock() {
            queue.push_back(cmd);
        }
        self.nudge();
    }

    pub fn open<S: Scene + 'static>(
        &self,
        request: SecondaryWindowRequest,
        make_scene: impl FnOnce() -> S + Send + 'static,
    ) {
        self.push(QueuedCommand::OpenScene {
            tag: None,
            request,
            scene: Box::new(move || Box::new(make_scene())),
        });
    }

    pub fn open_ui(
        &self,
        request: SecondaryWindowRequest,
        make_ui: impl FnOnce() -> Ui + Send + 'static,
    ) {
        self.push(QueuedCommand::OpenUi {
            tag: None,
            request,
            build: Box::new(make_ui),
        });
    }

    /// Enqueues a `!Send` scene factory from the host event-loop thread.
    pub fn open_local<S: Scene + 'static>(
        &self,
        request: SecondaryWindowRequest,
        make_scene: impl FnOnce() -> S + 'static,
    ) {
        push_local_command(
            self.queue_id,
            LocalCommand::OpenScene {
                tag: None,
                request,
                scene: Box::new(move || Box::new(make_scene())),
            },
        );
        self.nudge();
    }

    /// Enqueues a tagged `!Send` scene factory from the host event-loop thread.
    pub fn open_tagged<S: Scene + 'static>(
        &self,
        tag: u64,
        request: SecondaryWindowRequest,
        make_scene: impl FnOnce() -> S + 'static,
    ) {
        push_local_command(
            self.queue_id,
            LocalCommand::OpenScene {
                tag: Some(tag),
                request,
                scene: Box::new(move || Box::new(make_scene())),
            },
        );
        self.nudge();
    }

    /// Enqueues a live `!Send` [`Ui`] into a secondary OS window with lifecycle/action roundtrip.
    pub fn open_ui_local(&self, tag: u64, request: SecondaryWindowRequest, ui: Ui) {
        push_local_command(
            self.queue_id,
            LocalCommand::OpenUi {
                reply: self.queue_id,
                tag,
                request,
                ui,
            },
        );
        self.nudge();
    }

    /// Runs a `!Send` mutation on the live [`UiScene`] hosted in `id` and schedules a redraw.
    pub fn mutate_ui(&self, id: SecondaryWindowId, f: impl FnOnce(&mut Ui) + 'static) {
        push_local_command(self.queue_id, LocalCommand::MutateUi { id, f: Box::new(f) });
        self.nudge();
    }

    pub fn set_presentation(&self, id: SecondaryWindowId, presentation: Presentation2D) {
        self.push(QueuedCommand::SetPresentation(id, presentation));
    }

    pub(crate) fn shutdown_local(&self) {
        for cmd in drain_local_commands(self.queue_id) {
            if let LocalCommand::OpenUi { reply, tag, ui, .. } = cmd {
                push_local_event(
                    reply,
                    SecondaryWindowEvent::OpenFailed {
                        tag,
                        error: "the host exited before the window opened".into(),
                        ui: Some(ui),
                    },
                );
            }
        }
    }
    pub fn drain_events(&self) -> Vec<SecondaryWindowEvent> {
        drain_local_events(self.queue_id)
    }

    pub fn close(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::Close(id));
    }

    pub fn set_title(&self, id: SecondaryWindowId, title: impl Into<String>) {
        self.push(QueuedCommand::SetTitle(id, title.into()));
    }

    pub fn set_bounds(&self, id: SecondaryWindowId, bounds: SecondaryWindowBounds) {
        self.push(QueuedCommand::SetBounds(id, bounds));
    }

    pub fn request_redraw(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::RequestRedraw(id));
    }

    pub fn focus(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::Focus(id));
    }

    /// Shows a window that was opened hidden (`start_hidden`) or hidden since.
    pub fn show(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::Show(id));
    }

    /// Takes a window off the screen and the taskbar, the program going on behind it.
    pub fn hide(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::Hide(id));
    }

    /// Shows the window, brings it back from the taskbar if it was down there, puts it in front.
    pub fn bring_to_front(&self, id: SecondaryWindowId) {
        self.push(QueuedCommand::BringToFront(id));
    }

    pub fn set_minimized(&self, id: SecondaryWindowId, minimized: bool) {
        self.push(QueuedCommand::SetMinimized(id, minimized));
    }

    pub fn set_maximized(&self, id: SecondaryWindowId, maximized: bool) {
        self.push(QueuedCommand::SetMaximized(id, maximized));
    }

    /// Marks whether the window has unsaved edits (the dot in the close button on macOS, nothing
    /// elsewhere).
    pub fn set_document_edited(&self, id: SecondaryWindowId, edited: bool) {
        self.push(QueuedCommand::SetDocumentEdited(id, edited));
    }
}

/// Independent native secondary OS window with isolated [`GameEngine`], input, DPI metrics,
/// and shared-device WebGPU 2D presentation.
#[cfg(not(target_arch = "wasm32"))]
pub struct SecondaryWindow {
    id: SecondaryWindowId,
    // Drop the surface before the window for deterministic swapchain teardown.
    presenter: Presenter,
    window: Arc<Window>,
    pub engine: GameEngine,
    clipboard: Clipboard,
    pacer: Pacer,
    /// Whether the surface waits for the display, kept to make the surface again.
    vsync: bool,
    /// The graphics device was lost. The window draws nothing until the host hands the
    /// registry a new device, see [`SecondaryWindowRegistry::set_device`].
    awaiting_device: bool,
    /// Pictures asked for and not yet taken.
    captures: Vec<Sink>,
    close_policy: ClosePolicy,
    close_reason: SecondaryCloseReason,
    owner_queue: Option<u64>,
    tag: Option<u64>,
    focused: bool,
    minimized: bool,
    occluded: bool,
    close_requested: bool,
    closing: bool,
    last_tick: Option<Instant>,
    present_failures: u32,
    metrics: SecondaryWindowMetrics,
    /// Where the window was when it was last neither maximized nor minimized.
    normal: SecondaryWindowBounds,
    /// The window has the 3D renderer of the program's own window, which gets it back.
    has_host_renderer: bool,
    turn: Turn,
}

#[cfg(not(target_arch = "wasm32"))]
impl SecondaryWindow {
    /// Consecutive frames the surface may refuse before the window is given up on.
    const MAX_PRESENT_FAILURES: u32 = 600;

    pub fn id(&self) -> SecondaryWindowId {
        self.id
    }

    pub fn winit_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn title(&self) -> String {
        self.window.title()
    }

    pub fn set_title(&mut self, title: impl AsRef<str>) {
        self.window.set_title(title.as_ref());
    }

    pub fn metrics(&self) -> SecondaryWindowMetrics {
        self.metrics
    }

    pub fn bounds(&self) -> SecondaryWindowBounds {
        self.metrics.bounds
    }

    pub fn set_bounds(&mut self, bounds: SecondaryWindowBounds) {
        if !bounds.is_valid() {
            return;
        }
        crate::desktop::bounds::set_maximized(&self.window, false);
        self.window
            .set_outer_position(PhysicalPosition::new(bounds.x, bounds.y));
        let _ = self
            .window
            .request_inner_size(PhysicalSize::new(bounds.width, bounds.height));
        self.normal = bounds;
        crate::desktop::bounds::set_maximized(&self.window, bounds.maximized);
        self.refresh_metrics();
    }

    pub fn show(&self) {
        self.window.set_visible(true);
        self.window.request_redraw();
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }

    pub fn focus(&self) {
        self.window.set_minimized(false);
        if crate::platform::test_level().is_none() {
            self.window.focus_window();
        }
    }

    /// Lets the window's pipeline wake the host loop when asynchronous shader validation ends, with
    /// the handle the window was bound with (none until it is bound to a queue).
    fn attach_wake(&mut self) {
        let wake = self.engine.resources.get::<WakeHandle>().cloned();
        self.presenter.pipeline.set_wake_handle(wake);
    }

    /// Takes the host's wake handle away from the pipeline, for a window that is going or a host
    /// that suspended.
    fn detach_wake(&mut self) {
        self.presenter.pipeline.set_wake_handle(None);
    }

    /// Shows the window, restores it from the taskbar and puts it in front.
    pub fn bring_to_front(&self) {
        self.window.set_minimized(false);
        self.show();
        self.window.focus_window();
    }

    pub fn set_minimized(&self, minimized: bool) {
        self.window.set_minimized(minimized);
    }

    pub fn set_maximized(&self, maximized: bool) {
        crate::desktop::bounds::set_maximized(&self.window, maximized);
    }

    /// Marks whether the window has unsaved edits (macOS only; `winit` has nothing elsewhere).
    pub fn set_document_edited(&self, edited: bool) {
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowExtMacOS;
            self.window.set_document_edited(edited);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = edited;
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn is_minimized(&self) -> bool {
        self.minimized
    }

    pub fn is_open(&self) -> bool {
        !self.closing
    }

    pub fn close_requested(&self) -> bool {
        self.close_requested
    }

    pub fn request_close(&mut self) {
        self.close_requested = true;
        self.closing = true;
    }

    /// Draws one more frame, such as after state changed that the scene doesn't see.
    pub fn mark_redraw(&mut self) {
        self.pacer.request_frame();
    }

    pub fn ui(&self) -> Option<&Ui> {
        self.engine.scenes.active::<UiScene>().map(|s| &s.ui)
    }

    pub fn ui_mut(&mut self) -> Option<&mut Ui> {
        self.engine
            .scenes
            .active_mut::<UiScene>()
            .filter(|s| !s.taken)
            .map(|s| &mut s.ui)
    }

    pub fn take_ui(&mut self) -> Option<Ui> {
        self.engine
            .scenes
            .active_mut::<UiScene>()
            .and_then(UiScene::take_ui)
    }

    /// Hidden by the program (`hide`, `start_hidden`), as opposed to minimized or covered.
    fn is_hidden(&self) -> bool {
        self.window.is_visible() == Some(false)
    }

    fn refresh_metrics(&mut self) {
        let phys = self.window.inner_size();
        let scale = (self.window.scale_factor() as f32).max(0.01);
        let logical = Vec2::new(phys.width as f32, phys.height as f32) / scale;
        self.minimized =
            phys.width == 0 || phys.height == 0 || self.window.is_minimized().unwrap_or(false);
        let maximized = crate::desktop::bounds::is_maximized(&self.window);
        if !maximized && !self.minimized {
            let pos = self.window.outer_position().unwrap_or_default();
            self.normal = SecondaryWindowBounds {
                x: pos.x,
                y: pos.y,
                width: phys.width,
                height: phys.height,
                maximized: false,
            };
        }
        self.metrics = SecondaryWindowMetrics {
            physical_size: [phys.width, phys.height],
            logical_size: logical,
            scale_factor: scale,
            viewport: Rect::from_min_size(Vec2::ZERO, logical),
            bounds: SecondaryWindowBounds {
                maximized,
                ..self.normal
            },
        };
        // The window may have moved to a display with another refresh rate.
        self.pacer.set_refresh_hz(display_refresh_hz(&self.window));
    }

    fn resize(&mut self) {
        self.engine.scenes.commands.shown_ime_area = None;
        self.refresh_metrics();
        self.engine
            .scenes
            .commands
            .observe_size(self.metrics.physical_size, self.window.scale_factor());
        if !self.presenter.is_detached() {
            self.presenter.resize(self.metrics.physical_size);
        }
        self.engine
            .resize(self.presenter.size(), self.metrics.scale_factor);
        self.pacer.request_frame();
        self.last_tick = None;
    }

    fn draw_and_present(&mut self) {
        if self.closing
            || self.awaiting_device
            || self.occluded
            || self.minimized
            || self.is_hidden()
            || self.presenter.size().contains(&0)
        {
            self.last_tick = None;
            return;
        }

        let now = Instant::now();
        let elapsed = self
            .last_tick
            .replace(now)
            .map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.pacer.begin_frame();

        self.engine.diagnostics.frames.begin_frame();
        let _frame = crate::platform::OpenFrame(self.engine.diagnostics.clone());
        self.presenter.publish_color(&mut self.engine, &self.pacer);
        self.engine.tick(elapsed);
        self.captures
            .append(&mut self.engine.scenes.commands.captures);
        let recovery = self.presenter.surface_recovery();
        let waiting = recovery.pending && recovery.remaining_frames > 0;
        match self
            .presenter
            .present_engine(&mut self.engine, &mut self.captures)
        {
            Ok(true) => self.present_failures = 0,
            Ok(false) => {
                // Countdown frames did not attempt to acquire or recreate a surface.
                if !waiting || !self.presenter.surface_recovery().pending {
                    self.present_failures += 1;
                }
                if self.present_failures >= Self::MAX_PRESENT_FAILURES {
                    self.close_reason = SecondaryCloseReason::SurfaceLost;
                    self.closing = true;
                } else {
                    self.pacer.retry(now);
                }
            }
            Err(RunError::DeviceLost(_)) => {
                // The scene and its UI survive. The window waits for a new device, which the
                // host announces through `SecondaryWindowRegistry::set_device`.
                self.awaiting_device = true;
                self.last_tick = None;
            }
            Err(_) => {
                self.close_reason = SecondaryCloseReason::SurfaceLost;
                self.closing = true;
            }
        }

        let commands = &mut self.engine.scenes.commands;
        let resized = apply_window_commands(&self.window, commands, &mut self.clipboard);
        self.pacer.end_frame(now, commands);
        if std::mem::take(&mut commands.close) && self.engine.close_requested() {
            self.engine.exit();
        }
        if self.engine.exiting() {
            self.presenter.finish_captures();
            self.close_reason = SecondaryCloseReason::SceneExit;
            self.closing = true;
        } else if resized {
            self.resize();
        }
    }
}

/// Reusable registry managing secondary desktop windows, routing `winit 0.30` events
/// through the primary host's [`WindowLoop`] with bounded lifetime.
#[cfg(not(target_arch = "wasm32"))]
pub struct SecondaryWindowRegistry {
    next_id: u64,
    max_windows: usize,
    instance: Option<horizon_gpu::Instance>,
    gpu: Option<GraphicsDevice>,
    pub(crate) host_loss: Option<Arc<Mutex<Option<String>>>>,
    /// That of the program's own window.
    pub(crate) icon: crate::desktop::SharedIcon,
    windows: Vec<SecondaryWindow>,
    by_winit: HashMap<WindowId, usize>,
    pending_close_requests: Vec<SecondaryWindowId>,
    closed_ids: Vec<SecondaryWindowId>,
    /// The 3D renderer on its way between the program's own window and one that takes it, see
    /// [`SecondaryWindowRequest::takes_renderer_3d`].
    renderer: Option<crate::platform::Renderer3D>,
    /// The window that had the keyboard last, `None` for the program's own. It stays so while another program has it.
    in_front: Option<SecondaryWindowId>,
    turns: Turns,
}

/// A window's wish for a frame.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Turn {
    /// Since when it waits for one, and how many frames the other side had drawn by then.
    asked: Option<(Instant, u64)>,
    /// It was asked to paint and has let the window in use go first.
    is_put_off: bool,
    /// It has drawn before the system asked it to paint, which may still come.
    is_ahead: bool,
}

/// Who draws next. The system asks windows to paint in an order of its own, and one that always has a next frame ready can keep
/// another waiting for many of them, or for as long as it goes on.
///
/// The program's own window goes first while somebody works in it. Apart from that nobody waits for more than one frame of the
/// other side: a window whose turn has come draws at once, and not when the system gets to it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Turns {
    host: Turn,
    /// How many frames were drawn, by the program's own window and by the others.
    drawn: [u64; 2],
}

#[cfg(not(target_arch = "wasm32"))]
impl Turn {
    /// So long a window lets another one go first, which may never be asked to paint because it has just been covered.
    const LONGEST: Duration = Duration::from_millis(50);

    fn ask(&mut self, now: Instant, others: u64) {
        self.asked.get_or_insert((now, others));
        self.is_ahead = false;
    }

    /// Whether it draws now, without being asked to paint. `Err` is until when it waits.
    fn is_due(&mut self, now: Instant, others: u64) -> Result<bool, Instant> {
        let Some((since, seen)) = self.asked else { return Ok(false) };
        let until = since + Self::LONGEST;
        if others > seen || self.is_put_off && now >= until {
            // Where it was put off the system has asked already.
            *self = Self { is_ahead: !self.is_put_off, ..Self::default() };
            return Ok(true);
        }
        if self.is_put_off { Err(until) } else { Ok(false) }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Turns {
    /// The system asks one of the others to paint. Whether it draws.
    fn other_paints(&mut self, turn: &mut Turn, is_the_host_in_front: bool, now: Instant) -> bool {
        if std::mem::take(&mut turn.is_ahead) {
            return false;
        }
        let (_, seen) = *turn.asked.get_or_insert((now, self.drawn[0]));
        let does_the_host_wait = self.host.asked.is_some_and(|(since, _)| now < since + Turn::LONGEST);
        turn.is_put_off = is_the_host_in_front && does_the_host_wait && self.drawn[0] == seen;
        if !turn.is_put_off {
            *turn = Turn::default();
            self.drawn[1] += 1;
        }
        !turn.is_put_off
    }

    /// The same for each time round the loop.
    fn is_other_due(&mut self, turn: &mut Turn, now: Instant) -> Result<bool, Instant> {
        let is_due = turn.is_due(now, self.drawn[0])?;
        self.drawn[1] += u64::from(is_due);
        Ok(is_due)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for SecondaryWindowRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SecondaryWindowRegistry {
    pub const DEFAULT_MAX_WINDOWS: usize = 32;

    /// Only UI popouts share their parent's language. Independent secondary
    /// scenes can own a different catalog.
    pub(crate) fn sync_ui_locale(&mut self, resources: &horizon_scene::Resources) {
        if self.windows.is_empty() {
            return;
        }
        use crate::engine::{InheritedLocale, game_locale};
        let locale = game_locale(resources);
        for win in &mut self.windows {
            if win.ui().is_none() {
                continue;
            }
            let child = &mut win.engine.resources;
            match (&locale, child.get::<InheritedLocale>()) {
                (Some(next), Some(old))
                    if old.0.same_source(next) && old.0.generation() == next.generation() =>
                {
                    continue;
                }
                (None, None) => continue,
                (Some(next), _) => {
                    child.insert(InheritedLocale(next.clone()));
                }
                (None, _) => {
                    child.remove::<InheritedLocale>();
                }
            }
            win.mark_redraw();
        }
    }

    pub fn new() -> Self {
        Self {
            next_id: 1,
            max_windows: Self::DEFAULT_MAX_WINDOWS,
            instance: None,
            gpu: None,
            host_loss: None,
            icon: crate::desktop::SharedIcon::default(),
            windows: Vec::new(),
            by_winit: HashMap::new(),
            pending_close_requests: Vec::new(),
            closed_ids: Vec::new(),
            renderer: None,
            in_front: None,
            turns: Turns::default(),
        }
    }

    /// Whether the program's own window is the one that waits for its display. All windows are drawn on one thread, so only one
    /// of them may, and that is the one somebody works in: another one would hold it up by a frame of its display each time.
    pub(crate) fn leaves_the_host_waiting(&self) -> bool {
        !self.windows.iter().any(|window| Some(window.id) == self.in_front && !window.minimized && !window.is_hidden())
    }

    /// The program's own window waits for a frame.
    pub(crate) fn host_asks_for_frame(&mut self, now: Instant) {
        self.turns.host.ask(now, self.turns.drawn[1]);
    }

    /// Whether the program's own window draws now without being asked to paint, as another one has just had its turn.
    pub(crate) fn is_host_due(&mut self, now: Instant) -> bool {
        let is_due = self.turns.host.is_due(now, self.turns.drawn[1]) == Ok(true);
        self.turns.drawn[0] += u64::from(is_due);
        is_due
    }

    /// The system asks the program's own window to paint. Whether it draws.
    pub(crate) fn host_paints(&mut self) -> bool {
        let is_ahead = std::mem::take(&mut self.turns.host).is_ahead;
        self.turns.drawn[0] += u64::from(!is_ahead);
        !is_ahead
    }

    /// Whether one of the windows has the keyboard. The program is in use then, and none of its windows is behind it.
    pub(crate) fn has_keyboard(&self) -> bool {
        self.windows.iter().any(|window| window.focused)
    }

    /// The renderer that a closed window had from the program's own one.
    pub(crate) fn renderer_back(&mut self) -> Option<crate::platform::Renderer3D> {
        self.renderer.take()
    }

    pub fn with_max_windows(mut self, max: usize) -> Self {
        self.max_windows = max.max(1);
        self
    }

    pub const fn supports_secondary_windows() -> bool {
        true
    }

    pub fn set_graphics(&mut self, instance: horizon_gpu::Instance, gpu: GraphicsDevice) {
        self.host_loss = None;
        self.instance = Some(instance);
        self.gpu = Some(gpu);
    }

    /// Hands the registry the host's device. The host calls this whenever it makes a
    /// presenter, so a device that is new after a loss reaches every open window: each
    /// gets a surface and pipeline on it, and carries on with the scene and UI it had.
    /// The host suspended: no window's pipeline wakes the loop until [`Self::resume_wakes`].
    pub fn suspend_wakes(&mut self) {
        for win in &mut self.windows {
            win.detach_wake();
        }
    }

    /// The host resumed: every window's pipeline wakes the loop again.
    pub fn resume_wakes(&mut self) {
        for win in &mut self.windows {
            win.attach_wake();
        }
    }

    pub fn set_device(&mut self, gpu: GraphicsDevice) {
        if self.instance.is_none() {
            self.instance = Some(GraphicsDevice::instance());
        }
        if self.gpu.as_ref().is_none_or(|old| old.device != gpu.device) {
            self.host_loss = None;
        }
        self.gpu = Some(gpu.clone());
        self.reattach(&gpu);
    }

    /// Makes the presenter of every window again, on `gpu`.
    fn reattach(&mut self, gpu: &GraphicsDevice) {
        let Some(instance) = self.instance.clone() else {
            return;
        };
        for win in &mut self.windows {
            // Release the old swap chain before binding the same native window.
            win.presenter.suspend();
            match Presenter::with_device_on(
                instance.clone(),
                gpu.clone(),
                win.window.clone(),
                win.vsync,
                win.presenter.surface_factory.clone(),
            ) {
                Ok(mut presenter) => {
                    if let Some(signal) = &self.host_loss {
                        presenter.lost = signal.clone();
                    }
                    win.presenter = presenter;
                    win.attach_wake();
                    win.presenter
                        .set_diagnostics(Some(win.engine.diagnostics.clone()));
                    win.presenter.publish_status(&mut win.engine);
                    win.engine.resources.insert(gpu.clone());
                    win.refresh_metrics();
                    win.presenter.resize(win.metrics.physical_size);
                    win.engine
                        .resize(win.presenter.size(), win.metrics.scale_factor);
                    win.awaiting_device = false;
                    win.present_failures = 0;
                    win.last_tick = None;
                    win.pacer.request_frame();
                    win.window.request_redraw();
                }
                Err(_) => {
                    win.close_reason = SecondaryCloseReason::SurfaceLost;
                    win.closing = true;
                }
            }
        }
        self.cleanup_closed();
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn id_for_winit(&self, winit_id: WindowId) -> Option<SecondaryWindowId> {
        self.by_winit
            .get(&winit_id)
            .and_then(|&idx| self.windows.get(idx))
            .map(SecondaryWindow::id)
    }

    /// The window that shows the view at this address.
    #[cfg(target_os = "macos")]
    pub(crate) fn window_with_view(&self, view: usize) -> Option<WindowId> {
        let mut windows = self.windows.iter().map(|open| &open.window);
        windows.find(|window| crate::desktop::mac_frame::shows(window, view)).map(|window| window.id())
    }

    pub fn get(&self, id: SecondaryWindowId) -> Option<&SecondaryWindow> {
        self.windows.iter().find(|w| w.id == id && !w.closing)
    }

    pub fn get_mut(&mut self, id: SecondaryWindowId) -> Option<&mut SecondaryWindow> {
        self.windows.iter_mut().find(|w| w.id == id && !w.closing)
    }

    pub fn ids(&self) -> impl Iterator<Item = SecondaryWindowId> + '_ {
        self.windows
            .iter()
            .filter(|w| !w.closing)
            .map(SecondaryWindow::id)
    }

    pub fn open<S: Scene>(
        &mut self,
        events: &WindowLoop<'_>,
        request: SecondaryWindowRequest,
        scene: S,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        let gpu = self.gpu.clone().ok_or(SecondaryError::MissingGraphics)?;
        let instance = self
            .instance
            .get_or_insert_with(GraphicsDevice::instance)
            .clone();
        self.open_with_device(events, &instance, &gpu, request, scene)
    }

    pub fn open_ui(
        &mut self,
        events: &WindowLoop<'_>,
        request: SecondaryWindowRequest,
        ui: Ui,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        self.open(events, request, UiScene::new(ui))
    }

    pub fn open_with_device<S: Scene>(
        &mut self,
        events: &WindowLoop<'_>,
        instance: &horizon_gpu::Instance,
        gpu: &GraphicsDevice,
        request: SecondaryWindowRequest,
        scene: S,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        self.open_factory(events, instance, gpu, request, || scene)
    }

    fn open_factory<S: Scene>(
        &mut self,
        events: &WindowLoop<'_>,
        instance: &horizon_gpu::Instance,
        gpu: &GraphicsDevice,
        request: SecondaryWindowRequest,
        make: impl FnOnce() -> S,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        if self.windows.len() >= self.max_windows {
            return Err(SecondaryError::LimitReached(self.max_windows));
        }

        let mut attrs = WindowAttributes::default()
            .with_title(&request.title)
            .with_inner_size(LogicalSize::new(
                request.size[0].max(1),
                request.size[1].max(1),
            ))
            .with_resizable(request.resizable)
            .with_decorations(request.decorations)
            // One that has to go to its place first is shown there.
            .with_visible(!request.start_hidden && request.bounds.is_none())
            .with_active(!request.start_hidden && request.takes_keyboard && crate::platform::test_level().is_none())
            .with_window_level(crate::platform::test_level().unwrap_or_default())
            // Without a title bar it is maximised below, so that the way back is known.
            .with_maximized(request.maximized && request.decorations);
        #[cfg(target_os = "linux")]
        {
            attrs = crate::platform::known_to_desktop(attrs);
        }
        if let Some([x, y]) = request.position {
            attrs = attrs.with_position(LogicalPosition::new(x, y));
        }
        if let Some([mw, mh]) = request.min_size {
            attrs = attrs.with_min_inner_size(LogicalSize::new(mw.max(1), mh.max(1)));
        }
        if let Some([xw, xh]) = request.max_size {
            attrs = attrs.with_max_inner_size(LogicalSize::new(xw.max(1), xh.max(1)));
        }

        let window = Arc::new(events.create_window(self.icon.dress(attrs).0)?);
        self.icon.fit(&window);
        if let Some(bounds) = request.bounds {
            let least = request.min_size.unwrap_or(crate::desktop::DEFAULT_MIN_WINDOW_SIZE);
            crate::desktop::WindowBoundsTracker::new(least, false).restore_bounds(&window, bounds.into());
            window.set_visible(!request.start_hidden);
        } else if request.maximized && !request.decorations {
            crate::desktop::bounds::set_maximized(&window, true);
        }
        let mut presenter = Presenter::with_device_on(
            instance.clone(),
            gpu.clone(),
            window.clone(),
            request.vsync,
            events.surface_factory(),
        )?;
        if let Some(renderer) = self.renderer.take_if(|_| request.takes_renderer_3d) {
            presenter.take_renderer_3d(renderer);
        }
        if let Some(signal) = &self.host_loss
            && self
                .gpu
                .as_ref()
                .is_some_and(|host| host.device == gpu.device)
        {
            presenter.lost = signal.clone();
        }

        let id = SecondaryWindowId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);

        let close_policy = request.close_policy;
        let initial_presentation = request.presentation.clone();
        let start_hidden = request.start_hidden;
        let engine_cfg = EngineConfig {
            window: WindowConfig {
                title: request.title,
                size: [request.size[0].max(1), request.size[1].max(1)],
                resizable: request.resizable,
                fullscreen: false,
                decorations: request.decorations,
                visible: !start_hidden,
                vsync: request.vsync,
                canvas_id: None,
            },
            mode: request.mode,
            clear_color: request.clear_color,
            physics_hz: request.physics_hz.max(1),
            ..Default::default()
        };
        // The environment's pictures and quit time are for the application, not each window.
        let mut engine = GameEngine::new(engine_cfg).with_capture(CaptureOptions::default());
        engine.resources.insert(gpu.clone());
        presenter.set_diagnostics(Some(engine.diagnostics.clone()));
        presenter.publish_status(&mut engine);
        if let Some(pres) = initial_presentation {
            engine.set_presentation(pres);
        }
        engine.resize(presenter.size(), window.scale_factor() as f32);
        let actual = window.inner_size();
        engine
            .scenes
            .commands
            .observe_size([actual.width, actual.height], window.scale_factor());
        engine.start(make());

        let mut entry = SecondaryWindow {
            id,
            presenter,
            window,
            engine,
            clipboard: Clipboard::new(),
            pacer: Pacer::new(request.mode),
            vsync: request.vsync,
            awaiting_device: false,
            captures: Vec::new(),
            close_policy,
            close_reason: SecondaryCloseReason::UserClose,
            owner_queue: None,
            tag: None,
            focused: !start_hidden,
            minimized: false,
            occluded: false,
            close_requested: false,
            closing: false,
            last_tick: None,
            present_failures: 0,
            metrics: SecondaryWindowMetrics::default(),
            normal: request.bounds.unwrap_or_default(),
            has_host_renderer: request.takes_renderer_3d,
            turn: Turn::default(),
        };
        entry.refresh_metrics();
        entry.pacer.request_frame();
        if !start_hidden {
            entry.window.request_redraw();
        }

        let idx = self.windows.len();
        self.by_winit.insert(entry.winit_id(), idx);
        self.windows.push(entry);
        Ok(id)
    }

    pub fn close(&mut self, id: SecondaryWindowId) -> bool {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.close_reason = SecondaryCloseReason::ProgrammaticClose;
            w.closing = true;
            true
        } else {
            false
        }
    }

    /// Takes every window off the screen, before the teardown that ends the program.
    pub(crate) fn hide_all(&self) {
        for w in &self.windows {
            w.hide();
        }
    }

    pub fn close_all(&mut self) {
        for w in &mut self.windows {
            w.close_reason = SecondaryCloseReason::HostShutdown;
            w.closing = true;
        }
        self.cleanup_closed();
    }

    pub fn take_close_requests(&mut self) -> Vec<SecondaryWindowId> {
        std::mem::take(&mut self.pending_close_requests)
    }

    pub fn take_closed(&mut self) -> Vec<SecondaryWindowId> {
        std::mem::take(&mut self.closed_ids)
    }

    /// Routes a `winit` [`WindowEvent`] to the matching secondary window.
    /// Returns `true` if `winit_id` belonged to a secondary window (isolating it from the primary host).
    pub fn handle_window_event(
        &mut self,
        _events: &WindowLoop<'_>,
        winit_id: WindowId,
        event: &WindowEvent,
    ) -> bool {
        let Some(&idx) = self.by_winit.get(&winit_id) else {
            return false;
        };
        let minimized_before;
        let outcome = {
            let Some(win) = self.windows.get_mut(idx) else {
                return false;
            };
            if win.closing {
                return true;
            }
            crate::platform::route_caption(&win.window, &mut win.engine, event);
            #[cfg(windows)]
            if matches!(event, WindowEvent::Focused(true)) {
                crate::ui::platform::PlatformDialogs::set_owner(Some(&win.window));
            }
            minimized_before = win.minimized;
            router::route_window_event(
                &win.window,
                &mut win.engine,
                &mut win.clipboard,
                router::WindowFlags {
                    last_tick: &mut win.last_tick,
                    focused: &mut win.focused,
                    occluded: &mut win.occluded,
                    minimized: &mut win.minimized,
                },
                event,
            )
        };

        let is_the_host_in_front = self.leaves_the_host_waiting();
        let win = &mut self.windows[idx];
        if matches!(
            event,
            WindowEvent::Moved(_)
                | WindowEvent::Focused(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) {
            win.presenter.display_changed();
        }
        if matches!(event, WindowEvent::ScaleFactorChanged { .. }) {
            self.icon.fit(&win.window);
        }
        match outcome {
            router::RoutedEvent::Ignored => {}
            router::RoutedEvent::Handled {
                redraw,
                resized,
                moved,
                input,
            } => {
                if resized {
                    win.resize();
                } else if moved {
                    win.refresh_metrics();
                } else if matches!(event, WindowEvent::Focused(true)) {
                    win.pacer.set_refresh_hz(display_refresh_hz(&win.window));
                }
                if (resized || moved)
                    && let (Some(qid), Some(tag)) = (win.owner_queue, win.tag)
                {
                    push_local_event(
                        qid,
                        SecondaryWindowEvent::BoundsChanged {
                            tag,
                            id: win.id,
                            bounds: win.bounds(),
                        },
                    );
                }
                if let WindowEvent::Focused(val) = event
                    && let (Some(qid), Some(tag)) = (win.owner_queue, win.tag)
                {
                    push_local_event(
                        qid,
                        SecondaryWindowEvent::FocusChanged {
                            tag,
                            id: win.id,
                            focused: *val,
                        },
                    );
                }
                if input {
                    win.pacer.note_input(Instant::now());
                }
                if redraw && !win.minimized && !win.occluded {
                    win.pacer.request_frame();
                }
            }
            router::RoutedEvent::RedrawRequested => {
                if self.turns.other_paints(&mut win.turn, is_the_host_in_front, Instant::now()) {
                    win.draw_and_present();
                }
            }
            router::RoutedEvent::CloseRequested => {
                win.close_requested = true;
                match win.close_policy {
                    ClosePolicy::AutoClose => {
                        win.close_reason = SecondaryCloseReason::UserClose;
                        win.closing = true;
                    }
                    ClosePolicy::NotifyOwner => {
                        if !self.pending_close_requests.contains(&win.id) {
                            self.pending_close_requests.push(win.id);
                        }
                        if let (Some(qid), Some(tag)) = (win.owner_queue, win.tag) {
                            push_local_event(
                                qid,
                                SecondaryWindowEvent::CloseRequested { tag, id: win.id },
                            );
                        }
                    }
                }
            }
            router::RoutedEvent::Destroyed => {
                win.close_reason = SecondaryCloseReason::UserClose;
                win.closing = true;
            }
        }
        if let Some(win) = self.windows.get(idx)
            && win.minimized != minimized_before
            && let (Some(qid), Some(tag)) = (win.owner_queue, win.tag)
        {
            push_local_event(
                qid,
                SecondaryWindowEvent::MinimizedChanged {
                    tag,
                    id: win.id,
                    minimized: win.minimized,
                },
            );
        }
        self.cleanup_closed();
        true
    }

    fn bind_opened_window(
        &mut self,
        id: SecondaryWindowId,
        queue: &SecondaryWindowQueue,
        tag: Option<u64>,
    ) {
        self.bind_reply(id, queue, tag, queue.queue_id);
    }

    fn bind_reply(
        &mut self,
        id: SecondaryWindowId,
        queue: &SecondaryWindowQueue,
        tag: Option<u64>,
        reply: u64,
    ) {
        if let Some(w) = self.get_mut(id) {
            w.owner_queue = Some(reply);
            w.tag = tag;
            w.engine.resources.insert(queue.clone());
            if let Some(wake) = &queue.wake {
                w.engine.resources.insert(wake.clone());
            }
            w.attach_wake();
            if let (Some(tag), Some(scene)) = (tag, w.engine.scenes.active_mut::<UiScene>()) {
                scene.bind_link(reply, tag, id);
            }
        }
        if let Some(tag) = tag {
            push_local_event(reply, SecondaryWindowEvent::Opened { tag, id });
        }
    }

    /// Processes queued commands from [`SecondaryWindowQueue`], spawns/updates/closes windows.
    pub fn drain_queue(
        &mut self,
        events: &WindowLoop<'_>,
        queue: &SecondaryWindowQueue,
    ) -> Vec<Result<SecondaryWindowId, SecondaryError>> {
        self.drain_queue_beside(events, queue, None)
    }

    /// The same beside the program's own window, whose 3D renderer a new window may take with it.
    pub(crate) fn drain_queue_beside(
        &mut self,
        events: &WindowLoop<'_>,
        queue: &SecondaryWindowQueue,
        mut host: Option<&mut Presenter>,
    ) -> Vec<Result<SecondaryWindowId, SecondaryError>> {
        let local_pending = drain_local_commands(queue.queue_id);
        let pending: Vec<QueuedCommand> = queue
            .commands
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        let mut opened = Vec::new();

        for cmd in local_pending {
            match cmd {
                LocalCommand::OpenScene {
                    tag,
                    request,
                    scene,
                } => {
                    if request.takes_renderer_3d {
                        // The scene is made first: with it the view leaves the program's own window.
                        // One on its way back from a window that has just closed is as good.
                        self.renderer = host.as_mut().and_then(|host| host.give_renderer_3d()).or(self.renderer.take());
                    }
                    let res = self.open_boxed(events, request, scene());
                    match &res {
                        Ok(id) => self.bind_opened_window(*id, queue, tag),
                        Err(err) => {
                            if let Some(tag) = tag {
                                push_local_event(
                                    queue.queue_id,
                                    SecondaryWindowEvent::OpenFailed {
                                        tag,
                                        error: err.to_string(),
                                        ui: None,
                                    },
                                );
                            }
                        }
                    }
                    opened.push(res);
                }
                LocalCommand::OpenUi {
                    reply,
                    tag,
                    request,
                    ui,
                } => {
                    let mut ui = Some(ui);
                    let res = self
                        .gpu
                        .clone()
                        .ok_or(SecondaryError::MissingGraphics)
                        .and_then(|gpu| {
                            let instance = self
                                .instance
                                .get_or_insert_with(GraphicsDevice::instance)
                                .clone();
                            self.open_factory(events, &instance, &gpu, request, || {
                                UiScene::new(ui.take().unwrap())
                            })
                        });
                    match &res {
                        Ok(id) => self.bind_reply(*id, queue, Some(tag), reply),
                        Err(err) => {
                            push_local_event(
                                reply,
                                SecondaryWindowEvent::OpenFailed {
                                    tag,
                                    error: err.to_string(),
                                    ui,
                                },
                            );
                        }
                    }
                    opened.push(res);
                }
                LocalCommand::MutateUi { id, f } => {
                    if let Some(w) = self.get_mut(id) {
                        if let Some(ui) = w.ui_mut() {
                            f(ui);
                        }
                        w.mark_redraw();
                        w.window.request_redraw();
                    }
                }
            }
        }

        for cmd in pending {
            match cmd {
                QueuedCommand::OpenScene {
                    tag,
                    request,
                    scene,
                } => {
                    let res = self.open_boxed(events, request, scene());
                    if let Ok(id) = &res {
                        self.bind_opened_window(*id, queue, tag);
                    }
                    opened.push(res);
                }
                QueuedCommand::OpenUi {
                    tag,
                    request,
                    build,
                } => {
                    let res = self.open_ui(events, request, build());
                    if let Ok(id) = &res {
                        self.bind_opened_window(*id, queue, tag);
                    }
                    opened.push(res);
                }
                QueuedCommand::Close(id) => {
                    self.close(id);
                }
                QueuedCommand::SetTitle(id, title) => {
                    if let Some(w) = self.get_mut(id) {
                        w.set_title(title);
                    }
                }
                QueuedCommand::SetBounds(id, bounds) => {
                    if let Some(w) = self.get_mut(id) {
                        w.set_bounds(bounds);
                    }
                }
                QueuedCommand::SetPresentation(id, presentation) => {
                    if let Some(w) = self.get_mut(id) {
                        w.engine.set_presentation(presentation);
                        w.mark_redraw();
                        w.window.request_redraw();
                    }
                }
                QueuedCommand::RequestRedraw(id) => {
                    if let Some(w) = self.get_mut(id) {
                        w.mark_redraw();
                        w.window.request_redraw();
                    }
                }
                QueuedCommand::Focus(id) => {
                    if let Some(w) = self.get(id) {
                        w.focus();
                    }
                }
                QueuedCommand::Show(id) => {
                    if let Some(w) = self.get(id) {
                        w.show();
                    }
                }
                QueuedCommand::Hide(id) => {
                    if let Some(w) = self.get(id) {
                        w.hide();
                    }
                }
                QueuedCommand::BringToFront(id) => {
                    if let Some(w) = self.get(id) {
                        w.bring_to_front();
                    }
                }
                QueuedCommand::SetMinimized(id, minimized) => {
                    if let Some(w) = self.get(id) {
                        w.set_minimized(minimized);
                    }
                }
                QueuedCommand::SetMaximized(id, maximized) => {
                    if let Some(w) = self.get(id) {
                        w.set_maximized(maximized);
                    }
                }
                QueuedCommand::SetDocumentEdited(id, edited) => {
                    if let Some(w) = self.get(id) {
                        w.set_document_edited(edited);
                    }
                }
            }
        }
        self.cleanup_closed();
        opened
    }

    fn open_boxed(
        &mut self,
        events: &WindowLoop<'_>,
        request: SecondaryWindowRequest,
        scene: Box<dyn Scene>,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        struct BoxedScene(Box<dyn Scene>);
        impl Scene for BoxedScene {
            fn persistent(&self) -> bool {
                self.0.persistent()
            }
            fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.initialize(ctx);
            }
            fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.on_shown(ctx);
            }
            fn on_suspended(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.on_suspended(ctx);
            }
            fn on_resumed(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.on_resumed(ctx);
            }
            fn on_left(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.on_left(ctx);
            }
            fn on_returned(&mut self, ctx: &mut SceneContext<'_>) {
                self.0.on_returned(ctx);
            }
            fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
                self.0.update(ctx, dt);
            }
            fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
                self.0.fixed_update(ctx, dt);
            }
            fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
                self.0.draw(ctx, frame);
            }
            fn close_requested(&mut self, ctx: &mut SceneContext<'_>) -> bool {
                self.0.close_requested(ctx)
            }
            fn file_hovered(
                &mut self,
                ctx: &mut SceneContext<'_>,
                path: Option<std::path::PathBuf>,
            ) {
                self.0.file_hovered(ctx, path);
            }
            fn file_dropped(&mut self, ctx: &mut SceneContext<'_>, path: std::path::PathBuf) {
                self.0.file_dropped(ctx, path);
            }
        }
        self.open(events, request, BoxedScene(scene))
    }

    /// Drives per-window redraw scheduling and bounded teardown; returns the earliest timer deadline.
    pub fn about_to_wait(&mut self, events: &WindowLoop<'_>) -> Option<Instant> {
        self.about_to_wait_beside(events, false, false)
    }

    /// The same beside the program's own window, which may have the keyboard. `is_measured` takes the program for one in use.
    pub(crate) fn about_to_wait_beside(
        &mut self,
        _events: &WindowLoop<'_>,
        host_has_keyboard: bool,
        is_measured: bool,
    ) -> Option<Instant> {
        self.cleanup_closed();
        let now = Instant::now();
        let mut earliest: Option<Instant> = None;
        // Two windows of a program stand beside each other, often on two displays: the one without the keyboard is watched too.
        let in_use = host_has_keyboard || is_measured || self.has_keyboard();
        if host_has_keyboard {
            self.in_front = None;
        } else if let Some(window) = self.windows.iter().find(|window| window.focused) {
            self.in_front = Some(window.id);
        }
        let host_is_beside = !self.leaves_the_host_waiting();
        for win in &mut self.windows {
            let hidden = win.closing
                || win.awaiting_device
                || win.occluded
                || win.minimized
                || win.is_hidden()
                || win.presenter.size().contains(&0);
            win.pacer.sync_policy(&win.engine);
            let is_in_front = host_is_beside && self.in_front == Some(win.id);
            if !hidden {
                win.presenter.wait_for_display(win.vsync && is_in_front);
            }
            win.pacer.set_beside(!is_in_front);
            if hidden {
                win.turn = Turn::default();
            }
            match self.turns.is_other_due(&mut win.turn, now) {
                Ok(true) => win.draw_and_present(),
                Ok(false) => {}
                Err(until) => earliest = earliest.into_iter().chain([until]).min(),
            }
            earliest = earliest
                .into_iter()
                .chain(
                    win.presenter
                        .color_deadline(&mut win.engine, &mut win.pacer, hidden),
                )
                .min();
            let due = match win.pacer.schedule(now, in_use, hidden) {
                Wake::Idle => None,
                Wake::Now => {
                    win.turn.ask(now, self.turns.drawn[0]);
                    win.window.request_redraw();
                    None
                }
                Wake::Poll => {
                    win.window.request_redraw();
                    Some(now)
                }
                Wake::At(at) => Some(at),
            };
            earliest = earliest.into_iter().chain(due).min();
        }
        earliest
    }

    fn cleanup_closed(&mut self) {
        if !self.windows.iter().any(|w| w.closing) {
            return;
        }
        let mut kept = Vec::with_capacity(self.windows.len());
        self.by_winit.clear();
        for mut win in self.windows.drain(..) {
            if win.closing {
                win.detach_wake();
                if win.has_host_renderer {
                    self.renderer = win.presenter.give_renderer_3d();
                }
                let ui = win.take_ui();
                win.engine.finish_scenes();
                if let (Some(qid), Some(tag)) = (win.owner_queue, win.tag) {
                    push_local_event(
                        qid,
                        SecondaryWindowEvent::Closed {
                            id: win.id,
                            tag,
                            reason: win.close_reason,
                            ui,
                        },
                    );
                }
                self.closed_ids.push(win.id);
                drop(win);
            } else {
                let idx = kept.len();
                self.by_winit.insert(win.winit_id(), idx);
                kept.push(win);
            }
        }
        self.windows = kept;
    }
}

/// WebAssembly stub: browsers do not host independent native secondary OS windows.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct SecondaryWindowRegistry;

#[cfg(target_arch = "wasm32")]
impl SecondaryWindowRegistry {
    pub const DEFAULT_MAX_WINDOWS: usize = 0;

    pub fn new() -> Self {
        Self
    }

    pub const fn supports_secondary_windows() -> bool {
        false
    }

    pub fn set_graphics(&mut self, _instance: horizon_gpu::Instance, _gpu: GraphicsDevice) {}

    pub fn suspend_wakes(&mut self) {}

    pub fn resume_wakes(&mut self) {}

    pub fn set_device(&mut self, _gpu: GraphicsDevice) {}

    pub fn len(&self) -> usize {
        0
    }

    pub fn is_empty(&self) -> bool {
        true
    }

    pub fn id_for_winit(&self, _winit_id: WindowId) -> Option<SecondaryWindowId> {
        None
    }

    pub fn open<S: Scene>(
        &mut self,
        _events: &WindowLoop<'_>,
        _request: SecondaryWindowRequest,
        _scene: S,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        Err(SecondaryError::UnsupportedPlatform)
    }

    pub fn open_ui(
        &mut self,
        _events: &WindowLoop<'_>,
        _request: SecondaryWindowRequest,
        _ui: Ui,
    ) -> Result<SecondaryWindowId, SecondaryError> {
        Err(SecondaryError::UnsupportedPlatform)
    }

    pub fn close(&mut self, _id: SecondaryWindowId) -> bool {
        false
    }

    pub fn close_all(&mut self) {}

    pub fn take_close_requests(&mut self) -> Vec<SecondaryWindowId> {
        Vec::new()
    }

    pub fn take_closed(&mut self) -> Vec<SecondaryWindowId> {
        Vec::new()
    }

    pub fn handle_window_event(
        &mut self,
        _events: &WindowLoop<'_>,
        _winit_id: WindowId,
        _event: &WindowEvent,
    ) -> bool {
        false
    }

    pub fn drain_queue(
        &mut self,
        _events: &WindowLoop<'_>,
        queue: &SecondaryWindowQueue,
    ) -> Vec<Result<SecondaryWindowId, SecondaryError>> {
        let mut results = Vec::new();
        for cmd in drain_local_commands(queue.queue_id) {
            match cmd {
                LocalCommand::OpenScene { tag, .. } => {
                    if let Some(tag) = tag {
                        push_local_event(
                            queue.queue_id,
                            SecondaryWindowEvent::UnsupportedPlatform { tag, ui: None },
                        );
                    }
                    results.push(Err(SecondaryError::UnsupportedPlatform));
                }
                LocalCommand::OpenUi { reply, tag, ui, .. } => {
                    push_local_event(
                        reply,
                        SecondaryWindowEvent::UnsupportedPlatform { tag, ui: Some(ui) },
                    );
                    results.push(Err(SecondaryError::UnsupportedPlatform));
                }
                LocalCommand::MutateUi { .. } => {}
            }
        }
        let pending: Vec<QueuedCommand> = queue
            .commands
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        for cmd in pending {
            match cmd {
                QueuedCommand::OpenScene { tag, .. } | QueuedCommand::OpenUi { tag, .. } => {
                    if let Some(tag) = tag {
                        push_local_event(
                            queue.queue_id,
                            SecondaryWindowEvent::UnsupportedPlatform { tag, ui: None },
                        );
                    }
                    results.push(Err(SecondaryError::UnsupportedPlatform));
                }
                _ => {}
            }
        }
        results
    }

    pub fn about_to_wait(&mut self, _events: &WindowLoop<'_>) -> Option<Instant> {
        None
    }
}

#[cfg(all(test, windows, feature = "nanite"))]
mod window_tests;

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod turn_tests {
    use super::*;

    /// How the system may hand out the paints of two windows that both wait for one.
    #[derive(Clone, Copy, Debug)]
    enum Order {
        HostFirst,
        OtherFirst,
        /// Never the other one while the program's own window waits.
        OnlyHost,
        /// Never the program's own window while the other one waits.
        OnlyOther,
    }

    /// Who draws in a second where both windows ask for the next frame as soon as they have drawn one, such as somebody typing
    /// beside a running game. `c` is the program's own window with the code, `e` the other one with the engine.
    fn drawn(order: Order, is_the_host_in_front: bool) -> String {
        let mut windows = SecondaryWindowRegistry::new();
        let (mut turn, mut now, mut log) = (Turn::default(), Instant::now(), String::new());
        for _ in 0..200 {
            now += Duration::from_millis(5);
            if windows.turns.is_other_due(&mut turn, now) == Ok(true) {
                log.push('e');
            }
            if windows.is_host_due(now) {
                log.push('c');
            }
            turn.ask(now, windows.turns.drawn[0]);
            windows.host_asks_for_frame(now);
            let paints = match order {
                Order::HostFirst => "ce",
                Order::OtherFirst => "ec",
                Order::OnlyHost => "c",
                Order::OnlyOther => "e",
            };
            for window in paints.chars() {
                let draws = if window == 'c' {
                    windows.host_paints()
                } else {
                    windows.turns.other_paints(&mut turn, is_the_host_in_front, now)
                };
                log.extend(draws.then_some(window));
            }
        }
        log
    }

    /// The code comes first, then at most one frame of the engine, and the engine isn't left out twice in a row, however the system
    /// orders the paints.
    #[test]
    fn two_windows_that_always_want_a_frame_draw_in_turn() {
        for order in [Order::HostFirst, Order::OtherFirst, Order::OnlyHost] {
            let log = drawn(order, true);
            assert!(log.starts_with('c'), "{order:?}: {log}");
            assert!(!log.contains("ee") && !log.contains("ccc"), "{order:?}: {log}");
        }
        // Somebody works in the engine: the code goes on as well.
        for order in [Order::HostFirst, Order::OtherFirst, Order::OnlyOther] {
            let log = drawn(order, false);
            assert!(!log.contains("eee") && !log.contains("ccc"), "{order:?}: {log}");
        }
    }

    #[test]
    fn a_window_waits_for_one_that_is_never_asked_to_paint_but_not_for_ever() {
        let (mut windows, mut turn, now) = (SecondaryWindowRegistry::new(), Turn::default(), Instant::now());
        windows.host_asks_for_frame(now);
        assert!(!windows.turns.other_paints(&mut turn, true, now));
        assert_eq!(windows.turns.is_other_due(&mut turn, now + Turn::LONGEST / 2), Err(now + Turn::LONGEST));
        assert_eq!(windows.turns.is_other_due(&mut turn, now + Turn::LONGEST), Ok(true));
        assert_eq!(windows.turns.is_other_due(&mut turn, now + Turn::LONGEST), Ok(false));
    }

    /// A window that has drawn in its turn isn't drawn again for the paint that was asked for before.
    #[test]
    fn a_frame_that_came_early_is_drawn_once() {
        let (mut windows, mut turn, now) = (SecondaryWindowRegistry::new(), Turn::default(), Instant::now());
        turn.ask(now, 0);
        assert!(windows.host_paints());
        assert_eq!(windows.turns.is_other_due(&mut turn, now), Ok(true));
        assert!(!windows.turns.other_paints(&mut turn, true, now), "the paint that was still to come");
        assert!(windows.turns.other_paints(&mut turn, true, now), "a new one, of a window that was covered");
    }
}

#[cfg(test)]
mod glass_host_tests {
    use super::*;
    use crate::graphics::effects::GlassParams;

    fn tree() -> Ui {
        let mut ui = Ui::new();
        let id = ui.add(crate::ui::panels::Panel::new().with_glass(GlassParams::default()));
        ui.style_mut(id).unwrap().size = glam::Vec2::new(80., 30.);
        ui.update(
            &Default::default(),
            crate::core::Rect::new(0., 0., 200., 100.),
            0.,
        );
        ui
    }
    #[test]
    fn direct_and_secondary_frames_preserve_one_pane_per_widget() {
        let mut frame = Frame {
            scale_factor: 1.,
            ..Default::default()
        };
        frame.presentation.push_glass(GlassParams {
            rect: crate::core::Rect::new(1., 1., 10., 10.),
            ..Default::default()
        });
        frame.draw_ui(&mut tree());
        assert_eq!(frame.presentation.glass.len(), 1);
        assert_eq!(frame.ui_canvas.glass_count(), 1);
        let mut engine = crate::GameEngine::new(Default::default());
        engine.resize([200, 100], 1.);
        engine.start(UiScene::new(tree()));
        let frame = engine.tick(0.);
        assert!(frame.presentation.glass.is_empty());
        assert_eq!(frame.ui_canvas.glass_count(), 1);
    }
}
