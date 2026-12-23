use std::any::Any;

use glam::{Affine2, Vec2};

use crate::core::{Color, Insets, Rect};
use crate::graphics::{BlendMode, SurfaceFactors};
use crate::graphics::batch::SpriteSnapshot;
use crate::scene::{CaptureContext, Captured, Component, Context, DrawContext};

use super::animator::SpriteRendererReady;
use super::queue::Quad;
use super::texture::SpriteFrame;
use super::{Render2D, frame_info, render_settings, sort_key, submit_quad};

#[cfg(feature = "effects")]
mod tweens;

/// Tells a [`SpriteRenderer`] which picture to show. [`SpriteAnimator`](super::SpriteAnimator)
/// sends this to the renderer next to it, other components may too.
#[derive(Clone, Debug)]
pub struct SetSpriteFrame(pub SpriteFrame);

/// How big a sprite is drawn, before the entity's scale applies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum SpriteSize {
    /// The size of the frame in texels, one texel a world unit.
    #[default]
    Frame,
    /// The `size` of the entity's transform.
    Entity,
    /// A size of its own.
    Fixed(Vec2),
}

/// Draws a picture at its entity, the Rust side of `SpriteRendererComponent`.
///
/// The entity's transform places it: position, rotation and scale, with its `origin` as the
/// pivot. What the transform does not hold is on the component, `tint`, flips, sorting and a
/// visual state (`offset`, `scale`, `rotation`, flash) that effects such as the tweens animate
/// without touching the entity.
///
/// The visual state is interpolated: it is captured on fixed steps and drawn between the last
/// two by the frame's interpolation factor, unless something is tweening it or the host does
/// not run fixed steps, then the live values are drawn.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpriteRenderer {
    /// What to draw. A sprite without a frame draws nothing.
    pub frame: Option<SpriteFrame>,
    /// Multiplied into the picture, alpha included.
    pub tint: Color,
    /// Mirrors the picture left to right about the pivot.
    pub flip_x: bool,
    /// Mirrors the picture top to bottom about the pivot.
    pub flip_y: bool,
    /// Sorting layer, lower draws first. Only has an effect in sorted drawing.
    pub layer: i32,
    /// Fine order inside the layer.
    pub order: i32,
    /// Draws sprites that are lower on the screen later within a layer and order.
    pub y_sort: bool,
    pub blend: BlendMode,
    pub size: SpriteSize,
    /// Border, in texels, to stretch the picture as a nine slice.
    pub nine_slice: Option<Insets>,
    /// Repeats the picture at its own size over the size of the sprite, where it would otherwise
    /// be stretched: a floor of flagstones, a wall of bricks.
    pub tiled: bool,
    /// Shifts the picture along the entity's own axes, which turn and scale with it, without
    /// moving the entity. +Y is up in a Y up world.
    pub offset: Vec2,
    /// Scales the picture about the pivot on top of the entity's scale.
    pub scale: Vec2,
    /// Turns the picture about the pivot, in degrees, on top of the entity's rotation.
    pub rotation: f32,
    /// The colour a flash lights the sprite with, see [`flash_amount`](Self::flash_amount).
    pub flash_color: Color,
    /// How much of the sprite is flash colour, 0 none and 1 nothing else. Unlike the tint
    /// this can make a sprite brighter.
    pub flash_amount: f32,
    /// Whether the sprite blocks light, at covered texels, the way
    /// `CastsShadows` does in C#. It adds an occluder to the frame's lighting while it draws,
    /// so it needs a [`Frame`](crate::Frame) with lighting set by the scene and feature `effects`.
    pub casts_shadows: bool,
    /// How much of the sprite blocks light, from its bottom edge up: 1 is all of it. Where the
    /// screen shows a floor in perspective, a small part is the strip that stands on the floor.
    /// Straight lines on the floor are straight on the screen, so the shadow of that strip lies
    /// on the floor, while the shadow of the whole sprite would stand up like the sprite.
    pub shadow_footprint: f32,
    pub flash_lights: bool,
    /// The colour the sprite glows in, over its picture and whatever light falls on it. Black is no glow, and
    /// white shows the picture as it was drawn.
    pub emissive: Color,
    /// Packed normal and AO companion from Image::surface_map.
    pub surface_map: Option<crate::graphics::Image>,
    /// What [`Image::pbr_surface`](crate::graphics::Image::pbr_surface) packed of the sprite's
    /// normal, ORM and emissive maps. It takes the place of [`surface_map`](Self::surface_map).
    pub pbr_map: Option<crate::graphics::Image>,
    /// How rough the sprite is where light glances off it, times the green of the ORM map:
    /// 0 is a mirror and 1 is chalk, with no highlight at all.
    pub roughness: f32,
    /// How much of the sprite is bare metal, times the blue of the ORM map. Unset it is what the
    /// map says, or none without a map.
    pub metallic: Option<f32>,
    /// How far the normals of the normal map lean, 1 as they were drawn.
    pub normal_strength: f32,
    /// How much of [`emissive`](Self::emissive) the sprite gives off, where 1 is all of it, and how bright the
    /// emissive map is, 1 as it was drawn and at most 4.
    pub emissive_strength: f32,
    /// How much light the sprite stops, 1 being all of it.
    pub shadow_opacity: f32,
    /// Height of the occluder in world units, 0 for as tall as the wall height of the lighting.
    pub shadow_height: f32,
    pub visible: bool,
    /// Whether the visual state is interpolated between fixed steps.
    pub interpolate: bool,
    previous: SpriteSnapshot,
    current: SpriteSnapshot,
    fixed_driven: bool,
    #[cfg(feature = "effects")]
    #[serde(skip)]
    tweens: Option<Box<tweens::Tweens>>,
}

impl Default for SpriteRenderer {
    fn default() -> Self {
        Self {
            frame: None,
            tint: Color::WHITE,
            flip_x: false,
            flip_y: false,
            layer: 0,
            order: 0,
            y_sort: false,
            blend: BlendMode::Alpha,
            size: SpriteSize::Frame,
            nine_slice: None,
            tiled: false,
            offset: Vec2::ZERO,
            scale: Vec2::ONE,
            rotation: 0.0,
            flash_color: Color::WHITE,
            flash_amount: 0.0,
            casts_shadows: false,
            shadow_footprint: 1.0,
            flash_lights: false,
            emissive: Color::BLACK,
            surface_map: None,
            pbr_map: None,
            roughness: 1.,
            metallic: None,
            normal_strength: 1.,
            emissive_strength: 1.,
            shadow_opacity: 1.0,
            shadow_height: 0.0,
            visible: true,
            interpolate: true,
            previous: SpriteSnapshot::default(),
            current: SpriteSnapshot::default(),
            fixed_driven: false,
            #[cfg(feature = "effects")]
            tweens: None,
        }
    }
}

impl SpriteRenderer {
    pub fn new(frame: SpriteFrame) -> Self {
        Self {
            frame: Some(frame),
            ..Self::default()
        }
    }

    /// A renderer with no picture yet, for an animator to fill in.
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    pub fn flipped(mut self, x: bool, y: bool) -> Self {
        self.flip_x = x;
        self.flip_y = y;
        self
    }

    pub fn layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub fn y_sorted(mut self) -> Self {
        self.y_sort = true;
        self
    }

    /// Makes the sprite block light, see [`casts_shadows`](Self::casts_shadows).
    pub fn casting_shadows(mut self, opacity: f32, height: f32) -> Self {
        self.casts_shadows = true;
        self.shadow_opacity = opacity;
        self.shadow_height = height;
        self
    }

    pub fn blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub fn sized(mut self, size: SpriteSize) -> Self {
        self.size = size;
        self
    }

    pub fn nine_sliced(mut self, border: Insets) -> Self {
        self.nine_slice = Some(border);
        self
    }

    pub fn set_frame(&mut self, frame: SpriteFrame) {
        self.frame = Some(frame);
    }

    /// Forgets the previous visual state, so the next draw shows the current one with no
    /// blending from where the sprite was. Use it after teleporting or restyling a sprite.
    pub fn snap(&mut self) {
        self.current = self.visual();
        self.previous = SpriteSnapshot {
            discontinuity: true,
            ..self.current
        };
    }

    /// The picture with everything the surface says about itself that is drawn with the sprite.
    pub fn material_map(&self) -> Option<&crate::graphics::Image> {
        self.pbr_map.as_ref().or(self.surface_map.as_ref())
    }

    /// The numbers that scale the maps of the sprite, or stand for them where there is none.
    pub fn surface_factors(&self) -> SurfaceFactors {
        let mapped = self.pbr_map.as_ref().is_some_and(|map| map.orm_map().is_some());
        SurfaceFactors {
            roughness: self.roughness,
            metallic: self.metallic.unwrap_or(if mapped { 1. } else { 0. }),
            normal: self.normal_strength,
            emissive: self.emissive_strength,
        }
    }

    fn visual(&self) -> SpriteSnapshot {
        SpriteSnapshot {
            position: self.offset,
            scale: self.scale,
            rotation: self.rotation.to_radians(),
            color: self.tint,
            discontinuity: false,
        }
    }

    fn capture_visual(&mut self) {
        self.previous = self.current;
        self.current = self.visual();
    }

    #[cfg(feature = "effects")]
    fn tweening(&self) -> bool {
        self.tweens
            .as_ref()
            .is_some_and(|tweens| tweens.is_active())
    }

    #[cfg(not(feature = "effects"))]
    fn tweening(&self) -> bool {
        false
    }
}

impl Component for SpriteRenderer {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.snap();
        // An animator that came up before this renderer sent its picture to nobody.
        ctx.commands.send(ctx.entity, SpriteRendererReady);
    }

    fn update(&mut self, _ctx: &mut Context<'_>, _dt: f32) {
        #[cfg(feature = "effects")]
        self.tick_tweens(_dt);
    }

    fn fixed_update(&mut self, _ctx: &mut Context<'_>, _dt: f32) {
        self.fixed_driven = true;
        self.capture_visual();
    }

    fn message(&mut self, _ctx: &mut Context<'_>, message: &dyn Any) {
        if let Some(SetSpriteFrame(frame)) = message.downcast_ref::<SetSpriteFrame>() {
            self.frame = Some(frame.clone());
        }
    }

    fn removed(
        &mut self,
        _owner: crate::scene::EntityId,
        _resources: &mut crate::scene::Resources,
    ) {
        #[cfg(feature = "effects")]
        {
            self.tweens = None;
        }
    }

    fn draw(&self, ctx: &mut DrawContext<'_>) {
        self.paint(ctx, render_settings(ctx));
    }

    /// Keeps the sprite as it is drawn now: its picture, look and visual state, and the layout
    /// of the world. The frame draws it with the pose it held, at its own interpolation.
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        if self.frame.is_none() || !self.visible {
            return None;
        }
        let render = ctx.resources.get::<Render2D>().copied().unwrap_or_default();
        let frozen = self.frozen();
        Some(Captured::new(move |ctx| frozen.paint(ctx, render)))
    }
}

impl SpriteRenderer {
    /// A copy of everything drawing reads, with what only updating reads left out. Tweens are
    /// not copied: whether they were running decides here whether the visual state interpolates.
    fn frozen(&self) -> Self {
        Self {
            frame: self.frame.clone(),
            tint: self.tint,
            flip_x: self.flip_x,
            flip_y: self.flip_y,
            layer: self.layer,
            order: self.order,
            y_sort: self.y_sort,
            blend: self.blend,
            size: self.size,
            nine_slice: self.nine_slice,
            tiled: self.tiled,
            offset: self.offset,
            scale: self.scale,
            rotation: self.rotation,
            flash_color: self.flash_color,
            flash_amount: self.flash_amount,
            casts_shadows: self.casts_shadows,
            shadow_footprint: self.shadow_footprint,
            flash_lights: self.flash_lights,
            emissive: self.emissive,
            surface_map: self.surface_map.clone(),
            pbr_map: self.pbr_map.clone(),
            roughness: self.roughness,
            metallic: self.metallic,
            normal_strength: self.normal_strength,
            emissive_strength: self.emissive_strength,
            shadow_opacity: self.shadow_opacity,
            shadow_height: self.shadow_height,
            visible: self.visible,
            interpolate: self.interpolate && !self.tweening(),
            previous: self.previous,
            current: self.current,
            fixed_driven: self.fixed_driven,
            #[cfg(feature = "effects")]
            tweens: None,
        }
    }

    fn paint(&self, ctx: &mut DrawContext<'_>, render: Render2D) {
        let Some(frame) = &self.frame else {
            return;
        };
        if !self.visible {
            return;
        }
        let info = frame_info(&*ctx.frame);
        let visual = if self.interpolate && self.fixed_driven && !self.tweening() {
            self.previous.lerp(self.current, info.alpha)
        } else {
            self.visual()
        };
        let tint = visual.color;
        let flash = self.flash_amount.clamp(0.0, 1.0);
        if tint.a <= 0.0 {
            return;
        }

        let transform = ctx.transform;
        let frame_size = frame.frame_size;
        let draw_size = match self.size {
            SpriteSize::Frame => frame_size,
            SpriteSize::Entity if transform.size == Vec2::ONE && frame_size != Vec2::ONE => {
                frame_size
            }
            SpriteSize::Entity => transform.size,
            SpriteSize::Fixed(size) => size,
        };
        if !(draw_size.x.is_finite() && draw_size.y.is_finite())
            || draw_size.x == 0.0
            || draw_size.y == 0.0
        {
            return;
        }
        // The frame is stretched to the draw size, and the kept pixels with it.
        let stretch = Vec2::new(
            if frame_size.x > 0.0 {
                draw_size.x / frame_size.x
            } else {
                1.0
            },
            if frame_size.y > 0.0 {
                draw_size.y / frame_size.y
            } else {
                1.0
            },
        );
        let pivot = transform.origin.factor() * draw_size;
        let source_size = frame.source.size().abs();
        let source = Rect::from_min_size(frame.source.min().min(frame.source.max()), source_size);
        let destination =
            Rect::from_min_size(frame.offset * stretch - pivot, source_size * stretch);

        // The picture is drawn in a space of its own where Y points down and (0, 0) is the
        // pivot. Rotation and the visual offset are given in the entity's axes, so they come before
        // the flip that turns a Y up world into it.
        let mut matrix = transform.affine()
            * Affine2::from_translation(visual.position)
            * Affine2::from_angle(visual.rotation)
            * Affine2::from_scale(visual.scale);
        if render.y_up {
            matrix *= Affine2::from_scale(Vec2::new(1.0, -1.0));
        }
        matrix *= Affine2::from_scale(Vec2::new(
            if self.flip_x { -1.0 } else { 1.0 },
            if self.flip_y { -1.0 } else { 1.0 },
        ));

        #[cfg(feature = "effects")]
        {
            if self.casts_shadows {
                self.add_occluder(ctx, frame, source, destination, matrix, tint.a);
            }
        }
        let key = sort_key(self.layer, self.order, self.y_sort, &transform, render);
        let base = if flash > 0.0 {
            // The sprite keeps its alpha and loses colour to the flash.
            Color::rgba(
                tint.r * (1.0 - flash),
                tint.g * (1.0 - flash),
                tint.b * (1.0 - flash),
                tint.a,
            )
        } else {
            tint
        };
        // White is the picture without light and takes one layer. Any other colour is added over what is left of
        // the lit picture.
        let given = self.emissive;
        let strength = self.emissive_strength.max(0.0);
        let peak = (given.r.max(given.g).max(given.b) * strength).min(1.0);
        let white = given.r == given.g && given.g == given.b;
        let emission = if white { peak } else { 0.0 };
        let coloured = (!white && peak > 0.0).then(|| {
            let share = |amount: f32, tint: f32| (amount * strength).min(1.0) * tint;
            Color::rgba(share(given.r, base.r), share(given.g, base.g), share(given.b, base.b), base.a)
        });
        let base = match coloured {
            Some(_) => Color::rgba(base.r * (1.0 - peak), base.g * (1.0 - peak), base.b * (1.0 - peak), base.a),
            None => base,
        };
        let tiled = self.tiled && source_size.cmpgt(Vec2::ZERO).all();
        let (destination, tile) = if tiled {
            let size = draw_size.abs();
            (Rect::from_min_size(-transform.origin.factor() * size, size), Some(source_size))
        } else {
            (destination, None)
        };
        submit_quad(
            ctx,
            key,
            Quad {
                texture: frame.texture.clone(),
                source,
                destination,
                tint: base,
                caster: self.casts_shadows,
                surface: self.material_map().cloned(),
                factors: self.surface_factors(),
                emission,
                matrix,
                blend: self.blend,
                nine_slice: self.nine_slice,
                tile,
            },
        );
        // What the sprite lost is made up by adding the flash colour in the sprite's shape.
        let flashed = (flash > 0.0).then(|| {
            let part = |colour: f32| colour * flash;
            let glow = Color::rgba(
                part(self.flash_color.r),
                part(self.flash_color.g),
                part(self.flash_color.b),
                tint.a,
            );
            (glow, if self.flash_lights { flash } else { emission })
        });
        for (glow, emission) in coloured.map(|glow| (glow, 1.0)).into_iter().chain(flashed) {
            submit_quad(
                ctx,
                key,
                Quad {
                    texture: frame.texture.clone(),
                    source,
                    destination,
                    tint: glow,
                    caster: self.casts_shadows,
                    surface: self.material_map().cloned(),
                    // The glow is in the first layer already.
                    factors: SurfaceFactors {
                        emissive: 0.,
                        ..self.surface_factors()
                    },
                    emission,
                    matrix,
                    blend: BlendMode::Additive,
                    nine_slice: self.nine_slice,
                    tile,
                },
            );
        }
    }
}

#[cfg(feature = "effects")]
impl SpriteRenderer {
    fn add_occluder(
        &self,
        ctx: &mut DrawContext<'_>,
        sprite: &SpriteFrame,
        source: Rect,
        destination: Rect,
        matrix: Affine2,
        alpha: f32,
    ) {
        if let Some(frame) = ctx.frame.downcast_mut::<crate::Frame>()
            && let Some((lighting, _)) = &mut frame.lighting
        {
            let part = self.shadow_footprint.clamp(0.0, 1.0);
            let strip = |r: Rect| {
                let height = r.height * part;
                let y = if self.flip_y { r.y } else { r.bottom() - height };
                Rect::new(r.x, y, r.width, height)
            };
            let (source, destination) = (strip(source), strip(destination));
            sprite.texture.shadows(
                lighting,
                source,
                destination,
                matrix,
                self.shadow_opacity * alpha,
                self.shadow_height,
            );
        }
    }
}


#[cfg(feature = "assets")]
pub(super) fn register_snapshot_codec(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.component("horizon.sprite-2d/1", |value: &SpriteRenderer| {
        #[cfg(feature = "effects")]
        if value.tweens.is_some() {
            return Err("sprite owns external tween handles".into());
        }
        encode_snapshot_state(value)
    }, decode_snapshot_state::<SpriteRenderer>)?;
    Ok(())
}
