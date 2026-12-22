use super::handle::LoadHandle;
use super::plan::LoadPlan;
use super::service::{LoadingService, PumpStatus};
#[cfg(not(target_arch = "wasm32"))]
use crate::WakeHandle;
use crate::scene::Resources;
use crate::{GameEngine, SceneContext};

/// Reaches the [`LoadingService`] from a scene's context, the engine, or the resources, making it
/// on the first use.
///
/// ```ignore
/// fn update(&mut self, ctx: &mut SceneContext<'_>, _dt: f32) {
///     if ctx.input.pressed(Key::Enter) && self.loading.is_none() {
///         self.loading = Some(ctx.load(next_level_plan()));
///     }
/// }
/// ```
pub trait LoadingExt {
    /// The service, a handle to the one in the resources.
    fn loading(&mut self) -> LoadingService;

    /// Starts a load, see [`LoadingService::start`].
    fn load(&mut self, plan: LoadPlan) -> LoadHandle {
        self.loading().start(plan)
    }
}

impl LoadingExt for Resources {
    fn loading(&mut self) -> LoadingService {
        self.get_or_default::<LoadingService>().clone()
    }
}

impl LoadingExt for SceneContext<'_> {
    fn loading(&mut self) -> LoadingService {
        self.resources.loading()
    }
}

impl LoadingExt for GameEngine {
    fn loading(&mut self) -> LoadingService {
        self.resources.loading()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LoadingService {
    /// Wakes the window's event loop through `handle` when work ends on a thread, files arrive or a
    /// load is cancelled, see [`LoadingService::set_waker`]. Not in a browser: there is one thread
    /// there, nothing ends elsewhere, and a service that waits for files asks for a frame every
    /// 50 ms to look at them.
    pub fn wake_with(&self, handle: WakeHandle) {
        self.set_waker(move || handle.wake());
    }
}

/// The engine owner's per-tick call: pumps the engine's [`LoadingService`] with its scene commands and
/// resources. Does nothing (and returns `None`) until something has made the service, so an engine
/// that never loads pays a type lookup.
///
/// ```ignore
/// // GameEngine, once per tick, before scene changes are applied:
/// crate::loading::pump_engine(self);
/// // and once per frame, after the scenes drew, with `frame` the engine's own:
/// if let Some(loading) = self.resources.get::<LoadingService>() {
///     loading.scene_drawn();   // when a scene has drawn
///     loading.draw(&mut self.frame);
/// }
/// ```
pub fn pump_engine(engine: &mut GameEngine) -> Option<PumpStatus> {
    let service = engine.resources.get::<LoadingService>()?.clone();
    #[cfg(not(target_arch = "wasm32"))]
    if !service.has_waker()
        && let Some(handle) = engine.resources.get::<WakeHandle>().cloned()
    {
        service.wake_with(handle);
    }
    Some(service.pump(&mut engine.scenes.commands, &mut engine.resources))
}
