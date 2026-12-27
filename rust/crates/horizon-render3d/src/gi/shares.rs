//! The parts that the light of the probes is kept in, and what each of them counts for in a frame.
//!
//! What a probe finds is a sum over the sources, and colour by colour each source is a mere factor in it. So the light of every
//! source is found once, as if it had a fixed strength, and a frame multiplies and adds. Clouds, a flash, a red sun and a power
//! cut are other factors, and no probe is drawn for them.

use horizon_nanite::gpu::{GpuEnvironment, SKY_ATMOSPHERE, SKY_COLOR, SKY_COLOR_SHIFT};

use super::work::light_of;
use crate::LightShares;

/// A number for each part, in the order of the layers of the image.
pub type Parts = [f32; PARTS];
pub const PARTS: usize = 4;
/// Lamps and all that glows. They are kept as they are.
pub const LAMPS: usize = 0;
pub const SUN: usize = 1;
pub const SKY: usize = 2;
/// What surfaces outside of all volumes send back of the ambient light.
pub const AMBIENT: usize = 3;

/// Lux of each colour of the sun that its part is kept for, and that of the sky it makes.
const FULL_SUN: f32 = 100_000.0;
/// The strength of a plain sky and the ambient light that their parts are kept for. With 1 the last bounces would be so dark that
/// half floats have few bits left for them.
const FULL_SKY: f32 = 1_000.0;
/// A change below this part of the fixed strength is none, however dark all of that light is. Without it a lamp two rooms away
/// would have its probes drawn again and again.
const NOTHING: f32 = 1.0e-5;
/// The same for lamps, in the unit of `Probe::light`.
const NO_LAMP: f32 = 0.01;
/// Lux that a round may still take away from a part. Two or three times as much is left over then, which nobody sees beside a candle.
const LEFT_OVER: f32 = 0.05;
/// A factor that changes by a larger part of itself in a frame is seen as a step where some pixels still have the light of before.
const STEP: f32 = 0.005;
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Which parts there are, a bit for each. One that is there once stays as long as the volumes do, also with a factor of 0, and is
/// lit along with the others. So the light of a sun that comes back is never an old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held(u32);

impl Default for Held {
    fn default() -> Self {
        Self(1 << LAMPS)
    }
}

impl Held {
    /// Those that this light needs.
    pub fn by(environment: &GpuEnvironment) -> Self {
        let has_sun = shines(environment.sun_color);
        let has_sky = match environment.flags & 3 {
            SKY_ATMOSPHERE => has_sun,
            SKY_COLOR => environment.sky_intensity > 0.0 && environment.flags >> SKY_COLOR_SHIFT != 0,
            _ => false,
        };
        let is = |part: usize, there: bool| u32::from(there) << part;
        Self(is(LAMPS, true) | is(SUN, has_sun) | is(SKY, has_sky) | is(AMBIENT, shines(environment.ambient)))
    }
    pub fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub fn has(self, part: usize) -> bool {
        self.0 >> part & 1 != 0
    }
    pub fn all(self) -> impl Iterator<Item = usize> {
        (0..PARTS).filter(move |part| self.has(*part))
    }
    /// The layer that a part has in the image. Those that aren't held have none.
    pub fn layer(self, part: usize) -> usize {
        (self.0 & ((1 << part) - 1)).count_ones() as usize
    }
    pub fn layers(self) -> u32 {
        self.0.count_ones()
    }
    pub fn bits(self) -> u32 {
        self.0
    }
    /// From the word of a file. `None` if it has no lamps or a part that nobody knows.
    pub fn from_bits(bits: u32) -> Option<Self> {
        (bits & 1 << LAMPS != 0 && bits >> PARTS == 0).then_some(Self(bits))
    }

    /// The surroundings with the strengths that the parts are kept for. The faces of the probes are lit by them, and a file is
    /// found by them. What isn't the same in both of two worlds has the probes drawn again.
    pub fn fixed(self, environment: &GpuEnvironment) -> GpuEnvironment {
        let all_or_none = |part: usize, full: f32| [if self.has(part) { full } else { 0.0 }; 3];
        let own = light_of(environment);
        GpuEnvironment {
            sun_color: all_or_none(SUN, FULL_SUN),
            ambient: all_or_none(AMBIENT, FULL_SKY),
            // The ground below an atmosphere is lit by the sun and doesn't follow this, so there it is no factor.
            sky_intensity: match environment.flags & 3 {
                SKY_ATMOSPHERE => own.sky_intensity,
                _ => all_or_none(SKY, FULL_SKY)[0],
            },
            ..own
        }
    }

    /// Of the surroundings those that light one part. The numbers of the sky are taken care of by [`crate::capture`].
    pub fn only(part: usize, fixed: &GpuEnvironment) -> GpuEnvironment {
        let of = |own: usize, light: [f32; 3]| if part == own { light } else { [0.0; 3] };
        GpuEnvironment { sun_color: of(SUN, fixed.sun_color), ambient: of(AMBIENT, fixed.ambient), ..*fixed }
    }

    /// Whether the light of a probe is still on its way, by its parts, how much they changed, and those of the brightest probe. Each
    /// is measured against its own kind. Beside the sun every lamp would seem to be settled, and at night it would be wrong.
    ///
    /// Light that gets less, as in a room whose door has shut, is measured against nothing but itself. What is left of the daylight would
    /// be little beside the street and much beside the lamp in the room, and it would stay there for good.
    pub fn is_unsettled(self, environment: &GpuEnvironment, light: &Parts, change: &Parts, most: &Parts, small: [f32; 2]) -> bool {
        let least = least_change(environment);
        self.all().any(|part| {
            let others = if change[part] < 0.0 { LEFT_OVER } else { (most[part] * small[1]).max(least[part]) };
            change[part].abs() > (light[part] * small[0]).max(others)
        })
    }
}

fn shines(color: [f32; 3]) -> bool {
    color.iter().any(|&light| light > 0.0)
}

fn least_change(environment: &GpuEnvironment) -> Parts {
    let sky = if environment.flags & 3 == SKY_ATMOSPHERE { FULL_SUN } else { FULL_SKY };
    [NO_LAMP, FULL_SUN * NOTHING, sky * NOTHING, FULL_SKY * NOTHING]
}

/// What each colour of each part is multiplied by in a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Factors(pub [[f32; 3]; PARTS]);

impl Factors {
    /// All light as it was found.
    pub const ONE: Self = Self([[1.0; 3]; PARTS]);

    pub fn of(environment: &GpuEnvironment, shares: &LightShares) -> Self {
        let by = |color: [f32; 3], full: f32, share: [f32; 3]| [0, 1, 2].map(|i| (color[i] / full * share[i]).max(0.0));
        let sky = match environment.flags & 3 {
            SKY_ATMOSPHERE => by(environment.sun_color, FULL_SUN, shares.sky),
            SKY_COLOR => by([environment.sky_intensity; 3], FULL_SKY, shares.sky),
            _ => [0.0; 3],
        };
        Self([
            [shares.lamps.max(0.0); 3],
            by(environment.sun_color, FULL_SUN, shares.sun),
            sky,
            by(environment.ambient, FULL_SKY, shares.sky),
        ])
    }

    /// How bright a probe is with all its parts, as if each were white.
    pub fn sum(&self, light: &Parts) -> f32 {
        let brightness = |factor: &[f32; 3]| factor.iter().zip(LUMA).map(|(factor, luma)| factor * luma).sum::<f32>();
        self.0.iter().zip(light).map(|(factor, light)| brightness(factor) * light).sum()
    }

    /// How bright the sun, the sky and the ambient light are together, without lamps.
    pub fn outdoors(&self) -> f32 {
        self.sum(&[0.0, 1.0, 1.0, 1.0])
    }

    /// How much each part counts beside the one that counts most, a byte for each.
    pub fn bytes(&self) -> u32 {
        let counts: [f32; PARTS] = std::array::from_fn(|part| self.sum(&std::array::from_fn(|other| f32::from(u8::from(other == part)))));
        let most = counts.into_iter().fold(1.0e-9, f32::max);
        u32::from_le_bytes(counts.map(|count| (count / most * 255.0).round() as u8))
    }

    /// The colour that a probe's light has from what shines, as bright as that light.
    pub fn color(&self, light: &Parts) -> glam::Vec3 {
        self.0.iter().zip(light).map(|(factor, light)| glam::Vec3::from(*factor) * *light).sum()
    }

    /// Whether light has changed so much since `before` that all pixels need the new one in this frame.
    pub fn is_step(&self, before: &Self) -> bool {
        self.is_apart(before, STEP)
    }
    /// Whether any colour of any part is another one by more than this part of itself.
    pub fn is_apart(&self, other: &Self, by: f32) -> bool {
        let colors = self.0.iter().flatten().zip(other.0.iter().flatten());
        colors.into_iter().any(|(a, b)| (a - b).abs() > a.max(*b) * by)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brightest_part_counts_in_full_for_the_colour() {
        let factors = Factors([[0.5; 3], [1.0, 0.5, 0.0], [0.0; 3], [0.0; 3]]);
        let counts = factors.bytes().to_le_bytes();
        assert_eq!(counts.iter().max(), Some(&255));
        assert!(counts[0] > 200 && counts[2..] == [0, 0], "{counts:?}");
        assert_eq!(factors.color(&[2.0, 4.0, 9.0, 9.0]), glam::Vec3::new(5.0, 3.0, 1.0));
        assert_eq!(Factors([[0.0; 3]; PARTS]).bytes(), 0);
    }

    fn day(flags: u32) -> GpuEnvironment {
        GpuEnvironment {
            sun_direction: [0.0, -1.0, 0.0],
            sun_color: [90_000.0, 80_000.0, 60_000.0],
            sky_intensity: 2.0,
            ambient: [0.0, 5.0, 0.0],
            gi_intensity: 1.0,
            flags,
            ..Default::default()
        }
    }
    const PLAIN: u32 = SKY_COLOR | 0x80_4020 << SKY_COLOR_SHIFT;

    #[test]
    fn clouds_and_colours_draw_no_probe_and_the_angle_of_the_sun_does() {
        for flags in [SKY_ATMOSPHERE, PLAIN] {
            let noon = day(flags);
            let held = Held::by(&noon);
            assert_eq!(held.all().count(), PARTS);
            let red = GpuEnvironment { sun_color: [40_000.0, 9_000.0, 0.0], ambient: [1.0, 0.0, 9.0], fog_density: 1.0, ..noon };
            assert_eq!(held.fixed(&red), held.fixed(&noon));
            let later = GpuEnvironment { sun_direction: [0.6, -0.8, 0.0], ..noon };
            assert_ne!(held.fixed(&later), held.fixed(&noon));
        }
        let brighter = |flags| GpuEnvironment { sky_intensity: 3.0, ..day(flags) };
        let same = |flags| Held::by(&day(flags)).fixed(&day(flags)) == Held::by(&day(flags)).fixed(&brighter(flags));
        assert!(same(PLAIN));
        assert!(!same(SKY_ATMOSPHERE), "its ground doesn't follow the strength of the sky");
    }

    #[test]
    fn the_factors_give_back_what_the_light_is() {
        for flags in [SKY_ATMOSPHERE, PLAIN] {
            let noon = day(flags);
            let fixed = Held::by(&noon).fixed(&noon);
            let shares = LightShares { sun: [0.5, 1.0, 2.0], sky: [0.25; 3], lamps: 0.0 };
            let Factors([lamps, sun, sky, ambient]) = Factors::of(&noon, &shares);
            let near = |a: f32, b: f32| assert!((a - b).abs() <= b.abs() * 1e-5, "{a} is not {b}");
            for i in 0..3 {
                near(lamps[i], 0.0);
                near(sun[i] * fixed.sun_color[i], noon.sun_color[i] * shares.sun[i]);
                near(ambient[i] * fixed.ambient[i], noon.ambient[i] * 0.25);
                match flags {
                    SKY_ATMOSPHERE => near(sky[i] * fixed.sun_color[i], noon.sun_color[i] * 0.25),
                    _ => near(sky[i] * fixed.sky_intensity, noon.sky_intensity * 0.25),
                }
            }
        }
    }

    #[test]
    fn a_cellar_has_one_part_and_what_was_there_once_stays() {
        let cellar = GpuEnvironment { gi_intensity: 1.0, ..Default::default() };
        assert_eq!(Held::by(&cellar), Held::default());
        assert_eq!(Factors::of(&cellar, &LightShares::default()).0[LAMPS], [1.0; 3]);
        // An atmosphere without a sun is dark.
        let night = GpuEnvironment { sun_color: [0.0; 3], ambient: [0.0; 3], ..day(SKY_ATMOSPHERE) };
        assert_eq!(Held::by(&night), Held::default());
        let held = Held::by(&day(SKY_ATMOSPHERE)).and(Held::by(&night));
        assert_eq!(held.fixed(&night), held.fixed(&day(SKY_ATMOSPHERE)));
        assert_eq!(Factors::of(&night, &LightShares::default()).0[SUN], [0.0; 3]);
        assert_eq!(Held::from_bits(held.bits()), Some(held));
        assert_eq!([0, 2, 1 << PARTS | 1].map(Held::from_bits), [None; 3]);
    }

    #[test]
    fn a_lamp_is_not_measured_against_the_sun() {
        let noon = day(SKY_ATMOSPHERE);
        let (small, most) = ([0.01, 1.0e-4], [50.0, 30_000.0, 9_000.0, 0.0]);
        let unsettled = |light: Parts, change: Parts| Held::by(&noon).is_unsettled(&noon, &light, &change, &most, small);
        assert!(unsettled([20.0, 20_000.0, 0.0, 0.0], [2.0, 0.0, 0.0, 0.0]));
        assert!(!unsettled([20.0, 20_000.0, 0.0, 0.0], [0.1, 100.0, 0.5, 0.0]));
        // Daylight that is left in a room whose door has shut goes on, until it is nothing beside a lamp.
        assert!(unsettled([20.0, 6.0, 0.0, 0.0], [0.0, -2.5, 0.0, 0.0]) && !unsettled([20.0, 6.0, 0.0, 0.0], [0.0, 2.5, 0.0, 0.0]));
        assert!(!unsettled([20.0, 0.1, 0.0, 0.0], [0.0, -0.04, 0.0, 0.0]) && !unsettled([20.0, 900.0, 0.0, 0.0], [0.0, -8.0, 0.0, 0.0]));
        // Nearly black everywhere.
        let dark = [0.001, 0.0, 0.0, 0.0];
        assert!(!Held::default().is_unsettled(&noon, &dark, &dark, &dark, small));
    }

    #[test]
    fn a_flash_is_a_step_and_a_slow_cloud_is_none() {
        let of = |sun: f32| Factors::of(&day(SKY_ATMOSPHERE), &LightShares { sun: [sun; 3], ..Default::default() });
        assert!(of(3.0).is_step(&of(1.0)) && of(1.0).is_step(&of(3.0)) && of(0.0).is_step(&of(1.0)));
        assert!(!of(1.0).is_step(&of(1.0)) && !of(0.0).is_step(&of(0.0)) && !of(0.998).is_step(&of(1.0)));
        assert!((of(1.0).sum(&[7.0, 0.0, 0.0, 0.0]) - 7.0).abs() < 1e-4);
    }
}
