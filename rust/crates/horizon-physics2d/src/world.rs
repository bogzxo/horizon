use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use glam::Vec2;

use crate::body::{BodyHandle, BodyKind, CollisionFilter, PhysicsBody};
use crate::joint::{Joint, JointHandle};
use crate::map_index::MapIndex;
use crate::particle::{FluidParticleGroup, ParticleGroup, PhysicsParticleFeed2D};
use crate::shape::{
    Collider, ColliderHandle, ColliderRole, ColliderShape, Contact2D, RaycastHit2D,
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
struct ContactKey {
    a: BodyHandle,
    b: BodyHandle,
    is_trigger: bool,
}

/// Contacts in the order they were first recorded in a step. Events go out in this order, so the
/// same scene gives the same events in the same order on every run and every target (the C#
/// `Dictionary` the world was ported from enumerates in insertion order as well).
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ContactSet {
    entries: Vec<(ContactKey, Contact2D)>,
    #[serde(skip)]
    index: HashMap<ContactKey, usize>,
}

impl ContactSet {
    fn insert_if_absent(&mut self, key: ContactKey, contact: Contact2D) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.index.entry(key) {
            slot.insert(self.entries.len());
            self.entries.push((key, contact));
        }
    }
    fn contains(&self, key: &ContactKey) -> bool {
        self.index.contains_key(key)
    }
    fn iter(&self) -> impl Iterator<Item = &(ContactKey, Contact2D)> {
        self.entries.iter()
    }
    fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ContactPhase {
    Enter,
    Stay,
    Exit,
}

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ContactEvent {
    pub phase: ContactPhase,
    pub body: BodyHandle,
    pub contact: Contact2D,
}

#[derive(Default, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

#[derive(Debug, Clone, Copy)]
struct StaticEntry {
    body: BodyHandle,
    collider: ColliderHandle,
    body_pos: Vec2,
    min: Vec2,
    max: Vec2,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PhysicsWorld {
    gravity: Vec2,
    bodies_push: bool,
    bodies: Vec<Slot<PhysicsBody>>,
    colliders: Vec<Slot<Collider>>,
    static_body_ids: Vec<BodyHandle>,
    kinematic_body_ids: Vec<BodyHandle>,
    dynamic_body_ids: Vec<BodyHandle>,
    joints: Vec<Slot<Joint>>,
    #[serde(with = "particle_checkpoints")]
    particle_groups: Vec<ParticleGroup>,
    #[serde(with = "fluid_checkpoints")]
    fluid_groups: Vec<FluidParticleGroup>,
    #[serde(skip)]
    particle_feeds: Vec<Arc<Mutex<PhysicsParticleFeed2D>>>,
    radial_forces: Vec<(Vec2, f32, f32, RadialTargets, Option<BodyHandle>)>,
    prev_contacts: ContactSet,
    curr_contacts: ContactSet,
    contact_events: Vec<ContactEvent>,
    #[serde(skip)]
    static_grid: StaticGrid,
    static_dirty: bool,
    static_version: u64,
    // The map as particles see it, kept until the map changes (see `static_version`)
    #[serde(skip)]
    particle_map: MapIndex,
    #[serde(skip)]
    particle_static_version: Option<u64>,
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
        for contacts in [&mut self.prev_contacts, &mut self.curr_contacts] {
            contacts.index = contacts.entries.iter().enumerate()
                .map(|(index, (contact, _))| (*contact, index)).collect();
        }
        if !self.static_dirty {
            let entries = StaticGrid::build_entries(self);
            self.static_grid.install(entries);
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
            static_grid: StaticGrid::default(),
            static_dirty: true,
            static_version: 0,
            particle_map: MapIndex::default(),
            particle_static_version: None,
        }
    }

    pub fn gravity(&self) -> Vec2 {
        self.gravity
    }
    pub fn set_gravity(&mut self, gravity: Vec2) {
        self.gravity = gravity;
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
            stops_flush: false,
            continuous_collision: false,
            passes_one_way: false,
            material: crate::body::BodyMaterial::default(),
            filter: CollisionFilter::default(),
            colliders: Vec::new(),
            sleeping: false,
            enabled: true,
        };
        self.bodies[handle.index as usize].value = Some(body);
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
        for c in colliders {
            if let Some(slot) = self.colliders.get_mut(c.index as usize) {
                if slot.generation == c.generation {
                    slot.value = None;
                    slot.generation = slot.generation.wrapping_add(1);
                }
            }
        }
        if let Some(slot) = self.bodies.get_mut(handle.index as usize) {
            if slot.generation == handle.generation {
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
        self.bodies.get_mut(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_mut())
                .flatten()
        })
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
        };
        self.colliders[handle.index as usize].value = Some(collider);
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
            slot.value = None;
            slot.generation = slot.generation.wrapping_add(1);
        }
        if let Some(body) = self.bodies.get_mut(owner.index as usize) {
            if body.generation == owner.generation {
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
        let is_static = self
            .collider(handle)
            .and_then(|c| self.body(c.body))
            .is_some_and(|b| b.kind == BodyKind::Static);
        if is_static {
            self.static_dirty = true;
        }
        self.colliders.get_mut(handle.index as usize).and_then(|s| {
            (s.generation == handle.generation)
                .then_some(s.value.as_mut())
                .flatten()
        })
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

    fn can_bodies_collide(&self, a: BodyHandle, b: BodyHandle) -> bool {
        let (Some(ba), Some(bb)) = (self.body(a), self.body(b)) else {
            return false;
        };
        ba.enabled && bb.enabled && ba.filter.can_collide(bb.filter)
    }

    pub fn collider_world_aabb(&self, collider: ColliderHandle) -> Option<(Vec2, Vec2)> {
        let c = self.collider(collider)?;
        let b = self.body(c.body)?;
        let (min, max) = c.shape.local_bounds()?;
        Some((b.position + min, b.position + max))
    }

    fn clear_contact_state(&mut self) {
        // clear static fixture contacts only for those touched last step (like C# touchedStaticFixtures)
        // For simplicity clear all colliders' touch flags/contacts; deterministic and cheap enough.
        for slot in &mut self.colliders {
            if let Some(c) = slot.value.as_mut() {
                c.is_touching = false;
                c.active_contacts.clear();
            }
        }
        self.curr_contacts.clear();
    }

    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        // 0. apply queued radial forces
        let forces = std::mem::take(&mut self.radial_forces);
        for (centre, radius, force, targets, except) in forces {
            if targets.includes_bodies() {
                for i in 0..self.dynamic_body_ids.len() {
                    let handle = self.dynamic_body_ids[i];
                    if Some(handle) == except {
                        continue;
                    }
                    let Some(body) = self.body(handle) else {
                        continue;
                    };
                    if !body.enabled {
                        continue;
                    }
                    let pos = body.position;
                    if let Some(push) = radial_push(pos, centre, radius) {
                        if let Some(body) = self.body_mut(handle) {
                            body.apply_force(push * force);
                        }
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

        // 1. reset contacts
        // Keep previous contacts for lifecycle dispatch.
        self.clear_contact_state();

        // Rebuild static grid only when static bodies or colliders changed.
        if self.static_dirty {
            let grid_entries = StaticGrid::build_entries(self);
            self.static_grid.install(grid_entries);
            self.static_dirty = false;
            self.static_version = self.static_version.wrapping_add(1);
        }

        // Move kinematic bodies and carry resting dynamic bodies (or push swept dynamic bodies)
        let kin_ids: Vec<BodyHandle> = self
            .kinematic_body_ids
            .iter()
            .copied()
            .filter(|&h| self.body(h).is_some_and(|b| b.enabled))
            .collect();
        for k in kin_ids {
            let Some(kin) = self.body(k).cloned() else {
                continue;
            };
            let delta = kin.velocity * dt;
            if delta == Vec2::ZERO {
                continue;
            }
            let old_kin_pos = kin.position;
            let new_kin_pos = old_kin_pos + delta;
            let gravity = self.gravity;
            let dyn_ids = self.dynamic_body_ids.clone();
            for d in dyn_ids {
                if !self.can_bodies_collide(d, k) {
                    continue;
                }
                if self.is_standing_on(d, k) {
                    if let Some(db) = self.body_mut(d) {
                        db.position += delta;
                    }
                    continue;
                }
                // Swept push for dynamic bodies struck by moving solid non-one-way kinematic
                // colliders. The sweep is sampled so a fast platform cannot step over a body, and
                // the body is carried the rest of the way from the first contact.
                let Some(dyn_body) = self.body(d).cloned() else {
                    continue;
                };
                let mut pushed_delta = Vec2::ZERO;
                let mut hit_pair: Option<(ColliderHandle, ColliderHandle, Vec2)> = None;
                for &kc in &kin.colliders {
                    let Some(kcol) = self.collider(kc).cloned() else {
                        continue;
                    };
                    if kcol.role != ColliderRole::Solid || kcol.one_way {
                        continue;
                    }
                    for &dc in &dyn_body.colliders {
                        let Some(dcol) = self.collider(dc).cloned() else {
                            continue;
                        };
                        if dcol.role != ColliderRole::Solid {
                            continue;
                        }
                        let Some(contact) = first_sweep_contact(
                            &kcol.shape,
                            old_kin_pos,
                            delta,
                            &dcol.shape,
                            dyn_body.position,
                        ) else {
                            continue;
                        };
                        let needed = delta * (1.0 - contact);
                        if needed.length_squared() > pushed_delta.length_squared() {
                            pushed_delta = needed;
                            hit_pair = Some((dc, kc, delta.normalize_or_zero()));
                        }
                    }
                }
                let mut squeezed = false;
                if pushed_delta != Vec2::ZERO {
                    // A body can be pushed into scenery. Only the free part of the push is applied,
                    // the rest is a squeeze that the dynamic solve resolves against the platform.
                    let free = self.free_push_fraction(d, &dyn_body, pushed_delta);
                    squeezed = free < 1.0;
                    pushed_delta *= free;
                }
                if pushed_delta != Vec2::ZERO {
                    if let Some(db) = self.body_mut(d) {
                        // A body that is pushed leaves with the platform's speed along the push.
                        // The dynamic step that follows moves it by its speed once more, so the
                        // distance of that move is taken off the push. It ends touching the
                        // platform instead of a step ahead of it. A squeezed body keeps its own
                        // velocity and is left to the dynamic step.
                        let mut coming = Vec2::ZERO;
                        if !squeezed {
                            if delta.x.abs() > 0.0 && db.velocity.x * delta.x <= 0.0 {
                                db.velocity.x = kin.velocity.x;
                            }
                            if delta.y.abs() > 0.0 && db.velocity.y * delta.y <= 0.0 {
                                db.velocity.y = kin.velocity.y;
                            }
                            let speed = db.velocity
                                + (gravity * db.gravity_scale + db.force * db.inverse_mass()) * dt;
                            if delta.x.abs() > 0.0 {
                                coming.x = speed.x * dt;
                            }
                            if delta.y.abs() > 0.0 {
                                coming.y = speed.y * dt;
                            }
                        }
                        db.position += pushed_delta - coming;
                    }
                    if let Some((dc, kc, normal)) = hit_pair {
                        self.mark_contact_pair(
                            d,
                            k,
                            dc,
                            kc,
                            dyn_body.position + pushed_delta,
                            normal,
                            false,
                        );
                    }
                }
            }
            if let Some(kb) = self.body_mut(k) {
                kb.position = new_kin_pos;
            }
        }

        // Precompute dynamic AABBs for broadphase
        let dyn_ids: Vec<BodyHandle> = self
            .dynamic_body_ids
            .iter()
            .copied()
            .filter(|&h| self.body(h).is_some_and(|b| b.enabled))
            .collect();
        let mut dyn_bounds: Vec<(BodyHandle, Vec2, Vec2, bool)> = Vec::with_capacity(dyn_ids.len());
        for &h in &dyn_ids {
            let mut min = Vec2::splat(f32::MAX);
            let mut max = Vec2::splat(f32::MIN);
            let mut has = false;
            if let Some(body) = self.body(h) {
                let pos = body.position;
                for &c in &body.colliders {
                    let Some(col) = self.collider(c) else {
                        continue;
                    };
                    if col.role != ColliderRole::Solid {
                        continue;
                    }
                    let Some((lmin, lmax)) = col.shape.local_bounds() else {
                        continue;
                    };
                    min = min.min(pos + lmin);
                    max = max.max(pos + lmax);
                    has = true;
                }
            }
            dyn_bounds.push((h, min, max, has));
        }

        // Solve dynamic bodies
        for (body_index, &body_handle) in dyn_ids.iter().enumerate() {
            let Some(body_snapshot) = self.body(body_handle).cloned() else {
                continue;
            };
            let mut body = body_snapshot;

            // gravity / force integration
            body.velocity +=
                (self.gravity * body.gravity_scale + (body.force * body.inverse_mass())) * dt;
            if body.material.linear_drag > 0.0 {
                let drag = (1.0 - body.material.linear_drag * dt).max(0.0);
                body.velocity *= drag;
            }
            if body.max_fall_speed > 0.0 && self.gravity != Vec2::ZERO {
                let down = self.gravity.normalize_or_zero();
                let falling = body.velocity.dot(down);
                if falling > body.max_fall_speed {
                    body.velocity -= down * (falling - body.max_fall_speed);
                }
            }
            body.force = Vec2::ZERO;

            let substeps = compute_ccd_substeps(&body, self, dt);
            let sub_dt = dt / substeps as f32;
            let mut next_pos_y = body.position;

            for _ in 0..substeps {
                let current = next_pos_y;
                let mut next_x = Vec2::new(current.x + body.velocity.x * sub_dt, current.y);
                let mut bounced_x = false;

                // X axis
                let colliders = body.colliders.clone();
                for &col_h in &colliders {
                    let Some(col) = self.collider(col_h).cloned() else {
                        continue;
                    };
                    if col.role != ColliderRole::Solid {
                        continue;
                    }
                    let local = col.shape.local_bounds();

                    // static
                    if let Some((lmin, lmax)) = local {
                        let qmin = current.min(next_x) + lmin;
                        let qmax = current.max(next_x) + lmax;
                        let candidates = self.static_grid.query(qmin, qmax);
                        for entry in candidates {
                            if !self.can_bodies_collide(body.handle, entry.body) {
                                continue;
                            }
                            let Some(other_col) = self.collider(entry.collider).cloned() else {
                                continue;
                            };
                            if other_col.one_way {
                                continue;
                            }
                            if shapes_intersect(
                                &col.shape,
                                next_x,
                                &other_col.shape,
                                entry.body_pos,
                            ) {
                                let dir_x = (next_x.x - current.x).signum();
                                if body.stops_flush || body.continuous_collision {
                                    let t = reach(
                                        &col.shape,
                                        next_x,
                                        current,
                                        &other_col.shape,
                                        entry.body_pos,
                                    );
                                    next_x.x = current.x + (next_x.x - current.x) * t;
                                } else {
                                    next_x.x = current.x;
                                }
                                if !bounced_x {
                                    body.velocity.x = bounce(
                                        body.velocity.x,
                                        body.material.restitution,
                                        sub_dt,
                                        self.gravity.length(),
                                    );
                                    bounced_x = true;
                                }
                                apply_contact_friction(
                                    &mut body,
                                    self.body(entry.body)
                                        .map(|b| b.material.friction)
                                        .unwrap_or(0.0),
                                    false,
                                    sub_dt,
                                );
                                self.mark_contact_pair(
                                    body.handle,
                                    entry.body,
                                    col.handle,
                                    entry.collider,
                                    next_x,
                                    Vec2::new(-dir_x, 0.0),
                                    false,
                                );
                            }
                        }
                    }

                    // kinematic
                    let kin_ids2 = self.kinematic_body_ids.clone();
                    for kin_h in kin_ids2 {
                        if !self.can_bodies_collide(body.handle, kin_h) {
                            continue;
                        }
                        let Some(kin_body) = self.body(kin_h).cloned() else {
                            continue;
                        };
                        for &other_h in &kin_body.colliders {
                            let Some(other_col) = self.collider(other_h).cloned() else {
                                continue;
                            };
                            if other_col.role != ColliderRole::Solid {
                                continue;
                            }
                            if other_col.one_way {
                                continue;
                            }
                            if shapes_intersect(
                                &col.shape,
                                next_x,
                                &other_col.shape,
                                kin_body.position,
                            ) {
                                let dir_x = (next_x.x - current.x).signum();
                                if body.stops_flush || body.continuous_collision {
                                    let t = reach(
                                        &col.shape,
                                        next_x,
                                        current,
                                        &other_col.shape,
                                        kin_body.position,
                                    );
                                    next_x.x = current.x + (next_x.x - current.x) * t;
                                } else {
                                    next_x.x = current.x;
                                }
                                if !bounced_x {
                                    body.velocity.x = kin_body.velocity.x
                                        + bounce(
                                            body.velocity.x - kin_body.velocity.x,
                                            body.material.restitution,
                                            sub_dt,
                                            self.gravity.length(),
                                        );
                                    bounced_x = true;
                                }
                                self.mark_contact_pair(
                                    body.handle,
                                    kin_h,
                                    col.handle,
                                    other_h,
                                    next_x,
                                    Vec2::new(-dir_x, 0.0),
                                    false,
                                );
                            }
                        }
                    }

                    // dynamic
                    if dyn_ids.len() > 1 {
                        let (lmin, lmax) = local.unwrap_or((Vec2::ZERO, Vec2::ZERO));
                        let mut box_min = next_x + lmin;
                        let mut box_max = next_x + lmax;
                        for other_index in 0..dyn_ids.len() {
                            if other_index == body_index {
                                continue;
                            }
                            let (other_h, omin, omax, has_bounds) = dyn_bounds[other_index];
                            if local.is_some()
                                && (!has_bounds
                                    || box_max.x < omin.x
                                    || box_min.x > omax.x
                                    || box_max.y < omin.y
                                    || box_min.y > omax.y)
                            {
                                continue;
                            }
                            if !self.can_bodies_collide(body.handle, other_h) {
                                continue;
                            }
                            let Some(mut other_body) = self.body(other_h).cloned() else {
                                continue;
                            };
                            let mut resolved_other = false;
                            for &other_hc in &other_body.colliders.clone() {
                                let Some(other_col) = self.collider(other_hc).cloned() else {
                                    continue;
                                };
                                if other_col.role != ColliderRole::Solid {
                                    continue;
                                }
                                if shapes_intersect(
                                    &col.shape,
                                    next_x,
                                    &other_col.shape,
                                    other_body.position,
                                ) {
                                    let dir_x = (next_x.x - current.x).signum();
                                    if self.bodies_push {
                                        if body.stops_flush || body.continuous_collision {
                                            let t = reach(
                                                &col.shape,
                                                next_x,
                                                current,
                                                &other_col.shape,
                                                other_body.position,
                                            );
                                            next_x.x = current.x + (next_x.x - current.x) * t;
                                        } else {
                                            next_x.x = current.x;
                                        }
                                        if !resolved_other {
                                            shove_pair(&mut body, &mut other_body, true);
                                            if let Some(slot) = self.body_mut(other_h) {
                                                *slot = other_body.clone();
                                            }
                                            resolved_other = true;
                                        }
                                    } else {
                                        next_x.x = current.x;
                                        if !bounced_x {
                                            body.velocity.x =
                                                -body.velocity.x * body.material.restitution;
                                            bounced_x = true;
                                        }
                                        if !resolved_other {
                                            other_body.velocity.x = -body.velocity.x;
                                            if let Some(slot) = self.body_mut(other_h) {
                                                *slot = other_body.clone();
                                            }
                                            resolved_other = true;
                                        }
                                    }
                                    if local.is_some() {
                                        box_min = next_x + lmin;
                                        box_max = next_x + lmax;
                                    }
                                    self.mark_contact_pair(
                                        body.handle,
                                        other_h,
                                        col.handle,
                                        other_hc,
                                        next_x,
                                        Vec2::new(-dir_x, 0.0),
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }

                // Y axis
                let start_y = Vec2::new(next_x.x, current.y);
                let mut next_y = Vec2::new(next_x.x, current.y + body.velocity.y * sub_dt);
                let mut bounced_y = false;
                for &col_h in &body.colliders.clone() {
                    let Some(col) = self.collider(col_h).cloned() else {
                        continue;
                    };
                    if col.role != ColliderRole::Solid {
                        continue;
                    }
                    let local = col.shape.local_bounds();

                    if let Some((lmin, lmax)) = local {
                        let qmin = start_y.min(next_y) + lmin;
                        let qmax = start_y.max(next_y) + lmax;
                        let candidates = self.static_grid.query(qmin, qmax);
                        for entry in candidates {
                            if !self.can_bodies_collide(body.handle, entry.body) {
                                continue;
                            }
                            let Some(other_col) = self.collider(entry.collider).cloned() else {
                                continue;
                            };
                            if other_col.one_way
                                && !self.lands_on_static(&body, &col.shape, entry, start_y, false)
                            {
                                continue;
                            }
                            if shapes_intersect(
                                &col.shape,
                                next_y,
                                &other_col.shape,
                                entry.body_pos,
                            ) {
                                let dir_y = (next_y.y - current.y).signum();
                                if body.stops_flush || body.continuous_collision {
                                    let t = reach(
                                        &col.shape,
                                        next_y,
                                        start_y,
                                        &other_col.shape,
                                        entry.body_pos,
                                    );
                                    next_y.y = current.y + (next_y.y - current.y) * t;
                                } else {
                                    next_y.y = current.y;
                                }
                                if !bounced_y {
                                    body.velocity.y = bounce(
                                        body.velocity.y,
                                        body.material.restitution,
                                        sub_dt,
                                        self.gravity.length(),
                                    );
                                    bounced_y = true;
                                }
                                apply_contact_friction(
                                    &mut body,
                                    self.body(entry.body)
                                        .map(|b| b.material.friction)
                                        .unwrap_or(0.0),
                                    true,
                                    sub_dt,
                                );
                                self.mark_contact_pair(
                                    body.handle,
                                    entry.body,
                                    col.handle,
                                    entry.collider,
                                    next_y,
                                    Vec2::new(0.0, -dir_y),
                                    false,
                                );
                            }
                        }
                    }

                    // kinematic Y
                    let kin_ids2 = self.kinematic_body_ids.clone();
                    for kin_h in kin_ids2 {
                        if !self.can_bodies_collide(body.handle, kin_h) {
                            continue;
                        }
                        let Some(kin_body) = self.body(kin_h).cloned() else {
                            continue;
                        };
                        for &other_h in &kin_body.colliders {
                            let Some(other_col) = self.collider(other_h).cloned() else {
                                continue;
                            };
                            if other_col.role != ColliderRole::Solid {
                                continue;
                            }
                            if other_col.one_way
                                && !lands_on_shape(
                                    &body,
                                    &col.shape,
                                    &other_col.shape,
                                    kin_body.position,
                                    start_y,
                                    false,
                                )
                            {
                                continue;
                            }
                            if shapes_intersect(
                                &col.shape,
                                next_y,
                                &other_col.shape,
                                kin_body.position,
                            ) {
                                let dir_y = (next_y.y - current.y).signum();
                                if body.stops_flush || body.continuous_collision {
                                    let t = reach(
                                        &col.shape,
                                        next_y,
                                        start_y,
                                        &other_col.shape,
                                        kin_body.position,
                                    );
                                    next_y.y = current.y + (next_y.y - current.y) * t;
                                } else {
                                    next_y.y = current.y;
                                }
                                if !bounced_y {
                                    body.velocity.y = kin_body.velocity.y
                                        + bounce(
                                            body.velocity.y - kin_body.velocity.y,
                                            body.material.restitution,
                                            sub_dt,
                                            self.gravity.length(),
                                        );
                                    bounced_y = true;
                                }
                                apply_contact_friction(
                                    &mut body,
                                    kin_body.material.friction,
                                    true,
                                    sub_dt,
                                );
                                self.mark_contact_pair(
                                    body.handle,
                                    kin_h,
                                    col.handle,
                                    other_h,
                                    next_y,
                                    Vec2::new(0.0, -dir_y),
                                    false,
                                );
                            }
                        }
                    }

                    // dynamic Y
                    if dyn_ids.len() > 1 {
                        let (lmin, lmax) = local.unwrap_or((Vec2::ZERO, Vec2::ZERO));
                        let mut box_min = next_y + lmin;
                        let mut box_max = next_y + lmax;
                        for other_index in 0..dyn_ids.len() {
                            if other_index == body_index {
                                continue;
                            }
                            let (other_h, omin, omax, has_bounds) = dyn_bounds[other_index];
                            if local.is_some()
                                && (!has_bounds
                                    || box_max.x < omin.x
                                    || box_min.x > omax.x
                                    || box_max.y < omin.y
                                    || box_min.y > omax.y)
                            {
                                continue;
                            }
                            if !self.can_bodies_collide(body.handle, other_h) {
                                continue;
                            }
                            let Some(mut other_body) = self.body(other_h).cloned() else {
                                continue;
                            };
                            let mut resolved_other = false;
                            for &other_hc in &other_body.colliders.clone() {
                                let Some(other_col) = self.collider(other_hc).cloned() else {
                                    continue;
                                };
                                if other_col.role != ColliderRole::Solid {
                                    continue;
                                }
                                if shapes_intersect(
                                    &col.shape,
                                    next_y,
                                    &other_col.shape,
                                    other_body.position,
                                ) {
                                    let dir_y = (next_y.y - current.y).signum();
                                    if self.bodies_push {
                                        if body.stops_flush || body.continuous_collision {
                                            let t = reach(
                                                &col.shape,
                                                next_y,
                                                start_y,
                                                &other_col.shape,
                                                other_body.position,
                                            );
                                            next_y.y = current.y + (next_y.y - current.y) * t;
                                        } else {
                                            next_y.y = current.y;
                                        }
                                        if !resolved_other {
                                            shove_pair(&mut body, &mut other_body, false);
                                            if let Some(slot) = self.body_mut(other_h) {
                                                *slot = other_body.clone();
                                            }
                                            resolved_other = true;
                                        }
                                    } else {
                                        next_y.y = current.y;
                                        if !bounced_y {
                                            body.velocity.y =
                                                -body.velocity.y * body.material.restitution;
                                            bounced_y = true;
                                        }
                                        if !resolved_other {
                                            other_body.velocity.y = -body.velocity.y;
                                            if let Some(slot) = self.body_mut(other_h) {
                                                *slot = other_body.clone();
                                            }
                                            resolved_other = true;
                                        }
                                    }
                                    if local.is_some() {
                                        box_min = next_y + lmin;
                                        box_max = next_y + lmax;
                                    }
                                    self.mark_contact_pair(
                                        body.handle,
                                        other_h,
                                        col.handle,
                                        other_hc,
                                        next_y,
                                        Vec2::new(0.0, -dir_y),
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }

                next_pos_y = next_y;
            }

            // sensor triggers (step 5)
            let trigger_start = body.position;
            for &col_h in &body.colliders.clone() {
                let Some(col) = self.collider(col_h).cloned() else {
                    continue;
                };
                if col.role != ColliderRole::Sensor {
                    continue;
                }
                let local = col.shape.local_bounds();
                if let Some((lmin, lmax)) = local {
                    let qmin = trigger_start.min(next_pos_y) + lmin;
                    let qmax = trigger_start.max(next_pos_y) + lmax;
                    for entry in self.static_grid.query(qmin, qmax) {
                        if !self.can_bodies_collide(body.handle, entry.body) {
                            continue;
                        }
                        let Some(other_col) = self.collider(entry.collider).cloned() else {
                            continue;
                        };
                        if other_col.one_way
                            && !self.lands_on_static(&body, &col.shape, entry, next_pos_y, true)
                        {
                            continue;
                        }
                        if shapes_intersect(
                            &col.shape,
                            next_pos_y,
                            &other_col.shape,
                            entry.body_pos,
                        ) {
                            self.mark_contact_pair(
                                body.handle,
                                entry.body,
                                col.handle,
                                entry.collider,
                                next_pos_y,
                                Vec2::ZERO,
                                true,
                            );
                        }
                    }
                }
                // kinematic/dynamic triggers
                for &kin_h in &self.kinematic_body_ids.clone() {
                    if !self.can_bodies_collide(body.handle, kin_h) {
                        continue;
                    }
                    let Some(kin_body) = self.body(kin_h).cloned() else {
                        continue;
                    };
                    for &other_h in &kin_body.colliders {
                        let Some(other_col) = self.collider(other_h).cloned() else {
                            continue;
                        };
                        if other_col.role != ColliderRole::Solid {
                            continue;
                        }
                        if other_col.one_way
                            && !lands_on_shape(
                                &body,
                                &col.shape,
                                &other_col.shape,
                                kin_body.position,
                                next_pos_y,
                                true,
                            )
                        {
                            continue;
                        }
                        if shapes_intersect(
                            &col.shape,
                            next_pos_y,
                            &other_col.shape,
                            kin_body.position,
                        ) {
                            self.mark_contact_pair(
                                body.handle,
                                kin_h,
                                col.handle,
                                other_h,
                                next_pos_y,
                                Vec2::ZERO,
                                true,
                            );
                        }
                    }
                }
                if dyn_ids.len() > 1 {
                    let (lmin, lmax) = local.unwrap_or((Vec2::ZERO, Vec2::ZERO));
                    let box_min_k = next_pos_y + lmin;
                    let box_max_k = next_pos_y + lmax;
                    for other_index in 0..dyn_ids.len() {
                        if other_index == body_index {
                            continue;
                        }
                        let (other_h, omin, omax, has_bounds) = dyn_bounds[other_index];
                        if local.is_some()
                            && (!has_bounds
                                || box_max_k.x < omin.x
                                || box_min_k.x > omax.x
                                || box_max_k.y < omin.y
                                || box_min_k.y > omax.y)
                        {
                            continue;
                        }
                        if !self.can_bodies_collide(body.handle, other_h) {
                            continue;
                        }
                        let Some(other_body) = self.body(other_h).cloned() else {
                            continue;
                        };
                        for &other_hc in &other_body.colliders {
                            let Some(other_col) = self.collider(other_hc).cloned() else {
                                continue;
                            };
                            if other_col.role != ColliderRole::Solid {
                                continue;
                            }
                            if other_col.one_way
                                && !lands_on_shape(
                                    &body,
                                    &col.shape,
                                    &other_col.shape,
                                    other_body.position,
                                    next_pos_y,
                                    true,
                                )
                            {
                                continue;
                            }
                            if shapes_intersect(
                                &col.shape,
                                next_pos_y,
                                &other_col.shape,
                                other_body.position,
                            ) {
                                self.mark_contact_pair(
                                    body.handle,
                                    other_h,
                                    col.handle,
                                    other_hc,
                                    next_pos_y,
                                    Vec2::ZERO,
                                    true,
                                );
                            }
                        }
                    }
                }
            }

            body.position = next_pos_y;
            // write body back
            if let Some(slot) = self.body_mut(body_handle) {
                *slot = body;
            }
            // update dyn_bounds for this body so later bodies see it moved
            if let Some(entry) = dyn_bounds.get_mut(body_index) {
                let mut min = Vec2::splat(f32::MAX);
                let mut max = Vec2::splat(f32::MIN);
                let mut has = false;
                if let Some(body) = self.body(body_handle) {
                    let pos = body.position;
                    for &c in &body.colliders {
                        let Some(col) = self.collider(c) else {
                            continue;
                        };
                        if col.role != ColliderRole::Solid {
                            continue;
                        }
                        let Some((lmin, lmax)) = col.shape.local_bounds() else {
                            continue;
                        };
                        min = min.min(pos + lmin);
                        max = max.max(pos + lmax);
                        has = true;
                    }
                }
                entry.1 = min;
                entry.2 = max;
                entry.3 = has;
            }
        }

        // 5b. solve joints
        self.solve_joints(dt);

        // 5c. dispatch lifecycle
        self.dispatch_contact_events();

        // 6. particles
        self.step_particles(dt);
    }
}

impl PhysicsWorld {
    fn mark_contact_pair(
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
        // mark touching/active contacts
        if let Some(c) = self.collider_mut(col_a) {
            c.is_touching = true;
            if !c.active_contacts.contains(&col_b) {
                c.active_contacts.push(col_b);
            }
        }
        if let Some(c) = self.collider_mut(col_b) {
            c.is_touching = true;
            if !c.active_contacts.contains(&col_a) {
                c.active_contacts.push(col_a);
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

    /// Fraction of `push` (0 to 1) a dynamic body can move before it would overlap solid
    /// scenery it collides with. A body already overlapping scenery does not move at all.
    fn free_push_fraction(&self, handle: BodyHandle, body: &PhysicsBody, push: Vec2) -> f32 {
        if self.static_grid.entries.is_empty() {
            return 1.0;
        }
        if self.body_blocked_by_static(handle, body, body.position) {
            return 0.0;
        }
        if !self.body_blocked_by_static(handle, body, body.position + push) {
            // The sweep is sampled so a thin wall in between is not stepped over.
            let steps = sweep_steps(push, sweep_min_extent(self, body));
            let mut blocked_at: Option<i32> = None;
            for i in 1..steps {
                let f = i as f32 / steps as f32;
                if self.body_blocked_by_static(handle, body, body.position + push * f) {
                    blocked_at = Some(i);
                    break;
                }
            }
            let Some(i) = blocked_at else {
                return 1.0;
            };
            return self.bisect_free(
                handle,
                body,
                push,
                (i - 1) as f32 / steps as f32,
                i as f32 / steps as f32,
            );
        }
        self.bisect_free(handle, body, push, 0.0, 1.0)
    }

    fn bisect_free(
        &self,
        handle: BodyHandle,
        body: &PhysicsBody,
        push: Vec2,
        mut free: f32,
        mut blocked: f32,
    ) -> f32 {
        for _ in 0..8 {
            let middle = (free + blocked) * 0.5;
            if self.body_blocked_by_static(handle, body, body.position + push * middle) {
                blocked = middle;
            } else {
                free = middle;
            }
        }
        free
    }

    /// True when a solid collider of `body` placed at `at` overlaps a solid, non-one-way static
    /// collider the body collides with. Uses the static grid, so call it after the grid is built.
    fn body_blocked_by_static(&self, handle: BodyHandle, body: &PhysicsBody, at: Vec2) -> bool {
        for &dc in &body.colliders {
            let Some(dcol) = self.collider(dc) else {
                continue;
            };
            if dcol.role != ColliderRole::Solid {
                continue;
            }
            let Some((lmin, lmax)) = dcol.shape.local_bounds() else {
                continue;
            };
            for entry in self.static_grid.query(at + lmin, at + lmax) {
                if !self.can_bodies_collide(handle, entry.body) {
                    continue;
                }
                let Some(other) = self.collider(entry.collider) else {
                    continue;
                };
                if !other.one_way && shapes_intersect(&dcol.shape, at, &other.shape, entry.body_pos)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Direction a resting body is pulled, which is where a platform it rides must be. It is the
    /// world gravity scaled by the body's own gravity scale. With no gravity at all, a body can
    /// only rest on what is below it, which keeps the C# behaviour.
    fn rest_direction(&self, body: &PhysicsBody) -> Vec2 {
        let pull = (self.gravity * body.gravity_scale).normalize_or_zero();
        if pull == Vec2::ZERO { -Vec2::Y } else { pull }
    }

    fn is_standing_on(&self, dynamic: BodyHandle, platform: BodyHandle) -> bool {
        let Some(dyn_body) = self.body(dynamic) else {
            return false;
        };
        let Some(plat_body) = self.body(platform) else {
            return false;
        };
        let probe_pos = dyn_body.position + self.rest_direction(dyn_body) * 1.5;
        // A body passing through or rising off a one-way platform is not riding it, the same
        // rule landing on one follows.
        let leaving_one_way = dyn_body.passes_one_way || dyn_body.velocity.y > 0.0;
        for &dc in &dyn_body.colliders {
            let Some(dcol) = self.collider(dc) else {
                continue;
            };
            if dcol.role != ColliderRole::Solid {
                continue;
            }
            for &pc in &plat_body.colliders {
                let Some(pcol) = self.collider(pc) else {
                    continue;
                };
                if pcol.role != ColliderRole::Solid || (pcol.one_way && leaving_one_way) {
                    continue;
                }
                if !shapes_intersect(
                    &dcol.shape,
                    dyn_body.position,
                    &pcol.shape,
                    plat_body.position,
                ) && shapes_intersect(&dcol.shape, probe_pos, &pcol.shape, plat_body.position)
                {
                    return true;
                }
            }
        }
        false
    }

    fn lands_on_static(
        &self,
        body: &PhysicsBody,
        shape: &ColliderShape,
        entry: StaticEntry,
        at: Vec2,
        trigger: bool,
    ) -> bool {
        let Some(other) = self.collider(entry.collider) else {
            return false;
        };
        lands_on_shape(body, shape, &other.shape, entry.body_pos, at, trigger)
    }

    fn solve_joints(&mut self, dt: f32) {
        // collect handles to avoid borrow issues
        let handles: Vec<JointHandle> = self
            .joints
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                s.value.as_ref().map(|_| JointHandle {
                    index: i as u32,
                    generation: s.generation,
                })
            })
            .collect();
        for h in handles {
            let Some(joint) = self.joints.get(h.index as usize).and_then(|s| {
                (s.generation == h.generation)
                    .then_some(s.value.clone())
                    .flatten()
            }) else {
                continue;
            };
            // A joint rests while a body it holds is switched off
            let (a, b) = joint.bodies();
            if !self.body(a).is_some_and(|b| b.enabled)
                || b.is_some_and(|b| !self.body(b).is_some_and(|b| b.enabled))
            {
                continue;
            }
            joint.solve(self, dt);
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
        let mut shapes = Vec::with_capacity(self.static_grid.entries.len());
        for e in &self.static_grid.entries {
            if let Some(c) = self.collider(e.collider) {
                shapes.push((c.shape.clone(), e.body_pos));
            }
        }
        // Include dedicated static Particle-role colliders alongside Solid terrain.
        for &bh in &self.static_body_ids {
            let Some(body) = self.body(bh) else {
                continue;
            };
            if !body.enabled {
                continue;
            }
            for &ch in &body.colliders {
                if let Some(col) = self.collider(ch)
                    && col.role == ColliderRole::Particle
                {
                    shapes.push((col.shape.clone(), body.position));
                }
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

    pub fn raycast(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
        include_triggers: bool,
        ignore: Option<BodyHandle>,
    ) -> Option<RaycastHit2D> {
        if max_distance <= 0.0 || direction.length_squared() <= 1e-10 {
            return None;
        }
        let dir = direction.normalize();
        let mut best: Option<RaycastHit2D> = None;
        let mut best_dist = max_distance;
        self.raycast_list(
            &self.static_body_ids,
            origin,
            dir,
            layer_mask,
            include_triggers,
            ignore,
            &mut best_dist,
            &mut best,
            max_distance,
        );
        self.raycast_list(
            &self.kinematic_body_ids,
            origin,
            dir,
            layer_mask,
            include_triggers,
            ignore,
            &mut best_dist,
            &mut best,
            max_distance,
        );
        self.raycast_list(
            &self.dynamic_body_ids,
            origin,
            dir,
            layer_mask,
            include_triggers,
            ignore,
            &mut best_dist,
            &mut best,
            max_distance,
        );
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
        if max_distance <= 0.0 || direction.length_squared() <= 1e-10 {
            return results;
        }
        let dir = direction.normalize();
        self.collect_raycast_list(
            &self.static_body_ids,
            origin,
            dir,
            max_distance,
            layer_mask,
            include_triggers,
            ignore,
            &mut results,
        );
        self.collect_raycast_list(
            &self.kinematic_body_ids,
            origin,
            dir,
            max_distance,
            layer_mask,
            include_triggers,
            ignore,
            &mut results,
        );
        self.collect_raycast_list(
            &self.dynamic_body_ids,
            origin,
            dir,
            max_distance,
            layer_mask,
            include_triggers,
            ignore,
            &mut results,
        );
        results.sort_by(|a, b| {
            a.distance
                .partial_cmp(&b.distance)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results
    }

    fn raycast_list(
        &self,
        ids: &[BodyHandle],
        origin: Vec2,
        dir: Vec2,
        layer_mask: u32,
        include_triggers: bool,
        ignore: Option<BodyHandle>,
        best_dist: &mut f32,
        best: &mut Option<RaycastHit2D>,
        max_distance: f32,
    ) {
        for &bh in ids {
            if Some(bh) == ignore {
                continue;
            }
            let Some(body) = self.body(bh) else {
                continue;
            };
            if !body.enabled || (body.filter.layer & layer_mask) == 0 {
                continue;
            }
            for &ch in &body.colliders {
                let Some(col) = self.collider(ch) else {
                    continue;
                };
                let is_trigger = col.role == ColliderRole::Sensor;
                if is_trigger && !include_triggers {
                    continue;
                }
                if col.role == ColliderRole::Particle {
                    continue;
                }
                if let Some((dist, normal)) =
                    raycast_shape(&col.shape, body.position, origin, dir, *best_dist)
                {
                    *best_dist = dist;
                    *best = Some(RaycastHit2D {
                        body: bh,
                        collider: ch,
                        point: origin + dir * dist,
                        normal,
                        distance: dist,
                        fraction: if max_distance > 0.0 {
                            dist / max_distance
                        } else {
                            0.0
                        },
                    });
                }
            }
        }
    }

    fn collect_raycast_list(
        &self,
        ids: &[BodyHandle],
        origin: Vec2,
        dir: Vec2,
        max_distance: f32,
        layer_mask: u32,
        include_triggers: bool,
        ignore: Option<BodyHandle>,
        out: &mut Vec<RaycastHit2D>,
    ) {
        for &bh in ids {
            if Some(bh) == ignore {
                continue;
            }
            let Some(body) = self.body(bh) else {
                continue;
            };
            if !body.enabled || (body.filter.layer & layer_mask) == 0 {
                continue;
            }
            for &ch in &body.colliders {
                let Some(col) = self.collider(ch) else {
                    continue;
                };
                let is_trigger = col.role == ColliderRole::Sensor;
                if is_trigger && !include_triggers {
                    continue;
                }
                if col.role == ColliderRole::Particle {
                    continue;
                }
                if let Some((dist, normal)) =
                    raycast_shape(&col.shape, body.position, origin, dir, max_distance)
                {
                    out.push(RaycastHit2D {
                        body: bh,
                        collider: ch,
                        point: origin + dir * dist,
                        normal,
                        distance: dist,
                        fraction: dist / max_distance,
                    });
                }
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
        self.collect_overlaps(
            &self.static_body_ids,
            probe,
            probe_pos,
            layer_mask,
            include_triggers,
            &mut out,
        );
        self.collect_overlaps(
            &self.kinematic_body_ids,
            probe,
            probe_pos,
            layer_mask,
            include_triggers,
            &mut out,
        );
        self.collect_overlaps(
            &self.dynamic_body_ids,
            probe,
            probe_pos,
            layer_mask,
            include_triggers,
            &mut out,
        );
        out
    }

    fn collect_overlaps(
        &self,
        ids: &[BodyHandle],
        probe: &ColliderShape,
        probe_pos: Vec2,
        layer_mask: u32,
        include_triggers: bool,
        out: &mut Vec<BodyHandle>,
    ) {
        for &bh in ids {
            let Some(body) = self.body(bh) else {
                continue;
            };
            if !body.enabled || (body.filter.layer & layer_mask) == 0 {
                continue;
            }
            let mut matched = false;
            for &ch in &body.colliders {
                let Some(col) = self.collider(ch) else {
                    continue;
                };
                if col.role == ColliderRole::Particle {
                    continue;
                }
                if col.role == ColliderRole::Sensor && !include_triggers {
                    continue;
                }
                if shapes_intersect(probe, probe_pos, &col.shape, body.position) {
                    matched = true;
                    break;
                }
            }
            if matched {
                out.push(bh);
            }
        }
    }

    /// Whether `shape` placed at `position` sticks into the map: any solid collider of a static
    /// body that is not a one-way platform (a platform is passed through, so a body inside one is
    /// not stuck in anything). C# `PhysicsWorld.OverlapsStatic`. Triggers are not the map and
    /// never count. Answers from the world as it is now, also for statics added since the last
    /// step.
    pub fn overlaps_static(&self, shape: &ColliderShape, position: Vec2) -> bool {
        let Some((lmin, lmax)) = shape.local_bounds() else {
            return false;
        };
        let (qmin, qmax) = (position + lmin, position + lmax);
        let candidates: Vec<StaticEntry> = if self.static_dirty {
            StaticGrid::build_entries(self)
                .into_iter()
                .filter(|e| e.min.cmple(qmax).all() && e.max.cmpge(qmin).all())
                .collect()
        } else {
            self.static_grid.query(qmin, qmax)
        };
        candidates.into_iter().any(|entry| {
            self.collider(entry.collider).is_some_and(|other| {
                !other.one_way && shapes_intersect(shape, position, &other.shape, entry.body_pos)
            })
        })
    }

    /// [`overlaps_static`](Self::overlaps_static) without the grid: every solid, not one way,
    /// collider of every enabled static body is tried. It is the answer the grid has to give,
    /// for the workloads that pair the two.
    #[cfg(test)]
    pub(crate) fn overlaps_static_linear(&self, shape: &ColliderShape, position: Vec2) -> bool {
        self.static_body_ids.iter().any(|&handle| {
            let Some(body) = self.body(handle).filter(|b| b.enabled) else {
                return false;
            };
            body.colliders.iter().any(|&c| {
                self.collider(c).is_some_and(|other| {
                    other.role == ColliderRole::Solid
                        && !other.one_way
                        && shapes_intersect(shape, position, &other.shape, body.position)
                })
            })
        })
    }

    pub fn contacts(&self) -> Vec<Contact2D> {
        self.prev_contacts.iter().map(|(_, c)| *c).collect()
    }
}

const ONE_WAY_TOLERANCE: f32 = 1.0;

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

fn lands_on_shape(
    body: &PhysicsBody,
    shape: &ColliderShape,
    other_shape: &ColliderShape,
    other_pos: Vec2,
    at: Vec2,
    trigger: bool,
) -> bool {
    if body.passes_one_way || body.velocity.y > 0.0 {
        return false;
    }
    let Some((lmin, lmax)) = shape.local_bounds() else {
        return false;
    };
    let edge = at.y + if trigger { lmax.y } else { lmin.y };
    let Some((_omin, omax)) = other_shape.local_bounds() else {
        return false;
    };
    let platform_top = other_pos.y + omax.y;
    edge >= platform_top - ONE_WAY_TOLERANCE
}

fn bounce(speed: f32, restitution: f32, dt: f32, gravity_len: f32) -> f32 {
    let bounced = -speed * restitution;
    if bounced.abs() <= gravity_len * dt * 2.0 {
        0.0
    } else {
        bounced
    }
}

fn apply_contact_friction(
    body: &mut PhysicsBody,
    other_friction: f32,
    vertical_contact: bool,
    dt: f32,
) {
    let mu = if body.material.friction > 0.0 && other_friction > 0.0 {
        (body.material.friction * other_friction).sqrt()
    } else {
        body.material.friction.max(other_friction)
    };
    if mu <= 0.0 {
        return;
    }
    let damp = (1.0 - mu * 10.0 * dt).max(0.0);
    if vertical_contact {
        body.velocity.x *= damp;
    } else {
        body.velocity.y *= damp;
    }
}

fn shove_pair(body: &mut PhysicsBody, other: &mut PhysicsBody, sideways: bool) {
    let (mine, theirs) = if sideways {
        (body.velocity.x, other.velocity.x)
    } else {
        (body.velocity.y, other.velocity.y)
    };
    let bounce = body.material.restitution.min(other.material.restitution);
    let (after, theirs_after) = if other.mass <= 0.0 {
        (theirs - (mine - theirs) * bounce, theirs)
    } else if body.mass <= 0.0 {
        (mine, mine + (mine - theirs) * bounce)
    } else {
        let both = body.mass + other.mass;
        let together = (body.mass * mine + other.mass * theirs) / both;
        (
            together - other.mass * bounce * (mine - theirs) / both,
            together + body.mass * bounce * (mine - theirs) / both,
        )
    };
    if sideways {
        body.velocity.x = after;
        other.velocity.x = theirs_after;
    } else {
        body.velocity.y = after;
        other.velocity.y = theirs_after;
    }
}

fn compute_ccd_substeps(body: &PhysicsBody, world: &PhysicsWorld, dt: f32) -> i32 {
    if !body.continuous_collision {
        return 1;
    }
    let mut min_extent = f32::MAX;
    let mut found = false;
    for &ch in &body.colliders {
        let Some(col) = world.collider(ch) else {
            continue;
        };
        if col.role != ColliderRole::Solid {
            continue;
        }
        let Some((lmin, lmax)) = col.shape.local_bounds() else {
            continue;
        };
        let sz = lmax - lmin;
        min_extent = min_extent.min(sz.x.min(sz.y));
        found = true;
    }
    if !found || min_extent <= 0.01 {
        return 1;
    }
    let travel = body.velocity.length() * dt;
    let steps = (travel / (min_extent * 0.5)).ceil() as i32;
    steps.clamp(1, 8)
}

/// Samples between a start and the end of a move so that none is longer than half the smallest
/// extent involved, with a cap.
fn sweep_steps(delta: Vec2, min_extent: f32) -> i32 {
    if min_extent <= 0.01 {
        return 1;
    }
    ((delta.length() / (min_extent * 0.5)).ceil() as i32).clamp(1, SWEEP_MAX_STEPS)
}

const SWEEP_MAX_STEPS: i32 = 16;

fn sweep_min_extent(world: &PhysicsWorld, body: &PhysicsBody) -> f32 {
    let mut min_extent = f32::MAX;
    for &ch in &body.colliders {
        let Some(col) = world.collider(ch) else {
            continue;
        };
        if col.role != ColliderRole::Solid {
            continue;
        }
        if let Some((lmin, lmax)) = col.shape.local_bounds() {
            let size = lmax - lmin;
            min_extent = min_extent.min(size.x.min(size.y));
        }
    }
    if min_extent == f32::MAX {
        0.0
    } else {
        min_extent
    }
}

/// Where along a platform move `from` to `from + delta` the platform shape first touches the
/// other shape, as a fraction of the move. `None` when they never touch, or are already inside
/// each other at the start. A platform that starts flush against the shape and moves into it
/// gives 0. The move is sampled so a platform faster than the other shape is wide cannot pass
/// through it between two samples, then the last gap is bisected.
fn first_sweep_contact(
    mover: &ColliderShape,
    from: Vec2,
    delta: Vec2,
    other: &ColliderShape,
    other_pos: Vec2,
) -> Option<f32> {
    let extent = |s: &ColliderShape| {
        s.local_bounds().map_or(0.0, |(min, max)| {
            let size = max - min;
            size.x.min(size.y)
        })
    };
    let steps = sweep_steps(delta, extent(mover).min(extent(other)));
    if shapes_intersect(mover, from, other, other_pos) {
        // Two rectangles that only touch do not intersect, but a circle and most mixed pairs
        // count touching as intersecting, so a body left flush against the platform needs a
        // second look. If one sample back the platform is clear, the contact is the front of the
        // platform and it moves into the body. Otherwise the platform is already inside the body
        // (or moving away from it) and is not a push.
        let back = from - delta / steps as f32;
        if shapes_intersect(mover, back, other, other_pos) {
            return None;
        }
        return Some(0.0);
    }
    for i in 1..=steps {
        let f = i as f32 / steps as f32;
        if shapes_intersect(mover, from + delta * f, other, other_pos) {
            let mut free = (i - 1) as f32 / steps as f32;
            let mut blocked = f;
            for _ in 0..8 {
                let middle = (free + blocked) * 0.5;
                if shapes_intersect(mover, from + delta * middle, other, other_pos) {
                    blocked = middle;
                } else {
                    free = middle;
                }
            }
            return Some(free);
        }
    }
    None
}

fn reach(a: &ColliderShape, to: Vec2, from: Vec2, b: &ColliderShape, b_pos: Vec2) -> f32 {
    let mut free = 0.0f32;
    let mut blocked = 1.0f32;
    for _ in 0..6 {
        let middle = (free + blocked) * 0.5;
        let p = from.lerp(to, middle);
        if shapes_intersect(a, p, b, b_pos) {
            blocked = middle;
        } else {
            free = middle;
        }
    }
    free
}

fn shapes_intersect(a: &ColliderShape, a_pos: Vec2, b: &ColliderShape, b_pos: Vec2) -> bool {
    // conservative AABB reject
    if let (Some((amin, amax)), Some((bmin, bmax))) = (a.local_bounds(), b.local_bounds()) {
        let a0 = a_pos + amin;
        let a1 = a_pos + amax;
        let b0 = b_pos + bmin;
        let b1 = b_pos + bmax;
        if a1.x < b0.x || a0.x > b1.x || a1.y < b0.y || a0.y > b1.y {
            return false;
        }
    }
    match (a, b) {
        (
            ColliderShape::Rectangle { min, max },
            ColliderShape::Rectangle {
                min: bmin,
                max: bmax,
            },
        ) => {
            let (al, ar, at, ab) = (
                a_pos.x + min.x,
                a_pos.x + max.x,
                a_pos.y + min.y,
                a_pos.y + max.y,
            );
            let (bl, br, bt, bb) = (
                b_pos.x + bmin.x,
                b_pos.x + bmax.x,
                b_pos.y + bmin.y,
                b_pos.y + bmax.y,
            );
            al < br && ar > bl && at < bb && ab > bt
        }
        (
            ColliderShape::Circle { center, radius },
            ColliderShape::Circle {
                center: cb,
                radius: rb,
            },
        ) => {
            let r = radius + rb;
            (a_pos + *center).distance_squared(b_pos + *cb) <= r * r
        }
        (ColliderShape::Circle { .. }, ColliderShape::Rectangle { .. }) => {
            circle_rect(a, a_pos, b, b_pos)
        }
        (ColliderShape::Rectangle { .. }, ColliderShape::Circle { .. }) => {
            circle_rect(b, b_pos, a, a_pos)
        }
        (ColliderShape::Polygon { .. }, ColliderShape::Polygon { .. }) => {
            polygon_polygon(a, a_pos, b, b_pos)
        }
        (ColliderShape::Polygon { .. }, ColliderShape::Rectangle { .. }) => {
            polygon_rect(a, a_pos, b, b_pos)
        }
        (ColliderShape::Rectangle { .. }, ColliderShape::Polygon { .. }) => {
            polygon_rect(b, b_pos, a, a_pos)
        }
        (ColliderShape::Polygon { .. }, ColliderShape::Circle { .. }) => {
            polygon_circle(a, a_pos, b, b_pos)
        }
        (ColliderShape::Circle { .. }, ColliderShape::Polygon { .. }) => {
            polygon_circle(b, b_pos, a, a_pos)
        }
        (ColliderShape::Capsule { .. }, ColliderShape::Capsule { .. }) => {
            capsule_capsule(a, a_pos, b, b_pos)
        }
        (ColliderShape::Capsule { .. }, ColliderShape::Circle { .. }) => {
            capsule_circle(a, a_pos, b, b_pos)
        }
        (ColliderShape::Circle { .. }, ColliderShape::Capsule { .. }) => {
            capsule_circle(b, b_pos, a, a_pos)
        }
        (ColliderShape::Capsule { .. }, ColliderShape::Rectangle { .. }) => {
            capsule_rect(a, a_pos, b, b_pos)
        }
        (ColliderShape::Rectangle { .. }, ColliderShape::Capsule { .. }) => {
            capsule_rect(b, b_pos, a, a_pos)
        }
        (ColliderShape::Capsule { .. }, ColliderShape::Polygon { .. }) => {
            capsule_polygon(a, a_pos, b, b_pos)
        }
        (ColliderShape::Polygon { .. }, ColliderShape::Capsule { .. }) => {
            capsule_polygon(b, b_pos, a, a_pos)
        }
        (ColliderShape::Edge { .. }, ColliderShape::Circle { .. }) => {
            edge_circle(a, a_pos, b, b_pos)
        }
        (ColliderShape::Circle { .. }, ColliderShape::Edge { .. }) => {
            edge_circle(b, b_pos, a, a_pos)
        }
        (ColliderShape::Edge { .. }, ColliderShape::Rectangle { .. }) => {
            edge_rect(a, a_pos, b, b_pos)
        }
        (ColliderShape::Rectangle { .. }, ColliderShape::Edge { .. }) => {
            edge_rect(b, b_pos, a, a_pos)
        }
        (ColliderShape::Edge { .. }, ColliderShape::Capsule { .. }) => {
            edge_capsule(a, a_pos, b, b_pos)
        }
        (ColliderShape::Capsule { .. }, ColliderShape::Edge { .. }) => {
            edge_capsule(b, b_pos, a, a_pos)
        }
        (ColliderShape::Edge { .. }, ColliderShape::Polygon { .. }) => {
            edge_polygon(a, a_pos, b, b_pos)
        }
        (ColliderShape::Polygon { .. }, ColliderShape::Edge { .. }) => {
            edge_polygon(b, b_pos, a, a_pos)
        }
        (ColliderShape::Edge { .. }, ColliderShape::Edge { .. }) => edge_edge(a, a_pos, b, b_pos),
        // Outline is particle-only; no solid/solid intersection in C#.
        _ => false,
    }
}

fn circle_rect(
    circle: &ColliderShape,
    circle_pos: Vec2,
    rect: &ColliderShape,
    rect_pos: Vec2,
) -> bool {
    let ColliderShape::Circle { center, radius } = *circle else {
        return false;
    };
    let ColliderShape::Rectangle { min, max } = *rect else {
        return false;
    };
    let c = circle_pos + center;
    let closest = Vec2::new(
        c.x.clamp(rect_pos.x + min.x, rect_pos.x + max.x),
        c.y.clamp(rect_pos.y + min.y, rect_pos.y + max.y),
    );
    c.distance_squared(closest) <= radius * radius
}

fn project_polygon(verts: &[Vec2], offset: Vec2, axis: Vec2) -> (f32, f32) {
    let mut min = (verts[0] + offset).dot(axis);
    let mut max = min;
    for v in &verts[1..] {
        let d = (*v + offset).dot(axis);
        if d < min {
            min = d;
        }
        if d > max {
            max = d;
        }
    }
    (min, max)
}

fn polygon_polygon(a: &ColliderShape, a_pos: Vec2, b: &ColliderShape, b_pos: Vec2) -> bool {
    let ColliderShape::Polygon {
        vertices: va,
        normals: na,
        ..
    } = a
    else {
        return false;
    };
    let ColliderShape::Polygon {
        vertices: vb,
        normals: nb,
        ..
    } = b
    else {
        return false;
    };
    for &axis in na {
        let (min_a, max_a) = project_polygon(va, a_pos, axis);
        let (min_b, max_b) = project_polygon(vb, b_pos, axis);
        if max_a <= min_b || max_b <= min_a {
            return false;
        }
    }
    for &axis in nb {
        let (min_a, max_a) = project_polygon(va, a_pos, axis);
        let (min_b, max_b) = project_polygon(vb, b_pos, axis);
        if max_a <= min_b || max_b <= min_a {
            return false;
        }
    }
    true
}

fn polygon_rect(
    poly: &ColliderShape,
    poly_pos: Vec2,
    rect: &ColliderShape,
    rect_pos: Vec2,
) -> bool {
    let ColliderShape::Polygon {
        vertices, normals, ..
    } = poly
    else {
        return false;
    };
    let ColliderShape::Rectangle { min, max } = *rect else {
        return false;
    };
    let rect_verts = [
        rect_pos + min,
        Vec2::new(rect_pos.x + max.x, rect_pos.y + min.y),
        rect_pos + max,
        Vec2::new(rect_pos.x + min.x, rect_pos.y + max.y),
    ];
    for &axis in normals {
        let (min_a, max_a) = project_polygon(vertices, poly_pos, axis);
        let (min_b, max_b) = project_polygon(&rect_verts, Vec2::ZERO, axis);
        if max_a <= min_b || max_b <= min_a {
            return false;
        }
    }
    // rect axes (axis aligned) - SAT needs them too; but AABB reject handled some; still need for correctness.
    let axes = [Vec2::X, Vec2::Y];
    for axis in axes {
        let (min_a, max_a) = project_polygon(vertices, poly_pos, axis);
        let (min_b, max_b) = project_polygon(&rect_verts, Vec2::ZERO, axis);
        if max_a <= min_b || max_b <= min_a {
            return false;
        }
    }
    true
}

fn point_in_polygon(point: Vec2, verts: &[Vec2], normals: &[Vec2], offset: Vec2) -> bool {
    let local = point - offset;
    for i in 0..verts.len() {
        if (local - verts[i]).dot(normals[i]) > 1e-5 {
            return false;
        }
    }
    true
}

fn segment_distance_sq(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq <= 1e-8 {
        return p.distance_squared(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let closest = a + ab * t;
    p.distance_squared(closest)
}

fn polygon_circle(
    poly: &ColliderShape,
    poly_pos: Vec2,
    circle: &ColliderShape,
    circle_pos: Vec2,
) -> bool {
    let ColliderShape::Polygon {
        vertices, normals, ..
    } = poly
    else {
        return false;
    };
    let ColliderShape::Circle { center, radius } = *circle else {
        return false;
    };
    let c = circle_pos + center;
    if point_in_polygon(c, vertices, normals, poly_pos) {
        return true;
    }
    let r2 = radius * radius;
    for i in 0..vertices.len() {
        let a = vertices[i] + poly_pos;
        let b = vertices[(i + 1) % vertices.len()] + poly_pos;
        if segment_distance_sq(c, a, b) <= r2 {
            return true;
        }
    }
    false
}

fn segments_intersect(a1: Vec2, a2: Vec2, b1: Vec2, b2: Vec2) -> bool {
    fn cross(a: Vec2, b: Vec2) -> f32 {
        a.x * b.y - a.y * b.x
    }
    let d1 = cross(b2 - b1, a1 - b1);
    let d2 = cross(b2 - b1, a2 - b1);
    let d3 = cross(a2 - a1, b1 - a1);
    let d4 = cross(a2 - a1, b2 - a1);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn segment_to_segment_distance_sq(a1: Vec2, a2: Vec2, b1: Vec2, b2: Vec2) -> f32 {
    if segments_intersect(a1, a2, b1, b2) {
        return 0.0;
    }
    let mut d = segment_distance_sq(a1, b1, b2);
    d = d.min(segment_distance_sq(a2, b1, b2));
    d = d.min(segment_distance_sq(b1, a1, a2));
    d = d.min(segment_distance_sq(b2, a1, a2));
    d
}

fn capsule_capsule(a: &ColliderShape, a_pos: Vec2, b: &ColliderShape, b_pos: Vec2) -> bool {
    let ColliderShape::Capsule {
        a: a0,
        b: a1,
        radius: ra,
    } = *a
    else {
        return false;
    };
    let ColliderShape::Capsule {
        a: b0,
        b: b1,
        radius: rb,
    } = *b
    else {
        return false;
    };
    let r = ra + rb;
    segment_to_segment_distance_sq(a0 + a_pos, a1 + a_pos, b0 + b_pos, b1 + b_pos) <= r * r
}
fn capsule_circle(
    cap: &ColliderShape,
    cap_pos: Vec2,
    circle: &ColliderShape,
    circle_pos: Vec2,
) -> bool {
    let ColliderShape::Capsule { a, b, radius } = *cap else {
        return false;
    };
    let ColliderShape::Circle { center, radius: cr } = *circle else {
        return false;
    };
    let r = radius + cr;
    segment_distance_sq(circle_pos + center, a + cap_pos, b + cap_pos) <= r * r
}
fn capsule_rect(cap: &ColliderShape, cap_pos: Vec2, rect: &ColliderShape, rect_pos: Vec2) -> bool {
    let ColliderShape::Capsule { a, b, radius } = *cap else {
        return false;
    };
    let ColliderShape::Rectangle { min, max } = *rect else {
        return false;
    };
    let a = a + cap_pos;
    let b = b + cap_pos;
    let (minx, maxx, miny, maxy) = (
        rect_pos.x + min.x,
        rect_pos.x + max.x,
        rect_pos.y + min.y,
        rect_pos.y + max.y,
    );
    if (a.x >= minx && a.x <= maxx && a.y >= miny && a.y <= maxy)
        || (b.x >= minx && b.x <= maxx && b.y >= miny && b.y <= maxy)
    {
        return true;
    }
    let r2 = radius * radius;
    let c0 = Vec2::new(minx, miny);
    let c1 = Vec2::new(maxx, miny);
    let c2 = Vec2::new(maxx, maxy);
    let c3 = Vec2::new(minx, maxy);
    segment_to_segment_distance_sq(a, b, c0, c1) <= r2
        || segment_to_segment_distance_sq(a, b, c1, c2) <= r2
        || segment_to_segment_distance_sq(a, b, c2, c3) <= r2
        || segment_to_segment_distance_sq(a, b, c3, c0) <= r2
}
fn capsule_polygon(
    cap: &ColliderShape,
    cap_pos: Vec2,
    poly: &ColliderShape,
    poly_pos: Vec2,
) -> bool {
    let ColliderShape::Capsule { a, b, radius } = *cap else {
        return false;
    };
    let ColliderShape::Polygon {
        vertices, normals, ..
    } = poly
    else {
        return false;
    };
    let a = a + cap_pos;
    let b = b + cap_pos;
    if point_in_polygon(a, vertices, normals, poly_pos)
        || point_in_polygon(b, vertices, normals, poly_pos)
    {
        return true;
    }
    let r2 = radius * radius;
    for i in 0..vertices.len() {
        let v0 = vertices[i] + poly_pos;
        let v1 = vertices[(i + 1) % vertices.len()] + poly_pos;
        if segment_to_segment_distance_sq(a, b, v0, v1) <= r2 {
            return true;
        }
    }
    false
}
fn edge_segments<'a>(edge: &'a ColliderShape) -> Option<(&'a [Vec2], bool, f32)> {
    let ColliderShape::Edge {
        vertices,
        closed,
        half_thickness,
    } = edge
    else {
        return None;
    };
    Some((vertices.as_slice(), *closed, *half_thickness))
}
fn edge_circle(
    edge: &ColliderShape,
    edge_pos: Vec2,
    circle: &ColliderShape,
    circle_pos: Vec2,
) -> bool {
    let Some((verts, closed, half)) = edge_segments(edge) else {
        return false;
    };
    let ColliderShape::Circle { center, radius } = *circle else {
        return false;
    };
    let r = radius + half;
    let r2 = r * r;
    let c = circle_pos + center;
    let segs = if closed {
        verts.len()
    } else {
        verts.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = verts[i] + edge_pos;
        let b = verts[(i + 1) % verts.len()] + edge_pos;
        if segment_distance_sq(c, a, b) <= r2 {
            return true;
        }
    }
    false
}
fn edge_capsule(edge: &ColliderShape, edge_pos: Vec2, cap: &ColliderShape, cap_pos: Vec2) -> bool {
    let Some((verts, closed, half)) = edge_segments(edge) else {
        return false;
    };
    let ColliderShape::Capsule {
        a: ca,
        b: cb,
        radius,
    } = *cap
    else {
        return false;
    };
    let r = radius + half;
    let r2 = r * r;
    let ca = ca + cap_pos;
    let cb = cb + cap_pos;
    let segs = if closed {
        verts.len()
    } else {
        verts.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = verts[i] + edge_pos;
        let b = verts[(i + 1) % verts.len()] + edge_pos;
        if segment_to_segment_distance_sq(ca, cb, a, b) <= r2 {
            return true;
        }
    }
    false
}
fn edge_rect(edge: &ColliderShape, edge_pos: Vec2, rect: &ColliderShape, rect_pos: Vec2) -> bool {
    let Some((verts, closed, half)) = edge_segments(edge) else {
        return false;
    };
    let ColliderShape::Rectangle { min, max } = *rect else {
        return false;
    };
    let (minx, maxx, miny, maxy) = (
        rect_pos.x + min.x,
        rect_pos.x + max.x,
        rect_pos.y + min.y,
        rect_pos.y + max.y,
    );
    let c0 = Vec2::new(minx, miny);
    let c1 = Vec2::new(maxx, miny);
    let c2 = Vec2::new(maxx, maxy);
    let c3 = Vec2::new(minx, maxy);
    let t2 = half * half;
    let segs = if closed {
        verts.len()
    } else {
        verts.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = verts[i] + edge_pos;
        let b = verts[(i + 1) % verts.len()] + edge_pos;
        if (a.x >= minx && a.x <= maxx && a.y >= miny && a.y <= maxy)
            || (b.x >= minx && b.x <= maxx && b.y >= miny && b.y <= maxy)
        {
            return true;
        }
        if segment_to_segment_distance_sq(a, b, c0, c1) <= t2
            || segment_to_segment_distance_sq(a, b, c1, c2) <= t2
            || segment_to_segment_distance_sq(a, b, c2, c3) <= t2
            || segment_to_segment_distance_sq(a, b, c3, c0) <= t2
        {
            return true;
        }
    }
    false
}
fn edge_polygon(
    edge: &ColliderShape,
    edge_pos: Vec2,
    poly: &ColliderShape,
    poly_pos: Vec2,
) -> bool {
    let Some((verts, closed, half)) = edge_segments(edge) else {
        return false;
    };
    let ColliderShape::Polygon {
        vertices: pverts,
        normals,
        ..
    } = poly
    else {
        return false;
    };
    let t2 = half * half;
    let segs = if closed {
        verts.len()
    } else {
        verts.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = verts[i] + edge_pos;
        let b = verts[(i + 1) % verts.len()] + edge_pos;
        if point_in_polygon(a, pverts, normals, poly_pos)
            || point_in_polygon(b, pverts, normals, poly_pos)
        {
            return true;
        }
        for j in 0..pverts.len() {
            let v0 = pverts[j] + poly_pos;
            let v1 = pverts[(j + 1) % pverts.len()] + poly_pos;
            if segment_to_segment_distance_sq(a, b, v0, v1) <= t2 {
                return true;
            }
        }
    }
    false
}
fn edge_edge(a: &ColliderShape, a_pos: Vec2, b: &ColliderShape, b_pos: Vec2) -> bool {
    let Some((va, ca, ha)) = edge_segments(a) else {
        return false;
    };
    let Some((vb, cb, hb)) = edge_segments(b) else {
        return false;
    };
    let r2 = (ha + hb) * (ha + hb);
    let sa = if ca {
        va.len()
    } else {
        va.len().saturating_sub(1)
    };
    let sb = if cb {
        vb.len()
    } else {
        vb.len().saturating_sub(1)
    };
    for i in 0..sa {
        let a0 = va[i] + a_pos;
        let a1 = va[(i + 1) % va.len()] + a_pos;
        for j in 0..sb {
            let b0 = vb[j] + b_pos;
            let b1 = vb[(j + 1) % vb.len()] + b_pos;
            if segment_to_segment_distance_sq(a0, a1, b0, b1) <= r2 {
                return true;
            }
        }
    }
    false
}

pub(crate) fn raycast_shape(
    shape: &ColliderShape,
    body_pos: Vec2,
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
) -> Option<(f32, Vec2)> {
    match shape {
        ColliderShape::Rectangle { min, max } => {
            raycast_aabb(origin, dir, max_dist, body_pos + *min, body_pos + *max)
        }
        ColliderShape::Circle { center, radius } => {
            raycast_circle(origin, dir, max_dist, body_pos + *center, *radius)
        }
        ColliderShape::Polygon {
            vertices, normals, ..
        } => raycast_polygon(origin, dir, max_dist, vertices, normals, body_pos),
        ColliderShape::Capsule { a, b, radius } => {
            raycast_capsule(origin, dir, max_dist, *a + body_pos, *b + body_pos, *radius)
        }
        ColliderShape::Edge {
            vertices,
            closed,
            half_thickness,
        } => raycast_edge(
            origin,
            dir,
            max_dist,
            vertices,
            *closed,
            *half_thickness,
            body_pos,
        ),
        ColliderShape::Outline { points } => {
            raycast_outline(origin, dir, max_dist, points, body_pos)
        }
    }
}

fn raycast_aabb(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    min: Vec2,
    max: Vec2,
) -> Option<(f32, Vec2)> {
    let mut tmin = 0.0f32;
    let mut tmax = max_dist;
    let mut normal = Vec2::ZERO;

    if dir.x.abs() < 1e-8 {
        if origin.x < min.x || origin.x > max.x {
            return None;
        }
    } else {
        let inv = 1.0 / dir.x;
        let mut t1 = (min.x - origin.x) * inv;
        let mut t2 = (max.x - origin.x) * inv;
        let n = Vec2::new(-dir.x.signum(), 0.0);
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        if t1 > tmin {
            tmin = t1;
            normal = n;
        }
        tmax = tmax.min(t2);
        if tmin > tmax {
            return None;
        }
    }
    if dir.y.abs() < 1e-8 {
        if origin.y < min.y || origin.y > max.y {
            return None;
        }
    } else {
        let inv = 1.0 / dir.y;
        let mut t1 = (min.y - origin.y) * inv;
        let mut t2 = (max.y - origin.y) * inv;
        let n = Vec2::new(0.0, -dir.y.signum());
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        if t1 > tmin {
            tmin = t1;
            normal = n;
        }
        tmax = tmax.min(t2);
        if tmin > tmax {
            return None;
        }
    }
    if normal == Vec2::ZERO {
        normal = -dir;
    }
    Some((tmin, normal))
}

fn raycast_circle(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    center: Vec2,
    radius: f32,
) -> Option<(f32, Vec2)> {
    let m = origin - center;
    let b = m.dot(dir);
    let c = m.dot(m) - radius * radius;
    if c > 0.0 && b > 0.0 {
        return None;
    }
    let discr = b * b - c;
    if discr < 0.0 {
        return None;
    }
    let t = (-b - discr.sqrt()).max(0.0);
    if t > max_dist {
        return None;
    }
    let hit = origin + dir * t;
    let delta = hit - center;
    let n = if delta.length_squared() > 1e-8 {
        delta.normalize()
    } else {
        -dir
    };
    Some((t, n))
}

fn raycast_polygon(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    verts: &[Vec2],
    normals: &[Vec2],
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut t_enter = 0.0f32;
    let mut t_exit = max_dist;
    let mut normal = -dir;
    for i in 0..verts.len() {
        let n = normals[i];
        let denom = n.dot(dir);
        let numer = n.dot((verts[i] + offset) - origin);
        if denom.abs() < 1e-8 {
            if numer < 0.0 {
                return None;
            }
        } else {
            let t = numer / denom;
            if denom < 0.0 {
                if t > t_enter {
                    t_enter = t;
                    normal = n;
                }
            } else {
                if t < t_exit {
                    t_exit = t;
                }
            }
            if t_enter > t_exit {
                return None;
            }
        }
    }
    if t_enter >= 0.0 && t_enter <= max_dist {
        Some((t_enter, normal))
    } else {
        None
    }
}

fn raycast_capsule(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    a: Vec2,
    b: Vec2,
    radius: f32,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    if let Some((d, n)) = raycast_circle(origin, dir, limit, a, radius) {
        limit = d;
        best = Some((d, n));
    }
    if let Some((d, n)) = raycast_circle(origin, dir, limit, b, radius) {
        limit = d;
        best = Some((d, n));
    }
    let ab = b - a;
    let len = ab.length();
    if len > 1e-6 {
        let axis = ab / len;
        let perp = Vec2::new(-axis.y, axis.x);
        let box_pts = vec![
            a + perp * radius,
            b + perp * radius,
            b - perp * radius,
            a - perp * radius,
        ];
        if let Some(poly) = ColliderShape::polygon(box_pts) {
            if let ColliderShape::Polygon {
                vertices, normals, ..
            } = &poly
            {
                if let Some((d, n)) =
                    raycast_polygon(origin, dir, limit, vertices, normals, Vec2::ZERO)
                {
                    best = Some((d, n));
                }
            }
        }
    }
    best
}

fn raycast_edge(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    vertices: &[Vec2],
    closed: bool,
    _half: f32,
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    let segs = if closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = vertices[i] + offset;
        let b = vertices[(i + 1) % vertices.len()] + offset;
        let seg = b - a;
        let denom = dir.x * seg.y - dir.y * seg.x;
        if denom.abs() < 1e-8 {
            continue;
        }
        let diff = a - origin;
        let t = (diff.x * seg.y - diff.y * seg.x) / denom;
        let u = (diff.x * dir.y - diff.y * dir.x) / denom;
        if t >= 0.0 && t <= limit && u >= 0.0 && u <= 1.0 {
            let mut n = Vec2::new(-seg.y, seg.x);
            let nlen = n.length();
            n = if nlen > 1e-6 { n / nlen } else { -dir };
            if n.dot(dir) > 0.0 {
                n = -n;
            }
            limit = t;
            best = Some((t, n));
        }
    }
    best
}

fn raycast_outline(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    points: &[Vec2],
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    let count = points.len() & !1;
    let mut i = 0;
    while i + 1 < count {
        let a = points[i] + offset;
        let b = points[i + 1] + offset;
        let seg = b - a;
        let denom = dir.x * seg.y - dir.y * seg.x;
        if denom.abs() >= 1e-8 {
            let diff = a - origin;
            let t = (diff.x * seg.y - diff.y * seg.x) / denom;
            let u = (diff.x * dir.y - diff.y * dir.x) / denom;
            if t >= 0.0 && t <= limit && u >= 0.0 && u <= 1.0 {
                let mut n = Vec2::new(-seg.y, seg.x);
                let nlen = n.length();
                n = if nlen > 1e-6 { n / nlen } else { -dir };
                if n.dot(dir) > 0.0 {
                    n = -n;
                }
                limit = t;
                best = Some((t, n));
            }
        }
        i += 2;
    }
    best
}

#[derive(Default, Clone)]
struct StaticGrid {
    entries: Vec<StaticEntry>,
    origin: Vec2,
    width: i32,
    height: i32,
    cell_size: f32,
    // cell -> list of indices into entries
    cells: Vec<Vec<usize>>,
}

impl StaticGrid {
    fn build_entries(world: &PhysicsWorld) -> Vec<StaticEntry> {
        let mut entries = Vec::new();
        for &bh in &world.static_body_ids {
            let Some(body) = world.body(bh) else {
                continue;
            };
            if !body.enabled {
                continue;
            }
            for &ch in &body.colliders {
                let Some(col) = world.collider(ch) else {
                    continue;
                };
                if col.role != ColliderRole::Solid {
                    continue;
                }
                let Some((lmin, lmax)) = col.shape.local_bounds() else {
                    continue;
                };
                entries.push(StaticEntry {
                    body: bh,
                    collider: ch,
                    body_pos: body.position,
                    min: body.position + lmin,
                    max: body.position + lmax,
                });
            }
        }
        entries
    }

    fn install(&mut self, entries: Vec<StaticEntry>) {
        self.entries = entries;
        self.cell_size = 32.0;
        if self.entries.is_empty() {
            self.origin = Vec2::ZERO;
            self.width = 0;
            self.height = 0;
            self.cells.clear();
            return;
        }
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for e in &self.entries {
            min = min.min(e.min);
            max = max.max(e.max);
        }
        self.origin = min;
        self.width = ((max.x - min.x) / self.cell_size) as i32 + 1;
        self.height = ((max.y - min.y) / self.cell_size) as i32 + 1;
        let count = (self.width * self.height).max(0) as usize;
        self.cells = vec![Vec::new(); count];
        for (i, e) in self.entries.iter().enumerate() {
            let (x0, y0, x1, y1) = self.cell_range(e.min, e.max);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let idx = (y * self.width + x) as usize;
                    self.cells[idx].push(i);
                }
            }
        }
    }

    fn cell_range(&self, min: Vec2, max: Vec2) -> (i32, i32, i32, i32) {
        if self.width == 0 || self.height == 0 {
            return (0, 0, -1, -1);
        }
        let inv = 1.0 / self.cell_size;
        let x0 = (((min.x - self.origin.x) * inv).floor() as i32).clamp(0, self.width - 1);
        let y0 = (((min.y - self.origin.y) * inv).floor() as i32).clamp(0, self.height - 1);
        let x1 = (((max.x - self.origin.x) * inv).floor() as i32).clamp(0, self.width - 1);
        let y1 = (((max.y - self.origin.y) * inv).floor() as i32).clamp(0, self.height - 1);
        (x0, y0, x1, y1)
    }

    fn query(&self, min: Vec2, max: Vec2) -> Vec<StaticEntry> {
        if self.width == 0 || self.height == 0 {
            return Vec::new();
        }
        // out of bounds quick reject
        let grid_max = self.origin
            + Vec2::new(
                self.width as f32 * self.cell_size,
                self.height as f32 * self.cell_size,
            );
        if max.x < self.origin.x
            || max.y < self.origin.y
            || min.x > grid_max.x
            || min.y > grid_max.y
        {
            return Vec::new();
        }
        let (x0, y0, x1, y1) = self.cell_range(min, max);
        let mut out = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let idx = (y * self.width + x) as usize;
                for &ei in &self.cells[idx] {
                    // An entry sits in every cell it covers and is handed out once, from the
                    // first cell of the query it covers, which is the order a scan meets it in.
                    let entry = &self.entries[ei];
                    let (ex0, ey0, _, _) = self.cell_range(entry.min, entry.max);
                    if x == ex0.max(x0) && y == ey0.max(y0) {
                        out.push(*entry);
                    }
                }
            }
        }
        out
    }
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
