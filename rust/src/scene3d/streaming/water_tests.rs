use super::*;
use crate::scene3d::streaming::World;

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
