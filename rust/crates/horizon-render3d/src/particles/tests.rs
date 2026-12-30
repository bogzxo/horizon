use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::light::tests::{NOON_LUX, Shot, Stage, looking, sun_from};
use crate::raster::hardware::rig::Rig;
use crate::{Settings3D, View3D};

const SIZE: [u32; 2] = [480, 320];

/// A plain in the light of noon, seen from 1.6 m above it.
fn plain(rig: &Rig) -> Stage {
    let camera = looking(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 1.0, -8.0));
    let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
    let mut stage = Stage::new(rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
    stage.world.environment = GpuEnvironment {
        sun_direction: sun_from(60.0, 0.4),
        sun_color: [NOON_LUX; 3],
        ambient: [2_000.0; 3],
        flags: SUN_SHADOWS,
        ..Zeroable::zeroed()
    };
    let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
    let grey = GpuMaterial { base_color: [0.2, 0.2, 0.2, 1.0], roughness: 1.0, ..Default::default() };
    stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), grey);
    stage.settle(rig);
    stage
}

fn at(place: Vec3) -> Affine3 {
    Affine3::from_translation(place)
}

/// The pixels that differ, as a share of the picture, and the middle of them in pixels.
fn differs(a: &Shot, b: &Shot) -> (f32, f32) {
    let there: Vec<_> = (0..a.hdr.len()).filter(|i| (a.hdr[*i] - b.hdr[*i]).abs().max_element() > 1.0).collect();
    let row = there.iter().map(|i| (i / SIZE[0] as usize) as f32).sum::<f32>() / there.len().max(1) as f32;
    (there.len() as f32 / a.hdr.len() as f32, row)
}

/// Smoke rises, stands still in a pause, and nothing of it stays when it is gone.
#[test]
#[ignore = "needs a GPU"]
fn smoke_rises_and_goes() {
    Rig::each(module_path!(), "smoke_rises_and_goes", |rig| {
        let mut stage = plain(&rig);
        let bare = stage.shoot(&rig);
        let smoke = |time: f64| Emitter {
            id: 1,
            place: at(Vec3::new(0.0, 0.2, -6.0)),
            time,
            born: time * 40.0,
            since: time as f32,
            rate: 40.0,
            lifetime: 3.0,
            speed: 1.0,
            spread: 20.0,
            look: Look::Smoke,
            start_size: 0.2,
            end_size: 0.5,
            softness: 0.3,
            fade_out: 0.3,
            ..Default::default()
        };
        let mut rows = vec![];
        for frame in 0..=120 {
            stage.world.emitters = vec![smoke(f64::from(frame) / 60.0)];
            if frame % 40 == 20 {
                let (share, row) = differs(&stage.shoot(&rig), &bare);
                println!("{}: after {frame} frames {:.1} % of the picture, middle in row {row:.0}", rig.name, share * 100.0);
                assert!(share > 0.002);
                rows.push(row);
            } else {
                stage.shoot(&rig);
            }
        }
        assert!(rows.windows(2).all(|pair| pair[1] < pair[0]), "{}: it doesn't rise, {rows:?}", rig.name);
        let twice = [(); 2].map(|_| stage.shoot(&rig));
        assert!(twice[0].hdr == twice[1].hdr, "{}: it moves in a pause", rig.name);
        stage.world.emitters.clear();
        assert!(stage.shoot(&rig).hdr == bare.hdr, "{}: something of it stays", rig.name);
    });
}

/// The wind of the world carries off what lets it, in gusts, and what has no drag flies as it did.
#[test]
#[ignore = "needs a GPU"]
fn the_wind_comes_in_gusts() {
    Rig::each(module_path!(), "the_wind_comes_in_gusts", |rig| {
        let mut stage = plain(&rig);
        let dust = |time: f64, drag: f32| Emitter {
            id: 1,
            place: at(Vec3::new(0.0, 8.0, -8.0)),
            time,
            born: 2_000.0,
            thrown: if time == 0.0 { 2_000 } else { 0 },
            lifetime: 20.0,
            size: Vec3::new(80.0, 0.1, 80.0),
            shape: Shape::Box,
            maximum: 2_048,
            speed: 0.0,
            pull: Vec3::ZERO,
            wind: 1.0,
            drag,
            ..Default::default()
        };
        for (drag, blown) in [(4.0, true), (0.0, false)] {
            stage.world.emitters.clear();
            stage.shoot(&rig);
            for frame in 0..=90 {
                let time = f64::from(frame) / 60.0;
                stage.world.wind = crate::wind::Wind { strength: 0.4, time, ..Default::default() };
                stage.world.emitters = vec![dust(time, drag)];
                stage.shoot(&rig);
            }
            let shared = stage.passes.particles.shared.as_ref().unwrap();
            let all: Vec<[f32; 12]> = stage.buffer(&rig, &shared.particles);
            let mut speeds: Vec<_> = all.iter().filter(|p| p[7] > 0.0).map(|p| p[4]).collect();
            speeds.sort_by(f32::total_cmp);
            assert!(speeds.len() > 1_500, "{}: only {} are there", rig.name, speeds.len());
            let [slow, fast] = [speeds.len() / 10, speeds.len() * 9 / 10].map(|at| speeds[at]);
            println!("{}: from {slow:.1} to {fast:.1} m/s with a drag of {drag}", rig.name);
            let mean = stage.world.wind.speed().x;
            assert_eq!(slow > mean * 0.3 && fast > slow * 1.4 && fast < mean * 2.0, blown, "{}: {mean} m/s", rig.name);
        }
    });
}

/// The furthest is drawn first, whatever the places they have: a dark one in front of a bright one hides it, and the other way round.
#[test]
#[ignore = "needs a GPU"]
fn the_nearest_covers_the_others() {
    Rig::each(module_path!(), "the_nearest_covers_the_others", |rig| {
        let mut stage = plain(&rig);
        let one = |id: u64, z: f32, glow: f32| Emitter {
            id,
            place: at(Vec3::new(0.0, 1.3, z)),
            since: f32::INFINITY,
            rate: 64.0,
            lifetime: 1.0,
            size: Vec3::splat(0.05),
            shape: Shape::Box,
            start_size: 0.6,
            end_size: 0.6,
            lit: 0.0,
            start_glow: glow,
            end_glow: glow,
            ..Default::default()
        };
        let middle = (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize;
        let mut seen = |near: f32, far: f32| {
            stage.world.emitters.clear();
            stage.shoot(&rig);
            // The first in the list has the first places.
            stage.world.emitters = vec![one(1, -4.0, near), one(2, -7.0, far)];
            stage.shoot(&rig).hdr[middle].x
        };
        let (dark, bright) = (seen(0.0, 9_000.0), seen(9_000.0, 0.0));
        println!("{}: {dark:.0} behind dark ones and {bright:.0} in front of them", rig.name);
        assert!(dark < 900.0 && bright > 8_000.0);
    });
}

/// Rain ends on the ground that it was given and splashes there, and nothing of it is below a roof.
#[test]
#[ignore = "needs a GPU"]
fn rain_ends_on_a_roof() {
    Rig::each(module_path!(), "rain_ends_on_a_roof", |rig| {
        let mut stage = plain(&rig);
        // A roof 3 m high over everything.
        let floor = Floor { low: IVec2::splat(-32), cell: 1.0, side: 64, heights: vec![3.0; 64 * 64] };
        let floor = Arc::new(floor);
        let rain = |time: f64, lands: Lands| Emitter {
            id: 1,
            place: at(Vec3::new(0.0, 8.0, -8.0)),
            time,
            born: time * 3_000.0,
            since: time as f32,
            rate: 3_000.0,
            lifetime: 2.0,
            size: Vec3::new(12.0, 0.1, 12.0),
            shape: Shape::Box,
            direction: Vec3::NEG_Y,
            speed: 9.0,
            maximum: 8_192,
            lands,
            floor: Some(floor.clone()),
            ..Default::default()
        };
        for (lands, below) in [(Lands::Passes, true), (Lands::Ends, false), (Lands::Splashes, false), (Lands::Stays, false)] {
            stage.world.emitters.clear();
            stage.shoot(&rig);
            for frame in 0..=60 {
                stage.world.emitters = vec![rain(f64::from(frame) / 60.0, lands)];
                stage.shoot(&rig);
            }
            let shared = stage.passes.particles.shared.as_ref().unwrap();
            // Position, age, velocity and life, and then what is no number.
            let all: Vec<[f32; 12]> = stage.buffer(&rig, &shared.particles);
            let living: Vec<_> = all.iter().filter(|p| p[7] > 0.0).collect();
            let deepest = living.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            println!("{}: {lands:?}, {} drops, the lowest at {deepest:.2} m", rig.name, living.len());
            assert!(living.len() > 500);
            assert_eq!(deepest < 2.6, below, "{}: {lands:?}", rig.name);
        }
    });
}

/// Rain that slants in the wind comes neither into a house with a low ceiling nor under an awning beside it. The floor has no
/// walls, so to the rain the whole front of the house is a door that stands open. Behind the awning it falls again.
#[test]
#[ignore = "needs a GPU"]
fn rain_stays_out_of_a_house() {
    const CEILING: f32 = 2.6;
    Rig::each(module_path!(), "rain_stays_out_of_a_house", |rig| {
        let mut stage = plain(&rig);
        // The street on the left. On the right the house, and in front of it along z an awning two metres deep.
        let height = |x: i32, z: i32| if x >= 0 && (z < 0 || x < 2) { CEILING } else { 0.0 };
        let heights = (0..64 * 64).map(|at| (at % 64, at / 64)).map(|(x, z)| height((x + 32) % 64 - 32, (z + 32) % 64 - 32));
        let floor = Arc::new(Floor { low: IVec2::splat(-32), cell: 1.0, side: 64, heights: heights.collect() });
        for frame in 0..=60 {
            let time = f64::from(frame) / 60.0;
            stage.world.emitters = vec![Emitter {
                id: 1,
                place: at(Vec3::new(-2.0, 9.0, 0.0)),
                time,
                born: time * 12_000.0,
                since: time as f32,
                rate: 12_000.0,
                outside: true,
                lifetime: 2.0,
                size: Vec3::new(12.0, 0.1, 16.0),
                shape: Shape::Box,
                direction: Vec3::new(4.0, -9.0, 0.0),
                speed: 9.8,
                maximum: 32_768,
                lands: Lands::Ends,
                floor: Some(floor.clone()),
                ..Default::default()
            }];
            stage.shoot(&rig);
        }
        let shared = stage.passes.particles.shared.as_ref().unwrap();
        let all: Vec<[f32; 12]> = stage.buffer(&rig, &shared.particles);
        // Well below the ceiling.
        let low: Vec<_> = all.iter().filter(|p| p[7] > 0.0 && p[1] > 0.0 && p[1] < CEILING - 0.4).collect();
        let count = |within: fn(f32, f32) -> bool| low.iter().filter(|p| within(p[0], p[2])).count();
        let house = count(|x, z| x > 0.0 && z < 0.0);
        let awning = count(|x, z| x > 0.0 && x < 2.0 && z > 0.0);
        let street = count(|x, _| x < 0.0);
        let behind = count(|x, z| x > 2.0 && z > 0.0);
        println!("{}: {house} drops in the house, {awning} under the awning, {street} on the street, {behind} behind the awning", rig.name);
        assert!(house == 0 && awning == 0, "{}: {house} drops in the house, {awning} under the awning", rig.name);
        assert!(street > 100 && behind > 30, "{}: {street} drops on the street, {behind} behind the awning", rig.name);
    });
}
