use glam::Vec2;

use crate::body::{BodyHandle, BodyKind};
use crate::shape::{ColliderHandle, ColliderRole, ColliderShape};
use crate::world::PhysicsWorld;

#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum CharacterEvent2D {
    Jumped,
    Landed { fall_speed: f32 },
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct CharacterController2D {
    pub body: BodyHandle,
    pub collider: ColliderHandle,
    pub feet_sensor: Option<ColliderHandle>,
    pub top_down: bool,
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
    pub max_fall_speed: f32,
    pub move_input: Vec2,
    pub holding_jump: bool,
    pub grounded: bool,
    pub facing: Vec2,
    since_grounded: f32,
    jump_wanted: f32,
    fall_speed: f32,
    events: Vec<CharacterEvent2D>,
    #[serde(skip)]
    on_jumped: Option<Box<dyn FnMut()>>,
    #[serde(skip)]
    on_landed: Option<Box<dyn FnMut(f32)>>,
}

impl CharacterController2D {
    pub(crate) fn has_snapshot_callbacks(&self) -> bool {
        self.on_jumped.is_some() || self.on_landed.is_some()
    }

    pub fn new(world: &mut PhysicsWorld, position: Vec2, size: Vec2, top_down: bool) -> Self {
        let body = world.create_body(BodyKind::Dynamic, position);
        if let Some(b) = world.body_mut(body) {
            b.material.restitution = 0.0;
            b.character_contacts = true;
        }
        let corner = if top_down {
            -size * 0.5
        } else {
            Vec2::new(-size.x * 0.5, 0.0)
        };
        let collider = world
            .add_collider(
                body,
                ColliderShape::rectangle(corner, size),
                ColliderRole::Solid,
                "character",
                false,
            )
            .expect("body exists");
        let feet_sensor = if top_down {
            None
        } else {
            let feet = ColliderShape::rectangle(
                Vec2::new(corner.x + 1.0, -1.0),
                Vec2::new((size.x - 2.0).max(0.5), 1.5),
            );
            Some(
                world
                    .add_collider(body, feet, ColliderRole::Sensor, "feet", false)
                    .expect("body exists"),
            )
        };
        Self {
            body,
            collider,
            feet_sensor,
            top_down,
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
            max_fall_speed: 420.0,
            move_input: Vec2::ZERO,
            holding_jump: true,
            grounded: top_down,
            facing: Vec2::X,
            since_grounded: f32::MAX,
            jump_wanted: 0.0,
            fall_speed: 0.0,
            events: Vec::new(),
            on_jumped: None,
            on_landed: None,
        }
    }

    pub fn with_on_jumped(mut self, f: impl FnMut() + 'static) -> Self {
        self.on_jumped = Some(Box::new(f));
        self
    }

    pub fn with_on_landed(mut self, f: impl FnMut(f32) + 'static) -> Self {
        self.on_landed = Some(Box::new(f));
        self
    }

    pub fn set_on_jumped(&mut self, f: impl FnMut() + 'static) {
        self.on_jumped = Some(Box::new(f));
    }

    pub fn set_on_landed(&mut self, f: impl FnMut(f32) + 'static) {
        self.on_landed = Some(Box::new(f));
    }

    pub fn events(&self) -> &[CharacterEvent2D] {
        &self.events
    }

    pub fn drain_events(&mut self) -> std::vec::Drain<'_, CharacterEvent2D> {
        self.events.drain(..)
    }

    pub fn jump(&mut self) {
        self.jump_wanted = self.jump_buffer.max(0.0001);
    }

    pub fn teleport(&mut self, world: &mut PhysicsWorld, position: Vec2) {
        if let Some(b) = world.body_mut(self.body) {
            b.position = position;
            b.velocity = Vec2::ZERO;
            b.force = Vec2::ZERO;
        }
    }

    /// Takes them out of the world, for when they are done with (C# `Leave`). The body, its box and
    /// its feet are gone, `update` does nothing from here on.
    pub fn leave(&mut self, world: &mut PhysicsWorld) -> bool {
        world.remove_body(self.body)
    }

    pub fn push(&mut self, world: &mut PhysicsWorld, velocity: Vec2) {
        if let Some(b) = world.body_mut(self.body) {
            let mass = b.mass;
            b.apply_impulse(velocity * mass);
        }
    }

    pub fn update(&mut self, world: &mut PhysicsWorld, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        if self.top_down {
            self.steer_top_down(world, dt);
        } else {
            self.steer_side(world, dt);
        }
    }

    fn steer_top_down(&mut self, world: &mut PhysicsWorld, dt: f32) {
        let Some(body) = world.body(self.body).cloned() else {
            return;
        };
        let mut mv = self.move_input;
        if mv.length_squared() > 1.0 {
            mv = mv.normalize();
        }
        let steering = mv.length_squared() > 0.0001;
        if steering {
            self.facing = mv.normalize();
        }
        let wanted = mv * self.max_speed;
        let rate = if !steering {
            self.deceleration
        } else if body.velocity.dot(wanted) < 0.0 {
            self.acceleration * self.turn_boost
        } else {
            self.acceleration
        };
        let mut change = wanted - body.velocity;
        // Below zero it would run away from where it is steered.
        let most = rate.max(0.0) * dt;
        let asked = change.length();
        if asked > most {
            change *= most / asked;
        }
        if let Some(b) = world.body_mut(self.body) {
            let mass = b.mass;
            b.apply_force(change * (mass / dt));
        }
        self.grounded = true;
    }

    fn steer_side(&mut self, world: &mut PhysicsWorld, dt: f32) {
        let Some(body) = world.body(self.body).cloned() else {
            return;
        };
        let was_grounded = self.grounded;
        let feet_touching = self
            .feet_sensor
            .and_then(|h| world.collider(h))
            .map(|c| c.is_touching)
            .unwrap_or(false);
        self.grounded = feet_touching && body.velocity.y <= 0.01;
        if self.grounded {
            self.since_grounded = 0.0;
            if !was_grounded {
                let impact = self.fall_speed;
                self.events
                    .push(CharacterEvent2D::Landed { fall_speed: impact });
                if let Some(cb) = self.on_landed.as_mut() {
                    cb(impact);
                }
            }
            self.fall_speed = 0.0;
        } else {
            if self.since_grounded < f32::MAX {
                self.since_grounded += dt;
            }
            self.fall_speed = 0.0f32.max(-body.velocity.y);
        }
        let mass = body.mass;
        // The speed the rest of the step goes by, the jump below changes it like C#'s local copy
        let mut velocity = body.velocity;
        let mut force = Vec2::ZERO;

        let mv = self.move_input.x.clamp(-1.0, 1.0);
        let steering = mv.abs() > 0.01;
        if steering {
            self.facing = Vec2::new(mv.signum(), 0.0);
        }
        let wanted = mv * self.max_speed;
        let mut rate = if !steering {
            self.deceleration
        } else if body.velocity.x * wanted < 0.0 {
            self.acceleration * self.turn_boost
        } else {
            self.acceleration
        };
        if !self.grounded {
            rate *= self.air_control;
        }
        // Below zero it would have no least and no most.
        let most = rate.max(0.0) * dt;
        force.x = mass * (wanted - body.velocity.x).clamp(-most, most) / dt;

        if self.jump_wanted > 0.0 {
            if self.since_grounded <= self.coyote_time {
                if let Some(b) = world.body_mut(self.body) {
                    let vy = b.velocity.y;
                    b.apply_impulse(Vec2::new(0.0, (self.jump_speed - vy) * mass));
                    b.velocity.y = self.jump_speed;
                }
                velocity.y = self.jump_speed;
                self.jump_wanted = 0.0;
                self.since_grounded = f32::MAX;
                self.grounded = false;
                self.events.push(CharacterEvent2D::Jumped);
                if let Some(cb) = self.on_jumped.as_mut() {
                    cb();
                }
            } else {
                self.jump_wanted -= dt;
            }
        }

        let gravity = world.gravity();
        if !self.grounded && gravity != Vec2::ZERO {
            let down = gravity.normalize_or_zero();
            let falling = velocity.dot(down);
            let times = if falling > 0.0 {
                self.fall_gravity
            } else if !self.holding_jump {
                self.short_hop_gravity
            } else {
                1.0
            };
            force += gravity * (mass * (times.max(1.0) - 1.0));
            if self.max_fall_speed > 0.0 && falling > self.max_fall_speed {
                force -= down * (mass * (falling - self.max_fall_speed) / dt);
            }
        }

        if let Some(b) = world.body_mut(self.body) {
            b.apply_force(force);
        }
    }
}
