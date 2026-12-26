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
    Cutting { pieces, seed: 7, pattern, scale: Vec3::ONE }
}

/// A ball with a room in it.
fn hollow() -> TriMesh {
    let outer = primitives::sphere(0.5, 32);
    let mesh = primitives::sphere(0.45, 32);
    let inner = CsgOperand { name: "room".into(), operation: CsgOperation::Subtract, mesh, transform: Affine3A::IDENTITY };
    combine(&outer, &[inner]).unwrap()
}

fn is_closed(mesh: &TriMesh) -> bool {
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
    let pieces = cut(mesh, cutting).unwrap_or_else(|error| panic!("{name}: {error}"));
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
    let first = cut(&wall, &cutting(32, Pattern::Lumps)).unwrap();
    assert_eq!(first, cut(&wall, &cutting(32, Pattern::Lumps)).unwrap());
    let other = Cutting { seed: 8, ..cutting(32, Pattern::Lumps) };
    assert_ne!(first, cut(&wall, &other).unwrap());
}

#[test]
fn what_cannot_be_cut_says_why() {
    let mut open = block(BlockShape::Box, Vec3::ONE);
    open.indices.pop();
    open.triangle_slots.pop();
    let usual = cutting(8, Pattern::Lumps);
    assert_eq!(cut(&open, &usual), Err(PiecesError::Open));
    let mut inside_out = block(BlockShape::Box, Vec3::ONE);
    inside_out.indices.iter_mut().for_each(|corners| corners.swap(0, 1));
    assert!(cut(&inside_out, &usual).is_err());
    let cube = block(BlockShape::Box, Vec3::ONE);
    for scale in [Vec3::new(1.0, 0.0, 1.0), Vec3::splat(f32::NAN), Vec3::splat(1e-6), Vec3::splat(f32::INFINITY)] {
        assert_eq!(cut(&cube, &Cutting { scale, ..usual }), Err(PiecesError::Flat), "{scale}");
    }
    assert_eq!(cut(&TriMesh::default(), &usual), Err(PiecesError::Flat));
    let mut boned = cube.clone();
    boned.influences = vec![Default::default(); boned.positions.len()];
    assert_eq!(cut(&boned, &usual), Err(PiecesError::Bones));
    let mut broken = cube;
    broken.positions[0].x = f32::NAN;
    assert_eq!(cut(&broken, &usual), Err(PiecesError::Open));
    // A sheet of paper has no inside.
    let sheet = primitives::plane(1.0, 1);
    assert!(cut(&sheet, &usual).is_err());
}

/// The two sides of a crack are in the same place, so nobody sees a gap as long as nothing has moved.
#[test]
fn the_sides_of_a_crack_fit() {
    let wall = block(BlockShape::Box, Vec3::new(2.0, 2.0, 0.4));
    let pieces = cut(&wall, &cutting(12, Pattern::Lumps)).unwrap();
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
