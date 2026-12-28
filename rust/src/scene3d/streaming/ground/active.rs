use super::super::{CELL, Node, Streaming3D};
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
            if tile.grass.is_some() {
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
        let key = (p / CELL).floor().as_ivec2();
        let state = self.0.read().unwrap();
        (0..=6).find_map(|level| {
            let span = 1 << level;
            let x = key.x.div_euclid(span) * span;
            let z = key.y.div_euclid(span) * span;
            state.tiles.get(&Node { x, z, level }).cloned()
        })
    }

    pub fn surface(&self, p: Vec2) -> Option<(f32, Vec2)> {
        self.tile(p)?.part.surface_at(p)
    }

    pub(crate) fn shares(&self, place: Vec3) -> Option<[f32; 4]> {
        let p = Vec2::new(place.x, place.z);
        self.tile(p)?.shares(p)
    }
}
