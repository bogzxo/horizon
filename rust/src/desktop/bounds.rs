//! DPI scale validation, window bounds restoration, work-area clamping, and window tiling.

mod title_bar;
pub(crate) use title_bar::CaptionAction;
pub use title_bar::{
    FrameMetrics, RESIZE_CORNER, RESIZE_EDGE, TitleBarDragArea, WindowEdges, window_edges_at,
};

use crate::secondary::SecondaryWindowBounds;
#[cfg(target_os = "macos")]
use winit::dpi::LogicalPosition;
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::InnerSizeWriter,
    window::Window,
};

use super::display::{
    DisplaySettings, FullscreenMode, FullscreenOutcome, ScreenRect, apply_fullscreen_mode,
    enumerate_monitors, monitor_rect, sanitize_scale_f32,
};

/// Where a window is and how large.
#[cfg(any(target_os = "macos", test))]
type Place = (Option<PhysicalPosition<i32>>, PhysicalSize<u32>);

/// The windows that were maximised, and where they go back to.
///
/// macOS can't say whether a window without a title bar is maximised, so winit gives it one for the
/// question and takes it away again. Whatever the mouse was doing ends with that: with the question
/// asked at each event no click arrives, and no edge can be dragged further than a step. So winit is
/// never asked, and a window is maximised while it is where maximising has put it.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct Filled<K>(Vec<(K, Place, Place)>);

#[cfg(any(target_os = "macos", test))]
impl<K: PartialEq> Filled<K> {
    /// Windows that were closed don't pile up beyond this.
    const KEPT: usize = 16;

    fn is(&self, window: &K, at: Place) -> bool {
        self.0
            .iter()
            .any(|(of, filled, _)| of == window && *filled == at)
    }
    fn put(&mut self, window: K, filled: Place, before: Place) {
        self.0.retain(|(of, ..)| *of != window);
        self.0.truncate(Self::KEPT - 1);
        self.0.insert(0, (window, filled, before));
    }
    /// Where the window was before.
    fn take(&mut self, window: &K) -> Option<Place> {
        let at = self.0.iter().position(|(of, ..)| of == window)?;
        Some(self.0.remove(at).2)
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    static FILLED: std::cell::RefCell<Filled<winit::window::WindowId>> = const { std::cell::RefCell::new(Filled(Vec::new())) };
}

#[cfg(target_os = "macos")]
fn place(window: &Window) -> Place {
    (window.outer_position().ok(), window.outer_size())
}

/// Where the pointer is over the window, in its pixels. `winit` is silent about it while files are dragged there.
#[cfg(target_os = "macos")]
pub(crate) fn pointer(window: &Window) -> Option<PhysicalPosition<f64>> {
    super::mac_frame::pointer(window)
}

/// Where the pointer is over the window, in its pixels. `winit` is silent about it while files are dragged there.
#[cfg(windows)]
pub(crate) fn pointer(window: &Window) -> Option<PhysicalPosition<f64>> {
    let at = winsafe::GetCursorPos().ok()?;
    Some(over(window.inner_position().ok()?, PhysicalPosition::new(at.x, at.y)))
}

/// A place on the screen as a window has it whose content starts at `corner`.
#[cfg(any(windows, test))]
fn over(corner: PhysicalPosition<i32>, screen: PhysicalPosition<i32>) -> PhysicalPosition<f64> {
    PhysicalPosition::new(f64::from(screen.x) - f64::from(corner.x), f64::from(screen.y) - f64::from(corner.y))
}

/// Whether the window is maximised. Everything asks here and not winit, see [`Filled`].
pub(crate) fn is_maximized(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    if !window.is_decorated() {
        return FILLED.with_borrow(|filled| filled.is(&window.id(), place(window)));
    }
    window.is_maximized()
}

/// Maximises the window or puts it back where it was. Everything goes through here and not to winit,
/// which on macOS maximises a window without a title bar but never makes it small again.
pub(crate) fn set_maximized(window: &Window, maximized: bool) {
    #[cfg(target_os = "macos")]
    if !window.is_decorated() {
        if maximized == is_maximized(window) {
            return;
        }
        if maximized {
            let before = place(window);
            window.set_maximized(true);
            FILLED.with_borrow_mut(|filled| filled.put(window.id(), place(window), before));
        } else if let Some((position, size)) =
            FILLED.with_borrow_mut(|filled| filled.take(&window.id()))
        {
            window.set_maximized(false);
            let _ = window.request_inner_size(size);
            if let Some(position) = position {
                window.set_outer_position(position);
            }
        }
        return;
    }
    window.set_maximized(maximized);
}

/// Whether windows are placed in points, as macOS does. A pixel there counts for the screen it is on: a window of
/// 1600 pixels on a screen of scale 2 has 800 on one of scale 1, and is as large as before. So bounds saved on one
/// screen can't be asked for as pixels on another.
const IN_POINTS: bool = cfg!(target_os = "macos");

/// Standard 100% display DPI baseline on Windows/desktops.
pub const DEFAULT_DPI: f32 = 96.0;

/// Minimum window dimensions matching C# `DesktopWindow.MinimumSize` so custom title bars remain usable.
pub const DEFAULT_MIN_WINDOW_SIZE: [u32; 2] = [480, 320];

/// Regions of a display's usable working area that a desktop window can be tiled into
/// (mirrors C# `Horizon.Platform.WindowTileKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowTileKind {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    CenterStage,
    Fill,
}

/// Persisted or restored top-level window placement.
///
/// `position` is optional because platforms such as Wayland and WebAssembly do not
/// report or accept outer window coordinates; keeping it `Option<[i32; 2]>` avoids
/// fabricating `[0, 0]` positions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowBounds {
    pub position: Option<[i32; 2]>,
    pub size: [u32; 2],
    pub maximized: bool,
    pub scale_factor: f32,
}

impl WindowBounds {
    #[must_use]
    pub const fn new(position: Option<[i32; 2]>, size: [u32; 2], maximized: bool) -> Self {
        Self {
            position,
            size,
            maximized,
            scale_factor: 1.0,
        }
    }

    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.size[0] > 0 && self.size[1] > 0
    }

    #[must_use]
    pub fn as_rect(&self) -> Option<ScreenRect> {
        let [x, y] = self.position?;
        if !self.is_valid() {
            return None;
        }
        Some(ScreenRect::new(
            x,
            y,
            i32::try_from(self.size[0]).unwrap_or(i32::MAX),
            i32::try_from(self.size[1]).unwrap_or(i32::MAX),
        ))
    }

    /// The same place for another scale, with 1 the place in points.
    #[must_use]
    pub fn at_scale(self, scale_factor: f32) -> Self {
        let scale_factor = sanitize_scale_f32(scale_factor);
        let ratio = scale_factor / sanitize_scale_f32(self.scale_factor);
        Self {
            position: self.position.map(|at| at.map(|v| (v as f32 * ratio).round() as i32)),
            size: self.size.map(|v| (v as f32 * ratio).round() as u32),
            scale_factor,
            ..self
        }
    }

    #[must_use]
    pub fn to_secondary_bounds(&self) -> SecondaryWindowBounds {
        let [x, y] = self.position.unwrap_or([0, 0]);
        SecondaryWindowBounds {
            x,
            y,
            width: self.size[0],
            height: self.size[1],
            maximized: self.maximized,
        }
    }

    #[must_use]
    pub const fn from_secondary_bounds(bounds: SecondaryWindowBounds) -> Self {
        Self {
            position: Some([bounds.x, bounds.y]),
            size: [bounds.width, bounds.height],
            maximized: bounds.maximized,
            scale_factor: 1.0,
        }
    }
}

impl From<SecondaryWindowBounds> for WindowBounds {
    fn from(value: SecondaryWindowBounds) -> Self {
        Self::from_secondary_bounds(value)
    }
}

/// Result of restoring [`WindowBounds`] onto a `winit` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundsRestoreOutcome {
    Restored,
    RestoredSizeOnly,
    InvalidBounds,
}

/// Result of applying [`DisplaySettings`] to a `winit` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayApplyOutcome {
    pub fullscreen: FullscreenOutcome,
    pub resized_window: bool,
    pub restored_bounds: bool,
}

/// Tracks normal/restored window bounds across maximize, minimize, DPI, and fullscreen transitions.
#[derive(Clone, Debug)]
pub struct WindowBoundsTracker {
    normal: WindowBounds,
    min_size: [u32; 2],
    scale_to_display: bool,
    handling_dpi_change: bool,
}

impl Default for WindowBoundsTracker {
    fn default() -> Self {
        Self::new(DEFAULT_MIN_WINDOW_SIZE, false)
    }
}

impl WindowBoundsTracker {
    #[must_use]
    pub const fn new(min_size: [u32; 2], scale_to_display: bool) -> Self {
        Self {
            normal: WindowBounds {
                position: None,
                size: [1280, 720],
                maximized: false,
                scale_factor: 1.0,
            },
            min_size: [
                if min_size[0] == 0 { 1 } else { min_size[0] },
                if min_size[1] == 0 { 1 } else { min_size[1] },
            ],
            scale_to_display,
            handling_dpi_change: false,
        }
    }

    #[must_use]
    pub const fn normal_bounds(&self) -> WindowBounds {
        self.normal
    }

    #[must_use]
    pub const fn min_size(&self) -> [u32; 2] {
        self.min_size
    }

    pub fn set_min_size(&mut self, min_size: [u32; 2]) {
        self.min_size = [min_size[0].max(1), min_size[1].max(1)];
    }

    #[must_use]
    pub const fn scale_to_display(&self) -> bool {
        self.scale_to_display
    }

    pub fn set_scale_to_display(&mut self, scale_to_display: bool) {
        self.scale_to_display = scale_to_display;
    }

    /// Captures current window geometry, updating restored `normal` bounds only when the
    /// window is neither maximized, minimized, nor fullscreen.
    pub fn capture_from_window(&mut self, window: &Window) -> WindowBounds {
        let inner = window.inner_size();
        let scale = sanitize_scale_f32(window.scale_factor() as f32);
        let minimized =
            inner.width == 0 || inner.height == 0 || window.is_minimized().unwrap_or(false);
        let maximized = is_maximized(window);
        let fullscreen = window.fullscreen().is_some();
        let position = window.outer_position().ok().map(|p| [p.x, p.y]);

        self.observe_geometry(
            WindowBounds {
                position,
                size: [inner.width, inner.height],
                scale_factor: scale,
                maximized,
            },
            minimized,
            fullscreen,
        )
    }

    /// Update the restore rectangle from a host snapshot in physical pixels.
    /// Minimized, maximized and fullscreen sizes are never restore sizes.
    pub fn observe_geometry(
        &mut self,
        snapshot: WindowBounds,
        minimized: bool,
        fullscreen: bool,
    ) -> WindowBounds {
        let WindowBounds {
            position,
            size,
            maximized,
            scale_factor,
        } = snapshot;
        let scale = sanitize_scale_f32(scale_factor);
        if !minimized && !maximized && !fullscreen && !size.contains(&0) {
            if let Some(pos) = position {
                self.normal.position = Some(pos);
            }
            self.normal.size = size;
            self.normal.maximized = false;
        } else if IN_POINTS {
            self.normal = self.normal.at_scale(scale);
        }
        self.normal.scale_factor = scale;

        WindowBounds {
            position: position.or(self.normal.position),
            size: if size.contains(&0) {
                self.normal.size
            } else {
                size
            },
            maximized,
            scale_factor: scale,
        }
    }

    /// Handles `WindowEvent::ScaleFactorChanged` cleanly, guarding against re-entrancy and
    /// respecting maximized/minimized/fullscreen states and minimum track sizes.
    pub fn handle_scale_factor_changed(
        &mut self,
        window: &Window,
        new_scale_factor: f64,
        writer: &mut InnerSizeWriter,
    ) -> f32 {
        let new_scale = sanitize_scale_f32(new_scale_factor as f32);
        if self.handling_dpi_change {
            return new_scale;
        }
        let is_maximized = is_maximized(window);
        let is_minimized = window.is_minimized().unwrap_or(false);
        let is_fullscreen = window.fullscreen().is_some();

        if IN_POINTS {
            // The window keeps its points by itself, and its size is told in the new scale already.
            self.normal = self.normal.at_scale(new_scale);
            return new_scale;
        }
        let old_scale = sanitize_scale_f32(self.normal.scale_factor);
        self.normal.scale_factor = new_scale;

        if self.scale_to_display && !is_maximized && !is_minimized && !is_fullscreen {
            let current = window.inner_size();
            if current.width > 0 && current.height > 0 {
                let ratio = new_scale / old_scale;
                let suggested_w = ((current.width as f32) * ratio).round().max(1.0) as i32;
                let suggested_h = ((current.height as f32) * ratio).round().max(1.0) as i32;
                let min_w = ((self.min_size[0] as f32) * new_scale).ceil().max(1.0) as i32;
                let min_h = ((self.min_size[1] as f32) * new_scale).ceil().max(1.0) as i32;
                if let Some(clamped) = try_compute_dpi_suggested_rect(
                    0,
                    0,
                    suggested_w,
                    suggested_h,
                    min_w,
                    min_h,
                    is_maximized,
                    is_minimized,
                    is_fullscreen,
                    self.handling_dpi_change,
                ) {
                    self.handling_dpi_change = true;
                    let _ = writer.request_inner_size(PhysicalSize::new(
                        clamped.width as u32,
                        clamped.height as u32,
                    ));
                    self.normal.size = [clamped.width as u32, clamped.height as u32];
                    self.handling_dpi_change = false;
                }
            }
        }

        new_scale
    }

    /// Restores saved [`WindowBounds`] onto `window`, clamping against available monitor rectangles.
    pub fn restore_bounds(
        &mut self,
        window: &Window,
        bounds: WindowBounds,
    ) -> BoundsRestoreOutcome {
        if !bounds.is_valid() {
            return BoundsRestoreOutcome::InvalidBounds;
        }
        let monitors: Vec<(ScreenRect, f32)> = enumerate_monitors(window)
            .into_iter()
            .map(|m| (m.bounds_rect(), m.scale_factor as f32))
            .collect();
        let clamped = if IN_POINTS {
            clamp_points_to_monitors(bounds, &monitors, self.min_size)
        } else {
            let monitors: Vec<_> = monitors.into_iter().map(|(rect, _)| rect).collect();
            clamp_bounds_to_monitors(bounds, &monitors, self.min_size)
        };

        set_maximized(window, false);
        let mut positioned = false;
        if let Some([x, y]) = clamped.position {
            #[cfg(target_os = "macos")]
            window.set_outer_position(LogicalPosition::new(x, y));
            #[cfg(not(target_os = "macos"))]
            window.set_outer_position(PhysicalPosition::new(x, y));
            positioned = !cfg!(target_arch = "wasm32");
        }
        let [width, height] = clamped.size;
        #[cfg(target_os = "macos")]
        let _ = window.request_inner_size(LogicalSize::new(width, height));
        #[cfg(not(target_os = "macos"))]
        let _ = window.request_inner_size(PhysicalSize::new(width, height));
        self.normal = WindowBounds {
            maximized: false,
            ..clamped
        };
        if clamped.maximized {
            set_maximized(window, true);
        }

        if positioned {
            BoundsRestoreOutcome::Restored
        } else {
            BoundsRestoreOutcome::RestoredSizeOnly
        }
    }

    /// Tiles `window` into a region of its current monitor's bounds.
    ///
    /// Note: `winit` does not expose OS taskbar work-area insets directly, so this
    /// uses the active monitor's bounds (`MonitorHandle::position` + `size`).
    pub fn tile_window(&mut self, window: &Window, kind: WindowTileKind) -> bool {
        if window.fullscreen().is_some() {
            return false;
        }
        let Some(monitor) = window
            .current_monitor()
            .or_else(|| window.primary_monitor())
        else {
            return false;
        };
        let area = super::workarea::PlatformWorkArea::of(monitor_rect(&monitor));
        let target = compute_tile_bounds(area, kind);
        if target.is_empty() {
            return false;
        }
        if is_maximized(window) {
            set_maximized(window, false);
        }
        window.set_outer_position(PhysicalPosition::new(target.x, target.y));
        let _ =
            window.request_inner_size(PhysicalSize::new(target.width as u32, target.height as u32));
        self.capture_from_window(window);
        true
    }

    /// Applies [`DisplaySettings`] to `window`, preserving and restoring windowed bounds across fullscreen toggles.
    pub fn apply_display_settings(
        &mut self,
        window: &Window,
        settings: &DisplaySettings,
    ) -> DisplayApplyOutcome {
        let was_fullscreen = window.fullscreen().is_some();
        if !was_fullscreen {
            self.capture_from_window(window);
        }

        self.scale_to_display = settings.scale_to_display;
        let fullscreen_outcome = apply_fullscreen_mode(window, &settings.fullscreen);

        if matches!(settings.fullscreen, FullscreenMode::Windowed) {
            let mut resized_window = false;
            let mut restored_bounds = false;
            if was_fullscreen {
                let restore = self.normal;
                if restore.is_valid() {
                    let outcome = self.restore_bounds(window, restore);
                    restored_bounds = !matches!(outcome, BoundsRestoreOutcome::InvalidBounds);
                }
            }
            let [w, h] = settings.window_size;
            if w > 0 && h > 0 {
                let target_phys = if settings.scale_to_display {
                    let scale = sanitize_scale_f32(window.scale_factor() as f32);
                    [
                        ((w as f32) * scale).round().max(1.0) as u32,
                        ((h as f32) * scale).round().max(1.0) as u32,
                    ]
                } else {
                    [w, h]
                };
                if target_phys != self.normal.size || !was_fullscreen {
                    if settings.scale_to_display {
                        let _ = window.request_inner_size(LogicalSize::new(w, h));
                    } else {
                        let _ = window
                            .request_inner_size(PhysicalSize::new(target_phys[0], target_phys[1]));
                    }
                    self.normal.size = target_phys;
                    resized_window = true;
                }
            }
            return DisplayApplyOutcome {
                fullscreen: fullscreen_outcome,
                resized_window,
                restored_bounds,
            };
        }

        DisplayApplyOutcome {
            fullscreen: fullscreen_outcome,
            resized_window: false,
            restored_bounds: false,
        }
    }
}

/// Computes display scale factor from horizontal/vertical DPI, returning `0.0` when invalid.
#[must_use]
pub fn scale_from_dpi(dpi_x: u32, dpi_y: u32) -> f32 {
    let dpi = if dpi_x > 0 { dpi_x } else { dpi_y };
    if dpi > 0 {
        dpi as f32 / DEFAULT_DPI
    } else {
        0.0
    }
}

/// Decodes the display scale from a Win32 `WM_DPICHANGED` `wParam` (`LOWORD` = dpiX, `HIWORD` = dpiY).
#[must_use]
pub fn scale_from_dpi_wparam(wparam: usize) -> f32 {
    let dpi_x = (wparam & 0xFFFF) as u32;
    let dpi_y = ((wparam >> 16) & 0xFFFF) as u32;
    scale_from_dpi(dpi_x, dpi_y)
}

/// Validates and clamps a DPI-suggested window rectangle, matching C# `DesktopWindow.TryComputeDpiSuggestedRect`.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn try_compute_dpi_suggested_rect(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    min_width: i32,
    min_height: i32,
    is_maximized: bool,
    is_minimized: bool,
    is_fullscreen: bool,
    in_dpi_change: bool,
) -> Option<ScreenRect> {
    if in_dpi_change || is_maximized || is_minimized || is_fullscreen {
        return None;
    }
    let raw_width = right.saturating_sub(left);
    let raw_height = bottom.saturating_sub(top);
    if raw_width <= 0 || raw_height <= 0 {
        return None;
    }
    Some(ScreenRect::new(
        left,
        top,
        raw_width.max(min_width.max(1)),
        raw_height.max(min_height.max(1)),
    ))
}

/// Computes the target tiled window rectangle inside `work_area` (mirrors C# `DesktopWindow.ComputeTileBounds`).
#[must_use]
pub fn compute_tile_bounds(work_area: ScreenRect, kind: WindowTileKind) -> ScreenRect {
    if work_area.is_empty() {
        return ScreenRect::new(work_area.x, work_area.y, 0, 0);
    }
    let x = work_area.x;
    let y = work_area.y;
    let width = work_area.width;
    let height = work_area.height;
    match kind {
        WindowTileKind::LeftHalf => ScreenRect::new(x, y, (width / 2).max(1), height),
        WindowTileKind::RightHalf => {
            let left_w = width / 2;
            ScreenRect::new(x + left_w, y, (width - left_w).max(1), height)
        }
        WindowTileKind::TopHalf => ScreenRect::new(x, y, width, (height / 2).max(1)),
        WindowTileKind::BottomHalf => {
            let top_h = height / 2;
            ScreenRect::new(x, y + top_h, width, (height - top_h).max(1))
        }
        WindowTileKind::CenterStage => {
            let stage_w = ((width as f32) * 0.80)
                .round_ties_even()
                .clamp(1.0, width as f32) as i32;
            let stage_h = ((height as f32) * 0.86)
                .round_ties_even()
                .clamp(1.0, height as f32) as i32;
            ScreenRect::new(
                x + (width - stage_w) / 2,
                y + (height - stage_h) / 2,
                stage_w,
                stage_h,
            )
        }
        WindowTileKind::Fill => ScreenRect::new(x, y, width, height),
    }
}

/// Picks the work area of the screen a rectangle overlaps the most, or the nearest screen if disjoint
/// (mirrors C# `DesktopWindow.WorkAreaFor`).
#[must_use]
pub fn work_area_for(rect: ScreenRect, screens: &[(ScreenRect, ScreenRect)]) -> ScreenRect {
    let mut best: Option<usize> = None;
    let mut most: i64 = -1;
    let mut nearest = f64::MAX;
    for (idx, &(monitor, _work)) in screens.iter().enumerate() {
        let overlap = rect.intersect(monitor);
        let area = if overlap.is_empty() {
            0
        } else {
            i64::from(overlap.width) * i64::from(overlap.height)
        };
        let dx = 0i64
            .max(i64::from(monitor.x) - i64::from(rect.right()))
            .max(i64::from(rect.x) - i64::from(monitor.right())) as f64;
        let dy = 0i64
            .max(i64::from(monitor.y) - i64::from(rect.bottom()))
            .max(i64::from(rect.y) - i64::from(monitor.bottom())) as f64;
        let distance = dx * dx + dy * dy;
        if area > most || (area == 0 && most == 0 && distance < nearest) {
            best = Some(idx);
            most = area;
            nearest = distance;
        }
    }
    best.map_or_else(ScreenRect::default, |idx| screens[idx].1)
}

/// Region a maximized window is clipped to in window-local coordinates (mirrors C# `DesktopWindow.MaximisedRegion`).
#[must_use]
pub fn maximized_region(window: ScreenRect, work: ScreenRect) -> ScreenRect {
    let on = window.intersect(work);
    if on.is_empty() || on == window {
        return ScreenRect::default();
    }
    ScreenRect::new(on.x - window.x, on.y - window.y, on.width, on.height)
}

/// Clamps [`WindowBounds`] so its size respects `min_size` and its outer origin lands on
/// the nearest available monitor when `monitors` is non-empty.
#[must_use]
pub fn clamp_bounds_to_monitors(
    mut bounds: WindowBounds,
    monitors: &[ScreenRect],
    min_size: [u32; 2],
) -> WindowBounds {
    let min_w = min_size[0].max(1);
    let min_h = min_size[1].max(1);
    bounds.size = [bounds.size[0].max(min_w), bounds.size[1].max(min_h)];

    if monitors.is_empty() {
        return bounds;
    }

    let Some([px, py]) = bounds.position else {
        return bounds;
    };
    let rect = ScreenRect::new(
        px,
        py,
        i32::try_from(bounds.size[0]).unwrap_or(i32::MAX),
        i32::try_from(bounds.size[1]).unwrap_or(i32::MAX),
    );
    let pairs: Vec<(ScreenRect, ScreenRect)> = monitors.iter().map(|&m| (m, m)).collect();
    let target = work_area_for(rect, &pairs);
    if target.is_empty() {
        return bounds;
    }

    let clamped_w = bounds.size[0]
        .min(target.width.max(1) as u32)
        .max(min_w.min(target.width.max(1) as u32));
    let clamped_h = bounds.size[1]
        .min(target.height.max(1) as u32)
        .max(min_h.min(target.height.max(1) as u32));
    let max_x = target.right().saturating_sub(clamped_w as i32);
    let max_y = target.bottom().saturating_sub(clamped_h as i32);
    let clamped_x = px.clamp(target.x, max_x.max(target.x));
    let clamped_y = py.clamp(target.y, max_y.max(target.y));
    bounds.position = Some([clamped_x, clamped_y]);
    bounds.size = [clamped_w, clamped_h];
    bounds
}

/// [`clamp_bounds_to_monitors`] where windows are placed in points. The monitors come with their scale and in their own
/// pixels, as winit tells them, the answer is in points.
fn clamp_points_to_monitors(bounds: WindowBounds, monitors: &[(ScreenRect, f32)], min_size: [u32; 2]) -> WindowBounds {
    let points = |&(rect, scale): &(ScreenRect, f32)| {
        let scale = sanitize_scale_f32(scale);
        let [x, y, width, height] = [rect.x, rect.y, rect.width, rect.height].map(|v| (v as f32 / scale).round() as i32);
        ScreenRect::new(x, y, width, height)
    };
    let monitors: Vec<_> = monitors.iter().map(points).collect();
    clamp_bounds_to_monitors(bounds.at_scale(1.0), &monitors, min_size)
}

#[cfg(test)]
mod point_tests {
    use super::*;

    #[test]
    fn a_window_saved_on_one_screen_comes_back_as_large_on_another() {
        let saved = |position, size| WindowBounds { scale_factor: 2.0, ..WindowBounds::new(Some(position), size, false) };
        // The MacBook's own screen, and one of scale 1 to the right of it.
        let own = (ScreenRect::new(0, 0, 3024, 1964), 2.0);
        let other = (ScreenRect::new(1512, 0, 2560, 1440), 1.0);

        let on_own = clamp_points_to_monitors(saved([200, 100], [2000, 1400]), &[own, other], [480, 320]);
        assert_eq!((on_own.position, on_own.size), (Some([100, 50]), [1000, 700]));

        // From the edge of the first screen to the one beside it, with the point it had.
        let mut beside = WindowBounds::new(Some([1700, 200]), [1200, 800], false);
        beside.scale_factor = 1.0;
        let back = clamp_points_to_monitors(beside, &[own, other], [480, 320]);
        assert_eq!((back.position, back.size), (Some([1700, 200]), [1200, 800]));
        // The other screen is gone.
        let back = clamp_points_to_monitors(beside, &[own], [480, 320]);
        assert_eq!((back.position, back.size), (Some([312, 182]), [1200, 800]));
    }

    #[test]
    fn bounds_go_to_another_scale_and_back() {
        let at_two = WindowBounds { scale_factor: 2.0, ..WindowBounds::new(Some([-300, 40]), [1600, 1000], true) };
        let at_one = at_two.at_scale(1.0);
        assert_eq!((at_one.position, at_one.size, at_one.scale_factor), (Some([-150, 20]), [800, 500], 1.0));
        assert!(at_one.maximized);
        assert_eq!(at_one.at_scale(2.0), at_two);
    }
}

#[cfg(test)]
mod filled_tests {
    use super::*;

    #[test]
    fn a_window_is_maximised_while_it_is_where_that_has_put_it() {
        let place = |x, y, w, h| (Some(PhysicalPosition::new(x, y)), PhysicalSize::new(w, h));
        let (small, full) = (place(232, 142, 1280, 800), place(0, 66, 3024, 1898));
        let mut filled = Filled::default();
        assert!(!filled.is(&1, small));

        filled.put(1, full, small);
        assert!(filled.is(&1, full));
        assert!(!filled.is(&2, full));
        // Dragged away by its title, and pushed back.
        assert!(!filled.is(&1, place(40, 90, 3024, 1898)));
        assert!(filled.is(&1, full));

        assert_eq!(filled.take(&1), Some(small));
        assert!(!filled.is(&1, full));
        assert_eq!(filled.take(&1), None);

        for window in 0..100 {
            filled.put(window, full, small);
        }
        assert!(filled.is(&99, full));
        assert_eq!(filled.0.len(), Filled::<i32>::KEPT);
    }

    /// On macOS winit changes the frame of the window for the answer, which ends what the mouse does.
    #[test]
    fn nothing_but_this_file_asks_winit_whether_a_window_is_maximised() {
        fn look(folder: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    look(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.ends_with("desktop/bounds.rs")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let asks = |line: &&str| {
                        line.contains(".is_maximized()") || line.contains("window.set_maximized(")
                    };
                    found.extend(
                        text.lines()
                            .filter(asks)
                            .map(|line| format!("{}: {line}", path.display())),
                    );
                }
            }
        }
        let mut found = Vec::new();
        look(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "{found:#?}");
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;

    #[test]
    fn the_pointer_counts_from_the_corner_of_the_content() {
        let at = |corner: (i32, i32), screen: (i32, i32)| over(corner.into(), screen.into()).into();
        assert_eq!((100.0, 50.0), at((300, 200), (400, 250)));
        // On a screen left of the first one everything counts below zero.
        assert_eq!((120.0, 30.0), at((-1920, 40), (-1800, 70)));
        // Files can be held over the title, above the content.
        assert_eq!((10.0, -12.0), at((0, 31), (10, 19)));
    }
}
