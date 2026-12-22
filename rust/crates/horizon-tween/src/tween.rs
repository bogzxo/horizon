//! Tweens and the context that plays them.
//!
//! # Integrating with an engine
//!
//! * Own one [`TweenContext`] per owner of animations (a window, a UI component tree, a scene).
//!   Call [`TweenContext::tick`] once per update with the frame time. Steady-state ticking does
//!   not allocate: the tick walks the running tweens in place, and the scratch buffers for
//!   commands and events are reused. Creating a tween allocates (its closures are boxed).
//! * Callbacks (`on_start`, `on_complete`, `on_kill`, `on_loop`, [`Tween::call`]) are plain
//!   `FnMut` closures and cannot borrow the context that is running them. To play, kill or
//!   replace tweens from one, clone a [`TweenCommands`] (from [`TweenContext::commands`]) into
//!   it. Commands are applied between tweens within the same tick, so a kill takes effect before
//!   the next tween moves, and a tween played from a callback starts moving on the next tick
//!   (the C# snapshot semantics).
//! * For code that prefers to react rather than be called back, turn on
//!   [`TweenContext::record_events`] and drain [`TweenContext::take_events`] after the tick into
//!   a reused `Vec`.
//! * Long frame times are not clamped: a tween jumps to where it belongs. A tween that would loop
//!   more than [`MAX_LOOPS_PER_TICK`] times in one tick drops the surplus whole cycles (it keeps
//!   its phase and its loop count) instead of spinning for as many iterations as there are
//!   cycles.
use crate::easing::{Easing, ease};
use crate::motion_lease::{MotionLease, MotionPolicy};
use glam::{Vec2, Vec3, Vec4};
use std::cell::{Cell, RefCell};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// The most whole loops one [`Tween::tick`] plays one by one. Past that the remaining whole
/// cycles of that tick are dropped (counted in the loop count, `on_loop` not called for them).
pub const MAX_LOOPS_PER_TICK: u32 = 256;

/// The most batches of commands one flush applies, so callbacks that keep enqueueing work
/// cannot hold a tick for ever. Whatever is left runs on the next flush.
const MAX_FLUSH_PASSES: usize = 64;

/// The most events kept for [`TweenContext::take_events`] before newer ones are dropped.
const MAX_EVENTS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LoopMode {
    #[default]
    Restart,
    PingPong,
}

/// Value-type channel identifier for [`TweenContext`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct TweenChannel {
    key: i64,
    tag: Option<String>,
}

impl TweenChannel {
    pub fn none() -> Self {
        Self { key: 0, tag: None }
    }

    pub fn from_key(key: i64) -> Self {
        Self { key, tag: None }
    }

    pub fn from_tag(tag: impl Into<String>) -> Self {
        Self {
            key: 0,
            tag: Some(tag.into()),
        }
    }

    pub fn is_none(&self) -> bool {
        self.key == 0 && self.tag.is_none()
    }

    pub fn key(&self) -> i64 {
        self.key
    }

    pub fn tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }
}

impl From<i64> for TweenChannel {
    fn from(value: i64) -> Self {
        Self::from_key(value)
    }
}

impl From<i32> for TweenChannel {
    fn from(value: i32) -> Self {
        Self::from_key(value as i64)
    }
}

impl From<&str> for TweenChannel {
    fn from(value: &str) -> Self {
        Self::from_tag(value)
    }
}

impl From<String> for TweenChannel {
    fn from(value: String) -> Self {
        Self::from_tag(value)
    }
}

/// Identifies a tween played by a [`TweenContext`]. Ids are never reused, so a stale handle is
/// harmless: it just reports a finished tween.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TweenHandle(u64);

impl TweenHandle {
    /// The handle of nothing.
    pub const NONE: Self = Self(0);

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TweenEventKind {
    /// The tween started, after its delay.
    Started,
    /// The tween got to its end.
    Completed,
    /// The tween was killed before its end.
    Killed,
    /// The tween started over, with how many runs are behind it.
    Looped(i32),
}

/// Something that happened to a tween, see [`TweenContext::record_events`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TweenEvent {
    pub handle: TweenHandle,
    pub kind: TweenEventKind,
}

enum Command {
    Play {
        handle: TweenHandle,
        channel: TweenChannel,
        tween: Tween,
    },
    Kill(TweenHandle),
    KillChannel(TweenChannel),
    KillAll,
    CompleteAll,
    Pause(TweenHandle),
    Resume(TweenHandle),
}

struct Shared {
    commands: RefCell<Vec<Command>>,
    events: RefCell<Vec<TweenEvent>>,
    events_dropped: Cell<u64>,
}

impl Shared {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            commands: RefCell::new(Vec::new()),
            events: RefCell::new(Vec::new()),
            events_dropped: Cell::new(0),
        })
    }

    fn alloc(&self) -> TweenHandle {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        TweenHandle(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn push_event(&self, event: TweenEvent) {
        let mut events = self.events.borrow_mut();
        if events.len() >= MAX_EVENTS {
            self.events_dropped.set(self.events_dropped.get() + 1);
        } else {
            events.push(event);
        }
    }
}

struct EventSink {
    handle: TweenHandle,
    shared: Rc<Shared>,
}

/// Shared cooperative completion source created lazily on first `await_complete_or_kill`.
/// Never holds a backreference to `Tween` or `TweenContext`.
struct CompletionState {
    done: Cell<bool>,
    next_id: Cell<u64>,
    wakers: RefCell<Vec<(u64, Waker)>>,
}

impl CompletionState {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            done: Cell::new(false),
            next_id: Cell::new(1),
            wakers: RefCell::new(Vec::new()),
        })
    }

    fn register(&self, waiter_id: &mut Option<u64>, waker: &Waker) {
        let mut wakers = self.wakers.borrow_mut();
        if let Some(id) = *waiter_id {
            if let Some((_, existing)) = wakers.iter_mut().find(|(entry_id, _)| *entry_id == id) {
                if !existing.will_wake(waker) {
                    existing.clone_from(waker);
                }
                return;
            }
        }
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1).max(1));
        *waiter_id = Some(id);
        wakers.push((id, waker.clone()));
    }

    fn unregister(&self, waiter_id: u64) {
        let mut wakers = self.wakers.borrow_mut();
        if let Some(pos) = wakers.iter().position(|(id, _)| *id == waiter_id) {
            wakers.swap_remove(pos);
        }
    }

    fn complete(&self) {
        if self.done.replace(true) {
            return;
        }
        // Drain before waking so a re-entrant waker never collides with the RefCell borrow.
        let waiters = std::mem::take(&mut *self.wakers.borrow_mut());
        for (_, waker) in waiters {
            waker.wake();
        }
    }
}

/// Future returned by [`Tween::await_complete_or_kill`] and [`TweenContext::await_complete_or_kill`].
///
/// Mirrors C# `Tween.AwaitCompleteOrKill()`: returns `Ready(())` immediately (with no allocation)
/// when the tween is already finished, killed, missing, or stale; otherwise waits on one shared
/// completion source until completion, kill, or disposal (`Drop`). Dropping this future cancels
/// only this waiter and removes its waker immediately.
pub struct TweenDoneFuture {
    state: Option<Rc<CompletionState>>,
    waiter_id: Option<u64>,
}

impl fmt::Debug for TweenDoneFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TweenDoneFuture")
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl TweenDoneFuture {
    fn ready() -> Self {
        Self {
            state: None,
            waiter_id: None,
        }
    }

    fn pending(state: Rc<CompletionState>) -> Self {
        Self {
            state: Some(state),
            waiter_id: None,
        }
    }

    /// Whether the awaited tween has already completed, been killed, or been dropped.
    pub fn is_finished(&self) -> bool {
        self.state.as_ref().is_none_or(|state| state.done.get())
    }
}

impl Future for TweenDoneFuture {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(state) = self.state.as_ref().map(Rc::clone) else {
            return Poll::Ready(());
        };
        if state.done.get() {
            self.waiter_id = None;
            self.state = None;
            return Poll::Ready(());
        }
        state.register(&mut self.waiter_id, cx.waker());
        Poll::Pending
    }
}

impl Drop for TweenDoneFuture {
    fn drop(&mut self) {
        if let (Some(state), Some(id)) = (&self.state, self.waiter_id.take())
            && !state.done.get()
        {
            state.unregister(id);
        }
    }
}

/// Lets callbacks (which cannot borrow the [`TweenContext`] running them) queue work for it.
/// Clone it into the closure. Commands are applied by the context between tweens during a
/// tick, or at its next tick / [`TweenContext::flush_commands`] when queued from elsewhere.
#[derive(Clone)]
pub struct TweenCommands {
    shared: Rc<Shared>,
}

impl fmt::Debug for TweenCommands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TweenCommands")
            .field("queued", &self.shared.commands.borrow().len())
            .finish()
    }
}

impl TweenCommands {
    fn push(&self, command: Command) {
        self.shared.commands.borrow_mut().push(command);
    }

    /// Queues a tween to play. The handle is valid at once.
    pub fn play(&self, tween: Tween) -> TweenHandle {
        self.play_on_channel(TweenChannel::none(), tween)
    }

    /// Queues a tween to play on a channel, replacing whatever runs on it by then.
    pub fn play_on_channel(&self, channel: impl Into<TweenChannel>, tween: Tween) -> TweenHandle {
        let handle = self.shared.alloc();
        self.push(Command::Play {
            handle,
            channel: channel.into(),
            tween,
        });
        handle
    }

    pub fn kill(&self, handle: TweenHandle) {
        self.push(Command::Kill(handle));
    }

    pub fn kill_channel(&self, channel: impl Into<TweenChannel>) {
        self.push(Command::KillChannel(channel.into()));
    }

    pub fn kill_all(&self) {
        self.push(Command::KillAll);
    }

    pub fn complete_all(&self) {
        self.push(Command::CompleteAll);
    }

    pub fn pause(&self, handle: TweenHandle) {
        self.push(Command::Pause(handle));
    }

    pub fn resume(&self, handle: TweenHandle) {
        self.push(Command::Resume(handle));
    }
}

trait TweenImpl {
    fn duration(&self) -> f32;
    fn begin(&mut self) -> bool; // false if killed
    fn seek(&mut self, time: f32) -> bool; // false if killed
    fn restart(&mut self) {}
    fn retarget_step(&mut self, _path: &[usize], _to: &dyn std::any::Any, _time: f32) -> bool {
        false
    }
    fn set_easing(&mut self, easing: Easing);
    fn retarget(&mut self, _to: &dyn std::any::Any, _seconds: f32) -> bool {
        false
    }
}

struct ValueTween<T, G, S, L, V>
where
    T: Copy,
    G: FnMut() -> T,
    S: FnMut(T),
    L: Fn(T, T, f32) -> T + Copy,
    V: Fn() -> bool,
{
    getter: G,
    setter: S,
    from: Option<T>,
    segment_start: f32,
    previous: Vec<(f32, T, T)>,
    to: T,
    duration: f32,
    easing: Easing,
    lerp: L,
    validation: Option<V>,
}

impl<T, G, S, L, V> TweenImpl for ValueTween<T, G, S, L, V>
where
    T: Copy + 'static,
    G: FnMut() -> T,
    S: FnMut(T),
    L: Fn(T, T, f32) -> T + Copy,
    V: Fn() -> bool,
{
    fn duration(&self) -> f32 {
        self.duration
    }

    fn begin(&mut self) -> bool {
        if let Some(v) = &self.validation
            && !v()
        {
            return false;
        }
        self.previous.clear();
        self.segment_start = 0.;
        self.from = Some((self.getter)());
        true
    }
    fn retarget(&mut self, to: &dyn std::any::Any, seconds: f32) -> bool {
        let Some(&to) = to.downcast_ref::<T>() else {
            return false;
        };
        if !seconds.is_finite() || seconds < 0. || !self.begin() {
            return false;
        }
        self.to = to;
        self.duration = seconds;
        true
    }

    fn retarget_step(&mut self, path: &[usize], to: &dyn std::any::Any, time: f32) -> bool {
        let Some(&target) = to.downcast_ref::<T>() else {
            return false;
        };
        if !path.is_empty()
            || time >= self.duration
            || self.validation.as_ref().is_some_and(|valid| !valid())
        {
            return false;
        }
        let Some(from) = self.from else {
            return false;
        };
        // Preserve the earlier curve for ping-pong playback. A new branch replaces
        // any segments that were ahead of the playhead after a reversal.
        self.previous.retain(|(start, _, _)| *start < time);
        if time > self.segment_start {
            self.previous.push((self.segment_start, from, self.to));
        }
        self.from = Some((self.getter)());
        self.to = target;
        self.segment_start = time;
        true
    }
    fn seek(&mut self, time: f32) -> bool {
        if let Some(v) = &self.validation
            && !v()
        {
            return false;
        }
        let from = match self.from {
            Some(v) => v,
            None => {
                let v = (self.getter)();
                self.from = Some(v);
                v
            }
        };
        let (start, from, to) = if time < self.segment_start {
            self.previous
                .iter()
                .rev()
                .find(|(start, _, _)| *start <= time)
                .copied()
                .unwrap_or((self.segment_start, from, self.to))
        } else {
            (self.segment_start, from, self.to)
        };
        let t = if self.duration <= start {
            1.
        } else {
            ((time - start) / (self.duration - start)).clamp(0., 1.)
        };
        let value = (self.lerp)(from, to, ease(self.easing, t));
        (self.setter)(value);
        true
    }

    fn set_easing(&mut self, easing: Easing) {
        self.easing = easing;
    }
}

struct WaitTweenImpl {
    duration: f32,
}

impl TweenImpl for WaitTweenImpl {
    fn duration(&self) -> f32 {
        self.duration
    }
    fn begin(&mut self) -> bool {
        true
    }
    fn seek(&mut self, _time: f32) -> bool {
        true
    }
    fn set_easing(&mut self, _easing: Easing) {}
}

/// Runs its action every time it begins, the way the C# `CallbackTween` does, so playing it
/// again (or looping a sequence that holds it) calls it again.
struct CallbackTweenImpl<F: FnMut()> {
    action: F,
}

impl<F: FnMut()> TweenImpl for CallbackTweenImpl<F> {
    fn duration(&self) -> f32 {
        0.0
    }
    fn begin(&mut self) -> bool {
        (self.action)();
        true
    }
    fn seek(&mut self, _time: f32) -> bool {
        true
    }
    fn set_easing(&mut self, _easing: Easing) {}
}

/// A dying shake around a home position: every step throws the value a random distance, up to
/// `strength`, shrinking to nothing as the (eased) time runs out.
struct ShakeTweenImpl<S: FnMut(Vec2)> {
    setter: S,
    home: Vec2,
    strength: f32,
    duration: f32,
    easing: Easing,
    rng: u32,
}

impl<S: FnMut(Vec2)> ShakeTweenImpl<S> {
    /// Uniform in [0, 1), a xorshift so a seed always shakes the same way.
    fn next(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

impl<S: FnMut(Vec2)> TweenImpl for ShakeTweenImpl<S> {
    fn duration(&self) -> f32 {
        self.duration
    }
    fn begin(&mut self) -> bool {
        true
    }
    fn retarget(&mut self, to: &dyn std::any::Any, seconds: f32) -> bool {
        let Some(home) = to.downcast_ref::<Vec2>() else {
            return false;
        };
        if !seconds.is_finite() || seconds < 0. || !home.is_finite() {
            return false;
        }
        self.home = *home;
        self.duration = seconds;
        true
    }
    fn retarget_step(&mut self, path: &[usize], to: &dyn std::any::Any, time: f32) -> bool {
        path.is_empty() && time < self.duration && self.retarget(to, self.duration)
    }
    fn seek(&mut self, time: f32) -> bool {
        let t = if self.duration <= 0.0 {
            1.0
        } else {
            time / self.duration
        };
        let left = 1.0 - ease(self.easing, t);
        let offset =
            Vec2::new(self.next() * 2.0 - 1.0, self.next() * 2.0 - 1.0) * (self.strength * left);
        (self.setter)(self.home + offset);
        true
    }
    fn set_easing(&mut self, easing: Easing) {
        self.easing = easing;
    }
}

struct SequenceStep {
    start: f32,
    tween: Tween,
}

struct SequenceTweenImpl {
    steps: Vec<SequenceStep>,
    duration: f32,
    begun: Vec<bool>,
    done: Vec<bool>,
    last_time: f32,
}

impl TweenImpl for SequenceTweenImpl {
    fn duration(&self) -> f32 {
        self.duration
    }

    fn begin(&mut self) -> bool {
        self.restart();
        true
    }

    fn restart(&mut self) {
        self.last_time = 0.;
        self.begun.fill(false);
        self.done.fill(false);
        for step in &mut self.steps {
            // reset child local state so it can be begun again in this run
            step.tween.rewind_for_sequence();
        }
    }

    fn retarget_step(&mut self, path: &[usize], to: &dyn std::any::Any, time: f32) -> bool {
        let Some((&index, tail)) = path.split_first() else {
            return false;
        };
        let Some(step) = self.steps.get_mut(index) else {
            return false;
        };
        let local = time - step.start;
        self.begun[index]
            && !self.done[index]
            && !step.tween.is_killed
            && local >= 0.
            && step.tween.inner.retarget_step(tail, to, local)
    }
    fn seek(&mut self, time: f32) -> bool {
        // Restore crossed steps once, last writer first. Otherwise a future step rewrites its
        // start value on every reverse tick, hiding earlier steps on the same property.
        if time < self.last_time {
            for i in (0..self.steps.len()).rev() {
                let step = &mut self.steps[i];
                if self.begun[i]
                    && !step.tween.is_killed
                    && time < step.start
                    && self.last_time >= step.start
                {
                    if !step.tween.seek_for_sequence(0.) {
                        step.tween.kill();
                    }
                    self.done[i] = false;
                }
            }
        }
        self.last_time = time;
        // In order, so that of two steps moving the same thing the later one has the last word.
        for i in 0..self.steps.len() {
            let start = self.steps[i].start;
            if time < start {
                continue;
            }
            if !self.begun[i] {
                self.begun[i] = true;
                if !self.steps[i].tween.begin_for_sequence() {
                    // The step's target is gone: only that step ends, the rest play on.
                    self.steps[i].tween.kill();
                }
            }
            if self.steps[i].tween.is_killed {
                continue;
            }
            let dur = self.steps[i].tween.duration();
            let local = time - start;
            if local >= dur {
                // Left at its end once, and then left alone.
                if !self.done[i] {
                    self.done[i] = true;
                    if !self.steps[i].tween.seek_for_sequence(dur) {
                        self.steps[i].tween.kill();
                    }
                }
                continue;
            }
            self.done[i] = false;
            if !self.steps[i].tween.seek_for_sequence(local.max(0.0)) {
                self.steps[i].tween.kill();
            }
        }
        true
    }

    fn set_easing(&mut self, easing: Easing) {
        for step in &mut self.steps {
            step.tween.set_easing_mut(easing);
        }
    }
}

/// A tween that changes a value over time, or a sequence of such tweens.
pub struct Tween {
    inner: Box<dyn TweenImpl>,
    streaming_cadence: bool,
    easing: Easing,
    loops: i32,
    loop_mode: LoopMode,
    time_scale: f32,
    delay: f32,

    elapsed: f32,
    delay_left: f32,
    loops_done: i32,
    started: bool,
    backwards: bool,
    is_playing: bool,
    is_completed: bool,
    is_killed: bool,

    on_start: Vec<Box<dyn FnMut()>>,
    on_complete: Vec<Box<dyn FnMut()>>,
    on_kill: Vec<Box<dyn FnMut()>>,
    on_loop: Vec<Box<dyn FnMut(i32)>>,
    sink: Option<EventSink>,
    finished: Option<Rc<CompletionState>>,
}

impl Drop for Tween {
    fn drop(&mut self) {
        // Dispose any pending waiters without invoking on_kill callbacks.
        self.signal_finished();
    }
}

impl fmt::Debug for Tween {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tween")
            .field("duration", &self.duration())
            .field("easing", &self.easing)
            .field("loops", &self.loops)
            .field("loop_mode", &self.loop_mode)
            .field("time_scale", &self.time_scale)
            .field("delay", &self.delay)
            .field("is_playing", &self.is_playing)
            .field("is_completed", &self.is_completed)
            .field("is_killed", &self.is_killed)
            .finish()
    }
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn lerp_vec2(a: Vec2, b: Vec2, t: f32) -> Vec2 {
    a + (b - a) * t
}
fn lerp_vec3(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t
}
fn lerp_vec4(a: Vec4, b: Vec4, t: f32) -> Vec4 {
    a + (b - a) * t
}

impl Tween {
    fn new(inner: Box<dyn TweenImpl>) -> Self {
        Self {
            inner,
            streaming_cadence: false,
            easing: Easing::Linear,
            loops: 1,
            loop_mode: LoopMode::Restart,
            time_scale: 1.0,
            delay: 0.0,
            elapsed: 0.0,
            delay_left: 0.0,
            loops_done: 0,
            started: false,
            backwards: false,
            is_playing: false,
            is_completed: false,
            is_killed: false,
            on_start: Vec::new(),
            on_complete: Vec::new(),
            on_kill: Vec::new(),
            on_loop: Vec::new(),
            sink: None,
            finished: None,
        }
    }

    fn value<T, G, S, V>(
        getter: G,
        setter: S,
        to: T,
        duration: f32,
        lerp: fn(T, T, f32) -> T,
        validation: Option<V>,
    ) -> Self
    where
        T: Copy + 'static,
        G: FnMut() -> T + 'static,
        S: FnMut(T) + 'static,
        V: Fn() -> bool + 'static,
    {
        Self::new(Box::new(ValueTween {
            getter,
            setter,
            from: None,
            segment_start: 0.,
            previous: Vec::new(),
            to,
            duration: if duration.is_finite() {
                duration.max(0.0)
            } else {
                0.0
            },
            easing: Easing::Linear,
            lerp,
            validation,
        }))
    }

    pub fn duration(&self) -> f32 {
        self.inner.duration()
    }

    pub fn easing(&self) -> Easing {
        self.easing
    }
    pub fn loops(&self) -> i32 {
        self.loops
    }
    pub fn loop_mode(&self) -> LoopMode {
        self.loop_mode
    }
    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }
    pub fn delay(&self) -> f32 {
        self.delay
    }
    pub fn is_playing(&self) -> bool {
        self.is_playing
    }
    pub fn is_completed(&self) -> bool {
        self.is_completed
    }
    pub fn is_killed(&self) -> bool {
        self.is_killed
    }
    pub fn is_finished(&self) -> bool {
        self.is_completed || self.is_killed
    }
    /// Whether the tween has begun (its delay is over and it read its start value).
    pub fn is_started(&self) -> bool {
        self.started
    }
    /// Seconds into the current run, after delay and time scale.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }
    /// How many runs have ended.
    pub fn loops_done(&self) -> i32 {
        self.loops_done
    }

    /// Tween a float from the value read at start to `to`.
    pub fn to_f32<G, S>(getter: G, setter: S, to: f32, duration: f32) -> Self
    where
        G: FnMut() -> f32 + 'static,
        S: FnMut(f32) + 'static,
    {
        Self::value(getter, setter, to, duration, lerp_f32, None::<fn() -> bool>)
    }

    /// Like [`Self::to_f32`], asked `validation` before every write: the tween kills itself
    /// once it says no, for when whatever is being tweened can go away.
    pub fn to_f32_validated<G, S, V>(
        getter: G,
        setter: S,
        to: f32,
        duration: f32,
        validation: V,
    ) -> Self
    where
        G: FnMut() -> f32 + 'static,
        S: FnMut(f32) + 'static,
        V: Fn() -> bool + 'static,
    {
        Self::value(getter, setter, to, duration, lerp_f32, Some(validation))
    }

    pub fn to_vec2<G, S>(getter: G, setter: S, to: Vec2, duration: f32) -> Self
    where
        G: FnMut() -> Vec2 + 'static,
        S: FnMut(Vec2) + 'static,
    {
        Self::value(
            getter,
            setter,
            to,
            duration,
            lerp_vec2,
            None::<fn() -> bool>,
        )
    }

    pub fn to_vec2_validated<G, S, V>(
        getter: G,
        setter: S,
        to: Vec2,
        duration: f32,
        validation: V,
    ) -> Self
    where
        G: FnMut() -> Vec2 + 'static,
        S: FnMut(Vec2) + 'static,
        V: Fn() -> bool + 'static,
    {
        Self::value(getter, setter, to, duration, lerp_vec2, Some(validation))
    }

    pub fn to_vec3<G, S>(getter: G, setter: S, to: Vec3, duration: f32) -> Self
    where
        G: FnMut() -> Vec3 + 'static,
        S: FnMut(Vec3) + 'static,
    {
        Self::value(
            getter,
            setter,
            to,
            duration,
            lerp_vec3,
            None::<fn() -> bool>,
        )
    }

    pub fn to_vec3_validated<G, S, V>(
        getter: G,
        setter: S,
        to: Vec3,
        duration: f32,
        validation: V,
    ) -> Self
    where
        G: FnMut() -> Vec3 + 'static,
        S: FnMut(Vec3) + 'static,
        V: Fn() -> bool + 'static,
    {
        Self::value(getter, setter, to, duration, lerp_vec3, Some(validation))
    }

    pub fn to_vec4<G, S>(getter: G, setter: S, to: Vec4, duration: f32) -> Self
    where
        G: FnMut() -> Vec4 + 'static,
        S: FnMut(Vec4) + 'static,
    {
        Self::value(
            getter,
            setter,
            to,
            duration,
            lerp_vec4,
            None::<fn() -> bool>,
        )
    }

    pub fn to_vec4_validated<G, S, V>(
        getter: G,
        setter: S,
        to: Vec4,
        duration: f32,
        validation: V,
    ) -> Self
    where
        G: FnMut() -> Vec4 + 'static,
        S: FnMut(Vec4) + 'static,
        V: Fn() -> bool + 'static,
    {
        Self::value(getter, setter, to, duration, lerp_vec4, Some(validation))
    }

    /// A quick two-step move of a [`Vec2`] (a punch): to `to1` over `duration1` with `easing1`,
    /// then from there to `to2` over `duration2` with `easing2`. The second step starts from
    /// where the first one left the value. Port of the C# `PlayTwoStepVector2`.
    #[allow(clippy::too_many_arguments)]
    pub fn two_step_vec2<G, S>(
        getter: G,
        setter: S,
        to1: Vec2,
        duration1: f32,
        easing1: Easing,
        to2: Vec2,
        duration2: f32,
        easing2: Easing,
    ) -> Self
    where
        G: FnMut() -> Vec2 + 'static,
        S: FnMut(Vec2) + 'static,
    {
        let shared = Rc::new(RefCell::new((getter, setter)));
        let (get1, set1) = (shared.clone(), shared.clone());
        let (get2, set2) = (shared.clone(), shared);
        let first = Tween::to_vec2(
            move || (get1.borrow_mut().0)(),
            move |v| (set1.borrow_mut().1)(v),
            to1,
            duration1,
        )
        .set_easing(easing1);
        let second = Tween::to_vec2(
            move || (get2.borrow_mut().0)(),
            move |v| (set2.borrow_mut().1)(v),
            to2,
            duration2,
        )
        .set_easing(easing2);
        Tween::sequence().append(first).append(second).build()
    }

    /// A dying shake of a [`Vec2`] around `home`: thrown a random distance, up to `strength`,
    /// less and less until it is still at the end. The same `seed` shakes the same way.
    /// Port of the C# `PlayShakeVector2` (which uses a shared random generator).
    pub fn shake_vec2<S>(setter: S, home: Vec2, strength: f32, duration: f32, seed: u32) -> Self
    where
        S: FnMut(Vec2) + 'static,
    {
        Self::new(Box::new(ShakeTweenImpl {
            setter,
            home,
            strength: if strength.is_finite() { strength } else { 0.0 },
            duration: if duration.is_finite() {
                duration.max(0.0)
            } else {
                0.0
            },
            easing: Easing::Linear,
            rng: seed.max(1),
        }))
    }

    pub fn wait(seconds: f32) -> Self {
        Self::new(Box::new(WaitTweenImpl {
            duration: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
        }))
    }

    /// A tween that takes no time and calls something, for doing things at a point in a
    /// sequence. It calls it every time it begins, so playing it again calls it again.
    pub fn call<F: FnMut() + 'static>(action: F) -> Self {
        Self::new(Box::new(CallbackTweenImpl { action }))
    }

    pub fn sequence() -> TweenSequenceBuilder {
        TweenSequenceBuilder::new()
    }

    /// Allow a finite background animation to use the application's streaming rate.
    pub fn use_streaming_cadence(&mut self) {
        self.streaming_cadence = true;
    }

    pub fn set_easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self.inner.set_easing(easing);
        self
    }

    pub fn set_easing_mut(&mut self, easing: Easing) {
        self.easing = easing;
        self.inner.set_easing(easing);
    }

    /// Makes the tween run a number of times, negative for forever (0 is once).
    pub fn set_loops(mut self, loops: i32, mode: LoopMode) -> Self {
        self.set_loops_mut(loops, mode);
        self
    }
    pub fn set_loops_mut(&mut self, loops: i32, mode: LoopMode) {
        self.loops = if loops == 0 { 1 } else { loops };
        self.loop_mode = mode;
    }

    pub fn set_time_scale(mut self, time_scale: f32) -> Self {
        self.set_time_scale_mut(time_scale);
        self
    }
    pub fn set_time_scale_mut(&mut self, time_scale: f32) {
        self.time_scale = if time_scale.is_finite() {
            time_scale.max(0.0)
        } else {
            0.0
        };
    }

    pub fn set_delay(mut self, seconds: f32) -> Self {
        self.set_delay_mut(seconds);
        self
    }
    pub fn set_delay_mut(&mut self, seconds: f32) {
        self.delay = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        if !self.started {
            self.delay_left = self.delay;
        }
    }

    pub fn on_start<F: FnMut() + 'static>(mut self, callback: F) -> Self {
        self.on_start_mut(callback);
        self
    }
    pub fn on_start_mut(&mut self, callback: impl FnMut() + 'static) {
        self.on_start.push(Box::new(callback));
    }

    pub fn on_complete<F: FnMut() + 'static>(mut self, callback: F) -> Self {
        self.on_complete_mut(callback);
        self
    }
    pub fn on_complete_mut(&mut self, callback: impl FnMut() + 'static) {
        self.on_complete.push(Box::new(callback));
    }

    pub fn on_kill<F: FnMut() + 'static>(mut self, callback: F) -> Self {
        self.on_kill_mut(callback);
        self
    }
    pub fn on_kill_mut(&mut self, callback: impl FnMut() + 'static) {
        self.on_kill.push(Box::new(callback));
    }

    pub fn on_loop<F: FnMut(i32) + 'static>(mut self, callback: F) -> Self {
        self.on_loop_mut(callback);
        self
    }
    pub fn on_loop_mut(&mut self, callback: impl FnMut(i32) + 'static) {
        self.on_loop.push(Box::new(callback));
    }

    fn emit(&self, kind: TweenEventKind) {
        if let Some(sink) = &self.sink {
            sink.shared.push_event(TweenEvent {
                handle: sink.handle,
                kind,
            });
        }
    }

    fn signal_finished(&mut self) {
        if let Some(state) = self.finished.take() {
            state.complete();
        }
    }

    /// Returns a future that resolves once this tween completes, is killed, or is dropped.
    /// Returns immediately with no allocation if the tween is already finished; otherwise all
    /// waiters share one completion source.
    pub fn await_complete_or_kill(&mut self) -> TweenDoneFuture {
        if self.is_finished() {
            return TweenDoneFuture::ready();
        }
        let state = self.finished.get_or_insert_with(CompletionState::new);
        TweenDoneFuture::pending(Rc::clone(state))
    }

    pub fn play(&mut self) {
        if self.is_finished() {
            self.rewind();
        }
        self.is_playing = true;
    }

    pub fn pause(&mut self) {
        self.is_playing = false;
    }

    pub fn kill(&mut self) {
        if self.is_finished() {
            return;
        }
        self.is_playing = false;
        self.is_killed = true;
        for cb in &mut self.on_kill {
            cb();
        }
        self.emit(TweenEventKind::Killed);
        self.signal_finished();
    }

    pub fn complete(&mut self) {
        if self.is_finished() {
            return;
        }
        if !self.started {
            self.start();
            if self.is_killed {
                return;
            }
        }
        let remaining = self.loops.saturating_sub(self.loops_done);
        let ends_at_start = self.backwards
            ^ (self.loop_mode == LoopMode::PingPong && remaining > 0 && remaining % 2 == 0);
        let seek_time = if ends_at_start { 0.0 } else { self.duration() };
        let ok = self.inner.seek(seek_time);
        if !ok {
            self.kill();
            return;
        }
        if !self.is_killed {
            self.finish();
        }
    }

    pub fn reset(&mut self) {
        self.is_playing = false;
        self.rewind();
    }

    /// Moves the tween along by some time. This is what a [`TweenContext`] does for the tweens
    /// it plays. A negative or non-finite time moves nothing.
    pub fn tick(&mut self, dt: f32) {
        if !self.is_playing {
            return;
        }

        let mut dt = dt * self.time_scale;
        if !dt.is_finite() || dt < 0.0 {
            dt = 0.0;
        }

        if self.delay_left > 0.0 {
            self.delay_left -= dt;
            if self.delay_left > 0.0 {
                return;
            }
            // Whatever is left of this update after the delay ran out belongs to the tween.
            dt = -self.delay_left;
            self.delay_left = 0.0;
        }

        if !self.started {
            self.start();
            if self.is_killed {
                return;
            }
        }

        self.elapsed += dt;
        let duration = self.duration();
        let mut cycles = 0u32;

        loop {
            if self.elapsed < duration {
                let seek_time = if self.backwards {
                    duration - self.elapsed
                } else {
                    self.elapsed
                };
                if !self.inner.seek(seek_time) {
                    self.kill();
                }
                return;
            }

            let end_time = if self.backwards { 0.0 } else { duration };
            if !self.inner.seek(end_time) {
                self.kill();
                return;
            }
            if self.is_killed {
                return;
            }

            self.loops_done = self.loops_done.saturating_add(1);
            if self.loops > 0 && self.loops_done >= self.loops {
                self.finish();
                return;
            }

            for cb in &mut self.on_loop {
                cb(self.loops_done);
            }
            self.emit(TweenEventKind::Looped(self.loops_done));

            if self.loop_mode == LoopMode::PingPong {
                self.backwards = !self.backwards;
            } else {
                self.inner.restart();
            }

            // A tween that takes no time would loop here forever, one run per update has to do.
            if duration <= 0.0 {
                self.elapsed = 0.0;
                return;
            }

            self.elapsed -= duration;
            cycles += 1;
            if cycles >= MAX_LOOPS_PER_TICK && self.elapsed >= duration {
                self.drop_cycles(duration);
            }
        }
    }

    /// A tick that is owed more whole cycles than [`MAX_LOOPS_PER_TICK`] (a long hitch on a
    /// very short loop) skips the rest of them at once, keeping the phase, the direction of a
    /// ping-pong, and the end of a finite tween.
    fn drop_cycles(&mut self, duration: f32) {
        let owed = (self.elapsed / duration).floor() as f64;
        let owed = owed.clamp(1.0, i32::MAX as f64) as i64;
        if self.loops > 0 {
            let left = (self.loops - self.loops_done) as i64;
            if owed >= left {
                // It ends within what is owed: play only its last run, for real.
                self.skip_cycles(left - 1);
                self.elapsed = duration;
                return;
            }
        }
        self.skip_cycles(owed);
        self.elapsed %= duration;
    }

    fn skip_cycles(&mut self, count: i64) {
        if count <= 0 {
            return;
        }
        self.loops_done = (self.loops_done as i64 + count).min(i32::MAX as i64) as i32;
        if self.loop_mode == LoopMode::PingPong {
            if count % 2 == 1 {
                self.backwards = !self.backwards;
            }
        } else {
            self.inner.restart();
        }
    }

    fn start(&mut self) {
        self.started = true;
        let ok = self.inner.begin();
        if !ok {
            self.is_playing = false;
            self.is_killed = true;
            for cb in &mut self.on_kill {
                cb();
            }
            self.emit(TweenEventKind::Killed);
            self.signal_finished();
            return;
        }
        for cb in &mut self.on_start {
            cb();
        }
        self.emit(TweenEventKind::Started);
    }

    fn finish(&mut self) {
        self.is_playing = false;
        self.is_completed = true;
        for cb in &mut self.on_complete {
            cb();
        }
        self.emit(TweenEventKind::Completed);
        self.signal_finished();
    }

    fn rewind(&mut self) {
        self.elapsed = 0.0;
        self.delay_left = self.delay;
        self.loops_done = 0;
        self.started = false;
        self.backwards = false;
        self.is_completed = false;
        self.is_killed = false;
    }

    // Helpers for sequence driving.
    fn rewind_for_sequence(&mut self) {
        self.elapsed = 0.0;
        self.delay_left = 0.0;
        self.loops_done = 0;
        self.started = false;
        self.backwards = false;
        self.is_completed = false;
        self.is_killed = false;
        self.inner.restart();
    }

    fn begin_for_sequence(&mut self) -> bool {
        self.started = true;
        self.inner.begin()
    }

    fn seek_for_sequence(&mut self, time: f32) -> bool {
        self.inner.seek(time)
    }
}

pub struct TweenSequenceBuilder {
    steps: Vec<SequenceStep>,
    last_start: f32,
    end: f32,
}

impl Default for TweenSequenceBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TweenSequenceBuilder {
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            last_start: 0.0,
            end: 0.0,
        }
    }

    pub fn append(mut self, tween: Tween) -> Self {
        let start = self.end;
        let dur = tween.duration();
        self.steps.push(SequenceStep { start, tween });
        self.last_start = start;
        self.end = start + dur;
        self
    }

    pub fn join(mut self, tween: Tween) -> Self {
        let dur = tween.duration();
        self.steps.push(SequenceStep {
            start: self.last_start,
            tween,
        });
        self.end = self.end.max(self.last_start + dur);
        self
    }

    pub fn append_time(self, seconds: f32) -> Self {
        self.append(Tween::wait(seconds))
    }

    pub fn join_time(self, seconds: f32) -> Self {
        self.join(Tween::wait(seconds))
    }

    pub fn append_callback<F: FnMut() + 'static>(self, callback: F) -> Self {
        self.append(Tween::call(callback))
    }

    pub fn join_callback<F: FnMut() + 'static>(self, callback: F) -> Self {
        self.join(Tween::call(callback))
    }

    pub fn build(self) -> Tween {
        let duration = self.end;
        let len = self.steps.len();
        let inner = SequenceTweenImpl {
            steps: self.steps,
            duration,
            begun: vec![false; len],
            done: vec![false; len],
            last_time: 0.,
        };
        Tween::new(Box::new(inner))
    }
}

struct ContextEntry {
    id: TweenHandle,
    channel: TweenChannel,
    tween: Tween,
}

/// Plays tweens. Holds running tweens and moves them along when ticked.
///
/// See the [module documentation](self) for how to drive it from an engine and how callbacks
/// queue work for it.
pub struct TweenContext {
    entries: Vec<ContextEntry>,
    shared: Rc<Shared>,
    scratch: Vec<Command>,
    moved_finite: bool,
    motion: MotionLease,
    paused: bool,
    ticking: bool,
    record_events: bool,
}

impl Default for TweenContext {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TweenContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TweenContext")
            .field("count", &self.count())
            .field("paused", &self.paused)
            .field("moved_finite", &self.moved_finite)
            .finish()
    }
}

impl TweenContext {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            shared: Shared::new(),
            scratch: Vec::new(),
            moved_finite: false,
            motion: MotionLease::new(),
            paused: false,
            ticking: false,
            record_events: false,
        }
    }

    /// A clonable handle for callbacks to queue work for this context with.
    pub fn commands(&self) -> TweenCommands {
        TweenCommands {
            shared: self.shared.clone(),
        }
    }

    /// How many tweens are being held, paused ones included, finished ones not.
    pub fn count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| !e.tween.is_finished())
            .count()
    }

    /// How many unfinished tweens run on a channel.
    pub fn count_on_channel(&self, channel: &TweenChannel) -> usize {
        !channel.is_none() as usize
            * self
                .entries
                .iter()
                .filter(|e| !e.tween.is_finished() && e.channel == *channel)
                .count()
    }

    /// Whether the last tick moved a finite tween (timed frame demand signal).
    pub fn moved_finite(&self) -> bool {
        self.moved_finite
    }

    /// Whether the context is holding all its tweens still.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Holds every tween still (a ticked paused context moves nothing and asks for no frames)
    /// or lets them carry on. Queued commands are still applied while paused.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.moved_finite = false;
            self.motion.release();
        }
    }

    /// Starts or stops recording what happens to tweens, for [`Self::take_events`]. Recording
    /// covers the tweens playing now and every one played after. Off by default.
    pub fn record_events(&mut self, on: bool) {
        self.record_events = on;
        for e in &mut self.entries {
            e.tween.sink = on.then(|| EventSink {
                handle: e.id,
                shared: self.shared.clone(),
            });
        }
        if !on {
            self.shared.events.borrow_mut().clear();
        }
    }

    pub fn is_recording_events(&self) -> bool {
        self.record_events
    }

    /// Moves the events recorded so far to the end of `out` (which keeps its capacity, so a
    /// reused buffer makes this free of allocation).
    pub fn take_events(&mut self, out: &mut Vec<TweenEvent>) {
        out.append(&mut self.shared.events.borrow_mut());
    }

    /// Events dropped because more than 4096 were waiting to be taken.
    pub fn events_dropped(&self) -> u64 {
        self.shared.events_dropped.get()
    }

    /// Starts a tween and keeps moving it along until it is over.
    pub fn play(&mut self, tween: Tween) -> TweenHandle {
        let handle = self.shared.alloc();
        self.insert(handle, TweenChannel::none(), tween);
        self.flush_commands();
        handle
    }

    /// Starts a tween on a channel, killing/replacing any running tween on the same channel first.
    pub fn play_on_channel(
        &mut self,
        channel: impl Into<TweenChannel>,
        tween: Tween,
    ) -> TweenHandle {
        let handle = self.shared.alloc();
        self.insert(handle, channel.into(), tween);
        self.flush_commands();
        handle
    }

    /// Alias for channel replacement semantics.
    pub fn replace_channel(
        &mut self,
        channel: impl Into<TweenChannel>,
        tween: Tween,
    ) -> TweenHandle {
        self.play_on_channel(channel, tween)
    }

    fn insert(&mut self, handle: TweenHandle, channel: TweenChannel, mut tween: Tween) {
        if !channel.is_none() {
            self.kill_channel_inner(&channel);
        }
        tween.play();
        tween.sink = self.record_events.then(|| EventSink {
            handle,
            shared: self.shared.clone(),
        });
        if !self.ticking {
            // Nothing is walking the list, so finished entries can go now.
            self.entries.retain(|e| !e.tween.is_finished());
        }
        self.entries.push(ContextEntry {
            id: handle,
            channel,
            tween,
        });
    }

    fn kill_channel_inner(&mut self, channel: &TweenChannel) {
        for e in &mut self.entries {
            if !e.tween.is_finished() && e.channel == *channel {
                e.tween.kill();
            }
        }
    }

    pub fn kill_channel(&mut self, channel: &TweenChannel) {
        if channel.is_none() {
            return;
        }
        self.kill_channel_inner(channel);
        self.flush_commands();
    }

    /// Holds everything on a channel still until [`Self::resume_channel`].
    pub fn pause_channel(&mut self, channel: &TweenChannel) {
        if channel.is_none() {
            return;
        }
        for e in &mut self.entries {
            if !e.tween.is_finished() && e.channel == *channel {
                e.tween.pause();
            }
        }
    }

    /// Carries on what [`Self::pause_channel`] held.
    pub fn resume_channel(&mut self, channel: &TweenChannel) {
        if channel.is_none() {
            return;
        }
        for e in &mut self.entries {
            if !e.tween.is_finished() && e.channel == *channel {
                e.tween.play();
            }
        }
    }

    /// Jumps everything on a channel to its end.
    pub fn complete_channel(&mut self, channel: &TweenChannel) {
        if channel.is_none() {
            return;
        }
        // Entries may gain or lose callbacks' commands only after, so walk by index.
        for i in 0..self.entries.len() {
            if !self.entries[i].tween.is_finished() && self.entries[i].channel == *channel {
                self.entries[i].tween.complete();
            }
        }
        self.finish_batch();
    }

    fn entry_mut(&mut self, handle: TweenHandle) -> Option<&mut ContextEntry> {
        if handle.is_none() {
            return None;
        }
        self.entries.iter_mut().find(|e| e.id == handle)
    }

    /// Whether a tween is over (or was never played here, or is gone).
    pub fn is_finished(&self, handle: TweenHandle) -> bool {
        !handle.is_none()
            && self
                .entries
                .iter()
                .find(|e| e.id == handle)
                .is_none_or(|e| e.tween.is_finished())
            || handle.is_none()
    }

    /// Whether a tween exists, is not over and is moving.
    pub fn is_playing(&self, handle: TweenHandle) -> bool {
        !handle.is_none()
            && self
                .entries
                .iter()
                .find(|e| e.id == handle)
                .is_some_and(|e| e.tween.is_playing() && !e.tween.is_finished())
    }

    /// Live state only. A stale handle or a handle from another context cannot target a new tween.
    pub fn get_handle(&self, handle: TweenHandle) -> Option<&Tween> {
        self.entries
            .iter()
            .find(|e| e.id == handle && !e.tween.is_finished())
            .map(|e| &e.tween)
    }
    pub fn edit_handle(&mut self, handle: TweenHandle) -> Option<&mut Tween> {
        self.entry_mut(handle)
            .filter(|e| !e.tween.is_finished())
            .map(|e| &mut e.tween)
    }
    /// Start a fresh segment from the current property without changing channel, callbacks,
    /// play/pause state or handle. No replay of the initial delay or start callback.
    pub fn retarget<T: 'static>(&mut self, handle: TweenHandle, to: T, seconds: f32) -> bool {
        let Some(tween) = self.edit_handle(handle) else {
            return false;
        };
        if !tween.inner.retarget(&to, seconds) {
            return false;
        }
        tween.elapsed = 0.;
        tween.loops_done = 0;
        tween.backwards = false;
        tween.delay_left = 0.;
        true
    }
    /// Retarget a currently moving leaf by append/join index at each sequence level.
    /// Keep the original end time so joined tracks and callback boundaries stay aligned.
    pub fn retarget_step<T: 'static>(
        &mut self,
        handle: TweenHandle,
        path: &[usize],
        to: T,
    ) -> bool {
        let Some(t) = self.edit_handle(handle) else {
            return false;
        };
        t.started && !t.backwards && t.inner.retarget_step(path, &to, t.elapsed)
    }
    /// Reverse a running or paused segment in place, preserving its playhead and handle.
    pub fn reverse_handle(&mut self, handle: TweenHandle) -> bool {
        let Some(t) = self.edit_handle(handle) else {
            return false;
        };
        if !t.started || t.duration() <= 0. {
            return false;
        }
        t.elapsed = (t.duration() - t.elapsed).max(0.);
        t.backwards = !t.backwards;
        true
    }
    pub fn needs_smooth_frame(&self) -> bool {
        !self.paused
            && self.entries.iter().any(|e| {
                e.tween.loops() > 0
                    && !e.tween.streaming_cadence
                    && e.tween.is_playing()
                    && !e.tween.is_finished()
                    && e.tween.time_scale() > 0.
            })
    }
    pub fn needs_frame(&self) -> bool {
        !self.paused
            && self.entries.iter().any(|e| {
                e.tween.is_playing() && !e.tween.is_finished() && e.tween.time_scale() > 0.
            })
    }
    pub fn kill_handle(&mut self, handle: TweenHandle) {
        if let Some(e) = self.entry_mut(handle) {
            e.tween.kill();
        }
        self.flush_commands();
    }

    pub fn pause_handle(&mut self, handle: TweenHandle) {
        if let Some(e) = self.entry_mut(handle) {
            e.tween.pause();
        }
    }

    pub fn resume_handle(&mut self, handle: TweenHandle) {
        if let Some(e) = self.entry_mut(handle)
            && !e.tween.is_finished()
        {
            e.tween.play();
        }
    }

    pub fn complete_handle(&mut self, handle: TweenHandle) {
        if let Some(e) = self.entry_mut(handle) {
            e.tween.complete();
        }
        self.finish_batch();
    }

    /// Returns a future that resolves once the tween identified by `handle` completes, is killed,
    /// or is dropped. Returns immediately with no allocation when `handle` is `NONE`, stale,
    /// foreign, or already finished. Also supports handles queued via [`TweenCommands::play`]
    /// before the next flush.
    pub fn await_complete_or_kill(&mut self, handle: TweenHandle) -> TweenDoneFuture {
        if handle.is_none() {
            return TweenDoneFuture::ready();
        }
        if let Some(tween) = self.edit_handle(handle) {
            return tween.await_complete_or_kill();
        }
        let mut queued = self.shared.commands.borrow_mut();
        for cmd in queued.iter_mut() {
            if let Command::Play {
                handle: id, tween, ..
            } = cmd
                && *id == handle
            {
                return tween.await_complete_or_kill();
            }
        }
        TweenDoneFuture::ready()
    }

    /// Applies what callbacks queued with a [`TweenCommands`]. A tick does this between tweens,
    /// so a host only needs it for commands queued outside any tick. Callbacks that keep
    /// queueing more are given [`MAX_FLUSH_PASSES`] rounds, the rest waits for the next flush.
    pub fn flush_commands(&mut self) {
        for _ in 0..MAX_FLUSH_PASSES {
            {
                let mut queue = self.shared.commands.borrow_mut();
                if queue.is_empty() {
                    return;
                }
                std::mem::swap(&mut *queue, &mut self.scratch);
            }
            let mut batch = std::mem::take(&mut self.scratch);
            for command in batch.drain(..) {
                self.apply(command);
            }
            self.scratch = batch;
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Play {
                handle,
                channel,
                tween,
            } => self.insert(handle, channel, tween),
            Command::Kill(handle) => {
                if let Some(e) = self.entry_mut(handle) {
                    e.tween.kill();
                }
            }
            Command::KillChannel(channel) => {
                if !channel.is_none() {
                    self.kill_channel_inner(&channel);
                }
            }
            Command::KillAll => self.kill_all_inner(),
            Command::CompleteAll => {
                for i in 0..self.entries.len() {
                    self.entries[i].tween.complete();
                }
            }
            Command::Pause(handle) => {
                if let Some(e) = self.entry_mut(handle) {
                    e.tween.pause();
                }
            }
            Command::Resume(handle) => {
                if let Some(e) = self.entry_mut(handle)
                    && !e.tween.is_finished()
                {
                    e.tween.play();
                }
            }
        }
    }

    /// Moves every tween along by some time, and lets go of the ones that are over.
    ///
    /// The frame time is multiplied by the [`MotionPolicy`] playback speed and is otherwise
    /// taken as it comes: a long frame moves tweens that far, a negative or non-finite one
    /// moves nothing. Tweens played during the tick (by callbacks) start moving on the next one.
    pub fn tick(&mut self, dt: f32) {
        self.moved_finite = false;
        self.flush_commands();
        if self.paused {
            self.motion.release();
            return;
        }
        let dt = MotionLease::playback_dt(dt);
        let count = self.entries.len();
        self.ticking = true;
        if MotionPolicy::reduced_motion() {
            // Reduced motion: finish active finite tweens immediately.
            for i in 0..count {
                let e = &mut self.entries[i];
                if !e.tween.is_finished() && e.tween.is_playing() && e.tween.loops() > 0 {
                    e.tween.complete();
                    self.moved_finite = true;
                }
                self.flush_commands();
            }
        } else {
            for i in 0..count {
                let e = &mut self.entries[i];
                let finite = e.tween.loops() > 0 && !e.tween.is_finished();
                if finite
                    && e.tween.is_playing()
                    && !e.tween.streaming_cadence
                    && e.tween.time_scale() > 0.
                {
                    self.moved_finite = true;
                    self.motion.renew();
                }
                e.tween.tick(dt);
                // A callback may have killed or replaced what comes next, before it moves.
                self.flush_commands();
            }
        }
        self.ticking = false;
        self.entries.retain(|e| !e.tween.is_finished());
        self.flush_commands();
        if !self.moved_finite {
            self.motion.release();
        }
    }

    fn kill_all_inner(&mut self) {
        for i in 0..self.entries.len() {
            self.entries[i].tween.kill();
        }
        if !self.ticking {
            self.entries.clear();
        }
    }

    /// Kills every tween, leaving everything where it is right now.
    pub fn kill_all(&mut self) {
        self.kill_all_inner();
        self.moved_finite = false;
        self.motion.release();
        self.flush_commands();
    }

    /// Jumps every tween to its end.
    pub fn complete_all(&mut self) {
        for i in 0..self.entries.len() {
            self.entries[i].tween.complete();
        }
        self.moved_finite = false;
        self.motion.release();
        self.finish_batch();
    }

    /// After tweens were completed by hand: apply what their callbacks queued, then let go of
    /// the finished ones.
    fn finish_batch(&mut self) {
        self.flush_commands();
        if !self.ticking {
            self.entries.retain(|e| !e.tween.is_finished());
        }
    }
}

#[cfg(test)]
mod handle_tests {
    use super::*;
    #[test]
    fn retarget_uses_the_live_property_and_preserves_pause() {
        let value = Rc::new(Cell::new(0.0));
        let read = value.clone();
        let write = value.clone();
        let mut ctx = TweenContext::new();
        let h = ctx.play(Tween::to_f32(
            move || read.get(),
            move |v| write.set(v),
            10.,
            1.,
        ));
        let mut other = TweenContext::new();
        let foreign = other.play(Tween::wait(1.));
        assert!(ctx.edit_handle(foreign).is_none());
        ctx.tick(0.5);
        ctx.pause_handle(h);
        assert!(!ctx.retarget(h, Vec2::ZERO, 1.));
        assert!(ctx.retarget(h, 15_f32, 1.));
        assert!(!ctx.needs_frame());
        ctx.edit_handle(h).unwrap().set_time_scale_mut(2.);
        ctx.resume_handle(h);
        ctx.tick(0.25);
        assert_eq!(value.get(), 10.);
        ctx.kill_handle(h);
        assert!(!ctx.retarget(h, 0_f32, 1.));
    }
}

#[cfg(test)]
mod sequence_cases {
    use super::*;
    #[test]
    fn reverse_crosses_the_join_without_a_future_track_overwriting_the_first() {
        let value = Rc::new(Cell::new(0.));
        let make = |target| {
            let r = value.clone();
            let w = value.clone();
            Tween::to_f32(move || r.get(), move |x| w.set(x), target, 1.)
        };
        let sequence = Tween::sequence()
            .append(make(10.))
            .append(Tween::sequence().append(make(20.)).join_time(1.).build())
            .build();
        let mut context = TweenContext::new();
        let h = context.play(sequence);
        context.tick(1.5);
        assert_eq!(value.get(), 15.);
        assert!(!context.retarget_step(h, &[1, 8], 30_f32));
        assert!(context.retarget_step(h, &[1, 0], 25_f32));
        context.tick(0.25);
        assert_eq!(value.get(), 20.);
        assert!(context.reverse_handle(h));
        context.tick(0.5);
        assert_eq!(value.get(), 12.5);
        context.tick(0.75);
        assert_eq!(value.get(), 5.);
        context.tick(0.5);
        assert_eq!(value.get(), 0.);
    }
}
