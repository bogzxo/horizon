use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);
static PLAYBACK_SPEED_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Global motion policy (portable; no window/backend dependency).
pub struct MotionPolicy;

impl MotionPolicy {
    pub fn reduced_motion() -> bool {
        REDUCED_MOTION.load(Ordering::Relaxed)
    }

    pub fn set_reduced_motion(value: bool) {
        REDUCED_MOTION.store(value, Ordering::Relaxed);
    }

    /// Playback speed multiplier (used for critical thermal mode in C#; configurable here).
    pub fn playback_speed() -> f32 {
        f32::from_bits(PLAYBACK_SPEED_BITS.load(Ordering::Relaxed)).max(0.0)
    }

    /// Sets the playback speed. A negative or non-finite speed is ignored so a bad value can
    /// never freeze or explode every animation.
    pub fn set_playback_speed(speed: f32) {
        if speed.is_finite() {
            PLAYBACK_SPEED_BITS.store(speed.max(0.0).to_bits(), Ordering::Relaxed);
        }
    }
}

static CLOCK_OVERRIDE_BITS: AtomicU64 = AtomicU64::new(0);
static CLOCK_OVERRIDDEN: AtomicBool = AtomicBool::new(false);

/// The portable monotonic clock motion leases are timed by, in seconds.
///
/// Native builds read [`std::time::Instant`]. In a browser (`wasm32-unknown-unknown`, where
/// `Instant::now()` panics) it reads `performance.now()`. A host with neither (a worker with
/// no `window`, a deterministic replay) drives it with [`MotionClock::set_override`].
pub struct MotionClock;

impl MotionClock {
    /// Seconds since an arbitrary start, never going backwards.
    pub fn now() -> f64 {
        if CLOCK_OVERRIDDEN.load(Ordering::Acquire) {
            return f64::from_bits(CLOCK_OVERRIDE_BITS.load(Ordering::Relaxed));
        }
        platform_now()
    }

    /// Takes the clock over with a host supplied time in seconds, or gives it back with
    /// `None`. A non-finite time is ignored.
    pub fn set_override(seconds: Option<f64>) {
        match seconds {
            Some(s) if s.is_finite() => {
                CLOCK_OVERRIDE_BITS.store(s.to_bits(), Ordering::Relaxed);
                CLOCK_OVERRIDDEN.store(true, Ordering::Release);
            }
            Some(_) => {}
            None => CLOCK_OVERRIDDEN.store(false, Ordering::Release),
        }
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn platform_now() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn platform_now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now() / 1000.0)
}

/// Length of one lease window, the time a renewal stays counted.
const WINDOW_SECS: f64 = 0.05;

fn epoch_now() -> i64 {
    (MotionClock::now() / WINDOW_SECS).floor() as i64 + 1
}

/// How many leases were renewed in the current and the previous window.
#[derive(Debug)]
struct Counter {
    epoch: i64,
    current: u32,
    previous: u32,
}

impl Counter {
    fn advance(&mut self, now: i64) {
        if now <= self.epoch {
            return;
        }
        self.previous = if now == self.epoch + 1 {
            self.current
        } else {
            0
        };
        self.current = 0;
        self.epoch = now;
    }

    fn renew(&mut self, old: i64, now: i64) {
        self.advance(now);
        if now == self.epoch {
            if old == self.epoch - 1 && self.previous > 0 {
                self.previous -= 1;
            }
            self.current += 1;
        } else if now == self.epoch - 1 {
            self.previous += 1;
        }
    }

    fn release(&mut self, old: i64, now: i64) {
        self.advance(now);
        if old == self.epoch && self.current > 0 {
            self.current -= 1;
        } else if old == self.epoch - 1 && self.previous > 0 {
            self.previous -= 1;
        }
    }

    fn active_at(&mut self, now: i64) -> u32 {
        self.advance(now);
        self.current + self.previous
    }
}

static ACTIVE: Mutex<Counter> = Mutex::new(Counter {
    epoch: 0,
    current: 0,
    previous: 0,
});

fn with_counter<R>(f: impl FnOnce(&mut Counter) -> R) -> R {
    // A panic in another thread must not stop the window from ever calming down.
    f(&mut ACTIVE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A short, renewable indication that an animation is still advancing, counted process-wide so
/// a window can ask whether anything is moving ([`MotionLease::active_count`]) and decide to
/// keep drawing at the full rate.
///
/// A lease is a value that owners may copy or abandon, so it expires by itself: it counts for
/// the window it was renewed in and the one after (50 to 100 ms). Renewing more than once in a
/// window is a no-op, so it is cheap to call on every step. Port of the C# `MotionLease`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotionLease {
    renewal_epoch: i64,
}

impl MotionLease {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports motion once per time window while advancing.
    pub fn renew(&mut self) {
        let epoch = epoch_now();
        if self.renewal_epoch == epoch {
            return;
        }
        let old = self.renewal_epoch;
        with_counter(|c| c.renew(old, epoch));
        self.renewal_epoch = epoch;
    }

    /// Ends this lease immediately when motion explicitly stops.
    pub fn release(&mut self) {
        if self.renewal_epoch == 0 {
            return;
        }
        let (old, now) = (self.renewal_epoch, epoch_now());
        with_counter(|c| c.release(old, now));
        self.renewal_epoch = 0;
    }

    /// Whether this lease was renewed recently enough to still count.
    pub fn is_active(&self) -> bool {
        self.renewal_epoch != 0 && epoch_now() - self.renewal_epoch <= 1
    }

    /// How many leases, across the whole process, are renewed right now.
    pub fn active_count() -> u32 {
        let now = epoch_now();
        with_counter(|c| c.active_at(now))
    }

    /// Effective dt after policy playback speed, limited to what one spring or scroll step
    /// should ever integrate (a twentieth of a second). For UI physics that is stepped by
    /// dt; time-based tweens are not clamped, they jump to where they belong after a hitch.
    pub fn scaled_dt(dt: f32) -> f32 {
        if !dt.is_finite() {
            return 0.0;
        }
        (dt * MotionPolicy::playback_speed()).clamp(0.0, 1.0 / 20.0)
    }

    /// A frame time after the playback speed, without a limit. Non-finite or negative is 0.
    pub fn playback_dt(dt: f32) -> f32 {
        if !dt.is_finite() || dt <= 0.0 {
            return 0.0;
        }
        let scaled = dt * MotionPolicy::playback_speed();
        if scaled.is_finite() { scaled } else { 0.0 }
    }

    pub fn reduced_motion() -> bool {
        MotionPolicy::reduced_motion()
    }
}

/// Timed frame demand accumulator (reusable, no per-tick allocation).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameDemand {
    next_after_secs: Option<f32>,
    immediate: bool,
}

impl FrameDemand {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_now(&mut self) {
        self.immediate = true;
    }

    pub fn request_after(&mut self, seconds: f32) {
        if !seconds.is_finite() {
            return;
        }
        let s = seconds.max(0.0);
        self.next_after_secs = Some(match self.next_after_secs {
            Some(cur) => cur.min(s),
            None => s,
        });
    }

    pub fn take(&mut self) -> Option<f32> {
        if self.immediate {
            self.immediate = false;
            self.next_after_secs = None;
            return Some(0.0);
        }
        self.next_after_secs.take()
    }

    pub fn is_pending(&self) -> bool {
        self.immediate || self.next_after_secs.is_some()
    }

    pub fn clear(&mut self) {
        self.immediate = false;
        self.next_after_secs = None;
    }
}
