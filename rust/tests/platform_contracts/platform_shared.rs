//! The shared platform types the native hosts build on: notification requests and their permission,
//! the attention (badge and progress) and notification provider registries.
//!
//! C# source: `PlatformSharedTypesTests` (the notification additions and the permission that defaults to
//! unavailable and forwards to the provider). The haptics gate, the thermal override and the Objective-C
//! value layouts of that file have no Rust counterpart in `horizon::desktop`; see the coverage document.
//! The providers are process-wide, so every test that registers one holds the globals lock and
//! puts the previous provider back.

use crate::support::lock_globals;
use horizon::desktop::{
    AttentionCapabilities, AttentionProgress, AttentionProvider, DeliveredNotification, LaunchItem,
    NotificationAction, NotificationPermission, NotificationProvider, NotificationRequest,
    NotificationUrgency, PlatformAttention, PlatformError, PlatformNotifications,
};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

// ---------------------------------------------------------------------------------------------------
// Notification requests
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_notification_takes_group_urgency_and_sound_with_defaults() {
    let plain = NotificationRequest::new("1", "Title", "Body");
    assert_eq!(plain.group, "");
    assert_eq!(plain.subtitle, "");
    assert_eq!(plain.urgency, NotificationUrgency::Active);
    assert!(plain.sound);
    assert_eq!(plain.effective_urgency(), NotificationUrgency::Active);
}

#[test]
fn the_time_sensitive_flag_lifts_active_and_nothing_an_explicit_urgency_chose() {
    let plain = NotificationRequest::new("1", "Title", "Body");
    let legacy = NotificationRequest {
        time_sensitive: true,
        ..plain.clone()
    };
    assert_eq!(
        legacy.effective_urgency(),
        NotificationUrgency::TimeSensitive
    );

    // A notification that says it is passive stays passive whatever the legacy flag says
    let quiet = NotificationRequest {
        time_sensitive: true,
        group: "workspace-a".into(),
        urgency: NotificationUrgency::Passive,
        sound: false,
        ..plain.clone()
    };
    assert_eq!(quiet.group, "workspace-a");
    assert!(!quiet.sound);
    assert_eq!(quiet.effective_urgency(), NotificationUrgency::Passive);

    let urgent = NotificationRequest {
        urgency: NotificationUrgency::TimeSensitive,
        ..plain
    };
    assert_eq!(
        urgent.effective_urgency(),
        NotificationUrgency::TimeSensitive
    );
}

// ---------------------------------------------------------------------------------------------------
// The notification provider
// ---------------------------------------------------------------------------------------------------

struct NotificationScope {
    _guard: MutexGuard<'static, ()>,
    previous: Option<Arc<dyn NotificationProvider>>,
}

impl NotificationScope {
    fn with(provider: Option<Arc<dyn NotificationProvider>>) -> Self {
        let guard = lock_globals();
        let previous = PlatformNotifications::unregister();
        if let Some(provider) = provider {
            PlatformNotifications::register(provider);
        }
        // Whatever an earlier test of this process left to be read is not this test's
        PlatformNotifications::take_actions();
        Self {
            _guard: guard,
            previous,
        }
    }
}

impl Drop for NotificationScope {
    fn drop(&mut self) {
        PlatformNotifications::unregister();
        if let Some(previous) = self.previous.take() {
            PlatformNotifications::register(previous);
        }
    }
}

/// A provider that asks the person when it is asked to, and keeps what it is given.
struct Asking {
    supported: bool,
    permission: Mutex<NotificationPermission>,
    requests: AtomicU32,
    posted: Mutex<Vec<NotificationRequest>>,
    cleared: Mutex<Vec<String>>,
}

impl Asking {
    fn new(supported: bool, permission: NotificationPermission) -> Arc<Self> {
        Arc::new(Self {
            supported,
            permission: Mutex::new(permission),
            requests: AtomicU32::new(0),
            posted: Mutex::new(Vec::new()),
            cleared: Mutex::new(Vec::new()),
        })
    }
}

impl NotificationProvider for Asking {
    fn is_supported(&self) -> bool {
        self.supported
    }

    fn permission(&self) -> NotificationPermission {
        *self
            .permission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn request_permission(&self) -> Result<(), PlatformError> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        *self
            .permission
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = NotificationPermission::Granted;
        Ok(())
    }

    fn post(&self, request: &NotificationRequest) -> Result<(), PlatformError> {
        self.posted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.clone());
        Ok(())
    }

    fn clear(&self, id: &str) -> Result<(), PlatformError> {
        self.cleared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id.to_owned());
        Ok(())
    }

    fn delivered(&self) -> Result<Vec<DeliveredNotification>, PlatformError> {
        Ok(self
            .posted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|r| DeliveredNotification {
                id: r.id.clone(),
                title: r.title.clone(),
                group: r.group.clone(),
            })
            .collect())
    }
}

#[test]
fn with_no_provider_notifications_are_unavailable_and_say_so() {
    let _scope = NotificationScope::with(None);
    assert!(!PlatformNotifications::is_supported());
    assert_eq!(
        PlatformNotifications::permission(),
        NotificationPermission::Unavailable
    );
    let request = NotificationRequest::new("1", "Title", "Body");
    for outcome in [
        PlatformNotifications::request_permission(),
        PlatformNotifications::post(&request),
        PlatformNotifications::clear("1"),
        PlatformNotifications::delivered().map(|_| ()),
    ] {
        assert!(outcome.expect_err("no provider").is_unsupported());
    }
}

#[test]
fn a_notification_needs_an_id_and_clearing_nothing_is_nothing() {
    let _scope = NotificationScope::with(None);
    let error = PlatformNotifications::post(&NotificationRequest::new("", "Title", "Body"))
        .expect_err("no id");
    assert!(matches!(error, PlatformError::Invalid { .. }));
    PlatformNotifications::clear("").expect("nothing to clear");
}

#[test]
fn a_provider_that_cannot_post_here_is_unsupported_and_is_never_asked_to() {
    let provider = Asking::new(false, NotificationPermission::Unavailable);
    let _scope = NotificationScope::with(Some(provider.clone()));
    assert!(!PlatformNotifications::is_supported());
    assert!(
        PlatformNotifications::request_permission()
            .expect_err("unsupported")
            .is_unsupported()
    );
    assert!(
        PlatformNotifications::post(&NotificationRequest::new("1", "Title", "Body"))
            .expect_err("unsupported")
            .is_unsupported()
    );
    assert_eq!(provider.requests.load(Ordering::SeqCst), 0);
    assert!(provider.posted.lock().expect("lock").is_empty());
}

#[test]
fn permission_is_the_providers_and_asking_forwards_to_it() {
    let provider = Asking::new(true, NotificationPermission::NotAsked);
    let _scope = NotificationScope::with(Some(provider.clone()));
    assert!(PlatformNotifications::is_supported());
    assert_eq!(
        PlatformNotifications::permission(),
        NotificationPermission::NotAsked
    );
    PlatformNotifications::request_permission().expect("asks");
    assert_eq!(provider.requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        PlatformNotifications::permission(),
        NotificationPermission::Granted
    );
}

#[test]
fn a_posted_notification_reaches_the_provider_as_it_was_and_is_listed_until_cleared() {
    let provider = Asking::new(true, NotificationPermission::Granted);
    let _scope = NotificationScope::with(Some(provider.clone()));
    let request = NotificationRequest {
        group: "workspace-a".into(),
        urgency: NotificationUrgency::Passive,
        sound: false,
        ..NotificationRequest::new("build", "Build finished", "3 warnings")
    };
    PlatformNotifications::post(&request).expect("posts");
    assert_eq!(*provider.posted.lock().expect("lock"), [request]);
    assert_eq!(
        PlatformNotifications::delivered().expect("lists"),
        [DeliveredNotification {
            id: "build".into(),
            title: "Build finished".into(),
            group: "workspace-a".into()
        }]
    );
    PlatformNotifications::clear("build").expect("clears");
    assert_eq!(*provider.cleared.lock().expect("lock"), ["build"]);
}

#[test]
fn clicks_on_notifications_are_read_once_oldest_first() {
    let _scope = NotificationScope::with(None);
    assert!(PlatformNotifications::take_actions().is_empty());
    let click = |id: &str, action: &str| NotificationAction {
        notification_id: id.into(),
        action_id: action.into(),
    };
    PlatformNotifications::report_action(click("a", "open"));
    PlatformNotifications::report_action(click("b", "dismiss"));
    assert_eq!(
        PlatformNotifications::take_actions(),
        [click("a", "open"), click("b", "dismiss")]
    );
    assert!(PlatformNotifications::take_actions().is_empty());
}

// ---------------------------------------------------------------------------------------------------
// The attention provider
// ---------------------------------------------------------------------------------------------------

struct AttentionScope {
    _guard: MutexGuard<'static, ()>,
    previous: Option<Arc<dyn AttentionProvider>>,
}

impl AttentionScope {
    fn with(provider: Option<Arc<dyn AttentionProvider>>) -> Self {
        let guard = lock_globals();
        let previous = PlatformAttention::unregister();
        if let Some(provider) = provider {
            PlatformAttention::register(provider);
        }
        Self {
            _guard: guard,
            previous,
        }
    }
}

impl Drop for AttentionScope {
    fn drop(&mut self) {
        PlatformAttention::unregister();
        if let Some(previous) = self.previous.take() {
            PlatformAttention::register(previous);
        }
    }
}

#[derive(Default)]
struct Recording {
    badges: Mutex<Vec<Option<String>>>,
    progress: Mutex<Vec<(AttentionProgress, f64)>>,
    items: Mutex<Vec<Vec<LaunchItem>>>,
}

impl AttentionProvider for Recording {
    fn capabilities(&self) -> AttentionCapabilities {
        AttentionCapabilities {
            badge: true,
            progress: true,
            launch_items: false,
        }
    }

    fn set_badge(&self, label: Option<&str>) -> Result<(), PlatformError> {
        self.badges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(label.map(str::to_owned));
        Ok(())
    }

    fn set_progress(&self, state: AttentionProgress, fraction: f64) -> Result<(), PlatformError> {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((state, fraction));
        Ok(())
    }

    fn set_launch_items(&self, items: &[LaunchItem]) -> Result<(), PlatformError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(items.to_vec());
        Err(PlatformError::unsupported(
            "launch items",
            "this provider has no jump list",
        ))
    }
}

#[test]
fn with_no_attention_provider_nothing_is_offered_and_each_call_says_so() {
    let _scope = AttentionScope::with(None);
    assert_eq!(
        PlatformAttention::capabilities(),
        AttentionCapabilities::default()
    );
    assert!(
        PlatformAttention::set_badge(Some("3"))
            .expect_err("no provider")
            .is_unsupported()
    );
    assert!(
        PlatformAttention::set_progress(AttentionProgress::Normal, 0.5)
            .expect_err("no provider")
            .is_unsupported()
    );
    assert!(
        PlatformAttention::set_launch_items(&[])
            .expect_err("no provider")
            .is_unsupported()
    );
}

#[test]
fn a_progress_that_is_not_a_number_is_invalid_with_or_without_a_provider() {
    let _scope = AttentionScope::with(None);
    for fraction in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let error = PlatformAttention::set_progress(AttentionProgress::Normal, fraction)
            .expect_err("refused");
        assert!(matches!(error, PlatformError::Invalid { .. }), "{fraction}");
    }
}

#[test]
fn the_provider_is_given_a_progress_within_zero_and_one_and_no_empty_badge() {
    let provider = Arc::new(Recording::default());
    let _scope = AttentionScope::with(Some(provider.clone()));
    assert!(PlatformAttention::capabilities().badge);
    assert!(!PlatformAttention::capabilities().launch_items);

    PlatformAttention::set_progress(AttentionProgress::Normal, 1.7).expect("sets");
    PlatformAttention::set_progress(AttentionProgress::Error, -0.2).expect("sets");
    PlatformAttention::set_progress(AttentionProgress::Indeterminate, 0.25).expect("sets");
    assert_eq!(
        *provider.progress.lock().expect("lock"),
        [
            (AttentionProgress::Normal, 1.0),
            (AttentionProgress::Error, 0.0),
            (AttentionProgress::Indeterminate, 0.25)
        ]
    );

    PlatformAttention::set_badge(Some("3")).expect("sets");
    PlatformAttention::set_badge(Some("")).expect("sets");
    PlatformAttention::set_badge(None).expect("sets");
    assert_eq!(
        *provider.badges.lock().expect("lock"),
        [Some("3".to_owned()), None, None]
    );
}

#[test]
fn what_a_provider_lacks_is_the_providers_to_say() {
    let provider = Arc::new(Recording::default());
    let _scope = AttentionScope::with(Some(provider.clone()));
    let item = LaunchItem {
        title: "New window".into(),
        arguments: "--new-window".into(),
        group: String::new(),
        icon_path: None,
    };
    let error = PlatformAttention::set_launch_items(&[item.clone()]).expect_err("no jump list");
    assert!(error.is_unsupported());
    assert_eq!(*provider.items.lock().expect("lock"), [vec![item]]);
}

#[test]
fn registering_a_provider_gives_back_the_one_it_replaced() {
    let first: Arc<dyn AttentionProvider> = Arc::new(Recording::default());
    let _scope = AttentionScope::with(Some(Arc::clone(&first)));
    let second: Arc<dyn AttentionProvider> = Arc::new(Recording::default());
    let replaced = PlatformAttention::register(second).expect("one was registered");
    assert!(Arc::ptr_eq(&replaced, &first));
}
