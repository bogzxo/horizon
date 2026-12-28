//! Lookup of individual crowns in the local coordinates of a tree or a group.
//! Built once from placement data. The cooked geometry stays shared.
use bytemuck::{Pod, Zeroable};
use glam::Vec3;

#[derive(Clone, Copy, Default)]
pub struct Crown {
    pub centre: Vec3,
    pub radius: f32,
    pub depth: f32,
    pub color: [f32; 3],
}

// Same layout as CrownTable in shade.wgsl. Index zero means no profile.
// Uniform records are four words each, below the 16 KiB WebGPU limit.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct CrownTable {
    models: [[u32; 4]; 128],
    centres: [[f32; 4]; 256],
    colors: [[u32; 4]; 64],
    cells: [[u32; 4]; 256],
}

impl CrownTable {
    /// A single tree uses its profile directly. A group selects the nearest
    /// crown in a small plan view. Unmapped meshes retain their leaf normals.
    pub fn new(models: impl IntoIterator<Item = (u32, Vec<Crown>)>) -> Self {
        let mut table = Self::zeroed();
        let mut next = 1;
        let mut maps = 0;
        for (mesh, trees) in models {
            let slot = (mesh & 127) as usize;
            if trees.is_empty() || next + trees.len() > 256 || table.models[slot][1] != 0 {
                continue;
            }
            let first = next;
            let mut extent = 0.0f32;
            for tree in &trees {
                let centre = tree.centre;
                let radius = tree.radius.max(0.01);
                let shape = (radius / tree.depth.max(0.01)).clamp(0.1, 3.0);
                table.centres[next] = centre.extend(shape * shape).to_array();
                let rgb = tree.color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
                // The shader already fetches the leaf colour. Its last byte
                // holds the local radius in eighths of a metre.
                let width = (radius * 8.0).round().clamp(1.0, 255.0) as u8;
                table.colors[next / 4][next % 4] = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], width]);
                extent = extent.max(centre.x.abs().max(centre.z.abs()) + radius);
                next += 1;
            }
            if trees.len() == 1 {
                table.models[slot] = [mesh, first as u32, 0, 0];
                continue;
            }
            if maps >= 16 {
                continue;
            }
            let scale = 8.0 / extent;
            for row in 0..16 {
                for column in 0..16 {
                    let x = (column as f32 - 7.5) / scale;
                    let z = (row as f32 - 7.5) / scale;
                    let score = |c: &Crown| ((x - c.centre.x).powi(2) + (z - c.centre.z).powi(2)) / c.radius.max(0.01).powi(2);
                    let i = trees.iter().enumerate().min_by(|a, b| score(a.1).total_cmp(&score(b.1))).unwrap().0;
                    table.cells[maps * 16 + row][column / 4] |= ((first + i) as u32) << (8 * (column % 4));
                }
            }
            table.models[slot] = [mesh, first as u32, maps as u32 * 16, scale.to_bits()];
            maps += 1;
        }
        table
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_tree_has_a_centre_alone_and_in_a_group() {
        let tree = Crown { centre: Vec3::Y * 8.0, radius: 3.0, depth: 4.0, color: [0.1, 0.2, 0.04] };
        let group = [-4.0, 4.0].map(|x| Crown { centre: tree.centre + Vec3::X * x, ..tree });
        let table = CrownTable::new([(8, vec![tree]), (9, group.to_vec())]);
        assert_eq!(table.models[8], [8, 1, 0, 0]);
        assert_eq!(table.models[9][1], 2);
        assert_eq!(table.cells[8][0], 0x02020202);
        assert_eq!(table.cells[8][3], 0x03030303);
        assert_eq!(table.centres[2][0], -4.0);
        assert_eq!(table.centres[3][0], 4.0);
        assert_eq!(table.colors[0][1].to_le_bytes(), [26, 51, 10, 24]);
        assert_eq!(table.colors[0][1], table.colors[0][3]);
        assert!(size_of::<CrownTable>() <= 16384);
    }
}
