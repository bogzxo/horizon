//! What is under a roof, for the rain in the picture. Rays through the colliders of the scene fall from high above onto the cells of
//! a [`Cover`], a few in each frame. So it needs no more than what physics knows anyway, and a scene without colliders is wet
//! everywhere. A bird or a car that drives by is no roof. Physics has no colliders for water, so its surface at rest is asked for by
//! itself, and the bed of a lake stays as dry in the rain as a floor.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use horizon_render3d::cover::Cover;

use crate::nature::{Basin, Waters};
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
/// Metres by which a water moves, grows or rises before its cells are asked about again.
const MOVED: f32 = 0.05;

#[derive(Default)]
pub struct Roofs {
    cover: Cover,
    shared: Option<Arc<Cover>>,
    /// Of the ground that physics has, when it was last looked at.
    version: u64,
    /// The waters that the cells were last asked about with.
    basins: Vec<Basin>,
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
        let basins = world.resources.get::<Waters>().map_or(&[][..], Waters::basins);
        self.see_waters(basins);
        let mut is_new = self.shared.is_none() || self.cover.lowest(0) != before;
        let rays = if self.cover.waiting() > MANY { FIRST } else { USUAL };
        for _ in 0..rays {
            let Some(cell) = self.cover.next_cell() else { break };
            let place = cell.place();
            let hit = physics.ground_below(Vec3::new(place.x, eye.y + ABOVE, place.y), LONG, ALL_LAYERS);
            let surface = basins.iter().filter_map(|basin| basin.over(Vec3::new(place.x, basin.middle.y, place.y))).reduce(f32::max);
            is_new |= self.cover.tell(cell, hit.map(|hit| hit.point.y)) | self.cover.tell_water(cell, surface);
        }
        if is_new {
            self.shared = Some(Arc::new(self.cover.shared()));
        }
        self.shared.clone()
    }

    /// Asks again about the cells of every water that came, went, moved or rose.
    fn see_waters(&mut self, now: &[Basin]) {
        if now.len() == self.basins.len() && now.iter().zip(&self.basins).all(|(now, before)| is_still(now, before)) {
            return;
        }
        let mut kept = Vec::with_capacity(now.len());
        for basin in now {
            // One that moves slowly is measured from where it was asked about, or it would never have gone far enough.
            match self.basins.iter().position(|before| is_still(basin, before)) {
                Some(at) => kept.push(self.basins.swap_remove(at)),
                None => {
                    self.ask_around(basin);
                    kept.push(basin.clone());
                }
            }
        }
        // What is left isn't there any more, or it lies elsewhere now.
        for gone in std::mem::replace(&mut self.basins, kept) {
            self.ask_around(&gone);
        }
    }

    fn ask_around(&mut self, basin: &Basin) {
        let (half, along) = (Vec2::new(basin.size.x, basin.size.z) * 0.5, basin.along.abs());
        let reach = Vec2::new(along.dot(half), along.dot(half.perp().abs()));
        let middle = Vec2::new(basin.middle.x, basin.middle.z);
        self.cover.changed(middle - reach, middle + reach);
    }
}

/// Whether a water lies where it lay, as far as the rain is concerned.
fn is_still(now: &Basin, before: &Basin) -> bool {
    let course = |basin: &Basin| basin.river.as_ref().map(|river| river.course.clone());
    now.entity == before.entity
        && now.shape == before.shape
        && now.middle.abs_diff_eq(before.middle, MOVED)
        && now.size.abs_diff_eq(before.size, MOVED)
        && (now.along - before.along).length() * now.size.max_element() < MOVED
        && course(now) == course(before)
}
