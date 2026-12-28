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
    pub deadwood: Option<usize>,
    pub rocks: Vec<usize>,
    pub gravel: Option<usize>,
    pub reeds: Option<usize>,
}

impl Cover {
    pub fn valid(&self, templates: usize) -> bool {
        self.flowers
            .iter()
            .chain(&self.rocks)
            .copied()
            .chain([self.grass, self.fern, self.deadwood, self.gravel, self.reeds].into_iter().flatten())
            .all(|i| i < templates)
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

impl Tile {
    // The same rocks remain on a hillside as the terrain subdivides. Work
    // in world coordinates even for a block spanning several root cells.
    fn outcrops(&self, rocks: &[usize], world: &World, out: &mut Vec<Placement>) {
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
                    let rand = |salt| noise(q, spacing, seed ^ salt);
                    let p = q + Vec2::new(rand(11), rand(12)) * spacing;
                    if p.cmplt(lo).any() || p.cmpge(hi).any() {
                        continue;
                    }
                    let Some([_, _, _, rock]) = self.shares(p) else { continue };
                    if rock <= 0.0 {
                        continue;
                    }
                    let site = world.sample(p);
                    let exposure = smooth(-65.0, 230.0, site.height);
                    let steep = smooth(0.48, 1.05, site.slope.length() + 0.09 * exposure);
                    if site.bank < 3.0 || rand(13) >= steep * (0.66 + 0.3 * exposure) {
                        continue;
                    }
                    let Some((y, slope)) = self.part.surface_at(p) else { continue };
                    let Some(template) = choose(rocks, rand(14)) else { continue };
                    // Seat the block in this LOD's triangle. Large rocks protrude
                    // farther from the face and remain visible from the valley.
                    let scale = (1.6 + f32::from(band) * 2.35) * (0.72 + 0.78 * rand(15));
                    let pos = Vec3::new(p.x, y - scale * 0.16, p.y);
                    out.push(rooted(template, pos, slope.clamp_length_max(1.0) * 0.33, rand(16), scale, site.trees));
                }
            }
        }
    }

    pub fn scatter(&self, config: &Cover, world: &World, out: &mut Vec<Placement>) {
        if !config.rocks.is_empty() {
            self.outcrops(&config.rocks, world, out);
        }
        if self.detail != Detail::Trees {
            return;
        }
        if config.flowers.is_empty()
            && config.rocks.is_empty()
            && config.grass.is_none()
            && config.fern.is_none()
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
                let rand = |salt| noise(q, 4.0, s ^ salt);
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
                let bloom = smooth(0.53, 0.88, 0.64 * patch(15.0, 316) + 0.36 * patch(5.0, 317));
                let (template, scale, depth, tilt) = if site.bank < -0.6 {
                    continue;
                } else if site.bank < 2.4 {
                    if roll < 0.24 + 0.55 * site.wetness && grade.length() < 0.25 {
                        (config.reeds, 0.4 + rand(601) * 0.48, 0.08, 0.0)
                    } else {
                        (config.gravel, 0.55 + rand(602) * 0.63, 0.06, 1.0)
                    }
                } else if roll < stone * (0.36 + 0.48 * patch(12.0, 315)) {
                    // Small fragments gather on aprons below the face.
                    if grade.length() < 0.82 && rand(604) < 0.72 && config.gravel.is_some() {
                        (config.gravel, 0.45 + 0.73 * rand(603), 0.042, 1.0)
                    } else {
                        (choose(&config.rocks, rand(604)), 0.38 + 1.35 * rand(603) * stone, 0.13, 0.6)
                    }
                } else if stone > 0.55 || soil > 0.58 || grade.length() > 0.64 || site.water.is_some_and(|level| level >= y) {
                    continue;
                } else if site.trees > 0.52 {
                    if roll < 0.012 {
                        (config.deadwood, 0.6 + rand(605) * 0.65, 0.07, 1.0)
                    } else if roll < 0.035 + 0.43 * site.wetness * patch(11.0, 318) {
                        (config.fern, 0.7 + rand(606) * 0.75, 0.025, 0.7)
                    } else {
                        continue;
                    }
                } else if roll < 0.035 + 0.84 * bloom {
                    let species = 0.8 * patch(18.0, 323) + 0.2 * rand(607);
                    (choose(&config.flowers, species), 0.77 + rand(608) * 0.68, 0.016, 0.75)
                } else if roll > 1.0 - site.understory * (0.09 + 0.58 * patch(13.0, 319)) {
                    (config.grass, 0.75 + 0.65 * site.understory + rand(609) * 0.93, 0.014, 0.7)
                } else {
                    continue;
                };
                let Some(template) = template else { continue };
                let pos = Vec3::new(p.x, y - depth * scale, p.y);
                out.push(rooted(template, pos, grade * tilt, rand(610), scale, site.trees));
            }
        }
    }
}
