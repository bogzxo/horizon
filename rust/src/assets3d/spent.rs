//! What the workers spend their time on while a scene loads and how much memory it takes, for a line in the log.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) enum Work {
    /// Models and pictures as somebody made them.
    Sources,
    Meshes,
    /// The smaller levels of a texture.
    Levels,
    WritePng,
    ReadPng,
    Blocks,
}

const NAMES: [&str; 6] = [
    "models and pictures as they came",
    "meshes",
    "smaller levels of textures",
    "writing textures",
    "reading textures again",
    "blocks for the graphics card",
];

/// Microseconds of all threads together.
static SPENT: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];

/// The most main memory in use at the end of any work, in bytes.
static MOST: AtomicU64 = AtomicU64::new(0);

/// When [`begin`] was called.
static BEGAN: Mutex<Option<Instant>> = Mutex::new(None);

/// Does some work and counts how long it took. Not for something that calls this too, or it would count twice.
pub(super) fn on<T>(work: Work, run: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let made = run();
    SPENT[work as usize].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
    // What was made and what it was made from are both still there.
    MOST.fetch_max(in_use(), Ordering::Relaxed);
    made
}

/// Bytes of main memory that the program uses at the moment, 0 where nobody knows.
fn in_use() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    return memory_stats::memory_stats().map_or(0, |all| all.physical_mem as u64);
    #[cfg(target_arch = "wasm32")]
    return 0;
}

/// Begins to count from nothing.
pub(super) fn begin() {
    SPENT.iter().for_each(|spent| spent.store(0, Ordering::Relaxed));
    MOST.store(0, Ordering::Relaxed);
    *BEGAN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

/// All since [`begin`], the longest first. `None` if it isn't worth a line.
pub(super) fn told() -> Option<String> {
    let began = BEGAN.lock().unwrap_or_else(PoisonError::into_inner).take()?;
    say(began.elapsed(), SPENT.each_ref().map(|spent| spent.load(Ordering::Relaxed)), MOST.load(Ordering::Relaxed))
}

fn say(whole: Duration, spent: [u64; NAMES.len()], most: u64) -> Option<String> {
    let all: u64 = spent.iter().sum();
    if all < 1_000_000 {
        return None;
    }
    let mut parts: Vec<_> = spent.into_iter().zip(NAMES).filter(|(time, _)| *time >= 50_000).collect();
    parts.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    let seconds = |time: u64| time as f64 / 1e6;
    let parts: Vec<_> = parts.into_iter().map(|(time, name)| format!("{name} {:.1} s", seconds(time))).collect();
    let (whole, all, parts) = (whole.as_secs_f64(), seconds(all), parts.join(", "));
    let mut line = format!("The scene took {whole:.1} s to load, and the workers were busy for {all:.1} s: {parts}.");
    if most > 0 {
        line += &format!(" At most {:.0} MB of main memory were in use.", most as f64 / 1e6);
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_comes_first_and_little_is_left_out() {
        let whole = Duration::from_millis(1_200);
        assert_eq!(say(whole, [100_000, 200_000, 0, 0, 0, 0], 5_000_000), None);
        assert_eq!(
            say(whole, [1_000_000, 2_600_000, 0, 10_000, 0, 0], 1_234_000_000).unwrap(),
            "The scene took 1.2 s to load, and the workers were busy for 3.6 s: meshes 2.6 s, models and pictures as they came 1.0 s. \
             At most 1234 MB of main memory were in use."
        );
    }
}
