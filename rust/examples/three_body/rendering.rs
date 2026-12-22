use horizon::graphics::BlendMode;
use horizon::prelude::*;

use crate::history::{History, Track};
use crate::nbody::{NBodySystem, SimEvent, SimEventKind};
use crate::orbits::{centre_body, elements_of, lagrange_points};
use crate::presets::DeterministicRng;
use crate::units::{Body, BodyKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameKind {
    #[default]
    Inertial,
    Follow,
    Turning,
}

/// Double-precision reference frame + lens mapping world coordinates (`+Y` up)
/// into view pixels centered at `(0, 0)` with `+Y` up.
#[derive(Clone, Copy, Debug)]
pub struct FrameLens {
    ox: f64,
    oy: f64,
    cos: f64,
    sin: f64,
    ovx: f64,
    ovy: f64,
    spin: f64,
    lx: f64,
    ly: f64,
    zoom: f64,
}

impl Default for FrameLens {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl FrameLens {
    pub const IDENTITY: Self = Self {
        ox: 0.0,
        oy: 0.0,
        cos: 1.0,
        sin: 0.0,
        ovx: 0.0,
        ovy: 0.0,
        spin: 0.0,
        lx: 0.0,
        ly: 0.0,
        zoom: 1.0,
    };

    pub fn zoom(self) -> f64 {
        self.zoom
    }

    pub fn through(self, centre_x: f64, centre_y: f64, pixels_per_unit: f64) -> Self {
        Self {
            lx: centre_x,
            ly: centre_y,
            zoom: pixels_per_unit,
            ..self
        }
    }

    pub fn to_frame(self, x: f64, y: f64) -> (f64, f64) {
        let dx = x - self.ox;
        let dy = y - self.oy;
        (
            self.cos * dx + self.sin * dy,
            -self.sin * dx + self.cos * dy,
        )
    }

    pub fn lens(self, fx: f64, fy: f64) -> Vec2 {
        Vec2::new(
            ((fx - self.lx) * self.zoom) as f32,
            ((fy - self.ly) * self.zoom) as f32,
        )
    }

    pub fn to_view(self, x: f64, y: f64) -> Vec2 {
        let (fx, fy) = self.to_frame(x, y);
        self.lens(fx, fy)
    }

    pub fn to_world(self, view: Vec2) -> (f64, f64) {
        let fx = (view.x as f64) / self.zoom + self.lx;
        let fy = (view.y as f64) / self.zoom + self.ly;
        (
            self.ox + self.cos * fx - self.sin * fy,
            self.oy + self.sin * fx + self.cos * fy,
        )
    }

    pub fn turn(self, x: f64, y: f64) -> Vec2 {
        Vec2::new(
            (self.cos * x + self.sin * y) as f32,
            (-self.sin * x + self.cos * y) as f32,
        )
    }

    pub fn velocity_to_view(self, x: f64, y: f64, vx: f64, vy: f64) -> Vec2 {
        let rx = x - self.ox;
        let ry = y - self.oy;
        let ux = vx - self.ovx + self.spin * ry;
        let uy = vy - self.ovy - self.spin * rx;
        Vec2::new(
            ((self.cos * ux + self.sin * uy) * self.zoom) as f32,
            ((-self.sin * ux + self.cos * uy) * self.zoom) as f32,
        )
    }

    pub fn velocity_to_world(self, x: f64, y: f64, view: Vec2) -> (f64, f64) {
        let rx = x - self.ox;
        let ry = y - self.oy;
        let vx = (view.x as f64) / self.zoom;
        let vy = (view.y as f64) / self.zoom;
        let ux = self.cos * vx - self.sin * vy;
        let uy = self.sin * vx + self.cos * vy;
        (
            ux + self.ovx - self.spin * ry,
            uy + self.ovy + self.spin * rx,
        )
    }
}

/// Manages the active reference frame (Inertial, Follow, Turning) and historical frame tracking.
pub struct FrameView {
    pub kind: FrameKind,
    pub focus_id: Option<u64>,
    pub effective: FrameKind,
    pub heavy_id: Option<u64>,
    pub light_id: Option<u64>,
    pub now: FrameLens,
    pub centre_x: f64,
    pub centre_y: f64,
    pub span: f64,
    heavy_share: f64,
    light_share: f64,
}

impl Default for FrameView {
    fn default() -> Self {
        Self {
            kind: FrameKind::Inertial,
            focus_id: None,
            effective: FrameKind::Inertial,
            heavy_id: None,
            light_id: None,
            now: FrameLens::IDENTITY,
            centre_x: 0.0,
            centre_y: 0.0,
            span: 4.0,
            heavy_share: 0.5,
            light_share: 0.5,
        }
    }
}

impl FrameView {
    pub fn update(&mut self, sim: &NBodySystem) {
        let bodies = sim.bodies();
        let mut heavy: Option<&Body> = None;
        let mut light: Option<&Body> = None;
        for b in bodies {
            if heavy.is_none_or(|h| b.mass > h.mass) {
                light = heavy;
                heavy = Some(b);
            } else if light.is_none_or(|l| b.mass > l.mass) {
                light = Some(b);
            }
        }
        self.heavy_id = heavy.map(|b| b.id);
        self.light_id = light.map(|b| b.id);

        self.effective = self.kind;
        let focus = self.focus_id.and_then(|id| sim.body_by_id(id));
        if self.kind == FrameKind::Follow && focus.is_none() {
            self.effective = FrameKind::Inertial;
        }
        if self.kind == FrameKind::Turning && (heavy.is_none() || light.is_none()) {
            self.effective = FrameKind::Inertial;
        }

        let zoom = self.now.zoom();
        match self.effective {
            FrameKind::Follow => {
                let f = focus.unwrap();
                self.now = FrameLens {
                    ox: f.x,
                    oy: f.y,
                    cos: 1.0,
                    sin: 0.0,
                    ovx: f.vx,
                    ovy: f.vy,
                    spin: 0.0,
                    lx: self.centre_x,
                    ly: self.centre_y,
                    zoom,
                };
            }
            FrameKind::Turning => {
                let h = heavy.unwrap();
                let l = light.unwrap();
                let total = h.mass + l.mass;
                self.heavy_share = h.mass / total;
                self.light_share = l.mass / total;
                let dx = l.x - h.x;
                let dy = l.y - h.y;
                let d2 = dx * dx + dy * dy;
                if !(d2 > 0.0) {
                    self.effective = FrameKind::Inertial;
                    self.now = FrameLens::IDENTITY.through(self.centre_x, self.centre_y, zoom);
                } else {
                    let d = d2.sqrt();
                    let turning = (dx * (l.vy - h.vy) - dy * (l.vx - h.vx)) / d2;
                    self.now = FrameLens {
                        ox: self.heavy_share * h.x + self.light_share * l.x,
                        oy: self.heavy_share * h.y + self.light_share * l.y,
                        cos: dx / d,
                        sin: dy / d,
                        ovx: self.heavy_share * h.vx + self.light_share * l.vx,
                        ovy: self.heavy_share * h.vy + self.light_share * l.vy,
                        spin: turning,
                        lx: self.centre_x,
                        ly: self.centre_y,
                        zoom,
                    };
                }
            }
            FrameKind::Inertial => {
                self.now = FrameLens::IDENTITY.through(self.centre_x, self.centre_y, zoom);
            }
        }
    }

    pub fn look(&mut self, centre_x: f64, centre_y: f64, span: f64, window_height: f32) {
        self.centre_x = centre_x;
        self.centre_y = centre_y;
        self.span = span;
        self.now = self.now.through(
            centre_x,
            centre_y,
            (window_height.max(1.0) as f64) / span.max(1e-300),
        );
    }

    pub fn view_ahead(&self, real: &[Body], ahead: &[Body], x: f64, y: f64) -> Vec2 {
        let twin = |id: Option<u64>| -> Option<&Body> {
            let id = id?;
            let idx = real.iter().position(|b| b.id == id)?;
            ahead.get(idx)
        };
        match self.effective {
            FrameKind::Follow => {
                if let Some(f) = twin(self.focus_id) {
                    return self.now.lens(x - f.x, y - f.y);
                }
            }
            FrameKind::Turning => {
                if let (Some(h), Some(l)) = (twin(self.heavy_id), twin(self.light_id)) {
                    let (fx, fy) = self.turned(h.x, h.y, l.x, l.y, x, y);
                    return self.now.lens(fx, fy);
                }
            }
            FrameKind::Inertial => {}
        }
        self.now.lens(x, y)
    }

    pub fn oldest_row(&self, history: &History) -> usize {
        match self.effective {
            FrameKind::Follow => self
                .focus_id
                .and_then(|id| history.of_id(id))
                .map_or(usize::MAX, |t| history.oldest_of(t)),
            FrameKind::Turning => {
                match (
                    self.heavy_id.and_then(|id| history.of_id(id)),
                    self.light_id.and_then(|id| history.of_id(id)),
                ) {
                    (Some(ht), Some(lt)) => history.oldest_of(ht).max(history.oldest_of(lt)),
                    _ => usize::MAX,
                }
            }
            FrameKind::Inertial => history.oldest(),
        }
    }

    pub fn view_at(&self, history: &History, row: usize, x: f64, y: f64) -> Vec2 {
        match self.effective {
            FrameKind::Follow => {
                if let Some(t) = self.focus_id.and_then(|id| history.of_id(id)) {
                    let (fx, fy) = t.at(row);
                    return self.now.lens(x - fx, y - fy);
                }
                self.now.lens(x, y)
            }
            FrameKind::Turning => {
                if let (Some(ht), Some(lt)) = (
                    self.heavy_id.and_then(|id| history.of_id(id)),
                    self.light_id.and_then(|id| history.of_id(id)),
                ) {
                    let (hx, hy) = ht.at(row);
                    let (lx, ly) = lt.at(row);
                    let (fx, fy) = self.turned(hx, hy, lx, ly, x, y);
                    return self.now.lens(fx, fy);
                }
                self.now.lens(x, y)
            }
            FrameKind::Inertial => self.now.lens(x, y),
        }
    }

    fn turned(&self, hx: f64, hy: f64, lx: f64, ly: f64, x: f64, y: f64) -> (f64, f64) {
        let dx = lx - hx;
        let dy = ly - hy;
        let d = (dx * dx + dy * dy).sqrt();
        if !(d > 0.0) {
            return (x, y);
        }
        let rx = x - (self.heavy_share * hx + self.light_share * lx);
        let ry = y - (self.heavy_share * hy + self.light_share * ly);
        ((dx * rx + dy * ry) / d, (-dy * rx + dx * ry) / d)
    }
}

/// Smoothly fits all non-escaped bodies into the portion of the window left free by the HUD.
pub struct CameraFit {
    first: bool,
    pub centre_x: f64,
    pub centre_y: f64,
    pub span: f64,
}

impl Default for CameraFit {
    fn default() -> Self {
        Self {
            first: true,
            centre_x: 0.0,
            centre_y: 0.0,
            span: 4.0,
        }
    }
}

impl CameraFit {
    pub fn snap(&mut self) {
        self.first = true;
    }

    pub fn update(
        &mut self,
        sim: &NBodySystem,
        frame: &FrameView,
        window: Vec2,
        dt: f32,
        left_inset: f32,
    ) {
        let free_width = (window.x - left_inset).max(1.0);
        let height = window.y.max(1.0);

        let staying = sim.bodies().iter().filter(|b| !b.escaped).count();
        let all = staying < 2;

        let mut mass = 0.0;
        let mut cx = 0.0;
        let mut cy = 0.0;
        let mut largest = 0.0_f64;
        for b in sim.bodies() {
            if b.escaped && !all {
                continue;
            }
            let (x, y) = frame.now.to_frame(b.x, b.y);
            mass += b.mass;
            cx += b.mass * x;
            cy += b.mass * y;
            largest = largest.max(b.radius);
        }
        if mass > 0.0 {
            cx /= mass;
            cy /= mass;
        }

        let mut reach = 0.0_f64;
        for b in sim.bodies() {
            if b.escaped && !all {
                continue;
            }
            let (x, y) = frame.now.to_frame(b.x, b.y);
            reach = reach.max(((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt());
        }

        let aspect = (free_width / height).min(1.0) as f64;
        let mut target_span = (2.0 * reach * 1.22 / aspect).max(largest * 12.0);
        if !(target_span > 0.0) {
            target_span = self.span;
        }

        if self.first {
            self.centre_x = cx;
            self.centre_y = cy;
            self.span = target_span;
            self.first = false;
        } else {
            let dt = dt as f64;
            let k = 1.0 - (-3.0 * dt).exp();
            self.centre_x += (cx - self.centre_x) * k;
            self.centre_y += (cy - self.centre_y) * k;
            let kz = if target_span > self.span {
                1.0 - (-5.0 * dt).exp()
            } else {
                1.0 - (-0.5 * dt).exp()
            };
            self.span += (target_span - self.span) * kz;
        }
    }

    pub fn looking(&self, window: Vec2, left_inset: f32) -> (f64, f64) {
        (
            self.centre_x - (left_inset as f64) * 0.5 * self.span / (window.y.max(1.0) as f64),
            self.centre_y,
        )
    }
}

struct ActiveEffect {
    age: f32,
    x: f64,
    y: f64,
    size: f32,
    merged: bool,
}

/// Short collision flashes and expanding rings.
#[derive(Default)]
pub struct Effects {
    active: Vec<ActiveEffect>,
}

impl Effects {
    const LIFETIME: f32 = 1.1;
    const FLASH_PART: f32 = 0.3;
    const REPEAT_WINDOW: f32 = 0.15;
    const MAX_ACTIVE: usize = 64;

    pub fn clear(&mut self) {
        self.active.clear();
    }

    pub fn update(&mut self, dt: f32) {
        for e in &mut self.active {
            e.age += dt;
        }
        self.active.retain(|e| e.age < Self::LIFETIME);
    }

    pub fn add(&mut self, ev: &SimEvent) {
        if ev.kind == SimEventKind::Escape || self.active.len() >= Self::MAX_ACTIVE {
            return;
        }
        for e in &self.active {
            if e.age < Self::REPEAT_WINDOW
                && (e.x - ev.x).abs() + (e.y - ev.y).abs() < 3.0 * ev.size
            {
                return;
            }
        }
        self.active.push(ActiveEffect {
            age: 0.0,
            x: ev.x,
            y: ev.y,
            size: ev.size as f32,
            merged: ev.kind == SimEventKind::Merge,
        });
    }

    pub fn draw(&self, canvas: &mut Canvas, frame: FrameLens, upp: f32) {
        for e in &self.active {
            let t = (e.age / Self::LIFETIME).clamp(0.0, 1.0);
            let p = frame.to_view(e.x, e.y);
            let size = ((e.size as f64 * frame.zoom()) as f32).max(upp * 7.0);
            let rgb = if e.merged {
                Vec3::new(1.0, 0.9, 0.6)
            } else {
                Vec3::new(0.35, 0.9, 1.0)
            };

            if t < Self::FLASH_PART {
                let f = 1.0 - t / Self::FLASH_PART;
                canvas.blended(BlendMode::Additive, |c| {
                    c.circle(p, size * 4.0, Color::rgba(rgb.x, rgb.y, rgb.z, f * 0.25));
                    c.circle(
                        p,
                        size * (1.0 + 2.0 * t / Self::FLASH_PART),
                        Color::rgba(1.0, 1.0, 1.0, f * f),
                    );
                });
            }

            for ring in 0..2 {
                let s = t - (ring as f32) * 0.18;
                if s <= 0.0 {
                    continue;
                }
                canvas.stroke_circle(
                    p,
                    size * (0.6 + 7.0 * s),
                    upp * (2.5 - ring as f32),
                    Color::rgba(
                        rgb.x,
                        rgb.y,
                        rgb.z,
                        (1.0 - t) * if ring == 0 { 1.0 } else { 0.5 },
                    ),
                );
            }
        }
    }
}

const STAR_COUNT: usize = 260;
const CLOUD_COUNT: usize = 9;
const GRID_SEGMENTS: usize = 44;
const TRAIL_STEP_PIXELS: f32 = 2.5;
const ARROW_PIXELS: f32 = 60.0;

struct Well {
    at: Vec2,
    reach: f32,
    depth: f32,
}

/// Draws backdrop, warped potential grid, trails, osculating orbit, Lagrange points,
/// stars/planets/black holes, velocity arrows, and centre-of-mass cross.
pub struct BodyRenderer {
    stars: Vec<Vec4>,
    clouds: Vec<Vec4>,
    points: Vec<Vec2>,
    wells: Vec<Well>,
    pub arrow_scale: f32,
    time: f32,
    pub show_velocity: bool,
    pub show_centre_of_mass: bool,
    pub show_grid: bool,
    pub show_lagrange: bool,
}

impl Default for BodyRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl BodyRenderer {
    pub fn new() -> Self {
        let mut rng = DeterministicRng::new(7);
        let mut stars = Vec::with_capacity(STAR_COUNT);
        for _ in 0..STAR_COUNT {
            let bright = rng.next_f64() as f32;
            stars.push(Vec4::new(
                rng.next_f64() as f32,
                rng.next_f64() as f32,
                0.03 + 0.2 * (rng.next_f64() as f32),
                bright * bright * bright,
            ));
        }
        let mut clouds = Vec::with_capacity(CLOUD_COUNT);
        for _ in 0..CLOUD_COUNT {
            clouds.push(Vec4::new(
                rng.next_f64() as f32,
                rng.next_f64() as f32,
                0.25 + 0.35 * (rng.next_f64() as f32),
                rng.next_f64() as f32,
            ));
        }
        Self {
            stars,
            clouds,
            points: Vec::new(),
            wells: Vec::new(),
            arrow_scale: 0.0,
            time: 0.0,
            show_velocity: true,
            show_centre_of_mass: true,
            show_grid: true,
            show_lagrange: false,
        }
    }

    pub fn draw_radius(body: &Body, zoom: f64) -> f32 {
        let least = match body.kind {
            BodyKind::Star => 5.5,
            BodyKind::BlackHole => 6.0,
            BodyKind::Body | BodyKind::Planet => 4.0,
            BodyKind::Moon => 2.8,
            _ => 1.8,
        };
        ((body.radius * zoom) as f32).max(least)
    }

    pub fn update(
        &mut self,
        sim: &NBodySystem,
        frame: &FrameView,
        span: f32,
        upp: f32,
        dt: f32,
        snap: bool,
        hold: bool,
    ) {
        self.time += dt;
        if hold && self.arrow_scale > 0.0 {
            return;
        }

        let mut fastest = 0.0_f32;
        let mut mass = 0.0_f64;
        for b in sim.bodies() {
            mass += b.mass;
            fastest = fastest.max(frame.now.velocity_to_view(b.x, b.y, b.vx, b.vy).length());
        }
        let orbital =
            ((mass.max(1e-30) / (span as f64).max(1e-30)).sqrt() * frame.now.zoom()) as f32;
        if fastest < 0.05 * orbital {
            fastest = orbital;
        }

        let target = ARROW_PIXELS * upp / fastest.max(1e-6);
        self.arrow_scale = if snap || !(self.arrow_scale > 0.0) {
            target
        } else {
            self.arrow_scale + (target - self.arrow_scale) * 0.08
        };
    }

    pub fn draw_backdrop(
        &mut self,
        canvas: &mut Canvas,
        sim: &NBodySystem,
        frame: &FrameView,
        cam: Vec2,
        span: f32,
        window: Vec2,
    ) {
        let upp = span / window.y.max(1.0);
        let aspect = window.x / window.y.max(1.0);
        let w = span * aspect * 1.1;
        let h = span * 1.1;

        for (i, c) in self.clouds.iter().enumerate() {
            let i_f = i as f32;
            let col = if c.w < 0.3 {
                Vec3::new(0.38, 0.10, 0.75)
            } else if c.w < 0.55 {
                Vec3::new(0.04, 0.45, 0.55)
            } else if c.w < 0.8 {
                Vec3::new(0.70, 0.08, 0.42)
            } else {
                Vec3::new(0.10, 0.22, 0.80)
            };
            let breath = 1.0 + 0.08 * (self.time * 0.11 + i_f * 1.7).sin();
            let p = Vec2::new(
                cam.x + (c.x - 0.5 + 0.02 * (self.time * 0.05 + i_f).sin()) * w,
                cam.y + (c.y - 0.5 + 0.02 * (self.time * 0.04 + i_f * 2.0).cos()) * h,
            );
            const LAYERS: usize = 7;
            for k in (1..=LAYERS).rev() {
                let t = (k as f32) / (LAYERS as f32);
                canvas.circle(
                    p,
                    h * c.z * breath * t,
                    Color::rgba(col.x, col.y, col.z, 0.011),
                );
            }
        }

        for s in &self.stars {
            let mut u = s.x - ((frame.centre_x / frame.span % 64.0) as f32) * s.z;
            let mut v = s.y - ((frame.centre_y / frame.span % 64.0) as f32) * s.z;
            u -= u.floor();
            v -= v.floor();
            let p = Vec2::new(cam.x + (u - 0.5) * w, cam.y + (v - 0.5) * h);
            let tint = (s.x * 7.0).rem_euclid(1.0);
            let col = if tint < 0.15 {
                Vec3::new(1.0, 0.75, 0.6)
            } else if tint > 0.75 {
                Vec3::new(0.65, 0.78, 1.0)
            } else {
                Vec3::new(0.9, 0.92, 1.0)
            };
            let twinkle = 0.75 + 0.25 * (self.time * (0.6 + 2.5 * s.y) + s.x * 40.0).sin();
            canvas.circle(
                p,
                upp * (0.55 + 1.7 * s.w),
                Color::rgba(col.x, col.y, col.z, (0.18 + 0.8 * s.w) * twinkle),
            );
        }

        if self.show_grid {
            self.draw_grid(canvas, sim, frame, w, h);
        }
    }

    fn draw_grid(
        &mut self,
        canvas: &mut Canvas,
        sim: &NBodySystem,
        frame: &FrameView,
        w: f32,
        h: f32,
    ) {
        self.wells.clear();
        let mut heaviest = 0.0_f64;
        for b in sim.bodies() {
            let p = frame.now.to_view(b.x, b.y);
            if p.x.abs() < w && p.y.abs() < h {
                heaviest = heaviest.max(b.mass);
            }
        }
        if heaviest > 0.0 {
            for b in sim.bodies() {
                let p = frame.now.to_view(b.x, b.y);
                if p.x.abs() > w * 1.5 || p.y.abs() > h * 1.5 {
                    continue;
                }
                let share = (b.mass / heaviest).min(1.0).cbrt() as f32;
                if share < 0.02 || self.wells.len() >= 12 {
                    continue;
                }
                self.wells.push(Well {
                    at: p,
                    reach: h * 0.12 * share,
                    depth: 0.55 + 0.25 * share,
                });
            }
        }

        let zoom = frame.now.zoom();
        let spacing = 2.0_f64.powf((frame.span / 12.0).log2().round());
        let half_w = 0.5 * (w as f64) / zoom;
        let half_h = 0.5 * (h as f64) / zoom;
        let kx0 = ((frame.centre_x - half_w) / spacing).floor() as i64;
        let kx1 = ((frame.centre_x + half_w) / spacing).ceil() as i64;
        let ky0 = ((frame.centre_y - half_h) / spacing).floor() as i64;
        let ky1 = ((frame.centre_y + half_h) / spacing).ceil() as i64;
        let x0 = (kx0 as f64) * spacing;
        let x1 = (kx1 as f64) * spacing;
        let y0 = (ky0 as f64) * spacing;
        let y1 = (ky1 as f64) * spacing;

        for k in kx0..=kx1 {
            if k - kx0 >= 48 {
                break;
            }
            let x = (k as f64) * spacing;
            self.grid_line(canvas, frame.now.lens(x, y0), frame.now.lens(x, y1), 1.0);
        }
        for k in ky0..=ky1 {
            if k - ky0 >= 48 {
                break;
            }
            let y = (k as f64) * spacing;
            self.grid_line(canvas, frame.now.lens(x0, y), frame.now.lens(x1, y), 1.0);
        }
    }

    fn grid_line(&self, canvas: &mut Canvas, from: Vec2, to: Vec2, upp: f32) {
        let mut previous = Vec2::ZERO;
        let mut previous_pull = 0.0_f32;
        for i in 0..=GRID_SEGMENTS {
            let p = from.lerp(to, (i as f32) / (GRID_SEGMENTS as f32));
            let mut moved = p;
            let mut pull = 0.0_f32;
            for w in &self.wells {
                let d = w.at - p;
                let r2 = w.reach * w.reach;
                let f = w.depth * r2 / (d.length_squared() + r2);
                moved += d * f;
                pull += f;
            }
            pull = pull.min(1.0);
            if i > 0 {
                let lit = 0.5 * (pull + previous_pull);
                let colour = Color::rgba(
                    0.22 + 0.6 * lit * lit,
                    0.38 + 0.55 * lit,
                    0.85 + 0.15 * lit,
                    0.07 + 0.5 * lit,
                );
                canvas.line(previous, moved, upp * (1.0 + 0.8 * lit), colour);
            }
            previous = moved;
            previous_pull = pull;
        }
    }

    pub fn draw_trails(
        &mut self,
        canvas: &mut Canvas,
        sim: &NBodySystem,
        frame: &FrameView,
        upp: f32,
        selected_id: Option<u64>,
    ) {
        let history = &sim.history;
        let newest = history.total.saturating_sub(1);
        let frame_oldest = frame.oldest_row(history);
        let most = (9000 / sim.bodies().len().max(1)).clamp(300, 1500);
        let step2 = (TRAIL_STEP_PIXELS * upp) * (TRAIL_STEP_PIXELS * upp);

        for body in sim.bodies() {
            self.points.clear();
            let mut last = frame.now.to_view(body.x, body.y);
            self.points.push(last);
            if history.total > 0
                && let Some(track) = history.of_id(body.id)
            {
                let oldest = history.oldest_of(track).max(frame_oldest);
                if newest >= oldest {
                    let mut row = newest;
                    loop {
                        let (x, y) = Track::at(track, row);
                        let p = frame.view_at(history, row, x, y);
                        if p.distance_squared(last) >= step2 {
                            self.points.push(p);
                            last = p;
                            if self.points.len() >= most {
                                break;
                            }
                        }
                        if row == oldest {
                            break;
                        }
                        row -= 1;
                    }
                }
            }

            let c = vivid(body.color);
            let count = self.points.len() as f32;
            for i in 1..self.points.len() {
                let fresh = 1.0 - (i as f32) / count;
                let fade = fresh * fresh;
                let width = upp * (0.8 + 2.6 * fresh);
                if fresh > 0.4 {
                    canvas.blended(BlendMode::Additive, |g| {
                        g.line(
                            self.points[i - 1],
                            self.points[i],
                            width * 3.2,
                            Color::rgba(c.x, c.y, c.z, (fresh - 0.4) * 0.22),
                        );
                    });
                }
                let hot = fresh * fresh * fresh * 0.75;
                canvas.line(
                    self.points[i - 1],
                    self.points[i],
                    width,
                    Color::rgba(
                        mix(c.x, 1.0, hot),
                        mix(c.y, 1.0, hot),
                        mix(c.z, 1.0, hot),
                        0.05 + fade * 0.9,
                    ),
                );
            }
        }

        if let Some(sel) = selected_id {
            self.draw_orbit(canvas, sim, frame, upp, sel);
        }
        if self.show_lagrange
            && let (Some(h), Some(l)) = (
                frame.heavy_id.and_then(|id| sim.body_by_id(id)),
                frame.light_id.and_then(|id| sim.body_by_id(id)),
            )
        {
            self.draw_lagrange(canvas, frame, upp, h, l);
        }
    }

    fn draw_orbit(
        &self,
        canvas: &mut Canvas,
        sim: &NBodySystem,
        frame: &FrameView,
        upp: f32,
        selected_id: u64,
    ) {
        let Some(idx) = sim.bodies().iter().position(|b| b.id == selected_id) else {
            return;
        };
        let body = &sim.bodies()[idx];
        let Some(centre) = centre_body(sim.bodies(), idx) else {
            return;
        };
        let orbit = elements_of(body, &centre);
        if !(orbit.parameter > 0.0) || !orbit.eccentricity.is_finite() {
            return;
        }

        let mut reach = std::f64::consts::PI;
        if !orbit.bound || orbit.eccentricity >= 1.0 {
            let ratio = ((orbit.parameter / (100.0 * orbit.periapsis) - 1.0) / orbit.eccentricity)
                .clamp(-1.0, 1.0);
            reach = ratio.acos();
        }

        const SEGMENTS: usize = 180;
        let v = vivid(body.color);
        let colour = Color::rgba(v.x, v.y, v.z, 0.4);
        let mut previous = Vec2::ZERO;
        for i in 0..=SEGMENTS {
            let nu = -reach + 2.0 * reach * (i as f64) / (SEGMENTS as f64);
            let r = orbit.parameter / (1.0 + orbit.eccentricity * nu.cos());
            let angle = nu + orbit.argument;
            let p = frame
                .now
                .to_view(centre.x + r * angle.cos(), centre.y + r * angle.sin());
            if i > 0 && (i & 1) == 1 {
                canvas.line(previous, p, upp * 1.2, colour);
            }
            previous = p;
        }
    }

    fn draw_lagrange(
        &self,
        canvas: &mut Canvas,
        frame: &FrameView,
        upp: f32,
        heavy: &Body,
        light: &Body,
    ) {
        let Some(points) = lagrange_points(heavy, light) else {
            return;
        };
        let pulse = 0.5 + 0.5 * (self.time * 2.0).sin();
        for (x, y) in points {
            let p = frame.now.to_view(x, y);
            canvas.stroke_circle(
                p,
                upp * (5.0 + 5.0 * pulse),
                upp,
                Color::rgba(0.5, 1.0, 0.8, 0.55 * (1.0 - pulse)),
            );
            canvas.transformed(
                Affine2::from_angle_translation(std::f32::consts::FRAC_PI_4, p),
                |c| {
                    let s = upp * 7.0;
                    c.fill_rect(
                        Rect::new(-0.5 * s, -0.5 * s, s, s),
                        Color::rgba(0.6, 1.0, 0.85, 0.9),
                    );
                },
            );
        }
    }

    pub fn draw_bodies(&self, canvas: &mut Canvas, sim: &NBodySystem, frame: &FrameView, upp: f32) {
        for (index, body) in sim.bodies().iter().enumerate() {
            let p = frame.now.to_view(body.x, body.y);
            let radius = Self::draw_radius(body, frame.now.zoom());
            let phase = (index as f32) * 2.4;

            if body.kind == BodyKind::BlackHole {
                self.draw_black_hole(canvas, p, radius, upp, phase);
            } else if body.shines() {
                self.draw_shining(
                    canvas,
                    p,
                    radius,
                    upp,
                    vivid(body.color),
                    phase,
                    matches!(body.kind, BodyKind::Star | BodyKind::Body),
                );
            } else if let Some((light, tint)) = try_light(sim, frame, body) {
                draw_lit(canvas, p, radius, upp, body.color, light, tint);
            } else {
                self.draw_shining(canvas, p, radius, upp, vivid(body.color), phase, false);
            }

            if self.show_velocity {
                let v =
                    frame.now.velocity_to_view(body.x, body.y, body.vx, body.vy) * self.arrow_scale;
                if v.length() > upp * 4.0 {
                    canvas.arrow(
                        p,
                        p + v,
                        upp * 1.5,
                        Color::rgba(
                            mix(body.color.x, 1.0, 0.4),
                            mix(body.color.y, 1.0, 0.4),
                            mix(body.color.z, 1.0, 0.4),
                            0.55,
                        ),
                        upp * 8.0,
                    );
                }
            }
        }

        if self.show_centre_of_mass {
            draw_centre_of_mass(canvas, sim, frame, upp);
        }
    }

    fn draw_shining(
        &self,
        canvas: &mut Canvas,
        p: Vec2,
        radius: f32,
        upp: f32,
        c: Vec3,
        phase: f32,
        spikes: bool,
    ) {
        let breath = 1.0 + 0.06 * (self.time * 1.7 + phase).sin();

        canvas.blended(BlendMode::Additive, |glow| {
            const LAYERS: usize = 8;
            for i in (1..=LAYERS).rev() {
                let t = (i as f32) / (LAYERS as f32);
                glow.circle(
                    p,
                    radius * (1.0 + 4.2 * t * t) * breath,
                    Color::rgba(c.x, c.y, c.z, 0.04 + 0.04 * (1.0 - t)),
                );
            }
        });

        for k in 0..3 {
            let s = (self.time * 0.22 + phase * 0.13 + (k as f32) / 3.0).rem_euclid(1.0);
            canvas.stroke_circle(
                p,
                radius * (1.15 + 3.6 * s),
                upp.max(radius * 0.05),
                Color::rgba(c.x, c.y, c.z, 0.32 * (1.0 - s) * (1.0 - s)),
            );
        }

        if spikes {
            let turn = 0.25 + 0.05 * (self.time * 0.3 + phase).sin();
            let length = radius * (7.0 + (self.time * 2.3 + phase).sin());
            for k in 0..4 {
                let a = turn + (k as f32) * std::f32::consts::FRAC_PI_2;
                let dir = Vec2::new(a.cos(), a.sin());
                canvas.line(
                    p + dir * radius * 0.9,
                    p + dir * length * 0.35,
                    upp.max(radius * 0.16),
                    Color::rgba(
                        mix(c.x, 1.0, 0.6),
                        mix(c.y, 1.0, 0.6),
                        mix(c.z, 1.0, 0.6),
                        0.5,
                    ),
                );
                canvas.line(
                    p + dir * length * 0.35,
                    p + dir * length * 0.65,
                    (upp * 0.8).max(radius * 0.09),
                    Color::rgba(c.x, c.y, c.z, 0.3),
                );
                canvas.line(
                    p + dir * length * 0.65,
                    p + dir * length,
                    (upp * 0.6).max(radius * 0.05),
                    Color::rgba(c.x, c.y, c.z, 0.13),
                );
            }
        }

        canvas.circle(p, radius * 1.08, Color::rgba(c.x, c.y, c.z, 1.0));
        canvas.circle(
            p,
            radius * 0.8,
            Color::rgba(
                mix(c.x, 1.0, 0.6),
                mix(c.y, 1.0, 0.6),
                mix(c.z, 1.0, 0.6),
                1.0,
            ),
        );
        canvas.circle(p, radius * 0.5, Color::WHITE);
    }

    fn draw_black_hole(&self, canvas: &mut Canvas, p: Vec2, radius: f32, upp: f32, phase: f32) {
        const GLOW: usize = 6;
        for i in (1..=GLOW).rev() {
            let t = (i as f32) / (GLOW as f32);
            canvas.circle(
                p,
                radius * (2.0 + 7.0 * t * t),
                Color::rgba(1.0, 0.45 + 0.2 * (1.0 - t), 0.12, 0.03 + 0.03 * (1.0 - t)),
            );
        }

        const RINGS: usize = 12;
        for k in 0..RINGS {
            let t = (k as f32) / ((RINGS - 1) as f32);
            let r = radius * (1.9 + 3.6 * t);
            let colour = Vec3::new(1.0, mix(0.92, 0.22, t), mix(0.7, 0.05, t.sqrt()));
            let shimmer =
                0.75 + 0.25 * (self.time * (3.0 - 2.0 * t) + (k as f32) * 1.3 + phase).sin();
            canvas.stroke_circle(
                p,
                r,
                radius * 0.26,
                Color::rgba(colour.x, colour.y, colour.z, (0.5 - 0.38 * t) * shimmer),
            );
        }

        for k in 0..14 {
            let t = ((k as f32) * 0.618).rem_euclid(1.0);
            let r = radius * (1.9 + 3.4 * t);
            let a = phase + (k as f32) * 2.1 + self.time * 2.4 / (1.0 + 2.0 * t).powf(1.5);
            let at = p + Vec2::new(a.cos(), a.sin()) * r;
            canvas.circle(
                at,
                radius * 0.28,
                Color::rgba(1.0, mix(1.0, 0.5, t), mix(0.85, 0.2, t), 0.6),
            );
        }

        canvas.circle(p, radius * 1.5, Color::BLACK);
        canvas.stroke_circle(
            p,
            radius * 1.56,
            (upp * 1.4).max(radius * 0.1),
            Color::rgba(1.0, 0.95, 0.85, 1.0),
        );
    }
}

fn draw_lit(canvas: &mut Canvas, p: Vec2, radius: f32, upp: f32, c: Vec4, light: Vec2, tint: Vec3) {
    canvas.circle(p, radius * 1.9, Color::rgba(c.x, c.y, c.z, 0.07));
    canvas.circle(p, radius * 1.35, Color::rgba(c.x, c.y, c.z, 0.10));
    canvas.circle(
        p,
        radius,
        Color::rgba(c.x * 0.07, c.y * 0.07, c.z * 0.10, 1.0),
    );

    const STEPS: usize = 7;
    for i in 1..=STEPS {
        let t = (i as f32) / (STEPS as f32);
        let lean = 0.08 + 0.56 * t;
        let lit = 0.2 + 0.8 * t * t;
        canvas.circle(
            p + light * (radius * lean),
            radius * (1.0 - lean),
            Color::rgba(
                (c.x * tint.x * lit * 1.2).min(1.0),
                (c.y * tint.y * lit * 1.2).min(1.0),
                (c.z * tint.z * lit * 1.2).min(1.0),
                0.5,
            ),
        );
    }

    canvas.circle(
        p + light * (radius * 0.62),
        radius * 0.16,
        Color::rgba(1.0, 1.0, 1.0, 0.55),
    );
    canvas.stroke_circle(
        p,
        radius * 1.04,
        (upp * 0.8).max(radius * 0.05),
        Color::rgba(
            mix(c.x, 1.0, 0.5),
            mix(c.y, 1.0, 0.5),
            mix(c.z, 1.0, 0.5),
            0.45,
        ),
    );
}

fn try_light(sim: &NBodySystem, frame: &FrameView, body: &Body) -> Option<(Vec2, Vec3)> {
    let mut lx = 0.0;
    let mut ly = 0.0;
    let mut total = 0.0;
    let mut colour = Vec3::ZERO;
    for star in sim.bodies() {
        if star.luminosity <= 0.0 || star.id == body.id {
            continue;
        }
        let dx = star.x - body.x;
        let dy = star.y - body.y;
        let d2 = dx * dx + dy * dy;
        if !(d2 > 0.0) {
            continue;
        }
        let flux = star.luminosity / d2;
        let d = d2.sqrt();
        lx += flux * dx / d;
        ly += flux * dy / d;
        total += flux;
        colour += Vec3::new(star.color.x, star.color.y, star.color.z) * (flux as f32);
    }
    if !(total > 0.0) {
        return None;
    }
    let turned = frame.now.turn(lx / total, ly / total);
    let direction = if turned.length_squared() > 1e-12 {
        turned.normalize() * (turned.length() * 1.5).min(1.0)
    } else {
        Vec2::ZERO
    };
    let tint = Vec3::ONE.lerp(colour / (total as f32), 0.5) * 1.25;
    Some((direction, tint))
}

fn draw_centre_of_mass(canvas: &mut Canvas, sim: &NBodySystem, frame: &FrameView, upp: f32) {
    let mut m = 0.0;
    let mut x = 0.0;
    let mut y = 0.0;
    for b in sim.bodies() {
        m += b.mass;
        x += b.mass * b.x;
        y += b.mass * b.y;
    }
    if m <= 0.0 {
        return;
    }
    let p = frame.now.to_view(x / m, y / m);
    let col = Color::rgba(1.0, 1.0, 1.0, 0.4);
    let arm = upp * 7.0;
    canvas.stroke_circle(p, arm * 0.6, upp * 1.2, col);
    canvas.cross(p, arm * 2.0, upp * 1.2, col);
}

pub fn vivid(c: Vec4) -> Vec3 {
    let grey = (c.x + c.y + c.z) / 3.0;
    Vec3::new(
        grey + (c.x - grey) * 1.7,
        grey + (c.y - grey) * 1.7,
        grey + (c.z - grey) * 1.7,
    )
    .clamp(Vec3::ZERO, Vec3::ONE)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
