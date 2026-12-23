//! Which local lights have shadow views, and what these look at: one for a narrow spot, six for everything else.
//! A light keeps its views while it stays the same, so what was drawn for it stays right. One that moves gets a second set
//! where it is now, which fills up over some frames while the first is still on show, and then takes its place. So its
//! shadow follows it some frames late instead of being gone for as long as it moves.

use std::f32::consts::FRAC_PI_2;

use glam::{Mat4, Vec3, Vec4};
use horizon_nanite::gpu::GpuLight;

use super::clip::PAGE_TEXELS;
use crate::resources::MAX_LIGHTS;

/// Views for all lights together.
pub const LOCAL_VIEWS: usize = 256;
/// Lights that can have shadows at a time.
pub const SHADOW_LIGHTS: usize = 256;
/// Pages a side of the finest of a view's four levels, `LOCAL_SIDE` in views.wgsl. Each pixel asks for the level it needs.
const SIDE: u32 = 8;
const LIGHT_SPOT: u32 = 1;
/// A spot wider than this from its axis, in radians, is drawn as a cube. One view would stretch too much.
const WIDEST_SPOT: f32 = 80.0 / 180.0 * std::f32::consts::PI;
/// Texels a drawn cluster may be off.
const LOD_TEXELS: f32 = 1.0;
/// Frames after which the next views of a light take over, though something may still be missing in them.
const LONGEST: u32 = 30;
/// Frames a light that has moved waits for room for its next views. Then the ones it has are drawn anew, and its shadow is
/// gone until they are there.
const LONGEST_WAIT: u32 = 120;
/// Views that only lights that move get, enough for two cubes at a time.
const FOR_MOVING: usize = 12;

/// What a light's views depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shape {
    position: Vec3,
    range: f32,
    /// Zero for a light that shines everywhere.
    direction: Vec3,
    /// The tangent of half the angle a view covers.
    reach: f32,
    near: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    /// The place of the first view, and their number. 0 for a light without.
    pub first: u32,
    pub count: u32,
    shape: Shape,
}

impl Held {
    pub fn position(&self) -> Vec3 {
        self.shape.position
    }
}

/// When the next views of a light may take over.
pub struct Progress<'a> {
    /// The number of this frame.
    pub clock: u32,
    /// All that is wanted is drawn in this frame, so nothing has to wait.
    pub at_once: bool,
    /// Whether nothing was missing in these views in some frame since the one with this number.
    pub done: &'a dyn Fn(&Held, u32) -> bool,
}

/// One view, for the shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalView {
    /// Relative to the light.
    pub view_proj: Mat4,
    pub position: Vec3,
    pub range: f32,
    pub near: f32,
    pub side: u32,
    /// Metres at a distance of one metre along the axis.
    pub texel: f32,
    pub lod_scale: f32,
}

pub struct LocalViews {
    held: Vec<Held>,
    /// Those that are being filled for a light that has moved, and the frame they are from. 0 of them for a light without.
    next: Vec<(Held, u32)>,
    /// Since when a light that has moved waits for its next views.
    waits: Vec<Option<u32>>,
    /// Those that wait, sorted.
    turns: Vec<(u32, u32)>,
    /// How many views are on show.
    used: usize,
    /// The light each view belongs to, plus 1.
    owner: [u32; LOCAL_VIEWS],
    /// How large each light looks, and its number.
    order: Vec<(f32, u32)>,
}

/// Forward, right and up of the faces +X, -X, +Y, -Y, +Z, -Z.
const FACES: [[Vec3; 3]; 6] = [
    [Vec3::X, Vec3::Z, Vec3::Y],
    [Vec3::NEG_X, Vec3::NEG_Z, Vec3::Y],
    [Vec3::Y, Vec3::X, Vec3::Z],
    [Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z],
    [Vec3::Z, Vec3::NEG_X, Vec3::Y],
    [Vec3::NEG_Z, Vec3::X, Vec3::Y],
];

fn shape_of(light: &GpuLight) -> Option<Shape> {
    let (position, direction) = (Vec3::from(light.position), Vec3::from(light.direction));
    if light.shadow == 0 || light.range.is_nan() || light.range <= 0.0 || !position.is_finite() {
        return None;
    }
    let near = light.source_radius.max(0.02).min(light.range * 0.5);
    let around = Shape { position, range: light.range, direction: Vec3::ZERO, reach: 1.0, near };
    let half = light.cos_outer.clamp(-1.0, 1.0).acos();
    if light.kind != LIGHT_SPOT || half > WIDEST_SPOT || direction.length_squared() < 1e-6 {
        return Some(around);
    }
    // A little wider than the cone, for the filter.
    Some(Shape { direction: direction.normalize(), reach: (half * 1.05 + 0.01).min(FRAC_PI_2 * 0.92).tan(), ..around })
}

impl LocalViews {
    pub fn new() -> Self {
        let most = MAX_LIGHTS as usize;
        Self {
            held: vec![Held::default(); most],
            next: vec![Default::default(); most],
            waits: vec![None; most],
            turns: Vec::with_capacity(most),
            used: 0,
            owner: [0; LOCAL_VIEWS],
            order: Vec::with_capacity(most),
        }
    }

    pub fn held(&self) -> &[Held] {
        &self.held
    }

    /// Those on show, and with `true` those that are being filled, with the numbers of their lights.
    pub fn all(&self) -> impl Iterator<Item = (usize, &Held, bool)> {
        let held = self.held.iter().enumerate().map(|(light, held)| (light, held, false));
        let next = self.next.iter().enumerate().map(|(light, (held, _))| (light, held, true));
        held.chain(next).filter(|(_, held, _)| held.count != 0)
    }

    /// Whether some light still has its shadow from where it was.
    pub fn is_late(&self) -> bool {
        self.next.iter().any(|(next, _)| next.count != 0) || self.waits.iter().any(Option::is_some)
    }

    fn free(&mut self, held: Held) {
        self.owner[held.first as usize..][..held.count as usize].fill(0);
    }

    fn give_back(&mut self, light: usize) {
        let (held, (next, _)) = (std::mem::take(&mut self.held[light]), std::mem::take(&mut self.next[light]));
        self.used -= held.count as usize;
        self.waits[light] = None;
        self.free(held);
        self.free(next);
    }

    /// A light with views is elsewhere or has another shape than the one they were made for, or it was so before.
    fn follow(&mut self, light: usize, shape: Shape, progress: &Progress<'_>, changed: &mut impl FnMut(usize)) {
        let (next, since) = self.next[light];
        if next.count != 0 {
            if progress.at_once {
                self.free(next);
            } else if progress.clock.wrapping_sub(since) >= LONGEST || (progress.done)(&next, since) {
                self.free(self.held[light]);
                self.held[light] = next;
            } else {
                return;
            }
            self.next[light] = Default::default();
        }
        if self.held[light].shape == shape {
            self.waits[light] = None;
        } else if progress.at_once {
            self.draw_anew(light, shape, changed);
        } else {
            self.waits[light].get_or_insert(progress.clock);
        }
    }

    fn draw_anew(&mut self, light: usize, shape: Shape, changed: &mut impl FnMut(usize)) {
        self.waits[light] = None;
        let held = &mut self.held[light];
        held.shape = shape;
        (held.first..held.first + held.count).for_each(|view| changed(view as usize));
    }

    /// Gives lights that have moved their next views, first those that have waited longest.
    fn begin_next(&mut self, lights: &[GpuLight], clock: u32, changed: &mut impl FnMut(usize)) {
        self.turns.clear();
        let waits = self.waits.iter().enumerate();
        self.turns.extend(waits.filter_map(|(light, since)| since.map(|since| (since, light as u32))));
        self.turns.sort_unstable();
        for at in 0..self.turns.len() {
            let (since, light) = (self.turns[at].0, self.turns[at].1 as usize);
            let Some(shape) = lights.get(light).and_then(shape_of) else { continue };
            let count = self.held[light].count;
            if let Some(first) = self.room(count as usize) {
                self.owner[first..first + count as usize].fill(light as u32 + 1);
                self.next[light] = (Held { first: first as u32, count, shape }, clock);
                self.waits[light] = None;
                (first..first + count as usize).for_each(&mut *changed);
            } else if clock.wrapping_sub(since) >= LONGEST_WAIT {
                self.draw_anew(light, shape, changed);
            }
        }
    }

    /// Room for the first views of a light. Some views are left for lights that move.
    fn first_room(&mut self, count: usize) -> Option<usize> {
        if self.used + count > LOCAL_VIEWS - FOR_MOVING {
            return None;
        }
        self.room(count).or_else(|| {
            let moving = self.next.iter().position(|(next, _)| next.count as usize >= count)?;
            let (next, _) = std::mem::take(&mut self.next[moving]);
            self.free(next);
            self.room(count)
        })
    }

    /// Cubes fill the views from the front in steps of six, and spots from the end.
    fn room(&self, count: usize) -> Option<usize> {
        let free = |first: &usize| self.owner[*first..first + count].iter().all(|o| *o == 0);
        if count == 1 { (0..LOCAL_VIEWS).rev().find(free) } else { (0..=LOCAL_VIEWS - count).step_by(count).find(free) }
    }

    /// Takes in the lights of a frame. `pixel` gives the size of a pixel at a point in the view that is nearest
    /// to it, in metres. `changed` is called for every view that has to be drawn again.
    pub fn update(
        &mut self,
        lights: &[GpuLight],
        progress: &Progress<'_>,
        pixel: impl Fn(Vec3, f32) -> f32,
        mut changed: impl FnMut(usize),
    ) {
        self.order.clear();
        for number in 0..self.held.len() {
            let shape = lights.get(number).and_then(shape_of);
            let held = self.held[number];
            let Some(shape) = shape else {
                self.give_back(number);
                continue;
            };
            let count = if shape.direction == Vec3::ZERO { 6 } else { 1 };
            if held.count != 0 && held.count != count {
                self.give_back(number);
            }
            let pixel = pixel(shape.position, shape.range).max(1e-6);
            if self.held[number].count == count {
                self.follow(number, shape, progress, &mut changed);
            } else {
                self.held[number].shape = shape;
            }
            let held = &self.held[number];
            // Those that have views keep them against lights that are only a little larger.
            self.order.push((shape.range / pixel * if held.count != 0 { 1.5 } else { 1.0 }, number as u32));
        }

        self.order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for at in 0..self.order.len().min(SHADOW_LIGHTS) {
            let light = self.order[at].1 as usize;
            if self.held[light].count != 0 {
                continue;
            }
            let count = if self.held[light].shape.direction == Vec3::ZERO { 6 } else { 1 };
            let mut room = self.first_room(count);
            if room.is_none() {
                // The least important light whose views are enough makes room, if there is one.
                let less = self.order[at + 1..].iter().rev().map(|(_, light)| *light as usize);
                if let Some(less) = less.into_iter().find(|l| self.held[*l].count as usize >= count) {
                    self.give_back(less);
                    room = self.first_room(count);
                }
            }
            let Some(first) = room else { continue };
            self.owner[first..first + count].fill(light as u32 + 1);
            self.used += count;
            (self.held[light].first, self.held[light].count) = (first as u32, count as u32);
            (first..first + count).for_each(&mut changed);
        }
        // More lights than the marking pass has places for.
        for at in SHADOW_LIGHTS..self.order.len() {
            self.give_back(self.order[at].1 as usize);
        }
        self.begin_next(lights, progress.clock, &mut changed);
    }

    pub fn view(&self, held: &Held, face: u32) -> LocalView {
        let Shape { position, range, direction, reach, near } = held.shape;
        let [forward, right, up] = if direction == Vec3::ZERO {
            FACES[face as usize]
        } else {
            let right = direction.any_orthonormal_vector();
            [direction, right, right.cross(direction)]
        };
        let row = |v: Vec3| (v / reach).extend(0.0);
        let rows = Mat4::from_cols(row(right), row(up), Vec4::W * near, forward.extend(0.0));
        let texels = (SIDE * PAGE_TEXELS) as f32;
        LocalView {
            view_proj: rows.transpose(),
            position,
            range,
            near,
            side: SIDE,
            texel: 2.0 * reach / texels,
            lod_scale: 0.5 * texels / (reach * LOD_TEXELS),
        }
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    fn omni(position: Vec3, range: f32) -> GpuLight {
        GpuLight { position: position.into(), range, shadow: 1, ..Zeroable::zeroed() }
    }
    fn spot(position: Vec3, direction: Vec3, degrees: f32) -> GpuLight {
        let cos_outer = degrees.to_radians().cos();
        GpuLight { kind: LIGHT_SPOT, direction: direction.into(), cos_outer, ..omni(position, 10.0) }
    }
    fn changed(views: &mut LocalViews, lights: &[GpuLight], pixel: f32) -> Vec<usize> {
        let mut out = vec![];
        let progress = Progress { clock: 0, at_once: true, done: &|_, _| false };
        views.update(lights, &progress, |_, _| pixel, |view| out.push(view));
        out.sort_unstable();
        out
    }

    #[test]
    fn a_light_that_stays_the_same_keeps_its_views() {
        let mut views = LocalViews::new();
        let mut lights = vec![omni(Vec3::ZERO, 5.0), spot(Vec3::Y, Vec3::NEG_Y, 30.0), spot(Vec3::X, Vec3::NEG_Y, 85.0)];
        assert_eq!(changed(&mut views, &lights, 0.01).len(), 13);
        let before = views.held().to_vec();
        assert_eq!(before.iter().map(|h| h.count).collect::<Vec<_>>()[..4], [6, 1, 6, 0]);
        for step in 0..50 {
            // The camera comes a little nearer and goes again.
            assert_eq!(changed(&mut views, &lights, 0.01 + (step % 5) as f32 * 0.0003), [0usize; 0]);
        }
        assert_eq!(views.held(), before);
        lights[1].position[0] += 0.1;
        assert_eq!(changed(&mut views, &lights, 0.01), [before[1].first as usize]);
        lights[0].shadow = 0;
        assert_eq!(changed(&mut views, &lights, 0.01), [0usize; 0]);
        assert_eq!(views.held()[0], Held::default());
    }

    /// The shadow on show stays where it was until the next one is there, and the last place is always reached.
    #[test]
    fn the_views_of_a_light_that_moves_follow_it() {
        let mut views = LocalViews::new();
        let mut light = omni(Vec3::ZERO, 5.0);
        changed(&mut views, &[light], 0.01);
        let step = |views: &mut LocalViews, light: GpuLight, clock: u32, done: bool| {
            let mut out = vec![];
            let progress = Progress { clock, at_once: false, done: &|_, _| done };
            views.update(&[light], &progress, |_, _| 0.01, |view| out.push(view));
            (out, views.held()[0].first, views.held()[0].position().x, views.is_late())
        };
        light.position[0] = 1.0;
        assert_eq!(step(&mut views, light, 1, false), ((6..12).collect(), 0, 0.0, true));
        light.position[0] = 2.0;
        assert_eq!(step(&mut views, light, 2, false), (vec![], 0, 0.0, true));
        // The next views take over, and the first ones fill up for where the light is by now.
        assert_eq!(step(&mut views, light, 3, true), ((0..6).collect(), 6, 1.0, true));
        assert_eq!(step(&mut views, light, 3 + LONGEST - 1, false), (vec![], 6, 1.0, true));
        assert_eq!(step(&mut views, light, 3 + LONGEST, false), (vec![], 0, 2.0, false));
        assert_eq!(views.owner.iter().filter(|owner| **owner != 0).count(), 6);
        light.shadow = 0;
        light.position[0] = 3.0;
        step(&mut views, light, 40, false);
        assert!(views.owner.iter().all(|owner| *owner == 0));
    }

    /// With all views taken, lights that move follow in turns, two at a time, and no shadow is hidden for that.
    #[test]
    fn many_lights_that_move_take_turns() {
        let mut views = LocalViews::new();
        let mut lights: Vec<_> = (0..42).map(|i| omni(Vec3::X * i as f32, 5.0)).collect();
        changed(&mut views, &lights, 0.01);
        assert_eq!(views.held().iter().filter(|held| held.count != 0).count(), 40);
        let mut step = |views: &mut LocalViews, clock: u32, by: f32| {
            lights.iter_mut().for_each(|light| light.position[1] += by);
            // Views are filled in three frames.
            let progress = Progress { clock, at_once: false, done: &|_, since| clock - since >= 3 };
            let shown: Vec<_> = views.held().iter().filter(|held| held.count != 0).map(|held| held.first).collect();
            let mut out = vec![];
            views.update(&lights, &progress, |_, _| 0.01, |view| out.push(view as u32));
            let hides = |held: &Held| held.count != 0 && shown.contains(&held.first) && out.contains(&held.first);
            assert!(!views.held().iter().any(hides), "a shadow is hidden in frame {clock}");
            (out.len(), views.held()[..40].iter().map(|held| held.position().y).fold(f32::MAX, f32::min))
        };
        for clock in 1..=200 {
            let (changed, last) = step(&mut views, clock, 0.01);
            assert!(changed <= 12);
            // Twenty turns of three frames, and those before.
            assert!(clock as f32 * 0.01 - last < 1.3, "one is still at {last} in frame {clock}");
        }
        let mut clock = 200;
        while views.is_late() {
            clock += 1;
            step(&mut views, clock, 0.0);
            assert!(clock < 400);
        }
        assert!(views.held()[..40].iter().all(|held| (held.position().y - 2.0).abs() < 1e-3));
        assert_eq!(views.owner.iter().filter(|owner| **owner != 0).count(), 240);
    }

    /// Every direction is seen by one face, the way `cube_face` in `shadow.wgsl` picks it, and fronts stay fronts.
    #[test]
    fn six_faces_see_every_direction() {
        let mut views = LocalViews::new();
        changed(&mut views, &[omni(Vec3::ZERO, 5.0), spot(Vec3::ZERO, Vec3::new(0.3, -1.0, 0.2), 30.0)], 0.01);
        let face = |d: Vec3| {
            let a = d.abs();
            let axis = if a.x >= a.y && a.x >= a.z { 0 } else if a.y >= a.z { 1 } else { 2 };
            axis * 2 + usize::from(d[axis] < 0.0)
        };
        for i in 0..2000 {
            let at = |k: i32| ((i * k % 1009) as f32 / 1009.0 - 0.5) * 4.0;
            let point = Vec3::new(at(7), at(31), at(173));
            if point.length() < 0.1 {
                continue;
            }
            let clip = views.view(&views.held()[0], face(point) as u32).view_proj * point.extend(1.0);
            assert!(clip.w > 0.0 && clip.x.abs() <= clip.w * 1.0001 && clip.y.abs() <= clip.w * 1.0001, "{point}");
        }
        for (light, face) in (0..6).map(|f| (0, f)).chain([(1, 0)]) {
            let m = views.view(&views.held()[light], face).view_proj;
            let forward = m.row(3).truncate();
            let side = forward.any_orthonormal_vector();
            // Its front looks back at the light.
            let corners = [Vec3::ZERO, side, (-forward).cross(side)].map(|p| m * (forward + p * 0.2).extend(1.0));
            let [a, b, c] = corners.map(|c| c.truncate().truncate() / c.w);
            assert!((b - a).perp_dot(c - a) > 0.0, "light {light}, face {face}");
        }
    }

    #[test]
    fn the_largest_lights_get_the_views() {
        let mut views = LocalViews::new();
        let mut lights: Vec<_> = (0..60).map(|i| omni(Vec3::X * i as f32, 1.0 + i as f32)).collect();
        changed(&mut views, &lights, 0.01);
        let have = |views: &LocalViews| (0..70).filter(|i| views.held()[*i].count != 0).collect::<Vec<_>>();
        // Room for two is left for those that move.
        assert_eq!(have(&views), (20..60).collect::<Vec<_>>());
        // One that is a little larger than the smallest has to wait, and one that is far larger does not.
        lights.push(omni(Vec3::ZERO, 22.0));
        assert_eq!(changed(&mut views, &lights, 0.01), [0usize; 0]);
        lights[60].range = 100.0;
        assert_eq!(changed(&mut views, &lights, 0.01).len(), 6);
        assert_eq!(have(&views), (21..61).collect::<Vec<_>>());
        // The four views left over are for spots.
        lights.extend((0..4).map(|_| spot(Vec3::ZERO, Vec3::X, 20.0)));
        assert_eq!(changed(&mut views, &lights, 0.01), [252, 253, 254, 255]);
    }
}
