//! The contracts between the slots: layouts shared with the shaders, the limits of core WebGPU, and the
//! web build. They hold for every pass, those of today and those that later slots add.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashMap;
use std::mem::offset_of;

use horizon_render3d::frame::pass_table;
use horizon_render3d::nanite::gpu::{self, *};
use horizon_render3d::pass::PassDesc;
use horizon_render3d::shaders;
use horizon_gpu::naga::{self, AddressSpace, ShaderStage, TypeInner};
use horizon_gpu::{BindingType, BufferBindingType, ShaderStages};

fn parse(name: &str, source: &str) -> naga::Module {
    naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)))
}

fn validate(name: &str, source: &str) -> (naga::Module, naga::valid::ModuleInfo) {
    let module = parse(name, source);
    let mut validator =
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    let info = validator.validate(&module).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
    (module, info)
}

/// A field's name, offset and size.
type Field = (&'static str, u32, u32);

fn compare(module: &naga::Module, name: &str, size: usize, fields: &[Field]) {
    let (_, ty) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no {name}"));
    let TypeInner::Struct { members, span } = &ty.inner else { panic!("{name} is no struct") };
    let found: Vec<_> = members
        .iter()
        .map(|m| (m.name.as_deref().unwrap(), m.offset, module.types[m.ty].inner.size(module.to_ctx())))
        .collect();
    assert_eq!(found, fields, "{name}: WGSL is on the left, Rust on the right");
    assert_eq!(*span as usize, size, "{name}");
}

/// Compares a Rust struct with a WGSL one. The pattern has no `..`, so a forgotten field doesn't compile.
macro_rules! same_layout {
    ($module:expr, $rust:ident { $($field:ident),* $(,)? }) => {
        same_layout!($module, $rust as (stringify!($rust)) { $($field),* })
    };
    ($module:expr, $rust:ident as ($wgsl:expr) { $($field:ident),* $(,)? }) => {{
        fn size_of_field<T, F>(_: fn(&T) -> &F) -> u32 { size_of::<F>() as u32 }
        #[allow(dead_code)]
        fn every_field($rust { $($field: _),* }: $rust) {}
        let fields = [$((stringify!($field), offset_of!($rust, $field) as u32, size_of_field(|t: &$rust| &t.$field))),*];
        compare($module, $wgsl, size_of::<$rust>(), &fields);
    }};
}

#[test]
fn gpu_layouts_match_wgsl() {
    let (common, _) = validate("common.wgsl", shaders::COMMON);
    let m = &common;
    same_layout!(m, GpuView {
        view_proj, inv_view_proj, prev_view_proj, camera_pos, near, prev_camera_pos, lod_scale, planes, viewport,
        jitter, hzb_size, hzb_mips, flags, frame, instance_count, page_capacity, sw_max_px,
        detail, wind, wind_before, glow, weather, clouds,
    });
    same_layout!(m, GpuClouds { gone, cover, heavy, gain, thin, height, per_metre, from_wind, strands, pad });
    same_layout!(m, GpuWind { about, phases, gusts });
    same_layout!(m, GpuWeather {
        rain, snow, wetness, puddles, snow_depth, seconds, leaf_error, page_stamp, cover_at, cover_scale, cover_reach, reserved,
    });
    same_layout!(m, GpuInstance {
        world, prev_world, mesh, material_base, flags, entity, max_scale, pose, tint, user,
    });
    same_layout!(m, GpuMesh {
        bounds_center, bounds_radius, half_extent, grid_step, grid_origin, bvh_base, cluster_base, cluster_count,
        material_slots, flags,
    });
    same_layout!(m, GpuClusterHeader {
        lod_sphere, parent_sphere, cull_center, self_error, half_extent, parent_error, cull_radius, cone, page,
        child_page, data_offset, counts, group, layout_bits,
    });
    same_layout!(m, GpuBvhChild { center, max_parent_error, half_extent, child, lod_sphere });
    same_layout!(m, GpuBvhNode { children });
    same_layout!(m, GpuWorkItem { instance, index });
    same_layout!(m, GpuVisibleCluster { instance, cluster });

    let (types, _) = validate("types.wgsl", &shaders::compose(&[shaders::COMMON, shaders::TYPES]));
    let m = &types;
    same_layout!(m, GpuMaterial {
        base_color, emissive, alpha_cutoff, metallic, roughness, normal_scale, occlusion, clearcoat,
        clearcoat_roughness, uv_scale, base_color_map, normal_map, orm_map, emissive_map, shader_class, flags,
        opacity, ior, grid_major, grid_minor, grid_major_m, grid_minor_m, reserved,
    });
    same_layout!(m, GpuLight {
        position, range, color, kind, direction, cos_outer, cos_inner, source_radius, shadow, flags,
    });
    same_layout!(m, GpuFroxelView { view, tan_half, z_near, z_far, dims, light_count });
    same_layout!(m, GpuShadowView { view_proj, origin, texel_m, page_table_base, pages_x, kind, light });
    same_layout!(m, GpuEnvironment {
        sun_direction, sun_cos_radius, sun_color, sky_intensity, ambient, gi_intensity, fog_color, fog_density,
        fog_height, fog_falloff, fog_anisotropy, exposure_bias, gi_mode, tone_map, flags, probe_count,
        stars,
    });

    // These live in the modules of slots 1D, 1E and 2G. This is how the plan prints them.
    let printed = "
        struct CullParams { pass_index: u32, src_region: u32, src_count: u32, dst_count: u32, }
        struct RasterParams { bin: u32, second_pass: u32, phase: u32, pad: u32 }
        struct DispatchArgs { x: u32, y: u32, z: u32, pad: u32 }
        struct DrawArgs { vertex_count: u32, instance_count: u32, first_vertex: u32, first_instance: u32 }
        struct FrameArgs {
            clusters: array<DispatchArgs, 2>, occluded_instances: DispatchArgs, software: DispatchArgs,
            draws: array<DrawArgs, 4>,
        }";
    let (module, _) = validate("printed structs", printed);
    let m = &module;
    same_layout!(m, GpuCullParams as ("CullParams") { pass_index, src_region, src_count, dst_count });
    same_layout!(m, GpuRasterParams as ("RasterParams") { bin, second_pass, phase, pad });
    same_layout!(m, GpuFrameArgs as ("FrameArgs") { clusters, occluded_instances, software, draws });
}

#[test]
fn gpu_constants_match_wgsl() {
    let module = parse("common.wgsl", shaders::COMMON);
    let mut wgsl: HashMap<&str, u32> = HashMap::new();
    for (_, constant) in module.constants.iter() {
        let naga::Expression::Literal(naga::Literal::U32(value)) = module.global_expressions[constant.init] else {
            continue;
        };
        wgsl.insert(constant.name.as_deref().unwrap(), value);
    }
    macro_rules! constants { ($($name:ident),* $(,)?) => { [$((stringify!($name), gpu::$name)),*] } }
    let rust = constants![
        NONE, VIEW_ORTHO, VIEW_HZB_VALID, VIEW_NO_OCCLUSION, VIEW_COARSER_LEAVES, VIEW_OF_PROBE, VIEW_CANOPY_LIGHT, VIEW_STREAMED_AIR, VIEW_FINE_AIR, VIEW_LANDSCAPE_SKY, VIEW_PLANT_HISTORY, VIEW_BRICK_DEPTH, VIEW_BRICK_RETRY, VIEW_FOREST_SHIFT, VIEW_TIGHT_SWAY, VIEW_PARENT_SWAY, VIEW_GROVE_FIRST, VIEW_BRICK_EARLY, VIEW_BRICK_PACK, VIEW_GROVE_TWO, VIEW_GROVE_FOUR, VIEW_GROVE_CHECK, VIEW_TRAVEL_SHIFT,
        INSTANCE_VISIBLE, INSTANCE_MIRRORED, INSTANCE_NO_CONE,
        INSTANCE_FORCE_MASKED, INSTANCE_NO_SHADOW, INSTANCE_SHADOW_ONLY, INSTANCE_NO_HOLES, INSTANCE_GLASS, INSTANCE_LEAVES, INSTANCE_SWAYS, INSTANCE_SLOW, INSTANCE_PHASE_SHIFT, INSTANCE_TURN_SHIFT, INSTANCE_STRANDS_SHIFT, CLASS_HAIR, CLASS_FABRIC, CLASS_SKIN, CLASS_BRUSHED, CLUSTER_SWAYS, CLUSTER_BONES, CLUSTER_ROOMS, SWAY_SHIFT, ROOM_SHIFT, INSTANCE_COARSER_SHIFT, INSTANCE_PART,
        INSTANCE_WHOLE, CLUSTER_MASKED, CLUSTER_BRICKS, CLUSTER_FADES, CLUSTER_NEAR_FADES, CLUSTER_ONE_SLOT, PLACE_SHIFT, MESH_COMING_SHIFT, PAGE_WORDS, MAX_TRIANGLES, QUEUE_CAP, CLUSTER_CAP, VISIBLE_CAP, BRICK_MASKS, BRICK_RECORDS, REQUEST_CAP, REQUEST_AHEAD,
        C_NODES_P1, C_NODES_P2, C_OCCLUDED_INSTANCES, C_CLUSTERS, C_VISIBLE, C_RASTER, C_RASTER_P1, C_OVERFLOW,
        C_REQUESTS, C_TRIANGLES, C_CUBES, C_GROVE_SKIPPED, C_GROVE_PRIOR, C_CAMERA_REQUESTS, C_VEGETATION, BIN_OPAQUE, BIN_MASKED, BIN_SOFTWARE,
    ];
    let mut rust = HashMap::from(rust);
    rust.insert("CLUSTER_SHAPES", horizon_render3d::nanite::payload::SHAPES_BIT);
    // The records of the shape weights are written where the scene is extracted, and a test there compares these.
    for name in ["SHAPES_NOW", "SHAPES_BEFORE", "SHAPES_AT_REST"] {
        assert!(wgsl.remove(name).is_some(), "{name}");
    }
    assert_eq!(wgsl, rust);
}

/// The cook leaves as many cells empty as makes up for the size the shader draws the full ones in.
#[test]
fn cells_of_bricks_are_drawn_as_large_as_the_cook_expects() {
    let growth = format!("const CELL_GROWTH = {};", horizon_render3d::nanite::gpu::CELL_GROWTH);
    assert!(include_str!("../src/wgsl/brick_shape.wgsl").contains(&growth), "brick_shape.wgsl has no `{growth}`");
}

const STAGES: [ShaderStages; 5] =
    [ShaderStages::VERTEX, ShaderStages::FRAGMENT, ShaderStages::COMPUTE, ShaderStages::TASK, ShaderStages::MESH];

#[test]
fn every_pass_fits_baseline_limits() {
    let limits = horizon_gpu::Limits::default();
    assert_eq!((limits.max_storage_buffers_per_shader_stage, limits.max_bind_groups), (8, 4));
    let passes = pass_table();
    for pass in &passes {
        let name = pass.entry;
        assert!(pass.max_storage <= 8, "{name}");
        assert!(pass.groups.len() <= 4, "{name} has {} bind groups", pass.groups.len());
        let dynamic = pass.groups.iter().flat_map(|g| g.iter());
        let dynamic = dynamic.filter(|e| matches!(e.ty, BindingType::Buffer { has_dynamic_offset: true, .. })).count();
        assert!(dynamic as u32 <= limits.max_dynamic_uniform_buffers_per_pipeline_layout, "{name}");
        for (index, group) in pass.groups.iter().enumerate() {
            let mut numbers: Vec<_> = group.iter().map(|e| e.binding).collect();
            numbers.sort_unstable();
            numbers.dedup();
            assert_eq!(numbers.len(), group.len(), "{name}: group {index} uses a number twice");
        }
        for stage in STAGES {
            let storage = pass.storage_buffers(stage);
            assert!(storage <= pass.max_storage, "{name}: {storage} storage buffers, the plan allows {}", pass.max_storage);
            let count = |kind: fn(&BindingType) -> bool| pass.count(stage, kind);
            let uniform = count(|t| matches!(t, BindingType::Buffer { ty: BufferBindingType::Uniform, .. }));
            assert!(uniform <= limits.max_uniform_buffers_per_shader_stage, "{name}");
            let written = count(|t| matches!(t, BindingType::StorageTexture { .. }));
            assert!(written <= limits.max_storage_textures_per_shader_stage, "{name}: {written} storage textures");
            let sampled = count(|t| matches!(t, BindingType::Texture { .. }));
            assert!(sampled <= limits.max_sampled_textures_per_shader_stage, "{name}: {sampled} textures");
            let samplers = count(|t| matches!(t, BindingType::Sampler(_)));
            assert!(samplers <= limits.max_samplers_per_shader_stage, "{name}: {samplers} samplers");
        }
    }

    // What the plan's pass table says about the passes whose shaders it prints.
    for (entry, expected) in [
        ("cs_instance_cull", 6),
        ("cs_node_cull", 7),
        ("cs_cluster_cull", 8),
        ("cs_make_args", 3),
        ("vs_visibility", 7),
        ("cs_hzb_first", 0),
        ("cs_hzb_next", 0),
        ("cs_software", 8),
        ("cs_light_masks", 2),
        ("cs_classify", 8),
    ] {
        let pass = passes.iter().find(|p| p.entry == entry).unwrap_or_else(|| panic!("no {entry}"));
        let most = STAGES.iter().map(|s| pass.storage_buffers(*s)).max().unwrap();
        assert_eq!((most, pass.max_storage), (expected, expected), "{entry}");
    }
    let mesh = passes.iter().find(|p| p.entry == "ts_visibility").unwrap();
    assert_eq!((mesh.storage_buffers(ShaderStages::TASK), mesh.storage_buffers(ShaderStages::MESH)), (2, 5));
}

/// Checks each pass against its shader, as far as it is written: the module validates, and the layouts
/// hold every binding an entry point uses.
#[test]
fn every_written_shader_fits_its_layouts() {
    let mut written = 0;
    for pass in pass_table() {
        let (module, info) = validate(pass.entry, &pass.source());
        for entry in std::iter::once(&pass.entry).chain(pass.also) {
            let Some(index) = module.entry_points.iter().position(|e| e.name == **entry) else { continue };
            check_bindings(pass, &module, info.get_entry_point(index), index);
            written += 1;
        }
    }
    println!("{written} entry points are written");
}

fn check_bindings(pass: &PassDesc, module: &naga::Module, info: &naga::valid::FunctionInfo, index: usize) {
    let entry = &module.entry_points[index];
    let stage = match entry.stage {
        ShaderStage::Vertex => ShaderStages::VERTEX,
        ShaderStage::Fragment => ShaderStages::FRAGMENT,
        ShaderStage::Compute => ShaderStages::COMPUTE,
        ShaderStage::Task => ShaderStages::TASK,
        ShaderStage::Mesh => ShaderStages::MESH,
        other => panic!("{}: no layout for {other:?}", entry.name),
    };
    for (_, global) in module.global_variables.iter().filter(|(h, _)| !info[*h].is_empty()) {
        let Some(at) = &global.binding else { continue };
        let place = format!("{} uses {:?} at group {} binding {}", entry.name, global.name, at.group, at.binding);
        let group = pass.groups.get(at.group as usize).copied().unwrap_or_default();
        let slot = group.iter().find(|e| e.binding == at.binding && e.visibility.contains(stage));
        let slot = slot.unwrap_or_else(|| panic!("{place}, which its layout lacks"));
        let fits = match (&global.space, &module.types[global.ty].inner, &slot.ty) {
            // Two passes may share the shader and each have a layout of its own, and wgpu refuses one that is too short.
            (AddressSpace::Uniform, inner, BindingType::Buffer { ty: BufferBindingType::Uniform, min_binding_size, .. }) => {
                min_binding_size.is_none_or(|least| least.get() >= u64::from(inner.size(module.to_ctx())))
            }
            (AddressSpace::Storage { access }, _, BindingType::Buffer { ty: BufferBindingType::Storage { read_only }, .. }) => {
                *read_only != access.contains(naga::StorageAccess::STORE)
            }
            (AddressSpace::Handle, TypeInner::Sampler { .. }, BindingType::Sampler(_)) => true,
            (AddressSpace::Handle, TypeInner::Image { class, .. }, ty) => matches!(
                (class, ty),
                (naga::ImageClass::Storage { .. }, BindingType::StorageTexture { .. })
                    | (naga::ImageClass::Sampled { .. } | naga::ImageClass::Depth { .. }, BindingType::Texture { .. })
            ),
            _ => false,
        };
        assert!(fits, "{place}, and the layout has {:?} there", slot.ty);
    }
}

/// The shaders that go through `own_shader` have no counter in their loops, so each loop has to end by itself. Whoever
/// adds one here, or a file that calls `own_shader`, has looked for what ends it whatever is in the buffers. Section 5.6
/// of the plan has the reasons.
#[test]
fn every_loop_of_our_own_shaders_is_known_to_end() {
    const MAKERS: [&str; 19] = [
        "cull/mod.rs",
        // A test that only compiles all shaders. None of them runs there.
        "every_shader.rs",
        "gi/mod.rs",
        "glass/mod.rs",
        "light/mod.rs",
        "light/ray_lamps.rs",
        "material/fragment.rs",
        "material/mod.rs",
        "particles/mod.rs",
        "post/mod.rs",
        "probe/mod.rs",
        "raster/hardware.rs",
        "raster/merge.rs",
        "raster/software.rs",
        "raster/software/mask.rs",
        "shadow/passes.rs",
        "tracks/mod.rs",
        "trial.rs",
        "water/mod.rs",
    ];
    const LOOPS: &[&str] = &[
        // At most sixteen BVH levels and one entry per physical shadow slot.
        "for (var level = 0u; level < 16u; level++) {",
        "for (var i = 0u; i < batch; i++) {",
        // Both ends are cut to the view.
        "for (var y = lo.y; y <= hi.y; y++) {",
        "for (var x = lo.x; x <= hi.x; x++) {",
        // From where an edge crosses the row to where the next one does, neither further out than the row.
        "for (var x = lo.x + skipped; x <= lo.x + last; x++) {",
        // A fixed number of planes, corners, lists and bins, and the bits of a byte.
        "for (var i = 0u; i < 5u; i++) {",
        "for (var i = 0u; i < 8u; i++) {",
        "for (var i = 1u; i < 8u; i++) {",
        // Bend samples 48 middle depths, four at a time.
        "for (var i = 5u; i <= 49u; i += 4u) {",
        "for (var i = 1u; i < 10u; i++) {",
        "for (var side = 0u; side < 2u; side++) {",
        "for (var i = 0u; i < 12u; i++) {",
        "for (var kind = 0u; kind < 4u; kind++) {",
        "for (var layer = 0u; layer < 6u; layer++) {",
        "for (var bin = 0u; bin < 3u; bin++) {",
        "while remaining != 0u {",
        "while rows != 0u {",
        "for (var i = start; i < start + count; i++) {",
        // The clusters of a leaf, whose count has 5 bits.
        "for (var i = 0u; i < found.count; i++) {",
        // At most one node from each of the 64 invocations.
        "for (var first = 0u; first < count; first += 8u) {",
        // The rows of one vertex, whose count has 8 bits.
        "for (var at = first; at < end; at += SHAPE_WORDS) {",
        // Both counts are 8 bits of the header.
        "for (var index = local; index < vertices; index += 32u) {",
        "for (var index = local; index < triangles; index += 32u) {",
        // The renderer cuts the number of lights to `MAX_LIGHTS`, and there are 32 in a word.
        "for (var word = 0u; word < words; word++) {",
        "for (var i = word * 32u; i < min(froxel.light_count, (word + 1u) * 32u); i++) {",
        "for (var i = word; is_there && i < froxel.light_count; i += 32u) {",
        "for (var i = index; i < froxel.light_count; i += 64u) {",
        // Sixteen pixels for each of the 64 slots of a tile.
        "for (var half = 0u; half < SLOT_WORDS; half++) {",
        "for (var job = index; job < jobs; job += 64u) {",
        // What didn't fit into the list isn't counted. The other goes over the eight words of the four blocks.
        "for (var job = index; job < count; job += 64u) {",
        "for (var other = half; other < 8u; other += SLOT_WORDS) {",
        // The bits of a word. Each round takes one away, which is looked for below.
        "while bits != 0u {",
        "while here != 0u {",
        // Up to the last level of the sun.
        "while level < SUN_LEVELS - 1u && any(abs(sun_clip(level, position).xy) > vec2<f32>(0.996)) { level++; }",
        "for (var level = first; level < SUN_LEVELS; level++) {",
        // Tries, taps, corners, ways and probes of a cell, in a fixed number.
        "for (var i = 0u; i < 4u; i++) {",
        "for (var i = 0u; i < 16u; i++) {",
        "for (var round = 0u; round < 2u; round++) {",
        "for (var i = 0u; i < SAMPLES; i++) {",
        "for (var attempt = 1u; attempt < select(6u, 7u, TRIAL_PROBE_FRONT != 0u); attempt++) {",
        "for (var corner = 0u; corner < 4u; corner++) {",
        // The renderer cuts the number of volumes to `MOST_VOLUMES`.
        "for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {",
        "for (var i = 0u; i < probe_volumes.count; i++) {",
        // Rings of rain in a fixed number of layers, and 16 heights around a puddle.
        "for (var layer = 0u; layer < DROP_LAYERS && shown > 0.0; layer++) {",
        "for (var row = 0; row < 4; row++) {",
        "for (var column = 0; column < 4; column++) {",
        // The renderer writes how many parts of the light of the probes there are, four at most.
        "for (var layer = 0u; layer < now.layers; layer++) {",
        // The faces of a probe have a fixed size.
        "for (var block = 0u; block < 1536u; block++) {",
        "for (var pixel = local; pixel < BLOCKS; pixel += 64u) {",
        // The pixels of a block of 16 x 16.
        "for (var at = index; at < count; at += 64u) {",
        "for (var i = 0u; i < 64u; i++) {",
        "for (var i = 1u; i < 64u; i++) {",
        "for (var word = 0u; word < 24u; word++) {",
        "for (var word = 0u; word < 12u; word++) {",
        "for (var number = local; number < AROUND * AROUND * AROUND; number += 64u) {",
        // Taps, neighbours, layers and digits, in a fixed number.
        "for (var i = 0; i < 4; i++) {",
        "for (var i = 0u; i < 4u && z <= 0.0; i++) {",
        "for (var i = 1u; i < 4u; i++) {",
        "for (var i = 0u; i < 2u; i++) {",
        "for (var through = 0u; through < 2u; through++) {",
        "for (var turn = 0u; turn < 3u; turn++) {",
        "for (var k = 0u; k < 2u; k++) {",
        "for (var i = 0; i < 9; i++) {",
        "for (var i = 0; i < 16; i++) {",
        "for (var i = 0; i < 49; i++) {",
        "for (var k = 0u; k < 5u; k++) {",
        "for (var k = 0u; k < 8u; k++) {",
        "for (var x = 0u; x < 3u; x++) {",
        "for (var y = 0u; y < 3u; y++) {",
        "for (var part = 0u; part < 4u; part++) {",
        "for (var part = 0u; part < PARTS; part++) {",
        "for (var i = 0u; i < min(power, 9u); i++) {",
        "while digits < 9u && value >= ten_to(digits) {",
        // Bins, slices, steps of a ray and rows of cells, which are constants.
        "for (var i = 0u; i < BINS; i++) {",
        "for (var i = 0u; i < STEPS; i++) {",
        "for (var i = 0u; i < TRACE_STEPS; i++) {",
        // One occluder and five projected shore samples. Every continue increments i.
        "for (var i = 0u; i < 6u; i++) {",
        "for (var word = 0u; word < CELL_WORDS; word++) {",
        "for (var key = 0u; key < PLANT_KEYS; key++) {",
        "for (var round = 0u; round < CELLS; round++) {",
        // The 64 invocations of a group share a fixed number of texels.
        "for (var i = index; i < 100u; i += 64u) {",
        "for (var i = index; i < 144u; i += 64u) {",
        "for (var i = index; i < 96u; i += 64u) {",
        "for (var i = index; i < 324u; i += 64u) {",
        "for (var i = index; i < 81u; i += 64u) {",
        // The tiles around one, and the places of a ring, 8 for each number of it.
        "for (var i = 0u; i < 25u; i++) {",
        "for (var i = 0u; i < 81u; i++) {",
        "for (var ring = 1u; ring < 4u; ring++) {",
        "for (var i = 0u; i < places; i++) {",
        // The loop cuts the count to the length of the array itself.
        "for (var i = 0u; i < min(probe_volumes.count, 16u) && rest > 0.001; i++) {",
        "for (var i = 0u; i < min(reflection_boxes.count, 16u) && rest > 0.001; i++) {",
        "for (var i = 0u; i < min(now.count, 32u); i++) {",
        "for (; count < min(textureNumLayers(glass_depth), 4u); count++) {",
        "for (var i = 0u; i < min(probe_volumes.jumps, 8u); i++) {",
        // The pixels around one, and the steps to a wall.
        "for (var i = 0u; i < 9u; i++) {",
        "for (var look = 0u; look < 2u; look++) {",
        // Whether a lamp has another shadow. Its pages, the five numbers that go for all of them, and its one or six views.
        "for (var word = first; word < first + SHADOW_LOCAL_STRIDE / 32u; word++) {",
        "for (var page = 0u; page < SHADOW_LOCAL_STRIDE; page++) {",
        "for (var number = 0u; number < FOR_ALL; number++) {",
        "for (var view = first; view < last && !other; view++) {",
        // The lamps of a tile, 32 in a word, and each round takes a bit away. `froxel_cell` cuts the cells to the grid.
        "for (var word = 0u; word < light_words(); word++) {",
        "for (var here = atomicLoad(&tile_work[record + word]); here != 0u; here &= here - 1u) {",
        "for (var here = tile_work[record + word]; here != 0u; here &= here - 1u) {",
        "for (; here != 0u; here &= here - 1u) {",
        "for (var rest = slices; rest != 0u; rest &= rest - 1u) {",
        "for (var y = first.y; y <= last.y; y++) {",
        "for (var x = first.x; x <= last.x; x++) {",
        // The steps of double size that a caster rests in, a constant.
        "for (var step = 0u; step < REST_STEPS; step++) {",
        // Never more than the eight children of a node.
        "for (var part = 0u; part < parts; part++) {",
        // Halves 16 until nothing is left of it.
        "for (var half = 16u; half != 0u; half >>= 1u) {",
        // At most `ROOM` lamps, with a fixed number of readers for each.
        "for (var job = index; job < many * READERS; job += 64u) {",
        "for (var lamp = 0u; lamp < many; lamp++) {",
        // Ends once `lamp` is past the last one. The questions of a lamp are at most 64, so the jobs run past all of them.
        "for (var job = index; ; job += 64u) {",
        "while lamp < many && job >= before + here {",
        // Down from the count of the line above.
        "for (var i = count; i > 0u; i--) {",
        // From here on those of the shadow pages. `touched`, `all_of` and `pages_around` cut both ends to the view, and a
        // key has 5 bits for each.
        "for (var row = found.lo.y; row <= found.hi.y; row++) {",
        "for (var column = found.lo.x; column <= found.hi.x; column++) {",
        "for (var row = around.y; row <= around.w; row++) {",
        "for (var row = (key >> 10u) & 31u; row <= (key & 31u); row++) {",
        // Two rows, and one more at each end where the levels were drawn for different directions.
        "for (var below = 2 * i32(row) - inside.y - reach; below <= 2 * i32(row) - inside.y + 1 + reach; below++) {",
        // Goes up by one in each round, and stops at the room there is.
        "while rest != 0u && at < MOST_SLOTS {",
        // Halves the ranges until one is left.
        "while hi - lo > 1u {",
        // The renderer writes these counts: the lights of a frame, and one or six views for each.
        "for (var i = local; i < shadows.light_count; i += 64u) {",
        "for (var i = 0u; i < light.count; i++) {",
        // The vertices of a cluster, whose count has 8 bits.
        "for (var vertex = 0u; vertex < count; vertex++) {",
        // The corners of a triangle that is cut to a page, at most eight.
        "for (var i = 0u; i < count; i++) {",
        // Constants.
        "for (var i = 0u; i < 3u; i++) {",
        "for (var e = 0u; e < 4u; e++) {",
        "for (var i = 0u; i < 18u; i++) {",
        "for (var i = 1u; i < GROUP; i++) {",
        "for (var i = 0u; i < PRIORITIES; i++) {",
        "for (var i = 0u; i < BUCKETS; i++) {",
        "for (var i = 0u; i < RANKS; i++) {",
        "for (var i = 0u; i < SUN_BITS; i++) {",
        "for (var top = 1u; top <= 9u; top++) {",
        "for (var k = 1u; k <= 6u; k++) {",
        // Down to 1 from there, so it never goes below 0.
        "for (var step = top; step >= 1u; step--) {",
        // Cut to a constant in the lines above.
        "for (var i = 0u; i < steps; i++) {",
        "for (var i = 1u; i <= count; i++) {",
        "for (var i = 0u; i < MOST_SLOTS / 32u; i++) {",
        "for (var word = 0u; word < AIM_WORDS; word++) {",
        "for (var word = 0u; word < 8u",
        "for (var i = 0; i < 8; i++) {",
        "for (var i = 0u; i < min(size.w, GROWTH_KINDS); i++) {",
        "for (var bin = 0u; bin < 4u; bin++) {",
        "for (var bin = 2u; bin < 4u; bin++) {",
        "for (var list = 0u; list < 4u; list++) {",
        "for (var level = 0u; level < levels; level++) {",
        "for (var level = 1u; level < LEVELS; level++) {",
        "for (var level = view + 1u; level < LEVELS; level++) {",
        "for (var level = first; level < LOCAL_LEVELS; level++) {",
        "for (var round = 0u; round < select(1u, 2u, shadows.spare_level != NO_LEVEL); round++) {",
    ];
    fn callers(folder: &std::path::Path, root: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                callers(&path, root, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && let text = std::fs::read_to_string(&path).unwrap()
                && (text.contains("own_shader(") || text.contains("our_module("))
            {
                found.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = vec![];
    callers(&root, &root, &mut found);
    found.sort();
    assert_eq!(found, MAKERS);

    use horizon_render3d::{cull, gi, glass, light, material, particles, post, probe, raster, shadow, tracks, water};
    let of_raster = [raster::mesh::PASSES, raster::vertex::PASSES, raster::software::PASSES, raster::merge::PASSES];
    // The three of the reflections in the middle fill the boxes, and they keep their counters.
    let of_probe = [&probe::PASSES[..4], &probe::PASSES[7..]];
    assert_eq!([of_probe[0][3].entry, of_probe[1][0].entry], ["cs_reflect", "cs_reflect_turns"], "the list of the reflections has changed");
    let of_the_rest = [glass::PASSES, material::PASSES, particles::PASSES, post::PASSES, shadow::PASSES, tracks::PASSES, water::PASSES];
    let passes = [cull::PASSES, gi::PASSES, light::PASSES].into_iter().chain(of_raster).chain(of_probe).chain(of_the_rest);
    #[cfg(not(target_arch = "wasm32"))]
    let passes = passes.chain([std::slice::from_ref(&light::RAY_LAMPS)]);
    let mut seen = [false; LOOPS.len()];
    for pass in passes.flatten() {
        let lines: Vec<_> = pass.shader.iter().flat_map(|part| part.lines()).collect();
        for (at, line) in lines.iter().enumerate() {
            let code = line.split("//").next().unwrap();
            let mut words = code.split(|c: char| !(c.is_alphanumeric() || c == '_'));
            if !words.any(|word| ["for", "while", "loop"].contains(&word)) {
                continue;
            }
            let known = LOOPS.iter().position(|head| code.trim().starts_with(head));
            seen[known.unwrap_or_else(|| panic!("{} has a loop nobody looked position: {line}", pass.entry))] = true;
            if let Some(word) = code.trim().strip_prefix("while ").and_then(|rest| rest.strip_suffix(" != 0u {")) {
                let takes = format!("{word} &= {word} - 1u;");
                let body = lines[at + 1..].iter().take(2).any(|line| line.trim() == takes);
                assert!(body, "{}: `{}` has to take a bit away in one of its first two lines", pass.entry, line.trim());
            }
        }
    }
    assert_eq!(seen, [true; LOOPS.len()], "a loop that is gone can leave the list");
}

/// Every module's text parses with its neighbours, and none is left out of [`shaders`].
#[test]
fn every_shader_file_is_named() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/wgsl");
    let named = include_str!("../src/shaders.rs");
    for file in std::fs::read_dir(folder).unwrap() {
        let file = file.unwrap().file_name().into_string().unwrap();
        assert!(named.contains(&format!("\"wgsl/{file}\"")), "{file} has no constant in shaders.rs");
    }
}

#[test]
fn crates_build_for_wasm32() {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let crates = ["horizon-mesh3d", "horizon-nanite", "horizon-render3d", "horizon-physics3d", "horizon-blockout3d"];
    let mut cargo = std::process::Command::new(env!("CARGO"));
    cargo.args(["check", "--quiet", "--target", "wasm32-unknown-unknown", "--manifest-path", manifest]);
    cargo.args(crates.iter().flat_map(|name| ["-p", name]));
    // The compiler beside this cargo. `rustc` alone may be the one of rustup, which takes an old version for a crate that names one, unless
    // the tests were started through rustup as well.
    cargo.env("RUSTC", std::path::Path::new(env!("CARGO")).with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX)));
    let output = cargo.output().expect("cargo starts");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
