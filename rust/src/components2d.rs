//! Scene components for 2D drawing: sprites, atlas animation, text, particles and debug shapes.
//!
//! These are ordinary [`Component`](crate::scene::Component)s. Add them to entities of a
//! [`World`] and they draw when the world does, through [`World::draw`]:
//!
//! ```ignore
//! let hero = world.spawn("hero");
//! world.add(hero, SpriteRenderer::new(frame).layer(1).y_sorted());
//! world.add(hero, SpriteAnimator::new().with_clip(run).with_clip(idle));
//! // each frame, inside the camera's transform scope:
//! components2d::draw_world(&mut world, &mut frame, frame.interpolation);
//! ```
//!
//! # How the drawing reaches the screen
//!
//! A component draws into the `frame` it is handed. That is either the engine's
//! [`Frame`](crate::Frame), whose world canvas is used, or a bare
//! [`Canvas`](crate::graphics::Canvas), which is what a test or an offscreen render passes.
//! Anything else is ignored. The canvas is painted in whatever coordinate system it has at that
//! moment, so a scene draws its world inside its camera's transform, as `Scene2D` does.
//!
//! Draw order has two modes:
//!
//! * **Tree order**, the default. Every component paints as the world visits it.
//! * **Sorted**, after [`enable_sorting`]. Components submit into a [`SpriteQueue`] that
//!   [`flush`] orders by sorting layer, order in layer, Y position and `z_offset`, and hands to
//!   [`SpriteBatch2D`](crate::graphics::batch::SpriteBatch2D) to be merged into texture runs. A
//!   host must call [`flush`] after `World::draw`, in the same canvas state, or use
//!   [`draw_world`] which does both and [`Scene::draws_world`](crate::Scene::draws_world) to tell
//!   the engine it did.
//!
//! # Coordinates
//!
//! A [`Camera2D`](crate::camera::Camera2D) world has Y pointing up, a plain `Canvas` has Y
//! pointing down. [`Render2D`] in `world.resources` says which one the world is. The default
//! is Y up, as with the camera, and the components then draw their pictures the right way up
//! and measure rotation counter clockwise.
//!
//! # Interpolation
//!
//! The world interpolates entity transforms itself. The components interpolate what the world
//! cannot see, such as tint, offset and scale of sprites, with
//! [`SpriteSnapshot`](crate::graphics::batch::SpriteSnapshot) captured on fixed steps, and
//! the positions of particles, which are carried along their velocity to the moment drawn.
//! A host that never calls `fixed_update` gets the live values.

use std::any::Any;

use crate::graphics::Canvas;
use crate::scene::{EntityId, HeldFrame, Resources, Transform2D, World};
use glam::Vec2;

mod animator;
#[cfg(feature = "assets")]
mod animator2d;
mod authoring;
pub use authoring::{CanvasLayer, CombatShape2D, Hit2DEvent, HitShape2D, Hitbox2D, Hurtbox2D};
#[cfg(feature = "effects")]
pub use authoring::SceneLight2D;
#[cfg(feature = "effects")]
pub use pipeline::{LightingMode2D, PipelinePreset2D, PipelineSettings2D};
#[cfg(feature = "gameplay")]
pub use authoring::Collider2D;
mod debug;
mod hud_text;
#[cfg(feature = "gameplay")]
mod particles;
#[cfg(feature = "effects")]
mod pipeline;
mod queue;
mod sprite;
mod sprite_mesh;
mod text;
mod texture;
#[cfg(test)]
mod held_tests;
pub use hud_text::{HudTextLayer, HudTextSnapshot, HudTextStyle};
pub use sprite_mesh::{SpriteBatchMesh, SpriteBatchMeshComponent, SpriteMeshItem};
#[cfg(feature = "assets")]
pub(crate) mod tilemap;
#[cfg(feature = "assets")]
pub use tilemap::TileMapComponent;

pub use animator::{
    AnimationClip, AnimationEvent, Condition, Playback, SpriteAnimator, SpriteRendererReady,
    Transition,
};
#[cfg(feature = "assets")]
pub use animator2d::{AnimationEnds2D, Animator2D, SheetClip, SheetClips2D};
pub use debug::{DebugDraw2D, DebugStyle};
#[cfg(feature = "gameplay")]
pub use particles::{ParticleEmitter, ParticleSpace};
pub use queue::{SortKey, SpriteQueue};
pub use sprite::{SetSpriteFrame, SpriteRenderer, SpriteSize};
pub use text::Text2D;
pub use texture::{SpriteFrame, SpriteTexture};

/// How the world the components draw into is laid out. Put one in `world.resources` to change it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Render2D {
    /// Whether world Y points up, as it does under a `Camera2D`. Pictures and text are drawn
    /// upright either way. Rotation is counter clockwise in a Y up world and clockwise in a Y
    /// down one, the same as the world's own transforms.
    pub y_up: bool,
    /// Multiplier on the resolution text is rasterized at. Raise it when the camera zooms in, a
    /// component cannot see the camera. 1 draws at the screen's density.
    pub text_density: f32,
}

impl Default for Render2D {
    fn default() -> Self {
        Self {
            y_up: true,
            text_density: 1.0,
        }
    }
}

/// What a component learns from the frame it draws into.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameInfo {
    /// Fraction between the last two fixed steps the frame shows, 1 when it shows the last.
    pub alpha: f32,
    /// Device pixels per logical pixel.
    pub scale_factor: f32,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// Seconds since the engine started, to tell frames apart.
    pub time: Option<f64>,
}

pub(crate) fn frame_info(frame: &dyn Any) -> FrameInfo {
    match frame.downcast_ref::<crate::Frame>() {
        Some(frame) => FrameInfo {
            alpha: frame.interpolation.clamp(0.0, 1.0),
            scale_factor: if frame.scale_factor > 0.0 {
                frame.scale_factor
            } else {
                1.0
            },
            dt: frame.dt.max(0.0),
            time: Some(frame.time),
        },
        None => FrameInfo {
            alpha: 1.0,
            scale_factor: 1.0,
            dt: 0.0,
            time: None,
        },
    }
}

pub(crate) fn frame_canvas(frame: &mut dyn Any) -> Option<&mut Canvas> {
    if frame.is::<crate::Frame>() {
        frame
            .downcast_mut::<crate::Frame>()
            .map(|frame| &mut frame.canvas)
    } else {
        frame.downcast_mut::<Canvas>()
    }
}

/// Queues a quad, or paints it at once when the world is not sorting.
pub(crate) fn submit_quad(
    ctx: &mut crate::scene::DrawContext<'_>,
    key: SortKey,
    quad: queue::Quad,
) {
    if let Some(queue) = ctx.resources.get::<SpriteQueue>() {
        queue.begin(frame_info(&*ctx.frame).time);
        queue.submit_quad(key, quad);
    } else if let Some(canvas) = frame_canvas(&mut *ctx.frame) {
        queue::paint_quad(canvas, &quad, quad.source, quad.destination, quad.tint);
    }
}

/// Queues painting, or runs it at once when the world is not sorting.
pub(crate) fn submit_paint(
    ctx: &mut crate::scene::DrawContext<'_>,
    key: SortKey,
    paint: impl FnOnce(&mut Canvas) + 'static,
) {
    if let Some(queue) = ctx.resources.get::<SpriteQueue>() {
        queue.begin(frame_info(&*ctx.frame).time);
        queue.submit(key, paint);
    } else if let Some(canvas) = frame_canvas(&mut *ctx.frame) {
        paint(canvas);
    }
}

pub(crate) fn render_settings(ctx: &crate::scene::DrawContext<'_>) -> Render2D {
    ctx.resources.get::<Render2D>().copied().unwrap_or_default()
}

/// The sort key a drawable gets at a transform. `y_sort` ranks it by Y within its layer, the
/// way the C# `YSort` does: what is lower on the screen draws later, so in front.
pub(crate) fn sort_key(
    layer: i32,
    order: i32,
    y_sort: bool,
    transform: &Transform2D,
    render: Render2D,
) -> SortKey {
    let y = if !y_sort {
        0.0
    } else if render.y_up {
        -transform.position.y
    } else {
        transform.position.y
    };
    SortKey::new(layer, order)
        .with_y(y)
        .with_z(transform.z_offset)
}

/// Makes the world draw in sorted order. Call once, before the first draw.
pub fn enable_sorting(world: &mut World) {
    if !world.resources.contains::<SpriteQueue>() {
        world.resources.insert(SpriteQueue::new());
    }
}

/// Lets the world collect debug shapes, see [`DebugDraw2D`]. Call once.
pub fn enable_debug_draw(world: &mut World) {
    if !world.resources.contains::<DebugDraw2D>() {
        world.resources.insert(DebugDraw2D::default());
    }
}

/// The world's debug shapes, if [`enable_debug_draw`] was called.
pub fn debug_draw(world: &World) -> Option<&DebugDraw2D> {
    world.resources.get::<DebugDraw2D>()
}

/// Paints what the components of a world queued, then the debug shapes. Returns how many
/// drawables the queue held. Without [`enable_sorting`] there is no queue and this only paints
/// debug shapes. Call it after [`World::draw`], with the canvas in the state the world was drawn in.
pub fn flush<T: Any>(world: &World, frame: &mut T) -> usize {
    let frame: &mut dyn Any = frame;
    let info = frame_info(&*frame);
    let Some(canvas) = frame_canvas(frame) else {
        return 0;
    };
    let drawn = world
        .resources
        .get::<SpriteQueue>()
        .map_or(0, |queue| queue.flush(canvas));
    if let Some(debug) = world.resources.get::<DebugDraw2D>() {
        let y_up = world.resources.get::<Render2D>().copied().unwrap_or_default().y_up;
        debug.flush(canvas, info.dt, y_up);
    }
    drawn
}

/// Draws a world with transforms interpolated by `alpha`, and flushes what it queued.
pub fn draw_world<T: Any>(world: &mut World, frame: &mut T, alpha: f32) {
    if let Some(queue) = world.resources.get::<SpriteQueue>() {
        queue.clear();
    }
    world.draw_interpolated(frame, alpha);
    flush(world, frame);
}

/// Draws a frame held with [`World::hold_frame`] into `frame`, what [`draw_world`] drew when it
/// was held, whatever the world has become since, and flushes what it queued. Returns how many
/// drawables the queue held, 0 without [`enable_sorting`].
///
/// `resources` are the host's, usually the world's: the held frame brings its components'
/// pictures, text, particles and layout, and takes the sprite queue from them. `alpha` is the
/// moment shown between the held poses and, for an engine [`Frame`](crate::Frame), is its
/// `interpolation` while this draws, so what the components interpolate themselves agrees with
/// the poses. Call it where `draw_world` was called, with the canvas in the same state, the
/// camera's. Debug shapes are not drawn, they belong to the live world.
///
/// Components that kept nothing ([`Component::capture`](crate::scene::Component::capture)
/// returns `None`) draw nothing from a held frame.
pub fn draw_held<T: Any>(held: &HeldFrame, resources: &Resources, frame: &mut T, alpha: f32) -> usize {
    let alpha = alpha.clamp(0.0, 1.0);
    if let Some(queue) = resources.get::<SpriteQueue>() {
        queue.clear();
    }
    let interpolation = (&mut *frame as &mut dyn Any)
        .downcast_mut::<crate::Frame>()
        .map(|frame| std::mem::replace(&mut frame.interpolation, alpha));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        held.draw(resources, frame, alpha);
    }));
    let frame: &mut dyn Any = frame;
    if let (Some(interpolation), Some(engine)) =
        (interpolation, frame.downcast_mut::<crate::Frame>())
    {
        engine.interpolation = interpolation;
    }
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
    let Some(canvas) = frame_canvas(frame) else {
        return 0;
    };
    resources
        .get::<SpriteQueue>()
        .map_or(0, |queue| queue.flush(canvas))
}

/// Shortcuts for putting the common components into a world.
pub trait SceneSprites {
    /// An entity at `position` drawing `frame`.
    fn spawn_sprite(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        frame: SpriteFrame,
    ) -> EntityId;

    /// An entity at `position` drawing `text` centred on it.
    fn spawn_text(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        text: impl Into<String>,
        size: f32,
    ) -> EntityId;
}

impl SceneSprites for World {
    fn spawn_sprite(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        frame: SpriteFrame,
    ) -> EntityId {
        let id = self.spawn(name);
        if let Some(entity) = self.entity_mut(id) {
            entity.transform_mut().position = position;
        }
        self.add(id, SpriteRenderer::new(frame));
        id
    }

    fn spawn_text(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        text: impl Into<String>,
        size: f32,
    ) -> EntityId {
        let id = self.spawn(name);
        if let Some(entity) = self.entity_mut(id) {
            entity.transform_mut().position = position;
        }
        self.add(id, Text2D::new(text).size(size));
        id
    }
}


#[cfg(feature = "assets")]
pub(crate) fn register_snapshot_codecs(
    codecs: &mut horizon_scene::SnapshotCodecs,
    scope: Option<crate::assets2d::SceneAssets>,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    sprite::register_snapshot_codec(codecs)?;
    animator::register_snapshot_codec(codecs)?;
    animator2d::register_snapshot_codecs(codecs)?;
    tilemap::register_snapshot_codec(codecs, scope)?;
    codecs.component("horizon.text-2d/1", encode_snapshot_state::<Text2D>,
        decode_snapshot_state::<Text2D>)?;
    #[cfg(feature = "gameplay")]
    codecs.component("horizon.particle-emitter-2d/1", encode_snapshot_state::<ParticleEmitter>,
        decode_snapshot_state::<ParticleEmitter>)?;
    Ok(())
}
