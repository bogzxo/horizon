// software.wgsl: the compute rasteriser for small clusters (plan section 5.5). One workgroup draws one
// cluster. Those of bricks are drawn by brick.wgsl. `plot` comes from one of software64.wgsl, software64_texture.wgsl and software32.wgsl.
//
// Pixels are kept from frame to frame and are not cleared. Each carries the epoch in which it was written, and
// a newer epoch beats everything older. A depth from 0 to 1 needs 30 bits and a triangle 27, which leaves the
// top bits of each word for the epoch.
const MARGIN_DEPTH: f32 = 0.999755859375;         // 1 - 1/4096: behind the neighbour, in front of what it hides
/// Rounding errors of a corner's place, as a share of it. With products and sums joined in another order than the
/// hardware's, 21 holes were left in 58 million pixels at 0, 2 at 2^-22 and none from 2^-21.
const SNAP_DOUBT: f32 = 0.000000476837158203125;  // 2^-21
/// Pixels beside the first one from which on a row of a triangle's box looks for its own beginning and end.
const WIDE_BOX = 4;
struct SoftwareParams { bin: u32, second_pass: u32, phase: u32, epoch: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> raster: SoftwareParams;
const TRIAL_GROVE_COMPACT = 0u;
const TRIAL_BRICK_READS = 1.0;
@group(1) @binding(5) var<storage, read> raster_list: array<u32>;
fn packed_start() -> u32 { return arrayLength(&raster_list) - VISIBLE_CAP - 4u; }
fn listed_cluster(index: u32) -> u32 { return raster_list[index]; }
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;

// One record per slot, as cutout_slot in raster/software.rs. Only plant
// clusters with all slots in this table may arrive here with holes.
const TRIAL_CUTOUT_PX = 48.0;
struct Cutout { scale: vec2<f32>, alpha: f32, cutoff: f32, map: u32, flags: u32, shader_class: u32, pad: u32 }
@group(0) @binding(2) var<uniform> cutouts: array<Cutout, 2048>;
var<workgroup> clips: array<vec4<f32>, 64>;
var<workgroup> texcoords: array<vec2<f32>, 64>;

/// Interpolate before snapping, as in the hardware pixel shader. A sample
/// spans the same mip footprint even when no neighbour hits this triangle.
fn leaf_covers(pixel: vec2<u32>, v: vec3<u32>, slot: u32) -> bool {
    let m = cutouts[slot];
    if m.cutoff <= 0.0 { return true; }
    let l = barycentrics(clips[v.x], clips[v.y], clips[v.z], ndc_of(pixel), view.viewport.zw);
    let uv = mat3x2<f32>(texcoords[v.x], texcoords[v.y], texcoords[v.z]);
    let alpha = sample_map(COLOR_MAP, m.map, (uv * l.value) * m.scale, (uv * l.ddx) * m.scale,
        (uv * l.ddy) * m.scale, vec4<f32>(1.0)).a;
    return alpha * m.alpha >= m.cutoff;
}

var<workgroup> corners: array<vec4<f32>, 64>;     // snapped x, y in 1/256 px, y down; depth; `other_step`
var<workgroup> edges: array<atomic<u32>, 128>;    // 64 by 64 bits: a triangle goes from this corner to that one

fn add_edge(from_corner: u32, to_corner: u32) {
    atomicOr(&edges[from_corner * 2u + (to_corner >> 5u)], 1u << (to_corner & 31u));
}
/// Whether no other triangle of the cluster lies across this edge. There the neighbour may be drawn by the
/// hardware, which may have put a corner in doubt 1/256 px away, and a pixel centre could fall between the two.
fn open_edge(from_corner: u32, to_corner: u32) -> bool {
    return (atomicLoad(&edges[to_corner * 2u + (from_corner >> 5u)]) & (1u << (from_corner & 31u))) == 0u;
}
/// How far the line from `a` to `b` moves away from its triangle, in units of `edge`, if the corners in doubt
/// take the other step.
fn reach(a: vec4<f32>, b: vec4<f32>) -> i32 {
    let d = vec2<i32>(b.xy) - vec2<i32>(a.xy);
    let out_a = max(vec2<i32>(d.y, -d.x) * other_step(a), vec2<i32>(0));
    let out_b = max(vec2<i32>(d.y, -d.x) * other_step(b), vec2<i32>(0));
    let most = max(out_a.x + out_a.y, out_b.x + out_b.y);
    return select(0, most + 2, most > 0);
}
fn other_step(corner: vec4<f32>) -> vec2<i32> { let w = u32(corner.w); return vec2<i32>(vec2<u32>(w & 3u, w >> 2u)) - 1; }

fn edge(a: vec2<i32>, b: vec2<i32>, p: vec2<i32>) -> i32 { return (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x); }
/// Top-left rule, for corners that go clockwise on a screen with y down: a pixel centre on an edge that two
/// triangles share belongs to one of them.
fn bias(a: vec2<i32>, b: vec2<i32>) -> i32 {
    let d = b - a;
    return select(-1, 0, d.y < 0 || (d.y == 0 && d.x > 0));
}

// A corner has to land on the hardware's place to the last bit, or thousands of borders would show it. So this
// repeats what the hardware does in its order: found by trial on an RTX 3060, where not one of 16 million
// pixels of a wavy ground differs. Elsewhere a corner may land one step off: see `open_edge`.

/// Whether the backend's compiler joins the products and sums of `to_world` in the vertex and mesh shaders.
override FUSED_WORLD: bool = false;

/// A product that stays one of its own. A compiler may turn `a * b + c` into one operation that rounds once, and
/// NVIDIA's Vulkan driver swaps in such code while a program runs. The hardware raster is kept from it by
/// `@invariant`. Here only the uniform knows that `bin` is the software bin, so nobody can leave this out.
fn exact(product: vec4<f32>) -> vec4<f32> {
    return bitcast<vec4<f32>>(bitcast<vec4<u32>>(product) ^ vec4<u32>(raster.bin ^ BIN_SOFTWARE));
}
fn total(products: vec4<f32>) -> f32 {
    let each = exact(products);
    return ((each.x + each.y) + each.z) + each.w;
}
/// The quotient rounded to the nearest, whatever step the driver's own division takes. Between runs that step
/// changes too.
fn divide(a: vec2<f32>, b: f32) -> vec2<f32> {
    let rough = 1.0 / b;
    let inverse = fma(fma(-rough, b, 1.0), rough, rough);
    let near = exact(vec4<f32>(a * inverse, 0.0, 0.0)).xy;
    return fma(fma(-near, vec2<f32>(b), a), vec2<f32>(inverse), near);
}
fn world_row(p: vec3<f32>, row: vec4<f32>) -> f32 {
    let products = vec4<f32>(p, 1.0) * row;
    if FUSED_WORLD { return fma(p.z, row.z, fma(p.y, row.y, exact(products).x)) + row.w; }
    return total(products);
}
/// The position that `vs_visibility` and `ms_visibility` give.
fn clip_position(rows: mat3x4<f32>, p: vec3<f32>) -> vec4<f32> {
    let world = vec3<f32>(world_row(p, rows[0]), world_row(p, rows[1]), world_row(p, rows[2])) - view.camera_pos;
    let m = transpose(view.view_proj);
    let at = vec4<f32>(world, 1.0);
    return vec4<f32>(total(m[0] * at), total(m[1] * at), total(m[2] * at), total(m[3] * at));
}
/// The nearest 1/256 px. The last number is for `other_step`: which step other hardware may have taken, along x
/// and along y.
fn snap(clip: vec4<f32>) -> vec3<f32> {
    let half = view.viewport.xy * 0.5;
    let scaled = exact(vec4<f32>(clip.xy * vec2<f32>(half.x, -half.y), 0.0, 0.0));
    let steps = (exact(scaled * exact(vec4<f32>(1.0 / clip.w))).xy + half) * 256.0;
    let snapped = round(steps);
    let doubt = abs(steps - snapped) > 0.5 - SNAP_DOUBT * (abs(steps) + half * 256.0);
    let other = select(vec2<f32>(0.0), sign(steps - snapped), doubt) + 1.0;
    return vec3<f32>(snapped, other.x + other.y * 4.0);
}

fn compact_brick(index: u32, local: u32) {
    let head = packed_start();
    if index >= listed_cluster(head + 1u) { return; }
    let code = listed_cluster(head - 16u * VISIBLE_CAP + index);
    if (code & (1u << ((local >> 2u) & 1u))) == 0u { return; }
    let at = code >> 6u;
    let lane = (((code >> 2u) & 15u) << 3u) | (local & 7u);
    draw_bricks(at, visible_clusters[at], lane);
}

// The compact list has no triangles. This entry needs neither shared
// triangle storage nor an offset past a variable number of groups.
@compute @workgroup_size(128)
fn cs_splats(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    compact_brick((group.y * 128u + group.x) * 16u + (local >> 3u), local);
}

@compute @workgroup_size(128)
fn cs_software(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    // Rows of 128 groups, and the last row is seldom full.
    let latched = counters[C_RASTER_P1 + BIN_SOFTWARE];
    let second = raster.second_pass == 1u;
    let offset = group.y * 128u + group.x;
    var visible = NONE;
    if TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u {
        let head = packed_start();
        let triangles = listed_cluster(head);
        if offset >= triangles {
            if TRIAL_SPLAT_DRAW == 0u {
                compact_brick((offset - triangles) * 16u + (local >> 3u), local);
            }
            return;
        }
        visible = listed_cluster(head + 4u + offset);
    } else if second && (view.flags & VIEW_BRICK_PACK) != 0u {
        let head = packed_start();
        if offset >= listed_cluster(head + 3u) { return; }
        visible = listed_cluster(head + 4u + offset);
    } else {
        let entry = select(0u, latched, second) + offset;
        if entry >= select(latched, counters[C_RASTER + BIN_SOFTWARE], second) { return; }
        visible = listed_cluster(BIN_SOFTWARE * VISIBLE_CAP + entry);
    }
    let item = visible_clusters[visible];
    if has_bricks(item.cluster) {
        if (view.flags & VIEW_BRICK_RETRY) != 0u || (second && (view.flags & VIEW_BRICK_DEPTH) != 0u) {
            let keep = listed_cluster(BRICK_MASKS + visible);
            if (keep & (1u << (local >> 2u))) == 0u { return; }
        }
        draw_bricks(visible, item, local);
        return;
    }
    let data = cluster_data(item.cluster);
    let flags = instances[item.instance].flags;
    let both_sides = (headers[item.cluster].layout_bits & CLUSTER_MASKED) != 0u || (flags & INSTANCE_FORCE_MASKED) != 0u;
    let cut = TRIAL_CUTOUT_PX > 0.0 && both_sides && (flags & INSTANCE_NO_HOLES) == 0u;
    atomicStore(&edges[local], 0u);
    if local < vertex_count(item.cluster) {
        let clip = clip_position(instances[item.instance].world, bent(item.cluster, data, local, item.instance, false));
        if cut {
            clips[local] = clip;
            texcoords[local] = uv_of(item.cluster, data, local);
        }
        let snapped = snap(clip);
        corners[local] = vec4<f32>(snapped.xy, divide(clip.zz, clip.w).x, snapped.z);
    }
    workgroupBarrier();

    let drawn = local < triangle_count(item.cluster);
    var v = vec3<u32>(0u);
    var slot = 0u;
    if drawn {
        let t = triangle(item.cluster, data, local);
        v = t.vertices;
        slot = instances[item.instance].material_base + t.material_slot;
        add_edge(v.x, v.y); add_edge(v.y, v.z); add_edge(v.z, v.x);
    }
    workgroupBarrier();

    if !drawn || (both_sides && is_strands(item.instance, slot - instances[item.instance].material_base)) { return; }
    let given = v;
    // Counter-clockwise faces have a negative area once y points down, so two corners trade places.
    var turned = (flags & INSTANCE_MIRRORED) == 0u;
    if turned { v = v.xzy; }
    var area = edge(vec2<i32>(corners[v.x].xy), vec2<i32>(corners[v.y].xy), vec2<i32>(corners[v.z].xy));
    // As in is_cut_out of raster.wgsl. Glass draws later, one-sided
    // triangles in mixed clusters still hide their backs.
    if cut && ((cutouts[slot].shader_class & 15u) == 4u ||
        (area < 0 && (cutouts[slot].flags & MATERIAL_TWO_SIDED) == 0u)) { return; }
    if both_sides && area < 0 { area = -area; v = v.xzy; turned = !turned; }
    let pa = corners[v.x]; let pb = corners[v.y]; let pc = corners[v.z];
    let a = vec2<i32>(pa.xy); let b = vec2<i32>(pb.xy); let c = vec2<i32>(pc.xy);
    if area < 0 { return; }
    // The first and the last pixel centre inside, or not more than 1/256 px outside.
    let lo = max((min(a, min(b, c)) + 126) >> vec2<u32>(8u), vec2<i32>(0));
    let hi = min((max(a, max(b, c)) - 127) >> vec2<u32>(8u), vec2<i32>(view.viewport.xy) - 1);
    if any(lo > hi) { return; }
    // Most triangles are gone by now. In the order of `inside` below: across from the first corner, from the second, from
    // the third.
    var is_open = vec3<bool>(open_edge(given.y, given.z), open_edge(given.z, given.x), open_edge(given.x, given.y));
    if turned { is_open = is_open.xzy; }
    if area == 0 && !any(is_open) { return; }

    // How far a pixel is inside each edge, less one unit on the edges whose pixels belong to the neighbour.
    let owed = vec3<i32>(bias(b, c), bias(c, a), bias(a, b));
    let margin = select(owed, max(owed, vec3<i32>(reach(pb, pc), reach(pc, pa), reach(pa, pb))), is_open);
    let start = lo * 256 + 128;
    var row = vec3<i32>(edge(b, c, start), edge(c, a, start), edge(a, b, start)) + margin;
    let right = vec3<i32>(b.y - c.y, c.y - a.y, a.y - b.y) * 256;
    let down = vec3<i32>(c.x - b.x, a.x - c.x, b.x - a.x) * 256;
    // Depth after division by w is linear on the screen. Rounding may not take it out of the triangle's own
    // range: below 0 it would beat everything.
    let nearest = max(pa.z, max(pb.z, pc.z));
    let farthest = min(pa.z, min(pb.z, pc.z));
    let slope = divide(vec2<f32>(pb.z - pa.z, pc.z - pa.z), f32(max(area, 1)));
    let payload = ((visible + 1u) << 7u) | local;
    let left = left_to_bricks(item.cluster, item.instance);
    // Half of a wide box and more is beside its triangle. So a row begins and ends where the edges cross it, with a little room
    // for rounding, because the test of each pixel decides.
    let wide = hi.x - lo.x;
    let across = 1.0 / vec3<f32>(select(right, vec3<i32>(1), right == vec3<i32>(0)));
    for (var y = lo.y; y <= hi.y; y++) {
        var skipped = 0;
        var last = wide;
        if wide >= WIDE_BOX {
            let crossing = -vec3<f32>(row) * across;
            let from_left = select(vec3<f32>(0.0), crossing, right > vec3<i32>(0));
            let from_right = select(vec3<f32>(f32(wide)), crossing, right < vec3<i32>(0));
            skipped = i32(ceil(clamp(max(from_left.x, max(from_left.y, from_left.z)) - 0.01, 0.0, f32(wide + 1))));
            last = i32(floor(clamp(min(from_right.x, min(from_right.y, from_right.z)) + 0.01, -1.0, f32(wide))));
        }
        var inside = row + right * skipped;
        for (var x = lo.x + skipped; x <= lo.x + last; x++) {
            if (inside.x | inside.y | inside.z) >= 0 && (left == 0.0 || keeps_pixel(left, vec2<i32>(x, y))) {
                let from_edge = inside - margin;
                let steps = exact(vec4<f32>(vec2<f32>(from_edge.yz) * slope, 0.0, 0.0));
                var depth = clamp(pa.z + (steps.x + steps.y), farthest, nearest);
                // A pixel in the margin is the neighbour's, and shows only if the neighbour missed it.
                let owned = from_edge + owed;
                if area == 0 || (owned.x | owned.y | owned.z) < 0 { depth *= MARGIN_DEPTH; }
                let pixel = vec2<u32>(vec2<i32>(x, y));
                if !cut || leaf_covers(pixel, v, slot) { plot(pixel, bitcast<u32>(depth), payload); }
            }
            inside += right;
        }
        row += down;
    }
}
