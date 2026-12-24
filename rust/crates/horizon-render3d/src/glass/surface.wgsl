// surface.wgsl (glass): from a layer's visibility to its surface. Goes after shade.wgsl, whose functions read the maps.
//   glass_color  square roots of the tint, and opacity
//   glass_data   the octahedral normal, and from the lowest byte on roughness, index of refraction (1 to 3) and how far it
//                is filled (`GpuMaterial::reserved[0]`, 0 for a pane and 1 for a liquid)
@group(0) @binding(7) var glass_color: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(8) var glass_data: texture_storage_2d<rg32uint, write>;

@compute @workgroup_size(8, 8)
fn cs_glass_surface(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(visibility)) { return; }
    let visible = textureLoad(visibility, pixel, 0).xy;
    if visible.x == 0u { return; }
    let s = surface_at(visible, pixel);
    let material = materials[material_of(s.instance, s.material_slot)];
    let m = mapping_of(material, s);
    let texel = sample_surface(material.base_color_map, m, s, vec4<f32>(1.0));
    let tint = clamp(material.base_color.rgb * s.color.rgb * texel.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let roughness = roughness_of(material, sample_surface(material.orm_map, m, s, vec4<f32>(1.0)));
    let ior = (max(material.ior, 1.0) - 1.0) * 0.5;
    textureStore(glass_color, pixel, vec4<f32>(sqrt(tint), clamp(material.opacity * texel.a, 0.0, 1.0)));
    textureStore(glass_data, pixel, vec4<u32>(octahedral(mapped_normal(material, m, s)), pack4x8unorm(vec4<f32>(roughness, ior, material.reserved.x, 0.0)), 0u, 0u));
}
