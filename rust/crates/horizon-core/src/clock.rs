//! A monotonic tick source that works in the browser as well as natively.
use web_time::Instant;

/// Nanosecond ticks since the clock was made, the shape [`SimulationLoop`](crate::threading::SimulationLoop)
/// and [`SnapshotClock`](crate::threading::SnapshotClock) take their time in.
///
/// Built on `web_time`, so it reads `performance.now()` on `wasm32-unknown-unknown` instead of
/// `std::time::Instant`, which panics there. Ticks never go backwards and are always positive.
#[derive(Clone, Copy, Debug)]
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    /// Ticks in one second.
    pub const FREQUENCY: i64 = 1_000_000_000;

    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }

    /// Ticks since the clock was made, at least 1 so a zero stamp can mean "never".
    pub fn ticks(&self) -> i64 {
        let nanos = Instant::now()
            .saturating_duration_since(self.origin)
            .as_nanos();
        i64::try_from(nanos).unwrap_or(i64::MAX).max(1)
    }

    /// Seconds since the clock was made.
    pub fn seconds(&self) -> f64 {
        self.ticks() as f64 / Self::FREQUENCY as f64
    }

    /// A tick function for loops that take a boxed clock.
    pub fn into_fn(self) -> Box<dyn Fn() -> i64 + Send> {
        Box::new(move || self.ticks())
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Measures spans in seconds, treating a clock that misbehaves as no time passing.
#[derive(Clone, Copy, Debug)]
pub struct Stopwatch {
    started: Instant,
}

impl Stopwatch {
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
        }
    }

    /// Seconds since [`Stopwatch::start`] or the last [`Stopwatch::lap`]'s reset.
    pub fn elapsed(&self) -> f32 {
        Instant::now()
            .saturating_duration_since(self.started)
            .as_secs_f32()
    }

    /// Seconds since the previous lap, restarting the span.
    pub fn lap(&mut self) -> f32 {
        let now = Instant::now();
        let seconds = now.saturating_duration_since(self.started).as_secs_f32();
        self.started = now;
        seconds
    }
}
