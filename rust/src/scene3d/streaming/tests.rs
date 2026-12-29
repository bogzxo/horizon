use super::*;

fn example(trees: u64, side: i32) -> Streaming3D {
    population(trees, side, 0)
}

fn population(trees: u64, side: i32, bushes: u64) -> Streaming3D {
    biome(trees, side, bushes).streaming().unwrap()
}

fn biome(trees: u64, side: i32, bushes: u64) -> Biome {
    Biome {
        cover: Default::default(),
        names: vec!["terrain".into(), "tree".into(), "stand".into(), "canopy".into()],
        seed: 73,
        side,
        trees,
        groups: vec![PlantGroup {
            habitat: Default::default(),
            template: Some(2),
            members: (0..10)
                .map(|i| Member {
                    template: 1,
                    offset: [i as f32 - 4.5, 0.0, 0.5],
                    yaw: 0.4,
                    scale: 1.0,
                    crown: CrownProfile { heights: vec![], radius: 2.0, height: 8.0, pointed: false, color: [0.05, 0.08, 0.03] },
                })
                .collect(),
        }],
        canopy: 3,
        terrain: 0,
        shrubs: vec![Shrub { template: 3, proxy: 3, height: 2.0, moisture: 0.5 }],
        bushes,
    }
}

mod landscape;

#[test]
fn stands_may_differ_in_size_and_need_no_merged_model() {
    let mut b = biome(5_000, 12, 0);
    let mut pair = b.groups[0].clone();
    pair.members.truncate(2);
    // One is chosen by its share of conifers, so both occur.
    pair.members.iter_mut().for_each(|m| m.crown.pointed = true);
    pair.template = None;
    b.groups.push(pair);
    let source = b.streaming().unwrap().source;
    let (mut places, mut seen, mut merged, mut loose) = (0, 0, 0, 0);
    for x in -6..6 {
        for z in -6..6 {
            let key = Node { x, z, level: 0 };
            let trees = |cell: &Cell| cell.plants.iter().filter(|p| p.template == 1).count() as u64;
            let near = source.load(key, Detail::Trees);
            let mid = source.load(key, Detail::Groups);
            assert_eq!(near.trees, mid.trees);
            assert_eq!(near.trees, source.load(key, Detail::Canopy).trees, "a cell has one number in every ring");
            places += near.trees;
            seen += trees(&near);
            merged += mid.plants.iter().filter(|p| p.template == 2).count() as u64;
            loose += trees(&mid);
        }
    }
    assert_eq!((places, source.count()), (5_000, 5_000));
    assert!(merged > 0 && loose > 0, "{merged} stands of ten in one mesh, {loose} trees of the others");
    assert_eq!(seen, merged * 10 + loose, "every tree near by is in the ring behind as well");
    assert_eq!(places, (merged + loose / 2) * 10);
}

/// The plants are counted once, while the first cell has the count locked. A thread that took another cell meanwhile would wait for itself.
#[test]
fn a_thread_that_counts_the_plants_takes_no_other_cell() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    thread_local!(static COUNTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let taken = AtomicUsize::new(0);
    for _ in 0..30 {
        let source = population(5_000, 12, 700).source;
        // They come from outside the pool, so a thread first helps others with their parts and then takes the next one.
        pool.in_place_scope(|scope| {
            for i in 0..200 {
                let (source, taken) = (&source, &taken);
                scope.spawn(move |_| {
                    taken.fetch_add(usize::from(COUNTS.get()), Ordering::Relaxed);
                    if i == 20 {
                        COUNTS.set(true);
                        source.population(Node { x: 0, z: 0, level: 0 });
                        COUNTS.set(false);
                    } else {
                        let begun = Instant::now();
                        while begun.elapsed() < Duration::from_micros(50) {
                            std::hint::spin_loop();
                        }
                    }
                });
            }
        });
    }
    assert_eq!(taken.into_inner(), 0, "cells taken while counting");
}

#[test]
fn water_is_known_before_loading_the_first_cell() {
    assert!(!example(5_000, 12).source.has_water());
    assert!(example(5_000, 16).source.has_water());
}

#[test]
fn a_reloaded_cell_has_the_same_plants_and_ground() {
    let config = example(100_000, 12);
    let key = Node { x: -1, z: 0, level: 0 };
    let first = config.source.load(key, Detail::Trees);
    let groups = config.source.load(key, Detail::Groups);
    assert_eq!(first.plants.len() as u64, first.trees);
    assert_eq!(first.plants.len(), groups.plants.len() * 10);
    assert!(first.tile.is_some() && groups.tile.is_some());
    drop(groups);
    let again = config.source.load(key, Detail::Trees);
    assert_eq!(first.plants, again.plants);
    assert_eq!(first.tile, again.tile);
    assert_eq!(first.trees, again.trees);
    let world = World::new(12, 73);
    for tree in first.plants {
        let p = tree.transform.translation;
        let (height, _) = world.surface(Vec2::new(p.x, p.z), Detail::Trees);
        assert!((height - p.y).abs() < 0.0001);
    }
}

#[test]
fn stand_counts_leave_the_bush_sequence_unchanged() {
    let sparse = population(5_000, 8, 4_000);
    let dense = population(100_000, 8, 4_000);
    let mut counted = 0;
    let mut changed = false;
    for x in -2..=2 {
        let key = Node { x, z: 0, level: 0 };
        let bushes = |world: &Streaming3D| {
            let cell = world.source.load(key, Detail::Trees);
            (cell.trees, cell.plants.into_iter().filter(|p| p.template == 3).collect::<Vec<_>>())
        };
        let (a, before) = bushes(&sparse);
        let (b, after) = bushes(&dense);
        changed |= a != b;
        counted += before.len();
        assert_eq!(before, after);
    }
    assert!(changed && counted > 0);
}

#[test]
fn bushes_keep_their_size_and_location_when_a_cell_switches_to_proxies() {
    let config = population(5_000, 8, 4_000);
    let mut counted = 0;
    for z in -4..4 {
        for x in -4..4 {
            let key = Node { x, z, level: 0 };
            let near = config.source.load(key, Detail::Trees);
            let mid = config.source.load(key, Detail::Groups);
            let near = near.plants.iter().filter(|p| p.template == 3);
            let mid = mid.plants.iter().filter(|p| p.template == 3);
            for (a, b) in near.zip(mid) {
                counted += 1;
                assert_eq!(a.tint, b.tint);
                assert_eq!(a.transform.matrix3, b.transform.matrix3);
                assert_eq!(a.transform.translation.x, b.transform.translation.x);
                assert_eq!(a.transform.translation.z, b.transform.translation.z);
                assert!((1.0..=4.0).contains(&(a.transform.matrix3.y_axis.y * 2.0)));
            }
        }
    }
    assert_eq!(counted, 4_000);
}

#[test]
fn each_stand_changes_once_as_the_canopy_takes_over() {
    let config = population(100_000, 8, 4_000);
    let key = Node { x: -1, z: 0, level: 0 };
    let full = config.source.load(key, Detail::Groups);
    let mut previous = full.plants;
    let mut fractions = vec![];
    for step in 0..4 {
        let cell = config.source.load(key, Detail::Crowns(step));
        assert_eq!(cell.trees, full.trees);
        assert_eq!(cell.bushes, full.bushes);
        assert_eq!(cell.plants.len() as u64 * 10 + cell.surface_trees, cell.trees);
        assert_eq!(cell.proxy.is_some(), step > 0);
        assert!(cell.tile.as_ref().unwrap().grass.is_none());
        assert!(cell.plants.iter().all(|p| previous.contains(p)));
        fractions.push(cell.surface_trees);
        previous = cell.plants;
    }
    assert!(fractions.windows(2).all(|pair| pair[1] > pair[0]));
    assert!(!previous.is_empty());
}

#[test]
fn every_placement_is_counted_once() {
    let config = population(220_000, 16, 2_200);
    let world = World::new(16, 73);
    let mut bushes = 0;
    let mut members = 0;
    for z in -8..8 {
        for x in -8..8 {
            let key = Node { x, z, level: 0 };
            let distant = config.source.load(key, Detail::Canopy);
            let detailed = config.source.load(key, Detail::Trees);
            assert!(distant.terrain.is_empty() && distant.plants.is_empty(), "a distant cell still uses a sloping plane");
            let far = &distant.tile.as_ref().unwrap().part;
            let near = &detailed.tile.as_ref().unwrap().part;
            for corner in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE] {
                let p = key.min() + corner * key.size();
                assert!((far.surface_at(p).unwrap().0 - near.surface_at(p).unwrap().0).abs() < 0.0001);
            }
            for plant in &detailed.plants {
                let p = plant.transform.translation;
                let xz = Vec2::new(p.x, p.z);
                let site = world.sample(xz);
                assert!(site.water.is_none(), "submerged plant at {xz:?}");
                if let Some((y, _)) = detailed.tile.as_ref().unwrap().part.surface_at(xz) {
                    assert!((y - p.y).abs() < 0.0002);
                }
            }
            let shrubs = detailed.plants.iter().filter(|p| p.template == 3).count() as u64;
            assert_eq!(shrubs, distant.bushes);
            assert_eq!(distant.trees + distant.bushes, detailed.plants.len() as u64);
            members += detailed.plants.len() as u64 - shrubs;
            bushes += shrubs;
        }
    }
    assert_eq!(members, config.source.count());
    assert_eq!(bushes, config.source.bushes());
}

fn apply(config: &Streaming3D, cut: &mut Cut, eye: Vec2, ahead: Vec2) {
    let plans = plan(&*config.source, &config.source.roots(), View { eye, ahead, vegetation: Vegetation::for_foliage(1.0) }, cut);
    for p in plans {
        for k in p.remove {
            assert!(cut.remove(&k).is_some());
        }
        for (k, v) in p.add {
            assert!(cut.insert(k, v).is_none());
        }
    }
    let base = (eye / CELL).floor().as_ivec2();
    for x in base.x - 5..=base.x + 5 {
        for z in base.y - 5..=base.y + 5 {
            let node = Node { x, z, level: 0 };
            if node.distance(eye) <= 64.0 {
                assert_eq!(cut.get(&node), Some(&Detail::Trees));
            }
            if node.distance(eye) <= 512.0 {
                assert!(matches!(cut.get(&node), Some(Detail::Trees | Detail::Groups)));
            }
        }
    }
}

#[test]
fn preset_changes_keep_the_ground_and_all_three_plant_levels() {
    let roots = example(10_000_000, 112).source.roots();
    let mut last = [0, 0];
    for amount in [0.35, 0.6, 1.0, 2.5] {
        let eye = Vec2::splat(64.0);
        let view = View { eye, ahead: eye, vegetation: Vegetation::for_foliage(amount) };
        let mut cut = Cut::new();
        for &root in &roots {
            select(root, view, &Cut::new(), &mut cut);
        }
        let mut counts = [0; 3];
        for (&key, &kind) in &cut {
            counts[kind.ring()] += 1;
            if key.distance(eye) <= 64.0 {
                assert_eq!(kind, Detail::Trees);
            }
        }
        assert!(counts[0] >= last[0] && counts[1] > last[1] && counts[2] > 0);
        last = [counts[0], counts[1]];
    }
}

#[test]
fn a_hundred_crossings_reuse_the_same_storage() {
    let config = example(10_000_000, 112);
    let mut cut = Cut::new();
    let mut capacity = 0;
    let mut count = 0;
    for i in 0..=100 {
        let eye = Vec2::new(if i % 2 == 0 { -45.0 } else { 45.0 }, 0.0);
        apply(&config, &mut cut, eye, eye);
        if i == 4 {
            capacity = cut.capacity();
            count = cut.len();
        }
        if i > 4 && i % 2 == 0 {
            assert_eq!(cut.len(), count);
        }
    }
    // Hash tables can accumulate tombstones. No second allocation may be required.
    assert!(cut.capacity() <= capacity.next_power_of_two());
}

#[test]
fn turning_in_flight_and_teleporting_preserves_population() {
    let config = population(100_000_000, 352, 1_000_000);
    let mut cut = Cut::new();
    for x in [0.0, 4.17, 8.34, 4.17, -10_000.0, 20_000.0] {
        let eye = Vec2::new(x, 300.0);
        apply(&config, &mut cut, eye, eye + Vec2::X * 100.0);
        let sum = cut.keys().map(|k| config.source.population(*k).0).sum::<u64>();
        assert_eq!(sum, 100_000_000);
        assert_eq!(cut.keys().map(|k| config.source.population(*k).1).sum::<u64>(), 1_000_000);
    }
}
