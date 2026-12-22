
use super::*;
use crate::scene::{Component, DrawContext};

struct Mark(f32);
impl Component for Mark {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        let x = ctx.transform.position.x + self.0;
        ctx.frame
            .downcast_mut::<Frame>()
            .unwrap()
            .canvas
            .fill_rect(Rect::new(x, 0., 1., 1.), Color::WHITE);
    }
}

fn xs(f: &Frame) -> Vec<f32> {
    f.canvas.quad_geometry().map(|(_, rect)| rect.x).collect()
}

#[test]
fn held_commands_outlive_owner_and_transform_history() {
    let mut world = World::new();
    let root = world.spawn("root");
    let a = world.spawn_child(root, "a").unwrap();
    let b = world.spawn_child(root, "b").unwrap();
    let mark = world.add(a, Mark(1.)).unwrap();
    world.add(b, Mark(2.)).unwrap();
    world.initialize_all();
    for x in [10., 20.] {
        world.entity_mut(root).unwrap().transform_mut().position.x = x;
        world.capture_transforms();
    }
    let mut frame = Frame {
        interpolation: 0.5,
        dt: 0.01,
        ..Default::default()
    };
    crate::components2d::draw_world(&mut world, &mut frame, 0.5);
    frame
        .ui_canvas
        .fill_rect(Rect::new(0., 0., 5., 5.), Color::WHITE);
    let held = frame.hold();
    assert_eq!(xs(&held), [16., 17.]);
    assert_eq!(held.dt, 0.);
    assert_eq!(frame.dt, 0.01);
    assert!(world.reorder_child(b, 0));
    frame.canvas.clear();
    crate::components2d::draw_world(&mut world, &mut frame, 0.5);
    assert_eq!(xs(&frame), [17., 16.]);
    assert_eq!(xs(&held), [16., 17.]);
    assert!(world.set_enabled(mark, false));
    assert!(world.set_entity_enabled(b, false));
    let c = world.spawn_child(root, "c").unwrap();
    world.add(c, Mark(3.)).unwrap();
    for _ in 0..12 {
        world.entity_mut(root).unwrap().transform_mut().position.x += 1.;
        world.capture_transforms();
    }
    frame.canvas.clear();
    frame.ui_canvas.clear();
    crate::components2d::draw_world(&mut world, &mut frame, 1.);
    assert_eq!(xs(&frame), [35.]);
    assert!(world.remove(mark));
    assert!(world.destroy(b));
    drop(world);
    assert_eq!(xs(&held), [16., 17.]);
    assert_eq!(held.ui_canvas.quad_geometry().count(), 1);
}

#[test]
fn removed_draw_stays_in_recording_across_mask_boundaries() {
    for n in [64, 65, 200] {
        let mut world = World::new();
        let entity = world.spawn("many");
        let ids: Vec<_> = (0..n)
            .map(|i| world.add(entity, Mark(i as f32)).unwrap())
            .collect();
        let removed_before = world.add(entity, Mark(-1.)).unwrap();
        world.initialize_all();
        assert!(world.remove(removed_before));
        let mut frame = Frame::default();
        crate::components2d::draw_world(&mut world, &mut frame, 1.);
        let held = frame.hold();
        assert!(world.remove(ids[n - 1]));
        frame.canvas.clear();
        crate::components2d::draw_world(&mut world, &mut frame, 1.);
        let expected: Vec<_> = (0..n).map(|i| i as f32).collect();
        assert_eq!(xs(&held), expected);
        assert_eq!(xs(&frame), expected[..n - 1]);
    }
}

#[test]
fn held_recording_survives_tick_reuse_without_redrawing() {
    struct Paint(u32);
    impl Scene for Paint {
        fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
            self.0 += 1;
            frame
                .canvas
                .fill_rect(Rect::new(self.0 as f32, 0., 1., 1.), Color::WHITE);
        }
    }
    let mut engine = GameEngine::new(Default::default());
    engine.start(Paint(0));
    let held = engine.tick(1. / 60.).hold();
    let first = xs(&held);
    assert_eq!(first.len(), 1);
    let mut replay = Canvas::new();
    for _ in 0..12 {
        engine.tick(1. / 60.);
        replay.clear();
        replay.append(&held.canvas);
        assert_eq!(replay.quad_geometry().next().unwrap().1.x, first[0]);
    }
    assert_eq!(xs(engine.frame()), [first[0] + 12.]);
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scene2d_holds_completed_draw_after_movement_removal_and_reuse() {
    use crate::scene2d::{Scene2D, Scene2DApp, Scene2DContext};
    use std::{cell::Cell, rc::Rc};

    struct Overlay;
    impl Scene2DApp for Overlay {
        fn render_ui(&mut self, _: &mut Scene2DContext<'_>, frame: &mut Frame) {
            frame
                .ui_canvas
                .fill_rect(Rect::new(8., 9., 3., 4.), Color::WHITE);
        }
    }

    struct Last(Rc<Cell<usize>>, f32);
    impl Component for Last {
        fn draw(&self, ctx: &mut DrawContext<'_>) {
            self.0.set(self.0.get() + 1);
            Mark(self.1).draw(ctx);
        }
    }

    for count in [64usize, 65, 200] {
        let mut config = EngineConfig::new("held", 640, 360);
        config.physics_hz = 64; // Exactly representable fixed step and half-step.
        let scene = Scene2D::new(Overlay, &config);
        let mut engine = GameEngine::new(config);
        engine.resize([640, 360], 1.);
        engine.start(scene);
        let world = engine.scenes.world_mut().unwrap();
        let parent = world.spawn("parent");
        let child = world.spawn_child(parent, "moving").unwrap();
        let sibling = world.spawn_child(parent, "sibling").unwrap();
        for i in 0..count - 1 {
            world.add(child, Mark(i as f32)).unwrap();
        }
        let calls = Rc::new(Cell::new(0));
        let last = world
            .add(child, Last(calls.clone(), (count - 1) as f32))
            .unwrap();
        world.add(sibling, Mark(-10.)).unwrap();
        world.entity_mut(child).unwrap().transform_mut().position.x = 10.;
        let step = 1. / 64.;
        engine.tick(step);
        engine
            .scenes
            .world_mut()
            .unwrap()
            .entity_mut(child)
            .unwrap()
            .transform_mut()
            .position
            .x = 20.;
        // Hold only after the engine has flushed the world, overlay and scene commands.
        let held = engine.tick(1.5 * step).hold();
        assert_eq!(held.interpolation, 0.5);
        let old: Vec<_> = (0..count)
            .map(|i| 335. + i as f32)
            .chain(std::iter::once(310.))
            .collect();
        assert_eq!(xs(&held), old);
        let old_calls = calls.get();
        assert_eq!(old_calls, 2);
        let world = engine.scenes.world_mut().unwrap();
        assert!(world.remove(last));
        assert!(world.set_entity_enabled(sibling, false));
        let replacement = world.spawn_child(parent, "new").unwrap();
        world.add(replacement, Mark(-30.)).unwrap();
        assert!(world.reorder_child(replacement, 0));
        world.entity_mut(child).unwrap().transform_mut().position.x = 40.;
        for _ in 0..12 {
            engine.tick(step);
        }
        let latest: Vec<_> = std::iter::once(290.)
            .chain((0..count - 1).map(|i| 360. + i as f32))
            .collect();
        assert_eq!(xs(engine.frame()), latest);
        assert!(engine.scenes.world_mut().unwrap().destroy(parent));
        engine.tick(step);
        assert!(xs(engine.frame()).is_empty());
        drop(engine);
        let mut replay = Frame::default();
        replay.canvas.append(&held.canvas);
        replay.ui_canvas.append(&held.ui_canvas);
        assert_eq!(xs(&replay), old);
        assert_eq!(
            replay
                .ui_canvas
                .quad_geometry()
                .map(|(_, r)| r)
                .collect::<Vec<_>>(),
            [Rect::new(8., 9., 3., 4.)]
        );
        assert_eq!(calls.get(), old_calls);
    }
}
#[test]
fn empty_and_nested_holds_preserve_clips_keys_and_hud() {
    let mut f = Frame::default();
    let blank = f.hold();
    f.canvas.clipped(Rect::new(0., 0., 6., 4.), |c| {
        c.with_quad_key(12, |c| {
            c.image(
                &crate::graphics::Image::solid(Color::WHITE),
                Rect::new(1., 1., 8., 8.),
                Color::WHITE,
            )
        })
    });
    f.ui_canvas
        .fill_rect(Rect::new(2., 0., 1., 1.), Color::WHITE);
    let saved = f.hold().hold();
    let snapshot = Canvas::render_snapshots([&f.canvas, &f.ui_canvas]);
    f.canvas.clear();
    f.ui_canvas.clear();
    assert!(blank.canvas.is_empty() && blank.ui_canvas.is_empty());
    assert_eq!(
        snapshot,
        Canvas::render_snapshots([&saved.canvas, &saved.ui_canvas])
    );
}
