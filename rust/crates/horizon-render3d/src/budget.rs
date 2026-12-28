//! Keeps the triangles of a view near `Settings3D::triangle_budget` by changing how far a cluster may be from the
//! source. It is a target and not a limit: the counts come from the GPU and are two or three frames old, and shapes
//! may only get so coarse that they still look like what they are. Where that isn't enough more is drawn than the budget has.
//!
//! After a jump of the camera they are of another picture. Then an estimate of the forecast counts until the first
//! answer is there, which also says how much of the estimate is really drawn and not hidden.

use crate::forecast::PER_DOUBLING;

/// Steps of the error in a [`Curve`], up to 64 times.
pub(crate) const STEPS: usize = 25;

/// How many triangles a view has when its error is 2^(step / 4) times as large as its settings ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Curve(pub [f32; STEPS]);

impl Curve {
    /// Between two steps, a line.
    fn at(&self, coarser: f32) -> f32 {
        let step = (coarser.max(1.0).log2() * PER_DOUBLING).min((STEPS - 1) as f32);
        let first = (step as usize).min(STEPS - 2);
        self.0[first] + (self.0[first + 1] - self.0[first]) * (step - first as f32)
    }

    /// The finest error with which at most `triangles` are left, or the coarsest there is.
    fn coarser_for(&self, triangles: f32) -> f32 {
        let step = self.0.iter().position(|count| *count <= triangles).unwrap_or(STEPS - 1);
        (step as f32 / PER_DOUBLING).exp2()
    }
}

/// A view that jumped, until its counts are there.
struct Ask {
    curve: Curve,
    /// Frames whose counts still are of something else.
    late: u32,
    cut: bool,
    /// The error was set for it, so counts of something else must not change it.
    waits: bool,
}

/// How much coarser a view is drawn than its settings ask for.
pub(crate) struct Budget {
    pub coarser: f32,
    /// How much of a forecast was drawn the last time. The rest was hidden, or farther than the nearest point of its
    /// mesh.
    share: f32,
    ask: Option<Ask>,
    /// The triangles the last time.
    before: u32,
    /// What `coarser` may be, see [`limit`](Self::limit).
    most: f32,
}

impl Default for Budget {
    fn default() -> Self {
        Self { coarser: 1.0, share: 1.0, ask: None, before: 0, most: Self::MOST }
    }
}

impl Budget {
    /// The end of a [`Curve`]. More would leave nothing but the roots.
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
    /// While a view fills up, the error also takes this share of the growth, in powers, before the budget is reached.
    /// From about 1 on it swings.
    const GROWTH: f32 = 0.5;
    /// No frame changes the error by more than about an eighth.
    const STEP: f32 = 0.12;
    /// Frames from a picture to its counts.
    const LATE: u32 = 4;
    /// Less of a forecast than this is drawn only while pages are missing or the camera looks at a wall.
    const LEAST: f32 = 0.05;

    /// A picture may never fall apart for the budget. `threshold_px` is the error that the settings ask for, and `bricks` says
    /// whether the scene has shapes that are made of cubes further away.
    ///
    /// A cube of a far plant is as large as the error, so one sees them as loose cubes from a few pixels on. That is why they
    /// have a limit of their own. Triangles still have their outline and their material with a larger error.
    pub fn limit(&mut self, threshold_px: f32, bricks: bool) {
        let shapes = crate::trial::MOST_PX.get();
        let pixels = if bricks { shapes.min(crate::trial::BRICK_PX.get()) } else { shapes };
        self.pixel_limit(threshold_px, pixels);
    }

    pub fn limit_for(&mut self, settings: &crate::api::Settings3D, bricks: bool) {
        if let Some(tier) = settings.vegetation {
            self.pixel_limit(settings.threshold_px, tier.brick_px);
        } else {
            self.limit(settings.threshold_px, bricks);
        }
    }

    fn pixel_limit(&mut self, threshold_px: f32, pixels: f32) {
        self.most = (pixels / threshold_px.max(1e-3)).clamp(1.0, Self::MOST);
        self.coarser = self.coarser.min(self.most);
    }

    /// How many times coarser than now a mere forecast may make the view. Forecasts count all that is in view, hidden or not, and
    /// as near as its nearest point. After a cut that said that a forest needs many times the error, and the first pictures of it
    /// were cubes although the lists had room for all of it.
    pub fn left(&self) -> f32 {
        self.most / self.coarser
    }

    /// Whether the last count was over the budget and nothing may get coarser for it. Right after a cut the counts still are of the
    /// picture before.
    pub fn is_over(&self, budget: u32) -> bool {
        let is_known = self.ask.as_ref().is_none_or(|ask| !ask.cut);
        budget > 0 && is_known && self.before > budget && self.coarser >= self.most
    }

    /// The view shows something else from the next frame on, with this many triangles. After a cut nothing is known to
    /// be hidden, and nothing of the old error matters any more.
    pub fn expect(&mut self, curve: Curve, budget: u32, cut: bool) {
        if budget == 0 {
            return;
        }
        let share = if cut { 1.0 } else { self.share };
        let needed = curve.coarser_for(budget as f32 * Self::AIM / share).min(self.most);
        let raised = needed > self.coarser;
        if cut || raised {
            self.coarser = needed;
        }
        // A camera that keeps turning must not put off the answer for ever.
        if cut || raised || self.ask.is_none() {
            self.ask = Some(Ask { curve, late: Self::LATE, cut, waits: cut || raised });
        }
    }

    /// `triangles` are those of the last frame that is known, and 0 when none is. With `hold` it gets no finer:
    /// pages are still on their way, and what stands in for them has fewer triangles, or the lists are nearly full.
    /// `lists` is how much coarser than this the view was drawn for their sake.
    pub fn update(&mut self, triangles: u32, budget: u32, hold: bool, lists: f32) {
        if budget == 0 {
            *self = Self { most: self.most, ..Self::default() };
            return;
        }
        let share = triangles as f32 / budget as f32;
        // Leaves out the first count, and what a jump changed, as the forecast has that.
        let growth = match (self.before, &self.ask) {
            (1.., None) => (triangles as f32 / self.before as f32).clamp(1.0, 1.5),
            _ => 1.0,
        };
        self.before = triangles;
        if let Some(ask) = &mut self.ask {
            ask.late = ask.late.saturating_sub(1);
            if ask.late > 0 || triangles == 0 {
                if ask.waits {
                    return;
                }
            } else if let Some(ask) = self.ask.take() {
                // With pages missing the count says little about what will be there.
                if !hold {
                    let all = ask.curve.at(self.coarser * lists).max(1.0);
                    self.share = (triangles as f32 / all).clamp(Self::LEAST, 1.0);
                }
                let needed = ask.curve.coarser_for(budget as f32 * Self::AIM / self.share).min(self.most);
                // Right after a cut nobody sees the detail change. After a turn it comes back step by step.
                let finer = ask.cut && !hold && share < *Self::REST.start();
                if share > *Self::REST.end() && needed > self.coarser || finer && needed < self.coarser {
                    self.coarser = needed;
                    return;
                }
            }
        }
        // The count is some frames old. Will it be too many if it went on growing as it did?
        let grows = growth > 1.005 && share * growth.powi(Self::LATE as i32 - 1) > 1.0;
        if triangles == 0 || Self::REST.contains(&share) && !grows {
            return;
        }
        let away = (share / Self::AIM).ln();
        let step = if grows {
            away.max(0.0) * Self::COARSER + growth.ln() * Self::GROWTH
        } else if away > 0.0 {
            away * Self::COARSER
        } else {
            away * Self::FINER
        };
        let step = step.clamp(-Self::STEP, Self::STEP);
        if step > 0.0 || !hold {
            self.coarser = (self.coarser * step.exp()).clamp(1.0, self.most);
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
            self.budget.update(self.late[0], budget, false, 1.0);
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
        (0..200).for_each(|_| budget.update(1_000_000, 1, false, 1.0));
        assert_eq!(budget.coarser, Budget::MOST);
        budget.update(10, 1_000, true, 1.0);
        assert_eq!(budget.coarser, Budget::MOST, "it waits for the pages");
        budget.update(0, 1_000, false, 1.0);
        assert_eq!(budget.coarser, Budget::MOST, "no answer says nothing");
        budget.update(10, 1_000, false, 1.0);
        assert!(budget.coarser < Budget::MOST);
        budget.update(10, 0, false, 1.0);
        assert_eq!(budget.coarser, 1.0);
    }

    /// However many triangles there are and whatever happens to the camera, no shape gets coarser than one can look at.
    #[test]
    fn no_budget_lets_shapes_fall_apart() {
        for (threshold, bricks, pixels) in [(1.0, true, 2.0), (1.0, false, 4.0), (0.7, true, 2.0), (0.7, false, 4.0), (3.0, true, 3.0)] {
            let mut budget = Budget::default();
            budget.limit(threshold, bricks);
            let most = |budget: &Budget| budget.coarser * threshold;
            for cut in [true, false] {
                budget.expect(Jumps::curve(500e6, 0.1), 3_000_000, cut);
                assert!(most(&budget) <= pixels * 1.001, "{} pixels in the first frame", most(&budget));
                assert!(most(&budget) * budget.left() <= pixels * 1.001, "a forecast may make them {} times coarser", budget.left());
                for frame in 0..400 {
                    budget.update(90_000_000 + frame * 100_000, 3_000_000, frame % 7 == 0, 1.0);
                    assert!(most(&budget) <= pixels * 1.001, "{} pixels in frame {frame}", most(&budget));
                }
            }
            assert!((most(&budget) - pixels).abs() < 1e-3, "{} of the {pixels} pixels it may have", most(&budget));
            // It goes over and says so, and comes back.
            assert!(budget.is_over(3_000_000) && !budget.is_over(0));
            (0..400).for_each(|_| budget.update(100_000, 3_000_000, false, 1.0));
            assert!(!budget.is_over(3_000_000) && budget.coarser == 1.0);
            // What was over it before a cut says nothing about the picture after it.
            (0..400).for_each(|_| budget.update(90_000_000, 3_000_000, false, 1.0));
            assert!(budget.is_over(3_000_000));
            budget.expect(Jumps::curve(500e6, 0.1), 3_000_000, true);
            assert!(!budget.is_over(3_000_000));
        }
        // A scene that gets its first plant.
        let mut budget = Budget::default();
        budget.limit(1.0, false);
        (0..400).for_each(|_| budget.update(90_000_000, 3_000_000, false, 1.0));
        budget.limit(1.0, true);
        assert_eq!(budget.coarser, 2.0);
    }

    /// What a camera sees that jumps, with counts three frames late. `hidden` is the share nobody draws.
    struct Jumps {
        budget: Budget,
        late: [u32; 3],
    }

    impl Jumps {
        const BUDGET: u32 = 6_000_000;

        fn curve(full: f32, power: f32) -> Curve {
            Curve(std::array::from_fn(|step| full * (step as f32 / PER_DOUBLING).exp2().powf(-power)))
        }

        /// The triangles of the next frame. `jump` says whether the renderer notices that the view is another one.
        fn frame(&mut self, full: f32, power: f32, seen: f32, jump: Option<bool>) -> f32 {
            self.budget.update(self.late[0], Self::BUDGET, false, 1.0);
            if let Some(cut) = jump {
                self.budget.expect(Self::curve(full, power), Self::BUDGET, cut);
            }
            let drawn = full * self.budget.coarser.powf(-power) * seen;
            self.late = [self.late[1], self.late[2], drawn as u32];
            drawn
        }
    }

    #[test]
    fn a_jump_to_a_full_view_stays_near_the_budget() {
        for power in [0.5, 1.0, 2.0] {
            for cut in [false, true] {
                let mut jumps = Jumps { budget: Budget::default(), late: [0; 3] };
                (0..60).for_each(|_| _ = jumps.frame(2e6, power, 1.0, None));
                assert_eq!(jumps.budget.coarser, 1.0);
                let drawn: Vec<f32> =
                    (0..200).map(|frame| jumps.frame(21.4e6, power, 1.0, (frame == 0).then_some(cut))).collect();
                let most = drawn.iter().copied().fold(0.0, f32::max);
                assert!(most <= 6e6, "power {power}, cut {cut}: {most} triangles");
                assert!(drawn[199] >= 4.8e6, "power {power}, cut {cut}: {} are left", drawn[199]);
                // The counts alone notice it only frames later.
                let mut late = Jumps { budget: Budget::default(), late: [0; 3] };
                let most = (0..200).map(|_| late.frame(21.4e6, power, 1.0, None)).fold(0.0, f32::max);
                assert!(most > 20e6, "power {power}: {most} triangles");
            }
        }
    }

    #[test]
    fn what_is_hidden_after_a_cut_comes_back_with_the_first_answer() {
        let mut jumps = Jumps { budget: Budget::default(), late: [0; 3] };
        // A wall hides three quarters, which the forecast can't know.
        let drawn: Vec<f32> =
            (0..200).map(|frame| jumps.frame(20e6, 1.0, 0.25, (frame == 0).then_some(true))).collect();
        assert!(drawn[0] < 2e6, "the first frame is careful");
        assert!(drawn[..=Budget::LATE as usize + 1].last().unwrap() >= &4e6, "{:?}", &drawn[..8]);
        assert!(drawn.iter().all(|triangles| *triangles <= 6e6));
        // The next turn knows it.
        let error = jumps.budget.coarser;
        jumps.frame(20e6, 1.0, 0.25, Some(false));
        assert_eq!(jumps.budget.coarser, error);
    }

    #[test]
    fn a_camera_that_jumps_every_frame_keeps_its_budget() {
        let mut jumps = Jumps { budget: Budget::default(), late: [0; 3] };
        let (mut over, mut sum) = (0, 0.0);
        for frame in 0..600 {
            // Through a forest and over a hill, with half of everything hidden.
            let full = 14e6 + 12e6 * (frame as f32 / 40.0).sin();
            let drawn = jumps.frame(full, 1.0, 0.5, Some(false));
            over += usize::from(drawn > 6.6e6);
            sum += drawn.min(full * 0.5) / (full * 0.5).min(6e6);
        }
        assert_eq!(over, 0);
        assert!(sum / 600.0 > 0.6, "only {:.2} of what is allowed is drawn", sum / 600.0);
    }

    #[test]
    fn missing_pages_say_nothing_about_a_view() {
        let mut budget = Budget::default();
        let curve = Jumps::curve(24e6, 1.0);
        budget.expect(curve, Jumps::BUDGET, true);
        let careful = budget.coarser;
        (0..Budget::LATE).for_each(|_| budget.update(50_000, Jumps::BUDGET, true, 1.0));
        assert_eq!((budget.coarser, budget.share), (careful, 1.0));
        budget.expect(curve, 0, true);
        assert_eq!(budget.coarser, careful, "without a budget nothing is expected");
    }

    #[test]
    fn a_curve_is_read_between_its_steps() {
        let curve = Jumps::curve(8e6, 1.0);
        assert_eq!([curve.at(0.5), curve.at(1.0), curve.at(2.0), curve.at(1e9)], [8e6, 8e6, 4e6, 8e6 / Budget::MOST]);
        assert!((curve.at(1.09) - 8e6 / 1.09).abs() < 1e5);
        assert_eq!([curve.coarser_for(8e6), curve.coarser_for(4e6), curve.coarser_for(1.0)], [1.0, 2.0, Budget::MOST]);
    }

    #[test]
    fn a_view_that_fills_up_is_met_on_the_way() {
        for (power, frames, most) in
            [(0.5, 15, 2.2), (0.5, 60, 1.5), (1.0, 15, 1.7), (1.0, 60, 1.3), (2.0, 15, 1.3), (2.0, 60, 1.15)]
        {
            let mut jumps = Jumps { budget: Budget::default(), late: [0; 3] };
            (0..30).for_each(|_| _ = jumps.frame(4e6, power, 1.0, None));
            // From under the trees to a view over the forest, with no single step large enough for a forecast.
            let full = |frame: usize| 4e6 + 17e6 * (frame as f32 / frames as f32).min(1.0);
            let drawn: Vec<f32> = (0..400).map(|frame| jumps.frame(full(frame), power, 1.0, None)).collect();
            let peak = drawn.iter().copied().fold(0.0, f32::max) / Jumps::BUDGET as f32;
            println!("power {power} in {frames} frames: {peak:.2} times the budget");
            assert!(peak <= most, "power {power} in {frames} frames: {peak:.2} times the budget");
            assert!((0.85..=1.01).contains(&(drawn[399] / Jumps::BUDGET as f32)));
            assert!(drawn[300..].iter().all(|triangles| *triangles == drawn[399]), "it still moves with power {power}");
        }
    }
}
