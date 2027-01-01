//! Horizon game engine and UI for native applications and the web.
//!
//! # Differences from the C# engine
//!
//! Each is a deliberate fix or a consequence of Rust's ownership, none is a measured speedup.
//!
//! - `request_frames(n)` draws `n` more frames after the current one. A zero-delay
//!   `request_redraw` is honoured. A window left asleep by either was a defect.
//! - `commands.close()` asks the scene (`close_requested`) before leaving, as the
//!   window's close button does. `commands.exit()` leaves at once.
//!   `"window.toggle-maximize"` toggles, where `"window.maximize"` maximizes.
//! - The world and UI are separate canvases of one [`Frame`]. The pipeline lights and
//!   post-processes the world, and layers the UI and its glass over it. C# draws both
//!   into the renderer's target. A scene fade covers the UI too.
//! - [`scene2d::Scene2D`] owns drawing its world, inside its camera, with transforms the
//!   engine captures after every fixed step. It never clears what a scene below drew,
//!   and leaves `visible` to the program when it is suspended under another scene.
//! - Screenshots time from the seconds the program has run, not scaled game time, so a
//!   paused or slowed program still leaves. The pixels are the presented surface, copied
//!   only when asked for ([`capture`]).
//! - A secondary window's bounds are physical pixels and keep the restored bounds while
//!   maximized. Its failing surface is given 600 frames before it is closed, not 60.
//! - A browser has no file paths. Dropped files come as [`Scene::file_dropped_data`].
//! - Raw mouse motion goes to the focused window only.
//! - A scene change through a [`SceneTransition`] is drawn by the 2D pipeline over the
//!   finished frame (fade, crossfade, blur, rot), moved along by the engine as C#'s
//!   `SceneManager` does it: cover, one last frame of the old scene at cover 1, swap,
//!   hold covered until the new scene was drawn (up to half a second while it reports
//!   itself unfinished), uncover. The step is not cut to 1/30 s after a swap: the
//!   uncover starts from nothing when released, so a slow set-up cannot skip it.
//! - An application draws at the display's refresh rate for 500 ms after input and 50 ms
//!   after `request_smooth`, 30 Hz (10 Hz unfocused) for frames nobody is following with
//!   their eye, and not at all when nothing is asked for, as C#'s `FramePacer`. A rate
//!   that does not divide the refresh is brought down to one that does. The FramePolicy resource
//!   supplies a configurable limit, battery status, power preference and thermal level.
//! - Timers and tweens (`TimerScheduler`, `TweenContext` in the engine's resources) follow
//!   the simulation clock: paused, they stand still, slowed, they slow. C#'s cover tween
//!   runs on real time, so does the scene transition here.
//! - An application with a gamepad connected wakes every 16 ms to look for a change, and
//!   every 500 ms to look for one being plugged in (feature `gamepad`).
pub use glam;
#[cfg(feature = "assets")]
pub use horizon_atlas as atlas;
#[cfg(feature = "audio")]
pub use horizon_audio as audio;
#[cfg(feature = "tools")]
pub use horizon_bridge as bridge;
#[cfg(feature = "nanite")]
pub use horizon_blockout3d as blockout3d;
#[cfg(feature = "nanite")]
pub use horizon_build as build3d;
#[cfg(feature = "nanite")]
pub use horizon_terrain as terrain;
#[cfg(feature = "nanite")]
pub use horizon_motion as motion;
pub use horizon_camera as camera;
#[cfg(feature = "assets")]
pub use horizon_content as content;
pub use horizon_core as core;
#[cfg(feature = "editor")]
pub use horizon_docking as docking;
pub use horizon_graphics as graphics;
#[cfg(feature = "assets")]
pub use horizon_hidl as hidl;
pub use horizon_input as input;
pub use horizon_nature as nature;
pub use horizon_layout as layout;
#[cfg(feature = "effects")]
pub use horizon_lighting as lighting;
#[cfg(feature = "gameplay")]
pub use horizon_particles as particles;
#[cfg(feature = "gameplay")]
pub use horizon_physics2d as physics2d;
#[cfg(feature = "nanite")]
pub use horizon_physics3d as physics3d;
#[cfg(feature = "nanite")]
pub use horizon_render3d as render3d;
pub use horizon_scene as scene;
pub use horizon_scatter as scatter;
pub use horizon_surface as surface;
#[cfg(feature = "editor")]
pub use horizon_syntax as syntax;
#[cfg(feature = "editor")]
pub use horizon_terminal as terminal;
pub use horizon_text as text;
#[cfg(feature = "assets")]
pub use horizon_tilemap as tilemap;
#[cfg(feature = "tools")]
pub use horizon_tooling as tooling;
#[cfg(feature = "effects")]
pub use horizon_tween as tween;
pub use horizon_ui as ui;
#[cfg(feature = "nanite")]
pub use horizon_walk as walk;

#[cfg(feature = "assets")]
pub mod assets2d;
#[cfg(feature = "nanite")]
pub mod assets3d;
#[cfg(feature = "scripting")]
pub mod gameplay;
pub mod capture;
pub mod components2d;
#[cfg(feature = "nanite")]
pub mod components3d;
pub mod desktop;
mod engine;
mod even;
#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
mod film_sound;
mod frame_log;
pub mod graphics_menu;
pub mod video;
#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
pub mod hair3d;
pub mod inspect2d;
mod keys;
#[cfg(feature = "assets")]
pub mod layouts;
pub use keys::Typed;
pub mod loading;
pub mod mobile;
pub mod pipeline2d;
mod platform;
pub mod popouts;
pub mod presentation;
mod refused;
#[cfg(feature = "nanite")]
pub mod rig3d;
pub mod scene2d;
#[cfg(feature = "nanite")]
pub mod scene3d;
#[cfg(feature = "nanite")]
pub mod scene_view;
pub mod secondary;
pub mod sound;
#[cfg(feature = "nanite")]
pub mod sound3d;
#[cfg(feature = "nanite")]
mod threads;
#[cfg(all(feature = "nanite", feature = "audio"))]
mod weather_sound;
pub use capture::{Capture, CaptureError, CaptureOptions, ShotPlan};
pub use engine::*;
#[cfg(not(target_arch = "wasm32"))]
pub use platform::DeviceRecovery;
pub use platform::Events;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use platform::Opened;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub use platform::{RenderJob, Rendered, prepare_graphics};
#[cfg(all(feature = "tools", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
pub use platform::{Unseen, UnseenFrame, UnseenTimes, UnseenTrial};
#[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
pub use platform::prepare_3d;
#[cfg(all(any(target_os = "macos", windows), feature = "tools"))]
pub use platform::run_stock_player;
#[cfg(any(windows, target_os = "linux"))]
pub use platform::{GameThread, game_threads, on_game_thread};
pub use platform::{Presenter, RunError, SurfaceRecovery, WakeHandle, WindowLoop};
pub use refused::TellsReasons;
pub use winit::window::CursorIcon;

pub mod prelude {
    pub use crate::scene2d::{Scene2D, Scene2DApp, Scene2DContext};
    pub use crate::{
        CaptureOptions, EngineConfig, Frame, FramePacing, GameEngine, RunMode, Scene, SceneBelow,
        SceneCommands, SceneContext, SceneTransition, WindowConfig,
    };
    pub use glam::{Affine2, Mat4, Quat, Vec2, Vec3, Vec4, vec2, vec3, vec4};
    pub use horizon_camera::Camera2D;
    pub use horizon_core::{Color, Insets, Origin, Rect};
    pub use horizon_graphics::{Canvas, Font, Image};
    pub use horizon_input::{InputEvent, InputState, Key, MouseButton};
    pub use horizon_scene::{Component, EntityId, Transform2D, World};
}
