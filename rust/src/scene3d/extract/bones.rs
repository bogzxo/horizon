//! The pose of an instance whose mesh has bones and whose entity an [`Animator3D`]. It has a run of places of its own in the
//! list of instances: one for the box round the posed mesh, and one for each bone, see [`GpuInstance::pose`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use glam::Affine3A;

use super::shape_keys as shapes;
use super::worn::Worn;
use super::*;
use crate::components3d::{Animator3D, Breakable3D, Poses, ShapeOverrides3D, ShapePose};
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
    shapes: u32,
    shape_rig: Option<Arc<Rig>>,
    /// The box round the mesh in its pose, in the space of the mesh.
    pub room: (Vec3, Vec3),
    /// Where [`Bones::ahead`] has its pose, and the walk it was made for.
    ahead: Option<(u32, usize)>,
    /// Where the bones were when [`Bones::number`] last counted, with [`CASTER_SHADOW_REST`].
    counted: Vec<Affine3A>,
    counted_shapes: Vec<f32>,
}

impl Run {
    fn length(&self) -> u32 {
        self.bones + shapes::records(self.shapes)
    }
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
    shapes: ShapePose,
}

/// Who says where the bones are.
#[derive(Clone, Copy)]
enum Mover<'w> {
    Animator(&'w Animator3D, Option<&'w ShapeOverrides3D>),
    /// Something that is broken, and where it is.
    Breaks(&'w Breakable3D, Affine3A),
    /// The figure that wears it. Its bones have been found already.
    Figure(&'w [Affine3A]),
    /// The model stands at the base vertices, with any authored default shape weights.
    Rest(Option<&'w ShapeOverrides3D>),
}

impl Mover<'_> {
    fn is_moving(self) -> bool {
        match self {
            Self::Animator(animator, _) => animator.is_moving(),
            Self::Breaks(breaks, _) => breaks.is_moving(),
            // The next frame comes by for the figure.
            Self::Figure(_) | Self::Rest(_) => false,
        }
    }
}

impl Places {
    fn make(&mut self, mover: Mover<'_>, rig: &Rig, alpha: f32, poses: &mut Poses) {
        match mover {
            Mover::Animator(animator, overrides) => {
                if rig.bones.is_empty() {
                    self.places.clear();
                } else {
                    animator.pose(rig, alpha, poses);
                    animator.bones(rig, alpha, poses, &mut self.places);
                }
                animator.shape_pose(rig, alpha, overrides, &mut self.shapes);
            }
            Mover::Breaks(breaks, matrix) => {
                breaks.joints(rig, &matrix, alpha, &mut poses.places);
                rig.bones_into(&poses.places, &mut self.places);
            }
            Mover::Figure(bones) => {
                self.places.clear();
                self.places.extend_from_slice(bones);
            }
            Mover::Rest(_) => {
                self.places.clear();
                self.places.resize(rig.bones.len(), Affine3A::IDENTITY);
            }
        }
        if !matches!(mover, Mover::Animator(..)) {
            rig.sample_shapes(None, 0.0, &mut self.shapes.weights);
            if let Mover::Rest(Some(overrides)) = mover {
                overrides.apply(rig, &mut self.shapes.weights);
            }
        }
        self.room = room_of(rig, &self.places);
        self.stretch = if self.places.is_empty() {
            1.0
        } else {
            self.places.iter().map(|place| largest_scale(&Affine3::from(*place))).fold(0.0, f32::max)
        };
    }
}

/// Runs that nobody has, by their length, and what every pose is made with.
#[derive(Default)]
pub(super) struct Bones {
    free: HashMap<u32, Vec<u32>>,
    shape_owners: BTreeMap<u32, EntityId>,
    shape_views: Vec<shapes::ShapeView>,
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

    fn release(&mut self, run: Run) {
        if run.shapes != 0 {
            self.shape_owners.remove(&run.start);
        }
        self.free.entry(run.length()).or_default().push(run.start);
    }
}

impl Extractor3D {
    /// A different projection can fade otherwise settled keys. Only their owners need to be revisited.
    pub(super) fn shape_views_changed(&mut self, walk: &Walk) {
        if self.bones.shape_owners.is_empty() {
            self.bones.shape_views.clear();
            return;
        }
        let current = || walk.views.iter().filter_map(|view| shapes::ShapeView::of(view, walk.camera));
        if current().ne(self.bones.shape_views.iter().copied()) {
            self.bones.shape_views.clear();
            self.bones.shape_views.extend(current());
            if !walk.all {
                for &owner in self.bones.shape_owners.values() {
                    self.visits.now(owner);
                }
            }
        }
    }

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
                    let overrides = (!rig.morphs.is_empty()).then(|| entity.and_then(|entity| component::<ShapeOverrides3D>(walk.world, entity)))
                        .flatten().map(|(_, value)| value);
                    asked.push((Mover::Animator(animator, overrides), rig));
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
        let model = slot.mesh.and_then(|mesh| self.meshes.get(mesh).1);
        let rig = model.and_then(|model| model.mesh.rig()).cloned();
        let rest_box = model.map(|model| {
            let header = model.mesh.header();
            (Vec3::from(header.bounds_min), Vec3::from(header.bounds_max))
        });
        let found = match slot.shape {
            Shape::Mesh(_) => {
                let overrides = rig.as_ref().filter(|rig| !rig.morphs.is_empty())
                    .and_then(|_| component::<ShapeOverrides3D>(walk.world, entity)).map(|(_, value)| value);
                let animated = component::<Animator3D>(walk.world, entity).map(|(_, animator)| Mover::Animator(animator, overrides));
                animated.or_else(|| {
                    rig.as_ref().filter(|rig| overrides.is_some() || rig.morphs.iter().any(|shape| shape.weight != 0.0))
                        .map(|_| Mover::Rest(overrides))
                })
            }
            Shape::Pieces(_) => {
                let breaks = walk.world.component::<Breakable3D>(slot.component).filter(|breaks| breaks.is_broken());
                breaks.zip(walk.matrix(slot.component.owner)).map(|(breaks, matrix)| Mover::Breaks(breaks, matrix.into()))
            }
            Shape::Garment(_) => on_figure.map(Mover::Figure),
            Shape::Block(_) | Shape::Cut(_) | Shape::Terrain(_) | Shape::Made(_) => None,
        };
        let Some((mover, rig)) = found.zip(rig) else {
            let Some(run) = slot.run.take() else { return Posed::default() };
            self.bones.release(run);
            return Posed { changed: true, ..Default::default() };
        };
        let bones = rig.bones.len() as u32;
        let keys = rig.morphs.len() as u32;
        let length = bones + shapes::records(keys);
        let mut old = slot.run.take();
        if let Some(run) = old.take_if(|run| {
            run.bones != bones || run.shapes != keys || run.shape_rig.as_ref().is_some_and(|old| !Arc::ptr_eq(old, &rig))
        }) {
            self.bones.release(run);
        }
        let is_new = old.is_none();
        let made = old.as_ref().and_then(|run| run.ahead).filter(|(walk, _)| *walk == self.walks);
        let (start, mut counted, mut counted_shapes) = old.map_or_else(
            || (self.run(length), Vec::new(), Vec::new()),
            |run| (run.start, run.counted, run.counted_shapes),
        );
        let owner = self.slots[at].as_ref().map(|slot| slot.component.owner);
        if is_new && keys != 0 && let Some(owner) = owner {
            self.bones.shape_owners.insert(start, owner);
        }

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
        let Places { places, room, stretch, shapes: shape_pose, .. } = &mut posed;
        let rest = matches!(mover, Mover::Rest(_));
        if bones == 0 || rest {
            *room = rest_box.unwrap_or_default();
        }
        let mut shape_reach = 0.0;
        if keys != 0 {
            let world = owner.and_then(|owner| walk.matrix(owner)).unwrap_or(Affine3::IDENTITY);
            shapes::fade(&rig, &mut shape_pose.weights, &world, walk.views, walk.camera);
            shape_reach = shapes::reach(&rig, &shape_pose.weights, &[]);
            if !shape_reach.is_finite() || !shape_pose.weights.iter().all(|weight| weight.is_finite()) {
                shape_pose.weights.fill(0.0);
                shape_reach = 0.0;
            }
        }

        // As in `instance`: what was on the screen last.
        let fresh = walk.fresh || is_new;
        let before = |old: &GpuInstance, now: &GpuInstance| match (fresh, walk.drawn) {
            (true, _) => now.world,
            (false, true) => old.world,
            (false, false) => old.prev_world,
        };
        let (mut changed, mut settled) = (is_new, true);
        for (place, matrix) in (start as usize + 1..).zip(places.iter()) {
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
        let first_shape = start + bones + 1;
        for (place, weights) in (first_shape as usize..).zip(shapes::rows(&shape_pose.weights)) {
            let old = self.instances[place];
            let mut now = shapes::weight_record(weights);
            now.prev_world = before(&old, &now);
            changed |= now.world != old.world;
            settled &= now.world == now.prev_world;
            self.write(place, now);
        }
        let active = shape_pose.weights.iter().any(|weight| *weight != 0.0);
        let was_active = if fresh { active } else { shapes::was_active(old, walk.drawn) };
        let about = worn.row();
        let hiding = about[0] != 0.0 || about[1] != 0.0 || about[3] != 0.0;
        let is_other = is_new || about != old.world[2] || (hiding && keys != 0 && active != shapes::was_active(old, true));
        changed |= is_other;
        // Someone who only breathes moves by hundredths of a millimetre in a frame, and hardly any shadow shows that. So the head says how
        // far a vertex may have moved since the number before, and casters.wgsl adds that up for each size of texel.
        let (mut counts, mut went) = (changed, self.instances[start as usize].max_scale);
        let rests = CASTER_SHADOW_REST.on();
        #[cfg(test)]
        let rests = self.bones.rests.unwrap_or(rests);
        if rests && changed {
            let scale = owner.and_then(|owner| walk.matrix(owner)).map_or(1.0, |matrix| largest_scale(&matrix));
            let now = if is_other || counted.len() != places.len() {
                f32::INFINITY
            } else {
                let envelope = shape_reach.max(shapes::reach(&rig, &counted_shapes, &[]));
                let bone_motion = farthest(&rig, &counted, places, envelope);
                let weight_motion = shapes::reach(&rig, &shape_pose.weights, &counted_shapes) * stretch.max(1.0);
                (bone_motion + weight_motion) * scale
            };
            // Nobody rests with an absurd number.
            counts = now.is_nan() || now > REST_FINEST;
            if counts {
                went = if now.is_finite() { now } else { 1.0e30 };
                counted.clear();
                counted.extend_from_slice(places);
                counted_shapes.clear();
                counted_shapes.extend_from_slice(&shape_pose.weights);
            }
        }
        if counts {
            self.bones.number = self.bones.number.wrapping_add(1);
        }
        let reach = Vec3::splat(shape_reach * stretch.max(1.0));
        let (middle, half) = ((room.0 + room.1) * 0.5, (room.1 - room.0) * 0.5 + reach);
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
        shapes::set_head(&mut now, first_shape, keys, active, was_active, rest);
        now.prev_world = before(&old, &now);
        self.write(start as usize, now);
        if let Some(slot) = &mut self.slots[at] {
            slot.run = Some(Run {
                start, bones, shapes: keys, shape_rig: (keys != 0).then_some(rig),
                room: (room.0 - reach, room.1 + reach), ahead: None, counted, counted_shapes,
            });
        }
        posed.rig = None;
        *self.bones.places_of(made) = posed;
        let moving = !settled || mover.is_moving();
        if moving && matches!(mover, Mover::Animator(..)) {
            self.bones.expected.push(at);
        }
        Posed { start, changed, moving }
    }

    /// Places for the box and the bones, side by side. An instance stands before them, so they never start at 0.
    fn run(&mut self, length: u32) -> u32 {
        if let Some(start) = self.bones.free.get_mut(&length).and_then(Vec::pop) {
            return start;
        }
        let start = self.slots.len();
        let end = start + length as usize + 1;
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
        self.bones.release(run);
    }
}

/// Without threads nothing is made here, and each figure is posed when it is visited.
#[cfg(not(target_arch = "wasm32"))]
fn make_at_once(asked: &[(Mover<'_>, Arc<Rig>)], into: &mut [Places], hands: &mut [Poses], alpha: f32) {
    use rayon::prelude::*;
    let Some(pool) = crate::threads::pool() else { return };
    let make = |((asked, into), poses): ((&[(Mover<'_>, Arc<Rig>)], &mut [Places]), &mut Poses)| {
        for ((mover, rig), places) in asked.iter().zip(into) {
            places.make(*mover, rig, alpha, poses);
            places.rig = Some(rig.clone());
        }
    };
    pool.install(|| asked.par_chunks(HANDFUL).zip(into.par_chunks_mut(HANDFUL)).zip(hands).for_each(make));
}
#[cfg(target_arch = "wasm32")]
fn make_at_once(_: &[(Mover<'_>, Arc<Rig>)], _: &mut [Places], _: &mut [Poses], _: f32) {}

/// A little larger than its bones say, because the card adds up in another order.
fn room_of(rig: &Rig, places: &[Affine3A]) -> (Vec3, Vec3) {
    let (low, high) = rig.bounds_of(places);
    let more = (high - low).max_element() * 1e-4;
    let room = (low - more, high + more);
    if room.0.is_finite() && room.1.is_finite() { room } else { (Vec3::ZERO, Vec3::ZERO) }
}

/// The farthest that a vertex may have moved, in the space of the mesh. None moves farther than the corners of the boxes of its bones.
fn farthest(rig: &Rig, before: &[Affine3A], now: &[Affine3A], shapes: f32) -> f32 {
    let has_vertices = |bone: &Bone| bone.low.cmple(bone.high).all();
    let mut most = 0.0;
    for (bone, (before, now)) in rig.bones.iter().zip(before.iter().zip(now)).filter(|(bone, _)| has_vertices(bone)) {
        let (middle, half) = ((bone.low + bone.high) * 0.5, (bone.high - bone.low) * 0.5 + Vec3::splat(shapes));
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
