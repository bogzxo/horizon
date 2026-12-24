//! Whether an output always has its next samples in time, and if not, why.

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
use std::{
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

/// How the sound has gone since the start. It is only counted on Windows, where an output says how much it still has.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SoundFlow {
    /// How often the output has got samples.
    pub blocks: u64,
    /// Breaks because the system let the thread wait. A longer reserve helps against them, if it is longer than the wait.
    pub came_late: u64,
    /// Breaks because it took too long to mix a block. A longer reserve only hides them.
    pub took_long: u64,
    /// The longest break, in milliseconds.
    pub longest_break: f32,
    /// The longest time from one block to the next at such a break, in milliseconds.
    pub longest_wait: f32,
    /// The longest time to mix a block, in milliseconds.
    pub longest_block: f32,
    /// How many milliseconds the output holds.
    pub reserve: f32,
    /// Blocks that went on as before because the game was just writing down what it wants.
    pub without_notes: u64,
    /// Blocks in which music was silent because it was just being read.
    pub without_music: u64,
}

impl SoundFlow {
    pub fn breaks(&self) -> u64 {
        self.came_late + self.took_long
    }
}

impl std::fmt::Display for SoundFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} breaks in {} blocks with a reserve of {:.0} ms, the longest {:.0} ms. {} because the thread came late (at most \
             {:.0} ms after the block before), {} because a block took too long (at most {:.1} ms). {} blocks without the game's \
             newest changes, {} without music that was still being read",
            self.breaks(),
            self.blocks,
            self.reserve,
            self.longest_break,
            self.came_late,
            self.longest_wait,
            self.took_long,
            self.longest_block,
            self.without_notes,
            self.without_music,
        )
    }
}

/// The counts, times in microseconds.
#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
#[derive(Default)]
pub(crate) struct Counts {
    blocks: AtomicU64,
    came_late: AtomicU64,
    took_long: AtomicU64,
    longest_break: AtomicU64,
    longest_wait: AtomicU64,
    longest_block: AtomicU64,
    reserve: AtomicU64,
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
impl Counts {
    pub fn read(&self) -> SoundFlow {
        let ms = |of: &AtomicU64| of.load(Relaxed) as f32 / 1000.0;
        SoundFlow {
            blocks: self.blocks.load(Relaxed),
            came_late: self.came_late.load(Relaxed),
            took_long: self.took_long.load(Relaxed),
            longest_break: ms(&self.longest_break),
            longest_wait: ms(&self.longest_wait),
            longest_block: ms(&self.longest_block),
            reserve: ms(&self.reserve),
            ..SoundFlow::default()
        }
    }
}

/// Watches one stream, on its thread.
#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
pub(crate) struct Watch {
    counts: Arc<Counts>,
    rate: u32,
    /// How many frames the output holds, the most it has asked for. Its first question is for all of them.
    room: usize,
    /// What it still had when the last block was asked for, and how much that was.
    had: usize,
    asked: usize,
    begun: Option<Instant>,
    ended: Option<Instant>,
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
impl Watch {
    pub fn new(counts: Arc<Counts>, rate: u32) -> Self {
        Self { counts, rate: rate.max(1), room: 0, had: 0, asked: 0, begun: None, ended: None }
    }

    fn lasts(&self, frames: usize) -> Duration {
        Duration::from_secs_f64(frames as f64 / f64::from(self.rate))
    }

    fn broke(&self, reason: &AtomicU64, silence: Duration) {
        reason.fetch_add(1, Relaxed);
        self.counts.longest_break.fetch_max(silence.as_micros() as u64, Relaxed);
    }

    /// The output asks for so many frames.
    pub fn begin(&mut self, frames: usize, now: Instant) {
        self.counts.blocks.fetch_add(1, Relaxed);
        if frames > self.room {
            self.room = frames;
            self.counts.reserve.store(self.lasts(frames).as_micros() as u64, Relaxed);
        } else if let (Some(begun), Some(ended)) = (self.begun, self.ended)
            && frames == self.room
        {
            // It has nothing left. A pause leaves it what it had.
            let mixing = ended.saturating_duration_since(begun);
            let left = self.lasts(self.had).saturating_sub(mixing) + self.lasts(self.asked);
            self.broke(&self.counts.came_late, now.saturating_duration_since(ended).saturating_sub(left));
            self.counts.longest_wait.fetch_max(now.saturating_duration_since(begun).as_micros() as u64, Relaxed);
        }
        (self.had, self.asked, self.begun) = (self.room - frames, frames, Some(now));
    }

    /// They are mixed.
    pub fn end(&mut self, now: Instant) {
        let mixing = self.begun.map_or(Duration::ZERO, |begun| now.saturating_duration_since(begun));
        self.counts.longest_block.fetch_max(mixing.as_micros() as u64, Relaxed);
        let had = self.lasts(self.had);
        if self.had > 0 && mixing > had {
            self.broke(&self.counts.took_long, mixing - had);
        }
        self.ended = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_break_has_a_reason() {
        let counts = Arc::new(Counts::default());
        let mut watch = Watch::new(counts.clone(), 48_000);
        let start = Instant::now();
        // An output that holds 20 ms and asks for 10 at a time: when it asks, when it gets them, and how much it asks for.
        let mut block = |asks: u64, gets: u64, frames: usize| {
            watch.begin(frames, start + Duration::from_millis(asks));
            watch.end(start + Duration::from_millis(gets));
        };
        block(0, 0, 960);
        block(10, 11, 480);
        block(20, 21, 480);
        assert_eq!(counts.read().breaks(), 0);
        assert_eq!(counts.read().reserve, 20.0);

        // The thread comes 60 ms after the last block. It had 9 ms and got 10 more.
        block(81, 82, 960);
        let flow = counts.read();
        assert_eq!((flow.came_late, flow.took_long), (1, 0));
        assert!((flow.longest_break - 41.0).abs() < 0.1, "{flow}");
        assert_eq!(flow.longest_wait, 61.0);

        // Then a block takes 100 ms, while the output has 10.
        block(92, 192, 480);
        let flow = counts.read();
        assert_eq!((flow.came_late, flow.took_long), (1, 1));
        assert!((flow.longest_break - 90.0).abs() < 0.1, "{flow}");
        assert_eq!((flow.blocks, flow.longest_block), (5, 100.0));
    }
}
