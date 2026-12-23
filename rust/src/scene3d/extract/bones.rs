//! The pose of an instance whose mesh has bones and whose entity an [`Animator3D`]. It has a run of places of its own in the
//! list of instances: one for the box round the posed mesh, and one for each bone, see [`GpuInstance::pose`].

use std::collections::HashMap;

use glam::Affine3A;

use super::*;
use crate::components3d::Animator3D;
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig};

/// The run of an instance. It lives as long as the mesh has the same number of bones.
pub(super) struct Run {
    pub start: u32,
    bones: u32,
    /// The box round the mesh in its pose, in the space of the mesh.
    pub room: (Vec3, Vec3),
}

/// Runs that nobody has, by their length, and what every pose is made with.
#[derive(Default)]
pub(super) struct Bones {
    free: HashMap<u32, Vec<u32>>,
    /// Counts poses, so that shadows see that one has changed.
    number: u32,
    pose: Pose,
    other: Pose,
}

/// What became of the pose of an instance in a frame.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Posed {
    pub start: u32,
    pub changed: bool,
    /// The next frame has to come by again.
    pub moving: bool,
}

impl Extractor3D {
    /// Brings the bones of a slot up to date. Its run goes with the animator or with the mesh.
    pub(super) fn pose(&mut self, walk: &Walk, entity: &Entity, at: usize) -> Posed {
        let Some(slot) = &mut self.slots[at] else { return Posed::default() };
        let rig = || self.meshes.get(slot.mesh?).1?.mesh.rig().cloned();
        let found = matches!(slot.shape, Shape::Mesh(_)).then(|| component::<Animator3D>(walk.world, entity)).flatten();
        let Some((animator, rig)) = found.and_then(|(_, animator)| Some((animator, rig()?))) else {
            let Some(run) = slot.run.take() else { return Posed::default() };
            self.bones.free.entry(run.bones).or_default().push(run.start);
            return Posed { changed: true, ..Default::default() };
        };
        let bones = rig.bones.len() as u32;
        let mut old = slot.run.take();
        if let Some(run) = old.take_if(|run| run.bones != bones) {
            self.bones.free.entry(run.bones).or_default().push(run.start);
        }
        let is_new = old.is_none();
        let start = old.map_or_else(|| self.run(bones), |run| run.start);

        let (mut pose, mut other) = (std::mem::take(&mut self.bones.pose), std::mem::take(&mut self.bones.other));
        animator.pose(&rig, walk.alpha, &mut pose, &mut other);
        let places = rig.bones_of(&rig.joints_of(&pose));
        (self.bones.pose, self.bones.other) = (pose, other);

        // As in `instance`: what was on the screen last.
        let fresh = walk.fresh || is_new;
        let before = |old: &GpuInstance, now: &GpuInstance| match (fresh, walk.drawn) {
            (true, _) => now.world,
            (false, true) => old.world,
            (false, false) => old.prev_world,
        };
        let (mut changed, mut settled) = (is_new, true);
        for (place, matrix) in (start as usize + 1..).zip(&places) {
            // A track with absurd numbers must not reach the card.
            let matrix = if matrix.is_finite() { *matrix } else { Affine3A::IDENTITY };
            let old = self.instances[place];
            let mut now = GpuInstance { world: rows(&matrix), ..GpuInstance::zeroed() };
            now.prev_world = before(&old, &now);
            changed |= now.world != old.world;
            settled &= now.world == now.prev_world;
            self.write(place, now);
        }
        let room = room_of(&rig, &places);
        let old = self.instances[start as usize];
        if changed {
            self.bones.number = self.bones.number.wrapping_add(1);
        }
        let (middle, half) = ((room.0 + room.1) * 0.5, (room.1 - room.0) * 0.5);
        let stretch = places.iter().map(|place| largest_scale(&Affine3::from(*place))).fold(0.0, f32::max);
        let mut now = GpuInstance {
            world: [middle.extend(half.length()).into(), half.extend(stretch).into(), [0.0; 4]],
            entity: if changed { self.bones.number } else { old.entity },
            user: bones.max(1) - 1,
            ..GpuInstance::zeroed()
        };
        now.prev_world = before(&old, &now);
        self.write(start as usize, now);
        if let Some(slot) = &mut self.slots[at] {
            slot.run = Some(Run { start, bones, room });
        }
        Posed { start, changed, moving: !settled || animator.is_moving() }
    }

    /// Places for the box and the bones, side by side. An instance stands before them, so they never start at 0.
    fn run(&mut self, bones: u32) -> u32 {
        if let Some(start) = self.bones.free.get_mut(&bones).and_then(Vec::pop) {
            return start;
        }
        let start = self.slots.len();
        let end = start + bones as usize + 1;
        self.slots.resize_with(end, || None);
        self.has.resize_with(end, Has::default);
        self.sights.resize(end, None);
        self.instances.resize(end, GpuInstance::zeroed());
        self.dirty.resize(end.div_ceil(64), 0);
        start as u32
    }

    pub(super) fn drop_run(&mut self, run: Run) {
        self.bones.free.entry(run.bones).or_default().push(run.start);
    }
}

/// A little larger than its bones say, because the card adds up in another order.
fn room_of(rig: &Rig, places: &[Affine3A]) -> (Vec3, Vec3) {
    let (low, high) = rig.bounds_of(places);
    let more = (high - low).max_element() * 1e-4;
    let room = (low - more, high + more);
    if room.0.is_finite() && room.1.is_finite() { room } else { (Vec3::ZERO, Vec3::ZERO) }
}

fn rows(place: &Affine3A) -> [[f32; 4]; 3] {
    let (m, t) = (place.matrix3.transpose(), place.translation);
    [m.x_axis.extend(t.x), m.y_axis.extend(t.y), m.z_axis.extend(t.z)].map(Into::into)
}
