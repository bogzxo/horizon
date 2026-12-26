//! Host-side desktop command queue, capability flags, UI action dispatch, and
//! integration with `horizon_ui::platform` appearance and dialog services.

use crate::WakeHandle;
use crate::core::Color;
use crate::ui::Ui;
use crate::ui::file_browser::FileDialogRequest;
use crate::ui::platform::{
    AppearancePreferences, ConfirmAlertRequest, DialogWakeCallback, InjectableAppearance,
    PendingDialogSlot, PlatformAppearance, PlatformDialogOutcome, PlatformDialogs,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use winit::window::{Theme, WindowButtons, WindowLevel};

use super::attention::{
    AttentionProgress, LaunchItem, NotificationAction, NotificationRequest, PlatformAttention,
    PlatformNotifications,
};
use super::backdrop::{BackdropKind, BackdropStatus, FrameAppearance};
use super::bounds::{WindowBounds, WindowTileKind};
use super::clipboard::{ClipboardCapabilities, RgbaImageData};
use super::display::{
    DisplayColorInfo, DisplaySettings, DisplayTimingInfo, FullscreenMode, MonitorInfo,
};
use super::dropdown::DropRequest;
use super::error::PlatformError;
use super::icon::{WindowIconSource, window_icon_support};
use super::storage::PlatformStorage;

/// Feature flags describing what the active desktop/browser host supports
/// (mirrors C# `Horizon.Platform.PlatformFeatures`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopCapabilities {
    pub window: bool,
    pub window_frame: bool,
    pub window_positioning: bool,
    pub display_settings: bool,
    pub exclusive_fullscreen: bool,
    pub borderless_fullscreen: bool,
    pub pointer_capture: bool,
    pub text_clipboard: bool,
    pub image_clipboard: bool,
    pub file_clipboard: bool,
    pub file_system: bool,
    pub native_dialogs: bool,
    pub system_appearance: bool,
    pub system_backdrop: bool,
    pub frame_appearance: bool,
    pub secondary_windows: bool,
    pub gamepads: bool,
    /// A window icon shows here (not macOS, not a Wayland session, not a browser).
    pub window_icon: bool,
    /// The window can be kept from shrinking below a size.
    pub min_window_size: bool,
    /// A window can ask for attention (taskbar flash, Dock bounce).
    pub window_attention: bool,
    /// A registered provider can show a badge on the program's icon.
    pub icon_badge: bool,
    /// A registered provider can show progress on the program's button.
    pub taskbar_progress: bool,
    /// A registered provider can set jump-list style launch items.
    pub launch_items: bool,
    /// A registered provider can post native notifications here.
    pub notifications: bool,
    /// Saves outlive the program (files on disk, browser local storage; not the memory fallback).
    pub persistent_storage: bool,
    /// The application's own quit can be told from a window close (see [`super::AppQuitTracker`]).
    pub app_quit_tracking: bool,
    /// A key can be heard whatever window is in front (a registered [`super::HotKeyBackend`]).
    pub hot_keys: bool,
    /// The window can slide down from the top of the screen and back up (see [`super::DropDown`]).
    pub drop_down: bool,
}

impl DesktopCapabilities {
    /// Detects capabilities honestly from the target OS, clipboard backend, and `PlatformDialogs` / `PlatformAppearance`.
    #[must_use]
    pub fn detect(
        clipboard: ClipboardCapabilities,
        custom_frame: bool,
        secondary_windows: bool,
    ) -> Self {
        let is_wasm = cfg!(target_arch = "wasm32");
        let is_windows = cfg!(target_os = "windows");
        let is_macos = cfg!(target_os = "macos");
        let is_wayland_like = cfg!(all(unix, not(target_os = "macos")));
        let attention = PlatformAttention::capabilities();
        Self {
            window: !is_wasm,
            window_frame: !is_wasm && custom_frame,
            window_positioning: !is_wasm && !is_wayland_like,
            display_settings: !is_wasm,
            exclusive_fullscreen: !is_wasm,
            borderless_fullscreen: true,
            pointer_capture: true,
            text_clipboard: clipboard.text_read || clipboard.text_write,
            image_clipboard: clipboard.image_read || clipboard.image_write,
            file_clipboard: clipboard.files_read || clipboard.files_write,
            file_system: !is_wasm,
            native_dialogs: PlatformDialogs::is_supported(),
            system_appearance: PlatformAppearance::is_supported(),
            system_backdrop: is_windows || is_macos,
            frame_appearance: is_windows || is_macos,
            secondary_windows,
            gamepads: cfg!(feature = "gamepad"),
            window_icon: window_icon_support().is_ok(),
            min_window_size: !is_wasm && !cfg!(any(target_os = "android", target_os = "ios")),
            window_attention: PlatformAttention::window_request_supported(),
            icon_badge: attention.badge,
            taskbar_progress: attention.progress,
            launch_items: attention.launch_items,
            notifications: PlatformNotifications::is_supported(),
            persistent_storage: PlatformStorage::current().capabilities().persistent,
            app_quit_tracking: !is_wasm,
            hot_keys: super::hotkey::PlatformHotKeys::is_supported(),
            drop_down: !is_wasm && !cfg!(any(target_os = "android", target_os = "ios")),
        }
    }
}

/// Urgency level for requesting user attention on a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserAttentionKind {
    Clear,
    Informational,
    Critical,
}

impl UserAttentionKind {
    #[must_use]
    pub const fn to_winit(self) -> Option<winit::window::UserAttentionType> {
        match self {
            Self::Clear => None,
            Self::Informational => Some(winit::window::UserAttentionType::Informational),
            Self::Critical => Some(winit::window::UserAttentionType::Critical),
        }
    }
}

/// Commands queued by scenes, UI widgets, or background tasks for execution on the host window thread.
#[derive(Clone, Debug)]
pub enum DesktopCommand {
    SetTitle(String),
    ApplyDisplay(DisplaySettings),
    SetFullscreen(FullscreenMode),
    SetMaximized(bool),
    ToggleMaximized,
    SetMinimized(bool),
    SetVisible(bool),
    BringToFront,
    RequestUserAttention(UserAttentionKind),
    SetBounds(WindowBounds),
    TileWindow(WindowTileKind),
    SetWindowLevel(WindowLevel),
    SetDecorations(bool),
    SetResizable(bool),
    SetEnabledButtons(WindowButtons),
    SetFrameAppearance(FrameAppearance),
    RequestBackdrop {
        kind: BackdropKind,
        pause: BackdropStatus,
    },
    SetAcrylicTint(Option<Color>),
    SetCleanAcrylic(bool),
    SetPreferSdrBackdrop(bool),
    SetBackdropFocusFromApp(bool),
    SetDocumentEdited(bool),
    SetRepresentedFile(Option<PathBuf>),
    CopyText(String),
    CopyHtml { html: String, text: String },
    CopyPng(Vec<u8>),
    CopyImage(RgbaImageData),
    CopyFiles(Vec<PathBuf>),
    RequestClipboardText,
    RequestClipboardPng,
    RequestClipboardFiles,
    OpenFileDialog(FileDialogRequest),
    ConfirmAlert(ConfirmAlertRequest),
    SyncSystemAppearance,
    SetThemeOverride(Option<Theme>),
    /// `None` goes back to the system's icon.
    SetWindowIcon(Option<WindowIconSource>),
    /// The smallest size the window can be given, in logical pixels; `None` lifts the limit.
    SetMinWindowSize(Option<[u32; 2]>),
    SetBadge(Option<String>),
    SetProgress {
        state: AttentionProgress,
        fraction: f64,
    },
    SetLaunchItems(Vec<LaunchItem>),
    PostNotification(NotificationRequest),
    ClearNotification(String),
    RequestNotificationPermission,
    /// Saves the window's normal bounds through [`DesktopConfig::persist_bounds`](super::DesktopConfig).
    SaveBounds,
    /// Takes the saved bounds away.
    ClearSavedBounds,
    /// Slides the window down from the top of the screen, or back up out of sight.
    Drop(DropRequest),
}

/// Thread-safe command queue allowing scenes or UI handlers to dispatch desktop host commands
/// without holding `&Window` or `&ActiveEventLoop`.
#[derive(Clone, Default)]
pub struct DesktopCommandQueue {
    commands: Arc<Mutex<VecDeque<DesktopCommand>>>,
    wake: Option<WakeHandle>,
}

impl DesktopCommandQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_wake(wake: WakeHandle) -> Self {
        Self {
            commands: Arc::new(Mutex::new(VecDeque::new())),
            wake: Some(wake),
        }
    }

    pub fn push(&self, cmd: DesktopCommand) {
        if let Ok(mut queue) = self.commands.lock() {
            queue.push_back(cmd);
        }
        if let Some(wake) = &self.wake {
            wake.nudge();
        }
    }

    pub fn drain(&self) -> Vec<DesktopCommand> {
        self.commands
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn set_title(&self, title: impl Into<String>) {
        self.push(DesktopCommand::SetTitle(title.into()));
    }

    pub fn apply_display(&self, settings: DisplaySettings) {
        self.push(DesktopCommand::ApplyDisplay(settings));
    }

    pub fn set_fullscreen(&self, mode: FullscreenMode) {
        self.push(DesktopCommand::SetFullscreen(mode));
    }

    pub fn set_maximized(&self, maximized: bool) {
        self.push(DesktopCommand::SetMaximized(maximized));
    }

    pub fn toggle_maximized(&self) {
        self.push(DesktopCommand::ToggleMaximized);
    }

    pub fn set_minimized(&self, minimized: bool) {
        self.push(DesktopCommand::SetMinimized(minimized));
    }

    pub fn set_visible(&self, visible: bool) {
        self.push(DesktopCommand::SetVisible(visible));
    }

    pub fn bring_to_front(&self) {
        self.push(DesktopCommand::BringToFront);
    }

    pub fn request_attention(&self, kind: UserAttentionKind) {
        self.push(DesktopCommand::RequestUserAttention(kind));
    }

    pub fn set_bounds(&self, bounds: WindowBounds) {
        self.push(DesktopCommand::SetBounds(bounds));
    }

    pub fn tile_window(&self, kind: WindowTileKind) {
        self.push(DesktopCommand::TileWindow(kind));
    }

    pub fn set_window_level(&self, level: WindowLevel) {
        self.push(DesktopCommand::SetWindowLevel(level));
    }

    pub fn set_decorations(&self, decorations: bool) {
        self.push(DesktopCommand::SetDecorations(decorations));
    }

    pub fn set_resizable(&self, resizable: bool) {
        self.push(DesktopCommand::SetResizable(resizable));
    }

    pub fn set_enabled_buttons(&self, buttons: WindowButtons) {
        self.push(DesktopCommand::SetEnabledButtons(buttons));
    }

    pub fn set_frame_appearance(&self, appearance: FrameAppearance) {
        self.push(DesktopCommand::SetFrameAppearance(appearance));
    }

    pub fn request_backdrop(&self, kind: BackdropKind) {
        self.push(DesktopCommand::RequestBackdrop {
            kind,
            pause: BackdropStatus::Off,
        });
    }

    pub fn request_backdrop_with_pause(&self, kind: BackdropKind, pause: BackdropStatus) {
        self.push(DesktopCommand::RequestBackdrop { kind, pause });
    }

    pub fn set_acrylic_tint(&self, tint: Option<Color>) {
        self.push(DesktopCommand::SetAcrylicTint(tint));
    }

    pub fn set_clean_acrylic(&self, clean: bool) {
        self.push(DesktopCommand::SetCleanAcrylic(clean));
    }

    pub fn set_prefer_sdr_backdrop(&self, prefer_sdr: bool) {
        self.push(DesktopCommand::SetPreferSdrBackdrop(prefer_sdr));
    }

    pub fn set_backdrop_focus_from_app(&self, from_app: bool) {
        self.push(DesktopCommand::SetBackdropFocusFromApp(from_app));
    }

    pub fn set_document_edited(&self, edited: bool) {
        self.push(DesktopCommand::SetDocumentEdited(edited));
    }

    pub fn set_represented_file(&self, path: Option<PathBuf>) {
        self.push(DesktopCommand::SetRepresentedFile(path));
    }

    pub fn copy_text(&self, text: impl Into<String>) {
        self.push(DesktopCommand::CopyText(text.into()));
    }

    /// Copies a text with its form. A program that takes no HTML gets the bare text.
    pub fn copy_html(&self, html: impl Into<String>, text: impl Into<String>) {
        self.push(DesktopCommand::CopyHtml { html: html.into(), text: text.into() });
    }

    pub fn copy_png(&self, png: Vec<u8>) {
        self.push(DesktopCommand::CopyPng(png));
    }

    pub fn copy_image(&self, image: RgbaImageData) {
        self.push(DesktopCommand::CopyImage(image));
    }

    pub fn copy_files(&self, paths: Vec<PathBuf>) {
        self.push(DesktopCommand::CopyFiles(paths));
    }

    pub fn request_clipboard_text(&self) {
        self.push(DesktopCommand::RequestClipboardText);
    }

    pub fn request_clipboard_png(&self) {
        self.push(DesktopCommand::RequestClipboardPng);
    }

    pub fn request_clipboard_files(&self) {
        self.push(DesktopCommand::RequestClipboardFiles);
    }

    pub fn open_file_dialog(&self, request: FileDialogRequest) {
        self.push(DesktopCommand::OpenFileDialog(request));
    }

    pub fn confirm_alert(&self, request: ConfirmAlertRequest) {
        self.push(DesktopCommand::ConfirmAlert(request));
    }

    pub fn sync_system_appearance(&self) {
        self.push(DesktopCommand::SyncSystemAppearance);
    }

    pub fn set_theme_override(&self, theme: Option<Theme>) {
        self.push(DesktopCommand::SetThemeOverride(theme));
    }

    pub fn set_window_icon(&self, icon: Option<WindowIconSource>) {
        self.push(DesktopCommand::SetWindowIcon(icon));
    }

    pub fn set_min_window_size(&self, size: Option<[u32; 2]>) {
        self.push(DesktopCommand::SetMinWindowSize(size));
    }

    pub fn set_badge(&self, label: Option<String>) {
        self.push(DesktopCommand::SetBadge(label));
    }

    pub fn set_progress(&self, state: AttentionProgress, fraction: f64) {
        self.push(DesktopCommand::SetProgress { state, fraction });
    }

    pub fn set_launch_items(&self, items: Vec<LaunchItem>) {
        self.push(DesktopCommand::SetLaunchItems(items));
    }

    pub fn post_notification(&self, request: NotificationRequest) {
        self.push(DesktopCommand::PostNotification(request));
    }

    pub fn clear_notification(&self, id: impl Into<String>) {
        self.push(DesktopCommand::ClearNotification(id.into()));
    }

    pub fn request_notification_permission(&self) {
        self.push(DesktopCommand::RequestNotificationPermission);
    }

    pub fn save_bounds(&self) {
        self.push(DesktopCommand::SaveBounds);
    }

    pub fn clear_saved_bounds(&self) {
        self.push(DesktopCommand::ClearSavedBounds);
    }

    /// The window slid down from the top of the screen it is on, as wide as that and `share` of
    /// it high, shown and in front, or back up out of sight and hidden, in `seconds` (0 at once).
    pub fn drop_down(&self, down: bool, share: f32, seconds: f32) {
        self.push(DesktopCommand::Drop(DropRequest {
            down,
            share,
            seconds,
        }));
    }
}

/// Notifications produced by [`super::DesktopServices`] as window, display, clipboard,
/// appearance, or dialog operations complete.
#[derive(Clone, Debug, PartialEq)]
pub enum DesktopEvent {
    DisplayTimingChanged(DisplayTimingInfo),
    DisplayColorChanged(DisplayColorInfo),
    MonitorsChanged(Vec<MonitorInfo>),
    BoundsChanged(WindowBounds),
    BackdropChanged(BackdropStatus),
    ThemeChanged {
        is_dark: bool,
        preferences: AppearancePreferences,
    },
    ClipboardText(Result<String, String>),
    ClipboardPng(Result<Vec<u8>, String>),
    ClipboardFiles(Result<Vec<PathBuf>, String>),
    DialogResolved(PlatformDialogOutcome),
    /// A notification or one of its buttons was clicked.
    NotificationAction(NotificationAction),
    /// A queued command could not be done, with why. Platforms that lack the feature say
    /// [`PlatformError::Unsupported`].
    OperationFailed {
        operation: &'static str,
        error: PlatformError,
    },
}

/// Coordinates `horizon_ui::platform` appearance and dialog services with a desktop host.
#[derive(Clone, Debug, Default)]
pub struct DesktopUiBridge {
    winit_fallback_appearance: Option<Arc<InjectableAppearance>>,
}

impl DesktopUiBridge {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opts into live OS/browser appearance tracking using `horizon_ui::platform::PlatformAppearance`.
    pub fn register_system_appearance(&mut self) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        PlatformAppearance::register_system();
        #[cfg(target_arch = "wasm32")]
        PlatformAppearance::register_web();
        #[cfg(any(target_os = "android", target_os = "ios"))]
        self.register_window_theme_appearance(PlatformAppearance::preferences().is_dark);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            self.winit_fallback_appearance = None;
        }
    }

    /// Registers a `winit`-driven [`InjectableAppearance`] provider for hosts that prefer
    /// window theme events without spawning `mundy`'s background observer.
    pub fn register_window_theme_appearance(&mut self, initial_dark: bool) {
        let mut initial = AppearancePreferences::light_default();
        initial.is_dark = initial_dark;
        let provider = InjectableAppearance::shared(initial);
        PlatformAppearance::register(provider.clone());
        self.winit_fallback_appearance = Some(provider);
    }

    /// Opts into native/browser OS dialogs using `horizon_ui::platform::PlatformDialogs`.
    pub fn register_system_dialogs(&self) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        PlatformDialogs::register_native();
        #[cfg(target_arch = "wasm32")]
        PlatformDialogs::register_web();
    }

    /// Forwards `WindowEvent::ThemeChanged` into `PlatformAppearance` and `MotionPolicy`.
    pub fn on_theme_changed(&self, theme: Theme) -> AppearancePreferences {
        let is_dark = theme == Theme::Dark;
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        if let Some(provider) = &self.winit_fallback_appearance {
            crate::ui::platform::sync_window_dark_mode(provider, is_dark);
        } else {
            PlatformAppearance::poll();
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if let Some(provider) = &self.winit_fallback_appearance {
            if provider.set_dark(is_dark) {
                PlatformAppearance::notify_changed();
            }
        } else {
            PlatformAppearance::poll();
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = is_dark;
            PlatformAppearance::poll();
        }
        let prefs = PlatformAppearance::preferences();
        prefs.sync_motion_policy();
        prefs
    }

    /// Polls `PlatformAppearance` and returns `Some(preferences)` when anything changed.
    pub fn poll_appearance(&self) -> Option<AppearancePreferences> {
        if PlatformAppearance::poll() {
            let prefs = PlatformAppearance::preferences();
            prefs.sync_motion_policy();
            Some(prefs)
        } else {
            None
        }
    }

    /// Applies current `PlatformAppearance` directly to a `horizon_ui::Ui`.
    pub fn apply_appearance_to_ui(&self, ui: &mut Ui) {
        PlatformAppearance::apply_to_ui(ui);
    }

    /// Spawns a non-blocking OS/browser file dialog using `PlatformDialogs`.
    #[must_use]
    pub fn spawn_file_dialog(
        &self,
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> Option<PendingDialogSlot> {
        PlatformDialogs::spawn_request(req, wake)
    }

    /// Spawns a non-blocking OS/browser confirmation alert using `PlatformDialogs`.
    #[must_use]
    pub fn spawn_confirm_alert(
        &self,
        req: &ConfirmAlertRequest,
        wake: Option<DialogWakeCallback>,
    ) -> Option<PendingDialogSlot> {
        PlatformDialogs::spawn_alert(req, wake)
    }
}

/// Dispatches extended UI window actions through [`DesktopCommandQueue`].
///
/// Leaves `"window.drag"` and `"window.close"` to `SceneContext::apply_window_action`.
pub fn apply_ui_desktop_action(queue: &DesktopCommandQueue, action: &crate::ui::Action) -> bool {
    match action {
        crate::ui::Action::Custom(name) => apply_desktop_action_name(queue, name),
        _ => false,
    }
}

/// Dispatches named desktop window actions (`"window.tile.*"`, `"window.fullscreen"`,
/// `"window.always-on-top"`, `"window.bring-to-front"`, etc.) into [`DesktopCommandQueue`].
pub fn apply_desktop_action_name(queue: &DesktopCommandQueue, name: &str) -> bool {
    match name {
        "window.minimize" => queue.set_minimized(true),
        "window.maximize" => queue.set_maximized(true),
        "window.restore" => queue.set_maximized(false),
        "window.toggle-maximize" => queue.toggle_maximized(),
        "window.bring-to-front" => queue.bring_to_front(),
        "window.show" => queue.set_visible(true),
        "window.hide" => queue.set_visible(false),
        "window.fullscreen" => queue.set_fullscreen(FullscreenMode::Borderless(Default::default())),
        "window.windowed" => queue.set_fullscreen(FullscreenMode::Windowed),
        "window.always-on-top" => queue.set_window_level(WindowLevel::AlwaysOnTop),
        "window.normal-level" => queue.set_window_level(WindowLevel::Normal),
        "window.tile.left" => queue.tile_window(WindowTileKind::LeftHalf),
        "window.tile.right" => queue.tile_window(WindowTileKind::RightHalf),
        "window.tile.top" => queue.tile_window(WindowTileKind::TopHalf),
        "window.tile.bottom" => queue.tile_window(WindowTileKind::BottomHalf),
        "window.tile.center" => queue.tile_window(WindowTileKind::CenterStage),
        "window.tile.fill" => queue.tile_window(WindowTileKind::Fill),
        _ => return false,
    }
    true
}
