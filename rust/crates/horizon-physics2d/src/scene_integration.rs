use std::any::Any;
use std::collections::HashMap;
use std::fmt;

use glam::Vec2;
use horizon_camera::Camera2D;
use horizon_graphics::{Canvas, Color, Rect};
use horizon_scene::{Component, Context, DrawContext, EntityId, Resources, World as SceneWorld};

use crate::body::{BodyHandle, BodyKind, BodyMaterial, CollisionFilter};
use crate::character::{CharacterController2D, CharacterEvent2D};
use crate::particle::{FluidParticleGroup, ParticleGroup};
use crate::shape::{ColliderHandle, ColliderRole, ColliderShape};
use crate::contacts::{ContactEvent, ContactPhase};
use crate::world::PhysicsWorld;

pub type PhysicsContactCallback = Box<dyn FnMut(&mut Context<'_>, &ContactEvent)>;
pub type CharacterJumpCallback = Box<dyn FnMut(&mut Context<'_>)>;
pub type CharacterLandCallback = Box<dyn FnMut(&mut Context<'_>, f32)>;

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
struct BodyLink {
    body: BodyHandle,
    entity: EntityId,
    offset: Vec2,
    sync_body_to_transform: bool,
}

/// The links in the order they were made in, and where the link of each body is.
#[derive(Default, serde::Deserialize)]
#[serde(from = "Vec<BodyLink>")]
struct Links {
    list: Vec<BodyLink>,
    places: HashMap<BodyHandle, usize>,
}

impl From<Vec<BodyLink>> for Links {
    fn from(list: Vec<BodyLink>) -> Self {
        let places = list.iter().enumerate().map(|(at, link)| (link.body, at)).collect();
        Self { list, places }
    }
}

// The history of a game writes them in every tick, so nothing is copied for it.
impl serde::Serialize for Links {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.list.serialize(to)
    }
}

impl Links {
    fn put(&mut self, link: BodyLink) {
        match self.places.get(&link.body) {
            Some(at) => self.list[*at] = link,
            None => {
                self.places.insert(link.body, self.list.len());
                self.list.push(link);
            }
        }
    }

    fn remove(&mut self, body: BodyHandle) {
        let Some(at) = self.places.remove(&body) else { return };
        self.list.remove(at);
        for (place, link) in self.list.iter().enumerate().skip(at) {
            self.places.insert(link.body, place);
        }
    }

    fn entity_of(&self, body: BodyHandle) -> Option<EntityId> {
        self.places.get(&body).map(|at| self.list[*at].entity)
    }
}

/// Scene resource owning a 2D physics world.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PhysicsWorld2D {
    pub world: PhysicsWorld,
    links: Links,
    pending_events: Vec<ContactEvent>,
    /// Set false for applications that call step and flush_step themselves.
    /// Explicit PhysicsStep2D components still request their own cadence.
    pub auto_step: bool,
}

impl Default for PhysicsWorld2D {
    fn default() -> Self {
        Self::new()
    }
}

impl PhysicsWorld2D {
    pub fn new() -> Self {
        Self {
            world: PhysicsWorld::new(),
            links: Links::default(),
            pending_events: Vec::new(),
            auto_step: true,
        }
    }

    /// Advances the physics simulation by `dt` and appends newly emitted contact events
    /// so multiple fixed steps per frame never lose earlier transitions.
    pub fn step(&mut self, dt: f32) {
        self.world.step(dt);
        self.pending_events
            .extend_from_slice(self.world.contact_events());
    }

    // Collect all body and character inputs before integrating. An explicit
    // stepper owns the cadence even on ticks where its accumulator yields zero.
    fn schedule(commands: &mut horizon_scene::Commands, dt: f32, count: usize, explicit: bool) {
        commands.after_fixed::<Self>(explicit, move |scene| {
            let Some(physics) = scene.resources.get_mut::<Self>() else {
                return;
            };
            for _ in 0..count {
                physics.step(dt);
            }
            Self::flush_step(scene);
        });
    }

    pub fn events(&self) -> &[ContactEvent] {
        &self.pending_events
    }

    pub fn drain_events(&mut self) -> Vec<ContactEvent> {
        std::mem::take(&mut self.pending_events)
    }

    pub fn clear_events(&mut self) {
        self.pending_events.clear();
    }

    pub fn link_body(&mut self, body: BodyHandle, entity: EntityId) {
        self.link_body_with_sync(body, entity, Vec2::ZERO, true);
    }

    pub fn link_body_with_sync(
        &mut self,
        body: BodyHandle,
        entity: EntityId,
        offset: Vec2,
        sync_body_to_transform: bool,
    ) {
        self.links.put(BodyLink { body, entity, offset, sync_body_to_transform });
    }

    pub fn unlink_body(&mut self, body: BodyHandle) {
        self.links.remove(body);
    }

    pub fn entity_for_body(&self, body: BodyHandle) -> Option<EntityId> {
        self.links.entity_of(body)
    }

    /// Copies simulated body positions back onto linked scene entities right after a physics step. What stands where its body
    /// is already is left alone, so that nobody takes a body at rest for one that has moved.
    pub fn sync_transforms(&self, scene: &mut SceneWorld) {
        for link in &self.links.list {
            if !link.sync_body_to_transform {
                continue;
            }
            let Some(body) = self.world.body(link.body) else {
                continue;
            };
            // A switched off body stands where it was, the object is free to be moved meanwhile
            if !body.is_enabled() {
                continue;
            }
            let pos = body.position() - link.offset;
            let parent = scene
                .parent_of(link.entity)
                .flatten()
                .and_then(|id| scene.transform(id));
            let Some(now) = scene.entity(link.entity).map(|entity| *entity.transform()) else { continue };
            let there = parent.filter(|_| now.inherit_parent).map_or(pos, |p| p.inverse_transform_point(pos));
            if now.position == there {
                continue;
            }
            if let Some(entity) = scene.entity_mut(link.entity) {
                // Continuous motion must not reset interpolation samples.
                entity.transform_mut().position = there;
            }
        }
    }

    /// Syncs body transforms and dispatches all accumulated contact events to linked scene entities.
    pub fn dispatch_events(&mut self, scene: &mut SceneWorld) {
        self.sync_transforms(scene);
        let events = std::mem::take(&mut self.pending_events);
        for ev in events {
            if let Some(entity) = self.entity_for_body(ev.body) {
                scene.send(entity, &ev);
            }
        }
    }

    /// Command-safe post-step flush when `PhysicsWorld2D` lives inside `scene.resources`.
    /// Temporarily scopes out `PhysicsWorld2D` via [`SceneWorld::with_resource`] to sync transforms
    /// and extract events, restores `PhysicsWorld2D` into `scene.resources`, and then dispatches
    /// every event so listeners can safely read/mutate `PhysicsWorld2D` without aliasing.
    pub fn flush_step(scene: &mut SceneWorld) {
        let Some(batch) = scene.with_resource::<PhysicsWorld2D, _>(|scene, physics| {
            physics.sync_transforms(scene);
            let links = &physics.links;
            let mut batch = Vec::with_capacity(physics.pending_events.len());
            for ev in physics.pending_events.drain(..) {
                if let Some(entity) = links.entity_of(ev.body) {
                    batch.push((entity, ev));
                }
            }
            batch
        }) else {
            return;
        };
        for (entity, ev) in batch {
            scene.send(entity, &ev);
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
struct PendingCollider {
    shape: ColliderShape,
    role: ColliderRole,
    tag: String,
    one_way: bool,
}

/// Component that owns/links a physics body, registers its colliders/triggers, syncs
/// transforms, and dispatches contact/trigger lifecycle callbacks.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct RigidBody2D {
    pub body: Option<BodyHandle>,
    pub kind: BodyKind,
    /// Optional centered solid box created on initialization by scene presets.
    pub box_size: Vec2,
    pub sync_transform_to_body: bool,
    pub sync_body_to_transform: bool,
    pub offset: Vec2,
    pub mass: f32,
    pub gravity_scale: f32,
    pub max_fall_speed: f32,
    pub restitution: f32,
    pub friction: f32,
    pub linear_drag: f32,
    pub character_contacts: bool,
    pub continuous_collision: bool,
    pub ignore_one_way: bool,
    pub filter: CollisionFilter,
    pending_colliders: Vec<PendingCollider>,
    pending_pushes: Vec<Vec2>,
    registered_colliders: Vec<ColliderHandle>,
    #[serde(skip)]
    on_collision_enter: Option<PhysicsContactCallback>,
    #[serde(skip)]
    on_collision_stay: Option<PhysicsContactCallback>,
    #[serde(skip)]
    on_collision_exit: Option<PhysicsContactCallback>,
    #[serde(skip)]
    on_trigger_enter: Option<PhysicsContactCallback>,
    #[serde(skip)]
    on_trigger_stay: Option<PhysicsContactCallback>,
    #[serde(skip)]
    on_trigger_exit: Option<PhysicsContactCallback>,
}

impl fmt::Debug for RigidBody2D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RigidBody2D")
            .field("body", &self.body)
            .field("kind", &self.kind)
            .field("offset", &self.offset)
            .field("mass", &self.mass)
            .field("registered_colliders", &self.registered_colliders.len())
            .finish()
    }
}

impl RigidBody2D {
    pub fn new(kind: BodyKind) -> Self {
        Self {
            body: None,
            kind,
            box_size: Vec2::ZERO,
            sync_transform_to_body: matches!(kind, BodyKind::Kinematic | BodyKind::Static),
            sync_body_to_transform: matches!(kind, BodyKind::Dynamic | BodyKind::Kinematic),
            offset: Vec2::ZERO,
            mass: 1.0,
            gravity_scale: 1.0,
            max_fall_speed: 0.0,
            restitution: 0.3,
            friction: 0.0,
            linear_drag: 0.0,
            character_contacts: false,
            continuous_collision: false,
            ignore_one_way: false,
            filter: CollisionFilter::default(),
            pending_colliders: Vec::new(),
            pending_pushes: Vec::new(),
            registered_colliders: Vec::new(),
            on_collision_enter: None,
            on_collision_stay: None,
            on_collision_exit: None,
            on_trigger_enter: None,
            on_trigger_stay: None,
            on_trigger_exit: None,
        }
    }

    pub fn with_body(body: BodyHandle, kind: BodyKind) -> Self {
        let mut s = Self::new(kind);
        s.body = Some(body);
        s
    }

    pub fn with_offset(mut self, offset: Vec2) -> Self {
        self.offset = offset;
        self
    }

    pub fn with_mass(mut self, mass: f32) -> Self {
        self.mass = mass.max(0.0);
        self
    }

    pub fn with_gravity_scale(mut self, gravity_scale: f32) -> Self {
        self.gravity_scale = gravity_scale;
        self
    }

    pub fn with_max_fall_speed(mut self, max_fall_speed: f32) -> Self {
        self.max_fall_speed = max_fall_speed.max(0.0);
        self
    }

    pub fn with_material(mut self, restitution: f32, friction: f32, linear_drag: f32) -> Self {
        self.restitution = restitution;
        self.friction = friction;
        self.linear_drag = linear_drag;
        self
    }

    pub fn with_filter(mut self, filter: CollisionFilter) -> Self {
        self.filter = filter;
        self
    }

    pub fn with_continuous_collision(mut self, enabled: bool) -> Self {
        self.continuous_collision = enabled;
        self
    }

    pub fn with_stops_flush(mut self, enabled: bool) -> Self {
        self.character_contacts = enabled;
        self
    }

    pub fn with_passes_one_way(mut self, enabled: bool) -> Self {
        self.ignore_one_way = enabled;
        self
    }

    pub fn with_collider(
        mut self,
        shape: ColliderShape,
        role: ColliderRole,
        tag: impl Into<String>,
        one_way: bool,
    ) -> Self {
        self.add_collider(shape, role, tag, one_way);
        self
    }

    pub fn with_rectangle(self, size: Vec2) -> Self {
        self.with_collider(
            ColliderShape::rectangle(-size * 0.5, size),
            ColliderRole::Solid,
            "",
            false,
        )
    }

    pub fn with_circle(self, radius: f32) -> Self {
        self.with_collider(
            ColliderShape::circle(Vec2::ZERO, radius),
            ColliderRole::Solid,
            "",
            false,
        )
    }

    pub fn with_capsule(self, width: f32, height: f32) -> Self {
        self.with_collider(
            ColliderShape::capsule_vertical(Vec2::ZERO, width, height),
            ColliderRole::Solid,
            "",
            false,
        )
    }

    pub fn with_trigger(self, shape: ColliderShape, tag: impl Into<String>) -> Self {
        self.with_collider(shape, ColliderRole::Sensor, tag, false)
    }

    pub fn add_collider(
        &mut self,
        shape: ColliderShape,
        role: ColliderRole,
        tag: impl Into<String>,
        one_way: bool,
    ) {
        self.pending_colliders.push(PendingCollider {
            shape,
            role,
            tag: tag.into(),
            one_way,
        });
    }

    /// Explicit fixtures in authored order, before or after registration. The
    /// optional preset box is carried by box_size and must not be duplicated.
    pub fn fixtures<'a>(
        &'a self,
        physics: Option<&'a PhysicsWorld2D>,
    ) -> impl Iterator<Item = (&'a ColliderShape, ColliderRole, &'a str, bool)> + 'a {
        self.registered_colliders
            .iter()
            .skip(usize::from(self.box_size.min_element() > 0.))
            .filter_map(move |&handle| physics?.world.collider(handle))
            .map(|c| (c.shape(), c.role(), c.tag(), c.is_one_way()))
            .chain(
                self.pending_colliders
                    .iter()
                    .map(|c| (&c.shape, c.role, c.tag.as_str(), c.one_way)),
            )
    }

    pub fn colliders(&self) -> &[ColliderHandle] {
        &self.registered_colliders
    }

    /// An impulse for a body that isn't made yet, as that of an entity from this tick. It gets it at its start.
    pub fn push_when_made(&mut self, impulse: Vec2) {
        self.pending_pushes.push(impulse);
    }

    pub fn with_on_collision_enter(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_collision_enter = Some(Box::new(cb));
        self
    }

    pub fn with_on_collision_stay(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_collision_stay = Some(Box::new(cb));
        self
    }

    pub fn with_on_collision_exit(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_collision_exit = Some(Box::new(cb));
        self
    }

    pub fn with_on_trigger_enter(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_trigger_enter = Some(Box::new(cb));
        self
    }

    pub fn with_on_trigger_stay(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_trigger_stay = Some(Box::new(cb));
        self
    }

    pub fn with_on_trigger_exit(
        mut self,
        cb: impl FnMut(&mut Context<'_>, &ContactEvent) + 'static,
    ) -> Self {
        self.on_trigger_exit = Some(Box::new(cb));
        self
    }

    fn flush_pending_colliders(&mut self, physics: &mut PhysicsWorld2D, body: BodyHandle) {
        for col in self.pending_colliders.drain(..) {
            if let Some(handle) =
                physics
                    .world
                    .add_collider(body, col.shape, col.role, col.tag, col.one_way)
            {
                self.registered_colliders.push(handle);
            }
        }
    }

    fn apply_body_config(&self, physics: &mut PhysicsWorld2D, body: BodyHandle) {
        if let Some(b) = physics.world.body_mut(body) {
            b.set_mass(self.mass);
            b.set_gravity_scale(self.gravity_scale);
            b.set_max_fall_speed(self.max_fall_speed);
            b.set_material(BodyMaterial {
                restitution: self.restitution,
                friction: self.friction,
                linear_drag: self.linear_drag,
            });
            b.set_filter(self.filter);
            b.set_character_contacts(self.character_contacts);
            b.set_continuous_collision(self.continuous_collision);
            b.set_ignore_one_way(self.ignore_one_way);
        }
    }
}

impl Component for RigidBody2D {
    /// An object that is switched off, or has an ancestor that is, drops out of the simulation with
    /// its body and its colliders and rejoins it, where it was, when switched on again.
    fn active_changed(&mut self, _owner: EntityId, resources: &mut Resources, active: bool) {
        let Some(body) = self.body else {
            return;
        };
        if let Some(physics) = resources.get_mut::<PhysicsWorld2D>() {
            physics.world.set_body_enabled(body, active);
        }
    }

    fn initialize(&mut self, ctx: &mut Context<'_>) {
        let pos = ctx.world_position() + self.offset;
        let physics = ctx.resources.get_or_default::<PhysicsWorld2D>();
        if self.body.is_none() {
            self.body = Some(physics.world.create_body(self.kind, pos));
        }
        if let Some(body) = self.body {
            self.apply_body_config(physics, body);
            if self.box_size.min_element() > 0. {
                if let Some(handle) = physics.world.add_collider(
                    body,
                    ColliderShape::rectangle(-self.box_size * 0.5, self.box_size),
                    ColliderRole::Solid,
                    "",
                    false,
                ) {
                    self.registered_colliders.push(handle);
                }
            }
            self.flush_pending_colliders(physics, body);
            physics.link_body_with_sync(body, ctx.entity, self.offset, self.sync_body_to_transform);
            if let Some(b) = physics.world.body_mut(body) {
                b.set_position(pos);
                self.pending_pushes.drain(..).for_each(|impulse| b.apply_impulse(impulse));
            }
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(body) = self.body else {
            return;
        };
        let pos = ctx.world_position() + self.offset;
        let Some(physics) = ctx.resources.get_mut::<PhysicsWorld2D>() else {
            return;
        };
        if physics.auto_step {
            PhysicsWorld2D::schedule(ctx.commands, dt, 1, false);
        }
        if !self.pending_colliders.is_empty() {
            self.flush_pending_colliders(physics, body);
        }
        physics.link_body_with_sync(body, ctx.entity, self.offset, self.sync_body_to_transform);
        if self.sync_transform_to_body {
            // Whoever takes a body to change it has it told to rapier, and with one that stands still the whole map for the
            // particles is made anew.
            let is_there = physics.world.body(body).is_some_and(|b| b.position() == pos);
            if !is_there && let Some(b) = physics.world.body_mut(body) {
                b.set_position(pos);
            }
        }
    }

    fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let Some(body) = self.body else {
            return;
        };
        let Some(physics) = ctx.resources.get::<PhysicsWorld2D>() else {
            return;
        };
        if self.sync_body_to_transform {
            if let Some(b) = physics.world.body(body) {
                let pos = b.position() - self.offset;
                let there = ctx
                    .parent_transform()
                    .filter(|_| ctx.transform.inherit_parent)
                    .map_or(pos, |p| p.inverse_transform_point(pos));
                // The step has put it there already, unless somebody stepped the world of the body alone.
                if ctx.transform.position != there {
                    let entity = ctx.entity;
                    ctx.commands.defer(move |world| {
                        if let Some(entity) = world.entity_mut(entity) {
                            entity.transform_mut().position = there;
                        }
                    });
                }
            }
        }
    }

    /// What moves is moved by the step, which says so itself. A body at rest is no change then.
    fn stays_as_it_is(&self) -> bool {
        self.pending_colliders.is_empty()
    }

    fn message(&mut self, ctx: &mut Context<'_>, message: &dyn Any) {
        let Some(ev) = message.downcast_ref::<ContactEvent>() else {
            return;
        };
        let cb = if ev.contact.is_trigger {
            match ev.phase {
                ContactPhase::Enter => self.on_trigger_enter.as_mut(),
                ContactPhase::Stay => self.on_trigger_stay.as_mut(),
                ContactPhase::Exit => self.on_trigger_exit.as_mut(),
            }
        } else {
            match ev.phase {
                ContactPhase::Enter => self.on_collision_enter.as_mut(),
                ContactPhase::Stay => self.on_collision_stay.as_mut(),
                ContactPhase::Exit => self.on_collision_exit.as_mut(),
            }
        };
        if let Some(handler) = cb {
            handler(ctx, ev);
        }
    }

    fn removed(&mut self, _owner: EntityId, resources: &mut Resources) {
        let Some(body) = self.body.take() else {
            return;
        };
        self.registered_colliders.clear();
        if let Some(physics) = resources.get_mut::<PhysicsWorld2D>() {
            physics.unlink_body(body);
            physics.world.remove_body(body);
        }
    }
}

/// A character that goes by a speed somebody else gives it, as of the last step.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Driven {
    position: Vec2,
    velocity: Vec2,
    /// The lower corner and the size of the box it has when no collider of its entity is solid.
    hull: Option<(Vec2, Vec2)>,
}

/// Fixed-step component wrapper around [`CharacterController2D`] with `Jumped` / `Landed` events
/// matching C# `CharacterController2D`.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CharacterControllerComponent2D {
    pub size: Vec2,
    pub top_down: bool,
    pub mass: f32,
    pub filter: CollisionFilter,
    pub max_speed: f32,
    pub acceleration: f32,
    pub deceleration: f32,
    pub turn_boost: f32,
    pub air_control: f32,
    pub jump_speed: f32,
    pub coyote_time: f32,
    pub jump_buffer: f32,
    pub fall_gravity: f32,
    pub short_hop_gravity: f32,
    /// How much of the world's gravity a driven character feels, see [`drive`](Self::drive).
    pub gravity_scale: f32,
    pub max_fall_speed: f32,
    pub move_input: Vec2,
    pub holding_jump: bool,
    driven: Option<Driven>,
    jump_queued: bool,
    controller: Option<CharacterController2D>,
    #[serde(skip)]
    on_jumped: Option<CharacterJumpCallback>,
    #[serde(skip)]
    on_landed: Option<CharacterLandCallback>,
}

impl fmt::Debug for CharacterControllerComponent2D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CharacterControllerComponent2D")
            .field("size", &self.size)
            .field("top_down", &self.top_down)
            .field("grounded", &self.is_grounded())
            .field("facing", &self.facing())
            .finish()
    }
}

impl CharacterControllerComponent2D {
    pub fn new(size: Vec2, top_down: bool) -> Self {
        Self {
            size,
            top_down,
            mass: 1.0,
            filter: CollisionFilter::default(),
            max_speed: 90.0,
            acceleration: 620.0,
            deceleration: 760.0,
            turn_boost: 1.8,
            air_control: 0.6,
            jump_speed: 215.0,
            coyote_time: 0.09,
            jump_buffer: 0.1,
            fall_gravity: 1.45,
            short_hop_gravity: 2.6,
            gravity_scale: 1.0,
            max_fall_speed: 420.0,
            move_input: Vec2::ZERO,
            holding_jump: true,
            driven: None,
            jump_queued: false,
            controller: None,
            on_jumped: None,
            on_landed: None,
        }
    }

    pub fn jump(&mut self) {
        if let Some(ctrl) = self.controller.as_mut() {
            ctrl.jump();
        } else {
            self.jump_queued = true;
        }
    }

    /// Has the character go by `velocity` from here on, in units a second, instead of by its own input: gravity adds
    /// to it, and what it runs into takes from it. Call it before every step. [`driven`](Self::driven) says after the
    /// step what became of the speed. A position or a speed that is still the one from after the last step is left as
    /// the world has it. `hull` is the box of a character without a solid collider of its own.
    pub fn drive(&mut self, physics: &mut PhysicsWorld2D, position: Vec2, velocity: Vec2, hull: Option<(Vec2, Vec2)>) {
        let Some(ctrl) = self.controller.as_mut() else { return };
        let world = &mut physics.world;
        if self.driven.is_none() {
            world.remove_collider(ctrl.collider);
            if let Some(feet) = ctrl.feet_sensor.take() {
                world.remove_collider(feet);
            }
        }
        if self.driven.is_none_or(|was| was.hull != hull) {
            world.remove_collider(ctrl.collider);
            if let Some((corner, size)) = hull {
                let shape = ColliderShape::rectangle(corner, size);
                if let Some(collider) = world.add_collider(ctrl.body, shape, ColliderRole::Solid, "character", false) {
                    ctrl.collider = collider;
                }
            }
        }
        let Some(body) = world.body_mut(ctrl.body) else { return };
        if self.driven.is_none_or(|was| was.position != position) {
            body.set_position(position);
        }
        if self.driven.is_none_or(|was| was.velocity != velocity) {
            body.set_velocity(velocity);
        }
        body.set_mass(self.mass.max(0.001));
        body.set_filter(self.filter);
        body.set_gravity_scale(self.gravity_scale);
        body.set_blocked_by_all(true);
        self.driven = Some(Driven { position, velocity, hull });
    }

    /// The speed of a driven character after the step, and whether it is on a floor and at a wall. `position` is
    /// where its entity is now.
    pub fn driven(&mut self, physics: &PhysicsWorld2D, position: Vec2) -> Option<(Vec2, bool, bool)> {
        let (ctrl, driven) = (self.controller.as_mut()?, self.driven.as_mut()?);
        let velocity = physics.world.body(ctrl.body)?.velocity();
        let (floor, wall) = physics.world.footing(ctrl.body);
        ctrl.grounded = floor;
        (driven.position, driven.velocity) = (position, velocity);
        Some((velocity, floor, wall))
    }

    pub fn controller(&self) -> Option<&CharacterController2D> {
        self.controller.as_ref()
    }

    pub fn is_grounded(&self) -> bool {
        self.controller
            .as_ref()
            .map_or(self.top_down, |c| c.grounded)
    }

    pub fn facing(&self) -> Vec2 {
        self.controller.as_ref().map_or(Vec2::X, |c| c.facing)
    }

    pub fn with_on_jumped(mut self, cb: impl FnMut(&mut Context<'_>) + 'static) -> Self {
        self.on_jumped = Some(Box::new(cb));
        self
    }

    pub fn with_on_landed(mut self, cb: impl FnMut(&mut Context<'_>, f32) + 'static) -> Self {
        self.on_landed = Some(Box::new(cb));
        self
    }

    fn sync_params_to_inner(&self, ctrl: &mut CharacterController2D) {
        ctrl.max_speed = self.max_speed;
        ctrl.acceleration = self.acceleration;
        ctrl.deceleration = self.deceleration;
        ctrl.turn_boost = self.turn_boost;
        ctrl.air_control = self.air_control;
        ctrl.jump_speed = self.jump_speed;
        ctrl.coyote_time = self.coyote_time;
        ctrl.jump_buffer = self.jump_buffer;
        ctrl.fall_gravity = self.fall_gravity;
        ctrl.short_hop_gravity = self.short_hop_gravity;
        ctrl.max_fall_speed = self.max_fall_speed;
        ctrl.move_input = self.move_input;
        ctrl.holding_jump = self.holding_jump;
    }
}

impl Component for CharacterControllerComponent2D {
    fn active_changed(&mut self, _owner: EntityId, resources: &mut Resources, active: bool) {
        let Some(ctrl) = self.controller.as_ref() else {
            return;
        };
        if let Some(physics) = resources.get_mut::<PhysicsWorld2D>() {
            physics.world.set_body_enabled(ctrl.body, active);
        }
    }

    fn initialize(&mut self, ctx: &mut Context<'_>) {
        let pos = ctx.world_position();
        let physics = ctx.resources.get_or_default::<PhysicsWorld2D>();
        let mut ctrl =
            CharacterController2D::new(&mut physics.world, pos, self.size, self.top_down);
        if let Some(b) = physics.world.body_mut(ctrl.body) {
            b.set_mass(self.mass.max(0.001));
            b.set_filter(self.filter);
        }
        self.sync_params_to_inner(&mut ctrl);
        if self.jump_queued {
            ctrl.jump();
            self.jump_queued = false;
        }
        physics.link_body_with_sync(ctrl.body, ctx.entity, Vec2::ZERO, true);
        self.controller = Some(ctrl);
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(mut ctrl) = self.controller.take() else {
            return;
        };
        if let Some(physics) = ctx.resources.get_mut::<PhysicsWorld2D>() {
            self.sync_params_to_inner(&mut ctrl);
            if self.jump_queued {
                ctrl.jump();
                self.jump_queued = false;
            }
            if physics.auto_step {
                PhysicsWorld2D::schedule(ctx.commands, dt, 1, false);
            }
            if self.driven.is_none() {
                ctrl.update(&mut physics.world, dt);
            }
        }
        let events: Vec<CharacterEvent2D> = ctrl.drain_events().collect();
        self.controller = Some(ctrl);

        for ev in events {
            ctx.commands.send(ctx.entity, ev);
            match ev {
                CharacterEvent2D::Jumped => {
                    if let Some(cb) = self.on_jumped.as_mut() {
                        cb(ctx);
                    }
                }
                CharacterEvent2D::Landed { fall_speed } => {
                    if let Some(cb) = self.on_landed.as_mut() {
                        cb(ctx, fall_speed);
                    }
                }
            }
        }
    }

    fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        // The step has put a driven one in its place, and since then a script may have moved it.
        let Some(ctrl) = self.controller.as_ref().filter(|_| self.driven.is_none()) else {
            return;
        };
        let Some(physics) = ctx.resources.get::<PhysicsWorld2D>() else {
            return;
        };
        if let Some(b) = physics.world.body(ctrl.body) {
            let pos = b.position();
            ctx.transform.position = ctx
                .parent_transform()
                .filter(|_| ctx.transform.inherit_parent)
                .map_or(pos, |p| p.inverse_transform_point(pos));
        }
    }

    fn removed(&mut self, _owner: EntityId, resources: &mut Resources) {
        let Some(ctrl) = self.controller.take() else {
            return;
        };
        if let Some(physics) = resources.get_mut::<PhysicsWorld2D>() {
            physics.unlink_body(ctrl.body);
            physics.world.remove_body(ctrl.body);
        }
    }
}

/// Steps the physics world in `fixed_update` and schedules post-step transform sync +
/// `ContactEvent` dispatch via [`PhysicsWorld2D::flush_step`]. Add once to a scene.
#[derive(Debug, Default)]
pub struct PhysicsStep2D {
    pub accumulator: f32,
    pub fixed_dt: f32,
}

impl PhysicsStep2D {
    pub fn new(fixed_dt: f32) -> Self {
        Self {
            accumulator: 0.0,
            fixed_dt: fixed_dt.max(1.0 / 240.0),
        }
    }
}

impl Component for PhysicsStep2D {
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !ctx.resources.contains::<PhysicsWorld2D>() {
            return;
        }
        if self.fixed_dt > 0.0 {
            self.accumulator += dt.max(0.0);
            let mut steps = 0;
            while self.accumulator >= self.fixed_dt && steps < 8 {
                self.accumulator -= self.fixed_dt;
                steps += 1;
            }
            PhysicsWorld2D::schedule(ctx.commands, self.fixed_dt, steps, true);
        } else {
            PhysicsWorld2D::schedule(ctx.commands, dt, 1, true);
        }
    }
}

/// Debug draws physics colliders and contact points into a Canvas frame.
#[derive(Debug, Clone)]
pub struct PhysicsDebugDraw2D {
    pub camera: Camera2D,
    pub viewport: Rect,
    pub color_solid: Color,
    pub color_sensor: Color,
    pub color_contact: Color,
    pub line_width: f32,
}

impl PhysicsDebugDraw2D {
    pub fn new(camera: Camera2D, viewport: Rect) -> Self {
        Self {
            camera,
            viewport,
            color_solid: Color::rgb(0.2, 0.9, 0.4),
            color_sensor: Color::rgb(0.9, 0.8, 0.2),
            color_contact: Color::rgb(1.0, 0.2, 0.2),
            line_width: 1.0,
        }
    }
}

impl Component for PhysicsDebugDraw2D {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        let Some(canvas) = ctx.frame.downcast_mut::<Canvas>() else {
            return;
        };
        let Some(physics) = ctx.resources.get::<PhysicsWorld2D>() else {
            return;
        };
        let matrix = self.camera.transform(self.viewport);
        canvas.transformed(matrix, |c| {
            for body in physics.world.bodies() {
                for &ch in body.colliders() {
                    let Some(col) = physics.world.collider(ch) else {
                        continue;
                    };
                    let color = match col.role() {
                        ColliderRole::Sensor => self.color_sensor,
                        ColliderRole::Solid | ColliderRole::Particle => self.color_solid,
                    };
                    draw_shape(c, col.shape(), body.position(), self.line_width, color);
                }
            }
            // contact points
            for ev in physics.events() {
                c.circle(
                    ev.contact.point,
                    self.line_width.max(1.5),
                    self.color_contact,
                );
            }
        });
    }
}

fn draw_shape(
    canvas: &mut Canvas,
    shape: &ColliderShape,
    body_pos: Vec2,
    width: f32,
    color: Color,
) {
    match shape {
        ColliderShape::Rectangle { min, max } => {
            let rect = Rect::new(
                body_pos.x + min.x,
                body_pos.y + min.y,
                max.x - min.x,
                max.y - min.y,
            );
            canvas.stroke_rect(rect, 0.0, width, color);
        }
        ColliderShape::Circle { center, radius } => {
            let c = body_pos + *center;
            let r = *radius;
            let mut pts = Vec::with_capacity(33);
            for i in 0..=32 {
                let a = (i as f32 / 32.0) * std::f32::consts::TAU;
                pts.push(c + Vec2::new(a.cos() * r, a.sin() * r));
            }
            canvas.polyline(&pts, width, color);
        }
        ColliderShape::Polygon { vertices, .. } => {
            let mut pts: Vec<Vec2> = vertices.iter().map(|v| body_pos + *v).collect();
            if let Some(first) = pts.first().copied() {
                pts.push(first);
            }
            canvas.polyline(&pts, width, color);
        }
        ColliderShape::Capsule { a, b, radius } => {
            let a = body_pos + *a;
            let b = body_pos + *b;
            draw_circle_outline(canvas, a, *radius, width, color);
            draw_circle_outline(canvas, b, *radius, width, color);
            let ab = b - a;
            let len = ab.length();
            if len > 1e-4 {
                let perp = Vec2::new(-ab.y / len * *radius, ab.x / len * *radius);
                canvas.line(a + perp, b + perp, width, color);
                canvas.line(a - perp, b - perp, width, color);
            }
        }
        ColliderShape::Edge {
            vertices, closed, ..
        } => {
            let mut pts: Vec<Vec2> = vertices.iter().map(|v| body_pos + *v).collect();
            if *closed {
                if let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
            }
            canvas.polyline(&pts, width, color);
        }
        ColliderShape::Outline { points } => {
            let count = points.len() & !1;
            let mut i = 0;
            while i + 1 < count {
                canvas.line(body_pos + points[i], body_pos + points[i + 1], width, color);
                i += 2;
            }
        }
    }
}

fn draw_circle_outline(canvas: &mut Canvas, center: Vec2, radius: f32, width: f32, color: Color) {
    let mut pts = Vec::with_capacity(33);
    for i in 0..=32 {
        let a = (i as f32 / 32.0) * std::f32::consts::TAU;
        pts.push(center + Vec2::new(a.cos() * radius, a.sin() * radius));
    }
    canvas.polyline(&pts, width, color);
}

pub fn draw_particle_group(canvas: &mut Canvas, group: &ParticleGroup, radius: f32, color: Color) {
    for p in group.particles() {
        canvas.circle(p.position, radius.max(0.5), color);
    }
}

pub fn draw_fluid_group(
    canvas: &mut Canvas,
    group: &FluidParticleGroup,
    radius: f32,
    color: Color,
) {
    for p in group.particles() {
        canvas.circle(p.position, radius.max(0.5), color);
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::*;

    #[test]
    fn a_wall_that_stands_still_is_no_new_map_for_the_particles() {
        let mut scene = SceneWorld::new();
        let wall = scene.spawn("wall");
        scene.add(wall, RigidBody2D::new(BodyKind::Static).with_rectangle(Vec2::ONE));
        let tick = |scene: &mut SceneWorld| {
            scene.fixed_update(1. / 60.);
            let physics = scene.resources.get::<PhysicsWorld2D>().unwrap();
            let body = scene.get::<RigidBody2D>(wall).unwrap().body.unwrap();
            (physics.world.static_version(), physics.world.body(body).unwrap().position())
        };
        tick(&mut scene);
        let before = tick(&mut scene);
        assert_eq!([(); 3].map(|_| tick(&mut scene)), [before; 3]);
        scene.entity_mut(wall).unwrap().transform_mut().position.x = 5.;
        let after = tick(&mut scene);
        assert_eq!((after.0 != before.0, after.1), (true, Vec2::new(5., 0.)));
    }

    #[test]
    fn manual_step_opt_out_and_body_removal() {
        let mut scene = SceneWorld::new();
        let id = scene.spawn("manual");
        scene.add(
            id,
            RigidBody2D::new(BodyKind::Dynamic).with_gravity_scale(0.),
        );
        scene.initialize_all();
        let handle = scene.get::<RigidBody2D>(id).unwrap().body.unwrap();
        let physics = scene.resources.get_mut::<PhysicsWorld2D>().unwrap();
        physics.auto_step = false;
        physics
            .world
            .body_mut(handle)
            .unwrap()
            .set_velocity(Vec2::X * 60.);
        physics.step(1. / 60.);
        PhysicsWorld2D::flush_step(&mut scene);
        scene.fixed_update(1. / 60.);
        assert!((scene.transform(id).unwrap().position.x - 1.).abs() < 1e-4);
        scene.destroy(id);
        assert!(
            scene
                .resources
                .get::<PhysicsWorld2D>()
                .unwrap()
                .world
                .body(handle)
                .is_none()
        );
    }

    #[test]
    fn automatic_and_explicit_cadence_integrate_once() {
        for explicit in [0, 1, 2] {
            let mut scene = SceneWorld::new();
            let id = scene.spawn("body");
            scene.add(
                id,
                RigidBody2D::new(BodyKind::Dynamic).with_gravity_scale(0.),
            );
            for _ in 0..explicit {
                scene.add(id, PhysicsStep2D::default());
            }
            scene.initialize_all();
            let handle = scene.get::<RigidBody2D>(id).unwrap().body.unwrap();
            let physics = scene.resources.get_mut::<PhysicsWorld2D>().unwrap();
            physics
                .world
                .body_mut(handle)
                .unwrap()
                .set_velocity(Vec2::X * 60.);
            scene.fixed_update(1. / 60.);
            assert!((scene.transform(id).unwrap().position.x - 1.).abs() < 1e-4);
        }
    }

    #[test]
    fn zero_substeps_suppress_auto_and_removal_restores_it() {
        let mut scene = SceneWorld::new();
        let id = scene.spawn("body");
        let step = scene.add(id, PhysicsStep2D::new(1. / 30.)).unwrap();
        scene.add(
            id,
            RigidBody2D::new(BodyKind::Dynamic).with_gravity_scale(0.),
        );
        scene.initialize_all();
        let handle = scene.get::<RigidBody2D>(id).unwrap().body.unwrap();
        let physics = scene.resources.get_mut::<PhysicsWorld2D>().unwrap();
        physics
            .world
            .body_mut(handle)
            .unwrap()
            .set_velocity(Vec2::X * 60.);
        scene.fixed_update(1. / 60.);
        assert_eq!(scene.transform(id).unwrap().position.x, 0.);
        scene.fixed_update(1. / 60.);
        assert!((scene.transform(id).unwrap().position.x - 2.).abs() < 1e-4);
        scene.remove(step);
        scene.fixed_update(1. / 60.);
        assert!((scene.transform(id).unwrap().position.x - 3.).abs() < 1e-4);
    }
}


/// Installs codecs for the deterministic CPU physics world and its stock body components.
/// Callbacks and live GPU feeds are rejected explicitly since they are external state.
pub fn register_snapshot_codecs(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.resource_into("horizon.physics-world-2d/3", |value: &PhysicsWorld2D, out| {
        value.world.validate_snapshot()?;
        crate::kept::encode(value, &value.world, out)
    }, |bytes| {
        let mut value: PhysicsWorld2D = decode_snapshot_state(bytes)?;
        value.world.restore_caches();
        Ok(value)
    })?;
    codecs.component("horizon.rigid-body-2d/1", |value: &RigidBody2D| {
        if value.on_collision_enter.is_some() || value.on_collision_stay.is_some()
            || value.on_collision_exit.is_some() || value.on_trigger_enter.is_some()
            || value.on_trigger_stay.is_some() || value.on_trigger_exit.is_some()
        {
            return Err("rigid body has external contact callbacks".into());
        }
        encode_snapshot_state(value)
    }, decode_snapshot_state::<RigidBody2D>)?;
    codecs.component("horizon.character-body-2d/2", |value: &CharacterControllerComponent2D| {
        if value.on_jumped.is_some() || value.on_landed.is_some()
            || value.controller.as_ref().is_some_and(CharacterController2D::has_snapshot_callbacks)
        {
            return Err("character body has external movement callbacks".into());
        }
        encode_snapshot_state(value)
    }, decode_snapshot_state::<CharacterControllerComponent2D>)?;
    Ok(())
}
