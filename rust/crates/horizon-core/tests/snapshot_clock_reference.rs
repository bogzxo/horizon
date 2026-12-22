//! The 13 methods of `Horizon.Tests/Core/SnapshotClockTests.cs`, one Rust test each, run against
//! `horizon_core::threading::SnapshotClock` with times the test gives it. Nothing here reads a clock
//! or sleeps: the pacing cases (steady, uncapped, refresh rate, a very late tick) feed `acquire` and
//! `end_capture` the stopwatch ticks of an imagined run, as the C# tests do, so they are
//! deterministic. The tolerances are the C# ones. Which test is which C# method is in the doc
//! comment of every test and in `docs/coverage/snapshot-clock.md`.
//!
//! The C# tests draw their lateness and jitter from `System.Random` with seeds 7, 11 and 3. Those
//! streams cannot be reproduced here, so a small generator of the same ranges stands in. The ranges
//! and every assertion bound are unchanged.
//!
//! The clock counts in a frequency the caller names. 10 MHz is what `Stopwatch.Frequency` is on
//! Windows, so `TICK` (a 120 Hz simulation) is the same whole number of ticks as in C#.
//!
//! No allocation on the hot path is not tested here: counting allocations takes a global allocator,
//! which is `unsafe` to write, and the workspace forbids `unsafe`. It is held by inspection, see
//! `docs/coverage/snapshot-clock.md`.

use horizon_core::threading::{Blendable, PresentationMode, Snapshot, SnapshotClock};

const FREQUENCY: i64 = 10_000_000;
const TICK: i64 = FREQUENCY / 120;

fn clock() -> SnapshotClock {
    SnapshotClock::new(FREQUENCY)
}

/// `Publish` of the C# test class: a capture holding one value, ended at `stamp` and published at
/// `published_at` (the stamp itself when 0). The simulated time is `value / 120`.
fn publish<T: Copy + Default>(
    clock: &SnapshotClock,
    state: &Snapshot<T>,
    value: T,
    time: f64,
    stamp: i64,
    published_at: i64,
) {
    clock.begin_capture();
    assert!(state.publish(clock, value));
    clock.end_capture(
        stamp,
        time,
        if published_at == 0 {
            stamp
        } else {
            published_at
        },
    );
}

fn publish_int(
    clock: &SnapshotClock,
    state: &Snapshot<i32>,
    value: i32,
    stamp: i64,
    published_at: i64,
) {
    publish(
        clock,
        state,
        value,
        f64::from(value) / 120.0,
        stamp,
        published_at,
    );
}

/// A small deterministic generator (SplitMix64) for the pacing cases.
struct Random(u64);

impl Random {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// In `[0, n)`.
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Position(f32);

impl Blendable for Position {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        Self(from.0 + (to.0 - from.0) * amount)
    }
}

/// `Before_the_first_publish_a_frame_has_nothing_to_draw`
#[test]
fn before_the_first_publish_a_frame_has_nothing_to_draw() {
    let clock = clock();
    let frame = clock.acquire(PresentationMode::Interpolated, TICK);
    assert!(!frame.has_snapshot());
    assert_eq!(frame.current_slot, -1);
    clock.release();
}

/// `A_frame_holds_the_newest_snapshot_and_the_one_before_it`
#[test]
fn a_frame_holds_the_newest_snapshot_and_the_one_before_it() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    publish_int(&clock, &state, 1, TICK, 0);
    publish_int(&clock, &state, 2, TICK * 2, 0);
    publish_int(&clock, &state, 3, TICK * 3, 0);

    let frame = clock.acquire(PresentationMode::Interpolated, TICK * 4);
    let pair = state.try_get_pair(frame).expect("a pair");
    assert_eq!(pair.previous, 2);
    assert_eq!(pair.current, 3);
    assert!(pair.continuous);
    clock.release();
}

/// `Latest_shows_the_newest_snapshot_as_it_is`
#[test]
fn latest_shows_the_newest_snapshot_as_it_is() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    publish_int(&clock, &state, 1, TICK, 0);
    publish_int(&clock, &state, 2, TICK * 2, 0);

    let frame = clock.acquire(PresentationMode::Latest, TICK * 2);
    assert_eq!(frame.alpha, 1.0);
    assert_eq!(frame.previous_slot, frame.current_slot);
    assert_eq!(state.try_get(frame), Some(2));
    clock.release();
}

/// `The_slots_a_frame_holds_are_never_written_to`
#[test]
fn the_slots_a_frame_holds_are_never_written_to() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    publish_int(&clock, &state, 1, TICK, 0);
    publish_int(&clock, &state, 2, TICK * 2, 0);

    let frame = clock.acquire(PresentationMode::Interpolated, TICK * 2);

    // The simulation goes on and on while the frame is drawn, a slow frame
    for i in 3..50 {
        publish_int(&clock, &state, i, TICK * i64::from(i), 0);
    }

    let pair = state.try_get_pair(frame).expect("the held pair");
    assert_eq!((pair.previous, pair.current), (1, 2));
    clock.release();

    // The next frame is drawn from the newest there is, and whatever whole snapshot is left before it
    let next = clock.acquire(PresentationMode::Interpolated, TICK * 50);
    let pair = state.try_get_pair(next).expect("the next pair");
    assert_eq!(pair.current, 49);
    assert!(pair.previous < pair.current);
    clock.release();
}

/// `Steady_ticks_are_shown_at_a_steady_pace`
#[test]
fn steady_ticks_are_shown_at_a_steady_pace() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    // Ticks that come exactly on time, published a little after the moment they stand for
    let lateness = TICK / 10;
    let mut published = 0i64;
    let mut last_shown = f64::NAN;
    let mut steps = Vec::new();

    // Frames at a rate that doesn't line up with the ticks at all
    let frame = FREQUENCY / 144;
    let mut now = TICK;
    while now < TICK * 600 {
        while (published + 1) * TICK + lateness <= now {
            published += 1;
            publish_int(
                &clock,
                &state,
                published as i32,
                published * TICK,
                published * TICK + lateness,
            );
        }

        let shown = clock.acquire(PresentationMode::Interpolated, now);
        if shown.has_snapshot() && published > 60 {
            if !last_shown.is_nan() {
                steps.push(shown.presentation_time - last_shown);
            }
            last_shown = shown.presentation_time;
        }

        clock.release();
        now += frame;
    }

    // Every frame moves the shown time on by as much as real time went by, give or take a whisker
    assert!(
        steps.len() > 600,
        "only {} steps were measured",
        steps.len()
    );
    let expected = 1.0 / 144.0;
    for step in &steps {
        assert!(
            (expected * 0.9..=expected * 1.1).contains(step),
            "a step of {step} when {expected} went by"
        );
    }
}

/// `Pace`: run frames against ticks that are published a bit late, by however much late the lateness
/// says, and measure what the pacing example measures: how far each frame's step of shown time is
/// off the real time that went by, as a share of it (root mean square), and how many frames had to
/// stand still for want of a tick.
fn pace(
    frame: i64,
    mut lateness: impl FnMut(i64) -> i64,
    mut frame_jitter: impl FnMut(i64) -> i64,
    ticks: i64,
) -> (f64, f64) {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    let (mut published, mut frames, mut still) = (0i64, 0i64, 0i64);
    let (mut last_shown, mut error, mut expected) = (f64::NAN, 0.0f64, 0.0f64);
    let mut next_late = lateness(1);

    let mut now = TICK;
    let mut i = 0i64;
    while now < TICK * ticks {
        while (published + 1) * TICK + next_late <= now {
            published += 1;
            publish_int(
                &clock,
                &state,
                published as i32,
                published * TICK,
                published * TICK + next_late,
            );
            next_late = lateness(published + 1);
        }

        let shown = clock.acquire(PresentationMode::Interpolated, now);

        // A second in, once the clock has had a chance to settle
        if shown.has_snapshot() && published > 120 {
            if !last_shown.is_nan() && shown.real_delta > 0.0 {
                let step = shown.presentation_time - last_shown;
                let real = f64::from(shown.real_delta);
                error += (step - real) * (step - real);
                expected += real;
                frames += 1;
                if step == 0.0 {
                    still += 1;
                }
            }
            last_shown = shown.presentation_time;
        }

        clock.release();
        now += frame + frame_jitter(i);
        i += 1;
    }

    assert!(frames > 100, "only {frames} frames were measured");
    (
        (error / frames as f64).sqrt() / (expected / frames as f64),
        still as f64 / frames as f64,
    )
}

/// `Uncapped_frames_are_paced_evenly_however_late_the_ticks_come`
#[test]
fn uncapped_frames_are_paced_evenly_however_late_the_ticks_come() {
    // What a real simulation thread looks like: done a few hundred microseconds after its tick was
    // due, give or take, now and then a lot later (a collection, a busy physics step)
    let mut random = Random(7);
    let late = move |_tick: i64| {
        let mut ms = 0.25 + random.unit() * 0.5;
        if random.below(20) == 0 {
            ms += 2.0 + random.unit() * 2.0;
        }
        (ms / 1000.0 * FREQUENCY as f64) as i64
    };

    // Frames about 2000 times a second, each a little early or late
    let mut jitter = Random(11);
    let jitter = move |_frame: i64| ((jitter.unit() - 0.5) * 0.0001 * FREQUENCY as f64) as i64;

    let (off, still) = pace(FREQUENCY / 2000, late, jitter, 1200);

    eprintln!(
        "uncapped: off {:.3}%, still {:.4}%",
        off * 100.0,
        still * 100.0
    );
    assert!(off < 0.02, "uncapped frames are off by {:.1}%", off * 100.0);
    assert!(
        still < 0.001,
        "{:.2}% of the frames stood still",
        still * 100.0
    );
}

/// `Frames_at_a_refresh_rate_are_paced_evenly_however_late_the_ticks_come`
#[test]
fn frames_at_a_refresh_rate_are_paced_evenly_however_late_the_ticks_come() {
    for rate in [60i64, 144, 240] {
        // A generator of its own for every rate, as one run of the C# loop uses up the stream
        let mut random = Random(3);
        let late =
            move |_tick: i64| ((0.25 + random.unit() * 1.5) / 1000.0 * FREQUENCY as f64) as i64;
        let (off, still) = pace(FREQUENCY / rate, late, |_| 0, 1200);
        assert!(
            off < 0.01,
            "frames at {rate} Hz are off by {:.2}%",
            off * 100.0
        );
        assert!(
            still == 0.0,
            "{:.2}% of the frames at {rate} Hz stood still",
            still * 100.0
        );
    }
}

/// `A_tick_that_is_very_late_is_waited_for_and_never_jumped_to`
#[test]
fn a_tick_that_is_very_late_is_waited_for_and_never_jumped_to() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    // On time, half a millisecond late, except for one that's held up a good 6 milliseconds (a collection, say)
    let late = |tick: i64| (if tick == 300 { 6_000 } else { 500 }) * FREQUENCY / 1_000_000;

    let mut published = 0i64;
    let mut next_late = late(1);
    let mut last_shown = f64::NAN;
    let frame = FREQUENCY / 2000;
    let mut judged = 0;

    let mut now = TICK;
    while now < TICK * 600 {
        while (published + 1) * TICK + next_late <= now {
            published += 1;
            publish_int(
                &clock,
                &state,
                published as i32,
                published * TICK,
                published * TICK + next_late,
            );
            next_late = late(published + 1);
        }

        let shown = clock.acquire(PresentationMode::Interpolated, now);
        if shown.has_snapshot() && published > 120 {
            // Held for a bit at worst, then on at the pace of real time (give or take how hard it's
            // being eased), never a leap to make up for it
            if !last_shown.is_nan() {
                let step = shown.presentation_time - last_shown;
                let most = f64::from(shown.real_delta) * 1.06;
                assert!(
                    (0.0..=most).contains(&step),
                    "a step of {step} in a frame of {} at tick {published}",
                    shown.real_delta
                );
                judged += 1;
            }
            last_shown = shown.presentation_time;
        }

        clock.release();
        now += frame;
    }

    assert!(judged > 1000, "only {judged} frames were judged");
}

/// `A_break_is_not_blended_across`
#[test]
fn a_break_is_not_blended_across() {
    let clock = clock();
    let state = Snapshot::<Position>::new();

    publish(&clock, &state, Position(0.0), 0.0, TICK, TICK);

    state.break_continuity();

    publish(
        &clock,
        &state,
        Position(1000.0),
        1.0 / 120.0,
        TICK * 2,
        TICK * 2,
    );

    // Halfway between the two
    let mut frame = clock.acquire(PresentationMode::Interpolated, TICK * 2 + TICK / 2);
    frame.alpha = 0.5;

    let pair = state.try_get_pair(frame).expect("a pair");
    assert!(!pair.continuous);
    assert_eq!(state.try_blend(frame), Some(Position(0.0)));

    // All the way there it is where it was put
    let mut end = frame;
    end.alpha = 1.0;
    assert_eq!(state.try_blend(end), Some(Position(1000.0)));
    clock.release();
}

/// `Something_that_is_new_is_shown_as_it_is`
#[test]
fn something_that_is_new_is_shown_as_it_is() {
    let clock = clock();
    let old = Snapshot::<Position>::new();
    let spawned = Snapshot::<Position>::new();

    publish(&clock, &old, Position(0.0), 0.0, TICK, TICK);

    clock.begin_capture();
    assert!(old.publish(&clock, Position(10.0)));
    assert!(spawned.publish(&clock, Position(500.0)));
    clock.end_capture(TICK * 2, 1.0 / 120.0, TICK * 2);

    let mut frame = clock.acquire(PresentationMode::Interpolated, TICK * 2);
    frame.alpha = 0.5;

    assert_eq!(old.try_blend(frame), Some(Position(5.0)));
    assert_eq!(spawned.try_blend(frame), Some(Position(500.0)));
    clock.release();
}

/// `Something_that_was_not_published_is_not_there`
#[test]
fn something_that_was_not_published_is_not_there() {
    let clock = clock();
    let shown = Snapshot::<Position>::new();
    let hidden = Snapshot::<Position>::new();

    clock.begin_capture();
    assert!(shown.publish(&clock, Position(1.0)));
    assert!(hidden.publish(&clock, Position(1.0)));
    clock.end_capture(TICK, 0.0, TICK);

    // Switched off: no longer published
    clock.begin_capture();
    assert!(shown.publish(&clock, Position(2.0)));
    clock.end_capture(TICK * 2, 1.0 / 120.0, TICK * 2);

    let frame = clock.acquire(PresentationMode::Interpolated, TICK * 2);
    assert!(shown.try_get(frame).is_some());
    assert!(hidden.try_get(frame).is_none());
    clock.release();
}

/// `Publishing_outside_of_a_capture_keeps_nothing`. C# also publishes to a null clock, which has no
/// Rust form, a `&SnapshotClock` is always there. What is left is a clock with no capture open, and
/// one whose capture has ended.
#[test]
fn publishing_outside_of_a_capture_keeps_nothing() {
    let clock = clock();
    let state = Snapshot::<i32>::new();

    assert!(!state.publish(&clock, 5));

    publish_int(&clock, &state, 1, TICK, 0);
    assert!(!state.publish(&clock, 6), "the capture has ended");

    // And what it tried to publish is not there
    let frame = clock.acquire(PresentationMode::Latest, TICK * 2);
    assert_eq!(state.try_get(frame), Some(1));
    clock.release();
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Pair {
    a: i64,
    b: i64,
}

/// `Drawing_and_simulating_at_once_never_sees_half_a_snapshot`. Two real threads, which is the
/// point, so it is native only (a browser has one). The clock is read in nanoseconds, so the tick a
/// publish was made at is the time it was made. Raced for so many frames rather than for so long,
/// as in C#; the time only ends a clock that hangs.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn drawing_and_simulating_at_once_never_sees_half_a_snapshot() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    const ENOUGH: i64 = 2000;
    let clock = Arc::new(SnapshotClock::new(1_000_000_000));
    let state = Arc::new(Snapshot::<Pair>::new());
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let now = move || i64::try_from(start.elapsed().as_nanos()).unwrap() + 1;
    let frames = Arc::new(AtomicI64::new(0));

    let simulation = {
        let (clock, state, stop) = (clock.clone(), state.clone(), stop.clone());
        thread::spawn(move || {
            let mut tick = 0i64;
            while !stop.load(Ordering::Relaxed) {
                tick += 1;
                clock.begin_capture();
                assert!(state.publish(&clock, Pair { a: tick, b: -tick }));
                clock.end_capture(tick, tick as f64, now());

                // A tick's work between publishes, a little, so the renderer is given the lock too
                for _ in 0..100 {
                    std::hint::spin_loop();
                }
            }
        })
    };

    let render = {
        let (clock, state, stop, frames) =
            (clock.clone(), state.clone(), stop.clone(), frames.clone());
        thread::spawn(move || {
            let (mut torn, mut backwards, mut last) = (0u64, 0u64, 0i64);
            let limit = Instant::now() + Duration::from_secs(60);
            while !stop.load(Ordering::Relaxed)
                && frames.load(Ordering::Relaxed) < ENOUGH
                && Instant::now() < limit
            {
                let frame = clock.acquire(PresentationMode::Interpolated, now());
                if let Some(pair) = state.try_get_pair(frame) {
                    frames.fetch_add(1, Ordering::Relaxed);

                    // Spin a little, the simulation keeps on writing meanwhile
                    for _ in 0..200 {
                        std::hint::spin_loop();
                    }

                    let (previous, current) = (pair.previous, pair.current);
                    if current.a != -current.b || previous.a != -previous.b {
                        torn += 1;
                    }
                    if current.a < last || previous.a > current.a {
                        backwards += 1;
                    }
                    if current.a != frame.current_sequence {
                        torn += 1;
                    }
                    last = current.a;

                    // Read again after the spin: still the same, nothing wrote over it
                    if state.try_get(frame) != Some(current) {
                        torn += 1;
                    }
                }
                clock.release();
            }
            stop.store(true, Ordering::Relaxed);
            (torn, backwards)
        })
    };

    let (torn, backwards) = render.join().unwrap();
    simulation.join().unwrap();

    let frames = frames.load(Ordering::Relaxed);
    assert!(frames > 100, "only {frames} frames were drawn");
    assert_eq!(torn, 0);
    assert_eq!(backwards, 0);
}
