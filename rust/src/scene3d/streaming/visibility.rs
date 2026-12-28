//! Visibility of the sky through a stand. Vertex alpha travels with the colour into
//! simplified triangles and bricks. Placement alpha holds the local density so the
//! same cooked tree can grow both in a clearing and in a closed stand.
use crate::render3d::{nanite::mesh3d::TriMesh, trial};
use glam::Vec3;
use std::collections::HashMap;

/// Alpha 255 belongs to ordinary placements. Trees use 0 through 127 and
/// plants under them use 128 through 254. Zero as a whole word means no tint.
pub(crate) fn tint(rgb: u32, density: f32) -> u32 {
    if !trial::PLANT_SKY.on() {
        return rgb;
    }
    let density = (density.clamp(0.0, 1.0) * 127.0).round() as u32;
    (rgb & 0xffffff) | (density << 24)
}

pub(crate) fn undergrowth(rgb: u32, density: f32) -> u32 {
    if !trial::PLANT_SKY.on() {
        return rgb;
    }
    let alpha = 128 + (density.clamp(0.0, 1.0) * 126.0).round() as u32;
    (rgb & 0xffffff) | (alpha << 24)
}

/// Approximate one stop per 1.2 metres of crown. Neighbouring crowns close
/// the sides lower down but leave exposed tips alone. Keep the density term
/// in step with plant_visibility in resolve.wgsl.
pub(crate) fn sky(y: f32, top: f32, density: f32) -> u8 {
    let open = ((y - top).min(0.0) / 1.2).exp2();
    let side = 1.0 - 0.85 * density.clamp(0.0, 1.0) * (1.0 - open);
    (255.0 * open * side).round() as u8
}

/// Estimate the crown over each vertex from the highest leaves in neighbouring
/// columns. A sparse grid keeps memory proportional to the mesh, even for parts
/// imported far apart. The same radius in metres applies to a tree and a group.
pub(crate) fn bake(mesh: &mut TriMesh) {
    if mesh.colors.as_ref().is_some_and(|colors| colors.iter().any(|c| c[3] != 255)) {
        return;
    }
    let column = |p: Vec3| ((p.x / 1.5).floor() as i32, (p.z / 1.5).floor() as i32);
    let mut tops = HashMap::new();
    for &p in &mesh.positions {
        let top = tops.entry(column(p)).or_insert(p.y);
        *top = top.max(p.y);
    }
    let mut roofs = HashMap::with_capacity(tops.len());
    for (&(x, z), &y) in &tops {
        let mut top = y;
        for dz in -1..=1 {
            for dx in -1..=1 {
                if let Some(&other) = tops.get(&(x.saturating_add(dx), z.saturating_add(dz))) {
                    top = top.max(other);
                }
            }
        }
        roofs.insert((x, z), top);
    }
    let colors = mesh.colors.get_or_insert_with(|| vec![[255; 4]; mesh.positions.len()]);
    for (&p, color) in mesh.positions.iter().zip(colors) {
        color[3] = sky(p.y, roofs[&column(p)], 0.0);
    }
}

/// Sample the same terrain triangles and habitat as the published canopy.
/// A cell without a tile has no known surface, even when it has placements.
pub(crate) fn heights(cell: &super::Cell) -> Vec<(f32, u32)> {
    if !trial::DISTANT_SUN.on() {
        return vec![];
    }
    let Some(tile) = &cell.tile else { return vec![] };
    sample_heights(tile, cell.trees > 0, &cell.sun_columns)
}

fn sample_heights(tile: &super::ground::Tile, trees: bool, forest: &[glam::Vec4]) -> Vec<(f32, u32)> {
    use crate::render3d::shadow::SUN_SPACING;
    let n = tile.key.size() as usize / SUN_SPACING;
    if !(1..=256).contains(&n) {
        return vec![];
    }
    let field = tile.habitat();
    let mut heights = Vec::with_capacity(n * n);
    let stride = (tile.part.area().size().x as usize - 1) / n;
    for z in 0..n {
        for x in 0..n {
            let y = if stride > 0 {
                tile.part.at(z * stride, x * stride)
            } else {
                let p = tile.key.min() + glam::Vec2::new(x as f32, z as f32) * SUN_SPACING as f32;
                tile.part.surface_at(p).expect("shadow sample inside its tile").0
            };
            // Sample across the same four habitat points as canopy::build.
            // A full stand adds eight metres on average. A clearing adds none.
            let mut color = Vec3::ZERO;
            let cover = if trees {
                let uv = glam::Vec2::new(x as f32, z as f32) * (16.0 / n as f32);
                let i = uv.y as usize * 17 + uv.x as usize;
                let f = uv.fract();
                if forest.len() == 17 * 17 {
                    let row = |j: usize| forest[j].lerp(forest[j + 1], f.x);
                    color = row(i).lerp(row(i + 17), f.y).truncate();
                } else if forest.len() == n * n {
                    color = forest[z * n + x].truncate();
                }
                field[i].lerp(field[i + 1], f.x).lerp(field[i + 17].lerp(field[i + 18], f.x), f.y).x
            } else {
                0.0
            };
            let packed = (color.extend(cover).clamp(glam::Vec4::ZERO, glam::Vec4::ONE) * 255.0).round();
            heights.push((y + 8.0 * cover, u32::from_le_bytes(packed.to_array().map(|c| c as u8))));
        }
    }
    heights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_shadow_samples_match_the_published_mesh_at_all_scales() {
        use super::super::{Detail, Node, World, ground::Tile};
        use crate::render3d::shadow::SUN_SPACING;
        for seed in [4831, 91] {
            let world = World::new(12, seed);
            for (detail, level) in [(Detail::Trees, 0), (Detail::Groups, 0), (Detail::Canopy, 0), (Detail::Canopy, 3)] {
                let key = Node { x: -8, z: 0, level };
                let tile = Tile::new(key, detail, 0, &world);
                let bare = sample_heights(&tile, false, &[]);
                let shaded = sample_heights(&tile, true, &[glam::Vec4::new(0.1, 0.2, 0.03, 8.0); 17 * 17]);
                let n = key.size() as usize / SUN_SPACING;
                assert_eq!(bare.len(), n * n);
                for (i, &(y, rgba)) in bare.iter().enumerate() {
                    let p = key.min() + glam::Vec2::new((i % n) as f32, (i / n) as f32) * SUN_SPACING as f32;
                    assert!((y - tile.part.surface_at(p).unwrap().0).abs() < 0.001);
                    assert_eq!(rgba, 0);
                    assert!((y..=y + 8.0).contains(&shaded[i].0));
                    assert_eq!(shaded[i].1.to_le_bytes()[1], 51);
                }
            }
        }
    }

    #[test]
    fn density_only_closes_the_sides() {
        assert_eq!(sky(8.0, 8.0, 1.0), 255);
        assert!(sky(6.0, 8.0, 1.0) < sky(6.0, 8.0, 0.0));
        assert!(sky(4.0, 8.0, 0.0) < sky(6.0, 8.0, 0.0));
    }

    #[test]
    fn separate_crowns_keep_their_tips_and_colours() {
        let mut mesh = TriMesh {
            positions: vec![Vec3::Y * 8.0, Vec3::new(-0.2, 2.0, 0.0), Vec3::new(12.0, 2.0, 0.0)],
            colors: Some(vec![[11, 22, 33, 255]; 3]),
            ..Default::default()
        };
        bake(&mut mesh);
        let colors = mesh.colors.as_ref().unwrap();
        assert_eq!(colors[0], [11, 22, 33, 255]);
        assert_eq!(colors[1], [11, 22, 33, sky(2.0, 8.0, 0.0)]);
        assert_eq!(colors[2], colors[0]);
        mesh.colors.as_mut().unwrap()[0][3] = 31;
        bake(&mut mesh);
        assert_eq!(mesh.colors.unwrap()[0][3], 31);
    }
}
