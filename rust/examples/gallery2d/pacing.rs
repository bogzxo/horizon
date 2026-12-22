//! Port of C# `Horizon.Testing/Examples/Internals/PacingExample.cs` (`pacing`).
//!
//! Compares `update`-driven (`heart` at `y = +120`) and `fixed_update`-driven
//! (`star` at `y = -120`) runners, screen-space UI follower tracking (`world_to_screen`
//! + `FOLLOWER_LIFT`), linear UI marker ping-pong, and RMS frame-step jitter probing
//! on the real C# `dead_revolver` `hearts.aseprite` and `stars.aseprite` artwork.

use super::Rng;
use horizon::FramePacing;
use horizon::prelude::Scene2DContext;
use horizon::prelude::*;
use horizon_graphics::Filter;

#[cfg(feature = "assets")]
use horizon_atlas::{AsepriteFile, gpu_image_from_rgba};

const HEARTS_ASE: &[u8] =
    include_bytes!("../../../Horizon/Assets/uix/dead_revolver/hearts.aseprite");
const STARS_ASE: &[u8] = include_bytes!("../../../Horizon/Assets/uix/dead_revolver/stars.aseprite");
const SPRITES_HOR: &str = include_str!("../../../Horizon/Assets/uix/dead_revolver/sprites.hor");

const DESIGN_SIZE: Vec2 = Vec2::new(1600.0, 900.0);
const SPEED: f32 = 360.0;
const SPAN: f32 = 1400.0;
const MARKER_TRACK: f32 = 900.0;
const REPORT_EVERY: f32 = 2.0;
const FOLLOWER_LIFT: f32 = 44.0;
const FOLLOWER_TINT: Color = Color::rgba(1.0, 0.55, 0.1, 1.0);
const MARKER_TINT: Color = Color::rgba(0.35, 0.88, 1.0, 1.0);

struct ExtraPacer {
    x: f32,
    y: f32,
    dir: f32,
    speed: f32,
    tint: Color,
}

pub struct PacingScene {
    heart_img: Image,
    star_img: Image,
    heart_src: Rect,
    star_src: Rect,
    heart_x: f32,
    heart_dir: f32,
    star_prev_x: f32,
    star_x: f32,
    star_dir: f32,
    heart_trail: Vec<f32>,
    star_trail: Vec<f32>,
    trail_accum: f32,
    marker_t: f32,
    elapsed: f32,
    camera_follow: bool,
    show_ticks: bool,
    limit_pacing: bool,
    interpolate: bool,
    update_ticks: u64,
    fixed_ticks: u64,
    report_elapsed: f32,
    dt_samples: Vec<f32>,
    last_rms_ms: f32,
    last_peak_ms: f32,
    last_hz: f32,
    extras: Vec<ExtraPacer>,
}

impl PacingScene {
    pub fn new(seed: u64, extra_sprites: Option<usize>) -> Self {
        let _hor_len = SPRITES_HOR.len();
        let (heart_img, star_img, heart_src, star_src) = load_sprites();
        let mut rng = Rng::new(seed ^ 0x9AC1_4601);

        let extra_count = extra_sprites.unwrap_or(0);
        let extras = (0..extra_count)
            .map(|i| ExtraPacer {
                x: rng.range_f32(-SPAN * 0.5, SPAN * 0.5),
                y: rng.range_f32(-320.0, 320.0),
                dir: if i % 2 == 0 { 1.0 } else { -1.0 },
                speed: rng.range_f32(140.0, 420.0),
                tint: Color::rgba(
                    rng.range_f32(0.45, 1.0),
                    rng.range_f32(0.55, 1.0),
                    rng.range_f32(0.6, 1.0),
                    0.5,
                ),
            })
            .collect();

        Self {
            heart_img,
            star_img,
            heart_src,
            star_src,
            heart_x: -SPAN * 0.5,
            heart_dir: 1.0,
            star_prev_x: -SPAN * 0.5,
            star_x: -SPAN * 0.5,
            star_dir: 1.0,
            heart_trail: Vec::with_capacity(48),
            star_trail: Vec::with_capacity(48),
            trail_accum: 0.0,
            marker_t: 0.0,
            elapsed: 0.0,
            camera_follow: false,
            show_ticks: true,
            limit_pacing: false,
            interpolate: true,
            update_ticks: 0,
            fixed_ticks: 0,
            report_elapsed: 0.0,
            dt_samples: Vec::with_capacity(256),
            last_rms_ms: 0.0,
            last_peak_ms: 0.0,
            last_hz: 60.0,
            extras,
        }
    }

    pub fn fixed_update(&mut self, dt: f32) {
        self.fixed_ticks += 1;
        self.star_prev_x = self.star_x;
        let half = SPAN * 0.5;
        self.star_x += self.star_dir * SPEED * dt;
        if self.star_x > half {
            self.star_x = half - (self.star_x - half);
            self.star_dir = -1.0;
        } else if self.star_x < -half {
            self.star_x = -half + (-half - self.star_x);
            self.star_dir = 1.0;
        }
    }

    pub fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        self.elapsed += dt;
        self.update_ticks += 1;

        if ctx.input.pressed(Key::C) {
            self.camera_follow = !self.camera_follow;
        }
        if ctx.input.pressed(Key::T) {
            self.show_ticks = !self.show_ticks;
        }
        if ctx.input.pressed(Key::L) {
            self.limit_pacing = !self.limit_pacing;
            ctx.commands.set_frame_pacing(if self.limit_pacing {
                FramePacing::Smooth
            } else {
                FramePacing::Uncapped
            });
        }
        if ctx.input.pressed(Key::F6) {
            self.interpolate = !self.interpolate;
        }

        let half = SPAN * 0.5;
        self.heart_x += self.heart_dir * SPEED * dt;
        if self.heart_x > half {
            self.heart_x = half - (self.heart_x - half);
            self.heart_dir = -1.0;
        } else if self.heart_x < -half {
            self.heart_x = -half + (-half - self.heart_x);
            self.heart_dir = 1.0;
        }

        self.marker_t += dt * 0.45;

        for e in &mut self.extras {
            e.x += e.dir * e.speed * dt;
            if e.x > half {
                e.x = half;
                e.dir = -1.0;
            } else if e.x < -half {
                e.x = -half;
                e.dir = 1.0;
            }
        }

        // Camera follow
        ctx.camera.view_size = DESIGN_SIZE;
        ctx.camera.position = if self.camera_follow {
            Vec2::new(self.heart_x * 0.65, 0.0)
        } else {
            Vec2::ZERO
        };

        // Trail samples
        self.trail_accum += dt;
        if self.trail_accum >= 0.035 {
            self.trail_accum = 0.0;
            self.heart_trail.push(self.heart_x);
            if self.heart_trail.len() > 28 {
                self.heart_trail.remove(0);
            }
            self.star_trail
                .push(self.rendered_star_x(ctx.interpolation));
            if self.star_trail.len() > 28 {
                self.star_trail.remove(0);
            }
        }

        // RMS frame pacing probe
        self.dt_samples.push(dt);
        self.report_elapsed += dt;
        if self.report_elapsed >= REPORT_EVERY && !self.dt_samples.is_empty() {
            let n = self.dt_samples.len() as f32;
            let mean = self.dt_samples.iter().sum::<f32>() / n;
            let mut sq = 0.0f32;
            let mut peak = 0.0f32;
            for &sample in &self.dt_samples {
                let err = (sample - mean).abs();
                sq += err * err;
                peak = peak.max(err);
            }
            self.last_rms_ms = (sq / n).sqrt() * 1000.0;
            self.last_peak_ms = peak * 1000.0;
            self.last_hz = if mean > 0.0 { 1.0 / mean } else { 0.0 };
            self.dt_samples.clear();
            self.report_elapsed = 0.0;
        }
    }

    fn rendered_star_x(&self, interp: f32) -> f32 {
        if self.interpolate {
            self.star_prev_x + (self.star_x - self.star_prev_x) * interp.clamp(0.0, 1.0)
        } else {
            self.star_x
        }
    }

    pub fn render_world(&self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let xf = ctx.camera.transform(ctx.viewport);
        let star_x = self.rendered_star_x(ctx.interpolation);

        frame.transformed(xf, |world| {
            let canvas = &mut world.canvas;
            let half = SPAN * 0.5;

            // Guide tracks & endposts
            canvas.line(
                Vec2::new(-half, 120.0),
                Vec2::new(half, 120.0),
                2.0,
                Color::rgba(0.95, 0.4, 0.45, 0.25),
            );
            canvas.line(
                Vec2::new(-half, -120.0),
                Vec2::new(half, -120.0),
                2.0,
                Color::rgba(0.4, 0.85, 1.0, 0.25),
            );
            for y in [120.0, -120.0] {
                canvas.circle(Vec2::new(-half, y), 6.0, Color::rgba(1.0, 1.0, 1.0, 0.25));
                canvas.circle(Vec2::new(half, y), 6.0, Color::rgba(1.0, 1.0, 1.0, 0.25));
            }

            // Optional `--sprite-count` extras
            for e in &self.extras {
                draw_world_sprite(
                    canvas,
                    &self.star_img,
                    self.star_src,
                    Vec2::new(e.x, e.y),
                    Vec2::splat(2.5),
                    e.tint,
                );
            }

            // Tag trails
            for (i, &tx) in self.heart_trail.iter().enumerate() {
                let a = (i + 1) as f32 / self.heart_trail.len().max(1) as f32;
                canvas.circle(
                    Vec2::new(tx, 120.0),
                    4.0,
                    Color::rgba(1.0, 0.35, 0.4, a * 0.5),
                );
            }
            for (i, &tx) in self.star_trail.iter().enumerate() {
                let a = (i + 1) as f32 / self.star_trail.len().max(1) as f32;
                canvas.circle(
                    Vec2::new(tx, -120.0),
                    4.0,
                    Color::rgba(0.4, 0.85, 1.0, a * 0.5),
                );
            }

            // Heart runner (update-driven, y = +120)
            draw_world_sprite(
                canvas,
                &self.heart_img,
                self.heart_src,
                Vec2::new(self.heart_x, 120.0),
                Vec2::splat(4.0),
                Color::WHITE,
            );

            // Star runner (fixed_update-driven, y = -120)
            draw_world_sprite(
                canvas,
                &self.star_img,
                self.star_src,
                Vec2::new(star_x, -120.0),
                Vec2::splat(4.0),
                Color::WHITE,
            );
        });
    }

    pub fn render_ui_overlay(&self, ctx: &Scene2DContext<'_>, frame: &mut Frame) {
        let ui = &mut frame.ui_canvas;

        // Orange UI follower locked to logic heart via `world_to_screen`
        let heart_screen = ctx.world_to_screen(Vec2::new(self.heart_x, 120.0));
        let follower_center = Vec2::new(heart_screen.x, heart_screen.y - FOLLOWER_LIFT);
        let follower_rect = Rect::new(
            follower_center.x - 18.0,
            follower_center.y - 10.0,
            36.0,
            20.0,
        );
        ui.rounded_rect(follower_rect, 6.0, FOLLOWER_TINT);
        ui.stroke_rect(follower_rect, 6.0, 1.5, Color::WHITE.with_alpha(0.85));

        // Linear ping-pong cyan UI marker at bottom track (`MARKER_TRACK = 900`)
        let cy = ctx.viewport.bottom() - 78.0;
        let cx = ctx.viewport.center().x;
        let half_track = MARKER_TRACK * 0.5;
        ui.line(
            Vec2::new(cx - half_track, cy),
            Vec2::new(cx + half_track, cy),
            2.0,
            MARKER_TINT.with_alpha(0.28),
        );
        let ping = 1.0 - ((self.marker_t.rem_euclid(2.0)) - 1.0).abs();
        let marker_x = cx - half_track + MARKER_TRACK * ping;
        ui.rounded_rect(
            Rect::new(marker_x - 14.0, cy - 10.0, 28.0, 20.0),
            5.0,
            MARKER_TINT,
        );
    }

    pub fn draw_hud(&self, canvas: &mut Canvas, font: &Font, viewport: Rect, ui_cache: bool) {
        let ticks = if self.show_ticks {
            format!(" | upd:{} fix:{}", self.update_ticks, self.fixed_ticks)
        } else {
            String::new()
        };
        let info = format!(
            "pacing [C# PacingExample] | interp(F6): {} | cam(C): {} | limit(L): {}{} | hz:{:.1} rms:{:.2}ms peak:{:.2}ms | ui-cache:{}",
            if self.interpolate { "on" } else { "off" },
            if self.camera_follow {
                "follow"
            } else {
                "fixed"
            },
            if self.limit_pacing {
                "smooth"
            } else {
                "uncapped"
            },
            ticks,
            self.last_hz,
            self.last_rms_ms,
            self.last_peak_ms,
            if ui_cache { "on" } else { "off" }
        );
        let _ = canvas.text(
            font,
            &info,
            Vec2::new(16.0, viewport.bottom() - 28.0),
            13.0,
            Color::rgba(0.86, 0.92, 0.98, 0.92),
        );
    }
}

fn draw_world_sprite(
    canvas: &mut Canvas,
    image: &Image,
    src: Rect,
    center: Vec2,
    scale: Vec2,
    tint: Color,
) {
    let w = src.width * scale.x;
    let h = src.height * scale.y;
    let xf =
        glam::Affine2::from_translation(center) * glam::Affine2::from_scale(Vec2::new(1.0, -1.0));
    let dst = Rect::new(-w * 0.5, -h * 0.5, w, h);
    canvas.transformed(xf, |c| c.sprite(image, src, dst, tint));
}

#[cfg(feature = "assets")]
fn load_sprites() -> (Image, Image, Rect, Rect) {
    let hearts_ase = AsepriteFile::parse(HEARTS_ASE.to_vec()).expect("hearts.aseprite parse");
    let heart_rgba = hearts_ase.render_frame(0).expect("hearts frame 0");
    let heart_img = gpu_image_from_rgba(&heart_rgba, Filter::Nearest).expect("heart gpu upload");
    // In C# `sprites.hor`: `heart: { x: 16, y: 0 }` with cell `16x16`.
    let heart_src = Rect::new(
        16.0_f32.min((heart_img.width().saturating_sub(16)) as f32),
        0.0,
        16.0_f32.min(heart_img.width() as f32),
        16.0_f32.min(heart_img.height() as f32),
    );

    let stars_ase = AsepriteFile::parse(STARS_ASE.to_vec()).expect("stars.aseprite parse");
    let star_rgba = stars_ase.render_frame(0).expect("stars frame 0");
    let star_img = gpu_image_from_rgba(&star_rgba, Filter::Nearest).expect("star gpu upload");
    let star_src = Rect::new(
        0.0,
        0.0,
        18.0_f32.min(star_img.width() as f32),
        15.0_f32.min(star_img.height() as f32),
    );
    (heart_img, star_img, heart_src, star_src)
}

#[cfg(not(feature = "assets"))]
fn load_sprites() -> (Image, Image, Rect, Rect) {
    let _unused = (HEARTS_ASE.len(), STARS_ASE.len());
    // Clean procedural RGBA sprites matching 16x16 heart and 18x15 star when `assets` feature is off.
    let mut heart = vec![0u8; 16 * 16 * 4];
    for y in 2..14 {
        for x in 2..14 {
            let nx = (x as f32 - 7.5) / 5.5;
            let ny = (7.5 - y as f32) / 5.5;
            let d = (nx * nx + ny * ny - 0.8).powi(3) - nx * nx * ny * ny * ny;
            if d <= 0.05 {
                let idx = (y * 16 + x) * 4;
                heart[idx..idx + 4].copy_from_slice(&[235, 70, 95, 255]);
            }
        }
    }
    let mut star = vec![0u8; 18 * 15 * 4];
    for y in 1..14 {
        for x in 2..16 {
            let dx = x as f32 - 8.5;
            let dy = y as f32 - 7.0;
            if (dx.abs() <= 1.5 && dy.abs() <= 6.0)
                || (dy.abs() <= 1.5 && dx.abs() <= 6.5)
                || (dx.abs() + dy.abs() <= 4.2)
            {
                let idx = (y * 18 + x) * 4;
                star[idx..idx + 4].copy_from_slice(&[110, 215, 255, 255]);
            }
        }
    }
    let heart_img = Image::from_rgba(16, 16, &heart, Filter::Nearest).expect("heart fallback");
    let star_img = Image::from_rgba(18, 15, &star, Filter::Nearest).expect("star fallback");
    (
        heart_img,
        star_img,
        Rect::new(0.0, 0.0, 16.0, 16.0),
        Rect::new(0.0, 0.0, 18.0, 15.0),
    )
}
