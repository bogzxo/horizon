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
            assert!(waters.iter().any(|lake| lake.is_disc
                && lake.position.y == outlet.middle.y
                && lake.position.xz().distance(outlet.middle.xz()) <= lake.size.x * 0.5));
        }
        assert!(rivers > 0);
    }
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
