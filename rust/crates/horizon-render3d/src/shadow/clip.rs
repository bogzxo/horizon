//! The sun's ten levels. Each is a window of 32 x 32 pages around the camera, and each has texels twice as large
//! as the one before.
//!
//! The windows lie on a plane across the axis the sun is nearest to, the ground for a high sun, and points come
//! there along the light. So the grid stays where it is on the ground when the sun moves, and shadow edges slide
//! over it instead of crawling with it. A window moves by whole pages, which keep their places in the table.
//!
//! When the sun moves, the next version of a level is drawn into a spare table over a few frames. Then the two tables
//! change places, so a level is never half drawn, and the levels take turns. Until its turn comes a level has shadows for
//! where the sun was, and whoever reads it looks for them there (`sun_shift` in shadow.wgsl). So edges move in every frame.

use glam::{DVec3, Mat4, Vec3, Vec4};

pub const LEVELS: usize = 10;
/// The number of the spare table's view, behind the levels.
pub const SPARE: usize = LEVELS;
/// Frames in which the spare table is filled. In as many each pixel says once which pages it wants.
pub const TURN: u32 = 4;
/// A quick sun, as in a cutscene, gives a level less than that, and then all pixels say it in each frame. The shadow of something a
/// metre away moves by at most this many metres in a turn, or a level would be too old to find shadows in when all had theirs.
const QUICK: f64 = 0.0033;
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
/// While the sun moves, a shadow in an older level is looked for where it was, and the older the level the less surely it is found.
/// So a turn is worth this much for each metre that the shadow of something 10 m up has moved, over the width of what is looked at
/// around a pixel. Else the coarse levels, whose texels allow a lot, would wait until nothing is found in them.
const AGE_COUNTS: f64 = 22.0;
/// Metres and texels, the wider of the two is what is looked at.
const LOOKED_AT: (f64, f64) = (0.23, 1.5);
/// When the sun has jumped, a level that is off by this many times as much is hidden until it is drawn again.
const JUMP: f64 = 8.0;
/// It has jumped when the shadow of something a metre away moves by more metres than this in one frame, about three degrees. A sun
/// that is on its way never hides a level, however quick it is.
const JUMPED: f64 = 0.05;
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
    /// Add to cached depth to express it in this frame's range.
    pub depth_shift: f32,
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
    /// The grid stays on this plane while the depth range follows the camera.
    grid: f64,
    /// Middle of the depth range along the main axis.
    anchor: f64,
    /// The sun of the last frame.
    direction: DVec3,
    /// The last one is the spare one.
    levels: [Level; LEVELS + 1],
    /// The level that is being drawn in the spare table, and for how many frames more.
    turn: Option<(usize, u32)>,
    /// The camera stands, so the windows lie around it without any slack.
    pub stands: bool,
    /// The sun is so quick that a turn is shorter than [`TURN`].
    quick: bool,
    /// Everything began again in the last frame, on another plane.
    anew: bool,
}

impl Default for SunClip {
    fn default() -> Self {
        let levels = std::array::from_fn(|table| Level { table, ..Level::default() });
        Self { axis: None, grid: 0.0, anchor: 0.0, direction: DVec3::ZERO, levels, turn: None, stands: false, quick: false, anew: false }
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
        let along = (point[axis.0] - self.grid) / direction[axis.0];
        [point[s] - along * direction[s], along * direction[t] - point[t]]
    }

    /// Moves the windows to the camera. `direction` is the way the light travels, of any length but 0. With `at_once`, which is
    /// only to compare with, all levels are drawn for the sun of now in each frame.
    pub fn update(&mut self, direction: Vec3, camera: Vec3, at_once: bool) -> [Change; LEVELS + 1] {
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
        self.anew = self.axis != Some(axis);
        let previous = self.anchor;
        if self.anew || above.abs() > ANCHOR_STEP * 0.75 {
            self.anchor = (camera[axis.0] / ANCHOR_STEP).round() * ANCHOR_STEP;
        }
        if self.anew {
            self.axis = Some(axis);
            self.grid = self.anchor;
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
        // How far it went in this frame.
        let step = if self.direction == DVec3::ZERO { DVec3::ZERO } else { slope(direction) - slope(self.direction) };
        let jumped = step.length() > JUMPED;
        let drifts = crate::trial::SUN_DRIFT.on();
        for (number, (level, change)) in self.levels[..LEVELS].iter_mut().zip(&mut changes).enumerate() {
            if (jumped || !drifts) && off(level.direction, number) > JUMP || at_once && level.direction != direction {
                level.direction = direction;
                change.stale = true;
                self.turn = self.turn.filter(|turn| turn.0 != number);
            }
        }
        if self.turn.is_none() {
            let stands = self.direction == direction;
            // How far it is off when the turn is over. Once the sun stands still all levels follow.
            let step = if jumped { DVec3::ZERO } else { step };
            let frames = if stands || !drifts { TURN } else { (QUICK / step.length().max(1e-9)).clamp(1.0, f64::from(TURN)) as u32 };
            self.quick = frames < TURN;
            let then = (slope(direction) + step * f64::from(frames)).normalize() * direction[axis.0].signum();
            let late = |number: usize| {
                let was = self.levels[number].direction;
                if was == direction { return if stands { 0.0 } else { (slope(was) - slope(then)).length() * TRUE_AT / allowed(number) }; }
                ((slope(was) - slope(then)).length() * TRUE_AT / allowed(number)).max(f64::MIN_POSITIVE)
            };
            // Only a level that is late has a turn. Which of them comes first depends on its age too.
            let worth = |number: usize| {
                let (metres, texels) = LOOKED_AT;
                let around = (texels * page_of(number) / f64::from(PAGE_TEXELS)).max(metres);
                let late = late(number);
                if late > 1.0 && !stands && drifts { late * (1.0 + allowed(number) * AGE_COUNTS / around) } else { late }
            };
            let most = (0..LEVELS).max_by(|a, b| worth(*a).total_cmp(&worth(*b))).unwrap_or(0);
            if late(most) > if stands { 0.0 } else { 1.0 } {
                // As far ahead of the sun as it may be, so that it is right for twice as long.
                let ahead = step.normalize_or_zero() * allowed(most) / TRUE_AT;
                let ahead = if late(most) < 2.0 { ahead } else { DVec3::ZERO };
                let next = if stands { direction } else { (slope(then) + ahead).normalize() * direction[axis.0].signum() };
                self.levels[SPARE] = Level { direction: next, table: self.levels[SPARE].table, first: self.levels[most].first };
                changes[SPARE].stale = true;
                self.turn = Some((most, frames));
            }
        }
        self.direction = direction;

        for (number, change) in changes.iter_mut().enumerate() {
            let Level { direction, first, .. } = self.levels[number];
            let Some(size) = self.size_of(number) else { continue };
            if !change.stale {
                change.depth_shift = ((self.anchor - previous) / (direction[axis.0] * DEPTH_RANGE)) as f32;
            }
            let place = self.on_plane(axis, direction, camera).map(|v| v / page_of(size));
            let next = [0, 1].map(|side| {
                let middle = f64::from(first[side].saturating_add(PAGES / 2));
                // A page of slack, so that a camera on a border doesn't move it to and fro. Once it stands the way there must not
                // show any more, or two equal pictures would want different pages.
                if !self.stands && (place[side] - middle).abs() <= 1.0 { first[side] } else { place[side].round() as i32 - PAGES / 2 }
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

    /// Whether the spare table is filled so quickly that all pixels have to say in each frame which pages they want.
    pub fn is_quick(&self) -> bool {
        self.quick && self.turn.is_some()
    }

    /// Whether the clip already has a projection plane.
    #[cfg(test)]
    pub fn has_plane(&self) -> bool {
        self.axis.is_some()
    }

    /// Whether none of the levels has anything of the frame before, because they are the first or lie on another plane now.
    pub fn is_anew(&self) -> bool {
        self.anew
    }

    /// Whether every level is drawn for the sun of the last frame.
    pub fn is_settled(&self) -> bool {
        self.turn.is_none() && self.levels[..LEVELS].iter().all(|level| level.direction == self.direction)
    }

    /// Metres that the shadow of something a metre away has moved since the oldest level was drawn, 0 when all of them are drawn for
    /// the sun of the last frame.
    pub fn drift(&self) -> f32 {
        self.levels[..LEVELS].iter().map(|level| (level.direction - self.direction).length()).fold(0.0, f64::max) as f32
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
        (origin[s], origin[t], origin[axis.0]) = (middle[0], -middle[1], self.grid);
        // Sliding along the light changes only depth. Recompute in f64 so a
        // long ride does not accumulate transverse error in the page grid.
        origin += direction * ((self.anchor - self.grid) / direction[axis.0]);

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

    /// After two ways to the same place the windows may lie differently as long as the camera moves. Once it stands they don't.
    #[test]
    fn the_windows_of_a_camera_that_stands_do_not_depend_on_the_way() {
        let sun = Vec3::new(0.3, -0.8, 0.52);
        let stand = Vec3::new(3.1, 1.7, -5.3);
        let after = |way: Vec3| {
            let mut clip = SunClip::default();
            for at in [Vec3::ZERO, way, way * 0.5, Vec3::ZERO] {
                clip.update(sun, stand + at, false);
            }
            let windows = |clip: &SunClip| std::array::from_fn::<_, LEVELS, _>(|level| clip.levels[level].first);
            let on_the_way = windows(&clip);
            clip.stands = true;
            clip.update(sun, stand, false);
            (on_the_way, windows(&clip))
        };
        let straight = after(Vec3::ZERO);
        let mut differs = false;
        for way in [Vec3::new(6.0, 0.0, -9.0), Vec3::new(-7.0, 0.5, -4.0), Vec3::new(0.9, 0.0, 0.4)] {
            let found = after(way);
            assert_eq!(found.1, straight.1, "after {way}");
            differs |= found.0 != straight.0;
        }
        assert!(differs, "these ways say nothing about the slack");
    }

    #[test]
    fn crossing_the_depth_anchor_is_not_a_new_sun() {
        let mut clip = SunClip::default();
        let sun = Vec3::new(0.64, -0.615, 0.46);
        assert!(!clip.has_plane());
        clip.update(sun, Vec3::X * 480.0, false);
        assert!(clip.has_plane());
        clip.update(sun, Vec3::X * 128.0, false);
        assert!(!clip.is_anew());
        let changes = clip.update(sun, Vec3::X * 127.0, false);
        assert!(!clip.is_anew());
        assert!(changes[..LEVELS].iter().all(|c| !c.stale && c.depth_shift < 0.0));
    }

    #[test]
    fn old_depth_tracks_the_same_texel_across_axis_and_diagonal_rides() {
        for sun in suns() {
            let mut clip = SunClip::default();
            let main = (0..3).max_by(|&a, &b| sun[a].abs().total_cmp(&sun[b].abs())).unwrap();
            for mut ride in [Vec3::ZERO, Vec3::new(1.0, 0.0, -1.0)] {
                ride[main] = 1.0;
                clip.update(sun, ride * 512.0, false);
                for step in [-1.0, 1.0] {
                    let edge = if step < 0.0 { 128.0 } else { 384.0 };
                    let point = (ride * edge).as_dvec3();
                    clip.update(sun, point.as_vec3(), false);
                    let before: [_; LEVELS] = std::array::from_fn(|l| (clip.view(l), world_texel(&clip, l, point)));
                    let changes = clip.update(sun, ride * (edge + step), false);
                    for (l, (old, texel)) in before.iter().enumerate() {
                        let now = world_texel(&clip, l, point);
                        let depth = |v: &LevelView| (v.view_proj.as_dmat4() * (point - v.origin).extend(1.0)).z;
                        assert!(!changes[l].stale && changes[l].depth_shift != 0.0);
                        assert!((0..2).all(|i| (now[i] - texel[i]).abs() < 0.02));
                        let corrected = depth(old) + f64::from(changes[l].depth_shift);
                        assert!((corrected - depth(&clip.view(l))).abs() * DEPTH_RANGE < 0.001);
                    }
                }
            }
        }
    }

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
            clip.update(sun, Vec3::new(3.0, 1.0, -8.0), false);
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
            clip.update(sun, Vec3::ZERO, false);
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
                clip.update(sun, camera, false);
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
        clip.update(sun, Vec3::ZERO, false);
        let before: Vec<_> = (0..LEVELS).map(|l| world_texel(&clip, l, point)).collect();
        let mut moves = 0;
        for step in 1..3000 {
            let changes = clip.update(sun, Vec3::new(step as f32 * 0.003, (step as f32 * 0.01).sin(), step as f32 * 0.002), false);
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
        clip.update(at(0), Vec3::ZERO, false);
        let (ground, top) = (DVec3::new(1.4, 0.0, -0.8), DVec3::new(1.4, 10.0, -0.8));
        let before: Vec<_> = (0..LEVELS).map(|l| world_texel(&clip, l, ground)).collect();
        let mut drawn = [0u32; LEVELS];
        for step in 1..8000 {
            let changes = clip.update(at(step), Vec3::ZERO, false);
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
        let after: usize = (0..60).map(|_| clip.update(at(8000), Vec3::ZERO, false).iter().filter(|c| c.stale).count()).sum();
        assert!(after >= 1 && clip.is_settled(), "{after}");
        assert!(clip.levels[..LEVELS].iter().all(|l| l.direction == clip.direction));
        // However quick it is, no level is hidden while it is on its way, and none gets so old that nobody finds a shadow in it.
        for (quick, fine, coarse) in [(5e-4, 0.035, 0.18), (2e-3, 0.035, 0.2), (8e-3, 0.12, 0.7)] {
            let mut clip = SunClip::default();
            let at = |step: usize| Vec3::new(0.3 + step as f32 * quick, -1.0, 0.2);
            clip.update(at(0), Vec3::ZERO, false);
            let mut most = [0f64; LEVELS];
            for step in 1..(1.2 / quick).min(1500.0) as usize {
                let changes = clip.update(at(step), Vec3::ZERO, false);
                assert!(clip.is_anew() || changes[..LEVELS].iter().all(|change| !change.stale), "a level is hidden in step {step}, {quick}");
                for (most, level) in most.iter_mut().zip(&clip.levels) {
                    *most = most.max((level.direction - clip.direction).length());
                }
            }
            println!("{quick} a frame: the levels are off by up to {most:.3?}");
            assert!(most[..6].iter().all(|off| *off < fine) && most.iter().all(|off| *off < coarse), "{quick}: {most:.3?}");
        }
        // It jumps, and the fine levels don't wait.
        let far = Vec3::new(0.5, -1.0, 0.2);
        assert_eq!(clip.drift(), 0.0);
        assert!(clip.update(far, Vec3::ZERO, false)[..6].iter().all(|change| change.stale));
        assert!(clip.drift() > 0.1, "the coarse levels are still those of the old sun");
        (0..60).for_each(|_| _ = clip.update(far, Vec3::ZERO, false));
        assert!(clip.is_settled());
    }
}
