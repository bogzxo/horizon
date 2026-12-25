// glass.wgsl: lights the layers of glass and lays them over the image, the furthest first (plan section 7.8). Goes after
// lighting.wgsl, whose lights and shadows it uses, and after on_tiles.wgsl, boxes.wgsl and fog_look.wgsl.
//
// A layer is a thin pane: both of its sides reflect, and what is behind it is seen a little to the side. Its opaque part
// answers light like any other surface, with the tint as its colour. The less opaque glass is, the more its tint also
// colours what passes through it, so clear glass is dyed and a dark film of paint only covers.
//
// A filled layer is the front of a body, such as wine in a glass. It has one side here, and what passes loses its colour on
// the way through: the tint is what is left of white after the longest way. In a ball or a round glass the way is as long
// as the cosine at which light goes in, so it is dark in the middle and clear at the edge, whatever its size.
@group(0) @binding(16) var glass_depth: texture_depth_2d_array;
@group(0) @binding(17) var glass_color: texture_2d_array<f32>;       // see surface.wgsl
@group(0) @binding(18) var glass_data: texture_2d_array<u32>;
/// The image without glass.
@group(0) @binding(19) var behind: texture_2d<f32>;
/// The same from half the size on, one texel if all glass is smooth.
@group(0) @binding(25) var behind_smaller: texture_2d<f32>;
@group(0) @binding(20) var smooth_sampler: sampler;
/// What the light probes know of the way each layer mirrors, see around.wgsl. One texel without probes.
@group(0) @binding(21) var glass_around: texture_2d_array<f32>;
/// The pyramid of trace.wgsl.
@group(0) @binding(22) var near_depth: texture_2d<f32>;
/// The pixels with glass, which back.wgsl brings into the image.
@group(0) @binding(23) var with_glass: texture_storage_2d<rgba16float, write>;
/// The sum that fog.wgsl made, one texel without fog.
@group(0) @binding(24) var fog_map: texture_3d<f32>;
/// Metres.
const PANE = 0.005;
/// 1 keeps only one pane at a time and works the others out a second time, 0 keeps all of them in an array, which cards put into
/// slow memory as it is asked by number.
const TRIAL_ONE_PANE = 0u;

struct Pane {
    point: Point, depth: f32, layer: u32,
    through: vec3<f32>,               // the share of what is behind it that passes
    /// How far something at the pane's own distance is moved on the screen, over the pane's depth. The ray leaves a pane in
    /// the direction it came, so what is further away moves by less: by this times its own depth.
    shift: vec2<f32>,
}

/// The image without glass at one of its levels, or between two.
fn behind_at(place: vec2<f32>, wanted: f32) -> vec3<f32> {
    let light = textureSampleLevel(behind, smooth_sampler, place, 0.0).rgb;
    if wanted <= 0.0 || textureDimensions(behind_smaller).x <= 1u { return light; }
    let level = min(wanted, f32(textureNumLevels(behind_smaller)));
    return mix(light, textureSampleLevel(behind_smaller, smooth_sampler, place, max(level - 1.0, 0.0)).rgb, min(level, 1.0));
}

fn place_of(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let at = view.inv_view_proj * vec4<f32>(pixel * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), depth, 1.0);
    return at.xyz / at.w;
}
fn pane_at(pixel: vec2<u32>, layer: u32, depth: f32) -> Pane {
    var pane: Pane;
    pane.depth = depth;
    pane.layer = layer;
    let position = place_of(vec2<f32>(pixel) + 0.5, depth);
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-position, along, (view.flags & VIEW_ORTHO) != 0u));
    let data = textureLoad(glass_data, pixel, layer, 0).xy;
    let folded = unpack2x16snorm(data.x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    n = normalize(n);
    let params = unpack4x8unorm(data.y);
    let roots = textureLoad(glass_color, pixel, layer, 0);
    let tint = roots.rgb * roots.rgb;
    let opacity = roots.a;
    let ior = 1.0 + 2.0 * params.y;
    let n_v = clamp(dot(n, to_eye), 1.0e-3, 1.0);

    let table = textureSampleLevel(brdf_table, linear, table_place(n_v, params.x), 0.0).xy;
    var lit = lit_of(n, to_eye, tint, 0.0, params.x, 0.0, 0.0, table, table);
    let f0 = pow((ior - 1.0) / (ior + 1.0), 2.0);
    let one_side = returned(vec3<f32>(f0), table).x;
    let filled = params.z;
    let reflected = mix(min(2.0 * one_side / (1.0 + one_side), 1.0), one_side, filled);
    lit.f0 = vec3<f32>(f0);
    lit.reflected = vec3<f32>(reflected);
    lit.boost = vec3<f32>(reflected / (f0 * table.x + table.y));
    lit.diffuse = tint * opacity * (1.0 - reflected);
    pane.point = Point(position, to_eye, lit, params.x, 0.0, 1.0, false, vec3<f32>(0.0));
    let inside = refract(-to_eye, n, 1.0 / ior);
    let dyed = mix(vec3<f32>(1.0), tint, pow(1.0 - opacity, 8.0));
    let absorbed = pow(max(tint, vec3<f32>(1.0e-4)), vec3<f32>(max(-dot(n, inside), 0.0)));
    pane.through = (1.0 - reflected) * (1.0 - opacity) * mix(dyed, absorbed, filled);

    // Where the ray leaves the pane, and where it would have left it if it went on straight.
    let side = inside * (PANE / max(-dot(n, inside), 0.2)) + to_eye * (PANE / max(n_v, 0.2));
    let entered = view.view_proj * vec4<f32>(position, 1.0);
    let left = view.view_proj * vec4<f32>(position + side, 1.0);
    if left.w > 1e-6 && entered.w > 1e-6 { pane.shift = (left.xy / left.w - entered.xy / entered.w) * vec2<f32>(0.5, -0.5); }
    // In an orthographic view everything moves alike.
    if (view.flags & VIEW_ORTHO) == 0u { pane.shift /= depth; }
    return pane;
}

/// The light of the sun and the lamps. The bits that say which lamps reach a pixel are those of the opaque surface behind, so
/// glass reads the shadow maps itself, and only for light that would be seen: `least` is what may be left out. It reads each
/// map once. A filter takes 25 reads for each lamp and layer, for soft edges on something that is mostly clear.
fn pane_direct(p: Point, least: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    if any(sky_light.sun > vec3<f32>(0.0)) {
        let spread = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0));
        var light = answer_now(p.lit, -environment.sun_direction, spread) * sky_light.sun;
        if max(light.r, max(light.g, light.b)) > least {
            if (environment.flags & SUN_SHADOWS) != 0u {
                light *= select(0.0, 1.0, sun_lit(p.position, p.lit.normal));
            }
            sum += light;
        }
    }
    // A froxel has 32 words, one bit for each light there can be.
    let words = min((froxel.light_count + 31u) / 32u, 32u);
    if words == 0u { return sum; }
    let clear = all(p.lit.diffuse <= vec3<f32>(0.0));
    let first = froxel_of(p.position) * 32u;
    for (var word = 0u; word < words; word++) {
        var bits = light_masks[first + word];
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let to_light = lights[i].position - p.position;
            if dot(p.lit.normal, to_light) <= 0.0 { continue; }
            let part = arriving(lights[i], to_light);
            if part <= 0.0 { continue; }
            let distance = max(length(to_light), 1.0e-6);
            let spread = min(lights[i].source_radius / distance, 1.0);
            // Clear glass shows a lamp only near the way it mirrors, and most lamps are far from it. This is more than the
            // facets there can ever send, twice over for what rounding does.
            if clear {
                let h = p.to_eye * distance + to_light;
                let n_h = dot(p.lit.normal, h);
                let a = min(p.lit.alpha + spread * 0.5, 1.0);
                let q = max(1.0 - n_h * n_h / dot(h, h) * (1.0 - a * a), a * a);
                let most = p.lit.boost.x * part * a * a / (2.0 * PI * p.lit.n_v * q * q);
                if max(lights[i].color.r, max(lights[i].color.g, lights[i].color.b)) * most <= least { continue; }
            }
            let light = answer_now(p.lit, to_light / distance, spread) * lights[i].color * part;
            if max(light.r, max(light.g, light.b)) <= least { continue; }
            sum += light * select(0.0, 1.0, local_lit(i, p.position, p.lit.normal));
        }
    }
    return sum;
}

/// What the probes know of a pixel, from the half-size texels around it that lie on the same glass.
fn known_around(pixel: vec2<u32>, layer: u32) -> vec4<f32> {
    let here = textureLoad(glass_depth, pixel, layer, 0);
    let last = textureDimensions(glass_around) - 1u;
    let at = (vec2<f32>(pixel) + 0.5) * 0.5 - 0.5;
    let corner = vec2<i32>(floor(at));
    let f = at - floor(at);
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    for (var i = 0; i < 4; i++) {
        let step = vec2<i32>(i & 1, i >> 1u);
        let texel = min(vec2<u32>(max(corner + step, vec2<i32>(0))), last);
        let there = textureLoad(glass_depth, texel * 2u, layer, 0);
        let sides = mix(1.0 - f, f, vec2<f32>(step));
        let weight = sides.x * sides.y * clamp(2.0 - 40.0 * abs(there / here - 1.0), 0.0, 1.0);
        if weight <= 0.0 { continue; }
        sum += textureLoad(glass_around, texel, layer, 0) * weight;
        total += weight;
    }
    // Its own texel is of some glass, if not of this one.
    if total < 0.05 { return textureLoad(glass_around, pixel / 2u, layer, 0); }
    return sum / total;
}

/// The light that comes from everywhere else. Like `ambient`, without what is known only of the opaque surface behind.
fn around(p: Point, pixel: vec2<u32>, layer: u32) -> vec3<f32> {
    var arriving = environment.ambient * PI;
    var mirrored = environment.ambient;
    if inputs.gi != GI_OFF {
        // Without probes nothing knows the light that streets and walls send back, and the ambient stands for it.
        arriving = sky_irradiance(sky_light, p.lit.normal) * environment.gi_intensity + environment.ambient * PI;
        let way = reflect(-p.to_eye, p.lit.normal);
        let sky = textureSampleLevel(sky_map, smooth_sampler, sky_map_place(way), sky_map_level(sky_map, p.roughness)).rgb;
        mirrored = sky + environment.ambient;
        if textureDimensions(glass_around).x > 1u {
            let found = known_around(pixel, layer);
            arriving = found.rgb * environment.gi_intensity;
            mirrored = sky * found.a + found.rgb / PI * (1.0 - found.a);
        }
    }
    let boxed = boxed_light(p.position, reflect(-p.to_eye, p.lit.normal), p.roughness, smooth_sampler);
    mirrored = mirrored * (1.0 - boxed.a) + boxed.rgb;
    // What the screen shows takes the place of the sky and the probes. Glass is not in the picture yet. Only the nearest layer
    // follows a ray, as what the others mirror has to come through it.
    if layer == 0u && p.roughness < 0.4 && p.lit.reflected.x > 0.0 {
        let way = reflect(-p.to_eye, p.lit.normal);
        let found = trace(p.position + p.lit.normal * (0.002 + 0.002 * length(p.position)), way);
        // Without probes nobody knows more of what the screen hides than that it isn't the sky, which would stand as bright shreds
        // between the parts of a mirrored room.
        let share = select(found.share, max(found.share, found.hidden), textureDimensions(glass_around).x <= 1u);
        if share > 0.0 {
            let distance = metres_of(textureLoad(depth, vec2<u32>(found.pixel), 0));
            // The smaller levels are only made for glass that is this rough.
            let pixels = select(1.0, max(lobe_pixels(p.roughness, found.way, distance), 1.0), p.roughness >= 0.05);
            let light = behind_at(found.pixel * view.viewport.zw, log2(pixels));
            mirrored = mix(mirrored, light, share * (1.0 - smoothstep(0.3, 0.4, p.roughness)));
        }
    }
    return p.lit.diffuse / PI * arriving + p.lit.reflected * mirrored;
}

/// The image behind a layer, blurred as far as rough glass spreads it over the way to what is there.
fn seen_through(pixel: vec2<u32>, shift: vec2<f32>, nearest: f32, roughness: f32) -> vec3<f32> {
    let place = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
    var depth_there = textureLoad(depth, pixel, 0);
    let moved = shift * select(depth_there, 1.0, (view.flags & VIEW_ORTHO) != 0u);
    var at = clamp(place + moved, view.viewport.zw * 0.5, 1.0 - view.viewport.zw * 0.5);
    depth_there = textureLoad(depth, vec2<u32>(at * view.viewport.xy), 0);
    // Something in front of the glass isn't behind it.
    if depth_there >= nearest { at = place; depth_there = textureLoad(depth, pixel, 0); }
    if roughness < 0.05 { return behind_at(at, 0.0); }
    // Reverse-Z: the distance is as 1 / depth, so this is the way behind the glass as a share of the whole way.
    var gap = 1.0 - depth_there / nearest;
    if (view.flags & VIEW_ORTHO) != 0u { gap = 1.0; }
    let pixels = roughness * roughness * gap * 0.5 * view.viewport.y / abs(froxel.tan_half.y);
    return behind_at(at, log2(max(pixels, 1.0)));
}

@compute @workgroup_size(8, 8)
fn cs_glass_over(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(glass_depth)) { return; }
    let nearest = textureLoad(glass_depth, pixel, 0, 0);
    if nearest == 0.0 { return; }
    var panes: array<Pane, 4>;
    var pane: Pane;
    var count = 0u;
    var shift = vec2<f32>(0.0);
    var roughness = 0.0;
    var deepest = nearest;
    for (; count < min(textureNumLayers(glass_depth), 4u); count++) {
        let depth_here = textureLoad(glass_depth, pixel, count, 0);
        if depth_here == 0.0 { break; }
        pane = pane_at(pixel, count, depth_here);
        if TRIAL_ONE_PANE == 0u { panes[count] = pane; }
        shift += pane.shift;
        roughness = max(roughness, pane.point.roughness);
        deepest = depth_here;
    }
    var light = seen_through(pixel, shift, deepest, roughness);
    for (var i = count; i > 0u; i--) {
        // The deepest is still there from above. Most pixels with glass have no other.
        if TRIAL_ONE_PANE == 0u { pane = panes[i - 1u]; } else if i < count { pane = pane_at(pixel, i - 1u, textureLoad(glass_depth, pixel, i - 1u, 0)); }
        // The image has all the fog as far as what is behind the glass. The part of it in front of the pane isn't dyed.
        var fog = vec4<f32>(0.0);
        if textureDimensions(fog_map).x > 1u { fog = fog_seen(pane.point.position); }
        light = light * pane.through + (1.0 - pane.through) * fog.rgb + around(pane.point, pixel, pane.layer) * (1.0 - fog.a);
        light += pane_direct(pane.point, max(light.r, max(light.g, light.b)) * 0.002) * (1.0 - fog.a);
    }
    textureStore(with_glass, pixel, vec4<f32>(min(light, vec3<f32>(BRIGHTEST)), 1.0));
}
