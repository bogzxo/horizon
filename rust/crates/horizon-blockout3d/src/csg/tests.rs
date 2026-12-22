use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use std::time::Instant;

use glam::Quat;
use horizon_nanite::payload::ClusterReader;
use horizon_nanite::{CookOptions, Jobs, NaniteMesh, cook};

use super::*;
use crate::BlockShape;
use crate::shape::tests::{Random, random_spec, spec};

fn operand(name: &str, operation: CsgOperation, size: [f32; 3], at: [f32; 3]) -> CsgOperand {
    let transform = Affine3A::from_translation(Vec3::from_array(at));
    CsgOperand { name: name.into(), operation, mesh: spec(BlockShape::Box, size).mesh(), transform }
}

fn cut(name: &str, size: [f32; 3], at: [f32; 3]) -> CsgOperand {
    operand(name, CsgOperation::Subtract, size, at)
}

fn volume(mesh: &TriMesh) -> f64 {
    let corners = |t: &[u32; 3]| t.map(|v| mesh.positions[v as usize].as_dvec3());
    mesh.indices.iter().map(corners).map(|[a, b, c]| a.dot(b.cross(c)) / 6.0).sum()
}

/// Whole numbers of grid steps, so only the sum is rounded.
fn assert_volume(mesh: &TriMesh, expected: f64) {
    let volume = volume(mesh);
    assert!((volume - expected).abs() < 1e-9, "{volume} and not {expected}");
}

/// Each edge has as many triangles on one side as on the other. Returns how many edges have more than one on
/// each side, which happens where two solids touch along a line.
fn assert_closed(mesh: &TriMesh, what: &dyn std::fmt::Debug) -> usize {
    assert_eq!(mesh.validate(), Ok(()), "{what:?}");
    let place = |v: u32| mesh.positions[v as usize].to_array().map(f32::to_bits);
    let mut edges: HashMap<_, u32> = HashMap::new();
    for [a, b, c] in &mesh.indices {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            assert_ne!(place(*from), place(*to), "{what:?}");
            *edges.entry((place(*from), place(*to))).or_default() += 1;
        }
    }
    for ((from, to), count) in &edges {
        assert_eq!(edges.get(&(*to, *from)), Some(count), "{what:?}");
    }
    edges.values().filter(|count| **count > 1).count() / 2
}

/// A place for the second of two blocks. A third of them lie on a grid of 1/8 m, so that faces coincide, a third
/// are also turned by right angles, and the rest is turned freely.
fn place(mode: usize, random: &mut Random) -> Affine3A {
    let on_grid = |random: &mut Random| (random.from(-1.0, 1.0) * 8.0).round() / 8.0;
    let at = Vec3::from_array([0; 3].map(|_| if mode < 2 { on_grid(random) } else { random.from(-1.0, 1.0) }));
    let turn = match mode {
        0 => Quat::IDENTITY,
        1 => Quat::from_rotation_y(f32::from(random.whole(0, 3)) * PI / 2.0),
        _ => {
            let axis = Vec3::new(random.from(-1.0, 1.0), random.from(-1.0, 1.0), random.from(0.1, 1.0)).normalize();
            Quat::from_axis_angle(axis, random.unit() * TAU)
        }
    };
    Affine3A::from_rotation_translation(turn, at)
}

/// A block of any shape, about 1 to 2 m large and with sizes in whole 1/8 m.
fn block(random: &mut Random) -> BlockSpec {
    loop {
        let kind = usize::from(random.whole(0, 12));
        let mut spec = random_spec(kind, random);
        // Its other lengths are made for its size, so not every shape takes the new one.
        spec.size = Vec3::from_array([0; 3].map(|_| f32::from(random.whole(6, 16)) / 8.0));
        if shape::check(&spec).is_ok() {
            return spec;
        }
    }
}

fn pairs(seed: u64, count: usize, test: impl Fn(usize, &TriMesh, CsgOperand) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= count {
                        return;
                    }
                    let mut random = Random(seed + i as u64 * 7919);
                    // The first numbers of close seeds are close too.
                    (0..4).for_each(|_| _ = random.unit());
                    let (a, b) = (block(&mut random).mesh(), block(&mut random).mesh());
                    let transform = place(i % 3, &mut random);
                    test(i, &a, CsgOperand { name: "b".into(), operation: CsgOperation::Subtract, mesh: b, transform });
                }
            });
        }
    });
}

fn with(operand: &CsgOperand, operation: CsgOperation) -> CsgOperand {
    CsgOperand { operation, ..operand.clone() }
}

/// The volumes of both as they go into the operation, with their corners on the grid, and what they share.
fn volumes(a: &TriMesh, b: &CsgOperand) -> [f64; 3] {
    let mut slots = vec![];
    let mut solid = |mesh, place| {
        let part = Part::new(mesh, &place, false, &mut slots);
        part.map_err(|problem| problem("a part")).unwrap().solid().unwrap()
    };
    let (a, b) = (solid(a, Affine3A::IDENTITY), solid(&b.mesh, b.transform));
    let of = |solid: &Solid| volume(&finish(solid, &slots, false).unwrap());
    let common = match compute_boolean(&a, &b, OpType::Intersect) {
        Ok(common) => of(&common),
        Err(message) => {
            assert_eq!(message, "empty pos matrix");
            0.0
        }
    };
    [of(&a), of(&b), common]
}

fn area(mesh: &TriMesh) -> f64 {
    let corners = |t: &[u32; 3]| t.map(|v| mesh.positions[v as usize].as_dvec3());
    mesh.indices.iter().map(corners).map(|[a, b, c]| (b - a).cross(c - a).length() / 2.0).sum()
}

#[test]
fn random_csg_stays_manifold() {
    let touching = std::sync::atomic::AtomicUsize::new(0);
    pairs(1, 2000, |i, a, b| {
        for operation in [CsgOperation::Subtract, CsgOperation::Union] {
            match combine(a, &[with(&b, operation)]) {
                Ok(mesh) => {
                    if assert_closed(&mesh, &(i, operation)) > 0 {
                        touching.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Err(CsgError::NothingLeft { .. }) if operation == CsgOperation::Subtract => {}
                Err(error) => panic!("pair {i}, {operation:?}: {error}"),
            }
        }
    });
    println!("{} of 4000 results touch themselves along a line", touching.into_inner());
}

/// The operands are measured after their corners were rounded to the grid the cut works on, because that is what is
/// cut. The rounding itself changes a block by more than the 1e-4 m³ this holds the operation to, up to 4.5e-4 m³,
/// and is held to its own limit here: half the diagonal of a grid cell over the whole surface.
#[test]
fn volume_adds_up() {
    let worst = std::sync::Mutex::new([0.0f64; 2]);
    pairs(500_000, 2000, |i, a, b| {
        let [of_a, of_b, common] = volumes(a, &b);
        // A corner moves by half the diagonal of a grid cell at most, and the surface with it.
        let step = 3f64.sqrt() / 2.0 / GRID;
        let mut rounding = 0.0f64;
        for (mesh, on_grid) in [(a, of_a), (&b.mesh, of_b)] {
            let moved = (volume(mesh) - on_grid).abs();
            assert!(moved <= area(mesh) * step * 1.01, "pair {i}: rounding moves {moved} m³");
            rounding = rounding.max(moved);
        }
        let both = volume(&combine(a, &[with(&b, CsgOperation::Union)]).unwrap());
        let left = match combine(a, &[with(&b, CsgOperation::Subtract)]) {
            Err(CsgError::NothingLeft { .. }) => 0.0,
            left => volume(&left.unwrap()),
        };
        let error = (both + common - of_a - of_b).abs().max((left + common - of_a).abs());
        assert!(error <= 1e-4, "pair {i}: off by {error} m³");
        let mut worst = worst.lock().unwrap();
        *worst = [worst[0].max(error), worst[1].max(rounding)];
    });
    let [error, rounding] = worst.into_inner().unwrap();
    println!("off by at most {error:.1e} m³. The grid itself changes a block by up to {rounding:.1e} m³");
}

struct Here;

impl Jobs for Here {
    fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
        (0..count).for_each(|i| job(i));
    }
}

/// Looks at a cooked mesh from near to far and checks that what would be drawn has no crack.
fn assert_watertight(mesh: &NaniteMesh) {
    let mut counts = Vec::new();
    for distance in [0.5, 2.0, 5.0, 20.0, 100.0, 1000.0] {
        let camera = Vec3::new(distance * 0.6, distance * 0.3, distance * 0.7);
        let drawn = mesh.cut(camera, 0.1, 1000.0, &|_| true);
        let mut edges: HashMap<_, i32> = HashMap::new();
        let mut triangles = 0;
        for cluster in drawn {
            let words = mesh.cluster_words(cluster);
            let reader = ClusterReader::new(words, &mesh.clusters[cluster as usize]).unwrap();
            for t in 0..reader.triangle_count() {
                let [a, b, c] = reader.triangle(t).vertices.map(|v| reader.grid(v.into()));
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    *edges.entry((from, to)).or_default() += 1;
                    *edges.entry((to, from)).or_default() -= 1;
                }
                triangles += 1;
            }
        }
        assert!(triangles > 0 && edges.values().all(|sides| *sides == 0), "a crack from {distance} m");
        counts.push(triangles);
    }
    println!("{counts:?} triangles from near to far");
}

#[test]
fn doorway_cut_cooks_to_a_watertight_dag() {
    let wall = spec(BlockShape::Box, [6.0, 3.0, 0.25]).mesh();
    let arch = CsgOperand {
        name: "arch".into(),
        operation: CsgOperation::Subtract,
        mesh: spec(BlockShape::Cylinder { sides: 64 }, [1.0, 1.0, 1.0]).mesh(),
        transform: Affine3A::from_rotation_translation(Quat::from_rotation_x(PI / 2.0), Vec3::new(1.5, 2.0, 0.0)),
    };
    // The door's foot lies in the plane of the wall's.
    let door = combine(&wall, &[cut("door", [1.0, 2.0, 1.0], [0.0, -0.5, 0.0]), arch]).unwrap();
    assert_closed(&door, &"door");
    assert_watertight(&cook(&door, &CookOptions::default(), &Here).unwrap());

    // Enough triangles for several levels.
    let ball = spec(BlockShape::Sphere { sides: 64 }, [2.0; 3]).mesh();
    let hollow = combine(&ball, &[cut("door", [0.7, 1.0, 4.0], [0.0, -0.3, 0.0])]).unwrap();
    assert_closed(&hollow, &"ball");
    assert_watertight(&cook(&hollow, &CookOptions::default(), &Here).unwrap());
}

/// Such an edge has four triangles, and no thickness between them.
#[test]
fn blocks_that_touch_along_an_edge_still_cook() {
    let block = spec(BlockShape::Box, [1.0; 3]).mesh();
    let mesh = combine(&block, &[operand("b", CsgOperation::Union, [1.0; 3], [1.0, 1.0, 0.0])]).unwrap();
    assert_eq!(assert_closed(&mesh, &"edge"), 1);
    assert_volume(&mesh, 2.0);
    assert_watertight(&cook(&mesh, &CookOptions::default(), &Here).unwrap());
}

#[test]
fn operands_apply_in_order() {
    let block = spec(BlockShape::Box, [2.0; 3]).mesh();
    let hole = cut("hole", [1.0, 1.0, 4.0], [0.0; 3]);
    let plug = operand("plug", CsgOperation::Union, [1.0, 1.0, 1.0], [0.0; 3]);
    let filled = combine(&block, &[hole.clone(), plug.clone()]).unwrap();
    let open = combine(&block, &[plug, hole]).unwrap();
    assert_volume(&filled, 7.0);
    assert_volume(&open, 6.0);
}

/// A step of several operands at once gives what one after the other gives.
#[test]
fn windows_can_be_cut_together_or_one_by_one() {
    let wall = spec(BlockShape::Box, [20.0, 3.0, 0.25]).mesh();
    let windows: Vec<_> = (0..20).map(|i| cut("w", [0.5, 1.0, 1.0], [i as f32 - 9.5, 0.0, 0.0])).collect();
    let together = combine(&wall, &windows).unwrap();
    let single = windows.iter().fold(wall, |wall, window| combine(&wall, std::slice::from_ref(window)).unwrap());
    assert_closed(&together, &"windows");
    assert_volume(&together, 20.0 * 3.0 * 0.25 - 20.0 * 0.5 * 0.25);
    assert_volume(&single, volume(&together));
}

#[test]
fn a_cut_face_looks_into_the_hole_and_keeps_its_material() {
    let mut block = BlockTree::new(spec(BlockShape::Box, [2.0; 3]), "Plaster");
    let part = |name: &str, operation, size, at: [f32; 3], slot: &str| BlockPart {
        name: name.into(),
        operation,
        transform: Affine3A::from_translation(Vec3::from_array(at)),
        block: BlockTree::new(spec(BlockShape::Box, size), slot),
    };
    block.parts.push(part("hole", CsgOperation::Subtract, [1.0, 1.0, 4.0], [0.0; 3], "Brick"));
    let mesh = block.mesh().unwrap();
    assert_eq!(mesh.slots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Plaster", "Brick"]);
    let mut inside = 0;
    for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
        let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
        let (middle, flat) = ((a + b + c) / 3.0, (b - a).cross(c - a).normalize());
        let in_hole = middle.x.abs().max(middle.y.abs()) < 0.51;
        assert_eq!(*slot, u8::from(in_hole));
        inside += u32::from(in_hole);
        for v in corners {
            assert!(mesh.normals[*v as usize].abs_diff_eq(flat, 1e-5));
        }
        if in_hole {
            assert!(flat.dot(middle * Vec3::new(1.0, 1.0, 0.0)) < 0.0);
        }
    }
    assert!(inside >= 8);

    // A part of the same material makes no slot of its own, and a part can be cut itself.
    let mut bar = part("bar", CsgOperation::Union, [0.5, 1.0, 0.5], [0.0; 3], "Plaster");
    bar.block.parts.push(part("notch", CsgOperation::Subtract, [0.25, 0.5, 4.0], [0.0; 3], "Brick"));
    block.parts.push(bar);
    let mesh = block.mesh().unwrap();
    assert_closed(&mesh, &"bar");
    assert_eq!(mesh.slots.len(), 2);
    assert_volume(&mesh, 6.0 + 0.25 - 0.0625);
}

/// The seam between two materials in one plane stays where it is when a door is cut across it, and so do the UVs.
#[test]
fn a_cut_across_a_flush_seam_smears_nothing() {
    let wall = spec(BlockShape::Box, [4.0, 1.0, 0.25]).mesh();
    let mut upper = operand("upper", CsgOperation::Union, [4.0, 1.0, 0.25], [0.0, 1.0, 0.0]);
    upper.mesh.slots[0].name = "Brick".into();
    let uv_in = |mesh: &TriMesh, normal: Vec3, p: Vec3| {
        let corners = mesh.indices.iter().find(|t| mesh.normals[t[0] as usize].dot(normal) > 0.999).unwrap();
        let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
        let [ua, ub, uc] = corners.map(|v| mesh.uvs[v as usize]);
        let area = (b - a).cross(c - a);
        let of_b = (p - a).cross(c - a).dot(area) / area.length_squared();
        let of_c = (b - a).cross(p - a).dot(area) / area.length_squared();
        ua + (ub - ua) * of_b + (uc - ua) * of_c
    };
    let operands = [
        upper.clone(),
        cut("door", [1.0, 1.25, 1.0], [0.3, 0.375, 0.0]),
        cut("slot", [0.25, 0.5, 1.0], [-1.2, 0.5, 0.0]),
    ];
    let mesh = combine(&wall, &operands).unwrap();
    assert_closed(&mesh, &"seam");
    assert!((volume(&mesh) - 0.25 * (8.0 - 1.25 - 0.125)).abs() < 1e-6);
    let mut area = [0.0; 2];
    for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
        let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
        let flat = (b - a).cross(c - a);
        if flat.normalize().z.abs() < 0.99 {
            continue;
        }
        let is_upper = (a.y + b.y + c.y) / 3.0 > 0.5;
        assert_eq!(mesh.slots[usize::from(*slot)].name == "Brick", is_upper, "{a} {b} {c}");
        assert!([a, b, c].iter().all(|p| if is_upper { p.y >= 0.5 } else { p.y <= 0.5 }), "{a} {b} {c}");
        area[usize::from(is_upper)] += flat.length() / 2.0;
        for (v, p) in corners.iter().zip([a, b, c]) {
            let (source, local) = if is_upper { (&upper.mesh, p - Vec3::Y) } else { (&wall, p) };
            let uv = uv_in(source, flat.normalize(), local);
            assert!(mesh.uvs[*v as usize].abs_diff_eq(uv, 1e-4), "{p}: {} and not {uv}", mesh.uvs[*v as usize]);
        }
    }
    // Both faces, without the door's 0.75 + 0.5 and the slot's 0.0625 + 0.0625 m².
    assert!((area[0] - 2.0 * (4.0 - 0.75 - 0.0625)).abs() < 1e-4, "{area:?}");
    assert!((area[1] - 2.0 * (4.0 - 0.5 - 0.0625)).abs() < 1e-4, "{area:?}");
}

#[test]
fn a_mirrored_or_stretched_operand_stays_right_side_out() {
    let block = spec(BlockShape::Box, [4.0; 3]).mesh();
    let mut wedge = CsgOperand {
        name: "wedge".into(),
        operation: CsgOperation::Union,
        mesh: spec(BlockShape::Wedge, [1.0; 3]).mesh(),
        transform: Affine3A::from_scale_rotation_translation(Vec3::new(-2.0, 1.0, 1.0), Quat::IDENTITY, Vec3::Y * 2.5),
    };
    let mesh = combine(&block, std::slice::from_ref(&wedge)).unwrap();
    assert_closed(&mesh, &"mirrored");
    assert!((volume(&mesh) - 65.0).abs() < 1e-6);
    for corners in &mesh.indices {
        let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
        let flat = (b - a).cross(c - a).normalize();
        assert!(corners.iter().all(|v| mesh.normals[*v as usize].dot(flat) > 0.999));
    }
    wedge.transform = Affine3A::from_scale(Vec3::new(1.0, 0.0, 1.0));
    let name = || "wedge".to_owned();
    assert_eq!(combine(&block, std::slice::from_ref(&wedge)), Err(CsgError::Flat { operand: name() }));
    wedge.transform = Affine3A::from_translation(Vec3::new(f32::NAN, 0.0, 0.0));
    assert_eq!(combine(&block, &[wedge]), Err(CsgError::Flat { operand: name() }));
}

#[test]
fn a_problem_names_its_operand() {
    let block = spec(BlockShape::Box, [2.0; 3]).mesh();
    let fine = cut("fine", [0.5; 3], [1.0; 3]);
    let everything = cut("everything", [3.0; 3], [0.0; 3]);
    let problem = combine(&block, &[fine.clone(), everything]).unwrap_err();
    assert_eq!(problem, CsgError::NothingLeft { operand: "everything".into() });
    assert_eq!(problem.to_string(), "everything: nothing is left after it is cut out");

    let mut open = cut("open", [0.5; 3], [-1.0; 3]);
    open.mesh.indices.pop();
    open.mesh.triangle_slots.pop();
    // Both are in one step.
    assert_eq!(combine(&block, &[fine, open]), Err(CsgError::Open { operand: "open".into() }));

    let mut tree = BlockTree::new(spec(BlockShape::Box, [2.0; 3]), "");
    let bad = BlockTree::new(spec(BlockShape::Cylinder { sides: 1 }, [1.0; 3]), "");
    let transform = Affine3A::IDENTITY;
    tree.parts.push(BlockPart { name: "pipe".into(), operation: CsgOperation::Union, transform, block: bad });
    assert!(tree.mesh().unwrap_err().to_string().starts_with("pipe: 1 sides"));
}

/// The name of a cooked mesh is made from its numbers.
#[test]
fn the_same_cut_gives_the_same_bits() {
    pairs(900_000, 30, |i, a, b| assert_eq!(combine(a, std::slice::from_ref(&b)), combine(a, &[b]), "pair {i}"));
}

/// `cargo test -p horizon-blockout3d --release -- --ignored --nocapture speed`
#[test]
#[ignore = "a measurement"]
fn speed_of_a_cut() {
    let wall = spec(BlockShape::Box, [20.0, 3.0, 0.25]).mesh();
    let windows: Vec<_> = (0..20).map(|i| cut("w", [0.5, 1.0, 1.0], [i as f32 - 9.5, 0.0, 0.0])).collect();
    let ball = spec(BlockShape::Sphere { sides: 64 }, [1.0; 3]).mesh();
    let balls = [CsgOperand { mesh: ball.clone(), ..cut("ball", [1.0; 3], [0.3, 0.2, 0.1]) }];
    let overlapping: Vec<_> = (0..20).map(|i| cut("w", [1.5, 1.0, 1.0], [i as f32 - 9.5, 0.0, 0.0])).collect();
    let cases = [
        ("one opening", &wall, &windows[..1]),
        ("20 openings", &wall, &windows[..]),
        ("20 openings that overlap", &wall, &overlapping[..]),
        ("two spheres of 64 sides", &ball, &balls[..]),
    ];
    for (what, base, operands) in cases {
        let mut times: Vec<_> = (0..200)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(combine(base, operands).unwrap());
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{what}: median {:.3} ms, slowest {:.3} ms", times[100], times[199]);
    }
}
