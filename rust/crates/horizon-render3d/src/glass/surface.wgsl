// surface.wgsl (glass): from a layer's visibility to its surface. Goes after shade.wgsl, whose functions read the maps.
//   glass_color  square roots of the tint, and opacity
//   glass_data   the octahedral normal, and from the lowest byte on roughness, index of refraction (1 to 3) and how far it
//                is filled (`GpuMaterial::reserved[0]`, 0 for a pane and 1 for a liquid)
// The nearest layer also writes its motion where it hides most of what is behind it, as a window with paint on it or dark wine.
// Otherwise the antialiasing would follow what is hardly seen there, and what is on the glass would smear when either moves.
const TRIAL_GLASS_MOTION = 0u;
/// The share of the light behind it that glass lets through, below which it is the glass that is seen.
const HIDES = 0.5;
@group(0) @binding(7) var glass_color: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(8) var glass_data: texture_storage_2d<rg32uint, write>;

@compute @workgroup_size(8, 8)
fn cs_glass_surface(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(visibility)) { return; }
    let visible = textureLoad(visibility, pixel, 0).xy;
    if visible.x == 0u { return; }
    let hit = hit_at(visible, ndc_of(pixel));
    let s = surface_of(hit);
    let material = materials[material_of(s.instance, s.material_slot)];
    let m = mapping_of(material, s);
    let texel = sample_surface(COLOR_MAP, material.base_color_map, m, s, vec4<f32>(1.0));
    let tint = clamp(material.base_color.rgb * s.color.rgb * texel.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let opacity = clamp(material.opacity * texel.a, 0.0, 1.0);
    if TRIAL_GLASS_MOTION != 0u {
        // As in glass.wgsl, without what is mirrored.
        let dyed = mix(vec3<f32>(1.0), tint, pow(1.0 - opacity, 8.0));
        let bent = sqrt(max(1.0 - (1.0 - pow(dot(s.normal, s.to_eye), 2.0)) / max(material.ior * material.ior, 1.0), 0.0));
        let absorbed = pow(max(tint, vec3<f32>(1.0e-4)), vec3<f32>(bent));
        let through = (1.0 - opacity) * mix(dyed, absorbed, clamp(material.reserved.x, 0.0, 1.0));
        // Of a further layer this is an image of a single texel.
        if dot(through, vec3<f32>(0.2126, 0.7152, 0.0722)) < HIDES && all(pixel < textureDimensions(motion)) {
            textureStore(motion, pixel, vec4<u32>(pack2x16float(motion_of(hit)), 0u, 0u, 0u));
        }
    }
    let roughness = roughness_of(material, sample_surface(DATA_MAP, material.orm_map, m, s, vec4<f32>(1.0)));
    let ior = (max(material.ior, 1.0) - 1.0) * 0.5;
    textureStore(glass_color, pixel, vec4<f32>(sqrt(tint), opacity));
    textureStore(glass_data, pixel, vec4<u32>(octahedral(mapped_normal(material, m, s)), pack4x8unorm(vec4<f32>(roughness, ior, material.reserved.x, 0.0)), 0u, 0u));
}
