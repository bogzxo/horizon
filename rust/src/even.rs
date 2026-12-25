//! Lets a moving world look even while the display holds a game back.
//!
//! A display shows pictures at whole refreshes. A game learns how long its last frame took from when it could begin the next
//! one, which the processor makes earlier or later by a millisecond or two. A picture that is drawn for that moment shows
//! things a little too far or not far enough, though it appears at the right time, and that is seen as a tremble.
//!
//! So the picture is drawn for a clock that goes in whole refreshes. Only what lies between two steps of the physics follows
//! it. The steps, `update` and the time of the game go by the real clock, so a run stays the same to the step, and the two
//! clocks are never more than half a refresh apart.

/// The clock that pictures are drawn for.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EvenPicture {
    /// Seconds by which it is ahead of the real one.
    ahead: f64,
    /// How far the two are apart as a rule, as a part of a refresh.
    apart: f64,
    refresh: f64,
    holds: bool,
}

impl EvenPicture {
    /// Frames that come at any time lie a quarter of a refresh from the next whole one on average. So a display that waits for
    /// the game, or one that doesn't hold it back at all, comes out above the first of these and gets the real clock.
    const LET_GO: f64 = 0.2;
    const HOLD: f64 = 0.13;
    const SMOOTHING: f64 = 0.05;
    /// What is left of the distance after each frame, as no display keeps exactly to the rate it names.
    const PULL: f64 = 0.95;
    /// After more refreshes than this something held the game up, and nothing about it was even.
    const PAUSE: f64 = 8.0;

    /// Takes in a frame that began `elapsed` seconds after the last, on a display with a new picture every `refresh` seconds,
    /// or `None` while none holds the game back. Returns how many seconds later than now its picture shows the world.
    pub(crate) fn next(&mut self, elapsed: f64, refresh: Option<f64>) -> f64 {
        let Some(refresh) = refresh.filter(|refresh| refresh.is_finite() && *refresh > 0.0) else {
            *self = Self::default();
            return 0.0;
        };
        if self.refresh != refresh {
            *self = Self { refresh, apart: Self::LET_GO, ..Self::default() };
        }
        if elapsed > refresh * Self::PAUSE {
            self.ahead = 0.0;
            return 0.0;
        }
        let shown = ((elapsed - self.ahead) / refresh).round().max(1.0) * refresh;
        let ahead = (self.ahead + shown - elapsed).clamp(-refresh / 2.0, refresh / 2.0);
        self.apart += (ahead.abs() / refresh - self.apart) * Self::SMOOTHING;
        self.holds = self.apart < if self.holds { Self::LET_GO } else { Self::HOLD };
        self.ahead = ahead * Self::PULL;
        if self.holds { ahead } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: f64 = 1.0 / 165.0;

    /// The moments that pictures are drawn for, given when frames began.
    fn pictures(begins: &[f64], refresh: Option<f64>) -> Vec<f64> {
        let mut even = EvenPicture::default();
        begins.windows(2).map(|two| two[1] + even.next(two[1] - two[0], refresh)).collect()
    }

    /// The largest difference between a step and a whole number of refreshes.
    fn uneven(pictures: &[f64]) -> f64 {
        let steps = pictures.windows(2).map(|two| (two[1] - two[0]) / REFRESH);
        steps.map(|step| (step - step.round()).abs()).fold(0.0, f64::max)
    }

    /// Numbers from 0 to 1 that look like chance and are the same in every run.
    fn chance(i: usize) -> f64 {
        (i as f64 * 0.618_033_988_749).fract()
    }

    #[test]
    fn begins_that_tremble_give_even_pictures() {
        // Every third picture takes two refreshes.
        let begins: Vec<f64> = (0..2000).map(|i| ((i + i / 3) as f64 + chance(i) * 0.3) * REFRESH).collect();
        let pictures = pictures(&begins, Some(REFRESH));
        assert!(uneven(&begins[500..]) > 0.15, "{}", uneven(&begins[500..]));
        assert!(uneven(&pictures[500..]) < 0.05, "{}", uneven(&pictures[500..]));
    }

    #[test]
    fn the_two_clocks_stay_together() {
        // A display that says 165 and has 164.8, for ten minutes.
        let real = 1.0 / 164.8;
        let begins: Vec<f64> = (0..100_000).map(|i| (i as f64 + chance(i) * 0.2) * real).collect();
        let pictures = pictures(&begins, Some(REFRESH));
        let apart = begins[1..].iter().zip(&pictures).map(|(now, picture)| (picture - now).abs()).fold(0.0, f64::max);
        assert!(apart <= REFRESH / 2.0 + 1e-9, "{apart}");
        let mean = begins[1..].iter().zip(&pictures).map(|(now, picture)| picture - now).sum::<f64>() / pictures.len() as f64;
        assert!(mean.abs() < REFRESH * 0.05, "{mean}");
    }

    #[test]
    fn frames_that_come_at_any_time_are_left_alone() {
        let mut now = 0.0;
        let begins: Vec<f64> = (0..3000)
            .map(|i| {
                now += (1.0 + chance(i)) * REFRESH;
                now
            })
            .collect();
        let pictures = pictures(&begins, Some(REFRESH));
        let moved = begins[1..].iter().zip(&pictures).skip(200).filter(|(now, picture)| now != picture).count();
        assert!(moved < 150, "{moved} of 3000");
    }

    #[test]
    fn nothing_changes_without_a_display_or_after_a_pause() {
        let mut even = EvenPicture::default();
        assert_eq!(even.next(0.004, None), 0.0);
        (0..500).for_each(|_| _ = even.next(REFRESH * 1.1, Some(REFRESH)));
        assert_eq!(even.next(0.5, Some(REFRESH)), 0.0);
    }
}
