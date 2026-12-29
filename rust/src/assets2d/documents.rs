//! What `.scene.hor` and `.prefab.hor` documents say, spawned into a [`World`].
//!
//! [`DocumentV2`](super::DocumentV2) reads the text. Rust components are plain types, so what the
//! type of a component means is decided by a [`Registry`] of factories the game fills in; a name
//! nothing is registered for is reported, not guessed at.

use std::{borrow::Cow, collections::HashMap, hash::{BuildHasher, RandomState}};

use glam::{Vec2, Vec3};
use horizon_core::{Color, Origin};
use horizon_hidl::Value;
use horizon_scene::{Component, EntityId, Spatial, Transform2D, Transform3D, World};

use super::props::{read_color, read_vec3};
use super::registry::{Registry, SpawnContext};
use super::scope::SceneAssets;

/// How deep an entity tree may nest, and how many entities one document may hold.
pub(super) const MAX_DEPTH: usize = 64;
pub(super) const MAX_ENTITIES: usize = 100_000;

/// The `scene_type` of a `scene 3d`.
pub(super) const SCENE_3D: &str = "Scene3D";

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

/// When an entity of a large 3D scene is in memory, `loading` in a document. Scenes of up to 1 km are always loaded whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Loading {
    /// The engine decides: what only stands there is loaded near the camera, all else always.
    #[default]
    Auto,
    Always,
    /// With the cell it is in, unless something needs it everywhere.
    Near,
}

impl Loading {
    pub const NAMES: [(&str, Self); 3] = [("auto", Self::Auto), ("always", Self::Always), ("near", Self::Near)];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize].0
    }

    pub fn of_name(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(known, _)| *known == name).map(|(_, loading)| *loading)
    }
}

/// Keeps the [`Loading`] of an entity that has another one than `auto`, so that a captured scene has it again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntityLoading(pub Loading);

impl Component for EntityLoading {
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
    pub inherit_parent: Option<bool>,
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
            inherit_parent: None,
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
        if let Some(inherit_parent) = self.inherit_parent {
            transform.inherit_parent = inherit_parent;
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
                "position" => &mut spec.position,
                "rotation" => &mut spec.rotation,
                "scale" => &mut spec.scale,
                "size" => return Err("a 3D entity has no 'size'. Set it on the block or collider".into()),
                _ => return Err(format!("a 3D entity has no '{name}'")),
            };
            let numbers = read_vec3(value).map_err(|error| format!("'{name}': {error}"))?;
            if !numbers.is_finite() {
                return Err(format!("'{name}' isn't finite"));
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
    use super::props::{read_angle, read_bool, read_float, read_vec2};
    for (name, value) in fields {
        match name.as_str() {
            "position" => pose.position = read_vec2(value)?,
            "rotation" => pose.rotation = read_angle(value)?,
            "scale" => pose.scale = read_vec2(value)?,
            "size" => pose.size = read_vec2(value)?,
            "z_offset" => pose.z_offset = read_float(value)?,
            "inherit_parent" => pose.inherit_parent = read_bool(value)?,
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
    /// Fields of a type the engine doesn't know whose value is a name in quotes, with what is wrong if it is one of
    /// the known names. Only the scripts can say whether it is.
    pub quoted: Vec<(String, String)>,
}

impl ComponentSpec {
    /// Its properties without the names in quotes that have to stand without them. Those are reported.
    fn plain_properties(&self, entity: &str, registry: &Registry, report: &mut SpawnReport) -> Cow<'_, [(String, Value)]> {
        let is_wrong = |field: &str| {
            let quoted = self.quoted.iter().find(|(name, _)| name == field);
            quoted.filter(|_| registry.takes_names(&self.type_name, field))
        };
        if !self.quoted.iter().any(|(field, _)| is_wrong(field).is_some()) {
            return Cow::Borrowed(&self.properties);
        }
        let mut kept = self.properties.clone();
        kept.retain(|(field, _)| {
            let wrong = is_wrong(field);
            if let Some((_, message)) = wrong {
                report.failures.push((entity.to_owned(), format!("{}.{field}", self.type_name), message.clone()));
            }
            wrong.is_none()
        });
        Cow::Owned(kept)
    }
}

/// One entity of a document and everything under it.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpec {
    pub name: String,
    pub tags: Vec<String>,
    /// The C# entity `layer`. Kept on the Rust entity as an [`EntityLayer`] component (when not
    /// zero), and the starting sorting layer of its renderers.
    pub layer: i32,
    /// The same by name, as the file has it. The [`Registry`] knows the number when the entity is made.
    pub layer_name: Option<String>,
    pub enabled: bool,
    pub transform: Option<TransformSpec>,
    /// Set on every entity of a 3D document that is somewhere, `None` in 2D.
    pub transform3d: Option<Transform3DSpec>,
    /// It is nowhere, as `spatial: none` says.
    pub nowhere: bool,
    /// Only in 3D.
    pub loading: Loading,
    /// Fields that an entity doesn't have. Spawning reports them.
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

    fn uses(&self, component: &str) -> bool {
        self.components.iter().any(|one| one.type_name == component) || self.children.iter().any(|child| child.uses(component))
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
    /// Go to each component of the root that knows them.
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

/// The names in a list, each once.
fn names(object: &[(String, Value)], key: &str) -> Result<Vec<String>, String> {
    let wrong = || format!("entity '{}': {key} must be a list of names from the project, such as [player, night]", text(object, "name"));
    let mut names = vec![];
    match field(object, key) {
        None => {}
        Some(Value::Array(given)) => {
            for name in given {
                let name = name.as_str().ok_or_else(wrong)?;
                if !names.iter().any(|known| known == name) {
                    names.push(name.to_owned());
                }
            }
        }
        Some(_) => return Err(wrong()),
    }
    Ok(names)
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
    use super::props::{read_angle, read_bool, read_float, read_text, read_vec2};
    let mut spec = TransformSpec::default();
    for (name, value) in object {
        let read = match name.as_str() {
            "position" => read_vec2(value).map(|v| spec.position = v),
            "rotation" => read_angle(value).map(|v| spec.rotation = v),
            "size" => read_vec2(value).map(|v| spec.size = v),
            "z_offset" => read_float(value).map(|v| spec.z_offset = v),
            "scale" => read_vec2(value).map(|v| spec.scale = Some(v)),
            "inherit_parent" => read_bool(value).map(|v| spec.inherit_parent = Some(v)),
            "origin" => read_text(value).and_then(|text| {
                let known = ORIGINS.iter().find(|(name, _)| *name == text);
                spec.origin = Some(known.ok_or_else(|| format!("'{text}' not found"))?.1);
                Ok(())
            }),
            _ => return Err(format!("a 2D entity has no '{name}'")),
        };
        read.map_err(|error| format!("'{name}': {error}"))?;
    }
    Ok(spec)
}

/// Whether `value` can be a part of the pose of an entity, for whoever knows where it is written.
pub(super) fn check_pose(name: &str, value: &Value, in_3d: bool) -> Result<(), String> {
    if !matches!(name, "position" | "rotation" | "size" | "scale" | "origin" | "z_offset" | "inherit_parent") {
        return Ok(());
    }
    let own = [(name.to_owned(), value.clone())];
    if in_3d { Transform3DSpec::parse(&own).map(drop) } else { parse_transform(&own).map(drop) }
}

impl EntitySpec {
    /// Reads an entity block. `budget` counts down the entities left so a hostile document
    /// cannot make an unbounded tree.
    pub(super) fn parse(value: &Value, depth: usize, budget: &mut usize) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("an entity must be an object".to_owned());
        };
        if depth > MAX_DEPTH {
            return Err(format!("entities are nested deeper than {MAX_DEPTH} levels"));
        }
        if *budget == 0 {
            return Err(format!("a document can have at most {MAX_ENTITIES} entities"));
        }
        *budget -= 1;
        let (layer, layer_name) = match field(object, "layer") {
            Some(Value::String(name)) => (0, Some(name.clone())),
            None | Some(Value::Number(_)) => (number(object, "layer", 0.0).round() as i32, None),
            Some(_) => {
                let name = text(object, "name");
                return Err(format!("entity '{name}': a layer must be a layer name of the project or a number"));
            }
        };
        let loading = match field(object, "loading") {
            None => Loading::Auto,
            Some(value) => value.as_str().and_then(Loading::of_name).ok_or_else(|| {
                format!("entity '{}': loading must be auto, always or near", text(object, "name"))
            })?,
        };
        let mut spec = Self {
            name: text(object, "name"),
            loading,
            tags: names(object, "tags")?,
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
            nowhere: field(object, "spatial").and_then(Value::as_str) == Some("none"),
            properties: properties(object, "properties"),
            components: Vec::new(),
            children: Vec::new(),
        };
        for item in field(object, "components")
            .and_then(Value::as_array)
            .unwrap_or_default()
        {
            if let Some(component) = item.as_object() {
                spec.components.push(ComponentSpec {
                    name: text(component, "name"),
                    type_name: text(component, "type"),
                    properties: properties(component, "properties"),
                    quoted: properties(component, "quoted")
                        .into_iter()
                        .filter_map(|(field, message)| Some((field, message.as_str()?.to_owned())))
                        .collect(),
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
    /// The layouts that its entities show, by the paths that stand in it.
    pub fn layouts(&self) -> Vec<String> {
        fn of(entity: &EntitySpec, shown: &mut Vec<String>) {
            let fields = entity.components.iter().flat_map(|component| &component.properties);
            shown.extend(fields.filter_map(|(_, value)| match value {
                Value::String(text) if text.ends_with(".layout.hor") => Some(text.to_string()),
                _ => None,
            }));
            entity.children.iter().for_each(|child| of(child, shown));
        }
        let mut shown = Vec::new();
        self.entities.iter().for_each(|entity| of(entity, &mut shown));
        shown
    }

    /// Whether the scene is a `scene 3d`.
    pub fn is_3d(&self) -> bool {
        self.scene_type == SCENE_3D || self.entities.iter().any(EntitySpec::has_3d)
    }

    /// Whether an entity of this document has the component. Those of prefabs aren't looked at.
    pub fn uses(&self, component: &str) -> bool {
        self.entities.iter().any(|entity| entity.uses(component))
    }

    pub fn entity_count(&self) -> usize {
        self.entities.iter().map(EntitySpec::count).sum()
    }

    /// The colour behind everything, `clear` in the scene's `settings`, which is written like every other colour.
    pub fn clear_color(&self) -> Result<Option<Color>, String> {
        let clear = self.properties.iter().find(|(name, _)| name == "clear");
        clear.map(|(_, value)| read_color(value).map_err(|error| format!("clear: {error}"))).transpose()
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
        for (key, value) in &overrides.properties {
            let mut routed = false;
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
    /// Component `type` names with nothing registered (the component is skipped).
    pub unknown_components: Vec<String>,
    /// Properties a registered type does not have, `entity: Type.Property`, and fields an entity does not have,
    /// `entity: field`.
    pub unknown_properties: Vec<String>,
    /// A property that could not be read, a type name that is ambiguous, an asset that did not
    /// load, a factory that returned an error: `(entity name, type or type.property, message)`.
    pub failures: Vec<(String, String, String)>,
}

impl SpawnReport {
    pub fn is_clean(&self) -> bool {
        self.unknown_components.is_empty()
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
        if !spec.tags.is_empty() {
            entity.tags.clone_from(&spec.tags);
        }
        if let Some(transform) = &spec.transform {
            transform.apply(entity.transform_mut());
        }
    }
    if let Some(transform) = &spec.transform3d {
        transform.apply(world, id);
    }
    if spec.nowhere {
        world.set_spatial(id, Spatial::None);
    }
    match world.get_mut::<EntityLoading>(id) {
        Some(kept) => kept.0 = spec.loading,
        None if spec.loading != Loading::Auto => _ = world.add(id, EntityLoading(spec.loading)),
        None => {}
    }
    report.unknown_properties.extend(spec.properties.iter().map(|(key, _)| format!("{}: {key}", spec.name)));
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
        for component in &spec.components {
            let properties = component.plain_properties(&spec.name, registry, report);
            registry.add_component(world, id, ctx, &component.type_name, &properties, report);
            super::names::record(world, id, registry, component);
        }
    } else {
        // Reading a scene again updates the components that are there and adds the ones that are missing.
        for component in &spec.components {
            let properties = component.plain_properties(&spec.name, registry, report);
            registry.update_or_add_component(world, id, ctx, &component.type_name, &properties, report);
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
            let line = |i| format!("entity E{i} {{ position: ({at}, 0), entity Part {{ position: ({i}, 0) }} }}\n");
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
