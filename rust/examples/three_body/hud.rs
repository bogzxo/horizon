use std::collections::VecDeque;
use std::fmt::Write;

use horizon::layout::{Direction, Layout, Style};
use horizon::prelude::*;
use horizon::ui::controls::{Button, Label, Slider};
use horizon::ui::panels::Panel;
use horizon::ui::{Action, Ui, WidgetId};

use crate::nbody::{CollisionMode, Integrator, NBodySystem, SimEvent, SimEventKind};
use crate::orbits::{centre_body, elements_of};
use crate::presets::{Preset, all_presets, preset_info};
use crate::rendering::{BodyRenderer, FrameKind, FrameView};
use crate::units::{
    AU, Body, BodyKind, UnitSystem, format_grouped_int, format_length, format_mass, format_speed,
    format_time,
};

pub const MIN_SPEED_LOG2: f32 = -4.0;
pub const MAX_SPEED_LOG2: f32 = 8.0;

const PADDING: f32 = 12.0;
const GAP: f32 = 6.0;
const COLUMN: f32 = 134.0;

const GLASS: Color = Color::rgba(0.015, 0.025, 0.05, 0.88);
const BRIGHT: Color = Color::WHITE;
const SOFT: Color = Color::rgb(0.82, 0.88, 0.97);
const WARM: Color = Color::rgb(1.0, 0.86, 0.5);

pub enum HudAction {
    Preset(Preset),
    TogglePause,
    Reset,
    Speed(f64),
    CycleFrame,
    CycleCollisions,
}

struct EventEntry {
    text: String,
    age: f32,
}

/// Pool of body name labels kept synchronized with body screen positions.
pub struct NameLabels {
    labels: Vec<WidgetId>,
    pub visible: bool,
}

impl Default for NameLabels {
    fn default() -> Self {
        Self::new()
    }
}

impl NameLabels {
    pub fn new() -> Self {
        Self {
            labels: Vec::new(),
            visible: true,
        }
    }

    pub fn update(
        &mut self,
        ui: &mut Ui,
        sim: &NBodySystem,
        frame: &FrameView,
        camera: &Camera2D,
        viewport: Rect,
    ) {
        let upp = 1.0_f32;
        let bodies = sim.bodies();

        while self.labels.len() < bodies.len() {
            let mut lbl = Label::new("");
            lbl.size = 11.0;
            let id = ui.add(lbl);
            ui.set_z(id, 1);
            ui.set_visible(id, false);
            self.labels.push(id);
        }

        for (i, &id) in self.labels.iter().enumerate() {
            if !self.visible || i >= bodies.len() {
                ui.set_visible(id, false);
                continue;
            }
            let b = &bodies[i];
            let radius = BodyRenderer::draw_radius(b, frame.now.zoom());
            let at = frame.now.to_view(b.x, b.y) + Vec2::splat(radius * 1.2 + 4.0 * upp);
            let screen = camera.world_to_screen(at, viewport);
            let on_screen = screen.x > -50.0
                && screen.x < viewport.width + 50.0
                && screen.y > -50.0
                && screen.y < viewport.height + 50.0;
            ui.set_visible(id, on_screen);
            if let Some(lbl) = ui.get_mut::<Label>(id) {
                let name = if b.escaped {
                    format!("{} (gone)", b.name)
                } else {
                    b.name.clone()
                };
                lbl.set_text(name);
                lbl.color = Some(Color::rgba(
                    b.color.x * 0.5 + 0.5,
                    b.color.y * 0.5 + 0.5,
                    b.color.z * 0.5 + 0.5,
                    0.9,
                ));
            }
            ui.set_style(
                id,
                Style {
                    anchor: Origin::TopLeft,
                    pivot: Some(Origin::TopLeft),
                    position: screen,
                    ..Default::default()
                },
            );
        }
    }
}

/// ThreeBody HUD: preset grid, simulation controls, speed slider, inspector,
/// energy-drift sparkline, and physical scale bar.
pub struct Hud {
    preset_buttons: Vec<(WidgetId, Preset)>,
    pause_button: WidgetId,
    reset_button: WidgetId,
    frame_button: WidgetId,
    collision_button: WidgetId,
    speed_label: WidgetId,
    speed_slider: WidgetId,
    title_label: WidgetId,
    description_label: WidgetId,
    log_label: WidgetId,
    inspector: WidgetId,
    swatch: WidgetId,
    inspector_text: WidgetId,
    readout_label: WidgetId,
    scale_label: WidgetId,
    scenario_label: WidgetId,
    scenario_panel: WidgetId,
    help_panel: WidgetId,
    scale_panel: WidgetId,
    cards: Vec<WidgetId>,

    history: VecDeque<f32>,
    last_reset_count: i32,
    events: Vec<EventEntry>,
    compact: Option<bool>,
    scale_text: String,
}

impl Hud {
    const HISTORY_LENGTH: usize = 300;
    const SPARK_WIDTH: f32 = 300.0;
    const SPARK_HEIGHT: f32 = 36.0;
    const BAR_ROOM: f32 = 260.0;
    const SPARK_LEFT: f32 = 26.0;
    const SPARK_BOTTOM: f32 = 132.0;
    const BAR_Y: f32 = 66.0;
    const EVENT_SECONDS: f32 = 14.0;

    pub fn build(ui: &mut Ui) -> Self {
        let mut t = ui.theme;
        t.background = Color::rgba(0.015, 0.025, 0.05, 1.0);
        t.surface = Color::rgba(0.05, 0.075, 0.14, 0.94);
        t.elevated = Color::rgba(0.09, 0.13, 0.22, 0.96);
        t.border = Color::rgba(0.55, 0.72, 0.95, 0.22);
        t.text = BRIGHT;
        t.muted = SOFT;
        ui.theme = t;

        let panel = ui.add(Panel::new().with_color(GLASS).with_radius(12.0));
        ui.set_z(panel, 10);
        ui.set_style(
            panel,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(16.0, 16.0),
                padding: Insets::all(PADDING),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: GAP,
                    stretch: true,
                },
                ..Default::default()
            },
        );

        let mut heading = Label::new("Three Body");
        heading.size = 20.0;
        heading.color = Some(BRIGHT);
        let _ = ui.add_child(panel, heading);

        let make_row = |ui: &mut Ui, parent: WidgetId| -> WidgetId {
            let row = ui.add_child(parent, Panel::new());
            ui.set_style(
                row,
                Style {
                    layout: Layout::Stack {
                        direction: Direction::Horizontal,
                        spacing: GAP,
                        stretch: false,
                    },
                    ..Default::default()
                },
            );
            row
        };

        let make_cell = |ui: &mut Ui, row: WidgetId, text: &str| -> WidgetId {
            let btn = ui.add_child(row, Button::new(text));
            ui.set_style(
                btn,
                Style {
                    size: vec2(COLUMN, 0.0),
                    ..Default::default()
                },
            );
            btn
        };

        let presets = all_presets();
        let mut preset_buttons = Vec::with_capacity(presets.len());
        let mut current_row = None;
        for (i, info) in presets.iter().enumerate() {
            if i % 2 == 0 {
                current_row = Some(make_row(ui, panel));
            }
            let row = current_row.unwrap();
            let id = make_cell(ui, row, &format!("{} {}", info.key, info.label));
            preset_buttons.push((id, info.preset));
        }

        let actions_row = make_row(ui, panel);
        let pause_button = make_cell(ui, actions_row, "Pause");
        let reset_button = make_cell(ui, actions_row, "Reset (R)");

        let views_row = make_row(ui, panel);
        let frame_button = make_cell(ui, views_row, "View: fixed");
        let collision_button = make_cell(ui, views_row, "Touch: pass");

        let mut speed_lbl = Label::new("Speed 1x");
        speed_lbl.size = 12.5;
        speed_lbl.color = Some(BRIGHT);
        let speed_label = ui.add_child(panel, speed_lbl);

        let mut slider = Slider::new(MIN_SPEED_LOG2, MAX_SPEED_LOG2, 0.0);
        slider.step = 0.25;
        let speed_slider = ui.add_child(panel, slider);
        ui.set_style(
            speed_slider,
            Style {
                size: vec2(COLUMN * 2.0 + GAP, 20.0),
                ..Default::default()
            },
        );

        let make_card = |ui: &mut Ui, anchor: Origin, pos: Vec2| -> WidgetId {
            let card = ui.add(Panel::new().with_color(GLASS).with_radius(10.0));
            ui.set_z(card, 10);
            ui.set_style(
                card,
                Style {
                    anchor,
                    pivot: Some(anchor),
                    position: pos,
                    padding: Insets::all(10.0),
                    layout: Layout::Stack {
                        direction: Direction::Vertical,
                        spacing: 4.0,
                        stretch: false,
                    },
                    ..Default::default()
                },
            );
            card
        };

        let about = make_card(ui, Origin::Top, vec2(150.0, 16.0));
        let mut title_w = Label::new("");
        title_w.size = 18.0;
        title_w.color = Some(BRIGHT);
        let title_label = ui.add_child(about, title_w);

        let mut desc_w = Label::new("");
        desc_w.size = 12.0;
        desc_w.color = Some(SOFT);
        let description_label = ui.add_child(about, desc_w);

        let mut log_w = Label::new("");
        log_w.size = 12.0;
        log_w.color = Some(WARM);
        let log_label = ui.add_child(about, log_w);

        let inspector = ui.add(Panel::new().with_color(GLASS).with_radius(12.0));
        ui.set_z(inspector, 10);
        ui.set_visible(inspector, false);
        ui.set_style(
            inspector,
            Style {
                anchor: Origin::TopRight,
                pivot: Some(Origin::TopRight),
                position: vec2(-16.0, 16.0),
                padding: Insets::all(PADDING),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: GAP,
                    stretch: true,
                },
                ..Default::default()
            },
        );
        let mut swatch_w = Label::new("");
        swatch_w.size = 15.0;
        let swatch = ui.add_child(inspector, swatch_w);

        let mut insp_w = Label::new("");
        insp_w.size = 12.0;
        insp_w.color = Some(BRIGHT);
        let inspector_text = ui.add_child(inspector, insp_w);

        let numbers = make_card(ui, Origin::BottomLeft, vec2(16.0, -16.0));
        let mut ro_w = Label::new("");
        ro_w.size = 12.0;
        ro_w.color = Some(BRIGHT);
        let readout_label = ui.add_child(numbers, ro_w);

        let bar = make_card(ui, Origin::Bottom, vec2(150.0, -16.0));
        let mut sc_w = Label::new("1");
        sc_w.size = 12.0;
        sc_w.color = Some(BRIGHT);
        let scale_label = ui.add_child(bar, sc_w);

        let mut scen_w = Label::new("");
        scen_w.size = 12.0;
        scen_w.color = Some(BRIGHT);
        let scenario_panel = make_card(ui, Origin::TopRight, vec2(-16., 330.));
        ui.set_z(scenario_panel, 12);
        let scenario_label = ui.add_child(scenario_panel, scen_w);
        ui.set_visible(scenario_panel, false);

        let help = make_card(ui, Origin::BottomRight, vec2(-16.0, -16.0));
        let mut help_w = Label::new(
            "Left drag: throw a body (Up/Down: its mass)\n\
             Click: inspect   Right click: delete\n\
             Wheel: zoom   Right/middle drag: pan   F: fit\n\
             H: ride with the selected body   O: turn with the pair\n\
             J: Lagrange points   Space: pause   .: step\n\
             [ ]: speed   T: reverse time   I: integrator\n\
             M: collisions   C: recentre   V G K N: overlays\n\
             S: save scenario   L: scenario list   P: screenshot",
        );
        help_w.size = 11.0;
        help_w.color = Some(SOFT);
        let _ = ui.add_child(help, help_w);

        Self {
            preset_buttons,
            pause_button,
            reset_button,
            frame_button,
            collision_button,
            speed_label,
            speed_slider,
            title_label,
            description_label,
            log_label,
            inspector,
            swatch,
            inspector_text,
            readout_label,
            scale_label,
            scenario_label,
            scenario_panel,
            help_panel: help,
            scale_panel: bar,
            cards: vec![panel, about, inspector, numbers, bar, help, scenario_panel],
            history: VecDeque::with_capacity(Self::HISTORY_LENGTH),
            last_reset_count: -1,
            events: Vec::new(),
            compact: None,
            scale_text: String::new(),
        }
    }

    pub fn contains_point(&self, ui: &Ui, point: Vec2) -> bool {
        self.cards
            .iter()
            .any(|&id| ui.is_visible(id) && ui.bounds(id).is_some_and(|r| r.contains(point)))
    }

    pub fn handle_action(&self, ui: &Ui, source: WidgetId, action: Action) -> Option<HudAction> {
        match action {
            Action::Pressed => {
                if let Some((_, preset)) = self.preset_buttons.iter().find(|(id, _)| *id == source)
                {
                    return Some(HudAction::Preset(*preset));
                }
                if source == self.pause_button {
                    return Some(HudAction::TogglePause);
                }
                if source == self.reset_button {
                    return Some(HudAction::Reset);
                }
                if source == self.frame_button {
                    return Some(HudAction::CycleFrame);
                }
                if source == self.collision_button {
                    return Some(HudAction::CycleCollisions);
                }
                None
            }
            Action::Changed if source == self.speed_slider => {
                let v = ui.get::<Slider>(self.speed_slider)?.value;
                Some(HudAction::Speed(2.0_f64.powf(v as f64)))
            }
            _ => None,
        }
    }

    pub fn clear_log(&mut self) {
        self.events.clear();
    }

    pub fn log_event(&mut self, ev: &SimEvent, units: Option<UnitSystem>) {
        let msg = match ev.kind {
            SimEventKind::Merge => {
                format!(
                    "{} swallowed {}, meeting at {}",
                    ev.a,
                    ev.b,
                    format_speed(units, ev.speed)
                )
            }
            SimEventKind::Escape => {
                format!(
                    "{} is thrown out for good, leaving at {}",
                    ev.a,
                    format_speed(units, ev.speed)
                )
            }
            SimEventKind::Bounce => return,
        };
        self.events.push(EventEntry {
            text: format!("{}:  {msg}", format_time(units, ev.time)),
            age: 0.0,
        });
        if self.events.len() > 4 {
            self.events.remove(0);
        }
    }

    pub fn show_scenarios(&mut self, ui: &mut Ui, names: Option<&[String]>, status: &str) {
        ui.set_visible(self.scenario_panel, names.is_some() || !status.is_empty());
        let Some(lbl) = ui.get_mut::<Label>(self.scenario_label) else {
            return;
        };
        let Some(names) = names else {
            lbl.set_text(status);
            return;
        };
        let mut text = String::from("Scenarios (press the number to load, L closes):\n");
        if names.is_empty() {
            text.push_str("  none saved yet, press S\n");
        }
        for (i, name) in names.iter().take(9).enumerate() {
            let _ = writeln!(text, "  {}  {name}", i + 1);
        }
        text.push_str(status);
        lbl.set_text(text);
    }

    pub fn show_inspector(&mut self, ui: &mut Ui, sim: &NBodySystem, body: Option<&Body>) {
        let Some(body) = body else {
            ui.set_visible(self.inspector, false);
            return;
        };
        ui.set_visible(self.inspector, true);

        let units = sim.units;
        let mut text = String::new();
        let _ = writeln!(text, "{}", body.kind.display_label());
        let _ = writeln!(text, "Mass  {}", format_mass(units, body.mass));
        let _ = writeln!(text, "Radius  {}", format_length(units, body.radius));
        let speed = (body.vx * body.vx + body.vy * body.vy).sqrt();
        let _ = writeln!(text, "Speed  {}", format_speed(units, speed));

        let idx = sim.bodies().iter().position(|b| b.id == body.id);
        if let Some(centre) = idx.and_then(|i| centre_body(sim.bodies(), i)) {
            let orbit = elements_of(body, &centre);
            let dx = body.x - centre.x;
            let dy = body.y - centre.y;
            let _ = writeln!(text, "\nRound {}", centre.name);
            let _ = writeln!(
                text,
                "Distance  {}",
                format_length(units, (dx * dx + dy * dy).sqrt())
            );
            if orbit.bound {
                let _ = writeln!(
                    text,
                    "Half axis  {}",
                    format_length(units, orbit.semi_major)
                );
                let _ = writeln!(text, "Eccentricity  {:.4}", orbit.eccentricity);
                let _ = writeln!(text, "Period  {}", format_time(units, orbit.period));
                let _ = writeln!(text, "Nearest  {}", format_length(units, orbit.periapsis));
                let _ = writeln!(text, "Furthest  {}", format_length(units, orbit.apoapsis));
            } else {
                let _ = writeln!(text, "Not bound, eccentricity {:.3}", orbit.eccentricity);
                let _ = writeln!(text, "Nearest  {}", format_length(units, orbit.periapsis));
                let _ = writeln!(
                    text,
                    "Speed far away  {}",
                    format_speed(units, orbit.speed_at_infinity)
                );
            }
        } else {
            text.push_str("\nThe heaviest body, the others go round it\n");
        }

        if let Some(u) = units
            && !body.shines()
            && body.kind != BodyKind::BlackHole
        {
            let mut light = 0.0;
            for star in sim.bodies() {
                if star.luminosity <= 0.0 || star.id == body.id {
                    continue;
                }
                let dx = (star.x - body.x) * u.metres / AU;
                let dy = (star.y - body.y) * u.metres / AU;
                light += star.luminosity / (dx * dx + dy * dy).max(1e-30);
            }
            if light > 0.0 {
                let kelvin = 254.8 * light.powf(0.25);
                let _ = writeln!(
                    text,
                    "\nStarlight  {light:.2} x Earth's\nSettles at  {kelvin:.0} K ({:.0} C)",
                    kelvin - 273.15
                );
            }
        }
        if body.escaped {
            text.push_str("\nThrown out, not coming back\n");
        }
        text.push_str("\nH: ride along   Esc: let go");

        if let Some(sw) = ui.get_mut::<Label>(self.swatch) {
            sw.color = Some(Color::rgba(body.color.x, body.color.y, body.color.z, 1.0));
            sw.set_text(body.name.clone());
        }
        if let Some(it) = ui.get_mut::<Label>(self.inspector_text) {
            it.set_text(text);
        }
    }

    pub fn layout_for(&mut self, ui: &mut Ui, size: Vec2) {
        let compact = size.x < 1000. || size.y < 620.;
        if self.compact == Some(compact) {
            return;
        }
        self.compact = Some(compact);
        for id in [
            self.description_label,
            self.log_label,
            self.scale_panel,
            self.help_panel,
        ] {
            ui.set_visible(id, !compact);
        }
        if let Some(style) = ui.style_mut(self.scenario_panel) {
            let anchor = if compact {
                Origin::BottomRight
            } else {
                Origin::TopRight
            };
            style.anchor = anchor;
            style.pivot = Some(anchor);
            style.position.y = if compact { -16. } else { 330. };
        }
    }

    pub fn refresh(
        &mut self,
        ui: &mut Ui,
        sim: &NBodySystem,
        frame: &FrameView,
        throw_mass: f64,
        dt: f32,
        loaded: Option<&crate::scenario::ScenarioData>,
    ) {
        let changed = sim.reset_count != self.last_reset_count;
        if changed {
            self.history.clear();
            self.last_reset_count = sim.reset_count;
        }
        if !sim.paused {
            self.history.push_back(sim.energy_drift() as f32);
            while self.history.len() > Self::HISTORY_LENGTH {
                self.history.pop_front();
            }
        }

        let units = sim.units;
        if changed {
            let info = preset_info(sim.current_preset);
            if let Some(lbl) = ui.get_mut::<Label>(self.title_label) {
                lbl.set_text(loaded.map_or(info.title, |data| data.name.as_str()));
            }
            if let Some(lbl) = ui.get_mut::<Label>(self.description_label) {
                lbl.set_text(if loaded.is_some() {
                    "Saved scenario".to_owned()
                } else {
                    wrapped(info.description, 92)
                });
            }
        }

        for e in &mut self.events {
            e.age += dt;
        }
        self.events.retain(|e| e.age <= Self::EVENT_SECONDS);
        if let Some(lbl) = ui.get_mut::<Label>(self.log_label) {
            let mut lines = String::new();
            for e in &self.events {
                lines.push_str(&e.text);
                lines.push('\n');
            }
            lbl.set_text(lines);
        }

        if let Some(b) = ui.get_mut::<Button>(self.pause_button) {
            b.label = if sim.paused { "Resume" } else { "Pause" }.to_owned();
        }
        if let Some(b) = ui.get_mut::<Button>(self.frame_button) {
            b.label = match frame.effective {
                FrameKind::Follow => "View: riding",
                FrameKind::Turning => "View: turning",
                FrameKind::Inertial => "View: fixed",
            }
            .to_owned();
        }
        if let Some(b) = ui.get_mut::<Button>(self.collision_button) {
            b.label = match sim.collisions {
                CollisionMode::Merge => "Touch: merge",
                CollisionMode::Bounce => "Touch: bounce",
                CollisionMode::None => "Touch: pass",
            }
            .to_owned();
        }

        let rate = units.map_or_else(String::new, |u| {
            format!("   1 s = {}", format_time(Some(u), sim.time_scale()))
        });
        if let Some(lbl) = ui.get_mut::<Label>(self.speed_label) {
            lbl.set_text(format!("Speed {:.3}x{rate}", sim.time_scale()));
        }
        let log2 = (sim.time_scale() as f32)
            .log2()
            .clamp(MIN_SPEED_LOG2, MAX_SPEED_LOG2);
        if let Some(sl) = ui.get_mut::<Slider>(self.speed_slider)
            && (sl.value - log2).abs() > 1e-3
        {
            sl.value = log2;
        }

        let limited = if sim.speed_limited {
            "   SPEED LIMITED BY CPU"
        } else {
            ""
        };
        let rebase = if sim.rebaselines > 0 {
            format!("   (baseline reset x{})", sim.rebaselines)
        } else {
            String::new()
        };
        let integrator = match sim.integrator {
            Integrator::Regularized => "regularized, 6th order",
            Integrator::Yoshida4 => "Yoshida, 4th order",
            Integrator::VelocityVerlet => "velocity Verlet, 2nd order",
        };
        let momentum = if sim.initial_angular_momentum.abs() > 1e-12 {
            format!(
                "{:+.1e}",
                (sim.angular_momentum - sim.initial_angular_momentum)
                    / sim.initial_angular_momentum.abs()
            )
        } else {
            format!("{:+.1e} (from 0)", sim.angular_momentum)
        };
        let view = match frame.effective {
            FrameKind::Follow => format!(
                "riding with {}",
                frame
                    .focus_id
                    .and_then(|id| sim.body_by_id(id))
                    .map_or("?", |b| b.name.as_str())
            ),
            FrameKind::Turning => format!(
                "turning with {} and {}",
                frame
                    .heavy_id
                    .and_then(|id| sim.body_by_id(id))
                    .map_or("?", |b| b.name.as_str()),
                frame
                    .light_id
                    .and_then(|id| sim.body_by_id(id))
                    .map_or("?", |b| b.name.as_str())
            ),
            FrameKind::Inertial => "at rest with the centre of mass".to_owned(),
        };
        let unit_suffix = units.map_or_else(String::new, |u| format!("   units: {}", u.name));

        let readout_text = format!(
            "Energy drift {:+.1e} (graph: its last seconds){rebase}\n\
             Angular momentum drift {momentum}\n\
             Time {}   bodies {}   seen {view}\n\
             Integrator {integrator}   {} steps a tick of {}{limited}\n\
             Throwing {}{unit_suffix}",
            sim.energy_drift(),
            format_time(units, sim.time),
            sim.bodies().len(),
            sim.last_steps,
            format_time(units, sim.last_step_dt),
            format_mass(units, throw_mass),
        );
        if let Some(lbl) = ui.get_mut::<Label>(self.readout_label) {
            lbl.set_text(readout_text);
        }
        if !self.scale_text.is_empty()
            && let Some(lbl) = ui.get_mut::<Label>(self.scale_label)
        {
            lbl.set_text(self.scale_text.clone());
        }
    }

    /// Draws the energy-drift sparkline and physical scale bar in world/view coordinates (`+Y` up).
    pub fn draw_overlay(
        &mut self,
        canvas: &mut Canvas,
        sim: &NBodySystem,
        zoom: f64,
        centre: Vec2,
        span: f32,
        viewport: Vec2,
    ) {
        if self.compact == Some(true) {
            return;
        }
        let upp = span / viewport.y.max(1.0);
        let to_view = |px: f32, py: f32| -> Vec2 {
            centre + Vec2::new(px - viewport.x * 0.5, py - viewport.y * 0.5) * upp
        };

        if self.history.len() >= 2 {
            canvas.rounded_rect(
                Rect::from_corners(
                    to_view(Self::SPARK_LEFT - 10.0, Self::SPARK_BOTTOM - 8.0),
                    to_view(
                        Self::SPARK_LEFT + Self::SPARK_WIDTH + 10.0,
                        Self::SPARK_BOTTOM + Self::SPARK_HEIGHT + 8.0,
                    ),
                ),
                upp * 8.0,
                GLASS,
            );
            let mut min = f32::MAX;
            let mut max = f32::MIN;
            for &v in &self.history {
                min = min.min(v);
                max = max.max(v);
            }
            let range = (max - min).max(1e-16);
            canvas.line(
                to_view(Self::SPARK_LEFT, Self::SPARK_BOTTOM),
                to_view(Self::SPARK_LEFT + Self::SPARK_WIDTH, Self::SPARK_BOTTOM),
                upp,
                Color::rgba(1.0, 1.0, 1.0, 0.45),
            );
            let mut prev = None;
            for (i, &v) in self.history.iter().enumerate() {
                let p = to_view(
                    Self::SPARK_LEFT
                        + Self::SPARK_WIDTH * (i as f32) / ((Self::HISTORY_LENGTH - 1) as f32),
                    Self::SPARK_BOTTOM + Self::SPARK_HEIGHT * (v - min) / range,
                );
                if let Some(q) = prev {
                    canvas.line(q, p, upp * 1.3, Color::rgba(0.45, 0.9, 1.0, 1.0));
                }
                prev = Some(p);
            }
        }

        let (length, text) = round_length(sim.units, (Self::BAR_ROOM as f64) / zoom);
        let half = (length * zoom * 0.5) as f32;
        let x = viewport.x * 0.5 + 150.0;
        let y = Self::BAR_Y;
        canvas.rounded_rect(
            Rect::from_corners(
                to_view(x - half - 12.0, y - 10.0),
                to_view(x + half + 12.0, y + 10.0),
            ),
            upp * 8.0,
            GLASS,
        );
        canvas.line(
            to_view(x - half, y),
            to_view(x + half, y),
            upp * 1.5,
            Color::WHITE,
        );
        canvas.line(
            to_view(x - half, y - 4.0),
            to_view(x - half, y + 4.0),
            upp * 1.5,
            Color::WHITE,
        );
        canvas.line(
            to_view(x + half, y - 4.0),
            to_view(x + half, y + 4.0),
            upp * 1.5,
            Color::WHITE,
        );
        self.scale_text = text;
    }
}

fn round_length(units: Option<UnitSystem>, about: f64) -> (f64, String) {
    let mut per = 1.0;
    let mut name = "";
    if let Some(u) = units {
        let au = about * u.metres >= 0.02 * AU;
        per = if au { AU } else { 1000.0 } / u.metres;
        name = if au { " AU" } else { " km" };
    }
    let value = about / per;
    let power = 10.0_f64.powf(value.max(1e-300).log10().floor());
    let lead = value / power;
    let mult = if lead >= 5.0 {
        5.0
    } else if lead >= 2.0 {
        2.0
    } else {
        1.0
    };
    let round = mult * power;
    let num = if round >= 1000.0 {
        format_grouped_int(round.round() as i64)
    } else {
        let s = format!("{round:.5}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        s.to_owned()
    };
    (round * per, format!("{num}{name}"))
}

fn wrapped(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut line = 0usize;
    for word in text.split(' ') {
        if line > 0 && line + word.len() + 1 > width {
            result.push('\n');
            line = 0;
        }
        if line > 0 {
            result.push(' ');
            line += 1;
        }
        result.push_str(word);
        line += word.len();
    }
    result
}
