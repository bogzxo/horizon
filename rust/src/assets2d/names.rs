//! Component instance names: the `skin` of `Sprite2D skin { .. }` in a v2 document.
//!
//! The registry resolves a component by type, so an instance name is kept beside the
//! components on the entity. Scripts reach a sibling through it (`me.skin`).

use horizon_scene::{Component, EntityId, World};

use super::{ComponentSpec, Registry};

/// The named components of one entity, in authored order: `(instance name, full type name)`.
/// A type named twice on one entity resolves to its first component.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNames {
    pub entries: Vec<(String, String)>,
}

impl Component for ComponentNames {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl ComponentNames {
    /// The full type name an instance name stands for.
    pub fn type_of(&self, instance: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(name, _)| name == instance)
            .map(|(_, ty)| ty.as_str())
    }

    /// The instance name given to the first component of `type_name`.
    pub fn name_of(&self, type_name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(_, ty)| ty == type_name)
            .map(|(name, _)| name.as_str())
    }
}

/// Remembers the instance name `spec` carries for the component of its type on `id`.
pub(super) fn record(world: &mut World, id: EntityId, registry: &Registry, spec: &ComponentSpec) {
    if spec.name.is_empty() {
        return;
    }
    let Ok(full) = registry.resolve_component(&spec.type_name).map(str::to_owned) else {
        return;
    };
    match world.get_mut::<ComponentNames>(id) {
        Some(names) => match names.entries.iter_mut().find(|(name, _)| *name == spec.name) {
            Some(entry) => entry.1 = full,
            None => names.entries.push((spec.name.clone(), full)),
        },
        None => {
            world.add(
                id,
                ComponentNames {
                    entries: vec![(spec.name.clone(), full)],
                },
            );
        }
    }
}
