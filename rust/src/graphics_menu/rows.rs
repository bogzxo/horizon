//! The rows a 2D game's graphics menu has, and what each of them asks of the engine.
//!
//! [`GraphicsState`] is what the game is running (the window's [`DisplaySettings`], the monitor it is on, the
//! [`RenderScale2D`] and the composition of the frame). [`build`] makes the [`Settings`] for it, [`reconcile`] keeps the
//! rows that depend on others in step (the resolutions of the monitor picked, the refresh rates of the resolution
//! picked), and [`wanted`] reads the staged rows back into the state the player asked for. [`requests`] is the
//! difference as the [`GraphicsRequest`]s the host carries out: a display change goes through the desktop command
//! queue, a scale or composition change into the frame's presentation.
//!
//! The portable scaler choices include bilinear, nearest, CAS, GSR 1 and FSR 1.

use crate::desktop::{
    DesktopCapabilities, DisplayId, DisplaySelector, DisplaySettings, FullscreenMode, MonitorInfo,
    VideoModeQuery,
};
use crate::pipeline2d::CompositionMode2D;
use crate::presentation::{
    FrameScalerMode, RenderScale2D, RenderScalePolicy2D, SMALLEST_RENDER_SCALE,
};

use super::model::{Fact, Kind, Preset, Setting, Settings, Tone};

pub const DISPLAY: &str = "Display";
pub const SCENE: &str = "Render scale";

pub const MONITOR: &str = "monitor";
pub const MODE: &str = "mode";
pub const RESOLUTION: &str = "resolution";
pub const REFRESH: &str = "refresh";
pub const VSYNC: &str = "vsync";
pub const FPS_CAP: &str = "fpsCap";
pub const POLICY: &str = "policy";
pub const SCALE: &str = "scale";
pub const SHORT_EDGE: &str = "shortEdge";
pub const SCALER: &str = "scaler";
pub const SHARPNESS: &str = "sharpness";
pub const FXAA: &str = "fxaa";
pub const COMPOSITION: &str = "composition";

pub(super) const MODES: [&str; 3] = ["Windowed", "Borderless", "Exclusive"];
pub(super) const POLICIES: [&str; 5] =
    ["Native", "Automatic", "Manual", "By density", "Adaptive"];
pub(super) const SCALERS: [&str; 5] = ["Bilinear", "Nearest", "CAS", "GSR 1", "FSR 1"];
pub(super) const COMPOSITIONS: [&str; 2] = ["UI at full size", "Whole frame"];
const SHORT_EDGES: [u32; 8] = [360, 480, 540, 720, 900, 1080, 1440, 2160];
const FPS_CAPS: [u32; 8] = [0, 30, 60, 90, 120, 144, 165, 240];
const STANDARD_SIZES: [[u32; 2]; 9] = [
    [800, 600],
    [1024, 768],
    [1280, 720],
    [1366, 768],
    [1600, 900],
    [1920, 1080],
    [2560, 1440],
    [3440, 1440],
    [3840, 2160],
];

/// What a host says it can do for the display rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphicsOptions {
    /// The window can be given a mode, a size and a monitor (a desktop; not a browser tab, where the page decides).
    pub display: bool,
    /// Exclusive fullscreen with a video mode.
    pub exclusive: bool,
}

impl GraphicsOptions {
    /// What a desktop host that says `capabilities` can offer on `monitors`.
    pub fn detect(capabilities: &DesktopCapabilities, monitors: &[MonitorInfo]) -> Self {
        let display = capabilities.borderless_fullscreen && !monitors.is_empty();
        Self {
            display,
            exclusive: display
                && monitors
                    .iter()
                    .any(|monitor| !monitor.video_modes.is_empty()),
        }
    }
}

/// What the game is running.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphicsState {
    pub display: DisplaySettings,
    /// The monitor the window is on, the one a fullscreen mode goes to.
    pub monitor: DisplayId,
    pub render_scale: RenderScale2D,
    pub composition: CompositionMode2D,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            display: DisplaySettings::default(),
            monitor: DisplayId(0),
            render_scale: RenderScale2D::native(),
            composition: CompositionMode2D::UiOverWorld,
        }
    }
}

/// A change of the running game the host carries out.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphicsRequest {
    /// Through `DesktopCommandQueue::apply_display`.
    Display(DisplaySettings),
    /// Into `Presentation2D::render_scale` and `Presentation2D::composition` of the frame.
    Scene {
        render_scale: RenderScale2D,
        composition: CompositionMode2D,
    },
}

fn monitor_name(monitor: &MonitorInfo) -> String {
    let name = monitor
        .name
        .clone()
        .unwrap_or_else(|| format!("Monitor {}", monitor.id.0 + 1));
    let size = format!("{} x {}", monitor.size[0], monitor.size[1]);
    if monitor.is_primary {
        format!("{name} ({size}, primary)")
    } else {
        format!("{name} ({size})")
    }
}

fn size_name(size: [u32; 2]) -> String {
    format!("{} x {}", size[0], size[1])
}

fn monitor_at(monitors: &[MonitorInfo], id: DisplayId) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|monitor| monitor.id == id)
        .or_else(|| monitors.first())
}

/// The sizes a monitor offers, largest first: its video modes, and for a window the usual sizes that fit it and
/// the size the window has now.
fn sizes(monitor: Option<&MonitorInfo>, current: [u32; 2], windowed: bool) -> Vec<[u32; 2]> {
    let mut sizes: Vec<[u32; 2]> = Vec::new();
    if let Some(monitor) = monitor {
        sizes.extend(
            monitor
                .video_modes
                .iter()
                .map(|mode| [mode.width, mode.height]),
        );
        if windowed {
            sizes.extend(
                STANDARD_SIZES
                    .iter()
                    .copied()
                    .filter(|size| size[0] <= monitor.size[0] && size[1] <= monitor.size[1]),
            );
        }
    }
    if windowed || sizes.is_empty() {
        sizes.push(current);
    }
    sizes.sort_by(|a, b| b[0].cmp(&a[0]).then(b[1].cmp(&a[1])));
    sizes.dedup();
    sizes
}

/// The refresh rates, in whole hertz, a monitor has at `size`, highest first.
fn refreshes(monitor: Option<&MonitorInfo>, size: [u32; 2]) -> Vec<u32> {
    let mut rates: Vec<u32> = monitor
        .map(|monitor| {
            monitor
                .video_modes
                .iter()
                .filter(|mode| [mode.width, mode.height] == size)
                .map(|mode| (mode.refresh_hz().round() as u32).max(1))
                .collect()
        })
        .unwrap_or_default();
    rates.sort_unstable_by(|a, b| b.cmp(a));
    rates.dedup();
    rates
}

fn mode_index(fullscreen: &FullscreenMode) -> usize {
    match fullscreen {
        FullscreenMode::Windowed => 0,
        FullscreenMode::Borderless(_) => 1,
        FullscreenMode::Exclusive { .. } => 2,
    }
}

fn policy_index(policy: RenderScalePolicy2D) -> usize {
    match policy {
        RenderScalePolicy2D::Native => 0,
        RenderScalePolicy2D::Automatic => 1,
        RenderScalePolicy2D::Manual => 2,
        RenderScalePolicy2D::Density => 3,
        RenderScalePolicy2D::Adaptive => 4,
    }
}

fn scaler_index(mode: Option<FrameScalerMode>) -> usize {
    match mode {
        Some(FrameScalerMode::Point) => 1,
        Some(FrameScalerMode::Cas) => 2,
        Some(FrameScalerMode::Gsr1) => 3,
        Some(FrameScalerMode::Fsr1) => 4,
        _ => 0,
    }
}

fn short_edge_index(edge: u32) -> usize {
    SHORT_EDGES
        .iter()
        .enumerate()
        .min_by_key(|(_, candidate)| candidate.abs_diff(edge))
        .map_or(0, |(at, _)| at)
}

fn fps_index(fps: f64) -> usize {
    FPS_CAPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (f64::from(**a) - fps)
                .abs()
                .total_cmp(&(f64::from(**b) - fps).abs())
        })
        .map_or(0, |(at, _)| at)
}

fn resolution_of(state: &GraphicsState, monitors: &[MonitorInfo]) -> [u32; 2] {
    match &state.display.fullscreen {
        FullscreenMode::Exclusive { mode, .. } => {
            mode.target_size.unwrap_or(state.display.window_size)
        }
        FullscreenMode::Borderless(_) => monitor_at(monitors, state.monitor)
            .map_or(state.display.window_size, |monitor| monitor.size),
        FullscreenMode::Windowed => state.display.window_size,
    }
}

/// The settings of a menu for what the game is running, with the presets of the scale rows.
pub fn build(
    state: &GraphicsState,
    monitors: &[MonitorInfo],
    options: GraphicsOptions,
) -> Settings {
    let mut items: Vec<Setting> = Vec::new();
    if options.display {
        let names: Vec<String> = monitors.iter().map(monitor_name).collect();
        let at = monitors
            .iter()
            .position(|monitor| monitor.id == state.monitor)
            .unwrap_or(0);
        items.push(
            Setting::choice(MONITOR, "Monitor", DISPLAY, names, at)
                .describe("The monitor a fullscreen mode goes to."),
        );
        let mut mode = Setting::choice(
            MODE,
            "Window mode",
            DISPLAY,
            MODES,
            mode_index(&state.display.fullscreen),
        )
        .describe(
            "A window, a borderless window the size of the monitor, or exclusive fullscreen.",
        );
        if !options.exclusive {
            mode = mode.choice_unavailable_because(2, "This display offers no video modes.");
        }
        items.push(mode);
        let monitor = monitor_at(monitors, state.monitor);
        let windowed = matches!(state.display.fullscreen, FullscreenMode::Windowed);
        let list = sizes(monitor, state.display.window_size, windowed);
        let names: Vec<String> = list.iter().copied().map(size_name).collect();
        let at = list
            .iter()
            .position(|size| *size == resolution_of(state, monitors))
            .unwrap_or(0);
        items.push(
            Setting::choice(RESOLUTION, "Resolution", DISPLAY, names, at)
                .describe("The size of the window, or the video mode of exclusive fullscreen."),
        );
        items.push(
            Setting::choice(REFRESH, "Refresh rate", DISPLAY, ["Highest"], 0)
                .describe("The refresh rate of an exclusive video mode."),
        );
        items.push(
            Setting::toggle(VSYNC, "Vertical sync", DISPLAY, state.display.vsync)
                .describe("Waits for the display, which stops tearing and caps the frame rate."),
        );
        let caps: Vec<String> = FPS_CAPS
            .iter()
            .map(|fps| {
                if *fps == 0 {
                    "Unlimited".to_owned()
                } else {
                    format!("{fps} fps")
                }
            })
            .collect();
        items.push(
            Setting::choice(
                FPS_CAP,
                "Frame rate cap",
                DISPLAY,
                caps,
                fps_index(state.display.frames_per_second),
            )
            .describe("The most frames a second the game draws."),
        );
    }

    let scale = &state.render_scale;
    items.push(
        Setting::choice(POLICY, "Render scale", SCENE, POLICIES, policy_index(scale.policy))
            .describe("How big the scene is drawn before it is scaled up to the window; the UI is not scaled."),
    );
    items.push(
        Setting::range(
            SCALE,
            "Scale",
            SCENE,
            SMALLEST_RENDER_SCALE * 100.0,
            100.0,
            5.0,
            scale.scale * 100.0,
        )
        .with_unit("%", 0)
        .with_default(100.0)
        .describe("A fraction of the window, for Manual."),
    );
    items.push(
        Setting::choice(
            SHORT_EDGE,
            "Short edge",
            SCENE,
            SHORT_EDGES.iter().map(|edge| format!("{edge}p")),
            short_edge_index(scale.short_edge),
        )
        .describe("The lines on the short side of the scene, for Automatic."),
    );
    items.push(
        Setting::choice(
            SCALER,
            "Scaler",
            SCENE,
            SCALERS,
            scaler_index(scale.scaler_mode),
        )
        .describe("How the scene is stretched to the window: smooth, crisp pixels, or sharpened."),
    );
    items.push(
        Setting::range(
            SHARPNESS,
            "Sharpness",
            SCENE,
            0.0,
            1.0,
            0.05,
            scale.sharpness,
        )
        .describe("Sharpening strength for CAS, GSR 1 and FSR 1."),
    );
    items.push(
        Setting::toggle(FXAA, "Edge smoothing (FXAA)", SCENE, scale.fxaa)
            .describe("Smooths the edges of the scene before it is scaled."),
    );
    items.push(
        Setting::choice(
            COMPOSITION,
            "Scaling applies to",
            SCENE,
            COMPOSITIONS,
            usize::from(state.composition == CompositionMode2D::WholeFrameOffscreen),
        )
        .describe("The scene alone, with the UI drawn crisp over it, or the whole frame."),
    );

    let presets = vec![
        Preset::new("Native", "Draw at the window's size")
            .with(POLICY, &[0.0])
            .with(FXAA, &[0.0]),
        Preset::new("Balanced", "720 lines, sharpened")
            .with(POLICY, &[1.0])
            .with(SHORT_EDGE, &[3.0])
            .with(SCALER, &[2.0]),
        Preset::new("Fast", "540 lines, sharpened")
            .with(POLICY, &[1.0])
            .with(SHORT_EDGE, &[2.0])
            .with(SCALER, &[2.0]),
    ];
    let mut settings = Settings::new(items, presets).expect("the rows have distinct ids");
    sync_running(&mut settings, state, monitors);
    settings
}

/// Keeps the rows that depend on others in step: the resolutions of the monitor and mode picked, the refresh rates of
/// the resolution picked, and which rows mean anything in the policy and mode picked. Call it after every change.
pub fn reconcile(settings: &mut Settings, monitors: &[MonitorInfo], running: &GraphicsState) {
    if settings.get(MODE).is_some() {
        let monitor_index = settings.get(MONITOR).map_or(0, |s| s.requested_index());
        let monitor = monitors.get(monitor_index);
        let mode = settings.get(MODE).map_or(0, |s| s.requested_index());
        let size_name_wanted = settings
            .get(RESOLUTION)
            .and_then(|s| s.choices.get(s.requested_index()).cloned());
        let running_name = settings
            .get(RESOLUTION)
            .and_then(|s| s.choices.get(s.running_index()).cloned());
        let list = sizes(monitor, running.display.window_size, mode == 0);
        let names: Vec<String> = list.iter().copied().map(size_name).collect();
        let same = settings
            .get(RESOLUTION)
            .is_some_and(|resolution| resolution.choices == names);
        if !same {
            // The choice staged stays when the new list has it; the one running stays as the one running.
            settings.set_choices(RESOLUTION, names, running_name.as_deref());
            if let Some(name) = size_name_wanted {
                if let Some(at) = settings
                    .get(RESOLUTION)
                    .and_then(|s| s.choices.iter().position(|c| *c == name))
                {
                    let _ = settings.stage(RESOLUTION, at as f32);
                }
            }
        }

        let size = settings
            .get(RESOLUTION)
            .and_then(|s| s.choices.get(s.requested_index()))
            .and_then(|name| parse_size(name))
            .unwrap_or(running.display.window_size);
        let rates = refreshes(monitor, size);
        let mut names = vec!["Highest".to_owned()];
        names.extend(rates.iter().map(|hz| format!("{hz} Hz")));
        let staged = settings
            .get(REFRESH)
            .and_then(|s| s.choices.get(s.requested_index()).cloned());
        if settings.get(REFRESH).is_some_and(|s| s.choices != names) {
            settings.set_choices(REFRESH, names, Some("Highest"));
            if let Some(name) = staged {
                if let Some(at) = settings
                    .get(REFRESH)
                    .and_then(|s| s.choices.iter().position(|c| *c == name))
                {
                    let _ = settings.stage(REFRESH, at as f32);
                }
            }
        }

        let windowed = mode == 0;
        let exclusive = mode == 2;
        settings.set_unavailable(
            MONITOR,
            windowed.then_some("The window stays where it is; pick a fullscreen mode to move it."),
        );
        settings.set_unavailable(
            RESOLUTION,
            (mode == 1).then_some("A borderless window is the size of the monitor."),
        );
        settings.set_unavailable(
            REFRESH,
            (!exclusive).then_some("Only exclusive fullscreen sets a refresh rate."),
        );
    }

    let policy = settings.get(POLICY).map_or(0, |s| s.requested_index());
    let scaler = settings.get(SCALER).map_or(0, |s| s.requested_index());
    settings.set_unavailable(SCALE, (policy != 2).then_some("Used by Manual."));
    settings.set_unavailable(SHORT_EDGE, (policy != 1).then_some("Used by Automatic."));
    settings.set_unavailable(
        SCALER,
        (policy == 0).then_some("Native draws at the window's size, nothing to scale."),
    );
    settings.set_unavailable(
        SHARPNESS,
        (policy == 0 || scaler < 2).then_some("Choose CAS, GSR 1 or FSR 1 for sharpening."),
    );
    settings.set_unavailable(
        COMPOSITION,
        (policy == 0).then_some("Native draws at the window's size, nothing to scale."),
    );
}

fn parse_size(text: &str) -> Option<[u32; 2]> {
    let (w, h) = text.split_once(" x ")?;
    Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
}

/// The state the staged rows ask for, on top of what runs now. A row that means nothing in the mode picked keeps
/// what runs.
pub fn wanted(
    settings: &Settings,
    running: &GraphicsState,
    monitors: &[MonitorInfo],
) -> GraphicsState {
    let mut next = running.clone();
    let req = |id: &str| settings.get(id).map(|s| s.requested());
    let index = |id: &str| settings.get(id).map(|s| s.requested_index());
    if settings.get(MODE).is_some() {
        let monitor = index(MONITOR)
            .and_then(|at| monitors.get(at))
            .or_else(|| monitor_at(monitors, running.monitor));
        if let Some(monitor) = monitor {
            next.monitor = monitor.id;
        }
        let size = settings
            .get(RESOLUTION)
            .and_then(|s| s.choices.get(s.requested_index()))
            .and_then(|name| parse_size(name))
            .unwrap_or(running.display.window_size);
        let rate = settings.get(REFRESH).and_then(|s| {
            let name = s.choices.get(s.requested_index())?;
            name.strip_suffix(" Hz")?.parse::<f64>().ok()
        });
        let display = DisplaySelector::Index(next.monitor);
        next.display.fullscreen = match index(MODE).unwrap_or(0) {
            1 => FullscreenMode::Borderless(display),
            2 => {
                let mut query = VideoModeQuery::resolution(size[0], size[1]);
                if let Some(hz) = rate {
                    query = query.with_refresh_hz(hz);
                }
                FullscreenMode::Exclusive {
                    display,
                    mode: query,
                }
            }
            _ => FullscreenMode::Windowed,
        };
        // The window keeps its own size while it is not the thing a size is asked of.
        if index(MODE) == Some(0) {
            next.display.window_size = size;
        }
        if let Some(vsync) = req(VSYNC) {
            next.display.vsync = vsync >= 0.5;
        }
        if let Some(at) = index(FPS_CAP) {
            next.display.frames_per_second = f64::from(FPS_CAPS[at.min(FPS_CAPS.len() - 1)]);
        }
    }

    let mut scale = running.render_scale;
    if let Some(at) = index(POLICY) {
        scale.policy = match at {
            1 => RenderScalePolicy2D::Automatic,
            2 => RenderScalePolicy2D::Manual,
            3 => RenderScalePolicy2D::Density,
            4 => RenderScalePolicy2D::Adaptive,
            _ => RenderScalePolicy2D::Native,
        };
    }
    if let Some(percent) = req(SCALE) {
        scale.scale = (percent / 100.0).clamp(SMALLEST_RENDER_SCALE, 1.0);
    }
    if let Some(at) = index(SHORT_EDGE) {
        scale.short_edge = SHORT_EDGES[at.min(SHORT_EDGES.len() - 1)];
    }
    if let Some(at) = index(SCALER) {
        scale.scaler_mode = Some(match at {
            1 => FrameScalerMode::Point,
            2 => FrameScalerMode::Cas,
            3 => FrameScalerMode::Gsr1,
            4 => FrameScalerMode::Fsr1,
            _ => FrameScalerMode::Linear,
        });
    }
    if let Some(sharpness) = req(SHARPNESS) {
        scale.sharpness = sharpness.clamp(0.0, 1.0);
    }
    if let Some(on) = req(FXAA) {
        scale.fxaa = on >= 0.5;
    }
    next.render_scale = scale.sanitized();
    if let Some(at) = index(COMPOSITION) {
        next.composition = if at == 1 {
            CompositionMode2D::WholeFrameOffscreen
        } else {
            CompositionMode2D::UiOverWorld
        };
    }
    next
}

/// The rows' running values for a state, to hand to `Settings::sync_running` after reading what the engine does.
pub fn running_values(state: &GraphicsState, monitors: &[MonitorInfo]) -> Vec<(&'static str, f32)> {
    let scale = &state.render_scale;
    let mut values = vec![
        (POLICY, policy_index(scale.policy) as f32),
        (SCALE, scale.scale * 100.0),
        (SHORT_EDGE, short_edge_index(scale.short_edge) as f32),
        (SCALER, scaler_index(scale.scaler_mode) as f32),
        (SHARPNESS, scale.sharpness),
        (FXAA, f32::from(u8::from(scale.fxaa))),
        (
            COMPOSITION,
            f32::from(u8::from(
                state.composition == CompositionMode2D::WholeFrameOffscreen,
            )),
        ),
    ];
    let _ = monitors;
    values.push((MODE, mode_index(&state.display.fullscreen) as f32));
    values.push((VSYNC, f32::from(u8::from(state.display.vsync))));
    values.push((FPS_CAP, fps_index(state.display.frames_per_second) as f32));
    values
}

/// Tells the settings what the game runs now, for every row, the monitor, resolution and refresh rate included, then
/// keeps the dependent rows in step. Staged values stay staged unless the game reached them.
pub fn sync_running(settings: &mut Settings, state: &GraphicsState, monitors: &[MonitorInfo]) {
    settings.sync_running(&running_values(state, monitors));
    if settings.get(MODE).is_some() {
        let at = monitors
            .iter()
            .position(|monitor| monitor.id == state.monitor)
            .unwrap_or(0);
        settings.sync_running(&[(MONITOR, at as f32)]);
        let monitor = monitors.get(at);
        let windowed = matches!(state.display.fullscreen, FullscreenMode::Windowed);
        let size = resolution_of(state, monitors);
        let list = sizes(monitor, state.display.window_size, windowed);
        let names: Vec<String> = list.iter().copied().map(size_name).collect();
        settings.set_choices(RESOLUTION, names, Some(&size_name(size)));
        let mut names = vec!["Highest".to_owned()];
        names.extend(refreshes(monitor, size).iter().map(|hz| format!("{hz} Hz")));
        let running = match &state.display.fullscreen {
            FullscreenMode::Exclusive { mode, .. } => mode
                .target_refresh_hz
                .map(|hz| format!("{} Hz", hz.round() as u32))
                .filter(|name| names.contains(name)),
            _ => None,
        };
        settings.set_choices(
            REFRESH,
            names,
            Some(running.as_deref().unwrap_or("Highest")),
        );
    }
    reconcile(settings, monitors, state);
}

/// Refreshes runtime display/monitor capabilities without rebuilding rows or moving focus/scroll.
pub fn refresh_capabilities(
    settings: &mut Settings,
    monitors: &[MonitorInfo],
    options: GraphicsOptions,
    running: &GraphicsState,
) {
    if settings.get(MODE).is_some() {
        let can_exclusive =
            options.exclusive && monitors.iter().any(|monitor| !monitor.video_modes.is_empty());
        settings.set_choice_unavailable(
            MODE,
            2,
            (!can_exclusive).then_some("This display offers no video modes."),
        );
    }
    sync_running(settings, running, monitors);
}

/// The requests that take the game from `from` to `to`, only for the parts that differ.
pub fn requests(from: &GraphicsState, to: &GraphicsState) -> Vec<GraphicsRequest> {
    let mut requests = Vec::new();
    if from.display != to.display || from.monitor != to.monitor {
        requests.push(GraphicsRequest::Display(to.display.clone()));
    }
    if from.render_scale != to.render_scale || from.composition != to.composition {
        requests.push(GraphicsRequest::Scene {
            render_scale: to.render_scale,
            composition: to.composition,
        });
    }
    requests
}

/// What the engine reports about the scale it ended up with: the plan for the output, as lines for the menu.
pub fn facts(
    state: &GraphicsState,
    output: [u32; 2],
    plan: Option<&crate::presentation::RenderScalePlan2D>,
) -> Vec<Fact> {
    let mut facts = Vec::new();
    facts.push(Fact::new("Window", size_name(output), Tone::Neutral));
    if let Some(plan) = plan {
        let tone = if plan.fallback.is_some() {
            Tone::Warning
        } else if plan.active() {
            Tone::Good
        } else {
            Tone::Neutral
        };
        facts.push(Fact::new("Scene", size_name(plan.scene_extent), tone));
        facts.push(Fact::new(
            "Scale",
            format!("{:.0}%", plan.effective_scale * 100.0),
            Tone::Neutral,
        ));
        if let Some(reason) = plan.fallback {
            facts.push(Fact::new("Fallback", reason, Tone::Warning));
        }
    }
    facts.push(Fact::new(
        "Frame rate",
        if state.display.frames_per_second > 0.0 {
            format!("capped at {:.0} fps", state.display.frames_per_second)
        } else {
            "not capped".to_owned()
        },
        Tone::Neutral,
    ));
    facts
}

/// Whether a setting is one the display rows own.
pub fn is_display(setting: &Setting) -> bool {
    setting.group == DISPLAY
}

/// Whether a kind is a number a slider shows.
pub fn is_slider(setting: &Setting) -> bool {
    setting.kind == Kind::Range
}
