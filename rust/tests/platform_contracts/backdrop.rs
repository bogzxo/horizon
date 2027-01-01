//! Backdrop material selection, the policy that resolves it against the system's preferences, the
//! surface it asks the presentation layer for, and the frame's corner and border colours.
//!
//! C# sources: `WindowsBackdropTests`, `Win32ChromeTests` (border colour) and `MaximisedBoundsTests`
//! (corner preference). The controller cases at the end have no C# test: they run the whole plan the
//! way the host does, with a `horizon_gpu::SurfaceCapabilities` in place of what a surface reports.
//!
//! `BackdropController::new` reads `HORIZON_WIN_BACKDROP`, `HORIZON_WIN_BACKDROP_TRANSPARENCY` and
//! `HORIZON_WIN_BACKDROP_FOCUS` as the C# class does, and these tests set none of them: run them with
//! those unset.

use horizon::desktop::{
    AppearancePreferences, BackdropController, BackdropKind, BackdropStatus,
    MAX_BACKDROP_FRAME_FAILURES, WindowCornerPreference, acrylic_gradient, choose_surface_format,
    choose_translucent_alpha_mode, encode_border_rgb, inactive_tint, resolve_corner_preference,
    resolve_policy, resolve_wants_alpha,
};
use horizon::prelude::Color;
use horizon_gpu::{CompositeAlphaMode, PresentMode, SurfaceCapabilities, TextureFormat};

// ---------------------------------------------------------------------------------------------------
// Parsing and the request (WindowsBackdropTests)
// ---------------------------------------------------------------------------------------------------

#[test]
fn only_explicit_backdrop_materials_are_enabled() {
    for (value, expected) in [
        (None, BackdropKind::None),
        (Some("off"), BackdropKind::None),
        (Some("unknown"), BackdropKind::None),
        (Some("mica"), BackdropKind::Mica),
        (Some("mica_alt"), BackdropKind::MicaAlt),
        (Some("acrylic"), BackdropKind::Acrylic),
    ] {
        assert_eq!(BackdropKind::parse(value), expected, "{value:?}");
    }
}

#[test]
fn the_application_can_request_any_material_and_the_environment_override_takes_priority() {
    use BackdropKind::{Acrylic, Mica, None as Nothing};
    for (force_off, forced, selected, expected) in [
        (false, Nothing, Nothing, Nothing),
        (false, Nothing, Acrylic, Acrylic),
        (false, Nothing, Mica, Mica),
        (false, Mica, Acrylic, Mica),
        (false, Acrylic, Nothing, Acrylic),
        (true, Nothing, Mica, Nothing),
    ] {
        assert_eq!(
            BackdropKind::resolve_request(force_off, forced, selected),
            expected,
            "force_off {force_off}, forced {forced:?}, selected {selected:?}"
        );
    }
}

#[test]
fn forcing_the_backdrop_off_beats_a_forced_material_too() {
    assert_eq!(
        BackdropKind::resolve_request(true, BackdropKind::Mica, BackdropKind::Acrylic),
        BackdropKind::None
    );
}

// ---------------------------------------------------------------------------------------------------
// The policy (WindowsBackdropTests)
// ---------------------------------------------------------------------------------------------------

#[test]
fn fallback_reasons_are_resolved_before_the_presentation_surface() {
    for (supported, reduce_transparency, high_contrast, saves_energy, expected) in [
        (true, false, false, false, BackdropStatus::WaitingForSurface),
        (
            false,
            false,
            false,
            false,
            BackdropStatus::UnsupportedSystem,
        ),
        (
            true,
            true,
            false,
            false,
            BackdropStatus::TransparencyDisabled,
        ),
        (true, false, true, false, BackdropStatus::HighContrast),
        (true, false, false, true, BackdropStatus::EnergySaver),
    ] {
        assert_eq!(
            resolve_policy(
                BackdropKind::Mica,
                false,
                supported,
                reduce_transparency,
                high_contrast,
                saves_energy,
                true
            ),
            expected,
            "supported {supported}, reduce transparency {reduce_transparency}, high contrast \
             {high_contrast}, saves energy {saves_energy}"
        );
    }
}

#[test]
fn losing_focus_uses_the_solid_fallback_for_acrylic() {
    for (requested, expected) in [
        (BackdropKind::Acrylic, BackdropStatus::Inactive),
        (BackdropKind::Mica, BackdropStatus::WaitingForSurface),
        (BackdropKind::MicaAlt, BackdropStatus::WaitingForSurface),
    ] {
        assert_eq!(
            resolve_policy(requested, false, true, false, false, false, false),
            expected,
            "{requested:?}"
        );
    }
}

#[test]
fn the_policy_names_the_first_reason_in_its_order() {
    // Forced off, then no material, then the system, then contrast, transparency and energy, as C# has it
    assert_eq!(
        resolve_policy(BackdropKind::Mica, true, false, true, true, true, false),
        BackdropStatus::OverriddenOff
    );
    assert_eq!(
        resolve_policy(BackdropKind::None, false, false, true, true, true, false),
        BackdropStatus::Off
    );
    assert_eq!(
        resolve_policy(BackdropKind::Mica, false, false, true, true, true, false),
        BackdropStatus::UnsupportedSystem
    );
    assert_eq!(
        resolve_policy(BackdropKind::Mica, false, true, true, true, true, false),
        BackdropStatus::HighContrast
    );
    assert_eq!(
        resolve_policy(BackdropKind::Mica, false, true, true, false, true, false),
        BackdropStatus::TransparencyDisabled
    );
    assert_eq!(
        resolve_policy(
            BackdropKind::Acrylic,
            false,
            true,
            false,
            false,
            true,
            false
        ),
        BackdropStatus::EnergySaver
    );
}

#[test]
fn acrylic_keeps_a_working_surface_across_focus_changes() {
    for (policy, surface_ready, expected) in [
        (BackdropStatus::Inactive, true, true),
        (BackdropStatus::Inactive, false, false),
        (BackdropStatus::WaitingForSurface, true, true),
        (BackdropStatus::EnergySaver, true, false),
        (BackdropStatus::TransparencyDisabled, true, false),
    ] {
        assert_eq!(
            resolve_wants_alpha(BackdropKind::Acrylic, policy, surface_ready),
            expected,
            "{policy:?}, surface ready {surface_ready}"
        );
    }
}

#[test]
fn only_acrylic_keeps_a_translucent_surface_while_inactive() {
    assert!(!resolve_wants_alpha(
        BackdropKind::Mica,
        BackdropStatus::Inactive,
        true
    ));
}

// ---------------------------------------------------------------------------------------------------
// The surface
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_backdrop_can_prefer_compatible_sdr_and_hdr_remains_available_without_it() {
    let hdr = TextureFormat::Rgba16Float;
    let rgba = TextureFormat::Rgba8Unorm;
    let sdr = TextureFormat::Bgra8Unorm;

    // No wish for SDR: what the surface lists first, which is where the HDR format is put when wanted
    assert_eq!(
        choose_surface_format(&[hdr, rgba, sdr], true, false),
        Some(hdr)
    );
    assert_eq!(
        choose_surface_format(&[hdr, rgba, sdr], false, true),
        Some(hdr)
    );
    assert_eq!(
        choose_surface_format(&[hdr, rgba, sdr], true, true),
        Some(sdr)
    );
}

#[test]
fn no_formats_is_no_choice() {
    assert_eq!(choose_surface_format(&[], true, true), None);
    assert_eq!(choose_surface_format(&[], false, false), None);
}

#[test]
fn backdrop_prefers_plain_bgra8_and_falls_back_to_advertised_sdr() {
    let hdr = TextureFormat::Rgba16Float;
    for fallback in [
        TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8UnormSrgb,
        TextureFormat::Rgba8UnormSrgb,
    ] {
        assert_eq!(
            choose_surface_format(&[hdr, fallback], true, true),
            Some(fallback)
        );
        assert_eq!(
            choose_surface_format(&[hdr, fallback, TextureFormat::Bgra8Unorm], true, true),
            Some(TextureFormat::Bgra8Unorm)
        );
    }
    assert_eq!(choose_surface_format(&[hdr], true, true), Some(hdr));
    // And the gamma-encoded view is not "colours as they are"
    assert_eq!(
        choose_surface_format(
            &[
                hdr,
                TextureFormat::Bgra8UnormSrgb,
                TextureFormat::Bgra8Unorm
            ],
            true,
            true
        ),
        Some(TextureFormat::Bgra8Unorm)
    );
}

#[test]
fn the_translucent_alpha_mode_is_the_best_one_the_surface_has() {
    use CompositeAlphaMode::{Auto, Inherit, Opaque, PostMultiplied, PreMultiplied};
    assert_eq!(
        choose_translucent_alpha_mode(&[Opaque, Inherit, PostMultiplied, PreMultiplied]),
        Some(PreMultiplied)
    );
    assert_eq!(
        choose_translucent_alpha_mode(&[Opaque, Inherit, PostMultiplied]),
        Some(PostMultiplied)
    );
    assert_eq!(
        choose_translucent_alpha_mode(&[Opaque, Inherit]),
        Some(Inherit)
    );
    assert_eq!(choose_translucent_alpha_mode(&[Opaque, Auto]), None);
    assert_eq!(choose_translucent_alpha_mode(&[]), None);
}

// ---------------------------------------------------------------------------------------------------
// Frame corners, border and acrylic colours
// ---------------------------------------------------------------------------------------------------

#[test]
fn maximised_and_fullscreen_windows_use_square_corners() {
    use WindowCornerPreference::{DoNotRound, Round};
    for (maximized, fullscreen, radius, expected) in [
        (false, false, None, Round),
        (false, false, Some(8.0), Round),
        (false, false, Some(0.0), DoNotRound),
        (true, false, None, DoNotRound),
        (true, false, Some(8.0), DoNotRound),
        (false, true, None, DoNotRound),
        (false, true, Some(8.0), DoNotRound),
        (true, true, Some(8.0), DoNotRound),
    ] {
        assert_eq!(
            resolve_corner_preference(maximized, fullscreen, radius),
            expected,
            "maximised {maximized}, fullscreen {fullscreen}, radius {radius:?}"
        );
    }
}

#[test]
fn the_border_is_encoded_blue_green_red_and_clamped_per_channel() {
    // Win32ChromeTests: (-2, .5, 2) is red below 0, green halfway (128), blue above 1
    assert_eq!(encode_border_rgb(Color::rgb(-2.0, 0.5, 2.0)), 0x00FF_8000);
    assert_eq!(encode_border_rgb(Color::rgb(1.0, 0.0, 0.0)), 0x0000_00FF);
    assert_eq!(encode_border_rgb(Color::rgb(0.0, 0.0, 1.0)), 0x00FF_0000);
}

#[test]
fn the_acrylic_gradient_is_abgr_and_the_frames_default_without_a_tint() {
    assert_eq!(acrylic_gradient(None, true), 0x3B21_2120);
    assert_eq!(acrylic_gradient(None, false), 0x48FC_F7F2);
    // A tint of one's own is the same for either theme, alpha in the top byte
    let tint = Color::rgba(1.0, 0.5, 0.0, 0.25);
    assert_eq!(acrylic_gradient(Some(tint), true), 0x4000_80FF);
    assert_eq!(acrylic_gradient(Some(tint), false), 0x4000_80FF);
    // Channels outside 0..1 and the one that is not a number do not spill into their neighbours
    let wild = Color::rgba(5.0, -1.0, f32::NAN, 1.0);
    assert_eq!(acrylic_gradient(Some(wild), false), 0xFF00_00FF);
}

#[test]
fn the_inactive_tint_matches_acrylics_light_and_dark_base() {
    assert_eq!(inactive_tint(true).to_rgba8(), [32, 33, 33, 255]);
    assert_eq!(inactive_tint(false).to_rgba8(), [242, 247, 252, 255]);
}

// ---------------------------------------------------------------------------------------------------
// The controller: the plan the host builds from all of the above
// ---------------------------------------------------------------------------------------------------

fn capabilities(formats: &[TextureFormat], alpha: &[CompositeAlphaMode]) -> SurfaceCapabilities {
    SurfaceCapabilities {
        formats: formats.to_vec(),
        present_modes: vec![PresentMode::Fifo],
        alpha_modes: alpha.to_vec(),
        ..SurfaceCapabilities::default()
    }
}

fn translucent() -> SurfaceCapabilities {
    capabilities(
        &[TextureFormat::Bgra8Unorm],
        &[
            CompositeAlphaMode::Opaque,
            CompositeAlphaMode::PreMultiplied,
        ],
    )
}

fn controller() -> BackdropController {
    BackdropController::new().with_supported_system(true)
}

#[test]
fn a_controller_with_no_request_draws_opaque() {
    let mut backdrop = controller();
    let plan = backdrop.negotiate_surface(&translucent());
    assert_eq!(backdrop.requested(), BackdropKind::None);
    assert!(!plan.wants_alpha);
    assert_eq!(plan.alpha_mode, CompositeAlphaMode::Opaque);
    assert_eq!(plan.status, BackdropStatus::Off);
    assert!(!backdrop.desired());
    assert!(!backdrop.is_active());
}

#[test]
fn a_requested_material_asks_for_a_translucent_surface_until_the_frame_is_applied() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Mica);
    let plan = backdrop.negotiate_surface(&translucent());
    assert!(plan.wants_alpha);
    assert_eq!(plan.alpha_mode, CompositeAlphaMode::PreMultiplied);
    assert_eq!(plan.format, Some(TextureFormat::Bgra8Unorm));
    // The surface is ready, the window's frame has not been given the material yet
    assert_eq!(plan.status, BackdropStatus::WaitingForFrame);
    assert!(backdrop.desired());
    assert!(!backdrop.is_active());
}

#[test]
fn a_surface_that_cannot_blend_falls_back_to_opaque_and_says_why() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Mica);
    let plan = backdrop.negotiate_surface(&capabilities(
        &[TextureFormat::Bgra8Unorm],
        &[CompositeAlphaMode::Opaque],
    ));
    assert_eq!(plan.alpha_mode, CompositeAlphaMode::Opaque);
    assert_eq!(plan.status, BackdropStatus::SurfaceUnsupported);
    assert!(!backdrop.desired());
}

#[test]
fn a_system_without_the_material_says_so_and_stays_opaque() {
    let mut backdrop = BackdropController::new().with_supported_system(false);
    backdrop.request(BackdropKind::Acrylic);
    let plan = backdrop.negotiate_surface(&translucent());
    assert_eq!(plan.status, BackdropStatus::UnsupportedSystem);
    assert!(!plan.wants_alpha);
    assert_eq!(plan.alpha_mode, CompositeAlphaMode::Opaque);
}

#[test]
fn the_systems_preferences_pause_the_material() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Mica);
    backdrop.negotiate_surface(&translucent());

    let reduced = AppearancePreferences {
        reduce_transparency: true,
        ..AppearancePreferences::light_default()
    };
    backdrop.set_appearance(reduced);
    assert_eq!(backdrop.status(), BackdropStatus::TransparencyDisabled);
    assert!(!backdrop.wants_alpha());

    // High contrast is named before reduced transparency when both are on
    backdrop.set_appearance(AppearancePreferences {
        increase_contrast: true,
        ..reduced
    });
    assert_eq!(backdrop.status(), BackdropStatus::HighContrast);

    backdrop.set_appearance(AppearancePreferences::light_default());
    assert_eq!(backdrop.status(), BackdropStatus::WaitingForFrame);

    backdrop.set_energy_saver(true);
    assert_eq!(backdrop.status(), BackdropStatus::EnergySaver);
    assert!(!backdrop.wants_alpha());
    backdrop.set_energy_saver(false);
    assert!(backdrop.wants_alpha());
}

#[test]
fn an_inactive_acrylic_window_draws_the_solid_tint_and_keeps_its_surface() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Acrylic);
    backdrop.negotiate_surface(&translucent());

    backdrop.set_window_focus(false);
    assert_eq!(backdrop.status(), BackdropStatus::Inactive);
    // The translucent surface stays, so that coming back to the front needs no new swapchain
    assert!(backdrop.wants_alpha());
    let opaque = Color::rgb(0.1, 0.2, 0.3);
    assert_eq!(
        backdrop.effective_clear_color(opaque),
        inactive_tint(false),
        "the tint of the frame's theme, not the application's colour"
    );

    // An application that says it is the active one keeps the material
    backdrop.set_focus_from_application(true);
    assert_eq!(backdrop.status(), BackdropStatus::WaitingForFrame);
    assert_eq!(backdrop.effective_clear_color(opaque), opaque);
}

#[test]
fn the_inactive_tint_follows_the_dark_theme() {
    let mut backdrop = controller();
    backdrop.set_appearance(AppearancePreferences {
        is_dark: true,
        ..AppearancePreferences::light_default()
    });
    backdrop.request(BackdropKind::Acrylic);
    backdrop.negotiate_surface(&translucent());
    backdrop.set_window_focus(false);
    assert_eq!(
        backdrop.effective_clear_color(Color::rgb(1.0, 1.0, 1.0)),
        inactive_tint(true)
    );
}

#[test]
fn a_mica_window_that_loses_focus_keeps_its_material() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Mica);
    backdrop.negotiate_surface(&translucent());
    backdrop.set_window_focus(false);
    assert_eq!(backdrop.status(), BackdropStatus::WaitingForFrame);
}

#[test]
fn an_sdr_wish_picks_the_sdr_format_only_when_the_backdrop_needs_alpha() {
    let formats = [TextureFormat::Rgba16Float, TextureFormat::Bgra8Unorm];
    let caps = capabilities(
        &formats,
        &[
            CompositeAlphaMode::Opaque,
            CompositeAlphaMode::PreMultiplied,
        ],
    );

    let mut backdrop = controller();
    assert!(!backdrop.negotiate_surface(&caps).wants_alpha);
    backdrop.request(BackdropKind::Mica);
    assert!(backdrop.negotiate_surface(&caps).wants_alpha);
    assert_eq!(
        backdrop.negotiate_surface(&caps).format,
        Some(TextureFormat::Rgba16Float)
    );

    backdrop.set_prefer_sdr(true);
    assert!(backdrop.prefer_sdr());
    let plan = backdrop.negotiate_surface(&caps);
    assert!(plan.prefer_sdr);
    assert_eq!(plan.format, Some(TextureFormat::Bgra8Unorm));

    // No material wanted: the surface's own first choice, whatever the wish
    backdrop.request(BackdropKind::None);
    assert_eq!(
        backdrop.negotiate_surface(&caps).format,
        Some(TextureFormat::Rgba16Float)
    );
}

#[test]
fn a_refused_frame_falls_back_and_is_retried_only_so_many_times() {
    let mut backdrop = controller();
    backdrop.request(BackdropKind::Mica);
    backdrop.negotiate_surface(&translucent());

    backdrop.mark_frame_failed();
    assert_eq!(backdrop.status(), BackdropStatus::FrameUnavailable);
    assert!(!backdrop.wants_alpha());
    assert!(!backdrop.desired());

    // Asking for something else is a new try, until the refusals reach the limit
    let kinds = [BackdropKind::Acrylic, BackdropKind::Mica];
    for (refusals, kind) in (1..MAX_BACKDROP_FRAME_FAILURES).zip(kinds) {
        backdrop.request(kind);
        assert_ne!(
            backdrop.status(),
            BackdropStatus::FrameUnavailable,
            "retried after {refusals} refusals"
        );
        backdrop.mark_frame_failed();
    }
    assert_eq!(backdrop.status(), BackdropStatus::FrameUnavailable);
    backdrop.request(BackdropKind::Acrylic);
    assert_eq!(
        backdrop.status(),
        BackdropStatus::FrameUnavailable,
        "no more tries after {MAX_BACKDROP_FRAME_FAILURES} refusals"
    );
}

#[test]
fn the_acrylic_tint_and_the_clean_look_choose_the_gradient() {
    let mut backdrop = controller();
    assert_eq!(backdrop.acrylic_tint(), None);
    assert_eq!(backdrop.gradient_now(true), 0x3B21_2120);
    assert_eq!(backdrop.gradient_now(false), 0x48FC_F7F2);

    backdrop.set_acrylic_tint(Some(Color::rgba(1.0, 0.5, 0.0, 0.25)));
    assert_eq!(
        backdrop.acrylic_tint(),
        Some(Color::rgba(1.0, 0.5, 0.0, 0.25))
    );
    assert_eq!(backdrop.gradient_now(false), 0x4000_80FF);

    // Clean acrylic is no tint at all
    backdrop.set_clean_acrylic(true);
    assert!(backdrop.clean_acrylic());
    assert_eq!(backdrop.gradient_now(false), 0);
}
