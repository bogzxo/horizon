// brdf.wgsl: how a surface answers light: GGX with height-correlated Smith visibility and Schlick's Fresnel term
// over a Lambert base, with an optional clear coat (plan section 7.1). It has no bindings.
//
// The table of brdf_table.wgsl holds, by the cosine to the eye and the roughness, the part of white light that one
// bounce on the microfacets returns: x with a Fresnel term of `1 - pow5`, y with one of `pow5`. What one bounce loses comes
// back in `boost`, and the diffuse layer gets what the layer above it lets through. So a white surface in
// white surroundings is as bright as they are.
const PI = 3.14159265;

struct Lit {
    normal: vec3<f32>, to_eye: vec3<f32>, n_v: f32,
    diffuse: vec3<f32>,               // albedo, already without what is reflected above it
    f0: vec3<f32>, alpha: f32,
    boost: vec3<f32>,
    reflected: vec3<f32>,             // what the base layer reflects of light from everywhere
    coat: f32, coat_alpha: f32, coat_boost: f32,
    coat_reflected: f32,              // of light from everywhere, by the strength of the coat
}

fn table_place(n_v: f32, roughness: f32) -> vec2<f32> {
    return (vec2<f32>(sqrt(n_v), roughness) * 31.0 + 0.5) / 32.0;
}
fn alpha_of(roughness: f32) -> f32 { return max(roughness * roughness, 0.002); }

/// The part of light from everywhere that all bounces on the microfacets return together (Turquin 2019).
fn returned(f0: vec3<f32>, table: vec2<f32>) -> vec3<f32> {
    return (f0 * table.x + table.y) * (1.0 + f0 * (1.0 / (table.x + table.y) - 1.0));
}

/// `table` and `coat_table` are read at `table_place` of the two roughnesses.
fn lit_of(normal: vec3<f32>, to_eye: vec3<f32>, color: vec3<f32>, metallic: f32, roughness: f32, coat: f32,
    coat_roughness: f32, table: vec2<f32>, coat_table: vec2<f32>) -> Lit {
    var s: Lit;
    s.normal = normal;
    s.to_eye = to_eye;
    s.n_v = clamp(dot(normal, to_eye), 1.0e-3, 1.0);
    s.f0 = mix(vec3<f32>(0.04), color, metallic);
    s.alpha = alpha_of(roughness);
    // What is half metal reflects as much as half of a metal and half of a dielectric, whose diffuse layer lies below
    // the dielectric alone.
    let dielectric = returned(vec3<f32>(0.04), table);
    s.reflected = min(mix(dielectric, returned(color, table), metallic), vec3<f32>(1.0));
    s.boost = s.reflected / (s.f0 * table.x + table.y);
    s.diffuse = color * (1.0 - metallic) * (1.0 - dielectric);
    s.coat = coat;
    s.coat_alpha = alpha_of(coat_roughness);
    s.coat_boost = 1.0 + 0.04 * (1.0 / (coat_table.x + coat_table.y) - 1.0);
    s.coat_reflected = coat * (0.04 * coat_table.x + coat_table.y) * s.coat_boost;
    return s;
}

/// The share of the microfacets that mirror `l` to `v`, times the visibility over `4 n_l n_v`.
fn facets(n: vec3<f32>, h: vec3<f32>, n_l: f32, n_v: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let n_h = dot(n, h);
    // 1 - n_h * n_h, exact also where a smooth surface has its highlight.
    let off = cross(n, h);
    let d = n_h * n_h * a2 + dot(off, off);
    let visible = 0.5 / (n_l * sqrt(n_v * n_v * (1.0 - a2) + a2) + n_v * sqrt(n_l * n_l * (1.0 - a2) + a2));
    return a2 / (PI * d * d) * visible;
}

/// The light that leaves for the eye for each lux that arrives across `l`, a unit vector to the light. `spread`
/// is the sine of half the angle the light covers: it widens the highlight, which keeps its energy.
fn answer(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    let n_l = min(dot(s.normal, l), 1.0);
    if n_l <= 0.0 { return vec3<f32>(0.0); }
    let h = normalize(s.to_eye + l);
    let grazing = pow(1.0 - clamp(dot(s.to_eye, h), 0.0, 1.0), 5.0);
    let base = facets(s.normal, h, n_l, s.n_v, min(s.alpha + spread * 0.5, 1.0));
    var light = s.diffuse / PI + base * s.boost * (s.f0 + (1.0 - s.f0) * grazing);
    if s.coat > 0.0 {
        let coat = facets(s.normal, h, n_l, s.n_v, min(s.coat_alpha + spread * 0.5, 1.0));
        light = light * (1.0 - s.coat_reflected) + s.coat * coat * s.coat_boost * (0.04 + 0.96 * grazing);
    }
    return light * n_l;
}
