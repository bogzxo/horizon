use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::Event;

use crate::dialogs::{Dialog, DialogOutcome, FileBrowseMode, FileFilter, MemoryFileSystem};
use crate::file_browser::{FileDialogRequest, UIFileBrowser, UIFileDialogOutcome};
use crate::{Cursor, EventCtx, Paint, Widget};

/// Request parameters for native or portable confirmation alerts (mirrors C# `IPlatformDialogs.ConfirmAlert`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmAlertRequest {
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
    pub critical: bool,
}

impl ConfirmAlertRequest {
    #[must_use]
    pub fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            confirm_label: "OK".to_owned(),
            cancel_label: "Cancel".to_owned(),
            critical: false,
        }
    }

    #[must_use]
    pub fn with_labels(
        mut self,
        confirm_label: impl Into<String>,
        cancel_label: impl Into<String>,
    ) -> Self {
        self.confirm_label = confirm_label.into();
        self.cancel_label = cancel_label.into();
        self
    }

    #[must_use]
    pub fn critical(mut self, critical: bool) -> Self {
        self.critical = critical;
        self
    }
}

/// Pure filter normalization utilities matching C# `PlatformDialogFilters`.
pub struct PlatformDialogFilters;

impl PlatformDialogFilters {
    /// Extracts normalized lowercase file extensions without leading `*.` or `.`.
    /// Returns an empty list if any pattern is a catch-all wildcard (`*`, `*.*`, `.*`)
    /// or `filters` is empty.
    #[must_use]
    pub fn extensions_of(filters: &[FileFilter]) -> Vec<String> {
        let mut extensions = Vec::new();
        let mut seen = BTreeSet::new();
        for filter in filters {
            for raw_pattern in &filter.patterns {
                for token in raw_pattern.split([';', ',', ' ']) {
                    let token = token.trim();
                    if token.is_empty() {
                        continue;
                    }
                    if matches!(token, "*" | "*.*" | ".*") {
                        return Vec::new();
                    }
                    let ext = token.trim_start_matches('*').trim_start_matches('.');
                    if ext.is_empty() || ext.contains('*') || ext.contains('?') {
                        continue;
                    }
                    let lower = ext.to_ascii_lowercase();
                    if seen.insert(lower.clone()) {
                        extensions.push(lower);
                    }
                }
            }
        }
        extensions
    }

    /// Returns `(filter_name, normalized_extensions)` groups for native/wasm `rfd` file dialogs.
    /// Entries matching all files are omitted.
    #[must_use]
    pub fn filter_groups(filters: &[FileFilter]) -> Vec<(String, Vec<String>)> {
        filters
            .iter()
            .filter_map(|filter| {
                let exts = Self::extensions_of(std::slice::from_ref(filter));
                if exts.is_empty() {
                    None
                } else {
                    Some((filter.name.clone(), exts))
                }
            })
            .collect()
    }

    /// Formats filters into a browser `<input type="file" accept="...">` value.
    #[must_use]
    pub fn html_accept(filters: &[FileFilter]) -> String {
        Self::extensions_of(filters)
            .into_iter()
            .map(|ext| format!(".{ext}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Optional byte payload paired with a picked file path or browser filename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedFileData {
    pub path_or_name: String,
    pub bytes: Option<Vec<u8>>,
}

/// Terminal outcome emitted by [`PlatformDialogStateMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformDialogOutcome {
    File(UIFileDialogOutcome),
    FilesWithData(Vec<PickedFileData>),
    Alert(bool),
    Cancelled,
    /// The system has nothing that could show the dialog.
    Unavailable,
}

/// Shared non-blocking completion slot written by native worker threads or async browser tasks.
#[derive(Clone, Debug, Default)]
pub struct PendingDialogSlot {
    outcome: Arc<Mutex<Option<PlatformDialogOutcome>>>,
}

impl PendingDialogSlot {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn resolved(outcome: PlatformDialogOutcome) -> Self {
        Self {
            outcome: Arc::new(Mutex::new(Some(outcome))),
        }
    }

    pub fn resolve(&self, outcome: PlatformDialogOutcome) {
        *self.outcome.lock().expect("pending dialog lock poisoned") = Some(outcome);
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.outcome
            .lock()
            .expect("pending dialog lock poisoned")
            .is_some()
    }

    #[must_use]
    pub fn peek(&self) -> Option<PlatformDialogOutcome> {
        self.outcome
            .lock()
            .expect("pending dialog lock poisoned")
            .clone()
    }

    pub fn take(&self) -> Option<PlatformDialogOutcome> {
        self.outcome
            .lock()
            .expect("pending dialog lock poisoned")
            .take()
    }
}

/// Answer to a "save changes?" question asked before something with unsaved edits closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaveChoice {
    Save,
    Discard,
    /// Keep it open. A dismissed dialog answers this, so `Escape` never loses work.
    #[default]
    Cancel,
}

/// Optional callback invoked when a background native/browser dialog finishes.
pub type DialogWakeCallback = Arc<dyn Fn() + Send + Sync>;

/// Platform dialog backend trait (mirrors C# `IPlatformDialogs`).
///
/// Providers implementing real blocking OS dialogs (`NativeDialogs`) override `spawn_request` /
/// `spawn_alert` so UI callers never block the GUI thread.
pub trait PlatformDialogProvider: Send + Sync {
    fn is_supported(&self) -> bool {
        true
    }

    fn open_file(&self, req: &FileDialogRequest) -> Option<String>;

    fn open_files(&self, req: &FileDialogRequest) -> Option<Vec<String>> {
        self.open_file(req).map(|path| vec![path])
    }

    fn open_folder(&self, req: &FileDialogRequest) -> Option<String>;

    fn save_file(&self, req: &FileDialogRequest) -> Option<String>;

    fn confirm_alert(&self, _req: &ConfirmAlertRequest) -> bool {
        false
    }

    /// Says what went wrong and waits until it was read.
    fn show_error(&self, _title: &str, _message: &str) {}

    /// Asks whether to save before closing. A provider with only two answers never discards.
    fn ask_save_changes(&self, title: &str, message: &str) -> SaveChoice {
        if self.confirm_alert(&ConfirmAlertRequest::new(title, message)) {
            SaveChoice::Save
        } else {
            SaveChoice::Cancel
        }
    }

    /// Launches a file/folder/save dialog into a non-blocking [`PendingDialogSlot`] feeding the UI state machine.
    fn spawn_request(
        &self,
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let outcome = execute_dialog_request(self, req);
        if let Some(wake_fn) = wake {
            wake_fn();
        }
        PendingDialogSlot::resolved(PlatformDialogOutcome::File(outcome))
    }

    /// Whether the window goes on being drawn while [`Self::open_file`] and the others wait for their answer. Windows and
    /// macOS see to that themselves. Where nobody does, [`PlatformDialogs::begin_request`] shows the dialog beside the window.
    fn keeps_window_alive(&self) -> bool {
        true
    }

    /// Launches a confirmation alert into a non-blocking [`PendingDialogSlot`].
    fn spawn_alert(
        &self,
        req: &ConfirmAlertRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let confirmed = self.confirm_alert(req);
        if let Some(wake_fn) = wake {
            wake_fn();
        }
        PendingDialogSlot::resolved(PlatformDialogOutcome::Alert(confirmed))
    }
}

/// Executes a [`FileDialogRequest`] against a synchronous [`PlatformDialogProvider`].
#[must_use]
pub fn execute_dialog_request<P: PlatformDialogProvider + ?Sized>(
    provider: &P,
    req: &FileDialogRequest,
) -> UIFileDialogOutcome {
    match req.mode {
        FileBrowseMode::Open if req.allow_multiple => match provider.open_files(req) {
            Some(paths) if paths.len() > 1 => UIFileDialogOutcome::PickedMany(paths),
            Some(mut paths) => match paths.pop() {
                Some(path) => UIFileDialogOutcome::Picked(path),
                None => UIFileDialogOutcome::Cancelled,
            },
            None => UIFileDialogOutcome::Cancelled,
        },
        FileBrowseMode::Open => match provider.open_file(req) {
            Some(path) => UIFileDialogOutcome::Picked(path),
            None => UIFileDialogOutcome::Cancelled,
        },
        FileBrowseMode::Save => match provider.save_file(req) {
            Some(path) => UIFileDialogOutcome::Picked(path),
            None => UIFileDialogOutcome::Cancelled,
        },
        FileBrowseMode::Folder => match provider.open_folder(req) {
            Some(path) => UIFileDialogOutcome::Picked(path),
            None => UIFileDialogOutcome::Cancelled,
        },
    }
}

/// Scriptable headless dialog provider for unsupported platforms or automated tests.
#[derive(Debug, Default)]
pub struct InjectableDialogs {
    state: Mutex<InjectableDialogState>,
}

#[derive(Debug, Default)]
struct InjectableDialogState {
    open_file_results: VecDeque<Option<String>>,
    open_files_results: VecDeque<Option<Vec<String>>>,
    open_folder_results: VecDeque<Option<String>>,
    save_file_results: VecDeque<Option<String>>,
    confirm_results: VecDeque<bool>,
    save_choices: VecDeque<SaveChoice>,
    recorded_files: Vec<FileDialogRequest>,
    recorded_alerts: Vec<ConfirmAlertRequest>,
}

impl InjectableDialogs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    pub fn push_open_file(&self, result: Option<String>) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .open_file_results
            .push_back(result);
    }

    pub fn push_open_files(&self, result: Option<Vec<String>>) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .open_files_results
            .push_back(result);
    }

    pub fn push_open_folder(&self, result: Option<String>) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .open_folder_results
            .push_back(result);
    }

    pub fn push_save_file(&self, result: Option<String>) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .save_file_results
            .push_back(result);
    }

    pub fn push_save_choice(&self, choice: SaveChoice) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .save_choices
            .push_back(choice);
    }

    pub fn push_confirm(&self, confirmed: bool) {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .confirm_results
            .push_back(confirmed);
    }

    #[must_use]
    pub fn recorded_file_requests(&self) -> Vec<FileDialogRequest> {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .recorded_files
            .clone()
    }

    #[must_use]
    pub fn recorded_alert_requests(&self) -> Vec<ConfirmAlertRequest> {
        self.state
            .lock()
            .expect("injectable dialogs lock poisoned")
            .recorded_alerts
            .clone()
    }
}

impl PlatformDialogProvider for InjectableDialogs {
    fn open_file(&self, req: &FileDialogRequest) -> Option<String> {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_files.push(req.clone());
        s.open_file_results.pop_front().flatten()
    }

    fn open_files(&self, req: &FileDialogRequest) -> Option<Vec<String>> {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_files.push(req.clone());
        if let Some(res) = s.open_files_results.pop_front() {
            return res;
        }
        s.open_file_results
            .pop_front()
            .flatten()
            .map(|single| vec![single])
    }

    fn open_folder(&self, req: &FileDialogRequest) -> Option<String> {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_files.push(req.clone());
        s.open_folder_results.pop_front().flatten()
    }

    fn save_file(&self, req: &FileDialogRequest) -> Option<String> {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_files.push(req.clone());
        s.save_file_results.pop_front().flatten()
    }

    fn confirm_alert(&self, req: &ConfirmAlertRequest) -> bool {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_alerts.push(req.clone());
        s.confirm_results.pop_front().unwrap_or(false)
    }

    fn ask_save_changes(&self, title: &str, message: &str) -> SaveChoice {
        let mut s = self.state.lock().expect("injectable dialogs lock poisoned");
        s.recorded_alerts
            .push(ConfirmAlertRequest::new(title, message));
        s.save_choices.pop_front().unwrap_or_default()
    }
}

static DIALOG_REGISTRY: LazyLock<Mutex<Option<Arc<dyn PlatformDialogProvider>>>> =
    LazyLock::new(|| Mutex::new(None));

/// RAII guard restoring the previous [`PlatformDialogs`] provider when dropped.
pub struct ScopedDialogs {
    previous: Option<Arc<dyn PlatformDialogProvider>>,
    restored: bool,
}

impl Drop for ScopedDialogs {
    fn drop(&mut self) {
        if !self.restored {
            self.restored = true;
            PlatformDialogs::register(self.previous.take());
        }
    }
}

std::thread_local! {
    /// What one thread answers with instead of the registered provider.
    static THREAD_DIALOGS: std::cell::RefCell<Option<Arc<dyn PlatformDialogProvider>>> =
        const { std::cell::RefCell::new(None) };
}

/// RAII guard restoring the thread's own provider when dropped, see
/// [`PlatformDialogs::use_on_this_thread`].
pub struct ThreadDialogs {
    previous: Option<Arc<dyn PlatformDialogProvider>>,
}

impl Drop for ThreadDialogs {
    fn drop(&mut self) {
        let previous = self.previous.take();
        THREAD_DIALOGS.with(|own| *own.borrow_mut() = previous);
    }
}

/// Global opt-in registry for native OS file dialogs and confirmation alerts (mirrors C# `PlatformDialogs`).
///
/// Unregistered (`is_supported() == false`) until a host explicitly registers a provider; performs
/// zero startup I/O. GUI threads should use [`PlatformDialogs::spawn_request`],
/// [`PlatformDialogs::spawn_alert`], or [`PlatformDialogStateMachine`] so dialogs never block rendering.
pub struct PlatformDialogs;

impl PlatformDialogs {
    #[must_use]
    pub fn is_supported() -> bool {
        DIALOG_REGISTRY
            .lock()
            .expect("dialog registry poisoned")
            .as_ref()
            .is_some_and(|p| p.is_supported())
    }

    pub fn register(provider: Option<Arc<dyn PlatformDialogProvider>>) {
        *DIALOG_REGISTRY.lock().expect("dialog registry poisoned") = provider;
    }

    pub fn reset() {
        Self::register(None);
    }

    #[must_use]
    pub fn use_scoped(provider: Option<Arc<dyn PlatformDialogProvider>>) -> ScopedDialogs {
        let mut guard = DIALOG_REGISTRY.lock().expect("dialog registry poisoned");
        let previous = guard.clone();
        *guard = provider;
        ScopedDialogs {
            previous,
            restored: false,
        }
    }

    /// Answers this thread's questions with `provider` and leaves every other thread's alone,
    /// for tests that run side by side.
    #[must_use]
    pub fn use_on_this_thread(provider: Arc<dyn PlatformDialogProvider>) -> ThreadDialogs {
        ThreadDialogs {
            previous: THREAD_DIALOGS.with(|own| own.borrow_mut().replace(provider)),
        }
    }

    #[must_use]
    pub fn active_provider() -> Option<Arc<dyn PlatformDialogProvider>> {
        THREAD_DIALOGS.with(|own| own.borrow().clone()).or_else(|| {
            DIALOG_REGISTRY
                .lock()
                .expect("dialog registry poisoned")
                .clone()
        })
    }

    #[must_use]
    pub fn open_file(req: &FileDialogRequest) -> Option<String> {
        Self::active_provider()?.open_file(req)
    }

    #[must_use]
    pub fn open_files(req: &FileDialogRequest) -> Option<Vec<String>> {
        Self::active_provider()?.open_files(req)
    }

    #[must_use]
    pub fn open_folder(req: &FileDialogRequest) -> Option<String> {
        Self::active_provider()?.open_folder(req)
    }

    #[must_use]
    pub fn save_file(req: &FileDialogRequest) -> Option<String> {
        Self::active_provider()?.save_file(req)
    }

    #[must_use]
    pub fn confirm_alert(req: &ConfirmAlertRequest) -> bool {
        Self::active_provider().is_some_and(|p| p.confirm_alert(req))
    }

    /// Says what went wrong in a window of the system and waits until it was read. Nothing without a provider.
    pub fn show_error(title: &str, message: &str) {
        if let Some(provider) = Self::active_provider() {
            provider.show_error(title, message);
        }
    }

    #[must_use]
    pub fn ask_save_changes(title: &str, message: &str) -> SaveChoice {
        Self::active_provider().map_or(SaveChoice::Cancel, |p| p.ask_save_changes(title, message))
    }

    #[must_use]
    pub fn execute(req: &FileDialogRequest) -> UIFileDialogOutcome {
        let Some(provider) = Self::active_provider() else {
            return UIFileDialogOutcome::Cancelled;
        };
        execute_dialog_request(provider.as_ref(), req)
    }

    /// Starts a non-blocking file/folder/save dialog via the active provider (`None` if unregistered).
    #[must_use]
    pub fn spawn_request(
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> Option<PendingDialogSlot> {
        let provider = Self::active_provider()?;
        if !provider.is_supported() {
            return None;
        }
        Some(provider.spawn_request(req, wake))
    }

    /// Shows a file, folder or save dialog without ever stopping the window. On Windows and macOS it waits here, and the
    /// answer is in the slot when this returns. On Linux it returns at once, the answer comes later, and `wake` is called
    /// then. `None` if no provider is registered.
    #[must_use]
    pub fn begin_request(
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> Option<PendingDialogSlot> {
        let provider = Self::active_provider()?;
        Some(if provider.keeps_window_alive() {
            PendingDialogSlot::resolved(match execute_dialog_request(provider.as_ref(), req) {
                UIFileDialogOutcome::Cancelled => PlatformDialogOutcome::Cancelled,
                picked => PlatformDialogOutcome::File(picked),
            })
        } else {
            provider.spawn_request(req, wake)
        })
    }

    /// Starts a non-blocking alert dialog via the active provider (`None` if unregistered).
    #[must_use]
    pub fn spawn_alert(
        req: &ConfirmAlertRequest,
        wake: Option<DialogWakeCallback>,
    ) -> Option<PendingDialogSlot> {
        let provider = Self::active_provider()?;
        if !provider.is_supported() {
            return None;
        }
        Some(provider.spawn_alert(req, wake))
    }

    /// Host opt-in for native desktop OS dialogs via `rfd`.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub fn register_native() {
        Self::register(Some(Arc::new(super::native::NativeDialogs)));
    }

    /// The window the native dialogs belong to from now on, so none of them ends up behind it. For the host, once
    /// its window is on the screen. The window isn't kept alive by this.
    #[cfg(windows)]
    pub fn set_owner<W>(window: Option<&Arc<W>>)
    where
        W: raw_window_handle::HasWindowHandle
            + raw_window_handle::HasDisplayHandle
            + Send
            + Sync
            + 'static,
    {
        super::native::set_owner(window.map(|window| {
            let window: std::sync::Weak<W> = Arc::downgrade(window);
            window as std::sync::Weak<dyn super::native::OwnerWindow>
        }));
    }

    /// Host opt-in for browser alerts/file integration via `web-sys` + `rfd`.
    #[cfg(target_arch = "wasm32")]
    pub fn register_web() {
        Self::register(Some(Arc::new(super::web::WebDialogs)));
    }
}

/// Portable in-engine UI modal fallback wired directly to [`UIFileBrowser`] and [`Dialog`]
/// for platforms without native dialogs or hosts opting for in-canvas UI modals.
pub enum PortableDialogModal {
    FileBrowser(Box<UIFileBrowser>),
    Alert(Dialog),
}

impl PortableDialogModal {
    #[must_use]
    pub fn from_file_request_memory(req: FileDialogRequest, fs: MemoryFileSystem) -> Self {
        Self::FileBrowser(Box::new(UIFileBrowser::in_memory(req, fs)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn from_file_request_native(req: FileDialogRequest, roots: Vec<String>) -> Self {
        Self::FileBrowser(Box::new(UIFileBrowser::native(req, roots)))
    }

    #[must_use]
    pub fn from_confirm_alert(req: &ConfirmAlertRequest) -> Self {
        let dialog = if req.critical {
            Dialog::danger_confirm(
                &req.title,
                &req.message,
                &req.confirm_label,
                &req.cancel_label,
            )
        } else {
            Dialog::confirm(
                &req.title,
                &req.message,
                &req.confirm_label,
                &req.cancel_label,
            )
        };
        Self::Alert(dialog)
    }

    pub fn take_file_outcome(&mut self) -> Option<UIFileDialogOutcome> {
        match self {
            Self::FileBrowser(browser) => browser.take_outcome(),
            Self::Alert(_) => None,
        }
    }

    pub fn take_alert_outcome(&self) -> Option<bool> {
        match self {
            Self::Alert(dialog) => dialog
                .outcome()
                .map(|out| matches!(out, DialogOutcome::Choice { index: 0, .. })),
            Self::FileBrowser(_) => None,
        }
    }
}

impl Widget for PortableDialogModal {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        match self {
            Self::FileBrowser(browser) => browser.measure(font, available),
            Self::Alert(dialog) => dialog.measure(font, available),
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        match self {
            Self::FileBrowser(browser) => browser.paint(ctx),
            Self::Alert(dialog) => dialog.paint(ctx),
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match self {
            Self::FileBrowser(browser) => browser.event(ctx, event),
            Self::Alert(dialog) => dialog.event(ctx, event),
        }
    }

    fn shortcut(&mut self, ctx: &mut EventCtx, event: &Event) {
        match self {
            Self::FileBrowser(browser) => browser.shortcut(ctx, event),
            Self::Alert(dialog) => dialog.shortcut(ctx, event),
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        match self {
            Self::FileBrowser(browser) => browser.cursor(bounds, point),
            Self::Alert(dialog) => dialog.cursor(bounds, point),
        }
    }

    fn focusable(&self) -> bool {
        match self {
            Self::FileBrowser(browser) => browser.focusable(),
            Self::Alert(dialog) => dialog.focusable(),
        }
    }

    fn accepts_text(&self) -> bool {
        match self {
            Self::FileBrowser(browser) => browser.accepts_text(),
            Self::Alert(dialog) => dialog.accepts_text(),
        }
    }

    fn wants_tab(&self) -> bool {
        match self {
            Self::FileBrowser(browser) => browser.wants_tab(),
            Self::Alert(dialog) => dialog.wants_tab(),
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        match self {
            Self::FileBrowser(browser) => browser.tick(ctx, dt),
            Self::Alert(dialog) => dialog.tick(ctx, dt),
        }
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        match self {
            Self::FileBrowser(browser) => browser.overlay_bounds(bounds, viewport),
            Self::Alert(dialog) => dialog.overlay_bounds(bounds, viewport),
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        match self {
            Self::FileBrowser(browser) => browser.paint_overlay(ctx),
            Self::Alert(dialog) => dialog.paint_overlay(ctx),
        }
    }
}

/// Non-blocking UI dialog state machine uniting opted-in native OS dialogs (`rfd`),
/// async wasm consent-based file picking, and in-canvas [`PortableDialogModal`] fallback.
pub enum DialogStatePhase {
    Idle,
    PendingSlot(PendingDialogSlot),
    #[cfg(target_arch = "wasm32")]
    PendingWebPicker(super::web::WebFilePickerSession),
    Modal(PortableDialogModal),
    Resolved(PlatformDialogOutcome),
}

/// Drives non-blocking dialog requests inside an immediate/retained UI frame loop without
/// blocking the GUI thread on either desktop or browser targets.
pub struct PlatformDialogStateMachine {
    phase: DialogStatePhase,
}

impl Default for PlatformDialogStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformDialogStateMachine {
    #[must_use]
    pub fn new() -> Self {
        Self {
            phase: DialogStatePhase::Idle,
        }
    }

    #[must_use]
    pub fn phase(&self) -> &DialogStatePhase {
        &self.phase
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        !matches!(self.phase, DialogStatePhase::Idle)
    }

    #[must_use]
    pub fn is_pending(&self) -> bool {
        match &self.phase {
            DialogStatePhase::PendingSlot(_) | DialogStatePhase::Modal(_) => true,
            #[cfg(target_arch = "wasm32")]
            DialogStatePhase::PendingWebPicker(_) => true,
            DialogStatePhase::Idle | DialogStatePhase::Resolved(_) => false,
        }
    }

    /// Starts a non-blocking file dialog fed by opted-in native provider, wasm picker, or memory fallback.
    pub fn start_file_with_memory(
        &mut self,
        req: FileDialogRequest,
        fs: MemoryFileSystem,
        wake: Option<DialogWakeCallback>,
    ) {
        #[cfg(target_arch = "wasm32")]
        {
            if PlatformDialogs::is_supported() && matches!(req.mode, FileBrowseMode::Open) {
                let session = super::web::WebDialogs::start_open_with_wake(&req, wake);
                self.phase = DialogStatePhase::PendingWebPicker(session);
                return;
            }
            let _ = &wake;
        }

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(slot) = PlatformDialogs::spawn_request(&req, wake) {
            self.phase = DialogStatePhase::PendingSlot(slot);
            return;
        }

        self.phase =
            DialogStatePhase::Modal(PortableDialogModal::from_file_request_memory(req, fs));
    }

    /// Starts a non-blocking file dialog using opted-in native OS dialogs or a native in-canvas fallback.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_file_with_roots(
        &mut self,
        req: FileDialogRequest,
        roots: Vec<String>,
        wake: Option<DialogWakeCallback>,
    ) {
        if let Some(slot) = PlatformDialogs::spawn_request(&req, wake) {
            self.phase = DialogStatePhase::PendingSlot(slot);
            return;
        }
        self.phase =
            DialogStatePhase::Modal(PortableDialogModal::from_file_request_native(req, roots));
    }

    /// Starts a non-blocking confirmation alert via opted-in native dialog or in-canvas [`Dialog`].
    pub fn start_confirm_alert(
        &mut self,
        req: ConfirmAlertRequest,
        wake: Option<DialogWakeCallback>,
    ) {
        if let Some(slot) = PlatformDialogs::spawn_alert(&req, wake) {
            self.phase = DialogStatePhase::PendingSlot(slot);
            return;
        }
        self.phase = DialogStatePhase::Modal(PortableDialogModal::from_confirm_alert(&req));
    }

    /// Polls any pending native/wasm/modal dialog and transitions to [`DialogStatePhase::Resolved`]
    /// while retaining the full outcome payload until consumed via [`Self::take_outcome`] or reset.
    pub fn poll(&mut self) -> Option<&PlatformDialogOutcome> {
        let resolved = match &mut self.phase {
            DialogStatePhase::PendingSlot(slot) => slot.take(),
            #[cfg(target_arch = "wasm32")]
            DialogStatePhase::PendingWebPicker(session) => {
                session.poll().map(|web_out| match web_out {
                    super::web::WebFilePickerOutcome::Picked(files) => {
                        let payload = files
                            .into_iter()
                            .map(|f| PickedFileData {
                                path_or_name: f.name,
                                bytes: Some(f.bytes),
                            })
                            .collect();
                        PlatformDialogOutcome::FilesWithData(payload)
                    }
                    super::web::WebFilePickerOutcome::Cancelled => PlatformDialogOutcome::Cancelled,
                })
            }
            DialogStatePhase::Modal(modal) => {
                if let Some(file_out) = modal.take_file_outcome() {
                    Some(match file_out {
                        UIFileDialogOutcome::Cancelled => PlatformDialogOutcome::Cancelled,
                        other => PlatformDialogOutcome::File(other),
                    })
                } else {
                    modal.take_alert_outcome().map(PlatformDialogOutcome::Alert)
                }
            }
            DialogStatePhase::Idle | DialogStatePhase::Resolved(_) => None,
        };

        if let Some(outcome) = resolved {
            self.phase = DialogStatePhase::Resolved(outcome);
        }

        self.outcome()
    }

    /// Cancels an active dialog session and retains [`PlatformDialogOutcome::Cancelled`].
    pub fn cancel(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let DialogStatePhase::PendingWebPicker(session) = &mut self.phase {
            session.cancel();
        }
        if !matches!(self.phase, DialogStatePhase::Idle) {
            self.phase = DialogStatePhase::Resolved(PlatformDialogOutcome::Cancelled);
        }
    }

    /// Returns a reference to the resolved outcome without consuming it.
    #[must_use]
    pub fn outcome(&self) -> Option<&PlatformDialogOutcome> {
        match &self.phase {
            DialogStatePhase::Resolved(outcome) => Some(outcome),
            _ => None,
        }
    }

    /// Consumes the resolved outcome and returns to [`DialogStatePhase::Idle`].
    pub fn take_outcome(&mut self) -> Option<PlatformDialogOutcome> {
        self.poll();
        if matches!(self.phase, DialogStatePhase::Resolved(_)) {
            let prev = std::mem::replace(&mut self.phase, DialogStatePhase::Idle);
            if let DialogStatePhase::Resolved(outcome) = prev {
                return Some(outcome);
            }
        }
        None
    }

    #[must_use]
    pub fn modal(&self) -> Option<&PortableDialogModal> {
        match &self.phase {
            DialogStatePhase::Modal(modal) => Some(modal),
            _ => None,
        }
    }

    pub fn modal_mut(&mut self) -> Option<&mut PortableDialogModal> {
        match &mut self.phase {
            DialogStatePhase::Modal(modal) => Some(modal),
            _ => None,
        }
    }
}
