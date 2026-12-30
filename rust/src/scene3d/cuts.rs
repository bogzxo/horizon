//! Blocks that are cut out of each other or joined together. Such a block is one mesh, and
//! [`block_tree`](crate::components3d::block_tree) says of what.

use crate::blockout3d::csg::{BlockTree, CsgOperation};
use crate::components3d::{BlockCsg3D, PrototypeBlock3D};
use crate::scene::{ComponentId, Entity, World};

/// How a block is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    /// By itself.
    Whole,
    /// As one mesh with the children that act on it.
    Cut,
    /// Not at all: it is in the mesh of its parent, or a hole in nothing.
    Part,
}

pub(super) fn role(world: &World, entity: &Entity, id: ComponentId, block: &PrototypeBlock3D) -> Role {
    // Only the first block of an entity acts on others or has others act on it.
    let is_first = first(world, entity).is_some_and(|(first, _)| first == id);
    let parent = || entity.parent().and_then(|id| world.entity(id)).is_some_and(|parent| {
        first(world, parent).is_some()
            || parent.enabled_components::<crate::components3d::BlockMesh3D>().any(|block| !block.mesh.is_empty())
    });
    if block.csg == BlockCsg3D::Subtract || (is_first && block.csg != BlockCsg3D::None && parent()) {
        Role::Part
    } else if is_first && parts(world, entity).next().is_some() {
        Role::Cut
    } else {
        Role::Whole
    }
}

/// Whether `block_tree` would give the same tree again. Doesn't allocate. Names only matter in messages.
pub(super) fn is_as_it_was(world: &World, entity: &Entity, block: &PrototypeBlock3D, tree: &BlockTree) -> bool {
    let mut seen = tree.parts.iter();
    tree.slot == *block.material
        && tree.spec == block.spec()
        && parts(world, entity).all(|(entity, block, operation)| {
            let transform = entity.transform3d().copied().unwrap_or_default().matrix().into();
            seen.next().is_some_and(|part| {
                part.operation == operation
                    && part.transform == transform
                    && is_as_it_was(world, entity, block, &part.block)
            })
        })
        && seen.next().is_none()
}

/// The block of an entity that acts on others or has others act on it.
pub(super) fn first<'w>(world: &'w World, entity: &Entity) -> Option<(ComponentId, &'w PrototypeBlock3D)> {
    super::extract::component::<PrototypeBlock3D>(world, entity)
}

/// The children that act on the block of an entity, in document order.
fn parts<'w>(
    world: &'w World,
    entity: &'w Entity,
) -> impl Iterator<Item = (&'w Entity, &'w PrototypeBlock3D, CsgOperation)> {
    entity.children().iter().filter_map(|id| {
        let entity = world.entity(*id)?;
        let (_, block) = first(world, entity)?;
        let operation = match block.csg {
            BlockCsg3D::None => return None,
            BlockCsg3D::Subtract => CsgOperation::Subtract,
            BlockCsg3D::Union => CsgOperation::Union,
        };
        Some((entity, block, operation))
    })
}
