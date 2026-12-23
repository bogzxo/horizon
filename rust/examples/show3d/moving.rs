//! How much the picture flickers while the camera moves. Everything changes then, so each frame is held against one of the
//! same moment that is as good as it gets: the mean of all eight places of the jitter, without antialiasing over the frames.
//! What a frame is off by may stay as it is, like a blur. Where it changes from one frame to the next, the eye sees a flicker.

use glam::{Quat, Vec3};
use horizon::render3d::View3D;

use crate::scene::{Light, Shot};
use crate::stage::Stage;
use crate::still::{Parts, SEEN, color, view_of};
use crate::{Options, Outcome, save};

/// Frames of a camera that already moves before any counts.
const BEFORE: u32 = 48;
/// The jitter comes back after so many frames.
const JITTER: u32 = 8;
/// Metres a frame: somebody walks past at 1.4 m/s.
const WALK: f32 = 1.4 / 60.0;
/// Turns by so much of the view in a frame, which is 6 of 2560 pixels.
const TURN: f32 = 6.0 / 2560.0;

type Picture = Vec<[u8; 4]>;

/// Shares of pixels, and steps of 255.
struct Sum {
    mean: f64,
    most: u8,
    seen: f64,
}

fn sum(values: &[u8]) -> Sum {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let count = sorted.len().max(1) as f64;
    Sum {
        mean: sorted.iter().map(|v| f64::from(*v)).sum::<f64>() / count,
        most: sorted.get((count * 0.99) as usize).copied().unwrap_or(0),
        seen: sorted.iter().filter(|v| **v >= SEEN).count() as f64 / count * 100.0,
    }
}

pub fn moving(stage: &mut Stage, name: &str, shot: &Shot, light: &Light, options: &Options, frames: u32) -> Outcome<()> {
    let first = view_of(stage, shot, light, options);
    let aspect = options.size[0] as f32 / options.size[1] as f32;
    println!("{name}: {frames} frames of a moving camera, {:?}", options.parts);
    for motion in ["walk", "turn"] {
        let at = |frame: u32| {
            let mut view = first.clone();
            let camera = &mut view.camera;
            match motion {
                "walk" => camera.position += camera.rotation * Vec3::X * WALK * frame as f32,
                _ => camera.rotation = Quat::from_rotation_y(-TURN * shot.fov.to_radians() * aspect * frame as f32) * camera.rotation,
            }
            view
        };
        let last = BEFORE + frames;
        // What both ends of the way need is in memory before it begins.
        for view in [at(last), at(0)] {
            stage.look(view, light);
            stage.settle()?;
        }
        let mut film = |parts: Parts| -> Outcome<Vec<Picture>> {
            let with = |frame: u32| -> View3D {
                let mut view = at(frame);
                view.settings.taa = parts.taa;
                view
            };
            stage.look(with(0), light);
            stage.like_a_window(Some(parts));
            let mut pictures = vec![];
            for frame in 0..last {
                stage.go(with(frame), light);
                let picture = stage.shown()?;
                if frame >= BEFORE {
                    pictures.push(picture);
                }
            }
            Ok(pictures)
        };
        let taken = film(options.parts)?;
        let plain = film(Parts { taa: false, jitter: false, ..options.parts })?;
        let mut best: Vec<Vec<[u16; 3]>> = vec![];
        let parts = Parts { taa: false, jitter: true, ..options.parts };
        for frame in BEFORE..last {
            let mut view = at(frame);
            view.settings.taa = false;
            stage.look(view, light);
            stage.like_a_window(Some(parts));
            let mut mean = vec![[0u16; 3]; taken[0].len()];
            for number in 0..JITTER + 1 {
                let picture = stage.shown()?;
                // The first one has nothing to mirror yet.
                if number == 0 {
                    continue;
                }
                for (mean, now) in mean.iter_mut().zip(&picture) {
                    (0..3).for_each(|channel| mean[channel] += u16::from(now[channel]));
                }
            }
            best.push(mean);
        }
        stage.like_a_window(None);

        for (label, pictures) in [("as set", &taken), ("without antialiasing", &plain)] {
            let off = |frame: usize, pixel: usize, channel: usize| {
                i32::from(pictures[frame][pixel][channel]) * JITTER as i32 - i32::from(best[frame][pixel][channel])
            };
            let most = |of: &dyn Fn(usize) -> i32| ((0..3).map(|c| of(c).abs()).max().unwrap_or(0) / JITTER as i32).min(255) as u8;
            let mut wrong = vec![];
            let mut flicker = vec![];
            let mut worst = vec![0u8; pictures[0].len()];
            for frame in 1..pictures.len() {
                for (pixel, worst) in worst.iter_mut().enumerate() {
                    wrong.push(most(&|c| off(frame, pixel, c)));
                    let change = most(&|c| off(frame, pixel, c) - off(frame - 1, pixel, c));
                    flicker.push(change);
                    *worst = (*worst).max(change);
                }
            }
            let [wrong, flicker] = [sum(&wrong), sum(&flicker)];
            println!(
                "  {motion} {label:<21} flickers by {:.3} in the mean, {} for 99 of 100, {:.3} % by {SEEN} or more; off by {:.3} in the mean, {} for 99 of 100",
                flicker.mean, flicker.most, flicker.seen, wrong.mean, wrong.most
            );
            let kind = if label == "as set" { "" } else { "_plain" };
            let picture: Vec<_> = worst.into_iter().map(color).collect();
            save(&options.pictures.join(format!("{name}_{motion}{kind}_flicker.png")), options.size, &picture)?;
        }
        // The last moment as set, without antialiasing, and as good as it gets.
        let best: Option<Picture> = best.last().map(|mean| mean.iter().map(|sum| sum.map(|v| (v / JITTER as u16) as u8)).map(|[r, g, b]| [r, g, b, 255]).collect());
        for (kind, picture) in [("", taken.last()), ("_plain", plain.last()), ("_best", best.as_ref())] {
            if let Some(picture) = picture {
                save(&options.pictures.join(format!("{name}_{motion}{kind}_last.png")), options.size, picture)?;
            }
        }
    }
    Ok(())
}
