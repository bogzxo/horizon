use std::collections::VecDeque;

use horizon::prelude::Vec4;
use web_time::Instant;

use crate::history::History;
use crate::presets::{Preset, create_preset, preset_info};
use crate::scenario::ScenarioData;
use crate::units::{Body, BodyKind, UnitSystem};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Integrator {
    #[default]
    Regularized,
    Yoshida4,
    VelocityVerlet,
}

impl Integrator {
    pub fn next(self) -> Self {
        match self {
            Self::Regularized => Self::Yoshida4,
            Self::Yoshida4 => Self::VelocityVerlet,
            Self::VelocityVerlet => Self::Regularized,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Regularized => "Regularized",
            Self::Yoshida4 => "Yoshida4",
            Self::VelocityVerlet => "VelocityVerlet",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let s = text.trim();
        if s.eq_ignore_ascii_case("Regularized") {
            Some(Self::Regularized)
        } else if s.eq_ignore_ascii_case("Yoshida4") {
            Some(Self::Yoshida4)
        } else if s.eq_ignore_ascii_case("VelocityVerlet") {
            Some(Self::VelocityVerlet)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollisionMode {
    #[default]
    None,
    Merge,
    Bounce,
}

impl CollisionMode {
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::Merge,
            Self::Merge => Self::Bounce,
            Self::Bounce => Self::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Merge => "Merge",
            Self::Bounce => "Bounce",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let s = text.trim();
        if s.eq_ignore_ascii_case("None") {
            Some(Self::None)
        } else if s.eq_ignore_ascii_case("Merge") {
            Some(Self::Merge)
        } else if s.eq_ignore_ascii_case("Bounce") {
            Some(Self::Bounce)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimEventKind {
    Merge,
    Bounce,
    Escape,
}

#[derive(Clone, Debug)]
pub struct SimEvent {
    pub kind: SimEventKind,
    pub time: f64,
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub a: String,
    pub b: String,
    pub speed: f64,
}

const CLASSIC_ETA: f64 = 0.001;
const REGULAR_ETA: f64 = 0.005;
const PREDICT_ETA: f64 = 0.06;
const SAMPLE_ETA: f64 = 0.02;
const BUDGET_MS: f64 = 6.0;
const MAX_STEPS_PER_UPDATE: usize = 200_000;

const YOSHIDA6: [f64; 7] = [
    0.784513610477560,
    0.235573213359357,
    -1.17767998417887,
    1.31518632068391,
    -1.17767998417887,
    0.235573213359357,
    0.784513610477560,
];

fn yoshida4_weights() -> (f64, f64) {
    let c = 2.0_f64.cbrt();
    (1.0 / (2.0 - c), -c / (2.0 - c))
}

/// Planar Newtonian N-body solver (G = 1, unsoftened) with Mikkola-Aarseth time-transformed
/// regularized 6th-order leapfrog, Yoshida 4th-order, and Velocity Verlet integrators.
pub struct NBodySystem {
    bodies: Vec<Body>,
    next_body_id: u64,
    quiet: bool,
    ax: Vec<f64>,
    ay: Vec<f64>,
    gx: Vec<f64>,
    gy: Vec<f64>,
    omega: f64,
    tau: f64,
    forces_current: bool,
    w: f64,
    h: f64,
    eta: f64,
    carry: f64,
    last_sample: f64,
    seed: u64,

    pub current_preset: Preset,
    pub units: Option<UnitSystem>,
    pub history: History,
    pub events: VecDeque<SimEvent>,
    pub time: f64,
    pub paused: bool,
    pub reset_count: i32,
    pub integrator: Integrator,
    pub collisions: CollisionMode,
    pub energy: f64,
    pub initial_energy: f64,
    pub angular_momentum: f64,
    pub initial_angular_momentum: f64,
    pub merge_count: i32,
    pub rebaselines: i32,
    pub last_steps: usize,
    pub last_step_dt: f64,
    pub speed_limited: bool,
    time_scale: f64,
}

impl NBodySystem {
    pub fn new(preset: Preset) -> Self {
        let mut sys = Self {
            bodies: Vec::new(),
            next_body_id: 1,
            quiet: false,
            ax: Vec::new(),
            ay: Vec::new(),
            gx: Vec::new(),
            gy: Vec::new(),
            omega: 0.0,
            tau: f64::INFINITY,
            forces_current: false,
            w: 0.0,
            h: 0.0,
            eta: REGULAR_ETA,
            carry: 0.0,
            last_sample: f64::NEG_INFINITY,
            seed: 1,
            current_preset: preset,
            units: None,
            history: History::new(),
            events: VecDeque::new(),
            time: 0.0,
            paused: false,
            reset_count: 0,
            integrator: Integrator::Regularized,
            collisions: CollisionMode::None,
            energy: 0.0,
            initial_energy: 0.0,
            angular_momentum: 0.0,
            initial_angular_momentum: 0.0,
            merge_count: 0,
            rebaselines: 0,
            last_steps: 0,
            last_step_dt: 0.0,
            speed_limited: false,
            time_scale: 1.0,
        };
        sys.reset(preset);
        sys
    }

    fn clone_for_prediction(&self) -> Self {
        Self {
            bodies: self.bodies.clone(),
            next_body_id: self.next_body_id,
            quiet: true,
            ax: Vec::new(),
            ay: Vec::new(),
            gx: Vec::new(),
            gy: Vec::new(),
            omega: 0.0,
            tau: f64::INFINITY,
            forces_current: false,
            w: 0.0,
            h: 0.0,
            eta: PREDICT_ETA,
            carry: 0.0,
            last_sample: f64::NEG_INFINITY,
            seed: self.seed,
            current_preset: self.current_preset,
            units: self.units,
            history: History::new(),
            events: VecDeque::new(),
            time: 0.0,
            paused: false,
            reset_count: self.reset_count,
            integrator: self.integrator,
            collisions: self.collisions,
            energy: 0.0,
            initial_energy: 0.0,
            angular_momentum: 0.0,
            initial_angular_momentum: 0.0,
            merge_count: 0,
            rebaselines: 0,
            last_steps: 0,
            last_step_dt: 0.0,
            speed_limited: false,
            time_scale: self.time_scale,
        }
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    pub fn energy_drift(&self) -> f64 {
        if self.initial_energy == 0.0 {
            0.0
        } else {
            (self.energy - self.initial_energy) / self.initial_energy.abs()
        }
    }

    pub fn time_scale(&self) -> f64 {
        self.time_scale
    }

    pub fn set_time_scale(&mut self, value: f64) {
        self.time_scale = value.clamp(1.0 / 64.0, 1024.0);
    }

    pub fn reset_current(&mut self) {
        self.reset(self.current_preset);
    }

    pub fn reset(&mut self, preset: Preset) {
        self.current_preset = preset;
        self.units = preset_info(preset).units;
        self.seed = if preset == Preset::Chaotic {
            0x3B0D_91A7
        } else {
            1
        };
        let mut next_id = || {
            let id = self.next_body_id;
            self.next_body_id += 1;
            id
        };
        self.bodies = create_preset(preset, &mut next_id, self.seed);
        self.recentre();
        self.begin();
    }

    pub fn load_scenario(&mut self, data: &ScenarioData) {
        self.bodies.clear();
        for d in &data.bodies {
            let id = self.next_body_id;
            self.next_body_id += 1;
            let color = Vec4::new(d.color[0], d.color[1], d.color[2], d.color[3]);
            let mut body = Body::new(id, d.name.clone(), d.mass, color);
            body.x = d.x;
            body.y = d.y;
            body.vx = d.vx;
            body.vy = d.vy;
            body.radius = if d.radius > 0.0 {
                d.radius
            } else {
                Body::default_radius(d.mass)
            };
            body.kind = BodyKind::parse(&d.kind).unwrap_or(BodyKind::Body);
            body.luminosity = d.luminosity.max(0.0);
            self.bodies.push(body);
        }
        if let Some(i) = Integrator::parse(&data.integrator) {
            self.integrator = i;
        }
        if let Some(c) = CollisionMode::parse(&data.collisions) {
            self.collisions = c;
        }
        self.units = UnitSystem::named(&data.units);
        self.set_time_scale(data.time_scale);
        self.begin();
    }

    fn begin(&mut self) {
        self.time = 0.0;
        self.carry = 0.0;
        self.last_sample = f64::NEG_INFINITY;
        self.merge_count = 0;
        self.rebaselines = 0;
        self.reset_count += 1;
        self.history.clear();
        self.events.clear();
        for b in &mut self.bodies {
            b.prev_x = b.x;
            b.prev_y = b.y;
            b.escaped = false;
            b.escape_speed = 0.0;
        }
        self.rebaseline();
    }

    fn recentre(&mut self) {
        let mut mt = 0.0;
        let mut cx = 0.0;
        let mut cy = 0.0;
        let mut px = 0.0;
        let mut py = 0.0;
        for b in &self.bodies {
            mt += b.mass;
            cx += b.mass * b.x;
            cy += b.mass * b.y;
            px += b.mass * b.vx;
            py += b.mass * b.vy;
        }
        if mt <= 0.0 {
            return;
        }
        cx /= mt;
        cy /= mt;
        px /= mt;
        py /= mt;
        for b in &mut self.bodies {
            b.x -= cx;
            b.y -= cy;
            b.vx -= px;
            b.vy -= py;
            b.prev_x = b.x;
            b.prev_y = b.y;
        }
    }

    pub fn center_of_mass_frame(&mut self) {
        self.recentre();
        self.history.clear();
        self.last_sample = f64::NEG_INFINITY;
        self.rebaseline();
    }

    pub fn reverse_time(&mut self) {
        for b in &mut self.bodies {
            b.vx = -b.vx;
            b.vy = -b.vy;
        }
        self.forces_current = false;
    }

    fn rebaseline(&mut self) {
        self.retune(REGULAR_ETA);
        self.energy = self.compute_energy();
        self.initial_energy = self.energy;
        self.angular_momentum = self.compute_angular_momentum();
        self.initial_angular_momentum = self.angular_momentum;
    }

    fn resize_scratch(&mut self) {
        let n = self.bodies.len();
        if self.ax.len() == n {
            return;
        }
        self.ax.resize(n, 0.0);
        self.ay.resize(n, 0.0);
        self.gx.resize(n, 0.0);
        self.gy.resize(n, 0.0);
    }

    pub fn add_body(&mut self, x: f64, y: f64, vx: f64, vy: f64, mass: f64) -> u64 {
        let body = self.make_body(x, y, vx, vy, mass);
        let id = body.id;
        self.bodies.push(body);
        self.structure();
        id
    }

    fn make_body(&mut self, x: f64, y: f64, vx: f64, vy: f64, mass: f64) -> Body {
        let cols = [
            Vec4::new(1.0, 0.42, 0.12, 1.0),
            Vec4::new(0.95, 0.9, 0.25, 1.0),
            Vec4::new(0.3, 0.7, 1.0, 1.0),
            Vec4::new(0.2, 0.85, 0.6, 1.0),
            Vec4::new(0.95, 0.55, 0.8, 1.0),
            Vec4::new(0.9, 0.9, 0.95, 1.0),
        ];
        let id = self.next_body_id;
        self.next_body_id += 1;
        let name = self.free_name();
        let color = cols[self.bodies.len() % cols.len()];
        let mut body = Body::new(id, name, mass, color);
        body.x = x;
        body.y = y;
        body.vx = vx;
        body.vy = vy;
        body.prev_x = x;
        body.prev_y = y;
        if let Some(units) = self.units {
            let (kind, radius, luminosity, c) = units.classify(mass);
            body.kind = kind;
            body.radius = radius;
            body.luminosity = luminosity;
            body.color = c;
        }
        body
    }

    fn free_name(&self) -> String {
        for i in 0.. {
            let name = if i < 26 {
                ((b'A' + i as u8) as char).to_string()
            } else {
                format!("X{}", i - 25)
            };
            if !self.bodies.iter().any(|b| b.name == name) {
                return name;
            }
        }
        unreachable!()
    }

    pub fn remove_by_id(&mut self, id: u64) -> bool {
        if let Some(pos) = self.bodies.iter().position(|b| b.id == id) {
            self.bodies.remove(pos);
            self.structure();
            true
        } else {
            false
        }
    }

    pub fn body_by_id(&self, id: u64) -> Option<&Body> {
        self.bodies.iter().find(|b| b.id == id)
    }

    pub fn body_by_name(&self, name: &str) -> Option<&Body> {
        self.bodies
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
    }

    fn structure(&mut self) {
        self.reset_count += 1;
        self.rebaselines += 1;
        self.rebaseline();
    }

    pub fn step_once(&mut self) {
        let interval = self.time_scale / 60.0;
        self.advance(interval, true);
        self.measure();
    }

    pub fn update(&mut self, dt_seconds: f64) {
        if self.paused || dt_seconds <= 0.0 {
            return;
        }
        let asked = dt_seconds.min(0.1) * self.time_scale;
        self.carry += asked;
        let start = self.time;
        let steps = self.advance(self.carry, true);
        self.carry -= self.time - start;
        self.last_steps = steps;
        self.last_step_dt = if steps > 0 {
            (self.time - start) / (steps as f64)
        } else {
            0.0
        };
        self.speed_limited = self.carry > 0.25 * asked;
        if self.speed_limited {
            self.carry = 0.0;
        }
        self.measure();
    }

    pub fn run_to(&mut self, target_time: f64) {
        while target_time - self.time > 1e-12 * target_time.abs().max(1.0) {
            self.advance(target_time - self.time, false);
        }
        self.carry = 0.0;
        self.measure();
    }

    fn advance(&mut self, interval: f64, budget: bool) -> usize {
        let end = self.time + interval;
        let began = Instant::now();
        let mut steps = 0usize;
        while end - self.time > 1e-12 * end.abs().max(1.0) && steps < MAX_STEPS_PER_UPDATE {
            let whole = self.step(end - self.time);
            steps += 1;
            if !whole {
                break;
            }
            if budget && (steps & 15) == 0 && began.elapsed().as_secs_f64() * 1000.0 > BUDGET_MS {
                break;
            }
        }
        if self.bodies.len() < 2 && !self.quiet {
            self.sample(true);
        }
        steps
    }

    fn step(&mut self, room: f64) -> bool {
        self.resize_scratch();
        for b in &mut self.bodies {
            b.prev_x = b.x;
            b.prev_y = b.y;
        }

        let mut whole = true;
        let dt: f64;
        if self.integrator == Integrator::Regularized {
            if !(self.h > 0.0) || !(self.w > 0.0) || !self.w.is_finite() {
                self.retune(self.eta);
            }
            if self.h > 0.0 {
                let mut h = self.h;
                if h > room * self.w {
                    h = room * self.w;
                    whole = false;
                }
                let mut acc = 0.0;
                for part in YOSHIDA6 {
                    acc += self.leap(part * h);
                }
                dt = acc;
                self.forces_current = false;
            } else {
                dt = room;
                whole = false;
                self.drift(dt);
            }
        } else {
            if !self.forces_current {
                self.compute_accelerations();
            }
            let mut step_dt = CLASSIC_ETA * self.tau;
            if !(step_dt < room) {
                step_dt = room;
                whole = false;
            }
            dt = step_dt;
            if self.integrator == Integrator::Yoshida4 {
                let (w1, w0) = yoshida4_weights();
                self.verlet_step(dt * w1);
                self.verlet_step(dt * w0);
                self.verlet_step(dt * w1);
            } else {
                self.verlet_step(dt);
            }
        }

        self.time += dt;
        if self.collisions != CollisionMode::None {
            self.resolve_collisions();
        }
        if !self.quiet {
            self.sample(false);
        }
        whole
    }

    fn drift(&mut self, dt: f64) {
        for b in &mut self.bodies {
            b.x += dt * b.vx;
            b.y += dt * b.vy;
        }
        self.forces_current = false;
    }

    fn verlet_step(&mut self, dt: f64) {
        let n = self.bodies.len();
        for i in 0..n {
            let b = &mut self.bodies[i];
            b.vx += 0.5 * dt * self.ax[i];
            b.vy += 0.5 * dt * self.ay[i];
            b.x += dt * b.vx;
            b.y += dt * b.vy;
        }
        self.compute_accelerations();
        for i in 0..n {
            let b = &mut self.bodies[i];
            b.vx += 0.5 * dt * self.ax[i];
            b.vy += 0.5 * dt * self.ay[i];
        }
    }

    fn leap(&mut self, h: f64) -> f64 {
        let first = 0.5 * h / self.w;
        self.drift(first);

        self.compute_accelerations();
        let kick = h / self.omega;
        let mut work = 0.0;
        for (i, b) in self.bodies.iter_mut().enumerate() {
            let vx = b.vx + kick * self.ax[i];
            let vy = b.vy + kick * self.ay[i];
            work += self.gx[i] * (b.vx + vx) + self.gy[i] * (b.vy + vy);
            b.vx = vx;
            b.vy = vy;
        }
        self.w += 0.5 * kick * work;

        let second = 0.5 * h / self.w;
        self.drift(second);
        first + second
    }

    fn retune(&mut self, eta: f64) {
        self.eta = eta;
        self.compute_accelerations();
        self.w = self.omega;
        self.h =
            if self.bodies.len() >= 2 && self.omega > 0.0 && self.tau.is_finite() && self.tau > 0.0
            {
                eta * self.omega * self.tau
            } else {
                0.0
            };
    }

    fn sample(&mut self, force: bool) {
        if !force && self.time - self.last_sample < SAMPLE_ETA * self.tau {
            return;
        }
        self.history.record(self.time, &self.bodies);
        self.last_sample = self.time;
    }

    /// Run a coarse clone ahead to preview where a thrown body will travel.
    pub fn predict(
        &self,
        x: f64,
        y: f64,
        vx: f64,
        vy: f64,
        mass: f64,
        horizon: f64,
        max_steps: usize,
        mut on_step: impl FnMut(&[Body], &Body),
    ) {
        let mut ahead = self.clone_for_prediction();
        let probe = ahead.make_body(x, y, vx, vy, mass);
        let probe_id = probe.id;
        ahead.bodies.push(probe);
        ahead.retune(PREDICT_ETA);

        let end = ahead.time + horizon;
        for _ in 0..max_steps {
            if ahead.time >= end {
                break;
            }
            ahead.step(end - ahead.time);
            let Some(probe_ref) = ahead.bodies.iter().find(|b| b.id == probe_id) else {
                break;
            };
            on_step(&ahead.bodies, probe_ref);
        }
    }

    fn resolve_collisions(&mut self) {
        let mut merged = false;
        let mut touched = false;
        let mut i = 0usize;
        while i < self.bodies.len() {
            let mut j = i + 1;
            while j < self.bodies.len() {
                let rr = self.bodies[i].radius + self.bodies[j].radius;
                let dx = self.bodies[j].x - self.bodies[i].x;
                let dy = self.bodies[j].y - self.bodies[i].y;
                let d2 = dx * dx + dy * dy;

                let mut contact = d2 < rr * rr;
                if !contact && self.collisions == CollisionMode::Merge {
                    let sx = self.bodies[j].prev_x - self.bodies[i].prev_x;
                    let sy = self.bodies[j].prev_y - self.bodies[i].prev_y;
                    let mx = dx - sx;
                    let my = dy - sy;
                    let m2 = mx * mx + my * my;
                    if m2 > 0.0 {
                        let t = (-(sx * mx + sy * my) / m2).clamp(0.0, 1.0);
                        let cx = sx + t * mx;
                        let cy = sy + t * my;
                        contact = cx * cx + cy * cy < rr * rr;
                    }
                }
                if !contact {
                    j += 1;
                    continue;
                }

                let rvx = self.bodies[j].vx - self.bodies[i].vx;
                let rvy = self.bodies[j].vy - self.bodies[i].vy;
                let impact = (rvx * rvx + rvy * rvy).sqrt();
                touched = true;

                if self.collisions == CollisionMode::Merge {
                    let m = self.bodies[i].mass + self.bodies[j].mass;
                    let a_big = self.bodies[i].mass >= self.bodies[j].mass;
                    let (big_idx, small_idx) = if a_big { (i, j) } else { (j, i) };
                    let big_name = self.bodies[big_idx].name.clone();
                    let small_name = self.bodies[small_idx].name.clone();
                    let big_x = self.bodies[big_idx].x;
                    let big_y = self.bodies[big_idx].y;
                    let big_kind = self.bodies[big_idx].kind;
                    let big_color = self.bodies[big_idx].color;
                    let big_lum = self.bodies[big_idx].luminosity;
                    let big_mass = self.bodies[big_idx].mass;
                    let big_rad = self.bodies[big_idx].radius;
                    let small_lum = self.bodies[small_idx].luminosity;

                    self.emit(
                        SimEventKind::Merge,
                        big_x,
                        big_y,
                        rr,
                        big_name.clone(),
                        small_name,
                        impact,
                    );

                    let x = (self.bodies[i].mass * self.bodies[i].x
                        + self.bodies[j].mass * self.bodies[j].x)
                        / m;
                    let y = (self.bodies[i].mass * self.bodies[i].y
                        + self.bodies[j].mass * self.bodies[j].y)
                        / m;
                    let vx = (self.bodies[i].mass * self.bodies[i].vx
                        + self.bodies[j].mass * self.bodies[j].vx)
                        / m;
                    let vy = (self.bodies[i].mass * self.bodies[i].vy
                        + self.bodies[j].mass * self.bodies[j].vy)
                        / m;
                    let radius = if big_kind == BodyKind::BlackHole {
                        big_rad * m / big_mass
                    } else {
                        let ra = self.bodies[i].radius;
                        let rb = self.bodies[j].radius;
                        (ra * ra * ra + rb * rb * rb).cbrt()
                    };

                    let a = &mut self.bodies[i];
                    a.name = big_name;
                    a.kind = big_kind;
                    a.color = big_color;
                    a.luminosity = big_lum
                        + if big_kind == BodyKind::BlackHole {
                            0.0
                        } else {
                            small_lum
                        };
                    a.x = x;
                    a.prev_x = x;
                    a.y = y;
                    a.prev_y = y;
                    a.vx = vx;
                    a.vy = vy;
                    a.mass = m;
                    a.radius = radius;
                    a.escaped = false;

                    self.bodies.remove(j);
                    self.merge_count += 1;
                    merged = true;
                    continue;
                } else {
                    let d = d2.sqrt();
                    let (nx, ny) = if d > 1e-300 {
                        (dx / d, dy / d)
                    } else {
                        (1.0, 0.0)
                    };
                    let vn = rvx * nx + rvy * ny;
                    if vn < 0.0 {
                        let ex = (self.bodies[i].x + self.bodies[j].x) * 0.5;
                        let ey = (self.bodies[i].y + self.bodies[j].y) * 0.5;
                        let na = self.bodies[i].name.clone();
                        let nb = self.bodies[j].name.clone();
                        self.emit(SimEventKind::Bounce, ex, ey, rr, na, nb, impact);
                        let mt = self.bodies[i].mass + self.bodies[j].mass;
                        let k = 2.0 * vn / mt;
                        let mi = self.bodies[i].mass;
                        let mj = self.bodies[j].mass;
                        self.bodies[i].vx += k * mj * nx;
                        self.bodies[i].vy += k * mj * ny;
                        self.bodies[j].vx -= k * mi * nx;
                        self.bodies[j].vy -= k * mi * ny;
                    }
                    let push = rr - d;
                    let mt = self.bodies[i].mass + self.bodies[j].mass;
                    let mi = self.bodies[i].mass;
                    let mj = self.bodies[j].mass;
                    self.bodies[i].x -= nx * push * mj / mt;
                    self.bodies[i].y -= ny * push * mj / mt;
                    self.bodies[j].x += nx * push * mi / mt;
                    self.bodies[j].y += ny * push * mi / mt;
                    j += 1;
                }
            }
            i += 1;
        }

        if merged {
            self.structure();
        } else if touched {
            self.retune(self.eta);
        }
    }

    fn emit(
        &mut self,
        kind: SimEventKind,
        x: f64,
        y: f64,
        size: f64,
        a: String,
        b: String,
        speed: f64,
    ) {
        if !self.quiet && self.events.len() < 256 {
            self.events.push_back(SimEvent {
                kind,
                time: self.time,
                x,
                y,
                size,
                a,
                b,
                speed,
            });
        }
    }

    fn compute_accelerations(&mut self) {
        let n = self.bodies.len();
        self.resize_scratch();
        self.ax.fill(0.0);
        self.ay.fill(0.0);
        self.gx.fill(0.0);
        self.gy.fill(0.0);

        let mut omega = 0.0;
        let mut tau2 = f64::INFINITY;
        for i in 0..n {
            let ax_pos = self.bodies[i].x;
            let ay_pos = self.bodies[i].y;
            let am = self.bodies[i].mass;
            for j in (i + 1)..n {
                let dx = self.bodies[j].x - ax_pos;
                let dy = self.bodies[j].y - ay_pos;
                let d2 = dx * dx + dy * dy;
                if !(d2 > 0.0) {
                    continue;
                }
                let d = d2.sqrt();
                let inv = 1.0 / (d2 * d);
                let bm = self.bodies[j].mass;
                self.ax[i] += bm * dx * inv;
                self.ay[i] += bm * dy * inv;
                self.ax[j] -= am * dx * inv;
                self.ay[j] -= am * dy * inv;

                omega += 1.0 / d;
                self.gx[i] += dx * inv;
                self.gy[i] += dy * inv;
                self.gx[j] -= dx * inv;
                self.gy[j] -= dy * inv;

                let pair = am + bm;
                if pair > 0.0 {
                    tau2 = tau2.min(d2 * d / pair);
                }
            }
        }
        self.omega = omega;
        self.tau = tau2.sqrt();
        self.forces_current = true;
    }

    fn compute_energy(&self) -> f64 {
        let mut e = 0.0;
        let n = self.bodies.len();
        for i in 0..n {
            let b = &self.bodies[i];
            e += 0.5 * b.mass * (b.vx * b.vx + b.vy * b.vy);
            for j in (i + 1)..n {
                let o = &self.bodies[j];
                let dx = o.x - b.x;
                let dy = o.y - b.y;
                let d2 = dx * dx + dy * dy;
                if d2 > 0.0 {
                    e -= b.mass * o.mass / d2.sqrt();
                }
            }
        }
        e
    }

    fn compute_angular_momentum(&self) -> f64 {
        self.bodies
            .iter()
            .map(|b| b.mass * (b.x * b.vy - b.y * b.vx))
            .sum()
    }

    fn measure(&mut self) {
        self.compute_accelerations();
        self.energy = self.compute_energy();
        self.angular_momentum = self.compute_angular_momentum();

        if self.integrator == Integrator::Regularized
            && self.h > 0.0
            && self.omega > 0.0
            && self.tau.is_finite()
            && self.tau > 0.0
        {
            let ratio = self.h / self.omega / self.tau;
            if !(ratio < 2.0 * self.eta) || !(ratio > 0.5 * self.eta) {
                self.retune(self.eta);
            }
        }

        self.find_escapes();
    }

    fn find_escapes(&mut self) {
        let n = self.bodies.len();
        if n < 3 {
            for b in &mut self.bodies {
                b.escaped = false;
            }
            return;
        }

        let mut total = 0.0;
        let mut tx = 0.0;
        let mut ty = 0.0;
        let mut tvx = 0.0;
        let mut tvy = 0.0;
        for b in &self.bodies {
            total += b.mass;
            tx += b.mass * b.x;
            ty += b.mass * b.y;
            tvx += b.mass * b.vx;
            tvy += b.mass * b.vy;
        }

        let mut newly_escaped: Vec<(usize, f64)> = Vec::new();
        for i in 0..n {
            let b = &self.bodies[i];
            let rest = total - b.mass;
            if !(rest > b.mass) {
                newly_escaped.push((i, -1.0));
                continue;
            }

            let cx = (tx - b.mass * b.x) / rest;
            let cy = (ty - b.mass * b.y) / rest;
            let cvx = (tvx - b.mass * b.vx) / rest;
            let cvy = (tvy - b.mass * b.vy) / rest;
            let mut spread = 0.0;
            let mut potential = 0.0;
            let mut leaving = true;
            for (j, o) in self.bodies.iter().enumerate() {
                if j == i {
                    continue;
                }
                let ox = o.x - cx;
                let oy = o.y - cy;
                spread += o.mass * (ox * ox + oy * oy);

                let dx = b.x - o.x;
                let dy = b.y - o.y;
                let dvx = b.vx - o.vx;
                let dvy = b.vy - o.vy;
                let d = (dx * dx + dy * dy).sqrt();
                if !(d > 0.0) {
                    leaving = false;
                    break;
                }
                potential += o.mass / d;
                let apart = dx * dvx + dy * dvy > 0.0;
                let unbound = 0.5 * (dvx * dvx + dvy * dvy) - (b.mass + o.mass) / d > 0.0;
                leaving = apart && unbound;
                if !leaving {
                    break;
                }
            }
            spread = (spread / rest).sqrt();

            let rx = b.x - cx;
            let ry = b.y - cy;
            let rvx = b.vx - cvx;
            let rvy = b.vy - cvy;
            let r = (rx * rx + ry * ry).sqrt();
            let energy = 0.5 * (rvx * rvx + rvy * rvy) - (1.0 + b.mass / rest) * potential;
            let escaped = leaving && energy > 0.0 && r > 4.0 * spread && rx * rvx + ry * rvy > 0.0;

            if escaped {
                newly_escaped.push((i, (2.0 * energy).sqrt()));
            } else if energy <= 0.0 {
                newly_escaped.push((i, -1.0));
            }
        }

        for (i, esc_speed) in newly_escaped {
            if esc_speed >= 0.0 {
                let was = self.bodies[i].escaped;
                self.bodies[i].escape_speed = esc_speed;
                self.bodies[i].escaped = true;
                if !was {
                    let b = &self.bodies[i];
                    let (x, y, rad, name) = (b.x, b.y, b.radius, b.name.clone());
                    self.emit(
                        SimEventKind::Escape,
                        x,
                        y,
                        rad,
                        name,
                        String::new(),
                        esc_speed,
                    );
                }
            } else {
                self.bodies[i].escaped = false;
            }
        }
    }

    #[allow(dead_code)]
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        if self.bodies.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mut min_x = f64::MAX;
        let mut min_y = f64::MAX;
        let mut max_x = f64::MIN;
        let mut max_y = f64::MIN;
        for b in &self.bodies {
            min_x = min_x.min(b.x);
            max_x = max_x.max(b.x);
            min_y = min_y.min(b.y);
            max_y = max_y.max(b.y);
        }
        (min_x, min_y, max_x, max_y)
    }
}
