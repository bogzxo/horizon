//! Light masks, the BRDF and the lit image against references in 64 bits.

use std::f64::consts::PI;
use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{DMat4, DVec2, DVec3, DVec4, Quat, Vec2, Vec3};
use horizon_nanite::MeshAsset;
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::{TriMesh, primitives, weld};
use horizon_nanite::payload::from_octahedral;

use super::*;
use crate::frame::{FRAME, Passes, Step};
use crate::material::PrototypePreset;
use crate::raster::hardware::rig::{Random, Rig};
use crate::shaders::compose;
use crate::resources::{Capacity, ViewResources, storage_buffer};
use crate::view::{ViewInputs, gpu_view, instance_rows};
use crate::wind::{Sways, Wind};
use crate::{Camera, GiMode, InlineJobs, MeshHandle, PageJobs, RenderWorld3D, Settings3D, SoftwareRaster};

pub const NOON_LUX: f32 = 90_000.0;

#[test]
fn streamed_sun_samples_cover_the_disk_and_preserve_the_lit_fraction() {
    // Each 8 by 8 workgroup uses all four tap banks. No receiver loses its own centre test.
    let mut occupied = [false; 64];
    for y in 0..8 {
        for x in 0..8 {
            let place = (x & 3) | ((y & 3) << 2);
            let bank = (x >> 2) | ((y >> 2) << 1);
            let tap = bank * 16 + place;
            assert!(!occupied[tap]);
            occupied[tap] = true;
        }
    }
    assert!(occupied.into_iter().all(|used| used));

    // The four bits for the sun can be summed by pixel or by bit plane, including the carry at 16.
    for count in 1..=16 {
        for seed in 0..=255u32 {
            let words: Vec<_> = (0..count).map(|i| seed.rotate_left(i % 4) & 15).collect();
            let by_pixel: u32 = words.iter().map(|word| word.count_ones()).sum();
            let by_plane: u32 = (0..4).map(|bit| words.iter().map(|word| (word >> bit) & 1u32).sum::<u32>()).sum();
            assert_eq!(by_pixel, by_plane);
        }
    }
}

/// A world on the GPU with every pass of the crate. It uploads all of the world in every frame, as slot 2A does it with
/// more care.
pub struct Stage {
    pub world: RenderWorld3D,
    pub scene: SceneResources,
    pub targets: ViewResources,
    pub passes: Passes,
    jobs: Arc<dyn PageJobs>,
    pub frame: u32,
    /// Of the next frame and of the one before it, in NDC.
    pub jitter: [Vec2; 2],
    wind_before: Wind,
    /// What `trial::shaders` said when the passes were made.
    trial: u32,
    /// Of the passes that nobody can make again, see [`Passes::fixed`].
    fixed: u64,
}

impl Stage {
    pub fn new(rig: &Rig, view: View3D) -> Self {
        let capacity = Capacity::new(&view.settings, &rig.gpu.caps);
        Self {
            scene: SceneResources::new(&rig.gpu, capacity),
            targets: ViewResources::new(&rig.gpu, view.extent, 1),
            passes: Passes::new(&rig.gpu),
            world: RenderWorld3D { views: vec![view], ..Default::default() },
            jobs: Arc::new(InlineJobs),
            frame: 0,
            jitter: [Vec2::ZERO; 2],
            wind_before: Wind::default(),
            trial: crate::trial::shaders(),
            fixed: Passes::fixed(),
        }
    }

    pub fn cook(&mut self, mesh: &TriMesh) -> u32 {
        let jobs = horizon_core::threading::WorkScheduler::new(4);
        let cooked: Arc<dyn MeshAsset> = Arc::new(horizon_nanite::cook(mesh, &Default::default(), &jobs).unwrap());
        let handle = self.world.meshes.len() as u32;
        self.world.meshes.push((MeshHandle(handle), cooked));
        handle
    }

    /// Places a mesh with a material of its own.
    pub fn place(&mut self, mesh: u32, position: Vec3, rotation: Quat, scale: Vec3, material: GpuMaterial) {
        let (world, max_scale) = instance_rows(position, rotation, scale);
        let slot = self.world.materials.len() as u32;
        self.world.materials.push(material);
        self.world.instance_materials.push(slot);
        self.world.instances.push(GpuInstance {
            world,
            prev_world: world,
            mesh,
            material_base: slot,
            flags: INSTANCE_VISIBLE,
            max_scale,
            pose: 0,
            ..Zeroable::zeroed()
        });
    }

    /// Takes in the switches that a test has set since the last frame, as a renderer does. The numbers of some are in the shaders, and
    /// with those of before a test would compare a way with itself and pass.
    fn take_switches(&mut self, rig: &Rig) {
        let now = crate::trial::shaders();
        if std::mem::replace(&mut self.trial, now) != now {
            self.passes.renew(&rig.gpu);
            assert_eq!(self.fixed, Passes::fixed(), "a switch of a pass that is made only once was set after the stage was made");
        }
    }

    /// Records these steps of a frame, and calls `around` before the first and after each.
    pub fn record(
        &mut self,
        rig: &Rig,
        steps: &[Step],
        mut around: impl FnMut(usize, &mut horizon_gpu::CommandEncoder),
    ) -> horizon_gpu::CommandEncoder {
        self.take_switches(rig);
        self.frame += 1;
        let gpu = &rig.gpu;
        self.passes.stream.prepare(gpu, &mut self.scene, &self.world, &self.jobs);
        let world = &self.world;
        let view = &world.views[0];
        let camera = view.camera.position;
        let near_camera =
            |l: &GpuLight| GpuLight { position: (Vec3::from(l.position) - camera).into(), color: world.shares.of_lamp(l), ..*l };
        let lights: Vec<_> = world.lights.iter().map(near_camera).collect();
        let inputs = ViewInputs {
            frame: self.frame,
            instance_count: world.instances.len() as u32,
            page_capacity: self.scene.capacity.virtual_pages,
            size: view.extent,
            hzb_valid: self.frame > 1,
            jitter: self.jitter[0],
            previous_jitter: self.jitter[1],
            ..Default::default()
        };
        let write = |buffer: &horizon_gpu::Buffer, bytes: &[u8]| gpu.queue.write_buffer(buffer, 0, bytes);
        write(&self.scene.instances, bytemuck::cast_slice(&world.instances));
        write(&self.scene.instance_materials, bytemuck::cast_slice(&world.instance_materials));
        let kernels = self.passes.material.ready_kernels(gpu, &world.materials);
        write(&self.scene.materials, bytemuck::cast_slice(&crate::renderer::with_kernels(&world.materials, kernels)));
        write(&self.scene.environment, bytemuck::bytes_of(&crate::fog::seen_environment(world)));
        crate::gi::draw_probes(&mut self.passes, gpu, &mut self.scene, world, self.frame);
        crate::probe::draw_boxes(&mut self.passes, gpu, &mut self.scene, world, self.frame);
        write(&self.scene.lights, bytemuck::cast_slice(&lights));
        let mut uniform = gpu_view(view, &inputs);
        (uniform.wind, uniform.detail[2]) = (world.wind.table(), world.wind.reach());
        (uniform.wind_before, uniform.detail[3]) = (self.wind_before.table(), self.wind_before.reach());
        uniform.glow[0] = world.shares.glow();
        uniform.clouds = crate::clouds::table(&world.clouds);
        let light = &mut self.passes.light;
        let strands = self.passes.strands.cards_from(gpu, world, view, || light.lights_hair(gpu));
        (uniform.clouds.strands, self.targets.strands) = (strands, strands);
        self.wind_before = world.wind;
        uniform.weather = crate::weather::table(gpu, &mut self.scene, world);
        // Without it every request for finer geometry is an old one, and all meshes stay as coarse as they begin.
        uniform.weather.page_stamp = inputs.frame;
        write(&self.targets.uniform, bytemuck::bytes_of(&uniform));

        let mut encoder = rig.device.encoder("lighting test");
        around(0, &mut encoder);
        for (number, step) in steps.iter().enumerate() {
            let mut ctx = FrameContext {
                gpu,
                encoder: crate::frame::Commands::new(gpu, &mut encoder),
                scene: &mut self.scene,
                targets: &mut self.targets,
                world,
                view,
                view_index: 0,
                frame: self.frame,
                bvh_levels: self.passes.stream.bvh_levels(),
                hardware: gpu.caps.raster().0,
                software: SoftwareRaster::Off,
            };
            self.passes.step(*step, &mut ctx);
            drop(ctx);
            around(number + 1, &mut encoder);
        }
        encoder
    }

    /// Draws frames until no page is missing.
    pub fn settle(&mut self, rig: &Rig) {
        let mut quiet = 0;
        for _ in 0..200 {
            let encoder = self.record(rig, FRAME, |_, _| ());
            rig.device.submit(encoder);
            rig.gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
            quiet = if self.passes.stream.stats().pages_missing == 0 { quiet + 1 } else { 0 };
            if self.frame > 8 && quiet > 4 {
                return;
            }
        }
        panic!("pages are still missing: {:?}", self.passes.stream.stats());
    }

    /// Draws frames until the shadows are at rest as well. A page that was drawn while its geometry was on the way is drawn again within 16
    /// frames, and in which of them depends on its slot, which the order of the GPU's threads decides.
    pub fn settle_shadows(&mut self, rig: &Rig) {
        self.settle(rig);
        for _ in 0..200 {
            if !self.passes.shadow.is_waiting() {
                return;
            }
            let encoder = self.record(rig, FRAME, |_, _| ());
            rig.device.submit(encoder);
            rig.gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).unwrap();
        }
        panic!("the shadows of a still scene never come to rest");
    }

    /// The HDR image of a whole frame, and what lighting has made it from.
    pub fn shoot(&mut self, rig: &Rig) -> Shot {
        let encoder = self.record(rig, FRAME, |_, _| ());
        let (t, all) = (&self.targets, horizon_gpu::TextureAspect::All);
        let textures = [
            (&t.hdr.texture, all, 2),
            (&t.depth.texture, horizon_gpu::TextureAspect::DepthOnly, 1),
            (&t.gb_color.texture, all, 1),
            (&t.gb_normal.texture, all, 1),
        ];
        let [hdr, depth, mut color, normal] = rig.read(encoder, &textures).try_into().unwrap();
        // One layer after the other.
        let params = color.split_off(color.len() / 2);
        Shot { size: t.size, hdr: halves(&hdr), depth: depth.into_iter().map(f32::from_bits).collect(), color, normal, params }
    }

    /// What `light_counts` finds now. A copy is asked for after one frame and is there after a later one, so it is looked for behind each.
    fn light_counts(&mut self, rig: &Rig) -> Vec<crate::api::LightCount> {
        crate::trial::LIGHT_COUNTS.set(1.0);
        let mut found = vec![];
        for _ in 0..8 {
            self.shoot(rig);
            self.passes.light.receive_counts(&mut found);
        }
        crate::trial::LIGHT_COUNTS.set(0.0);
        assert!(!found.is_empty(), "{}: nothing was counted in eight frames", rig.name);
        found
    }

    pub fn buffer<T: bytemuck::Pod>(&self, rig: &Rig, buffer: &horizon_gpu::Buffer) -> Vec<T> {
        let bytes = pollster::block_on(rig.device.read_buffer(buffer, 0, buffer.size())).unwrap();
        bytemuck::pod_collect_to_vec(&bytes)
    }
}

pub struct Shot {
    pub size: [u32; 2],
    pub hdr: Vec<Vec3>,
    pub depth: Vec<f32>,
    pub color: Vec<u32>,
    pub normal: Vec<u32>,
    pub params: Vec<u32>,
}

/// IEEE half to single. The images of these tests are finite, or they are wrong.
pub fn half(bits: u32) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15 & 1, bits >> 10 & 31, (bits & 1023) as f32);
    assert_ne!(exponent, 31, "infinite or not a number");
    let size = if exponent == 0 { fraction * 2f32.powi(-24) } else { (1024.0 + fraction) * 2f32.powi(exponent as i32 - 25) };
    if sign == 1 { -size } else { size }
}
/// Red, green and blue of `Rgba16Float` texels.
pub fn halves(words: &[u32]) -> Vec<Vec3> {
    let texels = words.as_chunks::<2>().0.iter();
    texels.map(|[a, b]| Vec3::new(half(a & 0xffff), half(a >> 16), half(b & 0xffff))).collect()
}
/// The first level of a view's texture.
pub fn texels(rig: &Rig, view: &horizon_gpu::TextureView) -> Vec<Vec3> {
    let encoder = rig.device.encoder("read back");
    halves(&rig.read(encoder, &[(view.texture(), horizon_gpu::TextureAspect::All, 2)])[0])
}

pub fn looking(position: Vec3, at: Vec3) -> Camera {
    let d = at - position;
    let rotation = Quat::from_rotation_y((-d.x).atan2(-d.z)) * Quat::from_rotation_x(d.y.atan2(d.x.hypot(d.z)));
    Camera { position, rotation, ..Default::default() }
}
/// The way light travels from a sun at this height, in degrees.
pub fn sun_from(elevation: f32, turn: f32) -> [f32; 3] {
    let ((s, c), (t, u)) = (elevation.to_radians().sin_cos(), turn.to_radians().sin_cos());
    [-c * t, -s, -c * u]
}
/// Without GTAO and reflections, as the references here know neither occlusion nor what a surface mirrors of the picture.
pub fn gi_view(extent: [u32; 2], camera: Camera, gi: GiMode) -> View3D {
    let settings = Settings3D { gi, gtao: false, reflections: false, ..Default::default() };
    View3D { extent, camera, previous: camera, cut: false, settings, ..Default::default() }
}

/// Runs a compute shader once over `inputs`, at binding 0 of group 0, and gives what it leaves at binding 1.
pub fn probe(
    rig: &Rig,
    source: &str,
    inputs: &[f32],
    out: usize,
    more: &[horizon_gpu::BindGroupEntry<'_>],
    groups: u32,
) -> Vec<f32> {
    let device = &rig.gpu.device;
    let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
        label: Some("probe"),
        source: horizon_gpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some("probe"),
        layout: None,
        module: &module,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let given = storage_buffer(&rig.gpu, "in", size_of_val(inputs) as u64);
    rig.gpu.queue.write_buffer(&given, 0, bytemuck::cast_slice(inputs));
    let found = storage_buffer(&rig.gpu, "out", out as u64 * 4);
    let entry = |binding, resource| horizon_gpu::BindGroupEntry { binding, resource };
    let mut entries = vec![entry(0, given.as_entire_binding()), entry(1, found.as_entire_binding())];
    entries.extend_from_slice(more);
    let layout = pipeline.get_bind_group_layout(0);
    let group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
    let mut encoder = rig.device.encoder("probe");
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups, 1, 1);
    }
    rig.device.submit(encoder);
    let bytes = pollster::block_on(rig.device.read_buffer(&found, 0, found.size())).unwrap();
    bytemuck::pod_collect_to_vec(&bytes)
}

pub fn lamp(position: Vec3, color: Vec3, range: f32) -> GpuLight {
    GpuLight { position: position.into(), color: color.into(), range, kind: LIGHT_OMNI, source_radius: 0.02, ..Zeroable::zeroed() }
}
fn spot(position: Vec3, at: Vec3, color: Vec3, range: f32, [inner, outer]: [f32; 2]) -> GpuLight {
    GpuLight {
        kind: LIGHT_SPOT,
        direction: (at - position).normalize().into(),
        cos_inner: inner.to_radians().cos(),
        cos_outer: outer.to_radians().cos(),
        ..lamp(position, color, range)
    }
}

/// How much of a light arrives across `to_light`, by the plan's formula.
fn arriving(light: &GpuLight, to_light: DVec3) -> f64 {
    let d = to_light.length();
    let window = (1.0 - (d / f64::from(light.range)).powi(4)).max(0.0).powi(2);
    let mut part = window / (d * d).max(f64::from(light.source_radius).powi(2));
    if light.kind == LIGHT_SPOT {
        let c = -Vec3::from(light.direction).as_dvec3().dot(to_light) / d;
        let (inner, outer) = (f64::from(light.cos_inner), f64::from(light.cos_outer));
        part *= ((c - outer) / (inner - outer).max(1e-4)).clamp(0.0, 1.0).powi(2);
    }
    part
}

/// 1,024 lights of every size, and points all over the view, many of them where a light only just arrives. Whatever
/// arrives has its bit in the froxel that lighting would ask.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn light_masks_never_miss_a_light() {
    const POINTS: usize = 16_384;
    Rig::each(module_path!(), "light_masks_never_miss_a_light", |rig| {
        let mut random = Random(31);
        let turned = Quat::from_rotation_y(2.1) * Quat::from_rotation_x(-0.4) * Quat::from_rotation_z(0.2);
        let camera = |projection| Camera { position: Vec3::new(120.0, 7.0, -64.0), rotation: turned, projection, near: 0.05 };
        let shots = [
            ([1920, 1080], camera(Projection3D::Perspective { fov: 70.0 })),
            ([1000, 300], camera(Projection3D::Perspective { fov: 110.0 })),
            ([301, 907], camera(Projection3D::Perspective { fov: 25.0 })),
            ([1280, 720], camera(Projection3D::Orthographic { height: 60.0 })),
        ];
        for (number, (extent, camera)) in shots.into_iter().enumerate() {
            let mut stage = Stage::new(&rig, gi_view(extent, camera, GiMode::Off));
            let aspect = extent[0] as f32 / extent[1] as f32;
            // A place in the view, up to the pixel around it that the jitter can show.
            let seen = |random: &mut Random, distance: f32| {
                let edge = Vec2::ONE + 1.0 / Vec2::new(extent[0] as f32, extent[1] as f32);
                let ndc = Vec2::new(random.between(-edge.x, edge.x), random.between(-edge.y, edge.y));
                let half = match camera.projection {
                    Projection3D::Perspective { fov } => (fov.to_radians() * 0.5).tan() * distance,
                    Projection3D::Orthographic { height } => height * 0.5,
                };
                turned * Vec3::new(ndc.x * half * aspect, ndc.y * half, -distance)
            };
            let lights: Vec<_> = (0..MAX_LIGHTS)
                .map(|i| {
                    let distance = random.between(-3.0, 9.5).exp2();
                    let at = camera.position + seen(&mut random, distance) + random.point(Vec3::splat(distance * 0.3));
                    let range = random.between(-2.0, 6.0).exp2();
                    match i % 2 {
                        0 => lamp(at, Vec3::ONE, range),
                        _ => {
                            let outer = random.between(2.0, 89.0);
                            let way = random.rotation() * Vec3::Z;
                            spot(at, at + way, Vec3::ONE, range, [outer * 0.7, outer])
                        }
                    }
                })
                .collect();
            let points: Vec<Vec3> = (0..POINTS)
                .map(|i| {
                    if i % 2 == 0 {
                        // From before the first slice to behind the last one.
                        let distance = random.between(-4.3, 11.0).exp2();
                        return seen(&mut random, distance);
                    }
                    // Just inside of a light's reach, if that is in the view.
                    let light = &lights[random.below(lights.len())];
                    let out = random.rotation() * Vec3::Z;
                    let way = if light.kind == LIGHT_SPOT {
                        let axis = Vec3::from(light.direction);
                        let side = axis.cross(out).normalize();
                        Quat::from_axis_angle(side, light.cos_outer.acos() * random.between(0.9, 0.999)) * axis
                    } else {
                        out
                    };
                    Vec3::from(light.position) - camera.position + way * light.range * random.between(0.95, 0.9995)
                })
                .collect();
            stage.world.lights = lights;
            let encoder = stage.record(&rig, &[Step::LightMasks], |_, _| ());
            rig.device.submit(encoder);
            let masks: Vec<u32> = stage.buffer(&rig, &stage.scene.light_masks);

            let source = compose(&[
                COMMON,
                TYPES,
                "@group(0) @binding(0) var<storage, read> points: array<vec4<f32>>;
                 @group(0) @binding(1) var<storage, read_write> found: array<u32>;
                 @group(0) @binding(2) var<uniform> froxel: GpuFroxelView;",
                FROXEL_GRID,
                "@compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
                     found[id.x] = froxel_of(points[id.x].xyz);
                 }",
            ]);
            let given: Vec<f32> = points.iter().flat_map(|p| p.extend(0.0).to_array()).collect();
            let froxel = horizon_gpu::BindGroupEntry { binding: 2, resource: stage.scene.froxel_view.as_entire_binding() };
            let froxels = probe(&rig, &source, &given, POINTS, &[froxel], POINTS as u32 / 64);

            let project = crate::view::view_projection(&camera, aspect, Vec2::ZERO).as_dmat4();
            let edge = 1.0 + 1.0 / DVec2::new(extent[0].into(), extent[1].into());
            let (mut inside, mut arrive, mut listed, mut used) = (0, 0u64, 0u64, [false; 24]);
            for (point, froxel) in points.iter().zip(froxels) {
                let clip = project * point.as_dvec3().extend(1.0);
                let ndc = clip.truncate() / clip.w;
                let distance = -(turned.conjugate() * *point).z;
                if distance < camera.near || ndc.x.abs() > edge.x || ndc.y.abs() > edge.y {
                    continue;
                }
                inside += 1;
                let froxel = froxel.to_bits() as usize;
                used[froxel / (16 * 9)] = true;
                let words = &masks[froxel * 32..][..32];
                listed += u64::from(words.iter().map(|w| w.count_ones()).sum::<u32>());
                for (i, light) in stage.world.lights.iter().enumerate() {
                    let at = Vec3::from(light.position).as_dvec3() - camera.position.as_dvec3();
                    if arriving(light, at - point.as_dvec3()) > 0.0 {
                        arrive += 1;
                        assert!(
                            words[i / 32] >> (i % 32) & 1 == 1,
                            "{} view {number}: froxel {froxel} at {point} lacks light {i}, {light:?}",
                            rig.name
                        );
                    }
                }
            }
            println!(
                "{} view {number}: {inside} points in {} slices, {:.1} of 1,024 lights arrive and {:.1} are listed",
                rig.name,
                used.iter().filter(|u| **u).count(),
                arrive as f64 / f64::from(inside),
                listed as f64 / f64::from(inside)
            );
            assert!(inside > 8_000 && arrive > 20_000);
            assert!(used.iter().all(|u| *u) || matches!(camera.projection, Projection3D::Orthographic { .. }));
            assert!(listed < arrive * 4, "the lists are tight enough to be of use");
        }
    });
}

/// GGX, Smith and Schlick as the papers write them.
pub mod reference {
    use super::*;

    pub fn alpha(roughness: f64) -> f64 {
        (roughness * roughness).max(0.002)
    }
    fn lambda(cos: f64, a: f64) -> f64 {
        let tan2 = (1.0 - cos * cos).max(0.0) / (cos * cos);
        ((1.0 + a * a * tan2).sqrt() - 1.0) * 0.5
    }
    fn g2(n_l: f64, n_v: f64, a: f64) -> f64 {
        1.0 / (1.0 + lambda(n_l, a) + lambda(n_v, a))
    }
    /// `D G / (4 n_l n_v)`
    fn lobe(n_h: f64, n_l: f64, n_v: f64, a: f64) -> f64 {
        // With 1 - n_h² the usual form loses its digits at a highlight's peak, also in 64 bits only a little.
        let d = n_h * n_h * (a * a - 1.0) + 1.0;
        a * a / (PI * d * d) * g2(n_l, n_v, a) / (4.0 * n_l * n_v)
    }

    /// The two numbers of the table, from a grid over the normals of the microfacets.
    pub fn table(n_v: f64, a: f64) -> DVec2 {
        const RINGS: usize = 1_500;
        const TURNS: usize = 256;
        let v = DVec3::new((1.0 - n_v * n_v).sqrt(), 0.0, n_v);
        let mut sum = DVec2::ZERO;
        for ring in 0..RINGS {
            // Rings lie closer together for facets that stand upright, which an eye near the surface sees most.
            let t = 1.0 - (ring as f64 + 0.5) / RINGS as f64;
            let (left, dense) = (t.powi(4), 4.0 * t.powi(3));
            let c = (left / (1.0 + (a * a - 1.0) * (1.0 - left))).sqrt();
            let s = (1.0 - c * c).sqrt();
            for turn in 0..TURNS {
                let phi = (turn as f64 + 0.5) * PI / TURNS as f64;
                let h = DVec3::new(s * phi.cos(), s * phi.sin(), c);
                let v_h = v.dot(h);
                let l_z = 2.0 * v_h * h.z - v.z;
                if v_h > 0.0 && l_z > 0.0 {
                    let part = dense * g2(l_z, n_v, a) * v_h / (n_v * c);
                    let grazing = (1.0 - v_h).powi(5);
                    sum += part * DVec2::new(1.0 - grazing, grazing);
                }
            }
        }
        sum / (RINGS * TURNS) as f64
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Surface {
        pub normal: DVec3,
        pub to_eye: DVec3,
        pub color: DVec3,
        pub metallic: f64,
        pub roughness: f64,
        pub coat: f64,
        pub coat_roughness: f64,
        pub table: DVec2,
        pub coat_table: DVec2,
    }

    impl Surface {
        pub fn n_v(&self) -> f64 {
            self.normal.dot(self.to_eye).clamp(1e-3, 1.0)
        }
        pub fn f0(&self) -> DVec3 {
            DVec3::splat(0.04).lerp(self.color, self.metallic)
        }
        /// What all bounces return of light from everywhere.
        fn returned(&self, f0: DVec3) -> DVec3 {
            let bounce = |f0: f64| f0 * self.table.x + self.table.y;
            let once = DVec3::new(bounce(f0.x), bounce(f0.y), bounce(f0.z));
            once + once * f0 * (1.0 - bounce(1.0)) / bounce(1.0)
        }
        pub fn reflected(&self) -> DVec3 {
            let (dielectric, metal) = (self.returned(DVec3::splat(0.04)), self.returned(self.color));
            (dielectric * (1.0 - self.metallic) + metal * self.metallic).min(DVec3::ONE)
        }
        fn boost(&self) -> DVec3 {
            self.reflected() / (self.f0() * self.table.x + self.table.y)
        }
        pub fn diffuse(&self) -> DVec3 {
            self.color * (1.0 - self.metallic) * (1.0 - self.returned(DVec3::splat(0.04)))
        }
        fn coat_boost(&self) -> f64 {
            1.0 + 0.04 * (1.0 / (self.coat_table.x + self.coat_table.y) - 1.0)
        }
        pub fn coat_reflected(&self) -> f64 {
            self.coat * (0.04 * self.coat_table.x + self.coat_table.y) * self.coat_boost()
        }

        pub fn answer(&self, l: DVec3, spread: f64) -> DVec3 {
            let n_l = self.normal.dot(l).min(1.0);
            if n_l <= 0.0 {
                return DVec3::ZERO;
            }
            let h = (self.to_eye + l).normalize();
            let schlick = |f0: DVec3| f0 + (1.0 - f0) * (1.0 - self.to_eye.dot(h).clamp(0.0, 1.0)).powi(5);
            let wide = |roughness| (alpha(roughness) + spread * 0.5).min(1.0);
            let facets = |a| lobe(self.normal.dot(h), n_l, self.n_v(), a);
            let base = self.diffuse() / PI + facets(wide(self.roughness)) * self.boost() * schlick(self.f0());
            let coat = self.coat * facets(wide(self.coat_roughness)) * self.coat_boost() * schlick(DVec3::splat(0.04));
            (base * (1.0 - self.coat_reflected()) + coat) * n_l
        }
    }
}

/// The table that a frame left in `Light`.
fn table_of(rig: &Rig, stage: &mut Stage) -> horizon_gpu::TextureView {
    let encoder = stage.record(rig, &[Step::LightMasks], |_, _| ());
    rig.device.submit(encoder);
    stage.passes.light.table.clone()
}
fn small(rig: &Rig) -> Stage {
    Stage::new(rig, gi_view([64, 64], Camera::default(), GiMode::Off))
}

/// `answer` on random surfaces, eyes and lights, and the table against an integral that is taken in another way.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn brdf_matches_cpu_reference() {
    const CASES: usize = 65_536;
    Rig::each(module_path!(), "brdf_matches_cpu_reference", |rig| {
        let mut random = Random(41);
        let mut cases = vec![];
        let mut given: Vec<f32> = vec![];
        for i in 0..CASES {
            let normal = random.rotation() * Vec3::Z;
            let mut above = || loop {
                let way = random.rotation() * Vec3::Z;
                if way.dot(normal) > 0.01 {
                    return way.normalize();
                }
            };
            let to_eye = above();
            let mut l = above();
            if i % 3 == 0 {
                // Close to the mirrored way, where smooth surfaces have all of their light.
                let mirrored = 2.0 * normal.dot(to_eye) * normal - to_eye;
                l = (mirrored + random.point(Vec3::splat(0.05))).normalize();
            }
            let color = Vec3::new(random.unit(), random.unit(), random.unit());
            let [metallic, roughness, coat_roughness] = [(); 3].map(|_| random.unit());
            let coat = if i % 2 == 0 { 0.0 } else { random.unit() };
            let spread = if i % 4 < 2 { 0.0 } else { random.between(0.0, 0.5) };
            let mut table = || {
                let y = random.between(0.0, 0.3);
                Vec2::new(random.between(0.2, 0.99 - y), y)
            };
            let (table, coat_table) = (table(), table());
            given.extend(normal.extend(metallic).to_array());
            given.extend(to_eye.extend(roughness).to_array());
            given.extend(l.extend(spread).to_array());
            given.extend(color.extend(coat).to_array());
            given.extend([table.x, table.y, coat_table.x, coat_table.y]);
            given.extend([coat_roughness, 0.0, 0.0, 0.0]);
            let surface = reference::Surface {
                // A smooth highlight feels the last bits of a length that isn't quite 1.
                normal: normal.as_dvec3().normalize(),
                to_eye: to_eye.as_dvec3().normalize(),
                color: color.as_dvec3(),
                metallic: metallic.into(),
                roughness: roughness.into(),
                coat: coat.into(),
                coat_roughness: coat_roughness.into(),
                table: table.as_dvec2(),
                coat_table: coat_table.as_dvec2(),
            };
            cases.push((surface, l.as_dvec3().normalize(), f64::from(spread)));
        }
        let source = compose(&[
            "@group(0) @binding(0) var<storage, read> given: array<array<vec4<f32>, 6>>;
             @group(0) @binding(1) var<storage, read_write> found: array<vec4<f32>>;",
            BRDF,
            "@compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
                 let g = given[id.x];
                 let s = lit_of(g[0].xyz, g[1].xyz, g[3].rgb, g[0].w, g[1].w, g[3].w, g[5].x, g[4].xy, g[4].zw);
                 found[id.x] = vec4<f32>(answer(s, g[2].xyz, g[2].w), 0.0);
             }",
        ]);
        let found = probe(&rig, &source, &given, CASES * 4, &[], CASES as u32 / 64);
        let mut errors: Vec<f64> = vec![];
        for (at, ((surface, l, spread), found)) in cases.iter().zip(found.as_chunks::<4>().0).enumerate() {
            let found = Vec3::new(found[0], found[1], found[2]).as_dvec3();
            let expected = surface.answer(*l, *spread);
            let error = ((found - expected).abs() / (expected.abs() + 1e-4)).max_element();
            assert!(error < 0.01, "{} case {at}: {found} is not {expected} of {surface:?} for {l}", rig.name);
            errors.push(error);
        }
        errors.sort_by(f64::total_cmp);
        println!("{}: median error {:.1e}, 99% {:.1e}, largest {:.1e}", rig.name, errors[CASES / 2], errors[CASES * 99 / 100], errors[CASES - 1]);
        assert!(errors[CASES * 99 / 100] < 1e-4);

        let mut stage = small(&rig);
        let table = table_of(&rig, &mut stage);
        let table = texels(&rig, &table);
        let mut worst = 0f64;
        for y in [0, 3, 8, 16, 24, 31] {
            for x in [1, 4, 10, 18, 26, 31] {
                let n_v = (x as f64 / 31.0).powi(2);
                let expected = reference::table(n_v, reference::alpha(y as f64 / 31.0));
                let found = table[y * 32 + x].truncate().as_dvec2();
                worst = worst.max((found - expected).abs().max_element());
                assert!((found - expected).abs().max_element() < 0.004, "{} {x} {y}: {found}, not {expected}", rig.name);
            }
        }
        println!("{}: the table is at most {worst:.1e} off", rig.name);
    });
}

/// White surfaces in white light from everywhere are white: the sum of all light that `answer` returns, and
/// the lit image of spheres under a white sky.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn white_furnace_loses_under_2_percent() {
    const ROUGH: usize = 21;
    const ANGLES: usize = 16;
    Rig::each(module_path!(), "white_furnace_loses_under_2_percent", |rig| {
        let mut stage = small(&rig);
        let table = table_of(&rig, &mut stage);
        // Metallic, coat and the coat's roughness.
        let kinds = [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.4], [1.0, 1.0, 1.0]];
        let mut cases = vec![];
        let mut given = vec![];
        for kind in kinds {
            for i in 0..ROUGH * ANGLES {
                let (rough, angle) = ((i % ROUGH) as f32 / (ROUGH - 1) as f32, (i / ROUGH) as f32);
                let n_v = 0.02 + 0.98 * angle / (ANGLES - 1) as f32;
                cases.push((kind, rough, n_v));
                given.extend([kind[0], kind[1], kind[2], 0.0, rough, n_v, 0.0, 0.0]);
            }
        }
        // Three ways to choose a direction share the work: by the cosine, and by the visible facets of both layers.
        let source = compose(&[
            "@group(0) @binding(0) var<storage, read> given: array<array<vec4<f32>, 2>>;
             @group(0) @binding(1) var<storage, read_write> found: array<vec4<f32>>;
             @group(0) @binding(2) var table: texture_2d<f32>;
             @group(0) @binding(3) var linear: sampler;",
            BRDF,
            "fn chosen(v: vec3<f32>, l: vec3<f32>, alpha: f32) -> f32 {
                 if l.z <= 0.0 { return 0.0; }
                 let h = normalize(v + l);
                 let a2 = alpha * alpha;
                 let off = cross(vec3<f32>(0.0, 0.0, 1.0), h);
                 let d = h.z * h.z * a2 + dot(off, off);
                 return a2 / (PI * d * d) * 0.5 / (v.z + sqrt(a2 + (1.0 - a2) * v.z * v.z));
             }
             fn choose(v: vec3<f32>, u: vec2<f32>, alpha: f32) -> vec3<f32> {
                 let vs = normalize(vec3<f32>(alpha * v.xy, v.z));
                 let z = (1.0 - u.x) * (1.0 + vs.z) - vs.z;
                 let side = sqrt(clamp(1.0 - z * z, 0.0, 1.0));
                 let hs = vec3<f32>(side * cos(u.y), side * sin(u.y), z) + vs;
                 return reflect(-v, normalize(vec3<f32>(alpha * hs.xy, max(hs.z, 1.0e-6))));
             }
             @compute @workgroup_size(1) fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
                 const N = 8192u;
                 let g = given[id.x];
                 let n_v = g[1].y;
                 let v = vec3<f32>(sqrt(1.0 - n_v * n_v), 0.0, n_v);
                 let base = textureSampleLevel(table, linear, table_place(n_v, g[1].x), 0.0).xy;
                 let coat = textureSampleLevel(table, linear, table_place(n_v, g[0].z), 0.0).xy;
                 let s = lit_of(vec3<f32>(0.0, 0.0, 1.0), v, vec3<f32>(1.0), g[0].x, g[1].x, g[0].y, g[0].z, base, coat);
                 var sum = 0.0;
                 for (var i = 0u; i < N; i++) {
                     let u = vec2<f32>((f32(i) + 0.5) / f32(N), 2.0 * PI * f32(reverseBits(i)) * 2.3283064e-10);
                     var ways = array<vec3<f32>, 3>(vec3<f32>(0.0), choose(v, u, s.alpha), choose(v, u, s.coat_alpha));
                     ways[0] = vec3<f32>(sqrt(u.x) * cos(u.y), sqrt(u.x) * sin(u.y), sqrt(1.0 - u.x));
                     for (var k = 0u; k < 3u; k++) {
                         let l = ways[k];
                         if l.z <= 0.0 { continue; }
                         sum += answer(s, l, 0.0).x / (l.z / PI + chosen(v, l, s.alpha) + chosen(v, l, s.coat_alpha));
                     }
                 }
                 found[id.x] = vec4<f32>(sum / f32(N), 0.0, 0.0, 0.0);
             }",
        ]);
        let sampler = linear_sampler(&rig.gpu);
        let more = [
            horizon_gpu::BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&table) },
            horizon_gpu::BindGroupEntry { binding: 3, resource: BindingResource::Sampler(&sampler) },
        ];
        let found = probe(&rig, &source, &given, cases.len() * 4, &more, cases.len() as u32);
        let mut wrong = vec![];
        for (kind, cases) in kinds.iter().zip(cases.chunks(ROUGH * ANGLES).zip(found.chunks(ROUGH * ANGLES * 4))) {
            let (mut least, mut most) = (f32::MAX, f32::MIN);
            for ((_, rough, n_v), found) in cases.0.iter().zip(cases.1.iter().step_by(4)) {
                (least, most) = (least.min(*found), most.max(*found));
                if (found - 1.0).abs() > 0.02 {
                    wrong.push(format!("{kind:?}, roughness {rough}, n_v {n_v}: {found}"));
                }
            }
            println!("{} metallic, coat, its roughness {kind:?}: {least:.4} to {most:.4} of the light returns", rig.name);
        }
        assert!(wrong.is_empty(), "{} of {}: {:?}", wrong.len(), cases.len(), &wrong[..wrong.len().min(12)]);

        // The same in the image, where the sky's light comes from its maps.
        let camera = looking(Vec3::new(0.0, 0.0, 9.0), Vec3::ZERO);
        let mut stage = Stage::new(&rig, gi_view([960, 540], camera, GiMode::Sky));
        let ball = stage.cook(&primitives::sphere(1.0, 48));
        for (row, kind) in kinds.into_iter().enumerate() {
            for column in 0..8 {
                let material = GpuMaterial {
                    metallic: kind[0],
                    roughness: column as f32 / 7.0,
                    clearcoat: kind[1],
                    clearcoat_roughness: kind[2],
                    // The other classes have no coat.
                    shader_class: if kind[1] > 0.0 { CLASS_CLEARCOAT } else { 0 },
                    ..Default::default()
                };
                let at = Vec3::new(column as f32 * 2.1 - 7.35, row as f32 * 2.0 - 5.0, 0.0);
                stage.place(ball, at, Quat::IDENTITY, Vec3::ONE, material);
            }
        }
        const SKY: f32 = 1_000.0;
        stage.world.environment = GpuEnvironment {
            flags: SKY_COLOR | 0xff_ffff << SKY_COLOR_SHIFT,
            sky_intensity: SKY,
            gi_intensity: 1.0,
            gi_mode: GiMode::Sky as u32,
            ..Default::default()
        };
        stage.settle(&rig);
        let shot = stage.shoot(&rig);
        let mut covered = 0;
        let (mut least, mut most) = (f32::MAX, f32::MIN);
        for (light, depth) in shot.hdr.iter().zip(&shot.depth) {
            if *depth == 0.0 {
                assert_eq!(*light, Vec3::splat(SKY), "the sky itself");
                continue;
            }
            covered += 1;
            (least, most) = (least.min(light.min_element()), most.max(light.max_element()));
        }
        println!("{} image: {covered} px between {:.4} and {:.4} of the sky", rig.name, least / SKY, most / SKY);
        assert!(covered > 100_000);
        assert!(least > SKY * 0.98 && most < SKY * 1.02);
    });
}

fn blocks(stage: &mut Stage) {
    let block = stage.cook(&primitives::cuboid(Vec3::ONE));
    let mut put = |at: [f32; 3], size: [f32; 3], preset: PrototypePreset| {
        stage.place(block, at.into(), Quat::IDENTITY, size.into(), preset.material());
    };
    put([0.0, -0.25, 0.0], [40.0, 0.5, 40.0], PrototypePreset::Slate);
    put([-1.0, 1.5, -6.0], [12.0, 3.0, 0.4], PrototypePreset::Putty);
    put([-6.8, 1.0, -2.5], [0.4, 2.0, 6.6], PrototypePreset::Putty);
    put([-4.4, 0.5, -4.6], [2.0, 1.0, 2.0], PrototypePreset::Orange);
    put([-4.4, 1.25, -5.1], [2.0, 0.5, 1.0], PrototypePreset::Orange);
    put([4.6, 0.75, -4.4], [1.5, 1.5, 1.5], PrototypePreset::Blue);
    put([5.6, 0.25, -1.0], [2.0, 0.5, 1.0], PrototypePreset::Red);
}

pub fn bumpy(mut mesh: TriMesh, bump: impl Fn(Vec3) -> Vec3) -> TriMesh {
    mesh.positions.iter_mut().for_each(|p| *p += bump(*p));
    weld::fill_normals(&mut mesh);
    mesh
}

/// Blocks in the prototype materials, and cooked meshes among them: a metal ball, a lacquered one, a rock and a knot of
/// waves.
pub fn set_scene(stage: &mut Stage) {
    fn waves(p: Vec3, often: f32) -> f32 {
        (p.x * often).sin() * (p.y * often + 1.0).sin() * (p.z * often + 2.0).sin()
    }
    let ball = stage.cook(&primitives::sphere(1.0, 96));
    let rock = stage.cook(&bumpy(primitives::sphere(1.0, 128), |p| p * (0.2 * waves(p, 5.0) + 0.05 * waves(p, 23.0))));
    let column = stage.cook(&bumpy(primitives::sphere(1.0, 128), |p| {
        let turn = p.y * 7.0;
        Vec3::new(p.x, 0.0, p.z) * (0.18 * (3.0 * p.z.atan2(p.x) + turn).cos()) + Vec3::Y * p.y * 0.8
    }));
    let of = |r, g, b, metallic, roughness| GpuMaterial { base_color: [r, g, b, 1.0], metallic, roughness, ..Default::default() };
    let gold = of(1.0, 0.71, 0.29, 1.0, 0.22);
    let lacquer = GpuMaterial { shader_class: CLASS_CLEARCOAT, clearcoat: 1.0, clearcoat_roughness: 0.05, ..of(0.45, 0.02, 0.02, 0.0, 0.6) };
    stage.place(ball, Vec3::new(-1.7, 0.8, -2.6), Quat::IDENTITY, Vec3::splat(0.8), gold);
    stage.place(ball, Vec3::new(2.5, 0.6, -0.9), Quat::IDENTITY, Vec3::splat(0.6), lacquer);
    stage.place(rock, Vec3::new(0.5, 0.9, -1.4), Quat::from_rotation_y(0.7), Vec3::splat(0.95), of(0.55, 0.5, 0.44, 0.0, 0.75));
    stage.place(column, Vec3::new(2.3, 1.7, -4.2), Quat::IDENTITY, Vec3::splat(1.0), of(0.85, 0.85, 0.85, 0.0, 0.35));
    blocks(stage);
}

pub fn three_lights(strength: f32) -> Vec<GpuLight> {
    vec![
        lamp(Vec3::new(-3.6, 2.2, -3.0), Vec3::new(1.0, 0.45, 0.12) * strength, 9.0),
        spot(Vec3::new(5.0, 4.5, 1.5), Vec3::new(2.4, 0.8, -3.6), Vec3::new(0.25, 0.5, 1.0) * strength * 6.0, 14.0, [14.0, 24.0]),
        lamp(Vec3::new(0.8, 0.5, 0.6), Vec3::new(0.25, 1.0, 0.45) * strength * 0.35, 5.0),
    ]
}

/// Sun, three lights and light from everywhere on every kind of surface: each pixel against the plan's formulas in 64
/// bits, from the G-buffer that lighting reads.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn deferred_image_matches_cpu_reference() {
    Rig::each(module_path!(), "deferred_image_matches_cpu_reference", |rig| {
        let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
        for projection in [eye.projection, Projection3D::Orthographic { height: 8.0 }] {
            let mut stage = Stage::new(&rig, gi_view([640, 360], Camera { projection, ..eye }, GiMode::Off));
            set_scene(&mut stage);
            stage.world.lights = three_lights(400.0);
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_from(35.0, 60.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0, 90.0, 70.0],
                ambient: [2.0, 3.0, 5.0],
                ..Default::default()
            };
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let table = texels(&rig, &stage.passes.light.table);
            let expected = expected_light(&stage, &shot, &table);
            let mut errors: Vec<_> = (0..expected.len())
                .filter(|i| shot.depth[*i] > 0.0)
                .map(|i| {
                    let found = shot.hdr[i].as_dvec3();
                    (((found - expected[i]).abs() / (expected[i].abs() + 0.05)).max_element(), i)
                })
                .collect();
            errors.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (count, (worst, at)) = (errors.len(), errors[errors.len() - 1]);
            println!(
                "{} {projection:?}: {count} px, median {:.1e}, 99.9% {:.1e}, largest {worst:.1e} at {:?}: {} for {}",
                rig.name, errors[count / 2].0, errors[count * 999 / 1000].0, [at as u32 % shot.size[0], at as u32 / shot.size[0]], shot.hdr[at], expected[at],
            );
            assert!(count > 100_000);
            assert!(shot.params.iter().filter(|p| **p >> 16 & 255 == 255).count() > 1_000, "there is clear coat in it");
            assert!(errors[count * 999 / 1000].0 < 0.01);
            assert!(worst < 0.05);
            // Each light does something here, so none of them could go missing.
            for light in 0..3 {
                let kept = stage.world.lights[light];
                stage.world.lights[light].color = [0.0; 3];
                let without = stage.shoot(&rig);
                stage.world.lights[light] = kept;
                let changed = without.hdr.iter().zip(&shot.hdr).filter(|(a, b)| (**b - **a).max_element() > 1.0).count();
                assert!(changed > 1_000, "light {light} changes {changed} px");
            }
        }
    });
}

/// Whatever a filter does from frame to frame, TAA hides it, and everybody who plays without TAA sees it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_still_picture_without_taa_stays_as_it_is() {
    Rig::each(module_path!(), "a_still_picture_without_taa_stays_as_it_is", |rig| {
        let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
        let mut stage = Stage::new(&rig, gi_view([640, 360], eye, GiMode::Off));
        stage.world.views[0].settings.taa = false;
        set_scene(&mut stage);
        stage.world.lights = three_lights(400.0);
        stage.world.lights.iter_mut().for_each(|light| light.shadow = LIGHT_CASTS_SHADOWS);
        stage.world.environment = GpuEnvironment {
            sun_direction: sun_from(35.0, 60.0),
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [100.0, 90.0, 70.0],
            ambient: [2.0, 3.0, 5.0],
            flags: SUN_SHADOWS,
            ..Default::default()
        };
        stage.settle(&rig);
        // Until every page of the shadows is drawn.
        for _ in 0..40 {
            stage.shoot(&rig);
        }
        let first = stage.shoot(&rig).hdr;
        for frame in 1..=8 {
            let now = stage.shoot(&rig).hdr;
            let swings = now.iter().zip(&first).filter(|(a, b)| (**a - **b).abs().max_element() > 0.01 * b.max_element()).count();
            println!("{} after {frame} frames {swings} of {} px are others", rig.name, now.len());
            assert_eq!(swings, 0);
        }
    });
}

/// A leaf, polished things and rough ones between lamps with shadows, under a sun with a shadow, once all of it has settled.
fn leaf_and_lamps(rig: &Rig, lamps: Vec<GpuLight>) -> Stage {
    let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
    let mut stage = Stage::new(rig, gi_view([640, 360], eye, GiMode::Off));
    stage.world.views[0].settings.taa = false;
    set_scene(&mut stage);
    let mut leaf = primitives::plane(1.5, 4);
    leaf.slots[0].raster = horizon_nanite::mesh3d::RasterClass::Masked;
    let leaf = stage.cook(&leaf);
    let green = GpuMaterial {
        base_color: [0.2, 0.5, 0.1, 1.0],
        roughness: 1.0,
        shader_class: CLASS_FOLIAGE,
        flags: MATERIAL_TWO_SIDED,
        reserved: [0.6, 0.0, 0.0, 0.0],
        ..Default::default()
    };
    stage.place(leaf, Vec3::new(2.6, 1.6, 0.0), Quat::from_rotation_x(0.6), Vec3::ONE, green);
    stage.world.lights = lamps;
    stage.world.lights.iter_mut().for_each(|light| light.shadow = LIGHT_CASTS_SHADOWS);
    stage.world.environment = GpuEnvironment {
        sun_direction: sun_from(35.0, 60.0),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [100.0, 90.0, 70.0],
        ambient: [2.0, 3.0, 5.0],
        flags: SUN_SHADOWS,
        ..Default::default()
    };
    stage.settle(rig);
    // Until every page of the shadows is drawn.
    for _ in 0..40 {
        stage.shoot(rig);
    }
    stage
}

impl Stage {
    /// From here on each pixel asks for its lamps by itself. With `all` tiles also keep every lamp of their froxels, those whose
    /// light can't arrive too.
    fn ask_alone(&mut self, rig: &Rig, all: bool) {
        let light = &mut self.passes.light;
        let made = |counts: bool| {
            let [all, counts] = [all, counts].map(|on| f64::from(u8::from(on)));
            let counts = ("COUNTS_READS", counts);
            let bits = compute(&rig.gpu, BITS, &light.layouts[BITS], &[("ALL_LAMPS", all), ("EACH_ASKS", 1.0), counts]);
            Shadowed { lit: lit(&rig.gpu, &light.layouts, &[counts]), bits }
        };
        let (still, counting) = (made(false), made(true));
        light.still = still;
        light.tried = Some(([0, 1, 0], counting, lit(&rig.gpu, &light.layouts, PLAIN)));
    }
}

/// How many pixels of two pictures aren't the same but for rounding. Says of the first few where they are and what they are.
///
/// A picture has 16 bits for each colour, whose steps are up to a 1024th of the number. Two shaders that work out the same in
/// another order may end up on two sides of one.
fn others(of: &[Vec3], than: &[Vec3]) -> usize {
    let off = |(_, (a, b)): &(usize, (&Vec3, &Vec3))| (**a - **b).abs().cmpgt(a.max(**b) / 1000.0 + 1e-5).any();
    let found: Vec<_> = of.iter().zip(than).enumerate().filter(off).collect();
    found.iter().take(12).for_each(|(i, (a, b))| println!("pixel {i} is {a} and {b}"));
    found.len()
}

/// Whether two pictures are the same but for one pixel that is up to 0.2 % brighter or darker. One pixel of `leaf_and_lamps` comes
/// out one or two steps of its 16 bits apart now and then, also when the same picture is drawn twice in the same way. Why isn't
/// known, but it is always that one, so a second pixel or a larger step is a fault.
fn same_but_for_one(of: &[Vec3], than: &[Vec3]) -> bool {
    let far = |(a, b): (&Vec3, &Vec3)| (*a - *b).abs().cmpgt(a.max(*b) / 500.0 + 1e-5).any();
    others(of, than) <= 1 && !of.iter().zip(than).any(far)
}

/// The buffer has the places that the shader has, in its order, and all of them lie in the unit disk.
#[test]
fn places_of_the_filter_are_those_of_the_shader() {
    let places = filter_places();
    assert_eq!(places.len(), 80);
    assert_eq!((places[0], places[15], places[16], places[79]), ([-0.3926, -0.3614], [-0.4207, 0.6166], [-0.4289, -0.6815], [0.3423, 0.1250]));
    assert!(places.iter().all(|[x, y]| x * x + y * y < 1.0));
}

/// More lamps than a froxel has pixels in a row, round ones and cones, some of them behind what they would shine on.
fn many_lamps() -> Vec<GpuLight> {
    let mut lamps = three_lights(400.0);
    // Even steps of the golden ratio and its powers spread points over a room without a pattern.
    let spread = |i: u32, by: f32| (i as f32 * by).fract();
    for i in 0..60 {
        let at = Vec3::new(spread(i, 0.819) * 12.0 - 6.0, spread(i, 0.671) * 4.0 - 0.3, spread(i, 0.549) * 12.0 - 8.0);
        let color = Vec3::new(1.0, 0.7, 0.3 + spread(i, 0.31) * 0.7) * 60.0;
        let range = 1.0 + spread(i, 0.23) * 4.0;
        let aim = at + Vec3::new(spread(i, 0.41) - 0.5, spread(i, 0.77) - 0.7, spread(i, 0.13) - 0.5);
        let wide = 12.0 + spread(i, 0.93) * 90.0;
        lamps.push(if i % 2 == 0 { lamp(at, color, range) } else { spot(at, aim, color, range * 1.5, [wide * 0.6, wide]) });
    }
    lamps
}

/// The ways that only change where shadows are read from, or how much memory a tile has for its questions, draw the same picture,
/// pixel by pixel, but for the one of [`same_but_for_one`]. With `sun_once` single pixels at the edges of the sun's shadow may be
/// others, one in a thousand at the most.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn other_ways_to_read_shadows_draw_the_same() {
    Rig::each(module_path!(), "other_ways_to_read_shadows_draw_the_same", |rig| {
        let shoot = |way: &str| {
            crate::trial::set(way).unwrap();
            leaf_and_lamps(&rig, many_lamps()).shoot(&rig)
        };
        let usual = shoot("");
        let few = usual.hdr.len() / 1_000;
        let ways = [
            ("", 0),
            ("uniform_views=0", 0),
            ("uniform_views=1", 0),
            ("uniform_views=2", 0),
            ("discard_others=1", 0),
            ("quick_lamps=1", 0),
            ("bits_apart=2", 0),
            ("sort_tiles=1", 0),
            ("sort_tiles=2", 0),
            ("filter_places=1", 0),
            ("hidden_sun=1", 0),
            ("bits_apart=2,hidden_sun=1", 0),
            ("shared_masks=0", 0),
            ("sun_once=1", few),
            // What is usual on Vulkan, and what is on DX12.
            ("bits_apart=0,uniform_views=3,filter_places=0", 0),
            ("bits_apart=2,uniform_views=3,filter_places=1", 0),
            ("bits_apart=2,uniform_views=3,filter_places=1,sun_once=1", few),
            // Last once more, which tells a way that draws something else from a card that does so after some time.
            ("", 0),
        ];
        let found = ways.map(|(way, most)| {
            let shot = shoot(way);
            // Whether another surface is seen there already, or the same surface has other light. No way changes what is seen.
            let seen = |shot: &Shot, i: usize| [shot.depth[i].to_bits(), shot.normal[i], shot.color[i], shot.params[i]];
            let surfaces: Vec<_> = (0..usual.hdr.len()).filter(|i| seen(&usual, *i) != seen(&shot, *i)).collect();
            println!("{}: `{way}` shows another surface in {} pixels", rig.name, surfaces.len());
            for i in surfaces.into_iter().take(12) {
                println!("pixel {i} is {:x?} and {:x?}, lit {} and {}", seen(&usual, i), seen(&shot, i), usual.hdr[i], shot.hdr[i]);
            }
            let off = others(&usual.hdr, &shot.hdr);
            (way, off, most, off <= most || same_but_for_one(&usual.hdr, &shot.hdr))
        });
        crate::trial::set("").unwrap();
        for (way, off, most, _) in found {
            println!("{}: `{way}` has {off} other pixels of {}, {most} at most", rig.name, usual.hdr.len());
        }
        assert!(found.iter().all(|(.., same)| *same), "{found:?}");
    });
}

/// Where a view has only the sun or only lamps, the shader that doesn't know of the other draws the same, and so it does right after
/// the sun has gone down and when it comes up again.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_shader_for_the_sun_or_for_lamps_alone_draws_the_same() {
    Rig::each(module_path!(), "a_shader_for_the_sun_or_for_lamps_alone_draws_the_same", |rig| {
        let shoot = |apart: f32| {
            crate::trial::BITS_APART.set(apart);
            let mut stage = leaf_and_lamps(&rig, many_lamps());
            let (lamps, both) = (std::mem::take(&mut stage.world.lights), stage.world.environment);
            let night = GpuEnvironment { flags: both.flags & !SUN_SHADOWS, sun_color: [0.0; 3], ..both };
            [(false, both), (true, night), (true, both)].map(|(lit, environment)| {
                stage.world.lights = if lit { lamps.clone() } else { vec![] };
                stage.world.environment = environment;
                for _ in 0..40 {
                    stage.shoot(&rig);
                }
                stage.shoot(&rig).hdr
            })
        };
        let [together, one, two] = [0.0, 1.0, 2.0].map(shoot);
        crate::trial::set("").unwrap();
        for (at, name) in ["the sun alone", "lamps alone", "both"].iter().enumerate() {
            let off = [&one, &two].map(|other| others(&together[at], &other[at]));
            println!("{}: {name}: {off:?} other pixels of {}", rig.name, together[at].len());
            assert_eq!(off, [0; 2], "{name}");
        }
    });
}

/// The leaf, lacquer and metal share a draw in the streamed daylight path.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn streamed_daylight_draw_preserves_leaf_transmission_and_coat() {
    Rig::each(module_path!(), "streamed_daylight_draw_preserves_leaf_transmission_and_coat", |rig| {
        crate::trial::set("").unwrap();
        let mut stage = leaf_and_lamps(&rig, vec![]);
        let settings = &mut stage.world.views[0].settings;
        settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
        settings.landscape_light = crate::LandscapeLight::Quality;
        settings.gi = GiMode::Sky;
        stage.world.environment.gi_mode = GiMode::Sky as u32;
        stage.settle(&rig);
        let reference = stage.shoot(&rig).hdr;
        assert!(!stage.passes.light.daylight.is_made());
        for mode in [1.0, 2.0] {
            crate::trial::DAY_DRAW.set(mode);
            let actual = stage.shoot(&rig).hdr;
            assert_eq!(stage.passes.light.daylight.is_made(), mode == 2.0);
            assert!(same_but_for_one(&reference, &actual), "daylight mode {mode}");
        }
        // The presence of a lamp must return even an already specialised view to regular lighting.
        stage.world.lights = three_lights(400.0);
        stage.settle(&rig);
        let lamps = stage.shoot(&rig).hdr;
        crate::trial::set("").unwrap();
        let usual = stage.shoot(&rig).hdr;
        assert!(usual.iter().zip(&reference).any(|(a, b)| (*a - *b).length() > 0.1));
        assert!(same_but_for_one(&usual, &lamps));
    });
}

/// A small fir in a storm, whose shadow lies where the wind has it.
fn add_fir(stage: &mut Stage, fir: &Arc<horizon_nanite::NaniteMesh>) {
    let handle = stage.world.meshes.len() as u32;
    stage.world.meshes.push((MeshHandle(handle), fir.clone()));
    let green = GpuMaterial { base_color: [0.2, 0.5, 0.1, 1.0], roughness: 1.0, ..Default::default() };
    stage.place(handle, Vec3::new(-0.6, 0.0, 0.6), Quat::IDENTITY, Vec3::splat(0.5), green);
    stage.world.instances.last_mut().unwrap().flags |= crate::wind::tests::swaying(9, 0);
    stage.world.wind = Wind { direction: Vec2::new(0.8, -0.6), strength: 1.0, time: 5.0, ..Default::default() };
}

/// The same under a small fir in a storm, whose shadow lies where the wind has it. Each read of the sun then looks for the plant too.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn other_ways_to_read_shadows_draw_the_same_under_a_plant() {
    Rig::each(module_path!(), "other_ways_to_read_shadows_draw_the_same_under_a_plant", |rig| {
        let fir = Arc::new(crate::shadow::tests::plant::fir());
        let shoot = |way: &str| {
            crate::trial::set(way).unwrap();
            let mut stage = leaf_and_lamps(&rig, three_lights(400.0));
            add_fir(&mut stage, &fir);
            stage.settle(&rig);
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            stage.shoot(&rig).hdr
        };
        let usual = shoot("");
        let few = usual.len() / 1_000;
        // With an upright shadow it is another picture, so there is something to find.
        let [upright, again, stored, apart, sorted, alone, once] =
            ["plant_shadows=0", "", "uniform_views=0", "bits_apart=2", "sort_tiles=1", "sort_tiles=2", "sun_once=1"].map(|way| others(&usual, &shoot(way)));
        crate::trial::set("").unwrap();
        println!("{}: others are {upright} pixels with an upright shadow, {again} in the same picture, {stored} with storage buffers, {apart} with a shader each, {sorted} and {alone} with sorted tiles and {once} with places projected together, of {}", rig.name, usual.len());
        assert!(upright > few * 2);
        assert!(again == 0 && stored == 0 && apart == 0 && sorted == 0 && alone == 0 && once <= few);
    });
}

/// Once a window has shown a scene, a part of what comes into it may be missing until its pipelines are there, but no frame waits for
/// one. Hex stood still for 13 seconds when the first plant was painted, because two shaders of the shadows were compiled right then.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_frame_waits_for_a_pipeline_after_the_first_one() {
    use horizon_graphics::pipeline_store::{compiled, compiled_here};
    Rig::each(module_path!(), "no_frame_waits_for_a_pipeline_after_the_first_one", |rig| {
        let fir = Arc::new(crate::shadow::tests::plant::fir());
        let add = |stage: &mut Stage, name: &str| match name {
            "a plant" => add_fir(stage, &fir),
            "lamps with shadows" => {
                stage.world.lights = three_lights(400.0);
                stage.world.lights.iter_mut().for_each(|light| light.shadow = LIGHT_CASTS_SHADOWS);
            }
            "the night" => {
                stage.world.environment.flags &= !SUN_SHADOWS;
                stage.world.environment.sun_color = [0.0; 3];
            }
            "a lake" => stage.world.waters.push(crate::water::Water { size: Vec3::new(6.0, 1.0, 6.0), ..Default::default() }),
            "grass" => {
                let samples = (0..21 * 21).map(|_| crate::grass::GrassField::sample(0.0, 1.0)).collect();
                stage.world.grass.push(crate::grass::GrassField { origin: Vec2::splat(-5.0), spacing: 0.5, size: [21; 2], samples, ..Default::default() });
            }
            "fog" => stage.world.environment.fog_density = 0.05,
            "a knitted ball" => {
                let more = stage.world.materials.len() as u32;
                stage.world.materials.push(GpuMaterialMore { weave: WEAVE_KNIT, fuzz: 1.0, ..Default::default() }.into());
                stage.world.materials[0] = stage.world.materials[0].with_more(KERNEL_DETAIL, CLASS_FABRIC, more);
            }
            "light probes" => {
                stage.world.views[0].settings.gi = GiMode::Probes;
                stage.world.environment.gi_mode = GiMode::Probes as u32;
                stage.world.light_probes.push(crate::gi::tests::volume(Vec3::new(-2.0, 0.0, -2.0), Vec3::new(2.0, 2.0, 2.0)));
            }
            _ => unreachable!("{name}"),
        };
        let mut waited = vec![];
        // In an editor any scene may come next, and a game only makes what it has.
        for (who, first) in [("an editor", First::Any), ("a game", First::World)] {
            let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
            let mut stage = Stage::new(&rig, gi_view([320, 180], eye, GiMode::Off));
            set_scene(&mut stage);
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_from(35.0, 60.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0, 90.0, 70.0],
                ambient: [2.0, 3.0, 5.0],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            stage.passes = Passes::begin(&rig.gpu);
            stage.passes.make(&rig.gpu, &mut stage.scene, &stage.world, &stage.world.views[0], first);
            let before = compiled_here();
            stage.shoot(&rig);
            println!("{}: the first frame of {who} compiled {} itself", rig.name, compiled_here() - before);
            for name in ["a plant", "lamps with shadows", "the night", "a lake", "grass", "fog", "a knitted ball", "light probes"] {
                add(&mut stage, name);
                let (began, here, all) = (std::time::Instant::now(), compiled_here(), compiled());
                let mut calm = 0;
                // A pass that is there may only then ask for the next one, so a few more frames follow.
                while calm < 5 && began.elapsed().as_secs() < 60 {
                    stage.shoot(&rig);
                    calm = if stage.passes.is_making() || stage.passes.light.apart.is_making() { 0 } else { calm + 1 };
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                let (here, all) = (compiled_here() - here, compiled() - all);
                println!("{}: {name} in {who}: {all} pipelines, {here} of them on the thread that draws", rig.name);
                assert_eq!(calm, 5, "{}: {name} in {who} is never finished", rig.name);
                if here > 0 {
                    waited.push((who, name, here));
                }
            }
        }
        assert!(waited.is_empty(), "{}: frames have waited for pipelines with {waited:?}", rig.name);
    });
}

/// While the shaders for the sun alone and for lamps alone are compiled, the one that knows of everything does their work. A scene that
/// goes over from it to them in the middle looks like one that has had them from the start, before that and afterwards.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn nobody_sees_that_a_shader_of_the_shadows_comes_later() {
    Rig::each(module_path!(), "nobody_sees_that_a_shader_of_the_shadows_comes_later", |rig| {
        let fir = Arc::new(crate::shadow::tests::plant::fir());
        for (name, plant) in [("a fir with sun and three lamps", true), ("many lamps", false)] {
            let shoot = |held: [bool; 2]| {
                crate::trial::BITS_APART.set(2.0);
                let mut stage = leaf_and_lamps(&rig, if plant { three_lights(400.0) } else { many_lamps() });
                if plant {
                    add_fir(&mut stage, &fir);
                }
                // The stage has drawn already, with shaders that waited for nobody.
                stage.passes.light.apart = Apart::default();
                held.map(|held| {
                    stage.passes.light.apart.held = held;
                    for _ in 0..40 {
                        stage.shoot(&rig);
                    }
                    (stage.shoot(&rig).hdr, stage.passes.light.apart.made.len())
                })
            };
            let [usual, later] = [[false, false], [true, false]].map(shoot);
            crate::trial::set("").unwrap();
            let made = [usual[0].1, later[0].1, later[1].1];
            assert!(made[0] > 1 && made[1] == 0 && made[2] > 1, "{}: {name} made {made:?}", rig.name);
            println!("{}: {name}: before and after the change of {} pixels", rig.name, usual[0].0.len());
            for (when, at) in [("before", 0), ("after", 1)] {
                assert!(same_but_for_one(&usual[at].0, &later[at].0), "{}: {name}, other pixels {when} the change", rig.name);
            }
        }
    });
}

/// Tiles that find their own lamps light every pixel as those that go over all lamps of their froxels, with small lamps, narrow
/// cones and lamps behind what they would shine on. Those that share their reads as well differ at edges of shadows only, and read less.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_tile_finds_all_lamps_that_light_it() {
    Rig::each(module_path!(), "a_tile_finds_all_lamps_that_light_it", |rig| {
        let shoot = |(all, each): (bool, bool)| {
            let mut stage = leaf_and_lamps(&rig, many_lamps());
            if each {
                stage.ask_alone(&rig, all);
            }
            let picture = stage.shoot(&rig).hdr;
            let counts = stage.light_counts(&rig);
            // Lamps that a whole tile agrees about are among those that 4 x 4 pixels agree about.
            let [asking, calm, tile] = [4, 5, 6].map(|at| counts[at].mean);
            println!("{}: {asking} shadows for a pixel, 4 x 4 pixels agree about {calm} and a tile about {tile}", rig.name);
            assert!(tile > 0.0 && tile <= calm && calm < asking);
            (picture, counts[0].mean, counts[2].mean)
        };
        let [(plain, all, reads), (again, ..), (listed, few, _), (shared, _, fewer)] =
            [(true, true), (true, true), (false, true), (false, false)].map(shoot);
        println!("{}: {} px are others in the same picture again", rig.name, others(&plain, &again));
        let off = others(&plain, &listed);
        println!("{}: {off} of {} px are others, {all} lamps for a pixel in a froxel and {few} in a tile", rig.name, plain.len());
        assert!(same_but_for_one(&plain, &listed));
        assert!(few < all * 0.7);
        let sum = |picture: &[Vec3]| picture.iter().map(|p| f64::from(p.element_sum())).sum::<f64>();
        let apart = plain.iter().zip(&shared).map(|(a, b)| f64::from((*a - *b).abs().element_sum())).sum::<f64>();
        println!("{}: with shared reads {apart} of {} is others, {reads} reads for a pixel and then {fewer}", rig.name, sum(&plain));
        assert!(apart < sum(&plain) * 0.01);
        assert!(fewer < reads);
    });
}

/// A floor below a roof lies deep in the dark and asks nothing for the sun, and the picture stays the same, pixel by pixel.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_tile_below_a_roof_asks_nothing_for_the_sun() {
    Rig::each(module_path!(), "a_tile_below_a_roof_asks_nothing_for_the_sun", |rig| {
        let shoot = |hidden: f32| {
            crate::trial::HIDDEN_SUN.set(hidden);
            let eye = looking(Vec3::new(0.0, 2.6, 9.0), Vec3::new(0.0, 0.6, 0.0));
            let mut stage = Stage::new(&rig, gi_view([640, 360], eye, GiMode::Off));
            stage.world.views[0].settings.taa = false;
            let block = stage.cook(&primitives::cuboid(Vec3::ONE));
            let stone = GpuMaterial { base_color: [0.6, 0.6, 0.6, 1.0], roughness: 0.8, ..Default::default() };
            // The roof ends in front of the camera, so the picture has the edge of its shadow and some sunlight too. The wall 18 m away
            // has that edge near its top, and its tiles ask another level than their pixels do.
            for (at, size) in [
                ([0.0, -0.1, 0.0], [30.0, 0.2, 30.0]),
                ([0.0, 6.0, -3.0], [16.0, 0.3, 12.0]),
                ([1.0, 0.5, 2.0], [1.0, 1.0, 0.6]),
                ([0.0, 3.0, -9.5], [30.0, 6.0, 0.4]),
            ] {
                stage.place(block, at.into(), Quat::IDENTITY, size.into(), stone);
            }
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_from(65.0, 20.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0, 90.0, 70.0],
                ambient: [2.0, 3.0, 5.0],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            stage.settle(&rig);
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            let picture = stage.shoot(&rig).hdr;
            let reads = stage.light_counts(&rig)[2].mean;
            // Straight down, where nothing but the dark floor is seen.
            stage.world.views[0].camera = looking(Vec3::new(0.0, 2.0, -2.0), Vec3::new(0.0, 0.0, -2.9));
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            let below = stage.light_counts(&rig)[2].mean;
            stage.world.views[0].camera = eye;
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            // While the sun turns, not all levels are drawn for the same direction. Each step is a jump for the fine ones, which are drawn
            // anew at once, and the coarse ones follow later.
            let turning: Vec<_> = (1..=8)
                .map(|step| {
                    stage.world.environment.sun_direction = sun_from(65.0 - step as f32 * 0.7, 20.0 + step as f32);
                    stage.shoot(&rig).hdr
                })
                .collect();
            (picture, [reads, below], turning)
        };
        let [(usual, [reads, below], turning), (left, [fewer, fewer_below], turning_left)] = [0.0, 1.0].map(shoot);
        crate::trial::set("").unwrap();
        for (step, (a, b)) in turning.iter().zip(&turning_left).enumerate() {
            assert_eq!(others(a, b), 0, "{}: frame {step} of a sun that turns", rig.name);
        }
        let off = others(&usual, &left);
        println!("{}: {off} of {} px are others, {reads} reads for a pixel and then {fewer}", rig.name, usual.len());
        println!("{}: in the dark {below} reads for a pixel and then {fewer_below}", rig.name);
        assert_eq!(off, 0);
        // Much of the first picture is in the sun or turned away from it.
        assert!(fewer < reads * 0.95 && fewer_below < below * 0.5);
    });
}

/// Tiles without an edge of the sun's shadow don't look for one, and the picture stays the same but for a few pixels at the ends of
/// such edges.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn tiles_without_an_edge_ask_less_for_the_sun() {
    Rig::each(module_path!(), "tiles_without_an_edge_ask_less_for_the_sun", |rig| {
        let shoot = |each: bool| {
            crate::trial::SUN_TILES.set(1.0);
            // The lamp is out of reach of everything.
            let mut stage = leaf_and_lamps(&rig, vec![lamp(Vec3::new(0.0, 90.0, 0.0), Vec3::ONE, 1.0)]);
            if each {
                stage.ask_alone(&rig, false);
            }
            (stage.shoot(&rig).hdr, stage.light_counts(&rig)[2].mean)
        };
        let [(alone, reads), (tiles, fewer)] = [true, false].map(shoot);
        crate::trial::SUN_TILES.set(crate::trial::SUN_TILES.usual);
        let brightest = alone.iter().map(|p| p.max_element()).fold(0.0, f32::max);
        let off = |by: f32| alone.iter().zip(&tiles).filter(|(a, b)| (**a - **b).abs().max_element() > by * brightest).count();
        println!("{}: {} of {} px are others and {} clearly, {reads} reads for a pixel and then {fewer}", rig.name, off(1e-3), alone.len(), off(0.1));
        assert!(off(1e-3) < alone.len() / 200 && off(0.1) < alone.len() / 5_000);
        assert!(fewer < reads * 0.9);
    });
}

/// Where more lamps with shadows meet than one word has slots for, those in the second word give the light that they give without a
/// slot, when lighting asks for their shadows by itself, and it asks no more.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn forty_lamps_in_one_place_have_slots() {
    Rig::each(module_path!(), "forty_lamps_in_one_place_have_slots", |rig| {
        let shoot = |(more, each): (bool, bool)| {
            let at = |i: u32| Vec3::new((i % 8) as f32 * 1.1 - 4.0, 2.5 + (i % 3) as f32 * 0.4, (i / 8) as f32 * 1.2 - 4.0);
            let mut stage = leaf_and_lamps(&rig, (0..40).map(|i| lamp(at(i), Vec3::splat(20.0), 12.0)).collect());
            if each {
                stage.ask_alone(&rig, false);
            }
            let given = &mut stage.passes.light.slots;
            assert!(given.slots.iter().any(|slot| *slot >= LAMP_MORE), "{:?}", given.slots);
            if !more {
                // They stay so, because the lamps don't move.
                given.slots.iter_mut().filter(|slot| **slot >= LAMP_MORE).for_each(|slot| *slot = LAMP_ALONE);
                rig.gpu.queue.write_buffer(&given.buffer, 0, bytemuck::cast_slice(&given.slots));
            }
            let picture = stage.shoot(&rig).hdr;
            let counts = stage.light_counts(&rig);
            (picture, counts[3].mean)
        };
        let [(alone, reads), (each, few), (shared, _)] = [(false, true), (true, true), (true, false)].map(shoot);
        let sum = |picture: &[Vec3]| picture.iter().map(|p| f64::from(p.element_sum())).sum::<f64>();
        let apart = |other: &[Vec3]| alone.iter().zip(other).map(|(a, b)| f64::from((*a - *b).abs().element_sum())).sum::<f64>() / sum(&alone);
        println!("{}: {} and {} of the light is others, {reads} reads while shading and then {few}", rig.name, apart(&each), apart(&shared));
        assert!(apart(&each) < 0.02 && apart(&shared) < 0.02);
        assert!(few < reads * 0.5);
    });
}

/// Fifteen lamps with shadows go round in an empty room, of whose shadows a frame may draw 16 pages. So each of them is on show
/// from where its lamp was many frames ago. Nothing in the room can throw a shadow on it, and it stays as bright as with all
/// shadows drawn in each frame.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn lamps_that_move_leave_no_dark_places() {
    Rig::each(module_path!(), "lamps_that_move_leave_no_dark_places", |rig| {
        let at = |i: u32, frame: u32| {
            let middle = Vec3::new((i % 5) as f32 * 1.8 - 3.6, 2.0, (i / 5) as f32 * 3.0 - 3.0);
            let (s, c) = (frame as f32 * 0.03 + i as f32).sin_cos();
            middle + Vec3::new(c * 1.6, s * 1.2, s * 1.6)
        };
        let made = |limit: u32| {
            let eye = looking(Vec3::new(4.5, 2.6, 5.5), Vec3::new(-1.0, 1.6, -3.0));
            let mut stage = Stage::new(&rig, gi_view([640, 360], eye, GiMode::Off));
            let settings = &mut stage.world.views[0].settings;
            (settings.taa, settings.shadow_page_limit, settings.shadow_work_limit) = (false, limit, 0);
            let block = stage.cook(&primitives::cuboid(Vec3::ONE));
            for (at, size) in [
                ([0.0, -0.25, 0.0], [12.0, 0.5, 12.0]),
                ([0.0, 4.25, 0.0], [12.0, 0.5, 12.0]),
                ([-6.0, 2.0, 0.0], [0.5, 4.0, 12.0]),
                ([6.0, 2.0, 0.0], [0.5, 4.0, 12.0]),
                ([0.0, 2.0, -6.0], [12.0, 4.0, 0.5]),
                ([0.0, 2.0, 6.0], [12.0, 4.0, 0.5]),
            ] {
                stage.place(block, at.into(), Quat::IDENTITY, size.into(), PrototypePreset::Putty.material());
            }
            stage.world.lights = (0..15).map(|i| lamp(at(i, 0), Vec3::splat(20.0), 9.0)).collect();
            stage.world.lights.iter_mut().for_each(|light| light.shadow = LIGHT_CASTS_SHADOWS);
            stage.settle(&rig);
            (0..40).for_each(|_| drop(stage.shoot(&rig)));
            stage
        };
        let (mut few, mut all) = (made(16), made(0));
        let mut worst = 0.0_f32;
        for frame in 1..=240 {
            for stage in [&mut few, &mut all] {
                (0..15).for_each(|i| stage.world.lights[i as usize].position = at(i, frame).into());
            }
            let shown = few.shoot(&rig).hdr;
            if frame % 12 == 0 {
                let right = all.shoot(&rig).hdr;
                let darker = shown.iter().zip(&right).filter(|(a, b)| a.element_sum() < b.element_sum() * 0.8).count();
                worst = worst.max(darker as f32 / right.len() as f32);
            }
        }
        println!("{}: at most {:.2} % of a picture are darker than with all shadows drawn", rig.name, worst * 100.0);
        assert!(worst < 0.01, "{}: {:.1} % of a picture are too dark", rig.name, worst * 100.0);
    });
}

/// Plain pixels have a shader of their own. With a leaf, a coat, and at one end of the room more lamps than there are slots, each
/// pixel is lit once and as by the one shader that can do everything.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn two_shaders_light_a_picture_like_one() {
    Rig::each(module_path!(), "two_shaders_light_a_picture_like_one", |rig| {
        let at = |i: u32| Vec3::new((i % 8) as f32 * 0.2 - 4.0, 1.5 + (i % 3) as f32 * 0.4, (i / 8) as f32 * 0.2 - 3.5);
        let lamps = (0..70).map(|i| lamp(at(i), Vec3::splat(20.0), 3.5)).chain(three_lights(400.0)).collect();
        let mut stage = leaf_and_lamps(&rig, lamps);
        let mut shoot = |whole: bool| {
            WHOLE.store(whole, Relaxed);
            stage.shoot(&rig).hdr
        };
        let [one, two, again] = [true, false, true].map(&mut shoot);
        WHOLE.store(false, Relaxed);
        assert!(stage.passes.light.slots.slots.contains(&LAMP_ALONE));
        let off = others(&one, &two);
        println!("{}: {off} of {} px are others, and {} in the same picture again", rig.name, one.len(), others(&one, &again));
        assert_eq!(off, 0);
    });
}

/// A hill far behind the detail distance is drawn much coarser than its shadow maps are fine. What faces the sun there is lit.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn far_ground_does_not_shade_itself() {
    use crate::trial::FAR_OFFSET;
    Rig::each(module_path!(), "far_ground_does_not_shade_itself", |rig| {
        let camera = looking(Vec3::new(0.0, 30.0, 0.0), Vec3::new(0.0, 10.0, -400.0));
        let shaded = [0.0, 1.0].map(|grows| {
            FAR_OFFSET.set(grows);
            let mut stage = Stage::new(&rig, gi_view([640, 360], camera, GiMode::Off));
            let settings = &mut stage.world.views[0].settings;
            (settings.taa, settings.gtao, settings.lod_distance) = (false, false, 30.0);
            let hill = stage.cook(&primitives::sphere(1.0, 192));
            let grey = GpuMaterial { base_color: [0.5, 0.5, 0.5, 1.0], roughness: 1.0, ..Default::default() };
            stage.place(hill, Vec3::new(0.0, -60.0, -400.0), Quat::IDENTITY, Vec3::splat(160.0), grey);
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_from(20.0, 50.0),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [100.0; 3],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            stage.settle(&rig);
            // Until every page of the shadows is drawn.
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            let with = stage.shoot(&rig).hdr;
            stage.world.environment.flags = 0;
            let without = stage.shoot(&rig).hdr;
            // Where the sun only grazes the hill a shadow is right.
            let most = without.iter().map(|light| light.y).fold(0.0, f32::max);
            let facing: Vec<_> = with.iter().zip(&without).filter(|(_, without)| without.y > 0.3 * most).collect();
            assert!(facing.len() > 5_000, "{}: only {} px face the sun", rig.name, facing.len());
            let dark = facing.iter().filter(|(with, without)| with.y < 0.9 * without.y).count();
            println!("{} far_offset {grows}: {dark} of {} px that face the sun are in a shadow", rig.name, facing.len());
            dark as f32 / facing.len() as f32
        });
        FAR_OFFSET.set(FAR_OFFSET.usual);
        assert!(shaded[1] < 0.002 && shaded[1] <= shaded[0], "{}: {shaded:?}", rig.name);
    });
}

/// What is left out for measuring is what its name says and nothing else, and a frame that counts has the usual picture.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn parts_of_the_light_can_be_left_out_and_counted() {
    use crate::trial::{LEAVE_OUT, LIGHT_COUNTS};
    Rig::each(module_path!(), "parts_of_the_light_can_be_left_out_and_counted", |rig| {
        let eye = looking(Vec3::new(1.0, 2.4, 6.5), Vec3::new(0.0, 1.0, -2.0));
        let mut stage = Stage::new(&rig, gi_view([640, 360], eye, GiMode::Off));
        stage.world.views[0].settings.taa = false;
        set_scene(&mut stage);
        stage.world.lights = three_lights(400.0);
        stage.world.lights.iter_mut().for_each(|light| light.shadow = LIGHT_CASTS_SHADOWS);
        stage.world.environment = GpuEnvironment {
            sun_direction: sun_from(35.0, 60.0),
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [100.0, 90.0, 70.0],
            ambient: [2.0, 3.0, 5.0],
            flags: SUN_SHADOWS,
            ..Default::default()
        };
        stage.settle(&rig);
        for _ in 0..40 {
            stage.shoot(&rig);
        }
        let mut shoot = |left: f32, counts: f32| {
            LEAVE_OUT.set(left);
            LIGHT_COUNTS.set(counts);
            let mut found = vec![];
            let mut picture = vec![];
            // The numbers come some frames later.
            for _ in 0..8 {
                picture = stage.shoot(&rig).hdr;
                stage.passes.light.receive_counts(&mut found);
            }
            (picture, found)
        };
        let sum = |picture: &[Vec3]| picture.iter().map(|p| f64::from(p.element_sum())).sum::<f64>();
        let (whole, none) = shoot(0.0, 0.0);
        assert!(none.is_empty());
        let (counted, counts) = shoot(0.0, 1.0);
        println!("{}: {counts:?}", rig.name);
        assert_eq!(whole, counted);
        let mean = |at: usize| counts[at].mean;
        assert!(mean(0) >= mean(1) && mean(1) > 0.0 && mean(2) > 1.0, "{counts:?}");
        let [sun, shadows, lamps, first, all] = [1.0, 2.0, 4.0, 32.0, 1024.0].map(|left| sum(&shoot(left, 0.0).0));
        let whole_sum = sum(&whole);
        println!("{}: {whole_sum} and {sun} {shadows} {lamps} {first} {all}", rig.name);
        assert!(sun > whole_sum && shadows > whole_sum && lamps < first && first < whole_sum && all < lamps);
        assert_eq!(shoot(0.0, 0.0).0, whole);
    });
}

/// Without an atmosphere and without GI.
fn expected_light(stage: &Stage, shot: &Shot, table: &[Vec3]) -> Vec<DVec3> {
    let view = &stage.world.views[0];
    let [width, height] = shot.size.map(f64::from);
    let inverse: DMat4 = crate::view::view_projection(&view.camera, (width / height) as f32, Vec2::ZERO).as_dmat4().inverse();
    let ahead = (view.camera.rotation * Vec3::NEG_Z).as_dvec3();
    let environment = &stage.world.environment;
    let [ambient, sun] = [environment.ambient, environment.sun_color].map(|c| Vec3::from(c).as_dvec3());
    let to_sun = -Vec3::from(environment.sun_direction).as_dvec3();
    let sun_spread = (1.0 - f64::from(environment.sun_cos_radius).powi(2)).sqrt();
    let unorm = |word: u32| DVec4::from(word.to_le_bytes().map(|b| f64::from(b) / 255.0));
    let read_table = |n_v: f64, roughness: f64| {
        let at = DVec2::new(n_v.sqrt(), roughness) * 31.0;
        let low = at.floor().min(DVec2::splat(30.0));
        let texel = |x: f64, y: f64| table[((low.y + y) * 32.0 + low.x + x) as usize].truncate().as_dvec2();
        let (part, row) = (at - low, |y| texel(0.0, y).lerp(texel(1.0, y), at.x - low.x));
        row(0.0).lerp(row(1.0), part.y)
    };
    let pixel = |i: usize| {
        if shot.depth[i] == 0.0 {
            return DVec3::ZERO;
        }
        let place = DVec2::new((i % shot.size[0] as usize) as f64, (i / shot.size[0] as usize) as f64) + 0.5;
        let ndc = DVec2::new(place.x / width * 2.0 - 1.0, 1.0 - place.y / height * 2.0);
        let at = inverse * ndc.extend(shot.depth[i].into()).extend(1.0);
        let position = at.truncate() / at.w;
        let to_eye = match view.camera.projection {
            Projection3D::Perspective { .. } => -position.normalize(),
            Projection3D::Orthographic { .. } => -ahead,
        };
        let normal = from_octahedral(shot.normal[i]).as_dvec3().normalize();
        let color = unorm(shot.color[i]).powf(2.0);
        let params = unorm(shot.params[i]);
        let coat_roughness = f64::from(shot.params[i] >> 28) / 15.0;
        let n_v = normal.dot(to_eye).clamp(1e-3, 1.0);
        let surface = reference::Surface {
            normal,
            to_eye,
            color: color.truncate(),
            metallic: color.w,
            roughness: params.x,
            coat: params.z,
            coat_roughness,
            table: read_table(n_v, params.x),
            coat_table: read_table(n_v, coat_roughness),
        };
        let mut sum = surface.answer(to_sun, sun_spread) * sun;
        for light in &stage.world.lights {
            let to_light = (Vec3::from(light.position) - view.camera.position).as_dvec3() - position;
            let d = to_light.length();
            let lux = Vec3::from(light.color).as_dvec3() * arriving(light, to_light);
            sum += surface.answer(to_light / d, (f64::from(light.source_radius) / d).min(1.0)) * lux;
        }
        let open = params.y;
        let clear = ((n_v + open).powf((-16.0 * params.x - 1.0).exp2()) - 1.0 + open).clamp(0.0, 1.0);
        let base = surface.diffuse() * ambient * open + surface.reflected() * ambient * clear;
        let coat = surface.coat_reflected();
        sum + base * (1.0 - coat) + coat * ambient * clear
    };
    (0..shot.hdr.len()).map(pixel).collect()
}

/// Light against the cosine to the sun over a ball, with the evening's sun alone: nothing is lit on the far side, and on the
/// near side the light starts at nothing and grows in step with the cosine, without a cut. `HORIZON_PICTURES` names a folder for the
/// curves, which also have the sky's light and the tone mapped values.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn sunlight_fades_to_nothing_at_the_edge() {
    const BINS: usize = 400;
    Rig::each(module_path!(), "sunlight_fades_to_nothing_at_the_edge", |rig| {
        let plain = GpuMaterial { base_color: [0.45, 0.02, 0.02, 1.0], roughness: 0.6, ..Default::default() };
        let coated = GpuMaterial { shader_class: CLASS_CLEARCOAT, clearcoat: 1.0, clearcoat_roughness: 0.05, ..plain };
        let luminance = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let mut table = String::from("material,sky,n_l,linear,shown\n");
        for (name, material) in [("plain", plain), ("coated", coated)] {
            // Across the sunlight, so that the edge goes through the middle of the ball.
            let to_sun = -Vec3::from(sun_from(4.0, 75.0));
            let camera = looking(to_sun.cross(Vec3::Y).normalize() * 3.2, Vec3::ZERO);
            let mut stage = Stage::new(&rig, gi_view([1200, 1200], camera, GiMode::Sky));
            let ball = stage.cook(&primitives::sphere(1.0, 192));
            stage.place(ball, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, material);
            for sky in [0.0, 1.0] {
                stage.world.environment = GpuEnvironment {
                    sun_direction: (-to_sun).into(),
                    sun_cos_radius: 0.265f32.to_radians().cos(),
                    sun_color: [NOON_LUX; 3],
                    sky_intensity: sky,
                    gi_intensity: sky,
                    gi_mode: if sky > 0.0 { GiMode::Sky } else { GiMode::Off } as u32,
                    flags: SKY_ATMOSPHERE,
                    ..Default::default()
                };
                stage.settle(&rig);
                let shot = stage.shoot(&rig);
                let mut bins = vec![(0.0f64, 0.0f64, 0u32); BINS * 2];
                for (i, light) in shot.hdr.iter().enumerate().filter(|(i, _)| shot.depth[*i] > 0.0) {
                    let n_l = from_octahedral(shot.normal[i]).normalize().dot(to_sun);
                    if sky == 0.0 && n_l < -1e-4 {
                        assert_eq!(*light, Vec3::ZERO, "{} {name}: lit at {n_l}", rig.name);
                    }
                    // The evening picture's exposure.
                    let shown = horizon_graphics::ToneMap::Agx.apply_linear(*light * (0.18 / 677.0));
                    let bin = &mut bins[(((n_l + 1.0) * BINS as f32) as usize).min(BINS * 2 - 1)];
                    *bin = (bin.0 + f64::from(luminance(*light)), bin.1 + f64::from(luminance(shown)), bin.2 + 1);
                }
                let mean = |i: usize| (bins[i].0 / f64::from(bins[i].2), bins[i].1 / f64::from(bins[i].2));
                let cosine = |i: usize| (i as f64 + 0.5) / BINS as f64 - 1.0;
                for i in (0..BINS * 2).filter(|i| bins[*i].2 > 0) {
                    let (linear, shown) = mean(i);
                    table += &format!("{name},{sky},{:.5},{linear:.4},{shown:.5}\n", cosine(i));
                }
                if sky > 0.0 {
                    continue;
                }
                let first: Vec<_> = (BINS..BINS + 24).map(|i| (cosine(i), mean(i).0, bins[i].2)).collect();
                println!("{} {name}, cosine and cd/m²: {:.4?}", rig.name, &first[..8]);
                assert!(first.iter().all(|f| f.2 > 200), "enough pixels in each step");
                // A line through nothing: in each step of 0.0025 the light a unit of cosine is that of the steps around it.
                for pair in first.windows(2) {
                    let [a, b] = [pair[0], pair[1]].map(|f| f.1 / f.0);
                    assert!((a / b - 1.0).abs() < 0.12, "{} {name}: {a} and {b} for each unit at {:.4}", rig.name, pair[0].0);
                }
            }
        }
        if let Ok(folder) = std::env::var("HORIZON_PICTURES") {
            std::fs::write(format!("{folder}/edge_{}.csv", rig.name.to_lowercase()), table).unwrap();
        }
    });
}

/// The slot's picture, with an exposure from the image itself. `HORIZON_PICTURES` names the folder it goes to.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn blocks_and_meshes_under_sun_sky_and_lights() {
    use std::io::Write;
    Rig::each(module_path!(), "blocks_and_meshes_under_sun_sky_and_lights", |rig| {
        let camera = Camera {
            projection: Projection3D::Perspective { fov: 55.0 },
            ..looking(Vec3::new(1.6, 2.5, 7.0), Vec3::new(-0.2, 1.15, -2.0))
        };
        let mut stage = Stage::new(&rig, gi_view([1920, 1080], camera, GiMode::Sky));
        set_scene(&mut stage);
        for (name, elevation, turn, strength) in [("noon", 48.0, 50.0, 0.0), ("evening", 4.0, 75.0, 30_000.0)] {
            stage.world.lights = if strength > 0.0 { three_lights(strength) } else { vec![] };
            stage.world.environment = GpuEnvironment {
                sun_direction: sun_from(elevation, turn),
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [NOON_LUX; 3],
                sky_intensity: 1.0,
                gi_intensity: 1.0,
                gi_mode: GiMode::Sky as u32,
                flags: SKY_ATMOSPHERE,
                ..Default::default()
            };
            stage.settle(&rig);
            let shot = stage.shoot(&rig);
            let luminance = |c: &Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
            let mean = shot.hdr.iter().map(|c| f64::from(luminance(c).max(1e-3).ln())).sum::<f64>() / shot.hdr.len() as f64;
            println!("{} {name}: the image has {:.0} cd/m² in the middle", rig.name, mean.exp());
            assert!(mean.exp() > 100.0 && mean.exp() < 20_000.0);
            let Ok(folder) = std::env::var("HORIZON_PICTURES") else { continue };
            let exposure = 0.18 / mean.exp() as f32;
            let mut file = format!("P6\n{} {}\n255\n", shot.size[0], shot.size[1]).into_bytes();
            for light in &shot.hdr {
                let shown = horizon_graphics::ToneMap::Agx.apply_linear(*light * exposure);
                file.extend(shown.to_array().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
            }
            let path = format!("{folder}/{name}_{}.ppm", rig.name.to_lowercase());
            std::fs::File::create(path).unwrap().write_all(&file).unwrap();
        }
    });
}

/// GPU times of every step of the frame at 2560 x 1440, the median of 60 frames in a row without a pause. It prints and asserts none, as slot
/// 5C holds them to the budget. Run it alone.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn whole_frame_times() {
    Rig::each(module_path!(), "whole_frame_times", |rig| {
        let camera = looking(Vec3::new(1.6, 2.5, 7.0), Vec3::new(-0.2, 1.15, -2.0));
        let mut stage = Stage::new(&rig, gi_view([2560, 1440], camera, GiMode::Sky));
        stage.world.views[0].settings.gtao = true;
        set_scene(&mut stage);
        // A crowd behind the blocks, so that culling and the raster have work.
        let mut random = Random(5);
        let kept = stage.world.materials.len() as u32;
        for i in 0..20_000 {
            let at = Vec3::new(random.between(-60.0, 60.0), random.between(0.0, 14.0), random.between(-90.0, -8.0));
            stage.place(i % 3, at, random.rotation(), Vec3::splat(random.between(0.1, 0.5)), GpuMaterial::default());
        }
        stage.world.materials.truncate(kept as usize);
        for (i, slot) in stage.world.instance_materials.iter_mut().enumerate().skip(kept as usize) {
            *slot = i as u32 % kept;
        }
        stage.world.environment = GpuEnvironment {
            sun_direction: sun_from(30.0, 60.0),
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [NOON_LUX; 3],
            sky_intensity: 1.0,
            gi_intensity: 1.0,
            gi_mode: GiMode::Sky as u32,
            flags: SKY_ATMOSPHERE,
            ..Default::default()
        };
        stage.world.lights = three_lights(4_000.0);
        stage.settle(&rig);
        let crowd: Vec<_> = (0..MAX_LIGHTS)
            .map(|i| {
                let at = random.point(Vec3::new(20.0, 3.0, 20.0)) + Vec3::new(0.0, 3.0, -14.0);
                let color = random.point(Vec3::splat(200.0)).abs();
                if i % 2 == 0 { lamp(at, color, 4.0) } else { spot(at, at - Vec3::Y, color, 6.0, [20.0, 35.0]) }
            })
            .collect();
        for (label, lights, moving) in [
            ("sun, sky and 3 lights", three_lights(4_000.0), false),
            ("the same, and the sun moves", three_lights(4_000.0), true),
            ("sun, sky and 128 lights", crowd[..128].to_vec(), false),
            ("sun, sky and 1,024 lights", crowd.clone(), false),
        ] {
            stage.world.lights = lights;
            let times = time(&rig, &mut stage, moving);
            let whole: f64 = times.iter().sum();
            let shown = FRAME.iter().zip(&times).filter(|(_, ms)| **ms > 0.004);
            let shown: Vec<_> = shown.map(|(step, ms)| format!("{} {ms:.3}", step.name())).collect();
            println!("{:6} {label}: whole frame {whole:.2} ms. {}", rig.name, shown.join(", "));
        }
    });
}

pub fn time(rig: &Rig, stage: &mut Stage, moving: bool) -> Vec<f64> {
    // The first ones only raise the GPU's clock. It stays up because every frame is recorded before the GPU is through
    // with the ones before it.
    const WARM: usize = 60;
    const RUNS: usize = 60;
    let device = &rig.gpu.device;
    let count = FRAME.len() as u32 + 1;
    let room = (u64::from(count) * 8).next_multiple_of(horizon_gpu::QUERY_RESOLVE_BUFFER_ALIGNMENT);
    let queries =
        device.create_query_set(&horizon_gpu::QuerySetDescriptor { label: None, ty: horizon_gpu::QueryType::Timestamp, count: count * RUNS as u32 });
    let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
    let answer = device.create_buffer(&horizon_gpu::BufferDescriptor { label: None, size: room * RUNS as u64, usage, mapped_at_creation: false });
    for run in 0..WARM + RUNS {
        if moving {
            stage.world.environment.sun_direction = sun_from(30.0 + run as f32 * 0.01, 60.0);
        }
        let timed = run.checked_sub(WARM).map(|run| run as u32);
        // A compute pass with nothing in it writes the time at which the work before it is done.
        let mut encoder = stage.record(rig, FRAME, |number, encoder| {
            let Some(run) = timed else { return };
            encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
                    query_set: &queries,
                    beginning_of_pass_write_index: Some(run * count + number as u32),
                    end_of_pass_write_index: None,
                }),
            });
        });
        if let Some(run) = timed {
            encoder.resolve_query_set(&queries, run * count..(run + 1) * count, &answer, u64::from(run) * room);
        }
        rig.device.submit(encoder);
        device.poll(horizon_gpu::PollType::Poll).unwrap();
    }
    let ticks: Vec<u64> = stage.buffer(rig, &answer);
    crate::raster::hardware::rig::assert_measured(&ticks);
    let mut times = vec![vec![]; FRAME.len()];
    for run in ticks.chunks(room as usize / 8) {
        for (step, pair) in run[..count as usize].windows(2).enumerate() {
            let took = pair[1].saturating_sub(pair[0]) as f64;
            times[step].push(took * f64::from(rig.gpu.queue.get_timestamp_period()) / 1e6);
        }
    }
    let middle = |mut t: Vec<f64>| {
        t.sort_by(f64::total_cmp);
        t[RUNS / 2]
    };
    times.into_iter().map(middle).collect()
}

/// A leaf seen from below, with the sun and a lamp above it and a roof over its right half.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_leaf_lit_from_behind_shines() {
    use crate::trial::{LEAF_BITS, LEAF_LAMPS};
    Rig::each(module_path!(), "a_leaf_lit_from_behind_shines", |rig| {
        let color = Vec3::new(0.2, 0.5, 0.1);
        let shoot = |shader_class, lamps: bool| {
            let camera = looking(Vec3::new(0.0, 0.0, 0.01), Vec3::new(0.0, 2.0, 0.0));
            let mut stage = Stage::new(&rig, gi_view([160, 90], camera, GiMode::Off));
            let mut leaf = primitives::plane(8.0, 4);
            leaf.slots[0].raster = horizon_nanite::mesh3d::RasterClass::Masked;
            let (leaf, roof) = (stage.cook(&leaf), stage.cook(&primitives::cuboid(Vec3::new(8.0, 0.2, 8.0))));
            let base_color = color.extend(1.0).into();
            let (flags, reserved) = (MATERIAL_TWO_SIDED, [0.6, 0.0, 0.0, 0.0]);
            let material = GpuMaterial { base_color, roughness: 1.0, shader_class, flags, reserved, ..Default::default() };
            stage.place(leaf, Vec3::new(0.0, 2.0, 0.0), Quat::IDENTITY, Vec3::ONE, material);
            stage.place(roof, Vec3::new(4.2, 3.0, 0.0), Quat::IDENTITY, Vec3::ONE, GpuMaterial::default());
            let above = GpuLight { shadow: LIGHT_CASTS_SHADOWS, ..lamp(Vec3::new(0.0, 4.0, 0.0), Vec3::splat(4000.0), 50.0) };
            stage.world.lights = if lamps { vec![above] } else { vec![] };
            stage.world.environment = GpuEnvironment {
                sun_direction: [0.0, -1.0, 0.0],
                sun_cos_radius: 0.265f32.to_radians().cos(),
                sun_color: [if lamps { 0.0 } else { 1000.0 }; 3],
                flags: SUN_SHADOWS,
                ..Default::default()
            };
            stage.settle(&rig);
            let hdr = stage.shoot(&rig).hdr;
            [hdr[45 * 160 + 45], hdr[45 * 160 + 115]]
        };
        // Lamps, and whether the bits of a pixel tell of the other side.
        for (lamps, bits) in [(false, 0.0), (false, 1.0), (true, 0.0), (true, 1.0)] {
            LEAF_BITS.set(bits);
            LEAF_LAMPS.set(bits);
            let (open, roofed) = (shoot(CLASS_FOLIAGE, lamps), shoot(CLASS_STANDARD, lamps));
            LEAF_BITS.set(LEAF_BITS.usual);
            LEAF_LAMPS.set(LEAF_LAMPS.usual);
            println!("{:6} lamps {lamps}, bits {bits}: a leaf {open:?}, anything else {roofed:?}", rig.name);
            let [a, b] = [open[0], open[1]].map(|c| c.max_element());
            assert!(a > 1.0 && b < a * 0.01, "{open:?}: light on the left, the shadow of the roof on the right");
            assert!((open[0] / open[0].y - color / color.y).abs().max_element() < 0.02, "it has the colour of the leaf");
            if !lamps {
                let expected = color.y * 0.6 * 1000.0 / std::f32::consts::PI;
                assert!((open[0].y / expected - 1.0).abs() < 0.02, "{open:?} instead of {expected}");
            }
            assert!(roofed.iter().all(|c| c.max_element() == 0.0), "{roofed:?}: no light comes through anything else");
        }
    });
}

/// Shading reads no shadow map for a leaf with lamps behind it, because the bits of its pixels tell of its other side. The light that
/// comes through is the same as with 25 reads for each lamp, with a stick between them that throws a shadow on the leaf.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_leaf_with_lamps_behind_it_reads_no_shadows_while_it_is_shaded() {
    Rig::each(module_path!(), "a_leaf_with_lamps_behind_it_reads_no_shadows_while_it_is_shaded", |rig| {
        let shoot = |way: &str| {
            crate::trial::set(way).unwrap();
            let mut stage = Stage::new(&rig, gi_view([320, 180], looking(Vec3::new(0.0, 0.0, 0.01), Vec3::new(0.0, 2.0, 0.0)), GiMode::Off));
            stage.world.views[0].settings.taa = false;
            let mut leaf = primitives::plane(8.0, 4);
            leaf.slots[0].raster = horizon_nanite::mesh3d::RasterClass::Masked;
            let (leaf, stick) = (stage.cook(&leaf), stage.cook(&primitives::cuboid(Vec3::new(6.0, 0.1, 0.3))));
            let base_color = [0.2, 0.5, 0.1, 1.0];
            let (flags, reserved) = (MATERIAL_TWO_SIDED, [0.6, 0.0, 0.0, 0.0]);
            let green = GpuMaterial { base_color, roughness: 1.0, shader_class: CLASS_FOLIAGE, flags, reserved, ..Default::default() };
            stage.place(leaf, Vec3::new(0.0, 2.0, 0.0), Quat::IDENTITY, Vec3::ONE, green);
            stage.place(stick, Vec3::new(0.0, 2.6, 0.2), Quat::from_rotation_y(0.4), Vec3::ONE, GpuMaterial::default());
            // One close behind the leaf, one farther away, and one on the side that is seen.
            let lamps = [(Vec3::new(0.3, 3.2, 0.1), 60.0), (Vec3::new(-1.5, 4.0, -0.8), 200.0), (Vec3::new(1.0, 0.6, 0.5), 10.0)];
            let shadow = LIGHT_CASTS_SHADOWS;
            stage.world.lights = lamps.map(|(at, bright)| GpuLight { shadow, ..lamp(at, Vec3::splat(bright), 12.0) }).to_vec();
            stage.world.environment = GpuEnvironment { sun_direction: [0.0, -1.0, 0.0], ..Default::default() };
            stage.settle(&rig);
            // Until every page of the shadows is drawn.
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            let light = stage.shoot(&rig).hdr;
            let counts = stage.light_counts(&rig);
            crate::trial::set("").unwrap();
            (light, counts[2].mean, counts[3].mean)
        };
        let (old, bits, reads) = shoot("leaf_lamps=0");
        assert!(reads > 20.0, "{}: only {reads} reads while shading, so no lamp is behind the leaf", rig.name);
        let sum = |light: &[Vec3]| light.iter().map(|p| f64::from(p.element_sum())).sum::<f64>();
        let mut found = vec![];
        for way in ["leaf_lamps=1", "leaf_lamps=1,short_ask=1", "leaf_lamps=1,sort_tiles=1", "leaf_lamps=1,sort_tiles=2", "leaf_lamps=1,bits_apart=2"] {
            let (new, more, fewer) = shoot(way);
            let apart = old.iter().zip(&new).map(|(a, b)| f64::from((*a - *b).abs().element_sum())).sum::<f64>() / sum(&old);
            let whole = sum(&new) / sum(&old);
            println!("{}: {way}: {apart} of the light is others, {whole} of it all, {reads} reads while shading and then {fewer}, {bits} for the bits and then {more}", rig.name);
            found.push((way, apart, whole, fewer));
        }
        for (way, apart, whole, fewer) in found {
            assert_eq!(fewer, 0.0, "{}: {way} reads shadow maps while it shades", rig.name);
            assert!(apart < 0.02 && (whole - 1.0).abs() < 0.005, "{}: {way} gives other light, {apart} and {whole}", rig.name);
        }
    });
}

/// Lamps are looked for among those that are near, and the slots are the ones that comparing each with each would give.
#[test]
fn slots_are_the_same_as_without_sorting() {
    let mut random = Random(11);
    for (extent, range) in [([90.0, 4.0, 30.0], 6.0), ([2.0, 200.0, 2.0], 9.0), ([0.0; 3], 1.0), ([500.0, 1.0, 500.0], 40.0)] {
        let spheres: Vec<[f32; 4]> = (0..500)
            .map(|i| {
                let [x, y, z] = extent.map(|long| (random.unit() - 0.5) * long);
                [x, y, z, if i % 9 == 0 { -1.0 } else { random.unit() * range }]
            })
            .collect();
        let mut plain: Vec<u32> = vec![];
        for (i, a) in spheres.iter().enumerate() {
            let touches = |b: &[f32; 4]| {
                let [x, y, z] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                x * x + y * y + z * z < (b[3] + a[3]) * (b[3] + a[3])
            };
            let taken: Vec<_> = (0..i).filter(|j| touches(&spheres[*j])).map(|j| plain[j]).collect();
            let free = (0..LAMP_SUN).find(|slot| !taken.contains(slot)).unwrap_or(LAMP_ALONE);
            plain.push(if a[3] < 0.0 { LAMP_OPEN } else { free });
        }
        let mut slots = vec![];
        assign_slots(&spheres, (1 << LAMP_SUN) - 1, &mut slots);
        assert_eq!(slots, plain, "{extent:?}");
    }
}

/// Lights that can reach the same point have different bits, and where too many of them do the last ones have none.
#[test]
fn lights_that_meet_have_different_bits() {
    let mut random = Random(5);
    let mut spheres: Vec<[f32; 4]> = (0..400).map(|_| [random.unit() * 90.0, random.unit() * 4.0, random.unit() * 90.0, 6.0]).collect();
    spheres[7][3] = -1.0;
    let mut slots = vec![];
    assign_slots(&spheres, (1 << LAMP_SUN) - 1, &mut slots);
    assert_eq!(slots[7], LAMP_OPEN);
    for (i, a) in spheres.iter().enumerate() {
        for (j, b) in spheres.iter().enumerate().take(i).filter(|(j, _)| slots[*j] < LAMP_SUN && slots[i] < LAMP_SUN) {
            let apart = Vec3::new(a[0], a[1], a[2]).distance(Vec3::new(b[0], b[1], b[2]));
            assert!(slots[i] != slots[j] || apart >= 11.999, "lights {i} and {j}");
        }
    }
    assert!(slots.iter().filter(|s| **s == LAMP_ALONE).count() < 40, "{slots:?}");
    assign_slots(&[[0.0, 0.0, 0.0, 1.0]; 40], (1 << LAMP_SUN) - 1, &mut slots);
    assert_eq!(slots[..28], (0..28).collect::<Vec<_>>()[..]);
    assert_eq!(slots[28..], [LAMP_ALONE; 12]);
    // With slots in the second word too, and the last ones without any again.
    assign_slots(&[[0.0, 0.0, 0.0, 1.0]; 60], SLOTS, &mut slots);
    let expected: Vec<_> = (0..LAMP_SUN).chain(LAMP_MORE..LAMP_MORE + MORE_SLOTS).chain([LAMP_ALONE; 2]).collect();
    assert_eq!(slots, expected);
}

/// The ball around a cone holds all of it and touches its ends.
#[test]
fn a_ball_holds_the_cone_of_a_lamp() {
    for outer in [5.0f32, 30.0, 44.0, 46.0, 70.0, 89.0, 120.0] {
        let light = spot(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 1.0, 5.0), Vec3::ONE, 8.0, [outer * 0.5, outer]);
        let [x, y, z, radius] = ball_of(&light);
        let (from, along) = (Vec3::from(light.position), Vec3::from(light.direction));
        let aside = along.any_orthonormal_vector();
        let mut widest = 0.0f32;
        for step in 0..=100 {
            let angle = (outer * step as f32 / 100.0).to_radians();
            for far in [0.0, 8.0] {
                let at = from + (along * angle.cos() + aside * angle.sin()) * far;
                widest = widest.max(at.distance(Vec3::new(x, y, z)));
            }
        }
        assert!(widest <= radius * 1.0001 && widest >= radius * 0.999, "{outer} degrees: {widest} of {radius}");
    }
}
