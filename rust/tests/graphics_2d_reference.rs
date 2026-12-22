//! CPU-side 2D graphics contracts. No display, profile or device is opened.
use horizon::{
    Frame, FramePolicy, GameEngine, Scene, SceneContext, SurfaceCommand, SurfaceState,
    SurfaceStatus,
    core::Color,
    desktop::{DisplayColorGamut, DisplayColorInfo},
    graphics::UiHdr,
    presentation::{DisplayColorStatus, HdrFallback, HdrPreference},
};

fn extended() -> DisplayColorInfo {
    DisplayColorInfo {
        is_hdr_active: true,
        current_headroom: 3.,
        max_potential_headroom: 4.,
        sdr_white_nits: 200.,
        gamut: DisplayColorGamut::ExtendedLinearSrgb,
    }
}

#[test]
fn sdr_defaults_and_effective_headroom() {
    let sdr = DisplayColorInfo::SDR;
    assert_eq!(sdr, DisplayColorInfo::default());
    assert!(!sdr.is_hdr_active);
    assert_eq!(sdr.current_headroom, 1.);
    assert_eq!(sdr.max_potential_headroom, 1.);
    assert_eq!(sdr.sdr_white_nits, 80.);
    assert_eq!(sdr.gamut, DisplayColorGamut::Srgb);
    assert_eq!(sdr.effective_headroom(), 1.);
    for (active, current, expected) in [
        (false, 4.5, 1.),
        (true, 3.75, 3.75),
        (true, 0.5, 1.),
        (true, f32::NAN, 1.),
        (true, f32::INFINITY, 1.),
    ] {
        let display = DisplayColorInfo {
            is_hdr_active: active,
            current_headroom: current,
            ..extended()
        };
        assert_eq!(display.effective_headroom(), expected);
    }
}

#[test]
fn hdr_override_tokens_and_fallback() {
    for off in ["off", "OFF", "0", "false"] {
        assert!(!HdrPreference(true).resolve(Some(off)));
    }
    for on in ["on", "ON", "1", "true"] {
        assert!(HdrPreference(false).resolve(Some(on)));
    }
    for value in [None, Some(""), Some("auto")] {
        for requested in [false, true] {
            assert_eq!(HdrPreference(requested).resolve(value), requested);
        }
    }
}

#[derive(Default)]
struct Paint {
    sample: Option<(f32, f32, Color)>,
}
impl Scene for Paint {
    fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {
        let boost = UiHdr::emissive_boost(1.25, 2.);
        self.sample = Some((
            UiHdr::effective_headroom(),
            boost,
            UiHdr::boost_rgb(Color::rgba(0.5, 0.25, 0.1, 0.8), boost),
        ));
    }
}

#[test]
fn engine_scopes_emissive_gain_to_each_frame() {
    let mut engine = GameEngine::default();
    engine.start(Paint::default());
    UiHdr::with_headroom(5., || {
        for (request, display, output, battery, low_power, fallback, bright) in [
            (false, extended(), true, false, false, None, false),
            (true, extended(), true, false, false, None, true),
            (true, extended(), true, true, false, None, false),
            (true, extended(), true, false, true, None, false),
            (
                true,
                extended(),
                false,
                false,
                false,
                Some(HdrFallback::OutputUnavailable),
                false,
            ),
            (
                true,
                DisplayColorInfo::SDR,
                true,
                false,
                false,
                Some(HdrFallback::DisplayInactive),
                false,
            ),
            (true, extended(), true, false, false, None, true),
        ] {
            let status = DisplayColorStatus::resolve(
                request,
                display,
                output,
                FramePolicy {
                    battery,
                    low_power,
                    ..Default::default()
                },
            );
            assert_eq!(status.fallback, fallback);
            engine.resources.insert(status);
            engine.scenes.active_mut::<Paint>().unwrap().sample = None;
            engine.tick(0.016);
            assert_eq!(UiHdr::effective_headroom(), 5.);
            let expected = if bright {
                (3., 2., Color::rgba(1., 0.5, 0.2, 0.8))
            } else {
                (1., 1., Color::rgba(0.5, 0.25, 0.1, 0.8))
            };
            assert_eq!(
                engine.scenes.active::<Paint>().unwrap().sample,
                Some(expected)
            );
        }
    });
}

#[derive(Default)]
struct QueueSurface(Vec<u64>);
impl Scene for QueueSurface {
    fn draw(&mut self, ctx: &mut SceneContext<'_>, _: &mut Frame) {
        let before = ctx.resources.get::<SurfaceStatus>().unwrap().clone();
        for command in [
            SurfaceCommand::Detach,
            SurfaceCommand::ResizeDetached([640, 360]),
            SurfaceCommand::Reattach,
        ] {
            self.0.push(ctx.commands.surface(command));
            assert_eq!(ctx.resources.get::<SurfaceStatus>(), Some(&before));
        }
    }
}

#[test]
fn surface_commands_wait_for_host_acknowledgement() {
    let mut engine = GameEngine::default();
    let initial = SurfaceStatus {
        state: SurfaceState::Attached,
        device_id: 1,
        extent: [320, 180],
        offscreen_frames: 0,
        last_device_loss: None,
        last_request: 0,
        error: None,
    };
    engine.resources.insert(initial.clone());
    engine.start(QueueSurface::default());
    for _ in 0..2 {
        engine.tick(0.016);
        assert_eq!(engine.resources.get::<SurfaceStatus>(), Some(&initial));
    }
    assert_eq!(
        engine.scenes.active::<QueueSurface>().unwrap().0,
        [1, 2, 3, 4, 5, 6]
    );
}

#[cfg(feature = "assets")]
mod project {
    use horizon::{
        desktop::{MemoryStorage, StorageBackend},
        graphics_menu::{
            launch::{FILE_NAME, Project, Values},
            rows::{self, GraphicsOptions, GraphicsState},
        },
    };
    use std::{io::Write, path::Path, sync::Arc};

    fn store(text: &str) -> Arc<MemoryStorage> {
        let storage = Arc::new(MemoryStorage::new());
        let mut file = storage
            .begin_write(&Path::new("project").join(FILE_NAME))
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.commit().unwrap();
        storage
    }

    #[test]
    fn versionless_preset_name_uses_utf8_byte_limit() {
        let name = "\u{e9}".repeat(48);
        let source = format!(
            r#"let graphics = {{ defaultPreset: null, presets: {{ "{name}": {{ scale: 65 }} }} }};"#
        );
        let storage = store(&source);
        let root = Path::new("project");
        let settings = rows::build(&GraphicsState::default(), &[], GraphicsOptions::default());
        let mut project = Project::load(&storage, root).unwrap();
        assert_eq!(project.default_preset, None);
        assert_eq!(project.presets[&name]["scale"], 65.);
        project.save(&storage, root, &settings).unwrap();
        project.presets.insert(format!("{name}a"), Values::new());
        assert!(
            project
                .save(&storage, root, &settings)
                .unwrap_err()
                .contains(&name)
        );
        assert_eq!(
            storage.read(&root.join(FILE_NAME)).unwrap(),
            source.as_bytes()
        );
        assert_eq!(Project::load(&storage, root).unwrap().presets.len(), 1);
    }

    #[test]
    fn malformed_fields_and_expressions_cannot_be_replaced() {
        let settings = rows::build(&GraphicsState::default(), &[], GraphicsOptions::default());
        let root = Path::new("project");
        for source in [
            "let graphics = { Defaults: {} };",
            "let graphics = { defaults: { scale: true } };",
            r#"let graphics = { defaults: { scale: 65, "scale": 50 } };"#,
            r#"let graphics = { presets: { Yard: {}, "Yard": {} } };"#,
            "let graphics = {}; let other = {};",
            "let other = {};",
            "let graphics = { defaults: { scale: 65 - 1 } };",
        ] {
            let storage = store(source);
            assert!(Project::load(&storage, root).is_err(), "{source}");
            assert!(
                Project::default().save(&storage, root, &settings).is_err(),
                "{source}"
            );
            assert_eq!(
                storage.read(&root.join(FILE_NAME)).unwrap(),
                source.as_bytes()
            );
        }
    }
}
