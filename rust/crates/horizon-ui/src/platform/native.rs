use std::path::Path;

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::file_browser::FileDialogRequest;

use super::appearance::{InjectableAppearance, PlatformAppearance};
use super::dialogs::{
    ConfirmAlertRequest, DialogWakeCallback, PendingDialogSlot, PlatformDialogFilters,
    PlatformDialogOutcome, PlatformDialogProvider, SaveChoice, execute_dialog_request,
};

/// Native desktop file, folder, and alert dialog implementation backed by `rfd`.
///
/// Performs no startup I/O and opens dialogs only when explicitly invoked by the host.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeDialogs;

impl NativeDialogs {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn build_file_dialog(req: &FileDialogRequest, is_save: bool) -> FileDialog {
    let mut dialog = FileDialog::new();
    if !req.title.is_empty() {
        dialog = dialog.set_title(&req.title);
    }
    if !req.directory.is_empty() {
        dialog = dialog.set_directory(Path::new(&req.directory));
    }
    if is_save && !req.name.is_empty() {
        dialog = dialog.set_file_name(&req.name);
    }
    for (label, exts) in PlatformDialogFilters::filter_groups(&req.filters) {
        let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(&label, &ext_refs);
    }
    dialog
}

impl PlatformDialogProvider for NativeDialogs {
    fn is_supported(&self) -> bool {
        true
    }

    fn open_file(&self, req: &FileDialogRequest) -> Option<String> {
        build_file_dialog(req, false)
            .pick_file()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn open_files(&self, req: &FileDialogRequest) -> Option<Vec<String>> {
        let picked = build_file_dialog(req, false).pick_files()?;
        if picked.is_empty() {
            None
        } else {
            Some(
                picked
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            )
        }
    }

    fn open_folder(&self, req: &FileDialogRequest) -> Option<String> {
        let mut dialog = FileDialog::new();
        if !req.title.is_empty() {
            dialog = dialog.set_title(&req.title);
        }
        if !req.directory.is_empty() {
            dialog = dialog.set_directory(Path::new(&req.directory));
        }
        dialog
            .pick_folder()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn save_file(&self, req: &FileDialogRequest) -> Option<String> {
        build_file_dialog(req, true)
            .save_file()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn confirm_alert(&self, req: &ConfirmAlertRequest) -> bool {
        let level = if req.critical {
            MessageLevel::Warning
        } else {
            MessageLevel::Info
        };
        let confirm = if req.confirm_label.is_empty() {
            "OK".to_owned()
        } else {
            req.confirm_label.clone()
        };
        let cancel = if req.cancel_label.is_empty() {
            "Cancel".to_owned()
        } else {
            req.cancel_label.clone()
        };
        let result = MessageDialog::new()
            .set_title(&req.title)
            .set_description(&req.message)
            .set_level(level)
            .set_buttons(MessageButtons::OkCancelCustom(confirm.clone(), cancel))
            .show();

        matches!(result, MessageDialogResult::Ok | MessageDialogResult::Yes)
            || matches!(result, MessageDialogResult::Custom(label) if label == confirm)
    }

    fn show_error(&self, title: &str, message: &str) {
        MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(MessageLevel::Error)
            .set_buttons(MessageButtons::Ok)
            .show();
    }

    // Where the application has no Common Controls 6 manifest the system shows its own
    // Yes, No and Cancel, which answer the same question.
    fn ask_save_changes(&self, title: &str, message: &str) -> SaveChoice {
        const SAVE: &str = "Save";
        const DISCARD: &str = "Don't Save";
        let result = MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(MessageLevel::Warning)
            .set_buttons(MessageButtons::YesNoCancelCustom(
                SAVE.to_owned(),
                DISCARD.to_owned(),
                "Cancel".to_owned(),
            ))
            .show();
        match result {
            MessageDialogResult::Yes => SaveChoice::Save,
            MessageDialogResult::No => SaveChoice::Discard,
            MessageDialogResult::Custom(label) if label == SAVE => SaveChoice::Save,
            MessageDialogResult::Custom(label) if label == DISCARD => SaveChoice::Discard,
            _ => SaveChoice::Cancel,
        }
    }

    fn spawn_request(
        &self,
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let slot = PendingDialogSlot::new();
        let worker_slot = slot.clone();
        let req = req.clone();
        std::thread::spawn(move || {
            let outcome = execute_dialog_request(&NativeDialogs, &req);
            worker_slot.resolve(match outcome {
                crate::file_browser::UIFileDialogOutcome::Cancelled => {
                    PlatformDialogOutcome::Cancelled
                }
                other => PlatformDialogOutcome::File(other),
            });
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
        let worker_slot = slot.clone();
        let req = req.clone();
        std::thread::spawn(move || {
            let confirmed = NativeDialogs.confirm_alert(&req);
            worker_slot.resolve(PlatformDialogOutcome::Alert(confirmed));
            if let Some(wake_fn) = wake {
                wake_fn();
            }
        });
        slot
    }
}

/// Helper for desktop window hosts (e.g. winit `ThemeChanged`) pushing OS dark/light state
/// into an [`InjectableAppearance`] and forwarding change notifications on [`PlatformAppearance`].
pub fn sync_window_dark_mode(provider: &InjectableAppearance, is_dark: bool) -> bool {
    if provider.set_dark(is_dark) {
        PlatformAppearance::notify_changed();
        true
    } else {
        false
    }
}
