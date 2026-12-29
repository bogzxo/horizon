//! The top occupied layer of each column in an irregular stand. Coarser
//! levels use wider columns. Empty columns need no vertex or index storage.
use super::{Node, Placement, World, ground::Tile, plants::noise};
use crate::render3d::nanite::{
    self, CookOptions, NaniteMesh, SerialJobs,
    mesh3d::{MaterialSlot, TriMesh},
};
use glam::{Affine3, Vec2, Vec3};
use std::sync::Arc;

const STEPS: usize = 64;
const STEP: f32 = super::CELL / STEPS as f32;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Column {
    centre: Vec2,
    top: f32,
    light: f32,
    color: Vec3,
}

/// Rasterise the original trees into two metre columns on the worker. A tile
/// only retains the cooked surface. Adjacent tiles read the same border trees.
pub(super) struct Field {
    origin: Vec2,
    columns: Vec<Column>,
}

impl Field {
    pub fn new(key: Node) -> Self {
        Self { origin: key.min(), columns: vec![Column::default(); (STEPS + 1).pow(2)] }
    }

    /// An authored field can lie over a height file, a model or both.
    /// Its caller supplies the ground below each occupied column.
    pub fn surface(&self, mesh: &mut TriMesh, colors: &mut Vec<[u8; 4]>, scale: f32, ground: impl Fn(Vec2) -> f32) {
        let mut at = vec![u32::MAX; self.columns.len()];
        let gaps = crate::render3d::trial::CROWN_GAPS.on() && scale < 4.0;
        let leaves = crate::render3d::trial::CANOPY_LEAF.on();
        let mut owners = if gaps { vec![Vec2::ZERO; mesh.positions.len()] } else { Vec::new() };
        let density = self.columns.iter().filter(|c| c.top > 0.0).count() as f32 / self.columns.len() as f32;
        let stride = STEPS + 1;
        for (i, &column) in self.columns.iter().enumerate() {
            if column.top <= 0.0 {
                continue;
            }
            let offset = Vec2::new((i % stride) as f32, (i / stride) as f32) * (STEP * scale);
            let p = self.origin * scale + offset;
            at[i] = mesh.positions.len() as u32;
            if gaps {
                owners.push(column.centre * scale);
            }
            mesh.positions.push(Vec3::new(p.x, ground(p) + column.top, p.y));
            mesh.normals.push(Vec3::ZERO);
            mesh.uvs.push(offset / 4.0);
            colors.push(crown_color(column, &Caps::default(), density, leaves));
        }
        crown_faces(&at, &owners, mesh, colors, STEP * scale, STEPS, gaps);
    }

    pub fn cover(&mut self, p: Vec2, scale: f32, yaw: f32, crown: &super::CrownProfile, tint: u32) {
        // A triangle needs three occupied corners. Sample the rim as well as
        // the centre, so a small crown keeps its outline at grazing angles.
        let core = (crown.radius * scale).max(STEP);
        let radius = core + STEP;
        let centre = p - self.origin;
        let rotation = glam::Mat2::from_angle(yaw);
        let to_grid = rotation * (4.5 / core);
        let lo = ((centre - Vec2::splat(radius)) / STEP).ceil().as_uvec2();
        let hi = ((centre + Vec2::splat(radius)) / STEP).floor().as_uvec2();
        let [r, g, b, _] = tint.to_le_bytes();
        let color = Vec3::from(crown.color) * Vec3::new(r as f32, g as f32, b as f32) / 255.0;
        let peak = scale * crown.height;
        for z in lo.y as usize..=(hi.y as usize).min(STEPS) {
            for x in lo.x as usize..=(hi.x as usize).min(STEPS) {
                let point = self.origin + Vec2::new(x as f32, z as f32) * STEP;
                let distance = point.distance_squared(p);
                if distance >= radius * radius {
                    continue;
                }
                let top = if crown.heights.is_empty() {
                    let q = (distance / (core * core)).min(1.0);
                    let level = if crown.pointed { 1.0 - q.sqrt() } else { (1.0 - q).sqrt() };
                    peak * (0.29 + 0.71 * level)
                } else {
                    // Sample the closest point in the column to the trunk as well as
                    // the centre. A sliver of foliage along the rim sits below its tip.
                    let delta = point - p;
                    let sample = |offset: Vec2| {
                        let uv = (to_grid * offset + Vec2::splat(4.5)).floor().as_ivec2();
                        if (0..9).contains(&uv.x) && (0..9).contains(&uv.y) {
                            scale * crown.heights[(uv.y * 9 + uv.x) as usize]
                        } else {
                            0.0
                        }
                    };
                    let closest = delta - delta.clamp(Vec2::splat(-STEP * 0.5), Vec2::splat(STEP * 0.5));
                    sample(delta).max(sample(closest) * 0.62)
                };
                let column = &mut self.columns[z * (STEPS + 1) + x];
                if top > column.top {
                    *column = Column { centre: p, top, light: peak, color };
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn both_sides_of_a_border_sample_the_same_crowns() {
    let mut left = Field::new(Node { x: -1, z: 0, level: 0 });
    let mut right = Field::new(Node { x: 0, z: 0, level: 0 });
    for (i, x) in [-4.0, -1.0, 0.5, 2.0, 3.0].into_iter().enumerate() {
        let crown = super::CrownProfile { heights: vec![], radius: 4.5, height: 8.0, pointed: i % 2 == 0, color: [0.15, 0.3, 0.07] };
        for field in [&mut left, &mut right] {
            field.cover(Vec2::new(x, 22.0 * i as f32 + 1.0), 1.0, 0.0, &crown, u32::MAX);
        }
    }
    let mut occupied = 0;
    for row in 0..=STEPS {
        let i = row * (STEPS + 1);
        assert_eq!(left.columns[i + STEPS], right.columns[i]);
        occupied += usize::from(right.columns[i].top > 0.0);
    }
    assert!(occupied >= 10);
}

#[cfg(test)]
#[test]
fn the_sampled_crown_turns_with_the_model() {
    let mut crown = super::CrownProfile { heights: vec![0.0; 81], radius: 4.5, height: 8.0, pointed: false, color: [0.1; 3] };
    crown.heights[4 * 9 + 6] = 8.0;
    let key = Node { x: 0, z: 0, level: 0 };
    let mut a = Field::new(key);
    let mut b = Field::new(key);
    let p = Vec2::splat(12.0);
    a.cover(p, 1.0, 0.0, &crown, u32::MAX);
    b.cover(p, 1.0, std::f32::consts::FRAC_PI_2, &crown, u32::MAX);
    let east = 6 * (STEPS + 1) + 7;
    let north = 5 * (STEPS + 1) + 6;
    assert_eq!((a.columns[east].top, a.columns[north].top), (8.0, 0.0));
    assert_eq!((b.columns[east].top, b.columns[north].top), (0.0, 8.0));
}

#[cfg(test)]
#[test]
fn a_small_tree_keeps_a_surface_between_samples() {
    let crown = super::CrownProfile { heights: vec![], radius: 1.0, height: 6.0, pointed: true, color: [0.05, 0.2, 0.02] };
    for x in [9.0, 9.5, 10.0] {
        let mut field = Field::new(Node { x: 0, z: 0, level: 0 });
        field.cover(Vec2::new(x, 9.0), 1.0, 0.0, &crown, u32::MAX);
        for z in [4, 5] {
            for i in [4, 5] {
                let column = field.columns[z * (STEPS + 1) + i];
                assert!(column.top > 0.0 && column.color.y > column.color.x);
            }
        }
    }
}

// A crown overlaps several height samples. Evaluate its seed once, then compare
// only the nine neighbouring crowns at each point of the canopy.
struct Crown {
    centre: Vec2,
    threshold: f32,
    radius_sq: f32,
    height: f32,
    light: f32,
}

impl Crown {
    fn new(origin: Vec2, spacing: f32, seed: u32) -> Self {
        let rand = |k| noise(origin, spacing, seed ^ k);
        // Include the footprint of the sample. With a sub-cell radius a
        // whole stand used to disappear when one triangle corner was bare.
        let radius = spacing * (0.82 + 0.27 * rand(952));
        Self {
            centre: origin + spacing * (Vec2::splat(0.09) + Vec2::new(rand(253), rand(822)) * 0.82),
            threshold: rand(991),
            radius_sq: radius * radius,
            height: 0.83 + 0.26 * rand(824),
            light: 0.95 + 0.10 * rand(220),
        }
    }
}

// Preserve the mix of crown shapes as well as colour when a single
// canopy sample covers several trees.
#[derive(Clone, Copy)]
pub(super) struct Tops {
    pub color: Vec3,
    pub height: f32,
    pub pointed: f32,
}

impl Tops {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            color: self.color.lerp(other.color, t),
            height: self.height + t * (other.height - self.height),
            pointed: self.pointed + t * (other.pointed - self.pointed),
        }
    }
}

fn crown_color(column: Column, caps: &Caps, density: f32, canopy_leaf: bool) -> [u8; 4] {
    let top = column.top;
    if canopy_leaf {
        return caps.leaves(column);
    }
    // The surface represents many leaves with different orientations and
    // gaps. Its projected area receives less light than a solid roof.
    let shade = 0.16 + 0.32 * (top / column.light).min(1.0);
    let leaf = column.color * (255.0 * shade);
    // The outer leaves of a column receive more light than its interior.
    let shelter = 0.52 * (column.light - top).max(0.0);
    let sky = super::visibility::sky(top, top + shelter, density);
    [leaf.x as u8, leaf.y as u8, leaf.z as u8, sky]
}

fn crown_faces(at: &[u32], owners: &[Vec2], mesh: &mut TriMesh, colors: &mut Vec<[u8; 4]>, width: f32, n: usize, gaps: bool) {
    let stride = n + 1;
    for z in 0..n {
        for x in 0..n {
            let i = z * stride + x;
            let [a, b, c, d] = [at[i], at[i + 1], at[i + stride], at[i + stride + 1]];
            let faces = if b == u32::MAX || c == u32::MAX { [[a, c, d], [a, d, b]] } else { [[a, c, b], [b, c, d]] };
            for face in faces {
                if face.contains(&u32::MAX) {
                    continue;
                }
                let face = if gaps {
                    let Some(trimmed) = crown_face(face, owners, mesh, colors, width) else {
                        continue;
                    };
                    trimmed
                } else {
                    face
                };
                let [p, q, r] = face.map(|i| mesh.positions[i as usize]);
                let normal = (q - p).cross(r - p);
                for index in face {
                    mesh.normals[index as usize] += normal;
                }
                mesh.indices.push(face);
            }
        }
    }
}

// A triangle with two samples of one crown ends on that crown's shaded rim.
// A third, unrelated tip supplies only a horizontal direction. Its height and
// colour cannot stretch a sheet of leaves across the space between trees.
fn crown_face(
    mut face: [u32; 3],
    owners: &[Vec2],
    mesh: &mut TriMesh,
    colors: &mut Vec<[u8; 4]>,
    width: f32,
) -> Option<[u32; 3]> {
    let [a, b, c] = face.map(|i| owners[i as usize]);
    if a == b && b == c {
        return Some(face);
    }
    if a != b {
        if b == c {
            face.rotate_left(1);
        } else if a == c {
            face.rotate_left(2);
        } else {
            return None;
        }
    }
    let [i, j, k] = face.map(|i| i as usize);
    let middle = (mesh.positions[i] + mesh.positions[j]) * 0.5;
    let mut edge = middle.lerp(mesh.positions[k], 0.62);
    edge.y = middle.y - width.min(3.0) * 0.65;
    face[2] = mesh.positions.len() as u32;
    mesh.positions.push(edge);
    mesh.normals.push(Vec3::ZERO);
    mesh.uvs.push((mesh.uvs[i] + mesh.uvs[j]) * 0.5);
    let mut rim = colors[i];
    for (channel, other) in rim[..3].iter_mut().zip(colors[j]) {
        *channel = ((u16::from(*channel) + u16::from(other)) * 3 / 10) as u8;
    }
    colors.push(rim);
    Some(face)
}

#[test]
fn a_crown_ends_before_its_neighbours_tip() {
    let face = [0, 1, 2];
    let mut mesh = TriMesh {
        positions: vec![Vec3::new(0., 10., 0.), Vec3::new(0., 10., 2.), Vec3::new(2., 40., 0.)],
        normals: vec![Vec3::ZERO; 3],
        uvs: vec![Vec2::ZERO; 3],
        ..Default::default()
    };
    let mut colors = vec![[100, 80, 50, 240]; 3];
    let x = Vec2::X;
    let z = Vec2::Y;
    assert_eq!(crown_face(face, &[x; 3], &mut mesh, &mut colors, 2.), Some(face));
    assert_eq!(crown_face(face, &[x, z, -x], &mut mesh, &mut colors, 2.), None);
    for order in [face, [1, 2, 0], [2, 0, 1]] {
        let [i, j, k] = crown_face(order, &[x, x, z], &mut mesh, &mut colors, 2.).unwrap();
        assert_eq!([i, j], [0, 1]);
        let rim = mesh.positions[k as usize];
        assert!(rim.y < 10. && (0.0..2.0).contains(&rim.x));
        assert_eq!(colors[k as usize], [60, 48, 30, 240]);
    }
}

// A coarse column represents the visible leaves on several crowns.
// The height of a column between two tips is not a depth of foliage
// above it. Average the exposed cap before quantizing the sky fraction.
#[derive(Default)]
struct Caps {
    area: f32,
    height: f32,
}

impl Caps {
    fn add(&mut self, area: f32, height: f32) {
        self.area += area;
        self.height += area * height;
    }

    fn leaves(&self, column: Column) -> [u8; 4] {
        let peak = (column.top / column.light).clamp(0.0, 1.0);
        let mean = if self.area > 0.0 { self.height / self.area } else { peak };
        // An exposed hemispherical cap sees (1 + normal.y) / 2 of
        // the sky. Keep the local tip as well as the neighbouring caps.
        let up = (0.5 * (peak + mean)).clamp(0.0, 1.0);
        let sky = 0.5 + 0.5 * up;
        // Random leaf orientations present half their area on average.
        // Keep the measured stand colour and its variation towards the rim.
        let projected = 0.5 + 0.16 * (peak - 0.5);
        let leaf = (column.color * (255.0 * projected)).round();
        [leaf.x as u8, leaf.y as u8, leaf.z as u8, (255.0 * sky).round() as u8]
    }
}

#[test]
fn crown_exposure_uses_projected_area_and_preserves_stand_colour() {
    let mut caps = Caps::default();
    caps.add(1.0, 1.0);
    caps.add(3.0, 0.5);
    let mut column = Column { top: 5.0, light: 10.0, color: Vec3::new(0.08, 0.13, 0.03), ..Default::default() };
    let middle = caps.leaves(column);
    assert_eq!(middle, [10, 17, 4, 199]);
    column.top = 1.0;
    let rim = caps.leaves(column);
    column.top = 10.0;
    let tip = caps.leaves(column);
    assert!(rim[1] < middle[1] && middle[1] < tip[1]);
    assert!(rim[3] < middle[3] && middle[3] < tip[3]);
    // The three-bit lighting field must retain some light at the rim.
    assert!((7.0 * rim[3] as f32 / 255.0).round() >= 1.0);
    assert_eq!(Caps::default().leaves(column)[3], 255);
}

pub(super) fn build(
    key: Node,
    template: usize,
    world: &World,
    tile: &Tile,
    stands: Option<&Field>,
    forest: &[Tops],
) -> Option<(Placement, Arc<NaniteMesh>)> {
    let n = if stands.is_some() { STEPS } else { 32 };
    let width = key.size() / n as f32;
    let stride = n + 1;
    let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("Canopy")], ..Default::default() };
    let mut colors = Vec::new();
    let mut at = vec![u32::MAX; stride * stride];
    let seed = world.seed;
    // The coarser tiles start at eight times their own width. At
    // 1080p a six metre crown then spans about three pixels on level
    // one and less than two on level two. Filter out the gaps there.
    let gaps = world.land.crown_gaps && key.level < 2;
    let mut owners = Vec::new();
    // At the coarsest levels a clump must span more than one sample
    // for neighbouring columns to resolve its outline.
    let spacing = if gaps { width * 1.85 } else { width }.max(5.9);
    let start = (key.min() / spacing).floor().as_ivec2() - glam::IVec2::ONE;
    let end = ((key.min() + Vec2::splat(key.size())) / spacing).floor().as_ivec2() + glam::IVec2::ONE;
    let cols = (end.x - start.x + 1) as usize;
    let crowns: Vec<_> = if stands.is_some() {
        Vec::new()
    } else {
        (start.y..=end.y)
            .flat_map(|j| (start.x..=end.x).map(move |i| Crown::new(Vec2::new(i as f32, j as f32) * spacing, spacing, seed)))
            .collect()
    };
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
            let mut caps = Caps::default();
            let column = if let Some(stands) = stands {
                stands.columns[z * stride + x]
            } else {
                if sample.x <= 0.01 {
                    continue;
                }
                let base = (p / spacing).floor().as_ivec2() - start;
                let first = (base.y as usize - 1) * cols + base.x as usize - 1;
                let mut top = 0.0;
                let mut centre = Vec2::ZERO;
                let row = |j: usize| forest[j].lerp(forest[j + 1], f.x);
                let stand = row(i).lerp(row(i + 17), f.y);
                let mut light = 1.0;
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
                        let round = share.sqrt();
                        let cone = 1.0 - (1.0 - share).sqrt();
                        let shape = round + (cone - round) * stand.pointed;
                        if world.land.canopy_leaf {
                            caps.add(crown.radius_sq * share, shape);
                        }
                        let h = stand.height * (0.15 + 0.85 * crown.height * shape);
                        if h > top {
                            top = h;
                            centre = crown.centre;
                            light = crown.light;
                        }
                    }
                }
                if !gaps {
                    let cover = ((sample.x - 0.38) / 0.36).clamp(0.0, 1.0);
                    top = top.max((0.68 - 0.22 * stand.pointed) * stand.height * cover);
                }
                Column { centre, top, light: stand.height.max(0.1), color: stand.color * light }
            };
            let top = column.top;
            if top <= 0.0 || world.network.bank(p, seed).distance < 3.0 {
                continue;
            }
            let (y, _) = tile.part.surface_at(p)?;
            at[z * stride + x] = mesh.positions.len() as u32;
            if gaps {
                owners.push(column.centre);
            }
            mesh.positions.push(Vec3::new(p.x, y + top, p.y));
            mesh.normals.push(Vec3::ZERO);
            mesh.uvs.push(offset / 4.0);
            colors.push(crown_color(column, &caps, sample.x, world.land.canopy_leaf));
        }
    }
    crown_faces(&at, &owners, &mut mesh, &mut colors, width, n, gaps);
    if gaps && !mesh.indices.is_empty() {
        // A view through a break in the canopy sees shaded branches.
        // Use the terrain's continuous stand map to leave real clearings
        // and waterways open. This layer needs only one vertex per site.
        let mut inside = [u32::MAX; 17 * 17];
        for (i, site) in field.iter().enumerate() {
            if site.x <= 0.23 {
                continue;
            }
            let offset = Vec2::new((i % 17) as f32, (i / 17) as f32) * (key.size() / 16.0);
            let p = key.min() + offset;
            if world.network.bank(p, seed).distance < 3.0 {
                continue;
            }
            let (base, _) = tile.part.surface_at(p)?;
            let stand = if let Some(stands) = stands {
                // The fine level has a 4 by 4 shadow summary. Its actual
                // two metre samples identify the crown and any opening.
                let index = ((i / 17) * stride + i % 17) * (n / 16);
                let tip = stands.columns[index];
                if tip.top <= 0.0 {
                    continue;
                }
                Tops { color: tip.color, height: tip.light, pointed: 0.0 }
            } else {
                forest[i]
            };
            let density = ((site.x - 0.23) / 0.42).clamp(0.0, 1.0);
            let height = stand.height * (0.18 + 0.23 * density);
            let leaf = stand.color * (255.0 * (0.16 + 0.09 * key.level as f32));
            inside[i] = mesh.positions.len() as u32;
            mesh.positions.push(Vec3::new(p.x, base + height, p.y));
            mesh.normals.push(Vec3::Y);
            mesh.uvs.push(offset / 4.0);
            colors.push([leaf.x as u8, leaf.y as u8, leaf.z as u8, super::visibility::sky(height, stand.height, site.x)]);
        }
        for z in 0..16 {
            for x in 0..16 {
                let i = z * 17 + x;
                let [a, b, c, d] = [inside[i], inside[i + 1], inside[i + 17], inside[i + 18]];
                let faces = if b == u32::MAX || c == u32::MAX { [[a, c, d], [a, d, b]] } else { [[a, c, b], [b, c, d]] };
                mesh.indices.extend(faces.into_iter().filter(|face| !face.contains(&u32::MAX)));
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
