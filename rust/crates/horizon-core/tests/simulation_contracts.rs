//! Behavioral counterparts to Horizon.Tests/Core/{SimulationLoop,WorkScheduler}Tests.cs.
use horizon_core::threading::{SimulationContext, SimulationHost, SimulationLoop};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

const FREQ: i64 = 1_000_000;
fn simulation(logic: f64, physics: f64) -> (SimulationLoop<Recorder>, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(FREQ));
    let clock = now.clone();
    (
        SimulationLoop::new(
            logic,
            physics,
            Recorder::default(),
            Box::new(move || clock.load(Ordering::SeqCst)),
            FREQ,
        ),
        now,
    )
}
fn seconds_to_ticks(seconds: f64, frequency: i64) -> i64 {
    (seconds * frequency as f64) as i64
}

#[derive(Default)]
struct Recorder {
    calls: Vec<&'static str>,
    logic_deltas: Vec<f32>,
    physics_deltas: Vec<f32>,
    stamps: Vec<i64>,
    on_end: Option<Box<dyn FnOnce() + Send>>,
}

impl SimulationHost for Recorder {
    fn begin_tick(&mut self) {}
    fn update_state(&mut self, dt: f32) {
        self.calls.push("logic");
        self.logic_deltas.push(dt);
    }
    fn update_physics(&mut self, dt: f32) {
        self.calls.push("physics");
        self.physics_deltas.push(dt);
    }
    fn end_tick(&mut self, _tick: i64, stamp: i64, _time: f64) {
        self.calls.push("end");
        self.stamps.push(stamp);
        if let Some(f) = self.on_end.take() {
            f();
        }
    }
}

#[test]
fn a_tick_is_logic_then_physics_then_its_end() {
    let (mut sim, _now) = simulation(120.0, 120.0);
    sim.step();
    assert_eq!(sim.host.calls, vec!["logic", "physics", "end"]);
    assert_eq!(sim.tick(), 1);
}

#[test]
fn equal_rates_give_every_tick_one_of_each_with_a_fixed_step() {
    let (mut sim, now) = simulation(120.0, 120.0);
    for _ in 0..120 {
        sim.step();
        now.fetch_add(seconds_to_ticks(1.0 / 120.0, FREQ), Ordering::SeqCst);
    }
    assert_eq!(sim.host.logic_deltas.len(), 120);
    assert_eq!(sim.host.physics_deltas.len(), 120);
    for dt in &sim.host.logic_deltas {
        assert!((*dt - (1.0 / 120.0f32)).abs() < 1e-6);
    }
    for dt in &sim.host.physics_deltas {
        assert!((*dt - (1.0 / 120.0f32)).abs() < 1e-6);
    }
    assert!((sim.time() - 1.0).abs() < 1e-6);
}

#[test]
fn an_application_that_falls_behind_makes_one_long_tick_and_keeps_to_real_time() {
    let (mut sim, now) = simulation(100.0, 100.0);
    sim.stretch_when_behind = true;

    sim.step();
    now.fetch_add(seconds_to_ticks(0.01, FREQ), Ordering::SeqCst);
    sim.step();

    // Three and a half ticks late, one tick of all of it rather than four to catch up.
    now.fetch_add(seconds_to_ticks(0.045, FREQ), Ordering::SeqCst);
    sim.step();

    assert_eq!(sim.host.logic_deltas.len(), 3);
    assert!((sim.host.logic_deltas.last().copied().unwrap() - 0.045f32).abs() < 1e-4);
    assert_eq!(*sim.host.stamps.last().unwrap(), now.load(Ordering::SeqCst));
    assert!((sim.time() - 0.065).abs() < 1e-4);

    // And back to a tick at a time from there.
    now.fetch_add(seconds_to_ticks(0.01, FREQ), Ordering::SeqCst);
    sim.step();
    assert!((sim.host.logic_deltas.last().copied().unwrap() - 0.01f32).abs() < 1e-4);
}

#[test]
fn stretched_idle_tick_runs_a_single_physics_step_instead_of_catching_up() {
    let (mut sim, now) = simulation(120.0, 120.0);
    sim.stretch_when_behind = true;
    sim.step();
    let physics_before = sim.host.physics_deltas.len();

    now.fetch_add(seconds_to_ticks(0.25, FREQ), Ordering::SeqCst);
    sim.step();

    assert_eq!(sim.host.physics_deltas.len() - physics_before, 1);
    assert!((sim.host.logic_deltas.last().copied().unwrap() - 0.25f32).abs() < 1e-3);
}

#[test]
fn a_game_that_falls_behind_still_catches_up_a_tick_at_a_time() {
    let (mut sim, now) = simulation(100.0, 100.0);
    sim.step();
    now.fetch_add(seconds_to_ticks(0.035, FREQ), Ordering::SeqCst);
    sim.step();

    assert_eq!(sim.host.logic_deltas.len(), 4);
    for dt in &sim.host.logic_deltas {
        assert!((*dt - 0.01f32).abs() < 1e-6);
    }
}

#[test]
fn logic_slower_than_the_physics_is_told_how_long_it_has_been() {
    let (mut sim, now) = simulation(60.0, 120.0);
    for _ in 0..120 {
        sim.step();
        now.fetch_add(seconds_to_ticks(1.0 / 120.0, FREQ), Ordering::SeqCst);
    }
    assert_eq!(sim.host.physics_deltas.len(), 120);
    assert_eq!(sim.host.logic_deltas.len(), 60);
    for dt in &sim.host.logic_deltas {
        assert!((*dt - (1.0 / 60.0f32)).abs() < 1e-5);
    }
}

#[test]
fn physics_slower_than_the_logic_steps_at_its_own_rate() {
    let (mut sim, now) = simulation(240.0, 60.0);
    for _ in 0..240 {
        sim.step();
        now.fetch_add(seconds_to_ticks(1.0 / 240.0, FREQ), Ordering::SeqCst);
    }
    assert_eq!(sim.host.logic_deltas.len(), 240);
    assert_eq!(sim.host.physics_deltas.len(), 60);
    for dt in &sim.host.physics_deltas {
        assert!((*dt - (1.0 / 60.0f32)).abs() < 1e-6);
    }
}

#[test]
fn ticks_are_stamped_with_when_they_were_due() {
    let (mut sim, now) = simulation(100.0, 100.0);
    for i in 0..10 {
        sim.step();
        let mut advance = seconds_to_ticks(0.01, FREQ);
        if i % 2 == 0 {
            advance += seconds_to_ticks(0.002, FREQ);
        }
        now.fetch_add(advance, Ordering::SeqCst);
    }
    let expected = seconds_to_ticks(0.01, FREQ);
    for pair in sim.host.stamps.windows(2) {
        let delta = pair[1] - pair[0];
        assert!((delta - expected).abs() <= 2);
    }
}

#[test]
fn resynchronizing_forgets_the_time_that_stood_still() {
    let (mut sim, now) = simulation(100.0, 100.0);
    sim.step();
    now.fetch_add(seconds_to_ticks(0.5, FREQ), Ordering::SeqCst);
    sim.resynchronize();
    let before = sim.host.logic_deltas.len();
    sim.step();
    assert_eq!(sim.host.logic_deltas.len() - before, 1);
    assert_eq!(sim.ticks.dropped_turns(), 0);
}

#[test]
fn idle_deadlines_choose_the_earliest_change_and_expire_after_a_tick() {
    let (mut sim, now) = simulation(120., 120.);
    assert_eq!(sim.idle_wait_seconds(), 0.05);
    sim.set_idle_period(0.25);
    assert_eq!(sim.idle_wait_seconds(), 0.25);
    sim.request_tick_in(0.53);
    assert_eq!(sim.idle_wait_seconds(), 0.25);
    sim.request_tick_in(0.04);
    sim.request_tick_in(0.12);
    now.fetch_add(10_000, Ordering::SeqCst);
    assert!((sim.idle_wait_seconds() - 0.03).abs() < 1e-6);
    now.fetch_add(40_000, Ordering::SeqCst);
    assert_eq!(sim.idle_wait_seconds(), 0.);
    sim.step();
    assert_eq!(sim.idle_wait_seconds(), 0.25);
    for delay in [f64::NAN, -1., f64::INFINITY] {
        sim.request_tick_in(delay);
    }
    assert_eq!(sim.idle_wait_seconds(), 0.25);
    sim.request_tick_in(0.);
    assert_eq!(sim.idle_wait_seconds(), 0.);
}

#[test]
fn early_tick_consumes_future_deadlines_but_preserves_requests_from_its_callbacks() {
    let (mut sim, _now) = simulation(100., 100.);
    sim.request_tick_in(0.01);
    let ctx = sim.context();
    sim.host.on_end = Some(Box::new(move || ctx.request_tick_at(1.03)));
    sim.step();
    assert!((sim.idle_wait_seconds() - 0.03).abs() < 1e-9);
}

#[test]
fn falling_behind_makes_up_for_a_few_ticks_and_lets_the_rest_go() {
    let (mut sim, now) = simulation(100., 100.);
    sim.step();
    now.fetch_add(FREQ, Ordering::SeqCst);
    assert_eq!(sim.step(), 4);
    assert_eq!(sim.ticks.dropped_turns(), 96);
    now.fetch_add(10_000, Ordering::SeqCst);
    assert_eq!(sim.step(), 1);
}

#[test]
fn resynchronizing_inside_of_a_tick_lets_the_catching_up_go() {
    let (mut sim, now) = simulation(100., 100.);
    sim.step();
    now.fetch_add(35_000, Ordering::SeqCst);
    let clock = now.clone();
    let ctx = sim.context();
    sim.host.on_end = Some(Box::new(move || {
        clock.fetch_add(FREQ, Ordering::SeqCst);
        ctx.request_resynchronize();
    }));
    assert_eq!(sim.step(), 1);
    assert_eq!(sim.step(), 1);
    assert_eq!(sim.ticks.dropped_turns(), 0);
    now.fetch_add(10_000, Ordering::SeqCst);
    assert_eq!(sim.step(), 1);
    assert_eq!(sim.host.stamps, [FREQ, 1_010_000, 2_035_000, 2_045_000]);
}

#[test]
fn long_tick_at_one_hz_still_advances_one_period() {
    let (mut sim, now) = simulation(1., 1.);
    sim.stretch_when_behind = true;
    sim.step();
    now.fetch_add(3 * FREQ, Ordering::SeqCst);
    assert_eq!(sim.step(), 1);
    assert_eq!(sim.host.logic_deltas, [1., 1.]);
}

#[test]
fn what_is_posted_while_running_waits_for_the_tick_after() {
    fn again(ctx: Arc<SimulationContext>, runs: Arc<AtomicI64>) {
        let next = ctx.clone();
        ctx.post(Box::new(move || {
            if runs.fetch_add(1, Ordering::SeqCst) == 0 {
                again(next, runs);
            }
        }));
    }
    let (mut sim, now) = simulation(100., 100.);
    let runs = Arc::new(AtomicI64::new(0));
    again(sim.context(), runs.clone());
    sim.step();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    now.fetch_add(10_000, Ordering::SeqCst);
    sim.step();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[cfg(target_arch = "wasm32")]
#[test]
fn cooperative_work_observes_cancellation_before_pump() {
    use horizon_core::threading::{WorkScheduler, WorkState};
    let scheduler = WorkScheduler::new(1);
    let first = scheduler.start("first", "First", |_| Ok(()), None, true);
    let queued = scheduler.start(
        "second",
        "Second",
        |_| panic!("cancelled work ran"),
        None,
        true,
    );
    queued.cancel();
    scheduler.pump();
    assert_eq!(first.state(), WorkState::Succeeded);
    assert_eq!(queued.state(), WorkState::Cancelled);
    assert_eq!(scheduler.active_count(), 0);
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use horizon_core::threading::{
        WorkContext, WorkError, WorkEvent, WorkPump, WorkScheduler, WorkState,
    };
    use std::sync::{Mutex, mpsc::channel};
    use std::thread;
    use std::time::Duration;
    const LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn posting_work_wakes_a_sleeping_application_without_waiting_for_its_idle_period() {
        let (mut sim, _now) = simulation(100., 100.);
        sim.set_idle_period(10.);
        let ctx = sim.context();
        let (wake, signal) = channel();
        let (ready, waiting) = channel();
        let (done, completed) = channel();
        ctx.set_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let owner = thread::spawn(move || {
            sim.step();
            ready.send(()).unwrap();
            signal
                .recv_timeout(Duration::from_secs_f64(sim.idle_wait_seconds()))
                .unwrap();
            sim.step();
        });
        waiting.recv_timeout(LIMIT).unwrap();
        ctx.post(Box::new(move || done.send(thread::current().id()).unwrap()));
        assert_eq!(
            completed.recv_timeout(Duration::from_secs(1)).unwrap(),
            owner.thread().id()
        );
        owner.join().unwrap();
    }

    #[test]
    fn what_is_posted_from_elsewhere_runs_at_the_start_of_the_next_tick_on_the_loop() {
        let (mut sim, now) = simulation(100., 100.);
        let ctx = sim.context();
        let (tx, rx) = channel();
        thread::spawn(move || ctx.post(Box::new(move || tx.send(thread::current().id()).unwrap())))
            .join()
            .unwrap();
        assert!(rx.try_recv().is_err());
        sim.step();
        assert_eq!(rx.try_recv().unwrap(), thread::current().id());
        now.fetch_add(10_000, Ordering::SeqCst);
        sim.step();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn send_waits_for_owner_and_nested_send_runs_inline() {
        let ctx = SimulationContext::new();
        let (wake, signal) = channel();
        ctx.set_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let other = ctx.clone();
        let nested = ctx.clone();
        let (tx, rx) = channel();
        let sender = thread::spawn(move || {
            other.send(move || nested.send(move || tx.send(thread::current().id()).unwrap()))
        });
        signal.recv_timeout(LIMIT).unwrap();
        assert!(!sender.is_finished());
        ctx.run_pending();
        assert_eq!(rx.try_recv().unwrap(), thread::current().id());
        sender.join().unwrap();
    }

    #[test]
    fn added_and_ended_are_said_on_the_thread_that_pumps() {
        let scheduler = WorkScheduler::new(1);
        let (wake, woken) = channel();
        scheduler.set_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let (tx, events) = channel();
        scheduler.set_listener(Some(Arc::new(move |event, item| {
            tx.send((event, item.key().to_owned(), thread::current().id()))
                .unwrap()
        })));
        let item = scheduler.start("look", "Looking", |_| Ok(()), None, true);
        assert!(item.wait_timeout(LIMIT));
        woken.recv_timeout(LIMIT).unwrap();
        assert!(events.try_recv().is_err());
        scheduler.pump();
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [WorkEvent::Added, WorkEvent::Ended].map(|e| (
                e,
                "look".to_owned(),
                thread::current().id()
            ))
        );
    }

    #[test]
    fn no_more_run_at_once_than_it_was_told_and_the_rest_take_their_turn() {
        let scheduler = WorkScheduler::new(2);
        let (entered, ready) = channel();
        let mut items = Vec::new();
        let mut release = Vec::new();
        for i in 0..6 {
            let (resume, go) = channel();
            release.push(resume);
            let entered = entered.clone();
            items.push(scheduler.start(
                format!("work {i}"),
                "Work",
                move |_| {
                    entered.send(i).unwrap();
                    go.recv_timeout(LIMIT).unwrap();
                    Ok(())
                },
                None,
                true,
            ));
        }
        for first in [0, 2, 4] {
            let mut pair = [
                ready.recv_timeout(LIMIT).unwrap(),
                ready.recv_timeout(LIMIT).unwrap(),
            ];
            pair.sort();
            assert_eq!(pair, [first, first + 1]);
            assert_eq!(scheduler.stats().running, 2);
            assert_eq!(scheduler.stats().waiting, 4 - first);
            assert!(ready.try_recv().is_err());
            for i in pair {
                release[i].send(()).unwrap();
            }
        }
        for item in items {
            assert!(item.wait_timeout(LIMIT));
            assert_eq!(item.state(), WorkState::Succeeded);
        }
        scheduler.pump();
        assert_eq!(scheduler.items()[0].key(), "work 5");
    }

    #[test]
    fn work_says_how_far_it_got_and_what_it_wrote() {
        let scheduler = WorkScheduler::new(1);
        let (half, ready) = channel();
        let (resume, go) = channel();
        let item = scheduler.start(
            "download",
            "Downloading",
            move |ctx| {
                ctx.say("connecting");
                ctx.report(0.5, Some("half of it"));
                ctx.write("got 50 of 100", true);
                half.send(()).unwrap();
                go.recv_timeout(LIMIT).unwrap();
                Ok(())
            },
            None,
            true,
        );
        ready.recv_timeout(LIMIT).unwrap();
        assert_eq!(item.state(), WorkState::Running);
        assert_eq!(item.progress(), Some(0.5));
        assert_eq!(item.message(), "got 50 of 100");
        assert_eq!(item.output(), ["got 50 of 100"]);
        let seen = item.version();
        resume.send(()).unwrap();
        assert!(item.wait_timeout(LIMIT));
        assert_eq!(item.progress(), Some(1.));
        assert!(item.version() > seen);
        assert!(item.started().is_some() && item.ended().is_some());
    }
    #[test]
    fn more_workers_take_what_waits_and_fewer_leave_it() {
        let scheduler = WorkScheduler::new(1);
        let (began, begins) = std::sync::mpsc::channel();
        let mut start = |number: usize| {
            let (go, goes) = std::sync::mpsc::channel::<()>();
            let began = began.clone();
            let work = move |_: WorkContext| {
                began.send(number).unwrap();
                goes.recv_timeout(LIMIT).unwrap();
                Ok(())
            };
            scheduler.start(format!("work {number}"), "Work", work, None, false);
            go
        };
        let go: Vec<_> = (0..5).map(&mut start).collect();
        assert_eq!(begins.recv_timeout(LIMIT).unwrap(), 0);
        assert_eq!((scheduler.stats().running, scheduler.stats().waiting), (1, 4));

        scheduler.set_most_at_once(3);
        let mut two = [begins.recv_timeout(LIMIT).unwrap(), begins.recv_timeout(LIMIT).unwrap()];
        two.sort_unstable();
        assert_eq!(two, [1, 2]);
        assert_eq!((scheduler.stats().running, scheduler.stats().waiting), (3, 2));

        // None of the three takes the next one until only one of them is left.
        scheduler.set_most_at_once(0);
        assert_eq!(scheduler.most_at_once(), 1);
        for number in 0..2 {
            let item = scheduler.find(&format!("work {number}")).unwrap();
            go[number].send(()).unwrap();
            assert!(item.wait_timeout(LIMIT));
        }
        assert_eq!((scheduler.stats().running, scheduler.stats().waiting), (1, 2));
        go[2].send(()).unwrap();
        assert_eq!(begins.recv_timeout(LIMIT).unwrap(), 3);
        go[3].send(()).unwrap();
        assert_eq!(begins.recv_timeout(LIMIT).unwrap(), 4);
        go[4].send(()).unwrap();
    }

    #[test]
    fn work_that_waits_for_other_work_lets_it_run() {
        let scheduler = WorkScheduler::new(1);
        let (own, (said, hears)) = (Arc::downgrade(&scheduler), std::sync::mpsc::channel::<u32>());
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let first = move |_: WorkContext| {
            gate.recv_timeout(LIMIT).unwrap();
            // The only worker waits for what waits for a worker.
            let heard = own.upgrade().unwrap().step_aside(|| hears.recv_timeout(LIMIT));
            assert_eq!(heard, Ok(7));
            Ok(())
        };
        let first = scheduler.start("first", "First", first, None, false);
        let second = move |_: WorkContext| {
            said.send(7).unwrap();
            Ok(())
        };
        let second = scheduler.start("second", "Second", second, None, false);
        open.send(()).unwrap();
        assert!(first.wait_timeout(LIMIT) && second.wait_timeout(LIMIT));
        assert_eq!((first.state(), second.state()), (WorkState::Succeeded, WorkState::Succeeded));
        assert_eq!((scheduler.stats().running, scheduler.stats().waiting), (0, 0));
    }

    #[test]
    fn a_key_that_is_going_is_not_started_again_and_callbacks_pump() {
        // C#: A_key_that_is_going_is_not_started_again_and_whoever_asked_hears_when_it_ends
        let scheduler = WorkScheduler::new(2);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let ran = Arc::new(AtomicI64::new(0));
        let ran1 = ran.clone();
        let told = Arc::new(AtomicI64::new(0));
        let told1 = told.clone();
        let told2 = told.clone();

        let first = scheduler.start(
            "update:csharp",
            "Updating",
            move |_ctx: WorkContext| {
                ran1.fetch_add(1, Ordering::SeqCst);
                rx.recv_timeout(LIMIT).unwrap();
                Ok(())
            },
            Some(Box::new(move |_item| {
                told1.fetch_add(1, Ordering::SeqCst);
            })),
            true,
        );
        let second = scheduler.start(
            "update:csharp",
            "Updating again",
            |_ctx: WorkContext| Ok(()),
            Some(Box::new(move |_item| {
                told2.fetch_add(1, Ordering::SeqCst);
            })),
            true,
        );

        assert!(Arc::ptr_eq(&first, &second));
        assert!(scheduler.is_active("update:csharp"));
        assert_eq!(scheduler.active_count(), 1);

        tx.send(()).unwrap();
        assert!(first.wait_timeout(LIMIT));
        assert_eq!(first.state(), WorkState::Succeeded);
        assert_eq!(ran.load(Ordering::SeqCst), 1);

        // Nothing is told until pump.
        assert_eq!(told.load(Ordering::SeqCst), 0);
        scheduler.pump();
        assert_eq!(told.load(Ordering::SeqCst), 2);
        assert!(!scheduler.is_active("update:csharp"));

        // Over, the key can go again.
        let third = scheduler.start("update:csharp", "Updating", |_ctx| Ok(()), None, true);
        assert!(!Arc::ptr_eq(&first, &third));
        assert!(third.wait_timeout(LIMIT));
    }

    #[test]
    fn work_that_returns_message_fails_with_why() {
        // C#: Work_that_throws_failed_with_why_and_a_result_is_default
        let scheduler = WorkScheduler::new(1);
        let got = Arc::new(Mutex::new(None));
        let got2 = got.clone();
        let item = scheduler.start(
            "broken",
            "Breaking",
            |_ctx: WorkContext| Err(WorkError::Message("no network".into())),
            Some(Box::new(move |_item| {
                *got2.lock().unwrap() = Some(_item.state());
            })),
            true,
        );
        assert!(item.wait_timeout(LIMIT));
        scheduler.pump();
        assert_eq!(item.state(), WorkState::Failed);
        assert_eq!(item.error().as_deref(), Some("no network"));
        assert_eq!(*got.lock().unwrap(), Some(WorkState::Failed));
    }

    #[test]
    fn stopped_work_is_cancelled_and_waiting_turn_is_cancelled() {
        // C#: Stopped_work_is_cancelled_and_so_is_work_stopped_while_it_waited_its_turn
        let scheduler = WorkScheduler::new(1);
        let (release, b) = channel();

        let (entered, started) = std::sync::mpsc::channel::<()>();
        let going = scheduler.start(
            "long",
            "Long",
            move |ctx: WorkContext| {
                entered.send(()).unwrap();
                b.recv_timeout(LIMIT).unwrap();
                ctx.throw_if_cancelled().map_err(WorkError::from)?;
                Ok(())
            },
            None,
            true,
        );
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let queued_ran = Arc::new(AtomicI64::new(0));
        let qr = queued_ran.clone();
        let queued = scheduler.start(
            "next",
            "Next",
            move |_ctx: WorkContext| {
                qr.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            None,
            true,
        );
        assert_eq!(queued.state(), WorkState::Waiting);

        queued.cancel();
        going.cancel();
        release.send(()).unwrap();
        assert!(going.wait_timeout(LIMIT));
        assert!(queued.wait_timeout(LIMIT));
        assert_eq!(going.state(), WorkState::Cancelled);
        assert_eq!(queued.state(), WorkState::Cancelled);
        assert_eq!(queued_ran.load(Ordering::SeqCst), 0);
        assert_eq!(scheduler.active_count(), 0);
    }

    #[test]
    fn work_that_cant_be_stopped_is_not() {
        // C#: Work_that_cant_be_stopped_isnt
        let scheduler = WorkScheduler::new(1);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let item = scheduler.start(
            "settings",
            "Saving",
            move |_ctx: WorkContext| {
                rx.recv_timeout(LIMIT).unwrap();
                Ok(())
            },
            None,
            false,
        );
        item.cancel();
        tx.send(()).unwrap();
        assert!(item.wait_timeout(LIMIT));
        assert_eq!(item.state(), WorkState::Succeeded);
    }
}
