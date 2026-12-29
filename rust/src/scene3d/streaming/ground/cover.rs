use super::super::edits::{Layer, PlantId};
use super::super::{CELL, Detail, Placement, World, plants::noise};
use super::{Tile, smooth};
use glam::{Affine3, Mat3, Vec2, Vec3};
use serde::Deserialize;

/// Optional mesh template indices for streamed ground cover.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Cover {
    pub flowers: Vec<usize>,
    pub grass: Option<usize>,
    pub fern: Option<usize>,
    pub small_fern: Option<usize>,
    pub scrub: Option<usize>,
    pub sapling: Option<usize>,
    pub roots: Option<usize>,
    /// Fallen branches and other woody litter on the forest floor.
    pub litter: Option<usize>,
    /// Small groups of leaves, twigs, pebbles and exposed roots, in metres.
    /// Repeat a template to increase its share of the forest floor.
    pub debris: Vec<usize>,
    pub deadwood: Option<usize>,
    pub rocks: Vec<usize>,
    /// Optional rock faces, with collision triangles in the same frame as the template.
    pub cliffs: Vec<super::Cliff>,
    pub gravel: Option<usize>,
    pub reeds: Option<usize>,
    pub cattail: Option<usize>,
    pub sedge: Option<usize>,
}

impl Cover {
    /// Keep exposed roots attached to the trunk even if a member of a
    /// group is across the tile boundary. Do not consume the stand RNG.
    pub(in crate::scene3d::streaming) fn root(
        &self, p: Vec3, slope: Vec2, radius: f32, trees: f32, seed: u32,
    ) -> Option<Placement> {
        let template = self.roots?;
        let at = Vec2::new(p.x, p.z);
        let exposed = smooth(0.85, 3.4, radius) * (0.13 + 0.28 * slope.length().min(1.0));
        if noise(at, 0.72, seed ^ 0x527) >= exposed {
            return None;
        }
        let scale = (0.58 * radius).clamp(0.76, 2.1);
        let turn = noise(at, 1.7, seed ^ 0x528);
        Some(rooted(template, p - Vec3::Y * (0.021 * scale), slope, turn, scale, trees))
    }

    pub fn valid(&self, templates: usize) -> bool {
        self.flowers
            .iter()
            .chain(&self.rocks)
            .chain(&self.debris)
            .copied()
            .chain([self.grass, self.fern, self.small_fern, self.scrub, self.sapling, self.roots].into_iter().flatten())
            .chain([self.deadwood, self.litter, self.gravel, self.reeds, self.sedge, self.cattail].into_iter().flatten())
            .all(|i| i < templates)
            && self.cliffs.iter().all(|scan| scan.valid(templates))
    }
}

fn rooted(template: usize, position: Vec3, slope: Vec2, turn: f32, scale: f32, trees: f32) -> Placement {
    let mut basis = Mat3::from_rotation_y(turn * std::f32::consts::TAU) * scale;
    for axis in [&mut basis.x_axis, &mut basis.z_axis] {
        axis.y = axis.x * slope.x + axis.z * slope.y;
    }
    let transform = Affine3 { matrix3: basis, translation: position };
    Placement { template, transform, tint: super::super::visibility::undergrowth(u32::MAX, trees) }
}

fn choose(indices: &[usize], fraction: f32) -> Option<usize> {
    indices.get((fraction * indices.len() as f32) as usize).copied()
}

// The mossy stone scans carry a warm yellow cast. Match exposed gray
// rock while retaining texture variation and the sky visibility byte.
const EXPOSED_STONE: u32 = 0xffec_b098;

impl Tile {
    // The same rocks remain on a hillside as the terrain subdivides. Work
    // in world coordinates even for a block spanning several root cells.
    fn outcrops(&self, rocks: &[usize], world: &World, out: &mut Vec<Placement>, ids: &mut Vec<PlantId>) {
        let lo = self.key.min();
        let hi = lo + Vec2::splat(self.key.size());
        let first = match self.detail {
            Detail::Trees | Detail::Groups => 0,
            Detail::Crowns(_) => 1,
            Detail::Canopy => (1 + self.key.level).min(3),
        };
        for band in first..=3 {
            let spacing = (32 << band) as f32;
            let start = (lo / spacing).floor().as_ivec2();
            let end = (hi / spacing).ceil().as_ivec2();
            let seed = world.seed ^ (0x7f40 + u32::from(band) * 97);
            for z in start.y..end.y {
                for x in start.x..end.x {
                    let q = Vec2::new(x as f32, z as f32) * spacing;
                    let rand = |salt: u32| noise(q, spacing, seed ^ salt);
                    let p = q + Vec2::new(rand(11), rand(12)) * spacing;
                    if p.cmplt(lo).any() || p.cmpge(hi).any() {
                        continue;
                    }
                    let Some([_, _, _, rock]) = self.shares(p) else { continue };
                    if rock <= 0.0 {
                        continue;
                    }
                    let (site, rock_face) = world.sample_rock(p);
                    let exposure = smooth(-65.0, 230.0, site.height);
                    let steep = smooth(0.48, 1.05, site.slope.length() + 0.09 * exposure);
                    // Below a gully the largest blocks come to rest on
                    // the shallower toe of the fan, beyond the cliff.
                    let toe = smooth(0.07, 0.59, site.scree) * (1.0 - smooth(0.37, 0.84, site.slope.length()));
                    let blocks = (steep * (0.66 + 0.3 * exposure)).max(0.74 * toe);
                    if site.bank < 3.0 || rand(13) >= blocks {
                        continue;
                    }
                    let Some((y, slope)) = self.part.surface_at(p) else { continue };
                    let Some(template) = choose(rocks, rand(14)) else { continue };
                    // Seat the block in this LOD's triangle. Large rocks protrude
                    // farther from the face and remain visible from the valley.
                    // Outcrops follow the face. Only the broken upper part
                    // of the block emerges from it, even on a steep wall.
                    let scale = (1.6 + f32::from(band) * 1.18) * (0.69 + 0.57 * rand(15));
                    // Fragments on a shelf sit loose above the fan. Use
                    // the same candidates and budget as the parent wall.
                    let scale = scale * (1.0 - 0.42 * rock_face.talus);
                    let mut seat = 0.19 + 0.11 * steep - 0.15 * rock_face.talus;
                    // Seat the exposed part of a cliff in its wall.
                    // Keep the same site and tint at every LOD.
                    seat += 0.23 * smooth(0.91, 1.9, site.slope.length());
                    let pos = Vec3::new(p.x, y - scale * seat, p.y);
                    let mut block = rooted(template, pos, slope.clamp_length_max(1.4) * 0.69, rand(16), scale, site.trees);
                    block.tint = super::super::visibility::undergrowth(EXPOSED_STONE, site.trees);
                    let home = (p / CELL).floor().as_ivec2();
                    let key = super::super::Node { x: home.x, z: home.y, level: 0 };
                    let number = u64::from(band) * 16 + (z.rem_euclid(4) * 4 + x.rem_euclid(4)) as u64;
                    ids.push(PlantId::generated(key, Layer::Rock, number, 0));
                    out.push(block);
                }
            }
        }
    }

    // A clump can start in a neighbouring cell. Both cells visit the same
    // seed. Each only emits roots inside its half-open rectangle.
    fn clumps(&self, config: &Cover, world: &World, out: &mut Vec<Placement>, ids: &mut Vec<PlantId>) {
        if config.flowers.is_empty()
            && config.fern.is_none()
            && config.small_fern.is_none()
            && config.scrub.is_none()
            && config.sapling.is_none()
        {
            return;
        }
        let lo = self.key.min();
        let hi = lo + Vec2::splat(CELL);
        for z in -1..=32 {
            for x in -1..=32 {
                let q = lo + Vec2::new(x as f32, z as f32) * 4.0;
                let rand = |salt: u32| noise(q, 4.0, world.seed ^ salt);
                let centre = q + Vec2::new(rand(701), rand(702)) * 4.0;
                let patch = |size, key| noise(centre, size, world.seed ^ key);
                let bloom = smooth(0.53, 0.88, 0.64 * patch(15.0, 316) + 0.36 * patch(5.0, 317));
                let ferns = smooth(0.23, 0.83, 0.63 * patch(11.0, 318) + 0.37 * patch(32.0, 322));
                let grove = 0.11 + 0.74 * ferns;
                let roll = rand(703);
                if roll > (0.035 + 0.81 * bloom).max(grove) {
                    continue;
                }
                let stand = world.sample(centre);
                let shade = smooth(0.21, 0.75, stand.trees);
                let woodland = rand(704) < shade;
                if woodland && world.land.forest_floor {
                    // The understorey pass uses actual roots and canopy gaps here.
                    continue;
                }
                let strength = if woodland {
                    grove * (0.31 + 0.46 * stand.wetness + 0.23 * stand.understory)
                } else {
                    (0.035 + 0.81 * bloom) * (0.59 + 0.41 * stand.understory) * (1.0 - 0.73 * stand.bushes)
                };
                if roll >= strength {
                    continue;
                }
                let species = 0.83 * patch(18.0, 323) + 0.17 * rand(705);
                let count = 1 + (rand(706) * 2.0 + 4.0 * strength) as u32;
                for member in 0..count {
                    let sample = |salt: u32| rand(730 + member * 8 + salt);
                    let ray = Vec2::from_angle(sample(0) * std::f32::consts::TAU);
                    let radius = if member == 0 { 0.0 } else { 0.41 + sample(1) * 1.38 };
                    let p = centre + ray * radius;
                    if p.cmplt(lo).any() || p.cmpge(hi).any() {
                        continue;
                    }
                    let Some([_, _, soil, rock]) = self.shares(p) else { continue };
                    if soil > 0.58 || rock > 0.55 {
                        continue;
                    }
                    let Some((y, slope)) = self.part.surface_at(p) else { continue };
                    if slope.length_squared() > 0.64 * 0.64 {
                        continue;
                    }
                    let site = if member == 0 { stand } else { world.sample(p) };
                    if site.bank < 2.4 {
                        continue;
                    }
                    let (layer, template, scale) = if woodland {
                        let small = member != 0 && sample(2) < 0.72;
                        let fern = if small { config.small_fern.or(config.fern) } else { config.fern.or(config.small_fern) };
                        let gap = smooth(0.05, 0.46, site.understory);
                        let young = sample(5);
                        // A few stems rise through each patch of low
                        // fronds where there is light between crowns.
                        if member == 0 && young < 0.22 * gap && config.sapling.is_some() {
                            (Layer::Sapling, config.sapling, 0.83 + 0.95 * sample(3))
                        } else if young < 0.09 + 0.32 * gap && config.scrub.is_some() {
                            (Layer::Scrub, config.scrub, 0.93 + 0.53 * site.wetness + 0.72 * sample(3))
                        } else {
                            (Layer::Fern, fern, 0.88 + 0.72 * site.wetness + 0.77 * sample(3))
                        }
                    } else {
                        let flower = choose(&config.flowers, species);
                        (Layer::Flower, flower, 0.69 + 0.39 * site.understory + 0.53 * sample(3))
                    };
                    let Some(template) = template else { continue };
                    let pos = Vec3::new(p.x, y - 0.016 * scale, p.y);
                    let number = ((z + 1) * 34 + x + 1) as u64 * 16 + u64::from(member);
                    ids.push(PlantId::generated(self.key, layer, number, 0));
                    out.push(rooted(template, pos, slope * 0.72, sample(4), scale, site.trees));
                }
            }
        }
    }

    // In sheltered shallows stems form narrow colonies parallel to
    // the shore. Sample the whole patch on both sides of a tile edge,
    // but only emit each stem from the tile that owns its foot.
    fn marsh(&self, config: &Cover, world: &World, out: &mut Vec<Placement>, ids: &mut Vec<PlantId>) {
        if config.reeds.is_none() && config.cattail.is_none() && config.sedge.is_none() {
            return;
        }
        if !self.near_water() {
            return;
        }
        let lo = self.key.min();
        let hi = lo + Vec2::splat(CELL);
        for z in -1..=32 {
            for x in -1..=32 {
                let q = lo + Vec2::new(x as f32, z as f32) * 4.0;
                let rand = |salt: u32| noise(q, 4.0, world.seed ^ (0x9321 + salt));
                let centre = q + Vec2::new(rand(0), rand(1)) * 4.0;
                let wet = smooth(0.24, 0.76, noise(centre, 17.0, world.seed ^ 0x933));
                if rand(2) > 0.12 + 0.8 * wet {
                    continue;
                }
                let bank = world.network.bank(centre, world.seed);
                if !(-2.8..5.2).contains(&bank.distance) {
                    continue;
                }
                let s = world.sample(centre);
                let across = s.slope.try_normalize().unwrap_or(Vec2::Y);
                let along = across.perp();
                let reed_first = rand(3) < 0.68;
                let reed = if reed_first { config.reeds.or(config.cattail) } else { config.cattail.or(config.reeds) };
                for i in 0..(2 + (wet * 5.0) as u32) {
                    let pick = |salt: u32| rand(10 + i * 6 + salt);
                    let p = centre + along * (5.5 * pick(0) - 2.75) + across * (2.2 * pick(1) - 1.1);
                    if p.cmplt(lo).any() || p.cmpge(hi).any() {
                        continue;
                    }
                    let Some((y, slope)) = self.part.surface_at(p) else { continue };
                    let site = world.sample(p);
                    if !(-0.65..3.8).contains(&site.bank) || !(-0.31..0.87).contains(&site.bank_height) || slope.length() > 0.44 {
                        continue;
                    }
                    let dry = smooth(0.02, 0.42, site.bank_height);
                    let sedge = pick(2) < dry;
                    let (template, scale) = if sedge {
                        (config.sedge.or(config.grass), 0.76 + 1.05 * pick(3))
                    } else {
                        (reed, 0.42 + 0.29 * wet + 0.32 * pick(3))
                    };
                    let Some(template) = template else { continue };
                    let pos = Vec3::new(p.x, y - 0.037 * scale, p.y);
                    let layer = if sedge {
                        Layer::Sedge
                    } else if reed_first {
                        Layer::Reed
                    } else {
                        Layer::Cattail
                    };
                    let number = ((z + 1) * 34 + x + 1) as u64 * 16 + u64::from(i);
                    ids.push(PlantId::generated(self.key, layer, number, 0));
                    out.push(rooted(template, pos, slope * dry, pick(4), scale, site.trees));
                }
            }
        }
    }

    pub fn scatter(&self, config: &Cover, world: &World, out: &mut Vec<Placement>) {
        self.scatter_ids(config, world, out, &mut Vec::new());
    }
    pub(in crate::scene3d::streaming) fn scatter_ids(
        &self,
        config: &Cover,
        world: &World,
        out: &mut Vec<Placement>,
        ids: &mut Vec<PlantId>,
    ) {
        if !config.rocks.is_empty() {
            self.outcrops(&config.rocks, world, out, ids);
        }
        if self.detail != Detail::Trees {
            return;
        }
        self.clumps(config, world, out, ids);
        self.marsh(config, world, out, ids);
        if config.rocks.is_empty()
            && config.grass.is_none()
            && config.litter.is_none()
            && config.deadwood.is_none()
            && config.gravel.is_none()
            && config.reeds.is_none()
        {
            return;
        }
        // Stable jitter per 4 m square. Habitat masks continue through the cell boundary.
        let s = world.seed;
        for z in 0..32 {
            for x in 0..32 {
                let q = self.key.min() + Vec2::new(x as f32, z as f32) * (CELL / 32.0);
                let rand = |salt: u32| noise(q, 4.0, s ^ salt);
                let p = q + Vec2::new(rand(1011), rand(1012)) * 4.0;
                let Some((y, grade)) = self.part.surface_at(p) else {
                    continue;
                };
                let site = world.sample(p);
                let roll = rand(1013);
                let patch = |size, key| noise(p, size, s ^ key);
                // Placement follows the same triangle and layer weights the
                // terrain shows, including the interpolated border samples.
                let Some([_, _, soil, stone]) = self.shares(p) else { continue };
                let (layer, template, scale, depth, tilt) = if site.bank < -0.6 {
                    continue;
                } else if site.bank < 2.4 {
                    let wrack = patch(16.0, 106);
                    if config.litter.is_some() && site.bank_height > 0.05 && grade.length() < 0.31 && roll < 0.24 * wrack {
                        (Layer::Litter, config.litter, 0.83 + rand(601) * 1.35, 0.024, 1.0)
                    } else if roll < 0.16 + 0.66 * patch(9.0, 315) {
                        (Layer::Gravel, config.gravel, 0.24 + rand(602) * 0.64, 0.043, 1.0)
                    } else {
                        continue;
                    }
                } else if roll < stone * (0.36 + 0.48 * patch(12.0, 315)) {
                    // Small fragments gather on aprons below the face.
                    let steep = grade.length().max(site.slope.length());
                    if steep > 0.64 + 0.22 * rand(605) {
                        continue;
                    }
                    if grade.length() < 0.82 && rand(604) < 0.72 && config.gravel.is_some() {
                        (Layer::Gravel, config.gravel, 0.45 + 0.73 * rand(603), 0.042, 1.0)
                    } else {
                        (Layer::Rock, choose(&config.rocks, rand(604)), 0.38 + 1.35 * rand(603) * stone, 0.13, 0.6)
                    }
                } else if stone > 0.55 || soil > 0.58 || grade.length() > 0.64 || site.water.is_some_and(|level| level >= y) {
                    continue;
                } else if site.trees > 0.52 {
                    let fallen = patch(9.0, 320) * site.trees;
                    if roll < 0.025 * site.trees {
                        (Layer::Deadwood, config.deadwood, 0.6 + rand(605) * 0.65, 0.07, 1.0)
                    } else if roll < 0.061 + 0.30 * fallen {
                        (Layer::Litter, config.litter, 0.63 + rand(606) * 0.72, 0.036, 1.0)
                    } else {
                        continue;
                    }
                } else if roll > 1.0 - site.understory * (0.09 + 0.58 * patch(13.0, 319)) {
                    (Layer::Grass, config.grass, 0.75 + 0.65 * site.understory + rand(609) * 0.93, 0.014, 0.7)
                } else {
                    continue;
                };
                let Some(template) = template else { continue };
                let pos = Vec3::new(p.x, y - depth * scale, p.y);
                let mut placement = rooted(template, pos, grade * tilt, rand(610), scale, site.trees);
                if site.bank >= 2.4 && (config.rocks.contains(&template) || config.gravel == Some(template)) {
                    placement.tint = super::super::visibility::undergrowth(EXPOSED_STONE, site.trees);
                }
                ids.push(PlantId::generated(self.key, layer, 64 + (z * 32 + x) as u64, 0));
                out.push(placement);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::streaming::Node;

    #[test]
    fn only_embedded_blocks_remain_on_steep_walls() {
        let world = World::new(12, 4831);
        let cover = Cover { rocks: vec![1, 2], ..Default::default() };
        let mut embedded = 0;
        let mut loose = 0;
        for z in -12..12 {
            for x in -12..12 {
                let key = Node { x, z, level: 0 };
                if world.sample(key.min()).slope.length() < 1.2 {
                    continue;
                }
                let tile = Tile::new(key, Detail::Trees, 0, &world);
                let mut blocks = Vec::new();
                tile.outcrops(&cover.rocks, &world, &mut blocks, &mut Vec::new());
                let mut batch = Vec::new();
                tile.scatter(&cover, &world, &mut batch);
                for stone in batch {
                    let pos = stone.transform.translation;
                    let p = Vec2::new(pos.x, pos.z);
                    let slope = world.sample(p).slope.length();
                    if blocks.contains(&stone) {
                        if slope > 0.91 {
                            assert_ne!(stone.tint & 0xffffff, 0xffffff);
                            embedded += 1;
                        }
                    } else {
                        assert_eq!(stone.tint & 0xffffff, EXPOSED_STONE & 0xffffff);
                        assert!(slope <= 0.86);
                        assert!(tile.part.surface_at(p).unwrap().1.length() <= 0.86);
                        loose += 1;
                    }
                }
                if embedded > 0 && loose > 0 {
                    return;
                }
            }
        }
        panic!("survey found {embedded} embedded and {loose} loose stones");
    }
}
