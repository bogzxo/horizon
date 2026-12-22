//! From the simulation's world to the renderer's [`RenderWorld3D`].
//!
//! Slot 2A fills [`Extractor3D`]: interpolated poses, stable instance slots and moved ranges. For now it
//! hands over an empty world with a rising epoch.

use std::sync::Arc;

use crate::render3d::RenderWorld3D;
use crate::scene::World;

/// Three render worlds that take turns, so that handing one to the render thread copies and allocates
/// nothing. With one frame in flight two are enough. The third covers a held frame.
#[derive(Default)]
pub struct RenderWorldRing {
    worlds: [Arc<RenderWorld3D>; 3],
    epoch: u64,
}

impl RenderWorldRing {
    /// Empties the first world nobody holds any more, gives it the next epoch and lets `fill` write it.
    pub fn fill(&mut self, fill: impl FnOnce(&mut RenderWorld3D)) -> Arc<RenderWorld3D> {
        self.epoch += 1;
        let free = self.worlds.iter_mut().position(|world| Arc::get_mut(world).is_some());
        let slot = &mut self.worlds[free.unwrap_or(0)];
        if free.is_none() {
            // Every world is held somewhere. That costs an allocation, but the frame isn't lost.
            *slot = Arc::default();
        }
        if let Some(world) = Arc::get_mut(slot) {
            world.clear();
            world.epoch = self.epoch;
            fill(world);
        }
        slot.clone()
    }
}

/// Belongs to the simulation, one for each [`World`] that is drawn in 3D.
#[derive(Default)]
pub struct Extractor3D {
    ring: RenderWorldRing,
}

impl Extractor3D {
    /// `interpolation` is `Frame::interpolation`: how far the frame is from the last tick to the next.
    pub fn extract(&mut self, _world: &World, _interpolation: f32) -> Arc<RenderWorld3D> {
        self.ring.fill(|_| {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_world_is_used_again_and_a_held_one_is_left_alone() {
        let mut ring = RenderWorldRing::default();
        let held = ring.fill(|world| world.instance_materials.push(7));
        let second = Arc::as_ptr(&ring.fill(|world| world.instance_materials.push(8)));
        let third = ring.fill(|_| {});
        assert_eq!(Arc::as_ptr(&third), second);
        assert!(third.instance_materials.is_empty() && third.instance_materials.capacity() > 0);
        assert_eq!((held.epoch, third.epoch), (1, 3));
        assert_eq!(held.instance_materials, [7]);
    }

    #[test]
    fn a_ring_that_is_all_held_still_gives_a_world() {
        let mut ring = RenderWorldRing::default();
        let held: Vec<_> = (0..4).map(|_| ring.fill(|_| {})).collect();
        assert_eq!(held.iter().map(|world| world.epoch).collect::<Vec<_>>(), [1, 2, 3, 4]);
    }

    #[test]
    fn an_extracted_world_is_empty_for_now() {
        let world = Extractor3D::default().extract(&World::new(), 0.5);
        assert_eq!(world.epoch, 1);
        assert!(world.views.is_empty() && world.instances.is_empty());
    }
}
