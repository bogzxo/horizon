//! Something breaks before the renderer has the geometry of its pieces, and nobody sees a hole. Run with
//! `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite --lib scene3d::tests::ahead -- --ignored`, on another driver with
//! `WGPU_BACKEND`.

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use super::*;
use crate::assets3d::pieces::broken_up;
use crate::assets3d::{CookTicket, Whole};
use crate::graphics::GraphicsDevice;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::{Coarsest, NaniteMesh, PageSource, PlantSway};
use crate::render3d::{GpuLayer, HeldStill};
use crate::scene3d::link::SceneRenderer3D;
use crate::scene3d::meshes::{MeshLibrary3D, MeshState3D};

const SIZE: [u32; 2] = [1280, 720];

/// Splits each triangle into four and gives the mesh waves, so that a coarser level of it is really coarser. Where a corner goes
/// depends on nothing but its place, so everything still fits together.
fn rough(mut mesh: TriMesh) -> TriMesh {
    for _ in 0..3 {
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

/// Pages that take their time.
struct Slow(Arc<NaniteMesh>, Duration);

impl PageSource for Slow {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        std::thread::sleep(self.1);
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

type Picture = Vec<[u8; 4]>;

/// Pixels that are another thing altogether, as where one looks through a hole.
fn holes(a: &Picture, b: &Picture) -> usize {
    let far = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).any(|i| a[i].abs_diff(b[i]) > 48);
    a.iter().zip(b).filter(|pair| far(*pair)).count()
}

/// Breaks a wall whose pieces nobody has read, and compares the first picture of them with the one in which everything is there. Gives the
/// frames that it stayed whole for, too.
fn break_it(device: &GraphicsDevice, cooked: &mut Option<(Arc<[String]>, Arc<NaniteMesh>)>, read: Duration, ahead: u32) -> (usize, u32) {
    let mut stage = Stage::new();
    stage.move_to(stage.camera, Vec3::Z * 5.0);
    let wall = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(wall, PrototypeBlock3D { size: Vec3::new(6.0, 4.0, 0.6), material: "orange".into(), ..Default::default() });
    stage.world.add(wall, Breakable3D { chunks: 60, seed: 3, ..Default::default() });
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sun, DirectionalLight3D { cast_shadows: false, ..Default::default() });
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
            let mesh = Arc::new(cook(&rough(mesh), &CookOptions::default(), &SerialJobs).unwrap());
            assert!(mesh.pages.len() > 8, "{} pages say nothing", mesh.pages.len());
            (slots, mesh)
        });
        pieces.insert(0, ReadyMesh3D { slots: slots.clone(), ..ready(Arc::new(Slow(mesh.clone(), read))) });
    }
    all.tell(&mut stage.world);
    stage.world.resources.insert(all);
    stage.extractor.set_library(Some(&Meshes3D::shared(Arc::new(Mutex::new(Quarry { shelf: Shelf::default(), pieces })))));

    let mut renderer = SceneRenderer3D::on(device);
    renderer.render_mut().hold_still(HeldStill { jitter: Some(glam::Vec2::ZERO), noise: Some(0) });
    let settings = Settings3D { taa: false, auto_exposure: false, geometry_heap_bytes: 256 << 20, ..Default::default() };
    let view = ViewRequest3D { extent: SIZE, settings, ..Default::default() };
    let (mut at, mut first, mut waited, mut still) = (0u32, None, 0, 0);
    let mut whole = None;
    let started = Instant::now();
    loop {
        assert!(started.elapsed() < Duration::from_secs(60), "it never came to rest");
        let began = Instant::now();
        if at == ahead {
            assert!(Pieces3D::lay_apart(&mut stage.world, 0.02));
        }
        stage.extractor.set_time(f64::from(at) / 60.0);
        let frame = stage.extractor.extract(&stage.world, 1.0, &[view.clone()]);
        let mut encoder = device.encoder("a wall that breaks");
        renderer.draw(&mut encoder, &frame);
        device.submit(encoder);
        device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mut seen = frame.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0 && i.entity == wall.index() as u32);
        // The mesh of the wall itself is there a frame later.
        if let Some(now) = seen.next() {
            assert!(seen.next().is_none(), "it is there twice");
            let is_whole = *whole.get_or_insert(now.mesh) == now.mesh;
            if at >= ahead && is_whole {
                waited += 1;
            } else if !is_whole {
                if first.is_none() {
                    first = Some(picture(device, &renderer));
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
    (holes(&first.unwrap(), &picture(device, &renderer)), waited)
}

fn picture(device: &GraphicsDevice, renderer: &SceneRenderer3D) -> Picture {
    let [width, height] = SIZE;
    let layer = renderer.layers().get(GpuLayer::default()).unwrap().texture().clone();
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: None };
    let staging = device.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(width * height * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.encoder("read back");
    encoder.copy_texture_to_buffer(layer.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &staging, layout }, layer.size());
    device.submit(encoder);
    staging.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
    device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    bytemuck::pod_collect_to_vec(&staging.slice(..).get_mapped_range().unwrap())
}

#[test]
#[ignore = "needs a GPU"]
fn nothing_has_holes_when_it_breaks() {
    let (device, _) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None)).unwrap();
    let millis = Duration::from_millis;
    let mut cooked = None;
    // Hardly anything has been read when it breaks, but the disk is quick enough.
    let (at_once, waited) = break_it(&device, &mut cooked, millis(2), 2);
    println!("it breaks in the third frame: {at_once} pixels are missing after {waited} frames");
    // It stood there for a while.
    let (ahead, waited_ahead) = break_it(&device, &mut cooked, millis(2), 60);
    println!("it breaks after a second: {ahead} pixels are missing after {waited_ahead} frames");
    // The disk is too slow, and after a tenth of a second it breaks all the same.
    let (late, waited_late) = break_it(&device, &mut cooked, millis(700), 5);
    println!("with a slow disk: {late} pixels are missing after {waited_late} frames");
    let few = (SIZE[0] * SIZE[1] / 2000) as usize;
    assert!(late > few * 4, "there are no holes without the pages either, so this says nothing");
    assert!(at_once < few && ahead < few);
    assert_eq!(waited_ahead, 0, "everything was there");
    assert!(waited <= 8 && (5..=8).contains(&waited_late));
}
