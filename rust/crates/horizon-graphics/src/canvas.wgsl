// Quads and triangle meshes of a Canvas. Positions are logical pixels from the top left, the
// viewport uniform scales them to the output. Colors are straight alpha, except in the
// *_premult entry points, where the tint and the texels are already multiplied by their alpha
// (BlendMode::Premultiplied), so shape coverage scales every channel and the sRGB encoding is
// applied to the color under the alpha.
struct Screen {
    size: vec2f,
    physical_scale: f32,
    srgb: u32,
}
@group(0) @binding(0) var<uniform> screen: Screen;
@group(1) @binding(0) var texture: texture_2d<f32>;
@group(1) @binding(1) var filtering: sampler;

// Bits of the style z component:
//   1: gradient runs across instead of down
//   2: smooths the edge of a quad that is not axis aligned
//   4: single-channel SDF atlas in texture alpha (style.w = 2 * spread texels, style.y = threshold bias)
//   8: multi-channel MSDF atlas in texture RGB decoded via median3
//   16, 32: written by an auxiliary pass, which has a map
//   64 to 8192: how much light the quad gives off itself, 0 to 255
//   16384: a shadow caster
//   32768, 65536, 131072: which auxiliary pass
//   262144: grayscale glyph coverage
//   524288: project a GPU layer using a newer camera pose
const PROJECT_LAYER: u32 = 524288u;
const HORIZONTAL: u32 = 1u;
const SMOOTH_EDGE: u32 = 2u;
const SDF_FIELD: u32 = 4u;
const MSDF_FIELD: u32 = 8u;
const GLYPH_GRAY: u32 = 262144u;

struct Fragment {
    @builtin(position) position: vec4f,
    @location(0) unit: vec2f,
    @location(1) local: vec2f,
    @location(2) color: vec4f,
    @location(3) @interpolate(flat) half_size: vec2f,
    @location(4) @interpolate(flat) style: vec4f,
    @location(5) @interpolate(flat) texels: vec4f,
    @location(6) @interpolate(flat) tangent: vec4f,
}

@vertex fn vs(@builtin(vertex_index) index: u32,
              @location(0) origin_x: vec4f, @location(1) y_size: vec4f,
              @location(2) texels: vec4f, @location(3) start: vec4f,
              @location(4) end: vec4f, @location(5) style: vec4f) -> Fragment {
    let corners = array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
    let corner = corners[index];
    let size = y_size.zw;
    let flags = u32(style.z);
    // A quad that is turned is grown by one output pixel all round, so its smoothed edge has the
    // outer half of its ramp to fall off into instead of being cut by the quad.
    let across = vec2f(max(length(origin_x.zw), 0.000001), max(length(y_size.xy), 0.000001));
    let pad = select(vec2f(0), size / across / screen.physical_scale, (flags & SMOOTH_EDGE) != 0u);
    let unit = corner + (corner * 2. - vec2f(1)) * pad / size;
    let point = origin_x.xy + origin_x.zw * unit.x + y_size.xy * unit.y;
    var out: Fragment;
    out.position = vec4f(point * (screen.physical_scale / screen.size) * vec2f(2,-2) + vec2f(-1,1), 0, 1);
    out.unit = unit;
    out.local = (unit - vec2f(0.5)) * size;
    out.half_size = 0.5 * size;
    let along = clamp(select(unit.y, unit.x, (flags & HORIZONTAL) != 0u), 0., 1.);
    out.color = mix(start, end, along);
    out.style = style;
    out.texels = texels;
    if (flags & PROJECT_LAYER) != 0u {
        // The perspective divider interpolates (source.xy, source.z) across
        // both triangles. Keep the displayed corners fixed in clip space.
        let source = mat3x3f(start.xyz, end.xyz, texels.xyz) * vec3f(unit, 1.);
        out.position = out.position / source.z;
        out.unit = source.xy / source.z;
        out.color = vec4f(1.);
        out.texels = vec4f(0., 0., 1., 1.);
        out.style = vec4f(0.);
        out.tangent = vec4f(1., 0., 0., 1.);
        return out;
    }
    out.tangent = vec4f(origin_x.zw / across.x * sign(texels.z-texels.x),
                       y_size.xy / across.y * sign(texels.w-texels.y));
    return out;
}

fn round_box(p:vec2f, half_size:vec2f, radius:f32) -> f32 {
    let q = abs(p) - half_size + radius;
    return length(max(q,vec2f(0))) + min(max(q.x,q.y),0.) - radius;
}
fn linear(c:vec3f) -> vec3f {
    return select(pow(max((c + 0.055) / 1.055, vec3f(0)), vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}
// What the target stores. An sRGB view encodes what the shader writes, so the color is brought to
// linear light first. A premultiplied color is divided by its alpha for that, as the curve is
// only meaningful for the color itself.
fn encode(color: vec4f, premult: bool) -> vec4f {
    if screen.srgb == 0u {
        return color;
    }
    if premult {
        let straight = select(vec3f(0), color.rgb / color.a, color.a > 0.);
        return vec4f(linear(straight) * color.a, color.a);
    }
    return vec4f(linear(color.rgb), color.a);
}

fn median3(rgb: vec3f) -> f32 {
    return max(min(rgb.r, rgb.g), min(max(rgb.r, rgb.g), rgb.b));
}

// DirectWrite enhanced contrast (GLYPH_CONTRAST = 0.5) matching Horizon C# ui.slang.
fn glyph_coverage_curve(c: f32, gamma: f32) -> f32 {
    let clamped = saturate(c);
    let lifted = clamp(clamped * 1.5 / (clamped * 0.5 + 1.0), 0.0, 1.0);
    return pow(lifted, gamma);
}

fn glyph_coverage_curve3(c: vec3f, gamma: f32) -> vec3f {
    let clamped = clamp(c, vec3f(0.0), vec3f(1.0));
    let lifted = clamp(clamped * 1.5 / (clamped * 0.5 + 1.0), vec3f(0.0), vec3f(1.0));
    return pow(lifted, vec3f(gamma));
}

// Luminance-adaptive glyph gamma. When blending in linear light on an _Srgb swapchain,
// compensate the curve so light-on-dark fringes stay crisp without grey halos.
fn glyph_gamma(srgb_color: vec3f) -> f32 {
    let light = saturate(dot(srgb_color, vec3f(0.2126, 0.7152, 0.0722)));
    if screen.srgb != 0u {
        return mix(0.88, 1.62, light);
    }
    return mix(1.15, 0.80, light);
}

fn shade(in: Fragment, premult: bool) -> vec4f {
    // The pad ring of a grown quad reads the edge texel, never the neighbour in an atlas.
    // Sample and compute implicit screen-space derivatives in uniform control flow only.
    let uv = mix(in.texels.xy, in.texels.zw, clamp(in.unit, vec2f(0), vec2f(1)));
    let texel = textureSample(texture, filtering, uv);
    let tex_size = max(vec2f(textureDimensions(texture)), vec2f(1.0));
    let uv_fw = fwidth(uv);

    let flags = u32(in.style.z);
    let is_msdf = (flags & MSDF_FIELD) != 0u;
    let is_sdf = (flags & SDF_FIELD) != 0u;
    let is_glyph_gray = (flags & GLYPH_GRAY) != 0u;
    let is_dist_field = is_sdf || is_msdf;

    let sd = select(texel.a, median3(texel.rgb), is_msdf);
    let sd_fw = max(fwidth(sd), 0.0001);

    let distance = round_box(in.local, in.half_size, in.style.x);
    let step = max(fwidth(distance), 0.0001);

    var color = select(in.color * texel, in.color, is_dist_field);
    var coverage = 1.0;

    if is_glyph_gray {
        let gamma = glyph_gamma(in.color.rgb);
        let curved = glyph_coverage_curve(texel.a, gamma);
        color = vec4f(in.color.rgb, in.color.a * curved);
    } else if is_dist_field {
        var shape_coverage = 1.0;
        if (flags & SMOOTH_EDGE) != 0u {
            shape_coverage = clamp(0.5 - distance / step, 0.0, 1.0);
        }
        let edge = clamp(0.5 - in.style.y, 0.01, 0.99);
        var sdf_coverage = 0.0;
        if in.style.w > 0.0 {
            let unit_range = vec2f(in.style.w) / tex_size;
            let screen_tex_size = vec2f(1.0) / max(uv_fw, vec2f(1.0e-6));
            let screen_px_range = max(0.5 * dot(unit_range, screen_tex_size), 1.0);
            let screen_px_distance = screen_px_range * (sd - edge);
            sdf_coverage = clamp(screen_px_distance + 0.5, 0.0, 1.0);
        } else {
            sdf_coverage = clamp((sd - edge) / sd_fw + 0.5, 0.0, 1.0);
        }
        coverage = shape_coverage * sdf_coverage;
    } else if in.style.w > 0.0 {
        coverage = 1.0 - smoothstep(-in.style.w * 2.0, 0.0, distance);
    } else if in.style.x > 0.0 || in.style.y > 0.0 || (flags & SMOOTH_EDGE) != 0u {
        coverage = clamp(0.5 - distance / step, 0.0, 1.0);
        if in.style.y > 0.0 {
            coverage -= clamp(0.5 - (distance + in.style.y) / step, 0.0, 1.0);
        }
    }

    if premult {
        color = color * coverage;
    } else {
        color.a = color.a * coverage;
    }
    if (flags & 16u) != 0u {
        // Roughness, metalness and openness: the map of Image::pbr_surface times the factors.
        if (flags & 65536u) != 0u {
            let orm = select(vec3f(1.), texel.rgb, (flags & 32u) != 0u);
            return vec4f(in.color.r * orm.g, in.color.g * orm.b, orm.r, color.a);
        }
        // The light a surface gives off, as a root so that eight bits reach four times white.
        if (flags & 131072u) != 0u {
            let glow = select(vec3f(0.), texel.rgb * in.color.r, (flags & 32u) != 0u);
            return vec4f(sqrt(clamp(glow / 4., vec3f(0.), vec3f(1.))), color.a);
        }
        if (flags & 32768u) != 0u {
            let shine = select(0., texel.r, (flags & 32u) != 0u);
            let receiver = select(0.4, max(0.4, color.a), (flags & 16384u) != 0u);
            return vec4f(shine, receiver, 0., color.a);
        }
        // RG = screen normal, B below midpoint = baked AO, above = self-light.
        var n = vec2f(0.);
        var open = 1.;
        if (flags & 32u) != 0u {
            // The red of the colour is how far the normals lean.
            var xy = (texel.rg * 255. - 128.) / 127. * in.color.r;
            xy /= max(1., length(xy));
            n = in.tangent.xy * xy.x - in.tangent.zw * xy.y;
            open = texel.b;
        }
        let b = select(open * 128.,128. + 127. * in.color.b,in.color.b > 0.);
        return vec4f((n * 127. + 128.) / 255., b / 255.,color.a);
    }
    return encode(color, premult);
}

@fragment fn fs(in: Fragment) -> @location(0) vec4f {
    return shade(in, false);
}
@fragment fn fs_premult(in: Fragment) -> @location(0) vec4f {
    return shade(in, true);
}

struct MeshVertex {
    @location(0) position: vec2f,
    @location(1) uv: vec2f,
    @location(2) color: vec4f,
}

struct MeshFragment {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
}

@vertex fn mesh_vs(v: MeshVertex) -> MeshFragment {
    var out: MeshFragment;
    out.position = vec4f(v.position * (screen.physical_scale / screen.size) * vec2f(2,-2) + vec2f(-1,1), 0, 1);
    out.uv = v.uv;
    out.color = v.color;
    return out;
}

fn mesh_output(c: vec4f, marker: f32) -> vec4f {
    if marker == -4. { return vec4f(1., 0., 1., c.a); }
    if marker == -5. { return vec4f(0., 0., 0., c.a); }
    if marker == -3. { return vec4f(0., 0.4, 0., c.a); }
    return select(encode(c,false),vec4f(vec3f(128./255.),c.a),marker == -2.);
}

@fragment fn mesh_fs(in: MeshFragment) -> @location(0) vec4f {
    let c = in.color * textureSample(texture, filtering, in.uv);
    return mesh_output(c, in.color.r);
}
@fragment fn mesh_fs_premult(in: MeshFragment) -> @location(0) vec4f {
    return encode(in.color * textureSample(texture, filtering, in.uv), true);
}

// The Dst factor multiplies in target space. Weight straight RGB after encoding
// so zero-alpha texels and antialiased edges preserve the destination.
@fragment fn fs_multiply(in: Fragment) -> @location(0) vec4f {
    let c = shade(in, false);
    return vec4f(c.rgb * c.a, c.a);
}

fn shade_subpixel_erase(in: Fragment) -> vec4f {
    let uv = mix(in.texels.xy, in.texels.zw, clamp(in.unit, vec2f(0.0), vec2f(1.0)));
    let texel = textureSample(texture, filtering, uv);
    let gamma = glyph_gamma(in.color.rgb);
    let erase = glyph_coverage_curve3(texel.rgb, gamma) * in.color.a;
    return vec4f(erase, 0.0);
}

fn shade_subpixel_ink(in: Fragment) -> vec4f {
    let uv = mix(in.texels.xy, in.texels.zw, clamp(in.unit, vec2f(0.0), vec2f(1.0)));
    let texel = textureSample(texture, filtering, uv);
    let gamma = glyph_gamma(in.color.rgb);
    let erase = glyph_coverage_curve3(texel.rgb, gamma) * in.color.a;
    let ink = select(in.color.rgb, linear(in.color.rgb), screen.srgb != 0u);
    let a = max(erase.r, max(erase.g, erase.b));
    return vec4f(ink * erase, a);
}

@fragment fn fs_subpixel_erase(in: Fragment) -> @location(0) vec4f {
    return shade_subpixel_erase(in);
}
@fragment fn fs_subpixel_ink(in: Fragment) -> @location(0) vec4f {
    return shade_subpixel_ink(in);
}
@fragment fn mesh_fs_multiply(in: MeshFragment) -> @location(0) vec4f {
    let c = encode(in.color * textureSample(texture, filtering, in.uv), false);
    return vec4f(c.rgb * c.a, c.a);
}

@fragment fn fs_mask(in: Fragment) -> @location(0) vec4f {
    let c = shade(in, false);
    if c.a <= 0.0 { discard; }
    return c;
}
@fragment fn mesh_fs_mask(in: MeshFragment) -> @location(0) vec4f {
    let c = in.color * textureSample(texture, filtering, in.uv);
    if c.a <= 0.0 { discard; }
    return c;
}

// Faded paint only. Each inverse transform maps the fragment center to a
// signed distance from the top in the coordinate space of that scope.
struct VerticalFade {
    row: vec4f,
    lengths: vec4f,
}
@group(2) @binding(0) var<uniform> fades: array<VerticalFade, 256>;

fn vertical_coverage(position: vec2f) -> f32 {
    let point = vec3f(position / screen.physical_scale, 1.);
    let count = u32(fades[0].lengths.z);
    var alpha = 1.;
    for (var i = 0u; i < count; i++) {
        let f = fades[i];
        let y = dot(point, f.row.xyz);
        let top = select(1., saturate(y / max(f.lengths.x, 1e-8)), f.lengths.x > 0.);
        let bottom = select(1., saturate((f.row.w - y) / max(f.lengths.y, 1e-8)), f.lengths.y > 0.);
        alpha *= min(top, bottom);
    }
    return alpha;
}

fn fade_straight(c: vec4f, position: vec2f) -> vec4f {
    return vec4f(c.rgb, c.a * vertical_coverage(position));
}

@fragment fn fs_fade(in: Fragment) -> @location(0) vec4f {
    return fade_straight(shade(in, false), in.position.xy);
}
@fragment fn fs_fade_premult(in: Fragment) -> @location(0) vec4f {
    return shade(in, true) * vertical_coverage(in.position.xy);
}
@fragment fn fs_fade_multiply(in: Fragment) -> @location(0) vec4f {
    let c = fade_straight(shade(in, false), in.position.xy);
    return vec4f(c.rgb * c.a, c.a);
}
@fragment fn fs_fade_subpixel_erase(in: Fragment) -> @location(0) vec4f {
    return shade_subpixel_erase(in) * vertical_coverage(in.position.xy);
}
@fragment fn fs_fade_subpixel_ink(in: Fragment) -> @location(0) vec4f {
    return shade_subpixel_ink(in) * vertical_coverage(in.position.xy);
}
@fragment fn mesh_fs_fade(in: MeshFragment) -> @location(0) vec4f {
    let c = in.color * textureSample(texture, filtering, in.uv);
    return fade_straight(mesh_output(c, in.color.r), in.position.xy);
}
@fragment fn mesh_fs_fade_premult(in: MeshFragment) -> @location(0) vec4f {
    let c = encode(in.color * textureSample(texture, filtering, in.uv), true);
    return c * vertical_coverage(in.position.xy);
}
@fragment fn mesh_fs_fade_multiply(in: MeshFragment) -> @location(0) vec4f {
    let c = fade_straight(encode(in.color * textureSample(texture, filtering, in.uv), false), in.position.xy);
    return vec4f(c.rgb * c.a, c.a);
}
