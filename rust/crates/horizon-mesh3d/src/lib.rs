//! Triangle meshes on the CPU: the one shape every importer, primitive and block makes, and all the
//! Nanite cooker takes.
//!
//! Right-handed, Y up, -Z forward, metres, counter-clockwise front faces. This is glTF's own frame, so
//! imports need no conversion.
//!
//! The public types of this file are frozen. [`import`], [`primitives`], [`weld`] and [`generate`]
//! are filled by their own slots.
#![forbid(unsafe_code)]

use std::sync::Arc;

use glam::{Vec2, Vec3};

pub mod convex;
pub mod export;
pub mod generate;
pub mod import;
pub mod morph;
pub mod primitives;
pub mod rig;
pub mod weld;

/// How a slot's triangles reach the screen. The cooker never mixes the two in one cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum RasterClass {
    #[default]
    Opaque,
    /// Alpha-tested or two-sided.
    Masked,
    /// The same, and its triangles end where the holes begin.
    Outlined,
}

/// A named place for a material. Names come from the source file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaterialSlot {
    pub name: String,
    pub raster: RasterClass,
}

impl MaterialSlot {
    pub fn opaque(name: impl Into<String>) -> Self {
        Self { name: name.into(), raster: RasterClass::Opaque }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub colors: Option<Vec<[u8; 4]>>,
    pub indices: Vec<[u32; 3]>,
    /// One slot a triangle, an index into `slots`.
    pub triangle_slots: Vec<u8>,
    pub slots: Vec<MaterialSlot>,
    /// By vertex, the bones it goes with. Empty for a mesh that doesn't move in itself.
    pub influences: Vec<rig::Influence>,
    /// What `influences` name, and how it can move.
    pub rig: Option<Arc<rig::Rig>>,
    /// Authored shape keys. Empty when only the base vertices are drawn.
    pub morphs: Vec<morph::Target>,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MeshError {
    #[error("the mesh has {positions} positions, but {count} {what}")]
    AttributeCount { what: &'static str, positions: usize, count: usize },
    #[error("the mesh has {triangles} triangles, but {slots} material indices")]
    SlotCount { triangles: usize, slots: usize },
    #[error("triangle {triangle} uses vertex {vertex}, but the mesh has {count}")]
    Index { triangle: usize, vertex: u32, count: usize },
    #[error("triangle {triangle} uses material slot {slot}, but the mesh has {count}")]
    Slot { triangle: usize, slot: u8, count: usize },
    #[error("shape key {name:?} has invalid weights or vertex deltas")]
    BadShapeKey { name: String },
    #[error("the position of vertex {vertex} isn't a finite number")]
    NotFinite { vertex: usize },
}

impl TriMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Smallest and largest corner, or `None` for a mesh with no vertices.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let first = *self.positions.first()?;
        Some(self.positions.iter().fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p))))
    }

    /// Checks what every consumer relies on: equal attribute counts, and indices and slots in range.
    pub fn validate(&self) -> Result<(), MeshError> {
        let positions = self.positions.len();
        let colors = self.colors.as_ref().map_or(positions, Vec::len);
        for (what, count) in [("normals", self.normals.len()), ("uvs", self.uvs.len()), ("colors", colors)] {
            if count != positions {
                return Err(MeshError::AttributeCount { what, positions, count });
            }
        }
        let bones = if self.influences.is_empty() { positions } else { self.influences.len() };
        if bones != positions {
            return Err(MeshError::AttributeCount { what: "influences", positions, count: bones });
        }
        for target in &self.morphs {
            if !target.is_valid(positions) {
                return Err(MeshError::BadShapeKey { name: target.name.clone() });
            }
        }
        if self.triangle_slots.len() != self.indices.len() {
            return Err(MeshError::SlotCount { triangles: self.indices.len(), slots: self.triangle_slots.len() });
        }
        if let Some(vertex) = self.positions.iter().position(|p| !p.is_finite()) {
            return Err(MeshError::NotFinite { vertex });
        }
        for (triangle, corners) in self.indices.iter().enumerate() {
            if let Some(&vertex) = corners.iter().find(|v| **v as usize >= positions) {
                return Err(MeshError::Index { triangle, vertex, count: positions });
            }
            let slot = self.triangle_slots[triangle];
            if slot as usize >= self.slots.len() {
                return Err(MeshError::Slot { triangle, slot, count: self.slots.len() });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle() -> TriMesh {
        TriMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            uvs: vec![Vec2::ZERO; 3],
            colors: None,
            indices: vec![[0, 1, 2]],
            triangle_slots: vec![0],
            slots: vec![MaterialSlot::opaque("Default")],
            ..TriMesh::default()
        }
    }

    #[test]
    fn validate_finds_each_kind_of_damage() {
        assert_eq!(triangle().validate(), Ok(()));
        assert_eq!(triangle().bounds(), Some((Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0))));
        let mut mesh = triangle();
        mesh.uvs.pop();
        assert!(matches!(mesh.validate(), Err(MeshError::AttributeCount { what: "uvs", .. })));
        let mut mesh = triangle();
        mesh.indices[0][2] = 3;
        assert!(matches!(mesh.validate(), Err(MeshError::Index { vertex: 3, .. })));
        let mut mesh = triangle();
        mesh.triangle_slots[0] = 1;
        assert!(matches!(mesh.validate(), Err(MeshError::Slot { slot: 1, .. })));
        let mut mesh = triangle();
        mesh.positions[1].x = f32::NAN;
        assert_eq!(mesh.validate(), Err(MeshError::NotFinite { vertex: 1 }));
    }
}
