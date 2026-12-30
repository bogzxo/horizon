use std::collections::HashMap;

use glam::Quat;
use horizon_mesh3d::primitives;
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::query::contact;
use rapier3d::parry::shape::SharedShape;

use super::*;
use crate::csg::{CsgOperand, CsgOperation, combine};
use crate::{BlockShape, BlockSpec};

fn block(shape: BlockShape, size: Vec3) -> TriMesh {
    BlockSpec { shape, size }.mesh()
}

fn cutting(pieces: u32, pattern: Pattern) -> Cutting {
    Cutting { pieces, seed: 7, pattern, ..Cutting::default() }
}

/// A ball with a room in it.
pub(super) fn hollow() -> TriMesh {
    let outer = primitives::sphere(0.5, 32);
    let mesh = primitives::sphere(0.45, 32);
    let inner = CsgOperand { name: "room".into(), operation: CsgOperation::Subtract, mesh, transform: Affine3A::IDENTITY };
    combine(&outer, &[inner]).unwrap()
}

pub(super) fn is_closed(mesh: &TriMesh) -> bool {
    let mut edges: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
    for corners in &mesh.indices {
        let at = corners.map(|corner| mesh.positions[corner as usize].to_array().map(f32::to_bits));
        for (a, b) in [(at[0], at[1]), (at[1], at[2]), (at[2], at[0])] {
            *edges.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
        }
    }
    edges.values().all(|sum| *sum == 0)
}

fn shape(hull: &Hull, scale: Vec3) -> SharedShape {
    let points: Vec<_> = hull.points.iter().map(|p| Vector::from_array((*p * scale).to_array())).collect();
    SharedShape::convex_mesh(points, &hull.triangles).expect("a hull that physics can't take")
}

/// Whether a side of one of the two lies between them, as the border of their cells does for all that are beside each other.
fn is_beside(hulls: [&Hull; 2], scale: Vec3) -> bool {
    let [one, other] = hulls.map(|hull| hull.points.iter().map(|p| (*p * scale).as_dvec3()).collect::<Vec<_>>());
    let lies_between = |hull: &Hull, own: &[DVec3], others: &[DVec3]| {
        hull.triangles.iter().any(|corners| {
            let [a, b, c] = corners.map(|corner| own[corner as usize]);
            let normal = (b - a).cross(c - a).normalize_or_zero();
            let far = own.iter().map(|p| normal.dot(*p)).fold(f64::NEG_INFINITY, f64::max);
            others.iter().all(|p| normal.dot(*p) > far)
        })
    };
    let [a, b] = hulls;
    lies_between(a, &one, &other) || lies_between(b, &other, &one)
}

/// What has to be so for all of them.
fn check(name: &str, mesh: &TriMesh, cutting: &Cutting) -> Pieces {
    let started = std::time::Instant::now();
    let pieces = cut(mesh, cutting, &serial).unwrap_or_else(|error| panic!("{name}: {error}"));
    let scale = cutting.scale.abs();
    let triangles: usize = pieces.pieces.iter().map(|piece| piece.mesh.indices.len()).sum();
    let corners: usize = pieces.pieces.iter().map(|piece| piece.hull.points.len()).sum();
    println!(
        "{name}: {} pieces, {} bonds, {triangles} triangles, {:.1} corners a hull, {:.0} ms",
        pieces.pieces.len(),
        pieces.bonds.len(),
        corners as f32 / pieces.pieces.len() as f32,
        started.elapsed().as_secs_f32() * 1e3
    );
    let sum: f32 = pieces.pieces.iter().map(|piece| piece.volume).sum();
    assert!((sum / pieces.volume - 1.0).abs() < 0.01, "{name}: {sum} of {}", pieces.volume);
    for (at, piece) in pieces.pieces.iter().enumerate() {
        assert_eq!(piece.mesh.validate(), Ok(()), "{name}, piece {at}");
        assert!(is_closed(&piece.mesh), "{name}, piece {at} isn't closed");
        assert_eq!(piece.mesh.slots.last().unwrap().name, INTERIOR);
        let (low, high) = piece.mesh.bounds().unwrap();
        // The hull goes no further than what is seen, so nothing begins below the ground on which the thing stands.
        let near = Vec3::splat(1e-4) / scale;
        for p in &piece.hull.points {
            assert!(p.cmpge(low - near).all() && p.cmple(high + near).all(), "{name}, piece {at}: {p} of {low} to {high}");
        }
        assert!(piece.volume > 0.0 && piece.length > 0.0);
    }
    let shapes: Vec<_> = pieces.pieces.iter().map(|piece| shape(&piece.hull, scale)).collect();
    let here = Pose::IDENTITY;
    let mut deepest = 0.0f32;
    for (a, one) in shapes.iter().enumerate() {
        for (b, other) in shapes.iter().enumerate().skip(a + 1) {
            // Physics can't tell the gap of a few hundredths of a millimetre in a thin sheet from none, and says then that they are
            // in each other by half of its thickness.
            if is_beside([&pieces.pieces[a].hull, &pieces.pieces[b].hull], scale) {
                continue;
            }
            // Half of what physics lets things be in each other without pushing them apart.
            let depth = contact(&here, &**one, &here, &**other, 0.0).unwrap().map_or(0.0, |contact| -contact.dist);
            assert!(depth < 0.0005, "{name}: the pieces {a} and {b} begin {depth} m inside each other");
            deepest = deepest.max(depth);
        }
    }
    println!("{name}: at most {deepest} m inside each other");
    for Bond { pieces: [a, b], area, .. } in &pieces.bonds {
        assert!(a < b && usize::from(*b) < pieces.pieces.len() && *area > 0.0);
    }
    pieces
}

/// How many groups the bonds make.
fn groups(pieces: &Pieces) -> usize {
    let mut of: Vec<usize> = (0..pieces.pieces.len()).collect();
    for _ in 0..of.len() {
        for bond in &pieces.bonds {
            let [a, b] = bond.pieces.map(usize::from);
            let low = of[a].min(of[b]);
            (of[a], of[b]) = (low, low);
        }
    }
    let mut left = of;
    left.sort_unstable();
    left.dedup();
    left.len()
}

#[test]
fn the_pieces_of_blocks_make_up_the_whole() {
    let wall = block(BlockShape::Box, Vec3::new(4.0, 3.0, 0.3));
    for pattern in [Pattern::Lumps, Pattern::Splinters, Pattern::Shards, Pattern::Crumbs] {
        for count in [2, 12, 64] {
            let name = format!("wall as {pattern:?} in {count}");
            let pieces = check(&name, &wall, &cutting(count, pattern));
            let got = pieces.pieces.len() as i32;
            // Pieces that nobody would see are left out, and rays don't come out to every number.
            assert!((got - count as i32).abs() <= 1 + count as i32 / 4, "{name}: {got}");
            assert_eq!(groups(&pieces), 1, "{name}: not all hold together");
        }
    }
    for (name, shape) in [
        ("crate", BlockShape::Box),
        ("ball", BlockShape::Sphere { sides: 24 }),
        ("barrel", BlockShape::Cylinder { sides: 24 }),
        ("ramp", BlockShape::Wedge),
        ("stairs", BlockShape::LinearStairs { steps: 6, open: false }),
        ("arch", BlockShape::Archway { thickness: 0.3, sides: 16 }),
        ("window", BlockShape::WindowWall { opening: glam::Vec4::new(0.0, 0.7, 0.8, 0.8) }),
        ("pillar", BlockShape::Pillar { sides: 16, base: 0.2, capital: 0.2 }),
    ] {
        check(name, &block(shape, Vec3::new(2.0, 2.0, 1.0)), &cutting(24, Pattern::Lumps));
    }
}

#[test]
fn a_pot_breaks_into_parts_of_its_wall() {
    let pot = hollow();
    let pieces = check("pot", &pot, &cutting(20, Pattern::Shards));
    assert!(pieces.pieces.len() >= 15);
    // No piece goes through the empty middle.
    assert!(pieces.pieces.iter().all(|piece| piece.middle.length() > 0.3), "a piece hangs in the air");
}

/// Very thin, very large, squeezed, mirrored, and turned by whoever stands it there.
#[test]
fn unusual_sizes_break_as_well() {
    let one = block(BlockShape::Box, Vec3::ONE);
    let at = |scale: Vec3, pattern| Cutting { scale, ..cutting(32, pattern) };
    let pane = check("pane of 4 mm", &one, &at(Vec3::new(1.5, 2.0, 0.004), Pattern::Shards));
    assert!(pane.pieces.len() >= 24);
    check("sheet of 1 mm", &one, &at(Vec3::new(1.0, 0.001, 1.0), Pattern::Lumps));
    check("wall of 60 m", &one, &at(Vec3::new(60.0, 12.0, 0.5), Pattern::Lumps));
    check("cup of 5 cm", &one, &at(Vec3::splat(0.05), Pattern::Shards));
    let usual = check("plain", &one, &at(Vec3::new(1.0, 2.0, 0.5), Pattern::Lumps));
    let mirrored = check("mirrored", &one, &at(Vec3::new(-1.0, 2.0, 0.5), Pattern::Lumps));
    assert_eq!(usual, mirrored);
    let mut turned = one.clone();
    let turn = Quat::from_euler(glam::EulerRot::YXZ, 0.7, 0.4, 0.2);
    turned.positions.iter_mut().for_each(|p| *p = turn * *p + Vec3::new(3.0, -8.0, 0.1));
    turned.normals.iter_mut().for_each(|n| *n = turn * *n);
    check("turned in the model", &turned, &cutting(24, Pattern::Lumps));
}

#[test]
fn equal_input_gives_equal_pieces() {
    let wall = block(BlockShape::Box, Vec3::new(4.0, 3.0, 0.3));
    let first = cut(&wall, &cutting(32, Pattern::Lumps), &serial).unwrap();
    assert_eq!(first, cut(&wall, &cutting(32, Pattern::Lumps), &serial).unwrap());
    let other = Cutting { seed: 8, ..cutting(32, Pattern::Lumps) };
    assert_ne!(first, cut(&wall, &other, &serial).unwrap());
}

#[test]
fn what_cannot_be_cut_says_why() {
    let mut open = block(BlockShape::Box, Vec3::ONE);
    open.indices.pop();
    open.triangle_slots.pop();
    let usual = cutting(8, Pattern::Lumps);
    assert_eq!(cut(&open, &usual, &serial), Err(PiecesError::Open(3)));
    let mut inside_out = block(BlockShape::Box, Vec3::ONE);
    inside_out.indices.iter_mut().for_each(|corners| corners.swap(0, 1));
    assert!(cut(&inside_out, &usual, &serial).is_err());
    let cube = block(BlockShape::Box, Vec3::ONE);
    for scale in [Vec3::new(1.0, 0.0, 1.0), Vec3::splat(f32::NAN), Vec3::splat(1e-6), Vec3::splat(f32::INFINITY)] {
        assert_eq!(cut(&cube, &Cutting { scale, ..usual }, &serial), Err(PiecesError::Flat), "{scale}");
    }
    assert_eq!(cut(&TriMesh::default(), &usual, &serial), Err(PiecesError::Flat));
    let mut boned = cube.clone();
    boned.influences = vec![Default::default(); boned.positions.len()];
    assert_eq!(cut(&boned, &usual, &serial), Err(PiecesError::Bones));
    let mut broken = cube;
    broken.positions[0].x = f32::NAN;
    assert!(cut(&broken, &usual, &serial).is_err());
    // A sheet of paper has no inside.
    let sheet = primitives::plane(1.0, 1);
    assert!(matches!(cut(&sheet, &usual, &serial), Err(PiecesError::Open(_))));
}

/// Many threads in any order.
fn spread_out(count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if at >= count {
                        return;
                    }
                    job(count - 1 - at);
                }
            });
        }
    });
}

#[test]
fn the_pieces_are_the_same_on_many_threads() {
    let wall = block(BlockShape::Box, Vec3::new(4.0, 3.0, 0.3));
    for pattern in [Pattern::Lumps, Pattern::Splinters, Pattern::Shards] {
        for spread in [Spread::Auto, Spread::Point] {
            let cutting = Cutting { spread, center: Vec3::new(1.0, 0.5, 0.0), ..cutting(40, pattern) };
            assert_eq!(cut(&wall, &cutting, &serial), cut(&wall, &cutting, &spread_out), "{pattern:?} {spread:?}");
        }
    }
    assert_eq!(cut(&wall, &cutting(8, Pattern::Lumps), &|_, _| {}), Err(PiecesError::Cancelled));
}

#[test]
fn a_spread_puts_the_cuts_where_it_says() {
    let wall = block(BlockShape::Box, Vec3::new(4.0, 3.0, 0.3));
    let center = Vec3::new(-1.2, 0.8, 0.15);
    for pattern in [Pattern::Lumps, Pattern::Splinters, Pattern::Shards, Pattern::Crumbs] {
        let at_point = check("at a point", &wall, &Cutting { spread: Spread::Point, center, ..cutting(48, pattern) });
        let mut by_distance: Vec<_> = at_point.pieces.iter().map(|piece| (piece.middle.distance(center), piece.volume)).collect();
        by_distance.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mean = |some: &[(f32, f32)]| some.iter().map(|(_, volume)| volume).sum::<f32>() / some.len() as f32;
        let part = by_distance.len() / 4;
        let (near, far) = (mean(&by_distance[..part]), mean(&by_distance[by_distance.len() - part..]));
        assert!(near * 3.0 < far, "{pattern:?}: {near} near it and {far} far away");
    }
    // How long and how high a usual piece is.
    let sizes = |name, spread, size| {
        let pieces = check(name, &block(BlockShape::Box, size), &Cutting { spread, ..cutting(32, Pattern::Lumps) });
        let sum = pieces.pieces.iter().map(|piece| piece.mesh.bounds().unwrap()).map(|(low, high)| high - low).sum::<Vec3>();
        sum / pieces.pieces.len() as f32
    };
    let even = sizes("even", Spread::Even, Vec3::splat(2.0));
    assert!(even.max_element() < even.min_element() * 1.4, "{even}");
    let along = sizes("along the grain", Spread::Grain, Vec3::new(3.0, 1.0, 1.0));
    assert!(along.x > along.y * 2.0, "{along}");
    let slabs = sizes("slabs", Spread::Slabs, Vec3::splat(2.0));
    assert!(slabs.x > slabs.y * 2.0 && slabs.z > slabs.y * 2.0, "{slabs}");
}

/// Open in one way or another, and all of it is closed for the pieces.
#[test]
fn an_open_model_breaks_once_it_is_repaired() {
    let mended = |pieces| Cutting { repair: Some(0.02), ..cutting(pieces, Pattern::Lumps) };
    let without = |count: usize| {
        let mut mesh = block(BlockShape::Box, Vec3::ONE);
        mesh.indices.truncate(mesh.indices.len() - count);
        mesh.triangle_slots.truncate(mesh.indices.len());
        mesh
    };
    // A side of six is missing.
    let boxed = check("box without a side", &without(2), &mended(8));
    assert!((boxed.volume - 1.0).abs() < 1e-3, "{}", boxed.volume);
    // Only a floor and nothing on it.
    let sheet = check("sheet", &primitives::plane(2.0, 4), &Cutting { scale: Vec3::new(2.0, 1.0, 1.0), ..mended(12) });
    assert!((sheet.volume - 4.0 * 2.0 * 0.02).abs() < 0.01, "{}", sheet.volume);
    // Inside out as a whole.
    let mut inverted = block(BlockShape::Box, Vec3::ONE);
    inverted.indices.iter_mut().for_each(|corners| corners.swap(0, 1));
    assert!((check("inside out", &inverted, &mended(8)).volume - 1.0).abs() < 1e-3);
    // A room keeps its place in what is around it.
    let mut pot = hollow();
    let before = cut(&pot, &cutting(12, Pattern::Lumps), &serial).unwrap().volume;
    pot.indices.pop();
    pot.triangle_slots.pop();
    let after = check("pot with a hole", &pot, &mended(12)).volume;
    assert!((after / before - 1.0).abs() < 0.02, "{after} of {before}");
    // Two boxes with an edge in common, as boards of a crate have.
    let mut boards = without(2);
    let other = block(BlockShape::Box, Vec3::ONE);
    let first = boards.positions.len() as u32;
    // The second is off by less than the grid, across a border of its cells.
    boards.positions.extend(other.positions.iter().map(|p| *p + Vec3::new(1.00002, 0.99998, 0.0)));
    boards.normals.extend(&other.normals);
    boards.uvs.extend(&other.uvs);
    boards.indices.extend(other.indices.iter().map(|corners| corners.map(|corner| corner + first)));
    boards.triangle_slots.extend(&other.triangle_slots);
    let pair = check("two boxes at an edge", &boards, &mended(8)).volume;
    assert!((pair - 2.0).abs() < 2e-3, "{pair}");
    // What is closed already stays as it is.
    let cube = block(BlockShape::Box, Vec3::ONE);
    assert_eq!(cut(&cube, &mended(8), &serial), cut(&cube, &cutting(8, Pattern::Lumps), &serial));
    // Slots, colours and textures come along.
    let mut painted = without(2);
    painted.colors = Some(vec![[200, 10, 10, 255]; painted.positions.len()]);
    let pieces = cut(&painted, &mended(4), &serial).unwrap();
    let slots = painted.slots.len();
    for piece in &pieces.pieces {
        let colors = piece.mesh.colors.as_ref().unwrap();
        for (corners, _) in piece.mesh.indices.iter().zip(&piece.mesh.triangle_slots).filter(|(_, slot)| usize::from(**slot) < slots) {
            assert!(corners.iter().all(|corner| colors[*corner as usize] == [200, 10, 10, 255]));
        }
    }
    assert_eq!(open_edges(&without(2)), 4);
}

/// The two sides of a crack are in the same place, so nobody sees a gap as long as nothing has moved.
#[test]
fn the_sides_of_a_crack_fit() {
    let wall = block(BlockShape::Box, Vec3::new(2.0, 2.0, 0.4));
    let pieces = cut(&wall, &cutting(12, Pattern::Lumps), &serial).unwrap();
    let cracks = |piece: &Piece| {
        let last = piece.mesh.slots.len() - 1;
        let of = piece.mesh.indices.iter().zip(&piece.mesh.triangle_slots).filter(move |(_, slot)| usize::from(**slot) == last);
        of.map(|(corners, _)| corners.map(|corner| piece.mesh.positions[corner as usize])).collect::<Vec<_>>()
    };
    let all: Vec<_> = pieces.pieces.iter().map(cracks).collect();
    let near = |p: Vec3, triangles: &[[Vec3; 3]]| {
        let far = |[a, b, c]: &[Vec3; 3]| {
            let shape = rapier3d::parry::shape::Triangle::new(
                Vector::from_array(a.to_array()),
                Vector::from_array(b.to_array()),
                Vector::from_array(c.to_array()),
            );
            use rapier3d::parry::query::PointQuery;
            shape.distance_to_local_point(Vector::from_array(p.to_array()), true)
        };
        triangles.iter().map(far).fold(f32::INFINITY, f32::min)
    };
    let mut furthest: f32 = 0.0;
    for (at, triangles) in all.iter().enumerate() {
        let others: Vec<_> = all.iter().enumerate().filter(|(other, _)| *other != at).flat_map(|(_, t)| t.clone()).collect();
        for [a, b, c] in triangles {
            furthest = furthest.max(near((*a + *b + *c) / 3.0, &others));
        }
    }
    println!("the widest gap is {:.2} mm", furthest * 1e3);
    assert!(furthest < 0.002, "{furthest}");
}
