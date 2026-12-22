//! Which local lights have shadow views, and what these look at: one for a narrow spot, six for everything else.
//! A light keeps its views while it stays the same, so what was drawn for it stays right.

use std::f32::consts::FRAC_PI_2;

use glam::{Mat4, Vec3, Vec4};
use horizon_nanite::gpu::GpuLight;

use super::clip::PAGE_TEXELS;
use crate::resources::MAX_LIGHTS;

/// Views for all lights together.
pub const LOCAL_VIEWS: usize = 256;
/// Lights that can have shadows at a time.
pub const SHADOW_LIGHTS: usize = 256;
/// Pages a side of the finest resolution.
const MOST_PAGES: u32 = 8;
const LIGHT_SPOT: u32 = 1;
/// A spot wider than this from its axis, in radians, is drawn as a cube. One view would stretch too much.
const WIDEST_SPOT: f32 = 80.0 / 180.0 * std::f32::consts::PI;
/// Texels a drawn cluster may be off.
const LOD_TEXELS: f32 = 1.0;

/// What a light's views depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shape {
    position: Vec3,
    range: f32,
    /// Zero for a light that shines everywhere.
    direction: Vec3,
    /// The tangent of half the angle a view covers.
    reach: f32,
    near: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    /// The place of the first view, and their number. 0 for a light without.
    pub first: u32,
    pub count: u32,
    /// Pages a side.
    pub side: u32,
    shape: Shape,
}

/// One view, for the shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalView {
    /// Relative to the light.
    pub view_proj: Mat4,
    pub position: Vec3,
    pub range: f32,
    pub near: f32,
    pub side: u32,
    /// Metres at a distance of one metre along the axis.
    pub texel: f32,
    pub lod_scale: f32,
}

pub struct LocalViews {
    held: Vec<Held>,
    /// The light each view belongs to, plus 1.
    owner: [u32; LOCAL_VIEWS],
    /// How large each light looks, and its number.
    order: Vec<(f32, u32)>,
}

/// Forward, right and up of the faces +X, -X, +Y, -Y, +Z, -Z.
const FACES: [[Vec3; 3]; 6] = [
    [Vec3::X, Vec3::Z, Vec3::Y],
    [Vec3::NEG_X, Vec3::NEG_Z, Vec3::Y],
    [Vec3::Y, Vec3::X, Vec3::Z],
    [Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z],
    [Vec3::Z, Vec3::NEG_X, Vec3::Y],
    [Vec3::NEG_Z, Vec3::X, Vec3::Y],
];

fn shape_of(light: &GpuLight) -> Option<Shape> {
    let (position, direction) = (Vec3::from(light.position), Vec3::from(light.direction));
    if light.shadow == 0 || light.range.is_nan() || light.range <= 0.0 || !position.is_finite() {
        return None;
    }
    let near = light.source_radius.max(0.02).min(light.range * 0.5);
    let around = Shape { position, range: light.range, direction: Vec3::ZERO, reach: 1.0, near };
    let half = light.cos_outer.clamp(-1.0, 1.0).acos();
    if light.kind != LIGHT_SPOT || half > WIDEST_SPOT || direction.length_squared() < 1e-6 {
        return Some(around);
    }
    // A little wider than the cone, for the filter.
    Some(Shape { direction: direction.normalize(), reach: (half * 1.05 + 0.01).min(FRAC_PI_2 * 0.92).tan(), ..around })
}

impl LocalViews {
    pub fn new() -> Self {
        Self { held: vec![Held::default(); MAX_LIGHTS as usize], owner: [0; LOCAL_VIEWS], order: Vec::with_capacity(MAX_LIGHTS as usize) }
    }

    pub fn held(&self) -> &[Held] {
        &self.held
    }

    fn give_back(&mut self, light: usize) {
        let held = std::mem::take(&mut self.held[light]);
        self.owner[held.first as usize..][..held.count as usize].fill(0);
    }

    /// Cubes fill the views from the front in steps of six, and spots from the end.
    fn room(&self, count: usize) -> Option<usize> {
        let free = |first: &usize| self.owner[*first..first + count].iter().all(|o| *o == 0);
        if count == 1 { (0..LOCAL_VIEWS).rev().find(free) } else { (0..=LOCAL_VIEWS - count).step_by(count).find(free) }
    }

    /// Takes in the lights of a frame. `pixel` gives the size of a pixel at a point in the view that is nearest
    /// to it, in metres. `changed` is called for every view that has to be drawn again.
    pub fn update(&mut self, lights: &[GpuLight], pixel: impl Fn(Vec3, f32) -> f32, mut changed: impl FnMut(usize)) {
        self.order.clear();
        for number in 0..self.held.len() {
            let shape = lights.get(number).and_then(shape_of);
            let held = self.held[number];
            let Some(shape) = shape else {
                self.give_back(number);
                continue;
            };
            let count = if shape.direction == Vec3::ZERO { 6 } else { 1 };
            if held.count != 0 && held.count != count {
                self.give_back(number);
            }
            // Pages a side for texels as large as a pixel, halfway out.
            let pixel = pixel(shape.position, shape.range).max(1e-6);
            let wanted = shape.reach * shape.range / (pixel * PAGE_TEXELS as f32);
            let mut side = held.side;
            if held.count != count || wanted > side as f32 * 1.2 || wanted < side as f32 * 0.4 {
                side = (wanted.min(MOST_PAGES as f32).ceil() as u32).next_power_of_two().clamp(2, MOST_PAGES);
            }
            let held = &mut self.held[number];
            if held.count == count && (held.shape != shape || held.side != side) {
                (held.first..held.first + count).for_each(|view| changed(view as usize));
            }
            (held.shape, held.side) = (shape, side);
            // Those that have views keep them against lights that are only a little larger.
            self.order.push((shape.range / pixel * if held.count != 0 { 1.5 } else { 1.0 }, number as u32));
        }

        self.order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for at in 0..self.order.len().min(SHADOW_LIGHTS) {
            let light = self.order[at].1 as usize;
            if self.held[light].count != 0 {
                continue;
            }
            let count = if self.held[light].shape.direction == Vec3::ZERO { 6 } else { 1 };
            let mut room = self.room(count);
            if room.is_none() {
                // The least important light whose views are enough makes room, if there is one.
                let less = self.order[at + 1..].iter().rev().map(|(_, light)| *light as usize);
                if let Some(less) = less.into_iter().find(|l| self.held[*l].count as usize >= count) {
                    self.give_back(less);
                    room = self.room(count);
                }
            }
            let Some(first) = room else { continue };
            self.owner[first..first + count].fill(light as u32 + 1);
            (self.held[light].first, self.held[light].count) = (first as u32, count as u32);
            (first..first + count).for_each(&mut changed);
        }
        // More lights than the marking pass has places for.
        for at in SHADOW_LIGHTS..self.order.len() {
            self.give_back(self.order[at].1 as usize);
        }
    }

    pub fn view(&self, held: &Held, face: u32) -> LocalView {
        let Shape { position, range, direction, reach, near } = held.shape;
        let [forward, right, up] = if direction == Vec3::ZERO {
            FACES[face as usize]
        } else {
            let right = direction.any_orthonormal_vector();
            [direction, right, right.cross(direction)]
        };
        let row = |v: Vec3| (v / reach).extend(0.0);
        let rows = Mat4::from_cols(row(right), row(up), Vec4::W * near, forward.extend(0.0));
        let texels = (held.side * PAGE_TEXELS) as f32;
        LocalView {
            view_proj: rows.transpose(),
            position,
            range,
            near,
            side: held.side,
            texel: 2.0 * reach / texels,
            lod_scale: 0.5 * texels / (reach * LOD_TEXELS),
        }
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    fn omni(position: Vec3, range: f32) -> GpuLight {
        GpuLight { position: position.into(), range, shadow: 1, ..Zeroable::zeroed() }
    }
    fn spot(position: Vec3, direction: Vec3, degrees: f32) -> GpuLight {
        let cos_outer = degrees.to_radians().cos();
        GpuLight { kind: LIGHT_SPOT, direction: direction.into(), cos_outer, ..omni(position, 10.0) }
    }
    fn changed(views: &mut LocalViews, lights: &[GpuLight], pixel: f32) -> Vec<usize> {
        let mut out = vec![];
        views.update(lights, |_, _| pixel, |view| out.push(view));
        out.sort_unstable();
        out
    }

    #[test]
    fn a_light_that_stays_the_same_keeps_its_views() {
        let mut views = LocalViews::new();
        let mut lights = vec![omni(Vec3::ZERO, 5.0), spot(Vec3::Y, Vec3::NEG_Y, 30.0), spot(Vec3::X, Vec3::NEG_Y, 85.0)];
        assert_eq!(changed(&mut views, &lights, 0.01).len(), 13);
        let before = views.held().to_vec();
        assert_eq!(before.iter().map(|h| h.count).collect::<Vec<_>>()[..4], [6, 1, 6, 0]);
        for step in 0..50 {
            // The camera comes a little nearer and goes again.
            assert_eq!(changed(&mut views, &lights, 0.01 + (step % 5) as f32 * 0.0003), [0usize; 0]);
        }
        assert_eq!(views.held(), before);
        lights[1].position[0] += 0.1;
        assert_eq!(changed(&mut views, &lights, 0.01), [before[1].first as usize]);
        lights[0].shadow = 0;
        assert_eq!(changed(&mut views, &lights, 0.01), [0usize; 0]);
        assert_eq!(views.held()[0], Held::default());
    }

    /// Every direction is seen by one face, the way `cube_face` in `shadow.wgsl` picks it, and fronts stay fronts.
    #[test]
    fn six_faces_see_every_direction() {
        let mut views = LocalViews::new();
        changed(&mut views, &[omni(Vec3::ZERO, 5.0), spot(Vec3::ZERO, Vec3::new(0.3, -1.0, 0.2), 30.0)], 0.01);
        let face = |d: Vec3| {
            let a = d.abs();
            let axis = if a.x >= a.y && a.x >= a.z { 0 } else if a.y >= a.z { 1 } else { 2 };
            axis * 2 + usize::from(d[axis] < 0.0)
        };
        for i in 0..2000 {
            let at = |k: i32| ((i * k % 1009) as f32 / 1009.0 - 0.5) * 4.0;
            let point = Vec3::new(at(7), at(31), at(173));
            if point.length() < 0.1 {
                continue;
            }
            let clip = views.view(&views.held()[0], face(point) as u32).view_proj * point.extend(1.0);
            assert!(clip.w > 0.0 && clip.x.abs() <= clip.w * 1.0001 && clip.y.abs() <= clip.w * 1.0001, "{point}");
        }
        for (light, face) in (0..6).map(|f| (0, f)).chain([(1, 0)]) {
            let m = views.view(&views.held()[light], face).view_proj;
            let forward = m.row(3).truncate();
            let side = forward.any_orthonormal_vector();
            // Its front looks back at the light.
            let corners = [Vec3::ZERO, side, (-forward).cross(side)].map(|p| m * (forward + p * 0.2).extend(1.0));
            let [a, b, c] = corners.map(|c| c.truncate().truncate() / c.w);
            assert!((b - a).perp_dot(c - a) > 0.0, "light {light}, face {face}");
        }
    }

    #[test]
    fn the_largest_lights_get_the_views() {
        let mut views = LocalViews::new();
        let mut lights: Vec<_> = (0..60).map(|i| omni(Vec3::X * i as f32, 1.0 + i as f32)).collect();
        changed(&mut views, &lights, 0.01);
        let have = |views: &LocalViews| (0..70).filter(|i| views.held()[*i].count != 0).collect::<Vec<_>>();
        assert_eq!(have(&views), (18..60).collect::<Vec<_>>());
        // One that is a little larger than the smallest has to wait, and one that is far larger does not.
        lights.push(omni(Vec3::ZERO, 20.0));
        assert_eq!(changed(&mut views, &lights, 0.01), [0usize; 0]);
        lights[60].range = 100.0;
        assert_eq!(changed(&mut views, &lights, 0.01).len(), 6);
        assert_eq!(have(&views), (19..61).collect::<Vec<_>>());
        // The four views left over are for spots.
        lights.extend((0..4).map(|_| spot(Vec3::ZERO, Vec3::X, 20.0)));
        assert_eq!(changed(&mut views, &lights, 0.01), [252, 253, 254, 255]);
    }
}
