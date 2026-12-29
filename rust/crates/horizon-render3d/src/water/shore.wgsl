// shore.wgsl (water): the wet ground at a river. Goes after common.wgsl, waves.wgsl and river.wgsl. It makes what is lit already darker,
// stones and plants as well as ground, before the water lies over it, so nothing that lights a surface has to know of rivers.
//
// Each piece of a river is a box around its water and its banks, of which only the far sides are drawn. So each pixel in it comes by
// once, also with the eye in the box.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(4) var depth: texture_depth_2d;

/// Metres beside the water and above it that may be wet, at most.
const BESIDE = 0.9;
const OVER = 0.45;
/// What is left of the light of something that is soaked. Water in its pores keeps light in, and blue comes back most.
const SOAKED = vec3<f32>(0.52, 0.54, 0.57);
/// Metres under water from which on the ground gets lighter again, and from which on it is as `water.wgsl` has it.
const SUNK = vec2<f32>(0.05, 0.6);
/// Metres to the eye from which on it gets less, and to which there is any. Fog has laid itself over the ground by then.
const SHORE_SEEN = vec2<f32>(50.0, 140.0);

struct Boxed { @builtin(position) at: vec4<f32>, @location(0) @interpolate(flat) number: u32, @location(1) @interpolate(flat) piece: u32 }

/// Corners of the six sides, each turned to the outside: 1 to the right, 2 up, 4 back to the cut where the piece begins.
const SIDES = array<u32, 36>(
    1u, 3u, 7u, 1u, 7u, 5u, 0u, 4u, 6u, 0u, 6u, 2u, 2u, 6u, 7u, 2u, 7u, 3u,
    0u, 1u, 5u, 0u, 5u, 4u, 4u, 5u, 7u, 4u, 7u, 6u, 0u, 2u, 3u, 0u, 3u, 1u,
);

@vertex
fn vs_shore(@builtin(vertex_index) index: u32, @builtin(instance_index) number: u32) -> Boxed {
    let w = waters.all[number];
    var sides = SIDES;
    let corner = sides[index % 36u];
    let piece = index / 36u;
    let cut = river_cuts[w.first + piece + select(1u, 0u, (corner & 4u) != 0u)];
    let aside = select(-1.0, 1.0, (corner & 1u) != 0u) * (cut.half + BESIDE);
    let up = select(-w.depth, OVER, (corner & 2u) != 0u);
    let place = w.place + cut.middle + vec3<f32>(-cut.along.y * aside, up, cut.along.x * aside);
    return Boxed(view.view_proj * vec4<f32>(place, 1.0), number, piece);
}

@fragment
fn fs_shore(in: Boxed) -> @location(0) vec4<f32> {
    let found = textureLoad(depth, vec2<u32>(in.at.xy), 0);
    if found <= 0.0 { discard; }
    let clip = vec2<f32>(in.at.x * view.viewport.z, in.at.y * view.viewport.w) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let there = view.inv_view_proj * vec4<f32>(clip, found, 1.0);
    let p = there.xyz / there.w;
    let far = length(p);
    let w = waters.all[in.number];
    let a = river_cuts[w.first + in.piece];
    let b = river_cuts[w.first + in.piece + 1u];
    let q = p - w.place;
    // The boxes of two pieces overlap in a bend, and a place belongs to the one between whose cuts it lies.
    let past = dot(q - a.middle, normalize(vec3<f32>(a.along.x, a.slope, a.along.y)));
    let left = dot(b.middle - q, normalize(vec3<f32>(b.along.x, b.slope, b.along.y)));
    if past < 0.0 || left <= 0.0 || far >= SHORE_SEEN.y { discard; }
    let part = past / max(past + left, 1.0e-4);
    let away = q - mix(a.middle, b.middle, part);
    let along = normalize(mix(a.along, b.along, part));
    let slope = mix(a.slope, b.slope, part);
    let aside = dot(away.xz, vec2<f32>(-along.y, along.x));
    let beside = max(abs(aside) - mix(a.half, b.half, part), 0.0);
    // Straight up from the surface, which goes down itself.
    let above = dot(away, normalize(vec3<f32>(-along.x * slope, 1.0, -along.y * slope)));
    if beside > BESIDE || above > OVER { discard; }
    // Fast and white water washes further up, here more and there less.
    let fast = min(abs(mix(a.speed, b.speed, part)), 4.0);
    let eddies = textureSampleLevel(wave_tables, around_and_around, vec2<f32>(mix(a.gone, b.gone, part) * 0.6, aside) / 1.7, w.table, 0.0).y / max(w.highest, 1.0e-3);
    let white = mix(a.white, b.white, part);
    // A calm brook leaves an even edge, and only one that breaks washes up the bank in tongues.
    let tongues = select(mix(0.15, 0.8, smoothstep(0.05, 0.5, white)), 0.8, (view.flags & VIEW_LANDSCAPE_SKY) != 0u);
    let reach = min((0.07 + 0.05 * fast + 0.12 * white) * (1.0 + tongues * clamp(eddies, -0.8, 0.8)), OVER);
    let wet = 1.0 - smoothstep(0.35 * reach, reach, max(above, 0.0) + 0.3 * beside);
    // Deep down it is the water that takes the light, and the bed of a lake into which it flows goes on as that of the river.
    let sunk = (1.0 - smoothstep(SUNK.x, SUNK.y, -above)) * mix(a.own, b.own, part);
    // Where it rains all the ground is wet, and has been made darker for that.
    let share = wet * sunk * (1.0 - view.weather.wetness) * mix(a.shown, b.shown, part) * (1.0 - smoothstep(SHORE_SEEN.x, SHORE_SEEN.y, far));
    if share <= 0.004 { discard; }
    return vec4<f32>(mix(vec3<f32>(1.0), SOAKED, share), 1.0);
}
