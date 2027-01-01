//! Light in rooms made of blocks, against a path tracer that knows the same blocks exactly.

use std::f32::consts::PI;
use std::mem::offset_of;

use glam::{Mat3, Quat, Vec3};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::{TriMesh, primitives};
use horizon_gpu::naga;

use super::grid::GpuVolume;
use super::work::GpuGather;
use super::*;
use crate::frame::FRAME;
use crate::light::tests::{Stage, looking, sun_from, texels};
use crate::raster::hardware::rig::{Random, Rig};
use crate::{Camera, KeptLight, LightProbeVolume, LightShares, Projection3D, Settings3D, View3D};

const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

#[test]
fn layouts_match_wgsl() {
    let check = |pass: &PassDesc, name: &str, size: usize, offsets: &[usize]| {
        let module = naga::front::wgsl::parse_str(&pass.source()).unwrap();
        let (_, ty) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap();
        let naga::TypeInner::Struct { members, span } = &ty.inner else { panic!("{name} is no struct") };
        assert_eq!(*span as usize, size, "{name}");
        let found: Vec<_> = members.iter().map(|m| m.offset as usize).collect();
        assert_eq!(found, offsets, "{name}: WGSL is on the left");
    };
    check(&PASSES[LOOKUP], "ProbeVolume", size_of::<GpuVolume>(), &[0, 48, 96, 108, 112, 124, 128, 132, 136, 140]);
    check(&PASSES[LOOKUP], "ProbeVolumes", size_of::<GpuVolumes>(), &[0, 4, 8, 12, 16, 28, 32, 36, 40, 44, 48, 2352]);
    check(&PASSES[LIGHT], "Gather", size_of::<GpuGather>(), &[0, 48, 60, 64, 76, 80, 92, 96, 100, 104, 108, 112]);
    check(&PASSES[LIGHT], "Answer", size_of::<super::work::GpuAnswer>(), &[0, 4, 8, 12, 16, 28, 32, 44, 48, 64, 160]);
    assert_eq!(offset_of!(GpuVolumes, tiles), 4);
}

#[derive(Clone, Copy)]
pub struct Block {
    center: Vec3,
    half: Vec3,
    turn: Quat,
    color: Vec3,
    glow: Vec3,
}

const WHITE: Vec3 = Vec3::splat(0.7);

pub fn block(low: Vec3, high: Vec3, color: Vec3) -> Block {
    Block { center: (low + high) * 0.5, half: (high - low) * 0.5, turn: Quat::IDENTITY, color, glow: Vec3::ZERO }
}

/// Floor, ceiling, and the walls at -x, +x, -z and +z around a room with these inner corners. They share the corners: where
/// blocks only touch, single pixels see through between them.
pub fn walls(low: Vec3, high: Vec3, thick: f32) -> Vec<Block> {
    let t = thick;
    let b = |l: [f32; 3], h: [f32; 3]| block(l.into(), h.into(), WHITE);
    let ([x, y, z], [u, v, w]) = (low.to_array(), high.to_array());
    vec![
        b([x - t, y - t, z - t], [u + t, y, w + t]),
        b([x - t, v, z - t], [u + t, v + t, w + t]),
        b([x - t, y - t, z - t], [x, v + t, w + t]),
        b([u, y - t, z - t], [u + t, v + t, w + t]),
        b([x - t, y - t, z - t], [u + t, v + t, z]),
        b([x - t, y - t, w], [u + t, v + t, w + t]),
    ]
}

/// Cuts a hole through a block along z.
fn pierced(wall: Block, [x, y]: [f32; 2], [u, v]: [f32; 2]) -> Vec<Block> {
    let (l, h) = (wall.center - wall.half, wall.center + wall.half);
    let b = |x0, y0, x1, y1| block(Vec3::new(x0, y0, l.z), Vec3::new(x1, y1, h.z), wall.color);
    let parts = [b(l.x, l.y, x, h.y), b(u, l.y, h.x, h.y), b(x, l.y, u, y), b(x, v, u, h.y)];
    parts.into_iter().filter(|part| part.half.min_element() > 1.0e-4).collect()
}

/// The scene as it is on paper.
#[derive(Default)]
pub struct Paper {
    pub blocks: Vec<Block>,
    lamps: Vec<(Vec3, Vec3)>,
    /// The way to the sun, and its lux.
    sun: Option<(Vec3, Vec3)>,
    sky: Vec3,
    pub volumes: Vec<LightProbeVolume>,
}

impl Paper {
    fn hit(&self, from: Vec3, way: Vec3) -> Option<(f32, Vec3, &Block)> {
        let mut best: Option<(f32, Vec3, &Block)> = None;
        for b in &self.blocks {
            let back = b.turn.conjugate();
            let (p, d) = (back * (from - b.center), back * way);
            let turned = d.recip();
            let (a, c) = ((-b.half - p) * turned, (b.half - p) * turned);
            let (near, far) = (a.min(c), a.max(c));
            let t = near.max_element();
            if t > 1.0e-4 && t <= far.min_element() && best.is_none_or(|(old, ..)| t < old) {
                let side = Vec3::select(near.cmpeq(Vec3::splat(t)), -d.signum(), Vec3::ZERO);
                best = Some((t, (b.turn * side).normalize(), b));
            }
        }
        best
    }
    fn direct(&self, p: Vec3, n: Vec3) -> Vec3 {
        let mut sum = Vec3::ZERO;
        if let Some((to_sun, lux)) = self.sun
            && n.dot(to_sun) > 0.0
            && self.hit(p, to_sun).is_none()
        {
            sum += lux * n.dot(to_sun);
        }
        for (place, candela) in &self.lamps {
            let way = place - p;
            let d = way.length();
            if n.dot(way) > 0.0 && self.hit(p, way / d).is_none_or(|(t, ..)| t > d) {
                sum += candela * (n.dot(way) / (d * d * d));
            }
        }
        sum
    }
    /// Lux that arrive after at least one bounce, or straight from the sky and from surfaces that glow.
    fn indirect(&self, p: Vec3, n: Vec3, paths: usize, random: &mut Random) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for _ in 0..paths {
            let (mut p, mut n, mut kept) = (p, n, Vec3::ONE);
            for _ in 0..16 {
                let (z, turn) = (random.unit() * 2.0 - 1.0, random.unit() * 2.0 * PI);
                let flat = (1.0 - z * z).max(0.0).sqrt();
                let way = (n + Vec3::new(flat * turn.cos(), flat * turn.sin(), z) * 0.9999).normalize();
                let Some((t, normal, hit)) = self.hit(p + n * 1.0e-3, way) else {
                    sum += kept * self.sky;
                    break;
                };
                p += way * t;
                n = normal;
                sum += kept * hit.glow;
                kept *= hit.color;
                sum += kept / PI * self.direct(p + n * 1.0e-3, n);
            }
        }
        sum * PI / paths as f32
    }

    pub fn stage(&self, rig: &Rig, camera: Camera) -> Stage {
        self.stage_of(rig, camera, [320, 180])
    }
    fn stage_of(&self, rig: &Rig, camera: Camera, extent: [u32; 2]) -> Stage {
        let settings = Settings3D { gi: GiMode::Probes, light_probe_faces: 384, ..Default::default() };
        let view = View3D { extent, camera, previous: camera, cut: false, settings, ..Default::default() };
        let mut stage = Stage::new(rig, view);
        let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
        for b in &self.blocks {
            stage.place(cube, b.center, b.turn, b.half, painted(b.color, b.glow));
        }
        self.light(&mut stage);
        stage.world.light_probes = self.volumes.clone();
        stage
    }
    fn light(&self, stage: &mut Stage) {
        let lamp = |(place, candela): &(Vec3, Vec3)| GpuLight {
            position: (*place).into(),
            color: (*candela).into(),
            range: 1000.0,
            kind: LIGHT_OMNI,
            source_radius: 0.02,
            shadow: LIGHT_CASTS_SHADOWS,
            ..Zeroable::zeroed()
        };
        stage.world.lights = self.lamps.iter().map(lamp).collect();
        let (to_sun, lux) = self.sun.unwrap_or((Vec3::Y, Vec3::ZERO));
        stage.world.environment = GpuEnvironment {
            sun_direction: (-to_sun).into(),
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: lux.into(),
            flags: SUN_SHADOWS | SKY_COLOR | 0xff_ffff << SKY_COLOR_SHIFT,
            sky_intensity: self.sky.x,
            gi_intensity: 1.0,
            gi_mode: GiMode::Probes as u32,
            ..Default::default()
        };
    }
    /// What each pixel sees.
    fn seen(&self, camera: &Camera, size: [u32; 2], pixel: usize) -> Option<(f32, Vec3, &Block, Vec3)> {
        let Projection3D::Perspective { fov } = camera.projection else { panic!("only perspective") };
        let (x, y) = (pixel as u32 % size[0], pixel as u32 / size[0]);
        let half = (fov.to_radians() * 0.5).tan();
        let u = ((x as f32 + 0.5) / size[0] as f32 * 2.0 - 1.0) * half * size[0] as f32 / size[1] as f32;
        let v = (1.0 - (y as f32 + 0.5) / size[1] as f32 * 2.0) * half;
        let way = (camera.rotation * Vec3::new(u, v, -1.0)).normalize();
        self.hit(camera.position, way).map(|(t, n, b)| (t, n, b, camera.position + way * t))
    }
}

/// Probes in a box, a metre apart.
pub fn volume(low: Vec3, high: Vec3) -> LightProbeVolume {
    LightProbeVolume {
        entity: 1,
        position: (low + high) * 0.5,
        rotation: Quat::IDENTITY,
        half_extent: (high - low) * 0.5,
        spacing: 1.0,
        blend: 0.25,
        priority: 0,
    }
}

fn painted(color: Vec3, glow: Vec3) -> GpuMaterial {
    GpuMaterial { base_color: color.extend(1.0).into(), emissive: glow.into(), metallic: 0.0, roughness: 1.0, ..Default::default() }
}

pub fn run(rig: &Rig, stage: &mut Stage, frames: usize) {
    for _ in 0..frames {
        let encoder = stage.record(rig, FRAME, |_, _| ());
        rig.device.submit(encoder);
        rig.gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
    }
}

/// Draws frames until no probe has anything left to do and the volume is there.
pub fn bake(rig: &Rig, stage: &mut Stage) {
    let start = std::time::Instant::now();
    let before = stage.frame;
    let mut fewest = (u32::MAX, before);
    for _ in 0..5_000 {
        run(rig, stage, 1);
        let [_, left, _, steps] = stage.passes.gi.counts();
        if steps < fewest.0 || left == 0 {
            fewest = (steps, stage.frame);
        }
        assert!(stage.frame - fewest.1 < 200, "{left} probes begin again and again, {steps} steps are left");
        if stage.passes.gi.probes_left() == 0 {
            run(rig, stage, 40);
            let probes = stage.passes.gi.field.as_ref().unwrap().light.texture.height() / TILE * COLUMNS;
            println!("{:6} up to {probes} probes in {} frames and {:.1} s", rig.name, stage.frame - before, start.elapsed().as_secs_f32());
            return;
        }
    }
    panic!("{} probes are left", stage.passes.gi.probes_left());
}

/// The lux of every pixel. With `HORIZON_PICTURES` set to a folder, a picture goes there.
fn lux(rig: &Rig, stage: &Stage, name: &str) -> Vec<Vec3> {
    let found = texels(rig, &stage.targets.indirect[stage.targets.indirect_now]);
    let [width, height] = stage.targets.size;
    assert_eq!(found.len(), (width * height) as usize);
    picture(&format!("{name}_{}", rig.name), stage.targets.size, &found);
    found
}
fn picture(name: &str, [width, height]: [u32; 2], lux: &[Vec3]) {
    let Ok(folder) = std::env::var("HORIZON_PICTURES") else { return };
    let mut sorted: Vec<_> = lux.iter().map(|l| l.dot(LUMA)).collect();
    sorted.sort_by(f32::total_cmp);
    let white = sorted[sorted.len() * 98 / 100].max(1.0e-6) * 1.1;
    let mut bytes = format!("P6 {width} {height} 255\n").into_bytes();
    bytes.extend(lux.iter().flat_map(|l| (*l / white).to_array().map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8)));
    std::fs::write(format!("{folder}/{name}.ppm"), bytes).unwrap();
}

/// What arrives at each of these places, worked out by a few threads. Each place has random numbers of its own, so it doesn't matter
/// which of the threads takes it.
fn on_paper(paper: &Paper, places: &[(usize, Vec3, Vec3)], paths: usize) -> Vec<Vec3> {
    let light = |(pixel, p, n): &(usize, Vec3, Vec3)| {
        let mut random = Random((*pixel as u64 + 77).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        paper.indirect(*p, *n, paths, &mut random)
    };
    std::thread::scope(|scope| {
        let parts = places.chunks(places.len().div_ceil(4).max(1));
        let threads: Vec<_> = parts.map(|part| scope.spawn(move || part.iter().map(light).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    })
}

/// Compares some of the pixels with the paper. Gives the mean error as a part of the mean light.
fn compare(paper: &Paper, rig: &Rig, stage: &Stage, name: &str, paths: usize) -> f32 {
    let found = lux(rig, stage, name);
    let (size, camera) = (stage.targets.size, stage.world.views[0].camera);
    let (mut off, mut total, mut bias) = (0.0, Vec3::ZERO, Vec3::ZERO);
    let mut each = vec![];
    let mut image = vec![Vec3::ZERO; found.len()];
    let pixels = (2..size[1]).step_by(9).flat_map(|y| (2..size[0]).step_by(9).map(move |x| (y * size[0] + x) as usize));
    let places: Vec<_> = pixels.filter_map(|pixel| paper.seen(&camera, size, pixel).map(|(_, n, _, p)| (pixel, p, n))).collect();
    for ((pixel, ..), expected) in places.iter().zip(on_paper(paper, &places, paths)) {
        let pixel = *pixel;
        for (dy, dx) in (0..81).map(|i| (i / 9, i % 9)) {
            if let Some(texel) = image.get_mut(pixel + (dy * size[0] + dx) as usize) {
                *texel = expected;
            }
        }
        let difference = (found[pixel] - expected).abs().dot(LUMA);
        off += difference;
        total += expected;
        bias += found[pixel] - expected;
        each.push(difference / expected.dot(LUMA).max(1.0e-6));
    }
    picture(&format!("{name}_paper"), size, &image);
    each.sort_by(f32::total_cmp);
    let all = total.dot(LUMA);
    let colors = bias / total * 100.0;
    println!(
        "{:6} {name}: mean error {:.1} % of the mean light of {:.1} lux; of a pixel's own light {:.1} % in the mean, {:.1} % for the middle one, {:.1} % for the 95th of 100; the sum is {:+.1} % off, red, green and blue {:+.1}, {:+.1} and {:+.1} %",
        rig.name,
        off / all * 100.0,
        all / each.len() as f32,
        each.iter().sum::<f32>() / each.len() as f32 * 100.0,
        each[each.len() / 2] * 100.0,
        each[each.len() * 95 / 100] * 100.0,
        bias.dot(LUMA) / all * 100.0,
        colors.x,
        colors.y,
        colors.z
    );
    off / all
}

const NOON: f32 = 90_000.0;
pub fn noon() -> Paper {
    let to_sun = -Vec3::from(sun_from(50.0, 30.0));
    Paper { sun: Some((to_sun, Vec3::splat(NOON))), sky: Vec3::splat(5_000.0), ..Default::default() }
}

/// The most and the mean of what arrives, as a part of what arrives outside.
fn share_of_outside(paper: &Paper, lux: &[Vec3]) -> (f32, f32) {
    let outside = NOON * paper.sun.unwrap().0.y + 5_000.0 * PI;
    let most = lux.iter().map(|l| l.max_element()).fold(0.0, f32::max);
    (most / outside, lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32 / outside)
}

/// Noon outside, and nothing gets in: rooms of blocks with walls of 25, 20 and 10 cm, at round places and at odd ones.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn closed_room_stays_dark() {
    Rig::each(module_path!(), "closed_room_stays_dark", |rig| {
        let mut worst: f32 = 0.0;
        for (thick, shift) in [(0.25, 0.0), (0.2, 0.031), (0.1, 0.0), (0.1, 0.047), (0.1, 0.093)] {
            let shift = Vec3::splat(shift);
            let mut paper = noon();
            paper.blocks = walls(Vec3::new(-3.0, 0.0, -2.5) + shift, Vec3::new(3.0, 2.8, 2.5) + shift, thick);
            paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), WHITE));
            paper.volumes = vec![volume(Vec3::new(-3.5, -0.5, -3.0), Vec3::new(3.5, 3.5, 3.0))];
            let camera = looking(Vec3::new(2.4, 1.7, 2.0), Vec3::new(-2.0, 0.6, -2.0));
            let mut stage = paper.stage(&rig, camera);
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let (most, mean) = share_of_outside(&paper, &lux(&rig, &stage, &format!("closed_{:.0}", thick * 100.0)));
            println!("{:6} walls of {:.0} cm: {:.5} % of the light outside at most, {:.5} % in the mean", rig.name, thick * 100.0, most * 100.0, mean * 100.0);
            worst = worst.max(most);
        }
        assert!(worst < 0.005, "{worst}");
    });
}

/// The faces of the probes come behind the views of the players and need shadows of the sun as well.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn four_players_have_light_probes() {
    Rig::each(module_path!(), "four_players_have_light_probes", |rig| {
        let (paper, camera) = window_room();
        let [one, four] = [1, 4].map(|players| {
            let mut stage = paper.stage(&rig, camera);
            stage.world.views = vec![stage.world.views[0].clone(); players];
            stage.settle(&rig);
            bake(&rig, &mut stage);
            lux(&rig, &stage, &format!("players_{players}"))
        });
        let sum = |lux: &[Vec3]| lux.iter().map(|lux| f64::from(lux.element_sum())).sum::<f64>();
        let apart: f64 = one.iter().zip(&four).map(|(one, four)| f64::from((one - four).abs().element_sum())).sum();
        println!("{} apart {:.5} of the light", rig.name, apart / sum(&one));
        assert!(sum(&one) > 0.0 && apart < 0.02 * sum(&one), "{apart} of {}", sum(&one));
    });
}

fn add(to: &mut TriMesh, b: &Block) {
    let mesh = primitives::cuboid(b.half * 2.0);
    let first = to.positions.len() as u32;
    to.positions.extend(mesh.positions.iter().map(|p| *p + b.center));
    to.normals.extend(&mesh.normals);
    to.uvs.extend(&mesh.uvs);
    to.indices.extend(mesh.indices.iter().map(|t| t.map(|v| v + first)));
    to.triangle_slots.extend(&mesh.triangle_slots);
    if to.slots.is_empty() {
        to.slots = mesh.slots;
    }
}

/// Rooms with walls of 2 cm, and probes that stand close behind them in the light of noon. In a corner the place next to a surface may be
/// one that nobody but those probes sees, and then a bright line runs along the edge. With `probe_open` that place is looked for away from
/// both walls. It is off, because it leaves single bright pixels on the edges of a closed hall and takes a third of the light from a shelf
/// below a small window. The volume reaches so far past the walls that it doesn't fade within the room, as there the light outside would come in.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_corner_takes_no_light_from_behind_its_walls() {
    Rig::each(module_path!(), "a_corner_takes_no_light_from_behind_its_walls", |rig| {
        let ways = ["", "probe_front=1", "probe_open=1", "probe_front=1,probe_open=1", "probe_open=2"];
        let mut worst = [0.0f32; 5];
        for shift in [0.0, 0.1, 0.2] {
            let mut paper = noon();
            paper.blocks = walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.02);
            paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), WHITE));
            let low = Vec3::new(-3.45 - shift, -0.5, -2.95 - shift);
            // Turned a little against the walls, as in rooms that nobody built along the axes.
            let around = volume(low, low + Vec3::new(6.9 + 2.0 * shift, 4.0, 5.9 + 2.0 * shift));
            paper.volumes = vec![LightProbeVolume { rotation: Quat::from_rotation_y(0.05), spacing: 1.8, ..around }];
            for (number, way) in ways.into_iter().enumerate() {
                crate::trial::set(way).unwrap();
                // The shaders get their switches when the passes are made, so each way has a stage of its own.
                let mut stage = paper.stage(&rig, looking(Vec3::new(1.4, 1.6, 1.0), Vec3::new(-3.0, 1.2, -2.5)));
                stage.settle(&rig);
                bake(&rig, &mut stage);
                let (most, mean) = share_of_outside(&paper, &lux(&rig, &stage, &format!("corner_{:.0}_{number}", shift * 100.0)));
                println!("{:6} {shift:.2} m off {way:28} {:.5} % of the light outside at most, {:.5} % in the mean", rig.name, most * 100.0, mean * 100.0);
                worst[number] = worst[number].max(mean);
            }
            crate::trial::set("").unwrap();
        }
        println!("{:6} in the mean {worst:?}", rig.name);
        // Single pixels right at the edge, whose most open way is still the normal, may be left.
        assert!(worst[2..].iter().all(|worst| *worst < 0.0003) && worst[2] < worst[0] * 0.1, "{worst:?}");
    });
}

/// A house of 30 m in one mesh, whose field has voxels wider than its walls of 10 cm.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn thin_walls_of_a_large_mesh_stop_light() {
    Rig::each(module_path!(), "thin_walls_of_a_large_mesh_stop_light", |rig| {
        let mut paper = noon();
        let mut house = TriMesh::default();
        // A row of rooms, each next one a little further off the grid of voxels.
        let rooms: Vec<_> = (0..5).map(|i| Vec3::new(i as f32 * 5.37 - 13.0, 0.013 * i as f32, 0.0)).collect();
        for at in &rooms {
            let blocks = walls(*at + Vec3::new(-2.0, 0.0, -2.2), *at + Vec3::new(2.0, 2.6, 2.2), 0.1);
            blocks.iter().for_each(|b| add(&mut house, b));
            paper.blocks.extend(blocks);
        }
        add(&mut house, &block(Vec3::new(-15.0, -0.6, -15.0), Vec3::new(15.0, -0.2, 15.0), WHITE));
        let mut worst: f32 = 0.0;
        for (i, at) in rooms.iter().enumerate() {
            let camera = looking(*at + Vec3::new(1.6, 1.6, 1.8), *at + Vec3::new(-1.5, 0.6, -1.7));
            let around = volume(*at + Vec3::new(-2.6, -0.5, -2.6), *at + Vec3::new(2.6, 3.0, 2.6));
            let empty = Paper { volumes: vec![around], ..noon() };
            let mut stage = empty.stage(&rig, camera);
            let mesh = stage.cook(&house);
            stage.place(mesh, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, painted(WHITE, Vec3::ZERO));
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let (most, mean) = share_of_outside(&paper, &lux(&rig, &stage, &format!("house_{i}")));
            println!("{:6} room {i}: {:.5} % of the light outside at most, {:.5} % in the mean", rig.name, most * 100.0, mean * 100.0);
            worst = worst.max(most);
        }
        assert!(worst < 0.005, "{worst}");
    });
}

/// A door is a block that moves away.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn opened_door_lights_the_room() {
    Rig::each(module_path!(), "opened_door_lights_the_room", |rig| {
        let mut paper = noon();
        let (low, high) = (Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5));
        let mut blocks = walls(low, high, 0.25);
        let front = blocks.pop().unwrap();
        blocks.extend(pierced(front, [-0.5, 0.0], [0.5, 2.1]));
        blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.25, 60.0), WHITE));
        blocks.push(block(Vec3::new(-0.5, 0.0, 2.6), Vec3::new(0.5, 2.1, 2.7), WHITE));
        paper.blocks = blocks;
        paper.volumes = vec![volume(Vec3::new(-3.5, -0.5, -3.0), Vec3::new(3.5, 3.5, 3.0))];
        let camera = looking(Vec3::new(2.4, 1.7, 2.0), Vec3::new(-2.0, 0.6, -2.0));
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let mean = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32;
        let closed = mean(&lux(&rig, &stage, "door_closed"));
        let door = stage.world.instances.len() - 1;
        let moved = door as u32..door as u32 + 1;
        stage.world.instances[door].world[0][3] += 3.0;
        paper.blocks[door].center.x += 3.0;
        stage.world.moved = vec![moved.clone()];
        run(&rig, &mut stage, 1);
        stage.world.moved.clear();
        let mut after = vec![];
        for frames in [9, 10, 10, 30] {
            run(&rig, &mut stage, frames);
            after.push(mean(&lux(&rig, &stage, "door_open")));
        }
        run(&rig, &mut stage, 300);
        let last = mean(&lux(&rig, &stage, "door_later"));
        println!("{:6} closed {closed:.2} lux; after 10, 20, 30 and 60 frames {after:.0?}; in the end {last:.0}", rig.name);
        let error = compare(&paper, &rig, &stage, "door", 512);
        assert!(closed < last * 0.01, "{closed} of {last}");
        assert!((after[3] / last - 1.0).abs() < 0.1, "{after:?} of {last}");
        // And closed again it is dark again.
        stage.world.instances[door].world[0][3] -= 3.0;
        stage.world.moved = vec![moved];
        run(&rig, &mut stage, 1);
        stage.world.moved.clear();
        run(&rig, &mut stage, 59);
        let dark = mean(&lux(&rig, &stage, "door_shut"));
        println!("{:6} 60 frames after it shut: {dark:.2} lux", rig.name);
        assert!(dark < last * 0.05, "{dark} of {last}");
        assert!(error < 0.25, "{error}");
    });
}

/// In Hex a click marks things. That is a change of the instances, but none of the light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_mark_starts_no_probe_again() {
    Rig::each(module_path!(), "a_mark_starts_no_probe_again", |rig| {
        let (paper, camera) = window_room();
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        // The world says that something moved, but it is the same thing at the same place.
        stage.world.moved = vec![0..1];
        for only_marks in [true, false] {
            stage.world.only_marks = only_marks;
            run(&rig, &mut stage, 1);
            assert_eq!(stage.passes.gi.probes_left(), 0);
        }
        stage.world.instances[0].world[0][3] += 0.05;
        run(&rig, &mut stage, 1);
        assert!(stage.passes.gi.probes_left() > 0);
    });
}

/// Two closed rooms with a wall between them. A box moves in one, and nobody in the other can see it. Afterwards the light is
/// the one that a start with the box at its new place finds.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_moves_is_drawn_again_by_those_who_see_it() {
    Rig::each(module_path!(), "what_moves_is_drawn_again_by_those_who_see_it", |rig| {
        let mut paper = Paper::default();
        for side in [-1.0, 1.0] {
            let middle = Vec3::new(side * 3.2, 0.0, 0.0);
            paper.blocks.extend(walls(middle + Vec3::new(-3.0, 0.0, -2.5), middle + Vec3::new(3.0, 2.8, 2.5), 0.2));
            paper.lamps.push((middle + Vec3::new(0.5, 2.3, 0.5), Vec3::new(900.0, 700.0, 400.0)));
        }
        paper.blocks.push(block(Vec3::new(-5.5, 0.0, -1.5), Vec3::new(-4.3, 1.4, -0.7), Vec3::new(0.7, 0.1, 0.1)));
        paper.volumes = vec![volume(Vec3::new(-6.4, 0.0, -2.6), Vec3::new(6.4, 2.8, 2.6))];
        let camera = looking(Vec3::new(-0.8, 1.7, 2.0), Vec3::new(-5.0, 0.6, -2.0));
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let all = stage.passes.gi.counts()[0];

        let thing = stage.world.instances.len() - 1;
        let way = Vec3::new(1.5, 0.0, 1.8);
        stage.world.instances[thing].world[0][3] += way.x;
        stage.world.instances[thing].world[2][3] += way.z;
        stage.world.moved = vec![thing as u32..thing as u32 + 1];
        run(&rig, &mut stage, 1);
        stage.world.moved.clear();
        let marked = stage.passes.gi.probes_left() as u32;
        bake(&rig, &mut stage);
        let after = lux(&rig, &stage, "moved");

        paper.blocks.last_mut().unwrap().center += way;
        let mut fresh = paper.stage(&rig, camera);
        fresh.settle(&rig);
        bake(&rig, &mut fresh);
        let wanted = lux(&rig, &fresh, "moved_fresh");
        let sum = |lux: &mut dyn Iterator<Item = f32>| lux.sum::<f32>() / wanted.len() as f32;
        let mean = sum(&mut wanted.iter().map(|l| l.dot(LUMA)));
        let error = sum(&mut after.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA))) / mean;
        println!("{:6} {marked} of {all} probes marked, the light is {:.2} % off in the mean", rig.name, error * 100.0);
        // Half of them are in the other room. Of those the ones right behind the wall between the rooms are drawn as well: a piece
        // of what a probe sees is 22 degrees wide, and beside the wall it holds more than the wall.
        assert!(marked > all / 10 && marked <= all * 7 / 10, "{marked} of {all}");
        assert!(error < 0.02, "{error}");
    });
}

/// A closed box stands in a lit room for a while and is taken away again, as a block in Hex that somebody deletes. The room has
/// the light of before again, however little time the probes had for the box, and also if the world without it is the first one
/// that is drawn after another that said that it goes. A window behind others drops such a world.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_was_taken_away_leaves_no_shadow() {
    Rig::each(module_path!(), "what_was_taken_away_leaves_no_shadow", |rig| {
        let mut paper = Paper { blocks: walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.2), ..Default::default() };
        let room = paper.blocks.len();
        paper.lamps.push((Vec3::new(-1.8, 2.3, 0.0), Vec3::new(900.0, 700.0, 400.0)));
        paper.blocks.extend(walls(Vec3::new(0.7, 0.2, -1.8), Vec3::new(2.6, 1.8, 0.6), 0.2));
        paper.volumes = vec![volume(Vec3::new(-3.1, 0.0, -2.6), Vec3::new(3.1, 2.8, 2.6))];
        let camera = looking(Vec3::new(-2.6, 1.9, 2.1), Vec3::new(1.8, 0.2, -1.0));
        let mut stage = paper.stage(&rig, camera);
        let boxed = stage.world.instances[room..].to_vec();
        let moved = room as u32..stage.world.instances.len() as u32;
        // `tells` is false for one that comes after another that was never drawn.
        let next = |stage: &mut Stage, there: bool, tells: bool| {
            let show = |thing: &GpuInstance| if there { *thing } else { Zeroable::zeroed() };
            stage.world.instances.splice(room.., boxed.iter().map(show)).for_each(drop);
            stage.world.moved = if tells { vec![moved.clone()] } else { vec![] };
            stage.world.epoch += if tells { 1 } else { 2 };
            run(&rig, stage, 1);
            stage.world.epoch += 1;
            stage.world.moved.clear();
        };
        next(&mut stage, false, true);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let wanted = lux(&rig, &stage, "never_boxed");
        let mean = wanted.iter().map(|l| l.dot(LUMA)).sum::<f32>() / wanted.len() as f32;
        // `None` stands for all the time that the probes need.
        for (frames, tells) in [(None, true), (None, false), (Some(1), true), (Some(2), true), (Some(3), true), (Some(5), false)] {
            next(&mut stage, true, true);
            match frames {
                Some(frames) => run(&rig, &mut stage, frames),
                None => bake(&rig, &mut stage),
            }
            next(&mut stage, false, tells);
            bake(&rig, &mut stage);
            let after = lux(&rig, &stage, "no_longer_boxed");
            let off = after.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA)).sum::<f32>() / wanted.len() as f32;
            println!("{:6} box for {frames:?} frames, told {tells}: {:.2} % off in the mean", rig.name, off / mean * 100.0);
            assert!(off / mean < 0.02, "{}", off / mean);
        }
    });
}

/// A thick slab stands right before a wall. No probe sees the places in it, and until they are asked again they don't know
/// that it went away. The wall behind it has some light all the same, in the first frame and also behind a slab that never
/// rests, which the probes leave alone after a while.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_stood_behind_a_thing_is_never_black() {
    use crate::trial::SHARE;
    Rig::each(module_path!(), "what_stood_behind_a_thing_is_never_black", |rig| {
        // A pixel that waits for its turn still has the light from before for some frames, and one beside it that had its turn has not.
        SHARE.set(0.0);
        let mut paper = Paper { blocks: walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.2), ..Default::default() };
        paper.lamps.push((Vec3::new(-1.8, 2.3, 0.0), Vec3::new(900.0, 700.0, 400.0)));
        paper.blocks.push(block(Vec3::new(0.2, 0.0, -2.49), Vec3::new(1.8, 1.7, -1.6), WHITE));
        paper.volumes = vec![volume(Vec3::new(-3.1, 0.0, -2.6), Vec3::new(3.1, 2.8, 2.6))];
        let camera = looking(Vec3::new(-0.6, 1.5, 2.0), Vec3::new(1.0, 0.8, -2.5));
        let mut stage = paper.stage(&rig, camera);
        let slab = stage.world.instances.len() - 1;
        let height = stage.world.instances[slab].world[1][3];
        let lift = |stage: &mut Stage, by: f32| {
            stage.world.instances[slab].world[1][3] = height + by;
            stage.world.moved = vec![slab as u32..slab as u32 + 1];
            stage.world.epoch += 1;
            run(&rig, stage, 1);
            stage.world.moved.clear();
        };
        // Pixels with less than a twentieth of the mean light.
        let black = |stage: &Stage, name: &str| {
            let lux: Vec<f32> = lux(&rig, stage, name).iter().map(|l| l.dot(LUMA)).collect();
            let mean = lux.iter().sum::<f32>() / lux.len() as f32;
            lux.iter().filter(|l| **l < mean * 0.05).count()
        };
        // Pixels with less than half or more than twice the light of the one to the right.
        let hard = |stage: &Stage| {
            let lux: Vec<f32> = lux(&rig, stage, "hard").iter().map(|l| l.dot(LUMA)).collect();
            lux.windows(2).filter(|pair| pair[0].min(pair[1]) < 0.5 * pair[0].max(pair[1])).count()
        };
        stage.settle(&rig);
        // Far away for a start, so that it is known how many pixels are dark without it.
        lift(&mut stage, 40.0);
        bake(&rig, &mut stage);
        let (before, hard_before) = (black(&stage, "never_hidden"), hard(&stage));
        lift(&mut stage, 0.0);
        bake(&rig, &mut stage);
        lift(&mut stage, 40.0);
        let (first, hard_first) = (black(&stage, "just_gone"), hard(&stage));
        bake(&rig, &mut stage);
        run(&rig, &mut stage, 60);
        let later = black(&stage, "long_gone");
        // Once more as games run, where the pixels take turns. Dots may be there until each had its turn, and black ones never.
        SHARE.set(SHARE.usual);
        lift(&mut stage, 0.0);
        bake(&rig, &mut stage);
        lift(&mut stage, 40.0);
        let (dotted, dots) = (black(&stage, "just_gone_by_turns"), hard(&stage));
        run(&rig, &mut stage, 9);
        let (turned, dots_left) = (black(&stage, "gone_by_turns"), hard(&stage));
        // Up and down for longer than the probes follow it.
        let mut most = 0;
        for frame in 0..320u32 {
            lift(&mut stage, (1.0 - (frame as f32 * 0.08).cos()) * 1.2);
            if frame > 150 && frame % 10 == 0 {
                most = most.max(black(&stage, "always_on_the_way"));
            }
        }
        println!("{:6} {before} black pixels, {first} behind what went, {later} later, {most} behind what never rests", rig.name);
        println!("{:6} {hard_before} hard steps from pixel to pixel, {hard_first} behind what went", rig.name);
        println!("{:6} by turns {dots} hard steps in the first frame and {dots_left} nine later, {dotted} and {turned} black pixels", rig.name);
        assert!(hard_first <= hard_before + 40 && dots_left <= hard_before + 40, "{hard_before}, {hard_first}, {dots_left}");
        assert!(dotted <= before + 5 && turned <= before + 5, "{before}, {dotted}, {turned}");
        assert!(first <= before + 5 && later <= before + 5 && most <= before + 40, "{before}, {first}, {later}, {most}");
    });
}

/// A room with a lamp and a slab right before its far wall, and the number of the slab.
fn room_with_a_slab(rig: &Rig, extent: [u32; 2]) -> (Paper, Stage, usize) {
    let mut paper = Paper { blocks: walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.2), ..Default::default() };
    paper.lamps.push((Vec3::new(-1.8, 2.3, 0.0), Vec3::new(900.0, 700.0, 400.0)));
    paper.blocks.push(block(Vec3::new(0.2, 0.0, -2.49), Vec3::new(1.8, 1.7, -1.6), WHITE));
    paper.volumes = vec![volume(Vec3::new(-3.1, 0.0, -2.6), Vec3::new(3.1, 2.8, 2.6))];
    let stage = paper.stage_of(rig, looking(Vec3::new(-0.6, 1.5, 2.0), Vec3::new(1.0, 0.8, -2.5)), extent);
    let slab = stage.world.instances.len() - 1;
    (paper, stage, slab)
}

/// Moves one thing to this height and draws a frame.
fn lift(rig: &Rig, stage: &mut Stage, thing: usize, height: f32) {
    stage.world.instances[thing].world[1][3] = height;
    stage.world.moved = vec![thing as u32..thing as u32 + 1];
    stage.world.epoch += 1;
    run(rig, stage, 1);
    stage.world.moved.clear();
}

/// What stood behind a thing gets light in the frame in which it goes. The pixels that take turns there may not wait for theirs
/// with the darkness from before, or they stand beside the others as a pattern for some frames. Nor may there be one later, when
/// the probes are drawn again and know what they see.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_that_jumps_waits_for_no_turn() {
    use crate::trial::SHARE;
    Rig::each(module_path!(), "light_that_jumps_waits_for_no_turn", |rig| {
        let [without, with] = [0.0, 1.0].map(|share| {
            SHARE.set(share);
            let (_, mut stage, slab) = room_with_a_slab(&rig, [320, 180]);
            let height = stage.world.instances[slab].world[1][3];
            stage.settle(&rig);
            bake(&rig, &mut stage);
            // Pixels with less than half or more than twice the light of the one to the right.
            let hard = |stage: &Stage, frame: usize| {
                let lux: Vec<f32> = lux(&rig, stage, &format!("jumps_{share}_{frame}")).iter().map(|l| l.dot(LUMA)).collect();
                lux.windows(2).filter(|pair| pair[0].min(pair[1]) < 0.5 * pair[0].max(pair[1])).count()
            };
            lift(&rig, &mut stage, slab, height + 40.0);
            let mut each = vec![];
            while each.len() < 10 || each.len() < 600 && stage.passes.gi.probes_left() > 0 {
                each.push(hard(&stage, stage.frame as usize));
                run(&rig, &mut stage, 1);
            }
            each
        });
        SHARE.set(SHARE.usual);
        println!("{:6} hard steps in each frame after it went, {without:?} without turns and {with:?} with them", rig.name);
        assert!(with.iter().zip(&without).take(10).all(|(with, without)| *with <= without + 40), "{without:?}, {with:?}");
        // The answers of the card need not come in the same frame both times.
        let most = |each: &[usize]| each.iter().skip(10).max().copied().unwrap_or(0);
        assert!(most(&with) <= most(&without) + 40, "{} and {} later on", most(&without), most(&with));
    });
}

/// The same for a thing that goes while the probes around it are still being drawn after it came. They were in doubt already then and
/// say nothing new, but the way that is open to the pixels beside the thing is another one.
///
/// How long it stood decides what there is to see, so the test looks at three times. After 12 frames the way that opens beside the thing
/// makes thousands of dots when the boxes are left out, and the test has to find them itself. After 30 there are only a few hundred.
/// After 180 the probes beside the thing are done and know that it hides them, and their light comes back when it goes.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_beside_a_thing_that_jumps_again_waits_for_no_turn() {
    use std::sync::atomic::Ordering::Relaxed;

    use super::work::NO_BOX_BESIDE;
    use crate::trial::SHARE;
    // Pixels that are more than a twentieth brighter than both of their neighbours, or darker than both. Edges hardly make any. Where
    // there is hardly any light a twentieth of it is nothing that anybody sees, and rounding alone made 1,500 of them.
    let dots = |rig: &Rig, stage: &Stage, name: &str| {
        let lux: Vec<f32> = lux(rig, stage, name).iter().map(|l| l.dot(LUMA)).collect();
        let least = 0.05 * lux.iter().sum::<f32>() / lux.len() as f32;
        let is_dot = |row: &&[f32]| {
            let most = row[0].max(row[2]);
            most.max(row[1]) > least && (row[1] < 0.95 * row[0].min(row[2]) || row[1] * 0.95 > most)
        };
        lux.chunks(stage.targets.size[0] as usize).flat_map(|line| line.windows(3)).filter(is_dot).count()
    };
    Rig::each(module_path!(), "light_beside_a_thing_that_jumps_again_waits_for_no_turn", |rig| {
        // The most dots in one of the first frames after it went, for each time that it stood there.
        let after = |share: f32, boxes: bool| {
            SHARE.set(share);
            NO_BOX_BESIDE.store(!boxes, Relaxed);
            let (_, mut stage, slab) = room_with_a_slab(&rig, [1280, 720]);
            let height = stage.world.instances[slab].world[1][3];
            stage.settle(&rig);
            let most = [12, 30, 180].map(|stood| {
                lift(&rig, &mut stage, slab, height + 40.0);
                stage.world.views[0].settings.light_probe_faces = 384;
                bake(&rig, &mut stage);
                // As many as in a game, or the probes would be done after a few frames.
                stage.world.views[0].settings.light_probe_faces = Settings3D::default().light_probe_faces;
                lift(&rig, &mut stage, slab, height);
                run(&rig, &mut stage, stood);
                let left = stage.passes.gi.probes_left();
                assert!(stood > 30 || left > 0, "the probes are done after {stood} frames, so none of them is in doubt");
                lift(&rig, &mut stage, slab, height + 40.0);
                let each = [0, 1, 2, 3].map(|frame| {
                    let count = dots(&rig, &stage, &format!("stood_{stood}_{share}_{boxes}_{frame}"));
                    run(&rig, &mut stage, 1);
                    count
                });
                println!("{:6} with a share of {share}, boxes {boxes}, stood {stood}: {each:?} dots in the first frames", rig.name);
                each.into_iter().max().unwrap()
            });
            NO_BOX_BESIDE.store(false, Relaxed);
            SHARE.set(SHARE.usual);
            most
        };
        let (all_ask, bare, with) = (after(0.0, true), after(1.0, false), after(1.0, true));
        println!("{:6} dots after it stood 12, 30 and 180 frames: {all_ask:?} without turns, {bare:?} without boxes, {with:?}", rig.name);
        assert!(bare[0] > all_ask[0] + 1000, "without the boxes there is nothing to see, so the test looks at the wrong place");
        assert!(with.iter().zip(&all_ask).all(|(with, all_ask)| *with <= all_ask + 200), "{all_ask:?}, {with:?}");
    });
}

/// A room with a doorway in the sun and a board of 1.4 x 2.4 m close to the wall beside it, as `Leave` of the test projects has it, and the
/// number of the board.
fn room_with_a_board(rig: &Rig) -> (Paper, Stage, usize) {
    let grey = Vec3::splat(0.5);
    let mut paper = Paper { sun: Some((-Vec3::from(sun_from(48.0, 38.0)), Vec3::splat(NOON))), ..noon() };
    paper.blocks = vec![
        block(Vec3::new(-15.0, -0.4, -15.0), Vec3::new(15.0, 0.0, 15.0), grey),
        block(Vec3::new(-4.5, 3.0, -4.5), Vec3::new(4.5, 3.4, 4.5), grey),
        block(Vec3::new(-4.5, 0.0, -4.5), Vec3::new(-3.9, 3.0, 4.5), grey),
        block(Vec3::new(3.9, 0.0, -4.5), Vec3::new(4.5, 3.0, 4.5), grey),
        block(Vec3::new(-4.5, 0.0, 3.9), Vec3::new(4.5, 3.0, 4.5), grey),
        block(Vec3::new(0.6, 0.0, -1.4), Vec3::new(1.8, 0.8, -0.6), grey),
    ];
    paper.blocks.extend(pierced(block(Vec3::new(-4.5, 0.0, -4.5), Vec3::new(4.5, 3.0, -3.9), grey), [-1.0, 0.0], [1.0, 2.4]));
    paper.blocks.push(block(Vec3::new(-3.3, 0.0, -3.65), Vec3::new(-1.9, 2.4, -3.35), grey));
    paper.volumes = vec![volume(Vec3::new(-6.0, -1.0, -6.0), Vec3::new(6.0, 4.0, 6.0))];
    let stage = paper.stage(rig, looking(Vec3::new(0.0, 1.6, 3.4), Vec3::new(0.0, 1.6, -3.9)));
    let board = stage.world.instances.len() - 1;
    (paper, stage, board)
}

/// Where a board stood at a wall the light is right half a second after it went, with as many faces a frame as a game draws, and in the
/// frames before that no place there is black or shines, but for the very first. The same when a board comes. The probes come to an end
/// after it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_stood_at_a_wall_leaves_no_patch() {
    use crate::trial::PROBE_FIRST;
    const FRAMES: [usize; 10] = [1, 2, 3, 5, 10, 20, 30, 60, 120, 300];
    Rig::each(module_path!(), "what_stood_at_a_wall_leaves_no_patch", |rig| {
        let few = Settings3D::default().light_probe_faces;
        // Pixels of the wall and the floor behind the board that have more than so many times the light they should have, or less than that
        // part of it, in a hundred of all of them. `wanted` is there once the probes rest without it.
        let far_off = |stage: &Stage, places: &[usize], wanted: &[f32], times: f32, name: &str| {
            let now = lux(&rig, stage, name);
            let is_off = |at: &&usize| {
                let (is, wanted) = (now[**at].dot(LUMA).max(1.0e-3), wanted[**at].max(1.0e-3));
                is > wanted * times || is * times < wanted
            };
            places.iter().filter(is_off).count() as f32 * 100.0 / places.len() as f32
        };
        let (mut paper, mut stage, board) = room_with_a_board(&rig);
        let height = stage.world.instances[board].world[1][3];
        stage.settle(&rig);
        lift(&rig, &mut stage, board, height + 40.0);
        bake(&rig, &mut stage);
        let wanted: Vec<f32> = lux(&rig, &stage, "patch_wanted").iter().map(|lux| lux.dot(LUMA)).collect();
        // The room as it is without the board, and the places in it that lie behind that.
        paper.blocks.pop();
        let camera = stage.world.views[0].camera;
        let is_behind = |at: &usize| {
            let place = paper.seen(&camera, stage.targets.size, *at).map_or(Vec3::ZERO, |(.., place)| place);
            place.cmpgt(Vec3::new(-3.3, -0.1, -4.0)).all() && place.cmplt(Vec3::new(-1.9, 2.4, -3.35)).all()
        };
        let places: Vec<usize> = (0..wanted.len()).filter(is_behind).collect();
        assert!(places.len() > 200, "{} pixels are too few to tell anything", places.len());
        let mut after = |first: f32| {
            PROBE_FIRST.set(first);
            stage.world.views[0].settings.light_probe_faces = 384;
            lift(&rig, &mut stage, board, height);
            bake(&rig, &mut stage);
            stage.world.views[0].settings.light_probe_faces = few;
            lift(&rig, &mut stage, board, height + 40.0);
            let mut frames = 1;
            let each = FRAMES.map(|frame| {
                run(&rig, &mut stage, frame - frames);
                frames = frame;
                let name = format!("patch_{first}_{frame}");
                if frame == 1 {
                    say_who_lights(&rig, &stage, Vec3::new(-3.0, 0.0, -4.0));
                }
                [far_off(&stage, &places, &wanted, 1.5, &name), far_off(&stage, &places, &wanted, 4.0, &name)]
            });
            println!("{:6} first {first}: in frames {FRAMES:?} {each:.1?} % off by half and by four times", rig.name);
            each
        };
        // As it was before, and as it is usual.
        let old = after(0.0);
        let each = after(PROBE_FIRST.usual);
        PROBE_FIRST.set(PROBE_FIRST.usual);
        // What is left would take minutes with so few.
        stage.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut stage);
        let end = far_off(&stage, &places, &wanted, 1.5, "patch_end");
        println!("{:6} {end:.1} % at the end", rig.name);
        assert!(old[6][0] > 10.0, "without the repair there is nothing to see, so the test looks at the wrong place: {old:?}");
        // At 60 frames a second the first one has faces for three probes only, and more of them light the wall. All at once would be a jolt.
        let [[_, first], rest @ ..] = &each;
        assert!(*first < old[0][1] * 0.5, "the first frame is hardly better than without the repair: {each:?}, {old:?}");
        assert!(rest.iter().all(|[_, much]| *much < 2.0), "some places are black or shine: {each:?}");
        assert!(each[6..].iter().all(|[some, _]| *some < 5.0) && end < 5.0, "it isn't right after half a second: {each:?}, {end}");
    });
}

/// Things that come all the time have probes beside them drawn before all others all the time. The rounds of the others still end, and
/// don't take much longer than when nobody goes first.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn new_things_all_the_time_leave_the_rounds_their_turns() {
    use crate::trial::PROBE_FIRST;
    Rig::each(module_path!(), "new_things_all_the_time_leave_the_rounds_their_turns", |rig| {
        let [without, with] = [0.0, PROBE_FIRST.usual].map(|first| {
            PROBE_FIRST.set(first);
            let (_, mut stage, slab) = room_with_a_slab(&rig, [320, 180]);
            let height = stage.world.instances[slab].world[1][3];
            stage.settle(&rig);
            bake(&rig, &mut stage);
            stage.world.views[0].settings.light_probe_faces = Settings3D::default().light_probe_faces;
            let mut rounds = vec![];
            let mut before = 0;
            for frame in 0..1200u32 {
                if frame.is_multiple_of(20) {
                    lift(&rig, &mut stage, slab, height + (frame / 20 % 2) as f32 * 1.0);
                } else {
                    run(&rig, &mut stage, 1);
                }
                let now = stage.passes.gi.work.as_ref().unwrap().frames_of_round();
                if now < before {
                    rounds.push(before);
                }
                before = now;
            }
            // The one that still runs counts too, or one that never ends would not be seen.
            rounds.push(before);
            println!("{:6} first {first}: {} rounds of {rounds:?} frames", rig.name, rounds.len());
            rounds.into_iter().max().unwrap()
        });
        PROBE_FIRST.set(PROBE_FIRST.usual);
        assert!(without > 40, "the rounds are so short that this tells nothing: {without}");
        assert!(with <= without * 3, "{without} frames at most without, {with} with");
    });
}

/// Prints where the eight probes of a cell stand, whether they count, and how much light they have.
fn say_who_lights(rig: &Rig, stage: &Stage, low: Vec3) {
    let field = stage.passes.gi.field.as_ref().unwrap();
    let (places, light) = found(rig, stage, field);
    let grid = &field.grids[0];
    let row = (COLUMNS * TILE) as usize;
    for index in 0..grid.len() {
        let home = grid.home(index);
        if home.cmplt(low - 0.1).any() || home.cmpgt(low + 1.1).any() {
            continue;
        }
        let (across, down) = ((index % COLUMNS * TILE) as usize, (index / COLUMNS * TILE) as usize);
        let tile = (0..(TILE * TILE) as usize).map(|at| light[(down + at / TILE as usize) * row + across + at % TILE as usize].dot(LUMA));
        let [x, y, z, is] = places[index as usize];
        println!("{:6}   {home:.1} moved by {x:.2} {y:.2} {z:.2}, {is}, {:.1}", rig.name, tile.sum::<f32>() / (TILE * TILE) as f32);
    }
}

/// The faces of the probes are drawn with the geometry heap that is there then. When it has grown since the last of them, nobody
/// may keep the smaller one in memory. There is a pane, whose shape is drawn into the faces apart from the rest.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn probes_at_rest_keep_no_heap_that_was_replaced() {
    const OLD: &str = "stream, a heap that was replaced";
    Rig::each(module_path!(), "probes_at_rest_keep_no_heap_that_was_replaced", |rig| {
        let (_, mut stage, _) = room_with_a_slab(&rig, [320, 180]);
        let glass = GpuMaterial { shader_class: CLASS_GLASS, opacity: 0.0, ior: 1.5, ..Default::default() };
        let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
        stage.place(cube, Vec3::new(-1.0, 1.2, -1.0), Quat::IDENTITY, Vec3::new(0.4, 0.4, 0.01), glass);
        stage.world.instances.last_mut().unwrap().flags |= crate::glass::instance_flags([&glass]);
        stage.settle(&rig);
        let replace = |stage: &mut Stage, label: &str| {
            let old = &stage.scene.geometry_heap;
            let new = crate::resources::storage_buffer(&rig.gpu, label, old.size());
            let mut encoder = rig.gpu.device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(old, 0, &new, 0, old.size());
            rig.gpu.queue.submit([encoder.finish()]);
            stage.scene.geometry_heap = new;
            stage.scene.changed();
        };
        let is_there = || {
            let held = crate::memory::CardMemory::of(&rig.gpu.device).expect("a card that says what it holds");
            held.owners.iter().flat_map(|owner| &owner.parts).any(|(label, ..)| label == OLD)
        };
        replace(&mut stage, OLD);
        bake(&rig, &mut stage);
        assert!(is_there(), "the probes were drawn with it");
        replace(&mut stage, "geometry heap");
        run(&rig, &mut stage, 3);
        assert_eq!(stage.passes.gi.probes_left(), 0, "nothing is drawn again for it");
        assert!(!is_there(), "{}", rig.name);
    });
}

/// Something that moves on the spot must not have the room around it ask in every frame.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_never_rests_leaves_the_others_their_turns() {
    Rig::each(module_path!(), "what_never_rests_leaves_the_others_their_turns", |rig| {
        let (paper, mut stage, slab) = room_with_a_slab(&rig, [320, 180]);
        let height = stage.world.instances[slab].world[1][3];
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let (camera, size) = (stage.world.views[0].camera, stage.targets.size);
        let places: Vec<Vec3> = (0..(size[0] * size[1]) as usize).step_by(37).filter_map(|pixel| Some(paper.seen(&camera, size, pixel)?.3)).collect();
        let mut shares = vec![];
        for frame in 0..200u32 {
            lift(&rig, &mut stage, slab, height + (1.0 - (frame as f32 * 0.08).cos()) * 1.2);
            let jumps = &stage.passes.gi.field.as_ref().unwrap().jumps.0;
            let in_one = |p: &&Vec3| jumps.iter().any(|[low, high]| p.cmpge(*low).all() && p.cmple(*high).all());
            shares.push(places.iter().filter(in_one).count() as f32 / places.len() as f32);
        }
        let mean = shares.iter().sum::<f32>() / shares.len() as f32;
        let full = shares.iter().filter(|share| **share > 0.5).count();
        println!("{:6} {:.1} % of the pixels ask out of turn, and more than half of them in {full} of {} frames", rig.name, mean * 100.0, shares.len());
        assert!(mean < 0.1, "{shares:?}");
    });
}

/// Whoever puts a model into a room that is lit already doesn't wait for the light of the whole level.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_model_that_arrives_is_seen_by_few() {
    Rig::each(module_path!(), "a_model_that_arrives_is_seen_by_few", |rig| {
        let mut paper = Paper::default();
        for (entity, x) in [(1, -12.0), (2, 12.0)] {
            let (low, high) = (Vec3::new(x - 2.5, 0.0, -2.0), Vec3::new(x + 2.5, 2.6, 2.0));
            paper.blocks.extend(walls(low, high, 0.2));
            paper.lamps.push((Vec3::new(x + 0.5, 2.0, 0.5), Vec3::new(900.0, 700.0, 400.0)));
            paper.volumes.push(LightProbeVolume { entity, ..volume(low, high) });
        }
        let camera = looking(Vec3::new(-10.5, 1.5, 1.5), Vec3::new(-14.0, 0.6, -1.5));
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let all = stage.passes.gi.counts()[0];

        // A mesh that nothing in the scene had before.
        let new = block(Vec3::new(-14.0, 0.0, -1.5), Vec3::new(-13.0, 1.2, -0.7), Vec3::new(0.7, 0.1, 0.1));
        let mesh = stage.cook(&primitives::cuboid(Vec3::splat(1.0)));
        stage.place(mesh, new.center, new.turn, new.half * 2.0, painted(new.color, new.glow));
        let number = stage.world.instances.len() as u32 - 1;
        stage.world.moved = vec![number..number + 1];
        let mut most = 0;
        for _ in 0..5_000 {
            run(&rig, &mut stage, 1);
            stage.world.moved.clear();
            most = most.max(stage.passes.gi.probes_left() as u32);
            if most > 0 && stage.passes.gi.probes_left() == 0 {
                break;
            }
        }
        run(&rig, &mut stage, 10);
        let after = lux(&rig, &stage, "arrived");

        paper.blocks.push(new);
        let mut fresh = paper.stage(&rig, camera);
        fresh.settle(&rig);
        bake(&rig, &mut fresh);
        let wanted = lux(&rig, &fresh, "arrived_fresh");
        let sum = |lux: &mut dyn Iterator<Item = f32>| lux.sum::<f32>() / wanted.len() as f32;
        let mean = sum(&mut wanted.iter().map(|l| l.dot(LUMA)));
        let error = sum(&mut after.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA))) / mean;
        println!("{:6} {most} of {all} probes drawn again, the light is {:.2} % off in the mean", rig.name, error * 100.0);
        // Half of them are in the other room.
        assert!(most > all / 10 && most <= all * 7 / 10, "{most} of {all}");
        assert!(stage.passes.gi.probes_left() == 0 && error < 0.02, "{error}");
    });
}

/// Keeps the light in `files`. How long a test takes doesn't change when they are written.
fn keep_in(stage: &mut Stage, files: &std::sync::Arc<dyn crate::LightStore>) {
    let jobs: std::sync::Arc<dyn crate::PageJobs> = std::sync::Arc::new(AtOnce);
    stage.passes.gi.keep_in(Some(files), &jobs);
    stage.passes.gi.while_running = std::time::Duration::MAX;
}

/// A figure with bones walks to and fro in a room, and a fan turns in it. Neither ever stops. The light is finished all the
/// same and goes into its file, as if there were no figure. When the fan stops, the probes look at it once more.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_is_finished_in_a_room_where_something_always_moves() {
    Rig::each(module_path!(), "light_is_finished_in_a_room_where_something_always_moves", |rig| {
        let fan = |turn: f32| {
            let blades = block(Vec3::new(0.3, 2.2, -1.5), Vec3::new(2.1, 2.25, -1.2), Vec3::new(0.2, 0.2, 0.6));
            Block { turn: Quat::from_rotation_y(turn), ..blades }
        };
        let room = |turn: f32| {
            let (low, high) = (Vec3::new(-2.5, 0.0, -2.5), Vec3::new(2.5, 2.7, 2.5));
            let mut paper = Paper { blocks: walls(low, high, 0.2), ..Default::default() };
            paper.lamps.push((Vec3::new(-1.2, 1.9, -1.0), Vec3::new(900.0, 700.0, 400.0)));
            // A volume fades inside of its box, and the walls shall have all of its light. Its probes stand far apart, because
            // many of them are drawn again in each frame until they leave the fan alone.
            paper.volumes = vec![LightProbeVolume { spacing: 2.0, ..volume(low - 0.3, high + 0.3) }];
            paper.blocks.push(fan(turn));
            paper
        };
        // The figure is behind the camera.
        let camera = looking(Vec3::new(0.0, 1.5, 1.0), Vec3::new(0.0, 1.2, -2.0));
        let kept = std::sync::Arc::new(Files::default());
        let files: std::sync::Arc<dyn crate::LightStore> = kept.clone();
        let start = |turn: f32| {
            let mut stage = room(turn).stage(&rig, camera);
            keep_in(&mut stage, &files);
            let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
            let red = painted(Vec3::new(0.7, 0.1, 0.1), Vec3::ZERO);
            stage.place(cube, Vec3::new(0.0, 0.9, 1.8), Quat::IDENTITY, Vec3::new(0.3, 0.9, 0.2), red);
            // The box around its pose, in the space of the mesh.
            let pose = [[0.0, 0.0, 0.0, 1.8], [1.0; 4], [0.0; 4]];
            let figure = stage.world.instances.len() - 1;
            stage.world.instances[figure].pose = figure as u32 + 1;
            stage.world.instances.push(horizon_nanite::gpu::GpuInstance { world: pose, prev_world: pose, ..Zeroable::zeroed() });
            (stage, figure)
        };
        let (mut stage, figure) = start(0.0);
        let blades = figure - 1;
        let move_on = |stage: &mut Stage, frame: u32, turns: bool| {
            stage.world.instances[figure].world[0][3] = (frame as f32 * 0.02).sin() * 1.5;
            stage.world.instances[figure + 1].entity = frame;
            stage.world.moved = vec![figure as u32..figure as u32 + 2];
            if turns {
                let size = Mat3::from_diagonal(Vec3::new(0.9, 0.025, 0.15));
                let turn = Mat3::from_rotation_y(frame as f32 * 0.05) * size;
                for (at, row) in turn.transpose().to_cols_array_2d().into_iter().enumerate() {
                    stage.world.instances[blades].world[at][..3].copy_from_slice(&row);
                }
                stage.world.moved.insert(0, blades as u32..blades as u32 + 1);
            }
        };
        let mut finished = None;
        for frame in 1..250 {
            move_on(&mut stage, frame, true);
            run(&rig, &mut stage, 1);
            if frame > 20 && stage.passes.gi.probes_left() == 0 && !kept.0.lock().unwrap().is_empty() {
                finished = Some(frame);
                break;
            }
        }
        println!("{:6} finished after {finished:?} frames", rig.name);
        let stopped = finished.expect("something that always moves keeps the probes busy");
        // The file knows what never rests, so the next start has nothing to draw, although the fan stands otherwise.
        let (mut next, _) = start(1.0);
        let mut faces = 0;
        for frame in 1..300 {
            move_on(&mut next, frame, true);
            run(&rig, &mut next, 1);
            faces += next.passes.gi.counts()[2];
        }
        assert_eq!((faces, next.passes.gi.probes_left()), (0, 0));
        let mut again = 0;
        for frame in stopped + 1..stopped + 500 {
            move_on(&mut stage, frame, false);
            run(&rig, &mut stage, 1);
            again = again.max(stage.passes.gi.probes_left());
            if again > 0 && stage.passes.gi.probes_left() == 0 {
                break;
            }
        }
        run(&rig, &mut stage, 10);
        assert!(again > 0 && stage.passes.gi.probes_left() == 0, "{again} probes looked at the fan when it stood still");
        let found = lux(&rig, &stage, "always_moving");
        let mut fresh = room(stopped as f32 * 0.05).stage(&rig, camera);
        fresh.settle(&rig);
        bake(&rig, &mut fresh);
        let wanted = lux(&rig, &fresh, "always_moving_fresh");
        let light: f32 = wanted.iter().map(|l| l.dot(LUMA)).sum();
        let error = found.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA)).sum::<f32>() / light;
        println!("{:6} {again} probes looked once more, the light is {:.2} % off in the mean", rig.name, error * 100.0);
        assert!(error < 0.03, "{error}");
    });
}

/// A long hall whose light is finished and in a file, with a hundred small things in turns at its two ends. At the next start
/// all of them stand a little further on. Only the probes at the ends are drawn again, and the light is that of a hall
/// that was never another one.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn small_things_that_changed_cost_few_probes_of_a_file() {
    Rig::each(module_path!(), "small_things_that_changed_cost_few_probes_of_a_file", |rig| {
        let hall = |further: f32| {
            let (low, high) = (Vec3::new(-15.0, 0.0, -1.5), Vec3::new(15.0, 2.6, 1.5));
            let mut paper = Paper { blocks: walls(low, high, 0.2), ..Default::default() };
            paper.lamps = [-10.0, 0.0, 10.0].map(|x| (Vec3::new(x, 2.2, 0.3), Vec3::new(500.0, 400.0, 300.0))).to_vec();
            // It fades inside of its box, and the walls shall have all of its light.
            paper.volumes = vec![LightProbeVolume { spacing: 1.5, ..volume(low - 0.3, high + 0.3) }];
            for at in 0..100u8 {
                let end = if at % 2 == 0 { -14.5 } else { 14.0 };
                let place = Vec3::new(end + f32::from(at / 2 % 5) * 0.1, f32::from(at / 10) * 0.1, further);
                paper.blocks.push(block(place, place + 0.06, Vec3::new(0.7, 0.2, 0.1)));
            }
            paper
        };
        let camera = looking(Vec3::new(-11.0, 1.6, 1.2), Vec3::new(-14.5, 0.5, -0.5));
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        let start = |further: f32, kept: bool| {
            let mut stage = hall(further).stage(&rig, camera);
            if kept {
                keep_in(&mut stage, &files);
            }
            stage
        };
        bake(&rig, &mut start(0.0, true));
        let mut again = start(0.3, true);
        let mut most = 0;
        for _ in 0..5_000 {
            run(&rig, &mut again, 1);
            most = most.max(again.passes.gi.probes_left() as u32);
            if most > 0 && again.passes.gi.probes_left() == 0 {
                break;
            }
        }
        // As long as after the light of the other hall.
        run(&rig, &mut again, 40);
        let found = lux(&rig, &again, "changed");
        let mut fresh = start(0.3, false);
        bake(&rig, &mut fresh);
        let wanted = lux(&rig, &fresh, "changed_fresh");
        let light: f32 = wanted.iter().map(|l| l.dot(LUMA)).sum();
        let error = found.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA)).sum::<f32>() / light;
        let all = again.passes.gi.counts()[0];
        let more = found.iter().map(|l| l.dot(LUMA)).sum::<f32>() / light - 1.0;
        println!("{:6} {most} of {all} probes drawn again, {:.2} % off in the mean, {:.2} % more light", rig.name, error * 100.0, more * 100.0);
        assert!(most > 0 && most < all * 6 / 10, "{most} of {all}");
        assert!(again.passes.gi.probes_left() == 0 && error < 0.02, "{error}");
    });
}

/// A room of six by eight metres with windows on both sides, and a camera at one end of it.
fn long_room() -> (Paper, Camera) {
    let at = |at: [f32; 3], size: [f32; 3]| block(Vec3::from(at) - Vec3::from(size) * 0.5, Vec3::from(at) + Vec3::from(size) * 0.5, WHITE);
    let mut paper = noon();
    paper.blocks = vec![
        at([0.0, -1.3, 0.0], [200.0, 2.0, 200.0]),
        at([0.0, -0.15, 0.0], [6.6, 0.3, 8.6]),
        at([0.0, 3.15, 0.0], [6.6, 0.3, 8.6]),
        at([0.0, 1.5, -4.15], [6.6, 3.0, 0.3]),
        at([0.0, 1.5, 4.15], [6.6, 3.0, 0.3]),
        at([-1.6, 0.5, -2.8], [1.0, 1.0, 1.0]),
        at([1.7, 0.9, -3.0], [0.8, 1.8, 0.8]),
        at([0.6, 1.0, -1.4], [1.6, 2.0, 0.1]),
    ];
    for side in [-3.15, 3.15] {
        paper.blocks.extend([
            at([side, 0.4, 0.0], [0.3, 0.8, 8.0]),
            at([side, 2.6, 0.0], [0.3, 0.8, 8.0]),
            at([side, 1.5, -2.75], [0.3, 1.4, 2.5]),
            at([side, 1.5, 2.25], [0.3, 1.4, 3.5]),
        ]);
    }
    // Half a metre larger on each side than the room, as a game makes it out of a component, with its outer probes in the walls.
    paper.volumes = vec![LightProbeVolume { spacing: 0.8, blend: 0.5, ..volume(Vec3::new(-3.7, -0.6, -4.7), Vec3::new(3.7, 3.6, 4.7)) }];
    paper.sun = Some((-Vec3::from(sun_from(35.0, 75.0)), Vec3::splat(60_000.0)));
    let camera = looking(Vec3::new(0.0, 1.6, 3.7), Vec3::new(0.0, 1.3, -4.0));
    (paper, camera)
}

/// A room with a window on each side, seen towards the wall at its far end, in a game that has no light from a start before. The probes
/// at that wall are the last ones that get light. What is seen until then is an estimate. No part of it may be nearly black or far too
/// bright, and it goes over to the light bit by bit.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_far_wall_of_a_room_is_never_black() {
    Rig::each(module_path!(), "the_far_wall_of_a_room_is_never_black", |rig| {
        let (paper, camera) = long_room();
        let mut stage = paper.stage(&rig, camera);
        let size = stage.targets.size;
        let wall: Vec<usize> = (0..(size[0] * size[1]) as usize)
            .filter(|pixel| paper.seen(&camera, size, *pixel).is_some_and(|(_, n, _, p)| n.z > 0.9 && p.z < -3.95))
            .collect();
        assert!(wall.len() > 500, "{}", wall.len());
        let room: Vec<usize> = (0..(size[0] * size[1]) as usize)
            .filter(|pixel| paper.seen(&camera, size, *pixel).is_some_and(|(_, _, _, p)| p.x.abs() < 3.1 && p.z.abs() < 4.1 && p.y > -0.1))
            .collect();
        let mean = |lux: &[Vec3], those: &[usize]| those.iter().map(|pixel| lux[*pixel].dot(LUMA)).sum::<f32>() / those.len() as f32;
        // And in each of 16 x 9 fields of the image, but for those with little of the room in them.
        let mut fields: Vec<Vec<usize>> = vec![vec![]; 144];
        for pixel in &room {
            let [x, y] = [*pixel as u32 % size[0], *pixel as u32 / size[0]];
            fields[(y * 9 / size[1] * 16 + x * 16 / size[0]) as usize].push(*pixel);
        }
        fields.retain(|field| field.len() as u32 > size[0] * size[1] / 144 / 2);
        // On the wall and in all of the room, and in each field.
        let on = |stage: &Stage| {
            let lux = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
            ([mean(&lux, &wall), mean(&lux, &room)], fields.iter().map(|field| mean(&lux, field)).collect::<Vec<f32>>())
        };
        // As many as a game draws, behind its cover until the first of them have light.
        stage.world.views[0].settings.light_probe_faces = 64;
        stage.world.views[0].covered = true;
        let mut faces = 0;
        let mut hidden = 0;
        while hidden < 600 && (hidden < 3 || !stage.passes.gi.has_first_light()) {
            run(&rig, &mut stage, 1);
            faces += stage.passes.gi.counts()[2];
            hidden += 1;
        }
        stage.world.views[0].covered = false;
        stage.world.views[0].settings.light_probe_faces = 6;
        let (mut least, mut frames, mut before) = ((f32::INFINITY, 0), 0, 0.0);
        let mut seen: Vec<(u32, [f32; 2])> = vec![];
        let mut in_fields: Vec<Vec<f32>> = vec![];
        // Once all probes show their own light what is left are small steps, and they are made faster below.
        while frames < 8_000 && stage.passes.gi.field.as_ref().is_some_and(|field| field.guesses) {
            run(&rig, &mut stage, 1);
            faces += stage.passes.gi.counts()[2];
            let ([now, all], each) = on(&stage);
            seen.push((faces, [now, all]));
            in_fields.push(each);
            if now < least.0 {
                least = (now, frames);
            }
            if frames % 120 == 0 {
                println!("{:6} frame {frames}: {now:.0} lux on the wall, {all:.0} in the room, {faces} faces, {} probes dark, {:?}", rig.name, stage.passes.gi.probes_dark(), stage.passes.gi.counts());
            }
            if now < before * 0.8 || frames % 600 == 60 {
                println!("{:6} frame {frames}: from {before:.0} to {now:.0} lux", rig.name);
                say_who_lights(&rig, &stage, Vec3::new(-0.8, 0.7, -4.2));
            }
            before = now;
            frames += 1;
        }
        stage.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut stage);
        run(&rig, &mut stage, 40);
        let ([end, all], each) = on(&stage);
        println!("{:6} covered for {hidden} frames, {:.0} lux at least in frame {} of {frames}, {end:.0} in the end", rig.name, least.0, least.1);
        // How many faces it takes until the light is there for good.
        let takes = |which: usize, whole: f32| seen.iter().rev().find(|(_, lux)| lux[which] < whole * 0.8).map_or(0, |(faces, _)| *faces);
        let (first, takes) = (seen[0].1[1], [takes(0, end), takes(1, all)]);
        println!("{:6} the room has {first:.0} of {all:.0} lux when the cover comes off, {takes:?} faces until the wall and the room have 80 %", rig.name);
        // The darkest and the brightest field beside what they have in the end, and how far one goes in a frame.
        let beside = |now: &[f32]| now.iter().zip(&each).map(|(now, end)| now / end).fold([f32::INFINITY, 0.0], |[a, b], c| [a.min(c), b.max(c)]);
        let step = |two: &[Vec<f32>]| two[0].iter().zip(&two[1]).zip(&each).map(|((a, b), end)| (a - b).abs() / end).fold(0.0, f32::max);
        for (at, now) in in_fields.iter().enumerate().filter(|(at, _)| at % 60 == 0) {
            let [low, high] = beside(now);
            println!("{:6} frame {at}, {} faces: the fields have {low:.2} to {high:.2} of their light", rig.name, seen[at].0);
        }
        let [low, high] = in_fields.iter().map(|now| beside(now)).fold([f32::INFINITY, 0.0], |[a, b], [c, d]| [a.min(c), b.max(d)]);
        let steps = in_fields.windows(2).map(step).fold(0.0, f32::max);
        println!("{:6} the fields have {low:.2} to {high:.2} of their light all the time, and go {steps:.2} of it in a frame at most", rig.name);
        // Until its own light comes, after some 1,400 more faces, the far wall has an estimate of a third. In release 16 the cover of this
        // test stayed for 700 faces longer, and the room had less of its light then.
        assert!(least.0 > end * 0.3, "{least:?} of {end}");
        // On a screen a third of the light is nearly two thirds of the brightness, and a tenth of it is still a third. The cover of a
        // game stays for longer than this one, so more of the light is there when it comes off.
        assert!((0.3..1.5).contains(&(first / all)), "{first} of {all}");
        assert!(low > 0.1 && high < 2.0 && steps < 0.2, "{low} to {high} in steps of {steps}");
        // As long as somebody is dark the probes of the room have only had their first two rounds, and the room has about two thirds of its
        // light. That is four fifths of the brightness on a screen. All first rounds together are 9,360 faces, and the later ones come after.
        // Release 15 needs 18,054 faces for the wall and 16,458 for the room. Whoever wants to raise this measures that first.
        assert!(takes.iter().all(|faces| *faces < 19_000), "{takes:?}");
    });
}

/// A part of what a camera sees, with its name.
type Part<'a> = (&'a str, &'a dyn Fn(Vec3) -> bool);

/// How a scene is seen after its cover comes off, first for two seconds after an early end of the cover and then for ten after the usual one.
/// It comes off early as soon as anybody knows how bright it is around the camera, as on a computer that is busy with something else.
///
/// For each time and each part of the scene the least and the most of the light that it has in the end, for all of its pixels together and for
/// each of 16 x 9 fields of the image that has enough of them, and the most lux of a pixel.
fn seen_at_its_start<const PARTS: usize>(rig: &Rig, paper: &Paper, camera: Camera, parts: [Part; PARTS]) -> [[[f32; 5]; PARTS]; 2] {
    let fields_in = |size: [u32; 2]| {
        parts.map(|(what, those)| {
            let mut fields: Vec<Vec<usize>> = vec![vec![]; 144];
            let is_there = |pixel: &usize| paper.seen(&camera, size, *pixel).is_some_and(|(_, _, _, p)| those(p));
            for pixel in (0..(size[0] * size[1]) as usize).filter(is_there) {
                let [x, y] = [pixel as u32 % size[0], pixel as u32 / size[0]];
                fields[(y * 9 / size[1] * 16 + x * 16 / size[0]) as usize].push(pixel);
            }
            let all: Vec<usize> = fields.concat();
            fields.retain(|field| field.len() as u32 > size[0] * size[1] / 144 / 2);
            assert!(fields.len() > 3, "{what} fills {} fields", fields.len());
            fields.insert(0, all);
            fields
        })
    };
    // For each part the most lux, and the mean of all of it and of each field.
    let on = |stage: &Stage, fields: &[Vec<Vec<usize>>; PARTS]| -> [(f32, Vec<f32>); PARTS] {
        let lux: Vec<f32> = texels(rig, &stage.targets.indirect[stage.targets.indirect_now]).iter().map(|lux| lux.dot(LUMA)).collect();
        let mean = |those: &Vec<usize>| those.iter().map(|pixel| lux[*pixel]).sum::<f32>() / those.len() as f32;
        fields.each_ref().map(|fields| (fields[0].iter().map(|pixel| lux[*pixel]).fold(0.0, f32::max), fields.iter().map(mean).collect()))
    };
    let start = |early: bool, frames: u32| {
        let mut stage = paper.stage(rig, camera);
        let fields = fields_in(stage.targets.size);
        stage.world.views[0].settings.light_probe_faces = if early { 6 } else { 64 };
        stage.world.views[0].covered = true;
        let mut hidden = 0;
        let is_ready = |stage: &Stage| match early {
            true => stage.passes.gi.field.as_ref().is_some_and(|field| field.most[1] > 0.0),
            false => stage.passes.gi.has_first_light(),
        };
        while hidden < 900 && (hidden < 3 || !is_ready(&stage)) {
            run(rig, &mut stage, 1);
            hidden += 1;
        }
        let dark = stage.passes.gi.probes_dark();
        stage.world.views[0].covered = false;
        stage.world.views[0].settings.light_probe_faces = 6;
        let mut seen = vec![];
        for frame in 0..=frames {
            run(rig, &mut stage, 1);
            // Reading an image back takes longer than drawing it, and after the first seconds nothing comes and goes within 8 frames.
            if frame < 60 || frame % 8 == 0 || frame % 60 == 0 {
                seen.push((frame, on(&stage, &fields)));
            }
        }
        let left = stage.passes.gi.probes_dark();
        println!("{:6} covered for {hidden} frames, {dark} probes dark then, {left} after {frames} more", rig.name);
        (stage, fields, seen)
    };
    let (_, _, early) = start(true, 120);
    let (mut stage, fields, usual) = start(false, 600);
    // Both go to the same light, so it is found once.
    stage.world.views[0].settings.light_probe_faces = 384;
    bake(rig, &mut stage);
    let end = on(&stage, &fields).map(|(_, end)| end);
    let ends = |shares: &[f32]| shares.iter().fold([f32::INFINITY, 0.0], |[a, b], share| [share.min(a), share.max(b)]);
    [("after an early end", early), ("as usual", usual)].map(|(when, seen)| {
        std::array::from_fn(|part| {
            let what = parts[part].0;
            let (mut whole, mut each, mut most) = ([f32::INFINITY, 0.0], [f32::INFINITY, 0.0], 0.0f32);
            for (at, now) in &seen {
                let (lux, now) = &now[part];
                // A tenth of a lux keeps a place that has none in the end out of the shares.
                let shares: Vec<f32> = now.iter().zip(&end[part]).map(|(now, end)| (now + 0.1) / (end + 0.1)).collect();
                let [low, high] = ends(&shares[1..]);
                if [0, 60, 120, 300, 600].contains(at) {
                    println!("{:6} {what}, frame {at}: {:.2} of the light, the fields {low:.2} to {high:.2}, {lux:.0} lux at most", rig.name, shares[0]);
                }
                (whole, each) = ([whole[0].min(shares[0]), whole[1].max(shares[0])], [each[0].min(low), each[1].max(high)]);
                most = most.max(*lux);
            }
            let ([low, high], [dark, bright], end) = (whole, each, end[part][0]);
            println!("{:6} {what} {when}: {low:.2} to {high:.2} of {end:.0} lux, the fields {dark:.2} to {bright:.2}, {most:.0} lux at most", rig.name);
            [low, high, dark, bright, most]
        })
    })
}

/// In the room of six by eight metres, whichever way the camera looks.
fn is_in_long_room(p: Vec3) -> bool {
    p.x.abs() < 3.1 && p.z.abs() < 4.1 && (-0.1..3.1).contains(&p.y)
}

/// No part of a room is nearly black or far too bright when its cover comes off, nor at any time after it.
fn looks_like_itself(rig: &Rig, what: &str, (paper, camera): (Paper, Camera), those: impl Fn(Vec3) -> bool) {
    let found = seen_at_its_start(rig, &paper, camera, [(what, &those)]);
    // When the cover comes off early only a few probes have light, and those have none of what the walls send back.
    for ([[low, high, dark, bright, _]], [least, darkest]) in found.into_iter().zip([[0.2, 0.05], [0.3, 0.1]]) {
        assert!(low > least && high < 1.6 && dark > darkest && bright < 3.0, "{what} has {low} to {high}, and its fields {dark} to {bright}");
    }
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_room_starts_as_itself_from_end_to_end() {
    Rig::each(module_path!(), "a_room_starts_as_itself_from_end_to_end", |rig| looks_like_itself(&rig, "the far end", long_room(), is_in_long_room));
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_room_starts_as_itself_beside_its_windows() {
    let room = (long_room().0, looking(Vec3::new(2.4, 1.6, 1.5), Vec3::new(-3.0, 1.2, -1.0)));
    Rig::each(module_path!(), "a_room_starts_as_itself_beside_its_windows", |rig| looks_like_itself(&rig, "the window side", room, is_in_long_room));
}

/// The camera stands in the sun and sees a part of the room through its window.
fn before_the_window() -> (Paper, Camera) {
    let (mut paper, _) = long_room();
    paper.volumes = vec![LightProbeVolume { spacing: 0.8, blend: 0.5, ..volume(Vec3::new(-9.0, -0.6, -4.7), Vec3::new(3.7, 3.6, 4.7)) }];
    (paper, looking(Vec3::new(-5.5, 1.6, -0.5), Vec3::new(0.0, 1.4, -0.5)))
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_room_starts_as_itself_seen_from_outside() {
    Rig::each(module_path!(), "a_room_starts_as_itself_seen_from_outside", |rig| {
        let is_outside = |p: Vec3| !is_in_long_room(p) && p.x < -3.0 && p.x > -8.0;
        let (paper, camera) = before_the_window();
        let parts: [Part; 2] = [("the street", &is_outside), ("the room behind the window", &is_in_long_room)];
        for [street, room] in seen_at_its_start(&rig, &paper, camera, parts) {
            assert!(street[0] > 0.5 && street[1] < 1.6, "{street:?}");
            // Nobody in the street knows how dark the room is, so it has the light of the sky until its own probes are lit.
            assert!(room[0] > 0.3 && room[1] < 6.0, "{room:?}");
        }
    });
}

/// The same room has nearly all of its light while most of the street that nobody sees still waits. The walls beside its window send a part of
/// that light although no view shows them, and with the nearest probes first they had their turn after the street.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_room_seen_from_outside_is_lit_before_the_street() {
    Rig::each(module_path!(), "a_room_seen_from_outside_is_lit_before_the_street", |rig| {
        let (paper, camera) = before_the_window();
        let mut stage = paper.stage(&rig, camera);
        let size = stage.targets.size;
        let mut fields: Vec<Vec<usize>> = vec![vec![]; 144];
        for pixel in (0..(size[0] * size[1]) as usize).filter(|pixel| paper.seen(&camera, size, *pixel).is_some_and(|(_, _, _, p)| is_in_long_room(p))) {
            let [x, y] = [pixel as u32 % size[0], pixel as u32 / size[0]];
            fields[(y * 9 / size[1] * 16 + x * 16 / size[0]) as usize].push(pixel);
        }
        fields.retain(|field| field.len() as u32 > size[0] * size[1] / 144 / 2);
        assert!(fields.len() > 3, "{}", fields.len());
        let on = |stage: &Stage| -> Vec<f32> {
            let lux = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
            fields.iter().map(|field| field.iter().map(|pixel| lux[*pixel].dot(LUMA)).sum::<f32>() / field.len() as f32).collect()
        };
        stage.world.views[0].settings.light_probe_faces = 64;
        stage.world.views[0].covered = true;
        let (mut hidden, mut frames, mut faces) = (0, 0, 0);
        while hidden < 600 && (hidden < 3 || !stage.passes.gi.has_first_light()) {
            run(&rig, &mut stage, 1);
            hidden += 1;
        }
        stage.world.views[0].covered = false;
        stage.world.views[0].settings.light_probe_faces = 6;
        let mut seen = vec![];
        while frames < 4_000 && stage.passes.gi.is_starting() {
            run(&rig, &mut stage, 1);
            faces += stage.passes.gi.counts()[2];
            frames += 1;
            if frames % 8 == 0 {
                seen.push((faces, stage.passes.gi.probes_dark(), on(&stage)));
            }
        }
        stage.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut stage);
        run(&rig, &mut stage, 40);
        let end = on(&stage);
        // A field can be a little darker than all of them together, which have 0.92 on DX12 and 0.93 on Vulkan by then.
        let share = |now: &[f32]| now.iter().zip(&end).filter(|(now, end)| (0.85..1.15).contains(&(*now / *end))).count() as f32 / end.len() as f32;
        let of_all = |now: &[f32]| now.iter().sum::<f32>() / end.iter().sum::<f32>();
        for (faces, dark, now) in seen.iter().step_by(seen.len().div_ceil(12)) {
            println!("{:6} {faces} faces, {dark} probes dark: {:.2} of the light in the room, {:.2} of its fields are right", rig.name, of_all(now), share(now));
        }
        // From then on the room has nine tenths of its light, and nine of ten fields nearly as much of theirs.
        let there = seen.iter().rev().take_while(|(.., now)| share(now) >= 0.9 && (0.9..1.1).contains(&of_all(now))).last();
        let first = seen.first().map_or(0, |(_, dark, _)| *dark);
        println!("{:6} the room is right after {:?} faces of {faces}, of {first} probes that were dark {:?} still are", rig.name, there.map(|there| there.0), there.map(|there| there.1));
        assert!(there.is_some_and(|(_, dark, _)| *dark > first / 4), "{:?} of {first}", there.map(|there| there.1));
    });
}

/// A hall under the open sky, a cellar below it and a room with a lamp far away, all in one volume.
fn hall_and_cellar() -> Paper {
    let mut paper = noon();
    let (hall, cellar) =
        ((Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 3.0, 3.0)), (Vec3::new(-3.0, -3.0, -3.0), Vec3::new(3.0, -0.3, 3.0)));
    paper.blocks = walls(cellar.0, cellar.1, 0.3);
    // The hall has no roof.
    paper.blocks.extend(walls(hall.0, hall.1, 0.3).into_iter().enumerate().filter(|(at, _)| *at != 1).map(|(_, wall)| wall));
    let lamp_room = (Vec3::new(-3.0, -3.0, 18.0), Vec3::new(3.0, 0.0, 24.0));
    paper.blocks.extend(walls(lamp_room.0, lamp_room.1, 0.3));
    paper.lamps = vec![(Vec3::new(0.5, -0.8, 21.0), Vec3::new(900.0, 700.0, 400.0))];
    paper.volumes = vec![LightProbeVolume { spacing: 1.4, ..volume(Vec3::new(-3.5, -3.5, -3.5), Vec3::new(3.5, 3.5, 24.5)) }];
    paper
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_cellar_starts_dark_below_a_bright_hall() {
    Rig::each(module_path!(), "a_cellar_starts_dark_below_a_bright_hall", |rig| {
        let paper = hall_and_cellar();
        let camera = looking(Vec3::new(2.4, -1.2, 2.4), Vec3::new(-2.0, -2.2, -2.0));
        let found = seen_at_its_start(&rig, &paper, camera, [("the cellar", &|p| p.y < -0.2)]).map(|[[.., most]]| most);
        assert!(found.iter().all(|most| *most < 20.0), "{found:?} lux");
        // The camera in the hall sees none of the dark below it.
        let camera = looking(Vec3::new(2.4, 1.6, 2.4), Vec3::new(-2.0, 0.4, -2.0));
        let above = seen_at_its_start(&rig, &paper, camera, [("the hall", &|p| p.y > -0.1)]);
        for [[low, high, dark, bright, _]] in above {
            assert!(low > 0.3 && high < 1.6 && dark > 0.1 && bright < 3.0, "{low} to {high}, and its fields {dark} to {bright}");
        }
    });
}

/// A scene that starts at noon with a hall under the open sky, a cellar below it and a room with a lamp far away, all in one
/// volume. Until the first probes have light everything has that of the sky, as without probes. From then on nobody may see the
/// light of the sky or of the hall in the cellar, and the room around the camera has its light long before all probes have theirs.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_room_around_the_camera_is_lit_first() {
    Rig::each(module_path!(), "the_room_around_the_camera_is_lit_first", |rig| {
        let paper = hall_and_cellar();
        let mean = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32;
        let most = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).fold(0.0, f32::max);
        for (name, from, to) in [
            ("cellar", Vec3::new(2.4, -1.2, 2.4), Vec3::new(-2.0, -2.2, -2.0)),
            ("lamp", Vec3::new(2.4, -1.2, 23.4), Vec3::new(-2.0, -2.2, 19.0)),
        ] {
            let mut stage = paper.stage(&rig, looking(from, to));
            // As many as a game draws.
            stage.world.views[0].settings.light_probe_faces = 6;
            let (mut seen, mut frames, mut begun) = (vec![], 0, None);
            let (mut worst, mut lit) = ((0.0, 0, None), 0);
            while frames < 6_000 {
                run(&rig, &mut stage, 1);
                frames += 1;
                let ([_, left, faces, _], dark) = (stage.passes.gi.counts(), stage.passes.gi.probes_dark());
                // The eye jumps to what it sees until then, and never again.
                assert!(!stage.targets.begins || begun.is_none(), "it begins again after {frames} frames");
                if !stage.targets.begins && begun.is_none() {
                    begun = Some(dark);
                }
                lit += u32::from(stage.passes.gi.has_first_light());
                // Their light has come in after as many frames as this.
                if lit > 35 && faces > 0 && dark > 0 {
                    let now = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
                    seen.push((mean(&now), most(&now), dark));
                    if most(&now) > worst.0 {
                        worst = (most(&now), dark, now.iter().position(|l| l.dot(LUMA) == most(&now)));
                    }
                } else if dark == 0 && !seen.is_empty() {
                    // What comes now is tested elsewhere.
                    stage.world.views[0].settings.light_probe_faces = 384;
                }
                if !seen.is_empty() && left == 0 {
                    break;
                }
            }
            run(&rig, &mut stage, 40);
            let end = lux(&rig, &stage, &format!("first_{name}"));
            let (all, [end_mean, end_most]) = (stage.passes.gi.counts()[0], [mean(&end), most(&end)]);
            let brightest = seen.iter().map(|(_, most, _)| *most).fold(0.0, f32::max);
            let there = seen.iter().position(|(mean, ..)| (mean / end_mean.max(1.0) - 1.0).abs() < 0.25);
            let dark_then = there.map_or(0, |at| seen[at].2);
            println!(
                "{:6} {name}: at most {brightest:.1} lux while it starts, {end_most:.1} at the end; near its {end_mean:.1} in the mean after {there:?} of {} frames, with {dark_then} of {all} probes still dark",
                rig.name, seen.len()
            );
            println!("{:6} {name}: brightest {worst:?}, lux, dark probes and pixel of {}", rig.name, stage.targets.size[0]);
            assert!(stage.passes.gi.probes_left() == 0, "{frames}");
            assert!(begun.is_some_and(|dark| (1..all).contains(&dark)), "{begun:?} of {all} were dark when it had begun");
            // Nor does it when a volume comes in the middle of a game.
            stage.world.light_probes.push(volume(Vec3::new(-3.0, -3.0, 40.0), Vec3::new(3.0, 0.0, 46.0)));
            for _ in 0..5 {
                run(&rig, &mut stage, 1);
                assert!(stage.passes.gi.probes_dark() > 0 && !stage.targets.begins);
            }
            if name == "cellar" {
                // Outside are about 100,000 lux.
                assert!(brightest < 20.0, "{brightest}");
            } else {
                assert!(brightest < end_most * 1.5, "{brightest} and {end_most}");
                assert!(dark_then > all / 2, "{dark_then} of {all}");
            }
        }
    });
}

/// A lamp goes to three times its strength, and no pixel gets there in steps that show.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn other_light_comes_in_without_steps() {
    use crate::trial::SHARE;
    Rig::each(module_path!(), "other_light_comes_in_without_steps", |rig| {
        // A pixel that waits for its turn has the steps of some frames at once, while those beside it had theirs in between.
        SHARE.set(0.0);
        let (mut paper, camera) = cornell();
        // A metre apart, or the test takes minutes.
        paper.volumes = vec![volume(Vec3::new(-2.75, 0.0, -2.75), Vec3::new(2.75, 5.5, 2.75))];
        let mut stage = paper.stage_of(&rig, camera, [160, 160]);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        stage.passes.gi.eases = true;
        // A few probes a frame, as in a large scene.
        stage.world.views[0].settings.light_probe_faces = 24;
        let first = lux(&rig, &stage, "lamp_before");
        paper.lamps.iter_mut().for_each(|(_, candela)| *candela *= 3.0);
        paper.light(&mut stage);
        let (mut last, mut largest, mut frames) = (first.clone(), 0.0f32, 0);
        while frames < 20 || stage.passes.gi.probes_left() > 0 {
            run(&rig, &mut stage, 1);
            let now = lux(&rig, &stage, "lamp_between");
            let steps = now.iter().zip(&last).zip(&first).map(|((now, last), first)| {
                (now.dot(LUMA) - last.dot(LUMA)).abs() / first.dot(LUMA).max(1.0)
            });
            largest = steps.fold(largest, f32::max);
            (last, frames) = (now, frames + 1);
            assert!(frames < 2000, "{} probes are left", stage.passes.gi.probes_left());
        }
        SHARE.set(SHARE.usual);
        let mean = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).sum::<f32>();
        let grown = mean(&last) / mean(&first);
        println!("{:6} {grown:.3} times the light after {frames} frames, at most {:.1} % of the old light in one", rig.name, largest * 100.0);
        assert!((grown - 3.0).abs() < 0.1, "{grown}");
        // The eye adds up the light of about 100 ms, and what changes within that is a jump to it. At 60 frames a second those
        // are 6 frames. A tenth of the way in one frame at most spreads the change over 10 or more, and the way is 200 % long.
        assert!(largest < 0.2, "{largest}");
    });
}

/// The room of Cornell, 5.5 m a side, with a lamp under the ceiling in place of its panel.
fn cornell() -> (Paper, Camera) {
    let (low, high) = (Vec3::new(-2.75, 0.0, -2.75), Vec3::new(2.75, 5.5, 2.75));
    let mut blocks = walls(low, high, 0.25);
    blocks.pop();
    blocks[2].color = Vec3::new(0.63, 0.065, 0.05);
    blocks[3].color = Vec3::new(0.14, 0.45, 0.091);
    let turned = |center: Vec3, half: Vec3, degrees: f32| Block {
        turn: Quat::from_rotation_y(degrees.to_radians()),
        ..block(center - half, center + half, WHITE)
    };
    blocks.push(turned(Vec3::new(0.9, 0.825, 1.0), Vec3::splat(0.825), -17.0));
    blocks.push(turned(Vec3::new(-0.95, 1.65, -0.75), Vec3::new(0.825, 1.65, 0.825), 17.0));
    let lamps = vec![(Vec3::new(0.0, 4.9, 0.0), Vec3::new(1_000.0, 900.0, 700.0))];
    let around = volume(Vec3::new(-3.0, -0.25, -3.0), Vec3::new(3.0, 5.75, 3.0));
    let volumes = vec![LightProbeVolume { spacing: 0.5, ..around }];
    (Paper { blocks, lamps, volumes, ..Default::default() }, looking(Vec3::new(0.0, 2.75, 8.6), Vec3::new(0.0, 2.75, 0.0)))
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn cornell_box_matches_path_tracer() {
    Rig::each(module_path!(), "cornell_box_matches_path_tracer", |rig| {
        let (paper, camera) = cornell();
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let error = compare(&paper, &rig, &stage, "cornell", 1024);
        assert!(error < 0.1, "{error}");
    });
}

/// A room with white, red and blue walls of 20 cm and one window, with the sun and the sky behind it.
fn window_room() -> (Paper, Camera) {
    let mut paper = noon();
    let mut blocks = walls(Vec3::new(-2.5, 0.0, -3.0), Vec3::new(2.5, 2.7, 3.0), 0.2);
    let front = blocks.pop().unwrap();
    blocks[2].color = Vec3::new(0.65, 0.08, 0.06);
    blocks[3].color = Vec3::new(0.08, 0.12, 0.6);
    blocks.extend(pierced(front, [-0.8, 0.9], [0.8, 2.2]));
    blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.2, 60.0), Vec3::splat(0.3)));
    blocks.push(block(Vec3::new(-1.2, 0.0, -1.0), Vec3::new(0.2, 0.75, -0.2), Vec3::new(0.5, 0.35, 0.2)));
    paper.blocks = blocks;
    paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.5), Vec3::new(3.0, 3.2, 3.5))];
    (paper, looking(Vec3::new(1.9, 1.7, 2.6), Vec3::new(-1.0, 0.8, -2.0)))
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn sunlit_window_lights_a_room() {
    Rig::each(module_path!(), "sunlit_window_lights_a_room", |rig| {
        let (paper, camera) = window_room();
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let error = compare(&paper, &rig, &stage, "window", 1024);
        assert!(error < 0.2, "{error}");
    });
}

/// Two chairs of thin laths before a window that reaches down to the floor. Next to a lath the most open way isn't along its normal, and
/// what a place there gets with `probe_open` may not be farther from the paper than without it, or the corners cost the furniture its light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn chairs_beside_a_window_match_path_tracer() {
    Rig::each(module_path!(), "chairs_beside_a_window_match_path_tracer", |rig| chairs_match(&rig, None));
}

/// The same with glass in the window. The probes in the street see the chairs through it, and what they know is far too bright for a room.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn chairs_beside_a_pane_match_path_tracer() {
    let pane = [Vec3::new(0.0, 1.2, 3.1), Vec3::new(1.4, 1.1, 0.005)];
    Rig::each(module_path!(), "chairs_beside_a_pane_match_path_tracer", |rig| chairs_match(&rig, Some(pane)));
}

fn chairs_match(rig: &Rig, pane: Option<[Vec3; 2]>) {
    let wood = Vec3::new(0.42, 0.31, 0.22);
    let mut paper = noon();
    let mut blocks = walls(Vec3::new(-2.5, 0.0, -3.0), Vec3::new(2.5, 2.7, 3.0), 0.2);
    let front = blocks.pop().unwrap();
    blocks.extend(pierced(front, [-1.4, 0.1], [1.4, 2.3]));
    blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.2, 60.0), Vec3::splat(0.3)));
    for at in [Vec3::new(-0.7, 0.0, 1.9), Vec3::new(0.5, 0.0, 1.2)] {
        let mut part = |low: [f32; 3], high: [f32; 3]| blocks.push(block(at + Vec3::from(low), at + Vec3::from(high), wood));
        part([0.0, 0.42, 0.0], [0.45, 0.46, 0.45]);
        part([0.0, 0.9, 0.0], [0.45, 0.98, 0.03]);
        for lath in 0..5 {
            let x = 0.02 + lath as f32 * 0.0925;
            part([x, 0.46, 0.0], [x + 0.04, 0.9, 0.02]);
        }
        for (x, z) in [(0.0, 0.0), (0.41, 0.0), (0.0, 0.41), (0.41, 0.41)] {
            part([x, 0.0, z], [x + 0.04, 0.42, z + 0.04]);
        }
    }
    paper.blocks = blocks;
    paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.5), Vec3::new(3.0, 3.2, 3.5))];
    let camera = looking(Vec3::new(-0.6, 1.35, -0.3), Vec3::new(0.1, 0.6, 1.8));
    let mut errors = vec![];
    for (number, way) in ["", "probe_open=1", "probe_open=2"].into_iter().enumerate() {
        crate::trial::set(way).unwrap();
        let mut stage = paper.stage(rig, camera);
        if let Some(pane) = pane {
            put_pane(&mut stage, pane);
        }
        stage.settle(rig);
        bake(rig, &mut stage);
        let name = if pane.is_some() { "chairs_pane" } else { "chairs" };
        let found = lux(rig, &stage, &format!("{name}_{number}"));
        let size = stage.targets.size;
        let pixels = (1..size[1]).step_by(4).flat_map(|y| (1..size[0]).step_by(4).map(move |x| (y * size[0] + x) as usize));
        let seen = pixels.filter_map(|pixel| paper.seen(&camera, size, pixel).map(|(_, n, b, p)| (b.color == wood, (pixel, p, n))));
        let (chairs, room): (Vec<_>, Vec<_>) = seen.partition(|(is_wood, _)| *is_wood);
        errors.push([chairs, room].map(|places| {
            let places: Vec<_> = places.into_iter().map(|(_, place)| place).collect();
            let (mut off, mut is, mut all) = (0.0, 0.0, 0.0);
            for ((pixel, ..), expected) in places.iter().zip(on_paper(&paper, &places, 256)) {
                off += (found[*pixel] - expected).abs().dot(LUMA);
                is += found[*pixel].dot(LUMA);
                all += expected.dot(LUMA);
            }
            (off / all, is / all, places.len())
        }));
        let [chairs, room] = errors[number];
        println!(
            "{:6} {way:12} the chairs {:.1} % off with {:.3} of their light, {} places; the room {:.1} % off with {:.3} of its light, {} places",
            rig.name,
            chairs.0 * 100.0,
            chairs.1,
            chairs.2,
            room.0 * 100.0,
            room.1,
            room.2
        );
    }
    crate::trial::set("").unwrap();
    assert!(errors[1..].iter().all(|error| error[0].0 < errors[0][0].0 + 0.01 && error[1].0 < errors[0][1].0 + 0.01), "{errors:?}");
}

/// Clear glass, by its middle and half of its size.
fn put_pane(stage: &mut Stage, [middle, half]: [Vec3; 2]) {
    let glass = GpuMaterial {
        base_color: [1.0; 4],
        shader_class: horizon_nanite::gpu::CLASS_GLASS,
        opacity: 0.0,
        roughness: 0.0,
        ior: 1.5,
        ..Default::default()
    };
    let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
    stage.place(cube, middle, Quat::IDENTITY, half, glass);
    stage.world.instances.last_mut().unwrap().flags |= crate::glass::instance_flags([&glass]);
}

/// The light on the places of a room between two corners when there is a pane in its window: the mean as a part of the paper's,
/// and the largest such part.
fn light_beside_pane(rig: &Rig, paper: &Paper, camera: Camera, pane: [Vec3; 2], name: &str, [low, high]: [Vec3; 2]) -> [f32; 2] {
    let mut stage = paper.stage(rig, camera);
    put_pane(&mut stage, pane);
    stage.settle(rig);
    bake(rig, &mut stage);
    let found = lux(rig, &stage, name);
    let mut random = Random(5);
    let (mut is, mut expected, mut count, mut most) = (0.0, 0.0, 0, 0.0f32);
    for pixel in (0..found.len()).step_by(17) {
        let Some((_, n, _, p)) = paper.seen(&camera, stage.targets.size, pixel) else { continue };
        if p.cmplt(low).any() || p.cmpgt(high).any() {
            continue;
        }
        let paper = paper.indirect(p, n, 1024, &mut random).dot(LUMA);
        (is, expected, count) = (is + found[pixel].dot(LUMA), expected + paper, count + 1);
        most = most.max(found[pixel].dot(LUMA) / paper);
    }
    let (is, expected) = (is / count as f32, expected / count as f32);
    println!("{:6} {name}: {is:.0} lux, {expected:.0} on paper, {most:.2} times at most, {count} places", rig.name);
    [is / expected, most]
}

/// A probe in the street sees a shelf under a small window through its pane, and gave it the light of the street, up to seven
/// times what comes in there. Without it the shelf is too dark, because no other probe stands as close to the window.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_window_pane_keeps_the_street_out_of_a_room() {
    Rig::each(module_path!(), "a_window_pane_keeps_the_street_out_of_a_room", |rig| {
        let (mut paper, _) = window_room();
        paper.blocks = walls(Vec3::new(-2.5, 0.0, -3.0), Vec3::new(2.5, 2.7, 3.0), 0.2);
        let front = paper.blocks.pop().unwrap();
        paper.blocks.extend(pierced(front, [-0.2, 1.2], [0.2, 1.6]));
        paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.2, 60.0), Vec3::splat(0.3)));
        paper.blocks.push(block(Vec3::new(-0.6, 1.06, 2.4), Vec3::new(0.6, 1.1, 2.98), WHITE));
        let camera = looking(Vec3::new(-0.5, 2.0, 1.8), Vec3::new(0.0, 1.1, 2.8));
        let pane = [Vec3::new(0.0, 1.4, 3.1), Vec3::new(0.25, 0.25, 0.005)];
        let shelf = [Vec3::new(-0.25, 1.099, 2.65), Vec3::new(0.25, 1.101, 2.95)];
        let [mean, most] = light_beside_pane(&rig, &paper, camera, pane, "pane_shelf", shelf);
        assert!(mean > 0.25 && most < 1.5, "{}: {mean} in the mean, {most} at most", rig.name);
    });
}

/// The back of a curtain has no other light than what the probes in the street know of it through the pane.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_curtain_behind_a_pane_has_the_light_of_the_street() {
    Rig::each(module_path!(), "a_curtain_behind_a_pane_has_the_light_of_the_street", |rig| {
        let (mut paper, _) = window_room();
        paper.blocks.push(block(Vec3::new(0.35, 0.4, 2.8), Vec3::new(1.6, 2.5, 2.84), WHITE));
        let camera = looking(Vec3::new(-0.8, 1.6, 5.5), Vec3::new(0.6, 1.6, 2.84));
        let pane = [Vec3::new(0.0, 1.55, 3.1), Vec3::new(0.85, 0.7, 0.005)];
        let back = [Vec3::new(0.35, 1.0, 2.839), Vec3::new(0.75, 2.1, 2.841)];
        let [mean, _] = light_beside_pane(&rig, &paper, camera, pane, "pane_curtain", back);
        assert!((0.5..1.5).contains(&mean), "{}: {mean}", rig.name);
    });
}

/// A street of 12 m between two rows of houses 15 m high, with the sun across it. A part of the ground and one of the walls
/// are lit, and the rest has only the sky between the roofs and what is sent back.
fn street() -> (Paper, Camera) {
    let to_sun = -Vec3::from(sun_from(52.0, 37.0));
    let mut paper = Paper { sun: Some((to_sun, Vec3::splat(NOON))), sky: Vec3::splat(4_000.0), ..Default::default() };
    let house = Vec3::new(0.55, 0.48, 0.38);
    paper.blocks = vec![
        block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, 0.0, 60.0), Vec3::splat(0.3)),
        block(Vec3::new(-16.0, -0.5, -30.0), Vec3::new(-6.0, 15.0, 30.0), house),
        block(Vec3::new(6.0, -0.5, -30.0), Vec3::new(16.0, 15.0, 30.0), house),
    ];
    // It fades inside of its box, and has to light the ground and the houses in full.
    let along = volume(Vec3::new(-8.5, -2.5, -26.0), Vec3::new(8.5, 16.0, 26.0));
    paper.volumes = vec![LightProbeVolume { spacing: 3.0, blend: 2.0, ..along }];
    (paper, looking(Vec3::new(1.0, 1.7, 14.0), Vec3::new(-0.5, 4.0, -8.0)))
}

/// The shade of a street gets most of its light from the wall and the ground across, which the sun lights. Without that, or
/// with probes too far apart to find it, it would be too dark and too blue.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_street_matches_path_tracer() {
    Rig::each(module_path!(), "a_street_matches_path_tracer", |rig| {
        let (paper, camera) = street();
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let found = lux(&rig, &stage, "street");
        let mut random = Random(5);
        let mut places: std::collections::BTreeMap<&str, (f32, Vec3, Vec3)> = Default::default();
        for pixel in (0..found.len()).step_by(97) {
            let Some((_, n, _, p)) = paper.seen(&camera, stage.targets.size, pixel) else { continue };
            let lit = paper.direct(p + n * 1.0e-3, n).x > 0.0;
            let place = match (n.y > 0.5, lit) {
                (true, true) => "ground in the sun",
                (true, false) => "ground in the shade",
                (false, true) => "wall in the sun",
                (false, false) => "wall in the shade",
            };
            let (count, ours, expected) = places.entry(place).or_default();
            *count += 1.0;
            *ours += found[pixel];
            *expected += paper.indirect(p, n, 512, &mut random);
        }
        for (place, (count, ours, expected)) in &places {
            let lux = ours.dot(LUMA);
            let [off, color] =
                [lux / expected.dot(LUMA), ours.z / ours.x * expected.x / expected.z].map(|part| (part - 1.0) * 100.0);
            println!(
                "{:6} {place}: {:.0} lux at {count} points, {off:+.1} % off, blue over red {color:+.1} %",
                rig.name,
                lux / count
            );
            assert!(off.abs() < 10.0 && color.abs() < 5.0, "{place} is {off} % off and its colour {color} %");
        }
        assert_eq!(places.len(), 4);
    });
}

/// A lamp's shade glows because of the lamp in it, so it lights the room no second time. Without a lamp a glowing surface is a
/// light, and nobody has to say which of the two it is.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_lampshade_lights_a_room_once() {
    Rig::each(module_path!(), "a_lampshade_lights_a_room_once", |rig| {
        let mut found = vec![];
        for (lamp, glow) in [(1.0, 0.0), (1.0, 3_000.0), (0.0, 3_000.0)] {
            let room = walls(Vec3::new(-2.5, 0.0, -2.5), Vec3::new(2.5, 2.7, 2.5), 0.2);
            let mut paper = Paper { blocks: room, ..Default::default() };
            // A shade over the lamp, a hand's breadth away from it.
            let shade = block(Vec3::new(-0.15, 2.1, -0.15), Vec3::new(0.15, 2.15, 0.15), Vec3::splat(0.5));
            paper.blocks.push(Block { glow: Vec3::splat(glow), ..shade });
            paper.lamps.push((Vec3::new(0.0, 2.0, 0.0), Vec3::new(120.0, 100.0, 60.0) * lamp));
            paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.0), Vec3::new(3.0, 3.2, 3.0))];
            let mut stage = paper.stage(&rig, looking(Vec3::new(2.0, 1.6, 2.1), Vec3::new(-1.5, 0.7, -1.8)));
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let all = lux(&rig, &stage, &format!("shade_{lamp}_{glow}"));
            found.push(all.iter().map(|l| l.dot(LUMA)).sum::<f32>() / all.len() as f32);
        }
        let [dark, glowing, alone] = found[..] else { unreachable!() };
        println!(
            "{:6} the lamp gives {dark:.2} lux, with a glowing shade {glowing:.2}, and the shade alone {alone:.2}",
            rig.name
        );
        assert!((glowing / dark - 1.0).abs() < 0.02, "a shade adds {glowing} to {dark}");
        assert!(alone > dark * 0.2, "without a lamp it has to be a light, but gives {alone}");
    });
}

/// Where the probes stand, and their light.
fn found(rig: &Rig, stage: &Stage, field: &Field) -> (Vec<[f32; 4]>, Vec<Vec3>) {
    let count = field.grids.iter().map(Grid::len).sum::<u32>() as usize;
    let mut places: Vec<[f32; 4]> = stage.buffer(rig, &field.places);
    places.truncate(count);
    (places, texels(rig, &field.shown.view))
}
/// Metres between the places of two starts, and how many per cent their light differs by, for 99 of 100 texels and at most.
fn apart([places, old_places]: [&[[f32; 4]]; 2], [light, old_light]: [&[Vec3]; 2]) -> [f32; 3] {
    let far = |(a, b): (&[f32; 4], &[f32; 4])| {
        if a[3] == b[3] { Vec3::from_slice(a).distance(Vec3::from_slice(b)) * a[3] } else { f32::INFINITY }
    };
    let farthest = places.iter().zip(old_places).map(far).fold(0.0, f32::max);
    let most = old_light.iter().map(|l| l.dot(LUMA)).fold(0.0, f32::max);
    let other = |(a, b): (&Vec3, &Vec3)| (*a - *b).abs().dot(LUMA) / (b.dot(LUMA) + most * 1.0e-4);
    let mut others: Vec<_> = light.iter().zip(old_light).map(other).collect();
    others.sort_by(f32::total_cmp);
    let at = |part: usize| others[(others.len() - 1) * part / 1000] * 100.0;
    [farthest, at(990), at(1000)]
}

/// A sheet through the middle of a closed room with a lamp above it, looked at from above and from below. A leaf gets light from
/// both of its sides, and anything else only from the one that is seen.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_leaf_gets_light_from_its_other_side() {
    Rig::each(module_path!(), "a_leaf_gets_light_from_its_other_side", |rig| {
        let mut paper = Paper::default();
        let (low, high) = (Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 3.0, 2.5));
        paper.blocks = walls(low, high, 0.2);
        paper.lamps.push((Vec3::new(1.0, 2.7, 1.0), Vec3::splat(900.0)));
        paper.volumes = vec![volume(low, high)];
        // How bright the sheet is from below, as a part of how bright it is from above. Only the light of the probes.
        let share = |shader_class: u32| {
            let [below, above] = [0.4, 2.6].map(|y| {
                let mut stage = paper.stage(&rig, looking(Vec3::new(-1.0, y, -1.0), Vec3::new(-1.0, 1.5, -1.01)));
                let mut sheet = primitives::plane(6.4, 4);
                sheet.slots[0].raster = horizon_nanite::mesh3d::RasterClass::Masked;
                let sheet = stage.cook(&sheet);
                let material = GpuMaterial {
                    shader_class,
                    flags: horizon_nanite::gpu::MATERIAL_TWO_SIDED,
                    reserved: [1.0, 0.0, 0.0, 0.0],
                    ..painted(Vec3::splat(0.3), Vec3::ZERO)
                };
                stage.place(sheet, Vec3::new(0.0, 1.47, 0.0), Quat::IDENTITY, Vec3::ONE, material);
                stage.settle(&rig);
                bake(&rig, &mut stage);
                let lux = lux(&rig, &stage, &format!("sheet_{shader_class}_{y}"));
                lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32
            });
            println!("{:6} class {shader_class}: {below:.1} lux from below, {above:.1} from above", rig.name);
            below / above
        };
        let [wall, leaf] = [horizon_nanite::gpu::CLASS_STANDARD, horizon_nanite::gpu::CLASS_FOLIAGE].map(share);
        // All that comes through this leaf is as much as it sends back, so both sides get the mean of the two.
        assert!(wall < 0.1 && (0.9..1.1).contains(&leaf), "{wall} for a wall, {leaf} for a leaf");
    });
}

/// The files of a game, in memory.
#[derive(Default)]
struct Files(std::sync::Mutex<std::collections::HashMap<Vec<u8>, Vec<u8>>>);

impl crate::LightStore for Files {
    fn load(&self, name: &[u8]) -> KeptLight {
        self.0.lock().unwrap().get(name).cloned().map_or(KeptLight::Missing, KeptLight::There)
    }
    fn save(&self, name: &[u8], light: Vec<u8>) {
        self.0.lock().unwrap().insert(name.to_vec(), light);
    }
}

/// The same files on a network, for a page that can't save any.
#[derive(Default)]
struct Network {
    files: std::sync::Arc<Files>,
    /// Whether anything has arrived yet, and whether it is only the news that there is nothing.
    arrived: std::sync::atomic::AtomicBool,
    fails: std::sync::atomic::AtomicBool,
}

impl crate::LightStore for Network {
    fn load(&self, name: &[u8]) -> KeptLight {
        use std::sync::atomic::Ordering::Relaxed;
        match self.files.load(name) {
            KeptLight::There(_) if !self.arrived.load(Relaxed) => KeptLight::OnItsWay,
            KeptLight::There(_) if self.fails.load(Relaxed) => KeptLight::Missing,
            answer => answer,
        }
    }
    fn save(&self, _: &[u8], _: Vec<u8>) {
        panic!("nobody keeps it");
    }
    fn saves(&self) -> bool {
        false
    }
}
struct AtOnce;
impl crate::PageJobs for AtOnce {
    fn start(&self, job: Box<dyn FnOnce() + Send>) {
        job();
    }
}

/// A program that ends before the light is finished goes on at the next start, and draws hardly anything twice. In the end the
/// light is that of a program that ran through.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn stopped_light_goes_on_at_the_next_start() {
    const PIECE: u32 = 600;
    Rig::each(module_path!(), "stopped_light_goes_on_at_the_next_start", |rig| {
        let (mut paper, camera) = window_room();
        paper.lamps.push((Vec3::new(1.0, 2.2, 1.0), Vec3::new(900.0, 700.0, 400.0)));
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        // Draws until the light is finished or so many faces are drawn. Gives how many it were.
        let go = |stage: &mut Stage, most: u32| {
            stage.world.views[0].settings.light_probe_faces = 0;
            stage.settle(&rig);
            stage.world.views[0].settings.light_probe_faces = 384;
            let mut faces = 0;
            for _ in 0..5_000 {
                run(&rig, stage, 1);
                faces += stage.passes.gi.counts()[2];
                if faces >= most || stage.passes.gi.probes_left() == 0 {
                    return faces;
                }
            }
            panic!("{} probes are left", stage.passes.gi.probes_left());
        };
        // The last ones have had their second turn a moment ago, and what they show goes over to their light for 20 frames after it.
        let rest = |stage: &mut Stage| {
            // The share of its light is behind the point, whole numbers are probes that show all of it or never count.
            let still = |stage: &Stage| {
                let (places, _) = found(&rig, stage, stage.passes.gi.field.as_ref().unwrap());
                places.iter().filter(|place| place[3].fract() != 0.0).count()
            };
            let before = still(stage);
            run(&rig, stage, 25);
            let after = still(stage);
            println!("{:6} {before} probes still fade in when all are drawn, and {after} after 25 frames", rig.name);
            assert_eq!(after, 0, "probes that never show all of their light");
        };
        let mut whole = paper.stage(&rig, camera);
        let all = go(&mut whole, u32::MAX);
        rest(&mut whole);
        let (old_places, old_light) = found(&rig, &whole, whole.passes.gi.field.as_ref().unwrap());

        let (mut starts, mut sum) = (0, 0);
        let last = loop {
            let mut stage = paper.stage(&rig, camera);
            keep_in(&mut stage, &files);
            stage.passes.gi.piece = PIECE;
            sum += go(&mut stage, PIECE * 5 / 2);
            starts += 1;
            assert!(starts < 100, "{sum} faces were drawn and {all} are enough");
            if stage.passes.gi.probes_left() == 0 {
                rest(&mut stage);
                break stage;
            }
        };
        let (places, light) = found(&rig, &last, last.passes.gi.field.as_ref().unwrap());
        let [farthest, most, worst] = apart([&places, &old_places], [&light, &old_light]);
        println!(
            "{:6} {sum} faces in {starts} starts, {all} in one; places up to {farthest:.6} m apart, light {most:.3} % apart for 99 of 100 texels, {worst:.3} % at most",
            rig.name
        );
        // A probe rests once a round changes less than a hundredth of its light, so neither of them has quite all of it. Held against 24
        // rounds more one start was 1.6 % off and many starts 1.4 %. With walls that give back 0.7 of the light, eight rounds leave 6 % of
        // that, and take a third of the time.
        whole.passes.gi.go_further(8);
        go(&mut whole, u32::MAX);
        rest(&mut whole);
        let (true_places, true_light) = found(&rig, &whole, whole.passes.gi.field.as_ref().unwrap());
        for (what, light) in [("one start", &old_light), ("many starts", &light)] {
            let [_, most, worst] = apart([&true_places, &true_places], [light, &true_light]);
            println!("{:6} light of {what} is {most:.3} % off for 99 of 100 texels, {worst:.3} % at most", rig.name);
            assert!(most < 2.0 && worst < 5.5, "{}: light of {what} stays wrong", rig.name);
        }
        assert!(starts > 3 && farthest == 0.0 && most < 2.0 && worst < 5.5);
        // What was drawn behind the last file is lost, and that is a piece and what a few frames draw.
        assert!(sum <= all + (starts - 1) * (PIECE + 4 * 384), "{sum} faces in {starts} starts, {all} in one");

        let mut stage = paper.stage(&rig, camera);
        keep_in(&mut stage, &files);
        assert_eq!(go(&mut stage, u32::MAX), 0, "finished light is drawn again");
    });
}

/// Somebody plays for a short while at a time, and draws fewer faces than a file waits for. The first program is stopped at once
/// and has written its light because some time had gone by, and the second one ends in order. The third one draws only the rest.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_little_light_is_kept_when_a_program_ends() {
    use std::time::Duration;
    const A_FRAME: u32 = 24;
    Rig::each(module_path!(), "a_little_light_is_kept_when_a_program_ends", |rig| {
        let (mut paper, camera) = window_room();
        paper.lamps.push((Vec3::new(1.0, 2.2, 1.0), Vec3::new(900.0, 700.0, 400.0)));
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        let start = |while_running: Duration| {
            let mut stage = paper.stage(&rig, camera);
            keep_in(&mut stage, &files);
            stage.passes.gi.while_running = while_running;
            stage.world.views[0].settings.light_probe_faces = 0;
            stage.settle(&rig);
            stage
        };
        let go = |stage: &mut Stage, a_frame: u32, most: u32| {
            stage.world.views[0].settings.light_probe_faces = a_frame;
            let mut faces = 0;
            for _ in 0..5_000 {
                run(&rig, stage, 1);
                faces += stage.passes.gi.counts()[2];
                if faces >= most || stage.passes.gi.probes_left() == 0 {
                    break;
                }
            }
            faces
        };
        let long = Duration::from_secs(100_000);
        let mut whole = paper.stage(&rig, camera);
        whole.world.views[0].settings.light_probe_faces = 0;
        whole.settle(&rig);
        let all = go(&mut whole, 384, u32::MAX);
        let mut first = start(Duration::ZERO);
        let mut sum = go(&mut first, A_FRAME, 600);
        drop(first);
        let mut second = start(long);
        sum += go(&mut second, A_FRAME, 600);
        super::save_now(&mut second.passes, &rig.gpu, &second.world);
        assert!(!second.passes.gi.has_unsaved(), "some of it isn't written");
        drop(second);
        let mut third = start(long);
        sum += go(&mut third, 384, u32::MAX);
        println!("{:6} {sum} faces in three starts, {all} in one", rig.name);
        assert!(all > 2_400 && third.passes.gi.probes_left() == 0, "{all}");
        // The first one loses what a few frames draw, and the second one a probe that isn't through. While probes have no light
        // yet four times as many faces are drawn.
        assert!(sum <= all + 6 * 4 * A_FRAME + 6, "{sum} faces in three starts, {all} in one");
    });
}

/// A small room with a lamp, and a door that slides aside for the noon outside.
struct DoorRoom {
    paper: Paper,
    door: usize,
    shut: f32,
}

impl DoorRoom {
    /// How far to the side the door is when it is open. At 0 the room is shut.
    const OPEN: f32 = 1.4;

    fn new() -> Self {
        let (low, high) = (Vec3::new(-1.6, 0.0, -1.5), Vec3::new(1.6, 2.4, 1.5));
        let mut paper = noon();
        paper.blocks = walls(low, high, 0.25);
        let front = paper.blocks.pop().unwrap();
        paper.blocks.extend(pierced(front, [-0.5, 0.0], [0.5, 2.1]));
        paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.25, 60.0), WHITE));
        paper.blocks.push(block(Vec3::new(-0.5, 0.0, 1.6), Vec3::new(0.5, 2.1, 1.7), WHITE));
        paper.lamps = vec![(Vec3::new(-1.0, 2.0, -0.9), Vec3::new(120.0, 90.0, 50.0))];
        // Few probes, as each of them is drawn some 25 times until a white room is dark.
        paper.volumes = vec![LightProbeVolume { spacing: 1.4, ..volume(low - 0.5, high + Vec3::new(0.5, 0.7, 0.5)) }];
        let door = paper.blocks.len() - 1;
        Self { shut: paper.blocks[door].center.x, door, paper }
    }

    fn start(&mut self, rig: &Rig, aside: f32, files: &std::sync::Arc<dyn crate::LightStore>) -> Stage {
        self.paper.blocks[self.door].center.x = self.shut + aside;
        let mut stage = self.paper.stage(rig, looking(Vec3::new(1.2, 1.6, 1.1), Vec3::new(-1.2, 0.5, -1.2)));
        keep_in(&mut stage, files);
        stage
    }

    /// The door moves with as few faces a frame as a game has, or the test would take a minute for it.
    fn slide(&self, rig: &Rig, stage: &mut Stage, way: f32, frames: usize) {
        let usual = std::mem::replace(&mut stage.world.views[0].settings.light_probe_faces, 24);
        for _ in 0..frames {
            stage.world.instances[self.door].world[0][3] += way / frames as f32;
            stage.world.moved = vec![self.door as u32..self.door as u32 + 1];
            run(rig, stage, 1);
        }
        stage.world.moved.clear();
        stage.world.views[0].settings.light_probe_faces = usual;
    }
}

fn mean_of(lux: &[Vec3]) -> f32 {
    lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32
}

/// The daylight in a room as a part of the light of its lamp. With other shares no probe is drawn, so the same light is looked at twice.
fn daylight_beside_the_lamp(rig: &Rig, stage: &mut Stage, name: &str) -> f32 {
    let all = mean_of(&lux(rig, stage, name));
    let usual = std::mem::replace(&mut stage.world.shares, LightShares { sun: [0.0; 3], sky: [0.0; 3], lamps: 1.0 });
    run(rig, stage, 2);
    let lamp = mean_of(&lux(rig, stage, &format!("{name}_lamp")));
    stage.world.shares = usual;
    run(rig, stage, 2);
    assert_eq!(stage.passes.gi.probes_left(), 0, "a cloud has probes drawn");
    println!("{:6} {name}: {all:.2} lux in the mean, {lamp:.2} of them from the lamp", rig.name);
    all / lamp - 1.0
}

/// What happens to the door, and when.
struct DoorMoves {
    /// Where it is when the first game begins and where it is in the end.
    from: f32,
    to: f32,
    /// Frames in which it goes there, or 0 if somebody moves it between two starts. The probes leave alone what moves for more than 120.
    frames: usize,
    /// Faces after which it moves, all of them if there is nothing here.
    after: Option<u32>,
    /// Whether the program ends with the door a tenth ahead of its end.
    ends: bool,
}

/// Somebody closes or opens a door and may leave the program, sometimes while the door still turns. The next start goes on from the file and
/// has to find the light that it would find without one, whatever the door has done since.
fn light_follows_a_door(name: &str, DoorMoves { from, to, frames, after, ends }: DoorMoves) {
    Rig::each(module_path!(), name, |rig| {
        let mut room = DoorRoom::new();
        let new_files = || -> std::sync::Arc<dyn crate::LightStore> { std::sync::Arc::new(Files::default()) };
        let files = new_files();
        let mut stage = room.start(&rig, from, &files);
        match after {
            None => bake(&rig, &mut stage),
            Some(faces) => {
                let mut drawn = 0;
                while drawn < faces {
                    run(&rig, &mut stage, 1);
                    drawn += stage.passes.gi.counts()[2];
                }
            }
        }
        if frames > 0 {
            room.slide(&rig, &mut stage, (to - from) * if ends { 0.9 } else { 1.0 }, frames);
        }
        if !ends {
            bake(&rig, &mut stage);
        }
        super::save_now(&mut stage.passes, &rig.gpu, &stage.world);
        let check = |stage: &mut Stage, when: &str, wanted: &Option<Vec<Vec3>>| {
            let name = format!("{name}_{when}");
            let Some(wanted) = wanted else {
                let left = daylight_beside_the_lamp(&rig, stage, &name);
                assert!(left.abs() < 0.02, "{when}: {:.2} % of the lamp's light is daylight behind a shut door", left * 100.0);
                return;
            };
            let is = lux(&rig, stage, &name);
            let mean = mean_of(wanted);
            let off = is.iter().zip(wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA)).sum::<f32>() / wanted.len() as f32 / mean;
            let most = is.iter().zip(wanted).map(|(a, b)| a.dot(LUMA) / (b.dot(LUMA) + mean * 0.05)).fold(0.0, f32::max);
            println!("{:6} {name}: {:.2} % off in the mean of {mean:.1} lux, a pixel at most {most:.2} times as bright", rig.name, off * 100.0);
            assert!(off < 0.02 && most < 1.25, "{when}: {off} {most}");
        };
        // Behind a shut door all daylight is too much. For an open one the light has to be found once more, without any file.
        let wanted = (to > 0.0).then(|| {
            let mut fresh = room.start(&rig, to, &new_files());
            bake(&rig, &mut fresh);
            lux(&rig, &fresh, &format!("{name}_fresh"))
        });
        if !ends {
            check(&mut stage, "in the same game", &wanted);
        }
        let mut next = room.start(&rig, to, &files);
        run(&rig, &mut next, 60);
        bake(&rig, &mut next);
        check(&mut next, "at the next start", &wanted);
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_shut_between_two_starts_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 0, after: None, ends: true };
    light_follows_a_door("a_door_shut_between_two_starts_keeps_the_day_out", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_opened_between_two_starts_lets_the_day_in() {
    let moves = DoorMoves { from: 0.0, to: DoorRoom::OPEN, frames: 0, after: None, ends: true };
    light_follows_a_door("a_door_opened_between_two_starts_lets_the_day_in", moves);
}

/// Probes that may see the door are in doubt until it has rested for a while. Those in the room took the light of the ones on the roof then,
/// and nobody looked at them again after that.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_shuts_in_a_game_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 60, after: None, ends: false };
    light_follows_a_door("a_door_that_shuts_in_a_game_keeps_the_day_out", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_opens_in_a_game_lets_the_day_in() {
    let moves = DoorMoves { from: 0.0, to: DoorRoom::OPEN, frames: 60, after: None, ends: false };
    light_follows_a_door("a_door_that_opens_in_a_game_lets_the_day_in", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_shuts_while_the_program_ends_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 60, after: None, ends: true };
    light_follows_a_door("a_door_that_shuts_while_the_program_ends_keeps_the_day_out", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_opens_while_the_program_ends_lets_the_day_in() {
    let moves = DoorMoves { from: 0.0, to: DoorRoom::OPEN, frames: 60, after: None, ends: true };
    light_follows_a_door("a_door_that_opens_while_the_program_ends_lets_the_day_in", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_shuts_slowly_while_the_program_ends_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 130, after: None, ends: true };
    light_follows_a_door("a_door_that_shuts_slowly_while_the_program_ends_keeps_the_day_out", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_shut_between_two_starts_with_half_of_the_light_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 0, after: Some(600), ends: true };
    light_follows_a_door("a_door_shut_between_two_starts_with_half_of_the_light_keeps_the_day_out", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_opened_between_two_starts_with_half_of_the_light_lets_the_day_in() {
    let moves = DoorMoves { from: 0.0, to: DoorRoom::OPEN, frames: 0, after: Some(600), ends: true };
    light_follows_a_door("a_door_opened_between_two_starts_with_half_of_the_light_lets_the_day_in", moves);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_door_that_shuts_with_half_of_the_light_keeps_the_day_out() {
    let moves = DoorMoves { from: DoorRoom::OPEN, to: 0.0, frames: 60, after: Some(600), ends: true };
    light_follows_a_door("a_door_that_shuts_with_half_of_the_light_keeps_the_day_out", moves);
}

/// Probes are drawn with submissions of their own, also beside a frame that the GPU refuses and whose shadows are then missing. What they
/// find there is never kept. When frames come through again they get their light as if nothing had been.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_beside_a_refused_frame_is_not_kept() {
    Rig::each(module_path!(), "light_beside_a_refused_frame_is_not_kept", |rig| {
        let (paper, camera) = window_room();
        let kept = std::sync::Arc::new(Files::default());
        let files: std::sync::Arc<dyn crate::LightStore> = kept.clone();
        let mut stage = paper.stage(&rig, camera);
        keep_in(&mut stage, &files);
        stage.world.views[0].settings.light_probe_faces = 0;
        stage.settle(&rig);
        stage.world.views[0].settings.light_probe_faces = 96;
        run(&rig, &mut stage, 30);
        assert!(stage.passes.gi.has_unsaved(), "no probe was drawn");
        kept.0.lock().unwrap().clear();
        stage.passes.begin_again();
        super::save_now(&mut stage.passes, &rig.gpu, &stage.world);
        assert!(kept.0.lock().unwrap().is_empty(), "the light of a refused frame was kept");

        stage.world.views[0].settings.light_probe_faces = 384;
        let frames = (0..5_000).take_while(|_| {
            run(&rig, &mut stage, 1);
            stage.passes.gi.probes_left() > 0
        });
        println!("{:6} {} frames until the light is there", rig.name, frames.count());
        run(&rig, &mut stage, 10);
        assert!(stage.passes.gi.probes_left() == 0 && !kept.0.lock().unwrap().is_empty(), "the light doesn't begin again");
    });
}

/// A lamp goes to another place and back. In the frame in which it comes back some probes are drawn, and in the next one there is
/// the file for it. Nothing is left to be written then, and what changes later is drawn.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_from_a_file_leaves_nothing_to_write() {
    Rig::each(module_path!(), "light_from_a_file_leaves_nothing_to_write", |rig| {
        let (mut paper, camera) = window_room();
        paper.lamps.push((Vec3::new(1.0, 2.2, 1.0), Vec3::new(900.0, 700.0, 400.0)));
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        let mut stage = paper.stage(&rig, camera);
        keep_in(&mut stage, &files);
        // As after a second of drawing, with any light that isn't written.
        stage.passes.gi.while_running = std::time::Duration::ZERO;
        stage.settle(&rig);
        stage.world.views[0].settings.light_probe_faces = 384;
        let go = |stage: &mut Stage, x: f32| {
            stage.world.lights[0].position[0] = x;
            run(&rig, stage, 1);
            let first = stage.passes.gi.counts()[2];
            for frame in 1..5_000 {
                if stage.passes.gi.probes_left() == 0 && !stage.passes.gi.has_unsaved() {
                    return [first, frame];
                }
                run(&rig, stage, 1);
            }
            panic!("{} probes are left, light to write: {}", stage.passes.gi.probes_left(), stage.passes.gi.has_unsaved());
        };
        let there = go(&mut stage, 1.0);
        let away = go(&mut stage, -1.0);
        let [first, back] = go(&mut stage, 1.0);
        let other = go(&mut stage, 0.0);
        println!("{:6} faces of the first frame and frames: {there:?}, {away:?}, back {:?}, other {other:?}", rig.name, [first, back]);
        assert!(first > 0, "nothing was drawn before the file came, so this tells nothing");
        assert!(back < 60 && other[1] > back, "{back} {other:?}");
    });
}

/// A page gets the finished light a while after it has begun to draw. It draws no probes until then, and none after it. If the
/// light has changed meanwhile or nothing comes, it makes the light itself.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_on_its_way_is_waited_for() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::Relaxed;
    Rig::each(module_path!(), "light_on_its_way_is_waited_for", |rig| {
        let (low, high) = (Vec3::new(-2.5, 0.0, -2.0), Vec3::new(2.5, 2.6, 2.0));
        let mut paper = Paper { blocks: walls(low, high, 0.2), volumes: vec![volume(low, high)], ..Default::default() };
        paper.lamps.push((Vec3::new(0.5, 2.0, 0.5), Vec3::new(900.0, 700.0, 400.0)));
        let camera = looking(Vec3::new(1.5, 1.5, 1.5), Vec3::new(-2.0, 0.6, -1.5));
        let start = |store: Arc<dyn crate::LightStore>| {
            let mut stage = paper.stage(&rig, camera);
            keep_in(&mut stage, &store);
            stage.passes.gi.piece = 600;
            stage.world.views[0].settings.light_probe_faces = 0;
            stage.settle(&rig);
            stage.world.views[0].settings.light_probe_faces = 384;
            stage
        };
        // Draws until no probe is left or for so many frames. Gives the faces.
        let go = |stage: &mut Stage, frames: u32| {
            let mut faces = 0;
            for _ in 0..frames {
                run(&rig, stage, 1);
                faces += stage.passes.gi.counts()[2];
                if stage.passes.gi.probes_left() == 0 {
                    break;
                }
            }
            faces
        };
        let light = |stage: &Stage| found(&rig, stage, stage.passes.gi.field.as_ref().unwrap());

        let files = Arc::new(Files::default());
        let mut published = start(files.clone());
        // The lamp is a flame, which flickers for the publisher as well. So no probe keeps its light as that of a fixed lamp.
        let color = published.world.lights[0].color;
        let mut all = 0;
        for frame in 0..5_000 {
            published.world.lights[0].color = color.map(|c| c * if frame % 2 == 0 { 1.1 } else { 1.0 });
            all += go(&mut published, 1);
            if published.passes.gi.probes_left() == 0 {
                break;
            }
        }
        published.world.lights[0].color = color;
        // The first light of a probe takes 20 frames to come in.
        run(&rig, &mut published, 30);
        // The light, and the list of the lamps it was found with.
        assert!(all > 0 && files.0.lock().unwrap().len() == 2);
        let network = || Arc::new(Network { files: files.clone(), ..Default::default() });

        let net = network();
        let mut page = start(net.clone());
        assert_eq!(go(&mut page, 40), 0, "probes are drawn for nothing");
        assert!(page.passes.gi.probes_left() > 0, "the page says that its light is finished");
        net.arrived.store(true, Relaxed);
        assert_eq!(go(&mut page, 5_000), 0, "finished light is drawn again");
        assert!(page.passes.gi.probes_left() == 0 && light(&page) == light(&published));

        // A flame burns there, and it is never as bright as it was for the publisher.
        let net = network();
        let mut page = start(net.clone());
        page.world.lights[0].color = page.world.lights[0].color.map(|c| c * 1.2);
        assert_eq!(go(&mut page, 5), 0, "probes are drawn although the list of the lamps is on its way");
        net.arrived.store(true, Relaxed);
        let mut flame = 0;
        for frame in 0..60 {
            let strength = if frame % 2 == 0 { 1.2 } else { 1.1 };
            page.world.lights[0].color = published.world.lights[0].color.map(|c| c * strength);
            flame += go(&mut page, 1);
        }
        assert!(flame == 0 && light(&page) == light(&published), "{flame} faces beside a flame");

        // Another light while the file is still on its way. It arrives, and is of no use any more.
        let net = network();
        let mut page = start(net.clone());
        go(&mut page, 5);
        page.world.lights[0].color = [100.0, 200.0, 900.0];
        go(&mut page, 1);
        net.arrived.store(true, Relaxed);
        let other = go(&mut page, 5_000);
        let blue = |stage: &Stage| light(stage).1.iter().map(|l| l.z - l.x).sum::<f32>();
        assert!(other > 0 && page.passes.gi.probes_left() == 0 && blue(&page) > 0.0 && blue(&published) < 0.0);

        let net = network();
        net.fails.store(true, Relaxed);
        let mut page = start(net.clone());
        assert_eq!(go(&mut page, 5), 0);
        net.arrived.store(true, Relaxed);
        let alone = go(&mut page, 5_000);
        println!("{:6} {all} faces for the file, {other} for another light, {alone} without a file", rig.name);
        assert!(alone == all && page.passes.gi.probes_left() == 0, "{alone} faces, and the publisher drew {all}");
    });
}

/// A flame changes in every frame. The light of the probes gets finished all the same, and the next start finds it. A lamp that is
/// turned down for good is another light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_flame_lets_the_probes_rest() {
    Rig::each(module_path!(), "a_flame_lets_the_probes_rest", |rig| {
        let (low, high) = (Vec3::new(-2.5, 0.0, -2.0), Vec3::new(2.5, 2.6, 2.0));
        let mut paper = Paper { blocks: walls(low, high, 0.2), volumes: vec![volume(low, high)], ..Default::default() };
        paper.lamps.push((Vec3::new(0.5, 2.0, 0.5), Vec3::new(900.0, 700.0, 400.0)));
        let camera = looking(Vec3::new(1.5, 1.5, 1.5), Vec3::new(-2.0, 0.6, -1.5));
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        // Draws until no probe is left, with a flame or without. Gives the faces.
        let go = |stage: &mut Stage, flame: bool| {
            let lamp = stage.world.lights[0];
            let mut faces = 0;
            for frame in 0..1_000 {
                run(&rig, stage, 1);
                faces += stage.passes.gi.counts()[2];
                if frame > 60 && stage.passes.gi.probes_left() == 0 {
                    stage.world.lights[0] = lamp;
                    return faces;
                }
                if flame {
                    let wave = (frame as f32 * 0.7).sin();
                    stage.world.lights[0].color = lamp.color.map(|c| c * (1.0 + 0.25 * wave));
                    stage.world.lights[0].position[0] = lamp.position[0] + 0.05 * wave;
                }
            }
            panic!("{} probes are left", stage.passes.gi.probes_left());
        };
        let start = || {
            let mut stage = paper.stage(&rig, camera);
            keep_in(&mut stage, &files);
            stage.world.views[0].settings.light_probe_faces = 0;
            stage.settle(&rig);
            stage.world.views[0].settings.light_probe_faces = 384;
            stage
        };
        let mut stage = start();
        let first = go(&mut stage, true);
        assert!(first > 0);
        assert_eq!(go(&mut stage, true), 0, "the flame has probes drawn again");
        assert_eq!(go(&mut start(), true), 0, "finished light is drawn again");
        stage.world.lights[0].color = stage.world.lights[0].color.map(|c| c * 0.7);
        let down = go(&mut stage, false);
        println!("{:6} {first} faces beside a flame, {down} for a lamp that was turned down", rig.name);
        assert!(down > 0);
    });
}

/// With pixels that take turns the light of a picture at rest is the same, and while the camera moves nobody sees who had no turn.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn pixels_that_take_turns_have_the_light_of_their_places() {
    use crate::trial::{SHARE, SHARE_PART};
    Rig::each(module_path!(), "pixels_that_take_turns_have_the_light_of_their_places", |rig| {
        let (paper, camera) = window_room();
        let mut stage = paper.stage(&rig, camera);
        bake(&rig, &mut stage);
        // A step to the side and a turn of the head, frame after frame. Gives the last picture.
        let walk = |stage: &mut Stage, frames: u32| {
            for frame in 0..=frames {
                let view = &mut stage.world.views[0];
                view.previous = view.camera;
                view.camera = Camera {
                    position: camera.position + Vec3::X * 0.02 * frame as f32,
                    rotation: Quat::from_rotation_y(0.006 * frame as f32) * camera.rotation,
                    ..camera
                };
                run(&rig, stage, 1);
            }
            lux(&rig, stage, &format!("turns_{frames}_{}_{}", SHARE.get(), SHARE_PART.get()))
        };
        for frames in [0, 40] {
            SHARE.set(0.0);
            let all = walk(&mut stage, frames);
            let mean = all.iter().map(|l| l.dot(LUMA)).sum::<f32>() / all.len() as f32;
            for part in [2.0, 4.0] {
                (SHARE.set(1.0), SHARE_PART.set(part));
                if frames == 0 {
                    run(&rig, &mut stage, 20);
                }
                let turns = walk(&mut stage, frames);
                let mut others: Vec<_> =
                    all.iter().zip(&turns).map(|(a, b)| (*a - *b).abs().dot(LUMA) / (a.dot(LUMA) + mean * 0.1)).collect();
                others.sort_by(f32::total_cmp);
                let [most, whole] = [others[others.len() * 99 / 100], others.iter().sum::<f32>() / others.len() as f32];
                println!("{:6} {frames} frames, one of {part}: {:.2} % off for 99 of 100 pixels, {:.2} % in the mean", rig.name, most * 100.0, whole * 100.0);
                let allowed = if frames == 0 { [0.02, 0.005] } else { [0.12, 0.02] };
                assert!(most < allowed[0] && whole < allowed[1], "{most} {whole}");
            }
            (SHARE.set(SHARE.usual), SHARE_PART.set(SHARE_PART.usual));
        }
        // It stops after its walk, and then each pixel goes on in its own place.
        let mut stop = |share: f32| {
            SHARE.set(share);
            walk(&mut stage, 13);
            let view = &mut stage.world.views[0];
            view.previous = view.camera;
            run(&rig, &mut stage, 11);
            lux(&rig, &stage, &format!("turns_stop_{share}"))
        };
        let [all, turns] = [0.0, 1.0].map(&mut stop);
        SHARE.set(SHARE.usual);
        assert!(stage.passes.gi.settled.is_made(), "all probes have light, so pixels ask with the shorter shader");
        let off: Vec<_> = all.iter().zip(&turns).map(|(a, b)| (*a - *b).abs().dot(LUMA)).collect();
        let whole = off.iter().sum::<f32>() / all.iter().map(|l| l.dot(LUMA)).sum::<f32>();
        println!("{:6} {:.2} % off in the mean after a stop", rig.name, whole * 100.0);
        assert!(whole < 0.005);
    });
}

/// How a pixel reads what lies beside it changes nothing in the light, at rest and with a camera that moves. What lies beside it only
/// decides when the pixel asks, so a wrong neighbour changes little. That the test sees such a thing it shows with pixels at edges
/// that ask in every second frame.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn pixels_that_take_turns_find_the_same_however_they_read() {
    use crate::trial::{SHARE_EDGES, TURN_READS};
    // Two steps of a number with 16 bits. A driver may round the same sums in another way in each shader.
    const ROUNDED: f32 = 0.002;
    Rig::each(module_path!(), "pixels_that_take_turns_find_the_same_however_they_read", |rig| {
        let (paper, camera) = window_room();
        // After each start the light of the probes is a little different, so all ways are drawn with the same. The way a pixel asks
        // in comes from GTAO, whose noise is another one in each frame.
        let mut stage = paper.stage(&rig, camera);
        stage.world.views[0].settings.gtao = false;
        bake(&rig, &mut stage);
        let mut draw = |reads: f32, edges: f32| {
            (TURN_READS.set(reads), SHARE_EDGES.set(edges));
            let view = &mut stage.world.views[0];
            (view.camera, view.previous) = (camera, camera);
            let step = |stage: &mut Stage| {
                run(&rig, stage, 1);
                assert_eq!(stage.passes.gi.counts()[2], 0, "a probe was drawn, so the light isn't the same for all");
            };
            // Until no light of the last way is left, and then until the same pixels have their turn as in the others.
            (0..16).for_each(|_| step(&mut stage));
            while !stage.frame.is_multiple_of(32) {
                step(&mut stage);
            }
            let mut found = vec![];
            for frame in 0..24 {
                let view = &mut stage.world.views[0];
                view.previous = view.camera;
                view.camera.position = camera.position + Vec3::X * 0.02 * frame.min(16) as f32;
                step(&mut stage);
                if frame % 4 == 3 {
                    found.push(lux(&rig, &stage, &format!("turn_reads_{reads}_{edges}_{frame}")));
                }
            }
            found
        };
        let usual = SHARE_EDGES.usual;
        let wanted = draw(0.0, usual);
        let others = [("the same again", 0.0, usual), ("four at once", 1.0, usual), ("shared memory", 2.0, usual), ("edges by turns", 0.0, 2.0)];
        let off = others.map(|(way, reads, edges)| {
            let found = draw(reads, edges);
            let apart = |(found, wanted): (&Vec<Vec3>, &Vec<Vec3>)| {
                let off: Vec<_> = found.iter().zip(wanted).map(|(a, b)| a.distance(*b) / b.length().max(1e-6)).collect();
                let most = off.iter().copied().fold(0.0, f32::max) * 100.0;
                let [all, more] = [0.0, ROUNDED].map(|least| off.iter().filter(|off| off.is_nan() || **off > least).count() as f32);
                [all, more, most]
            };
            let pictures: Vec<_> = found.iter().zip(&wanted).map(apart).collect();
            println!("{:6} {way}: pixels that differ, those by more than rounding, and % at most, for each picture {pictures:?}", rig.name);
            pictures.iter().map(|picture| picture[1]).sum::<f32>()
        });
        (TURN_READS.set(TURN_READS.usual), SHARE_EDGES.set(usual));
        assert_eq!(off[..3], [0.0; 3], "{}: pixels with another light than with the usual way", rig.name);
        assert!(off[3] > 0.0, "{}: the test doesn't see when pixels at edges ask", rig.name);
    });
}

/// A player chooses a quality with light probes in a scene that had none. The shade keeps the light of the sky until all probes
/// have theirs, and is never black. In a scene that begins it keeps that light until the first of them have some.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn shade_is_never_black_when_probes_are_turned_on() {
    Rig::each(module_path!(), "shade_is_never_black_when_probes_are_turned_on", |rig| {
        let (paper, camera) = street();
        let start = |gi: GiMode| {
            let mut stage = paper.stage(&rig, camera);
            let settings = &mut stage.world.views[0].settings;
            (settings.gi, settings.light_probe_faces, settings.taa, settings.auto_exposure) = (gi, 6, false, false);
            stage
        };
        // The darkest tenth of the picture is the shade.
        let shade = |stage: &Stage| {
            let mut all: Vec<f32> = texels(&rig, &stage.targets.hdr.view).iter().map(|l| l.dot(LUMA)).collect();
            all.sort_by(f32::total_cmp);
            let tenth = all.len() / 10;
            all[..tenth].iter().sum::<f32>() / tenth as f32
        };
        let darkest = |stage: &mut Stage, frames: u32| {
            let one = |_| {
                run(&rig, stage, 1);
                shade(stage)
            };
            (0..frames).map(one).fold(f32::INFINITY, f32::min)
        };
        let mut stage = start(GiMode::Sky);
        run(&rig, &mut stage, 10);
        let before = shade(&stage);
        stage.world.views[0].settings.gi = GiMode::Probes;
        let least = darkest(&mut stage, 60);
        bake(&rig, &mut stage);
        let least = least.min(darkest(&mut stage, 60));
        let after = shade(&stage);
        println!("{:6} the shade has {before:.3} without probes, {after:.3} with them, and {least:.3} at least on the way", rig.name);
        assert!(least > before.min(after) * 0.9, "{least}");

        let least = darkest(&mut start(GiMode::Probes), 30);
        println!("{:6} a scene that begins has {least:.3} at least", rig.name);
        assert!(least > before.min(after) * 0.5, "{least}");
    });
}

/// How a long street begins. In an editor it has no cover, and in a game the cover comes off far too early, as on a slow computer. Nothing may
/// be black. Each case is a test of its own, so that they can run beside each other.
///
/// With `kept` the game goes on from what an editor had found around a camera at the other end, and the probes around its own camera are the
/// next ones that get light.
fn a_street_begins(test: &str, cover: usize, moves: bool, kept: bool) {
    Rig::each(module_path!(), test, |rig| {
        let (mut paper, _) = street();
        let ends = [-22.0, 22.0].map(Vec3::splat).map(|v| v * Vec3::X);
        paper.blocks = vec![block(Vec3::new(-24.0, -1.0, -5.0), Vec3::new(24.0, 0.0, 5.0), WHITE)];
        // It keeps the sun off what the cameras look at.
        paper.blocks.extend([-1.0f32, 1.0].map(|side| block(Vec3::new(-24.0, 0.0, side * 4.5 - 0.5), Vec3::new(24.0, 6.0, side * 4.5 + 0.5), WHITE)));
        paper.blocks.push(block(Vec3::new(14.0, 0.1, -1.0), Vec3::new(16.0, 1.6, 1.0), WHITE));
        let lift = paper.blocks.len() as u32 - 1;
        paper.volumes = vec![LightProbeVolume { spacing: 1.5, ..volume(Vec3::new(-24.0, -0.5, -4.5), Vec3::new(24.0, 6.0, 4.5)) }];
        let at = |end: Vec3| looking(end + Vec3::Y * 1.7, Vec3::Y * 1.5);
        let shade = |stage: &Stage| {
            let mut all: Vec<f32> = texels(&rig, &stage.targets.hdr.view).iter().map(|l| l.dot(LUMA)).collect();
            all.sort_by(f32::total_cmp);
            let tenth = all.len() / 10;
            all[..tenth].iter().sum::<f32>() / tenth as f32
        };
        let files: std::sync::Arc<dyn crate::LightStore> = std::sync::Arc::new(Files::default());
        let start = |end: Vec3| {
            let mut stage = paper.stage(&rig, at(end));
            keep_in(&mut stage, &files);
            let settings = &mut stage.world.views[0].settings;
            (settings.light_probe_faces, settings.taa, settings.auto_exposure) = (6, false, false);
            stage
        };
        let mut begun = 0;
        if kept {
            let mut first = start(ends[0]);
            for _ in 0..2_000 {
                run(&rig, &mut first, 1);
                if first.passes.gi.has_first_light() {
                    break;
                }
            }
            begun = first.passes.gi.probes_dark();
            super::save_now(&mut first.passes, &rig.gpu, &first.world);
            assert!(begun > 0, "the editor was through with all of it");
        }
        let mut stage = start(ends[1]);
        stage.world.views[0].covered = cover > 0;
        // The first frames have neither walls nor shadows.
        run(&rig, &mut stage, cover.max(3));
        let light = stage.passes.gi.has_first_light();
        stage.world.views[0].covered = false;
        let mut least = (f32::INFINITY, 0);
        let mut frames = 0;
        let height = stage.world.instances[lift as usize].world[1][3];
        while frames < 6_000 && stage.passes.gi.is_starting() {
            if moves {
                stage.world.instances[lift as usize].world[1][3] = height + 2.0 - 2.0 * (frames as f32 * 0.03).cos();
                stage.world.moved = vec![lift..lift + 1];
                stage.world.epoch += 1;
            }
            run(&rig, &mut stage, 1);
            stage.world.moved.clear();
            frames += 1;
            // The light of a probe comes in over 20 frames and a pixel asks for it every 8, so after the first ones no dark moment is
            // over sooner than that. Reading an image back takes longer than drawing it.
            if frames > 120 && frames % 8 != 0 {
                continue;
            }
            let now = shade(&stage);
            if now < least.0 {
                least = (now, frames);
            }
        }
        assert!(!stage.passes.gi.is_starting(), "{} are dark after {frames} frames", stage.passes.gi.probes_dark());
        // Once the lift stands still all that see it are drawn once more.
        stage.world.views[0].settings.light_probe_faces = 384;
        run(&rig, &mut stage, 100);
        bake(&rig, &mut stage);
        let after = shade(&stage);
        println!(
            "{:6} {begun} dark at first, the shade has {after:.3} in the end and at least {:.3}, in frame {} of {frames}",
            rig.name, least.0, least.1
        );
        assert!(!light && frames > 60, "the cover was there until the first light, so this tells nothing");
        // Its light may be half of what it gets in the end, as if there were no probes, but no less.
        assert!(least.0 > after * 0.5, "{least:?} of {after}");
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_has_no_light_yet_is_not_black_without_a_cover() {
    a_street_begins("what_has_no_light_yet_is_not_black_without_a_cover", 0, false, false);
}

/// The lift never rests, and all probes get light all the same.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_has_no_light_yet_is_not_black_beside_a_lift() {
    a_street_begins("what_has_no_light_yet_is_not_black_beside_a_lift", 0, true, false);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_has_no_light_yet_is_not_black_in_a_game() {
    a_street_begins("what_has_no_light_yet_is_not_black_in_a_game", 12, false, false);
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_has_no_light_yet_is_not_black_with_light_from_an_editor() {
    a_street_begins("what_has_no_light_yet_is_not_black_with_light_from_an_editor", 12, false, true);
}

/// How bright each pixel of the picture was at most while probes were dark, as an eye sees it, with all that is mirrored. The light
/// of the probes alone doesn't tell that. With it the frame, and how many probes were dark in it.
#[derive(Default)]
struct Seen(Vec<(f32, u32, u32)>);

impl Seen {
    fn look(&mut self, rig: &Rig, stage: &Stage, frame: u32, dark: u32) {
        let now = texels(rig, &stage.targets.hdr.view);
        self.0.resize(now.len(), (0.0, 0, 0));
        for (most, now) in self.0.iter_mut().zip(now) {
            let now = now.dot(LUMA);
            if now > most.0 {
                *most = (now, frame, dark);
            }
        }
    }

    /// How much brighter a pixel was than it ever is once all probes have their light, at most and as a part of `by_day`. What the
    /// sun sends through a corner of the picture's coarse shadows is there in the end too, so it doesn't count, but it is printed.
    fn above_the_end(&self, rig: &Rig, stage: &mut Stage, by_day: f32) -> f32 {
        // The last light comes in over 30 frames, and a pixel goes on with older light for 8.
        run(rig, stage, 60);
        // What the sun gets through to may still change a little, so the end is the brightest of some frames too.
        let mut end = Self::default();
        for frame in 0..32 {
            run(rig, stage, 1);
            end.look(rig, stage, frame, 0);
        }
        let end: Vec<f32> = end.0.iter().map(|(most, ..)| *most).collect();
        let width = stage.world.views[0].extent[0] as usize;
        let place = |pixel: usize| [pixel % width, pixel / width];
        let above = |pixel: &usize| self.0[*pixel].0 - end[*pixel];
        let worst = (0..end.len()).max_by(|a, b| above(a).total_cmp(&above(b))).unwrap();
        let brightest = (0..end.len()).max_by(|a, b| end[*a].total_cmp(&end[*b])).unwrap();
        let (most, frame, dark) = self.0[worst];
        let share = above(&worst) / by_day;
        println!(
            "{:6} {:.2} % of what is seen by day too much at most, at {:?} in frame {frame} with {dark} dark: {most:.1} cd/m², and {:.1} in \
             the end. The brightest in the end is {:?} with {:.1}, {:.2} % of it by day",
            rig.name,
            share * 100.0,
            place(worst),
            end[worst],
            place(brightest),
            end[brightest],
            end[brightest] / by_day * 100.0
        );
        share
    }
}

/// What is seen in the mean while a closed room that has just begun is still as bright as if it had no probes.
fn seen_as_by_day(rig: &Rig, stage: &mut Stage) -> f32 {
    let settings = &mut stage.world.views[0].settings;
    (settings.taa, settings.auto_exposure) = (false, false);
    // The first frames have neither walls nor shadows.
    run(rig, stage, 6);
    assert!(!stage.passes.gi.has_first_light(), "the probes have light already, so nothing is as by day");
    let seen = texels(rig, &stage.targets.hdr.view);
    seen.iter().map(|l| l.dot(LUMA)).sum::<f32>() / seen.len() as f32
}
/// An eye in a dark room is used to the dark, so the part of that which still counts as nothing is small.
const HARDLY_LIT: f32 = 0.005;

/// A long hall without a window. The probes around the camera are dark, and nobody tells those at the far end. They would keep the
/// light of the sky, and the far wall would shine.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_far_end_of_a_closed_hall_does_not_shine() {
    Rig::each(module_path!(), "the_far_end_of_a_closed_hall_does_not_shine", |rig| {
        let mut paper = noon();
        let (low, high) = (Vec3::new(-24.0, 0.0, -2.5), Vec3::new(24.0, 3.0, 2.5));
        paper.blocks = walls(low, high, 0.3);
        paper.volumes = vec![LightProbeVolume { spacing: 1.5, ..volume(low - 0.5, high + 0.5) }];
        let mut stage = paper.stage(&rig, looking(Vec3::new(-22.0, 1.7, 0.0), Vec3::new(24.0, 1.5, 0.0)));
        // As many as a game draws.
        stage.world.views[0].settings.light_probe_faces = 6;
        let by_day = seen_as_by_day(&rig, &mut stage);
        let (mut frames, mut lit, mut seen, mut worst, mut shown) = (0, 0, 0, (0.0f32, 0), Seen::default());
        while frames < 6_000 && (lit == 0 || stage.passes.gi.probes_dark() > 0) {
            run(&rig, &mut stage, 1);
            frames += 1;
            lit += u32::from(stage.passes.gi.has_first_light());
            // By then the volume has come in over 30 frames, and no pixel goes on with light from before that, which may be 8 old.
            if lit > 40 && stage.passes.gi.probes_dark() > 0 {
                let now = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
                let most = now.iter().map(|l| l.dot(LUMA)).fold(0.0, f32::max);
                seen += 1;
                worst = if most > worst.0 { (most, frames) } else { worst };
                shown.look(&rig, &stage, frames, stage.passes.gi.probes_dark());
            }
        }
        println!("{:6} at most {:.1} lux in frame {} of {frames}, {seen} of them looked at", rig.name, worst.0, worst.1);
        assert!(seen > 20, "the hall was lit before anybody could look, so this tells nothing");
        let shown = shown.above_the_end(&rig, &mut stage, by_day);
        assert!(shown < HARDLY_LIT, "{shown}");
        assert!(worst.0 < 5_000.0 * PI * 0.02, "{worst:?}");
    });
}

/// A closed hall as people build them, seen from its end at the size of a game, with all light there. What the sun sends past an edge
/// for good shows here, and in no test that holds pictures of the same hall against each other.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_finished_hall_is_dark() {
    Rig::each(module_path!(), "a_finished_hall_is_dark", |rig| {
        let size = [1280, 720];
        let mut leaks = vec![];
        // High beside the hall, low beside it, and low along it onto the far wall.
        for [height, turn] in [[50.0, 30.0], [20.0, 0.0], [20.0, 90.0], [20.0, 270.0]] {
            let mut paper = noon();
            paper.sun = Some((-Vec3::from(sun_from(height, turn)), Vec3::splat(NOON)));
            let (low, high) = (Vec3::new(-20.0, 0.0, -2.5), Vec3::new(20.0, 3.0, 2.5));
            paper.blocks = walls(low, high, 0.2);
            paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), WHITE));
            paper.volumes = vec![LightProbeVolume { spacing: 1.5, ..volume(low - 0.5, high + 0.5) }];
            let camera = looking(Vec3::new(-19.0, 1.7, 0.0), Vec3::new(20.0, 1.5, 0.0));
            let mut stage = paper.stage_of(&rig, camera, size);
            let settings = &mut stage.world.views[0].settings;
            (settings.taa, settings.auto_exposure) = (false, false);
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let seen = texels(&rig, &stage.targets.hdr.view);
            let name = format!("hall_{height}_{turn}");
            picture(&format!("{name}_{}", rig.name), size, &seen);
            // Beside white walls that see nothing but the sky.
            let by_day = paper.sky.x * WHITE.x;
            let share = |pixel: usize| seen[pixel].dot(LUMA) / by_day;
            let bright: Vec<_> = (0..seen.len()).filter(|pixel| share(*pixel) > HARDLY_LIT).collect();
            let away = |pixel: usize| paper.seen(&camera, size, pixel).map_or(f32::INFINITY, |(t, ..)| t);
            let worst = (0..seen.len()).max_by(|a, b| share(*a).total_cmp(&share(*b))).unwrap();
            println!(
                "{:6} {name}: {:.2} % of a day at most, at {:?} and {:.1} m away. {} pixels are too bright, from {:.1} m on",
                rig.name,
                share(worst) * 100.0,
                [worst % size[0] as usize, worst / size[0] as usize],
                away(worst),
                bright.len(),
                bright.iter().map(|pixel| away(*pixel)).fold(f32::INFINITY, f32::min)
            );
            if !bright.is_empty() {
                leaks.push(name);
            }
        }
        assert!(leaks.is_empty(), "{leaks:?}");
    });
}

/// The camera turns until the far end of the hall has left the picture. What keeps the sun out at the edges is what the picture shows
/// of the walls, and at its sides they go out of it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_finished_hall_stays_dark_while_the_camera_turns() {
    Rig::each(module_path!(), "a_finished_hall_stays_dark_while_the_camera_turns", |rig| {
        let size = [1280, 720];
        let mut leaks = vec![];
        for [height, turn] in [[50.0, 30.0], [20.0, 0.0]] {
            let mut paper = noon();
            paper.sun = Some((-Vec3::from(sun_from(height, turn)), Vec3::splat(NOON)));
            let (low, high) = (Vec3::new(-20.0, 0.0, -2.5), Vec3::new(20.0, 3.0, 2.5));
            paper.blocks = walls(low, high, 0.2);
            paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), WHITE));
            paper.volumes = vec![LightProbeVolume { spacing: 1.5, ..volume(low - 0.5, high + 0.5) }];
            let eye = Vec3::new(-19.0, 1.7, 0.0);
            let camera = |step: u32| {
                let (side, ahead) = (step as f32 * 3.0).to_radians().sin_cos();
                // Up and down a little too, so that the floor and the ceiling leave the picture as well.
                looking(eye, eye + Vec3::new(ahead, (step as f32 * 0.7).sin() * 0.5, side))
            };
            let mut stage = paper.stage_of(&rig, camera(0), size);
            let settings = &mut stage.world.views[0].settings;
            (settings.taa, settings.auto_exposure) = (false, false);
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let by_day = paper.sky.x * WHITE.x;
            for step in 0..24 {
                turn_to(&rig, &mut stage, camera(step));
                let seen = texels(&rig, &stage.targets.hdr.view);
                let bright: Vec<_> = (0..seen.len()).filter(|pixel| seen[*pixel].dot(LUMA) > by_day * HARDLY_LIT).collect();
                let Some(worst) = bright.iter().copied().max_by(|a, b| seen[*a].dot(LUMA).total_cmp(&seen[*b].dot(LUMA))) else { continue };
                println!(
                    "{:6} sun {height} {turn}, turned by {}: {} pixels are too bright, the worst at {:?} with {:.2} % of a day",
                    rig.name,
                    step * 3,
                    bright.len(),
                    [worst % size[0] as usize, worst / size[0] as usize],
                    seen[worst].dot(LUMA) / by_day * 100.0
                );
                picture(&format!("hall_turn_{height}_{turn}_{}_{}", step * 3, rig.name), size, &seen);
                leaks.push((height, turn, step * 3));
            }
        }
        assert!(leaks.is_empty(), "{leaks:?}");
    });
}

/// The next pictures are from here, and the last of them has all of its shadows.
fn turn_to(rig: &Rig, stage: &mut Stage, camera: Camera) {
    let view = &mut stage.world.views[0];
    (view.camera, view.previous) = (camera, camera);
    run(rig, stage, 20);
}

/// Railings, walls that end, and leaves in low sun on open ground, near and far. What stands before a place that is lit is no wall of a room, so the
/// ground has to look as it does when nobody asks what is in front, and the same from wherever the camera looks. It turns, and then
/// it walks sideways past a post and the railings, which changes what hides what.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_sun_behind_a_railing_does_not_depend_on_the_view() {
    Rig::each(module_path!(), "the_sun_behind_a_railing_does_not_depend_on_the_view", |rig| {
        const STEPS: u32 = 20;
        let size = [1280, 720];
        let mut paper = noon();
        let post = block(Vec3::new(0.3, 0.0, -2.1), Vec3::new(0.4, 1.5, -2.0), WHITE);
        // They end in the open, one of them seen along its side, and the ground goes on behind.
        let wall = |low: Vec3, high: Vec3| block(low, high, WHITE);
        let ends = [
            wall(Vec3::new(-1.4, 0.0, -9.0), Vec3::new(-1.2, 1.2, -6.0)),
            wall(Vec3::new(2.5, 0.0, -20.0), Vec3::new(6.0, 1.2, -19.8)),
        ];
        paper.sun = Some((-Vec3::from(sun_from(25.0, 40.0)), Vec3::splat(NOON)));
        paper.blocks = vec![block(Vec3::new(-80.0, -1.0, -80.0), Vec3::new(80.0, 0.0, 80.0), WHITE), post];
        paper.blocks.extend(ends);
        for z in [-4.0f32, -14.0, -34.0] {
            let wide = z * -0.5;
            for post in 0..=(wide * 8.0) as u32 {
                let x = post as f32 * 0.25 - wide;
                paper.blocks.push(block(Vec3::new(x, 0.0, z), Vec3::new(x + 0.06, 1.0, z + 0.06), WHITE));
            }
            paper.blocks.push(block(Vec3::new(-wide, 1.0, z - 0.02), Vec3::new(wide + 0.06, 1.06, z + 0.08), WHITE));
        }
        let camera = |step: u32| {
            if step >= STEPS {
                // 30 cm to the side with each picture.
                let eye = Vec3::new((step - STEPS) as f32 * 0.3 - 2.85, 1.7, 0.0);
                return looking(eye, eye + Vec3::new(0.0, -0.12, -1.0));
            }
            let eye = Vec3::new(0.0, 1.7, 0.0);
            let (side, ahead) = ((step as f32 - 10.0) * 4.0).to_radians().sin_cos();
            looking(eye, eye + Vec3::new(side, -0.12, -ahead))
        };
        let shoot = |way: &str| {
            crate::trial::set(way).unwrap();
            let mut stage = paper.stage_of(&rig, camera(0), size);
            let settings = &mut stage.world.views[0].settings;
            (settings.taa, settings.auto_exposure, settings.gi) = (false, false, GiMode::Sky);
            let mut leaf = primitives::plane(0.12, 1);
            leaf.slots[0].raster = horizon_nanite::mesh3d::RasterClass::Masked;
            let leaf = stage.cook(&leaf);
            let green = GpuMaterial {
                shader_class: CLASS_FOLIAGE,
                flags: MATERIAL_TWO_SIDED,
                reserved: [0.5, 0.0, 0.0, 0.0],
                ..painted(Vec3::new(0.2, 0.5, 0.1), Vec3::ZERO)
            };
            // Three plants, whose lowest leaves lie nearly on the ground.
            let spread = |i: u32, by: f32| (i as f32 * by).fract();
            for i in 0..240 {
                let root = [Vec3::new(1.5, 0.0, -5.5), Vec3::new(-2.0, 0.0, -11.0), Vec3::new(3.0, 0.0, -24.0)][i as usize % 3];
                let at = root + Vec3::new(spread(i, 0.819) - 0.5, spread(i, 0.671) * 0.8 + 0.03, spread(i, 0.549) - 0.5);
                let turn = Quat::from_rotation_y(spread(i, 0.41) * 6.0) * Quat::from_rotation_x(spread(i, 0.77) * 2.0 - 1.0);
                stage.place(leaf, at, turn, Vec3::ONE, green);
            }
            stage.settle(&rig);
            let pictures = (0..STEPS * 2).map(|step| {
                turn_to(&rig, &mut stage, camera(step));
                texels(&rig, &stage.targets.hdr.view).into_iter().map(|l| l.dot(LUMA)).collect::<Vec<f32>>()
            });
            pictures.collect::<Vec<_>>()
        };
        let old = shoot("behind_walls=0");
        let new = shoot("");
        crate::trial::set("").unwrap();

        let mut sorted = old[0].clone();
        sorted.sort_by(f32::total_cmp);
        let lit = sorted[sorted.len() * 9 / 10];
        let much = 0.05 * lit;
        let aspect = size[0] as f32 / size[1] as f32;
        // The pixel that shows a place in a picture.
        let shown = |step: usize, place: Vec3| {
            let camera = camera(step as u32);
            let clip = crate::view::view_projection(&camera, aspect, glam::Vec2::ZERO) * (place - camera.position).extend(1.0);
            let at = (clip.truncate().truncate() / clip.w * glam::Vec2::new(0.5, -0.5) + 0.5) * glam::Vec2::new(size[0] as f32, size[1] as f32);
            let inside = clip.w > 0.0 && at.min_element() >= 0.0 && at.x < size[0] as f32 && at.y < size[1] as f32;
            inside.then(|| at.y as usize * size[0] as usize + at.x as usize)
        };
        let mut faults = vec![];
        for (what, steps) in [("turning", 0..STEPS as usize), ("walking", STEPS as usize..STEPS as usize * 2)] {
            let (mut most, mut total) = (0, 0.0f32);
            for step in steps.clone() {
                let (old, new) = (&old[step], &new[step]);
                let other = old.iter().zip(new).filter(|(a, b)| (**a - **b).abs() > much).count();
                let less = old.iter().zip(new).map(|(a, b)| a - b).sum::<f32>() / old.len() as f32 / lit;
                if other > most {
                    println!("{:6} {what}, picture {step}: {other} pixels are others, all together {:.4} % darker", rig.name, less * 100.0);
                    for (way, seen) in [("old", old), ("new", new)] {
                        let seen: Vec<_> = seen.iter().map(|l| Vec3::splat(*l)).collect();
                        picture(&format!("railing_{what}_{way}_{}", rig.name), size, &seen);
                    }
                }
                (most, total) = (most.max(other), total.max(less));
            }

            // The same places on the ground from one picture to the next, as far as both show them.
            let (mut changes, mut places, mut turning) = ([0.0f64; 2], 0, 0);
            for i in 0..40_000u32 {
                let (a, b) = ((i % 200) as f32 / 199.0, (i / 200) as f32 / 199.0);
                let away = 2.5 + 40.0 * b * b;
                let place = Vec3::new((a - 0.5) * 1.6 * away, 0.0, -away);
                // What the repair takes from this place, from all sides.
                let mut taken = (f32::INFINITY, f32::NEG_INFINITY);
                let mut before: Option<[f32; 2]> = None;
                for step in steps.clone() {
                    let now = shown(step, place).map(|pixel| [old[step][pixel], new[step][pixel]]);
                    if let Some([old, new]) = now {
                        taken = (taken.0.min(old - new), taken.1.max(old - new));
                    }
                    if let (Some(now), Some(before)) = (now, before) {
                        (0..2).for_each(|way| changes[way] += f64::from((now[way] - before[way]).abs() / lit));
                    }
                    before = now;
                }
                places += u32::from(taken.0 <= taken.1);
                turning += u32::from(taken.1 - taken.0 > much);
            }
            println!(
                "{:6} {what}: at most {most} pixels of {} are others and {:.4} % darker. {turning} of {places} places change with the view \
                 by what is taken from them, changes in all {:.1} without the repair and {:.1} with it",
                rig.name,
                old[0].len(),
                total * 100.0,
                changes[0],
                changes[1]
            );
            assert!(places > 20_000, "{places} places are seen while {what}, so this tells nothing");
            if most > old[0].len() / 1_000 || turning > places / 1_000 || changes[1] > changes[0] * 1.01 {
                faults.push((what, most, turning, changes));
            }
        }
        assert!(faults.is_empty(), "{faults:?}");
    });
}

/// A closed room whose first probes along the walls stand inside of them, in a volume that reaches far out of the house. Probes
/// outside seem to see those in the corners, and the corners would shine until they have light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_corners_of_a_closed_room_do_not_shine() {
    Rig::each(module_path!(), "the_corners_of_a_closed_room_do_not_shine", |rig| {
        let mut paper = noon();
        let (low, high) = (Vec3::new(-3.9, 0.0, -3.9), Vec3::new(3.9, 3.0, 3.9));
        paper.blocks = walls(low, high, 0.6);
        paper.blocks.push(block(Vec3::new(-15.0, -1.0, -15.0), Vec3::new(15.0, -0.6, 15.0), WHITE));
        paper.volumes = vec![LightProbeVolume { spacing: 1.0, ..volume(Vec3::new(-6.0, -1.0, -6.0), Vec3::new(6.0, 4.0, 6.0)) }];
        let mut stage = paper.stage(&rig, looking(Vec3::new(0.0, 1.6, 3.4), Vec3::new(0.0, 1.5, -3.9)));
        // As many as a game draws.
        stage.world.views[0].settings.light_probe_faces = 6;
        let by_day = seen_as_by_day(&rig, &mut stage);
        let (mut frames, mut lit, mut seen, mut worst, mut shown) = (0, 0, 0, (0.0f32, 0, 0), Seen::default());
        while frames < 6_000 && (lit == 0 || stage.passes.gi.probes_dark() > 0) {
            run(&rig, &mut stage, 1);
            frames += 1;
            lit += u32::from(stage.passes.gi.has_first_light());
            let dark = stage.passes.gi.probes_dark();
            // By then the first light of the first group has come in.
            if lit > 40 && dark > 0 {
                let now = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
                let most = now.iter().map(|l| l.dot(LUMA)).fold(0.0, f32::max);
                seen += 1;
                worst = if most > worst.0 { (most, frames, dark) } else { worst };
                shown.look(&rig, &stage, frames, dark);
            }
        }
        println!("{:6} at most {:.1} lux in frame {} of {frames} with {} dark, {seen} of them looked at", rig.name, worst.0, worst.1, worst.2);
        assert!(seen > 20, "the room was lit before anybody could look, so this tells nothing");
        let shown = shown.above_the_end(&rig, &mut stage, by_day);
        assert!(shown < HARDLY_LIT, "{shown}");
        assert!(worst.0 < 5_000.0 * PI * 0.02, "{worst:?}");
    });
}

/// What a frame of [`starts_with_a_bar`] shows: the probes without light, the mean light, the most of a pixel, and how many
/// pixels have more than a hundredth of the daylight outside.
struct Shown {
    dark: u32,
    mean: Vec3,
    most: f32,
    bright: usize,
}

/// A closed room in bright daylight with a bar near its far wall, and which of the things the bar is. Its probes stand at odd metres.
fn room_with_a_bar(rig: &Rig, lamp: Option<(Vec3, Vec3)>) -> (Stage, usize) {
    let mut paper = noon();
    paper.lamps.extend(lamp);
    paper.blocks = walls(Vec3::new(-3.9, 0.0, -3.9), Vec3::new(3.9, 3.0, 3.9), 0.6);
    paper.blocks.push(block(Vec3::new(-15.0, -1.0, -15.0), Vec3::new(15.0, -0.6, 15.0), WHITE));
    paper.volumes = vec![LightProbeVolume { spacing: 2.0, ..volume(Vec3::new(-5.0, -0.5, -5.0), Vec3::new(5.0, 3.5, 5.0)) }];
    paper.blocks.push(block(Vec3::new(-2.2, 1.0, -3.2), Vec3::new(-1.8, 2.0, -2.8), WHITE));
    let stage = paper.stage(rig, looking(Vec3::new(0.0, 1.6, 3.4), Vec3::new(0.0, 1.5, -3.9)));
    let bar = stage.world.instances.len() - 1;
    (stage, bar)
}

/// A closed room in bright daylight, in which a bar begins to move to and fro as soon as the cover comes off. That is early, as on a slow
/// computer, when only the first few probes have light. Gives every eighth frame after that.
fn starts_with_a_bar(rig: &Rig, lamp: Option<(Vec3, Vec3)>, name: &str) -> (Stage, Vec<Shown>) {
    let daylight = NOON * noon().sun.unwrap().0.y + 5_000.0 * PI;
    let (mut stage, bar) = room_with_a_bar(rig, lamp);
    // As many as a game draws.
    stage.world.views[0].settings.light_probe_faces = 6;
    stage.world.views[0].covered = true;
    let mut hidden = 0;
    while hidden < 900 && stage.passes.gi.field.as_ref().is_none_or(|field| field.most[1] == 0.0) {
        run(rig, &mut stage, 1);
        hidden += 1;
    }
    let dark = stage.passes.gi.probes_dark();
    assert!(dark > 50, "only {dark} probes are dark, so this tells nothing");
    stage.world.views[0].covered = false;
    let mut seen = vec![];
    for frame in 0..=480 {
        stage.world.instances[bar].world[0][3] = (frame as f32 / 60.0).sin() * 3.0 - 0.5;
        stage.world.moved = vec![bar as u32..bar as u32 + 1];
        stage.world.epoch += 1;
        run(rig, &mut stage, 1);
        if frame % 8 == 0 {
            let now = texels(rig, &stage.targets.indirect[stage.targets.indirect_now]);
            let most = now.iter().map(|lux| lux.dot(LUMA)).fold(0.0, f32::max);
            let mean = now.iter().sum::<Vec3>() / now.len() as f32;
            let bright = now.iter().filter(|lux| lux.dot(LUMA) > daylight * 0.01).count();
            let (dark, [is, high]) = (stage.passes.gi.probes_dark(), [mean.dot(LUMA), most].map(|lux| lux / daylight));
            println!("{:6} {name} {frame}: {dark} dark, {is:.6} of the daylight in the mean, {high:.4} at most, {bright} pixels", rig.name);
            seen.push(Shown { dark, mean, most, bright });
        }
        if frame % 40 == 0 {
            lux(rig, &stage, &format!("{name}_{frame}"));
        }
    }
    stage.world.moved.clear();
    println!("{:6} covered for {hidden} frames, {dark} probes dark then", rig.name);
    (stage, seen)
}

/// The probes that may see a thing that moves are in doubt, some of those on the roof among them, and none of the daylight may get into the
/// room with their light. The probes in the room would see it at its walls and keep it for good.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_closed_room_in_which_something_moves_stays_dark() {
    Rig::each(module_path!(), "a_closed_room_in_which_something_moves_stays_dark", |rig| {
        let (_, seen) = starts_with_a_bar(&rig, None, "dark_room");
        let daylight = NOON * noon().sun.unwrap().0.y + 5_000.0 * PI;
        // The mean light, the most of a pixel, and the pixels with more than a hundredth of the daylight.
        let most_of = |waits: bool| {
            seen.iter().filter(|shown| (shown.dark > 0) == waits).fold((0.0f32, 0.0f32, 0), |(mean, most, bright), shown| {
                (mean.max(shown.mean.dot(LUMA) / daylight), most.max(shown.most / daylight), bright.max(shown.bright))
            })
        };
        let [first, later] = [true, false].map(most_of);
        println!("{:6} {first:?} while probes have no light, {later:?} after that", rig.name);
        assert!(first.0 < 1.0e-5 && first.1 < 1.0e-4, "{first:?}");
        // Close to a wall the bar hides places from the probes of the room, and in releases 15 and 16 those on the roof gave them daylight, up
        // to half of it and in 1,400 pixels.
        assert!(later.0 < 1.0e-5 && later.1 < 1.0e-4 && later.2 == 0, "{later:?}");
    });
}

/// The same room with a warm lamp. It begins hardly darker than it will be and never brighter, and in the colour of the lamp. One probe on the
/// roof that is thought to see the camera has a thousand times the light of those in the room, and with its colour the walls were grey.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_closed_room_with_a_lamp_starts_in_its_color() {
    Rig::each(module_path!(), "a_closed_room_with_a_lamp_starts_in_its_color", |rig| {
        let lamp = (Vec3::new(1.5, 2.4, -1.0), Vec3::new(900.0, 420.0, 130.0));
        let (mut stage, seen) = starts_with_a_bar(&rig, Some(lamp), "lamp_room");
        stage.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut stage);
        let end = texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]);
        lux(&rig, &stage, "lamp_room_end");
        let end = end.iter().sum::<Vec3>() / end.len() as f32;
        let shares = |lux: Vec3| lux / lux.element_sum();
        // The least and the most of the light that the room has in the end, and how far its colour is from the one then.
        let range_of = |waits: bool| {
            seen.iter().filter(|shown| (shown.dark > 0) == waits).fold((f32::INFINITY, 0.0f32, 0.0f32), |(least, most, apart), shown| {
                let is = shown.mean.dot(LUMA) / end.dot(LUMA);
                (least.min(is), most.max(is), apart.max((shares(shown.mean) - shares(end)).abs().max_element()))
            })
        };
        let [first, later] = [true, false].map(range_of);
        println!("{:6} {first:.2?} of {:.0} lux while probes have no light, {later:.2?} after that", rig.name, end.dot(LUMA));
        assert!(first.0 > 0.25 && first.1 < 1.2 && first.2 < 0.1, "{first:?}");
        assert!(later.0 > 0.8 && later.1 < 1.2 && later.2 < 0.02, "{later:?}");
    });
}

/// A chest that never stands still shakes in the place of a probe while a lamp gets darker, so the probe is drawn from inside of it and
/// switched off. The chest is so large that the probe can't step aside. The probes don't hear of such a thing, so nobody would ever look at
/// that place again. The probe has to be back a few frames after the chest has gone, and some seconds later the room has to look as if
/// the chest had never been there.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_probe_comes_back_when_the_thing_in_its_place_has_gone() {
    Rig::each(module_path!(), "a_probe_comes_back_when_the_thing_in_its_place_has_gone", |rig| {
        let lamp = (Vec3::new(1.5, 2.4, -1.0), Vec3::new(900.0, 420.0, 130.0));
        let (mut stage, chest) = room_with_a_bar(&rig, Some(lamp));
        let place = Vec3::new(-1.0, 1.5, -3.0);
        // Where no probe is it stands high above the house.
        let (here, away) = (place.y, 40.0);
        for axis in 0..3 {
            stage.world.instances[chest].world[axis][axis] = 0.95;
            stage.world.instances[chest].world[axis][3] = place[axis];
        }
        stage.world.instances[chest].world[1][3] = away;
        stage.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut stage);
        let mut frames = 0;
        let mut shake = |stage: &mut Stage, height: f32| {
            frames += 1;
            stage.world.instances[chest].world[1][3] = height + (frames % 3) as f32 * 0.01;
            stage.world.moved = vec![chest as u32..chest as u32 + 1];
            stage.world.epoch += 1;
            run(&rig, stage, 1);
        };
        let probe = stage.passes.gi.field.as_ref().unwrap().grids[0].nearest(place).unwrap() as usize;
        let lit = |stage: &Stage| stage.passes.gi.work.as_ref().unwrap().give_light();
        // Until they hear of it no longer.
        stage.world.views[0].settings.light_probe_faces = 48;
        let mut above = 0;
        while above < 400 && (above < 140 || stage.passes.gi.probes_left() > 0) {
            shake(&mut stage, away);
            above += 1;
        }
        assert!(above < 400, "a chest that shakes above the house keeps the probes busy");
        let all = lit(&stage);
        assert!(all[probe], "the probe has no light although nothing stands in its place");
        stage.world.lights[0].color = stage.world.lights[0].color.map(|c| c * 0.4);
        let mut inside = 0;
        while inside < 400 && (inside < 20 || stage.passes.gi.probes_left() > 0) {
            shake(&mut stage, here);
            inside += 1;
        }
        lux(&rig, &stage, "chest_inside");
        assert!(inside < 400, "a chest that shakes in the place of a probe keeps the probes busy");
        assert!(!lit(&stage)[probe], "the chest didn't switch the probe off, so this tells nothing");
        let mut back = 0;
        while back < 200 && !lit(&stage)[probe] {
            shake(&mut stage, away);
            back += 1;
        }
        lux(&rig, &stage, "chest_gone");
        // Four seconds.
        (back..240).for_each(|_| shake(&mut stage, away));
        let (seen, others) = (lux(&rig, &stage, "chest_gone_later"), lit(&stage));
        // Another start with the darker lamp, and with the chest above the house from the beginning.
        let lights = stage.world.lights.clone();
        let (mut fresh, _) = room_with_a_bar(&rig, Some(lamp));
        fresh.world.instances[chest] = stage.world.instances[chest];
        fresh.world.lights = lights;
        fresh.world.views[0].settings.light_probe_faces = 384;
        bake(&rig, &mut fresh);
        let end = lux(&rig, &fresh, "chest_never_there");
        let light: f32 = end.iter().map(|l| l.dot(LUMA)).sum();
        let error = seen.iter().zip(&end).map(|(a, b)| (*a - *b).abs().dot(LUMA)).sum::<f32>() / light;
        println!("{:6} off after {inside} frames, back after {back}, {:.2} % off the light of a new start after four seconds", rig.name, error * 100.0);
        assert!(back <= 40, "the probe was off for {back} frames after the chest had gone");
        assert_eq!(others, all, "others are lit than before the chest came");
        assert!(error < 0.03, "{:.2} % off the light of a new start", error * 100.0);
    });
}

/// Two rooms with a volume and a lamp in each. Whatever is done to one of them, nothing is drawn again in the other one, neither
/// now nor at the next start.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn each_volume_keeps_its_own_light() {
    Rig::each(module_path!(), "each_volume_keeps_its_own_light", |rig| {
        let mut paper = Paper::default();
        for (entity, x) in [(1, -12.0), (2, 12.0)] {
            let (low, high) = (Vec3::new(x - 2.5, 0.0, -2.0), Vec3::new(x + 2.5, 2.6, 2.0));
            paper.blocks.extend(walls(low, high, 0.2));
            paper.lamps.push((Vec3::new(x + 0.5, 2.0, 0.5), Vec3::new(900.0, 700.0, 400.0)));
            paper.volumes.push(LightProbeVolume { entity, ..volume(low, high) });
        }
        let camera = looking(Vec3::new(-10.5, 1.5, 1.5), Vec3::new(-14.0, 0.6, -1.5));
        let kept = std::sync::Arc::new(Files::default());
        let files: std::sync::Arc<dyn crate::LightStore> = kept.clone();
        let start = |paper: &Paper, change: &dyn Fn(&mut Stage)| {
            let mut stage = paper.stage(&rig, camera);
            stage.world.lights.iter_mut().for_each(|light| light.range = 8.0);
            change(&mut stage);
            keep_in(&mut stage, &files);
            stage.world.views[0].settings.light_probe_faces = 0;
            stage.settle(&rig);
            stage.world.views[0].settings.light_probe_faces = 384;
            stage
        };
        // Draws all that is left to do. Gives how many faces that were, and how many probes had something to do at once.
        let go = |stage: &mut Stage| {
            let (mut faces, mut most) = (0, 0);
            for _ in 0..5_000 {
                run(&rig, stage, 1);
                stage.world.moved.clear();
                let [_, left, drawn, _] = stage.passes.gi.counts();
                (faces, most) = (faces + drawn, most.max(left));
                if stage.passes.gi.probes_left() == 0 {
                    // The light of the last ones comes in over 20 frames, and their places say how far it is.
                    run(&rig, stage, 30);
                    return (faces, most);
                }
            }
            panic!("{} probes are left", stage.passes.gi.probes_left());
        };
        // The places of a volume's probes, and their light with the number that each has in the volume.
        let light = |stage: &Stage, volume: usize| {
            let field = stage.passes.gi.field.as_ref().unwrap();
            let own = field.grids[volume].first..field.grids[volume].first + field.grids[volume].len();
            let (places, light) = found(&rig, stage, field);
            let row = COLUMNS * TILE;
            let probe = |at: usize| (at as u32 / row / TILE) * COLUMNS + at as u32 % row / TILE;
            let light = light.into_iter().enumerate().map(|(at, l)| (probe(at), l));
            let light: Vec<_> = light.filter(|(at, _)| own.contains(at)).map(|(at, l)| (at - own.start, l)).collect();
            (places[own.start as usize..own.end as usize].to_vec(), light)
        };
        let count = |stage: &Stage| stage.passes.gi.field.as_ref().unwrap().grids.iter().map(Grid::len).collect::<Vec<_>>();
        // Without the lists of lamps, which have files of their own.
        let files_now = || kept.0.lock().unwrap().values().filter(|file| file.starts_with(b"HLIGHT")).count();
        // Probes of a volume that stand outside of its room, where they had to go to get out of the wall. Nobody knows that the
        // walls of the other room end the light of its lamp, so they are drawn again with it.
        let outside = |stage: &Stage, volume: usize| {
            let field = stage.passes.gi.field.as_ref().unwrap();
            let grid = &field.grids[volume];
            let (at, half) = (grid.volume.position, grid.volume.half_extent + 0.1);
            let places: Vec<[f32; 4]> = stage.buffer(&rig, &field.places);
            let is_out = |index: &u32| {
                let moved = places[*index as usize];
                moved[3] > 0.0 && (grid.home(*index) + Vec3::from_slice(&moved) - at).abs().cmpgt(half).any()
            };
            (grid.first..grid.first + grid.len()).filter(is_out).map(|index| index - grid.first).collect::<Vec<_>>()
        };

        let mut stage = start(&paper, &|_| ());
        let (all, _) = go(&mut stage);
        let [mut left, right] = [0, 1].map(|at| light(&stage, at));
        assert_eq!(files_now(), 2);

        // A lamp in the left room.
        stage.world.lights[0].position[0] -= 1.0;
        let (lamp, most) = go(&mut stage);
        println!("{:6} {all} faces for both rooms, {lamp} for a lamp in one of them, {most} probes at once", rig.name);
        let out = outside(&stage, 1).len() as u32;
        assert!(lamp > 0 && most <= count(&stage)[0] + out, "{most} probes, {out} of the other room are outside");
        assert!(light(&stage, 1) == right && light(&stage, 0) != left);
        assert_eq!(files_now(), 3);

        // The volume in the right room.
        let left_moved = light(&stage, 0);
        let finer = |stage: &mut Stage| stage.world.light_probes[1].spacing = 0.7;
        finer(&mut stage);
        let (volume, most) = go(&mut stage);
        println!("{:6} {volume} faces for another volume in the other one, {most} probes at once", rig.name);
        let out = outside(&stage, 0).len() as u32;
        assert!(volume > 0 && most <= count(&stage)[1] + out, "{most} probes, {out} of the other room are outside");
        // The probes outside of the left room see the other volume too. In the room not a bit is different.
        let out_left = outside(&stage, 0);
        let now = light(&stage, 0);
        let others = now.1.iter().zip(&left_moved.1).filter(|(new, old)| new != old && !out_left.contains(&new.0)).count();
        assert_eq!(others, 0, "of {} in the room have other light, {} probes are outside", now.1.len(), out_left.len());
        assert!(now.0 == left_moved.0, "they stand where they stood");
        assert_eq!(files_now(), 4);

        // The lamp goes back to where there is light for it. That was kept when the volume in the right room was another one, which
        // the probes outside of the left room see too, so those look again. In the room not a bit is different.
        stage.world.lights[0].position[0] += 1.0;
        let (back, _) = go(&mut stage);
        let out_left = outside(&stage, 0);
        let out = (outside(&stage, 1).len() + out_left.len()) as u32;
        println!("{:6} {back} faces for the lamp back at its place, {out} probes are outside of their rooms", rig.name);
        assert!(back <= 2 * 384 + out * crate::capture::FACES * 4, "{back} faces, {out} probes outside");
        let first = std::mem::replace(&mut left, light(&stage, 0));
        let others = left.1.iter().zip(&first.1).filter(|(new, old)| new != old && !out_left.contains(&new.0)).count();
        assert_eq!(others, 0, "of {} in the room have other light", left.1.len());

        // The next program begins with all of it, and one in which the right room has a box more draws only what sees it.
        let mut stage = start(&paper, &finer);
        assert_eq!(go(&mut stage).0, 0, "finished light is drawn again");
        assert!(light(&stage, 0) == left);
        let mut out_before = outside(&stage, 0);
        paper.blocks.push(block(Vec3::new(11.0, 0.0, -1.0), Vec3::new(11.8, 1.0, -0.2), Vec3::new(0.7, 0.1, 0.1)));
        let mut stage = start(&paper, &finer);
        let (thing, most) = go(&mut stage);
        println!("{:6} {thing} faces for a box that is new at the next start, {most} probes at once", rig.name);
        let out = outside(&stage, 0).len() as u32;
        assert!(thing > 0 && most <= count(&stage)[1] + out, "{most} probes, {out} of the other room are outside");
        // Those outside may see the wall behind which the box stands. They are drawn again, and may look for another place.
        // In the room not a bit is different. One that is switched off, because it found no place outside of the walls, gives no
        // light wherever it is.
        let (places, light) = light(&stage, 0);
        let moved = (0..).zip(places.iter().zip(&left.0)).filter(|(_, (new, old))| new != old);
        let mut others: Vec<u32> = moved.map(|(at, _)| at).collect();
        others.extend(light.iter().zip(&left.1).filter(|(new, old)| new != old).map(|((probe, _), _)| *probe));
        others.sort_unstable();
        others.dedup();
        others.retain(|probe| [&places, &left.0].iter().any(|places| places[*probe as usize][3] > 0.0));
        out_before.extend(outside(&stage, 0));
        println!("{:6} {} probes outside of the other room have other light or another place", rig.name, others.len());
        let inside: Vec<_> = others.iter().filter(|probe| !out_before.contains(probe)).collect();
        let both: Vec<_> = inside.iter().map(|probe| [&left.0, &places].map(|places| places[**probe as usize])).collect();
        assert!(inside.is_empty(), "{inside:?} of {} stand in the room, {both:?}", places.len());
    });
}

/// Two rooms with lamps far apart, in one volume. With `near_first` the one around the camera has all of its light sooner once each probe
/// has some, and in the end both ways have found the same light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_near_the_camera_is_finished_first() {
    Rig::each(module_path!(), "light_near_the_camera_is_finished_first", |rig| {
        let mut paper = Paper { sun: None, sky: Vec3::ZERO, ..noon() };
        // The probes of the far room have the lower numbers.
        for far in [0.0, 21.0] {
            paper.blocks.extend(walls(Vec3::new(-3.0, 0.0, far - 3.0), Vec3::new(3.0, 3.0, far + 3.0), 0.3));
            paper.lamps.push((Vec3::new(0.5, 2.2, far), Vec3::new(900.0, 700.0, 400.0)));
        }
        paper.volumes = vec![LightProbeVolume { spacing: 1.4, ..volume(Vec3::new(-3.5, -0.5, -3.5), Vec3::new(3.5, 3.5, 24.5)) }];
        let camera = looking(Vec3::new(2.4, 1.8, 23.4), Vec3::new(-2.0, 0.8, 19.0));
        let mean = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32;
        let ways = [0.0, 1.0].map(|on| {
            crate::trial::NEAR_FIRST.set(on);
            let mut stage = paper.stage(&rig, camera);
            // As many as a game draws.
            stage.world.views[0].settings.light_probe_faces = 6;
            let (mut frames, mut since, mut seen) = (0u32, None, vec![]);
            while frames < 12_000 {
                run(&rig, &mut stage, 1);
                frames += 1;
                let begun = stage.passes.gi.has_first_light() && !stage.passes.gi.is_starting();
                if !begun {
                    continue;
                }
                let since = *since.get_or_insert(frames);
                if frames.is_multiple_of(8) {
                    seen.push((frames - since, mean(&texels(&rig, &stage.targets.indirect[stage.targets.indirect_now]))));
                }
                if stage.passes.gi.probes_left() == 0 {
                    break;
                }
            }
            run(&rig, &mut stage, 40);
            assert_eq!(stage.passes.gi.probes_left(), 0, "{frames}");
            let end = lux(&rig, &stage, &format!("near_first_{on}"));
            let most = mean(&end);
            // The frame from which on nothing is seen to change.
            let there = seen.iter().rev().take_while(|(_, now)| (now / most - 1.0).abs() < 0.02).last().map_or(u32::MAX, |(frame, _)| *frame);
            println!("{:6} near_first={on}: {most:.1} lux in the mean, there after {there} of {} frames", rig.name, seen.last().map_or(0, |last| last.0));
            (there, end)
        });
        crate::trial::NEAR_FIRST.set(crate::trial::NEAR_FIRST.usual);
        let [apart, most] = pictures_apart(&ways[1].1, &ways[0].1);
        println!("{:6} {:.2} % apart in the mean, {:.2} % for 99 of 100 pixels", rig.name, apart * 100.0, most * 100.0);
        assert!(apart < 0.01 && most < 0.05, "{apart} {most}");
        // In release 15 it took 480 frames, and 1,424 without. Everything is finished after 584 now, so the two are closer together.
        assert!(ways[1].0 < ways[0].0 && ways[1].0 <= 480, "{} and {} frames", ways[1].0, ways[0].0);
    });
}

/// Every start of a game takes another number of frames for the same probes. They still stand in the same places and find the
/// same light.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn probes_are_the_same_at_every_start() {
    Rig::each(module_path!(), "probes_are_the_same_at_every_start", |rig| {
        let (mut paper, camera) = window_room();
        paper.lamps.push((Vec3::new(1.0, 2.2, 1.0), Vec3::new(900.0, 700.0, 400.0)));
        let mut first: Option<(Vec<[f32; 4]>, Vec<Vec3>)> = None;
        let mut farthest_of_all = 0.0f32;
        let (mut most_of_all, mut worst_of_all) = (0.0f32, 0.0f32);
        for faces in [384, 45, 111, 384] {
            let mut stage = paper.stage(&rig, camera);
            stage.world.views[0].settings.light_probe_faces = faces;
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let field = stage.passes.gi.field.as_ref().unwrap();
            let (places, light) = found(&rig, &stage, field);
            let Some((old_places, old_light)) = &first else {
                first = Some((places, light));
                continue;
            };
            let [farthest, most, worst] = apart([&places, old_places], [&light, old_light]);
            println!(
                "{:6} {faces} faces a frame: places up to {farthest:.6} m apart, light {most:.3} % apart for 99 of 100 texels, {worst:.3} % at most",
                rig.name
            );
            farthest_of_all = farthest_of_all.max(farthest);
            most_of_all = most_of_all.max(most);
            worst_of_all = worst_of_all.max(worst);
        }
        assert_eq!(farthest_of_all, 0.0);
        // A picture shows a step of about 1 %, and a pixel mixes the light of up to eight probes. The shadows a probe is drawn
        // with depend a little on how many are drawn in a frame.
        assert!(most_of_all < 1.0 && worst_of_all < 5.0, "{most_of_all} {worst_of_all}");
    });
}

/// The room with the window, a lamp and a panel that glows. All parts of the light but the ambient one are in it.
fn room_with_all_parts() -> (Paper, Camera) {
    let (mut paper, camera) = window_room();
    paper.lamps.push((Vec3::new(1.0, 2.2, 1.0), Vec3::new(900.0, 700.0, 400.0)));
    let panel = block(Vec3::new(-2.5, 1.0, -2.0), Vec3::new(-2.45, 1.8, -1.0), WHITE);
    paper.blocks.push(Block { glow: Vec3::new(300.0, 500.0, 900.0), ..panel });
    (paper, camera)
}

impl Paper {
    /// The same scene whose sources are weaker themselves.
    fn dimmed(&self, shares: &LightShares) -> Self {
        let blocks = self.blocks.iter().map(|b| Block { glow: b.glow * shares.lamps, ..*b }).collect();
        let lamps = self.lamps.iter().map(|(place, candela)| (*place, *candela * shares.lamps)).collect();
        let sun = self.sun.map(|(way, lux)| (way, lux * Vec3::from(shares.sun)));
        Self { blocks, lamps, sun, sky: self.sky * Vec3::from(shares.sky), volumes: self.volumes.clone() }
    }
}

/// How far two pictures are apart, as parts of the mean of the second one: in the mean, and for 99 of 100 pixels.
fn pictures_apart(is: &[Vec3], wanted: &[Vec3]) -> [f32; 2] {
    let mean = wanted.iter().map(|l| l.dot(LUMA)).sum::<f32>() / wanted.len() as f32;
    let mut others: Vec<_> = is.iter().zip(wanted).map(|(a, b)| (*a - *b).abs().dot(LUMA) / mean.max(1.0e-3)).collect();
    others.sort_by(f32::total_cmp);
    [others.iter().sum::<f32>() / others.len() as f32, others[others.len() * 99 / 100]]
}

/// Clouds, a red sun, a power cut and all of it back: each is there in the very next frame, as a scene that was made with weaker
/// sources and worked out anew has it, and no probe is drawn for it. Both could lack the same light, so each is held against the
/// path tracer as well.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn clouds_and_a_power_cut_are_there_in_a_frame() {
    Rig::each(module_path!(), "clouds_and_a_power_cut_are_there_in_a_frame", |rig| {
        let (paper, camera) = room_with_all_parts();
        let mut stage = paper.stage(&rig, camera);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let mut worst = [0.0f32; 2];
        for (name, shares) in [
            ("all", LightShares::ALL),
            ("clouds", LightShares { sun: [0.0; 3], sky: [0.3; 3], lamps: 1.0 }),
            ("red", LightShares { sun: [0.6, 0.2, 0.05], ..LightShares::ALL }),
            ("cut", LightShares { sun: [0.0; 3], sky: [0.02; 3], lamps: 0.0 }),
            ("back", LightShares::ALL),
        ] {
            stage.world.shares = shares;
            // One frame, and no more.
            run(&rig, &mut stage, 1);
            let [_, left, faces, _] = stage.passes.gi.counts();
            assert_eq!([left, faces], [0; 2], "{name} has probes drawn");
            let is = lux(&rig, &stage, &format!("shares_{name}"));
            let dimmed = paper.dimmed(&shares);
            // With 512 paths the paper alone would be up to 17 % off with the light of "cut".
            let error = compare(&dimmed, &rig, &stage, &format!("shares_{name}"), 2048);
            assert!(error < 0.25, "{name} is {error} off the path tracer");

            let mut fresh = dimmed.stage(&rig, camera);
            fresh.passes.gi.whole = true;
            fresh.settle(&rig);
            bake(&rig, &mut fresh);
            let wanted = lux(&rig, &fresh, &format!("shares_{name}_anew"));
            let indirect = pictures_apart(&is, &wanted);
            // The next frame of both has the direct light too, and what glows.
            let whole = pictures_apart(&stage.shoot(&rig).hdr, &fresh.shoot(&rig).hdr);
            println!("{:6} {name:6} light of the probes {indirect:.4?} apart, the picture {whole:.4?}", rig.name);
            worst = [worst[0].max(indirect[0]).max(whole[0]), worst[1].max(indirect[1]).max(whole[1])];
        }
        // Pixels that take turns have the light of some frames in them, and those of a step ask at once with their own noise.
        assert!(worst[0] < 0.02 && worst[1] < 0.1, "{worst:?}");
    });
}

/// In a closed room with a lamp nothing of the weather can be seen.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn clouds_change_nothing_in_a_closed_room() {
    Rig::each(module_path!(), "clouds_change_nothing_in_a_closed_room", |rig| {
        let mut paper = noon();
        paper.blocks = walls(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.8, 2.5), 0.25);
        paper.blocks.push(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, -0.3, 60.0), WHITE));
        paper.volumes = vec![volume(Vec3::new(-3.5, -0.5, -3.0), Vec3::new(3.5, 3.5, 3.0))];
        paper.lamps = vec![(Vec3::new(0.0, 2.4, 0.0), Vec3::splat(1_000.0))];
        let mut stage = paper.stage(&rig, looking(Vec3::new(2.4, 1.7, 2.0), Vec3::new(-2.0, 0.6, -2.0)));
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let sunny = lux(&rig, &stage, "closed_sunny");
        stage.world.shares = LightShares { sun: [0.0; 3], sky: [0.2; 3], lamps: 1.0 };
        run(&rig, &mut stage, 20);
        let [mean, most] = pictures_apart(&lux(&rig, &stage, "closed_cloudy"), &sunny);
        println!("{:6} {:.4} % of the room's light in the mean, {:.4} % for 99 of 100 pixels", rig.name, mean * 100.0, most * 100.0);
        assert!(mean < 0.005 && most < 0.02, "{mean} {most}");
    });
}

/// Lightning makes the sky a hundred times as bright for 0.2 s. No probe is drawn, and no file is read or written.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_flash_starts_no_work() {
    /// Counts who asks.
    #[derive(Default)]
    struct Asked(Files, std::sync::atomic::AtomicU32);
    impl crate::LightStore for Asked {
        fn load(&self, name: &[u8]) -> KeptLight {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0.load(name)
        }
        fn save(&self, name: &[u8], light: Vec<u8>) {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0.save(name, light);
        }
    }
    Rig::each(module_path!(), "a_flash_starts_no_work", |rig| {
        let (paper, camera) = room_with_all_parts();
        let asked = std::sync::Arc::new(Asked::default());
        let files: std::sync::Arc<dyn crate::LightStore> = asked.clone();
        let mut stage = paper.stage(&rig, camera);
        keep_in(&mut stage, &files);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let night = LightShares { sun: [0.0; 3], sky: [0.01; 3], lamps: 1.0 };
        stage.world.shares = night;
        run(&rig, &mut stage, 40);
        assert!(!stage.passes.gi.has_unsaved());
        let before = lux(&rig, &stage, "flash_before");
        let asks = || asked.1.load(std::sync::atomic::Ordering::Relaxed);
        let asked_before = asks();
        let mean = |lux: &[Vec3]| lux.iter().map(|l| l.dot(LUMA)).sum::<f32>() / lux.len() as f32;
        for frame in 0..24 {
            stage.world.shares = if frame < 12 { LightShares { sky: [1.0; 3], ..night } } else { night };
            run(&rig, &mut stage, 1);
            let [_, left, faces, _] = stage.passes.gi.counts();
            assert_eq!([left, faces], [0; 2], "{} frame {frame}", rig.name);
            let now = mean(&lux(&rig, &stage, "flash"));
            // In the first frame of the flash as in the last, and gone in the first one after it.
            assert_eq!(now > mean(&before) * 1.5, frame < 12, "{} frame {frame}: {now} after {}", rig.name, mean(&before));
        }
        assert_eq!(asks(), asked_before, "{}: a flash asked for files", rig.name);
        let [apart, _] = pictures_apart(&lux(&rig, &stage, "flash_after"), &before);
        assert!(apart < 0.02, "{apart}");
    });
}

/// The room with the window as a player sees it, first with the sky's light alone and then with probes. `HORIZON_PICTURES`
/// names the folder the pictures go to.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn pictures_without_and_with_probes() {
    Rig::each(module_path!(), "pictures_without_and_with_probes", |rig| {
        let (paper, camera) = window_room();
        let size = [1280, 720];
        let mut stage = paper.stage_of(&rig, camera, size);
        stage.world.environment.tone_map = TONE_AGX;
        let settings = &mut stage.world.views[0].settings;
        (settings.taa, settings.auto_exposure, settings.exposure_ev100) = (false, false, 9.5);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        for (name, gi, exposure) in
            [("without", GiMode::Sky, 9.5), ("without_darker", GiMode::Sky, 12.5), ("with", GiMode::Probes, 9.5)]
        {
            let settings = &mut stage.world.views[0].settings;
            (settings.gi, settings.exposure_ev100) = (gi, exposure);
            // Without probes nothing is kept of them, so the second picture needs them all again.
            if gi == GiMode::Probes { bake(&rig, &mut stage) } else { run(&rig, &mut stage, 3) }
            let encoder = rig.device.encoder("picture");
            let words = rig.read(encoder, &[(&stage.targets.layer.texture, horizon_gpu::TextureAspect::All, 1)]).remove(0);
            let shown = words.iter().flat_map(|w| [0, 10, 20].map(|bit| ((w >> bit & 1023) / 4) as u8));
            if let Ok(folder) = std::env::var("HORIZON_PICTURES") {
                let mut bytes = format!("P6 {} {} 255\n", size[0], size[1]).into_bytes();
                bytes.extend(shown);
                std::fs::write(format!("{folder}/probes_{name}.ppm"), bytes).unwrap();
            }
        }
    });
}

/// The only light comes from a panel that glows.
/// The light that rough metal facing up at a place sends to an eye, from squares that glow with one brightness. Each has its
/// middle, the way it faces, and its area.
fn rough_metal(metal: Vec3, roughness: f32, eye: Vec3, at: Vec3, glow: f32, squares: impl Iterator<Item = (Vec3, Vec3, f32)>) -> Vec3 {
    use crate::light::tests::reference::{Surface, alpha, table};
    use glam::{DVec2, DVec3};
    let to_eye = (eye - at).normalize().as_dvec3();
    let surface = Surface {
        normal: DVec3::Y,
        to_eye,
        color: metal.as_dvec3(),
        metallic: 1.0,
        roughness: roughness.into(),
        coat: 0.0,
        coat_roughness: 0.0,
        table: table(to_eye.y, alpha(roughness.into())),
        coat_table: DVec2::ONE,
    };
    let sum: DVec3 = squares
        .map(|(middle, facing, area)| {
            let way = middle - at;
            let l = way.normalize();
            surface.answer(l.as_dvec3(), 0.0) * f64::from(glow * area * -l.dot(facing) / way.length_squared())
        })
        .sum();
    sum.as_vec3()
}

/// A block of rough metal in a black room with one glowing wall, seen towards the wall and away from it. The light that comes
/// back is that of the mirrored side: with the same light for both it looked like clay.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn rough_metal_mirrors_the_side_it_faces() {
    Rig::each(module_path!(), "rough_metal_mirrors_the_side_it_faces", |rig| {
        let (roughness, glow, metal) = (0.74f32, 1000.0f32, Vec3::new(0.9, 0.7, 0.4));
        let (low, high) = (Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 3.0, 3.0));
        let mut paper = Paper { blocks: walls(low, high, 0.2), volumes: vec![volume(low - 0.5, high + 0.5)], ..Default::default() };
        paper.blocks.iter_mut().for_each(|b| b.color = Vec3::ZERO);
        paper.blocks[4].glow = Vec3::splat(glow);
        paper.blocks.push(block(Vec3::new(-0.6, 0.0, -0.6), Vec3::new(0.6, 0.8, 0.6), metal));
        let top = Vec3::new(0.0, 0.8, 0.0);
        let seen = [2.2, -2.2].map(|z| {
            let eye = Vec3::new(0.0, 1.9, z);
            let mut stage = paper.stage(&rig, looking(eye, top));
            for material in stage.world.materials.iter_mut().filter(|m| m.base_color[0] == metal.x) {
                (material.metallic, material.roughness) = (1.0, roughness);
            }
            stage.settle(&rig);
            bake(&rig, &mut stage);
            let is = stage.shoot(&rig).hdr[(90 * 320 + 160) as usize];
            // Everything that the wall sends to the block, in squares of 5 cm.
            let squares = (0..120).flat_map(|i| (0..60).map(move |j| Vec3::new(i as f32 * 0.05 - 2.975, j as f32 * 0.05 + 0.025, -3.0)));
            let expected = rough_metal(metal, roughness, eye, top, glow, squares.map(|middle| (middle, Vec3::Z, 0.0025)));
            println!("{:6} from {eye}: {is:.1}, {expected:.1} on paper", rig.name);
            (is, expected)
        });
        let [(towards, bright), (away, dark)] = seen;
        // Clay would be as bright from both sides. The probe beside the block says a little less than arrives at it, for both.
        assert!((towards / bright - 1.0).abs().max_element() < 0.35, "{towards} instead of {bright}");
        assert!((away / dark - 1.0).abs().max_element() < 0.35, "{away} instead of {dark}");
        let ratio = towards.x / away.x * dark.x / bright.x;
        assert!((0.75..1.33).contains(&ratio), "{towards} and {away} instead of {bright} and {dark}");
    });
}

/// A window gets another size, and with it the view gets new images. The frame in which they are new has the light of the probes
/// like all others.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn new_images_keep_the_light_of_the_probes() {
    Rig::each(module_path!(), "new_images_keep_the_light_of_the_probes", |rig| {
        let mut paper = Paper { blocks: walls(Vec3::new(-2.5, 0.0, -2.5), Vec3::new(2.5, 2.7, 2.5), 0.2), ..Default::default() };
        let panel = block(Vec3::new(-0.8, 2.55, -0.8), Vec3::new(0.8, 2.75, 0.8), Vec3::splat(0.5));
        paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.0), Vec3::new(3.0, 3.2, 3.0))];
        paper.blocks.push(Block { glow: Vec3::splat(3_000.0), ..panel });
        let mut stage = paper.stage(&rig, looking(Vec3::new(2.0, 1.6, 2.1), Vec3::new(-1.5, 0.7, -1.8)));
        (stage.world.views[0].settings.gtao, stage.world.views[0].settings.reflections) = (false, false);
        stage.settle(&rig);
        bake(&rig, &mut stage);
        // Only the panel sends light of its own, so most pixels are black without the probes.
        let median = |shot: crate::light::tests::Shot| {
            let mut all: Vec<_> = shot.hdr.iter().map(|light| light.dot(LUMA)).collect();
            all.sort_by(f32::total_cmp);
            all[all.len() / 2]
        };
        let before = median(stage.shoot(&rig));
        stage.targets = crate::resources::ViewResources::new(&rig.gpu, stage.targets.size, 1_000);
        let first = median(stage.shoot(&rig));
        run(&rig, &mut stage, 5);
        let later = median(stage.shoot(&rig));
        println!("{:6} {before:.2} before, {first:.2} in the first frame with new images, {later:.2} later", rig.name);
        assert!(before > 10.0 && (later / before - 1.0).abs() < 0.01, "{before} and {later}");
        assert!((first / later - 1.0).abs() < 0.01, "{first} instead of {later}");
    });
}

/// A black room with one glowing wall and a reflection probe, and a wall across it with a door. A plate of rough metal behind
/// that wall mirrors what the box shows in its place, which is the glowing wall, and gets hardly any of its light. It shone as if
/// nothing stood between. The plate in front of the wall has to stay as it was.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_rough_surface_mirrors_no_more_light_than_it_gets() {
    Rig::each(module_path!(), "a_rough_surface_mirrors_no_more_light_than_it_gets", |rig| {
        let (roughness, glow, metal) = (0.74f32, 1000.0f32, Vec3::new(0.9, 0.7, 0.4));
        let (low, high) = (Vec3::new(-6.0, 0.0, -2.0), Vec3::new(6.0, 3.0, 2.0));
        let mut paper = Paper { blocks: walls(low, high, 0.2), volumes: vec![volume(low - 0.5, high + 0.5)], ..Default::default() };
        // The door is at the side, 1 m wide and as high as the room.
        paper.blocks.push(block(Vec3::new(1.0, 0.0, -2.1), Vec3::new(1.2, 3.1, 1.0), Vec3::ZERO));
        paper.blocks.iter_mut().for_each(|b| b.color = Vec3::ZERO);
        paper.blocks[2].glow = Vec3::splat(glow);
        for x in [-1.0, 3.0] {
            paper.blocks.push(block(Vec3::new(x - 0.5, 0.0, -0.5), Vec3::new(x + 0.5, 0.1, 0.5), metal));
        }
        let [front, behind] = [-1.0f32, 3.0].map(|x| {
            let top = Vec3::new(x, 0.1, 0.0);
            let eye = top + Vec3::new(1.5, 1.0, 0.0);
            let mut stage = paper.stage(&rig, looking(eye, top));
            for material in stage.world.materials.iter_mut().filter(|m| m.base_color[0] == metal.x) {
                (material.metallic, material.roughness) = (1.0, roughness);
            }
            // Only what the box knows.
            stage.world.views[0].settings.reflections = false;
            stage.world.probes.push(crate::ReflectionProbe {
                entity: 7,
                position: (low + high) * 0.5,
                rotation: Quat::IDENTITY,
                half_extent: (high - low) * 0.5,
                blend: 0.05,
                priority: 0,
                always: false,
            });
            stage.settle(&rig);
            bake(&rig, &mut stage);
            run(&rig, &mut stage, 60);
            assert_eq!(stage.passes.probe.left(), 0, "{}: the box still has no picture", rig.name);
            let is = stage.shoot(&rig).hdr[(90 * 320 + 160) as usize];
            let squares = (0..80).flat_map(|i| (0..60).map(move |j| Vec3::new(low.x, j as f32 * 0.05 + 0.025, i as f32 * 0.05 - 1.975)));
            let from = top + Vec3::Y * 1.0e-3;
            let seen = squares.filter(|middle| {
                let way = *middle - from;
                paper.hit(from, way.normalize()).is_some_and(|(t, ..)| t > way.length() - 0.01)
            });
            let expected = rough_metal(metal, roughness, eye, top, glow, seen.map(|middle| (middle, Vec3::X, 0.0025)));
            println!("{:6} plate at {x:4}: {is:.2}, {expected:.2} on paper", rig.name);
            [is.x, expected.x]
        });
        assert!((0.5..2.0).contains(&(front[0] / front[1])), "{}: {front:?} in front of the wall", rig.name);
        // By the light of the glowing wall in front, so that a dark place may be a little less dark.
        assert!(behind[0] < behind[1] * 2.0 + front[1] * 0.003, "{}: {behind:?} behind the wall", rig.name);
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn glowing_panel_lights_a_room() {
    Rig::each(module_path!(), "glowing_panel_lights_a_room", |rig| {
        let mut paper = Paper { blocks: walls(Vec3::new(-2.5, 0.0, -2.5), Vec3::new(2.5, 2.7, 2.5), 0.2), ..Default::default() };
        let panel = block(Vec3::new(-0.8, 2.55, -0.8), Vec3::new(0.8, 2.75, 0.8), Vec3::splat(0.5));
        paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.0), Vec3::new(3.0, 3.2, 3.0))];
        paper.blocks.push(Block { glow: Vec3::new(3_000.0, 2_700.0, 2_200.0), ..panel });
        let mut stage = paper.stage(&rig, looking(Vec3::new(2.0, 1.6, 2.1), Vec3::new(-1.5, 0.7, -1.8)));
        stage.settle(&rig);
        bake(&rig, &mut stage);
        let error = compare(&paper, &rig, &stage, "panel", 1024);
        assert!(error < 0.25, "{error}");
    });
}

/// In a closed room whose walls all glow alike and send back half of what they get, the light is the same everywhere and from every
/// side: what a wall glows, over one minus what it sends back. Half of it has come from wall to wall. So a milky pane, thick white fog
/// and the walls themselves all look as bright as that, and grass looks as it does without probes in an even light of that strength.
/// All of them ask the probes in ways of their own.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn glass_fog_and_grass_have_the_light_of_a_glowing_room() {
    use crate::grass::GrassField;
    const GLOW: f32 = 50.0;
    const KEPT: f32 = 0.5;
    const LIGHT: f32 = GLOW / (1.0 - KEPT);
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Thing {
        Wall,
        Pane,
        Fog,
        Grass,
    }
    Rig::each(module_path!(), "glass_fog_and_grass_have_the_light_of_a_glowing_room", |rig| {
        let mut paper = Paper { blocks: walls(Vec3::new(-2.5, 0.0, -2.5), Vec3::new(2.5, 2.7, 2.5), 0.2), ..Default::default() };
        for wall in &mut paper.blocks {
            (wall.color, wall.glow) = (Vec3::splat(KEPT), Vec3::splat(GLOW));
        }
        paper.volumes = vec![volume(Vec3::new(-3.0, -0.5, -3.0), Vec3::new(3.0, 3.2, 3.0))];
        // The picture with the light of the probes, or with the same light given as a number.
        let shoot = |thing: Thing, with_probes: bool| {
            let camera = if thing == Thing::Grass {
                looking(Vec3::new(0.0, 1.8, 2.0), Vec3::new(0.0, 0.0, -0.3))
            } else {
                looking(Vec3::new(0.0, 1.3, 2.2), Vec3::new(0.0, 1.3, -2.0))
            };
            let mut stage = paper.stage(&rig, camera);
            let settings = &mut stage.world.views[0].settings;
            // Nothing that darkens corners, moves pixels or spreads light over them.
            (settings.gtao, settings.taa, settings.bloom, settings.reflections, settings.glass_layers) = (false, false, false, false, 1);
            if !with_probes {
                settings.gi = GiMode::Off;
                stage.world.environment.gi_mode = GiMode::Off as u32;
                stage.world.environment.ambient = [LIGHT; 3];
                stage.world.light_probes.clear();
            }
            match thing {
                Thing::Wall => {}
                Thing::Pane => {
                    let milk = GpuMaterial {
                        base_color: [1.0; 4],
                        shader_class: horizon_nanite::gpu::CLASS_GLASS,
                        opacity: 0.95,
                        roughness: 0.0,
                        ior: 1.5,
                        ..Default::default()
                    };
                    let cube = stage.cook(&primitives::cuboid(Vec3::splat(2.0)));
                    stage.place(cube, Vec3::new(0.0, 1.3, -0.3), Quat::IDENTITY, Vec3::new(1.0, 0.8, 0.01), milk);
                    stage.world.instances.last_mut().unwrap().flags |= crate::glass::instance_flags([&milk]);
                }
                Thing::Fog => {
                    // Of the light of the wall behind it, 2.5 to 4.7 m away, a tenth is left at most.
                    let environment = &mut stage.world.environment;
                    (environment.fog_color, environment.fog_density, environment.fog_height) = ([1.0; 3], 1.0, 100.0);
                }
                Thing::Grass => {
                    stage.world.grass = vec![GrassField {
                        origin: glam::Vec2::splat(-2.0),
                        spacing: 0.5,
                        size: [9; 2],
                        samples: vec![GrassField::sample(0.0, 1.0); 81].into(),
                        ..Default::default()
                    }];
                }
            }
            stage.settle(&rig);
            if with_probes {
                bake(&rig, &mut stage);
            }
            // Fog keeps a share of its light from frame to frame.
            run(&rig, &mut stage, 100);
            let shot = stage.shoot(&rig).hdr;
            let way = if with_probes { "probes" } else { "number" };
            picture(&format!("glowing_{thing:?}_{way}_{}", rig.name), stage.targets.size, &shot);
            shot.iter().map(|l| l.dot(LUMA)).collect::<Vec<_>>()
        };
        let mean = |light: &mut dyn Iterator<Item = f32>| {
            let (sum, count) = light.fold((0.0f32, 0usize), |(sum, count), l| (sum + l, count + 1));
            (sum / count.max(1) as f32, count)
        };
        // The middle of the picture, 320 by 180, in which the pane fills more than this.
        let is_middle = |at: &usize| (140..180).contains(&(at % 320)) && (75..105).contains(&(at / 320));
        let mut wrong = vec![];
        for thing in [Thing::Wall, Thing::Pane, Thing::Fog] {
            let shares = [true, false].map(|with_probes| {
                let shot = shoot(thing, with_probes);
                mean(&mut (0..shot.len()).filter(is_middle).map(|at| shot[at])).0 / LIGHT
            });
            println!("{:6} {thing:?}: {:.3} of the light with probes, {:.3} with a number", rig.name, shares[0], shares[1]);
            if shares.iter().any(|share| (share - 1.0).abs() > 0.15) {
                wrong.push((thing, shares));
            }
        }
        let [with_probes, given] = [true, false].map(|with_probes| shoot(Thing::Grass, with_probes));
        // Blades are far darker than the floor, which is as bright as the walls.
        let blades: Vec<_> = (0..given.len()).filter(|at| given[*at] < LIGHT * 0.5).collect();
        assert!(blades.len() > 2_000, "{} pixels of grass are too few to tell anything", blades.len());
        let shares = [&with_probes, &given].map(|shot| mean(&mut blades.iter().map(|at| shot[*at])).0 / LIGHT);
        println!("{:6} Grass: {:.3} of the light with probes, {:.3} with a number, {} pixels", rig.name, shares[0], shares[1], blades.len());
        if (shares[0] / shares[1] - 1.0).abs() > 0.15 {
            wrong.push((Thing::Grass, shares));
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    });
}
