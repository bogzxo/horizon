//! Rust ports of the C# 2D physics reference tests in `Horizon.Tests`.
//!
//! Every `#[test]` names the C# fact it comes from in its doc comment (`C#: Class.Method`), and keeps the
//! expected values of the original. The C# `PhysicsBodyComponent2D` / fixture objects are the
//! `BodyHandle` / `ColliderHandle` of the Rust world, so the helpers in `common` stand in for
//! `CreateBody`, `CreateRectangularFixture`, `Position`, `Velocity` and the like.

#[path = "reference_2d/body_gravity.rs"]
mod body_gravity;
#[path = "reference_2d/character_controller.rs"]
mod character_controller;
#[path = "reference_2d/common.rs"]
mod common;
#[path = "reference_2d/determinism.rs"]
mod determinism;
#[path = "reference_2d/one_way_platform.rs"]
mod one_way_platform;
#[path = "reference_2d/physics_2d_upgrade.rs"]
mod physics_2d_upgrade;
#[path = "reference_2d/physics_fixture.rs"]
mod physics_fixture;
#[path = "reference_2d/static_contacts.rs"]
mod static_contacts;
