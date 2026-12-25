//! The first-steps examples of `Horizon.Testing`, which the sprite, pacing and UI scenes of the gallery do not
//! already cover: `quickstart`, `shapes`, `input`, `camera` and the interactive `ui` (UI basics).
//!
//! | Scene        | C# reference                                  |
//! |--------------|-----------------------------------------------|
//! | `Quickstart` | `Examples/FirstSteps/QuickStartExample.cs`    |
//! | `Shapes`     | `Examples/FirstSteps/ShapesExample.cs`        |
//! | `InputExample` | `Examples/FirstSteps/KeyboardMouseExample.cs` |
//! | `CameraExample` | `Examples/FirstSteps/CameraExample.cs`     |
//! | `UiBasics`   | `Examples/Game/UIBasicsExample.cs`            |
//!
//! Every one draws through the engine's own `Canvas`, `Camera2D`, `Lighting2D` and `UiCompositor`, with the C#
//! numbers (positions, sizes, rates, colours). Where the C# draws something Rust has no counterpart for, the
//! difference is listed here and not hidden:
//! - `Shapes`: C# draws its star with a `Mesh2D` and its own shader. The `Mesh2D` is the engine's, but vertex colours do
//!   what the shader's radial glow does, there is no custom technique.
//! - `InputExample` draws the ring, disc and grid pixel of the C# input atlas. The
//!   strip of keys, the log, the ghost and the readouts are laid out in design units of their own.
//! - `CameraExample`: the real `island.png`, `minimap.png` and `props.png` are drawn. Cuts whiten the active animation cell through a cached alpha mask.
//! - Examples update once per frame with the frame's `dt` (C# per 120 Hz tick); anything that integrates (the balls
//!   of `Shapes`) goes by `fixed_update`.

use glam::Affine2;
use horizon::prelude::*;
use horizon_graphics::{Filter, Mesh2D, Vertex2D};
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::layout_script::{LayoutDocument, LayoutView};
use horizon_ui::prelude::*;

use crate::{Control, GalleryScene, Rng};

const DESIGN: Vec2 = Vec2::new(1600.0, 900.0);

/// The design screen (1600 x 900, y up, middle of the screen is `0, 0`) in the pixels of the viewport it is drawn into.
struct Design {
    viewport: Rect,
    camera: Camera2D,
}

impl Design {
    fn new(viewport: Rect) -> Self {
        Self {
            viewport,
            camera: Camera2D::new(DESIGN),
        }
    }

    /// A spot of the design screen as a pixel of the viewport.
    fn at(&self, design: Vec2) -> Vec2 {
        self.camera.world_to_screen(design, self.viewport)
    }

    /// How many pixels a design unit is.
    fn k(&self) -> f32 {
        (self.viewport.width / DESIGN.x).min(self.viewport.height / DESIGN.y)
    }

    /// A rectangle of the design screen, `min` and `max` in design units, as pixels.
    fn rect(&self, min: Vec2, max: Vec2) -> Rect {
        let a = self.at(Vec2::new(min.x, max.y));
        let b = self.at(Vec2::new(max.x, min.y));
        Rect::new(a.x, a.y, b.x - a.x, b.y - a.y)
    }
}

/// Text in lines, the whole block from its top left (`center`: each line centred on `at.x`). Gives the block's size.
fn text_block(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    at: Vec2,
    px: f32,
    color: Color,
    center: bool,
) -> Vec2 {
    let mut y = at.y;
    let mut width = 0.0f32;
    for line in text.split('\n') {
        let size = font.measure(line, px);
        let x = if center { at.x - size.x / 2.0 } else { at.x };
        let _ = canvas.text(font, line, Vec2::new(x, y), px, color);
        y += px * 1.3;
        width = width.max(size.x);
    }
    Vec2::new(width, y - at.y)
}

/// The card the C# examples keep in a corner: a title and a few lines under it.
fn card(
    canvas: &mut Canvas,
    font: &Font,
    at: Vec2,
    k: f32,
    title: &str,
    body: &str,
    extra: Option<(&str, Color)>,
) {
    let pad = 18.0 * k;
    let title_px = 22.0 * k;
    let body_px = 15.0 * k;
    let title_size = font.measure(title, title_px);
    let body_size = measure_block(font, body, body_px);
    let extra_size = extra.map_or(Vec2::ZERO, |(text, _)| measure_block(font, text, 13.0 * k));
    let width = title_size.x.max(body_size.x).max(extra_size.x) + pad * 2.0;
    let height = pad * 2.0
        + title_size.y.max(title_px)
        + 10.0 * k
        + body_size.y
        + if extra.is_some() {
            10.0 * k + extra_size.y
        } else {
            0.0
        };
    canvas.rounded_rect(
        Rect::new(at.x, at.y, width, height),
        10.0 * k,
        Color::rgba(0.1, 0.12, 0.17, 0.88),
    );
    let mut y = at.y + pad;
    let _ = canvas.text(
        font,
        title,
        Vec2::new(at.x + pad, y),
        title_px,
        Color::WHITE,
    );
    y += title_px * 1.3 + 10.0 * k;
    let used = text_block(
        canvas,
        font,
        body,
        Vec2::new(at.x + pad, y),
        body_px,
        Color::rgba(1.0, 1.0, 1.0, 0.9),
        false,
    );
    if let Some((text, color)) = extra {
        text_block(
            canvas,
            font,
            text,
            Vec2::new(at.x + pad, y + used.y + 10.0 * k),
            13.0 * k,
            color,
            false,
        );
    }
}

fn measure_block(font: &Font, text: &str, px: f32) -> Vec2 {
    let mut width = 0.0f32;
    let mut lines = 0.0f32;
    for line in text.split('\n') {
        width = width.max(font.measure(line, px).x);
        lines += 1.0;
    }
    Vec2::new(width, lines * px * 1.3)
}

fn rainbow(turn: f32) -> Color {
    let angle = turn * std::f32::consts::TAU;
    let third = std::f32::consts::TAU / 3.0;
    Color::rgb(
        0.55 + 0.45 * angle.cos(),
        0.55 + 0.45 * (angle - third).cos(),
        0.55 + 0.45 * (angle - 2.0 * third).cos(),
    )
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    a.lerp(b, t.clamp(0.0, 1.0))
}

fn scaled_rgb(c: Color, factor: f32) -> Color {
    Color::rgba(c.r * factor, c.g * factor, c.b * factor, c.a)
}

// ------------------------------------------------------------------------------------------------------------------
// quickstart
// ------------------------------------------------------------------------------------------------------------------

/// `QuickStartExample`: a lamp that follows a ball bouncing between two walls that cast its shadows, F for the
/// fancy or the plain lighting.
pub struct Quickstart {
    ball: Vec2,
    velocity: Vec2,
    fancy: bool,
    time: f32,
    camera: Camera2D,
}

const WALLS: [Rect; 2] = [
    Rect::new(-384.0, -256.0, 768.0, 32.0),
    Rect::new(320.0, -192.0, 32.0, 384.0),
];

impl Quickstart {
    pub fn new() -> Self {
        Self {
            ball: Vec2::new(0.0, 120.0),
            velocity: Vec2::new(260.0, 180.0),
            fancy: true,
            time: 0.0,
            camera: Camera2D::new(DESIGN),
        }
    }

    #[cfg(feature = "effects")]
    fn lighting(&self) -> horizon::lighting::Lighting2D {
        use horizon::lighting::{AmbientOcclusion2D, Light2D, Lighting2D};
        let mut lighting = Lighting2D::new(Vec3::new(0.15, 0.16, 0.2));
        lighting.time = self.time;
        lighting.ambient_occlusion = AmbientOcclusion2D {
            enabled: self.fancy,
            ..AmbientOcclusion2D::default()
        };
        lighting.add_light(Light2D {
            position: self.ball,
            radius: 360.0,
            intensity: 1.4,
            size: if self.fancy { 10.0 } else { 0.0 },
            color: Vec3::new(1.0, 0.9, 0.7),
            cast_shadows: self.fancy,
            ..Light2D::default()
        });
        for wall in WALLS {
            lighting.add_occluder(wall);
        }
        lighting
    }
}

impl GalleryScene for Quickstart {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        self.time += dt;
        self.ball += self.velocity * dt;
        if self.ball.x.abs() > 300.0 {
            self.velocity.x = -self.velocity.x;
        }
        if self.ball.y < -200.0 || self.ball.y > 300.0 {
            self.velocity.y = -self.velocity.y;
        }
        if ctx.input.pressed(Key::F) {
            self.fancy = !self.fancy;
        }
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let xf = self.camera.transform(ctx.viewport);
        let wall = Color::rgb(0.55, 0.5, 0.45);
        let ball = Color::rgb(1.0, 0.85, 0.4);
        let (center, radius) = (self.ball, 14.0);
        frame.transformed(xf, |world| {
            for rect in WALLS {
                world.canvas.fill_rect(rect, wall);
            }
            world.canvas.circle(center, radius, ball);
        });
        #[cfg(feature = "effects")]
        {
            frame.lighting = Some((self.lighting(), self.camera.bounds()));
        }
        #[cfg(not(feature = "effects"))]
        {
            // Without the `effects` feature there is no lighting; a halo stands in for the lamp.
            frame.transformed(xf, |world| {
                world
                    .canvas
                    .circle(center, 120.0, Color::rgba(1.0, 0.9, 0.7, 0.08));
            });
        }
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        let design = Design::new(ctx.viewport);
        let text = if self.fancy {
            "fancy lighting, F for the plain one"
        } else {
            "plain lighting, F for the fancy one"
        };
        let px = 30.0 * 0.6 * design.k();
        text_block(
            &mut frame.ui_canvas,
            &Font::ui(),
            text,
            design.at(Vec2::new(0.0, 410.0)),
            px,
            Color::WHITE,
            true,
        );
    }

    fn clear_color(&self) -> Color {
        Color::rgb(0.07, 0.08, 0.1)
    }

    fn controls(&self) -> Vec<Control> {
        vec![Control {
            input: "F",
            action: "fancy lighting on / off",
        }]
    }
}

// ------------------------------------------------------------------------------------------------------------------
// shapes
// ------------------------------------------------------------------------------------------------------------------

const ARENA_MIN: Vec2 = Vec2::new(-290.0, -360.0);
const ARENA_MAX: Vec2 = Vec2::new(380.0, 320.0);
const GRAVITY: f32 = 900.0;
const BOUNCE: f32 = 0.86;
const START_BALLS: usize = 30;
const MIN_BALLS: usize = 5;
const MAX_BALLS: usize = 300;
const BALLS_A_PRESS: usize = 10;
const KICK_EVERY: f32 = 2.5;
const SPECIMEN_Y: f32 = 150.0;
const WAVE_FROM: Vec2 = Vec2::new(-770.0, -130.0);
const WAVE_WIDTH: f32 = 400.0;
const WAVE_HEIGHT: f32 = 70.0;
const WAVE_SEGMENTS: usize = 48;
const BARS: usize = 16;
const BAR_WIDTH: f32 = 16.0;
const BAR_GAP: f32 = 5.0;
const BAR_MAX: f32 = 200.0;
const BARS_FROM: Vec2 = Vec2::new(442.0, -400.0);
const STAR_CENTRE: Vec2 = Vec2::new(610.0, 290.0);
const STAR_RADIUS: f32 = 100.0;

const INK: Color = Color::rgb(0.92, 0.94, 1.0);
const ARENA_FLOOR: Color = Color::rgb(0.11, 0.13, 0.19);
const ARENA_WALL: Color = Color::rgb(0.45, 0.52, 0.7);
const BOX_COLOUR: Color = Color::rgb(0.25, 0.6, 0.38);
const ARROW_COLOUR: Color = Color::rgb(1.0, 0.82, 0.25);
const AXIS_COLOUR: Color = Color::rgb(0.3, 0.34, 0.45);
const WAVE_COLOUR: Color = Color::rgb(0.3, 0.85, 1.0);

struct Ball {
    position: Vec2,
    velocity: Vec2,
    radius: f32,
    colour: Color,
}

/// `ShapesExample`: flat shapes, a wave, a box of bouncing balls with debug overlays, a bar graph and a `Mesh2D` star.
pub struct Shapes {
    balls: Vec<Ball>,
    peaks: [f32; BARS],
    rng: Rng,
    overlays: bool,
    kick_timer: f32,
    time: f32,
    shape_count: usize,
    star: Mesh2D,
    camera: Camera2D,
}

impl Shapes {
    pub fn new(seed: u64) -> Self {
        let mut shapes = Self {
            balls: Vec::new(),
            peaks: [0.0; BARS],
            rng: Rng::new(seed ^ 7),
            overlays: true,
            kick_timer: 0.0,
            time: 0.0,
            shape_count: 0,
            star: star_mesh(),
            camera: Camera2D::new(DESIGN),
        };
        shapes.add_balls(START_BALLS);
        shapes
    }

    fn between(&mut self, min: f32, max: f32) -> f32 {
        self.rng.range_f32(min, max)
    }

    fn random_spot(&mut self, radius: f32) -> Vec2 {
        Vec2::new(
            self.between(ARENA_MIN.x + radius, ARENA_MAX.x - radius),
            self.between((ARENA_MIN.y + ARENA_MAX.y) / 2.0, ARENA_MAX.y - radius),
        )
    }

    fn add_balls(&mut self, count: usize) {
        for _ in 0..count {
            let radius = self.between(10.0, 22.0);
            let position = self.random_spot(radius);
            let velocity = Vec2::new(self.between(-300.0, 300.0), self.between(-100.0, 300.0));
            let colour = rainbow(self.rng.next_f32());
            self.balls.push(Ball {
                position,
                velocity,
                radius,
                colour,
            });
        }
    }

    fn kick(&mut self) {
        for i in 0..self.balls.len() {
            let boot = Vec2::new(self.between(-300.0, 300.0), self.between(500.0, 950.0));
            self.balls[i].velocity += boot;
        }
    }

    fn scatter(&mut self) {
        for i in 0..self.balls.len() {
            let radius = self.balls[i].radius;
            let spot = self.random_spot(radius);
            let vx = self.between(-200.0, 200.0);
            self.balls[i].position = spot;
            self.balls[i].velocity = Vec2::new(vx, 0.0);
        }
    }

    fn bar_height(&self, bar: usize) -> f32 {
        let t = self.time;
        let b = bar as f32;
        let wobble = 0.5
            + 0.25 * (t * 2.3 + b * 0.55).sin()
            + 0.15 * (t * 5.1 - b * 1.3).sin()
            + 0.1 * (t * 9.7 + b * b * 0.21).sin();
        12.0 + (BAR_MAX - 12.0) * wobble.clamp(0.0, 1.0)
    }

    fn collide(&mut self) {
        for i in 0..self.balls.len() {
            for j in (i + 1)..self.balls.len() {
                let (left, right) = self.balls.split_at_mut(j);
                let (a, b) = (&mut left[i], &mut right[0]);
                let between = b.position - a.position;
                let reach = a.radius + b.radius;
                let distance_squared = between.length_squared();
                if distance_squared >= reach * reach || distance_squared < 0.0001 {
                    continue;
                }
                let distance = distance_squared.sqrt();
                let normal = between / distance;
                let mass_a = a.radius * a.radius;
                let mass_b = b.radius * b.radius;
                let total = mass_a + mass_b;
                let overlap = reach - distance;
                a.position -= normal * overlap * (mass_b / total);
                b.position += normal * overlap * (mass_a / total);
                let closing = (b.velocity - a.velocity).dot(normal);
                if closing >= 0.0 {
                    continue;
                }
                let impulse = -(1.0 + BOUNCE) * closing / (1.0 / mass_a + 1.0 / mass_b);
                a.velocity -= normal * (impulse / mass_a);
                b.velocity += normal * (impulse / mass_b);
            }
        }
    }

    fn wave_point(index: usize, time: f32) -> Vec2 {
        let along = index as f32 / WAVE_SEGMENTS as f32;
        let y = (along * std::f32::consts::TAU * 1.5 - time * 2.0).sin()
            * (0.7 + 0.3 * (time * 0.7).sin());
        WAVE_FROM + Vec2::new(along * WAVE_WIDTH, y * WAVE_HEIGHT)
    }

    fn draw_shapes(&mut self, canvas: &mut Canvas) {
        let time = self.time;
        let mut count = 0usize;
        let mut tally = |n: usize| count += n;

        // Specimens
        let tip = Vec2::new(76.0, 76.0);
        canvas.transformed(
            Affine2::from_translation(Vec2::new(-690.0, SPECIMEN_Y))
                * Affine2::from_angle(time * std::f32::consts::FRAC_PI_2),
            |c| {
                c.fill_triangle(
                    Vec2::new(0.0, tip.y / 2.0),
                    Vec2::new(-tip.x / 2.0, -tip.y / 2.0),
                    Vec2::new(tip.x / 2.0, -tip.y / 2.0),
                    rainbow(time * 0.15),
                )
            },
        );
        let squash = 12.0 * (time * 2.0).sin();
        canvas.transformed(
            Affine2::from_translation(Vec2::new(-570.0, SPECIMEN_Y))
                * Affine2::from_angle(-time * std::f32::consts::FRAC_PI_4),
            |c| {
                let (w, h) = (64.0 + squash, 64.0 - squash);
                c.rounded_rect(
                    Rect::new(-w / 2.0, -h / 2.0, w, h),
                    8.0,
                    rainbow(time * 0.15 + 0.33),
                );
            },
        );
        canvas.circle(
            Vec2::new(-450.0, SPECIMEN_Y),
            36.0 + 4.0 * (time * 3.0).sin(),
            rainbow(time * 0.15 + 0.66),
        );
        for i in 0..3 {
            canvas.circle(Vec2::new(-690.0 + i as f32 * 120.0, SPECIMEN_Y), 3.0, INK);
        }
        tally(6);

        // The wave
        canvas.line(
            WAVE_FROM,
            WAVE_FROM + Vec2::new(WAVE_WIDTH, 0.0),
            2.0,
            AXIS_COLOUR,
        );
        canvas.line(
            WAVE_FROM - Vec2::new(0.0, WAVE_HEIGHT + 10.0),
            WAVE_FROM + Vec2::new(0.0, WAVE_HEIGHT + 10.0),
            2.0,
            AXIS_COLOUR,
        );
        let mut previous = Self::wave_point(0, time);
        for i in 1..=WAVE_SEGMENTS {
            let point = Self::wave_point(i, time);
            canvas.line(previous, point, 4.0, WAVE_COLOUR);
            previous = point;
        }
        for i in (0..=WAVE_SEGMENTS).step_by(8) {
            canvas.circle(Self::wave_point(i, time), 6.0, INK);
        }
        tally(2 + WAVE_SEGMENTS + (WAVE_SEGMENTS / 8 + 1));

        // The arena
        let arena = Rect::new(
            ARENA_MIN.x,
            ARENA_MIN.y,
            ARENA_MAX.x - ARENA_MIN.x,
            ARENA_MAX.y - ARENA_MIN.y,
        );
        canvas.fill_rect(arena, ARENA_FLOOR);
        canvas.stroke_rect(arena, 0.0, 4.0, ARENA_WALL);
        tally(2);
        for ball in &self.balls {
            canvas.circle(ball.position, ball.radius, ball.colour);
            let rim = ball.radius + 1.25;
            canvas.stroke_rect(
                Rect::new(
                    ball.position.x - rim,
                    ball.position.y - rim,
                    rim * 2.0,
                    rim * 2.0,
                ),
                rim,
                2.5,
                scaled_rgb(ball.colour, 0.35),
            );
            canvas.circle(
                ball.position + Vec2::new(-0.3, 0.35) * ball.radius,
                ball.radius * 0.25,
                mix(ball.colour, Color::WHITE, 0.7),
            );
            tally(3);
        }
        if self.overlays {
            for ball in &self.balls {
                let extent = ball.radius + 4.0;
                canvas.stroke_rect(
                    Rect::new(
                        ball.position.x - extent,
                        ball.position.y - extent,
                        extent * 2.0,
                        extent * 2.0,
                    ),
                    0.0,
                    1.5,
                    BOX_COLOUR,
                );
                arrow(
                    canvas,
                    ball.position,
                    ball.position + ball.velocity * 0.08,
                    2.0,
                    ARROW_COLOUR,
                );
                tally(1 + 3);
            }
        }

        // The bars
        for i in 0..BARS {
            let height = self.bar_height(i);
            let x = BARS_FROM.x + i as f32 * (BAR_WIDTH + BAR_GAP);
            canvas.fill_rect(
                Rect::new(x, BARS_FROM.y, BAR_WIDTH, height),
                heat(height / BAR_MAX),
            );
            canvas.fill_rect(
                Rect::new(x, BARS_FROM.y + self.peaks[i] + 3.0, BAR_WIDTH, 4.0),
                INK,
            );
        }
        canvas.line(
            BARS_FROM - Vec2::new(4.0, 2.0),
            BARS_FROM + Vec2::new(BARS as f32 * (BAR_WIDTH + BAR_GAP), -2.0),
            3.0,
            AXIS_COLOUR,
        );
        tally(BARS * 2 + 1);
        self.shape_count = count;
    }
}

/// A line with an arrowhead at its end (`ShapeList.Arrow`).
fn arrow(canvas: &mut Canvas, from: Vec2, to: Vec2, width: f32, color: Color) {
    canvas.line(from, to, width, color);
    let along = to - from;
    let length = along.length();
    if length < 3.0 {
        return;
    }
    let direction = along / length;
    let side = Vec2::new(-direction.y, direction.x);
    let head = (width * 3.0).min(length);
    canvas.fill_triangle(
        to + direction * head * 0.5,
        to - direction * head * 0.5 + side * head * 0.5,
        to - direction * head * 0.5 - side * head * 0.5,
        color,
    );
}

fn heat(amount: f32) -> Color {
    if amount < 0.5 {
        mix(
            Color::rgb(0.2, 0.85, 0.4),
            Color::rgb(1.0, 0.85, 0.2),
            amount * 2.0,
        )
    } else {
        mix(
            Color::rgb(1.0, 0.85, 0.2),
            Color::rgb(1.0, 0.3, 0.25),
            amount * 2.0 - 1.0,
        )
    }
}

/// The star of the example: a fan of triangles from the middle out to ten corners, five tips and five dips, and a
/// ring of two triangles a segment round it. Vertex colours carry the glow the C# shader works out from the uv.
fn star_mesh() -> Mesh2D {
    let mut mesh = Mesh2D::new();
    let tau = std::f32::consts::TAU;
    let centre = mesh.push_vertex(Vertex2D::new(
        Vec2::ZERO,
        Vec2::ZERO,
        Color::rgb(1.0, 0.97, 0.75),
    ));
    let mut first = 0;
    for i in 0..10 {
        let angle = tau * i as f32 / 10.0 + std::f32::consts::FRAC_PI_2;
        let radius = if i % 2 == 0 {
            STAR_RADIUS
        } else {
            STAR_RADIUS * 0.42
        };
        let outer = i % 2 == 0;
        let colour = if outer {
            Color::rgb(1.0, 0.62, 0.2)
        } else {
            Color::rgb(1.0, 0.82, 0.35)
        };
        let index = mesh.push_vertex(Vertex2D::new(
            Vec2::new(angle.cos(), angle.sin()) * radius,
            Vec2::new(radius / STAR_RADIUS, 0.0),
            colour,
        ));
        if i == 0 {
            first = index;
        }
    }
    for i in 0..10u32 {
        let a = first + i;
        let b = first + (i + 1) % 10;
        mesh.push_triangle(centre, a, b);
    }
    let segments = 48;
    let (inner, outer) = (STAR_RADIUS * 1.12, STAR_RADIUS * 1.2);
    for i in 0..segments {
        let a0 = tau * i as f32 / segments as f32;
        let a1 = tau * (i + 1) as f32 / segments as f32;
        let tint = rainbow(i as f32 / segments as f32);
        let v = |angle: f32, radius: f32| {
            Vertex2D::new(
                Vec2::new(angle.cos(), angle.sin()) * radius,
                Vec2::new(1.0, 1.0),
                tint,
            )
        };
        mesh.push_quad(v(a0, inner), v(a0, outer), v(a1, outer), v(a1, inner));
    }
    mesh
}

impl GalleryScene for Shapes {
    fn fixed_update(&mut self, dt: f32) {
        for ball in &mut self.balls {
            ball.velocity.y -= GRAVITY * dt;
            ball.position += ball.velocity * dt;
            let min = ARENA_MIN + Vec2::splat(ball.radius);
            let max = ARENA_MAX - Vec2::splat(ball.radius);
            if ball.position.x < min.x {
                ball.position.x = min.x;
                ball.velocity.x = ball.velocity.x.abs() * BOUNCE;
            }
            if ball.position.x > max.x {
                ball.position.x = max.x;
                ball.velocity.x = -ball.velocity.x.abs() * BOUNCE;
            }
            if ball.position.y > max.y {
                ball.position.y = max.y;
                ball.velocity.y = -ball.velocity.y.abs() * BOUNCE;
            }
            if ball.position.y < min.y {
                ball.position.y = min.y;
                ball.velocity.y = ball.velocity.y.abs() * BOUNCE;
                ball.velocity.x *= 0.98;
            }
        }
        self.collide();
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        self.time += dt;
        self.kick_timer += dt;
        let input = ctx.input;
        if self.kick_timer >= KICK_EVERY || input.pressed(Key::Space) {
            self.kick_timer = 0.0;
            self.kick();
        }
        if input.pressed(Key::D) {
            self.overlays = !self.overlays;
        }
        if input.pressed(Key::R) {
            self.scatter();
        }
        if input.pressed(Key::Up) {
            self.add_balls(BALLS_A_PRESS.min(MAX_BALLS - self.balls.len()));
        }
        if input.pressed(Key::Down) {
            let remove = BALLS_A_PRESS.min(self.balls.len().saturating_sub(MIN_BALLS));
            self.balls.truncate(self.balls.len() - remove);
        }
        for i in 0..BARS {
            self.peaks[i] = self.bar_height(i).max(self.peaks[i] - 110.0 * dt);
        }
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let xf = self.camera.transform(ctx.viewport);
        let time = self.time;
        let mut star = std::mem::take(&mut self.star);
        star.transform = Affine2::from_translation(STAR_CENTRE) * Affine2::from_angle(time * 0.8);
        frame.transformed(xf, |world| {
            self.draw_shapes(&mut world.canvas);
            star.draw(&mut world.canvas);
        });
        self.star = star;
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        let design = Design::new(ctx.viewport);
        let k = design.k();
        let font = Font::ui();
        let canvas = &mut frame.ui_canvas;
        card(
            canvas,
            &font,
            design.at(Vec2::new(-776.0, 426.0)),
            k,
            "Shapes",
            "Every shape on screen is one canvas of flat shapes.\nThe star is a Mesh2D, uploaded once and\nspun by its transform.",
            None,
        );
        let caption = |canvas: &mut Canvas, text: &str, at: Vec2| {
            text_block(
                canvas,
                &font,
                text,
                design.at(at),
                14.0 * k,
                Color::rgba(1.0, 1.0, 1.0, 0.85),
                true,
            );
        };
        caption(
            canvas,
            "Triangle",
            Vec2::new(-690.0, SPECIMEN_Y - 75.0 + 14.0),
        );
        caption(
            canvas,
            "Rectangle",
            Vec2::new(-570.0, SPECIMEN_Y - 75.0 + 14.0),
        );
        caption(
            canvas,
            "Circle",
            Vec2::new(-450.0, SPECIMEN_Y - 75.0 + 14.0),
        );
        caption(
            canvas,
            "Lines are thin rectangles, turned\nto face the next point",
            Vec2::new(WAVE_FROM.x + WAVE_WIDTH / 2.0, WAVE_FROM.y - 125.0 + 14.0),
        );
        caption(
            canvas,
            "Mesh2D: your own triangles",
            Vec2::new(STAR_CENTRE.x, STAR_CENTRE.y - STAR_RADIUS - 50.0 + 14.0),
        );
        caption(
            canvas,
            "Rectangles grown up from a line",
            Vec2::new(
                BARS_FROM.x + BARS as f32 * (BAR_WIDTH + BAR_GAP) / 2.0,
                BARS_FROM.y + BAR_MAX + 40.0 + 14.0,
            ),
        );
        caption(
            canvas,
            &format!(
                "{} balls, {} shapes\noverlays {}",
                self.balls.len(),
                self.shape_count,
                if self.overlays { "on" } else { "off" }
            ),
            Vec2::new((ARENA_MIN.x + ARENA_MAX.x) / 2.0, ARENA_MAX.y + 40.0 + 14.0),
        );
    }

    fn clear_color(&self) -> Color {
        Color::rgb(0.07, 0.08, 0.12)
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Space",
                action: "kick the balls",
            },
            Control {
                input: "D",
                action: "debug overlays on / off",
            },
            Control {
                input: "R",
                action: "scatter the balls (a teleport)",
            },
            Control {
                input: "Up / Down",
                action: "more / fewer balls",
            },
        ]
    }
}

// ------------------------------------------------------------------------------------------------------------------
// input
// ------------------------------------------------------------------------------------------------------------------

const KEY_SIZE: f32 = 50.0;
const FOLLOW: f32 = 14.0;
const RIPPLES: usize = 24;
const RIPPLE_LIFE: f32 = 1.0;
const GHOST_AFTER: f32 = 5.0;
const LOG_LINES: usize = 10;

fn letter(c: char) -> Key {
    match c {
        'Q' => Key::Q,
        'W' => Key::W,
        'E' => Key::E,
        'R' => Key::R,
        'T' => Key::T,
        'Y' => Key::Y,
        'U' => Key::U,
        'I' => Key::I,
        'O' => Key::O,
        'P' => Key::P,
        'A' => Key::A,
        'S' => Key::S,
        'D' => Key::D,
        'F' => Key::F,
        'G' => Key::G,
        'H' => Key::H,
        'J' => Key::J,
        'K' => Key::K,
        'L' => Key::L,
        'Z' => Key::Z,
        'X' => Key::X,
        'C' => Key::C,
        'V' => Key::V,
        'B' => Key::B,
        'N' => Key::N,
        _ => Key::M,
    }
}

/// One key of the strip, or one mouse button: what it looks like while it is idle, held, just pressed, just let go.
struct KeyCap {
    name: String,
    width: f32,
    held: bool,
    press_flash: f32,
    release_flash: f32,
    pressed_on: u64,
}

impl KeyCap {
    fn new(name: &str, width: f32) -> Self {
        Self {
            name: name.to_owned(),
            width,
            held: false,
            press_flash: 0.0,
            release_flash: 0.0,
            pressed_on: 0,
        }
    }

    fn animate(&mut self, dt: f32) {
        self.press_flash = (self.press_flash - dt * 4.0).max(0.0);
        self.release_flash = (self.release_flash - dt * 3.0).max(0.0);
    }

    fn colour(&self) -> Color {
        let mut colour = Color::rgb(0.21, 0.24, 0.32);
        if self.held {
            colour = Color::rgb(1.0, 0.7, 0.25);
        }
        colour = mix(colour, Color::rgb(0.35, 0.7, 1.0), self.release_flash);
        mix(colour, Color::WHITE, self.press_flash)
    }
}

/// What the ghost plays while nobody is touching anything: a key at a time, a pointer going round, clicks and the wheel.
struct Ghost {
    time: f32,
    typing_time: f32,
    length: f32,
    typing: Vec<(f32, Key, bool)>,
    next: usize,
    down: Vec<Key>,
    was_down: Vec<Key>,
    buttons: [bool; 3],
    was_buttons: [bool; 3],
    scroll: f32,
}

impl Ghost {
    fn new() -> Self {
        let mut typing = Vec::new();
        let mut t = 0.3f32;
        for word in ["HORIZON", "HELLO", "WASD"] {
            for (i, c) in word.chars().enumerate() {
                if i == 0 {
                    typing.push((t - 0.06, Key::ShiftLeft, true));
                }
                typing.push((t, letter(c), true));
                typing.push((t + 0.11, letter(c), false));
                if i == 0 {
                    typing.push((t + 0.16, Key::ShiftLeft, false));
                }
                t += 0.18;
            }
            typing.push((t, Key::Space, true));
            typing.push((t + 0.14, Key::Space, false));
            t += 0.7;
        }
        for key in [
            Key::Up,
            Key::Up,
            Key::Down,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Left,
            Key::Right,
            Key::B,
            Key::A,
        ] {
            typing.push((t, key, true));
            typing.push((t + 0.12, key, false));
            t += 0.2;
        }
        typing.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self {
            time: 0.,
            typing_time: 0.,
            length: t + 1.5,
            typing,
            next: 0,
            down: Vec::new(),
            was_down: Vec::new(),
            buttons: [false; 3],
            was_buttons: [false; 3],
            scroll: 0.,
        }
    }
    fn restart(&mut self) {
        self.time = 0.;
        self.typing_time = 0.;
        self.next = 0;
        self.down.clear();
        self.was_down.clear();
        self.buttons = [false; 3];
        self.was_buttons = [false; 3];
        self.scroll = 0.;
    }
    fn update(&mut self, dt: f32) {
        let previous = (self.time / 1.7) as usize;
        self.time += dt;
        self.typing_time += dt;
        self.was_down.clone_from(&self.down);
        self.was_buttons = self.buttons;
        while let Some(&(at, key, down)) = self.typing.get(self.next)
            && at <= self.typing_time
        {
            if down {
                self.down.push(key);
            } else {
                self.down.retain(|&k| k != key);
            }
            self.next += 1;
        }
        if self.typing_time >= self.length {
            self.typing_time = 0.;
            self.next = 0;
        }
        let click = (self.time / 1.1) as usize;
        self.buttons = [false; 3];
        if self.time - click as f32 * 1.1 < 0.14 {
            // UI order is left, middle, right.
            self.buttons[[0, 0, 2, 0, 1][click % 5]] = true;
        }
        let scrolls = (self.time / 1.7) as usize;
        self.scroll = if scrolls == previous {
            0.
        } else if scrolls % 6 < 3 {
            1.
        } else {
            -1.
        };
    }
    fn pointer(&self) -> Vec2 {
        Vec2::new(
            90. + 300. * (self.time * 0.7).sin(),
            80. + 130. * (self.time * 1.4).sin(),
        )
    }
}

/// `KeyboardMouseExample`: a strip of keys that light up as they are held, a ring that chases the pointer through a
/// camera that drifts, ripples, a counted wheel and a log of what happened on which update.
pub struct InputExample {
    art: Image,
    camera: Camera2D,
    keys: Vec<(Key, KeyCap, Vec2)>,
    buttons: [(MouseButton, KeyCap, Color); 3],
    ripples: [(Vec2, f32, Color); RIPPLES],
    next_ripple: usize,
    follower: Vec2,
    follower_punch: f32,
    pointer_dot: Vec2,
    aim: Vec2,
    world: Vec2,
    scrolled: f32,
    scroll_punch: f32,
    scroll_now: f32,
    log: Vec<String>,
    ghost: Ghost,
    idle: f32,
    ghosting: bool,
    tick: u64,
    time: f32,
}

impl InputExample {
    pub fn new() -> Result<Self, String> {
        let rows: [Vec<(Key, String, f32)>; 4] = [
            "QWERTYUIOP"
                .chars()
                .map(|c| (letter(c), c.to_string(), KEY_SIZE))
                .collect(),
            "ASDFGHJKL"
                .chars()
                .map(|c| (letter(c), c.to_string(), KEY_SIZE))
                .collect(),
            std::iter::once((Key::ShiftLeft, "Shift".to_owned(), 84.0))
                .chain(
                    "ZXCVBNM"
                        .chars()
                        .map(|c| (letter(c), c.to_string(), KEY_SIZE)),
                )
                .chain(std::iter::once((Key::Up, "^".to_owned(), KEY_SIZE)))
                .collect(),
            vec![
                (Key::ControlLeft, "Ctrl".to_owned(), 70.0),
                (Key::AltLeft, "Alt".to_owned(), 60.0),
                (Key::Space, "Space".to_owned(), 236.0),
                (Key::Left, "<".to_owned(), KEY_SIZE),
                (Key::Down, "v".to_owned(), KEY_SIZE),
                (Key::Right, ">".to_owned(), KEY_SIZE),
            ],
        ];
        let mut keys = Vec::new();
        for (row, entries) in rows.iter().enumerate() {
            let total: f32 = entries.iter().map(|(_, _, w)| *w + 6.0).sum::<f32>() - 6.0;
            let mut x = -340.0 - total / 2.0;
            let y = -150.0 - row as f32 * (KEY_SIZE + 6.0);
            for (key, text, width) in entries {
                keys.push((
                    *key,
                    KeyCap::new(text, *width),
                    Vec2::new(x + width / 2.0, y),
                ));
                x += width + 6.0;
            }
        }
        Ok(Self {
            art: Image::decode(
                include_bytes!("../../../Horizon.Testing/Assets/examples/input/art.png"),
                Filter::Linear,
            )
            .map_err(|e| e.to_string())?,
            camera: Camera2D::new(DESIGN),
            keys,
            buttons: [
                (
                    MouseButton::Left,
                    KeyCap::new("Left", 90.0),
                    Color::rgb(1.0, 0.72, 0.3),
                ),
                (
                    MouseButton::Middle,
                    KeyCap::new("Middle", 90.0),
                    Color::rgb(1.0, 0.45, 0.72),
                ),
                (
                    MouseButton::Right,
                    KeyCap::new("Right", 90.0),
                    Color::rgb(0.35, 0.85, 1.0),
                ),
            ],
            ripples: [(Vec2::ZERO, RIPPLE_LIFE, Color::WHITE); RIPPLES],
            next_ripple: 0,
            follower: Vec2::ZERO,
            follower_punch: 0.0,
            pointer_dot: Vec2::ZERO,
            aim: Vec2::ZERO,
            world: Vec2::ZERO,
            scrolled: 0.0,
            scroll_punch: 0.0,
            scroll_now: 0.0,
            log: Vec::new(),
            ghost: Ghost::new(),
            idle: GHOST_AFTER,
            ghosting: false,
            tick: 0,
            time: 0.0,
        })
    }

    fn log(&mut self, line: String) {
        println!("[KeyboardMouse] {line}");
        self.log.insert(0, line);
        self.log.truncate(LOG_LINES);
    }

    #[allow(clippy::too_many_arguments)]
    fn feel(
        cap: &mut KeyCap,
        tick: u64,
        down: bool,
        pressed: bool,
        released: bool,
        ghost: bool,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        if down {
            cap.held = true;
        }
        let who = if ghost { "   (ghost)" } else { "" };
        if pressed {
            cap.pressed_on = tick;
            cap.press_flash = 1.0;
            lines.push(format!("tick {tick}   {} pressed{who}", cap.name));
        }
        if released {
            let held = tick.saturating_sub(cap.pressed_on);
            cap.held = false;
            cap.release_flash = 1.0;
            let how = if held <= 1 {
                "1 tick, a tap, still caught!".to_owned()
            } else {
                format!("held {held} ticks")
            };
            lines.push(format!("tick {tick}   {} released, {how}{who}", cap.name));
        }
        lines
    }

    fn ripple(&mut self, at: Vec2, colour: Color) {
        let i = self.next_ripple;
        self.next_ripple = (self.next_ripple + 1) % RIPPLES;
        self.ripples[i] = (at, 0.0, colour);
        self.follower_punch = 1.0;
    }
}

impl GalleryScene for InputExample {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let input = ctx.input;
        self.time += dt;
        self.tick += 1;
        let tick = self.tick;

        let touched = input.keys_down().next().is_some()
            || input
                .events()
                .iter()
                .any(|e| matches!(e.event, InputEvent::Key { down: true, .. }))
            || input.mouse_delta != Vec2::ZERO
            || input.scroll != Vec2::ZERO
            || [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
                .iter()
                .any(|b| input.button(*b).pressed);
        self.idle = if touched { 0.0 } else { self.idle + dt };
        let ghosting = self.idle >= GHOST_AFTER;
        if ghosting && !self.ghosting {
            self.ghost.restart();
        }
        if self.ghosting && !ghosting {
            for (_, cap, _) in self.keys.iter_mut() {
                cap.held = false;
            }
            for (_, cap, _) in self.buttons.iter_mut() {
                cap.held = false;
            }
        }
        self.ghosting = ghosting;
        if self.ghosting {
            self.ghost.update(dt);
        }

        // The camera drifts, purely so turning the pointer into the world has something to get right
        let t = self.time;
        self.camera.position = Vec2::new(90.0 * (t * 0.23).sin(), 50.0 * (t * 0.31).sin());

        let mut lines = Vec::new();
        for (key, cap, _) in &mut self.keys {
            lines.extend(Self::feel(
                cap,
                tick,
                input.down(*key),
                input.pressed(*key),
                input.released(*key),
                false,
            ));
            if self.ghosting {
                let now = self.ghost.down.contains(key);
                let before = self.ghost.was_down.contains(key);
                lines.extend(Self::feel(
                    cap,
                    tick,
                    now,
                    now && !before,
                    !now && before,
                    true,
                ));
            }
            cap.animate(dt);
        }

        self.aim = input.mouse;
        self.world = self.camera.screen_to_world(self.aim, ctx.viewport);
        let ghost_pointer = self.ghost.pointer();
        let target = if self.ghosting {
            ghost_pointer
        } else {
            self.world
        };
        let mut ripples = Vec::new();
        for (slot, (button, cap, colour)) in self.buttons.iter_mut().enumerate() {
            let state = input.button(*button);
            lines.extend(Self::feel(
                cap,
                tick,
                state.down,
                state.pressed,
                state.released,
                false,
            ));
            if state.pressed {
                ripples.push((self.world, *colour));
            }
            if self.ghosting {
                let (now, before) = (self.ghost.buttons[slot], self.ghost.was_buttons[slot]);
                lines.extend(Self::feel(
                    cap,
                    tick,
                    now,
                    now && !before,
                    !now && before,
                    true,
                ));
                if now && !before {
                    ripples.push((ghost_pointer, *colour));
                }
            }
            cap.animate(dt);
        }
        for line in lines {
            self.log(line);
        }
        for (at, colour) in ripples {
            self.ripple(at, colour);
        }

        let scroll = input.scroll.y
            + if self.ghosting {
                self.ghost.scroll
            } else {
                0.0
            };
        if scroll != 0.0 {
            self.scrolled += scroll;
            self.scroll_punch = 1.0;
            self.scroll_now = scroll;
        }
        if input.pressed(Key::Backspace) {
            self.log.clear();
        }

        // The follower closes the gap to the target the same fraction of it every second whatever dt is
        self.pointer_dot = target;
        self.follower += (target - self.follower) * (1.0 - (-FOLLOW * dt).exp());
        self.follower_punch = (self.follower_punch - dt * 4.0).max(0.0);
        for ripple in &mut self.ripples {
            ripple.1 = (ripple.1 + dt).min(RIPPLE_LIFE);
        }
        self.scroll_punch = (self.scroll_punch - dt * 5.0).max(0.0);
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let xf = self.camera.transform(ctx.viewport);
        let (follower, punch, ghosting) = (self.follower, self.follower_punch, self.ghosting);
        let (dot, ripples) = (self.pointer_dot, self.ripples);
        frame.transformed(xf, |world| {
            let canvas = &mut world.canvas;
            // The grid at the back
            let mut x = -1000.0;
            while x <= 1000.0 {
                let alpha = if x == 0.0 { 0.16 } else { 0.05 };
                canvas.sprite(
                    &self.art,
                    Rect::new(194., 2., 4., 4.),
                    Rect::new(x - 1.0, -600.0, 2.0, 1200.0),
                    Color::WHITE.with_alpha(alpha),
                );
                x += 100.0;
            }
            let mut y = -600.0;
            while y <= 600.0 {
                let alpha = if y == 0.0 { 0.16 } else { 0.05 };
                canvas.sprite(
                    &self.art,
                    Rect::new(194., 2., 4., 4.),
                    Rect::new(-1000.0, y - 1.0, 2000.0, 2.0),
                    Color::WHITE.with_alpha(alpha),
                );
                y += 100.0;
            }
            for (at, age, colour) in ripples {
                if age >= RIPPLE_LIFE {
                    continue;
                }
                let t = age / RIPPLE_LIFE;
                let grown = 1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t);
                let radius = (20.0 + 300.0 * grown) / 2.0;
                canvas.sprite(
                    &self.art,
                    Rect::new(0., 0., 128., 128.),
                    Rect::new(at.x - radius, at.y - radius, radius * 2.0, radius * 2.0),
                    colour.with_alpha((1.0 - t) * (1.0 - t)),
                );
            }
            let size = 64.0 * (1.0 + 0.4 * punch * punch) / 2.0;
            let ring = if ghosting {
                Color::WHITE.with_alpha(0.55)
            } else {
                Color::WHITE
            };
            canvas.sprite(
                &self.art,
                Rect::new(0., 0., 128., 128.),
                Rect::new(follower.x - size, follower.y - size, size * 2.0, size * 2.0),
                ring,
            );
            canvas.sprite(
                &self.art,
                Rect::new(128., 0., 64., 64.),
                Rect::new(dot.x - 6., dot.y - 6., 12., 12.),
                ring,
            );
        });
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        let design = Design::new(ctx.viewport);
        let k = design.k();
        let font = Font::ui();
        let canvas = &mut frame.ui_canvas;
        card(
            canvas,
            &font,
            design.at(Vec2::new(-776.0, 426.0)),
            k,
            "Keyboard and mouse",
            "The InputState, read in update. Hold keys on the strip,\nclick and scroll anywhere. The camera drifts on purpose:\nthe ring still lands under your pointer thanks to\nscreen_to_world.",
            Some((
                &format!(
                    "Position  {:.0}, {:.0}  (window pixels, y down)\nIn the world  {:.0}, {:.0}  (y up)",
                    self.aim.x, self.aim.y, self.world.x, self.world.y
                ),
                Color::rgb(0.75, 0.9, 1.0),
            )),
        );
        if self.ghosting {
            let alpha = 0.8 + 0.2 * (self.time * 3.0).sin();
            let at = design.at(Vec2::new(-150.0, 410.0));
            canvas.rounded_rect(
                Rect::new(at.x, at.y, 300.0 * k, 40.0 * k),
                8.0 * k,
                Color::rgba(0.13, 0.15, 0.21, 0.94 * alpha),
            );
            text_block(
                canvas,
                &font,
                "nobody is touching anything: the ghost plays",
                at + Vec2::new(150.0 * k, 12.0 * k),
                11.0 * k,
                Color::rgba(0.93, 0.95, 1.0, alpha),
                true,
            );
        }
        for (_, cap, centre) in &self.keys {
            let rect = design.rect(
                *centre - Vec2::new(cap.width / 2.0, KEY_SIZE / 2.0),
                *centre + Vec2::new(cap.width / 2.0, KEY_SIZE / 2.0),
            );
            canvas.rounded_rect(rect, 6.0 * k, cap.colour());
            let size = font.measure(&cap.name, 16.0 * k);
            let _ = canvas.text(
                &font,
                &cap.name,
                Vec2::new(
                    rect.center().x - size.x / 2.0,
                    rect.center().y - size.y / 2.0,
                ),
                16.0 * k,
                Color::rgb(0.05, 0.06, 0.1).lerp(Color::WHITE, if cap.held { 0.0 } else { 0.9 }),
            );
        }
        for (i, (_, cap, colour)) in self.buttons.iter().enumerate() {
            let centre = Vec2::new(300.0 + i as f32 * 100.0, -150.0);
            let rect = design.rect(
                centre - Vec2::new(cap.width / 2.0, KEY_SIZE / 2.0),
                centre + Vec2::new(cap.width / 2.0, KEY_SIZE / 2.0),
            );
            let base = cap.colour();
            canvas.rounded_rect(rect, 6.0 * k, if cap.held { *colour } else { base });
            let size = font.measure(&cap.name, 14.0 * k);
            let _ = canvas.text(
                &font,
                &cap.name,
                Vec2::new(
                    rect.center().x - size.x / 2.0,
                    rect.center().y - size.y / 2.0,
                ),
                14.0 * k,
                Color::WHITE,
            );
        }
        // The wheel
        let at = design.at(Vec2::new(480.0, -120.0));
        let punch = 1.0 + 0.35 * self.scroll_punch;
        let total = format!("{:+.1}", self.scrolled)
            .replace("+0.0", "0")
            .replace("-0.0", "0");
        let _ = canvas.text(
            &font,
            &total,
            at,
            34.0 * k * punch,
            Color::rgb(1.0, 0.85, 0.4),
        );
        let now = if self.scroll_now == 0.0 {
            "Scroll this update: none yet".to_owned()
        } else {
            format!("Scroll this update: {:+.2}", self.scroll_now)
        };
        let _ = canvas.text(
            &font,
            &now,
            at + Vec2::new(0.0, 48.0 * k),
            13.0 * k,
            Color::rgba(0.93, 0.95, 1.0, 0.55),
        );
        // The log
        let log = if self.log.is_empty() {
            "nothing yet, go on, press something".to_owned()
        } else {
            self.log.join("\n")
        };
        let at = design.at(Vec2::new(-780.0, -380.0));
        text_block(
            canvas,
            &font,
            &log,
            at,
            12.0 * k,
            Color::rgba(0.93, 0.95, 1.0, 0.9),
            false,
        );
    }

    fn clear_color(&self) -> Color {
        Color::rgb(0.09, 0.1, 0.14)
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Keys on the strip",
                action: "light up, and go in the log",
            },
            Control {
                input: "Mouse",
                action: "the ring chases it",
            },
            Control {
                input: "Left / right / middle",
                action: "ripples, a colour each",
            },
            Control {
                input: "Wheel",
                action: "counted",
            },
            Control {
                input: "Backspace",
                action: "clear the log",
            },
        ]
    }
}

// ------------------------------------------------------------------------------------------------------------------
// camera
// ------------------------------------------------------------------------------------------------------------------

const ISLAND_PNG: &[u8] =
    include_bytes!("../../../Horizon.Testing/Assets/examples/camera/island.png");
const MINIMAP_PNG: &[u8] =
    include_bytes!("../../../Horizon.Testing/Assets/examples/camera/minimap.png");
const PROPS_PNG: &[u8] =
    include_bytes!("../../../Horizon.Testing/Assets/examples/camera/props.png");

const PIXEL: f32 = 4.0;
const TILE: i32 = 16;
const COLUMNS: i32 = 96;
const ROWS: i32 = 64;
const MAP: Vec2 = Vec2::new((COLUMNS * TILE) as f32, (ROWS * TILE) as f32);
const ZOOM_LEVELS: [f32; 5] = [0.5, 2.0 / 3.0, 1.0, 4.0 / 3.0, 2.0];
const AUTO_ZOOMS: [usize; 4] = [2, 1, 2, 3];
const ZOOM_EVERY: f32 = 5.0;
const FOLLOW_RATE: f32 = 3.0;
const ZOOM_RATE: f32 = 4.0;
const WALK_SPEED: f32 = 46.0;
const REST_TIME: f32 = 0.8;
const CUT_EVERY: f32 = 9.0;
const CUT_DISTANCE: f32 = 520.0;
const CRITTERS: usize = 60;
const MINIMAP_FRAME: f32 = 2.0;
const MINIMAP_SCALE: f32 = 3.0;
const READOUT_EVERY: f32 = 0.1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Terrain {
    Grass,
    Path,
    Sand,
    Water,
}

fn terrain_at_tile(column: i32, row: i32) -> Terrain {
    let (c, r) = (column as f32, row as f32);
    let x = c / COLUMNS as f32 * 2.0 - 1.0;
    let y = r / ROWS as f32 * 2.0 - 1.0;
    let land = 1.0 - (x * x * 0.9 + y * y)
        + 0.18 * (c * 0.31 + 1.0).sin() * (r * 0.27).cos()
        + 0.12 * ((c + r) * 0.19 + 2.0).sin()
        - 0.35 * (-((x + 0.25) * (x + 0.25) + (y - 0.2) * (y - 0.2)) * 30.0).exp();
    if land < 0.18 {
        return Terrain::Water;
    }
    if land < 0.27 {
        return Terrain::Sand;
    }
    let road = ROWS as f32 * 0.45 + 6.0 * (c * 0.12).sin();
    let lane = COLUMNS as f32 * 0.62 + 4.0 * (r * 0.17 + 1.0).sin();
    if (r - road).abs() < 1.0 || (c - lane).abs() < 1.0 {
        return Terrain::Path;
    }
    Terrain::Grass
}

fn terrain_at(world: Vec2) -> Terrain {
    terrain_at_tile(
        (world.x / TILE as f32) as i32,
        (world.y / TILE as f32) as i32,
    )
}

/// A cell of the props sheet: which, its first frame's column and row, how many frames run right and how long each is up.
#[derive(Clone, Copy)]
struct Cell {
    column: i32,
    row: i32,
    frames: usize,
    frame_time: f32,
}

impl Cell {
    const fn new(column: i32, row: i32, frames: usize, frame_time: f32) -> Self {
        Self {
            column,
            row,
            frames,
            frame_time,
        }
    }

    fn source(&self, time: f32) -> Rect {
        let frame = if self.frames > 1 && self.frame_time > 0.0 {
            (time / self.frame_time) as usize % self.frames
        } else {
            0
        };
        Rect::new(
            (self.column + frame as i32) as f32 * TILE as f32,
            self.row as f32 * TILE as f32,
            TILE as f32,
            TILE as f32,
        )
    }
}

const TREE: Cell = Cell::new(0, 0, 1, 0.0);
const BUSH: Cell = Cell::new(1, 0, 1, 0.0);
const ROCK: Cell = Cell::new(2, 0, 1, 0.0);
const FLOWER: Cell = Cell::new(3, 0, 2, 0.4);
const CROSS: Cell = Cell::new(5, 0, 1, 0.0);
const WALK: Cell = Cell::new(0, 1, 4, 0.12);
const IDLE: Cell = Cell::new(4, 1, 2, 0.4);
const CRITTER: Cell = Cell::new(0, 2, 2, 0.18);

struct Prop {
    cell: Cell,
    position: Vec2,
}

struct Critter {
    home: Vec2,
    radius: f32,
    speed: f32,
    phase: f32,
    position: Vec2,
}

/// `CameraExample`: a hero wanders a pixel art island and a `Camera2D` chases him: it follows, zooms, shows the world on
/// whole pixels and cuts when he is teleported. The minimap shows the part of the world it sees.
pub struct CameraExample {
    camera: Camera2D,
    hud: Camera2D,
    island: Image,
    minimap: Image,
    props_image: Image,
    flash_image: Image,
    props: Vec<Prop>,
    critters: Vec<Critter>,
    rng: Rng,
    time: f32,
    hero: Vec2,
    hero_walking: bool,
    hero_flipped: bool,
    hero_time: f32,
    target: Vec2,
    rest_left: f32,
    eye: Vec2,
    zoom_level: usize,
    auto_zoom: usize,
    zoom_timer: f32,
    zoom_touched: bool,
    anchored: bool,
    cut_timer: f32,
    cuts: u32,
    flash: Option<(Vec2, f32)>,
    mouse_world: Vec2,
    critter_count: usize,
    readout: String,
    readout_timer: f32,
}

impl CameraExample {
    pub fn new() -> Self {
        let island = Image::decode(ISLAND_PNG, Filter::Nearest).expect("island.png decode");
        let minimap = Image::decode(MINIMAP_PNG, Filter::Nearest).expect("minimap.png decode");
        let props_image = Image::decode(PROPS_PNG, Filter::Nearest).expect("props.png decode");
        let mut camera = Camera2D::new(DESIGN / PIXEL);
        camera.pixel_snap = 1.0;
        camera.zoom = ZOOM_LEVELS[2];
        let mut example = Self {
            camera,
            hud: Camera2D::new(DESIGN),
            island,
            minimap,
            flash_image: flash_mask(&props_image),
            props_image,
            props: Vec::new(),
            critters: Vec::new(),
            rng: Rng::new(1234),
            time: 0.0,
            hero: Vec2::ZERO,
            hero_walking: false,
            hero_flipped: false,
            hero_time: 0.0,
            target: Vec2::ZERO,
            rest_left: 0.0,
            eye: Vec2::ZERO,
            zoom_level: 2,
            auto_zoom: 0,
            zoom_timer: 0.0,
            zoom_touched: false,
            anchored: true,
            cut_timer: 0.0,
            cuts: 0,
            flash: None,
            mouse_world: Vec2::ZERO,
            critter_count: 0,
            readout: String::new(),
            readout_timer: READOUT_EVERY,
        };
        example.place_props();
        for _ in 0..CRITTERS {
            let home = example.random_land(48.0);
            let radius = 6.0 + example.rng.next_f32() * 22.0;
            let speed = 0.6 + example.rng.next_f32() * 1.4;
            let phase = example.rng.next_f32() * std::f32::consts::TAU;
            example.critters.push(Critter {
                home,
                radius,
                speed,
                phase,
                position: home,
            });
        }
        example.hero = example.random_land(96.0);
        example.target = example.random_land(96.0);
        example.eye = example.hero;
        example.camera.position = example.clamped(example.eye, example.camera.zoom);
        example
    }

    fn place_props(&mut self) {
        let kinds = [TREE, TREE, TREE, BUSH, BUSH, ROCK, FLOWER, FLOWER];
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                if terrain_at_tile(column, row) != Terrain::Grass || self.rng.next_f32() > 0.07 {
                    continue;
                }
                let position = Vec2::new(
                    (column * TILE + 2) as f32 + self.rng.next_usize((TILE - 4) as usize) as f32,
                    (row * TILE + 2) as f32 + self.rng.next_usize((TILE - 4) as usize) as f32,
                );
                let cell = kinds[self.rng.next_usize(kinds.len())];
                self.props.push(Prop { cell, position });
            }
        }
    }

    fn random_land(&mut self, margin: f32) -> Vec2 {
        loop {
            let spot = Vec2::new(
                margin + self.rng.next_f32() * (MAP.x - 2.0 * margin),
                margin + self.rng.next_f32() * (MAP.y - 2.0 * margin),
            );
            if terrain_at(spot) != Terrain::Water {
                return spot;
            }
        }
    }

    fn far_from(&mut self, from: Vec2) -> Vec2 {
        loop {
            let spot = self.random_land(96.0);
            if spot.distance(from) >= CUT_DISTANCE {
                return spot;
            }
        }
    }

    fn clamped(&self, eye: Vec2, zoom: f32) -> Vec2 {
        let half = self.camera.view_size * zoom / 2.0;
        Vec2::new(
            if half.x * 2.0 >= MAP.x {
                MAP.x / 2.0
            } else {
                eye.x.clamp(half.x, MAP.x - half.x)
            },
            if half.y * 2.0 >= MAP.y {
                MAP.y / 2.0
            } else {
                eye.y.clamp(half.y, MAP.y - half.y)
            },
        )
    }

    fn cut(&mut self, to: Vec2) {
        self.cut_timer = 0.0;
        self.cuts += 1;
        self.hero = to;
        self.target = self.random_land(64.0);
        self.rest_left = 0.0;
        // Put there, not moved there: the camera goes straight to him and is shown there at once
        self.eye = to;
        self.camera.position = self.clamped(self.eye, self.camera.zoom);
        self.flash = Some((to, 0.0));
    }

    fn to_minimap(world: Vec2) -> Vec2 {
        minimap_centre() + (world - MAP / 2.0) * (MINIMAP_SCALE / TILE as f32)
    }

    fn update_readout(&mut self) {
        let bounds = self.camera.bounds();
        let position = self.camera.position;
        let pixels = DESIGN.x / (self.camera.view_size.x * self.camera.zoom);
        let snap = if self.camera.pixel_snap > 0.0 {
            format!(
                "{:.0}, from {}",
                self.camera.pixel_snap,
                if self.anchored { "the hero" } else { "(0, 0)" }
            )
        } else {
            "off".to_owned()
        };
        let autopilot = if self.zoom_touched {
            ""
        } else {
            "  (on autopilot)"
        };
        self.readout = format!(
            "Position  {:.1}, {:.1}\nZoom  {:.2}, {:.1} screen pixels an art pixel{autopilot}\nPixelSnap  {snap}\nPixelSnapAnchor  {:.1}, {:.1}\nBounds  {:.0}, {:.0}, {:.0} x {:.0}\nMouse in the world  {:.0}, {:.0}\nCritters on screen  {} of {CRITTERS}\nCuts  {}, the next in {:.0} s",
            position.x,
            position.y,
            self.camera.zoom,
            pixels,
            self.camera.pixel_snap_anchor.x,
            self.camera.pixel_snap_anchor.y,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            self.mouse_world.x,
            self.mouse_world.y,
            self.critter_count,
            self.cuts,
            CUT_EVERY - self.cut_timer,
        );
    }
}

fn minimap_size() -> Vec2 {
    Vec2::new(
        COLUMNS as f32 + 2.0 * MINIMAP_FRAME,
        ROWS as f32 + 2.0 * MINIMAP_FRAME,
    ) * MINIMAP_SCALE
}

fn minimap_centre() -> Vec2 {
    Vec2::new(DESIGN.x / 2.0 - 24.0, DESIGN.y / 2.0 - 24.0) - minimap_size() / 2.0
}

/// A cell of an image on the canvas with its `origin` (the middle of its bottom edge when `bottom`) at `at`, upright
/// inside the y up camera.
pub(super) fn flash_mask(image: &Image) -> Image {
    let mut pixels = image.rgba();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[..3].fill(255);
    }
    Image::from_rgba(image.width(), image.height(), pixels, image.filter())
        .expect("same dimensions as source")
}

fn draw_cell(
    canvas: &mut Canvas,
    image: &Image,
    src: Rect,
    at: Vec2,
    size: Vec2,
    bottom: bool,
    flip_x: bool,
    tint: Color,
) {
    let centre = if bottom {
        at + Vec2::new(0.0, size.y / 2.0)
    } else {
        at
    };
    let sx = if flip_x { -1.0 } else { 1.0 };
    let xf = Affine2::from_translation(centre) * Affine2::from_scale(Vec2::new(sx, -1.0));
    canvas.transformed(xf, |c| {
        c.sprite(
            image,
            src,
            Rect::new(-size.x / 2.0, -size.y / 2.0, size.x, size.y),
            tint,
        )
    });
}

impl GalleryScene for CameraExample {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let input = ctx.input;
        self.time += dt;
        self.hero_time += dt;

        // Read the camera before it moves: that is the picture the player is looking at
        self.mouse_world = self.camera.screen_to_world(input.mouse, ctx.viewport);
        let bounds = self.camera.bounds();
        self.critter_count = self
            .critters
            .iter()
            .filter(|c| bounds.contains(c.position))
            .count();

        let mut zoom = 0i32;
        if input.pressed(Key::Q) || input.scroll.y < 0.0 {
            zoom = 1;
        }
        if input.pressed(Key::E) || input.scroll.y > 0.0 {
            zoom = -1;
        }
        if zoom != 0 {
            self.zoom_touched = true;
            self.zoom_level =
                (self.zoom_level as i32 + zoom).clamp(0, ZOOM_LEVELS.len() as i32 - 1) as usize;
        }
        if input.pressed(Key::P) {
            self.camera.pixel_snap = if self.camera.pixel_snap > 0.0 {
                0.0
            } else {
                1.0
            };
        }
        if input.pressed(Key::H) {
            self.anchored = !self.anchored;
        }
        if input.pressed(Key::Space) {
            let to = self.far_from(self.hero);
            self.cut(to);
        }
        // A click on the card is the card's, not a place to walk to
        let card = Rect::new(
            0.0,
            0.0,
            560.0 * ctx.viewport.width / DESIGN.x,
            360.0 * ctx.viewport.height / DESIGN.y,
        );
        if input.button(MouseButton::Left).pressed && !card.contains(input.mouse) {
            self.target = self.mouse_world.clamp(Vec2::ZERO, MAP);
            self.rest_left = 0.0;
        }

        self.zoom_timer += dt;
        if !self.zoom_touched && self.zoom_timer >= ZOOM_EVERY {
            self.zoom_timer = 0.0;
            self.auto_zoom = (self.auto_zoom + 1) % AUTO_ZOOMS.len();
            self.zoom_level = AUTO_ZOOMS[self.auto_zoom];
        }
        self.cut_timer += dt;
        if self.cut_timer >= CUT_EVERY {
            let to = self.far_from(self.hero);
            self.cut(to);
        }

        // The hero walks to his target, rests, then picks another
        let to_go = self.target - self.hero;
        let distance = to_go.length();
        if self.rest_left > 0.0 {
            self.rest_left -= dt;
            self.hero_walking = false;
            if self.rest_left <= 0.0 {
                self.target = self.random_land(64.0);
            }
        } else if distance <= WALK_SPEED * dt {
            self.hero = self.target;
            self.hero_walking = false;
            self.rest_left = REST_TIME;
        } else {
            let step = to_go / distance * WALK_SPEED * dt;
            self.hero += step;
            self.hero_walking = true;
            if step.x.abs() > 0.001 {
                self.hero_flipped = step.x < 0.0;
            }
        }
        for critter in &mut self.critters {
            let angle = critter.phase + self.time * critter.speed;
            critter.position =
                critter.home + Vec2::new(angle.cos(), angle.sin() * 0.6) * critter.radius;
        }

        // Ease the zoom, follow the hero with the same fraction of the gap every second whatever dt is
        let zoom = ZOOM_LEVELS[self.zoom_level];
        if (self.camera.zoom - zoom).abs() > 0.0005 {
            self.camera.zoom += (zoom - self.camera.zoom) * (1.0 - (-ZOOM_RATE * dt).exp());
        } else if self.camera.zoom != zoom {
            self.camera.zoom = zoom;
        }
        self.eye = self.eye.lerp(self.hero, 1.0 - (-FOLLOW_RATE * dt).exp());
        self.camera.position = self.clamped(self.eye, self.camera.zoom);
        // Anchored to the hero the camera is always a whole number of pixels from him: he holds still on screen
        self.camera.pixel_snap_anchor = if self.anchored { self.hero } else { Vec2::ZERO };

        if let Some((at, age)) = self.flash {
            self.flash = (age + dt < 0.5).then_some((at, age + dt));
        }
        self.readout_timer += dt;
        if self.readout_timer >= READOUT_EVERY {
            self.readout_timer = 0.0;
            self.update_readout();
        }
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let xf = self.camera.transform(ctx.viewport);
        let time = self.time;
        frame.transformed(xf, |world| {
            let canvas = &mut world.canvas;
            // The whole island is one big sprite, a unit of the world to a pixel of the picture
            draw_cell(
                canvas,
                &self.island,
                Rect::new(0.0, 0.0, MAP.x, MAP.y),
                MAP / 2.0,
                MAP,
                false,
                false,
                Color::WHITE,
            );
            let bounds = self.camera.bounds().expand(TILE as f32);
            let tile = Vec2::splat(TILE as f32);
            let mut sorted: Vec<&Prop> = self
                .props
                .iter()
                .filter(|p| bounds.contains(p.position))
                .collect();
            sorted.sort_by(|a, b| b.position.y.total_cmp(&a.position.y));
            for prop in sorted {
                draw_cell(
                    canvas,
                    &self.props_image,
                    prop.cell.source(time),
                    prop.position,
                    tile,
                    true,
                    false,
                    Color::WHITE,
                );
            }
            for critter in self.critters.iter().filter(|c| bounds.contains(c.position)) {
                draw_cell(
                    canvas,
                    &self.props_image,
                    CRITTER.source(time),
                    critter.position,
                    tile,
                    true,
                    false,
                    Color::WHITE,
                );
            }
            // The yellow cross is where he is off to, bobbing so it can be spotted
            let waypoint = self.target + Vec2::new(0.0, 2.0 * (time * 5.0).sin());
            draw_cell(
                canvas,
                &self.props_image,
                CROSS.source(time),
                waypoint,
                tile,
                false,
                false,
                Color::rgb(1.0, 0.85, 0.3),
            );
            draw_cell(
                canvas,
                &self.props_image,
                CROSS.source(time),
                self.mouse_world,
                tile,
                false,
                false,
                Color::WHITE,
            );
            let hero_cell = if self.hero_walking { WALK } else { IDLE };
            draw_cell(
                canvas,
                &self.props_image,
                hero_cell.source(self.hero_time),
                self.hero,
                tile,
                true,
                self.hero_flipped,
                Color::WHITE,
            );
            if let Some((_, age)) = self.flash {
                draw_cell(
                    canvas,
                    &self.flash_image,
                    hero_cell.source(self.hero_time),
                    self.hero,
                    tile,
                    true,
                    self.hero_flipped,
                    Color::WHITE.with_alpha(1. - age / 0.5),
                );
            }
        });
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        let design = Design::new(ctx.viewport);
        let k = design.k();
        let font = Font::ui();
        // The minimap goes through a camera of its own that never moves
        let xf = self.hud.transform(ctx.viewport);
        let size = minimap_size();
        let centre = minimap_centre();
        let bounds = self.camera.bounds();
        let (min, max) = (
            Self::to_minimap(Vec2::new(bounds.x, bounds.y)),
            Self::to_minimap(Vec2::new(bounds.right(), bounds.bottom())),
        );
        let hero_dot = Self::to_minimap(self.hero);
        let minimap = &self.minimap;
        frame.ui_canvas.transformed(xf, |canvas| {
            let sheet = Rect::new(0.0, 0.0, minimap.width() as f32, minimap.height() as f32);
            draw_cell(
                canvas,
                minimap,
                sheet,
                centre,
                size,
                false,
                false,
                Color::WHITE,
            );
            let white = Color::WHITE.with_alpha(0.95);
            let middle = (min + max) / 2.0;
            let extent = max - min;
            canvas.fill_rect(Rect::new(min.x, min.y - 1.0, extent.x, 2.0), white);
            canvas.fill_rect(Rect::new(min.x, max.y - 1.0, extent.x, 2.0), white);
            canvas.fill_rect(Rect::new(min.x - 1.0, min.y, 2.0, extent.y), white);
            canvas.fill_rect(Rect::new(max.x - 1.0, min.y, 2.0, extent.y), white);
            let _ = middle;
            canvas.circle(hero_dot, 3.0, Color::rgb(1.0, 0.3, 0.35));
        });
        let canvas = &mut frame.ui_canvas;
        card(
            canvas,
            &font,
            design.at(Vec2::new(-776.0, 426.0)),
            k,
            "Cameras",
            "One Camera2D following the hero about. It zooms,\nonly ever shows the art on whole pixels, and cuts\nstraight to him when he is teleported. The minimap\ngoes through a second camera that never moves.",
            Some((&self.readout, Color::rgb(0.75, 0.9, 1.0))),
        );
        let at = design.at(Vec2::new(
            DESIGN.x / 2.0 - 24.0,
            DESIGN.y / 2.0 - 24.0 - size.y - 8.0,
        ));
        let text = "The white box is camera.bounds()";
        let width = font.measure(text, 13.0 * k).x + 20.0 * k;
        canvas.rounded_rect(
            Rect::new(at.x - width, at.y, width, 26.0 * k),
            6.0 * k,
            Color::rgba(0.1, 0.12, 0.17, 0.88),
        );
        let _ = canvas.text(
            &font,
            text,
            Vec2::new(at.x - width + 10.0 * k, at.y + 6.0 * k),
            13.0 * k,
            Color::WHITE.with_alpha(0.9),
        );
    }

    fn clear_color(&self) -> Color {
        Color::rgb(0.2, 0.42, 0.75)
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Q / E, wheel",
                action: "zoom out / in",
            },
            Control {
                input: "P",
                action: "pixel snapping on and off",
            },
            Control {
                input: "H",
                action: "anchor the snapping to the hero",
            },
            Control {
                input: "Space",
                action: "teleport the hero, the camera cuts",
            },
            Control {
                input: "Left click",
                action: "send the hero walking there",
            },
        ]
    }
}

// ------------------------------------------------------------------------------------------------------------------
// ui
// ------------------------------------------------------------------------------------------------------------------

const PANEL: &str = include_str!("../../../Horizon.Testing/Assets/examples/ui/panel.layout.hor");

fn corner(anchor: Origin, offset: Vec2) -> Style {
    Style {
        anchor,
        pivot: Some(anchor),
        position: offset,
        size: Vec2::new(240.0, 22.0),
        ..Style::default()
    }
}

/// `UIBasicsExample`: a HUD pinned to the corners of the window, a panel out of the layout file
/// `panel.layout.hor` and the same kind of panel made in code. Press, drag, and Space scales the one out of the file.
pub struct UiBasics {
    compositor: UiCompositor,
    written: ModuleId,
    native: ModuleId,
    hud: ModuleId,
    layout: LayoutView,
    health: WidgetId,
    stamina: WidgetId,
    status: WidgetId,
    hurt: WidgetId,
    heal: WidgetId,
    show_hud: WidgetId,
}

fn set_module_ui(compositor: &mut UiCompositor, module: ModuleId, ui: Ui) {
    if let Some(m) = compositor.module_mut(module) {
        m.ui = ui;
    }
}

impl UiBasics {
    pub fn new() -> Result<Self, String> {
        let mut compositor = UiCompositor::new();

        let hud = compositor.create_named("hud");
        let mut ui = Ui::new();
        let health = ui.add(ProgressBar::new(0.75));
        ui.set_style(health, corner(Origin::TopLeft, Vec2::new(24.0, 48.0)));
        let stamina = ui.add(ProgressBar::new(0.4));
        ui.set_style(stamina, corner(Origin::TopRight, Vec2::new(-24.0, 48.0)));
        let mut label = Label::new("");
        label.size = 16.0;
        let status = ui.add(label);
        ui.set_style(status, corner(Origin::Bottom, Vec2::new(0.0, -84.0)));
        set_module_ui(&mut compositor, hud, ui);

        // The panel out of its file
        let written = compositor.create_named("written");
        let mut ui = Ui::new();
        let tree = LayoutDocument::parse(PANEL)?.preview(&|_| Err("nothing is included".into()))?;
        let layout = LayoutView::build(&mut ui, tree, None)?;
        set_module_ui(&mut compositor, written, ui);
        if let Some(module) = compositor.module_mut(written) {
            module.position = Vec2::new(-300.0, 0.0);
        }

        // And the same panel made in code
        let native = compositor.create_named("native");
        let mut ui = Ui::new();
        let panel = ui.add(Panel::new().with_color(Color::rgba(0.1, 0.12, 0.17, 0.92)));
        ui.set_style(
            panel,
            Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                padding: Insets::all(24.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 16.0,
                    stretch: true,
                },
                ..Style::default()
            },
        );
        let mut title = Label::new("Built in Rust");
        title.size = 22.0;
        ui.add_child(panel, title);
        let hurt = ui.add_child(panel, Button::new("Hurt"));
        let heal = ui.add_child(panel, Button::new("Heal"));
        let mut locked = Button::new("Locked");
        locked.enabled = false;
        ui.add_child(panel, locked);
        let mut toggle = Toggle::new("Show the HUD bars");
        toggle.on = true;
        let show_hud = ui.add_child(panel, toggle);
        set_module_ui(&mut compositor, native, ui);
        if let Some(module) = compositor.module_mut(native) {
            module.position = Vec2::new(300.0, 0.0);
        }

        Ok(Self {
            compositor,
            written,
            native,
            hud,
            layout,
            health,
            stamina,
            status,
            hurt,
            heal,
            show_hud,
        })
    }

    /// What the names behind `on_` in the layout do.
    fn hear(&mut self, widget: WidgetId, action: &Action) {
        let Some(module) = self.compositor.module_mut(self.written) else { return };
        let part = |name| self.layout.get(name);
        for said in self.layout.said(&module.ui, widget, action) {
            let Some(bar) = part("charge").and_then(|id| module.ui.get_mut::<ProgressBar>(id)) else { return };
            match (said.name.as_str(), said.value) {
                ("less", _) => bar.value = (bar.value - 0.1).max(bar.min),
                ("more", _) => bar.value = (bar.value + 0.1).min(bar.max),
                ("level", Some(value)) => bar.value = value.as_f64().unwrap_or_default() as f32,
                ("numbers", Some(value)) => bar.show_text = value.as_bool().unwrap_or_default(),
                _ => {}
            }
            let charge = bar.value;
            if let Some(level) = part("level").and_then(|id| module.ui.get_mut::<Slider>(id)) {
                level.value = charge;
            }
        }
    }

    fn nudge_health(&mut self, amount: f32) {
        if let Some(m) = self.compositor.module_mut(self.hud)
            && let Some(bar) = m.ui.get_mut::<ProgressBar>(self.health)
        {
            let range = bar.max - bar.min;
            bar.value = (bar.value + amount * range).clamp(bar.min, bar.max);
        }
    }
}

impl GalleryScene for UiBasics {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        self.compositor.update(ctx.input, ctx.viewport, dt);
        for (module, widget, action) in self.compositor.drain_actions() {
            if module == self.written {
                self.hear(widget, &action);
            } else if module == self.native {
                if matches!(action, Action::Pressed) && widget == self.hurt {
                    self.nudge_health(-0.25);
                } else if matches!(action, Action::Pressed) && widget == self.heal {
                    self.nudge_health(0.25);
                } else if matches!(action, Action::Changed) && widget == self.show_hud {
                    let on = self
                        .compositor
                        .module(self.native)
                        .and_then(|m| m.ui.get::<Toggle>(self.show_hud))
                        .is_none_or(|t| t.on);
                    if let Some(m) = self.compositor.module_mut(self.hud) {
                        m.ui.set_visible(self.health, on);
                        m.ui.set_visible(self.stamina, on);
                    }
                }
            }
        }
        let over = self.compositor.is_pointer_over_ui();
        let line = if over {
            "The pointer is over the UI"
        } else {
            "The pointer is over the game"
        };
        if let Some(m) = self.compositor.module_mut(self.hud)
            && let Some(label) = m.ui.get_mut::<Label>(self.status)
            && label.text() != line
        {
            label.set_text(line);
        }
        // A scaled module is still pressed where it is drawn
        if ctx.input.pressed(Key::Space)
            && let Some(m) = self.compositor.module_mut(self.written)
        {
            m.scale = if m.scale.x >= 1.5 {
                Vec2::ONE
            } else {
                m.scale + Vec2::splat(0.25)
            };
        }
        if self.compositor.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.compositor.draw(&mut frame.ui_canvas);
    }

    fn clear_color(&self) -> Color {
        Color::rgb(0.22, 0.27, 0.36)
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Mouse",
                action: "press, drag",
            },
            Control {
                input: "Space",
                action: "scale the panel out of the file",
            },
        ]
    }

    fn wants_redraw(&self) -> bool {
        false
    }
}
