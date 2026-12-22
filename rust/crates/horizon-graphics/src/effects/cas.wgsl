// AMD FidelityFX CAS (contrast adaptive sharpening) with upsampling, ported from Horizon shaders/post/cas.slang.
struct CasUniforms {
    scale_offset: vec4<f32>,
    peak_scene: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: CasUniforms;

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

fn prx_lo_rcp(a: f32) -> f32 {
    return bitcast<f32>(0x7ef07ebbu - bitcast<u32>(a));
}

fn prx_med_rcp(a: f32) -> f32 {
    let b = bitcast<f32>(0x7ef19fffu - bitcast<u32>(a));
    return b * (-b * a + 2.0);
}

fn prx_lo_sqrt(a: f32) -> f32 {
    return bitcast<f32>((bitcast<u32>(a) >> 1u) + 0x1fbc4639u);
}

fn min3(x: f32, y: f32, z: f32) -> f32 {
    return min(x, min(y, z));
}

fn max3(x: f32, y: f32, z: f32) -> f32 {
    return max(x, max(y, z));
}

fn cas_load(p: vec2<i32>) -> vec3<f32> {
    let max_coord = max(vec2<i32>(uniforms.peak_scene.yz) - vec2<i32>(1, 1), vec2<i32>(0, 0));
    let clamped = clamp(p, vec2<i32>(0, 0), max_coord);
    let c = textureLoad(source_tex, clamped, 0).rgb;
    return c * c;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let ip = floor(in.pos.xy);
    var pp = ip * uniforms.scale_offset.xy + uniforms.scale_offset.zw;
    let fp = floor(pp);
    pp = pp - fp;
    let sp = vec2<i32>(fp);

    let b = cas_load(sp + vec2<i32>(0, -1));
    let e = cas_load(sp + vec2<i32>(-1, 0));
    let f = cas_load(sp);
    let c = cas_load(sp + vec2<i32>(1, -1));
    let g = cas_load(sp + vec2<i32>(1, 0));
    let h = cas_load(sp + vec2<i32>(2, 0));
    let i = cas_load(sp + vec2<i32>(-1, 1));
    let j = cas_load(sp + vec2<i32>(0, 1));
    let n = cas_load(sp + vec2<i32>(0, 2));
    let k = cas_load(sp + vec2<i32>(1, 1));
    let l = cas_load(sp + vec2<i32>(2, 1));
    let o = cas_load(sp + vec2<i32>(1, 2));

    let mnf_g = min3(min3(b.g, e.g, f.g), g.g, j.g);
    let mxf_g = max3(max3(b.g, e.g, f.g), g.g, j.g);
    let mng_g = min3(min3(c.g, f.g, g.g), h.g, k.g);
    let mxg_g = max3(max3(c.g, f.g, g.g), h.g, k.g);
    let mnj_g = min3(min3(f.g, i.g, j.g), k.g, n.g);
    let mxj_g = max3(max3(f.g, i.g, j.g), k.g, n.g);
    let mnk_g = min3(min3(g.g, j.g, k.g), l.g, o.g);
    let mxk_g = max3(max3(g.g, j.g, k.g), l.g, o.g);

    let ampf_g = prx_lo_sqrt(saturate(min(mnf_g, 1.0 - mxf_g) * prx_lo_rcp(max(mxf_g, 1e-6))));
    let ampg_g = prx_lo_sqrt(saturate(min(mng_g, 1.0 - mxg_g) * prx_lo_rcp(max(mxg_g, 1e-6))));
    let ampj_g = prx_lo_sqrt(saturate(min(mnj_g, 1.0 - mxj_g) * prx_lo_rcp(max(mxj_g, 1e-6))));
    let ampk_g = prx_lo_sqrt(saturate(min(mnk_g, 1.0 - mxk_g) * prx_lo_rcp(max(mxk_g, 1e-6))));

    let peak = uniforms.peak_scene.x;
    let wf_g = ampf_g * peak;
    let wg_g = ampg_g * peak;
    let wj_g = ampj_g * peak;
    let wk_g = ampk_g * peak;

    let thin_b = 1.0 / 32.0;
    let s = (1.0 - pp.x) * (1.0 - pp.y) * prx_lo_rcp(thin_b + (mxf_g - mnf_g));
    let t = pp.x * (1.0 - pp.y) * prx_lo_rcp(thin_b + (mxg_g - mng_g));
    let u = (1.0 - pp.x) * pp.y * prx_lo_rcp(thin_b + (mxj_g - mnj_g));
    let v = pp.x * pp.y * prx_lo_rcp(thin_b + (mxk_g - mnk_g));

    let qbe_g = wf_g * s;
    let qch_g = wg_g * t;
    let qf_g = wg_g * t + wj_g * u + s;
    let qg_g = wf_g * s + wk_g * v + t;
    let qj_g = wf_g * s + wk_g * v + u;
    let qk_g = wg_g * t + wj_g * u + v;
    let qin_g = wj_g * u;
    let qlo_g = wk_g * v;

    let rcp_wg = prx_med_rcp(
        2.0 * qbe_g + 2.0 * qch_g + 2.0 * qin_g + 2.0 * qlo_g + qf_g + qg_g + qj_g + qk_g
    );
    let pix = (
        b * qbe_g + e * qbe_g + c * qch_g + h * qch_g + i * qin_g + n * qin_g + l * qlo_g
            + o * qlo_g + f * qf_g + g * qg_g + j * qj_g + k * qk_g
    ) * rcp_wg;

    let light = saturate(pix);
    let alpha = textureSampleLevel(source_tex, source_samp, in.uv, 0.0).a;
    return vec4<f32>(sqrt(light), alpha);
}
