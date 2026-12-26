use glam::{Vec2, Vec3};
use horizon_core::shelf::Shelf;

use crate::*;

/// A box from one corner to another, turned outwards.
fn block(low: Vec3, high: Vec3) -> Vec<[Vec3; 3]> {
    let at = |n: usize| Vec3::new([low.x, high.x][n & 1], [low.y, high.y][n >> 1 & 1], [low.z, high.z][n >> 2 & 1]);
    let sides = [[2, 6, 7, 3], [0, 1, 5, 4], [0, 4, 6, 2], [1, 3, 7, 5], [0, 2, 3, 1], [4, 5, 7, 6]];
    sides.iter().flat_map(|[a, b, c, d]| [[at(*a), at(*b), at(*c)], [at(*a), at(*c), at(*d)]]).collect()
}

/// A floor of 30 by 30 metres at height 0, with what is given on it.
fn floor(more: &[Vec<[Vec3; 3]>]) -> Vec<[Vec3; 3]> {
    let mut all = block(Vec3::new(0.0, -1.0, 0.0), Vec3::new(30.0, 0.0, 30.0));
    more.iter().for_each(|more| all.extend(more));
    all
}

fn make(tiles: impl Iterator<Item = Tile>, ground: &mut Ground, triangles: &[[Vec3; 3]], floods: &[Flood]) -> usize {
    let mut changed = 0;
    for tile in tiles {
        let (low, high) = ground.around(tile);
        let near = |corners: &&[Vec3; 3]| {
            let [a, b, c] = **corners;
            a.min(b).min(c).cmple(high).all() && a.max(b).max(c).cmpge(low).all()
        };
        let near: Vec<_> = triangles.iter().filter(near).copied().collect();
        changed += usize::from(ground.make(tile, &near, floods).unwrap().changed);
    }
    changed
}

fn ground(triangles: &[[Vec3; 3]]) -> Ground {
    let mut ground = Ground::new(Vec3::new(0.0, -2.0, 0.0), Vec3::new(30.0, 8.0, 30.0), Figure::default()).unwrap();
    make(ground.tiles(), &mut ground, triangles, &[]);
    ground
}

fn length(from: Vec3, path: &[Vec3]) -> f32 {
    path.iter().fold((0.0, from), |(sum, at), to| (sum + at.distance(*to), *to)).0
}

/// From the front to the back, with a gap of two metres at the right end.
fn wall() -> Vec<[Vec3; 3]> {
    block(Vec3::new(0.0, 0.0, 14.5), Vec3::new(28.0, 3.0, 15.5))
}

const FRONT: Vec3 = Vec3::new(3.0, 0.0, 5.0);
const BACK: Vec3 = Vec3::new(3.0, 0.0, 25.0);

#[test]
fn a_block_of_the_tests_is_turned_outwards() {
    let (low, high) = (Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0));
    for [a, b, c] in block(low, high) {
        assert!((b - a).cross(c - a).dot((a + b + c) / 3.0 - (low + high) / 2.0) > 0.0);
    }
}

#[test]
fn a_way_is_straight_on_a_free_floor_and_goes_around_a_wall() {
    let free = ground(&floor(&[]));
    let path = free.path(FRONT, BACK).unwrap();
    assert!((length(FRONT, &path) - 20.0).abs() < 0.2, "{path:?}");
    assert!(path.last().unwrap().distance(BACK) < 0.15, "{path:?}");

    let walled = ground(&floor(&[wall()]));
    let path = walled.path(FRONT, BACK).unwrap();
    let least = 2.0 * Vec2::new(25.0, 9.5).length();
    assert!((least..least + 3.0).contains(&length(FRONT, &path)), "{path:?}");
    // Nobody rubs along the wall.
    assert!(path.iter().any(|corner| corner.x > 28.3), "{path:?}");
}

#[test]
fn a_wall_that_breaks_opens_the_way_and_only_its_tiles_are_made_again() {
    let closed = block(Vec3::new(0.0, 0.0, 14.5), Vec3::new(30.0, 3.0, 15.5));
    let mut ground = ground(&floor(std::slice::from_ref(&closed)));
    assert_eq!(ground.path(FRONT, BACK), None);
    let before = ground.clone();

    let halves = [block(Vec3::new(0.0, 0.0, 14.5), Vec3::new(9.0, 3.0, 15.5)), block(Vec3::new(12.0, 0.0, 14.5), Vec3::new(30.0, 3.0, 15.5))];
    let around: Vec<_> = ground.touched(Vec3::new(9.0, 0.0, 14.5), Vec3::new(12.0, 3.0, 15.5)).collect();
    assert!(around.len() < ground.tiles().count());
    let changed = make(around.iter().copied(), &mut ground, &floor(&halves), &[]);
    assert!((1..=around.len()).contains(&changed));
    assert!(ground.path(FRONT, BACK).is_some());
    assert_eq!(before.path(FRONT, BACK), None, "a clone is as it was");

    // The same once more changes nothing, and nothing is copied for it.
    let shared = ground.clone();
    assert_eq!(make(around.into_iter(), &mut ground, &floor(&halves), &[]), 0);
    assert!(ground.is_same(&shared));
}

#[test]
fn steps_are_walked_up_and_down_and_a_ledge_isnt() {
    // As in a public building, as in most homes, and a steep one.
    for (high, deep) in [(0.17, 0.29), (0.2, 0.3), (0.2, 0.24)] {
        let step = |n: usize| block(Vec3::new(10.0, 0.0, 10.0 + n as f32 * deep), Vec3::new(14.0, high * (n + 1) as f32, 16.0));
        let ground = ground(&floor(&(0..10).map(step).collect::<Vec<_>>()));
        let up = Vec3::new(12.0, high * 10.0, 15.0);
        for (from, to) in [(FRONT, up), (up, FRONT)] {
            let path = ground.path(from, to).unwrap_or_else(|| panic!("no way over steps of {high} by {deep} to {to}"));
            assert!(path.last().unwrap().distance(to) < 0.3, "{path:?}");
        }
    }
    for high in [0.6, 2.0] {
        let ground = ground(&floor(&[block(Vec3::new(10.0, 0.0, 10.0), Vec3::new(14.0, high, 16.0))]));
        let up = Vec3::new(12.0, high, 13.0);
        assert_eq!((ground.path(FRONT, up), ground.path(up, FRONT)), (None, None), "{high} m high");
    }
}

#[test]
fn a_place_in_the_air_is_the_ground_below_it() {
    let bridge = block(Vec3::new(5.0, 3.0, 5.0), Vec3::new(15.0, 3.2, 15.0));
    let ground = ground(&floor(&[bridge]));
    let finder = Finder::new(&ground).unwrap();
    let height = |y: f32| finder.stand(Vec3::new(10.0, y, 10.0), 1.0).unwrap().place.y;
    assert!((height(6.0) - 3.2).abs() < 0.15);
    assert!((height(3.2) - 3.2).abs() < 0.15);
    assert!(height(2.0).abs() < 0.15);
    assert!(finder.stand(Vec3::new(40.0, 0.0, 10.0), 1.0).is_none());
    assert!(finder.nearest(Vec3::new(31.0, 0.0, 10.0), 2.0).is_some());
    assert!(finder.nearest(Vec3::new(31.0, 0.0, 10.0), 0.5).is_none());
    assert!(finder.nearest(Vec3::NAN, 2.0).is_none());
}

#[test]
fn deep_water_is_in_the_way_and_a_bridge_over_it_isnt() {
    let lake = |high: f32| Flood {
        corners: [[-1.0, 12.0], [31.0, 12.0], [31.0, 18.0], [-1.0, 18.0]].map(Vec2::from_array).to_vec(),
        low: -2.0,
        high,
    };
    let mut ground = ground(&floor(&[]));
    make(ground.tiles(), &mut ground, &floor(&[]), &[lake(0.5)]);
    assert_eq!(ground.path(FRONT, BACK), None);
    assert!(ground.heights(Tile { z: 1, x: 1 }).is_some(), "it is known where the ground is under the water");
    make(ground.tiles(), &mut ground, &floor(&[]), &[lake(-0.5)]);
    assert!(ground.path(FRONT, BACK).is_some());

    let bridge = [block(Vec3::new(10.0, 0.0, 9.0), Vec3::new(14.0, 0.3, 11.0)), block(Vec3::new(10.0, 0.4, 10.0), Vec3::new(14.0, 0.6, 20.0)), block(Vec3::new(10.0, 0.0, 19.0), Vec3::new(14.0, 0.3, 21.0))];
    make(ground.tiles(), &mut ground, &floor(&bridge), &[lake(0.45)]);
    assert!(ground.path(FRONT, BACK).is_some());
}

/// Walks along a way as fast as given and says how many steps it took, or `None` when it never got there.
fn walk(ground: &Ground, from: Vec3, to: Vec3) -> Option<usize> {
    let mut finder = Finder::new(ground)?;
    let (mut at, mut way) = (from, Way::default());
    let goal = finder.stand(to, 1.0)?;
    for count in 0..2000 {
        let step = match finder.go_on(&mut way, at) {
            Some(step) => step,
            None => {
                let from = finder.stand(at, 1.0)?;
                finder.search(from, goal, &mut way);
                finder.go_on(&mut way, at)?
            }
        };
        if step.is_last && step.to.distance(at) < 0.1 {
            return Some(count);
        }
        at += (step.to - at).clamp_length_max(0.1);
    }
    None
}

#[test]
fn who_follows_a_way_gets_there() {
    let walled = ground(&floor(&[wall()]));
    let count = walk(&walled, FRONT, BACK).unwrap();
    assert!((520..620).contains(&count), "{count} steps of 10 cm");
}

#[test]
fn a_way_that_leads_nowhere_ends_as_near_as_it_goes() {
    let closed = ground(&floor(&[block(Vec3::new(0.0, 0.0, 14.5), Vec3::new(30.0, 3.0, 15.5))]));
    let mut finder = Finder::new(&closed).unwrap();
    let (from, to) = (finder.stand(FRONT, 1.0).unwrap(), finder.stand(BACK, 1.0).unwrap());
    let mut way = Way::default();
    finder.search(from, to, &mut way);
    assert!(!way.is_empty() && !way.is_whole());
    assert!((13.0..14.5).contains(&way.end().z), "{}", way.end());
    assert!(!finder.is_straight(from, BACK));
    assert!(finder.is_straight(from, Vec3::new(20.0, 0.0, 10.0)));
}

#[test]
fn a_snapshot_shares_the_tiles_and_a_file_has_them_all() {
    let mut now = ground(&floor(&[wall()]));
    let mut finder = Finder::new(&now).unwrap();
    let mut way = Way::default();
    let (from, to) = (finder.stand(FRONT, 1.0).unwrap(), finder.stand(BACK, 1.0).unwrap());
    finder.search(from, to, &mut way);
    drop(finder);

    let (kept, shelf) = Shelf::fill(|| serde_json::to_vec(&now).unwrap());
    let file = serde_json::to_vec(&now).unwrap();
    assert!(kept.len() < 300 && file.len() > 1000);
    let before = now.clone();
    make(now.tiles(), &mut now, &floor(&[]), &[]);
    assert!(!now.is_same(&before));

    let from_shelf: Ground = shelf.open(|| serde_json::from_slice(&kept).unwrap());
    assert!(from_shelf.is_same(&before));
    let from_file: Ground = serde_json::from_slice(&file).unwrap();
    for again in [&from_shelf, &from_file] {
        assert_eq!(again.path(FRONT, BACK), before.path(FRONT, BACK));
        let step = Finder::new(again).unwrap().go_on(&mut way.clone(), FRONT);
        assert!(step.is_some(), "who was on a way goes on");
    }
}

#[test]
fn nothing_that_is_given_brings_it_down() {
    let none = |low: Vec3, high: Vec3| Ground::new(low, high, Figure::default()).unwrap_err();
    assert_eq!(none(Vec3::ZERO, Vec3::ZERO), WalkError::Size);
    assert_eq!(none(Vec3::ZERO, Vec3::splat(f32::NAN)), WalkError::Size);
    assert_eq!(none(Vec3::splat(-1.0e9), Vec3::splat(1.0e9)), WalkError::Size);
    let thin = Figure { radius: 0.0, ..Figure::default() };
    assert_eq!(Ground::new(Vec3::ZERO, Vec3::ONE, thin).unwrap_err(), WalkError::Figure);

    let bad = [
        [Vec3::ZERO; 3],
        [Vec3::NAN, Vec3::X, Vec3::Z],
        [Vec3::splat(f32::INFINITY), Vec3::X, Vec3::Z],
        [Vec3::splat(-1.0e30), Vec3::splat(1.0e30), Vec3::Z * 1.0e30],
        [Vec3::ZERO, Vec3::X * 5.0, Vec3::X * 10.0],
    ];
    let mut all = floor(&[]);
    all.extend(bad);
    let flood = Flood { corners: vec![Vec2::NAN, Vec2::ONE], low: 1.0, high: 0.0 };
    let mut ground = Ground::new(Vec3::new(0.0, -2.0, 0.0), Vec3::new(30.0, 8.0, 30.0), Figure::default()).unwrap();
    for tile in ground.tiles() {
        // It may say no, but it has to come back.
        let _ = ground.make(tile, &all, std::slice::from_ref(&flood));
        let _ = ground.make(tile, &bad, &[]);
        let _ = ground.make(tile, &[], &[]);
    }
    assert_eq!(ground.make(Tile { z: 900, x: 900 }, &all, &[]), Ok(Made::default()));
    assert_eq!(ground.path(FRONT, BACK), None, "there is no ground left");
    assert_eq!(ground.touched(Vec3::NAN, Vec3::NAN).count(), 0);
    assert_eq!(ground.touched(Vec3::splat(-1.0e30), Vec3::splat(1.0e30)).count(), ground.tiles().count());
    assert_eq!(ground.touched(Vec3::splat(500.0), Vec3::splat(501.0)).count(), 0);
}

#[test]
fn two_runs_give_the_same_bits() {
    let once = || {
        let ground = ground(&floor(&[wall()]));
        let path = ground.path(FRONT, BACK).unwrap();
        (serde_json::to_vec(&ground).unwrap(), path.iter().flat_map(|corner| corner.to_array().map(f32::to_bits)).collect::<Vec<_>>())
    };
    assert_eq!(once(), once());
}

fn walker(at: Vec3, wish: Vec2) -> Walker {
    Walker { at, velocity: Vec2::ZERO, wish, radius: 0.4, height: 1.8, speed: 3.5, gives_way: true }
}

/// The nearest that any two of them come to each other in ten seconds, and where they are then.
fn meet(mut all: Vec<Walker>, goals: &[Vec3]) -> (f32, Vec<Walker>) {
    let (mut throng, mut go, mut nearest) = (Throng::default(), Vec::new(), f32::MAX);
    for _ in 0..600 {
        for (walker, goal) in all.iter_mut().zip(goals) {
            let way = Vec2::new(goal.x - walker.at.x, goal.z - walker.at.z);
            walker.wish = way.clamp_length_max(3.5);
        }
        throng.make_way(&all, 1.0 / 60.0, &mut go);
        for (walker, go) in all.iter_mut().zip(&go) {
            walker.velocity = *go;
            walker.at += Vec3::new(go.x, 0.0, go.y) / 60.0;
        }
        for (n, one) in all.iter().enumerate() {
            for other in &all[n + 1..] {
                nearest = nearest.min(one.at.distance(other.at));
            }
        }
    }
    (nearest, all)
}

#[test]
fn who_walks_makes_way_for_others() {
    let (a, b) = (Vec3::ZERO, Vec3::X * 12.0);
    let (nearest, all) = meet(vec![walker(a, Vec2::X), walker(b, -Vec2::X)], &[b, a]);
    assert!(nearest > 0.75, "they come {nearest} m near");
    assert!(all[0].at.distance(b) < 0.3 && all[1].at.distance(a) < 0.3, "both get there: {all:?}");

    // Somebody who only stands there is gone around.
    let stands = Vec3::X * 6.0;
    let (nearest, all) = meet(vec![walker(a, Vec2::X), walker(stands, Vec2::ZERO)], &[b, stands]);
    assert!(nearest > 0.75 && all[0].at.distance(b) < 0.3, "{nearest} {all:?}");
}

#[test]
fn who_is_on_another_floor_or_no_number_is_in_nobodys_way() {
    let (mut throng, mut go) = (Throng::default(), Vec::new());
    let me = walker(Vec3::ZERO, Vec2::X * 3.0);
    let lost = walker(Vec3::NAN, Vec2::X);
    throng.make_way(&[me, walker(Vec3::new(1.0, 3.0, 0.0), Vec2::ZERO), lost], 1.0 / 60.0, &mut go);
    assert_eq!(go[0], me.wish);
    let polite = Walker { gives_way: false, ..me };
    throng.make_way(&[polite, walker(Vec3::X, Vec2::ZERO)], 1.0 / 60.0, &mut go);
    assert_eq!(go[0], me.wish);
    throng.make_way(&[me, walker(Vec3::X, Vec2::ZERO)], 1.0 / 60.0, &mut go);
    assert_ne!(go[0], me.wish);
}
