use std::sync::{Arc, Mutex};

use rfd::AsyncFileDialog;
use web_sys::{MediaQueryList, Window};

use crate::file_browser::FileDialogRequest;

use super::appearance::{AppearancePreferences, PlatformAppearanceProvider};
use super::dialogs::{
    ConfirmAlertRequest, DialogWakeCallback, PendingDialogSlot, PickedFileData,
    PlatformDialogFilters, PlatformDialogOutcome, PlatformDialogProvider,
};

fn matches_media(window: &Window, query: &str) -> bool {
    window
        .match_media(query)
        .ok()
        .flatten()
        .is_some_and(|list: MediaQueryList| list.matches())
}

/// Probes current CSS media queries (`prefers-color-scheme`, `prefers-reduced-motion`,
/// `prefers-reduced-transparency`, `prefers-contrast`, `forced-colors`).
#[must_use]
pub fn probe_browser_preferences() -> Option<AppearancePreferences> {
    let window = web_sys::window()?;
    let forced_colors = matches_media(&window, "(forced-colors: active)");
    Some(AppearancePreferences {
        is_dark: matches_media(&window, "(prefers-color-scheme: dark)"),
        accent: None,
        reduce_motion: matches_media(&window, "(prefers-reduced-motion: reduce)"),
        reduce_transparency: matches_media(&window, "(prefers-reduced-transparency: reduce)"),
        increase_contrast: forced_colors || matches_media(&window, "(prefers-contrast: more)"),
        differentiate_without_color: forced_colors,
    })
}

/// Browser [`PlatformAppearanceProvider`] backed by `window.matchMedia(...)`.
#[derive(Debug)]
pub struct WebAppearanceProvider {
    cached: Mutex<AppearancePreferences>,
}

impl Default for WebAppearanceProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl WebAppearanceProvider {
    #[must_use]
    pub fn new() -> Self {
        let initial = probe_browser_preferences().unwrap_or_default();
        Self {
            cached: Mutex::new(initial),
        }
    }
}

impl PlatformAppearanceProvider for WebAppearanceProvider {
    fn is_supported(&self) -> bool {
        web_sys::window().is_some()
    }

    fn preferences(&self) -> AppearancePreferences {
        *self.cached.lock().expect("web appearance lock poisoned")
    }

    fn poll(&self) -> bool {
        let Some(next) = probe_browser_preferences() else {
            return false;
        };
        let mut guard = self.cached.lock().expect("web appearance lock poisoned");
        if *guard != next {
            *guard = next;
            true
        } else {
            false
        }
    }
}

/// File name and raw bytes read asynchronously from a browser `rfd::FileHandle`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebPickedFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Outcome of an asynchronous consent-based browser file picker launched via [`WebFilePickerSession`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebFilePickerOutcome {
    Picked(Vec<WebPickedFile>),
    Cancelled,
}

#[derive(Clone, Debug)]
struct WebPickerState {
    completed: Option<WebFilePickerOutcome>,
    cancelled: bool,
}

/// Non-blocking consent-based browser file picker backed by `rfd::AsyncFileDialog` and
/// `wasm-bindgen-futures`. Retains completed file payloads or explicit cancellation state
/// across polls without ever blocking the browser event loop.
#[derive(Clone, Debug)]
pub struct WebFilePickerSession {
    state: Arc<Mutex<WebPickerState>>,
}

impl WebFilePickerSession {
    /// Launches an async consent-based browser file picker with no wake callback.
    #[must_use]
    pub fn start_open(req: &FileDialogRequest) -> Self {
        Self::start_open_with_wake(req, None)
    }

    /// Launches an async consent-based browser file picker, optionally invoking `wake` on finish.
    #[must_use]
    pub fn start_open_with_wake(req: &FileDialogRequest, wake: Option<DialogWakeCallback>) -> Self {
        let mut dialog = AsyncFileDialog::new();
        if !req.title.is_empty() {
            dialog = dialog.set_title(&req.title);
        }
        for (label, exts) in PlatformDialogFilters::filter_groups(&req.filters) {
            let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(&label, &ext_refs);
        }

        let allow_multiple = req.allow_multiple;
        let state = Arc::new(Mutex::new(WebPickerState {
            completed: None,
            cancelled: false,
        }));
        let task_state = Arc::clone(&state);

        wasm_bindgen_futures::spawn_local(async move {
            let result = if allow_multiple {
                match dialog.pick_files().await {
                    Some(handles) if !handles.is_empty() => {
                        let mut files = Vec::with_capacity(handles.len());
                        for handle in handles {
                            let name = handle.file_name();
                            let bytes = handle.read().await;
                            files.push(WebPickedFile { name, bytes });
                        }
                        WebFilePickerOutcome::Picked(files)
                    }
                    _ => WebFilePickerOutcome::Cancelled,
                }
            } else {
                match dialog.pick_file().await {
                    Some(handle) => {
                        let name = handle.file_name();
                        let bytes = handle.read().await;
                        WebFilePickerOutcome::Picked(vec![WebPickedFile { name, bytes }])
                    }
                    None => WebFilePickerOutcome::Cancelled,
                }
            };
            {
                let mut guard = task_state.lock().expect("web file picker lock poisoned");
                if !guard.cancelled && guard.completed.is_none() {
                    guard.completed = Some(result);
                }
            }
            if let Some(wake_fn) = wake {
                wake_fn();
            }
        });

        Self { state }
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        let guard = self.state.lock().expect("web file picker lock poisoned");
        guard.cancelled || guard.completed.is_some()
    }

    /// Reads the retained completion/cancel outcome without erasing it.
    #[must_use]
    pub fn poll(&self) -> Option<WebFilePickerOutcome> {
        let guard = self.state.lock().expect("web file picker lock poisoned");
        if guard.cancelled {
            Some(WebFilePickerOutcome::Cancelled)
        } else {
            guard.completed.clone()
        }
    }

    /// Consumes the retained outcome, leaving `Cancelled` or empty cleanly.
    pub fn take_outcome(&mut self) -> Option<WebFilePickerOutcome> {
        let mut guard = self.state.lock().expect("web file picker lock poisoned");
        if guard.cancelled {
            return Some(WebFilePickerOutcome::Cancelled);
        }
        guard.completed.take()
    }

    /// Marks this session cancelled so any in-flight completion records cancellation instead of stale data.
    pub fn cancel(&mut self) {
        let mut guard = self.state.lock().expect("web file picker lock poisoned");
        guard.cancelled = true;
        guard.completed = Some(WebFilePickerOutcome::Cancelled);
    }
}

/// WebAssembly dialog provider backed by `web-sys` + `rfd::AsyncFileDialog`.
///
/// Synchronous open/save methods return `None` to preserve non-blocking browser guarantees;
/// `spawn_request` launches [`WebFilePickerSession`] feeding `PlatformDialogOutcome::FilesWithData`
/// or `PlatformDialogOutcome::Cancelled` into [`super::dialogs::PendingDialogSlot`].
#[derive(Clone, Copy, Debug, Default)]
pub struct WebDialogs;

impl WebDialogs {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn start_open(req: &FileDialogRequest) -> WebFilePickerSession {
        WebFilePickerSession::start_open(req)
    }

    #[must_use]
    pub fn start_open_with_wake(
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> WebFilePickerSession {
        WebFilePickerSession::start_open_with_wake(req, wake)
    }
}

impl PlatformDialogProvider for WebDialogs {
    fn is_supported(&self) -> bool {
        web_sys::window().is_some()
    }

    fn open_file(&self, _req: &FileDialogRequest) -> Option<String> {
        None
    }

    fn open_folder(&self, _req: &FileDialogRequest) -> Option<String> {
        None
    }

    fn save_file(&self, _req: &FileDialogRequest) -> Option<String> {
        None
    }

    fn confirm_alert(&self, req: &ConfirmAlertRequest) -> bool {
        let Some(window) = web_sys::window() else {
            return false;
        };
        let prompt = if req.title.is_empty() {
            req.message.clone()
        } else if req.message.is_empty() {
            req.title.clone()
        } else {
            format!("{}\n\n{}", req.title, req.message)
        };
        window.confirm_with_message(&prompt).unwrap_or(false)
    }

    fn spawn_request(
        &self,
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let slot = PendingDialogSlot::new();
        let slot_for_task = slot.clone();
        let mut dialog = AsyncFileDialog::new();
        if !req.title.is_empty() {
            dialog = dialog.set_title(&req.title);
        }
        for (label, exts) in PlatformDialogFilters::filter_groups(&req.filters) {
            let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(&label, &ext_refs);
        }

        let allow_multiple = req.allow_multiple;
        wasm_bindgen_futures::spawn_local(async move {
            let outcome = if allow_multiple {
                match dialog.pick_files().await {
                    Some(handles) if !handles.is_empty() => {
                        let mut files = Vec::with_capacity(handles.len());
                        for handle in handles {
                            let path_or_name = handle.file_name();
                            let bytes = handle.read().await;
                            files.push(PickedFileData {
                                path_or_name,
                                bytes: Some(bytes),
                            });
                        }
                        PlatformDialogOutcome::FilesWithData(files)
                    }
                    _ => PlatformDialogOutcome::Cancelled,
                }
            } else {
                match dialog.pick_file().await {
                    Some(handle) => {
                        let path_or_name = handle.file_name();
                        let bytes = handle.read().await;
                        PlatformDialogOutcome::FilesWithData(vec![PickedFileData {
                            path_or_name,
                            bytes: Some(bytes),
                        }])
                    }
                    None => PlatformDialogOutcome::Cancelled,
                }
            };
            slot_for_task.resolve(outcome);
            if let Some(wake_fn) = wake {
                wake_fn();
            }
        });

        slot
    }

    fn spawn_alert(
        &self,
        req: &ConfirmAlertRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let slot = PendingDialogSlot::new();
        let slot_for_task = slot.clone();
        let title = req.title.clone();
        let message = req.message.clone();
        let confirm = req.confirm_label.clone();
        let cancel = req.cancel_label.clone();
        let critical = req.critical;

        wasm_bindgen_futures::spawn_local(async move {
            let level = if critical {
                rfd::MessageLevel::Warning
            } else {
                rfd::MessageLevel::Info
            };
            let confirm_lbl = if confirm.is_empty() {
                "OK".to_owned()
            } else {
                confirm
            };
            let cancel_lbl = if cancel.is_empty() {
                "Cancel".to_owned()
            } else {
                cancel
            };
            let result = rfd::AsyncMessageDialog::new()
                .set_title(&title)
                .set_description(&message)
                .set_level(level)
                .set_buttons(rfd::MessageButtons::OkCancelCustom(
                    confirm_lbl.clone(),
                    cancel_lbl,
                ))
                .show()
                .await;
            let confirmed = matches!(
                result,
                rfd::MessageDialogResult::Ok | rfd::MessageDialogResult::Yes
            ) || matches!(
                result,
                rfd::MessageDialogResult::Custom(label) if label == confirm_lbl
            );
            slot_for_task.resolve(PlatformDialogOutcome::Alert(confirmed));
            if let Some(wake_fn) = wake {
                wake_fn();
            }
        });

        slot
    }
}
