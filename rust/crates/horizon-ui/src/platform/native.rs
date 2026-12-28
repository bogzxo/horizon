use std::path::{Path, PathBuf};

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::dialogs::FileBrowseMode;
use crate::file_browser::{FileDialogRequest, UIFileDialogOutcome};

use super::appearance::{InjectableAppearance, PlatformAppearance};
use super::dialogs::{
    ConfirmAlertRequest, DialogWakeCallback, PendingDialogSlot, PlatformDialogFilters,
    PlatformDialogOutcome, PlatformDialogProvider, SaveChoice,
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

/// The window the dialogs belong to. Windows keeps a dialog above its owner and lets nobody use the owner
/// meanwhile. One without an owner can lie behind the application, which then looks as if it hung.
#[cfg(windows)]
mod owner {
    use std::sync::{Arc, Mutex, Weak};

    use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

    pub trait OwnerWindow: HasWindowHandle + HasDisplayHandle + Send + Sync {}
    impl<W: HasWindowHandle + HasDisplayHandle + Send + Sync> OwnerWindow for W {}

    static OWNER: Mutex<Option<Weak<dyn OwnerWindow>>> = Mutex::new(None);

    pub fn set(window: Option<Weak<dyn OwnerWindow>>) {
        *OWNER.lock().expect("dialog owner lock poisoned") = window;
    }

    pub fn get() -> Option<Arc<dyn OwnerWindow>> {
        OWNER
            .lock()
            .expect("dialog owner lock poisoned")
            .as_ref()?
            .upgrade()
    }
}

#[cfg(windows)]
pub(super) use owner::{OwnerWindow, set as set_owner};

/// A window gives its handle only to its own thread, so dialogs are built there also when another one shows them.
fn owned_file_dialog() -> FileDialog {
    let dialog = FileDialog::new();
    #[cfg(windows)]
    if let Some(owner) = owner::get() {
        return dialog.set_parent(&*owner);
    }
    dialog
}

/// As [`owned_file_dialog`], for questions and messages.
fn owned_message_dialog() -> MessageDialog {
    let dialog = MessageDialog::new();
    #[cfg(windows)]
    if let Some(owner) = owner::get() {
        return dialog.set_parent(&*owner);
    }
    dialog
}

/// The folder a dialog opens in, `None` for the one the system picks.
fn start_folder(directory: &str) -> Option<&Path> {
    let folder = Path::new(directory);
    #[cfg(target_os = "linux")]
    return nearest_folder(folder);
    #[cfg(not(target_os = "linux"))]
    (!directory.is_empty()).then_some(folder)
}

/// The folder itself or the closest one above it that exists. zenity is started in the folder it shows, so with one that isn't
/// there yet, such as the folder for new projects, no dialog would open at all.
#[cfg(any(target_os = "linux", test))]
fn nearest_folder(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|folder| folder.is_dir())
}

fn build_file_dialog(req: &FileDialogRequest, is_save: bool) -> FileDialog {
    let mut dialog = owned_file_dialog();
    if !req.title.is_empty() {
        dialog = dialog.set_title(&req.title);
    }
    if let Some(folder) = start_folder(&req.directory) {
        dialog = dialog.set_directory(folder);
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

fn build_folder_dialog(req: &FileDialogRequest) -> FileDialog {
    let mut dialog = owned_file_dialog();
    if !req.title.is_empty() {
        dialog = dialog.set_title(&req.title);
    }
    if let Some(folder) = start_folder(&req.directory) {
        dialog = dialog.set_directory(folder);
    }
    dialog
}

fn text_of(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// Shows a dialog that was built for `req`, on whatever thread this is.
fn show_file_dialog(dialog: FileDialog, req: &FileDialogRequest) -> PlatformDialogOutcome {
    let picked = match req.mode {
        FileBrowseMode::Open if req.allow_multiple => {
            let mut paths = dialog.pick_files().unwrap_or_default();
            if paths.len() > 1 {
                return PlatformDialogOutcome::File(UIFileDialogOutcome::PickedMany(
                    paths.into_iter().map(text_of).collect(),
                ));
            }
            paths.pop()
        }
        FileBrowseMode::Open => dialog.pick_file(),
        FileBrowseMode::Save => dialog.save_file(),
        FileBrowseMode::Folder => dialog.pick_folder(),
    };
    match picked {
        Some(path) => PlatformDialogOutcome::File(UIFileDialogOutcome::Picked(text_of(path))),
        None => PlatformDialogOutcome::Cancelled,
    }
}

/// Nobody closes a dialog faster than this.
#[cfg(any(target_os = "linux", test))]
const TOO_FAST: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether a dialog that ended without an answer after `took` was never on the screen. The desktop portal shows it, or else the
/// program zenity. Where both are missing nothing says so, it only ends at once.
#[cfg(any(target_os = "linux", test))]
fn was_never_shown(took: std::time::Duration, search_path: Option<&std::ffi::OsStr>) -> bool {
    let has_zenity = || search_path.is_some_and(|path| std::env::split_paths(path).any(|folder| folder.join("zenity").is_file()));
    took < TOO_FAST && !has_zenity()
}

/// The question and the label that means yes.
fn build_alert(req: &ConfirmAlertRequest) -> (MessageDialog, String) {
    let level = if req.critical {
        MessageLevel::Warning
    } else {
        MessageLevel::Info
    };
    let or = |label: &str, plain: &str| if label.is_empty() { plain } else { label }.to_owned();
    let confirm = or(&req.confirm_label, "OK");
    let dialog = owned_message_dialog()
        .set_title(&req.title)
        .set_description(&req.message)
        .set_level(level)
        .set_buttons(MessageButtons::OkCancelCustom(
            confirm.clone(),
            or(&req.cancel_label, "Cancel"),
        ));
    (dialog, confirm)
}

fn show_alert((dialog, confirm): (MessageDialog, String)) -> bool {
    match dialog.show() {
        MessageDialogResult::Ok | MessageDialogResult::Yes => true,
        MessageDialogResult::Custom(label) => label == confirm,
        _ => false,
    }
}

fn build_error(title: &str, message: &str) -> MessageDialog {
    owned_message_dialog()
        .set_title(title)
        .set_description(message)
        .set_level(MessageLevel::Error)
        .set_buttons(MessageButtons::Ok)
}

const SAVE: &str = "Save";
const DISCARD: &str = "Don't Save";

fn build_save_question(title: &str, message: &str) -> MessageDialog {
    owned_message_dialog()
        .set_title(title)
        .set_description(message)
        .set_level(MessageLevel::Warning)
        .set_buttons(MessageButtons::YesNoCancelCustom(
            SAVE.to_owned(),
            DISCARD.to_owned(),
            "Cancel".to_owned(),
        ))
}

impl PlatformDialogProvider for NativeDialogs {
    fn is_supported(&self) -> bool {
        true
    }

    fn open_file(&self, req: &FileDialogRequest) -> Option<String> {
        build_file_dialog(req, false)
            .pick_file()
            .map(text_of)
    }

    fn open_files(&self, req: &FileDialogRequest) -> Option<Vec<String>> {
        let picked = build_file_dialog(req, false).pick_files()?;
        if picked.is_empty() {
            None
        } else {
            Some(
                picked
                    .into_iter()
                    .map(text_of)
                    .collect(),
            )
        }
    }

    fn open_folder(&self, req: &FileDialogRequest) -> Option<String> {
        build_folder_dialog(req)
            .pick_folder()
            .map(text_of)
    }

    fn save_file(&self, req: &FileDialogRequest) -> Option<String> {
        build_file_dialog(req, true)
            .save_file()
            .map(text_of)
    }

    fn confirm_alert(&self, req: &ConfirmAlertRequest) -> bool {
        show_alert(build_alert(req))
    }

    fn show_error(&self, title: &str, message: &str) {
        build_error(title, message).show();
    }

    // Where the application has no Common Controls 6 manifest the system shows its own
    // Yes, No and Cancel, which answer the same question.
    fn ask_save_changes(&self, title: &str, message: &str) -> SaveChoice {
        match build_save_question(title, message).show() {
            MessageDialogResult::Yes => SaveChoice::Save,
            MessageDialogResult::No => SaveChoice::Discard,
            MessageDialogResult::Custom(label) if label == SAVE => SaveChoice::Save,
            MessageDialogResult::Custom(label) if label == DISCARD => SaveChoice::Discard,
            _ => SaveChoice::Cancel,
        }
    }

    fn keeps_window_alive(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    fn spawn_request(
        &self,
        req: &FileDialogRequest,
        wake: Option<DialogWakeCallback>,
    ) -> PendingDialogSlot {
        let slot = PendingDialogSlot::new();
        let worker_slot = slot.clone();
        let dialog = if req.mode == FileBrowseMode::Folder {
            build_folder_dialog(req)
        } else {
            build_file_dialog(req, req.mode == FileBrowseMode::Save)
        };
        let req = req.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            let begun = std::time::Instant::now();
            let outcome = show_file_dialog(dialog, &req);
            #[cfg(target_os = "linux")]
            let outcome = if outcome == PlatformDialogOutcome::Cancelled
                && was_never_shown(begun.elapsed(), std::env::var_os("PATH").as_deref())
            {
                PlatformDialogOutcome::Unavailable
            } else {
                outcome
            };
            worker_slot.resolve(outcome);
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
        let question = build_alert(req);
        std::thread::spawn(move || {
            worker_slot.resolve(PlatformDialogOutcome::Alert(show_alert(question)));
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

#[cfg(test)]
mod shown_tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_dialog_that_nothing_could_show_is_no_answer() {
        let folder = std::env::temp_dir().join(format!("horizon-zenity-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = Some(folder.as_os_str());
        assert!(was_never_shown(Duration::from_millis(5), path));
        assert!(was_never_shown(Duration::from_millis(5), None));
        assert!(!was_never_shown(Duration::from_secs(3), path), "somebody closed it");
        std::fs::write(folder.join("zenity"), "").expect("a file");
        assert!(!was_never_shown(Duration::from_millis(5), path), "zenity has shown it");
        std::fs::remove_file(folder.join("zenity")).expect("it is there");
        std::fs::remove_dir(&folder).expect("it is empty");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
    };

    use super::*;
    use crate::platform::PlatformDialogs;

    #[test]
    fn a_dialog_for_a_folder_that_is_not_there_opens_in_the_one_above_it() {
        let there = std::env::temp_dir();
        assert_eq!(nearest_folder(&there), Some(&*there));
        assert_eq!(nearest_folder(&there.join("not_there_1b7e/nor_this")), Some(&*there));
        assert_eq!(nearest_folder(Path::new("")), None);
        let missing = there.join("not_there_1b7e");
        let started = start_folder(missing.to_str().unwrap());
        assert_eq!(started, Some(if cfg!(target_os = "linux") { &*there } else { &*missing }));
        assert_eq!(start_folder(""), None);
    }

    /// Counts who asks for its handle and has none to give.
    #[derive(Default)]
    struct Window(AtomicUsize);

    impl HasWindowHandle for Window {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(HandleError::Unavailable)
        }
    }

    impl HasDisplayHandle for Window {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    #[test]
    fn every_dialog_belongs_to_the_window_while_it_is_there() {
        let window = Arc::new(Window::default());
        let asked = || window.0.swap(0, Ordering::Relaxed);
        PlatformDialogs::set_owner(Some(&window));

        let req = FileDialogRequest::open("Open", "");
        let _ = build_file_dialog(&req, false);
        let _ = build_folder_dialog(&req);
        assert_eq!(asked(), 2);
        let _ = build_alert(&ConfirmAlertRequest::new("Delete", "Really?"));
        let _ = build_save_question("Unsaved Changes", "Save?");
        let _ = build_error("Hex", "It broke.");
        assert_eq!(asked(), 3);

        PlatformDialogs::set_owner(None::<&Arc<Window>>);
        let _ = build_error("Hex", "No window is there yet.");
        assert_eq!(asked(), 0);

        // A window that is gone is no owner, and the registry doesn't keep it.
        PlatformDialogs::set_owner(Some(&window));
        assert_eq!((Arc::strong_count(&window), owner::get().is_some()), (1, true));
        drop(window);
        assert!(owner::get().is_none());
    }
}
