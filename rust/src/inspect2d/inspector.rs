//! What can be selected and looked into: the world, an entity and the components of an
//! entity, with the types registered for them.
//!
//! `horizon_scene` stores components behind `dyn Component` and can hand one back only as
//! a type it is asked for, so what a component shows is decided by the types registered
//! here (`Inspector::register`), tried in turn against it. A component of a type nobody
//! registered is listed by the tree and can be switched off, but it has no rows to show.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec2;
use horizon_core::Origin;
use horizon_scene::{Component, ComponentId, Entity, EntityId, Transform2D, World};

use crate::inspect2d::descriptor::{InspectType, MemberInfo, MemberSnapshot, Snapshot};
use crate::inspect2d::value::{Hint, Number, Value, ValueKind, short_type_name};

/// Something that can be selected in the scene tree and inspected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// The world of the scene on screen, the root of the tree.
    World,
    Entity(EntityId),
    Component(ComponentId),
}

/// What kind of thing a target is (`ClassifyEntityKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    World,
    Entity,
    Component,
}

impl TargetKind {
    /// The name the bridge protocol gives it.
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::World => "scene",
            Self::Entity => "entity",
            Self::Component => "component",
        }
    }
}

/// What a target is called and what it is, for the title of the inspector.
#[derive(Clone, Debug, PartialEq)]
pub struct Description {
    pub name: String,
    pub type_name: String,
    pub kind: TargetKind,
}

/// Numbers the bridge protocol uses to name what it talks about. They are handed out the
/// first time something is met and last as long as it does (`GetOrAssignId`).
#[derive(Default)]
struct Handles {
    next: u64,
    by_target: HashMap<Target, u64>,
    by_id: HashMap<u64, Target>,
}

impl Handles {
    fn id(&mut self, target: Target) -> u64 {
        if let Some(id) = self.by_target.get(&target) {
            return *id;
        }
        self.next += 1;
        self.by_target.insert(target, self.next);
        self.by_id.insert(self.next, target);
        self.next
    }

    /// Forgets what is gone, so nothing that is gone is held on to.
    fn retain(&mut self, mut alive: impl FnMut(Target) -> bool) {
        self.by_target.retain(|target, id| {
            let keep = alive(*target);
            if !keep {
                self.by_id.remove(id);
            }
            keep
        });
    }
}

trait ComponentInspect {
    fn name(&self) -> &str;
    /// The concrete type this describes, which the world records for each component.
    fn type_id(&self) -> TypeId;
    fn snapshot(&self, world: &World, id: ComponentId, path: &[String])
    -> Result<Snapshot, String>;
    fn write(
        &self,
        world: &mut World,
        id: ComponentId,
        path: &[String],
        value: Value,
    ) -> Result<(), String>;
}

struct Typed<T>(InspectType<T>);

impl<T: Component> ComponentInspect for Typed<T> {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn type_id(&self) -> TypeId {
        TypeId::of::<T>()
    }
    fn snapshot(
        &self,
        world: &World,
        id: ComponentId,
        path: &[String],
    ) -> Result<Snapshot, String> {
        let component = world
            .component::<T>(id)
            .ok_or_else(|| "The component no longer exists.".to_owned())?;
        self.0.snapshot_at(component, path)
    }
    fn write(
        &self,
        world: &mut World,
        id: ComponentId,
        path: &[String],
        value: Value,
    ) -> Result<(), String> {
        let component = world
            .component_mut::<T>(id)
            .ok_or_else(|| "The component no longer exists.".to_owned())?;
        self.0.write(component, path, value)
    }
}

const ORIGINS: [&str; 9] = [
    "TopLeft",
    "Top",
    "TopRight",
    "Left",
    "Center",
    "Right",
    "BottomLeft",
    "Bottom",
    "BottomRight",
];

fn origin_index(origin: Origin) -> usize {
    match origin {
        Origin::TopLeft => 0,
        Origin::Top => 1,
        Origin::TopRight => 2,
        Origin::Left => 3,
        Origin::Center => 4,
        Origin::Right => 5,
        Origin::BottomLeft => 6,
        Origin::Bottom => 7,
        Origin::BottomRight => 8,
    }
}

fn origin_at(index: usize) -> Origin {
    match index {
        0 => Origin::TopLeft,
        1 => Origin::Top,
        2 => Origin::TopRight,
        3 => Origin::Left,
        4 => Origin::Center,
        5 => Origin::Right,
        6 => Origin::BottomLeft,
        7 => Origin::Bottom,
        _ => Origin::BottomRight,
    }
}

/// The pose of an entity. A change to where it is, how it is turned or how big it is
/// snaps the transform, so what is drawn between two fixed steps doesn't slide from the old
/// pose to the new one (the gizmo of the C# inspector calls `Snap()` the same way).
pub fn transform_type() -> InspectType<Transform2D> {
    InspectType::new("Transform2D")
        .field(
            "Position",
            |t: &Transform2D| t.position,
            |t, v: Vec2| {
                t.position = v;
                t.snap();
            },
        )
        .field(
            "Rotation",
            |t: &Transform2D| t.rotation,
            |t, v: f32| {
                t.rotation = v;
                t.snap();
            },
        )
        .range(-360.0, 360.0)
        .field(
            "Scale",
            |t: &Transform2D| t.scale,
            |t, v: Vec2| {
                t.scale = v;
                t.snap();
            },
        )
        .field(
            "Size",
            |t: &Transform2D| t.size,
            |t, v: Vec2| {
                t.size = v;
                t.snap();
            },
        )
        .choice(
            "Origin",
            &ORIGINS,
            |t: &Transform2D| origin_index(t.origin),
            Some(|t: &mut Transform2D, i| t.origin = origin_at(i)),
        )
        .field(
            "ZOffset",
            |t: &Transform2D| t.z_offset,
            |t, v: f32| t.z_offset = v,
        )
        .field(
            "InheritParent",
            |t: &Transform2D| t.inherit_parent,
            |t, v: bool| t.inherit_parent = v,
        )
        .read_only("Epoch", |t: &Transform2D| t.epoch)
}

/// What an entity shows: its own fields, then its pose.
pub fn entity_type() -> InspectType<Entity> {
    InspectType::new("Entity")
        .field(
            "Name",
            |e: &Entity| e.name.clone(),
            |e, v: String| e.name = v,
        )
        .field(
            "Tags",
            |e: &Entity| e.tags.join(", "),
            |e, v: String| e.tags = v.split(',').map(|tag| tag.trim().to_owned()).filter(|tag| !tag.is_empty()).collect(),
        )
        .field(
            "Enabled",
            |e: &Entity| e.enabled,
            |e, v: bool| e.enabled = v,
        )
        .field(
            "Visible",
            |e: &Entity| e.visible,
            |e, v: bool| e.visible = v,
        )
        .read_only("Parent", |e: &Entity| {
            e.parent().map(|p| format!("#{}", p.index()))
        })
        .nullable()
        .read_only("Children", |e: &Entity| e.children().len())
        .read_only("Components", |e: &Entity| e.component_ids().count())
        .group("Transform2D")
        .nested(
            "Transform",
            transform_type().shared(),
            Entity::transform,
            Entity::transform_mut,
        )
}

/// The registry of what can be looked into, and the numbers the bridge names things by.
pub struct Inspector {
    entity: Arc<InspectType<Entity>>,
    components: Vec<Box<dyn ComponentInspect>>,
    handles: Handles,
}

impl Default for Inspector {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspector {
    pub fn new() -> Self {
        Self {
            entity: Arc::new(entity_type()),
            components: Vec::new(),
            handles: Handles::default(),
        }
    }

    /// Registers what a component of type `T` shows. A second description of the same
    /// type replaces the first.
    pub fn register<T: Component>(&mut self, ty: InspectType<T>) {
        let probe = Typed(ty);
        let name = probe.name().to_owned();
        self.components.retain(|c| c.name() != name);
        self.components.push(Box::new(probe));
    }

    /// The names of the registered component types, for a menu of what can be added.
    pub fn registered_types(&self) -> impl Iterator<Item = &str> {
        self.components.iter().map(|c| c.name())
    }

    fn component_inspector(&self, world: &World, id: ComponentId) -> Option<&dyn ComponentInspect> {
        let type_id = world.component_info(id)?.type_id;
        self.components
            .iter()
            .find(|c| c.type_id() == type_id)
            .map(|c| &**c)
    }

    /// Whether the target is still there.
    pub fn exists(&self, world: &World, target: Target) -> bool {
        match target {
            Target::World => true,
            Target::Entity(id) => world.contains(id),
            Target::Component(id) => {
                world.contains(id.owner)
                    && world
                        .entity(id.owner)
                        .is_some_and(|e| e.component_ids().any(|c| c == id))
            }
        }
    }

    /// What the target is called and what it is.
    pub fn describe(&self, world: &World, target: Target, scene_name: &str) -> Option<Description> {
        match target {
            Target::World => Some(Description {
                name: if scene_name.is_empty() {
                    "World".to_owned()
                } else {
                    scene_name.to_owned()
                },
                type_name: "World".to_owned(),
                kind: TargetKind::World,
            }),
            Target::Entity(id) => world.entity(id).map(|e| Description {
                name: if e.name.is_empty() {
                    "Entity".to_owned()
                } else {
                    e.name.clone()
                },
                type_name: "Entity".to_owned(),
                kind: TargetKind::Entity,
            }),
            Target::Component(id) => {
                if !self.exists(world, target) {
                    return None;
                }
                let name = match self.component_inspector(world, id) {
                    Some(c) => c.name().to_owned(),
                    // Not described by anyone, the type it was added as is still its name
                    None => world
                        .component_info(id)
                        .map_or_else(|| "Component".to_owned(), |i| short_type_name(i.type_name)),
                };
                Some(Description {
                    name: name.clone(),
                    type_name: name,
                    kind: TargetKind::Component,
                })
            }
        }
    }

    /// What the target holds, or what is at the end of `path` inside of it.
    pub fn snapshot(
        &self,
        world: &World,
        target: Target,
        path: &[String],
    ) -> Result<Snapshot, String> {
        match target {
            Target::World => {
                if !path.is_empty() {
                    return Err("The world has no members.".to_owned());
                }
                let read_only = |name: &str, value: usize| MemberSnapshot {
                    info: MemberInfo {
                        name: name.to_owned(),
                        kind: ValueKind::Number(crate::inspect2d::value::NumberKind::Usize),
                        type_name: "usize".to_owned(),
                        declared_by: "World".to_owned(),
                        writable: false,
                        hint: Hint::default(),
                        nullable: false,
                    },
                    value: Ok(Value::Number(Number::UInt(value as u64))),
                };
                Ok(Snapshot {
                    type_name: "World".to_owned(),
                    members: vec![
                        read_only("Entities", world.len()),
                        read_only("Roots", world.roots().len()),
                    ],
                    is_list: false,
                    len: 2,
                })
            }
            Target::Entity(id) => {
                let entity = world
                    .entity(id)
                    .ok_or_else(|| "The entity no longer exists.".to_owned())?;
                self.entity.snapshot_at(entity, path)
            }
            Target::Component(id) => match self.component_inspector(world, id) {
                Some(ty) => ty.snapshot(world, id, path),
                None if self.exists(world, target) => Ok(Snapshot {
                    type_name: world
                        .component_info(id)
                        .map_or_else(|| "Component".to_owned(), |i| short_type_name(i.type_name)),
                    members: Vec::new(),
                    is_list: false,
                    len: 0,
                }),
                None => Err("The component no longer exists.".to_owned()),
            },
        }
    }

    /// Writes `value` to the member at the end of `path` (the last name is the member).
    pub fn write(
        &self,
        world: &mut World,
        target: Target,
        path: &[String],
        value: Value,
    ) -> Result<(), String> {
        match target {
            Target::World => Err("The world has no editable members.".to_owned()),
            Target::Entity(id) => {
                let entity = world
                    .entity_mut(id)
                    .ok_or_else(|| "The entity no longer exists.".to_owned())?;
                self.entity.write(entity, path, value)
            }
            Target::Component(id) => {
                let Some(info) = world.component_info(id) else {
                    return Err("The component no longer exists.".to_owned());
                };
                let Some(index) = self
                    .components
                    .iter()
                    .position(|c| c.type_id() == info.type_id)
                else {
                    return Err(format!(
                        "{} has no registered description and can't be edited.",
                        short_type_name(info.type_name)
                    ));
                };
                self.components[index].write(world, id, path, value)
            }
        }
    }

    /// Whether the target is switched on, as the world has it (`Entity.Enabled`,
    /// `IGameComponent.Enabled`). `None` when it is gone.
    pub fn is_enabled(&self, world: &World, target: Target) -> Option<bool> {
        match target {
            Target::World => Some(true),
            Target::Entity(id) => world.entity(id).map(|e| e.enabled),
            Target::Component(id) => world.is_enabled(id),
        }
    }

    /// Switches an entity or a component on or off (`SetEntityEnabled`).
    pub fn set_enabled(&self, world: &mut World, target: Target, enabled: bool) -> bool {
        match target {
            Target::World => false,
            Target::Entity(id) => world.entity_mut(id).map(|e| e.enabled = enabled).is_some(),
            Target::Component(id) => world.set_enabled(id, enabled),
        }
    }

    /// The number the bridge names the target by.
    pub fn handle(&mut self, target: Target) -> u64 {
        self.handles.id(target)
    }

    /// What a number from the bridge names, if it is still there.
    pub fn resolve(&self, world: &World, handle: u64) -> Option<Target> {
        self.handles
            .by_id
            .get(&handle)
            .copied()
            .filter(|target| self.exists(world, *target))
    }

    /// Lets go of the numbers of what is gone.
    pub fn forget_gone(&mut self, world: &World) {
        let alive: Vec<Target> = self.handles.by_target.keys().copied().collect();
        let gone: Vec<Target> = alive
            .into_iter()
            .filter(|t| !self.exists(world, *t))
            .collect();
        self.handles.retain(|t| !gone.contains(&t));
    }
}
