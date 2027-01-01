//! The rules of fog: what it hides, where the sun reaches it, near and far, that it stands still, that it lies in front of
//! glass, and that a closed room is dark.

use glam::{Mat4, Quat, Vec3, Vec4Swizzles};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use crate::gi::tests::{bake, block, noon, run, volume, walls};
use crate::light::tests::{Shot, Stage, gi_view, lamp, looking};
use crate::raster::hardware::rig::Rig;
use crate::trial::FOG_BEHIND;
use crate::view::{ViewInputs, gpu_view};
use crate::{Camera, GiMode, Weather3D};

const SIZE: [u32; 2] = [320, 180];
const SUN_SHADOWS: u32 = 4;
const SUN: f32 = 1000.0;

/// Black things that give no light, so all of the picture is fog.
fn black(rig: &Rig, camera: Camera, blocks: &[(Vec3, Vec3)], environment: GpuEnvironment) -> Stage {
    let mut stage = Stage::new(rig, gi_view(SIZE, camera, GiMode::Off));
    let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
    let material = GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
    for (low, high) in blocks {
        stage.place(cube, (*low + *high) * 0.5, Quat::IDENTITY, (*high - *low) * 0.5, material);
    }
    stage.world.environment = environment;
    stage.settle(rig);
    stage
}

/// Where each pixel lies in the world. Nothing for the sky.
fn places(stage: &Stage, shot: &Shot) -> Vec<Option<Vec3>> {
    let view = &stage.world.views[0];
    let gpu = gpu_view(view, &ViewInputs { frame: 1, size: SIZE, ..Default::default() });
    let back = Mat4::from_cols_array_2d(&gpu.inv_view_proj);
    let place = |(i, depth): (usize, &f32)| {
        let at = glam::Vec2::new((i as u32 % SIZE[0]) as f32 + 0.5, (i as u32 / SIZE[0]) as f32 + 0.5);
        let ndc = at / glam::Vec2::new(SIZE[0] as f32, SIZE[1] as f32) * glam::Vec2::new(2.0, -2.0) + glam::Vec2::new(-1.0, 1.0);
        let far = back * glam::Vec4::new(ndc.x, ndc.y, *depth, 1.0);
        (*depth > 0.0).then(|| far.xyz() / far.w + view.camera.position)
    };
    shot.depth.iter().enumerate().map(place).collect()
}

/// Turn from dark foliage toward a sun gap without cutting the temporal history.
/// A small tinted smoke pocket lies in the same field. When the fog of the
/// whole scene goes to zero the pocket must still be visible on its own.
#[test]
#[ignore = "needs a 3D device"]
fn turn_under_a_crown_keeps_the_sun_gap_in_place() {
    Rig::portable(module_path!(), "turn_under_a_crown_keeps_the_sun_gap_in_place", |rig| {
        let mut stage = shaft(&rig);
        let to = stage.world.views[0].camera;
        let from = looking(to.position, Vec3::new(4.0, 1.5, 2.0));
        stage.world.views[0].camera = from;
        stage.world.views[0].previous = from;
        stage.world.fog_volumes.push(crate::FogVolume3D {
            shape: crate::FogShape3D::Sphere,
            position: Vec3::new(0.0, 1.5, 0.0),
            color: Vec3::new(0.3, 0.6, 1.0),
            size: Vec3::splat(2.0),
            density: 0.09,
            ..Default::default()
        });
        run(&rig, &mut stage, 48);
        for step in 1..=6 {
            let view = &mut stage.world.views[0];
            view.previous = view.camera;
            view.camera = Camera { rotation: from.rotation.slerp(to.rotation, step as f32 / 6.0), ..to };
            stage.shoot(&rig);
        }
        stage.world.views[0].previous = to;
        let turned = stage.shoot(&rig);
        run(&rig, &mut stage, 80);
        let settled = stage.shoot(&rig);
        let band = |shot: &Shot, x: usize| {
            (80..100).flat_map(|y| (x - 4..x + 4).map(move |u| shot.hdr[y * 320 + u])).sum::<Vec3>() / 160.0
        };
        let peak = band(&settled, 160).z;
        let now = band(&turned, 160).z;
        let shade = band(&turned, 110).z.max(band(&turned, 210).z);
        stage.world.environment.fog_density = 0.0;
        run(&rig, &mut stage, 48);
        let pocket = band(&stage.shoot(&rig), 160);
        println!("{} gap {now}, settled {peak}, shade {shade}, local only {pocket:?}", rig.name);
        assert!(peak > 0.1 && (now - peak).abs() < peak * 0.2);
        assert!(shade < peak * 0.04);
        assert!(pocket.z > 0.1 && pocket.z > 2.0 * pocket.x);
    });
}

/// Crossing a sphere through its centre gives the same optical depth as
/// crossing a box of the same width. The unlit corners tell the shapes apart.
#[test]
#[ignore = "needs a 3D device"]
fn local_fog_obeys_shape_and_extinction_without_background_fog() {
    Rig::portable(module_path!(), "local_fog_obeys_shape_and_extinction_without_background_fog", |rig| {
        use crate::{FogShape3D, FogVolume3D};
        let wall = (Vec3::new(-30.0, -30.0, -18.0), Vec3::new(30.0, 30.0, -17.0));
        let env = GpuEnvironment { ambient: [1.0; 3], ..Default::default() };
        let mut count = Vec::new();
        for shape in [FogShape3D::Box, FogShape3D::Sphere] {
            let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::NEG_Z), &[wall], env);
            stage.world.fog_volumes.push(FogVolume3D {
                shape, position: Vec3::new(0.0, 0.0, -9.0), size: Vec3::splat(4.0),
                density: 0.18, edge_fade: 0.25, color: Vec3::new(0.25, 0.5, 1.0),
                ..Default::default()
            });
            run(&rig, &mut stage, 80);
            let shot = stage.shoot(&rig);
            let centre = shot.hdr[90 * 320 + 160];
            let pixels = shot.hdr.iter().filter(|p| p.z > 0.05).count();
            println!("{} {shape:?} centre {centre:?} pixels {pixels}", rig.name);
            // The mean weight within each soft edge is half.
            let expected = 1.0 - (-0.18_f32 * 3.5).exp();
            assert!((centre.z - expected).abs() < 0.07);
            assert!((centre.x * 4.0 - centre.z).abs() < 0.01 && (centre.y * 2.0 - centre.z).abs() < 0.01);
            assert!(shot.hdr[0].z < 0.001);
            count.push(pixels);
        }
        assert!(count[0] > count[1] && count[1] > 100);
    });
}

/// One half of the street has a roof over it. The other half still sees the sky.
#[test]
#[ignore = "needs a 3D device"]
fn a_roof_excludes_weather_but_keeps_local_smoke() {
    Rig::portable(module_path!(), "a_roof_excludes_weather_but_keeps_local_smoke", |rig| {
        let wall = (Vec3::new(-30.0, -30.0, -18.0), Vec3::new(30.0, 30.0, -17.0));
        let environment = GpuEnvironment {
            ambient: [1.0; 3], fog_color: [1.0; 3], fog_density: 0.10, fog_height: 100.0, ..Default::default()
        };
        let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::NEG_Z), &[wall], environment);
        let mut roof = crate::cover::Cover::default();
        roof.follow(glam::Vec2::ZERO);
        while let Some(cell) = roof.next_cell() {
            roof.tell(cell, (cell.place().x < 1.0).then_some(4.0));
        }
        stage.world.weather = Some(Weather3D { cover: Some(std::sync::Arc::new(roof)), ..Default::default() });
        run(&rig, &mut stage, 48);
        let shot = stage.shoot(&rig);
        let left = shot.hdr[90 * 320 + 60];
        let right = shot.hdr[90 * 320 + 260];
        assert!(left.max_element() < 0.03 && right.min_element() > 0.4, "roof {left:?}, street {right:?}");
        stage.world.fog_volumes.push(crate::FogVolume3D {
            position: Vec3::new(-5.0, 0.0, -8.0), size: Vec3::new(9.0, 4.0, 4.0),
            density: 0.22, edge_fade: 0.25, color: Vec3::new(0.25, 0.5, 1.0), ..Default::default()
        });
        run(&rig, &mut stage, 60);
        let smoke = stage.shoot(&rig).hdr[90 * 320 + 60];
        assert!(smoke.z > 0.12 && smoke.z > 3.0 * smoke.x, "local smoke {smoke:?}");
    });
}

/// A dense, neutral medium in front of a bright amber lamp. Test the HDR
/// response before display mapping so its shoulder cannot hide a clipped red channel.
#[test]
#[ignore = "needs a 3D device"]
fn dense_fog_keeps_a_bright_lamps_color_and_gradient() {
    Rig::portable(module_path!(), "dense_fog_keeps_a_bright_lamps_color_and_gradient", |rig| {
        let wall = (Vec3::new(-30.0, -30.0, -18.0), Vec3::new(30.0, 30.0, -17.0));
        let env = GpuEnvironment {
            fog_color: [1.0; 3], fog_density: 0.12, fog_height: 100.0, ..Default::default()
        };
        let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::NEG_Z), &[wall], env);
        let rgb = Vec3::new(1.0, 0.5, 0.25);
        stage.world.lights = vec![lamp(Vec3::new(0.0, 0.0, -8.0), rgb * 160_000.0, 12.0)];
        run(&rig, &mut stage, 80);
        let shot = stage.shoot(&rig);
        let peak = shot.hdr.iter().map(|p| p.x).fold(0.0_f32, f32::max);
        let mut changes = 0;
        let mut previous = -1.0;
        for x in 160..260 {
            let value = shot.hdr[90 * 320 + x];
            assert!(value.is_finite() && value.min_element() >= 0.0);
            if value.x > 0.1 {
                assert!((value / value.x - rgb).abs().max_element() < 0.012);
            }
            if value.x != previous { changes += 1; }
            previous = value.x;
        }
        println!("{} lamp peak {peak}, {changes} distinct steps in 100 pixels", rig.name);
        assert!(peak > 100.0 && peak < 60_000.0 && changes > 90);
    });
}

/// Every pixel against the sum over 300 steps along the line of sight, with the camera above the thick fog and inside of it.
#[test]
#[ignore = "needs a 3D device"]
fn fog_transmittance_matches_the_integral() {
    Rig::portable(module_path!(), "fog_transmittance_matches_the_integral", |rig| {
        let (density, height, falloff) = (0.04, 1.0, 0.35);
        for eye in [Vec3::new(0.0, 6.0, 30.0), Vec3::new(0.0, 0.7, 30.0)] {
            let environment = GpuEnvironment {
                ambient: [1.0; 3],
                fog_color: [1.0; 3],
                fog_density: density,
                fog_height: height,
                fog_falloff: falloff,
                ..Default::default()
            };
            let ground = (Vec3::new(-80.0, -1.0, -80.0), Vec3::new(80.0, 0.0, 80.0));
            let tower = (Vec3::new(-6.0, 0.0, -4.0), Vec3::new(2.0, 14.0, 0.0));
            let mut stage = black(&rig, looking(eye, Vec3::new(0.0, 4.0, 0.0)), &[ground, tower], environment);
            let shot = stage.shoot(&rig);
            let (mut worst, mut seen) = (0.0f32, 0);
            for (found, place) in shot.hdr.iter().zip(places(&stage, &shot)) {
                let Some(place) = place else { continue };
                let steps = 300;
                let depth: f32 = (0..steps)
                    .map(|i| eye.lerp(place, (i as f32 + 0.5) / steps as f32).y)
                    .map(|y| (-falloff * (y - height).max(0.0)).exp())
                    .sum::<f32>()
                    * density
                    * eye.distance(place)
                    / steps as f32;
                worst = worst.max((found.x - (1.0 - (-depth).exp())).abs());
                seen += 1;
            }
            println!("{:6} from {eye}: at most {worst:.4} off over {seen} pixels", rig.name);
            assert!(seen > 20_000 && worst < 0.01, "{worst} over {seen} pixels");
        }
    });
}

/// A roof with a hole of 1 m in the middle, and the sun right above it.
fn shaft(rig: &Rig) -> Stage {
    let blocks = [
        (Vec3::new(-8.0, -1.0, -8.0), Vec3::new(8.0, 0.0, 8.0)),
        (Vec3::new(-8.0, 0.0, -8.0), Vec3::new(8.0, 3.2, -6.0)),
        (Vec3::new(-8.0, 3.0, -8.0), Vec3::new(-0.5, 3.2, 8.0)),
        (Vec3::new(0.5, 3.0, -8.0), Vec3::new(8.0, 3.2, 8.0)),
        (Vec3::new(-0.6, 3.0, -8.0), Vec3::new(0.6, 3.2, -0.5)),
        (Vec3::new(-0.6, 3.0, 0.5), Vec3::new(0.6, 3.2, 8.0)),
    ];
    let environment = GpuEnvironment {
        sun_direction: [0.0, -1.0, 0.0],
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [SUN; 3],
        flags: SUN_SHADOWS,
        fog_color: [1.0; 3],
        fog_density: 0.05,
        fog_height: 100.0,
        ..Default::default()
    };
    black(rig, looking(Vec3::new(0.0, 1.5, 5.0), Vec3::new(0.0, 1.5, 0.0)), &blocks, environment)
}

#[test]
#[ignore = "needs a 3D device"]
fn light_shaft_stops_at_a_shadow() {
    Rig::portable(module_path!(), "light_shaft_stops_at_a_shadow", |rig| {
        let mut stage = shaft(&rig);
        run(&rig, &mut stage, 60);
        let shot = stage.shoot(&rig);
        // The outer two look past the shaft at the wall behind it, under the roof all the way.
        let mean = |x: u32| (80..100).map(|y| shot.hdr[(y * SIZE[0] + x) as usize].x).sum::<f32>() / 20.0;
        let (lit, left, right) = (mean(SIZE[0] / 2), mean(110), mean(SIZE[0] - 110));
        // One metre of light, seen from the side through 4.5 m of fog.
        let expected = SUN / (4.0 * std::f32::consts::PI) * (1.0 - (-0.05f32).exp()) * (-0.05f32 * 4.5).exp();
        println!("{:6} the shaft has {lit:.3}, {expected:.3} on paper, beside it {left:.4} and {right:.4}", rig.name);
        assert!((lit / expected - 1.0).abs() < 0.15, "{lit} instead of {expected}");
        assert!(left.max(right) < lit * 0.02, "{left} and {right} beside {lit}");
    });
}

/// From under a roof of 100 m, a wall stands 1500 m away in the sun. The haze between has the light of the sun, not half of
/// it as the air in the volume.
#[test]
#[ignore = "needs a 3D device"]
fn haze_behind_the_volume_has_its_own_light() {
    Rig::portable(module_path!(), "haze_behind_the_volume_has_its_own_light", |rig| {
        let (density, edge, wall) = (0.0008f32, 100.0f32, 1500.0f32);
        let blocks = [
            (Vec3::new(-150.0, 20.0, -edge), Vec3::new(150.0, 21.0, 60.0)),
            (Vec3::new(-900.0, -900.0, -wall - 10.0), Vec3::new(900.0, 900.0, -wall)),
        ];
        let environment = GpuEnvironment {
            sun_direction: [0.0, -1.0, 0.0],
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [SUN; 3],
            flags: SUN_SHADOWS,
            fog_color: [1.0; 3],
            fog_density: density,
            fog_height: 10_000.0,
            ..Default::default()
        };
        let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::new(0.0, 0.0, -10.0)), &blocks, environment);
        run(&rig, &mut stage, 60);
        let shot = stage.shoot(&rig);
        let middle = |y: u32| (150..170).map(move |x| (y * SIZE[0] + x) as usize);
        let is = (85..95).flat_map(middle).map(|i| shot.hdr[i].x).sum::<f32>() / 200.0;
        let left = |metres: f32| (-density * metres).exp();
        let expected = SUN / (4.0 * std::f32::consts::PI) * (left(edge) - left(wall));
        println!("{:6} the haze has {is:.2}, {expected:.2} on paper", rig.name);
        assert!((is / expected - 1.0).abs() < 0.08, "{is} instead of {expected}");
    });
}

/// Rain hangs in shafts from 55 m on. A lamp 15 m away lights the fog in front of them and not them, so a black wall behind them gets no
/// brighter from the rain at night. By day the light is the same everywhere, and the shafts are as bright as the haze.
#[test]
#[ignore = "needs a 3D device"]
fn rain_shafts_have_no_light_from_lamps_in_front_of_them() {
    Rig::portable(module_path!(), "rain_shafts_have_no_light_from_lamps_in_front_of_them", |rig| {
        let wall = (Vec3::new(-300.0, -300.0, -160.0), Vec3::new(300.0, 300.0, -150.0));
        let look = |ambient: f32, lamps: Vec<GpuLight>, [rain, wind]: [f32; 2]| {
            let environment = GpuEnvironment {
                ambient: [ambient; 3],
                fog_color: [1.0; 3],
                fog_density: 0.003,
                fog_height: 10_000.0,
                ..Default::default()
            };
            let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::new(0.0, 0.0, -10.0)), &[wall], environment);
            stage.world.lights = lamps;
            stage.world.weather = Some(Weather3D { rain, ..Default::default() });
            stage.world.wind = crate::wind::Wind { strength: wind, time: 5.0, ..Default::default() };
            run(&rig, &mut stage, 60);
            let shot = stage.shoot(&rig);
            shot.hdr.iter().map(|light| light.x).sum::<f32>() / shot.hdr.len() as f32
        };
        let weathers = [[0.0, 0.0], [1.0, 0.0], [1.0, 0.7]];
        let night = weathers.map(|weather| look(0.0, vec![lamp(Vec3::new(2.0, 1.0, -15.0), Vec3::splat(4_000.0), 14.0)], weather));
        let day = weathers.map(|weather| look(100.0, vec![], weather));
        println!("{:6} night {night:.4?}, day {day:.3?}, dry, in calm rain and in a storm", rig.name);
        assert!(night[0] > 0.01 && day[0] > 1.0, "there is no light to compare");
        assert!(night[1..].iter().all(|rain| (rain / night[0] - 1.0).abs() < 0.05), "a lamp in front lights the shafts, {night:?}");
        assert!(day[1..].iter().all(|rain| *rain > day[0] * 1.1), "the shafts can't be seen by day, {day:?}");
    });
}

/// A black pane 40 m away, and a clear one. The fog in front of the first is all there is to see but for its mirror image of
/// the grey sky, and the second changes nothing about the fog.
#[test]
#[ignore = "needs a 3D device"]
fn fog_lies_in_front_of_glass() {
    Rig::portable(module_path!(), "fog_lies_in_front_of_glass", |rig| {
        let density = 0.03f32;
        let environment = GpuEnvironment {
            sun_direction: [0.0, -1.0, 0.0],
            ambient: [1.0; 3],
            fog_color: [1.0; 3],
            fog_density: density,
            fog_height: 10_000.0,
            ..Default::default()
        };
        let wall = (Vec3::new(-90.0, -90.0, -81.0), Vec3::new(90.0, 90.0, -80.0));
        let mut stage = black(&rig, looking(Vec3::ZERO, Vec3::new(0.0, 0.0, -10.0)), &[wall], environment);
        stage.world.views[0].settings.glass_layers = 2;
        let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
        for (x, opacity) in [(-12.0, 1.0), (12.0, 0.0)] {
            let tint = 1.0 - opacity;
            let glass = GpuMaterial {
                base_color: [tint, tint, tint, 1.0],
                shader_class: CLASS_GLASS,
                opacity,
                roughness: 0.0,
                ior: 1.5,
                ..Default::default()
            };
            stage.place(cube, Vec3::new(x, 0.0, -40.0), Quat::IDENTITY, Vec3::new(8.0, 12.0, 0.01), glass);
            stage.world.instances.last_mut().unwrap().flags |= crate::glass::instance_flags([&glass]);
        }
        stage.settle(&rig);
        run(&rig, &mut stage, 40);
        let shot = stage.shoot(&rig);
        // Both sides of a pane reflect 4 % of a sky of 1 straight on.
        let mirrored = 2.0 * 0.04 / 1.04;
        let fog = |metres: f32| 1.0 - (-density * metres).exp();
        // The panes stand halfway to the wall.
        let places = places(&stage, &shot);
        let look = |x: f32| {
            let away = |i: &usize| places[*i].map_or(f32::MAX, |p| p.distance(Vec3::new(2.0 * x, 0.0, -80.0)));
            let i = (0..places.len()).min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
            (shot.hdr[i].x, places[i].unwrap().length())
        };
        let ((black, far), (clear, _)) = (look(-12.0), look(12.0));
        let front = fog(far * 0.5);
        let expected = front + (1.0 - front) * mirrored;
        let seen = fog(far) * (1.0 - mirrored) + front * mirrored + (1.0 - front) * mirrored;
        println!("{:6} black {black:.3}, {expected:.3} on paper, clear {clear:.3}, {seen:.3} on paper", rig.name);
        assert!((black - expected).abs() < 0.02, "{black} instead of {expected}");
        assert!((clear - seen).abs() < 0.02, "{clear} instead of {seen}");
    });
}

#[test]
#[ignore = "needs a 3D device"]
fn still_fog_does_not_flicker() {
    Rig::portable(module_path!(), "still_fog_does_not_flicker", |rig| {
        let mut stage = shaft(&rig);
        run(&rig, &mut stage, 60);
        let mut last = stage.shoot(&rig).hdr;
        let (mut worst, mut brightest) = (0.0f32, 0.0f32);
        for _ in 0..120 {
            let next = stage.shoot(&rig).hdr;
            for (a, b) in last.iter().zip(&next) {
                worst = worst.max((a.x - b.x).abs());
                brightest = brightest.max(b.x);
            }
            last = next;
        }
        println!("{:6} from frame to frame at most {:.2} % of the brightest", rig.name, worst / brightest * 100.0);
        assert!(worst < brightest * 0.02, "{worst} of {brightest}");
    });
}

/// From a day to a night at once, as when somebody picks another preset. The mean over 20 frames would have the day in it for 250 more.
#[test]
#[ignore = "needs a 3D device"]
fn fog_forgets_the_day_when_night_comes_at_once() {
    Rig::portable(module_path!(), "fog_forgets_the_day_when_night_comes_at_once", |rig| {
        let mut stage = shaft(&rig);
        stage.world.environment.sun_color = [90_000.0; 3];
        run(&rig, &mut stage, 40);
        stage.world.environment.sun_color = [3.0; 3];
        run(&rig, &mut stage, 5);
        let mean = |stage: &mut Stage| stage.shoot(&rig).hdr.iter().map(|c| c.x).sum::<f32>() / (SIZE[0] * SIZE[1]) as f32;
        let soon = mean(&mut stage);
        run(&rig, &mut stage, 400);
        let late = mean(&mut stage);
        println!("{:6} {soon:.5} after 6 frames of the night, {late:.5} after 400", rig.name);
        assert!((soon / late - 1.0).abs() < 0.2, "{soon} soon after the day, {late} in the end");
    });
}

/// Two ways to draw the same fog: with light behind walls, and with none there.
const WAYS: [f32; 2] = [0.0, 1.0];

/// While nothing moves nobody sees that the fog behind walls and the ground has no light, and there is a good part of it.
#[test]
#[ignore = "needs a 3D device"]
fn fog_behind_walls_is_left_out_unseen() {
    Rig::portable(module_path!(), "fog_behind_walls_is_left_out_unseen", |rig| {
        let [all, seen] = WAYS.map(|way| {
            FOG_BEHIND.set(way);
            let mut stage = shaft(&rig);
            run(&rig, &mut stage, 100);
            let hdr = stage.shoot(&rig).hdr;
            let volume = stage.passes.fog.views[0].as_ref().unwrap().volumes[(stage.frame & 1) as usize].texture().clone();
            let words = rig.read(rig.device.encoder("read back"), &[(&volume, horizon_gpu::TextureAspect::All, 2)]).remove(0);
            let dark = words.as_chunks::<2>().0.iter().filter(|[_, b]| b >> 16 == 0).count();
            (hdr, dark as f32 / (words.len() / 2) as f32)
        });
        FOG_BEHIND.set(FOG_BEHIND.usual);
        let brightest = all.0.iter().map(|c| c.x).fold(0.0, f32::max);
        let off = all.0.iter().zip(&seen.0).map(|(a, b)| (a.x - b.x).abs()).fold(0.0, f32::max);
        println!("{:6} {:.1} % of the fog left out, at most {:.3} % of the brightest off", rig.name, seen.1 * 100.0, off / brightest * 100.0);
        assert!(all.1 == 0.0 && seen.1 > 0.2, "{} and {}", all.1, seen.1);
        assert!(off < brightest * 0.01, "{off} of {brightest}");
    });
}

/// A pillar hides the shaft of light until the camera steps to the side, and another time the camera turns to it. The frames after
/// that are as close to the picture that stays in the end as with light behind the pillar.
#[test]
#[ignore = "needs a 3D device"]
fn fog_that_comes_into_view_does_not_flicker() {
    Rig::portable(module_path!(), "fog_that_comes_into_view_does_not_flicker", |rig| {
        let eye = Vec3::new(0.0, 1.5, 5.0);
        let ahead = looking(eye, Vec3::new(0.0, 1.5, 0.0));
        let ways = [
            ("a step", ahead, looking(eye + Vec3::X * 2.0, Vec3::new(2.0, 1.5, 0.0))),
            ("a turn", looking(eye, Vec3::new(4.0, 1.5, 2.0)), ahead),
        ];
        for (name, from, to) in ways {
            let [all, seen] = WAYS.map(|way| {
                FOG_BEHIND.set(way);
                let mut stage = shaft(&rig);
                if name == "a step" {
                    let material = GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
                    let cube = stage.world.instances[0].mesh;
                    stage.place(cube, Vec3::new(0.0, 1.5, 2.5), Quat::IDENTITY, Vec3::new(0.6, 1.5, 0.1), material);
                }
                stage.world.views[0].camera = from;
                stage.world.views[0].previous = from;
                stage.settle(&rig);
                run(&rig, &mut stage, 60);
                let mut frames = vec![];
                // The camera takes three frames for it.
                for frame in 1..=120 {
                    let part = (frame as f32 / 3.0).min(1.0);
                    let view = &mut stage.world.views[0];
                    view.previous = view.camera;
                    view.camera = Camera {
                        position: from.position.lerp(to.position, part),
                        rotation: from.rotation.slerp(to.rotation, part),
                        ..to
                    };
                    let hdr = stage.shoot(&rig).hdr;
                    if frame >= 3 {
                        frames.push(hdr);
                    }
                }
                frames
            });
            FOG_BEHIND.set(FOG_BEHIND.usual);
            let count = all.len();
            let last: Vec<f32> = (0..all[0].len()).map(|at| all[count - 16..].iter().map(|frame| frame[at].x).sum::<f32>() / 16.0).collect();
            let brightest = last.iter().copied().fold(0.0, f32::max);
            let off = |frames: &[Vec<Vec3>], at: usize| {
                let mut each: Vec<f32> = frames[at].iter().zip(&last).map(|(a, b)| (a.x - b).abs() / brightest * 100.0).collect();
                each.sort_by(f32::total_cmp);
                [each[each.len() * 99 / 100], each[each.len() - 1]]
            };
            for at in [0, 1, 2, 4, 8, 16, 32, count - 1] {
                let [usual, other] = [off(&all, at), off(&seen, at)];
                println!("{:6} {name}, {at} frames later: 99 % and all pixels are off by {usual:.2?} % of the brightest, and {other:.2?} % with nothing behind", rig.name);
                assert!(other[0] < usual[0] + 2.0 && other[1] < usual[1] + 10.0, "{name}, {at} frames later: {other:?} instead of {usual:?}");
            }
        }
    });
}

/// Noon outside, fog everywhere, and a room without a window.
#[test]
#[ignore = "needs a 3D device"]
fn fog_in_a_closed_room_is_dark() {
    Rig::portable(module_path!(), "fog_in_a_closed_room_is_dark", |rig| {
        let mut paper = noon();
        paper.blocks = walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.25);
        paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), Vec3::splat(0.7)));
        paper.volumes = vec![volume(Vec3::new(-3.5, -0.5, -3.0), Vec3::new(3.5, 3.5, 3.0))];
        let mean = |eye: Vec3, at: Vec3| {
            let mut stage = paper.stage(&rig, looking(eye, at));
            let environment = &mut stage.world.environment;
            (environment.fog_color, environment.fog_density, environment.fog_height) = ([1.0; 3], 0.05, 100.0);
            stage.settle(&rig);
            bake(&rig, &mut stage);
            // Until the probes were there the sky lit the room, and the fog keeps 5 % less of that in each frame.
            run(&rig, &mut stage, 100);
            let all = stage.shoot(&rig).hdr;
            all.iter().map(|c| c.max_element()).fold(0.0, f32::max)
        };
        let inside = mean(Vec3::new(2.4, 1.7, 2.0), Vec3::new(-2.0, 0.6, -2.0));
        let outside = mean(Vec3::new(12.0, 1.7, 2.0), Vec3::new(20.0, 1.7, 2.0));
        println!("{:6} {inside:.2} inside at most, {outside:.1} outside", rig.name);
        assert!(inside < outside * 0.005, "{inside} inside, {outside} outside");
    });
}

#[test]
fn the_places_in_a_froxel_cover_it() {
    let mut all: Vec<_> = (0..16).map(super::jitter).collect();
    assert!(all.iter().flatten().all(|v| (-0.5..=0.5).contains(v)));
    all.sort_by(|a, b| a[0].total_cmp(&b[0]));
    all.dedup();
    assert_eq!(all.len(), 16);
    let sum = all.iter().fold([0.0f32; 3], |s, j| [s[0] + j[0], s[1] + j[1], s[2] + j[2]]);
    assert!(sum.iter().all(|s| (s / 16.0).abs() < 0.06), "{sum:?}");
}

#[test]
fn fog_history_has_the_same_half_life_at_different_frame_rates() {
    let keep = |hz: i32| (1.0 - super::fresh_share(100, Some(1.0 / hz as f32))).powi(hz);
    for hz in [24, 30, 60, 90, 120, 144, 240] {
        assert!((keep(hz) - keep(60)).abs() < 1.0e-5);
    }
    for seconds in [None, Some(0.0), Some(-1.0), Some(f32::NAN), Some(f32::INFINITY)] {
        assert_eq!(super::fresh_share(0, seconds), 1.0);
        assert_eq!(super::fresh_share(1, seconds), 1.0);
        assert!((super::fresh_share(100, seconds) - super::FRESH).abs() < 1.0e-6);
    }
    assert!(super::fresh_share(100, Some(1.0)) < 0.27);
}
