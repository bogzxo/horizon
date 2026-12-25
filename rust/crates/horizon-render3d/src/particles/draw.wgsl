// draw.wgsl: draws the particles over the image, the furthest first. Goes after common.wgsl, types.wgsl, geometry.wgsl,
// gusts.wgsl, wind.wgsl, resolve.wgsl and shared.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<storage, read> shown: array<Shown>;
@group(0) @binding(2) var<storage, read> order: array<vec2<u32>>;
@group(0) @binding(3) var depth: texture_depth_2d;
/// 16 puffs: how dense each is, which way its surface looks, and how dense its tongue is, for one that is drawn out along its way.
@group(0) @binding(4) var puffs: texture_2d<f32>;
@group(0) @binding(5) var smooth_sampler: sampler;
/// Of the nearest layer of glass, 0 where there is none. One texel for `SIDE` 0.
@group(0) @binding(6) var glass_depth: texture_depth_2d;
/// Which of them are drawn: 0 all, 1 what is behind the nearest glass, before that is laid over the picture, and 2 the others,
/// after it. What is between two layers counts as behind both.
override SIDE: u32 = 0u;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,                       // from -1 to 1
    @location(1) @interpolate(flat) which: u32,
}
struct Drawn {
    @location(0) light: vec4<f32>,
    /// How much of a pixel is new in this frame, for taa.wgsl.
    @location(1) fresh: vec4<f32>,
}

fn around(turn: f32, v: vec2<f32>) -> vec2<f32> {
    let c = cos(turn);
    let s = sin(turn);
    return vec2<f32>(c * v.x - s * v.y, s * v.x + c * v.y);
}

@vertex
fn vs_particles(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Corner {
    var out: Corner;
    out.at = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    let entry = order[instance];
    if entry.x == 0u { return out; }
    let which = entry.y;
    let center = shown[which].center;
    let size = shown[which].size;
    // Two triangles: 0 1 2 and 2 1 3.
    let place = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u)[vertex];
    let uv = vec2<f32>(f32(place & 1u), f32(place >> 1u)) * 2.0 - 1.0;
    let forward = select(center / max(length(center), 1.0e-4), -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z),
        (view.flags & VIEW_ORTHO) != 0u);
    var right = normalize(vec3<f32>(view.view_proj[0].x, view.view_proj[1].x, view.view_proj[2].x));
    var up = normalize(cross(right, forward));
    right = normalize(cross(forward, up));
    var offset: vec3<f32>;
    let along = shown[which].along - forward * dot(shown[which].along, forward);
    let long = length(along);
    if long > 1.0e-5 {
        // Drawn out along its way, as the camera sees it.
        let way = along / long;
        offset = cross(way, forward) * uv.x * size + way * uv.y * (size + long);
    } else {
        let turned = around(shown[which].turn, uv);
        offset = (right * turned.x + up * turned.y) * size;
    }
    out.at = view.view_proj * vec4<f32>(center + offset, 1.0);
    out.uv = uv;
    out.which = which;
    return out;
}

/// Metres along the view from the camera to a depth, in a perspective one.
fn metres(z: f32) -> f32 { return view.near / max(z, 1.0e-9); }

@fragment
fn fs_particles(in: Corner) -> Drawn {
    let which = in.which;
    var out: Drawn;
    let pane = select(0.0, textureLoad(glass_depth, vec2<u32>(in.at.xy), 0), SIDE != 0u);
    if SIDE != 0u && (pane > 0.0 && in.at.z < pane) != (SIDE == 1u) { discard; }
    let more = shown[which].more;
    let across = dpdx(in.uv) * 0.5;
    let down = dpdy(in.uv) * 0.5;
    var color = shown[which].color;
    let r2 = dot(in.uv, in.uv);
    var share = 0.0;
    var hot = 1.0;
    // The way it bends towards the light, across the picture.
    var bent = in.uv * 0.8;
    let material = more >> 16u;
    let look = shown[which].look;
    if material != 0xffffu {
        let uv = in.uv * vec2<f32>(0.5, -0.5) + 0.5;
        let texel = sample_map(COLOR_MAP, materials[material].base_color_map, uv, across * vec2<f32>(1.0, -1.0), down * vec2<f32>(1.0, -1.0), vec4<f32>(0.0));
        color = vec4<f32>(color.rgb * texel.rgb, color.a);
        share = texel.a;
        bent = around(shown[which].turn, bent);
    } else if look == LOOK_SMOKE {
        let cell = vec2<f32>(f32(more & 3u), f32((more >> 2u) & 3u));
        let uv = (cell + 0.5 + in.uv * 0.49) * 0.25;
        let puff = textureSampleGrad(puffs, smooth_sampler, uv, across * 0.245, down * 0.245);
        // It is eaten up from its thin places on, so that it breaks apart and doesn't only get fainter.
        let edge = 0.03 + 0.42 * shown[which].age;
        share = smoothstep(edge, edge + 0.42, select(puff.r, puff.a, (more & DRAWN_OUT) != 0u));
        bent = around(shown[which].turn, puff.gb * 2.0 - 1.0);
    } else if look == LOOK_SPARK {
        let side = 1.0 - in.uv.x * in.uv.x;
        share = max(side, 0.0) * side * max(1.0 - in.uv.y * in.uv.y, 0.0);
        hot = 0.6 + 1.4 * share;
    } else if look == LOOK_DROP {
        let end = in.uv.y * in.uv.y;
        share = max(1.0 - in.uv.x * in.uv.x, 0.0) * max(1.0 - end * end, 0.0);
    } else {
        let left = max(1.0 - r2, 0.0);
        share = left * left;
        bent = around(shown[which].turn, bent);
    }

    // Where it touches a surface it gets thinner, instead of ending in a line.
    if shown[which].soft > 0.0 {
        let there = textureLoad(depth, vec2<u32>(in.at.xy), 0);
        var gap = metres(there) - metres(in.at.z);
        let deep = abs(length(vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z)));
        if (view.flags & VIEW_ORTHO) != 0u { gap = (in.at.z - there) / deep; }
        // On both sides of a pane too.
        if pane > 0.0 {
            gap = min(gap, abs(select(metres(pane) - metres(in.at.z), (in.at.z - pane) / deep, (view.flags & VIEW_ORTHO) != 0u)));
        }
        share *= smoothstep(0.0, 1.0, gap / shown[which].soft);
    }
    let opacity = color.a * share;
    if opacity < 0.002 { discard; }

    let xy = unpack2x16float(shown[which].direct.x);
    let direct = vec3<f32>(xy, unpack2x16float(shown[which].direct.y).x);
    let behind = select(1.0, -1.0, (more & (1u << 12u)) != 0u);
    let facing = vec3<f32>(bent, sqrt(max(1.0 - dot(bent, bent), 0.0)));
    let toward = shown[which].toward;
    let way = vec3<f32>(toward, behind * sqrt(max(1.0 - dot(toward, toward), 0.0)));
    // Light goes round and into a puff, so its far side isn't black.
    let taken = 0.35 + 0.65 * clamp(dot(facing, way) * 0.6 + 0.4, 0.0, 1.0);
    var light = color.rgb * (shown[which].air + direct * taken) + shown[which].glow * hot;
    let fog = vec4<f32>(unpack2x16float(shown[which].fog.x), unpack2x16float(shown[which].fog.y));
    let covers = f32((more >> 4u) & 255u) / 255.0;
    light = light * (1.0 - fog.a) + fog.rgb * covers;
    out.light = vec4<f32>(min(light, vec3<f32>(60000.0)) * opacity, opacity * covers);
    out.fresh = vec4<f32>(opacity);
    return out;
}
