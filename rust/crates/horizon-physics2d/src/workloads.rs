//! Workloads that are run on purpose, not with the tests: each one builds the same scene twice, once
//! the way the engine does it and once the plain way, checks that the two agree to the last bit and
//! prints what the run was (counts and a checksum) and how long each side took.
//!
//! Every test here is `#[ignore]`d, so a plain `cargo test` leaves them alone. They are native
//! only, as they use the clock. The scenes come from a small generator with a fixed seed, so a
//! run of the same source on the same compiler gives the same counts and checksums every time.
//! The times are what was measured on that run on that machine and say nothing beyond it.
//!
//! Run them with (from `rust/`):
//!
//! ```text
//! cargo test -p horizon-physics2d --lib --release workloads:: -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The paired tests (a fast path against its plain reference) follow one protocol, declared in
//! `docs/coverage/simulation-workloads.md`: `HORIZON_WORKLOAD_WARMUPS` untimed runs of each side
//! first (2 by default, at most 10), then `HORIZON_WORKLOAD_ROUNDS` timed rounds (9 by default,
//! 1 to 99) in which the two sides swap who goes first every round. The two sides must agree
//! to the last bit on every round, timed or not. The report is min, median and max of each
//! side and the median of the per-round ratios, in lines that start with `stat `.

use std::time::{Duration, Instant};

use glam::Vec2;

use crate::body::BodyKind;
use crate::fluid::{FluidParticleGroup, PairSearch};
use crate::map_index::MapIndex;
use crate::particle::{ParticleState2D, shape_contains_point};
use crate::shape::{ColliderRole, ColliderShape};
use crate::contacts::ContactPhase;
use crate::ray::raycast_shape;
use crate::world::PhysicsWorld;

const STEP: f32 = 1.0 / 60.0;

/// Fixed seed, fixed sequence: the same numbers on every machine.
struct Lcg(u64);

impl Lcg {
    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    /// In `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

/// FNV-1a over the bits of the numbers that are folded in.
struct Checksum(u64);

impl Checksum {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn word(&mut self, word: u32) {
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn float(&mut self, value: f32) {
        self.word(value.to_bits());
    }
    fn vec(&mut self, value: Vec2) {
        self.float(value.x);
        self.float(value.y);
    }
}

fn env_count(name: &str, default: usize, low: usize, high: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
        .clamp(low, high)
}

/// Timed rounds of a paired test.
fn rounds() -> usize {
    env_count("HORIZON_WORKLOAD_ROUNDS", 9, 1, 99)
}

/// Untimed runs of each side before the first timed round.
fn warmups() -> usize {
    env_count("HORIZON_WORKLOAD_WARMUPS", 2, 0, 10)
}

/// Whether the first side goes first in `round`: it does in the even rounds, so with an odd
/// round count it leads once more than the second side and the report says so.
fn first_goes_first(round: usize) -> bool {
    round % 2 == 0
}

/// The timed rounds of a paired test: `first[i]` and `second[i]` are the milliseconds of the
/// two sides in round `i`.
#[derive(Default)]
struct Pairing {
    first: Vec<f64>,
    second: Vec<f64>,
}

impl Pairing {
    fn push(&mut self, first: Duration, second: Duration) {
        self.first.push(millis(first));
        self.second.push(millis(second));
    }

    fn describe(times: &[f64]) -> (f64, f64, f64) {
        let mut sorted = times.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = if sorted.len() % 2 == 1 {
            sorted[sorted.len() / 2]
        } else {
            (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0
        };
        (sorted[0], median, sorted[sorted.len() - 1])
    }

    /// Prints the statistics. `second / first` per round is the ratio that is reported, so a
    /// value above 1 means the first side was quicker in that round.
    fn report(&self, workload: &str, first: &str, second: &str) {
        let rounds = self.first.len();
        let led = (0..rounds).filter(|r| first_goes_first(*r)).count();
        println!(
            "stat {workload}: {rounds} rounds after {} warmups, {first} went first in {led} and {second} in {}",
            warmups(),
            rounds - led
        );
        for (name, times) in [(first, &self.first), (second, &self.second)] {
            let (min, median, max) = Self::describe(times);
            println!(
                "stat {workload}: {name:<18} min {min:9.3} ms  median {median:9.3} ms  max {max:9.3} ms"
            );
        }
        let ratios: Vec<f64> = self
            .first
            .iter()
            .zip(&self.second)
            .map(|(a, b)| b / a)
            .collect();
        let (min, median, max) = Self::describe(&ratios);
        println!(
            "stat {workload}: {second} / {first} per round: min {min:.3}  median {median:.3}  max {max:.3}"
        );
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

// ---------------------------------------------------------------------------------------------
// Fluid: the flat grid against the hash
// ---------------------------------------------------------------------------------------------

const FLUID_STEPS: usize = 180;

struct FluidRun {
    checksum: u64,
    live: usize,
    pairs: u64,
    close_pairs: u64,
    dense_steps: usize,
    elapsed: Duration,
}

fn basin() -> Vec<(ColliderShape, Vec2)> {
    vec![
        (
            ColliderShape::rectangle(Vec2::new(-120.0, -10.0), Vec2::new(240.0, 10.0)),
            Vec2::ZERO,
        ),
        (
            ColliderShape::rectangle(Vec2::new(-130.0, -10.0), Vec2::new(10.0, 160.0)),
            Vec2::ZERO,
        ),
        (
            ColliderShape::rectangle(Vec2::new(120.0, -10.0), Vec2::new(10.0, 160.0)),
            Vec2::ZERO,
        ),
        (
            ColliderShape::circle(Vec2::new(0.0, 14.0), 12.0),
            Vec2::ZERO,
        ),
    ]
}

/// A block of particles on a jittered lattice, poured into the basin.
fn fluid_start() -> Vec<ParticleState2D> {
    let mut rng = Lcg(0x5eed_f10d);
    let mut particles = Vec::new();
    let mut y = 30.0;
    while y < 80.0 {
        let mut x = -100.0;
        while x < 100.0 {
            let at = Vec2::new(x + rng.range(-0.4, 0.4), y + rng.range(-0.4, 0.4));
            let velocity = Vec2::new(rng.range(-5.0, 5.0), rng.range(-5.0, 0.0));
            particles.push(ParticleState2D::new(at, velocity));
            x += 2.2;
        }
        y += 2.2;
    }
    particles
}

fn run_fluid(search: PairSearch) -> FluidRun {
    let statics = basin();
    let start = fluid_start();
    let mut group = FluidParticleGroup::new(start.len());
    group.set_radius(1.0);
    group.set_gravity(Vec2::new(0.0, -400.0));
    group.set_max_age(100.0);
    group.set_pair_search(search);
    group.add(&start);

    let blob = ColliderShape::circle(Vec2::ZERO, 8.0);
    let mut blob_at = Vec2::new(-90.0, 20.0);
    let blob_speed = Vec2::new(40.0, 0.0);

    let mut pairs = 0u64;
    let mut close_pairs = 0u64;
    let mut dense_steps = 0usize;
    let began = Instant::now();
    for _ in 0..FLUID_STEPS {
        let bodies = [(blob.clone(), blob_at, blob_speed)];
        group.step(
            &statics,
            &bodies,
            blob_at - Vec2::splat(10.0),
            blob_at + Vec2::splat(10.0),
            STEP,
            Vec2::new(0.0, -400.0),
        );
        blob_at += blob_speed * STEP;
        pairs += group.last_pair_count() as u64;
        close_pairs += group.last_close_pair_count() as u64;
        dense_steps += usize::from(group.last_step_used_dense_grid());
    }
    let elapsed = began.elapsed();

    let mut sum = Checksum::new();
    sum.word(group.len() as u32);
    for p in group.particles() {
        sum.vec(p.position);
        sum.vec(p.velocity);
        sum.float(p.life);
    }
    for v in group.flow() {
        sum.vec(*v);
    }
    FluidRun {
        checksum: sum.0,
        live: group.len(),
        pairs,
        close_pairs,
        dense_steps,
        elapsed,
    }
}

/// The two ways of sorting particles into cells find the same pairs in the same order, so the
/// same particles, poured the same way, end up in the same place to the last bit.
#[test]
#[ignore = "workload, run on purpose: see the module doc for the command"]
fn fluid_dense_grid_against_hash() {
    let start = fluid_start();
    println!(
        "workload fluid: {} particles, {FLUID_STEPS} steps of 1/60 s, basin of {} shapes, one moving body",
        start.len(),
        basin().len()
    );
    for _ in 0..warmups() {
        run_fluid(PairSearch::DenseGrid);
        run_fluid(PairSearch::Hash);
    }
    let mut dense_run = None;
    let mut hash_run = None;
    let mut pairing = Pairing::default();
    for round in 0..rounds() {
        let (dense, hash) = if first_goes_first(round) {
            let dense = run_fluid(PairSearch::DenseGrid);
            (dense, run_fluid(PairSearch::Hash))
        } else {
            let hash = run_fluid(PairSearch::Hash);
            (run_fluid(PairSearch::DenseGrid), hash)
        };
        assert_eq!(
            dense.checksum, hash.checksum,
            "round {round}: the two ended up differently"
        );
        pairing.push(dense.elapsed, hash.elapsed);
        dense_run = Some(dense);
        hash_run = Some(hash);
    }
    pairing.report("fluid", "dense grid", "hash");
    let (dense, hash) = (dense_run.expect("one round"), hash_run.expect("one round"));
    println!(
        "  live {} pairs {} close pairs {} checksum dense {:016x} hash {:016x}",
        dense.live, dense.pairs, dense.close_pairs, dense.checksum, hash.checksum
    );
    assert_eq!(
        FLUID_STEPS, dense.dense_steps,
        "every dense step used the grid"
    );
    assert_eq!(0, hash.dense_steps, "no hash step used the grid");
    assert_eq!(dense.live, hash.live);
    assert_eq!(dense.pairs, hash.pairs);
    assert_eq!(dense.close_pairs, hash.close_pairs);
    assert_eq!(
        dense.checksum, hash.checksum,
        "the two ended up differently"
    );
}

// ---------------------------------------------------------------------------------------------
// The map the particles see: the grid index against going through every shape
// ---------------------------------------------------------------------------------------------

fn scattered_shapes(count: usize, rng: &mut Lcg) -> Vec<(ColliderShape, Vec2)> {
    (0..count)
        .map(|_| {
            let at = Vec2::new(rng.range(0.0, 2000.0), rng.range(0.0, 2000.0));
            if rng.unit() < 0.5 {
                let size = Vec2::new(rng.range(4.0, 40.0), rng.range(4.0, 40.0));
                (ColliderShape::rectangle(Vec2::ZERO, size), at)
            } else {
                (ColliderShape::circle(Vec2::ZERO, rng.range(3.0, 20.0)), at)
            }
        })
        .collect()
}

/// The point queries and segment queries of the map index, against the same queries run through
/// every shape in turn. Points and segments are the ones the particles ask.
#[test]
#[ignore = "workload, run on purpose: see the module doc for the command"]
fn map_index_against_every_shape() {
    const SHAPES: usize = 800;
    const POINTS: usize = 20_000;
    const SEGMENTS: usize = 8_000;

    let mut rng = Lcg(0x0000_7a9);
    let shapes = scattered_shapes(SHAPES, &mut rng);
    let points: Vec<Vec2> = (0..POINTS)
        .map(|_| Vec2::new(rng.range(-50.0, 2050.0), rng.range(-50.0, 2050.0)))
        .collect();
    let segments: Vec<(Vec2, Vec2)> = (0..SEGMENTS)
        .map(|_| {
            let from = Vec2::new(rng.range(-50.0, 2050.0), rng.range(-50.0, 2050.0));
            let along =
                Vec2::from_angle(rng.range(0.0, std::f32::consts::TAU)) * rng.range(1.0, 200.0);
            (from, from + along)
        })
        .collect();

    let built = Instant::now();
    let index = MapIndex::build(shapes.clone());
    let build_time = built.elapsed();

    let contains_linear = |point: Vec2| {
        shapes
            .iter()
            .any(|(shape, pos)| shape_contains_point(shape, *pos, point, 0.0).is_some())
    };
    let hit_linear = |from: Vec2, to: Vec2| -> Option<f32> {
        let delta = to - from;
        let length = delta.length();
        let dir = delta / length;
        let mut best: Option<f32> = None;
        for (shape, pos) in &shapes {
            if let Some((distance, _)) = raycast_shape(shape, *pos, from, dir, length) {
                let t = distance / length;
                if best.is_none_or(|b| t < b) {
                    best = Some(t);
                }
            }
        }
        best
    };

    let run_indexed = || {
        let mut sum = Checksum::new();
        let began = Instant::now();
        for &point in &points {
            sum.word(u32::from(index.contains(point)));
        }
        for &(from, to) in &segments {
            match index.segment_hit(from, to) {
                Some((t, _)) => {
                    sum.word(1);
                    sum.float(t);
                }
                None => sum.word(0),
            }
        }
        (sum, began.elapsed())
    };
    let run_linear = || {
        let mut sum = Checksum::new();
        let (mut inside, mut hits) = (0usize, 0usize);
        let began = Instant::now();
        for &point in &points {
            let found = contains_linear(point);
            inside += usize::from(found);
            sum.word(u32::from(found));
        }
        for &(from, to) in &segments {
            match hit_linear(from, to) {
                Some(t) => {
                    hits += 1;
                    sum.word(1);
                    sum.float(t);
                }
                None => sum.word(0),
            }
        }
        (sum, inside, hits, began.elapsed())
    };

    for _ in 0..warmups() {
        std::hint::black_box(run_indexed());
        std::hint::black_box(run_linear());
    }
    let mut indexed_sum = Checksum::new();
    let mut linear_sum = Checksum::new();
    let (mut inside, mut hits) = (0usize, 0usize);
    let mut pairing = Pairing::default();
    for round in 0..rounds() {
        let (a, b) = if first_goes_first(round) {
            let a = run_indexed();
            (a, run_linear())
        } else {
            let b = run_linear();
            (run_indexed(), b)
        };
        assert_eq!(
            a.0.0, b.0.0,
            "round {round}: the index answered differently"
        );
        pairing.push(a.1, b.3);
        indexed_sum = a.0;
        linear_sum = b.0;
        inside = b.1;
        hits = b.2;
    }
    pairing.report("map index", "index", "every shape");
    println!(
        "workload map index: {SHAPES} shapes, {POINTS} points ({inside} inside), {SEGMENTS} segments ({hits} hit), index built in {:.2} ms, checksum index {:016x} every shape {:016x}",
        millis(build_time),
        indexed_sum.0,
        linear_sum.0
    );
    assert!(
        inside > 0 && hits > 0,
        "the scene asks nothing worth checking"
    );
    assert_eq!(
        linear_sum.0, indexed_sum.0,
        "the index answered differently"
    );
}

// ---------------------------------------------------------------------------------------------
// The world's static grid against going through every static body
// ---------------------------------------------------------------------------------------------

/// `PhysicsWorld::overlaps_static` (the grid) against the plain scan of every static collider,
/// over scenery with some of it switched off.
#[test]
#[ignore = "workload, run on purpose: see the module doc for the command"]
fn static_grid_against_every_static_body() {
    const BODIES: usize = 600;
    const QUERIES: usize = 30_000;

    let mut rng = Lcg(0x57a7_1c);
    let mut world = PhysicsWorld::new();
    let mut handles = Vec::new();
    for (shape, at) in scattered_shapes(BODIES, &mut rng) {
        let body = world.create_body(BodyKind::Static, at);
        world
            .add_collider(body, shape, ColliderRole::Solid, "", false)
            .expect("body exists");
        handles.push(body);
    }
    for body in handles.iter().step_by(7) {
        assert!(world.set_body_enabled(*body, false));
    }
    // One step builds the grid, the scene has nothing that moves.
    world.step(STEP);

    let probe = ColliderShape::rectangle(Vec2::ZERO, Vec2::new(6.0, 6.0));
    let at: Vec<Vec2> = (0..QUERIES)
        .map(|_| Vec2::new(rng.range(-50.0, 2050.0), rng.range(-50.0, 2050.0)))
        .collect();

    let run_grid = || {
        let mut sum = Checksum::new();
        let began = Instant::now();
        for &p in &at {
            sum.word(u32::from(world.overlaps_static(&probe, p)));
        }
        (sum, began.elapsed())
    };
    let run_scan = || {
        let mut sum = Checksum::new();
        let mut overlapping = 0usize;
        let began = Instant::now();
        for &p in &at {
            let found = world.overlaps_static_linear(&probe, p);
            overlapping += usize::from(found);
            sum.word(u32::from(found));
        }
        (sum, overlapping, began.elapsed())
    };

    for _ in 0..warmups() {
        std::hint::black_box(run_grid());
        std::hint::black_box(run_scan());
    }
    let (mut grid_sum, mut scan_sum) = (Checksum::new(), Checksum::new());
    let mut overlapping = 0usize;
    let mut pairing = Pairing::default();
    for round in 0..rounds() {
        let (a, b) = if first_goes_first(round) {
            let a = run_grid();
            (a, run_scan())
        } else {
            let b = run_scan();
            (run_grid(), b)
        };
        assert_eq!(a.0.0, b.0.0, "round {round}: the grid answered differently");
        pairing.push(a.1, b.2);
        grid_sum = a.0;
        scan_sum = b.0;
        overlapping = b.1;
    }
    pairing.report("static grid", "grid", "every static body");
    println!(
        "workload static grid: {BODIES} static bodies ({} switched off), {QUERIES} queries ({overlapping} overlap), checksum grid {:016x} scan {:016x}",
        handles.len().div_ceil(7),
        grid_sum.0,
        scan_sum.0
    );
    assert!(overlapping > 0, "the scene asks nothing worth checking");
    assert_eq!(scan_sum.0, grid_sum.0, "the grid answered differently");
}

// ---------------------------------------------------------------------------------------------
// Body and particle statistics of one scene
// ---------------------------------------------------------------------------------------------

const BODY_STEPS: usize = 300;

struct BodyStats {
    checksum: u64,
    bodies: usize,
    contacts: usize,
    enters: usize,
    stays: usize,
    exits: usize,
    elapsed: Duration,
}

/// A basin with boxes and discs poured into it, and a platform that sweeps across the floor
/// (and back) so the push and the ride are part of the run.
fn run_bodies() -> BodyStats {
    let mut rng = Lcg(0xb0d1_e5);
    let mut world = PhysicsWorld::new();
    world.set_gravity(Vec2::new(0.0, -600.0));

    let floor = world.create_body(BodyKind::Static, Vec2::ZERO);
    for (min, size) in [
        (Vec2::new(-200.0, -20.0), Vec2::new(400.0, 20.0)),
        (Vec2::new(-210.0, -20.0), Vec2::new(10.0, 300.0)),
        (Vec2::new(200.0, -20.0), Vec2::new(10.0, 300.0)),
    ] {
        world
            .add_collider(
                floor,
                ColliderShape::rectangle(min, size),
                ColliderRole::Solid,
                "",
                false,
            )
            .expect("body exists");
    }
    let platform = world.create_body(BodyKind::Kinematic, Vec2::new(-150.0, 0.0));
    world
        .add_collider(
            platform,
            ColliderShape::rectangle(Vec2::ZERO, Vec2::new(24.0, 12.0)),
            ColliderRole::Solid,
            "platform",
            false,
        )
        .expect("body exists");

    let mut dynamics = Vec::new();
    for i in 0..150 {
        let at = Vec2::new(rng.range(-180.0, 160.0), 20.0 + (i as f32) * 3.0);
        let body = world.create_body(BodyKind::Dynamic, at);
        let shape = if i % 3 == 0 {
            ColliderShape::circle(Vec2::new(4.0, 4.0), rng.range(3.0, 6.0))
        } else {
            let size = Vec2::new(rng.range(5.0, 12.0), rng.range(5.0, 12.0));
            ColliderShape::rectangle(Vec2::ZERO, size)
        };
        world
            .add_collider(body, shape, ColliderRole::Solid, "", false)
            .expect("body exists");
        dynamics.push(body);
    }

    let (mut enters, mut stays, mut exits) = (0, 0, 0);
    let began = Instant::now();
    for tick in 0..BODY_STEPS {
        let speed = if (tick / 100) % 2 == 0 { 90.0 } else { -90.0 };
        world
            .body_mut(platform)
            .expect("body exists")
            .set_velocity(Vec2::new(speed, 0.0));
        world.step(STEP);
        for event in world.contact_events() {
            match event.phase {
                ContactPhase::Enter => enters += 1,
                ContactPhase::Stay => stays += 1,
                ContactPhase::Exit => exits += 1,
            }
        }
    }
    let elapsed = began.elapsed();

    let mut sum = Checksum::new();
    for &body in dynamics.iter().chain(std::iter::once(&platform)) {
        let b = world.body(body).expect("body exists");
        sum.vec(b.position());
        sum.vec(b.velocity());
    }
    BodyStats {
        checksum: sum.0,
        bodies: dynamics.len() + 2,
        contacts: world.contacts().len(),
        enters,
        stays,
        exits,
        elapsed,
    }
}

/// The counts and the checksum of a whole scene, from two worlds built the same way. They have
/// to agree, and are what a later run is compared against.
#[test]
#[ignore = "workload, run on purpose: see the module doc for the command"]
fn body_statistics_are_the_same_in_two_worlds() {
    for _ in 0..warmups() {
        run_bodies();
    }
    // Both sides are the same code, so their ratio is the noise floor of a pair on this machine,
    // not a comparison: the other pairs are read against it.
    let mut pairing = Pairing::default();
    let mut first = None;
    for round in 0..rounds() {
        let a = run_bodies();
        let b = run_bodies();
        pairing.push(a.elapsed, b.elapsed);
        assert_eq!(a.checksum, b.checksum, "round {round}: two worlds of one scene differ");
        assert_eq!(
            (a.contacts, a.enters, a.stays, a.exits),
            (b.contacts, b.enters, b.stays, b.exits)
        );
        if let Some(prior) = &first {
            let prior: &BodyStats = prior;
            assert_eq!(prior.checksum, a.checksum, "a later round differs");
        }
        first = Some(a);
    }
    pairing.report("bodies, one scene twice", "world a", "world b");
    let stats = first.expect("one round");
    println!(
        "workload bodies: {} bodies, {BODY_STEPS} steps, {} contacts at the end, events enter {} stay {} exit {}, checksum {:016x}",
        stats.bodies, stats.contacts, stats.enters, stats.stays, stats.exits, stats.checksum
    );
}

/// The statistics of the fluid scene, so a later run has the counts to compare to: how many
/// pairs a step watches and how many of them are close, over a whole pour.
#[test]
#[ignore = "workload, run on purpose: see the module doc for the command"]
fn fluid_pair_statistics_are_the_same_in_two_groups() {
    let a = run_fluid(PairSearch::Auto);
    let b = run_fluid(PairSearch::Auto);
    println!(
        "workload fluid statistics: live {} pairs {} close pairs {} dense steps {} checksum {:016x}",
        a.live, a.pairs, a.close_pairs, a.dense_steps, a.checksum
    );
    assert_eq!(a.checksum, b.checksum, "two groups of one pour differ");
    assert_eq!((a.pairs, a.close_pairs), (b.pairs, b.close_pairs));
}
