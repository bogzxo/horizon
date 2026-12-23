//! Where somebody starts in a 2D scene: the C# `Horizon.Engine.SpawnPoint2D`.
//!
//! Put it on an entity and the spawn is that entity's world position, so it is placed, moved and
//! saved in a `.scene.hor` like anything else:
//!
//! ```text
//! { name: "Player One", type: "Horizon.Engine.SceneNode2D",
//!   transform_2d: { pos: vec(520, 96) },
//!   components: [ { type: "Horizon.Engine.SpawnPoint2D", properties: { Slot: 0, Facing: 1 } } ] }
//! ```

use glam::Vec2;
use horizon_scene::{Component, EntityId, World};

/// Marks where somebody starts: player one, player two, an enemy wave. It does nothing on its own
/// each tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPoint2D {
    /// Which spawn this is. Player one is slot 0. Two spawns of a scene should not share one.
    pub slot: i32,
    facing: i32,
    /// Whether the spawn is used.
    pub active: bool,
}

impl Default for SpawnPoint2D {
    fn default() -> Self {
        Self {
            slot: 0,
            facing: 0,
            active: true,
        }
    }
}

impl Component for SpawnPoint2D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl SpawnPoint2D {
    pub fn new(slot: i32) -> Self {
        Self {
            slot,
            ..Self::default()
        }
    }

    /// Which way whoever starts here faces: 1 to the right, -1 to the left, 0 for whatever the
    /// game decides.
    pub fn facing(&self) -> i32 {
        self.facing
    }

    /// Sets [`facing`](Self::facing). Only the sign is kept.
    pub fn set_facing(&mut self, facing: i32) {
        self.facing = facing.signum();
    }

    pub fn with_facing(mut self, facing: i32) -> Self {
        self.set_facing(facing);
        self
    }

    /// Where the spawn of `entity` is in the world, the origin when the entity is gone.
    pub fn position(world: &World, entity: EntityId) -> Vec2 {
        world.transform(entity).map_or(Vec2::ZERO, |t| t.position)
    }

    /// Every active spawn point on `root` and the entities under it (the whole world when `root`
    /// is `None`), in slot order, ties in tree order. Entities that are switched off are skipped
    /// with everything under them.
    pub fn collect(world: &World, root: Option<EntityId>) -> Vec<(EntityId, SpawnPoint2D)> {
        let mut found = Vec::new();
        match root {
            Some(root) => walk(world, root, &mut found),
            None => {
                for &root in world.roots() {
                    walk(world, root, &mut found);
                }
            }
        }
        // `sort_by_key` is stable, so two spawns in one slot keep the order of the tree.
        found.sort_by_key(|(_, spawn)| spawn.slot);
        found
    }

    /// The first active spawn of `slot` on or under `root`.
    pub fn try_find(
        world: &World,
        root: Option<EntityId>,
        slot: i32,
    ) -> Option<(EntityId, SpawnPoint2D)> {
        Self::collect(world, root)
            .into_iter()
            .find(|(_, spawn)| spawn.slot == slot)
    }
}

fn walk(world: &World, id: EntityId, found: &mut Vec<(EntityId, SpawnPoint2D)>) {
    let Some(entity) = world.entity(id) else {
        return;
    };
    if !entity.enabled {
        return;
    }
    found.extend(
        entity
            .components::<SpawnPoint2D>()
            .filter(|spawn| spawn.active)
            .map(|spawn| (id, *spawn)),
    );
    for &child in entity.children() {
        walk(world, child, found);
    }
}
