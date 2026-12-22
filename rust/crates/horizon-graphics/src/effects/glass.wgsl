// A pane of glass: what is behind a component, blurred and laid inside its bounds with round corners.
// One triangle over the output, everything outside the pane's scissor never runs and everything
// outside its rounded box is thrown away. The corners are worked out per pixel the way the canvas
// works out its own boxes, so the glass and the box painted over it have the same edge.
//
// Frosted with no bevel width, the blur laid flat. Liquid with one: centre magnification, a smooth
// bevel refraction with a steep pow(edge, 10) lip, RGB dispersion along the bend, and screen or
// multiply dye tinting. The bend goes straight across the nearest edge (lens_normal), so every side
// bends alike.
//
// Pixels of the backdrop are what the canvas leaves in a target: colour already multiplied by the
// coverage that drew it. Where nothing was drawn a backing colour stands in, so a pane over empty
// space is a solid pane rather than a hole.

struct Params {
    rect: vec4<f32>,        // pane min/max in pixels from the top left
    clip: vec4<f32>,        // clip min/max in pixels from the top left
    tint: vec4<f32>,        // rgb dye colour, a dye strength
    texel: vec2<f32>,       // 1 / output size
    radius: f32,            // corner radius in pixels
    opacity: f32,           // pane opacity 0..1
    share: f32,             // how much of the blur shows over the sharp picture 0..1
    refraction: f32,        // smooth bevel refraction in pixels
    bevel_depth: f32,       // depth of the steep lip in pixels
    bevel_width: f32,       // bevel width in pixels, 0 for flat frosted glass
    magnify: f32,           // centre magnification >= 1
    aberration: f32,        // RGB dispersion factor
    pointer: vec2<f32>,     // pointer in pixels from the top left, far away when there is none
    headroom: f32,          // display headroom, 1 for SDR
    mode: f32,              // 0 glass, 1 in-app acrylic, 2 see-through acrylic, -1 clean
    backing: f32,           // grey of what stands in for undrawn backdrop
    _pad: f32,
};

@group(0) @binding(0) var t_sharp: texture_2d<f32>;
@group(0) @binding(1) var t_blur: texture_2d<f32>;
@group(0) @binding(2) var s_lin: sampler;
@group(0) @binding(3) var<uniform> P: Params;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -3.0), vec2<f32>(3.0, 1.0), vec2<f32>(-1.0, 1.0));
    var out: VsOut;
    out.pos = vec4<f32>(p[vid], 0.0, 1.0);
    out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
    return out;
}

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

// Exact rounded box distance, negative inside.
fn rounded_box_distance(p: vec2<f32>, extent: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - (extent - radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Which way the nearest edge of the lens is: straight out of a straight edge, round a corner with its curve.
fn lens_normal(p: vec2<f32>, b: vec2<f32>, r: f32) -> vec2<f32> {
    let q = abs(p) - b + r;
    let s = vec2<f32>(select(1.0, -1.0, p.x < 0.0), select(1.0, -1.0, p.y < 0.0));
    let m = max(q, vec2<f32>(0.0));
    let l = length(m);
    if (l > 0.0) {
        return s * (m / l);
    }
    return s * select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
}

// A place past the edge of the picture folded back into it, the way a mirror at the edge would show it.
fn mirrored(uv_in: vec2<f32>) -> vec2<f32> {
    let uv = abs(uv_in);
    return vec2<f32>(1.0) - abs(vec2<f32>(1.0) - uv);
}

fn inside_uv(uv: vec2<f32>) -> vec2<f32> {
    let lo = P.texel * 0.5;
    return clamp(uv, lo, vec2<f32>(1.0) - lo);
}

// Backdrop colour with undrawn parts filled in.
fn backdrop(c: vec4<f32>) -> vec3<f32> {
    return c.rgb + vec3<f32>(P.backing) * (1.0 - c.a);
}
fn tap_sharp(uv: vec2<f32>) -> vec3<f32> {
    return backdrop(textureSampleLevel(t_sharp, s_lin, inside_uv(uv), 0.0));
}
fn tap_blur(uv: vec2<f32>) -> vec3<f32> {
    return backdrop(textureSampleLevel(t_blur, s_lin, inside_uv(uv), 0.0));
}

// Subtle vibrancy and light-screen or dark-multiply dye tinting.
fn dye(c_in: vec3<f32>) -> vec3<f32> {
    let lum = dot(c_in, LUMA);
    let c = max(vec3<f32>(0.0), mix(vec3<f32>(lum), c_in, 1.22));
    if (P.tint.a <= 0.001) {
        return c;
    }
    let t = P.tint.rgb;
    let light = dot(t, LUMA);
    // Extended-range screen blend, 1 - (1 - c)(1 - t) on 0..1 without inverting values above 1.
    var dyed = c * t;
    if (light > 0.5) {
        dyed = c + t * max(vec3<f32>(1.0) - c, vec3<f32>(0.0));
    }
    return mix(c, dyed, P.tint.a);
}

// Smooth highlight compression from 0.85 to 1 for SDR output.
fn soft_knee_sdr(color: vec3<f32>) -> vec3<f32> {
    let knee = 0.85;
    let c = max(color, vec3<f32>(0.0));
    let peak = max(c.r, max(c.g, c.b));
    if (peak <= knee) {
        return c;
    }
    let rolled = knee + (1.0 - knee) * (1.0 - exp(-(peak - knee) / (1.0 - knee)));
    return c * (rolled / peak);
}

// Specular highlights over an SDR frosted body, scaled up to the display's headroom or rolled off.
fn finish_glass(body: vec3<f32>, specular: vec3<f32>, headroom: f32) -> vec3<f32> {
    let base = clamp(body, vec3<f32>(0.0), vec3<f32>(1.0));
    if (headroom > 1.001) {
        let lip_cap = min(headroom, 2.4);
        let spec_scale = mix(1.0, lip_cap, 0.65);
        var combined = base + max(specular, vec3<f32>(0.0)) * spec_scale;
        let peak = max(combined.r, max(combined.g, combined.b));
        if (peak > lip_cap) {
            combined = combined * (lip_cap / peak);
        }
        return combined;
    }
    return soft_knee_sdr(base + max(specular, vec3<f32>(0.0)));
}

// Five reads of the sharp picture in a cross, the crisp picture of an unblurred pane.
fn sample_sharp5(uv: vec2<f32>) -> vec3<f32> {
    let dx = vec2<f32>(P.texel.x, 0.0);
    let dy = vec2<f32>(0.0, P.texel.y);
    var sum = tap_sharp(uv);
    sum += tap_sharp(uv + dx);
    sum += tap_sharp(uv - dx);
    sum += tap_sharp(uv + dy);
    sum += tap_sharp(uv - dy);
    return sum / 5.0;
}

// The unbent glass colour, skipping whichever picture has negligible weight.
fn sample_flat(uv: vec2<f32>, share: f32) -> vec3<f32> {
    if (share >= 0.999) {
        return tap_blur(uv);
    }
    if (share <= 0.001) {
        return sample_sharp5(uv);
    }
    return mix(sample_sharp5(uv), tap_blur(uv), share);
}

// What is behind one place, the blur and the sharp picture mixed by the share of the blur.
fn sample_one(uv: vec2<f32>) -> vec3<f32> {
    if (P.share >= 0.999) {
        return tap_blur(uv);
    }
    if (P.share <= 0.001) {
        return tap_sharp(uv);
    }
    return mix(tap_sharp(uv), tap_blur(uv), P.share);
}

// The same with its colours parted, red short of the place and blue past it.
fn sample_parted(uv: vec2<f32>, chroma: vec2<f32>, split: bool) -> vec3<f32> {
    if (!split) {
        return sample_one(uv);
    }
    return vec3<f32>(sample_one(uv - chroma).r, sample_one(uv).g, sample_one(uv + chroma).b);
}

fn grain(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
}

// Flat acrylic over the application's own content, tinted and nearly opaque.
fn in_app_acrylic(uv: vec2<f32>, pixel: vec2<f32>) -> vec3<f32> {
    let app = textureSampleLevel(t_blur, s_lin, inside_uv(uv), 0.0);
    let light = dot(P.tint.rgb, LUMA) > 0.5;
    let tint = select(0.17255, 0.98824, light);
    // Cover any unpainted area with the solid tint.
    let backing = saturate(app.rgb + vec3<f32>(tint) * (1.0 - app.a));
    let exclusion = 0.08;
    let contrast = backing + vec3<f32>(exclusion) - 2.0 * backing * exclusion;
    let luminosity = mix(contrast, vec3<f32>(tint), select(0.96, 0.85, light));
    let colour = mix(luminosity, vec3<f32>(tint), select(0.15, 0.0, light));
    // Stable screen-space grain masks banding without redraws.
    return saturate(colour + vec3<f32>(grain(pixel) * 0.025));
}

// Acrylic that replaces what was drawn under the pane, premultiplied, so a window with a system
// backdrop shows it through the pane.
fn see_through_acrylic(pixel: vec2<f32>) -> vec4<f32> {
    let light = dot(P.tint.rgb, LUMA) > 0.5;
    let alpha = select(0.80, 0.72, light) * P.opacity;
    let colour = saturate(P.tint.rgb + vec3<f32>(grain(pixel) * 0.02));
    return vec4<f32>(colour * alpha, alpha);
}

// How much of a pixel the rounded box covers, 0 where it should be skipped, and the distance for rim lighting.
struct Cover {
    coverage: f32,
    d: f32,
    local: vec2<f32>,
    extent: vec2<f32>,
    radius: f32,
    min_extent: f32,
    mapped: vec2<f32>,
};

fn cover(p: vec2<f32>) -> Cover {
    var c: Cover;
    let middle = (P.rect.xy + P.rect.zw) * 0.5;
    c.extent = max((P.rect.zw - P.rect.xy) * 0.5, vec2<f32>(0.0));
    c.min_extent = max(min(c.extent.x, c.extent.y), 1.0);
    c.radius = min(P.radius, c.min_extent);
    c.local = p - middle;
    c.d = rounded_box_distance(c.local, c.extent, c.radius);
    c.coverage = saturate(0.5 - c.d) * P.opacity;
    let mag = max(P.magnify, 0.001);
    c.mapped = (middle + c.local / mag) * P.texel;
    return c;
}

fn outside_clip(p: vec2<f32>) -> bool {
    return any(p < P.clip.xy) || any(p > P.clip.zw);
}

@fragment
fn fs_copy(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(t_sharp, s_lin, in.uv, 0.0);
}

@fragment
fn fs_glass(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    if (outside_clip(p)) {
        discard;
    }
    let c = cover(p);
    if (c.coverage <= 0.0) {
        discard;
    }
    let local = c.local;
    let extent = c.extent;
    let radius = c.radius;
    let d = c.d;
    let mapped = c.mapped;

    if (P.mode > 0.5) {
        return vec4<f32>(in_app_acrylic(mapped, p), c.coverage);
    }
    if (P.mode < -0.5) {
        return vec4<f32>(dye(sample_flat(mapped, P.share)), c.coverage);
    }

    let headroom = select(1.0, P.headroom, P.headroom > 0.001);
    let bevel_px = P.bevel_width;

    if (bevel_px <= 0.0) {
        let frosted_base = dye(sample_flat(mapped, P.share));
        // Rim lighting decays below 0.2/255 past 10 px inside the pane, so skip the interior.
        if (-d >= 10.0) {
            return vec4<f32>(frosted_base, c.coverage);
        }
        let flat_is_light = step(0.55, dot(frosted_base, LUMA));
        let n_flat = lens_normal(local, extent, max(radius, 1.0));
        let flat_dot = dot(n_flat, vec2<f32>(-0.4472136, -0.8944272));
        let flat_rim_sharp = exp(-max(-d - 0.35, 0.0) * 1.85);
        let flat_rim_wide = exp(-max(-d - 0.5, 0.0) * 0.75);
        let flat_key = pow(saturate(flat_dot * 0.6 + 0.4), 1.4);
        let neg_flat = saturate(-flat_dot);
        let flat_bounce = neg_flat * neg_flat;
        let flat_catch = vec3<f32>(1.03, 1.00, 0.96) * (flat_rim_sharp * (0.08 + 0.14 * flat_key) + flat_rim_wide * 0.04 * flat_key);
        let flat_cool = vec3<f32>(0.64, 0.85, 1.00) * (flat_rim_wide * flat_bounce * 0.09);
        let flat_shadow = flat_is_light * flat_rim_sharp * pow(neg_flat, 1.6) * 0.045;
        let frosted = finish_glass(frosted_base * (1.0 - flat_shadow), (flat_catch + flat_cool) * mix(1.0, 0.80, flat_is_light), headroom);
        return vec4<f32>(frosted, c.coverage);
    }

    // The lens is the pane with corners no tighter than its bevel is wide.
    let lens_radius = min(max(radius, bevel_px), c.min_extent);
    let t = saturate(-rounded_box_distance(local, extent, lens_radius) / bevel_px);
    let edge = 1.0 - t * t * (3.0 - 2.0 * t);
    if (edge <= 0.0) {
        return vec4<f32>(clamp(dye(sample_flat(mapped, P.share)), vec3<f32>(0.0), vec3<f32>(1.0)), c.coverage);
    }

    // The same bend on every side: as far as the depth under the edge says, straight across the nearest edge.
    let e2 = edge * edge;
    let e4 = e2 * e2;
    let lip = e4 * e4 * edge;
    let offset_px = edge * P.refraction + lip * edge * P.bevel_depth;
    let dir = lens_normal(local, extent, lens_radius);
    let offset = dir * offset_px * P.texel;
    let sample_uv = mirrored(mapped + offset);

    // The colours part along the bend, only on the outer lip where it shows.
    let split = edge > 0.25 && P.aberration > 0.0001;
    var chroma = vec2<f32>(0.0);
    if (split) {
        chroma = mirrored(mapped + offset * (1.0 + P.aberration)) - sample_uv;
    }

    // How many pixels of the backdrop one pixel of the rim takes in: the bend grows faster than the pane,
    // so the rim shows a strip squeezed thin and is read at as many places as it takes in.
    let mag = max(P.magnify, 0.001);
    let squeeze = 1.0 / mag + (P.refraction + 10.0 * lip * P.bevel_depth) * 6.0 * t * (1.0 - t) / bevel_px;
    let taps = clamp(i32(ceil(squeeze)), 1, 8);
    var colour = vec3<f32>(0.0);
    let along = dir * P.texel * squeeze / f32(taps);
    // Consecutive sub-texel taps are paired at their midpoint through bilinear filtering.
    let half_span = 0.5 * f32(taps - 1);
    for (var i: i32 = 0; i + 1 < taps; i += 2) {
        colour += 2.0 * sample_parted(mirrored(sample_uv + along * (f32(i) + 0.5 - half_span)), chroma, split);
    }
    if ((taps & 1) != 0) {
        colour += sample_parted(mirrored(sample_uv + along * half_span), chroma, split);
    }
    colour = colour / f32(taps);

    var dyed = dye(colour);
    let is_light = step(0.55, dot(dyed, LUMA));

    // Inner meniscus absorption ring just inside the bright outer lip gives the curved glass depth.
    let meniscus_t = (t - 0.16) * (1.0 / 0.11);
    let meniscus = exp(-(meniscus_t * meniscus_t));
    dyed = dyed * (1.0 - meniscus * mix(0.09, 0.055, is_light));

    // Dual-lobe directional Fresnel: warm key highlight, opposite cool sky bounce, shadow separation on light backdrops.
    let light_dot = dot(dir, vec2<f32>(-0.4472136, -0.8944272));
    let rim_sharp = exp(-max(-d - 0.35, 0.0) * 1.85);
    let rim_wide = exp(-max(-d - 0.5, 0.0) * 0.65);
    let rim_band = rim_sharp * 0.65 + rim_wide * 0.35;
    let key_arg = saturate(light_dot * 0.6 + 0.4);
    let key_light = key_arg * sqrt(key_arg);
    let sheen = e2 * edge;
    let neg_light = saturate(-light_dot);
    let dome_spec = pow(saturate(light_dot), 1.6) * sheen * mix(0.13, 0.09, is_light);
    let caustic_t = (t - 0.26) * (1.0 / 0.16);
    let caustic = exp(-(caustic_t * caustic_t)) * pow(neg_light, 1.4) * mix(0.06, 0.04, is_light);
    let rim_warm = (rim_sharp * (0.10 + 0.28 * key_light) + rim_wide * (0.05 + 0.12 * key_light)) * mix(1.0, 0.82, is_light);
    let rim_cool = pow(neg_light, 2.2) * (sheen * 0.065 + rim_band * 0.11) * mix(1.0, 0.78, is_light);
    let shadow_rim = is_light * rim_sharp * pow(neg_light, 1.6) * 0.075;
    let ptr_prox = saturate(1.0 - length(p - P.pointer) / max(bevel_px * 10.0, 110.0));
    let ptr_glint = ptr_prox * ptr_prox * (rim_band * 0.24 + sheen * 0.12);
    let warm_split = vec3<f32>(1.03, 1.00, 0.96) * (rim_warm + dome_spec + caustic + ptr_glint);
    let cool_split = vec3<f32>(0.64, 0.85, 1.00) * rim_cool;
    dyed = finish_glass(dyed * (1.0 - shadow_rim), warm_split + cool_split, headroom);
    return vec4<f32>(dyed, c.coverage);
}

// The pipeline that replaces what is under the pane instead of blending with it. Its edge coverage is
// cut at half, there being nothing under it to blend with.
@fragment
fn fs_replace(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    if (outside_clip(p)) {
        discard;
    }
    let c = cover(p);
    if (c.coverage < 0.5) {
        discard;
    }
    return see_through_acrylic(p);
}
