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
    tint_rgba: vec4<f32>,
    overlay_rgba: vec4<f32>,
    vignette_rgba: vec4<f32>,
    vignette_center: vec2<f32>,
    aspect_scale: vec2<f32>,
    vignette_intensity: f32,
    vignette_radius: f32,
    vignette_softness: f32,
    brightness: f32,
    saturation: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var t_source: texture_2d<f32>;
@group(0) @binding(1) var s_source: sampler;
@group(0) @binding(2) var<uniform> params: Params;

fn to_linear(colour: vec3<f32>) -> vec3<f32> {
    let c = max(colour, vec3<f32>(0.0));
    return select(
        c / 12.92,
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c >= vec3<f32>(0.04045),
    );
}

fn to_srgb(colour: vec3<f32>) -> vec3<f32> {
    let c = clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(
        c * 12.92,
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c >= vec3<f32>(0.0031308),
    );
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let src = textureSampleLevel(t_source, s_source, in.uv, 0.0);
    var alpha = clamp(src.a, 0.0, 1.0);
    var color = to_linear(src.rgb);

    // Multiplicative color tint in linear light weighted by tint alpha.
    let tint_w = clamp(params.tint_rgba.a, 0.0, 1.0);
    color = mix(color, color * params.tint_rgba.rgb, tint_w);

    // Saturation and brightness adjustment in linear Rec.709 luminance.
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    color = mix(vec3<f32>(luma), color, max(params.saturation, 0.0));
    color = color * max(params.brightness, 0.0);

    // Resolution- and aspect-aware radial vignette.
    let delta = (in.uv - params.vignette_center) * 2.0 * params.aspect_scale;
    let dist = length(delta);
    let inner = max(params.vignette_radius, 0.0);
    let outer = inner + max(params.vignette_softness, 1e-4);
    let vig = smoothstep(inner, outer, dist) * clamp(params.vignette_intensity, 0.0, 1.0);
    let vig_w = vig * clamp(params.vignette_rgba.a, 0.0, 1.0);
    color = mix(color, params.vignette_rgba.rgb, vig_w);

    // Screen wash / fade overlay using straight Porter-Duff 'over' compositing.
    let ov_a = clamp(params.overlay_rgba.a, 0.0, 1.0);
    if ov_a > 0.0 {
        let out_a = ov_a + alpha * (1.0 - ov_a);
        if out_a > 1e-6 {
            color = (params.overlay_rgba.rgb * ov_a + color * alpha * (1.0 - ov_a)) / out_a;
        } else {
            color = vec3<f32>(0.0);
        }
        alpha = out_a;
    }

    return vec4<f32>(to_srgb(color), alpha);
}
