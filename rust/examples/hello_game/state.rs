use glam::{Vec2, Vec3, vec2};
use horizon_camera::Camera2D;
use horizon_core::{Color, Rect};
use horizon_input::{InputEvent, InputState, Key, Phase, PointerKind};

pub const WINDOW_TITLE: &str = "Hello Horizon";
pub const WINDOW_WIDTH: u32 = 1600;
pub const WINDOW_HEIGHT: u32 = 900;

pub const WALL_RGB: Vec3 = Vec3::new(0.45, 0.48, 0.56);
pub const PLAYER_RGB: Vec3 = Vec3::new(0.35, 0.85, 1.0);
pub const TARGET_RGB: Vec3 = Vec3::new(1.0, 0.78, 0.25);
pub const AMBIENT_RGB: Vec3 = Vec3::new(0.14, 0.16, 0.22);

pub const WALL_COLOR: Color = Color::rgb(WALL_RGB.x, WALL_RGB.y, WALL_RGB.z);
pub const PLAYER_COLOR: Color = Color::rgb(PLAYER_RGB.x, PLAYER_RGB.y, PLAYER_RGB.z);
pub const TARGET_COLOR: Color = Color::rgb(TARGET_RGB.x, TARGET_RGB.y, TARGET_RGB.z);

pub const PLAYER_SPEED: f32 = 340.0;
pub const PLAYER_RADIUS: f32 = 18.0;
pub const TARGET_RADIUS: f32 = 14.0;
pub const ARENA_HALF_WIDTH: f32 = 360.0;
pub const ARENA_HALF_HEIGHT: f32 = 220.0;
pub const WALL_THICKNESS: f32 = 16.0;

pub const INITIAL_TARGET_POSITION: Vec2 = Vec2::new(180.0, 90.0);

pub const PLAYER_LIGHT_RADIUS: f32 = 360.0;
pub const PLAYER_LIGHT_INTENSITY: f32 = 1.4;
pub const TARGET_LIGHT_RADIUS: f32 = 220.0;
pub const TARGET_LIGHT_INTENSITY: f32 = 1.2;

pub const TOUCH_DRAG_DEADZONE: f32 = 10.0;
pub const TOUCH_JOYSTICK_RADIUS: f32 = 56.0;

/// Returns the four arena wall rectangles in +Y-up world coordinates, matching C# MainScene.cs.
pub fn arena_wall_rects() -> [Rect; 4] {
    let hw = ARENA_HALF_WIDTH;
    let hh = ARENA_HALF_HEIGHT;
    let t = WALL_THICKNESS;
    [
        // Bottom wall
        Rect::new(-hw - t, -hh - t, (hw + t) * 2.0, t),
        // Top wall
        Rect::new(-hw - t, hh, (hw + t) * 2.0, t),
        // Left wall
        Rect::new(-hw - t, -hh, t, hh * 2.0),
        // Right wall
        Rect::new(hw, -hh, t, hh * 2.0),
    ]
}

/// Computes a responsive camera zoom so desktop (1600x900) stays 1:1 while smaller
/// mobile/WASM viewports still frame the entire arena with margin.
pub fn responsive_zoom(viewport_size: Vec2) -> f32 {
    let needed_w = (ARENA_HALF_WIDTH + WALL_THICKNESS + 28.0) * 2.0;
    let needed_h = (ARENA_HALF_HEIGHT + WALL_THICKNESS + 72.0) * 2.0;
    let w = viewport_size.x.max(1.0);
    let h = viewport_size.y.max(1.0);
    (needed_w / w).max(needed_h / h).max(1.0)
}

#[derive(Debug, Clone, Copy)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub const DEFAULT_SEED: u64 = 0x4865_6C6C_6F48_6F72;

    pub const fn new(seed: u64) -> Self {
        let state = if seed == 0 { Self::DEFAULT_SEED } else { seed };
        Self { state }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f32(&mut self) -> f32 {
        // 24 bits of mantissa mapped uniformly into [0.0, 1.0).
        let bits = (self.next_u64() >> 40) as u32;
        bits as f32 / ((1u32 << 24) as f32)
    }
}

impl Default for DeterministicRng {
    fn default() -> Self {
        Self::new(Self::DEFAULT_SEED)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchControl {
    pub id: u64,
    pub origin: Vec2,
    pub current: Vec2,
}

impl TouchControl {
    /// Virtual joystick vector in world space (+Y up), or `None` when inside the drag deadzone.
    pub fn joystick_vector(&self) -> Option<Vec2> {
        let delta = self.current - self.origin;
        let len = delta.length();
        if len < TOUCH_DRAG_DEADZONE {
            return None;
        }
        // Screen +Y is down, world +Y is up.
        let world_delta = vec2(delta.x, -delta.y);
        Some((world_delta / TOUCH_JOYSTICK_RADIUS).clamp_length_max(1.0))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepResult {
    pub hud_dirty: bool,
    pub score_changed: bool,
    pub lighting_toggled: bool,
}

#[derive(Debug, Clone)]
pub struct HelloGameState {
    pub player_position: Vec2,
    pub target_position: Vec2,
    pub score: u32,
    pub fancy_lighting: bool,
    pub has_toggled_or_scored: bool,
    pub elapsed: f32,
    pub active_touch: Option<TouchControl>,
    pub paused: bool,
    pub rng: DeterministicRng,
}

impl Default for HelloGameState {
    fn default() -> Self {
        Self::new(DeterministicRng::DEFAULT_SEED)
    }
}

impl HelloGameState {
    pub fn new(seed: u64) -> Self {
        Self {
            player_position: Vec2::ZERO,
            target_position: INITIAL_TARGET_POSITION,
            score: 0,
            fancy_lighting: true,
            has_toggled_or_scored: false,
            elapsed: 0.0,
            active_touch: None,
            paused: false,
            rng: DeterministicRng::new(seed),
        }
    }

    pub fn initial_hud_text() -> &'static str {
        "Score: 0  |  Move: WASD / Arrows  |  F: Toggle lighting"
    }

    pub fn lighting_mode_name(&self) -> &'static str {
        if self.fancy_lighting {
            "Shadows + AO"
        } else {
            "Direct"
        }
    }

    pub fn hud_text(&self) -> String {
        if !self.has_toggled_or_scored && self.score == 0 {
            Self::initial_hud_text().to_owned()
        } else {
            format!(
                "Score: {}  |  Lighting: {} (F)  |  Move: WASD / Arrows",
                self.score,
                self.lighting_mode_name()
            )
        }
    }

    pub fn lighting_button_label(&self) -> String {
        format!("Lighting: {} (F)", self.lighting_mode_name())
    }

    pub fn spawn_target(&mut self) {
        self.target_position = vec2(
            self.rng.next_f32() * (ARENA_HALF_WIDTH * 1.6) - ARENA_HALF_WIDTH * 0.8,
            self.rng.next_f32() * (ARENA_HALF_HEIGHT * 1.6) - ARENA_HALF_HEIGHT * 0.8,
        );
    }

    pub fn reset(&mut self) {
        self.score = 0;
        self.player_position = Vec2::ZERO;
        self.has_toggled_or_scored = true;
        self.spawn_target();
    }

    pub fn toggle_lighting(&mut self) {
        self.fancy_lighting = !self.fancy_lighting;
        self.has_toggled_or_scored = true;
    }

    pub fn keyboard_move(input: &InputState) -> Vec2 {
        let raw = vec2(
            input.axis(Key::A, Key::D) + input.axis(Key::Left, Key::Right),
            input.axis(Key::S, Key::W) + input.axis(Key::Down, Key::Up),
        );
        if raw.length_squared() > 1.0 {
            raw.normalize()
        } else {
            raw
        }
    }

    fn update_touch(&mut self, input: &InputState, ui_rects: &[Rect]) {
        if !input.focused {
            self.active_touch = None;
            return;
        }
        for ev in input.events() {
            let InputEvent::Pointer(p) = &ev.event else {
                continue;
            };
            if p.kind != PointerKind::Touch {
                continue;
            }
            match p.phase {
                Phase::Down => {
                    let hits_ui = ui_rects.iter().any(|r| r.contains(p.position));
                    if !hits_ui && self.active_touch.is_none() {
                        self.active_touch = Some(TouchControl {
                            id: p.id,
                            origin: p.position,
                            current: p.position,
                        });
                    }
                }
                Phase::Move => {
                    if let Some(touch) = &mut self.active_touch
                        && touch.id == p.id
                    {
                        touch.current = p.position;
                    }
                }
                Phase::Up | Phase::Cancel => {
                    if self.active_touch.is_some_and(|t| t.id == p.id) {
                        self.active_touch = None;
                    }
                }
            }
        }

        if let Some(touch) = &mut self.active_touch {
            if let Some(contact) = input
                .contacts()
                .find(|c| c.kind == PointerKind::Touch && c.id == touch.id)
            {
                touch.current = contact.position;
            } else if !input
                .events()
                .iter()
                .any(|e| matches!(&e.event, InputEvent::Pointer(p) if p.kind == PointerKind::Touch && p.id == touch.id && p.phase == Phase::Down))
            {
                // Clear stale contact if focus loss or cancel cleared InputState::contacts.
                self.active_touch = None;
            }
        }
    }

    pub fn touch_move(&self, camera: &Camera2D, viewport: Rect) -> Vec2 {
        let Some(touch) = self.active_touch else {
            return Vec2::ZERO;
        };
        if let Some(stick) = touch.joystick_vector() {
            return stick;
        }
        // Stationary tap-and-hold steers toward the touched world coordinate.
        let world = camera.screen_to_world(touch.current, viewport);
        let delta = world - self.player_position;
        if delta.length() > PLAYER_RADIUS * 0.5 {
            delta.normalize()
        } else {
            Vec2::ZERO
        }
    }

    pub fn step(
        &mut self,
        input: &InputState,
        camera: &Camera2D,
        viewport: Rect,
        ui_rects: &[Rect],
        dt: f32,
    ) -> StepResult {
        if !input.focused || self.paused {
            self.active_touch = None;
            return StepResult::default();
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.elapsed += dt;

        self.update_touch(input, ui_rects);

        let mut move_dir = Self::keyboard_move(input) + self.touch_move(camera, viewport);
        if move_dir.length_squared() > 1.0 {
            move_dir = move_dir.normalize();
        }

        self.player_position += move_dir * (PLAYER_SPEED * dt);
        self.player_position = vec2(
            self.player_position.x.clamp(
                -ARENA_HALF_WIDTH + PLAYER_RADIUS,
                ARENA_HALF_WIDTH - PLAYER_RADIUS,
            ),
            self.player_position.y.clamp(
                -ARENA_HALF_HEIGHT + PLAYER_RADIUS,
                ARENA_HALF_HEIGHT - PLAYER_RADIUS,
            ),
        );

        let mut result = StepResult::default();

        if self.player_position.distance(self.target_position) <= PLAYER_RADIUS + TARGET_RADIUS {
            self.score += 1;
            self.has_toggled_or_scored = true;
            self.spawn_target();
            result.score_changed = true;
            result.hud_dirty = true;
        }

        if input.pressed(Key::F) {
            self.toggle_lighting();
            result.lighting_toggled = true;
            result.hud_dirty = true;
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::Pointer;

    const VIEWPORT: Rect = Rect::new(0.0, 0.0, 1600.0, 900.0);

    fn cam() -> Camera2D {
        Camera2D::new(VIEWPORT.size())
    }

    #[test]
    fn initial_state_and_constants_match_csharp_sample() {
        let game = HelloGameState::default();
        assert_eq!(game.player_position, Vec2::ZERO);
        assert_eq!(game.target_position, vec2(180.0, 90.0));
        assert_eq!(game.score, 0);
        assert!(game.fancy_lighting);
        assert_eq!(
            game.hud_text(),
            "Score: 0  |  Move: WASD / Arrows  |  F: Toggle lighting"
        );
        assert_eq!(arena_wall_rects().len(), 4);
    }

    #[test]
    fn wasd_and_arrow_movement_normalizes_and_clamps_to_arena() {
        let mut game = HelloGameState::default();
        let camera = cam();
        let mut input = InputState::default();

        // Diagonal movement D + W should be normalized to unit length.
        input.push(InputEvent::key(Key::D, true));
        input.push(InputEvent::key(Key::W, true));
        game.step(&input, &camera, VIEWPORT, &[], 0.5);
        input.end_frame();

        let expected = vec2(1.0, 1.0).normalize() * (PLAYER_SPEED * 0.5);
        assert!((game.player_position - expected).length() < 0.01);

        // Hold right + up until clamped against top-right arena wall.
        for _ in 0..20 {
            game.step(&input, &camera, VIEWPORT, &[], 0.2);
            input.end_frame();
        }
        assert!((game.player_position.x - (ARENA_HALF_WIDTH - PLAYER_RADIUS)).abs() < 1e-4);
        assert!((game.player_position.y - (ARENA_HALF_HEIGHT - PLAYER_RADIUS)).abs() < 1e-4);

        // Release D+W and move with ArrowLeft + ArrowDown.
        input.push(InputEvent::key(Key::D, false));
        input.push(InputEvent::key(Key::W, false));
        input.push(InputEvent::key(Key::Left, true));
        input.push(InputEvent::key(Key::Down, true));
        let before = game.player_position;
        game.step(&input, &camera, VIEWPORT, &[], 0.25);
        assert!(game.player_position.x < before.x);
        assert!(game.player_position.y < before.y);
    }

    #[test]
    fn collecting_target_increments_score_and_spawns_within_bounds() {
        let mut game = HelloGameState::new(42);
        let camera = cam();
        let mut input = InputState::default();

        // Place player just shy of target pickup radius, then move into it.
        game.player_position = vec2(140.0, 90.0);
        input.push(InputEvent::key(Key::D, true));
        let res = game.step(&input, &camera, VIEWPORT, &[], 0.1);
        assert!(res.score_changed);
        assert!(res.hud_dirty);
        assert_eq!(game.score, 1);
        assert_ne!(game.target_position, INITIAL_TARGET_POSITION);
        assert!(game.target_position.x.abs() <= ARENA_HALF_WIDTH * 0.8 + 1e-4);
        assert!(game.target_position.y.abs() <= ARENA_HALF_HEIGHT * 0.8 + 1e-4);
        assert_eq!(
            game.hud_text(),
            "Score: 1  |  Lighting: Shadows + AO (F)  |  Move: WASD / Arrows"
        );
    }

    #[test]
    fn f_key_toggles_lighting_mode_and_reset_restores_initial_position() {
        let mut game = HelloGameState::new(7);
        let camera = cam();
        let mut input = InputState::default();

        input.push(InputEvent::key(Key::F, true));
        let res = game.step(&input, &camera, VIEWPORT, &[], 0.016);
        assert!(res.lighting_toggled);
        assert!(!game.fancy_lighting);
        assert_eq!(
            game.hud_text(),
            "Score: 0  |  Lighting: Direct (F)  |  Move: WASD / Arrows"
        );
        input.end_frame();

        game.score = 4;
        game.player_position = vec2(100.0, -50.0);
        game.reset();
        assert_eq!(game.score, 0);
        assert_eq!(game.player_position, Vec2::ZERO);
        assert_eq!(
            game.hud_text(),
            "Score: 0  |  Lighting: Direct (F)  |  Move: WASD / Arrows"
        );
    }

    #[test]
    fn touch_drag_moves_player_and_ignores_ui_button_touches() {
        let mut game = HelloGameState::default();
        let camera = cam();
        let mut input = InputState::default();
        let reset_bounds = Rect::new(1500.0, 20.0, 80.0, 36.0);

        // Touch starting on Reset UI button must NOT initiate steering.
        input.push(InputEvent::Pointer(Pointer::touch(
            1,
            Phase::Down,
            vec2(1520.0, 30.0),
            1.0,
        )));
        game.step(&input, &camera, VIEWPORT, &[reset_bounds], 0.1);
        assert!(game.active_touch.is_none());
        assert_eq!(game.player_position, Vec2::ZERO);
        input.end_frame();

        input.push(InputEvent::Pointer(Pointer::touch(
            1,
            Phase::Up,
            vec2(1520.0, 30.0),
            0.0,
        )));
        game.step(&input, &camera, VIEWPORT, &[reset_bounds], 0.016);
        input.end_frame();

        // Touch on playfield and drag upward (-Y screen = +Y world).
        input.push(InputEvent::Pointer(Pointer::touch(
            2,
            Phase::Down,
            vec2(300.0, 500.0),
            1.0,
        )));
        input.push(InputEvent::Pointer(Pointer::touch(
            2,
            Phase::Move,
            vec2(300.0, 444.0),
            1.0,
        )));
        game.step(&input, &camera, VIEWPORT, &[reset_bounds], 0.25);
        assert!(game.active_touch.is_some());
        assert!(game.player_position.y > 60.0);
        assert!(game.player_position.x.abs() < 1e-4);
        input.end_frame();

        // Releasing touch stops touch movement.
        input.push(InputEvent::Pointer(Pointer::touch(
            2,
            Phase::Up,
            vec2(300.0, 444.0),
            0.0,
        )));
        let pos_after_release = game.player_position;
        game.step(&input, &camera, VIEWPORT, &[reset_bounds], 0.25);
        assert!(game.active_touch.is_none());
        assert_eq!(game.player_position, pos_after_release);
    }
}
