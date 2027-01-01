use super::*;
use crate::components3d::{Switch3D, Upscaling3D};
use crate::desktop::{MemoryStorage, StorageBackend};
use std::{path::PathBuf, sync::Arc};

const GAME: Rect = Rect::new(0., 0., 1440., 900.);

fn window() -> GraphicsWindow3D {
    let mut w = GraphicsWindow3D::default();
    w.set_support(GraphicsSupport3D {
        adapter: "Test".to_string(),
        backend: "Test".to_string(),
        dlss: None,
        ray_reconstruction: None,
        rays: None,
        gi: None,
        reflex: None,
        camera: None,
        frame_warp: None,
        generation: None,
        extra: 3,
        ..Default::default()
    });
    w.open();
    w
}

fn key(w: &mut GraphicsWindow3D, k: Key) {
    assert!(w.event(
        GAME,
        &Event { time: 0., event: InputEvent::key(k, true), modifiers: Default::default(), mouse: Vec2::ZERO }
    ));
}

#[test]
fn switching_and_reverting_restore_every_preset_and_the_authors_values() {
    let mut w = window();
    key(&mut w, Key::Right);
    assert_eq!(w.preview().selected, Quality3D::Performance);
    key(&mut w, Key::Down);
    key(&mut w, Key::Down);
    key(&mut w, Key::Left);
    assert_eq!(w.preview().current().graphics.render_scale, Some(1.));
    w.choose(Quality3D::Cinematic);
    assert_eq!(w.preview().current(), Preset3D::default());
    w.change(Target::Row(3, 1), 1);
    w.apply().unwrap();
    assert!(w.take_applied());
    assert!(!w.take_applied());
    w.change(Target::Reset, 1);
    assert!(w.changed());
    w.choose(Quality3D::Auto);
    w.change(Target::Row(0, 1), 1);
    key(&mut w, Key::Escape);
    assert!(!w.is_open());
    assert!(!w.changed());
    assert_eq!(w.preview().selected, Quality3D::Cinematic);
    assert_eq!(w.preview().current().graphics.shadows, Quality3D::Performance);
    let base = ByHand3D { bloom: Switch3D::Off, detail: Quality3D::Quality, ..Default::default() };
    let (asked, values) = w.applied().resolve(Quality3D::Auto, base);
    assert_eq!(asked, Quality3D::Cinematic);
    assert_eq!(values.bloom, Switch3D::Off);
    assert_eq!(values.detail, Quality3D::Quality);
    assert_eq!(GraphicsProfiles3D::default().resolve(Quality3D::Quality, base), (Quality3D::Quality, base));
    w.open();
    w.choose(Quality3D::Performance);
    assert_eq!(w.preview().current().graphics.render_scale, Some(1.));
    w.change(Target::Reset, 1);
    assert_eq!(w.preview().presets.len(), 1);
}

#[test]
fn only_supported_modes_are_selectable_and_dlaa_owns_antialiasing() {
    let mut w = window();
    w.section(3);
    w.change(Target::Row(0, 1), 1);
    w.change(Target::Row(0, 1), 1);
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::Dlaa);
    assert!(w.disabled(Row::Aa).is_some());
    assert!(w.disabled(Row::Scale).is_some());
    assert!(w.disabled(Row::Generation).is_none());
    w.change(Target::Row(3, -1), -1);
    assert_eq!(w.preview().current().extra_frames, Some(3));
    w.change(Target::Row(0, -1), -1);
    assert_eq!(w.preview().current().extra_frames, Some(0));
    assert!(w.disabled(Row::Generation).is_some());
    w.support = Support::default();
    for _ in 0..10 {
        w.change(Target::Row(0, 1), 1);
        assert!(matches!(w.preview().current().graphics.upscaling, Upscaling3D::Native | Upscaling3D::Auto));
    }
    w.section(2);
    for i in 0..w.rows().len() {
        w.change(Target::Row(i, 1), 1);
    }
    assert_eq!(w.preview().current().graphics.rtxgi, Switch3D::Auto);
    assert_eq!(w.preview().current().graphics.ray_history, None);
}

#[test]
fn saved_edits_are_per_game_and_never_clobber_another_edit() {
    let storage: Arc<dyn StorageBackend> = Arc::new(Arc::new(MemoryStorage::new()));
    let path = PathBuf::from("/horizon/test/settings.json");
    let load = || profiles::File::load(storage.clone(), path.clone());
    let mut w = window();
    let (a, _) = load().unwrap();
    w.file = Some(a);
    w.choose(Quality3D::Balanced);
    w.section(2);
    for row in [Row::Cache, Row::RayReflections] {
        let index = w.rows().iter().position(|r| *r == row).unwrap();
        w.change(Target::Row(index, 1), 1);
    }
    w.choose(Quality3D::Quality);
    w.section(3);
    w.change(Target::Row(0, -1), 1);
    w.change(Target::Row(1, -1), 1);
    assert!(!storage.exists(&path));
    w.apply().unwrap();
    let (_, saved) = load().unwrap();
    assert_eq!(&saved, w.preview());
    assert_eq!(saved.presets[&Quality3D::Balanced].graphics.ray_cache_mib, Some(10));
    assert_eq!(saved.presets[&Quality3D::Balanced].graphics.ray_reflections, Switch3D::On);
    assert_eq!(saved.current().graphics.ray_reflections, Switch3D::Auto);
    assert_eq!(saved.current().graphics.upscaling, Upscaling3D::DlssUltraPerformance);
    assert_eq!(saved.current().latency, Some(Latency::Boost));
    w.change(Target::Reset, 1);
    for bad in [
        "broken",
        r#"{"version":2,"profiles":{"selected":"Auto","presets":{}}}"#,
        r#"{"version":1,"profiles":{"selected":"Auto","presets":{"Auto":{"graphics":{"render_scale":-1.0}}}}}"#,
    ] {
        super::super::prefs::write_text(storage.as_ref(), &path, bad).unwrap();
        assert!(w.apply().is_err());
        assert!(load().is_err());
        assert!(w.changed());
        assert_eq!(storage.read(&path).unwrap(), bad.as_bytes());
        assert_eq!(&saved, w.applied());
    }
}

#[test]
fn ray_controls_never_stop_on_a_fragment_of_the_next_row() {
    let n = SECTIONS[2].1.len();
    for height in [240., 430., 532., 670., 690., 770., 1080.] {
        let area = Rect::new(18., 45., 1076., height);
        for scroll in [0., 0.5, 18., 37., 57., 75., 94., 800.] {
            let l = Layout::new(area, n, None, scroll, true);
            for i in 0..n {
                let r = l.row(i);
                if r.bottom() > l.body.y + 0.01 && r.y < l.body.bottom() - 0.01 {
                    assert!(l.body.expand(0.01).contains_rect(r), "height {height}, scroll {scroll}, row {i}");
                }
            }
        }
    }
}

#[test]
fn pointer_hits_and_focus_follow_rows_at_small_and_large_sizes() {
    for area in
        [GAME, Rect::new(55., 87., 509., 405.), Rect::new(0., 0., 320., 240.), Rect::new(90., 20., 2350., 1350.)]
    {
        let mut w = window();
        w.section(2);
        let l = w.layout(area);
        assert!(area.expand(0.01).contains_rect(l.panel));
        assert!(l.panel.contains_rect(l.body));
        let r = l.row(0);
        let p = Vec2::new(r.right() - 25. * (area.width / 508.).min(1.), r.center().y);
        assert_eq!(l.hit(p), Some(Target::Row(0, 1)));
        let e = Event {
            time: 0.,
            event: InputEvent::mouse(MouseButton::Left, true, p),
            modifiers: Default::default(),
            mouse: p,
        };
        w.event(area, &e);
        assert_eq!(w.preview().current().graphics.ray_shadows, Switch3D::On);
        for _ in 1..w.rows().len() {
            w.key(Key::Down, false, area);
        }
        let l = w.layout(area);
        let last = l.row(w.rows().len() - 1);
        assert!(l.body.expand(0.1).contains_rect(last));
        let right = Vec2::new(last.right() - 25. * (area.width / 508.).min(1.), last.center().y);
        assert_eq!(l.hit(right), Some(Target::Row(w.rows().len() - 1, 1)));
        w.draw(&mut Canvas::default(), area, 1. / 60., None, None);
    }
}

#[test]
fn closing_the_menu_consumes_the_hold_and_release_without_waiting_for_movement_keys() {
    let mut w = window();
    let mut i = InputState::default();
    i.push(InputEvent::Focus(true));
    i.push(InputEvent::key(Key::W, true));
    i.push(InputEvent::key(Key::Escape, true));
    assert!(w.input(GAME, &i));
    assert!(!w.is_open());
    i.end_frame();
    assert!(w.input(GAME, &i));
    i.push(InputEvent::key(Key::Escape, false));
    assert!(w.input(GAME, &i));
    i.end_frame();
    assert!(!w.input(GAME, &i));
    assert!(i.down(Key::W));
    i.push(InputEvent::key(Key::F2, true));
    assert!(w.input(GAME, &i));
    assert!(w.is_open());
}

#[test]
fn camera_controls_are_specific_to_the_host_and_respect_the_driver() {
    let mut w = window();
    w.section(3);
    let index = |w: &GraphicsWindow3D, row| w.rows().iter().position(|r| *r == row).unwrap();
    let change = |w: &mut GraphicsWindow3D, row, dir| w.change(Target::Row(index(w, row), dir), dir);
    change(&mut w, Row::Reconstruction, -1);
    change(&mut w, Row::Generation, -1);
    assert_eq!(w.preview.current().warp, Some(WarpMode::Off));
    change(&mut w, Row::Warp, -1); // Off to Auto
    change(&mut w, Row::Warp, -1);
    let settings = w.preview.current().video(Default::default());
    assert_eq!(settings.warp, WarpMode::Reflex2);
    assert_eq!(settings.extra_frames, 0);
    assert_eq!(settings.effective_latency(), Latency::On);
    change(&mut w, Row::Generation, 1);
    assert_eq!(w.preview.current().warp, Some(WarpMode::Off));
    w.support.frame_warp = Some("No runtime");
    change(&mut w, Row::Warp, -1);
    change(&mut w, Row::Warp, -1);
    assert_eq!(w.preview.current().warp, Some(WarpMode::ReflexPrediction));
    w.support.camera = Some("No camera");
    change(&mut w, Row::Warp, -1);
    assert_eq!(w.preview.current().warp, Some(WarpMode::Horizon));
    w.change(Target::Reset, 1);
    let mut w = w.in_editor();
    assert!(!w.rows().contains(&Row::Generation));
    assert!(!w.rows().contains(&Row::Latency));
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        change(&mut w, Row::ViewWarp, 1);
        change(&mut w, Row::WarpLimit, -1);
        assert_eq!(w.preview.current().warp, Some(WarpMode::Horizon));
        assert_eq!(w.preview.current().warp_limit_mdeg, Some(2000));
        change(&mut w, Row::ViewWarp, 1);
        assert_eq!(w.preview.current().warp, None);
        w.revert();
        assert_eq!(w.preview.current().warp_limit_mdeg, None);
    }
}

#[test]
fn model_choices_follow_the_effective_reconstruction_without_overwriting_inheritance() {
    use crate::render3d::{DlssModel, DlssQuality, RayModel, Reconstruction3D};
    let mut w = window();
    w.section(3);
    let edit = |w: &mut GraphicsWindow3D, row| {
        let i = w.rows().iter().position(|r| *r == row).unwrap();
        w.change(Target::Row(i, 1), 1);
    };
    assert!(w.disabled(Row::Denoise).is_some());
    let mut view = Quality3D::Quality.settings().unwrap();
    view.reconstruction = Reconstruction3D::Dlss(DlssQuality::Quality);
    view.dlss.ray_reconstruction = true;
    w.observe(&view);
    edit(&mut w, Row::Model);
    let graphics = w.preview.current().graphics;
    assert_eq!(graphics.ray_model, RayModel::D);
    assert_eq!(graphics.ray_reconstruction, Switch3D::Auto);
    assert_eq!(graphics.dlss_model, DlssModel::Automatic);
    edit(&mut w, Row::Denoise);
    edit(&mut w, Row::Denoise);
    edit(&mut w, Row::Model);
    let graphics = w.preview.current().graphics;
    assert_eq!(graphics.ray_model, RayModel::D);
    assert_eq!(graphics.dlss_model, DlssModel::J);
    graphics.apply(&mut view);
    assert!(!view.dlss.ray_reconstruction);
    assert_eq!(view.dlss.model, DlssModel::J);
    w.support.ray_reconstruction = Some("No RR");
    assert_eq!(w.disabled(Row::Denoise), Some("No RR"));
}

#[test]
fn metal_hides_unsupported_providers_and_uses_the_selected_algorithm() {
    use crate::render3d::{MetalFxMode as M, MetalFxQuality as Q, Reconstruction3D as R, Settings3D};
    let mut w = window();
    w.support = Support { backend: "Metal".into(), metal_fx_spatial: true, ..Default::default() };
    w.section(3);
    assert!(!w.rows().contains(&Row::Latency));
    assert!(!w.rows().contains(&Row::Model));
    w.change(Target::Row(0, -1), -1);
    let mut view = Settings3D::default();
    w.preview().current().graphics.upscaling.apply(&mut view);
    assert_eq!(view.reconstruction, R::MetalFx(M::Spatial, Q::Performance));
    assert!(w.disabled(Row::Aa).is_some());
    w.change(Target::Row(0, -1), -1);
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::MetalFxSpatial);
    w.change(Target::Row(0, -1), -1);
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::Native);
    w.editor = true;
    w.support.metal_fx_temporal = true;
    w.support.metal_fx_denoised = true;
    assert!(w.rows().contains(&Row::ViewWarp));
    for mode in [M::Temporal, M::Denoised, M::Spatial] {
        for quality in [Q::Quality, Q::Performance] {
            w.change(Target::Row(0, 1), 1);
            w.preview().current().graphics.upscaling.apply(&mut view);
            assert_eq!(view.reconstruction, R::MetalFx(mode, quality));
        }
    }
}

#[test]
fn dynamic_generation_follows_device_limits_and_resets_on_a_warp_or_provider_change() {
    let mut w = window();
    w.support.dynamic_generation = true;
    w.support.nis = None;
    w.section(3);
    for _ in 0..2 {
        w.change(Target::Row(0, 1), 1);
    }
    w.change(Target::Row(3, -1), -1);
    let active = w.preview().current().video(VideoSettings::default());
    assert_eq!(active.dynamic_target_hz, Some(240));
    assert_eq!(active.extra_frames, 0);
    assert!(active.generation_requested());
    assert_eq!(active.effective_latency(), Latency::On);
    w.change(Target::Row(4, 1), 1);
    assert_eq!(w.preview().current().dynamic_target_hz, None);
    w.change(Target::Row(3, -1), -1);
    w.change(Target::Row(0, -1), -1);
    let base = VideoSettings { dynamic_target_hz: Some(144), ..Default::default() };
    assert!(!w.preview().current().video(base).generation_requested());
    w.change(Target::Row(0, -1), -1);
    w.change(Target::Row(0, -1), -1);
    assert!(w.preview().current().graphics.upscaling.uses_nis());
    assert!(w.disabled(Row::Generation).is_some());
    assert!(w.disabled(Row::NisSharpness).is_none());
}

#[test]
fn image_controls_validate_and_survive_preset_round_trip() {
    let mut p = Preset3D::default();
    p.graphics.nis_sharpness = Some(0.5);
    p.graphics.dynamic_vibrance = Some(0.25);
    p.graphics.saturation_boost = Some(0.7);
    let encoded = serde_json::to_string(&p).unwrap();
    let decoded: Preset3D = serde_json::from_str(&encoded).unwrap();
    assert_eq!(p, decoded);
    let mut v = crate::render3d::Settings3D::default();
    p.graphics.apply(&mut v);
    assert_eq!(v.enhancements.sharpness, 0.5);
    assert_eq!(v.enhancements.vibrance, 0.25);
    assert_eq!(v.enhancements.saturation_boost, 0.7);
    let mut profiles = GraphicsProfiles3D::default();
    profiles.presets.insert(Quality3D::Auto, p);
    profiles.validate().unwrap();
    p.graphics.dynamic_vibrance = Some(f32::NAN);
    profiles.presets.insert(Quality3D::Auto, p);
    assert!(profiles.validate().is_err());
}

#[test]
fn metal_interpolates_only_temporal_game_views_and_keeps_the_choice_per_preset() {
    let mut w = window();
    w.support = Support {
        backend: "Metal".into(),
        metal_fx_spatial: true,
        metal_fx_temporal: true,
        metal_fx_denoised: true,
        metal_fx_interpolation: true,
        extra: 1,
        generation: None,
        ..Default::default()
    };
    w.section(3);
    assert_eq!(w.rows()[1], Row::Generation);
    assert!(w.disabled(Row::Generation).is_some());
    for _ in 0..2 {
        w.change(Target::Row(0, 1), 1);
    }
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::MetalFxQuality);
    assert_eq!(w.disabled(Row::Generation), None);
    w.change(Target::Row(1, -1), -1);
    let inherited = VideoSettings { dynamic_target_hz: Some(120), ..Default::default() };
    let active = w.preview().current().video(inherited);
    assert_eq!(active.extra_frames, 1);
    assert_eq!(active.latency, Latency::Off);
    assert_eq!(active.dynamic_target_hz, None);
    assert_eq!(active.warp, WarpMode::Off);
    for _ in 0..2 {
        w.change(Target::Row(0, 1), 1);
    }
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::MetalFxDenoised);
    assert_eq!(w.preview().current().video(inherited).extra_frames, 1);
    w.change(Target::Row(2, 1), 1);
    assert!(!w.preview().current().video(inherited).generation_requested());
    w.change(Target::Row(1, -1), -1);
    for _ in 0..2 {
        w.change(Target::Row(0, 1), 1);
    }
    assert_eq!(w.preview().current().graphics.upscaling, Upscaling3D::MetalFxSpatial);
    assert!(w.disabled(Row::Generation).is_some());
    assert!(!w.preview().current().video(inherited).generation_requested());
    w.editor = true;
    assert!(!w.rows().contains(&Row::Generation));
}
