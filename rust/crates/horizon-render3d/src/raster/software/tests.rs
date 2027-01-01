//! The compute rasteriser and the merge against the hardware raster, from lists that the CPU fills.

use glam::{Mat4, Quat, Vec3, Vec4};
use horizon_graphics::GraphicsDevice;
use horizon_nanite::NaniteMesh;
use horizon_nanite::gpu::*;

use super::*;
use crate::raster::hardware::rig::{Image, PATHS, Random, Rig, Scene, Shape, uniform_of};
use crate::raster::merge::Merge;
use crate::resources::{ViewResources, storage_buffer};
use crate::{Camera, Caps3D, HardwareRaster, Projection3D, RenderWorld3D, View3D};

mod splats;
mod shape_keys;
mod timing;

#[test]
fn occupied_brick_lists_are_plain_reads_even_when_packed() {
    for pass in &PASSES[..4] {
        let source = pass.source();
        assert!(source.contains("var<storage, read> raster_list: array<u32>"), "{}", pass.entry);
        assert!(!source.contains("atomicLoad(&raster_list"), "{}", pass.entry);
        assert!(!source.contains("atomicAdd(&dispatch"), "{}", pass.entry);
        assert_eq!(pass.groups[1][5], storage(5, C));
    }
    let prep = mask::PASS.source();
    assert!(prep.contains("atomicAdd(&dispatch"));
    assert!(!prep.contains("atomicLoad(&raster_list"));
    assert_eq!(mask::PASS.groups[1][5], storage_mut(5, C));
}

// Mirror the dispatch allocator at the row boundaries and verify that
// partial clusters keep their exact halves and original pixel addresses.
#[test]
fn occupied_brick_dispatch_keeps_partial_groups_and_halves() {
    for (row, largest) in [(128u32, 1), (2048, 16)] {
        for first in 0..=2 * row {
            for count in 1..=largest {
                let extra = u32::from((first + row - 1) / row < (first + count + row - 1) / row);
                assert_eq!(first.div_ceil(row) + extra, (first + count).div_ceil(row));
            }
        }
    }
    for visible in [0, 1, VISIBLE_CAP - 1] {
        for keep in [0u32, 1, 2, 3, 1 << 31, 0x9c30_0041, u32::MAX] {
            let live = (keep | (keep >> 1)) & 0x5555_5555;
            let mut seen = 0;
            let mut next = 0;
            for local in (0..32).step_by(2) {
                let bit = 1u32 << local;
                if live & bit == 0 { continue; }
                assert_eq!((live & (bit - 1)).count_ones(), next);
                next += 1;
                let code = (visible << 6) | (local << 1) | ((keep >> local) & 3);
                assert_eq!(code >> 6, visible);
                for lane in 0..8 {
                    if code & (1 << (lane >> 2)) != 0 {
                        let recovered = (((code >> 2) & 15) << 3) | lane;
                        assert_eq!(recovered, local * 4 + lane);
                        seen |= 1u32 << (recovered >> 2);
                    }
                }
            }
            assert_eq!(seen, keep);
        }
    }
}

// Check the bit reductions of hidden_cells against the actual occupied
// coordinates, including bricks with either half empty and boundary bits.
#[test]
fn occupied_brick_bounds_cover_both_words() {
    for first in 0..64 {
        for last in first..64 {
            let bits = (1u64 << first) | (1u64 << last);
            let (lower, upper) = (bits as u32, (bits >> 32) as u32);
            let both = lower | upper;
            let rows = (both | (both >> 16)) & 65535;
            let pairs = rows | (rows >> 8);
            let columns = (pairs | (pairs >> 4)) & 15;
            let top = |n: u32| 31 - n.leading_zeros();
            let low_z = if lower == 0 { 2 + (upper.trailing_zeros() >> 4) } else { lower.trailing_zeros() >> 4 };
            let high_z = if upper == 0 { top(lower) >> 4 } else { 2 + (top(upper) >> 4) };
            let low = [columns.trailing_zeros(), rows.trailing_zeros() >> 2, low_z];
            let high = [top(columns), top(rows) >> 2, high_z];
            let xyz = |n: u32| [n & 3, n >> 2 & 3, n >> 4];
            let (a, b) = (xyz(first), xyz(last));
            for i in 0..3 {
                assert_eq!((low[i], high[i]), (a[i].min(b[i]), a[i].max(b[i])));
            }
        }
    }
}

const TIERS: [SoftwareRaster; 3] = [SoftwareRaster::S64, SoftwareRaster::S64Texture, SoftwareRaster::S32];
const BOTH: [Occlusion; 2] = [Occlusion::First, Occlusion::Second];

const ALL: Card = Card {
    caps: Caps3D { mesh_shaders: true, int64_buffer: true, int64_texture: true, ..NO_CAPS },
    texture_atomics: true,
    vendor: NVIDIA,
    backend: horizon_gpu::Backend::Vulkan,
    most_pixels: 1 << 24,
    longest: 8_192,
};
const NO_CAPS: Caps3D = Caps3D {
    ray_queries: false,
    timestamps: false,
    mesh_shaders: false,
    int64_buffer: false,
    int64_texture: false,
    subgroups: false,
    bindless: false,
    two_colors: false,
    bc: false,
    astc: false,
    max_binding: 0,
};
const SIZE: [u32; 2] = [2560, 1440];

#[test]
fn each_card_gets_what_it_does_best() {
    use {HardwareRaster::*, SoftwareRaster::*};
    let choose = |card: &Card| {
        let Choice { hardware, software, sw_max_px } = card.choose(&Settings3D::default(), SIZE);
        (hardware, software, sw_max_px)
    };
    let no_buffer = Caps3D { int64_buffer: false, ..ALL.caps };
    let only_mesh = Caps3D { mesh_shaders: true, ..NO_CAPS };
    let only_int64 = Caps3D { mesh_shaders: false, ..ALL.caps };
    assert_eq!(choose(&ALL), (MeshShaders, S64, 24.0));
    assert_eq!(choose(&Card { caps: only_int64, ..ALL }), (VertexPulling, S64, 24.0));
    assert_eq!(choose(&Card { caps: no_buffer, ..ALL }), (MeshShaders, S64Texture, 24.0));
    assert_eq!(choose(&Card { caps: no_buffer, texture_atomics: false, ..ALL }), (VertexPulling, Off, 0.0));
    // Nothing takes the small clusters away, with which mesh shaders are slower on Vulkan and faster on DX12.
    assert_eq!(choose(&Card { caps: only_mesh, ..ALL }), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&Card { caps: only_mesh, backend: horizon_gpu::Backend::Dx12, ..ALL }), (MeshShaders, Off, 0.0));
    assert_eq!(choose(&Card { caps: NO_CAPS, ..ALL }), (VertexPulling, Off, 0.0));
    // A card nobody has measured.
    let amd = Card { vendor: 0x1002, ..ALL };
    assert_eq!(choose(&amd), (MeshShaders, S64, 16.0));
    assert_eq!(choose(&Card { caps: only_mesh, backend: horizon_gpu::Backend::Dx12, ..amd }), (VertexPulling, Off, 0.0));
}

#[test]
fn settings_are_followed_as_far_as_the_card_can() {
    use {HardwareRaster::*, SoftwareRaster::*};
    let choose = |card: &Card, hardware, software, sw_max_px, size| {
        let settings =
            Settings3D { hardware_raster: hardware, software_raster: software, sw_max_px, ..Default::default() };
        let Choice { hardware, software, sw_max_px } = card.choose(&settings, size);
        (hardware, software, sw_max_px)
    };
    let nothing = Card { caps: NO_CAPS, texture_atomics: false, ..ALL };
    assert_eq!(choose(&ALL, Some(VertexPulling), Some(Off), None, SIZE), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&ALL, Some(MeshShaders), Some(Off), None, SIZE), (MeshShaders, Off, 0.0));
    assert_eq!(choose(&ALL, None, Some(S64Texture), Some(40.0), SIZE), (MeshShaders, S64Texture, 40.0));
    assert_eq!(choose(&nothing, Some(MeshShaders), Some(S64), Some(40.0), SIZE), (VertexPulling, Off, 0.0));
    // S32 is for whoever asks for a split too.
    assert_eq!(choose(&nothing, None, Some(S32), None, SIZE), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&nothing, None, Some(S32), Some(16.0), SIZE), (VertexPulling, S32, 16.0));
    // No split leaves nothing to draw in software, and none may be larger than the shader's numbers allow.
    assert_eq!(choose(&ALL, None, None, Some(0.0), SIZE), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&ALL, None, None, Some(-1.0), SIZE), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&ALL, None, None, Some(f32::NAN), SIZE), (VertexPulling, Off, 0.0));
    assert_eq!(choose(&ALL, None, None, Some(1e9), SIZE), (MeshShaders, S64, MAX_CLUSTER_PX));
    // A view whose pixels don't fit a buffer, and one that doesn't fit a texture either.
    assert_eq!(choose(&ALL, None, None, None, [7680, 4320]), (MeshShaders, S64Texture, 24.0));
    assert_eq!(choose(&ALL, None, Some(S32), Some(9.0), [7680, 4320]), (MeshShaders, S64Texture, 9.0));
    assert_eq!(choose(&ALL, None, None, None, [16_384, 8_192]), (VertexPulling, Off, 0.0));
}

#[test]
fn cutout_slots_keep_the_alpha_test_at_full_precision() {
    let m = GpuMaterial {
        uv_scale: [1.25, 0.1739], base_color: [0.7, 0.4, 0.3, 0.501], alpha_cutoff: 0.5001,
        base_color_map: 0x8802, flags: MATERIAL_TWO_SIDED, shader_class: CLASS_FOLIAGE, ..Default::default()
    };
    let [x, y, alpha, cutoff, map, flags, class, _] = cutout_slot(&m);
    assert_eq!([x, y, alpha, cutoff].map(f32::from_bits), [1.25, 0.1739, 0.501, 0.5001]);
    assert_eq!([map, flags, class], [0x8802, MATERIAL_TWO_SIDED, CLASS_FOLIAGE]);
    assert_eq!(size_of::<[[u32; 8]; SLOTS]>(), 65536);
}

/// Fronts, backs and mirrored leaves in both occlusion passes. Check every
/// hole as well as the total leaf area, including a one-sided card, a map
/// still on the way, glass and a card below cutoff even at full texture alpha.
#[test]
#[ignore = "needs a GPU"]
fn cutout_leaves_keep_the_hardware_mask() {
    use crate::material::textures::{MapArrays, MapKind, map_handle};
    use crate::{CookedTexture, TextureFormat3D, TexturePart};

    Bench::each("cutout_leaves_keep_the_hardware_mask", |mut bench| {
        let handle = map_handle(512, MapKind::Color, 3);
        let mut maps = MapArrays::new(&bench.rig.gpu);
        let mips = (0..=9).map(|level| {
            let side = 512u32 >> level;
            let step = (side / 8).max(1);
            (0..side * side).flat_map(|i| {
                let solid = ((i % side) / step + (i / side) / step) % 2 == 0;
                [255, 255, 255, if solid { 255 } else { 0 }]
            }).collect()
        }).collect();
        let texture = CookedTexture { format: TextureFormat3D::Rgba8, size: 512, mips };
        assert!(maps.upload(&bench.rig.gpu, &[TexturePart::whole(handle, texture.into())]).is_empty());
        maps.ease(&bench.rig.gpu, &[]);
        let mut shape = Shape::square();
        shape.uvs = shape.vertices.iter().map(|v| v.truncate() * 0.5 + glam::Vec2::splat(0.5)).collect();
        let mut scene = Scene::new(&[shape]);
        let leaf = GpuMaterial {
            flags: MATERIAL_TWO_SIDED, base_color_map: handle.into(), alpha_cutoff: 0.5, ..Default::default()
        };
        scene.materials = vec![
            leaf, GpuMaterial { uv_scale: [0.5, 0.25], ..leaf }, GpuMaterial { flags: 0, ..leaf },
            GpuMaterial { base_color_map: (handle + 1).into(), ..leaf },
            GpuMaterial { shader_class: CLASS_GLASS, ..leaf }, GpuMaterial { base_color: [0.4; 4], ..leaf },
        ];
        scene.instance_materials = (0..6).collect();
        for i in 0..12 {
            let turn = if i < 6 { Quat::IDENTITY } else { Quat::from_rotation_y(std::f32::consts::PI) };
            let scale = if i % 2 == 0 { Vec3::ONE } else { Vec3::new(-1.0, 1.0, 1.0) };
            let place = Vec3::new(2.0 * (i % 6) as f32 - 5.0, 2.0 * (i / 6) as f32 - 1.0, -3.0);
            let id = scene.place(place, turn, scale);
            scene.instances[id as usize].material_base = i % 6;
            scene.instances[id as usize].flags |= INSTANCE_FORCE_MASKED | INSTANCE_LEAVES;
            scene.show(BIN_MASKED, id, 0);
        }
        scene.first[BIN_MASKED as usize] = 6;
        let camera = Camera { projection: Projection3D::Orthographic { height: 4.0 }, ..Default::default() };
        let view = View3D { camera, extent: [192, 64], ..Default::default() };
        let lists = Lists::hardware(scene);
        let mut reference = bench.load(&lists, HardwareRaster::VertexPulling);
        reference.resources.material_maps = maps.maps().clone();
        let expected = bench.draw(&mut reference, &view, SoftwareRaster::Off);
        // Five half-covered and two fully covered cards, each 32 by 32.
        assert_eq!(expected.covered(), 5 * 512 + 2 * 1024);
        let mut tested = bench.load(&lists.pick_from(BIN_MASKED, |_, _| true), HardwareRaster::VertexPulling);
        tested.resources.material_maps = maps.maps().clone();
        for tier in bench.tiers() {
            let drawn = bench.draw(&mut tested, &view, tier);
            assert_eq!(drawn.covered(), expected.covered(), "{tier:?}");
            for (at, (a, b)) in drawn.ids.iter().zip(&expected.ids).enumerate() {
                assert_eq!(a[0], b[0], "{tier:?} at {}, {}", at % 192, at / 192);
            }
        }
    });
}

/// Lists for all three bins.
struct Lists {
    scene: Scene,
    software: Vec<u32>,
    /// How many of `software` belong to the first pass.
    first: u32,
}

impl Lists {
    fn hardware(scene: Scene) -> Self {
        Self { scene, software: vec![], first: 0 }
    }

    /// Moves the clusters of the opaque bin that `wanted` picks into the software bin. They stay in their
    /// pass and in their order.
    fn pick(self, wanted: impl FnMut(&Scene, u32) -> bool) -> Self {
        self.pick_from(BIN_OPAQUE, wanted)
    }

    fn pick_from(mut self, bin: u32, mut wanted: impl FnMut(&Scene, u32) -> bool) -> Self {
        let list = std::mem::take(&mut self.scene.lists[bin as usize]);
        let first = std::mem::take(&mut self.scene.first[bin as usize]);
        for (at, visible) in (0u32..).zip(list) {
            let early = u32::from(at < first);
            if wanted(&self.scene, visible) {
                self.software.push(visible);
                self.first += early;
            } else {
                self.scene.lists[bin as usize].push(visible);
                self.scene.first[bin as usize] += early;
            }
        }
        self
    }

    /// As culling splits them: in front of the near plane, and at most `most` pixels wide and high.
    fn split(self, view: &View3D, most: f32) -> Self {
        let uniform = uniform_of(view);
        self.pick(|scene, visible| pixels(scene, visible, &uniform).is_some_and(|size| size <= most))
    }

    /// The same with the masked bin alone, for scenes whose materials are two-sided and have no holes.
    fn split_leaves(mut self, view: &View3D, most: f32) -> Self {
        for visible in &self.scene.lists[BIN_MASKED as usize] {
            let instance = self.scene.visible[*visible as usize].instance;
            self.scene.instances[instance as usize].flags |= INSTANCE_FORCE_MASKED | INSTANCE_NO_HOLES;
        }
        let uniform = uniform_of(view);
        self.pick_from(BIN_MASKED, |scene, visible| pixels(scene, visible, &uniform).is_some_and(|size| size <= most))
    }

    fn counters(&self) -> [u32; COUNTER_WORDS as usize] {
        let mut counters = self.scene.counters();
        counters[(C_RASTER + BIN_SOFTWARE) as usize] = self.software.len() as u32;
        counters[(C_RASTER_P1 + BIN_SOFTWARE) as usize] = self.first;
        counters
    }

    /// What `cs_make_args` writes into `GpuFrameArgs::software`, by pass.
    fn dispatches(&self) -> [[u32; 4]; 2] {
        [self.first, self.software.len() as u32 - self.first].map(|n| [n.min(128), n.div_ceil(128), 1, 0])
    }
}

/// The larger side of a cluster's rectangle on the screen. `None` if it touches the near plane.
fn pixels(scene: &Scene, visible: u32, view: &GpuView) -> Option<f32> {
    let item = scene.visible[visible as usize];
    let rows = scene.instances[item.instance as usize].world.map(Vec4::from);
    let view_proj = Mat4::from_cols_array_2d(&view.view_proj);
    let cluster = scene.cluster(item.cluster);
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    let ortho = view.flags & VIEW_ORTHO != 0;
    for vertex in 0..scene.headers[item.cluster as usize].counts[0] {
        let local = Vec3::from(cluster.position(vertex.into())).extend(1.0);
        let world = Vec3::from(rows.map(|row| row.dot(local))) - Vec3::from(view.camera_pos);
        let clip = view_proj * world.extend(1.0);
        if if ortho { clip.z > 1.0 } else { clip.w <= view.near * 1.001 } {
            return None;
        }
        let at = Vec3::new(clip.x / clip.w * 0.5 * view.viewport[0], clip.y / clip.w * 0.5 * view.viewport[1], 0.0);
        (lo, hi) = (lo.min(at), hi.max(at));
    }
    Some((hi - lo).max_element())
}

/// The hardware raster, the compute rasteriser and the merge, in the order of the frame.
struct Bench {
    rig: Rig,
    software: Software,
    merge: Merge,
    targets: Vec<ViewResources>,
    generations: u64,
    /// The moment of the wind that the ground sways in.
    wind: Option<f64>,
    compact: Option<crate::cull::Cull>,
}

/// Lists in GPU memory.
struct Loaded {
    materials: Vec<GpuMaterial>,
    instance_materials: Vec<u32>,
    resources: crate::resources::SceneResources,
    /// The software dispatch of each pass, which `cs_make_args` would put into the arguments before it.
    dispatches: horizon_gpu::Buffer,
}

/// What S64T needs of a device. `Caps3D` leaves out the last of the three.
const TEXTURE_ATOMICS: horizon_gpu::Features = horizon_gpu::Features::SHADER_INT64
    .union(horizon_gpu::Features::TEXTURE_INT64_ATOMIC)
    .union(horizon_gpu::Features::TEXTURE_ATOMIC);

impl Bench {
    /// Runs a test on both backends. Where the renderer's device can't do S64T and the adapter can, it runs
    /// again on a device that can, which then has no mesh shaders and no S64.
    fn each(test: &str, mut run: impl FnMut(Self)) {
        Rig::each(module_path!(), test, |rig| {
            let whole = rig.gpu.device.features().contains(TEXTURE_ATOMICS);
            let textures = (!whole).then(|| Self::with_texture_atomics(&rig)).flatten();
            run(Self::new(rig));
            textures.into_iter().for_each(run);
        });
    }

    fn with_texture_atomics(rig: &Rig) -> Option<Self> {
        let old = &rig.device;
        if !old.adapter.features().contains(TEXTURE_ATOMICS) {
            println!("{} has no 64-bit atomics on textures", rig.name);
            return None;
        }
        let instance = if rig.name == "DX12" { GraphicsDevice::instance_3d() } else {
            GraphicsDevice::instance_3d_on(if rig.name == "Metal" { horizon_gpu::Backends::METAL } else { horizon_gpu::Backends::VULKAN })
        };
        let mut device = pollster::block_on(GraphicsDevice::request(&instance, None)).unwrap();
        let limits = horizon_gpu::Limits {
            max_storage_buffer_binding_size: old.device.limits().max_storage_buffer_binding_size,
            max_buffer_size: old.device.limits().max_buffer_size,
            ..device.device.limits()
        };
        let timestamps = old.device.features() & horizon_gpu::Features::TIMESTAMP_QUERY;
        (device.device, device.queue) = pollster::block_on(device.adapter.request_device(&horizon_gpu::DeviceDescriptor {
            required_features: TEXTURE_ATOMICS | timestamps,
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap();
        let caps = Caps3D { mesh_shaders: false, int64_buffer: false, ..rig.gpu.caps };
        Some(Self::new(Rig::on(rig.name, device, caps)))
    }

    /// The ways the hardware can draw here.
    fn paths(&self) -> &'static [HardwareRaster] {
        if self.rig.gpu.caps.mesh_shaders { &PATHS } else { &PATHS[..1] }
    }

    fn new(rig: Rig) -> Self {
        let (software, merge) = (Software::new(&rig.gpu), Merge::new(&rig.gpu));
        Self { rig, software, merge, targets: vec![], generations: 0, wind: None, compact: None }
    }

    fn tiers(&self) -> Vec<SoftwareRaster> {
        let caps = &self.rig.gpu.caps;
        let has = |tier: &SoftwareRaster| match tier {
            SoftwareRaster::S64 => caps.int64_buffer,
            SoftwareRaster::S64Texture => self.rig.gpu.device.features().contains(TEXTURE_ATOMICS),
            _ => true,
        };
        TIERS.into_iter().filter(has).collect()
    }

    fn load(&mut self, lists: &Lists, hardware: HardwareRaster) -> Loaded {
        let mut resources = self.rig.load(&lists.scene).resources;
        let gpu = &self.rig.gpu;
        let write = |buffer: &horizon_gpu::Buffer, at: u64, bytes: &[u8]| gpu.queue.write_buffer(buffer, at, bytes);
        if self.compact.is_some() {
            let words = BRICK_RECORDS + 17 * VISIBLE_CAP + 4;
            resources.raster_list = storage_buffer(gpu, "compact test list", u64::from(words) * 4);
            resources.changed();
        }
        let place = u64::from(BIN_SOFTWARE * VISIBLE_CAP) * 4;
        write(&resources.raster_list, place, bytemuck::cast_slice(&lists.software));
        write(&resources.counters, 0, bytemuck::cast_slice(&lists.counters()));
        write(&resources.frame_args, 0, bytemuck::bytes_of(&lists.scene.frame_args(hardware)));
        let dispatches = storage_buffer(gpu, "software dispatches", 32);
        write(&dispatches, 0, bytemuck::cast_slice(&lists.dispatches()));
        Loaded {
            resources, dispatches,
            materials: lists.scene.materials.clone(),
            instance_materials: lists.scene.instance_materials.clone(),
        }
    }

    /// Records views, one after the other as a frame does. `around` is called before the first and after
    /// each step of both passes.
    fn record(
        &mut self,
        loaded: &mut Loaded,
        views: &[View3D],
        hardware: HardwareRaster,
        software: SoftwareRaster,
        mut around: impl FnMut(&mut horizon_gpu::CommandEncoder),
    ) -> horizon_gpu::CommandEncoder {
        for (index, view) in views.iter().enumerate() {
            if self.targets.get(index).is_none_or(|t| t.size != view.extent) {
                self.generations += 1 << 32;
                let made = ViewResources::new(&self.rig.gpu, view.extent, self.generations);
                self.targets.truncate(index);
                self.targets.push(made);
            }
        }
        let world = RenderWorld3D {
            views: views.to_vec(),
            materials: loaded.materials.clone(),
            instance_materials: loaded.instance_materials.clone(),
            ..Default::default()
        };
        let mut encoder = self.rig.device.encoder("software raster test");
        for (view_index, view) in views.iter().enumerate() {
            let targets = &mut self.targets[view_index];
            let mut uniform = uniform_of(view);
            if self.compact.is_some() {
                uniform.flags |= VIEW_BRICK_PACK | VIEW_BRICK_RETRY;
            }
            // As in a view that has a compute rasteriser.
            uniform.detail[1] = 1.0 + crate::trial::FADE.get();
            if let Some(time) = self.wind {
                crate::wind::tests::blow(&mut uniform, time);
            }
            self.rig.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&uniform));
            around(&mut encoder);
            for pass in BOTH {
                let to = offset_of!(GpuFrameArgs, software) as u64;
                encoder.copy_buffer_to_buffer(&loaded.dispatches, pass as u64 * 16, &loaded.resources.frame_args, to, 16);
                let mut ctx = FrameContext {
                    gpu: &self.rig.gpu,
                    encoder: crate::frame::Commands::new(&self.rig.gpu, &mut encoder),
                    scene: &mut loaded.resources,
                    targets,
                    world: &world,
                    view,
                    view_index,
                    frame: 1,
                    bvh_levels: 0,
                    hardware,
                    software,
                };
                self.rig.hardware.record(&mut ctx, pass);
                around(&mut ctx.encoder);
                self.software.record(&mut ctx, pass);
                around(&mut ctx.encoder);
                self.merge.record(&mut ctx, pass, &self.software);
                if pass == Occlusion::First && let Some(cull) = &mut self.compact {
                    cull.hzb(&mut ctx, pass);
                }
                around(&mut ctx.encoder);
            }
        }
        encoder
    }

    fn image(&self, view: usize) -> Image {
        let targets = &self.targets[view];
        Image {
            size: targets.size,
            ids: self.rig.gpu.read_texture(&targets.visibility.texture, 0),
            depth: self.rig.gpu.read_texture(&targets.depth.texture, 0),
        }
    }

    fn draw(&mut self, loaded: &mut Loaded, view: &View3D, software: SoftwareRaster) -> Image {
        self.draw_with(loaded, view, HardwareRaster::VertexPulling, software)
    }

    fn draw_with(&mut self, loaded: &mut Loaded, view: &View3D, hardware: HardwareRaster, software: SoftwareRaster) -> Image {
        let encoder = self.record(loaded, std::slice::from_ref(view), hardware, software, |_| ());
        self.rig.device.submit(encoder);
        self.image(0)
    }
}

/// Clusters all round the camera, `size` radians wide, before and behind each other. Some are mirrored, some
/// stretched, every fourth is in the masked bin, and a few are so near that the near plane cuts them.
fn swarm(count: usize, size: std::ops::Range<f32>, random: &mut Random) -> Scene {
    let mut scene = Scene::new(&Shape::all());
    for i in 0..count {
        let near = i % 600 == 0;
        let away = if near { 0.3 } else { random.between(2.0, 30.0) };
        let place = random.rotation() * Vec3::X * away;
        let scale = [(); 3].map(|_| {
            let half = random.between(size.start, size.end) * if near { 0.2 } else { away * 0.5 };
            if random.unit() < 0.3 { -half } else { half }
        });
        let bin = if i % 4 == 0 { BIN_MASKED } else { BIN_OPAQUE };
        scene.add(bin, 1 + i as u32 % 4, place, random.rotation(), Vec3::from(scale));
    }
    scene
}

fn views() -> Vec<View3D> {
    let turned = Camera { rotation: Quat::from_rotation_y(2.0) * Quat::from_rotation_x(-0.5), ..Default::default() };
    let flat = Camera { projection: Projection3D::Orthographic { height: 14.0 }, ..turned };
    vec![
        View3D { extent: [1280, 720], ..Default::default() },
        View3D { extent: [2560, 1440], camera: turned, ..Default::default() },
        View3D { extent: [641, 359], camera: flat, ..Default::default() },
    ]
}

/// The same scenes with every cluster that may go to the software bin in it, and with none, once as opaque clusters
/// and once as leaves without holes. What is
/// left of a difference is at the edges of triangles, where the two put a corner one step apart, and where
/// two surfaces cross. Where both show the same triangle they agree on its depth.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn software_equals_hardware_except_at_edges() {
    Bench::each("software_equals_hardware_except_at_edges", |mut bench| {
        for (number, view) in views().iter().enumerate() {
            let sizes = [("large", 10_000, 0.03..0.09), ("small", 100_000, 0.004..0.03)];
            for ((label, count, size), leaves) in sizes.into_iter().flat_map(|s| [(s.clone(), false), (s, true)]) {
                let scene = |random: &mut Random| {
                    let mut scene = swarm(count, size.clone(), random);
                    if leaves {
                        scene.gather(BIN_MASKED);
                    }
                    scene.split(0.4, random);
                    Lists::hardware(scene)
                };
                let whole = scene(&mut Random(41));
                let mut loaded = bench.load(&whole, HardwareRaster::VertexPulling);
                let expected = bench.draw(&mut loaded, view, SoftwareRaster::Off);
                let lists = scene(&mut Random(41));
                let lists =
                    if leaves { lists.split_leaves(view, MAX_CLUSTER_PX) } else { lists.split(view, MAX_CLUSTER_PX) };
                let label = format!("{label}{}", if leaves { ", both sides" } else { "" });
                assert!(lists.software.len() > count / 40, "{}", lists.software.len());
                let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
                for tier in bench.tiers() {
                    let image = bench.draw(&mut loaded, view, tier);
                    let mut by_software = vec![false; lists.scene.visible.len() + 1];
                    lists.software.iter().for_each(|v| by_software[*v as usize + 1] = true);
                    let shown = image.ids.iter().filter(|id| by_software[id[0] as usize]).count();
                    let differ = image.ids.iter().zip(&expected.ids).filter(|(a, b)| a != b).count();
                    let holes = image.ids.iter().zip(&expected.ids).filter(|(a, b)| (a[0] == 0) != (b[0] == 0)).count();
                    // Two ways to interpolate, both within a few steps of a corner's own depth.
                    let same = (0..image.ids.len()).filter(|i| image.ids[*i] == expected.ids[*i]);
                    let off = same.map(|i| (image.depth[i] - expected.depth[i]).abs() / expected.depth[i].max(1e-6));
                    let off = off.fold(0.0, f32::max);
                    println!(
                        "{} {tier:?} {label}, view {number}: {} clusters, {shown} px of {} covered; {differ} px ({:.4}%) \
                         show another triangle, {holes} differ in being covered; depth off by {off:e}",
                        bench.rig.name,
                        lists.software.len(),
                        expected.covered(),
                        differ as f64 * 100.0 / image.ids.len() as f64,
                    );
                    assert!(shown * 5 > expected.covered(), "the compute rasteriser draws something");
                    // Leaves show the edges of their backs too, and here every cluster of the scene is one.
                    let share = if leaves { 500 } else { 1_000 };
                    assert!(differ * share < image.ids.len(), "{differ} px");
                    assert!(off < 1e-3, "depth off by {off:e}");
                }
            }
        }
    });
}

/// A ball of loose leaves whose far levels are bricks.
pub fn bush() -> NaniteMesh {
    bush_as(None)
}
fn bush_as(plant: Option<horizon_nanite::PlantSway>) -> NaniteMesh {
    use horizon_nanite::mesh3d::{MaterialSlot, RasterClass, TriMesh};
    let mut random = Random(12);
    let slots = vec![MaterialSlot { name: "Leaves".into(), raster: RasterClass::Masked }];
    let mut mesh = TriMesh { slots, ..TriMesh::default() };
    for _ in 0..20_000 {
        let turn = random.rotation();
        let middle = random.rotation() * Vec3::X * random.between(0.5, 1.0);
        let first = mesh.positions.len() as u32;
        for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            mesh.positions.push(middle + turn * Vec3::new(u * 0.03, v * 0.02, 0.0));
            mesh.normals.push(turn * Vec3::Z);
            mesh.uvs.push(glam::Vec2::new(u, v) * 0.5 + 0.5);
        }
        mesh.indices.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
        mesh.triangle_slots.extend([0, 0]);
    }
    let options = horizon_nanite::CookOptions { plant, ..Default::default() };
    let cooked = horizon_nanite::cook(&mesh, &options, &horizon_nanite::SerialJobs).unwrap();
    let covers = std::sync::Arc::new(|_, _| true);
    horizon_nanite::brick::far(&mesh.into(), cooked, covers, &options, &horizon_nanite::SerialJobs).unwrap()
}

/// A tree of bricks in a storm. Its top moves as far as that of a tree of triangles, its foot stays where it is, no holes open
/// between bricks that go different ways, and without wind it stands to the bit as a tree that can't sway.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_top_of_a_tree_of_bricks_moves_in_the_wind() {
    use horizon_nanite::payload::{ClusterReader, SwayWord, read_sway_word, sway_word};
    let cooked = bush_as(horizon_nanite::PlantSway::new(horizon_nanite::PlantKind::Tree, 4.0));
    let cell = cooked.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0).map(|c| c.self_error).fold(f32::MAX, f32::min);
    let bricks: Vec<u32> = (0u32..).zip(&cooked.clusters).filter(|(_, c)| c.self_error == cell).map(|(i, _)| i).collect();
    let (low, high) = (cooked.header.bounds_min[1], cooked.header.bounds_max[1]);
    // What the highest leaf has of the stem. Its own swaying and that of its branch go to and fro and are nothing on average.
    let leaves = (0u32..).zip(&cooked.clusters).filter(|(_, c)| c.self_error <= 0.0);
    let clusters = leaves.map(|(i, c)| ClusterReader::new(cooked.cluster_words(i), c).unwrap());
    let stems = clusters.flat_map(|c| (0..c.vertex_count()).map(|v| read_sway_word(c.sway(v).unwrap()).stem).collect::<Vec<_>>());
    let word = sway_word(SwayWord { stem: stems.max().unwrap(), ..SwayWord::default() });
    crate::trial::FADE.set(0.0);
    Bench::each("the_top_of_a_tree_of_bricks_moves_in_the_wind", |mut bench| {
        let view = View3D { extent: [640, 360], ..Default::default() };
        // A cell is as large as a pixel.
        let away = cell * uniform_of(&view).view_proj[1][1] * 180.0;
        let name = bench.rig.name;
        for tier in bench.tiers() {
            let mut draw = |flags: u32, wind: Option<f64>| {
                let mut scene = Scene::of(&cooked);
                let tree = scene.place(Vec3::NEG_Z * away, Quat::IDENTITY, Vec3::ONE);
                scene.instances[tree as usize].flags |= flags;
                bricks.iter().for_each(|cluster| _ = scene.show(BIN_OPAQUE, tree, *cluster));
                let instance = scene.instances[tree as usize];
                let mut loaded = bench.load(&Lists::hardware(scene).pick(|_, _| true), HardwareRaster::VertexPulling);
                bench.wind = wind;
                (bench.draw(&mut loaded, &view, tier), instance)
            };
            // The mean column of the pixels between two heights, 0 for the foot and 1 for the top, and their mean weight.
            let column = |image: &Image, from: f32, to: f32| {
                let row = |up: f32| (180.0 - (low + (high - low) * up) / cell) as usize;
                let (mut count, mut sum, mut weight) = (0.0f32, 0.0f32, 0.0f32);
                for at in row(to) * 640..row(from) * 640 {
                    if image.ids[at][0] != 0 {
                        let up = ((180.0 - (at / 640) as f32 - 0.5) * cell - low) / (high - low);
                        (count, sum, weight) = (count + 1.0, sum + (at % 640) as f32, weight + up * up);
                    }
                }
                [sum / count, weight / count]
            };
            let sways = crate::wind::tests::swaying(7, 0) | INSTANCE_SLOW;
            let (rest, _) = draw(0, None);
            assert_eq!(draw(sways, None).0.difference(&rest), 0, "no wind moves nothing");
            let mut most = 0.0f32;
            for time in (0..6).map(|i| 3.0 + f64::from(i) * 1.7) {
                let (storm, instance) = draw(sways, Some(time));
                let mut uniform = uniform_of(&view);
                crate::wind::tests::blow(&mut uniform, time);
                let steps = crate::wind::tests::steps(word, &instance, cooked.header.flags >> SWAY_SHIFT & 31, &uniform.wind);
                let whole = steps[0] as f32 * cooked.header.grid_step / cell;
                let moved = |from, to| column(&storm, from, to)[0] - column(&rest, from, to)[0];
                let (top, foot, expected) = (moved(0.8, 0.95), moved(0.05, 0.2), whole * column(&rest, 0.8, 0.95)[1]);
                let share = storm.covered() as f32 / rest.covered() as f32;
                println!(
                    "{name} {tier:?} at {time:.1} s: the top is {top:.1} px aside, {expected:.1} by its weight, the foot {foot:.1}, {share:.2} of the pixels"
                );
                assert!((top - expected).abs() < 1.5 + expected.abs() * 0.2, "{top} px for {expected}");
                assert!(foot.abs() < 1.0 + expected.abs() * 0.1, "the foot moved {foot} px");
                assert!((0.93..1.07).contains(&share), "{share} of the pixels");
                most = most.max(top.abs());
            }
            assert!(most > 4.0, "the top moves clearly, {most} px");
        }
    });
    crate::trial::FADE.set(crate::trial::FADE.usual);
}

/// The bush from the distance where a cell is as large as a pixel. It has to cover about as much as its leaves do, whatever
/// way it is turned, and stretched or mirrored too.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn bricks_cover_what_the_leaves_cover() {
    let cooked = bush();
    let leaves: Vec<u32> = (0u32..).zip(&cooked.clusters).filter(|(_, c)| c.self_error <= 0.0).map(|(i, _)| i).collect();
    let mut cells: Vec<f32> = (cooked.clusters.iter())
        .filter(|c| c.layout_bits & CLUSTER_BRICKS != 0 && c.self_error < 0.1)
        .map(|c| c.self_error)
        .collect();
    cells.dedup();
    assert!(!cells.is_empty(), "the bush has bricks");
    // The clusters shown here are those of one level, also where a frame would mix two.
    crate::trial::FADE.set(0.0);
    Bench::each("bricks_cover_what_the_leaves_cover", |mut bench| {
        let turned = |x, y| Quat::from_rotation_y(x) * Quat::from_rotation_x(y);
        let places = [
            (Quat::IDENTITY, Vec3::ONE),
            (turned(0.8, 0.6), Vec3::ONE),
            (turned(2.0, -0.4), Vec3::new(-1.0, 1.0, 1.0)),
            (turned(0.3, 1.2), Vec3::new(1.0, 1.4, 0.8)),
        ];
        for (cell, (rotation, scale)) in cells.iter().flat_map(|cell| places.map(|place| (*cell, place))) {
            let view = View3D { extent: [640, 360], ..Default::default() };
            let away = cell * uniform_of(&view).view_proj[1][1] * 180.0;
            let mut scene = Scene::of(&cooked);
            let bush = scene.place(Vec3::NEG_Z * away, rotation, scale);
            let mut whole = Scene::of(&cooked);
            whole.instances.clone_from(&scene.instances);
            leaves.iter().for_each(|cluster| _ = whole.show(BIN_MASKED, bush, *cluster));
            whole.first[BIN_MASKED as usize] = leaves.len() as u32;
            let mut loaded = bench.load(&Lists::hardware(whole), HardwareRaster::VertexPulling);
            let expected = bench.draw(&mut loaded, &view, SoftwareRaster::Off);
            let bricks = (0u32..).zip(&cooked.clusters).filter(|(_, c)| c.self_error == cell);
            bricks.for_each(|(cluster, _)| _ = scene.show(BIN_OPAQUE, bush, cluster));
            let lists = Lists::hardware(scene).pick(|_, _| true);
            let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
            for tier in bench.tiers() {
                let image = bench.draw(&mut loaded, &view, tier);
                let share = image.covered() as f32 / expected.covered() as f32;
                println!(
                    "{} {tier:?}, cells of {cell} m at {away:.0} m: {} clusters for {}, {} px for {}, {share:.2}",
                    bench.rig.name,
                    lists.software.len(),
                    leaves.len(),
                    image.covered(),
                    expected.covered(),
                );
                assert!((0.85..1.15).contains(&share), "{share}");
            }
        }
    });
}

/// When a lattice axis points towards the camera, its columns line up
/// throughout the bush. At the sides of a wide view the projected step
/// exceeds the width of a front-facing square. No column through the
/// centre of a dense bush should be nearly empty.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn crown_bricks_keep_their_columns_at_the_edges_of_a_wide_view() {
    let cooked = bush();
    let cell = cooked.clusters.iter()
        .filter(|c| c.layout_bits & CLUSTER_BRICKS != 0)
        .map(|c| c.self_error)
        .min_by(|a, b| (a - 0.075).abs().total_cmp(&(b - 0.075).abs()))
        .unwrap();
    let bricks: Vec<_> = (0u32..).zip(&cooked.clusters).filter(|(_, c)| c.self_error == cell).map(|(i, _)| i).collect();
    let camera = Camera { projection: Projection3D::Perspective { fov: 70.0 }, ..Default::default() };
    let view = View3D { extent: [1280, 720], camera, ..Default::default() };
    let focal = uniform_of(&view).view_proj[1][1].abs() * 360.0;
    let away = cell * focal / 2.0;
    let half = (0.42 * focal / away) as usize;
    assert!(half >= 4);
    crate::trial::FADE.set(0.0);
    Bench::each("crown_bricks_keep_their_columns_at_the_edges_of_a_wide_view", |mut bench| {
        for side in [-1.0f32, 1.0] {
            let mut scene = Scene::of(&cooked);
            let position = Vec3::new(side * away, 0.0, -away);
            let id = scene.place(position, Quat::from_rotation_y(-side.atan()), Vec3::ONE);
            scene.instances[id as usize].user = 1 << 12;
            bricks.iter().for_each(|cluster| _ = scene.show(BIN_OPAQUE, id, *cluster));
            let mut loaded = bench.load(&Lists::hardware(scene).pick(|_, _| true), HardwareRaster::VertexPulling);
            let centre = (640.0 + side * focal).round() as usize;
            for tier in bench.tiers() {
                let image = bench.draw(&mut loaded, &view, tier);
                for x in centre - half..centre + half {
                    let occupied = (360 - half..360 + half).filter(|&y| image.ids[y * 1280 + x][0] != 0).count();
                    assert!(occupied >= half, "column {x} has just {occupied} pixels out of {}", 2 * half);
                }
            }
        }
    });
    crate::trial::FADE.set(crate::trial::FADE.usual);
}

/// Two levels of bricks that share the pixels between them leave no more holes than one of them alone, and near the ends
/// of the change nearly all pixels are of the level that goes on alone.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn two_levels_of_bricks_share_the_pixels() {
    let cooked = bush();
    let bricks = |cell: f32| (0u32..).zip(&cooked.clusters).filter(move |(_, c)| c.layout_bits & CLUSTER_BRICKS != 0 && c.self_error == cell);
    let coarse = cooked.clusters.iter().filter(|c| c.layout_bits & CLUSTER_FADES != 0).map(|c| c.self_error).fold(f32::MAX, f32::min);
    let fine = cooked.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0).map(|c| c.self_error).fold(f32::MAX, f32::min);
    assert!(fine < coarse && coarse < f32::MAX, "the bush has two levels of bricks");
    let sphere = bricks(coarse).next().unwrap().1.lod_sphere;
    let fade = crate::trial::FADE.usual;
    Bench::each("two_levels_of_bricks_share_the_pixels", |mut bench| {
        let view = View3D { extent: [640, 360], ..Default::default() };
        // How far through the change it is, from the coarser level to the finer one.
        for through in [0.0, 0.1, 0.5, 0.9, 1.0] {
            let away = coarse * uniform_of(&view).lod_scale / (1.0 + fade * through) + sphere[3];
            let place = Vec3::NEG_Z * away - Vec3::new(sphere[0], sphere[1], sphere[2]);
            let mut draw = |(cells, fade): (&[f32], f32)| {
                crate::trial::FADE.set(fade);
                let mut scene = Scene::of(&cooked);
                let bush = scene.place(place, Quat::IDENTITY, Vec3::ONE);
                cells.iter().flat_map(|cell| bricks(*cell)).for_each(|(cluster, _)| _ = scene.show(BIN_OPAQUE, bush, cluster));
                let lists = Lists::hardware(scene).pick(|_, _| true);
                let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
                bench.tiers().into_iter().map(|tier| bench.draw(&mut loaded, &view, tier).covered() as f32).collect::<Vec<_>>()
            };
            let [both, other, coarser, finer] =
                [(&[coarse, fine][..], fade), (&[fine], fade), (&[coarse], 0.0), (&[fine], 0.0)].map(&mut draw);
            for tier in 0..both.len() {
                let [both, other, coarser, finer] = [&both, &other, &coarser, &finer].map(|of| of[tier]);
                println!("{through}: {both} px, {other} of the finer level, alone they have {coarser} and {finer}");
                let whole = coarser + (finer - coarser) * through;
                assert!((0.95..1.05).contains(&(both / whole)), "{both} of {whole}");
                assert!((other / finer - through).abs() < 0.05, "{other} of {finer} at {through}");
            }
        }
    });
    crate::trial::FADE.set(fade);
}

/// The same where the finest bricks give way to triangles, drawn by the hardware and by the compute raster.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn bricks_and_triangles_share_the_pixels() {
    let cooked = bush();
    let of = |bricks: u32| {
        let wanted = move |bits: u32| bits & (CLUSTER_NEAR_FADES | CLUSTER_BRICKS) == CLUSTER_NEAR_FADES | bricks;
        let found = (0u32..).zip(&cooked.clusters).filter(move |(_, c)| wanted(c.layout_bits));
        found.map(|(cluster, _)| cluster).collect::<Vec<_>>()
    };
    let (bricks, triangles) = (of(CLUSTER_BRICKS), of(0));
    assert!(!bricks.is_empty() && !triangles.is_empty(), "the bush has both");
    let finest = &cooked.clusters[bricks[0] as usize];
    let sphere = finest.lod_sphere;
    for cluster in &triangles {
        let cluster = &cooked.clusters[*cluster as usize];
        assert_eq!((cluster.parent_error, cluster.parent_sphere), (finest.self_error, sphere), "both know the same change");
    }
    let fade = crate::trial::FADE.usual;
    crate::trial::FADE_NEAR.set(1.0);
    Bench::each("bricks_and_triangles_share_the_pixels", |mut bench| {
        let view = View3D { extent: [640, 360], ..Default::default() };
        for (through, compute) in [0.0, 0.1, 0.5, 0.9, 1.0].into_iter().flat_map(|through| [(through, false), (through, true)]) {
            let away = finest.self_error * uniform_of(&view).lod_scale / (1.0 + fade * through) + sphere[3];
            let place = Vec3::NEG_Z * away - Vec3::new(sphere[0], sphere[1], sphere[2]);
            let mut draw = |(with_bricks, with_triangles, fade): (bool, bool, f32)| {
                crate::trial::FADE.set(fade);
                let mut scene = Scene::of(&cooked);
                let bush = scene.place(place, Quat::IDENTITY, Vec3::ONE);
                bricks.iter().filter(|_| with_bricks).for_each(|cluster| _ = scene.show(BIN_OPAQUE, bush, *cluster));
                triangles.iter().filter(|_| with_triangles).for_each(|cluster| _ = scene.show(BIN_MASKED, bush, *cluster));
                let lists = Lists::hardware(scene).pick(|_, _| true);
                let lists = if compute { lists.split_leaves(&view, f32::MAX) } else { lists };
                let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
                bench.tiers().into_iter().map(|tier| bench.draw(&mut loaded, &view, tier).covered() as f32).collect::<Vec<_>>()
            };
            let [both, near, far, finer] =
                [(true, true, fade), (false, true, fade), (true, false, 0.0), (false, true, 0.0)].map(&mut draw);
            for tier in 0..both.len() {
                let [both, near, far, finer] = [&both, &near, &far, &finer].map(|of| of[tier]);
                println!("{through}, compute {compute}: {both} px, {near} of triangles, alone they have {far} and {finer}");
                let whole = far + (finer - far) * through;
                assert!((0.93..1.07).contains(&(both / whole)), "{both} of {whole}");
                assert!((near / finer - through).abs() < 0.05, "{near} of {finer} at {through}");
            }
        }
    });
    crate::trial::FADE.set(fade);
    crate::trial::FADE_NEAR.set(crate::trial::FADE_NEAR.usual);
}

/// A wavy ground in clusters that share their borders. Every pixel sees it, and neighbours are in different
/// bins.
fn ground(random: &mut Random, across: usize, tilt: f32) -> Scene {
    const CELLS: usize = 7;
    let side = across * CELLS + 1;
    let step = 3.0 / (side - 1) as f32;
    let points: Vec<Vec3> = (0..side * side)
        .map(|i| {
            let (x, y) = ((i % side) as f32, (i / side) as f32);
            // Not so far that a triangle turns its back.
            let [dx, dy, dz] = [(); 3].map(|_| random.between(-0.3, 0.3) * step);
            Vec3::new(x * step - 1.5 + dx, y * step - 1.5 + dy, dz * tilt)
        })
        .collect();
    let shapes: Vec<_> = (0..across * across)
        .map(|c| {
            let corner = c / across * CELLS * side + c % across * CELLS;
            let vertices = (0..64).map(|i| points[corner + i / 8 * side + i % 8]).collect();
            let squares = (0..49u8).map(|i| i / 7 * 8 + i % 7);
            // Split along either diagonal.
            let triangles = squares.flat_map(|i| match random.below(2) {
                0 => [[i, i + 1, i + 9], [i, i + 9, i + 8]],
                _ => [[i, i + 1, i + 8], [i + 1, i + 9, i + 8]],
            });
            Shape { vertices, triangles: triangles.collect(), ..Default::default() }
        })
        .collect();
    Scene::new(&shapes)
}

/// Clusters of the ground by the colours of a chessboard, the white ones in the software bin where they may go
/// there. With all of them in the hardware's bin the sky doesn't show.
fn chessboards(bench: &mut Bench, seed: u64, sizes: &[[u32; 2]], mut check: impl FnMut(&mut Bench, usize, &View3D, &Lists)) {
    let mut random = Random(seed);
    for (round, extent) in sizes.iter().enumerate() {
        // Small enough for the software bin.
        let across = if extent[1] > 1_200 { 90 } else { [48, 64, 90][round % 3] };
        let mut scene = ground(&mut random, across, (round / 2 % 2) as f32);
        let turn = Quat::from_rotation_z(random.between(0.0, 6.0)) * Quat::from_rotation_x(random.between(-0.3, 0.3));
        let mirror = if round % 4 < 2 { 1.0 } else { -1.0 };
        let instance = scene.place(Vec3::new(0.0, 0.0, -0.6), turn, Vec3::new(mirror, 1.0, 1.0));
        if bench.wind.is_some() {
            // By a third of a square at most.
            scene.sway(4);
        }
        for cluster in 0..(across * across) as u32 {
            scene.show(BIN_OPAQUE, instance, cluster);
        }
        scene.first[0] = (across * across / 3) as u32;
        let view = View3D { extent: *extent, ..Default::default() };
        let lists = Lists::hardware(scene);
        let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
        let whole = bench.draw(&mut loaded, &view, SoftwareRaster::Off);
        assert_eq!(whole.covered(), whole.ids.len(), "round {round}: the ground fills the view");
        let uniform = uniform_of(&view);
        let lists = lists.pick(|scene, visible| {
            let cluster = visible as usize;
            (cluster / across + cluster % across) % 2 == 0
                && pixels(scene, visible, &uniform).is_some_and(|size| size <= MAX_CLUSTER_PX)
        });
        assert!(lists.software.len() > 300, "{}", lists.software.len());
        check(bench, round, &view, &lists);
    }
}

/// How many pixels each bin shows, and how many show the sky.
fn seams(image: &Image, lists: &Lists) -> ([usize; 2], usize) {
    let mut small = vec![0; lists.scene.visible.len()];
    lists.software.iter().for_each(|v| small[*v as usize] = 1);
    let mut both = [0; 2];
    image.ids.iter().filter(|id| id[0] != 0).for_each(|id| both[small[id[0] as usize - 1]] += 1);
    (both, image.ids.len() - image.covered())
}

/// Pixels that show the sky through a seam between a cluster of one bin and one of the other.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_holes_between_bins() {
    Bench::each("no_holes_between_bins", no_holes);
}

/// The same while the wind moves every vertex.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_holes_between_bins_in_the_wind() {
    Bench::each("no_holes_between_bins_in_the_wind", |mut bench| {
        bench.wind = Some(12.3);
        no_holes(bench);
    });
}

fn no_holes(mut bench: Bench) {
    let sizes = [[1280, 720], [1279, 717], [2560, 1440], [1921, 1081], [1280, 720], [3840, 2160]];
    chessboards(&mut bench, 43, &sizes, |bench, round, view, lists| {
        for hardware in bench.paths().iter().copied() {
            let mut loaded = bench.load(lists, hardware);
            for tier in bench.tiers() {
                let image = bench.draw_with(&mut loaded, view, hardware, tier);
                let (both, holes) = seams(&image, lists);
                println!("{} {hardware:?} {tier:?}, round {round}: {both:?} px of each bin, {holes} holes", bench.rig.name);
                assert!(both.iter().all(|n| n * 4 > image.ids.len()), "{both:?}");
                assert_eq!(holes, 0);
            }
        }
    });
}

/// On the cards at hand the compute rasteriser puts every corner where the hardware does. A card or a driver may
/// round in another way, and here a transform with its steps in another order stands for one. The seams have to hold.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_holes_where_the_hardware_rounds_otherwise() {
    Bench::each("no_holes_where_the_hardware_rounds_otherwise", |mut bench| {
        let tier = bench.tiers()[0];
        let number = number(tier).unwrap();
        let right = PASSES[number].source();
        let wrong = right.replace("if FUSED_WORLD", "if !FUSED_WORLD").replace(
            "exact(scaled * exact(vec4<f32>(1.0 / clip.w)))",
            "exact(exact(clip / clip.w) * vec4<f32>(half.x, -half.y, 0.0, 0.0))",
        );
        let line = wrong.lines().find(|line| line.starts_with("const SNAP_DOUBT")).unwrap();
        let trusting = wrong.replace(line, "const SNAP_DOUBT: f32 = 0.0;");
        assert!(wrong != right && trusting != wrong);
        let mut without = 0;
        let sizes = [[3840, 2160], [2560, 1440], [3840, 2160], [2560, 1440], [3840, 2160], [3840, 2160]];
        chessboards(&mut bench, 44, &sizes, |bench, round, view, lists| {
            let mut loaded = bench.load(lists, HardwareRaster::VertexPulling);
            for (source, margin) in [(&trusting, false), (&wrong, true)] {
                bench.software.variants[number] = Some(Variant::with(&bench.rig.gpu, &PASSES[number], source.clone()));
                let image = bench.draw(&mut loaded, view, tier);
                let (_, holes) = seams(&image, lists);
                println!("{} {tier:?}, round {round}, margin {margin}: {holes} holes", bench.rig.name);
                if margin {
                    assert_eq!(holes, 0);
                } else {
                    without += holes;
                }
            }
        });
        assert!(without > 0, "the scenes have seams to open");
    });
}

/// A triangle of the first pass has the largest number there is, and in the second a nearer one with the
/// smallest comes before it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn s32_forgets_pass_1() {
    Bench::each("s32_forgets_pass_1", |mut bench| {
        let mut scene = Scene::new(&Shape::all());
        let place = |z: f32| (Vec3::new(0.0, 0.0, z), Quat::IDENTITY, Vec3::splat(0.4));
        let (near, far) = (place(-6.0), place(-9.0));
        assert_eq!(scene.add(BIN_OPAQUE, 0, near.0, near.1, near.2), 1);
        assert_eq!(scene.add(BIN_OPAQUE, 1, far.0, far.1, far.2 * 2.0), 2);
        scene.lists[0].reverse();
        scene.first[0] = 1;
        let view = View3D { extent: [640, 360], ..Default::default() };
        let lists = Lists::hardware(scene).split(&view, MAX_CLUSTER_PX);
        assert_eq!((&lists.software[..], lists.first), (&[1, 0][..], 1));
        let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
        for tier in bench.tiers() {
            // Through the start of new epochs too.
            for frame in 0..8 {
                let image = bench.draw(&mut loaded, &view, tier);
                let middle = image.ids[180 * 640 + 320];
                assert_eq!(middle[0], 1, "{} {tier:?}, frame {frame}", bench.rig.name);
                let both = [1, 2].map(|id| image.ids.iter().filter(|seen| seen[0] == id).count());
                assert!(both.iter().all(|n| *n > 500), "{} {tier:?}, frame {frame}: {both:?}", bench.rig.name);
            }
        }
    });
}

/// 50 runs of every tier: the invocations race in another order each time, and equally near surfaces are
/// everywhere.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn two_runs_give_one_image() {
    Bench::each("two_runs_give_one_image", |mut bench| {
        let mut random = Random(47);
        let mut scene = swarm(100_000, 0.01..0.05, &mut random);
        for i in 0..20_000u32 {
            // The same cluster in the same place again.
            let item = scene.visible[1 + i as usize * 4];
            scene.show(BIN_OPAQUE, item.instance, item.cluster);
        }
        scene.split(0.5, &mut random);
        let view = View3D { extent: [1280, 720], ..Default::default() };
        let lists = Lists::hardware(scene).split(&view, 48.0);
        assert!(lists.software.len() > 5_000, "{}", lists.software.len());
        let hardware = *bench.paths().last().unwrap();
        let mut loaded = bench.load(&lists, hardware);
        let mut small = vec![false; lists.scene.visible.len()];
        lists.software.iter().for_each(|v| small[*v as usize] = true);
        let mut images = vec![];
        for tier in bench.tiers() {
            let once = bench.draw_with(&mut loaded, &view, hardware, tier);
            for run in 1..50 {
                let again = bench.draw_with(&mut loaded, &view, hardware, tier);
                assert_eq!(once.difference(&again), 0, "{} {tier:?}, run {run}", bench.rig.name);
            }
            println!("{} {tier:?}: 50 equal images of {} px", bench.rig.name, once.covered());
            let by_software = once.ids.iter().filter(|id| id[0] != 0 && small[id[0] as usize - 1]).count();
            assert!(by_software * 3 > once.covered(), "{by_software}");
            images.push(once);
        }
        // The tiers differ in how they keep a pixel, and not in what they keep.
        for other in &images[1..] {
            assert_eq!(images[0].difference(other), 0, "{}", bench.rig.name);
        }
    });
}

/// 300 frames of two views that share the pixels, each with another part of the scene. An image that shows
/// anything of an earlier frame, or of the other view, differs from the first one of its kind.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn old_epochs_are_never_seen() {
    Bench::each("old_epochs_are_never_seen", |mut bench| {
        let extents = [[160, 90], [90, 160], [128, 128]];
        let views = extents.map(|extent| View3D { extent, ..Default::default() });
        let mut loaded = vec![];
        for part in 0..5u64 {
            let mut random = Random(part);
            // The last one draws nothing at all, and the one before it only in the second pass.
            let mut scene = Scene::crowd([400, 30, 5, 60, 0][part as usize], 0.05..0.2, &mut random);
            scene.lists[0].remove(0);
            scene.split([0.5, 0.2, 1.0, 0.0, 0.0][part as usize], &mut random);
            let lists = Lists::hardware(scene).split(&views[0], 60.0);
            loaded.push(bench.load(&lists, HardwareRaster::VertexPulling));
        }
        for tier in bench.tiers() {
            let mut known: Vec<Option<Image>> = (0..loaded.len() * views.len()).map(|_| None).collect();
            for frame in 0..300 {
                let part = frame * 7 % 5;
                let pair = [views[frame % 3].clone(), views[(frame + 1) % 3].clone()];
                let encoder = bench.record(&mut loaded[part], &pair, HardwareRaster::VertexPulling, tier, |_| ());
                bench.rig.device.submit(encoder);
                if frame < 30 || frame > 120 && frame < 135 || frame % 23 == 0 || frame > 250 && frame < 260 {
                    for at in 0..2 {
                        let image = bench.image(at);
                        assert_eq!(image.covered() == 0, part == 4, "part {part}, {} px", image.covered());
                        let seen = &mut known[part * 3 + (frame + at) % 3];
                        match seen {
                            Some(first) => {
                                assert_eq!(first.difference(&image), 0, "{} {tier:?}, frame {frame}", bench.rig.name)
                            }
                            None => *seen = Some(image),
                        }
                    }
                }
            }
            // And the first ones are right: a bench that has drawn nothing before makes the same.
            bench.software = Software::new(&bench.rig.gpu);
            bench.merge = Merge::new(&bench.rig.gpu);
            for (at, first) in known.iter().enumerate() {
                let image = bench.draw(&mut loaded[at / 3], &views[at % 3], tier);
                assert_eq!(first.as_ref().unwrap().difference(&image), 0, "{} {tier:?}, {at}", bench.rig.name);
            }
        }
    });
}

/// The software bin is dispatched in rows of 128 groups. Each cluster has a pixel of its own, so none can go
/// missing unseen, and none can be drawn by the wrong pass.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn rows_of_128_groups_draw_every_cluster() {
    Bench::each("rows_of_128_groups_draw_every_cluster", |mut bench| {
        const SIZE: [u32; 2] = [1024, 512];
        assert_eq!(SIZE[0] * SIZE[1], VISIBLE_CAP);
        let camera = Camera { projection: Projection3D::Orthographic { height: SIZE[1] as f32 }, ..Default::default() };
        let view = View3D { extent: SIZE, camera, ..Default::default() };
        let mut all = Scene::new(&[Shape::square()]);
        for i in 0..VISIBLE_CAP {
            let x = (i % SIZE[0]) as f32 + 0.5 - SIZE[0] as f32 * 0.5;
            let y = SIZE[1] as f32 * 0.5 - (i / SIZE[0]) as f32 - 0.5;
            all.add(BIN_OPAQUE, 0, Vec3::new(x, y, -2.0), Quat::IDENTITY, Vec3::splat(0.5));
        }
        let mut lists = Lists::hardware(all).pick(|_, _| true);
        // Backwards, so that a place in the list and a cluster's number are different things.
        lists.software.reverse();
        let entries = lists.software.clone();
        let limit = bench.rig.gpu.device.limits().max_compute_workgroups_per_dimension;
        for (count, first) in [
            (VISIBLE_CAP, VISIBLE_CAP),
            (VISIBLE_CAP, 300_001),
            (70_000, 65_536),
            (257, 129),
            (256, 128),
            (129, 128),
            (128, 127),
            (127, 0),
            (1, 1),
            (1, 0),
        ] {
            lists.software = entries[..count as usize].to_vec();
            lists.first = first;
            assert!(lists.dispatches().iter().flatten().all(|n| *n <= limit));
            let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
            for tier in bench.tiers() {
                let image = bench.draw(&mut loaded, &view, tier);
                let shown = |i: usize| if i as u32 >= VISIBLE_CAP - count { i as u32 + 1 } else { 0 };
                let wrong = image.ids.iter().enumerate().filter(|(pixel, id)| id[0] != shown(*pixel)).count();
                assert_eq!(wrong, 0, "{} {tier:?}, {count} clusters, {first} in the first pass", bench.rig.name);
            }
        }
    });
}

/// S32 is for devices with core WebGPU and nothing else, on DX12 compiled by FXC, and draws the same there.
#[test]
#[ignore = "needs a GPU"]
fn s32_needs_no_optional_feature() {
    Bench::each("s32_needs_no_optional_feature", |mut bench| {
        if !["DX12", "Metal"].contains(&bench.rig.name) {
            return;
        }
        let device = pollster::block_on(GraphicsDevice::headless()).unwrap();
        let plain_name = if bench.rig.name == "Metal" { "Metal, core WebGPU" } else { "DX12 with FXC" };
        let mut plain = Bench::new(Rig::on(plain_name, device, Caps3D::default()));
        assert_eq!(plain.tiers(), [SoftwareRaster::S32]);
        let mut random = Random(53);
        let mut scene = swarm(60_000, 0.01..0.06, &mut random);
        scene.split(0.5, &mut random);
        let view = View3D { extent: [1280, 720], ..Default::default() };
        let lists = Lists::hardware(scene).split(&view, 64.0);
        assert!(lists.software.len() > 1_000, "{}", lists.software.len());
        let images = [&mut bench, &mut plain].map(|bench| {
            let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
            bench.draw(&mut loaded, &view, SoftwareRaster::S32)
        });
        // Two compilers may round a corner differently.
        let differ = images[0].ids.iter().zip(&images[1].ids).filter(|(a, b)| a != b).count();
        println!("{differ} px of {} differ between DXC and FXC", images[0].covered());
        assert!(differ * 1_000 < images[0].ids.len());
    });
}
