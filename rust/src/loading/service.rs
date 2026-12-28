use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use web_time::Instant;

use super::error::LoadError;
use super::handle::{LoadHandle, LoadState, WakeCell, lock, wake};
use super::plan::{
    Activation, BuildFn, FinishedFn, HeldScene, LoadContext, LoadPlan, LoadSuccess, Payload, Stage,
    StageKind, StepContext, StepFn, StepResult,
};
use super::screen::LoadingScreen;
use super::sunrise::{Says, Showing};
use crate::core::threading::{WorkItem, WorkPump, WorkScheduler};
use crate::scene::Resources;
use crate::{Frame, Scene, SceneCommands};

/// How long one pump spends on step stages when nothing else is said: a quarter of a 60 Hz frame.
const DEFAULT_STEP_BUDGET: Duration = Duration::from_millis(4);
/// How often a window that sleeps between events is woken while a covering load goes, to draw its bar.
const SCREEN_REDRAW: Duration = Duration::from_millis(33);
/// How often one waiting for files looks at them, in case nothing wakes it.
const CONTENT_POLL: Duration = Duration::from_millis(50);

/// What one [`LoadingService::pump`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PumpStatus {
    /// Loads still going.
    pub active: usize,
    /// Loads that ended in this pump, however they ended.
    pub finished: usize,
    /// Whether the engine should draw another frame soon without waiting for input: a step stage has
    /// more to do, or the scheduler has work it ran out of time for. The pump has asked for it
    /// from the commands it was given already, this is for a host that wants to know.
    pub needs_frame: bool,
}

enum Run {
    #[cfg(feature = "assets")]
    Content(crate::assets2d::Preload),
    Background {
        item: Arc<WorkItem>,
        slot: Arc<Mutex<Option<Payload>>>,
    },
    Steps(StepFn),
}

struct Current {
    weight: f32,
    run: Run,
}

enum Poll {
    Pending {
        fraction: Option<f32>,
        message: Option<String>,
    },
    /// Done. What the stage made, `None` for a stage that passes on what it was given.
    Ready(Option<Payload>),
    Failed(LoadError),
}

struct Job {
    handle: LoadHandle,
    stages: VecDeque<Stage>,
    started: usize,
    current: Option<Current>,
    payload: Option<Payload>,
    build: Option<BuildFn>,
    activation: Activation,
    on_finished: Option<FinishedFn>,
    total_weight: f32,
    done_weight: f32,
}

struct Held {
    handle: LoadHandle,
    scene: Box<dyn HeldScene>,
}

struct Core {
    next_id: u64,
    jobs: Vec<Job>,
    /// Every load that is going, in the order they were started, including the one a pump is running.
    registry: Vec<LoadHandle>,
    held: Option<Held>,
    screen: LoadingScreen,
    step_budget: Duration,
    #[cfg(feature = "assets")]
    assets: Option<crate::assets2d::Assets2D>,
    #[cfg(feature = "assets")]
    seen_assets: Option<crate::assets2d::Assets2D>,
}

/// Loads scenes (and anything else) without stopping the frame: files awaited, background and step
/// stages run in order, the scene built on the simulation thread, then handed to the scene manager.
/// The port of what C# does through `SceneManager.SetSceneSafely`/`Preload`, `LoadingScreen` and
/// `WorkScheduler`, with the loading in the open instead of inside a swap.
///
/// A scene starts a load and keeps running, and so does the scene on screen:
///
/// ```ignore
/// let handle = ctx.load(
///     Load::new("level 1")
///         .require(["level1.scene.hor"])
///         .build(|(), cx| Level1::new(cx.assets()))
///         .replace(Some(SceneTransition::fade(0.4)))
///         .on_finished(|result, cx| if let Err(error) = result { /* show it */ }),
/// );
/// // later, from anywhere: handle.progress(), handle.cancel()
/// ```
///
/// A cheap handle to one set of loads (clones share it), made on the simulation thread and kept in the
/// engine's resources: `ctx.loading()` finds or makes it. Handles ([`LoadHandle`]) can go anywhere.
///
/// # Integration (the engine owner)
///
/// * Once per tick, before the scene changes are applied: [`pump_engine(&mut engine)`](super::pump_engine)
///   (or [`LoadingService::pump`] with the engine's `scenes.commands` and `resources`). It runs what
///   waits, builds finished loads and queues their scenes through the commands.
/// * Once per frame, after the scenes drew: [`LoadingService::scene_drawn`] once a scene has drawn,
///   then [`LoadingService::draw`] with the frame, for the loading screen.
/// * Optionally [`LoadingService::set_waker`] with a closure that wakes the event loop, so a
///   window that sleeps hears of work that ended on a thread, and one `show_screen` at start-up.
///
/// The service pumps its own scheduler, once, in [`LoadingService::pump`]. Give it the engine's with
/// [`LoadingService::with_scheduler`] and the host pumps that one instead: nothing is pumped twice.
#[derive(Clone)]
pub struct LoadingService {
    core: Rc<RefCell<Core>>,
    scheduler: Arc<WorkScheduler>,
    pumps_scheduler: bool,
    wake: WakeCell,
}

impl Default for LoadingService {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for LoadingService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadingService")
            .field("active", &self.active_count())
            .finish_non_exhaustive()
    }
}

impl LoadingService {
    /// A service with a scheduler of its own (as many threads at once as there are cores, two to eight,
    /// one run from the pump in a browser).
    pub fn new() -> Self {
        Self::from_scheduler(WorkScheduler::new(0), true)
    }

    /// A service with a scheduler of its own that runs `workers` at once.
    pub fn with_workers(workers: usize) -> Self {
        Self::from_scheduler(WorkScheduler::new(workers), true)
    }

    fn from_scheduler(scheduler: Arc<WorkScheduler>, pumps_scheduler: bool) -> Self {
        Self {
            core: Rc::new(RefCell::new(Core {
                next_id: 0,
                jobs: Vec::new(),
                registry: Vec::new(),
                held: None,
                screen: LoadingScreen::default(),
                step_budget: DEFAULT_STEP_BUDGET,
                #[cfg(feature = "assets")]
                assets: None,
                #[cfg(feature = "assets")]
                seen_assets: None,
            })),
            scheduler,
            pumps_scheduler,
            wake: Arc::new(Mutex::new(None)),
        }
    }

    /// Runs background stages on a scheduler that already exists (the engine's). The host pumps it
    /// then, [`LoadingService::pump`] does not, and [`LoadingService::set_waker`] leaves the scheduler's
    /// own waker alone: pumping it twice, or taking its waker, is what this avoids.
    pub fn with_scheduler(mut self, scheduler: Arc<WorkScheduler>) -> Self {
        self.scheduler = scheduler;
        self.pumps_scheduler = false;
        self
    }

    /// Reads files with this loader, for [`Load::require`](super::Load::require) and the screen's
    /// picture. Without it the one in the resources is used.
    #[cfg(feature = "assets")]
    pub fn with_assets(self, assets: crate::assets2d::Assets2D) -> Self {
        self.core.borrow_mut().assets = Some(assets);
        self
    }

    /// The scheduler background stages run on.
    pub fn scheduler(&self) -> &Arc<WorkScheduler> {
        &self.scheduler
    }

    /// How long one pump spends calling step stages (4 ms at first, at least one call each runs whatever it is).
    pub fn set_step_budget(&self, budget: Duration) {
        self.core.borrow_mut().step_budget = budget;
    }

    pub fn step_budget(&self) -> Duration {
        self.core.borrow().step_budget
    }

    /// Sets what wakes the event loop when something is ready for the next pump: work that ended on
    /// a thread, files that arrived, a load that was cancelled. It is called from any thread, must stay
    /// quick and must not call back into the service. Where the service pumps its own scheduler
    /// the scheduler uses it as well.
    pub fn set_waker(&self, waker: impl Fn() + Send + Sync + 'static) {
        let waker: Arc<dyn Fn() + Send + Sync + 'static> = Arc::new(waker);
        *lock(&self.wake) = Some(waker.clone());
        if self.pumps_scheduler {
            self.scheduler.set_waker(Some(waker));
        }
    }

    /// Takes the waker away.
    pub fn clear_waker(&self) {
        *lock(&self.wake) = None;
        if self.pumps_scheduler {
            self.scheduler.set_waker(None);
        }
    }

    /// Whether a waker is set.
    pub fn has_waker(&self) -> bool {
        lock(&self.wake).is_some()
    }

    /// Starts a load, and returns at once. Every load of the plan's group that is still going is
    /// superseded (it ends as [`LoadState::Superseded`] at the next pump), and a scene one of
    /// them holds is dropped. The first stage starts at the next [`LoadingService::pump`].
    pub fn start(&self, plan: LoadPlan) -> LoadHandle {
        let LoadPlan {
            name,
            group,
            stages,
            build,
            activation,
            on_finished,
            covers_screen,
        } = plan;
        let group = group.unwrap_or_else(|| {
            if matches!(activation, Activation::Hold) {
                "preload".to_owned()
            } else {
                "scene".to_owned()
            }
        });
        let total_weight = stages.iter().map(|stage| stage.weight).sum();
        let replaced;
        let handle;
        {
            let mut core = self.core.borrow_mut();
            core.next_id += 1;
            handle = LoadHandle::new(
                core.next_id,
                name,
                group.clone(),
                covers_screen,
                stages.len(),
                self.wake.clone(),
            );
            for other in core.registry.iter().filter(|other| other.group() == group) {
                other.supersede();
            }
            replaced = match core.held.take() {
                Some(held) if held.handle.group() == group => Some(held),
                other => {
                    core.held = other;
                    None
                }
            };
            core.registry.push(handle.clone());
            core.jobs.push(Job {
                handle: handle.clone(),
                stages: stages.into(),
                started: 0,
                current: None,
                payload: Some(Box::new(()) as Payload),
                build: Some(build),
                activation,
                on_finished,
                total_weight,
                done_weight: 0.0,
            });
        }
        if let Some(held) = replaced {
            held.handle
                .finish(LoadState::Superseded, Some(LoadError::Superseded));
        }
        wake(&self.wake);
        handle
    }

    /// Asks every load that is going to stop.
    pub fn cancel_all(&self) {
        let going: Vec<LoadHandle> = self.core.borrow().registry.clone();
        for handle in going {
            handle.cancel();
        }
    }

    /// The loads that are going, oldest first.
    pub fn active(&self) -> Vec<LoadHandle> {
        self.core.borrow().registry.clone()
    }

    pub fn active_count(&self) -> usize {
        self.core.borrow().registry.len()
    }

    /// Whether any load is going.
    pub fn is_busy(&self) -> bool {
        !self.core.borrow().registry.is_empty()
    }

    /// The newest load that is going.
    pub fn newest(&self) -> Option<LoadHandle> {
        self.core.borrow().registry.last().cloned()
    }

    /// The load that holds a built scene, if one does.
    pub fn held(&self) -> Option<LoadHandle> {
        self.core
            .borrow()
            .held
            .as_ref()
            .map(|held| held.handle.clone())
    }

    /// Takes the scene a [held](super::LoadPlan::hold) load built, to give to the scene manager
    /// yourself (`ctx.go_to(scene)`). `None` if that load does not hold one or it is not an `S`
    /// (a scene of another type stays held).
    pub fn take_held<S: Scene>(&self, handle: &LoadHandle) -> Option<S> {
        let held = {
            let mut core = self.core.borrow_mut();
            let fits = core.held.as_ref().is_some_and(|held| {
                held.handle == *handle && held.scene.scene_type() == std::any::TypeId::of::<S>()
            });
            if !fits {
                return None;
            }
            core.held.take()?
        };
        held.handle.set_activated();
        held.scene.into_any().downcast::<S>().ok().map(|s| *s)
    }

    /// Queue a held scene for isolated initialization and warmup. As with [Self::activate],
    /// Activated means handed to the scene manager. A later preparation failure goes
    /// to `rejected` and leaves the live scene in place. A mismatched type stays held.
    pub fn activate_safely<S: Scene>(
        &self,
        handle: &LoadHandle,
        commands: &mut SceneCommands,
        rejected: impl FnOnce(String) + 'static,
    ) -> bool {
        let Some(scene) = self.take_held::<S>(handle) else {
            return false;
        };
        commands.set_scene_safely(scene, rejected);
        true
    }

    /// Hands the scene a held load built to the scene manager, `how` says as what (not
    /// [`Activation::Hold`]). Whatever else was held is dropped with it.
    /// Returns false if the load holds nothing.
    pub fn activate(
        &self,
        handle: &LoadHandle,
        how: Activation,
        commands: &mut SceneCommands,
    ) -> bool {
        if matches!(how, Activation::Hold) {
            return false;
        }
        let held = {
            let mut core = self.core.borrow_mut();
            if core.held.as_ref().is_none_or(|held| held.handle != *handle) {
                return false;
            }
            core.held.take()
        };
        let Some(held) = held else { return false };
        held.handle.set_activated();
        held.scene.activate(how, commands);
        true
    }

    /// Drops the scene a load holds, the load ends as superseded. Returns whether it held one.
    pub fn discard(&self, handle: &LoadHandle) -> bool {
        let held = {
            let mut core = self.core.borrow_mut();
            if core.held.as_ref().is_none_or(|held| held.handle != *handle) {
                return false;
            }
            core.held.take()
        };
        if let Some(held) = held {
            held.handle
                .finish(LoadState::Superseded, Some(LoadError::Superseded));
        }
        true
    }

    fn retire_held(&self) {
        let held = self.core.borrow_mut().held.take();
        if let Some(held) = held {
            held.handle
                .finish(LoadState::Superseded, Some(LoadError::Superseded));
        }
    }

    /// The loader to read files with, the one the service was given or the one in `resources`.
    #[cfg(feature = "assets")]
    pub(crate) fn assets_in(&self, resources: &Resources) -> Option<crate::assets2d::Assets2D> {
        self.core
            .borrow()
            .assets
            .clone()
            .or_else(|| resources.get::<crate::assets2d::Assets2D>().cloned())
    }

    /// The simulation thread's call, once per tick (or per frame, in an application): runs what is
    /// waiting, builds the loads whose stages are done and gives their scenes to `commands`, tells
    /// `on_finished` callbacks, and asks `commands` for the frames it needs.
    ///
    /// Nothing in it blocks except the closures the loads brought. Step stages get
    /// [`LoadingService::step_budget`] between them, a build runs whole.
    pub fn pump(&self, commands: &mut SceneCommands, resources: &mut Resources) -> PumpStatus {
        let mut status = PumpStatus::default();
        let budget = {
            let mut core = self.core.borrow_mut();
            #[cfg(feature = "assets")]
            {
                core.seen_assets = resources.get::<crate::assets2d::Assets2D>().cloned();
            }
            core.step_budget
        };
        if self.pumps_scheduler {
            // Runs the callbacks of work that ended, and where there are no threads the work itself
            if self.scheduler.pump_budgeted(budget).more_pending() {
                status.needs_frame = true;
            }
        }

        let deadline = Instant::now() + budget;
        let ids: Vec<u64> = self
            .core
            .borrow()
            .jobs
            .iter()
            .map(|job| job.handle.id())
            .collect();
        let mut waiting_for_files = false;
        for id in ids {
            let taken = {
                let mut core = self.core.borrow_mut();
                core.jobs
                    .iter()
                    .position(|job| job.handle.id() == id)
                    .map(|index| (index, core.jobs.remove(index)))
            };
            let Some((index, job)) = taken else { continue };
            match self.advance(job, commands, resources, deadline) {
                Some(job) => {
                    match job.current.as_ref().map(|current| &current.run) {
                        Some(Run::Steps(_)) => status.needs_frame = true,
                        #[cfg(feature = "assets")]
                        Some(Run::Content(_)) => waiting_for_files = true,
                        _ => {}
                    }
                    let mut core = self.core.borrow_mut();
                    let at = index.min(core.jobs.len());
                    core.jobs.insert(at, job);
                }
                None => status.finished += 1,
            }
        }

        let (active, covering) = {
            let core = self.core.borrow();
            (
                core.registry.len(),
                core.registry
                    .iter()
                    .any(|handle| handle.covers_screen() && handle.is_active()),
            )
        };
        status.active = active;
        if status.needs_frame {
            commands.request_redraw();
        }
        if covering {
            commands.request_redraw_after(SCREEN_REDRAW);
        } else if waiting_for_files {
            commands.request_redraw_after(CONTENT_POLL);
        }
        status
    }

    /// Runs one job as far as it goes without waiting. `None` when it ended.
    fn advance(
        &self,
        mut job: Job,
        commands: &mut SceneCommands,
        resources: &mut Resources,
        deadline: Instant,
    ) -> Option<Job> {
        loop {
            if let Some(stop) = job.handle.stop_reason() {
                self.end(job, Err(stop), commands, resources);
                return None;
            }
            let Some(mut current) = job.current.take() else {
                match job.stages.pop_front() {
                    Some(stage) => match self.begin_stage(&mut job, stage) {
                        Ok(current) => job.current = Some(current),
                        Err(error) => {
                            self.end(job, Err(error), commands, resources);
                            return None;
                        }
                    },
                    None => {
                        let result = self.run_build(&mut job, commands, resources);
                        self.end(job, result, commands, resources);
                        return None;
                    }
                }
                continue;
            };
            let handle = job.handle.clone();
            match self.poll_stage(&handle, &mut job.payload, &mut current, resources, deadline) {
                Poll::Pending { fraction, message } => {
                    self.report(&job, current.weight, fraction, message.as_deref());
                    job.current = Some(current);
                    // Asked to stop meanwhile: end it now, not a frame later
                    if job.handle.is_stop_requested() {
                        continue;
                    }
                    return Some(job);
                }
                Poll::Ready(made) => {
                    job.done_weight += current.weight;
                    if let Some(made) = made {
                        job.payload = Some(made);
                    }
                    let total = job.total_weight;
                    let overall = if total > 0.0 {
                        job.done_weight / total
                    } else {
                        0.0
                    };
                    job.handle.report(overall, false, None);
                }
                Poll::Failed(error) => {
                    self.end(job, Err(error), commands, resources);
                    return None;
                }
            }
        }
    }

    fn report(&self, job: &Job, weight: f32, fraction: Option<f32>, message: Option<&str>) {
        let overall = if job.total_weight > 0.0 {
            ((job.done_weight + weight * fraction.unwrap_or(0.0).clamp(0.0, 1.0))
                / job.total_weight)
                .min(1.0)
        } else {
            0.0
        };
        job.handle.report(overall, fraction.is_none(), message);
    }

    fn begin_stage(&self, job: &mut Job, stage: Stage) -> Result<Current, LoadError> {
        job.started += 1;
        let Stage {
            title,
            weight,
            kind,
        } = stage;
        job.handle.set_stage(&title, job.started);
        let run = match kind {
            #[cfg(feature = "assets")]
            StageKind::Content { paths, fetch } => {
                job.handle.set_state(LoadState::Fetching);
                let preload = match fetch {
                    Some(source) => {
                        let cell = self.wake.clone();
                        crate::assets2d::Preload::fetch(&source, paths, move |_report| wake(&cell))
                    }
                    None => crate::assets2d::Preload::new(paths),
                };
                Run::Content(preload)
            }
            StageKind::Background(work) => {
                job.handle.set_state(LoadState::Working);
                let Some(work) = work else {
                    return Err(LoadError::work("a background stage was started twice"));
                };
                let Some(payload) = job.payload.take() else {
                    return Err(LoadError::work("a background stage received no input"));
                };
                let slot: Arc<Mutex<Option<Payload>>> = Arc::new(Mutex::new(None));
                let out = slot.clone();
                let key = format!("horizon.loading/{}/{}", job.handle.id(), job.started);
                let item = self.scheduler.start(
                    key,
                    format!("{}: {}", job.handle.name(), title),
                    move |cx| {
                        let made = work(payload, &cx)?;
                        *lock(&out) = Some(made);
                        Ok(())
                    },
                    // Queues a callback for the scheduler's pump, which is what has it wake the host
                    Some(Box::new(|_| {})),
                    true,
                );
                job.handle.set_work(Some(item.clone()));
                // A stop that came in before the work was known to the handle
                if job.handle.is_stop_requested() {
                    item.cancel();
                }
                Run::Background { item, slot }
            }
            StageKind::Steps(step) => {
                job.handle.set_state(LoadState::Working);
                Run::Steps(step)
            }
        };
        Ok(Current { weight, run })
    }

    fn poll_stage(
        &self,
        handle: &LoadHandle,
        payload: &mut Option<Payload>,
        current: &mut Current,
        resources: &mut Resources,
        deadline: Instant,
    ) -> Poll {
        match &mut current.run {
            #[cfg(feature = "assets")]
            Run::Content(preload) => {
                let Some(assets) = self.assets_in(resources) else {
                    return Poll::Failed(LoadError::work(
                        "waiting for files requires Assets2D in the service or the resources",
                    ));
                };
                let progress = preload.poll(&assets);
                if !progress.is_complete() {
                    return Poll::Pending {
                        fraction: Some(progress.fraction()),
                        message: Some(format!(
                            "{} of {} files",
                            progress.total - progress.pending,
                            progress.total
                        )),
                    };
                }
                if progress.failed.is_empty() && progress.missing.is_empty() {
                    Poll::Ready(None)
                } else {
                    Poll::Failed(LoadError::Content {
                        failed: progress.failed,
                        missing: progress.missing,
                    })
                }
            }
            Run::Background { item, slot } => {
                use crate::core::threading::WorkState;
                if item.is_active() {
                    let message = item.message();
                    return Poll::Pending {
                        fraction: item.progress(),
                        message: (!message.is_empty()).then_some(message),
                    };
                }
                match item.state() {
                    WorkState::Succeeded => match lock(slot).take() {
                        Some(made) => Poll::Ready(Some(made)),
                        None => Poll::Failed(LoadError::work("a background stage returned nothing")),
                    },
                    WorkState::Cancelled => {
                        Poll::Failed(handle.stop_reason().unwrap_or(LoadError::Cancelled))
                    }
                    WorkState::Failed => Poll::Failed(LoadError::Work(
                        item.error().unwrap_or_else(|| "failed".to_owned()),
                    )),
                    WorkState::Waiting | WorkState::Running => Poll::Pending {
                        fraction: item.progress(),
                        message: None,
                    },
                }
            }
            Run::Steps(step) => {
                let mut cx = StepContext::new(resources, self, handle, deadline);
                let mut fraction = None;
                loop {
                    // A step that panics fails its load: the job is out of the list while it runs,
                    // so a panic that got out would leave a load that never ends
                    let called = catch_unwind(AssertUnwindSafe(|| step(payload.take(), &mut cx)));
                    let result = match called {
                        Ok(result) => result,
                        Err(panic) => {
                            return Poll::Failed(LoadError::work(format!(
                                "a load step panicked: {}",
                                panic_message(panic)
                            )));
                        }
                    };
                    match result {
                        Err(error) => return Poll::Failed(error),
                        Ok(StepResult::Done(made)) => return Poll::Ready(Some(made)),
                        Ok(StepResult::More(reported)) => {
                            fraction = reported.or(fraction);
                            if handle.is_stop_requested() || Instant::now() >= deadline {
                                return Poll::Pending {
                                    fraction,
                                    message: None,
                                };
                            }
                        }
                    }
                }
            }
        }
    }

    /// Builds the scene and gives it away. Simulation thread, whole.
    fn run_build(
        &self,
        job: &mut Job,
        commands: &mut SceneCommands,
        resources: &mut Resources,
    ) -> Result<LoadSuccess, LoadError> {
        let handle = job.handle.clone();
        handle.set_state(LoadState::Building);
        let Some(build) = job.build.take() else {
            return Err(LoadError::build("the scene was built twice"));
        };
        let payload = job.payload.take();
        let built = {
            let mut cx = LoadContext {
                commands: &mut *commands,
                resources: &mut *resources,
                service: self,
                handle: &handle,
            };
            catch_unwind(AssertUnwindSafe(|| build(payload, &mut cx)))
        };
        let built = match built {
            Ok(result) => result?,
            Err(panic) => {
                return Err(LoadError::Build(format!(
                    "the scene build panicked: {}",
                    panic_message(panic)
                )));
            }
        };
        // Replaced while it was being built: the scene is dropped, never queued
        if let Some(stop) = handle.stop_reason() {
            return Err(stop);
        }
        let Some(scene) = built else {
            return Ok(LoadSuccess::Completed);
        };
        match job.activation {
            Activation::Hold => {
                let previous = self.core.borrow_mut().held.replace(Held { handle, scene });
                if let Some(previous) = previous {
                    previous
                        .handle
                        .finish(LoadState::Superseded, Some(LoadError::Superseded));
                }
                Ok(LoadSuccess::Held)
            }
            how => {
                // A scene that is not the held one lets go of it
                self.retire_held();
                scene.activate(how, commands);
                Ok(LoadSuccess::Activated)
            }
        }
    }

    fn end(
        &self,
        mut job: Job,
        result: Result<LoadSuccess, LoadError>,
        commands: &mut SceneCommands,
        resources: &mut Resources,
    ) {
        let (state, error) = match &result {
            Ok(LoadSuccess::Activated) => (LoadState::Activated, None),
            Ok(LoadSuccess::Held) => (LoadState::Ready, None),
            Ok(LoadSuccess::Completed) => (LoadState::Completed, None),
            Err(LoadError::Cancelled) => (LoadState::Cancelled, Some(LoadError::Cancelled)),
            Err(LoadError::Superseded) => (LoadState::Superseded, Some(LoadError::Superseded)),
            Err(error) => (LoadState::Failed, Some(error.clone())),
        };
        let handle = job.handle.clone();
        // If stopping, cancel any in-flight background work so it does not keep running.
        if matches!(state, LoadState::Cancelled | LoadState::Superseded) {
            if let Some(Current { run: Run::Background { item, .. }, .. }) = job.current.as_ref() {
                item.cancel();
            }
        }
        handle.finish(state, error);
        self.core
            .borrow_mut()
            .registry
            .retain(|going| *going != handle);
        // What the stages still held goes now, not with the callback
        job.current = None;
        job.stages.clear();
        job.payload = None;
        if let Some(callback) = job.on_finished.take() {
            let mut cx = LoadContext {
                commands,
                resources,
                service: self,
                handle: &handle,
            };
            callback(&result, &mut cx);
        }
    }

    /// Configures or reads the loading screen.
    pub fn configure_screen<R>(&self, configure: impl FnOnce(&mut LoadingScreen) -> R) -> R {
        configure(&mut self.core.borrow_mut().screen)
    }

    /// Puts the loading screen up, as the window opens. It stays until [`LoadingService::scene_drawn`].
    pub fn show_screen(&self) {
        self.core.borrow_mut().screen.show();
    }

    /// The first scene has drawn: the boot screen comes down (C# `LoadingScreen.IsUp`). Call it after
    /// the frame's scenes drew and before [`LoadingService::draw`], so the frame that has the scene
    /// in it does not have the screen over it. A covering load puts the screen back while it goes.
    pub fn scene_drawn(&self) {
        self.core.borrow_mut().screen.hide();
    }

    /// Whether [`LoadingService::draw`] would draw: the boot screen is up or a covering load goes.
    pub fn screen_visible(&self) -> bool {
        let core = self.core.borrow();
        core.screen.enabled
            && (core.screen.is_up()
                || core
                    .registry
                    .iter()
                    .any(|handle| handle.covers_screen() && handle.is_active()))
    }

    /// Draws the loading screen over the frame's screen-space canvas when it is up (see
    /// [`LoadingService::screen_visible`]), with the progress of the newest covering load. Returns whether it drew.
    /// Render thread, after the scenes drew.
    pub fn draw(&self, frame: &mut Frame) -> bool {
        let share = {
            let core = self.core.borrow();
            let covering = core.registry.iter().rev().find(|handle| handle.covers_screen() && handle.is_active());
            if !core.screen.is_up() && covering.is_none() {
                return false;
            }
            covering.map(LoadHandle::progress)
        };
        let numbers = share.map_or(String::new(), |share| format!("{} %", (share * 100.0) as u32));
        let says = Says { step: "Loading", numbers };
        self.draw_showing(frame, &Showing { name: "", says: &says, share: share.unwrap_or(0.0), is_up: true, opacity: 1.0 })
    }

    /// Draws it with what somebody else has to say. Nothing, if the game wants none.
    pub(crate) fn draw_showing(&self, frame: &mut Frame, showing: &Showing<'_>) -> bool {
        let mut core = self.core.borrow_mut();
        #[cfg(feature = "assets")]
        {
            let assets = core.assets.clone().or_else(|| core.seen_assets.clone());
            core.screen.draw(frame, showing, assets.as_ref())
        }
        #[cfg(not(feature = "assets"))]
        core.screen.draw(frame, showing)
    }
}

fn panic_message(panic: Box<dyn Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "no message".to_owned()
    }
}
