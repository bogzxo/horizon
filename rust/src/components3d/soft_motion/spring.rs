//! A damped spring in closed form. However long a tick is, it is where it would be after many short ones, and it can't blow up.

use std::f32::consts::TAU;

use glam::Vec3;

/// A spring swings at most this fast and is damped at least this much, whatever it is asked for.
const FASTEST: f32 = 24.0;
const LEAST_DAMPED: f32 = 0.05;

/// How a spring swings: hertz, and the damping ratio, of which 1 is without any swing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub hertz: f32,
    pub damping: f32,
}

impl Spring {
    pub const fn new(hertz: f32, damping: f32) -> Self {
        Self { hertz, damping }
    }

    /// Radians a second.
    pub fn turns(self) -> f32 {
        self.hertz.clamp(0.01, FASTEST) * TAU
    }

    /// Where something is after `dt` seconds that is at `at`, goes as fast as `speed` and is drawn to `goal`, and how fast it is then.
    pub fn go_on(self, [at, speed]: [Vec3; 2], goal: Vec3, dt: f32) -> [Vec3; 2] {
        let (turns, damping) = (self.turns(), self.damping.max(LEAST_DAMPED));
        let off = at - goal;
        // Close to 1 the formula for a swing would divide by nothing.
        if damping < 0.999 {
            let slows = damping * turns;
            let swings = turns * (1.0 - damping * damping).sqrt();
            let (sin, cos) = (swings * dt).sin_cos();
            let left = (-slows * dt).exp();
            let other = (speed + off * slows) / swings;
            let now = (off * cos + other * sin) * left;
            return [goal + now, (other * cos - off * sin) * swings * left - now * slows];
        }
        let left = (-turns * dt).exp();
        let other = speed + off * turns;
        let now = (off + other * dt) * left;
        [goal + now, other * left - now * turns]
    }
}

/// Goes toward a limit and never past it, without a corner. Far below the limit it changes nothing.
pub fn within(by: Vec3, limit: f32) -> Vec3 {
    if limit > 0.0 { by / (1.0 + by.length_squared() / (limit * limit)).sqrt() } else { Vec3::ZERO }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_is_at_the_same_place_however_long_the_ticks_are() {
        for damping in [0.05, 0.3, 0.7, 1.0, 1.4] {
            let spring = Spring::new(4.0, damping);
            let after = |ticks: usize| {
                let begins = [Vec3::new(0.02, 0.0, -0.01), Vec3::new(0.0, 0.5, 0.2)];
                (0..ticks).fold(begins, |now, _| spring.go_on(now, Vec3::X * 0.01, 0.5 / ticks as f32))
            };
            let (few, many) = (after(3), after(300));
            assert!(few[0].distance(many[0]) < 1e-5 && few[1].distance(many[1]) < 1e-3, "{damping}: {few:?} {many:?}");
        }
    }

    #[test]
    fn a_spring_swings_as_often_as_it_says_and_comes_to_rest() {
        let (spring, dt) = (Spring::new(4.0, 0.1), 1.0 / 1000.0);
        let (mut now, mut crossed) = ([Vec3::X, Vec3::ZERO], vec![]);
        for tick in 0..2000 {
            let next = spring.go_on(now, Vec3::ZERO, dt);
            if now[0].x > 0.0 && next[0].x <= 0.0 {
                crossed.push(tick as f32 * dt);
            }
            now = next;
        }
        let hertz = (crossed.len() - 1) as f32 / (crossed[crossed.len() - 1] - crossed[0]);
        assert!((hertz - 4.0).abs() < 0.1, "{hertz}");
        assert!(now[0].length() < 0.02, "{now:?}");
        // A stall is one long tick.
        let stalled = spring.go_on([Vec3::X, Vec3::Y * 100.0], Vec3::ZERO, 30.0);
        assert!(stalled[0].length() < 1e-6 && stalled[1].length() < 1e-4);
    }

    #[test]
    fn a_limit_is_never_passed() {
        assert!((within(Vec3::X * 0.001, 0.1).x - 0.001).abs() < 1e-6);
        assert!(within(Vec3::Y * 50.0, 0.1).length() <= 0.1);
        assert_eq!(within(Vec3::Y, 0.0), Vec3::ZERO);
    }
}
