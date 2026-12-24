// brick.wgsl: draws clusters of bricks, whose data geometry.wgsl describes. Goes after software.wgsl.
const BRICK_TRIANGLES = 6u;                       // X, Y and Z, each facing up its axis and then down
/// Cells are about as large as a pixel. Where a finer level isn't in memory yet they are larger, up to twice this.
const MOST_CELL_PX = 8.0;
/// Squares on a lattice that is turned leave gaps. This much larger they leave few, and the outline grows little.
const CELL_GROWTH = 1.15;

/// How much of the pixels a level with this error has already. All levels of bricks of a mesh have the same sphere.
fn taken_over(cluster: u32, instance: u32, error: f32) -> f32 {
    let sphere = sphere_of(instance, headers[cluster].lod_sphere);
    let away = length(to_world(instances[instance].world, sphere.xyz) - view.camera_pos);
    let nearest = max(away - sphere.w * instances[instance].max_scale, view.near);
    let allowed = select(nearest * max(nearest * falloff(instance), 1.0), 1.0, (view.flags & VIEW_ORTHO) != 0u);
    let over = error * stretch_of(instance) * error_scale(instance) / allowed;
    return clamp((1.0 + fade() - over) / fade(), 0.0, 1.0);
}

/// The pixels of a level, from those the next coarser one has taken to those it has itself taken from the finer one.
fn own_pixels(cluster: u32, instance: u32) -> vec2<f32> {
    if fade() <= 0.0 { return vec2<f32>(0.0, 1.0); }
    let finer = headers[cluster].child_page;
    let alone = (headers[cluster].layout_bits & CLUSTER_FADES) == 0u || finer == NONE || page_slots[finer] == NONE;
    return vec2<f32>(taken_over(cluster, instance, headers[cluster].parent_error),
                     select(taken_over(cluster, instance, headers[cluster].self_error), 1.0, alone));
}

/// A number from 0 to 1 for each pixel, spread so that a few pixels next to each other have all kinds. It stays the same
/// from frame to frame, or a camera that stands still would see the mixture boil.
fn turn_of(pixel: vec2<i32>) -> f32 {
    return fract(52.9829189 * fract(dot(vec2<f32>(pixel), vec2<f32>(0.06711056, 0.00583715))));
}

/// 8 invocations a brick, each with 8 of its cells.
fn draw_bricks(visible: u32, item: GpuVisibleCluster, local: u32) {
    let brick = local >> 3u;
    if (brick + 1u) * BRICK_TRIANGLES > triangle_count(item.cluster) { return; }
    let data = cluster_data(item.cluster);
    let lattice = lattice_of(item.cluster, data);
    let words = lattice + 4u + brick * 4u;
    let layer = local & 7u;
    let cells = (geometry_heap[words + (layer >> 2u)] >> ((layer & 3u) * 8u)) & 255u;
    if cells == 0u { return; }
    let start = heap_vec4(lattice);
    let packed = geometry_heap[words + 2u];
    let place = vec3<f32>(vec3<u32>(packed, packed >> 11u, packed >> 22u) & vec3<u32>(2047u, 2047u, 1023u)) * 4.0;

    // The camera's way to the brick, in the mesh's own space.
    let world = instances[item.instance].world;
    let middle = to_world(world, start.xyz + (place + 2.0) * start.w) - view.camera_pos;
    let along = -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let sight = select(middle, along, (view.flags & VIEW_ORTHO) != 0u);
    let seen = world[0].xyz * sight.x + world[1].xyz * sight.y + world[2].xyz * sight.z;
    // The card that faces the camera most.
    let size = abs(seen);
    var axis = select(1u, 0u, size.x >= size.y);
    axis = select(2u, axis, max(size.x, size.y) >= size.z);
    let payload = ((visible + 1u) << 7u) | (brick * BRICK_TRIANGLES + axis * 2u + u32(seen[axis] > 0.0));

    let up = vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y);
    let half_cell = 0.25 * CELL_GROWTH * start.w * instances[item.instance].max_scale * length(up) * view.viewport.y;
    let last = vec2<i32>(view.viewport.xy) - 1;
    let own = own_pixels(item.cluster, item.instance);
    if own.x >= own.y { return; }
    for (var bit = 0u; bit < 8u; bit++) {
        if ((cells >> bit) & 1u) == 0u { continue; }
        let index = layer * 8u + bit;
        let cell = place + vec3<f32>(vec3<u32>(index, index >> 2u, index >> 4u) & vec3<u32>(3u)) + 0.5;
        let clip = view.view_proj * vec4<f32>(to_world(world, start.xyz + cell * start.w) - view.camera_pos, 1.0);
        if clip.w <= 0.0 || clip.z >= clip.w || clip.z <= 0.0 { continue; }
        let at = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let reach = min(half_cell / clip.w, MOST_CELL_PX);
        // Far off the screen the numbers would not fit an i32. Asked this way round, what is no number stays out too.
        if !(all(at >= vec2<f32>(-MOST_CELL_PX)) && all(at <= view.viewport.xy + MOST_CELL_PX)) { continue; }
        let lo = max(vec2<i32>(ceil(at - reach - 0.5)), vec2<i32>(0));
        let hi = min(vec2<i32>(ceil(at + reach - 0.5)) - 1, last);
        let depth = bitcast<u32>(clip.z / clip.w);
        for (var y = lo.y; y <= hi.y; y++) {
            for (var x = lo.x; x <= hi.x; x++) {
                let turn = turn_of(vec2<i32>(x, y));
                if turn >= own.x && turn < own.y { plot(vec2<u32>(vec2<i32>(x, y)), depth, payload); }
            }
        }
    }
}
