//! Procedural cell source. Each prefix is rounded once, so neighbours agree on the population at an edge.
use super::*;
use std::sync::OnceLock;

#[derive(Clone, Deserialize)]
pub struct Member {
    pub template: usize,
    pub offset: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
}

#[derive(Clone, Deserialize)]
pub struct PlantGroup {
    pub template: usize,
    pub members: Vec<Member>,
}

/// A triangular patch with legs of 128 m. Its local origin is the right angle.
#[derive(Clone, Deserialize)]
pub struct Patch {
    pub template: usize,
    pub density: f32,
    pub mix: f32,
    pub level: u8,
}

#[derive(Clone, Deserialize)]
pub struct Biome {
    #[serde(default)]
    pub cover: ground::Cover,
    pub names: Vec<String>,
    pub seed: u32,
    pub side: i32,
    pub trees: u64,
    pub groups: Vec<PlantGroup>,
    pub patches: Vec<Patch>,
    pub terrain: usize,
    pub shrub: Option<usize>,
    #[serde(default)]
    pub bushes: u64,
}

struct Terrain {
    biome: Biome,
    prefix: OnceLock<Vec<u64>>,
    shrubs: OnceLock<Vec<u64>>,
}

impl Biome {
    pub fn streaming(self) -> Result<Streaming3D, &'static str> {
        let n = self.names.len();
        let members = self.groups.first().map_or(0, |g| g.members.len());
        if self.bushes > 0 && self.shrub.is_none()
            || self.side < 2
            || self.side > 4096
            || self.side % 2 != 0
            || self.trees == 0
            || members == 0
            || !self.trees.is_multiple_of(members as u64)
            || self.patches.is_empty()
            || !self.cover.valid(n)
            || self.terrain >= n
            || self.shrub.is_some_and(|k| k >= n)
            || self.patches.iter().any(|p| p.template >= n)
            || self.groups.iter().any(|g| g.template >= n || g.members.len() != members || g.members.iter().any(|m| m.template >= n))
        {
            return Err("invalid terrain or plant templates");
        }
        Ok(Streaming3D {
            active: Default::default(),
            names: self.names.clone(),
            source: Arc::new(Terrain { biome: self, prefix: OnceLock::new(), shrubs: OnceLock::new() }),
        })
    }
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}
fn seed(x: i32, z: i32, key: u32) -> u32 {
    hash((x as u32).wrapping_mul(0x9e3779b9) ^ (z as u32).wrapping_mul(0x85ebca6b) ^ key)
}
fn unit(x: u32) -> f32 {
    (x >> 8) as f32 * (1.0 / 16777216.0)
}
pub(super) fn noise(p: Vec2, wavelength: f32, key: u32) -> f32 {
    let p = p / wavelength;
    let at = p.floor().as_ivec2();
    let f = p - p.floor();
    let t = f * f * (3.0 - 2.0 * f);
    let sample = |i, j| unit(seed(at.x + i, at.y + j, key));
    let along = |j| sample(0, j) * (1.0 - t.x) + sample(1, j) * t.x;
    along(0) * (1.0 - t.y) + along(1) * t.y
}

fn density(p: Vec2, s: u32) -> f32 {
    let v = noise(p, 281.0, s) * 0.53 + noise(p, 98.0, s ^ 72) * 0.32 + noise(p, 43.0, s ^ 74) * 0.15;
    ((v - 0.23) * 2.55).clamp(0.008, 1.0)
}
fn mix(p: Vec2, s: u32) -> f32 {
    noise(p, 378.0, s ^ 13) * 0.66 + noise(p, 93.0, s ^ 9) * 0.34
}
fn height(p: Vec2, s: u32) -> f32 {
    (noise(p, 1760.0, s ^ 123) - 0.5) * 92.0 + (noise(p, 510.0, s ^ 373) - 0.5) * 20.0
}

fn plane(node: Node, flip: bool, s: u32) -> Affine3 {
    let size = node.size();
    let min = node.min();
    let at = if flip { min + Vec2::splat(size) } else { min };
    let width = if flip { -size } else { size };
    let y = height(at, s);
    let x = Vec3::new(width, height(at + Vec2::X * width, s) - y, 0.0) / CELL;
    let z = Vec3::new(0.0, height(at + Vec2::Y * width, s) - y, width) / CELL;
    Affine3 { matrix3: Mat3::from_cols(x, Vec3::Y, z), translation: Vec3::new(at.x, y, at.y) }
}

pub(super) fn ground(p: Vec2, s: u32) -> (f32, Vec2) {
    let key = (p / CELL).floor().as_ivec2();
    let node = Node { x: key.x, z: key.y, level: 0 };
    let m = plane(node, (p - node.min()).element_sum() > CELL, s);
    let grad = Vec2::new(m.matrix3.x_axis.y, m.matrix3.z_axis.y) / m.matrix3.x_axis.x;
    let at = m.translation;
    (at.y + grad.dot(p - Vec2::new(at.x, at.z)), grad)
}

fn placed(template: usize, p: Vec3, yaw: f32, scale: f32, gradient: Vec2, tint: u32) -> Placement {
    let mut m = Mat3::from_rotation_y(yaw) * scale;
    for axis in [&mut m.x_axis, &mut m.z_axis] {
        axis.y = gradient.x * axis.x + gradient.y * axis.z;
    }
    Placement { template, transform: Affine3 { matrix3: m, translation: p }, tint }
}

impl Terrain {
    fn index(&self, bushes: bool) -> Vec<u64> {
        let b = &self.biome;
        let half = b.side / 2;
        let mut weights = Vec::with_capacity((b.side * b.side) as usize);
        let mut sum = 0u64;
        for z in -half..half {
            for x in -half..half {
                let base = Vec2::new(x as f32, z as f32) * CELL;
                let mut weight = 0.0;
                for i in 0..4 {
                    for j in 0..4 {
                        let p = base + Vec2::new(i as f32 + 0.5, j as f32 + 0.5) * 32.0;
                        let d = density(p, b.seed);
                        weight += if bushes { (1.0 - (d - 0.43).abs() * 1.7).max(0.03) * noise(p, 82.0, b.seed ^ 88) } else { d };
                    }
                }
                let w = (weight * 1024.0).round() as u64;
                sum += w;
                weights.push(w);
            }
        }
        let groups = if bushes { b.bushes } else { b.trees / b.groups[0].members.len() as u64 };
        let stride = (b.side + 1) as usize;
        let mut prefix = vec![0; stride * stride];
        let mut used = 0u64;
        for (z, row) in weights.chunks(b.side as usize).enumerate() {
            let start = (z + 1) * stride;
            let before = (u128::from(used) * u128::from(groups) / u128::from(sum)) as u64;
            for (i, w) in row.iter().enumerate() {
                used += w;
                let through = (u128::from(used) * u128::from(groups) / u128::from(sum)) as u64;
                prefix[start + i + 1] = prefix[start + i + 1 - stride] + (through - before);
            }
        }
        prefix
    }

    fn groups(&self, key: Node) -> u64 {
        self.amount(key, self.prefix.get_or_init(|| self.index(false)))
    }

    fn amount(&self, key: Node, prefix: &[u64]) -> u64 {
        let b = &self.biome;
        let d = 1 << key.level;
        let sum = |i, j| prefix[((key.z + b.side / 2 + j) * (b.side + 1) + key.x + b.side / 2 + i) as usize];
        sum(d, d) + sum(0, 0) - sum(d, 0) - sum(0, d)
    }

    fn grow(&self, key: Node, detail: Detail, out: &mut Cell) {
        let b = &self.biome;
        let mut state = seed(key.x, key.z, b.seed ^ 91);
        let mut rand = || {
            state = state.wrapping_add(0x9e3779b9);
            unit(hash(state))
        };
        let base = key.min();
        for _ in 0..self.groups(key) {
            let mut spot = base;
            for _ in 0..64 {
                spot = base + Vec2::new(rand(), rand()) * CELL;
                if rand() <= density(spot, b.seed) {
                    break;
                }
            }
            let f = (mix(spot, b.seed) + (rand() - 0.5) * 0.64).clamp(0.0, 0.99999);
            let group = &b.groups[(f * b.groups.len() as f32) as usize];
            let yaw = rand() * std::f32::consts::TAU;
            let scale = 0.78 + 0.35 * rand();
            let (y, grad) = ground(spot, b.seed);
            let pos = Vec3::new(spot.x, y, spot.y);
            let tint = u32::from_le_bytes([(197.0 + rand() * 58.0) as u8, (215.0 + rand() * 40.0) as u8, 208, 255]);
            if detail == Detail::Groups {
                out.plants.push(placed(group.template, pos, yaw, scale, grad, tint));
            } else {
                let rotation = Mat3::from_rotation_y(yaw) * scale;
                for member in &group.members {
                    let mut p = pos + rotation * Vec3::from(member.offset);
                    p.y += ground(Vec2::new(p.x, p.z), b.seed).0 - y;
                    out.plants.push(placed(member.template, p, yaw + member.yaw, scale * member.scale, Vec2::ZERO, tint));
                }
            }
        }
        if let Some(template) = b.shrub {
            let mut centre = base;
            for i in 0..out.bushes {
                if i % 5 == 0 {
                    for _ in 0..32 {
                        centre = base + Vec2::new(rand(), rand()) * CELL;
                        let edge = (1.0 - (density(centre, b.seed) - 0.43).abs() * 1.7).max(0.03);
                        if rand() < edge * noise(centre, 25.0, b.seed ^ 88) {
                            break;
                        }
                    }
                }
                let p = centre + Vec2::from_angle(rand() * std::f32::consts::TAU) * (6.0 * rand().sqrt());
                out.plants.push(placed(
                    template,
                    Vec3::new(p.x, ground(p, b.seed).0, p.y),
                    rand() * std::f32::consts::TAU,
                    0.4 + rand() * 0.55,
                    Vec2::ZERO,
                    u32::MAX,
                ));
            }
        }
    }
}

impl CellSource for Terrain {
    fn roots(&self) -> Vec<Node> {
        let half = self.biome.side / 2;
        let level = half.trailing_zeros().min(6) as u8;
        let range = || (-half..half).step_by(1 << level);
        range().flat_map(|z| range().map(move |x| Node { x, z, level })).collect()
    }
    fn count(&self) -> u64 {
        self.biome.trees
    }
    fn bushes(&self) -> u64 {
        self.biome.bushes
    }
    fn load(&self, key: Node, detail: Detail) -> Cell {
        let b = &self.biome;
        let mut cell = Cell { trees: self.groups(key) * b.groups[0].members.len() as u64, ..Cell::default() };
        if b.bushes > 0 {
            cell.bushes = self.amount(key, self.shrubs.get_or_init(|| self.index(true)));
        }
        for flip in [false, true] {
            let transform = plane(key, flip, b.seed);
            cell.terrain.push(Placement { template: b.terrain, transform, tint: u32::MAX });
            if detail == Detail::Canopy && cell.trees != 0 {
                let p = key.min() + Vec2::splat(key.size() * if flip { 2.0 / 3.0 } else { 1.0 / 3.0 });
                let d = density(p, b.seed);
                let f = mix(p, b.seed);
                let cost = |a: &Patch| f32::from(a.level.abs_diff(key.level)) * 10.0 + (d - a.density).abs() + (f - a.mix).abs();
                let patch = b.patches.iter().min_by(|a, b| cost(a).total_cmp(&cost(b))).unwrap();
                cell.plants.push(Placement { template: patch.template, transform, tint: u32::MAX });
            }
        }
        if detail != Detail::Canopy {
            self.grow(key, detail, &mut cell);
        }
        cell
    }
}
