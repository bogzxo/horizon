//! Blocks whose faces, edges and corners somebody has edited.

use serde::{Deserialize, Serialize};

use super::{AssetPath, place};
use crate::scene::{Component, Context};

/// Reserved for edited block meshes with polygonal faces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockMesh3D {
    /// The file with its corners and faces.
    pub mesh: AssetPath,
    /// The material files of its slots, in their order.
    pub materials: Vec<String>,
    /// Whether things bump into it.
    pub collision: bool,
}

impl Default for BlockMesh3D {
    fn default() -> Self {
        Self { mesh: AssetPath::default(), materials: vec![], collision: true }
    }
}

impl Component for BlockMesh3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}
