//! The sun's ten levels. Each is a window of 32 x 32 pages around the camera, and each has texels twice as large
//! as the one before.
//!
//! The windows lie on a plane across the axis the sun is nearest to, the ground for a high sun, and points come
//! there along the light. So the grid stays where it is on the ground when the sun moves, and shadow edges slide
//! over it instead of crawling with it. A window moves by whole pages, which keep their places in the table.

use glam::{DVec3, Mat4, Vec3, Vec4};

pub const LEVELS: usize = 10;
/// Pages a side.
pub const PAGES: i32 = 32;
pub const PAGE_TEXELS: u32 = 128;
/// Metres a page of level 0 is wide.
const FINEST_PAGE: f64 = 0.25;
/// Metres between depth 0 and depth 1, `SUN_DEPTH_RANGE` in `shadow.wgsl`.
const DEPTH_RANGE: f64 = 8192.0;
/// The plane moves in steps of this, so that the camera stays within the range.
const ANCHOR_STEP: f64 = 512.0;
/// A level is drawn for the sun's place at some time. It is drawn again when the shadow of something this many
/// metres above the ground would be off by half a texel.
const TRUE_AT: f64 = 10.0;
/// Texels a drawn cluster may be off.
pub const LOD_TEXELS: f64 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Level {
    /// The way the light travels.
    direction: DVec3,
    /// Page of the window's corner, counted from the origin of the world. Rows go down.
    first: [i32; 2],
}

/// What changed in one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    /// Pages the window went.
    pub moved: [i32; 2],
    /// Everything that was drawn is wrong.
    pub stale: bool,
}

/// One level, for the shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelView {
    /// Relative to `origin`.
    pub view_proj: Mat4,
    /// The middle of the window, in world space.
    pub origin: DVec3,
    /// Metres on the plane.
    pub texel: f64,
    pub lod_scale: f32,
    pub wrap: [u32; 2],
    /// This window's first page, counted from twice that of the next level.
    pub inside: [i32; 2],
    /// The next level was drawn for another direction.
    pub turned: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SunClip {
    /// 0 to 2, and whether the light goes up along it. `None` before the first frame.
    axis: Option<(usize, bool)>,
    /// Where the plane crosses the axis.
    anchor: f64,
    /// The sun of the last frame.
    direction: DVec3,
    levels: [Level; LEVELS],
}

fn page_of(level: usize) -> f64 {
    FINEST_PAGE * f64::from(1u32 << level)
}

impl SunClip {
    /// The axes to the right and up in the window. With the third they make the space of a camera that looks
    /// along the light, so fronts stay fronts.
    fn sides((axis, up): (usize, bool)) -> [usize; 2] {
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        if up { [b, a] } else { [a, b] }
    }

    /// Where a point comes to on the plane, in metres. The second goes down.
    fn on_plane(&self, axis: (usize, bool), direction: DVec3, point: DVec3) -> [f64; 2] {
        let [s, t] = Self::sides(axis);
        let along = (point[axis.0] - self.anchor) / direction[axis.0];
        [point[s] - along * direction[s], along * direction[t] - point[t]]
    }

    /// Moves the windows to the camera. `direction` is the way the light travels, of any length but 0.
    pub fn update(&mut self, direction: Vec3, camera: Vec3) -> [Change; LEVELS] {
        let direction = direction.as_dvec3().normalize();
        let camera = camera.as_dvec3();
        let mut changes = [Change::default(); LEVELS];

        let main = (0..3).max_by(|a, b| direction[*a].abs().total_cmp(&direction[*b].abs())).unwrap_or(1);
        // It stays while it is good enough, so that a sun between two of them doesn't draw everything again and again.
        let axis = match self.axis {
            Some((axis, up)) if direction[axis].abs() > direction[main].abs() * 0.8 && (direction[axis] > 0.0) == up => (axis, up),
            _ => (main, direction[main] > 0.0),
        };
        let above = camera[axis.0] - self.anchor;
        if self.axis != Some(axis) || above.abs() > ANCHOR_STEP * 0.75 {
            self.axis = Some(axis);
            self.anchor = (camera[axis.0] / ANCHOR_STEP).round() * ANCHOR_STEP;
            self.levels.iter_mut().for_each(|l| l.direction = direction);
            changes.iter_mut().for_each(|c| c.stale = true);
        }

        let slope = |d: DVec3| d / d[axis.0];
        let mut catch_up = self.direction == direction;
        for (number, (level, change)) in self.levels.iter_mut().zip(&mut changes).enumerate() {
            if level.direction == direction {
                continue;
            }
            let texel = page_of(number) / f64::from(PAGE_TEXELS);
            let off = (slope(level.direction) - slope(direction)).length() * TRUE_AT > texel * 0.5;
            // Once the sun stands still the levels follow, one a frame.
            if off || catch_up {
                catch_up &= off;
                level.direction = direction;
                change.stale = true;
            }
        }
        self.direction = direction;

        for (number, change) in changes.iter_mut().enumerate() {
            let Level { direction, first } = self.levels[number];
            let place = self.on_plane(axis, direction, camera).map(|v| v / page_of(number));
            let next = [0, 1].map(|side| {
                let middle = f64::from(first[side].saturating_add(PAGES / 2));
                // A page of slack, so that a camera on a border doesn't move it to and fro.
                if (place[side] - middle).abs() <= 1.0 { first[side] } else { place[side].round() as i32 - PAGES / 2 }
            });
            change.moved = [next[0].wrapping_sub(first[0]), next[1].wrapping_sub(first[1])];
            self.levels[number].first = next;
        }
        changes
    }

    pub fn view(&self, number: usize) -> LevelView {
        let axis = self.axis.unwrap_or((1, false));
        let [s, t] = Self::sides(axis);
        let Level { direction, first } = self.levels[number];
        let page = page_of(number);
        let texel = page / f64::from(PAGE_TEXELS);
        let middle = first.map(|f| f64::from(f + PAGES / 2) * page);
        let mut origin = DVec3::ZERO;
        (origin[s], origin[t], origin[axis.0]) = (middle[0], -middle[1], self.anchor);

        let half = page * f64::from(PAGES / 2);
        let slope = direction / direction[axis.0];
        let [mut x, mut y, mut z] = [DVec3::ZERO; 3];
        (x[s], x[axis.0]) = (1.0 / half, -slope[s] / half);
        (y[t], y[axis.0]) = (1.0 / half, -slope[t] / half);
        z[axis.0] = -1.0 / (direction[axis.0] * DEPTH_RANGE);
        let row = |v: DVec3, w: f32| v.as_vec3().extend(w);
        let rows = Mat4::from_cols(row(x, 0.0), row(y, 0.0), row(z, 0.5), Vec4::W);

        let next = self.levels[(number + 1).min(LEVELS - 1)];
        LevelView {
            view_proj: rows.transpose(),
            origin,
            texel,
            lod_scale: (1.0 / (texel * direction[axis.0].abs() * LOD_TEXELS)) as f32,
            wrap: first.map(|f| f.rem_euclid(PAGES) as u32),
            inside: [0, 1].map(|side| first[side] - 2 * next.first[side]),
            turned: next.direction != direction,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texel_of(view: &LevelView, point: DVec3) -> [f64; 2] {
        let clip = view.view_proj.as_dmat4() * (point - view.origin).extend(1.0);
        let texels = f64::from(PAGES as u32 * PAGE_TEXELS);
        [(clip.x * 0.5 + 0.5) * texels, (0.5 - clip.y * 0.5) * texels]
    }
    /// A texel of the world, counted from its origin.
    fn world_texel(clip: &SunClip, level: usize, point: DVec3) -> [f64; 2] {
        let at = texel_of(&clip.view(level), point);
        [0, 1].map(|side| at[side] + f64::from(clip.levels[level].first[side]) * f64::from(PAGE_TEXELS))
    }
    fn suns() -> [Vec3; 6] {
        [
            Vec3::new(0.3, -1.0, 0.2),
            Vec3::new(-1.0, -0.4, 0.3),
            Vec3::new(0.1, -0.5, 1.0),
            Vec3::new(0.2, 1.0, 0.1),
            Vec3::new(1.0, -0.2, -0.1),
            Vec3::new(0.0, -0.1, -1.0),
        ]
    }

    #[test]
    fn points_on_one_ray_share_a_texel_and_the_nearer_has_more_depth() {
        for sun in suns() {
            let mut clip = SunClip::default();
            clip.update(sun, Vec3::new(3.0, 1.0, -8.0));
            for level in 0..LEVELS {
                let view = clip.view(level);
                let point = DVec3::new(3.5, 0.7, -8.2);
                let along = sun.as_dvec3().normalize();
                let [a, b] = [0.0, 6.0].map(|t| point + along * t);
                let ([ax, ay], [bx, by]) = (texel_of(&view, a), texel_of(&view, b));
                assert!((ax - bx).abs() < 0.02 && (ay - by).abs() < 0.02, "{sun} level {level}: {ax} {ay} {bx} {by}");
                let depth = [a, b].map(|p| (view.view_proj.as_dmat4() * (p - view.origin).extend(1.0)).z);
                assert!(((depth[0] - depth[1]) * DEPTH_RANGE - 6.0).abs() < 1e-3, "{sun} level {level}: {depth:?}");
            }
        }
    }

    /// A triangle whose front the light meets is a front in the window too.
    #[test]
    fn fronts_stay_fronts() {
        for sun in suns() {
            let mut clip = SunClip::default();
            clip.update(sun, Vec3::ZERO);
            let view = clip.view(0);
            let normal = -sun.normalize();
            let side = normal.any_orthonormal_vector();
            let corners = [Vec3::ZERO, side, normal.cross(side)];
            let [a, b, c] = corners.map(|p| (view.view_proj * (p - view.origin.as_vec3()).extend(1.0)).truncate().truncate());
            assert!((b - a).perp_dot(c - a) > 0.0, "{sun}");
        }
    }

    #[test]
    fn a_window_holds_what_is_around_the_camera_and_lies_in_the_next() {
        for sun in suns() {
            let mut clip = SunClip::default();
            for step in 0..400 {
                let camera = Vec3::new(step as f32 * 0.37 - 60.0, 2.0 + (step as f32 * 0.1).sin() * 700.0, step as f32 * -1.9);
                clip.update(sun, camera);
                for level in 0..LEVELS {
                    let view = clip.view(level);
                    let middle = f64::from(PAGES as u32 * PAGE_TEXELS) * 0.5;
                    let at = texel_of(&view, camera.as_dvec3());
                    let slack = f64::from(PAGE_TEXELS) * 1.01;
                    assert!(at.iter().all(|v| (v - middle).abs() <= slack), "{sun} level {level}: {at:?}");
                    if level + 1 < LEVELS {
                        let last = view.inside.map(|first| (first + PAGES - 1) >> 1);
                        assert!(view.inside.iter().all(|f| f >> 1 >= 0) && last.iter().all(|l| *l < PAGES), "{:?}", view.inside);
                    }
                }
            }
        }
    }

    /// The grid belongs to the world. Whatever the camera does, a point stays in its texel.
    #[test]
    fn the_grid_does_not_move_with_the_camera() {
        let mut clip = SunClip::default();
        let sun = Vec3::new(0.3, -1.0, 0.2);
        let point = DVec3::new(0.4, 0.3, 0.2);
        clip.update(sun, Vec3::ZERO);
        let before: Vec<_> = (0..LEVELS).map(|l| world_texel(&clip, l, point)).collect();
        let mut moves = 0;
        for step in 1..3000 {
            let changes = clip.update(sun, Vec3::new(step as f32 * 0.003, (step as f32 * 0.01).sin(), step as f32 * 0.002));
            assert!(changes.iter().all(|c| !c.stale));
            moves += changes.iter().filter(|c| c.moved != [0, 0]).count();
            for (level, before) in before.iter().enumerate() {
                let now = world_texel(&clip, level, point);
                assert!((0..2).all(|i| (now[i] - before[i]).abs() < 0.01), "level {level}: {now:?} {before:?}");
            }
        }
        assert!((10..200).contains(&moves), "{moves}");
    }

    /// On the ground the grid stays when the sun moves, and a level is never off by more than half a texel for
    /// things up to 10 m.
    #[test]
    fn a_slow_sun_moves_shadows_over_a_grid_that_stays() {
        let mut clip = SunClip::default();
        let at = |step: usize| Vec3::new(0.3 + step as f32 * 2e-6, -1.0, 0.2);
        clip.update(at(0), Vec3::ZERO);
        let (ground, top) = (DVec3::new(1.4, 0.0, -0.8), DVec3::new(1.4, 10.0, -0.8));
        let before: Vec<_> = (0..LEVELS).map(|l| world_texel(&clip, l, ground)).collect();
        let mut drawn = [0; LEVELS];
        for step in 1..2000 {
            for (level, change) in clip.update(at(step), Vec3::ZERO).iter().enumerate() {
                drawn[level] += usize::from(change.stale);
                let now = world_texel(&clip, level, ground);
                assert!((0..2).all(|i| (now[i] - before[level][i]).abs() < 0.01), "level {level}");
                let mut exact = clip.clone();
                exact.levels[level].direction = at(step).as_dvec3().normalize();
                let [is, should] = [&clip, &exact].map(|c| world_texel(c, level, top));
                assert!((0..2).all(|i| (is[i] - should[i]).abs() < 0.52), "level {level}: {is:?} {should:?}");
            }
        }
        assert!(drawn[0] > drawn[2] && drawn[2] > 0 && drawn[LEVELS - 1] == 0, "{drawn:?}");
        // It stops, and all of them follow.
        let after: usize = (0..20).map(|_| clip.update(at(2000), Vec3::ZERO).iter().filter(|c| c.stale).count()).sum();
        assert!(after >= 1 && clip.levels.iter().all(|l| l.direction == clip.direction), "{after}");
        assert!(clip.update(at(2000), Vec3::ZERO).iter().all(|c| *c == Change::default()));
    }
}
