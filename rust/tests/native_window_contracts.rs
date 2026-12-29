//! Headless desktop contracts plus opt-in Windows geometry and attached-surface probes.
#[cfg(target_os = "windows")]
#[path = "native_window_contracts/adaptive.rs"]
mod adaptive;
use horizon::{
    SurfaceRecovery,
    desktop::{WindowBounds, WindowBoundsTracker},
};

#[test]
fn recovery_snapshot_starts_idle() {
    let status = SurfaceRecovery::default();
    assert!(!status.pending);
    assert_eq!(
        (status.losses, status.failures, status.remaining_frames),
        (0, 0, 0)
    );
    assert!(status.last_error.is_none());
}

#[test]
fn restore_geometry_survives_transient_sizes_and_monitor_changes() {
    let mut tracker = WindowBoundsTracker::new([320, 200], true);
    for x in [-900, 150] {
        let normal = WindowBounds::new(Some([x, 30]), [720, 480], false);
        assert_eq!(tracker.observe_geometry(normal, false, false), normal);
        // A window of macOS keeps its points on another display, so it has more pixels there.
        let kept = if cfg!(target_os = "macos") {
            WindowBounds::new(Some([x * 3 / 2, 45]), [1080, 720], false)
        } else {
            normal
        };
        for (minimized, maximized, fullscreen, size) in [
            (false, true, false, [1920, 1080]),
            (false, false, true, [2560, 1440]),
            (true, false, false, [1, 1]),
            (false, false, false, [0, 120]),
        ] {
            let mut observed = WindowBounds::new(Some([0, 0]), size, maximized);
            observed.scale_factor = 1.5;
            let current = tracker.observe_geometry(observed, minimized, fullscreen);
            assert_eq!(
                current.size,
                if size.contains(&0) { kept.size } else { size }
            );
            assert_eq!(
                tracker.normal_bounds(),
                WindowBounds {
                    scale_factor: 1.5,
                    ..kept
                }
            );
        }
        let mut resized = WindowBounds::new(None, [800, 600], false);
        resized.scale_factor = f32::NAN;
        let current = tracker.observe_geometry(resized, false, false);
        assert_eq!(current.position, kept.position);
        assert_eq!(current.scale_factor, 1.);
        assert_eq!(current, tracker.normal_bounds());
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod isolated {
    use horizon::desktop::{
        BackdropController, BackdropKind as Kind, BackdropStatus as Status, DisplayTimingInfo,
        PathRoots, PlatformPaths,
    };
    use std::{env, fs, process::Command};

    const CHILD: &str = "HORIZON_TEST_WINDOW_CONTRACT_CHILD";

    // A new executable per environment. Never change process-wide environment
    // in the test runner or touch the actual program directory.
    fn run_case(name: &str, hz: &str, material: &str, transparency: &str, focus: &str) {
        let mut command = Command::new(env::current_exe().unwrap());
        let result = command
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, name)
            .env("HORIZON_DISPLAY_HZ", hz)
            .env("HORIZON_WIN_BACKDROP", material)
            .env("HORIZON_WIN_BACKDROP_TRANSPARENCY", transparency)
            .env("HORIZON_WIN_BACKDROP_FOCUS", focus)
            .env("HORIZON_SHADER_CACHE", "inherited-sentinel")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{name}: {result:?}"
        );
    }

    #[test]
    fn display_and_backdrop_precedence() {
        let name = "isolated::display_and_backdrop_precedence";
        if env::var(CHILD).as_deref() != Ok(name) {
            for args in [
                ("144.5", "acrylic", "", "inactive"),
                ("NaN", "off", "", ""),
                ("1001", "mica", "off", "inactive"),
                ("", "unknown", "", ""),
            ] {
                run_case(name, args.0, args.1, args.2, args.3);
            }
            return;
        }
        let (hz, kind, status) = match env::var("HORIZON_WIN_BACKDROP").unwrap().as_str() {
            "acrylic" => (Some(144.5), Kind::Acrylic, Status::Inactive),
            "off" => (None, Kind::None, Status::OverriddenOff),
            "mica" => (None, Kind::Mica, Status::TransparencyDisabled),
            "unknown" => (None, Kind::MicaAlt, Status::WaitingForSurface),
            _ => unreachable!(),
        };
        for refresh in [60., 120.] {
            assert_eq!(DisplayTimingInfo::UNKNOWN.effective_refresh_hz(), hz);
            assert_eq!(
                DisplayTimingInfo::new(refresh, 40., true).effective_refresh_hz(),
                hz.or(Some(refresh))
            );
            let mut pane = BackdropController::new().with_supported_system(true);
            pane.request(Kind::MicaAlt);
            pane.set_window_focus(true);
            assert_eq!(pane.requested(), kind);
            assert_eq!(pane.status(), status);
            if kind == Kind::Acrylic {
                assert!(!pane.window_focused());
                pane.set_focus_from_application(true);
                assert_eq!(pane.status(), Status::WaitingForSurface);
                pane.set_focus_from_application(false);
                assert_eq!(pane.status(), Status::Inactive);
            }
        }
    }

    #[test]
    fn cache_override_across_portable_sessions() {
        let name = "isolated::cache_override_across_portable_sessions";
        if env::var(CHILD).as_deref() != Ok(name) {
            run_case(name, "", "", "", "");
            return;
        }
        let root = env::temp_dir().join(format!("horizon-path-session-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let program = root.join("program");
        fs::create_dir(&program).unwrap();
        PlatformPaths::set_program_override(Some(program.clone()));
        PlatformPaths::set_roots_override(Some(PathRoots {
            config: root.join("config"),
            data: root.join("data"),
            state: root.join("state"),
            cache: root.join("cache"),
        }));
        for (i, portable) in [false, true, false].into_iter().enumerate() {
            PlatformPaths::set_beside_program(portable);
            assert_eq!(PlatformPaths::beside_program(), portable);
            let isolated = root.join(format!("private-{i}"));
            PlatformPaths::set_cache_directory_override(Some(isolated.clone()));
            assert_eq!(PlatformPaths::cache("game").unwrap(), isolated);
            assert!(isolated.is_dir());
            assert_eq!(
                env::var("HORIZON_SHADER_CACHE").unwrap(),
                "inherited-sentinel"
            );
            PlatformPaths::set_cache_directory_override(None);
            let fallback = if portable {
                program.join("cache")
            } else {
                root.join("cache/game")
            };
            assert_eq!(PlatformPaths::cache("game").unwrap(), fallback);
            assert!(fallback.is_dir());
        }
        // Only the freshly created child-owned tree.
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires an isolated Windows profile and exclusive desktop mutex"]
fn owned_window_smoke() {
    use std::{env, path::PathBuf};
    let root = PathBuf::from(
        env::var_os("HORIZON_WINDOW_SMOKE_DIR").expect("use an isolated window smoke runner"),
    )
    .canonicalize()
    .unwrap();
    assert_eq!(env::current_dir().unwrap().canonicalize().unwrap(), root);
    for key in [
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ] {
        let path = PathBuf::from(env::var_os(key).expect("missing isolated profile"))
            .canonicalize()
            .unwrap();
        assert!(
            path.starts_with(&root) && path != root,
            "{key} outside smoke directory"
        );
    }
    std::fs::File::create_new(root.join("window-smoke.started")).expect("use a fresh directory");

    use horizon::desktop::{
        BackdropController, BoundsRestoreOutcome, WindowBoundsTracker, enumerate_monitors,
    };
    use std::time::{Duration, Instant};
    use winit::{
        application::ApplicationHandler,
        dpi::PhysicalSize,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        platform::windows::EventLoopBuilderExtWindows,
        window::{Window, WindowId},
    };
    struct Probe {
        window: Option<Window>,
        tracker: WindowBoundsTracker,
        focus: BackdropController,
        deadline: Instant,
        restored: bool,
        finished: bool,
    }
    impl ApplicationHandler for Probe {
        fn resumed(&mut self, events: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            let window = events
                .create_window(
                    Window::default_attributes()
                        .with_title("Horizon isolated bounds probe")
                        .with_active(false)
                        .with_inner_size(PhysicalSize::new(420, 300)),
                )
                .unwrap();
            let monitors = enumerate_monitors(&window);
            assert!(!monitors.is_empty());
            assert!(monitors.iter().all(|m| m.scale_factor.is_finite()
                && m.scale_factor > 0.
                && !m.size.contains(&0)));
            let original = self.tracker.capture_from_window(&window);
            assert_eq!(original.size, [420, 300]);
            assert_eq!(original.scale_factor, window.scale_factor() as f32);
            let focused = window.has_focus();
            self.focus.set_window_focus(focused);
            assert_eq!(self.focus.window_focused(), focused);
            window.set_cursor_hittest(false).unwrap();
            window.set_cursor_hittest(true).unwrap();
            println!(
                "monitors={} scale={} initial={:?} focused={} hit_test=disabled+enabled",
                monitors.len(),
                original.scale_factor,
                original.size,
                focused
            );
            self.window = Some(window);
            let _ = self
                .window
                .as_ref()
                .unwrap()
                .request_inner_size(PhysicalSize::new(520, 360));
        }
        fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
            let Some(window) = self.window.as_ref().filter(|w| w.id() == id) else {
                return;
            };
            match event {
                WindowEvent::Focused(active) => {
                    println!("focus={active}");
                    self.focus.set_window_focus(active);
                    assert_eq!(self.focus.window_focused(), active);
                }
                WindowEvent::CloseRequested => events.exit(),
                WindowEvent::ScaleFactorChanged {
                    scale_factor,
                    mut inner_size_writer,
                } => {
                    self.tracker.handle_scale_factor_changed(
                        window,
                        scale_factor,
                        &mut inner_size_writer,
                    );
                }
                _ => {}
            }
        }
        fn about_to_wait(&mut self, events: &ActiveEventLoop) {
            let now = Instant::now();
            if now >= self.deadline {
                events.exit();
                return;
            }
            events.set_control_flow(ControlFlow::WaitUntil(
                (now + Duration::from_millis(30)).min(self.deadline),
            ));
            let Some(window) = &self.window else { return };
            if !self.restored && window.inner_size() == PhysicalSize::new(520, 360) {
                let saved = self.tracker.normal_bounds();
                assert_eq!(self.tracker.capture_from_window(window).size, [520, 360]);
                assert!(matches!(
                    self.tracker.restore_bounds(window, saved),
                    BoundsRestoreOutcome::Restored | BoundsRestoreOutcome::RestoredSizeOnly
                ));
                println!("resize=520x360 restore_requested");
                self.restored = true;
            } else if self.restored && window.inner_size() == PhysicalSize::new(420, 300) {
                assert_eq!(self.tracker.capture_from_window(window).size, [420, 300]);
                println!("restore=420x300 verified");
                self.finished = true;
                events.exit();
            }
        }
    }
    let mut probe = Probe {
        window: None,
        tracker: WindowBoundsTracker::new([200, 120], true),
        focus: BackdropController::new(),
        deadline: Instant::now() + Duration::from_secs(8),
        restored: false,
        finished: false,
    };
    EventLoop::builder()
        .with_any_thread(true)
        .build()
        .unwrap()
        .run_app(&mut probe)
        .unwrap();
    assert!(probe.finished);
}

mod window_policy {
    use horizon::{
        core::{Rect, Vec2},
        desktop::{DisplayTimingInfo as Timing, bounds::TitleBarDragArea},
    };

    #[test]
    fn rational_rates_preserve_fractional_hertz() {
        for (n, d, expected) in [
            (60000, 1001, 59.94005994),
            (144000, 1000, 144.),
            (240, 1, 240.),
            (60, 0, 0.),
        ] {
            assert!((Timing::hertz(n, d) - expected).abs() < 1e-8);
        }
    }

    #[test]
    fn variable_refresh_needs_boost_and_a_higher_physical_rate() {
        for (path, physical, boost, high, low, variable) in [
            (144., 0., false, 144., 144., false),
            (60., 120., true, 120., 60., true),
            (60., 120., false, 60., 60., false),
            (60., 0., true, 60., 60., false),
            (144., 120., true, 144., 144., false),
            (60., f64::INFINITY, true, 60., 60., false),
        ] {
            assert_eq!(
                Timing::from_rates(path, physical, boost),
                Timing::new(high, low, variable)
            );
        }
        assert_eq!(Timing::from_rates(0., 120., true), Timing::UNKNOWN);
    }

    fn bar() -> TitleBarDragArea {
        TitleBarDragArea::new(
            Rect::new(0., 0., 1600., 72.),
            &[
                Rect::new(40., 0., 160., 72.),
                Rect::new(1500., 0., 100., 72.),
            ],
        )
    }

    #[test]
    fn controls_keep_their_pixels() {
        let bar = bar();
        assert!(bar.contains(Vec2::new(800., 30.)));
        for (x, y) in [
            (100., 30.),
            (1550., 30.),
            (800., 100.),
            (800., 72.),
            (1600., 0.),
        ] {
            assert!(!bar.contains(Vec2::new(x, y)));
        }
        assert!(bar.contains(Vec2::new(200., 0.)));
        assert!(!TitleBarDragArea::default().contains(Vec2::ZERO));
    }

    #[test]
    fn logical_points_are_scaled_once_before_hit_testing() {
        let bar = bar();
        for (x, y, drag) in [
            (60., 15., false),
            (400., 15., true),
            (400., 50., false),
            (760., 15., false),
        ] {
            assert_eq!(bar.contains_logical(Vec2::new(x, y), Vec2::splat(2.)), drag);
        }
        assert!(!bar.contains(Vec2::new(100., 15.)));
        assert!(bar.contains(Vec2::new(400., 50.)));
    }
}
