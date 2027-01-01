use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use horizon_nanite::fixtures::{roots_on_two_pages, three_levels};
use horizon_nanite::payload::ClusterReader;
use horizon_nanite::{NaniteMesh, PageSource};

use super::*;
use crate::InlineJobs;

#[test]
fn missing_by_pass_preserves_totals_and_ignores_prefetches() {
    let list = [[4, 0], [REQUEST_AHEAD | 5, 0], [6, 0], [7, 0], [8, 0]];
    let count = |camera| missing_by_pass(&list, camera, |page| page == 7);
    assert_eq!(count(2), (3, 2));
    assert_eq!(count(0), (3, 3));
    assert_eq!(count(u32::MAX), (3, 0));
}

/// A mesh on a disk that has trouble with some of its pages.
struct Troubled {
    mesh: NaniteMesh,
    damaged: Vec<u32>,
    missing: Mutex<Vec<u32>>,
    reads: Vec<AtomicU32>,
}

impl Troubled {
    fn new(mesh: NaniteMesh, damaged: &[u32], missing: &[u32]) -> Arc<Self> {
        let reads = mesh.pages.iter().map(|_| AtomicU32::new(0)).collect();
        Arc::new(Self { mesh, damaged: damaged.into(), missing: Mutex::new(missing.into()), reads })
    }
    fn reads(&self) -> Vec<u32> {
        self.reads.iter().map(|reads| reads.load(Ordering::Relaxed)).collect()
    }
}

impl PageSource for Troubled {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        self.reads[page as usize].fetch_add(1, Ordering::Relaxed);
        if self.missing.lock().unwrap().contains(&page) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.mesh.read_page(page, into)?;
        if self.damaged.contains(&page) {
            into[77] ^= 1;
        }
        Ok(())
    }
}

impl MeshAsset for Troubled {
    fn header(&self) -> &HMeshHeader {
        &self.mesh.header
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        &self.mesh.clusters
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        &self.mesh.bvh
    }
    fn pages(&self) -> &[HMeshPage] {
        &self.mesh.pages
    }
    fn page_parents(&self) -> &[u32] {
        &self.mesh.page_parents
    }
    fn coarsest(&self) -> Option<horizon_nanite::Coarsest<'_>> {
        self.mesh.coarsest()
    }
}

/// Clusters the shader draws when every group wants to be refined, and only what is resident can be. A coarsest level
/// that shares a page is always there.
fn finest_cut(mesh: &NaniteMesh, resident: impl Fn(u32) -> bool) -> Vec<u32> {
    let is_shared = mesh.coarsest().is_some();
    let is_here = |c: &GpuClusterHeader| is_shared && is_root(c) || resident(c.page);
    let drawn = |c: &GpuClusterHeader| is_here(c) && !(c.child_page != NONE && resident(c.child_page));
    (0..).zip(&mesh.clusters).filter(|(_, c)| drawn(c)).map(|(id, _)| id).collect()
}

/// The fixture's sheet seen from above, in whole grid steps. Less than all of it is a hole.
fn covered(mesh: &NaniteMesh, clusters: &[u32]) -> i64 {
    let mut area = 0;
    for id in clusters {
        let cluster = ClusterReader::new(mesh.cluster_words(*id), &mesh.clusters[*id as usize]).unwrap();
        for t in 0..cluster.triangle_count() {
            let [a, b, c] = cluster.triangle(t).vertices.map(|v| cluster.grid(v.into()).map(i64::from));
            area += (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
        }
    }
    area
}

/// Runs the streamer without a GPU while the camera wants everything, and returns the resident pages.
/// After every frame the picture has to be whole.
fn stream(asset: &Arc<Troubled>, residency: &mut Residency<Block>, frames: Range<u32>) -> Vec<u32> {
    let whole = covered(&asset.mesh, &[0, 1]);
    let shared: Arc<dyn MeshAsset> = asset.clone();
    let pages = asset.mesh.pages.len() as u32;
    let roots = roots_of(&asset.mesh);
    let mut reader = Reader::default();
    let mut arrivals = vec![];
    for frame in frames {
        let mut room = residency.room(frame);
        for page in 0..pages {
            residency.request(page, frame, &mut room, |read| reader.start(&InlineJobs, &shared, read));
        }
        reader.arrived(&mut arrivals);
        for a in arrivals.drain(..) {
            residency.finish(a.page, a.ticket, a.block, a.fault, frame);
        }
        residency.upload(frame, UPLOADS, |_| {});
        if roots.iter().all(|page| residency.is_resident(*page)) {
            let cut = finest_cut(&asset.mesh, |page| residency.is_resident(page));
            assert_eq!(covered(&asset.mesh, &cut), whole, "a hole in frame {frame}");
        }
    }
    (0..pages).filter(|page| residency.is_resident(*page)).collect()
}

fn roots_of(mesh: &NaniteMesh) -> Vec<u32> {
    if mesh.coarsest().is_some() { vec![] } else { root_pages(mesh) }
}

fn residency_of(asset: &Troubled, slots: u32) -> Residency<Block> {
    let mut residency = Residency::new(slots);
    residency.register(0, 0, asset.pages(), asset.page_parents(), &roots_of(&asset.mesh));
    residency
}

#[test]
fn corrupt_page_keeps_the_coarse_level() {
    let asset = Troubled::new(three_levels(), &[1], &[]);
    let mut residency = residency_of(&asset, 8);
    assert_eq!(stream(&asset, &mut residency, 1..2_000), [0]);
    assert_eq!(asset.reads()[..2], [1, 1], "a damaged page is read once and never again");
    assert!(residency.is_broken(1) && !residency.is_broken(0));

    // Damage in one fine page leaves the rest as fine as it can be.
    let asset = Troubled::new(three_levels(), &[3], &[]);
    assert_eq!(stream(&asset, &mut residency_of(&asset, 8), 1..100), [0, 1, 2]);

    // The page the coarsest level was cut out of is one like any other.
    let asset = Troubled::new(three_levels(), &[0], &[]);
    assert_eq!(stream(&asset, &mut residency_of(&asset, 8), 1..100), [0; 0]);
}

#[test]
fn a_coarsest_level_on_two_pages_stays_and_leaves_no_holes() {
    let asset = Troubled::new(roots_on_two_pages(), &[], &[]);
    assert_eq!(stream(&asset, &mut residency_of(&asset, 8), 1..100), [0, 1, 2, 3, 4]);
    // Two of three slots are taken for good, and the last one changes hands or doesn't.
    let mut residency = residency_of(&asset, 3);
    assert_eq!(stream(&asset, &mut residency, 1..2_000)[..2], [0, 1]);
}

#[test]
fn a_disk_that_comes_back_brings_the_detail_back() {
    let asset = Troubled::new(three_levels(), &[], &[1, 2, 3]);
    let mut residency = residency_of(&asset, 8);
    assert_eq!(stream(&asset, &mut residency, 1..1_000), [0]);
    assert!(asset.reads()[1] < 12, "it is not asked every frame: {:?}", asset.reads());
    asset.missing.lock().unwrap().clear();
    assert_eq!(stream(&asset, &mut residency, 1_000..3_000), [0, 1, 2, 3]);
}

/// Pieces of something that breaks, as far as the streamer can tell: a sheet with waves on it of 80,000 triangles.
fn pieces() -> NaniteMesh {
    use horizon_nanite::mesh3d::rig::Rig;
    use horizon_nanite::mesh3d::{MaterialSlot, TriMesh};
    const SIDE: u32 = 200;
    let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("stone")], ..Default::default() };
    for at in 0..(SIDE + 1) * (SIDE + 1) {
        let [x, z] = [at % (SIDE + 1), at / (SIDE + 1)].map(|v| v as f32 / SIDE as f32 * 2.0 - 1.0);
        let wave = |v: f32| (v * 37.0).sin() * 0.03 + (v * 91.0).cos() * 0.01;
        mesh.positions.push(glam::Vec3::new(x, wave(x) + wave(z + 0.3), z));
        mesh.normals.push(glam::Vec3::Y);
        mesh.uvs.push(glam::Vec2::new(x, z));
    }
    for at in 0..SIDE * SIDE {
        let a = at / SIDE * (SIDE + 1) + at % SIDE;
        mesh.indices.extend([[a, a + SIDE + 1, a + 1], [a + 1, a + SIDE + 1, a + SIDE + 2]]);
    }
    mesh.triangle_slots = vec![0; mesh.indices.len()];
    let mut mesh = horizon_nanite::cook(&mesh, &Default::default(), &horizon_nanite::SerialJobs).unwrap();
    mesh.rig = Some(Arc::new(Rig { beside: vec![1], ..Default::default() }));
    mesh
}

#[test]
fn what_a_page_needs_has_errors_at_least_as_large() {
    let mesh = pieces();
    let errors = ahead::errors(&mesh);
    assert!(errors.len() > 2 * AT_HAND as usize, "{} pages", errors.len());
    assert_eq!(errors[0], f32::INFINITY);
    for (page, record) in mesh.pages.iter().enumerate() {
        let parents = &mesh.page_parents[record.first_parent as usize..][..record.parent_count as usize];
        assert!(parents.iter().all(|parent| errors[*parent as usize] >= errors[page]), "page {page}");
        assert!(errors[page] > 0.0);
    }
}

/// Run with `HORIZON_GPU_TEST=1 cargo test -p horizon-render3d -- --ignored`.
#[cfg(not(target_arch = "wasm32"))]
mod on_the_gpu {
    use horizon_graphics::GraphicsDevice;

    use super::*;
    use crate::frame::FrameContext;
    use crate::resources::{Capacity, ViewResources};
    use crate::{Caps3D, HardwareRaster, MeshHandle, Settings3D, SoftwareRaster, View3D};

    struct Bench {
        gpu: Gpu,
        scene: SceneResources,
        targets: ViewResources,
        stream: Stream,
        world: RenderWorld3D,
        frame: u32,
    }

    impl Bench {
        fn new(change: impl FnOnce(&mut Capacity)) -> Self {
            assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
            let device = pollster::block_on(GraphicsDevice::headless()).unwrap();
            let gpu = Gpu { device: device.device.clone(), queue: device.queue.clone(), caps: Caps3D::default(), inputs: Default::default(), start: Default::default() };
            let mut capacity = Capacity::new(&Settings3D::low(), &gpu.caps);
            change(&mut capacity);
            let world = RenderWorld3D { views: vec![View3D::default()], ..Default::default() };
            Self {
                scene: SceneResources::new(&gpu, capacity),
                targets: ViewResources::new(&gpu, [16, 16], 1),
                stream: Stream { reserve: 0, ..Stream::new(&gpu) },
                world,
                gpu,
                frame: 0,
            }
        }

        /// One frame in which the shaders ask for these virtual pages.
        fn frame(&mut self, asked: &[u32]) {
            self.frame += 1;
            let jobs: Arc<dyn PageJobs> = Arc::new(InlineJobs);
            self.stream.prepare(&self.gpu, &mut self.scene, &self.world, &jobs);
            self.world.meshes.clear();
            let queue = &self.gpu.queue;
            let requests: Vec<[u32; 2]> = asked.iter().map(|page| [*page, 1.0f32.to_bits()]).collect();
            queue.write_buffer(
                &self.scene.counters,
                u64::from(C_REQUESTS) * 4,
                bytemuck::bytes_of(&(asked.len() as u32)),
            );
            queue.write_buffer(&self.scene.requests, 0, bytemuck::cast_slice(&requests));
            for page in asked {
                let at = u64::from(self.scene.capacity.virtual_pages + page) * 4;
                queue.write_buffer(&self.scene.page_table, at, bytemuck::bytes_of(&self.frame));
            }
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: crate::frame::Commands::new(&self.gpu, &mut encoder),
                scene: &mut self.scene,
                targets: &mut self.targets,
                world: &self.world,
                view: &self.world.views[0],
                view_index: 0,
                frame: self.frame,
                bvh_levels: self.stream.bvh_levels(),
                hardware: HardwareRaster::VertexPulling,
                software: SoftwareRaster::Off,
            };
            self.stream.upload(&mut ctx);
            self.stream.read_back(&mut ctx);
            drop(ctx);
            self.gpu.queue.submit([encoder.finish()]);
            // Only the test waits, so that the next frame has this one's report.
            self.wait();
        }

        /// Not for ever, because a GPU that hangs would keep the test from failing.
        fn wait(&self) {
            let timeout = Some(std::time::Duration::from_secs(60));
            self.gpu.device.poll(horizon_gpu::PollType::Wait { submission_index: None, timeout }).expect("the GPU answers");
        }

        fn read<T: bytemuck::Pod>(&self, buffer: &horizon_gpu::Buffer, first: u32, count: usize) -> Vec<T> {
            let bytes = (count * size_of::<T>()) as u64;
            let copy = self.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: None,
                size: bytes,
                usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, u64::from(first) * size_of::<T>() as u64, &copy, 0, bytes);
            self.gpu.queue.submit([encoder.finish()]);
            copy.map_async(horizon_gpu::MapMode::Read, .., Result::unwrap);
            self.wait();
            bytemuck::pod_collect_to_vec(&copy.get_mapped_range(..).unwrap())
        }

        /// How many are resident, and how many missing.
        fn pages(&self) -> [u32; 2] {
            let stats = self.stream.stats();
            [stats.pages_resident, stats.pages_missing]
        }

        fn record(&self, handle: u32) -> GpuMesh {
            self.read(&self.scene.meshes, handle, 1)[0]
        }

        /// Whether each of a mesh's pages is in the heap, after checking that what is there are the page's words.
        fn present(&self, first_page: u32, mesh: &NaniteMesh) -> Vec<bool> {
            let starts: Vec<u32> = self.read(&self.scene.page_table, first_page, mesh.pages.len());
            for (page, start) in (0..).zip(&starts).filter(|(_, start)| **start != NONE) {
                // Behind what a page uses its slot keeps what an earlier page left there.
                let used = mesh.pages[page as usize].bytes.div_ceil(4) as usize;
                let words: Vec<u32> = self.read(&self.scene.geometry_heap, *start, used);
                assert!(words == mesh.page_words(page)[..used], "page {page} at word {start}");
            }
            starts.iter().map(|start| *start != NONE).collect()
        }

        /// Where a mesh's coarsest level starts in the heap, after the same check. Its number is the one behind the
        /// mesh's pages.
        fn coarsest(&self, first_page: u32, mesh: &NaniteMesh) -> u32 {
            let start = self.read::<u32>(&self.scene.page_table, first_page + mesh.pages.len() as u32, 1)[0];
            assert_ne!(start, NONE);
            let expected = mesh.coarsest().unwrap().words;
            let words: Vec<u32> = self.read(&self.scene.geometry_heap, start, expected.len());
            assert!(words == expected, "the coarsest level at word {start}");
            start
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn requested_pages_reach_the_heap_and_the_table() {
        let mut bench = Bench::new(|_| {});
        let scope = bench.gpu.device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
        let mesh = three_levels();
        for handle in [5, 6] {
            bench.world.meshes.push((MeshHandle(handle), Arc::new(mesh.clone())));
        }
        // Both are drawn from the first frame on, without a read, and from one page.
        bench.frame(&[]);
        assert_eq!(bench.stream.bvh_levels(), 2);
        assert_eq!(bench.present(0, &mesh), [false; 4]);
        let (a, b) = (bench.coarsest(0, &mesh), bench.coarsest(5, &mesh));
        assert!(a != b && a / PAGE_WORDS == b / PAGE_WORDS, "they start at words {a} and {b}");
        assert_eq!(bench.pages(), [1, 0]);
        assert_eq!((bench.record(5).bvh_base, bench.record(5).cluster_base), (1, 0));
        assert_eq!((bench.record(6).bvh_base, bench.record(6).cluster_base), (3, 14));
        let headers: Vec<GpuClusterHeader> = bench.read(&bench.scene.headers, 14, 14);
        assert_eq!((headers[0].page, headers[0].child_page), (9, 6));
        assert_eq!((headers[2].page, headers[2].child_page, headers[6].child_page), (6, 7, NONE));

        // Page 3 of the second mesh. Page 1, which it depends on, comes along, and so does page 0 for that one.
        for _ in 0..4 {
            bench.frame(&[8]);
        }
        assert_eq!(bench.present(5, &mesh), [true, true, false, true]);
        assert_eq!(bench.present(0, &mesh), [false; 4]);
        assert_eq!(bench.pages(), [4, 0]);
        assert_eq!(bench.stream.counters(0).unwrap()[C_REQUESTS as usize], 1);
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_mesh_is_replaced_only_when_the_new_one_is_complete() {
        // Small buffers, so they have to grow, and a heap that has to make room.
        let mut bench = Bench::new(|c| (c.headers, c.bvh_nodes, c.heap_pages) = (16, 2, 5));
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        assert_eq!(bench.present(0, &mesh), [true; 4]);
        let old = bench.record(0);

        // The coarsest level of one names a vertex that isn't there, and half of the other's can't be read.
        let mut damaged = mesh.clone();
        let end = mesh.coarsest().unwrap().words.len();
        damaged.page_data[end - 1] = u32::MAX;
        let half = Troubled::new(roots_on_two_pages(), &[1], &[]);
        for mesh in [Arc::new(damaged) as Arc<dyn MeshAsset>, half] {
            bench.world.meshes.push((MeshHandle(0), mesh));
            for _ in 0..5 {
                bench.frame(&[]);
            }
            assert_eq!(bench.record(0), old, "a damaged mesh replaces nothing");
        }
        assert!(bench.scene.capacity.headers >= 28 && bench.scene.generation() > 0);
        let headers: Vec<GpuClusterHeader> = bench.read(&bench.scene.headers, 0, 14);
        let mut expected = mesh.clusters.clone();
        expected[..2].iter_mut().for_each(|root| root.page = 4);
        assert_eq!(headers, expected, "growing keeps what was there");

        // A sound one comes with all of its pages, though nobody has asked for them, or it would look coarse for some frames.
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        let taken = (1..PATIENCE).find(|_| {
            bench.frame(&[]);
            bench.record(0).cluster_base != old.cluster_base
        });
        assert!(taken.is_some(), "it waits for pages that don't come");
        assert_eq!(bench.present(5, &mesh), [true; 4], "in frame {taken:?}");
        assert_eq!(bench.read::<u32>(&bench.scene.page_table, 0, 5), [NONE; 5], "the old one is gone");
        bench.coarsest(5, &mesh);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_page_that_cannot_be_read_holds_nothing_up_for_ever() {
        let mut bench = Bench::new(|_| {});
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        bench.frame(&[]);
        let old = bench.record(0);
        bench.world.meshes.push((MeshHandle(0), Troubled::new(mesh.clone(), &[], &[2])));
        for frame in 0..PATIENCE + 2 {
            bench.frame(&[]);
            assert!(frame > PATIENCE / 2 || bench.record(0) == old, "it came without a page in frame {frame}");
        }
        assert_ne!(bench.record(0).cluster_base, old.cluster_base);
    }

    /// What two scenes have in common stays on the card with its fine pages, and the rest goes after a while.
    #[test]
    #[ignore = "needs a GPU"]
    fn the_next_scene_draws_what_it_shares_at_once() {
        let mut bench = Bench::new(|_| {});
        let [both, first] = [(); 2].map(|()| Arc::new(three_levels()));
        bench.world.meshes.push((MeshHandle(0), first.clone()));
        bench.world.meshes.push((MeshHandle(1), both.clone()));
        for _ in 0..5 {
            bench.frame(&[2, 3, 7, 8]);
        }
        assert_eq!([bench.present(0, &first), bench.present(5, &both)], [[true; 4]; 2]);
        let (old, came) = (bench.record(1), bench.stream.came());

        // It has other handles there, and the first one is of a mesh that nobody knew.
        bench.stream.leave(&bench.gpu, &bench.scene);
        assert_eq!([0, 1].map(|handle| bench.record(handle).bvh_base), [0; 2], "nothing is drawn");
        bench.world.meshes.push((MeshHandle(0), Arc::new(roots_on_two_pages())));
        bench.world.meshes.push((MeshHandle(7), both.clone()));
        bench.frame(&[]);
        assert_eq!(bench.record(7), old, "in the first frame, from the same place");
        assert_eq!((bench.present(5, &both), bench.stream.came()), (vec![true; 4], came), "nothing was read again");
        for _ in 0..LEFT_FOR + 2 {
            bench.frame(&[]);
        }
        assert_eq!(bench.present(0, &first), [false; 4], "nobody wanted it");
        assert_eq!((bench.present(5, &both), bench.stream.left.len()), (vec![true; 4], 0));

        // A mesh with the same content that was loaded once more is another one.
        bench.stream.leave(&bench.gpu, &bench.scene);
        bench.world.meshes.push((MeshHandle(7), Arc::new(three_levels())));
        bench.frame(&[]);
        assert_ne!(bench.record(7).cluster_base, old.cluster_base);
    }

    /// With a page for each coarsest level only three of these meshes would ever be drawn.
    #[test]
    #[ignore = "needs a GPU"]
    fn many_meshes_are_drawn_from_a_heap_of_few_pages() {
        let mut bench = Bench::new(|c| c.heap_pages = 3);
        let (small, large) = (three_levels(), roots_on_two_pages());
        bench.world.meshes.push((MeshHandle(0), Arc::new(large.clone())));
        bench
            .world
            .meshes
            .extend((1..40).map(|handle| (MeshHandle(handle), Arc::new(small.clone()) as Arc<dyn MeshAsset>)));
        // Everybody asks for the finest pages of the first small mesh all the time, and there is no room for them.
        for _ in 0..20 {
            bench.frame(&[5 + 2, 5 + 3]);
        }
        for handle in 0..40 {
            assert_ne!(bench.record(handle).bvh_base, 0, "mesh {handle} is not drawn");
        }
        assert_eq!(bench.present(0, &large), [true, true, false, false, false]);
        for mesh in 0..39 {
            bench.coarsest(5 + mesh * 5, &small);
        }
        assert_eq!(bench.pages(), [3, 2]);
    }

    /// Two hundred things that may break stand near the camera, and there is room for the finest pages of a few.
    #[test]
    #[ignore = "needs a GPU"]
    fn what_may_break_has_its_pages_ahead_within_a_limit() {
        use crate::{MeshHandle, Soon};
        const THINGS: u32 = 200;
        let mesh = Arc::new(pieces());
        let of_each = mesh.pages.len() as u32;
        let mut bench = Bench::new(|c| (c.heap_pages, c.virtual_pages) = (THINGS * AT_HAND + 400, THINGS * of_each + 100));
        let eye = bench.world.views[0].camera.position;
        let soon = |i: u32| Soon {
            id: u64::from(i) + 1000,
            mesh: MeshHandle(i),
            middle: eye + glam::Vec3::X * (2.1 + i as f32 * 0.0005),
            radius: 2.0,
            scale: 1.0,
            now: false,
        };
        bench.world.meshes.extend((0..THINGS).map(|i| (MeshHandle(i), mesh.clone() as Arc<dyn MeshAsset>)));
        // Something that is in view all the time, and comes first.
        let seen = Arc::new(three_levels());
        bench.world.meshes.push((MeshHandle(THINGS), seen.clone()));
        let first_seen = THINGS * of_each;
        bench.world.soon = (0..THINGS).map(soon).collect();
        let limit = bench.scene.most_heap_pages / ahead::SHARE;
        assert!(limit > of_each && limit < THINGS * (of_each - AT_HAND) / 4, "{limit} pages, {of_each} for each");
        let mut all = 0;
        for frame in 0..80 {
            bench.frame(&[first_seen + 2, first_seen + 3]);
            all = bench.stream.ahead_of_view.pages;
            assert!(all <= limit, "{all} pages of {limit} in frame {frame}");
            assert!(bench.pages()[0] <= THINGS * AT_HAND + limit + 5, "{:?} in frame {frame}", bench.pages());
        }
        let ready = bench.stream.ready().to_vec();
        println!("{} things of {THINGS} are ready, with {all} pages of {limit}, {of_each} for each", ready.len());
        assert_eq!(all, limit);
        assert!(!ready.is_empty() && ready.len() < THINGS as usize);
        assert_eq!(ready, (1000..1000 + ready.len() as u64).collect::<Vec<_>>(), "the nearest ones");
        assert_eq!(bench.present(first_seen, &seen), [true; 4]);
        assert_eq!(bench.pages()[1], 0, "nobody sees that anything is missing");

        // One far back in the list breaks, and has its pages a few frames later.
        let last = Soon { now: true, ..soon(THINGS - 1) };
        bench.world.soon.pop();
        bench.world.soon.insert(0, last);
        let waited = (1..60).find(|_| {
            bench.frame(&[first_seen + 2, first_seen + 3]);
            bench.stream.ready().contains(&last.id)
        });
        println!("the last one waits for {waited:?} frames");
        assert!(waited.is_some_and(|frames| frames <= 6), "{waited:?}");

        // Who has gone away keeps nothing.
        bench.world.soon.clear();
        bench.frame(&[]);
        assert_eq!((bench.stream.ahead_of_view.pages, bench.stream.ready().len()), (0, 0));
    }

    /// The preset allows a single page, which would leave one of the two out.
    #[test]
    #[ignore = "needs a GPU"]
    fn the_coarsest_levels_have_room_whatever_the_preset_allows() {
        let mut bench = Bench::new(|c| c.heap_pages = 1);
        bench.world.meshes.push((MeshHandle(0), Arc::new(roots_on_two_pages())));
        bench.world.meshes.push((MeshHandle(1), Arc::new(three_levels())));
        for _ in 0..5 {
            bench.frame(&[2]);
        }
        assert!([0, 1].iter().all(|handle| bench.record(*handle).bvh_base != 0));
        bench.stream.count_free(&bench.scene);
        assert_eq!((bench.scene.most_heap_pages, bench.stream.stats().pages_free), (3, 0));
        assert_eq!(bench.pages(), [3, 1]);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn the_heap_grows_and_keeps_its_pages() {
        let mut bench = Bench::new(|c| c.heap_pages = 1);
        bench.scene.most_heap_pages = 100;
        bench.world.views[0].covered = true;
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        // Rounded up to a whole step, but not past the end.
        assert_eq!(bench.scene.capacity.heap_pages, 100);
        assert_eq!(bench.present(0, &mesh), [true; 4], "growing loses no page");
        bench.coarsest(0, &mesh);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_heap_made_ahead_takes_over_in_a_later_frame_with_all_pages() {
        let mut bench = Bench::new(|c| c.heap_pages = 1);
        bench.scene.most_heap_pages = 100;
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        bench.frame(&[2, 3]);
        assert_eq!(bench.scene.capacity.heap_pages, 1, "the frame that asks for it doesn't wait");
        for _ in 0..8 {
            bench.frame(&[2, 3]);
        }
        assert_eq!(bench.scene.capacity.heap_pages, 100);
        assert_eq!(bench.present(0, &mesh), [true; 4], "growing loses no page");
        bench.coarsest(0, &mesh);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_preset_change_rejects_an_oversized_heap_in_flight() {
        let mut bench = Bench::new(|c| c.heap_pages = 1);
        bench.scene.most_heap_pages = 100;
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        bench.frame(&[2, 3]);
        assert!(bench.stream.larger.is_some());
        bench.stream.allow(&bench.gpu, &mut bench.scene, 5);
        for _ in 0..8 {
            bench.frame(&[2, 3]);
            assert!(bench.scene.capacity.heap_pages <= 5);
        }
        assert_eq!(bench.scene.capacity.heap_pages, 5);
        assert_eq!(bench.present(0, &mesh), [true; 4]);
        bench.coarsest(0, &mesh);
    }

    /// As when a player chooses a lower preset, and then the first one again.
    #[test]
    #[ignore = "needs a GPU"]
    fn the_heap_gets_smaller_with_the_preset_and_larger_again() {
        let mut bench = Bench::new(|c| c.heap_pages = 100);
        bench.stream.reserve = 0;
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        assert_eq!(bench.present(0, &mesh), [true; 4]);
        bench.stream.allow(&bench.gpu, &mut bench.scene, 5);
        bench.frame(&[2, 3]);
        assert_eq!(bench.scene.capacity.heap_pages, 5);
        assert_eq!(bench.present(0, &mesh), [true; 4], "all of them fit, so none goes");
        bench.stream.allow(&bench.gpu, &mut bench.scene, 2);
        for _ in 0..30 {
            bench.frame(&[]);
        }
        assert!(bench.scene.capacity.heap_pages < 5);
        let left = bench.present(0, &mesh);
        assert!(left[0] && left.contains(&false), "the finest go, and the coarsest stays: {left:?}");
        bench.coarsest(0, &mesh);
        bench.stream.allow(&bench.gpu, &mut bench.scene, 100);
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        assert_eq!(bench.present(0, &mesh), [true; 4]);
        bench.coarsest(0, &mesh);
    }
}
