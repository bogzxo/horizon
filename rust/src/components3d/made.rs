//! What a thing is made of, whoever says it. This is the only place that knows where to look.

use glam::Vec3;

use crate::nature::MadeOf;
use crate::physics3d::Collider3D;
use crate::scene::{Component, Entity, EntityId, World};

use super::{Ground3D, GroundLayer3D, GroundMasks3D, Material3D, NaniteMesh3D, PrototypeBlock3D};

/// What an entity is made of. [`Auto`](MadeOf::Auto) when nobody knows.
///
/// With a place in the world it is what lies there. The collider says it first, then the layer that is painted there, the
/// material and the block, and where all of them say `auto`, a word in a name: of the layer, the tag, the entity, the material
/// or the file of the model.
pub fn made_of(world: &World, on: EntityId, at: Option<Vec3>) -> MadeOf {
    made_of_painted(world, on, || painted(world, on, at?))
}

/// The same for whoever knows better than the world what is painted there.
pub(crate) fn made_of_painted(world: &World, on: EntityId, painted: impl FnOnce() -> Option<MadeOf>) -> MadeOf {
    let Some(entity) = world.entity(on) else { return MadeOf::Auto };
    said(entity, |collider: &Collider3D| collider.made_of)
        .or_else(painted)
        .or_else(|| said(entity, |material: &Material3D| material.made_of))
        .or_else(|| said(entity, |block: &PrototypeBlock3D| block.made_of))
        .or_else(|| named(entity))
        .unwrap_or_default()
}

/// What the collider alone says.
pub(crate) fn collider_made_of(entity: &Entity) -> Option<MadeOf> {
    said(entity, |collider: &Collider3D| collider.made_of)
}

fn said<T: Component>(entity: &Entity, of: impl Fn(&T) -> MadeOf) -> Option<MadeOf> {
    entity.enabled_components::<T>().find_map(|one| of(one).known())
}

fn painted(world: &World, on: EntityId, at: Vec3) -> Option<MadeOf> {
    let layer = Ground3D::under(world, on, at)?.layer;
    let own = layer.and_then(|layer| world.component::<GroundLayer3D>(layer)?.made_of.known());
    own.or_else(|| {
        let none = GroundMasks3D::default();
        let masks = world.resources.get::<GroundMasks3D>().unwrap_or(&none);
        MadeOf::of_name(Ground3D::asked(world, on)?.under(masks, at)?.0)
    })
}

fn named(entity: &Entity) -> Option<MadeOf> {
    let file = |mesh: &NaniteMesh3D| {
        let path = mesh.asset.as_str();
        MadeOf::of_name(path.rsplit(['/', '\\']).next()?.split('.').next()?)
    };
    (entity.tags.iter().find_map(|tag| MadeOf::of_name(tag)))
        .or_else(|| MadeOf::of_name(&entity.name))
        .or_else(|| entity.enabled_components::<PrototypeBlock3D>().find_map(|block| MadeOf::of_name(&block.material)))
        .or_else(|| entity.enabled_components::<Material3D>().find_map(|material| MadeOf::of_name(&material.slot)))
        .or_else(|| entity.enabled_components::<NaniteMesh3D>().find_map(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::AssetPath;

    #[test]
    fn whoever_says_it_first_counts() {
        let mut world = World::new();
        let id = world.spawn("Old_Planks-02");
        assert_eq!(made_of(&world, id, None), MadeOf::Wood);
        world.add(id, NaniteMesh3D { asset: AssetPath::new("models/iron_gate.glb"), ..Default::default() });
        assert_eq!(made_of(&world, id, None), MadeOf::Wood, "its name comes before the file");
        world.entity_mut(id).unwrap().name = "Thing".into();
        assert_eq!(made_of(&world, id, None), MadeOf::Metal);
        world.add(id, PrototypeBlock3D { made_of: MadeOf::Ice, ..Default::default() });
        assert_eq!(made_of(&world, id, None), MadeOf::Ice);
        world.add(id, Material3D { made_of: MadeOf::Glass, ..Default::default() });
        assert_eq!(made_of(&world, id, None), MadeOf::Glass);
        // The base of a painted ground lies everywhere without a mask.
        world.add(id, Ground3D::default());
        world.add(id, GroundLayer3D { made_of: MadeOf::Mud, ..Default::default() });
        assert_eq!(made_of(&world, id, None), MadeOf::Glass);
        assert_eq!(made_of(&world, id, Some(Vec3::ONE)), MadeOf::Mud);
        world.add(id, Collider3D { made_of: MadeOf::Brick, ..Default::default() });
        assert_eq!(made_of(&world, id, Some(Vec3::ONE)), MadeOf::Brick);
        world.destroy(id);
        assert_eq!(made_of(&world, id, None), MadeOf::Auto);
    }
}
