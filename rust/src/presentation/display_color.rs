//! UI optical accents require an active HDR display and an end-to-end
//! extended-range presentation path. A float texture alone is insufficient.
use crate::{FramePolicy, desktop::DisplayColorInfo};
use horizon_core::Color;

/// Insert into GameEngine resources to request HDR. An explicit HORIZON_HDR
/// value overrides this request at native presenter creation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrPreference(pub bool);

impl HdrPreference {
    pub fn resolve(self, env: Option<&str>) -> bool {
        match env.map(str::trim) {
            Some(s)
                if s == "1" || s.eq_ignore_ascii_case("on") || s.eq_ignore_ascii_case("true") =>
            {
                true
            }
            Some(s)
                if s == "0" || s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("false") =>
            {
                false
            }
            _ => self.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrFallback {
    OutputUnavailable,
    DisplayInactive,
}

/// Current effective output and per-frame optical accent budget. Saving
/// energy suppresses boosts without changing the requested output mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayColorStatus {
    pub requested: bool,
    pub display: DisplayColorInfo,
    pub fallback: Option<HdrFallback>,
    pub ui_headroom: f32,
}

impl DisplayColorStatus {
    /// `extended_output` means both the compositor and the negotiated color
    /// space can carry values above SDR white to this display.
    pub fn resolve(
        requested: bool,
        reported: DisplayColorInfo,
        extended_output: bool,
        policy: FramePolicy,
    ) -> Self {
        let fallback = if !requested {
            None
        } else if !extended_output {
            Some(HdrFallback::OutputUnavailable)
        } else if !reported.is_hdr_active {
            Some(HdrFallback::DisplayInactive)
        } else {
            None
        };
        let display = if requested && extended_output {
            reported
        } else {
            DisplayColorInfo::SDR
        };
        let h = display.effective_headroom();
        let ui_headroom = if !policy.low_power && !policy.battery && h > 1.01 {
            h
        } else {
            1.
        };
        Self {
            requested,
            display,
            fallback,
            ui_headroom,
        }
    }

    pub fn emissive_boost(self, min: f32, max: f32) -> f32 {
        horizon_graphics::UiHdr::with_headroom(self.ui_headroom, || {
            horizon_graphics::UiHdr::emissive_boost(min, max)
        })
    }

    pub fn boost_rgb(self, color: Color, min: f32, max: f32) -> Color {
        horizon_graphics::UiHdr::boost_rgb(color, self.emissive_boost(min, max))
    }
}
