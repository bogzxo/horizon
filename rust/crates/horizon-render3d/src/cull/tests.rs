//! The culler against a CPU reference. What needs a device is `#[ignore]`d and wants `HORIZON_GPU_TEST=1`.
//! `HORIZON_DXC` can name a `dxcompiler.dll`, and then DX12 is tested with both of its compilers.

mod rig;
pub(crate) mod shapes;
mod with_parts;
pub(crate) mod with_raster;
mod with_software;
mod with_stream;

use std::sync::Arc;

use glam::{Quat, Vec3};
use horizon_nanite::fixtures::three_levels;
use horizon_nanite::gpu::*;
use horizon_nanite::page::root_pages;
use wgpu::ShaderStages;

use self::rig::{Device, Rig, devices, local_point};
use self::shapes::*;
use super::*;
use crate::forecast::Forecast;
use crate::resources::{Capacity, storage_buffer};
use crate::{Camera, MeshHandle, Projection3D, RenderWorld3D, Settings3D, SoftwareRaster, View3D};

const EVERYTHING: &dyn Fn(u32) -> bool = &|_| true;

#[test]
fn exposure_bytes_pad_each_tile_row() {
    assert_eq!(super::exposure_bytes([1, 1]), 4);
    assert_eq!(super::exposure_bytes([256, 8]), 4);
    assert_eq!(super::exposure_bytes([257, 9]), 16);
    assert_eq!(super::exposure_bytes([1920, 1080]), 8 * 135 * 4);
}

fn no_features() -> Vec<Device> {
    devices(wgpu::Features::empty())
}

fn camera(position: Vec3, yaw: f32, pitch: f32) -> Camera {
    let rotation = Quat::from_rotation_y(yaw.to_radians()) * Quat::from_rotation_x(pitch.to_radians());
    Camera { position, rotation, ..Default::default() }
}

fn facing(position: Vec3, target: Vec3) -> Camera {
    let d = target - position;
    camera(position, (-d.x).atan2(-d.z).to_degrees(), d.y.atan2(d.x.hypot(d.z)).to_degrees())
}

fn view(camera: Camera) -> View3D {
    View3D { extent: [480, 270], camera, cut: false, ..Default::default() }
}

fn room_rig(device: Device, detail: u32) -> Rig {
    let meshes = room_meshes().into_iter().map(|mesh| (mesh, EVERYTHING)).collect();
    Rig::new(device, meshes, rooms(detail))
}

/// Accepts everything that is part of the cut: no frustum, no occlusion, and pixels too small to miss.
fn only_the_cut(uniform: &mut GpuView) {
    uniform.planes = [[0.0, 0.0, 0.0, 1.0]; 5];
    uniform.viewport = [1e7, 1e7, 1e-7, 1e-7];
    uniform.flags |= VIEW_NO_OCCLUSION;
}

#[test]
fn every_dispatch_has_its_own_parameters() {
    let all = cull_params();
    assert_eq!(all.len() as u32, node_slot(Occlusion::Second, MAX_BVH_LEVELS - 1) + 1);
    for pass in [Occlusion::First, Occlusion::Second] {
        for slot in [instance_slot(pass), cluster_slot(pass)] {
            assert_eq!(all[slot as usize].pass_index, pass as u32);
        }
        for level in 0..MAX_BVH_LEVELS {
            let params = all[node_slot(pass, level) as usize];
            // The shader derives the region it writes from the counter it adds to.
            assert_ne!(params.src_region, params.dst_count & 1, "a level never reads the region it writes");
            assert_eq!((params.pass_index, params.dst_count), (pass as u32, params.src_count + 1));
            if level > 0 {
                let before = all[node_slot(pass, level - 1) as usize];
                assert_eq!((params.src_region, params.src_count), (before.dst_count & 1, before.dst_count));
            }
        }
    }
    let last = node_counter(Occlusion::First, MAX_BVH_LEVELS);
    assert!(last < C_NODES_P2 && node_counter(Occlusion::Second, MAX_BVH_LEVELS) < C_OCCLUDED_INSTANCES);
}

#[test]
fn the_structs_of_the_shaders_have_the_sizes_of_rust() {
    for (pass, name, size) in [
        (INSTANCES, "CullParams", size_of::<GpuCullParams>()),
        (MAKE_ARGS, "FrameArgs", size_of::<GpuFrameArgs>()),
    ] {
        let module = wgpu::naga::front::wgsl::parse_str(&PASSES[pass].source()).unwrap();
        let (_, ty) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap();
        assert_eq!(ty.inner.size(module.to_ctx()) as usize, size, "{name}");
    }
}

/// All that can make a cut finer or coarser, for the view and for each instance.
fn any_detail(random: &mut Random, instances: &mut [GpuInstance]) -> Settings3D {
    for instance in instances {
        if random.below(2) == 0 {
            instance.flags |= coarser_flags(random.float(0.0, 4.0).exp2());
        }
        if random.below(4) == 0 {
            instance.flags |= INSTANCE_LEAVES;
        }
    }
    let lod_distance = if random.below(3) == 0 { 0.0 } else { random.float(-1.0, 8.0).exp2() };
    let coarser_leaves = random.below(4) == 0;
    Settings3D { threshold_px: random.float(-2.0, 3.0).exp2(), lod_distance, coarser_leaves, ..Default::default() }
}

/// The five sets of pages of the fixture that streaming can leave behind.
const RESIDENT: [&[u32]; 5] = [&[0], &[0, 1], &[0, 1, 2], &[0, 1, 3], &[0, 1, 2, 3]];

#[test]
#[ignore = "needs a GPU"]
fn held_film_tick_still_requests_missing_geometry_each_frame() {
    for device in no_features() {
        let mut placed = instance(0, Vec3::NEG_Z, Quat::IDENTITY, Vec3::ONE);
        placed.flags |= INSTANCE_NO_CONE;
        let mut rig = Rig::new(device, vec![(three_levels(), &|page| page == 0)], vec![placed]);
        rig.adjust = Some(|uniform| {
            only_the_cut(uniform);
            uniform.frame = 1;
            uniform.lod_scale = 1e6;
        });
        rig.frame = 70;
        for frame in [71, 72] {
            let uniform = rig.draw(0, view(camera(Vec3::ZERO, 0.0, 0.0)));
            assert_eq!(uniform.frame, 1);
            let count = rig.counters()[C_REQUESTS as usize];
            assert!(count > 0, "no request on renderer frame {frame}");
            let requests: Vec<[u32; 2]> = rig.gpu.read(&rig.scene.requests, 0, count.into());
            let start = uniform.page_capacity;
            let stamps: Vec<u32> = rig.gpu.read(&rig.scene.page_table, start.into(), start.into());
            for [page, _] in requests {
                assert_eq!(stamps[(page & !REQUEST_AHEAD) as usize], frame);
            }
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_cut_equals_reference_cut() {
    // The camera jumps, and what it would need if it went on like that isn't asked for.
    crate::trial::set("look_ahead=0").unwrap();
    for device in no_features() {
        let loaded = RESIDENT.map(|pages| move |page: u32| pages.contains(&page));
        let meshes = loaded.iter().map(|r| (three_levels(), r as &dyn Fn(u32) -> bool)).collect();
        let mut rig = Rig::new(device, meshes, vec![]);
        rig.adjust = Some(only_the_cut);
        // Nothing has to be drawn, and the arguments are then those of mesh shaders.
        rig.hardware = HardwareRaster::MeshShaders;
        rig.reserve(32);
        let mut random = Random(7);
        let mut by_level = [0u32; 3];
        let mut asked = 0;
        let (mut kept, mut rested) = (0, 0);
        for frame in 0..200 {
            let mut camera = camera(random.point(Vec3::splat(-300.0), Vec3::splat(300.0)), 0.0, 0.0);
            camera.rotation = random.rotation();
            camera.near = random.float(0.01, 0.5);
            camera.projection = Projection3D::Perspective { fov: random.float(30.0, 110.0) };
            rig.world.instances = (0..32)
                .map(|_| {
                    let direction = random.point(Vec3::NEG_ONE, Vec3::ONE).normalize_or(Vec3::X);
                    let scale = random.float(-3.0, 3.0).exp2();
                    // From inside the mesh to where only the roots are left.
                    let distance = random.float(-2.0, 9.0).exp2();
                    let (position, turn) = (camera.position + direction * distance, random.rotation());
                    instance(random.below(5), position, turn, Vec3::splat(scale))
                })
                .collect();
            for i in &mut rig.world.instances {
                i.flags |= INSTANCE_NO_CONE;
            }
            let settings = any_detail(&mut random, &mut rig.world.instances);
            let uniform = rig.draw(0, View3D { extent: [1920, 1080], settings, ..view(camera) });

            let mut expected = vec![];
            let mut wanted = vec![];
            let mut used = vec![];
            for (at, instance) in (0u32..).zip(&rig.world.instances) {
                let mesh = &rig.meshes[instance.mesh as usize];
                let resident = RESIDENT[instance.mesh as usize];
                let near = uniform.near / instance.max_scale;
                let local = local_point(instance, camera.position);
                // Where the finer page is missing, the cut without that limit goes deeper.
                let free = reference_cut(&mesh.mesh, local, near, detail_of(&uniform, instance), EVERYTHING);
                // The cut uses the pages it draws from, and those it goes through to finer ones. The latter
                // would be drawn from if they were the only ones there. The coarsest page has no coarser one
                // that leads to it. It is only stamped when it is drawn from, and streaming never drops it.
                let reached = |page: u32| {
                    mesh.mesh.pages[page as usize].parent_count > 0
                        && !reference_cut(&mesh.mesh, local, near, detail_of(&uniform, instance), &|p| p == page)
                            .is_empty()
                };
                used.extend(resident.iter().filter(|page| reached(**page)).map(|page| instance.mesh * 4 + page));
                // What would be drawn if it were there asks for its own page.
                let own = free.iter().map(|id| mesh.mesh.clusters[*id as usize].page);
                wanted.extend(own.filter(|page| !resident.contains(page)).map(|page| instance.mesh * 4 + page));
                for cluster in rig.expected(&uniform, instance) {
                    let id = cluster - mesh.gpu.cluster_base;
                    let header = &mesh.mesh.clusters[id as usize];
                    by_level[usize::from(header.counts[2])] += 1;
                    used.push(instance.mesh * 4 + header.page);
                    if !free.contains(&id) && header.child_page != NONE && !resident.contains(&header.child_page) {
                        wanted.push(instance.mesh * 4 + header.child_page);
                    }
                    expected.push([at, cluster]);
                }
            }
            let mut found: Vec<_> = rig.visible().iter().map(|v| [v.instance, v.cluster]).collect();
            found.sort_unstable();
            assert_eq!(found, expected, "{}, camera {frame}", rig.name);

            // Every missing page is asked for exactly once.
            wanted.sort_unstable();
            wanted.dedup();
            let counters = rig.counters();
            let requests: Vec<[u32; 2]> = rig.gpu.read(&rig.scene.requests, 0, counters[C_REQUESTS as usize].into());
            let mut pages: Vec<_> = requests.iter().map(|r| r[0]).collect();
            pages.sort_unstable();
            assert_eq!(pages, wanted, "{}, requests of camera {frame}", rig.name);
            asked += pages.len();

            // Used and missing pages carry the number of this frame, so that streaming keeps them. No other
            // page does, or it could never make room.
            used.extend(&wanted);
            used.sort_unstable();
            used.dedup();
            let capacity = uniform.page_capacity;
            let stamps: Vec<u32> = rig.gpu.read(&rig.scene.page_table, capacity.into(), capacity.into());
            let stamped: Vec<_> = (0..capacity).filter(|page| stamps[*page as usize] == uniform.frame).collect();
            assert_eq!(stamped, used, "{}, stamped pages of camera {frame}", rig.name);
            let resting = capacity as usize - stamped.len();
            (kept, rested) = (kept + stamped.len(), rested + resting);

            let args: GpuFrameArgs = rig.gpu.read(&rig.scene.frame_args, 0, 1)[0];
            let drawn = expected.len() as u32;
            assert_eq!(args.draws[0], [drawn.div_ceil(32), 1, 1, 0]);
            assert_eq!(args.draws[2], [0, 1, 1, 0]);
        }
        println!("{}: clusters drawn by level {by_level:?}, {asked} page requests", rig.name);
        println!("{}: {kept} pages stamped, {rested} not", rig.name);
        assert!(by_level.iter().all(|n| *n > 1000) && asked > 100, "the cameras see every case");
        assert!(kept > 1000 && rested > 100, "the cameras see pages of both kinds");
    }
}

/// The same for meshes from the cooker: with every page, with the first half of them, and with only those
/// that are never thrown out. Coarser pages come first, so half of them is what streaming could leave.
#[test]
#[ignore = "needs a GPU"]
fn gpu_cut_equals_reference_cut_of_cooked_meshes() {
    // The camera jumps, and what it would need if it went on like that isn't asked for.
    crate::trial::set("look_ahead=0").unwrap();
    let cooked = cooked();
    let copies: Vec<_> = cooked.iter().flat_map(|mesh| [(mesh, 1), (mesh, 2), (mesh, usize::MAX)]).collect();
    let loaded: Vec<_> = copies
        .iter()
        .map(|(mesh, part)| {
            let (roots, some) = (root_pages(*mesh), (mesh.pages.len() / part) as u32);
            move |page: u32| page < some || roots.contains(&page)
        })
        .collect();
    let mut page_base = vec![0];
    page_base.extend(copies.iter().scan(0, |sum, (mesh, _)| {
        *sum += mesh.pages.len() as u32;
        Some(*sum)
    }));
    let levels = cooked.iter().flat_map(|m| &m.clusters).map(|c| c.counts[2]).max().unwrap() as usize + 1;
    for device in no_features() {
        let meshes = copies.iter().zip(&loaded).map(|((m, _), r)| ((*m).clone(), r as &dyn Fn(u32) -> bool)).collect();
        let mut rig = Rig::new(device, meshes, vec![]);
        rig.adjust = Some(only_the_cut);
        rig.hardware = HardwareRaster::MeshShaders;
        rig.reserve(32);
        let mut random = Random(11);
        let mut by_level = vec![0u32; levels];
        let (mut asked, mut ties) = (0, 0);
        for frame in 0..200 {
            let mut camera = camera(random.point(Vec3::splat(-300.0), Vec3::splat(300.0)), 0.0, 0.0);
            camera.rotation = random.rotation();
            camera.near = random.float(0.01, 0.5);
            rig.world.instances = (0..32)
                .map(|_| {
                    let direction = random.point(Vec3::NEG_ONE, Vec3::ONE).normalize_or(Vec3::X);
                    let position = camera.position + direction * random.float(-2.0, 9.0).exp2();
                    let scale = Vec3::splat(random.float(-3.0, 3.0).exp2());
                    let mut made = instance(random.below(copies.len() as u32), position, random.rotation(), scale);
                    made.flags |= INSTANCE_NO_CONE;
                    made
                })
                .collect();
            let settings = any_detail(&mut random, &mut rig.world.instances);
            let uniform = rig.draw(0, View3D { extent: [1920, 1080], settings, ..view(camera) });

            let (mut expected, mut wanted) = (vec![], vec![]);
            for (at, instance) in (0u32..).zip(&rig.world.instances) {
                let mesh = &rig.meshes[instance.mesh as usize];
                let local = local_point(instance, camera.position);
                let near = uniform.near / instance.max_scale;
                let free = reference_cut(&mesh.mesh, local, near, detail_of(&uniform, instance), EVERYTHING);
                let own = free.iter().map(|id| mesh.mesh.clusters[*id as usize].page);
                let missing = own.filter(|page| !loaded[instance.mesh as usize](*page));
                wanted.extend(missing.map(|page| page_base[instance.mesh as usize] + page));
                for cluster in rig.expected(&uniform, instance) {
                    let id = cluster - mesh.gpu.cluster_base;
                    let header = &mesh.mesh.clusters[id as usize];
                    by_level[usize::from(header.counts[2])] += 1;
                    // Coarser than it should be, so its finer page is missing.
                    if free.binary_search(&id).is_err() {
                        assert!(!loaded[instance.mesh as usize](header.child_page));
                        wanted.push(page_base[instance.mesh as usize] + header.child_page);
                    }
                    expected.push([at, cluster]);
                }
            }
            let mut found: Vec<_> = rig.visible().iter().map(|v| [v.instance, v.cluster]).collect();
            found.sort_unstable();
            if found != expected {
                // The shader measures distances in the world and the reference in the space of the mesh, so a group at
                // its very threshold may fall on either side. A slightly finer or coarser reference draws the same then.
                for (at, instance) in (0u32..).zip(&rig.world.instances) {
                    let of = |list: &[[u32; 2]]| list.iter().filter(|c| c[0] == at).map(|c| c[1]).collect::<Vec<_>>();
                    let (is, should) = (of(&found), of(&expected));
                    let position = Vec3::from(instance.world.map(|row| row[3]));
                    let away = position.distance(camera.position);
                    let rounding = 8.0 * f32::EPSILON * (position.length() + camera.position.length()) / away;
                    let near_by = [1.0 - rounding, 1.0 + rounding].map(|part| {
                        rig.expected(&GpuView { lod_scale: uniform.lod_scale * part, ..uniform }, instance)
                    });
                    assert!(
                        is == should || near_by.contains(&is),
                        "{}, camera {frame}, instance {at}, {away} m away: {} clusters, not {}, and not within {rounding:e}",
                        rig.name,
                        is.len(),
                        should.len()
                    );
                }
                // Another cut asks for other pages, so the requests of these few cameras go unchecked.
                ties += 1;
                continue;
            }

            wanted.sort_unstable();
            wanted.dedup();
            let requests: Vec<[u32; 2]> =
                rig.gpu.read(&rig.scene.requests, 0, rig.counters()[C_REQUESTS as usize].into());
            let mut pages: Vec<_> = requests.iter().map(|r| r[0]).collect();
            pages.sort_unstable();
            assert_eq!(pages, wanted, "{}, requests of camera {frame}", rig.name);
            asked += pages.len();
        }
        println!("{}: cooked clusters drawn by level {by_level:?}, {asked} page requests, {ties} ties", rig.name);
        assert!(ties < 4, "{ties} of 200 cameras are at a threshold");
        assert!(by_level.iter().all(|n| *n > 0) && asked > 100, "the cameras see every case");
    }
}

/// A crowded view may raise the triangle error and the brick limit together.
/// A bush at eye level must still have its triangular leaves, even at the side.
#[test]
#[ignore = "needs a GPU"]
fn a_streamed_bush_five_metres_away_keeps_its_leaves() {
    let bush = crate::raster::software::tests::bush();
    let finest = bush.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0).map(|c| c.self_error).reduce(f32::min).unwrap();
    let camera = camera(Vec3::ZERO, 0., 0.);
    let focal = crate::view::lod_scale(&camera, 1080, 1.0);
    assert!(finest * focal / 5.0 > 2.0);
    for device in no_features() {
        let mut rig = Rig::new(device, vec![(bush.clone(), EVERYTHING)], vec![]);
        rig.software = 16.0;
        for (ring, x) in [(0, 0.0), (1, 0.0), (1, 2.5), (2, -2.5)] {
            let mut placed = instance(0, Vec3::new(x, 0., -5.), Quat::IDENTITY, Vec3::ONE);
            placed.user = ring << 12;
            placed.flags |= INSTANCE_NO_CONE;
            rig.world.instances = vec![placed];
            let settings = Settings3D { threshold_px: 64., lod_distance: 0., occlusion_culling: false, ..Default::default() };
            rig.draw(0, View3D { extent: [1920, 1080], settings, ..view(camera) });
            let counts = rig.counters();
            assert_eq!(counts[C_OVERFLOW as usize], 0);
            assert!(counts[C_TRIANGLES as usize] > 0);
            assert_eq!(counts[C_CUBES as usize] > 0, ring == 0, "ring {ring}, x {x}");
        }
    }
}

/// Cubes that may be larger than the error, or have to be smaller: the shader draws the cut of a mesh whose cubes have other errors, with
/// no hole and nothing twice. Where they may be larger they begin where they do without it. While one level goes over into the next both
/// are drawn, and that ends before the triangles begin.
#[test]
#[ignore = "needs a GPU"]
fn larger_cubes_are_a_cut_and_begin_no_nearer() {
    crate::trial::set("look_ahead=0").unwrap();
    let bush = crate::raster::software::tests::bush();
    let is_cube = |id: u32| bush.clusters[id as usize].layout_bits & CLUSTER_BRICKS != 0;
    let finest = bush.clusters.iter().find(|c| c.layout_bits & CLUSTER_BRICKS != 0 && c.layout_bits & CLUSTER_NEAR_FADES != 0);
    let finest = *finest.expect("the bush has cubes");
    /// What view.rs would write for the case, after `only_the_cut`.
    fn counting<const PERCENT: u32>(uniform: &mut GpuView) {
        only_the_cut(uniform);
        uniform.glow[1] = PERCENT as f32 / 100.0;
    }
    // What it comes to is worked out here again: never less than half of 1 and the fade.
    let cases: [(fn(&mut GpuView), f32); 4] =
        [(counting::<100>, 1.0), (counting::<50>, 0.5), (counting::<80>, 0.8), (counting::<200>, 2.0)];
    for device in no_features() {
        let mut rig = Rig::new(device, vec![(bush.clone(), EVERYTHING)], vec![]);
        rig.hardware = HardwareRaster::MeshShaders;
        // Levels only fade where there is a compute raster.
        rig.software = 16.0;
        for fade in [0.0, crate::trial::FADE.usual] {
            crate::trial::FADE.set(fade);
            let (mut cubes_drawn, mut begin) = ([0usize; 4], [u32::MAX; 4]);
            for step in 0..160u32 {
                // From well inside the triangles to where only coarse cubes are left, in steps of about 4 %.
                let away = finest.lod_sphere[3] + (step as f32 * 0.06).exp2();
                let camera = camera(Vec3::ZERO, 0.0, 0.0);
                let middle = Vec3::from_slice(&finest.lod_sphere[..3]);
                let mut placed = instance(0, Vec3::NEG_Z * away - middle, Quat::IDENTITY, Vec3::ONE);
                placed.flags |= INSTANCE_NO_CONE;
                rig.world.instances = vec![placed];
                let settings = Settings3D { threshold_px: 0.5, lod_distance: 0.0, ..Default::default() };
                let mut near_ones: Option<Vec<u32>> = None;
                for (case, (adjust, asked)) in cases.into_iter().enumerate() {
                    rig.adjust = Some(adjust);
                    let uniform = rig.draw(0, View3D { extent: [1920, 1080], settings: settings.clone(), ..view(camera) });
                    assert!((uniform.detail[1] - 1.0 - fade).abs() < 1e-6, "the view fades");
                    let counts = f32::max(asked, 0.5 * (1.0 + fade));
                    let mut other = bush.clone();
                    for c in &mut other.clusters {
                        let (near, cube) = (c.layout_bits & CLUSTER_NEAR_FADES != 0, c.layout_bits & CLUSTER_BRICKS != 0);
                        if cube {
                            c.parent_error *= counts;
                            c.self_error *= if near { counts.max(1.0) } else { counts };
                        } else if near {
                            c.parent_error *= counts.max(1.0);
                        }
                        // A level that goes over into the next stays until the end of that.
                        if c.layout_bits & CLUSTER_FADES != 0 {
                            c.self_error /= 1.0 + fade;
                        }
                    }
                    let local = local_point(&placed, uniform.camera_pos.into());
                    let expected = reference_cut(&other, local, uniform.near, detail_of(&uniform, &placed), EVERYTHING);
                    let mut found: Vec<u32> = rig.visible().iter().map(|v| v.cluster - rig.meshes[0].gpu.cluster_base).collect();
                    found.sort_unstable();
                    let name = format!("{}, fade {fade}, {asked} at {away} m", rig.name);
                    assert_eq!(found, expected, "{name}");
                    let drawn = found.iter().filter(|id| is_cube(**id)).count();
                    cubes_drawn[case] += drawn;
                    if drawn > 0 {
                        begin[case] = begin[case].min(step);
                    }
                    if asked <= 1.0 {
                        let mixed = found.iter().any(|id| is_cube(*id)) && found.iter().any(|id| !is_cube(*id));
                        assert!(!mixed, "{name}: cubes and triangles of one bush are drawn together");
                        // The same triangles, or none, whatever cubes may do.
                        let triangles: Vec<u32> = found.iter().copied().filter(|id| !is_cube(*id)).collect();
                        assert_eq!(*near_ones.get_or_insert_with(|| triangles.clone()), triangles, "{name}: cubes begin elsewhere");
                    }
                    let cubes: u32 = found.iter().filter(|id| is_cube(**id)).map(|id| u32::from(bush.clusters[*id as usize].counts[1])).sum();
                    let all: u32 = found.iter().map(|id| u32::from(bush.clusters[*id as usize].counts[1])).sum();
                    let counters = rig.counters();
                    assert_eq!([C_TRIANGLES, C_CUBES].map(|slot| counters[slot as usize]), [all, cubes], "{name}: what was counted");
                }
            }
            println!("{}, fade {fade}: clusters of cubes drawn {cubes_drawn:?}, from step {begin:?} on", rig.name);
            assert!(cubes_drawn[1] < cubes_drawn[2] && cubes_drawn[2] < cubes_drawn[0], "larger cubes are fewer");
            assert!(begin[1] == begin[0] && begin[2] == begin[0] && begin[0] < begin[3], "only finer cubes begin farther away");
        }
    }
    crate::trial::FADE.set(crate::trial::FADE.usual);
}

/// Distances where a group's answer hangs on the last bits. A node that rounds differently from the groups
/// below it, or a parent that rounds differently from its children, would leave a hole or draw both.
#[test]
#[ignore = "needs a GPU"]
fn groups_never_mix_at_the_threshold() {
    let mesh = three_levels();
    // One child of each group knows its sphere and its error.
    let groups = [6, 10, 2].map(|c| mesh.clusters[c]);
    let cut = |refined: [bool; 3]| {
        let from = [2, 2, 0, 0, 1, 1];
        let drawn = |i: usize| {
            let into = mesh.clusters[i].group as usize;
            refined.get(into).copied().unwrap_or(true) && !from.get(i).is_some_and(|g: &usize| refined[*g])
        };
        (0..14).filter(|i| drawn(*i)).map(|i| i as u32).collect::<Vec<_>>()
    };
    let states = [[false; 3], [false, false, true], [true, false, true], [false, true, true], [true; 3]];
    let valid = states.map(cut);
    for device in no_features() {
        let mut rig = Rig::new(device, vec![(three_levels(), EVERYTHING)], vec![]);
        rig.adjust = Some(only_the_cut);
        rig.hardware = HardwareRaster::MeshShaders;
        rig.reserve(20_000);
        let mut random = Random(99);
        let (mut seen, mut holes) = ([0u32; 5], 0);
        // The errors of groups 0 and 1 differ, so far away the same one always gives in first. From close
        // up, with a large threshold, it is the nearer one.
        for (origin, threshold_px) in [(0.0, 16.0), (40.0, 1.0), (3_000.0, 1.0)] {
            let camera = camera(random.point(Vec3::splat(-origin), Vec3::splat(origin)), 0.0, 0.0);
            let settings = Settings3D { threshold_px, ..Default::default() };
            let shot = View3D { extent: [1920, 1080], settings, ..view(camera) };
            let lod_scale = crate::view::lod_scale(&camera, 1080, threshold_px);
            rig.world.instances = (0..20_000)
                .map(|i| {
                    let group = &groups[i % 3];
                    let [x, y, z, radius] = group.parent_sphere;
                    let scale = random.float(-2.0, 2.0).exp2();
                    let turn = random.rotation();
                    let direction = random.point(Vec3::NEG_ONE, Vec3::ONE).normalize_or(Vec3::X);
                    let distance = (group.parent_error * lod_scale + radius) * scale;
                    let distance = distance * (1.0 + random.float(-4e-7, 4e-7));
                    let position = camera.position + direction * distance - turn * (Vec3::new(x, y, z) * scale);
                    let made = instance(0, position, turn, Vec3::splat(scale));
                    GpuInstance { flags: made.flags | INSTANCE_NO_CONE, ..made }
                })
                .collect();
            rig.draw(0, shot);
            let mut drawn = vec![vec![]; rig.world.instances.len()];
            for v in rig.visible() {
                drawn[v.instance as usize].push(v.cluster);
            }
            let mut mixed = vec![];
            for (i, clusters) in drawn.iter_mut().enumerate() {
                clusters.sort_unstable();
                match valid.iter().position(|v| v == clusters) {
                    Some(state) => seen[state] += 1,
                    None => mixed.push((i, clusters)),
                }
            }
            println!("{}: {} of 20000 mixed {origin} m out, the first {:?}", rig.name, mixed.len(), mixed.first());
            holes += mixed.len();
        }
        println!("{}: how often each cut was drawn: {seen:?}", rig.name);
        assert_eq!(holes, 0, "{}: a group gave its parents and its children different answers", rig.name);
        assert!(seen.iter().all(|n| *n > 500), "both answers of every group come up");
    }
}

/// Points along straight lines between the corners of a path, `step` metres apart.
fn walk(corners: &[Vec3], step: f32) -> Vec<Vec3> {
    let mut all = vec![];
    for pair in corners.windows(2) {
        let count = (pair[0].distance(pair[1]) / step).ceil() as usize;
        all.extend((0..count).map(|i| pair[0].lerp(pair[1], i as f32 / count as f32)));
    }
    all.push(corners[corners.len() - 1]);
    all
}

/// Out of the left room, through the doorway into the right one, round its corner and into the corridor.
/// Each frame is compared with one that is drawn from the CPU's cut without any culling.
#[test]
#[ignore = "needs a GPU"]
fn doorway_disocclusion_has_no_missing_frame() {
    let path = walk(
        &[
            Vec3::new(-4.5, 1.7, -4.0),
            Vec3::new(-0.4, 1.7, -4.5),
            Vec3::new(-0.4, 1.7, -2.1),
            Vec3::new(0.6, 1.7, -1.9),
            Vec3::new(1.5, 1.7, -0.8),
            Vec3::new(1.5, 1.7, 1.0),
            Vec3::new(-3.0, 1.7, 1.2),
        ],
        0.17,
    );
    for device in no_features() {
        let mut rig = room_rig(device, 600);
        // The door to the corridor is open.
        rig.world.instances[DOOR].flags = 0;
        let (mut late, mut tied, mut saved) = (0, 0, 0);
        for (frame, position) in path.iter().enumerate() {
            // Looks along the way, and swings from side to side faster than a player would.
            let ahead = path[(frame + 4).min(path.len() - 1)] - *position + Vec3::X * 1e-3;
            let mut camera = facing(*position, *position + ahead);
            camera.rotation = Quat::from_rotation_y((frame as f32 * 0.9).sin() * 0.8) * camera.rotation;
            let shot = view(camera);
            let (counters, ties) = rig.check(0, shot, &format!("frame {frame}"));
            rig.end_frame();
            let second = counters[C_VISIBLE as usize] - (0..3).map(|b| counters[(C_RASTER_P1 + b) as usize]).sum::<u32>();
            late += second;
            tied += ties;
            saved += counters[C_OCCLUDED_INSTANCES as usize];
        }
        println!(
            "{}: {} frames equal the reference. The second pass drew {late} clusters, the first deferred \
             {saved} instances, {tied} pixels were ties",
            rig.name,
            path.len(),
        );
        assert!(late > 500 && saved > 5000, "the path does uncover things");
    }
}

/// The last HZB belongs to a camera somewhere else in the building, and nobody said that it was a cut.
#[test]
#[ignore = "needs a GPU"]
fn a_wrong_last_hzb_hides_nothing() {
    for device in no_features() {
        let mut rig = room_rig(device, 400);
        let mut random = Random(4242);
        for frame in 0..160 {
            let position = random.point(Vec3::new(-5.8, 0.1, -5.8), Vec3::new(5.8, 2.9, 1.8));
            let mut camera = camera(position, 0.0, 0.0);
            camera.rotation = random.rotation();
            camera.near = [0.02, 0.05, 0.4][frame % 3];
            camera.projection = Projection3D::Perspective { fov: random.float(20.0, 120.0) };
            // Things jump as well, and some of them come and go.
            for _ in 0..20 {
                let i = 19 + random.below(rig.world.instances.len() as u32 - 19) as usize;
                let to = random.point(Vec3::new(-5.8, 0.1, -5.8), Vec3::new(5.8, 2.9, 1.8));
                for (row, v) in rig.world.instances[i].world.iter_mut().zip(to.to_array()) {
                    row[3] = v;
                }
                rig.world.instances[i].flags ^= INSTANCE_VISIBLE;
            }
            rig.check(0, view(camera), &format!("camera {frame} at {position}"));
            rig.end_frame();
        }
    }
}

/// Even in a streamed view, ordinary triangles retain their HZB test.
/// No instance and cluster may be admitted in both passes.
#[test]
#[ignore = "needs a GPU"]
fn plant_history_survives_a_cut_and_a_replaced_instance() {
    let previous = crate::trial::PLANT_HISTORY.get();
    for device in no_features() {
        crate::trial::PLANT_HISTORY.set(1.0);
        let mut rig = room_rig(device, 600);
        for instance in &mut rig.world.instances {
            instance.user = 1 << 12;
        }
        let mut delayed = 0;
        for frame in 0..8 {
            let from = if frame < 4 { Vec3::new(1.5, 1.6, 1.8) } else { Vec3::new(1.0, 1.6, -4.6) };
            let mut shot = view(facing(from, Vec3::new(2.0, 1.0, -3.0)));
            shot.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
            shot.cut = frame == 4;
            if frame == 2 {
                rig.world.instances[DOOR].world[0][3] += 40.0;
            }
            if frame == 5 {
                rig.world.instances.swap(DOOR, CLOSET_FRONT);
            }
            if frame >= 6 {
                shot.settings.threshold_px = 0.5;
            }
            let uniform = rig.draw(0, shot);
            assert_eq!(uniform.flags & VIEW_PLANT_HISTORY != 0, frame != 0 && frame != 4);
            let mut unique = std::collections::HashSet::new();
            for v in rig.visible() {
                assert!(unique.insert((v.instance, v.cluster)), "duplicate admission on frame {frame}");
            }
            let (counters, _) = rig.compare(0, &uniform, "plant history");
            delayed += counters[(C_CLUSTERS + 1) as usize];
            rig.end_frame();
        }
        assert!(delayed > 0);
    }
    crate::trial::PLANT_HISTORY.set(previous);
}

/// What stands between the camera and a room goes away from one frame to the next.
#[test]
#[ignore = "needs a GPU"]
fn an_occluder_that_moves_away_uncovers_the_room_at_once() {
    for device in no_features() {
        let mut rig = room_rig(device, 600);
        for (moved, from, to) in [
            (DOOR, Vec3::new(1.5, 1.6, 1.8), Vec3::new(1.6, 1.0, -3.0)),
            (CLOSET_FRONT, Vec3::new(1.0, 1.6, -4.6), Vec3::new(5.0, 1.2, -4.5)),
        ] {
            let shot = view(facing(from, to));
            let mut closed = 0;
            for _ in 0..3 {
                let (counters, _) = rig.check(0, shot.clone(), "closed");
                rig.end_frame();
                closed = counters[C_VISIBLE as usize];
            }
            // Half a door's width in one frame, and then out of the building.
            for (row, by) in [(0, 0.5), (0, 40.0)] {
                rig.world.instances[moved].world[row][3] += by;
                let (counters, _) = rig.check(0, shot.clone(), &format!("instance {moved} moved by {by}"));
                rig.end_frame();
                assert!(counters[C_VISIBLE as usize] > closed, "{closed} clusters while it was closed");
            }
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn the_first_frame_without_an_hzb_is_complete() {
    let inside = [
        (Vec3::new(-2.0, 1.6, -3.0), Vec3::new(0.0, 1.0, -2.0)),
        (Vec3::new(5.0, 1.2, -4.4), Vec3::new(4.0, 1.0, -4.9)), // in the closet
        (Vec3::new(1.5, 1.6, 1.5), Vec3::new(-5.0, 1.0, 1.0)),
    ];
    let sizes = [[480, 270], [479, 271], [97, 513], [1, 1], [640, 8], [480, 270]];
    for device in no_features() {
        let mut rig = room_rig(device, 400);
        for frame in 0..36 {
            let (from, to) = inside[frame / 2 % 3];
            // Each place gets two frames. The first follows a new size, a cut, or both.
            let first = frame % 2 == 0;
            let step = frame / 2;
            let resized = first && step % 3 != 1;
            let extent = sizes[(step + 1 - usize::from(step % 3 == 1)) % sizes.len()];
            let extent = if resized || frame == 0 { extent } else { rig.targets(0).size };
            let changed = frame == 0 || rig.targets(0).size != extent;
            let cut = first && step % 3 != 0;
            let shot = View3D { extent, cut, ..view(facing(from, to)) };
            let (counters, _) = rig.check(0, shot, &format!("frame {frame}, {extent:?}, cut {cut}"));
            rig.end_frame();
            if changed || cut {
                let deferred = counters[C_OCCLUDED_INSTANCES as usize] + counters[C_NODES_P2 as usize] + counters[C_CLUSTERS as usize + 1];
                assert_eq!(deferred, 0, "with no HZB the first pass draws everything itself");
            }
        }
    }
}

/// Bounds around the camera, surfaces in front of the near plane, and walls the near plane cuts open.
#[test]
#[ignore = "needs a GPU"]
fn objects_around_the_camera_are_drawn() {
    look_from_inside_things(0.05);
}

/// The same with a near plane far enough out to open a wall while the camera is still in front of it.
#[test]
#[ignore = "needs a GPU"]
fn objects_the_near_plane_cuts_open_are_drawn() {
    look_from_inside_things(0.3);
}

fn look_from_inside_things(near: f32) {
    let through = [
        // Through the large ball, from its front to its back.
        ([Vec3::new(3.0, 1.0, -0.3), Vec3::new(3.0, 1.0, -3.6)], Vec3::new(3.0, 1.0, -6.0)),
        // Low over the carpet, inside its box all the time.
        ([Vec3::new(-5.0, 0.25, -3.0), Vec3::new(-1.0, 0.25, -3.2)], Vec3::new(0.0, 0.1, -3.3)),
        // Along the frame of the doorway, closer than the near plane.
        ([Vec3::new(-0.3, 1.5, -2.44), Vec3::new(0.4, 1.5, -2.44)], Vec3::new(3.0, 1.4, -2.6)),
        // Into the wall between the rooms and out on the other side.
        ([Vec3::new(-0.25, 1.5, -4.0), Vec3::new(0.35, 1.5, -4.0)], Vec3::new(5.0, 1.2, -4.0)),
        // Past the closet's front with the eye on its contents.
        ([Vec3::new(3.8, 1.2, -4.5), Vec3::new(4.4, 1.2, -4.5)], Vec3::new(6.0, 1.2, -4.5)),
    ];
    for device in no_features() {
        let mut rig = room_rig(device, 400);
        for (line, target) in &through {
            for (frame, position) in walk(line, 0.07).into_iter().enumerate() {
                let shot = view(Camera { near, ..facing(position, *target) });
                rig.check(0, shot, &format!("near {near}, frame {frame} at {position}"));
                rig.end_frame();
            }
        }
    }
}

/// Culling is allowed to be careful, but it has to pay: a room behind a wall costs next to nothing.
#[test]
#[ignore = "needs a GPU"]
fn a_room_behind_a_wall_is_culled() {
    for device in no_features() {
        let mut rig = room_rig(device, 3000);
        // Looks at the wall between the rooms, away from the doorway.
        let camera = facing(Vec3::new(-1.2, 1.5, -4.6), Vec3::new(0.0, 1.5, -4.7));
        let settings = |occlusion_culling| Settings3D { occlusion_culling, ..Default::default() };
        let shot = |on| View3D { settings: settings(on), ..view(camera) };
        let (open, _) = rig.check(0, shot(false), "without occlusion");
        rig.end_frame();
        for frame in 0..2 {
            rig.check(0, shot(true), &format!("frame {frame}"));
            rig.end_frame();
        }
        let (closed, _) = rig.check(0, shot(true), "with occlusion");
        let [open, closed] = [open, closed].map(|c| c[C_VISIBLE as usize]);
        println!("{}: {open} clusters drawn without occlusion culling, {closed} with it", rig.name);
        assert!(closed * 4 < open);
        let behind = rig.visible().iter().filter(|v| {
            let row = rig.world.instances[v.instance as usize].world;
            v.instance >= 19 && row[0][3] > 0.5
        }).count();
        assert_eq!(behind, 0, "nothing of the other room is drawn");
    }
}

/// Things of about a pixel. One is dropped only if no pixel centre can be inside, and the rasteriser, which
/// moves corners by up to 1/512 pixel, has the last word on that.
#[test]
#[ignore = "needs a GPU"]
fn tiny_things_fall_between_pixels_only_when_they_miss_them() {
    const SIDE: u32 = 200;
    for device in no_features() {
        let mut rig = Rig::new(device, vec![(cube(), EVERYTHING)], vec![]);
        rig.reserve(SIDE * SIDE);
        rig.steady = true;
        let mut random = Random(12);
        for frame in 0..4 {
            // A pixel is 1 / 540 of the distance with this angle and height.
            let camera = Camera { projection: Projection3D::Perspective { fov: 90.0 }, ..Default::default() };
            rig.world.instances = (0..SIDE * SIDE)
                .map(|i| {
                    let distance = random.float(2.0, 200.0);
                    let place = [i % SIDE, i / SIDE].map(|v| (v as f32 + random.float(0.2, 0.8)) / SIDE as f32 * 1.98 - 0.99);
                    let at = Vec3::new(place[0], place[1], -1.0) * distance;
                    let pixel = distance / 540.0;
                    let size = Vec3::new(random.float(0.02, 1.4), random.float(0.02, 1.4), 0.1) * pixel;
                    instance(0, at, Quat::IDENTITY, size)
                })
                .collect();
            let shot = View3D { extent: [1080, 1080], ..view(camera) };
            let (counters, _) = rig.check(0, shot, &format!("frame {frame}"));
            rig.end_frame();
            let drawn = counters[C_VISIBLE as usize];
            println!("{}: {drawn} of {} were drawn", rig.name, SIDE * SIDE);
            assert!(drawn < SIDE * SIDE * 7 / 10, "most of those that miss are dropped");
        }
        // With the jitter each of them meets a pixel centre in one frame or another, and the list stays as it is.
        rig.steady = false;
        let drawn: Vec<u32> = (0..10)
            .map(|frame| {
                let camera = Camera { projection: Projection3D::Perspective { fov: 90.0 }, ..Default::default() };
                let shot = View3D { extent: [1080, 1080], ..view(camera) };
                let (counters, _) = rig.check(0, shot, &format!("with jitter, frame {frame}"));
                rig.end_frame();
                counters[C_VISIBLE as usize]
            })
            .collect();
        println!("{}: {drawn:?} with the jitter", rig.name);
        assert!(drawn[1..].iter().all(|d| *d == drawn[1]), "nothing comes and goes");
    }
}

/// The picture of a still camera moves inside the pixel, for TAA. What shows in one of those pictures stays in the list
/// of every frame, and a door that closes is still found out.
#[test]
#[ignore = "needs a GPU"]
fn a_still_camera_draws_the_same_clusters_in_every_frame() {
    for device in no_features() {
        let mut rig = room_rig(device, 600);
        rig.period = JITTER_FRAMES;
        let mut came_and_went = 0;
        for (from, to) in [
            (Vec3::new(1.5, 1.6, 1.8), Vec3::new(-1.6, 1.0, -3.0)),
            (Vec3::new(-5.0, 1.6, 1.5), Vec3::new(5.0, 1.0, -4.0)),
            (Vec3::new(4.0, 1.7, 1.0), Vec3::new(-2.0, 0.5, -5.0)),
        ] {
            let drawn = |rig: &mut Rig, taa: bool| {
                let mut shot = view(facing(from, to));
                shot.settings.taa = taa;
                let counts: Vec<u32> = (0..40)
                    .map(|frame| {
                        let (counters, _) = rig.check(0, shot.clone(), &format!("frame {frame} with TAA {taa}"));
                        rig.end_frame();
                        counters[C_VISIBLE as usize]
                    })
                    .collect();
                // The first round only gets to know the pictures.
                let counts = &counts[10..];
                (*counts.iter().min().unwrap(), *counts.iter().max().unwrap())
            };
            let without = drawn(&mut rig, false);
            let with = drawn(&mut rig, true);
            println!("{}: {without:?} clusters without the memory, {with:?} with it", rig.name);
            assert_eq!(with.0, with.1, "nothing comes and goes");
            came_and_went += without.1 - without.0;
        }
        assert!(came_and_went > 0, "the pictures do differ");

        // A door that closes hides the room behind it once the pictures with the open one are forgotten.
        let shot = view(facing(Vec3::new(1.5, 1.6, 1.8), Vec3::new(1.6, 1.0, -3.0)));
        let after = |rig: &mut Rig, by: f32| {
            rig.world.instances[DOOR].world[0][3] += by;
            let mut last = 0;
            for frame in 0..3 * JITTER_FRAMES {
                let (counters, _) = rig.check(0, shot.clone(), &format!("frame {frame} after the door moved by {by}"));
                rig.end_frame();
                last = counters[C_VISIBLE as usize];
            }
            last
        };
        let [closed, open, again] = [0.0, 40.0, -40.0].map(|by| after(&mut rig, by));
        println!("{}: {closed} clusters with the door closed, {open} open, {again} closed again", rig.name);
        assert!(open > closed && again == closed);
    }
}

/// Views share the queues and lists, and each has its own HZB.
#[test]
#[ignore = "needs a GPU"]
fn several_views_and_projections_are_complete() {
    for device in no_features() {
        let mut rig = room_rig(device, 300);
        for frame in 0..24 {
            let turn = frame as f32 * 0.4;
            let inside = facing(Vec3::new(-2.0, 1.6, -3.0), Vec3::new(turn.sin() * 5.0 - 2.0, 1.0, turn.cos() * 5.0 - 3.0));
            rig.check(0, view(inside), &format!("first view, frame {frame}"));
            // From above with the ceiling cut away, or from the side. The reference has no orthographic
            // error, so the threshold asks for the leaves.
            let from = if frame % 8 < 4 { Vec3::new(turn.sin(), 2.8, -2.0) } else { Vec3::new(-5.5, 1.5, turn.sin() - 3.0) };
            let to = if frame % 8 < 4 { from + Vec3::new(0.01, -1.0, 0.0) } else { from + Vec3::X };
            let mut flat = facing(from, to);
            flat.projection = Projection3D::Orthographic { height: 5.0 };
            flat.near = [0.05, 1.5][frame % 2];
            let settings = Settings3D { threshold_px: 1e-6, ..Default::default() };
            let extent = [333, 217];
            rig.check(1, View3D { settings, extent, ..view(flat) }, &format!("second view, frame {frame}"));
            rig.end_frame();
        }
    }
}

/// The first masked pass scatters ranks into a contiguous near-to-far list.
#[test]
#[ignore = "needs a GPU"]
fn masked_order_keeps_each_cluster_once_in_its_distance_band() {
    let previous = crate::trial::CROWN_ORDER.get();
    for device in no_features() {
        crate::trial::CROWN_ORDER.set(1.0);
        let mut rig = room_rig(device, 500);
        for instance in &mut rig.world.instances {
            instance.flags |= INSTANCE_FORCE_MASKED;
        }
        rig.software = 0.0;
        let shot = view(facing(Vec3::new(-5.5, 1.6, -5.5), Vec3::new(0.0, 1.0, -1.0)));
        let uniform = rig.draw(0, shot);
        let counters = rig.counters();
        let visible = rig.visible();
        let count = counters[(C_RASTER_P1 + BIN_MASKED) as usize];
        assert!(count > 100);
        assert_eq!(count, counters[48..56].iter().sum::<u32>());
        assert!(counters[48..56].iter().filter(|&&n| n > 0).count() > 1);
        let mut list: Vec<u32> = rig.gpu.read(&rig.scene.raster_list, u64::from(BIN_MASKED * VISIBLE_CAP), count.into());
        let mut last = 0;
        for &index in &list {
            let item = visible[index as usize];
            let instance = &rig.world.instances[item.instance as usize];
            let mesh = &rig.meshes[instance.mesh as usize];
            let header = &mesh.mesh.clusters[(item.cluster - mesh.gpu.cluster_base) as usize];
            let local = Vec3::from(header.cull_center).extend(1.0);
            let center = Vec3::from(instance.world.map(|row| glam::Vec4::from(row).dot(local)));
            let d = center.distance(uniform.camera_pos.into());
            let band = [4., 8., 12., 16., 24., 32., 48.].partition_point(|&edge| d > edge);
            assert!(band >= last);
            last = band;
        }
        list.sort_unstable();
        assert_eq!(list, (0..count).collect::<Vec<_>>());
    }
    crate::trial::CROWN_ORDER.set(previous);
}

/// Small clusters go to the software list, and no cluster is in two lists or in none.
#[test]
#[ignore = "needs a GPU"]
fn small_clusters_go_to_the_software_list() {
    for device in no_features() {
        let mut rig = room_rig(device, 500);
        let shot = view(facing(Vec3::new(-5.5, 1.6, -5.5), Vec3::new(0.0, 1.0, -1.0)));
        rig.software = 24.0;
        rig.draw(0, shot.clone());
        rig.end_frame();
        rig.draw(0, shot);
        let counters = rig.counters();
        let visible = rig.visible();
        let mut listed = vec![];
        let mut small = 0;
        for bin in 0..3u32 {
            let count = counters[(C_RASTER + bin) as usize];
            let list: Vec<u32> = rig.gpu.read(&rig.scene.raster_list, u64::from(bin * VISIBLE_CAP), count.into());
            for at in &list {
                let cluster = visible[*at as usize];
                let instance = &rig.world.instances[cluster.instance as usize];
                let mesh = &rig.meshes[instance.mesh as usize];
                let header = &mesh.mesh.clusters[(cluster.cluster - mesh.gpu.cluster_base) as usize];
                assert_eq!(bin == BIN_MASKED, header.layout_bits & CLUSTER_MASKED != 0);
            }
            listed.extend(list);
            small += if bin == BIN_SOFTWARE { count } else { 0 };
        }
        listed.sort_unstable();
        assert_eq!(listed, (0..visible.len() as u32).collect::<Vec<_>>());
        let args: GpuFrameArgs = rig.gpu.read(&rig.scene.frame_args, 0, 1)[0];
        let second = small - counters[(C_RASTER_P1 + BIN_SOFTWARE) as usize];
        assert_eq!(args.software, [second.min(128), second.div_ceil(128), 1, 0]);
        println!("{}: {small} of {} clusters are small", rig.name, visible.len());
        assert!(small > 100 && small < visible.len() as u32);
    }
}

/// Whatever the counters say, no draw and no dispatch reads past the end of its list.
#[test]
#[ignore = "needs a GPU"]
fn arguments_stay_inside_the_lists() {
    for device in no_features() {
        let mut rig = room_rig(device, 50);
        rig.draw(0, view(facing(Vec3::new(-5.5, 1.6, -5.5), Vec3::new(0.0, 1.0, -1.0))));
        for hardware in [HardwareRaster::VertexPulling, HardwareRaster::MeshShaders] {
            rig.hardware = hardware;
            for (listed, before) in
                [(1_000, 300), (VISIBLE_CAP, 7), (VISIBLE_CAP + 5_000, VISIBLE_CAP - 100), (u32::MAX, u32::MAX)]
            {
                let mut counters = vec![u32::MAX; COUNTER_WORDS as usize];
                for bin in 0..3 {
                    counters[(C_RASTER + bin) as usize] = listed;
                    counters[(C_RASTER_P1 + bin) as usize] = before;
                }
                let first = rig.args_from(&counters, ArgsStep::FirstClusters);
                let second = rig.args_from(&counters, ArgsStep::SecondClusters);
                let there = listed.min(VISIBLE_CAP);
                for (args, draws, left) in [(first, 0, there), (second, 2, there - before.min(VISIBLE_CAP))] {
                    assert_eq!(args.software, [left.min(128), left.div_ceil(128), 1, 0], "{}", rig.name);
                    for draw in &args.draws[draws..][..2] {
                        match hardware {
                            HardwareRaster::MeshShaders => assert_eq!(*draw, [left.div_ceil(32), 1, 1, 0]),
                            HardwareRaster::VertexPulling => assert_eq!(*draw, [MAX_TRIANGLES * 3, left, 0, 0]),
                        }
                    }
                }
            }
        }
    }
}

/// Fills a depth texture with values from the CPU.
struct DepthWriter {
    pipeline: wgpu::RenderPipeline,
}

impl DepthWriter {
    fn new(gpu: &Gpu) -> Self {
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth writer"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<storage, read> values: array<f32>;
                 @group(0) @binding(1) var<uniform> width: vec4<u32>;
                 @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                     return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
                 }
                 @fragment fn fs(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
                     return values[u32(at.y) * width.x + u32(at.x)];
                 }"
                .into(),
            ),
        });
        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth writer"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::resources::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }

    fn write(&self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, targets: &ViewResources, values: &[f32]) {
        let buffer = storage_buffer(gpu, "depths", size_of_val(values) as u64);
        gpu.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(values));
        let width = uniform_buffer(gpu, "width", 16);
        gpu.queue.write_buffer(&width, 0, bytemuck::cast_slice(&[targets.size[0], 0, 0, 0]));
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: width.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depth writer"),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Builds the HZB of a depth image through the real step.
fn build_hzb(gpu: &Gpu, writer: &DepthWriter, size: [u32; 2], values: &[f32]) -> ViewResources {
    let mut scene = SceneResources::new(gpu, tiny_capacity());
    let mut targets = ViewResources::new(gpu, size, 1);
    let mut cull = Cull::new(gpu);
    // The first one after a new size also makes what lies beside the screen, and those after it leave that alone.
    let before: Vec<f32> = values.iter().map(|value| 1.0 - value).collect();
    for values in [&before, values] {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        writer.write(gpu, &mut encoder, &targets, values);
        let mut ctx = FrameContext {
            gpu,
            encoder: crate::frame::Commands::new(gpu, &mut encoder),
            scene: &mut scene,
            targets: &mut targets,
            world: &RenderWorld3D::default(),
            view: &View3D::default(),
            view_index: 0,
            frame: 1,
            bvh_levels: 0,
            hardware: HardwareRaster::VertexPulling,
            software: SoftwareRaster::Off,
        };
        cull.hzb(&mut ctx, Occlusion::First);
        drop(ctx);
        gpu.queue.submit([encoder.finish()]);
    }
    targets
}

fn tiny_capacity() -> Capacity {
    Capacity {
        instances: 1,
        meshes: 1,
        headers: 1,
        bvh_nodes: 1,
        heap_pages: 1,
        virtual_pages: 1,
        instance_materials: 1,
        materials: 1,
    }
}

#[test]
#[ignore = "needs a GPU"]
fn hzb_matches_cpu_pyramid() {
    let sizes = [[1, 1], [3, 5], [7, 1], [1, 9], [17, 33], [127, 255], [641, 359], [333, 1001], [1919, 1079]];
    for Device { gpu, name } in no_features() {
        let writer = DepthWriter::new(&gpu);
        let mut random = Random(31);
        for size in sizes {
            let [width, height] = size.map(|v| v as usize);
            let values: Vec<f32> = (0..width * height).map(|_| random.float(0.001, 1.0)).collect();
            let targets = build_hzb(&gpu, &writer, size, &values);
            let drawn: Vec<f32> = gpu.read_texture(&targets.depth.texture, 0);
            assert_eq!(drawn, values, "{name}, {size:?}: the depth itself");
            let hzb = &targets.hzb.texture;
            for mip in 0..hzb.mip_level_count() {
                // Straight from the definition: the least of all pixels whose place, halved, is the texel.
                let wide = (hzb.width() as usize >> mip).max(1);
                let high = (hzb.height() as usize >> mip).max(1);
                let mut expected = vec![1.0f32; wide * high];
                for (at, value) in values.iter().enumerate() {
                    let texel = (at / width >> (mip + 1)) * wide + (at % width >> (mip + 1));
                    expected[texel] = expected[texel].min(*value);
                }
                let level: Vec<f32> = gpu.read_texture(hzb, mip);
                assert_eq!(level, expected, "{name}, {size:?}, level {mip}");
            }
            assert_eq!([hzb.width() >> (hzb.mip_level_count() - 1), hzb.height() >> (hzb.mip_level_count() - 1)].iter().max(), Some(&1));
        }
    }
}

/// `occluded` of the culling shader against every pixel of the depth image.
#[test]
#[ignore = "needs a GPU"]
fn a_rectangle_is_occluded_only_if_every_pixel_is_nearer() {
    const C: ShaderStages = ShaderStages::COMPUTE;
    const ASK: PassDesc = PassDesc {
        entry: "cs_ask",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 2,
        shader: &[
            COMMON,
            CAMERA,
            crate::shaders::GUSTS,
            DETAIL,
            CULL,
            "@group(3) @binding(0) var<storage, read> boxes: array<array<vec4<f32>, 2>>;
             @group(3) @binding(1) var<storage, read_write> answers: array<u32>;
             @compute @workgroup_size(64)
             fn cs_ask(@builtin(global_invocation_id) id: vec3<u32>) {
                 if id.x >= arrayLength(&boxes) { return; }
                 let b = boxes[id.x];
                 answers[id.x] = u32(occluded(ScreenBox(b[0].xy, b[0].zw, b[1].x, b[1].y > 0.0)));
             }",
        ],
        groups: &[VIEW, &[], &[], &[storage(0, C), storage_mut(1, C)]],
    };
    const BOXES: usize = 40_000;
    for Device { gpu, name } in no_features() {
        let writer = DepthWriter::new(&gpu);
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ask"),
            source: wgpu::ShaderSource::Wgsl(ASK.source().into()),
        });
        let stage = Stage::new(&gpu, &ASK, &module);
        let mut random = Random(5);
        for size in [[1u32, 1u32], [13, 7], [250, 141], [257, 129]] {
            let [width, height] = size.map(|v| v as usize);
            // Large near surfaces with a few far holes, some of them one pixel small.
            let mut values = vec![0.5f32; width * height];
            for hole in 0..8 {
                let at = [random.below(size[0]), random.below(size[1])].map(|v| v as usize);
                let reach = hole / 2 * 3;
                for y in at[1]..(at[1] + reach + 1).min(height) {
                    for x in at[0]..(at[0] + reach + 1).min(width) {
                        values[y * width + x] = random.float(0.01, 0.4);
                    }
                }
            }
            let targets = build_hzb(&gpu, &writer, size, &values);
            let uniform = GpuView {
                viewport: [size[0] as f32, size[1] as f32, 0.0, 0.0],
                hzb_mips: targets.hzb.texture.mip_level_count(),
                ..bytemuck::Zeroable::zeroed()
            };
            gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&uniform));
            let boxes: Vec<[[f32; 4]; 2]> = (0..BOXES)
                .map(|i| {
                    let reach = random.float(-3.0, 8.0).exp2();
                    let x = random.float(-20.0, size[0] as f32 + 10.0);
                    let y = random.float(-20.0, size[1] as f32 + 10.0);
                    let hi = [x + random.float(0.0, reach), y + random.float(0.0, reach)];
                    [[x, y, hi[0], hi[1]], [random.float(0.005, 0.6), f32::from(u8::from(i % 50 == 0)), 0.0, 0.0]]
                })
                .collect();
            let input = storage_buffer(&gpu, "boxes", size_of_val(&boxes[..]) as u64);
            gpu.queue.write_buffer(&input, 0, bytemuck::cast_slice(&boxes));
            let output = storage_buffer(&gpu, "answers", BOXES as u64 * 4);
            let params = parameters(&gpu, "parameters", 256, &cull_params());
            let first = stage.bind(
                &gpu,
                0,
                &[
                    (0, targets.uniform.as_entire_binding()),
                    (1, BindingResource::TextureView(&targets.hzb.view)),
                    (2, one::<GpuCullParams>(&params)),
                ],
            );
            let empty = [stage.bind(&gpu, 1, &[]), stage.bind(&gpu, 2, &[])];
            let last = stage.bind(&gpu, 3, &[(0, input.as_entire_binding()), (1, output.as_entire_binding())]);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&stage.pipeline);
            pass.set_bind_group(0, &first, &[0]);
            pass.set_bind_group(1, &empty[0], &[]);
            pass.set_bind_group(2, &empty[1], &[]);
            pass.set_bind_group(3, &last, &[]);
            pass.dispatch_workgroups((BOXES as u32).div_ceil(64), 1, 1);
            drop(pass);
            gpu.queue.submit([encoder.finish()]);

            let (mut hidden, mut found) = (0, 0);
            for (b, answer) in boxes.iter().zip(gpu.read::<u32>(&output, 0, BOXES as u64)) {
                let [[x0, y0, x1, y1], [nearest, near, ..]] = *b;
                // Every pixel the rectangle touches, be it by a corner.
                let first = [x0, y0].map(|v| v.floor().max(0.0) as usize);
                let last = [(x1, width), (y1, height)].map(|(v, end)| (v.floor() as i64 + 1).clamp(0, end as i64) as usize);
                let mut pixels = (first[1]..last[1]).flat_map(|y| (first[0]..last[0]).map(move |x| y * width + x)).peekable();
                let is_hidden = near == 0.0 && pixels.peek().is_some() && pixels.all(|p| nearest < values[p]);
                assert!(answer == 0 || is_hidden, "{name}, {size:?}: {b:?} can be seen");
                hidden += u32::from(is_hidden);
                found += answer;
            }
            println!("{name}, {size:?}: {found} of {hidden} hidden rectangles were found");
            assert!(size[0] < 100 || found * 3 > hidden, "the test is of use");
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn overflow_is_reported_and_bounded() {
    const CANARY: u32 = 0xdead_beef;
    const SPARE: u64 = 4096;
    for device in no_features() {
        let name = device.name.clone();
        // 8 levels of 2 to grow the nodes, and leaves of 31 so that groups straddle the end of the queue.
        let meshes = vec![(shards(256, 1, 2), EVERYTHING), (shards(248, 31, 8), EVERYTHING), (cube(), EVERYTHING)];
        let mut rig = Rig::new(device, meshes, vec![instance(2, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE); 12_000]);
        // Buffers with room behind their end, and rubbish in everything a frame doesn't clear itself.
        let queue = rig.gpu.queue.clone();
        let rubbish = |buffer: &wgpu::Buffer| queue.write_buffer(buffer, 0, &CANARY.to_le_bytes().repeat(buffer.size() as usize / 4));
        let longer = |words: u32, label| storage_buffer(&rig.gpu, label, u64::from(words) * 4 + SPARE * 4);
        rig.scene.work_queue = longer(QUEUE_CAP * 8, "work queue");
        rig.scene.cluster_queue = longer(CLUSTER_CAP * 4, "cluster queue");
        rig.scene.visible_clusters = longer(VISIBLE_CAP * 2, "visible clusters");
        rig.scene.raster_list = longer(VISIBLE_CAP * 3, "raster list");
        rig.scene.requests = longer(REQUEST_CAP * 2, "requests");
        rig.scene.changed();
        let camera = camera(Vec3::new(0.0, 0.0, 3.0), 0.0, 0.0);

        for (mesh, count, bits, occlusion) in [(0, 6000, 1, false), (1, 5000, 2 | 4, false), (1, 5000, 2 | 4, true)] {
            for buffer in [&rig.scene.work_queue, &rig.scene.cluster_queue, &rig.scene.visible_clusters, &rig.scene.raster_list] {
                rubbish(buffer);
            }
            // Drawing half a million triangles in one place would only cost time.
            rig.hardware = HardwareRaster::MeshShaders;
            let mut random = Random(3);
            rig.world.instances = (0..count)
                .map(|_| instance(mesh, random.point(Vec3::splat(-0.3), Vec3::splat(0.3)), Quat::IDENTITY, Vec3::ONE))
                .collect();
            let settings = Settings3D { occlusion_culling: occlusion, ..Default::default() };
            let shot = View3D { extent: [2048, 2048], cut: true, settings, ..view(camera) };
            rig.draw(0, shot);
            let counters = rig.counters();
            assert_eq!(counters[C_OVERFLOW as usize] & bits, bits, "{name}: {counters:?}");

            // What the counters allow the next passes to read is all there and all valid.
            let clusters = u64::from(rig.scene.capacity.headers);
            let queued = counters[C_CLUSTERS as usize].min(CLUSTER_CAP);
            for item in rig.gpu.read::<GpuWorkItem>(&rig.scene.cluster_queue, 0, queued.into()) {
                assert!(item.instance < count && u64::from(item.index) < clusters, "{name}: {item:?} in the cluster queue");
            }
            let listed: u32 = (0..3).map(|bin| counters[(C_RASTER + bin) as usize]).sum();
            assert_eq!(listed, counters[C_VISIBLE as usize].min(VISIBLE_CAP));
            let visible = rig.visible();
            assert!(visible.iter().all(|v| v.instance < count && u64::from(v.cluster) < clusters));
            let mut unique: Vec<_> = visible.iter().map(|v| (v.instance, v.cluster)).collect();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), visible.len(), "{name}: nothing is drawn twice");
            let mut list: Vec<u32> = rig.gpu.read(&rig.scene.raster_list, 0, counters[C_RASTER as usize].into());
            list.sort_unstable();
            assert!(list.iter().copied().eq(0..listed), "{name}: every entry is in the list once");

            // Nothing was written past an end, neither of a buffer nor of a region that stayed empty.
            let untouched = |buffer: &wgpu::Buffer, from: u64, words: u64| {
                rig.gpu.read::<u32>(buffer, from, words).iter().all(|w| *w == CANARY)
            };
            assert!(untouched(&rig.scene.work_queue, u64::from(QUEUE_CAP) * 8, SPARE));
            assert!(untouched(&rig.scene.work_queue, u64::from(QUEUE_CAP) * 4, u64::from(QUEUE_CAP) * 4), "{name}: seeds");
            assert!(untouched(&rig.scene.cluster_queue, u64::from(CLUSTER_CAP) * 2, u64::from(CLUSTER_CAP) * 2 + SPARE));
            assert!(untouched(&rig.scene.visible_clusters, u64::from(VISIBLE_CAP) * 2, SPARE));
            assert!(untouched(&rig.scene.raster_list, u64::from(VISIBLE_CAP), u64::from(VISIBLE_CAP) * 2 + SPARE));

            // No dispatch passes the limit of 65,535 groups, above which nothing would run at all.
            let args: GpuFrameArgs = rig.gpu.read(&rig.scene.frame_args, 0, 1)[0];
            assert_eq!(args.clusters[0], [queued.div_ceil(64), 1, 1, 0]);
            for buffer in &rig.scene.node_args {
                let groups = rig.gpu.read::<[u32; 4]>(buffer, 0, u64::from(crate::resources::NODE_ARGS));
                assert!(groups.iter().all(|g| g[0] <= QUEUE_CAP / 8), "{name}: {groups:?}");
            }
            println!(
                "{name}: overflow {:03b}, nodes {:?}, clusters {}, visible {}",
                counters[C_OVERFLOW as usize],
                &counters[..9],
                counters[C_CLUSTERS as usize],
                counters[C_VISIBLE as usize],
            );
        }

        // The next frame that fits is complete again.
        rig.hardware = HardwareRaster::VertexPulling;
        rig.world.instances = vec![instance(2, Vec3::ZERO, Quat::from_rotation_y(0.5), Vec3::ONE)];
        rig.check(0, view(camera), "the frame after");
    }
}

/// Cameras that jump through more meshes than the lists have room for. The first frame at each place must be whole,
/// and the bound that makes it so must not be far from what is in the lists.
#[test]
#[ignore = "needs a GPU"]
fn no_list_overflows_in_the_first_frame_after_a_jump() {
    let cooked = cooked();
    for device in no_features() {
        let mut rig = Rig::new(device, cooked.iter().map(|mesh| (mesh.clone(), EVERYTHING)).collect(), vec![]);
        rig.hardware = HardwareRaster::MeshShaders;
        const COUNT: u32 = 60_000;
        rig.reserve(COUNT);
        let mut random = Random(23);
        rig.world.instances = (0..COUNT)
            .map(|_| {
                let at = random.point(Vec3::new(-60.0, -3.0, -60.0), Vec3::new(60.0, 3.0, 60.0));
                let scale = Vec3::splat(random.float(-3.0, 0.0).exp2());
                instance(random.below(cooked.len() as u32), at, random.rotation(), scale)
            })
            .collect();
        let mut forecast = Forecast::default();
        let meshes = (0..).zip(&cooked).map(|(i, mesh)| (MeshHandle(i), Arc::new(mesh.clone()) as _));
        forecast.learn(&RenderWorld3D { meshes: meshes.collect(), ..Default::default() });
        let (mut full_without, mut full_with, mut loosest, mut coarsest) = (0, 0, 0.0f32, 1.0f32);
        for jump in 0..40 {
            let place = random.point(Vec3::new(-60.0, -2.0, -60.0), Vec3::new(60.0, 8.0, 60.0));
            let camera = camera(place, random.float(0.0, 6.28), random.float(-0.6, 0.2));
            let threshold_px = random.float(-3.0, 0.5).exp2();
            for forecasts in [false, true] {
                let settings = Settings3D { threshold_px, ..Default::default() };
                let mut shot = View3D { extent: [2560, 1440], cut: true, settings, ..view(camera) };
                if forecasts {
                    let coarser = forecast.coarser(&rig.world, &shot, shot.extent, 64.0);
                    shot.settings.threshold_px *= coarser;
                    coarsest = coarsest.max(coarser);
                }
                rig.draw(0, shot.clone());
                let counters = rig.counters();
                let overflow = counters[C_OVERFLOW as usize];
                if !forecasts {
                    full_without += u32::from(overflow != 0);
                    continue;
                }
                full_with += u32::from(overflow != 0);
                let bound = forecast.of(&rig.world, &shot, shot.extent);
                let nodes = (C_NODES_P1..C_OCCLUDED_INSTANCES).map(|level| counters[level as usize]).max().unwrap();
                let clusters = counters[C_CLUSTERS as usize].max(counters[C_CLUSTERS as usize + 1]);
                let drawn = counters[C_VISIBLE as usize];
                assert!(
                    bound.nodes >= nodes.into() && bound.tested >= clusters.into() && bound.drawn >= drawn.into(),
                    "{}, jump {jump}: {bound:?} for {nodes} nodes, {clusters} clusters and {drawn} drawn",
                    rig.name
                );
                loosest = loosest.max(bound.tested as f32 / clusters.max(1) as f32);
            }
        }
        println!(
            "{}: {full_without} of 40 first frames were full without the forecast and {full_with} with it, which allowed up to {coarsest:.1} times the error. The bound was at most {loosest:.1} times what was there.",
            rig.name
        );
        assert!(full_without >= 10 && full_with == 0);
    }
}

/// How long the processor takes for it.
#[test]
#[ignore = "measures"]
fn time_of_the_forecast_for_300000_instances() {
    let mesh = Arc::new(cooked().swap_remove(0));
    let mut world = RenderWorld3D { meshes: vec![(MeshHandle(0), mesh as _)], ..Default::default() };
    let mut random = Random(5);
    world.instances = (0..300_000)
        .map(|_| {
            let at = random.point(Vec3::new(-100.0, 0.0, -100.0), Vec3::new(100.0, 2.0, 100.0));
            instance(0, at, Quat::IDENTITY, Vec3::splat(0.2))
        })
        .collect();
    let mut forecast = Forecast::default();
    let start = std::time::Instant::now();
    forecast.learn(&world);
    let learned = start.elapsed();
    let shot = view(camera(Vec3::new(0.0, 1.7, 90.0), 0.0, 0.0));
    let mut times: Vec<_> = (0..20)
        .map(|_| {
            let start = std::time::Instant::now();
            std::hint::black_box(forecast.coarser(&world, &shot, [2560, 1440], 64.0));
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("{:.2} ms, and {:.2} ms once for a mesh", times[10], learned.as_secs_f64() * 1e3);
}

/// GPU time of every step with 524,288 clusters in the queue. Run it alone, on an idle GPU.
#[test]
#[ignore = "needs a GPU, and measures"]
fn culling_time_of_524288_clusters() {
    let features = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    const FRAMES: usize = 60;
    let steps: Vec<_> = crate::frame::FRAME[1..].iter().take_while(|s| **s != crate::frame::Step::ShadowPages).collect();
    let marks = steps.len() as u32 + 1;
    for device in devices(features) {
        if !device.gpu.device.features().contains(features) {
            assert!(!cfg!(target_os = "macos"), "NOT POSSIBLE ON METAL: no timestamps inside an encoder");
            println!("{}: no timestamps between passes", device.name);
            continue;
        }
        let mut rig = Rig::new(device, vec![(panel(), EVERYTHING), (cube(), EVERYTHING)], vec![]);
        rig.reserve(65_536 + 8);
        rig.times = Some(rig.gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: marks,
        }));
        for walls in [false, true] {
            // 64 rows and columns, 16 deep, filling the view. With walls, most of it is behind them.
            let mut random = Random(17);
            rig.world.instances = (0..65_536u32)
                .map(|i| {
                    let depth = 6.0 + (i / 4096) as f32 * 3.0;
                    let across = Vec3::new((i % 64) as f32 / 31.5 - 1.0, (i / 64 % 64) as f32 / 31.5 - 1.0, 0.0);
                    let at = across * Vec3::new(1.2, 0.68, 0.0) * depth - Vec3::Z * depth;
                    instance(0, at, Quat::from_rotation_y(random.float(-0.5, 0.5)), Vec3::splat(0.02 * depth))
                })
                .collect();
            if walls {
                rig.world.instances.extend((0..8).map(|i| {
                    let at = Vec3::new(i as f32 * 1.6 - 5.6, 0.0, -5.0);
                    instance(1, at, Quat::IDENTITY, Vec3::new(1.5, 20.0, 0.1))
                }));
            }
            let camera = camera(Vec3::ZERO, 0.0, 0.0);
            let shot = View3D { extent: [2560, 1440], ..view(camera) };
            let mut spent = vec![vec![]; steps.len()];
            let output = rig.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(marks) * 8,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            for frame in 0..FRAMES + 8 {
                rig.draw(0, shot.clone());
                rig.end_frame();
                let mut encoder = rig.gpu.device.create_command_encoder(&Default::default());
                encoder.resolve_query_set(rig.times.as_ref().unwrap(), 0..marks, &output, 0);
                rig.gpu.queue.submit([encoder.finish()]);
                let ticks: Vec<u64> = rig.gpu.read(&output, 0, marks.into());
                if frame >= 8 {
                    for (all, pair) in spent.iter_mut().zip(ticks.windows(2)) {
                        all.push(pair[1].saturating_sub(pair[0]) as f32 * rig.gpu.queue.get_timestamp_period() * 1e-6);
                    }
                }
            }
            let counters = rig.counters();
            assert_eq!(counters[C_OVERFLOW as usize], 0);
            println!(
                "{}, {}: {} clusters in the first queue, {} deferred, {} visible, {} instances deferred",
                rig.name,
                if walls { "behind walls" } else { "all in the open" },
                counters[C_CLUSTERS as usize],
                counters[C_CLUSTERS as usize + 1],
                counters[C_VISIBLE as usize],
                counters[C_OCCLUDED_INSTANCES as usize],
            );
            let mut culling = 0.0;
            for (step, all) in steps.iter().zip(&mut spent) {
                all.sort_by(f32::total_cmp);
                let median = all[FRAMES / 2];
                if !matches!(step, crate::frame::Step::HardwareRaster(_) | crate::frame::Step::Hzb(_)) {
                    culling += median;
                }
                if median > 0.0005 {
                    println!("  {:<24} median {median:.3} ms, 95th percentile {:.3} ms", step.name(), all[FRAMES * 95 / 100]);
                }
            }
            println!("  culling and arguments, both passes: {culling:.3} ms");
        }
    }
}
