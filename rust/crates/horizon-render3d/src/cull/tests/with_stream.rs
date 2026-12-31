//! Culling and streaming together: the shaders ask for pages, the stream brings them, and with them the
//! shaders see what else they would like.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use horizon_nanite::NaniteMesh;
use horizon_nanite::format::parents_of;
use horizon_nanite::mesh3d::{TriMesh, primitives, weld};

use super::rig::Registered;
use super::*;
use crate::PageJobs;
use crate::resources::Gpu;

/// A disk whose reads are done `after` frames later.
struct Disk {
    after: u32,
    /// The frame, and the reads with the frame they are done in.
    state: Mutex<(u32, VecDeque<(u32, Job)>)>,
}
type Job = Box<dyn FnOnce() + Send>;

impl PageJobs for Disk {
    fn start(&self, job: Job) {
        let (frame, jobs) = &mut *self.state.lock().unwrap();
        jobs.push_back((*frame + self.after, job));
    }
}

impl Disk {
    fn next_frame(&self) {
        let (frame, jobs) = &mut *self.state.lock().unwrap();
        *frame += 1;
        while jobs.front().is_some_and(|(done, _)| *done < *frame) {
            jobs.pop_front().unwrap().1();
        }
    }
}

/// Hills and a rock with a few dozen pages each.
fn landscape() -> [NaniteMesh; 2] {
    fn waves(p: Vec3, often: f32) -> f32 {
        (p.x * often).sin() * (p.y * often + 1.0).sin() * (p.z * often + 2.0).sin()
    }
    let bumpy = |mut mesh: TriMesh, bump: fn(Vec3) -> Vec3| {
        mesh.positions.iter_mut().for_each(|p| *p += bump(*p));
        weld::fill_normals(&mut mesh);
        mesh
    };
    let hills = bumpy(primitives::plane(4.0, 250), |p| Vec3::Y * (0.2 * waves(p, 3.0) + 0.02 * waves(p, 31.0)));
    let rock = bumpy(primitives::sphere(1.0, 250), |p| p * (0.2 * waves(p, 5.0) + 0.03 * waves(p, 29.0)));
    let jobs = horizon_core::threading::WorkScheduler::new(4);
    [hills, rock].map(|mesh| horizon_nanite::cook(&mesh, &Default::default(), &jobs).unwrap())
}

/// Two places far from each other, each with its own hills and its own rocks on them.
const PLACES: [Vec3; 2] = [Vec3::ZERO, Vec3::new(700.0, 0.0, 300.0)];

fn places() -> Vec<GpuInstance> {
    let mut all = vec![];
    for (mesh, place) in [0, 2].into_iter().zip(PLACES) {
        all.push(instance(mesh, place, Quat::IDENTITY, Vec3::splat(4.0)));
        for (at, size) in [([-1.5, 0.3, 0.5], 0.6), ([1.6, 0.5, -0.8], 0.8), ([0.4, 0.2, 1.3], 0.3)] {
            all.push(instance(mesh + 1, place + Vec3::from(at), Quat::from_rotation_y(size * 7.0), Vec3::splat(size)));
        }
    }
    all
}

/// From above, so the hills fill the picture.
fn above(place: Vec3) -> View3D {
    let settings = Settings3D { threshold_px: 0.5, ..Default::default() };
    View3D { settings, ..view(camera(place + Vec3::Y * 3.5, 20.0, -80.0)) }
}

/// Longer than a full heap takes to make room for a page and to read it, during which nothing changes.
const QUIET: u32 = 24;

/// In place of a page's number, for the slot with the coarsest levels of all meshes.
const SHARED: usize = usize::MAX;
/// There is one of those here.
const SHARE: u32 = 1;

struct Visit {
    rig: Rig,
    disk: Arc<Disk>,
    /// Times a page has lost its slot.
    evicted: usize,
    /// The most frames that settling may take.
    bound: u32,
}

impl Visit {
    fn new(device: Device, meshes: &[NaniteMesh], heap_pages: u32, after: u32) -> Self {
        let disk = Arc::new(Disk { after, state: Default::default() });
        // A page is asked for when the page before it is there. The report of that takes a frame, and so does the
        // read. What nobody sees any more has to stay for 8 frames and leaves its slot empty for one.
        let mut longest = 0;
        for mesh in meshes {
            let mut depth = vec![1u32; mesh.pages.len()];
            for (page, record) in mesh.pages.iter().enumerate() {
                let parents = mesh.page_parents[parents_of(record)].iter();
                depth[page] += parents.map(|parent| depth[*parent as usize]).max().unwrap_or(0);
                longest = longest.max(depth[page]);
            }
        }
        let bound = longest * (2 + after) + 12;
        Self { rig: Rig::streaming(device, meshes, places(), heap_pages, disk.clone()), disk, evicted: 0, bound }
    }

    /// The page in each slot of the heap, or [`SHARED`].
    fn holders(&self, table: &[u32]) -> Vec<Option<usize>> {
        let (mut end, mut shared) = (0, BTreeSet::new());
        for Registered { mesh, .. } in &self.rig.meshes {
            end += mesh.pages.len();
            shared.insert(end - 1);
        }
        let mut held = vec![None; self.rig.scene.capacity.heap_pages as usize];
        for (page, start) in table.iter().enumerate().filter(|(_, start)| **start != NONE) {
            let holder = if shared.contains(&page) { SHARED } else { page };
            let slot = (start / PAGE_WORDS) as usize;
            let other = held[slot].replace(holder);
            assert!(other.is_none_or(|other| other == holder), "slot {slot} holds {other:?} and {holder}");
        }
        held
    }

    /// Slots in use.
    fn resident(&self) -> u32 {
        self.holders(&self.rig.slots).iter().flatten().count() as u32
    }

    /// Draws a frame and checks what must be true of every one. Says how many pages came or went.
    fn frame(&mut self, view: &View3D, what: &str) -> (GpuView, usize) {
        self.disk.next_frame();
        let before = std::mem::take(&mut self.rig.slots);
        let uniform = self.rig.draw(0, view.clone());
        let what = format!("{what}, frame {}", self.rig.frame);

        for (slot, (old, new)) in self.holders(&before).iter().zip(self.holders(&self.rig.slots)).enumerate() {
            let kept = old.is_none() || new.is_none() || *old == new;
            assert!(kept, "{what}: slot {slot} went from page {old:?} to {new:?} at once");
        }
        let mut base = 0;
        for Registered { mesh, .. } in &self.rig.meshes {
            for (page, record) in mesh.pages.iter().enumerate().filter(|(page, _)| self.rig.slots[base + page] != NONE) {
                for parent in &mesh.page_parents[parents_of(record)] {
                    assert_ne!(self.rig.slots[base + *parent as usize], NONE, "{what}: page {page} is there without {parent}");
                }
            }
            base += mesh.pages.len();
        }

        if self.rig.adjust.is_none() {
            self.rig.compare(0, &uniform, &what);
            // The hills fill the picture as soon as there are any.
            if self.rig.meshes.iter().all(|mesh| mesh.gpu.bvh_base != 0) {
                let open = self.rig.image(0).depth.iter().filter(|depth| **depth == 0).count();
                assert_eq!(open, 0, "{what}: there are holes");
            }
        }
        let changed = before.iter().zip(&self.rig.slots).filter(|(a, b)| a != b).count();
        self.evicted += before.iter().zip(&self.rig.slots).filter(|(a, b)| **a != NONE && **b == NONE).count();
        (uniform, changed)
    }

    /// Draws one view until nothing has changed for [`QUIET`] frames. Says after how many the last change came, which has
    /// to be within the bound.
    fn settle(&mut self, view: &View3D, what: &str) -> (GpuView, u32) {
        let (mut last, mut frame) = (0, 0);
        loop {
            frame += 1;
            let (uniform, changed) = self.frame(view, what);
            if changed > 0 {
                last = frame;
            }
            // Pages that come and go for ever would never settle.
            assert!(last <= self.bound, "{what}: {changed} pages still change in frame {last}, and {} are allowed", self.bound);
            if frame - last == QUIET {
                println!("{} {what}: settled after {last} frames, {} pages", self.rig.name, self.resident());
                return (uniform, last);
            }
        }
    }

    /// Nothing is missing any more: the picture is the one that `full` makes, which has every page.
    fn is_complete(&mut self, full: &mut Rig, uniform: &GpuView, what: &str) {
        assert_eq!(self.rig.counters()[C_REQUESTS as usize], 0, "{what}: pages are still asked for");
        let best = full.reference_clusters(uniform).0;
        let best: BTreeSet<_> = best.iter().map(|c| (c.instance, c.cluster)).collect();
        let drawn: BTreeSet<_> = self.rig.visible().iter().map(|c| (c.instance, c.cluster)).collect();
        if self.rig.adjust.is_some() {
            assert!(drawn == best, "{what}: {} clusters are drawn, and the cut has {}", drawn.len(), best.len());
            return;
        }
        assert!(!drawn.is_empty() && drawn.is_subset(&best), "{what}: clusters are drawn that aren't in the cut");
        let (is, should) = (self.rig.image(0), full.reference(uniform));
        assert!(is.depth == should.depth, "{what}: the picture isn't the one with every page");
    }
}

/// From the coarsest levels alone to the picture that has every page, and from there to another place, with a heap
/// that holds everything, one that holds one place at a time, and one that is too small for either.
#[test]
#[ignore = "needs a GPU"]
fn streaming_settles_on_the_reference_cut_and_leaves_no_holes() {
    let [hills, rock] = landscape();
    let meshes = [hills.clone(), rock.clone(), hills, rock];
    let pages: u32 = meshes.iter().map(|mesh| mesh.pages.len() as u32).sum();
    let views = PLACES.map(above);
    for Device { name, gpu } in no_features() {
        let device = || Device {
            name: name.clone(),
            gpu: Gpu { device: gpu.device.clone(), queue: gpu.queue.clone(), caps: Default::default(), inputs: Default::default(), start: Default::default() },
        };
        let mut full = Rig::new(device(), meshes.iter().map(|mesh| (mesh.clone(), EVERYTHING)).collect(), places());
        gpu.queue.write_buffer(&full.scene.instances, 0, bytemuck::cast_slice(&full.world.instances));

        // Room for everything.
        let mut visit = Visit::new(device(), &meshes, pages + SHARE, 0);
        let mut there = [0; 2];
        for ((view, there), what) in views.iter().zip(&mut there).zip(["the first place", "the second place"]) {
            let (uniform, frames) = visit.settle(view, what);
            assert!(frames > 2, "there was nothing to stream");
            visit.is_complete(&mut full, &uniform, what);
            *there = visit.resident();
        }
        assert_eq!(visit.evicted, 0, "there was room");
        let needed = [there[0], there[1] - there[0] + SHARE];
        println!("{name}: {pages} pages, and the places need {needed:?}");

        // The whole cut, with nothing hidden and nothing outside the view.
        for instances in [&mut visit.rig.world.instances, &mut full.world.instances] {
            instances.iter_mut().for_each(|instance| instance.flags |= INSTANCE_NO_CONE);
        }
        visit.rig.adjust = Some(only_the_cut);
        let (uniform, _) = visit.settle(&views[1], "the whole cut");
        visit.is_complete(&mut full, &uniform, "the whole cut");

        // Room for one place at a time, and a disk that takes its time.
        let heap = needed[0].max(needed[1]);
        assert!(heap < there[1], "both places fit at once");
        let mut visit = Visit::new(device(), &meshes, heap, 3);
        for (at, what) in [(0, "there"), (1, "away"), (0, "back"), (1, "away again")] {
            let evicted = visit.evicted;
            let (uniform, _) = visit.settle(&views[at], what);
            visit.is_complete(&mut full, &uniform, what);
            assert!(at == 0 && what == "there" || visit.evicted > evicted, "{what}: nothing had to go");
        }

        // Too little room for either. It is coarser than it should be, and still whole.
        let mut visit = Visit::new(device(), &meshes, (SHARE + heap) / 2, 1);
        for (at, what) in [(0, "small, there"), (1, "small, away"), (0, "small, back")] {
            visit.settle(&views[at], what);
        }
    }
}

/// Somebody paints a plant near by when others of its kind far away have been there for long, with the little that they need. In a frame with
/// both the shader may ask for a page on behalf of the far one, which can wait. The near one is no tower of cubes in any frame, and it
/// comes as soon as its pages are there.
#[test]
#[ignore = "needs a GPU"]
fn a_plant_painted_near_by_is_no_tower_of_cubes() {
    let bush = crate::raster::software::tests::bush();
    let settings = Settings3D { threshold_px: 1.0, lod_distance: 0.0, ..Default::default() };
    let ahead = View3D { extent: [1920, 1080], settings, ..view(camera(Vec3::ZERO, 0.0, 0.0)) };
    let at = |i: usize, away: f32| instance(0, Vec3::new(i as f32 - 16.0, 0.0, away), Quat::IDENTITY, Vec3::ONE);
    for Device { name, gpu } in no_features() {
        let disk = Arc::new(Disk { after: 6, state: Default::default() });
        let far = (0..32).map(|i| at(i, -400.0)).collect();
        let mut rig = Rig::streaming(Device { name, gpu }, std::slice::from_ref(&bush), far, 256, disk.clone());
        rig.adjust = Some(|uniform| uniform.flags |= VIEW_NO_OCCLUSION);
        rig.hardware = HardwareRaster::MeshShaders;
        let mut far = 0;
        for _ in 0..60 {
            disk.next_frame();
            rig.draw(0, ahead.clone());
            far = rig.visible().iter().map(|seen| seen.instance).collect::<BTreeSet<_>>().len();
            if far == 32 && !rig.stream.as_ref().unwrap().0.is_waiting() {
                break;
            }
        }
        assert_eq!(far, 32, "those far away are there");
        // Each second one stands near by from now on.
        (0..32).step_by(2).for_each(|i| rig.world.instances[i] = at(i, -6.0));
        let (mut first, mut near) = (None, 0);
        for frame in 0..60 {
            disk.next_frame();
            let uniform = rig.draw(0, ahead.clone());
            let seen = rig.visible();
            let worst = coarsest(&rig, &bush, &uniform);
            assert!(worst < 20.0, "{}: something is {worst} times too coarse in frame {frame}", rig.name);
            let seen: BTreeSet<u32> = seen.iter().map(|seen| seen.instance).collect();
            let count = |side: u32| seen.iter().filter(|i| **i % 2 == side).count();
            assert_eq!(count(1), 16, "those far away stay in frame {frame}");
            near = count(0);
            if near > 0 {
                first.get_or_insert(frame);
            }
            if near > 8 && rig.counters()[C_REQUESTS as usize] == 0 {
                break;
            }
        }
        println!("{}: near by from frame {first:?} on, {near} of them", rig.name);
        assert!(first.is_some_and(|first| first >= 6) && near > 8, "{first:?}, {near}");
    }
}

/// How much coarser than allowed the coarsest thing is that the shader draws of a mesh, with cubes counted four times.
fn coarsest(rig: &Rig, mesh: &NaniteMesh, uniform: &GpuView) -> f32 {
    let worst = rig.visible().into_iter().map(|seen| {
        let cluster = mesh.clusters[(seen.cluster - rig.meshes[0].gpu.cluster_base) as usize];
        let placed = &rig.world.instances[seen.instance as usize];
        let center = Vec3::from_slice(&cluster.lod_sphere[..3]);
        let away = (local_point(placed, uniform.camera_pos.into()) - center).length() - cluster.lod_sphere[3];
        let loose = if cluster.layout_bits & CLUSTER_BRICKS != 0 { 4.0 } else { 1.0 };
        loose * cluster.self_error * uniform.lod_scale / away.max(uniform.near)
    });
    worst.fold(0.0, f32::max)
}

/// The coarsest level of a plant is of cubes an eighth as large as it is. A plant that comes into the scene shows none of them near by.
/// It is seen when its level is good enough where it stands, and its instances come one after the other. That is so too if it was there
/// for a long time before anybody looked, as the kinds of a biome are that somebody has chosen and not painted yet.
#[test]
#[ignore = "needs a GPU"]
fn a_new_plant_is_seen_once_it_is_good_enough_where_it_stands() {
    let bush = crate::raster::software::tests::bush();
    // With a fourth of the pixels to each side and a fourth of the error it takes the same levels, and each image is read much sooner.
    // Far away a plant would be smaller than a pixel then.
    let ahead = |parts: u32| {
        let settings = Settings3D { threshold_px: 1.0 / parts as f32, lod_distance: 0.0, ..Default::default() };
        View3D { extent: [1920 / parts, 1080 / parts], settings, ..view(camera(Vec3::ZERO, 0.0, 0.0)) }
    };
    let at = |i: u16, away: f32| instance(0, Vec3::new(f32::from(i) - 32.0, 0.0, away), Quat::IDENTITY, Vec3::ONE);
    let row = |away: f32| (0..64).map(|i| at(i, away)).collect::<Vec<_>>();
    for Device { name, gpu } in no_features() {
        // A disk that takes its time, and nothing hidden behind something else.
        for (away, what) in [(-6.0, "near by"), (-400.0, "far away"), (-6.0, "behind the camera")] {
            let disk = Arc::new(Disk { after: 6, state: Default::default() });
            let gpu = Gpu { device: gpu.device.clone(), queue: gpu.queue.clone(), caps: Default::default(), inputs: Default::default(), start: Default::default() };
            let device = Device { name: name.clone(), gpu };
            let mut rig = Rig::streaming(device, std::slice::from_ref(&bush), row(away), 256, disk.clone());
            rig.adjust = Some(|uniform| uniform.flags |= VIEW_NO_OCCLUSION);
            rig.hardware = HardwareRaster::MeshShaders;
            let ahead = ahead(if what == "far away" { 1 } else { 4 });
            if what == "behind the camera" {
                let away = View3D { camera: camera(Vec3::ZERO, 180.0, 0.0), ..ahead.clone() };
                for frame in 0..200 {
                    disk.next_frame();
                    rig.draw(0, away.clone());
                    assert!(rig.visible().is_empty(), "nobody looks at them in frame {frame}");
                }
                assert!(!rig.stream.as_ref().unwrap().0.is_waiting(), "nobody waits for what isn't seen");
            }
            let (mut first, mut counts) = (None, vec![]);
            for frame in 0..200 {
                disk.next_frame();
                let uniform = rig.draw(0, ahead.clone());
                let seen: BTreeSet<u32> = rig.visible().iter().map(|seen| seen.instance).collect();
                if !seen.is_empty() {
                    first.get_or_insert(frame);
                    let coarse = coarsest(&rig, &bush, &uniform);
                    assert!(coarse < 10.0, "{}, {what}: something is {coarse} times too coarse in frame {frame}", rig.name);
                }
                counts.push(seen.len());
                if first.is_some() && !rig.stream.as_ref().unwrap().0.is_waiting() {
                    break;
                }
            }
            println!("{}, {what}: seen from frame {first:?} on, then {counts:?}", rig.name);
            assert!(counts.is_sorted(), "none of them goes again");
            assert!(!rig.stream.as_ref().unwrap().0.is_waiting(), "{what}: they never come");
            let last = *counts.last().unwrap();
            match what {
                "far away" => assert!(first.is_some_and(|first| first < 12) && last > 32, "{first:?}, {last}"),
                // The disk alone takes six frames, and nobody waits for the longest time there is.
                _ => assert!(first.is_some_and(|first| (6..60).contains(&first)) && last > 8, "{first:?}, {last}"),
            }
            assert!(counts.iter().any(|count| (1..last).contains(count)), "{what}: all of them at once");
        }
    }
}
