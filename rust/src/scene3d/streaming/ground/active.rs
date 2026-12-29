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
    owner: Option<EntityId>,
    version: u64,
    tiles: BTreeMap<Node, Arc<Tile>>,
    near: BTreeMap<Node, Arc<Tile>>,
}

impl ActiveGround {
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
