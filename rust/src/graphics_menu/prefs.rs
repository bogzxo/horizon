//! The graphics preferences, kept as HIDL (needs the `assets` feature, which brings the HIDL runtime).
//!
//! `RenderScalePreferences` of C# stores the render scale the player chose as `let renderScale = { .. };` and this
//! reads and writes the same keys and names, so a file made by one is read by the other where the engines agree:
//!
//! | key | values |
//! | :-- | :-- |
//! | `policy` | `Automatic`, `Density`, `Native`, `Manual`, `Adaptive` |
//! | `scale` | 0.25 to 1 |
//! | `shortEdge` | a whole number, 16 to 16384 |
//! | `upscaler` | `Cas`, `Bilinear`, `Nearest`, `Gsr1`, `Fsr1` |
//! | `sharpness` | 0 to 1 |
//! | `composition` | `NativeOverlay`, `WholeFrame` |
//! | `adaptiveTargetGpuMs` | 0.5 to 1000 (written when `policy` is `Adaptive`, C#-compatible key) |
//! | `adaptiveMinScale` / `adaptiveMaxScale` / `adaptiveInitialScale` | 0.25 to 1 (optional `adaptiveInitialScale`, or `null`) |
//! | `adaptiveStep` / `adaptiveMaxStepDown` / `adaptiveMaxStepUp` | step bounds for `AdaptiveRenderScale` |
//! | `adaptiveScaleDownThresholdRatio` / `adaptiveScaleUpThresholdRatio` | hysteresis ratios |
//! | `adaptiveScaleDownSamples` / `adaptiveScaleUpSamples` | confirmation counts (whole numbers) |
//! | `adaptiveScaleDownCooldownFrames` / `adaptiveScaleUpCooldownFrames` | cooldown counts (whole numbers) |
//! | `adaptiveSmoothing` / `adaptiveMaxValidGpuMs` | EMA weight in `(0, 1]` and spike cap in `(0, 10000]` |
//!
//! Reference exceptions: an `upscaler` of `Custom` is a script upscaler the engine does not
//! have; it reads as `Cas` and says so in `problems`, nothing fails. The legacy environment-style
//! file next to a `.hor` file is not read. A value that is out of range or of the wrong kind is an
//! error naming the key, as in C#. Unknown keys in a valid existing object are preserved across
//! saves; malformed existing files are never overwritten by a save. No-op saves retain comments and
//! formatting verbatim (rewriting comments on modified files requires HIDL writer support).
//!
//! The display (monitor, mode, size, sync, frame cap) is the Rust menu's own and is kept apart, as
//! `let display = { .. };`.
//!
//! Files go through a [`StorageBackend`], so a test (or a program that keeps its files somewhere else) gives its own;
//! saves replace the old file only after a complete write.

use std::io::Write;
use std::path::{Path, PathBuf};

use horizon_hidl::Value;

use crate::desktop::{
    DisplayId, DisplaySelector, DisplaySettings, FullscreenMode, PlatformStorage, StorageBackend,
    VideoModeQuery,
};
use crate::pipeline2d::CompositionMode2D;
use crate::presentation::{
    AdaptiveRenderScale, FEWEST_SHORT_EDGE, FrameScalerMode, RenderScale2D, RenderScalePolicy2D,
    SMALLEST_RENDER_SCALE,
};

use super::rows::GraphicsState;

const RENDER_SCALE: &str = "renderScale";
const DISPLAY: &str = "display";
const ADAPTIVE_KEYS: &[&str] = &[
    "adaptiveTargetGpuMs",
    "adaptiveMinScale",
    "adaptiveMaxScale",
    "adaptiveInitialScale",
    "adaptiveStep",
    "adaptiveMaxStepDown",
    "adaptiveMaxStepUp",
    "adaptiveScaleDownThresholdRatio",
    "adaptiveScaleUpThresholdRatio",
    "adaptiveScaleDownSamples",
    "adaptiveScaleUpSamples",
    "adaptiveScaleDownCooldownFrames",
    "adaptiveScaleUpCooldownFrames",
    "adaptiveSmoothing",
    "adaptiveMaxValidGpuMs",
];

/// Appends `.hor` to a path that has no extension, as `UIPreferenceFile` does.
pub fn preference_path(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let has_extension = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.rfind('.').is_some_and(|at| at + 1 < name.len()));
    if has_extension {
        path.to_path_buf()
    } else {
        let mut named = path.as_os_str().to_os_string();
        named.push(".hor");
        PathBuf::from(named)
    }
}

pub(super) fn read_text(
    backend: &dyn StorageBackend,
    path: &Path,
) -> Result<Option<String>, String> {
    if !backend.exists(path) {
        return Ok(None);
    }
    let bytes = backend.read(path).map_err(|error| error.to_string())?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{} is not UTF-8 text.", path.display()))
}

pub(super) fn write_text(
    backend: &dyn StorageBackend,
    path: &Path,
    text: &str,
) -> Result<(), String> {
    let mut write = backend
        .begin_write(path)
        .map_err(|error| error.to_string())?;
    write
        .write_all(text.as_bytes())
        .map_err(|error| error.to_string())?;
    write.commit().map_err(|error| error.to_string())
}

fn text(name: &str) -> Value {
    Value::String(name.to_owned())
}

fn number(value: f64) -> Value {
    Value::Number(value)
}

// ---- render scale ---------------------------------------------------------------------------------------------------

fn policy_name(policy: RenderScalePolicy2D) -> &'static str {
    match policy {
        RenderScalePolicy2D::Native => "Native",
        RenderScalePolicy2D::Manual => "Manual",
        RenderScalePolicy2D::Automatic => "Automatic",
        RenderScalePolicy2D::Density => "Density",
        RenderScalePolicy2D::Adaptive => "Adaptive",
    }
}

fn scaler_name(mode: Option<FrameScalerMode>) -> &'static str {
    match mode {
        Some(FrameScalerMode::Point) => "Nearest",
        Some(FrameScalerMode::Cas) => "Cas",
        Some(FrameScalerMode::Gsr1) => "Gsr1",
        Some(FrameScalerMode::Fsr1) => "Fsr1",
        _ => "Bilinear",
    }
}

/// The `renderScale` object of a scale and a composition.
pub fn render_scale_value(scale: &RenderScale2D, composition: CompositionMode2D) -> Value {
    let scale = scale.sanitized();
    let mut entries = vec![
        ("policy".into(), text(policy_name(scale.policy))),
        ("scale".into(), number(f64::from(scale.scale))),
        ("shortEdge".into(), number(f64::from(scale.short_edge))),
        ("upscaler".into(), text(scaler_name(scale.scaler_mode))),
        ("sharpness".into(), number(f64::from(scale.sharpness))),
        (
            "composition".into(),
            text(match composition {
                CompositionMode2D::UiOverWorld => "NativeOverlay",
                CompositionMode2D::WholeFrameOffscreen => "WholeFrame",
            }),
        ),
    ];
    if scale.policy == RenderScalePolicy2D::Adaptive {
        let a = scale.adaptive.sanitized();
        entries.push(("adaptiveTargetGpuMs".into(), number(a.target_gpu_ms)));
        entries.push(("adaptiveMinScale".into(), number(f64::from(a.min_scale))));
        entries.push(("adaptiveMaxScale".into(), number(f64::from(a.max_scale))));
        if let Some(initial) = a.initial_scale {
            entries.push(("adaptiveInitialScale".into(), number(f64::from(initial))));
        }
        entries.push(("adaptiveStep".into(), number(f64::from(a.step))));
        entries.push((
            "adaptiveMaxStepDown".into(),
            number(f64::from(a.max_step_down)),
        ));
        entries.push(("adaptiveMaxStepUp".into(), number(f64::from(a.max_step_up))));
        entries.push((
            "adaptiveScaleDownThresholdRatio".into(),
            number(a.scale_down_threshold_ratio),
        ));
        entries.push((
            "adaptiveScaleUpThresholdRatio".into(),
            number(a.scale_up_threshold_ratio),
        ));
        entries.push((
            "adaptiveScaleDownSamples".into(),
            number(f64::from(a.scale_down_samples)),
        ));
        entries.push((
            "adaptiveScaleUpSamples".into(),
            number(f64::from(a.scale_up_samples)),
        ));
        entries.push((
            "adaptiveScaleDownCooldownFrames".into(),
            number(f64::from(a.scale_down_cooldown_frames)),
        ));
        entries.push((
            "adaptiveScaleUpCooldownFrames".into(),
            number(f64::from(a.scale_up_cooldown_frames)),
        ));
        entries.push(("adaptiveSmoothing".into(), number(a.smoothing)));
        entries.push(("adaptiveMaxValidGpuMs".into(), number(a.max_valid_gpu_ms)));
    }
    Value::Object(entries)
}

fn same_object(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(ae), Value::Object(be)) => {
            ae.len() == be.len()
                && ae
                    .iter()
                    .all(|(k, v)| be.iter().any(|(bk, bv)| bk == k && bv == v))
        }
        _ => a == b,
    }
}

fn merge_object(existing: Option<&Value>, updated: Value, remove_keys: &[&str]) -> Value {
    let Value::Object(mut entries) = updated else {
        return updated;
    };
    if let Some(Value::Object(old_entries)) = existing {
        for (k, v) in old_entries {
            if !remove_keys.contains(&k.as_str()) && !entries.iter().any(|(ek, _)| ek == k) {
                entries.push((k.clone(), v.clone()));
            }
        }
    }
    Value::Object(entries)
}

fn invalid(key: &str) -> String {
    format!("Invalid render scale preference '{key}'.")
}

fn number_in(
    values: &Value,
    key: &str,
    fallback: f64,
    min: f64,
    max: f64,
    whole: bool,
) -> Result<f64, String> {
    match values.get(key) {
        None => Ok(fallback),
        Some(Value::Number(n))
            if n.is_finite() && *n >= min && *n <= max && (!whole || n.trunc() == *n) =>
        {
            Ok(*n)
        }
        Some(_) => Err(invalid(key)),
    }
}

fn name_of<'a>(
    values: &'a Value,
    key: &str,
    allowed: &[&'a str],
) -> Result<Option<&'a str>, String> {
    match values.get(key) {
        None => Ok(None),
        Some(Value::String(name)) => allowed
            .iter()
            .copied()
            .find(|candidate| candidate.eq_ignore_ascii_case(name))
            .map(Some)
            .ok_or_else(|| invalid(key)),
        Some(_) => Err(invalid(key)),
    }
}

/// Reads a `renderScale` object over `defaults`. Problems that do not stop the read (an upscaler the engine does not
/// have) are added to `problems`; a value out of range or of the wrong kind is the error.
pub fn read_render_scale(
    saved: &Value,
    defaults: (RenderScale2D, CompositionMode2D),
    problems: &mut Vec<String>,
) -> Result<(RenderScale2D, CompositionMode2D), String> {
    if !matches!(saved, Value::Object(_)) {
        return Err("Render scale preferences must be an object.".to_owned());
    }
    let (mut scale, mut composition) = defaults;
    if let Some(policy) = name_of(
        saved,
        "policy",
        &["Automatic", "Density", "Native", "Manual", "Adaptive"],
    )? {
        scale.policy = match policy {
            "Automatic" => RenderScalePolicy2D::Automatic,
            "Density" => RenderScalePolicy2D::Density,
            "Manual" => RenderScalePolicy2D::Manual,
            "Adaptive" => RenderScalePolicy2D::Adaptive,
            _ => RenderScalePolicy2D::Native,
        };
    }
    scale.scale = number_in(
        saved,
        "scale",
        f64::from(scale.scale),
        f64::from(SMALLEST_RENDER_SCALE),
        1.0,
        false,
    )? as f32;
    scale.short_edge = number_in(
        saved,
        "shortEdge",
        f64::from(scale.short_edge),
        f64::from(FEWEST_SHORT_EDGE),
        16384.0,
        true,
    )? as u32;
    scale.sharpness = number_in(
        saved,
        "sharpness",
        f64::from(scale.sharpness),
        0.0,
        1.0,
        false,
    )? as f32;
    let upscalers = ["Cas", "Gsr1", "Fsr1", "Bilinear", "Nearest", "Custom"];
    if let Some(name) = name_of(saved, "upscaler", &upscalers)? {
        scale.scaler_mode = Some(match name {
            "Bilinear" => FrameScalerMode::Linear,
            "Nearest" => FrameScalerMode::Point,
            "Cas" => FrameScalerMode::Cas,
            "Gsr1" => FrameScalerMode::Gsr1,
            "Fsr1" => FrameScalerMode::Fsr1,
            other => {
                problems.push(format!(
                    "Upscaler {other} is not in this engine, CAS is used."
                ));
                FrameScalerMode::Cas
            }
        });
    }
    if let Some(name) = name_of(saved, "composition", &["NativeOverlay", "WholeFrame"])? {
        composition = if name == "WholeFrame" {
            CompositionMode2D::WholeFrameOffscreen
        } else {
            CompositionMode2D::UiOverWorld
        };
    }
    let has_adaptive_keys = ADAPTIVE_KEYS.iter().any(|key| saved.get(key).is_some());
    if has_adaptive_keys {
        let mut a = scale.adaptive.sanitized();
        let min_s = f64::from(SMALLEST_RENDER_SCALE);
        a.target_gpu_ms = number_in(
            saved,
            "adaptiveTargetGpuMs",
            a.target_gpu_ms,
            AdaptiveRenderScale::MIN_TARGET_GPU_MS,
            AdaptiveRenderScale::MAX_TARGET_GPU_MS,
            false,
        )?;
        a.min_scale = number_in(saved, "adaptiveMinScale", f64::from(a.min_scale), min_s, 1.0, false)?
            as f32;
        a.max_scale = number_in(saved, "adaptiveMaxScale", f64::from(a.max_scale), min_s, 1.0, false)?
            as f32;
        match saved.get("adaptiveInitialScale") {
            None => {}
            Some(Value::Null) => a.initial_scale = None,
            Some(Value::Number(n)) if n.is_finite() && *n >= min_s && *n <= 1.0 => {
                a.initial_scale = Some(*n as f32);
            }
            Some(_) => return Err(invalid("adaptiveInitialScale")),
        }
        a.step = number_in(
            saved,
            "adaptiveStep",
            f64::from(a.step),
            f64::from(AdaptiveRenderScale::MIN_STEP),
            f64::from(AdaptiveRenderScale::MAX_STEP),
            false,
        )? as f32;
        a.max_step_down = number_in(
            saved,
            "adaptiveMaxStepDown",
            f64::from(a.max_step_down),
            f64::from(AdaptiveRenderScale::MIN_STEP),
            1.0,
            false,
        )? as f32;
        a.max_step_up = number_in(
            saved,
            "adaptiveMaxStepUp",
            f64::from(a.max_step_up),
            f64::from(AdaptiveRenderScale::MIN_STEP),
            1.0,
            false,
        )? as f32;
        a.scale_down_threshold_ratio = number_in(
            saved,
            "adaptiveScaleDownThresholdRatio",
            a.scale_down_threshold_ratio,
            1.0,
            2.0,
            false,
        )?;
        a.scale_up_threshold_ratio = number_in(
            saved,
            "adaptiveScaleUpThresholdRatio",
            a.scale_up_threshold_ratio,
            0.1,
            2.0,
            false,
        )?;
        a.scale_down_samples = number_in(
            saved,
            "adaptiveScaleDownSamples",
            f64::from(a.scale_down_samples),
            1.0,
            120.0,
            true,
        )? as u32;
        a.scale_up_samples = number_in(
            saved,
            "adaptiveScaleUpSamples",
            f64::from(a.scale_up_samples),
            1.0,
            600.0,
            true,
        )? as u32;
        a.scale_down_cooldown_frames = number_in(
            saved,
            "adaptiveScaleDownCooldownFrames",
            f64::from(a.scale_down_cooldown_frames),
            0.0,
            600.0,
            true,
        )? as u32;
        a.scale_up_cooldown_frames = number_in(
            saved,
            "adaptiveScaleUpCooldownFrames",
            f64::from(a.scale_up_cooldown_frames),
            0.0,
            1200.0,
            true,
        )? as u32;
        match saved.get("adaptiveSmoothing") {
            None => {}
            Some(Value::Number(n)) if n.is_finite() && *n > 0.0 && *n <= 1.0 => {
                a.smoothing = *n;
            }
            Some(_) => return Err(invalid("adaptiveSmoothing")),
        }
        match saved.get("adaptiveMaxValidGpuMs") {
            None => {}
            Some(Value::Number(n)) if n.is_finite() && *n > 0.0 && *n <= 10_000.0 => {
                a.max_valid_gpu_ms = *n;
            }
            Some(_) => return Err(invalid("adaptiveMaxValidGpuMs")),
        }
        scale.adaptive = a.sanitized();
    }
    Ok((scale.sanitized(), composition))
}

/// Loads the render scale preferences at `path` (`.hor` added without an extension). A file that is not there is
/// `defaults`.
pub fn load_render_scale(
    backend: &dyn StorageBackend,
    path: impl AsRef<Path>,
    defaults: (RenderScale2D, CompositionMode2D),
    problems: &mut Vec<String>,
) -> Result<(RenderScale2D, CompositionMode2D), String> {
    let path = preference_path(path);
    let Some(source) = read_text(backend, &path)? else {
        return Ok(defaults);
    };
    let saved = horizon_hidl::read_data(RENDER_SCALE, &source)
        .map_err(|error| format!("{}: {}", path.display(), error.message))?;
    read_render_scale(&saved, defaults, problems)
}

/// Saves the render scale chosen. Preserves unknown keys in a valid existing file and refuses to
/// overwrite a malformed existing file. No-op saves leave comments and formatting intact.
pub fn save_render_scale(
    backend: &dyn StorageBackend,
    path: impl AsRef<Path>,
    scale: &RenderScale2D,
    composition: CompositionMode2D,
) -> Result<(), String> {
    let path = preference_path(path);
    let existing = match read_text(backend, &path)? {
        Some(text) => {
            let parsed = horizon_hidl::read_data(RENDER_SCALE, &text)
                .map_err(|error| format!("{}: {}", path.display(), error.message))?;
            let mut ignore = Vec::new();
            let _ = read_render_scale(&parsed, (*scale, composition), &mut ignore)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Some(parsed)
        }
        None => None,
    };
    let clean = scale.sanitized();
    let remove: &[&str] = if clean.policy == RenderScalePolicy2D::Adaptive {
        if clean.adaptive.initial_scale.is_none() {
            &["adaptiveInitialScale"]
        } else {
            &[]
        }
    } else {
        ADAPTIVE_KEYS
    };
    let merged = merge_object(
        existing.as_ref(),
        render_scale_value(&clean, composition),
        remove,
    );
    if existing.as_ref().is_some_and(|old| same_object(old, &merged)) {
        return Ok(());
    }
    let source = horizon_hidl::write_data(RENDER_SCALE, &merged).map_err(|error| error.message)?;
    write_text(backend, &path, &source)
}

// ---- display --------------------------------------------------------------------------------------------------------

/// The `display` object of a state: mode, monitor, size, refresh rate wanted, sync and frame cap.
pub fn display_value(state: &GraphicsState) -> Value {
    let display = &state.display;
    let (mode, hz) = match &display.fullscreen {
        FullscreenMode::Windowed => ("Windowed", None),
        FullscreenMode::Borderless(_) => ("Borderless", None),
        FullscreenMode::Exclusive { mode, .. } => ("Exclusive", mode.target_refresh_hz),
    };
    let size = match &display.fullscreen {
        FullscreenMode::Exclusive { mode, .. } => mode.target_size.unwrap_or(display.window_size),
        _ => display.window_size,
    };
    let mut entries = vec![
        ("mode".to_owned(), text(mode)),
        ("monitor".to_owned(), number(state.monitor.0 as f64)),
        ("width".to_owned(), number(f64::from(size[0]))),
        ("height".to_owned(), number(f64::from(size[1]))),
        ("vsync".to_owned(), Value::Bool(display.vsync)),
        ("fps".to_owned(), number(display.frames_per_second)),
    ];
    if let Some(hz) = hz {
        entries.push(("refreshHz".to_owned(), number(hz)));
    }
    Value::Object(entries)
}

/// Reads a `display` object over the display of `defaults`.
pub fn read_display(saved: &Value, defaults: &GraphicsState) -> Result<GraphicsState, String> {
    if !matches!(saved, Value::Object(_)) {
        return Err("Display preferences must be an object.".to_owned());
    }
    let bad = |key: &str| format!("Invalid display preference '{key}'.");
    let mut state = defaults.clone();
    let monitor = number_in(saved, "monitor", state.monitor.0 as f64, 0.0, 64.0, true)
        .map_err(|_| bad("monitor"))?;
    state.monitor = DisplayId(monitor as usize);
    let width = number_in(
        saved,
        "width",
        f64::from(state.display.window_size[0]),
        1.0,
        16384.0,
        true,
    )
    .map_err(|_| bad("width"))?;
    let height = number_in(
        saved,
        "height",
        f64::from(state.display.window_size[1]),
        1.0,
        16384.0,
        true,
    )
    .map_err(|_| bad("height"))?;
    let size = [width as u32, height as u32];
    state.display.vsync = match saved.get("vsync") {
        None => state.display.vsync,
        Some(Value::Bool(on)) => *on,
        Some(_) => return Err(bad("vsync")),
    };
    state.display.frames_per_second = number_in(
        saved,
        "fps",
        state.display.frames_per_second,
        0.0,
        1000.0,
        false,
    )
    .map_err(|_| bad("fps"))?;
    let hz = match saved.get("refreshHz") {
        None => None,
        Some(Value::Number(hz)) if hz.is_finite() && *hz > 0.0 && *hz <= 1000.0 => Some(*hz),
        Some(_) => return Err(bad("refreshHz")),
    };
    let selector = DisplaySelector::Index(state.monitor);
    match name_of(saved, "mode", &["Windowed", "Borderless", "Exclusive"])
        .map_err(|_| bad("mode"))?
    {
        None => {}
        Some("Borderless") => {
            state.display.fullscreen = FullscreenMode::Borderless(selector);
            state.display.window_size = size;
        }
        Some("Exclusive") => {
            let mut query = VideoModeQuery::resolution(size[0], size[1]);
            if let Some(hz) = hz {
                query = query.with_refresh_hz(hz);
            }
            state.display.fullscreen = FullscreenMode::Exclusive {
                display: selector,
                mode: query,
            };
            state.display.window_size = size;
        }
        Some(_) => {
            state.display.fullscreen = FullscreenMode::Windowed;
            state.display.window_size = size;
        }
    }
    Ok(state)
}

/// Loads the display preferences at `path`; a file that is not there is `defaults`.
pub fn load_display(
    backend: &dyn StorageBackend,
    path: impl AsRef<Path>,
    defaults: &GraphicsState,
) -> Result<GraphicsState, String> {
    let path = preference_path(path);
    let Some(source) = read_text(backend, &path)? else {
        return Ok(defaults.clone());
    };
    let saved = horizon_hidl::read_data(DISPLAY, &source)
        .map_err(|error| format!("{}: {}", path.display(), error.message))?;
    read_display(&saved, defaults)
}

/// Saves the display of a state. Preserves unknown keys in a valid existing file and refuses to
/// overwrite a malformed existing file. No-op saves leave comments and formatting intact.
pub fn save_display(
    backend: &dyn StorageBackend,
    path: impl AsRef<Path>,
    state: &GraphicsState,
) -> Result<(), String> {
    let path = preference_path(path);
    let existing = match read_text(backend, &path)? {
        Some(text) => {
            let parsed = horizon_hidl::read_data(DISPLAY, &text)
                .map_err(|error| format!("{}: {}", path.display(), error.message))?;
            let _ = read_display(&parsed, state)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Some(parsed)
        }
        None => None,
    };
    let remove: &[&str] = if matches!(state.display.fullscreen, FullscreenMode::Exclusive { mode, .. } if mode.target_refresh_hz.is_some())
    {
        &[]
    } else {
        &["refreshHz"]
    };
    let merged = merge_object(existing.as_ref(), display_value(state), remove);
    if existing.as_ref().is_some_and(|old| same_object(old, &merged)) {
        return Ok(());
    }
    let source = horizon_hidl::write_data(DISPLAY, &merged).map_err(|error| error.message)?;
    write_text(backend, &path, &source)
}

/// Where a program keeps these files: the folder `PlatformStorage::config(name)` names, with `render_scale.hor` and
/// `display.hor` in it.
pub fn default_paths(name: &str) -> Result<(PathBuf, PathBuf), String> {
    let folder = PlatformStorage::config(name).map_err(|error| error.to_string())?;
    Ok((folder.join("render_scale.hor"), folder.join("display.hor")))
}

/// Everything the menu saves, for one program.
#[derive(Clone, Debug)]
pub struct GraphicsFiles {
    pub render_scale: PathBuf,
    pub display: PathBuf,
}

impl GraphicsFiles {
    pub fn new(render_scale: impl Into<PathBuf>, display: impl Into<PathBuf>) -> Self {
        Self {
            render_scale: render_scale.into(),
            display: display.into(),
        }
    }

    /// The files of the program called `name` in its config folder.
    pub fn for_program(name: &str) -> Result<Self, String> {
        default_paths(name).map(|(render_scale, display)| Self {
            render_scale,
            display,
        })
    }

    /// What was saved over `defaults`. The problems that did not stop the read come back with it.
    pub fn load(
        &self,
        backend: &dyn StorageBackend,
        defaults: &GraphicsState,
    ) -> Result<(GraphicsState, Vec<String>), String> {
        let mut problems = Vec::new();
        let (scale, composition) = load_render_scale(
            backend,
            &self.render_scale,
            (defaults.render_scale, defaults.composition),
            &mut problems,
        )?;
        let mut state = load_display(backend, &self.display, defaults)?;
        state.render_scale = scale;
        state.composition = composition;
        Ok((state, problems))
    }

    /// Saves both files. The first failure is the error; the render scale is written before the display.
    pub fn save(&self, backend: &dyn StorageBackend, state: &GraphicsState) -> Result<(), String> {
        save_render_scale(
            backend,
            &self.render_scale,
            &state.render_scale,
            state.composition,
        )?;
        save_display(backend, &self.display, state)
    }
}

/// A display with no fullscreen, for a read that has nothing to say.
pub fn windowed(window_size: [u32; 2]) -> DisplaySettings {
    DisplaySettings {
        window_size,
        ..DisplaySettings::default()
    }
}
