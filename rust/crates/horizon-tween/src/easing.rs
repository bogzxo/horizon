/// The curves a tween can follow from its start to its end.
/// In starts slowly, Out ends slowly, InOut does both.
/// Back overshoots and comes back, Elastic wobbles, Bounce bounces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Easing {
    #[default]
    Linear,
    InSine,
    OutSine,
    InOutSine,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InQuart,
    OutQuart,
    InOutQuart,
    InQuint,
    OutQuint,
    InOutQuint,
    InExpo,
    OutExpo,
    InOutExpo,
    InCirc,
    OutCirc,
    InOutCirc,
    InBack,
    OutBack,
    InOutBack,
    InElastic,
    OutElastic,
    InOutElastic,
    InBounce,
    OutBounce,
    InOutBounce,
}

const BACK: f32 = 1.70158;
const BACK_IN_OUT: f32 = BACK * 1.525;

impl Easing {
    /// How far along a tween is in value once it is `t` (0 to 1) along in time.
    /// Starts at 0 and ends at 1 for every curve; some leave that range in between.
    pub fn apply(self, t: f32) -> f32 {
        ease(self, t)
    }
}

/// How far along a tween is in value once it is `t` (0 to 1) along in time.
/// Starts at 0 and ends at 1 for every curve; some leave that range in between.
pub fn ease(easing: Easing, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match easing {
        Easing::Linear => t,
        Easing::InSine => 1.0 - (t * std::f32::consts::FRAC_PI_2).cos(),
        Easing::OutSine => (t * std::f32::consts::FRAC_PI_2).sin(),
        Easing::InOutSine => -((std::f32::consts::PI * t).cos() - 1.0) / 2.0,

        Easing::InQuad => power_in(t, 2),
        Easing::OutQuad => power_out(t, 2),
        Easing::InOutQuad => power_in_out(t, 2),
        Easing::InCubic => power_in(t, 3),
        Easing::OutCubic => power_out(t, 3),
        Easing::InOutCubic => power_in_out(t, 3),
        Easing::InQuart => power_in(t, 4),
        Easing::OutQuart => power_out(t, 4),
        Easing::InOutQuart => power_in_out(t, 4),
        Easing::InQuint => power_in(t, 5),
        Easing::OutQuint => power_out(t, 5),
        Easing::InOutQuint => power_in_out(t, 5),

        Easing::InExpo => {
            if t <= 0.0 {
                0.0
            } else {
                2.0f32.powf(10.0 * t - 10.0)
            }
        }
        Easing::OutExpo => {
            if t >= 1.0 {
                1.0
            } else {
                1.0 - 2.0f32.powf(-10.0 * t)
            }
        }
        Easing::InOutExpo => {
            if t <= 0.0 {
                0.0
            } else if t >= 1.0 {
                1.0
            } else if t < 0.5 {
                2.0f32.powf(20.0 * t - 10.0) / 2.0
            } else {
                (2.0 - 2.0f32.powf(-20.0 * t + 10.0)) / 2.0
            }
        }

        Easing::InCirc => 1.0 - (1.0 - t * t).sqrt(),
        Easing::OutCirc => (1.0 - (t - 1.0) * (t - 1.0)).sqrt(),
        Easing::InOutCirc => {
            if t < 0.5 {
                (1.0 - (1.0 - 4.0 * t * t).sqrt()) / 2.0
            } else {
                ((1.0 - (-2.0 * t + 2.0) * (-2.0 * t + 2.0)).sqrt() + 1.0) / 2.0
            }
        }

        Easing::InBack => (BACK + 1.0) * t * t * t - BACK * t * t,
        Easing::OutBack => 1.0 + (BACK + 1.0) * power(t - 1.0, 3) + BACK * power(t - 1.0, 2),
        Easing::InOutBack => {
            if t < 0.5 {
                (power(2.0 * t, 2) * ((BACK_IN_OUT + 1.0) * 2.0 * t - BACK_IN_OUT)) / 2.0
            } else {
                (power(2.0 * t - 2.0, 2) * ((BACK_IN_OUT + 1.0) * (t * 2.0 - 2.0) + BACK_IN_OUT)
                    + 2.0)
                    / 2.0
            }
        }

        Easing::InElastic => 1.0 - out_elastic(1.0 - t),
        Easing::OutElastic => out_elastic(t),
        Easing::InOutElastic => {
            if t < 0.5 {
                (1.0 - out_elastic(1.0 - 2.0 * t)) / 2.0
            } else {
                (1.0 + out_elastic(2.0 * t - 1.0)) / 2.0
            }
        }

        Easing::InBounce => 1.0 - out_bounce(1.0 - t),
        Easing::OutBounce => out_bounce(t),
        Easing::InOutBounce => {
            if t < 0.5 {
                (1.0 - out_bounce(1.0 - 2.0 * t)) / 2.0
            } else {
                (1.0 + out_bounce(2.0 * t - 1.0)) / 2.0
            }
        }
    }
}

fn power(t: f32, power: i32) -> f32 {
    let mut result = t;
    for _ in 1..power {
        result *= t;
    }
    result
}

fn power_in(t: f32, p: i32) -> f32 {
    power(t, p)
}

fn power_out(t: f32, p: i32) -> f32 {
    1.0 - power(1.0 - t, p)
}

fn power_in_out(t: f32, p: i32) -> f32 {
    if t < 0.5 {
        power(2.0 * t, p) / 2.0
    } else {
        1.0 - power(-2.0 * t + 2.0, p) / 2.0
    }
}

fn out_elastic(t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    2.0f32.powf(-10.0 * t) * ((t * 10.0 - 0.75) * (2.0 * std::f32::consts::PI / 3.0)).sin() + 1.0
}

fn out_bounce(mut t: f32) -> f32 {
    const N: f32 = 7.5625;
    const D: f32 = 2.75;
    if t < 1.0 / D {
        N * t * t
    } else if t < 2.0 / D {
        t -= 1.5 / D;
        N * t * t + 0.75
    } else if t < 2.5 / D {
        t -= 2.25 / D;
        N * t * t + 0.9375
    } else {
        t -= 2.625 / D;
        N * t * t + 0.984375
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_hold_for_all_easings() {
        let all = [
            Easing::Linear,
            Easing::InSine,
            Easing::OutSine,
            Easing::InOutSine,
            Easing::InQuad,
            Easing::OutQuad,
            Easing::InOutQuad,
            Easing::InCubic,
            Easing::OutCubic,
            Easing::InOutCubic,
            Easing::InQuart,
            Easing::OutQuart,
            Easing::InOutQuart,
            Easing::InQuint,
            Easing::OutQuint,
            Easing::InOutQuint,
            Easing::InExpo,
            Easing::OutExpo,
            Easing::InOutExpo,
            Easing::InCirc,
            Easing::OutCirc,
            Easing::InOutCirc,
            Easing::InBack,
            Easing::OutBack,
            Easing::InOutBack,
            Easing::InElastic,
            Easing::OutElastic,
            Easing::InOutElastic,
            Easing::InBounce,
            Easing::OutBounce,
            Easing::InOutBounce,
        ];
        for e in all {
            let a = e.apply(0.0);
            let b = e.apply(1.0);
            assert!((a - 0.0).abs() < 1e-4, "{e:?} at 0 = {a}");
            assert!((b - 1.0).abs() < 1e-4, "{e:?} at 1 = {b}");
        }
    }

    #[test]
    fn linear_is_identity() {
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            assert!((Easing::Linear.apply(t) - t).abs() < 1e-6);
        }
    }

    #[test]
    fn back_overshoots() {
        assert!(Easing::InBack.apply(1.0) <= 1.0001);
        assert!(Easing::OutBack.apply(0.0) >= -0.0001);
        // mid values overshoot outside 0..1
        assert!(Easing::OutBack.apply(0.5) > 1.0);
        assert!(Easing::InBack.apply(0.5) < 0.0);
    }

    #[test]
    fn in_out_midpoint_is_half() {
        let mids = [
            Easing::InOutSine,
            Easing::InOutQuad,
            Easing::InOutCubic,
            Easing::InOutQuart,
            Easing::InOutQuint,
            Easing::InOutExpo,
            Easing::InOutCirc,
            Easing::InOutBack,
            Easing::InOutElastic,
            Easing::InOutBounce,
        ];
        for e in mids {
            let v = e.apply(0.5);
            assert!((v - 0.5).abs() < 1e-3, "{e:?} mid={v}");
        }
    }
}
