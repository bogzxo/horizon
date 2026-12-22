use std::collections::BTreeMap;

use glam::Vec2;
use horizon_camera::{ActiveCamera2D, Camera2D};
use horizon_scene::{EntityId, Spatial, World};

use super::{
    GameEngine, Msg,
    bridge::json::{Map, Value, json},
};
use crate::scene2d::{EditorCamera2D, Pick, Pick2D};

#[derive(Default)]
pub(super) struct Authoring {
    scene_generation: Option<u64>,
    baseline: BTreeMap<u64, Value>,
    #[cfg(feature = "assets")]
    registry: Option<crate::assets2d::Registry>,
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

/// The entity that `names` leads to, from the root of the scene down.
#[cfg(feature = "assets")]
fn at_path(world: &World, names: &[String]) -> Option<EntityId> {
    let mut found = None;
    for name in names {
        let level: &[EntityId] = match found {
            Some(parent) => world.children_of(parent)?,
            None => world.roots(),
        };
        let named = |id: &EntityId| world.entity(*id).is_some_and(|entity| entity.name == *name);
        found = Some(level.iter().copied().find(named)?);
    }
    found
}

/// Sets `fields`, as a scene file has them, on one component of `id`, which is added when the
/// entity does not have it.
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
    if ["Transform2D", "Transform3D"].iter().any(|name| component.eq_ignore_ascii_case(name)) {
        let pose = world.spatial(id).ok_or("unknown entity")?;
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
    registry.update_or_add_component(world, id, &mut ctx, &type_name, &fields, &mut report);
    if report.is_clean() {
        return Ok(());
    }
    let unknown = report.unknown_components.iter().map(|name| format!("unknown component {name}"));
    let properties = report.unknown_properties.iter().map(|name| format!("unknown property {name}"));
    let failures = report.failures.iter().map(|(entity, what, why)| format!("{entity}: {what}: {why}"));
    Err(unknown.chain(properties).chain(failures).collect::<Vec<_>>().join("; "))
}

fn changes(world: &World, baseline: &BTreeMap<u64, Value>, current: BTreeMap<u64, Value>) -> Msg {
    let mut changes = Vec::new();
    for (id, _) in world.iter() {
        let id = wire_id(id);
        let now = &current[&id];
        let Some(previous) = baseline.get(&id) else {
            changes.push(json!({"entityId": id, "kind": "spawned", "properties": now}));
            continue;
        };
        let modified = now
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, value)| previous.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Map<_, _>>();
        if !modified.is_empty() {
            changes.push(json!({"entityId": id, "kind": "modified", "properties": modified}));
        }
    }
    for id in baseline.keys().filter(|id| !current.contains_key(*id)) {
        changes.push(json!({"entityId": id, "kind": "destroyed"}));
    }
    Msg::RuntimeChanges {
        changes: Value::Array(changes),
    }
}

#[cfg(feature = "assets")]
fn property_json(value: &horizon_hidl::Value) -> Value {
    use horizon_hidl::Value as Hidl;
    match value {
        Hidl::Null | Hidl::Function(_) => Value::Null,
        Hidl::Bool(value) => json!(value),
        Hidl::Number(value) => json!(value),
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

impl Authoring {
    fn capture(&self, world: &World) -> BTreeMap<u64, Value> {
        world
            .iter()
            .map(|(id, entity)| {
                let transform = match entity.spatial() {
                    Spatial::None | Spatial::D3(_) => Value::Null,
                    Spatial::D2(local) => json!({
                        "position": local.position.to_array(),
                        "rotation": local.rotation,
                        "scale": local.scale.to_array(),
                        "size": local.size.to_array(),
                        "zOffset": local.z_offset,
                        "origin": format!("{:?}", local.origin),
                        "inheritParent": local.inherit_parent,
                    }),
                };
                let mut properties = json!({
                    "name": entity.name,
                    "enabled": entity.enabled,
                    "tag": entity.tag,
                    "parent": entity.parent().map(wire_id),
                    "transform2D": transform,
                });
                if let Some(local) = entity.transform3d() {
                    properties["transform3D"] = json!({
                        "position": local.position.to_array(),
                        "rotation": local.euler().to_array(),
                        "scale": local.scale.to_array(),
                    });
                }
                #[cfg(feature = "assets")]
                if let Some(registry) = &self.registry {
                    let (components, _) = registry.read_components(world, id);
                    properties["components"] = Value::Array(components.into_iter().map(|component| {
                    let fields = component.properties.iter().map(|(key, value)| {
                        (key.clone(), property_json(value))
                    }).collect();
                    json!({"type": component.type_name, "properties": Value::Object(fields)})
                }).collect());
                }
                (wire_id(id), properties)
            })
            .collect()
    }

    pub(super) fn observe(&mut self, engine: &GameEngine) {
        if let Some(world) = engine.scenes.world()
            && self.scene_generation != Some(engine.scenes.generation)
        {
            #[cfg(feature = "assets")]
            self.registry
                .get_or_insert_with(crate::assets2d::Registry::standard);
            self.baseline = self.capture(world);
            self.scene_generation = Some(engine.scenes.generation);
        }
    }

    pub(super) fn handle(&self, engine: &mut GameEngine, message: Msg) -> Option<Msg> {
        let result = self.apply(engine, message);
        match result {
            Ok(reply) => reply,
            Err(message) => Some(Msg::Error {
                message,
                stack: None,
            }),
        }
    }

    fn apply(&self, engine: &mut GameEngine, message: Msg) -> Result<Option<Msg>, String> {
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
                let registry = self.registry.as_ref().ok_or("no active scene")?;
                let id = at_path(world, &entity)
                    .ok_or_else(|| format!("unknown entity {}", entity.join("/")))?;
                set_component(registry, world, id, &component, &fields)?;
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
                        .ok_or("cannot preserve world pose under a flat or sheared parent")?;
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
                            return Err("cannot preserve world pose under a singular parent".into());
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
                return Ok(Some(changes(world, &self.baseline, self.capture(world))));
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
    world
        .resources
        .get::<ActiveCamera2D>()
        .map_or(default, |active| active.camera)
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
        // The wrong kind of pose is refused, and takes nothing away.
        assert!(set(solid, "Transform2D", "at: (1, 2)").is_err());
        assert!(set(flat, "Transform3D", "at: (1, 2, 3)").is_err());
        set(flat, "Transform2D", "at: (1, 2)").unwrap();

        let captured = Authoring::default().capture(&world);
        let (solid, flat) = (&captured[&wire_id(solid)], &captured[&wire_id(flat)]);
        assert_eq!(solid["transform2D"], Value::Null);
        assert_eq!(solid["transform3D"]["position"], json!([0.0, 1.0, 0.0]));
        assert!((solid["transform3D"]["rotation"][1].as_f64().unwrap() - 90.0).abs() < 1e-3);
        assert_eq!(flat["transform2D"]["position"], json!([1.0, 2.0]));
        assert!(flat.get("transform3D").is_none(), "a 2D entity is reported as it always was");
    }
}
