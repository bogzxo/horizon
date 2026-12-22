use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use web_time::Instant;

use super::error::LoadError;
use crate::core::threading::{PumpWaker, WorkItem};

/// Where a [`LoadHandle`]'s load is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    /// Accepted, not looked at by a pump yet.
    Queued,
    /// Waiting for files (a browser fetching them, or a source checking they are there).
    Fetching,
    /// Running a background or step stage.
    Working,
    /// Every stage is done, the scene is being built.
    Building,
    /// Built and held (a load that was asked to [`hold`](super::LoadPlan::hold) its scene),
    /// waiting to be taken or activated.
    Ready,
    /// Built and handed to the scene manager.
    Activated,
    /// Done, a load that makes no scene.
    Completed,
    Failed,
    Cancelled,
    Superseded,
}

impl LoadState {
    /// Still going: not finished one way or another.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Fetching | Self::Working | Self::Building
        )
    }

    /// Over, however it ended. A held scene ([`LoadState::Ready`]) is over for the load.
    pub fn is_finished(self) -> bool {
        !self.is_active()
    }

    /// Over, and not by failing, cancelling or being replaced.
    pub fn is_success(self) -> bool {
        matches!(self, Self::Ready | Self::Activated | Self::Completed)
    }
}

const STOP_NONE: u8 = 0;
const STOP_CANCEL: u8 = 1;
const STOP_SUPERSEDE: u8 = 2;

pub(crate) type WakeCell = Arc<Mutex<Option<PumpWaker>>>;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn wake(cell: &WakeCell) {
    let waker = lock(cell).clone();
    if let Some(waker) = waker {
        waker();
    }
}

struct Inner {
    state: LoadState,
    progress: f32,
    indeterminate: bool,
    message: String,
    stage: String,
    stage_index: usize,
    stage_count: usize,
    error: Option<LoadError>,
    ended: Option<Instant>,
    version: u64,
    work: Option<Arc<WorkItem>>,
}

pub(crate) struct Shared {
    id: u64,
    name: String,
    group: String,
    covers_screen: bool,
    created: Instant,
    stop: AtomicU8,
    wake: WakeCell,
    inner: Mutex<Inner>,
}

/// What a caller holds of a load: its state, how far it got, how it ended, and the means to stop it.
///
/// Cheap to clone, and safe to read and cancel from any thread. Progress is the fraction of the
/// load's stages that have really finished, plus the part of the running stage that stage
/// reported. Nothing is estimated: a stage that cannot say how far it is leaves the fraction where
/// the finished stages put it and [`LoadHandle::is_indeterminate`] true.
#[derive(Clone)]
pub struct LoadHandle {
    pub(crate) shared: Arc<Shared>,
}

impl fmt::Debug for LoadHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadHandle")
            .field("id", &self.shared.id)
            .field("name", &self.shared.name)
            .field("state", &self.state())
            .field("progress", &self.progress())
            .finish()
    }
}

impl PartialEq for LoadHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

impl Eq for LoadHandle {}

impl LoadHandle {
    pub(crate) fn new(
        id: u64,
        name: String,
        group: String,
        covers_screen: bool,
        stage_count: usize,
        wake: WakeCell,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                id,
                name,
                group,
                covers_screen,
                created: Instant::now(),
                stop: AtomicU8::new(STOP_NONE),
                wake,
                inner: Mutex::new(Inner {
                    state: LoadState::Queued,
                    progress: 0.0,
                    indeterminate: false,
                    message: String::new(),
                    stage: String::new(),
                    stage_index: 0,
                    stage_count,
                    error: None,
                    ended: None,
                    version: 0,
                    work: None,
                }),
            }),
        }
    }

    /// Unique within a service, in the order the loads were started.
    pub fn id(&self) -> u64 {
        self.shared.id
    }

    pub fn name(&self) -> &str {
        &self.shared.name
    }

    /// The group it replaces others of: a newer load of the group supersedes it.
    pub fn group(&self) -> &str {
        &self.shared.group
    }

    /// Whether the loading screen covers the window while it is going.
    pub fn covers_screen(&self) -> bool {
        self.shared.covers_screen
    }

    pub fn state(&self) -> LoadState {
        lock(&self.shared.inner).state
    }

    pub fn is_active(&self) -> bool {
        self.state().is_active()
    }

    pub fn is_finished(&self) -> bool {
        self.state().is_finished()
    }

    /// 0 to 1, finished work only. See the type's notes.
    pub fn progress(&self) -> f32 {
        lock(&self.shared.inner).progress
    }

    /// Whether the stage that is running cannot say how far it is.
    pub fn is_indeterminate(&self) -> bool {
        let inner = lock(&self.shared.inner);
        inner.indeterminate && inner.state.is_active()
    }

    /// What the running stage says it is doing, empty for nothing in particular.
    pub fn message(&self) -> String {
        lock(&self.shared.inner).message.clone()
    }

    /// The title of the stage that is running, or ran last.
    pub fn stage_title(&self) -> String {
        lock(&self.shared.inner).stage.clone()
    }

    /// How many stages have been started, and how many the load has.
    pub fn stage(&self) -> (usize, usize) {
        let inner = lock(&self.shared.inner);
        (inner.stage_index, inner.stage_count)
    }

    /// Why it ended, `None` unless it failed, was cancelled or was superseded.
    pub fn error(&self) -> Option<LoadError> {
        lock(&self.shared.inner).error.clone()
    }

    /// Goes up with every change, for something that draws a load to tell it changed.
    pub fn version(&self) -> u64 {
        lock(&self.shared.inner).version
    }

    /// From the start to now, or to the end once it ended.
    pub fn elapsed(&self) -> Duration {
        let end = lock(&self.shared.inner).ended.unwrap_or_else(Instant::now);
        end.saturating_duration_since(self.shared.created)
    }

    /// Whether it was asked to stop, by [`LoadHandle::cancel`] or by a newer load.
    pub fn is_stop_requested(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire) != STOP_NONE
    }

    /// Asks it to stop. Any thread, any time before it is built.
    ///
    /// Work waiting for a thread never starts. Work running sees it through
    /// `WorkContext::is_cancelled`. A step stage stops before its next step, and a wait for files
    /// ends (a fetch already started finishes into the content store, nothing reads it). The load
    /// ends as [`LoadState::Cancelled`] at the service's next pump, and its `on_finished` hears of
    /// it there. Returns false when it was over already, or already asked to stop.
    pub fn cancel(&self) -> bool {
        self.request_stop(STOP_CANCEL)
    }

    pub(crate) fn supersede(&self) -> bool {
        self.request_stop(STOP_SUPERSEDE)
    }

    fn request_stop(&self, reason: u8) -> bool {
        if self.is_finished() {
            return false;
        }
        if self
            .shared
            .stop
            .compare_exchange(STOP_NONE, reason, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let work = lock(&self.shared.inner).work.clone();
        if let Some(work) = work {
            work.cancel();
        }
        self.bump();
        wake(&self.shared.wake);
        true
    }

    pub(crate) fn stop_reason(&self) -> Option<LoadError> {
        match self.shared.stop.load(Ordering::Acquire) {
            STOP_CANCEL => Some(LoadError::Cancelled),
            STOP_SUPERSEDE => Some(LoadError::Superseded),
            _ => None,
        }
    }

    fn bump(&self) {
        lock(&self.shared.inner).version += 1;
    }

    pub(crate) fn set_state(&self, state: LoadState) {
        let mut inner = lock(&self.shared.inner);
        if inner.state.is_active() && inner.state != state {
            inner.state = state;
            inner.version += 1;
        }
    }

    pub(crate) fn set_stage(&self, title: &str, index: usize) {
        let mut inner = lock(&self.shared.inner);
        inner.stage = title.to_owned();
        inner.stage_index = index;
        inner.message.clear();
        inner.version += 1;
    }

    pub(crate) fn report(&self, progress: f32, indeterminate: bool, message: Option<&str>) {
        let mut inner = lock(&self.shared.inner);
        let progress = progress.clamp(0.0, 1.0);
        // Progress only moves forward, a stage that restarts its own count does not undo the bar
        inner.progress = inner.progress.max(progress);
        inner.indeterminate = indeterminate;
        if let Some(message) = message {
            if inner.message != message {
                message.clone_into(&mut inner.message);
            }
        }
        inner.version += 1;
    }

    pub(crate) fn set_message(&self, message: &str) {
        let mut inner = lock(&self.shared.inner);
        message.clone_into(&mut inner.message);
        inner.version += 1;
    }

    pub(crate) fn set_work(&self, work: Option<Arc<WorkItem>>) {
        lock(&self.shared.inner).work = work;
    }

    /// Ends it. Only the first call counts.
    pub(crate) fn finish(&self, state: LoadState, error: Option<LoadError>) {
        let mut inner = lock(&self.shared.inner);
        // A held scene (Ready) can still be replaced, nothing else that ended can change
        let held_replaced = inner.state == LoadState::Ready && state == LoadState::Superseded;
        if inner.state.is_finished() && !held_replaced {
            return;
        }
        inner.state = state;
        inner.error = error;
        inner.ended = Some(Instant::now());
        inner.indeterminate = false;
        inner.work = None;
        if state.is_success() {
            inner.progress = 1.0;
        }
        inner.version += 1;
    }

    /// A held scene that was taken or activated: Ready becomes Activated.
    pub(crate) fn set_activated(&self) {
        let mut inner = lock(&self.shared.inner);
        if inner.state == LoadState::Ready {
            inner.state = LoadState::Activated;
            inner.version += 1;
        }
    }
}
