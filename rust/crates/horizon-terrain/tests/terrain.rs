//! Heights, strokes, rays and files, against sums by hand.

use glam::{IVec2, Vec2, Vec3};
use horizon_terrain::{
    Area, Brush, Falloff, FileError, Heights, PIECE, Stroke, TILE, Tool, diagonal, read_tile, tile_name, tile_of_name, write_tile,
};

const SIDE: f32 = 256.0;

fn whole() -> Area {
    Area::of_size(Vec2::splat(SIDE), 0.5)
}

/// Hills that no two cells of are the same, across several tiles.
fn hills() -> Heights {
    let mut heights = Heights::new(0.5);
    let area = whole();
    let corners = (area.min.y..area.max.y).flat_map(|z| (area.min.x..area.max.x).map(move |x| (x as f32, z as f32)));
    let all: Vec<f32> = corners.map(|(x, z)| (x * 0.071).sin() * 9.0 + (z * 0.053 + x * 0.013).cos() * 14.0).collect();
    heights.write(area, &all);
    heights
}

fn stroke(heights: &mut Heights, brush: Brush, way: &[Vec2], seconds: f32, seed: i32) -> Option<horizon_terrain::Patch> {
    let mut stroke = Stroke::begin(heights, brush, whole(), way[0], seed);
    for place in way {
        stroke.go(heights, *place, seconds);
    }
    stroke.end(heights)
}

#[test]
fn thermal_erosion_depends_on_the_brush_path_and_not_its_speed_or_frame_rate() {
    let before = hills();
    let brush = Brush { tool: Tool::Thermal, radius: 8.0, strength: 0.8, talus: 12.0, ..Default::default() };
    let move_along = |frames, seconds| {
        let mut heights = before.clone();
        let path: Vec<_> = (0..=frames).map(|frame| Vec2::new(-24.0 + 48.0 * frame as f32 / frames as f32, 5.0)).collect();
        assert!(stroke(&mut heights, brush, &path, seconds, 7).is_some());
        heights
    };
    let fast = move_along(15, 1.0 / 30.0);
    let slow = move_along(288, 1.0 / 144.0);
    assert_eq!(fast.differs(&slow), Area::EMPTY);
}

#[test]
fn cancelling_whole_erosion_leaves_all_heights_alone() {
    use horizon_terrain::{Reach, Shape};

    let before = hills();
    for shape in [Shape::Erode(1.0, 7), Shape::Thermal { amount: 1.0, talus: 12.0 }] {
        let mut heights = before.clone();
        let mut last = 0.0;
        let patch = heights.shape_with_progress(shape, &[Vec3::ZERO], Reach { full: 120.0, fade: 0.0 }, whole(), &mut |at| {
            last = at;
            at < 0.4
        });
        assert!(last >= 0.4);
        assert!(patch.is_none());
        assert_eq!(before.differs(&heights), Area::EMPTY);
    }
}

#[test]
fn a_size_is_made_of_whole_pieces_around_the_middle() {
    assert_eq!(whole(), Area::new(IVec2::splat(-256), IVec2::splat(257)));
    // 200 m are 3.125 pieces on either side, so there are 4.
    assert_eq!(Area::of_size(Vec2::new(200.0, 64.0), 0.5), Area::new(IVec2::new(-256, -64), IVec2::new(257, 65)));
    assert_eq!(Area::of_size(Vec2::ZERO, 0.5).size(), IVec2::splat(2 * PIECE + 1));
}

#[test]
fn what_is_written_is_read_across_tiles_and_nothing_else_changes() {
    let mut heights = Heights::new(0.5);
    let area = Area::new(IVec2::new(-3, 250), IVec2::new(5, 260));
    let numbers: Vec<f32> = (0..area.count()).map(|n| n as f32 + 1.0).collect();
    heights.write(area, &numbers);
    let mut back = Vec::new();
    heights.read(area, &mut back);
    assert_eq!(back, numbers);
    assert_eq!(heights.at(IVec2::new(-3, 250)), 1.0);
    assert_eq!(heights.at(IVec2::new(4, 259)), 80.0);
    for around in [IVec2::new(-4, 250), IVec2::new(5, 255), IVec2::new(0, 249), IVec2::new(0, 260)] {
        assert_eq!(heights.at(around), 0.0);
    }
    assert_eq!(heights.tiles().map(|(at, _)| at).collect::<Vec<_>>().len(), 4);
    assert_eq!(heights.range(area), (1.0, 80.0));
    assert_eq!(heights.range(area.grown(1)), (0.0, 80.0));
}

#[test]
fn flat_ground_keeps_nothing() {
    let mut heights = Heights::new(0.5);
    heights.write(whole(), &vec![0.0; whole().count()]);
    assert_eq!(heights.tiles().count(), 0);
    assert_eq!(heights.height_at(Vec2::new(3.3, -90.0)), 0.0);
}

#[test]
fn the_height_at_a_place_is_that_of_the_triangle_drawn_there() {
    for corners in [[0.0, 1.0, 5.0, 0.1], [2.0, 2.5, 2.4, 9.0], [1.0, 1.0, 1.0, 1.0]] {
        let mut heights = Heights::new(2.0);
        heights.write(Area::new(IVec2::ZERO, IVec2::splat(2)), &corners);
        let [low, x, z, high] = corners;
        // The two triangles that the drawing makes of a cell, with the corners in metres.
        let (a, b, c, d) = (Vec3::new(0.0, low, 0.0), Vec3::new(2.0, x, 0.0), Vec3::new(0.0, z, 2.0), Vec3::new(2.0, high, 2.0));
        let triangles = if diagonal(low, high, x, z) { [[a, d, b], [a, c, d]] } else { [[a, c, b], [c, d, b]] };
        for triangle in triangles {
            let middle = (triangle[0] + triangle[1] + triangle[2]) / 3.0;
            let place = Vec2::new(middle.x, middle.z);
            assert!((heights.height_at(place) - middle.y).abs() < 1e-5, "{corners:?} {triangle:?}");
            let up = (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0]).normalize();
            assert!(heights.normal_at(place).distance(up) < 1e-5, "{corners:?} {up} {}", heights.normal_at(place));
        }
    }
}

#[test]
fn a_ray_finds_the_height_that_is_there() {
    let heights = hills();
    let mut hits = 0;
    for n in 0..4000 {
        let turn = n as f32 * 2.399;
        let from = Vec3::new(turn.cos() * (n % 97) as f32, 60.0, turn.sin() * (n % 89) as f32);
        let down = -0.05 - (n % 13) as f32 * 0.2;
        let along = Vec3::new((turn * 1.7).sin(), down, (turn * 1.7).cos());
        let Some(hit) = heights.ray(from, along, 1e4, whole()) else { continue };
        hits += 1;
        let ground = heights.height_at(Vec2::new(hit.place.x, hit.place.z));
        assert!((hit.place.y - ground).abs() < 1e-3, "{n}: {} is not {ground}", hit.place.y);
        // Nothing on the way was missed.
        for part in 1..400 {
            let at = from + along * hit.distance * (part as f32 / 400.0);
            assert!(at.y > heights.height_at(Vec2::new(at.x, at.z)) - 1e-3, "{n}: it went through the ground at {at}");
        }
    }
    assert!(hits > 3000, "{hits}");
}

#[test]
fn a_ray_straight_down_and_one_from_below_find_it_too() {
    let heights = hills();
    for place in [Vec2::new(3.2, -7.9), Vec2::ZERO, Vec2::new(-128.0, -128.0), Vec2::new(128.0, 128.0), Vec2::new(0.5, 64.0)] {
        let ground = heights.height_at(place);
        let down = heights.ray(Vec3::new(place.x, 100.0, place.y), Vec3::NEG_Y, 1e4, whole()).unwrap();
        assert!((down.place.y - ground).abs() < 1e-3, "{place}");
        assert!((down.distance - (100.0 - ground)).abs() < 1e-3);
        let up = heights.ray(Vec3::new(place.x, -100.0, place.y), Vec3::Y, 1e4, whole()).unwrap();
        assert!((up.place.y - ground).abs() < 1e-3, "{place}");
    }
    assert_eq!(heights.ray(Vec3::new(0.0, 100.0, 0.0), Vec3::Y, 1e4, whole()), None);
    assert_eq!(heights.ray(Vec3::new(0.0, 100.0, 0.0), Vec3::NEG_Y, 10.0, whole()), None);
    assert_eq!(heights.ray(Vec3::new(129.0, 100.0, 0.0), Vec3::NEG_Y, 1e4, whole()), None);
}

#[test]
fn a_ray_meets_flat_ground() {
    let heights = Heights::new(0.5);
    let hit = heights.ray(Vec3::new(1.0, 10.0, 1.0), Vec3::new(3.0, -1.0, 2.0), 1e4, whole()).unwrap();
    assert!((hit.distance - 10.0).abs() < 1e-3 && hit.place.distance(Vec3::new(31.0, 0.0, 21.0)) < 1e-2, "{hit:?}");
    assert_eq!(hit.normal, Vec3::Y);
}

#[test]
fn a_stroke_goes_by_time_and_not_by_steps() {
    let place = Vec2::new(10.0, -20.0);
    for tool in [Tool::Raise, Tool::Lower, Tool::Flatten, Tool::Noise, Tool::Terrace] {
        let brush = Brush { tool, level: Some(30.0), ..Brush::default() };
        let (mut slow, mut quick) = (hills(), hills());
        stroke(&mut slow, brush, &[place; 10], 0.1, 7);
        stroke(&mut quick, brush, &[place; 240], 1.0 / 240.0, 7);
        for x in -10..=10 {
            let corner = slow.corner(place) + IVec2::new(x, 3);
            assert!((slow.at(corner) - quick.at(corner)).abs() < 0.02, "{tool:?}: {} {}", slow.at(corner), quick.at(corner));
        }
    }
}

#[test]
fn raise_lifts_the_middle_by_its_width_in_a_second_and_nothing_beyond_its_edge() {
    let mut heights = Heights::new(0.5);
    let brush = Brush { strength: 1.0, ..Brush::default() };
    stroke(&mut heights, brush, &[Vec2::ZERO; 60], 1.0 / 60.0, 1);
    assert!((heights.at(IVec2::ZERO) - 5.0).abs() < 0.002, "{}", heights.at(IVec2::ZERO));
    assert_eq!(heights.at(IVec2::new(10, 0)), 0.0);
    assert_eq!(heights.at(IVec2::new(11, 0)), 0.0);
    assert!(heights.at(IVec2::new(9, 0)) > 0.0);
}

#[test]
fn a_quick_stroke_leaves_no_holes() {
    let mut heights = Heights::new(0.5);
    let (from, to) = (Vec2::new(-60.0, 0.0), Vec2::new(60.0, 0.0));
    stroke(&mut heights, Brush { strength: 1.0, ..Brush::default() }, &[from, to], 0.1, 1);
    let ridge: Vec<f32> = (-80..80).map(|x| heights.at(IVec2::new(x, 0))).collect();
    let (low, high) = ridge.iter().fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(*h), b.max(*h)));
    assert!(low > 0.0 && low > 0.9 * high, "{low} {high}");
}

#[test]
fn smooth_evens_out_and_leaves_a_slope_alone() {
    let area = whole();
    let mut bumpy = Heights::new(0.5);
    let corners = (area.min.y..area.max.y).flat_map(|z| (area.min.x..area.max.x).map(move |x| (x, z)));
    bumpy.write(area, &corners.clone().map(|(x, z)| if (x + z) % 2 == 0 { 1.0 } else { 0.0 }).collect::<Vec<_>>());
    let brush = Brush { tool: Tool::Smooth, strength: 1.0, ..Brush::default() };
    stroke(&mut bumpy, brush, &[Vec2::ZERO; 60], 1.0 / 60.0, 1);
    assert!((bumpy.at(IVec2::ZERO) - 0.5).abs() < 0.05 && (bumpy.at(IVec2::X) - 0.5).abs() < 0.05);

    let mut slope = Heights::new(0.5);
    slope.write(area, &corners.map(|(x, z)| x as f32 * 0.25 + z as f32 * 0.125).collect::<Vec<_>>());
    let before = slope.clone();
    stroke(&mut slope, brush, &[Vec2::ZERO; 60], 1.0 / 60.0, 1);
    for x in -10..10 {
        assert!((slope.at(IVec2::new(x, 2)) - before.at(IVec2::new(x, 2))).abs() < 0.002);
    }
}

#[test]
fn flatten_goes_to_where_the_stroke_began() {
    let mut heights = hills();
    let level = heights.height_at(Vec2::new(4.0, 4.0));
    let brush = Brush { tool: Tool::Flatten, strength: 1.0, falloff: Falloff::Hard, ..Brush::default() };
    stroke(&mut heights, brush, &[Vec2::new(4.0, 4.0); 120], 1.0 / 60.0, 1);
    assert!((heights.at(IVec2::new(8, 8)) - level).abs() < 0.002);
    assert!((heights.at(IVec2::new(12, 8)) - level).abs() < 0.002);
}

#[test]
fn rain_under_a_brush_goes_by_time_too_and_stays_under_it() {
    let brush = Brush { tool: Tool::Erode, strength: 1.0, radius: 12.0, ..Brush::default() };
    let rained = |frames: usize, seconds: f32| {
        let mut heights = hills();
        let patch = stroke(&mut heights, brush, &vec![Vec2::new(10.0, -20.0); frames], seconds, 3).expect("another land");
        // The patch has whole blocks, so each corner says for itself whether it is another one.
        let (area, before) = (patch.area(), hills());
        let corners = (area.min.y..area.max.y).flat_map(|z| (area.min.x..area.max.x).map(move |x| IVec2::new(x, z)));
        corners.fold(0.0, |sum, corner| {
            let by = (heights.at(corner) - before.at(corner)).abs();
            assert!(by == 0.0 || corner.as_vec2().distance(Vec2::new(20.0, -40.0)) <= 24.0, "{by} m at {corner}");
            sum + by
        })
    };
    let (slow, quick) = (rained(20, 0.1), rained(480, 1.0 / 240.0));
    eprintln!("Total absolute height change: {slow:.1} m at 10 FPS and {quick:.1} m at 240 FPS");
    assert!(slow > 1.0 && (slow / quick - 1.0).abs() < 0.35, "{slow} and {quick}");
    let (at_30, at_144) = (rained(60, 1.0 / 30.0), rained(288, 1.0 / 144.0));
    eprintln!("Total absolute height change: {at_30:.1} m at 30 FPS and {at_144:.1} m at 144 FPS");
    assert!(at_30 > 1.0 && (at_30 / at_144 - 1.0).abs() < 0.35, "{at_30} at 30 FPS and {at_144} at 144 FPS");
}

#[test]
fn a_mirrored_brush_does_the_same_on_the_other_side() {
    let mut heights = Heights::new(0.5);
    let brush = Brush { tool: Tool::Noise, mirror: [true, true], ..Brush::default() };
    stroke(&mut heights, brush, &[Vec2::new(20.0, 30.0); 30], 1.0 / 60.0, 5);
    let mut rough = false;
    for (x, z) in (31..50).flat_map(|x| (51..70).map(move |z| (x, z))) {
        let here = heights.at(IVec2::new(x, z));
        rough |= here != 0.0;
        for other in [IVec2::new(-x, z), IVec2::new(x, -z), IVec2::new(-x, -z)] {
            assert!((heights.at(other) - here).abs() < 0.0015, "{other} {} {here}", heights.at(other));
        }
    }
    assert!(rough);
}

#[test]
fn two_strokes_of_noise_are_two_different_ones() {
    let brush = Brush { tool: Tool::Noise, ..Brush::default() };
    let rough = |seed| {
        let mut heights = Heights::new(0.5);
        stroke(&mut heights, brush, &[Vec2::ZERO; 30], 1.0 / 60.0, seed);
        heights
    };
    assert_eq!(rough(3), rough(3));
    assert_ne!(rough(3), rough(4));
}

#[test]
fn nothing_beyond_the_terrain_is_changed() {
    let mut heights = Heights::new(0.5);
    let edge = Vec2::new(SIDE / 2.0, 0.0);
    stroke(&mut heights, Brush { tool: Tool::Raise, ..Brush::default() }, &[edge; 30], 1.0 / 60.0, 1);
    stroke(&mut heights, Brush { tool: Tool::Smooth, ..Brush::default() }, &[edge; 30], 1.0 / 60.0, 1);
    assert!(heights.at(IVec2::new(256, 0)) > 0.0);
    assert_eq!(heights.at(IVec2::new(257, 0)), 0.0);
}

/// Places of a stroke that is another one for every number, all over the terrain and over its edge.
fn way(n: i32) -> Vec<Vec2> {
    let turn = n as f32 * 2.399;
    let from = Vec2::new(turn.cos(), turn.sin()) * (n * 37 % 140) as f32;
    let along = Vec2::new((turn * 0.7).sin(), (turn * 0.7).cos());
    (0..12).map(|step| from + along * step as f32 * 1.5).collect()
}

fn brush(n: i32) -> Brush {
    let tool = [Tool::Raise, Tool::Smooth, Tool::Lower, Tool::Flatten, Tool::Noise, Tool::Terrace, Tool::Erode][n as usize % 7];
    let falloff = [Falloff::Soft, Falloff::Round, Falloff::Hard][n as usize % 3];
    Brush { tool, falloff, radius: 1.0 + (n % 7) as f32 * 3.0, strength: 0.9, level: None, step: 2.0, talus: 35.0, mirror: [n % 11 == 0, false] }
}

#[test]
fn a_hundred_strokes_and_a_hundred_undos_give_the_first_terrain_and_as_many_redos_the_last() {
    for first in [hills(), Heights::new(0.5)] {
        let mut heights = first.clone();
        let mut patches: Vec<_> =
            (0..100).filter_map(|n| stroke(&mut heights, brush(n), &way(n), 1.0 / 60.0, n)).collect();
        // Some begin beyond the edge, and there is nothing to smooth or to wash out on flat ground.
        assert!(patches.len() > 40, "{}", patches.len());
        let last = heights.clone();
        for patch in patches.iter_mut().rev() {
            heights.swap(patch);
        }
        assert_eq!(heights, first);
        assert_eq!(heights.tiles().count(), first.tiles().count());
        for patch in &mut patches {
            heights.swap(patch);
        }
        assert_eq!(heights, last);
    }
}

#[test]
fn an_undo_of_a_long_stroke_keeps_only_what_it_changed() {
    let mut heights = hills();
    let way: Vec<Vec2> = (0..100).map(|n| Vec2::splat(n as f32 * 2.0 - 100.0)).collect();
    let patch = stroke(&mut heights, Brush { radius: 3.0, ..Brush::default() }, &way, 1.0 / 60.0, 1).unwrap();
    // The square around it has 160,000 corners, 640 KB.
    assert!(patch.bytes() < 250_000, "{}", patch.bytes());
    // It is wide enough to reach into the other two where it goes over the middle.
    let mut tiles: Vec<_> = patch.tiles().map(|tile| (tile.x, tile.y)).collect();
    tiles.sort_unstable();
    assert_eq!(tiles, [(-1, -1), (-1, 0), (0, -1), (0, 0)]);
}

#[test]
fn two_terrains_differ_only_where_a_height_does() {
    let first = hills();
    assert_eq!(first.differs(&first.clone()), Area::EMPTY);
    let mut other = first.clone();
    let changed = Area::new(IVec2::new(-3, 7), IVec2::new(2, 9));
    other.write(changed, &[99.0; 10]);
    assert_eq!(first.differs(&other), changed);
    assert_eq!(other.differs(&first), changed);
    // Ground that is flat everywhere has no tiles.
    let (flat, mut bump) = (Heights::new(0.5), Heights::new(0.5));
    bump.write(Area::new(IVec2::splat(300), IVec2::splat(301)), &[1.0]);
    assert_eq!(flat.differs(&bump), Area::new(IVec2::splat(300), IVec2::splat(301)));
    bump.write(Area::new(IVec2::splat(300), IVec2::splat(301)), &[0.0]);
    assert_eq!(flat.differs(&bump), Area::EMPTY);
}

#[test]
fn escape_puts_everything_back() {
    let (first, mut heights) = (hills(), hills());
    let mut stroke = Stroke::begin(&heights, Brush::default(), whole(), Vec2::ZERO, 1);
    let changed = stroke.go(&mut heights, Vec2::new(9.0, 0.0), 0.05);
    assert!(!changed.is_empty());
    assert_ne!(heights, first);
    assert_eq!(stroke.cancel(&mut heights), changed);
    assert_eq!(heights, first);
}

#[test]
fn a_stroke_that_changes_nothing_is_no_step_to_undo() {
    let mut heights = Heights::new(0.5);
    assert!(stroke(&mut heights, Brush { tool: Tool::Smooth, ..Brush::default() }, &[Vec2::ZERO; 9], 0.01, 1).is_none());
    assert!(stroke(&mut heights, Brush { strength: 0.0, ..Brush::default() }, &[Vec2::ZERO; 9], 0.01, 1).is_none());
    assert_eq!(heights.tiles().count(), 0);
}

#[test]
fn a_change_at_the_edge_of_a_piece_reaches_its_neighbours() {
    let one = |x, z| Area::new(IVec2::new(x, z), IVec2::new(x + 1, z + 1)).pieces().collect::<Vec<_>>();
    assert_eq!(one(16, 16), [IVec2::ZERO]);
    assert_eq!(one(PIECE, 16), [IVec2::ZERO, IVec2::X]);
    // The light on the last corner of a piece goes by the one behind it.
    assert_eq!(one(PIECE + 1, 16), [IVec2::ZERO, IVec2::X]);
    assert_eq!(one(PIECE + 2, 16), [IVec2::X]);
    assert_eq!(one(0, 0).len(), 4);
}

#[test]
fn a_file_brings_back_every_bit_and_is_always_the_same() {
    let heights = hills();
    let (at, tile) = heights.tiles().next().unwrap();
    let file = write_tile(tile).unwrap();
    assert_eq!(read_tile(&file).unwrap()[..], tile[..]);
    assert_eq!(write_tile(tile).unwrap(), file);
    let mut other = heights.clone();
    other.put_tile(at, read_tile(&file).unwrap());
    assert_eq!(other, heights);
    other.put_tile(at, vec![0.0; (TILE * TILE) as usize]);
    assert_ne!(other, heights);
    assert_eq!(other.tiles().count(), heights.tiles().count() - 1);
}

#[test]
fn what_is_no_tile_says_why() {
    assert!(matches!(read_tile(b"no picture"), Err(FileError::Exr(_))));
    assert_eq!(write_tile(&[0.0; 4]), Err(FileError::Size(4, 1)));
}

#[test]
fn a_tile_has_one_name() {
    for tile in [IVec2::ZERO, IVec2::new(-3, 12)] {
        assert_eq!(tile_of_name(&tile_name(tile)), Some(tile));
    }
    assert_eq!(tile_name(IVec2::new(-1, 0)), "-1_0.exr");
    for name in ["1.exr", "01_0.exr", "+1_0.exr", "1_0.png", "a_b.exr", "1_0_0.exr"] {
        assert_eq!(tile_of_name(name), None, "{name}");
    }
}

#[test]
fn what_is_drawn_is_what_is_asked_and_neighbours_agree_on_their_edge() {
    let heights = hills();
    let piece = |x: i32| heights.part(Area::of_piece(IVec2::new(x, 3))).surface();
    let (left, right) = (piece(-1), piece(0));
    let side = PIECE as usize;
    assert_eq!((left.positions.len(), left.triangles.len()), ((side + 1) * (side + 1), 2 * side * side));
    for row in 0..=side {
        let (a, b) = (row * (side + 1) + side, row * (side + 1));
        assert_eq!(left.positions[a], right.positions[b]);
        assert_eq!(left.normals[a], right.normals[b]);
    }
    for triangle in &left.triangles {
        let [a, b, c] = triangle.map(|corner| left.positions[corner as usize]);
        assert!((b - a).cross(c - a).y > 0.0, "it looks down");
        let middle = (a + b + c) / 3.0;
        assert!((heights.height_at(Vec2::new(middle.x, middle.z)) - middle.y).abs() < 2e-3, "{middle}");
    }
}

#[test]
fn a_ray_over_a_large_terrain_looks_only_where_it_is_low_enough() {
    let mut heights = Heights::new(0.5);
    let area = Area::of_size(Vec2::splat(4096.0), 0.5);
    // One small hill in the last tile.
    let hill = Area::around(Vec2::new(3900.0, 3900.0), 20.0);
    heights.write(hill, &vec![30.0; hill.count()]);
    let start = std::time::Instant::now();
    for _ in 0..1000 {
        let hit = heights.ray(Vec3::new(-2000.0, 20.0, -2000.0), Vec3::new(1.0, 0.0, 1.0), 1e5, area).unwrap();
        assert!((hit.place.x - 1940.25).abs() < 0.5, "{}", hit.place);
    }
    // It was 16 ms for each of them when the ray asked every corner for its height. This leaves a slow machine a lot of room.
    let each = start.elapsed().as_secs_f32();
    assert!(each < 2.0, "{each} ms for a ray");
}
