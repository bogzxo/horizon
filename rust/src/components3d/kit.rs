//! Prefabs that fit together, such as walls, corners and doors of one building kit.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::place;
use crate::scene::{Component, Context};

/// Names the connections on the root entity of a kit prefab so Hex can snap pieces together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KitPiece3D {
    /// Metres along x, y and z that it takes up.
    pub size: Vec3,
    /// What fits to each side: right, left, top, bottom, back and front. An empty one fits to nothing.
    pub sides: Vec<String>,
}

impl Default for KitPiece3D {
    fn default() -> Self {
        Self { size: Vec3::new(2.0, 3.0, 0.25), sides: vec![] }
    }
}

impl Component for KitPiece3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}
