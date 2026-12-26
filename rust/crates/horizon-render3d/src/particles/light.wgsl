// light.wgsl: cs_particles_light finds the light at each particle that a view sees. Goes after common.wgsl, types.wgsl, the
// sky's light.wgsl, shadow.wgsl, froxels.wgsl, arriving.wgsl, volumes.wgsl, gi.wgsl, fog_look.wgsl and shared.wgsl.
//
// It is asked once for each and not for every pixel, as there may be ten layers of them over a pixel.
struct Seeing { chunks: u32, sorted: u32, pixels: f32, gi: u32, pad: vec4<u32> }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(3) var<uniform> seeing: Seeing;
@group(0) @binding(4) var<uniform> sky_light: SkyLight;
@group(0) @binding(5) var linear: sampler;
@group(0) @binding(6) var fog_map: texture_3d<f32>;
@group(0) @binding(7) var<storage, read_write> shown: array<Shown>;
@group(2) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(2) @binding(1) var<storage, read> light_masks: array<u32>;

const GI_OFF = 0u;
const SUN_SHADOWS = 4u;
const PI = 3.14159265;
/// The most that a half float can hold.
const MOST = 65000.0;

/// How much more of the light goes on than comes back, as in smoke in front of a lamp (Henyey and Greenstein 1941). 1 is even.
fn onward(cosine: f32) -> f32 {
    let g = 0.5;
    let d = max(1.0 + g * g - 2.0 * g * cosine, 1.0e-4);
    return mix(1.0, (1.0 - g * g) / (d * sqrt(d)), 0.4);
}

/// How much more light a drop sends than what the air around it has on average.
const DROP_LIGHT = 4.0;
/// The same for the light of a lamp, which shines through it. Rain is seen best close to a street lamp.
const DROP_LAMP_LIGHT = 3.0;

@compute @workgroup_size(64)
fn cs_particles_light(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let at = group.x * 64u + index;
    if group.x >= seeing.chunks || shown[at].size <= 0.0 { return; }
    let p = shown[at].center;
    let size = shown[at].size;
    // What see.wgsl has left there: how much of the light it takes.
    let lit = shown[at].air.x;
    if textureDimensions(fog_map).x > 1u {
        let fog = fog_seen(p);
        shown[at].fog = vec2<u32>(pack2x16float(min(fog.rg, vec2<f32>(MOST))), pack2x16float(vec2<f32>(min(fog.b, MOST), fog.a)));
    }
    if lit <= 0.0 { return; }

    // From everywhere, as in fog.wgsl.
    var air = environment.ambient;
    if seeing.gi != GI_OFF {
        var around = vec3<f32>(0.0);
        var rest = 1.0;
        let outside = max(sky_light.sh[0].rgb, vec3<f32>(0.0)) + probe_volumes.ambient;
        for (var i = 0u; i < min(probe_volumes.count, 16u) && rest > 0.001; i++) {
            let share = volume_share(probe_volumes.volumes[i], p) * rest;
            if share <= 0.0 { continue; }
            around += volume_air(probe_volumes.volumes[i], p, vec4<f32>(outside, 0.0)).rgb * share;
            rest -= share;
        }
        around += outside * rest;
        air = around / PI * environment.gi_intensity + select(vec3<f32>(0.0), environment.ambient, probe_volumes.count == 0u);
    }

    // A drop turns the whole sky upside down in itself, so it is about as bright as that and stands out in front of dark ground.
    if shown[at].look == LOOK_DROP { air *= DROP_LIGHT; }

    let along = select(p / max(length(p), 1.0e-4), -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z), (view.flags & VIEW_ORTHO) != 0u);
    var sum = vec3<f32>(0.0);
    var source = vec3<f32>(0.0);
    if any(sky_light.sun > vec3<f32>(0.0)) {
        let to_sun = -environment.sun_direction;
        var part = 1.0;
        if (environment.flags & SUN_SHADOWS) != 0u {
            // A large one goes into the shade bit by bit.
            if size < 0.1 {
                part = select(0.0, 1.0, sun_lit(p, to_sun));
            } else {
                part = 0.0;
                for (var i = 0u; i < 4u; i++) {
                    let off = vec3<f32>(select(-1.0, 1.0, (i & 1u) != 0u), select(-1.0, 1.0, (i & 2u) != 0u), select(-1.0, 1.0, i == 0u || i == 3u));
                    part += 0.25 * select(0.0, 1.0, sun_lit(p + off * size * 0.4, to_sun));
                }
            }
        }
        part *= sun_past_clouds(p, to_sun);
        let light = sky_light.sun * part * onward(dot(environment.sun_direction, -along));
        sum += light;
        source += to_sun * dot(light, vec3<f32>(0.2126, 0.7152, 0.0722));
    }
    let gets = select(1.0, DROP_LAMP_LIGHT, shown[at].look == LOOK_DROP);
    let words = min((froxel.light_count + 31u) / 32u, 32u);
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
                // Within the size of the puff the inverse square has no end.
                let near = min(far * far / max(size * size, 1.0e-4), 1.0);
                let light = lights[i].color * gets * part * near * onward(dot(-to_light / far, -along));
                sum += light;
                source += to_light / far * dot(light, vec3<f32>(0.2126, 0.7152, 0.0722));
            }
        }
    }
    shown[at].air = min(air, vec3<f32>(MOST)) * lit;
    let direct = min(sum / PI * lit, vec3<f32>(MOST));
    shown[at].direct = vec2<u32>(pack2x16float(direct.rg), pack2x16float(vec2<f32>(direct.b, 0.0)));
    // Across the picture is enough, the rest of its length is towards the camera or away from it.
    let right = normalize(vec3<f32>(view.view_proj[0].x, view.view_proj[1].x, view.view_proj[2].x));
    let up = normalize(vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y));
    let whole = source / max(length(source), 1.0e-6);
    shown[at].toward = vec2<f32>(dot(whole, right), dot(whole, up));
    shown[at].more = shown[at].more | select(0u, 1u << 12u, dot(whole, along) > 0.0);
}
