//! Snapshot codecs for the stock 2D scene components and resources implemented here.

use glam::Vec2;
use horizon_nature::{Path3D, River3D, Water3D, Waters, Weather, WeatherNow};
use horizon_scene::{Component, SnapshotCodecs, SnapshotError, decode_snapshot_state, encode_snapshot_state};

use crate::components2d::{
    CanvasLayer, CombatShape2D, HitShape2D, Hitbox2D, Hurtbox2D, SpriteQueue,
};

use super::{ComponentNames, EntityLayer, EntityLoading, FontSource, Loading, SceneAssets, SpawnPoint2D, SpriteSource};

#[derive(Default)]
struct Encoder(Vec<u8>);

impl Encoder {
    fn u32(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }
    fn i32(&mut self, value: i32) {
        self.0.extend(value.to_le_bytes());
    }
    fn f32(&mut self, value: f32) {
        self.u32(value.to_bits());
    }
    fn bool(&mut self, value: bool) {
        self.0.push(u8::from(value));
    }
    fn vec2(&mut self, value: Vec2) {
        self.f32(value.x);
        self.f32(value.y);
    }
    fn text(&mut self, value: &str) {
        self.u32(value.len() as u32);
        self.0.extend(value.as_bytes());
    }
}

struct Decoder<'a>(&'a [u8]);

impl<'a> Decoder<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let (value, rest) = self.0.split_at_checked(count).ok_or("truncated 2D state")?;
        self.0 = rest;
        Ok(value)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn bool(&mut self) -> Result<bool, String> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("invalid 2D state flag".into()),
        }
    }
    fn vec2(&mut self) -> Result<Vec2, String> {
        Ok(Vec2::new(self.f32()?, self.f32()?))
    }
    fn text(&mut self) -> Result<String, String> {
        let length = self.u32()? as usize;
        String::from_utf8(self.take(length)?.to_vec()).map_err(|error| error.to_string())
    }
    fn finish(self) -> Result<(), String> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err("trailing 2D state".into())
        }
    }
}

fn component<T: Component>(
    codecs: &mut SnapshotCodecs,
    tag: &'static str,
    encode: fn(&T, &mut Encoder),
    decode: fn(&mut Decoder<'_>) -> Result<T, String>,
) -> Result<(), SnapshotError> {
    codecs.component(
        tag,
        move |value| {
            let mut state = Encoder::default();
            encode(value, &mut state);
            Ok(state.0)
        },
        move |bytes| {
            let mut state = Decoder(bytes);
            let value = decode(&mut state)?;
            state.finish()?;
            Ok(value)
        },
    )?;
    Ok(())
}

fn encode_shape(shape: CombatShape2D, state: &mut Encoder) {
    state.bool(shape.shape == HitShape2D::Circle);
    state.vec2(shape.offset);
    state.vec2(shape.size);
    state.u32(shape.layer);
    state.u32(shape.mask);
    state.bool(shape.active);
}

fn decode_shape(state: &mut Decoder<'_>) -> Result<CombatShape2D, String> {
    Ok(CombatShape2D {
        shape: if state.bool()? {
            HitShape2D::Circle
        } else {
            HitShape2D::Aabb
        },
        offset: state.vec2()?,
        size: state.vec2()?,
        layer: state.u32()?,
        mask: state.u32()?,
        active: state.bool()?,
    })
}

/// Registers byte-oriented codecs for authored 2D components. A scene scope, when present,
/// reconnects the same external asset store on restore. The sprite queue is a transient cache
/// and must be empty at the snapshot boundary.
pub fn standard_snapshot_codecs(
    scope: Option<SceneAssets>,
) -> Result<SnapshotCodecs, SnapshotError> {
    let mut codecs = SnapshotCodecs::new();
    // What the host shares with the scene is no part of its state.
    codecs.host_resource::<crate::scene2d::EditorCamera2D>();
    codecs.host_resource::<crate::scene2d::EditedByHand>();
    codecs.host_resource::<crate::components2d::DebugDraw2D>();
    codecs.host_resource::<std::sync::Arc<crate::content::ContentStore>>();
    codecs.host_resource::<crate::layouts::SceneLayouts>();
    codecs.host_resource::<crate::components2d::Render2D>();
    #[cfg(feature = "tools")]
    codecs.host_resource::<crate::engine::AddedToScene>();
    // The scripts' machine has it in its own snapshot, and the player copies it from there in each frame.
    #[cfg(all(feature = "nanite", feature = "scripting"))]
    codecs.host_resource::<crate::gameplay::Pipeline3D>();
    #[cfg(feature = "audio")]
    codecs
        .host_resource::<std::sync::Arc<horizon_audio::AudioMixer>>()
        .host_resource::<crate::sound::SoundLibrary>();
    horizon_camera::register_snapshot_codecs(&mut codecs)?;
    crate::components2d::register_snapshot_codecs(&mut codecs, scope.clone())?;
    #[cfg(feature = "audio")]
    horizon_audio::register_snapshot_codecs(&mut codecs)?;
    #[cfg(feature = "gameplay")]
    horizon_physics2d::scene_integration::register_snapshot_codecs(&mut codecs)?;
    component(
        &mut codecs,
        "horizon.entity-layer/1",
        |value: &EntityLayer, state| state.i32(value.0),
        |state| Ok(EntityLayer(state.i32()?)),
    )?;
    component(
        &mut codecs,
        "horizon.entity-loading/1",
        |value: &EntityLoading, state| state.i32(value.0 as i32),
        |state| {
            let at = state.i32()? as usize;
            Ok(EntityLoading(Loading::NAMES.get(at).map_or(Loading::Auto, |(_, loading)| *loading)))
        },
    )?;
    component(
        &mut codecs,
        "horizon.spawn-point-2d/1",
        |value: &SpawnPoint2D, state| {
            state.i32(value.slot);
            state.i32(value.facing());
            state.bool(value.active);
        },
        |state| {
            let mut value = SpawnPoint2D::new(state.i32()?).with_facing(state.i32()?);
            value.active = state.bool()?;
            Ok(value)
        },
    )?;
    component(
        &mut codecs,
        "horizon.hitbox-2d/1",
        |value: &Hitbox2D, state| {
            encode_shape(value.bounds, state);
            state.i32(value.damage);
            state.vec2(value.knockback);
            state.bool(value.one_shot);
        },
        |state| {
            Ok(Hitbox2D {
                bounds: decode_shape(state)?,
                damage: state.i32()?,
                knockback: state.vec2()?,
                one_shot: state.bool()?,
            })
        },
    )?;
    component(
        &mut codecs,
        "horizon.hurtbox-2d/1",
        |value: &Hurtbox2D, state| encode_shape(value.bounds, state),
        |state| {
            Ok(Hurtbox2D {
                bounds: decode_shape(state)?,
            })
        },
    )?;
    component(
        &mut codecs,
        "horizon.canvas-layer/2",
        |value: &CanvasLayer, state| {
            state.text(&value.layout_path);
            state.i32(value.order);
            state.bool(value.visible);
            state.bool(value.menu);
        },
        |state| {
            Ok(CanvasLayer {
                layout_path: state.text()?,
                order: state.i32()?,
                visible: state.bool()?,
                menu: state.bool()?,
            })
        },
    )?;
    component(
        &mut codecs,
        "horizon.sprite-source/2",
        |value: &SpriteSource, state| {
            state.text(&value.asset_path);
            state.text(&value.sprite_name);
            state.bool(value.smooth);
            state.text(&value.normal_path);
            state.text(&value.orm_path);
            state.text(&value.emissive_path);
        },
        |state| {
            Ok(SpriteSource {
                asset_path: state.text()?,
                sprite_name: state.text()?,
                smooth: state.bool()?,
                normal_path: state.text()?,
                orm_path: state.text()?,
                emissive_path: state.text()?,
            })
        },
    )?;
    component(
        &mut codecs,
        "horizon.font-source/1",
        |value: &FontSource, state| state.text(&value.font_path),
        |state| {
            Ok(FontSource {
                font_path: state.text()?,
            })
        },
    )?;
    component(
        &mut codecs,
        "horizon.component-names/1",
        |value: &ComponentNames, state| {
            state.u32(value.entries.len() as u32);
            for (name, type_name) in &value.entries {
                state.text(name);
                state.text(type_name);
            }
        },
        |state| {
            let count = state.u32()?;
            let mut entries = Vec::new();
            for _ in 0..count {
                entries.push((state.text()?, state.text()?));
            }
            Ok(ComponentNames { entries })
        },
    )?;
    codecs.component("horizon.weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>)?;
    codecs.resource("horizon.weather-now/1", encode_snapshot_state::<WeatherNow>, decode_snapshot_state::<WeatherNow>)?;
    codecs.component("horizon.water3d/1", encode_snapshot_state::<Water3D>, decode_snapshot_state::<Water3D>)?;
    codecs.component("horizon.path3d/1", encode_snapshot_state::<Path3D>, decode_snapshot_state::<Path3D>)?;
    codecs.component("horizon.river3d/1", encode_snapshot_state::<River3D>, decode_snapshot_state::<River3D>)?;
    codecs.resource("horizon.waters/1", encode_snapshot_state::<Waters>, decode_snapshot_state::<Waters>)?;
    // Nothing in the next tick depends on it.
    horizon_nature::leave_alone(&mut codecs);
    #[cfg(feature = "nanite")]
    crate::components3d::register_snapshot_codecs(&mut codecs)?;
    #[cfg(feature = "scripting")]
    crate::gameplay::register_snapshot_codecs(&mut codecs)?;
    #[cfg(feature = "gameplay")]
    collider_codec(&mut codecs)?;
    #[cfg(feature = "effects")]
    {
        use crate::components2d::PipelineSettings2D;
        light_codec(&mut codecs)?;
        codecs.component(
            "horizon.render-pipeline-2d/1",
            encode_snapshot_state::<PipelineSettings2D>,
            decode_snapshot_state::<PipelineSettings2D>,
        )?;
    }
    if let Some(scope) = scope {
        codecs.resource(
            "horizon.scene-assets/1",
            |value: &SceneAssets| Ok(value.name().as_bytes().to_vec()),
            move |bytes| {
                if bytes == scope.name().as_bytes() && !scope.is_released() {
                    Ok(scope.clone())
                } else {
                    Err("snapshot asset scope is unavailable".into())
                }
            },
        )?;
    }
    codecs.resource(
        "horizon.sprite-queue/1",
        |value: &SpriteQueue| {
            if value.is_empty() {
                Ok(Vec::new())
            } else {
                Err("sprite queue must be flushed".into())
            }
        },
        |bytes| {
            if bytes.is_empty() {
                Ok(SpriteQueue::new())
            } else {
                Err("nonempty sprite queue payload".into())
            }
        },
    )?;
    Ok(codecs)
}

#[cfg(feature = "gameplay")]
fn collider_codec(codecs: &mut SnapshotCodecs) -> Result<(), SnapshotError> {
    use crate::components2d::Collider2D;
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.component(
        "horizon.collider-2d/1",
        encode_snapshot_state::<Collider2D>,
        decode_snapshot_state::<Collider2D>,
    )?;
    Ok(())
}

#[cfg(feature = "effects")]
fn light_codec(codecs: &mut SnapshotCodecs) -> Result<(), SnapshotError> {
    use crate::components2d::SceneLight2D;
    use horizon_lighting::{Light2D, LightType};
    component(
        codecs,
        "horizon.light-2d/3",
        |value: &SceneLight2D, state| {
            let light = value.0;
            state.u32(light.light_type as u32);
            state.vec2(light.position);
            for value in [
                light.direction,
                light.outer_angle,
                light.cone_softness,
                light.shadow_distance,
                light.color.x,
                light.color.y,
                light.color.z,
                light.range,
                light.intensity,
                light.attenuation,
                light.height,
                light.glow,
                light.size,
                light.flicker,
                light.sprite_shadow,
                light.bounce,
            ] {
                state.f32(value);
            }
            state.bool(light.cast_shadows);
            state.bool(light.enabled);
        },
        |state| {
            Ok(SceneLight2D(Light2D {
                light_type: match state.u32()? {
                    0 => LightType::Point,
                    1 => LightType::Spot,
                    2 => LightType::Directional,
                    _ => return Err("invalid Light2D type".into()),
                },
                position: state.vec2()?,
                direction: state.f32()?,
                outer_angle: state.f32()?,
                cone_softness: state.f32()?,
                shadow_distance: state.f32()?,
                color: glam::Vec3::new(state.f32()?, state.f32()?, state.f32()?),
                range: state.f32()?,
                intensity: state.f32()?,
                attenuation: state.f32()?,
                height: state.f32()?,
                glow: state.f32()?,
                size: state.f32()?,
                flicker: state.f32()?,
                sprite_shadow: state.f32()?,
                bounce: state.f32()?,
                cast_shadows: state.bool()?,
                enabled: state.bool()?,
            }))
        },
    )
}

#[cfg(all(test, feature = "gameplay"))]
mod tests {
    use super::*;
    use crate::assets2d::Registry;
    use crate::{
        camera::Camera2DControllerComponent,
        components2d::{
            AnimationClip, ParticleEmitter, SpriteAnimator, SpriteFrame, SpriteRenderer,
            SpriteTexture, Text2D,
        },
        graphics::{Filter, Image},
        physics2d::{BodyKind, PhysicsWorld2D, RigidBody2D},
        scene::World,
    };

    /// Every component type the registry can author must have a snapshot codec, so a world made
    /// of all of them snapshots and restores to identical bytes.
    #[test]
    fn every_registered_component_has_a_snapshot_codec() {
        let registry = Registry::standard();
        let mut source = String::from("scene 2d\n");
        let mut count = 0;
        for (index, info) in registry.components().iter().enumerate() {
            // A tile map cannot be authored without an asset path; its codec is exercised by the
            // tilemap tests.
            if info.full_name == super::super::builtins::TILE_MAP {
                continue;
            }
            let name = info.full_name.rsplit('.').next().unwrap();
            source.push_str(&format!("entity E{index} {{ {name} c {{}} }}\n"));
            count += 1;
        }
        assert!(count >= 14, "registry lists {count} components");
        let document = crate::assets2d::DocumentV2::parse(&source).unwrap();
        let spec = document
            .scene("all.scene.hor", |_, name| Err(name.into()))
            .unwrap();
        let mut world = World::new();
        let report = spec.apply(&mut world, &registry);
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        let codecs = standard_snapshot_codecs(None).unwrap();
        let snapshot = world
            .snapshot(&codecs)
            .unwrap_or_else(|error| panic!("a registered component lacks a codec: {error}"));
        world.fixed_update(1.0 / 60.0);
        world.restore(&snapshot, &codecs).unwrap();
        assert_eq!(world.snapshot(&codecs).unwrap(), snapshot);
    }

    /// Each tick of a game that Hex plays takes a snapshot, so a resource of the world that no codec knows stops every
    /// script. This finds all of them in the text of the program, because most come only with a frame or a script.
    #[test]
    #[cfg(all(feature = "nanite", feature = "scripting", feature = "audio", feature = "tools"))]
    fn every_resource_of_a_world_is_known_to_snapshots() {
        /// The type of each `world.resources.get::<T>()` and the like in the program itself, without its path.
        fn named(folder: &std::path::Path, found: &mut std::collections::BTreeMap<String, String>) {
            for path in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    named(&path, found);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let text: String = text.split("\nmod tests {").next().unwrap().split_whitespace().collect();
                for rest in text.split("world.resources.").skip(1) {
                    let Some((call, rest)) = rest.split_once("::<") else { continue };
                    if !call.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                        continue;
                    }
                    let Some((name, _)) = rest.split_once(">(") else { continue };
                    let name = name.trim_end_matches('>').rsplit([':', '<']).next().unwrap();
                    found.entry(name.to_string()).or_insert_with(|| path.display().to_string());
                }
            }
        }
        let mut found = Default::default();
        named(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.contains_key("Plants3D") && found.contains_key("Physics3D") && found.len() > 15, "{found:?}");
        let scope = SceneAssets::new(&crate::assets2d::Assets2D::default(), "a scene");
        let codecs = standard_snapshot_codecs(Some(scope)).unwrap();
        let known: Vec<_> = codecs.resource_names().map(|name| name.trim_end_matches('>').rsplit([':', '<']).next().unwrap()).collect();
        // `Self` has its type's name somewhere else, and the camera is there only while a world is drawn.
        let others = found.iter().filter(|(name, _)| !["Self", "DrawCamera"].contains(&name.as_str()));
        let forgotten: Vec<_> = others.filter(|(name, _)| !known.contains(&name.as_str())).collect();
        assert!(forgotten.is_empty(), "snapshots know nothing of {forgotten:?}. A codec keeps one, and `host_resource` leaves it out");
    }

    /// What a frame, a script and Hex put into a world in 3D doesn't stop its snapshots, and is still there after one.
    #[test]
    #[cfg(all(feature = "nanite", feature = "scripting", feature = "tools"))]
    fn a_world_with_grass_and_sounds_takes_a_snapshot() {
        use crate::{components3d::Plants3D, engine::AddedToScene, gameplay::Pipeline3D, sound3d::SoundRequests3D};
        let mut world = World::new();
        let codecs = standard_snapshot_codecs(None).unwrap();
        let plain = world.snapshot(&codecs).unwrap();
        world.resources.insert(Plants3D::default());
        world.resources.insert(SoundRequests3D::default());
        world.resources.insert(Pipeline3D::default());
        world.resources.insert(AddedToScene::default());
        let snapshot = world.snapshot(&codecs).unwrap();
        assert_eq!(snapshot, plain);
        world.restore(&snapshot, &codecs).unwrap();
        assert!(world.resources.contains::<Plants3D>() && world.resources.contains::<Pipeline3D>());
    }

    #[test]
    fn mixed_scene_replay_restores_live_cpu_state() {
        let mut world = World::new();
        let falling = world.spawn("falling");
        world.transform_mut(falling).unwrap().position = Vec2::new(20.0, 180.0);
        world.add(
            falling,
            RigidBody2D::new(BodyKind::Dynamic).with_rectangle(Vec2::splat(10.0)),
        );
        let ground = world.spawn("ground");
        world.add(
            ground,
            RigidBody2D::new(BodyKind::Static).with_rectangle(Vec2::new(400.0, 20.0)),
        );
        world
            .resources
            .get_or_default::<PhysicsWorld2D>()
            .world
            .set_gravity(Vec2::new(0.0, -180.0));

        let drawing = world.spawn("drawing");
        let texture = SpriteTexture::new(
            Image::from_rgba(1, 1, [240, 100, 40, 255], Filter::Nearest).unwrap(),
        );
        let frame = SpriteFrame::whole(texture);
        world.add(drawing, SpriteRenderer::new(frame.clone()));
        let mut animator =
            SpriteAnimator::new().with_clip(AnimationClip::new("walk", vec![frame.clone(), frame]));
        animator.play("walk", true);
        world.add(drawing, animator);
        world.add(drawing, Text2D::new("Replay"));
        world.add(drawing, ParticleEmitter::new(64).rate(80.0));
        world.add(
            drawing,
            Camera2DControllerComponent::following(Default::default(), falling),
        );
        #[cfg(feature = "audio")]
        {
            world.add(
                drawing,
                horizon_audio::SceneAudioSource2D::new(Default::default(), None),
            );
            world.add(
                drawing,
                horizon_audio::SceneAudioListener2D::new(Vec2::ZERO),
            );
        }
        world.initialize_all();
        let step = |world: &mut World| {
            for _ in 0..60 {
                world.fixed_update(1.0 / 60.0);
                world.capture_transforms();
            }
        };
        step(&mut world);
        let before = world.world_position(falling).unwrap();
        let codecs = standard_snapshot_codecs(None).unwrap();
        let checkpoint = world.snapshot(&codecs).unwrap();
        step(&mut world);
        assert!(world.world_position(falling).unwrap().y < before.y);
        let expected = world.snapshot(&codecs).unwrap();
        world.restore(&checkpoint, &codecs).unwrap();
        assert_eq!(world.snapshot(&codecs).unwrap(), checkpoint);
        step(&mut world);
        assert_eq!(world.snapshot(&codecs).unwrap(), expected);
    }
}
