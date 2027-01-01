//! A second, read-only look at the pointing device. The renderer never takes
//! events out of the simulation's queue and never writes the corrected pose
//! to camera history or picking.
use super::{RealFrame, WarpMode};
use crate::{
    GameEngine,
    graphics::{GpuLayer, GraphicsDevice},
    render3d::{Camera, Projection3D, View3D, view::view_projection},
};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use horizon_gpu::{CameraPose, Device};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Match the sensitivity of the game's pointer-locked yaw and pitch.
/// Insert as an engine resource for games with different controls.
/// Use negative pitch sensitivity for an inverted Y axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LateLook {
    pub degrees_per_count: Vec2,
    pub pitch_limit_degrees: f32,
    /// Limit the new field bordering the rendered image.
    pub maximum_degrees: f32,
}
impl Default for LateLook {
    fn default() -> Self {
        Self { degrees_per_count: Vec2::splat(0.12), pitch_limit_degrees: 85., maximum_degrees: 1.25 }
    }
}

/// The window is the only producer. Both axes are published in one store.
/// Retain a snapshot at the corresponding queue position, so even motion
/// already queued before simulation, but not yet consumed, is included.
#[derive(Clone, Debug, Default)]
pub(crate) struct Motion {
    newest: Arc<AtomicU64>,
    at: u64,
}

impl Motion {
    const SCALE: f32 = 256.;

    pub(crate) fn add(&mut self, x: f64, y: f64) -> u64 {
        let encode = |old: u32, v: f64| old.wrapping_add((v * Self::SCALE as f64).round() as i32 as u32);
        let x = encode(self.at as u32, x);
        let y = encode((self.at >> 32) as u32, y);
        self.at = u64::from(x) | (u64::from(y) << 32);
        self.newest.store(self.at, Ordering::Release);
        self.at
    }

    pub(crate) fn consumed(&mut self, at: u64) {
        self.at = at;
    }

    fn delta(&self) -> Vec2 {
        let at = self.newest.load(Ordering::Acquire);
        let difference = |a: u64, b: u64| (a as u32).wrapping_sub(b as u32) as i32 as f32 / Self::SCALE;
        Vec2::new(difference(at, self.at), difference(at >> 32, self.at >> 32))
    }
}

#[derive(Debug, Clone)]
enum Source {
    /// Logical position when right-drag navigation last moved the view.
    Pointer(Vec2),
    Relative(Motion),
    /// Useful with single-threaded event loops, with a shorter horizon.
    Estimate,
    Reflex,
}

/// Presentation input for a single camera, attached by the host or editor.
/// Retain the matched layer identity across editor pane and surface changes.
#[derive(Debug, Clone)]
pub struct LateView {
    pub(crate) mode: WarpMode,
    pub(crate) layer: GpuLayer,
    look: LateLook,
    source: Source,
    camera: Camera,
    previous: Camera,
    projection: Mat4,
    id: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Correction {
    pub matrix: Mat3,
    pub angle: f32,
    pub rendered: CameraPose,
    pub target: CameraPose,
}

fn pose(camera: &Camera, projection: Mat4) -> CameraPose {
    let rotation = camera.rotation.conjugate();
    CameraPose {
        world_to_view: Mat4::from_rotation_translation(rotation, rotation * -camera.position).to_cols_array_2d(),
        view_to_clip: projection.to_cols_array_2d(),
    }
}

fn rotation(pose: &CameraPose) -> Option<Quat> {
    let view = Mat4::from_cols_array_2d(&pose.world_to_view);
    let orientation = Mat3::from_mat4(view);
    if !orientation.is_finite() || (orientation.determinant() - 1.).abs() > 0.002 {
        return None;
    }
    let q = Quat::from_mat3(&orientation).conjugate();
    q.is_finite().then(|| q.normalize())
}

/// The perspective projection maps a direction, so translation must never
/// enter this matrix. The final perspective division is done by rasterization.
fn mapping(projection: Mat4, rotation: Quat) -> Mat3 {
    let m = projection * Mat4::from_quat(rotation) * projection.inverse();
    let at = |p: Vec4| {
        let s = m * p;
        Vec3::new((s.x + s.w) * 0.5, (s.w - s.y) * 0.5, s.w)
    };
    Mat3::from_cols(at(2. * Vec4::X), at(-2. * Vec4::Y), at(Vec4::new(-1., 1., 1., 1.)))
}

impl LateView {
    fn new(view: &View3D, mode: WarpMode, source: Source, look: LateLook, id: u32) -> Option<Self> {
        if mode == WarpMode::Off
            || view.covered
            || !view.debug.is_lit()
            || view.extent.contains(&0)
            || !matches!(view.camera.projection, Projection3D::Perspective { .. })
            || !view.camera.rotation.is_normalized()
            || !view.camera.position.is_finite()
        {
            return None;
        }
        let aspect = view.extent[0] as f32 / view.extent[1] as f32;
        let projection = view_projection(&view.camera, aspect, Vec2::ZERO) * Mat4::from_quat(view.camera.rotation);
        let previous =
            if view.cut || view.camera.projection != view.previous.projection { view.camera } else { view.previous };
        Some(Self { mode, source, layer: view.layer, look, id, camera: view.camera, previous, projection })
    }

    /// A cursor-driven viewport can use the actual pointer location directly,
    /// without sampling raw input or modifying the simulation's event queue.
    pub fn viewport(view: &View3D, pointer: Vec2, look: LateLook) -> Option<Self> {
        if !pointer.is_finite() || view.cut {
            return None;
        }
        Self::new(view, WarpMode::Horizon, Source::Pointer(pointer), look, 0)
    }

    pub(crate) fn game(engine: &GameEngine, frame: RealFrame) -> Option<Self> {
        let [view] = engine.frame().world3d.as_ref()?.views.as_slice() else { return None };
        let mode = frame.settings.warp;
        if engine.frame().loads
            || view.extent
                != (engine.frame().viewport.size() * engine.frame().scale_factor).round().as_uvec2().to_array()
            || (frame.settings.generation_requested() && frame.generation_supported)
        {
            return None;
        }
        let source = match mode {
            WarpMode::Off => return None,
            WarpMode::ReflexPrediction => Source::Reflex,
            _ => engine.resources.get::<Motion>().cloned().map_or(Source::Estimate, Source::Relative),
        };
        let mut look = engine.resources.get::<LateLook>().copied().unwrap_or_default();
        if frame.settings.warp_limit_mdeg != 0 {
            look.maximum_degrees = frame.settings.warp_limit_mdeg.min(2000) as f32 * 0.001;
        }
        let late = Self::new(view, mode, source, look, frame.id)?;
        if matches!(mode, WarpMode::ReflexPrediction | WarpMode::Reflex2) {
            let device = &engine.resources.get::<GraphicsDevice>()?.device;
            if !frame.reflex || (mode == WarpMode::Reflex2 && device.video_support().frame_warp.is_err()) {
                return None;
            }
            device
                .set_reflex_camera(
                    frame.id,
                    0,
                    &pose(&late.camera, late.projection),
                    &pose(&late.previous, late.projection),
                )
                .ok()?;
        }
        (!view.cut && view.camera.projection == view.previous.projection).then_some(late)
    }

    pub(crate) fn is_pointer(&self) -> bool {
        matches!(self.source, Source::Pointer(_))
    }

    /// Apply a newly sampled logical window position after submitting a
    /// viewport and before drawing its layer. The original camera, simulation
    /// input and HUD are untouched. Returns the correction in degrees.
    pub fn project_pointer(
        &self,
        scenes: &mut crate::scene3d::SceneRenderer3D,
        pointer: Vec2,
    ) -> Result<f32, &'static str> {
        let layers = scenes.presentation_layers();
        layers.clear_reprojection();
        let correction = self.pointer_correction(pointer)?;
        if !layers.reproject(self.layer, correction.matrix) {
            return Err("Unstable view projection");
        }
        Ok(correction.angle.to_degrees())
    }

    fn pointer_correction(&self, pointer: Vec2) -> Result<Correction, &'static str> {
        let Source::Pointer(base) = &self.source else {
            return Err("Expected a viewport camera");
        };
        self.correct(self.turn(pointer - *base)?)
    }

    pub(crate) fn sample(&self, device: &Device, pointer: Option<Vec2>) -> Result<Correction, &'static str> {
        let target = match &self.source {
            Source::Pointer(_) => return self.pointer_correction(pointer.ok_or("Waiting for pointer input")?),
            Source::Relative(input) => self.turn(input.delta())?,
            Source::Estimate => {
                if self.mode == WarpMode::Reflex2 {
                    return Err("Frame Warp requires a separate input thread");
                }
                let earlier = self.previous.rotation;
                let current = self.camera.rotation;
                if !earlier.is_normalized() || earlier.dot(current).abs() < 0.997 {
                    return Err("Camera discontinuity");
                }
                current * Quat::IDENTITY.slerp(earlier.conjugate() * current, 0.33)
            }
            Source::Reflex => {
                let next = device
                    .predicted_camera(self.id, 0)
                    .ok()
                    .flatten()
                    .and_then(|pose| rotation(&pose))
                    .ok_or("Waiting for a camera prediction")?;
                let forward = (self.camera.rotation * Vec3::NEG_Z) - (self.previous.rotation * Vec3::NEG_Z);
                let movement = next * Vec3::NEG_Z - self.camera.rotation * Vec3::NEG_Z;
                if forward.dot(movement) <= 0. {
                    return Err("No consistent camera movement");
                }
                next
            }
        };
        self.correct(target)
    }

    fn turn(&self, counts: Vec2) -> Result<Quat, &'static str> {
        if !counts.is_finite() || !self.look.degrees_per_count.is_finite() || !self.look.pitch_limit_degrees.is_finite()
        {
            return Err("Invalid camera calibration");
        }
        let change = -counts * self.look.degrees_per_count * (std::f32::consts::PI / 180.);
        let current = self.camera.rotation;
        let pitch = (current * Vec3::NEG_Z).y.clamp(-1., 1.).asin();
        let limit = self.look.pitch_limit_degrees.clamp(0., 89.9).to_radians();
        // A game outside the configured pitch range must not snap back.
        let dy = change.y.clamp((-limit - pitch).min(0.), (limit - pitch).max(0.));
        Ok(Quat::from_rotation_y(change.x) * current * Quat::from_rotation_x(dy))
    }

    fn correct(&self, target: Quat) -> Result<Correction, &'static str> {
        if !target.is_normalized() || !self.look.maximum_degrees.is_finite() {
            return Err("Invalid camera pose");
        }
        let mut relative = self.camera.rotation.conjugate() * target;
        if relative.w < 0. {
            relative = -relative;
        }
        let v = Vec3::new(relative.x, relative.y, relative.z);
        let angle = 2. * v.length().atan2(relative.w);
        let maximum = self.look.maximum_degrees.clamp(0., 2.).to_radians();
        if angle < 0.00001 || maximum <= 0. {
            return Err("Waiting for a camera turn");
        }
        if angle > 0.35 {
            return Err("Camera discontinuity");
        }
        if angle > maximum {
            relative = Quat::from_axis_angle(v.normalize(), maximum);
        }
        let target = Camera { rotation: self.camera.rotation * relative, ..self.camera };
        Ok(Correction {
            matrix: mapping(self.projection, relative),
            angle: angle.min(maximum),
            rendered: pose(&self.camera, self.projection),
            target: pose(&target, self.projection),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> LateView {
        let mut view = View3D { cut: false, ..Default::default() };
        view.camera.position = Vec3::new(1.5, 5., -14.);
        view.camera.rotation = Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.21);
        LateView::viewport(&view, Vec2::ZERO, LateLook::default()).unwrap()
    }

    #[test]
    fn samples_are_coherent_non_consuming_and_wrap_independently() {
        let mut source = Motion::default();
        let mut read = source.clone();
        source.add(1.25, -3.);
        assert_eq!(read.delta(), Vec2::new(1.25, -3.));
        let at = source.add(-3., 5.75);
        source.add(5.25, 0.);
        read.consumed(at);
        let held = read.clone();
        read.consumed(source.add(-1., -1.));
        assert_eq!(read.delta(), Vec2::ZERO);
        assert_eq!(held.delta(), Vec2::new(4.25, -1.));
        assert_eq!(held.delta(), Vec2::new(4.25, -1.));
        source.at = 0x0000000afffffff0;
        read.consumed(source.at);
        source.add(2., -3.);
        assert_eq!(read.delta(), Vec2::new(2., -3.));
    }

    #[test]
    fn projection_matches_rendering_with_the_new_pose_even_off_center() {
        let late = input();
        let next = late.turn(Vec2::new(6., 3.)).unwrap();
        let change = late.correct(next).unwrap();
        assert!(rotation(&change.target).unwrap().dot(next).abs() > 0.999999);
        let to_uv = |rotation: Quat, dir: Vec3| {
            let p = late.projection * (rotation.conjugate() * dir).extend(0.);
            Vec2::splat(0.5) + p.truncate().truncate() / p.w * Vec2::new(0.5, -0.5)
        };
        for x in [-0.7, 0., 0.28, 0.75] {
            for y in [-0.42, -0.23, 0., 0.36] {
                let ray = next * Vec3::new(x, y, -1.);
                let src = change.matrix * to_uv(next, ray).extend(1.);
                let want = to_uv(late.camera.rotation, ray);
                assert!((src.truncate() / src.z - want).length() < 0.000002);
            }
        }
        let center = change.matrix * Vec3::new(0.5, 0.5, 1.);
        assert!(center.x / center.z > 0.5 && center.y / center.z > 0.5);
    }

    #[test]
    fn cuts_bad_input_stationary_and_oversized_turns_never_snap() {
        let view = View3D::default();
        assert!(LateView::viewport(&view, Vec2::ZERO, Default::default()).is_none());
        let mut flat = View3D { cut: false, ..view };
        flat.camera.projection = Projection3D::Orthographic { height: 3. };
        assert!(LateView::viewport(&flat, Vec2::ZERO, Default::default()).is_none());
        let late = input();
        assert!(late.turn(Vec2::NAN).is_err());
        assert!(late.correct(late.camera.rotation).is_err());
        assert!(late.correct(Quat::from_rotation_x(2.)).is_err());
        let change = late.correct(late.turn(Vec2::splat(54.)).unwrap()).unwrap();
        assert!((change.angle.to_degrees() - late.look.maximum_degrees).abs() < 0.00001);
    }

    #[test]
    fn late_look_respects_inverted_mouse_and_pitch_bounds() {
        let mut input = input();
        input.look.degrees_per_count.y *= -1.;
        input.camera.rotation = Quat::from_rotation_x(84.9f32.to_radians());
        let target = input.turn(Vec2::Y * 9.).unwrap();
        let up = (target * Vec3::NEG_Z).y.asin().to_degrees();
        assert!((up - 85.).abs() < 0.001, "{up}");
    }
}
