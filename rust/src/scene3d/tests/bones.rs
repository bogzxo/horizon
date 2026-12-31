//! The bones of posed instances in the list of instances.

use glam::Affine3A;

use super::*;
use crate::render3d::nanite::mesh3d::rig::{Between, Bone, Clip, Joint, Keys, Placement, Rig, Track};

/// A hip that stays and a hand that goes a metre along x every second, for as many seconds as the clip has.
pub(super) fn rig(bones: usize) -> Rig {
    let joint = |name: &str, parent| Joint { name: name.into(), parent, rest: Placement::IDENTITY };
    let bone =
        |at: usize| Bone { joint: u32::from(at > 0), bind: Affine3A::IDENTITY, low: Vec3::ZERO, high: Vec3::ONE };
    let keys = Keys { between: Between::Linear, times: vec![0.0, 4.0], values: vec![Vec3::ZERO, Vec3::X * 4.0] };
    Rig {
        joints: vec![joint("hip", None), joint("hand", Some(0))],
        bones: (0..bones).map(bone).collect(),
        clips: vec![Clip { name: "reach".into(), seconds: 4.0, tracks: vec![(1, Track::Translation(keys))] }],
        ..Default::default()
    }
}

/// A stage whose only model has so many bones.
pub(super) fn stage(bones: usize) -> Stage {
    let stage = Stage::new();
    change_model(&stage, bones);
    stage
}
fn change_model(stage: &Stage, bones: usize) {
    let mut mesh = fixtures::three_levels();
    mesh.rig = (bones > 0).then(|| Arc::new(rig(bones)));
    let mut shelf = stage.shelf.lock().unwrap();
    shelf.edition += 1;
    let edition = shelf.edition;
    shelf.files.insert(edition, ready(Arc::new(mesh)));
}

pub(super) fn animated(stage: &mut Stage, at: Vec3) -> EntityId {
    let id = stage.mesh(at);
    stage.world.add(id, Animator3D::new("reach"));
    id
}

pub(super) fn tick(stage: &mut Stage, seconds: f32) {
    stage.world.fixed_update(seconds);
}

/// The record of the box and those of the bones.
fn pose(frame: &WorldFrame3D, id: EntityId) -> (usize, GpuInstance, Vec<GpuInstance>) {
    let start = instance(frame, id).1.pose as usize;
    assert_ne!(start, 0, "the instance has a pose");
    let head = frame.instances[start];
    (start, head, frame.instances[start + 1..=start + 1 + head.user as usize].to_vec())
}

#[test]
fn an_instance_has_its_bones_behind_it_and_they_say_where_they_were() {
    let mut stage = stage(2);
    let id = animated(&mut stage, Vec3::Y);
    let still = stage.mesh(Vec3::Z);
    let mut renderer = FakeRenderer::default();
    let mut frame = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        // Only what is told to have moved is sent, so nothing may be left out.
        assert_eq!(renderer.instances, frame.instances);
        frame
    };
    let first = frame(&mut stage);
    let (_, head, bones) = pose(&first, id);
    assert_eq!(instance(&first, still).1.pose, 0, "a model without an animator is at rest");
    assert_eq!(bones.iter().map(|bone| x_of(bone.world)).collect::<Vec<_>>(), [0.0, 0.0]);
    assert!(bones.iter().chain([&head]).all(|record| record.flags == 0), "nothing of a pose is drawn by itself");
    let number = head.entity;

    tick(&mut stage, 1.0);
    let second = frame(&mut stage);
    let (_, head, bones) = pose(&second, id);
    assert_eq!(
        bones.iter().map(|bone| (x_of(bone.prev_world), x_of(bone.world))).collect::<Vec<_>>(),
        [(0.0, 0.0), (0.0, 1.0)]
    );
    // From 0 to 1 for the hip, from 1 to 2 for the hand.
    let [middle, half, _] = head.world;
    assert!((middle[0] - 1.0).abs() < 1e-3 && (half[0] - 1.0).abs() < 1e-3, "{head:?}");
    assert!((head.prev_world[0][0] - 0.5).abs() < 1e-3, "{head:?}");
    assert!((half[3] - 1.0).abs() < 1e-5, "bones that only move don't stretch");
    assert_ne!(head.entity, number, "shadows have to see that the pose is another");
}

/// Which thread poses a figure must not be seen in anything that is drawn.
#[test]
fn poses_made_at_the_same_time_are_those_made_one_after_the_other() {
    use crate::render3d::trial::POSES_AT_ONCE;

    let play = |at_once: bool| {
        let mut stage = stage(3);
        let ids: Vec<_> = (0..60).map(|i| animated(&mut stage, Vec3::X * i as f32)).collect();
        for (number, id) in ids.iter().enumerate() {
            stage.world.get_mut::<Animator3D>(*id).unwrap().speed = 0.2 + number as f32 * 0.01;
        }
        let mut frames = vec![];
        for step in 0..6 {
            POSES_AT_ONCE.set(f32::from(u8::from(at_once)));
            // One leaves in the middle, and another gets a model of its own with other bones.
            match step {
                3 => {
                    stage.world.destroy(ids[7]);
                }
                4 => change_model(&stage, 5),
                _ => {}
            }
            tick(&mut stage, 0.1);
            frames.push(stage.frame_at(0.5).instances.to_vec());
        }
        (frames, stage.extractor.poses_made_ahead())
    };
    let (alone, together) = (play(false), play(true));
    POSES_AT_ONCE.set(POSES_AT_ONCE.usual);
    for (step, (alone, together)) in alone.0.iter().zip(&together.0).enumerate() {
        assert_eq!(alone, together, "frame {step}");
    }
    assert_eq!(alone.1.unwrap_or(0), 0);
    assert!(together.1.is_none_or(|count| count > 100), "{:?} were made ahead", together.1);
}

#[test]
fn a_pose_that_holds_still_comes_to_rest() {
    let mut stage = stage(2);
    let id = animated(&mut stage, Vec3::ZERO);
    let mut renderer = FakeRenderer::default();
    let mut frame = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        frame
    };
    frame(&mut stage);
    tick(&mut stage, 1.0);
    frame(&mut stage);
    stage.world.get_mut::<Animator3D>(id).unwrap().stop();
    for _ in 0..3 {
        tick(&mut stage, 1.0);
        frame(&mut stage);
    }
    let quiet = frame(&mut stage);
    let (_, head, bones) = pose(&quiet, id);
    assert!(quiet.moved.is_empty(), "{:?}", quiet.moved);
    assert!(bones.iter().chain([&head]).all(|record| record.world == record.prev_world));
    // And goes on when it is told to.
    stage.world.get_mut::<Animator3D>(id).unwrap().play("reach", 0.0);
    tick(&mut stage, 0.5);
    let on = frame(&mut stage);
    assert!(!on.moved.is_empty());
    assert_eq!(x_of(pose(&on, id).2[1].world), 0.5);
}

/// Shadows aren't told of a move that none of them shows. The figure itself moves on, and once all of it together is more, they hear how far
/// it went since they were told last.
#[test]
fn a_pose_counts_for_shadows_once_it_has_moved_far_enough() {
    // The hand goes a metre a second.
    let play = |rests: bool, seconds: f32| {
        let mut stage = stage(2);
        stage.extractor.let_poses_rest(rests);
        let id = animated(&mut stage, Vec3::Y);
        let mut number = pose(&stage.frame(), id).1.entity;
        let (mut told, mut went) = (0, 0.0);
        for step in 1..=20 {
            tick(&mut stage, seconds);
            let (_, head, bones) = pose(&stage.frame(), id);
            assert!((x_of(bones[1].world) - step as f32 * seconds).abs() < 1.0e-5, "the figure is where it should be");
            if head.entity != number {
                (number, told, went) = (head.entity, told + 1, went + head.max_scale);
            }
        }
        (told, went)
    };
    // A hundredth of a millimetre in a frame, and the finest shadow asks for five of them.
    assert_eq!(play(false, 0.00001).0, 20, "without a rest every change counts");
    let (some, went) = play(true, 0.00001);
    assert!((2..=4).contains(&some) && went > 0.0001 && went < 0.0003, "{some} of 20, and {went} m");
    let (all, went) = play(true, 0.01);
    assert!(all == 20 && (went - 0.2).abs() < 0.01, "a real move counts at once, {all} of 20, and {went} m");
}

#[test]
fn small_shape_changes_accumulate_on_a_still_skeleton() {
    use crate::components3d::ShapeOverrides3D;
    use crate::render3d::nanite::mesh3d::morph::Binding;
    use crate::render3d::nanite::payload::SHAPES_BIT;

    let mut stage = Stage::new();
    stage.extractor.let_poses_rest(true);
    let mut face = rig(1);
    face.clips.clear();
    face.morphs.push(Binding {
        node: 0, source: "Open".into(), name: "Open".into(), weight: 0.0, reach: 0.1, room: None,
    });
    let mut mesh = fixtures::three_levels();
    mesh.header.flags |= SHAPES_BIT;
    mesh.rig = Some(Arc::new(face.clone()));
    {
        let mut shelf = stage.shelf.lock().unwrap();
        shelf.edition += 1;
        let edition = shelf.edition;
        shelf.files.insert(edition, ready(Arc::new(mesh)));
    }
    let id = animated(&mut stage, Vec3::ZERO);
    stage.world.add(id, ShapeOverrides3D::default());
    let mut renderer = FakeRenderer::default();
    let first = stage.frame();
    renderer.draw(&first);
    let (_, initial, _) = pose(&first, id);
    let mut previous = 0.0;
    let mut saw_update = false;
    for tick in 1..=8 {
        let weight = 0.0001 * tick as f32;
        stage.world.get_mut::<ShapeOverrides3D>(id).unwrap().set(&face, "Open", Some(weight)).unwrap();
        let frame = stage.frame();
        renderer.draw(&frame);
        let (at, head, bones) = pose(&frame, id);
        assert_eq!(bones[0].world, bones[0].prev_world);
        assert_eq!(head.pose as usize, at + 2);
        let record = frame.instances[head.pose as usize];
        assert_eq!((record.world[0][0], record.prev_world[0][0]), (weight, previous));
        assert_eq!(record.flags, 0);
        previous = weight;
        if !saw_update && head.entity != initial.entity {
            assert!((5..=6).contains(&tick));
            assert!(head.max_scale > 5.0e-5 && head.max_scale < 7.0e-5);
            saw_update = true;
        }
    }
    assert!(saw_update);
}

#[test]
fn the_default_weight_without_bones_keeps_the_mesh_lod_scale() {
    use crate::render3d::nanite::mesh3d::morph::Binding;
    use crate::render3d::nanite::payload::SHAPES_BIT;

    let mut stage = Stage::new();
    let mut face = rig(0);
    face.clips.clear();
    face.morphs.push(Binding {
        node: 0, source: "Open".into(), name: "Open".into(), weight: 0.5, reach: 0.1, room: None,
    });
    let mut mesh = fixtures::three_levels();
    mesh.header.flags |= SHAPES_BIT;
    mesh.rig = Some(Arc::new(face));
    {
        let mut shelf = stage.shelf.lock().unwrap();
        shelf.edition += 1;
        let edition = shelf.edition;
        shelf.files.insert(edition, ready(Arc::new(mesh)));
    }
    let id = stage.mesh(Vec3::ZERO);
    let frame = stage.frame();
    let at = instance(&frame, id).1.pose as usize;
    assert_ne!(at, 0);
    let head = frame.instances[at];
    assert_eq!(head.world[1][3], 1.0);
    assert_eq!(head.pose as usize, at + 1);
    assert_eq!(frame.instances[at + 1].world[0][0], 0.5);
}

/// All poses count together. The body of a figure, its clothes and its hair are poses of their own, so each has to say from which of its
/// own numbers its distance counts, or shadows take every breath for a leap.
#[test]
fn a_pose_says_from_which_number_its_distance_counts() {
    let mut stage = stage(2);
    stage.extractor.let_poses_rest(true);
    let ids = [animated(&mut stage, Vec3::Y), animated(&mut stage, Vec3::X), animated(&mut stage, Vec3::Z)];
    let frame = stage.frame();
    let mut numbers = ids.map(|id| pose(&frame, id).1.entity);
    let mut told = 0;
    for _ in 1..=20 {
        tick(&mut stage, 0.00001);
        let frame = stage.frame();
        for (id, number) in ids.iter().zip(&mut numbers) {
            let head = pose(&frame, *id).1;
            if head.entity != *number {
                assert!(head.entity.wrapping_sub(*number) > 1, "others count in between, or this shows nothing");
                assert_eq!(head.material_base, *number, "the number this pose had before");
                assert!(head.max_scale > 0.0 && head.max_scale < 0.001, "{} m", head.max_scale);
                (*number, told) = (head.entity, told + 1);
            }
        }
    }
    assert!((6..=12).contains(&told), "each of the three tells 2 to 4 times, {told} in all");
}

#[test]
fn places_of_bones_are_given_back_and_used_again() {
    let mut stage = stage(3);
    let ids: Vec<_> = (0..4).map(|i| animated(&mut stage, Vec3::X * i as f32)).collect();
    let all = |frame: &WorldFrame3D, ids: &[EntityId]| {
        let mut taken: Vec<usize> = vec![];
        for id in ids {
            let (start, _, bones) = pose(frame, *id);
            taken.extend(start..=start + bones.len());
            taken.push(instance(frame, *id).0);
        }
        let count = taken.len();
        taken.sort_unstable();
        taken.dedup();
        assert_eq!(taken.len(), count, "no place has two uses");
    };
    let frame = stage.frame();
    all(&frame, &ids);
    let places = frame.instances.len();

    // One leaves, one loses its animator, and two others come.
    stage.world.destroy(ids[0]);
    let animator = stage.world.entity(ids[1]).unwrap().component_ids().last().unwrap();
    assert!(stage.world.remove(animator));
    let frame = stage.frame();
    assert_eq!(instance(&frame, ids[1]).1.pose, 0);
    all(&frame, &ids[2..]);
    let more = [animated(&mut stage, Vec3::Y), animated(&mut stage, Vec3::NEG_Y)];
    let frame = stage.frame();
    all(&frame, &[ids[2], ids[3], more[0], more[1]]);
    assert!(frame.instances.len() <= places + 1, "{} after {places}", frame.instances.len());

    // The file now has a model with more bones, and then one without any.
    change_model(&stage, 5);
    (0..3).for_each(|_| drop(stage.frame()));
    let frame = stage.frame();
    all(&frame, &[ids[2], ids[3], more[0], more[1]]);
    assert_eq!(pose(&frame, more[0]).2.len(), 5);
    change_model(&stage, 0);
    (0..3).for_each(|_| drop(stage.frame()));
    assert_eq!(instance(&stage.frame(), more[0]).1.pose, 0);
}
