//! `horizon-player --from StartNorth`: the game begins where a marker stands, and not where the scene has the player.

use crate::scene::{EntityId, World};

/// The tag of who plays.
const PLAYER: &str = "player";

/// Puts the entity tagged `player` where the one called `place` is, looking the same way. A name with dots leads down
/// to one inside others, as in `Yard.StartNorth`. `Ok(false)` as long as nobody has the tag, since a script may still
/// be about to spawn who plays.
pub fn begin_from(world: &mut World, place: &str) -> Result<bool, String> {
    let there = find(world, place).ok_or_else(|| format!("The scene has nothing called '{place}' to begin from."))?;
    let Some(player) = world.find_by_tag(PLAYER) else { return Ok(false) };
    if player == there {
        return Ok(true);
    }
    let is_solid = |id| world.entity(id).is_some_and(|entity| entity.transform3d().is_some());
    let moved = if is_solid(player) {
        // A place without a position of its own is where its parent is.
        world.world_matrix(there).zip(world.world_matrix(player)).is_some_and(|(goal, own)| {
            let (scale, turned, _) = own.to_scale_rotation_translation();
            let (_, goal_turned, at) = goal.to_scale_rotation_translation();
            // Somebody who stands stays upright, also at a place that leans.
            let ahead = goal_turned * -glam::Vec3::Z;
            let turned = if ahead.x.hypot(ahead.z) > 1e-3 {
                glam::Quat::from_rotation_y((-ahead.x).atan2(-ahead.z))
            } else {
                turned
            };
            world.set_world_matrix(player, glam::Affine3::from_scale_rotation_translation(scale, turned, at))
        })
    } else {
        let at = world.world_position(there).filter(|_| !is_solid(there));
        at.is_some_and(|at| world.set_world_position(player, at))
    };
    if !moved {
        return Err(format!("'{place}' is nowhere, or whoever plays is, so the game can't begin there."));
    }
    // Nobody saw them on the way.
    world.snap(player);
    Ok(true)
}

fn find(world: &World, place: &str) -> Option<EntityId> {
    let mut names = place.split('.');
    let first = names.next()?;
    let mut found = world.find(first)?;
    for name in names {
        let mut below = world.children_of(found)?.iter().copied();
        found = below.find(|&id| world.entity(id).is_some_and(|entity| entity.name == name))?;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Spatial, Transform3D};
    use glam::{Quat, Vec3};

    fn solid(world: &mut World, name: &str, at: Vec3, turned: f32) -> EntityId {
        let id = world.spawn(name);
        let pose = Transform3D { rotation: Quat::from_rotation_y(turned.to_radians()), ..Transform3D::at(at) };
        world.set_spatial(id, Spatial::D3(pose));
        id
    }

    #[test]
    fn the_player_stands_at_the_marker_and_looks_its_way() {
        let mut world = World::new();
        let yard = solid(&mut world, "Yard", Vec3::new(10.0, 0.0, 0.0), 90.0);
        let start = world.spawn_child(yard, "Start").unwrap();
        world.set_spatial(start, Spatial::D3(Transform3D::at(Vec3::new(0.0, 1.0, -2.0))));
        solid(&mut world, "Start", Vec3::ZERO, 0.0);
        assert_eq!(begin_from(&mut world, "Yard.Start"), Ok(false), "nobody plays yet");
        let hero = solid(&mut world, "Hero", Vec3::new(-5.0, 0.0, 3.0), 0.0);
        world.entity_mut(hero).unwrap().tags = vec!["seen".into(), "player".into()];
        assert_eq!(begin_from(&mut world, "Yard.Start"), Ok(true));
        let own = *world.entity(hero).unwrap().transform3d().unwrap();
        assert!(own.position.distance(Vec3::new(8.0, 1.0, 0.0)) < 1e-4, "{own:?}");
        assert!((own.rotation * -Vec3::Z).distance(-Vec3::X) < 1e-4, "{own:?}");
        assert!(begin_from(&mut world, "Yard.End").unwrap_err().contains("Yard.End"));
    }

    #[test]
    fn whoever_begins_at_a_place_that_leans_stands_upright() {
        let mut world = World::new();
        let start = solid(&mut world, "Start", Vec3::ZERO, 0.0);
        world.entity_mut(start).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_x(-0.6);
        let hero = solid(&mut world, "Hero", Vec3::Y, 45.0);
        world.entity_mut(hero).unwrap().tags = vec!["player".into()];
        assert_eq!(begin_from(&mut world, "Start"), Ok(true));
        let own = *world.entity(hero).unwrap().transform3d().unwrap();
        assert!((own.rotation * Vec3::Y).distance(Vec3::Y) < 1e-4 && own.rotation.angle_between(Quat::IDENTITY) < 1e-3, "{own:?}");
    }

    #[test]
    fn a_flat_game_begins_from_a_marker_too() {
        let mut world = World::new();
        let start = world.spawn("Start");
        world.transform_mut(start).unwrap().position = glam::Vec2::new(40.0, -8.0);
        let hero = world.spawn("Hero");
        world.entity_mut(hero).unwrap().tags = vec!["player".into()];
        assert_eq!(begin_from(&mut world, "Start"), Ok(true));
        assert_eq!(world.world_position(hero), Some(glam::Vec2::new(40.0, -8.0)));
    }
}
