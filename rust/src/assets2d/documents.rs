//! `.scene.hor` and `.prefab.hor` documents: parsed from HIDL values, spawned into a [`World`].
//!
//! The document format is the C# one (`let scene = { name, scene_type, properties, entities }`
//! and `let prefab = { name, root }`, entities with `name`, `type`, `tag`, `layer`, `enabled`,
//! `transform_2d`, `properties`, `components` and `children`). Rust components are plain types,
//! so what a `type` name means is decided by a [`Registry`] of factories the game fills in; a
//! name nothing is registered for is reported, not guessed at.

use std::{collections::HashMap, hash::{BuildHasher, RandomState}};

use glam::{Vec2, Vec3};
use horizon_core::Origin;
use horizon_hidl::Value;
use horizon_scene::{Component, EntityId, Spatial, Transform2D, Transform3D, World};

use super::props::read_vec3;
use super::registry::{Registry, SpawnContext};
use super::scope::SceneAssets;

/// How deep an entity tree may nest, and how many entities one document may hold.
pub(super) const MAX_DEPTH: usize = 64;
pub(super) const MAX_ENTITIES: usize = 100_000;

/// The `scene_type` of a `scene 3d`.
pub(super) const SCENE_3D: &str = "Scene3D";

// Kept internal to EntitySpec so callers constructing legacy specs do not need a new field.
pub(super) const NONSPATIAL_PROPERTY: &str = "__horizon_nonspatial";

/// The `layer` an entity was authored with (C# `Entity.Layer`), which the Rust entity has no
/// field for. Only entities with a layer other than zero have one; a captured scene writes it
/// back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntityLayer(pub i32);

impl Component for EntityLayer {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// A parsed `transform_2d` block.
#[derive(Debug, Clone, PartialEq)]
pub struct TransformSpec {
    pub position: Vec2,
    pub rotation: f32,
    pub size: Vec2,
    pub z_offset: f32,
    pub scale: Option<Vec2>,
    pub origin: Option<Origin>,
}

impl Default for TransformSpec {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            rotation: 0.0,
            size: Vec2::ONE,
            z_offset: 0.0,
            scale: None,
            origin: None,
        }
    }
}

impl TransformSpec {
    fn apply(&self, transform: &mut Transform2D) {
        transform.position = self.position;
        transform.rotation = self.rotation;
        transform.size = self.size;
        transform.z_offset = self.z_offset;
        if let Some(scale) = self.scale {
            transform.scale = scale;
        }
        if let Some(origin) = self.origin {
            transform.origin = origin;
        }
        transform.snap();
    }
}

/// The pose of an entity in a 3D document. Every entity of one has it, unless it is `spatial: none`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Transform3DSpec {
    pub position: Option<Vec3>,
    /// `(pitch, yaw, roll)` in degrees.
    pub rotation: Option<Vec3>,
    pub scale: Option<Vec3>,
}

impl Transform3DSpec {
    fn parse(fields: &[(String, Value)]) -> Result<Self, String> {
        let mut spec = Self::default();
        for (name, value) in fields {
            let field = match name.as_str() {
                "at" | "pos" => &mut spec.position,
                "rotation" => &mut spec.rotation,
                "scale" => &mut spec.scale,
                "size" => return Err("a 3D entity has no 'size'. A block or a collider has one".into()),
                _ => return Err(format!("a 3D entity has no '{name}'")),
            };
            let numbers = read_vec3(value).map_err(|error| format!("'{name}': {error}"))?;
            if !numbers.is_finite() {
                return Err(format!("'{name}' is not finite"));
            }
            *field = Some(numbers);
        }
        Ok(spec)
    }

    /// Puts what the document has over `pose`.
    fn over(&self, mut pose: Transform3D) -> Transform3D {
        if let Some(position) = self.position {
            pose.position = position;
        }
        if let Some(rotation) = self.rotation {
            pose.rotation = Transform3D::rotation_from_euler(rotation);
        }
        if let Some(scale) = self.scale {
            pose.scale = scale;
        }
        pose
    }

    /// An entity that is 3D already and has no pose in the document stays where it is, as in 2D.
    fn apply(&self, world: &mut World, id: EntityId) {
        if *self != Self::default() || !matches!(world.spatial(id), Some(Spatial::D3(_))) {
            world.set_spatial(id, Spatial::D3(self.over(Transform3D::default())));
        }
    }
}

/// `pose` with the parts that `fields` has, by the names a scene file gives them. `component` is
/// `Transform2D` or `Transform3D`, and has to be the kind of pose the entity has, if it has one.
#[cfg(feature = "tools")]
pub(crate) fn set_pose(pose: Spatial, component: &str, fields: &[(String, Value)]) -> Result<Spatial, String> {
    match (pose, component.eq_ignore_ascii_case("Transform3D")) {
        (Spatial::D3(pose), true) => Ok(Spatial::D3(Transform3DSpec::parse(fields)?.over(pose))),
        (Spatial::None, true) => {
            Ok(Spatial::D3(Transform3DSpec::parse(fields)?.over(Transform3D::default())))
        }
        (Spatial::D2(mut pose), false) => set_pose_2d(&mut pose, fields).map(|()| Spatial::D2(pose)),
        (Spatial::None, false) => {
            let mut pose = Transform2D::default();
            set_pose_2d(&mut pose, fields).map(|()| Spatial::D2(pose))
        }
        (Spatial::D2(_), true) => Err("a 2D entity has no Transform3D".into()),
        (Spatial::D3(_), false) => Err("a 3D entity has no Transform2D".into()),
    }
}

#[cfg(feature = "tools")]
fn set_pose_2d(pose: &mut Transform2D, fields: &[(String, Value)]) -> Result<(), String> {
    use super::props::{read_float, read_vec2};
    for (name, value) in fields {
        match name.as_str() {
            "at" => pose.position = read_vec2(value)?,
            "rotation" => pose.rotation = read_float(value)?,
            "scale" => pose.scale = read_vec2(value)?,
            "size" => pose.size = read_vec2(value)?,
            "z_offset" => pose.z_offset = read_float(value)?,
            _ => return Err(format!("unknown property Transform2D.{name}")),
        }
    }
    let numbers = [pose.position, pose.scale, pose.size];
    if !numbers.iter().all(|v| v.is_finite()) || !pose.rotation.is_finite() {
        return Err("invalid entity pose".into());
    }
    pose.snap();
    Ok(())
}

/// A component to add to an entity: a registered type name and its authored properties.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentSpec {
    /// The instance name a document gave the component (`Sprite2D skin { .. }`), empty when it
    /// has none. Scripts reach a sibling component through it (`me.skin`).
    pub name: String,
    pub type_name: String,
    pub properties: Vec<(String, Value)>,
}

/// One entity of a document and everything under it.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpec {
    pub name: String,
    pub type_name: String,
    pub tag: String,
    /// The C# entity `layer`. Kept on the Rust entity as an [`EntityLayer`] component (when not
    /// zero), and the starting sorting layer of the renderers the entity's type makes.
    pub layer: i32,
    /// The same by name, as the file has it. The [`Registry`] knows the number when the entity is made.
    pub layer_name: Option<String>,
    pub enabled: bool,
    pub transform: Option<TransformSpec>,
    /// Set on every entity of a 3D document that is somewhere, `None` in 2D.
    pub transform3d: Option<Transform3DSpec>,
    pub properties: Vec<(String, Value)>,
    pub components: Vec<ComponentSpec>,
    pub children: Vec<EntitySpec>,
}

impl EntitySpec {
    /// How many entities this one and everything under it makes.
    pub fn count(&self) -> usize {
        1 + self.children.iter().map(EntitySpec::count).sum::<usize>()
    }

    /// Whether this entity or one under it is in 3D.
    pub(super) fn has_3d(&self) -> bool {
        self.transform3d.is_some() || self.children.iter().any(EntitySpec::has_3d)
    }

    pub fn property(&self, key: &str) -> Option<&Value> {
        self.properties
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }
}

/// A parsed `.scene.hor`.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneSpec {
    pub name: String,
    pub scene_type: String,
    pub properties: Vec<(String, Value)>,
    pub entities: Vec<EntitySpec>,
}

/// A parsed `.prefab.hor`.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefabSpec {
    pub name: String,
    pub root: EntitySpec,
}

/// Per-instance changes applied to a prefab's root before it is spawned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrefabOverrides {
    pub name: Option<String>,
    /// Of a 3D prefab it moves x and y.
    pub position: Option<Vec2>,
    /// Of a 3D prefab. A 2D one has no use for it.
    pub position3d: Option<Vec3>,
    /// Replace or add root properties (what a registered entity factory reads).
    pub properties: Vec<(String, Value)>,
}

fn field<'a>(object: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    object
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

fn text(object: &[(String, Value)], key: &str) -> String {
    field(object, key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn number(object: &[(String, Value)], key: &str, default: f32) -> f32 {
    field(object, key)
        .and_then(Value::as_f64)
        .map_or(default, |n| n as f32)
}

const ORIGINS: [(&str, Origin); 9] = [
    ("top_left", Origin::TopLeft),
    ("top", Origin::Top),
    ("top_right", Origin::TopRight),
    ("left", Origin::Left),
    ("center", Origin::Center),
    ("right", Origin::Right),
    ("bottom_left", Origin::BottomLeft),
    ("bottom", Origin::Bottom),
    ("bottom_right", Origin::BottomRight),
];

fn properties(object: &[(String, Value)], key: &str) -> Vec<(String, Value)> {
    field(object, key)
        .and_then(Value::as_object)
        .map(<[(String, Value)]>::to_vec)
        .unwrap_or_default()
}

fn parse_transform(object: &[(String, Value)]) -> Result<TransformSpec, String> {
    use super::props::{read_float, read_text, read_vec2};
    let mut spec = TransformSpec::default();
    for (name, value) in object {
        let read = match name.as_str() {
            "pos" => read_vec2(value).map(|v| spec.position = v),
            "rotation" => read_float(value).map(|v| spec.rotation = v),
            "size" => read_vec2(value).map(|v| spec.size = v),
            "z_offset" => read_float(value).map(|v| spec.z_offset = v),
            "scale" => read_vec2(value).map(|v| spec.scale = Some(v)),
            "origin" => read_text(value).and_then(|text| {
                let known = ORIGINS.iter().find(|(name, _)| *name == text);
                spec.origin = Some(known.ok_or_else(|| format!("there is no '{text}'"))?.1);
                Ok(())
            }),
            _ => return Err(format!("a 2D entity has no '{name}'")),
        };
        read.map_err(|error| format!("'{}': {error}", if name == "pos" { "at" } else { name }))?;
    }
    Ok(spec)
}

impl EntitySpec {
    /// Reads an entity block. `budget` counts down the entities left so a hostile document
    /// cannot make an unbounded tree.
    pub(super) fn parse(value: &Value, depth: usize, budget: &mut usize) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("an entity must be an object".to_owned());
        };
        if depth > MAX_DEPTH {
            return Err(format!("entities nest deeper than {MAX_DEPTH} levels"));
        }
        if *budget == 0 {
            return Err(format!("a document holds at most {MAX_ENTITIES} entities"));
        }
        *budget -= 1;
        let (layer, layer_name) = match field(object, "layer") {
            Some(Value::String(name)) => (0, Some(name.clone())),
            None | Some(Value::Number(_)) => (number(object, "layer", 0.0).round() as i32, None),
            Some(_) => {
                let name = text(object, "name");
                return Err(format!("entity '{name}': a layer is one of the project's names or a number"));
            }
        };
        let mut spec = Self {
            name: text(object, "name"),
            type_name: text(object, "type"),
            tag: text(object, "tag"),
            layer,
            layer_name,
            enabled: field(object, "enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            transform: field(object, "transform_2d")
                .and_then(Value::as_object)
                .map(parse_transform)
                .transpose()
                .map_err(|error| format!("entity '{}': {error}", text(object, "name")))?,
            transform3d: field(object, "transform_3d")
                .and_then(Value::as_object)
                .map(Transform3DSpec::parse)
                .transpose()
                .map_err(|error| format!("entity '{}': {error}", text(object, "name")))?,
            properties: properties(object, "properties"),
            components: Vec::new(),
            children: Vec::new(),
        };
        if field(object, "spatial").and_then(Value::as_str) == Some("none") {
            spec.properties.push((NONSPATIAL_PROPERTY.into(), Value::Bool(true)));
        }
        for item in field(object, "components")
            .and_then(Value::as_array)
            .unwrap_or_default()
        {
            if let Some(component) = item.as_object() {
                spec.components.push(ComponentSpec {
                    name: text(component, "name"),
                    type_name: text(component, "type"),
                    properties: properties(component, "properties"),
                });
            }
        }
        for item in field(object, "children")
            .and_then(Value::as_array)
            .unwrap_or_default()
        {
            if item.as_object().is_some() {
                spec.children.push(Self::parse(item, depth + 1, budget)?);
            }
        }
        Ok(spec)
    }
}

impl SceneSpec {
    /// Reads the `scene` object of a document.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("`scene` must be an object".to_owned());
        };
        let mut budget = MAX_ENTITIES;
        let mut entities = Vec::new();
        for item in field(object, "entities")
            .and_then(Value::as_array)
            .unwrap_or_default()
        {
            if item.as_object().is_some() {
                entities.push(EntitySpec::parse(item, 0, &mut budget)?);
            }
        }
        Ok(Self {
            name: text(object, "name"),
            scene_type: text(object, "scene_type"),
            properties: properties(object, "properties"),
            entities,
        })
    }

    /// Whether the scene is a `scene 3d`.
    pub fn is_3d(&self) -> bool {
        self.scene_type == SCENE_3D || self.entities.iter().any(EntitySpec::has_3d)
    }

    pub fn entity_count(&self) -> usize {
        self.entities.iter().map(EntitySpec::count).sum()
    }

    /// Applies the scene to `world`: an entity named like one already at that level is updated
    /// (transform, tag, enabled, and its components in place) rather than made twice, as
    /// `HidlScene.LoadInto` does. The scene's own `properties` go to the components of the
    /// `parent` the scene is applied under (see [`apply_under`](Self::apply_under)).
    pub fn apply(&self, world: &mut World, registry: &Registry) -> SpawnReport {
        self.apply_with(world, registry, None)
    }

    /// [`apply`](Self::apply) with the scene's assets, which `AssetPath` and `FontPath`
    /// properties load through (so from the content store, never from the operating system).
    pub fn apply_with(
        &self,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
    ) -> SpawnReport {
        self.apply_under(world, None, registry, assets)
    }

    /// [`apply_with`](Self::apply_with) with the scene's entities put under `parent` (the
    /// scene's own root entity, say) instead of at the top of the world. Same-named entities
    /// are matched among `parent`'s children.
    pub fn apply_under(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        registry: &Registry,
        assets: Option<&SceneAssets>,
    ) -> SpawnReport {
        let mut report = SpawnReport::default();
        let mut ctx = SpawnContext::new(assets);
        if let Some(parent) = parent
            && !self.properties.is_empty()
        {
            // C# `ApplyToEntityTree` sets the scene's `properties` on the scene root. The root
            // here is `parent`: each registered component on it takes the properties it knows,
            // and a key nothing on it knows is ignored, as the C# reflection bag ignores it.
            let (components, _) = registry.read_components(world, parent);
            let mut done: Vec<String> = Vec::new();
            for component in components {
                if done.contains(&component.type_name) {
                    continue;
                }
                let known: Vec<(String, Value)> = self
                    .properties
                    .iter()
                    .filter(|(key, _)| registry.component_knows(&component.type_name, key))
                    .cloned()
                    .collect();
                if !known.is_empty() {
                    registry.update_or_add_component(
                        world,
                        parent,
                        &mut ctx,
                        &component.type_name,
                        &known,
                        &mut report,
                    );
                }
                done.push(component.type_name);
            }
        }
        let mut level = Level::new(parent);
        for entity in &self.entities {
            spawn(world, parent, entity, registry, &mut ctx, Some(&mut level), &mut report);
        }
        report
    }

    /// Makes every entity of the scene anew under `parent`, also those that share a name with one that is there.
    pub(crate) fn add_under(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        registry: &Registry,
        assets: Option<&SceneAssets>,
    ) -> (Vec<EntityId>, SpawnReport) {
        let mut report = SpawnReport::default();
        let mut ctx = SpawnContext::new(assets);
        let mut add = |entity| spawn(world, parent, entity, registry, &mut ctx, None, &mut report);
        let made = self.entities.iter().map(&mut add).collect();
        (made, report)
    }
}

impl PrefabSpec {
    /// Reads the `prefab` object of a document.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("`prefab` must be an object".to_owned());
        };
        let root = field(object, "root")
            .ok_or_else(|| "a prefab needs a `root` entity block".to_owned())?;
        let mut budget = MAX_ENTITIES;
        Ok(Self {
            name: text(object, "name"),
            root: EntitySpec::parse(root, 0, &mut budget)?,
        })
    }

    /// Spawns a fresh copy under `parent` (or as a root), with `overrides` applied to its root.
    pub fn instantiate(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        registry: &Registry,
        overrides: &PrefabOverrides,
    ) -> (EntityId, SpawnReport) {
        self.instantiate_with(world, parent, registry, overrides, None)
    }

    /// [`instantiate`](Self::instantiate) with the scene's assets, see
    /// [`SceneSpec::apply_with`].
    pub fn instantiate_with(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        registry: &Registry,
        overrides: &PrefabOverrides,
        assets: Option<&SceneAssets>,
    ) -> (EntityId, SpawnReport) {
        let mut root = self.root.clone();
        // A blank name keeps the authored one (C# `!string.IsNullOrWhiteSpace(nameOverride)`).
        if let Some(name) = overrides.name.as_ref().filter(|n| !n.trim().is_empty()) {
            root.name.clone_from(name);
        }
        if let Some(spec) = &mut root.transform3d {
            let flat = overrides.position.map(|p| p.extend(spec.position.unwrap_or_default().z));
            spec.position = overrides.position3d.or(flat).or(spec.position);
        } else if let Some(position) = overrides.position {
            root.transform
                .get_or_insert_with(TransformSpec::default)
                .position = position;
        }
        let capture_node = root.type_name.is_empty()
            || root.type_name.eq_ignore_ascii_case(super::SCENE_NODE);
        for (key, value) in &overrides.properties {
            let mut routed = false;
            if capture_node && !root.components.is_empty() {
                // Captured prefabs use SceneNode2D with properties stored under components.
                for component in &mut root.components {
                    let already_has = component
                        .properties
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case(key));
                    if already_has || registry.component_knows(&component.type_name, key) {
                        match component
                            .properties
                            .iter_mut()
                            .find(|(k, _)| k.eq_ignore_ascii_case(key))
                        {
                            Some(slot) => slot.1 = value.clone(),
                            None => component.properties.push((key.clone(), value.clone())),
                        }
                        routed = true;
                    }
                }
            }
            if !routed {
                match root
                    .properties
                    .iter_mut()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                {
                    Some(slot) => slot.1 = value.clone(),
                    None => root.properties.push((key.clone(), value.clone())),
                }
            }
        }
        let mut report = SpawnReport::default();
        let mut ctx = SpawnContext::new(assets);
        let id = spawn(world, parent, &root, registry, &mut ctx, None, &mut report);
        (id, report)
    }
}

/// What spawning did and what it could not do.
#[derive(Debug, Default)]
pub struct SpawnReport {
    /// Entities created.
    pub spawned: usize,
    /// Entities that already existed at their level and were updated (scenes only).
    pub merged: usize,
    /// Entity `type` names with nothing registered (the entity is still made, bare).
    pub unknown_entity_types: Vec<String>,
    /// Component `type` names with nothing registered (the component is skipped).
    pub unknown_components: Vec<String>,
    /// Properties a registered type does not have: `entity: Type.Property`.
    pub unknown_properties: Vec<String>,
    /// A property that could not be read, a type name that is ambiguous, an asset that did not
    /// load, a factory that returned an error: `(entity name, type or type.property, message)`.
    pub failures: Vec<(String, String, String)>,
}

impl SpawnReport {
    pub fn is_clean(&self) -> bool {
        self.unknown_entity_types.is_empty()
            && self.unknown_components.is_empty()
            && self.unknown_properties.is_empty()
            && self.failures.is_empty()
    }
}

fn existing(world: &World, parent: Option<EntityId>, name: &str) -> Option<EntityId> {
    if name.is_empty() {
        return None;
    }
    let level: &[EntityId] = match parent {
        Some(parent) => world.children_of(parent)?,
        None => world.roots(),
    };
    level
        .iter()
        .copied()
        .find(|id| world.entity(*id).is_some_and(|e| e.name == name))
}

/// The entities at one level of the world by the hash of their names, for a scene that puts thousands side by side.
struct Level {
    parent: Option<EntityId>,
    names: HashMap<u64, EntityId>,
    /// How many of the level are in `names`. New ones come at its end.
    seen: usize,
    hasher: RandomState,
}

impl Level {
    /// Up to here looking at each name is quicker.
    const FEW: usize = 16;

    fn new(parent: Option<EntityId>) -> Self {
        Self { parent, names: HashMap::new(), seen: 0, hasher: RandomState::new() }
    }

    /// The first entity with this name, as `existing` finds it.
    fn find(&mut self, world: &World, name: &str) -> Option<EntityId> {
        let level = match self.parent {
            Some(parent) => world.children_of(parent)?,
            None => world.roots(),
        };
        if name.is_empty() || level.len() <= Self::FEW {
            return existing(world, self.parent, name);
        }
        if level.len() < self.seen {
            self.names.clear();
            self.seen = 0;
        }
        for id in &level[self.seen..] {
            if let Some(entity) = world.entity(*id) {
                self.names.entry(self.hasher.hash_one(entity.name.as_str())).or_insert(*id);
            }
        }
        self.seen = level.len();
        let id = *self.names.get(&self.hasher.hash_one(name))?;
        // Another name with the same hash, or an entity that is gone.
        if world.entity(id).is_some_and(|entity| entity.name == name) { Some(id) } else { existing(world, self.parent, name) }
    }
}

/// With `level` an entity of the same name there is updated, without it a new one is made in any case.
fn spawn(
    world: &mut World,
    parent: Option<EntityId>,
    spec: &EntitySpec,
    registry: &Registry,
    ctx: &mut SpawnContext<'_>,
    level: Option<&mut Level>,
    report: &mut SpawnReport,
) -> EntityId {
    let merge = level.is_some();
    let found = level.and_then(|level| level.find(world, &spec.name));
    let created = found.is_none();
    let id = match found {
        Some(id) => {
            report.merged += 1;
            id
        }
        None => {
            report.spawned += 1;
            match parent {
                Some(parent) => world
                    .spawn_child(parent, spec.name.clone())
                    .unwrap_or_else(|_| world.spawn(spec.name.clone())),
                None => world.spawn(spec.name.clone()),
            }
        }
    };
    if let Some(entity) = world.entity_mut(id) {
        entity.enabled = spec.enabled;
        if !spec.tag.is_empty() {
            entity.tag.clone_from(&spec.tag);
        }
        if let Some(transform) = &spec.transform {
            transform.apply(entity.transform_mut());
        }
    }
    if let Some(transform) = &spec.transform3d {
        transform.apply(world, id);
    }
    let nonspatial = spec.property(NONSPATIAL_PROPERTY).and_then(Value::as_bool) == Some(true);
    let authored;
    let entity_properties = if nonspatial {
        world.set_spatial(id, Spatial::None);
        authored = spec.properties.iter().filter(|(name, _)| name != NONSPATIAL_PROPERTY)
            .cloned().collect::<Vec<_>>();
        authored.as_slice()
    } else {
        spec.properties.as_slice()
    };
    if !created {
        world.set_entity_enabled(id, spec.enabled);
    }
    // C# sets the layer only when the document gives a non-zero one, so a reload of an entity
    // whose block has no layer keeps the layer it has.
    let layer = match &spec.layer_name {
        None => spec.layer,
        Some(name) => registry.layer_number(name).map_or_else(
            |message| {
                report.failures.push((spec.name.clone(), "layer".into(), message));
                0
            },
            |number| number as i32,
        ),
    };
    if layer != 0 {
        match world.get_mut::<EntityLayer>(id) {
            Some(kept) => kept.0 = layer,
            None => {
                world.add(id, EntityLayer(layer));
            }
        }
    }
    ctx.set_entity_layer(world.get::<EntityLayer>(id).map_or(0, |layer| layer.0));
    if created {
        // A preset with an explicit body describes one body. Explicit fields
        // override entity defaults without duplicating a second simulation link.
        let body = if ["PhysicsBody2D", "RigidBody2D"]
            .iter()
            .any(|name| spec.type_name.eq_ignore_ascii_case(name))
        {
            spec.components.iter().position(|c| {
                registry.resolve_component(&c.type_name).ok() == Some(super::PHYSICS_BODY)
            })
        } else {
            None
        };
        if !spec.type_name.is_empty() {
            let mut merged;
            let properties = if let Some(index) = body {
                let explicit = &spec.components[index].properties;
                merged = entity_properties
                    .iter()
                    .filter(|(key, _)| !explicit.iter().any(|(k, _)| key.eq_ignore_ascii_case(k)))
                    .cloned()
                    .collect::<Vec<_>>();
                merged.extend_from_slice(explicit);
                &merged
            } else {
                entity_properties
            };
            registry.make_entity(world, id, ctx, &spec.type_name, properties, report);
        }
        for (index, component) in spec.components.iter().enumerate() {
            if Some(index) == body {
                continue;
            }
            registry.add_component(
                world,
                id,
                ctx,
                &component.type_name,
                &component.properties,
                report,
            );
            super::names::record(world, id, registry, component);
        }
    } else {
        // Scene reload/merge updates existing preset and explicit components in place and adds
        // missing explicit components (matching C# HidlScene.LoadInto).
        if !spec.type_name.is_empty() && !entity_properties.is_empty() {
            registry.update_entity(world, id, ctx, &spec.type_name, entity_properties, report);
        }
        for component in &spec.components {
            registry.update_or_add_component(
                world,
                id,
                ctx,
                &component.type_name,
                &component.properties,
                report,
            );
            super::names::record(world, id, registry, component);
        }
    }
    let mut level = merge.then(|| Level::new(Some(id)));
    for child in &spec.children {
        spawn(world, Some(id), child, registry, ctx, level.as_mut(), report);
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_with_many_side_by_side_updates_them_by_name() {
        let registry = Registry::standard();
        let scene = |at: u32| {
            let line = |i| format!("entity E{i} {{ at: ({at}, 0), entity Part {{ at: ({i}, 0) }} }}\n");
            SceneSpec::parse(&format!("scene 2d\n{}", (0..50).map(line).collect::<String>())).unwrap()
        };
        let mut world = World::new();
        // One that was there before, and a second of the same name, which nothing touches.
        let first = world.spawn("E40");
        let second = world.spawn("E40");
        let report = scene(1).apply(&mut world, &registry);
        assert_eq!((report.spawned, report.merged), (99, 1));
        assert_eq!(world.roots().len(), 51);
        let report = scene(2).apply(&mut world, &registry);
        assert_eq!((report.spawned, report.merged), (0, 100));
        let place = |id| world.entity(id).unwrap().transform().position.x;
        assert_eq!((place(first), place(second)), (2.0, 0.0));
        assert_eq!(world.children_of(first).map(<[_]>::len), Some(1));
        // An entity that went away is made again, and the others are still found.
        world.destroy(first);
        world.destroy(second);
        let report = scene(3).apply(&mut world, &registry);
        assert_eq!((report.spawned, report.merged), (2, 98));
    }
}
