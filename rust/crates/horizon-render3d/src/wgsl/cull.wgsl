// cull.wgsl: cs_instance_cull, cs_node_cull and cs_cluster_cull (plan section 5.2).
//
// Every test here may keep something that cannot be seen, and must never drop something that can. The
// boxes are therefore a little larger than exact arithmetic would make them, see world_box().
//
// What it culls for comes from another file, which goes in front of this one: `view`, `occluded`, and `enter` and
// `leave`, which every work item passes when it comes out of a queue and when it goes into a list. The camera's
// is cull/camera.wgsl. The shadow pages have their own, for many views in one run.
struct CullParams {                   // 16 bytes, dynamic offset, written once when the pipelines are made
    pass_index: u32, src_region: u32, src_count: u32, dst_count: u32,
}
struct GpuDispatchArgs { x: atomic<u32>, y: u32, z: u32, pad: u32 }

@group(0) @binding(2) var<uniform> params: CullParams;
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> meshes: array<GpuMesh>;
@group(1) @binding(2) var<storage, read> bvh_nodes: array<GpuBvhNode>;
@group(1) @binding(3) var<storage, read> headers: array<GpuClusterHeader>;
@group(1) @binding(4) var<storage, read_write> page_table: array<atomic<u32>>;  // where pages start, then stamps
@group(2) @binding(0) var<storage, read_write> work_queue: array<GpuWorkItem>;  // four regions
@group(2) @binding(1) var<storage, read_write> cluster_queue: array<GpuWorkItem>;  // one region a pass
@group(2) @binding(2) var<storage, read_write> counters: array<atomic<u32>, 64>;
@group(2) @binding(3) var<storage, read_write> next_args: array<GpuDispatchArgs, 32>;
@group(2) @binding(4) var<storage, read_write> visible_clusters: array<GpuVisibleCluster>;
@group(2) @binding(5) var<storage, read_write> raster_list: array<u32>;         // one region a bin
@group(2) @binding(6) var<storage, read_write> requests: array<vec2<u32>>;

// Regions 0 and 1 of the work queue hold the levels in turn.
const REGION_SEEDS = 2u; const REGION_OCCLUDED = 3u;
// The bits of C_OVERFLOW.
const OVERFLOW_NODES = 1u; const OVERFLOW_CLUSTERS = 2u; const OVERFLOW_VISIBLE = 4u;

/// How far a transformed point may be off, as a share of the numbers it was made from. A vertex and the
/// box around it each round a few times by 2^-24.
const ROUNDING = 1e-6;
/// Rasterisers move vertices onto a grid of 1/256 pixel. This is more than that and the rounding before it.
const SNAP_PX = 0.015625;

/// Relative to a camera. The extent holds the rounding of whatever is drawn inside.
struct WorldBox { center: vec3<f32>, extent: vec3<f32> }

fn translation(m: mat3x4<f32>) -> vec3<f32> { return vec3<f32>(m[0].w, m[1].w, m[2].w); }

fn world_box(m: mat3x4<f32>, camera: vec3<f32>, center: vec3<f32>, extent: vec3<f32>) -> WorldBox {
    let size = to_world_extent(m, abs(center) + extent) + abs(translation(m)) + abs(camera);
    return WorldBox(to_world(m, center) - camera, to_world_extent(m, extent) + size * ROUNDING);
}

/// A product that stays one of its own. A compiler may turn `a * b + c` into one operation that rounds once, and it
/// decides that anew at every place. That there are only two passes is something nobody but the uniform knows.
fn exact(product: vec4<f32>) -> vec4<f32> {
    return bitcast<vec4<f32>>(bitcast<vec4<u32>>(product) ^ vec4<u32>(params.pass_index >> 1u));
}
/// The distance between the camera and the middle of a sphere.
fn camera_distance(sphere: vec4<f32>, world: mat3x4<f32>) -> f32 {
    let p = vec4<f32>(sphere.xyz, 1.0);
    let x = exact(world[0] * p);
    let y = exact(world[1] * p);
    let z = exact(world[2] * p);
    let away = ((vec3<f32>(x.x, y.x, z.x) + vec3<f32>(x.y, y.y, z.y)) + vec3<f32>(x.z, y.z, z.z)) + vec3<f32>(x.w, y.w, z.w)
        - cut_origin();
    let squares = exact(vec4<f32>(away * away, 0.0));
    return sqrt((squares.x + squares.y) + squares.z);
}

/// What the bones of a figure tell of its clusters. 0: nothing, all are where the whole figure is. 1: where each is, for culling.
/// 2: also how near each group is, for the level of detail.
const TRIAL_POSE_ROOMS = 2u;
const OWN_ROOMS = 0u; const FROM_ROOMS = 1u; const INTO_ROOMS = 2u;

/// An entry of the table that lies behind the headers of a mesh with bones, six in the place of one header, see
/// horizon-nanite/src/rooms.rs.
fn room_entry(at: u32) -> vec4<f32> {
    let h = at / 6u;
    switch at % 6u {
        case 0u: { return headers[h].lod_sphere; }
        case 1u: { return headers[h].parent_sphere; }
        case 2u: { return vec4<f32>(headers[h].cull_center, headers[h].self_error); }
        case 3u: { return vec4<f32>(headers[h].half_extent, headers[h].parent_error); }
        case 4u: {
            return vec4<f32>(headers[h].cull_radius, bitcast<vec3<f32>>(vec3<u32>(headers[h].cone, headers[h].page, headers[h].child_page)));
        }
        default: {
            return bitcast<vec4<f32>>(vec4<u32>(headers[h].data_offset, headers[h].counts, headers[h].group, headers[h].layout_bits));
        }
    }
}
fn has_rooms(c: GpuClusterHeader, instance: u32) -> bool {
    return TRIAL_POSE_ROOMS != 0u && instances[instance].pose != 0u
        && (c.layout_bits & (CLUSTER_BONES | CLUSTER_ROOMS)) == (CLUSTER_BONES | CLUSTER_ROOMS);
}
fn exact_sum(products: vec4<f32>) -> f32 {
    let each = exact(products);
    return ((each.x + each.y) + each.z) + each.w;
}
/// The box around one of the lists of a cluster as the bones hold it, now or in the last frame, in the space of the mesh. Its extent is
/// negative without a list. Two clusters that name the same list get the same bits.
fn joined_room(instance: u32, c: GpuClusterHeader, which: u32, before: bool) -> Room {
    let lists = vec4<u32>(room_entry(c.group));
    let start = c.group - lists.w;
    let list = lane(lists, which);
    let first = start + (list & 0x7ffffu);
    let count = list >> 19u;
    if count == 0u { return Room(vec3<f32>(0.0), vec3<f32>(-1.0)); }
    let grid = room_entry(start);
    let half_step = 0.5 * grid.w;
    let pose = instances[instance].pose;
    // As for vertices: a mesh that has just come in place of another one may have more bones than the pose.
    let last = instances[pose].user;
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var i = 0u; i < count; i++) {
        let entry = vec4<u32>(room_entry(first + i));
        let low = entry.xyz & vec3<u32>(16383u);
        let high = (entry.xyz >> vec3<u32>(14u)) | (((vec3<u32>(entry.w) >> vec3<u32>(0u, 4u, 8u)) & vec3<u32>(15u)) << vec3<u32>(10u));
        let bone = pose + 1u + min(entry.w >> 12u, last);
        let middle = vec4<f32>(grid.xyz + exact(vec4<f32>(vec3<f32>(low + high) * half_step, 0.0)).xyz, 1.0);
        let extent = vec4<f32>(vec3<f32>(high - low) * half_step, 0.0);
        var x = instances[bone].world[0];
        var y = instances[bone].world[1];
        var z = instances[bone].world[2];
        if before {
            x = instances[bone].prev_world[0];
            y = instances[bone].prev_world[1];
            z = instances[bone].prev_world[2];
        }
        let at = vec3<f32>(exact_sum(x * middle), exact_sum(y * middle), exact_sum(z * middle));
        let reach = vec3<f32>(exact_sum(abs(x) * extent), exact_sum(abs(y) * extent), exact_sum(abs(z) * extent));
        lo = min(lo, at - reach);
        hi = max(hi, at + reach);
    }
    return Room((lo + hi) * 0.5, (hi - lo) * 0.5);
}
/// Where the triangles of a cluster of a posed instance may be. Without a list they may be anywhere in the box of the whole.
fn posed_room(instance: u32, c: GpuClusterHeader, before: bool) -> Room {
    let pose = instances[instance].pose;
    if pose != 0u && shape_layout(c.layout_bits) && shape_activity(instances[pose].tint, before) {
        return whole_pose(instance, before);
    }
    if (c.layout_bits & CLUSTER_BONES) == 0u { return Room(c.cull_center, c.half_extent); }
    if has_rooms(c, instance) {
        let room = joined_room(instance, c, OWN_ROOMS, before);
        if room.extent.x >= 0.0 { return room; }
    }
    return whole_pose(instance, before);
}
fn whole_pose(instance: u32, before: bool) -> Room {
    let pose = instances[instance].pose;
    if before { return Room(instances[pose].prev_world[0].xyz, instances[pose].prev_world[1].xyz); }
    return Room(instances[pose].world[0].xyz, instances[pose].world[1].xyz);
}
/// The third row of the pose and the cluster's room entry each hold three 24-bit words of zone flags.
fn is_covered(c: GpuClusterHeader, instance: u32) -> bool {
    let pose = instances[instance].pose;
    if pose == 0u || (c.layout_bits & (CLUSTER_BONES | CLUSTER_ROOMS)) != (CLUSTER_BONES | CLUSTER_ROOMS) { return false; }
    if shape_layout(c.layout_bits) && shape_activity(instances[pose].tint, false) { return false; }
    let covered = vec3<u32>(instances[pose].world[2].xyw);
    if all(covered == vec3<u32>(0u)) { return false; }
    let zones = vec3<u32>(room_entry(c.group + 1u).xyz);
    return any(zones != vec3<u32>(0u)) && all((zones & ~covered) == vec3<u32>(0u));
}
/// How near a group comes at least, as far as its bones tell. The box of a coarser group holds those of the finer ones it stands for
/// with room to spare, so this never grows from a group to a coarser one.
fn group_distance(instance: u32, c: GpuClusterHeader, which: u32) -> f32 {
    let room = joined_room(instance, c, which, false);
    if room.extent.x < 0.0 { return 0.0; }
    let world = instances[instance].world;
    let middle = vec4<f32>(room.center, 0.0);
    let extent = vec4<f32>(room.extent, 0.0);
    // The way to the instance first. It is the same for all groups, and its rounding with it.
    let origin = translation(world) - cut_origin();
    let at = vec3<f32>(exact_sum(world[0] * middle), exact_sum(world[1] * middle), exact_sum(world[2] * middle)) + origin;
    let reach = vec3<f32>(exact_sum(abs(world[0]) * extent), exact_sum(abs(world[1]) * extent), exact_sum(abs(world[2]) * extent));
    let away = max(abs(at) - reach, vec3<f32>(0.0));
    let squares = exact(vec4<f32>(away * away, 0.0));
    return sqrt((squares.x + squares.y) + squares.z);
}
/// The same for the group a cluster was simplified into and the one it came from. 0 where only the sphere counts.
fn group_distances(instance: u32, c: GpuClusterHeader) -> vec2<f32> {
    if TRIAL_POSE_ROOMS < 2u || fixed_cut() || !has_rooms(c, instance) { return vec2<f32>(0.0); }
    // Group room lists only include bone motion. Keep their lower bound out of the cut while keys
    // can move a vertex closer, also on the other side of a group boundary.
    let pose = instances[instance].pose;
    if pose != 0u && shape_activity(instances[pose].tint, false) { return vec2<f32>(0.0); }
    return vec2<f32>(group_distance(instance, c, INTO_ROOMS), group_distance(instance, c, FROM_ROOMS));
}

/// The LOD predicate for two groups at once: the one a cluster was simplified into and the one it came
/// from. A group's children ask in the first place and its parents in the second, with the same bits.
/// Both have to get the same answer, or the group is drawn twice or leaves a hole, so nothing here is left to the
/// rounding of a compiler. No group is nearer than `least`, which is from `group_distances` or 0.
fn refine(into: vec4<f32>, origin: vec4<f32>, errors: vec2<f32>, world: mat3x4<f32>, scale: f32,
          error_scale: f32, falloff: f32, least: vec2<f32>) -> vec2<bool> {
    let distance = vec2<f32>(camera_distance(into, world), camera_distance(origin, world));
    let radii_and_errors = exact(vec4<f32>(vec2<f32>(into.w, origin.w) * scale, errors * error_scale));
    let nearest = max(max(distance - radii_and_errors.xy, vec2<f32>(view.near)), least);
    // It must never fall as the distance grows, or a parent could be refined after its children.
    let grown = nearest * max(nearest * falloff, vec2<f32>(1.0));
    let limit = select(grown, vec2<f32>(1.0), fixed_cut());
    return radii_and_errors.zw > limit;
}

/// Whether anything below a node may be refined. True whenever refine() is for a group inside, in spite of
/// rounding: a group the traversal misses while its parents step aside would be a hole.
fn may_refine(sphere: vec4<f32>, error: f32, world: mat3x4<f32>, scale: f32, error_scale: f32,
              falloff: f32) -> bool {
    let projected = error * error_scale * (1.0 + 4.0 * ROUNDING);
    if fixed_cut() { return projected > 1.0; }
    let ball = world_box(world, cut_origin(), sphere.xyz, vec3<f32>(sphere.w));
    let slack = (length(ball.center) + length(ball.extent) + length(cut_origin())) * 4.0 * ROUNDING;
    let nearest = max(length(ball.center) - sphere.w * scale - slack, view.near);
    return projected > nearest * max(nearest * falloff, 1.0);
}

fn in_frustum(box: WorldBox) -> bool {
    for (var i = 0u; i < 5u; i++) {
        let plane = view.planes[i];
        if dot(plane.xyz, box.center) + plane.w < -dot(abs(plane.xyz), box.extent) { return false; }
    }
    return true;
}

/// Pixels, and the greatest depth, which is the nearest. When it crosses the near plane the rest is unknown.
struct ScreenBox { lo: vec2<f32>, hi: vec2<f32>, nearest: f32, crosses_near: bool }

// An orthographic sun and a perspective grove check share one bit.
const VIEW_SUN_STRIPS = VIEW_GROVE_CHECK;
const TRIAL_GROVE_SHELTER = 1u;
const TRIAL_GROVE_HALF = 0u;
const TRIAL_LEAF_BOUNDS = 0.0;
const TRIAL_CULL_CORNERS = 0u;
fn project_box(box: WorldBox, view_proj: mat4x4<f32>) -> ScreenBox {
    if (view.flags & (VIEW_ORTHO | VIEW_SUN_STRIPS)) == (VIEW_ORTHO | VIEW_SUN_STRIPS) {
        let middle = view_proj * vec4<f32>(box.center, 1.0);
        let reach = abs(view_proj[0].xyz) * box.extent.x + abs(view_proj[1].xyz) * box.extent.y + abs(view_proj[2].xyz) * box.extent.z;
        let at = (middle.xy * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let half = reach.xy * 0.5 * view.viewport.xy;
        return ScreenBox(at - half, at + half, middle.z + reach.z, false);
    }
    if TRIAL_CULL_CORNERS != 0u {
        // The two corners of each edge differ only in the last column
        // product. Keep all eight perspective divides and near-plane tests.
        let lo = box.center - box.extent;
        let hi = box.center + box.extent;
        let x0 = view_proj[0] * lo.x;
        let x1 = view_proj[0] * hi.x;
        let y0 = view_proj[1] * lo.y;
        let y1 = view_proj[1] * hi.y;
        let z0 = view_proj[2] * lo.z;
        let z1 = view_proj[2] * hi.z;
        var low = vec2<f32>(1e30);
        var high = vec2<f32>(-1e30);
        var closest = 0.0;
        for (var i = 0u; i < 4u; i++) {
            let xy = select(x0, x1, (i & 1u) != 0u) + select(y0, y1, i >= 2u);
            let a = xy + z0 + view_proj[3];
            let b = xy + z1 + view_proj[3];
            if a.z >= a.w || b.z >= b.w { return ScreenBox(low, high, closest, true); }
            let p = a.xyz / a.w;
            let q = b.xyz / b.w;
            low = min(low, min(p.xy, q.xy));
            high = max(high, max(p.xy, q.xy));
            closest = max(closest, max(p.z, q.z));
        }
        let scale = vec2<f32>(0.5, -0.5);
        let start = (vec2<f32>(low.x, high.y) * scale + 0.5) * view.viewport.xy;
        let end = (vec2<f32>(high.x, low.y) * scale + 0.5) * view.viewport.xy;
        return ScreenBox(start, end, closest, false);
    }
    var out = ScreenBox(vec2<f32>(1e30), vec2<f32>(-1e30), 0.0, false);
    for (var i = 0u; i < 8u; i++) {
        let corner = vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u)) * 2.0 - 1.0;
        let clip = view_proj * vec4<f32>(box.center + box.extent * corner, 1.0);
        // Depth 1 is the near plane, of this camera or of last frame's, in a perspective or an
        // orthographic view. Behind the camera w is negative and z is not.
        if clip.z >= clip.w { out.crosses_near = true; return out; }
        let ndc = clip.xyz / clip.w;
        let px = (ndc.xy * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        out.lo = min(out.lo, px);
        out.hi = max(out.hi, px);
        out.nearest = max(out.nearest, ndc.z);
    }
    return out;
}

/// The same box where it would be without the jitter, with room for every jitter there is, so that a still picture
/// asks the depth levels the same question in each frame and no cluster comes and goes.
fn steady(box: ScreenBox, jitter: vec2<f32>) -> ScreenBox {
    if all(jitter == vec2<f32>(0.0)) { return box; }
    let moved = jitter * vec2<f32>(0.5, -0.5) * view.viewport.xy;
    return ScreenBox(box.lo - moved - 0.5, box.hi - moved + 0.5, box.nearest, box.crosses_near);
}

/// Pass 0 asks where a box WAS against last frame's HZB. A wrong "yes" only sends it to pass 1.
fn was_occluded(instance: u32, center: vec3<f32>, extent: vec3<f32>) -> bool {
    if (view.flags & VIEW_HZB_VALID) == 0u { return false; }
    let box = world_box(instances[instance].prev_world, view.prev_camera_pos, center, extent);
    return occluded(steady(project_box(box, view.prev_view_proj), view.jitter.zw));
}

/// Pass 1 asks where it IS against the depth pass 0 has drawn in this frame. A "yes" is final. For instances and nodes, which
/// with a pose are judged by the box of the whole.
fn is_occluded(instance: u32, center: vec3<f32>, extent: vec3<f32>, now: WorldBox) -> bool {
    if params.pass_index == 0u {
        if instances[instance].pose == 0u { return was_occluded(instance, center, extent); }
        let was = whole_pose(instance, true);
        return was_occluded(instance, was.center, was.extent);
    }
    return occluded(steady(project_box(now, view.view_proj), view.jitter.xy));
}

// Appending. If every invocation added to the shared counters by itself, they would all wait for the same
// word. So a workgroup counts among itself first, one invocation takes the places of all, and then each
// fills its own. Every place that exists is filled, because the next dispatch reads up to the counter.
var<workgroup> wanted: array<atomic<u32>, 7>;
var<workgroup> places: array<u32, 7>;

/// Takes the places of a whole workgroup in one list. `kind` is the list's number in `wanted`.
fn take(kind: u32, counter: u32) -> u32 {
    let count = atomicLoad(&wanted[kind]);
    if count != 0u { places[kind] = atomicAdd(&counters[counter], count); }
    return count;
}
/// The same for a list of nodes, whose dispatch arguments grow with it: 8 nodes a workgroup.
fn take_nodes(kind: u32, counter: u32) {
    let count = take(kind, counter);
    if count != 0u { atomicMax(&next_args[counter].x, (min(places[kind] + count, QUEUE_CAP) + 7u) / 8u); }
}
fn put_node(region: u32, at: u32, item: GpuWorkItem) {
    if at < QUEUE_CAP { work_queue[region * QUEUE_CAP + at] = leave(item); } else { atomicOr(&counters[C_OVERFLOW], OVERFLOW_NODES | lost_aim()); }
}
fn put_cluster(pass_index: u32, at: u32, item: GpuWorkItem) {
    if at < CLUSTER_CAP { cluster_queue[pass_index * CLUSTER_CAP + at] = leave(item); } else { atomicOr(&counters[C_OVERFLOW], OVERFLOW_CLUSTERS | lost_aim()); }
}

const DROP = 0xffffffffu;
/// Set by `capture::both_sides`, for a point that may stand inside something. It sees no figures: they move all the time, and
/// what it sees is kept.
const BOTH_SIDES = false;
/// Set by `cull::left_out`, which goes through the scene once more to see what was left out and why. Nothing is left out there but
/// other levels of detail, and `left_out.wgsl` takes the place of `cs_cluster_cull`.
const LEFT_OUT = false;

/// Why something isn't drawn, in the order of `CullingCounts`.
const WHY_DRAWN = 0u; const WHY_OUTSIDE = 1u; const WHY_HIDDEN = 2u; const WHY_AWAY = 3u; const WHY_SMALL = 4u;
/// Counters of `left_out.wgsl`: one for each of these, of instances and of clusters.
const C_WHY_INSTANCES = 48u; const C_WHY_CLUSTERS = 53u;
/// The first pass has nothing to compare with but the last frame, and the second one asks again. This asks the finished depth.
fn is_behind(now: WorldBox) -> bool { return occluded(steady(project_box(now, view.view_proj), view.jitter.xy)); }

// Reading. For DX12, naga turns atomicLoad() on a buffer into an atomic "or" with 0, so invocations that read
// the same word wait for each other too. One of them therefore reads what all of a workgroup want to know.
struct Asked {
    count: u32,                       // entries in the list that is worked on
    page: u32, child_page: u32,       // of the first cluster of the workgroup, whose neighbours often share them
    page_resident: bool, child_page_resident: bool,
}
var<workgroup> asked: Asked;
var<private> known: Asked;            // the same, once it has been read

/// A plant from shared parts is there as a whole and as its parts, and one of the two is drawn: the whole down to the
/// error it is good for. Everybody asks the whole, so all of them give the same answer.
///
/// One of many small plants has both marks and is there up to a distance of its own. In a page of the sun, which knows no
/// distance, it throws a shadow only where that is more than a few texels large. A camera without perspective sees everything as
/// from so many times the height of its picture, wherever it stands. Pages have no `detail`, and cameras do.
const LEAST_SHADOW = 3.0;
const ALIKE = 0.866;
/// Metres. One that ends further away than this never does. `ENDLESS` in gi/stood.rs.
const ENDLESS = 1.0e30;
fn steps_aside(instance: u32) -> bool {
    let kind = instances[instance].flags & (INSTANCE_PART | INSTANCE_WHOLE);
    if kind == 0u { return false; }
    if kind == (INSTANCE_PART | INSTANCE_WHOLE) {
        if (view.flags & VIEW_OF_PROBE) != 0u { return bitcast<f32>(instances[instance].user) < ENDLESS; }
        if (view.flags & VIEW_ORTHO) != 0u {
            if view.detail.y != 0.0 {
                let height = 2.0 / length(vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y));
                return ALIKE * height > bitcast<f32>(instances[instance].user);
            }
            return meshes[instances[instance].mesh].bounds_radius * instances[instance].max_scale * view.lod_scale < LEAST_SHADOW;
        }
        let at = vec3<f32>(instances[instance].world[0].w, instances[instance].world[1].w, instances[instance].world[2].w);
        return distance(at, view.camera_pos) > bitcast<f32>(instances[instance].user);
    }
    let whole = select(instance, instances[instance].user, kind == INSTANCE_PART);
    // A part whose whole isn't there stands for itself.
    if whole >= view.instance_count { return false; }
    let mesh = instances[whole].mesh;
    if mesh >= arrayLength(&meshes) { return false; }
    let sphere = vec4<f32>(meshes[mesh].bounds_center, meshes[mesh].bounds_radius);
    let error = bitcast<f32>(instances[whole].user);
    let near_by = refine(sphere, sphere, vec2<f32>(error), instances[whole].world, instances[whole].max_scale,
        error_scale(whole), falloff(whole), vec2<f32>(0.0)).x;
    return near_by == (kind == INSTANCE_WHOLE);
}

// Lists of cs_instance_cull.
const SEEN = 0u; const LATER = 1u;

fn judge_instance(instance: u32) -> u32 {
    if !wants_instance(instances[instance].flags) { return DROP; }
    let mesh = instances[instance].mesh;
    // A mesh that isn't registered yet has an empty record, whose nodes would be those of another mesh.
    if mesh >= arrayLength(&meshes) || meshes[mesh].cluster_count == 0u { return DROP; }
    if steps_aside(instance) { return DROP; }
    let room = instance_room(instance, meshes[mesh], false);
    let box = world_box(instances[instance].world, view.camera_pos, room.center, room.extent);
    if LEFT_OUT {
        atomicAdd(&counters[C_WHY_INSTANCES + select(WHY_OUTSIDE, select(WHY_DRAWN, WHY_HIDDEN, is_behind(box)), in_frustum(box))], 1u);
        return SEEN;
    }
    if !in_frustum(box) { return DROP; }
    var prior = room;
    if params.pass_index == 0u && (view.flags & VIEW_PARENT_SWAY) != 0u {
        prior = instance_room(instance, meshes[mesh], true);
    }
    if !is_occluded(instance, prior.center, prior.extent, box) { return SEEN; }
    return select(DROP, LATER, params.pass_index == 0u);
}

@compute @workgroup_size(64)
fn cs_instance_cull(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        if params.pass_index == 0u {
            asked.count = view.instance_count;
        } else {
            asked.count = min(atomicLoad(&counters[C_OCCLUDED_INSTANCES]), QUEUE_CAP);
        }
    }
    known = workgroupUniformLoad(&asked);
    var instance = id.x;
    var kind = DROP;
    if id.x < known.count {
        if params.pass_index == 1u { instance = work_queue[REGION_OCCLUDED * QUEUE_CAP + id.x].instance; }
        kind = judge_instance(instance);
    }
    var place = 0u;
    if kind != DROP { place = atomicAdd(&wanted[kind], 1u); }
    workgroupBarrier();
    if local == 0u {
        // Pass 0 seeds level 0 in region 0. Pass 1 adds to the nodes pass 0 left in the seed region, and
        // cs_make_args counts those.
        if params.pass_index == 0u {
            take_nodes(SEEN, params.src_count);
            take(LATER, C_OCCLUDED_INSTANCES);
        } else {
            take(SEEN, params.src_count);
        }
    }
    workgroupBarrier();
    if kind == DROP { return; }
    put_node(select(REGION_OCCLUDED, params.src_region, kind == SEEN), places[kind] + place, GpuWorkItem(instance, 0u));
}

// Lists of cs_node_cull. Clusters have one list a pass.
const NODES_NOW = 0u; const NODES_LATER = 1u; const CLUSTERS_NOW = 2u;

// The diagnostic is compiled out of ordinary views. At the end of the
// skip list, reserve one reason per queued cluster and eight words per
// submitted cluster. Zero in the queue means the parent was deferred.
const TRIAL_GROVE_COMPACT = 0u;
const TRIAL_GROVE_AUDIT = 0u;
const TRIAL_GROVE_LATE = 0u;
const AUDIT_QUEUE = BRICK_RECORDS + 8u * VISIBLE_CAP + 2u * CLUSTER_CAP;
const AUDIT_ITEMS = AUDIT_QUEUE + CLUSTER_CAP;
var<private> audit_reason: u32 = 9u;
fn auditing() -> bool {
    return TRIAL_GROVE_AUDIT != 0u && (view.flags & (VIEW_GROVE_CHECK | VIEW_ORTHO)) == VIEW_GROVE_CHECK
        && arrayLength(&raster_list) >= AUDIT_ITEMS + 8u * VISIBLE_CAP;
}

fn audit_corner(pixel: vec2<f32>) -> u32 {
    let p = vec2<u32>(clamp(pixel * 8.0, vec2<f32>(0.0), vec2<f32>(65535.0)));
    return p.x | (p.y << 16u);
}

fn audit_item(item: GpuWorkItem, slot: u32, queue_index: u32) {
    let c = headers[item.index];
    let model = instances[item.instance];
    let room = cluster_room(item.instance, c, false);
    let box = world_box(model.world, view.camera_pos, room.center, room.extent);
    let screen = steady(project_box(box, view.view_proj), view.jitter.xy);
    let key = brick_key(GpuVisibleCluster(item.instance, item.index), model);
    let record = raster_list[key.x];
    let age = raster_list[key.x + 4u * VISIBLE_CAP];
    let lost = select(0u, age & 15u, (age & 0xffff0000u) == key.y);
    let hit = select(0u, 1u, (record & 0xffff0000u) == key.y);
    var queued = 0u;
    if params.pass_index == 1u { queued = raster_list[AUDIT_QUEUE + queue_index]; }
    let at = AUDIT_ITEMS + 8u * slot;
    raster_list[at] = item.instance;
    raster_list[at + 1u] = c.group;
    raster_list[at + 2u] = item.index;
    raster_list[at + 3u] = bitcast<u32>(length(box.center));
    raster_list[at + 4u] = audit_corner(screen.lo);
    raster_list[at + 5u] = audit_corner(screen.hi);
    raster_list[at + 6u] = bitcast<u32>(screen.nearest);
    raster_list[at + 7u] = audit_reason | (queued << 4u) | (lost << 8u) | (hit << 12u)
        | (params.pass_index << 13u) | ((model.user & 0x3000u) << 2u) | ((((c.counts >> 8u) & 255u) / 6u) << 16u)
        | (min(countOneBits(record & 65535u), 16u) << 21u);
}

/// Which list a child of a node goes to.
fn judge_child(node: GpuBvhChild, instance: u32, index: u32, number: u32) -> u32 {
    if node.child == NONE { return DROP; }
    let world = instances[instance].world;
    if !may_refine(sphere_of(instance, node.lod_sphere), node.max_parent_error * max(cubes_count(), 1.0) * stretch_of(instance), world,
                   instances[instance].max_scale, error_scale(instance), falloff(instance)) {
        return DROP;
    }
    if LEFT_OUT { return select(CLUSTERS_NOW, NODES_NOW, (node.child >> 31u) == 0u); }
    let room = parent_room(instance, meshes[instances[instance].mesh], index, number, node.center, node.half_extent, false);
    let box = world_box(world, view.camera_pos, room.center, room.extent);
    if !in_frustum(box) { return DROP; }
    var prior = room;
    if params.pass_index == 0u && (view.flags & VIEW_PARENT_SWAY) != 0u {
        prior = parent_room(instance, meshes[instances[instance].mesh], index, number, node.center, node.half_extent, true);
    }
    let hidden = is_occluded(instance, prior.center, prior.extent, box);
    if hidden && params.pass_index == 1u { return DROP; }
    if (node.child >> 31u) == 0u { return select(NODES_NOW, NODES_LATER, hidden); }
    return CLUSTERS_NOW + select(params.pass_index, 1u, hidden);
}

/// Of the number of a cluster in the lists: what it belongs to only asks for its pages and isn't seen yet, see `is_coming`. The lists of
/// clusters have it from here, as cs_cluster_cull has no room for the table of meshes.
const COMES = 0x80000000u;

struct Child { kind: u32, instance: u32, child: u32, count: u32 }
/// Judges one of the eight children of a node.
fn look_at(item: GpuWorkItem, number: u32) -> Child {
    let mesh = instances[item.instance].mesh;
    let node = bvh_nodes[meshes[mesh].bvh_base + item.index].children[number];
    let kind = judge_child(node, item.instance, item.index + 1u, number);
    if kind == DROP || kind < CLUSTERS_NOW { return Child(kind, item.instance, node.child, 1u); }
    // A leaf holds bits 0..26 first cluster of the group, bits 26..31 cluster count - 1.
    let first = meshes[mesh].cluster_base + (node.child & 0x3ffffffu);
    let comes = select(0u, COMES, is_coming(item.instance, meshes[mesh].flags));
    return Child(kind, item.instance, first | comes, ((node.child >> 26u) & 31u) + 1u);
}
/// Puts what every invocation of a workgroup has found into the lists.
fn hand_out(found: Child, local: u32) {
    var place = 0u;
    if found.kind != DROP { place = atomicAdd(&wanted[found.kind], found.count); }
    workgroupBarrier();
    if local == 0u {
        take_nodes(NODES_NOW, params.dst_count);
        take(NODES_LATER, C_NODES_P2);
        take(CLUSTERS_NOW, C_CLUSTERS);
        take(CLUSTERS_NOW + 1u, C_CLUSTERS + 1u);
        for (var kind = 0u; kind < 4u; kind++) { atomicStore(&wanted[kind], 0u); }
    }
    workgroupBarrier();
    if found.kind == DROP { return; }
    let first = places[found.kind] + place;
    if found.kind == NODES_NOW {
        put_node(params.dst_count & 1u, first, GpuWorkItem(found.instance, found.child));
    } else if found.kind == NODES_LATER {
        put_node(REGION_SEEDS, first, GpuWorkItem(found.instance, found.child));
    } else {
        for (var i = 0u; i < found.count; i++) {
            put_cluster(found.kind - CLUSTERS_NOW, first + i, GpuWorkItem(found.instance, found.child + i));
        }
    }
}

/// The nodes a workgroup has found under its own, which it goes on with by itself. So a dispatch does two levels of the
/// tree, and half of the dispatches are left, most of which have hardly anything to do.
var<workgroup> below: array<GpuWorkItem, 64>;
var<workgroup> below_count: atomic<u32>;

@compute @workgroup_size(64)          // 8 nodes a workgroup, one invocation a child
fn cs_node_cull(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { asked.count = min(atomicLoad(&counters[params.src_count]), QUEUE_CAP); }
    known = workgroupUniformLoad(&asked);
    let slot = id.x >> 3u;
    var found = Child(DROP, 0u, 0u, 0u);
    if slot < known.count { found = look_at(enter(work_queue[params.src_region * QUEUE_CAP + slot]), id.x & 7u); }
    if found.kind == NODES_NOW {
        below[atomicAdd(&below_count, 1u)] = leave(GpuWorkItem(found.instance, found.child));
        found.kind = DROP;
    }
    hand_out(found, local);
    if local == 0u { asked.count = atomicLoad(&below_count); }
    let count = workgroupUniformLoad(&asked).count;
    for (var first = 0u; first < count; first += 8u) {
        let at = first + (local >> 3u);
        var next = Child(DROP, 0u, 0u, 0u);
        if at < count { next = look_at(enter(below[at]), local & 7u); }
        hand_out(next, local);
    }
}

fn resident(page: u32) -> bool { return atomicLoad(&page_table[page]) != NONE; }
/// The same, from what the workgroup knows if it can be.
fn is_resident(page: u32) -> bool {
    if page == known.page { return known.page_resident; }
    if page == known.child_page { return known.child_page_resident; }
    return resident(page);
}
/// Marks a page as used in this frame. True for the first who does. Most come later and only look.
fn stamp(page: u32) -> bool {
    let at = view.page_capacity + page;
    let frame = view.weather.page_stamp;
    if atomicLoad(&page_table[at]) >= frame { return false; }
    return atomicMax(&page_table[at], frame) < frame;
}
// Whether the workgroup has used the two pages it knows. One invocation stamps them for all.
var<workgroup> used_page: atomic<u32>;
var<workgroup> used_child_page: atomic<u32>;
/// Marks a resident page as used.
fn use_page(page: u32) {
    if page == known.page { atomicStore(&used_page, 1u); }
    else if page == known.child_page { atomicStore(&used_child_page, 1u); }
    else { stamp(page); }
}

/// Whether every triangle of a cluster shows the camera its back. The question is asked in the mesh's own
/// space, where the cone was made: which side of a triangle the camera is on doesn't change with the
/// transform, not even with one that stretches or mirrors.
fn faces_away(c: GpuClusterHeader, world: mat3x4<f32>, scale: f32) -> bool {
    let cone = unpack4x8snorm(c.cone);
    if cone.w >= 1.0 { return false; }
    let x = cross(world[1].xyz, world[2].xyz);
    let y = cross(world[2].xyz, world[0].xyz);
    let z = cross(world[0].xyz, world[1].xyz);
    let volume = dot(world[0].xyz, x);
    // Too flat to turn the transform around.
    if abs(volume) <= 1e-3 * scale * scale * scale { return false; }
    let offset = view.camera_pos - translation(world);
    let camera = (x * offset.x + y * offset.y + z * offset.z) / volume;
    let center = c.cull_center - camera;
    let reach = length(center);
    let moved = (length(view.camera_pos) + length(translation(world))) * 4.0 * ROUNDING * scale * scale / abs(volume);
    return dot(center, normalize(cone.xyz)) >= (cone.w + 1e-4) * reach + c.cull_radius + moved;
}

fn is_masked(c: GpuClusterHeader, instance: u32) -> bool {
    return ((c.layout_bits >> 8u) & 1u) != 0u || (instances[instance].flags & INSTANCE_FORCE_MASKED) != 0u;
}
/// Whether all that a cluster shows are backs which nobody draws. `room` is where its triangles may be.
fn shows_its_back(c: GpuClusterHeader, instance: u32, room: Room) -> bool {
    let is_stiff = instances[instance].pose == 0u && all(room.extent == c.half_extent);
    return !is_masked(c, instance) && !BOTH_SIDES && (instances[instance].flags & INSTANCE_NO_CONE) == 0u && is_stiff
        && (view.flags & VIEW_ORTHO) == 0u && faces_away(c, instances[instance].world, instances[instance].max_scale);
}
/// No pixel centre inside the rectangle: nothing this cluster has can be sampled. The jitter moves the centres all over their
/// pixels within a few frames, and then one of them does meet it.
fn meets_no_pixel(screen: ScreenBox) -> bool {
    return !screen.crosses_near && all(view.jitter.xy == vec2<f32>(0.0))
        && any(ceil(screen.lo - SNAP_PX - 0.5) > floor(screen.hi + SNAP_PX - 0.5));
}

/// How much larger than other clusters those of leaves without holes may be for the compute rasteriser, and the most
/// its numbers allow, which is `software::MAX_CLUSTER_PX`.
const SOLID_LEAVES = 4.0; const MOST_SOFTWARE_PX = 128.0;
const TRIAL_CUTOUT_PX = 48.0;

// Lists of cs_cluster_cull: the three bins by their numbers, then these. Triangles are only counted.
const CLUSTER_LATER = 3u; const VISIBLE = 4u; const TRIANGLES = 5u; const CUBES = 6u;
var<workgroup> crowded: bool;

/// Metres that a moving camera covers until a page that is asked for now is there. 0 while it stands.
fn travel() -> f32 { return f32(view.flags >> VIEW_TRAVEL_SHIFT) * 0.25; }

/// Which of the pages that aren't there comes first, the largest number before the others: by how much what is drawn in its place
/// is too coarse where it is seen. So what is near and large comes before what is far and small. Cubes that are too large fall
/// apart, which triangles that are too large don't, so they count more. Shadows and light probes can wait for the picture.
fn urgency(c: GpuClusterHeader, error: f32, sphere: vec4<f32>, instance: u32) -> u32 {
    let loose = select(1.0, 4.0, (c.layout_bits & CLUSTER_BRICKS) != 0u);
    let looks = select(0.25, 1.0, view.detail.y != 0.0);
    return bitcast<u32>(error * too_much(sphere, instance) * loose * looks);
}

// Ring three without a canopy mesh is an authored stand outside the live
// cells. Its requests follow the positive errors of resident fields.
fn distant_plant(instance: u32) -> bool {
    return (instances[instance].user & 0xf800u) == 0x3000u &&
        (instances[instance].flags & (INSTANCE_PART | INSTANCE_WHOLE)) == 0u;
}

fn page_rank(instance: u32, urgent: u32) -> u32 {
    return select(urgent, 0u, distant_plant(instance));
}
/// The urgency from which on a camera sees nothing in place of cubes that are this much too large. A plant that somebody paints near by
/// after others of its kind far away would be a tower of them until its pages are there. Between this and `GOOD_ENOUGH` in stream/mod.rs
/// cubes stand in for what is missing, so a plant that is already there doesn't go when the camera comes a little closer.
const TOWERS = 16.0;

// Apply one factor to both sides of a masked triangle cut. Never move
// the handoff to the finest bricks, whose error also governs the wood.
fn tree_errors(c: GpuClusterHeader, instance: u32) -> vec2<f32> {
    let errors = errors_of(c);
    if view.weather.leaf_error <= 1.0 || (view.flags & VIEW_ORTHO) != 0u || view.detail.y == 0.0
        || (c.layout_bits & (CLUSTER_MASKED | CLUSTER_BRICKS)) != CLUSTER_MASKED { return errors; }
    let model = instances[instance];
    let ring = (model.user >> 12u) & 3u;
    if (ring != 1u && ring != 2u) || (model.flags & (INSTANCE_PART | INSTANCE_WHOLE)) != 0u
        || (model.user & 0xc800u) != 0u { return errors; }
    let dist = length(translation(model.world) - view.camera_pos);
    let factor = mix(1.0, view.weather.leaf_error, smoothstep(15.0, 30.0, dist));
    let parent = select(factor, 1.0, (c.layout_bits & CLUSTER_NEAR_FADES) != 0u);
    return errors / vec2<f32>(parent, factor);
}

/// Asks for the finer clusters that this one will be too coarse for once the camera has come closer. They are drawn later, so
/// what is missing now goes first, and half of the list is kept for it.
fn look_ahead(c: GpuClusterHeader, instance: u32, world: mat3x4<f32>, scale: f32, least: f32) {
    var sphere = sphere_of(instance, c.lod_sphere);
    sphere.w += travel() / max(scale, 1e-6);
    let error = vec2<f32>(tree_errors(c, instance).y * stretch_of(instance));
    if !refine(sphere, sphere, error, world, scale, error_scale(instance), falloff(instance), vec2<f32>(least - travel())).y { return; }
    if is_resident(c.child_page) { use_page(c.child_page); return; }
    if atomicLoad(&counters[C_REQUESTS]) >= REQUEST_CAP / 2u || !stamp(c.child_page) { return; }
    let at = atomicAdd(&counters[C_REQUESTS], 1u);
    if at < REQUEST_CAP { requests[at] = vec2<u32>(c.child_page | REQUEST_AHEAD, urgency(c, errors_of(c).y, c.lod_sphere, instance)); }
}

/// Asks for the page of a cluster that would be drawn if it were there. What is drawn in its place asks only for the next finer
/// page, and an answer takes some frames, so from the coarsest level on each level in between would cost as many. Streaming reads
/// what this page depends on before it. The urgency is that of the next coarser cluster, so all of those come first. Half of
/// the list is kept for them.
fn ask_for_itself(c: GpuClusterHeader, instance: u32) {
    if atomicLoad(&counters[C_REQUESTS]) >= REQUEST_CAP / 2u || !stamp(c.page) { return; }
    let at = atomicAdd(&counters[C_REQUESTS], 1u);
    if at < REQUEST_CAP { requests[at] = vec2<u32>(c.page, page_rank(instance, urgency(c, errors_of(c).x, c.parent_sphere, instance))); }
}

/// The bin of a cluster that is drawn, `CLUSTER_LATER` for one the next pass decides about, or `DROP`. One that only `comes` asks for
/// what it needs and isn't seen before that is there.
// The check must replay every deferred half, including siblings in a
// partially submitted cluster. Keep replay data away from the draw bins.
var<private> grove_keep: u32 = 0xffffffffu;

fn deferred_halves(instance: u32, cluster: u32, skipped: u32) {
    if (view.flags & (VIEW_GROVE_CHECK | VIEW_ORTHO)) != VIEW_GROVE_CHECK { return; }
    let slot = atomicAdd(&counters[C_GROVE_SKIPPED], 1u);
    if slot >= CLUSTER_CAP { return; }
    let offset = BRICK_RECORDS + 8u * VISIBLE_CAP + 2u * slot;
    raster_list[offset] = instance;
    raster_list[offset + 1u] = cluster;
    if TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u {
        let masks = arrayLength(&raster_list) - 17u * VISIBLE_CAP - 4u - CLUSTER_CAP;
        raster_list[masks + slot] = skipped;
    }
}

fn judge_cluster(c: GpuClusterHeader, instance: u32, cluster: u32, comes: bool) -> u32 {
    if BOTH_SIDES && instances[instance].pose != 0u { return DROP; }
    let world = instances[instance].world;
    let scale = instances[instance].max_scale;

    // The cut: my parent group is refined, and the group I came from is not.
    let least = group_distances(instance, c);
    let refined = refine(sphere_of(instance, c.parent_sphere), sphere_of(instance, c.lod_sphere),
                         tree_errors(c, instance) * stretch_of(instance), world, scale, error_scale(instance), falloff(instance), least);
    if !refined.x { return DROP; }
    if !is_resident(c.page) {
        if !refined.y || c.child_page == NONE { ask_for_itself(c, instance); }
        return DROP;
    }
    // Close to the change both levels are drawn, each on its share of the pixels, see brick.wgsl.
    var shares = false;
    if refined.y && fade() > 0.0 && gives_way(c.layout_bits) && is_resident(c.child_page) {
        let sphere = sphere_of(instance, c.lod_sphere);
        let error = errors_of(c).y * stretch_of(instance) / (1.0 + fade());
        shares = !refine(sphere, sphere, vec2<f32>(error), world, scale, error_scale(instance), falloff(instance), least.yy).y;
    }
    var is_tower = false;
    var grove_parent = false;
    if c.child_page != NONE && refined.y && !shares {
        if is_resident(c.child_page) { use_page(c.child_page); return DROP; }
        // One of its kind asks for the page, and that may be one far away. So each decides for itself whether it is seen until then.
        let urgent = urgency(c, errors_of(c).y, c.lod_sphere, instance);
        // A grouped stand already occupies this part of the scene. Keep
        // its resident parent at full coverage until the child arrives,
        // regardless of urgency or whether the parent lost last frame.
        let model = instances[instance];
        grove_parent = (model.user & 0xf800u) == 0x2000u && (view.flags & VIEW_ORTHO) == 0u
            && (model.flags & (INSTANCE_PART | INSTANCE_WHOLE)) == 0u && (c.layout_bits & CLUSTER_BRICKS) != 0u;
        is_tower = !grove_parent && (c.layout_bits & CLUSTER_BRICKS) != 0u && view.detail.y != 0.0 && bitcast<f32>(urgent) > TOWERS;
        if stamp(c.child_page) {
            let at = atomicAdd(&counters[C_REQUESTS], 1u);
            if at < REQUEST_CAP { requests[at] = vec2<u32>(c.child_page, page_rank(instance, urgent)); }
        }
    }
    if !refined.y && c.child_page != NONE && travel() > 0.0 && !distant_plant(instance) { look_ahead(c, instance, world, scale, least.y); }
    use_page(c.page);
    if shares { use_page(c.child_page); }
    // What is covered asks for its pages all the same. A coarser cluster can lie in other zones, and it stands in until they are there.
    if comes || is_tower || is_covered(c, instance) { return DROP; }

    let flags = instances[instance].flags;
    let room = cluster_room(instance, c, false);
    let box = world_box(world, view.camera_pos, room.center, room.extent);
    if !in_frustum(box) { return DROP; }
    if shows_its_back(c, instance, room) { return DROP; }

    let masked = is_masked(c, instance);
    let screen = project_box(box, view.view_proj);
    var bin = select(BIN_OPAQUE, BIN_MASKED, masked);
    if meets_no_pixel(screen) { return DROP; }
    // Near cutouts normally use a whole season's wind room. For small leaves
    // allow the projected box for this gust. It encloses every displacement
    // including the independent branch phases and the lattice rounding.
    // Keep the full box for the other bins and for unweighted clusters.
    let tight_leaf = TRIAL_LEAF_BOUNDS > 0.0 && masked &&
        (flags & (INSTANCE_LEAVES | INSTANCE_NO_HOLES | INSTANCE_PART | INSTANCE_WHOLE)) == INSTANCE_LEAVES &&
        (instances[instance].user & 0x3000u) == 0x1000u &&
        (view.flags & VIEW_ORTHO) == 0u && !screen.crosses_near &&
        all(screen.hi - screen.lo <= vec2<f32>(TRIAL_LEAF_BOUNDS)) && (c.counts >> 24u) != 0u;
    var raster = screen;
    if !tight_leaf && (view.flags & VIEW_TIGHT_SWAY) != 0u && (c.layout_bits & (CLUSTER_SWAYS | CLUSTER_BRICKS)) == CLUSTER_SWAYS {
        let full = room_of(instance, c.cull_center, c.half_extent, c.layout_bits);
        raster = project_box(world_box(world, view.camera_pos, full.center, full.extent), view.view_proj);
    }
    if !raster.crosses_near {
        let size = raster.hi - raster.lo;
        // Leaves that show both sides and have no holes don't need a pixel shader. The hardware has one for all of the
        // masked bin, so for them the compute rasteriser pays up to a larger size.
        var most = view.sw_max_px;
        if masked {
            // Slots are eight bits. Keep every possible slot inside the software table,
            // even when only some of a mesh's materials have holes.
            let tests_alpha = most > 0.0 && (flags & INSTANCE_LEAVES) != 0u
                && (view.flags & VIEW_OF_PROBE) == 0u && instances[instance].material_base <= 2048u - 256u;
            let cutout = select(0.0, TRIAL_CUTOUT_PX, tests_alpha);
            most = select(cutout, min(most * SOLID_LEAVES, MOST_SOFTWARE_PX), (flags & INSTANCE_NO_HOLES) != 0u);
        }
        if most > 0.0 && max(size.x, size.y) <= most { bin = BIN_SOFTWARE; }
    }
    // Nothing else can draw the cells of a brick.
    if (c.layout_bits & CLUSTER_BRICKS) != 0u && view.sw_max_px > 0.0 { bin = BIN_SOFTWARE; }
    let later = params.pass_index == 1u;
    if later && occluded(steady(screen, view.jitter.xy)) { return DROP; }
    let history = !grove_parent && (view.flags & VIEW_PLANT_HISTORY) != 0u && (c.layout_bits & CLUSTER_BRICKS) != 0u
        && (instances[instance].user & 8192u) != 0u
        && ((view.flags & VIEW_GROVE_FIRST) == 0u || (instances[instance].user & 0x3000u) == 0x2000u)
        && (flags & (INSTANCE_PART | INSTANCE_WHOLE)) == 0u;
    let compact = TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u;
    let may_skip = !later || TRIAL_GROVE_LATE != 0u || compact;
    if history && (may_skip || auditing()) {
        // A parent deferred as a unit never visited this test in pass one.
        // The second pass has current depth but no right to defer again.
        var why = 8u;
        if (view.flags & (VIEW_GROVE_TWO | VIEW_GROVE_FOUR)) != 0u {
            why = grove_reason(instance, cluster, box, screen);
        }
        if auditing() { audit_reason = why; }
        if why == 0u && may_skip {
            deferred_halves(instance, cluster, 0xffffffffu);
            return DROP;
        }
        if !later {
            let bit = winner_bit(instance, cluster);
            let word = raster_list[3u * VISIBLE_CAP + (bit >> 5u)];
            return select(CLUSTER_LATER, bin, (word & (1u << (bit & 31u))) != 0u);
        }
    }
    if later { return bin; }
    let prior = cluster_room(instance, c, true);
    return select(bin, CLUSTER_LATER, was_occluded(instance, prior.center, prior.extent));
}

// Cold records expire after a refresh interval without a draw. A
// different cluster, cut, placement, or moving/fading instance must draw.
fn grove_reason(instance: u32, cluster: u32, box: WorldBox, screen: ScreenBox) -> u32 {
    let model = instances[instance];
    let compact = TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u;
    let edge = select(32.0, 1.0, compact);
    if (model.user & 0x3000u) != 0x2000u || (model.user >> 16u) != 0u || model.pose != 0u
        || any(model.world[0] != model.prev_world[0]) || any(model.world[1] != model.prev_world[1])
        || any(model.world[2] != model.prev_world[2]) || screen.crosses_near
        || any(screen.lo < vec2<f32>(edge)) || any(screen.hi > view.viewport.xy - edge) { return 1u; }
    let closest = max(abs(box.center) - box.extent, vec3<f32>(0.0));
    if dot(closest, closest) <= 6400.0 { return 2u; }
    let key = brick_key(GpuVisibleCluster(instance, cluster), model);
    let age = raster_list[key.x + VISIBLE_CAP * 4u];
    let losses = age & 3u;
    let absent = (age >> 2u) & 3u;
    var winners = 0u;
    if compact {
        let record = raster_list[key.x];
        if (record & 0xffff0000u) == key.y { winners = record & 0xffffu; }
    }
    if winners == 0u {
        let period_mask = select(1u, 3u, (view.flags & VIEW_GROVE_FOUR) != 0u);
        if ((view.frame + key.x) & period_mask) == 0u { return 3u; }
        if (age & 0xffff0000u) != key.y || losses < 2u { return 4u; }
    }

    // Test translation at this cluster's depth, removing subpixel jitter.
    // Charge one step for every frame since the last actual test.
    let was = WorldBox(box.center + (view.camera_pos - view.prev_camera_pos), box.extent);
    let prior = steady(project_box(was, view.prev_view_proj), view.jitter.zw);
    if prior.crosses_near { return 5u; }
    let now = steady(screen, view.jitter.xy);
    let shift = max(abs(now.lo - prior.lo), abs(now.hi - prior.hi));
    let travel_px = shift * f32(1u + absent);
    if compact && (any(now.lo < travel_px + 1.0) || any(now.hi > view.viewport.xy - travel_px - 1.0)) { return 1u; }
    if max(travel_px.x, travel_px.y) > 2.0 { return 6u; }

    if TRIAL_GROVE_SHELTER == 0u && winners == 0u { return 0u; }
    // Two losses alone are weak evidence through moving leaves. Require
    // the full prior pyramid to cover the swept rectangle, including an
    // extra pixel around the silhouette for the next jitter sample.
    let nearest = max(prior.nearest, now.nearest);
    let ray = length(was.center) * nearest / view.near;
    let limit = nearest / (1.0 + 20.0 * nearest / (view.near * max(ray, 1.0)));
    if !occluded(ScreenBox(min(prior.lo, now.lo) - 1.0, max(prior.hi, now.hi) + 1.0, limit, false)) {
        // A second guard for the experiment without full shelter:
        // a loss may wait a single frame, but never two in a row.
        if TRIAL_GROVE_HALF != 0u && compact && winners == 0u && absent == 0u && ((view.frame + key.x) & 1u) != 0u {
            return 0u;
        }
        return 7u;
    }
    if winners != 0u {
        // Keep every winner and rotate through the other bricks in four frames.
        grove_keep = spread_halves(winners | (0x1111u << ((view.frame + key.x) & 3u)));
        return 10u;
    }
    return 0u;
}

// A camera cut or new placement invalidates the old brick mask. Only
// groups and distant crowns can reuse it. Always keep nearby singles.
fn retry_mask(item: GpuVisibleCluster) -> u32 {
    let model = instances[item.instance];
    if (model.user & 8192u) == 0u || (model.user >> 16u) != 0u || model.pose != 0u
        || (model.flags & (INSTANCE_PART | INSTANCE_WHOLE)) != 0u
        || any(model.world[0] != model.prev_world[0]) || any(model.world[1] != model.prev_world[1])
        || any(model.world[2] != model.prev_world[2]) { return 0xffffffffu; }
    let key = brick_key(item, model);
    let record = raster_list[key.x];
    if (record & 0xffff0000u) != key.y { return 0xffffffffu; }
    let phase = (view.frame + key.x) & 3u;
    return spread_halves((record & 65535u) | (0x1111u << phase));
}

fn spread_halves(bits: u32) -> u32 {
    var keep = bits;
    // Each remembered bit keeps both halves of its brick.
    keep = (keep | (keep << 8u)) & 0x00ff00ffu;
    keep = (keep | (keep << 4u)) & 0x0f0f0f0fu;
    keep = (keep | (keep << 2u)) & 0x33333333u;
    keep = (keep | (keep << 1u)) & 0x55555555u;
    return keep | (keep << 1u);
}

@compute @workgroup_size(64)
fn cs_cluster_cull(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        let count = min(atomicLoad(&counters[C_CLUSTERS + params.pass_index]), CLUSTER_CAP);
        var first = Asked(count, NONE, NONE, false, false);
        if id.x < count {
            let cluster = cluster_queue[params.pass_index * CLUSTER_CAP + id.x].index & ~COMES;
            first.page = headers[cluster].page;
            first.child_page = headers[cluster].child_page;
            first.page_resident = resident(first.page);
            if first.child_page != NONE { first.child_page_resident = resident(first.child_page); }
        }
        asked = first;
    }
    known = workgroupUniformLoad(&asked);
    // Use the same HZB and projection as a delayed cluster. In particular,
    // don't use the final pyramid here, which includes the other retries.
    if params.pass_index == 1u && (view.flags & (VIEW_GROVE_CHECK | VIEW_ORTHO)) == VIEW_GROVE_CHECK && id.x < atomicLoad(&counters[C_GROVE_PRIOR]) {
        let offset = BRICK_RECORDS + 8u * VISIBLE_CAP + 2u * id.x;
        let instance = raster_list[offset];
        let cluster = raster_list[offset + 1u];
        let room = cluster_room(instance, headers[cluster], false);
        let box = world_box(instances[instance].world, view.camera_pos, room.center, room.extent);
        if occluded(steady(project_box(box, view.view_proj), view.jitter.xy)) { raster_list[offset + 1u] = NONE; }
    }
    var kind = DROP;
    var item = GpuWorkItem(0u, 0u);
    var triangles = 0u;
    var of_cubes = false;
    if id.x < known.count {
        item = enter(cluster_queue[params.pass_index * CLUSTER_CAP + id.x]);
        let comes = (item.index & COMES) != 0u;
        item.index &= ~COMES;
        let c = headers[item.index];
        triangles = (c.counts >> 8u) & 255u;
        of_cubes = (c.layout_bits & CLUSTER_BRICKS) != 0u;
        kind = judge_cluster(c, item.instance, item.index, comes);
    }
    var place = 0u;
    var shown = 0u;
    if kind != DROP {
        place = atomicAdd(&wanted[kind], 1u);
        if kind != CLUSTER_LATER {
            shown = atomicAdd(&wanted[VISIBLE], 1u);
            atomicAdd(&wanted[TRIANGLES], triangles);
            if of_cubes { atomicAdd(&wanted[CUBES], triangles); }
        }
    }
    workgroupBarrier();
    if local == 0u {
        if atomicLoad(&used_page) != 0u { stamp(known.page); }
        if atomicLoad(&used_child_page) != 0u { stamp(known.child_page); }
        take(CLUSTER_LATER, C_CLUSTERS + 1u);
        let count = take(VISIBLE, C_VISIBLE);
        // When not all of them fit, those that do take their places one by one below.
        crowded = places[VISIBLE] + count > VISIBLE_CAP;
        if !crowded {
            for (var bin = 0u; bin < 3u; bin++) { take(bin, C_RASTER + bin); }
            take(TRIANGLES, C_TRIANGLES);
            take(CUBES, C_CUBES);
        }
    }
    workgroupBarrier();
    if kind == DROP { return; }
    if kind == CLUSTER_LATER {
        let index = places[kind] + place;
        if auditing() && index < CLUSTER_CAP { raster_list[AUDIT_QUEUE + index] = audit_reason; }
        put_cluster(1u, index, item);
        return;
    }
    let visible = places[VISIBLE] + shown;
    if visible >= VISIBLE_CAP { atomicOr(&counters[C_OVERFLOW], OVERFLOW_VISIBLE | lost_aim()); return; }
    var at = places[kind] + place;
    if crowded {
        at = atomicAdd(&counters[C_RASTER + kind], 1u);
        atomicAdd(&counters[C_TRIANGLES], triangles);
        if of_cubes { atomicAdd(&counters[C_CUBES], triangles); }
    }
    if view.glow.z > 0.0 {
        let level = (instances[item.instance].user >> 12u) & 3u;
        if level != 0u && (instances[item.instance].flags & (INSTANCE_PART | INSTANCE_WHOLE)) == 0u {
            atomicAdd(&counters[C_VEGETATION + level - 1u], 1u);
        }
    }
    visible_clusters[visible] = GpuVisibleCluster(leave(item).instance, item.index);
    raster_list[kind * VISIBLE_CAP + at] = visible;
    if auditing() && of_cubes { audit_item(item, visible, id.x); }
    if of_cubes && (view.flags & (VIEW_BRICK_RETRY | VIEW_ORTHO)) == VIEW_BRICK_RETRY {
        if TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u {
            raster_list[BRICK_MASKS + visible] = grove_keep;
            if grove_keep != 0xffffffffu { deferred_halves(item.instance, item.index, ~grove_keep); }
        } else {
            raster_list[BRICK_MASKS + visible] = retry_mask(GpuVisibleCluster(item.instance, item.index));
        }
    }
}
