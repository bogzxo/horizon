//! Regression sources for what the Rust 2D physics closes of the C# gaps: the order events go out
//! in, bodies and colliders that are removed or switched off, the character's coyote jump, fluid
//! particles in a basin, and (with the `scene` feature) objects switched off in the scene.
//!
//! The C# reference of each test is in its doc comment, `C#: Class.Method`. A test with no C#
//! original says what it guards instead. The helpers are the ones of `reference_2d`.

#[path = "reference_2d/common.rs"]
mod common;

#[path = "physics2d_gaps/character.rs"]
mod character;
#[path = "physics2d_gaps/contact_order.rs"]
mod contact_order;
#[path = "physics2d_gaps/fluid.rs"]
mod fluid;
#[path = "physics2d_gaps/kinematic.rs"]
mod kinematic;
#[path = "physics2d_gaps/lifetime.rs"]
mod lifetime;
#[cfg(feature = "scene")]
#[path = "physics2d_gaps/scene_lifetime.rs"]
mod scene_lifetime;
