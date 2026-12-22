//! Platform integration for Horizon.UI: system appearance/accessibility preferences,
//! opt-in native/browser dialogs, and portable fallback bridges to UI modals and file browsers.

pub mod appearance;
pub(crate) mod clipboard;
pub mod dialogs;

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub mod native;
#[cfg(target_arch = "wasm32")]
pub mod web;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use appearance::MundyAppearanceProvider;
pub use appearance::{
    AppearancePreferences, AppearanceSubscription, InjectableAppearance, PlatformAppearance,
    PlatformAppearanceProvider, ScopedAppearance,
};
pub use dialogs::{
    ConfirmAlertRequest, DialogStatePhase, DialogWakeCallback, InjectableDialogs,
    PendingDialogSlot, PickedFileData, PlatformDialogFilters, PlatformDialogOutcome,
    PlatformDialogProvider, PlatformDialogStateMachine, PlatformDialogs, PortableDialogModal,
    SaveChoice, ScopedDialogs, execute_dialog_request,
};

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub use native::{NativeDialogs, sync_window_dark_mode};
#[cfg(target_arch = "wasm32")]
pub use web::{
    WebAppearanceProvider, WebDialogs, WebFilePickerOutcome, WebFilePickerSession, WebPickedFile,
    probe_browser_preferences,
};
