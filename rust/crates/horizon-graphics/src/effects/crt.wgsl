struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(p[vid], 0.0, 1.0);
    out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
    return out;
}

struct Params {
    resolution: vec2<f32>,
    warp: vec2<f32>,
    hard_scan: f32,
    hard_bloom: f32,
    hard_pix: f32,
    scan_mean: f32,
    bloom_norm: f32,
    max_bloom: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var t_source: texture_2d<f32>;
@group(0) @binding(1) var s_source: sampler;
@group(0) @binding(2) var<uniform> params: Params;

fn warp_uv(pos: vec2<f32>) -> vec2<f32> {
    var p = pos * 2.0 - 1.0;
    p *= 1.0 + p.yx * p.yx * params.warp;
    return p * 0.5 + 0.5;
}

fn to_srgb(colour: vec3<f32>) -> vec3<f32> {
    let c = clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(
        c * 12.92,
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c >= vec3<f32>(0.0031308),
    );
}

fn sample_tube(uv: vec2<f32>) -> vec4<f32> {
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return vec4<f32>(0.0);
    }
    return textureSampleLevel(t_source, s_source, uv, 0.0);
}

fn beam(colour: vec3<f32>, narrow: f32, wide: f32) -> vec3<f32> {
    let brightest = max(max(colour.r, colour.g), max(colour.b, 1e-4));
    let inv_scan_denom = 1.0 / max(1.0 - params.scan_mean, 1e-4);
    let max_drive = 1.0 / max(params.scan_mean, 1e-4);
    let drive = clamp((1.0 / brightest - 1.0) * inv_scan_denom, 0.0, max_drive);
    let fill = min(1.0 - drive * params.scan_mean, params.max_bloom);
    return colour * (drive * narrow + fill * wide);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = warp_uv(in.uv);
    let pos = uv * params.resolution;

    // Derivatives must execute in uniform control flow across the quad.
    let footprint = fwidth(pos);
    let unresolvable = smoothstep(0.25, 0.5, max(footprint.x, footprint.y));

    let edge_alpha = textureSampleLevel(
        t_source,
        s_source,
        clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
        0.0,
    ).a;
    let mean_sample = sample_tube(uv);
    let mean = beam(mean_sample.rgb, params.scan_mean, 1.0);
    let out_alpha = clamp(edge_alpha, 0.0, 1.0);
    if unresolvable >= 1.0 {
        return vec4<f32>(to_srgb(mean), out_alpha);
    }

    let cell = floor(pos);
    let away = 0.5 - (pos - cell);

    let across = away.x + vec4<f32>(-2.0, -1.0, 1.0, 2.0);
    let sides = exp2(params.hard_pix * across * across);
    let centre = exp2(params.hard_pix * away.x * away.x);

    let three = 1.0 / max(sides.y + centre + sides.z, 1e-6);
    let five = 1.0 / max(sides.x + sides.y + centre + sides.z + sides.w, 1e-6);

    let down = away.y + vec3<f32>(-1.0, 0.0, 1.0);
    let narrow = exp2(params.hard_scan * down * down);
    let wide = exp2(params.hard_bloom * down * down) * params.bloom_norm;

    let texel = 1.0 / max(params.resolution, vec2<f32>(1.0));
    let middle = (cell + 0.5) * texel;

    let halves = vec2<f32>(sides.y, sides.z) + centre * 0.5;
    let half_at = vec2<f32>(
        -1.0 + centre * 0.5 / max(halves.x, 1e-6),
        sides.z / max(halves.y, 1e-6),
    ) * texel.x;

    let outer = vec2<f32>(sides.x + sides.y, sides.z + sides.w);
    let outer_at = vec2<f32>(
        -2.0 + sides.y / max(outer.x, 1e-6),
        1.0 + sides.w / max(outer.y, 1e-6),
    ) * texel.x;

    let above = middle.y - texel.y;
    let below = middle.y + texel.y;

    let line_a = (
        sample_tube(vec2<f32>(middle.x + half_at.x, above)).rgb * halves.x
        + sample_tube(vec2<f32>(middle.x + half_at.y, above)).rgb * halves.y
    ) * three;

    let line_b = (
        sample_tube(vec2<f32>(middle.x + outer_at.x, middle.y)).rgb * outer.x
        + sample_tube(middle).rgb * centre
        + sample_tube(vec2<f32>(middle.x + outer_at.y, middle.y)).rgb * outer.y
    ) * five;

    let line_c = (
        sample_tube(vec2<f32>(middle.x + half_at.x, below)).rgb * halves.x
        + sample_tube(vec2<f32>(middle.x + half_at.y, below)).rgb * halves.y
    ) * three;

    let colour =
        beam(line_a, narrow.x, wide.x)
        + beam(line_b, narrow.y, wide.y)
        + beam(line_c, narrow.z, wide.z);

    return vec4<f32>(to_srgb(mix(colour, mean, unresolvable)), out_alpha);
}
