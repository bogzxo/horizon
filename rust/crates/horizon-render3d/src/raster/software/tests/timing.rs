//! GPU times of every way to draw small clusters, on which `Software::choose` rests. Run them alone, on an
//! idle GPU:
//!
//! `HORIZON_GPU_TEST=1 cargo test -p horizon-render3d software::tests::timing -- --ignored --nocapture --test-threads=1`

use super::*;

const VIEW: [u32; 2] = [2560, 1440];
/// Before the first step of a view, and after each.
const MARKS: u32 = 7;
/// For [`Bench::times`]: how the hardware draws its bins, and the tier that draws the software bin.
type Way = (HardwareRaster, SoftwareRaster);

/// A curved patch of 98 triangles, the size of a cluster.
fn patch() -> Shape {
    let vertices = (0..64)
        .map(|i| {
            let (x, y) = ((i % 8) as f32 / 3.5 - 1.0, (i / 8) as f32 / 3.5 - 1.0);
            Vec3::new(x, y, 0.3 - 0.3 * (x * x + y * y))
        })
        .collect();
    let squares = (0..49u8).map(|i| i / 7 * 8 + i % 7);
    let triangles = squares.flat_map(|i| [[i, i + 1, i + 9], [i, i + 9, i + 8]]).collect();
    Shape { vertices, triangles, ..Default::default() }
}

/// Patches all over the view, turned at most 50 degrees away, in no order. `sizes` holds how many there are
/// and between which widths in pixels.
fn patches(view: &View3D, sizes: &[(usize, std::ops::Range<f32>)], random: &mut Random) -> Scene {
    let mut scene = Scene::new(&[patch()]);
    let f = uniform_of(view).view_proj;
    let mut all: Vec<_> = sizes.iter().flat_map(|(count, size)| std::iter::repeat_n(size, *count)).collect();
    for i in (1..all.len()).rev() {
        all.swap(i, random.below(i + 1));
    }
    for size in all {
        let away = random.between(2.0, 30.0);
        let place = Vec3::new(random.between(-1.0, 1.0) / f[0][0], random.between(-1.0, 1.0) / f[1][1], -1.0) * away;
        let half = random.between(size.start, size.end) * away / (f[1][1] * view.extent[1] as f32);
        let turn = Quat::from_rotation_z(random.between(0.0, std::f32::consts::TAU))
            * Quat::from_rotation_y(random.between(-0.85, 0.85))
            * Quat::from_rotation_z(random.between(0.0, std::f32::consts::TAU));
        scene.add(BIN_OPAQUE, 0, place, turn, Vec3::splat(half));
    }
    // Most of a frame is drawn in the first pass.
    scene.first[BIN_OPAQUE as usize] = scene.lists[BIN_OPAQUE as usize].len() as u32 * 9 / 10;
    scene
}

/// Clusters of this size that lie three deep on average. A frame has at most some 100,000.
fn count(view: &View3D, size: f32, deep: f32) -> usize {
    ((view.extent[0] * view.extent[1]) as f32 * deep / (size * size)).min(100_000.0) as usize
}

fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

impl Bench {
    /// Medians in milliseconds: both passes in all, then their hardware raster, software raster and merge.
    /// The ways take turns, so that a change of the GPU's clock is the same for all.
    fn times(&mut self, loaded: &mut [Loaded], view: &View3D, ways: &[Way]) -> Vec<[f64; 4]> {
        const RUNS: usize = 21;
        // An idle GPU lowers its clock within milliseconds, so every measured frame follows some that aren't.
        const BEFORE: usize = 5;
        let device = self.rig.gpu.device.clone();
        let queries = device.create_query_set(&horizon_gpu::QuerySetDescriptor {
            label: None,
            ty: horizon_gpu::QueryType::Timestamp,
            count: MARKS,
        });
        let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
        let size = u64::from(MARKS) * 8;
        let answer = device.create_buffer(&horizon_gpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
        let mut times = vec![[(); 4].map(|_| Vec::with_capacity(RUNS)); ways.len()];
        // While a scene is made the clock goes down, and it takes its time to go up again.
        let start = std::time::Instant::now();
        while times[0][0].len() < RUNS {
            let warm = start.elapsed().as_millis() > 400;
            for (way, ((hardware, software), loaded)) in ways.iter().zip(loaded.iter_mut()).enumerate() {
                let mut mark = 0;
                let views = std::slice::from_ref(view);
                for _ in 0..BEFORE {
                    let encoder = self.record(loaded, views, *hardware, *software, |_| ());
                    self.rig.device.submit(encoder);
                }
                let mut encoder = self.record(loaded, views, *hardware, *software, |encoder| {
                    // A compute pass with nothing in it writes the time at which the work before it is done.
                    encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
                        label: None,
                        timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
                            query_set: &queries,
                            beginning_of_pass_write_index: Some(mark),
                            end_of_pass_write_index: None,
                        }),
                    });
                    mark += 1;
                });
                encoder.resolve_query_set(&queries, 0..MARKS, &answer, 0);
                self.rig.device.submit(encoder);
                let ticks: Vec<u64> = self.rig.gpu.read(&answer, 0, MARKS.into());
                crate::raster::hardware::rig::assert_measured(&ticks);
                if !warm {
                    continue;
                }
                let period = f64::from(self.rig.gpu.queue.get_timestamp_period()) / 1e6;
                let between = |a: usize, b: usize| ticks[b].saturating_sub(ticks[a]) as f64 * period;
                let step = |at: usize| between(at, at + 1) + between(at + 3, at + 4);
                for (all, time) in times[way].iter_mut().zip([between(0, 6), step(0), step(1), step(2)]) {
                    all.push(time);
                }
            }
        }
        times.into_iter().map(|parts| parts.map(median)).collect()
    }
}

/// All clusters of a scene are of one size, and one tier draws them all.
#[test]
#[ignore = "needs a GPU with mesh shaders, and measures"]
fn time_of_each_tier_by_size() {
    Bench::each("timing::time_of_each_tier_by_size", |mut bench| {
        let view = View3D { extent: VIEW, ..Default::default() };
        println!("{}, {VIEW:?}: ms for all clusters; for software the raster + the merge", bench.rig.name);
        for size in [4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 96.0] {
            let count = count(&view, size, 3.0);
            let scene = || patches(&view, &[(count, size * 0.9..size * 1.1)], &mut Random(5));
            let mut ways: Vec<Way> = bench.paths().iter().map(|path| (*path, SoftwareRaster::Off)).collect();
            ways.extend(bench.tiers().iter().map(|tier| (HardwareRaster::VertexPulling, *tier)));
            let mut loaded = vec![];
            for (hardware, software) in &ways {
                let lists = Lists::hardware(scene());
                let lists = if *software == SoftwareRaster::Off { lists } else { lists.pick(|_, _| true) };
                loaded.push(bench.load(&lists, *hardware));
            }
            let times = bench.times(&mut loaded, &view, &ways);
            let cells = ways.iter().zip(&times).map(|((hardware, software), [_, raster, compute, merge])| {
                match software {
                    SoftwareRaster::Off => format!("{hardware:?} {raster:.2}"),
                    _ => format!("{software:?} {compute:.2} + {merge:.2}"),
                }
            });
            println!("  {size:>2} px, {count:>6} clusters: {}", cells.collect::<Vec<_>>().join(", "));
        }
    });
}

/// A frame with clusters from `smallest` to `largest` pixels, each octave of sizes over as many pixels, by where
/// the split is.
fn times_by_split(test: &str, smallest: f32, largest: f32) {
    const SPLITS: [f32; 10] = [0.0, 8.0, 12.0, 16.0, 20.0, 24.0, 32.0, 48.0, 64.0, 128.0];
    Bench::each(test, |mut bench| {
        let view = View3D { extent: VIEW, ..Default::default() };
        println!("{} would take {:?}", bench.rig.name, bench.software.choose(&view.settings, VIEW));
        let octaves = (largest / smallest).log2() as i32;
        let sizes: Vec<_> = (0..octaves)
            .map(|i| {
                let from = smallest * f32::powi(2.0, i);
                (count(&view, from * 1.4, 3.5 / octaves as f32), from..from * 2.0)
            })
            .collect();
        for hardware in bench.paths().iter().copied() {
            for tier in bench.tiers() {
                let (mut loaded, mut ways, mut shares) = (vec![], vec![], vec![]);
                for split in SPLITS {
                    let lists = Lists::hardware(patches(&view, &sizes, &mut Random(6))).split(&view, split);
                    let software = if split == 0.0 { SoftwareRaster::Off } else { tier };
                    shares.push(lists.software.len() * 100 / lists.scene.visible.len().max(1));
                    ways.push((hardware, software));
                    loaded.push(bench.load(&lists, hardware));
                }
                let times = bench.times(&mut loaded, &view, &ways);
                let cells: Vec<_> = SPLITS
                    .iter()
                    .zip(&times)
                    .zip(&shares)
                    .map(|((split, [all, ..]), share)| format!("{split}: {all:.2} ({share}%)"))
                    .collect();
                println!(
                    "{} {smallest} to {largest} px, {hardware:?} and {tier:?}: {}",
                    bench.rig.name,
                    cells.join(", ")
                );
            }
        }
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders, and measures"]
fn time_by_split_with_clusters_of_all_sizes() {
    times_by_split("timing::time_by_split_with_clusters_of_all_sizes", 4.0, 128.0);
}

/// As a cut has them whose errors are close to a pixel.
#[test]
#[ignore = "needs a GPU with mesh shaders, and measures"]
fn time_by_split_with_small_clusters() {
    times_by_split("timing::time_by_split_with_small_clusters", 8.0, 32.0);
}

/// Near geometry that has no finer LOD.
#[test]
#[ignore = "needs a GPU with mesh shaders, and measures"]
fn time_by_split_with_large_clusters() {
    times_by_split("timing::time_by_split_with_large_clusters", 16.0, 128.0);
}

/// What the software raster costs when it has nothing to draw, and what epochs save.
#[test]
#[ignore = "needs a GPU with mesh shaders, and measures"]
fn time_of_an_empty_bin_and_of_a_clear() {
    Bench::each("timing::time_of_an_empty_bin_and_of_a_clear", |mut bench| {
        for extent in [VIEW, [3840, 2160]] {
            let view = View3D { extent, ..Default::default() };
            let mut ways = vec![(HardwareRaster::VertexPulling, SoftwareRaster::Off)];
            ways.extend(bench.tiers().iter().map(|tier| (HardwareRaster::VertexPulling, *tier)));
            let few = || Lists::hardware(patches(&view, &[(100, 20.0..30.0)], &mut Random(7)));
            let mut loaded: Vec<_> = ways.iter().map(|(path, _)| bench.load(&few(), *path)).collect();
            let times = bench.times(&mut loaded, &view, &ways);
            for ((_, software), [_, _, compute, merge]) in ways.iter().zip(&times).skip(1) {
                println!("{} {extent:?} {software:?}, empty bin: raster {compute:.3} + merge {merge:.3} ms", bench.rig.name);
            }
            // The pixels of the last buffer tier, cleared as a frame without epochs would.
            let pixels = u64::from(extent[0]) * u64::from(extent[1]) * PIXEL_BYTES;
            let buffer = storage_buffer(&bench.rig.gpu, "cleared", pixels);
            let device = bench.rig.gpu.device.clone();
            let queries = device.create_query_set(&horizon_gpu::QuerySetDescriptor {
                label: None,
                ty: horizon_gpu::QueryType::Timestamp,
                count: 2,
            });
            let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
            let answer =
                device.create_buffer(&horizon_gpu::BufferDescriptor { label: None, size: 16, usage, mapped_at_creation: false });
            let clears = (0..21).map(|_| {
                let mut encoder = device.create_command_encoder(&Default::default());
                for mark in 0..2 {
                    encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
                        label: None,
                        timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
                            query_set: &queries,
                            beginning_of_pass_write_index: Some(mark),
                            end_of_pass_write_index: None,
                        }),
                    });
                    if mark == 0 {
                        encoder.clear_buffer(&buffer, 0, None);
                    }
                }
                encoder.resolve_query_set(&queries, 0..2, &answer, 0);
                bench.rig.device.submit(encoder);
                let ticks: Vec<u64> = bench.rig.gpu.read(&answer, 0, 2);
                crate::raster::hardware::rig::assert_measured(&ticks);
                ticks[1].saturating_sub(ticks[0]) as f64 * f64::from(bench.rig.gpu.queue.get_timestamp_period()) / 1e6
            });
            println!("{} {extent:?}: clearing the pixels would take {:.3} ms", bench.rig.name, median(clears.collect()));
        }
    });
}
