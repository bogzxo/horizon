//! A 3D view that moves into a window of its own and back, with real windows on a real graphics card. Run with
//! `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib secondary::window_tests -- --ignored`. Nothing appears on
//! the display, the windows stay hidden.

use glam::Vec3;
use winit::application::ApplicationHandler;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;
use crate::EngineConfig;
use crate::components3d::{Camera3D, DirectionalLight3D, PrototypeBlock3D};
use crate::desktop::display::{ScreenRect, enumerate_monitors};
use crate::scene::{Spatial, Transform3D};

/// How often the view goes out and back.
const ROUNDS: usize = 20;

/// A block with light on it.
struct Block;

impl Scene for Block {
    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        let mut place = |at| {
            let id = ctx.world.spawn("thing");
            ctx.world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
            id
        };
        let (camera, sun, block) = (place(Vec3::new(0.0, 0.0, 6.0)), place(Vec3::ZERO), place(Vec3::ZERO));
        ctx.world.add(camera, Camera3D::default());
        ctx.world.add(sun, DirectionalLight3D::default());
        ctx.world.add(block, PrototypeBlock3D::default());
    }
}

/// Which renderer a window has, by where it lies in memory.
fn renderer(presenter: &mut Presenter) -> Option<*const crate::render3d::Render3D> {
    presenter.render3d().map(|renderer| std::ptr::from_ref(&*renderer))
}

/// Draws until the window has a renderer, which is made beside the frames.
fn draw(engine: &mut GameEngine, presenter: &mut Presenter) -> *const crate::render3d::Render3D {
    let end = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        presenter.present(engine.tick(1.0 / 60.0)).expect("a frame");
        if let Some(renderer) = renderer(presenter) {
            return renderer;
        }
        assert!(Instant::now() < end, "no renderer");
    }
}

#[derive(Default)]
struct Show {
    done: bool,
}

impl Show {
    fn run(&mut self, events: &WindowLoop<'_>, window: Arc<Window>) {
        let mut host = pollster::block_on(Presenter::new(window.clone(), true)).expect("a graphics card");
        let mut engine = GameEngine::new(EngineConfig::default());
        engine.start(Block);
        engine.resize(host.size(), 1.0);
        let first = draw(&mut engine, &mut host);

        let mut windows = SecondaryWindowRegistry::new();
        // As a program does it: a surface belongs to the instance that the device is of, and Vulkan refuses it on any other.
        windows.set_graphics(host.instance.clone(), host.gpu.clone());
        let queue = SecondaryWindowQueue::new();
        // On a display that is gone.
        let gone = SecondaryWindowBounds { x: -30_000, y: 9_000, width: 900, height: 600, maximized: false };
        for round in 0..ROUNDS {
            let mut request = SecondaryWindowRequest::new("A view", 900, 600).with_bounds(Some(gone)).with_renderer_3d();
            request.start_hidden = true;
            queue.open_tagged(1, request, || Block);
            let opened = windows.drain_queue_beside(events, &queue, Some(&mut host));
            let [Ok(id)] = opened[..] else { panic!("round {round}: {opened:?}") };
            assert_eq!(renderer(&mut host), None, "round {round}: the window has kept its renderer");
            let out = windows.get_mut(id).expect("the window");
            assert_eq!(draw(&mut out.engine, &mut out.presenter), first, "round {round}: another renderer");

            let displays: Vec<ScreenRect> = enumerate_monitors(&out.window).iter().map(|monitor| monitor.bounds_rect()).collect();
            let (at, size) = (out.window.outer_position().expect("a place"), out.window.inner_size());
            let is_on = |display: &ScreenRect| {
                (display.x..=display.x + display.width - size.width as i32).contains(&at.x)
                    && (display.y..=display.y + display.height - size.height as i32).contains(&at.y)
            };
            assert!(displays.iter().any(is_on), "{at:?} {size:?} is on none of {displays:?}");

            // A window beside the one that somebody types in never waits for its display.
            out.presenter.wait_for_display(false);
            out.presenter.present(out.engine.tick(1.0 / 60.0)).expect("a frame that doesn't wait");
            out.presenter.wait_for_display(true);

            windows.close(id);
            if round % 2 == 0 {
                windows.about_to_wait(events);
                host.take_renderer_3d(windows.renderer_back().expect("the renderer comes back"));
                assert_eq!(renderer(&mut host), Some(first), "round {round}");
                host.present(engine.tick(1.0 / 60.0)).expect("a frame");
            } else {
                // The next window opens before the first one has drawn again.
                windows.about_to_wait(events);
            }
        }
        host.take_renderer_3d(windows.renderer_back().expect("the renderer of the last round"));
        assert_eq!(renderer(&mut host), Some(first));

        // One of a device that is gone isn't taken.
        let old = host.give_renderer_3d().expect("a renderer");
        drop(host);
        let mut other = pollster::block_on(Presenter::new(window, true)).expect("another device");
        other.take_renderer_3d(old);
        assert_eq!(renderer(&mut other), None);
        self.done = true;
    }
}

impl ApplicationHandler for Show {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let attributes = Window::default_attributes().with_title("Horizon window test").with_visible(false).with_active(false);
        self.run(&WindowLoop::here(events), Arc::new(events.create_window(attributes).expect("a window")));
        events.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
#[ignore = "needs a GPU and a desktop"]
fn a_3d_view_moves_into_a_window_of_its_own_and_back() {
    assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    let mut show = Show::default();
    EventLoop::builder().with_any_thread(true).build().expect("an event loop").run_app(&mut show).expect("it runs");
    assert!(show.done);
}
