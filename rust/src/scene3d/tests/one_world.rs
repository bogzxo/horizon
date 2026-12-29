//! Weather, water and what lies in them, together in one world: it goes the same way every time, whoever looks at it.

use glam::{Quat, Vec3};

use super::{Stage, place};
use crate::assets2d::standard_snapshot_codecs;
use crate::components3d::*;
use crate::nature::{Change, SurfaceType, Waters, Weather, WeatherNow, change};
use crate::render3d::Camera;
use crate::scene::World;
use crate::scene3d::extract::ViewRequest3D;

const DT: f32 = 1.0 / 60.0;

/// A yard with a pond in a storm, and boxes that the wind pushes over the wet floor. Half of it lies below a roof.
fn storm() -> Stage {
    let mut stage = Stage::new();
    let world = &mut stage.world;
    let mut still = |at: Vec3, size: Vec3, made_of: SurfaceType| {
        let id = place(world, at);
        world.add(id, Collider3D { size, surface: made_of, ..Default::default() });
    };
    still(Vec3::NEG_Y * 0.5, Vec3::new(80.0, 1.0, 80.0), SurfaceType::Stone);
    still(Vec3::new(-20.0, 5.0, 0.0), Vec3::new(30.0, 0.3, 80.0), SurfaceType::Wood);
    for i in 0..12 {
        let id = place(world, Vec3::new((i % 4) as f32 * 9.0 - 25.0, 0.6 + i as f32 * 0.2, (i / 4) as f32 * 6.0 - 6.0));
        world.add(id, Collider3D { surface: if i % 3 == 0 { SurfaceType::Ice } else { SurfaceType::Wood }, ..Default::default() });
        world.add(id, RigidBody3D { hollow: 0.98, ..Default::default() });
    }
    let pond = place(world, Vec3::new(10.0, 0.4, 20.0));
    world.add(pond, Water3D { size: Vec3::new(30.0, 2.0, 20.0), shape: WaterShape3D::Disc, waves: 2.0, ..Default::default() });
    let sky = place(world, Vec3::ZERO);
    world.add(sky, Weather { wind: 0.9, rain: 0.8, clouds: 1.0, ..Default::default() });
    stage
}

fn run(world: &mut World, ticks: u32) {
    run_ticks(world, 0..ticks);
}

/// In the hundredth tick the wind turns and the rain eases off.
fn run_ticks(world: &mut World, ticks: std::ops::Range<u32>) {
    for tick in ticks {
        if tick == 100 {
            change(world, &Change { wind_direction: Some(80.0), rain: Some(0.1), ..Default::default() }, 2.0).unwrap();
        }
        world.fixed_update(DT);
    }
}

#[test]
fn a_storm_over_a_pond_goes_the_same_way_every_time() {
    let codecs = standard_snapshot_codecs(None).unwrap();
    let mut stage = storm();
    let calm = stage.world.snapshot(&codecs).unwrap();
    run(&mut stage.world, 60);
    let start = stage.world.snapshot(&codecs).unwrap();
    run(&mut stage.world, 300);
    let end = stage.world.snapshot(&codecs).unwrap();
    assert!(start != end && stage.world.resources.contains::<Waters>());

    // Five seconds back and on again.
    stage.world.restore(&start, &codecs).unwrap();
    run(&mut stage.world, 300);
    assert!(stage.world.snapshot(&codecs).unwrap() == end, "after going back it went another way");

    // The same through what the history of a game keeps, also from a state that shares with the one before it what hasn't changed.
    let mut room = vec![];
    stage.world.restore(&start, &codecs).unwrap();
    let first = stage.world.keep(&codecs, &mut room, None).unwrap();
    run_ticks(&mut stage.world, 0..130);
    let second = stage.world.keep(&codecs, &mut room, Some(&first)).unwrap();
    run_ticks(&mut stage.world, 130..300);
    assert!(stage.world.snapshot(&codecs).unwrap() == end, "keeping it changed something");
    for (kept, tick) in [(&first, 0), (&second, 130), (&first, 0)] {
        stage.world.go_back(kept, &codecs).unwrap();
        run_ticks(&mut stage.world, tick..300);
        assert!(stage.world.snapshot(&codecs).unwrap() == end, "from tick {tick} of the history it went another way");
    }

    // From the beginning, with two views of it from places that move. What they see must not reach the game. It is the same
    // world, because each one has a number of its own that its snapshots name.
    stage.world.restore(&calm, &codecs).unwrap();
    let look = |stage: &mut Stage, tick: u32| {
        let camera = |position: Vec3| ViewRequest3D { camera: Some(Camera { position, ..Default::default() }), ..Default::default() };
        let views = [camera(Vec3::new(tick as f32 * 0.3, 3.0, 30.0)), camera(Vec3::new(-20.0, 2.0, tick as f32 * -0.2))];
        stage.extractor.extract(&stage.world, 0.4, &views);
    };
    for tick in 0..60 {
        run(&mut stage.world, 1);
        look(&mut stage, tick);
    }
    for tick in 0..300 {
        if tick == 100 {
            change(&mut stage.world, &Change { wind_direction: Some(80.0), rain: Some(0.1), ..Default::default() }, 2.0).unwrap();
        }
        stage.world.fixed_update(DT);
        look(&mut stage, tick + 60);
    }
    assert!(stage.world.snapshot(&codecs).unwrap() == end, "it goes another way when somebody looks");
}

/// A scene that says nothing of weather or water has none, and nothing is there that would cost it time.
#[test]
fn a_scene_without_weather_has_none() {
    let mut stage = Stage::new();
    let id = place(&mut stage.world, Vec3::Y);
    stage.world.add(id, Collider3D::default());
    stage.world.add(id, RigidBody3D::default());
    stage.world.entity_mut(id).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_x(0.3);
    run(&mut stage.world, 30);
    let resources = &stage.world.resources;
    assert!(!resources.contains::<WeatherNow>() && !resources.contains::<Waters>());
    let frame = stage.frame();
    assert!(frame.emitters.is_empty() && frame.wind.strength == 0.0);
}

/// The picture has the waves that everything else in the game lies on, and an editor shows them before anything runs.
#[test]
fn a_pond_is_drawn_with_the_waves_of_the_game() {
    let mut stage = storm();
    let resting = stage.frame();
    let [pond] = &resting.waters[..] else { panic!("{} waters without a tick", resting.waters.len()) };
    assert_eq!((pond.position, pond.size, pond.is_disc, pond.share), (Vec3::new(10.0, 0.4, 20.0), Vec3::new(30.0, 2.0, 20.0), true, 1.0));
    let first = pond.waves.clone().expect("the wind makes waves");
    assert!(stage.extractor.sways() && first.highest > 0.01);
    assert_eq!(stage.frame().waters[0].waves.as_ref().map(|waves| waves.version), Some(first.version), "the same moment again");
    stage.extractor.set_time(0.5);
    assert_ne!(stage.frame().waters[0].waves.as_ref().map(|waves| waves.version), Some(first.version));

    run(&mut stage.world, 30);
    let frame = stage.frame_at(0.25);
    let waters = stage.world.resources.get::<Waters>().unwrap();
    let (drawn, there) = (&frame.waters[0], waters.table(&waters.basins()[0]).unwrap());
    assert!(std::sync::Arc::ptr_eq(drawn.waves.as_ref().unwrap(), there), "one table for all");
    assert_eq!((drawn.share, drawn.wind_gone), (0.25, waters.wind_gone(0.25)));

    let pond = waters.basins()[0].entity;
    stage.world.entity_mut(pond).unwrap().enabled = false;
    run(&mut stage.world, 1);
    assert!(stage.frame().waters.is_empty());
}

/// A scene file has the mist of its weather. An editor draws it before anything runs, and the game draws the same.
#[test]
fn the_mist_of_a_scene_file_is_the_same_in_an_editor_and_in_the_game() {
    use crate::assets2d::{Registry, SceneSpec};
    let frame_of = |fields: &str, ticks: u32| {
        let text = format!("scene 3d entity Sky {{ Environment3D around {{ fog: {{ density: 0.002 }}, {fields} }} }}");
        let mut stage = Stage::new();
        let report = SceneSpec::parse(&text).unwrap().apply(&mut stage.world, &Registry::standard());
        assert!(report.is_clean(), "{report:?}");
        run(&mut stage.world, ticks);
        let environment = stage.frame().environment;
        (environment.fog_density, environment.fog_falloff, environment.fog_height)
    };
    let clear = frame_of("", 0);
    assert_eq!(clear.0, 0.002);
    let mist = frame_of("weather: { fog: 0.3 },", 0);
    assert!(mist.0 > 0.01, "{mist:?}");
    for ticks in [1, 2, 60] {
        assert_eq!(frame_of("weather: { fog: 0.3 },", ticks), mist, "after {ticks} ticks");
    }
}

/// The light follows the clouds by its shares alone. A change of the surroundings would have every light probe drawn again.
#[test]
fn a_storm_darkens_the_land_and_thickens_the_air() {
    let mut stage = storm();
    let sun = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sun, DirectionalLight3D::default());
    stage.world.entity_mut(sun).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_x(-0.9);
    let around = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(around, Environment3D::default());
    run(&mut stage.world, 1);
    let dark = stage.frame();
    let (shares, clouds) = (dark.shares, dark.clouds);
    assert_eq!((shares.sun, clouds.cover, clouds.heavy), ([0.0; 3], 1.0, 1.0));
    assert!(shares.sky[1] < 0.35 && shares.lamps == 1.0, "{shares:?}");
    let dark = dark.environment;
    assert!(dark.fog_density > 0.002 && dark.exposure_bias < -0.5, "{dark:?}");

    change(&mut stage.world, &Change { rain: Some(0.0), clouds: Some(0.5), ..Default::default() }, 0.0).unwrap();
    run(&mut stage.world, 1);
    let frame = stage.frame_at(0.5);
    let (gone, sun) = (frame.clouds.gone, frame.shares.sun[0]);
    assert!((0.4..0.7).contains(&sun), "{sun}");
    assert_eq!((frame.environment.sun_color, frame.environment.sun_direction), (dark.sun_color, dark.sun_direction));
    assert_ne!(stage.frame_at(1.0).clouds.gone, gone, "they go on between two ticks");

    change(&mut stage.world, &Change { clouds: Some(0.0), ..Default::default() }, 0.0).unwrap();
    run(&mut stage.world, 1);
    let clear = stage.frame();
    assert_eq!((clear.shares, clear.environment.exposure_bias), (Default::default(), 0.0));
}
