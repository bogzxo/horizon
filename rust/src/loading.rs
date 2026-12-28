//! Scene loading, preloading, cancellation and the loading screen: the port of C# `SceneManager`'s
//! safe set and `Preload`, `LoadingScreen`, and the part of `WorkScheduler` a load needs.
//!
//! A [`LoadingService`] (made on first use, `ctx.loading()`, kept in the resources) runs
//! [`Load`]s. A load is stages in order, each given what the one before made: files to wait for
//! ([`Load::require`], [`Load::fetch`], the browser's way in), background work
//! ([`Load::background`], off the simulation thread where there are threads), and piece-at-a-time
//! work on the simulation thread ([`Load::steps`], what a browser or the GPU needs). The last step
//! builds the scene ([`Load::build`]) and the service gives it to the scene manager as a replacement,
//! a push or a reset, or holds it for later ([`LoadPlan::hold`]). Nothing blocks a frame, and the scene
//! on screen runs on while its replacement loads.
//!
//! * **Progress** is real, from the work: the finished stages, weighted ([`Load::weight`]), plus what the
//!   running stage reports ([`LoadHandle::progress`], [`LoadHandle::is_indeterminate`]). Nothing is estimated.
//! * **Cancellation** is explicit ([`LoadHandle::cancel`], [`LoadingService::cancel_all`]) and cooperative:
//!   waiting work never starts, running work sees `is_cancelled`.
//! * **Supersession**: a newer load of the same group replaces the older (a scene change replaces a scene
//!   change, a preload a preload), including the scene one holds.
//! * **Failure** never touches the scene on screen: the load ends [`LoadState::Failed`] with its
//!   [`LoadError`], and its [`on_finished`](LoadPlan::on_finished) hears of it on the simulation thread.
//! * **Wasm**: no thread is spawned. Background closures run from the scheduler's pump a whole closure at a
//!   time on the simulation thread, step stages in slices of [`LoadingService::step_budget`], files come
//!   through the content source's fetch. Time is `web_time`.
//!
//! # Differences from the C# engine
//!
//! Deliberate, none is a measured speedup.
//!
//! - C# sets a scene up (`Initialize`, assets, warm-up draws) inside the swap, on the render thread, with
//!   the simulation standing still. Here the loading is in the open and everything that can be slow or
//!   fail is before the swap, in stages and the build. The scene's own `initialize` still runs
//!   when the scene manager makes it current, it cannot fail the load, and there are no warm-up draws
//!   (the pipeline's shaders are compiled at start-up).
//! - Files are waited for by name before the build, so a missing or failed file is a [`LoadError::Content`]
//!   naming it, not an exception in the middle of `Initialize`.
//! - `Preload` keeps one scene like C# and drops it when another group's scene is activated or a newer
//!   preload comes, but the scene is *taken* ([`LoadingService::take_held`]) or activated
//!   ([`LoadingService::activate`]) by the caller. A persistent scene is not special here: the engine
//!   retires it when it is left.
//! - The boot loading screen draws into the frame's screen canvas over the scene instead of before the
//!   engine is made, so it needs a frame to show. It has the mark of Horizon, which is drawn and no file, unless the game brings an
//!   image of its own, which is read through [`Assets2D`](crate::assets2d::Assets2D) (PNG, JPEG, the first frame of Aseprite). It also
//!   shows how far the load is that it covers. A missing image is the color alone and says so in
//!   [`LoadingScreen::picture_status`], nothing is logged.
//! - No cache of the decoded first frame on disk (C# keeps one next to the shader cache).
//!
//! # Integration
//!
//! The engine owner calls [`pump_engine`] once per tick before scene changes are applied, and
//! per frame `LoadingService::scene_drawn` (after a scene drew) then `LoadingService::draw`. See
//! [`LoadingService`].

mod error;
mod ext;
mod handle;
mod plan;
#[cfg(feature = "nanite")]
pub(crate) mod progress;
mod screen;
mod service;
pub(crate) mod sunrise;

pub use error::LoadError;
pub use ext::{LoadingExt, pump_engine};
pub use handle::{LoadHandle, LoadState};
pub use plan::{Activation, Load, LoadContext, LoadPlan, LoadSuccess, Step, StepContext};
pub use screen::{LoadingScreen, PictureStatus};
pub use service::{LoadingService, PumpStatus};
