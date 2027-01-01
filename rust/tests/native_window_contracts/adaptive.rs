use horizon::{
    EngineConfig, Frame, GameEngine, Presenter, Scene, SceneContext,
    core::{Color, Rect},
    presentation::*,
};
use std::{
    env,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

struct Layers;
impl Scene for Layers {
    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        let [w, h] = [frame.viewport.width, frame.viewport.height];
        for i in 0..128 {
            let t = (i % 32) as f32;
            frame.canvas.fill_rect(
                Rect::new(t, t, w - 2. * t, h - 2. * t),
                Color::rgba(0.1, 0.2, t / 32., 0.1),
            );
        }
        frame
            .canvas
            .fill_rect(Rect::new(0., 0., w * 0.5, h), Color::rgb8(240, 20, 20));
        frame
            .canvas
            .fill_rect(Rect::new(w * 0.5, 0., w * 0.5, h), Color::rgb8(20, 30, 240));
    }
}

fn adaptive() -> RenderScaleChoice {
    RenderScaleChoice::new(RenderScale2D::adaptive_budget(
        AdaptiveRenderScale {
            target_gpu_ms: AdaptiveRenderScale::MIN_TARGET_GPU_MS,
            min_scale: 0.6,
            max_scale: 1.,
            scale_down_samples: 2,
            scale_up_samples: 2,
            scale_down_cooldown_frames: 0,
            scale_up_cooldown_frames: 0,
            smoothing: 1.,
            ..Default::default()
        },
        FrameScalerMode::Cas,
        0.25,
    ))
}

struct Probe {
    engine: GameEngine,
    display: Option<(Presenter, Arc<Window>)>,
    deadline: Instant,
    step: u32,
    reference: AdaptiveRenderScaleController,
    samples: u32,
    changed: bool,
    custom: Option<Vec<u8>>,
    done: bool,
}

impl ApplicationHandler for Probe {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.display.is_some() {
            return;
        }
        let window = Arc::new(
            events
                .create_window(
                    Window::default_attributes()
                        .with_title("Horizon adaptive verification")
                        .with_active(false)
                        .with_inner_size(PhysicalSize::new(800, 500)),
                )
                .unwrap(),
        );
        let presenter = pollster::block_on(Presenter::new(window.clone(), true)).unwrap();
        let info = presenter.gpu.adapter.get_info();
        println!(
            "logical_adapter={info:?} features={:?}",
            presenter.gpu.device.features()
        );
        assert_eq!(info.backend, horizon_gpu::Backend::Dx12);
        assert_eq!(info.device_type, horizon_gpu::DeviceType::DiscreteGpu);
        assert!(info.name.contains("RTX 3060"));
        assert!(
            presenter
                .gpu
                .device
                .features()
                .contains(horizon_gpu::Features::TIMESTAMP_QUERY)
        );
        self.engine.resize(presenter.size(), 1.);
        self.display = Some((presenter, window));
    }
    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            events.exit();
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        assert!(
            Instant::now() < self.deadline,
            "probe deadline step {}",
            self.step
        );
        events.set_control_flow(ControlFlow::Poll);
        let Some((p, w)) = &mut self.display else {
            return;
        };
        let n = self.step;
        if n == 8 {
            let size = w.inner_size();
            if size != PhysicalSize::new(720, 440) {
                return;
            }
            p.resize([size.width, size.height]);
            self.engine.resize(p.size(), 1.);
        }
        if n == 12 {
            let before = p.pipeline.adaptive_state();
            p.suspend();
            assert!(!p.present(self.engine.frame()).unwrap());
            assert_eq!(p.pipeline.adaptive_state(), before);
            p.resume(w.clone()).unwrap();
            println!("suspended=skipped resumed={:?}", p.size());
        }
        if n >= 16 {
            let mut choice = match n {
                16 | 17 => RenderScaleChoice::new(
                    RenderScale2D::at(0.75).with_scaler(Some(FrameScalerMode::Cas)),
                ),
                18 => RenderScaleChoice::native(),
                _ => adaptive(),
            };
            choice.custom_upscaler = n == 16;
            self.engine
                .set_presentation(Presentation2D::default().with_scale_choice(choice));
        }
        let frame = self.engine.tick(1. / 60.);
        assert!(frame.presentation.render_scale.gpu_frame_ms.is_none());
        let before = p.pipeline.adaptive_state();
        let (tx, rx) = mpsc::channel();
        let ok = if matches!(n, 16 | 17) {
            p.present_with_readback(frame, move |pixels| tx.send(pixels).unwrap())
                .unwrap()
        } else {
            p.present(frame).unwrap()
        };
        if !ok {
            assert_eq!(p.pipeline.adaptive_state(), before);
            return;
        }
        let after = p.pipeline.adaptive_state();
        let plan = p.pipeline.last_scale_plan().unwrap().clone();
        assert_eq!(plan.output_extent, p.size());
        assert!(p.stats().world_draws.instances > 0);
        if matches!(n, 16..=18) {
            assert!(!after.active);
            if n == 18 {
                assert!(!plan.active());
                self.reference.reset(adaptive().scale.adaptive);
            } else {
                assert_eq!(plan.effective_scaler, Some(FrameScalerMode::Cas));
                assert_eq!(plan.fallback, (n == 16).then_some(CUSTOM_UNAVAILABLE));
                assert_eq!(frame.presentation.scale_choice().custom_upscaler, n == 16);
                p.finish_captures();
                let capture = rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
                assert_eq!([capture.width, capture.height], p.size());
                let center = (capture.width * capture.height / 2) as usize;
                let left = (center + capture.width as usize / 4) * 4;
                let right = (center + 3 * capture.width as usize / 4) * 4;
                assert!(capture.rgba[left] > 200 && capture.rgba[left + 2] < 100);
                assert!(capture.rgba[right + 2] > 200 && capture.rgba[right] < 100);
                capture
                    .save_png(if n == 16 { "custom.png" } else { "cas.png" })
                    .unwrap();
                if n == 16 {
                    self.custom = Some(capture.rgba)
                } else {
                    assert!(
                        self.custom.take().unwrap() == capture.rgba,
                        "custom fallback differs from CAS"
                    );
                }
            }
        } else {
            assert!(after.active);
            let missing = after.last_action == AdaptiveScaleAction::IgnoredInvalid;
            if matches!(n, 0 | 12 | 19) {
                assert!(missing, "stale timestamp at {n}");
            }
            if missing {
                self.reference.update(f64::NAN);
            } else {
                assert!(after.last_gpu_ms.is_finite() && after.last_gpu_ms > 0.);
                self.samples += 1;
                self.reference.update(after.last_gpu_ms);
            }
            assert_eq!(
                after,
                self.reference.state(true),
                "one decision per attached frame {n}"
            );
            self.changed |= after.scale < 1. && plan.active();
            if n == 15 {
                assert!(self.samples > 0);
                self.samples = 0;
            }
        }
        println!(
            "frame={n} sample={:?} last_ms={} scale={} scene={:?} effective={:?} fallback={:?}",
            after.last_action,
            after.last_gpu_ms,
            after.scale,
            plan.scene_extent,
            plan.effective_scaler,
            plan.fallback
        );
        if n == 7 {
            let _ = w.request_inner_size(PhysicalSize::new(720, 440));
        }
        if n == 10 {
            events.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(100),
            ));
        }
        self.step += 1;
        if n == 34 {
            assert!(self.samples > 0 && self.changed);
            self.done = true;
            events.exit();
        }
    }
}

#[test]
#[ignore = "isolated physical DX12 RTX 3060 surface and exclusive desktop mutex required"]
fn attached_timestamp_scaling() {
    assert_eq!(env::var("HORIZON_GPU_TEST").unwrap(), "1");
    assert_eq!(env::var("WGPU_BACKEND").unwrap(), "dx12");
    let root = PathBuf::from(env::var_os("HORIZON_ADAPTIVE_PROBE").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(env::current_dir().unwrap().canonicalize().unwrap(), root);
    for key in [
        "USERPROFILE",
        "HOME",
        "TEMP",
        "TMP",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
    ] {
        let path = PathBuf::from(env::var_os(key).unwrap())
            .canonicalize()
            .unwrap();
        assert!(path.starts_with(&root) && path != root);
    }
    for (key, _) in env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("HORIZON_") {
            assert!(
                matches!(&*name, "HORIZON_GPU_TEST" | "HORIZON_ADAPTIVE_PROBE"),
                "unexpected {name}"
            );
        }
    }
    std::fs::File::create_new(root.join("started")).unwrap();
    let mut engine =
        GameEngine::new_with_render_scale(EngineConfig::default().application(), Some(adaptive()));
    engine.start(Layers);
    let mut probe = Probe {
        engine,
        display: None,
        deadline: Instant::now() + Duration::from_secs(45),
        step: 0,
        reference: AdaptiveRenderScaleController::new(adaptive().scale.adaptive),
        samples: 0,
        changed: false,
        custom: None,
        done: false,
    };
    EventLoop::builder()
        .with_any_thread(true)
        .build()
        .unwrap()
        .run_app(&mut probe)
        .unwrap();
    assert!(probe.done);
}
