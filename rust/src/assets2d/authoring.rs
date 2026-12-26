use horizon_core::{Color, Rect};
use horizon_nature::Weather;
use horizon_scene::Component;

use crate::components2d::{CanvasLayer, CombatShape2D, HitShape2D, Hitbox2D, Hurtbox2D};

use super::layers::LayerUse;
use super::{ComponentType, Registry, props};

const SHAPES: &[&str] = &["box", "circle"];

fn shape_index(shape: HitShape2D) -> usize {
    usize::from(shape == HitShape2D::Circle)
}

fn shape_at(index: usize) -> HitShape2D {
    if index == 1 {
        HitShape2D::Circle
    } else {
        HitShape2D::Aabb
    }
}

fn shape_fields<T: Component>(
    component: ComponentType<T>,
    get: fn(&T) -> &CombatShape2D,
    set: fn(&mut T) -> &mut CombatShape2D,
) -> ComponentType<T> {
    component
        .choice(
            "Shape",
            SHAPES,
            move |c| shape_index(get(c).shape),
            move |c, v| set(c).shape = shape_at(v),
        )
        .vec4(
            "Rect",
            move |c| {
                let rect = get(c).rect();
                [rect.x, rect.y, rect.width, rect.height]
            },
            move |c, [x, y, width, height]| set(c).set_rect(Rect::new(x, y, width, height)),
        )
        .vec2(
            "Offset",
            move |c| get(c).offset,
            move |c, v| set(c).offset = v,
        )
        .vec2("Size", move |c| get(c).size, move |c, v| set(c).size = v)
        .uint("Layer", move |c| get(c).layer, move |c, v| set(c).layer = v)
        .uint("Mask", move |c| get(c).mask, move |c, v| set(c).mask = v)
        .layered("Layer", LayerUse::Bits)
        .layered("Mask", LayerUse::Bits)
        .bool(
            "Active",
            move |c| get(c).active,
            move |c, v| set(c).active = v,
        )
}

pub(super) fn register(registry: &mut Registry) {
    registry
        .component("Horizon.Engine.Transform2D", |world, id, fields| {
            let entity = world.entity(id).ok_or("missing transform owner")?;
            if entity.transform3d().is_some() {
                return Err("a 3D entity has no Transform2D".into());
            }
            let mut transform = *entity.transform();
            for (key, value) in fields {
                match key.to_ascii_lowercase().as_str() {
                    "position" => transform.position = props::read_vec2(value)?,
                    "rotation" => transform.rotation = props::read_angle(value)?,
                    "scale" => transform.scale = props::read_vec2(value)?,
                    "size" => transform.size = props::read_vec2(value)?,
                    "z_offset" => transform.z_offset = props::read_float(value)?,
                    "inherit_parent" => {
                        transform.inherit_parent = props::read_bool(value)?
                    }
                    _ => return Err(format!("unknown transform property '{key}'")),
                }
            }
            transform.snap();
            world.set_spatial(id, horizon_scene::Spatial::D2(transform));
            Ok(())
        })
        .register(shape_fields(
            ComponentType::new("Horizon.Gameplay.Hitbox2D", Hitbox2D::default)
                .category("Gameplay")
                .int("Damage", |c| c.damage, |c, v| c.damage = v)
                .vec2("Knockback", |c| c.knockback, |c, v| c.knockback = v)
                .bool("OneShot", |c| c.one_shot, |c, v| c.one_shot = v),
            |c| &c.bounds,
            |c| &mut c.bounds,
        ))
        .register(shape_fields(
            ComponentType::new("Horizon.Gameplay.Hurtbox2D", Hurtbox2D::default)
                .category("Gameplay"),
            |c| &c.bounds,
            |c| &mut c.bounds,
        ))
        .register(
            ComponentType::new("Horizon.World.Weather", Weather::default)
                .category("World")
                .float("wind", |c| c.wind, |c, v| c.wind = v)
                .angle("wind_direction", |c| c.wind_direction, |c, v| c.wind_direction = v)
                .float("gusts", |c| c.gusts, |c, v| c.gusts = v)
                .float("rain", |c| c.rain, |c, v| c.rain = v)
                .float("snow", |c| c.snow, |c, v| c.snow = v)
                .float("clouds", |c| c.clouds, |c, v| c.clouds = v)
                .float("temperature", |c| c.temperature, |c, v| c.temperature = v)
                .float("fog", |c| c.fog, |c, v| c.fog = v)
                .float("thunder", |c| c.thunder, |c, v| c.thunder = v)
                .float("dry_time", |c| c.dry_time, |c, v| c.dry_time = v)
                .float("volume", |c| c.volume, |c, v| c.volume = v),
        )
        .register(
            ComponentType::new("Horizon.UI.CanvasLayer", CanvasLayer::default)
                .category("UI")
                .text(
                    "Layout",
                    |c| &c.layout_path,
                    |c, v| c.layout_path = v.to_owned(),
                )
                .int("Order", |c| c.order, |c, v| c.order = v)
                .bool("Visible", |c| c.visible, |c, v| c.visible = v)
                .bool("Menu", |c| c.menu, |c, v| c.menu = v),
        );
    #[cfg(feature = "gameplay")]
    {
        use crate::components2d::Collider2D;
        use horizon_physics2d::CharacterControllerComponent2D;
        registry
            .register(
                ComponentType::new("Horizon.Physics.Collider2D", Collider2D::default)
                    .category("Physics")
                    .choice(
                        "Shape",
                        SHAPES,
                        |c| shape_index(c.shape),
                        |c, v| c.shape = shape_at(v),
                    )
                    .vec2("Offset", |c| c.offset, |c, v| c.offset = v)
                    .vec2("Size", |c| c.size, |c, v| c.size = v)
                    .bool("Sensor", |c| c.sensor, |c, v| c.sensor = v)
                    .bool("OneWay", |c| c.one_way, |c, v| c.one_way = v)
                    .text("Tag", |c| &c.tag, |c, v| c.tag = v.to_owned()),
            )
            .register(
                ComponentType::new("Horizon.Physics.CharacterControllerComponent2D", || {
                    CharacterControllerComponent2D::new(glam::Vec2::ONE, false)
                })
                .category("Physics")
                .vec2("Size", |c| c.size, |c, v| c.size = v)
                .bool("TopDown", |c| c.top_down, |c, v| c.top_down = v)
                .float("Mass", |c| c.mass, |c, v| c.mass = v)
                .float("MaxSpeed", |c| c.max_speed, |c, v| c.max_speed = v)
                .float(
                    "Acceleration",
                    |c| c.acceleration,
                    |c, v| c.acceleration = v,
                )
                .float(
                    "Deceleration",
                    |c| c.deceleration,
                    |c, v| c.deceleration = v,
                )
                .float("JumpSpeed", |c| c.jump_speed, |c, v| c.jump_speed = v)
                .float(
                    "GravityScale",
                    |c| c.gravity_scale,
                    |c, v| {
                        c.gravity_scale = v;
                        c.fall_gravity = v;
                        c.short_hop_gravity = v;
                    },
                ),
            )
            .component_alias(
                "CharacterBody2D",
                "Horizon.Physics.CharacterControllerComponent2D",
            );
    }
    #[cfg(feature = "effects")]
    {
        use crate::components2d::SceneLight2D;
        use horizon_lighting::LightType;
        registry.register(
            ComponentType::new("Horizon.Rendering.Lighting.Light2D", SceneLight2D::default)
                .category("Lighting")
                .choice(
                    "Type",
                    &["point", "spot", "directional"],
                    |c| c.0.light_type as usize,
                    |c, v| {
                        c.0.light_type =
                            [LightType::Point, LightType::Spot, LightType::Directional][v];
                    },
                )
                .vec2("Offset", |c| c.0.position, |c, v| c.0.position = v)
                .float("Range", |c| c.0.range, |c, v| c.0.range = v)
                .float("Intensity", |c| c.0.intensity, |c, v| c.0.intensity = v)
                .angle("Direction", |c| props::degrees_of(c.0.direction), |c, v| c.0.direction = v.to_radians())
                .angle("OuterAngle", |c| props::degrees_of(c.0.outer_angle), |c, v| c.0.outer_angle = v.to_radians())
                .float("ConeSoftness", |c| c.0.cone_softness, |c, v| c.0.cone_softness = v)
                .float("ShadowDistance", |c| c.0.shadow_distance, |c, v| c.0.shadow_distance = v)
                .float("Height", |c| c.0.height, |c, v| c.0.height = v)
                // The size of the lamp, which is what makes the edge of a shadow soft.
                .float("Softness", |c| c.0.size, |c, v| c.0.size = v)
                .float("Bounce", |c| c.0.bounce, |c, v| c.0.bounce = v)
                .float("Glow", |c| c.0.glow, |c, v| c.0.glow = v)
                .float("Flicker", |c| c.0.flicker, |c, v| c.0.flicker = v)
                .float("Falloff", |c| c.0.attenuation, |c, v| c.0.attenuation = v)
                .float("SpriteShadow", |c| c.0.sprite_shadow, |c, v| c.0.sprite_shadow = v)
                .bool("Enabled", |c| c.0.enabled, |c, v| c.0.enabled = v)
                .bool(
                    "CastShadows",
                    |c| c.0.cast_shadows,
                    |c, v| c.0.cast_shadows = v,
                )
                .color(
                    "Color",
                    |c| Color::rgba(c.0.color.x, c.0.color.y, c.0.color.z, 1.0),
                    |c, v| {
                        c.0.color = glam::Vec3::new(v.r, v.g, v.b);
                    },
                ),
        );
        registry
            .register(render_pipeline())
            .component_alias("LightingSettings2D", super::RENDER_PIPELINE)
            .component_alias("Pipeline2D", super::RENDER_PIPELINE);
    }
}

/// How the scene is rendered: the type of [`PipelineSettings2D`], which scripts have as
/// `pipeline`.
#[cfg(feature = "effects")]
fn render_pipeline() -> ComponentType<crate::components2d::PipelineSettings2D> {
    use crate::components2d::{LightingMode2D, PipelinePreset2D, PipelineSettings2D};
    use horizon_graphics::ToneMap;
    const TONE_MAPS: &[&str] = &["none", "reinhard", "aces", "agx"];
    ComponentType::new(super::RENDER_PIPELINE, PipelineSettings2D::default)
        .category("Lighting")
        .leading("Preset")
        .choice(
            "Preset",
            PipelinePreset2D::NAMES,
            |p| p.preset as usize,
            |p, i| p.apply_preset(PipelinePreset2D::ALL[i]),
        )
        .choice(
            "LightingMode",
            LightingMode2D::NAMES,
            |p| p.lighting_mode as usize,
            |p, i| p.lighting_mode = LightingMode2D::ALL[i],
        )
        .color("Ambient", |p| p.ambient, |p, v| p.ambient = v)
        .float("AmbientIntensity", |p| p.ambient_intensity, |p, v| p.ambient_intensity = v)
        .bool("Shadows", |p| p.shadows, |p, v| p.shadows = v)
        .float("ShadowSoftness", |p| p.shadow_softness, |p, v| p.shadow_softness = v)
        .uint("GiRays", |p| p.gi_rays, |p, v| p.gi_rays = v)
        .uint("GiBounces", |p| p.gi_bounces, |p, v| p.gi_bounces = v)
        .float("GiIntensity", |p| p.gi_intensity, |p, v| p.gi_intensity = v)
        .float("GiScale", |p| p.gi_scale, |p, v| p.gi_scale = v)
        .bool("Bloom", |p| p.bloom, |p, v| p.bloom = v)
        .float("BloomIntensity", |p| p.bloom_intensity, |p, v| p.bloom_intensity = v)
        .float("BloomThreshold", |p| p.bloom_threshold, |p, v| p.bloom_threshold = v)
        .choice(
            "Tonemap",
            TONE_MAPS,
            |p| p.tone_map as usize,
            |p, i| p.tone_map = ToneMap::ALL[i],
        )
        .float("Exposure", |p| p.exposure, |p, v| p.exposure = v)
}
