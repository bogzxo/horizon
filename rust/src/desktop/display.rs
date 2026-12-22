//! Type-safe monitor/refresh enumeration, display timing, selection, and fullscreen modes.

use glam::Vec2;
use std::time::Duration;
use winit::{
    event_loop::ActiveEventLoop,
    monitor::{MonitorHandle, VideoModeHandle},
    window::{Fullscreen, Window},
};

/// Opaque typed index for a monitor returned by [`enumerate_monitors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayId(pub usize);

/// Pixel-space desktop rectangle (outer origin and physical extent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    #[must_use]
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[must_use]
    pub const fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        }
    }

    #[must_use]
    pub const fn right(self) -> i32 {
        self.x.saturating_add(self.width)
    }

    #[must_use]
    pub const fn bottom(self) -> i32 {
        self.y.saturating_add(self.height)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    #[must_use]
    pub const fn contains_point(self, px: i32, py: i32) -> bool {
        !self.is_empty() && px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            Self::default()
        } else {
            Self::from_ltrb(left, top, right, bottom)
        }
    }
}

/// Snapshot of a fullscreen video mode advertised by a monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoModeInfo {
    pub width: u32,
    pub height: u32,
    pub refresh_rate_millihertz: u32,
    pub bit_depth: u16,
}

impl VideoModeInfo {
    #[must_use]
    pub fn from_winit(mode: &VideoModeHandle) -> Self {
        let size = mode.size();
        Self {
            width: size.width,
            height: size.height,
            refresh_rate_millihertz: mode.refresh_rate_millihertz(),
            bit_depth: mode.bit_depth(),
        }
    }

    #[must_use]
    pub fn refresh_hz(&self) -> f64 {
        DisplayTimingInfo::hertz(self.refresh_rate_millihertz, 1000)
    }

    #[must_use]
    pub fn aspect_ratio(&self) -> f32 {
        if self.height == 0 {
            1.0
        } else {
            self.width as f32 / self.height as f32
        }
    }
}

/// Snapshot of a connected monitor's geometry, scale, refresh rate, and video modes.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    pub id: DisplayId,
    pub name: Option<String>,
    pub position: [i32; 2],
    pub size: [u32; 2],
    pub scale_factor: f64,
    pub refresh_rate_millihertz: Option<u32>,
    pub is_primary: bool,
    pub video_modes: Vec<VideoModeInfo>,
}

impl MonitorInfo {
    #[must_use]
    pub fn from_winit(index: usize, monitor: &MonitorHandle, is_primary: bool) -> Self {
        let pos = monitor.position();
        let size = monitor.size();
        let mut video_modes: Vec<VideoModeInfo> = monitor
            .video_modes()
            .map(|mode| VideoModeInfo::from_winit(&mode))
            .collect();
        video_modes.sort_by(|a, b| {
            b.width
                .cmp(&a.width)
                .then_with(|| b.height.cmp(&a.height))
                .then_with(|| b.refresh_rate_millihertz.cmp(&a.refresh_rate_millihertz))
                .then_with(|| b.bit_depth.cmp(&a.bit_depth))
        });
        Self {
            id: DisplayId(index),
            name: monitor.name(),
            position: [pos.x, pos.y],
            size: [size.width, size.height],
            scale_factor: sanitize_scale_f64(monitor.scale_factor()),
            refresh_rate_millihertz: monitor.refresh_rate_millihertz(),
            is_primary,
            video_modes,
        }
    }

    #[must_use]
    pub fn refresh_hz(&self) -> Option<f64> {
        self.refresh_rate_millihertz
            .filter(|&mhz| mhz > 0)
            .map(|mhz| DisplayTimingInfo::hertz(mhz, 1000))
    }

    /// What the monitor leaves for windows, the taskbar's room left out where a
    /// [`super::WorkAreaProvider`] says so, the whole monitor where none does.
    #[must_use]
    pub fn work_area(&self) -> ScreenRect {
        super::workarea::PlatformWorkArea::of(self.bounds_rect())
    }

    #[must_use]
    pub fn bounds_rect(&self) -> ScreenRect {
        ScreenRect::new(
            self.position[0],
            self.position[1],
            i32::try_from(self.size[0]).unwrap_or(i32::MAX),
            i32::try_from(self.size[1]).unwrap_or(i32::MAX),
        )
    }

    #[must_use]
    pub fn timing_info(&self) -> DisplayTimingInfo {
        match self.refresh_hz() {
            Some(hz) => DisplayTimingInfo::from_rates(hz, 0., false),
            None => DisplayTimingInfo::UNKNOWN,
        }
    }
}

/// Display refresh capabilities (mirrors C# `Horizon.Platform.DisplayTimingInfo`).
///
/// Note: `winit` does not expose VRR minimum refresh rates or adaptive-sync flags
/// directly, so [`DisplayTimingInfo::from_monitor`] reports fixed-rate bounds from
/// `MonitorHandle::refresh_rate_millihertz` until platform-specific VRR queries exist.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayTimingInfo {
    pub refresh_hz: f64,
    pub min_refresh_hz: f64,
    pub variable_refresh: bool,
}

impl DisplayTimingInfo {
    /// Convert a rational display rate without rounding fractional frequencies.
    /// A missing denominator means the display did not report a usable rate.
    #[must_use]
    pub fn hertz(numerator: u32, denominator: u32) -> f64 {
        if denominator == 0 {
            0.
        } else {
            f64::from(numerator) / f64::from(denominator)
        }
    }

    /// A boosted display path spans two rates only when the host explicitly
    /// reports boost and a higher physical rate. An ordinary monitor is fixed.
    #[must_use]
    pub fn from_rates(path_hz: f64, physical_hz: f64, boost: bool) -> Self {
        if !path_hz.is_finite() || path_hz <= 0. {
            Self::UNKNOWN
        } else if boost && physical_hz.is_finite() && physical_hz > path_hz {
            Self::new(physical_hz, path_hz, true)
        } else {
            Self::new(path_hz, path_hz, false)
        }
    }

    pub const UNKNOWN: Self = Self {
        refresh_hz: 0.0,
        min_refresh_hz: 0.0,
        variable_refresh: false,
    };

    #[must_use]
    pub const fn new(refresh_hz: f64, min_refresh_hz: f64, variable_refresh: bool) -> Self {
        Self {
            refresh_hz,
            min_refresh_hz,
            variable_refresh,
        }
    }

    #[must_use]
    pub fn is_known(self) -> bool {
        self.refresh_hz.is_finite() && self.refresh_hz > 0.0
    }

    /// Parses a `HORIZON_DISPLAY_HZ` override value (`1.0..=1000.0`).
    #[must_use]
    pub fn parse_display_hz_override(value: &str) -> Option<f64> {
        let hz = value.trim().parse::<f64>().ok()?;
        (hz.is_finite() && (1.0..=1000.0).contains(&hz)).then_some(hz)
    }

    /// Returns the effective refresh rate, honoring `HORIZON_DISPLAY_HZ` when set.
    #[must_use]
    pub fn effective_refresh_hz(self) -> Option<f64> {
        Self::refresh_override().or_else(|| self.is_known().then_some(self.refresh_hz))
    }

    pub(crate) fn refresh_override() -> Option<f64> {
        env_var("HORIZON_DISPLAY_HZ")
            .as_deref()
            .and_then(Self::parse_display_hz_override)
    }

    #[must_use]
    pub fn from_monitor(monitor: &MonitorHandle) -> Self {
        match monitor.refresh_rate_millihertz().filter(|&mhz| mhz > 0) {
            Some(mhz) => Self::from_rates(Self::hertz(mhz, 1000), 0., false),
            None => Self::UNKNOWN,
        }
    }
}

/// Publishes [`DisplayTimingInfo`] snapshots once per distinct change.
pub struct DisplayTimingHub {
    current: DisplayTimingInfo,
    listeners: Vec<Box<dyn FnMut(DisplayTimingInfo) + Send>>,
}

impl Default for DisplayTimingHub {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplayTimingHub {
    #[must_use]
    pub fn new() -> Self {
        Self {
            current: DisplayTimingInfo::UNKNOWN,
            listeners: Vec::new(),
        }
    }

    #[must_use]
    pub const fn current(&self) -> DisplayTimingInfo {
        self.current
    }

    pub fn subscribe(&mut self, listener: impl FnMut(DisplayTimingInfo) + Send + 'static) {
        self.listeners.push(Box::new(listener));
    }

    /// Updates the cached timing snapshot and notifies subscribers only if it changed.
    pub fn publish(&mut self, next: DisplayTimingInfo) -> bool {
        if self.current == next {
            return false;
        }
        self.current = next;
        for listener in &mut self.listeners {
            // Like WindowManager.PublishDisplayTiming, commit before notifying,
            // with no lock held. Abort-only targets cannot recover from panics.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(next)));
        }
        true
    }
}

/// Color gamut reported for the active display or swapchain (mirrors C# `DisplayColorGamut`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DisplayColorGamut {
    #[default]
    Srgb = 0,
    DisplayP3 = 1,
    Rec2020 = 2,
    ExtendedLinearSrgb = 3,
}

/// HDR/EDR and color gamut snapshot (mirrors C# `DisplayColorInfo`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayColorInfo {
    pub is_hdr_active: bool,
    pub current_headroom: f32,
    pub max_potential_headroom: f32,
    pub sdr_white_nits: f32,
    pub gamut: DisplayColorGamut,
}

impl Default for DisplayColorInfo {
    fn default() -> Self {
        Self::SDR
    }
}

impl DisplayColorInfo {
    pub const SDR: Self = Self {
        is_hdr_active: false,
        current_headroom: 1.0,
        max_potential_headroom: 1.0,
        sdr_white_nits: 80.0,
        gamut: DisplayColorGamut::Srgb,
    };

    #[must_use]
    pub fn effective_headroom(self) -> f32 {
        if self.is_hdr_active && self.current_headroom.is_finite() {
            self.current_headroom.max(1.0)
        } else {
            1.0
        }
    }
}

/// Type-safe monitor selection target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DisplaySelector {
    #[default]
    Current,
    Primary,
    Index(DisplayId),
    Named(String),
    ContainingPoint([i32; 2]),
    NearestRect(ScreenRect),
}

/// Query parameters for choosing an exclusive fullscreen video mode.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VideoModeQuery {
    pub target_size: Option<[u32; 2]>,
    pub target_refresh_hz: Option<f64>,
    pub min_bit_depth: Option<u16>,
    pub prefer_highest_refresh: bool,
}

impl VideoModeQuery {
    #[must_use]
    pub const fn desktop_native() -> Self {
        Self {
            target_size: None,
            target_refresh_hz: None,
            min_bit_depth: None,
            prefer_highest_refresh: true,
        }
    }

    #[must_use]
    pub const fn resolution(width: u32, height: u32) -> Self {
        Self {
            target_size: Some([width, height]),
            target_refresh_hz: None,
            min_bit_depth: None,
            prefer_highest_refresh: true,
        }
    }

    #[must_use]
    pub const fn with_refresh_hz(mut self, hz: f64) -> Self {
        self.target_refresh_hz = Some(hz);
        self.prefer_highest_refresh = false;
        self
    }

    #[must_use]
    pub const fn with_min_bit_depth(mut self, bits: u16) -> Self {
        self.min_bit_depth = Some(bits);
        self
    }

    /// Picks the best matching mode index from `modes` deterministically.
    #[must_use]
    pub fn select_index(&self, modes: &[VideoModeInfo]) -> Option<usize> {
        let mut best: Option<(usize, (u8, u64, u64, u32, u16))> = None;
        for (idx, mode) in modes.iter().enumerate() {
            if let Some(min_bits) = self.min_bit_depth
                && mode.bit_depth < min_bits
            {
                continue;
            }
            let size_penalty = match self.target_size {
                Some([tw, th]) => {
                    let dw = u64::from(mode.width.abs_diff(tw));
                    let dh = u64::from(mode.height.abs_diff(th));
                    dw * dw + dh * dh
                }
                None => 0,
            };
            let refresh_penalty = match self.target_refresh_hz {
                Some(hz) if hz.is_finite() && hz > 0.0 => {
                    let target_mhz = (hz * 1000.0).round().max(0.0) as u64;
                    u64::from(mode.refresh_rate_millihertz).abs_diff(target_mhz)
                }
                _ => 0,
            };
            let exact_size_rank = u8::from(
                self.target_size
                    .is_some_and(|[tw, th]| mode.width != tw || mode.height != th),
            );
            let refresh_score = if self.prefer_highest_refresh || self.target_refresh_hz.is_none() {
                u32::MAX.saturating_sub(mode.refresh_rate_millihertz)
            } else {
                0
            };
            let depth_score = u16::MAX.saturating_sub(mode.bit_depth);
            let key = (
                exact_size_rank,
                size_penalty,
                refresh_penalty,
                refresh_score,
                depth_score,
            );
            let replace = match best {
                None => true,
                Some((_, best_key)) => key < best_key,
            };
            if replace {
                best = Some((idx, key));
            }
        }
        best.map(|(idx, _)| idx)
    }

    /// Selects a concrete `winit` video mode handle on `monitor`.
    #[must_use]
    pub fn select_handle(&self, monitor: &MonitorHandle) -> Option<VideoModeHandle> {
        let handles: Vec<VideoModeHandle> = monitor.video_modes().collect();
        let infos: Vec<VideoModeInfo> = handles.iter().map(VideoModeInfo::from_winit).collect();
        let idx = self.select_index(&infos)?;
        handles.into_iter().nth(idx)
    }
}

/// Requested fullscreen presentation mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum FullscreenMode {
    #[default]
    Windowed,
    Borderless(DisplaySelector),
    Exclusive {
        display: DisplaySelector,
        mode: VideoModeQuery,
    },
}

/// Actual fullscreen mode applied by the platform window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullscreenOutcome {
    Windowed,
    Borderless,
    Exclusive,
    /// Exclusive mode was requested, but no video mode matched or the platform
    /// does not expose exclusive modes (e.g. Wayland/Web), so borderless was used.
    FallbackBorderless,
    Unsupported,
}

/// Dynamic display configuration (mirrors C# `Horizon.Core.DisplaySettings`).
#[derive(Clone, Debug, PartialEq)]
pub struct DisplaySettings {
    pub fullscreen: FullscreenMode,
    pub window_size: [u32; 2],
    pub vsync: bool,
    pub frames_per_second: f64,
    pub scale_to_display: bool,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            fullscreen: FullscreenMode::Windowed,
            window_size: [1280, 720],
            vsync: true,
            frames_per_second: 0.0,
            scale_to_display: false,
        }
    }
}

impl DisplaySettings {
    #[must_use]
    pub fn frame_period(&self) -> Option<Duration> {
        (self.frames_per_second.is_finite() && self.frames_per_second > 0.0)
            .then(|| Duration::from_secs_f64(1.0 / self.frames_per_second))
    }

    #[must_use]
    pub fn effective_vsync(&self) -> bool {
        match env_var("HORIZON_VSYNC")
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("off" | "0" | "false") => false,
            Some("on" | "1" | "true") => true,
            _ => self.vsync,
        }
    }

    #[must_use]
    pub fn present_mode(&self) -> wgpu::PresentMode {
        if self.effective_vsync() {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        }
    }
}

/// Atomic snapshot of viewport, window, point, and screen sizes (mirrors C# `DisplayState` / `PlatformDisplay`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayState {
    pub viewport_size: Vec2,
    pub window_size: Vec2,
    pub point_size: Vec2,
    pub screen_size: Vec2,
    pub pixel_scale: Vec2,
    pub display_scale: f32,
}

impl Default for DisplayState {
    fn default() -> Self {
        Self::of(Vec2::new(1280.0, 720.0))
    }
}

impl DisplayState {
    #[must_use]
    pub const fn of(size: Vec2) -> Self {
        Self {
            viewport_size: size,
            window_size: size,
            point_size: size,
            screen_size: size,
            pixel_scale: Vec2::ONE,
            display_scale: 1.0,
        }
    }

    #[must_use]
    pub fn aspect_ratio(&self) -> f32 {
        if self.viewport_size.y > 0.0 {
            self.viewport_size.x / self.viewport_size.y
        } else {
            1.0
        }
    }

    #[must_use]
    pub fn from_window(window: &Window) -> Self {
        let inner = window.inner_size();
        let scale = sanitize_scale_f32(window.scale_factor() as f32);
        let viewport_size = Vec2::new(inner.width as f32, inner.height as f32);
        let point_size = viewport_size / scale;
        let screen_size = window
            .current_monitor()
            .map(|m| {
                let s = m.size();
                Vec2::new(s.width as f32, s.height as f32)
            })
            .unwrap_or(viewport_size);
        Self {
            viewport_size,
            window_size: viewport_size,
            point_size,
            screen_size,
            pixel_scale: Vec2::splat(scale),
            display_scale: scale,
        }
    }
}

/// Enumerates all monitors visible to `window`.
#[must_use]
pub fn enumerate_monitors(window: &Window) -> Vec<MonitorInfo> {
    let primary = window.primary_monitor();
    window
        .available_monitors()
        .enumerate()
        .map(|(index, monitor)| {
            let is_primary = primary.as_ref().is_some_and(|p| p == &monitor);
            MonitorInfo::from_winit(index, &monitor, is_primary)
        })
        .collect()
}

/// Enumerates all monitors visible to `event_loop`.
#[must_use]
pub fn enumerate_monitors_in_loop(event_loop: &ActiveEventLoop) -> Vec<MonitorInfo> {
    let primary = event_loop.primary_monitor();
    event_loop
        .available_monitors()
        .enumerate()
        .map(|(index, monitor)| {
            let is_primary = primary.as_ref().is_some_and(|p| p == &monitor);
            MonitorInfo::from_winit(index, &monitor, is_primary)
        })
        .collect()
}

/// Resolves a [`DisplaySelector`] against `window`.
#[must_use]
pub fn select_monitor_from_window(
    window: &Window,
    selector: &DisplaySelector,
) -> Option<MonitorHandle> {
    let handles: Vec<MonitorHandle> = window.available_monitors().collect();
    select_monitor_from_handles(
        &handles,
        window.current_monitor(),
        window.primary_monitor(),
        selector,
    )
}

/// Resolves a [`DisplaySelector`] against `event_loop`.
#[must_use]
pub fn select_monitor_from_loop(
    event_loop: &ActiveEventLoop,
    selector: &DisplaySelector,
) -> Option<MonitorHandle> {
    let handles: Vec<MonitorHandle> = event_loop.available_monitors().collect();
    select_monitor_from_handles(&handles, None, event_loop.primary_monitor(), selector)
}

fn select_monitor_from_handles(
    handles: &[MonitorHandle],
    current: Option<MonitorHandle>,
    primary: Option<MonitorHandle>,
    selector: &DisplaySelector,
) -> Option<MonitorHandle> {
    match selector {
        DisplaySelector::Current => current.or(primary).or_else(|| handles.first().cloned()),
        DisplaySelector::Primary => primary.or(current).or_else(|| handles.first().cloned()),
        DisplaySelector::Index(id) => handles.get(id.0).cloned(),
        DisplaySelector::Named(query) => handles
            .iter()
            .find(|m| m.name().as_deref() == Some(query.as_str()))
            .or_else(|| {
                let q = query.to_ascii_lowercase();
                handles.iter().find(|m| {
                    m.name()
                        .is_some_and(|name| name.to_ascii_lowercase().contains(&q))
                })
            })
            .cloned(),
        DisplaySelector::ContainingPoint([px, py]) => handles
            .iter()
            .find(|m| monitor_rect(m).contains_point(*px, *py))
            .cloned(),
        DisplaySelector::NearestRect(rect) => {
            let mut best: Option<(usize, (i64, u64))> = None;
            for (idx, m) in handles.iter().enumerate() {
                let mr = monitor_rect(m);
                let overlap = rect.intersect(mr);
                let area = if overlap.is_empty() {
                    0
                } else {
                    i64::from(overlap.width) * i64::from(overlap.height)
                };
                let dx = 0i64
                    .max(i64::from(mr.x) - i64::from(rect.right()))
                    .max(i64::from(rect.x) - i64::from(mr.right()));
                let dy = 0i64
                    .max(i64::from(mr.y) - i64::from(rect.bottom()))
                    .max(i64::from(rect.y) - i64::from(mr.bottom()));
                let dist = (dx as u64) * (dx as u64) + (dy as u64) * (dy as u64);
                let better = match best {
                    None => true,
                    Some((_, (best_area, best_dist))) => {
                        area > best_area || (area == best_area && dist < best_dist)
                    }
                };
                if better {
                    best = Some((idx, (area, dist)));
                }
            }
            best.and_then(|(idx, _)| handles.get(idx).cloned())
        }
    }
}

/// Applies [`FullscreenMode`] to `window`, falling back to borderless when exclusive
/// video mode enumeration is unavailable on the target platform.
pub fn apply_fullscreen_mode(window: &Window, mode: &FullscreenMode) -> FullscreenOutcome {
    match mode {
        FullscreenMode::Windowed => {
            window.set_fullscreen(None);
            FullscreenOutcome::Windowed
        }
        FullscreenMode::Borderless(selector) => {
            let monitor = select_monitor_from_window(window, selector);
            window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
            if cfg!(target_arch = "wasm32") && window.fullscreen().is_none() {
                // Browsers reject fullscreen without transient user activation.
                FullscreenOutcome::Unsupported
            } else {
                FullscreenOutcome::Borderless
            }
        }
        FullscreenMode::Exclusive { display, mode } => {
            let monitor = select_monitor_from_window(window, display);
            if let Some(video_mode) = monitor.as_ref().and_then(|m| mode.select_handle(m)) {
                window.set_fullscreen(Some(Fullscreen::Exclusive(video_mode)));
                FullscreenOutcome::Exclusive
            } else {
                window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
                if cfg!(target_arch = "wasm32") && window.fullscreen().is_none() {
                    FullscreenOutcome::Unsupported
                } else {
                    FullscreenOutcome::FallbackBorderless
                }
            }
        }
    }
}

#[must_use]
pub(crate) fn monitor_rect(monitor: &MonitorHandle) -> ScreenRect {
    let pos = monitor.position();
    let size = monitor.size();
    ScreenRect::new(
        pos.x,
        pos.y,
        i32::try_from(size.width).unwrap_or(i32::MAX),
        i32::try_from(size.height).unwrap_or(i32::MAX),
    )
}

#[must_use]
pub(crate) fn sanitize_scale_f32(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[must_use]
pub(crate) fn sanitize_scale_f64(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

pub(crate) fn env_var(name: &str) -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::var(name).ok().filter(|v| !v.trim().is_empty())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        None
    }
}
