//! A loading screen waits for geometry that is on its way, however slow the disk is, and not for geometry that can't come. Run with
//! `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib scene3d::tests::waits -- --ignored`.

use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::gpu::boulder;
use super::*;
use crate::assets3d::CookTicket;
use crate::graphics::GraphicsDevice;
use crate::render3d::nanite::{Coarsest, NaniteMesh, PageSource, PlantSway};
use crate::scene3d::link::SceneRenderer3D;
use crate::scene3d::meshes::{MeshLibrary3D, MeshState3D};

/// What the disk does that the stones lie on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Disk {
    Quick,
    /// It has to start turning, and takes longer for its first pages than a loading screen waits for what can't come.
    Slow,
    /// Only the coarsest level of a stone can be read.
    Damaged,
}

/// A stone with pages of its own, like every other.
struct Stone {
    mesh: Arc<NaniteMesh>,
    disk: Disk,
    reads: Arc<AtomicU32>,
}

impl PageSource for Stone {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        match self.disk {
            Disk::Quick => {}
            Disk::Slow if self.reads.fetch_add(1, Ordering::Relaxed) < 4 => std::thread::sleep(Duration::from_millis(1_800)),
            Disk::Slow => {}
            Disk::Damaged => return Err(io::ErrorKind::InvalidData.into()),
        }
        self.mesh.read_page(page, into)
    }
}

impl MeshAsset for Stone {
    fn header(&self) -> &HMeshHeader {
        self.mesh.header()
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        self.mesh.clusters()
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        self.mesh.bvh()
    }
    fn pages(&self) -> &[HMeshPage] {
        self.mesh.pages()
    }
    fn page_parents(&self) -> &[u32] {
        self.mesh.page_parents()
    }
    fn coarsest(&self) -> Option<Coarsest<'_>> {
        self.mesh.coarsest()
    }
}

/// Every file is another stone.
struct Stones(Vec<ReadyMesh3D>, Box<dyn Fn() -> ReadyMesh3D + Send>);

impl MeshLibrary3D for Stones {
    fn request(&mut self, _: MeshSource, _: Option<PlantSway>) -> CookTicket {
        self.0.push(self.1());
        CookTicket(self.0.len() as u64)
    }
    fn replace(&mut self, _: CookTicket, _: MeshSource, _: Keep) -> bool {
        false
    }
    fn is_replacing(&self, _: CookTicket) -> bool {
        false
    }
    fn state(&self, ticket: CookTicket) -> MeshState3D {
        MeshState3D::Ready(self.0[ticket.0 as usize - 1].clone())
    }
    fn version(&self) -> u64 {
        0
    }
    fn release(&mut self, _: CookTicket) {}
}

/// What a scene had when its loading screen went.
#[derive(Debug)]
struct Shown {
    seconds: f32,
    resident: u32,
    missing: u32,
    goes_without: bool,
    /// Seconds from the first frame with as many pages as there were in the end.
    after_the_last: f32,
}

/// Sixty stones side by side, all of them in view, with an error so small that they need nearly all of their pages.
fn show(device: &GraphicsDevice, mesh: &Arc<NaniteMesh>, room: u64, disk: Disk) -> Shown {
    let reads = Arc::new(AtomicU32::new(0));
    let mesh = mesh.clone();
    let stone = move || ready(Arc::new(Stone { mesh: mesh.clone(), disk, reads: reads.clone() }));
    let library = Meshes3D::shared(Arc::new(Mutex::new(Stones(vec![], Box::new(stone)))));
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&library));
    stage.move_to(stage.camera, Vec3::new(0.0, 0.0, 13.0));
    for i in 0..60 {
        let id = stage.mesh(Vec3::new((i % 10) as f32 * 2.2 - 9.9, (i / 10) as f32 * 2.2 - 5.5, 0.0));
        stage.world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new(&format!("stone{i}.glb"));
    }
    stage.extractor.cover(true);
    let settings = Settings3D { geometry_heap_bytes: room, threshold_px: 0.25, triangle_budget: 0, auto_exposure: false, ..Settings3D::default() };
    let view = ViewRequest3D { extent: [1280, 720], settings, ..Default::default() };
    let mut renderer = SceneRenderer3D::on(device);
    let started = Instant::now();
    let mut most = (0, started);
    loop {
        let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
        let mut encoder = device.encoder("stones");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let [resident, missing] = stage.extractor.pages();
        if resident > most.0 {
            most = (resident, Instant::now());
        }
        if stage.extractor.is_whole() {
            let [seconds, after_the_last] = [started, most.1].map(|since| since.elapsed().as_secs_f32());
            return Shown { seconds, resident, missing, goes_without: stage.extractor.goes_without_pages(), after_the_last };
        }
        assert!(started.elapsed() < Duration::from_secs(30), "{disk:?} with {room} bytes: it still waits with {resident} pages there and {missing} missing");
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_loading_screen_waits_for_a_slow_disk_but_not_for_a_full_memory() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let mesh = Arc::new(boulder());
    let [plenty, slow, full, damaged] = [(1 << 30, Disk::Quick), (1 << 30, Disk::Slow), (1, Disk::Quick), (1 << 30, Disk::Damaged)].map(|(room, disk)| {
        let shown = show(&device, &mesh, room, disk);
        println!("{disk:?} disk, room for {room} bytes: {shown:?}");
        shown
    });
    // Everything is there, and it is the same whatever the disk.
    assert!(plenty.missing == 0 && !plenty.goes_without && plenty.after_the_last < 1.0);
    assert!(plenty.resident > 300, "too few pages for the rest to say anything");
    assert!(slow.missing == 0 && !slow.goes_without && slow.seconds > 1.8, "nobody sees half a scene");
    assert!(slow.resident * 100 >= plenty.resident * 99, "nobody sees half a scene");
    // The memory holds a part of it. It is full, and then it takes a second or two.
    assert!(full.goes_without && full.resident * 2 < plenty.resident && full.resident > 100);
    assert!(full.after_the_last < 4.0, "nothing more could come for {} seconds", full.after_the_last);
    // The stones are there at their coarsest level.
    assert!(damaged.goes_without && damaged.missing > 0 && damaged.seconds < 6.0);
}
