//! What a scene can say of how it is loaded in cells.

use super::{AssetPath, Deserialize, Serialize};

/// How far around the camera a large scene is loaded. One in a scene is enough, and a scene without it takes the distance of
/// the quality it is drawn with. Behind it stand the merged meshes of the cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Streaming3D {
    /// Metres. 0 is the distance of the preset.
    pub distance: f32,
}

/// A part of a scene that is a scene file of its own, so that somebody can open and change it alone. It stands on an entity at the
/// root of the scene, and what is in the file is below that entity. The camera, the sun, the environment and the
/// [`Streaming3D`] at the root of the file are only there while it is opened alone.
///
/// A file has no area in it that has one itself. What is loaded with which cell has nothing to do with areas.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Area3D {
    /// The scene file, from the folder of the project.
    pub scene: AssetPath,
}
