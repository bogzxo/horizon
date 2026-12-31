//! Shape weights in the existing instance records, shared by camera and shadow drawing.

use super::{Affine3, Camera, GpuInstance, Projection3D, Vec3, ViewRequest3D, largest_scale};
use bytemuck::Zeroable;
use crate::render3d::nanite::mesh3d::rig::Rig;

const WEIGHTS_PER_RECORD: usize = 12;
const SHAPES_NOW: u32 = 1;
const SHAPES_BEFORE: u32 = 2;
const SHAPES_AT_REST: u32 = 4;
const FIRST_MOVEMENT_PX: f32 = 0.5;
const FULL_MOVEMENT_PX: f32 = 1.0;
const FIRST_SHADING_PX: f32 = 48.0;
const FULL_SHADING_PX: f32 = 96.0;

/// Only view properties that can change projected shape weights.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct ShapeView {
    position: Vec3,
    projection: Projection3D,
    near: f32,
    height: f32,
}

impl ShapeView {
    pub(super) fn of(request: &ViewRequest3D, own: Option<Camera>) -> Option<Self> {
        let camera = request.camera.or(own)?;
        let position = match camera.projection {
            Projection3D::Perspective { .. } => camera.position,
            Projection3D::Orthographic { .. } => Vec3::ZERO,
        };
        Some(Self {
            position, projection: camera.projection, near: camera.near,
            height: request.extent[1] as f32 * request.settings.render_scale,
        })
    }

    fn pixels_per_metre(self, center: Vec3, radius: f32) -> f32 {
        match self.projection {
            Projection3D::Perspective { fov } => {
                let distance = (self.position.distance(center) - radius).max(self.near);
                self.height * 0.5 / ((fov.to_radians() * 0.5).tan() * distance)
            }
            Projection3D::Orthographic { height: metres } => self.height / metres,
        }
    }
}

pub(super) fn records(count: u32) -> u32 {
    count.div_ceil(WEIGHTS_PER_RECORD as u32)
}

pub(super) fn rows(weights: &[f32]) -> impl Iterator<Item = [[f32; 4]; 3]> + '_ {
    weights.chunks(WEIGHTS_PER_RECORD).map(|weights| {
        let mut rows = [[0.0; 4]; 3];
        rows.as_flattened_mut()[..weights.len()].copy_from_slice(weights);
        rows
    })
}

/// Hidden pose heads reuse these three fields. The head, bones and weight records always have flags zero.
pub(super) fn set_head(head: &mut GpuInstance, first: u32, count: u32, now: bool, before: bool, rest: bool) {
    if count != 0 {
        head.mesh = count;
        head.pose = first;
        head.tint = u32::from(now) * SHAPES_NOW | u32::from(before) * SHAPES_BEFORE | u32::from(rest) * SHAPES_AT_REST;
    }
}

pub(super) fn was_active(head: GpuInstance, drawn: bool) -> bool {
    (head.tint & if drawn { SHAPES_NOW } else { SHAPES_BEFORE }) != 0
}

pub(super) fn weight_record(world: [[f32; 4]; 3]) -> GpuInstance {
    GpuInstance { world, ..GpuInstance::zeroed() }
}

/// Add each key's absolute displacement independently. A signed or greater-than-one weight is valid.
pub(super) fn reach(rig: &Rig, weights: &[f32], before: &[f32]) -> f32 {
    let sum: f64 = rig.morphs.iter().zip(weights).enumerate().map(|(at, (target, weight))| {
        let old = before.get(at).copied().unwrap_or(0.0);
        (f64::from(*weight) - f64::from(old)).abs() * f64::from(target.reach)
    }).sum();
    if sum > 0.0 { (sum as f32).next_up() } else { 0.0 }
}

/// Fade sub-pixel shapes into the usual LOD hierarchy, using the largest requested view of each key.
pub(super) fn fade(rig: &Rig, weights: &mut [f32], world: &Affine3, views: &[ViewRequest3D], own: Option<Camera>) {
    let views = || views.iter().filter_map(|view| ShapeView::of(view, own));
    if views().next().is_none() {
        return;
    }
    let scale = largest_scale(world);
    let measure = |[lo, hi]: [Vec3; 2], displacement: f32| {
        let center = world.transform_point3((lo + hi) * 0.5);
        let radius = ((hi - lo).length() * 0.5 + displacement) * scale;
        views().map(|view| view.pixels_per_metre(center, radius)).reduce(f32::max).unwrap_or(0.0)
    };
    let movement: f32 = rig.morphs.iter().zip(&*weights).filter(|(key, weight)| key.reach > 0.0 && **weight != 0.0).map(|(target, weight)| {
        let displacement = target.reach * weight.abs();
        target.room.map_or(FULL_MOVEMENT_PX, |room| displacement * scale * measure(room, displacement))
    }).sum();
    let moving = fade_between(movement, FIRST_MOVEMENT_PX, FULL_MOVEMENT_PX);
    for (target, weight) in rig.morphs.iter().zip(weights).filter(|(_, weight)| **weight != 0.0) {
        let Some([low, high]) = target.room else { continue };
        *weight *= if target.reach > 0.0 {
            moving
        } else if low != high {
            let pixels = (high - low).length() * scale * measure([low, high], 0.0);
            fade_between(pixels, FIRST_SHADING_PX, FULL_SHADING_PX)
        } else {
            1.0
        };
    }
}

fn fade_between(pixels: f32, first: f32, full: f32) -> f32 {
    let t = ((pixels - first) / (full - first)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render3d::nanite::mesh3d::morph::Binding;

    #[test]
    fn the_shaders_read_the_same_bits() {
        for (name, bit) in [("SHAPES_NOW", SHAPES_NOW), ("SHAPES_BEFORE", SHAPES_BEFORE), ("SHAPES_AT_REST", SHAPES_AT_REST)] {
            let line = format!("const {name} = {bit}u;");
            assert!(crate::render3d::shaders::COMMON.contains(&line), "common.wgsl has no `{line}`");
        }
    }

    #[test]
    fn shape_records_use_only_the_three_free_fields() {
        let old = GpuInstance { entity: 5, material_base: 4, max_scale: 0.2, user: 21, ..GpuInstance::zeroed() };
        let mut head = old;
        set_head(&mut head, 37, 13, false, true, false);
        assert_eq!(head, GpuInstance { mesh: 13, pose: 37, tint: SHAPES_BEFORE, ..old });
        assert_eq!(records(head.mesh), 2);
        assert!(!was_active(head, true));
        assert!(was_active(head, false));
        let pairs: Vec<_> = rows(&[2.0; 13]).map(weight_record).collect();
        assert_eq!(pairs[0].flags | pairs[1].flags | head.flags, 0);
        assert_eq!(pairs[1].world, [[2.0, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4]]);
    }

    #[test]
    fn displacement_bounds_add_overlapping_signed_keys() {
        let binding = |name: &str, reach| Binding {
            node: 0, source: name.into(), name: name.into(), weight: 0.0, reach, room: None,
        };
        let rig = Rig { morphs: vec![binding("first", 0.25), binding("second", 0.5)], ..Rig::default() };
        let summed = reach(&rig, &[2.0, -1.5], &[]);
        assert_eq!(summed, 1.25f32.next_up());
        assert_eq!(reach(&rig, &[2.0, -1.5], &[1.0, -1.0]), 0.5f32.next_up());
        assert_eq!(reach(&rig, &[2.0, -1.5], &[2.0, -1.5]), 0.0);
    }

    #[test]
    fn distant_keys_use_the_base_shape_and_the_closest_view_wins() {
        let shape = Binding {
            node: 0, source: "first".into(), name: "first".into(), weight: 0.0, reach: 0.001,
            room: Some([Vec3::ZERO, Vec3::Y * 0.2]),
        };
        let rig = Rig { morphs: vec![shape], ..Rig::default() };
        let view = |metres| ViewRequest3D {
            extent: [800, 720],
            camera: Some(Camera { projection: Projection3D::Orthographic { height: metres }, ..Default::default() }),
            ..ViewRequest3D::default()
        };
        let far = view(4.0);
        let middle = view(1.92);
        let near = view(1.0);
        let draw = |views: &[ViewRequest3D]| {
            let mut weights = [-2.0];
            fade(&rig, &mut weights, &Affine3::IDENTITY, views, None);
            weights[0]
        };
        assert_eq!(draw(&[far.clone()]), 0.0);
        assert!((-1.01..-0.99).contains(&draw(&[middle])));
        assert_eq!(draw(&[far, near]), -2.0);
    }
}
