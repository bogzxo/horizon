// Spatial FXAA pass ported from Horizon shaders/post/fxaa.slang.
struct FxaaUniforms {
    step_thresholds: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: FxaaUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

fn fetch_scene(uv: vec2<f32>) -> vec4<f32> {
    let edge = 0.5 * uniforms.step_thresholds.xy;
    let clamped = clamp(uv, edge, vec2<f32>(1.0) - edge);
    return textureSampleLevel(source_tex, source_samp, clamped, 0.0);
}

fn luma_at(uv: vec2<f32>) -> f32 {
    return dot(fetch_scene(uv).rgb, vec3<f32>(0.299, 0.587, 0.114));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let x = vec2<f32>(uniforms.step_thresholds.x, 0.0);
    let y = vec2<f32>(0.0, uniforms.step_thresholds.y);

    let center = fetch_scene(uv);
    let m = dot(center.rgb, vec3<f32>(0.299, 0.587, 0.114));
    let n = luma_at(uv - y);
    let s = luma_at(uv + y);
    let w = luma_at(uv - x);
    let e = luma_at(uv + x);

    let hi = max(m, max(max(n, s), max(w, e)));
    let lo = min(m, min(min(n, s), min(w, e)));
    let contrast = hi - lo;
    if (contrast < max(uniforms.step_thresholds.w, hi * uniforms.step_thresholds.z)) {
        return center;
    }

    let nw = luma_at(uv - y - x);
    let ne = luma_at(uv - y + x);
    let sw = luma_at(uv + y - x);
    let se = luma_at(uv + y + x);

    let horizontal = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let vertical = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let across_y = horizontal >= vertical;

    let a = select(w, n, across_y);
    let b = select(e, s, across_y);
    let negative = abs(a - m) > abs(b - m);
    let normal_step = select(x, y, across_y) * select(1.0, -1.0, negative);
    let tangent_step = select(y, x, across_y);
    let neighbor = select(b, a, negative);

    let cutoff = abs(neighbor - m) * 0.25;
    let mid = (neighbor + m) * 0.5;
    let edge = uv + 0.5 * normal_step;

    var left = 1.0;
    var right = 1.0;
    var dl = 0.0;
    var dr = 0.0;
    for (var i: i32 = 0; i < 6; i = i + 1) {
        if (abs(dl) < cutoff) {
            dl = luma_at(edge - left * tangent_step) - mid;
        }
        if (abs(dr) < cutoff) {
            dr = luma_at(edge + right * tangent_step) - mid;
        }
        if (abs(dl) >= cutoff && abs(dr) >= cutoff) {
            break;
        }
        var advance = 4.0;
        if (i < 2) {
            advance = 1.0;
        } else if (i < 4) {
            advance = 2.0;
        }
        if (abs(dl) < cutoff) {
            left = left + advance;
        }
        if (abs(dr) < cutoff) {
            right = right + advance;
        }
    }

    let endpoint = select(dr, dl, left < right);
    var span = 0.0;
    if (endpoint * (m - mid) < 0.0) {
        span = 0.5 - min(left, right) / (left + right);
    }
    let average = (2.0 * (n + s + w + e) + nw + ne + sw + se) / 12.0;
    let subpixel = smoothstep(0.0, 1.0, abs(average - m) / max(contrast, 1e-6));
    let shift = max(span, 0.5 * subpixel * subpixel);
    return vec4<f32>(fetch_scene(uv + normal_step * shift).rgb, center.a);
}
