//! Something breaks before the renderer has the geometry of its pieces, and nobody sees a hole. Run with
//! `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib scene3d::tests::ahead -- --ignored`, on another driver with
//! `WGPU_BACKEND`.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::assets3d::pieces::broken_up;
use crate::assets3d::{CookTicket, Whole};
use crate::core::threading::WorkScheduler;
use crate::graphics::GraphicsDevice;
use crate::physics3d::PiecePlace3D;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::{Coarsest, NaniteMesh, PageSource, PlantSway};
use crate::render3d::{GpuLayer, HeldStill};
use crate::scene3d::link::SceneRenderer3D;
use crate::scene3d::meshes::{MeshLibrary3D, MeshState3D};

const SIZE: [u32; 2] = [1280, 720];

/// Splits each triangle into four and gives the mesh waves, so that a coarser level of it is really coarser. Where a corner goes
/// depends on nothing but its place, so everything still fits together.
fn rough(mut mesh: TriMesh) -> TriMesh {
    for _ in 0..2 {
        let mut middles = HashMap::new();
        let old = std::mem::take(&mut mesh.indices);
        let slots = std::mem::take(&mut mesh.triangle_slots);
        for ([a, b, c], slot) in old.into_iter().zip(slots) {
            let mut middle = |a: u32, b: u32| {
                *middles.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                    let [a, b] = [a as usize, b as usize];
                    mesh.positions.push((mesh.positions[a] + mesh.positions[b]) * 0.5);
                    mesh.normals.push((mesh.normals[a] + mesh.normals[b]).normalize_or(mesh.normals[a]));
                    mesh.uvs.push((mesh.uvs[a] + mesh.uvs[b]) * 0.5);
                    // Both belong to the same piece.
                    mesh.influences.push(mesh.influences[a]);
                    if let Some(colors) = &mut mesh.colors {
                        colors.push(colors[a]);
                    }
                    mesh.positions.len() as u32 - 1
                })
            };
            let [ab, bc, ca] = [middle(a, b), middle(b, c), middle(c, a)];
            mesh.indices.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
            mesh.triangle_slots.extend([slot; 4]);
        }
    }
    for place in &mut mesh.positions {
        let at = *place * 11.0;
        *place += Vec3::new((at.y + at.z).sin(), (at.z - at.x).sin(), (at.x + at.y * 1.3).sin()) * 0.03;
    }
    mesh
}

/// From which page of the mesh on none comes for now.
struct Disk {
    stops_at: AtomicU32,
}

impl Disk {
    fn new(stops_at: u32) -> Self {
        Self { stops_at: AtomicU32::new(stops_at) }
    }
}

/// So many pages of something that breaks are always there, see `AT_HAND` in the renderer.
const AT_HAND: u32 = 4;

/// Pages that take their time.
struct Slow(Arc<NaniteMesh>, Arc<Disk>);

impl PageSource for Slow {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        let started = Instant::now();
        while page >= self.1.stops_at.load(Ordering::Acquire)
            && started.elapsed() < Duration::from_secs(60)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.0.read_page(page, into)
    }
}

impl MeshAsset for Slow {
    fn header(&self) -> &HMeshHeader {
        self.0.header()
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        self.0.clusters()
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        self.0.bvh()
    }
    fn pages(&self) -> &[HMeshPage] {
        self.0.pages()
    }
    fn page_parents(&self) -> &[u32] {
        self.0.page_parents()
    }
    fn coarsest(&self) -> Option<Coarsest<'_>> {
        self.0.coarsest()
    }
    fn rig(&self) -> Option<&Arc<crate::render3d::nanite::mesh3d::rig::Rig>> {
        self.0.rig()
    }
}

/// A shelf whose pieces lie on a slow disk.
struct Quarry {
    shelf: Shelf,
    pieces: HashMap<u64, ReadyMesh3D>,
}

impl MeshLibrary3D for Quarry {
    fn request(&mut self, source: MeshSource, sway: Option<PlantSway>) -> CookTicket {
        self.shelf.request(source, sway)
    }
    fn replace(&mut self, ticket: CookTicket, source: MeshSource, keep: Keep) -> bool {
        self.shelf.replace(ticket, source, keep)
    }
    fn is_replacing(&self, ticket: CookTicket) -> bool {
        self.shelf.is_replacing(ticket)
    }
    fn state(&self, ticket: CookTicket) -> MeshState3D {
        match &self.shelf.tickets[ticket.0 as usize - 1] {
            Some(MeshSource::Pieces(_)) => MeshState3D::Ready(self.pieces[&0].clone()),
            _ => self.shelf.state(ticket),
        }
    }
    fn version(&self) -> u64 {
        self.shelf.version()
    }
    fn release(&mut self, ticket: CookTicket) {
        self.shelf.release(ticket);
    }
}

/// Red, green and blue with 10 bits each.
type Picture = Vec<[u16; 3]>;

/// Pixels in the middle of spots that look other in `early` than in `later` and are more than 16 pixels wide. A chunk or a shadow that
/// is missing is one, and an outline that is a little coarser isn't.
fn holes(early: &Picture, later: &Picture) -> usize {
    let away = |(a, b): (&[u16; 3], &[u16; 3])| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
    let mut other: Vec<bool> = early.iter().zip(later).map(|pair| away(pair) > 192).collect();
    let [width, height] = SIZE.map(|size| size as usize);
    for _ in 0..8 {
        let before = other.clone();
        for (at, is_other) in other.iter_mut().enumerate() {
            let [x, y] = [at % width, at / width];
            let is_inside = x > 0 && y > 0 && x + 1 < width && y + 1 < height;
            *is_other &= is_inside && [at - 1, at + 1, at - width, at + width].iter().all(|next| before[*next]);
        }
    }
    other.iter().filter(|is_other| **is_other).count()
}

type Cooked = Option<(Arc<[String]>, Arc<NaniteMesh>)>;

/// What there was to see when a wall broke.
#[derive(Debug)]
struct Seen {
    /// See [`holes`], in the first picture of the pieces beside the one in which everything is there.
    holes: usize,
    /// Frames that it stayed whole for.
    waited: u32,
    /// The first frame in which the renderer had what it needs.
    ready: Option<u32>,
}

/// Breaks a wall whose pieces nobody has read, in frame `ahead` or as soon as the renderer has what it needs.
fn break_it(device: &GraphicsDevice, cooked: &mut Cooked, disk: Disk, ahead: Option<u32>) -> Seen {
    let disk = Arc::new(disk);
    let mut stage = Stage::new();
    stage.move_to(stage.camera, Vec3::Z * 5.0);
    let wall = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(wall, PrototypeBlock3D { size: Vec3::new(6.0, 4.0, 0.6), material: "orange".into(), ..Default::default() });
    stage.world.add(wall, Breakable3D { chunks: 60, seed: 3, ..Default::default() });
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sun, DirectionalLight3D::default());
    // From the side, so that its shadow lies next to it on what is behind it.
    stage.world.entity_mut(sun).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.6);
    let behind = place(&mut stage.world, Vec3::Z * -2.5);
    stage.world.add(behind, PrototypeBlock3D { size: Vec3::new(40.0, 24.0, 0.2), material: "putty".into(), ..Default::default() });
    let sky = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sky, Environment3D::default());

    Pieces3D::look_at(&mut stage.world, Some(wall));
    let mut all = std::mem::take(stage.world.resources.get_or_default::<Pieces3D>());
    let mut pieces = HashMap::new();
    for made in all.wanted(&stage.world) {
        let Whole::Block(tree) = &made.pieces.of else { panic!() };
        let mesh = broken_up(&tree.mesh().unwrap(), &made.pieces.cutting, &crate::blockout3d::pieces::serial).unwrap();
        made.answer(Ok(mesh.rig.as_ref()));
        // It takes most of the time, and it is the same wall each time.
        let (slots, mesh) = cooked.get_or_insert_with(|| {
            let slots = mesh.slots.iter().map(|slot| slot.name.clone()).collect();
            let mesh = Arc::new(cook(&rough(mesh), &CookOptions::default(), &WorkScheduler::new(4)).unwrap());
            assert!(mesh.pages.len() > 8, "{} pages say nothing", mesh.pages.len());
            (slots, mesh)
        });
        pieces.insert(0, ReadyMesh3D { slots: slots.clone(), ..ready(Arc::new(Slow(mesh.clone(), disk.clone()))) });
    }
    all.tell(&mut stage.world);
    stage.world.resources.insert(all);
    stage.extractor.set_library(Some(&Meshes3D::shared(Arc::new(Mutex::new(Quarry { shelf: Shelf::default(), pieces })))));

    let mut renderer = SceneRenderer3D::on(device);
    renderer.render_mut().hold_still(HeldStill { jitter: Some(glam::Vec2::ZERO), noise: Some(0) });
    let settings = Settings3D { taa: false, auto_exposure: false, geometry_heap_bytes: 256 << 20, ..Default::default() };
    let view = ViewRequest3D { extent: SIZE, settings, ..Default::default() };
    let (mut at, mut first, mut waited, mut still) = (0u32, None, 0, 0);
    let (mut whole, mut ready_at, mut broken) = (None, None, None);
    let started = Instant::now();
    loop {
        assert!(started.elapsed() < Duration::from_secs(60), "it never came to rest");
        let began = Instant::now();
        if broken.is_none() && ahead.map_or(ready_at.is_some(), |ahead| at == ahead) {
            broken = Some(at);
            assert!(Pieces3D::lay_apart(&mut stage.world, 0.02));
        }
        stage.extractor.set_time(f64::from(at) / 60.0);
        let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
        let mut encoder = device.encoder("a wall that breaks");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
        if ready_at.is_none() && !renderer.render().ready().is_empty() {
            ready_at = Some(at);
        }
        let mut seen = frame.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0 && i.entity == wall.index() as u32);
        // The mesh of the wall itself is there a frame later.
        if let Some(now) = seen.next() {
            assert!(seen.next().is_none(), "it is there twice");
            let is_whole = *whole.get_or_insert(now.mesh) == now.mesh;
            if broken.is_some() && is_whole {
                waited += 1;
                if waited == 20 {
                    disk.stops_at.store(AT_HAND, Ordering::Release);
                }
            } else if !is_whole {
                if first.is_none() {
                    first = Some(picture(device, &renderer));
                    disk.stops_at.store(u32::MAX, Ordering::Release);
                }
                let busy = stage.extractor.is_loading() || renderer.render().stats().pages_missing > 0;
                still = if busy { 0 } else { still + 1 };
                if still > 40 {
                    break;
                }
            }
        } else {
            assert!(whole.is_none(), "it is gone in frame {at}");
        }
        at += 1;
        // Sixty frames a second, as the disk keeps its own time.
        std::thread::sleep(Duration::from_micros(16_667).saturating_sub(began.elapsed()));
    }
    let (first, last) = (first.unwrap(), picture(device, &renderer));
    let mut after = |stage: &mut Stage| {
        for _ in 0..5 {
            let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
            let mut encoder = device.encoder("a wall that lacks something");
            renderer.draw(&mut encoder, &frame);
            device.submit(encoder);
        }
        picture(device, &renderer)
    };
    // Whoever looks for holes has to find one where a single chunk is missing, and where the whole wall is.
    let hit = Pieces3D::hit(&stage.world, Vec3::Z * 5.0, Vec3::NEG_Z).unwrap();
    let pieces = Pieces3D::looks(&stage.world).unwrap().unwrap().pieces;
    let mut places = vec![PiecePlace3D { position: Vec3::ZERO, rotation: Quat::IDENTITY, size: 1.0 }; pieces];
    Pieces3D::lay(&mut stage.world, places.clone());
    let all = after(&mut stage);
    places[hit.chunk].position = Vec3::Y * 1_000.0;
    Pieces3D::lay(&mut stage.world, places);
    let chunk = holes(&after(&mut stage), &all);
    stage.world.destroy(wall);
    let wall = holes(&after(&mut stage), &all);
    println!("a missing chunk is {chunk} pixels, a missing wall {wall}");
    assert!(chunk > 0, "nobody would see it if a chunk were gone");
    assert!(wall > (SIZE[0] * SIZE[1] / 10) as usize, "nobody would see it if the wall were gone: {wall} pixels");
    Seen { holes: holes(&first, &last), waited, ready: ready_at }
}

fn picture(device: &GraphicsDevice, renderer: &SceneRenderer3D) -> Picture {
    let [width, height] = SIZE;
    let layer = renderer.layers().get(GpuLayer::default()).unwrap().texture().clone();
    let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: None };
    let staging = device.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: None,
        size: u64::from(width * height * 4),
        usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.encoder("read back");
    encoder.copy_texture_to_buffer(layer.as_image_copy(), horizon_gpu::TexelCopyBufferInfo { buffer: &staging, layout }, layer.size());
    device.submit(encoder);
    staging.slice(..).map_async(horizon_gpu::MapMode::Read, |mapped| mapped.unwrap());
    device.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
    let pixels: Vec<u32> = bytemuck::pod_collect_to_vec(&staging.slice(..).get_mapped_range().unwrap());
    assert_eq!(layer.format(), horizon_gpu::TextureFormat::Rgb10a2Unorm);
    pixels.iter().map(|pixel| [0, 10, 20].map(|at| (pixel >> at & 1023) as u16)).collect()
}

#[test]
#[ignore = "needs a GPU"]
fn nothing_has_holes_when_it_breaks() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let mut cooked = None;
    let mut wall = |stops_at, ahead| break_it(&device, &mut cooked, Disk::new(stops_at), ahead);
    // How soon pages come depends on the disk and on what else the machine does, so none of these counts on it.
    let coarse = wall(AT_HAND, Some(5));
    println!("with the coarsest pages: {coarse:?}");
    let ready = wall(u32::MAX, None);
    println!("with what is read ahead: {ready:?}");
    let without = wall(0, Some(5));
    println!("with none for twenty frames: {without:?}");
    assert_eq!([coarse.holes, ready.holes, without.holes], [0; 3]);
    assert!((5..=8).contains(&coarse.waited), "it breaks after a tenth of a second all the same");
    assert_eq!(ready.waited, 0, "everything was there");
    assert!(without.waited >= 20, "it was gone");
}
