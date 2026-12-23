//! Joints between two bodies, or a body and the world: doors, wheels, chains, lifts.

use std::f32::consts::PI;

use glam::{Quat, Vec3};
use horizon_scene::{EntityId, World};
use rapier3d::dynamics::{
    GenericJoint, GenericJointBuilder, ImpulseJointHandle, JointAxesMask, JointAxis, RigidBodyBuilder, RigidBodyHandle,
};
use rapier3d::math::Pose;
use serde::{Deserialize, Serialize};

use crate::convert::pose;
use crate::solver::{Kind, State};
use crate::sync::active;

/// What a joint leaves free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointKind3D {
    /// Turning about the axis, as a door does.
    #[default]
    Hinge,
    /// Turning any way about the anchor.
    Ball,
    /// Going along the axis, as a drawer or a lift does.
    Slider,
    /// Nothing.
    Fixed,
}

/// Holds the body beside it to another one, or to the world. How the two stand when the joint is made is how it holds
/// them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint3D {
    /// What it leaves free: turning about the axis, turning any way, going along the axis, or nothing.
    pub kind: JointKind3D,
    /// The name of the entity it is held to. Without one it is the next body above in the scene, or else the world.
    pub to: String,
    /// Where the joint is, seen from its own entity.
    pub anchor: Vec3,
    /// What a hinge turns about and a slider goes along, seen from its own entity.
    pub axis: Vec3,
    /// Whether `min` and `max` count.
    pub limited: bool,
    /// One end of what is allowed: of a hinge in degrees, of a slider in metres, from where it stood at first.
    pub min: f32,
    /// The other end of what is allowed, in the same measure.
    pub max: f32,
    /// What the motor of a hinge or slider goes for: degrees or metres a second.
    pub motor_speed: f32,
    /// The most the motor pushes with, in newtons or newton metres. Without any there is no motor.
    pub motor_force: f32,
    /// How strongly a hinge or slider goes back to where it stood at first, for each radian or metre.
    pub spring: f32,
    /// How strongly that is slowed down.
    pub damping: f32,
    /// Whether the two bodies can hit each other.
    pub collide: bool,
}

impl Default for Joint3D {
    fn default() -> Self {
        Self {
            kind: JointKind3D::Hinge,
            to: String::new(),
            anchor: Vec3::ZERO,
            axis: Vec3::Y,
            limited: false,
            min: -90.0,
            max: 90.0,
            motor_speed: 0.0,
            motor_force: 0.0,
            spring: 0.0,
            damping: 0.0,
            collide: false,
        }
    }
}

impl Joint3D {
    /// Whether the two bodies stay held where they are when this takes the place of `old`.
    fn holds_as(&self, old: &Self) -> bool {
        (self.kind, &self.to, self.anchor, self.axis) == (old.kind, &old.to, old.anchor, old.axis)
    }

    fn build(&self, frames: (Pose, Pose)) -> GenericJoint {
        let locked = match self.kind {
            JointKind3D::Hinge => JointAxesMask::LOCKED_REVOLUTE_AXES,
            JointKind3D::Ball => JointAxesMask::LOCKED_SPHERICAL_AXES,
            JointKind3D::Slider => JointAxesMask::LOCKED_PRISMATIC_AXES,
            JointKind3D::Fixed => JointAxesMask::LOCKED_FIXED_AXES,
        };
        let mut joint = GenericJointBuilder::new(locked)
            .local_frame1(frames.0)
            .local_frame2(frames.1)
            .contacts_enabled(self.collide)
            .build();
        // Degrees for people, radians for the solver.
        let (axis, unit) = match self.kind {
            JointKind3D::Hinge => (JointAxis::AngX, PI / 180.0),
            JointKind3D::Slider => (JointAxis::LinX, 1.0),
            JointKind3D::Ball | JointKind3D::Fixed => return joint,
        };
        if self.limited {
            let (min, max) = (self.min.min(self.max), self.max.max(self.min));
            joint.set_limits(axis, [min * unit, max * unit]);
        }
        if self.motor_force > 0.0 {
            // It goes at its speed whatever hangs on it, as far as its force allows.
            joint.set_motor_velocity(axis, self.motor_speed * unit, 1e4);
            joint.set_motor_max_force(axis, self.motor_force);
        } else if self.spring > 0.0 || self.damping > 0.0 {
            joint.set_motor_position(axis, 0.0, self.spring.max(0.0), self.damping.max(0.0));
        }
        joint
    }
}

/// A joint as the solver has it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Held {
    component: Joint3D,
    handle: ImpulseJointHandle,
    own: RigidBodyHandle,
    other: RigidBodyHandle,
    /// The entity of the other body. None for the world.
    to: Option<EntityId>,
    /// The joint seen from the other body and from its own.
    frames: (Pose, Pose),
}

impl State {
    /// Makes, changes and lets go of the joints. Every body of the world is up to date by now.
    pub(crate) fn sync_joints(&mut self, world: &World, ids: &mut Vec<EntityId>) {
        ids.clear();
        ids.extend(self.records.iter().filter(|(_, r)| r.joint.is_some()).map(|(id, _)| *id));
        ids.append(&mut self.joined);
        ids.sort_unstable();
        ids.dedup();
        for id in ids.drain(..) {
            // A body that is moved by hand from now on isn't held.
            let dynamic = self.records.get(&id).is_some_and(|record| record.kind == Kind::Dynamic);
            let wanted = world.entity(id).filter(|_| dynamic).and_then(|entity| active::<Joint3D>(world, entity));
            let held = self.records.get_mut(&id).and_then(|record| record.joint.take());
            let next = match (wanted, held) {
                (None, None) => continue,
                (None, Some(held)) => {
                    self.let_go(held);
                    continue;
                }
                (Some(wanted), Some(held)) if wanted.holds_as(&held.component) && self.still_holds(id, &held) => {
                    Some(self.adjust(held, wanted))
                }
                (Some(wanted), held) => {
                    if let Some(held) = held {
                        self.let_go(held);
                    }
                    self.hold(world, id, wanted)
                }
            };
            if let Some(record) = self.records.get_mut(&id) {
                record.joint = next;
            }
        }
    }

    /// Whether both bodies are still the ones it was made for.
    fn still_holds(&self, id: EntityId, held: &Held) -> bool {
        let body = |id: &EntityId| self.records.get(id).and_then(|record| record.body);
        self.sim.joints.contains(held.handle)
            && body(&id) == Some(held.own)
            && held.to.is_none_or(|to| body(&to) == Some(held.other))
    }

    fn adjust(&mut self, mut held: Held, wanted: &Joint3D) -> Held {
        if held.component != *wanted {
            if let Some(joint) = self.sim.joints.get_mut(held.handle, true) {
                joint.data = wanted.build(held.frames);
            }
            held.component = wanted.clone();
        }
        held
    }

    pub(crate) fn let_go(&mut self, held: Held) {
        self.sim.joints.remove(held.handle, true);
        if held.to.is_none() {
            // The body that stood for the world here.
            let sim = &mut self.sim;
            let (joints, multibodies) = (&mut sim.joints, &mut sim.multibodies);
            sim.bodies.remove(held.other, &mut sim.islands, &mut sim.colliders, joints, multibodies, &mut sim.soft, true);
        }
    }

    fn hold(&mut self, world: &World, id: EntityId, wanted: &Joint3D) -> Option<Held> {
        let record = self.records.get(&id)?;
        let (own, place) = (record.body?, record.place);
        let named = (!wanted.to.is_empty()).then(|| find(world, id, &wanted.to));
        if let Some(None) = named {
            // Asked again in every tick, since the other one may come later. It is said once.
            if self.unheld.insert(id) {
                let name = world.entity(id).map_or("", |entity| entity.name.as_str());
                let message = format!("The joint of '{name}' is held to '{}', and nothing has that name.", wanted.to);
                self.problems.push(crate::Problem3D { entity: id, message });
            }
            return None;
        }
        self.unheld.remove(&id);
        let has_body = |id: &EntityId| self.records.get(id).is_some_and(|r| r.body.is_some());
        let to = match named.flatten() {
            Some(named) => Some(named).filter(|named| *named != id && has_body(named)),
            None => record.ancestors.iter().copied().find(has_body),
        };
        let other = to.and_then(|to| self.records.get(&to)).and_then(|record| Some((record.body?, record.place.pose())));
        let (other, stands) = other.unwrap_or_else(|| {
            // Something that never moves stands for the world. Rapier only joins bodies.
            (self.sim.bodies.insert(RigidBodyBuilder::fixed()), Pose::IDENTITY)
        });
        let axis = wanted.axis.try_normalize().unwrap_or(Vec3::Y);
        let seen_from_own = pose(wanted.anchor * place.scale, Quat::from_rotation_arc(Vec3::X, axis));
        let frames = (stands.inverse() * place.pose() * seen_from_own, seen_from_own);
        let handle = self.sim.joints.insert(other, own, wanted.build(frames), true);
        Some(Held { component: wanted.clone(), handle, own, other, to, frames })
    }
}

/// The entity a joint names: one beside it first, then any.
fn find(world: &World, id: EntityId, name: &str) -> Option<EntityId> {
    let beside = match world.parent_of(id).flatten() {
        Some(parent) => world.children_of(parent).unwrap_or_default(),
        None => world.roots(),
    };
    let named = |id: &EntityId| world.entity(*id).is_some_and(|entity| entity.name == name);
    beside.iter().copied().find(named).or_else(|| world.find(name))
}
