//! What the `.scene.hor` of the example means: the component types it names, as factories of a [`Registry`], and
//! the few components of the example that nothing in the engine has a name for.
//!
//! The engine's own components are used as they are (`SpriteRenderer`, `SpriteAnimator`,
//! `CharacterControllerComponent2D`, `PhysicsStep2D`). A factory only reads the authored properties and adds
//! one, it holds no game logic.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use horizon::assets2d::{Registry, SceneAssets};
use horizon::components2d::{
    AnimationClip, SpriteAnimator, SpriteFrame, SpriteRenderer, SpriteTexture,
};
use horizon::core::Rect;
use horizon::glam::{Vec2, Vec3};
use horizon::graphics::Filter;
use horizon::hidl::Value;
use horizon::lighting::Light2D;
use horizon::physics2d::{
    CharacterControllerComponent2D, ContactEvent, ContactPhase, PhysicsStep2D, PhysicsWorld2D,
};
use horizon::scene::{Component, Context, EntityId, World};

/// What the scene says the rules of the dungeon are, found by the game when the scene is spawned.
#[derive(Clone, Debug)]
pub struct DungeonRules {
    /// How many art pixels a screen pixel is.
    pub pixel: f32,
    pub max_health: i32,
    pub mercy: f32,
    pub slime_sight: f32,
    pub slime_hop: f32,
    pub slime_rest: f32,
    pub spark_speed: f32,
    pub spark_life: f32,
    pub spark_every: f32,
    pub blast: f32,
    pub blast_push: f32,
    pub kindle: f32,
    pub burst: f32,
}

impl Component for DungeonRules {}

/// A light that is an entity: it is where the entity is, so a lantern is the child of whoever carries it. The
/// game gathers them into the frame's `Lighting2D`, the engine has no component for it.
#[derive(Clone, Debug)]
pub struct GameLight {
    pub light: Light2D,
}

impl Component for GameLight {}

/// What the physics told the game about this frame, filled by components that hear contacts and read by the game.
#[derive(Default)]
pub struct Happenings {
    /// Where slimes were that a blob stood in reach of.
    pub bites: Vec<Vec2>,
}

/// A slime. Its body is in the physics world, and a contact the physics reports for it comes here, as
/// `ContactEvent` messages the world sends to the entity of every body that touched something. The blob carries
/// a trigger (the reach of a bite), so what the slime hears is that trigger being entered and stayed in.
pub struct Slime;

impl Component for Slime {
    fn message(&mut self, ctx: &mut Context<'_>, message: &dyn Any) {
        let Some(event) = message.downcast_ref::<ContactEvent>() else {
            return;
        };
        if event.contact.is_trigger
            && event.phase != ContactPhase::Exit
            && let Some(happened) = ctx.resources.get_mut::<Happenings>()
        {
            happened.bites.push(ctx.transform.position);
        }
    }
}

/// The sheet textures the scene's pictures are cut from, one texture per file so what is drawn from one is batched.
pub struct Textures {
    scope: SceneAssets,
    loaded: RefCell<HashMap<String, SpriteTexture>>,
}

impl Textures {
    pub fn new(scope: SceneAssets) -> Rc<Self> {
        Rc::new(Self {
            scope,
            loaded: RefCell::new(HashMap::new()),
        })
    }

    /// The texture of a file, made pixel sharp. Files are read through the scene's assets, so they are let go of with it.
    pub fn get(&self, path: &str) -> Result<SpriteTexture, String> {
        if let Some(found) = self.loaded.borrow().get(path) {
            return Ok(found.clone());
        }
        let image = self
            .scope
            .image(path, Filter::Nearest)
            .map_err(|error| format!("{path}: {error}"))?;
        let texture = SpriteTexture::new(image);
        self.loaded
            .borrow_mut()
            .insert(path.to_owned(), texture.clone());
        Ok(texture)
    }
}

/// The frames of one animation of a sheet of square cells: a row of them starting at a column.
pub fn cells(
    texture: &SpriteTexture,
    cell: Vec2,
    column: u32,
    row: u32,
    frames: u32,
) -> Vec<SpriteFrame> {
    (0..frames)
        .map(|i| {
            let at = Vec2::new((column + i) as f32, row as f32) * cell;
            SpriteFrame::new(texture.clone(), Rect::new(at.x, at.y, cell.x, cell.y))
        })
        .collect()
}

fn find<'a>(props: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn number(props: &[(String, Value)], key: &str, default: f32) -> f32 {
    find(props, key)
        .and_then(Value::as_f64)
        .map_or(default, |n| n as f32)
}

fn flag(props: &[(String, Value)], key: &str, default: bool) -> bool {
    find(props, key).and_then(Value::as_bool).unwrap_or(default)
}

fn pair(props: &[(String, Value)], key: &str, default: Vec2) -> Vec2 {
    match find(props, key) {
        Some(Value::Vector(v)) if v.len() >= 2 => Vec2::new(v[0], v[1]),
        _ => default,
    }
}

fn triple(props: &[(String, Value)], key: &str, default: Vec3) -> Vec3 {
    match find(props, key) {
        Some(Value::Vector(v)) if v.len() >= 3 => Vec3::new(v[0], v[1], v[2]),
        _ => default,
    }
}

fn required<'a>(props: &'a [(String, Value)], key: &str) -> Result<&'a str, String> {
    find(props, key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{key}` is needed"))
}

/// Qualified scene references resolve exactly. Register the authored names
/// so the dungeon's custom factories handle their own properties.
pub fn registry(textures: &Rc<Textures>) -> Registry {
    let mut registry = Registry::new();

    registry.entity("Horizon.Engine.SceneNode2D", |_, _, _| Ok(()));

    registry.component("Gameplay2D.DungeonRules", |world, id, props| {
        world.add(
            id,
            DungeonRules {
                pixel: number(props, "Pixel", 3.0).max(0.1),
                max_health: number(props, "MaxHealth", 5.0).round() as i32,
                mercy: number(props, "Mercy", 1.1),
                slime_sight: number(props, "SlimeSight", 105.0),
                slime_hop: number(props, "SlimeHop", 92.0),
                slime_rest: number(props, "SlimeRest", 0.85),
                spark_speed: number(props, "SparkSpeed", 215.0),
                spark_life: number(props, "SparkLife", 1.3),
                spark_every: number(props, "SparkEvery", 0.26),
                blast: number(props, "Blast", 46.0),
                blast_push: number(props, "BlastPush", 150.0),
                kindle: number(props, "Kindle", 24.0),
                burst: number(props, "Burst", 20.0),
            },
        );
        Ok(())
    });

    registry.component("Horizon.Physics.PhysicsWorld", |world, id, props| {
        let physics = world.resources.get_or_default::<PhysicsWorld2D>();
        physics
            .world
            .set_gravity(pair(props, "Gravity", Vec2::new(0.0, -980.0)));
        physics
            .world
            .set_bodies_push(flag(props, "BodiesPush", false));
        let hz = number(props, "StepHz", 120.0).max(1.0);
        world.add(id, PhysicsStep2D::new(1.0 / hz));
        Ok(())
    });

    registry.component(
        "Horizon.Physics.CharacterController2D",
        |world, id, props| {
            let size = pair(props, "Size", Vec2::new(10.0, 8.0));
            let mut controller =
                CharacterControllerComponent2D::new(size, flag(props, "TopDown", false));
            controller.max_speed = number(props, "MaxSpeed", controller.max_speed);
            controller.acceleration = number(props, "Acceleration", controller.acceleration);
            controller.deceleration = number(props, "Deceleration", controller.deceleration);
            world.add(id, controller);
            Ok(())
        },
    );

    let for_sprites = Rc::clone(textures);
    registry.component(
        "Horizon.Rendering.Spriting.SpriteRenderer",
        move |world, id, props| {
            let texture = for_sprites.get(required(props, "Image")?)?;
            let cell = pair(props, "Cell", texture.size());
            let first = SpriteFrame::new(texture, Rect::new(0.0, 0.0, cell.x, cell.y));
            let mut sprite =
                SpriteRenderer::new(first).layer(number(props, "Layer", 0.0).round() as i32);
            sprite.offset = pair(props, "Offset", Vec2::ZERO);
            world.add(id, sprite);
            Ok(())
        },
    );

    let for_clips = Rc::clone(textures);
    registry.component(
        "Horizon.Rendering.Spriting.SpriteAnimator",
        move |world, id, props| {
            let texture = for_clips.get(required(props, "Image")?)?;
            let cell = pair(props, "Cell", texture.size());
            let mut animator = SpriteAnimator::new();
            for clip in find(props, "Clips")
                .and_then(Value::as_array)
                .unwrap_or_default()
            {
                let Some(clip) = clip.as_object() else {
                    continue;
                };
                let frames = cells(
                    &texture,
                    cell,
                    number(clip, "column", 0.0) as u32,
                    number(clip, "row", 0.0) as u32,
                    number(clip, "frames", 1.0).max(1.0) as u32,
                );
                animator.add_clip(
                    AnimationClip::new(required(clip, "name")?, frames).frame_time(number(
                        clip,
                        "frame_time",
                        0.15,
                    )),
                );
            }
            world.add(id, animator);
            Ok(())
        },
    );

    registry.component("Horizon.Rendering.Lighting.Light2D", |world, id, props| {
        let defaults = Light2D::default();
        let light = Light2D {
            color: triple(props, "Color", defaults.color),
            radius: number(props, "Radius", defaults.radius),
            intensity: number(props, "Intensity", defaults.intensity),
            size: number(props, "Size", defaults.size),
            flicker: number(props, "Flicker", defaults.flicker),
            sprite_shadow: number(props, "SpriteShadow", defaults.sprite_shadow),
            glow: number(props, "Glow", defaults.glow),
            enabled: flag(props, "Enabled", true),
            ..defaults
        };
        world.add(id, GameLight { light });
        Ok(())
    });

    registry
}

/// Puts the position of an entity where it is wanted without the world blending it from where it was.
pub fn place(world: &mut World, id: EntityId, position: Vec2) {
    if let Some(entity) = world.entity_mut(id) {
        entity.transform_mut().position = position;
        entity.transform_mut().snap();
    }
}
