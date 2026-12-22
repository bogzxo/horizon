//! Port of C# `Horizon.Testing/Examples/FirstSteps/SpritesExample.cs` (`sprites`).
//!
//! Draws layered 2D pixel sprites (tiled ground, drifting clouds, animated coins,
//! hero hopping slime, 8-trick showcase slime, specimens, and coin bursts) using the
//! C# `blob.png`, `props.png`, and `props.hor` assets inside a `1600x900` `+Y` up camera.

use super::{Rng, ease_out_back, ease_out_cubic, ease_out_quad};
use horizon::{
    atlas::{GridAnimationManager, GridSpriteSheet, SpriteSheetDefinition, decode_grid_image},
    input::GamepadInput as Pad,
    prelude::*,
};
use horizon_graphics::Filter;

const BLOB_PNG: &[u8] = include_bytes!("../../../Horizon.Testing/Assets/examples/sprites/blob.png");
const PROPS_PNG: &[u8] =
    include_bytes!("../../../Horizon.Testing/Assets/examples/sprites/props.png");
const PROPS_HOR: &str = include_str!("../../../Horizon.Testing/Assets/examples/sprites/props.hor");

pub const SKY_COLOR: Color = Color::rgba(0.29, 0.45, 0.66, 1.0);
const DESIGN_W: f32 = 1600.0;
const DESIGN_H: f32 = 900.0;
const CELL: f32 = 16.0;
const GROUND: f32 = -300.0;
const ROW: f32 = 120.0;
const BIG_X: f32 = 0.;
const BIG_SCALE: f32 = 12.0;
const TRICK_EVERY: f32 = 2.4;
const FLOOR_SCALE: f32 = 4.0;
const FLOOR_TOP_Y: f32 = GROUND - 32.0;
const HERO_SCALE: f32 = 6.;
const HOP_LIMIT: f32 = 680.0;
const HOP_TIME: f32 = 0.5;
const HOP_DISTANCE: f32 = 110.0;
const HOP_HEIGHT: f32 = 100.0;
const REST_TIME: f32 = 1.2;
const BURST_COUNT: usize = 8;

struct PropRects {
    grass: Rect,
    dirt: Rect,
    cloud: Rect,
    dot: Rect,
    coins: Vec<Rect>,
    coin_time: f32,
}
impl PropRects {
    fn from_hor(image: &Image) -> Result<Self, String> {
        let sheet = SpriteSheetDefinition::open_with_bytes("props.hor", |path| match path {
            "props.hor" => Ok(PROPS_HOR.as_bytes().to_vec()),
            "props.png" => Ok(PROPS_PNG.to_vec()),
            _ => Err(format!("unexpected props dependency {path}")),
        })
        .map_err(|e| e.to_string())?;
        let frames = |name: &str| -> Result<(Vec<Rect>, f32), String> {
            let d = sheet
                .resolve(name, None)
                .ok_or_else(|| format!("props.hor missing {name}"))?;
            if d.image_path != "props.png" || d.width <= 0 || d.height <= 0 || d.frame_count() == 0
            {
                return Err(format!("invalid {name} definition in props.hor"));
            }
            let mut cells = Vec::new();
            for i in 0..d.frame_count() {
                let (x, y) = d.frame_at(i);
                let r = Rect::new(x as f32, y as f32, d.width as f32, d.height as f32);
                if x < 0 || y < 0 || r.right() > image.size().x || r.bottom() > image.size().y {
                    return Err(format!("props.hor {name} frame {i} outside image"));
                }
                cells.push(r);
            }
            Ok((cells, d.frame_time_seconds))
        };
        let (coins, coin_time) = frames("coin")?;
        if !(coin_time.is_finite() && coin_time > 0.) {
            return Err("invalid coin time".into());
        }
        Ok(Self {
            grass: frames("grass")?.0[0],
            dirt: frames("dirt")?.0[0],
            cloud: frames("cloud")?.0[0],
            dot: frames("dot")?.0[0],
            coins,
            coin_time,
        })
    }
    fn coin_frame(&self, time: f32) -> Rect {
        self.coins[(time / self.coin_time) as usize % self.coins.len()]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlobAnim {
    Idle,
    Hop,
    Blink,
}

impl BlobAnim {
    fn row_frames_time(self) -> (usize, usize, f32, &'static str) {
        match self {
            Self::Idle => (0, 4, 0.18, "idle"),
            Self::Hop => (1, 6, 0.10, "hop"),
            Self::Blink => (2, 8, 0.12, "blink"),
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Idle => Self::Hop,
            Self::Hop => Self::Blink,
            Self::Blink => Self::Idle,
        }
    }

    fn name(self) -> &'static str {
        self.row_frames_time().3
    }
}
// The C# blob uses FromTexture and AddAnimation. Only the separate prop atlas has a HIDL file.
struct Blob {
    manager: GridAnimationManager,
    frames: [Vec<Rect>; 3],
}
impl Blob {
    fn new(sheet: &GridSpriteSheet, seed: u64) -> Result<Self, String> {
        let mut manager = GridAnimationManager::with_seed(Vec2::splat(CELL), seed);
        let mut frames: [Vec<Rect>; 3] = Default::default();
        for anim in [BlobAnim::Idle, BlobAnim::Hop, BlobAnim::Blink] {
            let (row, n, time, name) = anim.row_frames_time();
            manager.add_animation(name, vec2(0., row as f32), n as u32, time, None, 0);
            let clip = manager
                .animation(name)
                .ok_or_else(|| format!("missing blob animation {name}"))?;
            for region in sheet.frame_regions(clip) {
                let r = Rect::from_min_size(region.position, region.size);
                if r.right() > sheet.width() as f32 || r.bottom() > sheet.height() as f32 {
                    return Err(format!("{name} exceeds blob.png"));
                }
                frames[row].push(r);
            }
        }
        Ok(Self { manager, frames })
    }
    fn frame(&self, anim: BlobAnim) -> Rect {
        let (_, i) = self
            .manager
            .frame(anim.name())
            .expect("validated blob clip");
        self.frames[anim.row_frames_time().0][i as usize]
    }
    fn select(&mut self, anim: BlobAnim, index: u32) {
        self.manager
            .set_frame(anim.name(), index, false)
            .expect("validated blob clip");
    }
}

#[derive(Clone, Copy)]
struct Cloud {
    x: f32,
    y: f32,
    scale: f32,
    speed: f32,
    alpha: f32,
}

#[derive(Clone, Copy)]
struct BurstCoin {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    max_life: f32,
    phase: f32,
}

#[derive(Clone, Copy)]
struct ExtraSprite {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    scale: f32,
    phase: f32,
    tint: Color,
    is_blob: bool,
}

pub struct SpritesScene {
    ground: horizon::components2d::SpriteBatchMesh,
    hud: horizon::components2d::HudTextLayer,
    blob_img: Image,
    flash_img: Image,
    burst_age: f32,
    props_img: Image,
    props: PropRects,
    rng: Rng,
    elapsed: f32,
    // Hero slime
    hero_x: f32,
    hero_y: f32,
    hero_dir: f32,
    hero_scale: Vec2,
    hero_anim: BlobAnim,
    hero: Blob,
    hop_elapsed: f32,
    hop_start_x: f32,
    wait_left: f32,
    // Showcase big slime
    big_anim: BlobAnim,
    big: Blob,
    specimens: Vec<Blob>,
    big_trick: usize,
    big_trick_age: f32,
    big_scale: Vec2,
    big_tint: Color,
    big_rot: f32,
    big_flip_x: bool,
    big_shake_off: Vec2,
    next_trick_in: f32,
    // Scene props
    clouds: Vec<Cloud>,
    burst: Vec<BurstCoin>,
    extras: Vec<ExtraSprite>,
    requested_sprites: Option<usize>,
}

impl SpritesScene {
    pub fn new(seed: u64, requested_sprites: Option<usize>) -> Result<Self, String> {
        let sheet = GridSpriteSheet::from_image(
            decode_grid_image("blob.png", BLOB_PNG.to_vec()).map_err(|e| e.to_string())?,
            Vec2::splat(CELL),
        );
        let mut hero = Blob::new(&sheet, seed)?;
        hero.manager.animate_frames = false;
        let big = Blob::new(&sheet, seed ^ 1)?;
        let specimens = (2..8)
            .map(|i| Blob::new(&sheet, seed ^ i))
            .collect::<Result<Vec<_>, _>>()?;
        let blob_img = Image::from_rgba(
            sheet.width(),
            sheet.height(),
            sheet.image.pixels,
            Filter::Nearest,
        )
        .map_err(|e| e.to_string())?;
        let props_img = Image::decode(PROPS_PNG, Filter::Nearest).map_err(|e| e.to_string())?;
        let props = PropRects::from_hor(&props_img)?;
        let mut rng = Rng::new(seed ^ 0x517A_7E01);

        let clouds = (0..4)
            .map(|i| Cloud {
                x: -620.0 + i as f32 * 430.0,
                y: 210.0 + (i % 2) as f32 * 140.,
                scale: 4.0 + (i % 2) as f32,
                speed: 18.0 + i as f32 * 9.0,
                alpha: 1.,
            })
            .collect();

        // Base C# foreground sprites: 4 clouds + 6 coins + 6 specimens + 2 markers + 2 blobs = 20
        let base_sprites = 20usize;
        let extra_count = requested_sprites
            .unwrap_or(base_sprites)
            .saturating_sub(base_sprites);
        let extras = (0..extra_count)
            .map(|i| {
                let speed = rng.range_f32(45.0, 130.0);
                let angle = rng.range_f32(0.0, std::f32::consts::TAU);
                ExtraSprite {
                    x: rng.range_f32(-720.0, 720.0),
                    y: rng.range_f32(-220.0, 360.0),
                    vx: angle.cos() * speed,
                    vy: angle.sin() * speed * 0.5,
                    scale: rng.range_f32(2.2, 4.2),
                    phase: rng.range_f32(0.0, 4.0),
                    tint: Color::rgba(
                        rng.range_f32(0.65, 1.0),
                        rng.range_f32(0.65, 1.0),
                        rng.range_f32(0.65, 1.0),
                        0.92,
                    ),
                    is_blob: i % 2 == 0,
                }
            })
            .collect();

        // Author the unchanging floor once. The engine can reuse the mesh across frames.
        use horizon::components2d::{
            HudTextLayer, SpriteBatchMesh, SpriteFrame, SpriteMeshItem, SpriteTexture,
        };
        let tile = CELL * FLOOR_SCALE;
        let cols = (DESIGN_W / tile).ceil() as usize;
        let mut ground = SpriteBatchMesh::with_capacity(cols * 3);
        let texture = SpriteTexture::new(props_img.clone());
        let items = ground.begin_items();
        for col in 0..cols {
            let x = -DESIGN_W * 0.5 + tile * 0.5 + col as f32 * tile;
            for row in 0..3 {
                let source = if row == 0 { props.grass } else { props.dirt };
                let size = source.size() * FLOOR_SCALE;
                let mut item = SpriteMeshItem::new(
                    SpriteFrame::new(texture.clone(), source),
                    Rect::from_min_size(-size * 0.5, size),
                );
                item.transform =
                    glam::Affine2::from_translation(vec2(x, FLOOR_TOP_Y - row as f32 * tile))
                        * glam::Affine2::from_scale(vec2(1., -1.));
                items.push(item);
            }
        }
        Ok(Self {
            ground,
            hud: HudTextLayer::inter().expect("Inter HUD"),
            flash_img: super::examples2d::flash_mask(&blob_img),
            burst_age: f32::INFINITY,
            blob_img,
            props_img,
            props,
            rng,
            elapsed: 0.0,
            hero_x: -HOP_LIMIT,
            hero_y: GROUND,
            hero_dir: 1.0,
            hero_scale: Vec2::splat(HERO_SCALE),
            hero_anim: BlobAnim::Hop,
            hero,
            hop_elapsed: 0.0,
            hop_start_x: -HOP_LIMIT,
            wait_left: 0.,
            big_anim: BlobAnim::Idle,
            big,
            specimens,
            big_trick: 0,
            big_trick_age: 0.0,
            big_scale: Vec2::splat(BIG_SCALE),
            big_tint: Color::WHITE,
            big_rot: 0.0,
            big_flip_x: false,
            big_shake_off: Vec2::ZERO,
            next_trick_in: TRICK_EVERY * 0.6,
            clouds,
            burst: Vec::new(),
            extras,
            requested_sprites,
        })
    }

    pub fn update(&mut self, input: &InputState, dt: f32) {
        self.elapsed += dt;
        self.big.manager.update(dt);
        for b in &mut self.specimens {
            b.manager.update(dt);
        }
        let hit =
            |key, pad| input.pressed(key) || input.gamepads.connected().any(|g| g.was_pressed(pad));
        if hit(Key::F, Pad::Y) {
            self.big_flip_x = !self.big_flip_x;
            self.big_trick = 6;
            self.big_trick_age = 0.;
            self.next_trick_in = TRICK_EVERY;
        }
        if hit(Key::N, Pad::X) {
            self.big_anim = self.big_anim.next();
            self.big.select(self.big_anim, 0);
            self.big_trick = 7;
            self.big_trick_age = 0.;
            self.next_trick_in = TRICK_EVERY;
        }
        self.burst_age += dt;
        if hit(Key::Space, Pad::A) {
            self.next_trick_in = TRICK_EVERY;
            self.burst_age = 0.;
            for _ in 0..BURST_COUNT {
                self.burst.push(BurstCoin {
                    x: self.hero_x,
                    y: self.hero_y,
                    vx: self.rng.range_f32(-220.0, 220.0),
                    vy: self.rng.range_f32(180.0, 420.0),
                    life: 1.4,
                    max_life: 1.4,
                    phase: self.rng.range_f32(0.0, 1.0),
                });
            }
        }

        // Clouds
        for cloud in &mut self.clouds {
            cloud.x += cloud.speed * dt;
            if cloud.x > 920.0 {
                cloud.x -= 1840.;
            }
        }

        // Hero hopping loop
        self.update_hero(dt);

        // Big slime tricks every TRICK_EVERY
        self.update_big_trick(dt);
        let t = self.burst_age;
        if t < 0.6 {
            let punch = (1. - t / 0.45).max(0.) * 0.35 * (t * 32.).sin();
            self.big_scale = vec2(1. + punch, 1. - punch) * BIG_SCALE;
            self.big_shake_off =
                vec2((t * 72.).sin(), (t * 95.).cos()) * 18. * (1. - t / 0.5).max(0.);
            self.big_tint = Color::WHITE.lerp(Color::rgb(0.6, 0.8, 1.), 1. - (t / 0.3 - 1.).abs());
            self.big_rot = -10_f32.to_radians() * (1. - ((t.min(0.48) / 0.12) % 2. - 1.).abs());
        }

        // Coin bursts
        for c in &mut self.burst {
            c.vy -= 900.0 * dt;
            c.x += c.vx * dt;
            c.y += c.vy * dt;
            if c.y < GROUND - 20.0 {
                c.y = GROUND - 20.0;
                c.vy = -c.vy * 0.45;
            }
            c.life -= dt;
        }
        self.burst.retain(|c| c.life > 0.0);

        // Optional `--sprite-count` extras
        for e in &mut self.extras {
            e.x += e.vx * dt;
            e.y += e.vy * dt;
            if e.x < -760.0 || e.x > 760.0 {
                e.vx = -e.vx;
                e.x = e.x.clamp(-760.0, 760.0);
            }
            if e.y < GROUND + 20.0 || e.y > 410.0 {
                e.vy = -e.vy;
                e.y = e.y.clamp(GROUND + 20.0, 410.0);
            }
        }
    }

    fn update_hero(&mut self, dt: f32) {
        self.hero.manager.update(dt);
        if self.wait_left > 0. {
            self.wait_left -= dt;
            if self.wait_left > 0. {
                return;
            }
            self.hero_dir = -self.hero_dir;
            self.hero.manager.animate_frames = false;
            self.hero_anim = BlobAnim::Hop;
        }
        self.hop_elapsed += dt;
        while self.hop_elapsed >= HOP_TIME {
            self.hop_elapsed -= HOP_TIME;
            self.hop_start_x += self.hero_dir * HOP_DISTANCE;
            if (self.hop_start_x + self.hero_dir * HOP_DISTANCE).abs() > HOP_LIMIT {
                self.wait_left = REST_TIME;
                self.hop_elapsed = 0.;
                self.hero.manager.animate_frames = true;
                self.hero_anim = BlobAnim::Idle;
                self.hero_x = self.hop_start_x;
                self.hero_y = GROUND;
                return;
            }
        }
        let t = self.hop_elapsed / HOP_TIME;
        let air = ((t - 1. / 6.) * 1.5).clamp(0., 1.);
        self.hero.select(BlobAnim::Hop, (t * 6.).min(5.) as u32);
        self.hero_x = self.hop_start_x + self.hero_dir * HOP_DISTANCE * air;
        self.hero_y = GROUND + 4. * HOP_HEIGHT * air * (1. - air);
    }

    fn update_big_trick(&mut self, dt: f32) {
        self.next_trick_in -= dt;
        if self.next_trick_in <= 0.0 {
            self.next_trick_in = TRICK_EVERY;
            self.big_trick = (self.big_trick + 1) % 8;
            self.big_trick_age = 0.0;
            if self.big_trick == 6 {
                self.big_flip_x = !self.big_flip_x;
            } else if self.big_trick == 7 {
                self.big_anim = self.big_anim.next();
                self.big.select(self.big_anim, 0);
            }
        }
        self.big_trick_age += dt;
        let t = self.big_trick_age;

        self.big_scale = Vec2::splat(BIG_SCALE);
        self.big_tint = Color::WHITE;
        self.big_rot = 0.0;
        self.big_shake_off = Vec2::ZERO;

        match self.big_trick {
            // Punch (0..0.4s)
            0 if t < 0.4 => {
                let p = t / 0.4;
                let s = 1.0 + 0.45 * (1.0 - ease_out_quad(p)) * (p * 14.0).sin();
                self.big_scale = Vec2::new(BIG_SCALE * s, BIG_SCALE * (2.0 - s));
            }
            // Shake (0..0.35s)
            2 if t < 0.35 => {
                let damp = 1.0 - t / 0.35;
                self.big_shake_off = Vec2::new(
                    (t * 72.0).sin() * 14.0 * damp,
                    (t * 95.0).cos() * 10.0 * damp,
                );
            }
            // PopIn (0..0.35s)
            3 if t < 0.35 => {
                let k = ease_out_back(t / 0.35);
                self.big_scale = Vec2::splat(BIG_SCALE * k.max(0.05));
            }
            // TweenTint (0..1.0s)
            4 if t < 1.0 => {
                let k = 0.5 - 0.5 * (t / 1.0 * std::f32::consts::TAU).cos();
                self.big_tint = Color::WHITE.lerp(Color::rgb(0.4, 0.9, 1.0), k);
            }
            // TweenRotation (0..0.6s)
            5 if t < 0.6 => {
                self.big_rot = ease_out_cubic(t / 0.6) * std::f32::consts::TAU;
            }
            _ => {}
        }
    }

    pub fn render_world(&self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let camera = Camera2D::new(Vec2::new(DESIGN_W, DESIGN_H));
        let xf = camera.transform(ctx.viewport);

        frame.transformed(xf, |world| {
            let canvas = &mut world.canvas;
            // Background + drifting clouds
            for c in &self.clouds {
                draw_sprite(
                    canvas,
                    &self.props_img,
                    self.props.cloud,
                    Vec2::new(c.x, c.y),
                    Vec2::splat(c.scale),
                    0.0,
                    false,
                    Color::WHITE.with_alpha(c.alpha),
                );
            }

            self.ground.draw_items(
                canvas,
                0,
                self.ground.items().len(),
                glam::Affine2::IDENTITY,
            );
            // Row of 6 bobbing coins
            for i in 0..6 {
                let x = -40. + i as f32 * 100.;
                let y = 330. + 10. * (self.elapsed * 2.5 + i as f32 * 0.8).sin();
                draw_sprite(
                    canvas,
                    &self.props_img,
                    self.props.coin_frame(self.elapsed + i as f32 * 0.08),
                    Vec2::new(x, y),
                    Vec2::splat(
                        4.0 * ease_out_quad(
                            ((self.burst_age - i as f32 * 0.06) / 0.4).clamp(0., 1.),
                        ),
                    ),
                    0.0,
                    false,
                    Color::WHITE,
                );
            }

            let tint = [
                Color::rgb(1., 0.5, 0.5),
                Color::rgba(
                    1.,
                    0.9,
                    0.4,
                    0.6 + 0.4 * (self.elapsed * std::f32::consts::PI / 1.2).cos(),
                ),
                Color::rgb(0.5, 0.7, 1.),
            ];
            for (i, color) in tint.into_iter().enumerate() {
                draw_sprite(
                    canvas,
                    &self.blob_img,
                    self.specimens[i].frame(BlobAnim::Idle),
                    vec2(-660. + i as f32 * 100., ROW),
                    Vec2::splat(5.),
                    0.,
                    false,
                    color,
                );
            }
            draw_sprite(
                canvas,
                &self.blob_img,
                self.specimens[3].frame(BlobAnim::Idle),
                vec2(-300., ROW),
                Vec2::splat(6.),
                self.elapsed * std::f32::consts::TAU / 3.,
                false,
                Color::WHITE,
            );
            let amount = 0.5 - 0.5 * (self.elapsed * std::f32::consts::PI / 0.6).cos();
            let size = Vec2::splat(96.).lerp(vec2(124., 62.), amount);
            for i in 0..2 {
                let origin = vec2(-20. + i as f32 * 160., ROW - i as f32 * 48.);
                let centre = origin + vec2(0., i as f32 * size.y * 0.5);
                draw_sprite(
                    canvas,
                    &self.blob_img,
                    self.specimens[4 + i].frame(BlobAnim::Idle),
                    centre,
                    size / CELL,
                    0.,
                    false,
                    Color::WHITE,
                );
                draw_sprite(
                    canvas,
                    &self.props_img,
                    self.props.dot,
                    origin,
                    Vec2::splat(3.),
                    0.,
                    false,
                    Color::rgb(1., 0.2, 0.25),
                );
            }
            for c in &self.burst {
                draw_sprite(
                    canvas,
                    &self.props_img,
                    self.props.coin_frame(self.elapsed + c.phase),
                    Vec2::new(c.x, c.y),
                    Vec2::splat(3.5),
                    0.0,
                    false,
                    Color::WHITE.with_alpha((c.life / c.max_life).clamp(0.0, 1.0)),
                );
            }

            // Optional `--sprite-count` extras
            for e in &self.extras {
                let src = if e.is_blob {
                    self.specimens[0].frame(BlobAnim::Blink)
                } else {
                    self.props.coin_frame(self.elapsed + e.phase)
                };
                let img = if e.is_blob {
                    &self.blob_img
                } else {
                    &self.props_img
                };
                draw_sprite(
                    canvas,
                    img,
                    src,
                    Vec2::new(e.x, e.y),
                    Vec2::splat(e.scale),
                    0.0,
                    e.vx < 0.0,
                    e.tint,
                );
            }

            // Big showcase slime + Hero slime
            let feet = vec2(BIG_X, GROUND) + self.big_shake_off;
            let body = feet
                + Vec2::from_angle(self.big_rot).rotate(vec2(0., CELL * self.big_scale.y * 0.5));
            draw_sprite(
                canvas,
                &self.blob_img,
                self.big.frame(self.big_anim),
                body,
                self.big_scale,
                self.big_rot,
                self.big_flip_x,
                self.big_tint,
            );
            let overlay = if self.burst_age < 0.6 {
                Some(Color::rgba(1., 0.95, 0.6, 1. - self.burst_age / 0.6))
            } else if self.big_trick == 1 && self.big_trick_age < 0.5 {
                Some(Color::WHITE.with_alpha(1. - self.big_trick_age / 0.5))
            } else {
                None
            };
            if let Some(color) = overlay {
                draw_sprite(
                    canvas,
                    &self.flash_img,
                    self.big.frame(self.big_anim),
                    body,
                    self.big_scale,
                    self.big_rot,
                    self.big_flip_x,
                    color,
                );
            }
            draw_sprite(
                canvas,
                &self.blob_img,
                self.hero.frame(self.hero_anim),
                Vec2::new(self.hero_x, self.hero_y + CELL * self.hero_scale.y * 0.5),
                self.hero_scale,
                0.0,
                self.hero_dir < 0.0,
                Color::WHITE,
            );
        });
    }

    pub fn draw_hud(&self, canvas: &mut Canvas, _font: &Font, viewport: Rect, ui_cache: bool) {
        let trick_names = [
            "Punch", "Flash", "Shake", "PopIn", "Tint", "Spin", "Flip", "Anim",
        ];
        let trick = trick_names[self.big_trick % trick_names.len()];
        let anim_name = self.big_anim.name();
        let active = 20 + self.extras.len() + self.burst.len();
        let info = format!(
            "sprites [C# SpritesExample] | trick: {trick} | showcase: {anim_name} | sprites: {active}{} | Space: burst  F: flip  N: anim  ui-cache: {}",
            self.requested_sprites
                .map(|n| format!(" (target {n})"))
                .unwrap_or_default(),
            if ui_cache { "on" } else { "off" }
        );
        self.hud.draw(
            &info,
            vec2(16., viewport.bottom() - 16.),
            horizon::components2d::HudTextStyle::new(13., false, 0.),
            Color::WHITE.with_alpha(0.92),
            true,
        );
        self.hud.render(canvas, viewport);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sprite(
    canvas: &mut Canvas,
    image: &Image,
    src: Rect,
    center: Vec2,
    scale: Vec2,
    rotation: f32,
    flip_x: bool,
    tint: Color,
) {
    let w = src.width * scale.x;
    let h = src.height * scale.y;
    let sx = if flip_x { -1.0 } else { 1.0 };
    // Inside `+Y` up Camera2D::transform, flip texture Y locally (`scale(sx, -1)`)
    // so sprite artwork renders upright without inverted rows.
    let xf = glam::Affine2::from_translation(center)
        * glam::Affine2::from_angle(rotation)
        * glam::Affine2::from_scale(Vec2::new(sx, -1.0));
    let dst = Rect::new(-w * 0.5, -h * 0.5, w, h);
    canvas.transformed(xf, |c| c.sprite(image, src, dst, tint));
}
