use super::*;
use crate::scene3d::streaming::World;

fn lake_edge(lake: &Water, p: Vec2) -> f32 {
    lake.shore_distance(p - lake.position.xz()).unwrap()
}

#[test]
fn the_lake_does_not_extend_across_a_dry_meadow() {
    let world = World::new(112, 4831);
    let p = Vec2::new(370.1, 2399.0);
    let lake = world.network.water.iter().find(|w| w.is_disc && w.position.xz().distance(p) < w.size.x * 0.5).unwrap();
    assert!(world.network.bank(p, world.seed).distance > 15.0);
    assert!(lake_edge(lake, p) > 0.5);
    assert!(lake_edge(lake, lake.position.xz()) < 0.0);
}

#[test]
fn a_dry_bend_follows_the_sloping_cross_sections() {
    let a = Stretch { middle: Vec3::new(10.0, 15.0, 0.0), along: Vec2::X, half: 27.0, ..Default::default() };
    let b = Stretch { middle: Vec3::new(42.0, 10.0, 3.0), along: Vec2::from_angle(0.28), half: 31.0, ..a };
    for i in 0..=RIVER_ACROSS {
        let bank = 2.0 * i as f32 / RIVER_ACROSS as f32 - 1.0;
        let point = |c: &Stretch| c.middle.xz() + c.along.perp() * (bank * c.half);
        let p = point(&a).lerp(point(&b), 0.75);
        assert!((strip_height(&a, &b, p).unwrap() - 11.25).abs() < 0.001);
    }
    let lip = Bank { distance: 12.0, level: 11.25, depth: 4.0, deposit: 1.0, ripple: 0.0 };
    assert!(lip.carve(-100.0) > lip.level);
}

#[test]
#[ignore = "measure water coverage on the selected map at two metre intervals"]
fn survey_all_shores() {
    use crate::scene3d::streaming::Detail;
    let side = std::env::var("GROUND_SIDE").unwrap().parse().unwrap();
    let seed = std::env::var("GROUND_SEED").unwrap().parse().unwrap();
    let world = World::new(side, seed);
    let network = &world.network;
    let mut checked = 0u64;
    let mut leaks = (0.0, Vec2::ZERO);
    let mut gaps = leaks;
    let mut high = leaks;
    let mut errors = [0u64; 2];
    for (&(x, z), &bits) in &network.surfaces {
        if x < -side / 2 || x >= side / 2 || z < -side / 2 || z >= side / 2 {
            continue;
        }
        let base = Vec2::new(x as f32, z as f32) * CELL;
        let node = Node { x, z, level: 0 };
        let water = network.cells(node);
        assert_eq!(water.len(), bits.count_ones() as usize);
        let tile = super::super::ground::survey_grid(node, Detail::Trees, |p| world.height(p));
        for j in 0..64 {
            for i in 0..64 {
                let p = base + Vec2::new(i as f32, j as f32) * 2.0 + Vec2::ONE;
                let bank = network.bank(p, seed);
                let ground = tile.surface_at(p).unwrap().0;
                let mut surface = f32::NEG_INFINITY;
                for &(id, k) in &network.nearby[&(x, z)] {
                    if bits & (1u64 << id) == 0 {
                        continue;
                    }
                    let w = &network.water[id];
                    if let Some(cuts) = &w.river {
                        let a = &cuts[k];
                        let b = &cuts[k + 1];
                        let h = Vec2::splat(a.half.max(b.half));
                        if p.cmpge(a.middle.xz().min(b.middle.xz()) - h).all()
                            && p.cmple(a.middle.xz().max(b.middle.xz()) + h).all()
                            && let Some(y) = strip_height(a, b, p)
                        {
                            surface = surface.max(y);
                        }
                    } else if p.distance(w.position.xz()) <= w.size.x * 0.5 && lake_edge(w, p) <= 0.5 {
                        surface = surface.max(w.position.y);
                    }
                }
                checked += 1;
                if surface > ground && bank.distance > 0.0 {
                    if bank.distance > 2.0 && bank.distance > leaks.0 {
                        println!("leak {p:?} distance {} level {} surface {surface} ground {ground}", bank.distance, bank.level);
                    }
                    errors[0] += 1;
                    if bank.distance > leaks.0 { leaks = (bank.distance, p); }
                    if surface - ground > high.0 { high = (surface - ground, p); }
                } else if surface <= ground && bank.distance < 0.0 {
                    if bank.distance < -2.0 && -bank.distance > gaps.0 {
                        println!("gap {p:?} distance {} level {} surface {surface} ground {ground}", bank.distance, bank.level);
                    }
                    errors[1] += 1;
                    if -bank.distance > gaps.0 { gaps = (-bank.distance, p); }
                }
            }
        }
    }
    println!("shore samples {checked}, outside/inside {errors:?}, widest outside {leaks:?}, highest {high:?}, widest inside {gaps:?}");
    assert!(checked > 0 && leaks.0 <= 2.0 && gaps.0 <= 2.0);
}

#[test]
fn channels_join_level_lakes_and_cross_cells_continuously() {
    for seed in [0, 73, 4831] {
        let world = World::new(80, seed);
        let waters = &world.network.water;
        let mut rivers = 0;
        for water in waters {
            let Some(cuts) = &water.river else {
                let p = water.position.xz();
                assert_eq!(world.sample(p).water, Some(water.position.y));
                assert!(world.height(p) < water.position.y);
                continue;
            };
            rivers += 1;
            assert!((2..=4096).contains(&cuts.len()));
            for segment in cuts.windows(2) {
                let [a, b] = [segment[0], segment[1]];
                assert!(b.middle.y <= a.middle.y && b.gone > a.gone && a.slope <= 0.0);
                let p = a.middle.lerp(b.middle, 0.5).xz();
                let cell = (p / CELL).floor().as_ivec2();
                let node = Node { x: cell.x, z: cell.y, level: 0 };
                assert!(world.network.cells(node).iter().any(|arc| Arc::ptr_eq(arc, water)));
                if a.gone > 45.0 {
                    let sample = world.sample(p);
                    assert!(sample.water.is_some() && sample.height <= sample.water.unwrap());
                    assert_eq!((sample.trees, sample.bushes), (0.0, 0.0));
                }
            }
            let outlet = cuts.last().unwrap();
            assert_eq!((outlet.own, outlet.speed, outlet.fallen), (0.0, 0.0, 0.0));
            for c in cuts.iter() {
                if c.slope >= -0.045 {
                    assert!(c.speed < 1.6 && c.fallen == 0.0, "foam on a calm reach");
                }
                assert!(c.half > MARGIN && c.half <= MAX_HALF);
                if waters.iter().any(|lake| lake.is_disc && c.middle.xz().distance(lake.position.xz()) <= lake.size.x * 0.5 + c.half) {
                    assert_eq!(c.middle.y, cuts.last().unwrap().middle.y);
                }
            }
            assert!(waters.iter().any(|lake| lake.is_disc
                && lake.position.y == outlet.middle.y
                && lake.position.xz().distance(outlet.middle.xz()) <= lake.size.x * 0.5));
        }
        assert!(rivers > 0);
    }
}

#[test]
fn inside_bends_have_a_shallow_shelf_and_both_banks_return_to_the_hillside() {
    let sample = |distance, deposit| Bank { distance, level: 7.0, depth: 4.0, deposit, ripple: 0.0 }.carve(28.0);
    assert!(sample(-2.0, 1.0) > sample(-2.0, 0.0));
    assert!(sample(6.0, 1.0) < sample(6.0, 0.0));
    for s in [0.0, 0.5, 1.0] {
        assert_eq!(sample(0.0, s), 7.0);
        assert_eq!(sample(VALLEY, s), 28.0);
        assert!((sample(VALLEY - 0.01, s) - 28.0).abs() < 0.001);
    }
}

#[test]
fn the_wet_edge_follows_the_carved_bed_only_on_the_shelf() {
    for deposit in [0.0, 0.5, 1.0] {
        for distance in [-23.0, -1.0, 0.0, 1.0, 9.0, 18.0, f32::INFINITY] {
            let bank = Bank { distance, level: -75.0, depth: 15.0, deposit, ripple: 0.0 };
            let height = bank.carve(-95.0);
            let expected = if distance <= 9.0 { height - bank.level } else { 8.0 };
            assert_eq!(bank.bank_height(height), expected);
        }
    }
}

#[test]
fn a_mouth_rounds_only_where_the_surfaces_meet() {
    let bank = Bank { distance: 0.0, level: 4.0, depth: 4.0, deposit: 0.0, ripple: 0.0 };
    let lake = Bank { depth: 15.0, deposit: 1.0, ..bank };
    let join = bank.inlet(lake);
    assert_eq!(join.distance, -4.0);
    assert_eq!(join.deposit, 0.5);
    assert_eq!(bank.inlet(Bank { level: 2.0, ..lake }).distance, 0.0);
    assert_eq!(bank.inlet(Bank { distance: 17.0, ..lake }).distance, 0.0);
    let hillside = |ripple| Bank { distance: 45.0 - ripple, ripple, ..bank }.carve(95.0);
    assert_eq!(hillside(-3.0), hillside(3.0));
}

#[test]
fn all_sixty_four_surfaces_survive_a_change_of_cell_level() {
    let mut network = Network::default();
    for z in 0..8 {
        for x in 0..8 {
            network.add(Water {
                position: Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5) * CELL,
                size: Vec3::splat(24.0),
                is_disc: true,
                ..Water::default()
            });
        }
    }
    let parent = Node { x: 0, z: 0, level: 3 };
    assert_eq!(network.mask(parent), u64::MAX);
    assert_eq!(network.cells(parent).len(), 64);
    let mut union = 0;
    for child in parent.children() {
        let mask = network.mask(child);
        assert_eq!(mask.count_ones(), 16);
        union |= mask;
    }
    assert_eq!(union, network.mask(parent));
    assert_eq!(network.mask(Node { x: 7, z: 7, level: 0 }), 1 << 63);
    // The last cell beyond the lake still receives valley slopes but has no water draw.
    assert!(network.nearby.contains_key(&(8, 7)));
    assert_eq!(network.mask(Node { x: 8, z: 7, level: 0 }), 0);
}

#[test]
fn river_sections_end_at_grid_lines_in_both_directions() {
    let p = Vec2::new(-333.0, 169.0);
    let q = Vec2::new(508.0, -32.0);
    for path in [[p, q], [q, p]] {
        for pair in split(&path).windows(2) {
            let tile = (pair[0].lerp(pair[1], 0.5) / CELL).floor() * CELL;
            for end in pair {
                assert!((*end - tile).min_element() >= -0.001 && (*end - tile).max_element() <= CELL + 0.001);
            }
        }
    }
}
