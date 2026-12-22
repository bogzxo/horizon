//! The render scale's `HORIZON_*` settings, the portable part of C# `RenderScaleEnvironment`.
//!
//! Nothing here reads or writes the process environment. Every function takes a lookup
//! (`|name| std::env::var(name).ok()` at a host, a map in a test), because `std::env::set_var` is
//! `unsafe` in edition 2024 and a lookup works the same natively and on `wasm32`.
//!
//! ```text
//! HORIZON_RENDER_SCALE=0.75         a scale of its own, 75%, native (also off, full, none), auto, 720p
//!                                   (the short edge), density, adaptive or adaptive:12ms
//! HORIZON_UPSCALER=nearest          cas, gsr1, fsr1, bilinear, nearest or custom
//! HORIZON_UPSCALER_SHARPNESS=0.4    0 to 1
//! HORIZON_RENDER_COMPOSITION=whole  native (the UI at full size, also overlay) or whole (the frame and its UI)
//! ```
//!
//! They win over a game's configuration. A value that cannot be made sense of is said in `problems`
//! and left out, never guessed at.

use super::{
    AdaptiveRenderScale, DensityRenderScale, FrameScalerMode, RenderScale2D, RenderScalePolicy2D,
    SMALLEST_RENDER_SCALE,
};
use crate::pipeline2d::CompositionMode2D;

/// What the environment can change: the scale settings and the composition, which C# keeps in one
/// `RenderScaleSettings` and Rust keeps next to each other (`Presentation2D::render_scale` and
/// `Presentation2D::composition`).
///
/// `custom_upscaler` is C# `Upscaler.Custom`. The Rust scaler has no custom pass to run, so asking
/// for one leaves CAS in `scale` and sets this, and a plan made with [`RenderScaleChoice::plan`]
/// says why CAS was used, as the C# plan does when it has no custom upscaler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScaleChoice {
    pub scale: RenderScale2D,
    pub composition: CompositionMode2D,
    pub custom_upscaler: bool,
}

impl RenderScaleChoice {
    /// Native, the UI over the world, what there was before any of this.
    pub fn native() -> Self {
        Self::new(RenderScale2D::native())
    }

    /// 720p, what phones and tablets start with.
    pub fn auto() -> Self {
        Self::new(RenderScale2D::auto())
    }

    pub fn new(scale: RenderScale2D) -> Self {
        Self {
            scale,
            composition: CompositionMode2D::UiOverWorld,
            custom_upscaler: false,
        }
    }

    /// The same choice with everything in range, which is what is used.
    pub fn sanitized(self) -> Self {
        Self {
            scale: self.scale.sanitized(),
            ..self
        }
    }

    /// The plan for these settings, with the reason CAS was used if a custom upscaler was asked for
    /// and the plan has nothing else to say.
    pub fn plan(
        self,
        output_extent: [u32; 2],
        density: f32,
        max_texture_size: u32,
        adaptive_scale: Option<f32>,
    ) -> super::RenderScalePlan2D {
        let mut plan = super::RenderScalePlan2D::compute(
            self.scale,
            output_extent,
            density,
            max_texture_size,
            adaptive_scale,
        );
        if self.custom_upscaler {
            plan.fallback = Some(match plan.fallback {
                None => CUSTOM_UNAVAILABLE,
                Some(_) => CUSTOM_UNAVAILABLE_BEYOND_LIMIT,
            });
        }
        plan
    }
}

impl Default for RenderScaleChoice {
    fn default() -> Self {
        Self::native()
    }
}

/// Why CAS is used when a custom upscaler was asked for.
pub const CUSTOM_UNAVAILABLE: &str = "no custom upscaler is set, CAS does it instead";
/// Why bilinear is used when a custom upscaler was asked for and CAS exceeds its 4x area reach.
pub const CUSTOM_UNAVAILABLE_BEYOND_LIMIT: &str =
    "no custom upscaler is set, CAS does it instead; CAS exceeds 4x area limit; using bilinear fallback";
/// Why CAS is used when the registered custom upscaler declines the requested sizes.
pub const CUSTOM_UNSUPPORTED: &str =
    "custom upscaler does not support these sizes, CAS does it instead";
/// Why bilinear is used when the registered custom upscaler declines the requested sizes and CAS exceeds its 4x area reach.
pub const CUSTOM_UNSUPPORTED_BEYOND_LIMIT: &str =
    "custom upscaler does not support these sizes, CAS does it instead; CAS exceeds 4x area limit; using bilinear fallback";

/// The names and functions of C# `RenderScaleEnvironment`.
pub struct RenderScaleEnvironment;

impl RenderScaleEnvironment {
    pub const SCALE: &'static str = "HORIZON_RENDER_SCALE";
    pub const UPSCALER: &'static str = "HORIZON_UPSCALER";
    pub const SHARPNESS: &'static str = "HORIZON_UPSCALER_SHARPNESS";
    pub const COMPOSITION: &'static str = "HORIZON_RENDER_COMPOSITION";

    /// What a window starts with: `configured`, or the platform's own (720p where it has
    /// `AutomaticRenderScale`, native where it has not) when the game said none, with whatever
    /// `read` says on top. What could not be read goes to `warn`, as `[name] problem`.
    pub fn startup(
        configured: Option<RenderScaleChoice>,
        automatic_render_scale: bool,
        name: &str,
        read: impl Fn(&str) -> Option<String>,
        mut warn: impl FnMut(String),
    ) -> RenderScaleChoice {
        let settings = configured.unwrap_or_else(|| {
            if automatic_render_scale {
                RenderScaleChoice::auto()
            } else {
                RenderScaleChoice::native()
            }
        });
        let mut problems = Vec::new();
        let settings = Self::apply(settings, read, &mut problems);
        for problem in problems {
            warn(format!("[{name}] {problem}"));
        }
        settings
    }

    /// Puts what `read` says on top of `settings`, saying in `problems` what it could not read.
    pub fn apply(
        mut settings: RenderScaleChoice,
        read: impl Fn(&str) -> Option<String>,
        problems: &mut Vec<String>,
    ) -> RenderScaleChoice {
        if let Some(scale) = value(&read, Self::SCALE) {
            match Self::try_scale(&scale) {
                Some(scaled) => {
                    let mut adaptive = settings.scale.adaptive;
                    if scaled.policy == RenderScalePolicy2D::Adaptive {
                        adaptive = if scale.contains(':') {
                            AdaptiveRenderScale {
                                target_gpu_ms: scaled.adaptive.target_gpu_ms,
                                ..settings.scale.adaptive
                            }
                            .sanitized()
                        } else {
                            settings.scale.adaptive.sanitized()
                        };
                    }
                    settings.scale.policy = scaled.policy;
                    settings.scale.scale = scaled.scale;
                    settings.scale.short_edge = scaled.short_edge;
                    settings.scale.adaptive = adaptive;
                }
                None => problems.push(format!(
                    "{}={scale} isn't a scale (a number from {SMALLEST_RENDER_SCALE} to 1, a percentage, native, auto, 720p and the like, density, or adaptive), it's left out.",
                    Self::SCALE
                )),
            }
        }

        if let Some(upscaler) = value(&read, Self::UPSCALER) {
            let picked = match upscaler.to_lowercase().as_str() {
                "cas" | "fsr-cas" => Some((FrameScalerMode::Cas, false)),
                "gsr1" | "gsr" | "sgsr" | "sgsr1" | "snapdragon" => {
                    Some((FrameScalerMode::Gsr1, false))
                }
                "fsr1" | "fsr" | "easu" => Some((FrameScalerMode::Fsr1, false)),
                "bilinear" | "linear" | "smooth" => Some((FrameScalerMode::Linear, false)),
                "nearest" | "point" | "pixel" => Some((FrameScalerMode::Point, false)),
                "custom" => Some((FrameScalerMode::Cas, true)),
                _ => None,
            };
            match picked {
                Some((mode, custom)) => {
                    settings.scale.scaler_mode = Some(mode);
                    settings.custom_upscaler = custom;
                }
                None => problems.push(format!(
                    "{}={upscaler} isn't an upscaler (cas, gsr1, fsr1, bilinear, nearest or custom), it's left out.",
                    Self::UPSCALER
                )),
            }
        }

        if let Some(sharpness) = value(&read, Self::SHARPNESS) {
            match parse_float(&sharpness) {
                Some(sharp) => settings.scale.sharpness = sharp.clamp(0.0, 1.0),
                None => problems.push(format!(
                    "{}={sharpness} isn't a number from 0 to 1, it's left out.",
                    Self::SHARPNESS
                )),
            }
        }

        if let Some(composition) = value(&read, Self::COMPOSITION) {
            let picked = match composition.to_lowercase().as_str() {
                "native" | "overlay" | "native-ui" | "nativeoverlay" => {
                    Some(CompositionMode2D::UiOverWorld)
                }
                "whole" | "wholeframe" | "whole-frame" | "frame" => {
                    Some(CompositionMode2D::WholeFrameOffscreen)
                }
                _ => None,
            };
            match picked {
                Some(mode) => settings.composition = mode,
                None => problems.push(format!(
                    "{}={composition} isn't a composition (native or whole), it's left out.",
                    Self::COMPOSITION
                )),
            }
        }

        settings
    }

    /// The settings as `NAME=value` lines, the same names and values [`Self::apply`] reads, for a
    /// program that keeps what the player picked in a file.
    ///
    /// The automatic policy's numbers other than its short edge, the density policy's and the
    /// adaptive policy's other than its budget are code, not text, and are not in it. A scaler with
    /// no token (none, or the FXAA pass, which C# does not have as an upscaler) is written as
    /// `bilinear`, which is what a plain resolve is.
    pub fn format(settings: RenderScaleChoice) -> String {
        let s = settings.sanitized();
        let scale = match s.scale.policy {
            RenderScalePolicy2D::Automatic => format!("{}p", s.scale.short_edge),
            RenderScalePolicy2D::Density => "density".to_owned(),
            RenderScalePolicy2D::Adaptive => format_adaptive(s.scale.adaptive),
            RenderScalePolicy2D::Manual if s.scale.scale < 1.0 => {
                trimmed(f64::from(s.scale.scale))
            }
            RenderScalePolicy2D::Manual | RenderScalePolicy2D::Native => "native".to_owned(),
        };
        let upscaler = if s.custom_upscaler {
            "custom"
        } else {
            match s.scale.scaler_mode {
                Some(FrameScalerMode::Cas) => "cas",
                Some(FrameScalerMode::Gsr1) => "gsr1",
                Some(FrameScalerMode::Fsr1) => "fsr1",
                Some(FrameScalerMode::Point) => "nearest",
                Some(FrameScalerMode::Linear | FrameScalerMode::Fxaa) | None => "bilinear",
            }
        };
        let composition = match s.composition {
            CompositionMode2D::WholeFrameOffscreen => "whole",
            CompositionMode2D::UiOverWorld => "native",
        };
        format!(
            "{}={scale}\n{}={upscaler}\n{}={}\n{}={composition}\n",
            Self::SCALE,
            Self::UPSCALER,
            Self::SHARPNESS,
            trimmed(f64::from(s.scale.sharpness)),
            Self::COMPOSITION,
        )
    }

    /// Reads what [`Self::format`] wrote on top of `settings`, saying in `problems` what it could not read.
    pub fn parse(
        settings: RenderScaleChoice,
        text: &str,
        problems: &mut Vec<String>,
    ) -> RenderScaleChoice {
        let mut values = std::collections::HashMap::<&str, &str>::new();
        for raw in text.split('\n') {
            let line = raw.trim();
            let Some(equals) = line.find('=') else {
                continue;
            };
            if line.is_empty() || line.starts_with('#') || equals == 0 {
                continue;
            }
            values.insert(line[..equals].trim(), line[equals + 1..].trim());
        }
        Self::apply(
            settings,
            |name| values.get(name).map(|value| (*value).to_owned()),
            problems,
        )
    }

    /// Whether any of the settings is in what `read` looks up, which wins over anything kept in a file.
    pub fn in_environment(read: impl Fn(&str) -> Option<String>) -> bool {
        [
            Self::SCALE,
            Self::UPSCALER,
            Self::SHARPNESS,
            Self::COMPOSITION,
        ]
        .into_iter()
        .any(|name| read(name).is_some_and(|value| !value.is_empty()))
    }

    /// Reads a scale the way the setting takes one. The policy, scale, short edge and (for
    /// `adaptive`) the budget are the parts of the answer that mean anything.
    pub fn try_scale(text: &str) -> Option<RenderScale2D> {
        let value = text.trim().to_lowercase();
        match value.as_str() {
            "native" | "off" | "full" | "none" => return Some(RenderScale2D::native()),
            "auto" | "automatic" => return Some(RenderScale2D::auto()),
            "density" => {
                return Some(RenderScale2D::density(DensityRenderScale::default()));
            }
            "adaptive" => return Some(adaptive_scale(AdaptiveRenderScale::default())),
            _ => {}
        }

        // adaptive:12ms or adaptive:8.333, the GPU frame-time budget in milliseconds
        if let Some(rest) = value.strip_prefix("adaptive:") {
            let rest = rest.trim();
            let rest = rest.strip_suffix("ms").unwrap_or(rest).trim();
            let target_ms = parse_float64(rest)?;
            if target_ms < AdaptiveRenderScale::MIN_TARGET_GPU_MS
                || target_ms > AdaptiveRenderScale::MAX_TARGET_GPU_MS
            {
                return None;
            }
            return Some(adaptive_scale(
                AdaptiveRenderScale {
                    target_gpu_ms: target_ms,
                    ..AdaptiveRenderScale::default()
                }
                .sanitized(),
            ));
        }

        // 720p, 1080p and so on, the scene's short edge in pixels
        if let Some(digits) = value.strip_suffix('p')
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(edge) = digits.parse::<u32>()
            && edge > 0
        {
            return Some(RenderScale2D::short_edge_of(edge));
        }

        let (percent, number_text) = match value.strip_suffix('%') {
            Some(without) => (true, without),
            None => (false, value.as_str()),
        };
        let mut number = parse_float(number_text)?;
        if number <= 0.0 {
            return None;
        }
        if percent {
            number /= 100.0;
        }
        // Past 1 is drawing bigger than the window, which this does not do, and 75 could be 75% or
        // a typo, so neither is guessed
        if number > 1.0 {
            return None;
        }
        Some(if number >= 1.0 {
            RenderScale2D::native()
        } else {
            RenderScale2D::at(number)
        })
    }
}

fn adaptive_scale(adaptive: AdaptiveRenderScale) -> RenderScale2D {
    RenderScale2D {
        policy: RenderScalePolicy2D::Adaptive,
        adaptive,
        ..RenderScale2D::native()
    }
}

fn format_adaptive(adaptive: AdaptiveRenderScale) -> String {
    let target = adaptive.sanitized().target_gpu_ms;
    if (target - AdaptiveRenderScale::DEFAULT_TARGET_GPU_MS).abs() <= 1e-4 {
        "adaptive".to_owned()
    } else {
        format!("adaptive:{}ms", trimmed(target))
    }
}

/// C# `ToString("0.###")` in the invariant culture: at most three decimals, none if they are zero.
/// Halves round away from zero, as the C# does.
fn trimmed(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    let text = format!("{rounded:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// C# `float.TryParse(NumberStyles.Float, InvariantCulture)` that is also finite.
fn parse_float(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_float64(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// What a variable says, trimmed, or nothing when it is not there or is empty.
fn value(read: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    read(name)
        .filter(|value| !value.is_empty())
        .map(|value| value.trim().to_owned())
}
