//! What a show with a street and a room in it needs, for both show programs: how far a place is from the room, which
//! light surfaces get there, and a walk that is the same each time.

use glam::{Quat, Vec2, Vec3, vec2, vec3};
use horizon::render3d::LightProbeVolume;
use serde::Deserialize;

/// The inside of a house. Its light differs from that of the street by a thousand times, and nothing in the renderer
/// makes that difference yet, so the place of the eye decides.
#[derive(Clone, Debug, Deserialize)]
pub struct Room {
    /// The corners of its floor, x and z, in either direction round.
    pub floor: Vec<Vec2>,
    pub low: f32,
    pub high: f32,
    /// Metres outside its walls in which the light of the room becomes that of the street.
    pub edge: f32,
    /// Metres between the light probes in it. With them the light inside is what comes through the windows and from the
    /// lamps, and no longer `ambient`.
    #[serde(default)]
    pub probes: Option<f32>,
}

impl Room {
    /// The box that holds its light probes. It reaches past the walls, because it fades at its edge.
    pub fn light_probes(&self) -> Option<LightProbeVolume> {
        const PAST: f32 = 0.4;
        let spacing = self.probes?;
        let least = self.floor.iter().copied().reduce(Vec2::min)? - PAST;
        let most = self.floor.iter().copied().reduce(Vec2::max)? + PAST;
        let (least, most) = (vec3(least.x, self.low - PAST, least.y), vec3(most.x, self.high + PAST, most.y));
        let (position, half_extent) = ((least + most) * 0.5, (most - least) * 0.5);
        Some(LightProbeVolume { entity: 1, position, rotation: Quat::IDENTITY, half_extent, spacing, blend: PAST, priority: 0 })
    }

    /// 0 in the room and 1 in the street.
    pub fn outside(&self, at: Vec3) -> f32 {
        let place = vec2(at.x, at.z);
        let (mut within, mut far) = (false, f32::MAX);
        for (at, a) in self.floor.iter().enumerate() {
            let b = self.floor[(at + 1) % self.floor.len()];
            let (side, to) = (b - *a, place - *a);
            let along = (to.dot(side) / side.length_squared().max(1e-12)).clamp(0.0, 1.0);
            far = far.min(to.distance(side * along));
            if (a.y > place.y) != (b.y > place.y) && place.x < a.x + (place.y - a.y) / (b.y - a.y) * side.x {
                within = !within;
            }
        }
        let flat = if within { 0.0 } else { far };
        let up = (self.low - at.y).max(at.y - self.high).max(0.0);
        let share = (flat.hypot(up) / self.edge.max(1e-3)).min(1.0);
        share * share * (3.0 - 2.0 * share)
    }
}

/// The light that surfaces get from everywhere, and the camera's exposure for it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Fill {
    /// In cd/m².
    pub ambient: Vec3,
    /// Share of the light of the sky.
    #[serde(default)]
    pub sky: f32,
    /// EV at ISO 100.
    pub ev: f32,
}

impl Fill {
    /// Between two places. Eyes and light meters count in doublings, so this does too.
    pub fn towards(self, other: Self, share: f32) -> Self {
        if share <= 0.0 {
            return self;
        }
        if share >= 1.0 {
            return other;
        }
        let ambient = self.ambient.max(Vec3::splat(1e-4));
        let ratio = other.ambient.max(Vec3::splat(1e-4)) / ambient;
        let rising = ratio.element_product().powf((1.0 - share) / -3.0);
        Self {
            ambient: ambient * ratio.powf(share),
            // As far behind its end as the rest, so that the sky doesn't flood the room at the first step.
            sky: self.sky + (other.sky - self.sky) * share * rising.min(1.0),
            ev: self.ev + (other.ev - self.ev) * share,
        }
    }
}

/// Where the eye is on a walk, and a point it looks at.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Stop {
    pub at: Vec3,
    pub to: Vec3,
}

/// A way through the scene at one speed. It is counted in steps and not in seconds, so every run draws the same
/// pictures, however long each of them takes.
#[derive(Clone, Debug, Deserialize)]
pub struct Walk {
    pub stops: Vec<Stop>,
    /// Pictures from its start to its end.
    pub steps: u32,
    /// Vertical, in degrees.
    pub fov: f32,
}

/// Points of the way between two stops that are measured.
const PIECES: usize = 32;

/// The way with its length, ready to be asked.
pub struct Way {
    /// How far the walk has come at each point, with the place there and the way the eye looks.
    points: Vec<(f32, Vec3, Vec3)>,
}

/// A curve through `b` and `c` that goes on smoothly on both sides.
fn curve([a, b, c, d]: [Vec3; 4], t: f32) -> Vec3 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - 3.0 * c + d - a) * t3)
}

impl Walk {
    /// Empty if there is nowhere to go.
    pub fn way(&self) -> Way {
        let mut points: Vec<(f32, Vec3, Vec3)> = vec![];
        let stops = &self.stops;
        let around = |at: usize, of: fn(&Stop) -> Vec3| {
            [at.saturating_sub(1), at, at + 1, at + 2].map(|i| of(&stops[i.min(stops.len() - 1)]))
        };
        for at in 0..stops.len().saturating_sub(1) {
            // The last point of a piece is the first of the next.
            for part in 0..PIECES + usize::from(at + 2 == stops.len()) {
                let t = part as f32 / PIECES as f32;
                let place = curve(around(at, |stop| stop.at), t);
                let look = curve(around(at, |stop| (stop.to - stop.at).normalize_or(Vec3::NEG_Z)), t);
                let come = points.last().map_or(0.0, |(come, last, _)| come + last.distance(place));
                points.push((come, place, look.normalize_or(Vec3::NEG_Z)));
            }
        }
        Way { points }
    }
}

impl Way {
    /// Metres.
    pub fn length(&self) -> f32 {
        self.points.last().map_or(0.0, |last| last.0)
    }

    /// The eye after this share of the way, and a point one metre in front of it.
    pub fn eye(&self, share: f32) -> Option<Stop> {
        let come = self.length() * share.clamp(0.0, 1.0);
        let next = self.points.partition_point(|point| point.0 < come).max(1);
        let (a, b) = (self.points.get(next - 1)?, self.points.get(next)?);
        let t = (come - a.0) / (b.0 - a.0).max(1e-6);
        let at = a.1.lerp(b.1, t);
        Some(Stop { at, to: at + a.2.lerp(b.2, t).normalize_or(Vec3::NEG_Z) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_ends_at_its_walls() {
        let room = Room {
            floor: vec![vec2(0.0, 0.0), vec2(4.0, 0.0), vec2(4.0, 2.0), vec2(2.0, 2.0), vec2(2.0, 6.0), vec2(0.0, 6.0)],
            low: 0.0,
            high: 3.0,
            edge: 2.0,
            probes: None,
        };
        for (at, outside) in [
            (vec3(1.0, 1.0, 5.0), 0.0),
            (vec3(3.0, 1.0, 1.0), 0.0),
            // The corner that is cut out belongs to the street.
            (vec3(3.0, 1.0, 5.0), 0.5),
            (vec3(-1.0, 1.0, 3.0), 0.5),
            (vec3(1.0, 4.0, 1.0), 0.5),
            (vec3(-2.0, 1.0, 3.0), 1.0),
            (vec3(20.0, 1.0, 1.0), 1.0),
        ] {
            assert!((room.outside(at) - outside).abs() < 1e-5, "{at} is {}", room.outside(at));
        }
    }

    #[test]
    fn light_changes_by_the_same_factor_everywhere() {
        let room = Fill { ambient: vec3(50.0, 40.0, 30.0), sky: 0.0, ev: 7.0 };
        let street = Fill { ambient: vec3(5000.0, 4000.0, 3000.0), sky: 1.0, ev: 14.0 };
        assert_eq!(room.towards(street, 0.0), room);
        assert_eq!(room.towards(street, 1.0), street);
        let half = room.towards(street, 0.5);
        assert!((half.ambient - vec3(500.0, 400.0, 300.0)).length() < 0.1, "{half:?}");
        assert!((half.sky - 0.05).abs() < 1e-4 && (half.ev - 10.5).abs() < 1e-5, "{half:?}");
        assert!(room.towards(street, 0.01).sky < 2e-4);
    }

    #[test]
    fn a_walk_has_one_speed_and_passes_its_stops() {
        let stop = |x: f32, z: f32| Stop { at: vec3(x, 1.7, z), to: vec3(x, 1.7, z - 5.0) };
        let walk = Walk {
            stops: vec![stop(0.0, 0.0), stop(1.0, -4.0), stop(6.0, -5.0), stop(6.0, -15.0)],
            steps: 200,
            fov: 60.0,
        };
        let way = walk.way();
        let eyes: Vec<Stop> = (0..=walk.steps).map(|step| way.eye(step as f32 / walk.steps as f32).unwrap()).collect();
        assert!(eyes[0].at.distance(walk.stops[0].at) < 1e-4 && eyes[200].at.distance(walk.stops[3].at) < 1e-3);
        for stop in &walk.stops {
            let nearest = eyes.iter().map(|eye| eye.at.distance(stop.at)).fold(f32::MAX, f32::min);
            assert!(nearest < 0.06, "{nearest} m past {}", stop.at);
        }
        let step = way.length() / 200.0;
        for pair in eyes.windows(2) {
            let taken = pair[0].at.distance(pair[1].at);
            assert!((taken - step).abs() < step * 0.05, "{taken} instead of {step}");
        }
        assert!(eyes.iter().all(|eye| (eye.at.distance(eye.to) - 1.0).abs() < 1e-3));
    }

    #[test]
    fn a_walk_without_stops_goes_nowhere() {
        let none = Walk { stops: vec![], steps: 10, fov: 60.0 };
        assert!(none.way().eye(0.5).is_none());
        let one = Walk { stops: vec![Stop { at: Vec3::ZERO, to: Vec3::X }], ..none };
        assert!(one.way().eye(0.0).is_none());
    }
}
