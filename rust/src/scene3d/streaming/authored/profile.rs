//! Measure the same nine by nine crown used by seeded stands, once per
//! plant model. Only covered samples of the finest leaf faces contribute.
use super::super::CrownProfile;
use crate::render3d::nanite::{
    gpu::{CLUSTER_BRICKS, PAGE_WORDS},
    payload::ClusterReader,
};
use crate::scene3d::ReadyMesh3D;
use glam::{Vec2, Vec3, Vec3Swizzles};

fn linear(c: u8) -> f32 {
    let x = f32::from(c) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn heights(points: &[Vec3], radius: f32) -> Vec<f32> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut grid = vec![0.0_f32; 81];
    for p in points {
        let q = ((p.xz() / radius + Vec2::ONE) * 4.5)
            .floor()
            .clamp(Vec2::ZERO, Vec2::splat(8.))
            .as_uvec2();
        let tip = &mut grid[(q.y * 9 + q.x) as usize];
        *tip = tip.max(p.y);
    }
    grid
}

pub(in crate::scene3d::streaming) fn read(ready: &ReadyMesh3D) -> CrownProfile {
    let mesh = &ready.mesh;
    let header = mesh.header();
    let low = Vec3::from(header.bounds_min);
    let high = Vec3::from(header.bounds_max);
    let leaves: Vec<_> = ready
        .materials
        .iter()
        .map(|slot| {
            slot.as_ref()
                .is_some_and(|m| m.translucency > 0. || m.alpha_cutout > 0.)
        })
        .collect();
    let leafy = leaves.contains(&true);
    let maps: Vec<_> = ready
        .materials
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            if leafy && !leaves[i] {
                return None;
            }
            let file = ready.textures.get(slot.as_ref()?.base_color_map?)?;
            let texture = file.load_from(256).ok()?;
            let side = texture.size as usize;
            let rgba = texture.mips.into_iter().next()?;
            (side > 0 && rgba.len() == side * side * 4).then_some((side, rgba))
        })
        .collect();
    let step = (header.source_triangles / 24000).max(1) as usize;
    let mut page = None;
    let mut buffer = vec![0u32; PAGE_WORDS as usize];
    let mut points = Vec::new();
    let mut sum = Vec3::ZERO;
    let mut radius_sq = 0.0_f32;
    let mut height = 0.0_f32;
    for cluster in mesh
        .clusters()
        .iter()
        .filter(|c| c.counts[2] == 0 && c.layout_bits & CLUSTER_BRICKS == 0)
    {
        if page != Some(cluster.page) {
            if mesh
                .read_page(cluster.page, bytemuck::cast_slice_mut(&mut buffer))
                .is_err()
            {
                page = None;
                continue;
            }
            page = Some(cluster.page);
        }
        let Some(reader) = buffer
            .get(cluster.data_offset as usize..)
            .and_then(|w| ClusterReader::new(w, cluster))
        else {
            continue;
        };
        if !reader.has_places() {
            continue;
        }
        for i in (0..reader.triangle_count()).step_by(step) {
            let face = reader.triangle(i);
            let slot = face.material_slot as usize;
            if leafy && !leaves.get(slot).copied().unwrap_or(false) {
                continue;
            }
            let material = ready.materials.get(slot).and_then(Option::as_ref);
            let base = material.map_or(Vec3::ONE, |m| m.base_color.truncate());
            let pos = face.vertices.map(|j| reader.position(j as usize));
            let uv = face.vertices.map(|j| reader.uv(j as usize));
            for p in pos {
                radius_sq = radius_sq.max(p.xz().length_squared());
                height = height.max(p.y);
            }
            for [a, b, c] in [
                [0.33, 0.33, 0.34],
                [0.6, 0.2, 0.2],
                [0.2, 0.6, 0.2],
                [0.2, 0.2, 0.6],
            ] {
                let mut color = base;
                if let (Some(m), Some(Some((side, rgba)))) = (material, maps.get(slot)) {
                    let st = (uv[0] * a + uv[1] * b + uv[2] * c) * m.uv_scale;
                    let q = ((st - st.floor()) * *side as f32).as_uvec2();
                    let index =
                        4 * ((q.y as usize).min(side - 1) * side + (q.x as usize).min(side - 1));
                    if f32::from(rgba[index + 3]) < m.alpha_cutout * 255. {
                        continue;
                    }
                    color *= Vec3::new(
                        linear(rgba[index]),
                        linear(rgba[index + 1]),
                        linear(rgba[index + 2]),
                    );
                }
                points.push(pos[0] * a + pos[1] * b + pos[2] * c);
                sum += color;
            }
        }
    }
    let radius = if radius_sq > 0. {
        radius_sq.sqrt()
    } else {
        high.xz().abs().max(low.xz().abs()).max_element().max(0.01)
    };
    let color = if points.is_empty() {
        ready
            .materials
            .iter()
            .flatten()
            .next()
            .map_or(Vec3::ONE, |m| m.base_color.truncate())
    } else {
        sum / points.len() as f32
    };
    CrownProfile {
        radius,
        height: if height > 0. { height } else { high.y },
        pointed: height > 5. * radius,
        color: color.to_array(),
        heights: heights(&points, radius),
    }
}

#[cfg(test)]
#[test]
fn crown_uses_the_highest_covered_leaf_in_each_bin() {
    let grid = heights(
        &[
            Vec3::new(-4., 1., -4.),
            Vec3::new(-4., 6., -4.),
            Vec3::new(4., 2., 4.),
        ],
        4.,
    );
    assert_eq!((grid[0], grid[40], grid[80]), (6., 0., 2.));
    assert!((linear(128) - 0.21586).abs() < 0.00001);
}
