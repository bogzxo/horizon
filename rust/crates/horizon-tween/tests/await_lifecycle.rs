//! Lifecycle, cooperative completion (`await_complete_or_kill`), cancellation, multiple-waiter,
//! loop, reduced-motion, and disposal tests for `horizon-tween`.

use horizon_tween::{LoopMode, MotionPolicy, Tween, TweenContext, TweenDoneFuture, TweenHandle};
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll, Wake, Waker};

// Guards global MotionPolicy::reduced_motion() inside this test binary so parallel tests stay
// deterministic without affecting other crates/processes.
static MOTION_LOCK: RwLock<()> = RwLock::new(());

#[derive(Default)]
struct CountingWake {
    count: AtomicUsize,
}

impl CountingWake {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    fn waker(self: &Arc<Self>) -> Waker {
        Waker::from(Arc::clone(self))
    }
}

impl Wake for CountingWake {
    fn wake(self: Arc<Self>) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }
}

fn poll_once(fut: &mut TweenDoneFuture, waker: &Waker) -> Poll<()> {
    let mut cx = Context::from_waker(waker);
    Pin::new(fut).poll(&mut cx)
}

#[test]
fn finished_and_invalid_handles_resolve_immediately() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut ctx = TweenContext::new();
    let mut other = TweenContext::new();
    let foreign = other.play(Tween::wait(1.0));
    let w = CountingWake::new();
    let waker = w.waker();

    for handle in [TweenHandle::NONE, foreign] {
        let mut fut = ctx.await_complete_or_kill(handle);
        assert!(fut.is_finished());
        assert_eq!(poll_once(&mut fut, &waker), Poll::Ready(()));
        assert_eq!(w.count(), 0);
    }

    let h = ctx.play(Tween::wait(0.1));
    ctx.complete_handle(h);
    let mut late = ctx.await_complete_or_kill(h);
    assert!(late.is_finished());
    assert_eq!(poll_once(&mut late, &waker), Poll::Ready(()));
    assert_eq!(w.count(), 0);

    let k = ctx.play(Tween::wait(0.5));
    ctx.kill_handle(k);
    let mut late_kill = ctx.await_complete_or_kill(k);
    assert!(late_kill.is_finished());
    assert_eq!(poll_once(&mut late_kill, &waker), Poll::Ready(()));
    assert_eq!(w.count(), 0);
}

#[test]
fn single_waiter_wakes_only_on_complete_with_callback_before_wake() {
    let _g = MOTION_LOCK.read().unwrap();
    let value = Rc::new(Cell::new(0.0_f32));
    let r = value.clone();
    let w_val = value.clone();

    let cb_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wake_saw_cb = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wake_count = Arc::new(AtomicUsize::new(0));
    struct FlagWake {
        cb_done: Arc<std::sync::atomic::AtomicBool>,
        wake_saw_cb: Arc<std::sync::atomic::AtomicBool>,
        wake_count: Arc<AtomicUsize>,
    }
    impl Wake for FlagWake {
        fn wake(self: Arc<Self>) {
            self.wake_saw_cb
                .store(self.cb_done.load(Ordering::SeqCst), Ordering::SeqCst);
            self.wake_count.fetch_add(1, Ordering::SeqCst);
        }
    }

    let cb_flag = Arc::clone(&cb_done);
    let mut ctx = TweenContext::new();
    let h = ctx.play(
        Tween::to_f32(move || r.get(), move |v| w_val.set(v), 1.0, 0.05).on_complete(move || {
            cb_flag.store(true, Ordering::SeqCst);
        }),
    );

    let fw = Arc::new(FlagWake {
        cb_done: Arc::clone(&cb_done),
        wake_saw_cb: Arc::clone(&wake_saw_cb),
        wake_count: Arc::clone(&wake_count),
    });
    let waker = Waker::from(Arc::clone(&fw));
    let mut fut = ctx.await_complete_or_kill(h);

    assert_eq!(poll_once(&mut fut, &waker), Poll::Pending);
    assert_eq!(wake_count.load(Ordering::SeqCst), 0);

    // Mid-flight tick must not wake the waiter.
    ctx.tick(0.02);
    assert!(value.get() > 0.0 && value.get() < 1.0);
    assert_eq!(wake_count.load(Ordering::SeqCst), 0);
    assert_eq!(poll_once(&mut fut, &waker), Poll::Pending);

    // Final tick finishes tween, invokes on_complete, then wakes exactly once.
    ctx.tick(0.1);
    assert_eq!(value.get(), 1.0);
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
    assert!(wake_saw_cb.load(Ordering::SeqCst));
    assert!(fut.is_finished());
    assert_eq!(poll_once(&mut fut, &waker), Poll::Ready(()));

    // Additional idle ticks produce zero extra wakes.
    ctx.tick(1.0);
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
}

#[test]
fn multiple_waiters_share_completion_and_cancel_independently() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut ctx = TweenContext::new();
    let h = ctx.play(Tween::wait(0.2));

    let w1 = CountingWake::new();
    let w2 = CountingWake::new();
    let w3 = CountingWake::new();

    let mut f1 = ctx.await_complete_or_kill(h);
    let mut f2 = ctx.await_complete_or_kill(h);
    let mut f3 = ctx.await_complete_or_kill(h);

    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Pending);
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Pending);
    assert_eq!(poll_once(&mut f3, &w3.waker()), Poll::Pending);

    // Re-poll with same waker produces no duplicate wake on completion.
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Pending);

    // Cancel middle waiter before completion.
    drop(f2);

    ctx.tick(0.25);
    assert_eq!(w1.count(), 1);
    assert_eq!(w2.count(), 0);
    assert_eq!(w3.count(), 1);
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Ready(()));
    assert_eq!(poll_once(&mut f3, &w3.waker()), Poll::Ready(()));
}

#[test]
fn kill_channel_replace_and_reentrant_kill_wake_once() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut ctx = TweenContext::new();
    let cmds = ctx.commands();
    let kill_count = Rc::new(Cell::new(0usize));

    let kc1 = kill_count.clone();
    let c1 = cmds.clone();
    let first = Tween::wait(1.0).on_kill(move || {
        kc1.set(kc1.get() + 1);
        c1.kill_channel("channel-a");
    });
    let kc2 = kill_count.clone();
    let second = Tween::wait(1.0).on_kill(move || kc2.set(kc2.get() + 1));

    let h1 = ctx.play_on_channel("channel-a", first);
    let h2 = ctx.play_on_channel("channel-b", second);
    let w1 = CountingWake::new();
    let w2 = CountingWake::new();
    let mut f1 = ctx.await_complete_or_kill(h1);
    let mut f2 = ctx.await_complete_or_kill(h2);
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Pending);
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Pending);

    ctx.kill_channel(&"channel-a".into());
    ctx.kill_channel(&"channel-a".into());
    assert_eq!(w1.count(), 1);
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Ready(()));

    // Replacing channel-b kills the existing tween and wakes its waiter.
    let h3 = ctx.replace_channel("channel-b", Tween::wait(1.0));
    assert_eq!(w2.count(), 1);
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Ready(()));
    assert_eq!(kill_count.get(), 2);

    let w3 = CountingWake::new();
    let mut f3 = ctx.await_complete_or_kill(h3);
    assert_eq!(poll_once(&mut f3, &w3.waker()), Poll::Pending);
    ctx.kill_all();
    assert_eq!(w3.count(), 1);
    assert_eq!(poll_once(&mut f3, &w3.waker()), Poll::Ready(()));
}

#[test]
fn commands_play_can_be_awaited_before_flush_and_kill_command_wakes() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut ctx = TweenContext::new();
    let cmds = ctx.commands();
    let h = cmds.play(Tween::wait(0.5));

    let w = CountingWake::new();
    let mut fut = ctx.await_complete_or_kill(h);
    assert_eq!(poll_once(&mut fut, &w.waker()), Poll::Pending);

    ctx.flush_commands();
    assert!(ctx.is_playing(h));
    assert_eq!(w.count(), 0);

    cmds.kill(h);
    ctx.flush_commands();
    assert_eq!(w.count(), 1);
    assert_eq!(poll_once(&mut fut, &w.waker()), Poll::Ready(()));
}

#[test]
fn context_drop_and_tween_drop_wake_waiters_without_on_kill() {
    let _g = MOTION_LOCK.read().unwrap();
    let kill_called = Rc::new(Cell::new(false));
    let k1 = kill_called.clone();
    let w1 = CountingWake::new();
    let mut f1 = {
        let mut ctx = TweenContext::new();
        let h = ctx.play(Tween::wait(2.0).on_kill(move || k1.set(true)));
        let mut fut = ctx.await_complete_or_kill(h);
        assert_eq!(poll_once(&mut fut, &w1.waker()), Poll::Pending);
        fut
    };
    assert_eq!(w1.count(), 1);
    assert!(!kill_called.get());
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Ready(()));

    let k2 = kill_called.clone();
    let w2 = CountingWake::new();
    let mut f2 = {
        let mut tween = Tween::wait(2.0).on_kill(move || k2.set(true));
        tween.play();
        let mut fut = tween.await_complete_or_kill();
        assert_eq!(poll_once(&mut fut, &w2.waker()), Poll::Pending);
        fut
    };
    assert_eq!(w2.count(), 1);
    assert!(!kill_called.get());
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Ready(()));
}

#[test]
fn zero_duration_delay_and_loops_wake_only_after_final_run() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut ctx = TweenContext::new();

    // Zero-duration tween completes and wakes on tick(0.0).
    let z = ctx.play(Tween::wait(0.0));
    let wz = CountingWake::new();
    let mut fz = ctx.await_complete_or_kill(z);
    assert_eq!(poll_once(&mut fz, &wz.waker()), Poll::Pending);
    ctx.tick(0.0);
    assert_eq!(wz.count(), 1);
    assert_eq!(poll_once(&mut fz, &wz.waker()), Poll::Ready(()));

    // Delayed tween stays pending during delay and wakes after duration elapses.
    let d = ctx.play(Tween::wait(0.1).set_delay(0.2));
    let wd = CountingWake::new();
    let mut fd = ctx.await_complete_or_kill(d);
    assert_eq!(poll_once(&mut fd, &wd.waker()), Poll::Pending);
    ctx.tick(0.15);
    assert_eq!(wd.count(), 0);
    ctx.tick(0.1);
    assert_eq!(wd.count(), 0);
    ctx.tick(0.1);
    assert_eq!(wd.count(), 1);
    assert_eq!(poll_once(&mut fd, &wd.waker()), Poll::Ready(()));

    // Finite looping PingPong wakes only on final loop completion.
    let lp = ctx.play(Tween::wait(0.1).set_loops(3, LoopMode::PingPong));
    let wl = CountingWake::new();
    let mut fl = ctx.await_complete_or_kill(lp);
    assert_eq!(poll_once(&mut fl, &wl.waker()), Poll::Pending);
    ctx.tick(0.1);
    assert_eq!(wl.count(), 0);
    ctx.tick(0.1);
    assert_eq!(wl.count(), 0);
    ctx.tick(0.11);
    assert_eq!(wl.count(), 1);
    assert_eq!(poll_once(&mut fl, &wl.waker()), Poll::Ready(()));

    // Infinite loop stays pending until killed.
    let inf = ctx.play(Tween::wait(0.05).set_loops(-1, LoopMode::Restart));
    let wi = CountingWake::new();
    let mut fi = ctx.await_complete_or_kill(inf);
    assert_eq!(poll_once(&mut fi, &wi.waker()), Poll::Pending);
    ctx.tick(0.5);
    assert_eq!(wi.count(), 0);
    ctx.kill_handle(inf);
    assert_eq!(wi.count(), 1);
    assert_eq!(poll_once(&mut fi, &wi.waker()), Poll::Ready(()));
}

#[test]
fn standalone_reset_and_restart_after_finish_gets_fresh_wait() {
    let _g = MOTION_LOCK.read().unwrap();
    let mut tween = Tween::wait(0.1);
    tween.play();

    // Reset while still unfinished preserves pending waiter until final completion.
    let w1 = CountingWake::new();
    let mut f1 = tween.await_complete_or_kill();
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Pending);
    tween.tick(0.05);
    tween.reset();
    assert_eq!(w1.count(), 0);
    tween.play();
    tween.tick(0.05);
    assert_eq!(w1.count(), 0);
    tween.tick(0.06);
    assert_eq!(w1.count(), 1);
    assert_eq!(poll_once(&mut f1, &w1.waker()), Poll::Ready(()));

    // After finishing, restarting creates a fresh awaitable run.
    tween.reset();
    tween.play();
    let w2 = CountingWake::new();
    let mut f2 = tween.await_complete_or_kill();
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Pending);
    tween.tick(0.11);
    assert_eq!(w2.count(), 1);
    assert_eq!(poll_once(&mut f2, &w2.waker()), Poll::Ready(()));
}

#[test]
fn reduced_motion_completes_finite_tween_and_wakes_waiter() {
    let _g = MOTION_LOCK.write().unwrap();
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            MotionPolicy::set_reduced_motion(false);
        }
    }
    MotionPolicy::set_reduced_motion(true);
    let _reset = ResetGuard;

    let value = Rc::new(Cell::new(0.0_f32));
    let r = value.clone();
    let wv = value.clone();
    let mut ctx = TweenContext::new();
    let h = ctx.play(Tween::to_f32(move || r.get(), move |v| wv.set(v), 5.0, 2.0));
    let w = CountingWake::new();
    let mut fut = ctx.await_complete_or_kill(h);
    assert_eq!(poll_once(&mut fut, &w.waker()), Poll::Pending);

    ctx.tick(0.001);
    assert_eq!(value.get(), 5.0);
    assert_eq!(w.count(), 1);
    assert_eq!(poll_once(&mut fut, &w.waker()), Poll::Ready(()));
}
