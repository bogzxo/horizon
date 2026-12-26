use std::sync::{Arc, Mutex};

use glam::Vec2;
use rapier2d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier2d::parry::query::{Ray, RayCast};

use crate::body::{BodyHandle, BodyKind, CollisionFilter, PhysicsBody};
use crate::contacts::{ContactEvent, ContactKey, ContactPhase, ContactSet};
use crate::geometry::{Part, parts, vec2, vector};
use crate::joint::{Joint, JointHandle};
use crate::kept::List;
use crate::map_index::MapIndex;
use crate::motion::{Hit, Near, rank};
use crate::particle::{FluidParticleGroup, ParticleGroup, PhysicsParticleFeed2D};
use crate::ray::raycast_shape;
use crate::shape::{
    Collider, ColliderHandle, ColliderRole, ColliderShape, Contact2D, RaycastHit2D,
};
use crate::sim::{ONE_WAY_TOLERANCE, Sim, rises, tagged};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum RadialTargets {
    Bodies,
    Particles,
    All,
}

impl RadialTargets {
    fn includes_bodies(self) -> bool {
        matches!(self, Self::Bodies | Self::All)
    }
    fn includes_particles(self) -> bool {
        matches!(self, Self::Particles | Self::All)
    }
}

#[derive(Default, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Slot<T> {
    pub generation: u32,
    pub value: Option<T>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PhysicsWorld {
    pub(crate) gravity: Vec2,
    pub(crate) bodies_push: bool,
    pub(crate) bodies: Vec<Slot<PhysicsBody>>,
    pub(crate) colliders: Vec<Slot<Collider>>,
    static_body_ids: Vec<BodyHandle>,
    pub(crate) kinematic_body_ids: Vec<BodyHandle>,
    pub(crate) dynamic_body_ids: Vec<BodyHandle>,
    joints: Vec<Slot<Joint>>,
    #[serde(with = "particle_checkpoints")]
    particle_groups: Vec<ParticleGroup>,
    #[serde(with = "fluid_checkpoints")]
    fluid_groups: Vec<FluidParticleGroup>,
    #[serde(skip)]
    particle_feeds: Vec<Arc<Mutex<PhysicsParticleFeed2D>>>,
    radial_forces: Vec<(Vec2, f32, f32, RadialTargets, Option<BodyHandle>)>,
    pub(crate) prev_contacts: ContactSet,
    curr_contacts: ContactSet,
    contact_events: Vec<ContactEvent>,
    pub(crate) sim: Sim,
    /// Bodies that changed since rapier last heard of them.
    touched: Vec<BodyHandle>,
    made: u64,
    /// Colliders with a contact, which the next step takes back.
    touching: Vec<ColliderHandle>,
    // Room for the lists of a step.
    #[serde(skip)]
    pub(crate) near: Vec<Near>,
    #[serde(skip)]
    pub(crate) walls: Vec<Near>,
    #[serde(skip)]
    pub(crate) hits: Vec<Hit>,
    #[serde(skip)]
    found: Vec<Found>,
    static_dirty: bool,
    static_version: u64,
    // The map as particles see it, kept until the map changes (see `static_version`)
    #[serde(skip)]
    particle_map: MapIndex,
    #[serde(skip)]
    particle_static_version: Option<u64>,
    // What snapshots keep of the scenery.
    #[serde(skip)]
    pub(crate) kept_bodies: List,
    #[serde(skip)]
    pub(crate) kept_colliders: List,
    #[serde(skip)]
    pub(crate) snapshot_size: Mutex<usize>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl PhysicsWorld {
    pub(crate) fn validate_snapshot(&self) -> Result<(), String> {
        if !self.particle_feeds.is_empty() {
            return Err("live physics particle feeds require a device checkpoint".into());
        }
        Ok(())
    }

    pub(crate) fn restore_caches(&mut self) {
        self.prev_contacts.restore();
        self.curr_contacts.restore();
        let Self { bodies, colliders, sim, kept_bodies, kept_colliders, .. } = self;
        for body in bodies.iter().filter_map(|s| s.value.as_ref()).filter(|b| b.kind == BodyKind::Static) {
            kept_bodies.begin(body.handle.index, true, sim.steps);
            if let Some(rapier) = body.rapier {
                sim.kept_bodies.begin(rapier.0.into_raw_parts().0, true, sim.steps);
            }
            for handle in &body.colliders {
                kept_colliders.begin(handle.index, true, sim.steps);
                let parts = colliders.get(handle.index as usize).and_then(|s| s.value.as_ref()).map(|c| &c.parts);
                for part in parts.into_iter().flatten() {
                    sim.kept_colliders.begin(part.0.into_raw_parts().0, true, sim.steps);
                }
            }
        }
    }

    pub fn new() -> Self {
        Self {
            gravity: Vec2::ZERO,
            bodies_push: false,
            bodies: Vec::new(),
            colliders: Vec::new(),
            static_body_ids: Vec::new(),
            kinematic_body_ids: Vec::new(),
            dynamic_body_ids: Vec::new(),
            joints: Vec::new(),
            particle_groups: Vec::new(),
            fluid_groups: Vec::new(),
            particle_feeds: Vec::new(),
            radial_forces: Vec::new(),
            prev_contacts: ContactSet::default(),
            curr_contacts: ContactSet::default(),
            contact_events: Vec::new(),
            sim: Sim::default(),
            touched: Vec::new(),
            made: 0,
            touching: Vec::new(),
            near: Vec::new(),
            walls: Vec::new(),
            hits: Vec::new(),
            found: Vec::new(),
            static_dirty: true,
            static_version: 0,
            particle_map: MapIndex::default(),
            particle_static_version: None,
            kept_bodies: List::default(),
            kept_colliders: List::default(),
            snapshot_size: Mutex::default(),
        }
    }

    pub fn gravity(&self) -> Vec2 {
        self.gravity
    }
    pub fn set_gravity(&mut self, gravity: Vec2) {
        if self.gravity != gravity {
            self.gravity = gravity;
            // What rests may not any more.
            self.sim.wake_all();
        }
    }
    pub fn bodies_push(&self) -> bool {
        self.bodies_push
    }
    pub fn set_bodies_push(&mut self, value: bool) {
        self.bodies_push = value;
    }

    pub fn create_body(&mut self, kind: BodyKind, position: Vec2) -> BodyHandle {
        let handle = self.alloc_body_handle();
        let body = PhysicsBody {
            handle,
            kind,
            position,
            velocity: Vec2::ZERO,
            force: Vec2::ZERO,
            mass: 1.0,
            gravity_scale: 1.0,
            max_fall_speed: 0.0,
            character_contacts: false,
            continuous_collision: false,
            ignore_one_way: false,
            material: crate::body::BodyMaterial::default(),
            filter: CollisionFilter::default(),
            colliders: Vec::new(),
            sleeping: false,
            enabled: true,
            serial: self.made,
            rapier: None,
            touched: false,
            blocked: false,
            on_floor: false,
            on_wall: false,
        };
        self.made += 1;
        self.bodies[handle.index as usize].value = Some(body);
        self.kept_bodies.begin(handle.index, kind == BodyKind::Static, self.sim.steps);
        self.touch(handle);
        match kind {
            BodyKind::Static => {
                self.static_body_ids.push(handle);
                self.static_dirty = true;
            }
            BodyKind::Kinematic => self.kinematic_body_ids.push(handle),
            BodyKind::Dynamic => self.dynamic_body_ids.push(handle),
        }
        handle
    }

    pub fn remove_body(&mut self, handle: BodyHandle) -> bool {
        let Some(body) = self.body(handle) else {
            return false;
        };
        let kind = body.kind;
        let colliders = body.colliders.clone();
        if let Some(rapier) = body.rapier {
            self.sim.remove_body(rapier);
        }
        for c in colliders {
            if let Some(slot) = self.colliders.get_mut(c.index as usize) {
                if slot.generation == c.generation {
                    self.kept_colliders.wrote(c.index, self.sim.steps);
                    slot.value = None;
                    slot.generation = slot.generation.wrapping_add(1);
                }
            }
        }
        if let Some(slot) = self.bodies.get_mut(handle.index as usize) {
            if slot.generation == handle.generation {
                self.kept_bodies.wrote(handle.index, self.sim.steps);
                slot.value = None;
                slot.generation = slot.generation.wrapping_add(1);
            }
        }
        let list = match kind {
            BodyKind::Static => {
                self.static_dirty = true;
                &mut self.static_body_ids
            }
            BodyKind::Kinematic => &mut self.kinematic_body_ids,
            BodyKind::Dynamic => &mut self.dynamic_body_ids,
        };
        if let Some(pos) = list.iter().position(|h| *h == handle) {
            list.remove(pos);
        }
        self.joints.iter_mut().for_each(|s| {
            if let Some(j) = s.value.as_ref() {
                let remove = j.involves(handle);
                if remove {
                    s.value = None;
                    s.generation = s.generation.wrapping_add(1);
                }
            }
        });
        true
    }

    pub fn body(&self, handle: BodyHandle) -> Option<&PhysicsBody> {
        self.bodies.get(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_ref())
                .flatten()
        })
    }

    pub fn body_mut(&mut self, handle: BodyHandle) -> Option<&mut PhysicsBody> {
        let is_static = self
            .body(handle)
            .is_some_and(|b| b.kind == BodyKind::Static);
        if is_static {
            self.static_dirty = true;
        }
        self.touch(handle);
        self.record_mut(handle)
    }

    /// The record of a body, for the step, which tells rapier itself what it changes.
    pub(crate) fn record_mut(&mut self, handle: BodyHandle) -> Option<&mut PhysicsBody> {
        self.kept_bodies.wrote(handle.index, self.sim.steps);
        self.bodies.get_mut(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_mut())
                .flatten()
        })
    }

    /// Has rapier told about a body before it is next asked.
    pub(crate) fn touch(&mut self, handle: BodyHandle) {
        if let Some(body) = self.record_mut(handle)
            && !body.touched
        {
            body.touched = true;
            self.touched.push(handle);
        }
    }

    fn sync(&mut self) {
        let Self { touched, bodies, colliders, sim, kept_bodies, kept_colliders, .. } = self;
        for handle in touched.drain(..) {
            let slot = bodies.get_mut(handle.index as usize).filter(|s| s.generation == handle.generation);
            let Some(body) = slot.and_then(|s| s.value.as_mut()) else { continue };
            kept_bodies.wrote(handle.index, sim.steps);
            body.touched = false;
            sim.sync_body(body);
            for handle in &body.colliders {
                let Some(collider) = colliders.get_mut(handle.index as usize).and_then(|s| s.value.as_mut()) else {
                    continue;
                };
                kept_colliders.wrote(handle.index, sim.steps);
                sim.sync_collider(body, collider);
                for part in &collider.parts {
                    sim.place(*part, body.position);
                }
            }
        }
    }

    /// Takes a body out of the simulation or puts it back, for a scene object that is switched off
    /// (and every one under it) and on again. While it is off the body is not moved, collides with
    /// nothing, fires no trigger, is not hit by queries or particles and its joints rest. It keeps
    /// its place, its speed and its colliders. What it was touching ends the next step, the others
    /// get their exit then, and what it is touching when it comes back is entered anew.
    /// False for a handle that is not there.
    pub fn set_body_enabled(&mut self, handle: BodyHandle, enabled: bool) -> bool {
        let Some(body) = self.body(handle) else {
            return false;
        };
        if body.enabled == enabled {
            return true;
        }
        if let Some(body) = self.body_mut(handle) {
            body.enabled = enabled;
        }
        true
    }

    /// Whether the body is in the simulation, false for a handle that is not there.
    pub fn is_body_enabled(&self, handle: BodyHandle) -> bool {
        self.body(handle).is_some_and(|b| b.enabled)
    }

    pub fn bodies(&self) -> impl Iterator<Item = &PhysicsBody> {
        self.bodies.iter().filter_map(|s| s.value.as_ref())
    }

    pub fn add_collider(
        &mut self,
        body: BodyHandle,
        shape: ColliderShape,
        role: ColliderRole,
        tag: impl Into<String>,
        one_way: bool,
    ) -> Option<ColliderHandle> {
        let is_static = self.body(body)?.kind == BodyKind::Static;
        if is_static {
            self.static_dirty = true;
        }
        let handle = self.alloc_collider_handle();
        let collider = Collider {
            handle,
            body,
            shape,
            role,
            tag: tag.into(),
            one_way,
            is_touching: false,
            active_contacts: Vec::new(),
            serial: self.made,
            parts: Vec::new(),
            touched: true,
        };
        self.made += 1;
        self.colliders[handle.index as usize].value = Some(collider);
        self.kept_colliders.begin(handle.index, is_static, self.sim.steps);
        self.body_mut(body)?.colliders.push(handle);
        Some(handle)
    }

    /// Takes one collider off its body. What it was touching ends the next step.
    pub fn remove_collider(&mut self, handle: ColliderHandle) -> bool {
        let Some(owner) = self.collider(handle).map(|c| c.body) else {
            return false;
        };
        if self.body(owner).is_some_and(|b| b.kind == BodyKind::Static) {
            self.static_dirty = true;
        }
        if let Some(slot) = self.colliders.get_mut(handle.index as usize) {
            self.kept_colliders.wrote(handle.index, self.sim.steps);
            if let Some(mut collider) = slot.value.take() {
                self.sim.remove_parts(&mut collider.parts);
            }
            slot.generation = slot.generation.wrapping_add(1);
        }
        if let Some(body) = self.bodies.get_mut(owner.index as usize) {
            if body.generation == owner.generation {
                self.kept_bodies.wrote(owner.index, self.sim.steps);
                if let Some(body) = body.value.as_mut() {
                    body.colliders.retain(|c| *c != handle);
                }
            }
        }
        true
    }

    pub fn collider(&self, handle: ColliderHandle) -> Option<&Collider> {
        self.colliders.get(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_ref())
                .flatten()
        })
    }

    pub fn collider_mut(&mut self, handle: ColliderHandle) -> Option<&mut Collider> {
        let body = self.collider(handle)?.body;
        if self.body(body).is_some_and(|b| b.kind == BodyKind::Static) {
            self.static_dirty = true;
        }
        self.touch(body);
        let collider = self.collider_record_mut(handle)?;
        collider.touched = true;
        Some(collider)
    }

    fn collider_record_mut(&mut self, handle: ColliderHandle) -> Option<&mut Collider> {
        self.kept_colliders.wrote(handle.index, self.sim.steps);
        let slot = self.colliders.get_mut(handle.index as usize)?;
        if slot.generation == handle.generation { slot.value.as_mut() } else { None }
    }

    pub fn add_joint(&mut self, joint: Joint) -> JointHandle {
        let handle = self.alloc_joint_handle();
        self.joints[handle.index as usize].value = Some(joint);
        handle
    }
    pub fn remove_joint(&mut self, handle: JointHandle) -> bool {
        if let Some(slot) = self.joints.get_mut(handle.index as usize) {
            if slot.generation == handle.generation && slot.value.is_some() {
                slot.value = None;
                slot.generation = slot.generation.wrapping_add(1);
                return true;
            }
        }
        false
    }
    pub fn joint(&self, handle: JointHandle) -> Option<&Joint> {
        self.joints.get(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_ref())
                .flatten()
        })
    }
    pub fn joint_mut(&mut self, handle: JointHandle) -> Option<&mut Joint> {
        self.joints.get_mut(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_mut())
                .flatten()
        })
    }

    pub fn create_particle_group(&mut self, capacity: usize) -> usize {
        let idx = self.particle_groups.len();
        self.particle_groups.push(ParticleGroup::new(capacity));
        idx
    }
    pub fn create_fluid_particle_group(&mut self, capacity: usize) -> usize {
        let idx = self.fluid_groups.len();
        self.fluid_groups.push(FluidParticleGroup::new(capacity));
        idx
    }
    pub fn particle_group(&self, index: usize) -> Option<&ParticleGroup> {
        self.particle_groups.get(index)
    }
    pub fn particle_group_mut(&mut self, index: usize) -> Option<&mut ParticleGroup> {
        self.particle_groups.get_mut(index)
    }
    pub fn fluid_group(&self, index: usize) -> Option<&FluidParticleGroup> {
        self.fluid_groups.get(index)
    }
    pub fn fluid_group_mut(&mut self, index: usize) -> Option<&mut FluidParticleGroup> {
        self.fluid_groups.get_mut(index)
    }
    pub fn remove_particle_group(&mut self, index: usize) -> bool {
        if index < self.particle_groups.len() {
            self.particle_groups.remove(index);
            true
        } else {
            false
        }
    }
    pub fn remove_fluid_group(&mut self, index: usize) -> bool {
        if index < self.fluid_groups.len() {
            self.fluid_groups.remove(index);
            true
        } else {
            false
        }
    }

    pub fn static_version(&self) -> u64 {
        self.static_version
    }

    /// Creates and registers a shared [`PhysicsParticleFeed2D`] updated after every step.
    pub fn create_particle_feed(&mut self) -> Arc<Mutex<PhysicsParticleFeed2D>> {
        let feed = Arc::new(Mutex::new(PhysicsParticleFeed2D::new()));
        if let Ok(mut guard) = feed.lock() {
            self.publish_particle_feed(&mut guard);
        }
        self.particle_feeds.push(Arc::clone(&feed));
        feed
    }

    /// Registers an externally constructed particle feed to receive shape & impulse snapshots.
    pub fn attach_particle_feed(&mut self, feed: Arc<Mutex<PhysicsParticleFeed2D>>) {
        if !self.particle_feeds.iter().any(|f| Arc::ptr_eq(f, &feed)) {
            if let Ok(mut guard) = feed.lock() {
                self.publish_particle_feed(&mut guard);
            }
            self.particle_feeds.push(feed);
        }
    }

    pub fn remove_particle_feed(&mut self, feed: &Arc<Mutex<PhysicsParticleFeed2D>>) -> bool {
        let before = self.particle_feeds.len();
        self.particle_feeds.retain(|f| !Arc::ptr_eq(f, feed));
        self.particle_feeds.len() != before
    }

    /// Populates `feed` with the current static and dynamic collision shapes from this world.
    pub fn publish_particle_feed(&self, feed: &mut PhysicsParticleFeed2D) {
        if feed.static_version() != self.static_version || feed.static_shapes().is_empty() {
            let static_shapes = self.collect_static_particle_shapes();
            feed.publish_static_snapshot(self.static_version, &static_shapes);
        }
        let (dynamic_shapes, _, _) = self.collect_dynamic_particle_shapes();
        feed.publish_dynamic_shapes(dynamic_shapes);
    }

    pub fn apply_radial_impulse(
        &mut self,
        centre: Vec2,
        radius: f32,
        impulse: f32,
        targets: RadialTargets,
        except: Option<BodyHandle>,
    ) {
        if radius <= 0.0 {
            return;
        }
        if targets.includes_bodies() {
            for i in 0..self.dynamic_body_ids.len() {
                let handle = self.dynamic_body_ids[i];
                if Some(handle) == except {
                    continue;
                }
                let Some(body) = self.body(handle) else {
                    continue;
                };
                let pos = body.position;
                if let Some(push) = radial_push(pos, centre, radius) {
                    if let Some(body) = self.body_mut(handle) {
                        body.apply_impulse(push * impulse);
                    }
                }
            }
        }
        if targets.includes_particles() {
            for group in &mut self.particle_groups {
                group.apply_radial(centre, radius, impulse);
            }
            for group in &mut self.fluid_groups {
                group.apply_radial(centre, radius, impulse);
            }
            for feed in &self.particle_feeds {
                if let Ok(mut f) = feed.lock() {
                    f.add_impulse(centre, radius, impulse);
                }
            }
        }
    }

    pub fn apply_radial_force(
        &mut self,
        centre: Vec2,
        radius: f32,
        force: f32,
        targets: RadialTargets,
        except: Option<BodyHandle>,
    ) {
        if radius <= 0.0 {
            return;
        }
        self.radial_forces
            .push((centre, radius, force, targets, except));
    }
}

impl PhysicsWorld {
    fn alloc_body_handle(&mut self) -> BodyHandle {
        for (i, slot) in self.bodies.iter_mut().enumerate() {
            if slot.value.is_none() {
                return BodyHandle {
                    index: i as u32,
                    generation: slot.generation,
                };
            }
        }
        let index = self.bodies.len() as u32;
        self.bodies.push(Slot {
            generation: 0,
            value: None,
        });
        BodyHandle {
            index,
            generation: 0,
        }
    }
    fn alloc_collider_handle(&mut self) -> ColliderHandle {
        for (i, slot) in self.colliders.iter_mut().enumerate() {
            if slot.value.is_none() {
                return ColliderHandle {
                    index: i as u32,
                    generation: slot.generation,
                };
            }
        }
        let index = self.colliders.len() as u32;
        self.colliders.push(Slot {
            generation: 0,
            value: None,
        });
        ColliderHandle {
            index,
            generation: 0,
        }
    }
    fn alloc_joint_handle(&mut self) -> JointHandle {
        for (i, slot) in self.joints.iter_mut().enumerate() {
            if slot.value.is_none() {
                return JointHandle {
                    index: i as u32,
                    generation: slot.generation,
                };
            }
        }
        let index = self.joints.len() as u32;
        self.joints.push(Slot {
            generation: 0,
            value: None,
        });
        JointHandle {
            index,
            generation: 0,
        }
    }

    pub fn collider_world_aabb(&self, collider: ColliderHandle) -> Option<(Vec2, Vec2)> {
        let c = self.collider(collider)?;
        let b = self.body(c.body)?;
        let (min, max) = c.shape.local_bounds()?;
        Some((b.position + min, b.position + max))
    }

    /// Whether a body stood on something, and whether it was stopped by something beside it, in the last step.
    pub fn footing(&self, handle: BodyHandle) -> (bool, bool) {
        let Some(body) = self.body(handle) else { return (false, false) };
        // What nothing pulls down doesn't run into what it stands on.
        let pulled = self.gravity.y * body.gravity_scale < 0.0;
        let floor = body.on_floor || !pulled && body.enabled && body.velocity.y <= 0.0 && self.has_below(body, 0.5);
        (floor, body.on_wall)
    }

    fn clear_contact_state(&mut self) {
        for i in 0..self.dynamic_body_ids.len() {
            if let Some(body) = self.record_mut(self.dynamic_body_ids[i]) {
                (body.on_floor, body.on_wall) = (false, false);
            }
        }
        let mut touching = std::mem::take(&mut self.touching);
        for handle in touching.drain(..) {
            if let Some(c) = self.collider_record_mut(handle) {
                c.is_touching = false;
                c.active_contacts.clear();
            }
        }
        self.touching = touching;
        self.curr_contacts.clear();
    }

    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        self.apply_queued_forces(dt);
        self.clear_contact_state();
        self.sync();
        if self.static_dirty {
            self.static_dirty = false;
            self.static_version = self.static_version.wrapping_add(1);
        }

        self.move_platforms(dt);
        self.walk(dt);
        self.sync();
        self.step_rapier(dt);
        self.collect_contacts();

        self.solve_joints(dt);
        self.dispatch_contact_events();
        self.step_particles(dt);
    }

    fn apply_queued_forces(&mut self, dt: f32) {
        let mut forces = std::mem::take(&mut self.radial_forces);
        for (centre, radius, force, targets, except) in forces.drain(..) {
            if targets.includes_bodies() {
                for i in 0..self.dynamic_body_ids.len() {
                    let handle = self.dynamic_body_ids[i];
                    let Some(body) = self.record_mut(handle).filter(|b| b.enabled && Some(handle) != except) else {
                        continue;
                    };
                    if let Some(push) = radial_push(body.position, centre, radius) {
                        body.apply_force(push * force);
                    }
                }
            }
            if targets.includes_particles() {
                let impulse = force * dt;
                for g in &mut self.particle_groups {
                    g.apply_radial(centre, radius, impulse);
                }
                for g in &mut self.fluid_groups {
                    g.apply_radial(centre, radius, impulse);
                }
                for feed in &self.particle_feeds {
                    if let Ok(mut f) = feed.lock() {
                        f.add_impulse(centre, radius, impulse);
                    }
                }
            }
        }
        self.radial_forces = forces;
    }

    /// The step of the bodies that rapier moves, with their own forces and their limit on falling.
    fn step_rapier(&mut self, dt: f32) {
        let Self { bodies, sim, dynamic_body_ids, gravity, .. } = self;
        let down = gravity.normalize_or_zero();
        let mut each = |act: &mut dyn FnMut(&mut PhysicsBody, rapier2d::dynamics::RigidBodyHandle)| {
            for handle in dynamic_body_ids.iter() {
                let Some(body) = bodies.get_mut(handle.index as usize).and_then(|s| s.value.as_mut()) else { continue };
                if let Some(rapier) = body.rapier.filter(|_| body.enabled && !body.walks()) {
                    act(body, rapier);
                }
            }
        };
        each(&mut |body, rapier| {
            let falls = body.max_fall_speed > 0.0 && *gravity != Vec2::ZERO;
            if body.force == Vec2::ZERO && !falls {
                return;
            }
            let Some(rigid) = sim.body_mut(rapier) else { return };
            rigid.add_force(vector(body.force), true);
            if falls {
                // The speed that is too much goes before the step adds to it, so it ends at the limit.
                let gained = (*gravity * body.gravity_scale + body.force * body.inverse_mass()) * dt;
                let over = (body.velocity + gained).dot(down) - body.max_fall_speed;
                if over > 0.0 {
                    rigid.set_linvel(vector(body.velocity - down * over), true);
                }
            }
        });
        sim.step(*gravity, dt);
        each(&mut |body, rapier| {
            let Some(rigid) = sim.bodies.get(rapier) else { return };
            body.sleeping = rigid.is_sleeping();
            if !body.sleeping {
                body.position = vec2(rigid.translation());
                body.velocity = vec2(rigid.linvel());
            }
            if body.force != Vec2::ZERO {
                body.force = Vec2::ZERO;
                if let Some(rigid) = sim.body_mut(rapier) {
                    rigid.reset_forces(false);
                }
            }
        });
    }

    /// Writes down what touches what, body by body in the order they were made: first what a body has run into,
    /// then what its sensors are in.
    fn collect_contacts(&mut self) {
        let hits = std::mem::take(&mut self.hits);
        let mut left = &hits[..];
        let mut found = std::mem::take(&mut self.found);
        for i in 0..self.dynamic_body_ids.len() {
            let handle = self.dynamic_body_ids[i];
            let count = left.iter().take_while(|h| h.body == handle).count();
            let (mine, rest) = left.split_at(count);
            left = rest;
            for h in mine {
                self.mark_contact_pair(h.body, h.other, h.collider, h.other_collider, h.point, h.normal, false);
            }
            let Some(body) = self.body(handle).filter(|b| b.enabled) else { continue };
            found.clear();
            for own in body.colliders.iter().filter_map(|c| self.collider(*c)) {
                match own.role {
                    ColliderRole::Solid if !body.walks() => {
                        for (other, normal, now) in own.parts.iter().flat_map(|part| self.sim.touching(*part)) {
                            let Some(other) = self.sim.colliders.get(other).map(|c| tagged(c.user_data)) else { continue };
                            let went_on = |b| self.prev_contacts.contains(&ContactKey { a: handle, b, is_trigger: false });
                            if now || self.collider(other).is_some_and(|c| went_on(c.body)) {
                                self.find(own, other, normal, false, &mut found);
                            }
                        }
                    }
                    ColliderRole::Sensor => self.sense(body, own, &mut found),
                    _ => {}
                }
            }
            found.sort_by_key(|f| (f.trigger, f.order));
            let point = body.position;
            for f in &found {
                self.mark_contact_pair(handle, f.body, f.own, f.collider, point, f.normal, f.trigger);
            }
        }
        self.found = found;
        self.hits = hits;
    }

    fn find(&self, own: &Collider, other: ColliderHandle, normal: Vec2, trigger: bool, out: &mut Vec<Found>) {
        let Some(collider) = self.collider(other) else { return };
        let Some(body) = self.body(collider.body) else { return };
        let order = (own.serial, rank(body.kind), body.serial, collider.serial);
        out.push(Found { order, own: own.handle, body: body.handle, collider: other, normal, trigger });
    }

    /// The solid colliders that a sensor of a body is in.
    fn sense(&self, body: &PhysicsBody, sensor: &Collider, out: &mut Vec<Found>) {
        let Some((_, high)) = sensor.shape.local_bounds() else { return };
        for part in &sensor.parts {
            let Some(zone) = self.sim.placed(*part, body.position) else { continue };
            for leaf in self.sim.bvh().intersect_aabb(&zone.aabb()) {
                let Some((there, _)) = self.sim.colliders.get_unknown_gen(leaf) else { continue };
                let Some(collider) = self.collider(tagged(there.user_data)) else { continue };
                let Some(other) = self.body(collider.body) else { continue };
                if there.is_sensor() || other.handle == body.handle || !other.enabled || !body.filter.can_collide(other.filter) {
                    continue;
                }
                if collider.one_way {
                    let top = collider.shape.local_bounds().map_or(f32::MAX, |(_, max)| other.position.y + max.y);
                    let on = !body.ignore_one_way && !rises(body) && body.position.y + high.y >= top - ONE_WAY_TOLERANCE;
                    if !on {
                        continue;
                    }
                }
                let offset = there.position_wrt_parent().map_or(Vec2::ZERO, |p| vec2(p.translation));
                let solid = crate::geometry::Placed { at: other.position + offset, shape: there.shape() };
                if zone.overlaps(&solid) {
                    self.find(sensor, collider.handle, Vec2::ZERO, true, out);
                }
            }
        }
    }
}

/// Something a body touches, with its place among the others.
struct Found {
    order: (u64, u8, u64, u64),
    own: ColliderHandle,
    body: BodyHandle,
    collider: ColliderHandle,
    normal: Vec2,
    trigger: bool,
}

impl PhysicsWorld {
    pub(crate) fn mark_contact_pair(
        &mut self,
        body_a: BodyHandle,
        body_b: BodyHandle,
        col_a: ColliderHandle,
        col_b: ColliderHandle,
        point: Vec2,
        normal: Vec2,
        is_trigger: bool,
    ) {
        if body_a == body_b {
            return;
        }
        if !is_trigger && let Some(body) = self.record_mut(body_a) {
            body.on_floor |= normal.y > 0.5;
            body.on_wall |= normal.x.abs() > 0.5;
        }
        // Each of them has the other one or neither has. A crate has few and the floor below all crates has many.
        let known = [(col_a, col_b), (col_b, col_a)].map(|(mine, other)| Some((&self.collider(mine)?.active_contacts, other)));
        let known = known.into_iter().flatten().min_by_key(|(list, _)| list.len()).is_some_and(|(list, other)| list.contains(&other));
        for (mine, other) in [(col_a, col_b), (col_b, col_a)] {
            let Some(c) = self.collider_record_mut(mine) else { continue };
            let first = !std::mem::replace(&mut c.is_touching, true);
            if !known {
                c.active_contacts.push(other);
            }
            if first {
                self.touching.push(mine);
            }
        }
        let key_ab = ContactKey {
            a: body_a,
            b: body_b,
            is_trigger,
        };
        let key_ba = ContactKey {
            a: body_b,
            b: body_a,
            is_trigger,
        };
        self.curr_contacts.insert_if_absent(
            key_ab,
            Contact2D {
                other_body: body_b,
                local_collider: col_a,
                other_collider: col_b,
                point,
                normal,
                is_trigger,
            },
        );
        self.curr_contacts.insert_if_absent(
            key_ba,
            Contact2D {
                other_body: body_a,
                local_collider: col_b,
                other_collider: col_a,
                point,
                normal: -normal,
                is_trigger,
            },
        );
    }

    fn solve_joints(&mut self, dt: f32) {
        for i in 0..self.joints.len() {
            let Some(joint) = self.joints[i].value.clone() else { continue };
            // A joint rests while a body it holds is switched off
            let (a, b) = joint.bodies();
            if self.is_body_enabled(a) && b.is_none_or(|b| self.is_body_enabled(b)) {
                joint.solve(self, dt);
            }
        }
    }

    fn dispatch_contact_events(&mut self) {
        self.contact_events.clear();
        for (key, contact) in self.curr_contacts.iter() {
            let existed = self.prev_contacts.contains(key);
            let phase = if existed {
                ContactPhase::Stay
            } else {
                ContactPhase::Enter
            };
            self.contact_events.push(ContactEvent {
                phase,
                body: key.a,
                contact: *contact,
            });
        }
        for (key, contact) in self.prev_contacts.iter() {
            if self.curr_contacts.contains(key) {
                continue;
            }
            self.contact_events.push(ContactEvent {
                phase: ContactPhase::Exit,
                body: key.a,
                contact: *contact,
            });
        }
        std::mem::swap(&mut self.prev_contacts, &mut self.curr_contacts);
        self.curr_contacts.clear();
    }

    pub fn contact_events(&self) -> &[ContactEvent] {
        &self.contact_events
    }

    fn collect_static_particle_shapes(&self) -> Vec<(ColliderShape, Vec2)> {
        let mut shapes = Vec::new();
        // Static colliders that are only for particles come after the solid ones.
        for role in [ColliderRole::Solid, ColliderRole::Particle] {
            for body in self.static_body_ids.iter().filter_map(|b| self.body(*b)).filter(|b| b.enabled) {
                let of_role = body.colliders.iter().filter_map(|c| self.collider(*c)).filter(|c| c.role == role);
                shapes.extend(
                    of_role
                        .filter(|c| role == ColliderRole::Particle || c.shape.local_bounds().is_some())
                        .map(|c| (c.shape.clone(), body.position)),
                );
            }
        }
        shapes
    }

    fn collect_dynamic_particle_shapes(&self) -> (Vec<(ColliderShape, Vec2, Vec2)>, Vec2, Vec2) {
        let mut dynamic_shapes = Vec::new();
        let mut bodies_min = Vec2::splat(f32::MAX);
        let mut bodies_max = Vec2::splat(f32::MIN);
        for &bh in &self.dynamic_body_ids {
            let Some(body) = self.body(bh) else {
                continue;
            };
            if !body.enabled {
                continue;
            }
            // particle fixtures if any, else solid fixtures
            let mut used_particle = false;
            for &ch in &body.colliders {
                let Some(col) = self.collider(ch) else {
                    continue;
                };
                if col.role == ColliderRole::Particle {
                    if let Some((lmin, lmax)) = col.shape.local_bounds() {
                        bodies_min = bodies_min.min(body.position + lmin);
                        bodies_max = bodies_max.max(body.position + lmax);
                    }
                    dynamic_shapes.push((col.shape.clone(), body.position, body.velocity));
                    used_particle = true;
                }
            }
            if !used_particle {
                for &ch in &body.colliders {
                    let Some(col) = self.collider(ch) else {
                        continue;
                    };
                    if col.role != ColliderRole::Solid {
                        continue;
                    }
                    if let Some((lmin, lmax)) = col.shape.local_bounds() {
                        bodies_min = bodies_min.min(body.position + lmin);
                        bodies_max = bodies_max.max(body.position + lmax);
                    }
                    dynamic_shapes.push((col.shape.clone(), body.position, body.velocity));
                }
            }
        }
        (dynamic_shapes, bodies_min, bodies_max)
    }

    fn step_particles(&mut self, dt: f32) {
        if self.particle_groups.is_empty()
            && self.fluid_groups.is_empty()
            && self.particle_feeds.is_empty()
        {
            return;
        }
        let (dynamic_shapes, bodies_min, bodies_max) = self.collect_dynamic_particle_shapes();
        let has_groups = !self.particle_groups.is_empty() || !self.fluid_groups.is_empty();
        let needs_static = has_groups
            || self.particle_feeds.iter().any(|feed| {
                feed.lock()
                    .map(|f| f.static_version() != self.static_version)
                    .unwrap_or(false)
            });
        if needs_static && self.particle_static_version != Some(self.static_version) {
            self.particle_map = MapIndex::build(self.collect_static_particle_shapes());
            self.particle_static_version = Some(self.static_version);
        }

        if has_groups {
            for g in &mut self.particle_groups {
                g.step_indexed(
                    &self.particle_map,
                    &dynamic_shapes,
                    bodies_min,
                    bodies_max,
                    dt,
                );
            }
            for g in &mut self.fluid_groups {
                g.step_indexed(
                    &self.particle_map,
                    &dynamic_shapes,
                    bodies_min,
                    bodies_max,
                    dt,
                );
            }
        }

        for feed in &self.particle_feeds {
            if let Ok(mut f) = feed.lock() {
                if f.static_version() != self.static_version {
                    f.publish_static_snapshot(self.static_version, self.particle_map.shapes());
                }
                f.publish_dynamic_shapes(dynamic_shapes.iter().cloned());
            }
        }
    }

    // --- Queries ---

    /// The colliders that `check` finds by the box around them, in a fixed order: by kind of body, then by age.
    /// What changed since the last step is handed over unchecked.
    fn candidates(&self, check: impl Fn(&Aabb) -> bool) -> Vec<(&PhysicsBody, &Collider)> {
        let mut found = Vec::new();
        let mut add = |collider: &Collider, touched: bool| {
            if let Some(body) = self.body(collider.body).filter(|b| b.enabled && b.touched == touched)
                && collider.role != ColliderRole::Particle
            {
                found.push(((rank(body.kind), body.serial, collider.serial), body.handle, collider.handle));
            }
        };
        for leaf in self.sim.bvh().leaves(|node| check(&node.aabb())) {
            let there = self.sim.colliders.get_unknown_gen(leaf);
            if let Some(collider) = there.and_then(|(c, _)| self.collider(tagged(c.user_data))) {
                add(collider, false);
            }
        }
        for body in self.touched.iter().filter_map(|b| self.body(*b)) {
            for collider in body.colliders.iter().filter_map(|c| self.collider(*c)) {
                add(collider, true);
            }
        }
        found.sort_unstable_by_key(|f| f.0);
        found.dedup_by_key(|f| f.0);
        found.iter().filter_map(|(_, b, c)| Some((self.body(*b)?, self.collider(*c)?))).collect()
    }

    pub fn raycast(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
        include_triggers: bool,
        ignore: Option<BodyHandle>,
    ) -> Option<RaycastHit2D> {
        let mut best: Option<RaycastHit2D> = None;
        let skip = |body| Some(body) == ignore;
        self.cast_ray(origin, direction, max_distance, layer_mask, include_triggers, skip, |hit| {
            let nearest = hit.distance;
            best = Some(hit);
            nearest
        });
        best
    }

    /// The first solid collider on a ray, past every body that `skip` names.
    pub fn raycast_past(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
        skip: impl Fn(BodyHandle) -> bool,
    ) -> Option<RaycastHit2D> {
        let mut best: Option<RaycastHit2D> = None;
        self.cast_ray(origin, direction, max_distance, layer_mask, false, skip, |hit| {
            let nearest = hit.distance;
            best = Some(hit);
            nearest
        });
        best
    }

    pub fn raycast_all(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
        include_triggers: bool,
        ignore: Option<BodyHandle>,
    ) -> Vec<RaycastHit2D> {
        let mut results = Vec::new();
        let skip = |body| Some(body) == ignore;
        self.cast_ray(origin, direction, max_distance, layer_mask, include_triggers, skip, |hit| {
            results.push(hit);
            max_distance
        });
        results.sort_by(|a, b| {
            a.distance
                .partial_cmp(&b.distance)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results
    }

    /// Hands every hit to `see`, which says how far the ray goes from there on.
    fn cast_ray(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
        include_triggers: bool,
        skip: impl Fn(BodyHandle) -> bool,
        mut see: impl FnMut(RaycastHit2D) -> f32,
    ) {
        if max_distance <= 0.0 || direction.length_squared() <= 1e-10 {
            return;
        }
        let dir = direction.normalize();
        let ray = Ray::new(vector(origin), vector(dir));
        let mut length = max_distance;
        for (body, collider) in self.candidates(|aabb| {
            // A ray along a side of a box is a matter of rounding.
            aabb.loosened(0.01).intersects_local_ray(&ray, max_distance)
        }) {
            if (body.filter.layer & layer_mask) == 0
                || skip(body.handle)
                || (collider.role == ColliderRole::Sensor && !include_triggers)
            {
                continue;
            }
            if let Some((distance, normal)) = raycast_shape(&collider.shape, body.position, origin, dir, length) {
                length = see(RaycastHit2D {
                    body: body.handle,
                    collider: collider.handle,
                    point: origin + dir * distance,
                    normal,
                    distance,
                    fraction: distance / max_distance,
                });
            }
        }
    }

    pub fn overlap_point(
        &self,
        point: Vec2,
        layer_mask: u32,
        include_triggers: bool,
    ) -> Vec<BodyHandle> {
        let probe = ColliderShape::circle(Vec2::ZERO, 0.001);
        self.overlap_shape(&probe, point, layer_mask, include_triggers)
    }
    pub fn overlap_circle(
        &self,
        center: Vec2,
        radius: f32,
        layer_mask: u32,
        include_triggers: bool,
    ) -> Vec<BodyHandle> {
        let probe = ColliderShape::circle(Vec2::ZERO, radius.max(0.001));
        self.overlap_shape(&probe, center, layer_mask, include_triggers)
    }
    pub fn overlap_box(
        &self,
        center: Vec2,
        size: Vec2,
        layer_mask: u32,
        include_triggers: bool,
    ) -> Vec<BodyHandle> {
        let probe = ColliderShape::rectangle(-size * 0.5, size);
        self.overlap_shape(&probe, center, layer_mask, include_triggers)
    }

    fn overlap_shape(
        &self,
        probe: &ColliderShape,
        probe_pos: Vec2,
        layer_mask: u32,
        include_triggers: bool,
    ) -> Vec<BodyHandle> {
        let mut out = Vec::new();
        self.overlapping(probe, probe_pos, |body, collider| {
            if (body.filter.layer & layer_mask) != 0
                && (collider.role != ColliderRole::Sensor || include_triggers)
                && out.last() != Some(&body.handle)
            {
                out.push(body.handle);
            }
            true
        });
        out
    }

    /// Hands over the colliders that overlap `shape` at `position`, as long as `see` wants more.
    fn overlapping(&self, shape: &ColliderShape, position: Vec2, mut see: impl FnMut(&PhysicsBody, &Collider) -> bool) {
        let Some((low, high)) = shape.local_bounds() else { return };
        let mut probe = Vec::new();
        parts(shape, &mut probe);
        let area = Aabb::new(vector(position + low - 0.01), vector(position + high + 0.01));
        let mut pieces: Vec<Part> = Vec::new();
        for (body, collider) in self.candidates(|aabb| {
            aabb.intersects(&area)
        }) {
            if matches!(collider.shape, ColliderShape::Outline { .. }) {
                continue;
            }
            pieces.clear();
            parts(&collider.shape, &mut pieces);
            let meets = probe.iter().any(|a| {
                pieces.iter().any(|b| a.placed(position).overlaps(&b.placed(body.position)))
            });
            if meets && !see(body, collider) {
                return;
            }
        }
    }

    /// Whether `shape` placed at `position` sticks into the map: any solid collider of a static
    /// body that is not a one-way platform (a platform is passed through, so a body inside one is
    /// not stuck in anything). C# `PhysicsWorld.OverlapsStatic`. Triggers are not the map and
    /// never count. Answers from the world as it is now, also for statics added since the last
    /// step.
    pub fn overlaps_static(&self, shape: &ColliderShape, position: Vec2) -> bool {
        let mut stuck = false;
        self.overlapping(shape, position, |body, collider| {
            stuck = body.kind == BodyKind::Static && collider.role == ColliderRole::Solid && !collider.one_way;
            !stuck
        });
        stuck
    }

    /// [`overlaps_static`](Self::overlaps_static) without the tree: every solid, not one way,
    /// collider of every enabled static body is tried. It is the answer the tree has to give,
    /// for the workloads that pair the two.
    #[cfg(test)]
    pub(crate) fn overlaps_static_linear(&self, shape: &ColliderShape, position: Vec2) -> bool {
        let pieces = |shape: &ColliderShape| {
            let mut out = Vec::new();
            parts(shape, &mut out);
            out
        };
        let probe = pieces(shape);
        self.static_body_ids.iter().filter_map(|b| self.body(*b)).filter(|b| b.enabled).any(|body| {
            let solid = body.colliders.iter().filter_map(|c| self.collider(*c)).filter(|c| {
                c.role == ColliderRole::Solid && !c.one_way && !matches!(c.shape, ColliderShape::Outline { .. })
            });
            solid.flat_map(|c| pieces(&c.shape)).any(|part| {
                probe.iter().any(|p| p.placed(position).overlaps(&part.placed(body.position)))
            })
        })
    }

    pub fn contacts(&self) -> Vec<Contact2D> {
        self.prev_contacts.iter().map(|(_, c)| *c).collect()
    }
}

fn radial_push(position: Vec2, centre: Vec2, radius: f32) -> Option<Vec2> {
    let away = position - centre;
    let distance = away.length();
    if distance >= radius {
        return None;
    }
    let dir = if distance > 0.0001 {
        away / distance
    } else {
        Vec2::Y
    };
    Some(dir * (1.0 - distance / radius))
}

macro_rules! group_checkpoints {
    ($module:ident, $group:ty) => {
        mod $module {
            use super::*;
            use serde::Deserialize;

            pub(super) fn serialize<S: serde::Serializer>(
                groups: &[$group],
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                serializer.collect_seq(groups.iter().map(|group| (group.capacity(), group)))
            }

            pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Vec<$group>, D::Error> {
                let groups = Vec::<(usize, $group)>::deserialize(deserializer)?;
                groups.into_iter().map(|(capacity, mut group)| {
                    group.restore_capacity(capacity).map_err(serde::de::Error::custom)?;
                    Ok(group)
                }).collect()
            }
        }
    };
}

group_checkpoints!(particle_checkpoints, ParticleGroup);
group_checkpoints!(fluid_checkpoints, FluidParticleGroup);
