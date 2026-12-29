//! A piece of a terrain as a mesh for the cooker.

use std::collections::BTreeSet;

use glam::{Vec2, Vec3};

use super::TERRAIN_SLOT;
use crate::render3d::nanite::mesh3d::{MaterialSlot, TriMesh};
use crate::terrain::Part;

/// Cells that the edge of a piece goes straight down. Two pieces beside each other are drawn with different levels, whose edges
/// don't meet exactly, and through the gap one would see the sky.
const SKIRT: f32 = 4.0;

/// The surface of a piece, with a skirt around it. It lies where it does in the terrain, in metres from its middle.
pub(crate) fn mesh_of(part: &Part) -> TriMesh {
    let surface = part.surface();
    let (mut positions, mut normals, mut indices) = (surface.positions, surface.normals, surface.triangles);
    let (wide, deep) = (part.area().size().x as u32, part.area().size().y as u32);
    if wide > 1 && deep > 1 {
        // Without ground beside it a skirt would be a wall across the hole.
        let holes: BTreeSet<(u32, u32)> = part.holes().map(|(row, column)| (row as u32, column as u32)).collect();
        let is_open = |first: u32, second: u32| {
            let (row, column) = (first / wide, first % wide);
            // Along a row the cell is below or above it, along a column to its right or left.
            let cell = if second == first + 1 { (row.min(deep - 2), column) } else { (row, column.min(wide - 2)) };
            holes.contains(&cell)
        };
        // Once around, so that the outside is always on the same side.
        let far = (0..deep).map(|row| row * wide);
        let last = (0..wide).map(|column| (deep - 1) * wide + column);
        let near = (0..deep).rev().map(|row| row * wide + wide - 1);
        let first = (0..wide).rev();
        let around: [Vec<u32>; 4] = [far.collect(), last.collect(), near.collect(), first.collect()];
        for side in around {
            let below = positions.len() as u32;
            for corner in &side {
                let corner = *corner as usize;
                positions.push(positions[corner] - Vec3::Y * SKIRT * part.cell());
                // Lit as the ground above it, because it stands for that.
                normals.push(normals[corner]);
            }
            for (at, pair) in (below..).zip(side.windows(2)) {
                if is_open(pair[0].min(pair[1]), pair[0].max(pair[1])) {
                    continue;
                }
                let [a, b] = [pair[0], pair[1]];
                indices.extend([[a, at, b], [b, at, at + 1]]);
            }
        }
    }
    if indices.is_empty() {
        // The cooker wants something. Nobody sees a speck deep below.
        let lowest = positions.iter().map(|place| place.y).fold(f32::MAX, f32::min);
        let first = positions.len() as u32;
        let at = Vec3::new(positions[0].x, lowest - 100.0, positions[0].z);
        positions.extend([at, at + Vec3::Z * 0.01, at + Vec3::X * 0.01]);
        normals.extend([Vec3::Y; 3]);
        indices.push([first, first + 1, first + 2]);
    }
    TriMesh {
        uvs: positions.iter().map(|place| Vec2::new(place.x, place.z)).collect(),
        triangle_slots: vec![0; indices.len()],
        slots: vec![MaterialSlot::opaque(TERRAIN_SLOT)],
        positions,
        normals,
        indices,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec2;

    use super::*;
    use crate::terrain::{Area, Heights, PIECE};

    #[test]
    fn a_skirt_looks_away_from_the_piece_and_hangs_below_its_edge() {
        let mut heights = Heights::default();
        heights.write(Area::new(IVec2::ZERO, IVec2::splat(40)), &[3.0; 1600]);
        let part = heights.part(Area::of_piece(IVec2::ZERO));
        let (mesh, bare) = (mesh_of(&part), part.surface());
        mesh.validate().unwrap();
        let middle = Vec3::new(1.0, 0.0, 1.0) * PIECE as f32 * part.cell() * 0.5;
        assert_eq!(mesh.indices.len(), bare.triangles.len() + 4 * 2 * PIECE as usize);
        for face in &mesh.indices[bare.triangles.len()..] {
            let [a, b, c] = face.map(|corner| mesh.positions[corner as usize]);
            let (away, out) = ((b - a).cross(c - a), (a + b + c) / 3.0 - middle);
            assert!(away.y == 0.0 && away.dot(out) > 0.0, "{a} {b} {c}");
        }
        let lowest = mesh.positions.iter().fold(f32::INFINITY, |low, place| low.min(place.y));
        assert_eq!(lowest, -SKIRT * part.cell());
    }
}
