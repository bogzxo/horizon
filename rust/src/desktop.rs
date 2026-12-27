//! 2D native display, window bounds, backdrop negotiation, clipboard, and desktop host services.
//!
//! Mirrors C# Horizon's `WindowManager` display/bounds/timing/backdrop/clipboard platform surface
//! using safe Rust `winit 0.30`, `wgpu`, `arboard`, `web-sys`, and `horizon_ui::platform`.
//!
//! # Intentional differences from C#
//!
//! - **Zero `unsafe` FFI**: Root workspace forbids `unsafe_code`. Backdrop negotiation uses
//!   `winit`'s safe `WindowExtWindows::set_system_backdrop` / `set_transparent` / `set_blur` and
//!   `wgpu::SurfaceCapabilities::alpha_modes` rather than private Win32 `SetWindowCompositionAttribute`.
//! - **Image clipboard**: native pictures go through `arboard`'s image API ([`NativeImageClipboard`],
//!   installed by [`DesktopClipboard::new`] when the system clipboard opens), the browser through
//!   `ClipboardItem` `image/png`. Pure-Rust PNG/DIBV5 codecs back both.
//! - **Notifications, badges, taskbar progress, jump lists**: no safe route in this workspace's
//!   dependencies, so a host registers a provider ([`PlatformNotifications`], [`PlatformAttention`]).
//!   Without one every call answers [`PlatformError::Unsupported`] and [`DesktopCapabilities`] says
//!   `false`. A window's own attention request (`winit`) works everywhere desktop.
//! - **Haptics**: [`PlatformHaptics`] keeps the C# gate (policy, gesture, 50 ms per pattern on a
//!   monotonic clock) and answers a [`HapticOutcome`] where C# returns nothing. The only backend
//!   here is the browser's `navigator.vibrate` ([`BrowserHaptics`] on `wasm32`), registered only
//!   when a host asks. Windows `InputHapticsManager` and AppKit's `NSHapticFeedbackManager` need
//!   unsafe FFI, so a host registers a [`HapticProvider`] of its own.
//! - **Thermal override**: `HORIZON_THERMAL` ([`parse_thermal_override`], [`effective_thermal`],
//!   [`apply_thermal_override`] for [`crate::FramePolicy`]). The OS thermal state has no safe
//!   portable source; a host that has one reports it through the policy.
//! - **Persistence**: [`PlatformPaths`] and [`PlatformStorage`] are files on a desktop and browser
//!   local storage on the web; [`BoundsStore`] keeps the window placement through them, only when
//!   asked ([`DesktopConfig::persist_bounds`]). `PlatformPaths.RefreshPath` is not ported (it
//!   needs `std::env::set_var`, which is unsafe in edition 2024, and the registry).
//! - **App quit**: `winit` reports a window close but not an application quit. [`AppQuitTracker`]
//!   is fed the closes by [`DesktopServices::on_window_event`]; the host calls
//!   [`DesktopServices::note_quit_requested`] where it hears a quit (macOS `exiting`, a signal).
//! - **Monitor work area & VRR**: `winit 0.30` exposes monitor outer bounds and nominal refresh
//!   millihertz, not taskbar-excluded work-area insets or VRR min-Hz flags; tiling uses monitor
//!   bounds and [`DisplayTimingInfo::from_monitor`] reports fixed-rate bounds from `winit`.
//! - **macOS represented file**: `winit` does not expose `NSWindow.representedFilename`, so
//!   `SetRepresentedFile` is tracked in [`DesktopSnapshot`] while `SetDocumentEdited` forwards to
//!   `WindowExtMacOS::set_document_edited`.

pub mod attention;
pub mod backdrop;
pub mod bounds;
pub mod chrome;
#[cfg(target_os = "macos")]
pub(crate) mod mac_frame;
pub mod clipboard;
pub mod commands;
pub mod display;
pub mod dropdown;
pub mod error;
pub mod haptics;
pub mod hotkey;
pub mod icon;
pub mod paths;
pub mod persistence;
pub mod power;
pub mod quit;
pub mod resizing;
pub mod storage;
pub mod workarea;

pub use attention::{
    AttentionCapabilities, AttentionProgress, AttentionProvider, DeliveredNotification, LaunchItem,
    NotificationAction, NotificationPermission, NotificationProvider, NotificationRequest,
    NotificationUrgency, PlatformAttention, PlatformNotifications,
};
pub use chrome::FrameInsets;
pub use dropdown::{
    DEFAULT_DROP_SECONDS, DEFAULT_DROP_SHARE, DropAction, DropDown, DropGeometry, DropRequest,
    DropState,
};
pub use error::PlatformError;
#[cfg(target_arch = "wasm32")]
pub use haptics::BrowserHaptics;
pub use haptics::{
    HapticCapabilities, HapticGate, HapticOutcome, HapticPattern, HapticPolicy, HapticProvider,
    PlatformHaptics,
};
pub use hotkey::{
    HotKey, HotKeyBackend, HotKeyCode, HotKeyId, HotKeyModifiers, HotKeyParseError, HotKeyPresses,
    HotKeys, PlatformHotKeys,
};
pub(crate) use icon::SharedIcon;
pub use icon::{WindowIconSource, WindowIconStatus, icon_frame, window_icon_support};
pub use paths::{FileAccessRetry, HostOs, PathRoots, PlatformPaths};
pub use persistence::{BoundsStore, decode_bounds, encode_bounds};
pub use power::{
    THERMAL_VARIABLE, apply_thermal_override, effective_thermal, map_thermal_state,
    parse_thermal_override, resolve_thermal, thermal_override,
};
pub use quit::AppQuitTracker;
pub use resizing::{RESIZE_SETTLE, ResizeState, ResizeTracker};
#[cfg(target_arch = "wasm32")]
pub use storage::BrowserStorage;
#[cfg(not(target_arch = "wasm32"))]
pub use storage::DiskStorage;
pub use storage::{
    MemoryStorage, PlatformStorage, StorageBackend, StorageCapabilities, StorageWrite,
};
pub use workarea::{PlatformWorkArea, WorkAreaProvider};

pub use backdrop::{
    BackdropController, BackdropKind, BackdropStatus, BackdropSurfacePlan, FrameAppearance,
    MAX_BACKDROP_FRAME_FAILURES, WindowCornerPreference, acrylic_gradient, choose_surface_format,
    choose_translucent_alpha_mode, configure_window_attributes, encode_border_rgb, inactive_tint,
    resolve_corner_preference, resolve_policy, resolve_wants_alpha,
};
pub use bounds::{
    BoundsRestoreOutcome, DEFAULT_DPI, DEFAULT_MIN_WINDOW_SIZE, DisplayApplyOutcome, FrameMetrics,
    RESIZE_CORNER, RESIZE_EDGE, TitleBarDragArea, WindowBounds, WindowBoundsTracker, WindowEdges,
    WindowTileKind, clamp_bounds_to_monitors, compute_tile_bounds, maximized_region,
    scale_from_dpi, scale_from_dpi_wparam, try_compute_dpi_suggested_rect, window_edges_at,
    work_area_for,
};
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub use clipboard::NativeImageClipboard;
pub use clipboard::{
    ClipboardCapabilities, ClipboardError, ClipboardImageBackend, ClipboardWakeCallback,
    DesktopClipboard, InjectableImageClipboard, PNG_SIGNATURE, PendingClipboardSlot, RgbaImageData,
    decode_dib_to_rgba, decode_png, dib_to_png, encode_dib_v5, encode_png_rgba, is_png,
    png_to_dib_v5,
};
pub use commands::{
    DesktopCapabilities, DesktopCommand, DesktopCommandQueue, DesktopEvent, DesktopUiBridge,
    UserAttentionKind, apply_desktop_action_name, apply_ui_desktop_action,
};
pub use display::{
    DisplayColorGamut, DisplayColorInfo, DisplayId, DisplaySelector, DisplaySettings, DisplayState,
    DisplayTimingHub, DisplayTimingInfo, FullscreenMode, FullscreenOutcome, MonitorInfo,
    ScreenRect, VideoModeInfo, VideoModeQuery, apply_fullscreen_mode, enumerate_monitors,
    enumerate_monitors_in_loop, select_monitor_from_loop, select_monitor_from_window,
};

pub use crate::ui::platform::{
    AppearancePreferences, ConfirmAlertRequest, DialogWakeCallback, PendingDialogSlot,
    PlatformAppearance, PlatformDialogOutcome, PlatformDialogs,
};

use crate::core::Color;
use crate::{GameEngine, WakeHandle};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use web_time::Instant;
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{InnerSizeWriter, WindowEvent},
    event_loop::ActiveEventLoop,
    window::{Theme, Window, WindowAttributes},
};

/// Startup configuration for [`DesktopServices`].
#[derive(Clone, Debug)]
pub struct DesktopConfig {
    pub enable_system_appearance: bool,
    pub enable_system_dialogs: bool,
    pub scale_to_display: bool,
    pub custom_frame: bool,
    pub min_window_size: [u32; 2],
    pub backdrop: BackdropKind,
    pub prefer_sdr_backdrop: bool,
    pub initial_bounds: Option<WindowBounds>,
    /// Picture for the window's corner and taskbar button. Read and decoded as the window's
    /// attributes are built, once; a failure leaves the system's icon (see
    /// [`DesktopSnapshot::window_icon`]).
    pub window_icon: Option<WindowIconSource>,
    /// Keeps the window from shrinking below `min_window_size`. Always on with `custom_frame`,
    /// where the program draws the frame as C# `DesktopWindow` does; otherwise only the bounds
    /// logic honours the size, as an app's own smaller window is not forced up to it.
    pub enforce_min_window_size: bool,
    /// Names the program's folder (`PlatformPaths::state(name)`) to keep the window bounds in.
    /// `None` keeps nothing and loads nothing; with a name the saved bounds are loaded once as
    /// the window is created (unless `initial_bounds` is set) and saved on [`DesktopServices::persist_bounds`].
    pub persist_bounds: Option<String>,
    /// Content runs under a transparent title bar and the system's own buttons stay (macOS; the
    /// UI's bar leaves [`DesktopSnapshot::frame_insets`] for them). The system keeps the presses in
    /// that bar unless [`crate::SceneCommands::set_window_movable`] says otherwise. Where there are no such
    /// buttons nothing changes. Not with `custom_frame`.
    pub native_chrome: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            enable_system_appearance: true,
            enable_system_dialogs: true,
            scale_to_display: false,
            custom_frame: false,
            min_window_size: DEFAULT_MIN_WINDOW_SIZE,
            backdrop: BackdropKind::None,
            prefer_sdr_backdrop: false,
            initial_bounds: None,
            window_icon: None,
            enforce_min_window_size: false,
            persist_bounds: None,
            native_chrome: false,
        }
    }
}

/// Read-only snapshot inserted into [`GameEngine::resources`] for scenes and UI widgets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopSnapshot {
    pub monitors: Vec<MonitorInfo>,
    pub timing: DisplayTimingInfo,
    pub color: DisplayColorInfo,
    pub display: DisplayState,
    pub bounds: WindowBounds,
    pub backdrop_status: BackdropStatus,
    pub backdrop_active: bool,
    /// What the program asked for ([`BackdropController::selected`]).
    pub backdrop_selected: BackdropKind,
    /// What that comes to after `HORIZON_WIN_BACKDROP` ([`BackdropController::requested`]), which
    /// the window and the surface are made for.
    pub backdrop_requested: BackdropKind,
    /// The surface and policy allow the requested material now (C# `WindowsBackdrop.Desired`).
    pub backdrop_desired: bool,
    /// The swapchain asks for translucent composition (C# `WindowsBackdrop.WantsAlpha`).
    pub backdrop_wants_alpha: bool,
    /// The material the window frame carries now, `None` once the platform refused it.
    pub backdrop_material: BackdropKind,
    /// The platform refused the material and the window stays opaque.
    pub backdrop_frame_failed: bool,
    pub appearance: AppearancePreferences,
    pub capabilities: DesktopCapabilities,
    pub document_edited: bool,
    pub represented_file: Option<PathBuf>,
    pub window_icon: WindowIconStatus,
    /// The smallest logical size the window was given, `None` when it has no limit.
    pub min_window_size: Option<[u32; 2]>,
    /// The window fills the screen it is on (C# `IsMaximized`).
    pub maximized: bool,
    /// The window is fullscreen, entered through the program or the system (C# `IsFullscreen`).
    pub fullscreen: bool,
    /// The window is down on the taskbar.
    pub minimized: bool,
    /// The window has the keyboard.
    pub focused: bool,
    /// What the system's frame controls cover of the window's top edge, in logical points, none
    /// without [`DesktopConfig::native_chrome`] and in fullscreen.
    pub frame_insets: FrameInsets,
}

/// Unified host-side coordinator for 2D desktop/display services, bounds restoration,
/// backdrop negotiation, clipboard, and `horizon_ui::platform` appearance/dialog bridges.
pub struct DesktopServices {
    config: DesktopConfig,
    monitors: Vec<MonitorInfo>,
    last_monitor_key: Option<(Option<String>, [i32; 2])>,
    timing: DisplayTimingHub,
    color: DisplayColorInfo,
    display: DisplayState,
    bounds: WindowBoundsTracker,
    backdrop: BackdropController,
    frame_appearance: FrameAppearance,
    clipboard: DesktopClipboard,
    ui_bridge: DesktopUiBridge,
    commands: DesktopCommandQueue,
    document_edited: bool,
    represented_file: Option<PathBuf>,
    window_icon: Mutex<WindowIconStatus>,
    pub(crate) icon: SharedIcon,
    min_window_size: Option<[u32; 2]>,
    window_maximized: bool,
    window_fullscreen: bool,
    window_minimized: bool,
    window_focused: bool,
    quit: AppQuitTracker,
    hot_keys: HotKeys,
    drop_down: DropDown,
    drop_state: DropState,
    resize: ResizeTracker,
    resize_state: ResizeState,
    bounds_store: Option<BoundsStore>,
    secondary_windows_supported: bool,
    pending_clipboard_text: Vec<PendingClipboardSlot<String>>,
    pending_clipboard_png: Vec<PendingClipboardSlot<Vec<u8>>>,
    pending_dialogs: Vec<PendingDialogSlot>,
    events: VecDeque<DesktopEvent>,
    wake: Option<WakeHandle>,
}

impl DesktopServices {
    /// Creates desktop services and optionally opts into `horizon_ui::platform` appearance/dialogs.
    #[must_use]
    pub fn new(config: DesktopConfig, wake: Option<WakeHandle>) -> Self {
        let icon = SharedIcon::new(config.window_icon.clone());
        let mut ui_bridge = DesktopUiBridge::new();
        if config.enable_system_appearance {
            ui_bridge.register_system_appearance();
        }
        if config.enable_system_dialogs {
            ui_bridge.register_system_dialogs();
        }
        let mut backdrop = BackdropController::new();
        backdrop.set_prefer_sdr(config.prefer_sdr_backdrop);
        backdrop.set_appearance(PlatformAppearance::preferences());
        if config.backdrop != BackdropKind::None {
            backdrop.request(config.backdrop);
        }
        let commands = match &wake {
            Some(w) => DesktopCommandQueue::with_wake(w.clone()),
            None => DesktopCommandQueue::new(),
        };
        let bounds = WindowBoundsTracker::new(config.min_window_size, config.scale_to_display);
        let min_window_size = (config.enforce_min_window_size || config.custom_frame)
            .then_some(config.min_window_size)
            .filter(|m| m[0] > 0 && m[1] > 0);
        let bounds_store = config.persist_bounds.clone().map(BoundsStore::new);
        Self {
            config,
            monitors: Vec::new(),
            last_monitor_key: None,
            timing: DisplayTimingHub::new(),
            color: DisplayColorInfo::SDR,
            display: DisplayState::default(),
            bounds,
            backdrop,
            frame_appearance: FrameAppearance::from_dark(PlatformAppearance::is_dark()),
            clipboard: DesktopClipboard::new(),
            ui_bridge,
            commands,
            document_edited: false,
            represented_file: None,
            window_icon: Mutex::new(WindowIconStatus::NotRequested),
            icon,
            min_window_size,
            window_maximized: false,
            window_fullscreen: false,
            window_minimized: false,
            window_focused: false,
            quit: AppQuitTracker::new(),
            hot_keys: HotKeys::new(wake.clone()),
            drop_down: DropDown::new(),
            drop_state: DropState::default(),
            resize: ResizeTracker::default(),
            resize_state: ResizeState::default(),
            bounds_store,
            secondary_windows_supported:
                crate::secondary::SecondaryWindowQueue::supports_secondary_windows(),
            pending_clipboard_text: Vec::new(),
            pending_clipboard_png: Vec::new(),
            pending_dialogs: Vec::new(),
            events: VecDeque::new(),
            wake,
        }
    }

    #[must_use]
    pub fn command_queue(&self) -> DesktopCommandQueue {
        self.commands.clone()
    }

    /// The keys heard whatever window is in front, shared with scenes through
    /// [`GameEngine::resources`].
    #[must_use]
    pub fn hot_keys(&self) -> HotKeys {
        self.hot_keys.clone()
    }

    /// Whether the window is being resized, shared with scenes through [`GameEngine::resources`].
    #[must_use]
    pub fn resize_state(&self) -> ResizeState {
        self.resize_state.clone()
    }

    /// Whether the window is down from the top of the screen, shared with scenes through
    /// [`GameEngine::resources`].
    #[must_use]
    pub fn drop_state(&self) -> DropState {
        self.drop_state.clone()
    }

    #[must_use]
    pub fn clipboard(&self) -> &DesktopClipboard {
        &self.clipboard
    }

    pub fn clipboard_mut(&mut self) -> &mut DesktopClipboard {
        &mut self.clipboard
    }

    #[must_use]
    pub fn backdrop(&self) -> &BackdropController {
        &self.backdrop
    }

    pub fn backdrop_mut(&mut self) -> &mut BackdropController {
        &mut self.backdrop
    }

    #[must_use]
    pub fn bounds_tracker(&self) -> &WindowBoundsTracker {
        &self.bounds
    }

    #[must_use]
    pub fn ui_bridge(&self) -> &DesktopUiBridge {
        &self.ui_bridge
    }

    #[must_use]
    pub fn capabilities(&self) -> DesktopCapabilities {
        DesktopCapabilities::detect(
            self.clipboard.capabilities(),
            self.config.custom_frame,
            self.secondary_windows_supported,
        )
    }

    #[must_use]
    pub fn snapshot(&self) -> DesktopSnapshot {
        DesktopSnapshot {
            monitors: self.monitors.clone(),
            timing: self.timing.current(),
            color: self.color,
            display: self.display,
            bounds: self.bounds.normal_bounds(),
            backdrop_status: self.backdrop.status(),
            backdrop_active: self.backdrop.is_active(),
            backdrop_selected: self.backdrop.selected(),
            backdrop_requested: self.backdrop.requested(),
            backdrop_desired: self.backdrop.desired(),
            backdrop_wants_alpha: self.backdrop.wants_alpha(),
            backdrop_material: self.backdrop.frame_material(),
            backdrop_frame_failed: self.backdrop.frame_failed(),
            appearance: PlatformAppearance::preferences(),
            capabilities: self.capabilities(),
            document_edited: self.document_edited,
            represented_file: self.represented_file.clone(),
            window_icon: self.window_icon_status(),
            min_window_size: self.min_window_size,
            maximized: self.window_maximized,
            fullscreen: self.window_fullscreen,
            minimized: self.window_minimized,
            focused: self.window_focused,
            frame_insets: self.frame_insets(),
        }
    }

    /// What the system's frame controls cover of the window's top edge (C# `FrameInsets`), in
    /// logical points; [`FrameInsets::scaled`] gives the window's pixels.
    #[must_use]
    pub fn frame_insets(&self) -> FrameInsets {
        if self.config.native_chrome
            && !self.config.custom_frame
            && cfg!(target_os = "macos")
            && !self.window_fullscreen
        {
            FrameInsets::MACOS_TRAFFIC_LIGHTS
        } else {
            FrameInsets::NONE
        }
    }

    /// What became of the configured or last set window icon.
    #[must_use]
    pub fn window_icon_status(&self) -> WindowIconStatus {
        self.window_icon
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Shares the quit tracker, to feed it from wherever the system's quit is heard.
    #[must_use]
    pub fn quit_tracker(&self) -> AppQuitTracker {
        self.quit.clone()
    }

    /// The application was asked to quit (macOS `exiting`, a termination signal, logout).
    pub fn note_quit_requested(&self) {
        self.quit.quit_seen();
    }

    /// Whether the close being handled is the application quitting and not a window closing.
    /// Asked once for each close, it forgets.
    #[must_use]
    pub fn take_quit(&self) -> bool {
        self.quit.take_quit()
    }

    /// Where the window bounds are kept, when [`DesktopConfig::persist_bounds`] names the program.
    #[must_use]
    pub fn bounds_store(&self) -> Option<&BoundsStore> {
        self.bounds_store.as_ref()
    }

    /// Saves the window's normal (restored) bounds. `Ok(false)` when persistence is not configured.
    pub fn persist_bounds(&self) -> Result<bool, PlatformError> {
        let Some(store) = &self.bounds_store else {
            return Ok(false);
        };
        let mut bounds = self.bounds.normal_bounds();
        bounds.maximized = self.window_maximized;
        store.save(&bounds)?;
        Ok(true)
    }

    /// Publishes [`DesktopCommandQueue`] and [`DesktopSnapshot`] into [`GameEngine::resources`].
    pub fn attach_to_engine(&self, engine: &mut GameEngine) {
        engine.resources.insert(self.commands.clone());
        engine.resources.insert(self.hot_keys.clone());
        engine.resources.insert(self.drop_state.clone());
        engine.resources.insert(self.resize_state.clone());
        engine.resources.insert(self.snapshot());
    }

    /// Refreshes [`DesktopSnapshot`] inside [`GameEngine::resources`].
    pub fn sync_snapshot_to_engine(&self, engine: &mut GameEngine) {
        engine.resources.insert(self.snapshot());
    }

    /// Applies backdrop pre-creation flags onto [`WindowAttributes`].
    #[must_use]
    pub fn configure_window_attributes(&self, attrs: WindowAttributes) -> WindowAttributes {
        let mut attrs = configure_window_attributes(attrs, self.backdrop.requested());
        #[cfg(target_os = "macos")]
        if self.config.native_chrome && !self.config.custom_frame {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs = attrs
                .with_titlebar_transparent(true)
                .with_fullsize_content_view(true)
                .with_title_hidden(true);
        }
        let (next, status) = self.icon.dress(attrs);
        attrs = next;
        *self
            .window_icon
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = status;
        if let Some([w, h]) = self.min_window_size {
            attrs = attrs.with_min_inner_size(LogicalSize::new(f64::from(w), f64::from(h)));
        }
        attrs
    }

    /// Enumerates monitors before window creation from an [`ActiveEventLoop`].
    pub fn refresh_monitors_in_loop(&mut self, event_loop: &ActiveEventLoop) -> &[MonitorInfo] {
        self.monitors = enumerate_monitors_in_loop(event_loop);
        &self.monitors
    }

    /// Initializes monitor list, optional restored bounds, frame appearance, and surface backdrop
    /// immediately after the primary `Window` is created.
    pub fn on_window_created(
        &mut self,
        window: &Window,
        surface_caps: Option<&wgpu::SurfaceCapabilities>,
    ) -> DesktopSnapshot {
        let restored = match (self.config.initial_bounds, &self.bounds_store) {
            (Some(bounds), _) => Some(bounds),
            (None, Some(store)) => match store.load() {
                Ok(saved) => saved,
                Err(error) => {
                    self.fail("load window bounds", error);
                    None
                }
            },
            (None, None) => None,
        };
        if let Some(bounds) = restored {
            let _ = self.bounds.restore_bounds(window, bounds);
        }
        self.refresh_window_metrics(window);
        self.icon.fit(window);
        if let Some(theme) = window.theme() {
            let prefs = self.ui_bridge.on_theme_changed(theme);
            self.backdrop.set_appearance(prefs);
            self.frame_appearance.dark = prefs.is_dark;
        }
        self.frame_appearance.apply_to_window(
            window,
            crate::desktop::bounds::is_maximized(window),
            window.fullscreen().is_some(),
        );
        if let Some(caps) = surface_caps {
            let _ = self.on_surface_capabilities(caps, window);
        } else {
            let status = self.backdrop.apply_to_window(window);
            self.events.push_back(DesktopEvent::BackdropChanged(status));
        }
        self.snapshot()
    }

    /// Negotiates `wgpu` surface alpha mode and SDR/HDR format for the active backdrop policy.
    pub fn on_surface_capabilities(
        &mut self,
        capabilities: &wgpu::SurfaceCapabilities,
        window: &Window,
    ) -> BackdropSurfacePlan {
        let before = self.backdrop.status();
        let mut plan = self.backdrop.negotiate_surface(capabilities);
        let after = self.backdrop.apply_to_window(window);
        plan.status = after;
        if after != before {
            self.events.push_back(DesktopEvent::BackdropChanged(after));
        }
        plan
    }

    /// Resolves the surface clear color considering active/inactive backdrop state.
    #[must_use]
    pub fn clear_color_for(&self, opaque_fallback: Color) -> Color {
        self.backdrop.effective_clear_color(opaque_fallback)
    }

    /// Gives a new window the frame its attributes can't. Called before it is shown.
    pub fn dress_window(&self, window: &Window) {
        #[cfg(target_os = "macos")]
        if self.config.native_chrome && !self.config.custom_frame {
            mac_frame::set_compact_bar(window, window.fullscreen().is_none());
        }
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    /// Takes over the window's place and state, and gives it the frame that goes with them.
    fn follow_window_state(&mut self, window: &Window) {
        let before = (self.window_maximized, self.window_fullscreen);
        self.refresh_window_geometry(window);
        if before != (self.window_maximized, self.window_fullscreen) {
            self.frame_appearance.apply_to_window(window, self.window_maximized, self.window_fullscreen);
            self.dress_window(window);
        }
    }

    /// Whether the window went into full screen or out of it since the last event that says anything about the window.
    /// On macOS it has its old size back before it is out, and no event follows when it is.
    #[cfg(target_os = "macos")]
    pub(crate) fn follow_fullscreen(&mut self, window: &Window) -> bool {
        let changed = self.window_fullscreen != window.fullscreen().is_some();
        if changed {
            self.follow_window_state(window);
        }
        changed
    }

    /// Updates monitor, bounds, DPI, focus, backdrop, and appearance state from a `WindowEvent`.
    /// Returns `true` if desktop state changed (suggesting a snapshot sync or redraw check).
    pub fn on_window_event(&mut self, window: &Window, event: &mut WindowEvent) -> bool {
        match event {
            WindowEvent::Resized(_) => {
                self.resize.note(Instant::now());
                self.resize_state.set(true);
                self.follow_window_state(window);
                let current_bounds = self.bounds.capture_from_window(window);
                self.events
                    .push_back(DesktopEvent::BoundsChanged(current_bounds));
                true
            }
            WindowEvent::Moved(_) => {
                // Avoid calling `enumerate_monitors` / `EnumDisplaySettingsExW` on every WM_MOVE
                // pixel during interactive window drag; only refresh monitor metadata when the
                // window actually crosses onto a different monitor.
                if Self::current_monitor_key(window) != self.last_monitor_key {
                    self.refresh_window_metrics(window);
                } else {
                    self.window_maximized = self.bounds.capture_from_window(window).maximized;
                }
                let current_bounds = self.bounds.capture_from_window(window);
                self.events
                    .push_back(DesktopEvent::BoundsChanged(current_bounds));
                true
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                inner_size_writer,
            } => self.on_scale_factor_changed(window, *scale_factor, Some(inner_size_writer)),
            WindowEvent::Focused(focused) => {
                self.window_focused = *focused;
                self.backdrop.set_window_focus(*focused);
                let status = self.backdrop.apply_to_window(window);
                self.events.push_back(DesktopEvent::BackdropChanged(status));
                true
            }
            WindowEvent::ThemeChanged(theme) => {
                self.on_theme_changed(window, *theme);
                true
            }
            WindowEvent::CloseRequested => {
                self.quit.window_close_seen();
                false
            }
            _ => false,
        }
    }

    /// Handles DPI scale transitions explicitly when `WindowEvent` is borrowed immutably.
    pub fn on_scale_factor_changed(
        &mut self,
        window: &Window,
        scale_factor: f64,
        writer: Option<&mut InnerSizeWriter>,
    ) -> bool {
        if let Some(writer) = writer {
            let _ = self
                .bounds
                .handle_scale_factor_changed(window, scale_factor, writer);
        }
        self.refresh_window_metrics(window);
        self.icon.fit(window);
        let current_bounds = self.bounds.capture_from_window(window);
        self.events
            .push_back(DesktopEvent::BoundsChanged(current_bounds));
        true
    }

    fn on_theme_changed(&mut self, window: &Window, theme: Theme) {
        let prefs = self.ui_bridge.on_theme_changed(theme);
        self.backdrop.set_appearance(prefs);
        self.frame_appearance.dark = prefs.is_dark;
        self.frame_appearance.apply_to_window(
            window,
            crate::desktop::bounds::is_maximized(window),
            window.fullscreen().is_some(),
        );
        let status = self.backdrop.apply_to_window(window);
        self.events.push_back(DesktopEvent::ThemeChanged {
            is_dark: prefs.is_dark,
            preferences: prefs,
        });
        self.events.push_back(DesktopEvent::BackdropChanged(status));
    }

    fn current_monitor_key(window: &Window) -> Option<(Option<String>, [i32; 2])> {
        let monitor = window.current_monitor()?;
        let pos = monitor.position();
        Some((monitor.name(), [pos.x, pos.y]))
    }

    fn refresh_window_geometry(&mut self, window: &Window) {
        if Self::current_monitor_key(window) != self.last_monitor_key {
            self.refresh_window_metrics(window);
            return;
        }
        self.display = DisplayState::from_window(window);
        self.window_maximized = self.bounds.capture_from_window(window).maximized;
        self.window_fullscreen = window.fullscreen().is_some();
        let size = window.inner_size();
        self.window_minimized =
            window.is_minimized().unwrap_or(false) || size.width == 0 || size.height == 0;
        self.window_focused = window.has_focus();
    }

    fn refresh_window_metrics(&mut self, window: &Window) {
        self.last_monitor_key = Self::current_monitor_key(window);
        let next_monitors = enumerate_monitors(window);
        if next_monitors != self.monitors {
            self.monitors = next_monitors.clone();
            self.events
                .push_back(DesktopEvent::MonitorsChanged(next_monitors));
        }
        self.display = DisplayState::from_window(window);
        let next_timing = window
            .current_monitor()
            .map(|m| DisplayTimingInfo::from_monitor(&m))
            .unwrap_or(DisplayTimingInfo::UNKNOWN);
        if self.timing.publish(next_timing) {
            self.events
                .push_back(DesktopEvent::DisplayTimingChanged(next_timing));
        }
        self.window_maximized = self.bounds.capture_from_window(window).maximized;
        self.window_fullscreen = window.fullscreen().is_some();
        let size = window.inner_size();
        self.window_minimized =
            window.is_minimized().unwrap_or(false) || size.width == 0 || size.height == 0;
        self.window_focused = window.has_focus();
    }

    /// Queues an [`DesktopEvent::OperationFailed`] when `result` failed, and returns its value otherwise.
    fn report<T, E: Into<PlatformError>>(
        &mut self,
        operation: &'static str,
        result: Result<T, E>,
    ) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.fail(operation, error.into());
                None
            }
        }
    }

    fn fail(&mut self, operation: &'static str, error: PlatformError) {
        self.events
            .push_back(DesktopEvent::OperationFailed { operation, error });
    }

    /// Drains and executes queued [`DesktopCommand`]s on the host window thread.
    pub fn drain_commands(&mut self, window: &Window) -> Vec<DesktopEvent> {
        let pending = self.commands.drain();
        for cmd in pending {
            self.execute_command(window, cmd);
        }
        self.poll_async()
    }

    fn execute_command(&mut self, window: &Window, cmd: DesktopCommand) {
        match cmd {
            DesktopCommand::SetTitle(title) => window.set_title(&title),
            DesktopCommand::ApplyDisplay(settings) => {
                let _ = self.bounds.apply_display_settings(window, &settings);
                self.refresh_window_metrics(window);
            }
            DesktopCommand::SetFullscreen(mode) => {
                let _ = apply_fullscreen_mode(window, &mode);
                self.frame_appearance.apply_to_window(
                    window,
                    crate::desktop::bounds::is_maximized(window),
                    window.fullscreen().is_some(),
                );
                self.refresh_window_metrics(window);
            }
            DesktopCommand::SetMaximized(maximized) => {
                crate::desktop::bounds::set_maximized(window, maximized);
                self.frame_appearance.apply_to_window(
                    window,
                    maximized,
                    window.fullscreen().is_some(),
                );
            }
            DesktopCommand::ToggleMaximized => {
                let next = !crate::desktop::bounds::is_maximized(window);
                crate::desktop::bounds::set_maximized(window, next);
                self.frame_appearance
                    .apply_to_window(window, next, window.fullscreen().is_some());
            }
            DesktopCommand::SetMinimized(minimized) => window.set_minimized(minimized),
            DesktopCommand::SetVisible(visible) => window.set_visible(visible),
            DesktopCommand::BringToFront => {
                window.set_minimized(false);
                window.set_visible(true);
                window.focus_window();
            }
            DesktopCommand::RequestUserAttention(kind) => {
                window.request_user_attention(kind.to_winit());
            }
            DesktopCommand::SetBounds(bounds) => {
                let _ = self.bounds.restore_bounds(window, bounds);
                self.refresh_window_metrics(window);
            }
            DesktopCommand::TileWindow(kind) => {
                if self.bounds.tile_window(window, kind) {
                    self.refresh_window_metrics(window);
                }
            }
            DesktopCommand::SetWindowLevel(level) => window.set_window_level(level),
            DesktopCommand::SetDecorations(decorations) => window.set_decorations(decorations),
            DesktopCommand::SetResizable(resizable) => window.set_resizable(resizable),
            DesktopCommand::SetEnabledButtons(buttons) => window.set_enabled_buttons(buttons),
            DesktopCommand::SetFrameAppearance(appearance) => {
                self.frame_appearance = appearance;
                self.frame_appearance.apply_to_window(
                    window,
                    crate::desktop::bounds::is_maximized(window),
                    window.fullscreen().is_some(),
                );
            }
            DesktopCommand::RequestBackdrop { kind, pause } => {
                self.backdrop.request_with_pause(kind, pause);
                let status = self.backdrop.apply_to_window(window);
                self.events.push_back(DesktopEvent::BackdropChanged(status));
            }
            DesktopCommand::SetAcrylicTint(tint) => {
                self.backdrop.set_acrylic_tint(tint);
                let status = self.backdrop.apply_to_window(window);
                self.events.push_back(DesktopEvent::BackdropChanged(status));
            }
            DesktopCommand::SetCleanAcrylic(clean) => {
                self.backdrop.set_clean_acrylic(clean);
                let status = self.backdrop.apply_to_window(window);
                self.events.push_back(DesktopEvent::BackdropChanged(status));
            }
            DesktopCommand::SetPreferSdrBackdrop(prefer_sdr) => {
                self.backdrop.set_prefer_sdr(prefer_sdr);
            }
            DesktopCommand::SetBackdropFocusFromApp(from_app) => {
                self.backdrop.set_focus_from_application(from_app);
                let status = self.backdrop.apply_to_window(window);
                self.events.push_back(DesktopEvent::BackdropChanged(status));
            }
            DesktopCommand::SetDocumentEdited(edited) => {
                if self.document_edited != edited {
                    self.document_edited = edited;
                    #[cfg(target_os = "macos")]
                    {
                        use winit::platform::macos::WindowExtMacOS;
                        window.set_document_edited(edited);
                    }
                }
            }
            DesktopCommand::SetRepresentedFile(path) => {
                self.represented_file = path.filter(|p| !p.as_os_str().is_empty());
            }
            DesktopCommand::CopyText(text) => {
                let result = self.clipboard.write_text(&text);
                self.report("copy text", result);
            }
            DesktopCommand::CopyHtml { html, text } => {
                // A system without a clipboard for HTML still gets the text.
                let result = self.clipboard.write_html(&html, Some(&text));
                let result = result.or_else(|_| self.clipboard.write_text(&text));
                self.report("copy text", result);
            }
            DesktopCommand::CopyPng(png) => {
                let result = self.clipboard.write_png(&png);
                self.report("copy picture", result);
            }
            DesktopCommand::CopyImage(image) => {
                let result = image
                    .encode_png()
                    .and_then(|png| self.clipboard.write_png(&png));
                self.report("copy picture", result);
            }
            DesktopCommand::CopyFiles(paths) => {
                let result = self.clipboard.write_files(&paths);
                self.report("copy files", result);
            }
            DesktopCommand::RequestClipboardText => {
                let slot = self.clipboard.spawn_read_text(self.wake_callback());
                self.pending_clipboard_text.push(slot);
            }
            DesktopCommand::RequestClipboardPng => {
                let slot = self.clipboard.spawn_read_png(self.wake_callback());
                self.pending_clipboard_png.push(slot);
            }
            DesktopCommand::RequestClipboardFiles => {
                let res = self.clipboard.read_files().map_err(|e| e.to_string());
                self.events.push_back(DesktopEvent::ClipboardFiles(res));
            }
            DesktopCommand::OpenFileDialog(req) => {
                if let Some(slot) = self.ui_bridge.spawn_file_dialog(&req, self.wake_callback()) {
                    self.pending_dialogs.push(slot);
                }
            }
            DesktopCommand::ConfirmAlert(req) => {
                if let Some(slot) = self
                    .ui_bridge
                    .spawn_confirm_alert(&req, self.wake_callback())
                {
                    self.pending_dialogs.push(slot);
                }
            }
            DesktopCommand::SyncSystemAppearance => {
                if let Some(prefs) = self.ui_bridge.poll_appearance() {
                    self.backdrop.set_appearance(prefs);
                    self.frame_appearance.dark = prefs.is_dark;
                    self.frame_appearance.apply_to_window(
                        window,
                        crate::desktop::bounds::is_maximized(window),
                        window.fullscreen().is_some(),
                    );
                    let status = self.backdrop.apply_to_window(window);
                    self.events.push_back(DesktopEvent::ThemeChanged {
                        is_dark: prefs.is_dark,
                        preferences: prefs,
                    });
                    self.events.push_back(DesktopEvent::BackdropChanged(status));
                }
            }
            DesktopCommand::SetThemeOverride(theme) => window.set_theme(theme),
            DesktopCommand::SetWindowIcon(source) => {
                let status = icon::apply_to_window(window, source.as_ref());
                match &status {
                    WindowIconStatus::Failed(error) => {
                        self.fail("set window icon", error.clone());
                    }
                    WindowIconStatus::Unsupported(reason) => {
                        self.fail(
                            "set window icon",
                            PlatformError::unsupported("window icon", reason),
                        );
                    }
                    _ => {}
                }
                *self.icon.get() = source;
                *self
                    .window_icon
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = status;
            }
            DesktopCommand::SetMinWindowSize(size) => {
                let size = size.filter(|s| s[0] > 0 && s[1] > 0);
                if !self.capabilities().min_window_size {
                    self.fail(
                        "set minimum window size",
                        PlatformError::unsupported(
                            "minimum window size",
                            "this platform cannot limit the window's size",
                        ),
                    );
                    return;
                }
                self.min_window_size = size;
                if let Some(size) = size {
                    self.bounds.set_min_size(size);
                }
                window.set_min_inner_size(
                    size.map(|[w, h]| LogicalSize::new(f64::from(w), f64::from(h))),
                );
            }
            DesktopCommand::SetBadge(label) => {
                let result = PlatformAttention::set_badge(label.as_deref());
                self.report("set icon badge", result);
            }
            DesktopCommand::SetProgress { state, fraction } => {
                let result = PlatformAttention::set_progress(state, fraction);
                self.report("set taskbar progress", result);
            }
            DesktopCommand::SetLaunchItems(items) => {
                let result = PlatformAttention::set_launch_items(&items);
                self.report("set launch items", result);
            }
            DesktopCommand::PostNotification(request) => {
                let result = PlatformNotifications::post(&request);
                self.report("post notification", result);
            }
            DesktopCommand::ClearNotification(id) => {
                let result = PlatformNotifications::clear(&id);
                self.report("clear notification", result);
            }
            DesktopCommand::RequestNotificationPermission => {
                let result = PlatformNotifications::request_permission();
                self.report("request notification permission", result);
            }
            DesktopCommand::SaveBounds => match self.persist_bounds() {
                Ok(true) => {}
                Ok(false) => self.fail(
                    "save window bounds",
                    PlatformError::invalid(
                        "window bounds",
                        "DesktopConfig::persist_bounds names no program",
                    ),
                ),
                Err(error) => self.fail("save window bounds", error),
            },
            DesktopCommand::ClearSavedBounds => {
                if let Some(store) = self.bounds_store.clone() {
                    let result = store.clear();
                    self.report("clear saved window bounds", result);
                }
            }
            DesktopCommand::Drop(request) => {
                let geometry = self.drop_geometry(window);
                let actions = self.drop_down.start(request, geometry, Instant::now());
                self.run_drop_actions(window, &actions);
            }
        }
    }

    /// Where the window is and how much room the drop down has.
    fn drop_geometry(&self, window: &Window) -> DropGeometry {
        let outer = window.outer_size();
        let position = window.outer_position().ok();
        let area = window
            .current_monitor()
            .or_else(|| window.primary_monitor())
            .map_or_else(
                || {
                    ScreenRect::new(
                        0,
                        0,
                        i32::try_from(outer.width).unwrap_or(i32::MAX),
                        i32::try_from(outer.height).unwrap_or(i32::MAX),
                    )
                },
                |monitor| PlatformWorkArea::of(display::monitor_rect(&monitor)),
            );
        let scale = window.scale_factor();
        let minimum_height = self.min_window_size.map_or(0, |[_, h]| {
            (f64::from(h) * scale).round().min(f64::from(i32::MAX)) as i32
        });
        DropGeometry {
            area,
            minimum_height,
            placeable: !cfg!(target_arch = "wasm32") && position.is_some(),
            maximized: crate::desktop::bounds::is_maximized(window),
            y: position.map_or(0, |p| p.y),
        }
    }

    fn run_drop_actions(&mut self, window: &Window, actions: &[DropAction]) {
        for action in actions {
            match *action {
                DropAction::Unmaximize => {
                    crate::desktop::bounds::set_maximized(window, false);
                    self.frame_appearance.apply_to_window(
                        window,
                        false,
                        window.fullscreen().is_some(),
                    );
                }
                DropAction::Resize { width, height } => {
                    let _ = window.request_inner_size(PhysicalSize::new(
                        width.max(1) as u32,
                        height.max(1) as u32,
                    ));
                }
                DropAction::MoveTo { x, y } => {
                    window.set_outer_position(PhysicalPosition::new(x, y))
                }
                DropAction::MoveY(y) => {
                    if let Ok(at) = window.outer_position() {
                        window.set_outer_position(PhysicalPosition::new(at.x, y));
                    }
                }
                DropAction::Show => {
                    window.set_minimized(false);
                    window.set_visible(true);
                }
                DropAction::Hide => window.set_visible(false),
                DropAction::Foreground => window.focus_window(),
            }
        }
        self.drop_state.set(self.drop_down.is_dropped());
        if !actions.is_empty() {
            self.refresh_window_metrics(window);
        }
    }

    /// Lets [`ResizeState`] go false once the sizes stop coming, to run every time round the host
    /// loop. Returns when to look again, `None` when the window is not resizing.
    pub fn settle_resizing(&mut self) -> Option<Instant> {
        let (resizing, due) = self.resize.poll(Instant::now());
        self.resize_state.set(resizing);
        due
    }

    /// A step of the drop down's slide, to run every time round the host loop. Returns when the
    /// next step is due, `None` when no slide is going.
    pub fn step_drop_down(&mut self, window: &Window) -> Option<Instant> {
        if !self.drop_down.is_sliding() {
            return None;
        }
        let now = Instant::now();
        let actions = self.drop_down.step(now);
        self.run_drop_actions(window, &actions);
        self.drop_down.next_step(now)
    }

    /// Polls pending async clipboard/dialog/appearance tasks and returns accumulated [`DesktopEvent`]s.
    pub fn poll_async(&mut self) -> Vec<DesktopEvent> {
        if let Some(prefs) = self.ui_bridge.poll_appearance() {
            self.backdrop.set_appearance(prefs);
            self.events.push_back(DesktopEvent::ThemeChanged {
                is_dark: prefs.is_dark,
                preferences: prefs,
            });
        }

        for action in PlatformNotifications::take_actions() {
            self.events
                .push_back(DesktopEvent::NotificationAction(action));
        }

        let mut remaining_text = Vec::new();
        for slot in self.pending_clipboard_text.drain(..) {
            if let Some(res) = slot.take() {
                self.events
                    .push_back(DesktopEvent::ClipboardText(res.map_err(|e| e.to_string())));
            } else {
                remaining_text.push(slot);
            }
        }
        self.pending_clipboard_text = remaining_text;

        let mut remaining_png = Vec::new();
        for slot in self.pending_clipboard_png.drain(..) {
            if let Some(res) = slot.take() {
                self.events
                    .push_back(DesktopEvent::ClipboardPng(res.map_err(|e| e.to_string())));
            } else {
                remaining_png.push(slot);
            }
        }
        self.pending_clipboard_png = remaining_png;

        let mut remaining_dialogs = Vec::new();
        for slot in self.pending_dialogs.drain(..) {
            if let Some(outcome) = slot.take() {
                self.events.push_back(DesktopEvent::DialogResolved(outcome));
            } else {
                remaining_dialogs.push(slot);
            }
        }
        self.pending_dialogs = remaining_dialogs;

        self.events.drain(..).collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wake_callback(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.wake
            .clone()
            .map(|wake| -> Arc<dyn Fn() + Send + Sync> { Arc::new(move || wake.wake()) })
    }

    /// A browser's event-loop proxy is not `Send`, which the completion callbacks of the
    /// clipboard and dialogs require. Its promises finish on the one thread there is, so the
    /// callback carries nothing and finds the handle in a thread-local kept here.
    #[cfg(target_arch = "wasm32")]
    fn wake_callback(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        thread_local! {
            static WEB_WAKE: std::cell::RefCell<Option<WakeHandle>> =
                const { std::cell::RefCell::new(None) };
        }
        let wake = self.wake.clone()?;
        WEB_WAKE.with(|slot| *slot.borrow_mut() = Some(wake));
        Some(Arc::new(|| {
            WEB_WAKE.with(|slot| {
                if let Some(wake) = slot.borrow().as_ref() {
                    wake.wake();
                }
            });
        }))
    }
}

/// Current resident working set of this process in bytes, sampled on demand.
/// Includes shared resident pages. Returns None if the OS cannot report it.
/// Query at a diagnostic refresh cadence, outside the rendering loop.
pub fn resident_bytes() -> Option<u64> {
    #[cfg(windows)]
    {
        windows::System::Diagnostics::ProcessDiagnosticInfo::GetForCurrentProcess()
            .ok()?
            .MemoryUsage()
            .ok()?
            .GetReport()
            .ok()?
            .WorkingSetSizeInBytes()
            .ok()
            .filter(|bytes| *bytes > 0)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        parse_resident_bytes(&std::fs::read_to_string("/proc/self/status").ok()?)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    {
        None
    }
}

#[cfg(any(test, target_os = "linux", target_os = "android"))]
fn parse_resident_bytes(status: &str) -> Option<u64> {
    let mut fields = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_ascii_whitespace();
    let kb = fields.next()?.parse::<u64>().ok()?;
    if fields.next() != Some("kB") || fields.next().is_some() || kb == 0 {
        return None;
    }
    kb.checked_mul(1024)
}

#[cfg(test)]
mod process_memory_tests {
    use super::*;
    #[test]
    fn resident_bytes_reads_only_current_rss_and_checks_units() {
        assert_eq!(
            parse_resident_bytes("VmHWM: 777 kB\nVmRSS:\t 123 kB\nVmSwap: 999 kB"),
            Some(123 * 1024)
        );
        for bad in [
            "VmRSS: 1 MB",
            "VmRSS: 18446744073709551615 kB",
            "VmHWM: 1 kB",
            "VmRSS: 0 kB",
        ] {
            assert_eq!(parse_resident_bytes(bad), None);
        }
    }
    #[test]
    fn resident_bytes_native_snapshot() {
        #[cfg(any(windows, target_os = "linux"))]
        assert!(resident_bytes().is_some_and(|n| n > 0));
        #[cfg(target_arch = "wasm32")]
        assert_eq!(resident_bytes(), None);
    }
}
