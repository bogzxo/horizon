// trace.wgsl (reflections): follows a ray over the screen until it meets what the depth image shows. The ray goes from
// cell to cell of a pyramid that keeps the nearest depth, so it crosses open space in a few steps and can't jump over
// anything thin. Depth is linear along a line on the screen, so the steps are exact.
//
// Goes after common.wgsl. Whoever includes it declares `view`, `depth` (texture_depth_2d) and `near_depth`
// (texture_2d<f32>), the pyramid of near.wgsl. Without a pyramid that is a single texel, and then nothing is found.
const TRACE_STEPS = 72u;
/// How thick things are taken to be, in metres and as a share of their distance. A ray that passes further behind one
/// goes on, as nobody knows what is there.
const THICK = 0.08;
const THICK_FAR = 0.02;
const TRACE_FAR = 1000.0;

struct Found {
    pixel: vec2<f32>,                 // where it ends
    way: f32,                         // metres from its start
    share: f32,                       // how much of it is known, 0 for a ray that found nothing
    /// How sure it is that there is something at its end at all, if only what hides it, which `pixel` shows then. 0 for a ray
    /// that went off into the open or left the screen.
    hidden: f32,
}

/// Level 0 is the depth image. A pixel is in cell `pixel >> level`.
fn near_at(cell: vec2<i32>, level: i32) -> f32 {
    if level == 0 { return textureLoad(depth, cell, 0); }
    return textureLoad(near_depth, cell, level - 1).x;
}
fn metres_of(z: f32) -> f32 {
    if (view.flags & VIEW_ORTHO) != 0u { return (1.0 - z) * 10000.0; }
    return view.near / max(z, 1.0e-9);
}

/// `start` is relative to the camera, and `way` has the length 1.
fn trace(start: vec3<f32>, way: vec3<f32>) -> Found { return trace_within(start, way, TRACE_STEPS); }

/// The same with another number of steps. A ray that hasn't met anything after them counts as one that finds nothing.
fn trace_within(start: vec3<f32>, way: vec3<f32>, steps: u32) -> Found {
    var nothing = Found(vec2<f32>(0.0), 0.0, 0.0, 0.0);
    if all(textureDimensions(near_depth) == vec2<u32>(1u)) { return nothing; }
    let a = view.view_proj * vec4<f32>(start, 1.0);
    let b = view.view_proj * vec4<f32>(way, 0.0);
    var reach = TRACE_FAR;
    // A ray towards the camera ends in front of it.
    if b.w < 0.0 { reach = min(reach, (a.w - view.near * 1.5) / -b.w); }
    if a.w <= 0.0 || reach <= 0.0 { return nothing; }
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let back = dot(way, normalize(select(-start, along, (view.flags & VIEW_ORTHO) != 0u)));
    if back >= 0.8 { return nothing; }
    let e = a + b * reach;
    let size = view.viewport.xy;
    let origin = vec3<f32>((a.xy / a.w * vec2<f32>(0.5, -0.5) + 0.5) * size, a.z / a.w);
    let to = vec3<f32>((e.xy / e.w * vec2<f32>(0.5, -0.5) + 0.5) * size, e.z / e.w);
    var d = to - origin;
    let longest = max(abs(d.x), abs(d.y));
    if longest < 2.0 { return nothing; }
    let least = vec3<f32>(1.0e-5, 1.0e-5, 1.0e-12);
    d = select(d, least, abs(d) < least);
    let ahead = vec2<f32>(d.xy > vec2<f32>(0.0));
    let nudge = select(vec2<f32>(-0.01), vec2<f32>(0.01), d.xy > vec2<f32>(0.0));
    // The part of the line that is on the screen.
    let leaves = (ahead * size - origin.xy) / d.xy;
    let end = min(min(leaves.x, leaves.y), 1.0);
    let top = i32(textureNumLevels(near_depth));
    // The pixel it starts on, and the one after it, are the surface itself.
    var t = 2.0 / longest;
    var level = 1;
    for (var i = 0u; i < TRACE_STEPS; i++) {
        if t >= end || i >= steps { return nothing; }
        let here = origin + d * t;
        let cells = f32(1u << u32(level));
        let cell = floor((here.xy + nudge) / cells);
        let edge = ((cell + ahead) * cells - origin.xy) / d.xy;
        let out = max(min(edge.x, edge.y), t);
        let there = near_at(vec2<i32>(cell), level);
        let z_out = origin.z + d.z * out;
        if min(here.z, z_out) > there {
            nothing.hidden = 0.0;
            t = out + 0.01 / longest;
            level = min(level + 1, top);
            continue;
        }
        if level > 0 {
            // On to the depth of the cell, if it only gets there inside.
            if here.z > there && d.z < 0.0 { t = max(t, min((there - origin.z) / d.z, out)); }
            level -= 1;
            continue;
        }
        let distance = metres_of(there);
        // How far behind it the ray already is, as a share of how thick it is taken to be. 0 for one that comes from in front.
        let behind_it = select((metres_of(here.z) - distance) / (THICK + THICK_FAR * distance), 0.0, here.z > there);
        if behind_it < 1.0 {
            let at = origin.xy + d.xy * clamp((there - origin.z) / d.z, t, out);
            let hit = view.inv_view_proj * vec4<f32>((at / size - 0.5) * vec2<f32>(2.0, -2.0), max(there, 1.0e-9), 1.0);
            // Beside the edge of the screen it fades out, so that nothing pops in.
            let border = min(at, size - at) / size;
            // So does what comes back towards the eye: the screen shows the other side of the things on that way.
            // And what passes just behind the edge of something, or its mirror image would be torn there.
            let share = smoothstep(0.0, 0.1, min(border.x, border.y)) * (1.0 - smoothstep(0.3, 0.8, back)) * (1.0 - smoothstep(0.2, 1.0, behind_it));
            return Found(at, length(hit.xyz / hit.w - start), share, smoothstep(0.0, 0.1, min(border.x, border.y)));
        }
        if nothing.hidden == 0.0 {
            // Here it goes behind something. A little further in, as an edge has light of both sides in it.
            nothing.pixel = clamp(here.xy + d.xy * (3.0 / longest), vec2<f32>(0.5), size - 0.5);
            let border = min(nothing.pixel, size - nothing.pixel) / size;
            nothing.hidden = max(smoothstep(0.0, 0.1, min(border.x, border.y)), 1.0e-3);
        }
        t = out + 0.01 / longest;
        level = 1;
    }
    return nothing;
}
/// Pixels over which a lobe of this roughness spreads what lies `way` metres from the surface, at `distance` from the eye.
fn lobe_pixels(roughness: f32, way: f32, distance: f32) -> f32 {
    let per_metre = 0.5 * view.viewport.y * length(vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y));
    return roughness * roughness * way * per_metre / select(max(distance, 0.01), 1.0, (view.flags & VIEW_ORTHO) != 0u);
}
