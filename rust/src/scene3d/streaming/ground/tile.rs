use super::super::{Detail, Node, Site, World, plants::noise};
use super::{mesh::grid, smooth};
use crate::physics3d::ShapeKey;
use crate::render3d::{
    grass::GrassField,
    nanite::{self, CookOptions, NaniteMesh, SerialJobs},
};
use crate::terrain::Part;
use glam::{Vec2, Vec3};
use std::sync::Arc;

/// One immutable height field drives the visual mesh, grass, roots and collision.
#[derive(Debug)]
pub struct Tile {
    pub template: usize,
    pub key: Node,
    pub part: Part,
    pub grass: Option<GrassField>,
    pub shape: ShapeKey,
    paint: Vec<[u8; 4]>,
    habitat: Vec<Vec2>,
    edge_normals: Vec<Vec3>,
}

impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.template == other.template
            && self.part == other.part
            && self.paint == other.paint
            && self.habitat == other.habitat
            && self.edge_normals == other.edge_normals
            && self.grass.as_ref().map(|g| &g.samples) == other.grass.as_ref().map(|g| &g.samples)
    }
}

fn material(p: Vec2, site: Site, seed: u32) -> [u8; 4] {
    let stone = noise(p, 21.0, seed ^ 0x2001);
    let rock = smooth(0.43, 0.83, site.slope.length() + (stone - 0.5) * 0.37);
    let shore = 1.0 - smooth(0.0, 2.2 + stone * 2.8, site.bank);
    let soil = (1.0 - rock) * shore.max(0.42 * smooth(0.54, 0.92, site.wetness) * stone);
    let litter = (1.0 - rock - soil) * smooth(0.12, 0.84, site.trees) * (0.73 + 0.27 * noise(p, 8.5, seed ^ 0x2023));
    [(255.0 * litter) as u8, (255.0 * soil) as u8, (255.0 * rock) as u8, 255]
}

// Side, then distance along the side. Corners use the horizontal sides.
fn edge(n: usize, x: usize, z: usize) -> Option<usize> {
    if z == 0 {
        Some(x)
    } else if z == n - 1 {
        Some(n + x)
    } else if x == 0 {
        Some(2 * n + z)
    } else if x == n - 1 {
        Some(3 * n + z)
    } else {
        None
    }
}

fn dominant([red, green, blue, _]: &[u8; 4]) -> u8 {
    let layers = [255 - (red + green + blue), *red, *green, *blue];
    (0..4).max_by_key(|&i| layers[i]).unwrap() as u8
}

impl Tile {
    /// A shore has 16 intervals per side even when its node covers several cells.
    pub fn shore(key: Node, template: usize, world: &World) -> Self {
        Self::new(key, Detail::Canopy, template, world)
    }

    pub fn new(key: Node, detail: Detail, template: usize, world: &World) -> Self {
        let part = grid(key, detail, |p| world.height(p));
        let mut hash = blake3::Hasher::new();
        hash.update(b"streamed height field");
        hash.update(&part.cell().to_le_bytes());
        hash.update(bytemuck::cast_slice(part.numbers()));
        let shape = ShapeKey(hash.finalize().into());
        let n = part.area().size().x as usize;
        let mut paint = Vec::with_capacity(n * n);
        let mut habitat = Vec::with_capacity(17 * 17);
        let stride = (n - 1) / 16;
        let mut grass = (detail == Detail::Trees).then(|| {
            let low = part.numbers().iter().copied().fold(f32::INFINITY, f32::min);
            let high = part.numbers().iter().copied().fold(f32::NEG_INFINITY, f32::max);
            GrassField {
                origin: key.min(),
                spacing: part.cell(),
                size: [n as u32; 2],
                low,
                range: (high - low).max(0.01),
                blades: 225.0,
                blade_height: 0.42,
                blade_width: 0.014,
                leaves: 0.25,
                full: 7.0,
                reach: 68.0,
                patch_size: 8.0,
                patch_height: 0.66,
                patch_color: 0.74,
                own: [0.0, 0.2],
                root: [0.035, 0.066, 0.012],
                tip: [0.175, 0.246, 0.043],
                ..Default::default()
            }
        });
        let mut samples = if grass.is_some() { vec![0; n * n + (n * n).div_ceil(32)] } else { vec![] };
        let mut edge_normals = vec![Vec3::Y; 4 * n];
        for z in 0..n {
            for x in 0..n {
                let p = key.min() + Vec2::new(x as f32, z as f32) * part.cell();
                let site = world.sample(p);
                if x % stride == 0 && z % stride == 0 {
                    habitat.push(Vec2::new(site.trees, site.biome));
                }
                if let Some(i) = edge(n, x, z) {
                    edge_normals[i] = Vec3::new(-site.slope.x, 1.0, -site.slope.y).normalize();
                }
                let color = material(p, site, world.seed);
                paint.push(color);
                if let Some(field) = &grass {
                    let meadow = 1.0 - f32::from(color[0]) / 255.0;
                    let growth = smooth(0.1, 2.7, site.bank) * (1.0 - f32::from(color[2]) / 255.0) * meadow * meadow;
                    let height = (part.at(z, x) - field.low) / field.range;
                    let i = z * n + x;
                    samples[i] =
                        GrassField::shorter(GrassField::sample(height, growth), 0.45 * (1.0 - meadow) + 0.28 * (1.0 - site.wetness));
                    if x + 1 < n && z + 1 < n && part.is_rising(z, x) {
                        samples[n * n + i / 32] |= 1 << (i % 32);
                    }
                }
            }
        }
        if let Some(field) = &mut grass {
            // The fine border already lies on the coarser line. Interpolate its
            // light and layer masks on the same line, including the skirt.
            for along in 0..n {
                let offset = along % stride;
                if offset == 0 {
                    continue;
                }
                let t = offset as f32 / stride as f32;
                for (x, z, dx, dz) in [(along, 0, 1, 0), (along, n - 1, 1, 0), (0, along, 0, 1), (n - 1, along, 0, 1)] {
                    let at = |i| (x - offset * dx + i * dx, z - offset * dz + i * dz);
                    let (ax, az) = at(0);
                    let (bx, bz) = at(stride);
                    let a = edge_normals[edge(n, ax, az).unwrap()];
                    let b = edge_normals[edge(n, bx, bz).unwrap()];
                    edge_normals[edge(n, x, z).unwrap()] = a.lerp(b, t).normalize();
                    let (a, b) = (paint[az * n + ax], paint[bz * n + bx]);
                    paint[z * n + x] =
                        std::array::from_fn(|i| ((a[i] as usize * (stride - offset) + b[i] as usize * offset) / stride) as u8);
                }
            }
            field.samples = samples.into();
            field.under = paint.iter().map(dominant).collect();
        }
        Self { template, key, part, grass, shape, paint, habitat, edge_normals }
    }

    /// Tree density and biome, sampled at 17 by 17 points on every level.
    /// Each row runs along X. The last row and column lie on the far edges.
    pub fn habitat(&self) -> &[Vec2] {
        &self.habitat
    }

    pub fn mesh(&self) -> nanite::mesh3d::TriMesh {
        let mut mesh = crate::assets3d::ground::mesh_of(&self.part);
        let n = self.part.area().size().x as usize;
        let mut colors = Vec::with_capacity(mesh.positions.len());
        for (p, normal) in mesh.positions.iter().zip(&mut mesh.normals) {
            let at = ((Vec2::new(p.x, p.z) - self.key.min()) / self.part.cell()).as_uvec2();
            let (x, z) = (at.x as usize, at.y as usize);
            if let Some(i) = edge(n, x, z) {
                *normal = self.edge_normals[i];
            }
            colors.push(self.paint[z * n + x]);
        }
        mesh.colors = Some(colors);
        mesh
    }

    /// Mesh cooking is part of worker preparation. The cell cut already selects the LOD.
    pub(crate) fn cook(&self) -> Result<Arc<NaniteMesh>, nanite::CookError> {
        let mesh = self.mesh();
        let options = CookOptions { finest_only: true, sdf_resolution: 0, ..Default::default() };
        nanite::cook(&mesh, &options, &SerialJobs).map(Arc::new)
    }

    /// Interpolate the vertex mask on the same triangle that the physics ray hit.
    pub(crate) fn shares(&self, p: Vec2) -> Option<[f32; 4]> {
        let at = (p - self.key.min()) / self.part.cell();
        let n = self.part.area().size().x as usize;
        if !at.is_finite() || at.min_element() < 0.0 || at.max_element() > (n - 1) as f32 {
            return None;
        }
        let base = at.floor().min(Vec2::splat((n - 2) as f32));
        let f = at - base;
        let (x, z) = (base.x as usize, base.y as usize);
        let i = z * n + x;
        let [a, b, c, d] = [i, i + 1, i + n, i + n + 1].map(|j| {
            let [r, g, b, _] = self.paint[j];
            Vec3::new(r as f32, g as f32, b as f32) / 255.0
        });
        let rgb = if self.part.is_rising(z, x) {
            if f.x >= f.y { a + (b - a) * f.x + (d - b) * f.y } else { a + (d - c) * f.x + (c - a) * f.y }
        } else if f.element_sum() <= 1.0 {
            a + (b - a) * f.x + (c - a) * f.y
        } else {
            d + (c - d) * (1.0 - f.x) + (b - d) * (1.0 - f.y)
        };
        Some([(1.0 - rgb.element_sum()).max(0.0), rgb.x, rgb.y, rgb.z])
    }
}
