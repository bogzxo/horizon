//! Where the sun and the moon stand at a time of day, and the clock of an [`Environment3D`].
//!
//! The sky is the one of a spring day at 45° north. The sun comes up in the east, `+x`, a little after five, is highest in the
//! south, `+z`, at twelve and goes down in the west before seven. The moon is full and stands across from it. There is one
//! light from the sky at a time: the sun, and once its twilight is as dark as a moonlit sky, the moon.

use glam::{Quat, Vec3};

use super::{Environment3D, EnvironmentSky3D};

/// Degrees north.
const LATITUDE: f32 = 45.0;
/// Degrees that the sun stands north of the equator.
const DECLINATION: f32 = 10.0;
/// Degrees of the sun below the horizon at which the sky it still lights is as dark as one that the full moon lights.
const MOONRISE: f32 = -10.0;
/// And at which the moon has its full light.
const FULL_MOON: f32 = -14.0;
/// Lux of the full moon where it takes over from the twilight, twice what the real one has. With less the sky is suddenly five
/// times darker than the last twilight was.
const RISING_LUX: f32 = 0.5;
/// And high in the night, twelve times the real one. A game is played by this light: with less of it the ground is black, and a
/// lamp is so much brighter that it burns out what it lights.
const MOON_LUX: f32 = 3.0;
/// Degrees of the sun between which it is dusk or dawn. Lamps go on in there.
const TWILIGHT: [f32; 2] = [-6.0, 3.0];

/// The part of the day. Scripts are told when it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DayPhase {
    Night,
    Dawn,
    #[default]
    Day,
    Dusk,
}

impl DayPhase {
    /// As scripts say it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Night => "night",
            Self::Dawn => "dawn",
            Self::Day => "day",
            Self::Dusk => "dusk",
        }
    }

    pub fn at(hours: f32) -> Self {
        let up = sun_height(hours);
        match up {
            _ if up < TWILIGHT[0] => Self::Night,
            _ if up >= TWILIGHT[1] => Self::Day,
            _ if hours.rem_euclid(24.0) < 12.0 => Self::Dawn,
            _ => Self::Dusk,
        }
    }
}

/// The light that comes from the sky.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyLamp {
    /// The way to it.
    pub to: Vec3,
    /// Its color times its lux, linear.
    pub light: [f32; 3],
    /// Degrees that it is wide. The moon is twice as wide as the real one, or it is a few pixels.
    pub size: f32,
    pub is_moon: bool,
}

/// Degrees above the horizon.
fn height(to: Vec3) -> f32 {
    to.y.clamp(-1.0, 1.0).asin().to_degrees()
}

/// The way to the pole that the sky turns around.
fn pole() -> Vec3 {
    let (up, north) = LATITUDE.to_radians().sin_cos();
    Vec3::new(0.0, up, -north)
}

/// The way to the sun at so many hours after midnight.
pub fn to_sun(hours: f32) -> Vec3 {
    let turn = ((hours - 12.0) / 24.0 * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU);
    let (up, along) = LATITUDE.to_radians().sin_cos();
    let (high, wide) = DECLINATION.to_radians().sin_cos();
    let (west, noon) = turn.sin_cos();
    let north = along * high - up * wide * noon;
    Vec3::new(-wide * west, up * high + along * wide * noon, -north).normalize()
}

/// How many degrees the sun is above the horizon at that time.
pub fn sun_height(hours: f32) -> f32 {
    height(to_sun(hours))
}

/// How the stars are turned at that time, from where they are at midnight.
pub fn stars(hours: f32) -> Quat {
    Quat::from_axis_angle(pole(), -(hours / 24.0 * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU))
}

/// What shines from the sky at that time.
pub fn lamp(hours: f32, sky: &EnvironmentSky3D) -> SkyLamp {
    let to = to_sun(hours);
    let up = height(to);
    if up > MOONRISE {
        // The air makes the low sun red and takes it away, and only a sky that is one has some.
        let past = if sky.mode == super::Sky3D::Atmosphere { 1.0 } else { smooth(-1.0, 6.0, up) };
        let color = sky.sun_color.linear();
        let light = [color.r, color.g, color.b].map(|part| part * sky.sun_intensity * past);
        return SkyLamp { to, light, size: 0.53, is_moon: false };
    }
    let light = RISING_LUX + (MOON_LUX - RISING_LUX) * smooth(MOONRISE, FULL_MOON, up);
    SkyLamp { to: -to, light: [0.72, 0.84, 1.0].map(|part| part * light), size: 1.1, is_moon: true }
}

fn smooth(from: f32, to: f32, at: f32) -> f32 {
    let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}


impl Environment3D {
    /// Whether its time goes on by itself.
    pub(super) fn runs(&self) -> bool {
        self.time_of_day.is_some() && self.day_length > 0.0
    }

    /// How many hours its time goes on by itself in so many seconds of the game.
    pub(crate) fn hours_in(&self, seconds: f32) -> f32 {
        if self.runs() { seconds / self.day_length * 24.0 } else { 0.0 }
    }

    /// The time goes on by so many seconds of the game.
    pub(super) fn pass(&mut self, seconds: f32) {
        if self.runs() {
            let hours = self.hours_in(seconds);
            self.time_of_day = self.time_of_day.map(|now| (now + hours).rem_euclid(24.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Sky3D;
    use super::*;
    use crate::scene::World;

    #[test]
    fn the_sun_comes_up_in_the_east_and_goes_down_in_the_west() {
        let close = |a: Vec3, b: Vec3| assert!(a.distance(b) < 0.02, "{a} {b}");
        // 55° high in the south at noon, and 35° below the north at midnight.
        close(to_sun(12.0), Vec3::new(0.0, 0.819, 0.574));
        close(to_sun(0.0), Vec3::new(0.0, -0.574, -0.819));
        assert!(to_sun(8.0).x > 0.5 && to_sun(16.0).x < -0.5);
        let up = |hours| height(to_sun(hours)) > 0.0;
        assert!(!up(5.2) && up(5.5) && up(18.5) && !up(18.8));
        // A day goes round without a gap.
        close(to_sun(23.999), to_sun(0.0));
        close(to_sun(25.0), to_sun(1.0));
    }

    #[test]
    fn the_stars_turn_with_the_sun() {
        for hours in [3.0, 9.5, 17.0, 22.0] {
            let turned = stars(hours) * to_sun(0.0);
            assert!(turned.distance(to_sun(hours)) < 1.0e-4, "{hours}: {turned} {}", to_sun(hours));
        }
    }

    #[test]
    fn a_day_has_four_parts() {
        let at = [0.0, 5.0, 12.0, 18.5, 21.0, 24.0].map(|hours| DayPhase::at(hours).name());
        assert_eq!(at, ["night", "dawn", "day", "dusk", "night", "night"]);
    }

    #[test]
    fn the_moon_shines_once_the_twilight_is_over() {
        let sky = EnvironmentSky3D::default();
        let noon = lamp(12.0, &sky);
        assert!(!noon.is_moon && noon.light == [90_000.0; 3]);
        // The atmosphere takes the light of the low sun away by itself, and a plain sky has none.
        assert_eq!(lamp(19.0, &sky).light, [90_000.0; 3]);
        let plain = EnvironmentSky3D { mode: Sky3D::Color, ..sky };
        assert_eq!(lamp(19.2, &plain).light, [0.0; 3]);
        assert_eq!(lamp(12.0, &plain).light, [90_000.0; 3]);
        let midnight = lamp(0.0, &sky);
        assert!(midnight.is_moon && midnight.to.y > 0.5 && midnight.light[2] == MOON_LUX);
        // It is up when it takes over, or the light would come from below.
        let mut was = lamp(12.0, &sky).is_moon;
        for minute in 0..1440 {
            let now = lamp(12.0 + minute as f32 / 60.0, &sky);
            assert!(!now.is_moon || now.to.y > 0.1, "{minute}");
            if now.is_moon && !was {
                assert!(now.light[2] < 1.5 * RISING_LUX, "{minute}: {:?}", now.light);
            }
            was = now.is_moon;
        }
    }

    #[test]
    fn a_day_takes_as_long_as_the_scene_says() {
        let mut world = World::new();
        let sky = |time_of_day, day_length| Environment3D { time_of_day, day_length, ..Default::default() };
        let all = [sky(Some(23.0), 48.0), sky(Some(23.0), 0.0), sky(None, 48.0)];
        let [runs, stands, none] = all.map(|environment| {
            let id = world.spawn("Sky");
            world.add(id, environment);
            id
        });
        (0..4 * 60).for_each(|_| world.fixed_update(1.0 / 60.0));
        let time = |id| world.get::<Environment3D>(id).unwrap().time_of_day;
        assert!((time(runs).unwrap() - 1.0).abs() < 1.0e-3, "{:?}", time(runs));
        assert_eq!((time(stands), time(none)), (Some(23.0), None));
    }
}
