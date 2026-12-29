use std::sync::Arc;

use glam::{Quat, Vec3};

use super::tests::{Stage, TICK, joint, rig};
use super::trial::{MotionTrial3D, TrialPart3D};
use super::*;
use crate::scene::{Spatial, Transform3D};

/// The figure of the tests with clips by the names that files give them.
fn stage() -> Stage {
    let mut own = (*rig()).clone();
    for (name, like) in [("idle", "Stand"), ("walk", "Swing"), ("run", "Swing"), ("jump", "Swing")] {
        let clip = own.clips.iter().find(|clip| clip.name == like).unwrap().clone();
        own.clips.push(crate::render3d::nanite::mesh3d::rig::Clip { name: name.into(), ..clip });
    }
    own.clips.retain(|clip| clip.name != "Stand");
    let mut stage = Stage::of(Arc::new(own), "idle");
    stage.world.add(stage.figure, SoftMotion3D::default());
    let place = Transform3D { position: Vec3::new(3.0, 1.0, -2.0), rotation: Quat::from_rotation_y(0.7), scale: Vec3::ONE };
    stage.world.set_spatial(stage.figure, Spatial::D3(place));
    stage
}

fn pose(stage: &Stage) -> Vec<Affine3A> {
    let mut made = Poses::default();
    stage.world.get::<Animator3D>(stage.figure).unwrap().pose(&stage.rig, 1.0, &mut made);
    made.places
}

fn place(stage: &Stage) -> Transform3D {
    match stage.world.spatial(stage.figure) {
        Some(Spatial::D3(place)) => place,
        _ => panic!("it has a place"),
    }
}

#[test]
fn a_trial_goes_through_every_part_where_the_figure_stands() {
    let mut stage = stage();
    let (own, animator) = (place(&stage), stage.world.get::<Animator3D>(stage.figure).unwrap().clone());
    let mut trial = MotionTrial3D::default();
    let (mut parts, mut highest, mut lowest) = (vec![], 0.0f32, f32::MAX);
    // The first joint is the one above the hips, which nothing moves.
    let hips = |stage: &Stage| pose(stage)[joint(&stage.rig, "Hips")].translation.y;
    let stands = hips(&stage);
    for _ in 0..(20.0 / TICK) as usize {
        assert!(trial.go_on(&mut stage.world, stage.figure, TICK, true));
        let now = place(&stage);
        assert!((now.position - own.position).with_y(0.0).length() < 1.0e-4, "{now:?}");
        highest = highest.max(now.position.y - own.position.y);
        if parts.last() != Some(&trial.part()) {
            parts.push(trial.part());
        }
        if trial.part() == TrialPart3D::Landing {
            lowest = lowest.min(hips(&stage) - stands);
        }
    }
    assert_eq!(parts[..8], [&TrialPart3D::ALL[..], &[TrialPart3D::Idle]].concat()[..]);
    assert!((0.4..0.7).contains(&highest), "{highest}");
    assert!(lowest < -0.015, "the knees don't give way: {lowest}");
    trial.end(&mut stage.world, stage.figure);
    assert_eq!(place(&stage), own);
    assert!(*stage.world.get::<Animator3D>(stage.figure).unwrap() == animator);
}

#[test]
fn a_trial_goes_on_when_the_scene_is_read_anew_and_shows_the_clips_alone() {
    let (mut one, mut other, mut plain) = (stage(), stage(), stage());
    let (own, fresh) = (place(&other), other.world.get::<Animator3D>(other.figure).unwrap().clone());
    let mut trials = [(); 3].map(|()| MotionTrial3D::default());
    let mut differs = 0.0f32;
    for tick in 0..(8.0 / TICK) as usize {
        if tick % 7 == 0 {
            // As an editor does while somebody pulls a slider.
            *other.world.get_mut::<Animator3D>(other.figure).unwrap() = fresh.clone();
            other.world.set_spatial(other.figure, Spatial::D3(own));
        }
        for ((trial, stage), is_soft) in trials.iter_mut().zip([&mut one, &mut other, &mut plain]).zip([true, true, false]) {
            assert!(trial.go_on(&mut stage.world, stage.figure, TICK, is_soft));
        }
        assert!(pose(&one).iter().zip(pose(&other)).all(|(a, b)| a.abs_diff_eq(b, 1.0e-5)), "tick {tick}");
        assert!(plain.world.get::<Animator3D>(plain.figure).unwrap().soft().is_none());
        let far = |(a, b): (&Affine3A, Affine3A)| a.translation.distance(b.translation);
        differs = pose(&one).iter().zip(pose(&plain)).map(far).fold(differs, f32::max);
    }
    assert!(differs > 0.01, "{differs}");
}
