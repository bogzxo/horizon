//! Goes through a list of settings of the engine's switches and says for each what it saves and how far the picture is from the
//! usual one, see [`turns`](crate::turns).

use crate::scene::{Light, Shot};
use crate::stage::{Stage, is_piece};
use crate::turns::{Trial, Turn, middle, turns};
use crate::{Options, Outcome, save, still};

/// Frames after a change that count for nothing, until all lists that are kept from frame to frame are those of the new setting.
const CHANGED: usize = 30;

/// Prints the table for one view.
pub fn trials(stage: &mut Stage, name: &str, shot: &Shot, light: &Light, options: &Options, list: &[Trial], frames: usize) -> Outcome<()> {
    list[0].set()?;
    stage.look(still::view_of(stage, shot, light, options), light);
    stage.settle()?;
    stage.like_a_window(Some(options.parts));
    let ending = stage.name.to_lowercase();
    let mut first = true;
    let table = turns::<Box<dyn std::error::Error>>(&format!("{ending} {name}"), list, |one, wanted| {
        for _ in 0..CHANGED {
            stage.frame_ms()?;
        }
        let times = stage.frames_and_steps(frames)?;
        let counts = stage.light_counts();
        if !counts.is_empty() {
            print!("{}, for each pixel\n{counts}", one.name);
        }
        let steps: Vec<_> = times.steps.into_iter().map(|(step, times)| (step, middle(times))).collect();
        let short = |times: Vec<f64>| middle(times.into_iter().map(|ms| ms as f32).collect());
        let card = steps.iter().filter(|(step, _)| !is_piece(step)).map(|(_, ms)| ms).sum();
        let turn = Turn { frame: Some(short(times.whole)), in_a_row: Some(short(times.in_a_row)), card, processor: short(times.processor), steps };
        if !wanted {
            return Ok((turn, None));
        }
        // All pictures are of the same moment of the wind.
        stage.start_over();
        let mut picture = stage.shown()?;
        for _ in 1..still::SETTLE {
            picture = stage.shown()?;
        }
        if first || one.name != list[0].name {
            save(&options.pictures.join(format!("{name}_{}_{ending}.png", one.name)), options.size, &picture)?;
        }
        first = false;
        Ok((turn, Some(picture.into_flattened())))
    })?;
    stage.like_a_window(None);
    print!("{table}");
    Ok(())
}
