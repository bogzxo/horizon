//! The top occupied layer of each column in an irregular stand. Coarser
//! levels use wider columns. Empty columns need no vertex or index storage.
use super::{Node, Placement, World, ground::Tile, plants::noise};
use crate::render3d::nanite::{
    self, CookOptions, NaniteMesh, SerialJobs,
    mesh3d::{MaterialSlot, TriMesh},
};
use glam::{Affine3, Vec2, Vec3};
use std::sync::Arc;

// A crown overlaps several height samples. Evaluate its seed once, then compare
// only the nine neighbouring crowns at each point of the canopy.
struct Crown {
    centre: Vec2,
    threshold: f32,
    radius_sq: f32,
    height: f32,
    hue: f32,
}

impl Crown {
    fn new(origin: Vec2, spacing: f32, seed: u32) -> Self {
        let rand = |k| noise(origin, spacing, seed ^ k);
        let radius = spacing * (0.61 + 0.42 * rand(952));
        Self {
            centre: origin + spacing * (Vec2::splat(0.09) + Vec2::new(rand(253), rand(822)) * 0.82),
            threshold: rand(991),
            radius_sq: radius * radius,
            height: 5.2 + 3.5 * rand(824),
            hue: rand(220),
        }
    }
}

pub(super) fn build(key: Node, template: usize, world: &World, tile: &Tile) -> Option<(Placement, Arc<NaniteMesh>)> {
    let n = if key.level == 0 { 64usize } else { 32 };
    let width = key.size() / n as f32;
    let stride = n + 1;
    let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("Canopy")], ..Default::default() };
    let mut colors = Vec::new();
    let mut at = vec![u32::MAX; stride * stride];
    let seed = world.seed;
    let spacing = width.max(5.9);
    let start = (key.min() / spacing).floor().as_ivec2() - glam::IVec2::ONE;
    let end = ((key.min() + Vec2::splat(key.size())) / spacing).floor().as_ivec2() + glam::IVec2::ONE;
    let cols = (end.x - start.x + 1) as usize;
    let crowns: Vec<_> = (start.y..=end.y)
        .flat_map(|j| (start.x..=end.x).map(move |i| Crown::new(Vec2::new(i as f32, j as f32) * spacing, spacing, seed)))
        .collect();
    // Evaluate density and biome on the same grid as the terrain.
    let field = tile.habitat();
    for z in 0..=n {
        for x in 0..=n {
            let offset = Vec2::new(x as f32, z as f32) * width;
            let p = key.min() + offset;
            let t = offset * (16.0 / key.size());
            let q = t.floor().min(Vec2::splat(15.0));
            let i = q.y as usize * 17 + q.x as usize;
            let f = t - q;
            let sample = field[i].lerp(field[i + 1], f.x).lerp(field[i + 17].lerp(field[i + 18], f.x), f.y);
            if sample.x <= 0.01 {
                continue;
            }
            let base = (p / spacing).floor().as_ivec2() - start;
            let first = (base.y as usize - 1) * cols + base.x as usize - 1;
            let mut top = 0.0;
            let mut hue = 0.0;
            for j in 0..3 {
                let row = first + j * cols;
                for crown in &crowns[row..row + 3] {
                    if crown.threshold > sample.x * 1.19 {
                        continue;
                    }
                    let share = 1.0 - p.distance_squared(crown.centre) / crown.radius_sq;
                    if share <= 0.0 {
                        continue;
                    }
                    let h = 1.6 + crown.height * share.sqrt();
                    if h > top {
                        top = h;
                        hue = crown.hue;
                    }
                }
            }
            if top <= 0.0 || world.network.bank(p, seed).distance < 3.0 {
                continue;
            }
            let (y, _) = tile.part.surface_at(p)?;
            at[z * stride + x] = mesh.positions.len() as u32;
            mesh.positions.push(Vec3::new(p.x, y + top, p.y));
            mesh.normals.push(Vec3::ZERO);
            mesh.uvs.push(offset / 4.0);
            let shade = (0.45 + 0.55 * (top / 9.0).min(1.0)) * (1.0 - 0.31 * sample.y);
            let leaf = Vec3::new(45.0 + 71.0 * hue, 83.0 + 47.0 * hue, 15.0 + 15.0 * hue) * shade;
            colors.push([leaf.x as u8, leaf.y as u8, leaf.z as u8, super::visibility::sky(top, 10.3, sample.x)]);
        }
    }
    for z in 0..n {
        for x in 0..n {
            let i = z * stride + x;
            let [a, b, c, d] = [at[i], at[i + 1], at[i + stride], at[i + stride + 1]];
            let faces = if b == u32::MAX || c == u32::MAX { [[a, c, d], [a, d, b]] } else { [[a, c, b], [b, c, d]] };
            for face in faces {
                if face.contains(&u32::MAX) {
                    continue;
                }
                let [p, q, r] = face.map(|i| mesh.positions[i as usize]);
                let normal = (q - p).cross(r - p);
                for index in face {
                    mesh.normals[index as usize] += normal;
                }
                mesh.indices.push(face);
            }
        }
    }
    if mesh.indices.is_empty() {
        return None;
    }
    for normal in &mut mesh.normals {
        *normal = normal.try_normalize().unwrap_or(Vec3::Y);
    }
    mesh.colors = Some(colors);
    mesh.triangle_slots.resize(mesh.indices.len(), 0);
    let options = CookOptions { finest_only: true, sdf_resolution: 0, ..Default::default() };
    let cooked = nanite::cook(&mesh, &options, &SerialJobs).ok()?;
    Some((Placement { template, transform: Affine3::IDENTITY, tint: super::visibility::tint(u32::MAX, 0.0) }, Arc::new(cooked)))
}
