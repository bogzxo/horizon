//! What is under a roof, for the rain in the picture. Rays through the colliders of the scene fall from high above onto the cells of
//! a [`Cover`], a few in each frame. So it needs no more than what physics knows anyway, and a scene without colliders is wet
//! everywhere. A bird or a car that drives by is no roof.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use horizon_render3d::cover::Cover;

use crate::physics3d::{ALL_LAYERS, Physics3D};
use crate::scene::World;

/// Metres above the camera where rays begin, and how far they go.
const ABOVE: f32 = 500.0;
const LONG: f32 = 2_000.0;
/// Rays of a frame: while nearly nothing is known yet, and while the camera goes along.
const FIRST: usize = 1024;
const USUAL: usize = 96;
/// More cells than this wait only after a jump of the camera and at the start. Then those near by are asked about at once.
const MANY: usize = 24_000;

#[derive(Default)]
pub struct Roofs {
    cover: Cover,
    shared: Option<Arc<Cover>>,
    /// Of the ground that physics has, when it was last looked at.
    version: u64,
}

impl Roofs {
    /// `None` without physics, as in an editor.
    pub fn around(&mut self, world: &World, eye: Vec3) -> Option<Arc<Cover>> {
        let physics = world.resources.get::<Physics3D>()?;
        let before = self.cover.lowest(0);
        self.cover.follow(Vec2::new(eye.x, eye.z));
        let version = physics.ground_version();
        if version != self.version {
            match physics.ground_changes(self.version).filter(|_| self.version != 0) {
                Some(boxes) => boxes.for_each(|(low, high)| self.cover.changed(Vec2::new(low.x, low.z), Vec2::new(high.x, high.z))),
                None => self.cover.changed(Vec2::MIN, Vec2::MAX),
            }
            self.version = version;
        }
        let mut is_new = self.shared.is_none() || self.cover.lowest(0) != before;
        let rays = if self.cover.waiting() > MANY { FIRST } else { USUAL };
        for _ in 0..rays {
            let Some(cell) = self.cover.next_cell() else { break };
            let place = cell.place();
            let hit = physics.ground_below(Vec3::new(place.x, eye.y + ABOVE, place.y), LONG, ALL_LAYERS);
            is_new |= self.cover.tell(cell, hit.map(|hit| hit.point.y));
        }
        if is_new {
            self.shared = Some(Arc::new(self.cover.shared()));
        }
        self.shared.clone()
    }
}
