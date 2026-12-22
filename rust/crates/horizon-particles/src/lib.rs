//! CPU particle simulation for the Horizon rendering particle systems.
//!
//! This is a Rust port of the CPU parts of `Horizon/Rendering/2D/Particles`: the spawn
//! requests ([`Particle2D`]), the simulated particle state ([`ParticleState`]), the render
//! instances the simulators hand to a renderer ([`ParticleInstance`], [`ParticleDraw`]),
//! the CPU simulator with its spawn queue, update step and dead-particle compaction,
//! emitter helpers (bursts and cones) and deterministic seeds. Collision is supported
//! against static boxes ([`BoxCollider`]); the tile map and body collision of the C#
//! lives with the physics crates.
//!
//! With the default `graphics` feature, a WebGPU-safe GPU simulation path is available via
//! [`GpuParticleSimulator`] (wgpu 31, compute shader + storage buffers) and the Canvas draw
//! bridge ([`draw_particles`], [`ParticleStyle`]) ties simulated instances into
//! `horizon-graphics` 2D shape/sprite batches with color fading.
//!
//! Everything here is CPU portable: no window, GPU or platform code.

mod collision;
mod emitter;
#[cfg(feature = "graphics")]
mod gpu;
#[cfg(feature = "graphics")]
mod render;
mod rng;
mod simulator;
mod types;

pub use collision::{BoxCollider, Collision};
pub use emitter::Emitter;
#[cfg(feature = "graphics")]
pub use gpu::{GpuInstance, GpuParticleSimulator};
#[cfg(feature = "graphics")]
pub use render::{ParticleBatchItem, ParticleRenderer2D, ParticleStyle, draw_particles};
pub use rng::Rng;
pub use simulator::CpuParticleSimulator;
pub use types::{
    MIN_RATE, Particle2D, ParticleDraw, ParticleInstance, ParticleRange, ParticleState, spawn_state,
};
