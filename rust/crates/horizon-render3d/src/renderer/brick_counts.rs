//! Optional diagnostic for a single submitted view. Count a brick once
//! even if several cells (or several pixels of one cell) won depth.
//! This stalls the queue. Never use these frames for performance results.
use super::*;

const BINS: usize = 5;
const MESHES: usize = 257;
const STRIDE: usize = 8;
// Two passes, eight slots (the last includes all higher slots), six screen bands.
const HARDWARE_ROWS: usize = MESHES * 2 * 8 * 6;
const CLUSTER_WORDS: u64 = 16;
const SOURCE: &str = r#"
@group(0) @binding(0) var final_ids: texture_2d<u32>;
@group(0) @binding(1) var<storage, read_write> wins: array<atomic<u32>>;
@group(0) @binding(2) var<uniform> view: GpuView;
@group(0) @binding(3) var<storage, read> counts: array<u32>;
@group(0) @binding(4) var<storage, read_write> totals: array<atomic<u32>>;
@group(0) @binding(5) var depth_image: texture_depth_2d;

@compute @workgroup_size(8, 8)
fn mark(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(final_ids)) { return; }
    if atomicLoad(&totals[257u * 40u + 16u * 8u + 12u]) != 0u {
        let address = arrayLength(&wins) - textureDimensions(final_ids).x * textureDimensions(final_ids).y + id.y * textureDimensions(final_ids).x + id.x;
        atomicStore(&wins[address], bitcast<u32>(textureLoad(depth_image, id.xy, 0)));
    }
    let prim = textureLoad(final_ids, id.xy, 0).xy;
    if prim.x > 0u && prim.x <= VISIBLE_CAP {
        atomicOr(&wins[prim.x - 1u], 1u << (prim.y / 6u));
        // A hardware primitive may share this numbering. Only slots later
        // marked by a real brick in measure() are consumed.
        if arrayLength(&totals) >= 32u * VISIBLE_CAP && prim.y < 96u {
            let start = arrayLength(&totals) - 32u * VISIBLE_CAP;
            atomicAdd(&totals[start + (prim.x - 1u) * 32u + 2u * (prim.y / 6u) + 1u], 1u);
        }
    }
}

// Read the submitted hardware lists, not a guessed bin from the projected
// size. An alpha-tested triangle needs both a masked draw and a cutoff.
fn hardware(index: u32) {
    let opaque = counts[C_RASTER + BIN_OPAQUE];
    let masked = index >= opaque;
    let entry = select(index, index - opaque, masked);
    if entry >= counts[C_RASTER + u32(masked)] { return; }
    let at = atomicLoad(&wins[(2u + u32(masked)) * VISIBLE_CAP + entry]);
    let item = visible_clusters[at];
    let model = instances[item.instance];
    let data = cluster_data(item.cluster);
    let won = atomicLoad(&wins[at]) != 0u;
    var lo = view.viewport.xy;
    var hi = vec2<f32>(0.0);
    var front = 1.0e30;
    var back = -1.0e30;
    for (var i = 0u; i < vertex_count(item.cluster); i++) {
        let p = bent(item.cluster, data, i, item.instance, false);
        let clip = view.view_proj * vec4<f32>(to_world(model.world, p) - view.camera_pos, 1.0);
        front = min(front, clip.w);
        back = max(back, clip.w);
        if clip.w <= 0.0 { lo = vec2<f32>(0.0); hi = view.viewport.xy; continue; }
        let pixel = clamp(0.5 * (clip.xy / clip.w + 1.0) * view.viewport.xy, vec2<f32>(0.0), view.viewport.xy);
        lo = min(lo, pixel);
        hi = max(hi, pixel);
    }
    let side = max(hi.x - lo.x, hi.y - lo.y);
    let band = u32(side >= 16.0) + u32(side >= 32.0) + u32(side >= 64.0) + u32(side >= 128.0) + u32(side >= 256.0);
    let phase = u32(entry >= counts[C_RASTER_P1 + u32(masked)]);
    let mesh = select(min(model.mesh, 255u), 256u, (model.user & 16384u) != 0u);
    let base = 257u * 40u + 20u * 8u + ((mesh * 2u + phase) * 6u + band) * 64u;
    let n = triangle_count(item.cluster);
    var slots = 0u;
    var alpha = false;
    let table = 4u * VISIBLE_CAP;
    let materials = table + atomicLoad(&wins[table]) + 1u;
    for (var i = 0u; i < n; i++) {
        let slot = triangle(item.cluster, data, i).material_slot;
        let row = base + min(slot, 7u) * 8u;
        let material = atomicLoad(&wins[table + 1u + model.material_base + slot]);
        let test = masked && bitcast<f32>(atomicLoad(&wins[materials + material * 32u + 7u])) > 0.0;
        let count = select(1u, n, (headers[item.cluster].layout_bits & CLUSTER_ONE_SLOT) != 0u);
        atomicAdd(&totals[row+2u], count);
        if test { atomicAdd(&totals[row+3u], count); }
        alpha = alpha || test;
        let bit = 1u << min(slot, 7u);
        if (slots & bit) == 0u {
            atomicAdd(&totals[row+4u], 1u);
            if won { atomicAdd(&totals[row+5u], 1u); }
            slots |= bit;
        }
        if count == n { break; }
    }
    // A mixed cluster counts only once, in its first slot. The per-slot
    // membership above includes the cluster in every material it uses.
    let slot = min(7u, triangle(item.cluster, data, 0u).material_slot);
    let row = base + slot * 8u;
    atomicAdd(&totals[row], 1u);
    if won { atomicAdd(&totals[row+1u], 1u); }
    if alpha { atomicAdd(&totals[row+6u], 1u); }
    if masked { atomicAdd(&totals[row+7u], 1u); }

    // Optional raw draw records. Use the hardware list index so two uses of
    // the same cluster in different trees never overwrite each other.
    let dst = 257u * 40u + 20u * 8u + 257u * 2u * 6u * 64u + index * 16u;
    let end = arrayLength(&totals) - select(0u, 32u * VISIBLE_CAP, arrayLength(&totals) >= 32u * VISIBLE_CAP);
    if dst + 16u <= end {
        let h = headers[item.cluster];
        let delta = to_world(model.world, h.cull_center) - view.camera_pos;
        let z = (view.view_proj * vec4<f32>(delta, 1.0)).w;
        atomicStore(&totals[dst], mesh);
        atomicStore(&totals[dst+1u], item.instance);
        atomicStore(&totals[dst+2u], item.cluster);
        atomicStore(&totals[dst+3u], h.counts);
        atomicStore(&totals[dst+4u], phase | (u32(won) << 1u) | (u32(alpha) << 2u) | (slot << 3u));
        atomicStore(&totals[dst+5u], h.layout_bits);
        atomicStore(&totals[dst+6u], h.page);
        atomicStore(&totals[dst+7u], slots);
        atomicStore(&totals[dst+8u], bitcast<u32>(side));
        atomicStore(&totals[dst+9u], bitcast<u32>(model.max_scale));
        atomicStore(&totals[dst+10u], bitcast<u32>(length(delta)));
        atomicStore(&totals[dst+11u], bitcast<u32>(z));
        atomicStore(&totals[dst+12u], bitcast<u32>(front));
        atomicStore(&totals[dst+13u], bitcast<u32>(back));
        atomicStore(&totals[dst+14u], bitcast<u32>(h.self_error));
        atomicStore(&totals[dst+15u], bitcast<u32>(h.parent_error));
    }
}

// Only visible cluster slots exist. Each brick has six primitive ids.
// Size is the side of four full cells before leaf coverage and dilation.
@compute @workgroup_size(64)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.x;
    // Optional pixel probes share this readback. Template and primitive
    // identify which mesh owns a suspect pixel before temporal filtering.
    if at < 16u {
        let q = 257u * 40u + at * 8u;
        let x = atomicLoad(&totals[q]);
        let y = atomicLoad(&totals[q+1u]);
        if x != 0u && x <= u32(view.viewport.x) && y < u32(view.viewport.y) {
            let prim = textureLoad(final_ids, vec2<u32>(x-1u, y), 0).xy;
            if prim.x != 0u && prim.x <= VISIBLE_CAP {
                let found = visible_clusters[prim.x-1u];
                let object = instances[found.instance];
                atomicStore(&totals[q+2u], object.mesh);
                atomicStore(&totals[q+3u], found.instance);
                atomicStore(&totals[q+4u], found.cluster);
                atomicStore(&totals[q+5u], triangle(found.cluster, cluster_data(found.cluster), prim.y).material_slot);
                atomicStore(&totals[q+6u], object.tint);
                atomicStore(&totals[q+7u], object.user);
            }
        }
    }
    if at >= min(counts[C_VISIBLE], VISIBLE_CAP) { return; }
    hardware(at);
    let item = visible_clusters[at];
    let h = headers[item.cluster];
    let model = instances[item.instance];
    let mask = atomicLoad(&wins[at]);
    let surface = (model.user & 16384u) != 0u;
    let mesh = select(min(model.mesh, 255u), 256u, surface);
    let base = mesh * 40u;
    let n = triangle_count(item.cluster);
    if !has_bricks(item.cluster) {
        atomicAdd(&totals[base + 32u], n);
        atomicAdd(&totals[base + 33u], 1u);
        if mask != 0u { atomicAdd(&totals[base + 34u], 1u); }
        let at_root = vec3<f32>(model.world[0].w, model.world[1].w, model.world[2].w);
        if distance(at_root, view.camera_pos) < 80.0 {
            atomicAdd(&totals[base + 35u], 1u);
        }
        return;
    }
    atomicAdd(&totals[base + 36u], 1u);
    if mask != 0u { atomicAdd(&totals[base + 37u], 1u); }
    let data = cluster_data(item.cluster);
    let lattice = lattice_of(item.cluster, data);
    let grid = heap_vec4(lattice);
    let up = vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y);
    let projected = 2.0 * grid.w * model.max_scale * length(up) * view.viewport.y;
    let moving = sways(item.cluster, item.instance);
    let all_hidden = mask == 0u;
    let first_count = counts[C_RASTER_P1] + counts[C_RASTER_P1+1u] + counts[C_RASTER_P1+2u];
    var kept = 0xffffffffu;
    if (view.flags & VIEW_BRICK_RETRY) != 0u || (at >= first_count && (view.flags & VIEW_BRICK_DEPTH) != 0u) {
        kept = atomicLoad(&wins[VISIBLE_CAP + at]);
    }
    let summary = 257u * 40u + 16u * 8u;
    let slot_base = summary + 16u + 8u * u32(at >= first_count);
    atomicAdd(&totals[slot_base], 1u);
    atomicAdd(&totals[slot_base + 1u], u32(mask != 0u));
    for (var i = 0u; i < min(n / 6u, 16u); i++) {
        let words = lattice + 4u + i * BRICK_WORDS;
        let occupied = u32(geometry_heap[words] != 0u) | (u32(geometry_heap[words + 1u] != 0u) << 1u);
        // Clusters count their one allocated slot. Bricks and their cells
        // count the pass in which each brick was tested.
        let early = at < first_count;
        let pass_base = summary + 16u + 8u * u32(!early);
        let halves = occupied & (kept >> (2u * i));
        let touched = select(0u, countOneBits(geometry_heap[words]), (halves & 1u) != 0u)
                    + select(0u, countOneBits(geometry_heap[words + 1u]), (halves & 2u) != 0u);
        atomicAdd(&totals[pass_base + 2u], 1u);
        atomicAdd(&totals[pass_base + 3u], u32(halves == 0u));
        atomicAdd(&totals[pass_base + 4u], touched);
        atomicAdd(&totals[pass_base + 5u], u32((mask & (1u << i)) != 0u));
        atomicAdd(&totals[summary], 1u);
        atomicAdd(&totals[summary + 1u], u32(early));
        atomicAdd(&totals[summary + 6u], countOneBits(occupied));
        let census = arrayLength(&totals) >= 32u * VISIBLE_CAP;
        if halves == 0u {
            if (view.flags & (VIEW_BRICK_RETRY | VIEW_BRICK_DEPTH)) == VIEW_BRICK_RETRY {
                atomicAdd(&totals[summary + 7u], 1u);
            }
            atomicAdd(&totals[summary + 2u], 1u);
            atomicAdd(&totals[summary + 3u], u32((mask & (1u << i)) != 0u));
            if !census { continue; }
        }
        atomicAdd(&totals[summary + 4u], u32(halves != 0u && halves != occupied));
        atomicAdd(&totals[summary + 5u], countOneBits(halves));
        let packed = geometry_heap[words + 2u];
        let place = vec3<f32>(vec3<u32>(packed, packed >> 11u, packed >> 22u) & vec3<u32>(2047u, 2047u, 1023u));
        var center = grid.xyz + (place * 4.0 + 2.0) * grid.w;
        if moving {
            let word = wind_word(item.cluster, data, i * 4u);
            let steps = sway_steps(word, item.instance, (h.layout_bits >> SWAY_SHIFT) & 31u, gust_of(item.instance, false), false);
            center += vec3<f32>(steps) * heap_vec4(data).w;
        }
        let delta = to_world(model.world, center) - view.camera_pos;
        let depth = (view.view_proj * vec4<f32>(delta, 1.0)).w;
        let pixels = projected / max(view.near, depth);
        let band = u32(pixels >= 1.0) + u32(pixels >= 2.0) + u32(pixels >= 4.0);
        let row = base + 8u * band;
        let won = u32((mask & (1u << i)) != 0u);
        let root = u32(h.parent_error >= 1.0e29);
        if census {
            let dst = arrayLength(&totals) - 32u * VISIBLE_CAP + at * 32u + 2u * i;
            let ring = select((model.user >> 12u) & 3u, 3u, surface);
            // Distance in metres and cell side in pixels. The second word
            // preserves the winning pixel count collected before this pass.
            atomicStore(&totals[dst], pack2x16float(vec2<f32>(length(delta), pixels * 0.25)));
            let flags = 128u | ring | (root << 2u) | (u32(halves != 0u) << 3u) | (u32(early) << 4u);
            atomicOr(&totals[dst + 1u], flags << 24u);
            if halves == 0u { continue; }
        }
        let cells = countOneBits(geometry_heap[words]) + countOneBits(geometry_heap[words + 1u]);
        atomicAdd(&totals[row], 1u);
        atomicAdd(&totals[row + 1u], won);
        atomicAdd(&totals[row + 2u], root);
        atomicAdd(&totals[row + 3u], root * won);
        atomicAdd(&totals[row + 4u], cells);
        atomicAdd(&totals[row + 5u], u32(all_hidden));
        atomicAdd(&totals[row + 6u], u32(min(pixels, 64.0) * 8.0 + 0.5));
        atomicAdd(&totals[row + 7u], u32(depth < 0.0));
    }
}
"#;

pub(super) fn report(gpu: &Gpu, scene: &SceneResources, targets: &ViewResources, frame: u32) {
    use crate::shaders::{GUSTS, WIND};
    let shader = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
        label: Some("brick visibility"),
        source: horizon_gpu::ShaderSource::Wgsl([COMMON, TYPES, GEOMETRY, GUSTS, WIND, SOURCE].join("\n").into()),
    });
    let pipeline = |entry| gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(entry), layout: None, module: &shader, entry_point: Some(entry),
        compilation_options: Default::default(), cache: None,
    });
    let mark = pipeline("mark");
    let measure = pipeline("measure");
    let mut probes = [[0u32; STRIDE]; 16];
    if let Ok(list) = std::env::var("HORIZON_INSPECT_PIXELS") {
        for (pair, probe) in list.split_whitespace().zip(&mut probes) {
            if let Some((x,y)) = pair.split_once(',')
                && let (Ok(x), Ok(y)) = (x.parse::<u16>(), y.parse::<u16>()) {
                probe[0] = u32::from(x) + 1;
                probe[1] = u32::from(y);
            }
        }
    }
    let limit = (MESHES * BINS * STRIDE * size_of::<u32>()) as u64;
    let summary = limit + size_of_val(&probes) as u64;
    let histograms = summary + ((4 + HARDWARE_ROWS) * STRIDE * size_of::<u32>()) as u64;
    let records = std::env::var_os("HORIZON_CLUSTER_FILE");
    let census = std::env::var_os("HORIZON_BRICK_CENSUS");
    let end = histograms + if records.is_some() { u64::from(VISIBLE_CAP) * CLUSTER_WORDS * 4 } else { 0 };
    let bytes = end + if census.is_some() { u64::from(VISIBLE_CAP) * 32 * 4 } else { 0 };
    let dump = std::env::var_os("HORIZON_BRICK_DEPTH_FILE");
    let depth_bytes = if dump.is_some() { u64::from(targets.size[0]) * u64::from(targets.size[1]) * 4 } else { 0 };
    let slots = u64::from(VISIBLE_CAP) * 4;
    let table = 4 * slots;
    let materials = table + 4 + scene.instance_materials.size();
    let depths = materials + scene.materials.size();
    let wins = storage_buffer(gpu, "brick masks", depths + depth_bytes);
    let totals = storage_buffer(gpu, "brick counts", bytes);
    let audit_path = std::env::var_os("HORIZON_GROVE_FILE").filter(|_| {
        crate::trial::GROVE_AUDIT.on() && scene.raster_list.size() >= audit::QUEUE + audit::EXTRA
            && audit::size(&targets.hzb.texture).1 <= 16 << 20
    });
    let audit_bytes = if audit_path.is_some() {
        256 + audit::ITEM_BYTES + 2 * slots + audit::size(&targets.hzb.texture).1
    } else { 0 };
    let copy = Late::new(gpu, "brick readback", bytes + depth_bytes + audit_bytes);
    let group = |p: &horizon_gpu::ComputePipeline, i, entries: &[horizon_gpu::BindGroupEntry<'_>]| {
        gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("brick counts"), layout: &p.get_bind_group_layout(i), entries,
        })
    };
    let mark_inputs = group(&mark, 0, &[
        horizon_gpu::BindGroupEntry { binding: 0, resource: horizon_gpu::BindingResource::TextureView(&targets.visibility.view) },
        horizon_gpu::BindGroupEntry { binding: 1, resource: wins.as_entire_binding() },
        horizon_gpu::BindGroupEntry { binding: 4, resource: totals.as_entire_binding() },
        horizon_gpu::BindGroupEntry { binding: 5, resource: horizon_gpu::BindingResource::TextureView(&targets.depth.view) },
    ]);
    let inputs = group(&measure, 0, &[
        horizon_gpu::BindGroupEntry { binding: 0, resource: horizon_gpu::BindingResource::TextureView(&targets.visibility.view) },
        horizon_gpu::BindGroupEntry { binding: 1, resource: wins.as_entire_binding() },
        horizon_gpu::BindGroupEntry { binding: 2, resource: targets.uniform.as_entire_binding() },
        horizon_gpu::BindGroupEntry { binding: 3, resource: scene.counters.as_entire_binding() },
        horizon_gpu::BindGroupEntry { binding: 4, resource: totals.as_entire_binding() },
    ]);
    let geometry = group(&measure, 1, &geometry_entries(scene));
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.clear_buffer(&wins, 0, Some(slots));
    encoder.copy_buffer_to_buffer(&scene.raster_list, 3 * slots + slots / 8, &wins, slots, slots);
    encoder.copy_buffer_to_buffer(&scene.raster_list, 0, &wins, 2 * slots, 2 * slots);
    gpu.queue.write_buffer(&wins, table, &((scene.instance_materials.size() / 4) as u32).to_ne_bytes());
    encoder.copy_buffer_to_buffer(&scene.instance_materials, 0, &wins, table + 4, scene.instance_materials.size());
    encoder.copy_buffer_to_buffer(&scene.materials, 0, &wins, materials, scene.materials.size());
    encoder.clear_buffer(&totals, summary, None);
    encoder.copy_buffer_to_buffer(&scene.counters, 4 * u64::from(C_OVERFLOW), &totals, summary + 32, 4);
    encoder.copy_buffer_to_buffer(&scene.counters, 4 * u64::from(C_CLUSTERS), &totals, summary + 36, 12);
    if depth_bytes > 0 { encoder.copy_buffer_to_buffer(&wins, table, &totals, summary + 48, 4); }
    gpu.queue.write_buffer(&totals, limit, bytemuck::cast_slice(&probes));
    encoder.clear_buffer(&totals, 0, Some(limit));
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&mark);
        pass.set_bind_group(0, &mark_inputs, &[]);
        pass.dispatch_workgroups(targets.size[0].div_ceil(8), targets.size[1].div_ceil(8), 1);
        pass.set_pipeline(&measure);
        pass.set_bind_group(0, &inputs, &[]);
        pass.set_bind_group(1, &geometry, &[]);
        pass.dispatch_workgroups(VISIBLE_CAP.div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&totals, 0, &copy.buffer, 0, bytes);
    if depth_bytes != 0 {
        encoder.copy_buffer_to_buffer(&wins, depths, &copy.buffer, bytes, depth_bytes);
    }
    if audit_bytes > 0 {
        let dst = bytes + depth_bytes;
        let size = audit::ITEM_BYTES + audit::size(&targets.hzb.texture).1;
        encoder.copy_buffer_to_buffer(&scene.counters, 0, &copy.buffer, dst, 256);
        encoder.copy_buffer_to_buffer(&scene.raster_list, audit::ITEMS, &copy.buffer, dst + 256, size);
        encoder.copy_buffer_to_buffer(&wins, 0, &copy.buffer, dst + 256 + size, 2 * slots);
    }
    gpu.queue.submit([encoder.finish()]);
    copy.state.store(Late::RECORDED, Ordering::Release);
    copy.map();
    if gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).is_err() { return; }
    let _ = copy.take(|data| {
        if let Some(path) = dump {
            use std::io::Write;
            if let Err(error) = std::fs::File::create_new(path).and_then(|mut f| f.write_all(&data[bytes as usize..(bytes + depth_bytes) as usize])) {
                eprintln!("Brick depth {frame} could not be saved, {error}");
            }
        }
        if let Some(path) = audit_path {
            use std::io::Write;
            let rows = &data[(bytes + depth_bytes) as usize..];
            if let Err(error) = std::fs::File::create_new(path).and_then(|mut f| f.write_all(rows)) {
                eprintln!("Grove records {frame} could not be saved, {error}");
            }
        }
        if let Some(path) = census {
            use std::io::Write;
            let rows = &data[end as usize..bytes as usize];
            if let Err(error) = std::fs::File::create_new(path).and_then(|mut f| f.write_all(rows)) {
                eprintln!("Brick census {frame} could not be saved, {error}");
            }
        }
        if let Some(path) = records {
            use std::io::Write;
            let rows = &data[histograms as usize..end as usize];
            if let Err(error) = std::fs::File::create_new(path).and_then(|mut f| f.write_all(rows)) {
                eprintln!("Hardware records {frame} could not be saved, {error}");
            }
        }
        for (i, row) in bytemuck::cast_slice::<_, u32>(&data[..histograms as usize]).chunks_exact(STRIDE).enumerate() {
            if i >= MESHES * BINS + 20 {
                let j = i - MESHES * BINS - 20;
                if row[2] > 0 {
                    eprintln!("Hardware {frame} mesh {} pass {} band {} slot {} {row:?}", j / 96, j / 48 % 2 + 1, j / 8 % 6, j % 8);
                }
            } else if i == MESHES * BINS + 16 {
                eprintln!("Brick mask {frame} {row:?}");
            } else if i == MESHES * BINS + 17 {
                eprintln!("Brick lists {frame} overflow {} candidates {} {} visible {}", row[0], row[1], row[2], row[3]);
            } else if i >= MESHES * BINS + 18 {
                eprintln!("Brick pass {frame} {} clusters {} won {} bricks {} rejected {} cells {} winners {}",
                    i - MESHES * BINS - 17, row[0], row[1], row[2], row[3], row[4], row[5]);
            } else if i >= MESHES * BINS && row[0] > 0 {
                eprintln!("Brick pixel {frame} {} {} {:?}", row[0] - 1, row[1], &row[2..]);
            } else if i < MESHES * BINS && (row[0] != 0 || row[4] != 0) {
                eprintln!("Brick counts {frame} {} {} {row:?}", i / BINS, i % BINS);
            }
        }
    });
}
