// shadow_bits.wgsl: cs_shadow_bits (plan section 7.2), which lights reach a pixel, with one bit a light. Put it after
// common.wgsl, types.wgsl, shadow.wgsl and froxels.wgsl.
//
// A soft edge needs many reads of the shadow map. Here each pixel makes one of them, at one of 16 places of the
// filter, and lighting.wgsl counts the bits of the 4 x 4 pixels around its own, which hold each of these places once.
// The places stay the same from frame to frame. When they turned, the edges crawled in a still picture: neighbouring
// pixels share most of their places, so TAA took the noise for a change and followed it. A light whose slot is
// `LAMP_ALONE` found no bit of its own, and lighting asks for its shadow itself.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(6) var gb_normal: texture_2d<u32>;
@group(0) @binding(12) var bits_out: texture_storage_2d<r32uint, write>;
@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(1) var<storage, read> light_masks: array<u32>;
@group(1) @binding(4) var<storage, read> lamp_slots: array<u32>;

const SUN_SHADOWS = 4u;
/// A normal map may turn a surface away from a light that its neighbours still see. They count this pixel's bit, so it is
/// asked for up to here.
const TURNED_AWAY = 0.35;

@compute @workgroup_size(8, 8)
fn cs_shadow_bits(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.xy;
    if any(vec2<f32>(pixel) >= view.viewport.xy) { return; }
    let seen = textureLoad(depth, pixel, 0);
    if seen == 0.0 { return; }                                       // the sky, which nobody counts
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
    let position = at.xyz / at.w;
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var normal = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    normal -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), normal.xy >= vec2<f32>(0.0)) * max(-normal.z, 0.0), 0.0);
    normal = normalize(normal);

    let place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
    let taps = ShadowTaps(shadow_tap((place + 1u) & 15u, vec2<f32>(0.0, 1.0)), shadow_tap(place, vec2<f32>(0.0, 1.0)));

    var bits = 0u;
    if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0))
        && dot(normal, environment.sun_direction) < TURNED_AWAY
        && sun_tap(position, normal, environment.sun_direction, environment.sun_cos_radius, taps) {
        bits = 1u << LAMP_SUN;
    }
    let words = (froxel.light_count + 31u) / 32u;
    if words != 0u {
        let far_off = shadow_level_of_detail(position);
        let across = sun_pixel(position);
        let first = froxel_of(position) * 32u;
        for (var word = 0u; word < words; word++) {
            var here = light_masks[first + word];
            while here != 0u {
                let i = word * 32u + firstTrailingBit(here);
                here &= here - 1u;
                let slot = lamp_slots[i];
                if slot >= LAMP_SUN { continue; }
                let from_light = position - lights[i].position;
                let range = lights[i].range;
                let d2 = dot(from_light, from_light);
                if d2 >= range * range { continue; }
                let distance = sqrt(max(d2, 1.0e-12));
                let along = from_light / distance;
                if dot(normal, along) >= TURNED_AWAY { continue; }
                if lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer { continue; }
                if local_tap(first_local_view(i), lights[i].source_radius, from_light, distance, along, normal, far_off, across, taps) {
                    bits |= 1u << slot;
                }
            }
        }
    }
    textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u, 0u));
}
