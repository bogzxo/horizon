//! Regions that are taken out of a model.

use std::collections::HashSet;

use glam::{Affine3A, Quat, Vec3};
use horizon_mesh3d::{TriMesh, primitives};

use super::{Carved, Region, RegionShape, Removed, carve, carve_upright};
use super::tests::{hollow, is_closed};
use super::{INTERIOR, Masonry, PiecesError, serial};

type Bits = Vec<[u32; 3]>;

/// Each triangle with all that its corners have.
fn triangles(mesh: &TriMesh) -> Vec<(Bits, Bits, Vec<[u32; 2]>, String)> {
    let bits = |of: &[Vec3], corners: &[u32; 3]| corners.iter().map(|at| of[*at as usize].to_array().map(f32::to_bits)).collect();
    let one = |(corners, slot): (&[u32; 3], &u8)| {
        let uvs = corners.iter().map(|at| mesh.uvs[*at as usize].to_array().map(f32::to_bits)).collect();
        (bits(&mesh.positions, corners), bits(&mesh.normals, corners), uvs, mesh.slots[usize::from(*slot)].name.clone())
    };
    mesh.indices.iter().zip(&mesh.triangle_slots).map(one).collect()
}

fn volume(mesh: &TriMesh) -> f32 {
    super::volume(mesh.positions.iter().map(|p| p.as_dvec3()), &mesh.indices).0 as f32
}

/// A closed box whose sides are grids, and which stands somewhere off the grid of the calculation.
fn wall(size: Vec3, cells: [u32; 3], at: Vec3) -> TriMesh {
    let mut mesh = TriMesh { slots: primitives::cuboid(Vec3::ONE).slots, ..TriMesh::default() };
    for axis in 0..3 {
        let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
        for far in [false, true] {
            let first = mesh.positions.len() as u32;
            for j in 0..=cells[v] {
                for i in 0..=cells[u] {
                    let mut p = Vec3::ZERO;
                    p[axis] = if far { 0.5 } else { -0.5 };
                    p[u] = i as f32 / cells[u] as f32 - 0.5;
                    p[v] = j as f32 / cells[v] as f32 - 0.5;
                    mesh.positions.push(p * size + at);
                    mesh.normals.push(Vec3::AXES[axis] * if far { 1.0 } else { -1.0 });
                    mesh.uvs.push(glam::Vec2::new(p[u] * size[u], p[v] * size[v]));
                }
            }
            let row = cells[u] + 1;
            for j in 0..cells[v] {
                for i in 0..cells[u] {
                    let a = first + j * row + i;
                    for [a, b, c] in [[a, a + 1, a + row + 1], [a, a + row + 1, a + row]] {
                        mesh.indices.push(if far { [a, b, c] } else { [a, c, b] });
                        mesh.triangle_slots.push(0);
                    }
                }
            }
        }
    }
    mesh
}

/// One mesh of several.
fn together(meshes: &[TriMesh]) -> TriMesh {
    let mut all = TriMesh { slots: meshes[0].slots.clone(), ..TriMesh::default() };
    for mesh in meshes {
        let first = all.positions.len() as u32;
        all.positions.extend(&mesh.positions);
        all.normals.extend(&mesh.normals);
        all.uvs.extend(&mesh.uvs);
        all.indices.extend(mesh.indices.iter().map(|corners| corners.map(|at| at + first)));
        all.triangle_slots.extend(&mesh.triangle_slots);
    }
    all
}

fn ball(center: Vec3, size: f32) -> Region {
    Region { center, size: Vec3::splat(size), seed: 3, ..Region::default() }
}

fn carved(mesh: &TriMesh, regions: &[Region], repair: Option<f32>) -> Carved {
    let started = std::time::Instant::now();
    let carved = carve(mesh, regions, repair, Vec3::ONE, &serial).unwrap();
    println!("{} triangles, {} after it, {:.0} ms", mesh.indices.len(), carved.rest.indices.len(), started.elapsed().as_secs_f32() * 1e3);
    assert_eq!(carved.rest.validate(), Ok(()));
    carved
}

/// The triangles that no corner of a region comes near are there as they were, in their order.
fn check_untouched(mesh: &TriMesh, rest: &TriMesh, near: impl Fn(Vec3) -> bool) -> usize {
    let far = |triangles: Vec<(Bits, Bits, Vec<[u32; 2]>, String)>| -> Vec<_> {
        let place = |bits: &[u32; 3]| Vec3::from_array(bits.map(f32::from_bits));
        triangles.into_iter().filter(|(places, ..)| !places.iter().any(|p| near(place(p)))).collect()
    };
    let (before, after) = (far(triangles(mesh)), far(triangles(rest)));
    assert!(before == after, "{} triangles that nothing reaches, and {} after it", before.len(), after.len());
    before.len()
}

#[test]
fn a_corner_comes_off_and_the_rest_stays_to_the_last_bit() {
    let size = Vec3::new(4.0, 3.0, 0.3);
    let at = Vec3::new(12.3, 1.5, -7.7);
    let mesh = wall(size, [40, 30, 3], at);
    let corner = at + size * Vec3::new(0.5, 0.5, 0.0);
    let carved = carved(&mesh, &[ball(corner, 1.0)], None);
    assert!(is_closed(&carved.rest));
    let same = check_untouched(&mesh, &carved.rest, |p| p.distance(corner) < 0.85);
    assert!(same * 10 > mesh.indices.len() * 9, "{same} of {}", mesh.indices.len());
    let (before, after) = (volume(&mesh), volume(&carved.rest));
    assert!((before - after - carved.taken[0]).abs() < 1e-3, "{before} to {after}, {:?}", carved.taken);
    // A quarter of a disc as thick as the wall, give or take the bumps.
    let quarter = std::f32::consts::PI * 0.25 * 0.25 * 0.3;
    assert!((carved.taken[0] / quarter - 1.0).abs() < 0.4, "{} of {quarter}", carved.taken[0]);
    let slots: HashSet<_> = carved.rest.triangle_slots.iter().map(|slot| carved.rest.slots[usize::from(*slot)].name.as_str()).collect();
    assert!(slots.contains(INTERIOR) && slots.len() == 2, "{slots:?}");
}

#[test]
fn masonry_follows_the_courses_and_makes_rubble_of_different_sizes() {
    let mesh = wall(Vec3::new(4.0, 3.0, 0.19), [24, 24, 2], Vec3::new(0.0, 1.5, 0.0));
    let origin = Vec3::new(0.019, 0.02, -0.17);
    let unit = Vec3::new(0.2, 0.08, 0.2);
    let region = Region {
        center: Vec3::new(1.8, 2.85, 0.03), size: Vec3::splat(1.45),
        masonry: Some(Masonry { unit, origin }),
        removed: Removed::Rubble { pieces: 24 },
        slot: "broken brick".into(),
        ..Region::default()
    };
    let result = carved(&mesh, &[region], None);
    assert!(is_closed(&result.rest));
    assert!(check_untouched(&mesh, &result.rest, |p| p.x > 0.9 && p.y > 1.9) > mesh.indices.len() / 2);

    let mut beds = 0;
    let mut heads = 0;
    for (tri, slot) in result.rest.indices.iter().zip(&result.rest.triangle_slots) {
        if result.rest.slots[usize::from(*slot)].name != "broken brick" {
            continue;
        }
        let [a, b, c] = tri.map(|vertex| result.rest.positions[vertex as usize]);
        let normal = (b - a).cross(c - a).normalize_or_zero().abs();
        if normal.y > 0.99 {
            let course = (a.y - origin.y) / unit.y;
            assert!((course - course.round()).abs() < 0.002);
            beds += 1;
        } else if normal.x > 0.99 {
            let y = ((a.y + b.y + c.y) / 3.0 - origin.y) / unit.y;
            let phase = (y.floor() as i32).rem_euclid(2) as f32 * 0.5;
            let joint = (a.x - origin.x) / unit.x - phase;
            assert!((joint - joint.round()).abs() < 0.002);
            heads += 1;
        }
    }
    assert!(beds > 0 && heads > 0);

    let rubble_volume: f32 = result.rubble.iter().map(|piece| piece.volume).sum();
    assert!((rubble_volume - result.taken[0]).abs() < result.taken[0] * 0.015);
    assert!(result.rubble.iter().all(|piece| piece.length < 0.61 && is_closed(&piece.mesh)));
    assert!(result.rubble.iter().any(|piece| piece.length < 0.25));
    assert!(result.rubble.iter().any(|piece| piece.length > 0.32));
    assert!(result.rubble.iter().any(|piece| piece.mesh.triangle_slots.iter().any(|slot| piece.mesh.slots[usize::from(*slot)].name == "broken brick")));
    assert!(result.masonry_skipped.is_empty());
}

#[test]
fn masonry_accepts_exact_limits_and_reports_all_four_fallback_reasons() {
    use super::{MASONRY_MAX, MASONRY_MIN, MasonrySkipped};

    let mesh = wall(Vec3::new(3.0, 2.0, 0.2), [12, 8, 2], Vec3::new(0.0, 1.0, 0.0));
    // Exact lower and upper unit limits both succeed without falling back.
    for unit in [Vec3::splat(MASONRY_MIN), Vec3::splat(MASONRY_MAX)] {
        let region = Region {
            center: Vec3::new(1.3, 1.8, 0.0),
            size: Vec3::splat(0.45),
            masonry: Some(Masonry { unit, origin: Vec3::ZERO }),
            removed: Removed::Vanish,
            ..Region::default()
        };
        let done = carve(&mesh, &[region], None, Vec3::ONE, &serial).unwrap();
        assert!(done.masonry_skipped.is_empty(), "exact limit {unit} should not skip: {:?}", done.masonry_skipped);
    }

    // 1. Stroke cannot use masonry.
    let stroke = Region {
        shape: RegionShape::Stroke,
        points: vec![Vec3::new(-0.5, 1.0, 0.0), Vec3::new(0.5, 1.0, 0.0)],
        size: Vec3::splat(0.3),
        masonry: Some(Masonry { unit: Vec3::new(0.2, 0.08, 0.2), origin: Vec3::ZERO }),
        ..Region::default()
    };
    let done = carve(&mesh, &[stroke], None, Vec3::ONE, &serial).unwrap();
    assert_eq!(done.masonry_skipped, vec![(0, MasonrySkipped::Stroke)]);

    // 2. Tilted region falls back with Tilted.
    let tilted = Region {
        center: Vec3::new(1.2, 1.5, 0.0),
        size: Vec3::splat(0.8),
        rotation: Quat::from_rotation_x(0.3),
        masonry: Some(Masonry { unit: Vec3::new(0.2, 0.08, 0.2), origin: Vec3::ZERO }),
        ..Region::default()
    };
    let done = carve(&mesh, &[tilted], None, Vec3::ONE, &serial).unwrap();
    assert_eq!(done.masonry_skipped, vec![(0, MasonrySkipped::Tilted)]);

    // 3. Out-of-range brick size falls back with UnitRange.
    let bad_unit = Region {
        center: Vec3::new(1.2, 1.5, 0.0),
        size: Vec3::splat(0.8),
        masonry: Some(Masonry { unit: Vec3::new(0.7, 0.08, 0.2), origin: Vec3::ZERO }),
        ..Region::default()
    };
    let done = carve(&mesh, &[bad_unit], None, Vec3::ONE, &serial).unwrap();
    assert_eq!(done.masonry_skipped, vec![(0, MasonrySkipped::UnitRange)]);

    // 4. Region exceeding 64 courses falls back with GridTooLarge.
    let too_tall = Region {
        center: Vec3::new(0.0, 1.0, 0.0),
        size: Vec3::new(0.6, 4.0, 0.6),
        masonry: Some(Masonry { unit: Vec3::splat(0.03), origin: Vec3::ZERO }),
        ..Region::default()
    };
    let done = carve(&mesh, &[too_tall], None, Vec3::ONE, &serial).unwrap();
    assert_eq!(done.masonry_skipped, vec![(0, MasonrySkipped::GridTooLarge)]);
}

#[test]
fn masonry_too_many_bricks_reports_brick_and_region_sizes() {
    // 0.04 m bricks inside a 1.1 m box intersecting a 1.2 m cube corner produces > 4,096 brick boxes.
    let cube = wall(Vec3::splat(1.2), [4, 4, 4], Vec3::ZERO);
    let region = Region {
        shape: RegionShape::Box,
        center: Vec3::splat(0.1),
        size: Vec3::splat(1.1),
        masonry: Some(Masonry { unit: Vec3::splat(0.04), origin: Vec3::ZERO }),
        removed: Removed::Rubble { pieces: 24 },
        ..Region::default()
    };
    let err = carve(&cube, &[region], None, Vec3::ONE, &serial).unwrap_err();
    assert!(matches!(err, PiecesError::TooManyBricks { .. }), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("0.040") && text.contains("4,096"), "{text}");
}

#[test]
fn masonry_supports_box_rotated_region_and_scaled_model() {
    let mesh = wall(Vec3::new(2.0, 1.5, 0.2), [10, 8, 2], Vec3::new(0.0, 0.75, 0.0));
    let scale = Vec3::new(2.0, 2.0, 1.0);
    let region = Region {
        shape: RegionShape::Box,
        center: Vec3::new(0.8, 1.2, 0.0),
        size: Vec3::new(1.0, 0.8, 0.6),
        rotation: Quat::from_rotation_y(30f32.to_radians()),
        masonry: Some(Masonry { unit: Vec3::new(0.24, 0.08, 0.24), origin: Vec3::ZERO }),
        removed: Removed::Rubble { pieces: 12 },
        ..Region::default()
    };
    let done = carve(&mesh, &[region], None, scale, &serial).unwrap();
    assert!(done.masonry_skipped.is_empty());
    assert!(is_closed(&done.rest));
    assert!(done.taken[0] > 0.02 && !done.rubble.is_empty());
}

#[test]
fn a_room_stays_empty_where_its_wall_breaks() {
    let mesh = hollow();
    let carved = carved(&mesh, &[ball(Vec3::new(0.0, 0.0, 0.48), 0.3)], None);
    assert!(is_closed(&carved.rest));
    // A hole through a wall of 5 cm.
    let hole = std::f32::consts::PI * 0.15 * 0.15 * 0.05;
    assert!((carved.taken[0] / hole - 1.0).abs() < 0.5, "{} of {hole}", carved.taken[0]);
    assert!((volume(&mesh) - volume(&carved.rest) - carved.taken[0]).abs() < 1e-4);
}

/// A plane has no thickness, and imported walls often are planes.
#[test]
fn a_sheet_gets_an_edge_where_it_breaks() {
    let mesh = primitives::plane(4.0, 40);
    let hole = ball(Vec3::new(0.5, 0.0, 0.3), 1.0);
    assert!(matches!(carve(&mesh, &[hole.clone()], None, Vec3::ONE, &serial), Err(PiecesError::Open(_))));
    let carved = carved(&mesh, &[hole.clone()], Some(0.1));
    check_untouched(&mesh, &carved.rest, |p| p.distance(hole.center) < 0.85);
    let deep = carved.rest.positions.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    assert!((deep + 0.1).abs() < 1e-3, "{deep}");
    // The back that a plane gets for the calculation is only there around the hole.
    let below = carved.rest.positions.iter().filter(|p| p.y < -0.05);
    let far = below.map(|p| p.distance(hole.center)).fold(0.0, f32::max);
    assert!(far < 1.0, "{far}");
}

/// The walls of a room look inward. One that is open to the world isn't a body with the inside out.
#[test]
fn an_open_room_isnt_filled() {
    let mut mesh = wall(Vec3::new(4.0, 3.0, 4.0), [8, 6, 8], Vec3::ZERO);
    mesh.indices.iter_mut().for_each(|corners| corners.swap(1, 2));
    mesh.normals.iter_mut().for_each(|normal| *normal = -*normal);
    let hole = ball(Vec3::new(2.0, 0.1, 0.1), 0.8);
    let carved = carved(&mesh, &[hole], Some(0.2));
    let inside = carved.rest.positions.iter().filter(|p| p.abs().cmplt(Vec3::new(1.99, 1.49, 1.99)).all()).count();
    assert_eq!(inside, 0, "corners in the room");
    assert!(carved.rest.positions.iter().any(|p| (p.x - 2.2).abs() < 1e-3), "the wall has no thickness");
}

#[test]
fn only_what_is_reached_is_cut() {
    let near = wall(Vec3::new(1.0, 2.0, 0.2), [4, 8, 2], Vec3::ZERO);
    let far = wall(Vec3::new(1.0, 2.0, 0.2), [4, 8, 2], Vec3::X * 5.0);
    // It isn't closed, and nobody asks it to be.
    let mut sheet = primitives::plane(2.0, 4);
    sheet.positions.iter_mut().for_each(|p| *p += Vec3::X * 10.0);
    let mesh = together(&[near, far, sheet]);
    let carved = carved(&mesh, &[ball(Vec3::new(0.0, 1.0, 0.0), 0.6)], None);
    check_untouched(&mesh, &carved.rest, |p| p.distance(Vec3::Y) < 1.2);
    assert_eq!(carved.whole, 0);
}

/// What lies deep inside of a body is seen by nobody.
#[test]
fn a_hole_that_nobody_sees_is_none() {
    let mesh = primitives::cuboid(Vec3::splat(4.0));
    for support_width in [None, Some(super::DEFAULT_SUPPORT_WIDTH)] {
        let cut = Region { support_width, ..ball(Vec3::ZERO, 1.0) };
        let carved = carved(&mesh, &[cut], None);
        assert_eq!(triangles(&mesh), triangles(&carved.rest));
        assert!(carved.rubble.is_empty() && carved.taken == [0.0]);
    }
}

#[test]
fn rubble_is_what_was_taken() {
    let mesh = wall(Vec3::new(4.0, 3.0, 0.3), [8, 6, 1], Vec3::ZERO);
    let hole = |x: f32| Region { removed: Removed::Rubble { pieces: 20 }, ..ball(Vec3::new(x, 0.0, 0.0), 1.2) };
    // Two that overlap: the first has what lies in both.
    let carved = carved(&mesh, &[hole(-0.3), hole(0.3)], None);
    let sum: f32 = carved.rubble.iter().map(|piece| piece.volume).sum();
    let taken: f32 = carved.taken.iter().sum();
    assert!((sum / taken - 1.0).abs() < 0.03, "{sum} of {taken}");
    assert!(carved.taken[0] > carved.taken[1] * 1.2, "{:?}", carved.taken);
    assert!((20..100).contains(&carved.rubble.len()), "{}", carved.rubble.len());
    assert!((volume(&mesh) - volume(&carved.rest) - taken).abs() < 1e-3);
    assert!(is_closed(&carved.rest));
    for piece in &carved.rubble {
        assert_eq!(piece.mesh.validate(), Ok(()));
        assert!(is_closed(&piece.mesh));
        assert_eq!(piece.mesh.slots, carved.rest.slots);
    }
}

#[test]
fn a_detached_top_falls_without_dropping_originally_separate_parts() {
    let body = wall(Vec3::new(2.0, 4.0, 0.4), [1, 1, 1], Vec3::ZERO);
    let trim = wall(Vec3::new(0.1, 0.1, 0.1), [1, 1, 1], Vec3::new(0.0, 1.2, 0.5));
    let mesh = together(&[body, trim.clone()]);
    let cut = Region {
        shape: RegionShape::Box,
        center: Vec3::Y * 0.65,
        size: Vec3::new(2.4, 0.24, 0.8),
        jaggedness: 0.0,
        removed: Removed::Rubble { pieces: 12 },
        support_width: Some(0.0),
        ..Region::default()
    };
    let result = carved(&mesh, &[cut], None);
    assert!(result.rest.positions.iter().all(|point| point.y < 0.54 || point.z > 0.4));
    assert!(result.rest.positions.iter().any(|point| trim.positions.contains(point)));
    let rubble = result.rubble.iter().map(|piece| piece.volume).sum::<f32>();
    assert!((result.taken[0] - rubble).abs() < 0.03, "{:?} taken, {rubble} rubble", result.taken);
    assert!((volume(&mesh) - volume(&result.rest) - result.taken[0]).abs() < 0.003);
}

#[test]
fn a_neck_narrowed_by_the_cut_gives_way_when_support_is_enabled() {
    let mesh = wall(Vec3::new(2.0, 4.0, 0.4), [1, 1, 1], Vec3::ZERO);
    let cut = |side: f32, gap: f32, support_width: f32| Region {
        shape: RegionShape::Box,
        center: Vec3::new((0.55 + gap * 0.5) * side, 0.65, 0.0),
        size: Vec3::new(1.1, 0.24, 0.8),
        jaggedness: 0.0,
        support_width: Some(support_width),
        ..Region::default()
    };
    let fine = carved(&mesh, &[cut(-1.0, 0.06, 0.0), cut(1.0, 0.06, 0.0)], None);
    assert!(fine.rest.positions.iter().any(|point| point.y > 1.9));
    for gap in [0.06, 0.28] {
        // The first neck is narrow in metres. The second is wider, but small compared with the supported panel.
        let weak = carved(&mesh, &[cut(-1.0, gap, 0.25), cut(1.0, gap, 0.25)], None);
        assert!(weak.rest.positions.iter().all(|point| point.y < 0.79), "A {gap} m neck held the panel");
        assert!(is_closed(&weak.rest));
        assert!((volume(&mesh) - volume(&weak.rest) - weak.taken.iter().sum::<f32>()).abs() < 0.003);
    }
}

#[test]
fn a_notch_leaves_the_wall_above_its_open_end() {
    const HEIGHT: f32 = 0.3;
    for thickness in [0.05, 0.08, 0.1, 0.15, 0.2, 0.3] {
        for yaw in [0.0f32, 37.0] {
            let turn = Quat::from_rotation_y(yaw.to_radians());
            let mut mesh = wall(Vec3::new(8.0, 4.0, thickness), [80, 20, 1], Vec3::ZERO);
            mesh.positions.iter_mut().chain(&mut mesh.normals).for_each(|point| *point = turn * *point);
            let above = turn * Vec3::new(3.9, 0.4, thickness * 0.5);
            for depth in [0.6, 1.4] {
                let cut = Region {
                    shape: RegionShape::Box,
                    center: turn * (Vec3::X * 4.0),
                    size: Vec3::new(depth * 2.0, HEIGHT, 0.8),
                    rotation: turn,
                    jaggedness: 0.0,
                    support_width: Some(0.25),
                    ..Region::default()
                };
                let held = carved(&mesh, &[cut], None);
                let expected = depth * HEIGHT * thickness;
                let actual = held.taken[0];
                assert!((actual / expected - 1.0).abs() <= 0.05,
                    "{thickness} m wall at {yaw} degrees, {depth} m notch: {actual} m³ removed, expected {expected} m³");
                assert!(held.rest.positions.iter().any(|point| point.abs_diff_eq(above, 2e-4)), "wall above the notch fell");
                assert!(is_closed(&held.rest));
            }
        }
    }
}

#[test]
fn a_thin_wall_still_loses_a_panel_on_a_narrow_neck() {
    let mesh = wall(Vec3::new(2.0, 4.0, 0.05), [14, 20, 1], Vec3::ZERO);
    let cut = |side: f32, support_width| Region {
        shape: RegionShape::Box,
        center: Vec3::new(0.58 * side, 0.65, 0.0),
        size: Vec3::new(1.1, 0.24, 0.8),
        jaggedness: 0.0,
        support_width,
        ..Region::default()
    };
    let held = carved(&mesh, &[cut(-1.0, None), cut(1.0, None)], None);
    let dropped = carved(&mesh, &[cut(-1.0, Some(0.25)), cut(1.0, Some(0.25))], None);
    assert!(held.rest.positions.iter().any(|point| point.y > 1.9));
    assert!(dropped.rest.positions.iter().all(|point| point.y < 0.79));
    assert_eq!(dropped.unchecked_support, 0);
    assert!(is_closed(&dropped.rest));
}

#[test]
fn a_model_turns_its_direction_of_support_with_gravity() {
    let mesh = wall(Vec3::new(4.0, 2.0, 0.4), [1, 1, 1], Vec3::ZERO);
    let region = Region {
        shape: RegionShape::Box,
        center: Vec3::X * 0.65,
        size: Vec3::new(0.24, 2.4, 0.8),
        jaggedness: 0.0,
        support_width: Some(0.0),
        ..Region::default()
    };
    let level = carve(&mesh, &[region.clone()], None, Vec3::ONE, &serial).unwrap();
    assert!(level.rest.positions.iter().any(|point| point.x > 1.9));
    let tilted = carve_upright(&mesh, &[region], None, Vec3::ONE, Vec3::X, &serial).unwrap();
    assert!(tilted.rest.positions.iter().all(|point| point.x < 0.54));
    assert!(tilted.rest.positions.iter().any(|point| point.x < -1.9));
    assert_eq!(tilted.unchecked_support, 0);
    assert!((volume(&mesh) - volume(&tilted.rest) - tilted.taken[0]).abs() < 0.003);
}

#[test]
fn the_top_of_a_column_leans() {
    let mesh = primitives::cylinder(0.3, 4.0, 24);
    let to = Affine3A::from_rotation_translation(Quat::from_rotation_z(0.4), Vec3::new(0.5, -0.2, 0.0));
    let top = Region { shape: RegionShape::Box, center: Vec3::Y * 1.5, size: Vec3::splat(1.6), removed: Removed::Moved(to), ..Region::default() };
    let carved = carved(&mesh, &[top], None);
    assert!(is_closed(&carved.rest));
    // All of it is still there, in two parts.
    assert!((volume(&carved.rest) / volume(&mesh) - 1.0).abs() < 1e-3);
    let far = to.transform_point3(Vec3::new(0.0, 2.0, 0.0));
    let nearest = carved.rest.positions.iter().map(|p| p.distance(far)).fold(f32::INFINITY, f32::min);
    assert!(nearest < 0.31, "{nearest}");
}

#[test]
fn a_stroke_follows_an_edge() {
    let mesh = wall(Vec3::new(4.0, 3.0, 0.3), [20, 15, 2], Vec3::ZERO);
    let points = vec![Vec3::new(-2.2, 1.5, 0.0), Vec3::new(-0.5, 1.3, 0.0), Vec3::new(0.4, 1.5, 0.0)];
    let stroke = Region { shape: RegionShape::Stroke, size: Vec3::splat(0.5), points: points.clone(), seed: 5, ..Region::default() };
    let carved = carved(&mesh, &[stroke], None);
    assert!(is_closed(&carved.rest));
    let gap = |p: Vec3| {
        let line = |two: &[Vec3]| {
            let along = two[1] - two[0];
            p.distance(two[0] + along * ((p - two[0]).dot(along) / along.length_squared()).clamp(0.0, 1.0))
        };
        points.windows(2).map(line).fold(f32::INFINITY, f32::min)
    };
    check_untouched(&mesh, &carved.rest, |p| gap(p) < 0.5);
    let left = carved.rest.positions.iter().map(|p| gap(*p)).fold(f32::INFINITY, f32::min);
    assert!(left > 0.12, "something is left {left} m from the stroke");
}

/// The same on one thread and on many, and at another size a sphere in the world.
#[test]
fn equal_input_gives_equal_ruins_at_any_scale() {
    let mesh = wall(Vec3::new(1.0, 1.0, 0.1), [10, 10, 1], Vec3::ZERO);
    let regions = [Region { removed: Removed::Rubble { pieces: 8 }, ..ball(Vec3::new(0.5, 0.5, 0.0), 1.0) }];
    let threads = |count: usize, job: std::sync::Arc<dyn Fn(usize) + Send + Sync>| {
        std::thread::scope(|scope| (0..count).rev().for_each(|at| _ = scope.spawn({ let job = job.clone(); move || job(at) })));
    };
    let scale = Vec3::new(4.0, 3.0, 3.0);
    let one = carve(&mesh, &regions, None, scale, &serial).unwrap();
    assert!(one == carve(&mesh, &regions, None, scale, &threads).unwrap());
    assert!(is_closed(&one.rest));
    let before = volume(&mesh) * scale.element_product();
    assert!((before - volume(&one.rest) * scale.element_product() - one.taken[0]).abs() < 1e-3);
    let corner = Vec3::new(0.5, 0.5, 0.0);
    check_untouched(&mesh, &one.rest, |p| ((p - corner) * scale).length() < 0.85);

    assert!(one.rest.normals.iter().all(|n| (n.length() - 1.0).abs() < 1e-3));
}
