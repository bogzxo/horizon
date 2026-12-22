// A plain vertex-pulling raster for the culling tests. It decodes clusters as plan section 5.5 prints it.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> draw: vec4<u32>;   // bin, second pass
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(2) var<storage, read> page_slots: array<u32>;
@group(1) @binding(3) var<storage, read> geometry_heap: array<u32>;
@group(1) @binding(4) var<storage, read> visible_clusters: array<GpuVisibleCluster>;
@group(1) @binding(5) var<storage, read> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32>;

struct Out {
    @builtin(position) @invariant at: vec4<f32>,
    @location(0) @interpolate(flat, either) id: vec2<u32>,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) index: u32) -> Out {
    let bin = draw.x;
    let first = select(0u, counters[C_RASTER_P1 + bin], draw.y == 1u);
    let item = visible_clusters[raster_list[bin * VISIBLE_CAP + first + index]];
    let c = headers[item.cluster];
    let t = vertex / 3u;
    if t >= ((c.counts >> 8u) & 255u) { return Out(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec2<u32>(0u)); }
    var corner = vertex % 3u;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u && corner != 0u { corner = 3u - corner; }

    let data = page_slots[c.page] * PAGE_WORDS + c.data_offset;
    let vertices = c.counts & 255u;
    let word = geometry_heap[data + 8u + vertices * (2u + (c.layout_bits & 255u)) + t];
    let v = (word >> (6u * corner)) & 63u;
    let a = geometry_heap[data + 8u + v * 2u];
    let b = geometry_heap[data + 9u + v * 2u];
    let q = vec3<u32>(a & 0x1fffffu, (a >> 21u) | ((b & 0x3ffu) << 11u), (b >> 10u) & 0x1fffffu);
    let grid = bitcast<vec4<f32>>(vec4<u32>(geometry_heap[data], geometry_heap[data + 1u], geometry_heap[data + 2u], geometry_heap[data + 3u]));
    let p = to_world(instances[item.instance].world, grid.xyz + vec3<f32>(q) * grid.w) - view.camera_pos;
    return Out(view.view_proj * vec4<f32>(p, 1.0), vec2<u32>(item.instance + 1u, (item.cluster << 8u) | t));
}

@fragment
fn fs(in: Out) -> @location(0) vec2<u32> { return in.id; }
