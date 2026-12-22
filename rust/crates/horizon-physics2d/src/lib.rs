#![forbid(unsafe_code)]

mod body;
mod character;
mod fluid;
mod joint;
mod map_index;
mod particle;
#[cfg(feature = "scene")]
pub mod scene_integration;
mod shape;
#[cfg(test)]
mod workloads;
mod world;

pub use body::{BodyHandle, BodyKind, BodyMaterial, CollisionFilter, PhysicsBody};
pub use character::{CharacterController2D, CharacterEvent2D};
pub use joint::{
    DistanceJoint2D, Joint, JointHandle, JointKind, RevoluteJoint2D, SpringJoint2D, WeldJoint2D,
};
pub use particle::{
    FluidParticleGroup, PairSearch, ParticleGroup, ParticleState2D, PhysicsParticleFeed2D,
    PhysicsParticleSimulator2D,
};
#[cfg(feature = "gpu-particles")]
pub use particle::{GpuPhysicsParticleBridge, PhysicsParticleGpuConfig};
#[cfg(feature = "scene")]
pub use scene_integration::{
    CharacterControllerComponent2D, PhysicsContactCallback, PhysicsDebugDraw2D, PhysicsStep2D,
    PhysicsWorld2D, RigidBody2D, draw_fluid_group, draw_particle_group,
};
pub use shape::{ColliderHandle, ColliderRole, ColliderShape, Contact2D, RaycastHit2D, ShapeKind};
pub use world::{ContactEvent, ContactPhase, PhysicsWorld, RadialTargets};
