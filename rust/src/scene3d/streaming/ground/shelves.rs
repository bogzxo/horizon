//! Outcrops of hard rock. A dipping bed meets the same 8 m samples on
//! both cuts. Each exposed piece is seated on the local terrain triangles.
use super::super::{CELL, Detail};
use super::{Tile, noise};
use crate::physics3d::ShapeData;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::terrain::Part;
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::ops::Range;

const DIP: Vec2 = Vec2::new(0.105, -0.14);
const INTERVAL: f32 = 6.5;

#[derive(Debug, Default, PartialEq)]
pub(super) struct Shelves {
    points: Vec<Vec3>,
    faces: Vec<[u32; 3]>,
    pieces: Vec<(Vec2, Vec2, Range<usize>)>,
    collision: Option<ShapeData>,
}

struct Bed {
    center: Vec2,
    level: f32,
    outward: Vec2,
    depth: f32,
    seed: u32,
}

fn plane(layer: i32, seed: u32) -> f32 {
    // Thin beds alternate with much thicker ones. The same plane runs
    // through the whole range, including the gaps between its exposures.
    let shift = noise(Vec2::new(layer as f32, 0.0), 1.0, seed ^ 0x51ba);
    layer as f32 * INTERVAL - 2.0 * (layer & 1) as f32 + 1.9 * shift
}

impl Shelves {
    pub(super) fn form(
        part: &Part,
        paint: &[[u8; 4]],
        bank: &[f32],
        seed: u32,
        detail: Detail,
        hash: &mut blake3::Hasher,
    ) -> Option<Box<Self>> {
        if !paint.iter().any(|color| color[2] > 176) {
            return None;
        }
        let fine = detail == Detail::Trees;
        let lo = part.area().min.as_vec2() * part.cell();
        let n = part.area().size().x as usize;
        let stride = (n - 1) / 16;
        let mut beds = Vec::new();
        for z in 0..16 {
            for x in 0..16 {
                let i = stride * (z * n + x);
                let corners = [i, i + stride, i + stride * n, i + stride * (n + 1)];
                if corners.iter().any(|&j| bank[j] < 4.0) || corners.iter().filter(|&&j| paint[j][2] > 176).count() < 2 {
                    continue;
                }
                let [a, b, c, d] = corners.map(|j| part.at(j / n, j % n));
                let slope = Vec2::new((b - a) + (d - c), (c - a) + (d - b)) / 16.0;
                if slope.length_squared() < 1.21 {
                    continue;
                }
                // Intersect along the steeper axis so that a diagonal wall
                // gets one row of blocks, never two crossing rows.
                let p = lo + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 8.0;
                let grade = slope + DIP;
                let axis = if grade.x.abs() >= grade.y.abs() { Vec2::X } else { Vec2::Y };
                let rise = grade.dot(axis);
                let mid = 0.25 * (a + b + c + d) + DIP.dot(p);
                let span = 4.0 * rise.abs();
                let first = ((mid - span) / INTERVAL).floor() as i32;
                let last = ((mid + span) / INTERVAL).ceil() as i32;
                for layer in first..=last {
                    let level = plane(layer, seed);
                    let offset = (level - mid) / rise;
                    if !(-4.0..4.0).contains(&offset) {
                        continue;
                    }
                    let key = seed ^ (layer as u32).wrapping_mul(0x56e9_43cd);
                    let along = noise(p, 8.0, key ^ 0x8473);
                    let center = p + axis * offset + grade.normalize().perp() * (4.8 * (along - 0.5));
                    let hard = noise(center, 13.0, key ^ 0x2711);
                    let broken = noise(center, 5.0, key ^ 0x1be1);
                    let depth = 0.12 + 1.48 * hard + 0.44 * broken;
                    if depth < if fine { 0.49 } else { 0.83 } {
                        continue;
                    }
                    beds.push(Bed {
                        center,
                        level: level + 1.9 * (broken - 0.5),
                        outward: -slope.normalize(),
                        depth,
                        seed: key,
                    });
                }
            }
        }
        // Bound the extra triangles on a tile that is entirely cliff.
        // The outer cut keeps the deepest, most visible projections.
        let limit = if fine { 384 } else { 112 };
        if beds.len() > limit {
            beds.select_nth_unstable_by(limit, |a, b| b.depth.total_cmp(&a.depth));
            beds.truncate(limit);
        }
        let mut result = Self::default();
        for bed in beds {
            result.expose(part, bank, bed, fine);
        }
        if result.faces.is_empty() {
            return None;
        }
        hash.update(b"exposed rock");
        hash.update(bytemuck::cast_slice(&result.points));
        hash.update(bytemuck::cast_slice(&result.faces));
        if fine {
            result.collision = Some(result.collider(part, lo));
        }
        Some(Box::new(result))
    }

    fn expose(&mut self, part: &Part, bank: &[f32], bed: Bed, fine: bool) {
        let random = |salt| noise(bed.center, 6.0, bed.seed ^ salt);
        let along = -bed.outward.perp();
        let length = 5.3 + 13.9 * random(21);
        let rake = 0.26 * (random(22) - 0.5);
        let fall = 0.46 + 1.72 * random(23);
        let lean = 0.32 + 0.86 * random(24);
        let count = if fine { 6 } else { 3 };
        let mut sections = Vec::with_capacity(count + 1);
        let lo = part.area().min.as_vec2() * part.cell();
        let dry = |q: Vec3| {
            let p = q.xz() - lo;
            if p.min_element() < 0.01 || p.max_element() > CELL - 0.01 {
                return false;
            }
            let Some((z, x, _)) = part.cell_at(q.xz()) else { return false };
            let n = part.area().size().x as usize;
            let i = z * n + x;
            [i, i + 1, i + n, i + n + 1].iter().all(|&j| bank[j] >= 5.0)
        };
        for i in 0..=count {
            let t = i as f32 / count as f32 - 0.5;
            let jitter = if i == 0 || i == count { 0.0 } else { 0.62 * (random(30 + i as u32) - 0.5) };
            let run = length * (t + jitter / count as f32);
            let mut p = bed.center + along * run;
            let damage = noise(p, 2.6, bed.seed ^ 0x75fd);
            let target = bed.level + rake * run + 0.47 * (damage - 0.5);
            // Follow the actual triangles until the layer ends or the
            // hillside turns away. Project only along the outward axis,
            // so adjacent cross sections can never exchange places.
            let mut seated = false;
            for _ in 0..3 {
                let Some((height, slope)) = part.surface_at(p) else { break };
                let rate = -(slope + DIP).dot(bed.outward);
                if rate < 0.94 {
                    break;
                }
                let shift = (height + DIP.dot(p) - target) / rate;
                if shift.abs() < 0.04 {
                    seated = true;
                    break;
                }
                if shift.abs() > 5.0 {
                    break;
                }
                p += shift * bed.outward;
            }
            if !seated {
                if !sections.is_empty() { break; }
                continue;
            }
            let ends = 1.0 - 0.86 * (2.0 * t).abs().powi(4);
            let depth = (bed.depth * (0.52 + 0.83 * damage) * ends).clamp(0.10, 2.0);
            let drop = (fall * (0.57 + 0.74 * random(71 + i as u32)) * depth).min(3.8);
            let h = target - DIP.dot(p);
            let point = |reach: f32, down: f32| {
                let q = p + bed.outward * reach;
                Vec3::new(q.x, h - down, q.y)
            };
            // From buried root to sunlit top, chipped rim, broken face
            // and underside. The lower edge can overhang its foot.
            let profile = [
                point(-0.38, 0.0),
                point(0.86 * depth, 0.13 * depth),
                point(depth, 0.27 * depth),
                point(lean * depth, 0.28 * depth + drop),
                point(-0.28, 0.38 * depth + drop),
            ];
            if !profile.iter().copied().all(dry)
                || !part.surface_at(profile[0].xz()).is_some_and(|(y, _)| y > h)
            {
                if !sections.is_empty() { break; }
                continue;
            }
            sections.push(profile);
        }
        if sections.len() < 3 { return; }
        let start = self.faces.len();
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        // Share normals along a bed and split them at its four hard edges.
        for side in 0..4 {
            for (i, section) in sections.iter().enumerate() {
                let v = self.points.len() as u32;
                self.points.extend_from_slice(&section[side..=side + 1]);
                if i > 0 {
                    self.faces.extend([[v - 2, v - 1, v], [v, v - 1, v + 1]]);
                }
                for q in &section[side..=side + 1] {
                    min = min.min(q.xz());
                    max = max.max(q.xz());
                }
            }
        }
        for (i, end) in [0, sections.len() - 1].into_iter().enumerate() {
            let v = self.points.len() as u32;
            self.points.extend(sections[end]);
            for j in 1..4 {
                self.faces.push(if i == 0 { [v, v + j + 1, v + j] } else { [v, v + j, v + j + 1] });
            }
        }
        self.pieces.push((min, max, start..self.faces.len()));
    }

    pub(super) fn append(&self, mesh: &mut TriMesh) {
        let base = mesh.positions.len() as u32;
        mesh.positions.extend_from_slice(&self.points);
        mesh.uvs.extend(self.points.iter().map(|p| p.xz()));
        mesh.normals.resize(mesh.positions.len(), Vec3::ZERO);
        for &face in &self.faces {
            let [a, b, c] = face.map(|i| self.points[i as usize]);
            let normal = (b - a).cross(c - a);
            for i in face {
                mesh.normals[(base + i) as usize] += normal;
            }
            mesh.indices.push(face.map(|i| base + i));
        }
        for normal in &mut mesh.normals[base as usize..] {
            *normal = normal.normalize_or(Vec3::Y);
        }
        mesh.triangle_slots.resize(mesh.indices.len(), 0);
    }

    // The highest upward face answers a vertical query, including overhangs.
    pub(super) fn above(&self, p: Vec2, mut y: f32) -> Option<(f32, Vec2)> {
        let mut result = None;
        for (lo, hi, range) in &self.pieces {
            if p.cmplt(*lo).any() || p.cmpgt(*hi).any() {
                continue;
            }
            for face in &self.faces[range.clone()] {
                let [a, b, c] = face.map(|i| self.points[i as usize]);
                let n = (b - a).cross(c - a);
                if n.y <= 1.0e-6 { continue; }
                let inside = |u: Vec3, v: Vec3| (v - u).xz().perp_dot(p - u.xz()) <= 0.0;
                if inside(a, b) && inside(b, c) && inside(c, a) {
                    let slope = -n.xz() / n.y;
                    let top = a.y + slope.dot(p - a.xz());
                    if top > y {
                        result = Some((top, slope));
                        y = top;
                    }
                }
            }
        }
        result
    }

    fn collider(&self, part: &Part, lo: Vec2) -> ShapeData {
        // Collider positions are local to the tile centre. Omit the visual
        // skirts because they would create walls at the cell boundaries.
        let bare = part.surface();
        let center = lo + Vec2::splat(CELL * 0.5);
        let base = bare.positions.len() as u32;
        let mut indices = bare.triangles;
        indices.extend(self.faces.iter().map(|face| face.map(|i| base + i)));
        let positions = bare.positions.iter().chain(&self.points)
            .map(|p| [p.x - center.x, p.y, p.z - center.y])
            .collect::<Vec<_>>();
        ShapeData::Mesh { positions: positions.into(), indices: indices.into() }
    }
}

impl Tile {
    pub(crate) fn collider(&self) -> ShapeData {
        self.shelves.as_ref().and_then(|s| s.collision.clone()).unwrap_or_else(|| ShapeData::Heights(self.part.clone()))
    }

    pub(super) fn surface_at(&self, p: Vec2) -> Option<(f32, Vec2)> {
        let base = self.part.surface_at(p)?;
        Some(self.shelves.as_ref().and_then(|s| s.above(p, base.0)).unwrap_or(base))
    }

    pub(super) fn on_shelf(&self, place: Vec3) -> bool {
        let Some(shelves) = &self.shelves else { return false };
        let p = place.xz();
        let Some((y, _)) = self.part.surface_at(p) else { return false };
        place.y > y + 0.001 && shelves.above(p, y).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::Area;
    use glam::IVec2;

    #[test]
    fn dipping_beds_vary_in_thickness_and_stay_out_of_the_water() {
        for seed in [0, 4831, u32::MAX] {
            for height in (-400..800).step_by(7) {
                let h = height as f32;
                let first = (h / INTERVAL).floor() as i32 - 1;
                let count = (first..first + 9).filter(|&i| (h..h + 30.0).contains(&plane(i, seed))).count();
                assert!((3..=6).contains(&count));
            }
            let thin = plane(1, seed) - plane(0, seed);
            let thick = plane(2, seed) - plane(1, seed);
            assert!(thin < thick);
        }
        let part = Part::sample(Area::new(IVec2::ZERO, IVec2::splat(17)), 8.0, |p| 255.0 - 2.1 * p.x);
        let paint = vec![[0, 0, 255, 0]; 17 * 17];
        let mut bank = vec![8.0; 17 * 17];
        for row in bank.chunks_mut(17) {
            row[8..].fill(-1.0);
        }
        let build = |bank: &[f32]| Shelves::form(&part, &paint, bank, 4831, Detail::Groups, &mut blake3::Hasher::new());
        let land = build(&bank).unwrap();
        assert!(!land.faces.is_empty() && land.faces.len() <= 112 * 30);
        assert!(land.points.iter().all(|p| p.x <= 56.0));
        assert_eq!(land, build(&bank).unwrap());
        bank.fill(0.0);
        assert!(build(&bank).is_none());
    }
}
