// responses.wgsl: how fabric, skin and brushed metal answer light. The G-buffer says which one a pixel is and has its numbers where
// other surfaces have their metal and their coat, see kernels.wgsl. Goes after brdf.wgsl and types.wgsl. It has no bindings.

/// What a surface has beside its `Lit`. `along` is the direction of threads or of the grain, across which the highlight gets longer.
struct Response {
    kind: u32,
    along: vec3<f32>, across: vec3<f32>, stretch: f32,
    fuzz: vec3<f32>, fuzz_share: f32, fuzz_side: vec3<f32>, fuzz_wide: f32, fuzz_lean: f32,
    skin: f32, deep: vec3<f32>,
}
/// Of the pixel that is lit.
var<private> own: Response;

/// How rough the layer of oil on skin is.
const OIL_ROUGH = 0.32;
/// How deep light goes into skin by its color, against red.
const SKIN_DEEP = vec3<f32>(1.0, 0.35, 0.18);
/// The color of fuzz without a color of its own is that of the threads, but lighter, as light goes through single fibers.
const FUZZ_LIGHTER = 0.25;

/// The fuzz of fabric: a volume of fibers, fitted by a cosine that a matrix turns into its lobe (Zeltner, Burley and Chiang 2022).
/// The three fits are those of MaterialX, Apache License 2.0, see THIRD_PARTY.md. `x` is the cosine to the eye and `y` the roughness.
/// This one is how much of the light from everywhere it returns.
fn fuzz_returned(x: f32, y: f32) -> f32 {
    let s = y * (0.0206607 + 1.58491 * y) / (0.0379424 + y * (1.32227 + y));
    let m = y * (-0.193854 + y * (-1.14885 + y * (1.7932 - 0.95943 * y * y))) / (0.046391 + y);
    let o = y * (0.000654023 + (-0.0207818 + 0.119681 * y) * y) / (1.26264 + y * (-1.92021 + y));
    let away = (x - m) / s;
    return exp(-0.5 * away * away) / (s * 2.5066283) + o;
}
fn fuzz_width(x: f32, y: f32) -> f32 { return (2.58126 * x + 0.813703 * y) * y / (1.0 + 0.310327 * x * x + 2.60994 * x * y); }
fn fuzz_leaning(x: f32, y: f32) -> f32 {
    return sqrt(1.0 - x) * (y - 1.0) * y * y * y / (0.0000254053 + 1.71228 * x - 1.71506 * x * y + 1.34174 * y * y);
}

/// `metal`, `z` and `coat` are the metallic byte, the clearcoat and the four bits of the coat of the G-buffer, from 0 to 1. `color`
/// is that of the surface.
fn response_at(kind: u32, n: vec3<f32>, to_eye: vec3<f32>, color: vec3<f32>, roughness: f32, metal: f32, z: f32, coat: f32) -> Response {
    var r: Response;
    r.kind = kind;
    if kind == CLASS_SKIN {
        r.skin = 1.0;
        r.deep = metal * SKIN_DEEP;
        return r;
    }
    var turn = z;
    if kind == CLASS_FABRIC {
        turn = metal;
        let packed = u32(z * 255.0 + 0.5);
        // Through a sheer fabric one sees skin.
        r.skin = f32(packed & 7u) / 7.0;
        r.deep = 0.15 * SKIN_DEEP;
        let strength = f32((packed >> 3u) & 7u) / 7.0;
        if strength > 0.0 {
            let x = clamp(dot(n, to_eye), 1.0e-3, 1.0);
            let y = clamp(roughness, 0.3, 1.0);
            r.fuzz_share = strength * clamp(fuzz_returned(x, y), 0.0, 1.0);
            r.fuzz_wide = fuzz_width(x, y);
            r.fuzz_lean = fuzz_leaning(x, y);
            let side = to_eye - n * dot(n, to_eye);
            r.fuzz_side = side * inverseSqrt(max(dot(side, side), 1.0e-12));
            r.fuzz = mix(mix(color, vec3<f32>(1.0), FUZZ_LIGHTER), vec3<f32>(1.0), f32(packed >> 6u) / 3.0);
        }
    }
    r.stretch = coat;
    let frame = grain_frame(n);
    // 256 steps make half a turn, and the byte holds up to 255 of them.
    let angle = 3.14159265 * 255.0 / 256.0 * turn;
    r.along = cos(angle) * frame + sin(angle) * cross(n, frame);
    r.across = cross(n, r.along);
    return r;
}

/// `facets` with a highlight that is longer across the grain than along it.
fn facets_across(n: vec3<f32>, h: vec3<f32>, l: vec3<f32>, v: vec3<f32>, n_l: f32, n_v: f32, alpha: f32) -> f32 {
    let a = max(alpha * (1.0 - 0.9 * own.stretch), 0.002);
    let b = min(alpha * (1.0 + own.stretch), 1.0);
    let half_way = vec3<f32>(dot(own.along, h) / a, dot(own.across, h) / b, dot(n, h));
    let d = dot(half_way, half_way);
    let from_eye = n_l * length(vec3<f32>(a * dot(own.along, v), b * dot(own.across, v), n_v));
    let from_light = n_v * length(vec3<f32>(a * dot(own.along, l), b * dot(own.across, l), n_l));
    return 1.0 / (PI * a * b * d * d) * 0.5 / max(from_eye + from_light, 1.0e-6);
}

/// The cosine to the light, for light that goes into the surface and comes out beside it. Red goes the furthest and reaches into the
/// edge of the shadow. All directions together get as much light as before.
fn soft_cosine(n_l: f32, deep: vec3<f32>) -> vec3<f32> {
    let power = 1.0 / (1.0 + deep);
    return pow(vec3<f32>(n_l), power) * (0.5 + 0.5 * power);
}

/// `answer` of brdf.wgsl for these surfaces.
fn answer_own(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    let n_l = min(dot(s.normal, l), 1.0);
    if n_l <= 0.0 { return vec3<f32>(0.0); }
    let h = normalize(s.to_eye + l);
    let grazing = pow(1.0 - clamp(dot(s.to_eye, h), 0.0, 1.0), 5.0);
    let alpha = min(s.alpha + spread * 0.5, 1.0);
    var base: f32;
    if own.stretch > 0.0 { base = facets_across(s.normal, h, l, s.to_eye, n_l, s.n_v, alpha); } else { base = facets(s.normal, h, n_l, s.n_v, alpha); }
    var cosine = vec3<f32>(n_l);
    if own.skin > 0.0 { cosine = mix(cosine, soft_cosine(n_l, own.deep), own.skin); }
    var light = s.diffuse / PI * cosine + base * n_l * s.boost * (s.f0 + (1.0 - s.f0) * grazing);
    if s.coat > 0.0 {
        let coat = facets(s.normal, h, n_l, s.n_v, min(s.coat_alpha + spread * 0.5, 1.0));
        light = light * (1.0 - s.coat_reflected) + s.coat * coat * n_l * s.coat_boost * (0.04 + 0.96 * grazing);
    }
    if own.fuzz_share > 0.0 {
        let side = dot(own.fuzz_side, l);
        let turned = vec3<f32>(own.fuzz_wide * side + own.fuzz_lean * n_l, own.fuzz_wide * dot(cross(s.normal, own.fuzz_side), l), n_l);
        let size = dot(turned, turned);
        let part = own.fuzz_wide / size;
        light = light * (1.0 - own.fuzz_share) + own.fuzz * (own.fuzz_share * max(turned.z, 0.0) / PI * part * part);
    }
    return light;
}
