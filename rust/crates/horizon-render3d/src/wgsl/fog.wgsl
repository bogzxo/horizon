// fog.wgsl: volumetric fog (plan section 7.5). Put it after common.wgsl, types.wgsl, the sky's light.wgsl, shadow.wgsl,
// froxels.wgsl, gi.wgsl and fog_look.wgsl.
//
// cs_fog_light finds the light that the air sends to the camera at as many places as the volume has texels, one new place in each froxel a frame,
// and mixes it with what the frames before found. cs_fog_sum adds it up away from the camera. fs_fog lays it over the
// image. How much the fog hides is known exactly along any line, so the volume only says which light it has.
struct FogView {                      // 112 bytes, uniform
    before: mat4x4<f32>,              // last frame's camera-relative world -> view
    moved: vec3<f32>, fresh: f32,     // metres the camera went since; this frame's share in what is kept
    jitter: vec3<f32>, gi: u32,       // within a froxel, from -0.5 to 0.5; GI_*
    tan_before: vec2<f32>, pad: vec2<f32>,
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(3) var<uniform> fog: FogView;
@group(0) @binding(4) var<uniform> sky_light: SkyLight;
@group(0) @binding(5) var linear: sampler;
@group(0) @binding(6) var fog_map: texture_3d<f32>;                  // what the pass reads: light kept, light found, or the sum
@group(0) @binding(7) var fog_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(8) var depth: texture_depth_2d;
@group(2) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(2) @binding(1) var<storage, read> light_masks: array<u32>;

const FOG_LONGEST = 32000.0;
const GI_OFF = 0u;
const SUN_SHADOWS = 4u;

/// The share of light that turns by an angle, a steradian (Henyey and Greenstein 1941).
fn fog_turned(cosine: f32) -> f32 {
    let g = clamp(environment.fog_anisotropy, -0.95, 0.95);
    let d = max(1.0 + g * g - 2.0 * g * cosine, 1.0e-4);
    return (1.0 - g * g) / (12.566371 * d * sqrt(d));
}

/// The light that full fog at a point would send to the camera.
fn fog_light(p: vec3<f32>, wide: f32) -> vec3<f32> {
    let along = p / max(length(p), 1.0e-4);
    let onward = select(-along, -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z), (view.flags & VIEW_ORTHO) != 0u);
    // From everywhere: the mean light a surface would get, over pi.
    var sum = environment.ambient;
    if fog.gi != GI_OFF {
        var around = vec3<f32>(0.0);
        var rest = 1.0;
        let outside = max(sky_light.sh[0].rgb, vec3<f32>(0.0)) + probe_volumes.ambient;
        for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {
            let share = volume_share(probe_volumes.volumes[i], p) * rest;
            if share <= 0.0 { continue; }
            around += volume_air(probe_volumes.volumes[i], p, vec4<f32>(outside, 0.0)).rgb * share;
            rest -= share;
        }
        around += outside * rest;
        // Without probes the ambient stands for the light that comes back from surfaces.
        sum = around / 3.14159265 * environment.gi_intensity + select(vec3<f32>(0.0), environment.ambient, probe_volumes.count == 0u);
    }
    if any(sky_light.sun > vec3<f32>(0.0)) {
        // Pages are only drawn for the surfaces that are seen, at levels that fit their distance. Those are the level for this
        // place or a coarser one, and the search goes that way until one answers.
        let up = -environment.sun_direction;
        if (environment.flags & SUN_SHADOWS) == 0u || sun_lit(p, up) {
            sum += sky_light.sun * fog_turned(dot(environment.sun_direction, onward));
        }
    }
    let words = (froxel.light_count + 31u) / 32u;
    if words != 0u {
        let first = froxel_of(p) * 32u;
        for (var word = 0u; word < words; word++) {
            var bits = light_masks[first + word];
            while bits != 0u {
                let i = word * 32u + firstTrailingBit(bits);
                bits &= bits - 1u;
                let to_light = lights[i].position - p;
                let far = max(length(to_light), 1.0e-4);
                let part = arriving(lights[i], to_light);
                if part <= 0.0 || !local_lit(i, p, to_light / far) { continue; }
                // Within the froxel that holds the lamp the inverse square has no end.
                let near = min(far * far / (wide * wide), 1.0);
                sum += lights[i].color * part * near * fog_turned(dot(-to_light / far, onward));
            }
        }
    }
    return sum * environment.fog_color;
}

@compute @workgroup_size(4, 4, 4)
fn cs_fog_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let texels = textureDimensions(fog_out);
    if any(id >= texels) { return; }
    let size = vec3<f32>(texels);
    let middle = (vec3<f32>(id) + 0.5) / size;
    let p = fog_point(middle + fog.jitter / size);
    let wide = 0.5 * distance(fog_point(vec3<f32>(middle.xy, f32(id.z) / size.z)), fog_point(vec3<f32>(middle.xy, f32(id.z + 1u) / size.z)));
    var light = min(fog_light(p, max(wide, 0.05)), vec3<f32>(FOG_BRIGHTEST));
    let old = fog_place(fog.before, fog.tan_before, fog_point(middle) + fog.moved);
    if fog.fresh < 1.0 && all(old >= vec3<f32>(0.0)) && all(old <= vec3<f32>(1.0)) {
        light = mix(textureSampleLevel(fog_map, linear, old, 0.0).rgb, light, fog.fresh);
    }
    textureStore(fog_out, id, vec4<f32>(light, 1.0));
}

@compute @workgroup_size(8, 8)
fn cs_fog_sum(@builtin(global_invocation_id) id: vec3<u32>) {
    let texels = textureDimensions(fog_out);
    if any(id.xy >= texels.xy) { return; }
    let size = vec3<f32>(texels);
    let across = (vec2<f32>(id.xy) + 0.5) / size.xy;
    var from_here = fog_point(vec3<f32>(across, 0.0));
    var sum = vec3<f32>(0.0);
    var left = 1.0;
    for (var slice = 0u; slice < texels.z; slice++) {
        let there = fog_point(vec3<f32>(across, f32(slice + 1u) / size.z));
        let lost = fog_between(from_here, there);
        sum += textureLoad(fog_map, vec3<u32>(id.xy, slice), 0).rgb * lost * left;
        left *= 1.0 - lost;
        textureStore(fog_out, vec3<u32>(id.xy, slice), vec4<f32>(min(sum, vec3<f32>(FOG_BRIGHTEST)), 1.0 - left));
        from_here = there;
    }
}

@vertex
fn vs_fog(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_fog(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let ndc = at.xy * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    // The sky has depth 0, which is no distance at all, so it is taken as something very far away.
    let far = view.inv_view_proj * vec4<f32>(ndc, max(textureLoad(depth, vec2<u32>(at.xy), 0), 1.0e-7), 1.0);
    var p = far.xyz / far.w;
    p *= min(FOG_LONGEST / max(length(p), 1.0e-4), 1.0);
    return fog_seen(p);
}
