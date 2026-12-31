//! Named glTF shape keys. Their deltas are in the space of the base vertices and applied before skinning.

use glam::Vec3;
use serde::{Deserialize, Serialize};

/// The most shape keys a drawable model can address, including those active together.
pub const MAX_TARGETS: usize = 128;

/// The three glTF morph attributes. Tangents carry no handedness component.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    pub position: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
}

impl Delta {
    pub fn is_finite(self) -> bool {
        self.position.is_finite() && self.normal.is_finite() && self.tangent.is_finite()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub name: String,
    pub weight: f32,
    /// Only moved vertices, in strictly increasing vertex order.
    pub vertices: Vec<(u32, Delta)>,
}

impl Target {
    pub fn is_valid(&self, vertices: usize) -> bool {
        !self.name.is_empty()
            && self.weight.is_finite()
            && self.vertices.iter().all(|(vertex, delta)| (*vertex as usize) < vertices && delta.is_finite())
            && self.vertices.is_sorted_by(|a, b| a.0 < b.0)
    }

    pub fn delta(&self, vertex: u32) -> Option<Delta> {
        self.vertices.binary_search_by_key(&vertex, |(index, _)| *index).ok().map(|at| self.vertices[at].1)
    }
}

/// The shape's name, default and motion bound after all the model's meshes are placed together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub node: u32,
    pub source: String,
    pub name: String,
    pub weight: f32,
    /// Largest displacement of any vertex when its weight is one.
    pub reach: f32,
    /// Rest-space bounds of the vertices the key can change.
    pub room: Option<[Vec3; 2]>,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("this model has no shape key {0:?}")]
pub struct MissingTarget(pub String);
