//! The clouds, one layer that goes with the wind. The picture draws it into the sky and its shadow on the land, and both are
//! the same for everybody, because where the layer is comes from the tick.

/// Metres above the ground.
pub const HEIGHT: f32 = 1100.0;
/// Metres from a cloud to the next one, and after how many of these steps the layer repeats.
pub const CLOUD: f32 = 650.0;
pub const REPEATS: u32 = 64;
/// The number from which on there is a cloud, with a cover of 0 and of 1, and over how much more it gets its full thickness. The
/// numbers are those of `cloud_field` in clouds.wgsl.
pub const EDGE: [f32; 2] = [0.80, 0.05];
pub const SOFT: f32 = 0.16;
/// The mean and the spread of these numbers.
const FIELD: [f32; 2] = [0.5, 0.149];
/// The share of the sun that a cloud lets through.
pub const THIN: f32 = 0.12;
/// From this cover on the gaps close too, until at 1 nothing of the sun arrives.
const CLOSES: f32 = 0.85;

/// Metres a second of the layer, without wind and what a gale adds.
const CALM: f32 = 3.0;
const GALE: f32 = 22.0;

/// The clouds of one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Clouds {
    /// How much of the sky they cover, from 0 to 1.
    pub cover: f32,
    /// How dark they are, from 0 for white ones to 1 for those of a cloudburst.
    pub heavy: f32,
    /// How far the wind has brought them, in metres along x and z.
    pub gone: [f64; 2],
    /// Where the wind comes from, along x and z and of length 1. While clouds come or go there are more of them that way. All 0
    /// spreads them evenly.
    pub from: [f32; 2],
}

impl Clouds {
    /// Metres a second at which they go in a wind of this strength, from 0 to 1.
    pub fn speed(strength: f32) -> f32 {
        CALM + GALE * strength.clamp(0.0, 1.0)
    }

    /// The mean share of the sky that has a cloud, which isn't quite the cover, because clouds have soft edges.
    pub fn dense(&self) -> f32 {
        if self.cover <= 0.0 {
            return 0.0;
        }
        let edge = EDGE[0] + (EDGE[1] - EDGE[0]) * self.cover.min(1.0);
        let spread = (FIELD[1] * FIELD[1] + SOFT * SOFT * 0.05).sqrt();
        let over = (FIELD[0] - edge - SOFT * 0.5) / spread;
        0.5 * (1.0 + libm::erff(over * std::f32::consts::FRAC_1_SQRT_2))
    }

    /// The share of the sun in the gaps between them.
    pub fn gaps(&self) -> f32 {
        let part = ((self.cover - CLOSES) / (1.0 - CLOSES)).clamp(0.0, 1.0);
        1.0 - part * part * (3.0 - 2.0 * part)
    }

    /// How closed the sky is, from 0 to 1 where nothing of the sun arrives.
    pub fn closed(&self) -> f32 {
        1.0 - self.sun()
    }

    /// The share of the sun that arrives at a place on average, taken over shadows and gaps.
    pub fn sun(&self) -> f32 {
        self.gaps() * (1.0 - self.dense() * (1.0 - THIN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_clouds_leave_less_of_the_sun() {
        let of = |cover: f32| Clouds { cover, ..Default::default() };
        assert_eq!((of(0.0).sun(), of(1.0).sun()), (1.0, 0.0));
        let mut last = 1.0;
        for step in 1..=20 {
            let now = of(step as f32 / 20.0).sun();
            assert!(now < last, "{now} at {step} after {last}");
            last = now;
        }
        assert!((0.45..0.55).contains(&of(0.5).dense()));
    }
}
