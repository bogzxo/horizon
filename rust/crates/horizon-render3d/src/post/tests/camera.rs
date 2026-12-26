//! What an artist does to the picture, and its lens. Each effect against its formula, and that nothing is left of it at 0.

use std::sync::Arc;

use super::*;
use crate::look::{ColorTable, DirtMask, FILM_HEIGHT, Lens3D, Look3D, TableShare, focal_length_of};

const SIZE: [u32; 2] = [640, 360];

/// The scene of the evening with the exposure that the eye finds for it, but fixed, and without antialiasing. So a picture is the
/// same each time.
fn evening(rig: &Rig) -> Stage {
    let mut stage = Stage::new(rig, gi_view(SIZE, picture_camera(), GiMode::Sky));
    stage.world.views[0].settings.taa = false;
    set_scene(&mut stage);
    light_up(&mut stage, SCENES[1]);
    stage.settle(rig);
    film(rig, &mut stage, picture_camera(), Vec2::ZERO, true);
    let exposure = counted(rig, &stage).exposure;
    expose(&mut stage, exposure);
    stage
}
fn draw(rig: &Rig, stage: &mut Stage) -> Vec<Vec3> {
    film(rig, stage, picture_camera(), Vec2::ZERO, false);
    layer(rig, stage)
}
fn settings(stage: &mut Stage) -> &mut crate::Settings3D {
    &mut stage.world.views[0].settings
}

/// The same as look.wgsl does.
fn graded(look: &Look3D, light: Vec3) -> Vec3 {
    let light = light * look.gain;
    let light = light * (luma(light).max(1.0e-6) / 0.18).powf(look.contrast - 1.0);
    let light = Vec3::splat(luma(light)).lerp(light, look.saturation).max(Vec3::ZERO);
    let shown = ToneMap::Agx.apply_linear(light);
    let lifted = (look.lift + shown * (Vec3::ONE - look.lift)).clamp(Vec3::ZERO, Vec3::ONE);
    let shown = lifted.powf_each(look.gamma);
    let (mut sum, mut rest) = (Vec3::ZERO, 1.0);
    for one in look.tables.iter().flatten() {
        sum += one.table.at(shown) * one.share;
        rest -= one.share;
    }
    (sum + shown * f32::max(rest, 0.0)).clamp(Vec3::ZERO, Vec3::ONE)
}
trait PowEach {
    fn powf_each(self, gamma: Vec3) -> Vec3;
}
impl PowEach for Vec3 {
    fn powf_each(self, gamma: Vec3) -> Vec3 {
        Vec3::new(self.x.powf(1.0 / gamma.x), self.y.powf(1.0 / gamma.y), self.z.powf(1.0 / gamma.z))
    }
}

/// A look that uses everything there is, against the same steps on the CPU for each pixel, and one that only has a plain table
/// against the picture without any. The first says that the shader does what it should, the second how much the small table costs.
/// Above a saturation of 1 the weakest channel of strong colours ends at 0, and the bend there falls between two steps of the table.
/// By a calculation that is up to 8 of 255 in a channel that is dark beside two bright ones, so that look has wider limits.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_look_matches_the_cpu() {
    Rig::each(module_path!(), "a_look_matches_the_cpu", |rig| {
        let mut stage = evening(&rig);
        settings(&mut stage).bloom = false;
        let plain = draw(&rig, &mut stage);
        let exposure = counted(&rig, &stage).exposure;
        let light = resolved(&rig, &stage);
        let share = |table: ColorTable, share| Some(TableShare { table: Arc::new(table), share });
        let nothing = Look3D { tables: [share(ColorTable::plain(33), 1.0), None], ..Default::default() };
        let one = Look3D {
            lift: Vec3::new(0.02, 0.0, 0.05),
            gamma: Vec3::new(1.1, 1.0, 0.9),
            gain: Vec3::new(1.2, 1.0, 0.8),
            saturation: 0.8,
            contrast: 1.15,
            tables: [None, None],
        };
        let warm = ColorTable::made(17, |c| Vec3::new(c.x.sqrt(), c.y, c.z * c.z));
        let grey = ColorTable::made(2, |c| Vec3::splat(luma(c)));
        let both = Look3D { tables: [share(warm, 0.5), share(grey, 0.3)], ..one.clone() };
        let strong = Look3D { saturation: 1.3, ..one.clone() };
        save("look_without", &rig, SIZE, plain.iter().copied());
        let looks = [
            ("plain table", nothing, [0.6, 1.5]),
            ("numbers", one, [0.6, 2.5]),
            ("tables", both, [0.6, 2.5]),
            ("strong colours", strong, [1.0, 6.0]),
        ];
        for (name, look, most) in looks {
            settings(&mut stage).look = look.clone();
            let found = draw(&rig, &mut stage);
            let expected: Vec<Vec3> = light.iter().map(|c| graded(&look, *c * exposure)).collect();
            let [mean, all_but_one, worst] = difference(&found, &expected).map(|v| v * 255.0);
            println!("{} {name}: off by {mean:.2} of 255, {all_but_one:.2} for 999 of 1000, {worst:.2} at most", rig.name);
            save(&format!("look_{}", name.replace(' ', "_")), &rig, SIZE, found.iter().copied());
            // The dither alone is up to 0.4.
            assert!(mean < most[0] && all_but_one < most[1], "{name}");
        }
        // Without it the picture is the one before, to the last bit.
        settings(&mut stage).look = Look3D::default();
        assert!(draw(&rig, &mut stage) == plain);
        assert!(stage.passes.post.views[0].graded.is_none());
    });
}

/// Vignette against the fourth power of the cosine, and the fringes: none in the middle, and grey stays grey where nothing has an
/// edge.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn corners_get_darker_and_colours_part_only_at_edges() {
    Rig::each(module_path!(), "corners_get_darker_and_colours_part_only_at_edges", |rig| {
        let mut stage = evening(&rig);
        settings(&mut stage).bloom = false;
        let plain = draw(&rig, &mut stage);
        let (exposure, light) = (counted(&rig, &stage).exposure, resolved(&rig, &stage));
        let corner = Vec2::new(SIZE[0] as f32, SIZE[1] as f32).length();
        let away = |i: usize| {
            let at = Vec2::new((i % SIZE[0] as usize) as f32 + 0.5, (i / SIZE[0] as usize) as f32 + 0.5);
            (at * 2.0 - Vec2::new(SIZE[0] as f32, SIZE[1] as f32)).length() / corner
        };
        settings(&mut stage).lens = Lens3D { vignette: 1.0, ..Default::default() };
        let found = draw(&rig, &mut stage);
        let falls = |i: usize| (1.0 + 0.7 * away(i) * away(i)).powi(-2);
        let expected: Vec<Vec3> = light.iter().enumerate().map(|(i, c)| shown(*c * falls(i), exposure)).collect();
        let [mean, _, worst] = difference(&found, &expected).map(|v| v * 1023.0);
        println!("{}: with a vignette {mean:.2} of 1023 off, {worst:.2} at most", rig.name);
        assert!(worst < 2.5, "{worst}");
        save("vignette", &rig, SIZE, found.iter().copied());

        // AgX mixes some of each channel into the others, so this part has no curve.
        settings(&mut stage).lens = Lens3D::default();
        stage.world.environment.tone_map = TONE_NONE;
        let plain = draw(&rig, &mut stage);
        settings(&mut stage).lens = Lens3D { aberration: 1.0, ..Default::default() };
        let found = draw(&rig, &mut stage);
        save("aberration", &rig, SIZE, found.iter().copied());
        let off = |i: usize| (found[i] - plain[i]).abs();
        let green = (0..found.len()).map(|i| off(i).y).fold(0.0, f32::max);
        // In the middle the shift is under a hundredth of a pixel.
        let [inside, outside] = [(0.0, 0.15), (0.7, 1.0)].map(|(from, to)| {
            let places: Vec<usize> = (0..found.len()).filter(|i| (from..to).contains(&away(*i))).collect();
            places.iter().map(|i| off(*i).x.max(off(*i).z)).sum::<f32>() / places.len() as f32 * 255.0
        });
        println!("{}: red and blue change by {inside:.3} of 255 in the middle and by {outside:.3} at the edge", rig.name);
        assert!(green < 1.0e-6, "green moves by {green}");
        assert!(outside > inside * 4.0);
    });
}

/// Dirt is only seen where light hits it: with a mask that is dirty on its left half only that half changes, there no more than the
/// glow says, and without any glow nothing does.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn dirt_shows_only_where_something_glows() {
    Rig::each(module_path!(), "dirt_shows_only_where_something_glows", |rig| {
        let mut stage = evening(&rig);
        settings(&mut stage).bloom_intensity = 0.3;
        let plain = draw(&rig, &mut stage);
        let half: Vec<u8> = (0..64 * 36).map(|i| if i % 64 < 32 { 255 } else { 0 }).collect();
        let mask = crate::look::Mask(Arc::new(DirtMask::new([64, 36], half).unwrap()));
        settings(&mut stage).lens = Lens3D { dirt: 1.0, dirt_mask: Some(mask), ..Default::default() };
        let found = draw(&rig, &mut stage);
        let brighter = |from: u32, to: u32| {
            let places = (0..found.len()).filter(|i| (from..to).contains(&(*i as u32 % SIZE[0])));
            let all: Vec<f32> = places.map(|i| (found[i] - plain[i]).max_element()).collect();
            all.iter().sum::<f32>() / all.len() as f32 * 255.0
        };
        let [left, right] = [brighter(0, 310), brighter(330, SIZE[0])];
        println!("{}: brighter by {left:.3} of 255 on the dirty half and by {right:.3} on the clean one", rig.name);
        assert!(left > 0.3 && right.abs() < 0.01);
        save("dirt_without", &rig, SIZE, plain.iter().copied());
        settings(&mut stage).lens.dirt_mask = None;
        let usual = draw(&rig, &mut stage);
        save("dirt", &rig, SIZE, usual.into_iter());
        // Nothing is bright enough to glow, not even the sun.
        settings(&mut stage).bloom_threshold = 1.0e12;
        let dirty = draw(&rig, &mut stage);
        settings(&mut stage).lens = Lens3D::default();
        assert!(draw(&rig, &mut stage) == dirty);
    });
}

/// Bloom that keeps the light: what lies around a lamp is missing in it. Without a curve and below white the sum over the picture
/// stays, up to what leaves it at the edge.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn bloom_can_keep_the_light_that_there_is() {
    Rig::each(module_path!(), "bloom_can_keep_the_light_that_there_is", |rig| {
        let mut stage = Stage::new(&rig, gi_view(SIZE, looking(Vec3::Z * 12.0, Vec3::ZERO), GiMode::Off));
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let glows = GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], emissive: [200.0; 3], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, glows);
        stage.world.environment = GpuEnvironment { tone_map: TONE_NONE, ..Default::default() };
        stage.settle(&rig);
        // The lamp is at 0.8 of white, so nothing is cut off.
        expose(&mut stage, 0.8 / 200.0);
        let camera = stage.world.views[0].camera;
        let mut sum = |bloom: bool, kept: f32| {
            let settings = settings(&mut stage);
            (settings.taa, settings.bloom, settings.bloom_threshold, settings.bloom_intensity) = (false, bloom, 0.1, 0.4);
            GLOW_KEPT.set(kept);
            film(&rig, &mut stage, camera, Vec2::ZERO, false);
            GLOW_KEPT.set(GLOW_KEPT.usual);
            // Back to light, as in `apply_linear` of `ToneMap::None`.
            let light = |c: Vec3| f64::from(c.y.powf(2.2));
            layer(&rig, &stage).into_iter().map(light).sum::<f64>()
        };
        let [plain, added, kept] = [sum(false, 0.0), sum(true, 0.0), sum(true, 1.0)];
        println!("{}: {plain:.1} without bloom, {added:.1} with it on top, {kept:.1} where it keeps the light", rig.name);
        assert!(plain > 100.0 && added > plain * 1.15);
        assert!((kept / plain - 1.0).abs() < 0.05, "{kept} of {plain}");
    });
}

/// The speeds that a view asks for, and that a view may leave out more at the ends.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_eye_has_the_speeds_that_a_view_asks_for() {
    Rig::each(module_path!(), "the_eye_has_the_speeds_that_a_view_asks_for", |rig| {
        let mut stage = Stage::new(&rig, gi_view([256, 144], Camera::default(), GiMode::Off));
        let settings = settings(&mut stage);
        (settings.taa, settings.exposure_to_brighter, settings.exposure_to_darker) = (false, 6.0, 0.25);
        for (from, to, rate) in [(20.0f32, 5000.0f32, 6.0f32), (5000.0, 20.0, 0.25)] {
            stage.world.views[0].cut = true;
            flood(&rig, &mut stage, from, 1);
            (stage.world.views[0].cut, stage.world.views[0].seconds) = (false, Some(1.0 / 60.0));
            flood(&rig, &mut stage, to, 30);
            let expected = to.log2() + (from.log2() - to.log2()) * (-rate * 0.5).exp();
            let mean = counted(&rig, &stage).mean;
            println!("{} {from} to {to}: {mean:.3} stops after half a second, by the rate {expected:.3}", rig.name);
            assert!((mean - expected).abs() < 0.02);
        }
    });
}

/// Small lamps far behind the focus: each is a disc as wide as the thin lens says and has all of its light, what is in focus stays
/// as it was to the last bit, and without an aperture there is neither a pass nor a texture.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_lamp_out_of_focus_is_a_disc_of_the_right_size() {
    Rig::each(module_path!(), "a_lamp_out_of_focus_is_a_disc_of_the_right_size", |rig| {
        let size = [1280u32, 720];
        let fov = 20.0;
        let camera = Camera { projection: Projection3D::Perspective { fov }, ..looking(Vec3::ZERO, Vec3::NEG_Z) };
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Off));
        let ball = stage.cook(&primitives::sphere(1.0, 32));
        let black = GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], roughness: 1.0, ..Default::default() };
        let glows = GpuMaterial { emissive: [1000.0; 3], ..black };
        // On the left in focus, on the right far behind.
        stage.place(ball, Vec3::new(-0.7, 0.0, -5.0), Quat::IDENTITY, Vec3::splat(0.1), glows);
        stage.place(ball, Vec3::new(9.0, 0.0, -100.0), Quat::IDENTITY, Vec3::splat(0.06), glows);
        settings(&mut stage).bloom = false;
        settings(&mut stage).taa = false;
        stage.settle(&rig);
        expose(&mut stage, 1.0e-3);
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        let sharp = resolved(&rig, &stage);
        assert!(stage.passes.post.views[0].lens.focus.is_none());
        settings(&mut stage).lens = Lens3D { aperture: 1.4, focus_distance: 5.0, ..Default::default() };
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        let found = resolved(&rig, &stage);
        save("bokeh", &rig, size, found.iter().map(|c| shown(*c, 1.0e-2)));

        let right = |image: &[Vec3]| -> Vec<f64> {
            image.iter().enumerate().map(|(i, c)| if i as u32 % size[0] > size[0] / 2 { f64::from(c.y) } else { 0.0 }).collect()
        };
        let [before, after] = [&sharp, &found].map(|image| right(image));
        let [all_before, all_after] = [&before, &after].map(|image| image.iter().sum::<f64>());
        // A disc has half the radius squared as the mean square of the distance from its middle.
        let place = |i: usize| DVec2::new((i as u32 % size[0]) as f64, (i as u32 / size[0]) as f64);
        let middle = after.iter().enumerate().map(|(i, l)| place(i) * *l).sum::<DVec2>() / all_after;
        let square = after.iter().enumerate().map(|(i, l)| place(i).distance_squared(middle) * *l).sum::<f64>() / all_after;
        let radius = (2.0 * square).sqrt();
        let length = focal_length_of(fov) * 0.001;
        let disc = length * length / (1.4 * (5.0 - length)) * (1.0 - 5.0 / 100.0) / FILM_HEIGHT * 720.0 * 0.5;
        println!(
            "{}: a disc of {radius:.2} pixels where the lens says {disc:.2}, with {:.3} of its light",
            rig.name,
            all_after / all_before
        );
        assert!((5.0..18.0).contains(&disc), "the test wants a disc below the largest one");
        assert!((radius / f64::from(disc) - 1.0).abs() < 0.2, "{radius}");
        assert!((all_after / all_before - 1.0).abs() < 0.15);
        let left = |i: &usize| (*i as u32 % size[0]) < size[0] / 2 - 40 && sharp[*i].y > 0.0;
        let worst = (0..sharp.len()).filter(left).map(|i| (found[i] - sharp[i]).abs().max_element() / sharp[i].y).fold(0.0, f32::max);
        println!("{}: what is in focus changes by {worst:.4} at most", rig.name);
        assert!(worst < 0.02);

        settings(&mut stage).lens = Lens3D::default();
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        assert!(resolved(&rig, &stage) == sharp);
        assert!(stage.passes.post.views[0].lens.focus.is_none());
    });
}

/// A block that goes past in front of a wall with stripes. The block is drawn out by as much as it moves while the shutter is open,
/// the wall doesn't change where the block doesn't come, and in a picture in which nothing moves nothing changes at all.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_moves_is_blurred_and_nothing_else() {
    Rig::each(module_path!(), "what_moves_is_blurred_and_nothing_else", |rig| {
        let camera = looking(Vec3::Z * 6.0, Vec3::ZERO);
        let mut stage = Stage::new(&rig, gi_view(SIZE, camera, GiMode::Off));
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let of = |light: f32| GpuMaterial { emissive: [light; 3], base_color: [0.0, 0.0, 0.0, 1.0], roughness: 1.0, ..Default::default() };
        for i in 0..40 {
            let at = Vec3::new(i as f32 * 0.4 - 8.0, 0.0, -2.0);
            stage.place(cube, at, Quat::IDENTITY, Vec3::new(0.2, 12.0, 0.1), of(if i % 2 == 0 { 1.0 } else { 3.0 }));
        }
        stage.place(cube, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, of(20.0));
        let block = stage.world.instances.len() - 1;
        let settings = settings(&mut stage);
        (settings.taa, settings.bloom) = (false, false);
        stage.settle(&rig);
        expose(&mut stage, 1.0 / 40.0);
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        let sharp = resolved(&rig, &stage);
        self::settings(&mut stage).lens.motion_blur = 0.5;
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        assert!(resolved(&rig, &stage) == sharp, "nothing moves");

        // It comes from the left, 0.4 m in a frame. Half of that is 0.2 m, and a metre is so many pixels where it is.
        stage.world.instances[block].prev_world[0][3] -= 0.4;
        film(&rig, &mut stage, camera, Vec2::ZERO, false);
        let found = resolved(&rig, &stage);
        save("motion_without", &rig, SIZE, sharp.iter().map(|c| shown(*c, 1.0 / 20.0)));
        save("motion", &rig, SIZE, found.iter().map(|c| shown(*c, 1.0 / 20.0)));
        let Projection3D::Perspective { fov } = camera.projection else { unreachable!() };
        let metre = SIZE[1] as f32 * 0.5 / (fov.to_radians() * 0.5).tan() / 5.5;
        let row = (SIZE[1] / 2 * SIZE[0]) as usize;
        let at = |image: &[Vec3], x: i32| image[row + (SIZE[0] as i32 / 2 + x) as usize].y;
        let edge = (0.5 * metre) as i32;
        // How many pixels to both sides of the edge are neither the block nor the wall, without the other edge of the block. There are
        // only four samples on so short a way, and they begin elsewhere in every pixel, so it takes the mean of 16 rows. The last
        // pixel on each side has too little of the other colour to count.
        let mean = |image: &[Vec3], x: i32| (0..16).map(|down| at(&image[(down * SIZE[0]) as usize..], x)).sum::<f32>() / 16.0;
        let wide = (-edge..60).filter(|x| (mean(&found, edge + x) - mean(&sharp, edge + x)).abs() > 0.3).count() as f32;
        println!("{}: the edge is {wide} pixels wide, and the block moves by {:.1}", rig.name, 0.2 * metre);
        assert!((wide / (0.2 * metre) - 1.0).abs() < 0.4);
        let others = (0..SIZE[0] as i32).filter(|x| (x - SIZE[0] as i32 / 2).abs() > edge + (0.3 * metre) as i32 + 8);
        let worst = others.map(|x| (found[row + x as usize].y - sharp[row + x as usize].y).abs()).fold(0.0, f32::max);
        println!("{}: the wall beside it changes by {worst:.5}", rig.name);
        assert!(worst < 1.0e-3);
        // Inside the block one can't tell.
        assert!((at(&found, 0) / at(&sharp, 0) - 1.0).abs() < 0.02);
        assert!(found.iter().all(|c| c.is_finite()));
    });
}

/// With and without each effect, for the eye. `HORIZON_PICTURES` names the folder they go to.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn pictures_of_each_effect() {
    Rig::each(module_path!(), "pictures_of_each_effect", |rig| {
        let size = [1920, 1080];
        let camera = Camera { projection: Projection3D::Perspective { fov: 30.0 }, ..picture_camera() };
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Sky));
        stage.world.views[0].seconds = Some(1.0 / 60.0);
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[1]);
        stage.settle(&rig);
        let warm = ColorTable::made(33, |c| Vec3::new(c.x.powf(0.85), c.y, (c.z * 0.9 + 0.06).powf(1.1)));
        let look = Look3D {
            contrast: 1.1,
            saturation: 0.9,
            tables: [Some(TableShare { table: Arc::new(warm), share: 0.8 }), None],
            ..Default::default()
        };
        let small = Lens3D { vignette: 0.15, aberration: 0.1, ..Default::default() };
        let deep = Lens3D { aperture: 1.4, focus_distance: 7.5, ..Default::default() };
        for (name, look, lens) in [
            ("nothing", Look3D::default(), Lens3D::default()),
            ("look", look.clone(), Lens3D::default()),
            ("small", Look3D::default(), small.clone()),
            ("dirt", Look3D::default(), Lens3D { dirt: 0.5, ..Default::default() }),
            ("focus", Look3D::default(), deep.clone()),
            ("focus_six_blades", Look3D::default(), Lens3D { blades: 6, ..deep.clone() }),
            ("moving", Look3D::default(), Lens3D { motion_blur: 0.5, ..Default::default() }),
            ("all", look, Lens3D { dirt: 0.3, motion_blur: 0.5, ..deep }),
        ] {
            let settings = settings(&mut stage);
            (settings.look, settings.lens) = (look, lens);
            // The camera goes sideways, 1.5 m a second.
            for frame in 0..24u32 {
                let steps = if name == "moving" || name == "all" { frame as f32 } else { 23.0 };
                let camera = Camera { position: camera.position + Vec3::X * 0.025 * steps, ..camera };
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
            }
            let picture = layer(&rig, &stage);
            assert!(picture.iter().any(|c| *c != Vec3::ZERO), "{name}");
            save(&format!("camera_{name}"), &rig, size, picture.into_iter());
        }
    });
}
