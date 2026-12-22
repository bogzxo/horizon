// draw.wgsl: draws clusters into pages of the atlas, by vertex pulling and with depth only. An instance of a draw
// is a pair of a visible cluster and a slot, or the draw is a list of single triangles. Goes after common.wgsl, types.wgsl, geometry.wgsl, raster.wgsl,
// resolve.wgsl, views.wgsl and store.wgsl. From raster.wgsl it takes the alpha test.
@group(0) @binding(2) var<uniform> first_pair: vec4<u32>;
@group(1) @binding(5) var<storage, read> page_pairs: array<u32>;
@group(1) @binding(6) var<storage, read> page_slots_drawn: array<Slot>;
@group(1) @binding(7) var<storage, read> drawn_order: array<u32>;

// `@invariant`, so that a cluster gives the same depths whichever of the pipelines draws it.
struct PageOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) @interpolate(flat, first) corner: vec2<u32>,        // of the page in the atlas, in pages
}
struct MaskedPageOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) @interpolate(flat, first) corner: vec2<u32>,
    @location(1) @interpolate(flat, first) material: u32,            // place in `instance_materials`
    @location(2) uv: vec2<f32>,
}

fn atlas_size() -> vec2<f32> { return vec2<f32>(vec2<u32>(shadows.columns, shadows.rows) * PAGE); }
fn corner_of(slot: u32) -> vec2<u32> { return vec2<u32>(slot % shadows.columns, slot / shadows.columns); }

/// Sets the pages that are drawn back to nothing.
@vertex
fn vs_clear(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
    let slot = drawn_order[O_DRAWN + instance];
    let at = vec2<f32>((corner_of(slot) + vec2<u32>((0x1au >> vertex) & 1u, (0x34u >> vertex) & 1u)) * PAGE) / atlas_size();
    return vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

/// A page's piece of its view, as the part of the atlas it is drawn to.
struct Window { m: mat4x4<f32>, origin: vec3<f32>, scale: vec2<f32>, offset: vec2<f32>, corner: vec2<u32>, sun: bool }
fn window_of(slot: u32) -> Window {
    let page = page_slots_drawn[slot].page - 1u;
    let view_number = view_of(page);
    let place = place_of(view_number, page);
    let corner = corner_of(slot);
    let size = atlas_size();
    let side = f32(place.z * PAGE);
    let shift = side + 2.0 * (vec2<f32>(corner * PAGE) - vec2<f32>(place.xy * PAGE));
    return Window(page_views[view_number].view_proj, page_views[view_number].origin, vec2<f32>(side) / size,
        vec2<f32>(shift.x / size.x - 1.0, 1.0 - shift.y / size.y), corner, page_views[view_number].kind == 0u);
}
/// Clip coordinates of the atlas.
fn into_atlas(window: Window, world: vec3<f32>) -> vec4<f32> {
    let clip = window.m * vec4<f32>(world - window.origin, 1.0);
    // What is nearer to the sun than its range goes flat onto the end of it.
    let z = select(clip.z, clamp(clip.z, 0.0, 1.0), window.sun);
    return vec4<f32>(clip.xy * window.scale + window.offset * clip.w, z, clip.w);
}

struct Pulled { item: GpuVisibleCluster, data: u32, corners: vec3<u32>, slot: u32, material: u32 }
fn pull_listed(place: u32) -> Pulled {
    let listed = page_pairs[first_pair.x + place];
    return pull_page(page_pairs[FAR_PAIRS + (listed >> 7u)], listed & 127u);
}
fn pull_page(pair: u32, index: u32) -> Pulled {
    var item = visible_clusters[pair & 0x7ffffu];
    item.instance &= (1u << VIEW_SHIFT) - 1u;
    let slot = pair >> 19u;
    if index >= triangle_count(item.cluster) { return Pulled(item, NONE, vec3<u32>(0u), slot, 0u); }
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, index);
    var corners = t.vertices;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u { corners = corners.xzy; }
    return Pulled(item, data, corners, slot, instances[item.instance].material_base + t.material_slot);
}
const OUTSIDE = vec4<f32>(2.0, 2.0, 0.0, 1.0);

fn whole(pulled: Pulled, corner: u32) -> PageOut {
    if pulled.data == NONE { return PageOut(OUTSIDE, vec2<u32>(0u)); }
    let window = window_of(pulled.slot);
    let world = to_world(instances[pulled.item.instance].world, position(pulled.data, pulled.corners[corner]));
    return PageOut(into_atlas(window, world), window.corner);
}
fn whole_masked(pulled: Pulled, corner: u32) -> MaskedPageOut {
    if pulled.data == NONE { return MaskedPageOut(OUTSIDE, vec2<u32>(0u), 0u, vec2<f32>(0.0)); }
    let window = window_of(pulled.slot);
    let which = pulled.corners[corner];
    let world = to_world(instances[pulled.item.instance].world, position(pulled.data, which));
    return MaskedPageOut(into_atlas(window, world), window.corner, pulled.material, uv_of(pulled.item.cluster, pulled.data, which));
}

@vertex
fn vs_page(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> PageOut {
    return whole(pull_page(page_pairs[first_pair.x + instance], vertex / 3u), vertex % 3u);
}
@vertex
fn vs_page_masked(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> MaskedPageOut {
    return whole_masked(pull_page(page_pairs[first_pair.x + instance], vertex / 3u), vertex % 3u);
}
@vertex
fn vs_page_one(@builtin(vertex_index) vertex: u32) -> PageOut {
    return whole(pull_listed(vertex / 3u), vertex % 3u);
}
@vertex
fn vs_page_one_masked(@builtin(vertex_index) vertex: u32) -> MaskedPageOut {
    return whole_masked(pull_listed(vertex / 3u), vertex % 3u);
}

// Clusters that reach far out of the page. If they were drawn whole, a floor would fill the atlas once for every
// page it touches. So only their triangles that touch the page are drawn, and one that itself reaches far is cut to
// the page and a little around it, which leaves at most seven corners.
struct Corner { clip: vec4<f32>, uv: vec2<f32> }
var<private> polygon: array<Corner, 8>;
const CUT_MARGIN = 4.0;               // texels

/// The same bits for both triangles of an edge, which name its ends the other way round.
fn cut_edge(a: Corner, b: Corner, da: f32, db: f32) -> Corner {
    let turned = a.clip.x > b.clip.x || (a.clip.x == b.clip.x && (a.clip.y > b.clip.y || (a.clip.y == b.clip.y && a.clip.w > b.clip.w)));
    if turned {
        let t = db / (db - da);
        return Corner(b.clip + (a.clip - b.clip) * t, b.uv + (a.uv - b.uv) * t);
    }
    let t = da / (da - db);
    return Corner(a.clip + (b.clip - a.clip) * t, a.uv + (b.uv - a.uv) * t);
}
/// The sides of a page and a little around it. A corner is inside where the products with its (x, y, w) are positive.
fn page_sides(corner: vec2<u32>, margin: f32) -> array<vec3<f32>, 4> {
    let size = atlas_size();
    let lo = (vec2<f32>(corner * PAGE) - margin) / size;
    let hi = (vec2<f32>((corner + 1u) * PAGE) + margin) / size;
    return array<vec3<f32>, 4>(vec3<f32>(1.0, 0.0, 1.0 - 2.0 * lo.x), vec3<f32>(-1.0, 0.0, 2.0 * hi.x - 1.0),
        vec3<f32>(0.0, -1.0, 1.0 - 2.0 * lo.y), vec3<f32>(0.0, 1.0, 2.0 * hi.y - 1.0));
}
/// Corner `wanted` of the fan that is left of a triangle. `w` of the position is -1 for none.
fn cut_triangle(corners: array<Corner, 3>, corner: vec2<u32>, wanted: u32) -> Corner {
    for (var i = 0u; i < 3u; i++) { polygon[i] = corners[i]; }
    var count = 3u;
    var sides = page_sides(corner, CUT_MARGIN);
    for (var e = 0u; e < 4u; e++) {
        let edge = sides[e];
        var next: array<Corner, 8>;
        var kept = 0u;
        for (var i = 0u; i < count; i++) {
            let a = polygon[i];
            let b = polygon[select(i + 1u, 0u, i + 1u == count)];
            let da = dot(edge, a.clip.xyw);
            let db = dot(edge, b.clip.xyw);
            if da >= 0.0 && kept < 8u { next[kept] = a; kept++; }
            if (da >= 0.0) != (db >= 0.0) && kept < 8u { next[kept] = cut_edge(a, b, da, db); kept++; }
        }
        polygon = next;
        count = kept;
        if count < 3u { return Corner(OUTSIDE, vec2<f32>(0.0)); }
    }
    let piece = wanted / 3u;
    if piece + 2u >= count { return Corner(OUTSIDE, vec2<f32>(0.0)); }
    return polygon[select(piece + wanted % 3u, 0u, wanted % 3u == 0u)];
}
fn corners_of(pulled: Pulled, window: Window, with_uv: bool) -> array<Corner, 3> {
    var corners: array<Corner, 3>;
    for (var i = 0u; i < 3u; i++) {
        let world = to_world(instances[pulled.item.instance].world, position(pulled.data, pulled.corners[i]));
        corners[i].clip = into_atlas(window, world);
        if with_uv { corners[i].uv = uv_of(pulled.item.cluster, pulled.data, pulled.corners[i]); }
    }
    return corners;
}

@vertex
fn vs_page_cut(@builtin(vertex_index) vertex: u32) -> PageOut {
    let pulled = pull_listed(vertex / 15u);
    if pulled.data == NONE { return PageOut(OUTSIDE, vec2<u32>(0u)); }
    let window = window_of(pulled.slot);
    return PageOut(cut_triangle(corners_of(pulled, window, false), window.corner, vertex % 15u).clip, window.corner);
}
@vertex
fn vs_page_cut_masked(@builtin(vertex_index) vertex: u32) -> MaskedPageOut {
    let pulled = pull_listed(vertex / 15u);
    if pulled.data == NONE { return MaskedPageOut(OUTSIDE, vec2<u32>(0u), 0u, vec2<f32>(0.0)); }
    let window = window_of(pulled.slot);
    let corner = cut_triangle(corners_of(pulled, window, true), window.corner, vertex % 15u);
    return MaskedPageOut(corner.clip, window.corner, pulled.material, corner.uv);
}

@fragment
fn fs_page(in: PageOut) {
    if any(vec2<u32>(in.clip.xy) / PAGE != in.corner) { discard; }
}
@fragment
fn fs_page_masked(in: MaskedPageOut, @builtin(front_facing) front: bool) {
    let cut = is_cut_out(in.material, front, in.uv, dpdx(in.uv), dpdy(in.uv));
    if cut || any(vec2<u32>(in.clip.xy) / PAGE != in.corner) { discard; }
}

/// Texels a triangle may reach out of its page and still be drawn whole.
const WHOLE_MARGIN = 64.0;
struct FarPairs { opaque_count: u32, masked_count: u32 }
var<workgroup> far_pairs: FarPairs;
var<workgroup> kept: array<atomic<u32>, 2>;
var<workgroup> kept_from: array<u32, 2>;

/// One workgroup for each pair whose cluster reaches far: which of its triangles touch the page, whole ones and those
/// to be cut.
@compute @workgroup_size(128)
fn cs_triangles(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        far_pairs = FarPairs(min(atomicLoad(&state[S_PAIRS + 2u]), pairs_cap(2u)), min(atomicLoad(&state[S_PAIRS + 3u]), pairs_cap(3u)));
    }
    let far = workgroupUniformLoad(&far_pairs);
    let number = group.y * ROW + group.x;
    let masked = u32(number >= far.opaque_count);
    let pair = select(number, number - far.opaque_count + OTHER_PAIRS, masked == 1u);
    var kind = NONE;
    var place = 0u;
    if number < far.opaque_count + far.masked_count {
        let pulled = pull_page(pairs[FAR_PAIRS + pair], local);
        if pulled.data != NONE {
            let window = window_of(pulled.slot);
            kind = kind_of(corners_of(pulled, window, false), window.corner);
        }
        if kind != NONE { place = atomicAdd(&kept[kind], 1u); }
    }
    workgroupBarrier();
    if local < 2u {
        let count = atomicLoad(&kept[local]);
        if count != 0u { kept_from[local] = atomicAdd(&state[S_TRIANGLES + local * 2u + masked], count); }
    }
    workgroupBarrier();
    if kind == NONE { return; }
    place += kept_from[kind];
    if place < LIST_TRIANGLES { pairs[triangles_from(kind * 2u + masked) + place] = (pair << 7u) | local; }
}
/// 0 for a triangle that can be drawn whole, 1 for one to be cut, NONE for one that doesn't touch the page.
fn kind_of(corners: array<Corner, 3>, corner: vec2<u32>) -> u32 {
    let m = mat3x3<f32>(corners[0].clip.xyw, corners[1].clip.xyw, corners[2].clip.xyw);
    var near = page_sides(corner, CUT_MARGIN);
    var far = page_sides(corner, WHOLE_MARGIN);
    var kind = 0u;
    for (var e = 0u; e < 4u; e++) {
        if all(near[e] * m < vec3<f32>(0.0)) { return NONE; }
        if any(far[e] * m < vec3<f32>(0.0)) { kind = 1u; }
    }
    // What reaches behind a light has no size there.
    if any(vec3<f32>(m[0].z, m[1].z, m[2].z) <= vec3<f32>(0.0)) { kind = 1u; }
    return kind;
}
