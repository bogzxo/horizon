//! From the world's components to rapier's bodies and colliders.
//!
//! Entities are brought up to date in the order of their ids, so equal worlds insert equal bodies in equal order,
//! and rapier's handles come out the same. Only those are looked at in which something has changed. The first sync
//! after a snapshot looks at all of them, and must find the same.

use glam::{Affine3, Quat, Vec3};
use horizon_nature::SurfaceType;
use horizon_scene::{Component, Entity, EntityId, SeenChanges, World};
use rapier3d::dynamics::{CoefficientCombineRule, LockedAxes, RigidBody, RigidBodyBuilder, RigidBodyType};
use rapier3d::geometry::{ActiveCollisionTypes, ColliderBuilder, ColliderHandle, Group, InteractionGroups};
use rapier3d::math::Pose;
use rapier3d::parry::shape::SharedShape;
use rapier3d::pipeline::ActiveEvents;
use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};

use crate::character::Character;
use crate::convert::{pose, vector};
use crate::pose::world_pose;
use crate::shapes::{Built, ShapeRegistry};
use crate::solver::{ColliderRecord, Kind, Place, Record, Source, State};
use crate::weather::kind_of;
use crate::{
    ALL_LAYERS, BlockCollider3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, Joint3D, Kinds3D, RigidBody3D,
    SpringArm3D, TerrainCollider3D,
};

/// What an entity asks of physics.
struct Wanted<'a> {
    kind: Kind,
    rigid: Option<&'a RigidBody3D>,
    character: Option<&'a CharacterBody3D>,
    arm: Option<&'a SpringArm3D>,
}

/// What the engine knows beside the world: the shapes, and what things are made of.
type Known<'a> = (&'a ShapeRegistry, Option<Kinds3D>);

/// The friction of what nobody says the kind of.
const USUAL_FRICTION: f32 = 0.5;

/// A [`Source`] as the world has it.
#[derive(Clone, Copy)]
enum Asked<'a> {
    Collider(&'a Collider3D),
    Block(&'a BlockCollider3D),
    Terrain(&'a TerrainCollider3D),
}

impl Asked<'_> {
    fn is(self, known: &Source) -> bool {
        match (self, known) {
            (Self::Collider(a), Source::Collider(b)) => a == b,
            (Self::Block(a), Source::Block(b)) => a == b,
            (Self::Terrain(a), Source::Terrain(b)) => a == b,
            _ => false,
        }
    }

    fn is_on(self) -> bool {
        !matches!(self, Self::Collider(c) if !c.enabled)
    }

    fn source(self) -> Source {
        match self {
            Self::Collider(c) => Source::Collider(c.clone()),
            Self::Block(b) => Source::Block(b.clone()),
            Self::Terrain(t) => Source::Terrain(t.clone()),
        }
    }
}

/// The first component of its type that is switched on.
pub(crate) fn active<'a, T: Component>(world: &'a World, entity: &Entity) -> Option<&'a T> {
    let info = entity.component_infos().find(|c| c.enabled && c.type_id == TypeId::of::<T>())?;
    world.component(info.id)
}

/// What `entity` asks of physics, and where it is. `None` if that is nothing.
fn asks<'a>(world: &'a World, id: EntityId, entity: &'a Entity) -> Option<(Place, Wanted<'a>)> {
    let physical = |t: TypeId| {
        t == TypeId::of::<Collider3D>()
            || t == TypeId::of::<BlockCollider3D>()
            || t == TypeId::of::<TerrainCollider3D>()
            || t == TypeId::of::<RigidBody3D>()
            || t == TypeId::of::<CharacterBody3D>()
            || t == TypeId::of::<SpringArm3D>()
    };
    if !entity.component_infos().any(|c| c.enabled && physical(c.type_id)) || !world.hierarchy_enabled(id) {
        return None;
    }
    let place = world_pose(world, id).map(Place::from)?;
    let rigid = active::<RigidBody3D>(world, entity);
    let character = active::<CharacterBody3D>(world, entity);
    let kind = match (character, rigid.map(|r| r.kind)) {
        (Some(_), _) => Kind::Character,
        (None, Some(BodyKind3D::Dynamic)) => Kind::Dynamic,
        (None, Some(BodyKind3D::Kinematic)) => Kind::Kinematic,
        (None, None) => Kind::Static,
    };
    let rigid = if character.is_some() { None } else { rigid };
    Some((place, Wanted { kind, rigid, character, arm: active::<SpringArm3D>(world, entity) }))
}

/// What the entities below one have from it, as the last sync saw it. While that stays as it is, they are where they
/// were, and nobody has to look at them.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Passed {
    id: Option<EntityId>,
    parent: Option<EntityId>,
    matrix: Option<Affine3>,
    enabled: bool,
    /// Whether physics moves it or something above it.
    carries: bool,
}

/// How far a sync has read the changes of the world, and what it needs to know to look at nothing else.
#[derive(Default)]
pub struct Reading {
    seen: SeenChanges,
    /// By the slot of the entity.
    passed: Vec<Passed>,
    /// The sync that has looked at a slot last.
    looked: Vec<u32>,
    /// Slots to look at.
    slots: Vec<usize>,
    /// Entities that are as the sync before has found them, apart from their components.
    same: Vec<EntityId>,
    /// Slots to look at because of what is above them, and whether the entities above are other ones.
    below: Vec<(usize, bool)>,
    /// How many entities the last sync brought up to date.
    #[cfg(test)]
    pub visited: usize,
}

impl Reading {
    /// The entity that the last sync has found in a slot.
    pub fn in_slot(&self, slot: usize) -> Option<EntityId> {
        self.passed.get(slot)?.id
    }
}

impl State {
    /// Brings the bodies and colliders up to date with the world. It costs what has changed since the last time, what
    /// physics moves itself, and what goes along with either.
    pub fn sync(&mut self, world: &World, shapes: &ShapeRegistry, kinds: Option<Kinds3D>) {
        self.syncs = self.syncs.wrapping_add(1);
        self.joined.clear();
        self.learn_pieces(shapes);
        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        self.find_changed(world, &mut ids);
        ids.sort_unstable();
        ids.dedup();
        #[cfg(test)]
        {
            self.reading.visited = ids.len();
        }
        for id in &ids {
            let Some(entity) = world.entity(*id) else { continue };
            let Some((place, wanted)) = asks(world, *id, entity) else { continue };
            if wanted.kind == Kind::Dynamic && active::<Joint3D>(world, entity).is_some() {
                self.joined.push(*id);
            }
            self.sync_entity(world, *id, entity, place, wanted, (shapes, kinds));
        }
        for id in &ids {
            if self.records.get(id).is_some_and(|record| record.seen != self.syncs) {
                self.remove(*id);
                self.outgrown = true;
            }
        }
        if std::mem::take(&mut self.outgrown) {
            self.built.retain(|_, shape| std::sync::Arc::strong_count(&shape.0) > 1);
        }
        // An arm finds what carries it once every record is up to date.
        ids.clear();
        ids.extend(self.guided().filter(|(_, r)| r.arm.is_some()).map(|(id, _)| id));
        for id in ids.drain(..) {
            if let Some(arm) = world.entity(id).and_then(|entity| active::<SpringArm3D>(world, entity)) {
                self.set_arm(id, arm);
            }
        }
        self.sync_joints(world, &mut ids);
        self.ids = ids;
        self.let_rest();
    }

    /// Leaves out the bodies that sleep from now on. Where they are has been written since they fell asleep, and the world
    /// took it as it did before. One that hangs on something physics moves has to be put back whenever that sets off, so it
    /// stays among those that are written.
    fn let_rest(&mut self) {
        let mut same = std::mem::take(&mut self.reading.same);
        if std::mem::take(&mut self.stepped) {
            for id in &same {
                if !self.lively.contains(id) {
                    continue;
                }
                let sleeps = self.records.get(id).is_some_and(|record| {
                    let alone = !record.carried && record.arm.is_none() && record.joint.is_none();
                    let body = record.body.filter(|_| record.kind == Kind::Dynamic && alone);
                    body.and_then(|body| self.sim.bodies.get(body)).is_some_and(RigidBody::is_sleeping)
                });
                if sleeps && !self.unheld.contains(id) {
                    self.lively.remove(id);
                    self.resting.insert(*id);
                }
            }
        }
        same.clear();
        self.reading.same = same;
    }

    /// Finds the entities that have to be brought up to date, and those that are gone. One may be in it twice.
    fn find_changed(&mut self, world: &World, ids: &mut Vec<EntityId>) {
        let mut slots = std::mem::take(&mut self.reading.slots);
        slots.clear();
        if let Some(changes) = world.changes_since(&mut self.reading.seen) {
            slots.extend(changes);
            // The world may not have taken what physics wrote into it, or only nearly.
            slots.extend(self.lively.iter().chain(&self.unfinished).map(|id| id.index()));
            for slot in slots.drain(..) {
                if self.reading.looked.get(slot) != Some(&self.syncs) {
                    self.look_at(world, slot, false, ids);
                }
            }
        } else {
            self.reading.passed.clear();
            self.reading.looked.clear();
            ids.extend(self.records.keys());
            for root in world.roots() {
                self.look_at(world, root.index(), true, ids);
            }
        }
        self.reading.slots = slots;
    }

    /// Looks at what is in `slot`, and at what is below it if that is somewhere else now. `other` is whether it hangs
    /// on other entities than before.
    fn look_at(&mut self, world: &World, slot: usize, other: bool, ids: &mut Vec<EntityId>) {
        let reading = &mut self.reading;
        reading.below.push((slot, other));
        while let Some((slot, other)) = reading.below.pop() {
            if slot >= reading.passed.len() {
                reading.passed.resize(slot + 1, Passed::default());
                reading.looked.resize(slot + 1, self.syncs.wrapping_sub(1));
            }
            let first = reading.looked[slot] != self.syncs;
            reading.looked[slot] = self.syncs;
            let old = reading.passed[slot];
            let Some((id, entity)) = world.entity_in(slot) else {
                ids.extend(old.id);
                reading.passed[slot] = Passed::default();
                continue;
            };
            if old.id != Some(id) {
                ids.extend(old.id);
            }
            ids.push(id);
            let parent = entity.parent();
            // If the parent has changed too, it is looked at in this sync, and then this one is once more.
            let above = parent.and_then(|parent| reading.passed.get(parent.index()));
            let above = above.filter(|above| above.id == parent && above.carries);
            let moves = || asks(world, id, entity).is_some_and(|(_, wanted)| wanted.kind != Kind::Static);
            let now = Passed {
                id: Some(id),
                parent,
                matrix: world.world_matrix(id),
                enabled: world.hierarchy_enabled(id),
                carries: above.is_some() || moves(),
            };
            reading.passed[slot] = now;
            let other = other || (old.id, old.parent) != (now.id, now.parent);
            if first && old == now {
                reading.same.push(id);
            }
            if other || old != now {
                reading.below.extend(entity.children().iter().map(|child| (child.index(), other)));
            }
        }
    }

    /// Forgets what the last sync has seen, so that the next one looks at the whole world.
    #[cfg(test)]
    pub fn look_at_everything(&mut self) {
        self.reading.seen = SeenChanges::default();
    }

    /// Says so when physics moves an entity below an unevenly scaled parent. Such a parent shears whatever is
    /// turned below it, and then no pose of the entity puts it where physics has it.
    fn check_parent(&mut self, world: &World, id: EntityId, entity: &Entity, kind: Kind) {
        let what = match kind {
            Kind::Dynamic => "body",
            Kind::Character => "character",
            Kind::Static | Kind::Kinematic => return,
        };
        let parent = world.parent_of(id).flatten().filter(|parent| uneven(world, *parent));
        let Some(parent) = parent else {
            self.uneven.remove(&id);
            return;
        };
        if !self.uneven.insert(id) {
            return;
        }
        // The one with the scale may be further up.
        let mut cause = parent;
        while let Some(next) = world.parent_of(cause).flatten().filter(|next| uneven(world, *next)) {
            cause = next;
        }
        let cause = world.entity(cause).map_or("", |e| e.name.as_str());
        let name = &entity.name;
        let message = format!(
            "The {what} '{name}' is a child of '{cause}', which has a non-uniform scale. Rotation will fail. Scale '{cause}' uniformly, or move '{name}' out of it."
        );
        self.problems.push(crate::Problem3D { entity: id, message });
    }

    /// Takes the collider made from `source` out of the world until the next sync.
    pub fn drop_collider(&mut self, id: EntityId, source: &Source) {
        let Some(record) = self.records.get_mut(&id) else {
            return;
        };
        let mut colliders = std::mem::take(&mut record.colliders);
        let lies = record.lies.take();
        // The component may have changed since the last sync, and then it is safe to make them all again.
        let known = colliders.iter().any(|c| c.source == *source);
        let carried = record.carried;
        self.note_risen(lies);
        for collider in colliders.iter_mut().filter(|c| !known || c.source == *source) {
            self.remove_collider(id, collider.handle.take(), carried);
        }
        if let Some(record) = self.records.get_mut(&id) {
            record.colliders = colliders;
        }
        self.unfinished.insert(id);
    }

    fn remove(&mut self, id: EntityId) {
        self.mend(id);
        let Some(mut record) = self.records.remove(&id) else {
            return;
        };
        self.lively.remove(&id);
        self.guided.remove(&id);
        self.resting.remove(&id);
        self.unfinished.remove(&id);
        self.uneven.remove(&id);
        self.unheld.remove(&id);
        self.afloat.remove(&id);
        self.note_risen(record.lies.take());
        if let Some(held) = record.joint.take() {
            self.let_go(held);
        }
        for collider in &record.colliders {
            self.remove_collider(id, collider.handle, record.carried);
        }
        if let Some(walk) = &record.character {
            for other in &walk.touching {
                self.contacts.end(id, *other, false, record.place.position);
            }
        }
        if let Some(body) = record.body {
            let sim = &mut self.sim;
            let (joints, multibodies) = (&mut sim.joints, &mut sim.multibodies);
            sim.bodies.remove(body, &mut sim.islands, &mut sim.colliders, joints, multibodies, &mut sim.soft, true);
        }
    }

    pub fn remove_collider(&mut self, id: EntityId, handle: Option<ColliderHandle>, carried: bool) {
        let Some(handle) = handle else { return };
        self.note_ground(handle, carried);
        self.owners.remove(&handle.into_raw_parts());
        let sim = &mut self.sim;
        let sensor = sim.colliders.get(handle).is_some_and(|c| c.is_sensor());
        self.retired.push((handle, id, sensor));
        sim.colliders.remove(handle, &mut sim.islands, &mut sim.bodies, &mut sim.soft, true);
    }

    fn sync_entity(
        &mut self,
        world: &World,
        id: EntityId,
        entity: &Entity,
        place: Place,
        wanted: Wanted<'_>,
        known: Known<'_>,
    ) {
        // An empty record keeps its place in the map, so that no node of the map is freed and made again.
        let mut old = self.records.get_mut(&id).map(std::mem::take);
        if let Some(other) = old.take_if(|old| old.kind != wanted.kind) {
            self.records.insert(id, other);
            self.remove(id);
        }
        let fresh = old.is_none();
        let mut record = old.unwrap_or_else(|| Record { kind: wanted.kind, place, ..Default::default() });
        record.seen = self.syncs;
        self.sync_ancestors(world, id, &mut record);
        let scaled = scaled(record.place.scale, place.scale);
        let moved = moved(record.kind, record.ancestors.is_empty(), &record.place, &place);
        if moved {
            record.place = Place { scale: record.place.scale, ..place };
        }
        if scaled {
            record.place.scale = place.scale;
        }
        if fresh || scaled {
            self.check_parent(world, id, entity, record.kind);
        }
        self.sync_body(id, &mut record, &wanted, moved);

        let mut slot = 0;
        let mut pieces = None;
        for info in entity.component_infos().filter(|c| c.enabled) {
            let source = if info.type_id == TypeId::of::<Collider3D>() {
                world.component(info.id).map(Asked::Collider)
            } else if info.type_id == TypeId::of::<BlockCollider3D>() {
                world.component(info.id).map(Asked::Block)
            } else if info.type_id == TypeId::of::<TerrainCollider3D>() {
                world.component(info.id).map(Asked::Terrain)
            } else {
                None
            };
            let Some(source) = source else { continue };
            // Streaming out one cell shifts the following components. Keep each surviving tile's
            // handle, including the floor a character stands on. The ordinary path needs no map.
            if let Asked::Terrain(tile) = source
                && let Some(old) = record.colliders.get(slot)
                && !matches!(&old.source, Source::Terrain(t) if t.piece == tile.piece)
            {
                let indices = pieces.get_or_insert_with(|| {
                    record.colliders.iter().enumerate().skip(slot).filter_map(|(i, c)| match &c.source {
                        Source::Terrain(t) => Some((t.piece.to_array(), i)),
                        _ => None,
                    }).collect::<BTreeMap<_, _>>()
                });
                if let Some(other) = indices.remove(&tile.piece.to_array()).filter(|&i| i > slot) {
                    if let Source::Terrain(displaced) = &old.source {
                        indices.insert(displaced.piece.to_array(), other);
                    }
                    record.colliders.swap(slot, other);
                }
            }
            self.sync_collider(world, id, &mut record, slot, source, scaled, moved, known);
            slot += 1;
        }
        while record.colliders.len() > slot {
            let extra = record.colliders.pop().expect("there is one more");
            self.note_risen(record.lies.take());
            self.remove_collider(id, extra.handle, record.carried);
        }
        if !self.is_broken(id) {
            self.sync_mass(&mut record);
        }
        if let (Some(component), hull) = (wanted.character, hull(&record)) {
            let walk = record.character.get_or_insert_with(Character::default);
            walk.component = component.clone();
            walk.hull = hull;
        }
        if wanted.arm.is_none() {
            record.arm = None;
        }
        let fresh = record.arm.is_none();
        let guided = matches!(record.kind, Kind::Kinematic | Kind::Character) || wanted.arm.is_some();
        set(&mut self.guided, id, guided);
        set(&mut self.lively, id, guided || record.kind == Kind::Dynamic);
        self.resting.remove(&id);
        // A shape may still come.
        let is_whole = !self.is_broken(id);
        set(&mut self.unfinished, id, is_whole && record.colliders.iter().any(|c| c.handle.is_none() && c.source.is_on()));
        self.records.insert(id, record);
        // The others get theirs once everything is where it belongs.
        if let Some(arm) = wanted.arm.filter(|_| fresh) {
            self.set_arm(id, arm);
        }
    }

    fn sync_ancestors(&mut self, world: &World, id: EntityId, record: &mut Record) {
        let mut next = world.parent_of(id).flatten();
        let mut depth = 0;
        while let Some(parent) = next {
            match record.ancestors.get_mut(depth) {
                Some(old) => *old = parent,
                None => record.ancestors.push(parent),
            }
            depth += 1;
            next = world.parent_of(parent).flatten();
        }
        record.ancestors.truncate(depth);
        let carried = record.ancestors.first().is_some_and(|parent| self.reading.passed[parent.index()].carries);
        if record.carried != carried {
            record.carried = carried;
            // What stood still goes along with something now, or the other way round.
            for handle in record.colliders.iter().filter_map(|c| c.handle) {
                self.note_ground(handle, false);
            }
        }
    }

    fn sync_body(&mut self, id: EntityId, record: &mut Record, wanted: &Wanted<'_>, moved: bool) {
        let kind = match record.kind {
            Kind::Static => return,
            Kind::Dynamic => RigidBodyType::Dynamic,
            Kind::Kinematic | Kind::Character => RigidBodyType::KinematicPositionBased,
        };
        let fresh = record.body.is_none();
        let handle = *record
            .body
            .get_or_insert_with(|| {
                // Its slot, by which it is found again when rapier wakes it. 0 is nobody's.
                let builder = RigidBodyBuilder::new(kind).user_data(id.index() as u128 + 1);
                self.sim.bodies.insert(builder.pose(record.place.pose()))
            });
        // A platform moves to its new place during the step, so that it carries and pushes on the way.
        if moved
            && !fresh
            && record.kind != Kind::Kinematic
            && let Some(body) = self.sim.bodies.get_mut(handle)
        {
            body.set_position(record.place.pose(), true);
        }
        let Some(rigid) = wanted.rigid else { return };
        let old = record.rigid.as_ref();
        if old != Some(rigid) {
            if let Some(body) = self.sim.bodies.get_mut(handle) {
                apply(body, old, rigid);
            }
            record.rigid = Some(rigid.clone());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_collider(
        &mut self,
        world: &World,
        id: EntityId,
        record: &mut Record,
        slot: usize,
        asked: Asked<'_>,
        scaled: bool,
        moved: bool,
        (shapes, kinds): Known<'_>,
    ) {
        let old = record.colliders.get(slot);
        // The pieces of what is broken have colliders of their own.
        let whole = || matches!(asked, Asked::Collider(c) if c.sensor) || !self.is_broken(id);
        let on = asked.is_on() && whole();
        let same = !scaled && old.is_some_and(|old| asked.is(&old.source) && old.handle.is_some() == on);
        if same {
            let handle = old.and_then(|old| old.handle);
            // A collider of a body goes along with it. A static one is moved by itself.
            if let (true, Kind::Static, Some(handle)) = (moved, record.kind, handle) {
                let at = record.place.pose() * local(&asked.source(), record.place.scale);
                self.note_ground(handle, record.carried);
                if let Some(collider) = self.sim.colliders.get_mut(handle) {
                    collider.set_position(at);
                }
                self.note_ground(handle, record.carried);
                self.moved.push(handle);
            }
            return;
        }
        self.note_risen(record.lies.take());
        // Something that grows asks for another shape in every tick, and nobody else may want the last one.
        self.outgrown |= old.is_some_and(|old| old.built.is_some());
        let (source, mut handle) = (asked.source(), old.and_then(|old| old.handle));
        // An obstacle batch may reuse a piece number at another location. Reusing its handle too
        // would tell the character controller that its platform had just travelled that distance.
        if let Some(old) = old {
            let exchanged = match (&old.source, &source) {
                (Source::Terrain(a), Source::Terrain(b)) => a.piece != b.piece || a.offset != b.offset,
                (Source::Terrain(_), _) | (_, Source::Terrain(_)) => true,
                _ => false,
            };
            if exchanged {
                self.remove_collider(id, handle.take(), record.carried);
            }
        }
        let shape =
            if on { self.shape(&source, record.place.scale, record.kind, record.carried, shapes) } else { None };
        let mut next = ColliderRecord { source, handle: None, built: None, weight: 0.0, friction: USUAL_FRICTION, volume: 0.0, reach: 0.0 };
        if let Some((shape, built)) = shape {
            next.built = built;
            if let Some(handle) = handle {
                self.note_ground(handle, record.carried);
            }
            let own = if let Source::Collider(collider) = &next.source { collider.surface } else { SurfaceType::Auto };
            let kind = kind_of(world, kinds, id, own);
            next.friction = kind.map_or(USUAL_FRICTION, |kind| kind.facts().friction);
            if record.kind != Kind::Static {
                (next.volume, next.reach) = (volume(&shape), reach(&shape));
            }
            if record.kind == Kind::Dynamic {
                // What nobody says the kind of is as light as wood, so that it floats and can be pushed.
                next.weight = kind.unwrap_or(SurfaceType::Wood).facts().density * next.volume;
            }
            let friction = record.friction_of(&next);
            next.handle = Some(self.put_collider(record, &next.source, handle, shape, friction));
        } else {
            self.remove_collider(id, handle, record.carried);
        }
        if let Some(handle) = next.handle {
            self.owners.insert(handle.into_raw_parts(), id);
            self.note_ground(handle, record.carried);
            self.sim.refresh(handle);
        }
        match record.colliders.get_mut(slot) {
            Some(old) => *old = next,
            None => record.colliders.push(next),
        }
    }

    /// Changes the collider `handle` or adds a new one.
    fn put_collider(
        &mut self,
        record: &Record,
        source: &Source,
        handle: Option<ColliderHandle>,
        shape: SharedShape,
        friction: f32,
    ) -> ColliderHandle {
        let sim = &mut self.sim;
        let local = local(source, record.place.scale);
        let (layer, mask, sensor) = match source {
            Source::Collider(c) => (c.layer, c.mask, c.sensor),
            Source::Block(b) => (b.layer, ALL_LAYERS, false),
            Source::Terrain(t) => (t.layer, ALL_LAYERS, false),
        };
        let groups =
            InteractionGroups::new(Group::from_bits_retain(layer), Group::from_bits_retain(mask), Default::default());
        let world = record.place.pose() * local;
        if let Some(collider) = handle.and_then(|h| sim.colliders.get_mut(h)) {
            collider.set_shape(shape);
            collider.set_collision_groups(groups);
            collider.set_sensor(sensor);
            collider.set_friction(friction);
            collider.set_active_collision_types(types(sensor));
            if record.body.is_some() {
                collider.set_position_wrt_parent(local);
            }
            collider.set_position(world);
            return handle.expect("it was found");
        }
        let restitution = record.rigid.as_ref().map_or(0.0, |r| r.restitution);
        let builder = ColliderBuilder::new(shape)
            .collision_groups(groups)
            .sensor(sensor)
            .active_collision_types(types(sensor))
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .density(0.0)
            .friction(friction)
            // What slides like ice does so on any floor. By the average, half of the floor's friction would be left.
            .friction_combine_rule(CoefficientCombineRule::GeometricMean)
            .restitution(restitution)
            // A ball that bounces does so on any floor.
            .restitution_combine_rule(CoefficientCombineRule::Max);
        match record.body {
            Some(body) => {
                let handle = sim.colliders.insert_with_parent(builder.position(local), body, &mut sim.bodies);
                if let Some(collider) = sim.colliders.get_mut(handle) {
                    collider.set_position(world);
                }
                handle
            }
            None => sim.colliders.insert(builder.position(world)),
        }
    }

    /// Gives the solid colliders of a dynamic body its mass, each an equal share or what it weighs, and all of them its surface.
    fn sync_mass(&mut self, record: &mut Record) {
        let (Kind::Dynamic | Kind::Kinematic, Some(rigid), Some(body)) = (record.kind, &record.rigid, record.body)
        else {
            return;
        };
        let dynamic = record.kind == Kind::Dynamic;
        let handles = || record.colliders.iter().filter_map(|c| Some((c.handle?, c)));
        let solid = |state: &Self, h| state.sim.colliders.get(h).is_some_and(|c| !c.is_sensor());
        let count = handles().filter(|(h, _)| solid(self, *h)).count();
        // Without a mass and without a shape nothing tells what it weighs.
        let whole = rigid.mass.unwrap_or(1.0).max(1e-3);
        let filled = 1.0 - rigid.hollow.clamp(0.0, 1.0);
        // Without a solid collider the mass is the body's own, so that it still falls and flies.
        let bare = if dynamic && count == 0 { whole } else { 0.0 };
        let share = if dynamic && count > 0 { whole / count as f32 } else { 0.0 };
        let mut changed = record.bare != bare;
        for (handle, own) in handles() {
            let friction = record.friction_of(own);
            let mass = match rigid.mass {
                _ if !dynamic || !solid(self, handle) => 0.0,
                Some(_) => share,
                None => (own.weight * filled).max(1e-3),
            };
            let Some(collider) = self.sim.colliders.get(handle) else {
                continue;
            };
            let same = collider.friction() == friction && collider.restitution() == rigid.restitution;
            if same && collider.mass() == mass {
                continue;
            }
            changed = true;
            if let Some(collider) = self.sim.colliders.get_mut(handle) {
                collider.set_mass(mass);
                collider.set_friction(friction);
                collider.set_restitution(rigid.restitution);
            }
        }
        // Asking rapier for a body to change marks it as changed.
        if changed && let Some(body) = self.sim.bodies.get_mut(body) {
            if record.bare != bare {
                body.set_additional_mass(bare, true);
            }
            // Now, because an impulse may come before the next step.
            body.recompute_mass_properties_from_colliders(&self.sim.colliders);
            record.bare = bare;
        }
    }
}

/// Cubic metres. A mesh with holes in it has no inside, so half of the box around it counts.
fn volume(shape: &SharedShape) -> f32 {
    let volume = shape.mass_properties(1.0).mass();
    if volume.is_finite() && volume > 0.0 { volume } else { shape.compute_local_aabb().volume() * 0.5 }
}

/// Metres from the middle of a shape to the farthest corner of the box around it.
fn reach(shape: &SharedShape) -> f32 {
    let around = shape.compute_local_aabb();
    around.mins.abs().max(around.maxs.abs()).length()
}

fn set(ids: &mut BTreeSet<EntityId>, id: EntityId, is_in: bool) {
    if !is_in {
        ids.remove(&id);
    } else if !ids.contains(&id) {
        ids.insert(id);
    }
}

/// Whether someone other than physics has moved the entity. What physics wrote comes back to the last bit, but a little
/// rounded where it went by way of a parent's transform. Only that much is forgiven, or somebody who turns slowly would
/// never get anywhere.
fn moved(kind: Kind, is_root: bool, old: &Place, new: &Place) -> bool {
    if is_root || matches!(kind, Kind::Static | Kind::Kinematic) {
        return old.position != new.position || old.rotation != new.rotation;
    }
    let far = 1e-5 * (1.0 + new.position.abs().max_element());
    // The same turn can be written with both signs.
    let turned = |sign: f32| !(old.rotation * sign).abs_diff_eq(new.rotation, 2e-5);
    !old.position.abs_diff_eq(new.position, far) || turned(1.0) && turned(-1.0)
}

/// Whether what is turned below this entity gets sheared.
fn uneven(world: &World, id: EntityId) -> bool {
    let Some(matrix) = world.world_matrix(id) else {
        return false;
    };
    let axes = matrix.matrix3;
    let square = axes.transpose() * axes;
    let size = square.x_axis.x.max(square.y_axis.y).max(square.z_axis.z);
    !square.abs_diff_eq(glam::Mat3::from_diagonal(Vec3::splat(size)), 1e-3 * size)
}

/// Whether the scale has changed by more than the rounding of a parent's transform. A new scale makes the
/// colliders again and wakes the body, so a child must not get one just because its parent moves.
fn scaled(old: Vec3, new: Vec3) -> bool {
    !old.abs_diff_eq(new, 1e-5 * old.abs().max_element())
}

fn apply(body: &mut RigidBody, old: Option<&RigidBody3D>, new: &RigidBody3D) {
    if new.kind == BodyKind3D::Dynamic {
        if old.is_none_or(|old| old.velocity != new.velocity) {
            body.set_linvel(vector(new.velocity), true);
        }
        if old.is_none_or(|old| old.angular_velocity != new.angular_velocity) {
            body.set_angvel(vector(new.angular_velocity), true);
        }
    }
    body.set_linear_damping(new.linear_damping);
    body.set_angular_damping(new.angular_damping);
    body.set_gravity_scale(new.gravity_scale, true);
    let locked = if new.lock_rotation { LockedAxes::ROTATION_LOCKED } else { LockedAxes::empty() };
    if body.locked_axes() != locked {
        body.set_locked_axes(locked, true);
    }
    if body.is_ccd_enabled() != new.continuous {
        body.enable_ccd(new.continuous);
    }
}

/// A sensor also notices characters, platforms and static things that a script moves into it.
fn types(sensor: bool) -> ActiveCollisionTypes {
    if sensor { ActiveCollisionTypes::all() } else { ActiveCollisionTypes::default() }
}

fn local(source: &Source, scale: Vec3) -> Pose {
    match source {
        Source::Collider(c) => pose(c.offset * scale, Quat::IDENTITY),
        Source::Block(_) => Pose::IDENTITY,
        Source::Terrain(t) => pose(t.offset * scale, Quat::IDENTITY),
    }
}

/// The colliders of a character that it can walk in.
fn solid(record: &Record) -> impl Iterator<Item = (&Collider3D, ColliderHandle)> {
    record.colliders.iter().filter_map(|c| match &c.source {
        Source::Collider(collider) if !collider.sensor => Some((collider, c.handle?)),
        _ => None,
    })
}

/// The collider whose layers say what a character runs into.
pub fn walks_in(record: &Record) -> Option<ColliderHandle> {
    solid(record).next().map(|(_, handle)| handle)
}

/// Metres. A character that shrinks away walks in a capsule at least this wide, which leaves room for the skin around it.
const LEAST_RADIUS: f32 = 0.002;

/// The capsule a character walks in: its radius, whole height and middle, in the entity's space.
fn hull(record: &Record) -> Option<[f32; 5]> {
    let scale = record.place.scale;
    solid(record).find_map(|(c, _)| {
        let size = scale.abs();
        let around = size.x.max(size.z);
        let (radius, height) = match c.shape {
            ColliderShape3D::Sphere => (c.radius * size.max_element(), c.radius * 2.0 * size.max_element()),
            ColliderShape3D::Capsule | ColliderShape3D::Cylinder => (c.radius * around, c.height * size.y),
            _ => (c.size.x.max(c.size.z) * 0.5 * around, c.size.y * size.y),
        };
        let middle = c.offset * scale;
        let wide = radius.max(LEAST_RADIUS);
        (radius > 0.0).then_some([wide, height.max(wide * 2.0), middle.x, middle.y, middle.z])
    })
}

impl State {
    /// `None` for a shape without volume, or one the registry lacks.
    fn shape(
        &mut self,
        source: &Source,
        scale: Vec3,
        kind: Kind,
        carried: bool,
        shapes: &ShapeRegistry,
    ) -> Option<(SharedShape, Option<Built>)> {
        let size = scale.abs();
        let mut registered = |key, hull| {
            let built = Built { key, scale, hull, carried, of_body: kind != Kind::Static, piece: None };
            if let Some(shape) = self.built.get(&built.order()) {
                return Some((shape.clone(), Some(built)));
            }
            let shape = built.build(shapes)?;
            self.built.insert(built.order(), shape.clone());
            Some((shape, Some(built)))
        };
        let c = match source {
            Source::Block(block) => return registered(block.geometry, false),
            Source::Terrain(terrain) => return registered(terrain.geometry, false),
            Source::Collider(c) => c,
        };
        let around = c.radius * size.x.max(size.z);
        let half_height = c.height * size.y * 0.5;
        let fits = |ok: bool, shape: fn(f32, f32, f32) -> SharedShape, a: f32, b: f32, d: f32| {
            ok.then(|| (shape(a, b, d), None))
        };
        match c.shape {
            ColliderShape3D::Box => {
                let half = c.size * size * 0.5;
                fits(half.min_element() > 0.0, SharedShape::cuboid, half.x, half.y, half.z)
            }
            ColliderShape3D::Sphere => {
                let radius = c.radius * size.max_element();
                fits(radius > 0.0, |r, _, _| SharedShape::ball(r), radius, 0.0, 0.0)
            }
            ColliderShape3D::Capsule => {
                let straight = (half_height - around).max(0.0);
                fits(around > 0.0, |h, r, _| SharedShape::capsule_y(h, r), straight, around, 0.0)
            }
            ColliderShape3D::Cylinder => {
                let ok = around > 0.0 && half_height > 0.0;
                fits(ok, |h, r, _| SharedShape::cylinder(h, r), half_height, around, 0.0)
            }
            ColliderShape3D::Convex => registered(c.geometry?, true),
            // Triangles have no inside, so a body that moves by itself gets their hull.
            ColliderShape3D::Mesh => registered(c.geometry?, kind == Kind::Dynamic),
        }
    }
}
