//! Who holds a sprite's picture, and until when, once a frame has been held.
use super::*;
use crate::core::Color;
use crate::graphics::Image;

fn world_with_sprite() -> (World, SpriteTexture, crate::scene::ComponentId, EntityId) {
    let texture = SpriteTexture::new(Image::solid(Color::WHITE));
    let mut world = World::new();
    let entity = world.spawn("sprite");
    let id = world
        .add(
            entity,
            SpriteRenderer::new(SpriteFrame::whole(texture.clone())),
        )
        .unwrap();
    world.initialize_all();
    (world, texture, id, entity)
}

fn draws(held: &HeldFrame, world: &World) -> usize {
    let mut canvas = Canvas::new();
    draw_held(held, &world.resources, &mut canvas, 1.0);
    canvas.len()
}

/// A held sprite keeps its picture while any frame holds it and not a moment longer; neither
/// removing, replacing, destroying nor clearing releases or duplicates anything early, and
/// drawing a frame, queued or not, leaves nobody holding on to the picture.
#[test]
fn a_held_picture_is_released_with_its_last_frame() {
    for sorted in [false, true] {
        let (mut world, texture, id, entity) = world_with_sprite();
        if sorted {
            enable_sorting(&mut world);
        }
        assert_eq!(texture.holders(), 2, "the test and the component");
        let first = world.hold_frame();
        let second = world.hold_frame();
        assert_eq!(texture.holders(), 4, "one payload for each frame");
        assert_eq!((draws(&first, &world), draws(&second, &world)), (1, 1));
        assert_eq!(texture.holders(), 4, "drawing keeps nothing, sorted {sorted}");

        // Replaced: the component lets go of the old picture, the frames keep it.
        let other = SpriteTexture::new(Image::solid(Color::BLACK));
        world
            .get_mut::<SpriteRenderer>(entity)
            .unwrap()
            .set_frame(SpriteFrame::whole(other.clone()));
        assert_eq!(texture.holders(), 3);
        assert_eq!(other.holders(), 2);
        let third = world.hold_frame();
        assert_eq!(other.holders(), 3);

        assert!(world.remove(id));
        assert_eq!(other.holders(), 2, "only the third frame is left holding it");
        assert_eq!(texture.holders(), 3);
        assert_eq!(draws(&first, &world), 1);
        drop(first);
        assert_eq!(texture.holders(), 2);
        assert!(world.destroy(entity));
        world.clear();
        drop(world);
        assert_eq!(draws(&second, &World::new()), 1, "after the world is gone");
        drop(second);
        assert_eq!(texture.holders(), 1, "the last frame let go");
        assert_eq!(other.holders(), 2);
        drop(third);
        assert_eq!(other.holders(), 1);
    }
}

/// Holding a world that has no sprite to draw keeps no payload and draws nothing.
#[test]
fn a_frame_with_nothing_to_draw_keeps_nothing() {
    let mut world = World::new();
    let entity = world.spawn("empty");
    world.add(entity, SpriteRenderer::empty());
    let mut hidden = SpriteRenderer::new(SpriteFrame::whole(SpriteTexture::new(Image::solid(
        Color::WHITE,
    ))));
    hidden.visible = false;
    world.add(entity, hidden);
    let held = world.hold_frame();
    assert_eq!(held.component_count(), 2, "both took part");
    assert_eq!(draws(&held, &world), 0);
}
