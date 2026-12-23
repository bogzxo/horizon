//! The engine's own 2D types in a [`Registry`], under the C# full names so `.scene.hor` files
//! written for the C# engine load unchanged.
//!
//! | `type` | Rust | properties |
//! |---|---|---|
//! | `Horizon.Engine.SpawnPoint2D` | [`SpawnPoint2D`] | `Slot`, `Facing`, `Active` |
//! | `Horizon.Rendering.Spriting.Components.SpriteRendererComponent` | [`SpriteRenderer`] | `AssetPath`, `SpriteName`, `Smooth`, `Tint`, `SortingLayer`, `OrderInLayer`, `YSort`, `FlipX`, `FlipY`, `BlendMode`, `NineSliceBorder`, `Tiled`, `CastsShadows`, `ShadowFootprint`, `FlashLights`, `NormalPath` (also `NormalMap`), `OrmPath` (also `MaskPath`, `RoughnessPath`), `EmissivePath`, `Roughness`, `Metallic`, `NormalStrength`, `Emissive`, `EmissiveStrength` |
//! | `Horizon.Rendering.RenderPipeline2D` (also `LightingSettings2D`) | [`PipelineSettings2D`](crate::components2d::PipelineSettings2D) (feature `effects`) | `Preset`, `LightingMode`, `Ambient`, `AmbientIntensity`, `Shadows`, `ShadowSoftness`, `GiRays`, `GiBounces`, `GiIntensity`, `GiScale`, `Bloom`, `BloomIntensity`, `BloomThreshold`, `Tonemap`, `Exposure` |
//! | `Horizon.Rendering.Spriting.Components.SpriteAnimatorComponent` | [`SpriteAnimator`] | `Speed`, `Playing` |
//! | `Horizon.Rendering.Text.Text2DComponent` | [`Text2D`] | `Text`, `FontPath`, `Scale`, `Size`, `Color`, `Alignment`, `SortingLayer`, `OrderInLayer`, `Offset` |
//! | `Horizon.Rendering.NaniteMesh3D` and every other 3D component (feature `nanite`) | [`components3d`](crate::components3d) | the names of its fields |
//! | `Horizon.Physics.PhysicsBodyComponent2D` | `RigidBody2D` (feature `gameplay`) | `SimulationType`, `Mass`, `Restitution`, `LinearDrag`, `GravityScale`, `MaxFallSpeed`, `StopsFlush`, `Friction`, `ContinuousCollision`, `PassesOneWay`, `CollisionGroup`, `CollisionLayer`, `CollisionMask` |
//!
//! Entity types: `Horizon.Engine.SceneNode2D` (also `Empty`, `Entity`), `Sprite`
//! (`Horizon.Rendering.Spriting.Sprite`, also `Sprite2D`), `AnimatedSprite2D`, `Text2D`
//! (`Text`), `PhysicsBody2D` (`RigidBody2D`).

use glam::Vec2;
use horizon_core::Insets;
use horizon_graphics::{BlendMode, TextAlign};
use horizon_hidl::Value;
use horizon_scene::Component;

use super::layers::LayerUse;
use super::props::{self, PropertyKind};
use super::registry::{ComponentType, Props, Registry, SpawnContext, filter_for};
use super::spawn_point::SpawnPoint2D;
use crate::components2d::{SpriteAnimator, SpriteFrame, SpriteRenderer, SpriteSize, Text2D};

pub const CAMERA_CONTROLLER: &str = "Horizon.Engine.Camera2DController";
pub const AUDIO_SOURCE: &str = "Horizon.Audio.AudioSource2D";
pub const AUDIO_LISTENER: &str = "Horizon.Audio.AudioListener2D";
pub const TILE_MAP: &str = "Horizon.Rendering.Tiling.TileMap";
pub const SPAWN_POINT: &str = "Horizon.Engine.SpawnPoint2D";
/// How the scene is rendered, see [`PipelineSettings2D`](crate::components2d::PipelineSettings2D).
pub const RENDER_PIPELINE: &str = "Horizon.Rendering.RenderPipeline2D";
pub const SPRITE_RENDERER: &str = "Horizon.Rendering.Spriting.Components.SpriteRendererComponent";
pub const SPRITE_ANIMATOR: &str = "Horizon.Rendering.Spriting.Components.SpriteAnimatorComponent";
pub const TEXT_2D: &str = "Horizon.Rendering.Text.Text2DComponent";
pub const PARTICLE_EMITTER: &str = "Horizon.Rendering.Particles.ParticleEmitter";
pub const PARTICLE_RENDERER: &str = "Horizon.Rendering.Particles.ParticleRenderer2D";
pub const PHYSICS_BODY: &str = "Horizon.Physics.PhysicsBodyComponent2D";
/// What a document's entity is when its Rust entity is just a name, transform and components.
pub const SCENE_NODE: &str = "Horizon.Engine.SceneNode2D";

/// The size, in the text's own units, one unit of C# `Text2DComponent.Scale` stands for.
const TEXT_BASE_SIZE: f32 = 16.0;

/// Where a sprite's picture came from, kept beside its renderer so a scene can be written back
/// with the same `AssetPath` and `SpriteName`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpriteSource {
    pub asset_path: String,
    pub sprite_name: String,
    pub smooth: bool,
    /// The tangent space normal map of the picture, green up. Empty for none, as the two below.
    pub normal_path: String,
    /// Ambient occlusion in red, roughness in green and metalness in blue.
    pub orm_path: String,
    /// The light the picture gives off.
    pub emissive_path: String,
}

impl SpriteSource {
    /// Whether the picture has any map for the lighting.
    pub fn has_maps(&self) -> bool {
        !(self.normal_path.is_empty() && self.orm_path.is_empty() && self.emissive_path.is_empty())
    }

    /// Every text of it by the property that has it.
    fn texts(&self) -> [(&'static str, &str); 5] {
        [
            ("AssetPath", &self.asset_path),
            ("SpriteName", &self.sprite_name),
            ("NormalPath", &self.normal_path),
            ("OrmPath", &self.orm_path),
            ("EmissivePath", &self.emissive_path),
        ]
    }
}

/// The map properties of a sprite, each with every name a file may give it.
const SPRITE_MAPS: [(&str, &[&str]); 3] = [
    ("NormalPath", &["NormalPath", "NormalMap", "NormalMapPath"]),
    (
        "OrmPath",
        &["OrmPath", "OrmMap", "MaskPath", "MaskMap", "RoughnessPath", "RoughnessMap"],
    ),
    ("EmissivePath", &["EmissivePath", "EmissiveMap", "EmissiveMapPath"]),
];

impl Component for SpriteSource {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// Where a text's font came from, kept beside its [`Text2D`] so a scene can be written back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontSource {
    pub font_path: String,
}

impl Component for FontSource {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

const BLEND_MODES: &[&str] = &["Alpha", "Additive", "Multiply", "Premultiplied", "Replace"];
const ALIGNMENTS: &[&str] = &["Left", "Center", "Right"];
#[cfg(feature = "gameplay")]
const SIMULATION_TYPES: &[&str] = &["Static", "Dynamic", "Kinematic"];

fn blend_index(mode: BlendMode) -> usize {
    match mode {
        BlendMode::Alpha => 0,
        BlendMode::Additive => 1,
        BlendMode::Replace => 4,
        BlendMode::Multiply => 2,
        BlendMode::Premultiplied => 3,
        BlendMode::SubpixelErase | BlendMode::SubpixelInk => 0,
    }
}

fn blend_from(index: usize) -> BlendMode {
    match index {
        1 => BlendMode::Additive,
        4 => BlendMode::Replace,
        2 => BlendMode::Multiply,
        3 => BlendMode::Premultiplied,
        _ => BlendMode::Alpha,
    }
}

fn align_index(align: TextAlign) -> usize {
    match align {
        TextAlign::Start => 0,
        TextAlign::Center => 1,
        TextAlign::End => 2,
    }
}

fn align_from(index: usize) -> TextAlign {
    match index {
        1 => TextAlign::Center,
        2 => TextAlign::End,
        _ => TextAlign::Start,
    }
}

/// Registers every built-in type in `registry`.
pub fn register(registry: &mut Registry) {
    super::authoring::register(registry);
    #[cfg(feature = "nanite")]
    crate::components3d::register(registry);
    registry
        .component_alias("Sprite2D", SPRITE_RENDERER)
        .component_alias("Animator2D", SPRITE_ANIMATOR)
        .component_alias("Text2D", TEXT_2D)
        .component_alias("Camera2D", CAMERA_CONTROLLER)
        .component_alias("Tilemap2D", TILE_MAP)
        .component_alias("RigidBody2D", PHYSICS_BODY)
        .component_alias("ParticleEmitter2D", PARTICLE_EMITTER);
    registry
        .register(spawn_point())
        .register(sprite_renderer())
        .register(sprite_animator())
        .register(text_2d())
        .register(camera_controller())
        .register(tile_map())
        .entity_preset("Horizon.Engine.Camera2D", &[CAMERA_CONTROLLER], None, &[])
        .entity_preset("Camera", &[CAMERA_CONTROLLER], None, &[])
        .entity_preset(TILE_MAP, &[TILE_MAP], None, &[]);
    #[cfg(feature = "audio")]
    registry
        .register(audio_source())
        .register(
            ComponentType::new(AUDIO_LISTENER, || {
                horizon_audio::SceneAudioListener2D::new(Vec2::ZERO)
            })
            .category("Audio"),
        )
        .entity_preset(AUDIO_SOURCE, &[AUDIO_SOURCE], None, &[])
        .entity_preset("Audio", &[AUDIO_SOURCE], None, &[])
        .entity_preset(AUDIO_LISTENER, &[AUDIO_LISTENER], None, &[]);
    #[cfg(feature = "gameplay")]
    registry
        .register(physics_body())
        .register(particle_emitter(PARTICLE_EMITTER))
        .register(particle_emitter(PARTICLE_RENDERER))
        .entity_preset(PARTICLE_EMITTER, &[PARTICLE_EMITTER], None, &[])
        .entity_preset(PARTICLE_RENDERER, &[PARTICLE_RENDERER], None, &[]);

    let sprite = [SPRITE_RENDERER];
    let sprite_size = Some(Vec2::new(64.0, 64.0));
    registry
        .entity_preset(SCENE_NODE, &[], None, &[])
        .entity_preset("Empty", &[], None, &[])
        .entity_preset("Entity", &[], None, &[])
        .entity_preset(
            "Horizon.Rendering.Spriting.Sprite",
            &sprite,
            sprite_size,
            &[],
        )
        .entity_preset("Sprite2D", &sprite, sprite_size, &[])
        .entity_preset(
            "AnimatedSprite2D",
            &[SPRITE_RENDERER, SPRITE_ANIMATOR],
            sprite_size,
            &[],
        )
        .entity_preset(
            "Text2D",
            &[TEXT_2D],
            None,
            &[("Text", Value::String("Text".to_owned()))],
        )
        .entity_preset(
            "Text",
            &[TEXT_2D],
            None,
            &[("Text", Value::String("Text".to_owned()))],
        );
    #[cfg(feature = "gameplay")]
    registry
        .entity_preset(
            "PhysicsBody2D",
            &[PHYSICS_BODY],
            Some(Vec2::new(48.0, 48.0)),
            &[("BoxSize", props::vec2_value(Vec2::splat(48.0)))],
        )
        .entity_preset(
            "RigidBody2D",
            &[PHYSICS_BODY],
            Some(Vec2::new(48.0, 48.0)),
            &[("BoxSize", props::vec2_value(Vec2::splat(48.0)))],
        );
}

fn spawn_point() -> ComponentType<SpawnPoint2D> {
    ComponentType::new(SPAWN_POINT, SpawnPoint2D::default)
        .category("Gameplay 2D")
        .int("Slot", |s| s.slot, |s, v| s.slot = v)
        .int("Facing", |s| s.facing(), |s, v| s.set_facing(v))
        .bool("Active", |s| s.active, |s, v| s.active = v)
}

fn sprite_renderer() -> ComponentType<SpriteRenderer> {
    let mut sprite = ComponentType::new(SPRITE_RENDERER, || {
        let mut renderer = SpriteRenderer::default();
        // C# sprites are drawn at the size of their entity's transform.
        renderer.size = SpriteSize::Entity;
        renderer
    });
    for (name, spellings) in SPRITE_MAPS {
        for alias in &spellings[1..] {
            sprite = sprite.alias(alias, name);
        }
    }
    sprite
    .category("Rendering 2D")
    .color("Tint", |s| s.tint, |s, v| s.tint = v)
    .int("SortingLayer", |s| s.layer, |s, v| s.layer = v)
    .layered("SortingLayer", LayerUse::Number)
    .int("OrderInLayer", |s| s.order, |s, v| s.order = v)
    .bool("YSort", |s| s.y_sort, |s, v| s.y_sort = v)
    .bool(
        "CastsShadows",
        |s| s.casts_shadows,
        |s, v| s.casts_shadows = v,
    )
    .float("ShadowFootprint", |s| s.shadow_footprint, |s, v| s.shadow_footprint = v)
    .bool("FlashLights", |s| s.flash_lights, |s, v| s.flash_lights = v)
    .float("Emissive", |s| s.emissive, |s, v| s.emissive = v)
    .float("EmissiveStrength", |s| s.emissive_strength, |s, v| s.emissive_strength = v)
    .float("Roughness", |s| s.roughness, |s, v| s.roughness = v)
    .float(
        "Metallic",
        |s| s.surface_factors().metallic,
        |s, v| s.metallic = Some(v),
    )
    .float("NormalStrength", |s| s.normal_strength, |s, v| s.normal_strength = v)
    .bool("FlipX", |s| s.flip_x, |s, v| s.flip_x = v)
    .bool("FlipY", |s| s.flip_y, |s, v| s.flip_y = v)
    .bool("Tiled", |s| s.tiled, |s, v| s.tiled = v)
    .bool("Visible", |s| s.visible, |s, v| s.visible = v)
    .choice(
        "BlendMode",
        BLEND_MODES,
        |s| blend_index(s.blend),
        |s, v| s.blend = blend_from(v),
    )
    .vec4(
        "NineSliceBorder",
        |s| {
            s.nine_slice
                .map_or([0.0; 4], |i| [i.left, i.top, i.right, i.bottom])
        },
        |s, [l, t, r, b]| {
            s.nine_slice =
                (l != 0.0 || t != 0.0 || r != 0.0 || b != 0.0).then(|| Insets::new(l, t, r, b));
        },
    )
    .accepts("AssetPath", PropertyKind::Text)
    .accepts("SpriteName", PropertyKind::Text)
    .accepts("Smooth", PropertyKind::Bool)
    .accepts("NormalPath", PropertyKind::Text)
    .accepts("OrmPath", PropertyKind::Text)
    .accepts("EmissivePath", PropertyKind::Text)
    .finish(load_sprite)
    .attach_loading(|world, id, ctx, authored| {
        let written = |names: &[&str]| {
            names
                .iter()
                .find_map(|name| props::find(authored, name))
                .and_then(|value| props::read_text(value).ok())
                .map(|text| text.trim().to_owned())
        };
        let asset_path = written(&["AssetPath"]);
        let sprite_name = written(&["SpriteName"]);
        let smooth = props::find(authored, "Smooth").and_then(|v| props::read_bool(v).ok());
        let maps = SPRITE_MAPS.map(|(_, names)| written(names));
        let named = asset_path.is_some() || sprite_name.is_some() || smooth.is_some();
        if !named && maps.iter().all(Option::is_none) {
            return Ok(());
        }
        let shown = world.get::<SpriteSource>(id).cloned();
        if shown.is_none() {
            let nothing = |text: &Option<String>| text.as_ref().is_none_or(String::is_empty);
            if nothing(&asset_path) && maps.iter().all(nothing) {
                return Ok(());
            }
            world.add(id, SpriteSource::default());
        }
        let Some(source) = world.get_mut::<SpriteSource>(id) else {
            return Ok(());
        };
        let place = |field: &mut String, text: Option<String>| {
            if let Some(text) = text {
                *field = text;
            }
        };
        place(&mut source.asset_path, asset_path);
        place(&mut source.sprite_name, sprite_name);
        source.smooth = smooth.unwrap_or(source.smooth);
        let [normal, orm, emissive] = maps;
        place(&mut source.normal_path, normal);
        place(&mut source.orm_path, orm);
        place(&mut source.emissive_path, emissive);
        let has_maps = source.has_maps();
        // A sprite that was there already shows the picture it is given now.
        let source = source.clone();
        if shown.is_some_and(|was| {
            (&was.asset_path, &was.sprite_name, was.smooth)
                != (&source.asset_path, &source.sprite_name, source.smooth)
        }) && let Some(renderer) = world.get_mut::<SpriteRenderer>(id)
        {
            load_frame(renderer, ctx, &source)?;
        }
        if !has_maps {
            if let Some(renderer) = world.get_mut::<SpriteRenderer>(id) {
                renderer.pbr_map = None;
            }
            return Ok(());
        }
        load_sprite_maps(world, id, ctx.require_assets("NormalPath")?)
    })
    .extra(|world, id, _, out| {
        let Some(source) = world.get::<SpriteSource>(id) else {
            return;
        };
        for (name, text) in source.texts() {
            if name == "AssetPath" || !text.is_empty() {
                out.push((name.to_owned(), Value::String(text.to_owned())));
            }
        }
        if source.smooth {
            out.push(("Smooth".to_owned(), Value::Bool(true)));
        }
    })
    // An empty path says the same as none, which is how a script sees one there is not.
    .extra_same(|world, id, _, last| {
        let Some(source) = world.get::<SpriteSource>(id) else {
            return last
                .iter()
                .all(|(_, v)| matches!(v, Value::String(s) if s.is_empty()));
        };
        let texts = source.texts();
        last.iter().all(|(name, value)| match value {
            Value::String(text) => texts.contains(&(name.as_str(), text.as_str())),
            Value::Bool(true) => name == "Smooth" && source.smooth,
            _ => false,
        }) && texts
            .iter()
            .all(|(name, text)| {
                text.is_empty() && *name != "AssetPath" || last.iter().any(|(k, _)| k == name)
            })
            && (!source.smooth || last.iter().any(|(k, _)| k == "Smooth"))
    })
}

/// Packs the maps the sprite of `id` names beside its picture, for the lighting to read.
pub(crate) fn load_sprite_maps(
    world: &mut horizon_scene::World,
    id: horizon_scene::EntityId,
    assets: &super::SceneAssets,
) -> Result<(), String> {
    let (Some(source), Some(renderer)) =
        (world.get::<SpriteSource>(id), world.get::<SpriteRenderer>(id))
    else {
        return Ok(());
    };
    let packed = match &renderer.frame {
        Some(frame) => assets.pbr_surface(
            &source.asset_path,
            &source.sprite_name,
            frame.texture.image(),
            [&source.normal_path, &source.orm_path, &source.emissive_path],
        ),
        None => Ok(None),
    };
    let (map, result) = match packed {
        Ok(map) => (map, Ok(())),
        Err(error) => (None, Err(error.to_string())),
    };
    if let Some(renderer) = world.get_mut::<SpriteRenderer>(id) {
        renderer.pbr_map = map;
    }
    result
}

fn text_of<'a>(authored: &'a Props, key: &str) -> &'a str {
    props::find(authored, key)
        .and_then(|v| props::read_text(v).ok())
        .map_or("", str::trim)
}

fn sprite_source(authored: &Props) -> SpriteSource {
    SpriteSource {
        asset_path: text_of(authored, "AssetPath").to_owned(),
        sprite_name: text_of(authored, "SpriteName").to_owned(),
        smooth: props::find(authored, "Smooth")
            .and_then(|v| props::read_bool(v).ok())
            .unwrap_or(false),
        ..SpriteSource::default()
    }
}

/// Turns `AssetPath` (and `SpriteName`) into the renderer's frame, loading through the scene's
/// assets: a `.hor` sheet or `.aseprite` file gives the first frame of the named sprite (the
/// sheet's first sprite when none is named), anything else is an image shown whole.
fn load_sprite(
    renderer: &mut SpriteRenderer,
    ctx: &mut SpawnContext<'_>,
    authored: &Props,
) -> Result<(), String> {
    if props::find(authored, "SortingLayer").is_none() {
        renderer.layer = ctx.entity_layer();
    }
    load_frame(renderer, ctx, &sprite_source(authored))
}

/// Shows the picture `source` names, none leaves the one there is.
fn load_frame(
    renderer: &mut SpriteRenderer,
    ctx: &mut SpawnContext<'_>,
    source: &SpriteSource,
) -> Result<(), String> {
    if source.asset_path.is_empty() {
        return Ok(());
    }
    let path = source.asset_path.as_str();
    let filter = filter_for(source.smooth);
    let assets = ctx.require_assets("AssetPath")?;
    let lower = path.to_ascii_lowercase();
    let frame = if [".hor", ".aseprite", ".ase"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        let sheet = assets
            .sprite_sheet(path, filter)
            .map_err(|e| e.to_string())?;
        let name = if source.sprite_name.is_empty() {
            sheet
                .names()
                .next()
                .map(str::to_owned)
                .ok_or_else(|| format!("'{path}' has no sprites"))?
        } else {
            source.sprite_name.clone()
        };
        let view = sheet
            .sprite(&name, None)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("'{path}' has no sprite '{name}'"))?;
        let key = format!(
            "{}|{:?}|{filter:?}",
            view.definition.image_path, view.definition.layer
        );
        let texture = ctx.texture(&key, &view.image);
        SpriteFrame::new(texture, view.frame_rect(0))
    } else {
        let image = assets.image(path, filter).map_err(|e| e.to_string())?;
        SpriteFrame::whole(ctx.texture(&format!("{path}|None|{filter:?}"), &image))
    };
    renderer.frame = Some(frame);
    Ok(())
}

fn sprite_animator() -> ComponentType<SpriteAnimator> {
    ComponentType::new(SPRITE_ANIMATOR, SpriteAnimator::new)
        .category("Rendering 2D")
        .float("Speed", |a| a.speed, |a, v| a.speed = v)
        .bool("Playing", |a| a.playing, |a, v| a.playing = v)
}

fn text_2d() -> ComponentType<Text2D> {
    ComponentType::new(TEXT_2D, || {
        let mut text = Text2D::new("");
        text.options.align = TextAlign::Center;
        text
    })
    .category("Rendering 2D")
    .text("Text", |t| t.text.clone(), |t, v| v.clone_into(&mut t.text))
    .float(
        "Scale",
        |t| t.size / TEXT_BASE_SIZE,
        |t, v| t.size = v * TEXT_BASE_SIZE,
    )
    .float("Size", |t| t.size, |t, v| t.size = v)
    .color("Color", |t| t.color, |t, v| t.color = v)
    .choice(
        "Alignment",
        ALIGNMENTS,
        |t| align_index(t.options.align),
        |t, v| t.options.align = align_from(v),
    )
    .int("SortingLayer", |t| t.layer, |t, v| t.layer = v)
    .layered("SortingLayer", LayerUse::Number)
    .int("OrderInLayer", |t| t.order, |t, v| t.order = v)
    .vec2("Offset", |t| t.offset, |t, v| t.offset = v)
    .accepts("FontPath", PropertyKind::Text)
    .finish(|text, ctx, authored| {
        if props::find(authored, "SortingLayer").is_none() {
            text.layer = ctx.entity_layer();
        }
        let path = text_of(authored, "FontPath");
        if !path.is_empty() {
            text.font = ctx
                .require_assets("FontPath")?
                .font(path)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .attach(|world, id, authored| {
        if props::find(authored, "FontPath").is_none() {
            return;
        }
        let path = text_of(authored, "FontPath");
        if let Some(existing) = world.get_mut::<FontSource>(id) {
            existing.font_path = path.to_owned();
        } else if !path.is_empty() {
            world.add(
                id,
                FontSource {
                    font_path: path.to_owned(),
                },
            );
        }
    })
    .extra(|world, id, _, out| {
        if let Some(source) = world.get::<FontSource>(id) {
            out.push((
                "FontPath".to_owned(),
                Value::String(source.font_path.clone()),
            ));
        }
    })
}

#[cfg(feature = "gameplay")]
fn physics_body() -> ComponentType<horizon_physics2d::RigidBody2D> {
    use horizon_physics2d::{BodyKind, RigidBody2D};
    ComponentType::new(PHYSICS_BODY, || RigidBody2D::new(BodyKind::Dynamic))
        .category("Physics 2D")
        .choice(
            "SimulationType",
            SIMULATION_TYPES,
            |b| match b.kind {
                BodyKind::Static => 0,
                BodyKind::Dynamic => 1,
                BodyKind::Kinematic => 2,
            },
            |b, v| {
                b.kind = match v {
                    0 => BodyKind::Static,
                    2 => BodyKind::Kinematic,
                    _ => BodyKind::Dynamic,
                };
                b.sync_transform_to_body = b.kind != BodyKind::Dynamic;
                b.sync_body_to_transform = b.kind != BodyKind::Static;
            },
        )
        .vec2("BoxSize", |b| b.box_size, |b, v| b.box_size = v)
        .vec2("Offset", |b| b.offset, |b, v| b.offset = v)
        .accepts("Fixtures", PropertyKind::Array)
        .finish(|b, _, properties| super::physics_fixtures::apply(b, properties))
        .extra(|world, _, body, out| super::physics_fixtures::capture(world, body, out))
        .float("Mass", |b| b.mass, |b, v| b.mass = v)
        .float("Restitution", |b| b.restitution, |b, v| b.restitution = v)
        .float("LinearDrag", |b| b.linear_drag, |b, v| b.linear_drag = v)
        .float(
            "GravityScale",
            |b| b.gravity_scale,
            |b, v| b.gravity_scale = v,
        )
        .float(
            "MaxFallSpeed",
            |b| b.max_fall_speed,
            |b, v| b.max_fall_speed = v,
        )
        .bool("StopsFlush", |b| b.stops_flush, |b, v| b.stops_flush = v)
        .float("Friction", |b| b.friction, |b, v| b.friction = v)
        .bool(
            "ContinuousCollision",
            |b| b.continuous_collision,
            |b, v| b.continuous_collision = v,
        )
        .bool(
            "PassesOneWay",
            |b| b.passes_one_way,
            |b, v| b.passes_one_way = v,
        )
        .int(
            "CollisionGroup",
            |b| b.filter.group,
            |b, v| b.filter.group = v,
        )
        .uint(
            "CollisionLayer",
            |b| b.filter.layer,
            |b, v| b.filter.layer = v,
        )
        .uint("CollisionMask", |b| b.filter.mask, |b, v| b.filter.mask = v)
        .layered("CollisionLayer", LayerUse::Bits)
        .layered("CollisionMask", LayerUse::Bits)
}

fn camera_controller() -> ComponentType<horizon_camera::Camera2DControllerComponent> {
    use horizon_camera::{Camera2D, Camera2DControllerComponent};
    ComponentType::new(CAMERA_CONTROLLER, || {
        Camera2DControllerComponent::new(Camera2D::new(Vec2::new(1280., 720.)))
    })
    .category("Camera")
    .bool("Active", |s| s.active, |s, v| s.active = v)
    .vec2(
        "Position",
        |s| s.camera.position,
        |s, v| s.camera.position = v,
    )
    .vec2(
        "ViewSize",
        |s| s.camera.view_size,
        |s, v| s.camera.view_size = v,
    )
    .vec2(
        "Viewport",
        |s| s.camera.view_size,
        |s, v| s.camera.view_size = v,
    )
    .vec4(
        "WorldBounds",
        |s| {
            let r = s.controller.world_bounds.unwrap_or_default();
            [r.x, r.y, r.width, r.height]
        },
        |s, [x, y, w, h]| {
            s.controller.world_bounds =
                (w > 0. && h > 0.).then(|| horizon_core::Rect::new(x, y, w, h))
        },
    )
    .float(
        "PixelSnap",
        |s| s.camera.pixel_snap,
        |s, v| s.camera.pixel_snap = v,
    )
    .vec2(
        "PixelSnapAnchor",
        |s| s.camera.pixel_snap_anchor,
        |s, v| s.camera.pixel_snap_anchor = v,
    )
    .float("Zoom", |s| s.camera.zoom, |s, v| s.camera.zoom = v)
    .float(
        "Rotation",
        |s| s.camera.rotation,
        |s, v| s.camera.rotation = v,
    )
    .vec2(
        "Offset",
        |s| s.controller.offset,
        |s, v| s.controller.offset = v,
    )
    .float(
        "Damping",
        |s| s.controller.damping,
        |s, v| s.controller.damping = v,
    )
    .vec2(
        "Deadzone",
        |s| s.controller.deadzone,
        |s, v| s.controller.deadzone = v,
    )
    .vec2(
        "Lookahead",
        |s| s.controller.lookahead,
        |s, v| s.controller.lookahead = v,
    )
    .float(
        "ShakeFrequency",
        |s| s.controller.shake_frequency,
        |s, v| s.controller.shake_frequency = v,
    )
    .attach(|world, id, props| {
        if props::find(props, "Position").is_none()
            && let Some(transform) = world.transform(id)
            && let Some(camera) = world.get_mut::<Camera2DControllerComponent>(id)
        {
            camera.camera.position = transform.position;
        }
    })
}

#[cfg(feature = "audio")]
fn audio_source() -> ComponentType<horizon_audio::SceneAudioSource2D> {
    use horizon_audio::{AudioBus, AudioRolloffMode, SceneAudioSource2D, Sound};
    ComponentType::new(AUDIO_SOURCE, || {
        SceneAudioSource2D::new(Default::default(), None)
    })
    .category("Audio")
    .text(
        "SoundPath",
        |s| s.sound_path.clone(),
        |s, v| {
            s.sound_path = v.to_owned();
            s.source.clip = None;
        },
    )
    .choice(
        "Bus",
        &["Music", "Effects", "Interface"],
        |s| s.source.bus as usize,
        |s, v| s.source.bus = [AudioBus::Music, AudioBus::Effects, AudioBus::Interface][v],
    )
    .float("Volume", |s| s.source.volume, |s, v| s.source.volume = v)
    .float("Pitch", |s| s.source.pitch, |s, v| s.source.pitch = v)
    .bool("Loop", |s| s.source.looping, |s, v| s.source.looping = v)
    .bool(
        "Spatialize",
        |s| s.source.spatialize,
        |s, v| s.source.spatialize = v,
    )
    .float(
        "MinDistance",
        |s| s.source.min_distance,
        |s, v| s.source.min_distance = v,
    )
    .float(
        "MaxDistance",
        |s| s.source.max_distance,
        |s, v| s.source.max_distance = v,
    )
    .float(
        "PanSpread",
        |s| s.source.pan_spread,
        |s, v| s.source.pan_spread = v,
    )
    .choice(
        "Rolloff",
        &["Linear", "Logarithmic"],
        |s| s.source.rolloff as usize,
        |s, v| s.source.rolloff = [AudioRolloffMode::Linear, AudioRolloffMode::Logarithmic][v],
    )
    .finish(|s, ctx, _| {
        if !s.sound_path.is_empty()
            && let Some(assets) = ctx.assets()
        {
            s.source.clip = Some(
                Sound::load_from_store(assets.assets().store(), &s.sound_path)
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    })
}

fn tile_map() -> ComponentType<crate::components2d::TileMapComponent> {
    use crate::components2d::TileMapComponent;
    ComponentType::new(TILE_MAP, TileMapComponent::default)
        .category("Rendering 2D")
        .text(
            "AssetPath",
            |s| s.asset_path.clone(),
            |s, v| s.asset_path = v.into(),
        )
        .accepts("Path", PropertyKind::Text)
        .vec2("Origin", |s| s.origin, |s, v| s.origin = v)
        .float("Opacity", |s| s.opacity, |s, v| s.opacity = v)
        .bool(
            "SnapParallax",
            |s| s.snap_parallax,
            |s, v| s.snap_parallax = v,
        )
        .int("SortingLayer", |s| s.layer, |s, v| s.layer = v)
        .layered("SortingLayer", LayerUse::Number)
        .int("OrderInLayer", |s| s.order, |s, v| s.order = v)
        .int(
            "ForegroundLayer",
            |s| s.foreground_layer,
            |s, v| s.foreground_layer = v,
        )
        .bool("Collision", |s| s.collision, |s, v| s.collision = v)
        .bool("CastShadows", |s| s.cast_shadows, |s, v| s.cast_shadows = v)
        .bool(
            "SilhouetteShadows",
            |s| s.silhouette_shadows,
            |s, v| s.silhouette_shadows = v,
        )
        .bool("EmitLights", |s| s.emit_lights, |s, v| s.emit_lights = v)
        .float(
            "AnimationSpeed",
            |s| s.animation_speed,
            |s, v| s.animation_speed = v,
        )
        .accepts("GeometryOcclusion", PropertyKind::Bool)
        .accepts("GeometryOcclusionReach", PropertyKind::Float)
        .accepts("GeometryOcclusionStrength", PropertyKind::Float)
        .accepts("ParallaxOrigin", PropertyKind::Vec2)
        .finish(|s, ctx, props| {
            let path = props::find(props, "AssetPath")
                .or_else(|| props::find(props, "Path"))
                .ok_or("TileMap requires AssetPath")?;
            s.asset_path = props::read_text(path)?.to_owned();
            s.parallax_origin = props::find(props, "ParallaxOrigin")
                .map(props::read_vec2)
                .transpose()?;
            s.geometry_occlusion = props::find(props, "GeometryOcclusion")
                .map(props::read_bool)
                .transpose()?;
            s.geometry_occlusion_reach = props::find(props, "GeometryOcclusionReach")
                .map(props::read_float)
                .transpose()?;
            s.geometry_occlusion_strength = props::find(props, "GeometryOcclusionStrength")
                .map(props::read_float)
                .transpose()?;
            s.resolve(ctx.require_assets("TileMap")?)?;
            if props::find(props, "SnapParallax").is_none() {
                s.snap_parallax = s.map().unwrap().snap_parallax;
            }
            Ok(())
        })
        .extra(|_, _, s, out| {
            if let Some(v) = s.geometry_occlusion {
                out.push(("GeometryOcclusion".into(), Value::Bool(v)));
            }
            if let Some(v) = s.geometry_occlusion_reach {
                out.push(("GeometryOcclusionReach".into(), Value::Number(v as f64)));
            }
            if let Some(v) = s.geometry_occlusion_strength {
                out.push(("GeometryOcclusionStrength".into(), Value::Number(v as f64)));
            }
            if let Some(origin) = s.parallax_origin {
                out.push(("ParallaxOrigin".into(), props::vec2_value(origin)));
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets2d::{Assets2D, SceneAssets, SceneSpec};
    use horizon_scene::World;

    #[test]
    fn canonical_v2_component_names_resolve() {
        let registry = Registry::standard();
        let mut names = vec![
            "Transform2D", "Sprite2D", "Animator2D", "Text2D", "Camera2D", "Tilemap2D",
            "Collider2D", "Light2D", "AudioSource2D", "AudioListener2D", "SpawnPoint2D",
            "Hitbox2D", "Hurtbox2D", "CanvasLayer",
        ];
        names.extend(["RigidBody2D", "CharacterBody2D", "ParticleEmitter2D"]);
        for name in names {
            // Transform2D is the entity's own spatial slot, not a registry component.
            if name == "Transform2D" {
                continue;
            }
            assert!(registry.is_registered(name), "{name} does not resolve");
        }
        #[cfg(feature = "nanite")]
        for name in [
            "NaniteMesh3D", "PrototypeBlock3D", "Material3D", "DirectionalLight3D", "OmniLight3D", "SpotLight3D",
            "WorldEnvironment3D", "ReflectionProbe3D", "LightProbeVolume3D", "GrassField3D", "Camera3D", "SpringArm3D", "RigidBody3D",
            "Joint3D",
            "CharacterBody3D", "Collider3D", "AudioSource3D", "AudioListener3D",
        ] {
            assert!(registry.is_registered(name), "{name} does not resolve");
        }
    }

    #[test]
    fn registered_sprite_distinguishes_numeric_multiply_from_named_replace() {
        let spec = SceneSpec::parse(
            r#"let scene = { name: "stage", entities: [
            {name:"shade",type:"Sprite2D",properties:{BlendMode:2}},
            {name:"copy",type:"Sprite2D",properties:{BlendMode:"Replace"}}
        ] };"#,
        )
        .unwrap();
        let registry = Registry::standard();
        let mut world = World::new();
        let report = spec.apply(&mut world, &registry);
        assert!(report.is_clean(), "{report:?}");
        for (id, expected) in world
            .roots()
            .iter()
            .zip([BlendMode::Multiply, BlendMode::Replace])
        {
            assert_eq!(world.get::<SpriteRenderer>(*id).unwrap().blend, expected);
        }
    }

    #[test]
    fn sprite_blend_ordinals_preserve_csharp_and_named_replace() {
        for (index, mode) in [
            BlendMode::Alpha,
            BlendMode::Additive,
            BlendMode::Multiply,
            BlendMode::Premultiplied,
            BlendMode::Replace,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(blend_from(index), mode);
            assert_eq!(blend_index(mode), index);
        }
    }

    #[test]
    #[cfg(feature = "audio")]
    fn camera_audio_capture_roundtrip() {
        use horizon_audio::{AudioBus, SceneAudioListener2D, SceneAudioSource2D};
        use horizon_camera::Camera2DControllerComponent;
        let registry = Registry::standard();
        let mut world = World::new();
        let node = world.spawn("rig");
        let mut camera = Camera2DControllerComponent::default();
        camera.controller.lookahead = Vec2::new(2., 3.);
        camera.camera.zoom = 0.75;
        world.add(node, camera);
        let mut audio =
            SceneAudioSource2D::new(Default::default(), None).with_sound_path("bell.wav");
        audio.source.bus = AudioBus::Music;
        audio.source.looping = true;
        let source = world.add(node, audio).unwrap();
        world.set_enabled(source, false);
        world.add(node, SceneAudioListener2D::new(Vec2::ZERO));
        let capture = SceneSpec::capture(&world, &registry, "stage", "Test");
        assert_eq!(capture.skipped_components, 0);
        let parsed = SceneSpec::parse(&capture.spec.to_hidl().unwrap()).unwrap();
        let mut copy = World::new();
        let report = parsed.apply(&mut copy, &registry);
        assert!(report.is_clean(), "{report:?}");
        let id = copy.roots()[0];
        let camera = copy.get::<Camera2DControllerComponent>(id).unwrap();
        assert_eq!(camera.controller.lookahead, Vec2::new(2., 3.));
        assert_eq!(camera.camera.zoom, 0.75);
        let source = copy
            .entity(id)
            .unwrap()
            .component_ids()
            .find(|&cid| copy.component::<SceneAudioSource2D>(cid).is_some())
            .unwrap();
        assert_eq!(copy.is_enabled(source), Some(false));
        let audio = copy.get::<SceneAudioSource2D>(id).unwrap();
        assert_eq!(audio.sound_path, "bell.wav");
        assert!(audio.source.looping);
        assert_eq!(audio.source.bus, AudioBus::Music);
        assert!(copy.get::<SceneAudioListener2D>(id).is_some());
        copy.initialize_all();
        assert!(
            copy.resources
                .contains::<horizon_audio::ActiveAudioListener2D>()
        );
        assert!(copy.resources.contains::<horizon_camera::ActiveCamera2D>());
        copy.destroy(id);
        assert!(
            !copy
                .resources
                .contains::<horizon_audio::ActiveAudioListener2D>()
        );
        assert!(!copy.resources.contains::<horizon_camera::ActiveCamera2D>());
    }

    #[test]
    #[cfg(feature = "gameplay")]
    fn physics_preset_retains_fixture_and_full_mask() {
        use horizon_physics2d::RigidBody2D;
        let spec = SceneSpec::parse(
            r#"let scene = { name: "stage", entities: [{name:"box",type:"PhysicsBody2D"}] };"#,
        )
        .unwrap();
        let registry = Registry::standard();
        let mut world = World::new();
        assert!(spec.apply(&mut world, &registry).is_clean());
        let text = SceneSpec::capture(&world, &registry, "stage", "Test")
            .spec
            .to_hidl()
            .unwrap();
        let mut copy = World::new();
        let report = SceneSpec::parse(&text).unwrap().apply(&mut copy, &registry);
        assert!(report.is_clean(), "{report:?}");
        copy.initialize_all();
        let body = copy.get::<RigidBody2D>(copy.roots()[0]).unwrap();
        assert_eq!(body.filter.mask, u32::MAX);
        assert_eq!(body.colliders().len(), 1);
    }

    #[test]
    fn tilemap_scene_load_and_advance() {
        use crate::components2d::TileMapComponent;
        use horizon_content::{ContentStore, MemorySource};
        use std::sync::Arc;
        let tmx =
            br#"<map orientation="orthogonal" width="1" height="1" tilewidth="8" tileheight="8">
            <objectgroup name="floor">
                <properties><property name="Collidable" type="bool" value="true"/></properties>
                <object id="1" x="0" y="0" width="8" height="8"/>
            </objectgroup>
        </map>"#;
        let source = MemorySource::from_embedded(&[("room.tmx", tmx)]).unwrap();
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(source))));
        let scope = SceneAssets::new(&assets, "stage");
        let spec = SceneSpec::parse(r#"let scene = { name: "stage", entities: [
            {name:"room",type:"TileMap",properties:{AssetPath:"room.tmx",Origin:vec(4,8),Collision:true}}
        ] };"#).unwrap();
        let mut world = World::new();
        let registry = Registry::standard();
        let report = spec.apply_with(&mut world, &registry, Some(&scope));
        assert!(report.is_clean(), "{report:?}");
        world.fixed_update(0.25);
        let map = world
            .get::<TileMapComponent>(world.roots()[0])
            .unwrap()
            .map()
            .unwrap();
        assert_eq!(map.origin, Vec2::new(4., 8.));
        assert_eq!(map.time, 0.25);
        let capture = SceneSpec::capture(&world, &registry, "stage", "Test");
        assert_eq!(capture.skipped_components, 0);
        assert!(capture.spec.to_hidl().unwrap().contains("room.tmx"));
        #[cfg(feature = "gameplay")]
        {
            use horizon_physics2d::PhysicsWorld2D;
            let count = |world: &World| {
                world
                    .resources
                    .get::<PhysicsWorld2D>()
                    .unwrap()
                    .world
                    .bodies()
                    .count()
            };
            assert_eq!(count(&world), 1);
            world.destroy(world.roots()[0]);
            assert_eq!(count(&world), 0);
        }
    }
}

#[cfg(feature = "gameplay")]
fn particle_emitter(name: &'static str) -> ComponentType<crate::components2d::ParticleEmitter> {
    use crate::components2d::{ParticleEmitter, ParticleSpace};
    ComponentType::new(name, || ParticleEmitter::new(1024))
        .category("Particles")
        .accepts("Maximum", PropertyKind::Int)
        .accepts("Seed", PropertyKind::Text)
        .accepts("AssetPath", PropertyKind::Text)
        .accepts("Emissive", PropertyKind::Float)
        .float(
            "Rate",
            |s| s.emitter.rate,
            |s, v| s.emitter.rate = v.max(0.),
        )
        .float("Speed", |s| s.emitter.speed, |s, v| s.emitter.speed = v)
        .float("Spread", |s| s.emitter.spread, |s, v| s.emitter.spread = v)
        .vec2(
            "Direction",
            |s| s.emitter.direction,
            |s, v| s.emitter.direction = v,
        )
        .bool("Steady", |s| s.emitter.steady, |s, v| s.emitter.steady = v)
        .bool("Emitting", |s| s.emitting, |s, v| s.emitting = v)
        .bool("Visible", |s| s.visible, |s, v| s.visible = v)
        .choice(
            "Space",
            &["World", "Local"],
            |s| s.space as usize,
            |s, v| s.space = [ParticleSpace::World, ParticleSpace::Local][v],
        )
        .float(
            "MaxAge",
            |s| s.simulator().max_age(),
            |s, v| s.simulator_mut().set_max_age(v),
        )
        .float(
            "Lifetime",
            |s| s.simulator().max_age(),
            |s, v| s.simulator_mut().set_max_age(v),
        )
        .vec2(
            "Gravity",
            |s| s.simulator().gravity(),
            |s, v| s.simulator_mut().set_gravity(v),
        )
        .float(
            "ParticleSize",
            |s| s.style.particle_size,
            |s, v| s.style.particle_size = v,
        )
        .float("Stretch", |s| s.style.stretch, |s, v| s.style.stretch = v)
        .float(
            "MaxStretch",
            |s| s.style.max_stretch,
            |s, v| s.style.max_stretch = v,
        )
        .color(
            "StartColor",
            |s| s.style.start_color,
            |s, v| s.style.start_color = v,
        )
        .color(
            "EndColor",
            |s| s.style.end_color,
            |s, v| s.style.end_color = v,
        )
        .float(
            "StartEmissive",
            |s| s.start_emissive,
            |s, v| s.start_emissive = v,
        )
        .float("EndEmissive", |s| s.end_emissive, |s, v| s.end_emissive = v)
        .bool("Lights", |s| s.lights, |s, v| s.lights = v)
        .int("SortingLayer", |s| s.layer, |s, v| s.layer = v)
        .layered("SortingLayer", LayerUse::Number)
        .int("OrderInLayer", |s| s.order, |s, v| s.order = v)
        .choice(
            "BlendMode",
            BLEND_MODES,
            |s| blend_index(s.blend),
            |s, v| s.blend = blend_from(v),
        )
        .finish(|s, ctx, p| {
            let capacity = props::find(p, "Maximum")
                .map(props::read_uint)
                .transpose()?
                .unwrap_or(1024) as usize;
            if !(1..=1_048_576).contains(&capacity) {
                return Err("Maximum must be between 1 and 1048576 particles".into());
            }
            let seed = match props::find(p, "Seed") {
                Some(Value::String(text)) => {
                    text.parse::<u64>().map_err(|_| "invalid particle seed")?
                }
                Some(value) => u64::from(props::read_uint(value)?),
                None => s.seed(),
            };
            if seed != s.seed() || capacity != s.simulator().maximum() {
                s.reset_pool(capacity, seed);
            }
            if let Some(value) = props::find(p, "Emissive") {
                let amount = props::read_float(value)?;
                if props::find(p, "StartEmissive").is_none() {
                    s.start_emissive = amount;
                }
                if props::find(p, "EndEmissive").is_none() {
                    s.end_emissive = amount;
                }
            }
            if props::find(p, "SortingLayer").is_none() {
                s.layer = ctx.entity_layer();
            }
            if let Some(value) = props::find(p, "AssetPath") {
                s.texture_path = props::read_text(value)?.to_owned();
                if !s.texture_path.is_empty() {
                    s.style.texture = Some(
                        ctx.require_assets("ParticleEmitter")?
                            .image(&s.texture_path, horizon_graphics::Filter::Linear)
                            .map_err(|e| e.to_string())?,
                    );
                }
            }
            Ok(())
        })
        .extra(|_, _, s, out| {
            out.push((
                "Maximum".into(),
                Value::Number(s.simulator().maximum() as f64),
            ));
            out.push(("Seed".into(), Value::String(s.seed().to_string())));
            if !s.texture_path.is_empty() {
                out.push(("AssetPath".into(), Value::String(s.texture_path.clone())));
            }
        })
}

#[cfg(all(test, feature = "gameplay"))]
mod emitter_tests {
    use super::*;
    use crate::{
        assets2d::SceneSpec,
        components2d::{ParticleEmitter, ParticleSpace},
    };
    use horizon_scene::World;
    #[test]
    fn emitter_capture_preserves_configuration_and_excludes_live_particles() {
        let spec = SceneSpec::parse(
            r#"let scene={name:"Smoke",entities:[
            {name:"sparks",type:"ParticleRenderer2D",properties:{
                Maximum:32,Seed:"18446744073709551615",Rate:60,Speed:50,Direction:vec(1,0),
                Gravity:vec(0,-12),MaxAge:2,Space:"Local",StartColor:vec(1,0.5,0),
                EndColor:vec(0,0,1,0),Emissive:0.5,EndEmissive:0,BlendMode:"Additive",SortingLayer:7
            }}
        ]};"#,
        )
        .unwrap();
        let registry = Registry::standard();
        let mut world = World::new();
        let report = spec.apply(&mut world, &registry);
        assert!(report.is_clean(), "{report:?}");
        world.fixed_update(1. / 30.);
        assert_eq!(
            world
                .get::<ParticleEmitter>(world.roots()[0])
                .unwrap()
                .count(),
            2
        );
        let captured = SceneSpec::capture(&world, &registry, "Smoke", "Test");
        assert_eq!(captured.skipped_components, 0);
        let mut copy = World::new();
        let report = SceneSpec::parse(&captured.spec.to_hidl().unwrap())
            .unwrap()
            .apply(&mut copy, &registry);
        assert!(report.is_clean(), "{report:?}");
        let emitter = copy.get::<ParticleEmitter>(copy.roots()[0]).unwrap();
        assert_eq!(emitter.count(), 0);
        assert_eq!(emitter.seed(), u64::MAX);
        assert_eq!(emitter.simulator().maximum(), 32);
        assert_eq!(emitter.simulator().gravity(), Vec2::new(0., -12.));
        assert_eq!(
            (emitter.space, emitter.layer, emitter.blend),
            (ParticleSpace::Local, 7, BlendMode::Additive)
        );
        assert_eq!((emitter.start_emissive, emitter.end_emissive), (0.5, 0.));
    }
}
