use std::collections::BTreeMap;

use glam::Vec2;
use horizon_camera::{ActiveCamera2D, Camera2D};
use horizon_scene::{Entity, EntityId, Spatial, World};
#[cfg(feature = "assets")]
use horizon_scene::Transform2D;

use super::{
    GameEngine, Msg,
    bridge::json::{Map, Value, json},
};
use crate::scene2d::{EditedByHand, EditorCamera2D, Pick, Pick2D};

#[derive(Default)]
pub(super) struct Authoring {
    scene_generation: Option<u64>,
    baseline: BTreeMap<EntityId, Seen>,
    #[cfg(feature = "assets")]
    registry: Option<crate::assets2d::Registry>,
    /// Lends the registry the game itself makes its entities with, which knows its scripts and the names of its layers.
    #[cfg(feature = "assets")]
    pub(super) of_the_game: Option<LendRegistry>,
}

#[cfg(feature = "assets")]
pub(super) type LendRegistry = Box<dyn Fn(&mut dyn FnMut(&crate::assets2d::Registry))>;

/// The entities an editor has put into the running scene, and the names that lead to each from the root down. The
/// game knows only those its scene began with.
#[derive(Default)]
pub struct AddedToScene(pub BTreeMap<EntityId, String>);

/// An entity as it was when the scene began.
struct Seen {
    name: String,
    enabled: bool,
    tags: Vec<String>,
    parent: Option<EntityId>,
    spatial: Spatial,
    #[cfg(feature = "assets")]
    components: crate::assets2d::Remembered,
}

fn wire_id(id: EntityId) -> u64 {
    (u64::from(id.generation()) << 32) | id.index() as u64
}

fn resolve(world: &World, id: u64) -> Result<EntityId, String> {
    world
        .iter()
        .find_map(|(candidate, _)| (wire_id(candidate) == id).then_some(candidate))
        .ok_or_else(|| format!("unknown entity {id}"))
}

/// The entity that `names` leads to, from the root of the scene down. `Lamp#1` is the second of two with one name.
#[cfg(feature = "assets")]
fn at_path(world: &World, names: &[String]) -> Option<EntityId> {
    let mut found = None;
    for name in names {
        let level: &[EntityId] = match found {
            Some(parent) => world.children_of(parent)?,
            None => world.roots(),
        };
        let named = |name: &str, nth: usize| {
            let named = |id: &EntityId| world.entity(*id).is_some_and(|entity| entity.name == name);
            level.iter().copied().filter(named).nth(nth)
        };
        let numbered = || {
            let (name, nth) = name.rsplit_once('#')?;
            named(name, nth.parse().ok()?)
        };
        found = Some(named(name, 0).or_else(numbered)?);
    }
    found
}

/// All that is in an entity, itself first.
#[cfg(feature = "assets")]
fn all_in(world: &World, id: EntityId) -> Vec<EntityId> {
    let mut all = vec![id];
    let mut at = 0;
    while at < all.len() {
        all.extend_from_slice(world.children_of(all[at]).unwrap_or_default());
        at += 1;
    }
    all
}

/// The names that lead to an entity from the root of the scene down.
#[cfg(feature = "assets")]
fn path_of(world: &World, id: EntityId) -> String {
    let above = std::iter::successors(Some(id), |id| world.parent_of(*id).flatten());
    let mut names: Vec<_> = above.filter_map(|id| Some(world.entity(id)?.name.as_str())).collect();
    names.reverse();
    names.join("/")
}

/// Sets what a scene file says of an entity itself.
#[cfg(feature = "assets")]
fn set_entity(
    registry: &crate::assets2d::Registry,
    world: &mut World,
    id: EntityId,
    fields: &[(String, horizon_hidl::Value)],
) -> Result<(), String> {
    use horizon_hidl::Value as Hidl;
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("enabled" | "visible", Hidl::Bool(on)) => _ = world.set_entity_enabled(id, *on),
            ("tags", Hidl::Array(tags)) => {
                let tags = tags.iter().map(|tag| tag.as_str().map(str::to_owned)).collect::<Option<_>>();
                world.entity_mut(id).ok_or("unknown entity")?.tags = tags.ok_or("a tag must be a name")?;
            }
            ("layer", layer) => {
                let layer = match layer {
                    Hidl::Number(number) => *number as i32,
                    Hidl::String(name) => registry.layer_number(name)? as i32,
                    _ => return Err("a layer must be a layer name of the project or a number".into()),
                };
                match world.get_mut::<crate::assets2d::EntityLayer>(id) {
                    Some(kept) => kept.0 = layer,
                    None => _ = world.add(id, crate::assets2d::EntityLayer(layer)),
                }
            }
            _ => return Err(format!("an entity has no property {key} that accepts this value")),
        }
    }
    Ok(())
}

#[cfg(feature = "assets")]
fn is_transform(component: &str) -> bool {
    ["Transform2D", "Transform3D"].iter().any(|name| component.eq_ignore_ascii_case(name))
}

/// Sets `fields`, as a scene file has them, on one component of `id`, which is added when the
/// entity does not have it. `Material3D#1` is the second `Material3D` of an entity that has several.
#[cfg(feature = "assets")]
fn set_component(
    registry: &crate::assets2d::Registry,
    world: &mut World,
    id: EntityId,
    component: &str,
    fields: &str,
) -> Result<(), String> {
    use crate::assets2d::{ComponentNames, SceneAssets, SpawnContext, SpawnReport};
    let fields = crate::assets2d::parse_fields(fields)?;
    if component == "Entity" {
        return set_entity(registry, world, id, &fields);
    }
    if is_transform(component) {
        let mut pose = world.spatial(id).ok_or("unknown entity")?;
        // One that the bridge has just made is neither flat nor solid yet.
        let is_new = world.entity(id).is_some_and(|entity| entity.component_ids().next().is_none())
            && matches!(pose, Spatial::D2(at) if at == Transform2D::default());
        if is_new {
            pose = Spatial::None;
        }
        world.set_spatial(id, crate::assets2d::set_pose(pose, component, &fields)?);
        return Ok(());
    }
    let type_name = world
        .get::<ComponentNames>(id)
        .and_then(|names| names.type_of(component))
        .unwrap_or(component)
        .to_owned();
    let assets = SceneAssets::of(world).cloned();
    let mut ctx = SpawnContext::new(assets.as_ref());
    let mut report = SpawnReport::default();
    match type_name.split_once('#') {
        Some((type_name, nth)) => {
            let nth = nth.parse().map_err(|_| format!("{type_name} contains a value that isn't a number"))?;
            if nth < registry.count_components(world, id, type_name) {
                return fields
                    .iter()
                    .try_for_each(|(key, value)| registry.set_property_of(world, id, type_name, nth, key, value));
            }
            registry.add_component(world, id, &mut ctx, type_name, &fields, &mut report);
        }
        None => registry.update_or_add_component(world, id, &mut ctx, &type_name, &fields, &mut report),
    }
    said(&report)
}

/// What a report complains of, as an error.
#[cfg(feature = "assets")]
fn said(report: &crate::assets2d::SpawnReport) -> Result<(), String> {
    if report.is_clean() {
        return Ok(());
    }
    let unknown = report.unknown_components.iter().map(|name| format!("unknown component {name}"));
    let properties = report.unknown_properties.iter().map(|name| format!("unknown property {name}"));
    let failures = report.failures.iter().map(|(entity, what, why)| format!("{entity}: {what}: {why}"));
    Err(unknown.chain(properties).chain(failures).collect::<Vec<_>>().join("; "))
}

#[cfg(feature = "assets")]
fn property_json(value: &horizon_hidl::Value) -> Value {
    use horizon_hidl::Value as Hidl;
    match value {
        Hidl::Null | Hidl::Function(_) => Value::Null,
        Hidl::Bool(value) => json!(value),
        Hidl::Number(value) | Hidl::Measure(value, _) => json!(value),
        Hidl::Vector(value) => json!(value),
        Hidl::String(value) => json!(value),
        Hidl::Array(values) => Value::Array(values.iter().map(property_json).collect()),
        Hidl::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), property_json(value)))
                .collect(),
        ),
    }
}

fn flat_json(spatial: Spatial) -> Value {
    let Spatial::D2(local) = spatial else { return Value::Null };
    json!({
        "position": local.position.to_array(),
        "rotation": local.rotation,
        "scale": local.scale.to_array(),
        "size": local.size.to_array(),
        "zOffset": local.z_offset,
        "origin": format!("{:?}", local.origin),
        "inheritParent": local.inherit_parent,
    })
}

fn solid_json(spatial: Spatial) -> Option<Value> {
    let Spatial::D3(local) = spatial else { return None };
    Some(json!({
        "position": local.position.to_array(),
        "rotation": local.euler().to_array(),
        "scale": local.scale.to_array(),
    }))
}

impl Authoring {
    fn see(&self, world: &World) -> BTreeMap<EntityId, Seen> {
        world.iter().map(|(id, entity)| (id, self.see_one(world, id, entity))).collect()
    }

    fn see_one(&self, _world: &World, _id: EntityId, entity: &Entity) -> Seen {
        Seen {
            name: entity.name.clone(),
            enabled: entity.enabled,
            tags: entity.tags.clone(),
            parent: entity.parent(),
            spatial: entity.spatial(),
            #[cfg(feature = "assets")]
            components: self.registry.as_ref().map(|r| r.remember(_world, _id)).unwrap_or_default(),
        }
    }

    /// Does something with the registry the game makes its entities with, or the engine's own if it has lent none.
    #[cfg(feature = "assets")]
    fn with_registry<T>(&self, work: impl FnOnce(&crate::assets2d::Registry) -> T) -> Result<T, String> {
        let (mut work, mut done) = (Some(work), None);
        let mut run = |registry: &crate::assets2d::Registry| done = work.take().map(|work| work(registry));
        match (&self.of_the_game, &self.registry) {
            (Some(lend), _) => lend(&mut run),
            (None, Some(registry)) => run(registry),
            (None, None) => {}
        }
        done.ok_or_else(|| "no active scene".into())
    }

    /// Puts the entities of a small scene under the one `parent` leads to.
    #[cfg(feature = "assets")]
    fn add_to_scene(&mut self, world: &mut World, parent: &[String], path: &str, source: &str) -> Result<(), String> {
        use crate::assets2d::{SceneAssets, SceneSpec};
        let under = match parent {
            [] => None,
            names => Some(at_path(world, names).ok_or_else(|| format!("unknown entity {}", names.join("/")))?),
        };
        let assets = SceneAssets::of(world).cloned();
        let spec = match &assets {
            Some(assets) => assets.scene_from_text(path, source).map_err(|error| error.to_string())?,
            None => SceneSpec::parse(source).map_err(|error| error.to_string())?,
        };
        let (made, report) =
            self.with_registry(|registry| spec.add_under(world, under, registry, assets.as_ref()))?;
        let made: Vec<_> = made.into_iter().flat_map(|id| all_in(world, id)).collect();
        for id in made {
            let path = path_of(world, id);
            world.resources.get_or_default::<AddedToScene>().0.insert(id, path);
            // It is what the scene says, so from here on only what the game makes of it is a change.
            if let Some(entity) = world.entity(id) {
                let seen = self.see_one(world, id, entity);
                self.baseline.insert(id, seen);
            }
        }
        said(&report)
    }

    /// What of an entity is another than it was, or all of it. `None` if nothing is.
    fn properties(&self, world: &World, id: EntityId, was: Option<&Seen>) -> Option<Value> {
        let entity = world.entity(id)?;
        let mut out = Map::new();
        let mut set = |key: &str, value: Value| _ = out.insert(key.to_owned(), value);
        if was.is_none_or(|was| was.name != entity.name) {
            set("name", json!(entity.name));
        }
        if was.is_none_or(|was| was.enabled != entity.enabled) {
            set("enabled", json!(entity.enabled));
        }
        if was.is_none_or(|was| was.tags != entity.tags) {
            set("tags", json!(entity.tags));
        }
        if was.is_none_or(|was| was.parent != entity.parent()) {
            set("parent", json!(entity.parent().map(wire_id)));
        }
        let spatial = entity.spatial();
        if was.is_none_or(|was| was.spatial != spatial) {
            // What was flat and is solid now has no flat pose any more, and that is said.
            let solid = solid_json(spatial);
            if solid.is_none() || was.is_none_or(|was| matches!(was.spatial, Spatial::D2(_))) {
                set("transform2D", flat_json(spatial));
            }
            if let Some(solid) = solid {
                set("transform3D", solid);
            }
        }
        #[cfg(feature = "assets")]
        if let Some(registry) = &self.registry
            && was.is_none_or(|was| !registry.is_as_remembered(world, id, &was.components))
        {
            let one = |component: crate::assets2d::ComponentSpec| {
                let fields = component.properties.iter().map(|(key, value)| (key.clone(), property_json(value)));
                json!({"type": component.type_name, "properties": Value::Object(fields.collect())})
            };
            let (components, _) = registry.read_components(world, id);
            set("components", components.into_iter().map(one).collect());
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }

    /// Everything that is another than when the scene began. Asked ten times a second, also in scenes of thousands of
    /// entities, so only what changed is written down.
    fn changes(&self, world: &World) -> Msg {
        let mut changes = Vec::new();
        for (id, _) in world.iter() {
            let was = self.baseline.get(&id);
            if let Some(properties) = self.properties(world, id, was) {
                let kind = if was.is_some() { "modified" } else { "spawned" };
                changes.push(json!({"entityId": wire_id(id), "kind": kind, "properties": properties}));
            }
        }
        for id in self.baseline.keys().filter(|id| world.entity(**id).is_none()) {
            changes.push(json!({"entityId": wire_id(*id), "kind": "destroyed"}));
        }
        Msg::RuntimeChanges { changes: Value::Array(changes) }
    }

    pub(super) fn observe(&mut self, engine: &GameEngine) {
        if let Some(world) = engine.scenes.world()
            && self.scene_generation != Some(engine.scenes.generation)
        {
            #[cfg(feature = "assets")]
            self.registry
                .get_or_insert_with(crate::assets2d::Registry::standard);
            self.baseline = self.see(world);
            self.scene_generation = Some(engine.scenes.generation);
        }
    }

    pub(super) fn handle(&mut self, engine: &mut GameEngine, message: Msg) -> Option<Msg> {
        let edits = !matches!(
            message,
            Msg::SetEditorCamera { .. } | Msg::PickAt { .. } | Msg::PickRect { .. } | Msg::GetRuntimeChanges
        );
        let result = self.apply(engine, message);
        if edits && let Some(world) = engine.scenes.world_mut() {
            world.resources.insert(EditedByHand);
        }
        match result {
            Ok(reply) => reply,
            Err(message) => Some(Msg::Error {
                message,
                stack: None,
            }),
        }
    }

    fn apply(&mut self, engine: &mut GameEngine, message: Msg) -> Result<Option<Msg>, String> {
        let viewport = engine.viewport();
        let world = engine.scenes.world_mut().ok_or("no active scene")?;
        let reply = match message {
            Msg::SetEditorCamera {
                enabled,
                position,
                zoom,
            } => {
                if enabled {
                    let position = Vec2::from_array(position);
                    if !position.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
                        return Err("invalid editor camera pose".into());
                    }
                    world.resources.insert(EditorCamera2D { position, zoom });
                } else {
                    world.resources.remove::<EditorCamera2D>();
                }
                None
            }
            Msg::PickAt { x, y } => {
                let picker =
                    Pick2D::extract(world, camera(world, viewport.size()).transform(viewport));
                Some(Msg::PickResult {
                    entity_ids: picker
                        .pick_point(Vec2::new(x, y))
                        .into_iter()
                        .map(wire_id)
                        .collect(),
                })
            }
            Msg::PickRect { rect: [x, y, w, h] } => {
                let picker =
                    Pick2D::extract(world, camera(world, viewport.size()).transform(viewport));
                let rectangle =
                    horizon_core::Rect::from_corners(Vec2::new(x, y), Vec2::new(x + w, y + h));
                Some(Msg::PickResult {
                    entity_ids: picker
                        .pick_rect(rectangle)
                        .into_iter()
                        .map(wire_id)
                        .collect(),
                })
            }
            Msg::SetTransform2D {
                entity_id,
                position,
                rotation,
                scale,
            } => {
                let id = resolve(world, entity_id)?;
                let position = Vec2::from_array(position);
                let scale = Vec2::from_array(scale);
                if !position.is_finite() || !scale.is_finite() || !rotation.is_finite() {
                    return Err("invalid entity pose".into());
                }
                if world.entity(id).unwrap().transform3d().is_some() {
                    return Err("a 3D entity has no 2D pose".into());
                }
                let mut pose = *world.entity(id).unwrap().transform();
                pose.position = position;
                pose.rotation = rotation;
                pose.scale = scale;
                pose.snap();
                world.set_spatial(id, Spatial::D2(pose));
                None
            }
            #[cfg(feature = "assets")]
            Msg::SetComponent {
                entity,
                component,
                fields,
            } => {
                let id = at_path(world, &entity)
                    .ok_or_else(|| format!("unknown entity {}", entity.join("/")))?;
                self.with_registry(|registry| set_component(registry, world, id, &component, &fields))??;
                let registry = self.registry.as_ref().ok_or("no active scene")?;
                // It is what the scene says now, so from here on only what the game makes of it is a change.
                if let Some(was) = self.baseline.get_mut(&id) {
                    if is_transform(&component) {
                        let fields = crate::assets2d::parse_fields(&fields)?;
                        was.spatial = crate::assets2d::set_pose(was.spatial, &component, &fields)?;
                    } else {
                        was.components = registry.remember(world, id);
                    }
                    if component == "Entity"
                        && let Some(entity) = world.entity(id)
                    {
                        (was.enabled, was.tags) = (entity.enabled, entity.tags.clone());
                    }
                }
                None
            }
            #[cfg(feature = "assets")]
            Msg::RemoveComponent { entity, component } => {
                let id = at_path(world, &entity)
                    .ok_or_else(|| format!("unknown entity {}", entity.join("/")))?;
                let (kind, nth) = component.split_once('#').unwrap_or((&component, "0"));
                let nth = nth.parse().map_err(|_| format!("{component} contains a value that isn't a number"))?;
                let found = self.with_registry(|registry| registry.components_of(world, id, kind).nth(nth))?;
                world.remove(found.ok_or_else(|| format!("{} has no {component}", entity.join("/")))?);
                if let (Some(registry), Some(was)) = (&self.registry, self.baseline.get_mut(&id)) {
                    was.components = registry.remember(world, id);
                }
                None
            }
            #[cfg(feature = "assets")]
            Msg::AddToScene { parent, path, source } => {
                self.add_to_scene(world, &parent, &path, &source)?;
                None
            }
            #[cfg(feature = "assets")]
            Msg::RemoveFromScene { entity } => {
                // The game may have taken it away itself.
                if let Some(id) = at_path(world, &entity) {
                    for gone in all_in(world, id) {
                        self.baseline.remove(&gone);
                    }
                    world.destroy(id);
                }
                None
            }
            Msg::SpawnEntity { name, parent } => {
                let parent = parent.map(|id| resolve(world, id)).transpose()?;
                let id = match parent {
                    Some(parent) => world
                        .spawn_child(parent, name)
                        .map_err(|e| format!("{e:?}"))?,
                    None => world.spawn(name),
                };
                Some(Msg::EntitySpawned {
                    entity_id: wire_id(id),
                })
            }
            Msg::DestroyEntity { entity_id } => {
                let id = resolve(world, entity_id)?;
                world.destroy(id);
                None
            }
            Msg::ReparentEntity {
                entity_id,
                new_parent,
                keep_world,
            } => {
                let id = resolve(world, entity_id)?;
                let new_parent = new_parent.map(|id| resolve(world, id)).transpose()?;
                let entity = world.entity(id).unwrap();
                if entity.parent() == new_parent {
                    return Ok(None);
                }
                if keep_world && entity.transform3d().is_some() {
                    let pose = world
                        .world_matrix(id)
                        .and_then(|matrix| world.local_pose_under(new_parent, matrix))
                        .ok_or("can't preserve the world pose: the parent has a scale of 0 or is sheared")?;
                    world.set_parent(id, new_parent).map_err(|error| format!("{error:?}"))?;
                    world.set_spatial(id, Spatial::D3(pose));
                    engine.scenes.commands.request_frame();
                    return Ok(None);
                }
                let preserve = keep_world && entity.transform().inherit_parent;
                let new_pose = if preserve {
                    let mut pose = world.transform(id).unwrap();
                    if let Some(parent) = new_parent.and_then(|id| world.transform(id)) {
                        if parent.scale.abs().min_element() <= 1e-6 {
                            return Err("can't preserve the world pose: the parent transform isn't invertible".into());
                        }
                        pose.position = parent.inverse_transform_point(pose.position);
                        pose.rotation -= parent.rotation;
                        pose.scale /= parent.scale;
                    }
                    pose.snap();
                    Some(pose)
                } else {
                    None
                };
                world
                    .set_parent(id, new_parent)
                    .map_err(|error| format!("{error:?}"))?;
                if let Some(pose) = new_pose {
                    world.set_spatial(id, Spatial::D2(pose));
                }
                None
            }
            Msg::GetRuntimeChanges => {
                return Ok(Some(self.changes(world)));
            }
            _ => return Ok(None),
        };
        engine.scenes.commands.request_frame();
        Ok(reply)
    }
}

fn camera(world: &World, size: Vec2) -> Camera2D {
    let default = Camera2D::new(size);
    if let Some(editor) = world.resources.get::<EditorCamera2D>() {
        return editor.apply_to(default);
    }
    ActiveCamera2D::shown(world).map_or(default, |active| active.camera)
}

#[cfg(all(test, feature = "assets"))]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn the_pose_of_a_3d_entity_is_reported_and_set_in_3d() {
        let mut world = World::new();
        let solid = world.spawn("solid");
        let flat = world.spawn("flat");
        world.set_spatial(solid, Spatial::D3(horizon_scene::Transform3D::at(Vec3::Y)));
        let registry = crate::assets2d::Registry::standard();
        let mut set = |id, component, fields| set_component(&registry, &mut world, id, component, fields);
        set(solid, "Transform3D", "rotation: (0, 90, 0)").unwrap();
        set(flat, "Transform2D", "position: (1, 2)").unwrap();
        // The wrong kind of pose is refused, and takes nothing away.
        assert!(set(solid, "Transform2D", "position: (1, 2)").is_err());
        assert!(set(flat, "Transform3D", "position: (1, 2, 3)").is_err());

        let whole = |id| Authoring::default().properties(&world, id, None).unwrap();
        let (solid, flat) = (whole(solid), whole(flat));
        assert_eq!(solid["transform2D"], Value::Null);
        assert_eq!(solid["transform3D"]["position"], json!([0.0, 1.0, 0.0]));
        assert!((solid["transform3D"]["rotation"][1].as_f64().unwrap() - 90.0).abs() < 1e-3);
        assert_eq!(flat["transform2D"]["position"], json!([1.0, 2.0]));
        assert!(flat.get("transform3D").is_none(), "a 2D entity is reported as it always was");
    }

    #[cfg(feature = "nanite")]
    #[test]
    fn an_edit_reaches_everything_a_3d_entity_is_made_of() {
        use crate::components3d::{Material3D, OmniLight3D};
        let mut world = World::new();
        let registry = crate::assets2d::Registry::standard();
        // As the bridge makes one for an entity that is new in the scene.
        let id = world.spawn("lamp");
        let mut set = |component, fields| set_component(&registry, &mut world, id, component, fields);
        set("Transform3D", "position: (1, 2, 3)\nscale: (2, 2, 2)").unwrap();
        set("OmniLight3D", "range: 7").unwrap();
        set("OmniLight3D", "intensity: 90\ncolor: 0xFF0000").unwrap();
        // The second material is the second one, before and after it is there.
        set("Material3D", "slot: \"Wood\"").unwrap();
        set("Material3D#1", "slot: \"Iron\"").unwrap();
        set("Material3D#1", "metallic: 1\nroughness: 0.2").unwrap();
        assert!(set("Material3D#1", "shine: 1").is_err());
        assert!(set("Material3D#x", "metallic: 1").is_err());

        let Some(Spatial::D3(pose)) = world.spatial(id) else { panic!("it is a 3D one now") };
        assert_eq!((pose.position, pose.scale), (Vec3::new(1.0, 2.0, 3.0), Vec3::splat(2.0)));
        let lamp = world.get::<OmniLight3D>(id).unwrap();
        assert_eq!((lamp.range, lamp.intensity, lamp.color.g), (7.0, 90.0, 0.0));
        let seen: Vec<_> = world.entity(id).unwrap().components::<Material3D>().collect();
        let short: Vec<_> = seen.iter().map(|m| (m.slot.as_str(), m.metallic, m.roughness)).collect();
        let plain = Material3D::default();
        assert_eq!(short, [("Wood", plain.metallic, plain.roughness), ("Iron", 1.0, 0.2)]);
    }

    #[test]
    fn only_what_changed_is_reported() {
        let mut world = World::new();
        let ids: Vec<_> = (0..3).map(|i| world.spawn(format!("e{i}"))).collect();
        world.set_spatial(ids[0], Spatial::D3(horizon_scene::Transform3D::at(Vec3::Y)));
        let registry = crate::assets2d::Registry::standard();
        set_component(&registry, &mut world, ids[1], "Light2D", "range: 50").unwrap();
        let mut authoring = Authoring { registry: Some(registry), ..Authoring::default() };
        authoring.baseline = authoring.see(&world);
        let told = |authoring: &Authoring, world: &World| match authoring.changes(world) {
            Msg::RuntimeChanges { changes: Value::Array(changes) } => changes,
            other => panic!("{other:?}"),
        };
        assert!(told(&authoring, &world).is_empty());

        world.set_spatial(ids[0], Spatial::D3(horizon_scene::Transform3D::at(Vec3::X)));
        set_component(authoring.registry.as_ref().unwrap(), &mut world, ids[1], "Light2D", "range: 70").unwrap();
        world.destroy(ids[2]);
        let new = world.spawn("spark");
        let changes = told(&authoring, &world);
        let of = |id| changes.iter().find(|change| change["entityId"] == wire_id(id)).unwrap();
        assert_eq!(changes.len(), 4);
        assert_eq!(of(ids[0])["properties"], json!({"transform3D": {
            "position": [1.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0],
        }}));
        assert_eq!(of(ids[1])["properties"].as_object().unwrap().len(), 1);
        let light = &of(ids[1])["properties"]["components"][0];
        assert!(light["properties"].as_object().unwrap().values().any(|value| *value == 70.0), "{light}");
        assert_eq!(of(ids[2])["kind"], "destroyed");
        assert_eq!((&of(new)["kind"], &of(new)["properties"]["name"]), (&json!("spawned"), &json!("spark")));
    }

    /// What Hex asks of a running game ten times a second.
    #[cfg(feature = "nanite")]
    #[ignore = "a measurement"]
    #[test]
    fn what_asking_a_large_scene_costs() {
        let mut world = World::new();
        let registry = crate::assets2d::Registry::standard();
        for i in 0..2_600 {
            let id = world.spawn(format!("part {i}"));
            let mut set = |component, fields| set_component(&registry, &mut world, id, component, fields).unwrap();
            set("Transform3D", "position: (1, 2, 3)");
            set("Mesh3D", "asset: \"a.glb\"");
            set("Material3D", "roughness: 0.4");
            set("Collider3D", "shape: mesh");
        }
        let mut authoring = Authoring { registry: Some(registry), ..Authoring::default() };
        let began = std::time::Instant::now();
        authoring.baseline = authoring.see(&world);
        println!("the scene begins {:?}", began.elapsed());
        let began = std::time::Instant::now();
        for _ in 0..20 {
            assert!(matches!(authoring.changes(&world), Msg::RuntimeChanges { changes: Value::Array(c) } if c.is_empty()));
        }
        println!("asked once {:?}", began.elapsed() / 20);
    }
}
