//! Phone and tablet host services for Android and iOS on top of `winit` and `wgpu`.
//!
//! Reference: C# `Horizon.Platform.Android`, `Horizon.Platform.iOS`, `Horizon.Testing.Android`
//! (`Checks/DeviceChecks.cs`) and `Horizon.Testing.iOS`. Nothing here replaces what `winit` and
//! the engine host already do (see the table in `docs/coverage/mobile.md`); this module is only
//! what a phone needs and they do not have:
//!
//! - [`MobileServices`]: the surface's size, density and refresh, the [`SafeArea`] the system's
//!   bars and cutout leave, Back as Escape, the surface's generation and a log of its lifecycle.
//!   Published to scenes as a [`MobileSnapshot`] resource.
//! - [`prepare_event_loop`]: Android needs its `AndroidApp` to make an event loop.
//! - [`assets`]: safe Android APK asset reading as a `ContentSource` (feature `assets`).
//! - [`storage`]: [`MobileStorage`], app-private folders for [`crate::desktop::PlatformStorage`].
//! - [`settings`]: `horizon.env` and the `HORIZON_*` names.
//! - [`checks`]: the device checks as a scene and as pure functions.
//!
//! # Differences from C#
//!
//! - **No surface detach protocol.** C# waits in `surfaceDestroyed` for the render thread
//!   (`WaitForRenderThread`). `winit` calls `suspended` on the one thread that draws, so there is
//!   no other thread to wait for.
//! - **Safe area** is new: C# draws under the cutout and leaves the layout to the game.
//! - **Intent extras and immersive sticky mode** need JNI, which `android-activity` does not
//!   offer. The launcher reads `horizon.env`; the theme in `mobile/android/res` hides the bars.
//! - **Gamepads, haptics, sensors and AAudio** are not part of this module: `gilrs` has no mobile
//!   backend, and audio is the engine's `cpal` host.
//! - Everything here is plain safe Rust. The only `unsafe` a phone build needs (`android_main`,
//!   `set_var`) is in the launcher crates.

pub mod android;
#[cfg(feature = "assets")]
pub mod assets;
pub mod checks;
pub mod display;
pub mod input;
#[cfg(not(target_arch = "wasm32"))]
pub mod ios;
pub mod settings;
#[cfg(not(target_arch = "wasm32"))]
pub mod storage;

#[cfg(all(feature = "assets", target_os = "android"))]
pub use assets::AndroidAssetSource;
pub use display::{MobileDisplay, Orientation, PixelRect, SafeArea};
pub use settings::{ProcessSettings, SETTINGS_FILE};
#[cfg(not(target_arch = "wasm32"))]
pub use storage::{MobileStorage, MobileStorageRoots};

use crate::GameEngine;
use crate::desktop::{DisplayTimingInfo, PlatformError};
use std::collections::VecDeque;
use thiserror::Error;
use web_time::Instant;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::EventLoopBuilder;
use winit::window::Window;

/// Why a phone host could not start.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum MobileError {
    /// Android makes an event loop from the `AndroidApp` it passed to `android_main`.
    #[error(
        "no AndroidApp installed. Call mobile::android::install(app) in android_main before you start the engine"
    )]
    AppNotInstalled,
    #[error("an AndroidApp is already installed. A process can only have one activity")]
    AppAlreadyInstalled,
    #[error(transparent)]
    Platform(#[from] PlatformError),
}

/// Which phone platform this build is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MobilePlatform {
    Android,
    Ios,
    /// A desktop or a browser: the services answer, with no insets and no remapped keys.
    #[default]
    Other,
}

impl MobilePlatform {
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "android") {
            Self::Android
        } else if cfg!(target_os = "ios") {
            Self::Ios
        } else {
            Self::Other
        }
    }

    #[must_use]
    pub const fn is_mobile(self) -> bool {
        !matches!(self, Self::Other)
    }
}

/// What the host asks of the system's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobileConfig {
    /// The system bars hidden (Android `FLAG_FULLSCREEN`). `HorizonActivity.GoFullscreen`.
    pub fullscreen: bool,
    /// The screen stays on while the game is in front (Android `FLAG_KEEP_SCREEN_ON`).
    pub keep_screen_on: bool,
}

impl Default for MobileConfig {
    fn default() -> Self {
        Self {
            fullscreen: true,
            keep_screen_on: true,
        }
    }
}

/// What a scene reads from `ctx.resources` about the phone. Refreshed by [`MobileServices`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MobileSnapshot {
    pub platform: MobilePlatform,
    pub display: MobileDisplay,
    /// In physical pixels, see [`SafeArea::to_logical`] and [`SafeArea::usable`].
    pub safe_area: SafeArea,
    /// How many windows (surfaces) the app has been given: 1 after the first, one more for every
    /// return from the background. 0 before any (C# `AndroidSurface.Generation`).
    pub generation: u32,
    /// The surface is gone, the app is in the background.
    pub suspended: bool,
    pub memory_warnings: u32,
}

/// The size of what the engine draws into. On iOS `inner_size` is the safe area and the surface
/// is the whole view, so `outer_size`; elsewhere the two are the same or `inner_size` is the
/// surface.
#[must_use]
pub fn surface_size(window: &Window) -> PhysicalSize<u32> {
    #[cfg(target_os = "ios")]
    {
        window.outer_size()
    }
    #[cfg(not(target_os = "ios"))]
    {
        window.inner_size()
    }
}

/// Makes an event loop builder ready for this platform. Android needs the `AndroidApp`
/// installed by [`android::install`] (else [`MobileError::AppNotInstalled`]); nothing is needed
/// elsewhere.
pub fn prepare_event_loop<T: 'static>(
    builder: &mut EventLoopBuilder<T>,
) -> Result<(), MobileError> {
    #[cfg(target_os = "android")]
    {
        android::prepare(builder)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = builder;
        Ok(())
    }
}

/// How many lifecycle lines are kept.
const RECORD_LINES: usize = 256;

/// What happened to the surface, in order, with the time since the host started, for a check
/// and the log (C# `SurfaceRecord`).
#[derive(Clone, Debug)]
pub struct LifecycleRecord {
    started: Instant,
    lines: VecDeque<String>,
}

impl Default for LifecycleRecord {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            lines: VecDeque::new(),
        }
    }
}

impl LifecycleRecord {
    pub fn note(&mut self, what: impl AsRef<str>) {
        let line = format!(
            "{:9.3}s {}",
            self.started.elapsed().as_secs_f64(),
            what.as_ref()
        );
        if self.lines.len() == RECORD_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }
}

/// Host-side coordinator for a phone, next to [`crate::desktop::DesktopServices`]: the host
/// feeds it the window and its events and publishes [`MobileSnapshot`] to the engine.
#[derive(Debug)]
pub struct MobileServices {
    config: MobileConfig,
    snapshot: MobileSnapshot,
    record: LifecycleRecord,
}

impl MobileServices {
    #[must_use]
    pub fn new(config: MobileConfig) -> Self {
        Self {
            config,
            snapshot: MobileSnapshot {
                platform: MobilePlatform::current(),
                ..MobileSnapshot::default()
            },
            record: LifecycleRecord::default(),
        }
    }

    /// What the host was asked for.
    #[must_use]
    pub fn config(&self) -> &MobileConfig {
        &self.config
    }

    #[must_use]
    pub fn snapshot(&self) -> &MobileSnapshot {
        &self.snapshot
    }

    #[must_use]
    pub fn record(&self) -> &LifecycleRecord {
        &self.record
    }

    /// Inserts the snapshot into [`GameEngine::resources`].
    pub fn attach_to_engine(&self, engine: &mut GameEngine) {
        engine.resources.insert(self.snapshot.clone());
    }

    /// Refreshes the snapshot inside [`GameEngine::resources`].
    pub fn sync_snapshot_to_engine(&self, engine: &mut GameEngine) {
        engine.resources.insert(self.snapshot.clone());
    }

    /// A window (a surface) was given: the first, or the one after coming back from the
    /// background. Measures it and applies the fullscreen and keep-on flags.
    pub fn on_window_created(&mut self, window: &Window) -> &MobileSnapshot {
        self.snapshot.generation += 1;
        self.snapshot.suspended = false;
        #[cfg(target_os = "android")]
        android::apply_window_flags(&self.config);
        self.measure(window);
        let [w, h] = self.snapshot.display.pixels;
        self.record.note(format!(
            "surface {w}x{h} acquired, generation {}, safe area {:?}",
            self.snapshot.generation, self.snapshot.safe_area
        ));
        &self.snapshot
    }

    /// The platform took the window away (`winit`'s `suspended`).
    pub fn on_suspended(&mut self) {
        self.snapshot.suspended = true;
        self.record
            .note("surface released, the app is in the background");
    }

    /// The system is short of memory (`winit`'s `memory_warning`).
    pub fn on_memory_warning(&mut self) {
        self.snapshot.memory_warnings += 1;
        self.record.note("memory warning");
    }

    /// Hears a window event before the engine routes it: Android's Back becomes Escape, and a
    /// change of size, density or focus measures the screen again. `true` when the snapshot
    /// changed.
    pub fn on_window_event(&mut self, window: &Window, event: &mut WindowEvent) -> bool {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                input::remap_back_to_escape(self.snapshot.platform, event);
                false
            }
            WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(_)
            | WindowEvent::Occluded(_) => self.measure(window),
            _ => false,
        }
    }

    /// Looks at the safe area again, for the host to call as it waits: `winit` 0.30 does not
    /// report Android's content rectangle or insets changing (the bars hidden by a swipe, the soft
    /// keyboard shown). A read of one rectangle. `true` when it changed.
    pub fn poll(&mut self, window: &Window) -> bool {
        let area = safe_area(window, self.snapshot.display.pixels);
        if area == self.snapshot.safe_area {
            return false;
        }
        self.snapshot.safe_area = area;
        true
    }

    fn measure(&mut self, window: &Window) -> bool {
        let size = surface_size(window);
        let timing = window
            .current_monitor()
            .map_or(DisplayTimingInfo::UNKNOWN, |m| {
                DisplayTimingInfo::from_monitor(&m)
            });
        let display = MobileDisplay::new([size.width, size.height], window.scale_factor(), timing);
        let area = safe_area(window, display.pixels);
        let changed = display != self.snapshot.display || area != self.snapshot.safe_area;
        self.snapshot.display = display;
        self.snapshot.safe_area = area;
        changed
    }
}

impl Default for MobileServices {
    fn default() -> Self {
        Self::new(MobileConfig::default())
    }
}

/// The part of the surface the system's bars, cutout and keyboard leave free. Nothing covers the
/// screen of a desktop or a browser.
#[must_use]
pub fn safe_area(window: &Window, surface: [u32; 2]) -> SafeArea {
    #[cfg(target_os = "android")]
    {
        let outer = PixelRect::from_origin_size([0, 0], surface);
        SafeArea::between(outer, android::content_rect(window))
    }
    #[cfg(target_os = "ios")]
    {
        let _ = surface;
        let (Ok(outer_at), Ok(inner_at)) = (window.outer_position(), window.inner_position())
        else {
            return SafeArea::NONE;
        };
        let (outer, inner) = (window.outer_size(), window.inner_size());
        SafeArea::between(
            PixelRect::from_origin_size([outer_at.x, outer_at.y], [outer.width, outer.height]),
            PixelRect::from_origin_size([inner_at.x, inner_at.y], [inner.width, inner.height]),
        )
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (window, surface);
        SafeArea::NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_keeps_the_last_lines_in_order() {
        let mut record = LifecycleRecord::default();
        for i in 0..(RECORD_LINES + 10) {
            record.note(format!("line {i}"));
        }
        assert_eq!(record.lines().count(), RECORD_LINES);
        assert!(record.lines().next().unwrap().ends_with("line 10"));
        assert!(
            record
                .lines()
                .last()
                .unwrap()
                .ends_with(&format!("line {}", RECORD_LINES + 9))
        );
    }

    #[test]
    fn the_services_start_before_any_surface() {
        let services = MobileServices::default();
        assert_eq!(services.snapshot().generation, 0);
        assert!(!services.snapshot().suspended);
        assert_eq!(services.snapshot().platform, MobilePlatform::current());
        assert!(!MobilePlatform::Other.is_mobile());
    }

    #[test]
    fn suspending_and_a_memory_warning_are_counted_and_recorded() {
        let mut services = MobileServices::default();
        services.on_suspended();
        services.on_memory_warning();
        assert!(services.snapshot().suspended);
        assert_eq!(services.snapshot().memory_warnings, 1);
        assert_eq!(services.record().lines().count(), 2);
    }
}
