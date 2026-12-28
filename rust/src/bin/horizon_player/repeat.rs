//! Whether a game goes the same way twice, in two programs started one after the other: `--repeat FILE`.
//!
//! The first run writes down the number its chance began with, in which tick each `thread func` ended, and a sum of the
//! whole state every so many ticks. The second one has the same number, the same ends and the same made-up player, and
//! compares the sums. With `--keep-state TICK` the first run keeps its state of that tick beside the file, so that the
//! second one can say what differs.

use std::{
    error::Error,
    path::{Path, PathBuf},
};

use hidl_compiler::packages::{self, Action};
use hidl_runtime::{TaskEnds, TaskId};
use horizon::{
    gameplay::{GameplayHost, TickInput},
    scene::World,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SEED: i64 = 20_261_225;

#[derive(Default, Serialize, Deserialize)]
struct Run {
    seed: i64,
    every: u32,
    /// The state after `every` ticks, after twice as many, and so on.
    sums: Vec<String>,
    /// When a task was started, as which of its tick, when it ended, and whether it had a result then.
    ends: Vec<(u64, u32, u64, bool)>,
}

pub struct Repeat {
    path: PathBuf,
    keep: Option<u32>,
    first: Option<Run>,
    run: Run,
    ticks: u32,
}

impl Repeat {
    pub fn open(path: &Path, every: u32, keep: Option<u32>) -> Result<Self, Box<dyn Error>> {
        let first: Option<Run> = match std::fs::read(path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
        };
        let every = first.as_ref().map_or(every, |first| first.every).max(1);
        let run = Run { seed: first.as_ref().map_or(SEED, |first| first.seed), every, ..Run::default() };
        Ok(Self { path: path.to_owned(), keep, first, run, ticks: 0 })
    }

    pub fn seed(&self) -> i64 {
        self.run.seed
    }

    pub fn begin(&self, host: &mut GameplayHost) {
        host.vm_mut().enable_task_recording(true);
        if let Some(first) = &self.first {
            let ends = first.ends.iter().map(|&(tick, seq, end, computed)| (TaskId::new(tick, seq), (end, computed)));
            host.vm_mut().set_task_ends(Some(ends.collect::<TaskEnds>()));
        }
    }

    /// Looks at the state after a tick. An error says where the two runs part.
    pub fn note(&mut self, host: &mut GameplayHost, world: &World) -> Result<(), Box<dyn Error>> {
        self.ticks += 1;
        let ended = host.vm_mut().take_task_replay_log().into_iter().map(|task| {
            let is_stopped = task.cancelled || task.timed_out;
            (task.task_id.spawn_tick, task.task_id.spawn_seq, task.completion_tick, !is_stopped)
        });
        self.run.ends.extend(ended);
        if self.keep == Some(self.ticks) {
            let beside = self.path.with_extension("state");
            let state = state_of(host, world)?;
            match &self.first {
                None => std::fs::write(beside, state)?,
                Some(_) => println!("tick {}: {}", self.ticks, difference(&std::fs::read(beside)?, &state)),
            }
        }
        if self.ticks % self.run.every != 0 {
            return Ok(());
        }
        let sum: String = Sha256::digest(state_of(host, world)?).iter().map(|byte| format!("{byte:02x}")).collect();
        let at = self.run.sums.len();
        let then = self.first.as_ref().map(|first| first.sums.get(at));
        let is_same = then.is_none_or(|then| then == Some(&sum));
        self.run.sums.push(sum);
        if is_same {
            return Ok(());
        }
        Err(match then.flatten() {
            Some(_) => format!("difference between tick {} and {}", at as u32 * self.run.every, self.ticks),
            None => format!("the first run ended before tick {}", self.ticks),
        }
        .into())
    }

    pub fn finish(self) -> Result<(), Box<dyn Error>> {
        let Some(first) = &self.first else {
            std::fs::write(&self.path, serde_json::to_vec(&self.run)?)?;
            println!("recorded {} ticks with {} checksums and {} tasks", self.ticks, self.run.sums.len(), self.run.ends.len());
            return Ok(());
        };
        if first.sums.len() > self.run.sums.len() {
            return Err(format!("this run ended after {} ticks, before the first run", self.ticks).into());
        }
        println!("deterministic over {} ticks, {} checksums identical", self.ticks, self.run.sums.len());
        Ok(())
    }
}

/// Everything a tick can change, without the counts of a profiler.
fn state_of(host: &GameplayHost, world: &World) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut state = host.state_digest(world)?;
    if let Some(vm) = state.windows(4).rposition(|part| part == b"\0VM\0")
        && let Some(lines) = state[vm..].windows(6).position(|part| part == b"\nline ")
    {
        state.truncate(vm + lines);
    }
    Ok(state)
}

/// Where two states differ, with the names that come before, as most bytes of a state are none.
fn difference(then: &[u8], now: &[u8]) -> String {
    let Some(at) = then.iter().zip(now).position(|(a, b)| a != b).or((then.len() != now.len()).then(|| then.len().min(now.len())))
    else {
        return "states are identical".into();
    };
    let names = |state: &[u8]| {
        let text = |byte: &u8| byte.is_ascii_graphic() || *byte == b' ';
        let before = &state[at.saturating_sub(4_000)..at];
        let mut names: Vec<_> = before.split(|byte| !text(byte)).filter(|name| name.len() > 3).map(String::from_utf8_lossy).collect();
        names.split_off(names.len().saturating_sub(12)).join(" | ")
    };
    let near = |state: &[u8]| state[at.min(state.len())..(at + 80).min(state.len())].escape_ascii().to_string();
    format!(
        "states differ at byte {at} of {} and {}\n  after {}\n  first run:  {}\n  second run: {}",
        then.len(),
        now.len(),
        names(now),
        near(then),
        near(now)
    )
}

/// A player made up from a number, who holds and presses everything a game knows, for a while each.
pub struct Inputs {
    chance: u64,
    held: Vec<Held>,
}

struct Held {
    name: String,
    two_ways: bool,
    axis: f32,
    /// So many ticks until it changes.
    left: u32,
}

impl Inputs {
    pub fn new(seed: i64, actions: &[String], is_3d: bool) -> Self {
        let own: Vec<Action> = actions.iter().filter_map(|action| packages::action(action)).collect();
        let engine = packages::engine_actions(is_3d).into_iter();
        let mut all: Vec<_> = engine.filter(|action| own.iter().all(|own| own.name != action.name)).collect();
        all.extend(own);
        all.sort_by(|a, b| a.name.cmp(&b.name));
        // One that ends the game would end the test.
        let held = all.into_iter().filter(|action| !action.name.contains("quit"));
        let held = held.map(|action| Held { two_ways: !action.minus.is_empty(), name: action.name, axis: 0.0, left: 0 });
        Self { chance: seed as u64, held: held.collect() }
    }

    pub fn next(&mut self) -> TickInput {
        let chance = &mut self.chance;
        let mut below = |most: u64| splitmix(chance) % most;
        let mut tick = TickInput::default();
        for held in &mut self.held {
            let before = held.axis;
            if matches!(&*held.name, "look_x" | "look_y" | "pointer_x" | "pointer_y") {
                let share = below(2_001) as f32 / 1_000.0 - 1.0;
                held.axis = if held.name.starts_with("look") { share * 6.0 } else { before + (share - before) * 0.1 };
                tick = tick.with(&held.name, held.axis, false, false);
                continue;
            }
            if held.left == 0 {
                held.left = 5 + below(85) as u32;
                held.axis = match (before != 0.0, held.two_ways) {
                    (true, _) => 0.0,
                    (false, true) if below(2) == 0 => -1.0,
                    (false, _) => 1.0,
                };
            }
            held.left -= 1;
            let is_held = held.axis != 0.0;
            tick = tick.with(&held.name, held.axis, is_held, is_held && before == 0.0);
        }
        tick
    }
}

/// SplitMix64, which is the same everywhere.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut mixed = *state;
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}
