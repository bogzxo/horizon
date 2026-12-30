//! Things that break, cooked. All pieces of a thing are one mesh in which each piece has a bone. In the space of the mesh
//! they lie apart, because the cooker joins what lies in one place, and the bones bring them back together. So a thing that has
//! just broken looks as it did before, and it is still one thing to draw.
//!
//! What physics needs of the pieces goes along with the bones in the same file.

use std::sync::Arc;

use glam::{Affine3A, UVec3, Vec3};
use serde::{Deserialize, Serialize};

use super::{AssetPath, CookFailure, CookId};
use crate::blockout3d::csg::BlockTree;
use crate::blockout3d::pieces::{Cutting, Pieces, Run, cut};
use crate::physics3d::{Bond3D, Fragment3D, Fragments3D};
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::rig::{Bone, Influence, Joint, Placement, Rig};

/// Goes up when the same thing falls into other pieces than before.
pub(super) const PIECES_VERSION: u32 = 4;

/// What is cut into pieces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Whole {
    /// A model or a part of one.
    Model(AssetPath),
    /// A block with everything that acts on it, in its real size.
    Block(BlockTree),
    /// A cooked building or edited block.
    Made(Arc<super::MadeMesh>),
}

/// The pieces of something. See [`MeshSource::Pieces`](super::MeshSource::Pieces).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PiecesOf {
    pub of: Whole,
    pub cutting: Cutting,
    /// A file that [`bake_chunks`](super::bake_chunks) has written. Then nothing is cut, and of `cutting` only the scale counts.
    pub baked: AssetPath,
}

impl PiecesOf {
    /// Whether the pieces of the other one can be taken for these. A place that was worked out on another processor may be a
    /// little off.
    pub fn is_like(&self, other: &Self) -> bool {
        let near = |a: Vec3, b: Vec3| (a - b).abs().cmple(a.abs() * 1e-3).all();
        let same = Cutting { scale: other.cutting.scale, ..self.cutting } == other.cutting;
        same && self.baked == other.baked && near(self.cutting.scale, other.cutting.scale)
            && match (&self.of, &other.of) {
                (Whole::Model(a), Whole::Model(b)) => a == b,
                (Whole::Block(a), Whole::Block(b)) => a.is_like(b),
                (Whole::Made(a), Whole::Made(b)) => a.is_like(b),
                _ => false,
            }
    }

    /// A name that all pieces of equal things have.
    pub fn id(&self) -> CookId {
        // Every number in it is written with all the digits it needs.
        CookId(blake3::hash(format!("{self:?}").as_bytes()).into())
    }

    /// For the list of what is being cooked.
    pub(super) fn title(&self) -> String {
        match &self.of {
            Whole::Model(path) => format!("pieces of {}", path.as_str()),
            Whole::Block(_) => "pieces of a block".into(),
            Whole::Made(recipe) => format!("pieces of {}", recipe.title()),
        }
    }
}

/// The mesh of all pieces of `mesh`.
pub(crate) fn broken_up(mesh: &TriMesh, cutting: &Cutting, run: &Run) -> Result<TriMesh, CookFailure> {
    laid_apart(cut(mesh, cutting, run)?, cutting.scale)
}

pub(super) fn laid_apart(pieces: Pieces, scale: Vec3) -> Result<TriMesh, CookFailure> {
    let bounds: Vec<_> = pieces.pieces.iter().map(|piece| piece.mesh.bounds().unwrap_or_default()).collect();
    let largest = bounds.iter().map(|(low, high)| *high - *low).fold(Vec3::ZERO, Vec3::max);
    let (room, side) = shelf(largest, pieces.pieces.len() as u32);

    let mut all = TriMesh::default();
    let mut rig = Rig::default();
    let mut fragments = Vec::with_capacity(pieces.pieces.len());
    for ((number, piece), (low, _)) in (0u32..).zip(pieces.pieces).zip(bounds) {
        let place = UVec3::new(number % side.x, number / side.x % side.y, number / side.x / side.y);
        // In whole steps, so that both sides of a crack are rounded in the same way when the mesh is cooked.
        let away = place.as_vec3() * room - (low / room * STEPS).floor() * room / STEPS;
        let first = all.positions.len() as u32;
        let mesh = piece.mesh;
        all.positions.extend(mesh.positions.iter().map(|p| *p + away));
        all.normals.extend(mesh.normals);
        all.uvs.extend(mesh.uvs);
        if let Some(colors) = mesh.colors {
            all.colors.get_or_insert_default().extend(colors);
        }
        all.influences.resize(all.positions.len(), Influence::stiff(number as u8));
        all.indices.extend(mesh.indices.iter().map(|corners| corners.map(|corner| corner + first)));
        all.triangle_slots.extend(mesh.triangle_slots);
        if all.slots.is_empty() {
            all.slots = mesh.slots;
        }
        // Each turns around its middle, so that is where its joint is.
        rig.joints.push(Joint {
            name: String::new(),
            parent: None,
            rest: Placement { translation: piece.middle, ..Placement::IDENTITY },
        });
        let bind = Affine3A::from_translation(-(away + piece.middle));
        rig.bones.push(Bone { joint: number, bind, low: Vec3::ONE, high: Vec3::ZERO });
        fragments.push(Fragment3D {
            points: piece.hull.points,
            triangles: piece.hull.triangles,
            middle: piece.middle,
            volume: piece.volume,
            length: piece.length,
        });
    }
    let bonds = pieces.bonds.iter().map(|bond| Bond3D { pieces: bond.pieces, area: bond.area, middle: bond.middle }).collect();
    let fragments = Fragments3D { pieces: fragments, bonds, scale: scale.abs() };
    rig.beside = fragments.to_bytes();
    all.rig = Some(Arc::new(rig));
    Ok(all)
}

/// Steps in the room that a piece has.
const STEPS: f32 = 1024.0;

/// The room that each piece gets, by powers of two, and how many lie side by side along each axis so that all of them together
/// are about as long as they are wide and high.
fn shelf(largest: Vec3, count: u32) -> (Vec3, UVec3) {
    let room = largest.map(|metres| (metres.max(f32::MIN_POSITIVE) * 1.02).log2().ceil().exp2());
    // Nothing thinner than this much of the longest side, or thin panes would need steps finer than the grid of the mesh.
    let room = room.max(Vec3::splat(room.max_element() / 64.0));
    let mut side = UVec3::ONE;
    while side.element_product() < count {
        let long = side.as_vec3() * room;
        let shortest = (0..3).min_by(|a, b| long[*a].total_cmp(&long[*b])).unwrap_or(0);
        side[shortest] += 1;
    }
    (room, side)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockout3d::{BlockShape, BlockSpec};
    use crate::blockout3d::pieces::{INTERIOR, serial};
    use crate::render3d::nanite::{CookOptions, SerialJobs, cook};

    fn wall() -> TriMesh {
        BlockTree::new(BlockSpec { shape: BlockShape::Box, size: Vec3::new(3.0, 2.0, 0.25) }, "brick").mesh().unwrap()
    }

    #[test]
    fn the_bones_bring_the_pieces_back_together() {
        let cutting = Cutting { pieces: 24, seed: 7, ..Cutting::default() };
        let mesh = broken_up(&wall(), &cutting, &serial).unwrap();
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.slots.last().unwrap().name, INTERIOR);
        let rig = mesh.rig.clone().unwrap();
        let fragments = Fragments3D::from_bytes(&rig.beside).unwrap();
        assert_eq!(fragments.pieces.len(), rig.bones.len());
        let bones = rig.bones_of(&rig.joints_of(&rig.rest()));
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (at, influence) in mesh.positions.iter().zip(&mesh.influences) {
            let back = bones[usize::from(influence.bones[0])].transform_point3(*at);
            (low, high) = (low.min(back), high.max(back));
        }
        assert!(low.abs_diff_eq(Vec3::new(-1.5, -1.0, -0.125), 1e-4) && high.abs_diff_eq(Vec3::new(1.5, 1.0, 0.125), 1e-4), "{low} {high}");

        // No two pieces share any of the room.
        let mut boxes = vec![(Vec3::INFINITY, Vec3::NEG_INFINITY); rig.bones.len()];
        for (at, influence) in mesh.positions.iter().zip(&mesh.influences) {
            let one = &mut boxes[usize::from(influence.bones[0])];
            *one = (one.0.min(*at), one.1.max(*at));
        }
        for (at, a) in boxes.iter().enumerate() {
            for b in &boxes[at + 1..] {
                assert!(a.1.cmplt(b.0).any() || b.1.cmplt(a.0).any(), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_file_of_the_mesh_keeps_what_physics_needs() {
        let cutting = Cutting { pieces: 8, ..Cutting::default() };
        let mesh = broken_up(&wall(), &cutting, &serial).unwrap();
        let before = Fragments3D::from_bytes(&mesh.rig.as_ref().unwrap().beside).unwrap();
        let cooked = cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap();
        let mut file = vec![];
        cooked.write(&mut file).unwrap();
        let read = crate::render3d::nanite::NaniteMesh::read(&file).unwrap();
        assert_eq!(Fragments3D::from_bytes(&read.rig.unwrap().beside), Some(before));
    }

    #[test]
    fn a_shelf_is_no_longer_than_it_has_to_be() {
        for (largest, count) in [(Vec3::new(0.1, 3.0, 0.1), 48), (Vec3::ONE, 256), (Vec3::new(5.0, 5.0, 0.001), 2)] {
            let (room, side) = shelf(largest, count);
            assert!(side.element_product() >= count && room.cmpgt(largest).all(), "{room} {side}");
            let long = side.as_vec3() * room;
            assert!(long.max_element() <= 4.0 * long.min_element().max(room.max_element()), "{long}");
        }
    }
}
