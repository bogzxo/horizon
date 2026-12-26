//! What a frame reads and a scene may not have. A shader takes the same bindings in every scene, so whatever is missing needs
//! something of the same kind in its place. The device refuses the whole frame if it isn't, and the screen stays black.

use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{Quat, Vec2, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use crate::clouds::Clouds;
use crate::cover::Cover;
use crate::glass::instance_flags;
use crate::grass::GrassField;
use crate::light::tests::{Stage, lamp, looking};
use crate::particles::{Emitter, Look};
use crate::raster::hardware::rig::Rig;
use crate::tracks::Press;
use crate::water::Water;
use crate::{GiMode, LightProbeVolume, ReflectionProbe, Settings3D, View3D, Weather3D};

const SIZE: [u32; 2] = [320, 200];

/// One thing that a scene has or doesn't have. The number is that of a cube.
type Part = (&'static str, fn(&mut Stage, u32));

const LAKE: Part = ("a lake", |stage, _| stage.world.waters.push(Water { position: Vec3::new(-8.0, 0.0, 0.0), size: Vec3::new(15.0, 1.0, 30.0), ..Default::default() }));
const WEATHER: Part = ("weather", |stage, _| {
    let mut cover = Cover::default();
    cover.follow(Vec2::ZERO);
    while let Some(cell) = cover.next_cell() {
        cover.tell(cell, Some(0.0));
    }
    stage.world.weather = Some(Weather3D { rain: 1.0, wetness: 1.0, puddles: 0.5, cover: Some(Arc::new(cover)), ..Default::default() });
});
const FOG: Part = ("fog", |stage, _| {
    let environment = &mut stage.world.environment;
    (environment.fog_density, environment.fog_color, environment.fog_falloff, environment.fog_height) = (0.02, [0.8; 3], 0.1, 2.0);
});
const SKY: Part = ("a sky with a sun", |stage, _| {
    let environment = &mut stage.world.environment;
    environment.flags |= SKY_ATMOSPHERE | SUN_SHADOWS;
    (environment.sun_direction, environment.sun_color) = (Vec3::new(0.4, -1.0, -0.3).normalize().into(), [90_000.0; 3]);
    (environment.sky_intensity, environment.sun_cos_radius) = (1.0, 0.265f32.to_radians().cos());
});

/// What reads the most comes first. One order and the other way round have every pair of them once without the second one.
const PARTS: [Part; 15] = [
    LAKE,
    ("a pane of glass", |stage, cube| {
        let glass = GpuMaterial { base_color: [0.5, 0.8, 0.6, 1.0], shader_class: CLASS_GLASS, opacity: 0.2, roughness: 0.1, ior: 1.5, ..Default::default() };
        stage.place(cube, Vec3::new(-2.0, 1.0, 1.0), Quat::IDENTITY, Vec3::new(2.0, 2.0, 0.1), glass);
        stage.world.instances.last_mut().unwrap().flags |= instance_flags([&glass]);
    }),
    ("smoke", |stage, _| {
        let place = glam::Affine3::from_translation(Vec3::new(1.0, 0.5, 0.0));
        let look = Emitter { id: 1, place, rate: 40.0, lifetime: 3.0, speed: 0.2, look: Look::Smoke, start_size: 0.4, end_size: 0.6, ..Default::default() };
        stage.world.emitters.push(look);
    }),
    ("grass", |stage, _| {
        let count = 40 * 40;
        stage.world.grass.push(GrassField {
            origin: Vec2::new(0.5, -10.0),
            spacing: 0.5,
            size: [40; 2],
            samples: vec![GrassField::sample(0.0, 1.0); count].into(),
            reach: 30.0,
            ..Default::default()
        });
    }),
    ("light probes", |stage, _| {
        stage.world.environment.gi_mode = GiMode::Probes as u32;
        let half_extent = Vec3::new(4.0, 2.0, 4.0);
        stage.world.light_probes.push(LightProbeVolume {
            entity: 1,
            position: Vec3::Y,
            rotation: Quat::IDENTITY,
            half_extent,
            spacing: 2.0,
            blend: 0.5,
            priority: 0,
        });
    }),
    ("a box with reflections", |stage, _| {
        let (position, half_extent) = (Vec3::new(3.0, 1.0, 0.0), Vec3::splat(2.0));
        stage.world.probes.push(ReflectionProbe { entity: 2, position, rotation: Quat::IDENTITY, half_extent, blend: 0.5, priority: 0, always: false });
    }),
    WEATHER,
    FOG,
    SKY,
    ("clouds", |stage, _| stage.world.clouds = Clouds { cover: 0.6, heavy: 0.5, ..Default::default() }),
    ("prints on the ground", |stage, _| {
        stage.world.ground.remembers = true;
        stage.world.ground.presses.push(Press { place: Vec3::new(2.0, 0.0, 1.0), size: 0.5, grass: 1.0, snow: 1.0 });
    }),
    ("a lamp", |stage, _| stage.world.lights.push(lamp(Vec3::new(1.0, 2.0, 1.0), Vec3::splat(50.0), 10.0))),
    ("reflections", |stage, _| stage.world.views[0].settings.reflections = true),
    ("occlusion", |stage, _| stage.world.views[0].settings.gtao = true),
    ("bloom", |stage, _| stage.world.views[0].settings.bloom = true),
];

/// A floor at 0 on the right and one a metre lower on the left, under a grey sky, and nothing else.
fn bare(rig: &Rig) -> (Stage, u32) {
    let camera = looking(Vec3::new(0.0, 2.5, 7.0), Vec3::ZERO);
    let settings = Settings3D { bloom: false, reflections: false, gtao: false, ..Default::default() };
    let mut stage = Stage::new(rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
    stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], gi_intensity: 1.0, ..Zeroable::zeroed() };
    let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
    let floor = GpuMaterial { base_color: [0.5, 0.45, 0.4, 1.0], roughness: 0.8, ..Default::default() };
    stage.place(cube, Vec3::new(50.0, -1.0, 0.0), Quat::IDENTITY, Vec3::new(100.0, 2.0, 100.0), floor);
    stage.place(cube, Vec3::new(-50.0, -2.0, 0.0), Quat::IDENTITY, Vec3::new(100.0, 2.0, 100.0), floor);
    (stage, cube)
}

fn black_in(hdr: &[Vec3]) -> usize {
    hdr.iter().filter(|light| light.max_element() <= 0.0).count()
}

/// The light of the last of a few frames. A device that refuses anything stops the test. Without a sky there is nothing behind the
/// floor, so `dark` pixels may be black.
fn look(rig: &Rig, stage: &mut Stage, dark: usize, with: &str) -> Vec<Vec3> {
    for _ in 0..3 {
        stage.world.seconds += 1.0 / 60.0;
        for emitter in &mut stage.world.emitters {
            (emitter.time, emitter.since) = (stage.world.seconds, stage.world.seconds as f32);
            emitter.born = stage.world.seconds * f64::from(emitter.rate);
        }
        stage.shoot(rig);
    }
    let hdr = stage.shoot(rig).hdr;
    let black = black_in(&hdr);
    assert!(hdr.iter().all(|light| light.is_finite()), "{}: no numbers any more {with}", rig.name);
    assert!(black <= dark + hdr.len() / 100, "{}: {black} of {} pixels are black {with}", rig.name, hdr.len());
    hdr
}

/// Every part of a scene is drawn without every other part once. What a part keeps for a later frame counts too, so none of the
/// others may have been there before.
#[test]
#[ignore = "needs a GPU"]
fn each_part_of_a_scene_is_drawn_without_the_others() {
    Rig::each(module_path!(), "each_part_of_a_scene_is_drawn_without_the_others", |rig| {
        let forwards: Vec<_> = PARTS.iter().collect();
        let backwards: Vec<_> = PARTS.iter().rev().collect();
        for order in [forwards, backwards] {
            let (mut stage, cube) = bare(&rig);
            stage.settle(&rig);
            let dark = black_in(&stage.shoot(&rig).hdr);
            assert!(dark * 2 < (SIZE[0] * SIZE[1]) as usize, "{}: {dark} pixels are black without any of them", rig.name);
            for (name, add) in order {
                add(&mut stage, cube);
                println!("{}: with {name}", rig.name);
                look(&rig, &mut stage, dark, &format!("with {name}"));
            }
            assert!(stage.passes.water.nearest(0).is_some(), "{}: no water was drawn", rig.name);
        }
    });
}

/// A lake in a scene without weather, in one without fog and in one without a sky.
#[test]
#[ignore = "needs a GPU"]
fn a_lake_needs_no_weather_no_fog_and_no_sky() {
    Rig::each(module_path!(), "a_lake_needs_no_weather_no_fog_and_no_sky", |rig| {
        for (without, _) in [WEATHER, FOG, SKY] {
            let (mut stage, cube) = bare(&rig);
            for (_, add) in [WEATHER, FOG, SKY].iter().filter(|(name, _)| *name != without) {
                add(&mut stage, cube);
            }
            stage.settle(&rig);
            let dry = look(&rig, &mut stage, 0, &format!("without {without}"));
            LAKE.1(&mut stage, cube);
            let lake = look(&rig, &mut stage, 0, &format!("with a lake and without {without}"));
            let changed = dry.iter().zip(&lake).filter(|(a, b)| (**a - **b).abs().max_element() > 0.02 * a.max_element()).count();
            println!("{}: a lake without {without} changes {changed} of {} pixels", rig.name, dry.len());
            assert!(changed * 10 > dry.len(), "{}: no lake without {without}", rig.name);
        }
    });
}
