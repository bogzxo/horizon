// face.wgsl: what a cube face shows, for the light that arrives at the point it was drawn from. Goes after common.wgsl,
// types.wgsl, geometry.wgsl, resolve.wgsl and the sky's light.wgsl.
//
// `faces` holds the distance of every pixel of the six faces, below 0 where the back of a surface is seen, and then
// for each block of 4 x 4 pixels its light, the share of the sky, its direction times its solid angle, and the solid angle
// times the part of all light that is sent back there. Behind the blocks comes the distance of the nearest window pane in every pixel, as light goes through
// it but a probe in the street must not look into a room.
//
// The light of a block is that of the first part, see gi/shares.rs. The face is lit once more for each of the others, and theirs
// stands behind all else, three words for a block. Nothing but the light is another one then.
/// `part` is the one that the face is lit by now. With `whole` the first part has all the light there is.
struct Face { number: u32, part: u32, whole: u32, pad: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var hdr: texture_2d<f32>;
@group(0) @binding(3) var sky_map: texture_2d<f32>;
@group(0) @binding(4) var linear: sampler;
@group(0) @binding(5) var<uniform> face: Face;
@group(0) @binding(6) var panes: texture_depth_2d;     // one texel in a world without glass
@group(0) @binding(7) var gb_color: texture_2d<f32>;   // see shade.wgsl
@group(2) @binding(2) var<storage, read_write> faces: array<f32>;

const SIDE = 64u;
const BLOCKS = 24576u;                // where they begin
const PANES = 36864u;                 // and where the panes do
const MORE = 61440u;                  // the light of the second part, 4608 words, and then of the others
const PART_SKY = 2u;
const NOWHERE = 1.0e9;                // the distance of the sky

var<workgroup> lights: array<vec4<f32>, 64>;
var<workgroup> ways: array<vec4<f32>, 64>;

@compute @workgroup_size(8, 8)
fn cs_face(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let ndc = ndc_of(id.xy);
    let near = view.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let way = normalize(near.xyz / near.w);
    let long = 1.0 + dot(ndc, ndc);
    let solid = 4.0 / f32(SIDE * SIDE) / (long * sqrt(long));
    let visible = textureLoad(visibility, id.xy, 0).xy;
    var light = vec4<f32>(0.0);
    var white = 0.0;
    var distance = NOWHERE;
    if visible.x == 0u {
        light.a = 1.0;
        if face.part == PART_SKY || face.whole != 0u {
            light = vec4<f32>(textureSampleLevel(sky_map, linear, sky_map_place(way), sky_map_level(sky_map, 0.4)).rgb, 1.0);
        }
    } else {
        let h = hit_at(visible, ndc);
        let mirrored = select(1.0, -1.0, (instances[h.instance].flags & INSTANCE_MIRRORED) != 0u);
        let front = cross(h.world[1] - h.world[0], h.world[2] - h.world[0]) * mirrored;
        let material = material_of(h.instance, h.material_slot);
        distance = length(h.world * h.lambda.value);
        if dot(front, way) > 0.0 && (materials[material].flags & MATERIAL_TWO_SIDED) == 0u {
            distance = -distance;
        } else {
            light = vec4<f32>(textureLoad(hdr, id.xy, 0).rgb, 0.0);
            // Metal only mirrors, and what it mirrors is no light that goes to and fro in a room.
            let roots = textureLoad(gb_color, id.xy, 0);
            white = dot(roots.rgb * roots.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * (1.0 - roots.a);
        }
    }
    if face.part == 0u {
        let pixel = face.number * SIDE * SIDE + id.y * SIDE + id.x;
        faces[pixel] = distance;
        var pane = NOWHERE;
        if textureDimensions(panes).x == SIDE {
            let z = textureLoad(panes, id.xy, 0);
            let there = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
            if z > 0.0 { pane = length(there.xyz / there.w); }
        }
        faces[PANES + pixel] = pane;
    }
    lights[local] = light * solid;
    ways[local] = vec4<f32>(way, white) * solid;
    workgroupBarrier();
    if local >= 4u { return; }
    var sum = vec4<f32>(0.0);
    var along = vec4<f32>(0.0);
    let corner = vec2<u32>(local & 1u, local >> 1u) * 4u;
    for (var i = 0u; i < 16u; i++) {
        let at = corner + vec2<u32>(i & 3u, i >> 2u);
        sum += lights[at.y * 8u + at.x];
        along += ways[at.y * 8u + at.x];
    }
    // The mean light of a block.
    sum /= max(length(along.xyz), 1.0e-9);
    let block = group.xy * 2u + vec2<u32>(local & 1u, local >> 1u);
    let number = face.number * 256u + block.y * 16u + block.x;
    if face.part != 0u {
        let more = MORE + (face.part - 1u) * 4608u + number * 3u;
        for (var i = 0u; i < 3u; i++) { faces[more + i] = sum[i]; }
        return;
    }
    let to = BLOCKS + number * 8u;
    for (var i = 0u; i < 4u; i++) {
        faces[to + i] = sum[i];
        faces[to + 4u + i] = along[i];
    }
}
