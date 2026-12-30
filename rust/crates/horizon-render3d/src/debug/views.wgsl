// views.wgsl: views of the G-buffer and of what the lists of culling hold. The colors are those of `DebugView::legend`.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var gb_normal: texture_2d<u32>;
@group(0) @binding(3) var gb_params: texture_2d<f32>;
@group(0) @binding(4) var gb_color: texture_2d<f32>;
@group(0) @binding(5) var made: texture_2d<f32>;                 // what a pass before left for this one
@group(0) @binding(6) var made_depth: texture_depth_2d;
@group(0) @binding(7) var<uniform> corners: array<vec4<f32>, 8>;  // of a frozen view, relative to the camera

const NOTHING_THERE = vec4<f32>(0.11, 0.12, 0.14, 1.0);

@vertex
fn vs_view(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>(i & 1u, i >> 1u)) * 4.0 - 1.0, 0.0, 1.0);
}

fn is_sky(pixel: vec2<u32>) -> bool { return textureLoad(depth, pixel, 0) == 0.0; }

/// X, Y and Z of the world as red, green and blue, with 0 in the middle.
@fragment
fn fs_normals(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    if is_sky(pixel) { return NOTHING_THERE; }
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return vec4<f32>(normalize(n) * 0.5 + 0.5, 1.0);
}

/// Green is the roughness and blue the metallic value, as in the maps of a material.
@fragment
fn fs_roughness_metallic(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    if is_sky(pixel) { return NOTHING_THERE; }
    let params = textureLoad(gb_params, pixel, 0);
    // Its square root, see shade.wgsl. Hair, fabric and skin have something else there.
    let kind = u32(params.a * 255.0 + 0.5) & 15u;
    let metallic = select(textureLoad(gb_color, pixel, 0).a, 0.0, kind == CLASS_HAIR || kind == CLASS_FABRIC || kind == CLASS_SKIN);
    return vec4<f32>(0.0, params.x, metallic * metallic, 1.0);
}

/// Goes into `gb_color` before anything is lit: every surface is of the same grey, and none is metal.
@fragment
fn fs_neutral(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    if is_sky(vec2<u32>(at.xy)) { discard; }
    return vec4<f32>(vec3<f32>(sqrt(0.5)), 0.0);
}

@fragment
fn fs_kept(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return textureLoad(made, vec2<u32>(at.xy), 0); }

/// How many triangles lie on a pixel, a step for each time that they double.
@fragment
fn fs_overdraw(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let count = textureLoad(made, vec2<u32>(at.xy), 0).x * 255.0;
    if count < 0.5 { return NOTHING_THERE; }
    var steps = array<vec3<f32>, 5>(
        vec3<f32>(0.26, 0.04, 0.41), vec3<f32>(0.58, 0.15, 0.40), vec3<f32>(0.87, 0.32, 0.23),
        vec3<f32>(0.99, 0.65, 0.04), vec3<f32>(0.99, 1.00, 0.64));
    let step = clamp(log2(count), 0.0, 4.0);
    let low = min(u32(step), 3u);
    return vec4<f32>(mix(steps[low], steps[low + 1u], step - f32(low)), 1.0);
}

/// Each reason has lines of its own direction, for those who can't tell the colors apart.
fn on_a_line(pixel: vec2<u32>, why: u32) -> bool {
    switch why {
        case 1u: { return (pixel.x + pixel.y) % 8u < 2u; }                // outside of the view
        case 2u: { return (pixel.x + 7u * (pixel.y % 8u)) % 8u < 2u; }    // occluded
        case 3u: { return pixel.y % 8u < 2u; }                            // backfacing
        default: { return true; }                                         // too small
    }
}

/// What was left out over the finished image: whole where nothing drawn is in front of it, and as lines where something is.
@fragment
fn fs_left_out(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    let there = textureLoad(made_depth, pixel, 0);
    if there == 0.0 { discard; }
    let color = textureLoad(made, pixel, 0);
    let line = on_a_line(pixel, u32(color.a * 4.0 + 0.5));
    var part = select(0.75, 0.95, line);
    if there < textureLoad(depth, pixel, 0) { part = select(0.0, 0.55, line); }
    return vec4<f32>(color.rgb * part, part);
}

/// The edges of a frozen view: the rectangle of its near plane, one far ahead, and what joins them.
@fragment
fn fs_frustum(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let scene = textureLoad(depth, vec2<u32>(at.xy), 0);
    var white = 0.0;
    var black = 0.0;
    for (var i = 0u; i < 12u; i++) {
        let side = i % 4u;
        let next = (side + 1u) % 4u;
        let ring = (i / 4u) * 4u;
        // Two rectangles of four edges, and then the four between them.
        var a = view.view_proj * vec4<f32>(corners[select(ring, 0u, ring == 8u) + side].xyz, 1.0);
        var b = view.view_proj * vec4<f32>(corners[select(ring + next, 4u + side, ring == 8u)].xyz, 1.0);
        // Only what is before the eye has a place on the screen.
        let least = 1.0e-3;
        if a.w < least && b.w < least { continue; }
        if a.w < least { a = mix(a, b, (least - a.w) / (b.w - a.w)); }
        if b.w < least { b = mix(b, a, (least - b.w) / (a.w - b.w)); }
        let p = (a.xy / a.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let q = (b.xy / b.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let along = q - p;
        let t = clamp(dot(at.xy - p, along) / max(dot(along, along), 1.0e-6), 0.0, 1.0);
        let away = distance(at.xy, p + along * t);
        let shows = select(0.35, 1.0, mix(a.z / a.w, b.z / b.w, t) >= scene);
        white = max(white, clamp(1.8 - away, 0.0, 1.0) * shows);
        black = max(black, clamp(3.0 - away, 0.0, 1.0) * shows);
    }
    if black == 0.0 { discard; }
    return vec4<f32>(vec3<f32>(white), black);
}
