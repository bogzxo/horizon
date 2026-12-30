//! Three render worlds that take turns, so that handing one to the render thread copies little and
//! allocates nothing. With one frame in flight two are enough. The third covers a held frame.

use std::ops::Range;
use std::sync::Arc;

use bytemuck::Zeroable;

use crate::render3d::RenderWorld3D;
use crate::render3d::nanite::gpu::GpuInstance;

use super::materials::MaterialTable;

/// Ranges that moved in the last frames. A world of the ring is at most this many frames behind, unless a
/// frame is held for long.
const REMEMBERED: usize = 4;

#[derive(Default)]
struct Place {
    world: Arc<RenderWorld3D>,
}

#[derive(Default)]
pub(super) struct Ring {
    places: [Place; 3],
    /// What moved in an epoch, at `epoch % REMEMBERED`.
    moved: [Vec<Range<u32>>; REMEMBERED],
    epoch: u64,
    last: usize,
}

impl Ring {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Whether anybody still has the world that was filled last.
    pub fn is_held(&self) -> bool {
        Arc::strong_count(&self.places[self.last].world) > 1
    }

    /// Bytes of all worlds that nobody else holds, and of the last one.
    pub fn held(&self) -> u64 {
        self.places.iter().map(|place| super::held::world(&place.world)).sum()
    }

    /// Starts the next epoch. Write into the vector which instances moved in it, sorted and apart.
    pub fn advance(&mut self) -> &mut Vec<Range<u32>> {
        self.epoch += 1;
        let moved = &mut self.moved[self.epoch as usize % REMEMBERED];
        moved.clear();
        moved
    }

    /// Brings the first world nobody holds up to date and lets `fill` write the lists that are made anew in
    /// every frame, which it finds empty.
    pub fn fill(
        &mut self,
        instances: &[GpuInstance],
        materials: &MaterialTable,
        fill: impl FnOnce(&mut RenderWorld3D),
    ) -> Arc<RenderWorld3D> {
        let free = self.places.iter_mut().position(|place| Arc::get_mut(&mut place.world).is_some());
        self.last = free.unwrap_or(0);
        let place = &mut self.places[self.last];
        if free.is_none() {
            // Every world is held somewhere. That costs an allocation, but the frame isn't lost.
            *place = Place::default();
        }
        if let Some(world) = Arc::get_mut(&mut place.world) {
            // Account for every field so new frame data cannot accidentally survive recycling.
            let RenderWorld3D {
                epoch, views, debug_draw, instances: shown, moved, only_marks,
                instance_materials, materials: looks, material_versions,
                lights, light_ids, probes, light_probes, fog_volumes, fog_shafts,
                grass, hair, sun_ground, crowns, growths, emitters, bursts, waters,
                streams_water, ripples, ground, seconds, environment, shares, clouds, bolt,
                wind, weather, soon, meshes, textures, sharper, texture_layers,
            } = world;
            let behind = self.epoch - *epoch;
            if *epoch > 0 && behind <= REMEMBERED as u64 && shown.len() <= instances.len() {
                // Instances that are new count as moved.
                shown.resize(instances.len(), GpuInstance::zeroed());
                for epoch in *epoch + 1..=self.epoch {
                    for range in &self.moved[epoch as usize % REMEMBERED] {
                        let range = range.start as usize..range.end as usize;
                        shown[range.clone()].copy_from_slice(&instances[range]);
                    }
                }
            } else {
                shown.clear();
                shown.extend_from_slice(instances);
            }
            moved.clear();
            moved.extend_from_slice(&self.moved[self.epoch as usize % REMEMBERED]);
            // A material that glows in and out is another one in each frame, and which instance wears it is not.
            let [worn, all] = materials.versions;
            if material_versions[0] != worn {
                instance_materials.clear();
                instance_materials.extend_from_slice(&materials.instance_materials);
            }
            if material_versions[1] != all {
                looks.clear();
                looks.extend_from_slice(&materials.materials);
            }
            *material_versions = materials.versions;
            views.clear();
            *debug_draw = Default::default();
            *only_marks = false;
            lights.clear();
            light_ids.clear();
            probes.clear();
            light_probes.clear();
            fog_volumes.clear();
            *fog_shafts = None;
            grass.clear();
            hair.clear();
            *sun_ground = None;
            *crowns = None;
            growths.clear();
            emitters.clear();
            *bursts = false;
            waters.clear();
            *streams_water = false;
            ripples.clear();
            ground.clear();
            *seconds = 0.0;
            *environment = Default::default();
            *shares = Default::default();
            *clouds = Default::default();
            *bolt = None;
            *wind = Default::default();
            *weather = None;
            soon.clear();
            meshes.clear();
            textures.clear();
            sharper.clear();
            texture_layers.fill(0);
            *epoch = self.epoch;
            fill(world);
        }
        place.world.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_is_written_once_per_recycled_frame() {
        use crate::render3d::growth::GrowthSet;

        let mut ring = Ring::default();
        let write_growth = |world: &mut RenderWorld3D| {
            assert!(world.growths.is_empty());
            world.growths.push(GrowthSet { size: 0.125, kinds: Vec::new() });
        };
        ring.advance();
        let mut shown = ring.fill(&[], &MaterialTable::default(), write_growth);
        for _ in 1..100 {
            ring.advance();
            shown = ring.fill(&[], &MaterialTable::default(), write_growth);
            assert_eq!(shown.growths.len(), 1);
        }
        ring.advance();
        let bare = ring.fill(&[], &MaterialTable::default(), |_| {});
        assert!(bare.growths.is_empty());
        assert_eq!(shown.growths.len(), 1);
    }

    fn step(ring: &mut Ring, instances: &mut Vec<GpuInstance>, at: usize) -> Arc<RenderWorld3D> {
        if at == instances.len() {
            instances.push(GpuInstance::zeroed());
        }
        let moved = ring.advance();
        moved.push(at as u32..at as u32 + 1);
        instances[at].entity = ring.epoch() as u32;
        ring.fill(instances, &MaterialTable::default(), |world| world.probes.reserve(8))
    }

    #[test]
    fn a_free_world_is_used_again_and_a_held_one_is_left_alone() {
        let (mut ring, mut instances) = (Ring::default(), vec![]);
        let held = step(&mut ring, &mut instances, 0);
        let before = held.instances.clone();
        let second = Arc::as_ptr(&step(&mut ring, &mut instances, 0));
        let third = step(&mut ring, &mut instances, 0);
        assert_eq!(Arc::as_ptr(&third), second);
        assert!(third.probes.is_empty() && third.probes.capacity() > 0);
        assert_eq!((held.epoch, third.epoch), (1, 3));
        assert_eq!(held.instances, before);
        assert!(ring.is_held());
        drop(third);
        assert!(!ring.is_held());
    }

    #[test]
    fn a_ring_that_is_all_held_still_gives_a_world() {
        let (mut ring, mut instances) = (Ring::default(), vec![]);
        let held: Vec<_> = (0..5).map(|_| step(&mut ring, &mut instances, 0)).collect();
        assert_eq!(held.iter().map(|world| world.epoch).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    /// Whatever is held, and for however long, every world is what the scene is.
    #[test]
    fn a_world_that_was_away_catches_up() {
        let (mut ring, mut instances) = (Ring::default(), vec![]);
        let mut held = std::collections::VecDeque::new();
        let mut random = 7u32;
        for _ in 0..500 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = (random >> 16) as usize % (instances.len() + 1).min(40);
            let world = step(&mut ring, &mut instances, at);
            assert_eq!(world.instances, instances);
            held.push_back(world);
            while held.len() > (random >> 8) as usize % 4 {
                // Not always the oldest, so that one may stay away for long.
                if random & 0x40 == 0 { held.pop_back() } else { held.pop_front() };
            }
        }
    }
}
