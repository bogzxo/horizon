//! The haptics gate and the thermal override.
//!
//! C# sources: `PlatformSharedTypesTests` (`Haptics_policy_lets_through_what_it_names`,
//! `Haptics_need_a_gesture_once_the_input_manager_says_whether_there_is_one`,
//! `Haptics_rate_limit_is_per_pattern`, `Thermal_override_parses_levels_and_ignores_the_rest`) and
//! `PlatformPowerTests` (`MacPower_MapThermalState_maps_NSProcessInfoThermalState_values`).
//!
//! Every provider here is a recorder: no vibration, notification or biometric hardware is ever
//! reached. The gate is tried as a value of its own with a clock the test moves, so no test waits and
//! none depends on the real time; the process-wide [`PlatformHaptics`] is tried once, under the
//! globals lock, and put back as it was.
//!
//! Not ported: `Haptics_testing_scope_restores_policy_hook_and_counters`. `UseForTesting` is how the
//! C# statics are swapped; a Rust test makes its own `HapticGate`, so there is nothing to restore
//! except in the one test of the global, which does it itself.

use crate::support::lock_globals;
use horizon::ThermalLevel;
use horizon::desktop::{
    HapticCapabilities, HapticGate, HapticOutcome, HapticPattern, HapticPolicy, HapticProvider,
    PlatformError, PlatformHaptics, THERMAL_VARIABLE, map_thermal_state, parse_thermal_override,
    resolve_thermal,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use HapticPattern::{Alignment, Generic, LevelChange};

#[derive(Default)]
struct Recorder {
    patterns: Mutex<Vec<HapticPattern>>,
    can: Mutex<Option<HapticCapabilities>>,
    fail: Mutex<Option<PlatformError>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn performed(&self) -> Vec<HapticPattern> {
        self.patterns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn clear(&self) {
        self.patterns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

impl HapticProvider for Recorder {
    fn capabilities(&self) -> HapticCapabilities {
        self.can
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or(HapticCapabilities::ALL)
    }

    fn perform(&self, pattern: HapticPattern) -> Result<(), PlatformError> {
        if let Some(error) = self
            .fail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(error);
        }
        self.patterns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(pattern);
        Ok(())
    }
}

/// A clock the test moves, in ticks of one millisecond.
#[derive(Clone)]
struct Ticks(Arc<AtomicU64>);

impl Ticks {
    fn at(start: u64) -> Self {
        Self(Arc::new(AtomicU64::new(start)))
    }

    fn advance(&self, by: u64) {
        self.0.fetch_add(by, Ordering::SeqCst);
    }

    fn set(&self, to: u64) {
        self.0.store(to, Ordering::SeqCst);
    }
}

/// A gate with the recorder, every pattern allowed, no gesture test, and a 50 ms limit on the test's clock.
fn gate(policy: HapticPolicy) -> (HapticGate, Arc<Recorder>, Ticks) {
    let recorder = Recorder::new();
    let ticks = Ticks::at(1_000);
    let gate = HapticGate::new();
    gate.set_provider(Some(recorder.clone()));
    gate.set_policy(policy);
    let clock = ticks.clone();
    gate.set_timing(
        Some(Arc::new(move || {
            Duration::from_millis(clock.0.load(Ordering::SeqCst))
        })),
        Duration::from_millis(50),
    );
    (gate, recorder, ticks)
}

// ---------------------------------------------------------------------------------------------------
// The policy
// ---------------------------------------------------------------------------------------------------

#[test]
fn the_policy_lets_through_what_it_names() {
    assert!(!PlatformHaptics::is_allowed(Generic, HapticPolicy::Off));
    assert!(!PlatformHaptics::is_allowed(Alignment, HapticPolicy::Off));
    assert!(!PlatformHaptics::is_allowed(Generic, HapticPolicy::Snaps));
    assert!(PlatformHaptics::is_allowed(Alignment, HapticPolicy::Snaps));
    assert!(PlatformHaptics::is_allowed(
        LevelChange,
        HapticPolicy::Snaps
    ));
    assert!(PlatformHaptics::is_allowed(Generic, HapticPolicy::All));
}

#[test]
fn each_policy_reaches_the_provider_with_the_patterns_it_allows() {
    for (policy, expected) in [
        (HapticPolicy::Off, vec![]),
        (HapticPolicy::Snaps, vec![Alignment, LevelChange]),
        (HapticPolicy::All, vec![Generic, Alignment, LevelChange]),
    ] {
        let (gate, recorder, _ticks) = gate(policy);
        gate.perform(Generic);
        gate.perform(Alignment);
        gate.perform(LevelChange);
        assert_eq!(recorder.performed(), expected, "{policy:?}");
        assert_eq!(gate.performed_total(), expected.len() as u64);
        assert_eq!(
            gate.performed_count(Generic),
            u64::from(expected.contains(&Generic))
        );
    }
}

#[test]
fn a_pulse_the_policy_refuses_says_so_and_is_neither_counted_nor_rate_limited() {
    let (gate, recorder, _ticks) = gate(HapticPolicy::Snaps);
    assert_eq!(gate.perform(Generic), HapticOutcome::PolicyDenied);
    assert!(recorder.performed().is_empty());
    assert_eq!(gate.performed_total(), 0);

    // The refusal took no slot: allowing it now plays at once, on the same tick
    gate.set_policy(HapticPolicy::All);
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
}

#[test]
fn the_policy_is_snaps_until_the_application_sets_it() {
    assert_eq!(HapticPolicy::default(), HapticPolicy::Snaps);
    assert_eq!(HapticGate::new().policy(), HapticPolicy::Snaps);
}

#[test]
fn the_patterns_keep_appkits_numbers() {
    assert_eq!(Generic as u8, 0);
    assert_eq!(Alignment as u8, 1);
    assert_eq!(LevelChange as u8, 2);
    assert_eq!(HapticPattern::ALL, [Generic, Alignment, LevelChange]);
}

// ---------------------------------------------------------------------------------------------------
// The gesture
// ---------------------------------------------------------------------------------------------------

#[test]
fn feedback_needs_a_gesture_once_the_input_says_whether_there_is_one() {
    let (gate, recorder, _ticks) = gate(HapticPolicy::All);
    let gesture = Arc::new(Mutex::new(false));
    let seen = Arc::clone(&gesture);
    gate.set_gesture_active(Some(Arc::new(move || {
        *seen.lock().unwrap_or_else(PoisonError::into_inner)
    })));

    assert_eq!(gate.perform(Alignment), HapticOutcome::NoGesture);
    assert!(recorder.performed().is_empty());
    assert_eq!(gate.performed_total(), 0);

    *gesture.lock().unwrap_or_else(PoisonError::into_inner) = true;
    assert_eq!(gate.perform(Alignment), HapticOutcome::Performed);
    assert_eq!(recorder.performed(), vec![Alignment]);
}

#[test]
fn with_no_gesture_test_every_pulse_passes_that_check() {
    let (gate, recorder, _ticks) = gate(HapticPolicy::All);
    assert!(!gate.has_gesture_test());
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
    assert_eq!(recorder.performed(), vec![Generic]);
}

#[test]
fn a_discrete_action_needs_no_gesture_but_keeps_the_policy_and_the_limit() {
    let (gate, recorder, ticks) = gate(HapticPolicy::Snaps);
    gate.set_gesture_active(Some(Arc::new(|| false)));

    assert_eq!(gate.perform(Alignment), HapticOutcome::NoGesture);
    assert_eq!(gate.perform_discrete(Alignment), HapticOutcome::Performed);
    assert_eq!(gate.perform_discrete(Generic), HapticOutcome::PolicyDenied);
    assert_eq!(gate.perform_discrete(Alignment), HapticOutcome::RateLimited);
    ticks.advance(50);
    assert_eq!(gate.perform_discrete(Alignment), HapticOutcome::Performed);
    assert_eq!(recorder.performed(), vec![Alignment, Alignment]);
}

#[test]
fn the_gesture_test_runs_outside_the_gates_lock() {
    // A test that asks the gate something would deadlock if it ran under the lock
    let (gate, _recorder, _ticks) = gate(HapticPolicy::All);
    let gate = Arc::new(gate);
    let inner = Arc::clone(&gate);
    gate.set_gesture_active(Some(Arc::new(move || {
        inner.policy() == HapticPolicy::All && inner.performed_total() == 0
    })));
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
}

// ---------------------------------------------------------------------------------------------------
// The rate limit
// ---------------------------------------------------------------------------------------------------

#[test]
fn the_rate_limit_is_per_pattern() {
    let (gate, recorder, ticks) = gate(HapticPolicy::All);
    ticks.set(10_000);

    assert_eq!(gate.perform(Alignment), HapticOutcome::Performed);
    ticks.advance(49);
    assert_eq!(gate.perform(Alignment), HapticOutcome::RateLimited);
    assert_eq!(recorder.performed().len(), 1);

    // Another pattern isn't held back by the first one's interval
    assert_eq!(gate.perform(LevelChange), HapticOutcome::Performed);
    assert_eq!(recorder.performed(), vec![Alignment, LevelChange]);

    ticks.advance(1);
    assert_eq!(gate.perform(Alignment), HapticOutcome::Performed);
    assert_eq!(gate.performed_count(Alignment), 2);
    assert_eq!(gate.performed_total(), 3);
}

#[test]
fn a_pulse_held_back_does_not_move_the_window() {
    let (gate, _recorder, ticks) = gate(HapticPolicy::All);
    assert!(gate.perform(Generic).performed());
    ticks.advance(20);
    assert_eq!(gate.perform(Generic), HapticOutcome::RateLimited);
    ticks.advance(20);
    assert_eq!(gate.perform(Generic), HapticOutcome::RateLimited);
    // 60 ms after the pulse that played, though only 20 after the last one held back
    ticks.advance(20);
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
    assert_eq!(gate.performed_count(Generic), 2);
}

#[test]
fn a_clock_that_goes_back_holds_the_pulse_as_the_csharp_gate_does() {
    let (gate, _recorder, ticks) = gate(HapticPolicy::All);
    assert!(gate.perform(Generic).performed());
    ticks.set(500);
    assert_eq!(gate.perform(Generic), HapticOutcome::RateLimited);
}

#[test]
fn no_interval_lets_every_pulse_through() {
    let (gate, recorder, ticks) = gate(HapticPolicy::All);
    let clock = ticks.clone();
    gate.set_timing(
        Some(Arc::new(move || {
            Duration::from_millis(clock.0.load(Ordering::SeqCst))
        })),
        Duration::ZERO,
    );
    for _ in 0..3 {
        assert!(gate.perform(Generic).performed());
    }
    assert_eq!(recorder.performed().len(), 3);
}

#[test]
fn the_default_limit_is_fifty_milliseconds() {
    assert_eq!(HapticGate::DEFAULT_MIN_INTERVAL, Duration::from_millis(50));
}

#[test]
fn the_real_clock_limits_a_second_pulse_straight_after_the_first() {
    let recorder = Recorder::new();
    let gate = HapticGate::new();
    gate.set_provider(Some(recorder.clone()));
    gate.set_policy(HapticPolicy::All);
    // An hour, so the check cannot fail on a slow machine: the second pulse is far inside it
    gate.set_timing(None, Duration::from_secs(3600));

    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
    assert_eq!(gate.perform(Generic), HapticOutcome::RateLimited);
    gate.reset();
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
}

#[test]
fn counters_and_the_window_can_be_reset() {
    let (gate, _recorder, _ticks) = gate(HapticPolicy::All);
    assert!(gate.perform(Generic).performed());
    assert_eq!(gate.performed_total(), 1);
    gate.reset();
    assert_eq!(gate.performed_total(), 0);
    assert!(
        gate.perform(Generic).performed(),
        "the window was forgotten"
    );
}

// ---------------------------------------------------------------------------------------------------
// Capabilities, no provider, failures
// ---------------------------------------------------------------------------------------------------

#[test]
fn with_no_provider_every_call_answers_unsupported() {
    let gate = HapticGate::new();
    assert_eq!(gate.capabilities(), HapticCapabilities::NONE);
    assert!(!gate.capabilities().any());
    for pattern in HapticPattern::ALL {
        match gate.perform(pattern) {
            HapticOutcome::Unsupported(error) => assert!(error.is_unsupported()),
            other => panic!("{pattern:?} gave {other:?}"),
        }
    }
    assert_eq!(gate.performed_total(), 0);
}

#[test]
fn a_provider_that_lacks_a_pattern_is_not_asked_for_it_and_no_slot_is_taken() {
    let (gate, recorder, _ticks) = gate(HapticPolicy::All);
    *recorder.can.lock().unwrap() = Some(HapticCapabilities {
        generic: false,
        alignment: true,
        level_change: false,
    });

    assert!(matches!(
        gate.perform(Generic),
        HapticOutcome::Unsupported(_)
    ));
    assert!(matches!(
        gate.perform(LevelChange),
        HapticOutcome::Unsupported(_)
    ));
    assert_eq!(gate.perform(Alignment), HapticOutcome::Performed);
    assert_eq!(recorder.performed(), vec![Alignment]);
    assert_eq!(gate.performed_total(), 1);
    assert!(gate.capabilities().supports(Alignment));
    assert!(!gate.capabilities().supports(Generic));
}

#[test]
fn the_policy_and_the_gesture_are_answered_before_what_the_provider_lacks() {
    let (gate, recorder, _ticks) = gate(HapticPolicy::Off);
    *recorder.can.lock().unwrap() = Some(HapticCapabilities::NONE);
    assert_eq!(gate.perform(Generic), HapticOutcome::PolicyDenied);

    gate.set_policy(HapticPolicy::All);
    gate.set_gesture_active(Some(Arc::new(|| false)));
    assert_eq!(gate.perform(Generic), HapticOutcome::NoGesture);
}

#[test]
fn a_provider_that_says_unsupported_is_unsupported_and_one_that_fails_is_a_failure() {
    let (gate, recorder, ticks) = gate(HapticPolicy::All);

    *recorder.fail.lock().unwrap() = Some(PlatformError::unsupported("haptics", "no motor"));
    assert!(matches!(
        gate.perform(Generic),
        HapticOutcome::Unsupported(_)
    ));

    ticks.advance(50);
    *recorder.fail.lock().unwrap() = Some(PlatformError::backend("haptics", "device lost"));
    assert!(matches!(gate.perform(Generic), HapticOutcome::Failed(_)));

    ticks.advance(50);
    *recorder.fail.lock().unwrap() = None;
    assert_eq!(gate.perform(Generic), HapticOutcome::Performed);
}

#[test]
fn a_provider_can_be_replaced_and_the_one_it_replaced_comes_back() {
    let (gate, first, _ticks) = gate(HapticPolicy::All);
    let second = Recorder::new();
    let replaced = gate.set_provider(Some(second.clone()));
    assert!(replaced.is_some());
    assert!(gate.perform(Generic).performed());
    assert!(first.performed().is_empty());
    assert_eq!(second.performed(), vec![Generic]);
    assert!(gate.set_provider(None).is_some());
    assert!(gate.provider().is_none());
}

// ---------------------------------------------------------------------------------------------------
// The process-wide gate
// ---------------------------------------------------------------------------------------------------

/// Takes the process-wide gate for one test and leaves it as a fresh process has it.
struct GlobalGate(std::sync::MutexGuard<'static, ()>);

impl GlobalGate {
    fn take() -> Self {
        let guard = lock_globals();
        let gate = PlatformHaptics::gate();
        assert!(gate.provider().is_none(), "another test left a provider");
        Self(guard)
    }
}

impl Drop for GlobalGate {
    fn drop(&mut self) {
        let gate = PlatformHaptics::gate();
        gate.set_provider(None);
        gate.set_policy(HapticPolicy::Snaps);
        gate.set_gesture_active(None);
        gate.set_timing(None, HapticGate::DEFAULT_MIN_INTERVAL);
        gate.reset();
    }
}

#[test]
fn the_process_wide_haptics_go_through_the_same_gate() {
    let _global = GlobalGate::take();
    assert!(!PlatformHaptics::is_supported());
    assert!(PlatformHaptics::current().is_none());
    assert!(matches!(
        PlatformHaptics::perform(Alignment),
        HapticOutcome::Unsupported(_)
    ));

    let recorder = Recorder::new();
    let ticks = Ticks::at(5);
    let clock = ticks.clone();
    PlatformHaptics::gate().set_timing(
        Some(Arc::new(move || {
            Duration::from_millis(clock.0.load(Ordering::SeqCst))
        })),
        Duration::from_millis(50),
    );
    assert!(PlatformHaptics::register(recorder.clone()).is_none());
    assert!(PlatformHaptics::is_supported());
    assert_eq!(PlatformHaptics::capabilities(), HapticCapabilities::ALL);
    assert_eq!(PlatformHaptics::policy(), HapticPolicy::Snaps);

    PlatformHaptics::set_gesture_active(Some(Arc::new(|| true)));
    assert_eq!(
        PlatformHaptics::perform(Generic),
        HapticOutcome::PolicyDenied
    );
    assert_eq!(
        PlatformHaptics::perform(Alignment),
        HapticOutcome::Performed
    );
    assert_eq!(
        PlatformHaptics::perform_discrete(Alignment),
        HapticOutcome::RateLimited
    );
    PlatformHaptics::set_policy(HapticPolicy::All);
    assert_eq!(
        PlatformHaptics::perform_discrete(Generic),
        HapticOutcome::Performed
    );
    assert_eq!(PlatformHaptics::performed_count(Alignment), 1);
    assert_eq!(PlatformHaptics::performed_total(), 2);
    assert_eq!(recorder.performed(), vec![Alignment, Generic]);
    recorder.clear();

    assert!(PlatformHaptics::unregister().is_some());
    assert!(!PlatformHaptics::is_supported());
}

// ---------------------------------------------------------------------------------------------------
// The thermal override
// ---------------------------------------------------------------------------------------------------

#[test]
fn the_thermal_override_parses_levels_and_ignores_the_rest() {
    use ThermalLevel::{Critical, Fair, Nominal, Serious};
    for (value, expected) in [
        (None, None),
        (Some(""), None),
        (Some("0"), Some(Nominal)),
        (Some("1"), Some(Fair)),
        (Some(" 2 "), Some(Serious)),
        (Some("3"), Some(Critical)),
        (Some("4"), None),
        (Some("-1"), None),
        (Some("critical"), Some(Critical)),
        (Some("hot"), None),
    ] {
        assert_eq!(parse_thermal_override(value), expected, "{value:?}");
    }
}

#[test]
fn the_override_takes_any_case_and_a_name_alone_and_nothing_with_a_sign_or_extra() {
    use ThermalLevel::{Critical, Fair, Nominal, Serious};
    for (value, expected) in [
        (Some("NOMINAL"), Some(Nominal)),
        (Some("Fair"), Some(Fair)),
        (Some("  sErIoUs\t"), Some(Serious)),
        (Some("CRITICAL"), Some(Critical)),
        (Some("00"), Some(Nominal)),
        (Some("03"), Some(Critical)),
        (Some("+3"), None),
        (Some("3.0"), None),
        (Some("2 3"), None),
        (Some("   "), None),
        (Some("99999999999999999999"), None),
        (Some("fairly"), None),
        (Some("\u{663}"), None),
    ] {
        assert_eq!(parse_thermal_override(value), expected, "{value:?}");
    }
}

#[test]
fn a_forced_level_wins_over_what_is_reported_and_none_leaves_it() {
    use ThermalLevel::{Critical, Nominal, Serious};
    assert_eq!(resolve_thermal(Some(Critical), Nominal), Critical);
    assert_eq!(resolve_thermal(Some(Nominal), Serious), Nominal);
    assert_eq!(resolve_thermal(None, Serious), Serious);
}

#[test]
fn the_variable_is_named_as_in_csharp() {
    assert_eq!(THERMAL_VARIABLE, "HORIZON_THERMAL");
}

#[test]
fn the_levels_are_ordered_as_pacing_compares_them() {
    use ThermalLevel::{Critical, Fair, Nominal, Serious};
    assert!(Nominal < Fair && Fair < Serious && Serious < Critical);
}

#[test]
fn the_mac_thermal_state_maps_and_clamps() {
    use ThermalLevel::{Critical, Fair, Nominal, Serious};
    for (raw, expected) in [
        (-1, Nominal),
        (0, Nominal),
        (1, Fair),
        (2, Serious),
        (3, Critical),
        (9, Critical),
    ] {
        assert_eq!(map_thermal_state(raw), expected, "{raw}");
    }
}
