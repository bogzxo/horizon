//! Goes through a list of settings of the engine's switches, see `horizon::render3d::trial`. For each it draws the same picture,
//! says how far that is from the first one, and how long the passes take.
//!
//! The list is a file with a line for each, such as `quarter: tile_lamps=1, share=1`. The first is what all others are held against,
//! and it comes once more at the end, so that a computer that got slower meanwhile shows.

use horizon::render3d::trial;

use crate::scene::{Light, Shot};
use crate::stage::{Stage, is_piece};
use crate::{Options, Outcome, save, still};

/// Passes that take less aren't in the table.
const LEAST: f32 = 0.05;

pub struct Trial {
    name: String,
    settings: String,
}

pub fn read(file: &str) -> Outcome<Vec<Trial>> {
    let text = std::fs::read_to_string(file).map_err(|why| format!("{file}: {why}"))?;
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or("").trim()).filter(|line| !line.is_empty());
    let list: Vec<_> = lines
        .map(|line| {
            let (name, settings) = line.split_once(':').ok_or_else(|| format!("{file}: `{line}` has no name, as in `quarter: share=1`"))?;
            // Those with a mistake are found before the first picture and not after an hour.
            trial::set(settings).map_err(|why| format!("{file}: {why}"))?;
            Ok(Trial { name: name.trim().into(), settings: settings.trim().into() })
        })
        .collect::<Result<_, String>>()?;
    if list.is_empty() { Err(format!("{file} has no settings").into()) } else { Ok(list) }
}

fn middle(times: &mut [f32]) -> f32 {
    times.sort_by(f32::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or(f32::NAN)
}

/// The mean and the largest difference of two pictures in steps of 255, and the share of pixels with more than 2.
fn apart(a: &[[u8; 4]], b: &[[u8; 4]]) -> (f32, u8, f32) {
    let steps = || a.iter().zip(b).map(|(a, b)| (0..3).map(|at| a[at].abs_diff(b[at])).max().unwrap_or(0));
    let count = a.len().max(1) as f32;
    let sum: u64 = steps().map(u64::from).sum();
    (sum as f32 / count, steps().max().unwrap_or(0), steps().filter(|step| *step > 2).count() as f32 / count)
}

pub fn trials(stage: &mut Stage, name: &str, shot: &Shot, light: &Light, options: &Options, list: &[Trial], frames: usize) -> Outcome<()> {
    trial::set(&list[0].settings)?;
    stage.look(still::view_of(stage, shot, light, options), light);
    stage.settle()?;
    stage.like_a_window(Some(options.parts));
    let ending = stage.name.to_lowercase();
    let mut first: Option<Vec<[u8; 4]>> = None;
    let mut rows: Vec<(String, f32, Vec<(&'static str, f32)>)> = vec![];
    let mut counts = vec![];
    for (number, one) in list.iter().chain(&list[..1]).enumerate() {
        trial::set(&one.settings)?;
        let mut picture = stage.shown()?;
        for _ in 1..still::SETTLE {
            picture = stage.shown()?;
        }
        let again = number == list.len();
        let name = if again { format!("{} again", one.name) } else { one.name.clone() };
        if !again {
            save(&options.pictures.join(format!("{}_{}_{}_{ending}.png", light.name, shot.name, one.name)), options.size, &picture)?;
        }
        if let Some(first) = &first {
            let (mean, most, share) = apart(first, &picture);
            println!("  {name}: {mean:.3} of 255 off in the mean, {most} at most, {:.3} % of the pixels by more than 2", share * 100.0);
        }
        first.get_or_insert(picture);
        let (whole, steps) = stage.frames_and_steps(frames)?;
        counts.push((name.clone(), stage.light_counts()));
        let mut whole: Vec<f32> = whole.into_iter().map(|ms| ms as f32).collect();
        rows.push((name, middle(&mut whole), steps.into_iter().map(|(step, mut times)| (step, middle(&mut times))).collect()));
    }
    stage.like_a_window(None);
    println!("{name}: the middle of {frames} frames, in ms");
    let mut head: Vec<&'static str> = vec![];
    for (step, ms) in rows.iter().flat_map(|row| &row.2) {
        if *ms >= LEAST && !head.contains(step) {
            head.push(step);
        }
    }
    println!("| {ending} {name} | frame | GPU | {} |", head.join(" | "));
    println!("|---{}|", "|---".repeat(head.len() + 2));
    for (name, whole, steps) in rows {
        let gpu: f32 = steps.iter().filter(|(step, _)| !is_piece(step)).map(|(_, ms)| ms).sum();
        let of = |step: &&str| steps.iter().find(|(name, _)| name == step).map_or("".into(), |(_, ms)| format!("{ms:.2}"));
        println!("| {name} | {whole:.2} | {gpu:.2} | {} |", head.iter().map(of).collect::<Vec<_>>().join(" | "));
    }
    for (name, counts) in counts.iter().filter(|(_, counts)| !counts.is_empty()) {
        print!("{name}, for each pixel\n{counts}");
    }
    Ok(())
}
