//! The window test of `tests/gpu.rs` for macOS, where it needs a program of its own.

use std::sync::{Arc, Mutex};

use glam::{Quat, Vec3};

use super::Pipeline3D;
use super::meshes::Meshes3D;
use crate::assets3d::AssetPath;
use crate::components3d::*;
use crate::core::Color;
use crate::render3d::Settings3D;
use crate::{EngineConfig, Frame, GameEngine, Scene, SceneContext};

#[path = "tests/gpu.rs"]
mod gpu;
// The unit tests use more of it than this program does.
#[allow(dead_code)]
#[path = "tests/shelf.rs"]
mod shelf;
use shelf::{Shelf, place, ready};

pub use gpu::run;
