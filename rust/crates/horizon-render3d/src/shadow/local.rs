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
/// Frames after which the next views of a light take over, though something may still be missing in them. As long does a
/// light that has moved wait for room for them. Then the ones it has are drawn anew, and its shadow is gone until they are
/// there.
const LONGEST: u32 = 120;
/// For so many frames after they were planned, next views take what the light that comes first leaves over. With room for all
/// of them that is enough. Those that are not done by then wait for their turn, and then they are for where the light is by
/// that time.
const FRESH: u32 = 3;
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
    /// Whether these views are on show already, which they are from the first frame on in which nothing is missing in them.
    /// They are from the frame with this number.
    pub done: &'a dyn Fn(&Held, u32) -> bool,
    /// The frame up to which `done` knows.
    pub known: u32,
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
    /// The last frame for which the shadow on show is right.
    right: Vec<u32>,
    /// Those that wait, the most urgent first.
    turns: Vec<(f32, u32)>,
    /// How large each light looks.
    sizes: Vec<f32>,
    /// The light whose next views are filled before those of others.
    first: Option<usize>,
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
            right: vec![0; most],
            turns: Vec::with_capacity(most),
            sizes: vec![0.0; most],
            first: None,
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

    /// Whether a light is on its way: the shadow on show is from where it was, or the next one is being drawn.
    pub fn moves(&self, light: usize) -> bool {
        self.next[light].0.count != 0 || self.waits[light].is_some()
    }

    fn free(&mut self, held: Held) {
        self.owner[held.first as usize..][..held.count as usize].fill(0);
    }

    /// Takes the next views from a light. It may get new ones in the same frame, but then others can come before it.
    fn end_turn(&mut self, light: usize) -> (Held, u32) {
        if self.first == Some(light) {
            self.first = None;
        }
        std::mem::take(&mut self.next[light])
    }

    fn give_back(&mut self, light: usize) {
        let (held, (next, _)) = (std::mem::take(&mut self.held[light]), self.end_turn(light));
        self.used -= held.count as usize;
        self.waits[light] = None;
        self.free(held);
        self.free(next);
    }

    /// A light with views is elsewhere or has another shape than the one they were made for, or it was so before.
    fn follow(&mut self, light: usize, shape: Shape, progress: &Progress<'_>, changed: &mut impl FnMut(usize)) {
        let (next, since) = self.next[light];
        if next.count != 0 {
            let too_long = self.first == Some(light) && progress.clock.wrapping_sub(since) >= LONGEST;
            if progress.at_once {
                self.free(next);
            } else if too_long || (progress.done)(&next, since) {
                self.free(self.held[light]);
                self.held[light] = next;
                self.right[light] = since;
            } else {
                return;
            }
            self.end_turn(light);
        }
        if self.held[light].shape == shape {
            self.waits[light] = None;
            self.right[light] = progress.clock;
        } else if progress.at_once {
            self.draw_anew(light, shape, progress.clock, changed);
        } else {
            self.waits[light].get_or_insert(progress.clock);
        }
    }

    fn draw_anew(&mut self, light: usize, shape: Shape, clock: u32, changed: &mut impl FnMut(usize)) {
        self.waits[light] = None;
        self.right[light] = clock;
        let held = &mut self.held[light];
        held.shape = shape;
        (held.first..held.first + held.count).for_each(|view| changed(view as usize));
    }

    /// The older the shadow on show and the larger the light looks, the sooner it comes. So one that waits moves up.
    fn urgency(&self, light: usize, clock: u32) -> f32 {
        self.sizes[light] * clock.wrapping_sub(self.right[light]) as f32
    }

    /// How large a light looks.
    #[cfg(test)]
    pub fn size(&self, light: usize) -> f32 {
        self.sizes[light]
    }

    /// The next views that are filled first.
    pub fn comes_first(&self) -> Option<&Held> {
        self.first.map(|light| &self.next[light].0)
    }

    /// Next views whose turn has not come, and which were not done in their first frames. What isn't drawn of them waits, so
    /// that each turn is short.
    pub fn later(&self, clock: u32) -> impl Iterator<Item = &Held> {
        let next = self.next.iter().enumerate().filter(move |(light, (held, since))| {
            held.count != 0 && clock.wrapping_sub(*since) > FRESH && self.first != Some(*light)
        });
        next.map(|(_, (held, _))| held)
    }

    /// One light at a time, so that its shadow is only few frames old when it comes on show.
    fn choose_first(&mut self, lights: &[GpuLight], progress: &Progress<'_>, changed: &mut impl FnMut(usize)) {
        if self.first.is_some() {
            return;
        }
        let next = self.next.iter().enumerate().filter(|(_, (held, _))| held.count != 0);
        let urgent = next.map(|(light, _)| (self.urgency(light, progress.clock), light));
        self.first = urgent.max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1))).map(|(_, light)| light);
        let Some(light) = self.first else { return };
        let Some(shape) = lights.get(light).and_then(shape_of) else { return };
        let (held, since) = &mut self.next[light];
        // It has moved on while it waited. The last frame that drew any of these views is known, so the GPU doesn't show them, or
        // `done` would have said so.
        let waited = progress.clock.wrapping_sub(*since) > FRESH && progress.known >= *since + FRESH;
        if waited && held.shape != shape {
            (held.shape, *since) = (shape, progress.clock);
            (held.first..held.first + held.count).for_each(|view| changed(view as usize));
        }
    }

    /// Gives lights that have moved their next views, the most urgent ones first.
    fn begin_next(&mut self, lights: &[GpuLight], progress: &Progress<'_>, changed: &mut impl FnMut(usize)) {
        let clock = progress.clock;
        let mut turns = std::mem::take(&mut self.turns);
        turns.clear();
        let waits = self.waits.iter().enumerate();
        turns.extend(waits.filter(|(_, since)| since.is_some()).map(|(light, _)| (self.urgency(light, clock), light as u32)));
        turns.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, light) in &turns {
            let light = *light as usize;
            let Some(since) = self.waits[light] else { continue };
            let Some(shape) = lights.get(light).and_then(shape_of) else { continue };
            let count = self.held[light].count;
            if let Some(first) = self.room(count as usize) {
                self.owner[first..first + count as usize].fill(light as u32 + 1);
                self.next[light] = (Held { first: first as u32, count, shape }, clock);
                self.waits[light] = None;
                (first..first + count as usize).for_each(&mut *changed);
            } else if clock.wrapping_sub(since) >= LONGEST {
                self.draw_anew(light, shape, clock, changed);
            }
        }
        self.turns = turns;
        self.choose_first(lights, progress, changed);
    }

    /// Room for the first views of a light. Some views are left for lights that move.
    fn first_room(&mut self, count: usize) -> Option<usize> {
        if self.used + count > LOCAL_VIEWS - FOR_MOVING {
            return None;
        }
        self.room(count).or_else(|| {
            let moving = self.next.iter().position(|(next, _)| next.count as usize >= count)?;
            let (next, _) = self.end_turn(moving);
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
            self.sizes[number] = shape.range / pixel;
            if self.held[number].count == count {
                self.follow(number, shape, progress, &mut changed);
            } else {
                self.held[number].shape = shape;
            }
            let held = &self.held[number];
            // Those that have views keep them against lights that are only a little larger.
            self.order.push((self.sizes[number] * if held.count != 0 { 1.5 } else { 1.0 }, number as u32));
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
            self.right[light] = progress.clock;
            self.owner[first..first + count].fill(light as u32 + 1);
            self.used += count;
            (self.held[light].first, self.held[light].count) = (first as u32, count as u32);
            (first..first + count).for_each(&mut changed);
        }
        // More lights than the marking pass has places for.
        for at in SHADOW_LIGHTS..self.order.len() {
            self.give_back(self.order[at].1 as usize);
        }
        self.begin_next(lights, progress, &mut changed);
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
        let progress = Progress { clock: 0, at_once: true, done: &|_, _| false, known: 0 };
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
            let progress = Progress { clock, at_once: false, done: &|_, _| done, known: 0 };
            views.update(&[light], &progress, |_, _| 0.01, |view| out.push(view));
            (out, views.held()[0].first, views.held()[0].position().x, views.is_late())
        };
        light.position[0] = 1.0;
        assert_eq!(step(&mut views, light, 1, false), ((6..12).collect(), 0, 0.0, true));
        light.position[0] = 2.0;
        assert_eq!(step(&mut views, light, 2, false), (vec![], 0, 0.0, true));
        assert_eq!(views.comes_first().map(|held| held.first), Some(6));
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
            let progress = Progress { clock, at_once: false, done: &|_, since| clock - since >= 3, known: clock };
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

    /// Two lamps move, and a frame has room for an eighth of the work both need. The one that looks larger is never behind by
    /// more than it takes to draw both, and the other one waits its turn but is never given up. With room for all of it both
    /// follow at once, also when a frame now and then leaves half of it to the next one.
    #[test]
    fn a_large_light_is_not_far_behind_and_a_small_one_not_forgotten() {
        let cases = [([60, 28], [2.2, 4.0]), ([60, 28], [1.0, 1.0]), ([28, 60], [4.0, 1.0])];
        for ((work, sizes), part) in cases.iter().flat_map(|case| [(*case, 8), (*case, 1)]) {
            let whole = work[0] + work[1];
            let mut views = LocalViews::new();
            let mut lights = [omni(Vec3::ZERO, sizes[0]), omni(Vec3::X * 100.0, sizes[1])];
            changed(&mut views, &lights, 1.0);
            // What the GPU does: for each set of views the frame it is from and the work that is left.
            type Sets = std::collections::HashMap<u32, (u32, i32)>;
            let mut sets = Sets::new();
            let mut most = [0.0_f32; 2];
            for clock in 1..400_u32 {
                lights.iter_mut().for_each(|light| light.position[1] = clock as f32);
                let known = clock - 1;
                let shown = |sets: &Sets, held: &Held| sets.get(&held.first).is_some_and(|s| s.1 <= 0);
                let done = |held: &Held, _| shown(&sets, held);
                let progress = Progress { clock, at_once: false, done: &done, known };
                let mut begun = vec![];
                views.update(&lights, &progress, |_, _| 1.0, |view| begun.push(view as u32));
                let mut left = if part == 1 && clock % 5 == 0 { whole / 2 } else { whole / part };
                let mut next: Vec<_> = views.all().filter(|(.., next)| *next).map(|(light, held, _)| (light, *held)).collect();
                next.iter().filter(|(_, held)| begun.contains(&held.first)).for_each(|(light, held)| {
                    sets.insert(held.first, (clock, work[*light]));
                });
                let later: Vec<_> = views.later(clock).map(|held| held.first).collect();
                next.retain(|(_, held)| !later.contains(&held.first));
                next.sort_by_key(|(_, held)| Some(held.first) != views.comes_first().map(|first| first.first));
                for (_, held) in &next {
                    let set = sets.get_mut(&held.first).unwrap();
                    let part = set.1.clamp(0, left);
                    (set.1, left) = (set.1 - part, left - part);
                }
                for light in 0..2 {
                    let set = views.all().filter(|(number, ..)| *number == light);
                    let on_show = set.filter(|(_, held, next)| !next || shown(&sets, held)).last().unwrap().1;
                    if clock > 40 {
                        most[light] = most[light].max(clock as f32 - on_show.position().y);
                    }
                }
            }
            // Eight frames for both, and one until the renderer hears of it.
            let large = usize::from(sizes[1] > sizes[0]);
            println!("work {work:?}, sizes {sizes:?}, room for 1/{part}: {most:?} frames behind");
            let bounds = if part == 1 { [2.0; 2] } else { [2.0 * 9.0, 30.0] };
            assert!(most[large] <= bounds[0], "{most:?}");
            assert!(most[1 - large] <= bounds[1], "{most:?}");
        }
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
