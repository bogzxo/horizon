//! Lets an entity go with a bone of its parent, such as a sword with a hand.

use glam::{Affine3A, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::scene::{Component, Context, Entity, EntityId, Transform3D, World};

use super::{Animator3D, NaniteMesh3D, Rigs3D, place};

/// Puts its entity where a bone of the parent is, turned like it, in every tick. The parent has the
/// [`NaniteMesh3D`] with the bone and the [`Animator3D`] that moves it. The size of the entity stays its own.
///
/// Whatever needs another place or turn in the hand is a child of this entity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoneAttachment3D {
    /// The name of a node in the model's file. Without a bone of that name the entity stays where it is.
    pub bone: String,
}

impl Component for BoneAttachment3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        self.follow(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        self.follow(ctx);
    }
    /// The entity changes only while the bone does, and then the animator says so.
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl BoneAttachment3D {
    /// Once every animator has done its tick, whichever comes first in the scene.
    fn follow(&self, ctx: &mut Context<'_>) {
        let id = ctx.entity;
        ctx.commands.defer(move |world| attach_to_bone(world, id));
    }
}

/// Puts an entity with a [`BoneAttachment3D`] where its bone is now. An editor does this itself, because its world has no
/// ticks.
pub fn attach_to_bone(world: &mut World, id: EntityId) {
    let Some((position, rotation)) = place_of(world, id) else { return };
    // Asking for the entity to change it counts as a change.
    let is_there = |at: &Transform3D| (at.position, at.rotation) == (position, rotation);
    if world.entity(id).and_then(Entity::transform3d).is_none_or(is_there) {
        return;
    }
    if let Some(transform) = world.entity_mut(id).and_then(Entity::transform3d_mut) {
        (transform.position, transform.rotation) = (position, rotation);
    }
}

fn place_of(world: &World, id: EntityId) -> Option<(Vec3, Quat)> {
    let entity = world.entity(id)?;
    let name = &entity.get::<BoneAttachment3D>()?.bone;
    let parent = world.entity(entity.parent()?)?;
    let rig = world.resources.get::<Rigs3D>()?.get(&parent.get::<NaniteMesh3D>()?.asset)?;
    bone_place(rig, parent.get(), name)
}

/// Where a bone is in the space of its model after the last tick, and how it is turned. Without an animator at rest.
pub fn bone_place(rig: &Rig, animator: Option<&Animator3D>, name: &str) -> Option<(Vec3, Quat)> {
    let mut at = Some(rig.joints.iter().position(|joint| joint.name == name)?);
    let (mut pose, mut other) = (vec![], vec![]);
    match animator {
        Some(animator) => animator.pose(rig, 1.0, &mut pose, &mut other),
        None => pose = rig.rest(),
    }
    let mut place = Affine3A::IDENTITY;
    while let Some(joint) = at {
        place = pose.get(joint)?.matrix() * place;
        at = rig.joints[joint].parent.map(|parent| parent as usize);
    }
    // Models have bones of any size, which may be uneven or mirrored. Only the turn counts.
    let m = place.matrix3;
    let x = Vec3::from(m.x_axis).normalize_or(Vec3::X);
    let y = Vec3::from(m.y_axis).reject_from_normalized(x).normalize_or(x.any_orthonormal_vector());
    let found = (Vec3::from(place.translation), Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).normalize());
    (found.0.is_finite() && found.1.is_finite()).then_some(found)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::assets3d::AssetPath;
    use crate::components3d::provide_rig;
    use crate::render3d::nanite::mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Track};
    use crate::scene::Spatial;

    /// An arm twice as large as it should be, whose hand is a metre up and turns by a radian a second.
    fn rig() -> Arc<Rig> {
        let joint = |name: &str, parent, rest| Joint { name: name.into(), parent, rest };
        let keys = Keys {
            between: Between::Linear,
            times: vec![0.0, 2.0],
            values: vec![Quat::IDENTITY, Quat::from_rotation_z(2.0)],
        };
        Arc::new(Rig {
            joints: vec![
                joint("Arm", None, Placement { scale: Vec3::splat(2.0), ..Placement::IDENTITY }),
                joint("Hand", Some(0), Placement { translation: Vec3::Y * 0.5, ..Placement::IDENTITY }),
            ],
            bones: vec![],
            clips: vec![Clip { name: "Swing".into(), seconds: 2.0, tracks: vec![(0, Track::Rotation(keys))] }],
        })
    }

    #[test]
    fn a_sword_goes_with_the_hand() {
        let mut world = World::new();
        let hero = world.spawn("Hero");
        world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::X * 10.0)));
        let asset = AssetPath::new("hero.glb");
        let sword = world.spawn_child(hero, "Sword").unwrap();
        world.set_spatial(sword, Spatial::D3(Transform3D { scale: Vec3::splat(3.0), ..Transform3D::at(Vec3::Z) }));
        world.add(sword, BoneAttachment3D { bone: "Hand".into() });
        world.add(hero, NaniteMesh3D { asset: asset.clone(), ..Default::default() });
        world.add(hero, Animator3D::new("Swing"));
        let place = |world: &World| *world.entity(sword).unwrap().transform3d().unwrap();
        world.fixed_update(0.5);
        assert_eq!(place(&world).position, Vec3::Z, "without the model it stays where it is");

        provide_rig(&mut world, &asset, Some(&rig()));
        world.fixed_update(0.5);
        // After the tick of the animator, not one tick behind it.
        let is = place(&world);
        assert!(is.position.distance(Quat::from_rotation_z(1.0) * Vec3::Y) < 1e-5, "{is:?}");
        assert!(is.rotation.angle_between(Quat::from_rotation_z(1.0)) < 1e-3, "{is:?}");
        assert_eq!(is.scale, Vec3::splat(3.0));
        let there = world.world_matrix(sword).unwrap().translation;
        assert!((there.x - 10.0 + 1f32.sin()).abs() < 1e-5, "{there}");

        world.get_mut::<BoneAttachment3D>(sword).unwrap().bone = "Tail".into();
        world.fixed_update(0.5);
        assert_eq!(place(&world), is, "a bone that isn't there moves nothing");
    }
}
