//! The part of a world that rapier holds, and how the world's bodies and colliders get into it.
//!
//! The world's own records are what the game reads and writes. [`Sim::sync`] brings over what changed in one.
//! Rapier moves the dynamic bodies. Bodies that stop flush, platforms and scenery are things it finds in place.

use glam::Vec2;
use rapier2d::dynamics::{
    CCDSolver, CoefficientCombineRule, ImpulseJointSet, IntegrationParameters, IslandManager, MultibodyJointSet,
    RigidBody, RigidBodyBuilder, RigidBodyHandle, RigidBodySet, RigidBodyType, SoftBodySet,
};
use rapier2d::geometry::{
    ActiveCollisionTypes, BroadPhaseBvh, ColliderBuilder, ColliderHandle as Handle, ColliderSet, ContactManifold, Group,
    InteractionGroups, InteractionTestMode, NarrowPhase, SolverFlags,
};
use rapier2d::parry::partitioning::Bvh;
use rapier2d::pipeline::{
    ActiveHooks, ContactModificationContext, PairFilterContext, PhysicsHooks, PhysicsPipeline,
};

use crate::body::{BodyKind, PhysicsBody};
use crate::geometry::{Part, Placed, parts, vec2, vector};
use crate::kept::List;
use crate::shape::{Collider, ColliderHandle, ColliderRole, ColliderShape};

/// Rapier's tolerances are for things about one unit big. A tile or a character is about ten.
const UNIT: f32 = 10.0;
/// A one way platform holds a body whose lower edge is at most this much under its top.
pub const ONE_WAY_TOLERANCE: f32 = 1.0;
/// Rapier leaves a body at rest with a speed of about nothing. Slower than this it isn't on its way up.
const RISING: f32 = 0.5;
/// Bodies that lie on each other move by less than this from step to step. They have come apart when it is more.
const PART: f32 = 0.05;

#[cfg(test)]
use crate::tests::in_rapier;
/// A test counts here what rapier allocates.
#[cfg(not(test))]
fn in_rapier<T>(run: impl FnOnce() -> T) -> T {
    run()
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Sim {
    pub islands: IslandManager,
    pub broad: BroadPhaseBvh,
    pub narrow: NarrowPhase,
    pub bodies: RigidBodySet,
    pub colliders: ColliderSet,
    // From here on nothing outlives a step.
    #[serde(skip)]
    joints: ImpulseJointSet,
    #[serde(skip)]
    multibodies: MultibodyJointSet,
    #[serde(skip)]
    soft: SoftBodySet,
    #[serde(skip)]
    ccd: CCDSolver,
    #[serde(skip)]
    pipeline: PhysicsPipeline,
    #[serde(skip)]
    parts: Vec<Part>,
    /// Bodies a platform has pushed in this step, with the platform. They get out of its way on their own.
    #[serde(skip)]
    pub pushed: Vec<(RigidBodyHandle, RigidBodyHandle)>,
    // What snapshots keep of the scenery, and the steps there have been, by which they tell whether it changed.
    #[serde(skip)]
    pub kept_bodies: List,
    #[serde(skip)]
    pub kept_colliders: List,
    #[serde(skip)]
    pub steps: u64,
}

fn index(handle: RigidBodyHandle) -> u32 {
    handle.0.into_raw_parts().0
}

fn params(dt: f32) -> IntegrationParameters {
    IntegrationParameters {
        dt,
        length_unit: UNIT,
        normalized_max_linear_velocity: f32::MAX,
        ..Default::default()
    }
}

/// Which collider of the world a collider of rapier's is, and whether it is one way.
fn tag(handle: ColliderHandle, one_way: bool) -> u128 {
    u128::from(handle.index) | u128::from(handle.generation) << 32 | u128::from(one_way) << 64
}

pub fn tagged(user_data: u128) -> ColliderHandle {
    ColliderHandle { index: user_data as u32, generation: (user_data >> 32) as u32 }
}

fn is_one_way(user_data: u128) -> bool {
    user_data >> 64 & 1 == 1
}

/// What the hooks have to know about a body.
fn body_tag(body: &PhysicsBody) -> u128 {
    u128::from(body.ignore_one_way) | u128::from(body.filter.group as u32) << 32
}

fn body_type(body: &PhysicsBody) -> RigidBodyType {
    match body.kind {
        BodyKind::Static => RigidBodyType::Fixed,
        BodyKind::Dynamic if !body.walks() => RigidBodyType::Dynamic,
        _ => RigidBodyType::KinematicPositionBased,
    }
}

impl Sim {
    pub fn bvh(&self) -> &Bvh {
        self.broad
            .as_query_pipeline(
                &rapier2d::parry::query::DefaultQueryDispatcher,
                &self.bodies,
                &self.colliders,
                Default::default(),
            )
            .bvh
    }

    /// A body to write to. Rapier puts it on a new list of what changed after every step.
    pub fn body_mut(&mut self, handle: RigidBodyHandle) -> Option<&mut RigidBody> {
        self.kept_bodies.wrote(index(handle), self.steps);
        in_rapier(|| self.bodies.get_mut(handle))
    }

    pub fn wake_all(&mut self) {
        self.kept_bodies.wrote_all(self.steps);
        for (_, body) in self.bodies.iter_mut() {
            body.wake_up(true);
        }
    }

    pub fn remove_body(&mut self, handle: RigidBodyHandle) {
        self.kept_bodies.wrote(index(handle), self.steps);
        for part in self.bodies.get(handle).into_iter().flat_map(|b| b.colliders()) {
            self.kept_colliders.wrote(part.0.into_raw_parts().0, self.steps);
        }
        let Self { islands, colliders, joints, multibodies, soft, .. } = self;
        self.bodies.remove(handle, islands, colliders, joints, multibodies, soft, true);
    }

    pub fn remove_parts(&mut self, parts: &mut Vec<Handle>) {
        for part in parts.drain(..) {
            self.kept_colliders.wrote(part.0.into_raw_parts().0, self.steps);
            if let Some(body) = self.colliders.get(part).and_then(|c| c.parent()) {
                self.kept_bodies.wrote(index(body), self.steps);
            }
            self.colliders.remove(part, &mut self.islands, &mut self.bodies, &mut self.soft, true);
        }
    }

    /// Brings a body and its place, speed and kind over.
    pub fn sync_body(&mut self, body: &mut PhysicsBody) {
        let (kind, at, velocity) = (body_type(body), vector(body.position), vector(body.velocity));
        let handle = *body.rapier.get_or_insert_with(|| {
            let mut new = RigidBodyBuilder::new(kind).translation(at).lock_rotations().build();
            // Slow is not still: only what goes less than half a unit a second for a while may sleep.
            new.activation_mut().normalized_linear_threshold = 0.05;
            // Bodies stop at what they would hit in the step, and not a step later inside it.
            new.set_soft_ccd_prediction(f32::MAX);
            self.bodies.insert(new)
        });
        self.kept_bodies.begin(index(handle), kind == RigidBodyType::Fixed, self.steps);
        // Its place, and whether it is there, go on to its parts in the step.
        for part in self.bodies.get(handle).into_iter().flat_map(|b| b.colliders()) {
            self.kept_colliders.wrote(part.0.into_raw_parts().0, self.steps);
        }
        let Some(rigid) = self.body_mut(handle) else { return };
        if rigid.body_type() != kind {
            rigid.set_body_type(kind, true);
        }
        if rigid.is_enabled() != body.enabled {
            rigid.set_enabled(body.enabled);
        }
        if rigid.user_data != body_tag(body) {
            rigid.user_data = body_tag(body);
            rigid.wake_up(true);
        }
        rigid.set_translation(at, true);
        if kind == RigidBodyType::Dynamic {
            rigid.set_linvel(velocity, true);
            rigid.set_gravity_scale(body.gravity_scale, true);
            rigid.set_linear_damping(body.material.linear_drag.max(0.0));
            rigid.enable_ccd(body.continuous_collision);
            // Rapier takes new memory for every mass it is given, and keeps one over it.
            if rigid.mass() != 1.0 / (1.0 / body.mass) {
                rigid.set_additional_mass(body.mass, true);
            }
        }
    }

    pub fn sync_collider(&mut self, body: &PhysicsBody, collider: &mut Collider) {
        let Some(parent) = body.rapier else { return };
        if collider.touched {
            collider.touched = false;
            self.remove_parts(&mut collider.parts);
            if collider.role != ColliderRole::Particle {
                let mut pieces = std::mem::take(&mut self.parts);
                parts(&collider.shape, &mut pieces);
                let solid = collider.role == ColliderRole::Solid
                    && !matches!(collider.shape, ColliderShape::Outline { .. });
                for piece in pieces.drain(..) {
                    let new = ColliderBuilder::new(piece.shape)
                        .translation(vector(piece.offset))
                        .density(0.0)
                        .sensor(!solid)
                        .active_collision_types(if solid {
                            ActiveCollisionTypes::default()
                        } else {
                            ActiveCollisionTypes::empty()
                        })
                        .restitution_combine_rule(CoefficientCombineRule::Min)
                        .user_data(tag(collider.handle, collider.one_way));
                    let part = self.colliders.insert_with_parent(new, parent, &mut self.bodies);
                    self.kept_colliders.begin(part.0.into_raw_parts().0, body.kind == BodyKind::Static, self.steps);
                    collider.parts.push(part);
                }
                self.parts = pieces;
            }
        }
        let filter = body.filter;
        let groups = InteractionGroups::new(
            Group::from_bits_retain(filter.layer),
            Group::from_bits_retain(filter.mask),
            InteractionTestMode::And,
        );
        // Scenery gives back whatever the body that hits it does.
        let restitution = if body.kind == BodyKind::Dynamic { body.material.restitution } else { f32::MAX };
        let friction = body.material.friction.max(0.0);
        let mut hooks = ActiveHooks::empty();
        hooks.set(ActiveHooks::FILTER_CONTACT_PAIRS, filter.group != 0 || body.kind == BodyKind::Kinematic);
        hooks.set(ActiveHooks::MODIFY_SOLVER_CONTACTS, collider.one_way);
        // The rough one decides about a smooth one, and two rough ones meet in the middle.
        let rule = if friction > 0.0 { CoefficientCombineRule::Average } else { CoefficientCombineRule::Max };
        for handle in &collider.parts {
            let same = |part: &rapier2d::geometry::Collider| {
                part.collision_groups() == groups
                    && part.restitution() == restitution
                    && part.friction() == friction
                    && part.active_hooks() == hooks
            };
            // What is asked for as mutable counts as changed.
            if self.colliders.get(*handle).is_none_or(same) {
                continue;
            }
            self.kept_colliders.wrote(handle.0.into_raw_parts().0, self.steps);
            if let Some(part) = in_rapier(|| self.colliders.get_mut(*handle)) {
                part.set_collision_groups(groups);
                part.set_restitution(restitution);
                part.set_friction(friction);
                part.set_friction_combine_rule(rule);
                part.set_active_hooks(hooks);
            }
        }
    }

    /// Tells the queries where a part is now, instead of at the next step.
    pub fn place(&mut self, part: Handle, body: Vec2) {
        let Some(aabb) = self.placed(part, body).map(|p| p.aabb()) else { return };
        in_rapier(|| self.broad.set_aabb(&params(1.0), part, aabb));
    }

    /// A part of a body that stands there.
    pub fn placed(&self, part: Handle, body: Vec2) -> Option<Placed<'_>> {
        let collider = self.colliders.get(part)?;
        let offset = vec2(collider.position_wrt_parent()?.translation);
        Some(Placed { at: body + offset, shape: collider.shape() })
    }

    pub fn step(&mut self, gravity: Vec2, dt: f32) {
        let step = || {
            self.pipeline.step(
                vector(gravity),
                &params(dt),
                &mut self.islands,
                &mut self.broad,
                &mut self.narrow,
                &mut self.bodies,
                &mut self.colliders,
                &mut self.joints,
                &mut self.multibodies,
                &mut self.soft,
                &mut self.ccd,
                &Rules { pushed: &self.pushed },
                &(),
            );
        };
        in_rapier(step);
        self.steps += 1;
    }

    /// What touches a part of a body that rapier moves: the other part, the way it pushes the body, and whether it
    /// does now. If not, the two are [`PART`] at most from each other, which only goes on what had begun.
    pub fn touching(&self, part: Handle) -> impl Iterator<Item = (Handle, Vec2, bool)> {
        self.narrow.contact_pairs_with(part).filter_map(move |pair| {
            let contacts = pair.rigid()?;
            // A platform that lets the body pass has points and nothing for the solver.
            if !contacts.has_any_active_contact() {
                return None;
            }
            let first = pair.collider1 == part;
            let find = |far: f32| {
                let near = |m: &&ContactManifold| m.points.iter().any(|p| p.data.impulse > 0.0 || p.dist <= far);
                contacts.manifolds.iter().find(near)
            };
            let now = find(0.0);
            let away = vec2(now.or_else(|| find(PART))?.data.normal);
            Some(if first { (pair.collider2, -away, now.is_some()) } else { (pair.collider1, away, now.is_some()) })
        })
    }
}

/// What rapier has no setting for: groups that don't meet themselves, one way platforms, and bodies that a
/// platform is pushing already.
struct Rules<'a> {
    pushed: &'a [(RigidBodyHandle, RigidBodyHandle)],
}

impl PhysicsHooks for Rules<'_> {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        if let (Some(a), Some(b)) = (context.rigid_body1, context.rigid_body2)
            && (self.pushed.contains(&(a, b)) || self.pushed.contains(&(b, a)))
        {
            return None;
        }
        let group = |body: Option<RigidBodyHandle>| Some(context.bodies.get(body?)?.user_data >> 32);
        let (a, b) = (group(context.rigid_body1), group(context.rigid_body2));
        (a != b || a == Some(0)).then(SolverFlags::default)
    }

    fn modify_solver_contacts(&self, context: &mut ContactModificationContext) {
        let (sets, colliders) = (context.bodies, context.colliders);
        let (one, two) = (&colliders[context.collider1], &colliders[context.collider2]);
        // From the platform to the body.
        let holds = |deck: &rapier2d::geometry::Collider, body: Option<RigidBodyHandle>, on: &rapier2d::geometry::Collider, up: Vec2| {
            let Some(body) = body.and_then(|b| sets.get(b)) else { return true };
            let edge = on.compute_aabb().mins.y;
            let top = deck.compute_aabb().maxs.y;
            up.y > 0.5
                && body.user_data & 1 == 0
                && body.linvel().y <= RISING
                && edge >= top - ONE_WAY_TOLERANCE
        };
        let bodies = (context.rigid_body1, context.rigid_body2);
        if let Some(manifold) = context.rigid_mut() {
            let normal = vec2(*manifold.normal);
            let passes = is_one_way(one.user_data) && !holds(one, bodies.1, two, normal)
                || is_one_way(two.user_data) && !holds(two, bodies.0, one, -normal);
            if passes {
                manifold.solver_contacts.clear();
            }
        }
    }
}

/// Whether a body is on its way up, and not standing.
pub fn rises(body: &PhysicsBody) -> bool {
    body.velocity.y > if body.walks() { 0.0 } else { RISING }
}
