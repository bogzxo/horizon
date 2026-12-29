// fog_look.wgsl: how much fog lies in front of a point, and the light it sends. For fog.wgsl, which lays it over the image,
// and glass.wgsl, where each pane has its own fog in front of it. Goes after common.wgsl, types.wgsl and froxels.wgsl, into
// shaders that have `view`, `environment`, `froxel`, the sampler `linear` and the volume `fog_map`.
const TRIAL_PLACED_FOG = 0u;
const FOG_JOIN = 240.0;
const FOG_SPLIT = 0.80;
const FOG_FAR = 200.0;                // metres. Behind it the fog keeps its mean colour
const FOG_CURVE = 5.0;                // how much thinner the first slices are than the last
const FOG_BRIGHTEST = 60000.0;

/// Metres in front of the camera at a place from 0 to 1, and back.
fn fog_depth(w: f32) -> f32 {
    if TRIAL_PLACED_FOG != 0u {
        if w > FOG_SPLIT { return FOG_JOIN * exp2(4.0 * (w - FOG_SPLIT) / (1.0 - FOG_SPLIT)); }
        return FOG_JOIN * (exp(FOG_CURVE * w / FOG_SPLIT) - 1.0) / (exp(FOG_CURVE) - 1.0);
    }
    return FOG_FAR * (exp(FOG_CURVE * w) - 1.0) / (exp(FOG_CURVE) - 1.0);
}
fn fog_slice(depth: f32) -> f32 {
    if TRIAL_PLACED_FOG != 0u {
        if depth > FOG_JOIN { return FOG_SPLIT + (1.0 - FOG_SPLIT) * 0.25 * log2(depth / FOG_JOIN); }
        return FOG_SPLIT * log(1.0 + max(depth, 0.0) / FOG_JOIN * (exp(FOG_CURVE) - 1.0)) / FOG_CURVE;
    }
    return log(1.0 + max(depth, 0.0) / FOG_FAR * (exp(FOG_CURVE) - 1.0)) / FOG_CURVE;
}
/// The camera-relative point at a place of the volume.
fn fog_point(place: vec3<f32>) -> vec3<f32> {
    let far = fog_depth(place.z);
    let across = (place.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0)) * froxel_extent(far);
    return (vec4<f32>(across, -far, 0.0) * froxel.view).xyz;
}
/// The place of a point in a volume.
fn fog_place(to_view: mat4x4<f32>, tan_half: vec2<f32>, position: vec3<f32>) -> vec3<f32> {
    let p = (to_view * vec4<f32>(position, 1.0)).xyz;
    let extent = select(tan_half * max(-p.z, 1.0e-4), -tan_half, tan_half.x < 0.0);
    return vec3<f32>(p.xy / extent * vec2<f32>(0.5, -0.5) + 0.5, select(fog_slice(-p.z), -1.0, p.z > 0.0));
}

/// The density below a height, in metres of full density.
fn fog_below(height: f32) -> f32 {
    let over = height - environment.fog_height;
    if over <= 0.0 || environment.fog_falloff < 1.0e-5 { return over; }
    return (1.0 - exp(-environment.fog_falloff * over)) / environment.fog_falloff;
}
/// The share of light that is lost between two camera-relative points.
fn fog_between(a: vec3<f32>, b: vec3<f32>) -> f32 {
    // Glass also samples the volume when the comparison skips the fog pass.
    if (view.flags & (VIEW_LANDSCAPE_SKY | VIEW_STREAMED_AIR)) == VIEW_LANDSCAPE_SKY { return 0.0; }
    let rise = b.y - a.y;
    let low = view.camera_pos.y + a.y;
    var mean = exp(-max(environment.fog_falloff, 0.0) * max(low + rise * 0.5 - environment.fog_height, 0.0));
    if abs(rise) > 0.05 { mean = clamp((fog_below(low + rise) - fog_below(low)) / rise, 0.0, 1.0); }
    return 1.0 - exp(-environment.fog_density * mean * distance(a, b));
}
/// The light of the fog in front of a camera-relative point, and the share of light that the fog takes away.
fn fog_seen(p: vec3<f32>) -> vec4<f32> {
    var place = fog_place(froxel.view, froxel.tan_half, p);
    let start = select(vec3<f32>(0.0), fog_point(vec3<f32>(place.xy, 0.0)), (view.flags & VIEW_ORTHO) != 0u);
    // A texel of the sum holds what lies in front of the far end of its slice.
    let slice = 1.0 / f32(textureDimensions(fog_map).z);
    let deep = place.z;
    place.z = min(place.z, 1.0) - 0.5 * slice;
    let held = textureSampleLevel(fog_map, linear, place, 0.0);
    // In the spatial field each slice already includes local attenuation.
    // Continue only the global height fog past the farthest slice.
    if TRIAL_PLACED_FOG != 0u {
        if deep <= 1.0 { return held * clamp(deep / slice, 0.0, 1.0); }
        let stop = fog_point(vec3<f32>(place.xy, 1.0));
        let tail = (1.0 - held.a) * fog_between(stop, p);
        let front = textureSampleLevel(fog_map, linear, place - vec3<f32>(0.0, 0.0, 0.075), 0.0);
        let behind = max(held.rgb - front.rgb, vec3<f32>(0.0)) / max(held.a - front.a, 1.0e-5);
        return vec4<f32>(min(held.rgb + behind * tail, vec3<f32>(FOG_BRIGHTEST)), held.a + tail);
    }
    let lost = fog_between(start, p);
    let mean = held.rgb / max(held.a, 1.0e-6);
    if deep <= 1.0 { return vec4<f32>(min(mean * lost, vec3<f32>(FOG_BRIGHTEST)), lost); }
    // Behind the volume the air is lit like the volume's last hundred metres. From a shaded street, the mean of the
    // whole volume would make the haze over sunlit hills dark.
    let distance = -(froxel.view * vec4<f32>(p, 1.0)).z;
    let near = min(fog_between(start, mix(start, p, FOG_FAR / distance)), lost);
    let front = textureSampleLevel(fog_map, linear, place - vec3<f32>(0.0, 0.0, 0.125), 0.0);
    // Where nearly all of the fog lies in front of those metres, their own light is lost in the rounding.
    let share = (held.a - front.a) / max(held.a, 1.0e-6);
    let last = max(held.rgb - front.rgb, vec3<f32>(0.0)) / max(held.a - front.a, 1.0e-6);
    let behind = mix(mean, last, smoothstep(0.01, 0.04, share));
    return vec4<f32>(min(mean * near + behind * (lost - near), vec3<f32>(FOG_BRIGHTEST)), lost);
}
