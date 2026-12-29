//! What a scene can say of how it is loaded in cells.

use super::{Deserialize, Serialize};

/// How far around the camera a large scene is loaded. One in a scene is enough, and a scene without it takes the distance of
/// the quality it is drawn with. Behind it stand the merged meshes of the cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Streaming3D {
    /// Metres. 0 is the distance of the preset.
    pub distance: f32,
}
