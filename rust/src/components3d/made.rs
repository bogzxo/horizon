//! What a thing is made of, whoever says it. This is the only place that knows where to look.

use glam::Vec3;

use crate::nature::SurfaceType;
use crate::physics3d::{Collider3D, Physics3D};
use crate::scene::{Component, Entity, EntityId, World};

use super::{up_at, Terrain3D, TerrainLayer3D, GroundMasks3D, Material3D, Mesh3D, PrototypeBlock3D};

/// What an entity is made of. [`Auto`](SurfaceType::Auto) when nobody knows.
///
/// With a place in the world it is what lies there. The collider says it first, then the layer that is painted there, the
/// material and the block, and where all of them say `auto`, a word in a name: of the layer, the tag, the entity, the material
/// or the file of the model.
pub fn made_of(world: &World, on: EntityId, at: Option<Vec3>) -> SurfaceType {
    made_of_painted(world, on, || painted(world, on, at?))
}

/// The same for whoever knows better than the world what is painted there.
pub(crate) fn made_of_painted(world: &World, on: EntityId, painted: impl FnOnce() -> Option<SurfaceType>) -> SurfaceType {
    let Some(entity) = world.entity(on) else { return SurfaceType::Auto };
    said(entity, |collider: &Collider3D| collider.surface)
        .or_else(painted)
        .or_else(|| said(entity, |material: &Material3D| material.surface))
        .or_else(|| said(entity, |block: &PrototypeBlock3D| block.surface))
        .or_else(|| named(entity))
        .unwrap_or_default()
}

/// What the collider alone says.
pub(crate) fn collider_made_of(entity: &Entity) -> Option<SurfaceType> {
    said(entity, |collider: &Collider3D| collider.surface)
}

fn said<T: Component>(entity: &Entity, of: impl Fn(&T) -> SurfaceType) -> Option<SurfaceType> {
    entity.enabled_components::<T>().find_map(|one| of(one).known())
}

fn painted(world: &World, on: EntityId, at: Vec3) -> Option<SurfaceType> {
    let layer = Terrain3D::under(world, on, at)?.layer;
    let own = layer.and_then(|layer| world.component::<TerrainLayer3D>(layer)?.surface.known());
    own.or_else(|| {
        let none = GroundMasks3D::default();
        let masks = world.resources.get::<GroundMasks3D>().unwrap_or(&none);
        let ground = Terrain3D::asked(world, on)?;
        let physics = world.resources.get::<Physics3D>().filter(|_| ground.asks_for_slope());
        SurfaceType::of_name(ground.under(masks, at, physics.and_then(|physics| up_at(physics, on, at)))?.0)
    })
}

fn named(entity: &Entity) -> Option<SurfaceType> {
    let file = |mesh: &Mesh3D| {
        let path = mesh.asset.as_str();
        SurfaceType::of_name(path.rsplit(['/', '\\']).next()?.split('.').next()?)
    };
    (entity.tags.iter().find_map(|tag| SurfaceType::of_name(tag)))
        .or_else(|| SurfaceType::of_name(&entity.name))
        .or_else(|| entity.enabled_components::<PrototypeBlock3D>().find_map(|block| SurfaceType::of_name(&block.material)))
        .or_else(|| entity.enabled_components::<Material3D>().find_map(|material| SurfaceType::of_name(&material.slot)))
        .or_else(|| entity.enabled_components::<Mesh3D>().find_map(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::AssetPath;

    #[test]
    fn whoever_says_it_first_counts() {
        let mut world = World::new();
        let id = world.spawn("Old_Planks-02");
        assert_eq!(made_of(&world, id, None), SurfaceType::Wood);
        world.add(id, Mesh3D { asset: AssetPath::new("models/iron_gate.glb"), ..Default::default() });
        assert_eq!(made_of(&world, id, None), SurfaceType::Wood, "its name comes before the file");
        world.entity_mut(id).unwrap().name = "Thing".into();
        assert_eq!(made_of(&world, id, None), SurfaceType::Metal);
        world.add(id, PrototypeBlock3D { surface: SurfaceType::Ice, ..Default::default() });
        assert_eq!(made_of(&world, id, None), SurfaceType::Ice);
        world.add(id, Material3D { surface: SurfaceType::Glass, ..Default::default() });
        assert_eq!(made_of(&world, id, None), SurfaceType::Glass);
        // The base of a painted ground lies everywhere without a mask.
        world.add(id, Terrain3D::default());
        world.add(id, TerrainLayer3D { surface: SurfaceType::Mud, ..Default::default() });
        assert_eq!(made_of(&world, id, None), SurfaceType::Glass);
        assert_eq!(made_of(&world, id, Some(Vec3::ONE)), SurfaceType::Mud);
        world.add(id, Collider3D { surface: SurfaceType::Brick, ..Default::default() });
        assert_eq!(made_of(&world, id, Some(Vec3::ONE)), SurfaceType::Brick);
        world.destroy(id);
        assert_eq!(made_of(&world, id, None), SurfaceType::Auto);
    }
}
