//! Transparent compositor backdrop negotiation, surface alpha/format selection,
//! and native window frame appearance with safe fallback.

use crate::core::Color;
use crate::ui::platform::AppearancePreferences;
use horizon_gpu::{CompositeAlphaMode, SurfaceCapabilities, TextureFormat};
use winit::window::{Theme, Window, WindowAttributes};

use super::display::env_var;

/// Maximum DWM/compositor refusals before a backdrop request stops retrying until inputs change.
pub const MAX_BACKDROP_FRAME_FAILURES: u32 = 3;

/// Requested compositor backdrop material (mirrors C# `WindowsBackdrop.Kind` / `DWMWA_SYSTEMBACKDROP_TYPE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BackdropKind {
    #[default]
    None = 1,
    Mica = 2,
    Acrylic = 3,
    MicaAlt = 4,
}

impl BackdropKind {
    /// Parses `HORIZON_WIN_BACKDROP` values (`"mica"`, `"acrylic"`, `"mica_alt"`).
    #[must_use]
    pub fn parse(name: Option<&str>) -> Self {
        match name.map(str::trim) {
            Some("mica") => Self::Mica,
            Some("acrylic") => Self::Acrylic,
            Some("mica_alt") => Self::MicaAlt,
            _ => Self::None,
        }
    }

    #[must_use]
    pub fn resolve_request(force_off: bool, forced: Self, selected: Self) -> Self {
        if force_off {
            Self::None
        } else if forced != Self::None {
            forced
        } else {
            selected
        }
    }

    #[cfg(target_os = "windows")]
    #[must_use]
    pub const fn to_winit_windows(self) -> winit::platform::windows::BackdropType {
        use winit::platform::windows::BackdropType;
        match self {
            Self::None => BackdropType::None,
            Self::Mica => BackdropType::MainWindow,
            Self::Acrylic => BackdropType::TransientWindow,
            Self::MicaAlt => BackdropType::TabbedWindow,
        }
    }
}

/// Effective state of a requested backdrop material, including solid fallback reasons
/// (mirrors C# `WindowsBackdrop.Status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackdropStatus {
    #[default]
    Off,
    OverriddenOff,
    UnsupportedSystem,
    TransparencyDisabled,
    HighContrast,
    EnergySaver,
    Inactive,
    WaitingForSurface,
    SurfaceUnsupported,
    WaitingForFrame,
    FrameUnavailable,
    Active,
    Thermal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SurfaceAlphaSupport {
    #[default]
    Pending,
    Unsupported,
    Ready,
}

/// Window corner preference (mirrors Windows 11 `DWM_WINDOW_CORNER_PREFERENCE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowCornerPreference {
    #[default]
    Default,
    DoNotRound,
    Round,
    RoundSmall,
}

impl WindowCornerPreference {
    #[cfg(target_os = "windows")]
    #[must_use]
    pub const fn to_winit_windows(self) -> winit::platform::windows::CornerPreference {
        use winit::platform::windows::CornerPreference;
        match self {
            Self::Default => CornerPreference::Default,
            Self::DoNotRound => CornerPreference::DoNotRound,
            Self::Round => CornerPreference::Round,
            Self::RoundSmall => CornerPreference::RoundSmall,
        }
    }
}

/// Resolves Windows corner preference so maximized and fullscreen windows remain square
/// (mirrors C# `DesktopWindow.WindowsCornerPreference`).
#[must_use]
pub fn resolve_corner_preference(
    maximized: bool,
    fullscreen: bool,
    requested_radius: Option<f32>,
) -> WindowCornerPreference {
    if maximized || fullscreen || requested_radius.is_some_and(|r| r <= 0.0) {
        WindowCornerPreference::DoNotRound
    } else {
        WindowCornerPreference::Round
    }
}

/// Native frame appearance around custom or decorated windows (mirrors C# `PlatformFrameAppearance`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameAppearance {
    pub dark: bool,
    pub border: Option<Color>,
    pub title_background: Option<Color>,
    pub title_text: Option<Color>,
    pub corner_preference: WindowCornerPreference,
}

impl FrameAppearance {
    #[must_use]
    pub const fn from_dark(dark: bool) -> Self {
        Self {
            dark,
            border: None,
            title_background: None,
            title_text: None,
            corner_preference: WindowCornerPreference::Round,
        }
    }

    #[must_use]
    pub const fn with_border(mut self, border: Option<Color>) -> Self {
        self.border = border;
        self
    }

    #[must_use]
    pub const fn with_corners(mut self, corners: WindowCornerPreference) -> Self {
        self.corner_preference = corners;
        self
    }

    /// Applies theme, border color, and corner preference safely to `window`.
    pub fn apply_to_window(&self, window: &Window, is_maximized: bool, is_fullscreen: bool) {
        window.set_theme(Some(if self.dark { Theme::Dark } else { Theme::Light }));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::{Color as WinColor, WindowExtWindows};
            let to_win_color = |c: Color| {
                let [r, g, b, _] = c.to_rgba8();
                WinColor::from_rgb(r, g, b)
            };
            window.set_border_color(self.border.map(to_win_color));
            window.set_title_background_color(self.title_background.map(to_win_color));
            if let Some(title_text) = self.title_text {
                window.set_title_text_color(to_win_color(title_text));
            }
            let effective_corners = if is_maximized || is_fullscreen {
                WindowCornerPreference::DoNotRound
            } else if self.corner_preference == WindowCornerPreference::Default {
                WindowCornerPreference::Round
            } else {
                self.corner_preference
            };
            window.set_corner_preference(effective_corners.to_winit_windows());
        }

        #[cfg(not(target_os = "windows"))]
        let _ = (is_maximized, is_fullscreen);
    }
}

/// Encodes an sRGB color into Windows' `0x00BBGGRR` border representation.
#[must_use]
pub fn encode_border_rgb(color: Color) -> u32 {
    let [r, g, b, _] = color.to_rgba8();
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

/// Encodes an optional sRGB tint into the Windows acrylic `ABGR` gradient value
/// (mirrors C# `WindowsBackdrop.AcrylicGradient`).
#[must_use]
pub fn acrylic_gradient(tint: Option<Color>, dark: bool) -> u32 {
    let Some(colour) = tint else {
        return if dark { 0x3B21_2120 } else { 0x48FC_F7F2 };
    };
    let [r, g, b, a] = colour.to_rgba8();
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16) | (u32::from(a) << 24)
}

/// Opaque sRGB tint matching Windows Acrylic's light or dark fallback base color
/// (mirrors C# `WindowsBackdrop.InactiveTint`).
#[must_use]
pub const fn inactive_tint(dark: bool) -> Color {
    if dark {
        Color::rgb(32.0 / 255.0, 33.0 / 255.0, 33.0 / 255.0)
    } else {
        Color::rgb(242.0 / 255.0, 247.0 / 255.0, 252.0 / 255.0)
    }
}

/// Pure policy resolver matching C# `WindowsBackdrop.ResolvePolicy`.
#[must_use]
pub fn resolve_policy(
    requested: BackdropKind,
    force_off: bool,
    supported: bool,
    reduce_transparency: bool,
    high_contrast: bool,
    saves_energy: bool,
    active: bool,
) -> BackdropStatus {
    if force_off {
        return BackdropStatus::OverriddenOff;
    }
    if requested == BackdropKind::None {
        return BackdropStatus::Off;
    }
    if !supported {
        return BackdropStatus::UnsupportedSystem;
    }
    if high_contrast {
        return BackdropStatus::HighContrast;
    }
    if reduce_transparency {
        return BackdropStatus::TransparencyDisabled;
    }
    if saves_energy {
        return BackdropStatus::EnergySaver;
    }
    if requested == BackdropKind::Acrylic && !active {
        BackdropStatus::Inactive
    } else {
        BackdropStatus::WaitingForSurface
    }
}

/// Determines whether the swapchain should request translucent composition
/// (mirrors C# `WindowsBackdrop.ResolveWantsAlpha`).
#[must_use]
pub fn resolve_wants_alpha(
    requested: BackdropKind,
    policy: BackdropStatus,
    surface_ready: bool,
) -> bool {
    policy == BackdropStatus::WaitingForSurface
        || (requested == BackdropKind::Acrylic
            && policy == BackdropStatus::Inactive
            && surface_ready)
}

/// Configures `winit::window::WindowAttributes` before window creation for the requested backdrop.
#[must_use]
pub fn configure_window_attributes(
    mut attrs: WindowAttributes,
    kind: BackdropKind,
) -> WindowAttributes {
    let translucent = kind != BackdropKind::None;
    attrs = attrs.with_transparent(translucent);
    #[cfg(target_os = "windows")]
    {
        if translucent {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_system_backdrop(kind.to_winit_windows());
        }
    }
    attrs
}

/// Resulting `wgpu` surface negotiation plan produced by [`BackdropController::negotiate_surface`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackdropSurfacePlan {
    pub wants_alpha: bool,
    pub prefer_sdr: bool,
    pub alpha_mode: CompositeAlphaMode,
    pub format: Option<TextureFormat>,
    pub status: BackdropStatus,
}

/// Stateful compositor backdrop negotiator handling environment overrides, accessibility
/// preferences, energy/thermal pauses, focus transitions, and `wgpu` alpha/format fallback.
#[derive(Clone, Debug)]
pub struct BackdropController {
    selected: BackdropKind,
    pause_override: BackdropStatus,
    env_setting: Option<String>,
    env_override: BackdropKind,
    mock_reduce_transparency: bool,
    mock_inactive: bool,
    supported_system: bool,
    appearance: AppearancePreferences,
    energy_saver: bool,
    window_focused: bool,
    focus_from_application: bool,
    prefer_sdr: bool,
    acrylic_tint: Option<Color>,
    clean_acrylic: bool,
    surface: SurfaceAlphaSupport,
    frame_material: BackdropKind,
    frame_failed: bool,
    frame_failures: u32,
}

impl Default for BackdropController {
    fn default() -> Self {
        Self::new()
    }
}

impl BackdropController {
    #[must_use]
    pub fn new() -> Self {
        let env_setting = env_var("HORIZON_WIN_BACKDROP");
        let env_override = BackdropKind::parse(env_setting.as_deref());
        let mock_reduce_transparency =
            env_var("HORIZON_WIN_BACKDROP_TRANSPARENCY").as_deref() == Some("off");
        let mock_inactive = env_var("HORIZON_WIN_BACKDROP_FOCUS").as_deref() == Some("inactive");
        Self {
            selected: BackdropKind::None,
            pause_override: BackdropStatus::Off,
            env_setting,
            env_override,
            mock_reduce_transparency,
            mock_inactive,
            supported_system: default_backdrop_support(),
            appearance: AppearancePreferences::light_default(),
            energy_saver: false,
            window_focused: !mock_inactive,
            focus_from_application: false,
            prefer_sdr: false,
            acrylic_tint: None,
            clean_acrylic: false,
            surface: SurfaceAlphaSupport::Pending,
            frame_material: BackdropKind::None,
            frame_failed: false,
            frame_failures: 0,
        }
    }

    #[must_use]
    pub fn with_supported_system(mut self, supported: bool) -> Self {
        self.supported_system = supported;
        self
    }

    /// Requests a backdrop material and clears recoverable frame failures.
    pub fn request(&mut self, kind: BackdropKind) {
        self.request_with_pause(kind, BackdropStatus::Off);
    }

    /// Requests a backdrop material with an optional application pause status (`EnergySaver`, `Thermal`, `Inactive`).
    pub fn request_with_pause(&mut self, kind: BackdropKind, pause: BackdropStatus) {
        if self.selected == kind && self.pause_override == pause {
            return;
        }
        self.selected = kind;
        self.pause_override = pause;
        self.retry_failed_frame();
    }

    pub fn set_appearance(&mut self, prefs: AppearancePreferences) {
        if self.appearance != prefs {
            self.appearance = prefs;
            self.retry_failed_frame();
        }
    }

    pub fn set_energy_saver(&mut self, saves_energy: bool) {
        self.energy_saver = saves_energy;
    }

    pub fn set_window_focus(&mut self, focused: bool) {
        self.window_focused = focused && !self.mock_inactive;
    }

    pub fn set_focus_from_application(&mut self, from_app: bool) {
        self.focus_from_application = from_app;
    }

    pub fn set_prefer_sdr(&mut self, prefer_sdr: bool) {
        self.prefer_sdr = prefer_sdr;
    }

    pub fn set_acrylic_tint(&mut self, tint: Option<Color>) {
        if self.acrylic_tint != tint {
            self.acrylic_tint = tint;
            self.retry_failed_frame();
        }
    }

    pub fn set_clean_acrylic(&mut self, clean: bool) {
        if self.clean_acrylic != clean {
            self.clean_acrylic = clean;
            self.retry_failed_frame();
        }
    }

    #[must_use]
    pub fn requested(&self) -> BackdropKind {
        BackdropKind::resolve_request(self.is_force_off(), self.env_override, self.selected)
    }

    /// The material the program asked for with [`Self::request`], before `HORIZON_WIN_BACKDROP`
    /// and its `off` setting override it (C# `application.Material`). [`Self::requested`] is what
    /// that comes to and what the window and surface are made for.
    #[must_use]
    pub const fn selected(&self) -> BackdropKind {
        self.selected
    }

    /// The material the window frame carries now, `None` until a frame was made with one and again
    /// after the platform refused (C# `frameMaterial`).
    #[must_use]
    pub const fn frame_material(&self) -> BackdropKind {
        self.frame_material
    }

    /// Whether the platform refused the material and the window stays opaque (C# `FrameFailed`).
    #[must_use]
    pub const fn frame_failed(&self) -> bool {
        self.frame_failed
    }

    #[must_use]
    pub fn probe_enabled(&self) -> bool {
        self.supported_system && (self.env_override != BackdropKind::None || self.is_force_off())
    }

    #[must_use]
    pub const fn window_focused(&self) -> bool {
        self.window_focused
    }

    #[must_use]
    pub const fn prefer_sdr(&self) -> bool {
        self.prefer_sdr
    }

    #[must_use]
    pub const fn acrylic_tint(&self) -> Option<Color> {
        self.acrylic_tint
    }

    #[must_use]
    pub const fn clean_acrylic(&self) -> bool {
        self.clean_acrylic
    }

    #[must_use]
    pub fn gradient_now(&self, dark: bool) -> u32 {
        if self.clean_acrylic {
            0
        } else {
            acrylic_gradient(self.acrylic_tint, dark)
        }
    }

    fn is_force_off(&self) -> bool {
        self.env_setting.as_deref() == Some("off")
    }

    fn policy(&self) -> BackdropStatus {
        let requested = self.requested();
        if requested != BackdropKind::None && self.pause_override != BackdropStatus::Off {
            return self.pause_override;
        }
        if requested == BackdropKind::None || !self.supported_system {
            return resolve_policy(
                requested,
                self.is_force_off() && self.selected != BackdropKind::None,
                self.supported_system,
                false,
                false,
                false,
                true,
            );
        }
        resolve_policy(
            requested,
            false,
            true,
            self.appearance.reduce_transparency || self.mock_reduce_transparency,
            self.appearance.increase_contrast,
            self.energy_saver,
            self.window_focused || self.focus_from_application,
        )
    }

    /// Whether the swapchain should request translucent composition.
    #[must_use]
    pub fn wants_alpha(&self) -> bool {
        !self.frame_failed
            && resolve_wants_alpha(
                self.requested(),
                self.policy(),
                self.surface == SurfaceAlphaSupport::Ready,
            )
    }

    /// Whether the surface and policy allow the requested backdrop material right now.
    #[must_use]
    pub fn desired(&self) -> bool {
        !self.frame_failed
            && self.surface == SurfaceAlphaSupport::Ready
            && self.policy() == BackdropStatus::WaitingForSurface
    }

    /// Whether the backdrop is active and translucent client clears should show it.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.desired() && self.frame_material == self.requested()
    }

    /// Effective status including surface/frame negotiation and fallback reasons.
    #[must_use]
    pub fn status(&self) -> BackdropStatus {
        let policy = self.policy();
        if policy != BackdropStatus::WaitingForSurface {
            return policy;
        }
        if self.frame_failed {
            return BackdropStatus::FrameUnavailable;
        }
        match self.surface {
            SurfaceAlphaSupport::Ready => {
                if self.frame_material == self.requested() {
                    BackdropStatus::Active
                } else {
                    BackdropStatus::WaitingForFrame
                }
            }
            SurfaceAlphaSupport::Unsupported => BackdropStatus::SurfaceUnsupported,
            SurfaceAlphaSupport::Pending => BackdropStatus::WaitingForSurface,
        }
    }

    /// Inspects `horizon_gpu::SurfaceCapabilities` to select a supported `CompositeAlphaMode`
    /// and SDR/HDR surface format, falling back to `Opaque` when translucent alpha is unsupported.
    pub fn negotiate_surface(&mut self, capabilities: &SurfaceCapabilities) -> BackdropSurfacePlan {
        let translucent_mode = choose_translucent_alpha_mode(&capabilities.alpha_modes);
        if self.requested() == BackdropKind::None {
            self.surface = SurfaceAlphaSupport::Pending;
        } else if translucent_mode.is_some() {
            self.surface = SurfaceAlphaSupport::Ready;
        } else {
            self.surface = SurfaceAlphaSupport::Unsupported;
        }

        let wants_alpha = self.wants_alpha();
        let alpha_mode = if wants_alpha {
            translucent_mode.unwrap_or(CompositeAlphaMode::Opaque)
        } else if capabilities
            .alpha_modes
            .contains(&CompositeAlphaMode::Opaque)
        {
            CompositeAlphaMode::Opaque
        } else {
            capabilities
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(CompositeAlphaMode::Auto)
        };
        let format = choose_surface_format(&capabilities.formats, wants_alpha, self.prefer_sdr);

        BackdropSurfacePlan {
            wants_alpha,
            prefer_sdr: self.prefer_sdr,
            alpha_mode,
            format,
            status: self.status(),
        }
    }

    /// Applies the negotiated backdrop state onto `window`, falling back cleanly when unsupported.
    pub fn apply_to_window(&mut self, window: &Window) -> BackdropStatus {
        let next = if self.desired() {
            self.requested()
        } else {
            BackdropKind::None
        };

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowExtWindows;
            window.set_transparent(next != BackdropKind::None);
            window.set_system_backdrop(next.to_winit_windows());
            self.frame_material = next;
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = window;
            if !self.supported_system {
                self.frame_material = BackdropKind::None;
            } else {
                window.set_transparent(next != BackdropKind::None);
                window.set_blur(next == BackdropKind::Acrylic);
                self.frame_material = next;
            }
        }

        self.status()
    }

    /// Records a platform refusal so subsequent frames fall back to opaque composition.
    pub fn mark_frame_failed(&mut self) {
        self.frame_material = BackdropKind::None;
        self.frame_failed = true;
        self.frame_failures = self.frame_failures.saturating_add(1);
    }

    fn retry_failed_frame(&mut self) {
        if self.frame_failed && self.frame_failures < MAX_BACKDROP_FRAME_FAILURES {
            self.frame_failed = false;
        }
    }

    /// Resolves the window clear color: transparent when backdrop is active,
    /// `inactive_tint` when Acrylic is paused due to focus loss, or `opaque_fallback` otherwise.
    #[must_use]
    pub fn effective_clear_color(&self, opaque_fallback: Color) -> Color {
        if self.is_active() {
            Color::TRANSPARENT
        } else if self.requested() == BackdropKind::Acrylic
            && self.policy() == BackdropStatus::Inactive
        {
            inactive_tint(self.appearance.is_dark).with_alpha(1.0)
        } else {
            opaque_fallback.with_alpha(1.0)
        }
    }
}

/// Chooses the best supported translucent `CompositeAlphaMode` or `None` when only opaque exists.
#[must_use]
pub fn choose_translucent_alpha_mode(
    supported: &[CompositeAlphaMode],
) -> Option<CompositeAlphaMode> {
    [
        CompositeAlphaMode::PreMultiplied,
        CompositeAlphaMode::PostMultiplied,
        CompositeAlphaMode::Inherit,
    ]
    .into_iter()
    .find(|mode| supported.contains(mode))
}

/// Selects a `horizon_gpu::TextureFormat`, preferring 8-bit SDR formats when `wants_alpha && prefer_sdr`
/// while preserving HDR formats otherwise (mirrors C# `Swapchain.ChooseSurfaceFormat` tests).
#[must_use]
pub fn choose_surface_format(
    formats: &[TextureFormat],
    wants_alpha: bool,
    prefer_sdr: bool,
) -> Option<TextureFormat> {
    if wants_alpha && prefer_sdr {
        let sdr_preferred = [
            // Prefer the C# compositor's plain BGRA format. WebGPU can expose
            // only RGBA or an sRGB view, so keep advertised SDR alternatives.
            TextureFormat::Bgra8Unorm,
            TextureFormat::Bgra8UnormSrgb,
            TextureFormat::Rgba8Unorm,
            TextureFormat::Rgba8UnormSrgb,
        ];
        if let Some(found) = sdr_preferred.into_iter().find(|f| formats.contains(f)) {
            return Some(found);
        }
    }
    formats.first().copied()
}

const fn default_backdrop_support() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}
