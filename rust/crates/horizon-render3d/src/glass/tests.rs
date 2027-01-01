use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::light::tests::{Shot, Stage, looking};
use crate::raster::hardware::rig::Rig;
use crate::{GiMode, Settings3D, View3D};

const SIZE: [u32; 2] = [320, 200];

/// A camera at `z` = 4 that looks along -Z.
fn stage(rig: &Rig, glass_layers: u32) -> (Stage, u32) {
    let camera = looking(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    let settings = Settings3D { glass_layers, ..Default::default() };
    let mut stage = Stage::new(rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
    stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
    let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
    (stage, cube)
}
fn unlit(color: [f32; 3]) -> GpuMaterial {
    let [r, g, b] = color;
    GpuMaterial { base_color: [r, g, b, 1.0], shader_class: CLASS_UNLIT, ..Default::default() }
}
fn glass([r, g, b]: [f32; 3], opacity: f32) -> GpuMaterial {
    GpuMaterial {
        base_color: [r, g, b, 1.0],
        shader_class: CLASS_GLASS,
        opacity,
        roughness: 0.0,
        ior: 1.5,
        ..Default::default()
    }
}
/// A block between two corners.
fn put(stage: &mut Stage, cube: u32, lo: [f32; 3], hi: [f32; 3], material: GpuMaterial) {
    let [lo, hi] = [lo, hi].map(Vec3::from);
    stage.place(cube, (lo + hi) * 0.5, Quat::IDENTITY, hi - lo, material);
    stage.world.instances.last_mut().unwrap().flags |= instance_flags([&material]);
}
fn at(shot: &Shot, x: f32, y: f32) -> Vec3 {
    let [column, row] = [(x + 1.0) * 0.5 * SIZE[0] as f32, (1.0 - y) * 0.5 * SIZE[1] as f32];
    shot.hdr[row as usize * SIZE[0] as usize + column as usize]
}

/// What a pane does to the light behind it, seen from straight ahead under a grey sky of 1: the share that passes, and
/// what the pane adds.
fn pane(material: &GpuMaterial) -> (Vec3, Vec3) {
    let tint = Vec3::from_slice(&material.base_color);
    let one_side = 0.04;
    let reflected = 2.0 * one_side / (1.0 + one_side);
    let clear = 1.0 - material.opacity;
    let through = Vec3::ONE.lerp(tint, clear.powi(8)) * clear * (1.0 - reflected);
    (through, tint * material.opacity * (1.0 - reflected) + reflected)
}

/// The nearer pane lies over the further one, whatever their order in the lists. A third one is left out where two are
/// allowed, and what is behind something opaque is not there.
#[test]
#[ignore = "needs a GPU"]
fn two_glass_layers_composite_in_order() {
    Rig::each(module_path!(), "two_glass_layers_composite_in_order", |rig| {
        let wall = Vec3::new(0.7, 0.5, 0.3);
        let (red, green, blue) = (glass([0.9, 0.2, 0.1], 0.5), glass([0.1, 0.8, 0.2], 0.3), glass([0.2, 0.3, 0.9], 0.6));
        // From left to right on the screen: red alone, both, green alone. Blue is a third layer at the top, and a post hides
        // part of the green one. Every pane stands across the line of sight.
        let shoot = |way: &str, order: [u32; 3]| {
            crate::trial::set(way).unwrap();
            [2, 3].map(|layers| {
                let (mut stage, cube) = stage(&rig, layers);
                put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit(wall.into()));
                put(&mut stage, cube, [-0.1, -2.0, 0.4], [0.1, -0.5, 0.5], unlit([0.05; 3]));
                for pane in order {
                    match pane {
                        0 => put(&mut stage, cube, [-1.5, -1.0, 1.0], [0.4, 1.0, 1.02], red),
                        1 => put(&mut stage, cube, [-0.6, -1.2, 0.0], [2.0, 1.2, 0.02], green),
                        _ => put(&mut stage, cube, [-9.0, 0.3, -1.0], [9.0, 9.0, -0.98], blue),
                    }
                }
                stage.settle(&rig);
                stage.shoot(&rig)
            })
        };
        let shots = [[0, 1, 2], [2, 1, 0], [1, 2, 0]].map(|order| shoot("", order));
        // With room for one pane the ones in front are worked out twice, from the same numbers.
        let four_panes = shoot("one_pane=0", [0, 1, 2]);
        crate::trial::set("").unwrap();
        for (usual, other) in shots[0].iter().zip(&four_panes) {
            let most = usual.hdr.iter().zip(&other.hdr).map(|(a, b)| (*a - *b).abs().max_element()).fold(0.0, f32::max);
            assert!(most < 1.0e-3, "{}: one pane at a time is off by {most}", rig.name);
        }
        let over = |panes: &[&GpuMaterial]| {
            panes.iter().rev().fold(wall, |light, material| {
                let (through, own) = pane(material);
                light * through + own
            })
        };
        // At the middle of the view n · v is 1. Off it the reflection grows by less than what is allowed here.
        let check = |shot: &Shot, x: f32, y: f32, want: Vec3, what: &str| {
            let is = at(shot, x, y);
            println!("{}, {what}: {is:.4}, expected {want:.4}", rig.name);
            assert!((is - want).abs().max_element() < 0.012, "{}, {what}", rig.name);
        };
        let [two, three] = &shots[0];
        for shot in [two, three] {
            check(shot, 0.0, 0.03, over(&[&red, &green]), "red over green");
            check(shot, -0.35, 0.0, over(&[&red]), "red alone");
            check(shot, 0.3, 0.0, over(&[&green]), "green alone");
            check(shot, 0.0, -0.3, over(&[&red]) - (wall - 0.05) * pane(&red).0, "red over the post");
        }
        check(two, 0.0, 0.3, over(&[&red, &green]), "two layers of three");
        check(three, 0.0, 0.3, over(&[&red, &green, &blue]), "three layers");
        assert!(over(&[&red, &green]).distance(over(&[&green, &red])) > 0.05, "the order would not show");
        for (number, shot) in shots.iter().enumerate().skip(1) {
            for (a, b) in shot.iter().zip(&shots[0]) {
                assert!(a.hdr == b.hdr, "{}: another order of the instances, {number}, changes the image", rig.name);
            }
        }
    });
}

/// Without glass, or with no layers for it, the image is the one without the panes, and light falls through them.
#[test]
#[ignore = "needs a GPU"]
fn glass_hides_nothing_and_throws_no_shadow() {
    Rig::each(module_path!(), "glass_hides_nothing_and_throws_no_shadow", |rig| {
        let shots = [(2, false), (0, true), (2, true)].map(|(layers, panes)| {
            let (mut stage, cube) = stage(&rig, layers);
            stage.world.environment.flags = SUN_SHADOWS;
            stage.world.environment.sun_color = [3.0; 3];
            stage.world.environment.sun_direction = Vec3::new(0.3, -1.0, -0.4).normalize().into();
            let white = GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], roughness: 0.9, ..Default::default() };
            put(&mut stage, cube, [-4.0, -1.2, -4.0], [4.0, -1.0, 2.0], white);
            put(&mut stage, cube, [-1.6, -1.0, -1.0], [-1.2, 0.2, -0.6], white);
            if panes {
                // One across the sun, above the view, and one across the view.
                put(&mut stage, cube, [-7.0, 6.0, -2.0], [5.0, 6.02, 5.0], glass([1.0; 3], 0.0));
                put(&mut stage, cube, [0.2, -1.0, 0.0], [1.0, 1.0, 0.02], glass([1.0; 3], 0.0));
            }
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        assert!(shots[0].hdr == shots[1].hdr, "{}: panes that aren't drawn change the image", rig.name);
        let differ = |a: &Shot, b: &Shot, from: usize, to: usize| {
            let columns = (0..a.hdr.len()).filter(|i| (from..to).contains(&(i % SIZE[0] as usize)));
            columns.filter(|i| a.hdr[*i] != b.hdr[*i]).count()
        };
        // The pane begins right of the middle.
        assert_eq!(differ(&shots[0], &shots[2], 0, 160), 0, "{}: beside the pane", rig.name);
        assert!(differ(&shots[0], &shots[2], 160, 320) > 2_000, "{}: no pane to be seen", rig.name);
    });
}

#[test]
fn only_instances_with_glass_get_its_flags() {
    let (clear, stone) = (glass([1.0; 3], 0.1), unlit([1.0; 3]));
    assert_eq!(instance_flags([&stone, &clear]), INSTANCE_GLASS | INSTANCE_FORCE_MASKED);
    assert_eq!((instance_flags([&stone]), instance_flags([])), (0, 0));
}

/// A pane of 5 mm that the camera looks through at a slant moves what is behind it aside as far as Snell's law says.
#[test]
#[ignore = "needs a GPU"]
fn a_slanted_pane_moves_what_is_behind_it() {
    Rig::each(module_path!(), "a_slanted_pane_moves_what_is_behind_it", |rig| {
        let size = [1280, 800];
        let places = [0.0f32, 50.0, -50.0].map(|degrees| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].extent = size;
            stage.targets = ViewResources::new(&rig.gpu, size, 2);
            stage.world.environment.ambient = [0.0; 3];
            put(&mut stage, cube, [-2.0, -2.0, 3.6], [0.0, 2.0, 3.7], unlit([0.1; 3]));
            put(&mut stage, cube, [0.0, -2.0, 3.6], [2.0, 2.0, 3.7], unlit([0.9; 3]));
            let clear = glass([1.0; 3], 0.0);
            let turn = Quat::from_rotation_y(degrees.to_radians());
            stage.place(cube, Vec3::new(0.0, 0.0, 3.82), turn, Vec3::new(0.4, 0.4, 1e-4), clear);
            stage.world.instances.last_mut().unwrap().flags |= instance_flags([&clear]);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            // Where the row through the middle goes from dark to bright, to a part of a pixel.
            let row: Vec<_> = (0..40).map(|i| shot.hdr[400 * 1280 + 620 + i].x).collect();
            let (dark, bright) = (row[0], row[39]);
            assert!(dark > 0.05 && bright > dark * 5.0, "{}: {row:?}", rig.name);
            40.0 - row.iter().map(|v| (v - dark) / (bright - dark)).sum::<f32>()
        });
        let slant = 50f32.to_radians();
        let inside = (slant.sin() / 1.5).asin();
        let metres = 0.005 * (slant - inside).sin() / inside.cos();
        let view = View3D::default().camera;
        let crate::Projection3D::Perspective { fov } = view.projection else { unreachable!() };
        let pixels = metres / (2.0 * (fov.to_radians() * 0.5).tan() * 0.3 / 800.0);
        println!("{}: edges at {places:?}, expected {pixels} to each side", rig.name);
        assert!((places[0] - 20.0).abs() < 0.6);
        let moved = [places[1] - places[0], places[2] - places[0]];
        assert!(moved[0] * moved[1] < 0.0, "{}: {moved:?}", rig.name);
        assert!(moved.iter().all(|m| (m.abs() - pixels).abs() < 0.3), "{}: {moved:?}, expected {pixels}", rig.name);
    });
}

/// A box of stone with one side of glass, in one mesh. The glass may be cooked into clusters of its own, or the instance
/// puts all of the mesh into the masked bin.
#[test]
#[ignore = "needs a GPU"]
fn one_mesh_can_have_glass_and_stone() {
    use horizon_nanite::mesh3d::{MaterialSlot, RasterClass};
    Rig::each(module_path!(), "one_mesh_can_have_glass_and_stone", |rig| {
        let (stone, pane_of) = (unlit([0.3, 0.6, 0.2]), glass([0.8, 0.9, 1.0], 0.2));
        let shots = [(RasterClass::Masked, INSTANCE_GLASS), (RasterClass::Opaque, instance_flags([&pane_of]))].map(|(raster, flags)| {
            let (mut stage, cube) = stage(&rig, 2);
            put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit([0.7, 0.5, 0.3]));
            let mut mesh = primitives::cuboid(Vec3::ONE);
            mesh.slots = vec![MaterialSlot::opaque("Stone"), MaterialSlot { name: "Glass".into(), raster }];
            let front = |t: &[u32; 3]| t.iter().all(|v| mesh.positions[*v as usize].z > 0.0);
            mesh.triangle_slots = mesh.indices.iter().map(|t| u8::from(front(t))).collect();
            let mesh = stage.cook(&mesh);
            // Seen from above, so that its top shows too.
            stage.place(mesh, Vec3::new(0.0, -0.3, 0.5), Quat::from_rotation_x(0.5), Vec3::splat(1.6), stone);
            stage.world.materials.push(pane_of);
            stage.world.instance_materials.push(stage.world.materials.len() as u32 - 1);
            stage.world.instances.last_mut().unwrap().flags |= flags;
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        let wall = at(&shots[0], -0.95, 0.9);
        let mut counts = [0; 3];
        for light in &shots[0].hdr {
            let kind = if light.distance(Vec3::new(0.3, 0.6, 0.2)) < 0.01 { 0 } else { usize::from(light.distance(wall) > 0.01) + 1 };
            counts[kind] += 1;
        }
        println!("{}: {counts:?} pixels of stone, wall and glass", rig.name);
        assert!(counts.iter().all(|c| *c > 1_000), "{}: {counts:?}", rig.name);
        assert!(shots[0].hdr == shots[1].hdr, "{}: the bin of the mesh changes the image", rig.name);
    });
}

/// A pane that no volume of light probes reaches gets the same light as in a scene without volumes.
#[test]
#[ignore = "needs a GPU"]
fn a_pane_outside_of_all_probes_keeps_the_ambient_light() {
    Rig::each(module_path!(), "a_pane_outside_of_all_probes_keeps_the_ambient_light", |rig| {
        let shot = |volumes: Vec<crate::LightProbeVolume>| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].settings.gi = GiMode::Probes;
            stage.world.environment.gi_mode = GiMode::Probes as u32;
            stage.world.environment.gi_intensity = 1.0;
            put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit([0.1; 3]));
            put(&mut stage, cube, [-1.5, -1.0, 0.0], [1.5, 1.0, 0.02], glass([0.9; 3], 0.5));
            stage.world.light_probes = volumes;
            stage.settle(&rig);
            at(&stage.shoot(&rig), 0.0, 0.03)
        };
        let far = Vec3::new(0.0, 0.0, 30.0);
        let [without, with] = [vec![], vec![crate::gi::tests::volume(far - 2.0, far + 2.0)]].map(shot);
        println!("{}: a pane without volumes {without:.4}, beside a volume it is not in {with:.4}", rig.name);
        assert!(without.min_element() > 0.4, "{}: the pane has no light of its own", rig.name);
        assert!((with - without).abs().max_element() < 0.01, "{}: {with} instead of {without}", rig.name);
    });
}

/// A pane at the side whose mirrored rays end behind a dark wall. The screen doesn't show what is there, but it isn't the
/// bright sky, which a pane mirrors when nothing stands in the way.
#[test]
#[ignore = "needs a GPU"]
fn a_pane_mirrors_no_sky_where_something_hides_the_view() {
    Rig::each(module_path!(), "a_pane_mirrors_no_sky_where_something_hides_the_view", |rig| {
        let dark = GpuMaterial { base_color: [0.05, 0.05, 0.05, 1.0], roughness: 1.0, ..Default::default() };
        let [open, hidden] = [false, true].map(|wall| {
            let (mut stage, cube) = stage(&rig, 2);
            put(&mut stage, cube, [-1.3, -3.0, -3.0], [-1.1, 3.0, 2.0], dark);
            put(&mut stage, cube, [-1.02, -1.0, -2.0], [-1.0, 1.0, 2.0], glass([1.0; 3], 0.0));
            if wall {
                put(&mut stage, cube, [0.3, -3.0, -1.05], [3.0, 3.0, -1.0], dark);
            }
            stage.settle(&rig);
            at(&stage.shoot(&rig), -0.223, 0.03)
        });
        println!("{}: a pane with the open sky {open:.3}, and with a wall there {hidden:.3}", rig.name);
        assert!(open.min_element() > 0.25, "{}: {open}", rig.name);
        assert!(hidden.max_element() < 0.4 * open.min_element(), "{}: {hidden} instead of {open}", rig.name);
    });
}

/// The same with a lamp in the way. What hides the view is only a guess for what is behind it, and a lamp is no better one than the
/// sky: it would stand on the pane as a white bar.
#[test]
#[ignore = "needs a GPU"]
fn a_lamp_that_hides_the_view_draws_no_bar_on_a_pane() {
    Rig::each(module_path!(), "a_lamp_that_hides_the_view_draws_no_bar_on_a_pane", |rig| {
        let dark = GpuMaterial { base_color: [0.05, 0.05, 0.05, 1.0], roughness: 1.0, ..Default::default() };
        let [open, hidden] = [false, true].map(|lamp| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].settings = Settings3D { glass_layers: 2, taa: false, gtao: false, bloom: false, ..Default::default() };
            put(&mut stage, cube, [-1.3, -3.0, -3.0], [-1.1, 3.0, 2.0], dark);
            put(&mut stage, cube, [-1.02, -1.0, -2.0], [-1.0, 1.0, 2.0], glass([1.0; 3], 0.0));
            if lamp {
                put(&mut stage, cube, [0.3, -3.0, -1.05], [3.0, 3.0, -1.0], unlit([20.0; 3]));
            }
            stage.settle(&rig);
            at(&stage.shoot(&rig), -0.223, 0.03)
        });
        println!("{}: a pane with the open sky {open:.3}, and with a lamp there {hidden:.3}", rig.name);
        assert!(hidden.max_element() < 1.2 * open.max_element(), "{}: {hidden} instead of {open}", rig.name);
    });
}

/// What glass is made of and the picture behind it lie where the colours and the reflections of everything opaque were. With more
/// layers than those have it takes images of its own, and the picture is the same.
#[test]
#[ignore = "needs a GPU"]
fn glass_takes_the_place_of_what_is_lit() {
    Rig::each(module_path!(), "glass_takes_the_place_of_what_is_lit", |rig| {
        let film = |layers: u32, reflections: bool, roughness: f32| {
            let (mut stage, cube) = stage(&rig, layers);
            stage.world.views[0].settings = Settings3D { glass_layers: layers, reflections, taa: false, gtao: false, ..Default::default() };
            let painted = |color, roughness| GpuMaterial { base_color: color, roughness, ..Default::default() };
            put(&mut stage, cube, [-4.0, -3.0, -3.0], [4.0, 3.0, -2.0], painted([0.7, 0.3, 0.1, 1.0], 0.1));
            put(&mut stage, cube, [-0.2, -3.0, -1.5], [0.2, 3.0, -1.0], painted([0.1, 0.4, 0.8, 1.0], 0.9));
            for z in [0.0, 0.5] {
                put(&mut stage, cube, [-0.8, -0.8, z], [0.8, 0.8, z + 0.05], GpuMaterial { roughness, ..glass([0.9, 0.8, 0.7], 0.2) });
            }
            stage.settle(&rig);
            let last = stage.shoot(&rig).hdr;
            let state = stage.passes.glass.views[0].as_ref().unwrap();
            let shares = state.images.behind == *stage.targets.reflections.texture();
            let (levels, number, images) = (state.levels, state.number, [&state.images.depth, &state.images.data, &state.images.around].map(Clone::clone));
            // A buffer of the scene grows, as it does again and again while one loads.
            stage.scene.changed();
            let after = stage.shoot(&rig).hdr;
            let state = stage.passes.glass.views[0].as_ref().unwrap();
            assert_ne!(state.number, number, "{}: nothing was made again, so this says nothing", rig.name);
            assert!([&state.images.depth, &state.images.data, &state.images.around].into_iter().eq(&images), "{}: its images were made again", rig.name);
            let most = last.iter().zip(&after).map(|(a, b)| (*a - *b).abs().max_element()).fold(0.0, f32::max);
            assert!(most < 1.0e-3, "{}: {most} between before and after", rig.name);
            (last, shares, levels)
        };
        for roughness in [0.0, 0.4] {
            let (two, shares, levels) = film(2, true, roughness);
            assert!(shares, "{}: the picture behind the glass has an image of its own", rig.name);
            assert_eq!(levels > 1, roughness > 0.0);
            let (four, ..) = film(4, true, roughness);
            let most = two.iter().zip(&four).map(|(a, b)| (*a - *b).abs().max_element()).fold(0.0, f32::max);
            assert!(most < 1.0e-3, "{}: {most} between two layers in the old place and four in a new one", rig.name);
        }
        let (_, shares, _) = film(2, false, 0.4);
        assert!(!shares, "{}: without reflections there is nothing to share", rig.name);
    });
}

/// Things that pass in front of a pane or behind it, and a camera that moves, leave nothing on the glass. Without TAA the
/// next frame is that of a scene where nothing has ever moved. TAA forgets an edge over some frames, with a pane or without
/// one, so there the same scene without the pane is the measure, drawn in the same run.
#[test]
#[ignore = "needs a GPU"]
fn what_passes_a_pane_leaves_nothing_on_it() {
    Rig::each(module_path!(), "what_passes_a_pane_leaves_nothing_on_it", |rig| {
        // Not unlit: that leaves nothing in the G-buffer which could still be there afterwards.
        let painted = |[r, g, b]: [f32; 3]| GpuMaterial { base_color: [r, g, b, 1.0], roughness: 1.0, ..Default::default() };
        const STEPS: u32 = 12;
        const AFTER: [u32; 3] = [1, 2, 8];
        /// What moves: a box at this depth, or the camera.
        #[derive(Clone, Copy, Debug)]
        enum Moves {
            Nothing,
            Box(f32),
            Camera,
        }
        // The pictures some frames after everything has come to rest.
        let film = |moves: Moves, taa: bool, pane: bool| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].cut = false;
            stage.world.views[0].settings = Settings3D { taa, gtao: false, bloom: false, ..Default::default() };
            for i in 0..18 {
                let (x, shade) = (i as f32 - 9.0, 0.15 + 0.7 * (i % 3) as f32 / 2.0);
                put(&mut stage, cube, [x, -9.0, -3.2], [x + 1.0, 9.0, -3.0], painted([shade, 0.5, 1.0 - shade]));
            }
            if pane {
                put(&mut stage, cube, [-1.8, -1.4, 0.0], [1.8, 1.4, 0.02], glass([0.9, 0.95, 1.0], 0.1));
            }
            put(&mut stage, cube, [-0.3, -0.5, -0.1], [0.3, 0.5, 0.1], painted([0.9, 0.05, 0.05]));
            let at = stage.world.instances.len() - 1;
            stage.world.instances[at].flags &= !INSTANCE_VISIBLE;
            stage.settle(&rig);
            let rest = stage.world.views[0].camera;
            for step in 1..=STEPS {
                let way = |step: u32| step as f32 / STEPS as f32 * 2.4 - 1.2;
                let moving = &mut stage.world.instances[at];
                if let Moves::Box(z) = moves {
                    let rows = |x: f32| crate::view::instance_rows(Vec3::new(x, 0.0, z), Quat::IDENTITY, Vec3::new(0.6, 1.0, 0.2)).0;
                    (moving.world, moving.prev_world) = (rows(way(step)), rows(way(step.max(2) - 1)));
                    moving.flags |= INSTANCE_VISIBLE;
                }
                if let Moves::Camera = moves {
                    // It ends where it stands in the other films.
                    let from = |step: u32| Vec3::X * 0.05 * (STEPS - step) as f32;
                    let view = &mut stage.world.views[0];
                    view.camera.position = rest.position + from(step);
                    view.previous.position = rest.position + from(step.max(2) - 1);
                }
                stage.shoot(&rig);
            }
            stage.world.instances[at].flags &= !INSTANCE_VISIBLE;
            stage.world.views[0].previous = rest;
            let mut pictures = vec![];
            for frame in 1..=AFTER[2] {
                stage.shoot(&rig);
                if AFTER.contains(&frame) {
                    pictures.push(crate::light::tests::texels(&rig, &stage.targets.last.as_ref().unwrap().1));
                }
            }
            pictures
        };
        // What a picture is off by, all pixels together. The last digit is rounded by chance, and that doesn't count.
        const LEAST: f32 = 0.01;
        // One pixel in a thousand that is quite another colour.
        const SOME: f32 = (SIZE[0] * SIZE[1]) as f32 * 0.001 * 0.5;
        let mut failed = vec![];
        for taa in [false, true] {
            let left = [false, true].map(|pane| {
                let never = film(Moves::Nothing, taa, pane);
                [Moves::Box(1.0), Moves::Box(-1.0), Moves::Camera].map(|moves| {
                    let off = |(is, want): (&Vec<Vec3>, &Vec<Vec3>)| {
                        let off: Vec<f32> = is.iter().zip(want).map(|(a, b)| (*a - *b).abs().max_element()).collect();
                        (off.iter().copied().fold(0.0, f32::max), off.iter().filter(|v| **v > LEAST).sum::<f32>())
                    };
                    let off: Vec<_> = film(moves, taa, pane).iter().zip(&never).map(off).collect();
                    println!("{}, TAA {taa}, pane {pane}, {moves:?}: most and all together after {AFTER:?} frames {off:.3?}", rig.name);
                    (moves, off)
                })
            });
            let [plain, glazed] = &left;
            for ((moves, plain), (_, glazed)) in plain.iter().zip(glazed) {
                let fine = if taa { (0..3).all(|at| glazed[at].1 <= plain[at].1 * 1.5 + SOME) } else { glazed[0].0 < 0.001 };
                if !fine {
                    failed.push(format!("TAA {taa}, {moves:?}: {glazed:?}, and without a pane {plain:?}"));
                }
            }
        }
        assert!(failed.is_empty(), "{}: {failed:#?}", rig.name);
    });
}

/// The antialiasing follows a dark pane that moves, and what is behind a clear one.
#[test]
#[ignore = "needs a GPU"]
fn dark_glass_has_a_motion_of_its_own() {
    use crate::trial::GLASS_MOTION;
    Rig::each(module_path!(), "dark_glass_has_a_motion_of_its_own", |rig| {
        GLASS_MOTION.set(1.0);
        let full = GpuMaterial { reserved: [1.0, 0.0, 0.0, 0.0], ..glass([0.1, 0.01, 0.01], 0.0) };
        let all = [("clear", glass([0.9; 3], 0.05), false), ("painted", glass([0.5; 3], 0.9), true), ("dark wine", full, true)];
        for (name, material, own) in all {
            let (mut stage, cube) = stage(&rig, 2);
            put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit([0.5; 3]));
            // A further layer mustn't say anything.
            put(&mut stage, cube, [-4.0, -4.0, -1.0], [4.0, 4.0, -0.9], material);
            put(&mut stage, cube, [-4.0, -4.0, 0.0], [4.0, 4.0, 0.02], material);
            stage.settle(&rig);
            // The nearest came 0.1 m to the right.
            stage.world.instances[2].prev_world[0][3] -= 0.1;
            stage.shoot(&rig);
            let encoder = rig.device.encoder("motion of glass");
            let motion = rig.read(encoder, &[(&stage.targets.motion.texture, horizon_gpu::TextureAspect::All, 1)]).remove(0);
            let middle = motion[(SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize];
            let [x, y] = [crate::light::tests::half(middle & 0xffff), crate::light::tests::half(middle >> 16)];
            let crate::Projection3D::Perspective { fov } = stage.world.views[0].camera.projection else { panic!("only perspective") };
            let wide = 2.0 * (4.0 - 0.02) * (fov.to_radians() * 0.5).tan() * SIZE[0] as f32 / SIZE[1] as f32;
            let right = if own { 0.1 / wide } else { 0.0 };
            println!("{}, {name}: {x:.5} {y:.5}, right is {right:.5}", rig.name);
            assert!((x - right).abs() < 0.001 && y.abs() < 0.001, "{}, {name}", rig.name);
        }
        GLASS_MOTION.set(GLASS_MOTION.usual);
    });
}

/// A camera turns from a side without glass to one with a pane, which is there in the first picture, and turns away again.
#[test]
#[ignore = "needs a GPU"]
fn a_pane_that_comes_into_view_is_there_at_once() {
    use crate::trial::GLASS_SEEN;
    Rig::each(module_path!(), "a_pane_that_comes_into_view_is_there_at_once", |rig| {
        let walk = [0.0, 1.0].map(|on| {
            GLASS_SEEN.set(on);
            let (mut stage, cube) = stage(&rig, 2);
            put(&mut stage, cube, [-20.0, -20.0, -3.2], [20.0, 20.0, -3.0], unlit([0.5; 3]));
            put(&mut stage, cube, [-20.0, -20.0, 12.0], [20.0, 20.0, 12.2], unlit([0.2; 3]));
            put(&mut stage, cube, [-1.0, -1.0, 0.0], [1.0, 1.0, 0.02], glass([0.9, 0.2, 0.1], 0.5));
            let [there, away] = [-4.0, 12.0].map(|z| looking(Vec3::new(0.0, 0.0, 4.0), Vec3::new(0.0, 0.0, z)));
            stage.world.views[0].camera = away;
            stage.world.views[0].previous = away;
            let count = stage.world.instances.len() as u32;
            stage.scene.glass_seen.follow(&stage.world, count, None);
            stage.settle(&rig);
            [away, there, there, away].map(|camera| {
                let view = &mut stage.world.views[0];
                view.previous = std::mem::replace(&mut view.camera, camera);
                view.cut = view.previous.rotation != view.camera.rotation;
                stage.shoot(&rig).hdr
            })
        });
        GLASS_SEEN.set(GLASS_SEEN.usual);
        let [always, seen] = &walk;
        for (number, (a, b)) in always.iter().zip(seen).enumerate() {
            assert!(a == b, "{}: picture {number} is another one", rig.name);
        }
        assert!(seen[1] != seen[0], "{}: the pane would not show", rig.name);
    });
}

/// Smoke behind a red pane is seen through it, and smoke before it isn't.
#[test]
#[ignore = "needs a GPU"]
fn smoke_behind_a_pane_takes_its_colour() {
    use crate::particles::{Emitter, Look};
    use crate::trial::SMOKE_BEHIND;
    Rig::each(module_path!(), "smoke_behind_a_pane_takes_its_colour", |rig| {
        SMOKE_BEHIND.set(1.0);
        let red = glass([0.9, 0.2, 0.1], 0.0);
        // What smoke at this depth adds to the picture, all pixels together.
        let adds = |pane: bool, z: f32| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].settings = Settings3D { taa: false, gtao: false, bloom: false, ..Default::default() };
            put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit([0.0; 3]));
            if pane {
                put(&mut stage, cube, [-4.0, -4.0, 0.0], [4.0, 4.0, 0.02], red);
            }
            stage.settle(&rig);
            let bare = stage.shoot(&rig);
            for frame in 0..60 {
                let time = f64::from(frame) / 60.0;
                stage.world.emitters = vec![Emitter {
                    id: 1,
                    place: glam::Affine3::from_translation(Vec3::new(0.0, 0.0, z)),
                    time,
                    born: time * 40.0,
                    since: time as f32,
                    rate: 40.0,
                    lifetime: 3.0,
                    speed: 0.2,
                    look: Look::Smoke,
                    start_size: 0.2,
                    end_size: 0.3,
                    softness: 0.0,
                    ..Default::default()
                }];
                stage.shoot(&rig);
            }
            stage.shoot(&rig).hdr.iter().zip(&bare.hdr).map(|(with, without)| *with - *without).sum::<Vec3>()
        };
        let [behind, before] = [-1.5, 1.5].map(|z| adds(true, z) / adds(false, z));
        SMOKE_BEHIND.set(SMOKE_BEHIND.usual);
        let through = pane(&red).0;
        println!("{}: of smoke behind the pane there is {behind:.3} of {through:.3}, and of smoke before it {before:.3}", rig.name);
        assert!((behind - through).abs().max_element() < 0.05, "{}", rig.name);
        // It hides a little of what the pane mirrors.
        assert!((before - Vec3::ONE).abs().max_element() < 0.15, "{}", rig.name);
    });
}

/// A ball full of a red liquid: in its middle the light that passes has the tint, and further out it has gone a shorter way
/// and keeps more of its colours. The same ball as a pane is dyed the same everywhere.
#[test]
#[ignore = "needs a GPU"]
fn a_filled_ball_is_darkest_in_its_middle() {
    Rig::each(module_path!(), "a_filled_ball_is_darkest_in_its_middle", |rig| {
        const IOR: f32 = 1.13;
        const RADIUS: f32 = 0.5;
        let (wall, tint) = (Vec3::new(0.8, 0.7, 0.6), Vec3::new(0.5, 0.05, 0.02));
        let crate::Projection3D::Perspective { fov } = View3D::default().camera.projection else { unreachable!() };
        let slope = (fov.to_radians() * 0.5).tan();
        // The places on the screen where the line of sight passes the centre at these parts of the radius.
        let places = [0.0f32, 0.5, 0.8].map(|part| ((part * RADIUS / 4.0).asin().tan() / slope, part));
        let shots = [1.0, 0.0].map(|filled| {
            let (mut stage, cube) = stage(&rig, 2);
            put(&mut stage, cube, [-9.0, -9.0, -3.2], [9.0, 9.0, -3.0], unlit(wall.into()));
            let liquid = GpuMaterial { ior: IOR, reserved: [filled, 0.0, 0.0, 0.0], ..glass(tint.into(), 0.0) };
            let ball = stage.cook(&primitives::sphere(RADIUS, 128));
            stage.place(ball, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, liquid);
            stage.world.instances.last_mut().unwrap().flags |= instance_flags([&liquid]);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            places.map(|(y, _)| at(&shot, 0.0, y))
        });
        for (is, (_, part)) in shots[0].into_iter().zip(places) {
            // How much of the longest way light goes, by Snell's law, and what the front reflects by Fresnel's.
            let (outside, inside) = ((1.0 - part * part).sqrt(), (1.0 - (part / IOR).powi(2)).sqrt());
            let reflected = [(outside, IOR * inside), (IOR * outside, inside)].map(|(a, b)| ((a - b) / (a + b)).powi(2));
            let reflected = (reflected[0] + reflected[1]) * 0.5;
            let want = wall * tint.powf(inside) * (1.0 - reflected) + reflected;
            println!("{}, {part} of the radius: {is:.4}, expected {want:.4}", rig.name);
            assert!((is - want).abs().max_element() < 0.02, "{}: {is} at {part} of the radius, expected {want}", rig.name);
        }
        let [middle, _, out] = shots[1];
        assert!((middle - out).abs().max_element() < 0.03, "{}: a pane has no way through it, {:?}", rig.name, shots[1]);
    });
}

#[test]
#[ignore = "needs a GPU"]
fn a_pane_does_not_project_an_unrelated_foreground_edge_across_the_sky() {
    Rig::each(module_path!(), "a_pane_does_not_project_an_unrelated_foreground_edge_across_the_sky", |rig| {
        // The dark pillar is on the camera side at X=1.37. It stands to the right on
        // the screen but behind every reflected ray we measure, which starts at X>1.6
        // and travels to increasing X. It cannot physically be in the reflection.
        let [open, hidden] = [false, true].map(|pillar| {
            let (mut stage, cube) = stage(&rig, 2);
            stage.world.views[0].settings = Settings3D {
                glass_layers: 2, taa: false, gtao: false, bloom: false, ..Default::default()
            };
            put(&mut stage, cube, [-6.0, -4.0, -1.15], [6.0, 4.0, -1.0], unlit([0.005; 3]));
            put(&mut stage, cube, [-3.6, -2.3, -0.02], [3.6, 2.3, 0.0], glass([1.0; 3], 0.0));
            if pillar {
                put(&mut stage, cube, [1.37, -3.0, 1.99], [1.52, 3.0, 3.75], unlit([0.002; 3]));
            }
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        let mut worst = 0.0f32;
        for y in 60..140 {
            for x in 219..236 {
                let i = y * SIZE[0] as usize + x;
                worst = worst.max((open.hdr[i] - hidden.hdr[i]).abs().max_element());
            }
        }
        println!("{} pillar changed the sky on the window by {worst:.4}", rig.name);
        assert!(worst < 0.01, "A foreground silhouette covered the sky by {worst}");
    });
}
