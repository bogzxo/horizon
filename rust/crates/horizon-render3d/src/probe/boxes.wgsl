// boxes.wgsl: what a smooth surface mirrors inside a box with a reflection probe (plan section 7.4). The picture was taken
// from one point, and a mirrored way is followed to the wall of the box, so a window is seen where it is and not where it
// would be from that point (Lagarde and Zanuttini 2012). For every pass that declares these two and has a sampler.
struct ReflectionBox {
    to_box: mat3x4<f32>,              // rows; metres, from relative to the camera to the middle of the box
    half: vec3<f32>, blend: f32,      // metres
    center: vec3<f32>, layer: u32,    // where the picture was taken from, relative to the camera
    share: f32, pad0: f32, pad1: f32, pad2: f32,
}
struct ReflectionBoxes { count: u32, pad0: u32, pad1: u32, pad2: u32, boxes: array<ReflectionBox, 16> }
@group(0) @binding(30) var<uniform> reflection_boxes: ReflectionBoxes;
/// Light, and in alpha what isn't sky.
@group(0) @binding(31) var box_images: texture_cube_array<f32>;

/// The light that comes back along `way` from what the boxes know, and how much of it they know. The first box has the
/// highest priority. Through a window it is the sky's turn, which alpha leaves open.
fn boxed_light(p: vec3<f32>, way: vec3<f32>, roughness: f32, smooth_sampler: sampler) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    var rest = 1.0;
    let levels = f32(textureNumLevels(box_images) - 1u);
    for (var i = 0u; i < min(reflection_boxes.count, 16u) && rest > 0.001; i++) {
        let one = reflection_boxes.boxes[i];
        let at = vec4<f32>(p, 1.0) * one.to_box;
        let inside = one.half - abs(at);
        let depth = min(inside.x, min(inside.y, inside.z));
        if depth <= 0.0 { continue; }
        let share = clamp(depth / max(one.blend, 1.0e-3), 0.0, 1.0) * one.share * rest;
        if share <= 0.0 { continue; }
        let along = vec4<f32>(way, 0.0) * one.to_box;
        let walls = (select(-one.half, one.half, along >= vec3<f32>(0.0)) - at) / select(along, vec3<f32>(1.0e-6), abs(along) < vec3<f32>(1.0e-6));
        let far = min(abs(walls.x), min(abs(walls.y), abs(walls.z)));
        let seen = p + way * far - one.center;
        // A rough surface close to the wall sees less of it than the picture's own point does.
        let wide = clamp(roughness * sqrt(clamp(far / max(length(seen), 1.0e-3), 0.0, 1.0)), 0.0, 1.0);
        sum += textureSampleLevel(box_images, smooth_sampler, seen, one.layer, wide * levels) * share;
        rest -= share;
    }
    return sum;
}
