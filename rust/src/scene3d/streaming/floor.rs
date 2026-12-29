//! Clumps rooted in the space left between individual crowns.
use super::*;

const ROW: i32 = 18;
const BIN: f32 = 8.0;

struct Roots {
    origin: Vec2,
    bins: Vec<Vec<(Vec2, f32)>>,
}

impl Roots {
    fn new(low: Vec2) -> Self {
        Self {
            origin: low - BIN,
            bins: vec![Vec::new(); (ROW * ROW) as usize],
        }
    }

    fn insert(&mut self, foot: Vec2, radius: f32) {
        let b = ((foot - self.origin) / BIN).floor().as_ivec2();
        if (0..ROW).contains(&b.x) && (0..ROW).contains(&b.y) {
            self.bins[(b.x + ROW * b.y) as usize].push((foot, radius));
        }
    }

    // Shares both trunk clearance and a soft estimate of overhead cover
    // across the edge. Include roots from the eight neighbouring cells.
    fn sample(&self, p: Vec2) -> (f32, f32) {
        let b = ((p - self.origin) / BIN).floor().as_ivec2();
        let mut distance = 64.0_f32;
        let mut open = 1.0;
        for z in (b.y - 1).max(0)..=(b.y + 1).min(ROW - 1) {
            for x in (b.x - 1).max(0)..=(b.x + 1).min(ROW - 1) {
                for &(foot, radius) in &self.bins[(x + ROW * z) as usize] {
                    let d = p.distance_squared(foot);
                    distance = distance.min(d);
                    open *= 1.0 - 0.86 * (1.0 - d / (radius * radius).max(0.01)).max(0.0);
                }
            }
        }
        (distance, open)
    }
}

impl Terrain {
    pub(super) fn woodland(
        &self,
        tile: &ground::Tile,
        fraction: f32,
        out: &mut Vec<Placement>,
        colonies: &mut Vec<(std::ops::Range<usize>, PlantId)>,
    ) {
        let biome = &self.biome;
        let cover = &biome.cover;
        if cover
            .fern
            .or(cover.small_fern)
            .or(cover.sapling)
            .or(cover.scrub)
            .is_none()
            && biome.shrubs.is_empty()
        {
            return;
        }
        let world = self.world();
        let low = tile.key.min();
        let high = low + Vec2::splat(CELL);
        let mut roots = Roots::new(low);
        self.members(
            low - 23.0,
            high + 23.0,
            |_| true,
            |p, stand, member, _| {
                roots.insert(p, stand.scale * member.scale * member.crown.radius);
            },
        );
        // Keep colonies close enough to be seen between trunks. Shade
        // changes their composition more than their chance of taking root.
        const STEPS: i32 = 27;
        for z in 0..STEPS {
            for x in 0..STEPS {
                let id = seed(tile.key.x * STEPS + x, tile.key.z * STEPS + z, biome.seed ^ 0x3261_a41c);
                let random = |n: u32| unit(hash(id ^ n.wrapping_mul(0x9e37_79b9)));
                // Thin entire colonies, using a separate draw so the retained
                // plants have identical positions and sizes across presets.
                if random(1) >= fraction {
                    continue;
                }
                let centre =
                    low + (Vec2::new(x as f32, z as f32) + Vec2::new(random(2), random(3))) * (CELL / STEPS as f32);
                let site = world.sample(centre);
                if site.trees < 0.14 || site.bank < 2.0 {
                    continue;
                }
                let (_, gap) = roots.sample(centre);
                let light = (gap * 0.72 + site.understory * 0.48).clamp(0.0, 1.0);
                let patch = noise(centre, 17.0, biome.seed ^ 0x5293);
                // In deep shade roughly one site in two carries ferns,
                // about one colony per seven metres in each direction.
                let shade = (1.5 - 5.0 * light).clamp(0.0, 1.0);
                let chance = (site.trees * 3.0).min(1.0) * (0.54 + 0.20 * light) * (0.42 + patch);
                if random(4) >= chance {
                    continue;
                }
                let axis = Vec2::from_angle(random(5) * std::f32::consts::TAU);
                let count = 5 + (random(6) * (4.0 + light + shade).min(5.0)) as u32;
                // A colony shares its species. Local variation lets several
                // kinds occupy the same slope without ignoring the climate.
                let moisture = 0.34 * site.wetness + 0.66 * random(7);
                let shrub = biome.shrubs.iter().min_by(|a, b| {
                    (a.moisture - moisture).abs().total_cmp(&(b.moisture - moisture).abs())
                });
                let fern_first = usize::from(cover.fern.or(cover.small_fern).is_some());
                let woody = biome.bushes != 0 && shrub.is_some() && random(8) < (0.87 - 0.66 * shade);
                let bushes = if woody { 2 + usize::from(random(9) < light) } else { 0 };
                // Extend woody clumps after their normal members. Keep the
                // original random sequence and stop at the same cell boundary.
                let extra = if world.land.low_bushes { bushes as u32 } else { 0 };
                let first = out.len();
                for attempt in 0..(count + extra) * 3 {
                    let i = out.len() - first;
                    let low_shrub = i >= count as usize;
                    if i >= (count + extra) as usize || (!low_shrub && attempt >= count * 3) {
                        break;
                    }
                    let r = |salt: u32| random(16 + 8 * attempt + salt);
                    let angle = r(0) * std::f32::consts::TAU;
                    let ray = axis * angle.cos() + axis.perp() * (0.53 * angle.sin());
                    let p = centre + ray * (0.35 + 2.65 * r(1).sqrt());
                    if p.cmplt(low).any() || p.cmpge(high).any() {
                        continue;
                    }
                    let (distance, open) = roots.sample(p);
                    if distance < 0.55 * 0.55 {
                        continue;
                    }
                    let Some([_, _, soil, stone]) = tile.shares(p) else {
                        continue;
                    };
                    let Some((y, slope)) = tile.part.surface_at(p) else {
                        continue;
                    };
                    if slope.length_squared() > 0.45 || stone > 0.55 || soil > 0.58 {
                        continue;
                    }
                    let here = world.sample(p);
                    if here.bank < 1.8 || here.trees < 0.07 {
                        continue;
                    }
                    // The first spot carries a fern. Bushes prefer openings
                    // and have more room than the fronds between them.
                    let bush = low_shrub || (fern_first..fern_first + bushes).contains(&i);
                    if bush && (distance < 0.75 || open + here.understory < 0.32 * r(2)) {
                        continue;
                    }
                    let spacing = if bush { 0.86 } else { 0.27 };
                    if out[first..].iter().any(|plant| {
                        let pos = plant.transform.translation;
                        p.distance_squared(Vec2::new(pos.x, pos.z)) < spacing * spacing
                    }) {
                        continue;
                    }
                    let (model, scale) = if bush && let Some(kind) = shrub {
                        let height = if low_shrub {
                            0.40 + 0.24 * r(3)
                        } else if i == fern_first {
                            0.96 + 0.54 * r(3)
                        } else {
                            0.44 + 0.57 * r(3)
                        };
                        (Some(kind.template), height / kind.height)
                    } else if i == 1 && r(7) < 0.58 && cover.sapling.is_some() {
                        (cover.sapling, 0.57 + 0.47 * r(3))
                    } else if i > 1 && distance < 2.25 && r(4) < 0.20 {
                        let litter = if r(7) < 0.27 { cover.gravel } else { cover.litter };
                        (litter.or(cover.litter).or(cover.gravel), 0.68 + 0.56 * r(3))
                    } else if i > 1 && light > 0.20 && r(4) < 0.23 && cover.scrub.is_some() {
                        (cover.scrub, 1.12 + 0.94 * r(3))
                    } else if i == 0 || r(5) < 0.55 {
                        (cover.fern.or(cover.small_fern), 1.48 - 0.17 * shade + (0.96 - 0.21 * shade) * r(3))
                    } else {
                        (cover.small_fern.or(cover.fern), 1.18 + 1.12 * r(3) + 0.85 * shade)
                    };
                    let Some(template) = model else { continue };
                    let rgb = if bush {
                        self.forest.shrub(p, here, r(7))
                    } else if Some(template) == cover.scrub {
                        // Keep the pale, open scrub close to the surrounding leaf colour.
                        u32::from_le_bytes([95, 154, 119, 255])
                    } else {
                        u32::MAX
                    };
                    let tint = super::super::visibility::undergrowth(rgb, here.trees);
                    out.push(placed(
                        template,
                        Vec3::new(p.x, y - 0.02, p.y),
                        r(6) * std::f32::consts::TAU,
                        scale,
                        slope * 0.45,
                        tint,
                    ));
                }
                let minimum = if shade > 0.75 && fern_first != 0 { 5 } else { 3 };
                if out.len() - first < minimum {
                    out.truncate(first);
                } else {
                    colonies.push((first..out.len(), PlantId::generated(tile.key, Layer::Floor, (z * STEPS + x) as u64, 0)));
                }
            }
        }
    }
}

#[test]
fn neighbouring_roots_block_trunks_and_reduce_the_open_share() {
    let mut roots = Roots::new(Vec2::ZERO);
    roots.insert(Vec2::new(-0.1, 6.0), 3.0);
    let (gap, light) = roots.sample(Vec2::new(0.1, 6.0));
    assert!(gap < 0.05 && light < 0.15);
    assert_eq!(roots.sample(Vec2::new(4.0, 6.0)).1, 1.0);
}
