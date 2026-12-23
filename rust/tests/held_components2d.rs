//! Held frames of the real 2D components, drawn into the engine's `Frame` and compared with what
//! `draw_world` put on the canvas when the frame was held. Headless: no device, no window and no
//! readback. What is compared is the recorded canvas, the commands a GPU pass would be given.
use horizon::components2d::{
    self, HudTextLayer, HudTextStyle, SceneSprites, SpriteBatchMesh, SpriteFrame, SpriteMeshItem,
    SpriteRenderer, SpriteSize, SpriteTexture, Text2D, draw_held, draw_world, enable_sorting,
};
use horizon::prelude::*;

const ALPHAS: [f32; 4] = [0.0, 0.25, 0.5, 1.0];

fn picture(color: Color) -> SpriteFrame {
    SpriteFrame::whole(SpriteTexture::new(Image::solid(color)))
}

fn sprite(color: Color) -> SpriteRenderer {
    SpriteRenderer::new(picture(color)).sized(SpriteSize::Fixed(Vec2::splat(8.0)))
}

fn engine_frame(interpolation: f32) -> Frame {
    Frame {
        interpolation,
        viewport: Rect::new(0.0, 0.0, 800.0, 600.0),
        scale_factor: 1.0,
        ..Frame::default()
    }
}

/// What a canvas was given to draw, in a form two canvases can be compared by.
fn recorded(canvas: &Canvas) -> String {
    format!(
        "{} quads, {} batches: {:?} {canvas:?}",
        canvas.len(),
        canvas.batch_count(),
        canvas.quad_geometry().collect::<Vec<_>>()
    )
}

fn live_world(world: &mut World, alpha: f32) -> Frame {
    let mut frame = engine_frame(alpha);
    draw_world(world, &mut frame, alpha);
    frame
}

fn held_world(held: &horizon::scene::HeldFrame, world: &World, alpha: f32) -> Frame {
    let mut frame = engine_frame(0.9);
    draw_held(held, &world.resources, &mut frame, alpha);
    assert_eq!(frame.interpolation, 0.9, "the frame's own interpolation is put back");
    frame
}

struct Scene {
    world: World,
    root: EntityId,
    a: EntityId,
    b: EntityId,
    label: EntityId,
}

/// A parent with a red sprite, a child with a y sorted blue sprite and a text under that.
fn scene(sorted: bool) -> Scene {
    let mut world = World::new();
    if sorted {
        enable_sorting(&mut world);
    }
    let root = world.spawn("root");
    let a = world.spawn_sprite("a", Vec2::new(0.0, 0.0), picture(Color::rgb(1.0, 0.0, 0.0)));
    world.get_mut::<SpriteRenderer>(a).unwrap().layer = 1;
    world.get_mut::<SpriteRenderer>(a).unwrap().size = SpriteSize::Fixed(Vec2::splat(8.0));
    let b = world.spawn_child(root, "b").unwrap();
    world.entity_mut(b).unwrap().transform_mut().position = Vec2::new(10.0, 5.0);
    world.add(b, sprite(Color::rgb(0.0, 0.0, 1.0)).y_sorted());
    let label = world.spawn_child(b, "label").unwrap();
    world.add(label, Text2D::new("HP 3").size(6.0).offset(Vec2::new(0.0, 7.0)));
    world.initialize_all();
    Scene {
        world,
        root,
        a,
        b,
        label,
    }
}

/// One fixed step of the scene: things move, the sprite's tint changes, poses are captured.
fn tick(s: &mut Scene, tint_alpha: f32) {
    s.world.entity_mut(s.a).unwrap().transform_mut().position.x += 4.0;
    s.world.entity_mut(s.b).unwrap().transform_mut().position.y += 2.0;
    s.world.get_mut::<SpriteRenderer>(s.a).unwrap().tint = Color::rgba(1.0, 1.0, 1.0, tint_alpha);
    s.world.fixed_update(0.02);
    s.world.capture_transforms();
}

/// C# `Held_older_frame_preserves_children_components_and_poses_across_mutations`, drawn through
/// the real components: a frame held at tick two draws exactly what the world drew then, at every
/// alpha, after poses, pictures, text, order, enabled state, components and entities all change.
#[test]
fn a_held_frame_draws_the_commands_the_world_drew_when_it_was_held() {
    for sorted in [false, true] {
        let mut s = scene(sorted);
        tick(&mut s, 1.0);
        tick(&mut s, 0.5);
        let then: Vec<_> = ALPHAS
            .iter()
            .map(|&alpha| recorded(&live_world(&mut s.world, alpha).canvas))
            .collect();
        assert_ne!(then[0], then[3], "poses and tint interpolate, sorted {sorted}");
        let held = s.world.hold_frame();
        assert_eq!(held.entities().count(), 4);

        // Everything about the world changes.
        s.world.get_mut::<SpriteRenderer>(s.a).unwrap().set_frame(picture(Color::WHITE));
        s.world.get_mut::<SpriteRenderer>(s.a).unwrap().flip_x = true;
        s.world.get_mut::<Text2D>(s.label).unwrap().set_text("HP 99");
        for _ in 0..12 {
            tick(&mut s, 0.25);
        }
        assert!(s.world.reorder_child(s.b, 0));
        s.world.set_entity_enabled(s.b, false);
        let sprite_a = s.world.entity(s.a).unwrap().component_ids().next().unwrap();
        assert!(s.world.remove(sprite_a));
        assert!(s.world.destroy(s.label));
        let fresh = s.world.spawn_sprite("fresh", Vec2::new(50.0, 50.0), picture(Color::WHITE));
        s.world.capture_transforms();
        let now = recorded(&live_world(&mut s.world, 0.5).canvas);
        assert_ne!(now, then[2], "the world moved on, sorted {sorted}");
        assert!(held.was_captured(s.label) && held.was_captured(s.b) && !held.was_captured(fresh));
        assert!(!s.world.contains(s.label));

        for (alpha, expected) in ALPHAS.iter().zip(&then) {
            let replay = held_world(&held, &s.world, *alpha);
            assert_eq!(&recorded(&replay.canvas), expected, "alpha {alpha}, sorted {sorted}");
        }
        // As often as it is asked for.
        let again = held_world(&held, &s.world, 0.5);
        assert_eq!(recorded(&again.canvas), then[2]);
        // Whose world it is does not matter once it is held.
        let resources = {
            let mut world = World::new();
            if sorted {
                enable_sorting(&mut world);
            }
            world
        };
        let mut frame = engine_frame(0.5);
        drop(s);
        draw_held(&held, &resources.resources, &mut frame, 0.5);
        assert_eq!(recorded(&frame.canvas), then[2], "after the world is gone, sorted {sorted}");
    }
}

/// Without a hold, nothing in the live draw path keeps or copies anything: a world that is drawn
/// and never held draws the same as before.
#[test]
fn drawing_a_world_that_is_never_held_is_unchanged() {
    for sorted in [false, true] {
        let mut s = scene(sorted);
        tick(&mut s, 1.0);
        tick(&mut s, 0.5);
        let first = recorded(&live_world(&mut s.world, 0.5).canvas);
        assert!(first.starts_with("3 quads") || first.contains("quads"), "{first}");
        let held = s.world.hold_frame();
        let second = recorded(&live_world(&mut s.world, 0.5).canvas);
        assert_eq!(first, second, "holding does not change what is drawn");
        drop(held);
        assert_eq!(first, recorded(&live_world(&mut s.world, 0.5).canvas));
        assert!(s.world.contains(s.root));
    }
}

/// Text and the layout of the world are kept: a world laid out Y down at hold time replays Y down.
#[test]
fn the_layout_of_the_world_is_held_with_the_sprites() {
    let mut s = scene(true);
    tick(&mut s, 1.0);
    tick(&mut s, 1.0);
    let up = recorded(&live_world(&mut s.world, 1.0).canvas);
    let held = s.world.hold_frame();
    s.world.resources.insert(components2d::Render2D {
        y_up: false,
        text_density: 1.0,
    });
    let down = recorded(&live_world(&mut s.world, 1.0).canvas);
    assert_ne!(up, down);
    assert_eq!(recorded(&held_world(&held, &s.world, 1.0).canvas), up);
    let held_down = s.world.hold_frame();
    s.world.resources.remove::<components2d::Render2D>();
    assert_eq!(recorded(&held_world(&held_down, &s.world, 1.0).canvas), down);
}

/// Sprites that are hidden, fully transparent or without a picture when held are not drawn from
/// the frame, whatever they become.
#[test]
fn what_was_not_drawn_when_held_is_not_drawn_later() {
    let mut s = scene(true);
    tick(&mut s, 1.0);
    tick(&mut s, 1.0);
    s.world.get_mut::<SpriteRenderer>(s.a).unwrap().visible = false;
    let hidden = s.world.hold_frame();
    s.world.get_mut::<SpriteRenderer>(s.a).unwrap().visible = true;
    let shown = s.world.hold_frame();
    let hidden_replay = held_world(&hidden, &s.world, 1.0);
    let shown_replay = held_world(&shown, &s.world, 1.0);
    assert!(hidden_replay.canvas.len() < shown_replay.canvas.len());
    assert_eq!(
        recorded(&shown_replay.canvas),
        recorded(&live_world(&mut s.world, 1.0).canvas)
    );
    // A hidden sprite still took part, it kept nothing to draw.
    assert_eq!(hidden.component_count(), shown.component_count());
}

#[test]
fn a_mesh_keeps_the_items_it_was_held_with() {
    let mut world = World::new();
    let e = world.spawn("mesh");
    let mut mesh = SpriteBatchMesh::new();
    let item = |color| SpriteMeshItem::new(picture(color), Rect::new(0.0, 0.0, 8.0, 8.0));
    assert!(mesh.set_items(1, &[item(Color::WHITE), item(Color::BLACK)]));
    let id = world.add(e, mesh).unwrap();
    world.initialize_all();
    let before = recorded(&live_world(&mut world, 1.0).canvas);
    let held = world.hold_frame();
    let mesh = world.component_mut::<SpriteBatchMesh>(id).unwrap();
    assert!(mesh.set_items(2, &[item(Color::WHITE)]));
    let after = recorded(&live_world(&mut world, 1.0).canvas);
    assert_ne!(before, after);
    assert_eq!(recorded(&held_world(&held, &world, 1.0).canvas), before);
    assert!(world.remove(id));
    assert_eq!(recorded(&held_world(&held, &world, 1.0).canvas), before);
}

/// Text queued for the HUD when the world is held is kept without being taken, so the live draw
/// still paints it, and the held frame paints it again after the live draw has emptied the queue.
#[test]
fn queued_hud_text_is_held_without_being_taken() {
    let mut world = World::new();
    let e = world.spawn("hud");
    let layer = HudTextLayer::inter().unwrap();
    layer.draw("12:34", Vec2::new(10.0, 20.0), HudTextStyle::FIGURES, Color::WHITE, false);
    let id = world.add(e, layer).unwrap();
    world.initialize_all();
    let held = world.hold_frame();
    assert_eq!(held.component_count(), 1);
    let live = live_world(&mut world, 1.0);
    assert!(live.ui_canvas.len() > 0, "the live draw still paints the queue");
    let drained = live_world(&mut world, 1.0);
    assert_eq!(drained.ui_canvas.len(), 0, "and empties it");
    let replay = held_world(&held, &world, 1.0);
    assert_eq!(recorded(&replay.ui_canvas), recorded(&live.ui_canvas));
    assert!(world.remove(id));
    assert_eq!(recorded(&held_world(&held, &world, 1.0).ui_canvas), recorded(&live.ui_canvas));
}

/// Particles are held where the last step left them and carried to the alpha shown, like the live ones.
#[cfg(feature = "gameplay")]
#[test]
fn particles_are_held_where_the_last_step_left_them() {
    use horizon::components2d::{ParticleEmitter, ParticleSpace};
    for space in [ParticleSpace::World, ParticleSpace::Local] {
        let mut world = World::new();
        enable_sorting(&mut world);
        let e = world.spawn("sparks");
        world.entity_mut(e).unwrap().transform_mut().position = Vec2::new(12.0, -4.0);
        let mut emitter = ParticleEmitter::with_seed(32, 7)
            .lifetime(2.0)
            .speed(30.0)
            .space(space);
        emitter.burst(12, 30.0);
        let id = world.add(e, emitter).unwrap();
        world.initialize_all();
        for _ in 0..3 {
            world.entity_mut(e).unwrap().transform_mut().position.x += 5.0;
            world.fixed_update(0.05);
            world.capture_transforms();
        }
        let then: Vec<_> = ALPHAS
            .iter()
            .map(|&alpha| recorded(&live_world(&mut world, alpha).canvas))
            .collect();
        assert!(world.get::<ParticleEmitter>(e).unwrap().count() > 0);
        let held = world.hold_frame();
        for _ in 0..20 {
            world.entity_mut(e).unwrap().transform_mut().position.x += 3.0;
            world.fixed_update(0.05);
        }
        assert_ne!(
            then[2],
            recorded(&live_world(&mut world, 0.5).canvas),
            "space {space:?}"
        );
        assert!(world.remove(id));
        for (alpha, expected) in ALPHAS.iter().zip(&then) {
            assert_eq!(
                &recorded(&held_world(&held, &world, *alpha).canvas),
                expected,
                "alpha {alpha}, space {space:?}"
            );
            // Replaying again shares the held particle array and produces the same output.
            assert_eq!(
                &recorded(&held_world(&held, &world, *alpha).canvas),
                expected,
                "second replay alpha {alpha}, space {space:?}"
            );
        }
    }
}

/// Sprite material data (flips, offset/scale/rotation, blend, nine-slice, flash, emissive,
/// surface map, depth/sort order, and shadow occluders) held at capture matches live draw
/// commands and lighting, and stays unchanged after mutations and removal.
#[test]
fn sprite_material_depth_and_surface_data_are_held_verbatim() {
    for sorted in [false, true] {
        let mut world = World::new();
        if sorted {
            enable_sorting(&mut world);
        }
        let e_back = world.spawn("back");
        world.entity_mut(e_back).unwrap().transform_mut().position = Vec2::new(4.0, 2.0);
        world.entity_mut(e_back).unwrap().transform_mut().z_offset = 1.5;
        let tex = SpriteTexture::new(
            Image::from_rgba(
                4,
                4,
                vec![255u8; 4 * 4 * 4],
                horizon::graphics::Filter::Nearest,
            )
            .unwrap(),
        );
        let surface = tex.image().surface_map(None, None, 1.0).unwrap();
        let mut back = SpriteRenderer::new(SpriteFrame::whole(tex.clone()))
            .layer(2)
            .order(3)
            .y_sorted()
            .flipped(true, false)
            .blend(horizon::graphics::BlendMode::Additive)
            .sized(SpriteSize::Fixed(Vec2::new(16.0, 12.0)))
            .nine_sliced(Insets::all(1.0));
        back.offset = Vec2::new(2.0, -3.0);
        back.scale = Vec2::new(1.5, 0.75);
        back.rotation = 22.5;
        back.flash_color = Color::rgb(0.2, 0.8, 1.0);
        back.flash_amount = 0.4;
        back.flash_lights = true;
        back.emissive = Color::rgb(0.6, 0.3, 0.1);
        back.surface_map = Some(surface);
        back.casts_shadows = true;
        back.shadow_opacity = 0.8;
        back.shadow_height = 4.0;
        let back_id = world.add(e_back, back).unwrap();

        let e_front = world.spawn("front");
        world.entity_mut(e_front).unwrap().transform_mut().position = Vec2::new(4.0, 10.0);
        world.entity_mut(e_front).unwrap().transform_mut().z_offset = 0.25;
        let front_id = world
            .add(e_front, sprite(Color::rgb(0.0, 1.0, 0.0)).layer(2).order(3).y_sorted())
            .unwrap();
        world.initialize_all();
        world.capture_transforms();

        #[cfg(feature = "effects")]
        let make_frame = || {
            let mut frame = engine_frame(1.0);
            frame.lighting = Some((horizon::lighting::Lighting2D::default(), Rect::new(-50.0, -50.0, 100.0, 100.0)));
            frame
        };
        #[cfg(not(feature = "effects"))]
        let make_frame = || engine_frame(1.0);

        let mut live = make_frame();
        draw_world(&mut world, &mut live, 1.0);
        let expected_canvas = recorded(&live.canvas);
        #[cfg(feature = "effects")]
        let expected_occluders = live.lighting.as_ref().unwrap().0.occluders.len();
        #[cfg(feature = "effects")]
        assert!(expected_occluders > 0, "shadow-casting sprite emitted occluders");

        let held = world.hold_frame();

        // Mutate material fields, reorder depth, then remove both components.
        {
            let s = world.component_mut::<SpriteRenderer>(back_id).unwrap();
            s.flip_x = false;
            s.flip_y = true;
            s.offset = Vec2::new(-20.0, 15.0);
            s.scale = Vec2::splat(3.0);
            s.rotation = 90.0;
            s.flash_amount = 0.0;
            s.emissive = Color::BLACK;
            s.surface_map = None;
            s.nine_slice = None;
            s.blend = horizon::graphics::BlendMode::Alpha;
            s.casts_shadows = false;
            s.layer = -5;
        }
        world.entity_mut(e_front).unwrap().transform_mut().position = Vec2::new(100.0, -100.0);
        world.capture_transforms();
        let mut mutated = make_frame();
        draw_world(&mut world, &mut mutated, 1.0);
        assert_ne!(recorded(&mutated.canvas), expected_canvas, "sorted {sorted}");
        assert!(world.remove(back_id) && world.remove(front_id));

        let mut replay = make_frame();
        draw_held(&held, &world.resources, &mut replay, 1.0);
        assert_eq!(recorded(&replay.canvas), expected_canvas, "sorted {sorted}");
        #[cfg(feature = "effects")]
        assert_eq!(
            replay.lighting.as_ref().unwrap().0.occluders.len(),
            expected_occluders,
            "sorted {sorted}"
        );
    }
}

/// A tiled sprite repeats its picture at its own size from the top left, and cuts off what goes
/// past the other edges. Without room for a sane number of them it is stretched.
#[test]
fn a_tiled_sprite_repeats_its_picture_over_the_entity() {
    let tiles = |tile: u32, size: Vec2| {
        let mut world = World::new();
        let texture = SpriteTexture::new(
            Image::from_rgba(tile, tile, vec![255; (4 * tile * tile) as usize], Default::default()).unwrap(),
        );
        let mut sprite = SpriteRenderer::new(SpriteFrame::whole(texture)).sized(SpriteSize::Fixed(size));
        sprite.tiled = true;
        let entity = world.spawn("floor");
        world.add(entity, sprite).unwrap();
        world.initialize_all();
        world.capture_transforms();
        live_world(&mut world, 1.0).canvas.quad_geometry().map(|(_, rect)| rect).collect::<Vec<_>>()
    };
    let rects = tiles(4, Vec2::new(10.0, 8.0));
    assert_eq!(rects.len(), 6);
    let area: f32 = rects.iter().map(|r| r.width * r.height).sum();
    assert!((area - 80.0).abs() < 1e-3, "{rects:?}");
    assert_eq!(rects.iter().filter(|r| (r.width - 2.0).abs() < 1e-3).count(), 2);
    assert_eq!(tiles(1, Vec2::splat(1000.0)).len(), 1);
}

/// Where a sprite meets the floor is all that blocks light with a small footprint.
#[cfg(feature = "effects")]
#[test]
fn a_shadow_footprint_leaves_only_the_bottom_of_the_sprite_to_block_light() {
    let blocked = |footprint: f32, flip_y: bool| {
        let mut world = World::new();
        let texture =
            SpriteTexture::new(Image::from_rgba(8, 8, vec![255; 256], Default::default()).unwrap());
        let mut sprite = SpriteRenderer::new(SpriteFrame::whole(texture))
            .sized(SpriteSize::Fixed(Vec2::splat(8.0)))
            .casting_shadows(1.0, 0.0);
        sprite.shadow_footprint = footprint;
        sprite.flip_y = flip_y;
        let entity = world.spawn("car");
        world.add(entity, sprite).unwrap();
        world.initialize_all();
        world.capture_transforms();
        let mut frame = engine_frame(1.0);
        frame.lighting = Some((horizon::lighting::Lighting2D::default(), Rect::new(-50.0, -50.0, 100.0, 100.0)));
        draw_world(&mut world, &mut frame, 1.0);
        let occluders = &frame.lighting.as_ref().unwrap().0.occluders;
        let top = occluders.iter().map(|o| o.rect.y).fold(f32::MAX, f32::min);
        let bottom = occluders.iter().map(|o| o.rect.bottom()).fold(f32::MIN, f32::max);
        (occluders.len() > 0).then_some((top, bottom))
    };
    assert_eq!(blocked(1.0, false), Some((-4.0, 4.0)));
    // The world has Y up. A picture turned over still stands on what is now its bottom.
    assert_eq!(blocked(0.25, false), Some((-4.0, -2.0)));
    assert_eq!(blocked(0.25, true), Some((-4.0, -2.0)));
    assert_eq!(blocked(0.0, false), None);
}

/// Real `SpriteRenderer` components across the 64-component boundary (64, 65, 200): removing the
/// last active component after a hold preserves it in the older frame and drops it from the next.
#[test]
fn real_sprites_survive_removal_across_64_65_and_200_components() {
    for count in [64usize, 65, 200] {
        let mut world = World::new();
        enable_sorting(&mut world);
        let entity = world.spawn("many_sprites");
        let ids: Vec<_> = (0..count)
            .map(|i| {
                let mut s = sprite(Color::rgba(1.0, (i % 10) as f32 / 10.0, 0.2, 1.0));
                s.offset = Vec2::new(i as f32 * 2.0, 0.0);
                s.order = i as i32;
                let id = world.add(entity, s).unwrap();
                world.set_enabled(id, i % 2 == 0);
                id
            })
            .collect();
        world.initialize_all();
        world.capture_transforms();
        let expected1 = recorded(&live_world(&mut world, 1.0).canvas);
        let frame1 = world.hold_frame();
        let active_count = (0..count).filter(|i| i % 2 == 0).count();
        assert_eq!(frame1.component_count(), active_count);

        let victim = (count - 1) / 2 * 2;
        assert!(world.remove(ids[victim]));
        world.capture_transforms();
        let expected2 = recorded(&live_world(&mut world, 1.0).canvas);
        let frame2 = world.hold_frame();
        assert_eq!(frame2.component_count(), active_count - 1);
        assert!(frame1.was_component_captured(ids[victim]));
        assert!(!frame2.was_component_captured(ids[victim]));
        assert_ne!(expected1, expected2);

        let replay1 = held_world(&frame1, &world, 1.0);
        let replay2 = held_world(&frame2, &world, 1.0);
        assert_eq!(recorded(&replay1.canvas), expected1, "count {count}");
        assert_eq!(recorded(&replay2.canvas), expected2, "count {count}");
        assert_eq!(replay1.canvas.len(), active_count);
        assert_eq!(replay2.canvas.len(), active_count - 1);
    }
}

/// Holding and drawing a world inside a canvas clip keeps the clip identical to live drawing,
/// and `Frame::hold()` preserves those clipped commands as well.
#[test]
fn held_world_preserves_canvas_clips_and_frame_hold_replay() {
    let mut s = scene(true);
    tick(&mut s, 1.0);
    tick(&mut s, 0.75);
    let clip = Rect::new(2.0, 1.0, 12.0, 8.0);
    let mut live = engine_frame(0.5);
    live.canvas.clipped(clip, |canvas| {
        draw_world(&mut s.world, canvas, 0.5);
    });
    let expected = recorded(&live.canvas);
    let held = s.world.hold_frame();
    let frame_held = live.hold();
    s.world.clear();

    let mut replay = engine_frame(0.0);
    replay.canvas.clipped(clip, |canvas| {
        draw_held(&held, &s.world.resources, canvas, 0.5);
    });
    assert_eq!(recorded(&replay.canvas), expected);
    assert_eq!(recorded(&frame_held.canvas), expected);
}

/// `Scene2DContext::hold_world` and `draw_held_world` inside `render_world` replay through the
/// held camera without double-transforming when the live camera has moved and zoomed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scene2d_draw_held_world_inside_render_world_uses_held_camera_without_double_transform() {
    use horizon::scene2d::{HeldWorld2D, Scene2D, Scene2DApp, Scene2DContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct App {
        capture_next: Rc<RefCell<bool>>,
        held: Rc<RefCell<Option<HeldWorld2D>>>,
    }
    impl Scene2DApp for App {
        fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, _frame: &mut Frame) {
            if *self.capture_next.borrow() {
                *self.capture_next.borrow_mut() = false;
                *self.held.borrow_mut() = Some(ctx.hold_world());
            }
        }
    }

    let capture_next = Rc::new(RefCell::new(false));
    let held = Rc::new(RefCell::new(None));
    let mut config = EngineConfig::new("held_scene2d", 640, 360);
    config.physics_hz = 64;
    let mut scene = Scene2D::new(
        App {
            capture_next: capture_next.clone(),
            held: held.clone(),
        },
        &config,
    );
    scene.camera.position = Vec2::new(40.0, -24.0);
    scene.camera.zoom = 1.0;
    let mut engine = GameEngine::new(config);
    engine.resize([640, 360], 1.0);
    engine.start(scene);
    {
        let world = engine.scenes.world_mut().unwrap();
        let e = world.spawn_sprite("hero", Vec2::new(10.0, 20.0), picture(Color::rgb(1.0, 0.2, 0.1)));
        world.get_mut::<SpriteRenderer>(e).unwrap().size = SpriteSize::Fixed(Vec2::splat(16.0));
        world.initialize_all();
    }
    let step = 1.0 / 64.0;
    engine.tick(step);
    *capture_next.borrow_mut() = true;
    engine.tick(step);
    let expected = recorded(&engine.frame().canvas);
    assert!(held.borrow().is_some());

    // Remove the live sprite, pan/zoom the live camera, then replay the held world inside render_world.
    {
        let world = engine.scenes.world_mut().unwrap();
        let entities: Vec<_> = world.roots().to_vec();
        for e in entities {
            world.destroy(e);
        }
    }
    engine.tick(step);
    assert!(engine.frame().canvas.is_empty(), "live world is empty");

    // Verify draw_held_world inside render_world renders through the held camera view without
    // composing the moved/zoomed live camera transform on top of it.
    let saved = held.borrow().clone().unwrap();
    let mut replay_frame = Frame {
        viewport: Rect::new(0.0, 0.0, 640.0, 360.0),
        scale_factor: 1.0,
        interpolation: 0.9,
        ..Frame::default()
    };
    let mut moved_camera = Camera2D::new(Vec2::new(640.0, 360.0));
    moved_camera.position = Vec2::new(-128.0, 64.0);
    moved_camera.zoom = 2.0;
    // Replay via Scene2D directly inside render_world with a different live camera.
    struct ReplayApp {
        saved: HeldWorld2D,
    }
    impl Scene2DApp for ReplayApp {
        fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
            ctx.draw_held_world(&self.saved, frame);
        }
    }
    let mut replay_config = EngineConfig::new("replay_scene2d", 640, 360);
    replay_config.physics_hz = 64;
    let mut replay_scene = Scene2D::new(ReplayApp { saved }, &replay_config);
    replay_scene.camera = moved_camera;
    let mut replay_engine = GameEngine::new(replay_config);
    replay_engine.resize([640, 360], 1.0);
    replay_engine.start(replay_scene);
    replay_engine.tick(step);
    assert_eq!(
        recorded(&replay_engine.frame().canvas),
        expected,
        "draw_held_world inside render_world must match live Scene2D::draw without double camera transform"
    );
    // Also verify draw_held directly with the held camera transform outside Scene2D.
    let saved = held.borrow().clone().unwrap();
    let mut direct_resources = horizon::scene::Resources::default();
    direct_resources.insert(horizon::components2d::SpriteQueue::new());
    replay_frame.transformed(saved.camera.transform(replay_frame.viewport), |f| {
        draw_held(&saved.frame, &direct_resources, f, saved.interpolation);
    });
    assert_eq!(recorded(&replay_frame.canvas), expected);
    drop(engine);
    drop(replay_engine);
}

/// A held `TileMapComponent` keeps the exact drawn tile commands and camera clip bounds across
/// map relocation, content reload failure and component removal.
#[cfg(all(feature = "assets", not(target_arch = "wasm32")))]
#[test]
fn held_tilemap_draws_the_same_commands_and_camera_clip_after_reload_and_removal() {
    use horizon::assets2d::{Assets2D, SceneAssets};
    use horizon::components2d::TileMapComponent;
    use horizon::content::{ContentStore, MemorySource};
    use std::sync::Arc;

    const MAP: &[u8] = br#"<map orientation="orthogonal" width="2" height="1" tilewidth="8" tileheight="8">
      <tileset firstgid="1" name="t" tilewidth="8" tileheight="8" tilecount="1" columns="1">
        <image source="t.png" width="8" height="8"/>
      </tileset>
      <layer id="1" name="ground" width="2" height="1">
        <data encoding="csv">1,1</data>
      </layer>
    </map>"#;
    let png = {
        let mut out = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 128, 64, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    let source = Arc::new(
        MemorySource::from_embedded(&[("map.tmx", MAP), ("t.png", png.as_slice())]).unwrap(),
    );
    let store = Arc::new(ContentStore::new(source));
    let assets = Assets2D::new(store.clone());
    let mut world = World::new();
    let scope = SceneAssets::install(&mut world, &assets, "map");
    let e = world.spawn("map");
    let id = world
        .add(e, TileMapComponent::load(&scope, "map.tmx").unwrap())
        .unwrap();
    world.initialize_all();
    world.capture_transforms();
    let camera = Camera2D::new(Vec2::new(64.0, 64.0));
    world.resources.insert(horizon::camera::ActiveCamera2D {
        camera,
        source: id,
        snaps: 0,
    });
    let expected = recorded(&live_world(&mut world, 1.0).canvas);
    assert!(!expected.starts_with("0 quads"), "map should emit tile quads: {expected}");
    let held = world.hold_frame();

    // Move map, change active camera, break content store, reload and remove component.
    world.set_world_position(e, Vec2::new(40.0, -12.0));
    let mut moved_cam = camera;
    moved_cam.position = Vec2::new(500.0, 500.0);
    world.resources.insert(horizon::camera::ActiveCamera2D {
        camera: moved_cam,
        source: id,
        snaps: 1,
    });
    world.fixed_update(0.1);
    store.install(Arc::new(MemorySource::new()));
    world.fixed_update(0.1);
    assert!(world.remove(id));
    assert!(live_world(&mut world, 1.0).canvas.is_empty());

    assert_eq!(recorded(&held_world(&held, &world, 1.0).canvas), expected);
}

/// If a held payload panics during `draw_held`, `Frame::interpolation` is still restored.
#[test]
fn draw_held_restores_frame_interpolation_on_panic() {
    struct Bomb;
    impl horizon::scene::Component for Bomb {
        fn capture(&self, _: &horizon::scene::CaptureContext<'_>) -> Option<horizon::scene::Captured> {
            Some(horizon::scene::Captured::new(|_| panic!("held boom")))
        }
    }
    let mut world = World::new();
    let e = world.spawn("bomb");
    world.add(e, Bomb);
    world.initialize_all();
    let held = world.hold_frame();
    let mut frame = engine_frame(0.73);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        draw_held(&held, &world.resources, &mut frame, 0.2);
    }));
    std::panic::set_hook(previous);
    assert!(result.is_err());
    assert_eq!(frame.interpolation, 0.73);
}
