// geometry.wgsl: cluster decoding, shared by raster, software raster, shadow and resolve modules (plan
// section 5.5). Reads what horizon-nanite/src/payload.rs writes. `geometry_heap` is made of page slots of
// 128 KiB, and a cluster's vertices and triangles lie in one of them. `page_slots` has the word at which each page
// starts, or NONE. The coarsest level of a mesh counts as a page and may start in the middle of a slot.
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(2) var<storage, read> page_slots: array<u32>;
@group(1) @binding(3) var<storage, read> geometry_heap: array<u32>;
@group(1) @binding(4) var<storage, read> visible_clusters: array<GpuVisibleCluster>;

/// For a shader that only gets clusters without bricks, wind, bones and colours, see classify.wgsl.
override PLAIN_ONLY: bool = false;

const PREFIX_WORDS = 8u;   // grid_origin.xyz, grid_step, uv_min.xy, uv_extent.xy
/// Only in a packed cluster: the least place of its vertices, and how many bits x and y take, 5 for each, and from bit 16
/// on the material slot of all triangles.
const PACKED_WORDS = 3u;
struct Triangle { vertices: vec3<u32>, material_slot: u32 }

fn cluster_data(cluster: u32) -> u32 {
    return page_slots[headers[cluster].page] + headers[cluster].data_offset;
}
fn vertex_count(cluster: u32) -> u32 { return headers[cluster].counts & 255u; }
fn triangle_count(cluster: u32) -> u32 { return (headers[cluster].counts >> 8u) & 255u; }
fn attribute_words(cluster: u32) -> u32 { return headers[cluster].layout_bits & 255u; }
/// Bits that the place of a vertex takes in a packed cluster, or 0 for one that isn't.
fn place_bits(cluster: u32) -> u32 { return headers[cluster].layout_bits >> PLACE_SHIFT; }
/// Where the attributes of the vertices start.
fn attributes_at(cluster: u32, data: u32) -> u32 {
    let bits = place_bits(cluster);
    let count = vertex_count(cluster);
    return data + PREFIX_WORDS + select(PACKED_WORDS + ((count * bits + 31u) >> 5u), count * 2u, bits == 0u);
}
fn triangles_at(cluster: u32, data: u32) -> u32 { return attributes_at(cluster, data) + vertex_count(cluster) * attribute_words(cluster); }
fn heap_vec4(at: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(vec4<u32>(geometry_heap[at], geometry_heap[at + 1u], geometry_heap[at + 2u], geometry_heap[at + 3u]));
}
/// 21 bits an axis on the mesh's own grid: a vertex decodes to the same bits in every cluster and LOD.
/// Clusters of bricks stand for far plants, see horizon-nanite/src/brick.rs. Behind the triangles of such a cluster are
/// the start of the lattice and the size of a cell, and then BRICK_WORDS for each brick: 64 cells, full or empty, its place
/// in the lattice, its UV a metre as half a float with the material slots of its four vertices, 4 bits each, and how large its
/// cells are drawn: one less than their side in sixteenths of a cell, 4 bits for each 2 x 2 x 2 of them, X first and then Y.
const BRICK_WORDS = 5u;
fn has_bricks(cluster: u32) -> bool { return !PLAIN_ONLY && (headers[cluster].layout_bits & CLUSTER_BRICKS) != 0u; }
fn lattice_of(cluster: u32, data: u32) -> u32 {
    return triangles_at(cluster, data) + triangle_count(cluster);
}
/// Of the brick with this vertex. The fourth of its words.
fn brick_look(cluster: u32, data: u32, vertex: u32) -> u32 { return geometry_heap[lattice_of(cluster, data) + 4u + (vertex >> 2u) * BRICK_WORDS + 3u]; }
/// The material slot of one of a brick's vertices. Large ones have no room there, and then all four have that of the triangles.
fn slot_in(look: u32, vertex: u32, of_triangles: u32) -> u32 {
    return select((look >> (16u + (vertex & 3u) * 4u)) & 15u, of_triangles, of_triangles >= 16u);
}
fn position(cluster: u32, data: u32, vertex: u32) -> vec3<f32> { return on_grid(data, vec3<f32>(grid_place(cluster, data, vertex))); }
fn on_grid(data: u32, place: vec3<f32>) -> vec3<f32> {
    let grid = heap_vec4(data);
    return grid.xyz + place * grid.w;
}
fn two_words(at: u32) -> vec3<u32> {
    let a = geometry_heap[at];
    let b = geometry_heap[at + 1u];
    return vec3<u32>(a & 0x1fffffu, (a >> 21u) | ((b & 0x3ffu) << 11u), (b >> 10u) & 0x1fffffu);
}
fn grid_place(cluster: u32, data: u32, vertex: u32) -> vec3<u32> {
    let bits = place_bits(cluster);
    if bits == 0u { return two_words(data + PREFIX_WORDS + vertex * 2u); }
    let about = geometry_heap[data + PREFIX_WORDS + 2u];
    let x = about & 31u;
    let y = (about >> 5u) & 31u;
    let first = vertex * bits;
    let at = data + PREFIX_WORDS + PACKED_WORDS + (first >> 5u);
    // The attributes come behind the places, so there always are three words. A shift by 32 is none in WGSL, so it goes in two.
    let words = vec3<u32>(geometry_heap[at], geometry_heap[at + 1u], geometry_heap[at + 2u]);
    let shift = first & 31u;
    let low = (words.x >> shift) | ((words.y << 1u) << (31u - shift));
    let high = (words.y >> shift) | ((words.z << 1u) << (31u - shift));
    let behind_x = (low >> x) | ((high << 1u) << (31u - x));
    // x and y have 42 bits at most.
    let z = x + y;
    let behind_y = select((low >> (z & 31u)) | ((high << 1u) << (31u - (z & 31u))), high >> (z & 31u), z > 31u);
    let last = bits - z;
    return two_words(data + PREFIX_WORDS) + (vec3<u32>(low, behind_x, behind_y) & ((vec3<u32>(1u) << vec3<u32>(x, y, last)) - 1u));
}
fn triangle(cluster: u32, data: u32, index: u32) -> Triangle {
    let start = triangles_at(cluster, data);
    if (headers[cluster].layout_bits & CLUSTER_ONE_SLOT) != 0u {
        // 18 bits each, which lie in the next word too when they start behind bit 14.
        let shift = (index * 18u) & 31u;
        let at = start + ((index * 18u) >> 5u);
        let t = (geometry_heap[at] >> shift) | ((geometry_heap[at + u32(shift > 14u)] << 1u) << (31u - shift));
        return Triangle(vec3<u32>(t & 63u, (t >> 6u) & 63u, (t >> 12u) & 63u), (geometry_heap[data + PREFIX_WORDS + 2u] >> 16u) & 255u);
    }
    let t = geometry_heap[start + index];
    return Triangle(vec3<u32>(t & 63u, (t >> 6u) & 63u, (t >> 12u) & 63u), (t >> 18u) & 255u);
}
fn normal_of(cluster: u32, data: u32, vertex: u32) -> vec3<f32> {
    let at = attributes_at(cluster, data) + vertex * attribute_words(cluster);
    let e = unpack2x16snorm(geometry_heap[at]);
    var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    let fold = max(-n.z, 0.0);
    n.x += select(fold, -fold, n.x >= 0.0);
    n.y += select(fold, -fold, n.y >= 0.0);
    return normalize(n);
}
// Bones. An instance with a pose names a place in `instances`: `world` there is the middle and the radius of the posed mesh,
// then half its size and the most a bone stretches it, and `prev_world` the same of the last frame. `user` is the number of
// its last bone. The bones follow, whose matrices go from the mesh at rest to the posed mesh, then the shape weights if needed.
// `flags` is zero on every record. On the head, `pose`, `mesh` and `tint` locate and describe the shape weights.
/// The bones a vertex goes with, as places in `instances`, and how much, which adds up to 255.
struct Influence { bones: vec4<u32>, weights: vec4<f32> }
fn influence_of(cluster: u32, data: u32, vertex: u32, pose: u32) -> Influence {
    // The last two words a vertex has.
    let at = attributes_at(cluster, data) + (vertex + 1u) * attribute_words(cluster) - 2u;
    let bytes = vec4<u32>(0u, 8u, 16u, 24u);
    let bones = (vec4<u32>(geometry_heap[at]) >> bytes) & vec4<u32>(255u);
    // A mesh that has just come in place of another one may have more bones than the pose.
    return Influence(min(bones, vec4<u32>(instances[pose].user)) + pose + 1u, vec4<f32>((vec4<u32>(geometry_heap[at + 1u]) >> bytes) & vec4<u32>(255u)));
}
fn is_posed(cluster: u32, instance: u32) -> bool {
    if PLAIN_ONLY || (headers[cluster].layout_bits & CLUSTER_BONES) == 0u { return false; }
    let pose = instances[instance].pose;
    return pose != 0u && (instances[pose].tint & SHAPES_AT_REST) == 0u;
}
/// A sum of products that comes out the same in every shader. A compiler may turn `a * b + c` into one operation that rounds
/// once, and it decides that anew at every place. That the flags of a bone are 0 is something it can't know.
fn bone_sum(products: vec4<f32>, flags: u32) -> f32 {
    let each = bitcast<vec4<f32>>(bitcast<vec4<u32>>(products) ^ vec4<u32>(flags));
    return ((each.x + each.y) + each.z) + each.w;
}
/// Where one bone would put a point.
fn on_bone(bone: u32, p: vec4<f32>, before: bool) -> vec3<f32> {
    let flags = instances[bone].flags;
    if before {
        return vec3<f32>(bone_sum(p * instances[bone].prev_world[0], flags), bone_sum(p * instances[bone].prev_world[1], flags),
            bone_sum(p * instances[bone].prev_world[2], flags));
    }
    return vec3<f32>(bone_sum(p * instances[bone].world[0], flags), bone_sum(p * instances[bone].world[1], flags),
        bone_sum(p * instances[bone].world[2], flags));
}
/// Where the bones of an instance put a vertex, in the space of its mesh, now or in the last frame.
fn posed(cluster: u32, data: u32, vertex: u32, instance: u32, before: bool) -> vec3<f32> {
    let by = influence_of(cluster, data, vertex, instances[instance].pose);
    let p = vec4<f32>(shaped_position(cluster, data, vertex, instance, before), 1.0);
    return skin_vector(by, p, before);
}
/// The skin's affine transform for a point, or only its linear part for a direction.
fn skin_vector(by: Influence, p: vec4<f32>, before: bool) -> vec3<f32> {
    let places = transpose(mat4x3<f32>(on_bone(by.bones.x, p, before), on_bone(by.bones.y, p, before),
        on_bone(by.bones.z, p, before), on_bone(by.bones.w, p, before)));
    let shares = by.weights / 255.0;
    let flags = instances[by.bones.x].flags;
    return vec3<f32>(bone_sum(places[0] * shares, flags), bone_sum(places[1] * shares, flags), bone_sum(places[2] * shares, flags));
}
/// Where a vertex is without the wind, for whoever has no use for that.
fn placed(cluster: u32, data: u32, vertex: u32, instance: u32) -> vec3<f32> {
    if is_posed(cluster, instance) { return posed(cluster, data, vertex, instance, false); }
    return shaped_position(cluster, data, vertex, instance, false);
}
/// The normal of a vertex as the bones turn it, in the space of its mesh.
fn posed_normal(cluster: u32, data: u32, vertex: u32, instance: u32) -> vec3<f32> {
    let n = shaped_normal(cluster, data, vertex, instance);
    if !is_posed(cluster, instance) { return n; }
    let by = influence_of(cluster, data, vertex, instances[instance].pose);
    let m = instances[by.bones.x].world * by.weights.x + instances[by.bones.y].world * by.weights.y
        + instances[by.bones.z].world * by.weights.z + instances[by.bones.w].world * by.weights.w;
    let r0 = m[0].xyz / 255.0; let r1 = m[1].xyz / 255.0; let r2 = m[2].xyz / 255.0;
    // Cofactors, as in resolve.wgsl.
    let across = cross(r1, r2);
    let turned = n * mat3x3<f32>(across, cross(r2, r0), cross(r0, r1));
    let size = length(turned);
    if size < 1e-12 { return n; }
    return turned * (select(1.0, -1.0, dot(r0, across) < 0.0) / size);
}
fn uv_of(cluster: u32, data: u32, vertex: u32) -> vec2<f32> {
    let at = attributes_at(cluster, data) + vertex * attribute_words(cluster) + 1u;
    let range = heap_vec4(data + 4u);
    return range.xy + unpack2x16unorm(geometry_heap[at]) * range.zw;
}
