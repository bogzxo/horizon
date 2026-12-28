//! List readback trails the camera. Compare completed cuts, never two
//! adjacent frames of the same cut. Keep the first cut on a plateau.
use super::Pressure;
use horizon_core::log_warning;

#[derive(Default)]
pub(super) struct ForestPressure {
    step: u32,
    wait: u32,
    trial: Option<(u32, u32)>,
    stalled: Option<(u32, bool)>,
}

impl ForestPressure {
    // Steps 1..3 progressively relax the far groups. Step 4 selects
    // their roots. Only the last step may touch plants within 400 m.
    const ROOTS: u32 = 4;
    const EMERGENCY: u32 = 5;

    pub(super) fn code(&self) -> u32 {
        self.step + 1
    }

    pub(super) fn near(&self) -> f32 {
        if self.step == Self::EMERGENCY { 2.0 } else { 1.0 }
    }

    fn change(&mut self, step: u32) {
        self.step = step;
        self.wait = Pressure::LATE;
    }

    pub(super) fn update(&mut self, visible: u32, target: u32, used: f32) {
        let urgent = used > 0.9;
        if self.wait != 0 {
            self.wait -= 1;
            return;
        }
        if let Some((previous, count)) = self.trial.take() {
            // Ignore jitter below half a percent. A clipped count cannot
            // tell us what is behind the cap until the near cut is tried.
            if visible >= count.saturating_sub(count / 200) && !(urgent && self.step == Self::ROOTS) {
                self.change(previous);
                self.stalled = Some((count, urgent));
                return;
            }
        }
        if !urgent && self.step == Self::EMERGENCY {
            self.change(Self::ROOTS);
            return;
        }
        if !urgent && visible < target.saturating_mul(9) / 10 {
            self.stalled = None;
            if self.step != 0 {
                self.change(self.step - 1);
            }
            return;
        }
        if !urgent && visible <= target || self.step == Self::EMERGENCY {
            return;
        }
        if let Some((count, hard)) = self.stalled {
            if hard == urgent && count.abs_diff(visible) <= count / 20 {
                return;
            }
            self.stalled = None;
        }
        let next = if urgent {
            if self.step == Self::ROOTS {
                log_warning!("Forest lists {:.1}% full at the coarsest distant cut, near error doubled ({visible} visible).", used * 100.0);
                Self::EMERGENCY
            } else {
                Self::ROOTS
            }
        } else {
            (self.step + 1).min(Self::ROOTS)
        };
        if next != self.step {
            self.trial = Some((self.step, visible));
            self.change(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forest_pressure_stops_at_the_first_equal_cut_and_recovers() {
        let mut p = ForestPressure::default();
        for _ in 0..200 {
            let count = if p.step == 0 { 390_000 } else { 370_000 };
            p.update(count, 348_000, 0.75);
            assert!(p.step <= 2);
            assert_eq!(p.near(), 1.0);
        }
        assert_eq!(p.step, 1);
        for _ in 0..20 {
            p.update(80_000, 348_000, 0.25);
        }
        assert_eq!(p.step, 0);
        for _ in 0..100 {
            p.update(380_000, 348_000, 0.9);
        }
        assert_eq!(p.step, 0);
    }

    #[test]
    fn forest_pressure_requires_roots_and_real_capacity_before_near_relief() {
        let mut p = ForestPressure::default();
        p.update(490_000, 348_000, 0.94);
        assert_eq!(p.step, ForestPressure::ROOTS);
        assert_eq!(p.near(), 1.0);
        for _ in 0..=Pressure::LATE {
            p.update(486_000, 348_000, 0.93);
        }
        assert_eq!(p.near(), 2.0);
        for _ in 0..100 {
            p.update(486_000, 348_000, 0.93);
        }
        assert_eq!(p.near(), 1.0);
        for _ in 0..40 {
            p.update(90_000, 348_000, 0.3);
        }
        assert_eq!(p.step, 0);
    }
}
