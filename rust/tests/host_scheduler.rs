//! Public application host lifecycle. No window, audio device or persistent settings.
use horizon::core::threading::{SimulationContext, WorkScheduler, WorkState};
use horizon::{EngineConfig, GameEngine, Scene, SceneContext};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn application() -> GameEngine {
    GameEngine::new(EngineConfig::default().application())
}
type Trace = Arc<Mutex<Vec<&'static str>>>;
struct Probe(Trace);
impl Scene for Probe {
    fn update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
        assert!(
            ctx.resources
                .get::<Arc<SimulationContext>>()
                .unwrap()
                .is_owner_thread()
        );
        self.0.lock().unwrap().push("update");
    }
}

#[test]
fn idle_posts_coalesce_before_update_and_nested_work_gets_another_turn() {
    let mut engine = application();
    let trace = Trace::default();
    engine.start(Probe(trace.clone()));
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    engine.set_work_waker(Some(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    })));
    assert!(!engine.pumps_pending());
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    let ctx = engine.simulation_context();
    let nested = ctx.clone();
    let first = trace.clone();
    ctx.post(Box::new(move || {
        first.lock().unwrap().push("first");
        nested.post(Box::new(move || first.lock().unwrap().push("nested")));
    }));
    let second = trace.clone();
    ctx.post(Box::new(move || second.lock().unwrap().push("second")));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(engine.pumps_pending());
    engine.tick(0.01);
    assert_eq!(*trace.lock().unwrap(), ["first", "second", "update"]);
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    assert!(engine.pumps_pending());
    engine.tick(0.01);
    assert_eq!(
        *trace.lock().unwrap(),
        ["first", "second", "update", "nested", "update"]
    );
    assert!(!engine.pumps_pending());
}

#[test]
fn suspended_posts_rearm_on_resume_and_drop_invalidates_the_signal() {
    let mut engine = application();
    let ctx = engine.simulation_context();
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let signal: horizon::core::threading::PumpWaker = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    engine.set_work_waker(Some(signal.clone()));
    engine.set_work_waker(None);
    ctx.post(Box::new(|| {}));
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    engine.set_work_waker(Some(signal));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    engine.tick(0.01);
    assert!(!engine.pumps_pending());
    drop(engine);
    ctx.post(Box::new(|| {}));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "effects")]
#[test]
fn tween_completion_posts_to_the_next_engine_tick() {
    use horizon::tween::{Tween, TweenContext};
    use std::{cell::Cell, rc::Rc};
    let mut engine = application();
    let value = Rc::new(Cell::new(0.));
    let output = value.clone();
    let ctx = engine.simulation_context();
    let ran = Arc::new(Mutex::new(None));
    let completed = ran.clone();
    let mut tweens = TweenContext::new();
    tweens.play(
        Tween::to_f32(|| 0., move |v| output.set(v), 1., 0.05).on_complete(move || {
            let completed = completed.clone();
            ctx.post(Box::new(move || {
                *completed.lock().unwrap() = Some(std::thread::current().id())
            }));
        }),
    );
    engine.resources.insert(tweens);
    engine.tick(0.1);
    assert_eq!(value.get(), 1.);
    assert!(ran.lock().unwrap().is_none());
    assert!(engine.pumps_pending());
    engine.tick(0.01);
    assert_eq!(*ran.lock().unwrap(), Some(std::thread::current().id()));
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use horizon::core::threading::WorkPump;
    use std::{sync::mpsc::channel, time::Duration};
    const LIMIT: Duration = Duration::from_secs(10);
    #[test]
    fn posted_work_wakes_the_idle_engine_and_runs_on_the_owner() {
        let mut engine = application();
        let (wake, signal) = channel();
        engine.set_work_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let ctx = engine.simulation_context();
        let (tx, rx) = channel();
        let worker = std::thread::spawn(move || {
            ctx.post(Box::new(move || {
                tx.send(std::thread::current().id()).unwrap()
            }))
        });
        signal.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
        assert!(rx.try_recv().is_err());
        engine.tick(0.01);
        assert_eq!(rx.try_recv().unwrap(), std::thread::current().id());
        engine.tick(0.01);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cancelled_worker_wakes_once_and_pumps_between_posts_and_update() {
        let mut engine = application();
        let trace = Trace::default();
        engine.start(Probe(trace.clone()));
        let scheduler = WorkScheduler::new(1);
        engine.add_work_pump(scheduler.clone());
        engine.add_work_pump(scheduler.clone());
        let (wake, signal) = channel();
        engine.set_work_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let (entered, started) = channel();
        let (release, go) = channel();
        let done = trace.clone();
        let item = scheduler.start(
            "job",
            "Job",
            move |_| {
                entered.send(()).unwrap();
                go.recv_timeout(LIMIT).unwrap();
                Ok(())
            },
            Some(Box::new(move |item| {
                assert_eq!(item.state(), WorkState::Cancelled);
                done.lock().unwrap().push("cancelled");
            })),
            true,
        );
        started.recv_timeout(LIMIT).unwrap();
        item.cancel();
        release.send(()).unwrap();
        signal.recv_timeout(LIMIT).unwrap();
        assert!(trace.lock().unwrap().is_empty());
        let post = trace.clone();
        engine
            .simulation_context()
            .post(Box::new(move || post.lock().unwrap().push("post")));
        assert!(signal.try_recv().is_err());
        engine.tick(0.01);
        assert_eq!(*trace.lock().unwrap(), ["post", "cancelled", "update"]);
        assert!(!engine.pumps_pending());
        let pump: Arc<dyn WorkPump> = scheduler;
        assert!(engine.remove_work_pump(&pump));
        assert!(!engine.remove_work_pump(&pump));
    }

    #[test]
    fn in_flight_signal_from_before_suspend_cannot_rearm_the_resumed_host() {
        let mut engine = application();
        let (entered, started) = channel();
        let (release, go) = channel();
        let go = Mutex::new(go);
        engine.set_work_waker(Some(Arc::new(move || {
            entered.send(()).unwrap();
            go.lock().unwrap().recv_timeout(LIMIT).unwrap();
        })));
        let ctx = engine.simulation_context();
        let worker = std::thread::spawn(move || ctx.post(Box::new(|| {})));
        started.recv_timeout(LIMIT).unwrap();
        engine.set_work_waker(None);
        let (wake, signal) = channel();
        engine.set_work_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        signal.recv_timeout(LIMIT).unwrap();
        engine.tick(0.01);
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(!engine.pumps_pending());
        assert!(signal.try_recv().is_err());
    }

    #[test]
    fn completion_without_a_callback_marks_one_frame_pending() {
        let mut engine = application();
        let scheduler = WorkScheduler::new(1);
        engine.add_work_pump(scheduler.clone());
        let (wake, signal) = channel();
        engine.set_work_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        let item = scheduler.start("job", "Job", |_| Ok(()), None, true);
        signal.recv_timeout(LIMIT).unwrap();
        assert_eq!(item.state(), WorkState::Succeeded);
        assert!(!scheduler.has_pending());
        assert!(engine.pumps_pending());
        engine.tick(0.01);
        assert!(!engine.pumps_pending());
        assert!(signal.try_recv().is_err());
    }

    #[test]
    fn detached_worker_can_finish_without_waking_the_old_host() {
        let mut engine = application();
        let scheduler = WorkScheduler::new(1);
        let pump: Arc<dyn WorkPump> = scheduler.clone();
        let (wake, signal) = channel();
        engine.set_work_waker(Some(Arc::new(move || wake.send(()).unwrap())));
        engine.add_work_pump(pump.clone());
        let (release, go) = channel();
        let seen = Arc::new(AtomicUsize::new(0));
        let done = seen.clone();
        let item = scheduler.start(
            "job",
            "Job",
            move |_| {
                go.recv_timeout(LIMIT).unwrap();
                Ok(())
            },
            Some(Box::new(move |_| {
                done.fetch_add(1, Ordering::SeqCst);
            })),
            true,
        );
        assert!(engine.remove_work_pump(&pump));
        release.send(()).unwrap();
        assert!(item.wait_timeout(LIMIT));
        assert!(!engine.pumps_pending());
        assert!(signal.try_recv().is_err());
        engine.add_work_pump(pump);
        signal.recv_timeout(LIMIT).unwrap();
        engine.tick(0.01);
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}

#[cfg(target_arch = "wasm32")]
#[test]
fn cooperative_work_is_polled_without_a_blocking_wait() {
    let mut engine = application();
    let scheduler = WorkScheduler::new(1);
    engine.add_work_pump(scheduler.clone());
    let item = scheduler.start("job", "Job", |_| Ok(()), None, true);
    assert!(engine.pumps_pending());
    engine.tick(0.01);
    assert_eq!(item.state(), WorkState::Succeeded);
}
