//! Rings on the water, around whatever falls or swims in it. One square of cells goes along with the first view, and all views read
//! it. It is only for the eye: waves that carry something are those of the table.

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, IVec2, Vec3};

/// Cells of the square each way.
pub const CELLS: u32 = 256;
/// Metres of a cell, as in rings.wgsl.
const CELL: f64 = 0.125;
const LENGTH: f64 = CELL * CELLS as f64;
const STEPS_A_SECOND: f64 = 60.0;
/// The most steps of a frame. A frame that took longer has rings that are a little behind.
const MOST_STEPS: i64 = 4;
/// So long after the last splash nothing is seen of its rings.
const LASTS: i64 = 8 * STEPS_A_SECOND as i64;
/// The most that fall in at once. Of more the largest count.
const MOST: usize = 32;
/// Cells over which a splash is spread at least. Smaller ones would only make neighbours tremble.
const SMALLEST: f32 = 1.5;

/// Something that has come into the water or moves in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splash {
    pub place: Vec3,
    /// Metres from its middle to its side.
    pub size: f32,
    /// Metres of the hollow that it pushes into the surface.
    pub depth: f32,
}

/// `Step` in rings.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuStep {
    origin: [i32; 2],
    before: [i32; 2],
    corner: [f32; 2],
    count: u32,
    fresh: u32,
    fallen: [[f32; 4]; MOST],
}

/// Where a view finds the rings, in the uniform of its waters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub is_there: bool,
    /// The middle of the square from the camera, in metres.
    pub middle: [f32; 2],
    /// Where the camera is in the texture.
    pub eye: [f32; 2],
}

/// Seconds that a splash waits for somebody to see it. After that its rings would begin too late.
const WAITS: f64 = 0.5;

/// What a frame does: how many steps, with the first one and what all others are.
pub struct Steps {
    pub count: u32,
    pub first: GpuStep,
    pub next: GpuStep,
}

#[derive(Default)]
pub struct Rings {
    /// With the second in which each was heard.
    waiting: Vec<(f64, Splash)>,
    /// The world that was heard last.
    epoch: Option<u64>,
    origin: IVec2,
    /// The number of the last step since the world began.
    step: i64,
    /// Steps after which the surface is flat again.
    left: i64,
}

fn flat(place: Vec3) -> DVec2 {
    DVec2::new(f64::from(place.x), f64::from(place.z))
}

impl Rings {
    /// Takes in what has fallen in by `seconds` of a new world.
    pub fn hear(&mut self, epoch: u64, seconds: f64, splashes: &[Splash]) {
        if self.epoch.replace(epoch) == Some(epoch) {
            return;
        }
        // Nobody may have looked at a water for a while, or the world went back.
        self.waiting.retain(|(heard, _)| (0.0..=WAITS).contains(&(seconds - heard)));
        let new = splashes.iter().filter(|one| one.place.is_finite() && one.size > 0.0 && one.depth > 0.0);
        self.waiting.extend(new.map(|one| (seconds, *one)));
        if self.waiting.len() > MOST {
            self.waiting.sort_by(|(_, a), (_, b)| (b.depth * b.size).total_cmp(&(a.depth * a.size)));
            self.waiting.truncate(MOST);
        }
    }

    /// Goes on to `seconds` of the world. `None` as long as nothing moves.
    pub fn go_on(&mut self, seconds: f64, camera: Vec3) -> Option<Steps> {
        let now = (seconds * STEPS_A_SECOND).floor() as i64;
        let passed = now - self.step;
        // A world that went back, or that nobody has seen for so long.
        if !(0..LASTS).contains(&passed) {
            self.left = 0;
        }
        if passed == 0 {
            return None;
        }
        self.step = now;
        if self.waiting.is_empty() && self.left == 0 {
            return None;
        }
        let half = IVec2::splat(CELLS as i32 / 2);
        let origin = (flat(camera) / CELL).floor().as_ivec2() - half;
        let corner = (origin.as_dvec2() * CELL - flat(camera)).as_vec2();
        let first = {
            let mut step = GpuStep {
                origin: origin.into(),
                before: self.origin.into(),
                corner: corner.into(),
                count: 0,
                fresh: u32::from(self.left == 0),
                fallen: [[0.0; 4]; MOST],
            };
            for ((_, one), place) in self.waiting.drain(..).zip(&mut step.fallen) {
                let at = (flat(one.place) / CELL - origin.as_dvec2()).as_vec2();
                let wide = one.size / CELL as f32;
                // A smaller one is spread over more than it has, and gets flatter for it.
                *place = [at.x, at.y, wide.max(SMALLEST), one.depth * (wide / SMALLEST).min(1.0)];
                step.count += 1;
            }
            step
        };
        let count = passed.clamp(1, MOST_STEPS);
        self.left = if first.count > 0 { LASTS } else { (self.left - count).max(0) };
        self.origin = origin;
        let next = GpuStep { before: first.origin, count: 0, fresh: 0, ..first };
        Some(Steps { count: count as u32, first, next })
    }

    pub fn seen_from(&self, camera: Vec3) -> Seen {
        let middle = (self.origin.as_dvec2() + f64::from(CELLS / 2)) * CELL - flat(camera);
        let eye = (flat(camera) / LENGTH).fract_gl();
        Seen { is_there: self.left > 0, middle: middle.as_vec2().into(), eye: eye.as_vec2().into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: Splash = Splash { place: Vec3::new(3.0, 0.0, -2.0), size: 0.5, depth: 0.1 };

    #[test]
    fn rings_begin_with_a_splash_and_end_by_themselves() {
        let mut rings = Rings::default();
        rings.hear(1, 1.0, &[]);
        assert!(rings.go_on(1.0, Vec3::ZERO).is_none() && !rings.seen_from(Vec3::ZERO).is_there);
        rings.hear(2, 1.02, &[STONE]);
        rings.hear(2, 1.02, &[STONE]);
        let steps = rings.go_on(1.02, Vec3::ZERO).unwrap();
        assert_eq!((steps.count, steps.first.count, steps.first.fresh, steps.next.count), (1, 1, 1, 0), "heard once");
        assert_eq!(steps.first.fallen[0], [128.0 + 24.0, 128.0 - 16.0, 4.0, 0.1]);
        assert!(rings.go_on(1.021, Vec3::ZERO).is_none(), "no step in so short a time");
        assert!(rings.seen_from(Vec3::ZERO).is_there);
        let mut frames = 0;
        while rings.go_on(1.02 + f64::from(frames + 1) / 60.0, Vec3::ZERO).is_some() {
            frames += 1;
            assert!(frames < 1000);
        }
        assert!(frames > 300 && !rings.seen_from(Vec3::ZERO).is_there);
    }

    /// Wherever the camera is, a place of the world stays on its texel.
    #[test]
    fn a_ring_stays_where_it_is_while_the_camera_goes() {
        let place = DVec2::new(3.3, -2.1);
        let mut rings = Rings::default();
        let mut texels = vec![];
        for (n, x) in [0.0, 1.0, 7.77, -5.0].into_iter().enumerate() {
            let camera = Vec3::new(x, 2.0, 0.3);
            rings.hear(n as u64, 1.0 + n as f64 / 60.0, &[STONE]);
            let steps = rings.go_on(1.0 + n as f64 / 60.0, camera).unwrap();
            let seen = rings.seen_from(camera);
            let from_camera = place - flat(camera);
            // As water.wgsl does it.
            texels.push((from_camera / LENGTH + DVec2::from(seen.eye.map(f64::from))).fract_gl() * f64::from(CELLS));
            assert!((from_camera - DVec2::from(seen.middle.map(f64::from))).abs().max_element() < LENGTH * 0.5);
            // The splash itself, counted from the corner of the square.
            let [at_x, _, ..] = steps.first.fallen[0];
            let world = f64::from(at_x) * CELL + f64::from(steps.first.corner[0]) + f64::from(camera.x);
            assert!((world - 3.0).abs() < 1.0e-4, "{world}");
        }
        assert!(texels.iter().all(|texel| (*texel - texels[0]).abs().max_element() < 1.0e-3), "{texels:?}");
    }

    #[test]
    fn a_world_that_goes_back_has_no_rings_of_what_is_to_come() {
        let mut rings = Rings::default();
        rings.hear(1, 100.0, &[STONE]);
        rings.go_on(100.0, Vec3::ZERO).unwrap();
        rings.hear(2, 95.0, &[]);
        assert!(rings.go_on(95.0, Vec3::ZERO).is_none());
        rings.hear(3, 95.1, &[STONE]);
        assert_eq!(rings.go_on(95.1, Vec3::ZERO).unwrap().first.fresh, 1);
    }

    #[test]
    fn what_fell_in_while_nobody_looked_makes_no_rings_later() {
        let mut rings = Rings::default();
        for frame in 0..600 {
            rings.hear(frame, frame as f64 / 60.0, &[STONE]);
        }
        rings.hear(600, 70.0, &[]);
        assert!(rings.go_on(70.0, Vec3::ZERO).is_none());
        // A short look away, or the first frames in which the shaders aren't there yet, lose nothing.
        rings.hear(601, 70.1, &[STONE]);
        rings.hear(602, 70.3, &[]);
        assert_eq!(rings.go_on(70.3, Vec3::ZERO).unwrap().first.count, 1);
    }
}
