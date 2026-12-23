// geometry.wgsl: cluster decoding, shared by raster, software raster, shadow and resolve modules (plan
// section 5.5). Reads what horizon-nanite/src/payload.rs writes. `geometry_heap` is made of page slots of
// 128 KiB, and a cluster's vertices and triangles lie in one of them. `page_slots` has the word at which each page
// starts, or NONE. The coarsest level of a mesh counts as a page and may start in the middle of a slot.
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(2) var<storage, read> page_slots: array<u32>;
@group(1) @binding(3) var<storage, read> geometry_heap: array<u32>;
@group(1) @binding(4) var<storage, read> visible_clusters: array<GpuVisibleCluster>;

const PREFIX_WORDS = 8u;   // grid_origin.xyz, grid_step, uv_min.xy, uv_extent.xy
struct Triangle { vertices: vec3<u32>, material_slot: u32 }

fn cluster_data(cluster: u32) -> u32 {
    return page_slots[headers[cluster].page] + headers[cluster].data_offset;
}
fn vertex_count(cluster: u32) -> u32 { return headers[cluster].counts & 255u; }
fn triangle_count(cluster: u32) -> u32 { return (headers[cluster].counts >> 8u) & 255u; }
fn attribute_words(cluster: u32) -> u32 { return headers[cluster].layout_bits & 255u; }
fn heap_vec4(at: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(vec4<u32>(geometry_heap[at], geometry_heap[at + 1u], geometry_heap[at + 2u], geometry_heap[at + 3u]));
}
/// 21 bits an axis on the mesh's own grid: a vertex decodes to the same bits in every cluster and LOD.
fn position(data: u32, vertex: u32) -> vec3<f32> { return on_grid(data, vec3<f32>(grid_place(data, vertex))); }
fn on_grid(data: u32, place: vec3<f32>) -> vec3<f32> {
    let grid = heap_vec4(data);
    return grid.xyz + place * grid.w;
}
fn grid_place(data: u32, vertex: u32) -> vec3<u32> {
    let a = geometry_heap[data + PREFIX_WORDS + vertex * 2u];
    let b = geometry_heap[data + PREFIX_WORDS + vertex * 2u + 1u];
    return vec3<u32>(a & 0x1fffffu, (a >> 21u) | ((b & 0x3ffu) << 11u), (b >> 10u) & 0x1fffffu);
}
fn triangle(cluster: u32, data: u32, index: u32) -> Triangle {
    let words = vertex_count(cluster) * (2u + attribute_words(cluster));
    let t = geometry_heap[data + PREFIX_WORDS + words + index];
    return Triangle(vec3<u32>(t & 63u, (t >> 6u) & 63u, (t >> 12u) & 63u), (t >> 18u) & 255u);
}
fn normal_of(cluster: u32, data: u32, vertex: u32) -> vec3<f32> {
    let at = data + PREFIX_WORDS + vertex_count(cluster) * 2u + vertex * attribute_words(cluster);
    let e = unpack2x16snorm(geometry_heap[at]);
    var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    let fold = max(-n.z, 0.0);
    n.x += select(fold, -fold, n.x >= 0.0);
    n.y += select(fold, -fold, n.y >= 0.0);
    return normalize(n);
}
fn uv_of(cluster: u32, data: u32, vertex: u32) -> vec2<f32> {
    let at = data + PREFIX_WORDS + vertex_count(cluster) * 2u + vertex * attribute_words(cluster) + 1u;
    let range = heap_vec4(data + 4u);
    return range.xy + unpack2x16unorm(geometry_heap[at]) * range.zw;
}
