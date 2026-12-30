use super::super::edits::PlantId;
use super::super::obstacles::{Plant, box_hit};
use super::super::{CELL, Detail, Node, Streaming3D};
use super::Tile;
use crate::scene::{EntityId, World};
use glam::{Vec2, Vec3};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

/// Only the published cut is visible to scripts and physics. The streaming
/// worker never writes here, and all data is shared with the render cells.
#[derive(Clone, Default)]
pub struct ActiveGround(Arc<RwLock<Published>>);

#[derive(Default)]
struct Published {
    focus: Vec<Node>,
    focus_version: u64,
    owner: Option<EntityId>,
    version: u64,
    tiles: BTreeMap<Node, Arc<Tile>>,
    near: BTreeMap<Node, Arc<Tile>>,
}

impl ActiveGround {
    /// A private view of full-detail tiles for editing away from the streamed viewport.
    pub fn for_editing(tiles: impl IntoIterator<Item = Arc<Tile>>) -> Self {
        let near: BTreeMap<_, _> = tiles.into_iter().filter(|tile| tile.detail == Detail::Trees)
            .map(|tile| (tile.key, tile)).collect();
        let state = Published { tiles: near.clone(), near, ..Published::default() };
        Self(Arc::new(RwLock::new(state)))
    }

    pub(crate) fn focus(&self, spots: &[[i32; 2]]) {
        let mut distances = BTreeMap::new();
        for &[x, z] in spots {
            let p = Vec2::new(x as f32, z as f32) * 4.0;
            let cell = (p / CELL).floor().as_ivec2();
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let n = Node { x: cell.x + dx, z: cell.y + dz, level: 0 };
                    let distance = n.distance(p);
                    if distance <= 36.0 {
                        let nearest = distances.entry(n).or_insert(distance);
                        *nearest = distance.min(*nearest);
                    }
                }
            }
        }
        let mut nodes = distances.into_iter().collect::<Vec<_>>();
        if nodes.len() > 64 {
            nodes.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            nodes.truncate(64);
            nodes.sort_unstable_by_key(|pair| pair.0);
        }
        let mut state = self.0.write().unwrap();
        if !state.focus.iter().copied().eq(nodes.iter().map(|pair| pair.0)) {
            state.focus = nodes.into_iter().map(|pair| pair.0).collect();
            state.focus_version += 1;
        }
    }

    pub(in crate::scene3d::streaming) fn focus_version(&self) -> u64 {
        self.0.read().unwrap().focus_version
    }
    pub(in crate::scene3d::streaming) fn focus_nodes(&self) -> Vec<Node> {
        self.0.read().unwrap().focus.clone()
    }

    pub fn plant(&self, id: PlantId) -> Option<Plant> {
        let state = self.0.read().unwrap();
        let tile = state.near.get(&Node { x: id.x, z: id.z, level: 0 })?;
        tile.plants.items.iter().find(|p| p.id == id).copied()
    }

    /// Distance in metres to the first selection box. Members of a floor
    /// colony share one id so a stroke takes the whole colony with it.
    pub fn pick(&self, from: Vec3, direction: Vec3, limit: f32) -> Option<(PlantId, f32)> {
        let dir = direction.try_normalize()?;
        if !from.is_finite() || !(limit >= 0.0) {
            return None;
        }
        let state = self.0.read().unwrap();
        state
            .near
            .values()
            .flat_map(|tile| &tile.plants.items)
            .filter_map(|item| Some((item.id, box_hit(item.min, item.max, from, dir, limit)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn plants_in(&self, center: Vec2, radius: f32) -> Vec<Plant> {
        let state = self.0.read().unwrap();
        let mut found = BTreeMap::new();
        for plant in state.near.values().flat_map(|tile| &tile.plants.items) {
            let p = plant.transform.translation;
            if center.distance(Vec2::new(p.x, p.z)) <= radius {
                found.entry(plant.id).or_insert(*plant);
            }
        }
        found.into_values().collect()
    }

    pub(crate) fn solids(&self, from: Vec3, dir: Vec3, limit: f32) -> Option<(f32, Vec3)> {
        let state = self.0.read().unwrap();
        state
            .near
            .values()
            .filter_map(|tile| {
                let p = tile.key.min();
                let lo = Vec3::new(p.x - 24.0, f32::NEG_INFINITY, p.y - 24.0);
                let hi = Vec3::new(p.x + CELL + 24.0, f32::INFINITY, p.y + CELL + 24.0);
                box_hit(lo, hi, from, dir, limit)?;
                tile.plants.ray(from, dir, limit)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub(crate) fn detailed(&self, node: Node) -> bool {
        self.0.read().unwrap().near.contains_key(&node)
    }

    pub(crate) fn replace(&self, removed: &[Node], added: impl Iterator<Item = (EntityId, Arc<Tile>)>) {
        let mut state = self.0.write().unwrap();
        let mut changed = false;
        for key in removed {
            state.tiles.remove(key);
            changed |= state.near.remove(key).is_some();
        }
        for (owner, tile) in added {
            state.owner = Some(owner);
            if tile.detail == Detail::Trees {
                changed = true;
                state.near.insert(tile.key, tile.clone());
            }
            state.tiles.insert(tile.key, tile);
        }
        if changed {
            state.version = state.version.wrapping_add(1);
        }
    }

    pub(crate) fn collision(&self, previous: Option<(EntityId, u64)>) -> Option<(EntityId, u64, Vec<Arc<Tile>>)> {
        let state = self.0.read().unwrap();
        let owner = state.owner?;
        if Some((owner, state.version)) == previous {
            return None;
        }
        Some((owner, state.version, state.near.values().cloned().collect()))
    }

    pub(crate) fn of(world: &World, entity: EntityId) -> Option<Self> {
        let active = &world.resources.get::<Streaming3D>()?.active;
        (active.0.read().unwrap().owner == Some(entity)).then(|| active.clone())
    }

    fn tile(&self, p: Vec2) -> Option<Arc<Tile>> {
        if !p.is_finite() {
            return None;
        }
        let key = (p / CELL).floor().as_ivec2();
        let state = self.0.read().unwrap();
        let find = |key: glam::IVec2| {
            (0..=6).find_map(|level| {
                let span = 1 << level;
                let x = key.x.div_euclid(span) * span;
                let z = key.y.div_euclid(span) * span;
                state.tiles.get(&Node { x, z, level }).cloned()
            })
        };
        // The final row and column belong to the published surface even if
        // the next cell is outside the world or still waiting to be loaded.
        if let Some(tile) = find(key) {
            return Some(tile);
        }
        let edge = p.cmpeq(key.as_vec2() * CELL);
        let west = key.x.saturating_sub(1);
        let north = key.y.saturating_sub(1);
        if edge.x
            && let Some(tile) = find(glam::IVec2::new(west, key.y))
        {
            return Some(tile);
        }
        if edge.y
            && let Some(tile) = find(glam::IVec2::new(key.x, north))
        {
            return Some(tile);
        }
        if edge.all() { find(glam::IVec2::new(west, north)) } else { None }
    }

    // The top of a face can overhang a neighbouring cell. Test only the
    // bounds of the few meshes that physics currently has in the world.
    fn rock(&self, p: Vec2, mut height: f32) -> Option<(f32, Vec2)> {
        let state = self.0.read().unwrap();
        let mut found = None;
        for tile in state.near.values() {
            if let Some(faces) = &tile.faces
                && tile.key.distance(p) <= super::cliffs::CLIFF_REACH
                && let Some(hit) = faces.above(p, height)
            {
                height = hit.0;
                found = Some(hit);
            }
        }
        found
    }

    pub fn surface(&self, p: Vec2) -> Option<(f32, Vec2)> {
        let ground = self.tile(p)?.part.surface_at(p)?;
        Some(self.rock(p, ground.0).unwrap_or(ground))
    }

    pub(crate) fn shares(&self, place: Vec3) -> Option<[f32; 4]> {
        let p = Vec2::new(place.x, place.z);
        let tile = self.tile(p)?;
        let (y, _) = tile.part.surface_at(p)?;
        if place.y > y + 0.001 && self.rock(p, y).is_some() {
            return Some([0.0, 0.0, 0.0, 1.0]);
        }
        tile.shares(p)
    }
}
