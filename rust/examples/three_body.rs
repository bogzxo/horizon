//! Planar Three-Body problem simulator: Rust port of `horizon/samples/ThreeBody`.
//!
//! Uses `Scene2D` with a 120 Hz fixed simulation step, Mikkola-Aarseth regularized
//! 6th-order / Yoshida 4th-order / Velocity Verlet integrators, 10 classic & real
//! solar/galactic presets, inertial/follow/turning reference frames, warped potential
//! grid, glowing trails with `BlendMode::Additive`, and the full Horizon.UI HUD.
//!
//! Host `Pipeline2D` bloom (`BloomParams2D::new(0.6, 0.8)` with 7 passes) and
//! `HORIZON_SCREENSHOT` / `--shot` / `--after` / `--quit-after` / `P` screenshot
//! capture are wired through [`horizon::CaptureOptions`] and
//! [`SceneCommands::capture_screenshot`].

#[path = "three_body/history.rs"]
mod history;
#[path = "three_body/hud.rs"]
mod hud;
#[path = "three_body/nbody.rs"]
mod nbody;
#[path = "three_body/orbits.rs"]
mod orbits;
#[path = "three_body/presets.rs"]
mod presets;
#[path = "three_body/rendering.rs"]
mod rendering;
#[path = "three_body/scenario.rs"]
mod scenario;
#[path = "three_body/self_check.rs"]
mod self_check;
#[path = "three_body/units.rs"]
mod units;

use horizon::CaptureOptions;
use horizon::prelude::*;
use horizon::presentation::BloomParams2D;
use horizon::ui::Ui;
use hud::{Hud, HudAction, MAX_SPEED_LOG2, MIN_SPEED_LOG2, NameLabels};
use nbody::{CollisionMode, NBodySystem};
use orbits::parent_index;
use presets::{Preset, all_presets, parse_preset, preset_info};
use rendering::{BodyRenderer, CameraFit, Effects, FrameKind, FrameView};
use scenario::{list_scenarios, load_named_scenario, save_scenario};

const PAN_THRESHOLD_PIXELS: f32 = 6.0;
const HUD_WIDTH_PIXELS: f32 = 330.0;

#[derive(Clone, Debug, Default)]
struct Options {
    verify: bool,
    preset: Option<Preset>,
    speed: Option<f64>,
    turning: bool,
    follow: Option<String>,
    select: Option<String>,
    span: Option<f64>,
    merge: bool,
}

impl Options {
    fn from_args() -> Self {
        let mut opts = Self::default();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let mut i = 0usize;
            while i < args.len() {
                match args[i].as_str() {
                    "--verify" => opts.verify = true,
                    "--preset" if i + 1 < args.len() => {
                        opts.preset = parse_preset(&args[i + 1]);
                        i += 1;
                    }
                    "--speed" if i + 1 < args.len() => {
                        if let Ok(v) = args[i + 1].parse::<f64>() {
                            opts.speed = Some(v);
                        }
                        i += 1;
                    }
                    "--span" if i + 1 < args.len() => {
                        if let Ok(v) = args[i + 1].parse::<f64>() {
                            opts.span = Some(v);
                        }
                        i += 1;
                    }
                    "--follow" if i + 1 < args.len() => {
                        opts.follow = Some(args[i + 1].clone());
                        i += 1;
                    }
                    "--select" if i + 1 < args.len() => {
                        opts.select = Some(args[i + 1].clone());
                        i += 1;
                    }
                    "--turning" => opts.turning = true,
                    "--merge" => opts.merge = true,
                    _ => {}
                }
                i += 1;
            }
        }
        opts
    }

    fn build_capture(&self) -> CaptureOptions {
        let mut capture = CaptureOptions::from_env();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let args: Vec<String> = std::env::args().skip(1).collect();
            capture = capture.with_args(&args);
        }
        capture
    }
}

struct ThreeBodyApp {
    sim: NBodySystem,
    bodies: BodyRenderer,
    frame: FrameView,
    fit: CameraFit,
    effects: Effects,
    labels: NameLabels,
    hud: Option<Hud>,

    pending_preset: Option<Preset>,
    pending_reset: bool,
    pending_pause: bool,
    pending_frame: bool,
    pending_collisions: bool,
    pending_speed: Option<f64>,

    manual_camera: bool,
    manual_x: f64,
    manual_y: f64,
    manual_span: f64,

    selected_id: Option<u64>,
    press_screen: Vec2,

    placing: bool,
    place_start: Vec2,
    place_now: Vec2,
    throw_mass: f64,
    predicted: Vec<Vec2>,

    right_down: bool,
    middle_down: bool,
    panning: bool,
    right_start_screen: Vec2,

    jumped: bool,
    shot_count: u32,
    options: Options,

    scenario_names: Option<Vec<String>>,
    scenario_status: String,
    loaded: Option<scenario::ScenarioData>,
    save_count: u32,
}

impl ThreeBodyApp {
    fn new(options: Options) -> Self {
        let initial_preset = options.preset.unwrap_or(Preset::FigureEight);
        Self {
            sim: NBodySystem::new(initial_preset),
            bodies: BodyRenderer::new(),
            frame: FrameView::default(),
            fit: CameraFit::default(),
            effects: Effects::default(),
            labels: NameLabels::new(),
            hud: None,
            pending_preset: Some(initial_preset),
            pending_reset: false,
            pending_pause: false,
            pending_frame: false,
            pending_collisions: false,
            pending_speed: None,
            manual_camera: false,
            manual_x: 0.0,
            manual_y: 0.0,
            manual_span: 4.0,
            selected_id: None,
            press_screen: Vec2::ZERO,
            placing: false,
            place_start: Vec2::ZERO,
            place_now: Vec2::ZERO,
            throw_mass: 1.0,
            predicted: Vec::new(),
            right_down: false,
            middle_down: false,
            panning: false,
            right_start_screen: Vec2::ZERO,
            jumped: true,
            shot_count: 0,
            options,
            scenario_names: None,
            scenario_status: String::new(),
            loaded: None,
            save_count: 0,
        }
    }

    fn selected_id(&self) -> Option<u64> {
        self.selected_id
            .filter(|&id| self.sim.body_by_id(id).is_some())
    }

    fn jump(&mut self) {
        self.fit.snap();
        self.jumped = true;
    }

    fn start_preset(&mut self, preset: Preset) {
        self.loaded = None;
        self.scenario_status.clear();
        self.sim.reset(preset);
        let info = preset_info(preset);
        self.sim
            .set_time_scale(self.options.speed.take().unwrap_or(info.time_scale));
        self.sim.collisions = if self.options.merge {
            CollisionMode::Merge
        } else {
            CollisionMode::None
        };
        self.options.merge = false;
        self.frame.kind = FrameKind::Inertial;
        self.frame.focus_id = None;
        self.selected_id = None;
        self.bodies.show_lagrange = false;
        self.manual_camera = false;
        self.effects.clear();
        if let Some(hud) = &mut self.hud {
            hud.clear_log();
        }

        self.throw_mass = self
            .sim
            .bodies()
            .iter()
            .map(|b| b.mass)
            .fold(f64::MAX, f64::min);
        if self.throw_mass == f64::MAX {
            self.throw_mass = 1.0;
        }

        if let Some(sel) = self.options.select.take()
            && let Some(b) = self.sim.body_by_name(&sel)
        {
            self.selected_id = Some(b.id);
        }
        if let Some(fol) = self.options.follow.take()
            && let Some(id) = self.sim.body_by_name(&fol).map(|b| b.id)
        {
            if self.selected_id.is_none() {
                self.selected_id = Some(id);
            }
            self.ride(id);
        }
        if std::mem::take(&mut self.options.turning) {
            self.turn(true);
        }
        if let Some(span) = self.options.span.take() {
            self.manual_camera = true;
            self.manual_span = span;
            self.manual_x = 0.0;
            self.manual_y = 0.0;
        }

        self.jump();
    }

    fn ride(&mut self, body_id: u64) {
        let Some(body) = self.sim.body_by_id(body_id).cloned() else {
            return;
        };
        self.frame.kind = FrameKind::Follow;
        self.frame.focus_id = Some(body_id);

        let bodies = self.sim.bodies();
        let mut reach = 0.0_f64;
        let mut nearest = f64::MAX;
        for (i, other) in bodies.iter().enumerate() {
            if other.id == body_id {
                continue;
            }
            let dx = other.x - body.x;
            let dy = other.y - body.y;
            let d = (dx * dx + dy * dy).sqrt();
            nearest = nearest.min(d);
            if parent_index(bodies, i).is_some_and(|p| bodies[p].id == body_id) {
                reach = reach.max(d);
            }
        }
        if reach <= 0.0 {
            reach = if nearest == f64::MAX { 1.0 } else { nearest };
        }

        self.manual_camera = true;
        self.manual_x = 0.0;
        self.manual_y = 0.0;
        self.manual_span = reach * 3.2;
        self.jump();
    }

    fn turn(&mut self, on: bool) {
        self.frame.kind = if on {
            FrameKind::Turning
        } else {
            FrameKind::Inertial
        };
        self.bodies.show_lagrange = on;
        self.manual_camera = false;
        self.jump();
    }

    fn cycle_frame(&mut self) {
        if self.frame.kind == FrameKind::Inertial {
            self.turn(true);
        } else if self.frame.kind == FrameKind::Turning
            && let Some(id) = self.selected_id()
        {
            self.bodies.show_lagrange = false;
            self.ride(id);
        } else {
            self.turn(false);
        }
    }

    fn take_manual_camera(&mut self) {
        if self.manual_camera {
            return;
        }
        self.manual_camera = true;
        self.manual_x = self.frame.centre_x;
        self.manual_y = self.frame.centre_y;
        self.manual_span = self.frame.span;
    }

    fn body_at(&self, view: Vec2) -> Option<u64> {
        let mut best = None;
        let mut best_dist = f32::MAX;
        for b in self.sim.bodies() {
            let d = self.frame.now.to_view(b.x, b.y).distance(view);
            let pick_r = BodyRenderer::draw_radius(b, self.frame.now.zoom()) + 8.0;
            if d <= pick_r && d < best_dist {
                best = Some(b.id);
                best_dist = d;
            }
        }
        best
    }

    fn predict(&mut self) {
        self.predicted.clear();
        let (x, y) = self.frame.now.to_world(self.place_start);
        let arrow_scale = self.bodies.arrow_scale.max(1e-30);
        let (vx, vy) = self.frame.now.velocity_to_world(
            x,
            y,
            (self.place_now - self.place_start) / arrow_scale,
        );

        let mut pull_mass = 0.0;
        let mut strongest = 0.0;
        let mut far = 0.0;
        for b in self.sim.bodies() {
            let dx = b.x - x;
            let dy = b.y - y;
            let d = (dx * dx + dy * dy).sqrt();
            let strength = b.mass / (d * d * d).max(1e-300);
            if strength > strongest {
                strongest = strength;
                pull_mass = b.mass;
                far = d;
            }
        }
        if !(strongest > 0.0) {
            return;
        }
        let horizon = 1.5
            * 2.0
            * std::f64::consts::PI
            * (far * far * far / (pull_mass + self.throw_mass)).sqrt();

        let mut last = self.place_start;
        let real = self.sim.bodies();
        self.sim.predict(
            x,
            y,
            vx,
            vy,
            self.throw_mass,
            horizon,
            700,
            |ahead, probe| {
                let p = self.frame.view_ahead(real, ahead, probe.x, probe.y);
                if p.distance(last) < 9.0 || self.predicted.len() >= 400 {
                    return;
                }
                self.predicted.push(p);
                last = p;
            },
        );
    }

    fn save_current_scenario(&mut self, ui: &mut Ui) {
        let existing = list_scenarios();
        let name = loop {
            self.save_count += 1;
            let candidate = format!("saved-{:03}", self.save_count);
            if !existing.iter().any(|n| n.eq_ignore_ascii_case(&candidate)) {
                break candidate;
            }
        };
        match save_scenario(&name, &self.sim) {
            Ok(()) => {
                self.scenario_status = format!("Saved {name}");
                if self.scenario_names.is_some() {
                    self.scenario_names = Some(list_scenarios());
                }
            }
            Err(e) => {
                self.scenario_status = format!("Save failed: {e}");
            }
        }
        if let Some(hud) = &mut self.hud {
            hud.show_scenarios(ui, self.scenario_names.as_deref(), &self.scenario_status);
        }
    }

    fn toggle_scenario_list(&mut self, ui: &mut Ui) {
        if self.scenario_names.is_some() {
            self.scenario_names = None;
        } else {
            self.scenario_names = Some(list_scenarios());
            self.scenario_status.clear();
        }
        if let Some(hud) = &mut self.hud {
            hud.show_scenarios(ui, self.scenario_names.as_deref(), &self.scenario_status);
        }
    }

    fn load_scenario_named(&mut self, ui: &mut Ui, name: &str) {
        let Some(data) = load_named_scenario(name) else {
            self.scenario_status = format!("Could not read {name}");
            if let Some(hud) = &mut self.hud {
                hud.show_scenarios(ui, self.scenario_names.as_deref(), &self.scenario_status);
            }
            return;
        };
        self.sim.load_scenario(&data);
        self.loaded = Some(data);
        self.pending_preset = None;
        self.pending_reset = false;
        self.frame.kind = FrameKind::Inertial;
        self.frame.focus_id = None;
        self.selected_id = None;
        self.manual_camera = false;
        self.effects.clear();
        if let Some(hud) = &mut self.hud {
            hud.clear_log();
        }
        self.jump();
        self.scenario_status = format!("Loaded {name}");
        if let Some(hud) = &mut self.hud {
            hud.show_scenarios(ui, self.scenario_names.as_deref(), &self.scenario_status);
        }
    }

    fn handle_mouse(&mut self, ctx: &mut Scene2DContext<'_>) {
        let pos = ctx.input.mouse;
        let over_ui = ctx.ui.hovered().is_some()
            || ctx.ui.captured().is_some()
            || self
                .hud
                .as_ref()
                .is_some_and(|h| h.contains_point(ctx.ui, pos));

        let scroll = ctx.input.scroll.y;
        if scroll != 0.0 && !over_ui {
            self.take_manual_camera();
            let pointer = ctx.screen_to_world(pos);
            let zoom = self.frame.now.zoom();
            let bx = self.frame.centre_x + (pointer.x as f64) / zoom;
            let by = self.frame.centre_y + (pointer.y as f64) / zoom;
            let factor = (-scroll as f64 * 0.15).exp();
            self.manual_x = bx + (self.manual_x - bx) * factor;
            self.manual_y = by + (self.manual_y - by) * factor;
            self.manual_span *= factor;
        }

        let left = ctx.input.button(MouseButton::Left);
        if left.pressed && !over_ui {
            self.placing = true;
            self.press_screen = pos;
            let w = ctx.screen_to_world(pos);
            self.place_start = w;
            self.place_now = w;
        }
        if self.placing {
            self.place_now = ctx.screen_to_world(pos);
            if left.released || !left.down {
                self.placing = false;
                self.predicted.clear();
                let hit = if pos.distance(self.press_screen) <= PAN_THRESHOLD_PIXELS {
                    self.body_at(self.place_start)
                } else {
                    None
                };
                if let Some(id) = hit {
                    self.selected_id = Some(id);
                } else {
                    let (x, y) = self.frame.now.to_world(self.place_start);
                    let arrow_scale = self.bodies.arrow_scale.max(1e-30);
                    let (vx, vy) = self.frame.now.velocity_to_world(
                        x,
                        y,
                        (self.place_now - self.place_start) / arrow_scale,
                    );
                    self.sim.add_body(x, y, vx, vy, self.throw_mass);
                }
            }
        }

        let right = ctx.input.button(MouseButton::Right);
        let middle = ctx.input.button(MouseButton::Middle);
        if right.pressed && !over_ui {
            self.right_down = true;
            self.right_start_screen = pos;
            self.panning = false;
        }
        if middle.pressed && !over_ui {
            self.middle_down = true;
            self.panning = true;
        }
        if self.right_down
            && !self.panning
            && pos.distance(self.right_start_screen) > PAN_THRESHOLD_PIXELS
        {
            self.panning = true;
        }
        if (self.right_down || self.middle_down) && self.panning && (right.down || middle.down) {
            self.take_manual_camera();
            let moved = ctx.screen_to_world(pos - ctx.input.mouse_delta) - ctx.screen_to_world(pos);
            let zoom = self.frame.now.zoom();
            self.manual_x += (moved.x as f64) / zoom;
            self.manual_y += (moved.y as f64) / zoom;
        }
        if self.right_down && !right.down {
            if !self.panning
                && let Some(id) = self.body_at(ctx.screen_to_world(pos))
            {
                self.sim.remove_by_id(id);
            }
            self.right_down = false;
            self.panning = false;
        }
        if self.middle_down && !middle.down {
            self.middle_down = false;
            self.panning = false;
        }
    }
}

impl Scene2DApp for ThreeBodyApp {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        self.hud = Some(Hud::build(ctx.ui));
        if let Some(preset) = self.pending_preset.take() {
            self.start_preset(preset);
        }
        self.frame.update(&self.sim);
    }

    fn fixed_update(&mut self, _ctx: &mut Scene2DContext<'_>, dt: f32) {
        self.sim.update(dt as f64);
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        let actions: Vec<_> = ctx.ui.drain_actions().collect();
        for (source, action) in actions {
            if let Some(hud) = &self.hud
                && let Some(ev) = hud.handle_action(ctx.ui, source, action)
            {
                match ev {
                    HudAction::Preset(p) => self.pending_preset = Some(p),
                    HudAction::TogglePause => self.pending_pause = true,
                    HudAction::Reset => self.pending_reset = true,
                    HudAction::Speed(s) => self.pending_speed = Some(s),
                    HudAction::CycleFrame => self.pending_frame = true,
                    HudAction::CycleCollisions => self.pending_collisions = true,
                }
            }
        }

        let kb = ctx.input;
        if kb.pressed(Key::Space) {
            self.pending_pause = true;
        }
        if kb.pressed(Key::R) {
            self.pending_reset = true;
        }
        if kb.pressed(Key::S) {
            self.save_current_scenario(ctx.ui);
        }
        if kb.pressed(Key::L) {
            self.toggle_scenario_list(ctx.ui);
        }
        if kb.pressed(Key::P) {
            self.shot_count += 1;
            #[cfg(not(target_arch = "wasm32"))]
            let path = format!("screenshots/threebody-{:03}.png", self.shot_count);
            #[cfg(not(target_arch = "wasm32"))]
            let _ = std::fs::create_dir_all("screenshots");
            #[cfg(not(target_arch = "wasm32"))]
            {
                ctx.commands.capture_screenshot(&path);
                self.scenario_status = format!("Requested capture {path}");
            }
            #[cfg(target_arch = "wasm32")]
            {
                self.scenario_status = "Use the browser to capture the canvas".into();
            }
        }

        let num_keys = [
            Key::Number1,
            Key::Number2,
            Key::Number3,
            Key::Number4,
            Key::Number5,
            Key::Number6,
            Key::Number7,
            Key::Number8,
            Key::Number9,
            Key::Number0,
        ];
        let presets = all_presets();
        for (i, &key) in num_keys.iter().enumerate() {
            if !kb.pressed(key) {
                continue;
            }
            if let Some(names) = self.scenario_names.clone() {
                if i < 9
                    && let Some(name) = names.get(i)
                {
                    self.load_scenario_named(ctx.ui, name);
                }
            } else if let Some(info) = presets.get(i) {
                self.pending_preset = Some(info.preset);
            }
        }

        if kb.pressed(Key::LeftBracket) {
            let cur = self.pending_speed.unwrap_or(self.sim.time_scale());
            self.pending_speed = Some((cur * 0.5).max(2.0_f64.powf(MIN_SPEED_LOG2 as f64)));
        }
        if kb.pressed(Key::RightBracket) {
            let cur = self.pending_speed.unwrap_or(self.sim.time_scale());
            self.pending_speed = Some((cur * 2.0).min(2.0_f64.powf(MAX_SPEED_LOG2 as f64)));
        }
        if kb.pressed(Key::Up) {
            self.throw_mass *= 10.0;
        }
        if kb.pressed(Key::Down) {
            self.throw_mass /= 10.0;
        }

        if kb.pressed(Key::T) {
            self.sim.reverse_time();
        }
        if kb.pressed(Key::I) {
            self.sim.integrator = self.sim.integrator.next();
        }
        if kb.pressed(Key::M) {
            self.pending_collisions = true;
        }
        if kb.pressed(Key::C) {
            self.sim.center_of_mass_frame();
            self.jump();
        }
        if kb.pressed(Key::V) {
            self.bodies.show_velocity = !self.bodies.show_velocity;
        }
        if kb.pressed(Key::G) {
            self.bodies.show_grid = !self.bodies.show_grid;
        }
        if kb.pressed(Key::K) {
            self.bodies.show_centre_of_mass = !self.bodies.show_centre_of_mass;
        }
        if kb.pressed(Key::J) {
            self.bodies.show_lagrange = !self.bodies.show_lagrange;
        }
        if kb.pressed(Key::N) {
            self.labels.visible = !self.labels.visible;
        }
        if kb.pressed(Key::Period) && self.sim.paused {
            self.sim.step_once();
        }
        if kb.pressed(Key::F) {
            self.manual_camera = false;
            if self.frame.kind == FrameKind::Follow {
                self.turn(false);
            }
        }
        if kb.pressed(Key::Escape) {
            self.selected_id = None;
        }
        if kb.pressed(Key::O) {
            self.turn(self.frame.kind != FrameKind::Turning);
        }
        if kb.pressed(Key::H) {
            if self.frame.kind == FrameKind::Follow {
                self.turn(false);
            } else if let Some(id) = self.selected_id() {
                self.ride(id);
            }
        }

        if self.pending_pause {
            self.sim.paused = !self.sim.paused;
            self.pending_pause = false;
        }
        if let Some(speed) = self.pending_speed.take() {
            self.sim.set_time_scale(speed);
        }
        if self.pending_collisions {
            self.sim.collisions = self.sim.collisions.next();
            self.pending_collisions = false;
        }
        if self.pending_frame {
            self.cycle_frame();
            self.pending_frame = false;
        }
        if let Some(preset) = self.pending_preset.take() {
            self.start_preset(preset);
            if let Some(hud) = &mut self.hud {
                hud.show_scenarios(
                    ctx.ui,
                    self.scenario_names.as_deref(),
                    &self.scenario_status,
                );
            }
            self.pending_reset = false;
        }
        if self.pending_reset {
            let speed_now = self.sim.time_scale();
            let collisions = self.sim.collisions;
            let kind = self.frame.kind;
            let focus_name = self
                .frame
                .focus_id
                .and_then(|id| self.sim.body_by_id(id))
                .map(|b| b.name.clone());
            let chosen_name = self
                .selected_id
                .and_then(|id| self.sim.body_by_id(id))
                .map(|b| b.name.clone());

            if let Some(data) = &self.loaded {
                self.sim.load_scenario(data);
            } else {
                self.sim.reset_current();
            }
            self.sim.set_time_scale(speed_now);
            self.sim.collisions = collisions;
            self.selected_id = chosen_name
                .as_deref()
                .and_then(|n| self.sim.body_by_name(n))
                .map(|b| b.id);
            self.frame.focus_id = focus_name
                .as_deref()
                .and_then(|n| self.sim.body_by_name(n))
                .map(|b| b.id);
            self.frame.kind = kind;
            self.effects.clear();
            if let Some(hud) = &mut self.hud {
                hud.clear_log();
            }
            self.jump();
            self.pending_reset = false;
        }

        self.frame.update(&self.sim);
        self.handle_mouse(ctx);

        let viewport_size = ctx.viewport.size();
        if self.manual_camera {
            self.frame.look(
                self.manual_x,
                self.manual_y,
                self.manual_span,
                viewport_size.y,
            );
        } else if !self.placing || self.jumped {
            self.fit
                .update(&self.sim, &self.frame, viewport_size, dt, HUD_WIDTH_PIXELS);
            let (lx, ly) = self.fit.looking(viewport_size, HUD_WIDTH_PIXELS);
            self.frame.look(lx, ly, self.fit.span, viewport_size.y);
        }

        self.bodies.update(
            &self.sim,
            &self.frame,
            self.frame.span as f32,
            1.0,
            dt,
            self.jumped,
            self.placing,
        );
        self.jumped = false;
        if self.placing {
            self.predict();
        }

        self.effects.update(dt);
        while let Some(ev) = self.sim.events.pop_front() {
            self.effects.add(&ev);
            if let Some(hud) = &mut self.hud {
                hud.log_event(&ev, self.sim.units);
            }
        }

        self.labels
            .update(ctx.ui, &self.sim, &self.frame, ctx.camera, ctx.viewport);

        let selected_body = self
            .selected_id()
            .and_then(|id| self.sim.body_by_id(id))
            .cloned();
        if let Some(hud) = &mut self.hud {
            hud.refresh(
                ctx.ui,
                &self.sim,
                &self.frame,
                self.throw_mass,
                dt,
                self.loaded.as_ref(),
            );
            hud.layout_for(ctx.ui, viewport_size);
            hud.show_inspector(
                ctx.ui,
                &self.sim,
                selected_body
                    .as_ref()
                    .filter(|_| self.scenario_names.is_none()),
            );
            if kb.pressed(Key::P) {
                hud.show_scenarios(
                    ctx.ui,
                    self.scenario_names.as_deref(),
                    &self.scenario_status,
                );
            }
        }
        if kb
            .events()
            .iter()
            .any(|e| matches!(e.event, InputEvent::Key { down: true, .. }))
        {
            let title = self.loaded.as_ref().map_or_else(
                || preset_info(self.sim.current_preset).title,
                |s| s.name.as_str(),
            );
            let selected = selected_body.as_ref().map_or("-", |b| b.name.as_str());
            let status = format!(
                "{title} | {} bodies | selected {selected} | {} | {}",
                self.sim.bodies().len(),
                self.sim.integrator.as_str(),
                self.scenario_status
            );
            #[cfg(target_arch = "wasm32")]
            if let Some(canvas) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id("horizon-canvas"))
            {
                let _ = canvas.set_attribute("aria-label", &status);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if std::env::var_os("HORIZON_GAME_TRACE").is_some() {
                eprintln!("[ThreeBody] {status}");
            }
        }
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let mut bloom = BloomParams2D::new(0.6, 0.8);
        bloom.passes = 7;
        frame.presentation.post.bloom = Some(bloom);

        let viewport = ctx.viewport.size();
        let span = viewport.y.max(1.0);
        let upp = 1.0_f32;

        self.bodies.draw_backdrop(
            &mut frame.canvas,
            &self.sim,
            &self.frame,
            Vec2::ZERO,
            span,
            viewport,
        );

        self.bodies.draw_trails(
            &mut frame.canvas,
            &self.sim,
            &self.frame,
            upp,
            self.selected_id(),
        );
        if self.placing {
            let count = self.predicted.len() as f32;
            for (i, &pt) in self.predicted.iter().enumerate() {
                let fade = 1.0 - (i as f32) / count;
                frame
                    .canvas
                    .circle(pt, upp * 1.6, Color::rgba(1.0, 1.0, 1.0, 0.15 + 0.6 * fade));
            }
        }
        if let Some(hud) = &mut self.hud {
            hud.draw_overlay(
                &mut frame.canvas,
                &self.sim,
                self.frame.now.zoom(),
                Vec2::ZERO,
                span,
                viewport,
            );
        }

        self.bodies
            .draw_bodies(&mut frame.canvas, &self.sim, &self.frame, upp);
        self.effects.draw(&mut frame.canvas, self.frame.now, upp);
        if self.placing {
            frame
                .canvas
                .circle(self.place_start, upp * 5.0, Color::rgba(1.0, 1.0, 1.0, 0.5));
            frame.canvas.arrow(
                self.place_start,
                self.place_now,
                upp * 2.0,
                Color::rgba(1.0, 1.0, 1.0, 0.85),
                upp * 10.0,
            );
        }
        if let Some(id) = self.selected_id()
            && let Some(body) = self.sim.body_by_id(id)
        {
            let radius = BodyRenderer::draw_radius(body, self.frame.now.zoom()) * 1.6 + upp * 5.0;
            frame.canvas.stroke_circle(
                self.frame.now.to_view(body.x, body.y),
                radius,
                upp * 2.0,
                Color::WHITE,
            );
        }
    }
}

fn build_config() -> EngineConfig {
    let mut config = EngineConfig::new("Three Body", 1600, 900);
    config.clear_color = Color::rgba(0.004, 0.006, 0.016, 1.0);
    config.physics_hz = 120;
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".into());
    }
    config
}

fn main() -> Result<(), horizon::RunError> {
    let options = Options::from_args();
    if options.verify {
        let code = self_check::run_verify();
        #[cfg(not(target_arch = "wasm32"))]
        std::process::exit(code);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = code;
            return Ok(());
        }
    }
    let capture = options.build_capture();
    let config = build_config();
    let scene = Scene2D::new(ThreeBodyApp::new(options), &config);
    GameEngine::new(config).with_capture(capture).run(scene)
}
