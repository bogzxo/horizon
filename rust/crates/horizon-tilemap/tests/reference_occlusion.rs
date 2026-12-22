//! `TileMap.ComputeImageRange` / `CanKeepImageBounds` (Pass2Rendering2DTests), the vertical smear of
//! the geometry occlusion (Pass12HidlTileMapPhysicsTests) and the picture it makes of the real
//! `town.tmx`.

use std::path::PathBuf;

use glam::Vec2;
use horizon_tilemap::occlusion::{smear, smear_vertical};
use horizon_tilemap::{ImageRange, TileMap};

fn range(first_x: i32, last_x: i32, first_y: i32, last_y: i32) -> ImageRange {
    ImageRange {
        first_x,
        last_x,
        first_y,
        last_y,
    }
}

#[test]
fn image_bounds_keep_cached_tiles_while_panning_inside_the_padded_range() {
    let corner = Vec2::ZERO;
    let size = Vec2::new(64.0, 64.0);

    // The initial view covers [0..2] x [0..1].
    let needed = TileMap::compute_image_range(
        Vec2::new(10.0, 10.0),
        Vec2::new(140.0, 80.0),
        corner,
        size,
        true,
        true,
    );
    assert_eq!(needed, range(0, 2, 0, 1));

    // The padded build covers [-1..3] x [-1..2].
    let cached = needed.padded(true, true);
    assert_eq!(cached, range(-1, 3, -1, 2));

    // A small pan or screen shake across a tile boundary stays inside what is cached.
    let panned = TileMap::compute_image_range(
        Vec2::new(70.0, -10.0),
        Vec2::new(200.0, 60.0),
        corner,
        size,
        true,
        true,
    );
    assert!(TileMap::can_keep_image_bounds(cached, panned));

    // Panning past the padded boundary invalidates.
    let far = TileMap::compute_image_range(
        Vec2::new(140.0, 10.0),
        Vec2::new(270.0, 80.0),
        corner,
        size,
        true,
        true,
    );
    assert!(!TileMap::can_keep_image_bounds(cached, far));

    // Zooming way in leaves the cached bounds vastly oversized, which invalidates them too.
    assert!(!TileMap::can_keep_image_bounds(
        range(-10, 10, -10, 10),
        range(0, 0, 0, 0)
    ));
}

#[test]
fn an_axis_that_does_not_repeat_is_copy_zero() {
    let r = TileMap::compute_image_range(
        Vec2::new(500.0, 500.0),
        Vec2::new(900.0, 900.0),
        Vec2::ZERO,
        Vec2::splat(64.0),
        false,
        true,
    );
    assert_eq!((r.first_x, r.last_x), (0, 0));
    assert_eq!((r.first_y, r.last_y), (7, 14));
    assert_eq!(r.padded(false, true), range(0, 0, 6, 15));
}

fn lcg(seed: u32) -> impl FnMut() -> f64 {
    let mut state = seed.wrapping_mul(2654435761).wrapping_add(12345);
    move || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(state >> 8) / f64::from(1u32 << 24)
    }
}

#[test]
fn smear_vertical_matches_the_column_smear_exactly() {
    for (width, height, radius) in [(1usize, 1usize, 1usize), (7, 5, 2), (17, 19, 3), (9, 6, 12)] {
        let mut next = lcg((width * 31 + height * 17 + radius) as u32);
        let mut expected: Vec<f32> = (0..width * height)
            .map(|_| if next() > 0.65 { 1.0 } else { 0.0 })
            .collect();
        let input = expected.clone();
        let mut output = vec![0.0f32; width * height];

        let mut scratch = vec![0.0f32; height];
        for x in 0..width {
            smear(&mut expected, x, width, height, radius, &mut scratch);
        }
        let mut col_sums = vec![0.0f32; width];
        smear_vertical(
            &input,
            &mut output,
            width,
            height,
            radius,
            2 * radius + 1,
            &mut col_sums,
        );

        assert_eq!(expected, output, "{width}x{height} radius {radius}");
    }
}

#[test]
fn the_town_casts_a_shadow_into_the_air_above_its_floor_and_none_far_from_it() {
    let map = TileMap::load(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Horizon.Testing/Assets/examples/checks/tilemap/town.tmx"),
    )
    .unwrap();
    let cells = map.shadow_cells_per_tile() as usize;
    assert_eq!(cells, 16);

    // Every tile is a solid square, so the shape of the tile is the tile.
    let picture = map
        .geometry_occlusion(24.0, 0.9, |_, _, _| true)
        .expect("a map with cells");
    assert_eq!(
        (picture.width as usize, picture.height as usize),
        (20 * cells, 12 * cells)
    );
    assert_eq!(
        picture.pixels.len(),
        picture.width as usize * picture.height as usize
    );

    let at = |x: usize, y: usize| picture.pixels[y * picture.width as usize + x];
    // Inside the ground (tile row 10, from the top) there is nothing to say.
    assert_eq!(at(5 * cells + 3, 10 * cells + 3), 255);
    // The cell right above the floor, over solid ground, is shadowed.
    assert!(at(2 * cells + 3, 9 * cells - 1) < 255);
    // Far from anything that casts a shadow is open air.
    assert_eq!(at(19 * cells, 0), 255);
}
