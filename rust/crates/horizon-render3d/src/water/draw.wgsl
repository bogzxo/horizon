// draw.wgsl (water): the depth of the surface, as rings of squares around the camera, each with squares twice as large as the one
// inside it. Goes after common.wgsl and waves.wgsl. The winning fragment identifies the surface for lighting.
@group(0) @binding(0) var<uniform> view: GpuView;

/// A square of `SQUARES` x `SQUARES`, without the part that the ring inside it has.
struct Ring { corner: vec2<f32>, side: f32, water: u32, hole_from: vec2<f32>, hole_to: vec2<f32> }
@group(0) @binding(1) var<uniform> rings: array<Ring, 512>;
const SQUARES = 64u;

@group(0) @binding(2) var<storage, read> shores: array<u32>;
const HAS_SHORE = 4u;
const SHORE_SIDE = 256u;
struct LakeVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) mark: u32,
    @location(1) local: vec2<f32>,
    @location(2) @interpolate(flat) shore: u32,
}
fn edge_distance(index: u32) -> f32 {
    let packed = shores[index >> 2u];
    return f32(i32((packed >> (8u * (index & 3u))) & 255u) - 128) * 0.25;
}
@fragment
fn fs_water(in: LakeVertex) -> @location(0) u32 {
    if in.shore != 0u {
        // Test the displaced surface. The terrain depth still clips the last
        // half metre of overlap, including high ground inside the shoreline.
        let p = clamp(in.local * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) * f32(SHORE_SIDE - 1u);
        let cell = min(vec2<u32>(p), vec2<u32>(SHORE_SIDE - 2u));
        let t = p - vec2<f32>(cell);
        let i = ((in.shore - 1u) * SHORE_SIDE + cell.y) * SHORE_SIDE + cell.x;
        let a = mix(edge_distance(i), edge_distance(i + 1u), t.x);
        let b = mix(edge_distance(i + SHORE_SIDE), edge_distance(i + SHORE_SIDE + 1u), t.x);
        if mix(a, b, t.y) > 0.5 { discard; }
    }
    return in.mark;
}

@vertex
fn vs_water(@builtin(vertex_index) index: u32, @builtin(instance_index) number: u32) -> LakeVertex {
    let ring = rings[number];
    let w = waters.all[ring.water];
    let square = index / 6u;
    let corner = vec2<u32>(square % SQUARES, square / SQUARES);
    let start = ring.corner + vec2<f32>(corner) * ring.side;
    // All six corners in one place draw nothing.
    if all(start > ring.hole_from - 0.5 * ring.side) && all(start < ring.hole_to - 0.5 * ring.side) { return LakeVertex(vec4<f32>(0.0), 0u, vec2<f32>(0.0), 0u); }
    // Two triangles: 0 1 2, 2 1 3.
    let which = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u)[index % 6u];
    var q = start + vec2<f32>(f32(which & 1u), f32(which >> 1u)) * ring.side;
    // Towards the edge of the ring every other point goes to the one beside it, so that the edge is that of the next ring.
    let eye = into_water(w, -w.place);
    let away = abs(q - eye.xz);
    let share = clamp((max(away.x, away.y) / (f32(SQUARES) * 0.5 * ring.side) - 0.6) / 0.3, 0.0, 1.0);
    let pair = 2.0 * ring.side;
    q -= (q - floor(q / pair + 0.25) * pair) * share;
    q = inside(w, q);
    let level = mesh_level(w, distance(vec3<f32>(q.x, 0.0, q.y), eye));
    let by = moved_from(w, q, level);
    let place = out_of_water(w, vec3<f32>(q.x + by.x, by.y, q.y + by.z)) + w.place;
    let shore = select(0u, ring.water + 1u, (w.flags & HAS_SHORE) != 0u);
    return LakeVertex(view.view_proj * vec4<f32>(place, 1.0), (ring.water << 13u) + 1u, (q + by.xz) / w.half, shore);
}
