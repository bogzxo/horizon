//! Materials that no light falls on and that look the same at any exposure.

use super::*;

const SIZE: [u32; 2] = [320, 180];

/// Avatars were black by day, because their colour was taken for a light of 1 cd/m². A ball of each colour in front of the camera,
/// at noon, in the evening and by the light of the moon. Its colour is the one it has, and it doesn't change how bright the rest is.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn unlit_colours_are_the_same_by_day_and_at_night() {
    Rig::each(module_path!(), "unlit_colours_are_the_same_by_day_and_at_night", |rig| {
        // The same colour as the screen has it, and as light.
        let linear = |shown: Vec3| shown.powf(2.2);
        let colours = [Vec3::splat(0.5), Vec3::new(0.7, 0.4, 0.3), Vec3::splat(0.1), Vec3::ZERO];
        let night = ("night", 40.0, 50.0, 0.0);
        for (curve, name) in [(TONE_ACES, "ACES"), (TONE_AGX, "AgX"), (TONE_NONE, "none")] {
            for scene in [SCENES[0], SCENES[1], night] {
                let mut means = vec![];
                for colour in colours {
                    let camera = picture_camera();
                    let mut stage = Stage::new(&rig, gi_view(SIZE, camera, GiMode::Sky));
                    settings(&mut stage).bloom = false;
                    set_scene(&mut stage);
                    light_up(&mut stage, scene);
                    let world = &mut stage.world.environment;
                    world.tone_map = curve;
                    if scene.0 == "night" {
                        // Of the moon.
                        (world.sun_color, world.sky_intensity) = ([0.25; 3], 2.5e-6);
                    }
                    let ball = stage.cook(&primitives::sphere(1.0, 48));
                    let material = GpuMaterial {
                        base_color: linear(colour).extend(1.0).into(),
                        shader_class: CLASS_UNLIT,
                        flags: MATERIAL_SHOWN,
                        ..Default::default()
                    };
                    stage.place(ball, camera.position + camera.rotation * Vec3::NEG_Z * 3.0, Quat::IDENTITY, Vec3::splat(0.6), material);
                    stage.settle(&rig);
                    // The first frame after a cut has to be right as well.
                    for cut in [true, false, false] {
                        film(&rig, &mut stage, camera, Vec2::ZERO, cut);
                        let picture = layer(&rig, &stage);
                        let middle = |i: usize| {
                            let (x, y) = (i % SIZE[0] as usize, i / SIZE[0] as usize);
                            x.abs_diff(SIZE[0] as usize / 2) < 12 && y.abs_diff(SIZE[1] as usize / 2) < 12
                        };
                        let ball: Vec<Vec3> = (0..picture.len()).filter(|i| middle(*i)).map(|i| picture[i]).collect();
                        let found = ball.iter().sum::<Vec3>() / ball.len() as f32;
                        println!("{} {name} {}: {colour} comes out as {found}", rig.name, scene.0);
                        assert!((found - colour).abs().max_element() < 0.03, "{found} for {colour} at {} with {name}", scene.0);
                    }
                    means.push(counted(&rig, &stage).mean);
                }
                let apart = means.iter().map(|mean| (mean - means[0]).abs()).fold(0.0, f32::max);
                println!("{} {name} {}: the exposure is within {apart:.4} stops for all colours", rig.name, scene.0);
                assert!(apart < 0.02, "{means:?}");
            }
        }
    });
}

/// Without the mark the colour is light, as many tests of the renderer have it, and nothing of all this is there.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_world_without_such_colours_has_no_pass_for_them() {
    Rig::each(module_path!(), "a_world_without_such_colours_has_no_pass_for_them", |rig| {
        let mut stage = Stage::new(&rig, gi_view(SIZE, picture_camera(), GiMode::Sky));
        set_scene(&mut stage);
        light_up(&mut stage, SCENES[1]);
        let ball = stage.cook(&primitives::sphere(1.0, 48));
        let material = GpuMaterial { shader_class: CLASS_UNLIT, base_color: [1.0; 4], ..Default::default() };
        stage.place(ball, Vec3::Y * 2.0, Quat::IDENTITY, Vec3::ONE, material);
        stage.settle(&rig);
        film(&rig, &mut stage, picture_camera(), Vec2::ZERO, true);
        assert!(!stage.passes.post.shown.is_made());
        assert!(stage.passes.post.views[0].shown.is_none());
    });
}

fn settings(stage: &mut Stage) -> &mut crate::Settings3D {
    &mut stage.world.views[0].settings
}
