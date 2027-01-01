//! From a visibility buffer that the raster rig draws to the G-buffer, against references in 64 bits.

use std::sync::Arc;

use glam::{DMat3, DMat4, DVec2, DVec3, DVec4, Quat, Vec2, Vec3, Vec4};
use horizon_nanite::gpu::*;
use horizon_nanite::payload::from_octahedral;

use super::textures::{MapKind, map_handle};
use super::*;
use crate::cover::Cover;
use crate::frame::Occlusion;
use crate::raster::hardware::rig::*;
use crate::raster::vertex;
use crate::{Camera, CookedTexture, HardwareRaster, Projection3D, TextureFormat3D, View3D, Weather3D};

mod kernels;

/// The images a frame leaves, with the G-buffer decoded.
struct Shaded {
    size: [u32; 2],
    ids: Vec<[u32; 2]>,
    /// Linear base colour and metallic.
    color: Vec<Vec4>,
    normal: Vec<Vec3>,
    /// Roughness, occlusion, clearcoat.
    params: Vec<Vec3>,
    class: Vec<u32>,
    coat_roughness: Vec<u32>,
    hdr: Vec<Vec4>,
    motion: Vec<Vec2>,
}

impl Shaded {
    fn covered(&self) -> usize {
        self.ids.iter().filter(|id| id[0] != 0).count()
    }
    fn at(&self, x: u32, y: u32) -> usize {
        (y * self.size[0] + x) as usize
    }
}

fn unorm(word: u32) -> Vec4 {
    Vec4::from(word.to_le_bytes().map(|b| f32::from(b) / 255.0))
}

/// IEEE half to single, for the finite values the tests write.
fn half(bits: u32) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15 & 1, bits >> 10 & 31, (bits & 1023) as f32);
    let size = if exponent == 0 { fraction * 2f32.powi(-24) } else { (1024.0 + fraction) * 2f32.powi(exponent as i32 - 25) };
    if sign == 1 { -size } else { size }
}

/// The three steps of this folder after both raster passes.
fn shade_with(rig: &mut Rig, loaded: &mut Loaded, view: &View3D, uniform: &GpuView, hardware: HardwareRaster) -> Shaded {
    if rig.material.is_none() {
        rig.material = Some(Material::with_sun(&rig.gpu, false));
    }
    let encoder = rig.with_frame(loaded, view, uniform, hardware, |rig, ctx| {
        rig.hardware.record(ctx, Occlusion::First);
        rig.hardware.record(ctx, Occlusion::Second);
        let material = rig.material.as_mut().unwrap();
        material.classify(ctx);
        material.shade(ctx);
        material.motion(ctx);
    });
    let t = rig.targets.as_ref().unwrap();
    let all = horizon_gpu::TextureAspect::All;
    let textures = [
        (&t.visibility.texture, all, 2),
        (&t.gb_color.texture, all, 1),
        (&t.gb_normal.texture, all, 1),
        (&t.hdr.texture, all, 2),
        (&t.motion.texture, all, 1),
    ];
    let [ids, mut color, normal, hdr, motion] = rig.read(encoder, &textures).try_into().unwrap();
    // One layer after the other.
    let params = color.split_off(color.len() / 2);
    let halves = |word: u32| Vec2::new(half(word & 0xffff), half(word >> 16));
    let square = |c: Vec4| c * c;
    Shaded {
        size: view.extent,
        ids: ids.as_chunks().0.to_vec(),
        color: color.iter().map(|w| square(unorm(*w))).collect(),
        normal: normal.iter().map(|w| from_octahedral(*w)).collect(),
        params: params.iter().map(|w| unorm(*w).truncate()).collect(),
        class: params.iter().map(|w| w >> 24 & 15).collect(),
        coat_roughness: params.iter().map(|w| w >> 28).collect(),
        hdr: hdr.as_chunks::<2>().0.iter().map(|[a, b]| halves(*a).extend(half(b & 0xffff)).extend(half(b >> 16))).collect(),
        motion: motion.iter().map(|w| halves(*w)).collect(),
    }
}

fn shade(rig: &mut Rig, loaded: &mut Loaded, view: &View3D) -> Shaded {
    shade_with(rig, loaded, view, &uniform_of(view), HardwareRaster::MeshShaders)
}

/// Gives the rig these maps and expects no complaint.
fn give(rig: &mut Rig, textures: Vec<(u16, CookedTexture)>) {
    let textures: Vec<_> = textures.into_iter().map(|(handle, t)| TexturePart::whole(handle, Arc::new(t))).collect();
    let mut material = rig.material.take().unwrap_or_else(|| Material::with_sun(&rig.gpu, false));
    assert_eq!(material.arrays.upload(&rig.gpu, &textures), []);
    // One that isn't sharper than another leaves nothing to wait for.
    material.arrays.ease(&rig.gpu, &[]);
    assert!(!material.arrays.is_easing());
    rig.material = Some(material);
}

/// Every texel of every level from `texel(level, x, y)`.
fn painted(size: u32, texel: impl Fn(u32, u32, u32) -> [u8; 4]) -> CookedTexture {
    let level = |level: u32| {
        let side = size >> level;
        (0..side * side).flat_map(|i| texel(level, i % side, i / side)).collect()
    };
    CookedTexture { format: TextureFormat3D::Rgba8, size, mips: (0..=size.ilog2()).map(level).collect() }
}

/// One colour in BC7's mode 6. The lowest bit of each channel is lost.
fn plain_bc7(size: u32, color: [u8; 4]) -> CookedTexture {
    let mut block = 1u128 << 6;
    for (i, channel) in color.into_iter().enumerate() {
        let seven = u128::from(channel >> 1);
        block |= seven << (7 + i * 14) | seven << (14 + i * 14);
    }
    let mips = (0..=size.ilog2()).map(|level| {
        let blocks = (size >> level).max(1).div_ceil(4);
        block.to_le_bytes().repeat((blocks * blocks) as usize)
    });
    CookedTexture { format: TextureFormat3D::Bc7, size, mips: mips.collect() }
}

/// One colour in BC5, which has its red and green only.
fn plain_bc5(size: u32, [red, green, ..]: [u8; 4]) -> CookedTexture {
    let block = [red, red, 0, 0, 0, 0, 0, 0, green, green, 0, 0, 0, 0, 0, 0];
    let blocks = |level: u32| (size >> level).max(1).div_ceil(4).pow(2) as usize;
    let mips = (0..=size.ilog2()).map(|level| block.repeat(blocks(level)));
    CookedTexture { format: TextureFormat3D::Bc5, size, mips: mips.collect() }
}

fn flat_view(height: f32, extent: [u32; 2]) -> View3D {
    let camera = Camera { projection: Projection3D::Orthographic { height }, ..Default::default() };
    View3D { extent, camera, ..Default::default() }
}

/// The square with UVs that run right and down, as in an image that is upright.
fn upright_square() -> Shape {
    let uvs = [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)].map(Vec2::from).to_vec();
    Shape { uvs, ..Shape::square() }
}

fn everything_first(scene: &mut Scene) {
    scene.first = [0, 1].map(|bin| scene.lists[bin].len() as u32);
}

/// Runs a compute shader that is joined to `resolve.wgsl`. Its output is `out` at group 0, binding 7.
fn run_probe(rig: &Rig, code: &str, entry: &str, groups: &dyn Fn(&horizon_gpu::ComputePipeline, &mut horizon_gpu::ComputePass<'_>, &horizon_gpu::Buffer), dispatch: [u32; 2], bytes: u64) -> Vec<f32> {
    let source = crate::shaders::compose(&[COMMON, TYPES, GEOMETRY, crate::shaders::GUSTS, crate::shaders::WIND, RESOLVE, code]);
    let device = &rig.gpu.device;
    let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
        label: Some(entry),
        source: horizon_gpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: None,
        module: &module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    });
    let out = storage_buffer(&rig.gpu, "out", bytes);
    let mut encoder = rig.device.encoder(entry);
    {
        let mut pass = encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_pipeline(&pipeline);
        groups(&pipeline, &mut pass, &out);
        pass.dispatch_workgroups(dispatch[0], dispatch[1], 1);
    }
    rig.device.submit(encoder);
    let data = pollster::block_on(rig.device.read_buffer(&out, 0, bytes)).unwrap();
    data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// Barycentrics from the plan's definition: the weights that give the pixel's point in homogeneous
/// coordinates, divided by their sum.
fn exact_lambda(clip: &[DVec4; 3], at: DVec2) -> DVec3 {
    let m = DMat3::from_cols_array_2d(&clip.map(|c| [c.x, c.y, c.w]));
    let weights = m.inverse() * at.extend(1.0);
    weights / weights.element_sum()
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn barycentrics_and_gradients_match_reference() {
    const COUNT: usize = 4_000;
    const CODE: &str = "
        struct Case { corners: array<vec4<f32>, 3>, ndc: vec2<f32>, pixel: vec2<f32> }
        @group(0) @binding(0) var<uniform> view: GpuView;
        @group(0) @binding(6) var<storage, read> cases: array<Case>;
        @group(0) @binding(7) var<storage, read_write> out: array<array<vec4<f32>, 3>>;
        @compute @workgroup_size(1) fn cs_probe(@builtin(global_invocation_id) id: vec3<u32>) {
            let c = cases[id.x];
            let l = barycentrics(c.corners[0], c.corners[1], c.corners[2], c.ndc, c.pixel);
            out[id.x] = array<vec4<f32>, 3>(vec4<f32>(l.value, 0.0), vec4<f32>(l.ddx, 0.0), vec4<f32>(l.ddy, 0.0));
        }";
    let view = View3D { extent: [2560, 1440], ..Default::default() };
    let uniform = uniform_of(&view);
    let size = DVec2::new(2560.0, 1440.0);
    let near = f64::from(uniform.near);
    let view_proj = DMat4::from_cols_array_2d(&uniform.view_proj.map(|c| c.map(f64::from)));
    let mut random = Random(77);
    let mut cases: Vec<[Vec4; 4]> = vec![];
    let (mut crossing, mut small) = (0, 0);
    while cases.len() < COUNT {
        // From a point that a pixel sees, out to three corners around it.
        let pixel = DVec2::new(random.below(2560) as f64, random.below(1440) as f64) + 0.5;
        let ndc = (pixel / size * 2.0 - 1.0) * DVec2::new(1.0, -1.0);
        let ray = view_proj.inverse() * ndc.extend(0.5).extend(1.0);
        let ray = (ray.truncate() / ray.w).normalize();
        let distance = f64::from(random.between(-2.5, 6.0)).exp();
        let share = f64::from(random.between(-6.0, 1.5)).exp();
        let corner = [(); 3].map(|_| random.point(Vec3::ONE).as_dvec3() * distance * share);
        let inside = [(); 3].map(|_| f64::from(random.between(0.05, 1.0)));
        let sum: f64 = inside.iter().sum();
        let centre = (0..3).map(|i| corner[i] * inside[i] / sum).sum::<DVec3>();
        let points = corner.map(|c| (c - centre) + ray * distance);
        let normal = (points[1] - points[0]).cross(points[2] - points[0]);
        // Seen under less than 3 degrees nothing is left of a triangle but its rounding.
        if normal.normalize_or_zero().dot(ray).abs() < 0.05 || distance < near * 2.0 {
            continue;
        }
        let clip = points.map(|p| (view_proj * p.extend(1.0)).as_vec4());
        crossing += usize::from(clip.iter().any(|c| f64::from(c.w) < near));
        small += usize::from(share < 0.01);
        let pixel = Vec2::new(uniform.viewport[2], uniform.viewport[3]);
        cases.push([clip[0], clip[1], clip[2], Vec4::from((ndc.as_vec2(), pixel))]);
    }
    println!("{crossing} of {COUNT} pass through the near plane, {small} are smaller than a hundredth of their distance");
    assert!(crossing > 500 && small > 500);

    Rig::each(module_path!(), "barycentrics_and_gradients_match_reference", |rig| {
        let input = storage_buffer(&rig.gpu, "cases", (COUNT * 64) as u64);
        rig.gpu.queue.write_buffer(&input, 0, bytemuck::cast_slice(&cases));
        let out = run_probe(
            &rig,
            CODE,
            "cs_probe",
            &|pipeline, pass, out| {
                let entries = [(6, input.as_entire_binding()), (7, out.as_entire_binding())]
                    .map(|(binding, resource)| horizon_gpu::BindGroupEntry { binding, resource });
                let group = rig.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &entries,
                });
                pass.set_bind_group(0, &group, &[]);
            },
            [COUNT as u32, 1],
            (COUNT * 48) as u64,
        );
        let mut worst = [0f64; 2];
        for (case, found) in cases.iter().zip(out.as_chunks::<12>().0) {
            let clip = [case[0], case[1], case[2]].map(|c| c.as_dvec4());
            let at = DVec2::new(f64::from(case[3].x), f64::from(case[3].y));
            let step = DVec2::new(f64::from(case[3].z), f64::from(case[3].w)) * DVec2::new(2.0, -2.0);
            let row = |i: usize| DVec3::new(found[i * 4].into(), found[i * 4 + 1].into(), found[i * 4 + 2].into());
            let expected = exact_lambda(&clip, at);
            // Central differences, which share nothing with the algebra under test.
            let h = 1e-3;
            let slope = |d: DVec2| (exact_lambda(&clip, at + d * h) - exact_lambda(&clip, at - d * h)) / (2.0 * h);
            let (dx, dy) = (slope(DVec2::new(step.x, 0.0)), slope(DVec2::new(0.0, step.y)));
            let gradient = (dx.length_squared() + dy.length_squared()).sqrt();
            let off = ((row(1) - dx).length_squared() + (row(2) - dy).length_squared()).sqrt();
            worst[0] = worst[0].max((row(0) - expected).length() / expected.length());
            worst[1] = worst[1].max(off / gradient);
        }
        println!("{}: largest relative error {:.2e} in barycentrics, {:.2e} in gradients", rig.name, worst[0], worst[1]);
        assert!(worst[0] < 1e-3 && worst[1] < 1e-3, "{}: {worst:?}", rig.name);
    });
}

/// A map that takes the place of one with a level less shows that level first, and what is coarser anyway stays as it is.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_sharper_map_begins_where_the_last_one_was() {
    let code = "
        @group(0) @binding(0) var<uniform> view: GpuView;
        @group(0) @binding(7) var<storage, read_write> out: array<f32>;
        @compute @workgroup_size(1) fn cs_probe(@builtin(global_invocation_id) id: vec3<u32>) {
            // Steps of half a texel, one, two and four.
            let along = exp2(f32(id.x) - 1.0) / 1024.0;
            out[id.x] = sample_map(DATA_MAP, 0xa800u, vec2<f32>(0.5), vec2<f32>(along, 0.0), vec2<f32>(0.0, along), vec4<f32>(9.0)).r * 255.0 / 20.0;
        }";
    Rig::each(module_path!(), "a_sharper_map_begins_where_the_last_one_was", |mut rig| {
        give(&mut rig, vec![(0xa800, painted(1024, |level, _, _| [level as u8 * 20; 4]))]);
        let levels = |rig: &Rig| {
            let maps = rig.material.as_ref().unwrap().arrays.maps().clone();
            run_probe(
                rig,
                code,
                "cs_probe",
                &|pipeline, pass, out| {
                    let first = rig.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                        label: None,
                        layout: &pipeline.get_bind_group_layout(0),
                        entries: &[horizon_gpu::BindGroupEntry { binding: 7, resource: out.as_entire_binding() }],
                    });
                    pass.set_bind_group(0, &first, &[]);
                    pass.set_bind_group(3, &maps.bind_group(&rig.gpu, &pipeline.get_bind_group_layout(3)), &[]);
                },
                [4, 1],
                16,
            )
        };
        let near = |found: Vec<f32>, wanted: [f32; 4]| {
            assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.1), "{found:?}, not {wanted:?}");
        };
        near(levels(&rig), [0.0, 0.0, 1.0, 2.0]);
        let mut material = rig.material.take().unwrap();
        material.arrays.ease(&rig.gpu, &[(0xa800, 1)]);
        assert!(material.arrays.is_easing());
        rig.material = Some(material);
        near(levels(&rig), [1.0, 1.0, 1.0, 2.0]);
        let mut material = rig.material.take().unwrap();
        for _ in 0..crate::trial::EASE_MAPS.get() as u32 {
            material.arrays.ease(&rig.gpu, &[]);
        }
        assert!(!material.arrays.is_easing());
        rig.material = Some(material);
        near(levels(&rig), [0.0, 0.0, 1.0, 2.0]);
    });
}

/// A floor to the horizon with a map whose levels hold their own number. A fragment shader samples it as
/// hardware does, from its quads, and `surface_at` from its gradients.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn mip_choice_matches_hardware_quads() {
    const SIZE: [u32; 2] = [1280, 720];
    const TILING: f32 = 24.0;
    let quads = "
        @fragment fn fs_quads(in: MaskedOut) -> @location(0) vec4<f32> {
            return vec4<f32>(textureSample(linear_maps_1024, map_sampler, in.uv * 24.0, 0u).r * 255.0 / 20.0, 1.0, 0.0, 0.0);
        }";
    let code = "
        @group(0) @binding(0) var<uniform> view: GpuView;
        @group(0) @binding(1) var visibility: texture_2d<u32>;
        @group(0) @binding(7) var<storage, read_write> out: array<f32>;
        @compute @workgroup_size(8, 8) fn cs_probe(@builtin(global_invocation_id) id: vec3<u32>) {
            let visible = textureLoad(visibility, id.xy, 0).xy;
            var level = -1.0;
            if visible.x != 0u {
                let s = surface_at(visible, id.xy);
                level = sample_map(DATA_MAP, 0xa800u, s.uv * 24.0, s.uv_dx * 24.0, s.uv_dy * 24.0, vec4<f32>(0.0)).r * 255.0 / 20.0;
            }
            out[id.y * 1280u + id.x] = level;
        }";
    assert_eq!((map_handle(1024, MapKind::Data, 0), TILING), (0xa800, 24.0));
    Rig::each(module_path!(), "mip_choice_matches_hardware_quads", |mut rig| {
        give(&mut rig, vec![(0xa800, painted(1024, |level, _, _| [level as u8 * 20; 4]))]);
        let mut scene = Scene::new(&[upright_square()]);
        let floor = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        scene.add(BIN_MASKED, 0, Vec3::new(3.0, -1.5, 0.0), Quat::from_rotation_y(0.6) * floor, Vec3::splat(55.0));
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = View3D { extent: SIZE, ..Default::default() };
        let image = shade_with(&mut rig, &mut loaded, &view, &uniform_of(&view), HardwareRaster::VertexPulling);
        assert!(image.covered() > 300_000);

        let device = rig.gpu.device.clone();
        let desc = &vertex::PASSES[1];
        let layouts = desc.bind_group_layouts(&device);
        let module = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: None,
            source: horizon_gpu::ShaderSource::Wgsl((desc.source() + quads).into()),
        });
        let float = horizon_gpu::TextureFormat::Rgba16Float;
        let pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("quads"),
            layout: Some(&desc.pipeline_layout(&device, &layouts)),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some("vs_masked"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some("fs_quads"),
                compilation_options: Default::default(),
                targets: &[Some(float.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let maps = rig.material.as_ref().unwrap().maps().clone();
        let group = |layout: &horizon_gpu::BindGroupLayout, entries: &[(u32, horizon_gpu::BindingResource<'_>)]| {
            let entries: Vec<_> = entries
                .iter()
                .map(|(binding, r)| horizon_gpu::BindGroupEntry { binding: *binding, resource: r.clone() })
                .collect();
            device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries })
        };
        let params = uniform_buffer(&rig.gpu, "params", 256);
        rig.gpu.queue.write_buffer(&params, 0, bytemuck::bytes_of(&GpuRasterParams { bin: 1, second_pass: 0, phase: 0, pad: 0 }));
        let r = &loaded.resources;
        let targets = rig.targets.as_ref().unwrap();
        let one = horizon_gpu::BufferBinding { buffer: &params, offset: 0, size: horizon_gpu::BufferSize::new(16) };
        let bound = [
            group(&layouts[0], &[(0, targets.uniform.as_entire_binding()), (1, horizon_gpu::BindingResource::Buffer(one))]),
            group(
                &layouts[1],
                &[&r.instances, &r.headers, &r.page_table, &r.geometry_heap, &r.visible_clusters, &r.raster_list, &r.counters]
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (i as u32, b.as_entire_binding()))
                    .collect::<Vec<_>>(),
            ),
            group(&layouts[2], &[(0, r.materials.as_entire_binding()), (1, r.instance_materials.as_entire_binding())]),
            maps.bind_group(&rig.gpu, &layouts[3]),
        ];
        let target = Target::new(&rig.gpu, "quads", SIZE, 1, float, horizon_gpu::TextureUsages::RENDER_ATTACHMENT);
        let mut encoder = rig.device.encoder("quads");
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("quads"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            for (i, group) in (0..).zip(&bound) {
                pass.set_bind_group(i, group, if i == 0 { &[0] } else { &[] });
            }
            pass.draw(0..372, 0..1);
        }
        let hardware = rig.read(encoder, &[(&target.texture, horizon_gpu::TextureAspect::All, 2)]).remove(0);

        let ours = run_probe(
            &rig,
            code,
            "cs_probe",
            &|pipeline, pass, out| {
                let visibility = horizon_gpu::BindingResource::TextureView(&targets.visibility.view);
                let view = targets.uniform.as_entire_binding();
                let first = group(&pipeline.get_bind_group_layout(0), &[(0, view), (1, visibility), (7, out.as_entire_binding())]);
                pass.set_bind_group(0, &first, &[]);
                let geometry = [&r.instances, &r.headers, &r.page_table, &r.geometry_heap, &r.visible_clusters];
                let geometry: Vec<_> = (0..).zip(geometry.map(|b| b.as_entire_binding())).collect();
                pass.set_bind_group(1, &group(&pipeline.get_bind_group_layout(1), &geometry), &[]);
                pass.set_bind_group(3, &maps.bind_group(&rig.gpu, &pipeline.get_bind_group_layout(3)), &[]);
            },
            [SIZE[0] / 8, SIZE[1] / 8],
            u64::from(SIZE[0] * SIZE[1]) * 4,
        );

        // A quad has one level for its four pixels, that of its middle, and ours changes from pixel to pixel. So
        // it is the four together that have to agree, to within what the level changes on them. A quad counts when
        // all of it is on one triangle.
        let (mut worst, mut far, mut sum, mut quads) = (0f32, 0, 0.0, 0);
        let mut seen = [false; 11];
        let theirs = |pixel: usize| half(hardware[pixel * 2] & 0xffff);
        for pixel in 0..ours.len() {
            assert_eq!(ours[pixel] >= 0.0, half(hardware[pixel * 2] >> 16) == 1.0, "both see the same pixels");
        }
        for y in (0..SIZE[1]).step_by(2) {
            for x in (0..SIZE[0]).step_by(2) {
                let quad = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| image.at(x + i, y + j));
                if quad.iter().any(|p| image.ids[*p][0] == 0 || image.ids[*p] != image.ids[quad[0]]) {
                    continue;
                }
                let off = quad.iter().map(|p| ours[*p] - theirs(*p)).sum::<f32>().abs() / 4.0;
                let (low, high) = quad.iter().fold((f32::MAX, 0f32), |(lo, hi), p| (lo.min(ours[*p]), hi.max(ours[*p])));
                assert!(off < 0.05 + high - low, "{}: {off} at {x}, {y}, where ours are {low} to {high}", rig.name);
                far += usize::from(off > 0.04);
                worst = worst.max(off);
                sum += off;
                quads += 1;
                seen[theirs(quad[0]).round() as usize] = true;
            }
        }
        println!(
            "{}: {quads} quads, levels {seen:?}, off by {:.4} on average and {worst:.4} at most, {far} by more than 0.04",
            rig.name,
            sum / quads as f32
        );
        assert!(quads > 100_000 && seen[..6].iter().all(|s| *s));
        // Those are in the last rows before the horizon, where the level changes with every row.
        assert!(far * 100 < quads, "{}", rig.name);
    });
}

fn grid_only(major: f32) -> GpuMaterial {
    GpuMaterial {
        base_color: [0.0, 0.0, 0.0, 1.0],
        shader_class: CLASS_PROTOTYPE,
        grid_major: u32::MAX,
        grid_minor: 0,
        grid_major_m: major,
        ..Default::default()
    }
}

/// Walls of every scale, seen flat with 100 pixels a metre. The lines are where the metres are.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn grid_is_one_metre_at_any_scale() {
    Rig::each(module_path!(), "grid_is_one_metre_at_any_scale", |mut rig| {
        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let deep = Quat::from_rotation_z(0.4);
        for (label, scale, turn) in [
            ("1", Vec3::ONE, Quat::IDENTITY),
            ("25", Vec3::splat(25.0), Quat::IDENTITY),
            ("25 x 3", Vec3::new(25.0, 3.0, 1.0), Quat::IDENTITY),
            ("mirrored", Vec3::new(-7.3, 4.1, 2.0), Quat::IDENTITY),
            ("a quarter turn", Vec3::new(3.0, 25.0, 0.1), quarter),
            ("turned", Vec3::splat(25.0), deep),
        ] {
            let mut scene = Scene::new(&[upright_square()]);
            scene.materials = vec![grid_only(1.0)];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::new(0.37, 1.91, -3.0), turn, scale);
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(12.0, [1200, 1200]);
            view.camera.position = Vec3::new(0.0, 2.0, 0.0);
            let image = shade(&mut rig, &mut loaded, &view);
            // The jitter of the rig moves the image by a part of a pixel.
            let jitter = Vec2::new(0.37, -0.21) / 100.0;
            let world = |along: f32, axis: usize| match axis {
                0 => (along + 0.5) / 100.0 - 6.0 - jitter.x,
                _ => 2.0 + 6.0 - (along + 0.5) / 100.0 - jitter.y,
            };
            // Rows and columns between two lines, and away from the numbers beside every fifth.
            let wanted = |axis: usize| (0..1200).find(|i| (world(*i as f32, axis) - 2.25).abs() < 0.006).unwrap();
            let mut lines = 0;
            for axis in 0..2 {
                let fixed = wanted(1 - axis);
                let pixel = |i: u32| if axis == 0 { image.at(i, fixed) } else { image.at(fixed, i) };
                let mut run: Option<(f32, f32)> = None;
                let mut found = vec![];
                for i in 0..1200 {
                    let share = if image.ids[pixel(i)][0] == 0 { 0.0 } else { image.color[pixel(i)].x };
                    if share > 0.02 {
                        let (sum, weight) = run.unwrap_or_default();
                        run = Some((sum + world(i as f32, axis) * share, weight + share));
                    } else if let Some((sum, weight)) = run.take() {
                        // 3 cm wide. At the edge of the wall a line can be cut.
                        if (weight - 3.0).abs() < 0.2 {
                            found.push(sum / weight);
                        }
                    }
                }
                let covered = (0..1200).filter(|i| image.ids[pixel(*i)][0] != 0).count() as f32 / 100.0;
                for line in &found {
                    assert!((line - line.round()).abs() < 0.003, "{} {label}: a line at {line}", rig.name);
                }
                assert!(found.windows(2).all(|p| ((p[0] - p[1]).abs() - 1.0).abs() < 0.005), "{label}: {found:?}");
                assert!(found.len() as f32 > covered - 1.5 && found.len() as f32 <= covered + 1.0, "{label}: {found:?} on {covered} m");
                lines += found.len();
            }
            println!("{} scale {label}: {lines} lines, each on its metre", rig.name);
        }
    });
}

/// Reads the numbers beside the lines, seen from each of the six sides a block has.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn every_fifth_line_says_its_metre() {
    const GLYPHS: [u32; 12] = [
        0x6999996, 0x2622227, 0x691248f, 0x6916196, 0x999f111, 0xf88e196, 0x688e996, 0xf112244, 0x6996996, 0x6997116, 0xf000, 0x66,
    ];
    use std::f32::consts::{FRAC_PI_2, PI};
    Rig::each(module_path!(), "every_fifth_line_says_its_metre", |mut rig| {
        // The camera's turn, and the axes that then point right and up.
        let sides = [
            (Quat::IDENTITY, Vec3::X, Vec3::Y),
            (Quat::from_rotation_y(PI), -Vec3::X, Vec3::Y),
            (Quat::from_rotation_y(FRAC_PI_2), -Vec3::Z, Vec3::Y),
            (Quat::from_rotation_y(-FRAC_PI_2), Vec3::Z, Vec3::Y),
            (Quat::from_rotation_x(-FRAC_PI_2), Vec3::X, -Vec3::Z),
            (Quat::from_rotation_z(PI) * Quat::from_rotation_x(-FRAC_PI_2), -Vec3::X, -Vec3::Z),
        ];
        for (number, (turn, right, up)) in sides.into_iter().enumerate() {
            for (spacing, corner) in [(1.0, Vec2::new(-10.0, 15.0)), (1.0, Vec2::new(0.0, -125.0)), (0.25, Vec2::new(6.25, -2.5))] {
                let forward = turn * Vec3::NEG_Z;
                assert!((turn * Vec3::X - right).length() < 1e-5 && (turn * Vec3::Y - up).length() < 1e-5, "side {number}");
                let mut scene = Scene::new(&[upright_square()]);
                scene.materials = vec![grid_only(spacing)];
                scene.instance_materials = vec![0];
                let crossing = right * corner.x + up * corner.y;
                scene.add(BIN_OPAQUE, 0, crossing + forward * 3.0, turn, Vec3::splat(20.0));
                everything_first(&mut scene);
                let mut loaded = rig.load(&scene);
                // Ten pixels a texel of the digits.
                let mut view = flat_view(1.8 * spacing, [600, 600]);
                view.camera.rotation = turn;
                view.camera.position = crossing + (right + up) * 0.5 * spacing;
                let mut uniform = uniform_of(&view);
                uniform.view_proj = crate::view::view_projection(&view.camera, 1.0, Vec2::ZERO).to_cols_array_2d();
                let image = shade_with(&mut rig, &mut loaded, &view, &uniform, HardwareRaster::MeshShaders);
                let lit = |texel: Vec2| {
                    let metres = texel * 0.03 * spacing - 0.5 * spacing;
                    let pixel = Vec2::new(metres.x, -metres.y) * 600.0 / (1.8 * spacing) + 300.0;
                    let at = image.at(pixel.x as u32, pixel.y as u32);
                    assert_ne!(image.ids[at][0], 0);
                    image.color[at].x > 0.5
                };
                // From the texel at the lower left of the first glyph.
                let read = |from: Vec2| {
                    let glyph = |place: usize| {
                        let bits = (0..28).fold(0, |bits, i| {
                            let texel = Vec2::new(place as f32 * 5.0 + (i % 4) as f32, 6.0 - (i / 4) as f32) + 0.5;
                            bits << 1 | u32::from(lit(from + texel))
                        });
                        GLYPHS.iter().position(|g| *g == bits).map(|g| b"0123456789-."[g] as char)
                    };
                    (0..6).map_while(glyph).collect::<String>()
                };
                let text = |metres: f32| format!("{}", if metres == 0.0 { 0.0 } else { metres });
                let expected = [corner.x * right.element_sum(), corner.y * up.element_sum()].map(text);
                let width = expected[1].len() as f32 * 5.0 - 1.0;
                let middle = 0.5 / 0.03;
                let found = [read(Vec2::new(2.0, middle - 3.5)), read(Vec2::new(middle - 0.5 * width, 2.0))];
                assert_eq!(found, expected, "{} side {number}, lines {spacing} m apart", rig.name);
            }
        }
    });
}

/// 256 slots in three clusters, four instances with materials of their own, and every class.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn every_material_slot_resolves() {
    Rig::each(module_path!(), "every_material_slot_resolves", |mut rig| {
        let shapes = [0u32, 98, 196].map(|first| Shape {
            slots: (0..98).map(|i| ((first + i) % 256) as u8).collect(),
            ..Shape::sheet()
        });
        let mut scene = Scene::new(&shapes);
        let mut random = Random(41);
        scene.materials = (0..1500u32)
            .map(|i| GpuMaterial {
                base_color: [random.unit(), random.unit(), random.unit(), 1.0],
                metallic: random.unit(),
                roughness: random.unit(),
                clearcoat: random.unit(),
                clearcoat_roughness: (i % 16) as f32 / 15.0,
                emissive: [random.unit() * 9.0, 0.0, 2.0],
                shader_class: i % 4,
                ..Default::default()
            })
            .collect();
        // Each instance starts somewhere else, and no two neighbours share a material.
        scene.instance_materials = (0..1200).map(|i| (i * 7 + 3) % 1500).collect();
        for i in 0..12u32 {
            let place = Vec3::new((i % 4) as f32 * 2.1 - 3.15, (i / 4) as f32 * 2.1 - 2.1, -4.0);
            let instance = scene.place(place, Quat::IDENTITY, Vec3::ONE);
            scene.instances[instance as usize].material_base = i % 4 * 300 + 11;
            scene.show(if i % 5 == 0 { BIN_MASKED } else { BIN_OPAQUE }, instance, i / 4);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = flat_view(6.6, [1601, 1201]);
        for path in PATHS {
            let image = shade_with(&mut rig, &mut loaded, &view, &uniform_of(&view), path);
            let mut seen = vec![false; 4 * 256];
            for (pixel, id) in image.ids.iter().enumerate() {
                if id[0] == 0 {
                    assert_eq!(image.hdr[pixel], Vec4::ZERO);
                    continue;
                }
                let item = scene.visible[id[0] as usize - 1];
                let slot = usize::from(scene.cluster(item.cluster).triangle(id[1] as usize).material_slot);
                let base = scene.instances[item.instance as usize].material_base as usize;
                let m = &scene.materials[scene.instance_materials[base + slot] as usize];
                seen[item.instance as usize % 4 * 256 + slot] = true;
                let class = m.shader_class;
                let base = Vec4::from(m.base_color).truncate();
                let near = |a: f32, b: f32| (a - b).abs() < 0.005;
                let color = image.color[pixel];
                let place = format!("{} {path:?}: slot {slot} of {}, pixel {pixel}", rig.name, item.instance);
                assert_eq!(image.class[pixel], class, "{place}");
                assert!((color.truncate() - base).abs().max_element() < 0.005, "{place}: {color}, not {base}");
                assert!(class == CLASS_UNLIT || near(color.w, m.metallic), "{place}");
                let params = image.params[pixel];
                assert!(class == CLASS_UNLIT || near(params.x, m.roughness), "{place}");
                assert_eq!(params.y, 1.0, "{place}");
                assert!(near(params.z, if class == CLASS_CLEARCOAT { m.clearcoat } else { 0.0 }), "{place}");
                let coat = if class == CLASS_CLEARCOAT { (m.clearcoat_roughness * 15.0).round() as u32 } else { 0 };
                assert_eq!(image.coat_roughness[pixel], coat, "{place}");
                let light = Vec3::from(m.emissive) + if class == CLASS_UNLIT { base } else { Vec3::ZERO };
                assert!((image.hdr[pixel].truncate() - light).abs().max_element() < 0.01, "{place}");
            }
            let missing = seen.iter().filter(|s| !**s).count();
            println!("{} {path:?}: {} px, {missing} of 1,024 slots unseen", rig.name, image.covered());
            assert_eq!(missing, 0);
        }
    });
}

/// Every pixel is in a tile of its class's list, and no tile is there twice.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn tiles_are_listed_once_for_each_of_their_classes() {
    Rig::each(module_path!(), "tiles_are_listed_once_for_each_of_their_classes", |mut rig| {
        let mut random = Random(6);
        let mut scene = Scene::crowd(300, 0.2..1.0, &mut random);
        scene.materials = (0..16).map(|i| GpuMaterial { shader_class: i, ..Default::default() }).collect();
        scene.instance_materials = (0..16).collect();
        for i in 0..scene.instances.len() {
            scene.instances[i].material_base = i as u32 % 16;
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        for extent in [[1283, 717], [320, 200]] {
            let view = View3D { extent, ..Default::default() };
            let image = shade(&mut rig, &mut loaded, &view);
            let [columns, rows] = tiles_of(extent);
            let mut expected = vec![vec![]; 16];
            for tile in 0..columns * rows {
                let (x, y) = (tile % columns, tile / columns);
                let mut classes = 0u32;
                for i in 0..64 {
                    let (px, py) = (x * 8 + i % 8, y * 8 + i / 8);
                    if px < extent[0] && py < extent[1] && image.ids[image.at(px, py)][0] != 0 {
                        let item = scene.visible[image.ids[image.at(px, py)][0] as usize - 1];
                        // Leaves are drawn in the pass of what has no class of its own, so their tiles are listed there.
                        let class = item.instance % 16;
                        classes |= 1 << if class == CLASS_FOLIAGE { 0 } else { class };
                    }
                }
                (0..16).filter(|c| classes >> c & 1 == 1).for_each(|c| expected[c].push(x | y << 16));
            }
            let tiles = &rig.material.as_ref().unwrap().tiles;
            let bytes = pollster::block_on(rig.device.read_buffer(&tiles.buffer, 0, tiles.buffer.size())).unwrap();
            let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
            for (class, expected) in expected.iter_mut().enumerate() {
                let count = expected.len() as u32;
                assert_eq!(words[class * 4..][..4], [TILE_ROW, count.div_ceil(TILE_ROW), 1, count], "class {class}");
                let first = 64 + class * tiles.capacity as usize;
                let mut listed = words[first..][..count as usize].to_vec();
                listed.sort_unstable();
                expected.sort_unstable();
                assert_eq!(&listed, expected, "{} class {class}", rig.name);
            }
        }
    });
}

/// 129,600 tiles of one class, twice what one row of workgroups may hold.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn one_class_can_fill_a_4k_view() {
    Rig::each(module_path!(), "one_class_can_fill_a_4k_view", |mut rig| {
        let mut scene = Scene::new(&[Shape::square()]);
        scene.materials = vec![GpuMaterial { base_color: [1.0, 0.25, 0.0, 1.0], ..Default::default() }];
        scene.instance_materials = vec![0];
        scene.add(BIN_OPAQUE, 0, Vec3::new(0.0, 0.0, -3.0), Quat::IDENTITY, Vec3::splat(50.0));
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let image = shade(&mut rig, &mut loaded, &View3D { extent: [3840, 2160], ..Default::default() });
        let shaded = image.color.iter().filter(|c| c.x > 0.99 && c.w < 0.01).count();
        assert_eq!((image.covered(), shaded), (3840 * 2160, 3840 * 2160), "{}", rig.name);
    });
}

/// Both paths cut the same pixels out of the same crowd, and a flat square shows where the holes are.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_masked_bin_cuts_holes() {
    let dots = |level: u32, x: u32, y: u32| {
        let cell = 64 >> level.min(6);
        [255, 255, 255, if (x / cell + y / cell) % 2 == 0 { 255 } else { 0 }]
    };
    let whole = GpuMaterial { flags: MATERIAL_TWO_SIDED, ..Default::default() };
    let cut = |handle: u16| GpuMaterial { alpha_cutoff: 0.5, base_color_map: handle.into(), ..whole };
    Rig::each(module_path!(), "the_masked_bin_cuts_holes", |mut rig| {
        let handle = map_handle(512, MapKind::Color, 3);
        give(&mut rig, vec![(handle, painted(512, dots))]);
        let mut scene = Scene::new(&[upright_square()]);
        let faint = GpuMaterial { base_color: [1.0, 1.0, 1.0, 0.4], ..cut(0) };
        let tiled = GpuMaterial { uv_scale: [0.5, 0.25], ..cut(handle) };
        // Opaque, cut, cut and tiled, with a map that isn't there, and cut away by its own alpha.
        scene.materials = vec![GpuMaterial { base_color_map: handle.into(), ..whole }, cut(handle), tiled, cut(handle + 1), faint];
        scene.instance_materials = (0..5).collect();
        for i in 0..10u32 {
            let turn = if i < 5 { Quat::IDENTITY } else { Quat::from_rotation_y(std::f32::consts::PI) };
            let place = Vec3::new((i % 5) as f32 * 2.0 - 4.0, (i / 5) as f32 * 2.0 - 1.0, -3.0);
            let instance = scene.place(place, turn, Vec3::ONE);
            scene.instances[instance as usize].material_base = i % 5;
            scene.show(BIN_MASKED, instance, 0);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = flat_view(4.0, [1920, 768]);
        for path in PATHS {
            let image = shade_with(&mut rig, &mut loaded, &view, &uniform_of(&view), path);
            let mut holes = [0; 10];
            for y in 0..768 {
                for x in 0..1920 {
                    // 192 pixels a metre, and a square has 512 texels in 384 pixels.
                    let at = Vec2::new((x as f32 + 0.5 - 0.37) / 192.0, 4.0 - (y as f32 + 0.5 - 0.21) / 192.0);
                    let (column, row) = ((at.x / 2.0) as usize, (at.y / 2.0) as usize);
                    let (number, inside) = (row.min(1) * 5 + column.min(4), at / 2.0 - Vec2::new(column as f32, row as f32));
                    let mut uv = Vec2::new(inside.x, 1.0 - inside.y);
                    if number >= 5 {
                        uv.x = 1.0 - uv.x;
                    }
                    let edge = |v: f32, cells: f32| ((v * cells).fract() - 0.5).abs() > 0.47;
                    let scale = if number % 5 == 2 { Vec2::new(0.5, 0.25) } else { Vec2::ONE };
                    if edge(uv.x, 8.0 * scale.x) || edge(uv.y, 8.0 * scale.y) || uv.min_element() < 0.01 || uv.max_element() > 0.99 {
                        continue;
                    }
                    let cell = (uv * scale * 8.0).floor();
                    let solid = match number % 5 {
                        0 | 3 => true,
                        4 => false,
                        _ => (cell.x + cell.y) % 2.0 == 0.0,
                    };
                    let id = image.ids[image.at(x, y)][0];
                    assert_eq!(id, if solid { number as u32 + 1 } else { 0 }, "{} {path:?} at {x}, {y}", rig.name);
                    holes[number] += usize::from(!solid);
                }
            }
            println!("{} {path:?}: {holes:?} px cut out", rig.name);
        }

        let mut random = Random(19);
        let mut shapes = Shape::all();
        for shape in &mut shapes {
            shape.uvs = shape.vertices.iter().map(|v| Vec2::new(v.x + v.z, v.y) * 0.8).collect();
        }
        for (count, size) in [(900, 0.2..1.5), (40_000, 0.01..0.06)] {
            let mut scene = Scene::crowd(count, size, &mut random);
            let parts = Scene::new(&shapes);
            scene.take_clusters(parts);
            scene.materials = vec![cut(handle), whole];
            scene.instance_materials = vec![0, 1];
            for i in 0..scene.instances.len() {
                scene.instances[i].material_base = u32::from(i % 7 == 0);
            }
            scene.gather(BIN_MASKED);
            scene.split(0.4, &mut random);
            let mut loaded = rig.load(&scene);
            let mut solid = scene;
            solid.materials[0].alpha_cutoff = 0.0;
            let mut solid = rig.load(&solid);
            for extent in [[1280, 720], [641, 359]] {
                let view = View3D { extent, ..Default::default() };
                let [vertex, mesh] = PATHS.map(|path| rig.draw(&mut loaded, &view, path));
                let whole = rig.draw(&mut solid, &view, HardwareRaster::MeshShaders);
                let (differ, cut) = (vertex.difference(&mesh), whole.difference(&mesh));
                println!("{} {count} clusters: {differ} px differ between the paths, {cut} are cut", rig.name);
                assert_eq!(differ, 0, "{}", rig.name);
                assert!(cut > whole.covered() / 10);
            }
        }
    });
}

/// The masked bin draws a crowd of one-sided materials as the opaque bin does, mirrored instances included, and
/// shows more of it when they are two-sided.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn one_sided_materials_hide_their_backs_in_the_masked_bin() {
    Rig::each(module_path!(), "one_sided_materials_hide_their_backs_in_the_masked_bin", |mut rig| {
        let mut random = Random(37);
        for (count, size) in [(900, 0.2..1.5), (40_000, 0.01..0.06)] {
            let mut scene = Scene::crowd(count, size, &mut random);
            let mirrored = scene.instances.iter().filter(|i| i.flags & INSTANCE_MIRRORED != 0).count();
            assert!((count / 4..count * 3 / 4).contains(&mirrored));
            scene.gather(BIN_OPAQUE);
            let mut opaque = rig.load(&scene);
            scene.gather(BIN_MASKED);
            let mut both_sides = rig.load(&scene);
            // The cutoff takes nothing away, but has the shader look.
            scene.materials = vec![GpuMaterial { alpha_cutoff: 0.5, ..Default::default() }];
            let mut one_side = rig.load(&scene);
            for extent in [[1280, 720], [641, 359]] {
                let view = View3D { extent, ..Default::default() };
                for path in PATHS {
                    let expected = rig.draw(&mut opaque, &view, path);
                    let differ = rig.draw(&mut one_side, &view, path).difference(&expected);
                    let backs = rig.draw(&mut both_sides, &view, path).difference(&expected);
                    println!("{} {path:?}, {count} clusters: {differ} px differ from the opaque bin, {backs} px of backs", rig.name);
                    assert_eq!(differ, 0, "{} {path:?}", rig.name);
                    assert!(backs > 10_000);
                }
            }
        }
    });
}

/// One colour in each array, in all formats, before and after an array grows and a layer is replaced. Each material has the same
/// map in all of its places, and only the one for its kind may show it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn maps_reach_every_array_and_survive_growth() {
    use MapKind::{Color, Data, Normal};
    use TextureFormat3D::{Bc5, Bc7, Rgba8};
    let color = |i: u32| [40 + i as u8 * 12, 250 - i as u8 * 14, 100, 255];
    Rig::each(module_path!(), "maps_reach_every_array_and_survive_growth", |mut rig| {
        assert!(rig.gpu.caps.bc);
        // The largest are in blocks only, for the sake of memory.
        let maps = [
            (512, Color, 0, Rgba8),
            (512, Color, 15, Rgba8),
            (1024, Color, 2, Rgba8),
            (2048, Color, 1, Bc7),
            (4096, Color, 0, Bc7),
            (512, Data, 9, Bc7),
            (1024, Data, 0, Rgba8),
            (2048, Data, 3, Bc7),
            (512, Normal, 1, Bc5),
            (1024, Normal, 5, Rgba8),
            (4096, Normal, 0, Bc5),
        ];
        let late = [
            (512, Color, 16, Rgba8),
            (512, Color, 70, Rgba8),
            (512, Data, 40, Bc7),
            (2048, Color, 4, Bc7),
            (4096, Color, 1, Bc7),
            (2048, Normal, 2, Bc5),
        ];
        let all: Vec<_> = maps.iter().chain(&late).copied().collect();
        let texture = |i: usize, (size, _, _, format): (u32, MapKind, u32, TextureFormat3D)| {
            let color = color(i as u32);
            match format {
                Rgba8 => painted(size, |_, _, _| color),
                Bc7 => plain_bc7(size, color),
                Bc5 => plain_bc5(size, color),
            }
        };
        let handles: Vec<_> = all.iter().map(|(size, kind, layer, _)| map_handle(*size, *kind, *layer)).collect();
        let mut scene = Scene::new(&[upright_square()]);
        scene.materials = handles
            .iter()
            .map(|h| GpuMaterial {
                base_color_map: (*h).into(),
                emissive: [1.0; 3],
                emissive_map: (*h).into(),
                orm_map: (*h).into(),
                normal_map: (*h).into(),
                roughness: 1.0,
                metallic: 1.0,
                ..Default::default()
            })
            .collect();
        scene.instance_materials = (0..all.len() as u32).collect();
        for i in 0..all.len() as u32 {
            let instance = scene.place(Vec3::new(i as f32 - 8.0, 0.0, -3.0), Quat::IDENTITY, Vec3::splat(0.45));
            scene.instances[instance as usize].material_base = i;
            scene.show(BIN_OPAQUE, instance, 0);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = flat_view(2.0, [1360, 160]);
        let linear_of = |channel: u8| {
            let c = f32::from(channel) / 255.0;
            if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let mut check = |rig: &mut Rig, colors: &[Option<[u8; 4]>]| {
            let image = shade(rig, &mut loaded, &view);
            for (i, color) in colors.iter().enumerate() {
                let at = image.at(i as u32 * 80 + 38, 85);
                assert_eq!(image.ids[at][0], i as u32 + 1);
                let (found, params, light) = (image.color[at].truncate(), image.params[at], image.hdr[at].truncate());
                let place = format!("{} {:?}", rig.name, all[i]);
                let Some(color) = color else {
                    // A texture that hasn't arrived changes nothing, and gives no light.
                    assert_eq!((found, params.truncate(), light), (Vec3::ONE, Vec2::ONE, Vec3::ZERO), "{place}");
                    assert!((image.normal[at] - Vec3::Z).length() < 0.001, "{place}");
                    continue;
                };
                let texel = color.map(|c| if all[i].1 == Color { linear_of(c) } else { f32::from(c) / 255.0 });
                let rgb = Vec4::from(texel).truncate();
                let mut expected = (Vec3::ONE, Vec3::ZERO, Vec2::ONE, Vec3::Z);
                match all[i].1 {
                    Color => (expected.0, expected.1) = (rgb, rgb),
                    Data => expected.2 = Vec2::new(rgb.y, rgb.x),
                    Normal => {
                        let tilt = rgb.truncate() * 2.0 - 1.0;
                        expected.3 = tilt.extend((1.0 - tilt.length_squared()).max(0.0).sqrt()).normalize();
                    }
                }
                assert!((found - expected.0).abs().max_element() < 0.015, "{place}: {found}, not {}", expected.0);
                assert!((light - expected.1).abs().max_element() < 0.015, "{place}: {light}, not {}", expected.1);
                assert!((params.truncate() - expected.2).abs().max_element() < 0.015, "{place}: {params}, not {}", expected.2);
                let normal = image.normal[at];
                assert!((normal - expected.3).length() < 0.03, "{place}: {normal}, not {}", expected.3);
            }
        };
        check(&mut rig, &vec![None; all.len()]);
        give(&mut rig, maps.iter().enumerate().map(|(i, m)| (handles[i], texture(i, *m))).collect());
        let mut colors: Vec<_> = (0..all.len()).map(|i| (i < maps.len()).then(|| color(i as u32))).collect();
        check(&mut rig, &colors);
        give(&mut rig, late.iter().enumerate().map(|(i, m)| (handles[i + maps.len()], texture(i + maps.len(), *m))).collect());
        colors = (0..all.len()).map(|i| Some(color(i as u32))).collect();
        check(&mut rig, &colors);
        give(&mut rig, vec![(handles[1], painted(512, |_, _, _| [9, 200, 30, 255]))]);
        colors[1] = Some([9, 200, 30, 255]);
        check(&mut rig, &colors);

        // What can't be used is named, and leaves the rest as it was.
        let mut loaded = rig.load(&Scene::new(&[upright_square()]));
        let (scene, material) = (&mut loaded.resources, rig.material.as_mut().unwrap());
        assert_ne!(scene.material_maps.generation(), material.maps().generation());
        let mixed = map_handle(2048, MapKind::Data, 4);
        let far = map_handle(512, MapKind::Color, 300);
        let bad = [
            (mixed, Arc::new(painted(2048, |_, _, _| [0; 4]))),
            (far, Arc::new(painted(512, |_, _, _| [0; 4]))),
            (5, Arc::new(plain_bc7(512, [0; 4]))),
        ]
        .map(|(handle, texture)| TexturePart::whole(handle, texture));
        let expected = [
            MapError::MixedFormats { handle: mixed, format: TextureFormat3D::Rgba8 },
            MapError::NoLayer { handle: far, layers: 256 },
            MapError::NotAHandle { handle: 5 },
        ];
        assert_eq!(material.upload(&rig.gpu, scene, &bad), expected);
        assert_eq!(scene.material_maps.generation(), material.maps().generation());
        let mut plain = rig.gpu.clone();
        plain.caps.bc = false;
        let handle = map_handle(4096, MapKind::Data, 0);
        let part = TexturePart::whole(handle, Arc::new(plain_bc7(4096, [0; 4])));
        assert_eq!(material.upload(&plain, scene, &[part]), [MapError::NoBlocks { handle }]);
        check(&mut rig, &colors);
    });
}

/// Normals under every kind of transform, with and without a normal map, seen from both sides.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn normals_follow_scale_mirrors_and_maps() {
    Rig::each(module_path!(), "normals_follow_scale_mirrors_and_maps", |mut rig| {
        let handle = map_handle(512, MapKind::Normal, 0);
        // Tilted to the right and, less, to the top of the image.
        let tilt = Vec3::new(0.5, 0.3, (1.0f32 - 0.25 - 0.09).sqrt());
        let texel = (tilt * 0.5 + 0.5) * 255.0;
        let texel = [texel.x, texel.y, texel.z, 255.0].map(|v| v.round() as u8);
        give(&mut rig, vec![(handle, plain_bc5(512, texel))]);
        let slanted = Vec3::new(0.35, -0.2, 0.9).normalize();
        let mut shapes = [upright_square(), upright_square()];
        shapes[0].normals = vec![slanted; 4];
        shapes[1].normals = vec![slanted; 4];
        shapes[1].uvs.iter_mut().for_each(|uv| uv.x = 1.0 - uv.x);
        let mut scene = Scene::new(&shapes);
        let plain = GpuMaterial { flags: MATERIAL_TWO_SIDED, ..Default::default() };
        scene.materials = vec![plain, GpuMaterial { normal_map: handle.into(), ..plain }];
        scene.instance_materials = vec![0, 1];
        let mut random = Random(3);
        for i in 0..64u32 {
            let sign = |bit: u32| if i >> bit & 1 == 0 { 1.0 } else { -1.0 };
            let size = if i % 5 == 0 { 0.004 } else { 0.8 };
            let scale = Vec3::new(sign(1) * random.between(0.4, 1.0), sign(2) * random.between(0.4, 1.0), sign(3) * random.between(0.4, 3.0));
            let turn = Quat::from_rotation_y(random.between(-0.9, 0.9) + if i & 32 != 0 { std::f32::consts::PI } else { 0.0 })
                * Quat::from_rotation_z(random.between(0.0, 6.0));
            let direction = Vec3::new((i % 8) as f32 - 3.5, (i / 8) as f32 - 3.5, -8.0);
            let instance = scene.place(direction * size, turn, scale * size * 0.6);
            scene.instances[instance as usize].material_base = i & 1;
            scene.show(BIN_MASKED, instance, i >> 4 & 1);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let camera = Camera { near: 0.001, projection: Projection3D::Perspective { fov: 60.0 }, ..Default::default() };
        let view = View3D { extent: [1024, 1024], camera, ..Default::default() };
        let image = shade(&mut rig, &mut loaded, &view);
        let mut seen = [0; 64];
        let mut worst = 0f32;
        for (pixel, id) in image.ids.iter().enumerate().filter(|(_, id)| id[0] != 0) {
            let number = id[0] as usize - 1;
            let rows = scene.instances[number].world.map(|r| DVec4::from(r.map(f64::from)));
            let m = DMat3::from_cols(rows[0].truncate(), rows[1].truncate(), rows[2].truncate()).transpose();
            let eye = DVec3::new(rows[0].w, rows[1].w, rows[2].w);
            let mut n = (m.inverse().transpose() * slanted.as_dvec3()).normalize();
            let face = (m.inverse().transpose() * DVec3::Z).normalize();
            if face.dot(eye) > 0.0 {
                n = -n;
            }
            if number & 1 == 1 {
                // The image's right and top on the surface, made square with the normal.
                let right = m * if number >> 4 & 1 == 1 { DVec3::NEG_X } else { DVec3::X };
                let right = (right - n * n.dot(right)).normalize();
                let across = n.cross(right);
                let top = across * (m * DVec3::Y).dot(across).signum();
                n = (right * f64::from(tilt.x) + top * f64::from(tilt.y) + n * f64::from(tilt.z)).normalize();
            }
            seen[number] += 1;
            let off = (image.normal[pixel].as_dvec3() - n).length() as f32;
            worst = worst.max(off);
            assert!(off < 0.012, "{} instance {number}: {}, not {n}", rig.name, image.normal[pixel]);
        }
        println!("{}: normals are off by {worst} at most", rig.name);
        assert!(seen.iter().all(|s| *s > 200), "{seen:?}");
    });
}

/// The map of a triplanar material lies in metres on every side, upright on walls, and the normal map with it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn triplanar_maps_lie_in_metres() {
    Rig::each(module_path!(), "triplanar_maps_lie_in_metres", |mut rig| {
        let (color, normal) = (map_handle(512, MapKind::Color, 0), map_handle(512, MapKind::Normal, 0));
        let quarters = |level: u32, x: u32, y: u32| {
            let half = (256 >> level).max(1);
            [if x < half { 255 } else { 0 }, if y < half { 255 } else { 0 }, 0, 255]
        };
        give(&mut rig, vec![(color, painted(512, quarters)), (normal, painted(512, |_, _, _| [204, 128, 230, 255]))]);
        for (turn, right, up) in [
            (Quat::IDENTITY, Vec3::X, Vec3::Y),
            (Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2), Vec3::Z, Vec3::Y),
            (Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2), Vec3::X, -Vec3::Z),
        ] {
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            let mut scene = Scene::new(&[shape]);
            scene.materials = vec![GpuMaterial {
                base_color_map: color.into(),
                normal_map: normal.into(),
                flags: MATERIAL_TRIPLANAR,
                uv_scale: [0.5, 0.5],
                ..Default::default()
            }];
            scene.instance_materials = vec![0];
            let forward = turn * Vec3::NEG_Z;
            scene.add(BIN_OPAQUE, 0, forward * 2.0, turn, Vec3::new(9.0, 4.0, 1.0));
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(6.0, [600, 600]);
            view.camera.rotation = turn;
            let image = shade(&mut rig, &mut loaded, &view);
            for y in (3..600).step_by(7) {
                for x in (3..600).step_by(7) {
                    let at = Vec2::new((x as f32 + 0.13) / 100.0 - 3.0, 3.0 - (y as f32 + 0.29) / 100.0);
                    // The image is 2 m wide, and its v runs down.
                    let uv = Vec2::new(at.x, -at.y) * 0.5;
                    let share = uv - uv.floor();
                    if (share * 2.0).fract().min_element() < 0.03 || (share * 2.0).fract().max_element() > 0.97 {
                        continue;
                    }
                    let expected = Vec3::new(f32::from(share.x < 0.5), f32::from(share.y < 0.5), 0.0);
                    let pixel = image.at(x, y);
                    let found = image.color[pixel].truncate();
                    assert!((found - expected).abs().max_element() < 0.01, "{} {right} {up} at {at}: {found}", rig.name);
                    let n = image.normal[pixel];
                    assert!(n.dot(right) > 0.2 && n.dot(up).abs() < 0.02 && n.dot(-forward) > 0.8, "{} {right}: {n}", rig.name);
                }
            }
        }
    });
}

/// A layer whose map holds 2 x 2 images shows each of them somewhere, whichever layer it is.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_layer_of_ground_mixes_its_four_variants() {
    Rig::each(module_path!(), "a_layer_of_ground_mixes_its_four_variants", |mut rig| {
        const COLORS: [[u8; 4]; 4] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]];
        let color = map_handle(512, MapKind::Color, 0);
        let masks = [0, 1, 2].map(|number| map_handle(512, MapKind::Data, number));
        let half = |level: u32| (256 >> level).max(1);
        let images = |level: u32, x: u32, y: u32| COLORS[(x / half(level)).min(1) as usize + 2 * (y / half(level)).min(1) as usize];
        let plain = |color: [u8; 4]| painted(512, move |_: u32, _: u32, _: u32| color);
        let [nothing, red, blue] = [[0, 0, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255]].map(plain);
        give(&mut rig, vec![(color, painted(512, images)), (masks[0], nothing), (masks[1], red), (masks[2], blue)]);
        for (at, mask) in [0, 1, 3].into_iter().zip(masks) {
            let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            let mut scene = Scene::new(&[shape]);
            let mut layers = [-1.0; 4];
            layers[at] = 1.0;
            scene.materials = vec![
                GpuMaterial { base_color_map: mask.into(), uv_scale: [1.0 / 64.0; 2], metallic: 1.0, shader_class: CLASS_GROUND, reserved: layers, ..Default::default() },
                GpuMaterial {
                    base_color: [1.0; 4],
                    base_color_map: color.into(),
                    roughness: 1.0,
                    uv_scale: [0.5; 2],
                    flags: MATERIAL_TRIPLANAR,
                    reserved: [0.0, 0.0, 0.0, 2.0],
                    ..Default::default()
                },
            ];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 2.0, down, Vec3::new(30.0, 30.0, 1.0));
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(40.0, [600, 600]);
            view.camera.rotation = down;
            let image = shade(&mut rig, &mut loaded, &view);
            let mut seen = [0; 4];
            for y in (3..600).step_by(5) {
                for x in (3..600).step_by(5) {
                    let pixel = image.at(x, y);
                    assert_eq!(image.class[pixel], CLASS_GROUND, "{}", rig.name);
                    let found = image.color[pixel].truncate();
                    let is = |of: &[u8; 4]| (found - Vec3::new(f32::from(of[0]), f32::from(of[1]), f32::from(of[2])) / 255.0).abs().max_element() < 0.02;
                    if let Some(one) = COLORS.iter().position(is) {
                        seen[one] += 1;
                    }
                }
            }
            println!("{}: layer {at} shows {seen:?}", rig.name);
            assert!(seen.iter().all(|count| *count > 100) && seen.iter().sum::<u32>() > 7_000, "{} layer {at}: {seen:?}", rig.name);
            assert!(seen[0] > seen[1] && seen[0] > seen[2] && seen[0] > seen[3], "the first lies on most of it: {seen:?}");
        }
    });
}

/// A floor whose mask goes from the base to red along x. The base has high and low stripes, and red is as high as
/// their middle, so it fills the low ones first.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_higher_layer_of_ground_wins() {
    Rig::each(module_path!(), "the_higher_layer_of_ground_wins", |mut rig| {
        let (mask, orm) = (map_handle(512, MapKind::Data, 0), map_handle(512, MapKind::Data, 1));
        let ramp = |level: u32, x: u32, _| [(255 * x / (511 >> level).max(1)) as u8, 0, 0, 255];
        let stripes = |level: u32, _, y: u32| [255, 128, 0, if y < (256 >> level).max(1) { 255 } else { 0 }];
        give(&mut rig, vec![(mask, painted(512, ramp)), (orm, painted(512, stripes))]);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        // The last one has the ramp in its vertices, and a tint that must not count for it.
        for (yaw, center, layers, vertices) in
            [(0.0, 0.0, 2, false), (0.0, 1.0, 2, false), (0.6, 0.0, 2, false), (0.0, 0.0, 1, false), (0.0, 0.0, 2, true)]
        {
            let turn = Quat::from_rotation_y(yaw);
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            if vertices {
                shape.colors = [0, 255, 255, 0].map(|red| [red, 0, 0, 255]).into();
            }
            let mut scene = Scene::new(&[shape]);
            let layer = |red: f32, green: f32| GpuMaterial {
                base_color: [red, green, 0.0, 1.0],
                metallic: 1.0,
                roughness: 1.0,
                uv_scale: [1.0; 2],
                flags: MATERIAL_TRIPLANAR,
                ..Default::default()
            };
            scene.materials = vec![
                GpuMaterial {
                    base_color_map: if vertices { 0 } else { mask.into() },
                    flags: if vertices { MATERIAL_VERTEX_MASK } else { 0 },
                    uv_scale: [0.125; 2],
                    clearcoat: center,
                    metallic: 1.0,
                    shader_class: CLASS_GROUND,
                    reserved: [1.0, if layers == 2 { 2.0 } else { -1.0 }, -1.0, -1.0],
                    ..Default::default()
                },
                GpuMaterial { orm_map: orm.into(), reserved: [1.0, 0.0, 0.0, 0.0], ..layer(0.0, 1.0) },
                layer(1.0, 0.0),
            ];
            scene.instance_materials = vec![0];
            let half = if vertices { 4.0 } else { 20.0 };
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 2.0, turn * down, Vec3::new(half, half, 1.0));
            let half_as_bright = u32::from_le_bytes([128, 128, 128, 255]);
            if vertices {
                scene.instances[0].tint = half_as_bright;
            }
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(6.0, [600, 600]);
            view.camera.rotation = down;
            let image = shade(&mut rig, &mut loaded, &view);
            let mut seen = [0; 2];
            for y in (3..600).step_by(7) {
                for x in (3..600).step_by(7) {
                    // The camera looks down with -Z at the top of the picture.
                    let at = Vec3::new((x as f32 + 0.5) / 100.0 - 3.0, 0.0, (y as f32 + 0.5) / 100.0 - 3.0);
                    let red = (((turn.inverse() * at).x - center) / 8.0 + 0.5).clamp(0.0, 1.0);
                    let stripe = at.z - at.z.floor();
                    let high = stripe < 0.5;
                    // Where they change, and where both are as high.
                    let line = if high { 0.75 } else { 0.25 };
                    if (stripe * 2.0).fract() < 0.04 || (stripe * 2.0).fract() > 0.96 || (red - line).abs() < 0.03 {
                        continue;
                    }
                    let is_red = layers == 2 && red > line;
                    seen[usize::from(is_red)] += 1;
                    let pixel = image.at(x, y);
                    assert_eq!(image.class[pixel], CLASS_GROUND, "{}", rig.name);
                    let expected = if is_red { Vec3::X } else { Vec3::Y } * if vertices { 128.0 / 255.0 } else { 1.0 };
                    let found = image.color[pixel].truncate();
                    assert!((found - expected).abs().max_element() < 0.01, "{} {yaw} {center} at {at}, {red}: {found}", rig.name);
                    let rough = if is_red { 1.0 } else { 0.5 };
                    assert!((image.params[pixel].x - rough).abs() < 0.01, "{} at {at}: {}", rig.name, image.params[pixel]);
                    assert!(image.normal[pixel].y > 0.99);
                }
            }
            assert!(seen[0] > 1000 && (layers == 1 || seen[1] > 1000), "{} {seen:?}", rig.name);
        }
    });
}

/// Filtered grass maps may have a few counts of blue across the whole mip even on dielectric ground.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn distant_grass_keeps_cover_through_compression_noise() {
    Rig::each(module_path!(), "distant_grass_keeps_cover_through_compression_noise", |mut rig| {
        let orm = map_handle(512, MapKind::Data, 0);
        let metal = map_handle(512, MapKind::Data, 1);
        let four = map_handle(512, MapKind::Data, 2);
        let five = map_handle(512, MapKind::Data, 3);
        give(&mut rig, vec![
            (orm, painted(512, |_, _, _| [255, 255, 6, 128])),
            (metal, painted(512, |_, _, _| [255, 255, 128, 128])),
            (four, painted(512, |_, _, _| [255, 255, 4, 128])),
            (five, painted(512, |_, _, _| [255, 255, 5, 128])),
        ]);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let mut view = flat_view(2.0, [64; 2]);
        view.camera.rotation = down;
        for (tag, map, class, alpha) in [
            (2048, four, CLASS_GROUND | 8, 1.0),
            (2048, five, CLASS_GROUND | 8, 1.0),
            (2048, orm, CLASS_GROUND | 8, 1.0),
            (0, orm, CLASS_GROUND, 6.0 / 255.0),
            (2048, metal, CLASS_GROUND, 128.0 / 255.0),
        ] {
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            shape.uvs = vec![Vec2::new(0.0, 4.0); 4];
            shape.colors = vec![[0, 0, 0, 255]; 4];
            let mut scene = Scene::new(&[shape]);
            scene.materials = vec![
                GpuMaterial {
                    flags: MATERIAL_VERTEX_MASK,
                    shader_class: CLASS_GROUND,
                    reserved: [1.0, -1.0, -1.0, -1.0],
                    ..Default::default()
                },
                GpuMaterial {
                    base_color: [1.0; 4],
                    metallic: 1.0,
                    roughness: 1.0,
                    uv_scale: [1.0; 2],
                    orm_map: map.into(),
                    flags: MATERIAL_TRIPLANAR,
                    ..Default::default()
                },
            ];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 20.0, down, Vec3::splat(4.0));
            scene.instances[0].user = tag;
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let image = shade(&mut rig, &mut loaded, &view);
            let pixel = image.at(32, 32);
            assert_eq!(image.class[pixel], class, "{} tag {tag} map {map}", rig.name);
            assert!((image.color[pixel].w - alpha).abs() < 0.01, "{}", image.color[pixel]);
        }
    });
}

/// The same grass with and without a second layer too low to contribute. A small red share
/// takes the general blend path. The field, the shifted patches and the wind stay in place.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn turf_layer_matches_the_height_blend() {
    Rig::each(module_path!(), "turf_layer_matches_the_height_blend", |mut rig| {
        let orm = map_handle(512, MapKind::Data, 0);
        let tint = map_handle(512, MapKind::Color, 0);
        let bump = map_handle(512, MapKind::Normal, 0);
        give(&mut rig, vec![
            (orm, painted(512, |_, x, y| [180 + (x % 64) as u8, 210, 0, 100 + (y % 64) as u8])),
            (tint, painted(512, |_, x, y| [x as u8, y as u8, 90, 255])),
            (bump, painted(512, |_, x, y| [112 + (x % 32) as u8, 112 + (y % 32) as u8, 255, 255])),
        ]);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let mut draw = |red, height| {
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            shape.uvs = vec![Vec2::new(0.0, 4.0); 4];
            shape.colors = vec![[red, 0, 0, 255]; 4];
            let mut scene = Scene::new(&[shape]);
            scene.materials = vec![
                GpuMaterial {
                    flags: MATERIAL_VERTEX_MASK,
                    shader_class: CLASS_GROUND,
                    metallic: 1.0,
                    reserved: [1.0, 2.0, -1.0, -1.0],
                    ..Default::default()
                },
                GpuMaterial {
                    base_color: [1.0; 4],
                    roughness: 1.0,
                    normal_scale: 1.0,
                    uv_scale: [0.5; 2],
                    orm_map: orm.into(),
                    normal_map: bump.into(),
                    base_color_map: tint.into(),
                    flags: MATERIAL_TRIPLANAR,
                    reserved: [0.25, 0.0, 0.65, 1.0],
                    ..Default::default()
                },
                GpuMaterial { base_color: [1.0, 0.0, 0.0, 1.0], ..Default::default() },
            ];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 20.0, down, Vec3::splat(64.0));
            scene.instances[0].user = 2048;
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(height, [128; 2]);
            view.camera.rotation = down;
            shade(&mut rig, &mut loaded, &view)
        };
        for height in [4.0, 64.0] {
            let single = draw(0, height);
            let blended = draw(8, height);
            assert_eq!(single.covered(), 128 * 128);
            assert_eq!(single.class, blended.class);
            for i in 0..single.color.len() {
                assert!((single.color[i] - blended.color[i]).abs().max_element() < 0.01);
                assert!((single.normal[i] - blended.normal[i]).length() < 0.001);
                assert!((single.params[i] - blended.params[i]).abs().max_element() < 0.005);
            }
        }
    });
}

/// A layer lies on steep ground of the base by itself, half of it where it begins, and not on what is painted with another one.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn rock_comes_out_where_the_ground_is_steep() {
    Rig::each(module_path!(), "rock_comes_out_where_the_ground_is_steep", |mut rig| {
        let mask = map_handle(512, MapKind::Data, 0);
        give(&mut rig, vec![(mask, painted(512, |_, _, _| [255, 0, 0, 255]))]);
        let steep = [30.0f32, 40.0].map(|degrees| degrees.to_radians().cos());
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let band = std::cell::Cell::new([0.0f32; 3]);
        let mut green = |degrees: f32, path: bool, steep: [f32; 2]| {
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            let mut scene = Scene::new(&[shape]);
            let layer = |color: [f32; 4]| GpuMaterial { base_color: color, roughness: 1.0, uv_scale: [1.0; 2], flags: MATERIAL_TRIPLANAR, ..Default::default() };
            scene.materials = vec![
                GpuMaterial {
                    base_color_map: if path { mask.into() } else { 0 },
                    uv_scale: [0.01; 2],
                    shader_class: CLASS_GROUND,
                    reserved: [1.0, 2.0, 3.0, -1.0],
                    ..Default::default()
                },
                layer([0.0, 0.0, 1.0, 1.0]),
                layer([1.0, 0.0, 0.0, 1.0]),
                GpuMaterial { clearcoat: steep[0], clearcoat_roughness: steep[1], emissive: band.get(), ..layer([0.0, 1.0, 0.0, 1.0]) },
            ];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 2.0, Quat::from_rotation_z(degrees.to_radians()) * down, Vec3::new(20.0, 20.0, 1.0));
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let mut view = flat_view(2.0, [64; 2]);
            view.camera.rotation = down;
            let image = shade(&mut rig, &mut loaded, &view);
            let pixel = image.at(32, 32);
            assert_eq!(image.class[pixel], CLASS_GROUND, "{}", rig.name);
            image.color[pixel].truncate()
        };
        for (degrees, rock) in [(0.0, 0.0), (28.0, 0.0), (35.0, 0.5), (42.0, 1.0), (60.0, 1.0)] {
            let found = green(degrees, false, steep);
            println!("{degrees} degrees, {found}");
            assert!((found.y - rock).abs() < if rock == 0.5 { 0.2 } else { 0.01 } && found.x < 0.01, "{degrees}: {found}");
        }
        assert!(green(60.0, true, steep).x > 0.99, "a path goes over the rock");
        assert!(green(60.0, false, [0.0; 2]).z > 0.99, "a layer without a rule only lies where it is painted");
        // The ground lies 2 m below the camera, which is at the middle of the world.
        band.set([-3.0, 5.0, 0.5]);
        assert!(green(0.0, false, [0.0; 2]).y > 0.99 && green(60.0, false, steep).y > 0.99, "it lies between the heights");
        assert!(green(0.0, false, steep).z > 0.99, "it is high enough and not steep enough");
        band.set([1.0, 5.0, 0.5]);
        assert!(green(0.0, false, [0.0; 2]).z > 0.99, "the ground is too low");
    });
}

/// One repeat of a picture is the same as the next, unless the layer changes its colour or moves its pictures about.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn nobody_sees_the_ground_repeat() {
    Rig::each(module_path!(), "nobody_sees_the_ground_repeat", |mut rig| {
        let map = map_handle(512, MapKind::Color, 0);
        let ramps = |level: u32, x: u32, y: u32| {
            let last = (511 >> level).max(1);
            [(255 * x / last) as u8, (255 * y / last) as u8, 128, 255]
        };
        give(&mut rig, vec![(map, painted(512, ramps))]);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let mut look = |variation: f32, scatter: f32| {
            let mut shape = upright_square();
            shape.normals = vec![Vec3::Z; 4];
            let mut scene = Scene::new(&[shape]);
            scene.materials = vec![
                GpuMaterial { shader_class: CLASS_GROUND, reserved: [1.0, -1.0, -1.0, -1.0], ..Default::default() },
                GpuMaterial {
                    base_color: [1.0; 4],
                    base_color_map: map.into(),
                    roughness: 1.0,
                    uv_scale: [1.0; 2],
                    flags: MATERIAL_TRIPLANAR,
                    reserved: [0.0, 0.0, variation, scatter],
                    ..Default::default()
                },
            ];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Y * 2.0, down, Vec3::new(40.0, 40.0, 1.0));
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            // 25 pixels for a metre, which is one repeat.
            let mut view = flat_view(24.0, [600, 600]);
            view.camera.rotation = down;
            let image = shade(&mut rig, &mut loaded, &view);
            let places = (0..575 * 575).map(|i| (i % 575, i / 575));
            places.map(|(x, y)| [(x, y), (x + 25, y)].map(|(x, y)| image.color[image.at(x, y)].truncate())).collect::<Vec<_>>()
        };
        let (plain, changed, moved) = (look(0.0, 0.0), look(1.0, 0.0), look(0.0, 1.0));
        let others = |of: &[[Vec3; 2]]| {
            of.iter().filter(|[a, b]| (*a - *b).abs().max_element() > 0.03).count() as f32 / of.len() as f32
        };
        let middle = |of: &[[Vec3; 2]]| of.iter().map(|[a, _]| *a).sum::<Vec3>() / of.len() as f32;
        assert!(others(&plain) < 0.01, "{}: {}", rig.name, others(&plain));
        assert!(others(&moved) > 0.5, "{}: {}", rig.name, others(&moved));
        // Neither makes the ground brighter or darker as a whole.
        for of in [&changed, &moved] {
            assert!((middle(of) / middle(&plain) - 1.0).abs().max_element() < 0.12, "{}: {} {}", rig.name, middle(of), middle(&plain));
        }
        // Blue is the same everywhere in the picture, so it shows the change alone.
        let blues = changed.iter().map(|[a, _]| a.z / plain[0][0].z);
        let (least, most) = blues.fold((9.0f32, 0.0f32), |(least, most), v| (least.min(v), most.max(v)));
        assert!((0.5..0.9).contains(&least) && (1.1..1.5).contains(&most), "{}: {least} to {most}", rig.name);
    });
}

/// A normal map of 512 px whose slopes lie as they do on rough ground, and a map that has in alpha what its smaller levels lose.
/// They are made as the cooker makes them.
fn bumps() -> [CookedTexture; 2] {
    let waves = [(37, 11, 0.3), (-23, 41, 1.1), (5, -47, 2.0), (43, 29, 0.7), (-31, -19, 4.0), (13, 53, 5.0), (17, -33, 0.2), (-49, 7, 3.0)];
    let slope = |x: u32, y: u32| {
        let at = Vec2::new(x as f32, y as f32) / 512.0 * std::f32::consts::TAU;
        let wave = |(right, down, start): (i32, i32, f32)| {
            let way = Vec2::new(right as f32, down as f32);
            0.12 * way.normalize() * (way.dot(at) + start).cos()
        };
        waves.into_iter().map(wave).sum::<Vec2>()
    };
    let mut level: Vec<Vec3> = (0..512 * 512).map(|i| (-slope(i % 512, i / 512)).extend(1.0).normalize()).collect();
    let mut maps = [vec![], vec![]];
    for shift in 0..10 {
        let byte = |v: f32| (v * 255.0).round() as u8;
        let direction = |n: &Vec3| (n.normalize() * 0.5 + 0.5).extend(1.0).to_array().map(byte);
        maps[0].push(level.iter().flat_map(direction).collect());
        let lost = |n: &Vec3| [255, 255, 255, byte(1.0 - (1.0 - n.length()).max(0.0).sqrt())];
        maps[1].push(level.iter().flat_map(lost).collect());
        let side = 512usize >> shift;
        let mean = |i: usize| {
            let at = i / (side / 2) * 2 * side + i % (side / 2) * 2;
            (level[at] + level[at + 1] + level[at + side] + level[at + side + 1]) / 4.0
        };
        if side > 1 {
            level = (0..side * side / 4).map(mean).collect();
        }
    }
    maps.map(|mips| CookedTexture { format: TextureFormat3D::Rgba8, size: 512, mips })
}

/// From afar the bumps of a rough plate are smaller than a pixel. Its highlight then stays as bright on the whole as it is close
/// by, and doesn't become a small bright spot as on varnish.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_rough_plate_does_not_shine_from_afar() {
    Rig::each(module_path!(), "a_rough_plate_does_not_shine_from_afar", |mut rig| {
        let (normal, lost) = (map_handle(512, MapKind::Normal, 0), map_handle(512, MapKind::Data, 0));
        let [normals, losses] = bumps();
        give(&mut rig, vec![(normal, normals), (lost, losses)]);
        let name = rig.name;
        // The mean of all pixels for a light that is twice each of these degrees away from the eye.
        let mut highlight = |material: GpuMaterial, repeats: f32| {
            let mut scene = Scene::new(&[upright_square()]);
            scene.materials = vec![GpuMaterial { normal_map: normal.into(), uv_scale: [repeats; 2], ..material }];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Z * 2.0, Quat::IDENTITY, Vec3::ONE);
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let image = shade(&mut rig, &mut loaded, &flat_view(2.0, [1024, 1024]));
            assert_eq!(image.covered(), 1024 * 1024);
            [0.0f32, 5.0, 10.0, 15.0].map(|degrees| {
                let half = Vec3::new(degrees.to_radians().sin(), 0.0, degrees.to_radians().cos());
                let light = Vec3::new((2.0 * degrees).to_radians().sin(), 0.0, (2.0 * degrees).to_radians().cos());
                let sent = image.normal.iter().zip(&image.params).map(|(n, params)| {
                    // `lobe` of shade.wgsl without the colour.
                    let (nl, nv, nh) = (n.dot(light).max(0.0), n.z.max(1e-3), n.dot(half).max(0.0));
                    let a2 = (params.x * params.x).max(0.002).powi(2);
                    let d = nh * nh * (a2 - 1.0) + 1.0;
                    let lit = nl * (nv * nv * (1.0 - a2) + a2).sqrt() + nv * (nl * nl * (1.0 - a2) + a2).sqrt();
                    f64::from(a2 / (std::f32::consts::PI * d * d) * 0.5 / lit.max(1e-5) * nl)
                });
                sent.sum::<f64>() / f64::from(1024 * 1024)
            })
        };
        for (strength, polished) in [(1.0, 0.26), (0.5, 0.26), (1.0, 0.5)] {
            let bare = GpuMaterial { roughness: polished, normal_scale: strength, ..Default::default() };
            let kept = GpuMaterial { orm_map: lost.into(), ..bare };
            let near = highlight(kept, 1.0);
            for repeats in [16.0, 64.0] {
                let share = |far: [f64; 4]| [0, 1, 2, 3].map(|at| far[at] / near[at]);
                let (far, varnish) = (share(highlight(kept, repeats)), share(highlight(bare, repeats)));
                println!("{name}: strength {strength}, roughness {polished}, {repeats} repeats: {far:.2?} of near by, {varnish:.2?} without the map");
                assert!(far.iter().all(|share| (0.65..1.6).contains(share)), "{name}: {far:?}");
                assert!(varnish[0] > 1.4 * far[0], "{name}: {varnish:?}, so the plate says nothing");
            }
        }
    });
}

/// Where a layer of ground has heights in alpha, green has what its bumps lose, or a roughness that is larger by it already.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn ground_is_as_rough_as_its_bumps_say() {
    Rig::each(module_path!(), "ground_is_as_rough_as_its_bumps_say", |mut rig| {
        let (normal, surface) = (map_handle(512, MapKind::Normal, 0), map_handle(512, MapKind::Data, 0));
        give(&mut rig, vec![
            (normal, painted(512, |_, _, _| [128, 128, 255, 255])),
            (surface, painted(512, |_, _, _| [255, 204, 0, 153])),
        ]);
        let wide = |roughness: f32, lost: f32| (roughness.powi(4) + 2.0 * lost * lost).powf(0.25);
        for (bumps, expected) in [(0.0, 0.3 * 0.8), (1.0, wide(0.3 * 0.8, 0.4)), (2.0, wide(0.3, 0.2))] {
            let mut scene = Scene::new(&[upright_square()]);
            let layer = GpuMaterial {
                roughness: 0.3,
                flags: MATERIAL_TRIPLANAR,
                normal_map: normal.into(),
                orm_map: surface.into(),
                reserved: [0.0, bumps, 0.0, 0.0],
                ..Default::default()
            };
            let ground = GpuMaterial { shader_class: CLASS_GROUND, reserved: [1.0, -1.0, -1.0, -1.0], ..Default::default() };
            scene.materials = vec![ground, layer];
            scene.instance_materials = vec![0];
            scene.add(BIN_OPAQUE, 0, Vec3::NEG_Z * 2.0, Quat::IDENTITY, Vec3::ONE);
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let image = shade(&mut rig, &mut loaded, &flat_view(2.0, [64, 64]));
            let found = image.params[image.at(32, 32)].x;
            assert!((found - expected).abs() < 0.01, "{} {bumps}: {found}, not {expected}", rig.name);
        }
    });
}

/// Where each point was a frame ago, in 64 bits.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn motion_leads_back_to_the_last_frame() {
    Rig::each(module_path!(), "motion_leads_back_to_the_last_frame", |mut rig| {
        let mut scene = Scene::crowd(60, 0.2..1.0, &mut Random(8));
        everything_first(&mut scene);
        for i in (1..scene.instances.len()).step_by(2) {
            let mut before = scene.instances[i].world;
            before[0][3] += 0.2;
            before[1][3] -= 0.1;
            before[2][0] *= 1.2;
            scene.instances[i].prev_world = before;
        }
        let mut loaded = rig.load(&scene);
        // Two kilometres out a 32-bit place has steps of an eighth of a millimetre, so nothing may be counted from the origin.
        let away = Vec3::new(1000.0, 50.0, -2000.0);
        let mut far = Scene::crowd(60, 0.2..1.0, &mut Random(8));
        everything_first(&mut far);
        far.instances.clone_from(&scene.instances);
        for instance in &mut far.instances {
            for i in 0..3 {
                instance.world[i][3] += away[i];
                instance.prev_world[i][3] += away[i];
            }
        }
        let mut far_away = rig.load(&far);
        // By up to a quarter of a metre.
        const POWER: u32 = 12;
        scene.sway(POWER);
        let mut in_the_wind = rig.load(&scene);
        let still = Camera { position: Vec3::new(100.0, 20.0, -7.0) * 0.01, ..Default::default() };
        let turned = Camera {
            position: still.position + Vec3::new(0.1, 0.05, -0.2),
            rotation: Quat::from_rotation_y(0.03) * Quat::from_rotation_x(-0.02),
            ..still
        };
        let flat = |c: Camera| Camera { projection: Projection3D::Orthographic { height: 9.0 }, ..c };
        let out = |c: Camera| Camera { position: c.position + away, ..c };
        for (label, camera, previous) in [
            ("still", still, still),
            ("moving", still, turned),
            ("orthographic", flat(still), flat(turned)),
            ("wind", still, turned),
            ("still, far away", out(still), out(still)),
            ("moving, far away", out(still), out(turned)),
        ] {
            let view = View3D { extent: [800, 450], camera, previous, cut: false, ..Default::default() };
            let size = Vec2::new(800.0, 450.0);
            let inputs = crate::view::ViewInputs {
                size: view.extent,
                jitter: Vec2::new(0.3, -0.4) * 2.0 / size,
                previous_jitter: Vec2::new(-0.2, 0.1) * 2.0 / size,
                ..Default::default()
            };
            let mut uniform = crate::view::gpu_view(&view, &inputs);
            let windy = label == "wind";
            if windy {
                crate::wind::tests::blow(&mut uniform, 4.0);
            }
            let (scene, loaded) = match label {
                "wind" => (&scene, &mut in_the_wind),
                _ if label.ends_with("away") => (&far, &mut far_away),
                _ => (&scene, &mut loaded),
            };
            let image = shade_with(&mut rig, loaded, &view, &uniform, HardwareRaster::MeshShaders);
            let matrix = |m: [[f32; 4]; 4]| DMat4::from_cols_array_2d(&m.map(|c| c.map(f64::from)));
            let (now, then) = (matrix(uniform.view_proj), matrix(uniform.prev_view_proj));
            let (eye, eye_then) = (Vec3::from(uniform.camera_pos).as_dvec3(), Vec3::from(uniform.prev_camera_pos).as_dvec3());
            let inverse = now.inverse();
            let jitter = uniform.jitter.map(f64::from);
            let (mut worst, mut sky, mut moved) = (0f64, 0, 0);
            for (pixel, id) in image.ids.iter().enumerate() {
                let at = DVec2::new((pixel % 800) as f64 + 0.5, (pixel / 800) as f64 + 0.5) / size.as_dvec2();
                let ndc = DVec2::new(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0);
                let before = if id[0] == 0 {
                    sky += 1;
                    let far = inverse * ndc.extend(0.0).extend(1.0);
                    (far.truncate() + (eye - eye_then) * far.w).extend(far.w)
                } else {
                    let item = scene.visible[id[0] as usize - 1];
                    let instance = &scene.instances[item.instance as usize];
                    moved += usize::from(instance.world != instance.prev_world);
                    let cluster = scene.cluster(item.cluster);
                    let vertices = cluster.triangle(id[1] as usize).vertices;
                    let corners_in = |table: &GpuWind| {
                        vertices.map(|v| {
                            let steps = |word| crate::wind::tests::steps(word, instance, POWER, table);
                            let gone = if windy { steps(cluster.last_word(v as usize)) } else { [0; 3] };
                            cluster.position(v as usize).as_dvec3() + DVec3::from(gone.map(f64::from)) / 16_384.0
                        })
                    };
                    let (corners, corners_before) = (corners_in(&uniform.wind), corners_in(&uniform.wind_before));
                    let place = |rows: [[f32; 4]; 3], p: DVec3| {
                        let r = rows.map(|r| DVec4::from(r.map(f64::from)).dot(p.extend(1.0)));
                        DVec3::from(r)
                    };
                    let clip = corners.map(|c| now * (place(instance.world, c) - eye).extend(1.0));
                    let l = exact_lambda(&clip, ndc);
                    let local = corners_before[0] * l.x + corners_before[1] * l.y + corners_before[2] * l.z;
                    (place(instance.prev_world, local) - eye_then).extend(1.0)
                };
                let clip = then * before;
                let expected = if clip.w <= 0.0 {
                    DVec2::splat(2.0)
                } else {
                    let old = DVec2::new(clip.x, clip.y) / clip.w - DVec2::new(jitter[2], jitter[3]);
                    let new = ndc - DVec2::new(jitter[0], jitter[1]);
                    ((new - old) * DVec2::new(0.5, -0.5)).clamp(DVec2::splat(-2.0), DVec2::splat(2.0))
                };
                // In pixels, beside what a half float can hold.
                let off = (image.motion[pixel].as_dvec2() - expected).abs() * size.as_dvec2();
                let room = expected.abs() * size.as_dvec2() / 1024.0;
                worst = worst.max((off - room).max_element());
                let place = format!("{} {label}, pixel {pixel}: {}, not {expected}", rig.name, image.motion[pixel]);
                if label.starts_with("still") && (id[0] == 0 || scene.visible[id[0] as usize - 1].instance % 2 == 0) {
                    assert!(image.motion[pixel].abs().max_element() < 2e-5, "{place}");
                }
            }
            println!("{} {label}: {sky} px of sky, {moved} on what moved, off by {worst:.4} px at most", rig.name);
            assert!(moved > 5_000 && worst < 0.05);
        }
    });
}

/// Until deferred lighting is there the fixed sun lights the image, and only that image.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_fixed_sun_lights_what_faces_it() {
    Rig::each(module_path!(), "the_fixed_sun_lights_what_faces_it", |mut rig| {
        let mut shape = Shape::ball();
        shape.normals = shape.vertices.clone();
        let mut scene = Scene::new(&[shape]);
        let look = |shader_class| GpuMaterial { base_color: [0.5; 4], shader_class, clearcoat: 1.0, ..Default::default() };
        scene.materials = (0..4).map(look).collect();
        scene.instance_materials = (0..4).collect();
        for i in 0..4u32 {
            let instance = scene.place(Vec3::new(i as f32 * 2.5 - 3.75, 0.0, -5.0), Quat::IDENTITY, Vec3::ONE);
            scene.instances[instance as usize].material_base = i;
            scene.show(BIN_OPAQUE, instance, 0);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = flat_view(3.0, [1000, 300]);
        let dark = shade(&mut rig, &mut loaded, &view);
        rig.material = Some(Material::with_sun(&rig.gpu, true));
        let lit = shade(&mut rig, &mut loaded, &view);
        for (pixel, id) in lit.ids.iter().enumerate() {
            let (light, none) = (lit.hdr[pixel], dark.hdr[pixel]);
            match id[0] {
                0 => assert_eq!((light, none), (Vec4::ZERO, Vec4::ZERO)),
                4 => assert!((light - Vec4::new(0.5, 0.5, 0.5, 1.0)).length() < 0.01 && light == none),
                _ => assert!(none == Vec4::W && light.min_element() > 0.0 && light.is_finite(), "{light}"),
            }
        }
        let top = lit.hdr[lit.at(125, 110)];
        let bottom = lit.hdr[lit.at(125, 230)];
        assert!(top.x > 2.0 * bottom.x, "{} {top} {bottom}", rig.name);
    });
}

/// What the rain takes of a colour that keeps in this much, as `soaked_color` in cover.wgsl has it.
fn soaked(color: Vec3, kept: f32) -> Vec3 {
    color * (1.0 - kept) / (1.0 - kept * color)
}

fn same(a: &Shaded, b: &Shaded) -> bool {
    let shines = a.coat_roughness == b.coat_roughness && a.hdr == b.hdr;
    a.ids == b.ids && a.color == b.color && a.normal == b.normal && a.params == b.params && a.class == b.class && shines
}

/// A roof 3 m over the ground on one side of `middle`, for all that the map can hold.
fn half_a_roof(middle: Vec3) -> Arc<Cover> {
    let mut cover = Cover::default();
    cover.follow(Vec2::new(middle.x, middle.z));
    while let Some(cell) = cover.next_cell() {
        cover.tell(cell, Some(middle.y + if cell.place().x > middle.x { 3.0 } else { 0.0 }));
    }
    Arc::new(cover)
}

/// Whoever has no rain pays nothing for it and has the picture from before there was any.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn nothing_changes_before_something_is_wet() {
    Rig::each(module_path!(), "nothing_changes_before_something_is_wet", |mut rig| {
        let mut random = Random(6);
        let mut scene = Scene::crowd(300, 0.2..1.0, &mut random);
        scene.materials = (0..7).map(|i| GpuMaterial { shader_class: i, ..Default::default() }).collect();
        scene.instance_materials = (0..7).collect();
        for i in 0..scene.instances.len() {
            scene.instances[i].material_base = i as u32 % 7;
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let view = View3D { extent: [640, 400], ..Default::default() };
        let before = shade(&mut rig, &mut loaded, &view);
        assert!(before.covered() > 10_000);
        let cloudy = Weather3D { clouds: 1.0, seconds: 3.0, ..Default::default() };
        // The shaders are made with the first drops, and nothing is drawn with them yet.
        for (weather, has) in [(cloudy.clone(), false), (Weather3D { rain: 0.5, ..cloudy }, true)] {
            rig.weather = Some(weather);
            assert!(same(&before, &shade(&mut rig, &mut loaded, &view)), "{}: another picture", rig.name);
            assert_eq!(rig.material.as_ref().unwrap().has_wet(), has, "{}", rig.name);
        }
        rig.weather = Some(Weather3D { wetness: 1.0, ..Default::default() });
        assert!(!same(&before, &shade(&mut rig, &mut loaded, &view)), "{}: rain does nothing", rig.name);
        rig.weather = None;
        assert!(same(&before, &shade(&mut rig, &mut loaded, &view)), "{}: something of it stays", rig.name);
    });
}

/// A strip of each kind of surface, half of it under a roof.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn rain_shows_under_the_open_sky_and_not_under_a_roof() {
    Rig::each(module_path!(), "rain_shows_under_the_open_sky_and_not_under_a_roof", |mut rig| {
        let floor = Vec3::new(40.3, 7.0, -17.9);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let color = Vec3::new(0.5, 0.3, 0.1);
        let of = |shader_class: u32| GpuMaterial { shader_class, base_color: color.extend(1.0).into(), clearcoat: 1.0, ..Default::default() };
        let layer = GpuMaterial { flags: MATERIAL_TRIPLANAR, ..of(CLASS_STANDARD) };
        let ground = GpuMaterial { reserved: [7.0, -1.0, -1.0, -1.0], clearcoat: 0.0, metallic: 1.0, ..of(CLASS_GROUND) };
        // With how much of the light water in it keeps in, and how smooth it can get.
        let kinds = [
            (of(CLASS_STANDARD), 0.45, Some(0.08)),
            (of(CLASS_STANDARD).soaking(0.0), 0.0, Some(0.08)),
            (GpuMaterial { metallic: 1.0, ..of(CLASS_STANDARD) }, 0.0, Some(0.08)),
            (of(CLASS_PROTOTYPE).soaking(1.0), 0.6, Some(0.08)),
            (of(CLASS_CLEARCOAT), 0.45, Some(0.08)),
            (of(CLASS_FOLIAGE), 0.45, Some(0.42)),
            (ground, 0.45, Some(0.08)),
            (of(CLASS_UNLIT), 0.0, None),
        ];
        let mut scene = Scene::new(&[Shape { normals: vec![Vec3::Z; 4], ..upright_square() }]);
        scene.materials = kinds.iter().map(|(material, ..)| *material).collect();
        // `ground` has it as its only layer.
        scene.materials.insert(7, layer);
        scene.instance_materials = vec![0, 1, 2, 3, 4, 5, 6, 8];
        for at in 0..8u32 {
            let instance = scene.place(floor + Vec3::Z * (at as f32 - 3.5), down, Vec3::new(4.0, 0.48, 1.0));
            scene.instances[instance as usize].material_base = at;
            scene.show(BIN_OPAQUE, instance, 0);
        }
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let mut view = flat_view(8.0, [800, 800]);
        (view.camera.position, view.camera.rotation) = (floor + Vec3::Y * 2.0, down);
        let dry = shade(&mut rig, &mut loaded, &view);
        let rain = |wetness| Some(Weather3D { rain: 1.0, wetness, cover: Some(half_a_roof(floor)), ..Default::default() });
        rig.weather = rain(1.0);
        let wet = shade(&mut rig, &mut loaded, &view);
        let mut seen = [[0; 2]; 8];
        for y in 0..800 {
            let strip = y as usize / 100;
            let (_, kept, film) = kinds[strip];
            let mut last: Option<f32> = None;
            for x in 5..795 {
                let i = wet.at(x, y);
                assert_eq!(dry.ids[i], wet.ids[i]);
                if dry.ids[i][0] == 0 {
                    continue;
                }
                let place = format!("{} strip {strip} at {x}, {y}", rig.name);
                // Between the middles of two cells, which are 40.25 and 40.75 here.
                let away = (x as f32 + 0.5) / 100.0 - 4.0;
                let [a, b] = [&dry, &wet].map(|image| (image.color[i].truncate(), image.params[i].x));
                if away < -0.06 {
                    seen[strip][0] += 1;
                    let expected = soaked(a.0, kept);
                    assert!((b.0 - expected).abs().max_element() < 0.012, "{place}: {} and not {expected}, dry {}", b.0, a.0);
                    let rough = film.map_or(a.1, |film| (a.1 * 0.4).max(film));
                    assert!((b.1 - rough).abs() < 0.01, "{place}: as rough as {} and not {rough}", b.1);
                } else if away > 0.46 {
                    seen[strip][1] += 1;
                    assert_eq!(a, b, "{place} is wet");
                }
                // No line where it begins to be dry. The lines of a prototype are as rough as they like.
                let is_even = last.is_none_or(|last| (-0.003..0.02).contains(&(b.1 - last)));
                assert!(is_even || kinds[strip].0.shader_class == CLASS_PROTOTYPE, "{place}: {last:?} and then {}", b.1);
                last = Some(b.1);
                assert_eq!((dry.class[i], dry.hdr[i]), (wet.class[i], wet.hdr[i]), "{place}");
            }
        }
        assert!(seen.iter().flatten().all(|many| *many > 20_000), "{seen:?}");
        // While it dries everything goes back evenly.
        let mean = |image: &Shaded| image.params.iter().map(|params| params.x).sum::<f32>();
        let dries: Vec<f32> = [1.0, 0.7, 0.4, 0.1].into_iter().map(|wetness| {
            rig.weather = rain(wetness);
            mean(&shade(&mut rig, &mut loaded, &view))
        }).collect();
        assert!(dries.windows(2).all(|two| two[0] < two[1]) && dries[3] < mean(&dry), "{}: {dries:?}", rig.name);
    });
}

/// Water stands on level ground and first in its hollows, not on a slope or under a roof, and it stays when the rest has dried.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn puddles_stand_where_the_ground_is_low() {
    Rig::each(module_path!(), "puddles_stand_where_the_ground_is_low", |mut rig| {
        let floor = Vec3::new(40.3, 7.0, -17.9);
        let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let mut scene = Scene::new(&[Shape { normals: vec![Vec3::Z; 4], ..upright_square() }]);
        scene.materials = vec![GpuMaterial { base_color: [0.4, 0.4, 0.4, 1.0], ..Default::default() }];
        scene.instance_materials = vec![0];
        let instance = scene.place(floor, down, Vec3::new(12.0, 12.0, 1.0));
        scene.show(BIN_OPAQUE, instance, 0);
        everything_first(&mut scene);
        let mut loaded = rig.load(&scene);
        let mut view = flat_view(20.0, [800, 800]);
        (view.camera.position, view.camera.rotation) = (floor + Vec3::Y * 2.0, down);
        // Hollows on one side and mounds on the other, 4 m from each other and 4 cm deep, and a roof over one end.
        let mut cover = Cover::default();
        cover.follow(Vec2::new(floor.x, floor.z));
        while let Some(cell) = cover.next_cell() {
            let away = cell.place() - Vec2::new(floor.x, floor.z);
            let wave = 0.02 * (away.x * std::f32::consts::FRAC_PI_2).cos() * (away.y * std::f32::consts::FRAC_PI_2).cos();
            cover.tell(cell, Some(floor.y + if away.y > 7.0 { 3.0 } else { wave }));
        }
        let cover = Arc::new(cover);
        let dry = shade(&mut rig, &mut loaded, &view);
        let mut water = |puddles: f32| {
            rig.weather = Some(Weather3D { puddles, cover: Some(cover.clone()), ..Default::default() });
            let shot = shade(&mut rig, &mut loaded, &view);
            // In hollows, on mounds and under the roof: how many places there are and how many are smooth.
            let mut found = [[0usize; 2]; 3];
            for y in 0..800 {
                for x in 0..800 {
                    let i = shot.at(x, y);
                    if shot.ids[i][0] == 0 {
                        continue;
                    }
                    let away = (Vec2::new(x as f32, y as f32) + 0.5) / 40.0 - 10.0;
                    let wave = (away.x * std::f32::consts::FRAC_PI_2).cos() * (away.y * std::f32::consts::FRAC_PI_2).cos();
                    let of = if away.y > 7.8 { 2 } else if away.y > 5.5 || wave.abs() < 0.3 { continue } else { usize::from(wave > 0.0) };
                    found[of][0] += 1;
                    found[of][1] += usize::from(shot.params[i].x < 0.1);
                    if of == 2 {
                        assert_eq!((dry.color[i], dry.params[i]), (shot.color[i], shot.params[i]), "{} under the roof at {x}, {y}", rig.name);
                    }
                }
            }
            found.map(|[all, smooth]| smooth as f32 / all.max(1) as f32)
        };
        let [full, half, none] = [1.0, 0.5, 0.0].map(&mut water);
        println!("{}: {full:?} full, {half:?} half full, {none:?} empty", rig.name);
        assert!(full[0] > 1.5 * full[1] && (0.1..0.98).contains(&full[0]), "{}: {full:?}", rig.name);
        assert!(half[0] < full[0] && half[0] > 0.0 && none == [0.0; 3], "{}: {half:?} {none:?}", rig.name);
    });
}

/// The picture has the same roofs as whoever asks the map on the processor, and a slope is no roof for itself.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_card_finds_the_same_roofs() {
    let code = [
        crate::shaders::COVER,
        "
        @group(0) @binding(0) var<uniform> view: GpuView;
        @group(0) @binding(1) var cover_map: texture_2d<f32>;
        @group(0) @binding(2) var<storage, read> places: array<vec4<f32>>;
        @group(0) @binding(7) var<storage, read_write> out: array<f32>;
        @compute @workgroup_size(64) fn cs_probe(@builtin(global_invocation_id) id: vec3<u32>) {
            out[id.x] = open_to_sky(places[id.x].xyz, places[id.x].w);
        }",
    ]
    .concat();
    const PLACES: usize = 1 << 14;
    Rig::each(module_path!(), "the_card_finds_the_same_roofs", |mut rig| {
        let mut random = Random(11);
        let middle = Vec2::new(-731.4, 1204.7);
        let slope = Vec2::new(0.9, -0.7);
        let mut loaded = rig.load(&Scene::new(&[upright_square()])).resources;
        for sloped in [false, true] {
            let mut cover = Cover::default();
            cover.follow(middle);
            while let Some(cell) = cover.next_cell() {
                let height = if sloped { slope.dot(cell.place() - middle) } else { random.between(-1.0, 4.0) };
                cover.tell(cell, (random.below(9) > 0 || sloped).then_some(height));
                let water = random.between(-1.0, 4.0);
                cover.tell_water(cell, (random.below(4) == 0 && !sloped).then_some(water));
            }
            let places: Vec<Vec4> = (0..PLACES)
                .map(|at| {
                    let far = if at % 2 == 0 { 40.0 } else { 160.0 };
                    let away = Vec2::new(random.between(-far, far), random.between(-far, far));
                    let place = middle + away;
                    match sloped {
                        true => Vec4::new(place.x, slope.dot(place - middle), place.y, slope.abs().element_sum()),
                        false => Vec4::new(place.x, random.between(-1.0, 4.0), place.y, 0.0),
                    }
                })
                .collect();
            let world = crate::RenderWorld3D {
                weather: Some(Weather3D { wetness: 1.0, cover: Some(Arc::new(cover.clone())), ..Default::default() }),
                ..Default::default()
            };
            let view = View3D::default();
            let uniform = GpuView { weather: crate::weather::table(&rig.gpu, &mut loaded, &world), ..uniform_of(&view) };
            let given = uniform_buffer(&rig.gpu, "view", size_of::<GpuView>() as u64);
            rig.gpu.queue.write_buffer(&given, 0, bytemuck::bytes_of(&uniform));
            let asked = storage_buffer(&rig.gpu, "places", (PLACES * 16) as u64);
            rig.gpu.queue.write_buffer(&asked, 0, bytemuck::cast_slice(&places));
            let map = loaded.cover.view().unwrap();
            let open = run_probe(
                &rig,
                &code,
                "cs_probe",
                &|pipeline, pass, out| {
                    let entries = [
                        (0, given.as_entire_binding()),
                        (1, horizon_gpu::BindingResource::TextureView(map)),
                        (2, asked.as_entire_binding()),
                        (7, out.as_entire_binding()),
                    ]
                    .map(|(binding, resource)| horizon_gpu::BindGroupEntry { binding, resource });
                    let layout = &pipeline.get_bind_group_layout(0);
                    let group = rig.gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor { label: None, layout, entries: &entries });
                    pass.set_bind_group(0, &group, &[]);
                },
                [PLACES as u32 / 64, 1],
                PLACES as u64 * 4,
            );
            if sloped {
                assert!(open.iter().all(|open| *open > 0.999), "{}: a slope is a roof for itself", rig.name);
                continue;
            }
            let off = places.iter().zip(&open).map(|(place, open)| (cover.open(place.truncate()) - open).abs()).fold(0.0, f32::max);
            let between = open.iter().filter(|open| (0.05..0.95).contains(*open)).count();
            println!("{}: off by {off} at most, {between} of {PLACES} are at an edge", rig.name);
            assert!(off < 2.0e-3 && between > PLACES / 10, "{}: {off}, {between}", rig.name);
        }
    });
}

#[test]
fn presets_are_found_by_name() {
    for preset in PrototypePreset::ALL {
        assert_eq!(PrototypePreset::from_name(preset.name()), Some(preset));
        let material = preset.material();
        assert_eq!((material.grid_major_m, material.grid_minor_m), (1.0, 0.25));
        assert!(material.grid_major >> 24 >= 40 * 255 / 100);
    }
    assert_eq!(PrototypePreset::from_name("mauve"), None);
    assert_eq!(PrototypePreset::Slate.material().grid_major, 0x8cff_ffff);
    assert_eq!(PrototypePreset::Glass.material().shader_class, CLASS_GLASS);
}

/// GPU times of classify, shade and motion in milliseconds: the lower quartile of `runs` frames, after half as
/// many that only raise the GPU's clock.
fn time(rig: &mut Rig, loaded: &mut Loaded, view: &View3D, runs: usize) -> [f64; 3] {
    let device = rig.gpu.device.clone();
    let queries = device.create_query_set(&horizon_gpu::QuerySetDescriptor { label: None, ty: horizon_gpu::QueryType::Timestamp, count: 4 });
    let usage = horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC;
    let answer = device.create_buffer(&horizon_gpu::BufferDescriptor { label: None, size: 32, usage, mapped_at_creation: false });
    // A compute pass with nothing in it writes the time at which the work before it is done.
    let mark = |encoder: &mut horizon_gpu::CommandEncoder, index| {
        encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
                query_set: &queries,
                beginning_of_pass_write_index: Some(index),
                end_of_pass_write_index: None,
            }),
        });
    };
    let mut times: [Vec<f64>; 3] = Default::default();
    for run in 0..runs + runs / 2 {
        let mut encoder = rig.with_frame(loaded, view, &uniform_of(view), HardwareRaster::MeshShaders, |rig, ctx| {
            rig.hardware.record(ctx, Occlusion::First);
            rig.hardware.record(ctx, Occlusion::Second);
            let material = rig.material.as_mut().unwrap();
            mark(&mut ctx.encoder, 0);
            material.classify(ctx);
            mark(&mut ctx.encoder, 1);
            material.shade(ctx);
            mark(&mut ctx.encoder, 2);
            material.motion(ctx);
            mark(&mut ctx.encoder, 3);
        });
        encoder.resolve_query_set(&queries, 0..4, &answer, 0);
        rig.device.submit(encoder);
        let bytes = pollster::block_on(rig.device.read_buffer(&answer, 0, 32)).unwrap();
        if run < runs / 2 {
            continue;
        }
        let ticks: Vec<_> = bytes.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
        crate::raster::hardware::rig::assert_measured(&ticks);
        for step in 0..3 {
            let took = ticks[step + 1].saturating_sub(ticks[step]) as f64;
            times[step].push(took * f64::from(rig.gpu.queue.get_timestamp_period()) / 1e6);
        }
    }
    times.map(|mut t| {
        t.sort_by(f64::total_cmp);
        t[runs / 4]
    })
}

/// At 2560 x 1440 with every pixel covered. It prints times and asserts none: slot 5C holds them to the
/// budget. Run it alone, with the GPU otherwise idle.
#[test]
#[ignore = "measures a GPU with mesh shaders"]
fn resolve_and_shade_times() {
    Rig::each(module_path!(), "resolve_and_shade_times", |mut rig| {
        let view = View3D { extent: [2560, 1440], ..Default::default() };
        let mut random = Random(13);
        let noise = |_: u32, x: u32, y: u32| ((x * 7919) ^ (y * 104_729)).to_le_bytes().map(|b| b | 0x40);
        let handles = [0, 1, 2, 3].map(|layer| [MapKind::Color, MapKind::Data, MapKind::Normal].map(|kind| map_handle(1024, kind, layer)));
        let texture = Arc::new(painted(1024, noise));
        let maps: Vec<_> = handles.iter().flatten().map(|handle| TexturePart::whole(*handle, texture.clone())).collect();
        let mut materials_of = [false, true].map(|sun| {
            let mut material = Material::with_sun(&rig.gpu, sun);
            assert_eq!(material.arrays.upload(&rig.gpu, &maps), []);
            Some(material)
        });
        let mapped = |i: usize, shader_class| GpuMaterial {
            base_color_map: handles[i % 2][0].into(),
            orm_map: handles[i % 2][1].into(),
            normal_map: handles[i % 2][2].into(),
            emissive: [0.1; 3],
            emissive_map: handles[2 + i % 2][0].into(),
            clearcoat: 0.5,
            shader_class,
            uv_scale: [4.0; 2],
            ..Default::default()
        };
        let plain = GpuMaterial::default();
        let grid = PrototypePreset::Slate.material();
        let scenes: [(&str, usize, Vec<GpuMaterial>); 5] = [
            ("prototype blocks, 200 clusters", 200, vec![grid]),
            ("plain colours, 60,000 clusters", 60_000, vec![plain]),
            ("four maps, 200 clusters", 200, (0..4).map(|i| mapped(i, 0)).collect()),
            ("four maps, 60,000 clusters", 60_000, (0..4).map(|i| mapped(i, 0)).collect()),
            ("all four classes, 60,000 clusters", 60_000, vec![mapped(0, 0), grid, mapped(1, 2), GpuMaterial { shader_class: 3, ..plain }]),
        ];
        for (label, count, materials) in scenes {
            let mut shape = Shape::sheet();
            shape.uvs = shape.vertices.iter().map(|v| Vec2::new(v.x, v.y) * 0.5).collect();
            let mut scene = Scene::new(&[shape, upright_square()]);
            scene.instance_materials = (0..materials.len() as u32).collect();
            scene.materials = materials;
            // A wall behind all, so that no pixel is sky.
            scene.add(BIN_OPAQUE, 1, Vec3::new(0.0, 0.0, -40.0), Quat::from_rotation_y(0.3), Vec3::splat(200.0));
            for i in 0..count {
                let distance = if count > 1_000 { random.between(5.0, 38.0) } else { random.between(4.0, 20.0) };
                let size = if count > 1_000 { distance * 0.012 } else { distance * 0.12 };
                let mut place = random.point(Vec3::new(1.244_8, 0.700_2, 0.0)) * distance;
                place.z = -distance;
                let turn = Quat::from_rotation_z(random.between(0.0, 6.0)) * Quat::from_rotation_y(random.between(-1.2, 1.2));
                let instance = scene.place(place, turn, Vec3::splat(size));
                scene.instances[instance as usize].material_base = i as u32 % scene.materials.len() as u32;
                scene.show(BIN_OPAQUE, instance, 0);
            }
            everything_first(&mut scene);
            let mut loaded = rig.load(&scene);
            let [[classify, shade, motion], [_, with_sun, _]] = materials_of.each_mut().map(|material| {
                std::mem::swap(&mut rig.material, material);
                let times = time(&mut rig, &mut loaded, &view, 80);
                std::mem::swap(&mut rig.material, material);
                times
            });
            println!(
                "{:6} {label:36} classify {classify:5.3}, G-buffer {shade:5.3} ({with_sun:5.3} with the fixed sun), motion {motion:5.3} ms",
                rig.name
            );
        }
    });
}
