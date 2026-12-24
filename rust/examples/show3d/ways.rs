//! Whether a picture at rest depends on the way there. Each view is drawn after a cut, once more after a cut, and after the
//! camera has come from other views without one. The second says how much two pictures differ anyway.

use horizon::render3d::View3D;

use crate::scene::{Light, Shot};
use crate::stage::Stage;
use crate::still::view_of;
use crate::{Options, Outcome, save};

/// Frames until all is at rest, the antialiasing too.
const REST: usize = 200;
/// Frames for the way from one view to the other, along a straight line.
const STEPS: usize = 60;

pub fn ways(
    stage: &mut Stage,
    name: &str,
    shots: &[Shot],
    shot: &Shot,
    light: &Light,
    options: &Options,
) -> Outcome<()> {
    let wind = std::mem::replace(&mut stage.world.wind.strength, 0.0);
    let goal = view_of(stage, shot, light, options);
    let after_a_cut = |stage: &mut Stage| -> Outcome<Vec<[u8; 4]>> {
        stage.like_a_window(None);
        stage.look(goal.clone(), light);
        stage.settle()?;
        rest(stage, options)
    };
    let first = after_a_cut(stage)?;
    save(&options.pictures.join(format!("{name}_way_cut.png")), options.size, &first)?;
    let again = after_a_cut(stage)?;
    compare(name, "a second cut", &first, &again, options)?;
    for from in shots.iter().filter(|from| from.name != shot.name) {
        let start = view_of(stage, from, light, options);
        stage.like_a_window(None);
        stage.look(start.clone(), light);
        stage.settle()?;
        stage.like_a_window(Some(options.parts));
        for step in 1..=STEPS {
            stage.go(between(&start, &goal, step as f32 / STEPS as f32), light);
            stage.shown()?;
        }
        // The camera has arrived, and stands still from here on.
        stage.go(goal.clone(), light);
        stage.shown()?;
        stage.world.views[0].previous = goal.camera;
        let last = rest(stage, options)?;
        save(&options.pictures.join(format!("{name}_way_{}.png", from.name)), options.size, &last)?;
        compare(name, &format!("from {}", from.name), &first, &last, options)?;
    }
    stage.like_a_window(None);
    stage.world.wind.strength = wind;
    Ok(())
}

fn between(start: &View3D, goal: &View3D, part: f32) -> View3D {
    let mut view = goal.clone();
    view.camera.position = start.camera.position.lerp(goal.camera.position, part);
    view.camera.rotation = start.camera.rotation.slerp(goal.camera.rotation, part);
    view
}

/// The picture once nothing waits any more and the antialiasing has had its frames.
fn rest(stage: &mut Stage, options: &Options) -> Outcome<Vec<[u8; 4]>> {
    stage.like_a_window(Some(options.parts));
    let mut frames = 0;
    let mut last = stage.shown()?;
    while stage.shadows_waiting() && frames < 1000 {
        last = stage.shown()?;
        frames += 1;
    }
    for _ in 0..REST {
        last = stage.shown()?;
    }
    println!("  at rest after {frames} frames{}", if stage.shadows_waiting() { ", SHADOWS STILL WAIT" } else { "" });
    Ok(last)
}

fn compare(name: &str, way: &str, a: &[[u8; 4]], b: &[[u8; 4]], options: &Options) -> Outcome<()> {
    let off = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
    let offs: Vec<u8> = a.iter().zip(b).map(off).collect();
    let share = |least: u8| offs.iter().filter(|off| **off >= least).count() as f64 * 100.0 / offs.len() as f64;
    println!("{name}, {way}: {:.3} % of pixels are off by 8 or more, {:.3} % by 32 or more", share(8), share(32));
    let marks: Vec<[u8; 4]> = offs.iter().map(|off| [off.saturating_mul(4), off.saturating_mul(4), 0, 255]).collect();
    save(&options.pictures.join(format!("{name}_way_{}_off.png", way.replace(' ', "_"))), options.size, &marks)
}
