// lookup.wgsl: the indirect light of every pixel, from the probes and outside of their volumes from the sky (plan section
// 7.3). Alpha is the share of the sky, by which lighting dims the sky's mirror image. Goes after common.wgsl, types.wgsl,
// the sky's light.wgsl, volumes.wgsl and gi.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var gb_normal: texture_2d<u32>;
@group(0) @binding(3) var occlusion_map: texture_2d<f32>;
@group(0) @binding(4) var<uniform> sky_light: SkyLight;
@group(0) @binding(5) var indirect: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var gb_color: texture_2d<f32>;
@group(0) @binding(7) var gb_params: texture_2d<f32>;

const CLASS_FOLIAGE = 5u;

/// The light at a point of a surface with this normal, of which `towards` is the most open way. `flat_way` is the normal without bumps,
/// and `ahead_way` goes to the place before the surface, see `volume_light`.
fn light_at(p: vec3<f32>, normal: vec3<f32>, flat_way: vec3<f32>, ahead_way: vec3<f32>, towards: vec3<f32>) -> vec4<f32> {
    var light = vec4<f32>(0.0);
    var rest = 1.0;
    var outside = vec4<f32>(0.0);
    if SOME_DARK && probe_volumes.guesses != 0u { outside = light_outside(sky_irradiance(sky_light, towards)); }
    for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {
        let share = volume_share(probe_volumes.volumes[i], p) * rest;
        if share <= 0.0 { continue; }
        light += volume_light(probe_volumes.volumes[i], p, normal, flat_way, ahead_way, towards, outside) * share;
        rest -= share;
    }
    if rest > 0.001 { light += light_outside(sky_irradiance(sky_light, towards)) * rest; }
    return light;
}

struct Surface { seen: bool, z: f32, p: vec3<f32>, n: vec3<f32> }

fn surface_at(pixel: vec2<u32>) -> Surface {
    let z = textureLoad(depth, pixel, 0);
    var square = 0u;
    if z > 0.0 { square = textureLoad(gb_normal, pixel, 0).x; }
    return surface_of(pixel, z, square);
}

/// The surface that a pixel shows with this depth and this word of `gb_normal`.
fn surface_of(pixel: vec2<u32>, z: f32, square: u32) -> Surface {
    var s: Surface;
    s.z = z;
    s.seen = z > 0.0;
    if !s.seen { return s; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, s.z, 1.0);
    s.p = at.xyz / at.w;
    let folded = unpack2x16snorm(square);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    s.n = normalize(n);
    return s;
}

/// The way the surface itself faces, without the bumps of its normal map. Across a plane the depth is linear in the picture, so the
/// pixels beside this one give the plane it lies in, on each axis the one that lies closer to it. Where they lie on something else the
/// plane is that of nothing, and the normal stands in for it.
fn flat_way_of(pixel: vec2<u32>, s: Surface) -> vec3<f32> {
    let at = vec2<i32>(pixel);
    let sides = vec4<f32>(textureLoad(depth, at + vec2<i32>(1, 0), 0) - s.z, s.z - textureLoad(depth, at - vec2<i32>(1, 0), 0),
        textureLoad(depth, at + vec2<i32>(0, 1), 0) - s.z, s.z - textureLoad(depth, at - vec2<i32>(0, 1), 0));
    let slope = select(sides.yw, sides.xz, abs(sides.xz) < abs(sides.yw)) * view.viewport.xy * vec2<f32>(0.5, -0.5);
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    // A plane goes the other way through a matrix than its points do.
    let plane = vec4<f32>(-slope, 1.0, dot(slope, ndc) - s.z) * view.view_proj;
    let way = plane.xyz / max(length(plane.xyz), 1.0e-30);
    let along = dot(way, s.n);
    return select(s.n, way * sign(along), abs(along) > 0.5);
}

/// What a pixel with this surface gets.
fn light_of(pixel: vec2<u32>, s: Surface) -> vec4<f32> {
    let p = s.p;
    let n = s.n;
    // The way that is most open, as lighting takes it for the sky.
    let closed = textureSampleLevel(occlusion_map, probe_sampler, (vec2<f32>(pixel) + 0.5) * view.viewport.zw, 0.0);
    let bent = select(normalize(n + closed.xyz), n, closed.a == 0.0);

    var flat_way = n;
    if TRIAL_PROBE_FRONT != 0u { flat_way = flat_way_of(pixel, s); }

    // As far from the surface as along the normal. Between two walls that is as far from the second one too. Where the way leans over so
    // much that it would go on for long it ends before that.
    var ahead_way = n;
    if TRIAL_PROBE_OPEN != 0u && closed.a != 0.0 {
        // The open way was found at half the size and leans too little right at an edge, where single bright pixels were left with it.
        // In a deep gap next to nothing of the normal is left, and the way must not turn back into the surface.
        let along = dot(n, closed.xyz) * 1.6;
        let lean = normalize(closed.xyz * 1.6 + n * (max(1.0 + along, 0.1) - along));
        ahead_way = lean / max(dot(n, lean), 0.667);
    }

    let params = textureLoad(gb_params, pixel, 0);
    // Metal scatters nothing, and lighting takes what is found here for its mirror image. So metal gets the light from
    // where it mirrors, as lighting asks the sky for it. With the light on its own side it would look like painted clay. The
    // rougher it is the more it sends on from the sides as well, which a probe doesn't have in the mirrored direction. The
    // light on its own side in its place comes close to GGX for each roughness from 0.4 on.
    let metal = textureLoad(gb_color, pixel, 0).a;
    let leaf = (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_FOLIAGE;
    var light = vec4<f32>(0.0);
    // The surface itself, what metal mirrors, and the other side of a leaf. All three ask from one place in this shader, because
    // DirectX's compiler puts all of `light_at` where it is called, and with three calls it took more than twice as long.
    for (var turn = 0u; turn < 3u; turn++) {
        if (turn == 1u && metal <= 0.0) || (turn == 2u && !leaf) { continue; }
        var normal = n;
        var towards = bent;
        if turn == 1u {
            let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
            let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
            towards = normalize(mix(reflect(-to_eye, n), n, params.x * params.x * 0.5));
        } else if turn == 2u {
            normal = -n;
            towards = -bent;
        }
        let side = select(1.0, -1.0, turn == 2u);
        let found = light_at(p, normal, flat_way * side, ahead_way * side, towards);
        if turn == 0u {
            light = found;
        } else if turn == 1u {
            light = mix(light, found, metal * metal * (1.0 - params.x * params.x * params.x));
        } else {
            // Lighting has one light for both sides of a leaf. It gets the mean, each side with its part in what the eye sees.
            let roots = textureLoad(gb_color, pixel, 0).rgb;
            let color = roots * roots;
            let through = min(color * params.z, 1.0 - color);
            light = vec4<f32>((light.rgb * color + found.rgb * through) / max(color + through, vec3<f32>(1.0e-5)), light.a);
        }
    }
    return vec4<f32>(min(light.rgb, vec3<f32>(60000.0)), light.a);
}

@compute @workgroup_size(8, 8)
fn cs_light_probes(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(vec2<f32>(id.xy) >= view.viewport.xy) { return; }
    let s = surface_at(id.xy);
    var light = vec4<f32>(0.0);
    if s.seen { light = light_of(id.xy, s); }
    textureStore(indirect, id.xy, light);
}
