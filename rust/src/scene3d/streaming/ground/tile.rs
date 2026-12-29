use super::super::{Detail, Node, Site, World, plants::noise};
use super::smooth;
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
    pub(crate) population_change: [i64; 2],
    pub(in crate::scene3d::streaming) plants: super::super::obstacles::Plants,
    pub template: usize,
    pub detail: Detail,
    pub key: Node,
    pub part: Part,
    pub grass: Option<GrassField>,
    pub shape: ShapeKey,
    pub(super) faces: Option<Box<super::cliffs::Faces>>,
    pub(super) paint: Vec<[u8; 4]>,
    habitat: Vec<Vec2>,
    normals: Vec<Vec3>,
    bank_height: Vec<f32>,
}

impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.template == other.template
            && self.detail == other.detail
            && self.part == other.part
            && self.shape == other.shape
            && self.paint == other.paint
            && self.habitat == other.habitat
            && self.normals == other.normals
            && self.bank_height == other.bank_height
            && self.grass.as_ref().map(|g| &g.samples) == other.grass.as_ref().map(|g| &g.samples)
    }
}

fn rock_share(p: Vec2, site: Site, stone: f32, world: &World) -> f32 {
    let grade = site.slope.length();
    let exposure = smooth(-65.0, 230.0, site.height);
    let fracture = noise(p, 76.0, world.seed ^ 0x2019);
    // Grass holds the slope to about 42 degrees. Broken ledges and
    // exposures interrupt the transition without changing the height grid.
    let weathered = 0.19 * (stone - 0.5) + 0.16 * (fracture - 0.5) + 0.08 * (exposure - 0.5);
    let face = smooth(0.84, 1.21, grade + weathered);
    let loose = site.scree * (0.38 + 0.49 * stone);
    let face = face + (1.0 - face) * loose;
    // Loose stone accumulates below a ledge. Look uphill in world metres,
    // including across tile boundaries, irrespective of the current grid.
    if !(0.17..0.77).contains(&grade) || site.bank < 3.0 || stone < 0.18 {
        return face;
    }
    let run = 11.0 + 14.0 * fracture;
    let rise = world.bed_height(p + site.slope * (run / grade)) - site.height;
    let ledge = smooth(0.09, 0.43, rise / run - grade);
    let apron = smooth(0.17, 0.43, grade) * (1.0 - smooth(0.59, 0.77, grade));
    let depth = 0.21 + 0.16 * exposure;
    let scree = apron * ledge * smooth(0.18, 0.68, stone) * depth;
    face + (1.0 - face) * scree
}

fn material(p: Vec2, site: Site, world: &World, talus: f32) -> [u8; 4] {
    let seed = world.seed;
    let stone = noise(p, 21.0, seed ^ 0x2001);
    let rock = rock_share(p, site, stone, world);
    // Low shelves carry damp soil further inland. Exposed points grow
    // sedge almost to the water, interrupting a continuous band of mud.
    let shore = if site.bank < 8.0 {
        let pocket = noise(p, 12.0, seed ^ 0x20ad);
        if world.land.shore_mix {
            let bar = smooth(0.30, 0.87, pocket + 0.46 * (stone - 0.5));
            let flat = 1.0 - smooth(0.08, 0.45, site.bank_height);
            let margin = 0.35 + (0.66 + 2.7 * bar) * flat;
            (1.0 - smooth(0.0, margin, site.bank)) * (0.22 + 0.78 * bar)
        } else {
            let margin = 0.72 + 5.1 * pocket * pocket + 1.9 * stone;
            let shallow = 1.0 - smooth(0.04, 0.23 + 0.58 * pocket, site.bank_height);
            (1.0 - smooth(0.0, margin, site.bank)) * (0.41 + 0.59 * shallow)
        }
    } else {
        0.0
    };
    // Narrow worn strips split and fade on the flatter parts of open slopes.
    let trail = (noise(p, 38.0, seed ^ 0x20a7) + 0.09 * (stone - 0.5) - 0.5).abs();
    let worn = (1.0 - smooth(0.008, 0.068, trail))
        * smooth(0.48, 0.91, noise(p, 64.0, seed ^ 0x20a8))
        * (1.0 - smooth(0.22, 0.52, site.slope.length()))
        * (1.0 - site.trees);
    let damp = smooth(0.39, 0.92, site.wetness) * (0.16 + 0.41 * stone);
    // Moist roots support grass well above the exposed strip of mud.
    let damp = if world.land.shore_mix {
        damp * (0.18 + 0.82 * smooth(1.0, 26.0, site.bank))
    } else {
        damp
    };
    let soil = (1.0 - rock) * shore.max(damp.max(0.9 * worn));
    let litter = (1.0 - rock - soil) * smooth(0.12, 0.84, site.trees) * (0.73 + 0.27 * noise(p, 8.5, seed ^ 0x2023));
    // RGB blends the four materials. Alpha carries the very same density
    // that the blades and tuft meshes read, beyond the last tuft.
    // Roots fit on ledges too thin for the woody understory. A bare
    // bank keeps its existing soil mask even where the river is steep.
    let ledge = smooth(0.52, 0.76, site.slope.length()) * smooth(2.4, 8.0, site.bank);
    let turf = ledge * (0.44 + 0.36 * site.wetness) * (1.0 - site.trees);
    let growth = smooth(0.02, 0.63, site.understory.max(turf));
    // A low mat under closed crowns survives on less light than tall
    // grass. Moist patches also replace some leaf litter with moss.
    let moss = if litter > 0.0 {
        (0.29 + 0.71 * smooth(0.08, 0.76, site.wetness)) * smooth(0.17, 0.79, noise(p, 6.0, seed ^ 0x2024))
    } else {
        0.0
    };
    let mat = litter * (0.042 + 0.17 * moss) * (1.0 - smooth(0.38, 0.71, site.slope.length()));
    // Small islands of shade grass survive where the meadow ends. Keep
    // the same coordinates at all grid spacings, including tile joins.
    let shade = if world.land.forest_floor && site.trees > 0.17 {
        let patch = noise(p, 5.5, seed ^ 0xa602) * 0.62 + noise(p, 15.0, seed ^ 0xa603) * 0.38;
        smooth(0.17, 0.63, site.trees) * (0.22 + 0.78 * smooth(0.24, 0.72, patch))
            * (0.35 + 0.32 * site.wetness + 0.19 * site.understory) * (1.0 - smooth(0.38, 0.71, site.slope.length()))
    } else {
        0.0
    };
    // Apply gaps to the final density. Otherwise the underlying
    // meadow and moss refill the spaces between shade tufts.
    let mut rooted = (growth * (1.0 - litter)).max(mat).max(shade);
    if world.land.forest_floor && site.trees > 0.17 {
        let clump = smooth(0.28, 0.72, noise(p, 3.8, seed ^ 0x8c21));
        rooted *= 1.0 - smooth(0.17, 0.75, site.trees) * (0.66 - 0.62 * clump);
    }
    let density = rooted * (1.0 - rock) * (1.0 - smooth(0.28, 0.8, soil)) * smooth(0.0, 0.56, site.bank);
    let leaves = litter * (1.0 - 0.72 * moss);
    // A film of earth carried down the cliff records the wet streak in
    // the existing soil layer. Take its share from rock alone.
    let silt = rock * (0.14 * site.runoff + talus * (0.16 + 0.19 * stone));
    [
        (255.0 * leaves) as u8,
        (255.0 * (soil + silt)) as u8,
        (255.0 * (rock - silt)) as u8,
        (255.0 * density + 0.5) as u8,
    ]
}

fn dominant([red, green, blue, _]: &[u8; 4]) -> u8 {
    let layers = [255 - (red + green + blue), *red, *green, *blue];
    (0..4).max_by_key(|&i| layers[i]).unwrap() as u8
}

// One density field for the layers of the forest. At the finest level a
// sample spans eight metres, about a crown width. Interpolate even on the
// fine mesh so a change of detail cannot move the edge of a clearing.
fn stand_at(habitat: &[Vec2], stride: usize, x: usize, z: usize) -> u32 {
    let column = (x / stride).min(15);
    let row = (z / stride).min(15);
    let i = row * 17 + column;
    let corner = |j: usize| (habitat[j].x.clamp(0.0, 1.0) * 15.0).round();
    let blend = |a: f32, b: f32, offset: usize| a + (b - a) * offset as f32 / stride as f32;
    let line = |j| blend(corner(j), corner(j + 1), x - column * stride);
    blend(line(i), line(i + 17), z - row * stride).round() as u32
}

impl Tile {
    pub(crate) fn batches(&self) -> &[super::super::obstacles::Batch] {
        &self.plants.batches
    }

    /// Large shore nodes retain extra intervals to resolve the waterline.
    pub fn shore(key: Node, template: usize, world: &World) -> Self {
        Self::new(key, Detail::Canopy, template, world)
    }

    pub fn new(key: Node, detail: Detail, template: usize, world: &World) -> Self {
        Self::with_sites(key, detail, template, world, &Default::default(), |_, _| {})
    }

    pub(in crate::scene3d::streaming) fn with_sites(
        key: Node,
        detail: Detail,
        template: usize,
        world: &World,
        edits: &super::super::edits::Snapshot,
        mut visit: impl FnMut(Vec2, Site),
    ) -> Self {
        let (part, sites) = super::mesh::streamed_grid(key, detail, world, edits);
        let painted = edits.has_paint();
        let mut hash = blake3::Hasher::new();
        hash.update(b"streamed height field");
        hash.update(&part.cell().to_le_bytes());
        hash.update(bytemuck::cast_slice(part.numbers()));
        let shape = ShapeKey(hash.finalize().into());
        let n = part.area().size().x as usize;
        let mut paint = Vec::with_capacity(n * n);
        let mut habitat = Vec::with_capacity(17 * 17);
        let stride = (n - 1) / 16;
        let mut grass = detail.undergrowth().then(|| {
            let low = part.numbers().iter().copied().fold(f32::INFINITY, f32::min);
            let high = part.numbers().iter().copied().fold(f32::NEG_INFINITY, f32::max);
            GrassField {
                origin: key.min(),
                spacing: part.cell(),
                size: [n as u32; 2],
                low,
                range: (high - low).max(0.01),
                blades: 225.0,
                blade_height: 0.55,
                blade_width: 0.014,
                leaves: 0.25,
                full: 7.0,
                reach: 106.0,
                patch_size: 8.0,
                patch_height: 0.58,
                patch_color: 0.74,
                own: [0.58, 0.22],
                root: [0.012, 0.026, 0.004],
                tip: [0.175, 0.246, 0.043],
                ..Default::default()
            }
        });
        let mut samples = if grass.is_some() { vec![0; n * n + (n * n).div_ceil(32)] } else { vec![] };
        let mut normals = Vec::with_capacity(n * n);
        let mut bank_height = Vec::with_capacity(n * n);
        for z in 0..n {
            for x in 0..n {
                let p = key.min() + Vec2::new(x as f32, z as f32) * part.cell();
                let (site, rock) = sites[z * n + x];
                bank_height.push(site.bank_height);
                if x % stride == 0 && z % stride == 0 {
                    visit(p, site);
                    habitat.push(Vec2::new(site.trees, site.biome));
                }
                // Flat shelves of exposed rock remain bare even where
                // the lip bends the surface normal towards the sky.
                let mut slope = world.land.rock_slope(p, site.slope, rock);
                if painted {
                    slope += edits.slope(p);
                }
                normals.push(Vec3::new(-slope.x, 1.0, -slope.y).normalize());
                let mut color = material(p, site, world, rock.talus);
                if painted {
                    let change = edits.sample(p);
                    if let Some(rgb) = change.layers {
                        color[..3].copy_from_slice(&rgb);
                    }
                    if let Some(grass) = change.grass {
                        color[3] = grass;
                    }
                }
                paint.push(color);
                if let Some(field) = &grass {
                    let growth = f32::from(color[3]) / 255.0;
                    let height = (part.at(z, x) - field.low) / field.range;
                    let i = z * n + x;
                    let cut = 0.35 * (1.0 - site.understory) + 0.43 * (1.0 - growth);
                    let cut = if world.land.forest_floor {
                        // Long blades in openings and short mats below the crowns.
                        let shade = smooth(0.18, 0.75, site.trees);
                        let clipped = 0.45 + 0.35 * (1.0 - growth) - 0.23 * site.understory;
                        cut + (clipped - cut) * shade
                    } else {
                        cut
                    };
                    samples[i] = GrassField::shorter(GrassField::sample(height, growth), cut);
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
                    let a = normals[az * n + ax];
                    let b = normals[bz * n + bx];
                    normals[z * n + x] = a.lerp(b, t).normalize();
                    let (low, high) = (bank_height[az * n + ax], bank_height[bz * n + bx]);
                    bank_height[z * n + x] = low + (high - low) * t;
                    let (a, b) = (paint[az * n + ax], paint[bz * n + bx]);
                    let blend = |a: u8, b: u8| ((a as usize * (stride - offset) + b as usize * offset) / stride) as u8;
                    let i = z * n + x;
                    paint[i] = std::array::from_fn(|k| blend(a[k], b[k]));
                    let cut = blend((samples[az * n + ax] >> 24) as u8, (samples[bz * n + bx] >> 24) as u8);
                    samples[i] = (samples[i] & 0xffff) | u32::from(paint[i][3]) << 16 | u32::from(cut) << 24;
                }
            }
            // Authored fields keep their full byte for blade height. In streamed
            // fields its high nibble carries the same density as the ground.
            for (i, sample) in samples[..n * n].iter_mut().enumerate() {
                let cut = ((*sample >> 24) * 15 + 127) / 255;
                let trees = stand_at(&habitat, stride, i % n, i / n);
                *sample = (*sample & 0xffffff) | (cut << 24) | (trees << 28);
            }
            field.samples = samples.into();
            field.under = paint.iter().map(dominant).collect();
        }
        Self {
            population_change: [0; 2],
            plants: Default::default(),
            template,
            detail,
            key,
            part,
            grass,
            shape,
            faces: None,
            paint,
            habitat,
            normals,
            bank_height,
        }
    }

    pub(super) fn near_water(&self) -> bool {
        self.bank_height.iter().any(|&height| height <= 1.4)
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
            *normal = self.normals[z * n + x];
            colors.push(self.paint[z * n + x]);
        }
        mesh.colors = Some(colors);
        mesh
    }

    /// Mesh cooking is part of worker preparation. The cell cut already selects the LOD.
    pub(crate) fn cook(&self) -> Result<Arc<NaniteMesh>, nanite::CookError> {
        let mut mesh = self.mesh();
        // Only the streamed draw uses this encoding. Its ordinary XZ UVs
        // are reconstructed from position by surface_of, including skirts.
        let stride = (self.part.area().size().x as usize - 1) / 16;
        for (uv, p) in mesh.uvs.iter_mut().zip(&mesh.positions) {
            let at = ((Vec2::new(p.x, p.z) - self.key.min()) / self.part.cell()).as_uvec2();
            let trees = stand_at(&self.habitat, stride, at.x as usize, at.y as usize);
            let index = at.y as usize * (stride * 16 + 1) + at.x as usize;
            *uv = Vec2::new(trees as f32 / 15.0, self.bank_height[index]);
        }
        let options = CookOptions { finest_only: true, sdf_resolution: 0, ..Default::default() };
        nanite::cook(&mesh, &options, &SerialJobs).map(Arc::new)
    }

    /// Interpolate the vertex mask on the same triangle that the physics ray hit.
    pub(crate) fn shares(&self, p: Vec2) -> Option<[f32; 4]> {
        let (z, x, f) = self.part.cell_at(p)?;
        let n = self.part.area().size().x as usize;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shore_soil_varies_along_a_flat_bank_and_gives_way_to_grass() {
        let mut world = World::new(8, 4831);
        world.land.shore_mix = true;
        let mut site = world.sample(Vec2::ZERO);
        site.slope = Vec2::ZERO;
        site.wetness = 1.0;
        site.trees = 0.0;
        site.scree = 0.0;
        site.understory = 1.0;
        let mut low = u8::MAX;
        let mut high = 0;
        let mut grass_sites = 0;
        for x in 0..128 {
            let p = Vec2::X * (4 * x) as f32;
            site.bank = 0.0;
            site.bank_height = 0.0;
            let [_, soil, _, blades] = material(p, site, &world, 0.0);
            assert_eq!(blades, 0);
            low = low.min(soil);
            high = high.max(soil);
            site.bank = 4.0;
            site.bank_height = 0.55;
            let [_, earth, _, grass] = material(p, site, &world, 0.0);
            if earth < 64 {
                assert!(grass >= 250);
                grass_sites += 1;
            }
        }
        assert!(low < 100 && high > 210);
        assert!(grass_sites > 64);
    }

    #[test]
    fn short_grass_survives_under_a_closed_canopy_but_stops_at_water() {
        let mut world = World::new(8, 4831);
        world.land.forest_floor = true;
        let mut site = world.sample(Vec2::ZERO);
        site.slope = Vec2::ZERO;
        site.wetness = 0.35;
        site.trees = 1.0;
        site.understory = 0.0;
        site.scree = 0.0;
        site.bank = 30.0;
        let mut low = u8::MAX;
        let mut high = 0;
        for x in 0..128 {
            let p = Vec2::X * x as f32;
            let grass = material(p, site, &world, 0.0)[3];
            low = low.min(grass);
            high = high.max(grass);
        }
        assert!(low > 0 && high > low * 2, "{low}..{high}");
        site.bank = 0.0;
        assert_eq!(material(Vec2::ZERO, site, &world, 0.0)[3], 0);
    }

    #[test]
    fn dry_open_hills_keep_grass_up_to_the_rock_face() {
        let world = World::new(8, 4831);
        let p = Vec2::new(102.0, -174.0);
        let mut site = world.sample(p);
        site.trees = 0.0;
        site.wetness = 0.18;
        site.understory = 0.0;
        site.runoff = 0.0;
        site.scree = 0.0;
        site.bank = 100.0;
        site.slope = Vec2::X * 0.8;
        let [_, _, rock, blades] = material(p, site, &world, 0.0);
        assert!(rock < 100 && blades > 120);
        site.slope = Vec2::X * 1.56;
        let [_, _, rock, blades] = material(p, site, &world, 0.0);
        assert_eq!((rock, blades), (255, 0));
        site.runoff = 1.0;
        let [_, earth, stone, blades] = material(p, site, &world, 0.0);
        assert!(earth > 30 && stone > 210 && blades == 0);
        site.slope = Vec2::X * 0.15;
        site.scree = 1.0;
        assert!(material(p, site, &world, 0.0)[2] >= 80);
    }
}
