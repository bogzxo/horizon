//! Visibility of the sky through a stand. Vertex alpha travels with the colour into
//! simplified triangles and bricks. Placement alpha holds the local density so the
//! same cooked tree can grow both in a clearing and in a closed stand.
use crate::render3d::{nanite::mesh3d::TriMesh, trial};
use glam::Vec3;
use std::collections::HashMap;

/// Alpha 255 belongs to ordinary placements. Zero as a whole word means no tint.
pub(crate) fn tint(rgb: u32, density: f32) -> u32 {
    if !trial::PLANT_SKY.on() {
        return rgb;
    }
    let density = (density.clamp(0.0, 1.0) * 254.0).round() as u32;
    (rgb & 0xffffff) | (density << 24)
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

/// Heights used for the distant sun. The worker reads the actual terrain mesh
/// and its habitat or the two planes used to place a shared canopy. The field
/// represents mean crown height, with openings weighted by the local density.
pub(crate) fn heights(cell: &super::Cell) -> Vec<f32> {
    use super::CELL;
    use crate::render3d::shadow::SUN_SPACING;
    if !trial::DISTANT_SUN.on() {
        return vec![];
    }
    let (width, planes) = match (&cell.tile, cell.terrain.as_slice()) {
        (Some(tile), _) => (tile.key.size(), None),
        (None, [a, b]) => (a.transform.matrix3.x_axis.x * CELL, Some([a.transform, b.transform])),
        _ => return vec![],
    };
    let n = (width / SUN_SPACING as f32).round() as usize;
    if !(1..=256).contains(&n) {
        return vec![];
    }
    let mut heights = Vec::with_capacity(n * n);
    let crowns = if cell.trees > 0 { 8.0 } else { 0.0 };
    if let Some(tile) = &cell.tile {
        for z in 0..n {
            for x in 0..n {
                let uv = glam::Vec2::new(x as f32, z as f32) / n as f32;
                let p = tile.key.min() + uv * width;
                let i = (uv * 16.0).round().as_uvec2();
                let cover = tile.habitat()[(i.y * 17 + i.x) as usize].x;
                let y = tile.part.surface_at(p).map_or(-1.0e6, |s| s.0);
                heights.push(y + crowns * cover);
            }
        }
    } else if let Some(planes) = planes {
        let cover = planes.map(|m| {
            cell.plants.iter().find(|p| p.transform == m).map_or(0.0, |p| {
                ((p.tint >> 24) as f32 / 254.0).min(1.0)
            })
        });
        for z in 0..n {
            for x in 0..n {
                let i = usize::from(x + z > n);
                let (x, z) = if i == 0 { (x, z) } else { (n - x, n - z) };
                let local = Vec3::new(x as f32, 0.0, z as f32) * (CELL / n as f32);
                heights.push(planes[i].transform_point3(local).y + crowns * cover[i]);
            }
        }
    }
    heights
}

#[cfg(test)]
mod tests {
    use super::*;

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
