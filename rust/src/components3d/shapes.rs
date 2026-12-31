//! Collision shapes of blocks and meshes.
//!
//! A block's collider is worked out here. That of a mesh is cooked, and whoever has the cooked mesh hands it
//! over with [`provide_collision`].
//!
//! A block with `csg` is a part of the block it is a child of. It has no collider of its own, and the block it
//! acts on collides with what is left.

use std::any::TypeId;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::size_of_val;
use std::sync::Arc;

use blake3::Hasher;
use glam::Vec3;

use super::{
    AssetPath, BlockCollider3D, BlockCsg3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, Mesh3D,
    PrototypeBlock3D, RigidBody3D,
};
use crate::blockout3d::csg::{BlockPart, BlockTree, CsgError, CsgOperation};
use crate::blockout3d::{self, ColliderPiece};
use crate::physics3d::{Physics3D, ShapeData, ShapeKey, ShapePiece, ShapeStore, SharedData, pose::world_pose};
use crate::render3d::nanite::CollisionMesh;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::scene::{Component, ComponentId, ComponentInfo, Context, Entity, EntityId, SeenChanges, Transform3D, World};

/// Which shape each model collides with. A world keeps it when it goes back to a snapshot.
#[derive(Default)]
pub struct MeshShapes3D {
    meshes: BTreeMap<AssetPath, ShapeKey>,
    /// The triangles of each model, for what grows on them.
    triangles: BTreeMap<AssetPath, CollisionMesh>,
    /// Models that failed to load, with the reason, so surface growth stops waiting for them.
    failed: BTreeMap<AssetPath, String>,
    /// Material metadata used by growth alongside the collision triangles.
    growth_materials: BTreeMap<AssetPath, GrowthMaterials>,
    /// Those whose vertices have colours, which a ground can ask for its layers.
    painted: BTreeMap<AssetPath, Arc<CollisionMesh>>,
    /// The lowest and the highest corner of each model.
    bounds: BTreeMap<AssetPath, [Vec3; 2]>,
    /// The keys of the blocks as they were last seen, which saves hashing each one in every tick.
    blocks: HashMap<EntityId, (PrototypeBlock3D, ShapeKey)>,
    /// The same for blocks that have parts.
    cuts: HashMap<EntityId, Cut>,
    /// Up to where the changes of the world are read.
    seen: SeenChanges,
    /// The [`losses`](crate::physics3d::ShapeRegistry::losses) of the shapes at that time.
    losses: u64,
    /// The entities to look at.
    ids: Vec<EntityId>,
    /// How many were destroyed since the last time that their blocks were taken out of the lists here.
    gone: usize,
    /// The shapes of blocks that are gone, those first that went first. Others may have the same.
    left: VecDeque<ShapeKey>,
}

pub(crate) type GrowthMaterials = (Arc<[String]>, Arc<[Option<ImportedMaterial>]>);

/// So many destroyed entities are seen to together.
const GONE: usize = 64;
/// The shapes of so many blocks stay after the blocks, because a snapshot from before needs them. When there are twice as many
/// the older half goes. Looking for who else has them goes through the whole world, so that has to be rare.
const LEFT: usize = 1024;

/// A block with parts, as it was last seen.
struct Cut {
    /// The block and everything that acts on it, parents before their children and in document order.
    seen: Vec<(EntityId, PrototypeBlock3D, Transform3D)>,
    /// The last one that could be made.
    key: Option<ShapeKey>,
}

impl MeshShapes3D {
    /// `None` as long as nobody has provided the collision mesh of `asset`.
    pub fn get(&self, asset: &AssetPath) -> Option<ShapeKey> {
        self.meshes.get(asset).copied()
    }

    /// The box round a model, as its lowest and its highest corner. `None` as long as nobody has provided its collision mesh.
    pub fn bounds(&self, asset: &AssetPath) -> Option<[Vec3; 2]> {
        self.bounds.get(asset).copied()
    }

    pub(super) fn mesh(&self, asset: &AssetPath) -> Option<&CollisionMesh> {
        self.triangles.get(asset)
    }

    /// Records that a model failed to load so surface growth stops waiting for it.
    pub fn fail_mesh(&mut self, asset: &AssetPath, why: impl Into<String>) {
        if !self.triangles.contains_key(asset) {
            self.failed.entry(asset.clone()).or_insert_with(|| why.into());
        }
    }

    /// Clears a recorded load failure when a model starts loading again.
    pub fn clear_failed(&mut self, asset: &AssetPath) {
        self.failed.remove(asset);
    }

    /// Why a model failed to load, if it did.
    #[must_use]
    pub fn failed(&self, asset: &AssetPath) -> Option<&str> {
        self.failed.get(asset).map(String::as_str)
    }

    pub(crate) fn give_growth_materials(&mut self, asset: &AssetPath, materials: &GrowthMaterials) {
        let known = self.growth_materials.get(asset);
        if known.is_none_or(|known| !Arc::ptr_eq(&known.0, &materials.0) || !Arc::ptr_eq(&known.1, &materials.1)) {
            self.growth_materials.insert(asset.clone(), materials.clone());
        }
    }

    pub(super) fn growth_materials(&self, asset: &AssetPath) -> Option<&GrowthMaterials> {
        self.growth_materials.get(asset)
    }

    #[cfg(test)]
    pub(super) fn know_bounds(&mut self, asset: &AssetPath, bounds: [Vec3; 2]) {
        self.bounds.insert(asset.clone(), bounds);
    }

    pub(super) fn painted(&self, asset: &AssetPath) -> Option<&Arc<CollisionMesh>> {
        self.painted.get(asset)
    }

    fn block(&mut self, id: EntityId, block: &PrototypeBlock3D) -> ShapeKey {
        if let Some((_, key)) = self.blocks.get(&id).filter(|(seen, _)| seen == block) {
            return *key;
        }
        let key = block_key(block);
        self.blocks.insert(id, (block.clone(), key));
        key
    }
}

/// Lets every `Collider3D` with `shape: mesh` or `convex` beside a `Mesh3D` of `asset` collide, from the
/// next tick on. Call it once a mesh is cooked, and again when it is cooked anew.
pub fn provide_collision(world: &mut World, asset: &AssetPath, mesh: &CollisionMesh) {
    let (key, shape) = shape_of_mesh(mesh, None);
    provide_shape(world, asset, mesh, key, shape);
}

/// The scales at which colliders in `world` want the triangles of each model, or with `true` their hull.
pub(crate) fn wanted_of_meshes(world: &World) -> HashMap<AssetPath, Vec<(Vec3, bool)>> {
    let mut wanted = HashMap::<AssetPath, Vec<_>>::new();
    for (id, entity) in world.iter() {
        let collider = first::<Collider3D>(world, entity).filter(|collider| takes_shape(collider));
        let (Some(collider), Some(mesh)) = (collider, first::<Mesh3D>(world, entity)) else { continue };
        let Some(pose) = world_pose(world, id) else { continue };
        let falls = first::<RigidBody3D>(world, entity).is_some_and(|body| body.kind == BodyKind3D::Dynamic)
            && first::<CharacterBody3D>(world, entity).is_none();
        // Physics gives a body that moves by itself the hull in place of the triangles.
        let one = (pose.scale, falls || collider.shape == ColliderShape3D::Convex);
        let of_mesh = wanted.entry(mesh.asset.clone()).or_default();
        if !of_mesh.contains(&one) {
            of_mesh.push(one);
        }
    }
    wanted
}

/// What a model collides with, by the hash of all its triangles. `store` keeps the shapes that are made of them.
pub(crate) fn shape_of_mesh(mesh: &CollisionMesh, store: Option<Arc<dyn ShapeStore>>) -> (ShapeKey, SharedData) {
    let mut hash = Hasher::new();
    hash.update(b"horizon collision mesh");
    hash.update(&(mesh.positions.len() as u64).to_le_bytes());
    // At once and not number by number, since a scene can have millions of them.
    hash.update(bytemuck::cast_slice(&mesh.positions));
    hash.update(bytemuck::cast_slice(&mesh.indices));
    let key = ShapeKey(hash.finalize().into());
    let data = ShapeData::Mesh { positions: mesh.positions.clone(), indices: mesh.indices.clone() };
    (key, match store {
        Some(store) => SharedData::kept(key, data, store),
        None => SharedData::new(data),
    })
}

/// [`provide_collision`] with what [`shape_of_mesh`] has made of `mesh`.
pub(crate) fn provide_shape(world: &mut World, asset: &AssetPath, mesh: &CollisionMesh, key: ShapeKey, shape: SharedData) {
    world.note_given();
    let physics = world.resources.get_or_default::<Physics3D>();
    physics.prepare_with(update, super::made_of);
    physics.shapes_mut().insert_shared(key, shape);
    let shapes = world.resources.get_or_default::<MeshShapes3D>();
    let corners = mesh.positions.iter().map(|at| Vec3::from(*at));
    if let Some([low, high]) = corners.map(|at| [at, at]).reduce(|[low, high], [at, _]| [low.min(at), high.max(at)]) {
        shapes.bounds.insert(asset.clone(), [low, high]);
    }
    shapes.failed.remove(asset);
    shapes.triangles.insert(asset.clone(), mesh.clone());
    if mesh.colors.is_empty() {
        shapes.painted.remove(asset);
    } else {
        shapes.painted.insert(asset.clone(), Arc::new(mesh.clone()));
    }
    let old = shapes.meshes.insert(asset.clone(), key);
    look_at_everything(world);
    if let Some(old) = old.filter(|old| *old != key) {
        // Colliders move on to the new one now, so that the old one can go.
        look_at_everything(world);
        update(world);
        forget_unused(world, &[old]);
    }
}

/// For the `initialize` of a component that others take their collision shape from.
pub(super) fn attach(ctx: &mut Context<'_>) {
    ctx.resources.get_or_default::<Physics3D>().prepare_with(update, super::made_of);
}

/// The first component of its type that is switched on.
fn first<'a, T: Component>(world: &'a World, entity: &Entity) -> Option<&'a T> {
    let info = entity.component_infos().find(|c| c.enabled && is::<T>(c))?;
    world.component(info.id)
}

/// Reading its type is much cheaper than looking the component up.
fn is<T: Component>(info: &ComponentInfo) -> bool {
    info.type_id == TypeId::of::<T>()
}

/// The block that `entity` is, if it is one of its own and not a part of another one.
fn whole_block<'a>(world: &'a World, entity: &Entity) -> Option<&'a PrototypeBlock3D> {
    let block = first::<PrototypeBlock3D>(world, entity)?;
    (block.csg == BlockCsg3D::None || !parent_block(world, entity)).then_some(block)
}

fn parent_block(world: &World, entity: &Entity) -> bool {
    entity.parent().and_then(|parent| world.entity(parent)).is_some_and(|parent| {
        first::<PrototypeBlock3D>(world, parent).is_some() ||
            parent.enabled_components::<super::BlockMesh3D>().any(|block| !block.mesh.is_empty())
    })
}

/// The children that act on the block `entity` is, in document order.
fn parts<'a>(
    world: &'a World,
    entity: &'a Entity,
) -> impl Iterator<Item = (EntityId, &'a Entity, &'a PrototypeBlock3D, CsgOperation)> {
    entity.children().iter().filter_map(|id| {
        let entity = world.entity(*id)?;
        let block = first::<PrototypeBlock3D>(world, entity)?;
        let operation = match block.csg {
            BlockCsg3D::None => return None,
            BlockCsg3D::Subtract => CsgOperation::Subtract,
            BlockCsg3D::Union => CsgOperation::Union,
        };
        Some((*id, entity, block, operation))
    })
}

/// The block of an entity with everything that is cut out of it or joined to it, to be cooked as one mesh. Each
/// slot has the name of a prototype material.
///
/// `None` if the entity has no block that is switched on, or one that makes no mesh of its own: a part of its
/// parent, or a hole in nothing.
pub fn block_tree(world: &World, id: EntityId) -> Option<BlockTree> {
    let entity = world.entity(id)?;
    let block = whole_block(world, entity).filter(|block| block.csg != BlockCsg3D::Subtract)?;
    Some(tree(world, entity, block, false))
}

/// With `solid` without the parts that are joined on but that nothing collides with.
fn tree(world: &World, entity: &Entity, block: &PrototypeBlock3D, solid: bool) -> BlockTree {
    let mut tree = BlockTree::new(block.spec(), &block.material);
    tree.parts = block_parts(world, entity, solid);
    tree
}

pub(super) fn block_parts(world: &World, entity: &Entity, solid: bool) -> Vec<BlockPart> {
    parts(world, entity).filter_map(|(_, entity, block, operation)| {
        let joined = operation == CsgOperation::Union;
        if solid && joined && !block.collision {
            return None;
        }
        Some(BlockPart {
            name: entity.name.clone(),
            operation,
            transform: place(entity).matrix().into(),
            block: self::tree(world, entity, block, solid && joined),
        })
    }).collect()
}

fn place(entity: &Entity) -> Transform3D {
    entity.transform3d().copied().unwrap_or_default()
}

/// Calls `each` for the block and everything that acts on it, until it says no.
fn walk(
    world: &World,
    id: EntityId,
    entity: &Entity,
    block: &PrototypeBlock3D,
    each: &mut dyn FnMut(EntityId, &PrototypeBlock3D, Transform3D) -> bool,
) -> bool {
    each(id, block, place(entity))
        && parts(world, entity).all(|(id, entity, block, _)| walk(world, id, entity, block, each))
}

/// A block with parts that isn't as it was, and its shape or the reason why there is none.
struct Recut {
    id: EntityId,
    cut: Cut,
    shape: Option<Result<ShapeData, CsgError>>,
}

/// What has to be done about a block with parts. `None` if it is as it was.
fn recut(
    world: &World,
    physics: &Physics3D,
    id: EntityId,
    block: &PrototypeBlock3D,
    old: Option<&Cut>,
) -> Option<Recut> {
    let entity = world.entity(id)?;
    if let Some(old) = old {
        let mut seen = old.seen.iter().enumerate();
        // Where the block itself is makes no difference to its shape.
        let mut same = |id: EntityId, block: &PrototypeBlock3D, at: Transform3D| {
            seen.next().is_some_and(|(i, old)| old.0 == id && old.1 == *block && (i == 0 || old.2 == at))
        };
        let all = walk(world, id, entity, block, &mut same);
        if all && seen.next().is_none() && old.key.is_none_or(|key| physics.shapes().get(key).is_some()) {
            return None;
        }
    }
    let mut seen = Vec::new();
    walk(world, id, entity, block, &mut |id, block, at| {
        seen.push((id, block.clone(), at));
        true
    });
    let tree = tree(world, entity, block, true);
    let mut hash = Hasher::new();
    hash.update(b"horizon cut block");
    hash_tree(&tree, &mut hash);
    let key = ShapeKey(hash.finalize().into());
    if physics.shapes().get(key).is_some() {
        return Some(Recut { id, cut: Cut { seen, key: Some(key) }, shape: None });
    }
    let shape = tree.mesh().map(|mesh| ShapeData::Mesh {
        positions: mesh.positions.iter().map(|p| p.to_array()).collect(),
        indices: mesh.indices.into(),
    });
    let last = old.and_then(|old| old.key).filter(|key| physics.shapes().get(*key).is_some());
    let key = if shape.is_ok() { Some(key) } else { last };
    Some(Recut { id, cut: Cut { seen, key }, shape: Some(shape) })
}

fn hash_tree(tree: &BlockTree, hash: &mut Hasher) {
    // Every number in it is written with all the digits it needs, and the parts in brackets.
    hash.update(format!("{:?}[", tree.spec).as_bytes());
    for part in &tree.parts {
        hash.update(&[part.operation as u8]);
        part.transform.to_cols_array().iter().for_each(|number| _ = hash.update(&number.to_le_bytes()));
        hash_tree(&part.block, hash);
    }
    hash.update(b"]");
}

enum Change {
    Add(EntityId, ShapeKey),
    Set(ComponentId, ShapeKey),
    Remove(ComponentId),
    Geometry(ComponentId, Option<ShapeKey>),
}

/// For when something else than the world has changed that shapes come from.
fn look_at_everything(world: &mut World) {
    world.resources.get_or_default::<MeshShapes3D>().seen = SeenChanges::default();
}

impl MeshShapes3D {
    /// Finds the entities whose shapes may be other ones now, in the order of their ids.
    fn find_changed(&mut self, world: &World, losses: u64) {
        self.ids.clear();
        if losses != self.losses {
            (self.seen, self.losses) = (SeenChanges::default(), losses);
        }
        let Some(changes) = world.changes_since(&mut self.seen) else {
            self.gone = GONE;
            self.ids.extend(world.iter().map(|(id, _)| id));
            self.ids.sort_unstable();
            return;
        };
        for slot in changes {
            let Some((id, entity)) = world.entity_in(slot) else {
                self.gone += 1;
                continue;
            };
            self.ids.push(id);
            // A block is a part of the one above it or one of its own, and that one is cut by what is below it. When one
            // below it comes or goes, that is a change of the one above, too.
            self.ids.extend_from_slice(entity.children());
            let mut above = entity.parent();
            while let Some(id) = above {
                self.ids.push(id);
                above = world.parent_of(id).flatten();
            }
        }
        self.ids.sort_unstable();
        self.ids.dedup();
    }
}

/// What has to be done so that everything has the shape it should.
#[derive(Default)]
struct Found {
    changes: Vec<Change>,
    /// Blocks whose shape isn't there yet.
    missing: Vec<(EntityId, ShapeKey)>,
    recuts: Vec<Recut>,
}

/// Gives every block that collides its collider, and every `Collider3D` that takes its shape from a sibling
/// that shape. It costs what has changed, and in a world where nothing did it allocates nothing.
pub(super) fn update(world: &mut World) {
    super::terrain::update(world);
    super::path_meshes::update(world);
    let Some(losses) = world.resources.get::<Physics3D>().map(|physics| physics.shapes().losses()) else { return };
    // Taken out for as long as the world is read.
    let mut known = std::mem::take(world.resources.get_or_default::<MeshShapes3D>());
    known.find_changed(world, losses);
    let ids = std::mem::take(&mut known.ids);
    let found = find(world, &mut known, &ids);
    known.ids = ids;
    carry_out(world, known, found);
}

fn find(world: &World, known: &mut MeshShapes3D, ids: &[EntityId]) -> Found {
    let mut found = Found::default();
    let Found { changes, missing, recuts } = &mut found;
    let Some(physics) = world.resources.get::<Physics3D>() else { return found };
    for &id in ids {
        let Some(entity) = world.entity(id) else { continue };
        let matters =
            |c: ComponentInfo| is::<PrototypeBlock3D>(&c) || is::<BlockCollider3D>(&c) || is::<Collider3D>(&c);
        if known.cuts.is_empty() && !entity.component_infos().any(matters) {
            continue;
        }
        let block = first::<PrototypeBlock3D>(world, entity).filter(|_| !super::cut_replaces_block(entity));
        let whole = block.and_then(|_| whole_block(world, entity));
        let mut own = None;
        let mut shaped = false;
        for info in entity.component_infos() {
            if is::<BlockCollider3D>(&info) {
                own = world.component::<BlockCollider3D>(info.id).map(|collider| (info.id, collider.geometry));
            }
            shaped |= is::<Collider3D>(&info) && world.component::<Collider3D>(info.id).is_some_and(takes_shape);
        }
        // A hole is nothing to walk into, and a part is walked into with the block it belongs to.
        let solid = whole.filter(|block| block.collision && block.csg != BlockCsg3D::Subtract);
        let wanted = block.filter(|_| solid.is_some() || shaped);
        let cut = wanted.and(whole).filter(|_| parts(world, entity).next().is_some());
        let key = if let Some(block) = cut {
            match recut(world, physics, id, block, known.cuts.get(&id)) {
                Some(recut) => {
                    let key = recut.cut.key;
                    recuts.push(recut);
                    key
                }
                None => known.cuts.get(&id).and_then(|cut| cut.key),
            }
        } else {
            if !known.cuts.is_empty() {
                known.cuts.remove(&id);
            }
            wanted.map(|block| known.block(id, block))
        };
        if let Some(key) = key.filter(|_| cut.is_none()).filter(|key| physics.shapes().get(*key).is_none()) {
            missing.push((id, key));
        }
        match (own, key.filter(|_| solid.is_some())) {
            (None, Some(key)) => changes.push(Change::Add(id, key)),
            (Some((own, old)), Some(key)) if old != key => changes.push(Change::Set(own, key)),
            (Some((own, _)), None) => changes.push(Change::Remove(own)),
            _ => {}
        }
        if !shaped {
            continue;
        }
        let geometry = match first::<Mesh3D>(world, entity) {
            Some(mesh) => known.get(&mesh.asset),
            None if key.is_some() || cut.is_some() => key,
            // Whoever made it has filled it in.
            None => continue,
        };
        for info in entity.component_infos() {
            let collider = world.component::<Collider3D>(info.id).filter(|c| takes_shape(c));
            if collider.is_some_and(|c| c.geometry != geometry) {
                changes.push(Change::Geometry(info.id, geometry));
            }
        }
    }
    found
}

/// How much would still be done if every entity was looked at.
#[cfg(test)]
pub(super) fn left_to_do(world: &mut World) -> usize {
    let mut known = std::mem::take(world.resources.get_or_default::<MeshShapes3D>());
    let ids: Vec<_> = world.iter().map(|(id, _)| id).collect();
    let Found { changes, missing, recuts } = find(world, &mut known, &ids);
    *world.resources.get_or_default() = known;
    changes.len() + missing.len() + recuts.len()
}

fn carry_out(world: &mut World, mut known: MeshShapes3D, Found { changes, missing, recuts }: Found) {
    if !changes.is_empty() || !missing.is_empty() || !recuts.is_empty() || known.gone >= GONE {
        let MeshShapes3D { blocks, cuts, left, gone, .. } = &mut known;
        *gone = 0;
        let mut stays = |id: EntityId, key: Option<ShapeKey>| {
            let stays = world.contains(id);
            left.extend(key.filter(|_| !stays));
            stays
        };
        blocks.retain(|id, (_, key)| stays(*id, Some(*key)));
        cuts.retain(|id, cut| stays(*id, cut.key));
    }
    let too_many = if known.left.len() > 2 * LEFT { known.left.len() - LEFT } else { 0 };
    let unused: Vec<ShapeKey> = known.left.drain(..too_many).collect();
    for Recut { id, cut, shape } in recuts {
        let name = |id| world.entity(id).map_or("", |entity| entity.name.as_str());
        let message = match &shape {
            Some(Err(problem)) if cut.key.is_some() => {
                Some(format!("The block '{}' keeps the collider it had: {problem}", name(id)))
            }
            Some(Err(problem)) => Some(format!("The block '{}' has no collider: {problem}", name(id))),
            _ => None,
        };
        let key = cut.key;
        known.cuts.insert(id, cut);
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { continue };
        if let (Some(key), Some(Ok(shape))) = (key, shape) {
            physics.shapes_mut().insert(key, shape);
        }
        if let Some(message) = message {
            physics.report(id, message);
        }
    }
    *world.resources.get_or_default() = known;
    if !changes.is_empty() || !missing.is_empty() {
        apply(world, changes, missing);
    }
    forget_unused(world, &unused);
}

fn takes_shape(collider: &Collider3D) -> bool {
    matches!(collider.shape, ColliderShape3D::Convex | ColliderShape3D::Mesh)
}

fn apply(world: &mut World, changes: Vec<Change>, missing: Vec<(EntityId, ShapeKey)>) {
    for (id, key) in missing {
        let block = world.entity(id).and_then(|entity| first::<PrototypeBlock3D>(world, entity));
        let Some(block) = block else { continue };
        let spec = block.spec();
        let problem = blockout3d::shape::check(&spec).err();
        // One that can't be built stands in the registry without pieces, so it is only looked at once.
        let pieces = match problem {
            Some(_) => Vec::new(),
            None => spec.collider().pieces.into_iter().map(piece).collect(),
        };
        let message = problem.map(|problem| {
            let name = world.entity(id).map_or("", |entity| entity.name.as_str());
            format!("The block '{name}' has no collider: {problem}")
        });
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { return };
        physics.shapes_mut().insert(key, ShapeData::Pieces(pieces));
        if let Some(message) = message {
            physics.report(id, message);
        }
    }
    let mut old = Vec::new();
    for change in changes {
        match change {
            Change::Add(id, geometry) => {
                world.add(id, BlockCollider3D { geometry, layer: 1 });
            }
            Change::Set(id, key) => {
                if let Some(collider) = world.component_mut::<BlockCollider3D>(id) {
                    old.push(std::mem::replace(&mut collider.geometry, key));
                }
            }
            Change::Remove(id) => {
                old.extend(world.component::<BlockCollider3D>(id).map(|collider| collider.geometry));
                world.remove(id);
            }
            Change::Geometry(id, geometry) => {
                if let Some(collider) = world.component_mut::<Collider3D>(id) {
                    old.extend(std::mem::replace(&mut collider.geometry, geometry));
                }
            }
        }
    }
    forget_unused(world, &old);
}

/// Dragging the size of a block makes a new shape at every step, and only the last one is of use.
pub(crate) fn forget_unused(world: &mut World, old: &[ShapeKey]) {
    if old.is_empty() {
        return;
    }
    let mut unused: HashSet<ShapeKey> = old.iter().copied().collect();
    // A cooked mesh stays for the colliders that are still to come.
    if let Some(shapes) = world.resources.get::<MeshShapes3D>() {
        unused.retain(|key| !shapes.meshes.values().any(|mesh| mesh == key));
    }
    for (_, entity) in world.iter() {
        for info in entity.component_infos() {
            let used = if is::<BlockCollider3D>(&info) {
                world.component::<BlockCollider3D>(info.id).map(|c| c.geometry)
            } else if is::<Collider3D>(&info) {
                world.component::<Collider3D>(info.id).and_then(|c| c.geometry)
            } else {
                None
            };
            if let Some(key) = used {
                unused.remove(&key);
            }
        }
    }
    if let Some(physics) = world.resources.get_mut::<Physics3D>() {
        for key in unused {
            physics.shapes_mut().remove(key);
        }
    }
}

/// Names the collider of a block. Equal blocks have equal names.
pub(super) fn block_key(block: &PrototypeBlock3D) -> ShapeKey {
    let PrototypeBlock3D { shape, size, steps, open_below, sides, thickness, angle, radius, .. } = block;
    let mut bytes = [0; 34 * 4];
    let mut numbers = [0.0; 30];
    numbers[..6].copy_from_slice(&[size.x, size.y, size.z, *thickness, *angle, *radius]);
    let walls = [block.opening, block.opening_back, block.opening_left, block.opening_right];
    let openings = walls.into_iter().chain([block.opening_floor, block.opening_ceiling]);
    for (place, opening) in numbers[6..].as_chunks_mut::<4>().0.iter_mut().zip(openings) {
        *place = opening.to_array();
    }
    let words = [*shape as u32, (*steps).into(), (*sides).into(), (*open_below).into()].into_iter().chain(numbers.map(f32::to_bits));
    debug_assert_eq!(size_of_val(&numbers) + 4 * 4, bytes.len());
    for (place, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *place = word.to_le_bytes();
    }
    ShapeKey(blake3::hash(&bytes).into())
}

fn piece(piece: ColliderPiece) -> ShapePiece {
    match piece {
        ColliderPiece::Box { center, rotation, half_extent } => ShapePiece::Box { center, rotation, half_extent },
        ColliderPiece::Ball { center, radius } => ShapePiece::Ball { center, radius },
        ColliderPiece::Cylinder { center, half_height, radius } => ShapePiece::Cylinder { center, half_height, radius },
        ColliderPiece::Capsule { center, half_height, radius } => ShapePiece::Capsule { center, half_height, radius },
        ColliderPiece::Convex { points } => ShapePiece::Convex { points },
    }
}
