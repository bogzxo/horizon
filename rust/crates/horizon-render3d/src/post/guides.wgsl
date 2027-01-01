// Capture opaque materials before translucent layers reuse the G-buffer.
// Keep the same view prefix, normal encoding and BRDF table as lighting.
struct ViewPrefix {
    view_projection: mat4x4f,
    inverse: mat4x4f,
}
@group(0) @binding(0) var<uniform> view: ViewPrefix;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var base: texture_2d<f32>;
@group(0) @binding(3) var normal: texture_2d<u32>;
@group(0) @binding(4) var parameters: texture_2d<f32>;
@group(0) @binding(5) var brdf: texture_2d<f32>;
@group(0) @binding(6) var linear: sampler;

struct Guides {
    @location(0) diffuse: vec4f,
    @location(1) specular: vec4f,
    @location(2) surface: vec4f,
}

@vertex
fn screen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn returned_light(f0: vec3f, table: vec2f) -> vec3f {
    return (f0 * table.x + table.y) * (1.0 + f0 * (1.0 / max(0.001,table.x + table.y) - 1.0));
}

fn material_guides(at: vec4f) -> Guides {
    let pixel = vec2u(at.xy);
    let z = textureLoad(depth,pixel,0);
    if z == 0.0 {
        return Guides(vec4f(0.0), vec4f(0.0), vec4f(0.0,0.0,1.0,1.0));
    }
    let folded = unpack2x16snorm(textureLoad(normal,pixel,0).x);
    var n = vec3f(folded,1.0-abs(folded.x)-abs(folded.y));
    n -= vec3f(select(vec2f(-1.0),vec2f(1.0),n.xy >= vec2f(0.0))*max(-n.z,0.0),0.0);
    n = normalize(n);
    let params = textureLoad(parameters,pixel,0);
    let kind = u32(params.a*255.0 + 0.5) & 15u;
    let roughness = params.x;
    if kind == 3u {
        // An emissive surface has no reflected or diffuse lobe.
        return Guides(vec4f(0.0),vec4f(0.0),vec4f(n,1.0));
    }
    let uv = at.xy / vec2f(textureDimensions(depth));
    let ndc = uv * vec2f(2.0,-2.0) + vec2f(-1.0,1.0);
    let pos = view.inverse * vec4f(ndc,z,1.0);
    let eye = normalize(-pos.xyz);
    let nv = clamp(dot(eye,n),0.001,1.0);
    let lut = (vec2f(sqrt(nv),roughness)*31.0 + 0.5) / 32.0;
    let table = textureSampleLevel(brdf,linear,lut,0.0).xy;
    let root = textureLoad(base,pixel,0);
    let color = root * root;
    // Cloth, skin and ground cover use the alpha channel for other data.
    let metallic = select(color.a,0.0,kind == 9u || kind == 10u || kind == 14u);
    let dielectric = returned_light(vec3f(0.04),table);
    let diffuse = color.rgb * (1.0-metallic) * (1.0-dielectric);
    let specular = mix(dielectric, returned_light(color.rgb,table),metallic);
    return Guides(vec4f(saturate(diffuse),1.0),vec4f(saturate(specular),1.0),vec4f(n,roughness));
}

@fragment
fn capture_guides(@builtin(position) at: vec4f) -> Guides {
    return material_guides(at);
}

// MetalFX consumes the same data with a separate single-channel roughness
// texture. Write it in the same pass without paying for it on other paths.
struct SeparateGuides {
    @location(0) diffuse: vec4f,
    @location(1) specular: vec4f,
    @location(2) normal: vec4f,
    @location(3) roughness: f32,
}

@fragment
fn capture_separate(@builtin(position) at: vec4f) -> SeparateGuides {
    let g = material_guides(at);
    return SeparateGuides(g.diffuse,g.specular,vec4f(g.surface.xyz,1.0),g.surface.w);
}
