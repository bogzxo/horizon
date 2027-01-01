//! A graphics menu for 2D games: the display and the render scale, staged until applied.
//!
//! Port of the 2D half of C# `Horizon.UI.Components.GraphicsMenu`, `Horizon.Graphics.Settings.GraphicsSettings` and
//! `RenderScalePreferences` (finding `F-GRAPHICS-MENU`, see `docs/coverage/spatial-scaling.md`). The portable spatial
//! choices include CAS, GSR 1 and FSR 1.
//!
//! - [`model`] is the portable part: [`Setting`], [`Preset`] and [`Settings`], with the staged value, what is
//!   running, the reason a row can't change, presets and the `id=value;` text form. No window, no device.
//! - [`rows`] gives the rows of a 2D game: monitor, window mode, resolution, refresh rate, vsync and frame cap (where
//!   the host has a window to ask), and the render scale (policy, scale, short edge, scaler, sharpness, FXAA,
//!   composition). It maps the staged rows to the [`GraphicsRequest`]s the engine understands.
//! - [`sheet`] is [`GraphicsMenu`], the sheet over a [`UiCompositor`](crate::ui::compositor::UiCompositor): open and
//!   shut, Reset defaults, Discard, Apply, *Keep these display settings?* with a way back.
//! - `prefs` (with the `assets` feature, which brings HIDL) keeps the choices as `renderScale` and `display` files.
//!
//! The host loop:
//!
//! 1. `menu.handle_keys(&mut compositor, toggle, dismiss)` for F2 and Escape, and skip the game's own input while
//!    `menu.wants_input()`.
//! 2. Hand the compositor's `drain_actions()` to `menu.handle_actions(..)`.
//! 3. `for request in menu.take_requests()`: [`GraphicsRequest::Display`] goes to
//!    `DesktopCommandQueue::apply_display`, [`GraphicsRequest::Scene`] into `Presentation2D::render_scale` and
//!    `composition`. Then `menu.report(.., Ok(state_read_back))` or `Err(why)`.
//! 4. `menu.update(&mut compositor, dt)` every frame, and `menu.set_facts(..)` with [`rows::facts`].

#[cfg(feature = "assets")]
pub mod launch;
pub mod model;
#[cfg(feature = "nanite")]
pub mod quality;
#[cfg(feature = "assets")]
pub mod prefs;
pub mod rows;
pub mod sheet;

pub use model::{Fact, Kind, Preset, Rejection, Setting, Settings, Tone};
pub use rows::{GraphicsOptions, GraphicsRequest, GraphicsState};
pub use sheet::{ApplyPhase, CONFIRM_SECONDS, Footer, GraphicsMenu};
