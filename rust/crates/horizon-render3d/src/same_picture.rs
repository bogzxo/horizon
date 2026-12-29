//! The whole renderer draws a room with some of everything, in each way that a switch of `trial.rs` offers and after changes in a
//! scene that goes on. All of these pictures have to be the one that the usual way draws from the start.

use std::sync::Arc;
use std::time::Instant;

use glam::{Quat, Vec3};
use horizon_graphics::pipeline_store::compiled;
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::{RasterClass, primitives};

use crate::light::tests::{Stage, gi_view, lamp, looking, set_scene, sun_from, three_lights};
use crate::raster::hardware::rig::Rig;
use crate::{GiMode, GpuLayer, GpuLayers, InlineJobs, Render3D, RenderWorld3D};

const SIZE: [u32; 2] = [640, 360];
/// The antialiasing counts up to 40 frames.
pub const FRAMES: u32 = 48;

/// A stone room with metal, varnish, a rock, a leaf and two panes, one of them rough, under a sun, a fog and more lamps than a tile
/// has pixels to ask for each. `glass` and `leaf` say whether those are there.
pub fn room(rig: &Rig, leaf: bool, glass: bool) -> RenderWorld3D {
    let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
    let mut stage = Stage::new(rig, gi_view(SIZE, eye, GiMode::Off));
    set_scene(&mut stage);
    let mut thin = primitives::plane(1.5, 4);
    thin.slots[0].raster = RasterClass::Masked;
    let (thin, block) = (stage.cook(&thin), stage.cook(&primitives::cuboid(Vec3::ONE)));
    if leaf {
        let green = GpuMaterial {
            base_color: [0.2, 0.5, 0.1, 1.0],
            roughness: 1.0,
            shader_class: CLASS_FOLIAGE,
            flags: MATERIAL_TWO_SIDED,
            reserved: [0.6, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        stage.place(thin, Vec3::new(2.6, 1.6, 0.0), Quat::from_rotation_x(0.6), Vec3::ONE, green);
    }
    if glass {
        for (at, roughness) in [(Vec3::new(-2.4, 1.0, 0.4), 0.0), (Vec3::new(-0.6, 0.8, 1.2), 0.5)] {
            let pane = GpuMaterial { shader_class: CLASS_GLASS, base_color: [0.6, 0.9, 0.8, 1.0], opacity: 0.2, roughness, ior: 1.5, ..Default::default() };
            stage.place(block, at, Quat::from_rotation_y(0.3), Vec3::new(1.4, 1.6, 0.05), pane);
            stage.world.instances.last_mut().unwrap().flags |= crate::glass::instance_flags([&pane]);
        }
    }
    let mut world = stage.world;
    let spread = |i: u32, by: f32| (i as f32 * by).fract();
    let small = |i: u32| {
        let at = Vec3::new(spread(i, 0.819) * 12.0 - 6.0, spread(i, 0.671) * 3.0 + 0.4, spread(i, 0.549) * 9.0 - 6.0);
        lamp(at, Vec3::new(1.0, 0.7, 0.3 + spread(i, 0.31) * 0.7) * 60.0, 1.5 + spread(i, 0.23) * 3.0)
    };
    world.lights = three_lights(400.0).into_iter().chain((0..36).map(small)).collect();
    world.lights.iter_mut().for_each(|light| light.shadow = 1);
    world.light_ids = (1..=world.lights.len() as u64).collect();
    world.environment = GpuEnvironment {
        sun_direction: sun_from(35.0, 60.0),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [100.0, 90.0, 70.0],
        ambient: [20.0, 25.0, 35.0],
        fog_density: 0.01,
        flags: SUN_SHADOWS,
        ..Default::default()
    };
    world.material_versions = [1; 2];
    let settings = &mut world.views[0].settings;
    (settings.gtao, settings.reflections, settings.auto_exposure) = (true, true, false);
    // The usual 15 is a day outside. Under this small sun all of the room was black, and black pictures are always the same.
    settings.exposure_ev100 = 7.0;
    world
}

/// The renderer of a game with its picture.
pub struct Shown {
    pub render: Render3D,
    layers: GpuLayers,
    pub world: RenderWorld3D,
}

impl Shown {
    pub fn new(rig: &Rig, world: RenderWorld3D) -> Self {
        let mut render = Render3D::new(&rig.device, rig.gpu.caps, Arc::new(InlineJobs));
        render.make(&world, true);
        Self { render, layers: GpuLayers::default(), world }
    }

    pub fn draw(&mut self, rig: &Rig, frames: u32) {
        for _ in 0..frames {
            self.world.epoch += 1;
            let mut encoder = rig.device.encoder("a room");
            self.render.prepare(&self.world);
            self.render.encode(&mut encoder, &self.world, &mut self.layers);
            rig.device.submit(encoder);
            rig.device.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            self.world.meshes.clear();
        }
    }

    /// What it shows once all of it is there. After a few frames a page of a mesh may still be on its way.
    pub fn picture(&self, rig: &Rig) -> Vec<[i32; 3]> {
        assert_eq!(self.render.stats().pages_missing, 0);
        let view = self.layers.get(GpuLayer(0)).unwrap();
        let texels = rig.read(rig.device.encoder("read back"), &[(view.texture(), wgpu::TextureAspect::All, 1)]).remove(0);
        texels.into_iter().map(|texel| [0, 10, 20].map(|at| (texel >> at & 1023) as i32)).collect()
    }
}

/// The mean difference in steps of 255, and the per cent of pixels with more than 2 of them.
pub fn apart(a: &[[i32; 3]], b: &[[i32; 3]]) -> [f32; 2] {
    let steps = || a.iter().zip(b).map(|(a, b)| (0..3).map(|at| (a[at] - b[at]).abs()).max().unwrap() as f32 * 255.0 / 1023.0);
    [steps().sum::<f32>() / a.len() as f32, steps().filter(|step| *step > 2.0).count() as f32 * 100.0 / a.len() as f32]
}

/// Two pictures of one setting are 0.004 of 255 apart too, so nothing is held to less than this.
const SAME: [f32; 2] = [0.02, 0.05];
/// Ways in which some pixels go on with what was found a few frames ago, each with the way that it is compared with.
const TURNS: [(&str, &str); 6] = [
    ("sort_tiles=1", "sort_tiles=1,shadow_turns=1"),
    ("sort_tiles=1", "sort_tiles=1,shadow_turns=2"),
    ("sort_tiles=1", "sort_tiles=1,light_turns=1"),
    ("sort_tiles=1", "sort_tiles=1,light_turns=2"),
    ("", "reflect_turns=2"),
    ("", "reflect_turns=4"),
];

/// While the camera turns and goes on, a ball flies past the lamps, a lamp wanders and another one goes out, no picture shows that some
/// pixels go on with older bits, light or reflections. Pictures at the same moment are compared, and again some frames after all of it
/// has stopped. The way without turns is drawn twice, so that what two of its runs differ by isn't taken for a mistake of the other.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn nothing_that_moves_drags_older_light_behind_it() {
    const MOVES: u32 = 24;
    Rig::each(module_path!(), "nothing_that_moves_drags_older_light_behind_it", |rig| {
        let film = |way: &str| {
            crate::trial::set(way).unwrap();
            let mut shown = Shown::new(&rig, room(&rig, true, true));
            shown.draw(&rig, FRAMES);
            let start = shown.world.instances[0].world;
            let mut pictures = vec![];
            for step in 1..=MOVES {
                let part = step as f32 / MOVES as f32;
                let eye = Vec3::new(1.0 + 0.4 * part, 2.4, 6.5 - 0.5 * part);
                shown.world.views[0].camera = looking(eye, Vec3::new(1.2 * part, 1.0, -2.0));
                let ball = &mut shown.world.instances[0];
                (ball.prev_world, ball.world) = (ball.world, start);
                ball.world[0][3] += 1.5 * part;
                shown.world.moved = vec![0..1];
                shown.world.lights[1].position[0] += 0.02;
                if step == MOVES / 2 {
                    shown.world.lights[2].color = [0.0; 3];
                }
                shown.draw(&rig, 1);
                if step % 6 == 0 {
                    pictures.push(shown.picture(&rig));
                }
            }
            // It has come to rest.
            shown.world.instances[0].prev_world = shown.world.instances[0].world;
            shown.draw(&rig, 1);
            shown.world.moved.clear();
            shown.draw(&rig, FRAMES);
            pictures.push(shown.picture(&rig));
            pictures
        };
        let mut wrong = vec![];
        for (without, with) in TURNS {
            let [usual, again, turns] = [without, without, with].map(film);
            assert!(apart(&usual[0], &usual[3])[1] > 5.0, "nothing moves");
            for (at, picture) in usual.iter().enumerate() {
                let [same, off] = [&again[at], &turns[at]].map(|other| apart(picture, other));
                println!("{}: {with}, picture {at}: {off:?}, and {same:?} between two runs without", rig.name);
                // A mean of a tenth of a step, and one pixel in two hundred, on top of what two runs differ by.
                if off[0] > same[0] + 0.1 || off[1] > same[1] + 0.5 {
                    wrong.push((with, at));
                }
            }
        }
        crate::trial::set("").unwrap();
        assert!(wrong.is_empty(), "older light shows with {wrong:?}");
    });
}

/// The map of `show_turns` is green where lamps wait in a room that stands still, and nowhere while all lamps move. Without turns it
/// has no green at all.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_map_shows_which_tiles_wait() {
    Rig::each(module_path!(), "the_map_shows_which_tiles_wait", |rig| {
        // How much of the picture is green, in per cent.
        let green = |picture: &[[i32; 3]]| picture.iter().filter(|[red, green, _]| green - red > 20).count() as f32 * 100.0 / picture.len() as f32;
        let map = |way: &str, moves: bool| {
            crate::trial::set(way).unwrap();
            let mut shown = Shown::new(&rig, room(&rig, true, true));
            shown.draw(&rig, FRAMES);
            if moves {
                shown.world.lights.iter_mut().for_each(|light| light.position[0] += 0.02);
                shown.draw(&rig, 1);
            }
            green(&shown.picture(&rig))
        };
        let shadows = map("sort_tiles=1,shadow_turns=1,show_turns=1", false);
        let moving = map("sort_tiles=1,shadow_turns=1,show_turns=1", true);
        let none = map("sort_tiles=1,show_turns=1", false);
        let light = map("sort_tiles=1,light_turns=2,show_turns=2", false);
        let rays = map("reflect_turns=2,show_turns=3", false);
        crate::trial::set("").unwrap();
        println!("{}: {shadows} % wait, {moving} % with lamps that move, light {light} %, reflections {rays} %", rig.name);
        assert!(shadows > 20.0, "only {shadows} % wait");
        assert_eq!((moving, none), (0.0, 0.0));
        assert!(light > 20.0, "the light of only {light} % waits");
    });
}

/// One test for each way, because every one of them makes a renderer with shaders of its own, and all of them together take minutes.
mod every_way_draws_the_picture_of_the_usual_one {
    use super::*;

    fn compare(test: &str, way: &str, most: [f32; 2]) {
        Rig::each(module_path!(), test, |rig| {
            let shoot = |way: &str| {
                crate::trial::set(way).unwrap();
                let mut shown = Shown::new(&rig, room(&rig, true, true));
                shown.draw(&rig, FRAMES);
                shown.picture(&rig)
            };
            let usual = shoot("");
            let bright = usual.iter().filter(|pixel| pixel[1] > 100).count();
            assert!(bright > usual.len() / 2, "{bright} pixels of {} are lit", usual.len());
            let (begun, before) = (Instant::now(), compiled());
            let [mean, many] = apart(&usual, &shoot(way));
            let (took, made) = (begun.elapsed().as_secs_f32(), compiled() - before);
            crate::trial::set("").unwrap();
            println!("{}: {way}: {mean:.3} of 255 in the mean, {many:.3} % of the pixels by more than 2, {took:.1} s and {made} pipelines", rig.name);
            assert!(mean <= most[0] && many <= most[1], "another picture with {way}");
        });
    }

    macro_rules! ways {
        ($($name:ident: $way:literal, $most:expr;)*) => {$(
            #[test]
            #[ignore = "needs a GPU with mesh shaders"]
            fn $name() {
                compare(stringify!($name), $way, $most);
            }
        )*};
    }

    // Those with `SAME` only do less for the same picture. The others leave something out, and the limits are how much of it nobody
    // sees.
    ways! {
        nothing_changed: "", SAME;
        few_passes_0: "few_passes=0", SAME;
        close_apart_0: "close_apart=0", SAME;
        close_apart_0_and_few_passes_0: "close_apart=0,few_passes=0", SAME;
        hand_early_0: "hand_early=0", SAME;
        few_passes_0_and_hand_early_0: "few_passes=0,hand_early=0", SAME;
        left_tiles_1: "left_tiles=1", SAME;
        left_tiles_2: "left_tiles=2", SAME;
        known_lists_0: "known_lists=0", SAME;
        glass_seen_0: "glass_seen=0", SAME;
        lamp_places_0: "lamp_places=0", SAME;
        small_pages_1: "small_pages=1", SAME;
        near_marks_1: "near_marks=1", SAME;
        plain_tiles_1: "plain_tiles=1", SAME;
        counted_1: "counted=1", SAME;
        bits_apart_1: "bits_apart=1", SAME;
        bits_apart_2: "bits_apart=2", SAME;
        sort_tiles_1: "sort_tiles=1", SAME;
        sort_tiles_2: "sort_tiles=2", SAME;
        short_ask_1: "short_ask=1", SAME;
        short_ask_1_and_sort_tiles_1: "short_ask=1,sort_tiles=1", SAME;
        sort_tiles_1_and_shadow_turns_1: "sort_tiles=1,shadow_turns=1", [0.03, 0.1];
        sort_tiles_1_and_shadow_turns_2: "sort_tiles=1,shadow_turns=2", [0.1, 0.5];
        sort_tiles_1_and_light_turns_1: "sort_tiles=1,light_turns=1", [0.03, 0.1];
        sort_tiles_1_and_light_turns_2: "sort_tiles=1,light_turns=2", [0.1, 0.5];
        reflect_turns_2: "reflect_turns=2", [0.1, 0.5];
        reflect_turns_4: "reflect_turns=4", [0.1, 0.5];
        filter_places_1: "filter_places=1", SAME;
        uniform_views_0: "uniform_views=0", SAME;
        uniform_views_1: "uniform_views=1", SAME;
        uniform_views_2: "uniform_views=2", SAME;
        discard_others_1: "discard_others=1", SAME;
        one_pane_0: "one_pane=0", SAME;
        quick_lamps_1: "quick_lamps=1", [0.03, 0.1];
        hidden_casters_1: "hidden_casters=1", SAME;
        hidden_sun_1: "hidden_sun=1", SAME;
        hidden_sun_1_and_bits_apart_2: "hidden_sun=1,bits_apart=2", SAME;
        shared_masks_0: "shared_masks=0", SAME;
        classify_moves_0: "classify_moves=0", SAME;
        classify_moves_0_and_plain_tiles_1: "classify_moves=0,plain_tiles=1", SAME;
        chains_by_turns_0: "chains_by_turns=0", SAME;
        short_pairs_1: "short_pairs=1", SAME;
        inside_pairs_1: "inside_pairs=1", SAME;
        inside_pairs_1_and_short_pairs_1: "inside_pairs=1,short_pairs=1", SAME;
        far_offset_1: "far_offset=1", [0.1, 0.5];
        tile_away_0: "tile_away=0", [0.1, 0.5];
        leaf_bits_1: "leaf_bits=1", [0.1, 0.5];
        leaf_lamps_0: "leaf_lamps=0", [0.1, 0.5];
        sun_tiles_1: "sun_tiles=1", [0.1, 0.5];
        sun_tiles_2: "sun_tiles=2", [0.1, 0.5];
        sun_once_1: "sun_once=1", [0.03, 0.1];
        gtao_once_1: "gtao_once=1", [0.3, 1.0];
        gtao_open_1: "gtao_open=1", [0.5, 3.0];
        rough_half_1: "rough_half=1", [0.5, 3.0];
        walk_frames_8_and_sharp_past_1: "walk_frames=8,sharp_past=1", [0.3, 2.0];
        // What is usual on Vulkan, and what is on DX12.
        bits_apart_0_and_uniform_views_3_and_filter_places_0: "bits_apart=0,uniform_views=3,filter_places=0", SAME;
        bits_apart_2_and_uniform_views_3_and_filter_places_1: "bits_apart=2,uniform_views=3,filter_places=1", SAME;
        // The ways to read shadows that take the least time are meant to be used together.
        bits_apart_2_and_uniform_views_3_and_filter_places_1_and_sun_once_1: "bits_apart=2,uniform_views=3,filter_places=1,sun_once=1", [0.03, 0.1];
        sort_tiles_1_and_filter_places_1_and_sun_once_1_and_discard_others_1: "sort_tiles=1,filter_places=1,sun_once=1,discard_others=1", [0.03, 0.1];
    }
}

/// A world with more lamps than there is room for, and with more shadows of them. The renderer picks the lamps before it fills the
/// buffer, and lamps for whose shadows no view is left have none. So a uniform buffer, which can't be larger, has the same in it as the
/// storage buffer.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn more_lamps_than_fit_are_the_same_in_both_kinds_of_buffers() {
    Rig::each(module_path!(), "more_lamps_than_fit_are_the_same_in_both_kinds_of_buffers", |rig| {
        let shoot = |way: &str| {
            crate::trial::set(way).unwrap();
            let mut world = room(&rig, false, false);
            // Weak ones in front of the others, or the room would only be white.
            let weak = |i: u32| {
                let spread = |by: f32| (i as f32 * by).fract();
                let at = Vec3::new(spread(0.819) * 12.0 - 6.0, spread(0.671) * 3.0 + 0.4, spread(0.549) * 9.0 - 6.0);
                GpuLight { shadow: 1, ..lamp(at, Vec3::new(1.0, 0.8, 0.6), 1.0 + spread(0.23)) }
            };
            world.lights = (0..1_100).map(weak).chain(world.lights).collect();
            assert!(world.lights.len() > crate::resources::MAX_LIGHTS as usize);
            world.light_ids = (1..=world.lights.len() as u64).collect();
            let mut shown = Shown::new(&rig, world);
            shown.draw(&rig, FRAMES);
            shown.picture(&rig)
        };
        let [stored, again, uniform] = ["uniform_views=0", "uniform_views=0", "uniform_views=3"].map(shoot);
        crate::trial::set("").unwrap();
        let bright = stored.iter().filter(|pixel| pixel[1] > 100 && pixel[1] < 1_000).count();
        assert!(bright > stored.len() / 4, "only {bright} pixels of {} are neither dark nor white", stored.len());
        let [twice, other] = [&again, &uniform].map(|picture| apart(&stored, picture));
        println!("{}: {twice:?} between two pictures with storage buffers, {other:?} with uniform ones", rig.name);
        assert!(other[0] <= SAME[0] && other[1] <= SAME[1]);
    });
}

/// A hundred bushes, each with pages of its own, are drawn with half the room that they and their shadows take when there is
/// plenty. Then everything is a little coarser, and nothing that is asked for stays away. What stays away leaves a bush as a
/// heap of cubes.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn with_half_the_room_for_shapes_nothing_is_missing() {
    Rig::each(module_path!(), "with_half_the_room_for_shapes_nothing_is_missing", |rig| {
        let bush = crate::raster::software::tests::bush();
        let shown = |pages: u32| {
            let eye = looking(Vec3::new(0.0, 4.0, 14.0), Vec3::new(0.0, 0.5, 0.0));
            let mut stage = Stage::new(&rig, gi_view(SIZE, eye, GiMode::Off));
            let ground = stage.cook(&primitives::cuboid(Vec3::ONE));
            stage.place(ground, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(60.0, 1.0, 60.0), GpuMaterial::default());
            let mut world = stage.world;
            for i in 0..100 {
                let handle = world.meshes.len() as u32;
                world.meshes.push((crate::MeshHandle(handle), Arc::new(bush.clone())));
                let at = Vec3::new((i % 10) as f32 * 2.2 - 9.9, 1.0, (i / 10) as f32 * 2.2 - 11.0);
                let (place, max_scale) = crate::view::instance_rows(at, Quat::from_rotation_y(i as f32), Vec3::ONE);
                let first = world.instances[0];
                world.instances.push(GpuInstance { world: place, prev_world: place, mesh: handle, max_scale, ..first });
            }
            world.environment = GpuEnvironment {
                sun_direction: sun_from(35.0, 60.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0, 90.0, 70.0],
                ambient: [20.0, 25.0, 35.0],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            world.material_versions = [1; 2];
            let settings = &mut world.views[0].settings;
            (settings.auto_exposure, settings.geometry_heap_bytes) = (false, u64::from(pages) * PAGE_BYTES as u64);
            Shown::new(&rig, world)
        };
        let mut plenty = shown(4_096);
        plenty.draw(&rig, 200);
        let all = plenty.render.stats().clone();
        assert_eq!(all.pages_missing, 0);
        // With less than this the renderer takes more than it is given, see `RESERVE` in stream/mod.rs.
        assert!(all.pages_resident > 400, "{} pages are too few for this", all.pages_resident);

        let half = all.pages_resident / 2;
        let mut short = shown(half);
        let mut quiet = 0;
        let mut frames = 0;
        // One line for 40 frames, because the last one alone doesn't tell a heap that is too small from an error that goes to and
        // fro.
        let mut most = 0;
        while quiet < 120 {
            short.draw(&rig, 1);
            frames += 1;
            let now = short.render.stats();
            most = most.max(now.pages_missing);
            if frames % 40 == 0 {
                let [missing, there, error] = [now.pages_missing as f32, now.pages_resident as f32, now.error_px];
                println!("{}: frame {frames}: {missing} missing, at most {most}, {there} there, {error:.2} pixels", rig.name);
                most = 0;
            }
            quiet = if now.pages_missing == 0 && frames > 60 { quiet + 1 } else { 0 };
            assert!(frames < 2_000, "{}: {} pages of {half} are still missing", rig.name, now.pages_missing);
        }
        let now = short.render.stats();
        println!(
            "{}: {} pages with {} pixels, and with room for {half} there are {} with {} after {frames} frames",
            rig.name, all.pages_resident, all.error_px, now.pages_resident, now.error_px
        );
        // Not coarser than it has to be.
        assert!(now.pages_resident * 2 > half && now.error_px < all.error_px * 8.0);
    });
}

/// Four hundred bushes from a hill, with far too small a budget and without one. They may be a little coarser, but no shape may turn
/// into loose cubes for it. Up to a pixel error of 64, as it once was, does that.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn too_small_a_budget_leaves_plants_whole() {
    Rig::each(module_path!(), "too_small_a_budget_leaves_plants_whole", |rig| {
        let bush = Arc::new(crate::raster::software::tests::bush());
        let shoot = |budget: u32, ways: &str| {
            crate::trial::set(ways).unwrap();
            let eye = looking(Vec3::new(0.0, 7.0, 22.0), Vec3::new(0.0, 0.5, 0.0));
            let mut stage = Stage::new(&rig, gi_view(SIZE, eye, GiMode::Off));
            let ground = stage.cook(&primitives::cuboid(Vec3::ONE));
            stage.place(ground, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(90.0, 1.0, 90.0), GpuMaterial::default());
            let mut world = stage.world;
            let handle = world.meshes.len() as u32;
            world.meshes.push((crate::MeshHandle(handle), bush.clone()));
            for i in 0..400 {
                let at = Vec3::new((i % 20) as f32 * 2.6 - 24.7, 1.0, (i / 20) as f32 * 2.6 - 38.0);
                let (place, max_scale) = crate::view::instance_rows(at, Quat::from_rotation_y(i as f32), Vec3::ONE);
                let first = world.instances[0];
                world.instances.push(GpuInstance { world: place, prev_world: place, mesh: handle, max_scale, ..first });
            }
            world.environment = GpuEnvironment {
                sun_direction: sun_from(35.0, 60.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0, 90.0, 70.0],
                ambient: [20.0, 25.0, 35.0],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            world.material_versions = [1; 2];
            let settings = &mut world.views[0].settings;
            (settings.auto_exposure, settings.exposure_ev100) = (false, 7.0);
            settings.triangle_budget = budget;
            let mut shown = Shown::new(&rig, world);
            // The first picture after a cut has the same limit, wherever the camera was.
            let view = shown.world.views[0].clone();
            let far = looking(Vec3::new(0.0, 30.0, 300.0), Vec3::new(0.0, 30.0, 600.0));
            shown.world.views[0] = crate::View3D { camera: far, previous: far, ..view.clone() };
            shown.draw(&rig, 20);
            shown.world.views[0] = crate::View3D { cut: true, ..view.clone() };
            shown.draw(&rig, 1);
            let after_a_cut = shown.render.stats().error_px;
            assert!(!ways.is_empty() || after_a_cut <= 2.001, "{}: {after_a_cut} pixels right after a cut", rig.name);
            shown.world.views[0] = view;
            shown.draw(&rig, 200);
            let stats = shown.render.stats();
            let said = (stats.error_px, stats.over_budget, stats.triangles);
            // Of 8 x 8 pixels each, since every leaf lies a little elsewhere on a coarser bush.
            let picture = shown.picture(&rig);
            let [width, height] = SIZE.map(|side| side as usize / 8);
            let mean = |i: usize| {
                let places = (0..64).map(|at| (i / width * 8 + at / 8) * SIZE[0] as usize + i % width * 8 + at % 8);
                places.fold([0; 3], |sum: [i32; 3], at| std::array::from_fn(|c| sum[c] + picture[at][c])).map(|sum| sum / 64)
            };
            ((0..width * height).map(mean).collect::<Vec<_>>(), said)
        };
        let (whole, free) = shoot(0, "");
        let (small, limited) = shoot(1_000, "");
        let (cubes, broken) = shoot(1_000, "most_px=64,brick_px=64");
        crate::trial::set("").unwrap();
        let [small, cubes] = [&small, &cubes].map(|picture| apart(&whole, picture));
        println!("{}: {small:?} with a budget, {limited:?}, {cubes:?} with one that has no limit, {broken:?}, without a budget {free:?}", rig.name);
        assert!(limited.0 <= 2.001 && limited.1 && !free.1, "{limited:?}");
        assert!(broken.0 > 8.0, "the budget isn't too small: {broken:?}");
        assert!(small[0] * 2.0 < cubes[0] && small[0] < 6.0, "{small:?} against {cubes:?}");
    });
}

/// Glass, leaves and other materials that come while a scene goes on, against a scene that had them from the start: passes and
/// images that were left out are there then, and the lists of the materials are the new ones.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_comes_later_is_drawn_like_what_was_there() {
    Rig::each(module_path!(), "what_comes_later_is_drawn_like_what_was_there", |rig| {
        let from_the_start = |world: RenderWorld3D| {
            let mut shown = Shown::new(&rig, world);
            shown.draw(&rig, FRAMES);
            shown.picture(&rig)
        };
        let near = |what: &str, a: &[[i32; 3]], b: &[[i32; 3]]| {
            let off = apart(a, b);
            println!("{}: {what}: {:.3} of 255 in the mean, {:.3} % of the pixels by more than 2", rig.name, off[0], off[1]);
            (off[0] < 0.3 && off[1] < 1.0).then_some(()).ok_or(format!("{what}: {off:?}"))
        };
        let (bare, whole) = (from_the_start(room(&rig, false, false)), from_the_start(room(&rig, true, true)));
        assert!(whole.iter().filter(|pixel| pixel[1] > 100).count() > whole.len() / 2, "the room is dark");
        assert!(near("a room without them", &bare, &whole).is_err());

        let mut shown = Shown::new(&rig, room(&rig, false, false));
        shown.draw(&rig, 8);
        let mut full = room(&rig, true, true);
        let count = shown.world.instances.len() as u32;
        shown.world.moved = vec![count..full.instances.len() as u32];
        shown.world.instances = std::mem::take(&mut full.instances);
        (shown.world.materials, shown.world.instance_materials) = (full.materials.clone(), full.instance_materials);
        shown.world.material_versions = [2; 2];
        shown.draw(&rig, 1);
        shown.world.moved.clear();
        // What the antialiasing has from before has to fade.
        shown.draw(&rig, FRAMES * 3);
        let mut found = vec![near("a leaf and panes that came later", &shown.picture(&rig), &whole)];

        // The smooth pane gets rough, and the balls, the rock and the knot get another colour.
        let smooth = full.materials.iter().position(|one| one.shader_class == CLASS_GLASS).unwrap();
        let mut other = room(&rig, true, true);
        for materials in [&mut shown.world.materials, &mut other.materials] {
            materials[smooth].roughness = 0.5;
            materials[..4].iter_mut().for_each(|one| one.base_color = [0.1, 0.3, 1.0, 1.0]);
        }
        shown.world.material_versions = [2, 3];
        let other = from_the_start(other);
        assert!(near("other materials", &other, &whole).is_err());
        shown.draw(&rig, FRAMES * 3);
        found.push(near("materials that changed later", &shown.picture(&rig), &other));
        let wrong: Vec<_> = found.into_iter().filter_map(Result::err).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    });
}

/// A player begins its renderer before it has read the scene. If that is a landscape, its shaders are others, and passes that
/// were made before must not stay.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_landscape_that_starts_while_the_renderer_begins_has_its_own_shaders() {
    Rig::each(module_path!(), "a_landscape_that_starts_while_the_renderer_begins_has_its_own_shaders", |rig| {
        let mut render = Render3D::new(&rig.device, rig.gpu.caps, Arc::new(InlineJobs));
        render.begin();
        assert!(render.is_current());
        // The daylight of a scene may be there before anybody says that it has a landscape.
        crate::trial::streamed_canopy(true);
        assert!(!crate::trial::CANOPY_LIGHT.on());
        crate::trial::landscape(true);
        assert!(crate::trial::CANOPY_LIGHT.on());
        assert!(!render.is_current());
        render.make(&room(&rig, true, true), true);
        assert!(render.is_current());
        crate::trial::landscape(false);
    });
}
