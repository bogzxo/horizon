//! What the sky's tables say about daylight, and that they belong to the frame that reads them.

use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;

use super::*;
use crate::clouds::Clouds;
use crate::frame::{FRAME, Step};
use crate::light::tests::{NOON_LUX, Stage, looking, sun_from, texels};
use crate::raster::hardware::rig::Rig;
use crate::{GiMode, Settings3D, View3D};

fn stage(rig: &Rig, height: f32) -> Stage {
    let camera = looking(Vec3::new(0.0, height, 0.0), Vec3::new(0.0, height + 3.0, -10.0));
    let settings = Settings3D { gi: GiMode::Sky, ..Default::default() };
    Stage::new(rig, View3D { extent: [320, 180], camera, previous: camera, cut: false, settings, ..Default::default() })
}

fn daylight(elevation: f32) -> GpuEnvironment {
    GpuEnvironment {
        sun_direction: sun_from(elevation, 90.0),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [NOON_LUX; 3],
        sky_intensity: 1.0,
        gi_intensity: 1.0,
        gi_mode: GiMode::Sky as u32,
        flags: SKY_ATMOSPHERE,
        ..Default::default()
    }
}

/// Needs no card, so a mistake in the bolt shows wherever the tests run.
#[test]
fn the_sky_with_a_bolt_is_a_valid_shader() {
    use horizon_gpu::naga::{front::wgsl, valid};
    let source = DRAW.source();
    let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let mut validator = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all());
    validator.validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    let (_, bolt) = module.types.iter().find(|(_, ty)| ty.name.as_deref() == Some("Bolt")).unwrap();
    assert_eq!(bolt.inner.size(module.to_ctx()) as usize, size_of::<bolt::GpuBolt>());
}

/// The sky's light after the step that has to make it.
fn light(rig: &Rig, stage: &mut Stage) -> GpuSkyLight {
    let encoder = stage.record(rig, &[Step::LightMasks], |_, _| ());
    rig.device.submit(encoder);
    stage.buffer(rig, &stage.scene.sky.light)[0]
}

/// `sky_irradiance`
fn irradiance(light: &GpuSkyLight, n: Vec3) -> Vec3 {
    let basis = [
        1.0, n.y, n.z, n.x, n.x * n.y, n.y * n.z, 3.0 * n.z * n.z - 1.0, n.x * n.z, n.x * n.x - n.y * n.y,
    ];
    light.sh.iter().zip(basis).map(|(sh, b)| Vec3::new(sh[0], sh[1], sh[2]) * b).sum()
}
fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Lux on level ground, by the height of the sun, are those of a clear day.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_clear_day_has_the_light_of_one() {
    Rig::each(module_path!(), "a_clear_day_has_the_light_of_one", |rig| {
        let mut stage = stage(&rig, 2.0);
        // Red over blue is 1.34 for daylight of 5500 K and 1.63 for 5000 K, and the sun overhead is between them.
        for (elevation, sun, sky, red_over_blue) in [
            (90.0, 88_000.0..91_000.0, 6_000.0..25_000.0, 1.34..1.63),
            (45.0, 75_000.0..90_000.0, 5_000.0..22_000.0, 1.45..2.0),
            (10.0, 25_000.0..65_000.0, 1_500.0..12_000.0, 2.2..7.5),
            (2.0, 1_000.0..25_000.0, 300.0..4_000.0, 4.5..300.0),
        ] {
            stage.world.environment = daylight(elevation);
            let light = light(&rig, &mut stage);
            let direct = Vec3::from(light.sun);
            let from_sky = irradiance(&light, Vec3::Y);
            println!(
                "{} sun at {elevation}°: {direct:.0} lux across it, {from_sky:.0} lux from the sky, ground {:.0} cd/m²",
                rig.name,
                Vec3::from(light.ground)
            );
            assert!(sun.contains(&luminance(direct)), "{direct}");
            assert!(sky.contains(&luminance(from_sky)), "{from_sky}");
            // The mean of what was measured under clear skies (IES, 1984).
            let measured = 800.0 + 15_500.0 * elevation.to_radians().sin().sqrt();
            if elevation > 5.0 {
                assert!((luminance(from_sky) / measured - 1.0).abs() < 0.35, "{from_sky} for {measured}");
            }
            assert!(red_over_blue.contains(&(direct.x / direct.z)), "{direct}");
            if elevation > 5.0 {
                assert!(from_sky.z > from_sky.x * 1.3, "the sky is blue: {from_sky}");
            }
        }
        for (elevation, most) in [(-3.0, 800.0), (-20.0, 1.0)] {
            stage.world.environment = daylight(elevation);
            let light = light(&rig, &mut stage);
            let from_sky = luminance(irradiance(&light, Vec3::Y));
            println!("{} sun at {elevation}°: {from_sky:.3} lux from the sky", rig.name);
            assert_eq!(light.sun, [0.0; 3], "the ground hides it");
            assert!((0.0..most).contains(&from_sky));
        }
    });
}

/// The nine numbers against the sum over the sky map, for surfaces that face every way.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn irradiance_is_the_sum_over_the_sky_map() {
    Rig::each(module_path!(), "irradiance_is_the_sum_over_the_sky_map", |rig| {
        let mut stage = stage(&rig, 2.0);
        for elevation in [70.0, 20.0, 4.0] {
            stage.world.environment = daylight(elevation);
            let light = light(&rig, &mut stage);
            let map = texels(&rig, &stage.scene.sky.sky_map);
            assert_eq!(map.len(), 64 * 64);
            let ways = (0..64 * 64).map(|i| {
                let p = (glam::Vec2::new((i % 64) as f32, (i / 64) as f32) + 0.5) / 32.0 - 1.0;
                let up = 1.0 - p.x.abs() - p.y.abs();
                let fold = (-up).max(0.0);
                let d = Vec3::new(p.x - fold.copysign(p.x), up, p.y - fold.copysign(p.y));
                // Of an octahedron's face, seen from the middle.
                let part = (1.0f32 / 32.0).powi(2) / d.length().powi(3);
                (d.normalize(), part)
            });
            let ways: Vec<_> = ways.collect();
            let whole: f32 = ways.iter().map(|w| w.1).sum();
            assert!((whole / (4.0 * std::f32::consts::PI) - 1.0).abs() < 0.01, "{whole}");
            let mean = luminance(irradiance(&light, Vec3::Y));
            let mut worst = 0f32;
            for n in [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::new(0.6, 0.7, -0.3).normalize()] {
                let sum: Vec3 = ways.iter().zip(&map).map(|((d, part), c)| *c * (d.dot(n).max(0.0) * part)).sum();
                let found = irradiance(&light, n);
                worst = worst.max((luminance(found) - luminance(sum)).abs() / mean);
            }
            println!("{} sun at {elevation}°: at most {:.1}% of the light from above is wrong", rig.name, worst * 100.0);
            assert!(worst < 0.1);
        }
    });
}

/// A frame reads its own sun, not that of the last one, and every kind of sky follows on every other.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_change_of_sky_shows_in_its_own_frame() {
    Rig::each(module_path!(), "a_change_of_sky_shows_in_its_own_frame", |rig| {
        let plain = |flags| GpuEnvironment { flags, sky_intensity: 500.0, sun_color: [7.0, 8.0, 9.0], ..daylight(30.0) };
        let kinds = [
            ("morning", daylight(8.0)),
            ("noon", daylight(80.0)),
            ("one colour", plain(SKY_COLOR | 0x00_80_ff << SKY_COLOR_SHIFT)),
            ("no sky", plain(SKY_NONE)),
        ];
        let make = |rig: &Rig| {
            let mut stage = stage(rig, 2.0);
            // Its memory goes on for a hundred frames after the last page has come, and has nothing to do with the sky.
            stage.world.views[0].settings.gtao = false;
            let ball = stage.cook(&horizon_nanite::mesh3d::primitives::sphere(1.0, 24));
            stage.place(ball, Vec3::new(0.0, 3.2, -4.0), Quat::IDENTITY, Vec3::ONE, GpuMaterial::default());
            stage
        };
        let alone = kinds.map(|(_, environment)| {
            let mut stage = make(&rig);
            stage.world.environment = environment;
            stage.settle(&rig);
            stage.shoot(&rig)
        });
        for i in 0..4 {
            for j in 0..4 {
                assert_eq!(i == j, alone[i].hdr == alone[j].hdr, "{} and {}", kinds[i].0, kinds[j].0);
            }
        }
        let mut stage = make(&rig);
        stage.settle(&rig);
        for at in [0, 1, 0, 2, 1, 3, 2, 3, 0, 3, 1, 2, 0] {
            stage.world.environment = kinds[at].1;
            let shot = stage.shoot(&rig);
            let differ = shot.hdr.iter().zip(&alone[at].hdr).filter(|(a, b)| a != b);
            let most = differ.clone().map(|(a, b)| ((*a - *b).abs() / b.max(Vec3::splat(1.0e-3))).max_element()).fold(0.0, f32::max);
            let ground = shot.depth.iter().zip(&alone[at].depth).filter(|(a, b)| a != b).count();
            // Some pixels turn out one step of a half float apart now and then on DX12. Another sun would change all of them.
            assert!(
                most < 1.0e-3,
                "{} {} after another sky: {} pixels differ, by {most:.2e} at most, {ground} in depth",
                rig.name, kinds[at].0, differ.count()
            );
            if at == 3 {
                assert_eq!(light(&rig, &mut stage).sun, [7.0, 8.0, 9.0], "without a sky nothing dims the sun");
                assert!(shot.hdr.iter().zip(&shot.depth).all(|(c, d)| *d > 0.0 || *c == Vec3::ZERO));
            }
            if at == 2 {
                let color = Vec3::new(1.0, 128.0 / 255.0, 0.0) * 500.0;
                let sky = shot.hdr.iter().zip(&shot.depth).filter(|(_, d)| **d == 0.0);
                assert!(sky.clone().count() > 10_000);
                assert!(sky.into_iter().all(|(c, _)| (*c - color).abs().max_element() < 0.3));
            }
        }
        println!("{}: {} steps in a frame, and each kind of sky after each other", rig.name, FRAME.len());
    });
}

/// Something black far away takes on the colour of the air before it, and nothing near does.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn air_lies_before_what_is_far_away() {
    Rig::each(module_path!(), "air_lies_before_what_is_far_away", |rig| {
        let mut last = 0.0;
        for distance in [50.0, 400.0, 3_000.0, 20_000.0] {
            let mut stage = stage(&rig, 2.0);
            let wall = stage.cook(&horizon_nanite::mesh3d::primitives::cuboid(Vec3::ONE));
            let black = GpuMaterial { base_color: [0.0, 0.0, 0.0, 1.0], shader_class: CLASS_UNLIT, ..Default::default() };
            let size = Vec3::new(distance * 4.0, distance * 4.0, distance * 0.01);
            stage.place(wall, Vec3::new(0.0, 0.0, -distance * 1.005), Quat::IDENTITY, size, black);
            stage.world.environment = daylight(40.0);
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let middle = shot.hdr[(shot.size[1] / 2 * shot.size[0] + shot.size[0] / 2) as usize];
            println!("{} {distance} m: {middle:.1} cd/m² of air", rig.name);
            assert!(shot.depth.iter().all(|d| *d > 0.0));
            if distance < atmosphere_start() {
                assert_eq!(middle, Vec3::ZERO);
            } else {
                assert!(luminance(middle) > last * 2.0 && middle.z > middle.x, "{middle}");
                last = luminance(middle);
            }
        }
    });
}
fn atmosphere_start() -> f32 {
    assert!(SKY_LIGHT.contains("const AIR_FROM = 60.0;"));
    60.0
}

/// A bolt stands in the sky behind what is nearer, and the frame after it has nothing of it left.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_bolt_is_seen_in_the_sky_and_gone_in_the_next_frame() {
    Rig::each(module_path!(), "a_bolt_is_seen_in_the_sky_and_gone_in_the_next_frame", |rig| {
        let camera = looking(Vec3::new(0.0, 20.0, 0.0), Vec3::new(0.0, 220.0, -1_000.0));
        let settings = Settings3D { gi: GiMode::Off, gtao: false, reflections: false, taa: false, ..Default::default() };
        let view = View3D { extent: [320, 180], camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(&rig, view);
        // It hides the left half of the picture.
        let wall = stage.cook(&horizon_nanite::mesh3d::primitives::cuboid(Vec3::ONE));
        stage.place(wall, Vec3::new(-100.0, 20.0, -50.0), Quat::IDENTITY, Vec3::new(200.0, 400.0, 1.0), GpuMaterial::default());
        stage.world.environment = daylight(20.0);
        stage.settle(&rig);
        let mut look = |bolt: Option<crate::Bolt>| {
            stage.world.bolt = bolt;
            stage.shoot(&rig).hdr.iter().map(|light| luminance(*light)).collect::<Vec<_>>()
        };
        let before = look(None);
        let at = |x: f32| crate::Bolt {
            at: Vec3::new(x, 0.0, -1_000.0),
            pieces: [[900.0, 400.0], [400.0, 0.0]]
                .map(|[from, to]| horizon_nature::BoltPiece { from: Vec3::Y * from, to: Vec3::Y * to, strong: 1.0, wide: 1.0 })
                .to_vec(),
            light: 200_000.0,
            glow: 0.0,
        };
        let seen = look(Some(at(300.0)));
        let brighter: Vec<usize> = (0..seen.len()).filter(|pixel| seen[*pixel] > before[*pixel] + 5_000.0).collect();
        assert!((60..1_500).contains(&brighter.len()), "{} pixels are brighter", brighter.len());
        // From its foot to where it leaves the top of the picture, with a pixel and a half to both sides for its width.
        let clip = crate::view::view_projection(&camera, 320.0 / 180.0, glam::Vec2::ZERO);
        let [foot, top] = [0.0, 900.0].map(|y| (clip.project_point3(Vec3::new(300.0, y, -1_000.0)).x * 0.5 + 0.5) * 320.0);
        let (left, right) = (foot.min(top) - 1.5, foot.max(top) + 1.5);
        let beside = brighter.iter().filter(|pixel| !(left..right).contains(&((*pixel % 320) as f32 + 0.5))).count();
        assert_eq!(beside, 0, "pixels are brighter outside of {left:.1} to {right:.1}, where it strikes");
        let behind = look(Some(at(-300.0)));
        assert!(behind.iter().zip(&before).all(|(now, before)| (now - before).abs() <= 0.01 * before + 1.0), "the wall hides it");
        assert!(look(None) == before, "something of it is left");
    });
}

/// Where the ground of a scene ends, the sky below the horizon shows. It begins there with the haze of the sky above, so that no
/// edge stands along the horizon, by day, in the evening, in fog and under clouds.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_sky_has_no_edge_at_the_horizon() {
    Rig::each(module_path!(), "the_sky_has_no_edge_at_the_horizon", |rig| {
        let camera = looking(Vec3::new(0.0, 12.0, 0.0), Vec3::new(0.0, 12.0, -10.0));
        let settings = Settings3D { gi: GiMode::Off, gtao: false, reflections: false, taa: false, bloom: false, ..Default::default() };
        let view = View3D { extent: [320, 180], camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(&rig, view);
        for (name, elevation, cover, fog) in
            [("noon", 50.0, 0.0, 0.0), ("evening", 6.0, 0.0, 0.0), ("evening with fog", 6.0, 0.0, 0.002), ("overcast", 40.0, 0.95, 0.0)]
        {
            stage.world.environment = GpuEnvironment { fog_density: fog, fog_falloff: 0.1, fog_color: [1.0; 3], ..daylight(elevation) };
            stage.world.clouds = Clouds { cover, ..Default::default() };
            stage.settle(&rig);
            let hdr = stage.shoot(&rig).hdr;
            let row = |at: usize| {
                let sum: Vec3 = hdr[at * 320..(at + 1) * 320].iter().copied().sum();
                sum / 320.0
            };
            // The horizon is between the rows 89 and 90, and a row is a third of a degree.
            let (above, below) = (row(88), row(91));
            let jump = (below / above).to_array().map(|part| part.ln().abs()).into_iter().fold(0.0, f32::max);
            println!("{} {name}: {above:.0} above the horizon, {below:.0} below it", rig.name);
            assert!(jump < 0.15, "{name}: the sky jumps from {above} to {below}");
        }
    });
}

/// Single clouds end a little below the horizon. They don't hang down from it as streaks of light, and from a hill no line of clear
/// sky lies between them and the haze.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn clouds_do_not_hang_below_the_horizon() {
    Rig::each(module_path!(), "clouds_do_not_hang_below_the_horizon", |rig| {
        let camera = looking(Vec3::new(0.0, 130.0, 0.0), Vec3::new(0.0, 130.0, -10.0));
        let settings = Settings3D { gi: GiMode::Off, gtao: false, reflections: false, taa: false, bloom: false, ..Default::default() };
        let view = View3D { extent: [640, 360], camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(&rig, view);
        for (elevation, cover) in [(50.0, 0.35), (50.0, 0.5), (8.0, 0.35)] {
            stage.world.environment = daylight(elevation);
            stage.world.clouds = Clouds { cover, ..Default::default() };
            stage.settle(&rig);
            let hdr = stage.shoot(&rig).hdr;
            let light = |row: usize| hdr[row * 640..(row + 1) * 640].iter().map(|light| luminance(*light)).collect::<Vec<_>>();
            // How far a pixel is from the middle of the two that are 24 pixels to its sides, for the brightness of the row. What the
            // sun does to the sky changes slowly from side to side, and a cloud doesn't.
            let streaks = |row: usize| {
                let row = light(row);
                let mean = row.iter().sum::<f32>() / 640.0;
                (24..616).map(|x| (row[x] - 0.5 * (row[x - 24] + row[x + 24])).abs() / mean).fold(0.0, f32::max)
            };
            // The horizon is between the rows 179 and 180, and a row is a sixth of a degree.
            let (above, below) = (streaks(174), streaks(210));
            let means: Vec<f32> = (170..196).map(|row| light(row).iter().sum::<f32>() / 640.0).collect();
            let line = means.windows(3).map(|of| (of[1] / (0.5 * (of[0] + of[2]))).ln().abs()).fold(0.0, f32::max);
            println!("{} at {elevation} with {cover}: {above:.3} above the horizon, {below:.4} five degrees below it, a row {line:.4} from its neighbours", rig.name);
            assert!(above > 0.05, "no clouds are there to be seen, {above}");
            assert!(below < 0.01, "clouds hang down as streaks, {below}");
            assert!(line < 0.04, "a line lies along the horizon, {line}");
        }
    });
}

/// The night has a moon and stars. The stars turn with the time, and when the moon takes over from the sun the sky doesn't jump.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_night_has_a_moon_and_stars() {
    Rig::each(module_path!(), "the_night_has_a_moon_and_stars", |rig| {
        // The moon is at 10 degrees in the east, where the camera looks a little to the side of it.
        let camera = looking(Vec3::new(0.0, 2.0, 0.0), Vec3::new(10.0, 5.5, -3.0));
        let settings = Settings3D { gi: GiMode::Off, gtao: false, reflections: false, taa: false, bloom: false, ..Default::default() };
        let view = View3D { extent: [640, 360], camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(&rig, view);
        let night = |stars: Quat| GpuEnvironment {
            // As bright as the engine's moon is where it takes over.
            sun_color: [0.36, 0.42, 0.5],
            sun_cos_radius: 0.55f32.to_radians().cos(),
            flags: SKY_ATMOSPHERE | SUN_IS_MOON,
            stars: stars.into(),
            ..daylight(10.0)
        };
        let mut look = |environment: GpuEnvironment| {
            stage.world.environment = environment;
            stage.settle(&rig);
            stage.shoot(&rig).hdr.iter().map(|light| luminance(*light)).collect::<Vec<_>>()
        };
        let middle = |pixels: &[f32]| {
            let mut sorted = pixels[..640 * 150].to_vec();
            sorted.sort_by(f32::total_cmp);
            sorted[sorted.len() / 2]
        };
        let plain = look(GpuEnvironment { stars: [0.0; 4], ..night(Quat::IDENTITY) });
        let first = look(night(Quat::IDENTITY));
        let later = look(night(Quat::from_rotation_y(0.3)));
        let sky = middle(&plain);
        let of = |with: &[f32]| -> Vec<usize> { (0..with.len()).filter(|at| with[*at] > plain[*at] + 0.03).collect() };
        let (stars, turned) = (of(&first), of(&later));
        let stay = stars.iter().filter(|at| turned.contains(at)).count();
        println!("{} night sky {sky:.4} cd/m2, {} and {} pixels with a star, {stay} in both", rig.name, stars.len(), turned.len());
        assert!((200..6_000).contains(&stars.len()) && stay * 5 < stars.len(), "{} stars, {stay} stay", stars.len());
        // The moon is the brightest thing and no white hole.
        let moon = plain.iter().copied().fold(0.0, f32::max);
        assert!((3.0..12.0).contains(&moon), "{moon}");
        // The last of the sun's twilight, 10 degrees below the horizon and on the other side.
        let dusk = middle(&look(GpuEnvironment { flags: SKY_ATMOSPHERE, ..daylight(-10.0) }));
        println!("{} twilight {dusk:.4} cd/m2 before the moon takes over", rig.name);
        assert!((sky / dusk).ln().abs() < 1.6, "the sky jumps from {dusk} to {sky}");
    });
}

/// Clouds throw their shadows on the land, which go with them. Taken over all of it the sun is as bright as the shares say.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn shadows_of_clouds_go_over_the_land() {
    Rig::each(module_path!(), "shadows_of_clouds_go_over_the_land", |rig| {
        let camera = looking(Vec3::new(0.0, 900.0, 0.0), Vec3::new(0.0, 0.0, -300.0));
        let settings = Settings3D { gi: GiMode::Off, gtao: false, reflections: false, taa: false, ..Default::default() };
        let view = View3D { extent: [320, 180], camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(&rig, view);
        let land = stage.cook(&horizon_nanite::mesh3d::primitives::cuboid(Vec3::ONE));
        stage.place(land, Vec3::NEG_Y, Quat::IDENTITY, Vec3::new(20_000.0, 2.0, 20_000.0), GpuMaterial::default());
        stage.world.environment = GpuEnvironment { flags: SKY_NONE, ..daylight(60.0) };
        stage.settle(&rig);
        let mut look = |clouds: Clouds| -> Vec<f32> {
            stage.world.clouds = clouds;
            let shot = stage.shoot(&rig);
            assert!(shot.depth.iter().all(|depth| *depth > 0.0));
            shot.hdr.iter().map(|light| luminance(*light)).collect()
        };
        let clear = look(Clouds::default());
        let some = Clouds { cover: 0.5, ..Default::default() };
        let (mut least, mut most, mut mean) = (f32::MAX, 0.0f32, 0.0);
        // The land under the view is too small for a mean, so the clouds go on until enough of them have passed.
        let ways = 12;
        for way in 0..ways {
            let now = look(Clouds { gone: [f64::from(way) * 3_100.0, f64::from(way) * -1_700.0], ..some });
            let parts = now.iter().zip(&clear).map(|(now, clear)| now / clear);
            (least, most) = parts.clone().fold((least, most), |(least, most), part| (least.min(part), most.max(part)));
            mean += parts.sum::<f32>() / (clear.len() * ways as usize) as f32;
        }
        println!("{} {least:.3} to {most:.3} of the mean light, {mean:.3} over all", rig.name);
        let in_a_gap = 1.0 / (some.sun() / some.gaps());
        assert!((least / (0.12 * in_a_gap) - 1.0).abs() < 0.05 && (most / in_a_gap - 1.0).abs() < 0.05, "{in_a_gap}");
        assert!((mean - 1.0).abs() < 0.2, "{mean}");
        let there = look(some);
        assert!(look(Clouds { gone: [60.0, 0.0], ..some }) != there, "they stand still");
        let around = f64::from(horizon_nature::CLOUD) * f64::from(horizon_nature::CLOUDS_REPEAT);
        let again = look(Clouds { gone: [around, -around], ..some });
        assert!(again.iter().zip(&there).all(|(a, b)| (a / b - 1.0).abs() < 0.02), "the pattern has a seam");
    });
}
