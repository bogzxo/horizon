use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use horizon_nanite::fixtures::three_levels;
use horizon_nanite::payload::ClusterReader;
use horizon_nanite::{NaniteMesh, PageSource};

use super::*;
use crate::InlineJobs;

/// The fixture on a disk that has trouble with some of its pages.
struct Troubled {
    mesh: NaniteMesh,
    damaged: Vec<u32>,
    missing: Mutex<Vec<u32>>,
    reads: [AtomicU32; 4],
}

impl Troubled {
    fn new(damaged: &[u32], missing: &[u32]) -> Arc<Self> {
        let reads = Default::default();
        Arc::new(Self { mesh: three_levels(), damaged: damaged.into(), missing: Mutex::new(missing.into()), reads })
    }
    fn reads(&self) -> [u32; 4] {
        [0, 1, 2, 3].map(|page: usize| self.reads[page].load(Ordering::Relaxed))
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
}

/// Clusters the shader draws when every group wants to be refined, and only what is resident can be.
fn finest_cut(mesh: &NaniteMesh, resident: impl Fn(u32) -> bool) -> Vec<u32> {
    let drawn = |c: &GpuClusterHeader| resident(c.page) && !(c.child_page != NONE && resident(c.child_page));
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
    let mut reader = Reader::default();
    let mut arrivals = vec![];
    for frame in frames {
        let mut room = residency.room(frame);
        for page in 0..4 {
            residency.request(page, frame, &mut room, |read| reader.start(&InlineJobs, &shared, read));
        }
        reader.arrived(&mut arrivals);
        for a in arrivals.drain(..) {
            residency.finish(a.page, a.ticket, a.block, a.fault, frame);
        }
        residency.upload(frame, UPLOADS, |_| {});
        if residency.is_resident(0) {
            let cut = finest_cut(&asset.mesh, |page| residency.is_resident(page));
            assert_eq!(covered(&asset.mesh, &cut), whole, "a hole in frame {frame}");
        }
    }
    (0..4).filter(|page| residency.is_resident(*page)).collect()
}

fn residency_of(asset: &Troubled) -> Residency<Block> {
    let mut residency = Residency::new(8);
    residency.register(0, 0, asset.pages(), asset.page_parents(), &[0]);
    residency
}

#[test]
fn corrupt_page_keeps_the_coarse_level() {
    let asset = Troubled::new(&[1], &[]);
    let mut residency = residency_of(&asset);
    assert_eq!(stream(&asset, &mut residency, 1..2_000), [0]);
    assert_eq!(asset.reads()[..2], [1, 1], "a damaged page is read once and never again");
    assert!(residency.is_broken(1) && !residency.is_broken(0));

    // Damage in one fine page leaves the rest as fine as it can be.
    let asset = Troubled::new(&[3], &[]);
    assert_eq!(stream(&asset, &mut residency_of(&asset), 1..100), [0, 1, 2]);
}

#[test]
fn a_disk_that_comes_back_brings_the_detail_back() {
    let asset = Troubled::new(&[], &[1, 2, 3]);
    let mut residency = residency_of(&asset);
    assert_eq!(stream(&asset, &mut residency, 1..1_000), [0]);
    assert!(asset.reads()[1] < 12, "it is not asked every frame: {:?}", asset.reads());
    asset.missing.lock().unwrap().clear();
    assert_eq!(stream(&asset, &mut residency, 1_000..3_000), [0, 1, 2, 3]);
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
            let gpu = Gpu { device: device.device.clone(), queue: device.queue.clone(), caps: Caps3D::default() };
            let mut capacity = Capacity::new(&Settings3D::low(), &gpu.caps);
            change(&mut capacity);
            let world = RenderWorld3D { views: vec![View3D::default()], ..Default::default() };
            Self {
                scene: SceneResources::new(&gpu, capacity),
                targets: ViewResources::new(&gpu, [16, 16], 1),
                stream: Stream::new(&gpu),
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
                encoder: &mut encoder,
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
            self.gpu.queue.submit([encoder.finish()]);
            // Only the test waits, so that the next frame has this one's report.
            self.wait();
        }

        /// Not for ever, because a GPU that hangs would keep the test from failing.
        fn wait(&self) {
            let timeout = Some(std::time::Duration::from_secs(60));
            self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout }).expect("the GPU answers");
        }

        fn read<T: bytemuck::Pod>(&self, buffer: &wgpu::Buffer, first: u32, count: usize) -> Vec<T> {
            let bytes = (count * size_of::<T>()) as u64;
            let copy = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, u64::from(first) * size_of::<T>() as u64, &copy, 0, bytes);
            self.gpu.queue.submit([encoder.finish()]);
            copy.map_async(wgpu::MapMode::Read, .., Result::unwrap);
            self.wait();
            bytemuck::pod_collect_to_vec(&copy.get_mapped_range(..).unwrap())
        }

        fn record(&self, handle: u32) -> GpuMesh {
            self.read(&self.scene.meshes, handle, 1)[0]
        }

        /// The slots of a mesh's pages, after checking that each holds the page's words.
        fn slots(&self, first_page: u32, mesh: &NaniteMesh) -> Vec<u32> {
            let slots: Vec<u32> = self.read(&self.scene.page_table, first_page, mesh.pages.len());
            for (page, slot) in (0..).zip(&slots).filter(|(_, slot)| **slot != NONE) {
                let words: Vec<u32> = self.read(&self.scene.geometry_heap, slot * PAGE_WORDS, PAGE_WORDS as usize);
                assert!(words == mesh.page_words(page), "page {page} in slot {slot}");
            }
            slots
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn requested_pages_reach_the_heap_and_the_table() {
        let mut bench = Bench::new(|_| {});
        let scope = bench.gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mesh = three_levels();
        for handle in [5, 6] {
            bench.world.meshes.push((MeshHandle(handle), Arc::new(mesh.clone())));
        }
        bench.frame(&[]);
        assert_eq!((bench.stream.bvh_levels(), bench.record(5)), (2, GpuMesh::zeroed()));
        bench.frame(&[]);
        let present =
            |bench: &Bench, first| bench.slots(first, &mesh).iter().map(|slot| *slot != NONE).collect::<Vec<_>>();
        assert_eq!(present(&bench, 0), [true, false, false, false]);
        assert_eq!((bench.record(5).bvh_base, bench.record(5).cluster_base), (1, 0));
        assert_eq!((bench.record(6).bvh_base, bench.record(6).cluster_base), (3, 14));
        let headers: Vec<GpuClusterHeader> = bench.read(&bench.scene.headers, 14, 14);
        assert_eq!((headers[0].page, headers[0].child_page, headers[6].child_page), (4, 5, NONE));

        // Page 3 of the second mesh. Page 1, which it depends on, comes along.
        for _ in 0..4 {
            bench.frame(&[7]);
        }
        assert_eq!(present(&bench, 4), [true, true, false, true]);
        assert_eq!(present(&bench, 0), [true, false, false, false]);
        assert_eq!(bench.stream.stats(), StreamStats { pages_resident: 4, pages_missing: 0 });
        assert_eq!(bench.stream.counters(0).unwrap()[C_REQUESTS as usize], 1);
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_mesh_is_replaced_only_when_the_new_one_is_complete() {
        // Small buffers, so they have to grow, and a heap that has to make room.
        let mut bench = Bench::new(|c| (c.headers, c.bvh_nodes, c.heap_pages) = (16, 2, 4));
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        assert!(bench.slots(0, &mesh).iter().all(|slot| *slot != NONE));
        let old = bench.record(0);

        bench.world.meshes.push((MeshHandle(0), Troubled::new(&[0], &[])));
        for _ in 0..5 {
            bench.frame(&[]);
        }
        assert_eq!(bench.record(0), old, "a damaged mesh replaces nothing");
        assert!(bench.scene.capacity.headers >= 28 && bench.scene.generation() > 0);
        let headers: Vec<GpuClusterHeader> = bench.read(&bench.scene.headers, 0, 14);
        assert_eq!(headers, mesh.clusters, "growing keeps what was there");

        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[]);
        }
        assert_ne!(bench.record(0).cluster_base, old.cluster_base);
        assert_eq!(bench.slots(0, &mesh), [NONE; 4], "the old one is gone");
        assert_ne!(bench.slots(4, &mesh)[0], NONE);
        assert_eq!(bench.stream.stats().pages_resident, 1);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn the_heap_grows_and_keeps_its_pages() {
        let mut bench = Bench::new(|c| c.heap_pages = 1);
        bench.scene.most_heap_pages = 100;
        let mesh = three_levels();
        bench.world.meshes.push((MeshHandle(0), Arc::new(mesh.clone())));
        for _ in 0..5 {
            bench.frame(&[2, 3]);
        }
        // Rounded up to a whole step, but not past the end.
        assert_eq!(bench.scene.capacity.heap_pages, 100);
        assert!(bench.slots(0, &mesh).iter().all(|slot| *slot != NONE), "growing loses no page");
    }
}
