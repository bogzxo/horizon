use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::light::tests::{Stage, half, looking};
use crate::raster::hardware::rig::Rig;
use crate::wind::Wind;
use crate::{Settings3D, View3D};

const SIZE: [u32; 2] = [640, 400];

/// Grass grows on one half of a plain and not on the other, stands still in a still view, and is gone with its field.
#[test]
#[ignore = "needs a GPU"]
fn grass_grows_where_the_map_says() {
    Rig::each(module_path!(), "grass_grows_where_the_map_says", |rig| {
        let camera = looking(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 0.0, -8.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), grey);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        // Two samples a metre. What is right of the middle stays bare, but for the slope between two samples.
        let samples = (0..200 * 200).map(|i| GrassField::sample(0.0, if i % 200 < 100 { 1.0 } else { 0.0 })).collect();
        let field = GrassField { origin: Vec2::splat(-50.0), spacing: 0.5, size: [200; 2], samples, ..Default::default() };
        stage.world.grass.push(field);
        let shots = [(); 2].map(|_| stage.shoot(&rig));
        assert!(shots[0].hdr == shots[1].hdr && shots[0].depth == shots[1].depth, "{}: it isn't the same twice", rig.name);
        let changed = |from: usize, to: usize| {
            // The lower half shows the ground up to about 5 m.
            let at = (SIZE[1] as usize / 2..SIZE[1] as usize).flat_map(|y| (from..to).map(move |x| y * SIZE[0] as usize + x));
            at.clone().filter(|i| bare.hdr[*i] != shots[0].hdr[*i]).count() as f32 / at.count() as f32
        };
        let (left, right) = (changed(0, 260), changed(400, 640));
        println!("{}: {:.1} % of the left and {:.1} % of the right are grass", rig.name, left * 100.0, right * 100.0);
        assert!(left > 0.6 && right < 0.01);
        let draws: Vec<u32> = stage.buffer(&rig, &stage.passes.grass.views[0][0].draws);
        println!("{}: bundles by detail {:?}", rig.name, [draws[1], draws[5], draws[9]]);
        assert!([1, 5, 9].iter().all(|i| draws[*i] > 0 && u64::from(draws[*i]) < ROOM));
        // Painted shorter, and then down to nothing.
        let full = stage.world.grass[0].samples.clone();
        let rows = [0.5, 1.0].map(|by| {
            stage.world.grass[0].samples = full.iter().map(|sample| GrassField::shorter(*sample, by)).collect();
            let shot = stage.shoot(&rig);
            if by == 1.0 {
                assert!(shot.hdr == bare.hdr, "{}: grass without any height is there", rig.name);
            }
            (0..shot.hdr.len()).find(|i| shot.hdr[*i] != bare.hdr[*i]).unwrap_or(shot.hdr.len()) / SIZE[0] as usize
        });
        let first = (0..bare.hdr.len()).find(|i| shots[0].hdr[*i] != bare.hdr[*i]).unwrap() / SIZE[0] as usize;
        println!("{}: the highest blade is in row {first}, and in {:?} when they are shorter", rig.name, rows);
        assert!(first < rows[0] && rows[0] < rows[1]);
        stage.world.grass.clear();
        assert!(stage.shoot(&rig).hdr == bare.hdr, "{}: something of it stays", rig.name);
    });
}

/// Blades throw no shadows, so what they take from the ground's light comes from how many there are and how low the sun is.
#[test]
#[ignore = "needs a GPU"]
fn the_ground_is_darker_the_more_grass_is_over_it() {
    Rig::each(module_path!(), "the_ground_is_darker_the_more_grass_is_over_it", |rig| {
        let camera = looking(Vec3::new(0.0, 3.0, 0.0), Vec3::new(0.0, 0.0, -1.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        // As light as old grass, so that only the shadow tells them apart.
        let old = GpuMaterial { base_color: [0.07, 0.09, 0.02, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), old);
        stage.settle(&rig);
        let light = [90.0f32, 15.0].map(|height| {
            let sun_direction = crate::light::tests::sun_from(height, 0.0);
            stage.world.environment = GpuEnvironment { sun_direction, sun_color: [100.0; 3], ..Zeroable::zeroed() };
            stage.world.grass.clear();
            let bare = stage.shoot(&rig);
            // Where grass is sparser than that, no old blades lie, and the ground stays as it is.
            [0.3, 0.5, 1.0].map(|density| {
                let samples = (0..40 * 40).map(|_| GrassField::sample(0.0, density)).collect();
                // Enough of a gap between the blades to see the ground, with as much of them over it as usual.
                let field = GrassField { origin: Vec2::splat(-10.0), spacing: 0.5, size: [40; 2], samples, blades: 60.0, blade_width: 0.1, ..Default::default() };
                stage.world.grass = vec![field];
                let shot = stage.shoot(&rig);
                let ground: Vec<_> = (0..shot.hdr.len()).filter(|i| shot.depth[*i] == bare.depth[*i]).collect();
                assert!(ground.len() > 1000, "{}: only {} pixels of the ground", rig.name, ground.len());
                let sum = |hdr: &[Vec3]| ground.iter().map(|i| hdr[*i].y).sum::<f32>();
                sum(&shot.hdr) / sum(&bare.hdr)
            })
        });
        println!("{}: of the light on the ground there is left {light:.2?}, by a high and a low sun", rig.name);
        for [few, some, many] in light {
            assert!(few < 0.98 && some < few - 0.1 && many < some - 0.1, "{}", rig.name);
        }
        assert!(light[1][1] < 0.7 * light[0][1], "{}: a low sun reaches the ground as well as a high one", rig.name);
    });
}

/// Thin grass on a light floor would otherwise look as if patches had been cut out of paper.
#[test]
#[ignore = "needs a GPU"]
fn the_ground_under_thin_grass_has_no_hard_edges() {
    Rig::each(module_path!(), "the_ground_under_thin_grass_has_no_hard_edges", |rig| {
        let camera = looking(Vec3::new(0.0, 3.0, 0.0), Vec3::new(0.0, 0.0, -1.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let light = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), light);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        for density in [0.35, 0.6] {
            let samples = (0..40 * 40).map(|_| GrassField::sample(0.0, density)).collect();
            // Few wide blades, between which the ground is seen.
            let field = GrassField { origin: Vec2::splat(-10.0), spacing: 0.5, size: [40; 2], samples, blades: 60.0, blade_width: 0.1, ..Default::default() };
            stage.world.grass = vec![field];
            let shot = stage.shoot(&rig);
            let of = |i: usize| (shot.depth[i] == bare.depth[i]).then(|| shot.hdr[i].y / bare.hdr[i].y);
            let wide = SIZE[0] as usize;
            let pairs = (0..shot.hdr.len() - wide).filter(|i| i % wide + 1 < wide).flat_map(|i| [(i, i + 1), (i, i + wide)]);
            let steps: Vec<f32> = pairs.filter_map(|(a, b)| Some((of(a)? - of(b)?).abs())).collect();
            let hard = steps.iter().filter(|step| **step > 0.3).count();
            let covered = (0..shot.hdr.len()).filter_map(of).filter(|share| *share < 0.7).count();
            println!("{}: at a density of {density} {hard} of {} steps are hard, and {covered} pixels are covered", rig.name, steps.len());
            assert!(steps.len() > 50_000 && covered > 1_000, "{}", rig.name);
            assert!(hard * 1000 < steps.len(), "{}: {hard}", rig.name);
        }
    });
}

/// Without the way a blade came from the antialiasing would smear a meadow in the wind.
#[test]
#[ignore = "needs a GPU"]
fn grass_in_the_wind_knows_where_it_came_from() {
    Rig::each(module_path!(), "grass_in_the_wind_knows_where_it_came_from", |rig| {
        let camera = looking(Vec3::new(0.0, 0.6, 0.0), Vec3::new(0.0, 0.0, -3.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let samples = (0..40 * 40).map(|_| GrassField::sample(0.0, 1.0)).collect();
        // Few and wide blades, so that a pixel mostly has the same one before and after.
        let field = GrassField { origin: Vec2::splat(-10.0), spacing: 0.5, size: [40; 2], samples, blades: 60.0, blade_width: 0.04, ..Default::default() };
        stage.world.grass.push(field);
        let mut shoot = |time: f64| {
            stage.world.wind = Wind { direction: Vec2::new(1.0, 0.3), strength: 1.0, time };
            let shot = stage.shoot(&rig);
            let encoder = rig.device.encoder("read back");
            let motion = rig.read(encoder, &[(&stage.targets.motion.texture, wgpu::TextureAspect::All, 1)]).remove(0);
            (shot, motion)
        };
        let _ = shoot(2.0);
        let (before, _) = shoot(2.0);
        let (now, motion) = shoot(2.05);
        let [width, height] = SIZE.map(|n| n as usize);
        let (mut there, mut here, mut count, mut moved) = (0.0, 0.0, 0, 0);
        for y in 0..height {
            for x in 0..width {
                let at = y * width + x;
                if now.depth[at] == 0.0 {
                    continue;
                }
                let by = Vec2::new(half(motion[at] & 0xffff), half(motion[at] >> 16)) * Vec2::new(width as f32, height as f32);
                if by.length() < 1.0 {
                    continue;
                }
                let from = (Vec2::new(x as f32, y as f32) + 0.5 - by).floor();
                if from.x < 0.0 || from.y < 0.0 || from.x >= width as f32 || from.y >= height as f32 {
                    continue;
                }
                let off = |place: usize| (before.depth[place] - now.depth[at]).abs() / now.depth[at];
                there += off(from.y as usize * width + from.x as usize).min(0.2);
                here += off(at).min(0.2);
                count += 1;
                moved += usize::from(by.length() > 3.0);
            }
        }
        let [there, here] = [there, here].map(|sum: f32| sum / count as f32);
        println!("{}: {count} pixels moved, {moved} by more than 3; depth off by {there:.4} where they came from and {here:.4} where they are", rig.name);
        assert!(count > 10_000 && there < 0.5 * here, "{}", rig.name);
    });
}
