//! The owned and the borrowed way of looking at the tiles of a map, on the real `town.tmx`.
//!
//! The owned way is what the draw loops did before `tile_ref`: `get_tile_resolved` for every
//! cell and `resolve_tile_at_time` again for an animated one, each a copy of the tile's
//! strings, properties and collision. The borrowed way is what they do now: `get_cell_ref` and
//! `tile_ref_at_time`. Both walk every cell of every tile layer, once a pass, with the clock
//! moving on so the animated tiles change frame, and fold what a draw loop reads (gid, flips,
//! image path, source rectangle, size, offset) into a checksum.
//!
//! `the_two_ways_see_the_same_tiles` is an ordinary test: the checksums have to be equal, and
//! that is what stops either loop being optimised away, since the result is used. The timing
//! is `#[ignore]`d and runs only when asked for, in release:
//!
//! ```text
//! cargo test -p horizon-tilemap --release --test resolve_paths_workload -- --ignored --nocapture
//! ```
//!
//! The protocol is declared in `docs/coverage/simulation-workloads.md`. `HORIZON_WORKLOAD_PASSES`
//! changes the passes per round (2000 by default), `HORIZON_WORKLOAD_WARMUPS` the untimed runs of
//! each side before the first round (2 by default, at most 10) and `HORIZON_WORKLOAD_ROUNDS` the
//! timed rounds (9 by default, 1 to 99). The two sides swap who goes first every round, the
//! checksums are compared on every round, and the report is min, median and max of each side and
//! of the per-round ratio, in lines that start with `stat `.
#![cfg(not(target_arch = "wasm32"))]

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use glam::{Vec2, Vec4};
use horizon_tilemap::{TileFlip, TileMap, TileMapLayerKind};

fn town() -> TileMap {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Horizon.Testing/Assets/examples/checks/tilemap/town.tmx");
    TileMap::load(path).expect("town.tmx loads")
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

fn mix(hash: &mut u64, value: u64) {
    *hash ^= value;
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

#[allow(clippy::too_many_arguments)]
fn fold(
    hash: &mut u64,
    gid: u32,
    flip: TileFlip,
    image_path: &str,
    source: Vec4,
    size: Vec2,
    offset: Vec2,
) {
    mix(hash, gid as u64);
    let flips = [TileFlip::HORIZONTAL, TileFlip::VERTICAL, TileFlip::DIAGONAL]
        .iter()
        .fold(0u64, |bits, f| (bits << 1) | flip.contains(*f) as u64);
    mix(hash, flips);
    mix(hash, image_path.len() as u64);
    for byte in image_path.bytes() {
        mix(hash, byte as u64);
    }
    for v in source
        .to_array()
        .into_iter()
        .chain(size.to_array())
        .chain(offset.to_array())
    {
        mix(hash, v.to_bits() as u64);
    }
}

/// How long the clock is at a pass: a frame of 60 per second.
fn clock(pass: u32) -> f32 {
    pass as f32 / 60.0
}

/// The draw loop as it was: every cell copied out of the tileset, an animated one twice.
fn owned_pass(map: &TileMap, elapsed: f32, hash: &mut u64, cells: &mut u64) {
    for layer in &map.layers {
        if layer.kind != TileMapLayerKind::Tiles {
            continue;
        }
        for row in 0..map.height {
            for col in 0..map.width {
                let Some(cell) = layer.get_tile_resolved(map, col + map.left, row + map.top) else {
                    continue;
                };
                let tile = if !cell.tile.animation.is_empty() {
                    map.resolve_tile_at_time(cell.gid, elapsed)
                        .unwrap_or(cell.tile)
                } else {
                    cell.tile
                };
                fold(
                    hash,
                    cell.gid,
                    cell.flip,
                    &tile.image_path,
                    tile.source,
                    tile.size,
                    tile.offset,
                );
                *cells += 1;
            }
        }
    }
}

/// The draw loop as it is: the same cells, borrowed.
fn borrowed_pass(map: &TileMap, elapsed: f32, hash: &mut u64, cells: &mut u64) {
    for layer in &map.layers {
        if layer.kind != TileMapLayerKind::Tiles {
            continue;
        }
        for row in 0..map.height {
            for col in 0..map.width {
                let Some(cell) = layer.get_cell_ref(map, col + map.left, row + map.top) else {
                    continue;
                };
                let tile = if cell.tile.is_animated() {
                    map.tile_ref_at_time(cell.gid, elapsed).unwrap_or(cell.tile)
                } else {
                    cell.tile
                };
                fold(
                    hash,
                    cell.gid,
                    cell.flip,
                    tile.image_path,
                    tile.source,
                    tile.size,
                    tile.offset,
                );
                *cells += 1;
            }
        }
    }
}

type Pass = fn(&TileMap, f32, &mut u64, &mut u64);

/// Runs `passes` passes and gives the checksum, the cells visited and the seconds it took.
fn run(map: &TileMap, pass: Pass, passes: u32) -> (u64, u64, f64) {
    let mut hash = SEED;
    let mut cells = 0u64;
    let start = Instant::now();
    for n in 0..passes {
        pass(black_box(map), black_box(clock(n)), &mut hash, &mut cells);
    }
    let seconds = start.elapsed().as_secs_f64();
    (black_box(hash), black_box(cells), seconds)
}

#[test]
fn the_two_ways_see_the_same_tiles() {
    let map = town();
    // 120 passes is two seconds of the clock, the blinking tile of the town changes frame
    // in 0.2 and 0.3 seconds.
    let (owned_hash, owned_cells, _) = run(&map, owned_pass, 120);
    let (borrowed_hash, borrowed_cells, _) = run(&map, borrowed_pass, 120);
    assert!(owned_cells > 0, "the town has tiles");
    assert_eq!(owned_cells, borrowed_cells);
    assert_eq!(owned_hash, borrowed_hash);
    assert_ne!(owned_hash, SEED, "something was folded in");
}

fn from_env(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

fn median_of(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// Min, median and max of the numbers.
fn describe(values: &[f64]) -> (f64, f64, f64) {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    (sorted[0], median_of(&sorted), sorted[sorted.len() - 1])
}

#[test]
#[ignore = "a timing, run it in release with --ignored --nocapture"]
fn owned_against_borrowed_resolution_of_the_town() {
    let map = town();
    let passes = from_env("HORIZON_WORKLOAD_PASSES", 2000);
    let rounds = (from_env("HORIZON_WORKLOAD_ROUNDS", 9) as usize).min(99);
    let warmups = std::env::var("HORIZON_WORKLOAD_WARMUPS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2)
        .min(10);

    // Untimed runs of each side first: they page in the map and settle the clocks. The passes
    // are the same as in a round, so what is warm is what is timed.
    for _ in 0..warmups {
        let warm_owned = run(&map, owned_pass, passes);
        let warm_borrowed = run(&map, borrowed_pass, passes);
        assert_eq!(warm_owned.0, warm_borrowed.0);
    }

    let mut owned = Vec::new();
    let mut borrowed = Vec::new();
    let mut cells = 0;
    let mut owned_led = 0;
    for round in 0..rounds {
        // The order alternates so that neither always runs second, on a warmer cache.
        let (a, b) = if round % 2 == 0 {
            owned_led += 1;
            let a = run(&map, owned_pass, passes);
            (a, run(&map, borrowed_pass, passes))
        } else {
            let b = run(&map, borrowed_pass, passes);
            (run(&map, owned_pass, passes), b)
        };
        assert_eq!(a.0, b.0, "round {round}: the checksums differ");
        assert_eq!(a.1, b.1);
        cells = a.1;
        owned.push(a.2 * 1e3);
        borrowed.push(b.2 * 1e3);
    }
    println!(
        "stat town.tmx: {cells} cells in {passes} passes, {rounds} rounds after {warmups} warmups, owned went first in {owned_led} and borrowed in {}",
        rounds - owned_led
    );
    for (name, times) in [("owned", &owned), ("borrowed", &borrowed)] {
        let (min, median, max) = describe(times);
        println!(
            "stat town.tmx: {name:<18} min {min:9.3} ms  median {median:9.3} ms  max {max:9.3} ms  ({:6.1} ns a cell at the median)",
            median * 1e6 / cells as f64
        );
    }
    let ratios: Vec<f64> = owned.iter().zip(&borrowed).map(|(a, b)| a / b).collect();
    let (min, median, max) = describe(&ratios);
    println!(
        "stat town.tmx: owned / borrowed per round: min {min:.3}  median {median:.3}  max {max:.3}"
    );
}
