//! 2D camera projection, viewport mapping, framing, follow/drag, shake, pixel snap,
//! and decoupled render interpolation.
//!
//! Positive Y points up in world space, and down in screen/UI space.

use glam::{Affine2, Vec2};
use horizon_core::Rect;
use horizon_core::threading::{Blendable, RenderFrame, Snapshot, SnapshotClock};
use std::f32::consts::TAU;

#[cfg(feature = "scene")]
mod component;
pub use component::register_snapshot_codecs;
#[cfg(feature = "scene")]
pub use component::{
    ActiveCamera2D, ActiveCamera2DCursor, Camera2DControllerComponent, CameraFade2D, Letterbox, show_camera, snap_camera_to_target,
};

fn sanitize_positive(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}

fn sanitize_non_negative(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

fn sanitize_vec2(v: Vec2) -> Vec2 {
    Vec2::new(
        if v.x.is_finite() { v.x } else { 0.0 },
        if v.y.is_finite() { v.y } else { 0.0 },
    )
}

fn shortest_angle_delta_deg(from: f32, to: f32) -> f32 {
    let mut delta = (to - from) % 360.0;
    if delta >= 180.0 {
        delta -= 360.0;
    } else if delta < -180.0 {
        delta += 360.0;
    }
    delta
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Camera2D {
    pub position: Vec2,
    pub view_size: Vec2,
    /// Fraction of the nominal view to show. Smaller values zoom in.
    pub zoom: f32,
    /// Camera roll in counter-clockwise degrees.
    pub rotation: f32,
    pub pixel_snap: f32,
    pub pixel_snap_anchor: Vec2,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self::new(Vec2::new(1280.0, 720.0))
    }
}

impl Camera2D {
    pub fn new(view_size: Vec2) -> Self {
        Self {
            position: Vec2::ZERO,
            view_size,
            zoom: 1.,
            rotation: 0.,
            pixel_snap: 0.,
            pixel_snap_anchor: Vec2::ZERO,
        }
    }

    /// Creates a pixel-aligned UI camera matching `viewport_size` (1 unit per logical pixel).
    pub fn for_ui(viewport_size: Vec2) -> Self {
        Self::new(viewport_size)
    }

    /// Returns a [`Camera2DPose`] snapshot of this camera's current state.
    pub fn pose(&self) -> Camera2DPose {
        Camera2DPose {
            position: sanitize_vec2(self.position),
            view_size: sanitize_vec2(self.view_size).max(Vec2::ZERO),
            zoom: sanitize_non_negative(self.zoom),
            rotation: if self.rotation.is_finite() {
                self.rotation
            } else {
                0.0
            },
            pixel_snap: sanitize_non_negative(self.pixel_snap),
            pixel_snap_anchor: sanitize_vec2(self.pixel_snap_anchor),
        }
    }

    /// Reconstructs a [`Camera2D`] from a [`Camera2DPose`].
    pub fn from_pose(pose: Camera2DPose) -> Self {
        Self {
            position: pose.position,
            view_size: pose.view_size,
            zoom: pose.zoom,
            rotation: pose.rotation,
            pixel_snap: pose.pixel_snap,
            pixel_snap_anchor: pose.pixel_snap_anchor,
        }
    }

    /// Returns an interpolated camera between `previous` and `self` at `alpha` in `[0, 1]`.
    pub fn interpolated(&self, previous: &Self, alpha: f32) -> Self {
        let blended = Camera2DPose::blend(previous.pose(), self.pose(), alpha.clamp(0.0, 1.0));
        Self::from_pose(blended)
    }

    /// Rounds the camera position to `pixel_snap` steps relative to `pixel_snap_anchor`.
    /// Never mutates `self.position`.
    pub fn shown_position(&self) -> Vec2 {
        if self.pixel_snap <= 0. || !self.pixel_snap.is_finite() {
            return self.position;
        }
        let delta = (self.position - self.pixel_snap_anchor) / self.pixel_snap;
        self.pixel_snap_anchor
            + Vec2::new(delta.x.round_ties_even(), delta.y.round_ties_even()) * self.pixel_snap
    }

    /// Effective visible world span (`view_size * zoom`), guarded against negative/non-finite values.
    pub fn visible_size(&self) -> Vec2 {
        let vs = sanitize_vec2(self.view_size).max(Vec2::ZERO);
        let z = sanitize_non_negative(self.zoom);
        vs * z
    }

    /// Axis-aligned bounds in world space before rotation (`view_size * zoom` around `shown_position`).
    pub fn bounds(&self) -> Rect {
        let size = self.view_size * self.zoom;
        Rect::from_min_size(self.shown_position() - size * 0.5, size)
    }

    /// Conservative world-space AABB enclosing the rotated camera frustum for culling/clipping.
    pub fn clip_bounds(&self) -> Rect {
        let size = self.visible_size();
        if size.x <= 0.0 || size.y <= 0.0 {
            return Rect::from_min_size(self.shown_position(), Vec2::ZERO);
        }
        let center = self.shown_position();
        if !self.rotation.is_finite() || self.rotation == 0.0 {
            return Rect::from_min_size(center - size * 0.5, size);
        }
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let half = size * 0.5;
        let extent = Vec2::new(
            half.x * cos.abs() + half.y * sin.abs(),
            half.x * sin.abs() + half.y * cos.abs(),
        );
        Rect::from_min_size(center - extent, extent * 2.0)
    }

    /// Returns true if `world` falls inside the camera's rotated visible rectangle.
    pub fn contains_world(&self, world: Vec2) -> bool {
        let size = self.visible_size();
        if size.x <= 0.0 || size.y <= 0.0 {
            return false;
        }
        let delta = world - self.shown_position();
        let local = if self.rotation != 0.0 && self.rotation.is_finite() {
            let (sin, cos) = (-self.rotation.to_radians()).sin_cos();
            Vec2::new(delta.x * cos - delta.y * sin, delta.x * sin + delta.y * cos)
        } else {
            delta
        };
        let half = size * 0.5;
        local.x.abs() <= half.x && local.y.abs() <= half.y
    }

    /// Returns true if `rect` intersects the camera's world clip bounds.
    pub fn intersects_world(&self, rect: Rect) -> bool {
        self.clip_bounds().intersects(rect)
    }

    /// Pure 2D affine transform mapping world space (`+Y` up) into WebGPU NDC (`[-1, 1]`, `+Y` up).
    /// Returns `Affine2::IDENTITY` when visible dimensions are zero or non-finite.
    pub fn ndc_transform(&self) -> Affine2 {
        let size = self.visible_size();
        if size.x <= 0.0 || size.y <= 0.0 {
            return Affine2::IDENTITY;
        }
        let rad = if self.rotation.is_finite() {
            -self.rotation.to_radians()
        } else {
            0.0
        };
        Affine2::from_scale(Vec2::new(2.0 / size.x, 2.0 / size.y))
            * Affine2::from_angle(rad)
            * Affine2::from_translation(-sanitize_vec2(self.shown_position()))
    }

    /// 2D clip-space scale (`(2 / visible_width, 2 / visible_height)`), guarded against zero viewports.
    pub fn projection_scale(&self) -> Vec2 {
        let size = self.visible_size();
        if size.x <= 0.0 || size.y <= 0.0 {
            Vec2::ZERO
        } else {
            Vec2::new(2.0 / size.x, 2.0 / size.y)
        }
    }

    /// Apply with `Canvas::transformed` to draw into the given viewport.
    pub fn transform(&self, viewport: Rect) -> Affine2 {
        let size = self.view_size * self.zoom;
        if viewport.is_empty() || size.min_element() <= 0. || !size.is_finite() {
            return Affine2::IDENTITY;
        }
        Affine2::from_translation(viewport.center())
            * Affine2::from_scale(viewport.size() / size * Vec2::new(1., -1.))
            * Affine2::from_angle(-self.rotation.to_radians())
            * Affine2::from_translation(-self.shown_position())
    }

    pub fn world_to_screen(&self, world: Vec2, viewport: Rect) -> Vec2 {
        self.transform(viewport).transform_point2(world)
    }

    pub fn screen_to_world(&self, screen: Vec2, viewport: Rect) -> Vec2 {
        if viewport.is_empty() || self.visible_size().min_element() <= 0.0 {
            return Vec2::ZERO;
        }
        self.transform(viewport).inverse().transform_point2(screen)
    }

    /// Transforms a world-space displacement vector into screen-space pixels (Y flipped down).
    pub fn world_delta_to_screen(&self, delta: Vec2, viewport: Rect) -> Vec2 {
        if viewport.is_empty() || self.visible_size().min_element() <= 0.0 {
            return Vec2::ZERO;
        }
        self.transform(viewport).transform_vector2(delta)
    }

    /// Transforms a screen-space pixel delta into a world-space displacement vector.
    pub fn screen_delta_to_world(&self, delta: Vec2, viewport: Rect) -> Vec2 {
        if viewport.is_empty() || self.visible_size().min_element() <= 0.0 {
            return Vec2::ZERO;
        }
        self.transform(viewport).inverse().transform_vector2(delta)
    }

    /// Converts a world point into WebGPU NDC (`[-1, 1]` X right, Y up).
    pub fn world_to_ndc(&self, world: Vec2) -> Vec2 {
        if self.visible_size().min_element() <= 0.0 {
            return Vec2::ZERO;
        }
        self.ndc_transform().transform_point2(world)
    }

    /// Converts WebGPU NDC (`[-1, 1]` X right, Y up) into a world point.
    pub fn ndc_to_world(&self, ndc: Vec2) -> Vec2 {
        if self.visible_size().min_element() <= 0.0 {
            return Vec2::ZERO;
        }
        self.ndc_transform().inverse().transform_point2(ndc)
    }

    /// Maps a world-space coordinate into a UI layout rectangle (`+Y` down).
    pub fn world_to_ui(&self, world: Vec2, world_viewport: Rect, ui_viewport: Rect) -> Vec2 {
        let screen = self.world_to_screen(world, world_viewport);
        screen_to_ui(screen, world_viewport, ui_viewport)
    }

    /// Maps a UI-space coordinate (`+Y` down) into world space (`+Y` up).
    pub fn ui_to_world(&self, ui: Vec2, ui_viewport: Rect, world_viewport: Rect) -> Vec2 {
        let screen = ui_to_screen(ui, ui_viewport, world_viewport);
        self.screen_to_world(screen, world_viewport)
    }

    /// World units spanned by one pixel in `viewport`.
    pub fn units_per_pixel(&self, viewport: Rect) -> Vec2 {
        let vs = viewport.size();
        let vis = self.visible_size();
        if vs.x <= 0.0 || vs.y <= 0.0 {
            Vec2::ZERO
        } else {
            vis / vs
        }
    }

    /// Pixels occupied by one world unit in `viewport`.
    pub fn pixels_per_unit(&self, viewport: Rect) -> Vec2 {
        let vis = self.visible_size();
        if vis.x <= 0.0 || vis.y <= 0.0 {
            Vec2::ZERO
        } else {
            viewport.size() / vis
        }
    }

    /// Zoom around a cursor or gesture centroid.
    pub fn zoom_at(&mut self, viewport: Rect, screen: Vec2, zoom: f32) {
        let before = self.screen_to_world(screen, viewport);
        self.zoom = zoom.max(0.0001);
        self.position += before - self.screen_to_world(screen, viewport);
    }

    /// Multiplies `zoom` by `factor`, clamped to `[min_zoom, max_zoom]`, preserving `screen`.
    pub fn zoom_by_at(
        &mut self,
        viewport: Rect,
        screen: Vec2,
        factor: f32,
        min_zoom: f32,
        max_zoom: f32,
    ) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let lo = sanitize_positive(min_zoom, 0.0001);
        let hi = sanitize_positive(max_zoom, lo).max(lo);
        let next = (self.zoom * factor).clamp(lo, hi);
        self.zoom_at(viewport, screen, next);
    }

    /// Zooms to `zoom` while keeping `world_anchor` at the same relative viewport position.
    pub fn zoom_at_world(&mut self, world_anchor: Vec2, zoom: f32) {
        let old_zoom = sanitize_positive(self.zoom, 1.0);
        let new_zoom = sanitize_positive(zoom, old_zoom);
        let ratio = new_zoom / old_zoom;
        self.position = world_anchor + (self.position - world_anchor) * ratio;
        self.zoom = new_zoom;
    }

    /// Moves and zooms the camera so `rect` (plus `padding` world units on each side) fits inside `view_size`.
    pub fn frame_rect(&mut self, rect: Rect, padding: f32) {
        let pad = sanitize_non_negative(padding);
        let padded = rect.expand(pad);
        self.position = padded.center();
        let vs = sanitize_vec2(self.view_size).max(Vec2::ZERO);
        if vs.x <= 0.0 || vs.y <= 0.0 {
            return;
        }
        let zx = padded.width / vs.x;
        let zy = padded.height / vs.y;
        let needed = zx.max(zy);
        if needed.is_finite() && needed > 0.0 {
            self.zoom = needed.max(0.0001);
        }
    }

    /// Frames all `points` with `padding` world units around their bounding box. Returns `false` if empty.
    pub fn frame_points(&mut self, points: &[Vec2], padding: f32) -> bool {
        let mut iter = points.iter().copied().filter(|p| p.is_finite());
        let Some(first) = iter.next() else {
            return false;
        };
        let mut min = first;
        let mut max = first;
        for p in iter {
            min = min.min(p);
            max = max.max(p);
        }
        self.frame_rect(Rect::from_corners(min, max), padding);
        true
    }

    /// Pans `camera` so a screen-space drag `delta` moves the world 1:1 with the pointer.
    pub fn pan_screen(&mut self, viewport: Rect, screen_delta: Vec2) {
        let world_delta = self.screen_delta_to_world(screen_delta, viewport);
        self.position -= world_delta;
    }

    pub fn follow(&mut self, world: Vec2, response: f32, dt: f32) {
        self.position = self
            .position
            .lerp(world, 1. - (-response.max(0.) * dt.max(0.)).exp());
    }
}

/// Converts a point from `source_viewport` (`+Y` down) to `target_viewport` (`+Y` down).
pub fn screen_to_ui(screen: Vec2, source_viewport: Rect, target_viewport: Rect) -> Vec2 {
    if source_viewport.is_empty() || target_viewport.is_empty() {
        return Vec2::ZERO;
    }
    let uv = (screen - source_viewport.min()) / source_viewport.size();
    target_viewport.min() + uv * target_viewport.size()
}

/// Converts a point from `ui_viewport` (`+Y` down) to `screen_viewport` (`+Y` down).
pub fn ui_to_screen(ui: Vec2, ui_viewport: Rect, screen_viewport: Rect) -> Vec2 {
    screen_to_ui(ui, ui_viewport, screen_viewport)
}

/// Blendable snapshot payload for decoupled [`Camera2D`] interpolation, matching C# `Camera.Pose`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Camera2DPose {
    pub position: Vec2,
    pub view_size: Vec2,
    pub zoom: f32,
    pub rotation: f32,
    pub pixel_snap: f32,
    pub pixel_snap_anchor: Vec2,
}

impl Blendable for Camera2DPose {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        if from == to {
            return to;
        }
        let t = amount.clamp(0.0, 1.0);
        Self {
            position: from.position.lerp(to.position, t),
            view_size: from.view_size.lerp(to.view_size, t),
            zoom: from.zoom + (to.zoom - from.zoom) * t,
            rotation: from.rotation + shortest_angle_delta_deg(from.rotation, to.rotation) * t,
            pixel_snap: from.pixel_snap + (to.pixel_snap - from.pixel_snap) * t,
            pixel_snap_anchor: from.pixel_snap_anchor.lerp(to.pixel_snap_anchor, t),
        }
    }
}

/// Thread-safe snapshot publisher/interpolator for [`Camera2D`], mirroring C# `Camera` decoupled frames.
#[derive(Debug, Default)]
pub struct Camera2DSnapshot {
    pose: Snapshot<Camera2DPose>,
}

impl Camera2DSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Breaks render interpolation continuity (C# `Camera.Snap()`).
    pub fn snap(&self) {
        self.pose.break_continuity();
    }

    /// Publishes `camera` during simulation capture.
    pub fn capture(&self, clock: &SnapshotClock, camera: &Camera2D) -> bool {
        self.pose.publish(clock, camera.pose())
    }

    /// Resolves the camera for `frame`, interpolating between ticks when decoupled.
    pub fn resolve(&self, frame: RenderFrame, fallback: &Camera2D) -> Camera2D {
        if !frame.is_decoupled() {
            return *fallback;
        }
        self.pose
            .try_blend(frame)
            .map_or(*fallback, Camera2D::from_pose)
    }
}

/// Damped target follow, deadzone, velocity lookahead, world-bounds clamping, trauma shake,
/// and pointer-drag inertia for [`Camera2D`], matching C# `Camera2DController`.
#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Camera2DController {
    pub offset: Vec2,
    pub damping: f32,
    pub deadzone: Vec2,
    pub lookahead: Vec2,
    pub world_bounds: Option<Rect>,
    pub shake_frequency: f32,
    pub min_zoom: f32,
    pub max_zoom: f32,
    pub drag_damping: f32,

    current_lookahead: Vec2,
    last_target_pos: Vec2,
    has_last_target: bool,
    shake_intensity: f32,
    shake_duration: f32,
    shake_remaining: f32,
    shake_time: f32,
    last_shake_offset: Vec2,

    dragging: bool,
    drag_last_screen: Vec2,
    pan_velocity: Vec2,
}

impl Default for Camera2DController {
    fn default() -> Self {
        Self::new()
    }
}

impl Camera2DController {
    pub fn new() -> Self {
        Self {
            offset: Vec2::ZERO,
            damping: 8.0,
            deadzone: Vec2::ZERO,
            lookahead: Vec2::ZERO,
            world_bounds: None,
            shake_frequency: 28.0,
            min_zoom: 0.05,
            max_zoom: 20.0,
            drag_damping: 10.0,
            current_lookahead: Vec2::ZERO,
            last_target_pos: Vec2::ZERO,
            has_last_target: false,
            shake_intensity: 0.0,
            shake_duration: 0.0,
            shake_remaining: 0.0,
            shake_time: 0.0,
            last_shake_offset: Vec2::ZERO,
            dragging: false,
            drag_last_screen: Vec2::ZERO,
            pan_velocity: Vec2::ZERO,
        }
    }

    /// Triggers a decaying camera shake with peak world-unit amplitude `intensity` over `duration` seconds.
    pub fn trigger_shake(&mut self, intensity: f32, duration: f32) {
        if !intensity.is_finite() || !duration.is_finite() || intensity <= 0.0 || duration <= 0.0 {
            return;
        }
        self.shake_intensity = self.shake_intensity.max(intensity);
        self.shake_duration = self.shake_duration.max(duration);
        self.shake_remaining = self.shake_remaining.max(duration);
    }

    /// Clears active shake immediately.
    pub fn stop_shake(&mut self, camera: &mut Camera2D) {
        camera.position -= self.last_shake_offset;
        self.last_shake_offset = Vec2::ZERO;
        self.shake_intensity = 0.0;
        self.shake_duration = 0.0;
        self.shake_remaining = 0.0;
    }

    /// Immediately snaps `camera` onto `target` without damping and resets lookahead/shake.
    pub fn snap_to(&mut self, camera: &mut Camera2D, target: Vec2) {
        camera.position = self.clamp_to_world_bounds(camera, target + self.offset);
        self.last_target_pos = target;
        self.has_last_target = true;
        self.current_lookahead = Vec2::ZERO;
        self.last_shake_offset = Vec2::ZERO;
        self.pan_velocity = Vec2::ZERO;
    }

    /// Begins a pointer drag pan at `screen_pos`.
    pub fn begin_drag(&mut self, screen_pos: Vec2) {
        self.dragging = true;
        self.drag_last_screen = sanitize_vec2(screen_pos);
        self.pan_velocity = Vec2::ZERO;
    }

    /// Drags `camera` so the world point under the pointer tracks `screen_pos` across `dt` seconds.
    pub fn drag_to(&mut self, camera: &mut Camera2D, viewport: Rect, screen_pos: Vec2, dt: f32) {
        let screen_pos = sanitize_vec2(screen_pos);
        if !self.dragging {
            self.begin_drag(screen_pos);
            return;
        }
        let delta_screen = screen_pos - self.drag_last_screen;
        self.drag_last_screen = screen_pos;
        let world_delta = camera.screen_delta_to_world(delta_screen, viewport);
        let unshaken = camera.position - self.last_shake_offset - world_delta;
        let clamped = self.clamp_to_world_bounds(camera, unshaken);
        camera.position = clamped + self.last_shake_offset;
        if dt.is_finite() && dt > 1e-5 {
            let instant_vel = -world_delta / dt;
            let alpha = 1.0 - (-12.0 * dt).exp();
            self.pan_velocity = self.pan_velocity.lerp(instant_vel, alpha);
        }
    }

    /// Ends a pointer drag, retaining accumulated `pan_velocity` for inertial coasting.
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Anchored zoom with controller `[min_zoom, max_zoom]` bounds and world-bounds clamping.
    pub fn zoom_at(&mut self, camera: &mut Camera2D, viewport: Rect, screen: Vec2, zoom: f32) {
        let lo = sanitize_positive(self.min_zoom, 0.0001);
        let hi = sanitize_positive(self.max_zoom, lo).max(lo);
        let target_zoom = zoom.clamp(lo, hi);
        let unshaken = camera.position - self.last_shake_offset;
        camera.position = unshaken;
        camera.zoom_at(viewport, screen, target_zoom);
        let clamped = self.clamp_to_world_bounds(camera, camera.position);
        camera.position = clamped + self.last_shake_offset;
    }

    /// Updates follow/deadzone/lookahead, inertial drag coasting, bounds clamping, and shake.
    pub fn update(&mut self, camera: &mut Camera2D, target: Option<Vec2>, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let mut base_pos = camera.position - self.last_shake_offset;

        if let Some(target_pos) = target {
            let velocity = if self.has_last_target {
                (target_pos - self.last_target_pos) / dt
            } else {
                Vec2::ZERO
            };
            self.last_target_pos = target_pos;
            self.has_last_target = true;

            let desired_lookahead = Vec2::new(
                velocity.x.signum() * (velocity.x.abs() * 0.15).min(1.0) * self.lookahead.x,
                velocity.y.signum() * (velocity.y.abs() * 0.15).min(1.0) * self.lookahead.y,
            );
            let look_t = 1.0 - (-6.0 * dt).exp();
            self.current_lookahead = self.current_lookahead.lerp(desired_lookahead, look_t);

            let goal = target_pos + self.offset + self.current_lookahead;
            let mut delta = goal - base_pos;
            if self.deadzone.x > 0.0 {
                if delta.x.abs() <= self.deadzone.x {
                    delta.x = 0.0;
                } else {
                    delta.x -= delta.x.signum() * self.deadzone.x;
                }
            }
            if self.deadzone.y > 0.0 {
                if delta.y.abs() <= self.deadzone.y {
                    delta.y = 0.0;
                } else {
                    delta.y -= delta.y.signum() * self.deadzone.y;
                }
            }

            let desired = base_pos + delta;
            if self.damping <= 0.0 {
                base_pos = desired;
            } else {
                let t = 1.0 - (-self.damping * dt).exp();
                base_pos = base_pos.lerp(desired, t);
            }
        } else if !self.dragging && self.pan_velocity.length_squared() > 1e-6 {
            base_pos += self.pan_velocity * dt;
            let decay = (-self.drag_damping.max(0.0) * dt).exp();
            self.pan_velocity *= decay;
            if self.pan_velocity.length_squared() <= 1e-6 {
                self.pan_velocity = Vec2::ZERO;
            }
        }

        base_pos = self.clamp_to_world_bounds(camera, base_pos);

        let mut shake = Vec2::ZERO;
        if self.shake_remaining > 0.0 && self.shake_duration > 0.0 {
            self.shake_remaining = (self.shake_remaining - dt).max(0.0);
            self.shake_time += dt;
            let falloff = self.shake_remaining / self.shake_duration;
            let amp = self.shake_intensity * falloff * falloff;
            let angle = self.shake_time * self.shake_frequency * TAU;
            shake = Vec2::new(angle.sin() * amp, (angle * 1.37).cos() * amp);
            if self.shake_remaining <= 0.0 {
                self.shake_intensity = 0.0;
                self.shake_duration = 0.0;
            }
        }

        self.last_shake_offset = shake;
        camera.position = base_pos + shake;
    }

    pub fn clamp_to_world_bounds(&self, camera: &Camera2D, pos: Vec2) -> Vec2 {
        let Some(bounds) = self.world_bounds else {
            return pos;
        };
        let half = camera.visible_size() * 0.5;
        let min_x = bounds.left() + half.x;
        let max_x = bounds.right() - half.x;
        let min_y = bounds.top() + half.y;
        let max_y = bounds.bottom() - half.y;

        let clamped_x = if min_x <= max_x {
            pos.x.clamp(min_x, max_x)
        } else {
            (bounds.left() + bounds.right()) * 0.5
        };
        let clamped_y = if min_y <= max_y {
            pos.y.clamp(min_y, max_y)
        } else {
            (bounds.top() + bounds.bottom()) * 0.5
        };
        Vec2::new(clamped_x, clamped_y)
    }
}

/// Smooth asymmetric framing helper matching C# `CameraFit` (zooms out fast, zooms in slow).
#[derive(Clone, Copy, Debug)]
pub struct Camera2DFramer {
    pub zoom_out_rate: f32,
    pub zoom_in_rate: f32,
    pub pan_rate: f32,
    pub min_zoom: f32,
    pub max_zoom: f32,
}

impl Default for Camera2DFramer {
    fn default() -> Self {
        Self {
            zoom_out_rate: 5.0,
            zoom_in_rate: 0.5,
            pan_rate: 6.0,
            min_zoom: 0.01,
            max_zoom: 100.0,
        }
    }
}

impl Camera2DFramer {
    /// Smoothly updates `camera` to frame `bounds` plus `padding` over `dt` seconds.
    pub fn update(&self, camera: &mut Camera2D, bounds: Rect, padding: f32, dt: f32, snap: bool) {
        let pad = sanitize_non_negative(padding);
        let padded = bounds.expand(pad);
        let center = padded.center();
        let vs = sanitize_vec2(camera.view_size).max(Vec2::ZERO);
        let desired_zoom = if vs.x > 0.0 && vs.y > 0.0 {
            let z = (padded.width / vs.x).max(padded.height / vs.y);
            if z.is_finite() && z > 0.0 {
                z.clamp(self.min_zoom.max(0.0001), self.max_zoom.max(self.min_zoom))
            } else {
                camera.zoom
            }
        } else {
            camera.zoom
        };

        if snap || dt <= 0.0 || !dt.is_finite() {
            camera.position = center;
            camera.zoom = desired_zoom;
            return;
        }

        let kp = 1.0 - (-self.pan_rate.max(0.0) * dt).exp();
        camera.position = camera.position.lerp(center, kp);

        let rate = if desired_zoom > camera.zoom {
            self.zoom_out_rate
        } else {
            self.zoom_in_rate
        };
        let kz = 1.0 - (-rate.max(0.0) * dt).exp();
        camera.zoom += (desired_zoom - camera.zoom) * kz;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEW: Rect = Rect::new(90., 20., 800., 450.);
    #[test]
    fn zoom_rotation_and_anchor() {
        let mut c = Camera2D::new(VIEW.size());
        c.position = Vec2::splat(24.);
        c.zoom = 0.5;
        assert_eq!(c.world_to_screen(c.position, VIEW), VIEW.center());
        assert_eq!(
            c.world_to_screen(c.position + Vec2::Y, VIEW),
            VIEW.center() - Vec2::Y * 2.
        );
        c.rotation = 37.;
        let pixel = Vec2::new(244., 136.);
        let world = c.screen_to_world(pixel, VIEW);
        c.zoom_at(VIEW, pixel, 0.23);
        assert!(c.world_to_screen(world, VIEW).distance(pixel) < 0.001);
        c.pixel_snap = 2.;
        c.pixel_snap_anchor = Vec2::ONE;
        c.position = Vec2::new(2., 4.);
        assert_eq!(c.shown_position(), Vec2::new(1., 5.));
    }
}
