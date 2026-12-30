// Asks shadow.wgsl about points the CPU picked, and shades a picture for people to look at.
struct Receiver { position: vec3<f32>, light: u32, normal: vec3<f32>, source_radius: f32 }
struct Sun { direction: vec3<f32>, cos_radius: f32, light_count: u32, width: u32, height: u32, frame: u32 }
@group(0) @binding(0) var<uniform> sun: Sun;
@group(0) @binding(1) var<storage, read> receivers: array<Receiver>;
@group(0) @binding(2) var<storage, read_write> answers: array<vec2<f32>>;
@group(1) @binding(0) var<uniform> view: GpuView;
@group(1) @binding(1) var depth_image: texture_depth_2d;
@group(1) @binding(2) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(3) var<storage, read_write> picture: array<u32>;

/// One read without a filter, and the filter.
@compute @workgroup_size(64)
fn cs_probe(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let at = (group.y * 256u + group.x) * 64u + local;
    if at >= arrayLength(&receivers) { return; }
    let r = receivers[at];
    let noise = shadow_noise(vec2<u32>(at, at / 7u), sun.frame);
    if r.light == NONE - 1u {
        // At a page edge the filter centre may lack a wind field while
        // the tap itself has plant depth. Compare with a still field.
        let level = sun_level(r.position);
        let missing = sun_gap(level, r.position, r.normal, vec4<f32>(0.0));
        let still = sun_gap(level, r.position, r.normal, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        answers[at] = vec2<f32>(f32(missing > 0.0), f32(still > 0.0));
    } else if r.light == NONE {
        answers[at] = vec2<f32>(f32(sun_lit(r.position, r.normal)), sun_shadow(r.position, r.normal, sun.direction, sun.cos_radius, noise));
    } else {
        let first = first_local_view(r.light);
        let place = shadow_views[first].origin;
        answers[at] = vec2<f32>(f32(local_lit(r.light, r.position, r.normal)), local_shadow(r.light, place, r.source_radius, r.position, r.normal, noise));
    }
}

fn place(pixel: vec2<i32>) -> vec4<f32> {
    let inside = clamp(pixel, vec2<i32>(0), vec2<i32>(view.viewport.xy) - 1);
    let depth = textureLoad(depth_image, inside, 0);
    let ndc = ((vec2<f32>(inside) + 0.5) * view.viewport.zw * 2.0 - 1.0) * vec2<f32>(1.0, -1.0);
    let p = view.inv_view_proj * vec4<f32>(ndc, max(depth, 1e-9), 1.0);
    return vec4<f32>(p.xyz / p.w, depth);
}
/// Along the side where the surface goes on.
fn slope(pixel: vec2<i32>, step: vec2<i32>, here: vec3<f32>) -> vec3<f32> {
    let after = place(pixel + step).xyz - here;
    let before = here - place(pixel - step).xyz;
    if dot(after, after) < 1e-12 { return before; }
    if dot(before, before) < 1e-12 { return after; }
    return select(before, after, dot(after, after) < dot(before, before));
}

@compute @workgroup_size(8, 8)
fn cs_picture(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= sun.width || id.y >= sun.height { return; }
    let pixel = vec2<i32>(id.xy);
    let here = place(pixel);
    var color = vec3<f32>(0.35, 0.5, 0.75);
    if here.w > 0.0 {
        var normal = normalize(cross(slope(pixel, vec2<i32>(0, 1), here.xyz), slope(pixel, vec2<i32>(1, 0), here.xyz)));
        if dot(normal, here.xyz) > 0.0 { normal = -normal; }
        color = vec3<f32>(0.10, 0.12, 0.16) * (0.75 + 0.25 * normal.y);
        for (var tap = 0u; tap < 8u; tap++) {
            let noise = shadow_noise(id.xy, tap);
            let facing = max(-dot(normal, sun.direction), 0.0);
            if facing > 0.0 { color += vec3<f32>(0.75, 0.70, 0.60) * facing / 8.0 * sun_shadow(here.xyz, normal, sun.direction, sun.cos_radius, noise); }
            for (var i = 0u; i < sun.light_count; i++) {
                let light = lights[i];
                let to_light = light.position - view.camera_pos - here.xyz;
                let far = length(to_light);
                let along = dot(normal, to_light) / far;
                let cone = smoothstep(light.cos_outer, mix(light.cos_outer, 1.0, 0.3), -dot(to_light / far, light.direction));
                let fall = max(1.0 - far / light.range, 0.0) * select(1.0, cone, light.kind == 1u);
                if along <= 0.0 || fall <= 0.0 { continue; }
                color += light.color * along * fall * fall / 8.0 * local_shadow(i, light.position - view.camera_pos, light.source_radius, here.xyz, normal, noise);
            }
        }
    }
    picture[id.y * sun.width + id.x] = pack4x8unorm(vec4<f32>(pow(color, vec3<f32>(1.0 / 2.2)), 1.0));
}
