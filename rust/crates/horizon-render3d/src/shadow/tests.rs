//! The shadow pages on real devices, against rays the CPU casts and against pages drawn from nothing.
//!
//! Run them with `HORIZON_GPU_TEST=1 cargo test -p horizon-render3d shadow -- --ignored --test-threads=1`.

#[test]
fn coarse_sun_casters_keep_the_root_cut_and_near_detail() {
    use super::plant_shadow_scale;
    use horizon_nanite::ROOT_ERROR;

    for level in 0..10 {
        let texel = 0.25 * f64::from(1_u32 << level) / 128.0;
        assert_eq!(plant_shadow_scale(texel, 0), 1.0);
        let root = plant_shadow_scale(texel, 2);
        let near = plant_shadow_scale(texel, 3);
        let floor = plant_shadow_scale(texel, 4);
        let tapered = plant_shadow_scale(texel, 5);
        assert_eq!(tapered, match level { 0..=2 => 1.0, 3 => 0.5, 4 => 0.25, 5 => 0.125, _ => root });
        assert_eq!(floor, match level { 0..=4 => 1.0, 5 => 0.125, _ => root });
        assert_eq!(near, if level <= 5 { 0.25 } else { root });
        assert!(ROOT_ERROR * 0.01 * root / 65536.0 > 1.0);
        assert!(128.0 * 16.0 * root / (texel as f32 * 0.5) < 1.0);
        let bias = plant_shadow_scale(texel, 1);
        if level < 7 {
            assert_eq!(bias, 1.0);
        } else if level == 7 {
            assert_eq!(bias, 0.5);
        } else {
            // Even a small tree on a single-page retry keeps its root.
            // The largest grove never asks for its children on this cut.
            assert!(ROOT_ERROR * 0.01 * bias / 65536.0 > 1.0);
            assert!(128.0 * 16.0 * bias / (texel as f32 * 0.5) < 1.0);
        }
    }
}

#[test]
fn streamed_shadow_limits_leave_cuts_and_other_worlds_alone() {
    use super::page_limits;
    let base = [256, 12_000];
    let caps = [24, 1_200];
    assert_eq!(page_limits(base, caps, true, false), (caps, true));
    assert_eq!(page_limits([8, 0], caps, true, false), (caps, true));
    assert_eq!(page_limits(base, [0, 900], true, false), ([u32::MAX, 900], true));
    assert_eq!(page_limits(base, [0, 0], true, false), ([u32::MAX; 2], false));
    assert_eq!(page_limits(base, caps, true, true), ([u32::MAX; 2], false));
    assert_eq!(page_limits(base, caps, false, false), (base, false));
}

#[test]
fn sun_strips_keep_the_same_casters_across_page_wraps() {
    // A row and a column from different pages may overlap a box that touches neither page.
    let occupied = [(0u32, 31u32), (31, 0), (3, 16), (4, 17), (28, 29)];
    for wrap in [0u32, 1, 15, 31] {
        let mut table = [0u32; 32];
        let (mut xs, mut ys) = (0u32, 0u32);
        for (x, y) in occupied {
            xs |= 1 << x;
            ys |= 1 << y;
            table[((y + wrap) & 31) as usize] |= 1 << ((x + wrap) & 31);
        }
        for x in 0..32 {
            for y in 0..32 {
                for width in [1, 3, 8, 32] {
                    let span = |lo: u32| (u32::MAX >> (32 - width)) << lo;
                    let columns = (xs & span(x)).rotate_left(wrap);
                    let mut rows = ys & span(y);
                    let mut found = false;
                    while rows != 0 {
                        found |= table[((rows.trailing_zeros() + wrap) & 31) as usize] & columns != 0;
                        rows &= rows - 1;
                    }
                    let expected = occupied.iter().any(|&(a, b)| (x..x + width).contains(&a) && (y..y + width).contains(&b));
                    assert_eq!(found, expected);
                }
            }
        }
    }
}

pub(crate) mod plant;
mod rig;
mod room;
mod yard;

use std::sync::Arc;

use glam::{Quat, Vec3, Vec4Swizzles as _};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use self::rig::*;
use self::room::{closed_room, in_view, near_joints, room};
use self::yard::*;
use super::{BOX_CAP, CAMERA_PAGES, Gpu, LOCAL_PAGES, LOCAL_STRIDE, PAGE_TEXELS, S_BOXES, S_COARSER, VIRTUAL_PAGES, near_groups};
use crate::cull::tests::with_raster;
use crate::light::tests::Stage;
use crate::material::textures::{MapArrays, MapKind, map_handle};
use crate::wind::Sways;
use crate::{CookedTexture, GiMode, RenderWorld3D, TextureFormat3D, TexturePart, View3D};

const POOL: [u32; 2] = [4096, 4096];
/// As in store.wgsl.
const SLOT_STALE: u32 = 1;
const SLOT_ROUGH: u32 = 2;
const SLOT_MIXED: u32 = 16;
const S_SETTLED: usize = 640;
const S_USED: usize = 6;

fn lamps() -> Vec<GpuLight> {
    vec![
        omni(Vec3::new(-4.0, 4.0, 3.0), 14.0, Vec3::new(3.0, 1.2, 0.4)),
        spot(Vec3::new(7.0, 6.0, 5.0), Vec3::new(3.0, 0.0, -3.0), 32.0, 18.0, Vec3::new(0.6, 2.0, 4.0)),
    ]
}

/// The sun's texel at a point, as `sun_level` picks it, and never less than the texel of the finest level.
fn sun_texel(world: &crate::RenderWorld3D, position: Vec3) -> f32 {
    let view = world.views.last().unwrap();
    let (pixel, _) = super::pixel_size(&view.camera, view.extent[1]);
    let finest = 0.25 / 128.0;
    let level = (pixel * view.camera.position.distance(position) / finest).max(1.0).log2().ceil();
    finest * level.exp2()
}

/// Asks about `count` points the camera sees, and then about more dark ones until there are 100 of those.
fn check_receivers(rig: &Rig, light: Option<u32>, margin: impl Fn(Vec3) -> f32, count: usize, what: &str) {
    let wrong = wrong_receivers(rig, light, margin, count, 100, what);
    assert_eq!(wrong, [0, 0], "{}, {what}", rig.name);
}

/// The same with `shaded` dark ones. It says how many have a wrong answer, with one read and with the filter.
fn wrong_receivers(rig: &Rig, light: Option<u32>, margin: impl Fn(Vec3) -> f32, count: usize, shaded: usize, what: &str) -> [usize; 2] {
    let rays = Rays::new(&rig.world);
    let mut random = Random(3);
    let (mut sure, mut dark) = (vec![], 0);
    for _ in 0..200 {
        for (receiver, lit) in rays.receivers(&rig.world, light, &margin, count, &mut random) {
            let Some(lit) = lit else { continue };
            if sure.len() < count || (dark < shaded && !lit) {
                sure.push((receiver, lit));
                dark += usize::from(!lit);
            }
        }
        if sure.len() >= count && dark >= shaded {
            break;
        }
    }
    let count = sure.len();
    let answers = rig.ask(&sure.iter().map(|(r, _)| *r).collect::<Vec<_>>());
    let mut wrong = [0; 2];
    for ((receiver, lit), answer) in sure.iter().zip(&answers) {
        for (kind, wrong) in wrong.iter_mut().enumerate() {
            if answer[kind] != f32::from(u8::from(*lit)) {
                *wrong += 1;
                if *wrong < 6 {
                    let reach = margin(receiver.position);
                    println!("  {what}: {receiver:?} should be lit: {lit}, and is {answer:?}. The next edge is more than {reach} m away");
                }
            }
        }
    }
    println!(
        "{}, {what}: {count} points, {dark} in shadow, wrong with one read {}, with the filter {}",
        rig.name, wrong[0], wrong[1]
    );
    assert!(dark >= shaded && count > dark, "{what}: only {dark} of {count} points in shadow");
    wrong
}

#[test]
#[ignore = "needs a GPU"]
fn shadow_matches_ray_cast() {
    each("shadow_matches_ray_cast", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        println!("{name}: {} pages drawn, state {:?}", rig.drawn(), &rig.state()[..8]);
        let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
        check_receivers(&rig, None, texel, 5_000, "sun");
        for light in 0..2 {
            let from = Vec3::from(rig.world.lights[light as usize].position);
            // 256 texels for a face are the coarsest these lights may have.
            check_receivers(&rig, Some(light), |at| at.distance(from) * 2.0 / 256.0 * 4.0, 5_000, &format!("light {light}"));
        }
    });
}

/// A lamp that is switched off takes its shadow along, and no other lamp's.
#[test]
#[ignore = "needs a GPU"]
fn a_lamp_that_goes_out_leaves_the_shadows_of_others() {
    each("a_lamp_that_goes_out_leaves_the_shadows_of_others", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.environment.flags &= !SUN_SHADOWS;
        (world.lights, world.light_ids) = (lamps(), vec![1, 2]);
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.world.views[0].cut = false;
        (0..8).for_each(|_| rig.draw());
        rig.world.lights.remove(0);
        rig.world.light_ids.remove(0);
        for frame in 0..10 {
            rig.draw();
            assert_eq!(rig.drawn(), 0, "{name}: frame {frame} without the first lamp");
        }
        rig.world.lights.insert(0, lamps()[0]);
        rig.world.light_ids.insert(0, 1);
        rig.draw();
        assert!(rig.drawn() > 0, "{name}: it is back, and has no shadow");
        for light in 0..2 {
            let from = Vec3::from(rig.world.lights[light as usize].position);
            check_receivers(&rig, Some(light), |at| at.distance(from) * 2.0 / 256.0 * 4.0, 5_000, &format!("light {light}"));
        }
    });
}

#[test]
#[ignore = "needs a GPU"]
fn still_scene_draws_no_shadow_pages() {
    each("still_scene_draws_no_shadow_pages", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        let first = rig.drawn();
        let before = rig.pages();
        assert_eq!(before.len() as u32, first, "{name}: every page is drawn once");
        assert!(first > 100, "{name}: {first}");
        for frame in 0..40 {
            rig.draw();
            assert_eq!(rig.drawn(), 0, "{name}: frame {frame}");
        }
        assert!(before == rig.pages(), "{name}: a page has changed");
        println!("{name}: {first} pages in the first frame, 0 in the next 40");
    });
}

/// Pack a real list with swaying casters. Pages that lost no pair must
/// survive the retry. Once settled, wind samples the saved plant fields.
#[test]
#[ignore = "needs a GPU"]
fn a_still_forest_recovers_from_a_full_shadow_list() {
    each("a_still_forest_recovers_from_a_full_shadow_list", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        let settings = &mut world.views[0].settings;
        settings.foliage = 1.0;
        settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        world.views[0].cut = false;
        let mut models = meshes();
        models.push(plant::tree());
        for x in [-4.0, 0.0, 4.0] {
            for z in [-3.0, 1.0, 5.0] {
                let mut tree = instance(models.len() as u32 - 1, Vec3::new(x, 0.0, z), Quat::IDENTITY, Vec3::ONE);
                tree.flags |= crate::wind::tests::swaying(9, 0);
                world.instances.push(tree);
            }
        }
        world.wind = crate::wind::Wind { direction: glam::Vec2::X, strength: 0.6, ..Default::default() };
        let mut rig = Rig::new(name, gpu, &models, world);
        // Limit the writer and all its readers. The counters come from cs_expand.
        rig.shadow.sway_pair_limit = 96;
        rig.draw();
        let state = rig.state();
        let first = state[3];
        assert_eq!(state[1], 64, "{name}: {} pairs for {} pages", state[770], first);
        assert!(state[770] > rig.shadow.sway_pair_limit);
        let resident = |rig: &Rig| read::<u32>(&rig.gpu, &rig.scene.shadow_table, 0, LOCAL_PAGES.into());
        let kept = resident(&rig);
        let count = kept.iter().filter(|&&slot| slot != 0).count() as u32;
        assert!(count > 0 && count < first, "{name}: retained {count} of {first}");
        rig.draw();
        let retry = rig.state()[3];
        assert!((1..=state[509]).contains(&retry) && retry < first, "{name}: retried {retry} pages");
        assert!(kept.iter().zip(resident(&rig)).all(|(&slot, now)| slot == 0 || slot == now));
        for _ in 0..256 {
            rig.draw();
            if rig.state()[3] == 0 { break; }
        }
        assert_eq!(rig.drawn(), 0, "{name}: the camera never settled");
        rig.hidden();
        let mut total = 0;
        for frame in 1..=60 {
            rig.world.wind.time = f64::from(frame) / 30.0;
            rig.draw();
            total += rig.drawn();
        }
        assert_eq!(total, 0, "{name}: a still camera redrew {total} pages in 60 frames");
        println!("{name}: {first} at startup, {retry} on retry, {total} over 60 settled frames");

        // Force a refresh with too little room to replace the wind fields.
        // The atlas must still answer with the last complete version.
        let before = resident(&rig);
        let (_, picture) = rig.picture();
        rig.shadow.sway_pair_limit = 1;
        rig.shadow.coarsest = 2.0 * rig.scene.coarser_shadows;
        rig.draw();
        assert_eq!(rig.state()[1], 64, "{name}: refresh did not overflow");
        assert!(before.iter().zip(resident(&rig)).all(|(&slot, now)| slot == 0 || slot == now));
        let (_, after) = rig.picture();
        let changes = picture.iter().zip(after).filter(|(a, b)| a.abs_diff(*b) > 8).count();
        assert!(changes < picture.len() / 1000, "{name}: {changes} colour channels changed on a failed refresh");
    });
}

/// The lists that go with the instances grow with them, and keep what they know.
#[test]
#[ignore = "needs a GPU"]
fn a_world_that_grows_keeps_its_shadows() {
    each("a_world_that_grows_keeps_its_shadows", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.draw();
        let (first, room) = (rig.world.instances.len() as u32, rig.scene.capacity.instances);
        for i in 0..2 * room {
            let place = Vec3::new(0.0, 2.0, 4.0) + Vec3::Y * 1e-3 * i as f32;
            rig.world.instances.push(instance(BALL, place, Quat::IDENTITY, Vec3::splat(0.2)));
        }
        rig.reserve(4 * room);
        rig.world.moved = vec![first..first + 2 * room];
        rig.draw();
        let (drawn, all) = (rig.drawn(), rig.pages().len() as u32);
        println!("{name}: {drawn} of {all} pages drawn when it grew");
        assert!(drawn > 0 && drawn < all / 3, "{name}: {drawn} of {all}");
        // Where this one was is known only from before.
        shift(&mut rig, &[62], Vec3::new(0.5, 0.0, 0.0));
        rig.draw();
        same_as_drawn_from_nothing(&mut rig, "grown");
    });
}

/// Frames until the passes stop, or `most`.
fn frames_to_rest(rig: &mut Rig, most: u32) -> u32 {
    for frame in 0..most {
        let clock = rig.shadow.clock;
        rig.draw();
        // This also waits for the answer about the frame.
        rig.state();
        if rig.shadow.clock == clock {
            return frame;
        }
    }
    most
}

/// With the jitter going on, the passes stop when nothing changes, look again now and then, and start at once when
/// something does.
#[test]
#[ignore = "needs a GPU"]
fn a_still_picture_records_no_passes() {
    each("a_still_picture_records_no_passes", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.jitter = true;
        let frames = frames_to_rest(&mut rig, 60);
        println!("{name}: at rest after {frames} frames");
        assert!((8..40).contains(&frames), "{name}: {frames}");
        let clock = rig.shadow.clock;
        for _ in 0..99 {
            rig.draw();
            rig.state();
        }
        assert_eq!(rig.shadow.clock - clock, 3, "{name}: one look in 33 frames");
        let changes: [(&str, fn(&mut Rig)); 5] = [
            ("box", |rig| {
                rig.world.instances[62].world[0][3] += 0.5;
                rig.world.moved.push(62..63);
            }),
            ("lamp", |rig| rig.world.lights[0].position[0] += 0.3),
            ("sun", |rig| {
                let turned = Quat::from_rotation_z(0.05) * Vec3::from(rig.world.environment.sun_direction);
                rig.world.environment.sun_direction = turned.to_array();
            }),
            ("camera", |rig| rig.world.views[0].camera.position.x += 1.0),
            ("instance", |rig| rig.world.instances.truncate(rig.world.instances.len() - 1)),
        ];
        for (what, change) in changes {
            change(&mut rig);
            let clock = rig.shadow.clock;
            rig.draw();
            assert_eq!(rig.shadow.clock, clock + 1, "{name}: the {what} went unnoticed");
            assert!(rig.drawn() > 0, "{name}: {what}");
            let frames = frames_to_rest(&mut rig, 60);
            assert!(frames < 60, "{name}: no rest after the {what}");
        }
        rig.jitter = false;
        rig.world.moved.push(0..1);
        rig.draw();
        same_as_drawn_from_nothing(&mut rig, "after resting");
    });
}

/// A mesh comes to be drawn frames after the world named it. What has it throws its shadow from then on, though nothing
/// moved, and the passes stop again.
#[test]
#[ignore = "needs a GPU"]
fn a_mesh_that_arrives_throws_its_shadow() {
    each("a_mesh_that_arrives_throws_its_shadow", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.take_mesh(BALL as usize);
        let frames = frames_to_rest(&mut rig, 60);
        assert!(frames < 60, "{name}: no rest without the balls");
        let without = rig.pages();
        rig.give_mesh(BALL as usize);
        let clock = rig.shadow.clock;
        rig.draw();
        assert_eq!(rig.shadow.clock, clock + 1, "{name}: the balls went unnoticed");
        let drawn = rig.drawn();
        let frames = frames_to_rest(&mut rig, 60);
        println!("{name}: {drawn} of {} pages drawn for the balls, at rest {frames} frames later", without.len());
        assert!(drawn > 0 && frames < 60, "{name}: {drawn} pages, {frames} frames");
        assert!(without != rig.pages(), "{name}: the balls throw no shadow");
        same_as_drawn_from_nothing(&mut rig, "after the balls arrived");
    });
}

/// The limit on work spreads the pages over many frames, and meshes arrive at another moment in each start. Whoever waits
/// until no page is waiting any more gets the same shadows every time.
#[test]
#[ignore = "needs a GPU"]
fn two_starts_end_with_the_same_shadows() {
    each("two_starts_end_with_the_same_shadows", |name, gpu| {
        let start = |arrives: u32| {
            let mut world = yard([1280, 720], POOL);
            world.lights = lamps();
            let view = &mut world.views[0];
            (view.cut, view.settings.shadow_work_limit) = (false, 150);
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            rig.jitter = true;
            rig.take_mesh(BALL as usize);
            for frame in 0.. {
                if frame == arrives {
                    rig.give_mesh(BALL as usize);
                }
                rig.draw();
                // This also waits for the answer about the frame.
                let drawn = rig.drawn();
                let waiting = rig.shadow.is_waiting();
                assert!(waiting || drawn == 0, "{name}: {drawn} pages were drawn in frame {frame}");
                if !waiting && frame > arrives {
                    println!("{name}: the balls came in frame {arrives}, and all was drawn {} frames later", frame - arrives);
                    assert!(frame - arrives > 12, "{name}: the limit made nothing wait");
                    break;
                }
                assert!(frame < 300, "{name}: still waiting");
            }
            // The pixels take turns for four frames.
            rig.jitter = false;
            (0..5).for_each(|_| rig.draw());
            rig
        };
        let (early, mut late) = (start(1), start(40));
        assert!(same_but_for_rounding(&early.pages(), &late.pages()), "{name}: the two differ");
        same_as_drawn_from_nothing(&mut late, "after waiting");
    });
}

/// What arrives while a scene opens or after a cut has its shadows ten frames later, whatever the limit on work says. What
/// arrives later goes by the limit.
#[test]
#[ignore = "needs a GPU"]
fn an_opening_scene_has_its_shadows_soon() {
    each("an_opening_scene_has_its_shadows_soon", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        (world.views[0].cut, world.views[0].settings.shadow_work_limit) = (false, 60);
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        // The balls arrive some frames after the start. The answer is the last frame after that in which a page was drawn.
        let arrive = |rig: &mut Rig, frames: u32| {
            rig.take_mesh(BALL as usize);
            rig.start_again();
            (0..frames).for_each(|_| rig.draw());
            rig.give_mesh(BALL as usize);
            let mut drawn = |frame: u32| {
                rig.draw();
                (rig.drawn() > 0).then_some(frame)
            };
            (1..=200).filter_map(&mut drawn).last().unwrap_or(0)
        };
        let opening = arrive(&mut rig, 4);
        same_as_drawn_from_nothing(&mut rig, "after opening");
        let later = arrive(&mut rig, 40);
        println!("{name}: {opening} frames while it opens, {later} later on");
        assert!(opening <= super::OPENS_IN && later > 2 * super::OPENS_IN, "{name}: {opening}, {later}");
    });
}

/// More things move than the list of boxes has room for. Their groups stand in for them, so pages far from all of them
/// stay as they are.
#[test]
#[ignore = "needs a GPU"]
fn ten_thousand_movers_leave_far_pages_alone() {
    each("ten_thousand_movers_leave_far_pages_alone", |name, gpu| {
        let mut world = yard([1280, 720], [8192, 8192]);
        world.lights = lamps();
        let first = world.instances.len();
        // Not quite in rows. Where the edges of a row all meet the middles of texels, rounding decides each of them, and
        // that differs with the place a page has in the atlas.
        let mut random = Random(7);
        for i in 0..10_000 {
            let [x, y, z] = [i % 25, i / 25 % 16, i / 400].map(|v| v as f32 * 0.3 + random.between(0.0, 0.1));
            let place = Vec3::new(18.0 + x, 0.2 + y, -26.0 + z);
            world.instances.push(instance(BOX, place, Quat::IDENTITY, Vec3::splat(0.1)));
        }
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        for step in 0..4 {
            let wanted = rig.pages().len();
            for mover in &mut rig.world.instances[first..] {
                mover.world[0][3] += 0.05;
            }
            rig.world.moved.push(first as u32..first as u32 + 10_000);
            rig.draw();
            let boxes = rig.state()[S_BOXES as usize];
            println!("{name}: step {step}, {boxes} boxes, {} of {wanted} pages drawn", rig.drawn());
            assert!(boxes > BOX_CAP, "{name}: {boxes}");
            assert!(rig.drawn() > 0 && rig.drawn() as usize * 2 < wanted, "{name}: {} of {wanted}", rig.drawn());
        }
        same_as_drawn_from_nothing(&mut rig, "after ten thousand moves");
    });
}

/// Changing the depth origin must keep the old grid and its shadows,
/// even when the only draws allowed are for uncovered receivers.
#[test]
#[ignore = "needs a GPU"]
fn a_ride_with_no_spare_draws_keeps_the_shadow_across_a_new_anchor() {
    each("a_ride_with_no_spare_draws_keeps_the_shadow_across_a_new_anchor", |name, gpu| {
        let mut world = yard([384, 216], POOL);
        world.environment.sun_direction = Vec3::new(0.64, -0.615, 0.46).normalize().into();
        // Carry the yard to the boundary of the plane selected at x = 272.
        for instance in &mut world.instances {
            instance.world[0][3] += 128.0;
        }
        let view = &mut world.views[0];
        view.settings.foliage = 1.0;
        view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        view.settings.shadow_page_limit = 0;
        view.settings.shadow_work_limit = 0;
        view.cut = false;
        let rays = Rays::new(&world);
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        let mut reference = Vec::new();
        // Both rides use the same turns of the pixel mask.
        for limited in [false, true] {
            rig.start_again();
            rig.shadow.no_spare_draws = limited;
            for (step, x) in [272.0, 134.0, 131.0, 129.0, 128.0, 127.0, 126.0, 124.0].into_iter().enumerate() {
                let view = &mut rig.world.views[0];
                view.previous = view.camera;
                view.camera.position.x = x;
                if step == 0 { view.previous = view.camera; }
                rig.draw();
                let ([width, _], pixels) = rig.picture();
                if !limited {
                    reference.push(pixels);
                    continue;
                }
                if x == 127.0 {
                    assert!(!rig.shadow.cameras[0].clip.is_anew(), "{name}");
                }
                // Checks every waiting slot for a resident chain up to the root.
                rig.hidden();
                let mut dark = 0;
                for (i, (old, new)) in reference[step].chunks_exact(4).zip(pixels.chunks_exact(4)).enumerate() {
                    if old[0] < 110 { dark += 1; }
                    if (0..3).all(|c| new[c] <= old[c].saturating_add(32)) { continue; }
                    let pixel = [i as u32 % width, i as u32 / width];
                    let (position, normal) = rays.seen(&rig.world, pixel).expect("a receiver changed");
                    let receiver = Receiver { position, normal, light: NONE };
                    let toward = -Vec3::from(rig.world.environment.sun_direction) * 1000.0;
                    let edge = rays.light_at(&receiver, toward, 2.0 * sun_texel(&rig.world, position)).is_none();
                    assert!(edge, "{name} at x={x}, pixel {pixel:?} brightened from {old:?} to {new:?}");
                }
                if x == 127.0 { assert!(dark > 500, "{name}: the ride missed the shade"); }
            }
        }
    });
}

/// A metre per frame at 30 Hz. The yard and its lighting stay fixed
/// while the camera crosses the boundary on Z and on both axes together.
#[test]
#[ignore = "needs a GPU"]
fn a_ride_across_z_and_diagonally_keeps_its_light() {
    each("a_ride_across_z_and_diagonally_keeps_its_light", |name, gpu| {
        for direction in [Vec3::Z, (Vec3::X + Vec3::Z).normalize()] {
            let mut world = yard([384, 216], POOL);
            world.environment.sun_direction = Vec3::new(0.46, -0.615, 0.64).normalize().into();
            let view = &mut world.views[0];
            let border = Vec3::new(128.0, view.camera.position.y, 128.0);
            let shift = border - view.camera.position;
            for instance in &mut world.instances {
                instance.world[0][3] += shift.x;
                instance.world[2][3] += shift.z;
            }
            view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
            view.settings.foliage = 1.0;
            view.cut = false;
            view.camera.position = border + 200.0 * direction;
            view.previous = view.camera;
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            rig.draw();
            let mut previous = None;
            for step in -3..=3 {
                let view = &mut rig.world.views[0];
                view.previous = view.camera;
                view.camera.position = border - direction * step as f32;
                rig.draw();
                rig.hidden();
                assert_eq!(rig.state()[1], 0, "{name}: overflow at {step}");
                assert!(!rig.shadow.cameras[0].clip.is_anew(), "{name} at {step}");
                let (_, picture) = rig.picture();
                let y = picture.chunks_exact(4).map(|p| 0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])).sum::<f64>()
                    / (picture.len() / 4) as f64;
                if let Some(last) = previous {
                    assert!((0.9..=1.1).contains(&(y / last)), "{name} at {step}: {last} to {y}");
                }
                previous = Some(y);
            }
        }
    });
}

/// With a limit, pages take turns. One that waits shows what it had before, and at the end all are right.
#[test]
#[ignore = "needs a GPU"]
fn a_page_over_the_limit_shows_its_old_shadow() {
    each("a_page_over_the_limit_shows_its_old_shadow", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        // Above the picture, so that only its shadow is seen.
        world.instances.push(instance(BOX, Vec3::new(-6.3, 14.0, -6.2), Quat::IDENTITY, Vec3::new(4.0, 0.2, 4.0)));
        let mover = world.instances.len() - 1;
        world.views[0].cut = false;
        world.views[0].settings.shadow_page_limit = 4;
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        assert!(rig.drawn() > 50, "{name}: the first picture is whole, {}", rig.drawn());
        rig.draw();
        let before = rig.pages();
        rig.world.instances[mover].world[0][3] += 1.0;
        rig.world.moved.push(mover as u32..mover as u32 + 1);
        rig.draw();
        // `pages` fails when one that is wanted is hidden.
        let after = rig.pages();
        assert_eq!((rig.drawn(), after.len()), (4, before.len()), "{name}");
        let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert!(changed <= 4, "{name}: {changed}");
        let mut turns = 1;
        while rig.drawn() > 0 {
            rig.draw();
            turns += 1;
            assert!(rig.drawn() <= 4 && turns < 200, "{name}: turn {turns}");
        }
        println!("{name}: {turns} frames until all pages were right");
        assert!(turns > 3, "{name}: {turns}");
        same_as_drawn_from_nothing(&mut rig, "after waiting");
    });
}

/// The yard under two lamps without a sun, whose list of pairs holds a part of what a whole frame needs, and which has come to rest.
fn lamps_with_little_room(name: &'static str, gpu: &Gpu, share: u32) -> Rig {
    let start = |room: u32| {
        crate::trial::PAIR_ROOM.set(room as f32);
        let mut world = yard([1280, 720], POOL);
        world.environment.flags &= !SUN_SHADOWS;
        world.lights = lamps();
        Rig::new(name, gpu.clone(), &meshes(), world)
    };
    let mut all = start(0);
    all.draw();
    let mut rig = start(all.state()[S_PAIRS] / share);
    rig.draw();
    assert_ne!(rig.state()[1], 0, "{name}: everything fits");
    for frame in 0.. {
        assert!(frame < 256, "{name}: the lamps never have their shadows");
        // With a cut all that waits is drawn, and as much as the last frame says that fits.
        rig.draw();
        let state = rig.state();
        if (state[1], state[3]) == (0, 0) {
            break;
        }
    }
    rig
}

/// How many pages of lamps that somebody wants have nothing to show, and how many show an old shadow.
fn lamp_pages_that_lack(rig: &Rig, before: &[u32]) -> [usize; 2] {
    let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
    let table: Vec<u32> = read(&rig.gpu, &rig.scene.shadow_table, 0, VIRTUAL_PAGES.into());
    let wanted = slots.iter().filter(|[page, used, ..]| *page > LOCAL_PAGES && *used == rig.shadow.clock);
    let was_there = |page: usize| before.get(page).is_none_or(|slot| *slot != 0);
    wanted.fold([0; 2], |[gone, old], [page, _, _, state]| {
        let page = *page as usize - 1;
        let shows = table[page] != 0;
        [gone + usize::from(!shows && was_there(page)), old + usize::from(shows && state & SLOT_STALE != 0)]
    })
}

/// A probe that is taken anew draws all its pages at once, and when many things have moved a list is full. A page of a lamp that
/// doesn't fit shows its old shadow then, as one of the sun does. Without any the lamp would shine through everything for a frame.
#[test]
#[ignore = "needs a GPU"]
fn a_full_list_leaves_lamps_their_shadows() {
    each("a_full_list_leaves_lamps_their_shadows", |name, gpu| {
        let mut rig = lamps_with_little_room(name, &gpu, 3);
        let movers: Vec<_> = (1..63).collect();
        let (mut full, mut old) = (0, 0);
        for frame in 0..24 {
            let before: Vec<u32> = read(&rig.gpu, &rig.scene.shadow_table, 0, VIRTUAL_PAGES.into());
            shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01));
            rig.draw();
            let lack = lamp_pages_that_lack(&rig, &before);
            println!("{name}: frame {frame}, lists {}, {} pages drawn, {} gone, {} old", rig.state()[1], rig.state()[3], lack[0], lack[1]);
            assert_eq!(lack[0], 0, "{name}: pages with nothing to show in frame {frame}");
            full += u32::from(rig.state()[1] != 0);
            old = old.max(lack[1]);
        }
        assert!(full > 0 && old > 0, "{name}: {full} frames with a full list, {old} old pages");
    });
}

#[test]
#[ignore = "needs a GPU"]
fn a_redraw_limit_keeps_the_previous_lamp_pages() {
    each("a_redraw_limit_keeps_the_previous_lamp_pages", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.environment.flags &= !SUN_SHADOWS;
        world.lights = lamps();
        world.views[0].cut = false;
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.draw();
        rig.shadow.redraw_limit = 4;
        let movers: Vec<_> = (1..63).collect();
        let mut kept = 0;
        let mut drawn = 0;
        for frame in 0..12 {
            let before = read(&rig.gpu, &rig.scene.shadow_table, 0, VIRTUAL_PAGES.into());
            shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01));
            rig.draw();
            let [missing, stale] = lamp_pages_that_lack(&rig, &before);
            assert!(missing == 0 && rig.drawn() <= 4, "{name}: {missing} missing, {} drawn at frame {frame}", rig.drawn());
            kept = kept.max(stale);
            drawn += rig.drawn();
        }
        assert!(kept > 0 && drawn > 0, "{name}: {kept} kept, {drawn} drawn");
    });
}

/// An old shadow doesn't stay for long. Whatever has moved while the list was full, a thing or the lamp itself, every page is right a few
/// frames after it has come to rest.
#[test]
#[ignore = "needs a GPU"]
fn an_old_shadow_goes_soon_after_a_full_list() {
    each("an_old_shadow_goes_soon_after_a_full_list", |name, gpu| {
        /// Frames.
        const SOON: usize = 8;
        for what in ["things", "a lamp"] {
            let mut rig = lamps_with_little_room(name, &gpu, 3);
            let movers: Vec<_> = (1..63).collect();
            let mut full = 0;
            for _ in 0..12 {
                shift(&mut rig, &movers, Vec3::new(0.05, 0.0, 0.02));
                if what == "a lamp" {
                    let lamp = &mut rig.world.lights[0];
                    lamp.position = (Vec3::from(lamp.position) + Vec3::new(0.05, 0.0, -0.03)).into();
                }
                rig.draw();
                full += u32::from(rig.state()[1] != 0);
            }
            assert!(full > 0, "{name}, {what}: the list was never full");
            let mut frames = 0;
            loop {
                rig.draw();
                let lack = lamp_pages_that_lack(&rig, &[]);
                if lack == [0; 2] && rig.state()[1] == 0 && !rig.shadow.locals.is_late() {
                    break;
                }
                frames += 1;
                println!("{name}, {what}: {frames} frames after the last step, {} pages gone, {} old", lack[0], lack[1]);
                assert!(frames < 100, "{name}, {what}: an old shadow stays");
            }
            println!("{name}, {what}: every page is right {frames} frames after the last step, the list was full in {full}");
            assert!(frames <= SOON, "{name}, {what}: {frames} frames");
            for light in 0..2 {
                let from = Vec3::from(rig.world.lights[light as usize].position);
                let margin = |at: Vec3| at.distance(from) * 2.0 / 256.0 * 4.0;
                check_receivers(&rig, Some(light), margin, 2_000, &format!("light {light} after {what} moved"));
            }
        }
    });
}

/// The work of a frame stays near its limit when everything moves, no page that is wanted is hidden for it, and at the
/// end all are right. A scene that has just opened may go over it for ten frames, though none of them does more than twice an
/// even part of all the work.
#[test]
#[ignore = "needs a GPU"]
fn work_over_the_limit_waits() {
    use crate::trial::CASTER_SHADOW_REST;
    each("work_over_the_limit_waits", |name, gpu| {
        // A mover may leave its shadow a part of a texel off, and here all pages have to be the same.
        CASTER_SHADOW_REST.set(0.0);
        // The second one is less than an even part, so only there the hurry has something to do.
        for limit in [150, 40] {
            let start = || Rig::new(name, gpu.clone(), &meshes(), yard([1280, 720], POOL));
            let (mut rig, mut other) = (start(), start());
            rig.world.views[0].cut = false;
            rig.world.views[0].settings.shadow_work_limit = limit;
            rig.draw();
            let all = rig.pairs();
            let movers: Vec<_> = (1..63).collect();
            let mut frames = vec![];
            for _ in 0..2 * super::OPENS_IN {
                shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01));
                rig.draw();
                // `pages` fails when one that is wanted is hidden.
                rig.pages();
                frames.push(rig.pairs());
            }
            let mut turns = 1;
            while rig.drawn() > 0 {
                rig.draw();
                frames.push(rig.pairs());
                turns += 1;
                assert!(turns < 200, "{name}: turn {turns}");
            }
            println!("{name}: {all} pairs for all, limit {limit}, {turns} frames until all pages were right, pairs {frames:?}");
            let (opening, later) = frames.split_at(super::OPENS_IN as usize);
            let most = |frames: &[u32]| frames.iter().copied().max().unwrap_or(0);
            let (opening, later) = (most(opening), most(later));
            // The sums are guesses of what a page costs, so a frame gets some room.
            assert!(all > 4 * limit && later < 2 * limit, "{name}: {later} of {limit} pairs in a frame, {all} for all");
            let part = all / (super::OPENS_IN - 1);
            assert!(
                opening < 2 * limit.max(2 * part),
                "{name}: {opening} pairs in a frame while it opens, {part} is an even part"
            );
            same_as_beside(&rig, &mut other, "after waiting");
        }
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
    });
}

/// Something that moves throws a shadow on itself, and it flickers when that is the one of an older frame. So when all that moves takes
/// a third more than the limit, every page still has it where it is in this frame.
#[test]
#[ignore = "needs a GPU"]
fn what_moves_may_go_a_little_over_the_limit() {
    use crate::trial::CASTER_SHADOW_REST;
    each("what_moves_may_go_a_little_over_the_limit", |name, gpu| {
        // A mover may leave its shadow a part of a texel off, and here all pages have to be the same.
        CASTER_SHADOW_REST.set(0.0);
        let start = || Rig::new(name, gpu.clone(), &meshes(), RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) });
        let (mut rig, mut other) = (start(), start());
        rig.world.views[0].cut = false;
        let settings = &mut rig.world.views[0].settings;
        (settings.shadow_page_limit, settings.shadow_work_limit) = (0, 0);
        let movers: Vec<_> = (1..63).collect();
        let step = |rig: &mut Rig| {
            shift(rig, &movers, Vec3::new(0.01, 0.0, 0.005));
            rig.draw();
        };
        (0..super::OPENS_IN + 5).for_each(|_| step(&mut rig));
        let all = rig.work();
        rig.world.views[0].settings.shadow_work_limit = all * 3 / 4;
        for frame in 0..12 {
            step(&mut rig);
            println!("{name}: frame {frame}, {} of {all} with a limit of {}", rig.work(), all * 3 / 4);
            if frame % 4 == 3 {
                same_as_beside(&rig, &mut other, &format!("frame {frame}"));
            }
        }
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
    });
}

/// Under many lamps far more pages wait than either limit lets through, and they lie all over the list of slots. Every frame
/// still draws about as much as the limits allow, and not only the few pages that come early in both. It counts the work, since
/// the pages can be a few heavy ones or many light ones, as the threads of the card happen to take them.
#[test]
#[ignore = "needs a GPU"]
fn a_crowd_that_waits_uses_the_whole_limit() {
    each("a_crowd_that_waits_uses_the_whole_limit", |name, gpu| {
        /// About so many pages of the usual weight fit into a frame's work, and more into its number of pages.
        const FIT: u32 = 16;
        const FRAMES: u32 = 40;
        let mut world = yard([2560, 1440], [8192, 8192]);
        let mut random = Random(7);
        world.lights = (0..24)
            .map(|_| {
                let place = Vec3::new(random.between(-10.0, 10.0), random.between(2.0, 5.0), random.between(-12.0, 6.0));
                omni(place, 9.0, Vec3::splat(0.3))
            })
            .collect();
        let first = world.instances.len() as u32;
        // Spread over the yard, so that every page has some of them.
        for _ in 0..1_000 {
            let place = Vec3::new(random.between(-14.0, 14.0), random.between(0.2, 5.0), random.between(-16.0, 9.0));
            world.instances.push(instance(BOX, place, random.rotation(), Vec3::splat(0.15)));
        }
        let settings = &mut world.views[0].settings;
        (settings.shadow_page_limit, settings.shadow_work_limit) = (0, 0);
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        let (wanted, all) = (rig.pages().len() as u32, rig.pairs());
        let limit = all * FIT / wanted.max(1);
        let view = &mut rig.world.views[0];
        view.cut = false;
        (view.settings.shadow_page_limit, view.settings.shadow_work_limit) = (128, limit);
        let movers: Vec<_> = (first..first + 1_000).collect();
        let (mut fewest, mut drawn, mut work) = (u32::MAX, 0, 0);
        for frame in 0..FRAMES + 20 {
            shift(&mut rig, &movers, Vec3::new(0.01, 0.0, 0.01));
            rig.draw();
            // The first frames hurry, and know little of what a page costs.
            if frame >= 20 {
                fewest = fewest.min(rig.drawn());
                drawn += rig.drawn();
                work += rig.work();
            }
        }
        let [mean, work] = [drawn, work].map(|sum| sum as f32 / FRAMES as f32);
        println!(
            "{name}: {wanted} pages with {all} pairs, {limit} fit, {work:.0} drawn in {mean:.1} pages a frame, at least {fewest} pages"
        );
        assert!(wanted > 1_000, "{name}: only {wanted} pages wait");
        assert!(fewest > 0 && work > limit as f32 / 2.0, "{name}: {work:.0} of {limit} drawn a frame, at least {fewest} pages");
    });
}

/// The pages of lamps, numbered by lamp and face. Which views a lamp has depends on how often it has moved, and those it
/// had before keep their pages for a few frames.
fn pages_by_lamp(rig: &Rig) -> Vec<Page> {
    let mut pages = rig.pages();
    pages.retain_mut(|page| {
        let Some(at) = page.number.checked_sub(LOCAL_PAGES) else { return false };
        let view = at / LOCAL_STRIDE;
        let mut held = rig.shadow.locals.held().iter().enumerate();
        let Some((lamp, held)) = held.find(|(_, held)| (held.first..held.first + held.count).contains(&view)) else {
            return false;
        };
        page.number = (lamp as u32 * 6 + view - held.first) * LOCAL_STRIDE + at % LOCAL_STRIDE;
        true
    });
    pages
}

/// Spots that shine up into the air light nothing that is seen. So the lamp below them has the same pages as without them, and
/// none of its fine ones go to them, however strong they are.
#[test]
#[ignore = "needs a GPU"]
fn spots_that_shine_elsewhere_take_no_pages() {
    each("spots_that_shine_elsewhere_take_no_pages", |name, gpu| {
        let pages = |spots: i32| {
            let mut world = yard([1280, 720], POOL);
            world.environment.flags &= !SUN_SHADOWS;
            world.lights = vec![lamps()[0]];
            let up = |i: i32| {
                let at = Vec3::new(i as f32 * 2.0 - 7.0, 8.0, 3.0);
                spot(at, at + Vec3::Y, 30.0, 30.0, Vec3::splat(100.0))
            };
            world.lights.extend((0..spots).map(up));
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            (0..12).for_each(|_| rig.draw());
            let mut pages: Vec<_> = pages_by_lamp(&rig).iter().map(|page| page.number).collect();
            pages.sort_unstable();
            pages
        };
        let alone = pages(0);
        let finest = alone.iter().filter(|page| *page % LOCAL_STRIDE < 64).count();
        println!("{name}: {} pages, {finest} of them fine", alone.len());
        assert!(finest > 10, "{name}: {finest}");
        assert_eq!(pages(8), alone, "{name}");
    });
}

/// Two lamps glide, once with room for all of their pages in a frame and once with an eighth of it. Their shadows are those
/// of where they were some frames ago, whole in every frame, and once they stop those of where they are.
#[test]
#[ignore = "needs a GPU"]
fn lamps_that_move_keep_their_shadows() {
    each("lamps_that_move_keep_their_shadows", |name, gpu| {
        const STEP: Vec3 = Vec3::new(0.02, 0.0, -0.01);
        for part in [1, 8] {
            let mut world = yard([1280, 720], POOL);
            world.lights = lamps();
            world.environment.flags &= !SUN_SHADOWS;
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            rig.draw();
            let all = rig.pairs();
            // Costs are guesses, so with room for twice of it all of it fits.
            let limit = if part == 1 { 2 * all } else { all / part };
            let view = &mut rig.world.views[0];
            view.cut = false;
            view.settings.shadow_work_limit = limit;
            // The hurry after the opening is over.
            (0..2 * super::OPENS_IN).for_each(|_| rig.draw());
            let (mut most, mut behind) = (0, [0.0_f32; 2]);
            let (mut firsts, mut turns) = ([0; 2], [vec![], vec![]]);
            for frame in 0..60 {
                for light in &mut rig.world.lights {
                    light.position = (Vec3::from(light.position) + STEP).into();
                }
                rig.draw();
                most = most.max(rig.pairs());
                for light in 0..2 {
                    let there = rig.world.lights[light].position;
                    let (first, shown) = rig.lamp_on_show(light);
                    behind[light] = behind[light].max(shown.distance(there.into()) / STEP.length());
                    if std::mem::replace(&mut firsts[light], first) != first {
                        turns[light].push(frame);
                    }
                    if frame % 6 == 5 {
                        rig.world.lights[light].position = shown.into();
                        let margin = |at: Vec3| at.distance(shown) * 2.0 / 256.0 * 4.0;
                        let what = format!("light {light} in frame {frame}");
                        check_receivers(&rig, Some(light as u32), margin, 1_000, &what);
                        rig.world.lights[light].position = there;
                    }
                }
            }
            println!("{name}: {all} pairs for all, limit {limit}, at most {most}, at most {behind:.1?} frames behind");
            println!("{name}: new shadows in frames {turns:?}");
            assert!(most < 2 * limit, "{name}: {most} pairs in a frame");
            // With room for all of it a lamp is behind by the frame it is drawn in and the one in which the renderer hears of
            // it. Drawn side by side with an eighth of the room, both were up to 32 frames behind. Now the one that looks larger
            // is at least a quarter better than that, and the other one no worse.
            let sizes = [0, 1].map(|light| rig.shadow.locals.size(light));
            let near = usize::from(sizes[1] > sizes[0]);
            let bounds = if part == 1 { [2.1; 2] } else { [24.1, 32.1] };
            assert!(behind[near] <= bounds[0], "{name}: the near lamp is {} frames behind", behind[near]);
            assert!(behind[1 - near] <= bounds[1], "{name}: the far lamp is {} frames behind", behind[1 - near]);
            let mut frames = 0;
            while rig.shadow.locals.is_late() || rig.drawn() > 0 {
                rig.draw();
                frames += 1;
                assert!(frames < 100, "{name}: the lamps don't come to rest");
            }
            println!("{name}: at rest {frames} frames after the last step");
            let kept = pages_by_lamp(&rig);
            rig.start_again();
            rig.draw();
            let right = pages_by_lamp(&rig);
            assert_eq!(kept.len(), right.len(), "{name}: pages of the lamps at rest");
            assert!(same_but_for_rounding(&kept, &right), "{name}, after the lamps have moved");
        }
    });
}

/// Draws a sun that jumps to and fro in every frame, and then until every page is there. Says how many pages were hidden
/// at most, and how many frames the last ones took. `hidden` fails when nothing answers for one.
fn jump_and_wait(rig: &mut Rig, mut look: impl FnMut(&Rig, usize)) -> (usize, usize) {
    let mut most = 0;
    for frame in 0..40 {
        let turn = Quat::from_rotation_z(if frame % 2 == 1 { 0.0 } else { 0.1 });
        rig.world.environment.sun_direction = (turn * SUN.normalize()).to_array();
        rig.draw();
        most = most.max(rig.hidden());
        look(rig, frame);
    }
    let mut frames = 0;
    while rig.hidden() > 0 {
        rig.draw();
        frames += 1;
        assert!(frames < 100, "{}: {} pages are still hidden", rig.name, rig.hidden());
    }
    (most, frames)
}

/// When the sun jumps, all its pages are wrong at once. With a limit some are hidden until it is their turn, and a
/// coarser one answers for each of them.
#[test]
#[ignore = "needs a GPU"]
fn a_jumping_sun_leaves_no_holes() {
    each("a_jumping_sun_leaves_no_holes", |name, gpu| {
        for by_work in [false, true] {
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), yard([1280, 720], POOL));
            rig.draw();
            let view = &mut rig.world.views[0];
            view.cut = false;
            view.settings.shadow_page_limit = 0;
            view.settings.shadow_work_limit = 0;
            let limit = if by_work { rig.pairs() / 3 } else { rig.drawn() / 3 };
            let settings = &mut rig.world.views[0].settings;
            *(if by_work { &mut settings.shadow_work_limit } else { &mut settings.shadow_page_limit }) = limit;
            let (most, frames) = jump_and_wait(&mut rig, |rig, frame| {
                if frame % 10 >= 8 {
                    let level_at = rig.levels_that_answer();
                    let coarsest = std::cell::Cell::new(0);
                    let margin = |at: Vec3| {
                        let first = (sun_texel(&rig.world, at) * 128.0 / 0.25).log2().round() as usize;
                        let level = level_at(at, first);
                        coarsest.set(level.max(coarsest.get()));
                        let texel = 0.25 / 128.0 * (level as f32).exp2();
                        // Coarse levels may show the last sun, up to four texels off for something 10 m high. Here all is
                        // lower than 7 m, and the finer levels of this jump are hidden before they are that far off.
                        texel * if level < 7 { 4.0 } else { 4.0 + 4.0 * 0.7 }
                    };
                    // Where only coarse levels answer, few places are so deep in a shadow that it is sure to be there.
                    let wrong = wrong_receivers(rig, None, margin, 2_000, 30, &format!("jump {frame}"));
                    assert_eq!(wrong, [0, 0], "{name}, jump {frame}");
                    println!("{name}: level {} was the coarsest that answered", coarsest.get());
                }
            });
            println!("{name}: limit {limit}, at most {most} pages hidden, all there {frames} frames after the last jump");
            assert!(most > 0, "{name}: the limit made nothing wait");
            assert!(frames <= 10, "{name}: {frames} frames");
            // The coarse levels follow one after the other.
            (0..60).for_each(|_| rig.draw());
            assert_eq!((rig.drawn(), rig.hidden()), (0, 0), "{name}");
            let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
            check_receivers(&rig, None, texel, 2_000, "sun after its jumps");
        }
    });
}

#[test]
#[ignore = "writes a picture into HORIZON_PICTURES"]
fn picture_of_the_yard() {
    each("picture_of_the_yard", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        world.environment.sun_cos_radius = 0.004_65f32.cos();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.draw();
        save(&rig, "yard");
    });
}

/// The pages of the last camera that a box touches in the sun's levels and the lights' views, worked out from the
/// corners of the box, or with `loose` from those of the upright box around it, which is what the GPU knows. `margin` is in texels. Of a view the box reaches behind, it is every page if `loose`, else none.
fn pages_of_box(rig: &Rig, instance: &GpuInstance, margin: f32, loose: bool) -> Vec<u32> {
    let out = Rig::world_of(&instance.world);
    let corners = [0, 1, 2, 3, 4, 5, 6, 7]
        .map(|i| out.transform_point3(Vec3::new((i & 1) as f32 - 0.5, (i >> 1 & 1) as f32 - 0.5, (i >> 2) as f32 - 0.5)));
    let [lo, hi] = [corners.into_iter().reduce(Vec3::min).unwrap(), corners.into_iter().reduce(Vec3::max).unwrap()];
    let around = [0, 1, 2, 3, 4, 5, 6, 7]
        .map(|i| Vec3::from_array([0, 1, 2].map(|axis| if i >> axis & 1 == 0 { lo[axis] } else { hi[axis] })));
    let corners = if loose { around } else { corners };
    let mut pages = vec![];
    for view in rig.shadow.scratch.page_views.iter().filter(|v| v.side != 0) {
        let m = glam::Mat4::from_cols_array_2d(&view.view_proj);
        let clip = corners.map(|c| m * (c - Vec3::from(view.origin)).extend(1.0));
        if view.kind == 1 && clip.iter().any(|c| c.w <= view.near) {
            if loose && clip.iter().any(|c| c.w > view.near) {
                pages.extend(view.base..view.base + 85);
            }
            continue;
        }
        // The light ends before the box.
        if view.kind == 1 && !loose && clip.iter().all(|c| c.w > view.range * 0.99) {
            continue;
        }
        // A lamp's view has four levels, and the first page of each.
        for (level, first) in [0, 64, 80, 84].into_iter().enumerate().take(if view.kind == 1 { 4 } else { 1 }) {
            let side = view.side >> level;
            let texels = (side * PAGE_TEXELS) as f32;
            let at = clip.map(|c| (c.xy() / c.w * glam::Vec2::new(0.5, -0.5) + 0.5) * texels);
            let lo = at.into_iter().reduce(|a, b| a.min(b)).unwrap() - margin;
            let hi = at.into_iter().reduce(|a, b| a.max(b)).unwrap() + margin;
            if hi.min_element() < 0.0 || lo.max_element() >= texels {
                continue;
            }
            let page = |v: f32| (v.clamp(0.0, texels - 1.0) / PAGE_TEXELS as f32) as u32;
            for row in page(lo.y)..=page(hi.y) {
                for column in page(lo.x)..=page(hi.x) {
                    pages.push(if view.kind == 0 {
                        view.base + ((row + view.wrap[1]) & 31) * 32 + ((column + view.wrap[0]) & 31)
                    } else {
                        view.base + first + row * side + column
                    });
                }
            }
        }
    }
    pages.sort_unstable();
    pages
}

/// Only what a box touches before or after is drawn again, all of it is, and then every page is what it would be
/// if the box had always been there.
#[test]
#[ignore = "needs a GPU"]
fn moved_box_dirties_only_its_pages() {
    use crate::trial::CASTER_SHADOW_REST;
    each("moved_box_dirties_only_its_pages", |name, gpu| {
        // A mover may leave its shadow a part of a texel off, and here all pages have to be the same.
        CASTER_SHADOW_REST.set(0.0);
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.draw();
        let steps: [(u32, Vec3); 5] = [
            (62, Vec3::new(0.5, 0.0, 0.0)),
            (62, Vec3::new(0.01, 0.0, 0.0)),
            (5, Vec3::new(0.0, 0.3, 0.4)),
            (13, Vec3::new(-1.0, 0.0, 0.7)),
            (13, Vec3::new(1.0, 0.0, -0.7)),
        ];
        for (number, way) in steps {
            let wanted: Vec<_> = rig.pages().iter().map(|p| p.number).collect();
            let before = rig.world.instances[number as usize];
            let moved = &mut rig.world.instances[number as usize];
            assert_eq!(moved.mesh, BOX);
            (0..3).for_each(|row| moved.world[row][3] += way[row]);
            let after = *moved;
            // Others are named too, and haven't moved.
            rig.world.moved = vec![2..4, number..number + 1];
            rig.draw();
            let drawn = rig.drawn_pages();
            let may: Vec<_> = [before, after].iter().flat_map(|i| pages_of_box(&rig, i, 2.0, true)).collect();
            assert!(drawn.iter().all(|p| may.contains(p) || !wanted.contains(p)), "{name}: a page it doesn't touch");
            let now: Vec<_> = rig.pages().iter().map(|p| p.number).collect();
            let must: Vec<_> = [before, after].iter().flat_map(|i| pages_of_box(&rig, i, 0.0, false)).collect();
            assert!(must.iter().all(|p| drawn.contains(p) || !now.contains(p)), "{name}: a page it touches was not drawn again");
            println!("{name}: box {number} by {way}: {} of {} pages drawn", drawn.len(), now.len());
            assert!(!drawn.is_empty() && drawn.len() < now.len() / 3, "{name}: {} of {}", drawn.len(), now.len());
        }
        same_as_drawn_from_nothing(&mut rig, "after the moves");
        // An instance that is named and hasn't moved draws nothing.
        rig.world.moved.push(0..rig.world.instances.len() as u32);
        rig.draw();
        assert_eq!(rig.drawn(), 0, "{name}");

        // One leaves, one is hidden, one comes, and one throws no shadow any more.
        rig.world.instances.pop();
        rig.draw();
        assert!(rig.drawn() > 0, "{name}");
        same_as_drawn_from_nothing(&mut rig, "one instance gone");
        rig.world.instances[62].flags &= !INSTANCE_VISIBLE;
        rig.world.instances[12].flags |= INSTANCE_NO_SHADOW;
        rig.world.instances.push(instance(BALL, Vec3::new(0.0, 2.0, 4.0), Quat::IDENTITY, Vec3::splat(0.4)));
        rig.world.moved = vec![12..13, 62..64];
        rig.draw();
        same_as_drawn_from_nothing(&mut rig, "hidden, without a shadow, and new");
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
    });
}

/// Moves some instances and names them.
fn shift(rig: &mut Rig, numbers: &[u32], way: Vec3) {
    for number in numbers {
        let world = &mut rig.world.instances[*number as usize].world;
        (0..3).for_each(|row| world[row][3] += way[row]);
        rig.world.moved.push(*number..number + 1);
    }
}

/// A frame after which the passes don't stop, because a lamp without shadows flickers.
fn draw_awake(rig: &mut Rig) {
    rig.world.lights.last_mut().unwrap().range += 0.01;
    rig.draw();
}

/// The same world in a renderer that has just started.
fn same_as_beside(rig: &Rig, other: &mut Rig, what: &str) {
    other.world.instances.clone_from(&rig.world.instances);
    other.start_again();
    other.draw();
    assert!(same_but_for_rounding(&rig.pages(), &other.pages()), "{}, {what}", rig.name);
}

/// While things move, a page is what is still in it and the movers over that, and it is the page that would be drawn
/// whole. Then they stop, belong to what is still after a while, and move again.
#[test]
#[ignore = "needs a GPU"]
fn movers_are_drawn_over_what_is_still() {
    use crate::trial::CASTER_SHADOW_REST;
    each("movers_are_drawn_over_what_is_still", |name, gpu| {
        // A mover that stops may leave its shadow a part of a texel off, and here all pages have to be the same.
        CASTER_SHADOW_REST.set(0.0);
        let start = || {
            let mut world = RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) };
            world.lights.push(GpuLight { shadow: 0, ..lamps()[0] });
            Rig::new(name, gpu.clone(), &meshes(), world)
        };
        let (mut rig, mut other) = (start(), start());
        (0..2).for_each(|_| rig.draw());
        // A ball, a box, and a pole.
        let movers = [3, 13, 61];
        let mut first = 0;
        for step in 0..12 {
            shift(&mut rig, &movers, Vec3::new(0.03, 0.01, -0.02));
            rig.draw();
            let (ways, pairs) = (rig.ways(), rig.pairs());
            println!("{name}: step {step}, pages drawn whole, over, built and filled {ways:?}, {pairs} pairs");
            assert_eq!(ways[0], 0, "{name}: there is room for all");
            if step == 0 {
                first = pairs;
                assert_eq!(ways[1], 0, "{name}: nothing is kept yet");
            } else {
                assert!(ways[1] > ways[2] + ways[3] && pairs * 2 < first, "{name}: {ways:?}, {pairs} of {first} pairs");
            }
            if [0, 1, 11].contains(&step) {
                same_as_beside(&rig, &mut other, &format!("step {step}"));
            }
        }
        for frame in 0..60 {
            draw_awake(&mut rig);
            assert_eq!(rig.drawn(), 0, "{name}: frame {frame} of rest");
        }
        same_as_beside(&rig, &mut other, "at rest");
        // The others are in what is still now.
        for step in 0..3 {
            shift(&mut rig, &movers[..1], Vec3::new(0.0, 0.05, 0.05));
            rig.draw();
            let ways = rig.ways();
            println!("{name}: step {step} after the rest, {ways:?}");
            assert!(ways[1] == 0 || step > 0, "{name}: {ways:?}");
            same_as_beside(&rig, &mut other, &format!("step {step} after the rest"));
        }
        // One leaves in the middle of its way, one changes what is still under the others.
        shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.0));
        rig.draw();
        rig.world.instances[13].flags &= !INSTANCE_VISIBLE;
        shift(&mut rig, &[3, 13, 61], Vec3::new(0.02, 0.0, 0.0));
        rig.draw();
        same_as_beside(&rig, &mut other, "one hidden while it moved");
        rig.world.instances[13].flags |= INSTANCE_VISIBLE;
        shift(&mut rig, &[3, 13], Vec3::new(0.02, 0.0, 0.0));
        rig.draw();
        shift(&mut rig, &[3], Vec3::new(0.02, 0.0, 0.0));
        rig.draw();
        same_as_beside(&rig, &mut other, "and there again");
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
    });
}

/// A string of lights across a street has air in most of the box around it. While it swings only the pages near the string itself are
/// drawn, and all pages hold what they should.
#[test]
#[ignore = "needs a GPU"]
fn a_cable_that_swings_leaves_the_pages_below_the_air_alone() {
    use crate::trial::{CASTER_PARTS, CASTER_SHADOW_REST};
    each("a_cable_that_swings_leaves_the_pages_below_the_air_alone", |name, gpu| {
        // A far level of the sun would keep a string that is off by less than a quarter of a texel, which nobody sees, and here all pages have
        // to be the same.
        CASTER_SHADOW_REST.set(0.0);
        let mut cable = horizon_nanite::mesh3d::primitives::sphere(1.0, 96);
        for p in &mut cable.positions {
            let along = p.y;
            *p = Vec3::new(5.0 * along + 0.05 * p.x, along * along, 4.0 * along + 0.05 * p.z);
        }
        horizon_nanite::mesh3d::weld::fill_normals(&mut cable);
        let mut meshes = meshes();
        let number = meshes.len() as u32;
        meshes.push(cook(&cable));
        assert!(crate::stream::parts::of(meshes[number as usize].header.flags, &meshes[number as usize].clusters).is_some());
        let play = |parts: f32| {
            CASTER_PARTS.set(parts);
            let start = || {
                let mut world = RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) };
                world.instances.push(instance(number, Vec3::new(0.0, 3.0, 0.0), Quat::IDENTITY, Vec3::ONE));
                Rig::new(name, gpu.clone(), &meshes, world)
            };
            let (mut rig, mut other) = (start(), start());
            let at = rig.world.instances.len() as u32 - 1;
            (0..3).for_each(|_| rig.draw());
            let mut drawn = 0;
            for step in 0..12u32 {
                shift(&mut rig, &[at], Vec3::new(0.03, 0.0, -0.03) * if step % 6 < 3 { 1.0 } else { -1.0 });
                rig.draw();
                drawn += rig.drawn();
                if [0, 1, 5, 11].contains(&step) {
                    same_as_beside(&rig, &mut other, &format!("parts {parts}, step {step}"));
                }
            }
            drawn
        };
        let found = [play(0.0), play(1.0)];
        CASTER_PARTS.set(CASTER_PARTS.usual);
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
        println!("{name}: pages drawn in 12 frames with one box and with parts, {found:?}");
        assert!(found[1] > 0 && found[1] * 2 < found[0], "{name}: {found:?}");
    });
}

/// With more pages in the way of movers than a frame draws, each waits for its turn. What is still in it is kept for so long, or every
/// turn would draw that again.
#[test]
#[ignore = "needs a GPU"]
fn pages_that_wait_for_their_turn_keep_what_is_still() {
    use crate::trial::UNDER_WAITS;
    each("pages_that_wait_for_their_turn_keep_what_is_still", |name, gpu| {
        let play = |waits: f32| {
            UNDER_WAITS.set(waits);
            let world = RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) };
            let usual = world.views[0].settings.shadow_work_limit;
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            rig.draw();
            rig.world.views[0].cut = false;
            (0..super::OPENS_IN + 200).for_each(|_| rig.draw());
            let movers: Vec<_> = (1..60).collect();
            let mut ways = [0; 4];
            for round in 0..6u32 {
                let way = Vec3::new(0.02, 0.0, 0.01) * if round % 2 == 0 { 1.0 } else { -1.0 };
                // All pages in their way get a place under them.
                rig.world.views[0].settings.shadow_work_limit = usual;
                for _ in 0..3 {
                    shift(&mut rig, &movers, way);
                    rig.draw();
                }
                // Now one page a frame, and nothing moves again before all had their turn. While things move, pages that were drawn get in line
                // again, and the order of the GPU's threads would decide how long the others wait. After 45 frames the movers would come to rest.
                rig.world.views[0].settings.shadow_work_limit = 1;
                shift(&mut rig, &movers, way);
                for frame in 0..40 {
                    rig.draw();
                    assert_eq!(rig.drawn(), 1, "{name}: round {round}, frame {frame}, too few pages wait or too many are drawn");
                    ways = std::array::from_fn(|i| ways[i] + rig.ways()[i]);
                }
            }
            ways
        };
        let found = [play(0.0), play(1.0)];
        UNDER_WAITS.set(UNDER_WAITS.usual);
        println!("{name}: pages drawn whole, over, built and filled, without and with waiting, {found:?}");
        let still = |ways: [u32; 4]| ways[0] + ways[2];
        assert!(still(found[1]) * 4 < still(found[0]), "{name}: {found:?}");
        assert!(found[1][1] > found[0][1], "{name}: {found:?}");
    });
}

/// However many pages wait and however few are drawn, each has its turn. Everything moves in every frame here, so a page that has been
/// drawn gets in line again at once.
#[test]
#[ignore = "needs a GPU"]
fn no_page_is_passed_over_while_others_have_turn_after_turn() {
    use crate::trial::LONG_WAITS;
    each("no_page_is_passed_over_while_others_have_turn_after_turn", |name, gpu| {
        let play = |long_first: f32| {
            LONG_WAITS.set(long_first);
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) });
            rig.draw();
            rig.world.views[0].cut = false;
            (0..super::OPENS_IN + 200).for_each(|_| rig.draw());
            rig.world.views[0].settings.shadow_work_limit = 40;
            let movers: Vec<_> = (1..60).collect();
            let (mut longest, mut line) = (0, 0);
            for step in 0..400u32 {
                shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01) * if step % 40 < 20 { 1.0 } else { -1.0 });
                rig.draw();
                let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
                // The spare table of the sun, which nobody reads yet, comes behind all others however long it waits.
                let is_read = |page: u32| page > LOCAL_PAGES || rig.by_level(page - 1) % CAMERA_PAGES / super::LEVEL_PAGES != super::SPARE as u32;
                let waiting = slots.iter().filter(|[page, used, _, state]| *page != 0 && *used == rig.shadow.clock && state >> 16 != 0 && is_read(*page));
                let frames: Vec<u32> = waiting.map(|slot| slot[3] >> 16).collect();
                line = line.max(frames.len() as u32);
                longest = longest.max(frames.into_iter().max().unwrap_or(0));
            }
            [line, longest]
        };
        let found = [play(0.0), play(1.0)];
        LONG_WAITS.set(LONG_WAITS.usual);
        println!("{name}: pages in line and the longest wait in frames, all equal at the front and long waits first, {found:?}");
        // Two to three pages are drawn a frame. In turn, the last of the line waits for about 70 frames.
        let [line, longest] = found[1];
        assert!(line > 30 && longest < 96, "{name}: {found:?}");
        assert!(longest < found[0][1], "{name}: {found:?}");
    });
}

/// What `Balanced` and `Performance` have fits a card with 4 GB, so it takes no more there. Half of an atlas is the most.
#[test]
fn only_a_large_atlas_has_more_room_under_movers() {
    use crate::Settings3D;
    let places = |settings: Settings3D| {
        let [columns, rows] = super::under_pages(settings.shadow_pool.map(|texels| texels / PAGE_TEXELS), super::MOST_UNDER);
        columns * rows
    };
    assert_eq!([Settings3D::low(), Settings3D::balanced(), Settings3D::high()].map(places), [128, 512, 1024]);
    assert_eq!(super::under_pages([64, 64], super::MOST_UNDER), [64, 32]);
    assert_eq!(super::under_pages([1, 1], super::MOST_UNDER), [1, 1]);
}

/// Movers in the way of more pages than there once were places under them. All of them keep what is still, and the shadows are the same.
#[test]
#[ignore = "needs a GPU"]
fn as_many_pages_keep_what_is_still_as_movers_are_in_the_way_of() {
    use crate::trial::{CASTER_SHADOW_REST, UNDER_PLACES};
    each("as_many_pages_keep_what_is_still_as_movers_are_in_the_way_of", |name, gpu| {
        // So that both have every last move in all pages.
        CASTER_SHADOW_REST.set(0.0);
        let start = || {
            let mut world = yard([1920, 1080], [8192, 4096]);
            world.lights = (0..4).map(|i| omni(Vec3::new(i as f32 * 4.0 - 6.0, 4.0, 3.0 - i as f32 * 2.0), 14.0, Vec3::new(3.0, 1.2, 0.4))).collect();
            let mut random = Random(23);
            world.instances.extend((0..400).map(|_| {
                let place = Vec3::new(random.between(-9.0, 9.0), random.between(0.3, 3.0), random.between(-12.0, 6.0));
                instance(BOX, place, random.rotation(), Vec3::splat(0.2))
            }));
            Rig::new(name, gpu.clone(), &meshes(), world)
        };
        let found = [512.0, UNDER_PLACES.usual].map(|places| {
            UNDER_PLACES.set(places);
            let mut rig = start();
            rig.draw();
            let first = rig.world.instances.len() as u32 - 400;
            let movers: Vec<_> = (first..first + 400).collect();
            for _ in 0..4 {
                shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01));
                rig.draw();
            }
            let ways = rig.ways();
            same_as_beside(&rig, &mut start(), "four hundred movers");
            ways
        });
        UNDER_PLACES.set(UNDER_PLACES.usual);
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
        println!("{name}: pages drawn whole, over, built and filled with 512 places and with as many as usual, {found:?}");
        assert!(found[1][1] > 512 && found[1][0] * 4 < found[0][0], "{name}: {found:?}");
    });
}

/// Things that tremble where they stand don't have their shadows drawn again, and one that creeps does as soon as all of its way
/// together would show.
#[test]
#[ignore = "needs a GPU"]
fn what_only_trembles_throws_the_shadow_it_had() {
    use crate::trial::CASTER_SHADOW_REST;
    each("what_only_trembles_throws_the_shadow_it_had", |name, gpu| {
        let play = |rest: f32, way: &dyn Fn(u32) -> f32| {
            CASTER_SHADOW_REST.set(rest);
            let world = RenderWorld3D { lights: lamps(), ..yard([1280, 720], POOL) };
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            (0..3).for_each(|_| rig.draw());
            let pages: Vec<_> = (0..40)
                .map(|step| {
                    shift(&mut rig, &[3, 13, 61], Vec3::X * way(step));
                    rig.draw();
                    rig.drawn()
                })
                .collect();
            // Where the shadow is now it differs from the right one by less than a texel.
            check_receivers(&rig, None, |at| 4.0 * sun_texel(&rig.world, at), 3_000, "sun after the moves");
            (pages.iter().filter(|drawn| **drawn > 0).count(), pages.iter().sum::<u32>())
        };
        // So long that a shadow which stayed where it was would be many texels off.
        CASTER_SHADOW_REST.set(0.25);
        let mut rig = Rig::new(name, gpu.clone(), &meshes(), yard([1280, 720], POOL));
        rig.world.views[0].cut = false;
        (0..super::OPENS_IN + 40).for_each(|_| rig.draw());
        for _ in 0..400 {
            shift(&mut rig, &[3, 13, 61], Vec3::X * 0.0002);
            rig.draw();
        }
        check_receivers(&rig, None, |at| 3.0 * sun_texel(&rig.world, at), 5_000, "sun after a long creep");
        // Hundredths of a millimetre to and fro, then a tenth of one on and on, and ten centimetres.
        let tremble = |step: u32| if step % 2 == 0 { 0.00002 } else { -0.00002 };
        let creep = |_: u32| 0.0001;
        let found = [play(0.0, &tremble), play(0.25, &tremble), play(0.0, &creep), play(0.25, &creep), play(0.25, &|_| 0.1)];
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
        println!("{name}: of 40 frames so many drew pages, and how many pages, {found:?}");
        assert!(found[0].0 >= 39 && found[1].0 == 0, "{name}: {found:?}");
        assert!(found[3].1 > 0 && found[3].1 * 3 < found[2].1, "{name}: {found:?}");
        assert_eq!(found[4].0, 40, "{name}: {found:?}");
    });
}

/// That a hundred things come to rest in one frame costs nothing in that frame, and the next one that moves takes the
/// others for still.
#[test]
#[ignore = "needs a GPU"]
fn a_hundred_movers_come_to_rest_at_once() {
    use crate::trial::CASTER_SHADOW_REST;
    each("a_hundred_movers_come_to_rest_at_once", |name, gpu| {
        // Far levels of the sun would keep a shadow that is off by less than a quarter of a texel, and here all pages have to be the same.
        CASTER_SHADOW_REST.set(0.0);
        let start = || {
            let mut world = yard([1280, 720], POOL);
            world.lights = vec![GpuLight { shadow: 0, ..lamps()[0] }];
            let mut random = Random(11);
            world.instances.extend((0..100).map(|_| {
                let place = Vec3::new(random.between(-9.0, 9.0), random.between(0.3, 3.0), random.between(-12.0, 6.0));
                instance(BOX, place, random.rotation(), Vec3::splat(0.3))
            }));
            Rig::new(name, gpu.clone(), &meshes(), world)
        };
        let (mut rig, mut other) = (start(), start());
        let first = rig.world.instances.len() as u32 - 100;
        rig.draw();
        let movers: Vec<_> = (first..first + 100).collect();
        for _ in 0..3 {
            shift(&mut rig, &movers, Vec3::new(0.02, 0.0, 0.01));
            rig.draw();
        }
        same_as_beside(&rig, &mut other, "a hundred movers");
        let mut settled = 0;
        for frame in 0..60 {
            draw_awake(&mut rig);
            assert_eq!(rig.drawn(), 0, "{name}: frame {frame} of rest");
            settled = settled.max(rig.state()[S_SETTLED]);
        }
        assert_eq!(settled, 100, "{name}: all in the same frame");
        for step in 0..2 {
            shift(&mut rig, &movers[..1], Vec3::new(0.02, 0.0, 0.01));
            rig.draw();
            println!("{name}: step {step} of one of them, {:?}, {} pairs", rig.ways(), rig.pairs());
            same_as_beside(&rig, &mut other, &format!("step {step} of one of them"));
        }
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
    });
}

/// With an atlas that is far too small, there is no room under the movers for all pages either.
#[test]
#[ignore = "needs a GPU"]
fn movers_in_a_full_pool() {
    each("movers_in_a_full_pool", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), yard([1280, 720], [1024, 512]));
        (0..3).for_each(|_| rig.draw());
        let movers: Vec<_> = (1..60).collect();
        let mut ways = [0; 4];
        for step in 0..70 {
            if step < 10 {
                shift(&mut rig, &movers, Vec3::new(0.01, 0.0, 0.01));
            }
            rig.draw();
            ways = std::array::from_fn(|i| ways[i] + rig.ways()[i]);
            if [0, 5, 9, 69].contains(&step) {
                check_receivers(&rig, None, |_| 0.125 * 4.0, 3_000, &format!("sun in a full atlas, step {step}"));
            }
        }
        println!("{name}: whole, over, built and filled {ways:?}");
        assert!(ways[0] > 0 && ways[1] > 0, "{name}: {ways:?}");
    });
}

/// Every wanted page holds what it gets when all is drawn at once.
fn same_as_drawn_from_nothing(rig: &mut Rig, what: &str) {
    let kept = rig.pages();
    rig.start_again();
    rig.draw();
    assert!(same_but_for_rounding(&kept, &rig.pages()), "{}, {what}", rig.name);
}

/// Whether the pages that both frames wanted hold the same.
fn same_where_both_have(kept: &[Page], right: &[Page]) -> bool {
    let shared = |own: &[Page], other: &[Page]| -> Vec<Page> {
        own.iter().filter(|page| other.iter().any(|o| o.number == page.number)).cloned().collect()
    };
    let (kept, right) = (shared(kept, right), shared(right, kept));
    right.len() > 20 && same_but_for_rounding(&kept, &right)
}

/// A figure runs past the camera and bends in every frame. The body is compared with its own shadow, so each page has to be
/// what it would be if all were drawn in that frame. A figure counts as many pairs of a cluster and a page as it has parts
/// there, and not all of its parts in every page, or that would be more than the limit on the work.
#[test]
#[ignore = "needs a GPU"]
fn a_figure_throws_the_shadows_of_its_own_frame() {
    each("a_figure_throws_the_shadows_of_its_own_frame", |name, gpu| {
        let mut body = with_raster::column();
        // Folds, or a few clusters would be enough for it.
        for p in &mut body.positions {
            let fold = 1.0 + 0.03 * (40.0 * p.z.atan2(p.x)).sin() * (40.0 * p.y).sin();
            (p.x, p.z) = (p.x * fold, p.z * fold);
        }
        let mut meshes = meshes();
        let figure = meshes.len() as u32;
        meshes.push(cook(&body));
        let bones = meshes[figure as usize].rig.clone().unwrap();
        for (what, by_lamp, follows) in
            [("in the sun", false, false), ("in the sun, the camera goes along", false, true), ("beside a lamp", true, false)]
        {
            // Behind the things of the yard comes the figure, and then its bones.
            let number = 1;
            let scene = || {
                let mut world = yard([1920, 1080], [8192, 4096]);
                world.instances.truncate(number as usize);
                world.views[0] = looking(Vec3::new(0.0, 2.4, 3.6), Vec3::new(0.0, 1.9, 0.0), [1920, 1080], [8192, 4096]);
                world.views[0].settings.shadow_work_limit = 4_000;
                if by_lamp {
                    world.environment.flags &= !SUN_SHADOWS;
                    world.lights = vec![omni(Vec3::new(-2.0, 3.5, 3.5), 14.0, Vec3::splat(3.0))];
                }
                world.instances.push(GpuInstance { pose: number + 1, ..instance(figure, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE) });
                world.instances.extend(with_raster::records(&bones, &with_raster::bent(&bones, Quat::IDENTITY, 1.0), 0));
                world
            };
            let mut rig = Rig::new(name, gpu.clone(), &meshes, scene());
            let mut fresh = Rig::new(name, gpu.clone(), &meshes, scene());
            for frame in 0..32u32 {
                let along = frame as f32 * 0.08 - 1.3;
                let turn = Quat::from_rotation_z((frame as f32 * 0.5).sin() * 0.4);
                let own = &mut rig.world.instances[number as usize..];
                own[0] = GpuInstance { pose: number + 1, ..instance(figure, Vec3::new(along, 2.1, 0.0), Quat::IDENTITY, Vec3::ONE) };
                own[1..].copy_from_slice(&with_raster::records(&bones, &with_raster::bent(&bones, turn, 1.0), frame + 1));
                rig.world.moved.push(number..number + 1);
                if follows {
                    let view = &mut rig.world.views[0];
                    view.previous = view.camera;
                    view.camera.position.x = along;
                }
                rig.draw();
                rig.world.views[0].cut = false;
                // By then the first frames, which have no limit, are over, and the figure is known to move.
                if frame < 12 {
                    continue;
                }
                let (pages, work) = (rig.pages(), rig.work());
                fresh.world.instances.clone_from(&rig.world.instances);
                fresh.world.views.clone_from(&rig.world.views);
                fresh.start_again();
                fresh.draw();
                println!("{name}, {what}, frame {frame}: {} pages, {} of them drawn, work {work}", pages.len(), rig.drawn());
                assert!(same_where_both_have(&pages, &fresh.pages()), "{name}, {what}, frame {frame}");
                assert!(work <= 4_000, "{name}, {what}, frame {frame}: {work}");
            }
        }
    });
}

/// Someone who stands and breathes keeps the shadow it has, also when the poses of others count in between. A pose that came from a number
/// nobody saw here may have gone any way, and is drawn.
#[test]
#[ignore = "needs a GPU"]
fn a_figure_that_only_breathes_keeps_its_shadow() {
    use crate::trial::CASTER_SHADOW_REST;
    each("a_figure_that_only_breathes_keeps_its_shadow", |name, gpu| {
        let mut meshes = meshes();
        let figure = meshes.len() as u32;
        meshes.push(cook(&with_raster::column()));
        let bones = meshes[figure as usize].rig.clone().unwrap();
        CASTER_SHADOW_REST.set(0.25);
        // `went` is what the head says, and `missed` how many of its numbers the head leaves out.
        let play = |went: f32, missed: u32| {
            let mut world = yard([1280, 720], POOL);
            world.instances.truncate(1);
            world.views[0] = looking(Vec3::new(0.0, 2.4, 3.6), Vec3::new(0.0, 1.9, 0.0), [1280, 720], POOL);
            world.instances.push(GpuInstance { pose: 2, ..instance(figure, Vec3::Y * 2.1, Quat::IDENTITY, Vec3::ONE) });
            world.instances.extend(with_raster::records(&bones, &with_raster::bent(&bones, Quat::IDENTITY, 1.0), 5));
            let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
            (0..3).for_each(|_| rig.draw());
            rig.world.views[0].cut = false;
            (0..super::OPENS_IN + 60).for_each(|_| rig.draw());
            let mut drew = 0;
            for frame in 1..=20u32 {
                let turn = Quat::from_rotation_z(frame as f32 * went * 0.1);
                let mut heads = with_raster::records(&bones, &with_raster::bent(&bones, turn, 1.0), 5 + frame * 5);
                heads[0].max_scale = went;
                heads[0].material_base = frame * 5 - missed;
                rig.world.instances[2..].copy_from_slice(&heads);
                rig.world.moved.push(1..2);
                rig.draw();
                drew += u32::from(rig.drawn() > 0);
            }
            drew
        };
        let found = [play(0.000002, 0), play(0.000002, 1), play(0.05, 0)];
        CASTER_SHADOW_REST.set(CASTER_SHADOW_REST.usual);
        println!("{name}: of 20 breaths so many drew pages, known, unknown and large, {found:?}");
        assert_eq!(found, [0, 20, 20], "{name}");
    });
}

/// Culled by boxes that follow its bones, a figure throws the same shadows as when all of its clusters count as large as the whole.
#[test]
#[ignore = "needs a GPU"]
fn boxes_that_follow_the_bones_leave_the_same_pages() {
    use crate::trial::POSE_ROOMS;
    each("boxes_that_follow_the_bones_leave_the_same_pages", |name, gpu| {
        let mut meshes = meshes();
        let figure = meshes.len() as u32;
        meshes.push(cook(&with_raster::column()));
        let bones = meshes[figure as usize].rig.clone().unwrap();
        for step in 0..4 {
            let turn = Quat::from_rotation_z(step as f32 * 0.3 - 0.45) * Quat::from_rotation_x(step as f32 * 0.2);
            let draw = |follow: f32| {
                POSE_ROOMS.set(follow);
                let mut world = yard([1920, 1080], [8192, 4096]);
                world.instances.truncate(1);
                world.views[0] = looking(Vec3::new(0.0, 2.4, 3.6), Vec3::new(0.0, 1.9, 0.0), [1920, 1080], [8192, 4096]);
                world.lights = vec![omni(Vec3::new(-2.0, 3.5, 3.5), 14.0, Vec3::splat(3.0))];
                world.instances.push(GpuInstance { pose: 2, ..instance(figure, Vec3::Y * 2.1, Quat::IDENTITY, Vec3::ONE) });
                world.instances.extend(with_raster::records(&bones, &with_raster::bent(&bones, turn, 1.2), 1));
                let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
                (0..12).for_each(|_| rig.draw());
                rig.start_again();
                rig.draw();
                rig.pages()
            };
            let (whole, own) = (draw(0.0), draw(1.0));
            assert!(whole.len() > 20 && same_but_for_rounding(&whole, &own), "{name}, pose {step}: {} pages and {}", whole.len(), own.len());
        }
        POSE_ROOMS.set(POSE_ROOMS.usual);
    });
}

/// An atlas far too small for the view. What is dark stays dark and what is lit stays lit, only with coarser edges,
/// and the pages don't push each other out again and again.
#[test]
#[ignore = "needs a GPU"]
fn full_pool_degrades_without_holes() {
    each("full_pool_degrades_without_holes", |name, gpu| {
        let mut world = yard([1280, 720], [1024, 512]);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        let state = rig.state();
        println!("{name}: {} pages drawn of {} that were wanted", state[3], state[5]);
        assert!(state[3] == 32 && state[5] > 150, "{name}: the atlas is not full");
        // The lamps go down in resolution until they are at the coarsest, and then nothing changes any more.
        (0..20).for_each(|_| rig.draw());
        for frame in 0..20 {
            rig.draw();
            assert_eq!(rig.drawn(), 0, "{name}: frame {frame}");
        }
        // Whatever level answers, it is there. Level 6 has texels of 12.5 cm.
        check_receivers(&rig, None, |_| 0.125 * 4.0, 5_000, "sun in a full atlas");
        for (light, count) in [(0, 1_000), (1, 500)] {
            let source = Vec3::from(rig.world.lights[light as usize].position);
            let texel = |at: Vec3| at.distance(source) * 2.0 / 128.0 * 5.0;
            check_receivers(&rig, Some(light), texel, count, &format!("light {light} in a full atlas"));
        }
        // With room again, everything is there.
        rig.world.views[0].settings.shadow_pool = POOL;
        rig.draw();
        assert!(rig.drawn() > 150, "{name}");
        let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
        check_receivers(&rig, None, texel, 2_000, "sun with room again");
    });
}

/// The pages of the sun that a frame wanted and that are there.
fn sun_pages(rig: &Rig) -> Vec<u32> {
    let mut pages: Vec<u32> = rig.pages().iter().map(|page| page.number).filter(|page| *page < super::CAMERA_PAGES).collect();
    pages.sort_unstable();
    pages
}

/// A closed sky has no direct beam. The lamps keep their own views and a
/// returning sun must see changes made while only the lamps cast shadows.
#[test]
#[ignore = "needs a GPU"]
fn complete_cloud_cover_spares_sun_pages_and_keeps_local_lights() {
    each("complete_cloud_cover_spares_sun_pages_and_keeps_local_lights", |name, gpu| {
        let mut world = yard([640, 360], POOL);
        world.lights = lamps();
        world.environment.sun_color = [1000.0; 3];
        world.shares.sun = [0.; 3];
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.world.views[0].cut = false;
        (0..12).for_each(|_| rig.draw());
        assert!(!rig.pages().is_empty(), "{name}: local light pages missing");
        assert!(sun_pages(&rig).is_empty(), "{name}: directional pages in overcast scene");
        for i in 0..2 {
            rig.world.shares.sun = [0., 0.1, 0.];
            rig.draw();
            assert!(!sun_pages(&rig).is_empty(), "{name}: sun missing on return {i}");
            assert_eq!(rig.hidden(), 0, "{name}: missing pages on return {i}");
            same_as_drawn_from_nothing(&mut rig, "on return from cloud cover");
            rig.world.shares.sun = [0.; 3];
            rig.draw();
            shift(&mut rig, &[5, 13, 21], Vec3::new(0.8, 0.0, 0.0));
            (0..40).for_each(|_| rig.draw());
        }
    });
}

/// Lamps have filled the atlas when the sun comes out. All of its pages have a place in that frame, because lamps can be
/// asked for coarser ones and the sun can't.
#[test]
#[ignore = "needs a GPU"]
fn lamps_make_room_for_the_sun() {
    each("lamps_make_room_for_the_sun", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        let sun = sun_pages(&rig);
        // As many as the sun wants, and a few for what lamps have to have.
        let rows = sun.len() as u32 / 8 + 3;
        rig.world.views[0].settings.shadow_pool = [1024, rows * PAGE_TEXELS];
        rig.world.environment.flags &= !SUN_SHADOWS;
        (0..4).for_each(|_| rig.draw());
        let lamps = rig.pages().len();
        rig.world.environment.flags |= SUN_SHADOWS;
        rig.draw();
        let now = sun_pages(&rig);
        println!("{name}: {} of {} pages of the sun, {lamps} of lamps before, {} places", now.len(), sun.len(), rows * 8);
        assert!(lamps as u32 * 10 > rows * 8 * 9, "{name}: the atlas is not full");
        assert_eq!(now, sun, "{name}");
    });
}

/// While only lamps throw shadows, things move that also stand in the sun. When it comes back from where it was, its shadows
/// are where the things are now, all of them in its first frame.
#[test]
#[ignore = "needs a GPU"]
fn a_sun_that_comes_back_forgets_its_old_shadows() {
    each("a_sun_that_comes_back_forgets_its_old_shadows", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.world.views[0].cut = false;
        rig.world.views[0].settings.shadow_page_limit = 16;
        (0..8).for_each(|_| rig.draw());
        // For a moment, and for longer than something that has moved is remembered.
        for (frames, way) in [(1, 0.8), (60, -1.6)] {
            rig.world.environment.flags &= !SUN_SHADOWS;
            rig.draw();
            shift(&mut rig, &[5, 13, 21, 33, 62], Vec3::new(way, 0.0, 0.0));
            (0..frames).for_each(|_| rig.draw());
            rig.world.environment.flags |= SUN_SHADOWS;
            rig.draw();
            assert_eq!(rig.hidden(), 0, "{name}: pages wait in the first frame, after {frames} without a sun");
            let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
            check_receivers(&rig, None, texel, 5_000, &format!("sun back after {frames} frames"));
            same_as_drawn_from_nothing(&mut rig, "with the sun back");
            (0..8).for_each(|_| rig.draw());
        }
    });
}

/// Nor does the sun shine into a closed room while its shadows are on their way, however few pages a frame may draw.
#[test]
#[ignore = "needs a GPU"]
fn a_sun_that_comes_out_stays_outside_of_a_closed_room() {
    each("a_sun_that_comes_out_stays_outside_of_a_closed_room", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), closed_room([1920, 1080], [8192, 8192]));
        rig.world.views[0].settings.shadow_page_limit = 16;
        let points = Rays::new(&rig.world).receivers(&rig.world, None, |_| 0.02, 6_000, &mut Random(9));
        assert!(points.iter().all(|(_, lit)| *lit != Some(true)), "{name}: the room is not closed");
        let points: Vec<_> = points.into_iter().filter(|(_, lit)| lit.is_some()).map(|(point, _)| point).collect();
        assert!(points.len() > 1_000, "{name}: only {} points", points.len());
        // One that was never there, and one that was.
        for time in 0..2 {
            rig.world.environment.flags &= !SUN_SHADOWS;
            for _ in 0..12 {
                rig.draw();
                rig.world.views[0].cut = false;
            }
            rig.world.environment.flags |= SUN_SHADOWS;
            for frame in 0..10 {
                rig.draw();
                let lit = rig.ask(&points).iter().filter(|answer| **answer != [0.0; 2]).count();
                assert_eq!(lit, 0, "{name}: of {} points in frame {frame} of the sun, time {time}", points.len());
            }
        }
    });
}

/// The jitter wants other pages in each frame. In an atlas with room for those of any one frame and not for those of all of
/// them, lamps get coarser until all fit. Pages that take turns would be drawn again for ever.
#[test]
#[ignore = "needs a GPU"]
fn an_atlas_that_is_almost_large_enough_comes_to_rest() {
    each("an_atlas_that_is_almost_large_enough_comes_to_rest", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.jitter = true;
        assert!(frames_to_rest(&mut rig, 60) < 60, "{name}: no rest with room for all");
        let wanted = rig.state()[S_USED];
        let sun = sun_pages(&rig).len();
        for tenths in [8, 9, 10, 11, 12, 13] {
            rig.world.views[0].settings.shadow_pool = [1024, (wanted * tenths / 80).max(1) * PAGE_TEXELS];
            let frames = frames_to_rest(&mut rig, 400);
            println!(
                "{name}: {wanted} pages wanted, {} of them for the sun, {tenths} tenths of the room, at rest after {frames}",
                sun
            );
            assert!(frames < 400, "{name}: no rest with {tenths} tenths of the room");
        }
    });
}

/// Points on the floor and on the boxes that the first camera sees.
fn points_to_watch(rig: &Rig, count: usize) -> Vec<Receiver> {
    let found = Rays::new(&rig.world).receivers(&rig.world, None, |_| 0.0, count, &mut Random(11));
    found.into_iter().map(|(receiver, _)| receiver).collect()
}
/// How often each point has changed between light and dark.
struct Watch {
    points: Vec<Receiver>,
    last: Vec<f32>,
    changes: Vec<u32>,
}
impl Watch {
    fn new(rig: &Rig, points: Vec<Receiver>) -> Self {
        let last = rig.ask(&points).iter().map(|a| a[0]).collect();
        Self { changes: vec![0; points.len()], points, last }
    }
    /// Which of them have changed since the last look.
    fn look(&mut self, rig: &Rig) -> Vec<usize> {
        let now = rig.ask(&self.points);
        let changed: Vec<_> = (0..now.len()).filter(|i| self.last[*i] != now[*i][0]).collect();
        for i in &changed {
            self.changes[*i] += 1;
            self.last[*i] = now[*i][0];
        }
        changed
    }
    fn with(&self, changes: impl Fn(u32) -> bool) -> usize {
        self.changes.iter().filter(|c| changes(**c)).count()
    }
}

/// The camera glides 0.6 m in 120 steps, turning a little. The points it looks at stay lit or dark, except where
/// another level takes over, which happens once.
#[test]
#[ignore = "needs a GPU"]
fn edges_stay_still_when_the_camera_moves_slowly() {
    each("edges_stay_still_when_the_camera_moves_slowly", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), yard([1280, 720], POOL));
        rig.world.lights = lamps();
        rig.draw();
        let points = points_to_watch(&rig, 40_000);
        let mut watch = Watch::new(&rig, points);
        let mut drawn = vec![];
        for step in 1..=120 {
            let part = step as f32 / 120.0;
            rig.world.views[0] = looking(
                Vec3::new(1.0 + part * 0.5, 7.0 - part * 0.1, 15.0 - part * 0.3),
                Vec3::new(part * 0.4, 0.5, -2.0),
                [1280, 720],
                POOL,
            );
            rig.draw();
            drawn.push(rig.drawn());
            watch.look(&rig);
        }
        let [once, more] = [watch.with(|c| c == 1), watch.with(|c| c > 1)];
        let total: u32 = drawn.iter().sum();
        println!(
            "{name}: of {} points {once} changed once and {more} more often. {total} pages drawn in 120 frames, at most {} in one",
            watch.points.len(),
            drawn.iter().max().unwrap(),
        );
        assert_eq!(more, 0, "{name}: edges crawl");
        assert!(once < watch.points.len() / 200, "{name}: {once}");
    });
}

/// The sun moves about 100 times as fast as the real one. A point changes between light and dark only while the
/// true edge of a shadow is within two and a half texels of it, of which the offset from its own surface takes one
/// and a half, and nearly all change once for each edge that passes.
#[test]
#[ignore = "needs a GPU"]
fn edges_slide_when_the_sun_moves_slowly() {
    each("edges_slide_when_the_sun_moves_slowly", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), yard([1280, 720], POOL));
        let sun = |step: u32| Quat::from_rotation_z(step as f32 * 1.2e-4) * SUN.normalize();
        rig.draw();
        let scene = Rays::new(&rig.world);
        let points = points_to_watch(&rig, 40_000);
        let mut watch = Watch::new(&rig, points);
        let (mut quiet, mut jumps, mut flips) = (0, 0, 0);
        for step in 1..=200 {
            rig.world.environment.sun_direction = sun(step).to_array();
            rig.draw();
            quiet += u32::from(rig.drawn() == 0);
            for number in watch.look(&rig) {
                let point = &watch.points[number];
                flips += 1;
                // The levels may also be a tenth of the sun's width ahead or behind.
                let reach = 2.5 * sun_texel(&rig.world, point.position) + 0.02;
                jumps += u32::from(scene.light_at(point, sun(step) * -1000.0, reach).is_some());
            }
        }
        // As often as each point changes in the true light.
        let more: Vec<_> = (0..watch.points.len()).filter(|i| watch.changes[*i] > 1).collect();
        let true_changes = |point: &Receiver| {
            let lit: Vec<_> = (0..=200).map(|step| scene.light_at(point, sun(step) * -1000.0, 0.0)).collect();
            lit.windows(2).filter(|w| w[0] != w[1]).count() as u32
        };
        let to_and_fro = more.iter().filter(|i| watch.changes[**i] > true_changes(&watch.points[**i]).max(1)).count();
        println!(
            "{name}: {} points, {flips} changes, {jumps} away from an edge. {} points changed more than once, {to_and_fro} \
             of them more often than with rays. {quiet} of 200 frames drew nothing",
            watch.points.len(),
            more.len(),
        );
        assert!(flips > 100, "{name}: nothing moved");
        assert_eq!(jumps, 0, "{name}");
        assert!(to_and_fro * 10 < flips, "{name}: {to_and_fro} points flicker");
        // It stops, and the levels settle.
        (0..60).for_each(|_| rig.draw());
        assert_eq!(rig.drawn(), 0, "{name}");
        let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
        check_receivers(&rig, None, texel, 2_000, "sun after its way");
    });
}

/// The sun goes on by 0.03 degrees a frame, which is a day in three and a half minutes, and the camera glides along. The shadows of
/// beams near the floor and high above it go on in every frame by as much as the sun has, and don't wait for their level to be drawn.
/// They are nearly as even as with all levels drawn anew in each frame, where only the texels make a difference.
#[test]
#[ignore = "needs a GPU"]
fn a_moving_sun_moves_shadows_in_every_frame() {
    const STEPS: u32 = 80;
    each("a_moving_sun_moves_shadows_in_every_frame", |name, gpu| {
        let sun = |step: u32| Quat::from_rotation_z(-(step as f32 * 0.03).to_radians()) * Vec3::new(0.6, -1.0, 0.0).normalize();
        let slope = |step: u32| -sun(step).x / sun(step).y;
        let eye = |step: u32| Vec3::new(step as f32 * 0.01 - 0.5, 4.0, 14.0);
        let beams = [(1.0, 6.0), (5.0, 1.0), (14.0, -4.0)].map(|(high, along)| Vec3::new(-high * slope(0), high, along));
        let places: Vec<_> = (0..400).map(|i| i as f32 * 0.005 - 0.9).collect();
        let points: Vec<_> = beams
            .iter()
            .flat_map(|beam| places.iter().map(|x| Receiver { position: Vec3::new(*x, 0.0, beam.z), normal: Vec3::Y, light: NONE }))
            .collect();
        // For each beam how far the middle of its shadow is from where it belongs at most, and by how much that changes in a frame.
        let run = |whole: f32| {
            crate::trial::WHOLE_SHADOWS.set(whole);
            let mut world = yard([1920, 1080], POOL);
            world.instances.truncate(1);
            world.instances.extend(beams.map(|at| instance(BOX, at, Quat::IDENTITY, Vec3::new(0.6, 0.2, 3.0))));
            world.environment.sun_cos_radius = 0.265f32.to_radians().cos();
            let show = |world: &mut crate::RenderWorld3D, step: u32| {
                world.environment.sun_direction = sun(step).to_array();
                world.views[0] = looking(eye(step), eye(step) - Vec3::new(0.0, 4.0, 13.0), [1920, 1080], POOL);
            };
            show(&mut world, 0);
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            (0..4).for_each(|_| rig.draw());
            let mut off = vec![];
            for step in 1..=STEPS {
                show(&mut rig.world, step);
                rig.draw();
                let lit = rig.ask(&points);
                off.push([0, 1, 2].map(|i| {
                    let row = lit[i * places.len()..][..places.len()].iter().zip(&places);
                    let (sum, at) = row.fold((0.0, 0.0), |(sum, at), (lit, x)| (sum + 1.0 - lit[1], at + (1.0 - lit[1]) * x));
                    at / f32::max(sum, 1e-6) - beams[i].x - beams[i].y * slope(step)
                }));
            }
            [0, 1, 2].map(|i| {
                let most = off.iter().map(|off| off[i].abs()).fold(0.0, f32::max);
                let jump = off.windows(2).map(|two| (two[1][i] - two[0][i]).abs()).fold(0.0, f32::max);
                [most * 100.0, jump * 100.0]
            })
        };
        let (exact, usual) = (run(1.0), run(0.0));
        let mut seen = yard([1920, 1080], POOL);
        seen.views[0] = looking(eye(0), eye(0) - Vec3::new(0.0, 4.0, 13.0), [1920, 1080], POOL);
        for (i, beam) in beams.iter().enumerate() {
            let step = 100.0 * beam.y * (slope(STEPS) - slope(0)).abs() / STEPS as f32;
            println!("{name}: {} m high, {step:.2} cm a frame. At most off and most in one frame, in cm: {:.2?}, exact ones {:.2?}", beam.y, usual[i], exact[i]);
        }
        for (i, beam) in beams.iter().enumerate() {
            let step = 100.0 * beam.y * (slope(STEPS) - slope(0)).abs() / STEPS as f32;
            let texel = 100.0 * sun_texel(&seen, Vec3::new(0.0, 0.0, beam.z));
            assert!(usual[i][1] < 1.25 * exact[i][1] + 0.5 * step, "{name}: a shadow from {} m stands still and jumps", beam.y);
            assert!(usual[i][0] < exact[i][0] + step + 0.5 * texel, "{name}: a shadow from {} m is not where it belongs", beam.y);
        }
    });
}

/// A day in 20 minutes. The work is spread over the frames, no level is ever missing, and shadows are where they belong
/// all the time.
#[test]
#[ignore = "needs a GPU"]
fn a_moving_sun_draws_a_little_in_each_frame() {
    each("a_moving_sun_draws_a_little_in_each_frame", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), yard([1280, 720], POOL));
        let sun = |step: u32| Quat::from_rotation_z(step as f32 * 0.005f32.to_radians()) * SUN.normalize();
        rig.draw();
        let all = rig.drawn();
        let (mut most, mut sum) = (0, 0);
        for step in 1..=240 {
            rig.world.environment.sun_direction = sun(step).to_array();
            rig.draw();
            (most, sum) = (most.max(rig.drawn()), sum + rig.drawn());
            if step % 30 == 7 {
                // The highest things are 6 m high, and a level may be 0.053 degrees off.
                let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0 + 0.02;
                check_receivers(&rig, None, texel, 2_000, &format!("sun on its way, step {step}"));
            }
        }
        println!("{name}: {all} pages for all, {:.1} a frame, at most {most}", sum as f32 / 240.0);
        assert!(most * 3 < all && sum > 0, "{name}: at most {most} of {all}");
    });
}

/// Two panes look at the same yard from different sides. Each has its own levels, both share the atlas and the
/// lights, and neither disturbs the other.
#[test]
#[ignore = "needs a GPU"]
fn two_cameras_share_the_atlas() {
    each("two_cameras_share_the_atlas", |name, gpu| {
        let mut world = yard([960, 540], POOL);
        world.lights = lamps();
        let other = looking(Vec3::new(-16.0, 5.0, -6.0), Vec3::new(0.0, 0.0, 0.0), [960, 540], POOL);
        world.views.push(other);
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        rig.draw();
        rig.draw();
        assert_eq!(rig.drawn(), 0, "{name}");
        for turn in 0..2 {
            let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
            check_receivers(&rig, None, texel, 2_000, &format!("sun of camera {}", 1 - turn));
            let source = Vec3::from(rig.world.lights[1].position);
            check_receivers(&rig, Some(1), |at| at.distance(source) * 2.0 / 256.0 * 4.0, 1_000, "light 1");
            // The other one is last now. Its levels are drawn once more, because panes are told apart by their place.
            rig.world.views.swap(0, 1);
            rig.draw();
            rig.draw();
            assert_eq!(rig.drawn(), 0, "{name}");
        }
        // One closes, and later a new one opens in its place.
        let closed = rig.world.views.pop().unwrap();
        (0..3).for_each(|_| rig.draw());
        rig.world.instances[62].world[0][3] += 1.0;
        rig.world.moved.push(62..63);
        rig.draw();
        rig.world.views.push(closed);
        rig.draw();
        let texel = |at: Vec3| sun_texel(&rig.world, at) * 5.0;
        check_receivers(&rig, None, texel, 2_000, "sun of a camera that came back");
    });
}

/// Pages drawn with coarse geometry are drawn again once the fine one is there.
#[test]
#[ignore = "needs a GPU"]
fn pages_wait_for_geometry() {
    each("pages_wait_for_geometry", |name, gpu| {
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&horizon_nanite::mesh3d::primitives::sphere(1.0, 300));
        let pages = meshes[BALL as usize].pages.len() as u32;
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        world.instances.push(instance(BALL, Vec3::new(-1.0, 3.0, 7.0), Quat::IDENTITY, Vec3::splat(2.0)));
        let mut rig = Rig::new(name, gpu, &meshes, world);
        let rough = |rig: &Rig| {
            let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
            slots.iter().filter(|s| s[0] != 0 && s[3] & SLOT_ROUGH != 0).count()
        };
        // Only the first page is there, which has the coarsest clusters.
        rig.stream(BALL as usize, pages, |page| page == 0);
        (0..3).for_each(|_| rig.draw());
        let (coarse, waiting) = (rig.pages(), rough(&rig));
        assert!(waiting > 0, "{name}: no page waits");
        rig.stream(BALL as usize, pages, |_| true);
        (0..18).for_each(|_| rig.draw());
        println!("{name}: {waiting} pages waited for {pages} pages of geometry, {} still do", rough(&rig));
        assert!(coarse != rig.pages(), "{name}: the ball looks the same with one page");
        assert_eq!((rig.drawn(), rough(&rig)), (0, 0), "{name}");
        same_as_drawn_from_nothing(&mut rig, "after streaming");
    });
}

/// Shadows ask for geometry by their texels. When the heap is full they have to do with less, or they fill it by themselves
/// and nothing is left for what the camera sees.
#[test]
#[ignore = "needs a GPU"]
fn shadows_ask_for_less_when_the_heap_is_full() {
    each("shadows_ask_for_less_when_the_heap_is_full", |name, gpu| {
        let mut meshes = meshes();
        // A smooth ball is as good as round to the texels with two pages. One with bumps needs its fine levels.
        let mut bumpy = primitives::sphere(1.0, 300);
        for at in &mut bumpy.positions {
            let bump = (at.x * 41.0).sin() * (at.y * 37.0).sin() * (at.z * 43.0).sin();
            *at *= 1.0 + 0.05 * bump;
        }
        meshes[BALL as usize] = cook(&bumpy);
        let ball = meshes[BALL as usize].clone();
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        world.instances.push(instance(BALL, Vec3::new(-1.0, 3.0, 7.0), Quat::IDENTITY, Vec3::splat(2.0)));
        // The camera asks for next to nothing itself.
        world.views[0].settings.threshold_px = 1000.0;
        let mut rig = Rig::new(name, gpu, &meshes, world);
        let mut asked_for = |coarser: f32| {
            rig.start_again();
            rig.scene.coarser_shadows = coarser;
            let mut there: Vec<bool> = (0..ball.pages.len()).map(|page| page == 0).collect();
            rig.stream(BALL as usize, there.len() as u32, |page| page == 0);
            for frame in 0.. {
                rig.draw();
                if rig.bring(BALL as usize, &ball, &mut there) == 0 && frame > 2 {
                    break;
                }
                assert!(frame < 100, "{name}: it still asks");
            }
            there.iter().filter(|there| **there).count()
        };
        let (fine, coarse) = (asked_for(1.0), asked_for(16.0));
        let all = ball.pages.len();
        println!("{name}: of {all} pages of geometry a fine shadow takes {fine} and a coarse one {coarse}");
        assert!(fine > 4 && coarse * 2 < fine, "{name}: {fine} and {coarse}");
    });
}

/// What was drawn from coarse shapes while there was no room for finer ones is drawn again once there is, though nothing moves.
#[test]
#[ignore = "needs a GPU"]
fn shadows_get_finer_when_the_heap_has_room_again() {
    each("shadows_get_finer_when_the_heap_has_room_again", |name, gpu| {
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&primitives::sphere(1.0, 300));
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        world.instances.truncate(1);
        world.instances.push(instance(BALL, Vec3::new(-1.0, 3.0, 7.0), Quat::IDENTITY, Vec3::splat(2.0)));
        let mut rig = Rig::new(name, gpu, &meshes, world);
        let rest = |rig: &mut Rig| {
            for frame in 0.. {
                rig.draw();
                if rig.drawn() == 0 && frame > 4 {
                    break;
                }
                assert!(frame < 100, "{name}: the shadows don't come to rest");
            }
        };
        rig.scene.coarser_shadows = 16.0;
        rest(&mut rig);
        rig.scene.coarser_shadows = 1.0;
        rig.draw();
        assert!(rig.drawn() > 0, "{name}: nothing is drawn again");
        rest(&mut rig);
        same_as_drawn_from_nothing(&mut rig, "after a time without room");
    });
}

/// A page that is wanted in some of the frames only, as the jitter has it, is drawn again as well once the fine geometry is
/// there, whichever frames these are.
#[test]
#[ignore = "needs a GPU"]
fn rough_pages_have_their_turn_when_wanted_now_and_then() {
    each("rough_pages_have_their_turn_when_wanted_now_and_then", |name, gpu| {
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&primitives::sphere(1.0, 300));
        let pages = meshes[BALL as usize].pages.len() as u32;
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        world.instances.push(instance(BALL, Vec3::new(-1.0, 3.0, 7.0), Quat::IDENTITY, Vec3::splat(2.0)));
        let here = world.views[0].camera.rotation;
        let mut rig = Rig::new(name, gpu, &meshes, world);
        let rough = |rig: &Rig| {
            let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
            slots.iter().filter(|s| s[0] != 0 && s[3] & SLOT_ROUGH != 0).count()
        };
        rig.stream(BALL as usize, pages, |page| page == 0);
        (0..3).for_each(|_| rig.draw());
        let waiting = rough(&rig);
        assert!(waiting > 0, "{name}: no page waits");
        rig.stream(BALL as usize, pages, |_| true);
        // One look at the yard in eight frames, and otherwise at the sky.
        for frame in 0..64 {
            let up = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
            rig.world.views[0].camera.rotation = if frame % 8 == 7 { here } else { up };
            rig.draw();
        }
        println!("{name}: {waiting} pages waited for {pages} pages of geometry, {} still do", rough(&rig));
        assert_eq!(rough(&rig), 0, "{name}");
        rig.draw();
        same_as_drawn_from_nothing(&mut rig, "after looking now and then");
    });
}

/// The passes rest for a long time, and meanwhile a camera asks for geometry that never comes. When a shadow needs the same
/// geometry after that, it asks for it in its first frame, and the passes rest again once it is there.
#[test]
#[ignore = "needs a GPU"]
fn geometry_is_asked_for_after_a_rest() {
    each("geometry_is_asked_for_after_a_rest", |name, gpu| {
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&primitives::sphere(1.0, 300));
        let pages = meshes[BALL as usize].pages.len() as u32;
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        // Above the picture, so that only its shadow is seen, close to the camera where the shadow wants fine geometry.
        world.instances.push(instance(BALL, Vec3::new(1.0, 0.0, 8.0) - SUN * 16.0, Quat::IDENTITY, Vec3::splat(4.0)));
        let mut rig = Rig::new(name, gpu, &meshes, world);
        assert!(frames_to_rest(&mut rig, 60) < 60, "{name}: no rest at the start");
        for _ in 0..200 {
            rig.draw();
            // The answers about the frames have to come in, or nothing rests.
            rig.state();
        }
        let behind = rig.frame - rig.shadow.clock;
        assert!(behind > 150, "{name}: the passes have rested for {behind} frames only");
        rig.stamp(BALL as usize, pages);
        let mut there: Vec<bool> = (0..pages).map(|page| page == 0).collect();
        rig.stream(BALL as usize, pages, |page| page == 0);
        // Its shadow is drawn again.
        shift(&mut rig, &[1], Vec3::new(0.01, 0.0, 0.0));
        rig.draw();
        let came = rig.bring(BALL as usize, &meshes[BALL as usize], &mut there);
        println!("{name}: {behind} frames behind, {came} of {pages} pages asked for in the first frame");
        assert!(came > 0, "{name}: nobody asked for the geometry");
        rests_once_all_is_there(&mut rig, &meshes[BALL as usize], &mut there);
        rig.world.moved.push(0..1);
        rig.draw();
        same_as_drawn_from_nothing(&mut rig, "after the geometry came");
    });
}

/// The line in the log names the pages that never came to rest.
#[test]
fn the_log_says_what_waits() {
    let mut state = vec![0; 1024];
    // One page drawn from rough geometry, by the word that holds a bit for each slot.
    (state[3], state[5], state[8], state[292]) = (2, 4, 1 << 2, 1);
    let slots = [[0; 4], [8, 70, 70 << 20, 1], [9, 70, 66 << 20, 0], [10, 69, 0, 1], [11, 70, 0, 0]];
    let line = super::what_waits(&state, &slots, "lamps late");
    for part in ["Frame 70: 3 pages", "4 new", "4 of 5 slots", "2 pages rendered, 1 pending, 1 from", "lamps late", ": 1 7 0x1 70, 2 8 0x0 66"] {
        assert!(line.contains(part), "{part} is missing in: {line}");
    }
}

/// Without an answer from the GPU nobody waits for ever, and what moves or loads begins the wait anew.
#[test]
fn nobody_waits_for_ever() {
    use super::still::{LONGEST, Still};
    let mut still = Still::default();
    still.stir(5);
    assert!(still.waits(5) && still.waits(4 + LONGEST) && !still.waits(5 + LONGEST));
    still.loads(300);
    assert!(still.waits(299 + LONGEST) && !still.waits(300 + LONGEST));
    assert!(still.gives_up(300 + LONGEST) && !still.gives_up(299 + LONGEST) && !still.gives_up(301 + LONGEST));
    still.stir(2_000);
    assert!(still.waits(2_000) && !still.waits(2_000 + LONGEST));
}

/// Draws until the passes rest, while all the geometry of the ball that is asked for comes after a frame. Pages that wait
/// are looked at again every 16 frames, so this takes some rounds.
fn rests_once_all_is_there(rig: &mut Rig, ball: &horizon_nanite::NaniteMesh, there: &mut [bool]) {
    let name = rig.name;
    let mut last = 0;
    for frame in 0..400 {
        let clock = rig.shadow.clock;
        rig.draw();
        if rig.bring(BALL as usize, ball, there) > 0 {
            last = frame;
        }
        rig.state();
        if rig.shadow.clock == clock {
            println!("{name}: the last geometry came in frame {last}, at rest in frame {frame}");
            return;
        }
        assert!(frame < last + 60, "{name}: everything asked for is there since frame {last}, and shadows still wait");
    }
    panic!("{name}: geometry was asked for again and again");
}

/// The error of a cluster can lie so close to its limit that the order of two multiplications decides on which side. The
/// finer geometry is either asked for or not waited for.
#[test]
#[ignore = "needs a GPU"]
fn nothing_waits_for_geometry_nobody_asks_for() {
    each("nothing_waits_for_geometry_nobody_asks_for", |name, gpu| {
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&primitives::sphere(1.0, 300));
        let ball = &meshes[BALL as usize];
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        world.views[0] = looking(Vec3::new(0.0, 16.0, 0.3), Vec3::ZERO, [1280, 720], POOL);
        let mut rig = Rig::new(name, gpu, &meshes, world);
        rig.draw();
        // From straight above, the whole floor is about as far away and wants one level of the sun or two.
        let finest = rig.pages().iter().map(|page| page.number / super::LEVEL_PAGES).min().expect("no pages");
        let lod_scale = rig.shadow.scratch.page_views[finest as usize].lod_scale;
        // Sizes with which the two orders disagree.
        let mut sizes: Vec<f32> = vec![];
        for error in ball.clusters.iter().filter(|c| c.child_page != NONE && c.child_page != 0).map(|c| c.self_error) {
            let middle = 1.0 / (error * lod_scale);
            if !(0.3..5.0).contains(&middle) || sizes.iter().any(|size| (size / middle - 1.0).abs() < 1e-3) {
                continue;
            }
            let near = (-8..=8).map(|step| f32::from_bits((middle.to_bits() as i32 + step) as u32));
            sizes.extend(near.filter(|size| (error * size * lod_scale > 1.0) != (error * (size * lod_scale) > 1.0)).take(1));
        }
        sizes.truncate(8);
        let errors = ball.clusters.iter().filter(|c| c.child_page != NONE && c.child_page != 0).map(|c| c.self_error);
        println!("{name}: errors up to {}", errors.fold(0.0, f32::max));
        println!("{name}: level {finest} with {lod_scale} texels a metre, balls of {sizes:?}");
        assert!(sizes.len() > 1, "{name}: no size is on the limit");
        // Behind the camera, on the way of the light, so that only their shadows are in the picture.
        for (number, size) in sizes.iter().enumerate() {
            let shadow = Vec3::new((number % 4) as f32 * 5.0 - 7.5, 0.0, (number / 4) as f32 * 6.0 - 3.0);
            rig.world.instances.push(instance(BALL, shadow - SUN * 80.0, Quat::IDENTITY, Vec3::splat(*size)));
        }
        let mut there: Vec<bool> = (0..ball.pages.len()).map(|page| page == 0).collect();
        rig.stream(BALL as usize, there.len() as u32, |page| page == 0);
        rests_once_all_is_there(&mut rig, ball, &mut there);
    });
}

/// The numbers and bits that the passes keep in `state` each have words of their own, with the largest atlas too. Whoever adds some says here
/// how many.
#[test]
fn the_words_of_the_state_do_not_overlap() {
    use super::{MOST_SLOTS, STATE_WORDS, VIEW_WORDS};
    let sizes: &[(u32, &[&str])] = &[
        (1, &["S_BUDGET", "S_OVERFLOW", "S_BOXES", "S_DRAWN", "S_BUSY", "S_REQUESTS", "S_USED", "S_COARSER", "S_UNREST", "S_GROUPS", "S_REBASE", "S_JOINED", "S_CALM", "S_HURRY", "S_SEEN", "S_LOST_VIEWS", "S_FIT", "S_ISOLATE", "S_SETTLED", "S_UNDER_FREE", "S_UNDER_TAKEN", "S_UNDER_SHORT", "S_SHORT", "S_SWAY_FREE", "S_SWAY_TAKEN", "S_SWAY_PAIRS", "S_SWAY_SHORT", "S_INSIDE", "S_SHORT_INSIDE", "S_PLANT_CUT", "S_PLANT_WANT", "S_PLANT_HELD"]),
        (4, &["S_PAIRS", "S_TRIANGLES", "S_UNDER_PAIRS", "S_UNDER_TRIANGLES"]),
        (VIEW_WORDS as u32, &["S_LATE", "S_SHOWN"]),
        (16, &["S_KIND_WORK", "S_KIND_PAGES"]),
        (24, &["S_ASK_COUNT", "S_ASK_NEXT"]),
        (32, &["S_SLOT_COUNT", "S_SLOT_NEXT", "S_RANK_COUNT", "S_RANK_NEXT", "S_RANK_WORK", "S_RANK_WORK_NEXT"]),
        (33, &["S_AIM_BITS"]),
        (MOST_SLOTS / 32, &["S_ROUGH", "S_MIXED", "S_SWAYS", "S_UPRIGHT", "S_PLANTED"]),
        (MOST_SLOTS, &["S_RETRY"]),
        (2 * MOST_SLOTS, &["S_WORK"]),
        (1024, &["S_PLANT_KEYS"]),
    ];
    let mut ranges = vec![];
    for told in include_str!("store.wgsl").split("const S_").skip(1) {
        let (name, rest) = told.split_once(" = ").expect("a constant without a value");
        let at: u32 = rest.split_once("u;").and_then(|(at, _)| at.parse().ok()).expect("not a number");
        let name = format!("S_{name}");
        let (words, _) = sizes.iter().find(|(_, names)| names.contains(&name.as_str())).unwrap_or_else(|| panic!("how many words has {name}?"));
        ranges.push((at, at + words, name));
    }
    ranges.sort();
    for pair in ranges.windows(2) {
        assert!(pair[0].1 <= pair[1].0, "{pair:?}");
    }
    assert_eq!(ranges.last().map(|last| u64::from(last.1)), Some(STATE_WORDS), "{:?}", ranges.last());
    assert!(include_str!("store.wgsl").contains(&format!("state: array<atomic<u32>, {STATE_WORDS}>;")));
}

/// The place of the plants of each slot that has one, of those whose pages were wanted in the last frame. Nobody else has it, and those who read a shadow find it there.
fn plant_places(rig: &Rig) -> Vec<(u32, u32)> {
    // As in store.wgsl.
    const SWAY_OF: u64 = 6144;
    const SWAY_TABLE: u64 = 117_761;
    let pool = rig.pool();
    let [first, plants] = [pool.slot_count(), pool.plants];
    let slots: Vec<[u32; 4]> = read(&rig.gpu, &pool.slots, 0, u64::from(first + plants));
    let own: Vec<[u32; 4]> = read(&rig.gpu, &pool.slots, SWAY_OF, first.into());
    let table: Vec<u32> = read(&rig.gpu, &rig.scene.shadow_table, SWAY_TABLE, first.into());
    let mut places = vec![];
    for (slot, [place, ..]) in (0..).zip(own) {
        let [page, used, ..] = slots[slot as usize];
        if page == 0 || used != rig.shadow.clock {
            continue;
        }
        let told = if place == 0 { 0 } else { place | (place - 1 - first) << 16 };
        assert_eq!(table[slot as usize], told, "{}: slot {slot}", rig.name);
        if place != 0 {
            assert!((first..first + plants).contains(&(place - 1)), "{}: {place} is no place for plants", rig.name);
            assert_eq!(slots[place as usize - 1][0], slot + 1, "{}: place {place} belongs to two", rig.name);
            places.push((slot, place));
        }
    }
    places
}

/// With too few places it is always the same pages that get one, the large and near ones, whatever the camera has seen before. When
/// whoever comes first gets them it depends on the way there.
#[test]
#[ignore = "needs a GPU"]
fn plants_get_their_places_in_a_fixed_order() {
    places_in_a_fixed_order("plants_get_their_places_in_a_fixed_order", [1280, 720]);
}

/// The same where the pixels of a level reach the edge of its window, so that the window has a say in which pages are wanted at all.
#[test]
#[ignore = "needs a GPU"]
fn plants_get_their_places_in_a_fixed_order_in_a_large_picture() {
    places_in_a_fixed_order("plants_get_their_places_in_a_fixed_order_in_a_large_picture", [2560, 1440]);
}

/// Three ways to one place have to end with the same pages of plants. The atlas is tight here, and then all lamps are asked for coarser pages
/// until what is wanted lies between two marks. Where between them that ends depends on the frames before, and coarser lamps want other pages,
/// among which any order would choose others. So the first way finds its own resolution for the lamps, and the other two begin each frame with it.
///
/// This doesn't promise that two ways to one place always look the same. While the atlas is tight, their lamps may end with slightly different
/// resolutions. That is left as it is, because putting it right after the camera has stopped would be a step that can be seen.
fn places_in_a_fixed_order(test: &str, size: [u32; 2]) {
    use crate::trial::PLANT_ORDER;
    each(test, |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let wood = || {
            let mut world = yard(size, [2048, 2048]);
            world.lights = lamps();
            let mut random = Random(5);
            for at in 0..60 {
                let foot = Vec3::new(random.between(-16.0, 16.0), 0.0, random.between(-18.0, 9.0));
                let mut tree = instance(meshes.len() as u32 - 1, foot, Quat::from_rotation_y(random.between(0.0, 6.0)), Vec3::ONE);
                tree.flags |= crate::wind::tests::swaying(at, 0);
                world.instances.push(tree);
            }
            world
        };
        let there = wood().views[0].camera;
        let found = [0.0, 1.0].map(|order| {
            PLANT_ORDER.set(order);
            let mut coarser = None;
            let ways = [vec![], vec![Vec3::new(6.0, 0.0, -9.0)], vec![Vec3::new(-7.0, 1.0, -4.0), Vec3::new(3.0, 0.0, 2.0)]].map(|before| {
                let mut rig = Rig::new(name, gpu.clone(), &meshes, wood());
                rig.lamps_coarser = coarser;
                for away in before {
                    rig.world.views[0].camera.position = there.position + away;
                    (0..40).for_each(|_| rig.draw());
                }
                rig.world.views[0].camera = there;
                let frames = frames_to_rest(&mut rig, 600);
                assert!(frames < 600, "{name}: no rest");
                let ended = f32::from_bits(rig.state()[S_COARSER as usize]);
                assert_eq!(ended, *coarser.get_or_insert(ended), "{name}: the lamps have another resolution");
                let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
                let mut pages: Vec<u32> = plant_places(&rig).iter().map(|(slot, _)| slots[*slot as usize][0]).collect();
                pages.sort_unstable();
                println!("{name}: order {order}, {} of {} places in use after {frames} frames, lamps {ended} levels coarser", pages.len(), rig.pool().plants);
                pages
            });
            PLANT_ORDER.set(PLANT_ORDER.usual);
            ways
        });
        let others = |ways: &[Vec<u32>; 3]| ways[1..].iter().map(|way| way.iter().filter(|page| !ways[0].contains(page)).count()).sum::<usize>();
        println!("{name}: {} pages are others when whoever comes first gets a place, {} in the fixed order", others(&found[0]), others(&found[1]));
        // The lists themselves, so that a way with fewer pages than the first is caught as well.
        assert_eq!(found[1][1], found[1][0], "{name}: the second way");
        assert_eq!(found[1][2], found[1][0], "{name}: the third way");
        assert!(others(&found[0]) > 0, "{name}: this scene says nothing about the order");
        assert!(found[1][0].len() > 20, "{name}: {} places", found[1][0].len());
    });
}

/// Pages that nobody draws any more have the shadows of plants where the wind of this very frame has them, for the sun and for lamps,
/// as if they had been drawn in it.
#[test]
#[ignore = "needs a GPU"]
fn pages_at_rest_have_the_wind_of_the_frame() {
    each("pages_at_rest_have_the_wind_of_the_frame", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let breeze = |time: f64| crate::wind::Wind { direction: glam::Vec2::new(0.8, -0.6), strength: 0.7, time, ..Default::default() };
        let wood = |time: f64| {
            let mut world = small_wood(meshes.len() as u32 - 1);
            world.views[0].settings.shadow_pool = POOL;
            world.wind = breeze(time);
            world
        };
        let world = wood(3.0);
        let points: Vec<Receiver> = [None, Some(0), Some(1)]
            .into_iter()
            .flat_map(|light| Rays::new(&world).receivers(&world, light, |_| 0.05, 5_000, &mut Random(9)))
            .map(|(point, _)| point)
            .collect();
        let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
        assert!(frames_to_rest(&mut rig, 200) < 200, "{name}: no rest");
        let before = rig.ask(&points);
        // Now and then the passes look again, so the first frame without them counts.
        let mut time = 3.0;
        let rested = (0..20).any(|_| {
            time += 0.7;
            rig.world.wind = breeze(time);
            let clock = rig.shadow.clock;
            rig.draw();
            rig.shadow.clock == clock
        });
        assert!(rested, "{name}: the pages never rest in the wind");
        let after = rig.ask(&points);
        let mut fresh = Rig::new(name, gpu, &meshes, wood(time));
        assert!(frames_to_rest(&mut fresh, 200) < 200, "{name}: no rest");
        let right = fresh.ask(&points);
        let others = |found: &[[f32; 2]]| found.iter().zip(&right).filter(|(a, b)| (a[0] > 0.5) != (b[0] > 0.5)).count();
        println!("{name}: of {} points {} have other light than in pages drawn in this wind, and {} had it before", points.len(), others(&after), others(&before));
        assert!(others(&before) > points.len() / 100, "{name}: this wind moves nothing");
        assert!(others(&after) * 20 < others(&before), "{name}: the shadows lag behind the wind");
    });
}

/// The large faces of a fir stay lit while a storm bends it under a low sun.
#[test]
#[ignore = "needs a GPU"]
fn a_fir_in_the_wind_has_no_patches_of_its_own() {
    each("a_fir_in_the_wind_has_no_patches_of_its_own", |name, gpu| {
        let fir = plant::fir();
        let mut meshes = meshes();
        meshes.push(fir.clone());
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        world.lights.clear();
        // 25 degrees above the ground, from behind the eye and from the side.
        let sun = Vec3::new(-0.6, -0.42, -0.68).normalize();
        world.environment.sun_direction = sun.to_array();
        let foot = Vec3::new(-1.0, 0.0, 5.0);
        let mut stands = instance(meshes.len() as u32 - 1, foot, Quat::IDENTITY, Vec3::ONE);
        stands.flags |= crate::wind::tests::swaying(9, 0);
        world.instances.push(stands);
        let mut rig = Rig::new(name, gpu, &meshes, world);
        (0..40).for_each(|_| rig.draw());
        let mut random = Random(43);
        let upright = plant::triangles(&fir, &stands, None);
        // The same places on its faces at every moment, more of them on larger ones.
        let area = |[a, b, c]: &[Vec3; 3]| (*b - *a).cross(*c - *a).length();
        let largest = upright.iter().map(area).fold(0.0, f32::max);
        let mut places = vec![];
        while places.len() < 4_000 {
            let at = (random.unit() * upright.len() as f32) as usize;
            let (u, v) = (random.unit(), random.unit());
            if u + v < 0.98 && random.unit() * largest < area(&upright[at]) {
                places.push((at, u.max(0.01), v.max(0.01)));
            }
        }
        // Places that nothing keeps the sun from, and how many of them are dark.
        let [mut lit, mut dark] = [0; 2];
        for moment in 0..30 {
            rig.world.wind = crate::wind::Wind { direction: glam::Vec2::new(0.8, -0.6), strength: 1.0, time: 5.0 + 0.37 * f64::from(moment), ..Default::default() };
            rig.draw();
            assert_eq!(rig.drawn(), 0, "{name}: pages were drawn because of the wind");
            let bent = plant::triangles(&fir, &stands, Some(&rig.world.wind.table()));
            let mut asked = vec![];
            for (at, u, v) in &places {
                let [a, b, c] = bent[*at];
                let normal = (b - a).cross(c - a).normalize_or(Vec3::Y);
                let normal = if normal.dot(a - foot.with_y(a.y)) < 0.0 { -normal } else { normal };
                let point = Receiver { position: a + (b - a) * *u + (c - a) * *v, normal, light: NONE };
                let open = !plant::blocked(&bent, point.position + normal * 0.03, -sun * 100.0);
                if open && to_light(&rig.world, &point, 0.2).is_some() && in_view(&rig.world, point.position) {
                    asked.push(point);
                }
            }
            lit += asked.len();
            dark += rig.ask(&asked).iter().filter(|answer| answer[0] < 0.5).count();
        }
        println!("{name}: {dark} of {lit} places on lit faces are dark");
        assert!(lit > 10_000, "{name}: only {lit}");
        assert!(dark * 100 < lit, "{name}: {dark} of {lit}");
    });
}

/// A small wood gets places for its plants, gives them back when it is cut down, and does without some of them in an atlas that
/// is too small. There its shadows are the same as long as there is no wind.
#[test]
#[ignore = "needs a GPU"]
fn plants_share_the_places_there_are() {
    each("plants_share_the_places_there_are", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let others = world.instances.len();
        let rays = Rays::new(&world);
        let mut random = Random(5);
        for at in 0..60 {
            let foot = Vec3::new(random.between(-16.0, 16.0), 0.0, random.between(-18.0, 9.0));
            let mut tree = instance(meshes.len() as u32 - 1, foot, Quat::from_rotation_y(random.between(0.0, 6.0)), Vec3::ONE);
            tree.flags |= crate::wind::tests::swaying(at, 0);
            world.instances.push(tree);
        }
        // No wind, so a plant throws the same shadow from both places.
        world.wind.strength = 0.0;
        let mut rig = Rig::new(name, gpu, &meshes, world);
        assert!(frames_to_rest(&mut rig, 60) < 60, "{name}: no rest");
        let places = plant_places(&rig);
        let state = rig.state();
        println!("{name}: {} of {} pages have plants", places.len(), state[S_USED]);
        assert!(places.len() > 50, "{name}: {}", places.len());

        // Far too few places. Whoever gets none stands among what is still, and nobody waits for one for ever.
        let mut random = Random(6);
        let points = rays.receivers(&rig.world, None, |_| 0.05, 4_000, &mut random);
        let points: Vec<Receiver> = points.into_iter().map(|(point, _)| point).collect();
        let right = rig.ask(&points);
        rig.world.views[0].settings.shadow_pool = [2048, 2048];
        assert!(frames_to_rest(&mut rig, 400) < 400, "{name}: no rest with few places");
        let few = plant_places(&rig);
        let short = rig.state()[771];
        println!("{name}: {} places in a small atlas of {}, too few in frame {short}", few.len(), rig.pool().plants);
        assert!(short > 0 && few.len() as u32 <= rig.pool().plants, "{name}: there were enough");
        let other = rig.ask(&points).iter().zip(&right).filter(|(a, b)| (a[0] > 0.5) != (b[0] > 0.5)).count();
        println!("{name}: {other} of {} points have other light in it", points.len());
        assert!(other * 10 < points.len(), "{name}: shadows of plants are missing");

        // The wood is cut down.
        rig.world.views[0].settings.shadow_pool = POOL;
        assert!(frames_to_rest(&mut rig, 60) < 60, "{name}: no rest with room again");
        assert!(plant_places(&rig).len() * 10 > places.len() * 9, "{name}");
        rig.world.instances.truncate(others);
        (0..12).for_each(|_| rig.draw());
        let left = plant_places(&rig);
        println!("{name}: {} places are left without the wood", left.len());
        assert!(left.is_empty(), "{name}: {left:?}");
    });
}

/// Sixty trees in the yard with its lamps, and an atlas with far too few places for them. There is no wind, so a plant throws the same
/// shadow with a place and without one.
fn small_wood(tree: u32) -> RenderWorld3D {
    let mut world = RenderWorld3D { lights: lamps(), ..yard([1280, 720], [2048, 2048]) };
    let mut random = Random(5);
    for at in 0..60 {
        let foot = Vec3::new(random.between(-16.0, 16.0), 0.0, random.between(-18.0, 9.0));
        let mut tree = instance(tree, foot, Quat::from_rotation_y(random.between(0.0, 6.0)), Vec3::ONE);
        tree.flags |= crate::wind::tests::swaying(at, 0);
        world.instances.push(tree);
    }
    world.wind.strength = 0.0;
    world
}

/// Two cameras draw their pages in the same frame. What the first one has put into the fields of its plants is still there when the second one
/// is through, or its shadows would stand upright until something else has them drawn again.
#[test]
#[ignore = "needs a GPU"]
fn each_camera_keeps_the_wind_in_its_pages() {
    each("each_camera_keeps_the_wind_in_its_pages", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let pool = [4096, 4096];
        let filled = |others: usize| {
            let mut world = small_wood(meshes.len() as u32 - 1);
            world.views[0].settings.shadow_pool = pool;
            let other = looking(Vec3::new(-16.0, 5.0, -6.0), Vec3::ZERO, [1280, 720], pool);
            world.views.extend(std::iter::repeat_n(other, others));
            let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
            assert!(frames_to_rest(&mut rig, 200) < 200, "{name}: no rest");
            let [first, plants] = [rig.pool().slot_count(), rig.pool().plants].map(|count| count as usize);
            let words = (super::FIELD * super::CELL_WORDS) as usize;
            let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, (first + plants) as u64);
            let fields: Vec<u32> = read(&rig.gpu, &rig.pool().fields, 0, (plants * words) as u64);
            let mut found = std::collections::BTreeMap::new();
            for (place, field) in slots[first..].iter().zip(fields.chunks_exact(words)).filter(|(place, _)| place[0] != 0) {
                let page = slots[place[0] as usize - 1][0];
                found.insert(page, field.chunks_exact(super::CELL_WORDS as usize).any(|cell| cell[0] & 0xfffff != 0));
            }
            found
        };
        let [alone, beside] = [filled(0), filled(1)];
        let both: Vec<_> = alone.iter().filter(|(_, sways)| **sways).filter_map(|(page, _)| beside.get(page)).collect();
        let empty = both.iter().filter(|sways| !***sways).count();
        println!("{name}: {} pages with plants, {} of them also beside another camera, {empty} of these without their wind", alone.len(), both.len());
        assert!(both.len() > 20, "{name}: {}", both.len());
        assert_eq!(empty, 0, "{name}");
    });
}

/// The faces of a probe are recorded one after the other in the place of one camera. What one of them has put into the fields of its plants is
/// still there after the next one. And once nobody records them any more, the lamps don't wait for them to come to rest.
#[test]
#[ignore = "needs a GPU"]
fn the_faces_of_a_probe_keep_the_wind_of_each_other() {
    each("the_faces_of_a_probe_keep_the_wind_of_each_other", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let pool = [4096, 4096];
        let eye = Vec3::new(0.0, 5.0, -4.0);
        let sides = [Vec3::X, Vec3::NEG_X, Vec3::Z].map(|to| looking(eye, eye + to * 8.0 - Vec3::Y * 4.0, [512, 512], pool));
        let filled = |faces: &[View3D]| {
            let mut world = small_wood(meshes.len() as u32 - 1);
            world.views[0].settings.shadow_pool = pool;
            world.light_probes.push(crate::gi::tests::volume(Vec3::splat(-1.0), Vec3::ONE));
            let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
            rig.faces = faces.to_vec();
            assert!(frames_to_rest(&mut rig, 200) < 200, "{name}: no rest");
            let [first, plants] = [rig.pool().slot_count(), rig.pool().plants].map(|count| count as usize);
            let words = (super::FIELD * super::CELL_WORDS) as usize;
            let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, (first + plants) as u64);
            let fields: Vec<u32> = read(&rig.gpu, &rig.pool().fields, 0, (plants * words) as u64);
            let of_faces = CAMERA_PAGES..2 * CAMERA_PAGES;
            let mut found = std::collections::BTreeMap::new();
            for (place, field) in slots[first..].iter().zip(fields.chunks_exact(words)).filter(|(place, _)| place[0] != 0) {
                let page = slots[place[0] as usize - 1][0];
                if page != 0 && of_faces.contains(&(page - 1)) {
                    found.insert(page, field.chunks_exact(super::CELL_WORDS as usize).any(|cell| cell[0] & 0xfffff != 0));
                }
            }
            (found, rig)
        };
        let ((alone, _), (beside, mut rig)) = (filled(&sides[..1]), filled(&sides));
        let both: Vec<_> = alone.iter().filter(|(_, sways)| **sways).filter_map(|(page, _)| beside.get(page)).collect();
        let empty = both.iter().filter(|sways| !***sways).count();
        println!("{name}: {} pages with plants, {} of them also with more faces, {empty} of these without their wind", alone.len(), both.len());
        assert!(both.len() > 10, "{name}: {}", both.len());
        assert_eq!(empty, 0, "{name}");

        // They come to an end soon after they went elsewhere, so they never stood there.
        rig.faces.iter_mut().for_each(|face| face.camera.position.x += 0.5);
        let draw = |rig: &mut Rig| {
            shift(rig, &[1], Vec3::new(0.004, 0.0, 0.0));
            rig.draw();
        };
        draw(&mut rig);
        rig.faces.clear();
        (0..3).for_each(|_| draw(&mut rig));
        assert!(rig.shadow.stands, "{name}: the lamps wait for faces that nobody draws");
    });
}

/// Two cameras share too few places for plants. Each of them knows only its own pages of the sun, and still they agree on who gets one, or one
/// would take what the other gives and the pages never rest.
#[test]
#[ignore = "needs a GPU"]
fn two_cameras_agree_on_the_places_for_plants() {
    each("two_cameras_agree_on_the_places_for_plants", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let mut world = small_wood(meshes.len() as u32 - 1);
        world.views.push(looking(Vec3::new(-16.0, 5.0, -6.0), Vec3::ZERO, [1280, 720], [2048, 2048]));
        let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
        let frames = frames_to_rest(&mut rig, 400);
        let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
        let pages: Vec<u32> = plant_places(&rig).iter().map(|(slot, _)| slots[*slot as usize][0] - 1).collect();
        let of = [0, 1].map(|camera| pages.iter().filter(|page| **page < LOCAL_PAGES && **page / CAMERA_PAGES == camera).count());
        println!("{name}: at rest after {frames} frames, {} of {} places in use, {of:?} of them for the sun of each camera", pages.len(), rig.pool().plants);
        assert!(frames < 400, "{name}: no rest");
        assert!(pages.len() * 2 > rig.pool().plants as usize && of.iter().all(|count| *count > 0), "{name}: {of:?} of {}", pages.len());
    });
}

/// In an atlas with too few places for plants, things move among trees without one. Only the first time all that is still in such a page
/// is drawn again. After that it is kept under the movers with its plants, and each page is what it would be if all were drawn at once.
#[test]
#[ignore = "needs a GPU"]
fn plants_without_a_place_are_kept_under_movers() {
    use crate::trial::UPRIGHT_PLANTS;
    each("plants_without_a_place_are_kept_under_movers", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let play = |keeps: f32| {
            UPRIGHT_PLANTS.set(keeps);
            let mut rig = Rig::new(name, gpu.clone(), &meshes, small_wood(meshes.len() as u32 - 1));
            assert!(frames_to_rest(&mut rig, 400) < 400, "{name}: no rest with few places");
            let mut built = 0;
            // Which pages find no place is another matter in each run, so enough things move that some of them are always in the way.
            let movers: Vec<_> = (1..13).chain([13, 61]).collect();
            for step in 0..24 {
                shift(&mut rig, &movers, Vec3::new(0.004, 0.001, -0.003));
                rig.draw();
                if step >= 8 {
                    built += rig.ways()[2];
                }
            }
            let state = rig.state();
            println!("{name}: kept {keeps}, {built} pages were built in 16 frames, too few places in frame {}", state[771]);
            assert!(state[771] > 0, "{name}: there were enough places");
            (rig, built)
        };
        let (_, before) = play(0.0);
        let (mut rig, now) = play(1.0);
        assert!(before > 30 && now * 10 < before, "{name}: {now} of {before}");
        let points = Rays::new(&rig.world).receivers(&rig.world, None, |_| 0.05, 4_000, &mut Random(6));
        let points: Vec<Receiver> = points.into_iter().map(|(point, _)| point).collect();
        let kept = rig.ask(&points);
        rig.start_again();
        assert!(frames_to_rest(&mut rig, 400) < 400, "{name}: no rest after a new start");
        let other = rig.ask(&points).iter().zip(&kept).filter(|(a, b)| (a[0] > 0.5) != (b[0] > 0.5)).count();
        println!("{name}: {other} of {} points have other light when all is drawn anew", points.len());
        assert!(other * 200 < points.len(), "{name}: {other} of {}", points.len());
        UPRIGHT_PLANTS.set(UPRIGHT_PLANTS.usual);
    });
}

/// In a wood with more pages than there are places for plants, the camera moves slowly. New pages may do without a place. But whoever
/// has one keeps it as long as the page is on show, also when the jitter wants the page only now and then, or its shadow would jump
/// from where the wind has the plants to where they stand upright.
#[test]
#[ignore = "needs a GPU"]
fn plants_on_show_keep_their_places() {
    each("plants_on_show_keep_their_places", |name, gpu| {
        let mut meshes = meshes();
        meshes.push(plant::tree());
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        let mut random = Random(5);
        for at in 0..60 {
            let foot = Vec3::new(random.between(-16.0, 16.0), 0.0, random.between(-18.0, 9.0));
            let mut tree = instance(meshes.len() as u32 - 1, foot, Quat::from_rotation_y(random.between(0.0, 6.0)), Vec3::ONE);
            tree.flags |= crate::wind::tests::swaying(at, 0);
            world.instances.push(tree);
        }
        world.wind.strength = 1.0;
        let start = world.views[0].camera.position;
        let mut rig = Rig::new(name, gpu, &meshes, world);
        rig.jitter = true;
        for pool in [[1024, 2048], [2048, 2048], [2048, 4096]] {
            rig.world.views[0].settings.shadow_pool = pool;
            rig.world.views[0].camera.position = start;
            (0..60).for_each(|_| rig.draw());
            // For each page the last frame in which its plants had a place.
            let mut had = std::collections::HashMap::new();
            let [mut looks, mut upright, mut jumps] = [0; 3];
            for frame in 0..96u32 {
                rig.world.views[0].camera.position += Vec3::X * 0.02;
                rig.draw();
                let places = plant_places(&rig);
                let slots: Vec<[u32; 4]> = read(&rig.gpu, &rig.pool().slots, 0, rig.pool().slot_count().into());
                for (slot, _) in &places {
                    had.insert(slots[*slot as usize][0], frame);
                }
                looks += places.len();
                // Nothing moves here, so whatever stands among what is still is a plant without a place.
                for [page, used, _, state] in slots {
                    if page != 0 && used == rig.shadow.clock && state & SLOT_MIXED != 0 {
                        upright += 1;
                        jumps += usize::from(had.remove(&page).is_some_and(|before| frame - before <= 8));
                    }
                }
            }
            let plants = rig.pool().plants;
            println!("{name}: {plants} places, {} of them in use, {} pages without one, {jumps} lost theirs in 96 frames", looks / 96, upright / 96);
            assert!(jumps * 1000 <= looks, "{name}: {jumps} pages of {plants} places lost their plants while they were on show");
        }
    });
}

/// Age is the only change here. Reusing a page drawn at the previous
/// threshold would hold coverage steady until the old cell disappeared.
#[test]
#[ignore = "needs a GPU"]
fn streamed_casters_exchange_depth_at_each_age() {
    use crate::trial::CASTER_FADE;
    each("streamed_casters_exchange_depth_at_each_age", |name, gpu| {
        CASTER_FADE.set(1.0);
        let mut models = meshes();
        models.push(plant::tree());
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        let mut tree = instance(models.len() as u32 - 1, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
        tree.flags |= crate::wind::tests::swaying(9, 0) | INSTANCE_FORCE_MASKED;
        tree.user = 0x5354_1103;
        world.instances.push(tree);
        world.wind = crate::wind::Wind { direction: glam::Vec2::X, strength: 1.0, ..Default::default() };
        let mut rig = Rig::with_bounds(name, gpu.clone(), &models, world, true);
        rig.draw();
        CASTER_FADE.set(CASTER_FADE.usual);
        let coverage = |rig: &Rig| {
            rig.depth_pages(true).iter().map(|page| page.texels.iter().filter(|&&z| z > 0.0).count()).sum::<usize>()
        };
        (0..40).for_each(|_| rig.draw());
        let mut last = coverage(&rig);
        assert!(last > 0);
        for age in 2..=5 {
            rig.world.instances[1].user = 0x5354_1101 | (age << 1);
            rig.world.moved.push(1..2);
            rig.draw();
            assert!(rig.drawn() > 0, "{name} missed age {age}");
            (0..8).for_each(|_| rig.draw());
            let now = coverage(&rig);
            assert!(now > last, "{name} age {age} covered {now} after {last}");
            last = now;
        }
    });
}

/// Finishing the mask fade changes the caster key without moving the
/// tree. Its shadow still needs a wind field on the refreshed pages.
#[test]
#[ignore = "needs a GPU"]
fn streamed_tree_keeps_wind_after_its_mask_fades() {
    each("streamed_tree_keeps_wind_after_its_mask_fades", |name, gpu| {
        let mut models = meshes();
        models.push(plant::tree());
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        let mut tree = instance(models.len() as u32 - 1, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
        tree.flags |= crate::wind::tests::swaying(9, 0) | INSTANCE_FORCE_MASKED;
        tree.user = 0x5354_1103;
        world.instances.push(tree);
        world.wind = crate::wind::Wind { direction: glam::Vec2::X, strength: 1.0, ..Default::default() };
        let mut rig = Rig::with_bounds(name, gpu.clone(), &models, world, true);
        (0..40).for_each(|_| rig.draw());
        let has_tree = |rig: &Rig| rig.depth_pages(true).iter().any(|page| page.texels.iter().any(|&z| z > 0.0));
        assert!(has_tree(&rig), "{name}: missing tree before fade");
        rig.world.instances[1].flags &= !INSTANCE_FORCE_MASKED;
        rig.world.instances[1].user = 0x1000;
        rig.world.moved.push(1..2);
        rig.draw();
        assert!(rig.drawn() > 0, "{name}: mask change missed");
        assert!(rig.state()[770] > 0, "{name}: no wind pairs after fade");
        (0..60).for_each(|_| rig.draw());
        assert!(has_tree(&rig), "{name}: wind depth lost after settling");
    });
}

/// A tree in a storm, in the light of the sun and of a lamp. What nobody can see is allowed: that the shadow of a leaf isn't
/// where the leaf is. Its shadow moves as far as the true one and at the same time, it stays where it is at the foot of the
/// trunk and wherever no moment of the wind changes anything, and no page is drawn because of the wind.
#[test]
#[ignore = "needs a GPU"]
fn shadows_follow_plants_in_the_wind() {
    const SIDE: usize = 96;
    each("shadows_follow_plants_in_the_wind", |name, gpu| {
        let tree = plant::tree();
        let mut meshes = meshes();
        meshes.push(tree.clone());
        let mut world = yard([1280, 720], POOL);
        world.instances.truncate(1);
        // Its shadow falls into the middle of the picture.
        let foot = Vec3::new(-1.0, 0.0, 6.0);
        let mut stands = instance(meshes.len() as u32 - 1, foot, Quat::from_rotation_y(0.7), Vec3::ONE);
        // As `scene3d` works out the turn from the X axis.
        stands.flags |= crate::wind::tests::swaying(9, (-0.7f32 / std::f32::consts::TAU * 64.0).round() as i32 as u32);
        world.instances.push(stands);
        world.lights = vec![omni(Vec3::new(1.5, 9.0, 8.0), 24.0, Vec3::ONE)];
        let mut rig = Rig::new(name, gpu, &meshes, world);
        (0..40).for_each(|_| rig.draw());
        let upright = plant::triangles(&tree, &stands, None);
        let mut random = Random(41);
        // The storm, after a moment without any wind.
        let moments: Vec<_> = (0..11)
            .map(|at| crate::wind::Wind {
                direction: glam::Vec2::new(0.8, -0.6),
                strength: if at == 0 { 0.0 } else { 1.0 },
                time: 3.7 * f64::from(at),
                ..Default::default()
            })
            .collect();
        for (what, light) in [("sun", NONE), ("lamp", 0)] {
            let lamp = Vec3::from(rig.world.lights[0].position);
            let sun = -Vec3::from(rig.world.environment.sun_direction);
            let away = |from: Vec3| if light == NONE { sun } else { lamp - from };
            // The ground that the shadow of the upright tree lies on, and some more around it.
            let thrown = upright.iter().map(|[a, ..]| *a - away(*a) * (a.y / away(*a).y));
            let (lo, hi) = thrown.fold((Vec3::MAX, Vec3::MIN), |(lo, hi), at| (lo.min(at), hi.max(at)));
            let ground: Vec<Receiver> = (0..SIDE * SIDE)
                .map(|at| Vec3::new((at % SIDE) as f32, 0.0, (at / SIDE) as f32) / (SIDE - 1) as f32)
                .map(|share| lo - 0.5 + (hi - lo + 1.0) * share)
                .map(|at| Receiver { position: at.with_y(0.0), normal: Vec3::Y, light })
                .collect();
            let seen: Vec<bool> = ground.iter().map(|r| in_view(&rig.world, r.position)).collect();
            let (mut truths, mut answers) = (vec![], vec![]);
            if light == NONE {
                let taps: Vec<_> = ground.iter().map(|r| Receiver { position: r.position, normal: r.normal, light: NONE - 1 }).collect();
                let depth = rig.ask(&taps);
                assert!(depth.iter().any(|pair| pair[1] > 0.5), "{name}: expected an upright tree shadow");
                assert!(depth.iter().all(|pair| pair[0] == pair[1]), "{name}: missing wind field lost upright plant depth");
            }
            // Points on the tree on which the wind changes the light, and how many of them don't have it.
            let [mut changed, mut late] = [0; 2];
            for wind in &moments {
                rig.world.wind = *wind;
                rig.draw();
                assert_eq!(rig.drawn(), 0, "{name}, {what}: pages were drawn because of the wind");
                let bent = plant::triangles(&tree, &stands, Some(&wind.table()));
                let open = |triangles: &[[Vec3; 3]], from: Vec3| !plant::blocked(triangles, from, away(from) * 100.0);
                truths.push(ground.iter().map(|r| open(&bent, r.position)).collect::<Vec<_>>());
                answers.push(rig.ask(&ground).iter().map(|answer| answer[0] > 0.5).collect::<Vec<_>>());
                let mut points = vec![];
                for _ in 0..4_000 {
                    let [a, b, c] = bent[(random.unit() * bent.len() as f32) as usize];
                    let position = a + (b - a) * random.unit() * 0.5 + (c - a) * random.unit() * 0.5;
                    let normal = (b - a).cross(c - a).normalize_or(Vec3::Y);
                    let normal = if normal.dot(away(position)) < 0.0 { -normal } else { normal };
                    let point = Receiver { position, normal, light };
                    if to_light(&rig.world, &point, 0.35).is_none() || !in_view(&rig.world, position) {
                        continue;
                    }
                    let start = position + normal * texel_at(&rig, light, position).max(0.006) * 3.0;
                    let lit = open(&bent, start);
                    if open(&upright, start) != lit {
                        points.push((point, lit));
                    }
                }
                // Without wind there are none.
                if points.is_empty() {
                    continue;
                }
                let asked: Vec<_> = points.iter().map(|(point, _)| *point).collect();
                changed += points.len();
                late += points.iter().zip(rig.ask(&asked)).filter(|((_, lit), answer)| (answer[0] > 0.5) != *lit).count();
            }
            // What is the same at every moment, with the points around it.
            let same = |at: usize| truths.iter().all(|truth| truth[at] == truths[0][at]);
            let inside = |at: usize| (1..SIDE - 1).contains(&(at % SIDE)) && (1..SIDE - 1).contains(&(at / SIDE));
            let still = |at: &usize| {
                let like = |beside: usize| same(beside) && truths[0][beside] == truths[0][*at];
                inside(*at) && seen[*at] && [0, 1, SIDE].iter().all(|by| like(at - by) && like(at + by))
            };
            let near = |at: &usize| seen[*at] && same(*at) && ground[*at].position.distance(foot) < 0.5;
            let stirred = |points: Vec<usize>| {
                let moved = |answer: &Vec<bool>| points.iter().filter(|at| answer[**at] != answers[0][**at]).count();
                (points.len() * (answers.len() - 1), answers.iter().map(moved).sum::<usize>())
            };
            let (still, boils) = stirred((0..ground.len()).filter(still).collect());
            let (stands_near, swims) = stirred((0..ground.len()).filter(near).collect());
            // How far the middle of the shadow is from where it is without wind.
            let middle = |lit: &Vec<bool>| {
                let dark = || (0..ground.len()).filter(|at| seen[*at] && !lit[*at]).map(|at| ground[at].position);
                dark().sum::<Vec3>() / dark().count().max(1) as f32
            };
            let way = |picture: &Vec<bool>, first: &Vec<bool>| middle(picture) - middle(first);
            let ways = |pictures: &[Vec<bool>]| pictures[1..].iter().map(|p| way(p, &pictures[0])).collect::<Vec<_>>();
            let (right, ours) = (ways(&truths), ways(&answers));
            let length = |ways: &mut dyn Iterator<Item = Vec3>| ways.map(Vec3::length_squared).sum::<f32>().sqrt();
            let far = length(&mut right.iter().copied());
            let off = length(&mut right.iter().zip(&ours).map(|(right, ours)| *right - *ours));
            println!(
                "{name}, {what}: {boils} of {still} still points change, {swims} of {stands_near} at the foot, the shadow goes {far} m \
                 and is {off} m off, and {late} of {changed} points on the tree have the light they had"
            );
            assert!(still > 10_000 && boils * 50 < still, "{name}, {what}: it boils where nothing moves");
            assert!(stands_near > 300 && swims * 20 < stands_near, "{name}, {what}: it swims at the foot of the trunk");
            // A storm bends a tree 1.4 times as far as it did when this was a third.
            assert!(far > 0.1 && off * 2.5 < far, "{name}, {what}: it doesn't move with the tree");
            assert!(changed > 200 && late * 2 < changed, "{name}, {what}: the tree stands in its old shadow");
        }
    });
}

/// Clusters in the masked bin give the same pages as opaque ones when nothing is cut out, whether they are drawn
/// whole or cut to the page. A material that is cut away everywhere throws no shadow, and one that faces away
/// from the light only when it is two-sided.
#[test]
#[ignore = "needs a GPU"]
fn masked_clusters_are_tested() {
    each("masked_clusters_are_tested", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        let set = |rig: &Rig, material: GpuMaterial| {
            rig.gpu.queue.write_buffer(&rig.scene.materials, 0, bytemuck::bytes_of(&material));
        };
        rig.draw();
        let opaque = rig.pages();
        rig.world.instances.iter_mut().for_each(|i| i.flags |= INSTANCE_FORCE_MASKED);
        rig.start_again();
        set(&rig, GpuMaterial { alpha_cutoff: 0.5, flags: MATERIAL_TWO_SIDED, ..Default::default() });
        rig.draw();
        assert!(same_but_for_rounding(&rig.pages(), &opaque), "{name}: masked and whole");
        // Of closed shapes the nearest is always a front.
        set(&rig, GpuMaterial { alpha_cutoff: 0.5, ..Default::default() });
        rig.start_again();
        rig.draw();
        assert!(same_but_for_rounding(&rig.pages(), &opaque), "{name}: one-sided");
        let cut = GpuMaterial { alpha_cutoff: 0.5, base_color: [1.0, 1.0, 1.0, 0.2], ..Default::default() };
        set(&rig, cut);
        rig.start_again();
        rig.draw();
        assert!(rig.drawn() == 0 || rig.pages().iter().all(|p| p.texels.iter().all(|t| *t == 0.0)), "{name}: cut away");
    });
}

/// A scene with more instances than there is room for is drawn without the last ones.
#[test]
fn what_has_no_room_is_not_among_what_moved() {
    let world = RenderWorld3D { instances: vec![bytemuck::Zeroable::zeroed(); 10], moved: vec![1..2, 4..9, 9..10], ..Default::default() };
    let mut ranges = [[0; 2]; 256];
    let found = super::moved_ranges(&world, 6, 6, false, &mut ranges);
    assert_eq!((found, &ranges[..2]), ([2, 3], &[[1, 0], [4, 1]][..]));
    assert_eq!(super::moved_ranges(&world, 6, 8, true, &mut ranges), [1, 8]);
}

/// Whether `kept` has all pages of `right`, and they hold the same. It may have a few more, because what a pixel wanted
/// stays wanted for some frames.
///
/// The same means depths that are the same but for rounding, which another place in the atlas or
/// another pipeline changes. Positions are rounded to 1/256 of a texel, so on a face the light sees from the side
/// the depth may be off by a part of what it changes by from texel to texel. For a texel on an edge rounding may
/// decide between two surfaces, which one in 100,000 may do.
fn same_but_for_rounding(kept: &[Page], right: &[Page]) -> bool {
    let texels = right.len() * (PAGE_TEXELS * PAGE_TEXELS) as usize;
    other_texels(kept, right).is_some_and(|other| other * 100_000 <= texels)
}

/// How many texels aren't the same, or nothing if pages are missing or there are many more.
fn other_texels(kept: &[Page], right: &[Page]) -> Option<usize> {
    let side = PAGE_TEXELS as usize;
    let mut other = 0;
    let mut missing = 0;
    for b in right {
        let Some(a) = kept.iter().find(|page| page.number == b.number) else {
            println!("    page {} is missing", b.number);
            missing += 1;
            continue;
        };
        let mut off_here = vec![];
        for (i, (x, y)) in a.texels.iter().zip(&b.texels).enumerate() {
            let off = (x - y).abs() - x.max(*y) * 1e-4;
            if off <= 0.0 {
                continue;
            }
            let (column, row) = (i % side, i / side);
            let around = (row.saturating_sub(1)..=(row + 1).min(side - 1))
                .flat_map(|row| (column.saturating_sub(1)..=(column + 1).min(side - 1)).map(move |column| row * side + column));
            let (least, most) = around.fold((*x, *x), |(l, m), at| (l.min(a.texels[at]), m.max(a.texels[at])));
            if off > (most - least) / 64.0 {
                off_here.push((column, row, *x, *y));
            }
        }
        other += off_here.len();
        if off_here.len() > 8 {
            let some: Vec<_> = off_here.iter().step_by(off_here.len() / 8).collect();
            println!("    page {} has {} other texels (column, row, both depths), {some:?}", a.number, off_here.len());
        }
    }
    let (texels, more) = (right.len() * side * side, (kept.len() + missing) - right.len());
    println!("    {other} of {texels} texels are not the same, {more} pages more than {}", right.len());
    (missing == 0 && more * 10 <= right.len()).then_some(other)
}

/// The lists for few triangles and for clusters inside a page draw what the usual ones do. The cards of bricks reach out of the
/// box around their cells, so the bushes stand everywhere a page can end beside one.
#[test]
#[ignore = "needs a GPU"]
fn pairs_in_lists_of_their_own_leave_the_same_pages() {
    use crate::trial::{INSIDE_PAIRS, SHORT_PAIRS};
    each("pairs_in_lists_of_their_own_leave_the_same_pages", |name, gpu| {
        let bush = crate::raster::software::tests::bush();
        assert!(bush.clusters.iter().any(|c| c.layout_bits & CLUSTER_BRICKS != 0), "the bush has bricks");
        let draw = |inside: f32, short: f32| {
            INSIDE_PAIRS.set(inside);
            SHORT_PAIRS.set(short);
            let mut meshes = meshes();
            meshes.push(bush.clone());
            let mut world = yard([1280, 720], POOL);
            let mut random = Random(47);
            for _ in 0..200 {
                let place = Vec3::new(random.between(-30.0, 30.0), random.between(0.5, 3.0), random.between(-60.0, 6.0));
                let size = Vec3::splat(random.between(0.1, 1.5));
                world.instances.push(instance(meshes.len() as u32 - 1, place, random.rotation(), size));
            }
            world.lights = lamps();
            let mut rig = Rig::new(name, gpu.clone(), &meshes, world);
            (0..40).for_each(|_| rig.draw());
            // In one frame, so that the lists are those of all pages.
            rig.start_again();
            rig.draw();
            (rig.pages(), S_ALONE.map(|at| rig.state()[at]))
        };
        let (usual, none) = draw(0.0, 0.0);
        assert_eq!(none, [0; 3]);
        // The pages get other places each time, and so many leaves have more edges for rounding to decide about than other scenes.
        let again = other_texels(&usual, &draw(0.0, 0.0).0).expect("the same pages");
        let most = 2 * again + usual.len() * (PAGE_TEXELS * PAGE_TEXELS) as usize / 100_000;
        for [inside, short] in [[1.0, 0.0], [1.0, 1.0]] {
            let (pages, pairs) = draw(inside, short);
            println!("{name}: {} pages, {pairs:?} pairs in lists of their own", pages.len());
            assert!(pairs[1] + pairs[2] > 100, "{name}: {pairs:?}");
            assert!(other_texels(&usual, &pages).is_some_and(|other| other <= most), "{name}: {pairs:?}, {again} between two of the usual ones");
            // A card that ends at the edge of a page is a row of empty texels, too few to count above.
            let both = usual.iter().filter_map(|a| pages.iter().find(|b| b.number == a.number).map(|b| (a, b)));
            let covered = both.map(|(a, b)| a.texels.iter().zip(&b.texels).filter(|(a, b)| (**a == 0.0) != (**b == 0.0)).count());
            assert!(covered.sum::<usize>() < 4, "{name}: something is cut off, {pairs:?}");
        }
        INSIDE_PAIRS.set(INSIDE_PAIRS.usual);
        SHORT_PAIRS.set(SHORT_PAIRS.usual);
    });
}

/// Metres a texel of the map covers at a point. `light` is a local light's number, or `NONE` for the sun.
fn texel_at(rig: &Rig, light: u32, at: Vec3) -> f32 {
    if light == NONE {
        return sun_texel(&rig.world, at);
    }
    let first = rig.shadow.scratch.first_views[light as usize] as usize;
    let finest = rig.shadow.scratch.sampled[first].texel_m * at.distance(Vec3::from(rig.world.lights[light as usize].position));
    // The level that `lamp_level_near` picks for a pixel of this size.
    let view = rig.world.views.last().unwrap();
    let pixel = super::pixel_size(&view.camera, view.extent[1]).0 * view.camera.position.distance(at);
    finest * (pixel / finest).log2().round().clamp(0.0, 3.0).exp2()
}

/// Furniture, walls and lamps at the size of a room. Close to every line where two things meet, no light comes
/// through a joint, no surface shades itself, and shadows start where their things stand: a point is wrong only
/// while the edge of a shadow is within a few texels, which are millimetres here.
#[test]
#[ignore = "needs a GPU"]
fn a_room_has_no_leaks_and_no_gaps() {
    each("a_room_has_no_leaks_and_no_gaps", |name, gpu| {
        let mut rig = Rig::new(name, gpu, &meshes(), room([1920, 1080], [8192, 8192]));
        rig.draw();
        let scene = Rays::new(&rig.world);
        let mut failed = vec![];
        for (light, what) in [(NONE, "sun"), (0, "ceiling lamp"), (1, "wall lamp"), (2, "spot")] {
            let mut points = near_joints(&rig.world, 12_000, 0.05);
            let seen = scene.receivers(&rig.world, Some(light).filter(|l| *l != NONE), |_| 0.0, 6_000, &mut Random(9));
            points.extend(seen.into_iter().map(|(receiver, _)| receiver));
            points.iter_mut().for_each(|p| p.light = light);
            points.retain(|p| to_light(&rig.world, p, 0.05).is_some());
            let answers = rig.ask(&points);
            // How many are wrong when points this many texels from an edge don't count.
            for texels in [2.0, 3.0, 4.0, 6.0] {
                let mut counts = [0; 2];
                // Dark ones that are lit, and lit ones that are dark, with one read and then with the filter.
                let mut wrong = [[0; 2]; 2];
                let mut example = None;
                let mut widest = 0.0f32;
                for (point, answer) in points.iter().zip(&answers) {
                    let texel = texel_at(&rig, light, point.position);
                    let way = to_light(&rig.world, point, 0.05).unwrap();
                    let Some(lit) = scene.light_at(point, way, texel * texels) else { continue };
                    counts[usize::from(lit)] += 1;
                    widest = widest.max(texel);
                    for (kind, wrong) in wrong.iter_mut().enumerate() {
                        if answer[kind] != f32::from(u8::from(lit)) {
                            wrong[usize::from(lit)] += 1;
                            example.get_or_insert((*point, *answer, texel));
                        }
                    }
                }
                println!(
                    "{name}, {what}: {} dark and {} lit points {texels} texels ({:.1} mm at most) from an edge, leaks {} and \
                     {} filtered, false shadows {} and {} filtered",
                    counts[0],
                    counts[1],
                    widest * texels * 1000.0,
                    wrong[0][0],
                    wrong[1][0],
                    wrong[0][1],
                    wrong[1][1]
                );
                if texels == 4.0 {
                    println!("    {example:?}");
                    assert!(counts[0] > 300 && counts[1] > 300, "{name}, {what}: {counts:?}");
                    if wrong != [[0; 2]; 2] {
                        failed.push(what);
                    }
                }
            }
        }
        assert!(failed.is_empty(), "{name}: {failed:?}");
    });
}

#[test]
#[ignore = "writes a picture into HORIZON_PICTURES"]
fn picture_of_the_room() {
    each("picture_of_the_room", |name, gpu| {
        let mut world = room([1920, 1080], [8192, 8192]);
        world.environment.sun_cos_radius = 0.004_65f32.cos();
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        rig.draw();
        save(&rig, "room");
    });
}
fn save(rig: &Rig, what: &str) {
    let ([width, height], bytes) = rig.picture();
    let folder = std::env::var("HORIZON_PICTURES").expect("a folder");
    let path = format!("{folder}/{what}-{}-{width}x{height}.rgba", rig.name.replace(' ', "-"));
    std::fs::write(&path, bytes).unwrap();
    println!("{path}");
}

/// The room in a whole frame, with the lighting of `light/`: where rays say that a light doesn't arrive the image is
/// black, and where they say it does it is bright. One light at a time, and nothing else lights the room.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_lit_image_has_the_shadows() {
    crate::raster::hardware::rig::Rig::each(module_path!(), "the_lit_image_has_the_shadows", |rig| {
        let world = room([1920, 1080], [8192, 8192]);
        let mut stage = Stage::new(&rig, world.views[0].clone());
        let primitives = [primitives::cuboid(Vec3::ONE), primitives::sphere(1.0, 120)];
        let [block, ball] = primitives.map(|mesh| stage.cook(&mesh));
        assert_eq!([block, ball], [BOX, BALL]);
        stage.world.instances = world.instances.clone();
        stage.world.materials = vec![GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], ..Default::default() }];
        stage.world.instance_materials = vec![0];
        let scene = Rays::new(&world);
        let dark_sun = GpuEnvironment { sun_color: [0.0; 3], ..world.environment };
        // The last time there are so many tiny lamps around the lamp that it gets no bit of its own in `cs_tile_bits`.
        let each = [(NONE, 0), (0, 0), (1, 0), (2, 0), (0, 31)];
        // First what the pages say alone, which has to be right everywhere. With GTAO a lamp is also dark outside of the cone that is open
        // at a pixel, `cone_shadow` in trial.rs. That is one cone for all that is around, and under the edge of the table light that comes
        // in flat from the side lies outside of it.
        for (gtao, (light, around)) in [false, true].into_iter().flat_map(|gtao| each.map(|one| (gtao, one))) {
            stage.world.views[0].settings.gtao = gtao;
            let lamp = world.lights.get(light as usize);
            let tiny = lamp.map(|l| GpuLight { color: [0.0; 3], range: 0.05, ..*l });
            stage.world.lights = tiny.into_iter().cycle().take(around).collect();
            stage.world.lights.extend(lamp.map(|l| GpuLight { color: [100.0; 3], ..*l }));
            stage.world.environment =
                if light == NONE { GpuEnvironment { sun_color: [1000.0; 3], ..world.environment } } else { dark_sun };
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let mut random = Random(31);
            // Those that should be dark, and those that should be lit.
            let (mut counts, mut wrong) = ([0; 2], [0; 2]);
            // Until there are enough of both.
            for _ in 0..400_000 {
                let pixel = [1918.0, 1078.0].map(|side| 1 + (random.unit() * side) as u32);
                let Some((position, normal)) = scene.seen(&world, pixel) else { continue };
                let point = Receiver { position, normal, light };
                let Some(way) = to_light(&world, &point, 0.2) else { continue };
                let lit = scene.light_at(&point, way, 0.0) == Some(true);
                if counts[usize::from(lit)] >= 1_000 {
                    if counts[usize::from(!lit)] >= 1_000 {
                        break;
                    }
                    continue;
                }
                // Coarser than any texel here.
                let reach = position.distance(world.views[0].camera.position).max(way.length().min(9.0)) * 0.012;
                let Some(lit) = scene.light_at(&point, way, reach) else { continue };
                // At the edge of a thing the image may show what is beside it.
                let [x, y] = pixel;
                let beside = [[x - 1, y], [x + 1, y], [x, y - 1], [x, y + 1]];
                if beside.iter().any(|p| scene.seen(&world, *p).is_none_or(|(_, n)| n.dot(normal) < 0.9)) {
                    continue;
                }
                counts[usize::from(lit)] += 1;
                let arrives = shot.hdr[(pixel[1] * 1920 + pixel[0]) as usize].max_element();
                // At the end of a lamp's range very little arrives, and in a shadow nothing at all.
                if (arrives > 0.0) != lit {
                    wrong[usize::from(lit)] += 1;
                    if wrong[usize::from(lit)] < 6 {
                        println!("    {pixel:?} {position:?} should be lit: {lit}, and has {arrives} cd/m²");
                    }
                }
            }
            let which = format!("{}, light {light:x} with {around} around it{}", rig.name, if gtao { " and GTAO" } else { "" });
            println!("{which}: {} dark and {} lit pixels, {wrong:?} wrong", counts[0], counts[1]);
            assert!(counts[0] >= 1_000 && counts[1] >= 1_000, "{counts:?}");
            assert_eq!(wrong[0], 0, "{which}: light where there should be none");
            assert!(wrong[1] <= if gtao { 5 } else { 0 }, "{which}: {wrong:?}");
        }

        // All of it at once, for people to look at.
        let Ok(folder) = std::env::var("HORIZON_PICTURES") else { return };
        stage.world.lights = world.lights.iter().map(|l| GpuLight { color: l.color.map(|c| c * 900.0), ..*l }).collect();
        stage.world.environment = GpuEnvironment {
            sun_color: [20_000.0; 3],
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sky_intensity: 0.12,
            gi_intensity: 1.0,
            gi_mode: GiMode::Sky as u32,
            flags: SKY_ATMOSPHERE | SUN_SHADOWS,
            ..world.environment
        };
        stage.settle(&rig);
        let shot = stage.shoot(&rig);
        let mean = shot.hdr.iter().map(|c| f64::from(c.element_sum() / 3.0).max(1e-3).ln()).sum::<f64>() / shot.hdr.len() as f64;
        let exposure = 0.25 / mean.exp() as f32;
        let bytes: Vec<u8> = shot
            .hdr
            .iter()
            .flat_map(|light| {
                let shown = horizon_graphics::ToneMap::Agx.apply_linear(*light * exposure).to_array();
                let [r, g, b] = shown.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                [r, g, b, 255]
            })
            .collect();
        let path = format!("{folder}/lit_room-{}-1920x1080.rgba", rig.name);
        std::fs::write(&path, bytes).unwrap();
        println!("{path}");
    });
}

/// The whole picture of a closed room, with a lamp in it, stays as it is in the first ten frames of a sun that comes out at
/// full light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_flash_in_a_closed_room_when_the_sun_comes_out() {
    crate::raster::hardware::rig::Rig::each(module_path!(), "no_flash_in_a_closed_room_when_the_sun_comes_out", |rig| {
        let world = closed_room([1920, 1080], [8192, 8192]);
        let mut stage = Stage::new(&rig, world.views[0].clone());
        let primitives = [primitives::cuboid(Vec3::ONE), primitives::sphere(1.0, 120)];
        let [block, ball] = primitives.map(|mesh| stage.cook(&mesh));
        assert_eq!([block, ball], [BOX, BALL]);
        stage.world.instances = world.instances.clone();
        stage.world.materials = vec![GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], ..Default::default() }];
        stage.world.instance_materials = vec![0];
        stage.world.lights = vec![GpuLight { color: [100.0; 3], ..world.lights[0] }];
        // As the engine tells of a sun without light.
        let night = GpuEnvironment { sun_color: [0.0; 3], flags: world.environment.flags & !SUN_SHADOWS, ..world.environment };
        stage.world.environment = night;
        stage.settle(&rig);
        stage.world.views[0].cut = false;
        stage.world.views[0].settings.shadow_page_limit = 16;
        let before = stage.shoot(&rig).hdr;
        stage.world.environment = GpuEnvironment { sun_color: [100_000.0; 3], ..world.environment };
        for frame in 0..10 {
            let now = stage.shoot(&rig).hdr;
            // The lamp sends a few cd/m² back from a wall, the sun would send thousands.
            let brighter = before.iter().zip(&now).filter(|(before, now)| (**now - **before).max_element() > 100.0).count();
            println!("{}: {brighter} pixels brighter in frame {frame}", rig.name);
            // Some lie on a joint of two walls.
            assert!(brighter * 10_000 <= before.len(), "{}: {brighter} pixels in frame {frame}", rig.name);
        }
    });
}

/// The edge of a plate far above the floor is as soft as the disc of the sun makes it. In the lit image a pixel is as bright
/// as the part of the disc that rays see from there, for an edge of a few pixels and for one of a hundred.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn soft_edges_are_as_wide_as_the_sun() {
    crate::raster::hardware::rig::Rig::each(module_path!(), "soft_edges_are_as_wide_as_the_sun", |rig| {
        let mut world = yard([1280, 720], [8192, 8192]);
        world.views = vec![looking(Vec3::new(0.5, 5.0, 4.0), Vec3::ZERO, [1280, 720], [8192, 8192])];
        world.instances.truncate(1);
        // Its edge throws its shadow through the middle of the picture, at a slant.
        let sun = Vec3::new(0.3, -1.0, 0.2);
        let (height, turn) = (30.0, Quat::from_rotation_y(0.4));
        let middle = turn * Vec3::new(-20.0, 0.0, 0.0) - sun * height;
        world.instances.push(instance(BOX, middle, turn, Vec3::new(40.0, 0.02, 60.0)));
        world.environment.sun_direction = sun.normalize().into();
        world.environment.sun_color = [1000.0; 3];
        let mut stage = Stage::new(&rig, world.views[0].clone());
        assert_eq!(stage.cook(&primitives::cuboid(Vec3::ONE)), BOX);
        stage.world.instances = world.instances.clone();
        stage.world.materials = vec![GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], ..Default::default() }];
        stage.world.instance_materials = vec![0; 2];
        let scene = Rays::new(&world);
        let side = sun.normalize().any_orthonormal_vector();
        let other = side.cross(sun.normalize());
        // How far above a surface the shadow map is asked, in parts of the distance to the camera. `sun_gap` takes three pixels
        // against surfaces that shade themselves.
        let crate::Projection3D::Perspective { fov } = world.views[0].camera.projection else { panic!("a flat camera") };
        let lift = 3.0 * 2.0 * (fov.to_radians() * 0.5).tan() / 720.0;
        let mut found = vec![];
        for degrees in [0.1f32, 0.265, 1.0] {
            let slope = degrees.to_radians().tan();
            world.environment.sun_cos_radius = degrees.to_radians().cos();
            stage.world.environment = world.environment;
            stage.settle(&rig);
            let shaded = stage.shoot(&rig).hdr;
            stage.world.environment.flags &= !SUN_SHADOWS;
            let open = stage.shoot(&rig).hdr;
            let mut random = Random(5);
            let (mut points, mut sum, mut worst) = (0, 0.0, 0.0f32);
            for _ in 0..200_000 {
                let pixel = [1278.0, 718.0].map(|side| 1 + (random.unit() * side) as u32);
                // The four times four pixels that are counted lie around the corner of this one, and the lift moves all of the
                // edge by about a pixel. Here it is about how soft the edge is, so the rays start there too.
                let [Some((position, normal)), Some((next, _))] = [pixel, pixel.map(|p| p + 1)].map(|p| scene.seen(&world, p))
                else {
                    continue;
                };
                let position = (position + next) * 0.5;
                let start = position + normal * position.distance(world.views[0].camera.position) * lift;
                let reached = |radius: f32, angle: f32| {
                    let way = side * (angle.cos() * radius) + other * (angle.sin() * radius) - sun.normalize();
                    scene.first(start, way * 1000.0, 1.0).is_none()
                };
                // Where the whole rim of the disc is seen, or nothing of it, there is no soft edge.
                let rim = (0..8).filter(|i| reached(slope, *i as f32 * std::f32::consts::FRAC_PI_4)).count();
                if rim % 8 == 0 {
                    continue;
                }
                // Evenly over the disc.
                let open_to = |i: &i32| reached(((*i as f32 + 0.5) / 256.0).sqrt() * slope, *i as f32 * 2.399_963);
                let right = (0..256).filter(open_to).count() as f32 / 256.0;
                if !(0.02..0.98).contains(&right) {
                    continue;
                }
                let at = (pixel[1] * 1280 + pixel[0]) as usize;
                let off = shaded[at].x / open[at].x - right;
                (points, sum, worst) = (points + 1, sum + off * off, worst.max(off.abs()));
                if points == 2_000 {
                    break;
                }
            }
            let error = (sum / points as f32).sqrt();
            println!("{}, a sun of {degrees} degrees: {error:.3} off at {points} points, at most {worst:.2}", rig.name);
            found.push((points, error));
        }
        // Sixteen pixels with one read each and a search each are 0.08, 0.14 and 0.16 off, and these reads with an endlessly
        // fine map 0.04, 0.02 and 0.01. The edge of the smallest sun is only some texels wide, and with those it is 0.05.
        let right = |((points, error), most): (&(i32, f32), f32)| *points >= 1_000 && *error < most;
        assert!(found.iter().zip([0.06, 0.05, 0.05]).all(right), "{}: {found:?}", rig.name);
    });
}

/// A curtain whose lower half is cut away by its map throws the shadow of the upper half, and leaves of a
/// one-sided material only throw one from their front.
#[test]
#[ignore = "needs a GPU"]
fn maps_cut_holes_into_shadows() {
    each("maps_cut_holes_into_shadows", |name, gpu| {
        let mut world = yard([1280, 720], POOL);
        world.lights = lamps();
        world.instances.truncate(1);
        let curtain = |x: f32| instance(BOX, Vec3::new(x, 2.0, 0.0), Quat::from_rotation_y(0.3), Vec3::new(2.4, 3.0, 0.02));
        world.instances.extend([curtain(-3.0), curtain(2.0)]);
        for curtain in &mut world.instances[1..] {
            (curtain.flags, curtain.material_base) = (curtain.flags | INSTANCE_FORCE_MASKED, 1);
        }
        // What the map leaves of them: the upper half, and at the lower edge half of the face that looks down.
        let mut truth = yard([1280, 720], POOL);
        truth.lights = lamps();
        truth.instances.truncate(1);
        world.views = vec![looking(Vec3::new(0.0, 6.0, 5.0), Vec3::new(0.5, 0.0, 0.0), [1280, 720], POOL)];
        truth.views = world.views.clone();
        for x in [-3.0, 2.0] {
            let half = Vec3::new(2.4, 1.5, 0.02);
            truth.instances.push(instance(BOX, Vec3::new(x, 2.75, 0.0), Quat::from_rotation_y(0.3), half));
            // Wide enough for the rays around a point to find it. Its own shadow is too narrow to judge.
            let edge = Vec3::new(2.4, 0.04, 0.04);
            truth.instances.push(instance(BOX, Vec3::new(x, 0.5, 0.0), Quat::from_rotation_y(0.3), edge));
        }
        let mut rig = Rig::new(name, gpu, &meshes(), world);
        let handle = map_handle(512, MapKind::Color, 3);
        let level = |level: u32| {
            let side = 512u32 >> level;
            (0..side * side).flat_map(|i| [255, 255, 255, if i / side < side.div_ceil(2) { 255 } else { 0 }]).collect()
        };
        let map = CookedTexture { format: TextureFormat3D::Rgba8, size: 512, mips: (0..10).map(level).collect() };
        let mut maps = MapArrays::new(&rig.gpu);
        assert_eq!(maps.upload(&rig.gpu, &[TexturePart::whole(handle, Arc::new(map))]), []);
        rig.scene.material_maps = maps.maps().clone();
        let material =
            GpuMaterial { alpha_cutoff: 0.5, flags: MATERIAL_TWO_SIDED, base_color_map: handle.into(), ..Default::default() };
        rig.gpu.queue.write_buffer(&rig.scene.materials, size_of::<GpuMaterial>() as u64, bytemuck::bytes_of(&material));
        rig.gpu.queue.write_buffer(&rig.scene.instance_materials, 4, bytemuck::bytes_of(&1u32));
        rig.draw();
        let scene = Rays::new(&truth);
        for light in [NONE, 0, 1] {
            let mut points = scene.receivers(&truth, Some(light).filter(|l| *l != NONE), |_| 0.0, 8_000, &mut Random(4));
            // The curtains themselves are cut as well, so ask about the floor.
            points.retain(|(p, _)| p.position.y < 1e-3);
            let points: Vec<_> = points.into_iter().map(|(p, _)| p).collect();
            let (mut dark, mut wrong) = (0, 0);
            for (point, answer) in points.iter().zip(rig.ask(&points)) {
                let way = to_light(&truth, point, 0.1).unwrap();
                // A texel of the map is 6 mm of the curtain.
                let reach = texel_at(&rig, light, point.position) * 4.0 + 0.02;
                let Some(lit) = scene.light_at(point, way, reach) else { continue };
                dark += u32::from(!lit);
                wrong += u32::from(answer != [f32::from(u8::from(lit)); 2]);
            }
            let light = if light == NONE { "sun".into() } else { format!("light {light}") };
            println!("{name}, {light}: {dark} dark points under the curtains, {wrong} wrong");
            assert!(dark > 40, "{name}, {light}: {dark}");
            assert_eq!(wrong, 0, "{name}, {light}");
        }
        // Said to have no holes, the curtains are drawn as opaque things are, and the change of the flag is enough for
        // their pages. The camera still sees the holes, so it may want other pages.
        let cut = rig.pages();
        let mut change = |set: fn(&mut u32)| {
            rig.world.instances[1..].iter_mut().for_each(|curtain| set(&mut curtain.flags));
            rig.world.moved.push(1..3);
            rig.draw();
            rig.pages()
        };
        let mut without = change(|flags| *flags |= INSTANCE_NO_HOLES);
        let mut opaque = change(|flags| *flags &= !(INSTANCE_NO_HOLES | INSTANCE_FORCE_MASKED));
        let had = |pages: &[Page], number: u32| pages.iter().any(|page| page.number == number);
        opaque.retain(|page| had(&without, page.number));
        without.retain(|page| had(&opaque, page.number));
        let changed = without.iter().filter(|a| cut.iter().any(|b| a.number == b.number && a.texels != b.texels)).count();
        println!("{name}: {} pages in both, {changed} of them other than with holes", without.len());
        assert!(changed > 3, "{name}: {changed}");
        assert!(same_but_for_rounding(&without, &opaque), "{name}: without holes");
    });
}

/// 1,024 balls of 180,000 triangles over 100 x 100 m, at 2560 x 1440. The plan's budget is 1.2 ms.
#[test]
#[ignore = "measures, and needs a GPU to itself"]
fn time_of_shadow_pages() {
    each("time_of_shadow_pages", |name, gpu| {
        if !gpu.device.features().contains(horizon_gpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS) {
            assert!(!cfg!(target_os = "macos"), "NOT POSSIBLE ON METAL: no timestamps inside an encoder");
            println!("{name}: no timestamps");
            return;
        }
        let mut meshes = meshes();
        meshes[BALL as usize] = cook(&horizon_nanite::mesh3d::primitives::sphere(1.0, 300));
        let mut random = Random(5);
        let mut world = yard([2560, 1440], [8192, 8192]);
        world.instances.truncate(1);
        world.instances[0] = instance(BOX, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(400.0, 1.0, 400.0));
        for i in 0..1024 {
            let [x, z] = [i % 32, i / 32].map(|v| (v as f32 - 15.5) * 3.2 + random.between(-0.8, 0.8));
            let size = random.between(0.4, 1.2);
            world.instances.push(instance(BALL, Vec3::new(x, size, z), random.rotation(), Vec3::splat(size)));
        }
        world.views = vec![looking(Vec3::new(2.0, 5.0, 30.0), Vec3::new(0.0, 0.0, 0.0), [2560, 1440], [8192, 8192])];
        let clusters: usize = world.instances.iter().map(|i| meshes[i.mesh as usize].clusters.len()).sum();
        let mut rig = Rig::new(name, gpu, &meshes, world);
        // Even when nothing moves, the time is that of the passes.
        rig.shadow.may_rest = false;
        rig.measure(1);
        rig.draw();
        println!("{name}: {clusters} clusters, first frame {} pages, {:?} ms", rig.drawn(), rig.times());
        #[derive(Clone, Copy, PartialEq)]
        enum Change {
            Nothing,
            Sun,
            Balls(usize),
        }
        let change = |rig: &mut Rig, change: Change, odd: bool| match change {
            Change::Nothing => {}
            Change::Sun => {
                let turn = Quat::from_rotation_z(if odd { 0.0 } else { 0.1 });
                rig.world.environment.sun_direction = (turn * SUN.normalize()).to_array();
            }
            // Spread over the field.
            Change::Balls(count) => {
                for i in 0..count {
                    let number = 1 + (i * 397 + 200) % 1024;
                    rig.world.instances[number].world[1][3] += if odd { -0.02 } else { 0.02 };
                    rig.world.moved.push(number as u32..number as u32 + 1);
                }
            }
        };
        let measure = |rig: &mut Rig, what: &str, kind: Change| {
            const FRAMES: usize = 120;
            rig.measure(FRAMES as u32);
            for frame in 0..FRAMES {
                change(rig, kind, frame % 2 == 1);
                rig.draw();
            }
            let mut all = rig.times().split_off(FRAMES / 3);
            all.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let [total, find, cull, draw] = all[all.len() / 2];
            println!(
                "{name}, {what}: {total:.3} ms (pages {find:.3}, clusters {cull:.3}, drawing {draw:.3}), \
                 fastest tenth {:.3}, slowest {:.3}, {} of {} pages drawn",
                all[all.len() / 10][0],
                all[all.len() * 9 / 10][0],
                rig.drawn(),
                rig.pages().len()
            );
        };
        // As many balls as it takes to have a tenth of the pages drawn again.
        let tenth = |rig: &mut Rig| {
            let wanted = rig.pages().len() as u32;
            for balls in (2..1024).step_by(2) {
                (0..2).for_each(|odd| {
                    change(rig, Change::Balls(balls), odd == 1);
                    rig.draw();
                });
                if rig.drawn() * 100 >= wanted * 9 {
                    return Change::Balls(balls);
                }
            }
            panic!("{name}: they are not seen");
        };
        measure(&mut rig, "sun, nothing moves", Change::Nothing);
        let some = tenth(&mut rig);
        measure(&mut rig, "sun, a tenth moves", some);
        measure(&mut rig, "sun, the sun jumps", Change::Sun);
        // All of that was without a limit, as after a cut. This is what a player gets.
        rig.world.views[0].cut = false;
        let (most, frames) = jump_and_wait(&mut rig, |_, _| {});
        println!("{name}: with the usual limits at most {most} pages hidden, all there {frames} frames after the last jump");
        assert!(frames <= 10, "{name}: {frames} frames");
        rig.world.views[0].cut = true;
        for i in 0..8 {
            let at = Vec3::new((i % 4) as f32 * 9.0 - 13.0, 4.0, 20.0 - (i / 4) as f32 * 12.0);
            rig.world.lights.push(omni(at, 12.0, Vec3::ONE));
        }
        rig.measure(1);
        rig.draw();
        println!("{name}: 8 lights come, {} pages, {:?} ms", rig.drawn(), rig.times());
        measure(&mut rig, "sun and 8 lights, nothing moves", Change::Nothing);
        let some = tenth(&mut rig);
        measure(&mut rig, "sun and 8 lights, a tenth moves", some);
    });
}

/// Under a roof nothing has to be drawn into the sun's pages but the roof, and the pages are the same to the last texel.
#[test]
#[ignore = "needs a GPU"]
fn what_lies_under_a_roof_is_not_drawn() {
    each("what_lies_under_a_roof_is_not_drawn", |name, gpu| {
        let walk = |hidden: f32| {
            crate::trial::HIDDEN_CASTERS.set(hidden);
            let mut world = yard([1280, 720], POOL);
            world.instances.push(instance(yard::BOX, Vec3::new(0.0, 9.0, -4.0), Quat::IDENTITY, Vec3::new(60.0, 0.3, 60.0)));
            let mut rig = Rig::new(name, gpu.clone(), &meshes(), world);
            (0..2).for_each(|_| rig.draw());
            let mut pairs = 0;
            for step in 1..=24 {
                let along = step as f32 * 0.5;
                rig.world.views[0] = looking(Vec3::new(1.0, 6.0 - along * 0.3, 15.0 - along), Vec3::new(0.0, 0.5, -4.0), [1280, 720], POOL);
                rig.draw();
                pairs += rig.pairs();
            }
            (pairs, rig.pages())
        };
        let ((all, right), (left, kept)) = (walk(0.0), walk(1.0));
        crate::trial::HIDDEN_CASTERS.set(0.0);
        println!("{name}: {all} pairs of a cluster and a page, {left} without those under the roof");
        assert!(same_but_for_rounding(&kept, &right), "{name}");
        // Many clusters lie at the edge of the roof or in pages that see past it.
        assert!(left * 5 < all * 4, "{name}: {left} of {all}");
    });
}

/// Only the part of the picture that a lamp can reach is asked for its shadow at once.
#[test]
fn a_lamp_that_moves_is_looked_for_where_it_shines() {
    let camera = crate::Camera { position: Vec3::new(3.0, 1.0, 5.0), projection: crate::Projection3D::Perspective { fov: 60.0 }, near: 0.1, ..Default::default() };
    let groups = |lamps: &[(Vec3, f32)]| near_groups(&camera, [1920, 1080], lamps);
    let ahead = |right: f32, far: f32| camera.position + camera.rotation * Vec3::new(right, 0.0, -far);
    assert_eq!(groups(&[]), [[0; 2]; 2]);
    let [first, count] = groups(&[(ahead(0.0, 20.0), 1.0)]);
    // 1 m at 19 m is 49 pixels, which the middle of the picture has to each side.
    assert_eq!((first, count), ([56, 30], [8, 7]));
    assert_eq!(groups(&[(ahead(0.0, 1.0), 4.0)]), [[0; 2], [120, 68]], "the camera is where it shines");
    assert_eq!(groups(&[(ahead(90.0, 20.0), 1.0)])[1][0], 0, "beside the picture");
    let [first, count] = groups(&[(ahead(-5.0, 20.0), 1.0), (ahead(5.0, 20.0), 1.0)]);
    assert!(first[0] < 48 && first[0] + count[0] > 72, "both of two lamps");
}

/// A first-person player mesh set to `INSTANCE_SHADOW_ONLY` from the start never appears in the
/// camera, reflections, or light probes, streams its fine detail through the shadow pass alone,
/// and casts the same shadow on the floor as the drawn mesh on both DX12 and Vulkan.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn first_person_player_casts_a_shadow() {
    crate::raster::hardware::rig::Rig::each(module_path!(), "first_person_player_casts_a_shadow", |rig| {
        let rig = &rig;
        let mut body = with_raster::column();
        for p in &mut body.positions {
            let fold = 1.0 + 0.04 * (40.0 * p.z.atan2(p.x)).sin() * (40.0 * p.y).sin();
            (p.x, p.z) = (p.x * fold, p.z * fold);
        }
        let cooked_body = cook(&body);
        assert!(cooked_body.pages.len() > 1, "figure mesh must have multiple streaming pages");
        let bones = cooked_body.rig.clone().expect("rigged figure");
        let turn = Quat::from_rotation_z(0.35);
        let bone_records = with_raster::records(&bones, &with_raster::bent(&bones, turn, 1.0), 1);

        let floor_mesh = primitives::cuboid(Vec3::ONE);
        let matte = GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], roughness: 1.0, metallic: 0.0, ..Default::default() };
        let mirror = GpuMaterial { base_color: [0.95, 0.95, 0.95, 1.0], roughness: 0.04, metallic: 1.0, ..Default::default() };
        let red_glow = GpuMaterial {
            base_color: [1.0, 0.0, 0.0, 1.0],
            emissive: [200.0, 0.0, 0.0],
            roughness: 1.0,
            metallic: 0.0,
            ..Default::default()
        };
        let sun_dir = Vec3::new(0.45, -0.65, -0.61).normalize();
        let size = [640, 360];
        let pool = [4096, 4096];

        let build = |eye: Vec3, to: Vec3, figure_flags: u32, with_figure: bool| {
            let mut view = looking(eye, to, size, pool);
            view.settings.gtao = false;
            view.settings.reflections = false;
            view.settings.gi = GiMode::Off;
            let mut stage = Stage::new(rig, view);
            let block = stage.cook(&floor_mesh);
            let fig_handle = stage.world.meshes.len() as u32;
            stage.world.meshes.push((crate::MeshHandle(fig_handle), Arc::new(cooked_body.clone())));
            // Large floor at y = 0.
            stage.place(block, Vec3::new(0.0, -0.25, 0.0), Quat::IDENTITY, Vec3::new(30.0, 0.5, 30.0), matte);
            let fig_index = stage.world.instances.len();
            if with_figure {
                let slot = stage.world.materials.len() as u32;
                stage.world.materials.push(red_glow);
                stage.world.instance_materials.push(slot);
                let (world, max_scale) = crate::view::instance_rows(Vec3::new(0.0, 0.9, 0.0), Quat::IDENTITY, Vec3::splat(0.45));
                stage.world.instances.push(GpuInstance {
                    world,
                    prev_world: world,
                    mesh: fig_handle,
                    material_base: slot,
                    flags: figure_flags,
                    max_scale,
                    pose: (fig_index + 1) as u32,
                    ..bytemuck::Zeroable::zeroed()
                });
                stage.world.instances.extend_from_slice(&bone_records);
            }
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_dir.into(),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [1000.0; 3],
                ambient: [0.0; 3],
                sky_intensity: 0.0,
                gi_intensity: 0.0,
                gi_mode: GiMode::Off as u32,
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            (stage, fig_index as u32, block)
        };

        let figure_pixels = |stage: &Stage, fig_index: u32| -> usize {
            let visible: Vec<GpuVisibleCluster> = stage.buffer(rig, &stage.scene.visible_clusters);
            let ids: Vec<[u32; 2]> = rig.gpu.read_texture(&stage.targets.visibility.texture, 0);
            ids.iter().filter(|id| id[0] != 0 && visible[id[0] as usize - 1].instance == fig_index).count()
        };

        // 1. Fresh start with `INSTANCE_SHADOW_ONLY`, viewed from the player's own eyes looking
        // through their body toward the floor shadow ahead.
        let (mut fp, fig_index, _) = build(Vec3::new(0.0, 1.55, 0.0), Vec3::new(0.75, 0.0, -1.05), INSTANCE_SHADOW_ONLY, true);
        fp.settle(rig);
        let fp_shot = fp.shoot(rig);
        assert_eq!(figure_pixels(&fp, fig_index), 0, "{}: shadow-only figure appeared in eye view", rig.name);
        let fp_dark = fp_shot.hdr.iter().filter(|c| c.max_element() < 1.0).count();
        let fp_lit = fp_shot.hdr.iter().filter(|c| c.max_element() > 50.0).count();
        assert!(fp_dark > 500 && fp_lit > 500, "{}: expected floor shadow from eye view (dark={fp_dark}, lit={fp_lit})", rig.name);

        // 2. Compare the floor shadow of the fresh shadow-only figure against the drawn figure
        // from a camera that sees the floor shadow without seeing the figure itself.
        let cam_pos = Vec3::new(0.63, 0.84, -0.66);
        let cam_to = Vec3::new(0.53, 0.0, -1.31);
        let (mut so_stage, so_fig, _) = build(cam_pos, cam_to, INSTANCE_SHADOW_ONLY, true);
        so_stage.settle(rig);
        let so_shot = so_stage.shoot(rig);
        assert_eq!(figure_pixels(&so_stage, so_fig), 0, "{}: shadow-only figure visible in floor camera", rig.name);

        let (mut drawn_stage, drawn_fig, _) = build(cam_pos, cam_to, INSTANCE_VISIBLE, true);
        drawn_stage.settle(rig);
        let drawn_shot = drawn_stage.shoot(rig);
        assert_eq!(figure_pixels(&drawn_stage, drawn_fig), 0, "{}: floor camera should not see the drawn figure", rig.name);

        let (mut dark, mut lit, mut mismatches) = (0usize, 0usize, 0usize);
        for (a, b) in so_shot.hdr.iter().zip(&drawn_shot.hdr) {
            let (la, lb) = (a.max_element(), b.max_element());
            if la < 1.0 && lb < 1.0 {
                dark += 1;
            } else if la > 50.0 && lb > 50.0 {
                lit += 1;
            } else if (la - lb).abs() > 20.0 {
                mismatches += 1;
            }
        }
        println!("{}: floor shadow comparison dark={dark} lit={lit} mismatches={mismatches}", rig.name);
        assert!(dark > 1_000 && lit > 1_000, "{}: dark={dark} lit={lit}", rig.name);
        assert!(mismatches <= 5, "{}: shadow-only floor shadow differed from drawn ({mismatches} pixels)", rig.name);

        // 3. Verify shadow-only meshes (both posed and static) do not appear in reflections or light probes.
        let probe_scene = |figure_flags: u32, with_figure: bool, eye: Vec3| {
            let (mut stage, _, block) = build(eye, Vec3::new(0.0, 1.0, -2.5), figure_flags, with_figure);
            // Enclose with walls and a mirror wall at z = -2.5 facing +Z.
            stage.place(block, Vec3::new(0.0, 1.5, -2.5), Quat::IDENTITY, Vec3::new(6.0, 3.0, 0.2), mirror);
            stage.place(block, Vec3::new(0.0, 3.1, 0.0), Quat::IDENTITY, Vec3::new(6.0, 0.2, 6.0), matte);
            stage.place(block, Vec3::new(-3.0, 1.5, 0.0), Quat::IDENTITY, Vec3::new(0.2, 3.0, 6.0), matte);
            stage.place(block, Vec3::new(3.0, 1.5, 0.0), Quat::IDENTITY, Vec3::new(0.2, 3.0, 6.0), matte);
            stage.place(block, Vec3::new(0.0, 1.5, 3.0), Quat::IDENTITY, Vec3::new(6.0, 3.0, 0.2), matte);
            if with_figure {
                // Also add a static (pose == 0) bright red shadow-only prop beside the figure.
                let mut prop = stage.world.instances.len();
                stage.place(block, Vec3::new(0.9, 1.0, -0.3), Quat::IDENTITY, Vec3::splat(0.5), red_glow);
                stage.world.instances[prop].flags = figure_flags;
                let _ = &mut prop;
            }
            // No sun or ambient: only the red emissive meshes could illuminate probes or show in the mirror.
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_dir.into(),
                sun_color: [0.0; 3],
                ambient: [0.0; 3],
                sky_intensity: 0.0,
                gi_intensity: 1.0,
                gi_mode: GiMode::Probes as u32,
                flags: 0,
                ..Default::default()
            };
            stage.world.views[0].settings.gi = GiMode::Probes;
            stage.world.views[0].settings.reflections = true;
            stage.world.light_probes.push(crate::gi::tests::volume(Vec3::new(-2.8, 0.1, -2.3), Vec3::new(2.8, 2.8, 2.8)));
            stage.world.probes.push(crate::ReflectionProbe {
                entity: 9,
                position: Vec3::new(0.0, 1.5, 0.0),
                rotation: Quat::IDENTITY,
                half_extent: Vec3::new(3.0, 1.6, 3.0),
                blend: 0.1,
                priority: 0,
                always: false,
            });
            stage.settle(rig);
            crate::gi::tests::bake(rig, &mut stage);
            crate::gi::tests::run(rig, &mut stage, 40);
            stage.shoot(rig).hdr.iter().map(|c| c.x).fold(0.0f32, f32::max)
        };
        let eye = Vec3::new(0.0, 1.55, 0.0);
        let red_shadow_only = probe_scene(INSTANCE_SHADOW_ONLY, true, eye);
        let red_empty = probe_scene(0, false, eye);
        let red_drawn = probe_scene(INSTANCE_VISIBLE, true, Vec3::new(0.0, 1.2, 1.8));
        println!("{}: mirror/probe max red shadow_only={red_shadow_only:.4} empty={red_empty:.4} drawn={red_drawn:.4}", rig.name);
        assert!(red_drawn > 1.0, "{}: drawn emissive figure should appear in mirror/probes ({red_drawn})", rig.name);
        assert!(
            (red_shadow_only - red_empty).abs() < 1e-2,
            "{}: shadow-only leaked into reflections or light probes (shadow_only={red_shadow_only}, empty={red_empty})",
            rig.name
        );
    });
}

/// Hidden instances (with flags (0, 0)) never cast shadows, whether their original component had
/// `cast_shadows` false or true, while `INSTANCE_SHADOW_ONLY` casts a shadow and
/// `INSTANCE_VISIBLE | INSTANCE_NO_SHADOW` does not.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hidden_instances_never_cast_shadows() {
    crate::raster::hardware::rig::Rig::each(module_path!(), "hidden_instances_never_cast_shadows", |rig| {
        let rig = &rig;
        let cube = primitives::cuboid(Vec3::ONE);
        let matte = GpuMaterial { base_color: [0.8, 0.8, 0.8, 1.0], roughness: 1.0, metallic: 0.0, ..Default::default() };
        let run_case = |caster_flags: u32| {
            let mut view = looking(Vec3::new(0.0, 5.0, 4.0), Vec3::new(0.0, 0.0, 0.0), [320, 180], [2048, 2048]);
            view.settings.gtao = false;
            view.settings.reflections = false;
            view.settings.gi = GiMode::Off;
            let mut stage = Stage::new(rig, view);
            let block = stage.cook(&cube);
            // Beyond the edges of the view, as the background is black like a shadow.
            stage.place(block, Vec3::new(0.0, -0.25, 0.0), Quat::IDENTITY, Vec3::new(60.0, 0.5, 60.0), matte);
            let caster = stage.world.instances.len();
            stage.place(block, Vec3::new(0.0, 3.0, 0.0), Quat::IDENTITY, Vec3::new(3.0, 0.5, 3.0), matte);
            stage.world.instances[caster].flags = caster_flags;
            stage.world.environment = GpuEnvironment {
                sun_direction: Vec3::new(0.0, -1.0, -0.05).normalize().into(),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [1000.0; 3],
                ambient: [0.0; 3],
                sky_intensity: 0.0,
                gi_intensity: 0.0,
                gi_mode: GiMode::Off as u32,
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            stage.settle(rig);
            stage.shoot(rig).hdr.iter().filter(|c| c.max_element() < 1.0).count()
        };
        assert_eq!(run_case(0), 0, "{}: hidden (0, 0) must cast no shadow", rig.name);
        assert_eq!(run_case(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW), 0, "{}: no-shadow must cast no shadow", rig.name);
        assert!(run_case(INSTANCE_SHADOW_ONLY) > 1_000, "{}: shadow-only must cast a shadow", rig.name);
    });
}
