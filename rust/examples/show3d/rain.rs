//! `wet=0.8`: the same views after rain, with how wet the ground is, from 0 to 1. Behind a comma how full puddles are, and behind
//! another one how hard it rains. The drops in the air aren't drawn here, only the rings that they leave on puddles.
//!
//! A game asks its physics what lies above each place, and here there is none. So the scene is drawn once from high above, and the
//! depth of each pixel is the height of the highest thing there. Plants and what surrounds the scene are no roofs.

use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};
use horizon::render3d::cover::{CELLS, Cover};
use horizon::render3d::nanite::gpu::{GpuInstance, INSTANCE_NO_SHADOW, INSTANCE_SWAYS, INSTANCE_VISIBLE};
use horizon::render3d::view::view_projection;
use horizon::render3d::{Camera, Projection3D, Settings3D, View3D, Weather3D};

use crate::Outcome;
use crate::stage::Stage;

/// Pixels of the picture from above each way. Each is a cell of the finer level of [`Cover`].
const SIDE: u32 = 1024;
/// Metres above the highest thing.
const ABOVE: f32 = 5.0;

pub struct Rain {
    /// How wet it is, how full puddles are, and how hard it rains.
    wet: [f32; 3],
    /// Pictures so far, 60 a second.
    pictures: u32,
    /// The corner of the picture from above, along X and Z.
    low: Vec2,
    heights: Vec<Option<f32>>,
    cover: Cover,
    shared: Arc<Cover>,
}

impl Rain {
    /// Around `middle`, which should be where the cameras are.
    pub fn new(stage: &mut Stage, wet: [f32; 3], middle: Vec2) -> Outcome<Self> {
        let is_roof = |instance: &GpuInstance| instance.flags & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW | INSTANCE_SWAYS) == INSTANCE_VISIBLE;
        let metres = SIDE as f32 * CELLS[0];
        // Pixels lie on cells if this is a whole number.
        let middle = middle.round();
        let near = |place: Vec3, radius: f32| (Vec2::new(place.x, place.z) - middle).abs().max_element() < metres * 0.5 + radius;
        let tops = stage.world.instances.iter().filter(|instance| is_roof(instance)).filter_map(|instance| {
            let (inside, radius) = stage.bounds_of(instance.mesh);
            let [x, y, z] = instance.world.map(|row| Vec3::new(row[0], row[1], row[2]).dot(inside) + row[3]);
            let radius = radius * instance.max_scale;
            near(Vec3::new(x, y, z), radius).then_some(y + radius)
        });
        let top = tops.reduce(f32::max).ok_or("nothing is there that rain could fall on")? + ABOVE;
        let camera = Camera {
            position: Vec3::new(middle.x, top, middle.y),
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            projection: Projection3D::Orthographic { height: metres },
            ..Default::default()
        };
        let settings = Settings3D { threshold_px: 0.1, taa: false, bloom: false, gtao: false, reflections: false, ..Default::default() };
        let view = View3D { extent: [SIDE; 2], camera, previous: camera, cut: true, settings, ..Default::default() };
        let depth = stage.depth_of(view, is_roof)?;
        let back = view_projection(&camera, 1.0, Vec2::ZERO).inverse();
        let heights = depth.iter().map(|z| (*z > 0.0).then(|| top + back.project_point3(Vec3::new(0.0, 0.0, *z)).y)).collect();
        Ok(Self { wet, pictures: 0, low: middle - metres * 0.5, heights, cover: Cover::default(), shared: Arc::default() })
    }

    /// The weather around a camera. A game takes some frames until it knows what comes in at the edge, and this knows all of it.
    pub fn around(&mut self, eye: Vec3) -> Weather3D {
        self.cover.follow(Vec2::new(eye.x, eye.z));
        let mut is_new = false;
        while let Some(cell) = self.cover.next_cell() {
            let at = ((cell.place() - self.low) / CELLS[0]).floor();
            let is_there = at.cmpge(Vec2::ZERO).all() && at.cmplt(Vec2::splat(SIDE as f32)).all();
            let height = is_there.then(|| self.heights[at.y as usize * SIDE as usize + at.x as usize]).flatten();
            self.cover.tell(cell, height);
            is_new = true;
        }
        if is_new {
            self.shared = Arc::new(self.cover.clone());
        }
        self.pictures += 1;
        let [wetness, puddles, rain] = self.wet;
        Weather3D { rain, wetness, puddles, seconds: f64::from(self.pictures) / 60.0, cover: Some(self.shared.clone()), ..Default::default() }
    }
}
