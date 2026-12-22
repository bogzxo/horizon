use glam::Vec2;

use crate::body::{BodyHandle, BodyKind};
use crate::world::PhysicsWorld;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JointHandle {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointKind {
    Distance,
    Spring,
    Weld,
    Revolute,
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Joint {
    Distance(DistanceJoint2D),
    Spring(SpringJoint2D),
    Weld(WeldJoint2D),
    Revolute(RevoluteJoint2D),
}

impl Joint {
    pub fn kind(&self) -> JointKind {
        match self {
            Self::Distance(_) => JointKind::Distance,
            Self::Spring(_) => JointKind::Spring,
            Self::Weld(_) => JointKind::Weld,
            Self::Revolute(_) => JointKind::Revolute,
        }
    }

    /// The bodies the joint holds together, the second is `None` for a joint anchored in the world.
    pub fn bodies(&self) -> (BodyHandle, Option<BodyHandle>) {
        match self {
            Self::Distance(j) => (j.body_a, j.body_b),
            Self::Spring(j) => (j.body_a, j.body_b),
            Self::Weld(j) => (j.body_a, Some(j.body_b)),
            Self::Revolute(j) => (j.body_a, j.body_b),
        }
    }

    pub fn involves(&self, body: BodyHandle) -> bool {
        match self {
            Self::Distance(j) => j.body_a == body || j.body_b == Some(body),
            Self::Spring(j) => j.body_a == body || j.body_b == Some(body),
            Self::Weld(j) => j.body_a == body || j.body_b == body,
            Self::Revolute(j) => j.body_a == body || j.body_b == Some(body),
        }
    }

    pub fn solve(&self, world: &mut PhysicsWorld, dt: f32) {
        match self.clone() {
            Self::Distance(j) => j.solve(world, dt),
            Self::Spring(j) => j.solve(world, dt),
            Self::Weld(j) => j.solve(world, dt),
            Self::Revolute(j) => j.solve(world, dt),
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct DistanceJoint2D {
    pub enabled: bool,
    pub body_a: BodyHandle,
    pub body_b: Option<BodyHandle>,
    pub anchor_a: Vec2,
    pub anchor_b: Vec2,
    pub distance: f32,
    pub compliance: f32,
}

impl DistanceJoint2D {
    pub fn new(body_a: BodyHandle, body_b: Option<BodyHandle>, distance: f32) -> Self {
        Self {
            enabled: true,
            body_a,
            body_b,
            anchor_a: Vec2::ZERO,
            anchor_b: Vec2::ZERO,
            distance: distance.max(0.0),
            compliance: 0.0,
        }
    }

    pub fn solve(&self, world: &mut PhysicsWorld, dt: f32) {
        if !self.enabled || dt <= 0.0 {
            return;
        }
        let Some(a) = world.body(self.body_a).cloned() else {
            return;
        };
        let b = self.body_b.and_then(|h| world.body(h).cloned());
        let inv_a = if a.kind == BodyKind::Dynamic {
            a.inverse_mass()
        } else {
            0.0
        };
        let inv_b = b
            .as_ref()
            .map(|bb| {
                if bb.kind == BodyKind::Dynamic {
                    bb.inverse_mass()
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        let inv_sum = inv_a + inv_b;
        if inv_sum <= 0.0 {
            return;
        }
        let world_a = a.position + self.anchor_a;
        let world_b = b
            .as_ref()
            .map(|bb| bb.position + self.anchor_b)
            .unwrap_or(self.anchor_b);
        let delta = world_b - world_a;
        let len = delta.length();
        if len <= 1e-6 {
            return;
        }
        let error = len - self.distance;
        if error.abs() <= 1e-5 {
            return;
        }
        let dir = delta / len;
        let stiffness = if self.compliance > 0.0 {
            1.0 / (1.0 + self.compliance / (dt * dt))
        } else {
            1.0
        };
        let corr = error * stiffness / inv_sum;
        if inv_a > 0.0 {
            let move_a = dir * (corr * inv_a);
            if let Some(body) = world.body_mut(self.body_a) {
                body.position += move_a;
                body.velocity += move_a / dt;
            }
        }
        if let Some(bb) = self.body_b {
            if inv_b > 0.0 {
                let move_b = -dir * (corr * inv_b);
                if let Some(body) = world.body_mut(bb) {
                    body.position += move_b;
                    body.velocity += move_b / dt;
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpringJoint2D {
    pub enabled: bool,
    pub body_a: BodyHandle,
    pub body_b: Option<BodyHandle>,
    pub anchor_a: Vec2,
    pub anchor_b: Vec2,
    pub rest_length: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringJoint2D {
    pub fn new(body_a: BodyHandle, body_b: Option<BodyHandle>, rest_length: f32) -> Self {
        Self {
            enabled: true,
            body_a,
            body_b,
            anchor_a: Vec2::ZERO,
            anchor_b: Vec2::ZERO,
            rest_length: rest_length.max(0.0),
            stiffness: 80.0,
            damping: 6.0,
        }
    }
    pub fn solve(&self, world: &mut PhysicsWorld, dt: f32) {
        if !self.enabled || dt <= 0.0 {
            return;
        }
        let Some(a) = world.body(self.body_a).cloned() else {
            return;
        };
        let b = self.body_b.and_then(|h| world.body(h).cloned());
        let world_a = a.position + self.anchor_a;
        let world_b = b
            .as_ref()
            .map(|bb| bb.position + self.anchor_b)
            .unwrap_or(self.anchor_b);
        let delta = world_b - world_a;
        let len = delta.length();
        if len <= 1e-6 {
            return;
        }
        let dir = delta / len;
        let stretch = len - self.rest_length;
        let rel_vel = b.as_ref().map(|bb| bb.velocity).unwrap_or(Vec2::ZERO) - a.velocity;
        let damping_force = rel_vel.dot(dir) * self.damping;
        let force = dir * (stretch * self.stiffness + damping_force);
        if a.kind == BodyKind::Dynamic {
            if let Some(body) = world.body_mut(self.body_a) {
                body.apply_impulse(force * dt);
            }
        }
        if let Some(bh) = self.body_b {
            if let Some(bb) = b.as_ref() {
                if bb.kind == BodyKind::Dynamic {
                    if let Some(body) = world.body_mut(bh) {
                        body.apply_impulse(-force * dt);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct WeldJoint2D {
    pub enabled: bool,
    pub body_a: BodyHandle,
    pub body_b: BodyHandle,
    pub relative_offset: Vec2,
}

impl WeldJoint2D {
    pub fn new(body_a: BodyHandle, body_b: BodyHandle, relative_offset: Vec2) -> Self {
        Self {
            enabled: true,
            body_a,
            body_b,
            relative_offset,
        }
    }
    pub fn solve(&self, world: &mut PhysicsWorld, dt: f32) {
        if !self.enabled || dt <= 0.0 {
            return;
        }
        let Some(a) = world.body(self.body_a).cloned() else {
            return;
        };
        let Some(b) = world.body(self.body_b).cloned() else {
            return;
        };
        let inv_a = if a.kind == BodyKind::Dynamic {
            a.inverse_mass()
        } else {
            0.0
        };
        let inv_b = if b.kind == BodyKind::Dynamic {
            b.inverse_mass()
        } else {
            0.0
        };
        let inv_sum = inv_a + inv_b;
        if inv_sum <= 0.0 {
            return;
        }
        let error = (b.position - a.position) - self.relative_offset;
        if error.length_squared() <= 1e-8 {
            return;
        }
        if inv_a > 0.0 {
            let move_a = error * (inv_a / inv_sum);
            if let Some(body) = world.body_mut(self.body_a) {
                body.position += move_a;
                body.velocity += move_a / dt;
            }
        }
        if inv_b > 0.0 {
            let move_b = -error * (inv_b / inv_sum);
            if let Some(body) = world.body_mut(self.body_b) {
                body.position += move_b;
                body.velocity += move_b / dt;
            }
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct RevoluteJoint2D {
    pub enabled: bool,
    pub body_a: BodyHandle,
    pub body_b: Option<BodyHandle>,
    pub world_pivot: Vec2,
    pub radius: f32,
    pub motor_angular_speed: f32,
}

impl RevoluteJoint2D {
    pub fn new(body_a: BodyHandle, world_pivot: Vec2, radius: f32) -> Self {
        Self {
            enabled: true,
            body_a,
            body_b: None,
            world_pivot,
            radius,
            motor_angular_speed: 0.0,
        }
    }
    pub fn solve(&self, world: &mut PhysicsWorld, dt: f32) {
        if !self.enabled || dt <= 0.0 {
            return;
        }
        let Some(a) = world.body(self.body_a).cloned() else {
            return;
        };
        if a.kind != BodyKind::Dynamic {
            return;
        }
        let pivot = if let Some(bh) = self.body_b {
            world
                .body(bh)
                .map(|b| b.position)
                .unwrap_or(self.world_pivot)
        } else {
            self.world_pivot
        };
        let radial = a.position - pivot;
        let len = radial.length();
        if len <= 1e-6 {
            return;
        }
        let n = radial / len;
        if let Some(body) = world.body_mut(self.body_a) {
            if self.radius > 0.0 {
                let target = pivot + n * self.radius;
                body.position = target;
                let v_rad = body.velocity.dot(n);
                body.velocity -= n * v_rad;
                if self.motor_angular_speed != 0.0 {
                    let tangent = Vec2::new(-n.y, n.x);
                    body.velocity = tangent * (self.motor_angular_speed * self.radius);
                }
            } else {
                body.position = pivot;
                body.velocity = Vec2::ZERO;
            }
        }
    }
}
