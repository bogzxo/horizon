//! Transient children of components that generate mesh sections.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3, Vec3};
use serde::{Deserialize, Serialize};

use crate::assets3d::{AssetPath, MadeMesh};
use crate::scene::{Component, EntityId, Spatial, World};

use super::{Collider3D, Material3D};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SectionFamily {
    Path,
    Building,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MadeSection3D {
    pub family: SectionFamily,
    pub recipe: Arc<MadeMesh>,
    pub collision: bool,
    pub number: usize,
    #[serde(skip)]
    pub life: Arc<()>,
}

impl Component for MadeSection3D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

pub(crate) struct MadeSection {
    pub anchor: Vec3,
    pub recipe: MadeMesh,
    pub materials: Vec<(String, AssetPath)>,
    pub collision: bool,
}

/// Reuse each section entity so moves can recook its mesh in place.
pub(crate) fn show_sections<'a>(
    world: &mut World,
    owner: EntityId,
    family: SectionFamily,
    sections: impl IntoIterator<Item = (usize, &'a MadeSection)>,
) -> bool {
    let children = world.children_of(owner).unwrap_or_default();
    let mut existing: HashMap<_, _> = children
        .iter()
        .copied()
        .filter_map(|child| {
            let part = world
                .get::<MadeSection3D>(child)
                .filter(|part| part.family == family)?;
            Some((part.number, child))
        })
        .collect();
    let mut changed = false;
    let mut retired = Vec::new();
    for (number, section) in sections {
        let Some(pose) =
            world.local_pose_under(Some(owner), Affine3::from_translation(section.anchor))
        else {
            continue;
        };
        let id = match existing.remove(&number) {
            Some(child) => child,
            None => {
                let Ok(child) = world.spawn_child(owner, "Mesh Section") else {
                    break;
                };
                changed = true;
                child
            }
        };
        if world.entity(id).and_then(|entity| entity.transform3d()) != Some(&pose) {
            world.set_spatial(id, Spatial::D3(pose));
            world.snap(id);
            changed = true;
        }
        if let Some(old) = world.get::<MadeSection3D>(id) {
            if old.recipe.as_ref() != &section.recipe || old.collision != section.collision {
                let old = world.get_mut::<MadeSection3D>(id).unwrap();
                if old.recipe.as_ref() != &section.recipe {
                    old.recipe = Arc::new(section.recipe.clone());
                }
                old.life = Arc::new(());
                old.collision = section.collision;
                changed = true;
            }
        } else {
            world.add(
                id,
                MadeSection3D {
                    family,
                    recipe: Arc::new(section.recipe.clone()),
                    collision: section.collision,
                    number,
                    life: Arc::new(()),
                },
            );
            changed = true;
        }
        if !section.collision {
            retired.extend(
                world
                    .get::<Collider3D>(id)
                    .and_then(|collider| collider.geometry),
            );
            let collider = world.entity(id).and_then(|entity| {
                entity
                    .component_infos()
                    .find(|info| info.type_id == std::any::TypeId::of::<Collider3D>())
            });
            if let Some(collider) = collider {
                changed |= world.remove(collider.id);
            }
        }
        let wanted: Vec<_> = section
            .materials
            .iter()
            .filter(|(_, material)| !material.is_empty())
            .map(|(slot, material)| Material3D {
                slot: slot.clone(),
                material: material.clone(),
                ..Material3D::default()
            })
            .collect();
        let entity = world.entity(id).unwrap();
        if !entity.components::<Material3D>().eq(wanted.iter()) {
            let ids: Vec<_> = entity
                .component_infos()
                .filter(|info| info.type_id == std::any::TypeId::of::<Material3D>())
                .map(|info| info.id)
                .collect();
            for material in ids {
                world.remove(material);
            }
            for material in wanted {
                world.add(id, material);
            }
            changed = true;
        }
    }
    for id in existing.into_values() {
        retired.extend(
            world
                .get::<Collider3D>(id)
                .and_then(|collider| collider.geometry),
        );
        changed |= world.destroy(id);
    }
    super::forget_unused(world, &retired);
    changed
}
