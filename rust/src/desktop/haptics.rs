//! Tactile feedback behind a gate: the application's policy, a gesture, and a rate limit per
//! pattern. Mirrors C# `Horizon.Platform.PlatformHaptics`, `IPlatformHaptics`, `HapticPattern` and
//! `HapticPolicy`.
//!
//! Nothing here reaches hardware by itself. A host registers a [`HapticProvider`]
//! ([`PlatformHaptics::register`]); without one every call answers
//! [`HapticOutcome::Unsupported`]. A browser provider ([`BrowserHaptics`], `navigator.vibrate`) is
//! in this crate and is never registered unless the host asks. Windows' `InputHapticsManager` and
//! AppKit's `NSHapticFeedbackManager` have no safe route in this workspace's dependencies, so a
//! host that has them (through its own bindings) registers them the same way.
//!
//! Every pulse goes through [`HapticGate`], in the C# order: a provider is there, the
//! [`HapticPolicy`] allows the pattern, a gesture is in progress (for [`PlatformHaptics::perform`];
//! [`PlatformHaptics::perform_discrete`] skips this), the provider supports the pattern, and the same
//! pattern was not performed in the last 50 ms on a monotonic clock. [`HapticGate`] is also a value
//! of its own, with its own provider, clock and counters, so it can be tried without the process-wide
//! one.

use super::error::PlatformError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Tactile feedback patterns. The numbers match AppKit's `NSHapticFeedbackPattern`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HapticPattern {
    /// General-purpose feedback for discrete UI actions.
    Generic = 0,
    /// A subtle snap when aligning guides, dividers, or scroll detents.
    Alignment = 1,
    /// Stepped feedback when crossing discrete levels such as zoom or slider stops.
    LevelChange = 2,
}

impl HapticPattern {
    pub const ALL: [Self; 3] = [Self::Generic, Self::Alignment, Self::LevelChange];

    const fn index(self) -> usize {
        self as usize
    }
}

/// Which haptic pulses are let through to the hardware, from the application's setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HapticPolicy {
    /// None.
    Off,
    /// Only [`HapticPattern::Alignment`] and [`HapticPattern::LevelChange`], the snaps and detents.
    #[default]
    Snaps,
    /// Every pattern.
    All,
}

impl HapticPolicy {
    /// Whether `pattern` is let through under this policy.
    #[must_use]
    pub const fn allows(self, pattern: HapticPattern) -> bool {
        match self {
            Self::All => true,
            Self::Snaps => matches!(
                pattern,
                HapticPattern::Alignment | HapticPattern::LevelChange
            ),
            Self::Off => false,
        }
    }
}

/// What a [`HapticProvider`] can play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HapticCapabilities {
    pub generic: bool,
    pub alignment: bool,
    pub level_change: bool,
}

impl HapticCapabilities {
    pub const NONE: Self = Self {
        generic: false,
        alignment: false,
        level_change: false,
    };
    pub const ALL: Self = Self {
        generic: true,
        alignment: true,
        level_change: true,
    };

    #[must_use]
    pub const fn supports(self, pattern: HapticPattern) -> bool {
        match pattern {
            HapticPattern::Generic => self.generic,
            HapticPattern::Alignment => self.alignment,
            HapticPattern::LevelChange => self.level_change,
        }
    }

    /// Whether any pattern can be played.
    #[must_use]
    pub const fn any(self) -> bool {
        self.generic || self.alignment || self.level_change
    }
}

/// A platform's haptic hardware. Calls come from any thread. The gate has been passed by the time
/// [`Self::perform`] is called; a provider answers [`PlatformError::Unsupported`] for what it lacks.
pub trait HapticProvider: Send + Sync {
    fn capabilities(&self) -> HapticCapabilities;
    fn perform(&self, pattern: HapticPattern) -> Result<(), PlatformError>;
}

/// What became of a request for a pulse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HapticOutcome {
    /// The pulse passed the gate and the provider played it.
    Performed,
    /// The application's [`HapticPolicy`] does not let the pattern through.
    PolicyDenied,
    /// No pointer or trackpad gesture is in progress.
    NoGesture,
    /// The same pattern was performed less than [`HapticGate::DEFAULT_MIN_INTERVAL`] ago.
    RateLimited,
    /// There is no provider, or it cannot play the pattern.
    Unsupported(PlatformError),
    /// The provider tried and failed.
    Failed(PlatformError),
}

impl HapticOutcome {
    #[must_use]
    pub const fn performed(&self) -> bool {
        matches!(self, Self::Performed)
    }
}

type GestureTest = Arc<dyn Fn() -> bool + Send + Sync>;
type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

struct GateState {
    provider: Option<Arc<dyn HapticProvider>>,
    policy: HapticPolicy,
    gesture: Option<GestureTest>,
    clock: Option<Clock>,
    min_interval: Duration,
    last: [Option<Duration>; 3],
    performed: [u64; 3],
}

impl GateState {
    const fn new() -> Self {
        Self {
            provider: None,
            policy: HapticPolicy::Snaps,
            gesture: None,
            clock: None,
            min_interval: HapticGate::DEFAULT_MIN_INTERVAL,
            last: [None; 3],
            performed: [0; 3],
        }
    }
}

/// A provider, a policy, a gesture test, a rate limit and counters. [`PlatformHaptics`] is the
/// process-wide one.
pub struct HapticGate {
    state: Mutex<GateState>,
}

impl Default for HapticGate {
    fn default() -> Self {
        Self::new()
    }
}

impl HapticGate {
    /// The least time between two pulses of the same pattern; more than one in that time is one felt.
    pub const DEFAULT_MIN_INTERVAL: Duration = Duration::from_millis(50);

    /// A gate with no provider, [`HapticPolicy::Snaps`], no gesture test (every pulse passes that
    /// check), the 50 ms limit and the real clock.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(GateState::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes `provider` the one that plays pulses, returning the one it replaced.
    pub fn set_provider(
        &self,
        provider: Option<Arc<dyn HapticProvider>>,
    ) -> Option<Arc<dyn HapticProvider>> {
        std::mem::replace(&mut self.lock().provider, provider)
    }

    #[must_use]
    pub fn provider(&self) -> Option<Arc<dyn HapticProvider>> {
        self.lock().provider.clone()
    }

    /// What the provider can play, nothing without one.
    #[must_use]
    pub fn capabilities(&self) -> HapticCapabilities {
        self.provider()
            .map_or(HapticCapabilities::NONE, |p| p.capabilities())
    }

    pub fn set_policy(&self, policy: HapticPolicy) {
        self.lock().policy = policy;
    }

    #[must_use]
    pub fn policy(&self) -> HapticPolicy {
        self.lock().policy
    }

    /// Sets the test that says whether a pointer or trackpad gesture is in progress (a button
    /// down, or a trackpad phase in the last moment), which the input handling provides.
    /// [`Self::perform`] skips feedback while it answers `false`. `None`, as it is until something
    /// sets it, lets every pulse through this check.
    pub fn set_gesture_active(&self, test: Option<GestureTest>) {
        self.lock().gesture = test;
    }

    #[must_use]
    pub fn has_gesture_test(&self) -> bool {
        self.lock().gesture.is_some()
    }

    /// Replaces the monotonic clock (time since any fixed start) and the least interval between
    /// two pulses of one pattern. `None` for the clock goes back to the real one.
    pub fn set_timing(&self, clock: Option<Clock>, min_interval: Duration) {
        let mut state = self.lock();
        state.clock = clock;
        state.min_interval = min_interval;
    }

    /// Forgets when each pattern was last performed and the counters.
    pub fn reset(&self) {
        let mut state = self.lock();
        state.last = [None; 3];
        state.performed = [0; 3];
    }

    /// Performs a pulse if the gate lets it through: the policy allows the pattern, a gesture is in
    /// progress, and the same pattern was not performed in the last interval. From any thread.
    pub fn perform(&self, pattern: HapticPattern) -> HapticOutcome {
        self.perform_with(pattern, true)
    }

    /// Performs feedback for a discrete action, such as a drawer landing after the pointer has been
    /// released or after a keyboard shortcut. Same availability, policy and rate limit as
    /// [`Self::perform`], no gesture needed.
    pub fn perform_discrete(&self, pattern: HapticPattern) -> HapticOutcome {
        self.perform_with(pattern, false)
    }

    fn perform_with(&self, pattern: HapticPattern, require_gesture: bool) -> HapticOutcome {
        let (provider, policy, gesture) = {
            let state = self.lock();
            (
                state.provider.clone(),
                state.policy,
                if require_gesture {
                    state.gesture.clone()
                } else {
                    None
                },
            )
        };
        let Some(provider) = provider else {
            return HapticOutcome::Unsupported(PlatformError::unsupported(
                "haptics",
                "no haptics provider on this platform",
            ));
        };
        if !policy.allows(pattern) {
            return HapticOutcome::PolicyDenied;
        }
        // The test runs outside the lock: it reads the input state and may call back in.
        if gesture.is_some_and(|active| !active()) {
            return HapticOutcome::NoGesture;
        }
        if !provider.capabilities().supports(pattern) {
            return HapticOutcome::Unsupported(PlatformError::unsupported(
                "haptic pattern",
                "the provider cannot play this pattern",
            ));
        }
        if !self.try_consume(pattern) {
            return HapticOutcome::RateLimited;
        }
        match provider.perform(pattern) {
            Ok(()) => HapticOutcome::Performed,
            Err(error) if error.is_unsupported() => HapticOutcome::Unsupported(error),
            Err(error) => HapticOutcome::Failed(error),
        }
    }

    /// Takes the pattern's slot unless one was taken less than the interval ago, counting the
    /// pulse that is let through.
    fn try_consume(&self, pattern: HapticPattern) -> bool {
        let clock = self.lock().clock.clone();
        // Read outside the lock, as a test clock may be anything.
        let now = clock.map_or_else(real_now, |read| read());
        let mut state = self.lock();
        let index = pattern.index();
        if let Some(previous) = state.last[index]
            && now.saturating_sub(previous) < state.min_interval
        {
            return false;
        }
        state.last[index] = Some(now);
        state.performed[index] += 1;
        true
    }

    /// How many pulses of `pattern` passed the gate and reached the provider since the start, a
    /// debug counter.
    #[must_use]
    pub fn performed_count(&self, pattern: HapticPattern) -> u64 {
        self.lock().performed[pattern.index()]
    }

    /// The same for every pattern together.
    #[must_use]
    pub fn performed_total(&self) -> u64 {
        self.lock().performed.iter().sum()
    }
}

/// Monotonic time since the first pulse was asked for (`web_time`, so it runs in a browser).
fn real_now() -> Duration {
    use std::sync::OnceLock;
    use web_time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

static GLOBAL: HapticGate = HapticGate::new();

/// Global access point for the active [`HapticProvider`]: none until a platform package or the
/// host registers one. See [`HapticGate`] for the rules every pulse goes through.
pub struct PlatformHaptics;

impl PlatformHaptics {
    /// The process-wide gate.
    #[must_use]
    pub fn gate() -> &'static HapticGate {
        &GLOBAL
    }

    /// Registers the provider (replacing any), returning the one it replaced.
    pub fn register(provider: Arc<dyn HapticProvider>) -> Option<Arc<dyn HapticProvider>> {
        GLOBAL.set_provider(Some(provider))
    }

    pub fn unregister() -> Option<Arc<dyn HapticProvider>> {
        GLOBAL.set_provider(None)
    }

    #[must_use]
    pub fn current() -> Option<Arc<dyn HapticProvider>> {
        GLOBAL.provider()
    }

    #[must_use]
    pub fn capabilities() -> HapticCapabilities {
        GLOBAL.capabilities()
    }

    /// Whether any pattern can be played here.
    #[must_use]
    pub fn is_supported() -> bool {
        GLOBAL.capabilities().any()
    }

    #[must_use]
    pub fn policy() -> HapticPolicy {
        GLOBAL.policy()
    }

    /// Set from the application's setting; [`HapticPolicy::Snaps`] until it is.
    pub fn set_policy(policy: HapticPolicy) {
        GLOBAL.set_policy(policy);
    }

    /// Whether `pattern` is let through under `policy`.
    #[must_use]
    pub const fn is_allowed(pattern: HapticPattern, policy: HapticPolicy) -> bool {
        policy.allows(pattern)
    }

    /// Set by the input handling: whether a pointer or trackpad gesture is in progress.
    pub fn set_gesture_active(test: Option<GestureTest>) {
        GLOBAL.set_gesture_active(test);
    }

    pub fn perform(pattern: HapticPattern) -> HapticOutcome {
        GLOBAL.perform(pattern)
    }

    pub fn perform_discrete(pattern: HapticPattern) -> HapticOutcome {
        GLOBAL.perform_discrete(pattern)
    }

    #[must_use]
    pub fn performed_count(pattern: HapticPattern) -> u64 {
        GLOBAL.performed_count(pattern)
    }

    #[must_use]
    pub fn performed_total() -> u64 {
        GLOBAL.performed_total()
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::BrowserHaptics;

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{HapticCapabilities, HapticPattern, HapticProvider};
    use crate::desktop::PlatformError;
    use js_sys::{Array, Function, Reflect};
    use wasm_bindgen::{JsCast, JsValue};

    /// `navigator.vibrate`, the web's only haptics. A browser allows it after the person has
    /// touched the page and has no vibration motor on most computers (and none on iOS), so
    /// [`Self::new`] says whether the call exists, not whether anything will be felt. It keeps no
    /// handle, the call is looked up each time. Opt in with [`super::PlatformHaptics::register`];
    /// nothing registers it.
    #[derive(Debug)]
    pub struct BrowserHaptics(());

    impl BrowserHaptics {
        /// Whether this page's `navigator` has `vibrate`.
        pub fn new() -> Result<Self, PlatformError> {
            lookup().map(|_| Self(())).ok_or(PlatformError::unsupported(
                "browser haptics",
                "navigator.vibrate isn't available in this browser",
            ))
        }

        /// The pulse in milliseconds, on then off then on.
        fn pulse(pattern: HapticPattern) -> &'static [u32] {
            match pattern {
                HapticPattern::Generic => &[12],
                HapticPattern::Alignment => &[8],
                HapticPattern::LevelChange => &[8, 24, 8],
            }
        }
    }

    fn lookup() -> Option<(JsValue, Function)> {
        let window = web_sys::window()?;
        let navigator = Reflect::get(&window, &JsValue::from_str("navigator")).ok()?;
        let vibrate = Reflect::get(&navigator, &JsValue::from_str("vibrate"))
            .ok()?
            .dyn_into::<Function>()
            .ok()?;
        Some((navigator, vibrate))
    }

    impl HapticProvider for BrowserHaptics {
        fn capabilities(&self) -> HapticCapabilities {
            if lookup().is_some() {
                HapticCapabilities::ALL
            } else {
                HapticCapabilities::NONE
            }
        }

        fn perform(&self, pattern: HapticPattern) -> Result<(), PlatformError> {
            let (navigator, vibrate) = lookup().ok_or(PlatformError::unsupported(
                "browser haptics",
                "navigator.vibrate isn't available in this browser",
            ))?;
            let pulse: Array = Self::pulse(pattern)
                .iter()
                .map(|ms| JsValue::from_f64(f64::from(*ms)))
                .collect();
            match vibrate.call1(&navigator, &pulse) {
                Ok(accepted) if accepted.as_bool() == Some(false) => Err(PlatformError::backend(
                    "browser haptics",
                    "the browser blocked vibration. It requires a touch on the page first",
                )),
                Ok(_) => Ok(()),
                Err(error) => Err(PlatformError::backend(
                    "browser haptics",
                    format!("{error:?}"),
                )),
            }
        }
    }
}
