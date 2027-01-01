//! The post chain against references from many samples, in 64 bits, or by its own definition done the slow way.

mod camera;
mod shown;

#[test]
fn the_daylight_meter_follows_the_sun_and_clouds() {
    let full = daylight_meter([80_000.0; 3], 0.6, 0.0).unwrap();
    assert!((7.3..7.6).contains(&full));
    for (elevation, cover) in [(0.3, 0.0), (0.6, 0.5)] {
        let dim = daylight_meter([80_000.0; 3], elevation, cover).unwrap();
        assert!((full - dim - 1.0).abs() < 1e-5);
    }
    assert_eq!(daylight_meter([80_000.0; 3], -0.1, 0.0), None);
    assert_eq!(daylight_meter([80_000.0; 3], 0.6, 1.0), None);
    assert_eq!(daylight_meter([0.0; 3], 0.6, 0.0), None);
}

use glam::{DVec2, DVec3, Quat, Vec2, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;
use horizon_nanite::payload::from_octahedral;

use super::*;
use crate::frame::{FRAME, Step};
use crate::light::tests::{Shot, Stage, gi_view, halves, lamp, looking, set_scene, sun_from, three_lights};
use crate::raster::hardware::rig::Rig;
use crate::{Camera, GiMode, Redraw};

/// The eight places of the renderer's jitter, in pixels from the middle.
pub fn jitter(frame: u32) -> Vec2 {
    let radical = |mut i: u32, base: u32| {
        let (mut value, mut digit) = (0.0, 1.0);
        while i > 0 {
            digit /= base as f32;
            value += digit * (i % base) as f32;
            i /= base;
        }
        value
    };
    let point = frame % 8 + 1;
    Vec2::new(radical(point, 2), radical(point, 3)) - 0.5
}
fn into_ndc(pixels: Vec2, size: [u32; 2]) -> Vec2 {
    pixels * 2.0 / Vec2::new(size[0] as f32, size[1] as f32)
}

/// The two scenes of the slot's pictures: the height and turn of the sun, and the strength of three lights.
const SCENES: [(&str, f32, f32, f32); 2] = [("noon", 48.0, 50.0, 0.0), ("evening", 4.0, 75.0, 30_000.0)];

fn light_up(stage: &mut Stage, (_, elevation, turn, strength): (&str, f32, f32, f32)) {
    stage.world.lights = if strength > 0.0 { three_lights(strength) } else { vec![] };
    stage.world.environment = GpuEnvironment {
        sun_direction: sun_from(elevation, turn),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [crate::light::tests::NOON_LUX; 3],
        sky_intensity: 1.0,
        gi_intensity: 1.0,
        gi_mode: GiMode::Sky as u32,
        flags: SKY_ATMOSPHERE,
        tone_map: TONE_AGX,
        ..Default::default()
    };
}
fn picture_camera() -> Camera {
    Camera {
        projection: Projection3D::Perspective { fov: 55.0 },
        ..looking(Vec3::new(1.6, 2.5, 7.0), Vec3::new(-0.2, 1.15, -2.0))
    }
}

/// Draws a frame of a view that goes on from the last one.
pub fn film(rig: &Rig, stage: &mut Stage, camera: Camera, offset: Vec2, cut: bool) {
    let view = &mut stage.world.views[0];
    (view.previous, view.camera, view.cut) = (view.camera, camera, cut);
    stage.jitter = [into_ndc(offset, view.extent), stage.jitter[0]];
    let encoder = stage.record(rig, FRAME, |_, _| ());
    rig.device.submit(encoder);
}
pub fn read(rig: &Rig, texture: &horizon_gpu::Texture, words: u32) -> Vec<u32> {
    let encoder = rig.device.encoder("read back");
    rig.read(encoder, &[(texture, horizon_gpu::TextureAspect::All, words)]).remove(0)
}
/// What the tone map reads: the image that TAA or the lens has left, or the HDR image without them.
pub fn resolved(rig: &Rig, stage: &Stage) -> Vec<Vec3> {
    let view = &stage.passes.post.views[0];
    let texture = match Post::picture(view, stage.frame) {
        HDR => &stage.targets.hdr.texture,
        FOCUSED => &view.lens.focus.as_ref().unwrap().whole.texture,
        BLURRED => &view.lens.blur.as_ref().unwrap().whole.texture,
        at => &view.images.as_ref().unwrap().history.as_ref().unwrap()[at].texture,
    };
    halves(&read(rig, texture, 2))
}
fn layer(rig: &Rig, stage: &Stage) -> Vec<Vec3> {
    let steps = |word: u32| Vec3::from_array([0, 10, 20].map(|at| (word >> at & 1023) as f32 / 1023.0));
    read(rig, &stage.targets.layer.texture, 1).into_iter().map(steps).collect()
}
fn counted(rig: &Rig, stage: &Stage) -> Counted {
    stage.buffer::<Counted>(rig, &stage.passes.post.views[0].counted)[0]
}
fn luma(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}
fn save(name: &str, rig: &Rig, size: [u32; 2], shown: impl Iterator<Item = Vec3>) {
    let Ok(folder) = std::env::var("HORIZON_PICTURES") else { return };
    let mut file = format!("P6\n{} {}\n255\n", size[0], size[1]).into_bytes();
    for color in shown {
        file.extend(color.to_array().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
    }
    std::fs::write(format!("{folder}/{name}_{}.ppm", rig.name.to_lowercase()), file).unwrap();
}

/// A camera that stays where it is while the jitter goes on: nothing has moved, on every surface and in the sky, near the
/// world's middle and far from it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn still_camera_has_zero_motion() {
    Rig::each(module_path!(), "still_camera_has_zero_motion", |rig| {
        let eye = picture_camera();
        for (projection, away) in [
            (eye.projection, Vec3::ZERO),
            (Projection3D::Orthographic { height: 7.0 }, Vec3::ZERO),
            (eye.projection, Vec3::new(3000.0, 200.0, -5000.0)),
        ] {
            let camera = Camera { projection, position: eye.position + away, ..eye };
            let size = [1280, 720];
            let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Off));
            set_scene(&mut stage);
            for instance in &mut stage.world.instances {
                for axis in 0..3 {
                    instance.world[axis][3] += away[axis];
                    instance.prev_world[axis][3] += away[axis];
                }
            }
            stage.settle(&rig);
            let mut worst = 0.0f32;
            for frame in 0..8 {
                film(&rig, &mut stage, camera, jitter(frame), false);
                for word in read(&rig, &stage.targets.motion.texture, 1) {
                    let moved = Vec2::new(crate::light::tests::half(word & 0xffff), crate::light::tests::half(word >> 16));
                    worst = worst.max((moved * Vec2::new(size[0] as f32, size[1] as f32)).length());
                }
            }
            println!("{} {projection:?} {away}: at most {worst:.6} px", rig.name);
            assert!(worst < 1.0 / 512.0, "more than TAA takes for standing still");
        }
    });
}

/// The pictures of the hand-over: each scene without any of the post chain but the tone map, and with all of it.
/// `HORIZON_PICTURES` names the folder they go to.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn before_and_after_pictures() {
    Rig::each(module_path!(), "before_and_after_pictures", |rig| {
        let size = [1920, 1080];
        let mut stage = Stage::new(&rig, gi_view(size, picture_camera(), GiMode::Sky));
        stage.world.views[0].seconds = Some(1.0 / 60.0);
        set_scene(&mut stage);
        for scene in SCENES {
            light_up(&mut stage, scene);
            for after in [false, true] {
                let settings = &mut stage.world.views[0].settings;
                (settings.gtao, settings.taa, settings.bloom) = (after, after, after);
                stage.settle(&rig);
                for frame in 0..40 {
                    let offset = if after { jitter(frame) } else { Vec2::ZERO };
                    film(&rig, &mut stage, picture_camera(), offset, frame == 0);
                }
                let state = counted(&rig, &stage);
                println!("{} {}, {}: {:?}", rig.name, scene.0, if after { "after" } else { "before" }, (state.exposure, state.mean));
                save(&format!("{}_{}", scene.0, if after { "after" } else { "before" }), &rig, size, layer(&rig, &stage).into_iter());
            }
            // The same picture with the other curve that an environment may ask for.
            let agx = std::mem::replace(&mut stage.world.environment.tone_map, TONE_ACES);
            film(&rig, &mut stage, picture_camera(), jitter(40), false);
            save(&format!("{}_after_aces", scene.0), &rig, size, layer(&rig, &stage).into_iter());
            stage.world.environment.tone_map = agx;
        }
        let occlusion = &stage.passes.post.views[0].images.as_ref().unwrap().occlusion.as_ref().unwrap().whole.texture;
        let open = read(&rig, occlusion, 1).into_iter().map(|w| Vec3::splat(1.0 - f32::from((w >> 24) as i8) / 127.0));
        save("occlusion", &rig, size, open);
    });
}

/// What a display would show of light at a fixed exposure.
fn shown(light: Vec3, exposure: f32) -> Vec3 {
    ToneMap::Agx.apply_linear(light * exposure)
}
/// Root mean square, the 99.9th percentile and the largest of the differences, by the channel that differs most.
fn difference(a: &[Vec3], b: &[Vec3]) -> [f32; 3] {
    assert_eq!(a.len(), b.len());
    let mut off: Vec<f32> = a.iter().zip(b).map(|(a, b)| (*a - *b).abs().max_element()).collect();
    off.sort_by(f32::total_cmp);
    let mean = off.iter().map(|v| f64::from(v * v)).sum::<f64>() / off.len() as f64;
    [mean.sqrt() as f32, off[off.len() * 999 / 1000], off[off.len() - 1]]
}
/// Sets a fixed exposure that suits a scene.
pub fn expose(stage: &mut Stage, exposure: f32) {
    stage.world.environment.exposure_bias = 0.0;
    let settings = &mut stage.world.views[0].settings;
    (settings.auto_exposure, settings.exposure_ev100) = (false, 3.0 - (exposure / 0.18).log2());
}
/// The mean of the display's values over `side * side` places in each pixel, without TAA.
fn supersampled(rig: &Rig, stage: &mut Stage, camera: Camera, side: u32, exposure: f32) -> Vec<Vec3> {
    let kept = stage.world.views[0].settings.clone();
    let settings = &mut stage.world.views[0].settings;
    (settings.taa, settings.bloom) = (false, false);
    let mut sum = vec![Vec3::ZERO; stage.targets.size.iter().product::<u32>() as usize];
    for i in 0..side * side {
        let offset = (Vec2::new((i % side) as f32, (i / side) as f32) + 0.5) / side as f32 - 0.5;
        film(rig, stage, camera, offset, true);
        for (sum, light) in sum.iter_mut().zip(resolved(rig, stage)) {
            *sum += shown(light, exposure);
        }
    }
    stage.world.views[0].settings = kept;
    sum.iter().map(|s| *s / (side * side) as f32).collect()
}

/// A still camera: after 64 frames the image is as near to one with 64 samples a pixel as eight samples a pixel can be,
/// and it no longer changes from frame to frame.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn taa_converges_to_supersampled_reference() {
    Rig::each(module_path!(), "taa_converges_to_supersampled_reference", |rig| {
        let camera = picture_camera();
        let mut stage = Stage::new(&rig, gi_view([640, 360], camera, GiMode::Sky));
        // They come from the last frame. The reference cuts before each of its frames and so would mirror nothing.
        stage.world.views[0].settings.reflections = false;
        set_scene(&mut stage);
        for (scene, exposure) in SCENES.into_iter().zip([0.18 / 4100.0, 0.18 / 677.0]) {
            light_up(&mut stage, scene);
            expose(&mut stage, exposure);
            stage.settle(&rig);
            let reference = supersampled(&rig, &mut stage, camera, 8, exposure);
            let show = |light: Vec<Vec3>| -> Vec<Vec3> { light.into_iter().map(|c| shown(c, exposure)).collect() };

            stage.world.views[0].settings.taa = false;
            let mut eight = vec![Vec3::ZERO; reference.len()];
            let mut one = vec![];
            for frame in 0..8 {
                film(&rig, &mut stage, camera, jitter(frame), true);
                one = show(resolved(&rig, &stage));
                eight.iter_mut().zip(&one).for_each(|(sum, c)| *sum += *c / 8.0);
            }
            stage.world.views[0].settings.taa = true;
            for frame in 0..64 {
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
            }
            let found = show(resolved(&rig, &stage));
            let mut last = found.clone();
            let mut tremble = 0.0f32;
            for frame in 64..72 {
                film(&rig, &mut stage, camera, jitter(frame), false);
                let next = show(resolved(&rig, &stage));
                tremble = tremble.max(difference(&last, &next)[1]);
                last = next;
            }
            let [one, eight, taa] = [&one, &eight, &found].map(|image| difference(image, &reference));
            println!(
                "{} {}: rms, 99.9% and largest. One frame {one:.4?}, mean of eight {eight:.4?}, TAA {taa:.4?}. From frame to frame 99.9% are below {tremble:.4}",
                rig.name, scene.0
            );
            save(&format!("taa_{}", scene.0), &rig, [640, 360], found.into_iter());
            save(&format!("reference_{}", scene.0), &rig, [640, 360], reference.into_iter());
            assert!(taa[0] < one[0] * 0.25, "far nearer than one frame");
            assert!(taa[0] < 0.01 && taa[1] < 0.1);
            assert!(tremble < 0.02);
        }
    });
}

/// The mean light of an image and what the eye gets used to in it, in stops, worked out as `exposure.wgsl` says: the mean, or
/// three stops below the brightest that counts where that would burn out.
fn metered(image: &[Vec3], [width, height]: [usize; 2]) -> [f32; 2] {
    const LOWEST: f32 = -8.0;
    const A_BIN: f32 = 24.0 / 63.0;
    let every = stride(height as u32) as usize;
    let mut bins = [0u32; 64];
    for pixel in (every / 2..height).step_by(every).flat_map(|y| (every / 2..width).step_by(every).map(move |x| y * width + x)) {
        let light = luma(image[pixel]);
        if light > LOWEST.exp2() {
            let at = ((light.log2() - LOWEST) / A_BIN).clamp(0.0, 63.0);
            let bin = (at as usize).min(62);
            let upper = ((at - bin as f32) * 16.0 + 0.5) as u32;
            bins[bin] += 16 - upper;
            bins[bin + 1] += upper;
        }
    }
    let total = bins.iter().sum::<u32>() as f32;
    let (mut before, mut sum, mut weights, mut brightest) = (0.0f32, 0.0, 0.0, LOWEST);
    for (i, count) in bins.into_iter().enumerate() {
        let stops = LOWEST + i as f32 * A_BIN;
        let weight = ((before + count as f32).min(0.95 * total) - before.max(0.05 * total)).max(0.0);
        sum += weight * stops;
        weights += weight;
        // The place within the bin where the brightest that counts lies.
        if weight > 0.0 {
            brightest = stops + (((0.95 * total - before) / count as f32).min(1.0) - 0.5) * A_BIN;
        }
        before += count as f32;
    }
    [sum / weights, (sum / weights).max(brightest - 3.0)]
}

/// After a cut the image is the new frame and nothing else, bit for bit, and what follows is what a view that had never
/// seen the old place shows. The exposure starts anew too.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn camera_cut_leaves_no_ghost() {
    Rig::each(module_path!(), "camera_cut_leaves_no_ghost", |rig| {
        let there = picture_camera();
        let here = Camera { ..looking(Vec3::new(-4.0, 1.2, 2.0), Vec3::new(2.4, 0.8, -1.0)) };
        let mut stage = Stage::new(&rig, gi_view([960, 540], there, GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[1]);
        stage.world.views[0].camera = here;
        stage.settle(&rig);
        stage.world.views[0].seconds = Some(1.0 / 60.0);
        // The jitter asks for pages of the shadows that the settled view never needed. They stay from then on, and this is
        // about what the passes behind the lighting keep.
        for frame in 0..16 {
            film(&rig, &mut stage, here, jitter(frame), frame == 0);
        }

        let mut runs = [vec![], vec![]];
        for (run, images) in runs.iter_mut().enumerate() {
            if run == 1 {
                for frame in 0..24 {
                    film(&rig, &mut stage, there, jitter(frame), frame == 0);
                }
            } else {
                // Nothing of this view is left, as in a view that opens.
                stage.passes.post.views.clear();
            }
            // The rounding by chance goes by the frame's number.
            stage.frame = 1000;
            for frame in 0..12 {
                film(&rig, &mut stage, here, jitter(frame), frame == 0);
                let image = resolved(&rig, &stage);
                if frame == 0 {
                    let plain = halves(&read(&rig, &stage.targets.hdr.texture, 2));
                    assert!(image == plain, "{} run {run}: the frame after a cut is mixed with something", rig.name);
                    let state = counted(&rig, &stage);
                    let [measured, right] = metered(&image, [960, 540]);
                    assert!(
                        (state.measured - measured).abs() < 1e-3 && (state.mean - right).abs() < 1e-3,
                        "{} run {run}: the exposure is that of the new place, {measured} and {right} stops, not {} and {}",
                        rig.name, state.measured, state.mean
                    );
                }
                images.push((image, counted(&rig, &stage).exposure, layer(&rig, &stage)));
            }
        }
        for (frame, (fresh, after)) in runs[0].iter().zip(&runs[1]).enumerate() {
            let most = difference(&fresh.2, &after.2)[2];
            let others = fresh.0.iter().zip(&after.0).filter(|(a, b)| a != b).count();
            assert!(
                others == 0 && fresh.1 == after.1 && most == 0.0,
                "{} frame {frame} after the cut: {others} pixels differ, the picture by {most}",
                rig.name
            );
        }
        println!("{}: 12 frames after a cut are those of a new view, bit for bit", rig.name);
    });
}

/// Fills the HDR image with one light and measures it, `times` over.
fn flood(rig: &Rig, stage: &mut Stage, light: f32, times: usize) {
    for _ in 0..times {
        let hdr = stage.targets.hdr.view.clone();
        let encoder = stage.record(rig, &[Step::Exposure], |number, encoder| {
            if number > 0 {
                return;
            }
            encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &hdr,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color { r: light.into(), g: light.into(), b: light.into(), a: 1.0 }),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        });
        rig.device.submit(encoder);
    }
}

/// The eye gets used to a brighter and to a darker place at the same speed at 24 and at 240 frames a second, and at the
/// speed that the shader's rates say.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn exposure_is_frame_rate_independent() {
    Rig::each(module_path!(), "exposure_is_frame_rate_independent", |rig| {
        let mut stage = Stage::new(&rig, gi_view([256, 144], Camera::default(), GiMode::Off));
        stage.world.views[0].settings.taa = false;
        for (from, to, rate) in [(20.0f32, 5000.0f32, 3.0f32), (5000.0, 20.0, 1.0)] {
            let expected = to.log2() + (from.log2() - to.log2()) * (-rate).exp();
            for frames in [24usize, 60, 144, 240] {
                stage.world.views[0].cut = true;
                flood(&rig, &mut stage, from, 1);
                stage.world.views[0].cut = false;
                stage.world.views[0].seconds = Some(1.0 / frames as f32);
                // One second.
                flood(&rig, &mut stage, to, frames);
                let state = counted(&rig, &stage);
                println!("{} {from} to {to} cd/m², {frames} frames: {:.4} stops, by the rate {expected:.4}", rig.name, state.mean);
                assert!((state.measured - to.log2()).abs() < 0.02);
                assert!((state.mean - expected).abs() < 0.02, "2% of a stop");
                assert!((state.exposure / (0.18 * (-state.mean).exp2()) - 1.0).abs() < 1e-4);
            }
        }
        // Black says nothing, and the eye stays as it is.
        let before = counted(&rig, &stage).mean;
        flood(&rig, &mut stage, 0.0, 30);
        assert_eq!(counted(&rig, &stage).mean, before);
        // Behind a cover it is there at once.
        stage.world.views[0].covered = true;
        flood(&rig, &mut stage, 5000.0, 1);
        assert!((counted(&rig, &stage).mean - 5000.0f32.log2()).abs() < 0.02);
    });
}

/// A camera stepping out of a wood can cut its temporal history without
/// abandoning the previous exposure. The first view needs no such wait.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn streamed_daylight_keeps_adaptation_across_a_camera_cut() {
    Rig::each(module_path!(), "streamed_daylight_keeps_adaptation_across_a_camera_cut", |rig| {
        let mut stage = Stage::new(&rig, gi_view([256, 144], Camera::default(), GiMode::Off));
        stage.world.environment.sun_direction = sun_from(38.0, 90.0);
        stage.world.environment.sun_color = [80_000.0; 3];
        let view = &mut stage.world.views[0];
        view.settings.taa = false;
        view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        view.settings.landscape_light = crate::LandscapeLight::Quality;
        view.seconds = Some(1.0 / 60.0);
        view.cut = true;
        flood(&rig, &mut stage, 64.0, 1);
        let before = counted(&rig, &stage).mean;
        assert!((5.8..6.4).contains(&before), "{before}");
        let exposure = |mean: f32| {
            let t = ((mean + 3.0 - 8.0) / 4.0).clamp(0.0, 1.0);
            let darker = 1.2 * (1.0 - t * t * (3.0 - 2.0 * t));
            0.18 * (-mean - darker).exp2()
        };
        let first = counted(&rig, &stage).exposure;
        assert!((first / exposure(before) - 1.0).abs() < 0.001, "{first}");
        stage.world.views[0].cut = true;
        flood(&rig, &mut stage, 4096.0, 1);
        let after = counted(&rig, &stage).mean;
        assert!((0.049..0.051).contains(&(after - before)), "{before} to {after}");
        stage.world.views[0].cut = false;
        flood(&rig, &mut stage, 4096.0, 210);
        let settled = counted(&rig, &stage).mean;
        assert!((11.8..12.4).contains(&settled), "{settled}");
        let last = counted(&rig, &stage).exposure;
        assert!((last / exposure(settled) - 1.0).abs() < 0.001, "{last}");
    });
}

/// Give the same bright quarter of a view to opaque leaves, then to sky.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn streamed_daylight_lifts_only_the_ground_below_a_bright_sky() {
    Rig::each(module_path!(), "streamed_daylight_lifts_only_the_ground_below_a_bright_sky", |rig| {
        let mut stage = Stage::new(&rig, gi_view([256, 144], Camera::default(), GiMode::Off));
        stage.world.environment.sun_direction = sun_from(38.0, 90.0);
        stage.world.environment.sun_color = [80_000.0; 3];
        stage.world.environment.tone_map = TONE_ACES;
        let view = &mut stage.world.views[0];
        view.settings.taa = false;
        view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        view.settings.landscape_light = crate::LandscapeLight::Quality;
        view.cut = true;
        flood(&rig, &mut stage, 0.0, 1);
        for (percent, stops) in [(0, 0.0), (2, 0.0), (9, 0.5), (16, 1.0), (25, 1.0)] {
            // The black frame adds no samples. Seed the two bins and
            // the share of their combined weight that had no depth.
            let mut sample = Counted { exposure: 0.0, mean: 0.0, measured: 0.0, ground_gain: 0.0, bins: [0; 64], sky: percent * 16 };
            sample.bins[35] = 75 * 16;
            sample.bins[53] = 25 * 16;
            rig.gpu.queue.write_buffer(&stage.passes.post.views[0].counted, 0, bytemuck::bytes_of(&sample));
            flood(&rig, &mut stage, 0.0, 1);
            let measured = counted(&rig, &stage);
            assert_eq!(measured.sky, 0);
            assert!((measured.ground_gain.log2() - stops).abs() < 0.001, "{percent}% sky gave {}", measured.ground_gain);
        }
    });
}

/// Read the final display values, including exposure, the daylight curve
/// and white balance. The two meshes are the entire scene.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn streamed_daylight_gray_surfaces() {
    Rig::each(module_path!(), "streamed_daylight_gray_surfaces", |rig| {
        let day = Settings3D::STREAMED_DAY;
        let camera = looking(Vec3::new(0.0, 2.0, 6.0), Vec3::new(0.0, 2.0, 0.0));
        let mut view = gi_view([480, 270], camera, GiMode::Sky);
        view.settings.landscape_light = crate::LandscapeLight::Quality;
        view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        view.seconds = Some(1.0 / 60.0);
        let mut stage = Stage::new(&rig, view);
        let card = stage.cook(&primitives::cuboid(Vec3::ONE));
        let sphere = stage.cook(&primitives::sphere(0.9, 64));
        let gray = GpuMaterial { base_color: [0.18, 0.18, 0.18, 1.0], roughness: 1.0, ..Default::default() };
        let tilt = Quat::from_rotation_x(-38.0f32.to_radians());
        stage.place(card, Vec3::new(1.1, 2.0, 0.0), tilt, Vec3::new(1.8, 1.8, 0.02), gray);
        stage.place(sphere, Vec3::new(-1.1, 2.0, 0.0), Quat::IDENTITY, Vec3::ONE, gray);
        stage.world.clouds.cover = day.clouds;
        for elevation in [10.0, 38.0, 60.0] {
            let direction = sun_from(elevation, 0.0);
            stage.world.environment = GpuEnvironment {
                sun_color: day.sun.map(|c| c * day.lux),
                sun_direction: direction,
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sky_intensity: day.sky,
                gi_mode: GiMode::Sky as u32,
                gi_intensity: day.indirect,
                flags: SKY_ATMOSPHERE,
                tone_map: TONE_ACES,
                ..Default::default()
            };
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let display = layer(&rig, &stage);
            for (name, right, axis) in [("card", true, tilt * Vec3::Z), ("sphere", false, -Vec3::from(direction))] {
                let mut sum = Vec3::ZERO;
                let mut count = 0;
                for (pixel, &rgb) in display.iter().enumerate() {
                    if shot.depth[pixel] <= 0.0 || (pixel % 480 >= 240) != right { continue; }
                    if from_octahedral(shot.normal[pixel]).normalize().dot(axis) < 0.96 { continue; }
                    sum += rgb;
                    count += 1;
                }
                assert!(count > 50, "{name} at {elevation} degrees has {count} samples");
                let rgb = sum * (255.0 / count as f32);
                let (red, blue) = (rgb.x / rgb.y, rgb.z / rgb.y);
                println!("quality {name} at {elevation} degrees, RGB {rgb:.1}, R/G {red:.3}, B/G {blue:.3}");
                if elevation == 10.0 {
                    assert!(red > blue, "the low sun lost its warmth");
                } else {
                    assert!((0.97..=1.03).contains(&red) && (0.97..=1.03).contains(&blue), "{name} at {elevation}, {rgb}");
                }
            }
        }
    });
}

/// The bins against all of the counted pixels in order.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn exposure_is_the_mean_without_the_ends() {
    Rig::each(module_path!(), "exposure_is_the_mean_without_the_ends", |rig| {
        let mut stage = Stage::new(&rig, gi_view([1280, 720], picture_camera(), GiMode::Sky));
        stage.world.views[0].settings.taa = false;
        set_scene(&mut stage);
        for scene in SCENES {
            light_up(&mut stage, scene);
            stage.settle(&rig);
            film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
            let every = stride(720) as usize;
            let image = resolved(&rig, &stage);
            let pixels = (0..720 / every).flat_map(|y| (0..1280 / every).map(move |x| [x, y].map(|v| v * every + every / 2)));
            let mut logs: Vec<f64> = pixels.map(|[x, y]| f64::from(luma(image[y * 1280 + x])).log2()).filter(|l| *l > -8.0).collect();
            logs.sort_by(f64::total_cmp);
            let kept = &logs[logs.len() / 20..logs.len() * 19 / 20];
            let expected = kept.iter().sum::<f64>() / kept.len() as f64;
            let state = counted(&rig, &stage);
            println!("{} {}: {:.4} stops, from {} sorted pixels {expected:.4}", rig.name, scene.0, state.measured, logs.len());
            assert!((f64::from(state.measured) - expected).abs() < 0.03);
        }
    });
}

/// A sky that slowly gets brighter over dark ground dims the image bit by bit, although the light is counted in bins of 0.38
/// stops. The limit for the brightest once went by whole bins, and a film of a clearing sky got darker in jumps.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn exposure_follows_a_brighter_sky_without_steps() {
    Rig::each(module_path!(), "exposure_follows_a_brighter_sky_without_steps", |rig| {
        let mut stage = Stage::new(&rig, gi_view([256, 144], Camera::default(), GiMode::Off));
        stage.world.views[0].settings.taa = false;
        stage.world.views[0].cut = true;
        flood(&rig, &mut stage, 0.0, 1);
        let (step, mut before) = (0.05f32, None);
        for top in (0..40).map(|i| 11.0 + step * i as f32) {
            // Three quarters of the pixels at 64 cd/m², the others evenly over the 1.5 stops below the brightest.
            let mut image = Counted { exposure: 0.0, mean: 0.0, measured: 0.0, ground_gain: 0.0, bins: [0; 64], sky: 0 };
            for light in (0..12_000).map(|i| if i < 9_000 { 6.0 } else { top - 1.5 * (i - 9_000) as f32 / 3_000.0 }) {
                let at = (light + 8.0) * 63.0 / 24.0;
                let upper = (at.fract() * 16.0 + 0.5) as u32;
                image.bins[at as usize] += 16 - upper;
                image.bins[at as usize + 1] += upper;
            }
            // The frame itself is black and adds nothing.
            rig.gpu.queue.write_buffer(&stage.passes.post.views[0].counted, 0, bytemuck::bytes_of(&image));
            flood(&rig, &mut stage, 0.0, 1);
            let mean = counted(&rig, &stage).mean;
            // The brightest 5% don't count, and three stops below the others is what middle grey is made of.
            assert!((mean - (top - 0.3 - 3.0)).abs() < 0.03, "{mean} for a sky up to {top}");
            if let Some(before) = before.replace(mean) {
                assert!((mean - before - step).abs() < 0.02, "from {before} to {mean} for {step} stops");
            }
        }
    });
}

/// One lamp in the dark: what it lights must not burn out, although most of the image is dark, and the rest must not
/// look like day.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn exposure_keeps_a_lamp_and_the_night_around_it() {
    Rig::each(module_path!(), "exposure_keeps_a_lamp_and_the_night_around_it", |rig| {
        let size = [1280, 720];
        let mut stage = Stage::new(&rig, gi_view(size, picture_camera(), GiMode::Off));
        stage.world.views[0].settings.taa = false;
        set_scene(&mut stage);
        // What the middle of a day comes out as, in display values.
        let day = luma(shown(Vec3::splat(0.18), 1.0));
        for (name, candela) in [("candle", 1.0), ("lamp", 100.0), ("floodlight", 3000.0)] {
            stage.world.lights = vec![lamp(Vec3::new(-0.6, 1.3, 0.9), Vec3::new(1.0, 0.72, 0.42) * candela, 6.0)];
            // About what a street lamp far away gives.
            stage.world.environment = GpuEnvironment { ambient: [0.05; 3], tone_map: TONE_AGX, ..Default::default() };
            stage.settle(&rig);
            film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
            let image = resolved(&rig, &stage);
            let state = counted(&rig, &stage);
            let seen: Vec<Vec3> = image.into_iter().filter(|c| luma(*c) > 0.0).collect();
            let look = |exposure: f32| {
                let mut shown: Vec<f32> = seen.iter().map(|c| luma(shown(*c, exposure))).collect();
                shown.sort_by(f32::total_cmp);
                let white = shown.iter().filter(|l| **l > 0.9).count() as f32 / shown.len() as f32;
                (white, shown[shown.len() / 2])
            };
            let (white, middle) = look(state.exposure);
            println!(
                "{} {name}: mean {:.2}, used {:.2} stops, white {white:.4}, the middle {middle:.4}; by the mean alone {:?}",
                rig.name, state.measured, state.mean, look(0.18 * (-state.measured).exp2())
            );
            save(&format!("night_{name}"), &rig, size, layer(&rig, &stage).into_iter());
            // The brightest 5% are those that don't count.
            assert!(white < 0.05, "what the lamp lights is burnt out");
            assert!(middle < 0.75 * day, "the night is as bright as the day");
            assert!(middle > 0.2 * day, "too little of the dark can be seen");
        }
    });
}

/// Manual exposure is that of a camera: at the EV that a light meter shows, the image is what the automatic one makes of it.
/// The bias adds its stops to both.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn manual_exposure_is_a_cameras() {
    Rig::each(module_path!(), "manual_exposure_is_a_cameras", |rig| {
        let mut stage = Stage::new(&rig, gi_view([640, 360], picture_camera(), GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        stage.settle(&rig);
        let mut look = |automatic: bool, ev100: f32, bias: f32| {
            let settings = &mut stage.world.views[0].settings;
            (settings.auto_exposure, settings.exposure_ev100) = (automatic, ev100);
            stage.world.environment.exposure_bias = bias;
            film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
            counted(&rig, &stage)
        };
        let measured = look(true, 0.0, 0.0);
        let shown = f64::from(measured.mean) + 3.0;
        println!("{}: a light meter shows EV {shown:.2} at noon", rig.name);
        // The rule of the sunny 16: f/16 at 1/100 s for ISO 100, which is EV 14.6, and the default is the full step above.
        assert!((shown - 15.0).abs() < 0.5);
        for bias in [0.0, 1.5, -2.0f32] {
            let automatic = look(true, 0.0, bias).exposure;
            let manual = look(false, shown as f32, bias).exposure;
            assert!((automatic / measured.exposure / bias.exp2() - 1.0).abs() < 1e-3);
            assert!((manual / automatic - 1.0).abs() < 1e-3, "{manual} and {automatic}");
        }
        assert!((look(false, 16.0, 0.0).exposure * 2.0 / look(false, 15.0, 0.0).exposure - 1.0).abs() < 1e-5);
    });
}

/// The layer against `ToneMap::apply_linear` on the CPU, for each curve, and what the dither does to the rounding.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn tone_map_matches_cpu_and_dithers() {
    Rig::each(module_path!(), "tone_map_matches_cpu_and_dithers", |rig| {
        let mut stage = Stage::new(&rig, gi_view([1280, 720], picture_camera(), GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[1]);
        let settings = &mut stage.world.views[0].settings;
        (settings.taa, settings.bloom) = (false, false);
        stage.settle(&rig);
        let mut wrong = vec![];
        for (number, kind) in [
            (TONE_NONE, ToneMap::None),
            (TONE_REINHARD, ToneMap::Reinhard),
            (TONE_ACES, ToneMap::Aces),
            (TONE_AGX, ToneMap::Agx),
        ] {
            stage.world.environment.tone_map = number;
            film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
            let exposure = counted(&rig, &stage).exposure;
            let expected = resolved(&rig, &stage).into_iter().map(|c| kind.apply_scene_linear(c * exposure));
            let (mut sum, mut squares, mut most, mut count) = (0.0, 0.0, 0.0f64, 0.0);
            for (found, expected) in layer(&rig, &stage).into_iter().zip(expected) {
                for axis in 0..3 {
                    // Beside black and white the triangle is narrower.
                    if expected[axis] < 0.002 || expected[axis] > 0.998 {
                        continue;
                    }
                    let off = f64::from(found[axis] - expected[axis]) * 1023.0;
                    (sum, squares, most, count) = (sum + off, squares + off * off, most.max(off.abs()), count + 1.0);
                }
            }
            let (mean, deviation) = (sum / count, (squares / count).sqrt());
            println!("{} {kind:?}: in steps of the display {mean:.4} off, deviation {deviation:.3}, at most {most:.3}", rig.name);
            assert!(count > 1e6);
            wrong.push(mean.abs() > 0.01);
            // A triangle of two steps and the rounding: 1/6 + 1/12 of a step squared.
            assert!((deviation - 0.5).abs() < 0.02);
            assert!(most < 1.55);
        }
        assert_eq!(wrong, [false; 4], "the dither shifts nothing");
        // Black and white are left alone.
        stage.world.views[0].settings.auto_exposure = false;
        stage.world.environment = GpuEnvironment { exposure_bias: 0.0, ..Default::default() };
        stage.world.lights.clear();
        film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
        assert!(layer(&rig, &stage).iter().all(|c| *c == Vec3::ZERO));
    });
}

/// A floor painted white, red and green under a lamp of 3000 K. If that is the white to look for, it looks as under a
/// neutral lamp, each paint within 1%. It is still warm at 4000 K, and as warm as the lamp by default. The image is also
/// what the CPU makes of the same light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn white_balance_makes_a_lamp_white() {
    Rig::each(module_path!(), "white_balance_makes_a_lamp_white", |rig| {
        let size = [320, 180];
        let camera = looking(Vec3::new(0.0, 2.0, 2.0), Vec3::ZERO);
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Off));
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        for (x, wide, [r, g, b]) in
            [(0.0, 1.0, [0.8, 0.8, 0.8]), (-10.5, 20.0, [0.45, 0.10, 0.06]), (10.5, 20.0, [0.08, 0.20, 0.04])]
        {
            let paint = GpuMaterial { base_color: [r, g, b, 1.0], roughness: 1.0, ..Default::default() };
            stage.place(cube, Vec3::new(x, -0.5, 0.0), Quat::IDENTITY, Vec3::new(wide, 1.0, 40.0), paint);
        }
        stage.world.environment = GpuEnvironment { tone_map: TONE_AGX, ..Default::default() };
        let warm_lamp = white::light(3000.0, 0.0).as_vec3();
        let settings = &mut stage.world.views[0].settings;
        (settings.taa, settings.bloom, settings.auto_exposure, settings.exposure_ev100) = (false, false, false, 9.0);
        stage.world.lights = vec![lamp(Vec3::new(0.0, 1.5, 0.0), warm_lamp * 1000.0, 20.0)];
        stage.settle(&rig);
        // The mean of 32 x 32 pixels of each paint, which leaves nothing of the dither, in steps of the display.
        let patches = |image: &[Vec3]| {
            [160, 100, 220].map(|middle: usize| {
                let at = (74..106).flat_map(|y| (middle - 16..middle + 16).map(move |x| y * 320 + x));
                at.map(|i| image[i]).sum::<Vec3>() / 1024.0 * 1023.0
            })
        };
        let mut look = |light: Vec3, temperature: f32| {
            stage.world.lights = vec![lamp(Vec3::new(0.0, 1.5, 0.0), light * 1000.0, 20.0)];
            stage.world.views[0].settings.white_temperature = temperature;
            film(&rig, &mut stage, camera, Vec2::ZERO, true);
            let shown = patches(&layer(&rig, &stage));
            let to_white = white::balance(temperature, 0.0) * counted(&rig, &stage).exposure;
            let here: Vec<_> =
                resolved(&rig, &stage).into_iter().map(|c| ToneMap::Agx.apply_linear(to_white * c)).collect();
            for (shown, here) in shown.into_iter().zip(patches(&here)) {
                assert!(((shown - here) / here).abs().max_element() < 0.01, "{shown} on the card, {here} on the CPU");
            }
            shown
        };
        let neutral_lamp = look(Vec3::ONE, 6500.0);
        let [unchanged, balanced, warm] = [6500.0, 3000.0, 4000.0].map(|t| look(warm_lamp, t));
        println!("{}: in steps of 1023, white, red and green", rig.name);
        println!("neutral lamp {neutral_lamp:.1?}\nat 3000 K {balanced:.1?}\nat 4000 K {warm:.1?}\nas it is {unchanged:.1?}");
        for (found, expected) in balanced.into_iter().zip(neutral_lamp) {
            assert!(expected.min_element() > 50.0);
            assert!(((found - expected) / expected).abs().max_element() < 0.01, "{found}, not {expected}");
        }
        assert!(balanced[0].max_element() - balanced[0].min_element() < 2.0);
        for image in [warm[0], unchanged[0]] {
            assert!(image.x > image.y + 10.0 && image.y > image.z + 10.0);
        }
        assert!(warm[0].x - warm[0].z < unchanged[0].x - unchanged[0].z);
    });
}

/// The pyramid against the formulas of the 2D bloom in 64 bits, with taps that are filtered by hand.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn bloom_matches_cpu_reference() {
    #[derive(Clone)]
    struct Image {
        size: [usize; 2],
        light: Vec<DVec3>,
    }
    impl Image {
        fn tap(&self, u: f64, v: f64) -> DVec3 {
            let (x, y) = (u * self.size[0] as f64 - 0.5, v * self.size[1] as f64 - 0.5);
            let at = |x: f64, y: f64| {
                let [x, y] = [(x, self.size[0]), (y, self.size[1])].map(|(v, n)| v.clamp(0.0, n as f64 - 1.0) as usize);
                self.light[y * self.size[0] + x]
            };
            let (left, top) = (x.floor(), y.floor());
            let row = |y: f64| at(left, y).lerp(at(left + 1.0, y), x - left);
            row(top).lerp(row(top + 1.0), y - top)
        }
        /// Each texel of an image of `size` from the taps around it, in texels of this one.
        fn filtered(&self, size: [usize; 2], texel: impl Fn(&dyn Fn(f64, f64) -> DVec3) -> DVec3) -> Self {
            let light = (0..size[0] * size[1]).map(|i| {
                let (u, v) = (((i % size[0]) as f64 + 0.5) / size[0] as f64, ((i / size[0]) as f64 + 0.5) / size[1] as f64);
                texel(&|x, y| self.tap(u + x / self.size[0] as f64, v + y / self.size[1] as f64))
            });
            Self { size, light: light.collect() }
        }
    }
    let outer = [(-2.0, -2.0), (0.0, -2.0), (-2.0, 0.0), (0.0, 0.0)];
    let threshold = 1.0;
    Rig::each(module_path!(), "bloom_matches_cpu_reference", |rig| {
        let size = [333usize, 187];
        let mut stage = Stage::new(&rig, gi_view(size.map(|v| v as u32), picture_camera(), GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[1]);
        stage.world.views[0].settings.taa = false;
        stage.settle(&rig);
        film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
        let exposure = f64::from(counted(&rig, &stage).exposure);
        let light = resolved(&rig, &stage).into_iter().map(|c| c.as_dvec3() * exposure).collect();

        let mut down = vec![Image { size, light }];
        for level in 0..6 {
            let above = &down[level];
            let half = above.size.map(|v| (v / 2).max(1));
            let next = above.filtered(half, |tap| {
                let group = |corner: (f64, f64), step: f64| {
                    let taps = [(0.0, 0.0), (step, 0.0), (0.0, step), (step, step)].map(|(x, y)| tap(corner.0 + x, corner.1 + y));
                    let weigh = |c: DVec3| if level == 0 { 1.0 / (1.0 + c.dot(DVec3::new(0.2126, 0.7152, 0.0722))) } else { 1.0 };
                    taps.iter().map(|c| *c * weigh(*c)).sum::<DVec3>() / taps.iter().map(|c| weigh(*c)).sum::<f64>()
                };
                let light = group((-1.0, -1.0), 2.0) * 0.5 + outer.map(|corner| group(corner, 2.0) * 0.125).into_iter().sum::<DVec3>();
                if level > 0 {
                    return light;
                }
                let brightness = light.max_element();
                let knee = threshold * 0.5;
                let soft = (brightness - threshold + knee).clamp(0.0, 2.0 * knee).powi(2) / (4.0 * knee + 1e-4);
                let over = soft.max(brightness - threshold);
                light * (over / (1.0 + over / 16.0) / brightness.max(1e-4))
            });
            down.push(next);
        }
        let mut glow = down[6].clone();
        for level in (1..6).rev() {
            let mut up = glow.filtered(down[level].size, |tap| {
                let around = (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y)));
                around.map(|(x, y): (i32, i32)| tap(x.into(), y.into()) * f64::from((2 - x.abs()) * (2 - y.abs())) / 16.0).sum()
            });
            up.light.iter_mut().zip(&down[level].light).for_each(|(up, down)| *up = *up * 0.6 + *down);
            glow = up;
        }
        let first = &stage.passes.post.views[0].images.as_ref().unwrap().up[0];
        let encoder = rig.device.encoder("read back");
        let words = rig.read(encoder, &[(first.texture(), horizon_gpu::TextureAspect::All, 2)]).remove(0);
        let found = halves(&words);
        assert_eq!(found.len(), glow.light.len());
        let off = found.iter().zip(&glow.light).map(|(a, b)| ((a.as_dvec3() - *b).abs() / (b.abs() + 0.01)).max_element());
        let worst = off.fold(0.0, f64::max);
        let bright = glow.light.iter().filter(|c| c.max_element() > 0.1).count();
        println!("{}: {} texels, {bright} of them glow, largest relative error {worst:.1e}", rig.name, found.len());
        assert!(bright > 1000 && worst < 0.03);

        // Below the threshold nothing glows.
        expose(&mut stage, 1e-7);
        film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
        let first = &stage.passes.post.views[0].images.as_ref().unwrap().up[0];
        let words = rig.read(rig.device.encoder("read back"), &[(first.texture(), horizon_gpu::TextureAspect::All, 2)]).remove(0);
        assert!(halves(&words).iter().all(|c| *c == Vec3::ZERO));
    });
}

/// Things that vanish and a camera that jumps, both without a word about it: `cut` stays off and nothing has a motion.
/// After the jitter has gone round twice nothing of what was there may be seen.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_jump_without_a_cut_leaves_no_ghost() {
    Rig::each(module_path!(), "a_jump_without_a_cut_leaves_no_ghost", |rig| {
        let there = picture_camera();
        let here = Camera { ..looking(Vec3::new(-4.0, 1.2, 2.0), Vec3::new(2.4, 0.8, -1.0)) };
        for vanish in [false, true] {
            let mut stage = Stage::new(&rig, gi_view([960, 540], there, GiMode::Sky));
            // Only what this remembers tells something that has vanished from a wire.
            stage.world.views[0].settings.taa_memory = true;
            stage.world.views[0].settings.reflections = false;
            set_scene(&mut stage);
            light_up(&mut stage, SCENES[0]);
            expose(&mut stage, 0.18 / 4100.0);
            stage.settle(&rig);
            for frame in 0..40 {
                film(&rig, &mut stage, there, jitter(frame), frame == 0);
            }
            let after = if vanish { there } else { here };
            if vanish {
                // The floor stays.
                stage.world.instances.truncate(1);
                stage.world.epoch += 1;
            }
            stage.world.views[0].camera = after;
            let mut left = vec![];
            for frame in 0..40 {
                film(&rig, &mut stage, after, jitter(frame), false);
                if [0, 7, 15, 39].contains(&frame) {
                    left.push(layer(&rig, &stage));
                }
            }
            // A mean over 40 frames depends a little on where in the jitter it began. That much is no ghost.
            let [clean, other] = [0, 3].map(|from| {
                for frame in 0..40 {
                    film(&rig, &mut stage, after, jitter(frame + from), frame == 0);
                }
                layer(&rig, &stage)
            });
            left.push(other);
            let [shares, much] = [4.0, 16.0].map(|steps| {
                let off = |image: &Vec<Vec3>| image.iter().zip(&clean).filter(|(a, b)| (**a - **b).abs().max_element() > steps / 255.0).count();
                left.iter().map(|image| off(image) as f32 * 100.0 / clean.len() as f32).collect::<Vec<_>>()
            });
            println!("{} vanish {vanish}: after 1, 8, 16 and 40 frames, and in two clean pictures, {shares:.3?} % are off by more than 4 of 255, {much:.3?} % by more than 16", rig.name);
            // What is as close to the ground as its own pixels are to each other can't be told from it, and fades with the mean.
            assert!(much[2] < 0.01 && much[3] < 0.01 && shares[3] < 0.1, "a ghost");
        }
    });
}

/// Where a tile reads for all its pixels with `left_tiles`, the picture is the same to the last bit, while nothing moves, while the camera walks past mirrors, and after most things have vanished.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn fewer_reads_leave_the_picture_as_it_is() {
    use crate::trial::LEFT_TILES;
    Rig::each(module_path!(), "fewer_reads_leave_the_picture_as_it_is", |rig| {
        let from = picture_camera();
        let mut stage = Stage::new(&rig, gi_view([960, 540], from, GiMode::Sky));
        stage.world.views[0].settings.taa_memory = true;
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        expose(&mut stage, 0.18 / 4100.0);
        stage.settle(&rig);
        let things = stage.world.instances.clone();
        let mut run = |tiles: f32| {
            LEFT_TILES.set(tiles);
            stage.passes.renew(&rig.gpu);
            // Nothing of the run before is left.
            stage.passes.post.views.clear();
            stage.passes.probe.renew();
            stage.world.instances = things.clone();
            stage.world.epoch += 1;
            // The rounding by chance goes by the frame's number.
            stage.frame = 1000;
            let mut pictures = vec![];
            for frame in 0..48u32 {
                let far = frame.clamp(20, 32) - 20;
                let camera = Camera { position: from.position + Vec3::new(0.03, 0.0, -0.02) * far as f32, ..from };
                if frame == 40 {
                    // The floor stays.
                    stage.world.instances.truncate(1);
                    stage.world.epoch += 1;
                }
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
                if [19, 21, 26, 32, 39].contains(&frame) || frame > 40 {
                    pictures.push(resolved(&rig, &stage));
                }
            }
            pictures
        };
        // The first one asks for pages of the shadows, which stay from then on.
        run(0.0);
        let [plain, again, every, asking] = [0.0, 0.0, 1.0, 2.0].map(&mut run);
        // Where no pixel ever finds that something has left, the pictures say nothing about `left_tiles`. So a shader that never
        // finds it has to draw others.
        let blind = crate::shaders::TAA.replace("left = has_left_near(", "left = false && has_left_near(");
        assert_ne!(blind, crate::shaders::TAA);
        crate::trial::try_shader(&blind);
        let blind = run(1.0);
        crate::trial::try_shader(crate::shaders::TAA);
        LEFT_TILES.set(LEFT_TILES.usual);
        let others = |than: &[Vec<Vec3>]| -> usize { plain.iter().zip(than).map(|(a, b)| a.iter().zip(b).filter(|(a, b)| a != b).count()).sum() };
        let [again, every, asking, blind] = [again, every, asking, blind].map(|than| others(&than));
        println!("{}: {again} pixels are others when the same is drawn twice", rig.name);
        println!("{every} and {asking} with tiles, and {blind} where nothing is found to have left");
        assert_eq!([again, every, asking], [0; 3], "{}", rig.name);
        assert!(blind > 0, "{}: nothing leaves a pixel here", rig.name);
    });
}

/// A film draws a moment again until nothing is missing in it. Each moment counts once in the antialiasing however often it is drawn, also
/// while the camera moves, and the frames after it are those of a film that had nothing to wait for.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_moment_that_is_drawn_again_counts_once() {
    Rig::each(module_path!(), "a_moment_that_is_drawn_again_counts_once", |rig| {
        let from = picture_camera();
        let mut stage = Stage::new(&rig, gi_view([960, 540], from, GiMode::Sky));
        // They and the ambient occlusion have a mean of their own over the frames.
        (stage.world.views[0].settings.reflections, stage.world.views[0].settings.gtao) = (false, false);
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        let exposure = 0.18 / 4100.0;
        expose(&mut stage, exposure);
        stage.settle(&rig);
        // The camera walks until frame 20. One moment on the way and one after it are drawn five times more, as `redraw` says.
        let mut run = |redraw: Option<Redraw>| {
            stage.passes.post.views.clear();
            let mut pictures = vec![];
            for frame in 0..30u32 {
                let camera = Camera { position: from.position + Vec3::new(0.03, 0.0, -0.02) * frame.min(20) as f32, ..from };
                stage.world.views[0].redraw = Redraw::May;
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
                let more = redraw.filter(|_| [12, 24].contains(&frame));
                for draw in 0..more.map_or(0, |_| 5) {
                    stage.world.views[0].redraw = more.unwrap();
                    // The renderer holds the jitter for one that takes the place of another.
                    let place = if more == Some(Redraw::Again) { frame } else { frame + draw + 1 };
                    film(&rig, &mut stage, camera, jitter(place), false);
                }
                if [12, 13, 24, 25, 29].contains(&frame) {
                    pictures.push(resolved(&rig, &stage).into_iter().map(|c| shown(c, exposure)).collect::<Vec<_>>());
                }
            }
            pictures
        };
        let once = run(None);
        let [again, more] = [Redraw::Again, Redraw::May].map(|redraw| run(Some(redraw)));
        let far = |than: &[Vec<Vec3>]| -> Vec<[f32; 3]> { once.iter().zip(than).map(|(a, b)| difference(a, b)).collect() };
        let [again, more] = [far(&again), far(&more)];
        println!("{}: rms, 99.9% and largest beside a film without repeats, in place of each other {again:.4?}, beside each other {more:.4?}", rig.name);
        assert!(again.iter().all(|[rms, most, _]| *rms < 0.001 && *most < 0.01), "{}: {again:?}", rig.name);
        assert!(more[0][1] > 0.02 && more[2][1] > 0.02, "{}: the repeats don't show without it, {more:?}", rig.name);
    });
}

/// Lamps that are narrower than a pixel, so that only some places of the jitter show them. Their pixels jump for ever, and
/// must not lose their history over it. A mean over forty frames still leaves some of them a swing of 8 of 255 or more, one
/// in six when this was written. The aim is none. It looks at what the antialiasing leaves through AgX without contrast, as
/// that was the curve then. The display has more of it now, which makes one in four of them.
#[test]
#[ignore = "needs a GPU"]
fn lamps_smaller_than_a_pixel_hold_still() {
    Rig::each(module_path!(), "lamps_smaller_than_a_pixel_hold_still", |rig| {
        const SIZE: [u32; 2] = [640, 360];
        let camera = looking(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        let mut stage = Stage::new(&rig, gi_view(SIZE, camera, GiMode::Off));
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], tone_map: TONE_AGX, ..Default::default() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let glows = |light: f32| GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], emissive: [light; 3], ..Default::default() };
        stage.place(cube, Vec3::new(0.0, 0.0, -0.5), Quat::IDENTITY, Vec3::new(30.0, 20.0, 0.1), glows(0.05));
        // About 1/30 m is a pixel. They are a quarter of one to a whole one wide, each somewhere else in its pixel.
        for i in 0..240 {
            let (column, row) = ((i % 20) as f32, (i / 20) as f32);
            let place = Vec3::new(column * 0.713 - 6.8, row * 0.517 - 2.8, 0.0);
            let wide = (0.25 + 0.75 * (i % 7) as f32 / 6.0) / 30.0;
            stage.place(cube, place, Quat::IDENTITY, Vec3::new(wide, wide * 3.0, 0.02), glows(if i % 2 == 0 { 2.0 } else { 60.0 }));
        }
        expose(&mut stage, 0.4);
        stage.world.views[0].settings.bloom = false;
        stage.settle(&rig);
        for memory in [false, true] {
            stage.world.views[0].settings.taa_memory = memory;
            for frame in 0..192 {
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
            }
            let mut ends = vec![(f32::MAX, 0.0f32); (SIZE[0] * SIZE[1]) as usize];
            for frame in 192..216 {
                film(&rig, &mut stage, camera, jitter(frame), false);
                for (ends, light) in ends.iter_mut().zip(resolved(&rig, &stage)) {
                    // Everything here is grey. The curve puts it 1.2 times as far from middle grey, so this undoes that.
                    let plain = 0.18 * (light.y * 0.4 / 0.18).max(1e-6).powf(1.0 / 1.2);
                    let now = shown(Vec3::splat(plain), 1.0).y;
                    *ends = (ends.0.min(now), ends.1.max(now));
                }
            }
            let lit = ends.iter().filter(|(_, most)| *most > 0.4).count();
            let swing = |steps: f32| ends.iter().filter(|(least, most)| most - least >= steps / 255.0).count();
            println!("{} memory {memory}: {lit} pixels show a lamp, {} swing by 4 of 255 or more, {} by 8, {} by 32", rig.name, swing(4.0), swing(8.0), swing(32.0));
            assert!(lit > 200 && swing(8.0) * 5 < lit && swing(32.0) == 0, "they flicker");
        }
    });
}

/// The horizons of GTAO the slow way, in 64 bits: every pixel of the depth image along 32 slices, each at its own place.
struct Dense<'a> {
    shot: &'a Shot,
    camera: Camera,
    radius: f64,
    /// Pixels that a slice may reach.
    most: f64,
}

impl Dense<'_> {
    /// Half of the view's height, in metres or 1 m away, and whether rays run side by side.
    fn tall(&self) -> (f64, bool) {
        match self.camera.projection {
            Projection3D::Perspective { fov } => ((f64::from(fov).to_radians() * 0.5).tan(), false),
            Projection3D::Orthographic { height } => (f64::from(height) * 0.5, true),
        }
    }
    /// View space at a place in pixels, or nothing for the sky. Depth is linear between the pixels of a plane, and between
    /// two surfaces there is nothing, so the nearest pixel counts.
    fn place(&self, at: DVec2) -> Option<DVec3> {
        let [width, height] = self.shot.size.map(f64::from);
        let depth = |x: f64, y: f64| {
            let (x, y) = (x.clamp(0.0, width - 1.0), y.clamp(0.0, height - 1.0));
            f64::from(self.shot.depth[(y * width + x) as usize])
        };
        let corner = (at - 0.5).floor();
        let around = [0, 1, 2, 3].map(|i| depth(corner.x + f64::from(i & 1), corner.y + f64::from(i >> 1)));
        let (least, most) = around.iter().fold((f64::MAX, 0.0f64), |(a, b), d| (a.min(*d), b.max(*d)));
        let at = if most - least > most * 0.05 { at.floor() + 0.5 } else { at };
        let corner = (at - 0.5).floor();
        let part = at - 0.5 - corner;
        let row = |y: f64| depth(corner.x, y) * (1.0 - part.x) + depth(corner.x + 1.0, y) * part.x;
        let depth = row(corner.y) * (1.0 - part.y) + row(corner.y + 1.0) * part.y;
        let (tall, parallel) = self.tall();
        let way = DVec2::new((at.x * 2.0 / width - 1.0) * width / height, 1.0 - at.y * 2.0 / height) * tall;
        let near = f64::from(self.camera.near);
        (depth > 0.0).then(|| if parallel {
            way.extend(-(f64::from(ORTHO_FAR) - depth * (f64::from(ORTHO_FAR) - near)))
        } else {
            way.extend(-1.0) * near / depth
        })
    }
    /// The share that is closed, and the open way in view space.
    fn closed(&self, pixel: [i32; 2], normal: DVec3) -> (f64, DVec3) {
        use std::f64::consts::{FRAC_PI_2, PI};
        const SLICES: usize = 32;
        const PARTS: usize = 256;
        let pixel = DVec2::new(pixel[0].into(), pixel[1].into()) + 0.5;
        let p = self.place(pixel).unwrap();
        let (tall, parallel) = self.tall();
        let (eye, away) = if parallel { (DVec3::Z, 1.0) } else { ((-p).normalize(), -p.z) };
        let wanted = self.radius * f64::from(self.shot.size[1]) * 0.5 / (tall * away);
        let (long, reach) = (wanted.min(self.most), self.radius * (self.most / wanted).min(1.0));
        let (mut seen, mut bent) = (0.0, DVec3::ZERO);
        let right = (DVec3::X - eye * eye.x).normalize();
        for slice in 0..SLICES {
            let angle = (slice as f64 + 0.5) * PI / SLICES as f64;
            let side = right * angle.cos() + eye.cross(right) * angle.sin();
            // Which way that leads in the image.
            let flat = (side.truncate() * eye.z - eye.truncate() * side.z).normalize();
            let inside = normal - normal.dot(side.cross(eye)) * side.cross(eye);
            let g = inside.dot(side).atan2(inside.dot(eye));
            let horizon = |sign: f64| {
                let least = (g + sign * FRAC_PI_2).cos();
                let mut most = least;
                for step in 1..=long as i32 {
                    let at = pixel + DVec2::new(flat.x, -flat.y) * sign * step as f64;
                    if at.min_element() < 0.0 || at.x >= self.shot.size[0].into() || at.y >= self.shot.size[1].into() {
                        break;
                    }
                    let Some(q) = self.place(at) else { continue };
                    let counts = ((reach - q.distance(p)) / (reach * 0.6)).clamp(0.0, 1.0);
                    most = most.max(least + ((q - p).normalize_or_zero().dot(eye) - least) * counts);
                }
                sign * most.clamp(-1.0, 1.0).acos()
            };
            let (low, high) = (horizon(-1.0), horizon(1.0));
            // The integral itself, and not its closed form: light by the cosine to the normal, on rings around the eye.
            for part in 0..PARTS {
                let h = low + (high - low) * (part as f64 + 0.5) / PARTS as f64;
                let way = side * h.sin() + eye * h.cos();
                let light = way.dot(inside).max(0.0) * h.sin().abs() * (high - low) / PARTS as f64;
                seen += light / SLICES as f64;
                bent += way * light / SLICES as f64;
            }
        }
        (1.0 - seen, bent.normalize_or_zero())
    }
}

/// Occlusion and bent normals of a frame, by pixel.
fn occlusion(rig: &Rig, stage: &Stage) -> Vec<[f32; 4]> {
    let texture = &stage.passes.post.views[0].images.as_ref().unwrap().occlusion.as_ref().unwrap().whole.texture;
    read(rig, texture, 1).into_iter().map(|w| w.to_le_bytes().map(|b| (f32::from(b as i8) / 127.0).max(-1.0))).collect()
}

/// What is left after four rounds of the jitter, against every pixel of the depth image along 32 slices.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn gtao_matches_dense_reference() {
    Rig::each(module_path!(), "gtao_matches_dense_reference", |rig| {
        let camera = picture_camera();
        let size = [960, 540];
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Sky));
        stage.world.views[0].settings.gtao = true;
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        stage.settle(&rig);
        let shot = stage.shoot(&rig);
        stage.world.views[0].settings.taa = true;
        for frame in 0..32 {
            film(&rig, &mut stage, camera, jitter(frame), frame == 0);
        }
        let found = occlusion(&rig, &stage);
        let radius = f64::from(OCCLUSION_RADIUS);
        let dense = Dense { shot: &shot, camera, radius, most: f64::from(size[1] as f32 * OCCLUSION_REACH) };
        let (mut errors, mut angles, mut signed, mut open) = (vec![], vec![], 0.0, 0);
        let turn = camera.rotation.as_dquat();
        for y in (3..size[1] as i32).step_by(9) {
            for x in (2..size[0] as i32).step_by(9) {
                let at = y as usize * size[0] as usize + x as usize;
                if shot.depth[at] == 0.0 {
                    assert_eq!(found[at], [0.0; 4], "the sky is open");
                    continue;
                }
                let n = from_octahedral(shot.normal[at]).normalize().as_dvec3();
                let (closed, bent) = dense.closed([x, y], turn.conjugate() * n);
                let [bx, by, bz, share] = found[at].map(f64::from);
                errors.push((share - closed).abs());
                signed += share - closed;
                if closed < 0.003 {
                    open += 1;
                    assert!(share < 0.06, "{} [{x}, {y}]: {share} is closed where nothing is", rig.name);
                }
                if closed > 0.1 {
                    angles.push((n + DVec3::new(bx, by, bz)).normalize().dot(turn * bent).clamp(-1.0, 1.0).acos().to_degrees());
                }
            }
        }
        errors.sort_by(f64::total_cmp);
        angles.sort_by(f64::total_cmp);
        let part = |v: &[f64], share: f64| v[(v.len() as f64 * share) as usize];
        let mean = signed / errors.len() as f64;
        println!(
            "{}: {} pixels, {open} of them open. Closed share off by {:.4} in the middle, {:.3} at 95% and {:.3} at most, {mean:+.4} in the mean. {} bent normals off by {:.1}° in the middle, {:.1}° at 95%",
            rig.name, errors.len(), part(&errors, 0.5), part(&errors, 0.95), errors[errors.len() - 1], angles.len(), part(&angles, 0.5), part(&angles, 0.95)
        );
        assert!(errors.len() > 3000 && open > 500 && angles.len() > 200);
        assert!(part(&errors, 0.5) < 0.02 && part(&errors, 0.95) < 0.1 && mean.abs() < 0.02);
        // The mean over the frames is rounded by lot, and the lot goes by the number of the frame. So the middle lies between 4.94
        // and 5.01 degrees, by how many frames the shapes took to load.
        assert!(part(&angles, 0.5) < 5.2 && part(&angles, 0.95) < 20.0);
    });
}

/// The occlusion of a still picture doesn't follow the jitter. Without a mean over the frames whole patches beside edges
/// change at once.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn gtao_holds_still_under_the_jitter() {
    Rig::each(module_path!(), "gtao_holds_still_under_the_jitter", |rig| {
        let camera = picture_camera();
        let mut stage = Stage::new(&rig, gi_view([960, 540], camera, GiMode::Sky));
        (stage.world.views[0].settings.gtao, stage.world.views[0].settings.taa) = (true, true);
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        stage.settle(&rig);
        let mut left_out = 0.0;
        let swing = [false, true].map(|over_frames| {
            let mut seen: Vec<[f32; 2]> = vec![];
            // Depth, and the two numbers of the normal.
            let mut surface: Vec<[[f32; 2]; 3]> = vec![];
            for frame in 0..80 {
                film(&rig, &mut stage, camera, jitter(frame), frame == 0 || !over_frames);
                if frame < 64 {
                    continue;
                }
                let found = occlusion(&rig, &stage);
                seen.resize(found.len(), [1.0, 0.0]);
                seen.iter_mut().zip(found).for_each(|(s, [.., share])| *s = [s[0].min(share), s[1].max(share)]);
                let t = &stage.targets;
                let images = [(&t.depth.texture, horizon_gpu::TextureAspect::DepthOnly, 1), (&t.gb_normal.texture, horizon_gpu::TextureAspect::All, 1)];
                let images = rig.read(rig.device.encoder("read back"), &images);
                surface.resize(seen.len(), [[f32::MAX, f32::MIN]; 3]);
                for (surface, (depth, normal)) in surface.iter_mut().zip(images[0].iter().zip(&images[1])) {
                    let part = |shift: u32| f32::from((normal >> shift) as u16 as i16) / 32767.0;
                    for (range, now) in surface.iter_mut().zip([f32::from_bits(*depth), part(0), part(16)]) {
                        *range = [range[0].min(now), range[1].max(now)];
                    }
                }
            }
            // A pixel on an edge shows one surface in some frames and another in others, and each has a share of its own.
            let one = |[depth, x, y]: &[[f32; 2]; 3]| depth[0] >= depth[1] * 0.98 && x[1] - x[0] < 0.1 && y[1] - y[0] < 0.1;
            let mut swing: Vec<f32> = seen.iter().zip(&surface).filter(|(_, at)| one(at)).map(|(s, _)| s[1] - s[0]).collect();
            left_out = 1.0 - swing.len() as f32 / seen.len() as f32;
            swing.sort_by(f32::total_cmp);
            [0.99, 0.999].map(|part| swing[(swing.len() as f64 * part) as usize])
        });
        let [alone, mean] = swing;
        println!(
            "{}: the closed share swings by {alone:.3?} for 99 and 99.9 % of the pixels, over the frames by {mean:.3?}. {:.2} % show more than one surface",
            rig.name,
            left_out * 100.0
        );
        assert!(left_out < 0.1);
        assert!(alone[1] > 0.1, "nothing to even out");
        assert!(mean[0] < 0.02 && mean[0] < 0.3 * alone[0] && mean[1] < 0.6 * alone[1]);
    });
}

/// Where a floor meets an endless wall half of the light is lost, and the mean of what is left, by the cosine to the
/// normal, is atan(2 / π) = 32.5° off the normal. The wall fades out with the radius, so both are a little less. An open
/// floor loses nothing, seen from above, along itself, or in an orthographic view.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn gtao_of_a_floor_and_a_wall() {
    Rig::each(module_path!(), "gtao_of_a_floor_and_a_wall", |rig| {
        let size = [640, 360];
        for wall in [false, true] {
            let eye = looking(Vec3::new(0.0, 1.6, 2.4), Vec3::new(0.0, 0.0, -0.2));
            let mut views = vec![eye, Camera { projection: Projection3D::Orthographic { height: 3.0 }, ..eye }];
            if !wall {
                views.push(looking(Vec3::new(0.0, 0.3, 0.0), Vec3::new(0.0, 0.2, -4.0)));
            }
            for camera in views {
                let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Sky));
                stage.world.views[0].settings.gtao = true;
                stage.world.views[0].settings.taa = false;
                let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
                stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(40.0, 1.0, 40.0), GpuMaterial::default());
                if wall {
                    stage.place(cube, Vec3::new(0.0, 10.0, -0.5), Quat::IDENTITY, Vec3::new(40.0, 20.0, 1.0), GpuMaterial::default());
                }
                stage.settle(&rig);
                let shot = stage.shoot(&rig);
                let found = occlusion(&rig, &stage);
                if !wall {
                    let most = found.iter().map(|c| c[3]).fold(0.0, f32::max);
                    let at: Vec<_> = (0..found.len()).filter(|i| found[*i][3] > 1.5 / 127.0).map(|i| [i % 640, i / 640]).collect();
                    println!("{} {:?}: an open floor has at most {most}, {} px over one step, such as {:?}", rig.name, camera.projection, at.len(), at.first());
                    assert!(most <= 1.0 / 127.0);
                    continue;
                }
                // Down the middle, to the last pixel of the wall. The floor begins under it.
                let normal = |y: usize| from_octahedral(shot.normal[y * 640 + 320]).normalize();
                let floor = (1..360).find(|y| normal(*y).y > 0.9 && normal(*y - 1).z > 0.9).unwrap();
                for (name, y, n) in [("wall", floor - 2, Vec3::Z), ("floor", floor + 1, Vec3::Y)] {
                    let [bx, by, bz, share] = found[y * 640 + 320];
                    let angle = (n + Vec3::new(bx, by, bz)).normalize().angle_between(n).to_degrees();
                    let most = f64::from(size[1] as f32 * OCCLUSION_REACH);
                    let dense = Dense { shot: &shot, camera, radius: f64::from(OCCLUSION_RADIUS), most };
                    let turn = camera.rotation.as_dquat();
                    let (closed, bent) = dense.closed([320, y as i32], turn.conjugate() * n.as_dvec3());
                    let bent = (turn * bent).angle_between(n.as_dvec3()).to_degrees();
                    println!(
                        "{} {:?}: the {name} at the edge has {share:.3} closed and is open {angle:.1}° off its normal, and by the reference {closed:.3} and {bent:.1}°",
                        rig.name, camera.projection
                    );
                    assert!((0.4..0.5).contains(&closed) && (25.0..33.0).contains(&bent), "the reference itself");
                    assert!((f64::from(share) - closed).abs() < 0.1 && (f64::from(angle) - bent).abs() < 8.0);
                }
            }
        }
    });
}

/// A camera that walks sideways past the scene, one that turns, and a ball that flies past a still one: how far the image is
/// from one with 36 samples a pixel at the same moment, and how much of that changes from frame to frame, which is what
/// shimmers. With TAA, without it, and in the strip that the ball has just left.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn moving_images_at_noon_have_no_ghosts_and_shimmer_less() {
    moving_images("moving_images_at_noon_have_no_ghosts_and_shimmer_less", SCENES[0], 0.18 / 4100.0);
}
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn moving_images_in_the_evening_have_no_ghosts_and_shimmer_less() {
    moving_images("moving_images_in_the_evening_have_no_ghosts_and_shimmer_less", SCENES[1], 0.18 / 677.0);
}
fn moving_images(test: &str, scene: (&str, f32, f32, f32), exposure: f32) {
    let label = scene.0;
    const FRAMES: u32 = 24;
    const CHECKED: u32 = 6;
    let size = [640u32, 360];
    Rig::each(module_path!(), test, |rig| {
        let mut failed = vec![];
        for motion in ["stroll", "walk", "turn", "ball"] {
            let start = picture_camera();
            let mut stage = Stage::new(&rig, gi_view(size, start, GiMode::Sky));
            set_scene(&mut stage);
            light_up(&mut stage, scene);
            expose(&mut stage, exposure);
            stage.world.views[0].settings.bloom = false;
            // The red ball of the scene, 6 px a frame.
            let ball = 1;
            let camera_at = |frame: u32| match motion {
                "stroll" => Camera { position: start.position + start.rotation * Vec3::X * 0.0021 * frame as f32, ..start },
                "walk" => Camera { position: start.position + start.rotation * Vec3::X * 0.013 * frame as f32, ..start },
                "turn" => Camera { rotation: Quat::from_rotation_y(0.0061 * frame as f32) * start.rotation, ..start },
                _ => start,
            };
            let home = stage.world.instances[ball].world[0][3];
            let step = if motion == "ball" { -0.11 } else { 0.0 };
            let set = |stage: &mut Stage, frame: u32, still: bool| {
                let x = |frame: f32| home + step * frame;
                let ball = &mut stage.world.instances[ball];
                ball.world[0][3] = x(frame as f32);
                ball.prev_world[0][3] = x(frame as f32 - if still { 0.0 } else { 1.0 });
            };
            set(&mut stage, 0, true);
            stage.settle(&rig);

            let mut images = [vec![], vec![]];
            for (taa, images) in images.iter_mut().enumerate() {
                stage.world.views[0].settings.taa = taa == 1;
                for frame in 0..FRAMES {
                    set(&mut stage, frame, false);
                    let offset = if taa == 1 { jitter(frame) } else { Vec2::ZERO };
                    film(&rig, &mut stage, camera_at(frame), offset, frame == 0);
                    if frame >= FRAMES - CHECKED {
                        let image: Vec<_> = resolved(&rig, &stage).into_iter().map(|c| shown(c, exposure)).collect();
                        let visible: Vec<GpuVisibleCluster> = stage.buffer(&rig, &stage.scene.visible_clusters);
                        let ids = read(&rig, &stage.targets.visibility.texture, 2);
                        let is_ball = |id: &[u32; 2]| id[0] != 0 && visible[id[0] as usize - 1].instance == ball as u32;
                        images.push((image, ids.as_chunks().0.iter().map(is_ball).collect::<Vec<_>>()));
                    }
                }
            }
            let references: Vec<_> = (FRAMES - CHECKED..FRAMES)
                .map(|frame| {
                    set(&mut stage, frame, true);
                    supersampled(&rig, &mut stage, camera_at(frame), 6, exposure)
                })
                .collect();

            let mut table = vec![];
            for images in &images {
                let off: Vec<Vec<Vec3>> =
                    images.iter().zip(&references).map(|((image, _), r)| image.iter().zip(r).map(|(a, b)| *a - *b).collect()).collect();
                let rms = |v: &mut dyn Iterator<Item = Vec3>| {
                    let (sum, count) = v.fold((0.0, 0), |(s, n), c| (s + f64::from(c.length_squared()) / 3.0, n + 1));
                    (sum / f64::from(count)).sqrt()
                };
                let error = rms(&mut off.iter().flatten().copied());
                let shimmer = rms(&mut off.windows(2).flat_map(|p| p[0].iter().zip(&p[1]).map(|(a, b)| *b - *a)));
                table.push([error, shimmer]);
            }
            let last = CHECKED as usize - 1;
            save(&format!("moving_{label}_{motion}_taa"), &rig, size, images[1][last].0.iter().copied());
            save(&format!("moving_{label}_{motion}_plain"), &rig, size, images[0][last].0.iter().copied());
            save(&format!("moving_{label}_{motion}_reference"), &rig, size, references[last].iter().copied());
            let [plain, taa] = [table[0], table[1]];
            println!(
                "{} {label}, {motion}: off by {:.4} with TAA and {:.4} without, shimmer {:.4} and {:.4}",
                rig.name, taa[0], plain[0], taa[1], plain[1]
            );
            if motion == "ball" {
                // What was the ball a frame or a few frames ago and is not now, two pixels away from it.
                let is_ball: Vec<_> = images[0].iter().map(|(_, is_ball)| is_ball).collect();
                let clear = |i: usize| {
                    let (x, y) = (i as i32 % 640, i as i32 / 640);
                    (-2..=2).all(|dy| (-2..=2).all(|dx| {
                        let (x, y) = ((x + dx).clamp(0, 639), (y + dy).clamp(0, 359));
                        !is_ball[last][(y * 640 + x) as usize]
                    }))
                };
                let left: Vec<usize> = (0..640 * 360).filter(|i| is_ball[..last].iter().any(|b| b[*i]) && clear(*i)).collect();
                let errors = |image: &[Vec3]| -> f64 {
                    let sum: f64 = left.iter().map(|i| f64::from((image[*i] - references[last][*i]).length_squared()) / 3.0).sum();
                    (sum / left.len() as f64).sqrt()
                };
                let worst = left.iter().map(|i| (images[1][last].0[*i] - references[last][*i]).abs().max_element()).fold(0.0, f32::max);
                let [behind, without] = [errors(&images[1][last].0), errors(&images[0][last].0)];
                println!("{} {label}: {} px the ball has left are off by {behind:.4} with TAA and {without:.4} without, at most {worst:.3}", rig.name, left.len());
                assert!(left.len() > 300);
                if behind >= without * 1.25 + 0.005 {
                    failed.push(format!("{label}: a ghost behind the ball"));
                }
            }
            if taa[0] >= plain[0] {
                failed.push(format!("{label}, {motion}: farther from the reference than without TAA"));
            }
            if taa[1] >= plain[1] * if motion == "stroll" { 0.75 } else { 1.0 } {
                failed.push(format!("{label}, {motion}: too much shimmer"));
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    });
}

/// Something with bones that stays in its place and swings to and fro in front of a still camera. The antialiasing has to know that
/// it moves, or what was there in the last frames shows through it and stands beside it as trails and dots. Where it is and was,
/// the picture is about as near to one with 36 samples a pixel as it is without antialiasing.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn bones_that_move_in_place_leave_no_trails() {
    use crate::cull::tests::with_raster::{bent, column, records};
    const FRAMES: u32 = 24;
    let (size, exposure) = ([640u32, 360], 0.18 / 4100.0);
    Rig::each(module_path!(), "bones_that_move_in_place_leave_no_trails", |rig| {
        let camera = picture_camera();
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[0]);
        expose(&mut stage, exposure);
        stage.world.views[0].settings.bloom = false;
        let mesh = column();
        let bones = mesh.rig.clone().unwrap();
        let handle = stage.cook(&mesh);
        let red = GpuMaterial { base_color: [0.7, 0.08, 0.05, 1.0], roughness: 0.8, ..Default::default() };
        stage.place(handle, Vec3::new(0.6, 1.1, 1.0), Quat::IDENTITY, Vec3::new(0.25, 0.5, 0.25), red);
        let figure = stage.world.instances.len() - 1;
        let start = figure + 1;
        stage.world.instances[figure].pose = start as u32;
        let pose = |frame: f32| records(&bones, &bent(&bones, Quat::from_rotation_z((frame * 0.15).sin() * 0.35), 1.0), frame as u32);
        stage.world.instances.extend(pose(0.0));
        let set = |stage: &mut Stage, frame: u32, still: bool| {
            let before = pose(if still { frame as f32 } else { frame as f32 - 1.0 });
            for ((place, now), before) in stage.world.instances[start..].iter_mut().zip(pose(frame as f32)).zip(before) {
                *place = GpuInstance { prev_world: before.world, ..now };
            }
        };
        set(&mut stage, 0, true);
        stage.settle(&rig);

        // Without antialiasing and with it: the last picture, and where the figure is in it or was in one of the last frames.
        let mut pictures = vec![];
        let mut near = vec![];
        for taa in [false, true] {
            stage.world.views[0].settings.taa = taa;
            near = vec![false; (size[0] * size[1]) as usize];
            for frame in 0..FRAMES {
                set(&mut stage, frame, false);
                film(&rig, &mut stage, camera, if taa { jitter(frame) } else { Vec2::ZERO }, frame == 0);
                if frame >= FRAMES - 8 {
                    let visible: Vec<GpuVisibleCluster> = stage.buffer(&rig, &stage.scene.visible_clusters);
                    let ids = read(&rig, &stage.targets.visibility.texture, 2);
                    for (near, id) in near.iter_mut().zip(ids.as_chunks::<2>().0) {
                        *near |= id[0] != 0 && visible[id[0] as usize - 1].instance == figure as u32;
                    }
                }
            }
            pictures.push(resolved(&rig, &stage).into_iter().map(|c| shown(c, exposure)).collect::<Vec<_>>());
        }
        set(&mut stage, FRAMES - 1, true);
        let reference = supersampled(&rig, &mut stage, camera, 6, exposure);
        let places: Vec<usize> = (0..near.len()).filter(|i| near[*i]).collect();
        let off = |picture: &[Vec3]| {
            let sum: f64 = places.iter().map(|i| f64::from((picture[*i] - reference[*i]).length_squared()) / 3.0).sum();
            (sum / places.len() as f64).sqrt()
        };
        let [plain, taa] = [&pictures[0], &pictures[1]].map(|picture| off(picture));
        save("bones_in_place_plain", &rig, size, pictures[0].iter().copied());
        save("bones_in_place_taa", &rig, size, pictures[1].iter().copied());
        save("bones_in_place_reference", &rig, size, reference.iter().copied());
        println!("{}: {} px where it is or was are off by {taa:.4} with TAA and {plain:.4} without", rig.name, places.len());
        assert!(places.len() > 3_000);
        assert!(taa < plain * 1.25 + 0.005, "trails: {taa} with TAA and {plain} without");
    });
}

/// Something stands still for a second in front of the ground and the sky and then goes. Its edge has been in part of the places of
/// the jitter, as a wire is, and still nothing of it may be left where it stood after three frames. Bars from a fifth of a pixel
/// to more than one stand beside it and show that this isn't paid for with wires that flicker.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_stood_still_leaves_no_outline() {
    const STILL: u32 = 64;
    const GOES: u32 = 3;
    let (size, exposure) = ([640u32, 360], 0.18 / 4100.0);
    let around = |i: usize, reach: i32| {
        let (x, y) = (i as i32 % 640, i as i32 / 640);
        (-reach..=reach).flat_map(move |dy| {
            (-reach..=reach).map(move |dx| ((y + dy).clamp(0, 359) * 640 + (x + dx).clamp(0, 639)) as usize)
        })
    };
    Rig::each(module_path!(), "what_stood_still_leaves_no_outline", |rig| {
        let camera = picture_camera();
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Sky));
        light_up(&mut stage, SCENES[0]);
        expose(&mut stage, exposure);
        stage.world.views[0].settings.bloom = false;
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let paint = |r, g, b| GpuMaterial { base_color: [r, g, b, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(80.0, 1.0, 80.0), paint(0.3, 0.3, 0.3));
        let home = Vec3::new(-0.4, 1.9, 1.0);
        stage.place(cube, home, Quat::from_rotation_z(-0.12), Vec3::new(0.5, 3.2, 0.3), paint(0.5, 0.04, 0.03));
        let thing = stage.world.instances.len() - 1;
        // The other one sways by less than a pixel before it goes, as a figure does that breathes.
        let sways = home - Vec3::X * 2.1;
        stage.place(cube, sways, Quat::from_rotation_z(-0.12), Vec3::new(0.5, 3.2, 0.3), paint(0.5, 0.04, 0.03));
        for bar in 0..11 {
            // About 1/55 m is a pixel there.
            let wide = (0.2 + 0.1 * bar as f32) / 55.0;
            let place = Vec3::new(0.7 + 0.2 * bar as f32, 1.9, 1.0);
            stage.place(cube, place, Quat::from_rotation_z(0.07), Vec3::new(wide, 3.2, 0.02), paint(0.02, 0.02, 0.02));
        }
        // A shadow has an edge of its own.
        stage.world.instances[thing..].iter_mut().for_each(|i| i.flags |= INSTANCE_NO_SHADOW);
        let set = |stage: &mut Stage, frame: u32| {
            // Six pixels a frame, from one frame to the next.
            let gone = |frame: u32| 0.11 * (frame + 1).saturating_sub(STILL) as f32;
            let sway = |frame: u32| 0.8 / 55.0 * ((frame as f32 - 15.0) * std::f32::consts::TAU / 90.0).sin();
            let before = frame.saturating_sub(1);
            let [rigid, swaying] = &mut stage.world.instances[thing..thing + 2] else { unreachable!() };
            (rigid.world[0][3], rigid.prev_world[0][3]) = (home.x - gone(frame), home.x - gone(before));
            let x = |frame: u32| sways.x + sway(frame) - gone(frame);
            (swaying.world[0][3], swaying.prev_world[0][3]) = (x(frame), x(before));
        };
        set(&mut stage, 0);
        stage.settle(&rig);

        let covered = |stage: &Stage| -> [Vec<bool>; 2] {
            let visible: Vec<GpuVisibleCluster> = stage.buffer(&rig, &stage.scene.visible_clusters);
            let ids = read(&rig, &stage.targets.visibility.texture, 2);
            let ids = ids.as_chunks::<2>().0;
            let is_thing = |id: &[u32; 2]| id[0] != 0 && (thing..thing + 2).contains(&(visible[id[0] as usize - 1].instance as usize));
            [ids.iter().map(is_thing).collect(), ids.iter().map(|id| id[0] == 0).collect()]
        };
        let picture = |stage: &Stage| -> Vec<Vec3> { resolved(&rig, stage).into_iter().map(|c| shown(c, exposure)).collect() };
        // The bars without the memory of what has gone and with it, the thing after it has gone, and the same without it.
        let mut swings = vec![];
        let mut pictures = vec![];
        let mut was = vec![false; (size[0] * size[1]) as usize];
        let (mut is, mut sky) = (was.clone(), was.clone());
        for (at, (memory, there)) in [(false, true), (true, true), (true, false)].into_iter().enumerate() {
            stage.world.views[0].settings.taa_memory = memory;
            if !there {
                stage.world.instances[thing..thing + 2]
                    .iter_mut()
                    .for_each(|i| i.flags &= !(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW));
                stage.world.epoch += 1;
            }
            let mut ends = vec![(f32::MAX, 0.0f32); was.len()];
            for frame in 0..STILL + GOES {
                set(&mut stage, frame);
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
                if there && (STILL - 16..STILL).contains(&frame) {
                    for (ends, light) in ends.iter_mut().zip(picture(&stage)) {
                        *ends = (ends.0.min(light.y), ends.1.max(light.y));
                    }
                }
                if at == 1 && frame >= STILL - 8 {
                    let [thing, nothing] = covered(&stage);
                    let seen = if frame < STILL { &mut was } else { &mut is };
                    seen.iter_mut().zip(thing).for_each(|(seen, now)| *seen |= now);
                    sky = nothing;
                }
            }
            if there {
                swings.push(ends);
            }
            pictures.push(picture(&stage));
        }
        let [_, after, clean] = &pictures[..] else { unreachable!() };
        save("outline_after", &rig, size, after.iter().copied());
        save("outline_clean", &rig, size, clean.iter().copied());
        // The edge that sways changes what is seen beside it.
        let swings: Vec<usize> = swings
            .iter()
            .map(|ends| (0..ends.len()).filter(|i| ends[*i].1 - ends[*i].0 >= 8.0 / 255.0 && !around(*i, 3).any(|k| was[k])).count())
            .collect();
        println!("{}: {} pixels swing by 8 of 255 or more without the memory, {} with it", rig.name, swings[0], swings[1]);
        let mut failed = vec![];
        for (name, over_sky) in [("ground", false), ("sky", true)] {
            // Where the ground ends, three frames can't show the same as many.
            let plain = |i: usize| around(i, 2).all(|k| sky[k] == over_sky && (clean[k] - clean[i]).abs().max_element() < 4.0 / 255.0);
            let left = |i: usize| around(i, 1).any(|k| was[k]) && !around(i, 2).any(|k| is[k]);
            let places: Vec<usize> = (0..was.len()).filter(|i| left(*i) && plain(*i)).collect();
            let off = |i: &&usize| (after[**i] - clean[**i]).abs().max_element();
            let ghosts = places.iter().filter(|i| off(i) > 6.0 / 255.0).count();
            let worst = places.iter().map(|i| off(&i)).fold(0.0, f32::max) * 255.0;
            println!("{} over the {name}: {ghosts} of {} pixels are off by more than 6 of 255, at most {worst:.1}", rig.name, places.len());
            assert!(places.len() > 100, "it has left only {} pixels over the {name}", places.len());
            if ghosts * 200 > places.len() {
                failed.push(format!("an outline over the {name}"));
            }
        }
        // About 28 more pixels of the bars swing with the memory than without it. It looks for what has gone two pixels away, and there it
        // takes the next piece of a thin bar for something that has gone. In a street and a restaurant the whole frame flickers no more
        // for it, only two places do in the evening.
        if swings[1] > swings[0] + 35 {
            failed.push("the bars flicker".to_owned());
        }
        assert!(failed.is_empty(), "{failed:?}");
    });
}

/// A bolt comes out of a dark sky within one frame. What the antialiasing remembers of that sky may not stay as a black line along the
/// bolt, and nothing of the bolt may be left right after it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_bolt_in_the_dark_has_no_black_edge() {
    Rig::each(module_path!(), "a_bolt_in_the_dark_has_no_black_edge", |rig| {
        let (size, exposure) = ([640u32, 360], 1.0 / 100.0);
        let camera = looking(Vec3::new(0.0, 20.0, 0.0), Vec3::new(0.0, 320.0, -1_000.0));
        let mut stage = Stage::new(&rig, gi_view(size, camera, GiMode::Off));
        // A black sky. Without one nothing is drawn behind the scene, and no bolt either.
        stage.world.environment = GpuEnvironment { flags: SKY_COLOR, tone_map: TONE_AGX, ..Default::default() };
        expose(&mut stage, exposure);
        stage.world.views[0].settings.bloom = false;
        stage.settle(&rig);
        let mut frame = 0;
        let mut look = |bolt: Option<crate::Bolt>, times: u32| -> [Vec<f32>; 2] {
            stage.world.bolt = bolt;
            for _ in 0..times {
                film(&rig, &mut stage, camera, jitter(frame), frame == 0);
                frame += 1;
            }
            let drawn = halves(&read(&rig, &stage.targets.hdr.texture, 2));
            [drawn, resolved(&rig, &stage)].map(|image| image.into_iter().map(luma).collect())
        };
        let [_, dark] = look(None, 24);
        assert!(dark.iter().all(|light| *light < 1.0), "the sky is dark");
        // A thin one is no wider than a pixel, and with the wide one three pixels are.
        for wide in [0.4, 6.0] {
            let piece = horizon_nature::BoltPiece { from: Vec3::new(-150.0, 700.0, 0.0), to: Vec3::new(100.0, 100.0, 0.0), strong: 1.0, wide };
            let bolt = crate::Bolt { at: Vec3::new(0.0, 0.0, -1_000.0), pieces: vec![piece], light: 400.0, glow: 0.0 };
            for (name, times) in [("first", 1), ("second", 1), ("tenth", 8)] {
                let [drawn, shown] = look(Some(bolt.clone()), times);
                let beside: Vec<usize> = (0..drawn.len()).filter(|pixel| drawn[*pixel] > 0.5).collect();
                assert!(beside.len() > 300, "only {} pixels have some of its light", beside.len());
                let darker = beside.iter().filter(|pixel| shown[**pixel] < 0.6 * drawn[**pixel]).count();
                println!("{}: {darker} of {} pixels are too dark in the {name} frame of a bolt {wide} m wide", rig.name, beside.len());
                assert!(darker * 100 <= beside.len(), "{darker} pixels are too dark in the {name} frame of a bolt {wide} m wide");
            }
            let [_, after] = look(None, 1);
            let left = after.iter().filter(|light| **light > 1.0).count();
            assert_eq!(left, 0, "pixels show the bolt {wide} m wide after it has gone");
        }
    });
}

/// Small warm lights in the dark while the camera moves. The filter that puts the nine pixels
/// around together goes past the brightest of them, and there the tone curve would make a lamp of a glint, first of its red and then
/// of its green. So nothing gets brighter than what is drawn, and the hue stays the same from frame to frame.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_warm_glint_keeps_its_color_in_motion() {
    Rig::each(module_path!(), "a_warm_glint_keeps_its_color_in_motion", |rig| {
        const SIZE: [u32; 2] = [640, 360];
        const EXPOSURE: f32 = 0.3;
        // A hundred times as bright as middle grey.
        const WARM: Vec3 = Vec3::new(60.0, 37.0, 18.0);
        let start = Vec3::new(0.0, 0.0, 10.0);
        let mut stage = Stage::new(&rig, gi_view(SIZE, looking(start, Vec3::ZERO), GiMode::Off));
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], tone_map: TONE_AGX, ..Default::default() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let of = |light: Vec3| GpuMaterial { base_color: [0.05, 0.05, 0.05, 1.0], roughness: 1.0, emissive: light.into(), ..Default::default() };
        stage.place(cube, Vec3::new(0.0, 0.0, -0.5), Quat::IDENTITY, Vec3::new(40.0, 30.0, 0.1), of(Vec3::splat(0.05)));
        // About 1/30 m is a pixel. They are one to four of them wide, each somewhere else in its pixel.
        for i in 0..240 {
            let place = Vec3::new((i % 20) as f32 * 0.713 - 6.8, (i / 20) as f32 * 0.517 - 2.8, 0.0);
            stage.place(cube, place, Quat::IDENTITY, Vec3::new((1 + i % 4) as f32 / 30.0, 0.1, 0.02), of(WARM));
        }
        expose(&mut stage, EXPOSURE);
        stage.world.views[0].settings.bloom = false;
        stage.settle(&rig);
        // More than a pixel a frame, as the filter counts for nothing where the mean is long.
        let step = Vec3::new(1.3, 0.4, 0.0) / 30.0;
        let (mut hues, mut over) = (vec![], 0.0f32);
        for frame in 0..24 {
            let moved = step * frame as f32;
            film(&rig, &mut stage, looking(start + moved, moved), jitter(frame), frame == 0);
            if frame < 8 {
                continue;
            }
            let drawn = halves(&read(&rig, &stage.targets.hdr.texture, 2)).into_iter().fold(Vec3::ZERO, Vec3::max);
            let left = resolved(&rig, &stage);
            over = left.iter().fold(over, |most, light| most.max((*light / drawn).max_element()));
            // A single pixel that is far too bright shall count for its color and not for everything.
            let sum = left.iter().filter(|light| light.x > 5.0).map(|light| light.min(WARM * 10.0)).sum::<Vec3>();
            hues.push(sum.x / sum.y);
        }
        let jump = hues.windows(2).map(|two| (two[1] / two[0] - 1.0).abs()).fold(0.0, f32::max);
        println!("{}: red against green {hues:.3?}, at most {:.2} % from one frame to the next, a pixel up to {over:.2} times as bright as the brightest that is drawn", rig.name, jump * 100.0);
        assert!(hues[0] > 1.1, "nothing warm is seen, {hues:?}");
        // The filter that keeps the history sharp goes past the brightest too, by 9 % here. That is seen by nobody in a light this
        // bright. Without the limit in the shader it is more than a thousand times.
        assert!(over < 1.2, "{}: a pixel is {over:.2} times as bright as all that is drawn", rig.name);
        assert!(jump < 0.08, "{}: the hue jumps by {:.1} % in a frame", rig.name, jump * 100.0);
    });
}

/// The camera walks up to things that are drawn finer the nearer they are. No frame on the way has a step that can be seen: what a
/// frame changes besides the walk itself is what it changes against the same walk with everything in its finest level.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn levels_of_detail_change_unseen_on_a_walk() {
    const FRAMES: u32 = 60;
    /// A twentieth between black and white, on the display.
    const SEEN: f32 = 0.05;
    let (size, exposure) = ([640u32, 360], 0.18 / 4100.0);
    Rig::each(module_path!(), "levels_of_detail_change_unseen_on_a_walk", |rig| {
        let start = picture_camera();
        let back = start.rotation * Vec3::Z;
        // From 14 m to 2 m before where the picture is usually taken.
        let camera_at = |frame: u32| Camera { position: start.position + back * (14.0 - 16.0 * frame as f32 / FRAMES as f32), ..start };
        let walk = |threshold_px: f32| -> Vec<Vec<Vec3>> {
            let mut stage = Stage::new(&rig, gi_view(size, camera_at(0), GiMode::Sky));
            set_scene(&mut stage);
            light_up(&mut stage, SCENES[0]);
            expose(&mut stage, exposure);
            let settings = &mut stage.world.views[0].settings;
            (settings.bloom, settings.taa, settings.threshold_px) = (false, false, threshold_px);
            stage.settle(&rig);
            (0..FRAMES)
                .map(|frame| {
                    film(&rig, &mut stage, camera_at(frame), Vec2::ZERO, frame == 0);
                    resolved(&rig, &stage).into_iter().map(|light| shown(light, exposure)).collect()
                })
                .collect()
        };
        let (usual, finest) = (walk(1.0), walk(0.1));
        let off: Vec<Vec<Vec3>> = usual.iter().zip(&finest).map(|(a, b)| a.iter().zip(b).map(|(a, b)| *a - *b).collect()).collect();
        let steps: Vec<f32> = off
            .windows(2)
            .map(|two| {
                let seen = two[0].iter().zip(&two[1]).filter(|(a, b)| (**b - **a).abs().max_element() > SEEN).count();
                100.0 * seen as f32 / two[0].len() as f32
            })
            .collect();
        let mut sorted = steps.clone();
        sorted.sort_by(f32::total_cmp);
        let (middle, worst) = (sorted[sorted.len() / 2], sorted[sorted.len() - 1]);
        let at = steps.iter().position(|step| *step == worst).unwrap() + 1;
        println!("{}: {middle:.3} % of the pixels change by themselves in a usual frame, and {worst:.3} % in the worst, which is frame {at}", rig.name);
        for (name, image) in [("before", &usual[at - 1]), ("after", &usual[at]), ("finest", &finest[at])] {
            save(&format!("level_step_{name}"), &rig, size, image.iter().copied());
        }
        assert!(off.iter().flatten().any(|off| off.max_element() > 0.0), "{}: both walks have the same levels", rig.name);
        // Edges are drawn in whole pixels here, so some change in every frame. A step is a frame that has many more of them.
        assert!(worst < 3.0 * middle + 0.3, "{}: frame {at} has a step", rig.name);
    });
}
