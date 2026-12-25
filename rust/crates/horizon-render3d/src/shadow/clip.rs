//! The sun's ten levels. Each is a window of 32 x 32 pages around the camera, and each has texels twice as large
//! as the one before.
//!
//! The windows lie on a plane across the axis the sun is nearest to, the ground for a high sun, and points come
//! there along the light. So the grid stays where it is on the ground when the sun moves, and shadow edges slide
//! over it instead of crawling with it. A window moves by whole pages, which keep their places in the table.
//!
//! When the sun moves, the next version of a level is drawn into a spare table over a few frames. Then the two tables
//! change places, so a level is never half drawn, and the levels take turns.

use glam::{DVec3, Mat4, Vec3, Vec4};

pub const LEVELS: usize = 10;
/// The number of the spare table's view, behind the levels.
pub const SPARE: usize = LEVELS;
/// Frames in which the spare table is filled. In as many each pixel says once which pages it wants.
pub const TURN: u32 = 4;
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
/// metres above the ground would be off by half a texel, or by a tenth of the sun's width where that is more. An edge is
/// as soft as the sun is wide, so nobody sees that.
const TRUE_AT: f64 = 10.0;
const TENTH_OF_THE_SUN: f64 = 0.000_93;
/// A sun that is off by this many times as much has jumped. Then a level is hidden until it is drawn again.
const JUMP: f64 = 8.0;
/// Texels a drawn cluster may be off.
pub const LOD_TEXELS: f64 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Level {
    /// The way the light travels.
    direction: DVec3,
    /// Page of the window's corner, counted from the origin of the world. Rows go down.
    first: [i32; 2],
    table: usize,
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
    /// The number of its table.
    pub table: usize,
    /// This window's first page, counted from twice that of the next level. For the spare one it is the first page of the
    /// next finer level.
    pub inside: [i32; 2],
    /// The next level was drawn for another direction.
    pub turned: bool,
}

#[derive(Clone, Debug)]
pub struct SunClip {
    /// 0 to 2, and whether the light goes up along it. `None` before the first frame.
    axis: Option<(usize, bool)>,
    /// Where the plane crosses the axis.
    anchor: f64,
    /// The sun of the last frame.
    direction: DVec3,
    /// The last one is the spare one.
    levels: [Level; LEVELS + 1],
    /// The level that is being drawn in the spare table, and for how many frames more.
    turn: Option<(usize, u32)>,
}

impl Default for SunClip {
    fn default() -> Self {
        let levels = std::array::from_fn(|table| Level { table, ..Level::default() });
        Self { axis: None, anchor: 0.0, direction: DVec3::ZERO, levels, turn: None }
    }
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
    pub fn update(&mut self, direction: Vec3, camera: Vec3) -> [Change; LEVELS + 1] {
        let direction = direction.as_dvec3().normalize();
        let camera = camera.as_dvec3();
        let mut changes = [Change::default(); LEVELS + 1];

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
            self.turn = None;
        }

        let slope = |d: DVec3| d / d[axis.0];
        // Each frame uses up one, and after the last the new version takes the level's place.
        self.turn = match self.turn {
            Some((level, 1)) => {
                self.levels.swap(level, SPARE);
                None
            }
            turn => turn.map(|(level, left)| (level, left - 1)),
        };
        let allowed = |number: usize| (page_of(number) / f64::from(PAGE_TEXELS) * 0.5).max(TENTH_OF_THE_SUN * TRUE_AT);
        let off = |d: DVec3, number: usize| (slope(d) - slope(direction)).length() * TRUE_AT / allowed(number);
        for (number, (level, change)) in self.levels[..LEVELS].iter_mut().zip(&mut changes).enumerate() {
            if off(level.direction, number) > JUMP {
                level.direction = direction;
                change.stale = true;
                self.turn = self.turn.filter(|turn| turn.0 != number);
            }
        }
        if self.turn.is_none() {
            let stands = self.direction == direction;
            // How far it is off when the turn is over. Once the sun stands still all levels follow.
            let step = if stands { DVec3::ZERO } else { slope(direction) - slope(self.direction) };
            let then = (slope(direction) + step * f64::from(TURN)).normalize() * direction[axis.0].signum();
            let late = |number: usize| {
                let was = self.levels[number].direction;
                if was == direction { return if stands { 0.0 } else { (slope(was) - slope(then)).length() * TRUE_AT / allowed(number) }; }
                ((slope(was) - slope(then)).length() * TRUE_AT / allowed(number)).max(f64::MIN_POSITIVE)
            };
            let most = (0..LEVELS).max_by(|a, b| late(*a).total_cmp(&late(*b))).unwrap_or(0);
            if late(most) > if stands { 0.0 } else { 1.0 } {
                // As far ahead of the sun as it may be, so that it is right for twice as long.
                let ahead = step.normalize_or_zero() * allowed(most) / TRUE_AT;
                let ahead = if late(most) < 2.0 { ahead } else { DVec3::ZERO };
                let next = if stands { direction } else { (slope(then) + ahead).normalize() * direction[axis.0].signum() };
                self.levels[SPARE] = Level { direction: next, table: self.levels[SPARE].table, first: self.levels[most].first };
                changes[SPARE].stale = true;
                self.turn = Some((most, TURN));
            }
        }
        self.direction = direction;

        for (number, change) in changes.iter_mut().enumerate() {
            let Level { direction, first, .. } = self.levels[number];
            let Some(size) = self.size_of(number) else { continue };
            let place = self.on_plane(axis, direction, camera).map(|v| v / page_of(size));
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

    /// The level whose texels a view has. `None` for the spare one while it is empty.
    fn size_of(&self, number: usize) -> Option<usize> {
        if number < LEVELS { Some(number) } else { self.turn.map(|turn| turn.0) }
    }

    /// The level that is being drawn in the spare table, and in how many frames it is used, this one counted.
    pub fn turn(&self) -> Option<(usize, u32)> {
        self.turn
    }

    /// Whether it has no levels yet.
    pub fn is_new(&self) -> bool {
        self.axis.is_none()
    }

    /// Whether every level is drawn for the sun of the last frame.
    pub fn is_settled(&self) -> bool {
        self.turn.is_none() && self.levels[..LEVELS].iter().all(|level| level.direction == self.direction)
    }

    /// Whether all levels are drawn for the same direction, be it that of the sun or an older one.
    pub fn is_even(&self) -> bool {
        self.levels[..LEVELS].iter().all(|level| level.direction == self.levels[0].direction)
    }

    pub fn view(&self, number: usize) -> LevelView {
        let axis = self.axis.unwrap_or((1, false));
        let [s, t] = Self::sides(axis);
        let Level { direction, first, table } = self.levels[number];
        let size = self.size_of(number).unwrap_or(0);
        let page = page_of(size);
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
        let inside = if number == SPARE {
            let finer = self.levels[size.saturating_sub(1)].first;
            [0, 1].map(|side| finer[side] - 2 * first[side])
        } else {
            [0, 1].map(|side| first[side] - 2 * next.first[side])
        };
        LevelView {
            view_proj: rows.transpose(),
            origin,
            texel,
            lod_scale: (1.0 / (texel * direction[axis.0].abs() * LOD_TEXELS)) as f32,
            wrap: first.map(|f| f.rem_euclid(PAGES) as u32),
            table,
            inside,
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
        let mut drawn = [0u32; LEVELS];
        for step in 1..8000 {
            let changes = clip.update(at(step), Vec3::ZERO);
            assert!(changes[..LEVELS].iter().all(|change| !change.stale), "a level is hidden in step {step}");
            if changes[SPARE].stale {
                drawn[clip.turn().unwrap().0] += 1;
            }
            for level in 0..LEVELS {
                let now = world_texel(&clip, level, ground);
                assert!((0..2).all(|i| (now[i] - before[level][i]).abs() < 0.01), "level {level}");
                let mut exact = clip.clone();
                exact.levels[level].direction = at(step).as_dvec3().normalize();
                let [is, should] = [&clip, &exact].map(|c| world_texel(c, level, top));
                let texel = page_of(level) / f64::from(PAGE_TEXELS);
                let most = (0.5 * texel).max(TENTH_OF_THE_SUN * TRUE_AT) * 1.1;
                assert!((0..2).all(|i| (is[i] - should[i]).abs() * texel < most), "level {level}: {is:?} {should:?}");
            }
            let mut tables: Vec<_> = clip.levels.iter().map(|l| l.table).collect();
            tables.sort_unstable();
            assert!(tables.iter().copied().eq(0..=LEVELS));
        }
        assert!(drawn[0] > 0 && drawn[0].abs_diff(drawn[2]) <= 1 && drawn[0] > drawn[5] && drawn[LEVELS - 1] == 0, "{drawn:?}");
        // It stops, and all of them follow, one after the other.
        let after: usize = (0..60).map(|_| clip.update(at(8000), Vec3::ZERO).iter().filter(|c| c.stale).count()).sum();
        assert!(after >= 1 && clip.is_settled(), "{after}");
        assert!(clip.levels[..LEVELS].iter().all(|l| l.direction == clip.direction));
        // It jumps, and the fine levels don't wait.
        let far = Vec3::new(0.5, -1.0, 0.2);
        assert!(clip.is_even());
        assert!(clip.update(far, Vec3::ZERO)[..6].iter().all(|change| change.stale));
        assert!(!clip.is_even(), "the coarse levels are still those of the old sun");
        (0..60).for_each(|_| _ = clip.update(far, Vec3::ZERO));
        assert!(clip.is_settled());
    }
}
