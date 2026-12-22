//! Rust port of `horizon/samples/HelloGame`: move a glowing player with
//! WASD, Arrow keys, or touch, collect targets, toggle lighting with `F`,
//! and track score / reset with Horizon UI controls.

#[path = "hello_game/state.rs"]
mod state;

use horizon::layout::Style;
use horizon::lighting::{AmbientOcclusion2D, EmissiveSource2D, Light2D, Lighting2D};
use horizon::prelude::*;
use horizon::ui::{
    Action, Ui, WidgetId,
    controls::{Button, Label},
};
use state::{
    AMBIENT_RGB, ARENA_HALF_HEIGHT, ARENA_HALF_WIDTH, HelloGameState, PLAYER_COLOR,
    PLAYER_LIGHT_INTENSITY, PLAYER_LIGHT_RADIUS, PLAYER_RADIUS, PLAYER_RGB, TARGET_COLOR,
    TARGET_LIGHT_INTENSITY, TARGET_LIGHT_RADIUS, TARGET_RADIUS, TARGET_RGB, TOUCH_JOYSTICK_RADIUS,
    WALL_COLOR, WALL_THICKNESS, WINDOW_HEIGHT, WINDOW_TITLE, WINDOW_WIDTH, arena_wall_rects,
    responsive_zoom,
};

const FLOOR_COLS: usize = 18;
const FLOOR_ROWS: usize = 11;

pub struct HelloGameScene {
    pub state: HelloGameState,
    pub camera: Camera2D,
    pub lighting: Lighting2D,
    pub ui: Ui,
    pub score_label: WidgetId,
    pub reset_button: WidgetId,
    pub lighting_button: WidgetId,
    #[cfg(not(target_arch = "wasm32"))]
    trace: bool,
    layout_narrow: Option<bool>,
}

impl Default for HelloGameScene {
    fn default() -> Self {
        Self::new()
    }
}

impl HelloGameScene {
    pub fn new() -> Self {
        Self::with_seed(state::DeterministicRng::DEFAULT_SEED)
    }

    pub fn with_seed(seed: u64) -> Self {
        let state = HelloGameState::new(seed);
        let mut ui = Ui::new();

        let mut label = Label::new(HelloGameState::initial_hud_text());
        label.size = 16.0;
        let score_label = ui.add(label);
        ui.set_name(score_label, "score_label");
        ui.set_style(
            score_label,
            Style {
                position: vec2(24.0, 24.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );

        let reset_button = ui.add(Button::new("Reset"));
        ui.set_name(reset_button, "reset_button");
        ui.set_style(
            reset_button,
            Style {
                position: vec2(-24.0, 24.0),
                anchor: Origin::TopRight,
                pivot: Some(Origin::TopRight),
                ..Default::default()
            },
        );

        let lighting_button = ui.add(Button::new(state.lighting_button_label()));
        ui.set_name(lighting_button, "lighting_button");
        ui.set_style(
            lighting_button,
            Style {
                position: vec2(-24.0, 64.0),
                anchor: Origin::TopRight,
                pivot: Some(Origin::TopRight),
                ..Default::default()
            },
        );

        let mut lighting = Lighting2D::new(AMBIENT_RGB);
        lighting.ambient_occlusion = AmbientOcclusion2D {
            enabled: state.fancy_lighting,
            radius: 22.0,
            strength: 0.72,
            samples: 8,
            direct_strength: 0.35,
        };
        lighting.add_light(Light2D {
            position: state.player_position,
            color: PLAYER_RGB,
            radius: PLAYER_LIGHT_RADIUS,
            intensity: PLAYER_LIGHT_INTENSITY,
            attenuation: 2.0,
            size: 12.0,
            height: 48.0,
            glow: 0.32,
            cast_shadows: state.fancy_lighting,
            enabled: true,
            ..Light2D::default()
        });
        lighting.add_light(Light2D {
            position: state.target_position,
            color: TARGET_RGB,
            radius: TARGET_LIGHT_RADIUS,
            intensity: TARGET_LIGHT_INTENSITY,
            attenuation: 2.0,
            size: 10.0,
            height: 42.0,
            glow: 0.28,
            cast_shadows: state.fancy_lighting,
            enabled: true,
            ..Light2D::default()
        });
        lighting.add_emissive(
            EmissiveSource2D::point(state.player_position, PLAYER_RGB, 42.0, 0.55).with_glow(0.38),
        );
        lighting.add_emissive(
            EmissiveSource2D::point(state.target_position, TARGET_RGB, 34.0, 0.45).with_glow(0.32),
        );
        for rect in arena_wall_rects() {
            lighting.add_occluder(rect);
        }

        let camera = Camera2D::new(vec2(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32));

        Self {
            state,
            camera,
            lighting,
            ui,
            score_label,
            reset_button,
            lighting_button,
            #[cfg(not(target_arch = "wasm32"))]
            trace: std::env::var_os("HORIZON_GAME_TRACE").is_some(),
            layout_narrow: None,
        }
    }

    fn sync_lighting(&mut self) {
        self.lighting.time = self.state.elapsed;
        self.lighting.ambient_occlusion.enabled = self.state.fancy_lighting;
        let pulse = 1.0 + 0.08 * (self.state.elapsed * 3.5).sin();

        if let Some(player_light) = self.lighting.lights.get_mut(0) {
            player_light.position = self.state.player_position;
            player_light.cast_shadows = self.state.fancy_lighting;
            player_light.glow = if self.state.fancy_lighting {
                0.34
            } else {
                0.18
            };
        }
        if let Some(target_light) = self.lighting.lights.get_mut(1) {
            target_light.position = self.state.target_position;
            target_light.cast_shadows = self.state.fancy_lighting;
            target_light.glow = if self.state.fancy_lighting {
                0.28 * pulse
            } else {
                0.15 * pulse
            };
        }
        if let Some(player_em) = self.lighting.emissive.get_mut(0) {
            player_em.position = self.state.player_position;
        }
        if let Some(target_em) = self.lighting.emissive.get_mut(1) {
            target_em.position = self.state.target_position;
            target_em.intensity = 0.45 * pulse;
        }
    }

    fn sync_hud(&mut self) {
        let hud_text = self.state.hud_text();
        if let Some(label) = self.ui.get_mut::<Label>(self.score_label) {
            label.set_text(hud_text);
        }
        let button_text = self.state.lighting_button_label();
        if let Some(button) = self.ui.get_mut::<Button>(self.lighting_button) {
            button.label = button_text;
        }
    }

    fn sync_camera(&mut self, viewport: Rect) {
        let size = viewport.size();
        if size.x > 0.0 && size.y > 0.0 {
            self.camera.view_size = size;
            self.camera.zoom = responsive_zoom(size);

            let narrow = size.x < 720.0;
            if self.layout_narrow != Some(narrow) {
                self.layout_narrow = Some(narrow);
                if let Some(label) = self.ui.get_mut::<Label>(self.score_label) {
                    label.size = if narrow { 13.5 } else { 16.0 };
                }
                let button_top = if narrow { 52.0 } else { 24.0 };
                let button_gap = if narrow { 38.0 } else { 40.0 };
                if let Some(style) = self.ui.style_mut(self.reset_button) {
                    style.position = vec2(-24.0, button_top);
                }
                if let Some(style) = self.ui.style_mut(self.lighting_button) {
                    style.position = vec2(-24.0, button_top + button_gap);
                }
            }
        }
    }

    fn draw_arena_floor(&self, canvas: &mut Canvas) {
        let tile_w = (ARENA_HALF_WIDTH * 2.0) / FLOOR_COLS as f32;
        let tile_h = (ARENA_HALF_HEIGHT * 2.0) / FLOOR_ROWS as f32;
        let even = Color::rgb(0.32, 0.36, 0.45);
        let odd = Color::rgb(0.28, 0.32, 0.40);

        for row in 0..FLOOR_ROWS {
            for col in 0..FLOOR_COLS {
                let x = -ARENA_HALF_WIDTH + col as f32 * tile_w;
                let y = -ARENA_HALF_HEIGHT + row as f32 * tile_h;
                let color = if (row + col) % 2 == 0 { even } else { odd };
                canvas.fill_rect(Rect::new(x, y, tile_w + 0.5, tile_h + 0.5), color);
            }
        }
    }

    fn draw_walls(&self, canvas: &mut Canvas) {
        for wall in arena_wall_rects() {
            canvas.fill_rect(wall, WALL_COLOR);
        }
    }

    fn draw_entities(&self, canvas: &mut Canvas) {
        canvas.circle(self.state.target_position, TARGET_RADIUS, TARGET_COLOR);
        canvas.stroke_circle(
            self.state.target_position,
            TARGET_RADIUS + 2.5,
            1.5,
            Color::rgba(TARGET_RGB.x, TARGET_RGB.y, TARGET_RGB.z, 0.72),
        );

        canvas.circle(self.state.player_position, PLAYER_RADIUS, PLAYER_COLOR);
        canvas.stroke_circle(
            self.state.player_position,
            PLAYER_RADIUS + 1.5,
            2.0,
            Color::rgba(0.85, 0.98, 1.0, 0.85),
        );
    }

    fn draw_touch_overlay(&self, canvas: &mut Canvas) {
        let Some(touch) = self.state.active_touch else {
            return;
        };
        canvas.circle(
            touch.origin,
            TOUCH_JOYSTICK_RADIUS,
            Color::rgba(0.35, 0.85, 1.0, 0.08),
        );
        canvas.stroke_circle(
            touch.origin,
            TOUCH_JOYSTICK_RADIUS,
            2.0,
            Color::rgba(0.35, 0.85, 1.0, 0.40),
        );
        let offset = (touch.current - touch.origin).clamp_length_max(TOUCH_JOYSTICK_RADIUS);
        canvas.circle(
            touch.origin + offset,
            16.0,
            Color::rgba(0.35, 0.85, 1.0, 0.55),
        );
    }
}

impl Scene for HelloGameScene {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        self.sync_camera(ctx.viewport);
        self.sync_lighting();
        self.sync_hud();
    }

    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        self.sync_camera(ctx.viewport);
        self.sync_lighting();
    }

    fn on_suspended(&mut self, _ctx: &mut SceneContext<'_>) {
        self.state.paused = true;
        self.state.active_touch = None;
    }

    fn on_resumed(&mut self, ctx: &mut SceneContext<'_>) {
        self.state.paused = false;
        self.sync_camera(ctx.viewport);
        self.sync_lighting();
    }

    fn on_returned(&mut self, ctx: &mut SceneContext<'_>) {
        self.state.paused = false;
        self.sync_camera(ctx.viewport);
        self.sync_lighting();
    }

    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        self.sync_camera(ctx.viewport);
        ctx.update_ui(&mut self.ui, dt);

        let mut hud_dirty = false;
        let actions: Vec<(WidgetId, Action)> = self.ui.drain_actions().collect();
        for (id, action) in actions {
            if action == Action::Pressed {
                if id == self.reset_button {
                    self.state.reset();
                    hud_dirty = true;
                } else if id == self.lighting_button {
                    self.state.toggle_lighting();
                    hud_dirty = true;
                }
            }
        }

        let mut ui_rects = Vec::with_capacity(3);
        for id in [self.score_label, self.reset_button, self.lighting_button] {
            if let Some(bounds) = self.ui.bounds(id) {
                ui_rects.push(bounds);
            }
        }

        let step = self
            .state
            .step(ctx.input, &self.camera, ctx.viewport, &ui_rects, dt);
        #[cfg(not(target_arch = "wasm32"))]
        if self.trace
            && ((ctx.runtime * 4.).fract() < dt as f64 * 4.
                || ctx
                    .input
                    .events()
                    .iter()
                    .any(|e| matches!(e.event, InputEvent::Key { .. } | InputEvent::Focus(_))))
        {
            for edge in ctx.input.events() {
                if matches!(edge.event, InputEvent::Key { .. } | InputEvent::Focus(_)) {
                    eprintln!(
                        "[Event] runtime={:.4} timestamp={:.4} dt={:.5} {:?}",
                        ctx.runtime, edge.time, dt, edge.event
                    );
                }
            }
            eprintln!(
                "[HelloGame] {:.3} {} {} {} {} {} {} {:?}",
                ctx.runtime,
                dt,
                self.state.player_position.x,
                self.state.player_position.y,
                self.state.score,
                self.state.fancy_lighting,
                ctx.input.focused,
                ctx.input.keys_down().collect::<Vec<_>>()
            );
        }
        hud_dirty |= step.hud_dirty;

        self.sync_lighting();
        if hud_dirty {
            self.sync_hud();
        }
    }

    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        frame.clear_color = Color::rgb8(14, 16, 22);
        self.sync_camera(ctx.viewport);
        self.sync_lighting();

        let world_transform = self.camera.transform(ctx.viewport);
        frame.canvas.transformed(world_transform, |c| {
            self.draw_arena_floor(c);
            self.draw_walls(c);
            self.draw_entities(c);
        });
        frame.lighting = Some((self.lighting.clone(), self.camera.bounds()));

        self.draw_touch_overlay(&mut frame.ui_canvas);
        frame.draw_ui(&mut self.ui);
    }
}

fn build_config() -> EngineConfig {
    let mut config = EngineConfig::new(WINDOW_TITLE, WINDOW_WIDTH, WINDOW_HEIGHT);
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".into());
    }
    config
}

fn main() -> Result<(), horizon::RunError> {
    let result = GameEngine::new(build_config()).run(HelloGameScene::new());
    #[cfg(target_arch = "wasm32")]
    if let Err(ref err) = result {
        web_sys::console::error_1(&format!("HelloGame failed: {err}").into());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon::input::{Phase, Pointer};

    fn new_engine() -> GameEngine {
        let mut engine = GameEngine::new(EngineConfig::new(WINDOW_TITLE, 1600, 900));
        engine.start(HelloGameScene::with_seed(12345));
        engine.tick(0.0);
        engine
    }

    #[test]
    fn engine_runs_wasd_movement_and_collects_target_with_hud_update() {
        let mut engine = new_engine();

        // Move right toward target at (180, 90): start at (0, 0), move right then up.
        engine.push_input(InputEvent::key(Key::D, true));
        for _ in 0..3 {
            engine.tick(0.18);
        }
        engine.push_input(InputEvent::key(Key::D, false));

        engine.push_input(InputEvent::key(Key::W, true));
        for _ in 0..2 {
            engine.tick(0.15);
        }
        engine.push_input(InputEvent::key(Key::W, false));

        let scene = engine.scenes.active::<HelloGameScene>().unwrap();
        assert_eq!(scene.state.score, 1);
        assert_eq!(
            scene.lighting.lights[0].position,
            scene.state.player_position
        );
        assert_eq!(
            scene.lighting.lights[1].position,
            scene.state.target_position
        );
        let label = scene.ui.get::<Label>(scene.score_label).unwrap();
        assert!(
            label
                .text()
                .starts_with("Score: 1  |  Lighting: Shadows + AO (F)")
        );
        assert!(!engine.frame().canvas.is_empty());
    }

    #[test]
    fn engine_toggles_lighting_on_f_and_resets_via_ui_button_click() {
        let mut engine = new_engine();

        engine.push_input(InputEvent::key(Key::F, true));
        engine.tick(0.016);
        engine.push_input(InputEvent::key(Key::F, false));
        engine.tick(0.016);

        let scene = engine.scenes.active::<HelloGameScene>().unwrap();
        assert!(!scene.state.fancy_lighting);
        assert!(!scene.lighting.lights[0].cast_shadows);
        assert!(!scene.lighting.lights[1].cast_shadows);
        let label = scene.ui.get::<Label>(scene.score_label).unwrap();
        assert!(label.text().contains("Lighting: Direct (F)"));

        // Move player away from origin before clicking Reset.
        engine.push_input(InputEvent::key(Key::D, true));
        engine.tick(0.2);
        engine.push_input(InputEvent::key(Key::D, false));
        engine.tick(0.016);

        let reset_center = engine
            .scenes
            .active::<HelloGameScene>()
            .unwrap()
            .ui
            .bounds(
                engine
                    .scenes
                    .active::<HelloGameScene>()
                    .unwrap()
                    .reset_button,
            )
            .expect("reset button laid out")
            .center();

        engine.push_input(InputEvent::mouse(MouseButton::Left, true, reset_center));
        engine.tick(0.016);
        engine.push_input(InputEvent::mouse(MouseButton::Left, false, reset_center));
        engine.tick(0.016);

        let scene = engine.scenes.active::<HelloGameScene>().unwrap();
        assert_eq!(scene.state.score, 0);
        assert_eq!(scene.state.player_position, Vec2::ZERO);
    }

    #[test]
    fn engine_touch_steers_player_and_taps_reset_button() {
        let mut engine = new_engine();

        // Touch drag on playfield moves player right (+X) and up (+Y = -Y screen).
        engine.push_input(InputEvent::Pointer(Pointer::touch(
            10,
            Phase::Down,
            vec2(200.0, 500.0),
            1.0,
        )));
        engine.push_input(InputEvent::Pointer(Pointer::touch(
            10,
            Phase::Move,
            vec2(256.0, 444.0),
            1.0,
        )));
        engine.tick(0.2);

        let moved = engine
            .scenes
            .active::<HelloGameScene>()
            .unwrap()
            .state
            .player_position;
        assert!(moved.x > 20.0 && moved.y > 20.0);

        engine.push_input(InputEvent::Pointer(Pointer::touch(
            10,
            Phase::Up,
            vec2(256.0, 444.0),
            0.0,
        )));
        engine.tick(0.016);

        // Touch tap on Reset button resets player back to origin.
        let reset_center = engine
            .scenes
            .active::<HelloGameScene>()
            .unwrap()
            .ui
            .bounds(
                engine
                    .scenes
                    .active::<HelloGameScene>()
                    .unwrap()
                    .reset_button,
            )
            .expect("reset button bounds")
            .center();

        engine.push_input(InputEvent::Pointer(Pointer::touch(
            11,
            Phase::Down,
            reset_center,
            1.0,
        )));
        engine.tick(0.016);
        engine.push_input(InputEvent::Pointer(Pointer::touch(
            11,
            Phase::Up,
            reset_center,
            0.0,
        )));
        engine.tick(0.016);

        let scene = engine.scenes.active::<HelloGameScene>().unwrap();
        assert_eq!(scene.state.player_position, Vec2::ZERO);
    }

    #[test]
    fn responsive_camera_frames_arena_on_small_mobile_wasm_viewport() {
        let mut engine = new_engine();
        engine.resize([390, 844], 1.0);
        engine.tick(0.016);

        let scene = engine.scenes.active::<HelloGameScene>().unwrap();
        assert!(scene.camera.zoom > 1.0);
        let left_wall_screen = scene.camera.world_to_screen(
            vec2(-ARENA_HALF_WIDTH - WALL_THICKNESS, 0.0),
            engine.viewport(),
        );
        let right_wall_screen = scene.camera.world_to_screen(
            vec2(ARENA_HALF_WIDTH + WALL_THICKNESS, 0.0),
            engine.viewport(),
        );
        assert!(left_wall_screen.x >= 0.0);
        assert!(right_wall_screen.x <= 390.0);
    }
}
