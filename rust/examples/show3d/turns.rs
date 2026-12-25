//! What settings of the engine's switches save, see `horizon::render3d::trial`. Each is drawn between two turns of the first one
//! and held against their mean, because a card gets warm and a computer has other things to do while a list goes on. How far
//! those two are apart stands beside each number, and a saving that isn't larger says nothing.
//!
//! The list is a file with a line for each, such as `away: tile_away=0, share=1`. The first is what all others are held against.

use std::fmt::Write as _;

use horizon::render3d::trial;

/// Steps that differ by less, in ms, aren't named.
const LEAST: f32 = 0.05;

pub struct Trial {
    pub name: String,
    settings: String,
}

impl Trial {
    pub fn set(&self) -> Result<(), String> {
        trial::set(&self.settings)
    }
}

pub fn read(file: &str) -> Result<Vec<Trial>, String> {
    let text = std::fs::read_to_string(file).map_err(|why| format!("{file}: {why}"))?;
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or("").trim()).filter(|line| !line.is_empty());
    let list: Vec<_> = lines
        .map(|line| {
            let (name, settings) = line.split_once(':').ok_or_else(|| format!("{file}: `{line}` has no name, as in `quarter: share=1`"))?;
            let trial = Trial { name: name.trim().into(), settings: settings.trim().into() };
            // Those with a mistake are found before the first picture and not after an hour.
            trial.set().map_err(|why| format!("{file}: {why}"))?;
            Ok(trial)
        })
        .collect::<Result<_, String>>()?;
    if list.len() < 2 { Err(format!("{file} needs a setting and another one to hold against it")) } else { Ok(list) }
}

pub fn middle(mut times: Vec<f32>) -> f32 {
    times.sort_by(f32::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or(f32::NAN)
}

/// Milliseconds.
#[derive(Clone, Default)]
pub struct Turn {
    /// From the first call to the end of the work on the card, where the frame was waited for.
    pub frame: Option<f32>,
    /// From one frame to the next, as in a game: the processor has begun the next while the card still draws. Where the frames were
    /// drawn that way too.
    pub in_a_row: Option<f32>,
    pub card: f32,
    pub processor: f32,
    pub steps: Vec<(&'static str, f32)>,
}

impl Turn {
    fn step(&self, name: &str) -> f32 {
        self.steps.iter().find(|(step, _)| *step == name).map_or(0.0, |(_, ms)| *ms)
    }
}

/// The mean and the largest difference of two pictures in steps of 255, and the per cent of pixels with more than 2.
#[derive(Clone, Copy)]
pub struct Apart {
    pub mean: f32,
    pub most: u8,
    pub share: f32,
}

/// Both pictures have four bytes for a pixel.
pub fn apart(a: &[u8], b: &[u8]) -> Apart {
    let steps = || a.chunks_exact(4).zip(b.chunks_exact(4)).map(|(a, b)| (0..3).map(|at| a[at].abs_diff(b[at])).max().unwrap_or(0));
    let count = (a.len() / 4).max(1) as f32;
    let sum: u64 = steps().map(u64::from).sum();
    Apart { mean: sum as f32 / count, most: steps().max().unwrap_or(0), share: steps().filter(|step| *step > 2).count() as f32 * 100.0 / count }
}

/// Goes through the list. `draw` is told whether the picture is needed too. The answer is the table.
pub fn turns<E: From<String>>(
    what: &str,
    list: &[Trial],
    mut draw: impl FnMut(&Trial, bool) -> Result<(Turn, Option<Vec<u8>>), E>,
) -> Result<String, E> {
    list[0].set()?;
    let (mut before, first) = draw(&list[0], true)?;
    let off = |picture: Option<Vec<u8>>| Some(apart(first.as_ref()?, &picture?));
    let mut table = Table::new(what, &before);
    for (number, one) in list.iter().enumerate().skip(1) {
        one.set()?;
        let (tried, picture) = draw(one, true)?;
        let last = number + 1 == list.len();
        list[0].set()?;
        let (after, again) = draw(&list[0], last)?;
        table.row(&one.name, [&before, &after], &tried, off(picture));
        if last {
            table.end(&list[0].name, off(again));
        }
        before = after;
    }
    Ok(table.text)
}

struct Table {
    text: String,
}

impl Table {
    /// `groups.py` finds the tables by the first words of this line.
    fn new(what: &str, usual: &Turn) -> Self {
        let frame = usual.frame.map_or(String::new(), |ms| format!("frame {ms:.2}, "));
        let steps: Vec<_> = usual.steps.iter().filter(|(_, ms)| *ms >= LEAST).map(|(step, ms)| format!("{step} {ms:.2}")).collect();
        let in_a_row = usual.in_a_row.map_or(String::new(), |ms| format!(", frame to frame {ms:.2}"));
        let mut text = format!("SAVED {what}\nin ms: {frame}card {:.2}, processor {:.2}, {}{in_a_row}\n", usual.card, usual.processor, steps.join(", "));
        // Scripts count the columns, so new ones go to the end.
        text += "| switch | frame | +- | card | +- | processor | +- | picture mean | most | % over 2 | steps | frame to frame | +- |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
        Self { text }
    }

    fn row(&mut self, name: &str, around: [&Turn; 2], tried: &Turn, off: Option<Apart>) {
        let saved = |of: &dyn Fn(&Turn) -> f32| {
            let [a, b] = around.map(of);
            ((a + b) / 2.0 - of(tried), (a - b).abs())
        };
        let both = |(saved, unsure): (f32, f32)| format!("{saved:.2} | {unsure:.2}");
        let timed = |of: &dyn Fn(&Turn) -> Option<f32>| if of(tried).is_some() { both(saved(&|turn| of(turn).unwrap_or(f32::NAN))) } else { " | ".into() };
        let (frame, in_a_row) = (timed(&|turn| turn.frame), timed(&|turn| turn.in_a_row));
        let mut names: Vec<&str> = vec![];
        for (step, _) in around.into_iter().chain([tried]).flat_map(|turn| &turn.steps) {
            if !names.contains(step) {
                names.push(step);
            }
        }
        let steps = names.iter().map(|step| (step, saved(&|turn| turn.step(step))));
        let steps: Vec<_> = steps.filter(|(_, (ms, unsure))| ms.abs() >= LEAST && ms.abs() > *unsure).map(|(step, (ms, _))| format!("{step} {ms:.2}")).collect();
        let (card, processor) = (both(saved(&|turn| turn.card)), both(saved(&|turn| turn.processor)));
        _ = writeln!(self.text, "| {name} | {frame} | {card} | {processor} | {} | {} | {in_a_row} |", Self::picture(off), steps.join(", "));
    }

    /// What the first setting itself differs by from the beginning to the end.
    fn end(&mut self, name: &str, off: Option<Apart>) {
        _ = writeln!(self.text, "| {name} again | | | | | | | {} | | | |", Self::picture(off));
    }

    fn picture(off: Option<Apart>) -> String {
        off.map_or(" | | ".into(), |off| format!("{:.3} | {} | {:.3}", off.mean, off.most, off.share))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that gets slower with each turn. What is saved is the same wherever it stands in the list.
    #[test]
    fn a_setting_is_held_against_the_turns_beside_it() {
        let trial = |name: &str| Trial { name: name.into(), settings: String::new() };
        let list = [trial("usual"), trial("early"), trial("late")];
        let mut turn = 0.0;
        let table = turns::<String>("a room", &list, |one, picture| {
            turn += 1.0;
            let ms = 10.0 + turn * 0.1 - if one.name == "usual" { 0.0 } else { 1.0 };
            let steps = vec![("shade", ms - 3.0), ("sky", 3.0)];
            let shown = vec![if one.name == "late" { 9 } else { 5 }; 8];
            Ok((Turn { frame: None, in_a_row: Some(ms + 1.0), card: ms, processor: 1.0, steps }, picture.then_some(shown)))
        });
        let table = table.unwrap();
        let rows: Vec<_> = table.lines().skip(4).collect();
        assert_eq!(rows[0], "| early |  |  | 1.00 | 0.20 | 0.00 | 0.00 | 0.000 | 0 | 0.000 | shade 1.00 | 1.00 | 0.20 |", "{table}");
        assert_eq!(rows[1], "| late |  |  | 1.00 | 0.20 | 0.00 | 0.00 | 4.000 | 4 | 100.000 | shade 1.00 | 1.00 | 0.20 |");
        assert!(rows[2].starts_with("| usual again |") && rows.len() == 3);
    }
}
