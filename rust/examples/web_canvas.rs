//! Interactive 2D WebGPU canvas example using shared `EngineConfig` and `GameEngine::run`.
//!
//! Runs natively with `cargo run --no-default-features --features assets,audio --example web_canvas` and in a
//! browser via `horizon/rust/web/build.ps1` (reusing `<canvas id="horizon-canvas">`).

use horizon::graphics::BlendMode;
use horizon::input::{Phase, PointerKind};
use horizon::prelude::*;
use std::collections::VecDeque;
use std::f32::consts::TAU;

#[cfg(all(feature = "assets", any(test, target_arch = "wasm32")))]
#[path = "web_canvas/languages.rs"]
mod languages;

const CANVAS_ID: &str = "horizon-canvas";
const MAX_ORBS: usize = 240;
const MAX_RIPPLES: usize = 32;
const TRAIL_POINTS: usize = 28;

#[derive(Clone, Debug)]
struct Orb {
    pos: Vec2,
    vel: Vec2,
    radius: f32,
    hue: f32,
    life: f32,
    max_life: f32,
}

#[derive(Clone, Debug)]
struct Ripple {
    center: Vec2,
    radius: f32,
    max_radius: f32,
    color: Color,
    alpha: f32,
}

struct WebCanvasScene {
    ui_font: Font,
    mono_font: Font,
    player_pos: Vec2,
    player_vel: Vec2,
    player_angle: f32,
    trail: VecDeque<Vec2>,
    orbs: Vec<Orb>,
    ripples: Vec<Ripple>,
    spawn_accum: f32,
    brush_scale: f32,
    preset: String,
    audio: &'static str,
    #[cfg(all(target_arch = "wasm32", feature = "assets"))]
    languages: languages::browser::Languages,
    #[cfg(all(target_arch = "wasm32", feature = "assets"))]
    pending: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
    show_grid: bool,
    paused: bool,
    focused: bool,
    last_dt: f32,
    last_viewport: Vec2,
    resize_count: u32,
    rng_state: u64,
    initialized_pos: bool,
}

impl WebCanvasScene {
    fn new() -> Self {
        Self {
            ui_font: Font::inter(),
            mono_font: Font::mono(),
            player_pos: Vec2::ZERO,
            player_vel: Vec2::ZERO,
            player_angle: -0.4,
            trail: VecDeque::with_capacity(TRAIL_POINTS),
            orbs: Vec::with_capacity(MAX_ORBS),
            ripples: Vec::with_capacity(MAX_RIPPLES),
            spawn_accum: 0.0,
            brush_scale: 1.0,
            preset: "Drop a brush.txt (0.45 to 2.5)".into(),
            audio: "off",
            #[cfg(all(target_arch = "wasm32", feature = "assets"))]
            languages: Default::default(),
            #[cfg(all(target_arch = "wasm32", feature = "assets"))]
            pending: None,
            show_grid: true,
            paused: false,
            focused: true,
            last_dt: 1.0 / 60.0,
            last_viewport: Vec2::ZERO,
            resize_count: 0,
            rng_state: 0x5EED_CAFE_1234_ABCD,
            initialized_pos: false,
        }
    }

    fn apply_brush(&mut self, name: &str, bytes: &[u8]) {
        let scale = (bytes.len() <= 64)
            .then(|| std::str::from_utf8(bytes).ok()?.trim().parse::<f32>().ok())
            .flatten()
            .filter(|v| (0.45..=2.5).contains(v));
        self.preset = if let Some(value) = scale {
            self.brush_scale = value;
            format!("{name} loaded at {value:.2}x")
        } else {
            format!("Invalid {name}. Drop a number between 0.45 and 2.5.")
        };
        #[cfg(target_arch = "wasm32")]
        if let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(CANVAS_ID))
        {
            let _ = canvas.set_attribute("data-brush-preset", &format!("{:.2}", self.brush_scale));
        }
    }
    fn next_f32(&mut self) -> f32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let bits = ((self.rng_state >> 40) as u32) as f32;
        bits / ((1u32 << 24) as f32)
    }

    fn hue_color(hue: f32, alpha: f32) -> Color {
        let t = (hue.rem_euclid(1.0)) * TAU;
        let r = 0.55 + 0.42 * t.cos();
        let g = 0.55 + 0.42 * (t - TAU / 3.0).cos();
        let b = 0.58 + 0.40 * (t + TAU / 3.0).cos();
        Color::rgba(
            r.clamp(0.0, 1.0),
            g.clamp(0.0, 1.0),
            b.clamp(0.0, 1.0),
            alpha,
        )
    }

    fn reset(&mut self, viewport: Rect) {
        self.orbs.clear();
        self.ripples.clear();
        self.trail.clear();
        self.player_pos = viewport.center();
        self.player_vel = Vec2::ZERO;
        self.brush_scale = 1.0;
        self.paused = false;
        self.seed_orbiters(viewport, 18);
    }

    fn seed_orbiters(&mut self, viewport: Rect, count: usize) {
        let center = viewport.center();
        let spread = viewport.size().min_element().max(120.0) * 0.28;
        for i in 0..count {
            let angle = (i as f32 / count.max(1) as f32) * TAU;
            let dist = spread * (0.45 + 0.55 * self.next_f32());
            let pos = center + Vec2::new(angle.cos(), angle.sin()) * dist;
            let tangent = Vec2::new(-angle.sin(), angle.cos()) * (70.0 + 60.0 * self.next_f32());
            let radius = 7.0 + 7.0 * self.next_f32();
            self.spawn_orb(pos, tangent, radius, i as f32 / count as f32);
        }
    }

    fn spawn_orb(&mut self, pos: Vec2, vel: Vec2, radius: f32, hue: f32) {
        if self.orbs.len() >= MAX_ORBS {
            self.orbs.remove(0);
        }
        let max_life = 14.0 + 8.0 * self.next_f32();
        self.orbs.push(Orb {
            pos,
            vel,
            radius: radius * self.brush_scale,
            hue,
            life: 0.0,
            max_life,
        });
    }

    fn spawn_ripple(&mut self, center: Vec2, max_radius: f32, color: Color) {
        if self.ripples.len() >= MAX_RIPPLES {
            self.ripples.remove(0);
        }
        self.ripples.push(Ripple {
            center,
            radius: 6.0,
            max_radius,
            color,
            alpha: 0.85,
        });
    }

    fn emit_burst(&mut self, origin: Vec2, count: usize, speed: f32, base_hue: f32) {
        for i in 0..count {
            let angle = (i as f32 / count.max(1) as f32) * TAU + 0.25 * self.next_f32();
            let dir = Vec2::new(angle.cos(), angle.sin());
            let spd = speed * (0.65 + 0.65 * self.next_f32());
            let radius = 5.0 + 6.0 * self.next_f32();
            self.spawn_orb(
                origin + dir * 6.0,
                dir * spd,
                radius,
                base_hue + i as f32 * 0.04,
            );
        }
        self.spawn_ripple(
            origin,
            140.0 * self.brush_scale,
            Self::hue_color(base_hue, 0.9),
        );
    }

    fn draw_label(
        frame: &mut Frame,
        font: &Font,
        text: &str,
        at: Vec2,
        px: f32,
        scale_factor: f32,
        color: Color,
    ) -> Vec2 {
        let layout = font.layout(text, px);
        frame.draw_text(font, &layout, at, px, scale_factor.max(1.0), color);
        layout.size
    }
}

impl Scene for WebCanvasScene {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        self.last_viewport = ctx.viewport.size();
        self.player_pos = ctx.viewport.center();
        self.initialized_pos = true;
        self.seed_orbiters(ctx.viewport, 20);
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        {
            use horizon::content::{ContentSource, FetchSource};
            use std::io::Read;
            let base = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id(CANVAS_ID))
                .and_then(|e| e.get_attribute("data-assets"));
            let Some(base) = base else {
                self.preset = "Missing bundle asset URL".into();
                return;
            };
            let fetch = FetchSource::new(base);
            self.languages.start(&fetch);
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            self.preset = "Fetching brush.txt".into();
            wasm_bindgen_futures::spawn_local(async move {
                let result = async {
                    fetch.fetch("brush.txt").await.map_err(|e| e.to_string())?;
                    let mut bytes = Vec::new();
                    fetch
                        .source()
                        .open_read("brush.txt")
                        .and_then(|r| r.take(65).read_to_end(&mut bytes))
                        .map_err(|e| e.to_string())?;
                    Ok(bytes)
                }
                .await;
                let _ = tx.send(result);
            });
        }
    }

    fn file_dropped_data(&mut self, _: &mut SceneContext<'_>, name: String, data: Vec<u8>) {
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        {
            self.pending = None;
        }
        self.apply_brush(&name, &data);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn file_dropped(&mut self, _: &mut SceneContext<'_>, path: std::path::PathBuf) {
        use std::io::Read;
        let mut data = Vec::new();
        match std::fs::File::open(&path).and_then(|f| f.take(65).read_to_end(&mut data)) {
            Ok(_) => self.apply_brush(&path.display().to_string(), &data),
            Err(e) => self.preset = e.to_string(),
        }
    }

    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        let size = ctx.viewport.size();
        if !self.initialized_pos {
            self.player_pos = ctx.viewport.center();
            self.last_viewport = size;
            self.initialized_pos = true;
        } else if (size - self.last_viewport).length_squared() > 0.25 {
            self.last_viewport = size;
            self.resize_count += 1;
            self.player_pos = self.player_pos.clamp(
                Vec2::splat(24.0),
                (size - Vec2::splat(24.0)).max(Vec2::splat(24.0)),
            );
        }

        if dt > 0.0 {
            self.last_dt = self.last_dt * 0.85 + dt * 0.15;
        }
        self.focused = ctx.input.focused;
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        self.languages
            .update(self.focused && ctx.input.pressed(Key::L));
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    match result {
                        Ok(bytes) => self.apply_brush("brush.txt", &bytes),
                        Err(e) => self.preset = format!("Fetch failed: {e}"),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.preset = "Fetch cancelled".into()
                }
                Err(_) => {}
            }
        }
        #[cfg(feature = "audio")]
        if let Some(audio) = ctx.resources.get::<horizon::sound::AudioSystem>() {
            self.audio = if !audio.is_open() {
                "unavailable"
            } else if audio.is_paused() {
                "paused"
            } else if audio.device().needs_unlock() {
                "tap to enable"
            } else {
                "ready"
            };
            if ctx.input.pressed(Key::Space) || ctx.input.button(MouseButton::Left).pressed {
                use horizon::audio::{AudioBus, Sound};
                let samples: Vec<_> = (0..4800)
                    .flat_map(|i| {
                        let t = i as f32 / 48000.;
                        let y = 0.15 * (TAU * 440. * t).sin() * (1. - 10. * t);
                        [y, y]
                    })
                    .collect();
                match Sound::from_levels(&samples, 48000, "brush") {
                    Ok(sound) => {
                        audio
                            .mixer()
                            .play(Some(&sound), AudioBus::Effects, 1., 1., 0., false);
                    }
                    Err(_) => self.audio = "clip error",
                }
            }
        }

        if !self.focused {
            self.spawn_accum = 0.0;
            return;
        }

        if ctx.input.pressed(Key::P) {
            self.paused = !self.paused;
        }
        if ctx.input.pressed(Key::G) {
            self.show_grid = !self.show_grid;
        }
        if ctx.input.pressed(Key::C) {
            self.orbs.clear();
            self.ripples.clear();
        }
        if ctx.input.pressed(Key::R) {
            self.reset(ctx.viewport);
        }

        if ctx.input.scroll.y.abs() > 0.001 {
            self.brush_scale = (self.brush_scale + ctx.input.scroll.y * 0.12).clamp(0.45, 2.5);
        }

        let move_x = ctx.input.axis(Key::A, Key::D) + ctx.input.axis(Key::Left, Key::Right);
        let move_y = ctx.input.axis(Key::W, Key::S) + ctx.input.axis(Key::Up, Key::Down);
        let move_dir = Vec2::new(move_x, move_y).clamp_length_max(1.0);

        if ctx.input.pressed(Key::Space) {
            self.emit_burst(self.player_pos, 14, 210.0, (ctx.time as f32) * 0.15);
        }

        let mouse = ctx.input.mouse;
        let mouse_inside = ctx.viewport.contains(mouse);
        let touch_pos = ctx
            .input
            .contacts()
            .find(|c| c.kind == PointerKind::Touch)
            .map(|c| c.position);
        for ev in ctx.input.events() {
            if let InputEvent::Pointer(p) = &ev.event
                && p.kind == PointerKind::Touch
                && p.phase == Phase::Down
                && ctx.viewport.contains(p.position)
            {
                self.spawn_ripple(
                    p.position,
                    95.0 * self.brush_scale,
                    Color::rgb8(95, 220, 255),
                );
            }
        }
        let paint_pos = if ctx.input.button(MouseButton::Left).down && mouse_inside {
            if ctx.input.button(MouseButton::Left).pressed {
                self.spawn_ripple(mouse, 85.0 * self.brush_scale, Color::rgb8(95, 220, 255));
            }
            Some(mouse)
        } else {
            touch_pos.filter(|p| ctx.viewport.contains(*p))
        };

        if let Some(pos) = paint_pos {
            self.spawn_accum += dt.max(1.0 / 60.0);
            while self.spawn_accum >= 0.025 {
                self.spawn_accum -= 0.025;
                let jitter = Vec2::new(self.next_f32() - 0.5, self.next_f32() - 0.5) * 140.0;
                let vel = ctx.input.mouse_delta * 14.0 + jitter;
                let hue = (ctx.time as f32) * 0.22 + self.next_f32() * 0.18;
                let radius = 6.0 + 7.0 * self.next_f32();
                self.spawn_orb(pos, vel, radius, hue);
            }
        } else {
            self.spawn_accum = 0.0;
        }

        if ctx.input.button(MouseButton::Right).pressed && mouse_inside {
            self.spawn_ripple(mouse, 200.0 * self.brush_scale, Color::rgb8(255, 130, 180));
            for orb in &mut self.orbs {
                let delta = orb.pos - mouse;
                let dist = delta.length().max(12.0);
                if dist < 240.0 {
                    orb.vel += (delta / dist) * (340.0 * (1.0 - dist / 240.0));
                }
            }
        }

        if self.paused {
            return;
        }

        // Move the controllable beacon in logical viewport coordinates.
        let accel = 1350.0;
        self.player_vel += move_dir * accel * dt;
        self.player_vel *= (-4.5 * dt).exp();
        self.player_pos += self.player_vel * dt;

        let margin = 22.0;
        let max_pos = (size - Vec2::splat(margin)).max(Vec2::splat(margin));
        if self.player_pos.x < margin {
            self.player_pos.x = margin;
            self.player_vel.x = self.player_vel.x.abs() * 0.4;
        } else if self.player_pos.x > max_pos.x {
            self.player_pos.x = max_pos.x;
            self.player_vel.x = -self.player_vel.x.abs() * 0.4;
        }
        if self.player_pos.y < margin {
            self.player_pos.y = margin;
            self.player_vel.y = self.player_vel.y.abs() * 0.4;
        } else if self.player_pos.y > max_pos.y {
            self.player_pos.y = max_pos.y;
            self.player_vel.y = -self.player_vel.y.abs() * 0.4;
        }

        if self.player_vel.length_squared() > 16.0 {
            self.player_angle = self.player_vel.to_angle();
        } else {
            self.player_angle += dt * 0.85;
        }

        if self
            .trail
            .back()
            .is_none_or(|p| p.distance_squared(self.player_pos) > 16.0)
        {
            if self.trail.len() >= TRAIL_POINTS {
                self.trail.pop_front();
            }
            self.trail.push_back(self.player_pos);
        }

        // Simulate orbs with soft attraction to the pointer (when hovering) and arena bounds bounce.
        let bounds = Rect::new(
            10.0,
            10.0,
            (size.x - 20.0).max(20.0),
            (size.y - 20.0).max(20.0),
        );
        let attract = mouse_inside && !ctx.input.button(MouseButton::Left).down;
        self.orbs.retain_mut(|orb| {
            orb.life += dt;
            if orb.life >= orb.max_life {
                return false;
            }
            if attract {
                let to_mouse = mouse - orb.pos;
                let dist = to_mouse.length().max(24.0);
                if dist < 260.0 {
                    let pull = (1.0 - dist / 260.0) * 420.0;
                    let dir = to_mouse / dist;
                    let swirl = Vec2::new(-dir.y, dir.x) * 140.0;
                    orb.vel += (dir * pull + swirl) * dt;
                }
            }
            orb.vel *= (-0.55 * dt).exp();
            orb.pos += orb.vel * dt;

            let r = orb.radius;
            if orb.pos.x - r < bounds.left() {
                orb.pos.x = bounds.left() + r;
                orb.vel.x = orb.vel.x.abs() * 0.88;
            } else if orb.pos.x + r > bounds.right() {
                orb.pos.x = bounds.right() - r;
                orb.vel.x = -orb.vel.x.abs() * 0.88;
            }
            if orb.pos.y - r < bounds.top() {
                orb.pos.y = bounds.top() + r;
                orb.vel.y = orb.vel.y.abs() * 0.88;
            } else if orb.pos.y + r > bounds.bottom() {
                orb.pos.y = bounds.bottom() - r;
                orb.vel.y = -orb.vel.y.abs() * 0.88;
            }
            true
        });

        self.ripples.retain_mut(|r| {
            r.radius += (r.max_radius - r.radius).max(60.0) * 3.2 * dt;
            r.alpha -= dt * 1.15;
            r.alpha > 0.01 && r.radius < r.max_radius
        });
    }

    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        let viewport = ctx.viewport;
        let size = viewport.size();
        frame.clear_color = Color::rgb8(13, 17, 24);

        // Background vertical gradient + responsive border.
        frame.gradient(
            viewport,
            0.0,
            Color::rgb8(16, 21, 31),
            Color::rgb8(10, 13, 20),
            false,
        );

        if self.show_grid {
            let step = 48.0;
            let grid_color = Color::rgba8(110, 145, 205, 20);
            let mut x = step;
            while x < size.x {
                frame.line(vec2(x, 0.0), vec2(x, size.y), 1.0, grid_color);
                x += step;
            }
            let mut y = step;
            while y < size.y {
                frame.line(vec2(0.0, y), vec2(size.x, y), 1.0, grid_color);
                y += step;
            }
        }

        let arena = Rect::new(
            10.0,
            10.0,
            (size.x - 20.0).max(2.0),
            (size.y - 20.0).max(2.0),
        );
        frame.stroke_rect(arena, 12.0, 1.5, Color::rgba8(82, 130, 198, 70));

        // Clipped inner playfield so orbs and ripples stay cleanly framed on any resize.
        frame.clipped(arena, |c| {
            // Player motion trail.
            if self.trail.len() >= 2 {
                let pts: Vec<Vec2> = self.trail.iter().copied().collect();
                c.polyline(&pts, 2.5, Color::rgba8(72, 214, 232, 110));
            }

            // Additive glow pass for orbs and ripples.
            c.blended(BlendMode::Additive, |glow| {
                for orb in &self.orbs {
                    let fade = (1.0 - (orb.life / orb.max_life).powi(4)).clamp(0.0, 1.0);
                    let halo = Self::hue_color(orb.hue, 0.20 * fade);
                    let core = Self::hue_color(orb.hue, 0.78 * fade);
                    glow.circle(orb.pos, orb.radius * 2.1, halo);
                    glow.circle(orb.pos, orb.radius, core);
                }

                for r in &self.ripples {
                    let ring_rect = Rect::from_min_size(
                        r.center - Vec2::splat(r.radius),
                        Vec2::splat(r.radius * 2.0),
                    );
                    glow.stroke_rect(
                        ring_rect,
                        r.radius,
                        2.5,
                        r.color.with_alpha(r.alpha.clamp(0.0, 1.0)),
                    );
                }
            });

            // Pointer gravity ring & crosshair.
            if viewport.contains(ctx.input.mouse) {
                let m = ctx.input.mouse;
                let active = ctx.input.button(MouseButton::Left).down;
                let ring_r = if active {
                    22.0 * self.brush_scale
                } else {
                    30.0 * self.brush_scale
                };
                let pointer_color = if active {
                    Color::rgba8(255, 198, 92, 200)
                } else {
                    Color::rgba8(120, 210, 255, 130)
                };
                c.stroke_rect(
                    Rect::from_min_size(m - Vec2::splat(ring_r), Vec2::splat(ring_r * 2.0)),
                    ring_r,
                    1.5,
                    pointer_color,
                );
                c.line(
                    m - vec2(10.0, 0.0),
                    m + vec2(10.0, 0.0),
                    1.25,
                    pointer_color,
                );
                c.line(
                    m - vec2(0.0, 10.0),
                    m + vec2(0.0, 10.0),
                    1.25,
                    pointer_color,
                );
            }

            // Controllable beacon drawn with Canvas transforms.
            let p = self.player_pos;
            c.circle(p, 26.0, Color::rgba8(64, 212, 238, 28));
            c.transformed(
                Affine2::from_angle_translation(self.player_angle, p),
                |ship| {
                    ship.shadow(
                        Rect::new(-14.0, -10.0, 28.0, 20.0),
                        6.0,
                        8.0,
                        Color::rgba8(0, 0, 0, 110),
                    );
                    ship.rounded_rect(
                        Rect::new(-14.0, -10.0, 28.0, 20.0),
                        6.0,
                        Color::rgb8(54, 198, 224),
                    );
                    ship.stroke_rect(
                        Rect::new(-14.0, -10.0, 28.0, 20.0),
                        6.0,
                        1.5,
                        Color::rgb8(215, 248, 255),
                    );
                    ship.rounded_rect(
                        Rect::new(4.0, -4.0, 9.0, 8.0),
                        3.0,
                        Color::rgb8(255, 226, 128),
                    );
                },
            );
        });

        // Engine-rendered HUD panel (no HTML UI).
        let (title, controls, drop_hint) = (
            "Horizon 2D WebGPU Canvas",
            "WASD/Arrows: steer   Space: burst   LMB: paint   RMB: pulse   Wheel: brush   G: grid   P: pause   C: clear   R: reset",
            "Drop brush.txt to change brush size",
        );
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        let (title, controls, drop_hint) =
            self.languages
                .texts
                .as_ref()
                .map_or((title, controls, drop_hint), |texts| {
                    (
                        texts.resolve_text("@title"),
                        texts.resolve_text("@controls"),
                        texts.resolve_text("@drop"),
                    )
                });
        #[cfg(all(target_arch = "wasm32", feature = "assets"))]
        if size.y > 265. {
            let hint = if self.languages.notice.is_empty() {
                "L · English / Français"
            } else {
                &self.languages.notice
            };
            Self::draw_label(
                frame,
                &self.ui_font,
                hint,
                vec2(34., size.y - 98.),
                14.,
                ctx.scale_factor,
                Color::rgb8(200, 221, 255),
            );
        }
        let hud_w = (size.x - 44.0).clamp(160.0, 420.0);
        let hud_rect = Rect::new(22.0, 22.0, hud_w, 104.0);
        frame.shadow(hud_rect, 10.0, 14.0, Color::rgba8(0, 0, 0, 120));
        frame.rounded_rect(hud_rect, 10.0, Color::rgba8(18, 24, 34, 218));
        frame.stroke_rect(hud_rect, 10.0, 1.0, Color::rgba8(98, 148, 220, 110));

        let fps = if self.last_dt > 0.0001 {
            (1.0 / self.last_dt).round() as u32
        } else {
            0
        };
        let state_tag = if !self.focused {
            "UNFOCUSED"
        } else if self.paused {
            "PAUSED"
        } else {
            "LIVE"
        };

        Self::draw_label(
            frame,
            &self.ui_font,
            title,
            vec2(36.0, 34.0),
            17.0,
            ctx.scale_factor,
            Color::rgb8(236, 244, 255),
        );
        Self::draw_label(
            frame,
            &self.mono_font,
            &format!(
                "{}x{} @{:.2}x  resizes:{}  {}fps  [{}]",
                size.x.round() as i32,
                size.y.round() as i32,
                ctx.scale_factor,
                self.resize_count,
                fps,
                state_tag
            ),
            vec2(36.0, 62.0),
            12.5,
            ctx.scale_factor,
            Color::rgb8(130, 212, 240),
        );
        Self::draw_label(
            frame,
            &self.mono_font,
            &format!(
                "orbs:{}/{}  brush:{:.2}x  cursor:({:.0},{:.0})",
                self.orbs.len(),
                MAX_ORBS,
                self.brush_scale,
                ctx.input.mouse.x,
                ctx.input.mouse.y
            ),
            vec2(36.0, 86.0),
            12.5,
            ctx.scale_factor,
            Color::rgb8(176, 194, 218),
        );

        if size.y > 230. {
            Self::draw_label(
                frame,
                &self.ui_font,
                &format!("{}    Audio {}    {drop_hint}", self.preset, self.audio),
                vec2(34., size.y - 74.),
                14.,
                ctx.scale_factor,
                Color::rgb8(200, 221, 255),
            );
        }
        // Bottom-left controls strip rendered inside the viewport.
        if size.y > 190.0 {
            let bar_w = (size.x - 44.0).clamp(160.0, 840.0);
            let bar_rect = Rect::new(22.0, size.y - 52.0, bar_w, 30.0);
            frame.rounded_rect(bar_rect, 8.0, Color::rgba8(18, 24, 34, 195));
            frame.stroke_rect(bar_rect, 8.0, 1.0, Color::rgba8(82, 120, 178, 80));
            Self::draw_label(
                frame,
                &self.ui_font,
                controls,
                vec2(34.0, size.y - 44.0),
                12.0,
                ctx.scale_factor,
                Color::rgb8(192, 206, 224),
            );
        }
    }
}

fn build_config() -> EngineConfig {
    let mut config = EngineConfig::new("Horizon 2D WebGPU Canvas", 1280, 720);
    config.clear_color = Color::rgb8(13, 17, 24);
    config.window.canvas_id = Some(CANVAS_ID.into());
    config
}

fn main() -> Result<(), horizon::RunError> {
    let mut engine = GameEngine::new(build_config());
    #[cfg(feature = "audio")]
    horizon::sound::install(&mut engine, horizon::sound::AudioConfig::auto());
    let result = engine.run(WebCanvasScene::new());
    #[cfg(target_arch = "wasm32")]
    if let Err(ref err) = result {
        web_sys::console::error_1(&format!("WebCanvas failed: {err}").into());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_responds_to_input_and_resize() {
        let mut engine = GameEngine::new(build_config());
        engine.resize([1000, 600], 2.0);
        engine.start(WebCanvasScene::new());
        engine.tick(0.016);

        let before = engine.scenes.active::<WebCanvasScene>().unwrap().player_pos;
        assert_eq!(before, vec2(250.0, 150.0));

        engine.push_input(InputEvent::key(Key::D, true));
        engine.push_input(InputEvent::key(Key::Space, true));
        engine.push_input(InputEvent::moved(vec2(120.0, 90.0)));
        engine.push_input(InputEvent::mouse(
            MouseButton::Left,
            true,
            vec2(120.0, 90.0),
        ));
        engine.tick(0.05);

        let scene = engine.scenes.active::<WebCanvasScene>().unwrap();
        assert!(scene.player_pos.x > before.x);
        assert!(scene.orbs.len() > 20);
        assert!(!engine.frame().canvas.is_empty());

        engine.resize([640, 480], 1.0);
        engine.tick(0.016);
        let scene = engine.scenes.active::<WebCanvasScene>().unwrap();
        assert_eq!(scene.last_viewport, vec2(640.0, 480.0));
        assert_eq!(scene.resize_count, 1);
    }

    #[test]
    fn config_targets_browser_canvas_and_handles_tiny_viewport() {
        let cfg = build_config();
        assert_eq!(cfg.window.canvas_id.as_deref(), Some(CANVAS_ID));

        let mut engine = GameEngine::new(cfg);
        engine.resize([1, 1], 1.0);
        engine.start(WebCanvasScene::new());
        let frame = engine.tick(0.016);
        assert!(!frame.canvas.is_empty());
    }
}
