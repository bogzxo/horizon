use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use horizon_core::threading::WorkScheduler;
use horizon_input::{Modifiers, Scroll};

use super::*;
use crate::assets3d::CookService;
use crate::components3d::PrototypeBlock3D;
use crate::scene::{Spatial, Transform3D};
use crate::scene3d::FakeRenderer;

const AREA: Rect = Rect::new(100.0, 50.0, 800.0, 600.0);
const MIDDLE: Vec2 = Vec2::new(500.0, 350.0);

fn meshes() -> Meshes3D {
    Meshes3D::shared(Arc::new(Mutex::new(CookService::new(Path::new("."), WorkScheduler::new(2)))))
}

fn viewport(steering: Steering) -> SceneView {
    SceneView::new(&meshes()).with_steering(steering)
}

fn context() -> EventCtx {
    EventCtx::new(AREA, AREA, true, true, false, true, Font::default())
}

fn with(modifiers: Modifiers, event: InputEvent, mouse: Vec2) -> Event {
    Event { time: 0.0, event, modifiers, mouse }
}

/// What the camera makes of an event, with nothing to turn about.
fn offer(view: &mut SceneView, event: InputEvent, mouse: Vec2) -> CameraInput {
    view.event_in(&mut context(), &with(Modifiers::default(), event, mouse), AREA, |_| None)
}

fn button(button: MouseButton, down: bool) -> InputEvent {
    InputEvent::mouse(button, down, MIDDLE)
}

fn block_at(world: &mut World, at: Vec3) -> EntityId {
    let id = world.spawn("Block");
    world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
    world.add(id, PrototypeBlock3D::default());
    id
}

/// Draws until everything is there.
fn draw_whole(view: &mut SceneView, world: &World, frame: &mut Frame) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        (frame.wake_after, frame.loads) = (None, false);
        view.draw(world, AREA, &[], None, frame);
        if !view.extractor.is_loading() {
            return;
        }
        assert!(frame.loads, "a window that is covered would hold the scene up");
        assert_eq!(frame.wake_after, Some(LOADING), "nobody would look again whether it is ready");
        assert!(Instant::now() < until, "the block never comes");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_world_that_no_document_made_is_drawn_and_seen_whole() {
    let mut world = World::new();
    let holder = block_at(&mut world, Vec3::new(50.0, 0.0, 0.0));
    let mut view = viewport(Steering::NONE);
    let mut frame = Frame { scale_factor: 1.5, ..Frame::default() };
    draw_whole(&mut view, &world, &mut frame);
    assert_eq!((frame.wake_after, frame.loads), (Some(LOADING), true), "the renderer hasn't drawn it yet");
    let shown = frame.world3d.as_ref().unwrap();
    assert_eq!(shown.views.len(), 1);
    let drawn = &shown.views[0];
    assert_eq!((drawn.layer, drawn.extent), (view.layer(), [1200, 900]));
    let (low, high) = view.bounds(&world, holder).expect("the block");
    assert_eq!(view.bounds_of_all(&world), Some((low, high)));
    let seen = view.camera.on_screen((low + high) * 0.5, AREA.size()).expect("before the camera");
    assert!(seen.distance(AREA.size() * 0.5) < 1.0, "{seen}");
    assert_eq!(drawn.camera, view.camera.render_camera(), "the frame was drawn before the camera went there");

    // Nothing moves in it, so no frame is due once the renderer has drawn it and a loading screen has faded out.
    let (mut renderer, until) = (FakeRenderer::default(), Instant::now() + Duration::from_secs(20));
    loop {
        renderer.draw(frame.world3d.as_ref().unwrap());
        (frame.wake_after, frame.loads) = (None, false);
        view.draw(&world, AREA, &[], None, &mut frame);
        if !view.loading.is_ending() {
            break;
        }
        assert!(Instant::now() < until, "the loading screen never goes");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!((frame.wake_after, frame.loads), (None, false), "nothing moves in it");

    // Somebody else wants a frame sooner, and what is still doesn't put that off.
    frame.wake_after = Some(0.01);
    view.draw(&world, AREA, &[], None, &mut frame);
    assert_eq!(frame.wake_after, Some(0.01));
}

#[test]
fn a_control_shows_a_world_where_it_was_painted_last() {
    let world = World::new();
    let mut view = viewport(Steering::NONE);
    let mut frame = Frame { scale_factor: 2.0, ..Frame::default() };
    view.show(&world, None, &mut frame);
    assert!(frame.world3d.is_none(), "it isn't seen anywhere");
    view.area.set(AREA);
    view.show(&world, None, &mut frame);
    assert_eq!(frame.world3d.as_ref().unwrap().views[0].extent, [1600, 1200]);
}

#[test]
fn a_secondary_view_comes_and_goes_and_the_view_keeps_its_last_frame() {
    let mut world = World::new();
    let block = block_at(&mut world, Vec3::ZERO);
    let mut view = viewport(Steering::EDIT);
    let mut frame = Frame { scale_factor: 1.0, ..Frame::default() };
    draw_whole(&mut view, &world, &mut frame);
    view.extractor.mark([block]);
    let camera = ViewCamera::towards(Vec3::new(0.0, 1.0, 4.0), Vec3::ZERO).render_camera();
    let own = OwnLayer::new();
    let preview = |width| SecondaryView {
        layer: own.get(),
        area: Rect::new(700.0, 60.0, width, 100.0),
        camera,
        quality: Quality3D::Performance,
    };
    for (others, cut) in [(vec![], None), (vec![preview(160.0)], Some(true)), (vec![preview(200.0)], Some(false)), (vec![], None)] {
        view.draw(&world, AREA, &others, None, &mut frame);
        let views = &frame.world3d.as_ref().unwrap().views;
        assert_eq!(views.len(), 1 + others.len());
        assert!(!views[0].cut && views[0].layer == view.layer() && views[0].extent == [800, 600] && views[0].outline.is_some());
        assert_eq!(views.get(1).map(|other| other.cut), cut);
        if let Some(other) = views.get(1) {
            assert_eq!((other.layer, other.extent), (own.get(), [others[0].area.width as u32, 100]));
            assert!(other.camera == camera && other.outline.is_none());
            assert!(other.settings.render_scale < views[0].settings.render_scale, "it isn't cheaper than the view");
        }
    }
}

#[test]
fn two_views_show_two_worlds_one_after_the_other() {
    let places = [Vec3::X * -30.0, Vec3::X * 30.0];
    let mut worlds = [World::new(), World::new()];
    for (world, at) in worlds.iter_mut().zip(places) {
        block_at(world, at);
    }
    let meshes = meshes();
    let mut views = [(); 2].map(|()| SceneView::new(&meshes));
    assert_ne!(views[0].layer(), views[1].layer());
    let mut frame = Frame { scale_factor: 1.0, ..Frame::default() };
    for round in 0..2 {
        for ((view, world), at) in views.iter_mut().zip(&worlds).zip(places) {
            draw_whole(view, world, &mut frame);
            let seen = view.camera.on_screen(at, AREA.size()).expect("before the camera");
            assert!(seen.distance(AREA.size() * 0.5) < 200.0, "round {round}: {seen}");
            assert_eq!(frame.world3d.as_ref().unwrap().views[0].layer, view.layer());
        }
    }
}

#[test]
fn the_right_button_looks_and_flies_and_a_click_of_it_is_told() {
    let mut view = viewport(Steering::EDIT);
    let angles = view.camera.angles;
    let right = |down| button(MouseButton::Right, down);
    assert_eq!(offer(&mut view, right(true), MIDDLE), CameraInput::Taken);
    assert_eq!(offer(&mut view, right(false), MIDDLE), CameraInput::Clicked(MIDDLE));

    let far = MIDDLE + Vec2::new(40.0, 0.0);
    offer(&mut view, right(true), MIDDLE);
    assert_eq!(offer(&mut view, InputEvent::moved(far), far), CameraInput::Taken);
    assert_ne!(view.camera.angles, angles);
    // Back to where it went down is no click any more.
    offer(&mut view, InputEvent::moved(MIDDLE), MIDDLE);
    assert_eq!(offer(&mut view, right(false), MIDDLE), CameraInput::Taken);

    assert_eq!(offer(&mut view, InputEvent::key(Key::W, true), MIDDLE), CameraInput::Nothing, "a tool may have it");
    offer(&mut view, right(true), MIDDLE);
    assert_eq!(offer(&mut view, InputEvent::key(Key::W, true), MIDDLE), CameraInput::Taken);
    let from = view.camera.position;
    for _ in 0..10 {
        assert!(view.step(1.0 / 60.0));
    }
    assert!((view.camera.position - from).dot(view.camera.ahead()) > 0.1);
    assert_eq!(offer(&mut view, right(false), MIDDLE), CameraInput::Taken, "it flew, which is no click");
    assert_eq!(view.keys, FlyKeys::default());

    let beside = AREA.min() - Vec2::ONE;
    assert_eq!(offer(&mut view, InputEvent::mouse(MouseButton::Right, true, beside), beside), CameraInput::Nothing);
}

#[test]
fn the_left_button_belongs_to_the_program_while_it_edits() {
    let mut view = viewport(Steering::EDIT);
    let before = view.camera.clone();
    let left = |down| button(MouseButton::Left, down);
    let away = MIDDLE + Vec2::new(30.0, 10.0);
    assert_eq!(offer(&mut view, left(true), MIDDLE), CameraInput::Nothing);
    // A handle or a bone is dragged.
    view.hold();
    assert_eq!(offer(&mut view, InputEvent::moved(away), away), CameraInput::Nothing);
    assert_eq!(offer(&mut view, button(MouseButton::Right, true), MIDDLE), CameraInput::Nothing);
    assert_eq!(offer(&mut view, InputEvent::Scroll(Scroll::lines(Vec2::Y)), MIDDLE), CameraInput::Taken);
    let moved = view.step(0.1);
    assert_eq!((view.camera.render_camera(), moved), (before.render_camera(), false), "the wheel zoomed while something is held");
    assert!(view.camera.speed > before.speed);
    assert_eq!(offer(&mut view, left(false), MIDDLE), CameraInput::Nothing);
    assert!(view.is_held(), "only the program knows when it is through");
    view.let_go();

    // With the hand it moves the scene along.
    view.hand = true;
    assert_eq!(offer(&mut view, left(true), MIDDLE), CameraInput::Taken);
    offer(&mut view, InputEvent::moved(away), away);
    assert_eq!(offer(&mut view, left(false), away), CameraInput::Taken);
    assert!(view.camera.position != before.position && view.camera.angles == before.angles);
}

#[test]
fn the_left_button_turns_what_is_only_looked_at_and_a_click_asks_what_is_there() {
    let mut view = viewport(Steering::TURN);
    let before = view.camera.clone();
    let away = MIDDLE + Vec2::new(30.0, 0.0);
    assert_eq!(offer(&mut view, button(MouseButton::Left, true), MIDDLE), CameraInput::Taken);
    offer(&mut view, InputEvent::moved(away), away);
    offer(&mut view, button(MouseButton::Left, false), away);
    assert_ne!(view.camera.angles, before.angles);
    assert!(view.asked.is_none(), "it was turned and not clicked");

    offer(&mut view, button(MouseButton::Left, true), MIDDLE);
    offer(&mut view, button(MouseButton::Left, false), MIDDLE);
    assert!(view.asked.is_some() && view.take_click().is_none(), "the renderer hasn't answered yet");

    // Nobody flies through it, so the right button is free for a menu of the program.
    assert_eq!(offer(&mut view, button(MouseButton::Right, true), MIDDLE), CameraInput::Nothing);
}

#[test]
fn the_keyboard_alone_turns_and_zooms() {
    let mut view = viewport(Steering::TURN);
    for key in [Key::Left, Key::Right, Key::Up, Key::Down, Key::Equal, Key::Minus] {
        let before = view.camera.render_camera();
        assert_eq!(offer(&mut view, InputEvent::key(key, true), MIDDLE), CameraInput::Taken, "{key:?}");
        while view.step(1.0 / 60.0) {}
        assert_ne!(view.camera.render_camera(), before, "{key:?}");
    }
    let mut still = viewport(Steering::NONE);
    assert_eq!(offer(&mut still, InputEvent::key(Key::Left, true), MIDDLE), CameraInput::Nothing);
    assert!(view.focusable() && !still.focusable());
    // Where the arrows move what is selected, they are the program's.
    let mut edits = viewport(Steering::EDIT);
    assert_eq!(offer(&mut edits, InputEvent::key(Key::Left, true), MIDDLE), CameraInput::Nothing);
}

#[test]
fn alt_turns_about_the_place_that_the_program_names() {
    let about = Vec3::new(1.0, 0.5, -0.5);
    let alt = Modifiers { alt: true, ..Modifiers::default() };
    let mut ctx = context();
    let mut view = viewport(Steering::EDIT);
    let before = view.camera.on_screen(about, AREA.size()).unwrap();
    view.event_in(&mut ctx, &with(alt, button(MouseButton::Left, true), MIDDLE), AREA, |_| Some(about));
    let to = MIDDLE + Vec2::new(60.0, -20.0);
    let angles = view.camera.angles;
    view.event_in(&mut ctx, &with(alt, InputEvent::moved(to), to), AREA, |_| panic!("it is known already"));
    assert_ne!(view.camera.angles, angles);
    assert!(view.camera.on_screen(about, AREA.size()).unwrap().distance(before) < 0.1);
    view.let_go();

    // A place behind the camera would make it jump, so it turns about what is ahead.
    let camera = &view.camera;
    let behind = camera.position - camera.ahead() * 3.0;
    assert_eq!(view.pivot(Some(behind)), view.pivot(None));
    assert!(view.pivot(None).distance(camera.position + camera.ahead() * camera.distance) < 1e-4);
}

#[test]
fn the_keypad_looks_along_the_axes() {
    let mut view = viewport(Steering::EDIT);
    for (key, ahead) in [(Key::Keypad1, Vec3::NEG_Z), (Key::Keypad3, Vec3::NEG_X), (Key::Keypad7, Vec3::NEG_Y)] {
        assert_eq!(offer(&mut view, InputEvent::key(key, true), MIDDLE), CameraInput::Taken);
        assert!(view.camera.ahead().distance(ahead) < 0.03, "{key:?} {}", view.camera.ahead());
        assert_eq!(offer(&mut view, InputEvent::key(key, false), MIDDLE), CameraInput::Nothing);
    }
    offer(&mut view, InputEvent::key(Key::Keypad5, true), MIDDLE);
    assert!(view.camera.is_orthographic);
}

#[test]
fn the_camera_looks_from_either_end_of_an_axis() {
    let mut view = viewport(Steering::EDIT);
    let camera = &mut view.camera;
    let about = camera.position + camera.ahead() * camera.distance;
    for (axis, along) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
        for (is_ahead, end) in [(true, along), (false, -along)] {
            camera.look_from(axis, is_ahead);
            assert!(camera.ahead().distance(-end) < 0.03, "{end} {}", camera.ahead());
            assert!((camera.position + camera.ahead() * camera.distance).distance(about) < 1e-3);
        }
    }
}

#[test]
fn a_window_that_loses_the_keyboard_lets_the_camera_go() {
    let mut view = viewport(Steering::EDIT);
    offer(&mut view, button(MouseButton::Right, true), MIDDLE);
    offer(&mut view, InputEvent::key(Key::W, true), MIDDLE);
    assert_eq!(offer(&mut view, InputEvent::Focus(false), MIDDLE), CameraInput::Nothing, "others want to know it too");
    assert!(!view.is_held() && view.keys == FlyKeys::default());
}

#[test]
fn another_one_on_the_same_layer_goes_on_with_what_was_chosen() {
    let layer = OwnLayer::new();
    let [mut first, mut second] = [(); 2].map(|()| SceneView::on_layer(&meshes(), layer.clone()));
    assert_eq!(first.layer(), second.layer());
    (first.debug, first.frozen, first.wind.on) = (DebugView::Normals, true, false);
    (first.culls, first.counts) = ([false, true], true);
    first.quality = Quality3D::Quality;
    first.hold();
    second.camera.position = Vec3::splat(9.0);
    second.take_over(&mut first);
    assert!(second.debug == DebugView::Normals && second.frozen && !second.wind.on);
    assert!(second.culls == [false, true] && second.counts && second.quality == Quality3D::Quality);
    assert_eq!(second.camera.position, Vec3::splat(9.0), "where one stands belongs to what is seen");
    assert!(!first.is_held());
}

#[test]
fn the_wind_goes_on_from_where_it_was() {
    let mut wind = Wind::default();
    let start = Instant::now();
    let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
    assert_eq!(wind.time(at(0.0)), Some(0.0));
    assert!((wind.time(at(0.125)).unwrap() - 0.125).abs() < 1e-6);
    wind.in_front = false;
    assert_eq!(wind.time(at(1.0)), None);
    wind.in_front = true;
    assert!((wind.time(at(90.0)).unwrap() - 0.125).abs() < 1e-6);
    assert!((wind.time(at(90.125)).unwrap() - 0.25).abs() < 1e-6);
}
