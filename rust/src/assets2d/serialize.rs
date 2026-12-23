//! Writing a world back out as `.scene.hor` / `.prefab.hor`, and reading that text again.
//!
//! [`SceneSpec::capture`] reads the live entities (names, tags, enabled, transform, layer, and
//! every component a [`Registry`] type describes) into the same spec a file parses to, and
//! [`SceneSpec::to_hidl`] writes it in the declarative form the C# `HidlScene.Save` writes:
//!
//! ```text
//! // Horizon declarative scene (.scene.hor)
//! #define scene
//!
//! let scene = { name: "Level1", scene_type: "Scene2D", entities: [ ... ] };
//! ```
//!
//! Rust entities are untyped (a name, a transform and components), so every captured entity is
//! written as `Horizon.Engine.SceneNode2D` with its components listed; reading that back makes
//! the same entities.

use glam::{Vec2, Vec3};
use horizon_core::Origin;
use horizon_hidl::{HidlDocument, HidlObject, Value};
use horizon_scene::{EntityId, Spatial, Transform2D, Transform3D, World};

use super::builtins::SCENE_NODE;
use super::documents::{
    ComponentSpec, EntityLayer, EntitySpec, MAX_DEPTH, MAX_ENTITIES, NONSPATIAL_PROPERTY, PrefabSpec, SceneSpec,
    Transform3DSpec, TransformSpec,
};
use super::props::{number_value, vec2_value, vec3_value};
use super::registry::Registry;

/// What was written out and what could not be.
#[derive(Debug, Clone, PartialEq)]
pub struct Captured<T> {
    pub spec: T,
    /// Components on the captured entities that no registered type describes, so they are
    /// missing from `spec`.
    pub skipped_components: usize,
}

fn origin_name(origin: Origin) -> &'static str {
    match origin {
        Origin::TopLeft => "TopLeft",
        Origin::Top => "Top",
        Origin::TopRight => "TopRight",
        Origin::Left => "Left",
        Origin::Center => "Center",
        Origin::Right => "Right",
        Origin::BottomLeft => "BottomLeft",
        Origin::Bottom => "Bottom",
        Origin::BottomRight => "BottomRight",
    }
}

impl TransformSpec {
    /// The block that reproduces `transform` (scale and origin only when they are not the
    /// defaults).
    pub fn capture(transform: &Transform2D) -> Self {
        Self {
            position: transform.position,
            rotation: transform.rotation,
            size: transform.size,
            z_offset: transform.z_offset,
            scale: (transform.scale != Vec2::ONE).then_some(transform.scale),
            origin: (transform.origin != Transform2D::default().origin).then_some(transform.origin),
        }
    }

    fn to_object(&self) -> HidlObject {
        let mut object = HidlObject::new()
            .add("pos", vec2_value(self.position))
            .add("rotation", number_value(self.rotation))
            .add("size", vec2_value(self.size))
            .add("z_offset", number_value(self.z_offset));
        if let Some(scale) = self.scale {
            object = object.add("scale", vec2_value(scale));
        }
        if let Some(origin) = self.origin {
            object = object.add("origin", origin_name(origin));
        }
        object
    }
}

impl Transform3DSpec {
    /// The block that reproduces `transform` (rotation and scale only when they are not the defaults).
    pub fn capture(transform: &Transform3D) -> Self {
        let default = Transform3D::default();
        Self {
            position: Some(transform.position),
            rotation: (transform.rotation != default.rotation).then(|| tidy_euler(transform)),
            scale: (transform.scale != default.scale).then_some(transform.scale),
        }
    }

    fn to_object(self) -> HidlObject {
        let fields = [("pos", self.position), ("rotation", self.rotation), ("scale", self.scale)];
        fields.into_iter().fold(HidlObject::new(), |object, (name, value)| match value {
            Some(value) => object.add(name, vec3_value(value)),
            None => object,
        })
    }
}

/// The angles of a pose with as few decimals as give the same rotation, so `32` that was read from
/// a file is not saved as `31.999998`.
fn tidy_euler(transform: &Transform3D) -> Vec3 {
    let exact = transform.euler();
    [1.0, 10.0, 100.0, 1000.0, 10_000.0]
        .into_iter()
        // Adding zero turns -0 into 0.
        .map(|scale| (exact * scale).round() / scale + Vec3::ZERO)
        .find(|&tidy| Transform3D::rotation_from_euler(tidy).abs_diff_eq(transform.rotation, 1e-7))
        .unwrap_or(exact)
}

impl ComponentSpec {
    fn to_object(&self) -> HidlObject {
        let mut object = HidlObject::new().add("type", self.type_name.as_str());
        if !self.name.is_empty() {
            object = object.add("name", self.name.as_str());
        }
        if !self.properties.is_empty() {
            object = object.add("properties", Value::Object(self.properties.clone()));
        }
        object
    }
}

impl EntitySpec {
    /// Reads the live entity `id` and everything under it. `None` when `id` is gone.
    pub fn capture(
        world: &World,
        registry: &Registry,
        id: EntityId,
    ) -> Option<Captured<EntitySpec>> {
        let mut skipped = 0;
        let mut budget = MAX_ENTITIES;
        let spec = Self::capture_tree(world, registry, id, 0, &mut skipped, &mut budget)?;
        Some(Captured {
            spec,
            skipped_components: skipped,
        })
    }

    fn capture_tree(
        world: &World,
        registry: &Registry,
        id: EntityId,
        depth: usize,
        skipped: &mut usize,
        budget: &mut usize,
    ) -> Option<EntitySpec> {
        let entity = world.entity(id)?;
        if depth > MAX_DEPTH || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let (components, missed) = registry.read_components(world, id);
        // Layers and the sources of assets sit beside the entity as components of their own and
        // are written as properties of the entity and of the component they belong to.
        *skipped += missed.saturating_sub(own_components(world, id));
        let children = entity
            .children()
            .iter()
            .filter_map(|&child| {
                Self::capture_tree(world, registry, child, depth + 1, skipped, budget)
            })
            .collect();
        Some(EntitySpec {
            name: entity.name.clone(),
            type_name: SCENE_NODE.to_owned(),
            tag: entity.tag.clone(),
            layer: world.get::<EntityLayer>(id).map_or(0, |l| l.0),
            layer_name: None,
            enabled: entity.enabled,
            transform: match entity.spatial() {
                Spatial::None | Spatial::D3(_) => None,
                Spatial::D2(transform) => Some(TransformSpec::capture(&transform)),
            },
            transform3d: entity.transform3d().map(Transform3DSpec::capture),
            properties: if matches!(entity.spatial(), Spatial::None) {
                vec![(NONSPATIAL_PROPERTY.into(), Value::Bool(true))]
            } else {
                Vec::new()
            },
            components,
            children,
        })
    }

    /// The entity as the object a document holds.
    pub fn to_object(&self) -> HidlObject {
        let mut object = HidlObject::new()
            .add("name", self.name.as_str())
            .add("type", self.type_name.as_str())
            .add("enabled", self.enabled);
        if !self.tag.is_empty() {
            object = object.add("tag", self.tag.as_str());
        }
        if let Some(name) = &self.layer_name {
            object = object.add("layer", name.as_str());
        } else if self.layer != 0 {
            object = object.add("layer", self.layer);
        }
        if let Some(transform) = &self.transform {
            object = object.add("transform_2d", transform.to_object());
        }
        if let Some(transform) = self.transform3d {
            object = object.add("transform_3d", transform.to_object());
        }
        if self.property(NONSPATIAL_PROPERTY).and_then(Value::as_bool) == Some(true) {
            object = object.add("spatial", "none");
        }
        let properties = self.properties.iter().filter(|(name, _)| name != NONSPATIAL_PROPERTY)
            .cloned().collect::<Vec<_>>();
        if !properties.is_empty() {
            object = object.add("properties", Value::Object(properties));
        }
        if !self.components.is_empty() {
            object = object.add(
                "components",
                self.components
                    .iter()
                    .map(ComponentSpec::to_object)
                    .collect::<Vec<_>>(),
            );
        }
        if !self.children.is_empty() {
            object = object.add(
                "children",
                self.children
                    .iter()
                    .map(EntitySpec::to_object)
                    .collect::<Vec<_>>(),
            );
        }
        object
    }
}

/// How many components of `id` are bookkeeping the registry types write as properties
/// (entity layer, asset sources) and so are not "skipped".
fn own_components(world: &World, id: EntityId) -> usize {
    use super::builtins::{FontSource, SpriteSource};
    let Some(entity) = world.entity(id) else {
        return 0;
    };
    let count = entity.components::<EntityLayer>().count()
        + entity.components::<SpriteSource>().count()
        + entity.components::<FontSource>().count();
    #[cfg(feature = "nanite")]
    let count = count + entity.components::<crate::components3d::BlockCollider3D>().count();
    count
}

fn document(kind: &str, comment: &str, object: HidlObject) -> Result<String, String> {
    HidlDocument::new()
        .comment(comment)
        .define(kind, None)
        .declare(kind, object, None)
        .write()
        .map_err(|e| e.to_string())
}

fn parse_global(text: &str, name: &str) -> Result<Value, String> {
    let globals = horizon_hidl::run_with_host_and_resolver(
        text,
        |call, _| Err(format!("`{call}` is not available in a {name} document")),
        |include| Err(format!("cannot include '{include}' when parsing text")),
    )
    .map_err(|e| e.to_string())?;
    globals
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
        .ok_or_else(|| format!("the text must declare `let {name} = {{ ... }};`"))
}

impl SceneSpec {
    /// Reads every root entity of `world` (and what is under them).
    pub fn capture(
        world: &World,
        registry: &Registry,
        name: impl Into<String>,
        scene_type: impl Into<String>,
    ) -> Captured<SceneSpec> {
        Self::capture_roots(world, registry, name, scene_type, world.roots())
    }

    /// Reads just `roots` (and what is under them), for a world that also holds entities that
    /// are not part of the scene (a camera rig, an overlay).
    pub fn capture_roots(
        world: &World,
        registry: &Registry,
        name: impl Into<String>,
        scene_type: impl Into<String>,
        roots: &[EntityId],
    ) -> Captured<SceneSpec> {
        let mut skipped = 0;
        let mut budget = MAX_ENTITIES;
        let entities = roots
            .iter()
            .filter_map(|&root| {
                EntitySpec::capture_tree(world, registry, root, 0, &mut skipped, &mut budget)
            })
            .collect();
        Captured {
            spec: SceneSpec {
                name: name.into(),
                scene_type: scene_type.into(),
                properties: Vec::new(),
                entities,
            },
            skipped_components: skipped,
        }
    }

    /// The scene as `.scene.hor` text.
    pub fn to_hidl(&self) -> Result<String, String> {
        let mut object = HidlObject::new()
            .add("name", self.name.as_str())
            .add("scene_type", self.scene_type.as_str());
        if !self.properties.is_empty() {
            object = object.add("properties", Value::Object(self.properties.clone()));
        }
        object = object.add(
            "entities",
            self.entities
                .iter()
                .map(EntitySpec::to_object)
                .collect::<Vec<_>>(),
        );
        document("scene", "Horizon declarative scene (.scene.hor)", object)
    }

    /// Reads `.scene.hor` text that has no `include`s (a file with them is read through
    /// [`Assets2D::scene_spec`](super::Assets2D::scene_spec)).
    pub fn parse(text: &str) -> Result<Self, String> {
        if super::documents_v2::kind(text).is_some() {
            return super::DocumentV2::parse(text)?.scene("", super::documents_v2::no_prefab);
        }
        Self::from_value(&parse_global(text, "scene")?)
    }
}

impl PrefabSpec {
    /// Reads the entity `root` and everything under it as a prefab called `name`. `None` when
    /// `root` is gone.
    pub fn capture(
        world: &World,
        registry: &Registry,
        root: EntityId,
        name: impl Into<String>,
    ) -> Option<Captured<PrefabSpec>> {
        let Captured {
            spec,
            skipped_components,
        } = EntitySpec::capture(world, registry, root)?;
        Some(Captured {
            spec: PrefabSpec {
                name: name.into(),
                root: spec,
            },
            skipped_components,
        })
    }

    /// The prefab as `.prefab.hor` text.
    pub fn to_hidl(&self) -> Result<String, String> {
        let object = HidlObject::new()
            .add("name", self.name.as_str())
            .add("root", self.root.to_object());
        document("prefab", "Horizon declarative prefab (.prefab.hor)", object)
    }

    /// Reads `.prefab.hor` text that has no `include`s.
    pub fn parse(text: &str) -> Result<Self, String> {
        if super::documents_v2::kind(text).is_some() {
            return super::DocumentV2::parse(text)?.prefab("", super::documents_v2::no_prefab);
        }
        Self::from_value(&parse_global(text, "prefab")?)
    }
}

#[cfg(test)]
mod prefab_frame_tests {
    use super::*;
    use crate::{
        Frame,
        assets2d::{Assets2D, PrefabOverrides, SceneAssets, SpriteSource},
        components2d::{SpriteRenderer, draw_world, enable_sorting},
    };
    use horizon_content::{ContentStore, MemorySource};
    use std::sync::Arc;

    // Horizon.Tests/Engine2DCoreTests.cs, HidlPrefab_and_HidlTypeRegistry_roundtrip...
    #[test]
    fn hidl_prefab_coin_round_trip_overrides_and_draws_through_frame() {
        // One white RGBA texel, a real PNG decoded by the scene asset cache.
        const PNG: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 255,
            255, 255, 127, 0, 9, 251, 3, 253, 42, 134, 227, 138, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ];
        let storage = MemorySource::from_embedded(&[("sprites/coin.png", PNG)]).unwrap();
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(storage))));
        let scope = SceneAssets::new(&assets, "coins");
        let registry = Registry::standard();
        let spec = PrefabSpec::parse(
            r#"let prefab = { name:"CoinPrefab",root:{
            name:"Coin", type:"Sprite2D",tag:"Pickup",layer:5,
            transform_2d:{pos:vec(12,24),size:vec(16,16),scale:vec(1.5,1.5),origin:"Bottom"},
            properties:{AssetPath:"sprites/coin.png",SortingLayer:2,OrderInLayer:7}
        }};"#,
        )
        .unwrap();
        let mut authored = World::new();
        let (coin, report) = spec.instantiate_with(
            &mut authored,
            None,
            &registry,
            &PrefabOverrides::default(),
            Some(&scope),
        );
        assert!(report.is_clean(), "{report:?}");
        let captured = PrefabSpec::capture(&authored, &registry, coin, "CoinPrefab").unwrap();
        assert_eq!(captured.skipped_components, 0);
        let source = captured.spec.to_hidl().unwrap();
        let parsed = PrefabSpec::parse(&source).unwrap();
        assert_eq!(parsed.name, "CoinPrefab");
        let mut world = World::new();
        let host = world.spawn("SceneRoot");
        let overrides = PrefabOverrides {
            name: Some("Coin_01".into()),
            position: Some(Vec2::new(100., 200.)),
            ..Default::default()
        };
        let (id, report) =
            parsed.instantiate_with(&mut world, Some(host), &registry, &overrides, Some(&scope));
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(world.parent_of(id), Some(Some(host)));
        let spawned = world.entity(id).unwrap();
        assert_eq!(spawned.name, "Coin_01");
        assert_eq!(spawned.tag, "Pickup");
        assert_eq!(world.get::<EntityLayer>(id).unwrap().0, 5);
        assert_eq!(spawned.transform().position, Vec2::new(100., 200.));
        assert_eq!(spawned.transform().scale, Vec2::splat(1.5));
        assert_eq!(spawned.transform().origin, Origin::Bottom);
        assert_eq!(
            world.get::<SpriteSource>(id).unwrap().asset_path,
            "sprites/coin.png"
        );
        let sprite = world.get::<SpriteRenderer>(id).unwrap();
        assert_eq!((sprite.layer, sprite.order), (2, 7));
        enable_sorting(&mut world);
        world.initialize_all();
        world.capture_transforms();
        let mut frame = Frame::default();
        draw_world(&mut world, &mut frame, 1.);
        let quads: Vec<_> = frame.canvas.quad_geometry().collect();
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].1.size(), Vec2::splat(24.));
        // With the default Y-up world the sprite rises above its bottom pivot.
        assert_eq!(quads[0].1.min(), Vec2::new(88., 200.));
        world.resources.insert(crate::components2d::Render2D {
            y_up: false,
            ..Default::default()
        });
        frame.canvas.clear();
        draw_world(&mut world, &mut frame, 1.);
        let (key, rect) = frame.canvas.quad_geometry().next().unwrap();
        assert_eq!(key, quads[0].0);
        assert_eq!(rect.min(), Vec2::new(88., 176.));
        assert_eq!(parsed.root.name, "Coin");
        assert_eq!(
            parsed.root.transform.as_ref().unwrap().position,
            Vec2::new(12., 24.)
        );
    }
}

#[cfg(test)]
mod saved_text_tests {
    use super::*;

    /// With a turned and stretched parent, an entity with no pose, and one that leaves everything out.
    const SCENE: &str = r#"scene 2d
entity Root {
    at: (10.5, -20.25)
    rotation: 33
    scale: (2, 0.5)
    size: (64, 32)
    origin: BottomLeft
    z_offset: 0.125
    tag: hero
    layer: 3
    entity Group {
        spatial: none
        entity Hand { at: (3, 5), CanvasLayer hud { layout_path: "layouts/hud.layout.hor" order: 10 } }
    }
}
entity Plain { enabled: false }
"#;

    // What the code from before 3D poses wrote for that scene.
    const SAVED_V1: &str = r##"// Horizon declarative scene (.scene.hor)
#define scene

let scene = {
    name: "Pinned",
    scene_type: "Scene2D",
    entities: [
        {
            name: "Root",
            type: "Horizon.Engine.SceneNode2D",
            enabled: true,
            tag: "hero",
            layer: 3,
            transform_2d: {
                pos: vec(10.5, -20.25),
                rotation: 33,
                size: vec(64, 32),
                z_offset: 0.125,
                scale: vec(2, 0.5),
                origin: "BottomLeft",
            },
            children: [
                {
                    name: "Group",
                    type: "Horizon.Engine.SceneNode2D",
                    enabled: true,
                    spatial: "none",
                    children: [
                        {
                            name: "Hand",
                            type: "Horizon.Engine.SceneNode2D",
                            enabled: true,
                            transform_2d: {
                                pos: vec(3, 5),
                                rotation: 0,
                                size: vec(1, 1),
                                z_offset: 0,
                            },
                            components: [
                                {
                                    type: "Horizon.UI.CanvasLayer",
                                    properties: {
                                        LayoutPath: "layouts/hud.layout.hor",
                                        Order: 10,
                                        Visible: true,
                                    },
                                },
                            ],
                        },
                    ],
                },
            ],
        },
        {
            name: "Plain",
            type: "Horizon.Engine.SceneNode2D",
            enabled: false,
            transform_2d: {
                pos: vec(0, 0),
                rotation: 0,
                size: vec(1, 1),
                z_offset: 0,
            },
        },
    ],
};
"##;
    const SAVED_V2: &str = r#"scene 2d
namespace Pinned;
entity Root {
    type: "Horizon.Engine.SceneNode2D",
    enabled: true,
    tag: "hero",
    layer: 3,
    at: vec(10.5, -20.25),
    rotation: 33,
    size: vec(64, 32),
    z_offset: 0.125,
    scale: vec(2, 0.5),
    origin: "BottomLeft",
    entity Group {
        type: "Horizon.Engine.SceneNode2D",
        enabled: true,
        spatial: "none",
        entity Hand {
            type: "Horizon.Engine.SceneNode2D",
            enabled: true,
            at: vec(3, 5),
            rotation: 0,
            size: vec(1, 1),
            z_offset: 0,
            "Horizon.UI.CanvasLayer" component_0 {
                LayoutPath: "layouts/hud.layout.hor",
                Order: 10,
                Visible: true,
            }
        }
    }
}
entity Plain {
    type: "Horizon.Engine.SceneNode2D",
    enabled: false,
    at: vec(0, 0),
    rotation: 0,
    size: vec(1, 1),
    z_offset: 0,
}
"#;

    fn apply_and_capture(spec: &SceneSpec, scene_type: &str) -> SceneSpec {
        let registry = Registry::standard();
        let mut world = World::new();
        let report = spec.apply(&mut world, &registry);
        assert!(report.is_clean(), "{report:?}");
        SceneSpec::capture(&world, &registry, "Pinned", scene_type).spec
    }

    #[test]
    fn a_2d_scene_saves_the_same_text_as_before() {
        let saved = apply_and_capture(&SceneSpec::parse(SCENE).unwrap(), "Scene2D");
        assert_eq!(saved.to_hidl().unwrap(), SAVED_V1);
        assert_eq!(saved.migrate_v2().unwrap().serialize_v2(), SAVED_V2);
    }

    #[test]
    fn a_3d_scene_saves_and_reads_back() {
        let spec = SceneSpec::parse(
            r#"scene 3d
            entity Root {
                at: (0.1, -2, 3.5)
                rotation: (-38, 32, 0)
                scale: (1.2, 1, 1)
                entity Group { spatial: none, entity Lamp { rotation: (12.5, 0, 179.5) } }
                CanvasLayer hud { order: 10 }
            }
            entity Plain {}"#,
        )
        .unwrap();
        let saved = apply_and_capture(&spec, "Scene3D");
        let root = saved.entities[0].transform3d.unwrap();
        assert_eq!(Some(root), spec.entities[0].transform3d);
        let text = saved.migrate_v2().unwrap().serialize_v2();
        assert!(text.starts_with("scene 3d\n"), "{text}");
        assert!(text.contains("rotation: vec(-38, 32, 0)"), "{text}");
        assert!(text.contains("rotation: vec(12.5, 0, 179.5)"), "{text}");
        // Both forms give the same world again.
        for text in [text, saved.to_hidl().unwrap()] {
            let again = apply_and_capture(&SceneSpec::parse(&text).unwrap(), "Scene3D");
            assert_eq!(again, saved, "{text}");
        }
        let prefab = PrefabSpec { name: "Root".into(), root: saved.entities[0].clone() };
        let text = prefab.migrate_v2().unwrap().serialize_v2();
        assert!(text.starts_with("prefab 3d\n"), "{text}");
        assert_eq!(PrefabSpec::parse(&text).unwrap().root.transform3d, Some(root));
    }

    #[test]
    fn a_3d_prefab_is_placed_in_3d() {
        use crate::assets2d::PrefabOverrides;
        let prefab = PrefabSpec::parse("prefab 3d entity Crate { at: (1, 2, 3) }").unwrap();
        let place = |overrides: PrefabOverrides| {
            let mut world = World::new();
            let (id, report) = prefab.instantiate(&mut world, None, &Registry::standard(), &overrides);
            assert!(report.is_clean(), "{report:?}");
            world.entity(id).unwrap().transform3d().unwrap().position
        };
        assert_eq!(place(PrefabOverrides::default()), Vec3::new(1.0, 2.0, 3.0));
        let to = Vec3::new(7.0, 8.0, 9.0);
        assert_eq!(place(PrefabOverrides { position3d: Some(to), ..Default::default() }), to);
        assert_eq!(
            place(PrefabOverrides { position: Some(Vec2::splat(4.0)), ..Default::default() }),
            Vec3::new(4.0, 4.0, 3.0)
        );
    }
}
