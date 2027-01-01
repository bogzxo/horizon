// Same bindings, bent-normal convention and screen filter as cs_gtao.
// Two stratified cosine samples per half-resolution texel after the first frame.
// The normal projection is already included by the sampling distribution.
@group(1) @binding(0) var ambient_scene: acceleration_structure;

fn ambient_trace(texel: vec2<u32>, relative: vec3<f32>, n: vec3<f32>, distance: f32) -> vec4<f32> {
    let axis = select(vec3<f32>(0,1,0), vec3<f32>(1,0,0), abs(n.y) > 0.95);
    let u = normalize(cross(axis, n));
    let v = cross(n,u);
    let bias = clamp(0.24 / pixels_at(distance), 0.001, inputs.radius * 0.05);
    let origin = view.camera_pos + (relative + n * bias);
    let phase = select(0.0, f32(view.frame % 32u), inputs.keep != 0u);
    let spin = fract(52.982 * fract(dot(vec2<f32>(texel), vec2<f32>(0.06711056,0.00583715))));
    let azimuth = fract(spin + phase * 0.61803399);
    let offset = fract(random(vec3<u32>(texel, 169u)) + phase * 0.41421356);
    let count = select(4u,2u,inputs.keep != 0u);
    var closed = vec4<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let a = 2.0 * PI * (azimuth + f32(i) / f32(count));
        let radius2 = fract(offset + f32(i) / f32(count));
        let dir = n * sqrt(1.0 - radius2) + sqrt(radius2) * (cos(a)*u + sin(a)*v);
        var query: ray_query;
        // Closest opaque hit. Early termination would give the wrong falloff
        // when the short ray crosses more than one object.
        rayQueryInitialize(&query, ambient_scene, RayDesc(1u,1u,bias,inputs.radius,origin,dir));
        let pending = rayQueryProceed(&query);
        let hit = rayQueryGetCommittedIntersection(&query);
        if !pending && hit.kind != 0u {
            let weight = clamp((inputs.radius - hit.t) / (inputs.radius * FADE), 0., 1.);
            closed += vec4<f32>(-dir * 1.48,1.) * weight;
        }
    }
    return closed / f32(count);
}

@compute @workgroup_size(8,8)
fn trace_ambient(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(raw_out);
    if any(id.xy >= size) { return; }
    let pixel = id.xy * 2u;
    let d = textureLoad(depth, pixel, 0);
    var closed = vec4<f32>(0.0);
    var distance = 0.0;
    var n = vec3<f32>(0.0);
    if d > 0.0 {
        distance = distance_of(d);
        n = world_normal_at(pixel);
        let p = place((vec2<f32>(pixel) + 0.5) * view.viewport.zw, distance);
        let rotation = mat3x3<f32>(inputs.to_view[0].xyz, inputs.to_view[1].xyz, inputs.to_view[2].xyz);
        let relative = p * rotation;
        let wanted = inputs.radius * pixels_at(distance);
        let fade = smoothstep(inputs.ray_reach * 0.8, inputs.ray_reach, length(relative));
        if wanted > 1.5 && fade < 1.0 {
            closed = ambient_trace(id.xy,relative,n,distance);
        }
        // Beyond the ray scene, return to screen horizons. Only the narrow
        // handoff band sees both estimators. Their results are never added.
        if wanted > 1.5 && fade > 0.0 {
            let long = min(wanted, inputs.most);
            let reach = inputs.radius * long / wanted;
            let s = closed_in(id.xy, p, rotation*n,long,reach,vec2<f32>(size),0u)
                  + closed_in(id.xy, p, rotation*n,long,reach,vec2<f32>(size),1u);
            let way = (s.xyz * -1.48 / f32(SLICES)) * rotation;
            closed = mix(closed,vec4<f32>(way,clamp(s.w / f32(SLICES),0.,1.)),fade);
        }
    }
    textureStore(raw_out, id.xy, closed);
    textureStore(surface_out, id.xy, vec4<u32>(bitcast<u32>(distance),pack4x8snorm(vec4<f32>(n,0.)),0u,0u));
}
