// look.wgsl: cs_look writes all that an artist does to the colours of a picture into one small table, from exposed light to display
// values. It runs when something about the look has changed. So the picture pays for one lookup, whatever is in it. Put it after
// common.wgsl, state.wgsl, TONE_MAP_WGSL and look_steps.wgsl.
struct Look {                         // 160 bytes, uniform
    white: mat3x3<f32>,               // the white balance, for light
    gain: vec3<f32>, saturation: f32,
    lift: vec3<f32>, contrast: f32,
    power: vec3<f32>, curve: u32,     // 1 / gamma, and for tone_map_linear
    from_a: vec3<f32>, share_a: f32,  // the display value of the first step of a table, and how much it counts
    over_a: vec3<f32>, pad_a: f32,    // 1 / the display values from its first to its last step
    from_b: vec3<f32>, share_b: f32,
    over_b: vec3<f32>, pad_b: f32,
}
@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var table_a: texture_3d<f32>;
@group(0) @binding(2) var table_b: texture_3d<f32>;
@group(0) @binding(3) var graded: texture_storage_3d<rgba16float, write>;

/// Light of middle grey, which contrast leaves where it is.
const MIDDLE: f32 = 0.18;

/// Between the steps of a table it goes along the four corners of a tetrahedron, which keeps greys grey.
fn mapped(table: texture_3d<f32>, shown: vec3<f32>, start: vec3<f32>, over: vec3<f32>) -> vec3<f32> {
    let last = vec3<i32>(textureDimensions(table)) - 1;
    let at = clamp((shown - start) * over, vec3<f32>(0.0), vec3<f32>(1.0)) * vec3<f32>(last);
    let low = min(vec3<i32>(at), max(last - 1, vec3<i32>(0)));
    let part = at - vec3<f32>(low);
    // The largest part goes first. Ties may go either way, as the corner between them then counts for nothing.
    let first = select(select(vec3<i32>(0, 0, 1), vec3<i32>(0, 1, 0), part.y >= part.z),
        select(vec3<i32>(0, 0, 1), vec3<i32>(1, 0, 0), part.x >= part.z), part.x >= part.y);
    let other = select(select(vec3<i32>(1, 1, 0), vec3<i32>(1, 0, 1), part.y < part.z),
        select(vec3<i32>(1, 1, 0), vec3<i32>(0, 1, 1), part.x < part.z), part.x < part.y);
    let most = max(part.x, max(part.y, part.z));
    let least = min(part.x, min(part.y, part.z));
    let middle = part.x + part.y + part.z - most - least;
    let end = min(low + 1, last);
    return textureLoad(table, low, 0).rgb * (1.0 - most)
        + textureLoad(table, min(low + first, last), 0).rgb * (most - middle)
        + textureLoad(table, min(low + other, last), 0).rgb * (middle - least)
        + textureLoad(table, end, 0).rgb * least;
}

fn looks(exposed: vec3<f32>) -> vec3<f32> {
    var light = max(look.white * exposed, vec3<f32>(0.0)) * look.gain;
    // The contrast goes by the brightness, so colours keep their hue and get no stronger by it.
    let bright = max(luminance(light), 1.0e-6);
    light *= pow(bright / MIDDLE, look.contrast - 1.0);
    light = max(mix(vec3<f32>(luminance(light)), light, look.saturation), vec3<f32>(0.0));
    var shown = tone_map_scene_linear(light, look.curve);
    shown = pow(clamp(look.lift + shown * (1.0 - look.lift), vec3<f32>(0.0), vec3<f32>(1.0)), look.power);
    var sum = shown * max(1.0 - look.share_a - look.share_b, 0.0);
    if look.share_a > 0.0 { sum += mapped(table_a, shown, look.from_a, look.over_a) * look.share_a; }
    if look.share_b > 0.0 { sum += mapped(table_b, shown, look.from_b, look.over_b) * look.share_b; }
    return clamp(sum, vec3<f32>(0.0), vec3<f32>(1.0));
}

@compute @workgroup_size(4, 4, 4)
fn cs_look(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(graded);
    if any(id >= size) { return; }
    let light = look_light(vec3<f32>(id) / vec3<f32>(size - 1u));
    textureStore(graded, id, vec4<f32>(looks(light), 1.0));
}
