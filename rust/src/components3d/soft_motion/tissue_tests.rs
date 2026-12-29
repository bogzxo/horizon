//! The soft parts of a body, measured on gray mannequins.

use std::collections::HashMap;

use glam::{Affine3A, IVec3, Vec3};

use super::mannequin::{BUILDS, Build, Wears, in_place_of, mannequin, volume};
use super::regions::soften;
use super::tests::{Stage, TICK, rig};
use super::tissue::swing;
use super::*;
use crate::assets3d::AssetPath;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::rig::{SoftPart, SoftRegion};
use crate::rig3d::RigFile;
use crate::scene::{Spatial, Transform3D};

/// Metres between the vertices of a mannequin here.
const CELL: f32 = 0.016;

fn somebody(is_woman: bool, build: Build, wears: Wears) -> TriMesh {
    let mut mesh = mannequin(&rig(), is_woman, build, wears, CELL);
    assert_eq!(mesh.validate(), Ok(()));
    soften(&mut mesh, &RigFile::default());
    mesh
}

fn stage(mesh: &TriMesh, clip: &str, soft: SoftMotion3D) -> Stage {
    let mut stage = Stage::of(mesh.rig.clone().unwrap(), clip);
    stage.world.add(stage.figure, soft);
    stage
}

/// Only what is soft moves.
fn still() -> SoftMotion3D {
    SoftMotion3D { follow: 0.0, breathing: 0.0, weight_shift: 0.0, ..Default::default() }
}

fn bones(stage: &Stage, alpha: f32) -> Vec<Affine3A> {
    let (mut made, mut bones) = (Poses::default(), vec![]);
    let animator = stage.world.get::<Animator3D>(stage.figure).unwrap();
    animator.pose(&stage.rig, alpha, &mut made);
    animator.bones(&stage.rig, alpha, &made, &mut bones);
    bones
}

/// The vertices of a mesh in a pose, as the card has them.
fn skinned(mesh: &TriMesh, bones: &[Affine3A]) -> Vec<Vec3> {
    let place = |(at, own): (&Vec3, &crate::render3d::nanite::mesh3d::rig::Influence)| {
        let parts = own.bones.iter().zip(own.weights).filter(|(_, weight)| *weight > 0);
        parts.map(|(bone, weight)| bones[usize::from(*bone)].transform_point3(*at) * (f32::from(weight) / 255.0)).sum()
    };
    mesh.positions.iter().zip(&mesh.influences).map(place).collect()
}

fn shakes(stage: &Stage) -> Vec<f32> {
    stage.world.get::<Animator3D>(stage.figure).unwrap().soft().unwrap().tissue.far(1.0)
}

fn limits(stage: &Stage, own: &SoftMotion3D) -> Vec<f32> {
    let asked = Asked::of(&stage.world, stage.figure).unwrap().0;
    let body = &stage.rig.soft;
    body.regions.iter().map(|region| swing(body, region, own, &asked, 1.0, 0.0).map_or(0.0, |swing| swing.limit)).collect()
}

fn find(stage: &Stage, part: SoftPart) -> usize {
    stage.rig.soft.regions.iter().position(|region| region.part == part).unwrap()
}

#[test]
fn every_body_has_its_soft_parts_and_looks_as_before() {
    let (mut waists, mut chests) = (HashMap::new(), vec![]);
    for is_woman in [false, true] {
        for build in BUILDS {
            let plain = mannequin(&rig(), is_woman, build, Wears::Nothing, CELL);
            let mut mesh = plain.clone();
            soften(&mut mesh, &RigFile::default());
            let (own, soft) = (mesh.rig.clone().unwrap(), &mesh.rig.as_ref().unwrap().soft);
            let count = |part: SoftPart| soft.regions.iter().filter(|region| region.part == part).count();
            let said: Vec<_> = soft.regions.iter().map(|region: &SoftRegion| (region.part, (region.full * 100.0) as i32, region.bones.len())).collect();
            println!("woman {is_woman} {build:?}: tall {:.3}, waist {:.3}, {said:?}", soft.tall, soft.waist / soft.tall);
            for (part, wanted) in [(SoftPart::Chest, 2), (SoftPart::Belly, 1), (SoftPart::Buttocks, 2), (SoftPart::Thigh, 2), (SoftPart::Calf, 2), (SoftPart::UpperArm, 2)] {
                assert_eq!(count(part), wanted, "{is_woman} {build:?} {part:?}");
            }
            let chest = soft.regions.iter().find(|region| region.part == SoftPart::Chest).unwrap().full;
            chests.push((is_woman, build, chest));
            waists.insert((is_woman, build as u8), soft.waist / soft.tall);
            assert!(own.is_sound() && own.bones.len() <= 256);
            // Each vertex has the weight it had, and for the same joints.
            for (now, before) in mesh.influences.iter().zip(&plain.influences) {
                let by_joint = |own: &crate::render3d::nanite::mesh3d::rig::Influence, rig: &Rig| {
                    let mut sums = std::collections::BTreeMap::new();
                    for (bone, weight) in own.bones.iter().zip(own.weights).filter(|(_, weight)| *weight > 0) {
                        *sums.entry(rig.bones[usize::from(*bone)].joint).or_insert(0u32) += u32::from(weight);
                    }
                    sums
                };
                assert_eq!(by_joint(now, &own), by_joint(before, plain.rig.as_ref().unwrap()));
            }
            // Without any of it each soft bone does the very same as the one beside it.
            let mut stage = stage(&mesh, "Swing", SoftMotion3D { amount: 0.0, ..Default::default() });
            stage.moves(Vec3::X * 3.0, 1.0, 20, |_| {});
            let bones = bones(&stage, 0.4);
            for soft in soft.regions.iter().flat_map(|region| &region.bones) {
                let soft = usize::from(*soft);
                let beside = own.bones.iter().position(|bone| bone.joint == own.bones[soft].joint).unwrap();
                assert!(beside < soft && bones[beside] == bones[soft]);
            }
        }
    }
    for (is_woman, build, chest) in chests {
        let is_right = match build {
            Build::Slim => is_woman || chest < 0.3,
            Build::Heavy => chest > 0.4,
            // Their bellies hide some of it.
            Build::Older => if is_woman { chest > 0.2 } else { chest < 0.45 },
            Build::Muscular => is_woman == (chest > 0.35),
        };
        assert!(is_right, "{is_woman} {build:?} {chest}");
    }
    for is_woman in [false, true] {
        let waist = |build: Build| waists[&(is_woman, build as u8)];
        assert!(waist(Build::Slim) < waist(Build::Older) && waist(Build::Older) < waist(Build::Heavy));
    }
}

#[test]
fn soft_parts_stay_within_their_limits_and_the_body_as_large_as_it_is() {
    for (is_woman, build) in [(true, Build::Heavy), (false, Build::Muscular), (true, Build::Slim)] {
        let mesh = somebody(is_woman, build, Wears::Nothing);
        let stiff = |stage: &Stage| {
            let mut made = Poses::default();
            stage.world.get::<Animator3D>(stage.figure).unwrap().pose(&stage.rig, 1.0, &mut made);
            stage.rig.bones_of(&made.places)
        };
        let mut stage = stage(&mesh, "Swing", still());
        let limits = limits(&stage, &still());
        let (mut most, mut changes) = (vec![0.0f32; limits.len()], 0.0f64);
        let mut tick = 0;
        for way in [Vec3::NEG_Z * 6.0, Vec3::X * 6.0, Vec3::Y * 5.0, Vec3::ZERO, Vec3::NEG_Y * 8.0, Vec3::ZERO] {
            stage.moves(way, 4.0, 25, |stage| {
                for ((most, far), limit) in most.iter_mut().zip(shakes(stage)).zip(&limits) {
                    assert!(far <= limit + 1.0e-6, "{far} {limit}");
                    *most = most.max(far);
                }
                tick += 1;
                if tick % 5 == 0 {
                    let [now, was] = [bones(stage, 1.0), stiff(stage)].map(|bones| volume(&skinned(&mesh, &bones), &mesh.indices));
                    changes = changes.max((now / was - 1.0).abs());
                }
            });
        }
        let said: Vec<String> = stage.rig.soft.regions.iter().zip(&most).zip(&limits).map(|((region, far), limit)| format!("{:?} {:.1}/{:.1}", region.part, far * 1e3, limit * 1e3)).collect();
        println!("woman {is_woman} {build:?}, mm: {}, volume by {:.2} %", said.join(", "), changes * 100.0);
        assert!(changes < 0.02, "{changes}");
        assert!(most.iter().zip(&limits).all(|(most, limit)| *most > 1.0e-3 && most <= limit), "{most:?} {limits:?}");
    }
}

#[test]
fn after_a_stop_each_part_swings_by_itself_and_comes_to_rest() {
    let mesh = somebody(true, Build::Older, Wears::Nothing);
    let mut stage = stage(&mesh, "Stand", still());
    stage.moves(Vec3::X * 3.0, 0.0, 120, |_| {});
    let parts = [SoftPart::Chest, SoftPart::Belly, SoftPart::Thigh];
    let numbers = parts.map(|part| find(&stage, part));
    let mut all: [Vec<f32>; 3] = Default::default();
    let mut far = vec![];
    stage.moves(Vec3::ZERO, 0.0, 180, |stage| {
        let soft = stage.world.get::<Animator3D>(stage.figure).unwrap().soft().unwrap();
        for (all, number) in all.iter_mut().zip(numbers) {
            all.push(soft.tissue.swings(number).x);
        }
        far.push(shakes(stage));
    });
    // An arm that hangs down is not where it was in the model, so its soft part hangs a little beside its place.
    let last = far[far.len() - 1].clone();
    let moves = |far: &Vec<f32>| far.iter().zip(&last).any(|(far, last)| (far - last).abs() > 5.0e-4);
    let rests = far.iter().rposition(moves).map_or(0, |tick| tick + 1);
    println!("at rest after {rests} ticks");
    assert!(rests <= 45, "{rests}");
    assert!(!bones(&stage, 0.5).iter().zip(bones(&stage, 1.0)).any(|(a, b)| *a != b), "still for the shadows as well");
    let asked = Asked::of(&stage.world, stage.figure).unwrap().0;
    let mut hertz = vec![];
    for (all, number) in all.iter_mut().zip(numbers) {
        let last = all[all.len() - 1];
        all.iter_mut().for_each(|at| *at -= last);
        // From one time through the middle to the next is half of a swing. Between two ticks it is on a line.
        let crossings: Vec<f32> = all.windows(2).enumerate().filter(|(_, two)| two[0] * two[1] < 0.0).map(|(at, two)| at as f32 + two[0] / (two[0] - two[1])).collect();
        assert!(crossings.len() >= 2, "{number}: {all:?}");
        let is = 0.5 / ((crossings[1] - crossings[0]) * TICK);
        let spring = swing(&stage.rig.soft, &stage.rig.soft.regions[number], &still(), &asked, 1.0, 0.0).unwrap();
        let (spring, aside) = (spring.spring, spring.aside);
        let wanted = spring.hertz * aside * (1.0 - spring.damping * spring.damping).sqrt();
        println!("{:?}: {is:.2} Hz, wanted {wanted:.2}", stage.rig.soft.regions[number].part);
        assert!((is / wanted - 1.0).abs() < 0.15, "{is} {wanted}");
        hertz.push(is);
    }
    assert!((hertz[0] - hertz[2]).abs() > 1.0 && (hertz[1] - hertz[2]).abs() > 1.0, "{hertz:?}");
}

#[test]
fn a_teleport_and_a_stall_shake_nothing() {
    let mesh = somebody(true, Build::Heavy, Wears::Nothing);
    let mut stage = stage(&mesh, "Stand", still());
    stage.go_on(60);
    let rests = shakes(&stage);
    let is_still = |stage: &Stage| shakes(stage).iter().zip(&rests).all(|(far, rests)| (far - rests).abs() < 1.0e-4);
    stage.moves(Vec3::new(300.0, 20.0, -50.0) / TICK, 0.0, 1, |stage| assert!(is_still(stage)));
    stage.go_on(30);
    stage.world.fixed_update(0.5);
    stage.world.fixed_update(0.5);
    assert!(is_still(&stage));
}

#[test]
fn frames_go_from_tick_to_tick_whatever_their_rate() {
    let mesh = somebody(true, Build::Heavy, Wears::Nothing);
    let run = |rate: f32| {
        let mut stage = stage(&mesh, "Swing", SoftMotion3D::default());
        let (mut was, mut time, mut frames) = (vec![], 0.0f32, vec![]);
        stage.moves(Vec3::X * 3.0, 3.0, 60, |stage| {
            let first = bones(stage, 0.0);
            for (first, was) in first.iter().zip(&was) {
                let (first, was): (&Affine3A, &Affine3A) = (first, was);
                assert!((first.transform_point3(Vec3::Y) - was.transform_point3(Vec3::Y)).length() < 5.0e-4);
            }
            while time < 1.0 {
                frames.push(bones(stage, time)[0]);
                time += 60.0 / rate;
            }
            time -= 1.0;
            was = bones(stage, 1.0);
        });
        (frames.len(), was)
    };
    let [slow, usual, fast] = [30.0, 60.0, 144.0].map(run);
    assert!(slow.0 < usual.0 && usual.0 < fast.0);
    assert!(slow.1 == usual.1 && usual.1 == fast.1, "frames change nothing about the ticks");
}

/// A run lifts and drops the trunk by 84 mm 3.1 times a second, and a walk by 50 mm 1.9 times, as the clips of the standard figure do.
#[test]
fn a_run_shakes_a_full_chest_by_centimetres_and_a_walk_by_less() {
    let mut mesh = somebody(true, Build::Muscular, Wears::Clothes(0.012));
    let mut own = (*mesh.rig.unwrap()).clone();
    own.soft.waist = 0.0;
    let tall = own.soft.tall;
    for region in own.soft.regions.iter_mut().filter(|region| region.part == SoftPart::Chest) {
        (region.full, region.volume) = (1.0, 0.248 / 980.0 * (tall / 1.7).powi(3));
    }
    mesh.rig = Some(own.into());
    let goes = |soft: SoftMotion3D, [long, often]: [f32; 2]| {
        let mut stage = stage(&mesh, "Stand", soft);
        let (chest, buttock) = (find(&stage, SoftPart::Chest), find(&stage, SoftPart::Buttocks));
        let mut ends = [[f32::MAX, f32::MIN]; 2];
        let mut apart = 0.0f32;
        for tick in 0..150 {
            let turns = std::f32::consts::TAU * often;
            stage.moves(Vec3::Y * long * 0.5 * turns * (turns * tick as f32 * TICK).cos(), 0.0, 1, |_| {});
            let up = |number: usize| stage.world.get::<Animator3D>(stage.figure).unwrap().soft().unwrap().tissue.along(&stage.rig, number).z;
            if tick >= 60 {
                for (ends, number) in ends.iter_mut().zip([chest, buttock]) {
                    *ends = [ends[0].min(up(number)), ends[1].max(up(number))];
                }
                apart = apart.max((up(chest) - up(chest + 1)).abs());
            }
        }
        (ends.map(|[low, high]| (high - low) * 1e3), apart * 1e3)
    };
    let (run, walk) = ([0.084, 3.1], [0.050, 1.9]);
    let (runs, walks) = (goes(still(), run), goes(still(), walk));
    println!("low to high in mm, chest and buttock: run {:?}, walk {:?}, left and right apart {:.1}", runs.0, walks.0, runs.1);
    assert!((43.0..59.0).contains(&runs.0[0]) && (6.0..20.0).contains(&walks.0[0]), "{runs:?} {walks:?}");
    assert!((15.0..45.0).contains(&runs.0[1]) && runs.1 > 1.0, "{runs:?}");
    // One value of one part is enough for less or more of it, and nothing else changes.
    let chest = |amount: f32| goes(SoftMotion3D { chest: SoftRegion3D { amount, ..still().chest }, ..still() }, run).0;
    let [none, half, twice] = [0.0, 0.5, 2.0].map(chest);
    assert!(none[0] < 0.01 && half[0] < runs.0[0] * 0.6 && twice[0] > runs.0[0] * 1.6, "{none:?} {half:?} {twice:?}");
    assert!([none, half, twice].iter().all(|all| all[1] == runs.0[1]), "{none:?} {half:?} {twice:?}");
}

#[test]
fn a_body_stays_under_its_clothes() {
    // They are 12 mm away. Nearer than that and skin comes through.
    let near = [1.0, 2.0].map(clothes_come_nearer_by);
    assert!(near[0] < 0.009 && near[1] < 0.0115, "{near:?}");
}

fn clothes_come_nearer_by(amount: f32) -> f32 {
    let away = 0.012;
    let mesh = somebody(true, Build::Heavy, Wears::Clothes(away));
    let mut stage = stage(&mesh, "Swing", SoftMotion3D { amount, ..still() });
    let mut is_cloth = vec![false; mesh.positions.len()];
    for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
        corners.iter().for_each(|corner| is_cloth[*corner as usize] = *slot == 1);
    }
    let cell = |at: Vec3| (at / 0.03).floor().as_ivec3();
    let mut near: HashMap<IVec3, Vec<usize>> = HashMap::new();
    (0..mesh.positions.len()).filter(|at| is_cloth[*at]).for_each(|at| near.entry(cell(mesh.positions[at])).or_default().push(at));
    let is_soft = |at: usize| mesh.influences[at].bones.iter().zip(mesh.influences[at].weights).any(|(bone, weight)| weight > 0 && stage.rig.soft.regions.iter().any(|region| region.bones.contains(bone)));
    // Each soft place on the skin with the cloth right over it.
    let mut pairs = vec![];
    for at in (0..mesh.positions.len()).filter(|at| !is_cloth[*at] && is_soft(*at)) {
        let (place, normal) = (mesh.positions[at], mesh.normals[at]);
        let around = (0..27).filter_map(|step| near.get(&(cell(place) + IVec3::new(step % 3 - 1, step / 3 % 3 - 1, step / 9 - 1)))).flatten();
        let over = around.filter(|over| (mesh.positions[**over] - place).dot(normal) > 0.0).min_by(|a, b| {
            let far = |other: usize| (mesh.positions[other] - place).reject_from(normal).length_squared();
            far(**a).total_cmp(&far(**b))
        });
        pairs.extend(over.map(|over| (at, *over)));
    }
    assert!(pairs.len() > 500, "{}", pairs.len());
    let mut closest = (f32::MAX, 0);
    let mut tick = 0;
    for way in [Vec3::NEG_Z * 6.0, Vec3::ZERO, Vec3::Y * 5.0, Vec3::NEG_Y * 6.0, Vec3::ZERO] {
        stage.moves(way, 2.0, 24, |stage| {
            tick += 1;
            if tick % 3 != 0 {
                return;
            }
            let bones = bones(stage, 1.0);
            let mut made = Poses::default();
            stage.world.get::<Animator3D>(stage.figure).unwrap().pose(&stage.rig, 1.0, &mut made);
            let stiff = stage.rig.bones_of(&made.places);
            let (soft, stiff) = (skinned(&mesh, &bones), skinned(&mesh, &stiff));
            for (skin, cloth) in &pairs {
                let normal = (stiff[*cloth] - stiff[*skin]).normalize();
                let nearer = (soft[*cloth] - soft[*skin]).dot(normal) - (stiff[*cloth] - stiff[*skin]).length();
                closest = if nearer < closest.0 { (nearer, *skin) } else { closest };
            }
        });
    }
    let (nearer, skin) = closest;
    let part = stage.rig.soft.regions.iter().find(|region| region.bones.iter().any(|bone| mesh.influences[skin].bones.contains(bone))).unwrap().part;
    println!("amount {amount}: cloth comes {:.2} mm nearer to the skin at most, of {} mm, at {part:?}", -nearer * 1e3, away * 1e3);
    -nearer
}

#[test]
fn cover_and_sides_do_what_they_say() {
    let mesh = somebody(true, Build::Heavy, Wears::Nothing);
    let far = |own: SoftMotion3D| {
        let mut stage = stage(&mesh, "Stand", own);
        let mut most = vec![0.0f32; stage.rig.soft.regions.len()];
        for way in [Vec3::X * 5.0, Vec3::ZERO] {
            stage.moves(way, 0.0, 30, |stage| most.iter_mut().zip(shakes(stage)).for_each(|(most, far)| *most = most.max(far)));
        }
        let of = |part: SoftPart, is_left: Option<bool>| stage.rig.soft.regions.iter().position(|region| (region.part, region.is_left) == (part, is_left)).map(|at| most[at]).unwrap();
        [of(SoftPart::Belly, None), of(SoftPart::Chest, Some(true)), of(SoftPart::Chest, Some(false))]
    };
    let region = SoftRegion3D::default();
    let usual = far(still());
    assert!(usual.iter().all(|far| *far > 1.0e-3), "{usual:?}");
    let covered = far(SoftMotion3D { belly: SoftRegion3D { cover: 1.0, ..region }, chest: SoftRegion3D { cover: 0.8, ..region }, ..still() });
    assert!(covered[0] == 0.0 && covered[1] < usual[1] * 0.6 && covered[1] > 0.0, "{covered:?} {usual:?}");
    let one = far(SoftMotion3D { chest: SoftRegion3D { left: 0.0, ..still().chest }, ..still() });
    assert!(one[1] == 0.0 && one[2] == usual[2], "{one:?} {usual:?}");
    let short = far(SoftMotion3D { belly: SoftRegion3D { limit: Some(0.002), ..region }, ..still() });
    assert!(short[0] <= 0.002, "{short:?}");
}

#[test]
fn a_snapshot_has_what_is_soft_too() {
    let mesh = somebody(true, Build::Heavy, Wears::Nothing);
    let mut stage = stage(&mesh, "Swing", SoftMotion3D::default());
    stage.moves(Vec3::new(1.0, 0.0, -3.0), 1.0, 47, |_| {});
    let codecs = crate::assets2d::standard_snapshot_codecs(None).unwrap();
    let snapshot = stage.world.snapshot(&codecs).unwrap();
    let go_on = |stage: &mut Stage| {
        let mut all = vec![];
        stage.moves(Vec3::new(0.0, 0.0, -1.0), -2.0, 40, |stage| all.push(bones(stage, 0.6)));
        all
    };
    let first = go_on(&mut stage);
    stage.world.restore(&snapshot, &codecs).unwrap();
    assert!(first == go_on(&mut stage));
}

/// How long the ticks and poses of twenty take, with it and without. `cargo test --release -- --ignored twenty`.
#[test]
#[ignore = "measures time"]
fn twenty_figures_take_this_long() {
    let mesh = somebody(true, Build::Heavy, Wears::Nothing);
    let run = |amount: f32| {
        let mut stage = stage(&mesh, "Swing", SoftMotion3D { amount, ..Default::default() });
        let asset = AssetPath::new("hero.glb");
        for number in 1..20 {
            let one = stage.world.spawn("One");
            stage.world.set_spatial(one, Spatial::D3(Transform3D::at(Vec3::X * number as f32)));
            stage.world.add(one, Mesh3D { asset: asset.clone(), ..Default::default() });
            stage.world.add(one, Animator3D::new("Swing"));
            stage.world.add(one, SoftMotion3D { amount, ..Default::default() });
        }
        let ids: Vec<EntityId> = stage.world.iter().map(|(id, _)| id).collect();
        let (mut made, mut bones) = (Poses::default(), vec![]);
        let (mut ticks, mut poses) = (vec![], vec![]);
        for _ in 0..600 {
            let begins = std::time::Instant::now();
            stage.world.fixed_update(TICK);
            ticks.push(begins.elapsed().as_secs_f64() * 1e3);
            let begins = std::time::Instant::now();
            ids.iter().filter_map(|id| stage.world.get::<Animator3D>(*id)).for_each(|own| {
                own.pose(&stage.rig, 0.5, &mut made);
                own.bones(&stage.rig, 0.5, &made, &mut bones);
            });
            poses.push(begins.elapsed().as_secs_f64() * 1e3);
        }
        [ticks, poses].map(|mut all| {
            all.sort_by(f64::total_cmp);
            all[all.len() / 2]
        })
    };
    let (without, with) = (run(0.0), run(1.0));
    println!("twenty figures, median ms: ticks {:.4} -> {:.4}, poses {:.4} -> {:.4}", without[0], with[0], without[1], with[1]);
}

/// Writes the mannequins for the films, with the skeleton and the clips of the model in `HORIZON_MANNEQUIN_FROM`, into the folder
/// `HORIZON_MANNEQUIN_TO`.
#[test]
#[ignore = "writes files"]
fn writes_the_mannequins() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is missing"));
    let (from, to) = (var("HORIZON_MANNEQUIN_FROM"), var("HORIZON_MANNEQUIN_TO"));
    let glb = std::fs::read(&from).unwrap();
    let files = crate::render3d::nanite::mesh3d::import::FolderFiles::new(".").unwrap();
    let model = crate::render3d::nanite::mesh3d::import::import("figure.glb", &glb, &files).unwrap();
    let (mesh, _) = crate::assets3d::flatten(&model).unwrap();
    let own = mesh.rig.unwrap();
    let write = |name: String, mesh: &TriMesh| {
        let bytes = in_place_of(&glb, mesh, &[[0.5; 3], [0.09, 0.13, 0.2]]);
        println!("{name}: {} vertices", mesh.positions.len());
        std::fs::write(std::path::Path::new(&to).join(format!("{name}.glb")), bytes).unwrap();
    };
    for is_woman in [false, true] {
        for build in BUILDS {
            let name = format!("{}_{}", if is_woman { "woman" } else { "man" }, format!("{build:?}").to_lowercase());
            write(name.clone(), &mannequin(&own, is_woman, build, Wears::Nothing, 0.008));
            for (what, away) in [("tight", 0.006), ("loose", 0.025)] {
                write(format!("{name}_{what}"), &mannequin(&own, is_woman, build, Wears::Clothes(away), 0.008));
            }
        }
    }
}

/// Prints how far, how fast and how suddenly the soft parts of the model in `HORIZON_MANNEQUIN_FROM` move beside their bones, for
/// the table with what was measured on people: at 5 and at 10 km/h, with less and more support.
#[test]
#[ignore = "needs a model"]
fn beside_what_was_measured() {
    let glb = std::fs::read(std::env::var("HORIZON_MANNEQUIN_FROM").expect("HORIZON_MANNEQUIN_FROM is missing")).unwrap();
    let files = crate::render3d::nanite::mesh3d::import::FolderFiles::new(".").unwrap();
    let model = crate::render3d::nanite::mesh3d::import::import("figure.glb", &glb, &files).unwrap();
    let (mut mesh, _) = crate::assets3d::flatten(&model).unwrap();
    soften(&mut mesh, &RigFile::default());
    let soft = &mesh.rig.as_ref().unwrap().soft;
    println!("tall {:.3}, waist {:.3}", soft.tall, soft.waist / soft.tall);
    for region in &soft.regions {
        println!("{:?} left {:?}: full {:.2}, {:.3} kg", region.part, region.is_left, region.full, region.volume * 980.0);
    }
    for (what, cover, amount) in [("no support", 0.0, 1.0), ("everyday bra, the usual", 0.5, 1.0), ("sports bra", 0.63, 1.0), ("the usual, amount 2", 0.5, 2.0)] {
        let own = SoftMotion3D { amount, chest: SoftRegion3D { cover, ..Default::default() }, ..Default::default() };
        for (clip, fast) in [("walk", 1.39), ("run", 2.78)] {
            let mut stage = stage(&mesh, clip, own);
            let front = stage.world.world_matrix(stage.figure).unwrap().transform_vector3(Anatomy::of(&stage.rig).front);
            let count = stage.rig.soft.regions.len();
            let mut all = vec![vec![]; count];
            let mut each = |stage: &Stage| {
                let tissue = &stage.world.get::<Animator3D>(stage.figure).unwrap().soft().unwrap().tissue;
                (0..count).for_each(|number| all[number].push(tissue.along(&stage.rig, number) * 1e3));
            };
            stage.moves(front * fast, 0.0, 180, |_| {});
            stage.moves(front * fast, 0.0, 240, &mut each);
            stage.world.get_mut::<Animator3D>(stage.figure).unwrap().play("idle", 0.15);
            stage.moves(Vec3::ZERO, 0.0, 180, &mut each);
            for (region, all) in stage.rig.soft.regions.iter().zip(&all).filter(|(region, _)| region.is_left != Some(false)) {
                let (goes, stops) = all.split_at(240);
                let low = goes.iter().copied().fold(Vec3::MAX, Vec3::min);
                let far = goes.iter().copied().fold(Vec3::MIN, Vec3::max) - low;
                let fast: Vec<f32> = goes.windows(2).map(|two| (two[1].z - two[0].z) / TICK / 1e3).collect();
                let most = |all: &mut dyn Iterator<Item = f32>| all.fold(0.0f32, |most, by| most.max(by.abs()));
                let sudden = most(&mut fast.windows(2).map(|two| (two[1] - two[0]) / TICK));
                let last = stops[stops.len() - 1];
                let rests = stops.iter().rposition(|at| at.distance(last) > 1.0).map_or(0, |at| at + 1);
                println!(
                    "{what}, {clip}, {:?}: out {:.0}, aside {:.0}, up {:.0} mm, {:.2} m/s, {sudden:.1} m/s2, at rest after {:.2} s",
                    region.part, far.x, far.y, far.z, most(&mut fast.iter().copied()), rests as f32 * TICK
                );
            }
        }
    }
}

/// Blue where nothing moves, over green and yellow to red at `limit` metres.
fn heat(far: f32, limit: f32) -> Vec3 {
    const STEPS: [Vec3; 5] =
        [Vec3::new(0.16, 0.22, 0.5), Vec3::new(0.1, 0.55, 0.75), Vec3::new(0.25, 0.75, 0.35), Vec3::new(0.95, 0.85, 0.2), Vec3::new(0.85, 0.12, 0.1)];
    let at = (far / limit).clamp(0.0, 1.0) * 4.0;
    let step = (at as usize).min(3);
    STEPS[step].lerp(STEPS[step + 1], at - step as f32)
}

/// Draws a body without any perspective into a part of a frame, 1.25 m wide and as far from its floor as it is.
fn draws(frame: &mut image::RgbImage, column: u32, wide: u32, right: Vec3, places: &[Vec3], triangles: &[[u32; 3]], color: impl Fn(usize) -> Vec3) {
    let tall = frame.height();
    let scale = wide as f32 / 1.25;
    let toward = right.cross(Vec3::Y);
    let on = |at: Vec3| Vec3::new(wide as f32 * 0.5 + at.dot(right) * scale, tall as f32 * 0.94 - at.y * scale, at.dot(toward));
    let mut depth = vec![f32::MIN; (wide * tall) as usize];
    for corners in triangles {
        let corners = corners.map(|corner| corner as usize);
        let [a, b, c] = corners.map(|corner| on(places[corner]));
        let normal = (places[corners[1]] - places[corners[0]]).cross(places[corners[2]] - places[corners[0]]).normalize_or(Vec3::Y);
        let light = 0.35 + 0.65 * normal.dot((toward + Vec3::Y * 0.8 + right * 0.4).normalize()).abs();
        let area = (b - a).truncate().perp_dot((c - a).truncate());
        if area.abs() < 1.0e-6 {
            continue;
        }
        let (low, high) = (a.min(b).min(c).floor(), a.max(b).max(c).ceil());
        for y in low.y.max(0.0) as u32..(high.y.max(0.0) as u32 + 1).min(tall) {
            for x in low.x.max(0.0) as u32..(high.x.max(0.0) as u32 + 1).min(wide) {
                let at = glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let one = (b.truncate() - at).perp_dot(c.truncate() - at) / area;
                let two = (c.truncate() - at).perp_dot(a.truncate() - at) / area;
                let three = 1.0 - one - two;
                if one < 0.0 || two < 0.0 || three < 0.0 {
                    continue;
                }
                let far = a.z * one + b.z * two + c.z * three;
                let own = &mut depth[(y * wide + x) as usize];
                if far <= *own {
                    continue;
                }
                *own = far;
                let color = color(corners[0]) * one + color(corners[1]) * two + color(corners[2]) * three;
                let color = (color * light).clamp(Vec3::ZERO, Vec3::ONE).powf(1.0 / 2.2) * 255.0;
                frame.put_pixel(column + x, y, image::Rgb([color.x as u8, color.y as u8, color.z as u8]));
            }
        }
    }
}

/// Films a mannequin in gray without soft motion, in gray with it, and in the colors of how far each place is from where the clips
/// have it, from the front and from the side. For `HORIZON_MANNEQUIN_FROM` and `HORIZON_MANNEQUIN_TO`, with `HORIZON_MANNEQUIN` such
/// as `woman_heavy`.
#[test]
#[ignore = "writes files"]
fn films_how_far_a_mannequin_gives_way() {
    const WIDE: u32 = 320;
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is missing"));
    let who = var("HORIZON_MANNEQUIN");
    let glb = std::fs::read(var("HORIZON_MANNEQUIN_FROM")).unwrap();
    let folder = std::path::PathBuf::from(var("HORIZON_MANNEQUIN_TO")).join(&who);
    std::fs::create_dir_all(&folder).unwrap();
    let files = crate::render3d::nanite::mesh3d::import::FolderFiles::new(".").unwrap();
    let model = crate::render3d::nanite::mesh3d::import::import("figure.glb", &glb, &files).unwrap();
    let own = crate::assets3d::flatten(&model).unwrap().0.rig.unwrap();
    let build = BUILDS.into_iter().find(|build| who.ends_with(&format!("{build:?}").to_lowercase())).unwrap();
    let mut mesh = mannequin(&own, who.starts_with("woman"), build, Wears::Nothing, 0.012);
    soften(&mut mesh, &RigFile::default());
    // Only the shape without the soft parts is compared, so all else is off.
    let own = still();
    let mut stage = stage(&mesh, "idle", own);
    let most = 0.06;
    println!("{who}: red is {:.1} mm", most * 1e3);
    let front = Anatomy::of(&stage.rig).front;
    let mut number = 0;
    let takes: [(&str, f32, f32, usize); 6] = [("idle", 0.0, 0.0, 60), ("walk", 1.5, 0.0, 120), ("run", 4.5, 0.0, 120), ("idle", 0.0, 0.0, 60), ("run", 4.5, 2.0, 90), ("idle", 0.0, 0.0, 60)];
    for (clip, fast, turns, ticks) in takes {
        stage.world.get_mut::<Animator3D>(stage.figure).unwrap().play(clip, 0.2);
        for _ in 0..ticks {
            let looks = stage.world.world_matrix(stage.figure).unwrap().transform_vector3(front);
            stage.moves(looks * fast, turns, 1, |_| {});
            number += 1;
            if number % 2 == 0 {
                continue;
            }
            let mut made = Poses::default();
            stage.world.get::<Animator3D>(stage.figure).unwrap().pose(&stage.rig, 1.0, &mut made);
            let (stiff, soft) = (skinned(&mesh, &stage.rig.bones_of(&made.places)), skinned(&mesh, &bones(&stage, 1.0)));
            let far: Vec<f32> = stiff.iter().zip(&soft).map(|(a, b)| a.distance(*b)).collect();
            let mut frame = image::RgbImage::from_pixel(WIDE * 6, 520, image::Rgb([28, 29, 32]));
            for (view, right) in [front.cross(Vec3::Y) * -1.0, front].into_iter().enumerate() {
                let gray = |_: usize| Vec3::splat(0.42);
                let column = |at: usize| (view * 3 + at) as u32 * WIDE;
                draws(&mut frame, column(0), WIDE, right, &stiff, &mesh.indices, gray);
                draws(&mut frame, column(1), WIDE, right, &soft, &mesh.indices, gray);
                draws(&mut frame, column(2), WIDE, right, &soft, &mesh.indices, |at| heat(far[at], most));
            }
            frame.save(folder.join(format!("frame_{:05}.png", number / 2))).unwrap();
        }
    }
}
