// near.wgsl: small things close to a surface that keep the light of a lamp from it. Goes in front of shadow_bits.wgsl or one_read.wgsl.
/// In which sixteenth of a step each pixel of a tile looks, so that neighbours look at places in between.
const CLOSE_TURNS = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

/// Metres. The way that is looked along is never longer, and things are taken to be this thick along the line of sight. If
/// they had no end, whatever stands in front of the way would darken what is far behind it.
const CLOSE_REACH = 0.05;
const CLOSE_THICKNESS = 0.015;
/// Whether something near a point keeps a lamp from it. A shadow map is asked some way above the surface and misses what lies
/// below that, like the cutlery on a table, which its texels are too large for anyway. So this follows the light through the
/// depth of the picture for as far as the map has missed. `lift` is how far above the surface that was asked, and `finest` the size
/// of a pixel there as shadows take it. With `fewer` it looks at fewer places where the way is only a few pixels long.
fn is_covered(position: vec3<f32>, normal: vec3<f32>, along: vec3<f32>, lift: f32, finest: f32, place: u32,
    fewer: bool) -> bool {
    let reach = min(lift / max(-dot(normal, along), 0.15), CLOSE_REACH);
    let clip_here = view.view_proj * vec4<f32>(position, 1.0);
    // Faces of probes and cubes ask for finer shadows than their pixels are, and what stands between two of those is not known.
    let across = vec3<f32>(view.view_proj[0].x, view.view_proj[1].x, view.view_proj[2].x);
    let pixel = max(finest, 2.0 * clip_here.w / (length(across) * view.viewport.x));
    // Nobody sees that.
    if reach < 3.0 * pixel { return false; }
    var turns = CLOSE_TURNS;
    let start = position + normal * (0.5 * pixel);
    let clip_start = view.view_proj * vec4<f32>(start, 1.0);
    let clip_way = view.view_proj * vec4<f32>(-along * reach, 0.0);
    var looks = 8u;
    // Far away the way is only a few pixels long, and more looks would see the same ones again.
    if fewer { looks = u32(clamp(reach / (2.0 * pixel), 3.0, 8.0)); }
    for (var i = 0u; i < looks; i++) {
        let part = (f32(i) + (turns[place] + 0.5) / 16.0) / f32(looks);
        let clip = clip_start + clip_way * part;
        if clip.w <= 0.0 || any(abs(clip.xy) >= vec2<f32>(clip.w)) { break; }
        let ndc = clip.xy / clip.w;
        let nearest = textureLoad(depth, vec2<u32>((ndc * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy), 0);
        if nearest * clip.w <= clip.z { continue; }
        let front = view.inv_view_proj * vec4<f32>(ndc, nearest, 1.0);
        let behind = distance(front.xyz / front.w, start - along * (reach * part));
        if behind > 0.5 * pixel && behind < CLOSE_THICKNESS { return true; }
    }
    return false;
}
