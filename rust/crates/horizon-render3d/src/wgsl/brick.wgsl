// brick.wgsl: draws clusters of bricks, which stand for far plants, see horizon-nanite/src/brick.rs. Goes after
// software.wgsl. Behind the triangles of such a cluster are the start of the lattice and the size of a cell, and then
// 3 words for each brick: 64 cells, full or empty, and its place in the lattice.
const BRICK_TRIANGLES = 6u;                       // X, Y and Z, each facing up its axis and then down
/// Cells are about as large as a pixel. Where a finer level isn't in memory yet they are larger, up to twice this.
const MOST_CELL_PX = 8.0;
/// Squares on a lattice that is turned leave gaps. This much larger they leave few, and the outline grows little.
const CELL_GROWTH = 1.15;

fn has_bricks(cluster: u32) -> bool { return (headers[cluster].layout_bits & CLUSTER_BRICKS) != 0u; }

/// 8 invocations a brick, each with 8 of its cells.
fn draw_bricks(visible: u32, item: GpuVisibleCluster, local: u32) {
    let brick = local >> 3u;
    if (brick + 1u) * BRICK_TRIANGLES > triangle_count(item.cluster) { return; }
    let data = cluster_data(item.cluster);
    let lattice = data + PREFIX_WORDS + vertex_count(item.cluster) * (2u + attribute_words(item.cluster)) +
        triangle_count(item.cluster);
    let words = lattice + 4u + brick * 3u;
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
    // The plane that faces the camera most. Shading turns a normal round together with its triangle, so the side is
    // chosen by where the normal has to point: to the camera.
    let size = abs(seen);
    var axis = select(1u, 0u, size.x >= size.y);
    axis = select(2u, axis, max(size.x, size.y) >= size.z);
    let away = dot(normal_of(item.cluster, data, brick * 4u), seen) > 0.0;
    let down = (seen[axis] > 0.0) != away;
    let payload = ((visible + 1u) << 7u) | (brick * BRICK_TRIANGLES + axis * 2u + u32(down));

    let up = vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y);
    let half_cell = 0.25 * CELL_GROWTH * start.w * instances[item.instance].max_scale * length(up) * view.viewport.y;
    let last = vec2<i32>(view.viewport.xy) - 1;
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
            for (var x = lo.x; x <= hi.x; x++) { plot(vec2<u32>(vec2<i32>(x, y)), depth, payload); }
        }
    }
}
