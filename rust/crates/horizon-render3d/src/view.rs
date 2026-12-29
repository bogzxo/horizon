//! From a [`View3D`] to the [`GpuView`] every shader reads (plan section 5.1).

use bytemuck::Zeroable;
use glam::{Mat4, Quat, Vec2, Vec3};
use horizon_nanite::gpu::{
    GpuView, GpuWind, VIEW_CANOPY_LIGHT, VIEW_COARSER_LEAVES, VIEW_FINE_AIR, VIEW_HZB_VALID, VIEW_NO_OCCLUSION, VIEW_ORTHO,
    VIEW_LANDSCAPE_SKY, VIEW_STREAMED_AIR, VIEW_TRAVEL_SHIFT,
};

use crate::{Camera, Projection3D, View3D};

/// How far an orthographic view reaches. A perspective one has no end.
pub const ORTHO_FAR: f32 = 10_000.0;

/// What a [`GpuView`] needs beyond the view itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewInputs {
    pub frame: u32,
    pub instance_count: u32,
    pub page_capacity: u32,
    /// Pixels that are rendered, after `render_scale`.
    pub size: [u32; 2],
    /// Of this frame and of the last one, in NDC.
    pub jitter: Vec2,
    pub previous_jitter: Vec2,
    pub hzb_valid: bool,
    pub sw_max_px: f32,
}

/// Pixels to render for a view, at least one each way.
pub fn render_size(view: &View3D) -> [u32; 2] {
    view.extent.map(|e| ((e as f32 * view.settings.render_scale).round() as u32).max(1))
}

/// The jitter of TAA goes through this many places inside a pixel and then starts again.
pub const JITTER_FRAMES: u32 = 8;

/// Only TAA makes a still image of the jitter, and what the views for debugging draw doesn't go through it.
pub fn is_jittered(view: &View3D) -> bool {
    view.settings.taa && view.debug.is_lit()
}

/// The size of the HZB's base level and its number of levels: half the screen, rounded up to a power of
/// two on each axis, so that pixel `p` is always in texel `p >> (mip + 1)`.
pub fn hzb_size([width, height]: [u32; 2]) -> ([u32; 2], u32) {
    let size = [width, height].map(|v| v.div_ceil(2).next_power_of_two());
    (size, size[0].max(size[1]).ilog2() + 1)
}

/// Eight points of the Halton sequence with bases 2 and 3, up to half a pixel each way, in NDC.
pub fn jitter(frame: u32, [width, height]: [u32; 2]) -> Vec2 {
    let radical = |mut i: u32, base: u32| {
        let (mut value, mut digit) = (0.0, 1.0);
        while i > 0 {
            digit /= base as f32;
            value += digit * (i % base) as f32;
            i /= base;
        }
        value
    };
    let point = frame % JITTER_FRAMES + 1;
    let pixel = Vec2::new(radical(point, 2), radical(point, 3)) - 0.5;
    pixel * 2.0 / Vec2::new(width as f32, height as f32)
}

/// Camera-relative world to clip: reverse-Z, with depth 1 at the near plane and 0 at the far end.
pub fn view_projection(camera: &Camera, aspect: f32, jitter: Vec2) -> Mat4 {
    let projection = match camera.projection {
        Projection3D::Perspective { fov } => {
            glam::camera::rh::proj::directx::perspective_infinite_reverse(fov.to_radians(), aspect, camera.near)
        }
        Projection3D::Orthographic { height } => {
            let half = Vec2::new(height * aspect, height) * 0.5;
            glam::camera::rh::proj::directx::orthographic(-half.x, half.x, -half.y, half.y, ORTHO_FAR, camera.near)
        }
    };
    Mat4::from_translation(jitter.extend(0.0)) * projection * Mat4::from_quat(camera.rotation.conjugate())
}

/// Left, right, bottom, top and near, pointing inward, camera-relative. The sides are one pixel wider than
/// the view, because the jitter moves the image by up to half of one.
pub fn planes(camera: &Camera, [width, height]: [u32; 2]) -> [[f32; 4]; 5] {
    let aspect = width as f32 / height as f32;
    let margin = Vec2::new(1.0 + 2.0 / width as f32, 1.0 + 2.0 / height as f32);
    let sides = |n: Vec3, w: f32| (n.normalize(), w / n.length());
    let local = match camera.projection {
        Projection3D::Perspective { fov } => {
            let half = Vec2::new(aspect, 1.0) * (fov.to_radians() * 0.5).tan() * margin;
            [
                sides(Vec3::new(1.0, 0.0, -half.x), 0.0),
                sides(Vec3::new(-1.0, 0.0, -half.x), 0.0),
                sides(Vec3::new(0.0, 1.0, -half.y), 0.0),
                sides(Vec3::new(0.0, -1.0, -half.y), 0.0),
            ]
        }
        Projection3D::Orthographic { height } => {
            let half = Vec2::new(aspect, 1.0) * height * 0.5 * margin;
            [(Vec3::X, half.x), (Vec3::NEG_X, half.x), (Vec3::Y, half.y), (Vec3::NEG_Y, half.y)]
        }
    };
    let turn = |(n, w): (Vec3, f32)| (camera.rotation * n).extend(w).into();
    let [left, right, bottom, top] = local;
    [left, right, bottom, top, (Vec3::NEG_Z, -camera.near)].map(turn)
}

/// Planes that have everything inside.
const NO_PLANES: [[f32; 4]; 5] = [[0.0, 0.0, 0.0, 1.0]; 5];

/// A view for culling to stay with, from the last one that was drawn. What an instance does in it is asked of the same picture
/// in both passes, so it was where it is.
///
/// A cluster that was small for the camera then may be as large as the screen for the one that looks at it now, which the
/// compute rasteriser can't draw. So only bricks go there, which nothing else can draw.
pub fn frozen(last: &GpuView) -> GpuView {
    let [x, y, ..] = last.jitter;
    GpuView {
        prev_view_proj: last.view_proj,
        prev_camera_pos: last.camera_pos,
        jitter: [x, y, x, y],
        flags: last.flags & ((1 << VIEW_TRAVEL_SHIFT) - 1) | VIEW_HZB_VALID,
        sw_max_px: only_bricks(last.sw_max_px),
        ..*last
    }
}

/// `GpuView::sw_max_px` with which the compute rasteriser gets bricks and nothing else.
pub fn only_bricks(sw_max_px: f32) -> f32 {
    sw_max_px.min(1.0e-6)
}

/// The view that culling goes by in a frame `now` while it is `frozen`: what it asks of the scene is of this frame.
pub fn frozen_now(frozen: &GpuView, now: &GpuView) -> GpuView {
    GpuView {
        planes: if now.planes == NO_PLANES { NO_PLANES } else { frozen.planes },
        flags: frozen.flags & !VIEW_NO_OCCLUSION | now.flags & VIEW_NO_OCCLUSION,
        detail: [frozen.detail[0], now.detail[1], now.detail[2], now.detail[3]],
        frame: now.frame,
        instance_count: now.instance_count,
        page_capacity: now.page_capacity,
        wind: now.wind,
        wind_before: now.wind_before,
        glow: now.glow,
        weather: horizon_nanite::gpu::GpuWeather { page_stamp: now.weather.page_stamp, ..frozen.weather },
        ..*frozen
    }
}

/// What the error of cubes counts beside that of triangles, see detail.wgsl. `error_px` is what a view allows, `most` how large cubes
/// may be in pixels and `least` how large they may always be, both 0 for no such wish. `most` goes first. The shaders
/// have a lower limit.
pub fn cubes_count(error_px: f32, most: f32, least: f32) -> f32 {
    let most = if most > 0.0 { most } else { f32::MAX };
    let finer = (error_px / most).max(1.0);
    let larger = if least > 0.0 { (error_px / least.min(most)).min(1.0) } else { 1.0 };
    finer * larger
}

/// Pixels a metre covers at a distance of one metre (perspective) or anywhere (orthographic), over the
/// error threshold.
pub fn lod_scale(camera: &Camera, height: u32, threshold_px: f32) -> f32 {
    let per_metre = match camera.projection {
        Projection3D::Perspective { fov } => 0.5 / (fov.to_radians() * 0.5).tan(),
        Projection3D::Orthographic { height } => 1.0 / height,
    };
    per_metre * height as f32 / threshold_px
}

pub fn gpu_view(view: &View3D, inputs: &ViewInputs) -> GpuView {
    let [width, height] = inputs.size.map(|v| v as f32);
    let aspect = width / height;
    let view_proj = view_projection(&view.camera, aspect, inputs.jitter);
    let previous = if view.cut { &view.camera } else { &view.previous };
    let (hzb_size, hzb_mips) = hzb_size(inputs.size);
    let mut flags = 0;
    if matches!(view.camera.projection, Projection3D::Orthographic { .. }) {
        flags |= VIEW_ORTHO;
    }
    if inputs.hzb_valid && !view.cut {
        flags |= VIEW_HZB_VALID;
    }
    if !view.settings.occlusion_culling {
        flags |= VIEW_NO_OCCLUSION;
    }
    if view.settings.coarser_leaves {
        flags |= VIEW_COARSER_LEAVES;
    }
    // The scene selects this after background pipeline creation has begun.
    // Resolve and lighting read the same value, even on the very first frame.
    if crate::trial::CANOPY_LIGHT.on() {
        flags |= VIEW_CANOPY_LIGHT;
    }
    if view.settings.vegetation.is_some() && view.settings.landscape_light != crate::LandscapeLight::Basic {
        flags |= VIEW_LANDSCAPE_SKY;
        if crate::trial::VALLEY_HAZE.on() {
            flags |= VIEW_STREAMED_AIR;
        }
        if view.settings.landscape_light == crate::LandscapeLight::Cinematic {
            flags |= VIEW_FINE_AIR;
        }
    }
    if view.settings.vegetation.is_some() && view.settings.occlusion_culling && flags & VIEW_ORTHO == 0 {
        if inputs.hzb_valid && !view.cut {
            if crate::trial::GROVE_FIRST.on() {
                flags |= horizon_nanite::gpu::VIEW_PLANT_HISTORY | horizon_nanite::gpu::VIEW_GROVE_FIRST;
            } else if crate::trial::PLANT_HISTORY.on() {
                flags |= horizon_nanite::gpu::VIEW_PLANT_HISTORY;
            }
        }
        if crate::trial::BRICK_EARLY.on() {
            flags |= horizon_nanite::gpu::VIEW_BRICK_DEPTH | horizon_nanite::gpu::VIEW_BRICK_EARLY;
        } else if crate::trial::BRICK_DEPTH.on() {
            flags |= horizon_nanite::gpu::VIEW_BRICK_DEPTH;
        }
    }
    if crate::trial::TIGHT_SWAY.on() && view.settings.vegetation.is_some() {
        flags |= horizon_nanite::gpu::VIEW_TIGHT_SWAY;
        if crate::trial::PARENT_SWAY.on() {
            flags |= horizon_nanite::gpu::VIEW_PARENT_SWAY;
        }
    }
    flags |= travel(view) << VIEW_TRAVEL_SHIFT;
    // Only the compute rasteriser can mix two levels.
    let fade = if inputs.sw_max_px > 0.0 { crate::trial::FADE.get() } else { 0.0 };
    GpuView {
        view_proj: view_proj.to_cols_array_2d(),
        inv_view_proj: view_proj.inverse().to_cols_array_2d(),
        prev_view_proj: view_projection(previous, aspect, inputs.previous_jitter).to_cols_array_2d(),
        camera_pos: view.camera.position.into(),
        near: view.camera.near,
        prev_camera_pos: previous.position.into(),
        lod_scale: lod_scale(&view.camera, inputs.size[1], view.settings.threshold_px),
        planes: if view.settings.view_culling { planes(&view.camera, inputs.size) } else { NO_PLANES },
        viewport: [width, height, 1.0 / width, 1.0 / height],
        jitter: [inputs.jitter.x, inputs.jitter.y, inputs.previous_jitter.x, inputs.previous_jitter.y],
        hzb_size,
        hzb_mips,
        flags,
        frame: inputs.frame,
        instance_count: inputs.instance_count,
        page_capacity: inputs.page_capacity,
        sw_max_px: inputs.sw_max_px,
        detail: [falloff(view.settings.lod_distance), 1.0 + fade, 0.0, 0.0],
        wind: GpuWind::zeroed(),
        wind_before: GpuWind::zeroed(),
        glow: [1.0, 0.0, 0.0, 0.0],
        weather: horizon_nanite::gpu::GpuWeather { page_stamp: inputs.frame, ..Default::default() },
        clouds: Default::default(),
    }
}

/// Frames times metres a frame that a camera is taken to go on as it went, see [`LOOK_AHEAD`](crate::trial::LOOK_AHEAD). A
/// camera that is suddenly somewhere else and doesn't say `cut` only looks this many metres ahead.
const MOST_TRAVEL: f32 = 30.0;

/// Quarters of a metre that the camera covers until a page that is asked for now is there.
fn travel(view: &View3D) -> u32 {
    let step = view.camera.position.distance(view.previous.position);
    if view.cut || !step.is_finite() || matches!(view.camera.projection, Projection3D::Orthographic { .. }) {
        return 0;
    }
    ((step * crate::trial::LOOK_AHEAD.get()).min(MOST_TRAVEL) * 4.0).ceil() as u32
}

/// `GpuView::detail` for a [`Settings3D::lod_distance`](crate::Settings3D::lod_distance).
pub(crate) fn falloff(distance: f32) -> f32 {
    if distance > 0.0 { 1.0 / distance.max(1e-3) } else { 0.0 }
}

/// The rows of an affine transform, as `GpuInstance::world` holds them, and its largest scale.
pub fn instance_rows(position: Vec3, rotation: Quat, scale: Vec3) -> ([[f32; 4]; 3], f32) {
    let m = Mat4::from_scale_rotation_translation(scale, rotation, position);
    ([0, 1, 2].map(|row| m.row(row).into()), scale.abs().max_element())
}

#[cfg(test)]
mod tests {
    use glam::Vec4;

    use super::*;

    fn cameras() -> [Camera; 2] {
        let rotation = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.4);
        let turned = Camera { position: Vec3::new(10.0, 2.0, -3.0), rotation, near: 0.1, ..Default::default() };
        [turned, Camera { projection: Projection3D::Orthographic { height: 8.0 }, ..turned }]
    }

    #[test]
    fn depth_is_one_at_the_near_plane_and_falls_with_distance() {
        for camera in cameras() {
            let m = view_projection(&camera, 1.5, Vec2::ZERO);
            let depth = |distance: f32| {
                let clip = m * (camera.rotation * Vec3::NEG_Z * distance).extend(1.0);
                clip.z / clip.w
            };
            assert!((depth(camera.near) - 1.0).abs() < 1e-5);
            assert!(depth(1.0) > depth(5.0) && depth(5.0) > depth(500.0) && depth(500.0) > 0.0);
        }
    }

    #[test]
    fn only_a_camera_that_moves_looks_ahead() {
        // Far from the middle of the world 0.1 m would be rounded.
        let camera = Camera { position: Vec3::ZERO, ..cameras()[0] };
        let looks = |by: f32, cut: bool| {
            let previous = Camera { position: camera.position - Vec3::X * by, ..camera };
            travel(&View3D { camera, previous, cut, ..Default::default() })
        };
        let ahead = crate::trial::LOOK_AHEAD.get();
        assert_eq!((looks(0.0, false), looks(0.1, true)), (0, 0));
        assert_eq!(looks(0.1, false), (0.1 * ahead * 4.0).ceil() as u32);
        assert_eq!(looks(500.0, false), 120);
    }

    #[test]
    fn planes_agree_with_the_projection() {
        let size = [1920, 1080];
        for camera in cameras() {
            let m = view_projection(&camera, 1920.0 / 1080.0, Vec2::ZERO);
            let planes = planes(&camera, size).map(Vec4::from);
            let mut inside = 0;
            for i in 0..4000 {
                let at = |k: i32, wide: f32| ((i * k % 997) as f32 / 997.0 - 0.5) * wide;
                let p = Vec3::new(at(7, 30.0), at(31, 30.0), at(173, 30.0));
                let clip = m * p.extend(1.0);
                let ndc = clip / clip.w;
                let ahead = (camera.rotation.conjugate() * p).z < -camera.near;
                let seen = |edge: f32| ahead && ndc.x.abs() < edge && ndc.y.abs() < edge;
                let kept = planes.iter().all(|n| n.dot(p.extend(1.0)) >= 0.0);
                assert!(kept || !seen(1.0), "a visible point is cut off");
                assert!(!kept || seen(1.01), "a hidden point is kept");
                inside += i32::from(kept);
            }
            assert!(inside > 100);
        }
    }

    #[test]
    fn jitter_moves_the_image_by_the_same_amount_at_every_distance() {
        for camera in cameras() {
            let jitter = Vec2::new(0.01, -0.02);
            let [still, moved] = [Vec2::ZERO, jitter].map(|j| view_projection(&camera, 1.0, j));
            for distance in [1.0, 50.0] {
                let p = (camera.rotation * Vec3::new(0.2, 0.1, -distance)).extend(1.0);
                let [a, b] = [still * p, moved * p].map(|c| Vec2::new(c.x, c.y) / c.w);
                assert!((b - a - jitter).length() < 1e-5);
            }
        }
    }

    #[test]
    fn hzb_covers_the_screen_at_every_level() {
        assert_eq!(hzb_size([2560, 1440]), ([2048, 1024], 12));
        assert_eq!(hzb_size([1, 1]), ([1, 1], 1));
        for size in [[1919, 1081], [3, 700], [1280, 720]] {
            let (base, mips) = hzb_size(size);
            for mip in 0..mips {
                for axis in 0..2 {
                    assert!((size[axis] - 1) >> (mip + 1) < (base[axis] >> mip).max(1));
                }
            }
        }
    }

    #[test]
    fn streamed_daylight_flags_follow_the_preset_and_the_world() {
        use crate::LandscapeLight::{Basic, Cinematic, Quality};
        let inputs = ViewInputs { size: [640, 480], ..Default::default() };
        let mut view = View3D { camera: cameras()[0], ..Default::default() };
        let quality = VIEW_STREAMED_AIR | VIEW_LANDSCAPE_SKY;
        let mask = quality | VIEW_FINE_AIR;
        for (tier, expected) in [(Basic, 0), (Quality, quality), (Cinematic, mask)] {
            view.settings.landscape_light = tier;
            view.settings.vegetation = None;
            assert_eq!(gpu_view(&view, &inputs).flags & mask, 0);
            view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
            assert_eq!(gpu_view(&view, &inputs).flags & mask, expected);
        }
    }

    #[test]
    fn a_cut_forgets_the_last_camera() {
        let [camera, _] = cameras();
        let view = View3D { camera, cut: true, ..Default::default() };
        let inputs = ViewInputs { size: [640, 480], hzb_valid: true, ..Default::default() };
        let gpu = gpu_view(&view, &inputs);
        assert_eq!((gpu.prev_view_proj, gpu.prev_camera_pos), (gpu.view_proj, gpu.camera_pos));
        assert_eq!(gpu.flags & VIEW_HZB_VALID, 0);
        let gpu = gpu_view(&View3D { cut: false, ..view }, &inputs);
        assert_eq!(gpu.flags & VIEW_HZB_VALID, VIEW_HZB_VALID);
    }

    #[test]
    fn instance_rows_transform_a_point() {
        let (position, rotation, scale) = (Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_z(0.5), Vec3::new(1.0, -4.0, 2.0));
        let (rows, largest) = instance_rows(position, rotation, scale);
        let p = Vec3::new(0.3, 0.6, -0.9);
        let world = rows.map(|row| Vec4::from(row).dot(p.extend(1.0)));
        assert!((Vec3::from(world) - (rotation * (scale * p) + position)).length() < 1e-5);
        assert_eq!(largest, 4.0);
    }

    #[test]
    fn cubes_count_by_the_size_they_may_have() {
        // The error, how large cubes may be and how large they may always be.
        for (error, most, least, counts) in
            [(0.5, 0.0, 0.0, 1.0), (0.5, 0.0, 1.0, 0.5), (2.0, 0.0, 1.0, 1.0), (2.0, 1.0, 0.0, 2.0), (0.5, 1.0, 2.0, 0.5), (4.0, 1.0, 2.0, 4.0)]
        {
            assert_eq!(cubes_count(error, most, least), counts, "{error} {most} {least}");
        }
    }
}
