//! The thermal-pressure override a program can be told to use, for checks that cannot heat a
//! machine. Mirrors C# `PlatformPower.ParseThermalOverride`, `PlatformPower.Thermal` (the
//! `HORIZON_THERMAL` variable wins over what the provider reports) and
//! `MacPower.MapThermalState`.
//!
//! Where the level goes is [`crate::FramePolicy::thermal`], which the frame pacer reads. The host
//! passes what the OS reports (if it observes that at all) through [`effective_thermal`], or a whole
//! policy through [`apply_thermal_override`], before it reads the policy. The battery and
//! low-power state have no portable source here and stay with the host's own observation.

use crate::{FramePolicy, ThermalLevel};
use std::sync::OnceLock;

/// The environment variable that forces the thermal level, 0 to 3 or a level's name.
pub const THERMAL_VARIABLE: &str = "HORIZON_THERMAL";

/// The level a `HORIZON_THERMAL` value forces: 0 to 3, or a level's name in any case (spaces
/// around it do not count); `None` for unset, empty, or anything else (signs, a number above 3,
/// a name that is not a level).
#[must_use]
pub fn parse_thermal_override(value: Option<&str>) -> Option<ThermalLevel> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return match text.parse::<u32>() {
            Ok(0) => Some(ThermalLevel::Nominal),
            Ok(1) => Some(ThermalLevel::Fair),
            Ok(2) => Some(ThermalLevel::Serious),
            Ok(3) => Some(ThermalLevel::Critical),
            _ => None,
        };
    }
    [
        ("nominal", ThermalLevel::Nominal),
        ("fair", ThermalLevel::Fair),
        ("serious", ThermalLevel::Serious),
        ("critical", ThermalLevel::Critical),
    ]
    .into_iter()
    .find(|(name, _)| text.eq_ignore_ascii_case(name))
    .map(|(_, level)| level)
}

/// The override `HORIZON_THERMAL` sets, read once for the process. Always `None` in a browser,
/// which has no environment.
#[must_use]
pub fn thermal_override() -> Option<ThermalLevel> {
    static OVERRIDE: OnceLock<Option<ThermalLevel>> = OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        #[cfg(not(target_arch = "wasm32"))]
        {
            parse_thermal_override(std::env::var(THERMAL_VARIABLE).ok().as_deref())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    })
}

/// The level in force: the override when `HORIZON_THERMAL` is set to a valid value, otherwise
/// `reported`.
#[must_use]
pub fn effective_thermal(reported: ThermalLevel) -> ThermalLevel {
    resolve_thermal(thermal_override(), reported)
}

/// [`effective_thermal`] for the policy's `thermal`.
#[must_use]
pub fn apply_thermal_override(mut policy: FramePolicy) -> FramePolicy {
    policy.thermal = effective_thermal(policy.thermal);
    policy
}

/// The override when there is one, otherwise what was reported.
#[must_use]
pub const fn resolve_thermal(forced: Option<ThermalLevel>, reported: ThermalLevel) -> ThermalLevel {
    match forced {
        Some(level) => level,
        None => reported,
    }
}

/// Maps macOS `NSProcessInfoThermalState` (0 nominal, 1 fair, 2 serious, 3 critical); anything
/// else below 0 is nominal and above 3 critical.
#[must_use]
pub const fn map_thermal_state(raw: i64) -> ThermalLevel {
    match raw {
        i64::MIN..=0 => ThermalLevel::Nominal,
        1 => ThermalLevel::Fair,
        2 => ThermalLevel::Serious,
        _ => ThermalLevel::Critical,
    }
}
