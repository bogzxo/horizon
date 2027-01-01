use bytemuck::Zeroable;
use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::cover::Cover;
use crate::light::tests::{NOON_LUX, Stage, half, looking, sun_from};
use crate::raster::hardware::rig::Rig;
use crate::wind::Wind;
use crate::{Camera, GiMode, Settings3D, View3D};

const SIZE: [u32; 2] = [640, 400];

#[test]
fn only_a_meadow_that_goes_on_colours_the_ground_so_far() {
    assert_eq!([0.0, 0.5, 1.0, 1.5, 2.0].map(tint_reach), [1.0, 3.0, 3.0, 4.5, 6.0]);
}

#[test]
fn streamed_grass_shades_its_roots_in_the_terrain_pass() {
    let mut field = GrassField { size: [65, 65], samples: vec![0; 65 * 65].into(), ..Default::default() };
    assert_eq!(field.ground_reach(1.0), 3.0);
    let vertices = field.samples.len();
    field.samples = vec![0; vertices + vertices.div_ceil(32)].into();
    for reach in [0.0, 1.0, 2.0] {
        assert_eq!(field.ground_reach(reach), 0.0);
    }
}

#[test]
fn every_foliage_preset_retains_blades_and_three_scales_of_tufts() {
    let field = GrassField { size: [17, 17], spacing: 8.0, reach: 106.0, samples: vec![0; 299].into(), ..Default::default() };
    let mut last = [0.0; 4];
    for foliage in [0.35, 0.6, 1.0, 2.5] {
        let preset = Meadow::for_view(foliage);
        let adjusted = preset.field(&field);
        let bands = preset.bands(adjusted.reach * shorter(foliage));
        assert!(bands.windows(2).all(|p| p[0] < p[1]));
        assert!(bands.iter().zip(last).all(|(a, b)| *a > b));
        assert!(adjusted.blades > 0.0);
        last = bands;
    }
    assert_eq!(last, [106.0, 176.0, 344.0, TUFT_REACH]);
}

#[test]
fn tuft_bands_overlap_above_a_meadow_and_stop_at_the_same_distance_on_both_grids() {
    let field = |size, spacing| GrassField { size: [size; 2], spacing, range: 0.0, ..Default::default() };
    for field in [field(65, 2.0), field(17, 8.0)] {
        let above = |height| field.tufts(Vec3::new(64.0, height, 64.0), 106.0, Meadow::for_view(2.5));
        assert_eq!(above(100.0)[0], 6 * 256 * 256);
        assert_eq!(above(150.0), [6 * 256 * 256, 6 * 128 * 128, 0]);
        assert_eq!(above(300.0), [0, 6 * 128 * 128, 6 * 64 * 64]);
        assert_eq!(above(TUFT_REACH - 0.1), [0, 0, 6 * 64 * 64]);
        assert_eq!(above(TUFT_REACH), [0; 3]);
        // A 128 m tile uses 32 by 32 outer roots in Quality. The two
        // fans remain past the original 544 m cutoff.
        let quality = Meadow::for_view(1.0);
        let far = |height| field.tufts(Vec3::new(64.0, height, 64.0), 68.0, quality);
        assert_eq!(far(680.0), [0, 0, 6 * 32 * 32]);
        assert_eq!(far(768.0), [0; 3]);
        let eye = Vec3::new(64.0, 12.0, 240.0);
        assert!(field.in_view(&looking(eye, eye - Vec3::Z), SIZE));
        assert!(!field.in_view(&looking(eye, eye + Vec3::Z), SIZE));
    }
}

// Compare the power in eight equally spaced directions. The centre square
// spans eight metres. Exclude wavelengths longer than a blade (soil and
// broad patches) and shorter than three pixels (the sampling grid).
fn grain_energy(side: usize, luminance: &[f32]) -> [f32; 8] {
    use rustfft::{FftPlanner, num_complex::Complex32};
    assert_eq!(luminance.len(), side * side);
    let fft = FftPlanner::<f32>::new().plan_fft_forward(side);
    let mut values: Vec<_> = luminance.iter().map(|&y| Complex32::new(y, 0.0)).collect();
    // A cosine taper avoids a seam where the Fourier transform repeats
    // the square. The two axes have the same window.
    let taper: Vec<_> = (0..side).map(|i| (std::f32::consts::PI * i as f32 / side as f32).sin().powi(2)).collect();
    for (i, v) in values.iter_mut().enumerate() {
        *v *= taper[i % side] * taper[i / side];
    }
    fft.process(&mut values);
    for y in 0..side {
        for x in 0..y {
            values.swap(y * side + x, x * side + y);
        }
    }
    fft.process(&mut values);
    let mut energy = [0.0; 8];
    let freq = |i: usize| if i > side / 2 { i as f32 - side as f32 } else { i as f32 };
    for (i, v) in values.iter().enumerate() {
        let k = Vec2::new(freq(i / side), freq(i % side));
        if (16.0..side as f32 / 3.0).contains(&k.length()) {
            let angle = k.y.atan2(k.x) * (8.0 / std::f32::consts::PI);
            energy[(angle.round() as i32).rem_euclid(8) as usize] += v.norm_sqr();
        }
    }
    energy
}

#[test]
fn the_spectrum_finds_parallel_strands() {
    let stripe: Vec<_> = (0..128 * 128).map(|i| (i % 4) as f32).collect();
    let power = grain_energy(128, &stripe);
    assert!(power[0] > 100.0 * power[1..].iter().sum::<f32>());
}

/// Writes a view as a PPM file into the folder that `HORIZON_TEST_IMAGES` names, for whoever wants to see what a number is about. `white`
/// is the light that comes out white.
fn keep(name: &str, pixels: &[Vec3], white: f32) {
    let Some(folder) = std::env::var_os("HORIZON_TEST_IMAGES") else { return };
    let mut file = format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).into_bytes();
    file.extend(pixels.iter().flat_map(|light| (*light / white).clamp(Vec3::ZERO, Vec3::ONE).to_array()).map(|v| (v.powf(1.0 / 2.2) * 255.0) as u8));
    std::fs::write(std::path::Path::new(&folder).join(format!("{name}.ppm")), file).unwrap();
}

/// Look into a single streamed tile at ground level. Compare depth with
/// the same bare tile so darkening the roots cannot fake blade coverage.
#[test]
#[ignore = "needs a GPU"]
fn streamed_meadow_covers_the_ground() {
    Rig::each(module_path!(), "streamed_meadow_covers_the_ground", |rig| {
        let camera = looking(Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.0, 0.0, -5.8));
        let settings = Settings3D { foliage: 1.0, gtao: false, bloom: false, taa: false, reflections: false, gi: GiMode::Sky, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = day(45.0, 60.0);
        let mut tile = primitives::cuboid(Vec3::ONE);
        tile.colors = Some(vec![[0, 0, 0, 255]; tile.positions.len()]);
        // No trees, and as high above the water as dry land is. At 0 the tile is the wet gravel of a bank.
        tile.uvs.fill(Vec2::new(0.0, 8.0));
        let mesh = stage.cook(&tile);
        // Place the tile before appending its layer. Stage::place shares
        // the index of the material and of the instance material slot.
        let layer = stage.world.materials.len() as u32 + 1;
        let ground = GpuMaterial {
            flags: MATERIAL_VERTEX_MASK,
            shader_class: CLASS_GROUND,
            reserved: [layer as f32, -1.0, -1.0, -1.0],
            ..Default::default()
        };
        stage.place(mesh, Vec3::NEG_Y * 0.5, Quat::IDENTITY, Vec3::new(128.0, 1.0, 128.0), ground);
        stage.world.materials.push(earth(Vec3::new(0.125, 0.159, 0.033)));
        stage.world.instances[0].user = 1 << 11;
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        let middle = bare.params[bare.params.len() / 2 + SIZE[0] as usize / 2] >> 24;
        assert_eq!(middle & PIXEL_CLASS, CLASS_GROUND, "{middle:#x}");
        let count = 65usize * 65;
        let mut samples = vec![GrassField::sample(0.0, 1.0) | (2 << 24); count];
        samples.resize(count + count.div_ceil(32), 0);
        stage.world.grass.push(GrassField {
            origin: Vec2::splat(-64.0),
            size: [65; 2],
            spacing: 2.0,
            samples: samples.into(),
            under: vec![0; count].into(),
            earths: Arc::new([Earth { material: layer, tint: 0, gives: gives::COLOR }]),
            blades: 225.0,
            blade_height: 0.55,
            blade_width: 0.014,
            leaves: 0.25,
            full: 7.0,
            reach: 106.0,
            patch_size: 8.0,
            own: [0.58, 0.22],
            root: [0.012, 0.026, 0.004],
            tip: [0.175, 0.246, 0.043],
            ..Default::default()
        });
        let shot = stage.shoot(&rig);
        let start = SIZE[0] as usize * SIZE[1] as usize / 3;
        let ground = bare.depth.iter().zip(&shot.depth).skip(start).filter(|(a, _)| **a > 0.0);
        let visible = ground.clone().filter(|(a, b)| b > a).count();
        let coverage = visible as f32 / ground.count() as f32;
        println!("{} meadow coverage {coverage:.3}", rig.name);
        // Project the same eight-metre square into each view. Uniform world
        // samples prevent the near edge from dominating the grazing angle.
        let measure = |camera: Camera, pixels: &[Vec3]| {
            let [width, height] = SIZE.map(|n| n as f32);
            let clip = crate::view::view_projection(&camera, width / height, Vec2::ZERO);
            let mut sum = Vec3::ZERO;
            for z in 0..128 {
                for x in 0..128 {
                    let p = Vec3::new((x as f32 + 0.5) / 16.0 - 4.0, 0.0, -6.0 - (z as f32 + 0.5) / 16.0);
                    let ndc = clip.project_point3(p - camera.position);
                    let i = (width * (0.5 + 0.5 * ndc.x)) as usize;
                    let j = (height * (0.5 - 0.5 * ndc.y)) as usize;
                    sum += pixels[i + j * SIZE[0] as usize];
                }
            }
            sum / (128.0 * 128.0)
        };
        let mut colors = [measure(camera, &shot.hdr), Vec3::ZERO, Vec3::ZERO];
        keep(&format!("{}_meadow_from_2_m", rig.name), &shot.hdr, 4_000.0);
        for (index, height, ahead) in [(1, 10.0, 10.0), (2, 30.0, 21.0)] {
            let camera = looking(Vec3::Y * height, Vec3::NEG_Z * ahead);
            stage.world.views[0].camera = camera;
            stage.world.views[0].previous = camera;
            stage.settle(&rig);
            let frame = stage.shoot(&rig);
            colors[index] = measure(camera, &frame.hdr);
            keep(&format!("{}_meadow_from_{height}_m", rig.name), &frame.hdr, 4_000.0);
        }
        let luma = colors.map(|color| color.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
        let [near, middle, far] = luma;
        let (low, high) = (middle.min(far), middle.max(far));
        println!("{} grass from 2, 10 and 30 m: {colors:.1?} luminance {luma:.1?}", rig.name);
        // Inspect just the terrain under the blades. Use the colour buffer
        // so the sun cannot impose its direction on the spectrum.
        let top = Camera {
            position: Vec3::new(0.0, 12.0, -10.0),
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            projection: crate::Projection3D::Orthographic { height: 8.0 },
            ..Default::default()
        };
        stage.world.views[0].camera = top;
        stage.world.views[0].previous = top;
        stage.world.grass.clear();
        stage.settle(&rig);
        let floor = stage.shoot(&rig);
        let color = |color: &u32| Vec3::from_slice(&color.to_le_bytes().map(|part| (f32::from(part) / 255.0).powi(2))[..3]);
        keep(&format!("{}_ground_from_above", rig.name), &floor.color.iter().map(color).collect::<Vec<_>>(), 0.25);
        let [width, side] = SIZE.map(|n| n as usize);
        let left = (width - side) / 2;
        let square: Vec<_> = floor.color.chunks_exact(width).flat_map(|row| &row[left..left + side]).map(|color| {
            let [r, g, b, _] = color.to_le_bytes().map(f32::from);
            Vec3::new(r * r, g * g, b * b).dot(Vec3::new(0.2126, 0.7152, 0.0722)) / (255.0 * 255.0)
        }).collect();
        let energy = grain_energy(side, &square);
        let ratio = energy.into_iter().fold(0.0, f32::max) / energy.into_iter().fold(f32::INFINITY, f32::min);
        println!("{} grain by angle {energy:.2?}, strongest / weakest {ratio:.3}", rig.name);
        assert!(ratio <= 1.5);
        // Count just the raised blades. The surface carries the rest. It was 0.754 before `grass_pixels` thinned the roots whose blades are
        // narrower than a pixel, and is 0.745 with it.
        assert!(coverage >= 0.74);
        assert!(low > 0.0 && high <= 1.05 * low);
        // The view from 2 m looks flat across blades in the sun, and the other two look down between them. That makes it 18 % brighter. At
        // the same angle it isn't: from 45 degrees it is the darkest of the three.
        assert!(near <= 1.2 * low && high <= 1.2 * near);
    });
}

/// Past the furthest blade the raised silhouette must still change depth.
/// Only half the field is planted. The other half remains bare.
#[test]
#[ignore = "needs a GPU"]
fn clumps_follow_the_density_map_beyond_the_blades() {
    Rig::each(module_path!(), "clumps_follow_the_density_map_beyond_the_blades", |rig| {
        let camera = looking(Vec3::new(0.0, 68.0, 235.0), Vec3::ZERO);
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = day(45.0, 0.0);
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(180.0, 1.0, 180.0), earth(Vec3::splat(0.2)));
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        let mut samples = vec![0; 17 * 17 + 10];
        for (i, sample) in samples[..17 * 17].iter_mut().enumerate() {
            if i % 17 < 8 {
                *sample = GrassField::sample(0.0, 1.0);
            }
        }
        stage.world.grass.push(GrassField {
            spacing: 8.0,
            origin: Vec2::splat(-64.0),
            size: [17; 2],
            blade_height: 0.55,
            reach: 106.0,
            samples: samples.into(),
            ..Default::default()
        });
        let shot = stage.shoot(&rig);
        let mut raised = [0; 2];
        for (i, (a, b)) in bare.depth.iter().zip(&shot.depth).enumerate() {
            if b > a {
                raised[usize::from(i % SIZE[0] as usize >= SIZE[0] as usize / 2)] += 1;
            }
        }
        assert!(raised[0] > 20 && raised[1] == 0, "{}: raised pixels {raised:?}", rig.name);
    });
}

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
        let draws: Vec<u32> = stage.buffer(&rig, &stage.passes.grass.views[0][0].as_ref().unwrap().draws);
        println!("{}: bundles by detail {:?}", rig.name, [draws[1], draws[6], draws[11]]);
        // Each square is there once, and on the whole the near ones come first.
        let patch = stage.passes.grass.views[0][0].as_ref().unwrap();
        let (from, to) = (patch.rooms[2] as usize, (patch.rooms[2] + draws[11]) as usize);
        let bundles: Vec<[u32; 2]> = stage.buffer(&rig, &patch.bundles);
        let far = &bundles[from..to];
        assert_eq!(far.iter().collect::<std::collections::HashSet<_>>().len(), far.len(), "{}: a bundle is there twice", rig.name);
        let away = |bundles: &[[u32; 2]]| {
            let of = |[square, _]: &[u32; 2]| Vec2::new(f32::from(*square as u16 as i16), f32::from((square >> 16) as u16 as i16)).length();
            bundles.iter().map(of).sum::<f32>() / bundles.len() as f32
        };
        let (first, second) = far.split_at(far.len() / 2);
        println!("{}: far bundles are {:.1} m away and then {:.1} m", rig.name, away(first), away(second));
        assert!(away(first) < away(second), "{}", rig.name);
        assert!([1, 6, 11].iter().all(|i| draws[*i] > 0 && draws[*i] < ROOM));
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

/// Far more blades than there is room for, of fields as large and as small as in a game.
fn too_much() -> GrassField {
    let samples = (0..151 * 151).map(|_| GrassField::sample(0.0, 1.0)).collect();
    GrassField { origin: Vec2::splat(-75.0), size: [151; 2], samples, blades: 400.0, blade_height: 0.6, full: 20.0, reach: 150.0, ..Default::default() }
}

/// What asks for too much is thinned out evenly, and the more the more it asks for. What fits stays as it is written.
#[test]
fn a_field_that_asks_for_too_much_is_thinner() {
    let camera = looking(Vec3::new(0.0, 9.0, 60.0), Vec3::new(0.0, 0.0, 0.0));
    let of = |field: &GrassField, camera: &Camera| field.fitting(camera, SIZE, field.reach, field.full, 1.0);
    let usual = GrassField { samples: too_much().samples, size: [151; 2], ..Default::default() };
    assert_eq!(of(&usual, &camera), usual.full, "a usual field fits");
    let much = too_much();
    let more = GrassField { blades: 1200.0, ..much.clone() };
    let (much_full, more_full) = (of(&much, &camera), of(&more, &camera));
    println!("full up to {much_full} and {more_full} m");
    assert!(more_full > 1.0 && more_full < much_full && much_full <= much.full);
    let small = GrassField { size: [31; 2], ..much.clone() };
    assert_eq!(of(&small, &camera), small.full, "a small field with as many blades fits");
    // Turning on the spot, all of them level or as steep.
    for steep in [0.0f32, -0.4] {
        let turned = [0.0f32, 0.7, 2.0, 4.0].map(|turn| {
            let rotation = Quat::from_rotation_y(turn) * Quat::from_rotation_x(steep);
            of(&more, &Camera { rotation, ..camera })
        });
        assert!(turned.iter().all(|full| (full - turned[0]).abs() < 0.02 * turned[0]), "it changes as the camera turns: {turned:?}");
    }
}

/// A field that asks for too much has no squares left out, which would be other ones in each picture.
#[test]
#[ignore = "needs a GPU"]
fn a_field_that_asks_for_too_much_stands_still() {
    Rig::each(module_path!(), "a_field_that_asks_for_too_much_stands_still", |rig| {
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(300.0, 1.0, 300.0), grey);
        stage.settle(&rig);
        let views = [([0.0, 1.6, 70.0], [0.0, 0.0, 0.0]), ([0.0, 9.0, 60.0], [0.0, 0.0, 0.0]), ([0.0, 40.0, 1.0], [0.0; 3]), ([60.0, 100.0, 60.0], [0.0; 3])];
        for blades in [400.0, 1500.0] {
            stage.world.grass = vec![GrassField { blades, ..too_much() }];
            for (from, to) in views {
                let camera = looking(from.into(), to.into());
                (stage.world.views[0].camera, stage.world.views[0].previous) = (camera, camera);
                let shots = [(); 2].map(|_| stage.shoot(&rig));
                let draws: Vec<u32> = stage.buffer(&rig, &stage.passes.grass.views[0][0].as_ref().unwrap().draws);
                let bundles = [draws[1], draws[6], draws[11]];
                println!("{}: {blades} blades from {from:?}: {bundles:?} bundles", rig.name);
                // The last square that finds no room takes its bundles off again, so a full list looks as if it had fitted.
                assert!(bundles.iter().all(|count| *count + 64 < ROOM), "{}", rig.name);
                assert!(shots[0].hdr == shots[1].hdr, "{}: it isn't the same twice", rig.name);
            }
        }
    });
}

/// Blades throw no shadows, so what they take from the ground's light comes from how many there are and how low the sun is. It isn't
/// much, because a meadow is as light as its ground on the whole.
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
            assert!(few < 0.98 && some < few - 0.03 && many < some - 0.03, "{}", rig.name);
        }
        assert!(light[1][1] < 0.95 * light[0][1], "{}: a low sun reaches the ground as well as a high one", rig.name);
    });
}

/// A meadow that ends on a bare floor, with the sun behind it. Its shade lies on the floor beside it, and nothing else changes.
#[test]
#[ignore = "needs a GPU"]
fn grass_throws_shade_on_the_floor_beside_it() {
    use crate::trial::GRASS_SHADE;
    Rig::each(module_path!(), "grass_throws_shade_on_the_floor_beside_it", |rig| {
        let camera = looking(Vec3::new(0.0, 6.0, 0.0), Vec3::new(0.0, 0.0, -0.01));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, reflections: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        // The light goes towards low x.
        let sun_direction = sun_from(30.0, 90.0);
        stage.world.environment = GpuEnvironment { sun_direction, sun_color: [100.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let light = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), light);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        // It grows from the middle of the picture on towards high x.
        let samples = (0..81 * 81).map(|at| GrassField::sample(0.0, if at % 81 >= 40 { 1.0 } else { 0.0 })).collect();
        let field = GrassField { origin: Vec2::splat(-10.0), spacing: 0.25, size: [81; 2], samples, blade_height: 0.5, ..Default::default() };
        stage.world.grass = vec![field];
        let [without, with] = [0.0, 1.0].map(|much| {
            GRASS_SHADE.set(much);
            stage.shoot(&rig)
        });
        GRASS_SHADE.set(GRASS_SHADE.usual);
        let crate::Projection3D::Perspective { fov } = camera.projection else { panic!("only perspective") };
        let across = (fov.to_radians() * 0.5).tan() * 6.0 * 2.0 / SIZE[1] as f32;
        let left = |low: f32, high: f32| {
            let x = |i: usize| ((i % SIZE[0] as usize) as f32 + 0.5 - 0.5 * SIZE[0] as f32) * across;
            let floor: Vec<_> = (0..bare.hdr.len()).filter(|i| (low..high).contains(&x(*i)) && with.depth[*i] == bare.depth[*i]).collect();
            assert!(floor.len() > 1_000, "{}: only {} pixels of the floor", rig.name, floor.len());
            let sum = |hdr: &[Vec3]| floor.iter().map(|i| hdr[*i].y).sum::<f32>();
            sum(&with.hdr) / sum(&without.hdr)
        };
        let [near, further, far] = [left(-0.5, -0.3), left(-0.8, -0.6), left(-3.0, -1.5)];
        println!("{}: of the light on the floor there is left {near:.2} beside the grass, {further:.2} further away and {far:.3} far away", rig.name);
        assert!(near < 0.8 && near < further && further <= 1.0, "{}", rig.name);
        assert!((far - 1.0).abs() < 1.0e-3, "{}", rig.name);
        // The blades keep their light.
        let changed = (0..bare.hdr.len()).filter(|i| with.depth[*i] != bare.depth[*i] && (with.hdr[*i] - without.hdr[*i]).abs().max_element() > 1.0e-3);
        assert_eq!(changed.count(), 0, "{}: blades have changed", rig.name);
    });
}

/// What a player sees of the floor in a field that is painted to the most: ahead from the height of their eyes, 45 degrees down and
/// straight down. More foliage leaves less of it, and that of `cinematic` next to nothing, without any other plants. The picture is
/// the same each time.
#[test]
#[ignore = "needs a GPU"]
fn the_most_foliage_hides_the_floor() {
    Rig::each(module_path!(), "the_most_foliage_hides_the_floor", |rig| {
        let eye = Vec3::new(0.3, 1.7, 0.2);
        for (way, along, least) in [("ahead", Vec3::NEG_Z, 0.05), ("45 degrees down", Vec3::new(0.0, -1.0, -1.0), 0.05), ("straight down", Vec3::new(0.0, -1.0, -0.001), 0.1)] {
            let camera = looking(eye, eye + along);
            let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(100.0, 1.0, 100.0), grey);
            stage.settle(&rig);
            let bare = stage.shoot(&rig);
            let samples = vec![GrassField::sample(0.0, 1.0); 201 * 201].into();
            stage.world.grass = vec![GrassField { origin: Vec2::splat(-50.0), spacing: 0.5, size: [201; 2], samples, blade_height: 0.4, leaves: 0.375, ..Default::default() }];
            let left = [0.0, 0.35, 0.6, 1.0, 2.5].map(|foliage| {
                stage.world.views[0].settings.foliage = foliage;
                let shot = stage.shoot(&rig);
                assert!(shot.depth == stage.shoot(&rig).depth, "{}: it isn't the same twice", rig.name);
                let floor = || (0..bare.depth.len()).filter(|i| bare.depth[*i] > 0.0);
                floor().filter(|i| shot.depth[*i] == bare.depth[*i]).count() as f32 / floor().count() as f32
            });
            println!("{}: looking {way}, of the floor is seen {left:.3?} with a foliage of 0, 0.35, 0.6, 1 and 2.5", rig.name);
            assert_eq!(left[0], 1.0, "{}: nothing grows with a foliage of 0", rig.name);
            assert!(left.windows(2).all(|two| two[1] < two[0]), "{}", rig.name);
            assert!(left[4] <= least, "{}: looking {way}", rig.name);
        }
    });
}

/// A game that is seen from above at an angle has no perspective either, and its grass is as dense wherever it looks.
#[test]
fn a_slanted_view_without_perspective_asks_from_the_same_distance_everywhere() {
    let field = meadow(201, None);
    let ahead = Vec3::new(0.0, -(35.0f32.to_radians()).sin(), -(35.0f32.to_radians()).cos());
    for seen in [Vec3::ZERO, Vec3::Z * 40.0, Vec3::new(-20.0, 0.0, -45.0)] {
        for back in [30.0, 1000.0] {
            let camera = looking(seen - ahead * back, seen);
            let camera = Camera { projection: crate::Projection3D::Orthographic { height: 20.0 }, ..camera };
            let away = eye_of(&camera, &[&field]).distance(seen);
            assert!((away - 17.32).abs() < 0.05, "{seen} from {back} m: {away}");
        }
    }
}

/// The editor looks from above without perspective, and its camera stands a kilometre back.
#[test]
#[ignore = "needs a GPU"]
fn grass_is_there_in_a_view_without_perspective() {
    Rig::each(module_path!(), "grass_is_there_in_a_view_without_perspective", |rig| {
        let hidden = |up: f32, projection: crate::Projection3D| {
            let camera = Camera { projection, ..looking(Vec3::new(0.3, up, 0.2), Vec3::new(0.3, 0.0, 0.199)) };
            let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
            let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
            let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
            let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
            stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(100.0, 1.0, 100.0), grey);
            stage.settle(&rig);
            let bare = stage.shoot(&rig);
            stage.world.grass = vec![meadow(201, None)];
            let shot = stage.shoot(&rig);
            (0..bare.hdr.len()).filter(|i| shot.hdr[*i] != bare.hdr[*i]).count() as f32 / bare.hdr.len() as f32
        };
        let near = hidden(6.0, crate::Projection3D::Perspective { fov: 60.0 });
        let flat = [50.0, 1000.0].map(|up| hidden(up, crate::Projection3D::Orthographic { height: 6.93 }));
        println!("{}: grass is in {near:.3} of the picture, and without perspective in {flat:.3?}", rig.name);
        assert!(near > 0.3 && flat.iter().all(|flat| (flat - near).abs() < 0.15), "{}", rig.name);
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

/// A terrace a metre high. Between the samples of the map before it and on it the ground is somewhere on the wall, which gets no
/// colour of grass all the same, and no blades hang in the air before it.
#[test]
#[ignore = "needs a GPU"]
fn a_wall_in_a_meadow_stays_bare() {
    Rig::each(module_path!(), "a_wall_in_a_meadow_stays_bare", |rig| {
        let camera = looking(Vec3::new(0.0, 1.1, 2.0), Vec3::new(0.0, 1.1, -2.0));
        let settings = Settings3D { gtao: false, bloom: false, taa: false, ..Default::default() };
        let mut stage = Stage::new(&rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
        stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ambient: [1.0; 3], ..Zeroable::zeroed() };
        let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
        let light = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
        stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(200.0, 1.0, 200.0), light);
        stage.place(cube, Vec3::new(0.0, 0.5, -12.25), Quat::IDENTITY, Vec3::new(200.0, 1.0, 20.0), light);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        // The wall stands at -2.25, in the middle between two rows of the map.
        let samples = (0..40 * 40).map(|at| GrassField::sample(if at / 40 < 16 { 1.0 } else { 0.0 }, 1.0)).collect();
        let low = GrassField { low: 0.0, range: 1.0, blade_height: 0.12, blades: 300.0, ..Default::default() };
        stage.world.grass = vec![GrassField { origin: Vec2::splat(-10.0), spacing: 0.5, size: [40; 2], samples, ..low }];
        let shot = stage.shoot(&rig);
        let crate::Projection3D::Perspective { fov } = camera.projection else { panic!("only perspective") };
        let across = (fov.to_radians() * 0.5).tan() * 4.25 * 2.0 / SIZE[1] as f32;
        // Above the tips of what grows at its foot and below those that lean over its edge.
        let wall = |i: usize| (0.35..0.8).contains(&(1.1 + (SIZE[1] as f32 * 0.5 - (i / SIZE[0] as usize) as f32) * across));
        let pixels: Vec<_> = (0..bare.hdr.len()).filter(|i| wall(*i)).collect();
        let other = pixels.iter().filter(|i| shot.depth[**i] != bare.depth[**i] || (shot.hdr[**i].y / bare.hdr[**i].y - 1.0).abs() > 0.02);
        let (other, grown) = (other.count(), (0..bare.hdr.len()).filter(|i| shot.depth[*i] != bare.depth[*i]).count());
        println!("{}: {other} of {} pixels of the wall have grass on them, and {grown} pixels are blades", rig.name, pixels.len());
        assert!(pixels.len() > 10_000 && grown > 1_000, "{}: {}", rig.name, pixels.len());
        assert!(other * 500 < pixels.len(), "{}: {other}", rig.name);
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
            stage.world.wind = Wind { direction: Vec2::new(1.0, 0.3), strength: 1.0, time, ..Wind::default() };
            let shot = stage.shoot(&rig);
            let encoder = rig.device.encoder("read back");
            let motion = rig.read(encoder, &[(&stage.targets.motion.texture, horizon_gpu::TextureAspect::All, 1)]).remove(0);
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

/// Sun and sky of a clear day. The light goes along -Z where `turn` is 0.
fn day(height: f32, turn: f32) -> GpuEnvironment {
    GpuEnvironment {
        sun_direction: sun_from(height, turn),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [NOON_LUX; 3],
        sky_intensity: 1.0,
        gi_intensity: 1.0,
        gi_mode: GiMode::Sky as u32,
        flags: SKY_ATMOSPHERE,
        ..Default::default()
    }
}

/// A plain of one colour or picture, and the number of its material.
fn plain(rig: &Rig, camera: Camera, earth: GpuMaterial) -> (Stage, u32) {
    let settings = Settings3D { gtao: false, bloom: false, taa: false, reflections: false, gi: GiMode::Sky, ..Default::default() };
    let mut stage = Stage::new(rig, View3D { extent: SIZE, camera, previous: camera, settings, ..Default::default() });
    let cube = stage.cook(&primitives::cuboid(Vec3::ONE));
    stage.place(cube, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(400.0, 1.0, 400.0), earth);
    let number = stage.world.materials.iter().position(|material| *material == earth).unwrap() as u32;
    (stage, number)
}

fn earth(color: Vec3) -> GpuMaterial {
    GpuMaterial { base_color: color.extend(1.0).into(), roughness: 0.9, ..Default::default() }
}

/// What the light of a meadow is to that of the bare ground under it, for one colour of ground and grass: seen from above and at
/// eye level, with a high and a low sun, behind the camera and in front of it.
fn against_the_ground(rig: &Rig, ground: Vec3, field: &GrassField, show: &str) -> Vec<Vec3> {
    let mut found = Vec::new();
    for (place, from, at) in [
        ("from above", Vec3::new(0.0, 25.0, 0.0), Vec3::new(0.0, 0.0, -25.0)),
        ("at eye level", Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 0.0, -12.0)),
    ] {
        let (mut stage, material) = plain(rig, looking(from, at), earth(ground));
        stage.world.environment = day(45.0, 0.0);
        stage.settle(rig);
        for (height, turn, sun) in [(50.0, 0.0, "high behind"), (50.0, 180.0, "high in front"), (15.0, 0.0, "low behind"), (15.0, 180.0, "low in front")] {
            stage.world.environment = day(height, turn);
            stage.world.grass.clear();
            let bare = stage.shoot(rig);
            stage.world.grass = vec![GrassField { earths: Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]), ..field.clone() }];
            let shot = stage.shoot(rig);
            // The middle of the picture, without the horizon.
            let pixels: Vec<_> = (0..bare.hdr.len())
                .filter(|i| bare.depth[*i] > 0.0 && (SIZE[1] as usize / 3..SIZE[1] as usize * 5 / 6).contains(&(i / SIZE[0] as usize)))
                .collect();
            let mean = |hdr: &[Vec3]| pixels.iter().map(|i| hdr[*i]).sum::<Vec3>() / pixels.len() as f32;
            let part = mean(&shot.hdr) / mean(&bare.hdr);
            println!("{}: {show}, {place}, sun {sun}: {part:.2} of the ground", rig.name);
            found.push(part);
        }
    }
    found
}

/// With colours of its own, or with those of the ground as far as `own` leaves them.
fn meadow(size: u32, own: Option<[f32; 2]>) -> GrassField {
    let count = size as usize * size as usize;
    GrassField {
        origin: Vec2::splat(size as f32 * -0.25),
        spacing: 0.5,
        size: [size; 2],
        samples: vec![GrassField::sample(0.0, 1.0); count].into(),
        under: vec![0; if own.is_some() { count } else { 0 }].into(),
        reach: 160.0,
        own: own.unwrap_or([1.0; 2]),
        ..Default::default()
    }
}

#[test]
#[ignore = "needs a GPU, only prints"]
fn how_light_grass_is() {
    Rig::each(module_path!(), "how_light_grass_is", |rig| {
        let ground = Vec3::new(0.125, 0.159, 0.033);
        let mud = Vec3::new(0.187, 0.115, 0.054);
        against_the_ground(&rig, ground, &meadow(400, Some([0.0; 2])), "colour of the ground");
        against_the_ground(&rig, ground, &meadow(400, Some([0.0, 0.3])), "tips a third their own");
        against_the_ground(&rig, mud, &meadow(400, Some([0.0, 0.3])), "on mud, tips a third their own");
    });
}

/// A meadow with patches is as light as one without on the whole. Some places of a few metres are greener and others yellower, and
/// from one place to the next there is no line, also not where the last blades are.
#[test]
#[ignore = "needs a GPU"]
fn a_meadow_has_patches() {
    Rig::each(module_path!(), "a_meadow_has_patches", |rig| {
        let (mut stage, material) = plain(&rig, looking(Vec3::new(0.0, 60.0, 0.0), Vec3::new(0.0, 0.0, -0.1)), earth(Vec3::new(0.125, 0.159, 0.033)));
        stage.world.environment = day(50.0, 0.0);
        stage.settle(&rig);
        let field = GrassField { earths: Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]), reach: 90.0, ..meadow(400, Some([0.0, 0.3])) };
        // The mean colours of squares of 40 pixels, which are about 4 m.
        const WIDE: usize = 40;
        let mut squares = |field: GrassField| {
            stage.world.grass = vec![field];
            let shot = stage.shoot(&rig);
            let of = |x: usize, y: usize| {
                let rows = (y * WIDE..(y + 1) * WIDE).flat_map(|y| (x * WIDE..(x + 1) * WIDE).map(move |x| y * SIZE[0] as usize + x));
                rows.map(|i| shot.hdr[i]).sum::<Vec3>() / (WIDE * WIDE) as f32
            };
            (0..SIZE[1] as usize / WIDE).flat_map(|y| (0..SIZE[0] as usize / WIDE).map(move |x| (x, y))).map(|(x, y)| of(x, y)).collect::<Vec<Vec3>>()
        };
        let plain = squares(field.clone());
        let patchy = squares(GrassField { patch_size: 12.0, patch_height: 0.6, patch_color: 0.8, ..field });
        let mean = |all: &[Vec3]| all.iter().sum::<Vec3>() / all.len() as f32;
        // Red to green, which is what makes a meadow yellow.
        let hues = |all: &[Vec3]| {
            let mut hues: Vec<f32> = all.iter().map(|c| c.x / c.y).collect();
            hues.sort_by(f32::total_cmp);
            hues[hues.len() * 9 / 10] - hues[hues.len() / 10]
        };
        let (light, before, after) = (mean(&patchy) / mean(&plain), hues(&plain), hues(&patchy));
        println!("{}: {light:.3} of the light, the hue differs by {after:.3} in place of {before:.3}", rig.name);
        assert!((light - 1.0).abs().max_element() < 0.12, "{}: {light}", rig.name);
        assert!(after > 0.12 && after > 3.0 * before, "{}: {after} and {before}", rig.name);
    });
}

/// Grass on plain blocks and on grey ground is green and not like straw. On other ground it has the colour of that, and everywhere
/// if somebody wants it.
#[test]
#[ignore = "needs a GPU"]
fn grass_stays_green_on_blocks() {
    Rig::each(module_path!(), "grass_stays_green_on_blocks", |rig| {
        let field = meadow(400, Some([0.0, 0.3]));
        let on = |ground: Vec3, gives: u32| {
            let (mut stage, material) = plain(&rig, looking(Vec3::new(0.0, 6.0, 0.0), Vec3::new(0.0, 0.0, -4.0)), earth(ground));
            stage.world.environment = day(50.0, 0.0);
            stage.settle(&rig);
            let bare = stage.shoot(&rig);
            stage.world.grass = vec![GrassField { earths: Arc::new([Earth { material, tint: 0, gives }]), ..field.clone() }];
            let shot = stage.shoot(&rig);
            // What the grass would be as a ground, with 1 for green.
            let [grass, bare] = [&shot, &bare].map(|shot| shot.hdr.iter().sum::<Vec3>());
            let color = grass / bare * ground;
            println!("{}: ground {ground:.3} that gives {gives}, grass {:.3}", rig.name, color / color.y);
            color / color.y
        };
        let (putty, grey, mud) = (Vec3::new(0.52, 0.49, 0.44), Vec3::splat(0.5), Vec3::new(0.187, 0.115, 0.054));
        for (ground, gives) in [(putty, gives::NOTHING), (mud, gives::NOTHING), (grey, gives::COLOR)] {
            let color = on(ground, gives);
            assert!(color.x < 0.95 && color.z < 0.6, "{}: {color} on {ground}", rig.name);
        }
        for (ground, gives) in [(mud, gives::COLOR), (Vec3::new(0.125, 0.159, 0.033), gives::COLOR), (grey, gives::ANY_COLOR)] {
            let (color, own) = (on(ground, gives), ground / ground.y);
            assert!((color - own).abs().max_element() < 0.3, "{}: {color} on {ground}", rig.name);
        }
    });
}

/// Grass and the ground under it get darker in the rain, but not under a roof, and as long as nothing is wet the picture stays.
/// The same where blades are kept and where the ground is drawn once.
#[test]
#[ignore = "needs a GPU"]
fn rain_falls_on_grass_too() {
    use crate::trial::{GRASS_KEPT, GROUND_ONCE};
    // Of blades that are kept, two at the very same depth may change places from picture to picture.
    fn same<T: PartialEq>(a: &[T], b: &[T], kept: f32) -> bool {
        let others = a.iter().zip(b).filter(|(a, b)| a != b).count();
        a.len() == b.len() && others as f32 <= kept * 0.001 * a.len() as f32
    }
    Rig::each(module_path!(), "rain_falls_on_grass_too", |rig| {
        let camera = looking(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 0.0, -4.0));
        let (mut stage, _) = plain(&rig, camera, earth(Vec3::new(0.3, 0.2, 0.1)));
        stage.world.environment = day(50.0, 0.0);
        stage.settle(&rig);
        stage.world.grass = vec![meadow(200, Some([0.0, 0.3]))];
        for all in [0.0, 1.0] {
            GRASS_KEPT.set(all);
            GROUND_ONCE.set(all);
            let dry = stage.shoot(&rig);
            let mut cover = Cover::default();
            cover.follow(Vec2::ZERO);
            while let Some(cell) = cover.next_cell() {
                cover.tell(cell, Some(if cell.place().x > 0.0 { 3.0 } else { 0.0 }));
            }
            let rain = Weather3D { rain: 1.0, cover: Some(Arc::new(cover)), ..Default::default() };
            stage.world.weather = Some(rain.clone());
            let first = stage.shoot(&rig);
            assert!(same(&first.hdr, &dry.hdr, all) && same(&first.color, &dry.color, all), "{}: the first drops change it already", rig.name);
            stage.world.weather = Some(Weather3D { wetness: 1.0, ..rain });
            let wet = stage.shoot(&rig);
            assert!(same(&wet.depth, &dry.depth, all), "{}: other blades", rig.name);
            // The roof is on the right. On both sides without what is near its edge.
            let part = |color: &[u32], from: usize, to: usize| -> Vec<u32> { color.chunks(SIZE[0] as usize).flat_map(|row| row[from..to].to_vec()).collect() };
            let light = |color: &[u32]| color.iter().flat_map(|word| word.to_le_bytes()).map(|part| f32::from(part).powi(2)).sum::<f32>();
            let left = light(&part(&wet.color, 0, 160)) / light(&part(&dry.color, 0, 160));
            println!("{}: wet grass has {left} of its colour", rig.name);
            assert!((0.5..0.9).contains(&left), "{}: {left}", rig.name);
            // The ground goes on to where the map has begun to end, and there it rains on everything.
            let known = part(&dry.depth.iter().map(|depth| u32::from(*depth > camera.near / 80.0)).collect::<Vec<_>>(), 480, 640);
            let under = |shot: &[u32]| -> Vec<u32> { part(shot, 480, 640).into_iter().zip(&known).filter(|(_, known)| **known == 1).map(|(color, _)| color).collect() };
            let (now, before) = (under(&wet.color), under(&dry.color));
            println!("{}: {} of {} pixels below the roof are others", rig.name, now.iter().zip(&before).filter(|(a, b)| a != b).count(), now.len());
            assert!(now.len() > 160 * 200 && same(&now, &before, all), "{}: it rains through the roof", rig.name);
            stage.world.weather = None;
            assert!(same(&stage.shoot(&rig).hdr, &dry.hdr, all), "{}: it stays wet", rig.name);
        }
        GRASS_KEPT.set(GRASS_KEPT.usual);
        GROUND_ONCE.set(GROUND_ONCE.usual);
    });
}

/// What the light with grass is to that without, for each of `bands` strips of the picture. Up and down, or across.
fn strips(bare: &[Vec3], shot: &[Vec3], depth: &[f32], bands: usize, across: bool) -> Vec<f32> {
    let [wide, high] = SIZE.map(|side| side as usize);
    let mut sums = vec![[0.0f32; 2]; bands];
    for at in (0..bare.len()).filter(|at| depth[*at] > 0.0) {
        let band = if across { at % wide * bands / wide } else { at / wide * bands / high };
        sums[band][0] += shot[at].element_sum();
        sums[band][1] += bare[at].element_sum();
    }
    sums.into_iter().filter(|sum| sum[1] > 0.0).map(|[shot, bare]| shot / bare).collect()
}

/// Behind the last blade the ground is as dark as the meadow before it and has tufts. Without that it is as it would be without any grass.
#[test]
#[ignore = "needs a GPU"]
fn a_meadow_goes_on_behind_its_last_blade() {
    use crate::trial::FAR_GROUND;
    Rig::each(module_path!(), "a_meadow_goes_on_behind_its_last_blade", |rig| {
        // All that is seen is further away than the last blade, and not yet as far as the meadow ends.
        let camera = looking(Vec3::new(0.0, 40.0, 0.0), Vec3::new(0.0, 0.0, -0.1));
        let (mut stage, material) = plain(&rig, camera, earth(Vec3::new(0.125, 0.159, 0.033)));
        stage.world.environment = day(40.0, 60.0);
        stage.settle(&rig);
        let bare = stage.shoot(&rig);
        let earths = Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]);
        stage.world.grass = vec![GrassField { reach: 30.0, earths, ..meadow(400, Some([0.0; 2])) }];
        let [before, now] = [1.0, 2.0].map(|way| {
            FAR_GROUND.set(way);
            let shot = stage.shoot(&rig);
            assert!(shot.depth == bare.depth, "{}: there are blades", rig.name);
            let light: Vec<_> = bare.hdr.iter().zip(&shot.hdr).map(|(bare, shot)| shot.element_sum() / bare.element_sum()).collect();
            let mean = light.iter().sum::<f32>() / light.len() as f32;
            let spread = (light.iter().map(|light| (light - mean) * (light - mean)).sum::<f32>() / light.len() as f32).sqrt();
            println!("{}: with far_ground={way} it is {mean:.3} times as light, and the spread is {spread:.3}", rig.name);
            [mean, spread]
        });
        FAR_GROUND.set(FAR_GROUND.usual);
        assert!((before[0] - 1.0).abs() < 0.01 && before[1] < 0.01, "{}: {before:?}", rig.name);
        // The colour alone makes it 0.82 times as light, which is `deep` in grass.wgsl for all the blades of `high` over this earth. The
        // rest is the sky that it mirrors less of, see `MIRRORS`, and earth as dark as this one shines with that for a good part.
        assert!((now[0] - 0.73).abs() < 0.03 && (0.02..0.2).contains(&now[1]), "{}: {now:?}", rig.name);
    });
}

/// A small field gets less memory and fewer places are looked at for it, and nobody sees a difference.
#[test]
#[ignore = "needs a GPU"]
fn a_small_field_costs_less_and_looks_the_same() {
    use crate::trial::GRASS_ROOM;
    Rig::each(module_path!(), "a_small_field_costs_less_and_looks_the_same", |rig| {
        let camera = looking(Vec3::new(3.3, 1.7, 9.0), Vec3::new(0.0, 0.0, -4.0));
        let (mut stage, material) = plain(&rig, camera, earth(Vec3::new(0.125, 0.159, 0.033)));
        stage.world.environment = day(20.0, 60.0);
        // Beside the camera, under it, on both edges of the picture and one behind it.
        for (x, z, long) in [(0.0, 0.0, 9), (-9.0, -12.0, 13), (4.0, 7.0, 7), (9.5, -3.0, 11), (0.0, 25.0, 9), (-30.0, -40.0, 41)] {
            let field = GrassField { origin: Vec2::new(x, z), earths: Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]), ..meadow(long, Some([0.5; 2])) };
            stage.world.grass.push(field);
        }
        stage.settle(&rig);
        let shots = [0.0, 1.0].map(|on| {
            GRASS_ROOM.set(on);
            stage.shoot(&rig)
        });
        GRASS_ROOM.set(GRASS_ROOM.usual);
        let other = shots[0].hdr.iter().zip(&shots[1].hdr).filter(|(a, b)| a != b).count();
        println!("{}: {other} pixels of {} differ", rig.name, shots[0].hdr.len());
        // Two blades at the very same depth may be drawn the other way round.
        assert!(other * 10_000 < shots[0].hdr.len(), "{}", rig.name);
    });
}

/// A blade looks the same whether it is worked out once or by each of its corners, and also where the list of all blades is full.
#[test]
#[ignore = "left out as long as `grass_kept` is off, because on Vulkan 1,867 of 256,000 pixels are others with it"]
fn blades_that_are_kept_look_the_same() {
    use crate::trial::GRASS_KEPT;
    Rig::each(module_path!(), "blades_that_are_kept_look_the_same", |rig| {
        let camera = looking(Vec3::new(0.0, 1.2, 0.0), Vec3::new(0.0, 0.0, -5.0));
        let (mut stage, material) = plain(&rig, camera, earth(Vec3::new(0.125, 0.159, 0.033)));
        stage.world.environment = day(30.0, 60.0);
        stage.settle(&rig);
        // Two fields, half of whose blades are leaves in the second. It lies on a slope.
        let earths: Arc<[Earth]> = Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]);
        let slope: Arc<[u32]> = (0..60 * 60).map(|at| GrassField::sample((at % 60) as f32 / 59.0, 1.0)).collect();
        stage.world.grass = vec![
            GrassField { origin: Vec2::new(-30.0, -50.0), earths: earths.clone(), ..meadow(60, Some([0.5; 2])) },
            GrassField { origin: Vec2::new(-0.5, -50.0), earths, samples: slope, range: 4.0, leaves: 0.5, ..meadow(60, Some([0.5; 2])) },
        ];
        let mut shoot = |kept: f32, most: Option<u32>| {
            GRASS_KEPT.set(kept);
            stage.passes.grass.most_kept = most;
            // The motion of a blade is what the wind has done since the frame before.
            let [_, shot] = [3.0, 3.05].map(|time| {
                stage.world.wind = Wind { direction: Vec2::new(1.0, 0.3), strength: 0.7, time, ..Wind::default() };
                stage.shoot(&rig)
            });
            let motion = rig.read(rig.device.encoder("read back"), &[(&stage.targets.motion.texture, horizon_gpu::TextureAspect::All, 1)]).remove(0);
            let left: u32 = stage.passes.grass.views[0]
                .iter()
                .flatten()
                .filter_map(|patch| patch.keep.as_ref())
                .map(|keep| stage.buffer::<u32>(&rig, &keep.draws).chunks(5).skip(3).map(|draw| draw[1]).sum::<u32>())
                .sum();
            (shot, motion, left)
        };
        let (each, each_moves, _) = shoot(0.0, None);
        // The list only grows, so the short one comes first.
        let (full, full_moves, without_room) = shoot(1.0, Some(4096));
        let (kept, kept_moves, left) = shoot(1.0, None);
        let (again, again_moves, _) = shoot(1.0, None);
        GRASS_KEPT.set(GRASS_KEPT.usual);
        let count = each.hdr.len();
        println!("{}: {without_room} bundles had no room in a short list and {left} in a long one", rig.name);
        assert!(without_room > 0 && left == 0, "{}", rig.name);
        // The card may write the bundles in another order each time. What that changes has nothing to do with the length of the list.
        let twice = (0..count).filter(|at| again.hdr[*at] != kept.hdr[*at] || again_moves[*at] != kept_moves[*at]).count();
        let close = (0..count).filter(|at| full.hdr[*at] != kept.hdr[*at] && (full.depth[*at] - kept.depth[*at]).abs() <= 1.0e-5 * kept.depth[*at]).count();
        println!("{}: {twice} pixels are others when the long list is drawn twice, and {close} of those with a short list are as far away", rig.name);
        // To the last bit, but for two blades at the very same depth.
        let other = (0..count).filter(|at| full.hdr[*at] != kept.hdr[*at] || full_moves[*at] != kept_moves[*at]).count();
        println!("{}: {other} pixels of {count} are others with a short list", rig.name);
        assert!(other * 1_000 < count, "{}", rig.name);
        // What is kept is rounded, so here and there an edge goes to the pixel beside it.
        let edges = (0..count).filter(|at| (each.depth[*at] - kept.depth[*at]).abs() > 0.01 * each.depth[*at].max(kept.depth[*at])).count();
        let light = [&each, &kept].map(|shot| shot.hdr.iter().sum::<Vec3>());
        let speed = [&each_moves, &kept_moves].map(|moves| moves.iter().map(|m| Vec2::new(half(m & 0xffff), half(m >> 16)).length()).sum::<f32>());
        println!("{}: {edges} edges moved, light {light:?}, motion {speed:?}", rig.name);
        assert!(edges * 50 < count, "{}", rig.name);
        assert!(((light[0] - light[1]).abs() / light[0]).max_element() < 0.002, "{}", rig.name);
        assert!(speed[0] > 1.0 && (speed[0] - speed[1]).abs() < 0.01 * speed[0], "{}", rig.name);
    });
}

/// The ground under grass is the same whether one draw or two make it, on metal too, whose shine goes where old blades lie.
#[test]
#[ignore = "needs a GPU"]
fn ground_in_one_draw_looks_the_same() {
    use crate::trial::GROUND_ONCE;
    Rig::each(module_path!(), "ground_in_one_draw_looks_the_same", |rig| {
        if !rig.device.device.features().contains(TWO_COLORS) {
            println!("{}: can't blend with two colours", rig.name);
            return;
        }
        for metallic in [0.0, 1.0] {
            let ground = GpuMaterial { metallic, ..earth(Vec3::new(0.3, 0.2, 0.1)) };
            let (mut stage, _) = plain(&rig, looking(Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.0, 0.0, -3.0)), ground);
            stage.world.environment = day(30.0, 60.0);
            stage.settle(&rig);
            // Thinner from left to right, so there is ground with old blades, some between them and some only in their shade. With half
            // as many blades hardly any would lie there.
            let samples = (0..80 * 80).map(|at| GrassField::sample(0.0, 1.0 - (at % 80) as f32 / 60.0)).collect();
            stage.world.grass = vec![GrassField { samples, blades: 300.0, ..meadow(80, None) }];
            let [twice, once] = [0.0, 1.0].map(|once| {
                GROUND_ONCE.set(once);
                stage.shoot(&rig)
            });
            GROUND_ONCE.set(GROUND_ONCE.usual);
            // Old blades have a roughness of 1.
            let old = twice.params.iter().filter(|params| *params & 0xff == 0xff).count();
            let params = twice.params.iter().zip(&once.params).filter(|(a, b)| a != b).count();
            // Two cards may round what they blend differently, and so may two ways to say it.
            let step = |a: u32, b: u32| a.to_le_bytes().iter().zip(b.to_le_bytes()).map(|(a, b)| a.abs_diff(b)).max();
            let colors = twice.color.iter().zip(&once.color).filter(|(a, b)| step(**a, **b) > Some(1)).count();
            println!("{}: metal {metallic}, {old} pixels of old blades, {params} are made of something else and {colors} have another colour", rig.name);
            assert!(old > 1_000 && params == 0 && colors == 0, "{}", rig.name);
        }
    });
}

/// One draw for the ground is only for fields of which no two lie over each other. Those of a meadow share their edges.
#[test]
fn fields_that_only_touch_do_not_overlap() {
    let at = |x: f32, z: f32| GrassField { origin: Vec2::new(x, z), ..meadow(41, None) };
    let (one, beside, over) = (at(0.0, 0.0), at(20.0, 0.0), at(19.0, 19.0));
    assert!(!overlap(&[&one]) && !overlap(&[&one, &beside]) && !overlap(&[&beside, &one]));
    assert!(overlap(&[&one, &over]) && overlap(&[&beside, &one, &over]));
}

/// The rings go on where the one before them ends, so each square is looked at once.
#[test]
fn rings_leave_no_group_out() {
    let [.., whole] = RINGS;
    let rings = &RINGS[..3];
    assert_eq!([rings[0][0], rings[2][1]], whole);
    assert!(rings.windows(2).all(|pair| pair[0][1] == pair[1][0]) && rings.iter().all(|[from, to]| from < to));
}

/// The words that the card counts in, and the ones beside them.
#[test]
fn nothing_is_counted_before_the_first_bundle() {
    let parts = blade_strips(&mut vec![], BENDS, [1; 3]);
    let all = nothing(&parts);
    assert!(all.iter().all(|args| args[1] == 0));
    assert_eq!(all[..3], all[6..9]);
    assert_eq!(all[..3], all[9..]);
    // Of a dispatch the three words from the second on are read.
    assert!(all[3..6].iter().all(|args| args[2..4] == [1, 1]));
    assert_eq!(size_of_val(&all) as u64, DRAW_SIZE * 12);
    let source = include_str!("grass.wgsl");
    assert!(source.contains("array<vec4<u32>, 4>") && KEPT_SIZE == 64);
}

/// The order of `outwards` in grass.wgsl has every number once, and no near one after both of its sides.
#[test]
fn squares_go_outwards() {
    let outwards = |at: i32, middle: i32, many: i32| {
        let m = middle.clamp(0, many - 1);
        let both = m.min(many - 1 - m);
        match at {
            at if at <= 2 * both => m + if at & 1 == 1 { (at + 1) / 2 } else { -(at / 2) },
            at if m == both => at,
            at => many - 1 - at,
        }
    };
    for many in 1..12 {
        for middle in -3..many + 3 {
            let order: Vec<_> = (0..many).map(|at| outwards(at, middle, many)).collect();
            let away: Vec<_> = order.iter().map(|at| (at - middle.clamp(0, many - 1)).abs()).collect();
            assert!((0..many).all(|at| order.contains(&at)), "{many} around {middle}: {order:?}");
            assert!(away.is_sorted(), "{many} around {middle}: {order:?}");
        }
    }
}

/// Each corner of a blade is there once, and its triangles are those of a strip.
#[test]
fn a_blade_shares_its_corners() {
    let mut corners = vec![];
    for (detail, shoots) in [(BENDS, [1; 3]), (MEADOW_BENDS, SHOOTS)] {
        let parts = blade_strips(&mut corners, detail, shoots);
        for ((bends, shoots), part) in detail.into_iter().zip(shoots).zip(parts) {
            let each = bends * 2 + 3;
            let own = &corners[part];
            assert_eq!(own.len() as u32, shoots * BUNDLE * (bends * 2 + 1) * 3);
            for (at, triangle) in own.chunks(3).enumerate() {
                let (blade, step) = (at as u32 / (each - 2), at as u32 % (each - 2));
                assert_eq!(triangle, [0, 1, 2].map(|corner| (blade * each + step + corner) as u16));
            }
            assert_eq!(own.iter().max(), Some(&((shoots * BUNDLE * each - 1) as u16)));
        }
    }
}

/// At the end of meadow_bend every extra pair of corners has landed
/// on a retained pair. Check the actual indexed strips, including
/// the last triangle that holds a stalk's tip.
#[test]
fn folded_shoots_leave_the_next_strip_without_overlap() {
    let mut corners = vec![];
    let parts = blade_strips(&mut corners, MEADOW_BENDS, SHOOTS);
    for tier in 0..2 {
        let (bends, next) = (MEADOW_BENDS[tier], MEADOW_BENDS[tier + 1]);
        let collapse = |vertex: u16| {
            let level = u32::from(vertex) / 2;
            if level == bends + 1 {
                return 2 * (next + 1);
            }
            let knee = next != 0 && 4 * level > bends + 1;
            2 * u32::from(knee) + u32::from(vertex % 2)
        };
        let strip = |i: usize| {
            corners[parts[i].clone()].chunks_exact(3).take((2 * MEADOW_BENDS[i] + 1) as usize)
        };
        let folded = strip(tier).filter_map(|tri| {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(collapse);
            (a != b && b != c && c != a).then_some([a, b, c])
        });
        assert!(folded.eq(strip(tier + 1).map(|tri| [tri[0], tri[1], tri[2]].map(u32::from))));
    }
}

/// A quality with fewer blades can have more of them near by. Further away nothing is different, and nowhere is there a step.
#[test]
fn more_blades_near_by_are_none_further_away() {
    let shares = |times| (0..160).map(|at| kept(at as f32 * 0.5, 6.4, 64.0, [more_of(0.6, times), 0.6])).collect::<Vec<_>>();
    let (usual, more) = (shares(1.0), shares(1.7));
    assert_eq!([0.0, 1.0, 2.0].map(|amount| more_of(amount, 1.7)), [0.0, 1.0, 2.0], "whoever has all of them gets no more");
    assert!(usual[..12].iter().all(|share| (share - 0.6).abs() < 1e-6) && more[..12].iter().all(|share| (share - 1.0).abs() < 1e-6));
    assert!((26..160).all(|at| (usual[at] - more[at]).abs() < 1e-6));
    assert!(more.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6 && pair[0] - pair[1] < 0.12), "{more:?}");
}

#[test]
fn a_field_takes_as_much_room_as_it_can_fill() {
    let field = |long: u32| GrassField { origin: Vec2::splat(-5.5), size: [long; 2], blades: 400.0, ..Default::default() };
    let small = field(12);
    let rooms = small.rooms(80.0, 1.0);
    assert!(rooms.windows(2).all(|pair| pair[0] < pair[1]), "{rooms:?}");
    // 15 square metres each way, with 13 bundles each.
    assert_eq!(rooms[3] - rooms[2], 15 * 15 * 13);
    let large = field(1001).rooms(80.0, 1.0);
    assert_eq!(large[3] - large[2], ROOM);
    assert!(large[1] < ROOM / 2, "near blades stand in a few square tile_size: {large:?}");
    assert_eq!(small.squares(Vec3::ZERO, 80.0), ([-7, -7], [14, 14]));
    assert_eq!(small.squares(Vec3::new(-80.0, 0.0, 0.5), 80.0), ([-7, -7], [8, 14]));
    assert_eq!(small.squares(Vec3::new(500.0, 0.0, 0.0), 80.0).1[0], 0);
    let last = |field: &GrassField| {
        let (from, many) = field.squares(Vec3::ZERO, 80.0);
        (from[0], many[0])
    };
    assert_eq!(last(&field(1001)), (-7, 88));
}

#[test]
fn a_field_covers_the_part_of_the_picture_where_it_is() {
    let camera = looking(Vec3::new(0.0, 2.0, 20.0), Vec3::new(0.0, 0.0, 0.0));
    let at = |x: f32, z: f32| GrassField { origin: Vec2::new(x, z), size: [5; 2], ..Default::default() }.on_screen(&camera, SIZE, false);
    let [x, y, width, height] = at(-2.0, -2.0);
    assert!(x > 200 && x + width < 440 && y > 100 && y + height < 300, "{:?}", [x, y, width, height]);
    let whole = [0, 0, SIZE[0], SIZE[1]];
    assert_eq!(at(-2.0, 18.0), whole, "the camera stands in it");
    assert_eq!(at(200.0, -2.0)[2], 0, "it is beside the picture");
}

/// Neither where a field ends nor where the blades do can an edge be found.
#[test]
#[ignore = "needs a GPU"]
fn grass_goes_over_into_the_ground() {
    Rig::each(module_path!(), "grass_goes_over_into_the_ground", |rig| {
        let ground = Vec3::new(0.125, 0.159, 0.033);
        let views = [
            // The field ends to the left and to the right.
            ("its edge", Vec3::new(0.0, 40.0, 0.0), Vec3::new(0.0, 0.0, -0.1), meadow(60, Some([0.0; 2])), true),
            ("its reach", Vec3::new(0.0, 6.0, 0.0), Vec3::new(0.0, 0.0, -25.0), GrassField { reach: 60.0, ..meadow(400, Some([0.0; 2])) }, false),
        ];
        for (name, from, at, field, across) in views {
            let (mut stage, material) = plain(&rig, looking(from, at), earth(ground));
            stage.world.environment = day(40.0, 60.0);
            stage.settle(&rig);
            let bare = stage.shoot(&rig);
            stage.world.grass = vec![GrassField { earths: Arc::new([Earth { material, tint: 0, gives: gives::COLOR }]), ..field }];
            let shot = stage.shoot(&rig);
            let parts = strips(&bare.hdr, &shot.hdr, &bare.depth, 80, across);
            let step = parts.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
            println!("{}: {name}: the largest step is {step:.3}, {parts:.2?}", rig.name);
            assert!(step < 0.08, "{}: {name}", rig.name);
        }
    });
}

/// A large meadow of several fields has no gap where they meet.
#[test]
fn a_field_ends_softly_only_where_no_other_goes_on() {
    let at = |x: f32, z: f32| GrassField { origin: Vec2::new(x, z), ..meadow(41, None) };
    let [middle, right, half] = [at(0.0, 0.0), at(20.0, 0.0), at(0.0, 20.0)];
    let half = GrassField { size: [21, 41], ..half };
    let all = [&middle, &right, &half];
    assert_eq!(middle.soft(&all), [SOFT, 0.0, SOFT, SOFT], "half of the last side is open");
    assert_eq!(right.soft(&all), [0.0, SOFT, SOFT, SOFT]);
    assert_eq!(middle.soft(&[&middle]), [SOFT; 4]);
    let strip = GrassField { size: [5, 41], ..middle.clone() };
    assert!((strip.soft(&[&strip])[0] - 0.3).abs() < 1e-5, "a narrow strip keeps its middle");
}

/// A field that no blade of is in reach costs nothing.
#[test]
fn a_field_knows_how_far_away_it_is() {
    let field = GrassField { origin: Vec2::new(10.0, -5.0), size: [11, 6], spacing: 2.0, low: 3.0, range: 2.0, ..Default::default() };
    for (eye, away) in [
        ([20.0, 4.0, 0.0], 0.0),
        ([7.0, 4.0, 0.0], 3.0),
        ([7.0, 9.0, 0.0], 5.0),
        ([33.0, 0.0, 9.0], (9.0f32 + 9.0 + 16.0).sqrt()),
    ] {
        assert!((field.away(eye.into()) - away).abs() < 1.0e-5, "{eye:?}");
    }
}
