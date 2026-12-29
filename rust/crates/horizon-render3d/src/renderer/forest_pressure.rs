//! Observe each cut after the GPU readback has caught up. When one
//! finer cut fails, remember the cost on the safe side of the change.
//! Otherwise a stationary camera would keep trying the same full list.
use super::Pressure;
use horizon_core::log_warning;

pub(super) struct ForestPressure {
    step: u32,
    base: u8,
    wait: u8,
    trial: Option<(u32, u32, f32)>,
    floor: Option<(u32, f32)>,
    plateau: Option<u32>,
    prior: f32,
    reserve: u8,
    moved: bool,
    cautious: bool,
}

impl Default for ForestPressure {
    fn default() -> Self {
        // Start cuts and initial loading with room for incoming meshes.
        Self { step: 10, base: 0, wait: Pressure::LATE as u8, trial: None, floor: None, plateau: None, prior: 0.0, reserve: 0, moved: true, cautious: false }
    }
}

impl ForestPressure {
    // Six quarter steps adjust every plant beyond 80 m together. Further
    // steps increase near error only under actual list pressure.
    const LAST: u32 = 14;
    const MIDDLE: u32 = 6;

    pub(super) fn base(&self) -> u32 { self.base.into() }

    pub(super) fn preset(base: u32) -> Self {
        Self { step: base, base: base as u8, ..Self::default() }
    }

    pub(super) fn manual() -> f32 {
        let level = crate::trial::FOREST_CUT.get();
        if level < 0.0 { crate::trial::FOREST_FAR.get() } else { 1.0 + 0.25 * level }
    }

    pub(super) fn code(&self, manual: f32) -> u32 {
        if manual > 0.0 {
            return 1 + ((manual.clamp(1.0, 2.5) - 1.0) * 4.0).round() as u32;
        }
        self.step + 1
    }

    // A rapid turn brings the first and second batch together before
    // readback can react. Reserve a far step for this view only, even
    // with a pinned base. Never relax a stronger pressure response.
    pub(super) fn view_code(&self, manual: f32, view: &super::View3D, seconds: f64, turn_at: &mut Option<f64>) -> u32 {
        let code = self.code(manual);
        let turn = view.camera.rotation.dot(view.previous.rotation).abs();
        // A streaming retry draws the same tick with previous == current.
        // It still needs the first draw's reserve while finer pages arrive.
        if view.cut || *turn_at != Some(seconds) { *turn_at = None; }
        if !view.cut && turn < 2.5_f32.to_radians().cos() { *turn_at = Some(seconds); }
        if code <= Self::MIDDLE && turn_at.is_some() {
            code + 1
        } else {
            code
        }
    }

    pub(super) fn near(&self) -> f32 {
        match self.step {
            0..=6 => 1.0,
            7 => 1.5,
            8 => 2.0,
            9 => 2.5,
            10 => 3.0,
            11 => 4.0,
            12 => 6.0,
            13 => 12.0,
            _ => 32.0,
        }
    }

    fn change(&mut self, step: u32, visible: u32, used: f32) {
        self.step = step;
        self.wait = Pressure::LATE as u8 + 2;
        if self.near() > 1.5 {
            log_warning!("Forest near error x{}, {} visible, lists {:.1}% full.", self.near(), visible, used * 100.0);
        }
    }

    // Counts arrive several frames late. Moving past a nearby occluder
    // can put the first and second batches in the same list before the
    // next observation. Leave room for them while the camera travels.
    pub(super) fn moving(&mut self, used: f32, candidates: f32, travel: bool) {
        let growth = if self.prior > 0.0 { (used / self.prior).clamp(1.0, 1.35) } else { 1.0 };
        self.prior = used;
        self.reserve = self.reserve.saturating_sub(1);
        // A failed refinement belongs to the old pose. Flush its pending
        // samples once when translation or rotation ends. Keep any reserve
        // until the last high-pressure sample has left the readback queue.
        if !travel && self.moved {
            self.cautious = false;
            self.floor = None;
            self.plateau = None;
            self.trial = None;
            self.wait = Pressure::LATE as u8;
        }
        self.moved = travel;
        if !travel || (self.step > Self::MIDDLE && self.wait > 0) { return; }
        let predicted = used * growth.powi(Pressure::LATE as i32);
        let bound = if used >= 1.0 {
            (self.step + 1).max(Self::MIDDLE + 1).min(Self::LAST)
        } else if candidates >= 0.82 || (used > 0.55 && predicted > 0.9) {
            Self::MIDDLE
        } else if candidates >= 0.55 || (used > 0.36 && predicted > 0.8) {
            Self::MIDDLE - 2
        } else {
            return;
        };
        if self.step <= bound {
            self.reserve = 3 * Pressure::LATE as u8;
            if self.step < bound {
                self.step = bound;
                self.wait = Pressure::LATE as u8 + 2;
                self.trial = None;
                self.plateau = None;
                self.floor = None;
            }
        }
    }

    pub(super) fn update(&mut self, visible: u32, target: u32, used: f32) {
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        let hard = used > 0.9;
        if let Some((previous, count, share)) = self.trial.take() {
            if previous > self.step {
                // A refinement that still fits can stay above the target
                // when the coarser cut did not reduce the count.
                if hard || (visible > target && previous <= Self::MIDDLE && visible > count + count / 200) {
                    self.floor = Some((count, share));
                    // A multi-step probe can straddle a viable middle cut.
                    // Retry one step at a time when it did.
                    if previous > self.step + 1 { self.floor = None; self.cautious = true; }
                    self.change(previous, visible, used);
                    return;
                }
            } else if !hard && visible >= count.saturating_sub(count / 200) && used >= share - 0.005 {
                // A clipped list can hide how much work was saved.
                // Never return to a cut known to have filled a list.
                if share <= 0.9 {
                    self.plateau = Some(count);
                    self.change(previous, visible, used);
                    return;
                }
                self.floor = Some((visible, used));
            } else {
                // Coarsening during loading is not a failed refinement.
                self.floor = None;
            }
        }
        if hard || (visible > target && self.step < Self::MIDDLE) {
            if self.step == Self::LAST { return; }
            if !hard && self.plateau.is_some_and(|n| n.abs_diff(visible) < n / 10) { return; }
            self.plateau = None;
            self.trial = Some((self.step, visible, used));
            self.change(self.step + 1, visible, used);
        } else if self.reserve == 0 && self.step > self.base() && (self.step > Self::MIDDLE || visible < target.saturating_mul(9) / 10) {
            if let Some((n, share)) = self.floor {
                if visible as f32 >= n as f32 * 0.85 && used >= share * 0.85 { return; }
            }
            self.floor = None;
            self.plateau = None;
            self.trial = Some((self.step, visible, used));
            // Small settled views can release more than one emergency
            // step. Keep ordinary refinements adjacent near either limit.
            let spare = !self.moved && !self.cautious && used < 0.40 && visible < target / 2;
            let next = if spare && self.step > Self::MIDDLE {
                Self::MIDDLE.max(self.step.saturating_sub(3))
            } else if spare {
                self.step.saturating_sub(2)
            } else { self.step - 1 };
            self.change(next.max(self.base()), visible, used);
            // Once stationary, the first sample from the new cut is enough
            // to continue. A failed probe still observes the longer delay.
            if !self.moved && !self.cautious { self.wait = Pressure::LATE as u8; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_turn_reserves_one_far_step_for_just_that_view() {
        let mut view = super::super::View3D { cut: false, ..Default::default() };
        view.previous = view.camera;
        let forest = ForestPressure::preset(4);
        let mut turn_at = None;
        view.camera.rotation *= glam::Quat::from_rotation_y(4_f32.to_radians());
        assert_eq!(forest.view_code(0.0, &view, 1.0, &mut turn_at), 5);
        view.camera.rotation *= glam::Quat::from_rotation_y(3.5_f32.to_radians());
        assert_eq!(forest.view_code(0.0, &view, 1.0, &mut turn_at), 6);
        assert_eq!(forest.view_code(2.0, &view, 1.0, &mut turn_at), 6);
        assert_eq!(forest.view_code(2.5, &view, 1.0, &mut turn_at), 7);
        assert_eq!(ForestPressure::preset(8).view_code(0.0, &view, 1.0, &mut turn_at), 9);
        view.previous = view.camera;
        assert_eq!(forest.view_code(0.0, &view, 1.0, &mut turn_at), 6);
        assert_eq!(forest.view_code(0.0, &view, 1.01, &mut turn_at), 5);
        turn_at = Some(1.0);
        view.cut = true;
        assert_eq!(forest.view_code(0.0, &view, 1.0, &mut turn_at), 5);
        view.cut = false;
        view.previous = view.camera;
        assert_eq!(forest.view_code(0.0, &view, 1.0, &mut turn_at), 5);
    }

    #[test]
    fn forest_pressure_reserves_space_before_a_moving_list_overflows() {
        let mut p = ForestPressure { step: 0, ..Default::default() };
        for used in [0.31, 0.41, 0.59] { p.moving(used, 0.5, true); }
        assert_eq!(p.step, ForestPressure::MIDDLE);
        assert_eq!(p.near(), 1.0);
        for _ in 0..10 {
            p.moving(0.2, 0.3, false);
            p.update(80_000, 348_000, 0.2);
            assert_eq!(p.step, ForestPressure::MIDDLE);
        }
        for _ in 0..100 {
            p.moving(0.2, 0.3, false);
            p.update(80_000, 348_000, 0.2);
        }
        assert_eq!(p.step, 0);
    }

    #[test]
    fn forest_pressure_keeps_the_near_cut_through_two_and_a_half() {
        for step in 0..=ForestPressure::LAST {
            let p = ForestPressure { step, ..Default::default() };
            assert_eq!(p.code(0.0), step + 1);
            assert_eq!(p.near() == 1.0, step <= 6);
            for (factor, code) in [(1.0, 1), (1.5, 3), (2.0, 5), (2.5, 7)] {
                assert_eq!(p.code(factor), code);
            }
        }
    }

    #[test]
    fn forest_pressure_stops_at_the_first_equal_cut_and_recovers() {
        let mut p = ForestPressure { step: 0, ..Default::default() };
        for _ in 0..200 {
            let count = if p.step == 0 { 390_000 } else { 370_000 };
            p.update(count, 348_000, 0.75);
            assert!(p.step <= 2);
        }
        assert_eq!(p.step, 1);
        for _ in 0..100 { p.update(80_000, 348_000, 0.25); }
        assert_eq!(p.step, 0);
    }

    #[test]
    fn forest_pressure_returns_to_the_preset_when_stationary() {
        for base in [2, 4, 5, 6] {
            let mut p = ForestPressure::preset(base);
            assert_eq!(p.step, base);
            p.moving(0.95, 0.9, true);
            assert_eq!(p.step, 6);
            for frame in 0..80 {
                let visible = if p.step > base { 190_000 } else { 290_000 };
                p.moving(0.56, 0.3, false);
                p.update(visible, 348_000, 0.56);
                assert!(p.step >= base);
                if frame >= 30 { assert_eq!(p.step, base); }
            }
        }
    }

    #[test]
    fn forest_pressure_releases_old_pose_history_after_a_drive_turn_or_cut() {
        for start in [0, 1, 2, 3, 6, 10] {
            let mut p = ForestPressure { step: start, floor: Some((200_000, 0.4)), ..Default::default() };
            let mut pending = std::collections::VecDeque::new();
            for frame in 0..80 {
                pending.push_back(match p.step {
                    0 => 333_000, 1 => 266_000, 2 => 207_000, _ => 110_000,
                });
                if pending.len() > Pressure::LATE as usize {
                    let count = pending.pop_front().unwrap();
                    let share = count as f32 / 524_288.0;
                    p.moving(share, 0.3, false);
                    p.update(count, 348_000, share);
                }
                if frame >= 40 { assert_eq!(p.step, 0, "from {start} at {frame}"); }
            }
        }
    }

    #[test]
    fn forest_pressure_never_repeats_a_dropped_cut_when_settled() {
        for boundary in [0, 2, 6, 8, 11, 14] {
            let mut p = ForestPressure::default();
            let mut pending = std::collections::VecDeque::new();
            for frame in 0..500 {
                let over = p.step < boundary;
                if frame >= 200 {
                    assert!(!over, "cut {} overflows at frame {frame}", p.step);
                    assert_eq!(p.step, boundary);
                }
                pending.push_back(if over { (826_000, 1.58) } else { (280_000, 0.55) });
                if pending.len() > Pressure::LATE as usize {
                    let (count, share) = pending.pop_front().unwrap();
                    p.update(count, 348_000, share);
                }
            }
            for _ in 0..180 { p.update(25_000, 348_000, 0.1); }
            assert_eq!(p.step, 0);
        }
    }
}
