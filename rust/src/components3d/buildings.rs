//! Authoring components as mesh recipes in the building's local space.

use std::any::TypeId;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use glam::{Vec2, Vec3, Vec3Swizzles};
use horizon_build::{FloorPlan, Opening, OpeningPlacement, Roof, RoofStyle, Stairwell};
use serde::{Deserialize, Serialize};

use crate::assets3d::{AssetPath, MadeMesh};
use crate::blockout3d::BlockShape;
use crate::scene::{
    Component, Context, Entity, EntityId, SeenChanges, Spatial, Transform3D, World,
};

use super::sections::{MadeSection3D, SectionFamily};
use super::{
    BlockMesh3D, Breakable3D, Collider3D, FloorPlan3D, Material3D, Mesh3D, MeshShapes3D, Opening3D,
    Path3D, PathCorners3D, PrototypeBlock3D, RoofShape3D, forget_unused,
};

/// The block children created when a floor plan is converted to editable pieces.
pub const FLOOR_PLAN_PART_TAG: &str = "floor_plan_part";

pub(crate) fn building_recipe(world: &World, id: EntityId) -> Option<(MadeMesh, bool)> {
    let entity = world.entity(id)?;
    if let Some(block) = entity
        .enabled_components::<BlockMesh3D>()
        .find(|block| !block.mesh.is_empty())
    {
        let parts = super::shapes::block_parts(world, entity, false);
        return Some((
            MadeMesh::Polygon {
                file: block.mesh.clone(),
                parts,
            },
            block.collision,
        ));
    }
    let plan = entity.enabled_components::<FloorPlan3D>().next()?;
    Some((MadeMesh::Building(floor_plan(world, id)?), plan.collision))
}

/// The active floor plan and the openings named by its child entities.
pub fn floor_plan(world: &World, id: EntityId) -> Option<FloorPlan> {
    let entity = world.entity(id)?;
    let plan = entity.enabled_components::<FloorPlan3D>().next()?;
    plan_geometry(world, id, entity, plan)
}

fn plan_geometry(
    world: &World,
    id: EntityId,
    entity: &Entity,
    plan: &FloorPlan3D,
) -> Option<FloorPlan> {
    let path = outline_of(entity)?;
    let outline = path.points.iter().map(|point| point.xz()).collect();
    let inner_walls = plan
        .inner_walls
        .iter()
        .map(|v| [Vec2::new(v.x, v.y), Vec2::new(v.z, v.w)])
        .collect();
    let roof = Roof {
        style: match plan.roof {
            RoofShape3D::None => RoofStyle::None,
            RoofShape3D::Flat => RoofStyle::Flat,
            RoofShape3D::Gable => RoofStyle::Gable,
            RoofShape3D::Hip => RoofStyle::Hip,
        },
        pitch: plan.roof_pitch,
        overhang: plan.roof_overhang,
        thickness: plan.roof_thickness,
    };
    Some(FloorPlan {
        outline,
        inner_walls,
        height: plan.height,
        thickness: plan.thickness,
        floors: plan.floors,
        openings: openings(world, id)
            .map(|(_, opening)| opening_of(opening))
            .collect(),
        stairwells: stairs_in(world, id),
        roof,
    })
}

fn opening_of(opening: &Opening3D) -> Opening {
    Opening {
        wall: opening.wall,
        along: opening.along,
        size: opening.size,
        sill: opening.sill,
        floor: opening.floor,
    }
}

fn openings(world: &World, id: EntityId) -> impl Iterator<Item = (EntityId, &Opening3D)> {
    world
        .children_of(id)
        .unwrap_or_default()
        .iter()
        .copied()
        .filter_map(|child| {
            let entity = world.entity(child)?;
            let opening = entity.enabled_components::<Opening3D>().next()?;
            world.hierarchy_enabled(child).then_some((child, opening))
        })
}

fn outline_of(entity: &Entity) -> Option<&Path3D> {
    entity.enabled_components::<Path3D>().next().filter(|path| {
        path.closed && path.corners == PathCorners3D::Sharp && path.points.len() >= 3
    })
}

/// Why an active plan cannot use its outline.
pub fn invalid_plan(world: &World, id: EntityId) -> Option<&'static str> {
    let entity = world.entity(id)?;
    if !world.hierarchy_enabled(id) {
        return None;
    }
    entity.enabled_components::<FloorPlan3D>().next()?;
    outline_of(entity).is_none().then_some(
        "The floor plan needs a closed Path3D with sharp corners and at least three points",
    )
}

/// A converted plan keeps its openings at their last authored walls.
fn converted_plan(world: &World, id: EntityId) -> Option<FloorPlan> {
    let entity = world.entity(id)?;
    let plan = entity.components::<FloorPlan3D>().next()?;
    let has_block = |entity: &Entity| {
        entity.enabled_components::<BlockMesh3D>().any(|block| !block.mesh.is_empty())
    };
    let has_piece = world.children_of(id).unwrap_or_default().iter()
        .filter_map(|&id| world.entity(id))
        .any(|child| child.has_tag(FLOOR_PLAN_PART_TAG) && has_block(child));
    if !has_block(entity) && !has_piece {
        return None;
    }
    plan_geometry(world, id, entity, plan)
}

/// Children whose openings cannot be placed on a wall of this plan.
pub fn invalid_openings(world: &World, id: EntityId) -> Vec<(EntityId, String)> {
    let plan = floor_plan(world, id).or_else(|| converted_plan(world, id));
    openings(world, id)
        .filter_map(|(id, opening)| {
            let bad = plan
                .as_ref()
                .ok_or_else(|| "the parent needs a closed path with sharp corners".to_owned())
                .and_then(|plan| {
                    plan.place_opening(opening_of(opening))
                        .map_err(|error| error.to_string())
                });
            bad.err().map(|message| (id, message))
        })
        .collect()
}

/// A stair block that reaches an upper floor removes its footprint from that floor's slab.
pub fn stairs_in(world: &World, id: EntityId) -> Vec<Stairwell> {
    let Some(plan) = world
        .entity(id)
        .and_then(|entity| entity.enabled_components::<FloorPlan3D>().next())
    else {
        return Vec::new();
    };
    if plan.height <= 0.0 || plan.floors < 2 {
        return Vec::new();
    }
    world
        .children_of(id)
        .unwrap_or_default()
        .iter()
        .filter_map(|&child| {
            let entity = world.entity(child)?;
            let stair = entity.enabled_components::<PrototypeBlock3D>().next()?;
            let spec = stair.spec();
            if !matches!(
                spec.shape,
                BlockShape::LinearStairs { .. } | BlockShape::CurvedStairs { .. }
            ) || !world.hierarchy_enabled(child)
            {
                return None;
            }
            let pose = entity.transform3d()?.matrix();
            let half = spec.size.x * 0.5;
            let (low, high) = match spec.shape {
                BlockShape::LinearStairs { .. } => (
                    Vec3::new(-half, 0.0, -spec.size.z),
                    Vec3::new(half, spec.size.y, 0.0),
                ),
                _ => spec.mesh().bounds()?,
            };
            let height = pose.transform_point3(Vec3::Y * high.y).y;
            let floor = (height / plan.height).round() as u32;
            if floor == 0
                || floor >= plan.floors
                || (floor as f32 * plan.height - height).abs() > 0.2
            {
                return None;
            }
            let corners = [
                (low.x, low.z),
                (high.x, low.z),
                (high.x, high.z),
                (low.x, high.z),
            ]
            .map(|(x, z)| pose.transform_point3(Vec3::new(x, high.y, z)).xz());
            Some(Stairwell { floor, corners })
        })
        .collect()
}

pub(crate) fn building_materials(entity: &Entity) -> impl Iterator<Item = Material3D> + '_ {
    let mut materials = Vec::new();
    let mut put = |slot: String, asset: AssetPath| {
        if !asset.is_empty() {
            materials.push(Material3D {
                slot,
                material: asset,
                ..Material3D::default()
            });
        }
    };
    if let Some(block) = entity
        .enabled_components::<BlockMesh3D>()
        .find(|block| !block.mesh.is_empty())
    {
        for (index, asset) in block.materials.iter().enumerate() {
            put(format!("Slot {index}"), AssetPath::new(asset));
        }
    } else if let Some(plan) = entity.enabled_components::<FloorPlan3D>().next() {
        for (name, path) in [
            ("Outer", &plan.outer_material),
            ("Inner", &plan.inner_material),
            ("Floor", &plan.floor_material),
            ("Roof", &plan.roof_material),
            ("Trim", plan.roof_trim()),
        ] {
            put(name.into(), path.clone());
        }
    }
    materials.into_iter()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) struct BuildingPart3D;

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) struct BuildingCollider3D;

impl Component for BuildingCollider3D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Component for BuildingPart3D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[derive(Default)]
pub(crate) struct Buildings {
    seen: SeenChanges,
    owners: BTreeSet<EntityId>,
    children: HashMap<usize, EntityId>,
    waiting_models: BTreeSet<EntityId>,
    preview: Option<Preview>,
    preview_changed: BTreeSet<EntityId>,
    faults: BTreeSet<EntityId>,
    materials: HashMap<EntityId, BuildingLooks>,
}

#[derive(Default)]
struct BuildingLooks {
    block_files: Option<Vec<String>>,
    plan_files: Option<[AssetPath; 5]>,
    materials: Vec<Material3D>,
}

impl BuildingLooks {
    fn refresh(&mut self, entity: &Entity) {
        let block = entity
            .enabled_components::<BlockMesh3D>()
            .find(|block| !block.mesh.is_empty());
        let plan = if block.is_none() {
            entity.enabled_components::<FloorPlan3D>().next()
        } else {
            None
        };
        let block = block.map(|block| block.materials.as_slice());
        let plan = plan.map(|plan| {
            [
                &plan.outer_material,
                &plan.inner_material,
                &plan.floor_material,
                &plan.roof_material,
                &plan.roof_trim_material,
            ]
        });
        if self.block_files.as_deref() != block
            || self.plan_files.as_ref().map(|files| files.each_ref()) != plan
        {
            self.block_files = block.map(<[String]>::to_vec);
            self.plan_files = plan.map(|files| files.map(AssetPath::clone));
            self.materials = building_materials(entity).collect();
        }
    }
}

pub(crate) fn cached_building_materials(world: &World, owner: EntityId) -> &[Material3D] {
    world
        .resources
        .get::<Buildings>()
        .and_then(|state| state.materials.get(&owner))
        .map_or(&[], |looks| looks.materials.as_slice())
}

pub(super) fn watch_building(ctx: &mut Context<'_>) {
    ctx.resources
        .get_or_default::<Buildings>()
        .owners
        .insert(ctx.entity);
}

/// Tracks authoring components after an editor reads a scene without initializing it.
pub fn prepare_buildings(world: &mut World) {
    if world.resources.get::<Buildings>().is_none() {
        let owners: BTreeSet<_> = world
            .iter()
            .filter(|(_, entity)| is_building(entity))
            .map(|(id, _)| id)
            .collect();
        if !owners.is_empty() {
            world.resources.insert(Buildings {
                owners,
                ..Buildings::default()
            });
        }
    }
}

enum Preview {
    Plan(EntityId, Box<FloorPlan>),
    Block(EntityId, horizon_build::PolygonMesh),
}

impl Preview {
    fn owner(&self) -> EntityId {
        match self {
            Self::Plan(owner, _) | Self::Block(owner, _) => *owner,
        }
    }
}

fn preview(world: &mut World, preview: Option<Preview>) {
    let Some(buildings) = world.resources.get_mut::<Buildings>() else {
        return;
    };
    let old = std::mem::replace(&mut buildings.preview, preview);
    buildings
        .preview_changed
        .extend(old.iter().chain(&buildings.preview).map(Preview::owner));
}

/// Show walls without a roof while an outline handle is held.
pub fn preview_plan(world: &mut World, owner: EntityId, mut plan: FloorPlan) {
    plan.roof.style = RoofStyle::None;
    preview(world, Some(Preview::Plan(owner, Box::new(plan))));
}

/// Substitute an in-memory edit, leaving the project file and the last collision shape in place.
pub fn preview_block(world: &mut World, owner: EntityId, mesh: horizon_build::PolygonMesh) {
    preview(world, Some(Preview::Block(owner, mesh)));
}

pub fn end_building_preview(world: &mut World) {
    preview(world, None);
}

pub(crate) fn previews_building(world: &World, owner: EntityId) -> bool {
    world
        .resources
        .get::<Buildings>()
        .and_then(|buildings| buildings.preview.as_ref())
        .is_some_and(|preview| preview.owner() == owner)
}

/// Refresh mesh recipes and the positions of door and window models after authoring changes.
pub fn show_buildings(world: &mut World) -> bool {
    let Some(state) = world.resources.get_mut::<Buildings>() else {
        return false;
    };
    let mut state = std::mem::take(state);
    let mut dirty = std::mem::take(&mut state.waiting_models);
    dirty.append(&mut state.preview_changed);
    match world.changes_since(&mut state.seen) {
        Some(changes) => {
            for slot in changes {
                if let Some(&owner) = state.children.get(&slot) {
                    dirty.insert(owner);
                }
                if let Some((id, entity)) = world.entity_in(slot) {
                    if state.owners.contains(&id) || is_building(entity) {
                        dirty.insert(id);
                    }
                    if let Some(parent) = world
                        .parent_of(id)
                        .flatten()
                        .filter(|parent| state.owners.contains(parent))
                    {
                        dirty.insert(parent);
                    }
                }
            }
        }
        None => {
            dirty.extend(state.owners.iter().copied());
            dirty.extend(
                world
                    .iter()
                    .filter(|(_, entity)| is_building(entity))
                    .map(|(id, _)| id),
            );
        }
    }
    let mut changed = false;
    for id in dirty {
        state.children.retain(|_, owner| *owner != id);
        if let Some(entity) = world.entity(id).filter(|entity| is_building(entity)) {
            state.owners.insert(id);
            state.materials.entry(id).or_default().refresh(entity);
            let mut nodes = world.children_of(id).unwrap_or_default().to_vec();
            while let Some(child) = nodes.pop() {
                state.children.insert(child.index(), id);
                nodes.extend_from_slice(world.children_of(child).unwrap_or_default());
            }
        } else {
            state.owners.remove(&id);
            state.materials.remove(&id);
        }
        if let Some(why) = invalid_plan(world, id) {
            if state.faults.insert(id) {
                let name = world
                    .entity(id)
                    .map_or("Floor plan", |entity| entity.name.as_str());
                crate::core::log_warning!("{name}: {why}.");
            }
        } else {
            state.faults.remove(&id);
        }
        let mut recipe = building_recipe(world, id);
        match (
            state
                .preview
                .as_ref()
                .filter(|preview| preview.owner() == id),
            &mut recipe,
        ) {
            (Some(Preview::Plan(_, draft)), Some((MadeMesh::Building(plan), _))) => {
                plan.clone_from(draft);
            }
            (Some(Preview::Block(_, mesh)), Some((recipe, _))) => {
                *recipe = MadeMesh::BlockDraft(mesh.clone())
            }
            _ => {}
        }
        let collision = recipe.as_ref().is_some_and(|(_, collision)| *collision)
            && !world
                .get::<Breakable3D>(id)
                .is_some_and(Breakable3D::is_broken);
        let original = if matches!(&recipe, Some((MadeMesh::Building(_), _))) {
            None
        } else {
            converted_plan(world, id)
        };
        let plan = match &recipe {
            Some((MadeMesh::Building(plan), _)) => Some(plan),
            _ => original.as_ref(),
        };
        let placed: Vec<_> = plan
            .into_iter()
            .flat_map(|plan| {
                openings(world, id).zip(&plan.openings).filter_map(
                    move |((child, opening), geometry)| {
                        let placement = plan.place_opening(*geometry).ok()?;
                        Some((child, placement, opening.model.clone()))
                    },
                )
            })
            .collect();
        changed |= refresh_recipe(world, id, recipe.map(|(recipe, _)| recipe), collision);
        let children = world.children_of(id).unwrap_or_default().to_vec();
        for child in children {
            if let Some((_, placement, model)) =
                placed.iter().find(|(opening, ..)| *opening == child)
            {
                let (moved, waiting) = place_model(world, child, *placement, model);
                if waiting {
                    state.waiting_models.insert(id);
                }
                changed |= moved;
            } else if let Some(model) = placed_model(world, child) {
                changed |= world.destroy(model);
            }
        }
    }
    world.resources.insert(state);
    changed
}

/// The generated surface of a building, which can be hidden without disabling its plan.
pub fn building_section(world: &World, owner: EntityId) -> Option<crate::scene::ComponentId> {
    world.entity(owner)?.component_infos().find_map(|info| {
        let section = world.component::<MadeSection3D>(info.id)?;
        (section.family == SectionFamily::Building).then_some(info.id)
    })
}

/// Whether the world needs a building recipe before simulation starts.
pub fn has_buildings(world: &World) -> bool {
    world.resources.get::<Buildings>().map_or_else(
        || world.iter().any(|(_, entity)| is_building(entity)),
        |buildings| !buildings.owners.is_empty(),
    )
}

fn is_building(entity: &Entity) -> bool {
    entity.components::<FloorPlan3D>().next().is_some()
        || entity.components::<BlockMesh3D>().next().is_some()
}

fn refresh_recipe(
    world: &mut World,
    id: EntityId,
    recipe: Option<MadeMesh>,
    collision: bool,
) -> bool {
    let old = world
        .get::<MadeSection3D>(id)
        .filter(|part| part.family == SectionFamily::Building);
    let mut changed = false;
    if let Some(recipe) = recipe {
        if let Some(old) = old {
            if old.recipe.as_ref() != &recipe || old.collision != collision {
                let part = world.get_mut::<MadeSection3D>(id).unwrap();
                if part.recipe.as_ref() != &recipe {
                    part.recipe = Arc::new(recipe);
                }
                part.collision = collision;
                part.life = Arc::new(());
                changed = true;
            }
        } else {
            world.add(
                id,
                MadeSection3D {
                    family: SectionFamily::Building,
                    recipe: Arc::new(recipe),
                    collision,
                    number: 0,
                    life: Arc::new(()),
                },
            );
            changed = true;
        }
    } else if old.is_some() {
        if let Some(info) = world.entity(id).and_then(|entity| {
            entity
                .component_infos()
                .find(|info| info.type_id == TypeId::of::<MadeSection3D>())
        }) {
            changed |= world.remove(info.id);
        }
    }
    if !collision
        && changed
        && world.get::<BuildingCollider3D>(id).is_some()
        && let Some(geometry) = world
            .get::<Collider3D>(id)
            .and_then(|collider| collider.geometry)
        && let Some(info) = world.entity(id).and_then(|entity| {
            entity
                .component_infos()
                .find(|info| info.type_id == TypeId::of::<Collider3D>())
        })
    {
        changed |= world.remove(info.id);
        let marker = world.entity(id).and_then(|entity| {
            entity
                .component_infos()
                .find(|info| info.type_id == TypeId::of::<BuildingCollider3D>())
        });
        if let Some(marker) = marker {
            changed |= world.remove(marker.id);
        }
        forget_unused(world, &[geometry]);
    }
    changed
}

fn placed_model(world: &World, child: EntityId) -> Option<EntityId> {
    world
        .children_of(child)?
        .iter()
        .copied()
        .find(|&id| world.get::<BuildingPart3D>(id).is_some())
}

fn place_model(
    world: &mut World,
    owner: EntityId,
    placement: OpeningPlacement,
    asset: &AssetPath,
) -> (bool, bool) {
    let pose = Transform3D {
        position: placement.position,
        rotation: placement.rotation,
        ..Transform3D::default()
    };
    let mut changed = false;
    if world.entity(owner).and_then(Entity::transform3d) != Some(&pose) {
        world.set_spatial(owner, Spatial::D3(pose));
        world.snap(owner);
        changed = true;
    }
    let old = placed_model(world, owner);
    if asset.is_empty() {
        return (
            old.is_some_and(|model| world.destroy(model)) || changed,
            false,
        );
    }
    let bounds = world
        .resources
        .get::<MeshShapes3D>()
        .and_then(|shapes| shapes.bounds(asset));
    let pose = bounds.map_or_else(Transform3D::default, |[low, high]| {
        let size = high - low;
        let center = (high + low) * 0.5;
        let scale = Vec3::new(
            placement.size.x / size.x.max(0.001),
            placement.size.y / size.y.max(0.001),
            1.0,
        );
        Transform3D {
            position: -Vec3::new(center.x, low.y, center.z) * scale,
            scale,
            ..Transform3D::default()
        }
    });
    let model = if let Some(model) = old {
        model
    } else {
        let Ok(model) = world.spawn_child(owner, "Opening Model") else {
            return (changed, false);
        };
        world.add(model, BuildingPart3D);
        world.add(
            model,
            Mesh3D {
                asset: asset.clone(),
                ..Mesh3D::default()
            },
        );
        changed = true;
        model
    };
    if world
        .get::<Mesh3D>(model)
        .is_some_and(|mesh| &mesh.asset != asset)
    {
        world.get_mut::<Mesh3D>(model).unwrap().asset = asset.clone();
        changed = true;
    }
    if world.entity(model).and_then(Entity::transform3d) != Some(&pose) {
        world.set_spatial(model, Spatial::D3(pose));
        world.snap(model);
        changed = true;
    }
    (changed, bounds.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_house(world: &mut World) -> EntityId {
        let house = world.spawn("House");
        world.add(house, FloorPlan3D::default());
        world.add(
            house,
            Path3D {
                points: vec![
                    Vec3::ZERO,
                    Vec3::X * 5.0,
                    Vec3::new(5.0, 0.0, 6.0),
                    Vec3::Z * 6.0,
                ],
                closed: true,
                corners: PathCorners3D::Sharp,
                ..Path3D::default()
            },
        );
        house
    }

    #[test]
    fn a_snapshot_restores_one_opening_model_and_leaves_empty_worlds_light() {
        let codecs = crate::assets2d::standard_snapshot_codecs(None).unwrap();
        let mut empty = World::default();
        assert!(!show_buildings(&mut empty));
        let snapshot = empty.snapshot(&codecs).unwrap();
        empty.restore(&snapshot, &codecs).unwrap();
        assert!(!show_buildings(&mut empty));
        assert!(empty.resources.get::<Buildings>().is_none());

        let mut world = World::default();
        let house = add_house(&mut world);
        let door = world.spawn_child(house, "Door").unwrap();
        let asset = AssetPath::new("models/door.glb");
        world.add(
            door,
            Opening3D {
                model: asset.clone(),
                ..Opening3D::default()
            },
        );
        world.initialize_all();
        assert!(show_buildings(&mut world));
        let model = placed_model(&world, door).unwrap();
        let furnished = world.snapshot(&codecs).unwrap();
        assert!(world.destroy(model));
        world.restore(&furnished, &codecs).unwrap();
        assert!(world.resources.get::<Buildings>().is_some());
        show_buildings(&mut world);
        show_buildings(&mut world);
        assert_eq!(world.children_of(door).unwrap(), &[model]);
        assert_eq!(placed_model(&world, door), Some(model));
        assert_eq!(world.get::<Mesh3D>(model).unwrap().asset, asset);
    }

    #[test]
    fn converting_a_plan_keeps_its_door_model_and_pose() {
        for split in [false, true] {
            let mut world = World::default();
            let house = add_house(&mut world);
            let door = world.spawn_child(house, "Door").unwrap();
            let handle = world.spawn_child(door, "Handle").unwrap();
            world.add(
                door,
                Opening3D {
                    model: AssetPath::new("models/door.glb"),
                    ..Opening3D::default()
                },
            );
            world.initialize_all();
            show_buildings(&mut world);
            let model = placed_model(&world, door).unwrap();
            let pose = *world.entity(door).unwrap().transform3d().unwrap();

            let floor_plan = world
                .entity(house)
                .unwrap()
                .component_ids()
                .find(|&part| world.component::<FloorPlan3D>(part).is_some())
                .unwrap();
            assert!(world.set_enabled(floor_plan, false));
            let block = if split {
                let piece = world.spawn_child(house, "Ground Floor").unwrap();
                world.entity_mut(piece).unwrap().tags.push(FLOOR_PLAN_PART_TAG.into());
                piece
            } else {
                house
            };
            world.add(
                block,
                BlockMesh3D {
                    mesh: AssetPath::new("house.block.json"),
                    ..BlockMesh3D::default()
                },
            );
            world.initialize_all();
            assert!(show_buildings(&mut world));
            let children = world.children_of(door).unwrap();
            assert_eq!(children.len(), 2);
            assert!(children.contains(&handle) && children.contains(&model));
            assert_eq!(*world.entity(door).unwrap().transform3d().unwrap(), pose);
            assert!(invalid_openings(&world, house).is_empty());
        }
    }

    #[test]
    fn an_invalid_outline_reports_a_fault_even_with_no_openings() {
        let mut world = World::default();
        let house = add_house(&mut world);
        world.get_mut::<Path3D>(house).unwrap().closed = false;
        world.initialize_all();
        show_buildings(&mut world);
        assert!(invalid_plan(&world, house).is_some());
        assert!(
            world
                .resources
                .get::<Buildings>()
                .unwrap()
                .faults
                .contains(&house)
        );
        assert!(world.get::<MadeSection3D>(house).is_none());

        world.get_mut::<Path3D>(house).unwrap().closed = true;
        assert!(show_buildings(&mut world));
        assert!(invalid_plan(&world, house).is_none());
        assert!(
            !world
                .resources
                .get::<Buildings>()
                .unwrap()
                .faults
                .contains(&house)
        );
        assert!(world.get::<MadeSection3D>(house).is_some());
    }

    #[test]
    fn an_opening_follows_a_wall_and_a_move_recooks_the_same_entity() {
        let mut world = World::default();
        let house = add_house(&mut world);
        let door = world.spawn_child(house, "Door").unwrap();
        world.add(door, Opening3D::default());
        world.initialize_all();
        assert!(show_buildings(&mut world));
        let first = world.get::<MadeSection3D>(house).unwrap().recipe.clone();
        let old = world.entity(door).unwrap().transform3d().unwrap().position;
        assert!(!show_buildings(&mut world));
        let outline = world.get_mut::<Path3D>(house).unwrap();
        outline.points[0].z -= 1.0;
        outline.points[1].z -= 1.0;
        assert!(show_buildings(&mut world));
        let changed = world.get::<MadeSection3D>(house).unwrap();
        assert!(!Arc::ptr_eq(&first, &changed.recipe));
        assert_eq!(
            world.entity(door).unwrap().transform3d().unwrap().position,
            old - Vec3::Z
        );
    }
}
