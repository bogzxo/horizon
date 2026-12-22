use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use horizon_core::Color;

use crate::Ui;
use crate::theme::{Theme, composite, ensure_contrast, towards};
use crate::widget::Appearance;

/// Snapshot of host/system theme and accessibility preferences (mirrors C# `IPlatformAppearance`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AppearancePreferences {
    pub is_dark: bool,
    pub accent: Option<Color>,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub increase_contrast: bool,
    pub differentiate_without_color: bool,
}

impl AppearancePreferences {
    /// Returns a safe light-mode baseline with no accessibility overrides.
    #[must_use]
    pub const fn light_default() -> Self {
        Self {
            is_dark: false,
            accent: None,
            reduce_motion: false,
            reduce_transparency: false,
            increase_contrast: false,
            differentiate_without_color: false,
        }
    }

    /// Resolves a UI [`Theme`] from light/dark bases and applies accent and accessibility rules.
    #[must_use]
    pub fn resolve_theme(&self, light: Theme, dark: Theme) -> Theme {
        let mut theme = if self.is_dark { dark } else { light };
        if let Some(accent) = self.accent {
            theme = theme.with_accent(accent);
        }
        if self.reduce_transparency {
            theme.surface = composite(theme.surface, theme.background);
            theme.elevated = composite(theme.elevated, theme.background);
            theme.border = composite(theme.border, theme.surface);
            theme.hover = composite(theme.hover, theme.surface);
        }
        if self.increase_contrast {
            theme.text = ensure_contrast(theme.text, theme.background, 7.0);
            theme.muted = ensure_contrast(theme.muted, theme.background, 4.5);
            theme.accent = ensure_contrast(theme.accent, theme.background, 4.5);
            theme.danger = ensure_contrast(theme.danger, theme.background, 4.5);
            theme.success = ensure_contrast(theme.success, theme.background, 4.5);
            theme.border = towards(theme.border, theme.text, 0.55);
            theme.on_accent = theme.on_accent_for();
        }
        theme
    }

    /// Synchronizes global [`horizon_tween::MotionPolicy`] reduced-motion flag with this preference.
    pub fn sync_motion_policy(&self) {
        horizon_tween::MotionPolicy::set_reduced_motion(self.reduce_motion);
    }

    /// Converts preferences to [`crate::Appearance`] suitable for [`crate::Ui::set_appearance`].
    #[must_use]
    pub fn to_ui_appearance(&self, supported: bool) -> Appearance {
        Appearance {
            dark: if supported { Some(self.is_dark) } else { None },
            accent: if supported { self.accent } else { None },
            reduce_motion: self.reduce_motion,
            reduce_transparency: self.reduce_transparency,
            increase_contrast: self.increase_contrast,
            differentiate_without_color: self.differentiate_without_color,
        }
    }

    /// Converts [`crate::Appearance`] into a concrete [`AppearancePreferences`] snapshot.
    #[must_use]
    pub fn from_ui_appearance(appearance: Appearance) -> Self {
        Self {
            is_dark: appearance.dark.unwrap_or(false),
            accent: appearance.accent,
            reduce_motion: appearance.reduce_motion,
            reduce_transparency: appearance.reduce_transparency,
            increase_contrast: appearance.increase_contrast,
            differentiate_without_color: appearance.differentiate_without_color,
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Cross-platform OS/browser appearance provider backed by `mundy` (explicit opt-in; no startup I/O).
pub struct MundyAppearanceProvider {
    prefs: Arc<RwLock<AppearancePreferences>>,
    dirty: Arc<AtomicBool>,
    notify_active: Arc<AtomicBool>,
    _subscription: mundy::Subscription,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl std::fmt::Debug for MundyAppearanceProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MundyAppearanceProvider")
            .field("prefs", &self.prefs)
            .finish_non_exhaustive()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MundyAppearanceProvider {
    /// Starts listening for OS/browser theme and accessibility preferences via `mundy`.
    #[must_use]
    pub fn start() -> Self {
        let initial = mundy_to_preferences(&mundy::Preferences::default());
        let prefs = Arc::new(RwLock::new(initial));
        let dirty = Arc::new(AtomicBool::new(false));
        let notify_active = Arc::new(AtomicBool::new(false));

        let cb_prefs = Arc::clone(&prefs);
        let cb_dirty = Arc::clone(&dirty);
        let cb_notify = Arc::clone(&notify_active);
        let interest = mundy::Interest::ColorScheme
            | mundy::Interest::AccentColor
            | mundy::Interest::Contrast
            | mundy::Interest::ReducedMotion
            | mundy::Interest::ReducedTransparency;

        let subscription = mundy::Preferences::subscribe(interest, move |system| {
            let next = mundy_to_preferences(&system);
            let mut changed = false;
            if let Ok(mut guard) = cb_prefs.write() {
                if *guard != next {
                    *guard = next;
                    changed = true;
                }
            }
            if changed {
                cb_dirty.store(true, Ordering::Release);
                if cb_notify.load(Ordering::Acquire) {
                    PlatformAppearance::poll();
                }
            }
        });

        Self {
            prefs,
            dirty,
            notify_active,
            _subscription: subscription,
        }
    }

    pub(crate) fn enable_live_notifications(&self) {
        self.notify_active.store(true, Ordering::Release);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn mundy_to_preferences(p: &mundy::Preferences) -> AppearancePreferences {
    AppearancePreferences {
        is_dark: p.color_scheme.is_dark(),
        accent: p
            .accent_color
            .0
            .map(|c| Color::rgb(c.red as f32, c.green as f32, c.blue as f32)),
        reduce_motion: p.reduced_motion.is_reduce(),
        reduce_transparency: p.reduced_transparency.is_reduce(),
        increase_contrast: p.contrast.is_more() || p.contrast.is_custom(),
        differentiate_without_color: p.contrast.is_custom(),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PlatformAppearanceProvider for MundyAppearanceProvider {
    fn is_supported(&self) -> bool {
        true
    }

    fn preferences(&self) -> AppearancePreferences {
        *self.prefs.read().expect("mundy appearance lock poisoned")
    }

    fn poll(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }
}

/// Platform appearance provider implemented by native/web/injected backends.
pub trait PlatformAppearanceProvider: Send + Sync {
    /// Whether this provider reads real host/browser preferences rather than a no-op default.
    fn is_supported(&self) -> bool {
        true
    }

    /// Current cached snapshot of system theme and accessibility preferences.
    fn preferences(&self) -> AppearancePreferences;

    /// Polls the underlying platform for changes; returns `true` if cached values changed.
    fn poll(&self) -> bool {
        false
    }
}

#[derive(Debug, Default)]
struct NoopAppearance;

impl PlatformAppearanceProvider for NoopAppearance {
    fn is_supported(&self) -> bool {
        false
    }

    fn preferences(&self) -> AppearancePreferences {
        AppearancePreferences::light_default()
    }
}

/// Injectable thread-safe appearance provider for unsupported targets, winit theme hooks, or tests.
#[derive(Debug)]
pub struct InjectableAppearance {
    prefs: RwLock<AppearancePreferences>,
    revision: AtomicU64,
    last_polled: AtomicU64,
}

impl Default for InjectableAppearance {
    fn default() -> Self {
        Self::new(AppearancePreferences::light_default())
    }
}

impl InjectableAppearance {
    #[must_use]
    pub fn new(initial: AppearancePreferences) -> Self {
        Self {
            prefs: RwLock::new(initial),
            revision: AtomicU64::new(0),
            last_polled: AtomicU64::new(0),
        }
    }

    #[must_use]
    pub fn shared(initial: AppearancePreferences) -> Arc<Self> {
        Arc::new(Self::new(initial))
    }

    /// Replaces all preferences, returning `true` when any field changed.
    pub fn set_preferences(&self, next: AppearancePreferences) -> bool {
        self.update(|prefs| *prefs = next)
    }

    pub fn set_dark(&self, is_dark: bool) -> bool {
        self.update(|prefs| prefs.is_dark = is_dark)
    }

    pub fn set_accent(&self, accent: Option<Color>) -> bool {
        self.update(|prefs| prefs.accent = accent)
    }

    pub fn set_reduce_motion(&self, reduce_motion: bool) -> bool {
        self.update(|prefs| prefs.reduce_motion = reduce_motion)
    }

    pub fn set_reduce_transparency(&self, reduce_transparency: bool) -> bool {
        self.update(|prefs| prefs.reduce_transparency = reduce_transparency)
    }

    pub fn set_increase_contrast(&self, increase_contrast: bool) -> bool {
        self.update(|prefs| prefs.increase_contrast = increase_contrast)
    }

    pub fn set_differentiate_without_color(&self, differentiate: bool) -> bool {
        self.update(|prefs| prefs.differentiate_without_color = differentiate)
    }

    /// Mutates preferences atomically; bumps internal revision only on actual value change.
    pub fn update(&self, f: impl FnOnce(&mut AppearancePreferences)) -> bool {
        let mut guard = self.prefs.write().expect("appearance lock poisoned");
        let before = *guard;
        f(&mut guard);
        if *guard != before {
            self.revision.fetch_add(1, Ordering::AcqRel);
            true
        } else {
            false
        }
    }
}

impl PlatformAppearanceProvider for InjectableAppearance {
    fn is_supported(&self) -> bool {
        true
    }

    fn preferences(&self) -> AppearancePreferences {
        *self.prefs.read().expect("appearance lock poisoned")
    }

    fn poll(&self) -> bool {
        let rev = self.revision.load(Ordering::Acquire);
        let prev = self.last_polled.swap(rev, Ordering::AcqRel);
        rev != prev
    }
}

type AppearanceListener = Arc<dyn Fn(&AppearancePreferences) + Send + Sync>;

struct AppearanceRegistry {
    provider: Arc<dyn PlatformAppearanceProvider>,
    last_snapshot: AppearancePreferences,
    revision: u64,
    next_listener_id: u64,
    listeners: BTreeMap<u64, AppearanceListener>,
}

static APPEARANCE_REGISTRY: LazyLock<Mutex<AppearanceRegistry>> = LazyLock::new(|| {
    Mutex::new(AppearanceRegistry {
        provider: Arc::new(NoopAppearance),
        last_snapshot: AppearancePreferences::light_default(),
        revision: 0,
        next_listener_id: 1,
        listeners: BTreeMap::new(),
    })
});

/// RAII subscription token for [`PlatformAppearance::subscribe`]. Unregisters on drop.
#[derive(Debug)]
pub struct AppearanceSubscription {
    id: u64,
}

impl AppearanceSubscription {
    /// Explicitly drops this subscription.
    pub fn unsubscribe(self) {}
}

impl Drop for AppearanceSubscription {
    fn drop(&mut self) {
        if let Ok(mut reg) = APPEARANCE_REGISTRY.lock() {
            reg.listeners.remove(&self.id);
        }
    }
}

/// RAII guard restoring the previous appearance provider when dropped.
pub struct ScopedAppearance {
    previous: Option<Arc<dyn PlatformAppearanceProvider>>,
}

impl Drop for ScopedAppearance {
    fn drop(&mut self) {
        if let Some(prev) = self.previous.take() {
            PlatformAppearance::register(prev);
        }
    }
}

/// Global access point for system theme and accessibility preferences (mirrors C# `PlatformAppearance`).
///
/// Defaults to a safe no-op light appearance with zero startup I/O until a host registers
/// a real or injectable provider.
pub struct PlatformAppearance;

impl PlatformAppearance {
    #[must_use]
    pub fn is_supported() -> bool {
        APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .provider
            .is_supported()
    }

    #[must_use]
    pub fn preferences() -> AppearancePreferences {
        let provider = APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .provider
            .clone();
        provider.preferences()
    }

    #[must_use]
    pub fn is_dark() -> bool {
        Self::preferences().is_dark
    }

    #[must_use]
    pub fn accent() -> Option<Color> {
        Self::preferences().accent
    }

    #[must_use]
    pub fn reduce_motion() -> bool {
        Self::preferences().reduce_motion
    }

    #[must_use]
    pub fn reduce_transparency() -> bool {
        Self::preferences().reduce_transparency
    }

    #[must_use]
    pub fn increase_contrast() -> bool {
        Self::preferences().increase_contrast
    }

    #[must_use]
    pub fn differentiate_without_color() -> bool {
        Self::preferences().differentiate_without_color
    }

    #[must_use]
    pub fn revision() -> u64 {
        APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .revision
    }

    /// Replaces the active provider and notifies listeners if preferences changed.
    pub fn register(provider: Arc<dyn PlatformAppearanceProvider>) {
        let next = provider.preferences();
        let (changed, listeners) = {
            let mut reg = APPEARANCE_REGISTRY
                .lock()
                .expect("appearance registry poisoned");
            reg.provider = provider;
            let changed = reg.last_snapshot != next;
            if changed {
                reg.last_snapshot = next;
                reg.revision = reg.revision.wrapping_add(1);
            }
            let listeners: Vec<AppearanceListener> = reg.listeners.values().cloned().collect();
            (changed, listeners)
        };
        if changed {
            for listener in listeners {
                listener(&next);
            }
        }
    }

    /// Restores the safe no-op default provider.
    pub fn reset() {
        Self::register(Arc::new(NoopAppearance));
    }

    /// Temporarily replaces the active provider until the returned guard drops.
    #[must_use]
    pub fn use_scoped(provider: Option<Arc<dyn PlatformAppearanceProvider>>) -> ScopedAppearance {
        let previous = APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .provider
            .clone();
        match provider {
            Some(next) => Self::register(next),
            None => Self::reset(),
        }
        ScopedAppearance {
            previous: Some(previous),
        }
    }

    /// Polls the registered provider and emits change notifications if preferences changed.
    pub fn poll() -> bool {
        let provider = APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .provider
            .clone();
        let provider_changed = provider.poll();
        let next = provider.preferences();
        let (changed, listeners) = {
            let mut reg = APPEARANCE_REGISTRY
                .lock()
                .expect("appearance registry poisoned");
            let changed = provider_changed || reg.last_snapshot != next;
            if changed {
                reg.last_snapshot = next;
                reg.revision = reg.revision.wrapping_add(1);
                (true, reg.listeners.values().cloned().collect::<Vec<_>>())
            } else {
                (false, Vec::new())
            }
        };
        for listener in listeners {
            listener(&next);
        }
        changed
    }

    /// Forces change re-evaluation and listener notification for the active provider.
    pub fn notify_changed() {
        let provider = APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned")
            .provider
            .clone();
        let next = provider.preferences();
        let listeners = {
            let mut reg = APPEARANCE_REGISTRY
                .lock()
                .expect("appearance registry poisoned");
            reg.last_snapshot = next;
            reg.revision = reg.revision.wrapping_add(1);
            reg.listeners.values().cloned().collect::<Vec<_>>()
        };
        for listener in listeners {
            listener(&next);
        }
    }

    /// Subscribes a thread-safe callback invoked whenever active preferences change.
    #[must_use]
    pub fn subscribe(
        callback: impl Fn(&AppearancePreferences) + Send + Sync + 'static,
    ) -> AppearanceSubscription {
        let mut reg = APPEARANCE_REGISTRY
            .lock()
            .expect("appearance registry poisoned");
        let id = reg.next_listener_id;
        reg.next_listener_id = reg.next_listener_id.wrapping_add(1).max(1);
        reg.listeners.insert(id, Arc::new(callback));
        AppearanceSubscription { id }
    }

    /// Resolves a UI [`Theme`] using current system preferences and accessibility flags.
    #[must_use]
    pub fn resolve_theme(light: Theme, dark: Theme) -> Theme {
        Self::preferences().resolve_theme(light, dark)
    }

    /// Synchronizes global tween motion policy (`MotionPolicy`) with current `reduce_motion`.
    pub fn sync_motion_policy() {
        Self::preferences().sync_motion_policy();
    }

    /// Converts current platform appearance to [`crate::Appearance`] (preserves `dark: None` when unsupported).
    #[must_use]
    pub fn ui_appearance() -> Appearance {
        Self::preferences().to_ui_appearance(Self::is_supported())
    }

    /// Applies current platform preferences directly to a [`Ui`] instance via [`Ui::set_appearance`].
    pub fn apply_to_ui(ui: &mut Ui) {
        ui.set_appearance(Self::ui_appearance());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// Explicit host opt-in: registers the cross-platform `mundy` system/browser appearance watcher.
    pub fn register_system() {
        let provider = Arc::new(MundyAppearanceProvider::start());
        Self::register(provider.clone());
        provider.enable_live_notifications();
    }

    #[cfg(target_arch = "wasm32")]
    pub fn register_web() {
        Self::register(Arc::new(super::web::WebAppearanceProvider::new()));
    }
}
