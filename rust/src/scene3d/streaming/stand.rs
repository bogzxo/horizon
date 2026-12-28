//! The material and dimensions of a stand come from the same tree
//! templates at every distance. The terrain supplies climate and shade.
use super::{Habitat, PlantGroup, Site, noise};
use super::super::canopy::Tops;
use glam::{Vec2, Vec3};

struct Recipe {
    habitat: Habitat,
    conifers: f32,
    height: f32,
    color: Vec3,
    limit: f32,
}

impl Recipe {
    fn new(group: &PlantGroup) -> Self {
        let mut pointed = 0;
        let mut color = Vec3::ZERO;
        let mut area = 0.0;
        let mut height = 0.0;
        let mut radius = 0.0_f32;
        for tree in &group.members {
            let crown = &tree.crown;
            pointed += usize::from(crown.pointed);
            let size = (crown.radius * tree.scale).powi(2);
            area += size;
            color += Vec3::from(crown.color) * size;
            height += crown.height * tree.scale * size;
            radius = radius.max(Vec2::new(tree.offset[0], tree.offset[2]).length());
        }
        // World::sample excludes the first 15 m from group centres.
        Self {
            habitat: group.habitat,
            conifers: pointed as f32 / group.members.len() as f32,
            color: color / area.max(0.001),
            height: height / area.max(0.001),
            limit: 14.9 / radius.max(0.01),
        }
    }
}

pub(super) struct Forest {
    recipes: Vec<Recipe>,
    seed: u32,
}

pub(super) struct Selection {
    pub group: usize,
    pub scale: f32,
    pub tint: u32,
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn tint(rgb: Vec3) -> u32 {
    let [r, g, b] = (rgb.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round().to_array();
    u32::from_le_bytes([r as u8, g as u8, b as u8, 255])
}

impl Forest {
    pub fn new(groups: &[PlantGroup], seed: u32) -> Self {
        Self { recipes: groups.iter().map(Recipe::new).collect(), seed }
    }

    // One slow change of hue across a whole wood. Fine variation changes
    // brightness in all three channels together, including in the shrub layer.
    fn palette(&self, p: Vec2, site: Site, conifers: f32, light: f32) -> u32 {
        let warmth = noise(p, 246.0, self.seed ^ 0x1a9);
        let drought = (1.0 - smooth(0.11, 0.57, site.wetness)) * smooth(0.61, 0.85, warmth);
        let wet = 1.0 - smooth(16.0, 72.0, site.bank);
        let green = Vec3::new(0.65 + 0.21 * warmth, 0.84 + 0.11 * wet, 0.71 + 0.14 * wet);
        let leaves = green.lerp(Vec3::new(1.0, 0.63, 0.38), drought * (1.0 - wet));
        let fir = Vec3::new(0.31 + 0.07 * warmth, 0.49, 0.68);
        tint(leaves.lerp(fir, conifers) * (0.95 + 0.10 * light))
    }

    pub fn shrub(&self, p: Vec2, site: Site, light: f32) -> u32 {
        self.palette(p, site, 0.0, light)
    }

    pub fn select(&self, p: Vec2, site: Site, [choice, size, light, accident]: [f32; 4]) -> Selection {
        let patch = noise(p, 124.0, self.seed ^ 0x1aa);
        let fringe = noise(p, 34.0, self.seed ^ 0x1ab);
        let altitude = smooth(-135.0, 189.0, site.height);
        let cold = site.slope.y / (1.0 + site.slope.length_squared()).sqrt();
        let climate = 0.54 * altitude + 0.35 * site.biome + 0.54 * cold
            + 0.45 * (patch - 0.5) + 0.12 * (fringe - 0.5);
        let shore = 1.0 - smooth(23.0, 55.0 + 29.0 * patch, site.bank);
        let interior = smooth(0.09, 0.87, site.trees);
        let target = smooth(0.21, 0.61, climate) * (1.0 - shore) * (0.72 + 0.28 * interior);
        let mix = (target + 0.10 * (choice - 0.5)).clamp(0.0, 1.0);
        let preferred = if shore > 0.28 + 0.41 * fringe {
            Habitat::Bank
        } else if interior < 0.21 + 0.39 * fringe && mix < 0.55 {
            Habitat::Edge
        } else if accident < 0.028 {
            Habitat::Snag
        } else {
            Habitat::Mixed
        };
        // Measure the conifer fraction instead of depending on the order
        // in which a scene lists its recipes. Special habitats are optional.
        let mut group = 0;
        let mut best = f32::INFINITY;
        for (i, recipe) in self.recipes.iter().enumerate() {
            let rank = if recipe.habitat == preferred { 0.0 } else if recipe.habitat == Habitat::Mixed { 2.0 } else { 4.0 };
            let score = rank + (mix - recipe.conifers).abs();
            if score < best {
                best = score;
                group = i;
            }
        }
        let recipe = &self.recipes[group];
        let age = 0.68 * noise(p, 92.0, self.seed ^ 0x1ac) + 0.32 * patch;
        let scale = (0.64 + 0.28 * interior + 0.26 * age) * (0.94 + 0.12 * size);
        let tint = self.palette(p, site, recipe.conifers, light);
        Selection { group, scale: scale.min(recipe.limit), tint }
    }

    // Area-weighted colour and mean canopy height at the terrain sample.
    // The far mesh spans many trees, so use the centre of the variation.
    pub fn column(&self, p: Vec2, site: Site) -> Tops {
        let chosen = self.select(p, site, [0.5; 4]);
        let recipe = &self.recipes[chosen.group];
        let [r, g, b, _] = chosen.tint.to_le_bytes();
        let color = recipe.color * Vec3::new(r as f32, g as f32, b as f32) / 255.0;
        Tops { color, height: recipe.height * chosen.scale, pointed: recipe.conifers }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Site {
        Site {
            height: -100.0,
            slope: Vec2::ZERO,
            wetness: 0.46,
            scree: 0.0,
            runoff: 0.0,
            water: None,
            bank: 500.0,
            bank_height: 8.0,
            trees: 1.0,
            bushes: 0.0,
            understory: 0.1,
            biome: 0.3,
        }
    }

    fn forest() -> Forest {
        let make = |habitat, conifers| Recipe { habitat, conifers, height: 12.0, color: Vec3::splat(0.14), limit: 1.34 };
        Forest {
            seed: 4831,
            recipes: vec![
                make(Habitat::Mixed, 0.90),
                make(Habitat::Mixed, 0.0),
                make(Habitat::Bank, 0.0),
                make(Habitat::Edge, 0.1),
                make(Habitat::Snag, 0.2),
            ],
        }
    }

    #[test]
    fn altitude_shore_and_open_edges_select_distinct_stands() {
        let forest = forest();
        let p = Vec2::new(-13.0, 410.0);
        let select = |site| forest.select(p, site, [0.5; 4]);
        let valley = select(sample());
        let high = select(Site { height: 310.0, slope: Vec2::Y * 0.55, biome: 0.83, ..sample() });
        let bank = select(Site { bank: 21.0, ..sample() });
        let edge = select(Site { trees: 0.17, ..sample() });
        assert_eq!([valley.group, high.group, bank.group, edge.group], [1, 0, 2, 3]);
        assert!(edge.scale < valley.scale);
        assert_eq!(forest.select(p, sample(), [0.0; 4]).group, 4);
    }

    #[test]
    fn north_slopes_keep_pointed_dark_crowns_in_the_canopy() {
        let forest = forest();
        let p = Vec2::new(-13.0, 410.0);
        let slope = Site { height: 32.0, slope: Vec2::Y * 0.6, ..sample() };
        let fir = forest.column(p, slope);
        let leaves = forest.column(p, Site { slope: -slope.slope, ..slope });
        assert!(fir.pointed >= 0.85 && leaves.pointed < 0.15);
        assert!(fir.color.y < 0.78 * leaves.color.y);
        let bank = forest.column(p, Site { bank: 19.0, ..slope });
        assert!(bank.pointed < 0.15 && bank.color.y > fir.color.y);
    }

    #[test]
    fn distant_columns_use_the_local_stand_scale_and_colour() {
        let forest = forest();
        let p = Vec2::new(80.0, -213.0);
        let tree = forest.select(p, sample(), [0.5; 4]);
        let far = forest.column(p, sample());
        assert_eq!(far.height, tree.scale * 12.0);
        for i in 0..3 {
            let channel = |light| forest.select(p, sample(), [0.5, 0.5, light, 0.5]).tint.to_le_bytes()[i] as f32;
            assert!((far.color[i] - 0.14 * channel(0.5) / 255.0).abs() < 0.00001);
            assert!((channel(1.0) - channel(0.0)) / channel(0.5) < 0.11);
        }
    }
}
