// draw.wgsl: draws clusters into pages of the atlas, by vertex pulling and with depth only. An instance of a draw
// is a pair of a visible cluster and a slot, or the draw is a list of single triangles. Goes after common.wgsl, types.wgsl, geometry.wgsl, raster.wgsl,
// resolve.wgsl, views.wgsl and store.wgsl. From raster.wgsl it takes the alpha test.
/// Where a list starts, and 1 behind it when it goes backwards, as those under the movers do.
@group(0) @binding(2) var<uniform> first_pair: vec4<u32>;
fn listed_at(number: u32) -> u32 { return select(first_pair.x + number, first_pair.x - number, first_pair.y != 0u); }
@group(1) @binding(5) var<storage, read> page_pairs: array<u32>;
@group(1) @binding(6) var<storage, read> page_slots_drawn: array<Slot>;
@group(1) @binding(7) var<storage, read> drawn_order: array<u32>;
@group(1) @binding(8) var tiles_from: texture_depth_2d;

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
    @location(3) @interpolate(flat, first) phase: u32,
}

/// Texels of the atlas, or of the one under the movers.
fn atlas_size(under: bool) -> vec2<f32> {
    return vec2<f32>(select(vec2<u32>(shadows.columns, shadows.rows), vec2<u32>(shadows.under_columns, shadows.under_rows), under) * PAGE);
}
/// Where the plants of a slot are drawn, in pages: a place of their own, or among the rest when there is none.
fn corner_of_plants(slot: u32) -> vec2<u32> {
    let place = page_slots_drawn[SWAY_OF + slot].page;
    let at = select(place - 1u, slot, place == 0u);
    return vec2<u32>(at % shadows.columns, at / shadows.columns);
}
fn corner_of(slot: u32, under: bool) -> vec2<u32> {
    if !under { return vec2<u32>(slot % shadows.columns, slot / shadows.columns); }
    let place = under_in(page_slots_drawn[slot]) - 1u;
    return vec2<u32>(place % shadows.under_columns, place / shadows.under_columns);
}

/// A square over a page, or none when the page isn't drawn in one of these ways, a bit for each DRAW_.
fn tile(vertex: u32, instance: u32, ways: u32, under: bool) -> vec4<f32> {
    let entry = drawn_order[O_DRAWN + instance];
    if ((ways >> (entry >> 12u)) & 1u) == 0u { return OUTSIDE; }
    let corner = corner_of(entry & 4095u, under) + vec2<u32>((0x1au >> vertex) & 1u, (0x34u >> vertex) & 1u);
    let at = vec2<f32>(corner * PAGE) / atlas_size(under);
    return vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}
/// Set pages back to nothing.
@vertex
fn vs_clear(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
    return tile(vertex, instance, 1u << DRAW_WHOLE, false);
}
/// The same for the places of plants that are drawn.
@vertex
fn vs_clear_plants(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
    let entry = drawn_order[O_DRAWN + instance];
    let slot = entry & 4095u;
    let is_still = (((1u << DRAW_WHOLE) | (1u << DRAW_BUILD)) >> (entry >> 12u)) & 1u;
    if is_still == 0u || page_slots_drawn[SWAY_OF + slot].page == 0u { return OUTSIDE; }
    let corner = corner_of_plants(slot) + vec2<u32>((0x1au >> vertex) & 1u, (0x34u >> vertex) & 1u);
    let at = vec2<f32>(corner * PAGE) / atlas_size(false);
    return vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}
@vertex
fn vs_clear_under(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
    return tile(vertex, instance, 1u << DRAW_BUILD, true);
}
/// Copy pages from one atlas to the other. WebGPU copies depth only as a whole texture.
struct TileOut { @builtin(position) clip: vec4<f32>, @location(0) @interpolate(flat, first) by: vec2<i32> }
fn tile_from(vertex: u32, instance: u32, ways: u32, under: bool) -> TileOut {
    let clip = tile(vertex, instance, ways, under);
    if clip.x > 1.0 { return TileOut(clip, vec2<i32>(0)); }
    let slot = drawn_order[O_DRAWN + instance] & 4095u;
    return TileOut(clip, (vec2<i32>(corner_of(slot, !under)) - vec2<i32>(corner_of(slot, under))) * i32(PAGE));
}
@vertex
fn vs_fill(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> TileOut {
    return tile_from(vertex, instance, 1u << DRAW_FILL, true);
}
@vertex
fn vs_over(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> TileOut {
    return tile_from(vertex, instance, (1u << DRAW_OVER) | (1u << DRAW_BUILD) | (1u << DRAW_FILL), false);
}
@fragment
fn fs_tile(in: TileOut) -> @builtin(frag_depth) f32 {
    return textureLoad(tiles_from, vec2<i32>(in.clip.xy) + in.by, 0);
}

/// A page's piece of its view, as the part of an atlas it is drawn to.
struct Window { m: mat4x4<f32>, origin: vec3<f32>, scale: vec2<f32>, offset: vec2<f32>, corner: vec2<u32>, sun: bool, size: vec2<f32> }
fn window_of(pulled: Pulled) -> Window {
    let page = page_slots_drawn[pulled.slot].page - 1u;
    let view_number = view_of(page);
    let place = place_of(view_number, page);
    var corner = corner_of(pulled.slot, pulled.under);
    if pulled.sways { corner = corner_of_plants(pulled.slot); }
    let size = atlas_size(pulled.under);
    let side = f32(place.z * PAGE);
    let shift = side + 2.0 * (vec2<f32>(corner * PAGE) - vec2<f32>(place.xy * PAGE));
    return Window(page_views[view_number].view_proj, page_views[view_number].origin, vec2<f32>(side) / size,
        vec2<f32>(shift.x / size.x - 1.0, 1.0 - shift.y / size.y), corner, page_views[view_number].kind == 0u, size);
}
/// Clip coordinates of the atlas.
fn into_atlas(window: Window, world: vec3<f32>) -> vec4<f32> {
    let clip = window.m * vec4<f32>(world - window.origin, 1.0);
    // What is nearer to the sun than its range goes flat onto the end of it.
    let z = select(clip.z, clamp(clip.z, 0.0, 1.0), window.sun);
    return vec4<f32>(clip.xy * window.scale + window.offset * clip.w, z, clip.w);
}

struct Pulled { item: GpuVisibleCluster, data: u32, corners: vec3<u32>, slot: u32, material: u32, under: bool, sways: bool }
fn pull_listed(place: u32) -> Pulled {
    let listed = page_pairs[listed_at(place)];
    return pull_page(page_pairs[FAR_PAIRS + (listed >> 7u)], listed & 127u);
}
fn pull_page(pair: u32, index: u32) -> Pulled {
    var item = visible_clusters[pair & 0x7ffffu];
    let aim = aim_in(item.instance);
    let moves = (item.instance & MOVER) != 0u;
    item.instance &= (1u << VIEW_SHIFT) - 1u;
    let slot = (pair & ~PAIR_UNDER) >> PAIR_SLOT;
    // Plants are only drawn under the movers when they have no place of their own.
    let under = (pair & PAIR_UNDER) != 0u;
    let sways = !under && !moves && wind_in_page(aim) && (instances[item.instance].flags & INSTANCE_SWAYS) != 0u
        && (headers[item.cluster].layout_bits & CLUSTER_SWAYS) != 0u;
    if (page_slots_drawn[slot].state & SLOT_DRAWN) == 0u || index >= triangle_count(item.cluster) { return Pulled(item, NONE, vec3<u32>(0u), slot, 0u, under, sways); }
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, index);
    var corners = t.vertices;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u { corners = corners.xzy; }
    return Pulled(item, data, corners, slot, instances[item.instance].material_base + t.material_slot, under, sways);
}
const OUTSIDE = vec4<f32>(2.0, 2.0, 0.0, 1.0);

fn whole(pulled: Pulled, corner: u32) -> PageOut {
    if pulled.data == NONE { return PageOut(OUTSIDE, vec2<u32>(0u)); }
    let window = window_of(pulled);
    let world = to_world(instances[pulled.item.instance].world, placed(pulled.item.cluster, pulled.data, pulled.corners[corner], pulled.item.instance));
    return PageOut(into_atlas(window, world), window.corner);
}
fn page_phase(index: u32) -> u32 {
    let flags = instances[index].flags;
    let phase = caster_phase(flags, instances[index].user);
    return phase | select(0u, 512u, phase != 0u && (flags & INSTANCE_NO_HOLES) != 0u);
}
fn whole_masked(pulled: Pulled, corner: u32) -> MaskedPageOut {
    if pulled.data == NONE { return MaskedPageOut(OUTSIDE, vec2<u32>(0u), 0u, vec2<f32>(0.0), 0u); }
    let window = window_of(pulled);
    let which = pulled.corners[corner];
    let world = to_world(instances[pulled.item.instance].world, placed(pulled.item.cluster, pulled.data, which, pulled.item.instance));
    return MaskedPageOut(into_atlas(window, world), window.corner, pulled.material, uv_of(pulled.item.cluster, pulled.data, which), page_phase(pulled.item.instance));
}

@vertex
fn vs_page(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> PageOut {
    return whole(pull_page(page_pairs[listed_at(instance)], vertex / 3u), vertex % 3u);
}
/// Of a cluster that lies wholly inside its page. No fragment shader has to throw anything away, so the depth can be written before
/// one would run.
@vertex
fn vs_page_inside(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) @invariant vec4<f32> {
    return whole(pull_page(page_pairs[listed_at(instance)], vertex / 3u), vertex % 3u).clip;
}
@vertex
fn vs_page_masked(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> MaskedPageOut {
    return whole_masked(pull_page(page_pairs[listed_at(instance)], vertex / 3u), vertex % 3u);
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
fn page_sides(window: Window, margin: f32) -> array<vec3<f32>, 4> {
    let size = window.size;
    let corner = window.corner;
    let lo = (vec2<f32>(corner * PAGE) - margin) / size;
    let hi = (vec2<f32>((corner + 1u) * PAGE) + margin) / size;
    return array<vec3<f32>, 4>(vec3<f32>(1.0, 0.0, 1.0 - 2.0 * lo.x), vec3<f32>(-1.0, 0.0, 2.0 * hi.x - 1.0),
        vec3<f32>(0.0, -1.0, 1.0 - 2.0 * lo.y), vec3<f32>(0.0, 1.0, 2.0 * hi.y - 1.0));
}
/// Corner `wanted` of the fan that is left of a triangle. `w` of the position is -1 for none.
fn cut_triangle(corners: array<Corner, 3>, window: Window, wanted: u32) -> Corner {
    for (var i = 0u; i < 3u; i++) { polygon[i] = corners[i]; }
    var count = 3u;
    var sides = page_sides(window, CUT_MARGIN);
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
        let world = to_world(instances[pulled.item.instance].world, placed(pulled.item.cluster, pulled.data, pulled.corners[i], pulled.item.instance));
        corners[i].clip = into_atlas(window, world);
        if with_uv { corners[i].uv = uv_of(pulled.item.cluster, pulled.data, pulled.corners[i]); }
    }
    return corners;
}

@vertex
fn vs_page_cut(@builtin(vertex_index) vertex: u32) -> PageOut {
    let pulled = pull_listed(vertex / 15u);
    if pulled.data == NONE { return PageOut(OUTSIDE, vec2<u32>(0u)); }
    let window = window_of(pulled);
    return PageOut(cut_triangle(corners_of(pulled, window, false), window, vertex % 15u).clip, window.corner);
}
@vertex
fn vs_page_cut_masked(@builtin(vertex_index) vertex: u32) -> MaskedPageOut {
    let pulled = pull_listed(vertex / 15u);
    if pulled.data == NONE { return MaskedPageOut(OUTSIDE, vec2<u32>(0u), 0u, vec2<f32>(0.0), 0u); }
    let window = window_of(pulled);
    let corner = cut_triangle(corners_of(pulled, window, true), window, vertex % 15u);
    return MaskedPageOut(corner.clip, window.corner, pulled.material, corner.uv, page_phase(pulled.item.instance));
}

@fragment
fn fs_page(in: PageOut) {
    if any(vec2<u32>(in.clip.xy) / PAGE != in.corner) { discard; }
}
@fragment
fn fs_page_masked(in: MaskedPageOut, @builtin(front_facing) front: bool) {
    let cut = is_cut_out(in.material, front, in.uv, dpdx(in.uv), dpdy(in.uv));
    let pixel = vec2<u32>(in.clip.xy);
    if (cut && (in.phase & 512u) == 0u) || any(pixel / PAGE != in.corner) { discard; }
    if TRIAL_CASTER_FADE != 0u && in.phase != 0u {
        // Use the texel within the page. A slot move or a separate wind
        // atlas must give the same decision, including at every depth.
        let local = vec2<f32>(pixel % vec2<u32>(PAGE));
        let rank = fract(52.9829189 * fract(dot(local, vec2<f32>(0.06711056, 0.00583715))));
        let age = f32((in.phase >> 1u) & 7u);
        if (rank * 6.0 < age) != ((in.phase & 256u) != 0u) { discard; }
    }
}

/// Texels a triangle may reach out of its page and still be drawn whole.
const WHOLE_MARGIN = 64.0;
struct FarPairs { over: vec2<u32>, under: vec2<u32> }     // of each opaque ones and masked ones
var<workgroup> far_pairs: FarPairs;
var<workgroup> kept: array<atomic<u32>, 2>;
var<workgroup> kept_from: array<u32, 2>;

/// One workgroup for each pair whose cluster reaches far: which of its triangles touch the page, whole ones and those
/// to be cut.
@compute @workgroup_size(128)
fn cs_triangles(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        far_pairs.over = min(vec2<u32>(atomicLoad(&state[S_PAIRS + 2u]), atomicLoad(&state[S_PAIRS + 3u])), vec2<u32>(OTHER_PAIRS));
        far_pairs.under = min(vec2<u32>(atomicLoad(&state[S_UNDER_PAIRS + 2u]), atomicLoad(&state[S_UNDER_PAIRS + 3u])), vec2<u32>(OTHER_PAIRS));
    }
    let far = workgroupUniformLoad(&far_pairs);
    var number = group.y * ROW + group.x;
    let over = far.over.x + far.over.y;
    let under = number >= over;
    if under { number -= over; }
    let counts = select(far.over, far.under, under);
    let masked = u32(number >= counts.x);
    if masked == 1u { number -= counts.x; }
    let pair = masked * OTHER_PAIRS + select(number, OTHER_PAIRS - 1u - number, under);
    var kind = NONE;
    var place = 0u;
    if number < select(counts.x, counts.y, masked == 1u) {
        let pulled = pull_page(pairs[FAR_PAIRS + pair], local);
        if pulled.data != NONE {
            let window = window_of(pulled);
            kind = kind_of(corners_of(pulled, window, false), window);
        }
        if kind != NONE { place = atomicAdd(&kept[kind], 1u); }
    }
    workgroupBarrier();
    if local < 2u {
        let count = atomicLoad(&kept[local]);
        if count != 0u { kept_from[local] = atomicAdd(&state[select(S_TRIANGLES, S_UNDER_TRIANGLES, under) + local * 2u + masked], count); }
    }
    workgroupBarrier();
    if kind == NONE { return; }
    place += kept_from[kind];
    if place < LIST_TRIANGLES {
        pairs[triangles_from(kind * 2u + masked) + select(place, LIST_TRIANGLES - 1u - place, under)] = (pair << 7u) | local;
    } else {
        lost_pair((pairs[FAR_PAIRS + pair] & ~PAIR_UNDER) >> PAIR_SLOT);
    }
}
/// 0 for a triangle that can be drawn whole, 1 for one to be cut, NONE for one that doesn't touch the page.
fn kind_of(corners: array<Corner, 3>, window: Window) -> u32 {
    let m = mat3x3<f32>(corners[0].clip.xyw, corners[1].clip.xyw, corners[2].clip.xyw);
    var near = page_sides(window, CUT_MARGIN);
    var far = page_sides(window, WHOLE_MARGIN);
    var kind = 0u;
    for (var e = 0u; e < 4u; e++) {
        if all(near[e] * m < vec3<f32>(0.0)) { return NONE; }
        if any(far[e] * m < vec3<f32>(0.0)) { kind = 1u; }
    }
    // What reaches behind a light has no size there.
    if any(vec3<f32>(m[0].z, m[1].z, m[2].z) <= vec3<f32>(0.0)) { kind = 1u; }
    return kind;
}
