use std::any::Any;
use std::marker::PhantomData;
use std::time::Duration;

use web_time::Instant;

use super::error::LoadError;
use super::handle::LoadHandle;
use super::service::LoadingService;
use crate::core::threading::{WorkContext, WorkError};
use crate::scene::Resources;
use crate::{Scene, SceneBelow, SceneCommands, SceneTransition};

pub(crate) type Payload = Box<dyn Any + Send>;
pub(crate) type BackgroundFn =
    Box<dyn FnOnce(Payload, &WorkContext) -> Result<Payload, WorkError> + Send>;
pub(crate) type StepFn =
    Box<dyn FnMut(Option<Payload>, &mut StepContext<'_>) -> Result<StepResult, LoadError>>;
pub(crate) type BuildFn =
    Box<dyn FnOnce(Option<Payload>, &mut LoadContext<'_>) -> Result<Built, LoadError>>;
pub(crate) type FinishedFn = Box<dyn FnOnce(&Result<LoadSuccess, LoadError>, &mut LoadContext<'_>)>;

pub(crate) enum StepResult {
    More(Option<f32>),
    Done(Payload),
}

pub(crate) enum StageKind {
    #[cfg(feature = "assets")]
    Content {
        paths: Vec<String>,
        fetch: Option<crate::content::FetchSource>,
    },
    Background(Option<BackgroundFn>),
    Steps(StepFn),
}

pub(crate) struct Stage {
    pub(crate) title: String,
    pub(crate) weight: f32,
    pub(crate) kind: StageKind,
}

/// What one call of a step stage's closure says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// More to do. The fraction of the stage that is done, if the stage knows. The closure is called
    /// again in the same pump while its time budget lasts, and in the next one after.
    More(Option<f32>),
    /// The stage is done.
    Done,
}

/// What a step stage's closure is given each call.
pub struct StepContext<'a> {
    /// What is shared across scene changes, on the simulation thread.
    pub resources: &'a mut Resources,
    /// The service running the load, to start other loads from.
    pub service: &'a LoadingService,
    /// The load the stage belongs to.
    pub handle: &'a LoadHandle,
    deadline: Instant,
}

impl<'a> StepContext<'a> {
    pub(crate) fn new(
        resources: &'a mut Resources,
        service: &'a LoadingService,
        handle: &'a LoadHandle,
        deadline: Instant,
    ) -> Self {
        Self {
            resources,
            service,
            handle,
            deadline,
        }
    }

    /// What is left of this pump's time for steps. A closure that does one small piece per call
    /// can ignore it, [`LoadingService`] stops calling when it is spent.
    pub fn time_left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub fn out_of_time(&self) -> bool {
        self.time_left().is_zero()
    }

    /// Whether the load was cancelled or superseded. It is looked at between calls as well.
    pub fn is_cancelled(&self) -> bool {
        self.handle.is_stop_requested()
    }

    /// What it is doing now, for whoever shows the load.
    pub fn say(&self, message: &str) {
        self.handle.set_message(message);
    }
}

/// What a build closure and an `on_finished` callback are given: the simulation thread's view of the
/// engine, with the load they belong to.
pub struct LoadContext<'a> {
    /// The scene changes. A build closure must not queue any itself, the load does it.
    pub commands: &'a mut SceneCommands,
    /// What is shared across scene changes.
    pub resources: &'a mut Resources,
    /// The service running the load, to start other loads from.
    pub service: &'a LoadingService,
    /// The load.
    pub handle: &'a LoadHandle,
}

#[cfg(feature = "assets")]
impl LoadContext<'_> {
    /// The asset loader: the one the service was given, or the one in the resources.
    pub fn assets(&self) -> Option<crate::assets2d::Assets2D> {
        self.service.assets_in(self.resources)
    }
}

/// How a load that made a scene gives it to the scene manager.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Activation {
    /// Takes over from the scene on screen, through the transition if there is one.
    Replace(Option<SceneTransition>),
    /// Goes on top of the scene on screen, which stays underneath as `below` says.
    Push {
        below: SceneBelow,
        transition: Option<SceneTransition>,
    },
    /// Takes over from the scene on screen and every one underneath it.
    Reset,
    /// Is kept, built and ready, for [`LoadingService::take_held`] or
    /// [`LoadingService::activate`]. The C# `Preload`: one is kept at a time.
    Hold,
}

/// How a load that did not fail, cancel or get superseded ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadSuccess {
    /// Its scene was queued with the scene manager, which swaps to it at its next change.
    Activated,
    /// Its scene was built and is held.
    Held,
    /// It made no scene ([`Load::complete`]) and its closure ran.
    Completed,
}

pub(crate) trait HeldScene {
    fn activate(self: Box<Self>, how: Activation, commands: &mut SceneCommands);
    fn scene_type(&self) -> std::any::TypeId;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

struct Holder<S: Scene>(S);

impl<S: Scene> HeldScene for Holder<S> {
    fn activate(self: Box<Self>, how: Activation, commands: &mut SceneCommands) {
        let scene = self.0;
        match how {
            Activation::Replace(transition) => commands.replace(scene, transition),
            Activation::Push { below, transition } => commands.push_with(scene, below, transition),
            Activation::Reset => commands.reset_to(scene),
            // A held scene stays where it is, it was not asked to go anywhere
            Activation::Hold => {}
        }
    }

    fn scene_type(&self) -> std::any::TypeId {
        std::any::TypeId::of::<S>()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        Box::new(self.0)
    }
}

pub(crate) type Built = Option<Box<dyn HeldScene>>;

/// A load being put together: named stages that run in order, each handing what it made to the
/// next, ending in the build of a scene on the simulation thread.
///
/// ```ignore
/// let plan = Load::new("level 1")
///     .fetch(source, ["level1.scene.hor", "tiles.png"])         // a browser fetches, native has them
///     .background("decode", |_, cx| {                            // off the simulation thread
///         cx.report(0.5, Some("tiles"));
///         Ok(decode_tiles()?)
///     })
///     .build(|tiles, cx| Ok(Level1::new(tiles, cx.assets())))   // the scene, on the simulation thread
///     .replace(Some(SceneTransition::fade(0.4)));
/// let handle = ctx.load(plan);
/// ```
///
/// `T` is what the stage run last made, and what the next stage or the build is given.
///
/// Background stages run on the [`WorkScheduler`](crate::core::threading::WorkScheduler)'s threads.
/// Where there are none (a browser) they run from the scheduler's pump on the simulation thread, a
/// whole closure at a time: a stage that takes long there should be a [`Load::steps`] stage, which
/// does a piece a call and so keeps frames coming.
pub struct Load<T = ()> {
    name: String,
    stages: Vec<Stage>,
    _payload: PhantomData<fn() -> T>,
}

impl Load<()> {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            stages: Vec::new(),
            _payload: PhantomData,
        }
    }
}

impl<T: Send + 'static> Load<T> {
    fn retype<U>(self) -> Load<U> {
        Load {
            name: self.name,
            stages: self.stages,
            _payload: PhantomData,
        }
    }

    /// Waits for files that something else is fetching (or that the source has already). The
    /// stage ends when none of them is pending, and fails if one failed or is missing. Its
    /// progress is the files that have settled. Needs an
    /// [`Assets2D`](crate::assets2d::Assets2D), the service's or the one in the resources.
    #[cfg(feature = "assets")]
    pub fn require(mut self, paths: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.stages.push(Stage {
            title: "content".into(),
            weight: 1.0,
            kind: StageKind::Content {
                paths: paths.into_iter().map(Into::into).collect(),
                fetch: None,
            },
        });
        self
    }

    /// Starts fetching files into `source` (when the stage is reached, not before) and waits for
    /// them, as [`Load::require`] does.
    #[cfg(feature = "assets")]
    pub fn fetch(
        mut self,
        source: crate::content::FetchSource,
        paths: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.stages.push(Stage {
            title: "fetch".into(),
            weight: 1.0,
            kind: StageKind::Content {
                paths: paths.into_iter().map(Into::into).collect(),
                fetch: Some(source),
            },
        });
        self
    }

    /// A stage that runs off the simulation thread (see the type's notes for the browser). It is
    /// given what the stage before made, and reports how far it is through the [`WorkContext`].
    /// It should look at `is_cancelled` between pieces. A panic is a failed load, not a crash.
    pub fn background<U: Send + 'static>(
        mut self,
        title: impl Into<String>,
        work: impl FnOnce(T, &WorkContext) -> Result<U, WorkError> + Send + 'static,
    ) -> Load<U> {
        let erased: BackgroundFn = Box::new(move |payload, cx| {
            let Ok(value) = payload.downcast::<T>() else {
                return Err(WorkError::Message(
                    "a stage was given something else than the stage before made".into(),
                ));
            };
            work(*value, cx).map(|made| Box::new(made) as Payload)
        });
        self.stages.push(Stage {
            title: title.into(),
            weight: 1.0,
            kind: StageKind::Background(Some(erased)),
        });
        self.retype()
    }

    /// A stage that runs on the simulation thread a piece at a time, for what has to be there
    /// (GPU uploads, anything built from the resources) or has no thread to go to (a browser). `init`
    /// gets what the stage before made and makes the stage's state, `step` is called with it
    /// until it says [`Step::Done`] (as often as one pump's budget allows, see
    /// [`LoadingService::set_step_budget`]), then `finish` turns the state into what the next stage
    /// is given. Each [`Step::More`] fraction is real progress, what you do not know you leave `None`.
    pub fn steps<S: 'static, U: Send + 'static>(
        mut self,
        title: impl Into<String>,
        init: impl FnOnce(T) -> S + 'static,
        mut step: impl FnMut(&mut S, &mut StepContext<'_>) -> Result<Step, LoadError> + 'static,
        finish: impl FnOnce(S) -> U + 'static,
    ) -> Load<U> {
        let mut init = Some(init);
        let mut finish = Some(finish);
        let mut state: Option<S> = None;
        let erased: StepFn = Box::new(move |payload, cx| {
            if state.is_none() {
                let (Some(init), Some(payload)) = (init.take(), payload) else {
                    return Err(LoadError::work("a step stage was started twice"));
                };
                let Ok(value) = payload.downcast::<T>() else {
                    return Err(LoadError::work(
                        "a stage was given something else than the stage before made",
                    ));
                };
                state = Some(init(*value));
            }
            let Some(current) = state.as_mut() else {
                return Err(LoadError::work("a step stage ran after it was done"));
            };
            match step(current, cx)? {
                Step::More(fraction) => Ok(StepResult::More(fraction)),
                Step::Done => {
                    let (Some(done), Some(finish)) = (state.take(), finish.take()) else {
                        return Err(LoadError::work("a step stage ended twice"));
                    };
                    Ok(StepResult::Done(Box::new(finish(done)) as Payload))
                }
            }
        });
        self.stages.push(Stage {
            title: title.into(),
            weight: 1.0,
            kind: StageKind::Steps(erased),
        });
        self.retype()
    }

    /// Sets how much of the bar the last stage added is worth next to the others, 1 unless said.
    /// A stage that is half the load can say so. Ignored for what is not a positive number.
    pub fn weight(mut self, weight: f32) -> Self {
        if let Some(stage) = self.stages.last_mut()
            && weight.is_finite()
            && weight > 0.0
        {
            stage.weight = weight;
        }
        self
    }

    /// Ends with a scene, built on the simulation thread from what the stages made. A build that
    /// returns an error (or panics) fails the load, nothing is queued, the scene on screen carries on.
    ///
    /// The scene's own `initialize` still runs when the scene manager makes it current: everything
    /// that can fail or take long belongs in the build or the stages before it.
    /// For fallible initialization, hold this plan and use [super::LoadingService::activate_safely].
    pub fn build<S: Scene>(
        self,
        build: impl FnOnce(T, &mut LoadContext<'_>) -> Result<S, LoadError> + 'static,
    ) -> LoadPlan {
        let erased: BuildFn = Box::new(move |payload, cx| {
            let Some(Ok(value)) = payload.map(|p| p.downcast::<T>()) else {
                return Err(LoadError::build(
                    "the build was given something else than the last stage made",
                ));
            };
            let scene = build(*value, cx)?;
            Ok(Some(Box::new(Holder(scene)) as Box<dyn HeldScene>))
        });
        self.finish(erased, Activation::Replace(None))
    }

    /// Ends with no scene: what the stages made goes to `done`, on the simulation thread. For a
    /// preload of assets, or any work whose result goes into the resources.
    pub fn complete(
        self,
        done: impl FnOnce(T, &mut LoadContext<'_>) -> Result<(), LoadError> + 'static,
    ) -> LoadPlan {
        let erased: BuildFn = Box::new(move |payload, cx| {
            let Some(Ok(value)) = payload.map(|p| p.downcast::<T>()) else {
                return Err(LoadError::build(
                    "the load was given something else than the last stage made",
                ));
            };
            done(*value, cx)?;
            Ok(None)
        });
        // Its own group: a load that makes no scene must not replace the scene changes
        let group = format!("work:{}", self.name);
        let mut plan = self.finish(erased, Activation::Hold);
        plan.group = Some(group);
        plan
    }

    fn finish(self, build: BuildFn, activation: Activation) -> LoadPlan {
        LoadPlan {
            name: self.name,
            group: None,
            stages: self.stages,
            build,
            activation,
            on_finished: None,
            covers_screen: false,
        }
    }
}

/// A load ready to be started with [`LoadingService::start`] (or `ctx.load(plan)`).
pub struct LoadPlan {
    pub(crate) name: String,
    pub(crate) group: Option<String>,
    pub(crate) stages: Vec<Stage>,
    pub(crate) build: BuildFn,
    pub(crate) activation: Activation,
    pub(crate) on_finished: Option<FinishedFn>,
    pub(crate) covers_screen: bool,
}

impl LoadPlan {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The group whose other loads this one replaces. Starting a load supersedes every load of its
    /// group that is still going, and drops the scene one of them holds. `"scene"` unless it
    /// holds its scene (`"preload"`), so scene changes replace scene changes and a preload
    /// replaces the preload, as in C#.
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Takes over from the scene on screen through `transition` (a hard cut for `None`). The default.
    pub fn replace(mut self, transition: Option<SceneTransition>) -> Self {
        self.activation = Activation::Replace(transition);
        self
    }

    /// Goes on top of the scene on screen.
    pub fn push(mut self, below: SceneBelow, transition: Option<SceneTransition>) -> Self {
        self.activation = Activation::Push { below, transition };
        self
    }

    /// Takes over from every scene.
    pub fn reset(mut self) -> Self {
        self.activation = Activation::Reset;
        self
    }

    /// Builds the scene and keeps it, for later (the C# `Preload`).
    pub fn hold(mut self) -> Self {
        self.activation = Activation::Hold;
        self
    }

    /// Whether the loading screen covers the window while it goes: for the first scene of a game,
    /// or a change that leaves nothing worth looking at in the meantime.
    pub fn cover_screen(mut self, yes: bool) -> Self {
        self.covers_screen = yes;
        self
    }

    /// Called once on the simulation thread when the load is over, whichever way it ended: with
    /// the error for a failure, a cancel or a replacement, so the scene that asked can show it,
    /// retry or go somewhere else (the C# `onPreparationFailed`). It can start loads.
    pub fn on_finished(
        mut self,
        callback: impl FnOnce(&Result<LoadSuccess, LoadError>, &mut LoadContext<'_>) + 'static,
    ) -> Self {
        self.on_finished = Some(Box::new(callback));
        self
    }
}
