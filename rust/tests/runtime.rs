use horizon::prelude::*;

#[test]
fn nested_frame_transforms_preserve_world_geometry_and_leave_ui_in_screen_space() {
    let mut frame = Frame::default();
    let rect = Rect::new(1., 2., 3., 4.);
    let draw = |canvas: &mut horizon::graphics::Canvas, expected| {
        canvas.clipped(rect, |canvas| {
            assert_eq!(canvas.clip(), Some(expected));
            canvas.fill_rect(rect, Color::WHITE);
        });
    };
    draw(&mut frame.canvas, rect);
    frame.transformed(Affine2::from_translation(vec2(10., 20.)), |outer| {
        let translated = Rect::new(11., 22., 3., 4.);
        draw(&mut outer.canvas, translated);
        outer.transformed(Affine2::from_scale(Vec2::splat(2.)), |inner| {
            draw(&mut inner.canvas, Rect::new(12., 24., 6., 8.));
            draw(&mut inner.ui_canvas, rect);
        });
        draw(&mut outer.canvas, translated);
    });
    draw(&mut frame.canvas, rect);
    assert_eq!(frame.canvas.len(), 5);
    assert_eq!(frame.ui_canvas.len(), 1);
}

#[derive(Default)]
struct Trace(Vec<String>);
#[derive(Default)]
struct Level {
    physics: usize,
    presses: usize,
}
impl Scene for Level {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        c.resources.get_or_default::<Trace>().0.push("init".into());
    }
    fn on_shown(&mut self, c: &mut SceneContext<'_>) {
        c.resources.get_or_default::<Trace>().0.push("show".into());
    }
    fn on_resumed(&mut self, c: &mut SceneContext<'_>) {
        c.resources
            .get_or_default::<Trace>()
            .0
            .push("resume".into());
    }
    fn on_suspended(&mut self, c: &mut SceneContext<'_>) {
        c.resources
            .get_or_default::<Trace>()
            .0
            .push("suspend".into());
    }
    fn on_left(&mut self, c: &mut SceneContext<'_>) {
        c.resources.get_or_default::<Trace>().0.push("left".into());
    }
    fn on_returned(&mut self, c: &mut SceneContext<'_>) {
        c.resources
            .get_or_default::<Trace>()
            .0
            .push("return".into());
    }
    fn persistent(&self) -> bool {
        true
    }
    fn update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        c.resources
            .get_or_default::<Trace>()
            .0
            .push(if c.suspended { "behind" } else { "active" }.into());
        if c.suspended {
            assert!(!c.input.pressed(Key::A));
            assert!(!c.input.focused);
        }
    }
    fn fixed_update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        self.physics += 1;
        if c.input.pressed(Key::A) {
            self.presses += 1
        }
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        f.fill_rect(c.viewport, Color::BLUE);
    }
}
struct Menu;
impl Scene for Menu {
    fn update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        if c.input.pressed(Key::Escape) {
            c.return_to_previous();
        }
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, f: &mut Frame) {
        f.fill_rect(Rect::new(0., 0., 24., 24.), Color::WHITE);
    }
}
fn log(engine: &GameEngine) -> &[String] {
    &engine.resources.get::<Trace>().unwrap().0
}
#[test]
fn overlays_select_drawing_and_logic_independently() {
    use SceneBelow::*;
    for (mode, count, updated) in [
        (Running, 2, true),
        (Updated, 1, true),
        (Drawn, 2, false),
        (Suspended, 1, false),
    ] {
        let mut engine = GameEngine::default();
        engine.start(Level::default());
        engine.tick(0.);
        engine.scenes.commands.push(Menu, mode);
        engine.push_input(InputEvent::key(Key::A, true));
        assert_eq!(engine.tick(0.02).len(), count);
        assert_eq!(log(&engine).contains(&"behind".to_owned()), updated);
        assert_eq!(engine.scenes.depth(), 1);
        engine.push_input(InputEvent::key(Key::Escape, true));
        engine.tick(0.01);
        engine.tick(0.01);
        assert!(!engine.scenes.can_pop());
        assert!(log(&engine).ends_with(&["resume".into(), "show".into(), "active".into()]));
        assert_eq!(engine.scenes.active::<Level>().unwrap().presses, 0);
    }
}
#[test]
fn pause_single_step_and_catchup() {
    let mut e = GameEngine::default();
    e.start(Level::default());
    e.push_input(InputEvent::key(Key::A, true));
    e.tick(1.);
    let s = e.scenes.active::<Level>().unwrap();
    assert_eq!(s.physics, 8);
    assert_eq!(s.presses, 1);
    assert!(e.input.down(Key::A) && !e.input.pressed(Key::A));
    e.scenes.paused = true;
    let t = e.scenes.time();
    e.tick(1.);
    assert_eq!(e.scenes.time(), t);
    e.scenes.step();
    e.tick(0.);
    assert_eq!(e.scenes.active::<Level>().unwrap().physics, 9);
    assert!(e.scenes.paused);
}
#[test]
fn persistent_scene_keeps_its_world_and_returns_after_cover() {
    let mut e = GameEngine::new(EngineConfig::new("test", 100, 100));
    e.resize([600, 350], 2.);
    e.start(Level::default());
    let player = e.scenes.world_mut().unwrap().spawn("player");
    e.scenes
        .commands
        .replace(Menu, Some(SceneTransition::fade(0.4)));
    // SceneManager renders the cover over the finished scene, independently
    // of its world canvas. The last outgoing frame must be fully covered.
    let phase = |frame: &Frame| {
        assert_eq!(frame.len(), 1);
        let Some(horizon::presentation::Transition2D::Manual {
            cover, arriving, ..
        }) = &frame.presentation.transition
        else {
            panic!("expected a manual transition over the scene")
        };
        (*cover, *arriving)
    };
    let (cover, arriving) = phase(e.tick(0.1));
    assert!(cover > 0. && cover < 1. && !arriving);
    assert!(e.scenes.active::<Level>().is_some());
    assert_eq!(phase(e.tick(0.1)), (1., false));
    assert!(e.scenes.active::<Level>().is_some());
    assert_eq!(phase(e.tick(0.)), (1., true));
    assert!(e.scenes.active::<Menu>().is_some());
    let (cover, arriving) = phase(e.tick(0.1));
    assert!(cover > 0. && cover < 1. && arriving);
    assert_eq!(e.tick(0.1).len(), 1);
    assert!(e.frame().presentation.transition.is_none());
    e.scenes.commands.restore::<Level>();
    e.tick(0.);
    assert_eq!(e.frame().viewport.size(), vec2(300., 175.));
    assert!(e.scenes.world().unwrap().contains(player));
    assert_eq!(log(&e).iter().filter(|s| *s == "init").count(), 1);
    assert!(log(&e).ends_with(&["return".into(), "show".into(), "active".into()]));
}

#[test]
fn veto_consumes_only_the_current_close_request() {
    #[derive(Default)]
    struct Confirm(bool);
    impl Scene for Confirm {
        fn close_requested(&mut self, ctx: &mut SceneContext<'_>) -> bool {
            if !self.0 {
                self.0 = true;
                ctx.commands.veto_close();
            }
            true
        }
    }
    let mut e = GameEngine::default();
    e.start(Confirm::default());
    e.scenes.commands.close();
    e.process_close_request();
    assert!(!e.exiting());
    e.process_close_request();
    assert!(!e.exiting());
    e.scenes.commands.close();
    e.process_close_request();
    assert!(e.exiting());
}

#[test]
fn window_commands_api_is_available() {
    let mut e = GameEngine::default();
    e.start(Level::default());
    e.tick(0.0);
    let c = &mut e.scenes.commands;
    c.request_redraw_after(std::time::Duration::from_millis(50));
    c.request_redraw_after(std::time::Duration::from_millis(10));
    c.request_redraw();
    c.set_title("hello");
    c.set_fullscreen(true);
    c.set_minimized(false);
    c.set_maximized(true);
    c.drag_window();
    c.set_cursor(horizon::CursorIcon::Pointer);
    c.grab_pointer(true);
    c.copy_text("copied");
    c.set_ime(true);
    c.set_ime_cursor_area(Rect::new(1., 2., 3., 4.), Rect::new(0., 0., 100., 20.));
    c.close();
    assert!(!e.exiting());
    e.process_close_request();
    assert!(e.exiting());
}

#[test]
fn hidpi_resize_keeps_logical_viewport() {
    let mut e = GameEngine::new(EngineConfig::new("test", 100, 100));
    e.resize([800, 600], 2.0);
    assert_eq!(e.viewport().size(), vec2(400.0, 300.0));
    assert_eq!(e.scale_factor(), 2.0);
    e.resize([0, 0], 0.0);
    assert_eq!(e.scale_factor(), 1.0);
}
