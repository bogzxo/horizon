//! The pose of an instance whose mesh has bones and whose entity an [`Animator3D`]. It has a run of places of its own in the
//! list of instances: one for the box round the posed mesh, and one for each bone, see [`GpuInstance::pose`].

use std::collections::HashMap;
use std::sync::Arc;

use glam::Affine3A;

use super::worn::Worn;
use super::*;
use crate::components3d::{Animator3D, Breakable3D, Poses};
use crate::render3d::nanite::mesh3d::rig::{Bone, Rig};
use crate::render3d::trial::{CASTER_SHADOW_REST, POSES_AT_ONCE};

/// Metres that count as a move for shadows at all, as in casters.wgsl.
const REST_FINEST: f32 = 5.0e-5;
/// Fewer figures are posed sooner than other threads wake up.
const FEW: usize = 24;
/// What a thread takes at a time.
const HANDFUL: usize = 8;

/// The run of an instance. It lives as long as the mesh has the same number of bones.
pub(super) struct Run {
    pub start: u32,
    bones: u32,
    /// The box round the mesh in its pose, in the space of the mesh.
    pub room: (Vec3, Vec3),
    /// Where [`Bones::ahead`] has its pose, and the walk it was made for.
    ahead: Option<(u32, usize)>,
    /// Where the bones were when [`Bones::number`] last counted, with [`CASTER_SHADOW_REST`].
    counted: Vec<Affine3A>,
}

/// Where the bones of a figure are.
#[derive(Default)]
struct Places {
    /// The rig it was made with. Taken away with the places.
    rig: Option<Arc<Rig>>,
    places: Vec<Affine3A>,
    room: (Vec3, Vec3),
    /// The most that a bone makes the mesh larger.
    stretch: f32,
}

/// Who says where the bones are.
#[derive(Clone, Copy)]
enum Mover<'w> {
    Animator(&'w Animator3D),
    /// Something that is broken, and where it is.
    Breaks(&'w Breakable3D, Affine3A),
    /// The figure that wears it. Its bones have been found already.
    Figure(&'w [Affine3A]),
}

impl Mover<'_> {
    fn is_moving(self) -> bool {
        match self {
            Self::Animator(animator) => animator.is_moving(),
            Self::Breaks(breaks, _) => breaks.is_moving(),
            // The next frame comes by for the figure.
            Self::Figure(_) => false,
        }
    }
}

impl Places {
    fn make(&mut self, mover: Mover<'_>, rig: &Rig, alpha: f32, poses: &mut Poses) {
        match mover {
            Mover::Animator(animator) => {
                animator.pose(rig, alpha, poses);
                animator.bones(rig, alpha, poses, &mut self.places);
            }
            Mover::Breaks(breaks, matrix) => {
                breaks.joints(rig, &matrix, alpha, &mut poses.places);
                rig.bones_into(&poses.places, &mut self.places);
            }
            Mover::Figure(bones) => {
                self.places.clear();
                self.places.extend_from_slice(bones);
            }
        }
        self.room = room_of(rig, &self.places);
        self.stretch = self.places.iter().map(|place| largest_scale(&Affine3::from(*place))).fold(0.0, f32::max);
    }
}

/// Runs that nobody has, by their length, and what every pose is made with.
#[derive(Default)]
pub(super) struct Bones {
    free: HashMap<u32, Vec<u32>>,
    /// Counts poses, so that shadows see that one has changed.
    number: u32,
    poses: Poses,
    places: Places,
    /// The slots whose pose moved in the last walk and will be asked for again.
    expected: Vec<usize>,
    /// Their poses, made before the walk by several threads, each with its own room to work in.
    ahead: Vec<Places>,
    hands: Vec<Poses>,
    /// How many of them were of use.
    #[cfg(test)]
    taken: usize,
    /// In place of the switch, for tests that run beside each other.
    #[cfg(test)]
    rests: Option<bool>,
}

/// What became of the pose of an instance in a frame.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Posed {
    pub start: u32,
    pub changed: bool,
    /// The next frame has to come by again.
    pub moving: bool,
}

impl Bones {
    /// The place of a pose that was made ahead, or the one for all others.
    fn places_of(&mut self, made: Option<usize>) -> &mut Places {
        match made {
            Some(number) => &mut self.ahead[number],
            None => &mut self.places,
        }
    }
}

impl Extractor3D {
    /// Makes the poses of all who moved in the last frame, on several threads. [`pose`](Self::pose) makes those that are
    /// missing, so nothing depends on this but time.
    pub(super) fn pose_ahead(&mut self, walk: &Walk) {
        let mut expected = std::mem::take(&mut self.bones.expected);
        self.bones.ahead.iter_mut().for_each(|places| places.rig = None);
        if expected.len() >= FEW && POSES_AT_ONCE.on() {
            let mut asked = Vec::with_capacity(expected.len());
            for at in expected.drain(..) {
                let Some(slot) = self.slots.get_mut(at).and_then(Option::as_mut) else { continue };
                if !matches!(slot.shape, Shape::Mesh(_)) {
                    continue;
                }
                let entity = walk.world.entity(slot.component.owner);
                let animator = entity.and_then(|entity| component::<Animator3D>(walk.world, entity));
                let rig = slot.mesh.and_then(|mesh| self.meshes.get(mesh).1?.mesh.rig().cloned());
                if let (Some((_, animator)), Some(rig), Some(run)) = (animator, rig, &mut slot.run) {
                    run.ahead = Some((self.walks, asked.len()));
                    asked.push((animator, rig));
                }
            }
            let Bones { ahead, hands, .. } = &mut self.bones;
            if ahead.len() < asked.len() {
                ahead.resize_with(asked.len(), Places::default);
            }
            hands.resize_with(asked.len().div_ceil(HANDFUL), Poses::default);
            make_at_once(&asked, ahead, hands, walk.alpha);
        }
        expected.clear();
        self.bones.expected = expected;
    }

    /// Brings the bones of a slot up to date. Its run goes with the animator or with the mesh.
    pub(super) fn pose(&mut self, walk: &Walk, entity: &Entity, at: usize) -> Posed {
        let on_figure = self.bones_on_figure(at);
        let worn = self.worn_of(walk, entity, at);
        let posed = self.pose_with(walk, entity, at, on_figure.as_deref(), worn);
        if let Some(room) = on_figure {
            self.clothes.places = room;
        }
        posed
    }

    fn pose_with(&mut self, walk: &Walk, entity: &Entity, at: usize, on_figure: Option<&[Affine3A]>, worn: Worn) -> Posed {
        let Some(slot) = &mut self.slots[at] else { return Posed::default() };
        let rig = || self.meshes.get(slot.mesh?).1?.mesh.rig().cloned();
        let found = match slot.shape {
            Shape::Mesh(_) => component::<Animator3D>(walk.world, entity).map(|(_, animator)| Mover::Animator(animator)),
            Shape::Pieces(_) => {
                let breaks = walk.world.component::<Breakable3D>(slot.component).filter(|breaks| breaks.is_broken());
                breaks.zip(walk.matrix(slot.component.owner)).map(|(breaks, matrix)| Mover::Breaks(breaks, matrix.into()))
            }
            Shape::Garment(_) => on_figure.map(Mover::Figure),
            Shape::Block(_) | Shape::Cut(_) | Shape::Terrain(_) | Shape::Made(_) => None,
        };
        let Some((mover, rig)) = found.and_then(|mover| Some((mover, rig()?))) else {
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
        let made = old.as_ref().and_then(|run| run.ahead).filter(|(walk, _)| *walk == self.walks);
        let (start, mut counted) = old.map_or_else(|| (self.run(bones), Vec::new()), |run| (run.start, run.counted));
        let owner = self.slots[at].as_ref().map(|slot| slot.component.owner);

        let is_of_rig = |made: &Places| made.rig.as_ref().is_some_and(|with| Arc::ptr_eq(with, &rig));
        let made = made.map(|(_, number)| number).filter(|number| self.bones.ahead.get(*number).is_some_and(is_of_rig));
        // Taken out while the list of instances is written, and put back so that its room is used again.
        let mut posed = std::mem::take(self.bones.places_of(made));
        if made.is_none() {
            posed.make(mover, &rig, walk.alpha, &mut self.bones.poses);
        }
        #[cfg(test)]
        {
            self.bones.taken += usize::from(made.is_some());
        }
        let Places { places, room, stretch, .. } = &posed;

        // As in `instance`: what was on the screen last.
        let fresh = walk.fresh || is_new;
        let before = |old: &GpuInstance, now: &GpuInstance| match (fresh, walk.drawn) {
            (true, _) => now.world,
            (false, true) => old.world,
            (false, false) => old.prev_world,
        };
        let (mut changed, mut settled) = (is_new, true);
        for (place, matrix) in (start as usize + 1..).zip(places) {
            // A track with absurd numbers must not reach the card.
            let matrix = if matrix.is_finite() { *matrix } else { Affine3A::IDENTITY };
            let old = self.instances[place];
            let mut now = GpuInstance { world: rows(&matrix), ..GpuInstance::zeroed() };
            now.prev_world = before(&old, &now);
            changed |= now.world != old.world;
            settled &= now.world == now.prev_world;
            self.write(place, now);
        }
        let old = self.instances[start as usize];
        let about = worn.row();
        let is_other = is_new || about != old.world[2];
        changed |= is_other;
        // Someone who only breathes moves by hundredths of a millimetre in a frame, and hardly any shadow shows that. So the head says how
        // far a vertex may have moved since the number before, and casters.wgsl adds that up for each size of texel.
        let (mut counts, mut went) = (changed, self.instances[start as usize].max_scale);
        let rests = CASTER_SHADOW_REST.on();
        #[cfg(test)]
        let rests = self.bones.rests.unwrap_or(rests);
        if rests && changed {
            let scale = owner.and_then(|owner| walk.matrix(owner)).map_or(1.0, |matrix| largest_scale(&matrix));
            let now = if is_other || counted.len() != places.len() { f32::INFINITY } else { farthest(&rig, &counted, places) * scale };
            // Nobody rests with an absurd number.
            counts = now.is_nan() || now > REST_FINEST;
            if counts {
                went = if now.is_finite() { now } else { 1.0e30 };
                counted.clear();
                counted.extend_from_slice(places);
            }
        }
        if counts {
            self.bones.number = self.bones.number.wrapping_add(1);
        }
        let (middle, half) = ((room.0 + room.1) * 0.5, (room.1 - room.0) * 0.5);
        let mut now = GpuInstance {
            world: [middle.extend(half.length()).into(), half.extend(*stretch).into(), about],
            entity: if counts { self.bones.number } else { old.entity },
            // All poses count together, so the number before this one is another pose's as a rule. Nothing draws a head, so the place of
            // its materials is free to say which number this pose had, and that the distance counts from there.
            material_base: if counts { old.entity } else { old.material_base },
            max_scale: went,
            user: bones.max(1) - 1,
            ..GpuInstance::zeroed()
        };
        now.prev_world = before(&old, &now);
        self.write(start as usize, now);
        if let Some(slot) = &mut self.slots[at] {
            slot.run = Some(Run { start, bones, room: *room, ahead: None, counted });
        }
        posed.rig = None;
        *self.bones.places_of(made) = posed;
        let moving = !settled || mover.is_moving();
        if moving && matches!(mover, Mover::Animator(_)) {
            self.bones.expected.push(at);
        }
        Posed { start, changed, moving }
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

    /// Whether small moves of a pose count for shadows only once they add up, whatever the switch says.
    #[cfg(test)]
    pub(in crate::scene3d) fn let_poses_rest(&mut self, rests: bool) {
        self.bones.rests = Some(rests);
    }

    /// How many poses were made ahead and used, or nothing where the computer has too few cores for it.
    #[cfg(test)]
    pub(crate) fn poses_made_ahead(&self) -> Option<usize> {
        crate::threads::pool().map(|_| self.bones.taken)
    }

    pub(super) fn drop_run(&mut self, run: Run) {
        self.bones.free.entry(run.bones).or_default().push(run.start);
    }
}

/// Without threads nothing is made here, and each figure is posed when it is visited.
#[cfg(not(target_arch = "wasm32"))]
fn make_at_once(asked: &[(&Animator3D, Arc<Rig>)], into: &mut [Places], hands: &mut [Poses], alpha: f32) {
    use rayon::prelude::*;
    let Some(pool) = crate::threads::pool() else { return };
    let make = |((asked, into), poses): ((&[(&Animator3D, Arc<Rig>)], &mut [Places]), &mut Poses)| {
        for ((animator, rig), places) in asked.iter().zip(into) {
            places.make(Mover::Animator(animator), rig, alpha, poses);
            places.rig = Some(rig.clone());
        }
    };
    pool.install(|| asked.par_chunks(HANDFUL).zip(into.par_chunks_mut(HANDFUL)).zip(hands).for_each(make));
}
#[cfg(target_arch = "wasm32")]
fn make_at_once(_: &[(&Animator3D, Arc<Rig>)], _: &mut [Places], _: &mut [Poses], _: f32) {}

/// A little larger than its bones say, because the card adds up in another order.
fn room_of(rig: &Rig, places: &[Affine3A]) -> (Vec3, Vec3) {
    let (low, high) = rig.bounds_of(places);
    let more = (high - low).max_element() * 1e-4;
    let room = (low - more, high + more);
    if room.0.is_finite() && room.1.is_finite() { room } else { (Vec3::ZERO, Vec3::ZERO) }
}

/// The farthest that a vertex may have moved, in the space of the mesh. None moves farther than the corners of the boxes of its bones.
fn farthest(rig: &Rig, before: &[Affine3A], now: &[Affine3A]) -> f32 {
    let has_vertices = |bone: &Bone| bone.low.cmple(bone.high).all();
    let mut most = 0.0;
    for (bone, (before, now)) in rig.bones.iter().zip(before.iter().zip(now)).filter(|(bone, _)| has_vertices(bone)) {
        let (middle, half) = ((bone.low + bone.high) * 0.5, (bone.high - bone.low) * 0.5);
        let by = (now.transform_point3(middle) - before.transform_point3(middle)).abs();
        let turned = now.matrix3 - before.matrix3;
        let more = turned.x_axis.abs() * half.x + turned.y_axis.abs() * half.y + turned.z_axis.abs() * half.z;
        let way = (by + Vec3::from(more)).length();
        // `max` would leave out a number that is none.
        if way.is_nan() || way > most {
            most = way;
        }
        if most.is_nan() {
            break;
        }
    }
    most
}

fn rows(place: &Affine3A) -> [[f32; 4]; 3] {
    let (m, t) = (place.matrix3.transpose(), place.translation);
    [m.x_axis.extend(t.x), m.y_axis.extend(t.y), m.z_axis.extend(t.z)].map(Into::into)
}
