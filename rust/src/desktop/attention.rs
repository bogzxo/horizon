//! Asking for the person's eye while another program has the screen, and native user
//! notifications. Mirrors C# `IPlatformAttention` / `PlatformAttention` and
//! `IPlatformNotifications` / `PlatformNotifications`.
//!
//! What `winit` can do on its own is a window's attention request (taskbar flash, Dock bounce),
//! which [`super::DesktopCommand::RequestUserAttention`] performs. Badges, taskbar progress, jump
//! lists and notifications have no safe cross-platform route in this workspace's dependencies, so
//! they go through a provider the host registers (a Windows toast, a macOS
//! `UNUserNotificationCenter` bridge, a D-Bus client). With no provider every call answers
//! [`PlatformError::Unsupported`] and the capabilities say `false`. Nothing here posts or
//! requests anything by itself.

use super::error::PlatformError;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// What a progress bar on the program's button shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttentionProgress {
    #[default]
    None,
    /// A bar that moves without saying how far.
    Indeterminate,
    Normal,
    /// The colour that says something failed.
    Error,
    /// The colour that says the work is waiting.
    Paused,
}

/// An entry that starts the program with arguments (a Windows jump list's task).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchItem {
    pub title: String,
    pub arguments: String,
    /// The heading the entry goes under, empty for the system's own list of tasks.
    pub group: String,
    pub icon_path: Option<String>,
}

/// What a registered [`AttentionProvider`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttentionCapabilities {
    pub badge: bool,
    pub progress: bool,
    pub launch_items: bool,
}

/// A platform's way to show badges and progress on the program's button. Calls come from any
/// thread. A provider answers [`PlatformError::Unsupported`] for what it lacks.
pub trait AttentionProvider: Send + Sync {
    fn capabilities(&self) -> AttentionCapabilities;
    /// Puts a short text on the icon, `None` takes it off.
    fn set_badge(&self, label: Option<&str>) -> Result<(), PlatformError>;
    /// `fraction` is 0 to 1 for [`AttentionProgress::Normal`], `Error` and `Paused`, ignored otherwise.
    fn set_progress(&self, state: AttentionProgress, fraction: f64) -> Result<(), PlatformError>;
    fn set_launch_items(&self, items: &[LaunchItem]) -> Result<(), PlatformError>;
}

static ATTENTION: RwLock<Option<Arc<dyn AttentionProvider>>> = RwLock::new(None);

/// Where the platform's [`AttentionProvider`] is found.
pub struct PlatformAttention;

impl PlatformAttention {
    /// Registers the provider (replacing any), returning the one it replaced.
    pub fn register(provider: Arc<dyn AttentionProvider>) -> Option<Arc<dyn AttentionProvider>> {
        ATTENTION
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(provider)
    }

    pub fn unregister() -> Option<Arc<dyn AttentionProvider>> {
        ATTENTION
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    #[must_use]
    pub fn current() -> Option<Arc<dyn AttentionProvider>> {
        ATTENTION
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a window can ask for attention here (`winit`'s `request_user_attention`: Windows,
    /// macOS, X11, Wayland), which needs no provider.
    #[must_use]
    pub const fn window_request_supported() -> bool {
        !cfg!(any(
            target_arch = "wasm32",
            target_os = "android",
            target_os = "ios"
        ))
    }

    #[must_use]
    pub fn capabilities() -> AttentionCapabilities {
        Self::current().map_or_else(AttentionCapabilities::default, |p| p.capabilities())
    }

    fn provider(feature: &'static str) -> Result<Arc<dyn AttentionProvider>, PlatformError> {
        Self::current().ok_or(PlatformError::Unsupported {
            feature,
            reason: "no attention provider is registered for this platform",
        })
    }

    pub fn set_badge(label: Option<&str>) -> Result<(), PlatformError> {
        Self::provider("icon badge")?.set_badge(label.filter(|l| !l.is_empty()))
    }

    pub fn set_progress(state: AttentionProgress, fraction: f64) -> Result<(), PlatformError> {
        if !fraction.is_finite() {
            return Err(PlatformError::invalid("progress fraction", "not a number"));
        }
        Self::provider("taskbar progress")?.set_progress(state, fraction.clamp(0.0, 1.0))
    }

    pub fn set_launch_items(items: &[LaunchItem]) -> Result<(), PlatformError> {
        Self::provider("launch items")?.set_launch_items(items)
    }
}

/// Interruption urgency of a native user notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationUrgency {
    Passive,
    #[default]
    Active,
    TimeSensitive,
}

/// Authorization state reported by a [`NotificationProvider`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationPermission {
    #[default]
    Unavailable,
    NotAsked,
    Granted,
    Denied,
}

/// A native user notification to post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationRequest {
    /// Posting again with the same id replaces the notification.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub category: String,
    pub primary_action_title: String,
    pub secondary_action_title: String,
    /// The legacy flag: lifts [`NotificationUrgency::Active`] to time-sensitive.
    pub time_sensitive: bool,
    pub group: String,
    pub urgency: NotificationUrgency,
    pub sound: bool,
}

impl NotificationRequest {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            body: body.into(),
            category: String::new(),
            primary_action_title: String::new(),
            secondary_action_title: String::new(),
            time_sensitive: false,
            group: String::new(),
            urgency: NotificationUrgency::Active,
            sound: true,
        }
    }

    /// An explicit non-default urgency wins, otherwise `time_sensitive` upgrades `Active`.
    #[must_use]
    pub const fn effective_urgency(&self) -> NotificationUrgency {
        match self.urgency {
            NotificationUrgency::Active if self.time_sensitive => {
                NotificationUrgency::TimeSensitive
            }
            other => other,
        }
    }
}

/// A notification the system's notification center holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredNotification {
    pub id: String,
    pub title: String,
    pub group: String,
}

/// The person clicked a notification or one of its buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationAction {
    pub notification_id: String,
    pub action_id: String,
}

/// A platform's notification bridge. Calls come from any thread; a provider that gets an
/// interaction hands it to [`PlatformNotifications::report_action`].
pub trait NotificationProvider: Send + Sync {
    /// Whether notifications can be posted in this host environment (bundled, authorized service).
    fn is_supported(&self) -> bool;
    fn permission(&self) -> NotificationPermission;
    fn request_permission(&self) -> Result<(), PlatformError>;
    fn post(&self, request: &NotificationRequest) -> Result<(), PlatformError>;
    fn clear(&self, id: &str) -> Result<(), PlatformError>;
    fn delivered(&self) -> Result<Vec<DeliveredNotification>, PlatformError>;
}

static NOTIFICATIONS: RwLock<Option<Arc<dyn NotificationProvider>>> = RwLock::new(None);
static ACTIONS: Mutex<VecDeque<NotificationAction>> = Mutex::new(VecDeque::new());

/// Where the platform's [`NotificationProvider`] is found.
pub struct PlatformNotifications;

impl PlatformNotifications {
    pub fn register(
        provider: Arc<dyn NotificationProvider>,
    ) -> Option<Arc<dyn NotificationProvider>> {
        NOTIFICATIONS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(provider)
    }

    pub fn unregister() -> Option<Arc<dyn NotificationProvider>> {
        NOTIFICATIONS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    #[must_use]
    pub fn current() -> Option<Arc<dyn NotificationProvider>> {
        NOTIFICATIONS
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn is_supported() -> bool {
        Self::current().is_some_and(|p| p.is_supported())
    }

    #[must_use]
    pub fn permission() -> NotificationPermission {
        Self::current().map_or(NotificationPermission::Unavailable, |p| p.permission())
    }

    fn provider() -> Result<Arc<dyn NotificationProvider>, PlatformError> {
        let provider = Self::current().ok_or(PlatformError::Unsupported {
            feature: "notifications",
            reason: "no notification provider is registered for this platform",
        })?;
        if provider.is_supported() {
            Ok(provider)
        } else {
            Err(PlatformError::Unsupported {
                feature: "notifications",
                reason: "the provider cannot post here (not bundled, or the service is missing)",
            })
        }
    }

    pub fn request_permission() -> Result<(), PlatformError> {
        Self::provider()?.request_permission()
    }

    pub fn post(request: &NotificationRequest) -> Result<(), PlatformError> {
        if request.id.is_empty() {
            return Err(PlatformError::invalid("notification", "it needs an id"));
        }
        Self::provider()?.post(request)
    }

    pub fn clear(id: &str) -> Result<(), PlatformError> {
        if id.is_empty() {
            return Ok(());
        }
        Self::provider()?.clear(id)
    }

    pub fn delivered() -> Result<Vec<DeliveredNotification>, PlatformError> {
        Self::provider()?.delivered()
    }

    /// For a provider: a notification or one of its buttons was clicked.
    pub fn report_action(action: NotificationAction) {
        ACTIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(action);
    }

    /// The interactions reported since this was last asked, oldest first.
    pub fn take_actions() -> Vec<NotificationAction> {
        ACTIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect()
    }
}
