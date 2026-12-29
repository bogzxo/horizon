//! Procedural cell source. Each prefix is rounded once, so neighbours agree on the population at an edge.
use super::*;
use edits::{Edits, Layer, PlantId, Snapshot};
use obstacles::Plants;

#[path = "changes.rs"]
mod changes;
use std::sync::OnceLock;

#[path = "stand.rs"]
mod stand;
#[path = "floor.rs"]
mod floor;
use stand::Forest;

/// Bounds and linear reflectance of the leafy part of a source model.
#[derive(Clone, Deserialize)]
pub struct CrownProfile {
    pub radius: f32,
    pub height: f32,
    pub pointed: bool,
    pub color: [f32; 3],
    /// Highest leaf on a nine by nine grid in model space. Empty for a simple analytic crown.
    #[serde(default)]
    pub heights: Vec<f32>,
}

#[derive(Clone, Deserialize)]
pub struct Member {
    pub crown: CrownProfile,
    pub template: usize,
    pub offset: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
}

/// Matching groups can have different proportions of conifers. Other
/// habitats are optional and fall back to the ordinary woodland mix.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Habitat {
    #[default]
    Mixed,
    Bank,
    Edge,
    Snag,
}

#[derive(Clone, Deserialize)]
pub struct PlantGroup {
    #[serde(default)]
    pub habitat: Habitat,
    /// All members in one mesh, for the ring behind the nearest one. Without it they are drawn one by one there too.
    pub template: Option<usize>,
    /// Groups may differ in length. Whoever has fewer than the longest leaves the other places empty.
    pub members: Vec<Member>,
}

/// The detailed model and its low resolution volume have the same origin and dimensions.
#[derive(Clone, Deserialize)]
pub struct Shrub {
    pub template: usize,
    pub proxy: usize,
    pub height: f32,
    pub moisture: f32,
}

#[derive(Clone, Deserialize)]
pub struct Biome {
    #[serde(default)]
    pub cover: ground::Cover,
    pub names: Vec<String>,
    pub seed: u32,
    pub side: i32,
    /// Places for trees, a multiple of those in the longest group.
    pub trees: u64,
    pub groups: Vec<PlantGroup>,
    pub canopy: usize,
    pub terrain: usize,
    #[serde(default)]
    pub shrubs: Vec<Shrub>,
    #[serde(default)]
    pub bushes: u64,
}

#[derive(Clone, Copy)]
struct Stand {
    spot: Vec2,
    group: usize,
    yaw: f32,
    scale: f32,
    tint: u32,
    density: f32,
}

impl Stand {
    // A position has one rank even if two neighbouring tiles sample its crown.
    fn in_surface(&self, detail: Detail) -> bool {
        match detail {
            Detail::Canopy => true,
            Detail::Crowns(step) => hash(self.spot.x.to_bits() ^ self.spot.y.to_bits().rotate_left(13)) & 3 < u32::from(step),
            _ => false,
        }
    }
}

struct Stands {
    groups: Vec<Stand>,
}

// Cache nearby centres only. A neighbour can contribute to a crown along any
// of the four edges. The order of eviction never changes the resulting mesh.
#[derive(Default)]
struct Centres {
    known: HashMap<Node, Arc<OnceLock<Stands>>>,
    age: std::collections::VecDeque<Node>,
}

struct Terrain {
    edits: Option<Edits>,
    centres: Mutex<Centres>,
    biome: Biome,
    forest: Forest,
    world: OnceLock<World>,
    counts: OnceLock<[Vec<u64>; 2]>,
    comparison: Option<Detail>,
    isolate: Option<Detail>,
}

impl Biome {
    /// Places in each stand. All counts of trees are counts of places, so a cell knows its own without choosing its stands.
    pub(super) fn places(&self) -> u64 {
        self.groups.iter().map(|g| g.members.len()).max().unwrap_or(0) as u64
    }

    pub fn streaming(self) -> Result<Streaming3D, &'static str> {
        self.source(None)
    }

    pub fn with_edits(self, edits: Edits) -> Result<Streaming3D, &'static str> {
        self.source(Some(edits))
    }

    fn source(self, edits: Option<Edits>) -> Result<Streaming3D, &'static str> {
        let n = self.names.len();
        let places = self.places();
        if self.bushes > 0 && self.shrubs.is_empty()
            || self.side < 2
            || self.side > 4096
            || self.side % 2 != 0
            || self.trees == 0
            || places == 0
            || !self.trees.is_multiple_of(places)
            || self.canopy >= n
            || !self.cover.valid(n)
            || self.terrain >= n
            || self
                .shrubs
                .iter()
                .any(|s| s.template >= n || s.proxy >= n || !s.height.is_finite() || s.height <= 0.0 || !(0.0..=1.0).contains(&s.moisture))
            || self.groups.iter().any(|g| {
                g.template.is_some_and(|merged| merged >= n)
                    || g.members.is_empty()
                    || g.members.iter().any(|m| {
                        m.template >= n
                            || !(m.crown.radius > 0.0 && m.crown.height > 0.0)
                            || !m.crown.radius.is_finite()
                            || !m.crown.height.is_finite()
                            || !m.crown.color.iter().all(|v| v.is_finite())
                            || !matches!(m.crown.heights.len(), 0 | 81)
                            || !m.crown.heights.iter().all(|y| y.is_finite() && *y >= 0.0 && *y <= m.crown.height + 0.001)
                    })
            })
        {
            return Err("invalid terrain or plant templates");
        }
        // Diagnostics keep the camera, sun, seed and ground unchanged.
        let ring = |key| match std::env::var(key).as_deref() {
            Ok("trees") => Some(Detail::Trees),
            Ok("groups") => Some(Detail::Groups),
            Ok("canopy") => Some(Detail::Canopy),
            _ => None,
        };
        Ok(Streaming3D {
            active: Default::default(),
            names: self.names.clone(),
            source: Arc::new(Terrain {
                edits,
                forest: Forest::new(&self.groups, self.seed),
                biome: self,
                centres: Mutex::default(),
                world: OnceLock::new(),
                counts: OnceLock::new(),
                comparison: ring("HORIZON_COMPARE_CELL"),
                isolate: ring("HORIZON_ISOLATE_RING"),
            }),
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

fn placed(template: usize, p: Vec3, yaw: f32, scale: f32, gradient: Vec2, tint: u32) -> Placement {
    let mut m = Mat3::from_rotation_y(yaw) * scale;
    for axis in [&mut m.x_axis, &mut m.z_axis] {
        axis.y = gradient.x * axis.x + gradient.y * axis.z;
    }
    Placement { template, transform: Affine3 { matrix3: m, translation: p }, tint }
}

fn samples(base: Vec2) -> impl Iterator<Item = Vec2> + Clone {
    (0..16).map(move |i| base + Vec2::new((i % 4) as f32 + 0.5, (i / 4) as f32 + 0.5) * 32.0)
}

// The fallback uses exactly the quadrature sites that gave this cell a positive weight.
fn site(world: &World, base: Vec2, rand: &mut impl FnMut() -> f32, weight: impl Fn(Site) -> f32) -> (Vec2, Site) {
    for _ in 0..32 {
        let p = base + Vec2::new(rand(), rand()) * CELL;
        let sample = world.sample(p);
        if rand() < weight(sample) {
            return (p, sample);
        }
    }
    let start = (rand() * 16.0) as usize;
    samples(base)
        .cycle()
        .skip(start)
        .take(16)
        .map(|p| (p, world.sample(p)))
        .find(|&(_, sample)| weight(sample) > 0.0)
        .expect("a populated cell has a dry sample")
}

impl Terrain {
    fn world(&self) -> &World {
        self.world.get_or_init(|| World::new(self.biome.side, self.biome.seed))
    }

    fn index(&self) -> [Vec<u64>; 2] {
        let b = &self.biome;
        let half = b.side / 2;
        let world = self.world();
        let row = |z: i32| {
            (-half..half)
                .map(|x| {
                    let mut weights = [0.0; 2];
                    for p in samples(Vec2::new(x as f32, z as f32) * CELL) {
                        let site = world.sample(p);
                        weights[0] += site.trees;
                        weights[1] += site.bushes;
                    }
                    weights.map(|w| (w * 1024.0).round() as u64)
                })
                .collect::<Vec<_>>()
        };
        // Whoever loads the first cell gets here with `counts` taken, on a thread of a pool. A thread that waits for others of its pool
        // takes the next cell meanwhile, and that one would wait for `counts` for ever. So the rows have threads of their own.
        let rows: Vec<_> = (-half..half).collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 8));
        let weights: Vec<_> = std::thread::scope(|scope| {
            let parts = rows.chunks(rows.len().div_ceil(threads).max(1));
            let parts: Vec<_> = parts.map(|part| scope.spawn(|| part.iter().copied().flat_map(row).collect::<Vec<_>>())).collect();
            parts.into_iter().flat_map(|part| part.join().expect("the plants of a row are counted")).collect()
        });
        let totals = [b.trees / b.places(), b.bushes];
        let stride = (b.side + 1) as usize;
        std::array::from_fn(|kind| {
            let mut prefix = vec![0; stride * stride];
            let sum = weights.iter().map(|w| w[kind]).sum::<u64>();
            if sum == 0 {
                return prefix;
            }
            let mut used = 0u64;
            let share = |n: u64| (u128::from(n) * u128::from(totals[kind]) / u128::from(sum)) as u64;
            for (z, row) in weights.chunks(b.side as usize).enumerate() {
                let start = (z + 1) * stride;
                let before = share(used);
                for (i, w) in row.iter().enumerate() {
                    used += w[kind];
                    prefix[start + i + 1] = prefix[start + i + 1 - stride] + (share(used) - before);
                }
            }
            prefix
        })
    }

    fn groups(&self, key: Node) -> u64 {
        self.amount(key, &self.counts.get_or_init(|| self.index())[0])
    }

    fn amount(&self, key: Node, prefix: &[u64]) -> u64 {
        let b = &self.biome;
        let d = 1 << key.level;
        let sum = |i, j| prefix[((key.z + b.side / 2 + j) * (b.side + 1) + key.x + b.side / 2 + i) as usize];
        sum(d, d) + sum(0, 0) - sum(d, 0) - sum(0, d)
    }

    fn stands(&self, key: Node) -> Arc<OnceLock<Stands>> {
        let entry = {
            let mut cache = self.centres.lock().unwrap();
            if let Some(known) = cache.known.get(&key) {
                known.clone()
            } else {
                if cache.age.len() == 4096 {
                    let oldest = cache.age.pop_front().unwrap();
                    cache.known.remove(&oldest);
                }
                cache.age.push_back(key);
                cache.known.entry(key).or_default().clone()
            }
        };
        entry.get_or_init(|| self.scatter(key));
        entry
    }

    fn scatter(&self, key: Node) -> Stands {
        let b = &self.biome;
        let mut state = seed(key.x, key.z, b.seed ^ 91);
        let mut rand = || {
            state = state.wrapping_add(0x9e3779b9);
            unit(hash(state))
        };
        let base = key.min();
        let world = self.world();
        let count = self.groups(key);
        let mut groups = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let (spot, sample) = site(world, base, &mut rand, |s| s.trees);
            // Keep the same number and order of draws as the placement
            // sequence so a palette change never relocates another tree.
            let choice = rand();
            let yaw = rand() * std::f32::consts::TAU;
            let stand = self.forest.select(spot, sample, [choice, rand(), rand(), rand()]);
            groups.push(Stand {
                spot,
                group: stand.group,
                yaw,
                scale: stand.scale,
                tint: stand.tint,
                density: sample.trees,
            });
        }
        Stands { groups }
    }

    // Crowns and rock faces both need individual roots, including members
    // that extend beyond their home cell. Expand only the stands in reach.
    fn members(&self, low: Vec2, high: Vec2, take: impl Fn(&Stand) -> bool, mut visit: impl FnMut(Vec2, &Stand, &Member, PlantId)) {
        let half = self.biome.side / 2;
        let first = (low / CELL).floor().as_ivec2();
        let last = (high / CELL).floor().as_ivec2();
        for z in first.y.max(-half)..=last.y.min(half - 1) {
            for x in first.x.max(-half)..=last.x.min(half - 1) {
                let entry = self.stands(Node { x, z, level: 0 });
                for (number, stand) in entry.get().unwrap().groups.iter().enumerate() {
                    if stand.spot.cmplt(low).any() || stand.spot.cmpgt(high).any() || !take(stand) {
                        continue;
                    }
                    let turn = Mat3::from_rotation_y(stand.yaw) * stand.scale;
                    for (i, member) in self.biome.groups[stand.group].members.iter().enumerate() {
                        let offset = turn * Vec3::from(member.offset);
                        let id = PlantId::generated(Node { x, z, level: 0 }, Layer::Tree, number as u64, i as u32);
                        visit(stand.spot + Vec2::new(offset.x, offset.z), stand, member, id);
                    }
                }
            }
        }
    }

    fn cliff_roots(&self, low: Vec2, high: Vec2) -> Vec<Vec2> {
        let mut roots = Vec::new();
        // The forest limits the distance to each member to 14.9 metres.
        self.members(
            low - 15.0,
            high + 15.0,
            |_| true,
            |p, _, _, _| {
                if p.cmpge(low).all() && p.cmple(high).all() {
                    roots.push(p);
                }
            },
        );
        roots
    }

    fn crown_field(&self, key: Node, detail: Detail, changes: &changes::Changes) -> super::canopy::Field {
        let mut field = super::canopy::Field::new(key);
        self.members(
            key.min() - 32.0,
            key.min() + CELL + 32.0,
            |stand| stand.in_surface(detail) && key.distance(stand.spot) <= 32.0,
            |p, stand, member, id| {
                if changes.removed(id) {
                    return;
                }
                field.cover(p, stand.scale * member.scale, stand.yaw + member.yaw, &member.crown, stand.tint);
            },
        );
        self.add_crowns(&mut field, detail, changes);
        field
    }

    fn grow(&self, key: Node, detail: Detail, out: &mut Cell, changes: &changes::Changes, records: &mut Plants) {
        let b = &self.biome;
        let places = b.places();
        let base = key.min();
        let world = self.world();
        let entry = self.stands(key);
        let stands = entry.get().unwrap();
        // Stand counts can change without changing the identity of any bush.
        let mut state = seed(key.x, key.z, b.seed ^ u32::from_le_bytes(*b"bush"));
        let mut rand = || {
            state = state.wrapping_add(0x9e3779b9);
            unit(hash(state))
        };
        let mut roots = Vec::new();
        for (number, stand) in stands.groups.iter().enumerate() {
            let &Stand { spot, group, yaw, scale, tint, density } = stand;
            let edited = changes.edited_stand(key, number as u64);
            if stand.in_surface(detail) {
                if edited {
                    let gone = |i| changes.removed(PlantId::generated(key, Layer::Tree, number as u64, i));
                    out.surface_trees += places - (0..b.groups[group].members.len() as u32).filter(|&i| gone(i)).count() as u64;
                    continue;
                }
                out.surface_trees += places;
                continue;
            }
            let group = &b.groups[group];
            let (y, grad) = changes.surface(world, spot, detail);
            let pos = Vec3::new(spot.x, y, spot.y);
            let tint = super::visibility::tint(tint, density);
            if let Some(merged) = group.template
                && detail != Detail::Trees
                && !edited
                && !changes.paint
            {
                out.plants.push(placed(merged, pos, yaw, scale, grad, tint));
            } else {
                let rotation = Mat3::from_rotation_y(yaw) * scale;
                for (index, member) in group.members.iter().enumerate() {
                    let id = PlantId::generated(key, Layer::Tree, number as u64, index as u32);
                    if changes.removed(id) {
                        continue;
                    }
                    let mut p = pos + rotation * Vec3::from(member.offset);
                    let (ground, slope) = changes.surface(world, Vec2::new(p.x, p.z), detail);
                    p.y += ground - y;
                    let size = scale * member.scale;
                    // An upright trunk needs its downhill edge below the
                    // surface too. Its footprint scales with the tree.
                    if world.land.forest_floor {
                        let radius = (0.13 * member.crown.radius).clamp(0.22, 0.85);
                        p.y -= size * (0.08 + radius * slope.length());
                    }
                    let foot = Vec3::new(p.x, ground, p.z);
                    if let Some(root) = b.cover.root(foot, slope, member.crown.radius * size, density, b.seed) {
                        roots.push(root);
                    }
                    let plant = placed(member.template, p, yaw + member.yaw, size, Vec2::ZERO, tint);
                    if detail == Detail::Trees {
                        records.tree(id, &plant, &member.crown);
                    }
                    out.plants.push(plant);
                }
            }
        }
        if detail.undergrowth() && !b.shrubs.is_empty() {
            let mut left = 0;
            let mut centre = base;
            let mut axis = Vec2::X;
            let mut radial = Vec2::ONE;
            let mut local = 0.0;
            let bushes = out.bushes;
            for number in 0..bushes {
                if left == 0 {
                    let (p, stand) = site(world, base, &mut rand, |s| s.bushes);
                    centre = p;
                    local = (stand.wetness + (rand() - 0.5) * 0.32).clamp(0.0, 1.0);
                    let bank = stand.bank < 26.0;
                    // Colonies run along the local contour at a shore. A centre can be
                    // anywhere in the cell and its offsets can cross the cell edge.
                    axis = if bank && stand.slope.length_squared() > 1.0e-6 {
                        stand.slope.normalize().perp()
                    } else {
                        Vec2::from_angle(rand() * std::f32::consts::TAU)
                    };
                    let extent = 4.0 + 7.0 * rand();
                    radial = Vec2::new(extent, extent * if bank { 0.28 } else { 0.47 + 0.48 * rand() });
                    left = 3 + (rand() * (4.0 + 8.0 * stand.bushes)) as usize;
                }
                left -= 1;
                let mut p = centre;
                let mut sample = world.sample(centre);
                for _ in 0..6 {
                    let offset = Vec2::from_angle(rand() * std::f32::consts::TAU) * (radial * rand().sqrt());
                    let candidate = centre + axis * offset.x + axis.perp() * offset.y;
                    let here = world.sample(candidate);
                    if here.bushes > 0.0 && here.understory > rand() * 0.32 {
                        p = candidate;
                        sample = here;
                        break;
                    }
                }
                let moisture = (local + (rand() - 0.5) * 0.45).clamp(0.0, 1.0);
                let shrub = b.shrubs.iter().min_by(|a, b| (a.moisture - moisture).abs().total_cmp(&(b.moisture - moisture).abs())).unwrap();
                let template = if detail == Detail::Trees { shrub.template } else { shrub.proxy };
                let height = 1.0 + 3.0 * (0.42 * sample.understory + 0.58 * rand());
                let tint = self.forest.shrub(p, sample, rand());
                let id = PlantId::generated(key, Layer::Bush, number, 0);
                let turn = rand() * std::f32::consts::TAU;
                if changes.removed(id) {
                    out.bushes -= 1;
                    continue;
                }
                let plant = placed(
                    template,
                    Vec3::new(p.x, changes.surface(world, p, detail).0, p.y),
                    turn,
                    height / shrub.height,
                    Vec2::ZERO,
                    super::visibility::undergrowth(tint, sample.trees),
                );
                if detail == Detail::Trees {
                    records.other(id, &plant, height);
                }
                out.plants.push(plant);
            }
        }
        out.plants.extend(roots);
    }
}

impl CellSource for Terrain {
    fn distant_trunk(&self, active: &ground::ActiveGround, from: Vec3, dir: Vec3, limit: f32) -> Option<(f32, Vec3)> {
        self.trunk_ray(active, from, dir, limit)
    }
    fn edits(&self) -> Option<&Edits> {
        self.edits.as_ref()
    }
    fn gone(&self) -> Vec<edits::Gone> {
        self.gone_plants()
    }
    fn roots(&self) -> Vec<Node> {
        let half = self.biome.side / 2;
        let level = half.trailing_zeros().min(6) as u8;
        let range = || (-half..half).step_by(1 << level);
        range().flat_map(|z| range().map(move |x| Node { x, z, level })).collect()
    }
    fn count(&self) -> u64 {
        self.biome.trees
    }
    fn has_water(&self) -> bool {
        drainage::has_basins(self.biome.side)
    }
    fn bushes(&self) -> u64 {
        self.biome.bushes
    }
    fn rock_templates(&self) -> &[usize] {
        &self.biome.cover.rocks
    }
    fn floor_pieces(&self) -> (u32, &[usize]) {
        (self.biome.seed, &self.biome.cover.debris)
    }
    fn cliff_templates(&self) -> Vec<usize> {
        self.biome.cover.cliffs.iter().map(|face| face.template).collect()
    }
    fn plant_groups(&self) -> &[PlantGroup] {
        &self.biome.groups
    }
    fn population(&self, key: Node) -> (u64, u64) {
        let trees = self.groups(key) * self.biome.places();
        let bushes = self.amount(key, &self.counts.get_or_init(|| self.index())[1]);
        (trees, bushes)
    }

    fn load(&self, key: Node, detail: Detail) -> Cell {
        self.load_with_understory(key, detail, 1.0)
    }

    fn load_with_understory(&self, key: Node, detail: Detail, fraction: f32) -> Cell {
        let b = &self.biome;
        let (trees, bushes) = self.population(key);
        let mut cell = Cell { trees, bushes, ..Cell::default() };
        let world = self.world();
        cell.waters = world.network.cells(key);
        // Even a closed stand needs the same relief as the next clearing. A single
        // sloping triangle can otherwise cut straight across a neighbouring valley.
        // Coarse crowns reuse the same 17 by 17 site samples as the terrain.
        // Keep these summaries only until this node's surface is cooked.
        let mut forest = Vec::new();
        let edits = self.edits.as_ref().map(|e| e.snapshot(key)).unwrap_or_default();
        let changes = self.changes(key, edits);
        let mut tile = ground::Tile::with_sites(key, detail, b.terrain, world, &changes.snapshot, |p, site| {
            if trees > 0 {
                // Fine cells need just the 4 by 4 sun samples. Coarse
                // crowns and water share the full habitat grid.
                let step = crate::render3d::shadow::SUN_SPACING as f32;
                let d = p - key.min();
                if key.level > 0 || (d.x % step == 0.0 && d.y % step == 0.0 && d.max_element() < key.size()) {
                    forest.push(self.forest.column(p, site));
                }
            }
        });
        let mut ids = Vec::new();
        tile.scatter_ids(&b.cover, world, &mut cell.plants, &mut ids);
        let mut index = 0;
        cell.plants.retain(|_| {
            let keep = !changes.removed(ids[index]);
            index += 1;
            keep
        });
        ids.retain(|id| !changes.removed(*id));
        let cover_count = cell.plants.len();
        if self.isolate.is_some_and(|selected| selected != detail) {
            cell.tile = Some(Arc::new(tile));
            return cell;
        }
        // Only switch the centre patch. Forcing individual trees on a whole view would
        // invalidate the working set and hide material differences behind page faults.
        let detail = if key.level == 0 && key.x == 0 && key.z == 0 { self.comparison.unwrap_or(detail) } else { detail };
        if detail != Detail::Canopy {
            self.grow(key, detail, &mut cell, &changes, &mut tile.plants);
            let mut colonies = Vec::new();
            if world.land.forest_floor && detail == Detail::Trees {
                self.woodland(&tile, fraction, &mut cell.plants, &mut colonies);
                changes.floor(&mut cell.plants, &mut tile.plants, colonies);
            }
            if !b.cover.cliffs.is_empty() {
                tile.add_cliffs_indexed(&b.cover.cliffs, world, cover_count, &mut cell.plants, &mut ids, |lo, hi| {
                    self.cliff_roots(lo, hi)
                });
            }
        }
        if detail == Detail::Trees {
            for (id, plant) in ids.into_iter().zip(&cell.plants) {
                tile.plants.cover(id, plant);
            }
        }
        self.apply_plants(key, detail, &changes, &mut cell, &mut tile.plants);
        tile.population_change = [cell.trees as i64 - trees as i64, cell.bushes as i64 - bushes as i64];
        tile.plants.finish(key);
        if (detail == Detail::Canopy || cell.surface_trees > 0) && cell.trees > 0 {
            let field = (key.level == 0).then(|| self.crown_field(key, detail, &changes));
            cell.proxy = super::canopy::build(key, b.canopy, world, &tile, field.as_ref(), &forest);
        }
        cell.tile = Some(Arc::new(tile));
        cell.sun_columns = forest.into_iter().map(|top| top.color.extend(top.height)).collect();
        cell
    }
}
