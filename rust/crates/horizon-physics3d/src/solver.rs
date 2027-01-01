//! The state of a world's physics and the order of a step.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use horizon_scene::{EntityId, World};
use rapier3d::dynamics::{
    CCDSolver, ImpulseJointSet, IntegrationParameters, IslandManager, MultibodyJointSet, RigidBodyHandle, RigidBodySet,
    SoftBodySet,
};
use rapier3d::geometry::{BroadPhaseBvh, ColliderHandle, ColliderSet, NarrowPhase};
use rapier3d::math::Pose;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::parry::shape::SharedShape;
use rapier3d::pipeline::{PhysicsPipeline, QueryFilter, QueryPipeline};

use crate::character::Character;
use crate::contacts::{Collector, Contacts};
use crate::convert::{pose, vec3, vector};
use crate::pose::{Pose3D, set_world_pose};
use crate::scaled::Shapes;
use crate::shapes::{Built, Order};
use crate::{
    BlockCollider3D, CharacterBody3D, CharacterState3D, Collider3D, Contact3D, RigidBody3D, SpringArm3D, TerrainCollider3D,
    query,
};

/// Everything of rapier's that a step reads and writes.
pub struct Sim {
    pub params: IntegrationParameters,
    pub islands: IslandManager,
    pub broad: BroadPhaseBvh,
    pub narrow: NarrowPhase,
    pub bodies: RigidBodySet,
    pub colliders: ColliderSet,
    pub joints: ImpulseJointSet,
    pub multibodies: MultibodyJointSet,
    // From here on nothing outlives a step.
    pub soft: SoftBodySet,
    pub ccd: CCDSolver,
    pub pipeline: PhysicsPipeline,
}

impl Default for Sim {
    fn default() -> Self {
        Self {
            narrow: NarrowPhase::with_query_dispatcher(Shapes),
            params: Default::default(),
            islands: Default::default(),
            broad: Default::default(),
            bodies: Default::default(),
            colliders: Default::default(),
            joints: Default::default(),
            multibodies: Default::default(),
            soft: Default::default(),
            ccd: Default::default(),
            pipeline: Default::default(),
        }
    }
}

impl Sim {
    pub fn queries<'a>(&'a self, filter: QueryFilter<'a>) -> QueryPipeline<'a> {
        self.broad.as_query_pipeline(&Shapes, &self.bodies, &self.colliders, filter)
    }

    /// Tells the queries where a collider is now, instead of at the next step.
    pub fn refresh(&mut self, handle: ColliderHandle) {
        if let Some(collider) = self.colliders.get(handle) {
            rapier(|| self.broad.set_aabb(&self.params, handle, collider.compute_aabb()));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    #[default]
    Static,
    Dynamic,
    Kinematic,
    Character,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Source {
    Collider(Collider3D),
    Block(BlockCollider3D),
    Terrain(TerrainCollider3D),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ColliderRecord {
    pub source: Source,
    /// `None` while it is switched off or its shape isn't registered.
    pub handle: Option<ColliderHandle>,
    /// Set for a shape from the registry.
    pub built: Option<Built>,
    /// Kilograms by its size and what it is made of, without any air in it. 0 for what never falls.
    pub weight: f32,
    /// By what it is made of.
    pub friction: f32,
    /// Cubic metres of it, and how far it reaches at most from its middle, whichever way it is turned. 0 for what stands still.
    pub volume: f32,
    pub reach: f32,
}

/// A pose as physics last saw it.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Place {
    pub position: Vec3,
    pub rotation: glam::Quat,
    pub scale: Vec3,
}

impl From<Pose3D> for Place {
    fn from(p: Pose3D) -> Self {
        Self { position: p.position, rotation: p.rotation, scale: p.scale }
    }
}

impl Place {
    pub fn pose(&self) -> Pose {
        pose(self.position, self.rotation)
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Arm {
    pub component: SpringArm3D,
    pub length: f32,
    /// The nearest entity above that physics moves. The arm goes along with it, and never hits it.
    pub carrier: Option<EntityId>,
    /// From the carrier, or the world without one.
    local: Pose,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub kind: Kind,
    /// From the parent up to the root.
    pub ancestors: Vec<EntityId>,
    /// Whether one of them is moved by physics, and this one goes along.
    pub carried: bool,
    pub place: Place,
    pub body: Option<RigidBodyHandle>,
    pub rigid: Option<RigidBody3D>,
    pub character: Option<Character>,
    pub colliders: Vec<ColliderRecord>,
    pub arm: Option<Arm>,
    pub joint: Option<crate::joints::Held>,
    /// The mass of a dynamic body that no collider has.
    pub bare: f32,
    pub grip: crate::weather::Grip,
    /// What it knows of the wind where it lies.
    pub lee: crate::weather::Lee,
    /// The box in which its body is at rest.
    pub lies: Option<(Vec3, Vec3)>,
    /// How many more steps a platform has to stand until it is at rest.
    pub moves: u8,
    /// The last [`State::sync`] that brought it up to date.
    #[serde(skip)]
    pub seen: u32,
}

impl Record {
    /// The friction of one of its colliders, dry or wet as it lies.
    pub fn friction_of(&self, collider: &ColliderRecord) -> f32 {
        match &self.rigid {
            Some(rigid) => self.grip.of(rigid.friction.unwrap_or(collider.friction)),
            None => collider.friction,
        }
    }
}

#[derive(Default)]
pub struct State {
    pub landscape: Option<(EntityId, std::sync::Arc<dyn crate::LandscapeRay>)>,
    pub sim: Sim,
    pub records: BTreeMap<EntityId, Record>,
    pub owners: BTreeMap<(u32, u32), EntityId>,
    /// Owners of colliders that are gone, until the next step has reported the end of their contacts.
    pub retired: Vec<(ColliderHandle, EntityId, bool)>,
    pub pushes: Vec<(EntityId, Vec3, Option<Vec3>)>,
    pub contacts: Contacts,
    /// What is in the water, and the waters as they were in the last step.
    pub afloat: BTreeMap<EntityId, crate::floats::Afloat>,
    pub basins: Vec<horizon_nature::Basin>,
    /// Who came into the water in the last step or left it.
    pub touches: Vec<crate::WaterTouch3D>,
    /// The figures that are limp, by the entity with their model.
    pub ragdolls: BTreeMap<EntityId, crate::ragdoll::Ragdoll>,
    /// The parts of those who aren't limp any more. They touch nothing, and the next step takes them out.
    pub leaving: Vec<(RigidBodyHandle, ColliderHandle, EntityId)>,
    /// What breaks when something hits it, whole or not.
    pub breakables: BTreeMap<EntityId, crate::pieces::Breakable>,
    /// Blows and explosions that somebody has asked for since the last step.
    pub strikes: Vec<crate::pieces::Strike>,
    pub syncs: u32,
    /// What has a [`Record`] that may say something new in every step: whatever has a body, and arms.
    pub lively: BTreeSet<EntityId>,
    /// Those of them that every step has to do something for: characters, platforms and arms.
    pub guided: BTreeSet<EntityId>,
    /// Bodies that sleep and are where the world has them. They are lively again as soon as rapier wakes them or somebody
    /// changes them. A snapshot leaves it out, and then they come here anew.
    pub resting: BTreeSet<EntityId>,
    /// Whether a step has been taken since the last sync.
    pub stepped: bool,
    /// What has a collider that isn't there although it should be, because its shape isn't known yet.
    pub unfinished: BTreeSet<EntityId>,
    /// A snapshot leaves it out. The next sync looks at the whole world then.
    pub reading: crate::sync::Reading,
    /// Shapes that are in use, so that equal colliders share one.
    pub built: BTreeMap<Order, SharedShape>,
    /// Whether a collider has let go of one since they were last looked through.
    pub outgrown: bool,
    pub problems: Vec<crate::Problem3D>,
    /// Bodies whose parent's scale has been reported.
    pub uneven: BTreeSet<EntityId>,
    /// Bodies whose joint names something that isn't there. A snapshot leaves it out, and then it is said again.
    pub unheld: BTreeSet<EntityId>,
    /// Where something that stands still has changed. A snapshot leaves it out, and begins a new one.
    pub ground: crate::ground::GroundLog,
    /// The same for bodies that came to rest or were moved again.
    pub laid: crate::ground::GroundLog,
    // From here on nothing outlives a step.
    pub ids: Vec<EntityId>,
    /// Remaining new debris bodies for this tick, or no limit.
    pub debris_left: Option<usize>,
    /// How fast characters go in the next step, whatever their component says.
    pub led: Vec<(EntityId, Vec3)>,
    /// Bodies the last sync found a joint on.
    pub joined: Vec<EntityId>,
    /// Colliders that [`State::sync`] has moved. The queries learn from the step where they are now.
    pub moved: Vec<ColliderHandle>,
    pub events: Collector,
    /// How hard things have hit each other in the last step.
    pub blows: Vec<Blow>,
    pub splashes: Vec<horizon_nature::Happening>,
    pub wet: crate::floats::Scratch,
    pub walk: crate::character::Scratch,
    /// What the last step has broken. The scripts hear of it in the next tick, so a snapshot keeps it.
    pub breaks: Vec<crate::Break3D>,
    pub dust: Vec<crate::Dust3D>,
    pub explosions: Vec<crate::Explosion3D>,
}

/// Two things that have run into each other.
pub struct Blow {
    pub between: [EntityId; 2],
    pub place: Vec3,
    /// Newton seconds.
    pub strength: f32,
}

impl Source {
    pub fn is_on(&self) -> bool {
        !matches!(self, Self::Collider(c) if !c.enabled)
    }
}

impl State {
    /// The records of [`lively`](Self::lively), in the order of the ids.
    pub fn lively(&self) -> impl Iterator<Item = (EntityId, &Record)> {
        self.lively.iter().filter_map(|id| Some((*id, self.records.get(id)?)))
    }

    /// The same of [`guided`](Self::guided).
    pub fn guided(&self) -> impl Iterator<Item = (EntityId, &Record)> {
        self.guided.iter().filter_map(|id| Some((*id, self.records.get(id)?)))
    }

    /// Finds those that rapier has woken.
    fn notice_the_woken(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        for body in self.sim.islands.active_bodies() {
            let slot = self.sim.bodies.get(body).and_then(|body| (body.user_data as usize).checked_sub(1));
            if let Some(id) = slot.and_then(|slot| self.reading.in_slot(slot))
                && self.resting.remove(&id)
            {
                self.lively.insert(id);
            }
        }
    }

    pub fn owner(&self, handle: ColliderHandle) -> Option<EntityId> {
        self.owners.get(&handle.into_raw_parts()).copied()
    }

    pub fn step(&mut self, dt: f32, gravity: Vec3) {
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        let mut profile = crate::tick_profile::Tick::begin();
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        { self.sim.pipeline.counters.enabled = profile.is_some(); }
        self.sim.params.dt = dt;
        self.moved.clear();
        self.contacts.start();
        self.blows.clear();
        for (entity, impulse, at) in self.pushes.drain(..) {
            let Some(record) = self.records.get(&entity).filter(|r| r.kind == Kind::Dynamic) else {
                continue;
            };
            let Some(body) = record.body.and_then(|b| self.sim.bodies.get_mut(b)) else {
                continue;
            };
            match at {
                Some(at) => body.apply_impulse_at_point(vector(impulse), vector(at), true),
                None => body.apply_impulse(vector(impulse), true),
            }
        }
        self.change_ragdolls();
        self.tense_ragdolls(dt);
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        let fracture = profile.as_ref().map(|_| std::time::Instant::now());
        self.break_things(dt, gravity);
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        if let (Some(profile), Some(start)) = (&mut profile, fracture) {
            profile.fracture(start);
        }
        let (params, shares) = self.care();
        for left in (1..=shares).rev() {
            // What is guided goes an even share of the rest of its way each time, so it is as fast in all of them.
            for record in self.guided.iter().filter_map(|id| self.records.get(id)).filter(|r| r.kind == Kind::Kinematic) {
                if let Some(body) = record.body.and_then(|b| self.sim.bodies.get_mut(b)) {
                    let goal = record.place.pose();
                    // One that stands has to get the very same place, or it would wake all that lies on it.
                    let there = left == 1 || *body.position() == goal;
                    let next = if there { goal } else { body.position().lerp(&goal, 1.0 / left as f32) };
                    body.set_next_kinematic_position(next);
                }
            }
            let sim = &mut self.sim;
            rapier(|| {
                sim.pipeline.step(
                    vector(gravity),
                    &params,
                    &mut sim.islands,
                    &mut sim.broad,
                    &mut sim.narrow,
                    &mut sim.bodies,
                    &mut sim.colliders,
                    &mut sim.joints,
                    &mut sim.multibodies,
                    &mut sim.soft,
                    &mut sim.ccd,
                    &crate::ragdoll::Limp,
                    &self.events,
                );
            });
            #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
            if let Some(profile) = &mut profile {
                profile.substep(&sim.pipeline.counters);
            }
        }
        self.stepped = true;
        self.notice_the_woken();
        for id in &self.lively {
            let Some(record) = self.records.get_mut(id).filter(|r| r.kind == Kind::Dynamic) else { continue };
            let Some(body) = record.body.and_then(|b| self.sim.bodies.get(b)) else {
                continue;
            };
            record.place.position = vec3(body.translation());
            record.place.rotation = crate::convert::quat(*body.rotation());
            if let Some(rigid) = &mut record.rigid {
                rigid.velocity = vec3(body.linvel());
                rigid.angular_velocity = vec3(body.angvel());
            }
        }
        self.read_events();
        self.watch_ragdolls(dt);
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        let fracture = profile.as_ref().map(|_| std::time::Instant::now());
        self.watch_pieces(dt);
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        if let (Some(profile), Some(start)) = (&mut profile, fracture) {
            profile.fracture(start);
        }

        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        ids.extend(self.guided().filter(|(id, r)| r.kind == Kind::Character && !self.lies(*id)).map(|(id, _)| id));
        for (id, velocity) in self.led.drain(..) {
            if let Some(walk) = self.records.get_mut(&id).and_then(|record| record.character.as_mut()) {
                walk.component.velocity = velocity;
            }
        }
        for id in &ids {
            self.step_character(*id, dt);
        }
        ids.clear();
        ids.extend(self.guided().filter(|(_, r)| r.arm.is_some()).map(|(id, _)| id));
        for id in &ids {
            self.step_arm(*id, dt);
        }
        self.ids = ids;
        self.contacts.finish();
        self.note_lying();
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        if let Some(profile) = profile {
            profile.report(self);
        }
    }

    /// Tells the queries what [`State::sync`] has moved, when no step follows that would.
    pub fn settle(&mut self) {
        for handle in self.moved.drain(..) {
            self.sim.refresh(handle);
        }
    }

    fn read_events(&mut self) {
        let mut events = std::mem::take(self.events.events());
        for e in events.drain(..) {
            let (first, second) = (e.event.collider1(), e.event.collider2());
            // Its owner, whether it is a sensor, and where it is.
            let find = |handle: ColliderHandle| {
                if let Some(owner) = self.owner(handle) {
                    let collider = self.sim.colliders.get(handle);
                    let at = collider.map_or(Vec3::ZERO, |c| vec3(c.translation()));
                    return Some((owner, collider.is_some_and(|c| c.is_sensor()), at));
                }
                let gone = self.retired.iter().find(|(h, ..)| *h == handle)?;
                Some((gone.1, gone.2, self.records.get(&gone.1).map_or(Vec3::ZERO, |r| r.place.position)))
            };
            let (Some(a), Some(b)) = (find(first), find(second)) else {
                continue;
            };
            let sensor = e.event.sensor();
            // Characters count what they touch themselves.
            let walks = |id| self.records.get(&id).is_some_and(|r| r.kind == Kind::Character);
            if a.0 == b.0 || !sensor && (walks(a.0) || walks(b.0)) {
                continue;
            }
            // The place of the other one is as near as a sensor can say.
            let near = if a.1 { b.2 } else { a.2 };
            if e.event.started() {
                let (point, normal) = e.place.unwrap_or_else(|| (near, (b.2 - a.2).try_normalize().unwrap_or(Vec3::Y)));
                self.contacts.begin(a.0, b.0, sensor, point, normal);
                if e.blow > 0.0 {
                    self.blows.push(Blow { between: [a.0, b.0], place: point, strength: e.blow });
                }
            } else {
                self.contacts.end(a.0, b.0, sensor, near);
            }
        }
        *self.events.events() = events;
        self.retired.clear();
    }

    pub fn set_arm(&mut self, id: EntityId, component: &SpringArm3D) {
        let Some(record) = self.records.get(&id) else {
            return;
        };
        let moves = |id: &&EntityId| self.records.get(id).is_some_and(|r| r.kind != Kind::Static);
        let carrier = record.ancestors.iter().find(moves).copied();
        let here = record.place.pose();
        let local = match carrier {
            Some(carrier) => self.records[&carrier].place.pose().inv_mul(&here),
            None => here,
        };
        let full = component.length.max(0.0);
        let length = record.arm.as_ref().map_or(full, |arm| arm.length.min(full));
        if let Some(record) = self.records.get_mut(&id) {
            record.arm = Some(Arm { component: component.clone(), length, carrier, local });
        }
    }

    fn step_arm(&mut self, id: EntityId, dt: f32) {
        let Some(arm) = self.records.get(&id).and_then(|r| r.arm.as_ref()) else {
            return;
        };
        let (component, was) = (&arm.component, arm.length);
        let pivot = match arm.carrier.and_then(|c| self.records.get(&c)) {
            Some(carrier) => carrier.place.pose() * arm.local,
            None => arm.local,
        };
        let filter = crate::Filter { mask: component.layer, exclude: arm.carrier.or(Some(id)), sensors: false };
        let full = component.length.max(0.0);
        let back = vec3(pivot.rotation * vector(Vec3::Z));
        let pivot = vec3(pivot.translation);
        let ball = query::ball(component.radius);
        let clearance = |at| self.shapecast(at, back, full, &ball, filter).map_or(full, |hit| hit.distance);
        let free = clearance(pivot);
        let mut length = free.min(was + component.return_speed.max(0.0) * dt);
        // A wall edge or low canopy can move across the whole arm between
        // ticks. Look along the character's actual ground motion and start
        // drawing the camera in early. The current sweep always wins.
        if full > 0.0 && component.return_speed > 0.0
            && let Some(walk) = arm.carrier.and_then(|id| self.records.get(&id)?.character.as_ref())
        {
            let motion = walk.component.velocity.with_y(0.0);
            let speed = motion.length();
            if (0.2..=30.0).contains(&speed) {
                let reach = (speed * 0.32).min(full * 0.8);
                // Do not anticipate obstacles beyond a solid wall that the
                // character cannot cross, even if the input still points at it.
                let path = self.shapecast(pivot, motion, reach, &ball, filter).map_or(reach, |h| h.distance);
                let ahead = motion * (path / speed);
                if path > 0.02 {
                    let next = clearance(pivot + ahead);
                    let middle = clearance(pivot + ahead * 0.5);
                    let nearest = next.min(middle);
                    let retract = (full / 0.3).max(component.return_speed) * dt;
                    length = length.min(nearest.max(was - retract));
                }
            }
        }
        if let Some(arm) = self.records.get_mut(&id).and_then(|r| r.arm.as_mut()) {
            arm.length = length;
        }
    }

    pub fn write_back(&self, world: &mut World) {
        // Parents first, because an entity's children go where it goes.
        let mut next = Some(0);
        while let Some(depth) = next.take() {
            for (id, record) in self.lively() {
                let own = record.ancestors.len();
                if own > depth {
                    next = Some(next.map_or(own, |next: usize| next.min(own)));
                }
                if own != depth {
                    continue;
                }
                if !matches!(record.kind, Kind::Dynamic | Kind::Character) {
                    continue;
                }
                let Place { position, rotation, scale } = record.place;
                let pose = Pose3D { position, rotation, scale };
                let Some(entity) = world.entity(id) else { continue };
                // A body that sleeps changes nothing, and nobody has to look at it because of physics.
                if entity.parent().is_some() || entity.transform3d() != Some(&pose) {
                    set_world_pose(world, id, pose);
                }
                if let Some(rigid) = &record.rigid
                    && world.get::<RigidBody3D>(id).is_some_and(|out| {
                        out.velocity != rigid.velocity || out.angular_velocity != rigid.angular_velocity
                    })
                    && let Some(out) = world.get_mut::<RigidBody3D>(id)
                {
                    out.velocity = rigid.velocity;
                    out.angular_velocity = rigid.angular_velocity;
                }
                if let Some(walk) = &record.character
                    && world.get::<CharacterBody3D>(id).is_some_and(|out| out.velocity != walk.component.velocity)
                    && let Some(out) = world.get_mut::<CharacterBody3D>(id)
                {
                    out.velocity = walk.component.velocity;
                }
            }
        }
    }

    pub fn character(&self, entity: EntityId) -> Option<CharacterState3D> {
        Some(self.records.get(&entity)?.character.as_ref()?.state())
    }

    pub fn leave_floor(&mut self, entity: EntityId) {
        if let Some(walk) = self.records.get_mut(&entity).and_then(|r| r.character.as_mut()) {
            walk.leaving = true;
        }
    }

    pub fn push(&mut self, entity: EntityId, impulse: Vec3, at: Option<Vec3>) {
        self.pushes.push((entity, impulse, at));
    }

    pub fn arm_length(&self, entity: EntityId) -> Option<f32> {
        Some(self.records.get(&entity)?.arm.as_ref()?.length)
    }

    pub fn contacts(&self) -> &[Contact3D] {
        self.contacts.reported()
    }
}

/// Runs a part of rapier. The tests count what it allocates apart from the rest.
pub fn rapier<T>(run: impl FnOnce() -> T) -> T {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    return crate::tests::counted(run);
    #[cfg(not(all(test, not(target_arch = "wasm32"))))]
    run()
}

/// A sweep that ends `gap` away from what it hits, and starts out of what it is in.
pub fn cast_to(distance: f32, gap: f32) -> ShapeCastOptions {
    ShapeCastOptions {
        max_time_of_impact: distance,
        target_distance: gap,
        stop_at_penetration: false,
        compute_impact_geometry_on_penetration: true,
    }
}
