//! Keeps the triangles of a view near `Settings3D::triangle_budget` by changing how far a cluster may be from the
//! source. It is a target and not a limit: the counts come from the GPU and are two or three frames old.

/// How much coarser a view is drawn than its settings ask for.
pub(crate) struct Budget {
    pub coarser: f32,
}

impl Default for Budget {
    fn default() -> Self {
        Self { coarser: 1.0 }
    }
}

impl Budget {
    /// More would leave nothing but the roots.
    const MOST: f32 = 64.0;
    /// Between these shares of the budget nothing changes, so a still picture comes to rest.
    const REST: std::ops::RangeInclusive<f32> = 0.9..=1.0;
    /// What it goes for, inside of `REST`.
    const AIM: f32 = 0.95;
    /// Shares of the way, in powers, that one frame takes. An error twice as large takes away half of the triangles
    /// at most in all but odd scenes, and with answers three frames old it doesn't swing up to about 0.35 for that.
    /// Finer goes slower than coarser, because too fine costs time and too coarse is only a little less sharp.
    const COARSER: f32 = 0.09;
    const FINER: f32 = 0.06;
    /// No frame changes the error by more than about an eighth.
    const STEP: f32 = 0.12;

    /// `triangles` are those of the last frame that is known, and 0 when none is. With `hold` it gets no finer:
    /// pages are still on their way, and what stands in for them has fewer triangles, or the lists are nearly full.
    pub fn update(&mut self, triangles: u32, budget: u32, hold: bool) {
        if budget == 0 {
            self.coarser = 1.0;
            return;
        }
        let share = triangles as f32 / budget as f32;
        if triangles == 0 || Self::REST.contains(&share) {
            return;
        }
        let away = (share / Self::AIM).ln();
        let step = if away > 0.0 { away * Self::COARSER } else { away * Self::FINER }.clamp(-Self::STEP, Self::STEP);
        if step > 0.0 || !hold {
            self.coarser = (self.coarser * step.exp()).clamp(1.0, Self::MOST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera that answers three frames late. `power` says how fast triangles go down as the error grows.
    struct Scene {
        budget: Budget,
        late: [u32; 3],
        power: f32,
    }

    impl Scene {
        fn new(power: f32) -> Self {
            Self { budget: Budget::default(), late: [0; 3], power }
        }
        /// Draws a view that has `full` triangles without a budget.
        fn frame(&mut self, full: f32, budget: u32) -> f32 {
            self.budget.update(self.late[0], budget, false);
            let drawn = full * self.budget.coarser.powf(-self.power);
            self.late = [self.late[1], self.late[2], drawn as u32];
            drawn
        }
    }

    #[test]
    fn a_still_view_reaches_the_budget_and_rests_there() {
        for power in [0.3, 0.5, 1.0, 2.0] {
            let mut scene = Scene::new(power);
            let drawn: Vec<f32> = (0..400).map(|_| scene.frame(800_000.0, 300_000)).collect();
            let there = drawn.iter().position(|t| *t <= 303_000.0).unwrap();
            println!("power {power}: there after {there} frames, then {:.0}", drawn[399]);
            assert!(there < 120, "{there} frames with power {power}");
            assert!(drawn[there..].iter().all(|t| (255_000.0..=303_000.0).contains(t)), "power {power}");
            assert!(drawn[300..].iter().all(|t| *t == drawn[399]), "it still moves with power {power}");
        }
    }

    #[test]
    fn a_turn_to_a_full_view_and_back_does_not_swing() {
        for power in [0.3, 0.5, 1.0] {
            let mut scene = Scene::new(power);
            // An empty street, then within half a second the whole square, and back again.
            let full = |frame: usize| {
                let turned =
                    ((frame as f32 - 100.0) / 30.0).clamp(0.0, 1.0) - ((frame as f32 - 500.0) / 30.0).clamp(0.0, 1.0);
                200_000.0 + 700_000.0 * turned
            };
            let mut errors = vec![];
            for frame in 0..900 {
                scene.frame(full(frame), 300_000);
                errors.push(scene.budget.coarser);
            }
            assert!(errors[..100].iter().all(|e| *e == 1.0), "under the budget nothing changes");
            // It goes up once and down once.
            let turns = |errors: &[f32]| {
                let steps: Vec<f32> =
                    errors.windows(2).map(|e| e[1] / e[0]).filter(|s| (s - 1.0).abs() > 0.002).collect();
                steps.windows(2).filter(|s| (s[0] > 1.0) != (s[1] > 1.0)).count()
            };
            assert_eq!(turns(&errors), 1, "power {power}");
            assert_eq!(errors[899], 1.0, "power {power}");
        }
    }

    #[test]
    fn it_never_leaves_its_range_and_can_be_turned_off() {
        let mut budget = Budget::default();
        (0..200).for_each(|_| budget.update(1_000_000, 1, false));
        assert_eq!(budget.coarser, Budget::MOST);
        budget.update(10, 1_000, true);
        assert_eq!(budget.coarser, Budget::MOST, "it waits for the pages");
        budget.update(0, 1_000, false);
        assert_eq!(budget.coarser, Budget::MOST, "no answer says nothing");
        budget.update(10, 1_000, false);
        assert!(budget.coarser < Budget::MOST);
        budget.update(10, 0, false);
        assert_eq!(budget.coarser, 1.0);
    }
}
