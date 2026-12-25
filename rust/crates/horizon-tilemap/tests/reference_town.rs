//! The checks of `Horizon.Testing/Checks/TileMapChecks.cs` against the real `town.tmx`,
//! `tiles.tsx`, `objects/light.tx` and `endless.tmx` the C# scene loads, through the Rust API.

use std::path::PathBuf;

use glam::{Vec2, Vec4};
use horizon_tilemap::{
    TileFlip, TileMap, TileMapError, TileMapLayerKind, TileMapObject, TileMapShape,
};

const COLUMNS: i32 = 20;
const ROWS: i32 = 12;

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Horizon.Testing/Assets/examples/checks/tilemap")
}

fn town() -> TileMap {
    TileMap::load(directory().join("town.tmx")).expect("town.tmx loads")
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

fn at(a: Vec2, x: f32, y: f32) -> bool {
    a.distance(Vec2::new(x, y)) < 0.01
}

fn object<'a>(map: &'a TileMap, name: &str) -> &'a TileMapObject {
    map.find_object(name)
        .unwrap_or_else(|| panic!("object '{name}' is in the map"))
}

#[test]
fn the_map_is_as_big_as_it_says_laid_out_up_and_to_the_right_of_its_origin() {
    let map = town();
    assert_eq!(
        (map.width, map.height, map.left, map.top),
        (COLUMNS, ROWS, 0, 0)
    );
    assert_eq!(map.tile_size, Vec2::splat(16.0));
    assert_eq!(map.size(), Vec2::new(320.0, 192.0));
    assert_eq!(map.max(), map.origin + map.size());
    assert_eq!(map.properties.get_string("music", ""), "town");
    assert!(map.background_color.is_some_and(|c| c.z > 0.8));
}

#[test]
fn layers_come_in_their_order_the_ones_of_a_group_among_them() {
    let map = town();
    let names: Vec<&str> = map.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        names.join(" "),
        "clouds hills solid decor front things pillars"
    );
    let hills = map.find_layer("hills").unwrap();
    assert_eq!(hills.group, "backdrop");
    assert_eq!(hills.kind, TileMapLayerKind::Tiles);
    assert_eq!(
        map.find_layer("clouds").unwrap().kind,
        TileMapLayerKind::Image
    );
    assert_eq!(
        map.find_layer("things").unwrap().kind,
        TileMapLayerKind::Objects
    );
}

#[test]
fn what_a_group_says_is_worked_into_what_is_in_it() {
    let map = town();
    let hills = map.find_layer("hills").unwrap();
    assert!(near(hills.opacity, 0.25));
    assert_eq!(hills.world_offset, Vec2::new(8.0, 0.0));
    assert_eq!(hills.parallax, Vec2::new(0.5, 1.0));
    assert!(near(hills.tint.x, 128.0 / 255.0));
    assert_eq!(hills.tint.y, 1.0);
}

#[test]
fn the_properties_of_a_layer_the_map_goes_by_are_read_off_it() {
    let map = town();
    let solid = map.find_layer("solid").unwrap();
    assert!(solid.is_collidable && solid.casts_shadows && !solid.is_foreground);
    let front = map.find_layer("front").unwrap();
    assert!(front.is_foreground && !front.is_collidable);
    assert!(near(front.opacity, 0.6));
    let clouds = map.find_layer("clouds").unwrap();
    assert_eq!(clouds.emissive, 1.0);
    assert_eq!(clouds.scroll, Vec2::new(12.0, 0.0));
    assert_eq!(clouds.world_offset, Vec2::new(0.0, -16.0));
}

#[test]
fn a_tile_is_found_by_where_it_is_and_says_how_it_is_turned_over() {
    let map = town();
    let decor = map.find_layer("decor").unwrap();
    let expected = [
        TileFlip::NONE,
        TileFlip::HORIZONTAL,
        TileFlip::VERTICAL,
        TileFlip::HORIZONTAL | TileFlip::VERTICAL,
        TileFlip::DIAGONAL,
        TileFlip::DIAGONAL | TileFlip::HORIZONTAL,
        TileFlip::DIAGONAL | TileFlip::VERTICAL,
        TileFlip::DIAGONAL | TileFlip::HORIZONTAL | TileFlip::VERTICAL,
    ];
    for (i, flip) in expected.into_iter().enumerate() {
        let cell = decor
            .get_tile_resolved(&map, 1 + i as i32, 8)
            .unwrap_or_else(|| panic!("a tile at {}, 8", 1 + i));
        assert_eq!(cell.tile.id, 0);
        assert_eq!(cell.flip, flip, "tile {i}");
    }
    assert!(decor.get_tile_resolved(&map, 0, 8).is_none());
    assert!(decor.get_tile_resolved(&map, -1, 8).is_none());
    assert!(decor.get_tile_resolved(&map, 99, 99).is_none());
}

#[test]
fn the_world_and_the_map_agree_on_where_everything_is() {
    let map = town();
    let centre = map.tile_to_world(3, 8);
    assert!(at(
        centre,
        3.0 * 16.0 + 8.0,
        (ROWS - 1 - 8) as f32 * 16.0 + 8.0
    ));
    assert_eq!(map.world_to_tile(centre), (3, 8));
    assert!(at(map.tiled_to_world(Vec2::new(40.0, 100.0)), 40.0, 92.0));
    assert!(at(map.world_to_tiled(Vec2::new(40.0, 92.0)), 40.0, 100.0));
    assert!(map.contains(0, 0) && !map.contains(COLUMNS, 0));
    // Only the ground layer has a tile at that cell, and it is the stone (gid 2).
    let there = map.tiles_at(map.tile_to_world(3, 10));
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].gid, 2);
}

#[test]
fn moving_the_map_moves_everything_that_is_asked_of_it() {
    let mut map = town();
    let before = object(&map, "marker").position;
    let by = Vec2::new(100.0, -50.0);
    map.relocate(by);
    let moved = at(
        object(&map, "marker").position,
        before.x + 100.0,
        before.y - 50.0,
    ) && at(map.tile_to_world(0, ROWS - 1), 108.0, -42.0);
    map.relocate(-by);
    assert!(moved);
    assert!(at(object(&map, "marker").position, 8.0, 184.0));
}

#[test]
fn a_tile_brings_what_its_tile_set_says_about_it() {
    let map = town();
    let blinking = map
        .find_layer("decor")
        .unwrap()
        .get_tile_resolved(&map, 12, 8)
        .unwrap()
        .tile;
    assert_eq!(blinking.animation.len(), 2);
    assert_eq!(blinking.animation[0].tile_gid, blinking.gid);
    assert_eq!(
        map.resolve_tile(blinking.animation[1].tile_gid).unwrap().id,
        3
    );
    assert!(near(blinking.animation[0].duration_seconds, 0.2));
    assert!(near(blinking.animation[1].duration_seconds, 0.3));

    let sign = map.resolve_tile(6).unwrap();
    assert_eq!((sign.class.as_str(), sign.gid, sign.id), ("sign", 6, 5));
    assert!(sign.properties.get_bool("collidable", false));
    assert_eq!(sign.size, Vec2::splat(16.0));
    assert!((sign.source.x - 16.0).abs() < 0.05 && (sign.source.w - 32.0).abs() < 0.05);
    assert!(sign.image_path.ends_with("tiles.png"));

    let step = map.resolve_tile(5).unwrap();
    assert_eq!(step.collision.len(), 1);
    assert_eq!(step.collision[0].min, Vec2::ZERO);
    assert_eq!(step.collision[0].size, Vec2::new(16.0, 8.0));
    assert!(map.resolve_tile(0).is_none());
    assert!(map.resolve_tile(999).is_none());
}

#[test]
fn objects_come_in_the_worlds_own_units() {
    let map = town();
    let spawn = object(&map, "p1");
    assert_eq!(
        (spawn.shape, spawn.class.as_str(), spawn.id),
        (TileMapShape::Rectangle, "spawn", 2)
    );
    assert!(at(spawn.position, 40.0, 80.0));
    assert_eq!(spawn.size, Vec2::new(16.0, 32.0));
    assert!(at(spawn.min(), 32.0, 64.0));

    let zone = object(&map, "zone");
    assert_eq!(zone.shape, TileMapShape::Polygon);
    assert!(at(zone.position, 160.0, 128.0));
    assert_eq!(zone.points.len(), 3);
    assert!(at(zone.points[2], 176.0, 104.0));

    let marker = map.find_object_by_id(5).unwrap();
    assert_eq!(
        (marker.shape, marker.name.as_str()),
        (TileMapShape::Point, "marker")
    );
    assert!(at(marker.position, 8.0, 184.0));
    assert_eq!(marker.size, Vec2::ZERO);

    let note = object(&map, "note");
    assert_eq!(
        (note.shape, note.text.as_str()),
        (TileMapShape::Text, "a note")
    );
    assert_eq!(map.objects.len(), 7);
}

#[test]
fn an_object_made_from_a_template_has_what_the_template_says_and_its_own_on_top() {
    let map = town();
    let lamp = object(&map, "lamp");
    assert_eq!(
        (lamp.shape, lamp.class.as_str()),
        (TileMapShape::Point, "light")
    );
    assert!(at(lamp.position, 40.0, 92.0));
    assert_eq!(lamp.properties.get_float("light_radius", 0.0), 120.0);
    assert_eq!(
        lamp.properties.get_color("light_colour", Vec4::ZERO),
        Vec4::new(0.0, 0.0, 1.0, 1.0)
    );
}

#[test]
fn a_tile_put_down_as_an_object_is_turned_around_where_it_stands_and_has_its_tiles_properties() {
    let map = town();
    let sign = object(&map, "sign");
    assert_eq!(
        (sign.shape, sign.class.as_str()),
        (TileMapShape::Tile, "sign")
    );
    assert_eq!(sign.rotation_degrees_ccw, -90.0);
    assert_eq!(sign.tile.as_ref().map(|t| t.id), Some(5));
    assert!(at(sign.position, 216.0, 48.0));
    assert_eq!(sign.size, Vec2::splat(32.0));
    assert_eq!(sign.properties.get_string("label", ""), "from the tile");
    assert!(sign.properties.get_bool("collidable", false));
}

#[test]
fn properties_read_as_what_is_asked_for_whatever_they_were_typed_in_as() {
    let map = town();
    let p = &object(&map, "p1").properties;
    assert_eq!(p.get_int("player", 0), 1);
    assert_eq!(p.get_float("PLAYER", 0.0), 1.0);
    assert_eq!(p.get_string("player", ""), "1");
    assert_eq!(p.get_float("speed", 0.0), 2.5);
    assert_eq!(p.get_float("missing", 7.0), 7.0);
    assert!(!p.has("missing"));
    assert_eq!(p.try_get_float("speed"), Some(2.5));
    assert_eq!(p.try_get_float("nothing"), None);
}

#[test]
fn objects_are_handed_to_whoever_asked_for_their_kind_the_rest_to_whoever_takes_the_rest() {
    let map = town();
    let seen = std::cell::RefCell::new(Vec::<String>::new());
    map.dispatch_objects(|objects| {
        objects
            .of_class("SPAWN", |o| {
                seen.borrow_mut().push(format!("spawn:{}", o.name))
            })
            .with_property("light_radius", |o| {
                seen.borrow_mut().push(format!("light:{}", o.name))
            })
            .of_shape(TileMapShape::Polygon, |o| {
                seen.borrow_mut().push(format!("shape:{}", o.name))
            })
            .named("sign", |o| {
                seen.borrow_mut().push(format!("named:{}", o.name))
            })
            .in_layer("things", |_| seen.borrow_mut().push("layer".into()))
            .in_layer("pillars", |_| seen.borrow_mut().push("layer".into()))
            .otherwise(|o| seen.borrow_mut().push(format!("left:{}", o.name)))
            .dispatch();
    });
    let seen = seen.into_inner();
    let kinds: Vec<&str> = seen
        .iter()
        .map(String::as_str)
        .filter(|entry| *entry != "layer")
        .collect();
    assert_eq!(kinds.join(" "), "light:lamp spawn:p1 shape:zone named:sign");
    assert_eq!(seen.iter().filter(|e| *e == "layer").count(), 7);

    let left = std::cell::RefCell::new(Vec::<String>::new());
    map.dispatch_objects(|objects| {
        objects
            .of_class("spawn", |_| {})
            .otherwise(|o| left.borrow_mut().push(o.name.clone()))
            .dispatch();
    });
    assert_eq!(
        left.into_inner().join(" "),
        "lamp zone sign marker note pillar"
    );
}

#[test]
fn solid_tiles_next_to_each_other_are_one_box_and_a_tile_can_be_solid_in_part() {
    let map = town();
    let boxes = map.build_colliders(None);
    let has =
        |x: f32, y: f32, w: f32, h: f32| boxes.iter().any(|b| at(b.min, x, y) && at(b.size, w, h));
    // The two halves of the top row of the ground, the two rows under it as one, the lower half
    // of the step and the sign, which its tile set says is solid.
    assert_eq!(boxes.len(), 5);
    assert!(has(0.0, 32.0, 128.0, 16.0));
    assert!(has(160.0, 32.0, 160.0, 16.0));
    assert!(has(0.0, 0.0, 320.0, 32.0));
    assert!(has(240.0, 48.0, 16.0, 8.0));
    assert!(has(272.0, 48.0, 16.0, 16.0));
}

/// Without a question each kind of tile is looked at once, and with one each cell.
#[test]
fn the_walls_are_the_same_when_every_cell_is_looked_at() {
    let mut map = town();
    for moved in [false, true] {
        if moved {
            map.layers.iter_mut().for_each(|layer| layer.world_offset = Vec2::new(3.0, -5.0));
        }
        let quick = map.build_colliders_detailed(None);
        let each = map.build_colliders_detailed(Some(&|cell, layer| {
            let tile = &cell.tile;
            layer.is_collidable
                || tile.properties.get_bool("collidable", false)
                || !tile.collision.is_empty()
                || !tile.collision_shapes.is_empty()
        }));
        assert!(!quick.is_empty());
        assert_eq!(format!("{quick:?}"), format!("{each:?}"));
    }
}

#[test]
fn whoever_asks_decides_what_is_solid_instead() {
    let map = town();
    let boxes = map.build_colliders(Some(&|_cell, layer| layer.name == "front"));
    assert_eq!(boxes.len(), 1);
    assert!(at(boxes[0].min, 80.0, 64.0));
    assert!(at(boxes[0].size, 32.0, 32.0));
}

#[test]
fn the_tiles_that_block_light_are_the_ones_of_the_layers_that_say_so_and_the_objects_of_the_layers_that_block_it()
 {
    let map = town();
    // The solid tiles are all below 48, the pillar is an object 16 by 32 standing on cell (4, 2),
    // two cells of it.
    let casters = map.shadow_casters();
    assert_eq!(casters.len(), 60);
    assert_eq!(casters.iter().filter(|c| c.y >= 48.0).count(), 1);
    assert!(casters.contains(&Vec2::new(72.0, 40.0)));
    assert!(casters.contains(&Vec2::new(72.0, 56.0)));
}

#[test]
fn a_tile_that_is_put_down_is_there_to_be_found_and_one_that_is_taken_away_isnt() {
    let mut map = town();
    let decor = map.find_layer_mut("decor").unwrap();
    assert!(decor.set_tile(0, 0, 2, TileFlip::HORIZONTAL));
    assert_eq!(decor.get_tile_gid(0, 0), Some((2, TileFlip::HORIZONTAL)));
    assert!(decor.set_tile(0, 0, 0, TileFlip::NONE));
    assert_eq!(decor.get_tile_gid(0, 0).map(|(gid, _)| gid), Some(0));
    assert!(!decor.set_tile(-1, 0, 2, TileFlip::NONE));
    assert!(
        !map.find_layer_mut("things")
            .unwrap()
            .set_tile(0, 0, 2, TileFlip::NONE)
    );
    let decor = map.find_layer("decor").unwrap();
    assert_eq!(decor.get_tile_resolved(&map, 0, 0).map(|c| c.tile.id), None);
}

#[test]
fn a_map_without_edges_is_as_big_as_what_is_in_it_wherever_that_is() {
    let endless = TileMap::load(directory().join("endless.tmx")).unwrap();
    assert_eq!(
        (endless.left, endless.top, endless.width, endless.height),
        (-16, -16, 32, 32)
    );
    let ground = &endless.layers[0];
    let far = ground.get_tile_resolved(&endless, -3, -2).unwrap();
    assert_eq!(far.tile.id, 1);
    assert_eq!(far.flip, TileFlip::NONE);
    assert!(at(far.center, 216.0, 280.0));
    let flipped = ground.get_tile_resolved(&endless, 1, 1).unwrap();
    assert_eq!(flipped.flip, TileFlip::HORIZONTAL);
    assert_eq!(ground.tiles(&endless).len(), 2);
    assert!(ground.get_tile_resolved(&endless, 0, 0).is_none());
}

#[test]
fn a_map_that_cant_be_read_says_so_rather_than_half_loading() {
    assert!(matches!(
        TileMap::load(directory().join("nowhere.tmx")),
        Err(TileMapError::Io(_))
    ));
    assert!(matches!(
        TileMap::load(directory().join("slanted.tmx")),
        Err(TileMapError::Unsupported(_))
    ));
}

/// `tile_ref` is the same tile as `resolve_tile`, borrowed: what a draw loop looks at without
/// copying a thing, and what the owned one is made from.
#[test]
fn a_borrowed_tile_is_the_owned_tile_without_the_copies() {
    let map = town();
    for gid in [1, 3, 5, 6, 7, 40] {
        let owned = map.resolve_tile(gid);
        let borrowed = map.tile_ref(gid);
        assert_eq!(owned.is_some(), borrowed.is_some(), "gid {gid}");
        let (Some(owned), Some(borrowed)) = (owned, borrowed) else {
            continue;
        };
        assert_eq!(borrowed.gid, owned.gid);
        assert_eq!(borrowed.id, owned.id);
        assert_eq!(borrowed.tileset_name, owned.tileset_name);
        assert_eq!(borrowed.class, owned.class);
        assert_eq!(borrowed.image_path, owned.image_path);
        assert_eq!(borrowed.source, owned.source);
        assert_eq!(borrowed.size, owned.size);
        assert_eq!(borrowed.offset, owned.offset);
        assert_eq!(borrowed.collision.len(), owned.collision.len());
        assert_eq!(
            borrowed.collision_shapes.len(),
            owned.collision_shapes.len()
        );
        let frames: Vec<_> = borrowed.animation().map(|f| f.tile_gid).collect();
        let owned_frames: Vec<_> = owned.animation.iter().map(|f| f.tile_gid).collect();
        assert_eq!(frames, owned_frames);
        // And back again.
        let again = borrowed.to_owned();
        assert_eq!(again.image_path, owned.image_path);
        assert_eq!(again.animation.len(), owned.animation.len());
    }
    assert!(map.tile_ref(0).is_none());
    assert!(map.tile_ref(999).is_none());
    // Flip bits that came along are ignored, as in `resolve_tile`.
    assert_eq!(map.tile_ref(6 | 0x8000_0000).unwrap().gid, 6);
    let sign = map.tile_ref(6).unwrap();
    assert!(sign.properties().get_bool("collidable", false));
    assert!(!sign.is_animated());
}

#[test]
fn a_borrowed_animated_tile_shows_the_frame_the_time_says() {
    let map = town();
    let blinking = map
        .find_layer("decor")
        .unwrap()
        .get_cell_ref(&map, 12, 8)
        .unwrap();
    assert!(blinking.tile.is_animated());
    let frames: Vec<_> = blinking.tile.animation().collect();
    assert_eq!(frames.len(), 2);
    // 0.2 seconds on the first frame, 0.3 on the second, 0.5 round.
    assert_eq!(blinking.tile.animation_gid_at(0.0), frames[0].tile_gid);
    assert_eq!(blinking.tile.animation_gid_at(0.19), frames[0].tile_gid);
    assert_eq!(blinking.tile.animation_gid_at(0.25), frames[1].tile_gid);
    assert_eq!(blinking.tile.animation_gid_at(0.55), frames[0].tile_gid);
    assert_eq!(blinking.tile.animation_gid_at(-0.1), frames[1].tile_gid);
    // The map's own questions give the same answers whichever route they take.
    for t in [0.0, 0.19, 0.25, 0.55, 3.3] {
        assert_eq!(
            map.resolve_animation_gid(blinking.gid, t),
            blinking.tile.animation_gid_at(t)
        );
        assert_eq!(
            map.tile_ref_at_time(blinking.gid, t).unwrap().gid,
            map.resolve_tile_at_time(blinking.gid, t).unwrap().gid
        );
    }
    // A tile that is not animated is its own frame at any time.
    assert_eq!(map.resolve_animation_gid(6, 12.0), 6);
}

#[test]
fn a_borrowed_cell_is_the_resolved_cell() {
    let map = town();
    for layer in &map.layers {
        if layer.kind != TileMapLayerKind::Tiles {
            continue;
        }
        for y in map.top..map.top + map.height {
            for x in map.left..map.left + map.width {
                let owned = layer.get_tile_resolved(&map, x, y);
                let borrowed = layer.get_cell_ref(&map, x, y);
                assert_eq!(owned.is_some(), borrowed.is_some());
                if let (Some(o), Some(b)) = (owned, borrowed) {
                    assert_eq!((o.gid, o.flip, o.center), (b.gid, b.flip, b.center));
                    assert_eq!(o.tile.image_path, b.tile.image_path);
                }
            }
        }
    }
}

/// A tile an object holds is borrowed as it is, whatever gids its animation has.
#[test]
fn an_owned_tile_can_be_looked_at_as_a_borrowed_one() {
    let map = town();
    let tile = map.resolve_tile(6).unwrap();
    let view = tile.as_ref_tile();
    assert_eq!(view.image_path, tile.image_path);
    assert_eq!(view.source, tile.source);
    assert!(view.properties().get_bool("collidable", false));
    let blinking = map
        .find_layer("decor")
        .unwrap()
        .get_tile_resolved(&map, 12, 8)
        .unwrap()
        .tile;
    let view = blinking.as_ref_tile();
    assert_eq!(view.animation_gid_at(0.25), blinking.animation[1].tile_gid);
}
