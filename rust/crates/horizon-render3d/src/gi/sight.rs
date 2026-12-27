//! What the processor knows of what each probe sees, so that a thing that moves has only those drawn again that can see it.

use glam::Vec3;

use crate::LightProbeVolume;
use crate::capture::FACES;

/// Pieces of a face along each side.
const SIDE: usize = 4;
const TILES: usize = FACES as usize * SIDE * SIDE;
/// A thing of fewer than this many parts of its distance is smaller than a pixel of a face. The probe can miss it anyway.
pub const SMALLEST: f32 = 1.0 / 64.0;

/// How far a probe sees at most in each piece of its faces, as `code_of` in gather.wgsl writes it.
pub type Far = [u8; TILES];
/// Of a probe that nobody has asked yet. It may see everything.
pub const UNKNOWN: Far = [255; TILES];
const _: () = assert!(size_of::<Far>().is_multiple_of(4));

/// The metres that a byte stands for. It is up to 4.5 % more than what the probe has seen, never less.
fn metres(code: u8) -> f32 {
    if code == 255 { f32::INFINITY } else { 0.05 * (f32::from(code) / 16.0).exp2() }
}

/// A ball around a thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub center: Vec3,
    pub radius: f32,
}

impl Ball {
    /// The smallest one around both.
    pub fn with(self, other: Self) -> Self {
        let way = other.center - self.center;
        let apart = way.length();
        if apart + other.radius <= self.radius {
            return self;
        }
        if apart + self.radius <= other.radius {
            return other;
        }
        let radius = (apart + self.radius + other.radius) * 0.5;
        Self { center: self.center + way * ((radius - self.radius) / apart), radius }
    }
}

/// The middle of each piece of the faces, with the cosine and the sine of the angle to its farthest corner.
pub struct Tiles([(Vec3, f32, f32); TILES]);

impl Tiles {
    pub fn new() -> Self {
        Self(std::array::from_fn(|tile| {
            let (face, x, y) = (tile / (SIDE * SIDE), tile % SIDE, tile / SIDE % SIDE);
            let way = |x: f32, y: f32| way(face, x / SIDE as f32 * 2.0 - 1.0, y / SIDE as f32 * 2.0 - 1.0);
            let (x, y) = (x as f32, y as f32);
            let middle = way(x + 0.5, y + 0.5);
            let corners = [(x, y), (x + 1.0, y), (x, y + 1.0), (x + 1.0, y + 1.0)];
            let cos = corners.map(|(x, y)| way(x, y).dot(middle)).into_iter().fold(1.0, f32::min);
            (middle, cos, (1.0 - cos * cos).sqrt())
        }))
    }

    /// Whether any part of a ball can be seen from a place with such a sight. It says yes too often rather than too seldom.
    pub fn see(&self, far: &Far, from: Vec3, ball: Ball) -> bool {
        let way = ball.center - from;
        let long = way.length();
        if long <= ball.radius {
            return true;
        }
        let sin = ball.radius / long;
        if sin < SMALLEST {
            return false;
        }
        let near = long - ball.radius;
        let (way, cos) = (way / long, (1.0 - sin * sin).sqrt());
        // The ball reaches into a piece if the two angles together are more than the one between them. Both are less than a
        // right angle, and so is a piece's half of its opening, so the cosine of their sum falls with it.
        self.0.iter().zip(far).any(|((middle, tile_cos, tile_sin), far)| {
            middle.dot(way) >= cos * tile_cos - sin * tile_sin - 1.0e-5 && near <= metres(*far)
        })
    }

    /// The part of all pieces in which something stands. Through a window one sees out of a room in a few of them, and in the open they are
    /// half of all.
    pub fn closed(far: &Far) -> f32 {
        far.iter().filter(|far| **far != 255).count() as f32 / TILES as f32
    }

    /// The part of the pieces above in which it sees the sky. In the open it is all of them, and beside a high wall half.
    pub fn sky(far: &Far) -> f32 {
        let is_above = |tile: usize| match tile / (SIDE * SIDE) {
            2 => true,
            3 => false,
            _ => tile / SIDE % SIDE < SIDE / 2,
        };
        far.iter().enumerate().filter(|(tile, far)| is_above(*tile) && **far == 255).count() as f32 / (TILES / 2) as f32
    }

    /// Whether a point is no farther than what the probe sees in the piece that it lies in.
    pub fn reach(far: &Far, from: Vec3, to: Vec3) -> bool {
        let to = to - from;
        let face = to.abs().max_position() * 2;
        let face = face + usize::from(to[face / 2] < 0.0);
        let (ahead, up) = axes(face);
        let long = to.dot(ahead);
        if long <= 0.0 {
            return true;
        }
        let at = |v: f32| (((v / long * 0.5 + 0.5) * SIDE as f32) as usize).min(SIDE - 1);
        to.length() <= metres(far[face * SIDE * SIDE + at(-to.dot(up)) * SIDE + at(to.dot(ahead.cross(up)))])
    }
}

/// Where a face looks, and what is up on it.
fn axes(face: usize) -> (Vec3, Vec3) {
    let ahead = Vec3::AXES[face / 2] * if face % 2 == 1 { -1.0 } else { 1.0 };
    (ahead, if face / 2 == 1 { Vec3::Z } else { Vec3::Y })
}

/// `way_of` in gather.wgsl for a place on a face, from -1 to 1.
fn way(face: usize, x: f32, y: f32) -> Vec3 {
    let (ahead, up) = axes(face);
    (ahead + ahead.cross(up) * x - up * y).normalize()
}

/// Balls in a volume that a probe outside sees when it sees into it. None of them reaches out of it, where a wall may be.
pub fn balls_in(volume: &LightProbeVolume) -> Vec<Ball> {
    let size = volume.half_extent * 2.0;
    let counts = (size / size.min_element().max(0.1)).ceil().clamp(Vec3::ONE, Vec3::splat(4.0));
    let step = size / counts;
    let [x, y, z] = counts.to_array().map(|count| count as u32);
    let at = |cell: u32| Vec3::new((cell % x) as f32, (cell / x % y) as f32, (cell / (x * y)) as f32);
    let place = |cell| volume.position + volume.rotation * ((at(cell) + 0.5) * step - volume.half_extent);
    (0..x * y * z).map(|cell| Ball { center: place(cell), radius: step.min_element() * 0.5 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `code_of` in gather.wgsl.
    fn code(metres: f32) -> u8 {
        ((metres.max(0.05) / 0.05).log2() * 16.0).ceil().clamp(0.0, 255.0) as u8
    }

    /// Metres to the walls of a room of 6 x 6 x 6 m, from its middle. Its wall at +x has a window of 2 x 2 m.
    fn room(way: Vec3) -> f32 {
        let far = 3.0 / way.abs().max_element();
        let at = way * far;
        if at.x > 2.999 && at.y.abs() < 1.0 && at.z.abs() < 1.0 { 1.0e9 } else { far }
    }
    fn pixels() -> impl Iterator<Item = (usize, Vec3)> {
        (0..6 * 64 * 64).map(|pixel| {
            let (face, x, y) = (pixel / 4096, pixel % 64, pixel / 64 % 64);
            let at = |v: usize| (v as f32 + 0.5) / 32.0 - 1.0;
            (face * SIDE * SIDE + y / 16 * SIDE + x / 16, way(face, at(x), at(y)))
        })
    }
    fn sight() -> Far {
        let mut far = [0; TILES];
        for (tile, way) in pixels() {
            far[tile] = far[tile].max(code(room(way)));
        }
        far
    }

    #[test]
    fn a_point_is_reached_in_the_room_and_through_the_window() {
        let far = sight();
        for (_, way) in pixels().step_by(7) {
            assert!(Tiles::reach(&far, Vec3::ONE, Vec3::ONE + way * room(way).min(50.0) * 0.99), "{way}");
        }
        for behind in [Vec3::new(-4.5, 0.3, 0.2), Vec3::new(0.4, 5.0, 0.1), Vec3::new(4.5, 0.2, 4.3), Vec3::new(0.0, -0.5, -4.5)] {
            assert!(!Tiles::reach(&far, Vec3::ONE, Vec3::ONE + behind), "{behind}");
        }
        assert!(Tiles::reach(&UNKNOWN, Vec3::ZERO, Vec3::ONE));
        assert_eq!(Tiles::closed(&UNKNOWN), 0.0);
        assert!((0.9..1.0).contains(&Tiles::closed(&far)), "{}", Tiles::closed(&far));
        assert!((0.01..0.1).contains(&Tiles::sky(&far)), "{}", Tiles::sky(&far));
        // In the open it sees the sky in all pieces above it and in none below, and beside a high wall in half of them.
        let beside = |has_wall: bool| {
            let mut far = [0; TILES];
            for (tile, way) in pixels() {
                let is_shut = way.y < 0.0 || has_wall && way.x > 0.0;
                far[tile] = far[tile].max(if is_shut { code(1.0) } else { 255 });
            }
            Tiles::sky(&far)
        };
        assert_eq!([beside(false), beside(true)], [1.0, 0.5]);
    }

    #[test]
    fn a_distance_is_never_kept_too_short() {
        for step in 0..2000 {
            let far = 0.06 * 1.005f32.powi(step);
            assert!(metres(code(far)) >= far * 0.999_99 && (far > 3000.0 || metres(code(far)) < far * 1.05), "{far}");
        }
        assert_eq!(metres(code(1.0e9)), f32::INFINITY);
    }

    #[test]
    fn what_a_ray_meets_is_seen() {
        let (tiles, far) = (Tiles::new(), sight());
        let mut random = 1u32;
        let mut next = || {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as f32 / (1u32 << 24) as f32
        };
        let (mut met, mut spared) = (0, 0);
        for _ in 0..400 {
            let center = Vec3::from_array([0; 3].map(|_| next() * 24.0 - 12.0));
            let ball = Ball { center, radius: 0.2 + next() };
            let hit = pixels().any(|(_, way)| {
                let along = way.dot(center);
                let deep = ball.radius * ball.radius - (center - way * along).length_squared();
                deep > 0.0 && along + deep.sqrt() > 0.0 && along - deep.sqrt() < room(way)
            });
            let seen = tiles.see(&far, Vec3::ZERO, ball);
            assert!(seen || !hit, "{ball:?}");
            met += u32::from(hit);
            spared += u32::from(!seen);
        }
        // Most of these stand outside, and the walls hide them.
        assert!(met > 10 && spared > 300, "{met} met, {spared} spared");
    }

    #[test]
    fn walls_hide_and_windows_show() {
        let (tiles, far) = (Tiles::new(), sight());
        let see = |x: f32, y: f32, z: f32, radius: f32| tiles.see(&far, Vec3::ZERO, Ball { center: Vec3::new(x, y, z), radius });
        assert!(see(2.0, 1.0, 1.0, 0.3));
        assert!(see(30.0, 0.0, 0.0, 1.0));
        assert!(!see(-9.0, 0.0, 0.0, 1.0));
        assert!(!see(0.0, 9.0, 3.0, 1.0));
        // It stands around the probe, or is too small for a pixel.
        assert!(see(0.1, 0.0, 0.0, 0.5));
        assert!(!see(2.0, 0.0, 0.0, 0.01));
        assert!(tiles.see(&UNKNOWN, Vec3::ZERO, Ball { center: Vec3::splat(-50.0), radius: 2.0 }));
    }

    #[test]
    fn a_ball_around_two_holds_both() {
        let ball = |x: f32, radius: f32| Ball { center: Vec3::new(x, 0.0, 0.0), radius };
        assert_eq!(ball(0.0, 1.0).with(ball(4.0, 1.0)), ball(2.0, 3.0));
        assert_eq!(ball(0.0, 3.0).with(ball(1.0, 1.0)), ball(0.0, 3.0));
        assert_eq!(ball(1.0, 1.0).with(ball(0.0, 3.0)), ball(0.0, 3.0));
        assert_eq!(ball(1.0, 1.0).with(ball(1.0, 1.0)), ball(1.0, 1.0));
    }
}
