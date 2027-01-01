// fog.wgsl: volumetric fog (plan section 7.5). Put it after common.wgsl, types.wgsl, the sky's light.wgsl, shadow.wgsl,
// froxels.wgsl, gi.wgsl and fog_look.wgsl.
//
// cs_fog_light finds the light that the air sends to the camera at as many places as the volume has texels, one new place in each froxel a frame,
// and mixes it with what the frames before found. cs_fog_sum adds it up away from the camera. fs_fog lays it over the
// image. Each slice stores its own extinction, including the contribution from local regions.
struct FogRegion {
    centre: vec3<f32>, density: f32,
    turns: vec4<f32>,
    inverse_size: vec3<f32>, flags: u32,
    color: vec3<f32>, edge: f32,
}
struct FogView {                      // 2736 bytes, uniform
    before: mat4x4<f32>,              // last frame's camera-relative world -> view
    moved: vec3<f32>, fresh: f32,     // metres the camera went since; this frame's share in what is kept
    jitter: vec3<f32>, gi: u32,       // within a froxel, from -0.5 to 0.5; GI_*
    tan_before: vec2<f32>,
    skips: u32, shafts: f32,
    tiles: array<vec4<u32>, 36>,
    regions: array<FogRegion, 32>,
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(3) var<uniform> fog: FogView;
@group(0) @binding(4) var<uniform> sky_light: SkyLight;
@group(0) @binding(5) var linear: sampler;
@group(0) @binding(6) var fog_map: texture_3d<f32>;                  // what the pass reads: light kept, light found, or the sum
@group(0) @binding(7) var fog_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(8) var depth: texture_depth_2d;
@group(0) @binding(9) var farthest: texture_2d<f32>;                 // of this frame, see hzb.wgsl
@group(0) @binding(10) var cover_map: texture_2d<f32>;
@group(2) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(2) @binding(1) var<storage, read> light_masks: array<u32>;

const TRIAL_AUTO_MIST = 0u;
const TRIAL_SUN_SHAFTS = 1.0;
const FOG_LONGEST = 32000.0;
/// How far up the sky the fog of the horizon runs out, as a sine. The fog near the ground is a thin layer. Along the horizon it is
/// closed even where little of it lies, and one degree higher hardly any is left, which was a hard edge right across the sky.
const FOG_HORIZON_FADE = 0.045;
const GI_OFF = 0u;
const SUN_SHADOWS = 4u;
/// Slices that are lit behind the farthest one that a pixel reads, so that the next frames find something there.
const SPARE = 2.0;

/// The share of light that turns by an angle, a steradian (Henyey and Greenstein 1941).
fn fog_lobe(cosine: f32, g: f32) -> f32 {
    let d = max(1.0 + g * g - 2.0 * g * cosine, 1.0e-4);
    return (1.0 - g * g) / (12.566371 * d * sqrt(d));
}

fn fog_turned(cosine: f32) -> f32 {
    return fog_lobe(cosine, clamp(environment.fog_anisotropy, -0.95, 0.95));
}

// The nearest downhill escape sets how much cold air can collect here.
// Use the low points around each vertex so the estimate is continuous at
// a cell boundary. An unpublished neighbour is not a drain.
fn cold_air(at: u32, y: f32) -> f32 {
    let nearby = vec4<f32>(bitcast<f32>(shadow_table[at - 4u]), bitcast<f32>(shadow_table[at + 4u]),
        bitcast<f32>(shadow_table[at - 768u]), bitcast<f32>(shadow_table[at + 768u]));
    let drop = select(vec4<f32>(0.0), vec4<f32>(y) - nearby, nearby > vec4<f32>(-500000.0));
    return 1.0 - smoothstep(6.0, 36.0, max(max(drop.x, drop.y), max(drop.z, drop.w)));
}

// The distant shadow grid keeps an unswept plane at its finest spacing.
// Interpolate only populated cells. An absent neighbour must not open a valley.
fn valley_density(p: vec3<f32>, sun: f32) -> f32 {
    let base = shadow_views[9].light;
    if base == 0u || (view.flags & VIEW_STREAMED_AIR) == 0u { return 0.0; }
    let centre = vec2<f32>(bitcast<f32>(shadow_table[base]), bitcast<f32>(shadow_table[base + 1u]));
    let world = view.camera_pos + p;
    let delta = ((view.camera_pos.xz - centre) + p.xz) / 32.0;
    let edge = max(abs(delta.x), abs(delta.y));
    if edge >= 91.0 { return 0.0; }
    let grid = vec2<u32>(delta + 96.0);
    let at = base + shadow_table[base + 2u] + grid.y * 192u + grid.x;
    let f = fract(delta);
    let h = vec4<f32>(bitcast<f32>(shadow_table[at]), bitcast<f32>(shadow_table[at + 1u]),
        bitcast<f32>(shadow_table[at + 192u]), bitcast<f32>(shadow_table[at + 193u]));
    let valid = h > vec4<f32>(-500000.0);
    let w = select(vec4<f32>(0.0), vec4<f32>(1.0 - f.x, f.x, 1.0 - f.x, f.x) *
        vec4<f32>(1.0 - f.y, 1.0 - f.y, f.y, f.y), valid);
    let total = dot(w, vec4<f32>(1.0));
    if total < 0.01 { return 0.0; }
    let above = world.y - dot(h, w) / total;
    let wet = clamp(max(view.weather.wetness, view.weather.rain), 0.0, 1.0);
    let depth = mix(24.0, 40.0, wet);
    if above >= depth { return 0.0; }
    let elevation = -environment.sun_direction.y;
    let low = (1.0 - smoothstep(0.13, 0.70, elevation)) * smoothstep(-0.10, 0.08, elevation);
    if wet + low <= 0.0 { return 0.0; }
    let pool = dot(w, vec4<f32>(cold_air(at, h.x), cold_air(at + 1u, h.y),
        cold_air(at + 192u, h.z), cold_air(at + 193u, h.w)));
    let room = 1.0 - smoothstep(80.0, 91.0, edge);
    let moving = (world.xz - view.clouds.from_wind * view.wind.about.z * view.weather.seconds * 0.25) / 80.0;
    let drift = 0.6 + 0.8 * cloud_noise(moving, 3u).x;
    let layer = 1.0 - smoothstep(0.0, depth, above);
    let sheltered = mix(pool, total, 0.25 * wet);
    return sheltered * room * layer * drift * (0.0016 * low + 0.0012 * wet) * (1.0 - 0.45 * sun * (1.0 - low));
}

// RGB is scattering per metre and alpha extinction per metre. Boxes and
// ellipsoids share a unit boundary in the rotated local frame.
fn medium_at(p: vec3<f32>, bits_in: u32, sun: f32, outside: f32) -> vec4<f32> {
    let above = max(view.camera_pos.y + p.y - environment.fog_height, 0.0);
    let uniform_density = outside * environment.fog_density * exp(-max(environment.fog_falloff, 0.0) * above);
    // Water, low ground and the ambient weather describe the same air.
    // Keep its densest estimate. Independent plumes still add scattering.
    var mist = 0.0;
    if TRIAL_AUTO_MIST != 0u { mist = outside * valley_density(p, sun); }
    var result = vec4<f32>(uniform_density * environment.fog_color, uniform_density);
    var bits = bits_in;
    while bits != 0u {
        let v = fog.regions[firstTrailingBit(bits)];
        bits &= bits - 1u;
        let d = p - v.centre;
        let t = 2.0 * cross(v.turns.xyz, d);
        let q = abs((d + v.turns.w * t + cross(v.turns.xyz, t)) * v.inverse_size);
        let r = select(max(q.x, max(q.y, q.z)), length(q), (v.flags & 1u) != 0u);
        let amount = v.density * smoothstep(0.0, v.edge, 1.0 - r);
        if (v.flags & 2u) != 0u {
            mist = max(mist, amount);
        } else {
            result += vec4<f32>(v.color, 1.0) * amount;
        }
    }
    return result + vec4<f32>(0.83, 0.92, 1.0, 1.0) * max(mist - uniform_density, 0.0);
}

/// The light that full fog at a point would send to the camera.
fn fog_light(p: vec3<f32>, primary: vec3<f32>, opposite: vec3<f32>, pair: f32, wide: f32, xy: vec2<f32>) -> vec4<f32> {
    // Integrate exterior haze along the ray. An eye under a roof still
    // sees the air out in the street through a door or a glass surface.
    // Keep authored fog volumes and smoke independent of the weather.
    let tile = min(vec2<u32>(xy * vec2<f32>(16.0, 9.0)), vec2<u32>(15u, 8u));
    let bits_here = fog.tiles[tile.y * 4u + (tile.x >> 2u)][tile.x & 3u];
    let outside = open_from(p + view.camera_pos, 0.0, NO_WATER);
    if outside <= 0.0 && bits_here == 0u { return vec4<f32>(0.0); }
    var sunshine = 0.0;
    let along = p / max(length(p), 1.0e-4);
    let onward = select(-along, -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z), (view.flags & VIEW_ORTHO) != 0u);
    // From everywhere: the mean light a surface would get, over pi.
    var sum = environment.ambient;
    if fog.gi != GI_OFF {
        var around = vec3<f32>(0.0);
        var rest = 1.0;
        let outside = max(sky_light.sh[0].rgb, vec3<f32>(0.0)) + probe_volumes.ambient;
        for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {
            let share = volume_share(probe_volumes.volumes[i], p) * rest;
            if share <= 0.0 { continue; }
            around += volume_air(probe_volumes.volumes[i], p, vec4<f32>(outside, 0.0)).rgb * share;
            rest -= share;
        }
        around += outside * rest;
        // Without probes the ambient stands for the light that comes back from surfaces.
        sum = around / 3.14159265 * environment.gi_intensity + select(vec3<f32>(0.0), environment.ambient, probe_volumes.count == 0u);
    }
    if any(sky_light.sun > vec3<f32>(0.0)) {
        // Pages are only drawn for the surfaces that are seen, at levels that fit their distance. Those are the level for this
        // place or a coarser one, and the search goes that way until one answers.
        let up = -environment.sun_direction;
        let toward = dot(environment.sun_direction, onward);
        let far = smoothstep(205.0, 260.0, length(p));
        var lit = 1.0;
        if (environment.flags & SUN_SHADOWS) != 0u && far < 1.0 {
            var open = select(0.0, 1.0, sun_lit(primary, up));
            var second = pair;
            if TRIAL_SUN_SHAFTS != 0.0 && (view.flags & VIEW_FINE_AIR) != 0u {
                second = max(second, smoothstep(0.6, 0.85, toward));
            }
            if second > 0.0 {
                let paired = select(0.0, 1.0, sun_lit(opposite, up));
                open = mix(open, paired, 0.5 * second);
            }
            lit = distant_sun(open, p, view.camera_pos, 1.0, up.y);
        }
        // A crown shades the air beneath it as well as the ground.
        // The last slices stand for the kilometres beyond the volume.
        // There use the weather's mean sunlight, otherwise a nearby
        // tree could cast a shaft all the way to the horizon.
        // Low sun passes through more air before reaching a clearing.
        // Skylight still reaches shaded mist through the open horizon.
        let low_sun = select(0.0, smoothstep(0.04, 0.25, up.y) * (1.0 - smoothstep(0.44, 0.65, up.y)),
            (view.flags & VIEW_STREAMED_AIR) != 0u);
        // The sky irradiance is measured in the open. Beneath a canopy
        // it overstates the light in the shaded air closest to the eye.
        // Let the view open gradually into the lit banks of low mist.
        let reach = length(p);
        let shaded = mix(0.10, 0.004 + 0.096 * smoothstep(12.0, 80.0, reach), low_sun);
        // Optical depth across the first 200 m of a height layer. In
        // thin air keep the clear-sky response. In thicker mist some
        // skylight scatters back into shade beyond the near field.
        let optical_depth = 200.0 * environment.fog_density;
        let haze = smoothstep(0.1, 0.4, optical_depth);
        let diffuse = smoothstep(0.2, 0.7, optical_depth);
        let return_light = mix(shaded, 0.235, diffuse * smoothstep(12.0, 30.0, reach) * low_sun);
        sum *= mix(return_light, 1.0, max(far, lit));
        var direct = 0.0;
        if lit > 0.0 && far < 1.0 { direct = lit * sun_past_clouds(p, up); }
        let forward = smoothstep(0.2, 1.0, toward);
        let broad = fog_turned(toward);
        var phase = broad;
        if TRIAL_SUN_SHAFTS != 0.0 && far < 1.0 && direct > 0.0 {
            // Give some of the light a narrower scattering angle in
            // damp, low air. The two lobes each integrate to one.
            // Never extend the narrow lobe into the distant average.
            let damp = mix(0.15, 0.27, clamp(view.weather.wetness, 0.0, 1.0));
            let share = damp * smoothstep(0.0, 0.45, environment.fog_anisotropy);
            phase = mix(phase, fog_lobe(toward, 0.87), share);
        }
        var horizon = 1.0;
        let base = shadow_views[9].light;
        if far > 0.0 && base != 0u && (view.flags & VIEW_STREAMED_AIR) != 0u {
            let centre = vec2<f32>(bitcast<f32>(shadow_table[base]), bitcast<f32>(shadow_table[base + 1u]));
            let delta = view.camera_pos.xz - centre + p.xz;
            let metres = max(abs(delta.x), abs(delta.y));
            let height = view.camera_pos.y + p.y;
            horizon = mix(swept_sun(base, delta, height, 0u), swept_sun(base, delta, height, 1u),
                smoothstep(2500.0, 2944.0, metres));
        }
        if far > 0.0 { direct = mix(direct, horizon * sun_past_clouds(p, up), far); }
        sunshine = direct;
        let warm = forward * forward * direct;
        let air = mix(vec3<f32>(0.75, 0.87, 1.0), vec3<f32>(1.08, 1.0, 0.93), warm);
        let sun_color = mix(vec3<f32>(1.0, 0.79, 0.53), vec3<f32>(0.93, 0.81, 0.69), haze);
        let beam = mix(vec3<f32>(1.0), sun_color, low_sun);
        let skylight = mix(1.0, smoothstep(mix(9.0, 12.0, haze), 28.0, reach), low_sun);
        sum = sum * air * skylight + fog.shafts * direct * mix(phase, broad, far) * sky_light.sun * beam;
    }
    let words = (froxel.light_count + 31u) / 32u;
    if words != 0u {
        let first = froxel_of(p) * 32u;
        for (var word = 0u; word < words; word++) {
            var bits = light_masks[first + word];
            while bits != 0u {
                let i = word * 32u + firstTrailingBit(bits);
                bits &= bits - 1u;
                let to_light = lights[i].position - p;
                let far = max(length(to_light), 1.0e-4);
                let part = arriving(lights[i], to_light);
                if part <= 0.0 || !local_lit(i, p, to_light / far) { continue; }
                // Within the froxel that holds the lamp the inverse square has no end.
                let near = min(far * far / (wide * wide), 1.0);
                sum += lights[i].color * part * near * fog_turned(dot(-to_light / far, onward));
            }
        }
    }
    let media = medium_at(p, bits_here, sunshine, outside);
    return vec4<f32>(sum * (media.rgb / max(media.a, 1.0e-8)), min(media.a * 1000.0, FOG_BRIGHTEST));
}

/// The last slice of a column that a pixel reads. A pixel mixes the four columns around it, so it goes by the farthest surface up to
/// half a froxel beside the column, and two pixels more for the jitter and the edge that froxels have around the image.
fn last_slice(column: vec2<u32>, size: vec3<f32>) -> f32 {
    let most = view.viewport.xy - 1.0;
    let low = clamp((vec2<f32>(column) - 0.5) / size.xy * view.viewport.xy - 2.0, vec2<f32>(0.0), most);
    let high = clamp((vec2<f32>(column) + 1.5) / size.xy * view.viewport.xy + 2.0, vec2<f32>(0.0), most);
    // The level whose texels are as wide as all of that, so that it lies in two of them each way at the most.
    let wide = max(max(high.x - low.x, high.y - low.y), 2.0);
    let level = min(u32(ceil(log2(wide) + 0.01)) - 1u, view.hzb_mips - 1u);
    let a = vec2<u32>(low) >> vec2<u32>(level + 1u);
    let b = vec2<u32>(high) >> vec2<u32>(level + 1u);
    let above = min(textureLoad(farthest, a, level).x, textureLoad(farthest, vec2<u32>(b.x, a.y), level).x);
    let far = min(above, min(textureLoad(farthest, vec2<u32>(a.x, b.y), level).x, textureLoad(farthest, b, level).x));
    // The sky.
    if far <= 0.0 { return size.z; }
    let at = view.inv_view_proj * vec4<f32>(0.0, 0.0, far, 1.0);
    return fog_slice(-(froxel.view * vec4<f32>(at.xyz / at.w, 1.0)).z) * size.z;
}

const TRIAL_FOG_COLUMNS = 0u;
var<workgroup> last_visible: array<f32, 16>;

@compute @workgroup_size(4, 4, 4)
fn cs_fog_light(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let texels = textureDimensions(fog_out);
    let size = vec3<f32>(texels);
    let skips = fog.skips != 0u;
    var last = size.z;
    if skips && TRIAL_FOG_COLUMNS != 0u {
        // The four depths of a column have the same footprint in the depth pyramid.
        if index < 16u && all(id.xy < texels.xy) { last_visible[index] = last_slice(id.xy, size); }
        workgroupBarrier();
        last = last_visible[index % 16u];
    }
    if any(id >= texels) { return; }
    if skips && TRIAL_FOG_COLUMNS == 0u { last = last_slice(id.xy, size); }
    if skips && f32(id.z) > last + SPARE {
        textureStore(fog_out, id, vec4<f32>(0.0));
        return;
    }
    let middle = (vec3<f32>(id) + 0.5) / size;
    let old = fog_place(fog.before, fog.tan_before, fog_point(middle) + fog.moved);
    var known = vec3<f32>(0.0);
    var previous_density = 0.0;
    var fresh = 1.0;
    if fog.fresh < 1.0 && all(old >= vec3<f32>(0.0)) && all(old <= vec3<f32>(1.0)) {
        let held = textureSampleLevel(fog_map, linear, old, 0.0);
        known = held.rgb;
        fresh = fog.fresh;
        // A turn moves even a stationary eye across a light shaft.
        let travel = length((middle.xy - old.xy) * size.xy);
        fresh = max(fresh, smoothstep(0.5, 5.0, travel));
        previous_density = held.a;
        if held.a <= 0.0 { fresh = 1.0; }
    }
    // As history becomes unreliable, move the jittered sample continuously
    // towards the centre. A newly exposed cell then has no temporal wobble.
    let moving = smoothstep(0.10, 0.85, fresh);
    let offset = fog.jitter * (1.0 - moving) / size;
    let p = fog_point(middle + offset);
    let wide = 0.5 * distance(fog_point(vec3<f32>(middle.xy, f32(id.z) / size.z)), fog_point(vec3<f32>(middle.xy, f32(id.z + 1u) / size.z)));
    // Only sunlight needs the extra visibility sample across a near shaft.
    // Reuse the density, GI and clustered lamp traversal even on a fast turn.
    let pair = moving * (1.0 - smoothstep(32.0, 40.0, length(p)));
    var primary = p;
    var opposite = p;
    if pair > 0.0 || (TRIAL_SUN_SHAFTS != 0.0 && (view.flags & VIEW_FINE_AIR) != 0u) {
        let quarter = vec3<f32>(0.0, 0.0, 0.25 / size.z);
        let other = vec3<f32>(-offset.xy, offset.z - select(-0.5, 0.5, offset.z >= 0.0) / size.z);
        primary = fog_point(middle + mix(offset, -quarter, pair));
        opposite = fog_point(middle + mix(other, quarter, pair));
    }
    let current = fog_light(p, primary, opposite, pair, max(wide, 0.05), middle.xy + offset.xy);
    if TRIAL_SUN_SHAFTS != 0.0 && (view.flags & VIEW_STREAMED_AIR) != 0u && fresh < 1.0 {
        // Reprojection drags a shaft across a newly occluded branch at
        // speed. Give the current observation more weight as the camera
        // crosses a larger fraction of a slice, retaining the static mean.
        let crossed = length(fog.moved) / max(2.0 * wide, 0.1);
        fresh = max(fresh, 0.35 * smoothstep(0.10, 1.0, crossed));
    }
    // Leave three stops for forward scatter before integrating into f16.
    let scaled = current.rgb * 0.125;
    let light = scaled * min(1.0, FOG_BRIGHTEST / max(1.0, max(scaled.x, max(scaled.y, scaled.z))));
    let drift = abs(previous_density - current.a) / max(max(previous_density, current.a), 1.0e-5);
    fresh = max(fresh, smoothstep(0.25, 0.9, drift));
    let density = mix(previous_density, current.a, fresh);
    let weight = fresh * current.a / max(density, 1.0e-8);
    textureStore(fog_out, id, vec4<f32>(mix(known, light, weight), density));
}

@compute @workgroup_size(8, 8)
fn cs_fog_sum(@builtin(global_invocation_id) id: vec3<u32>) {
    let texels = textureDimensions(fog_out);
    if any(id.xy >= texels.xy) { return; }
    let size = vec3<f32>(texels);
    let across = (vec2<f32>(id.xy) + 0.5) / size.xy;
    var from_here = fog_point(vec3<f32>(across, 0.0));
    var sum = vec3<f32>(0.0);
    var left = 1.0;
    for (var slice = 0u; slice < texels.z; slice++) {
        let there = fog_point(vec3<f32>(across, f32(slice + 1u) / size.z));
        let found = textureLoad(fog_map, vec3<u32>(id.xy, slice), 0);
        let lost = 1.0 - exp(-found.a * 0.001 * distance(from_here, there));
        let light = found.rgb * 8.0;
        sum += light * lost * left;
        left *= 1.0 - lost;
        textureStore(fog_out, vec3<u32>(id.xy, slice), vec4<f32>(min(sum, vec3<f32>(FOG_BRIGHTEST)), 1.0 - left));
        from_here = there;
    }
}

@vertex
fn vs_fog(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

/// The opacity of the densest rain shaft, and metres to the nearest of the three layers that they are rendered in.
const RAIN_SHAFT_OPACITY = 0.8;
const RAIN_SHAFT_DISTANCE = 55.0;
/// Metres a second in which drops fall, as `RAIN` of the engine has it.
const RAIN_FALL_SPEED = 11.0;
/// How far up the sky they are seen, as a sine, and where the last of them is gone. Higher up they would hang before the clouds.
const RAIN_SHAFT_ELEVATION_FADE = vec2<f32>(0.12, 0.4);
/// The gusts at a place on the ground, from 0 to 1, as grass has them.
fn rain_shaft_gust(place: vec2<f32>) -> f32 {
    let at = place * view.wind.about.x / 64.0;
    let low = floor(at);
    let f = at - low;
    var sum = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let corner = vec2<u32>(i & 1u, i >> 1u);
        let cell = vec2<u32>(vec2<i32>(low) + vec2<i32>(corner)) & vec2<u32>(31u);
        let number = cell.y * 32u + cell.x;
        let part = mix(1.0 - f, f, vec2<f32>(corner));
        sum += f32((view.wind.gusts[number >> 2u][number & 3u]) & 2047u) / 2047.0 * part.x * part.y;
    }
    // Without wind the map is empty, and rain has shafts in calm air as well. They change over while the wind gets up to 2 m/s.
    return mix(0.5, sum, min(view.wind.about.z * 0.5, 1.0));
}
/// Rain shafts, for rain so far away that no drop is seen. They move with the gusts and lean with the wind. Returns their opacity.
fn rain_shafts(way: vec3<f32>, far: f32) -> f32 {
    let rain = view.weather.rain;
    if rain <= 0.0 || far < RAIN_SHAFT_DISTANCE { return 0.0; }
    let gone = view.clouds.gone / max(view.clouds.per_metre, 1.0e-6);
    let around = atan2(way.x, way.z);
    let level = 1.0 - smoothstep(RAIN_SHAFT_ELEVATION_FADE.x, RAIN_SHAFT_ELEVATION_FADE.y, abs(way.y));
    if level <= 0.0 { return 0.0; }
    // They lean as the drops do in the wind that there is on average. If they followed each gust, a whole shaft would swing.
    let lean = view.wind.about.z / RAIN_FALL_SPEED;
    // How far a thread is carried across the view for each metre that it falls.
    let across = dot(view.clouds.from_wind, vec2<f32>(cos(around), -sin(around))) * lean;
    var left = 1.0;
    var there = RAIN_SHAFT_DISTANCE;
    for (var i = 0u; i < 3u; i++) {
        let seen = smoothstep(there, there * 1.35, far);
        if seen <= 0.0 { break; }
        let p = way * there + view.camera_pos;
        let place = p.xz - view.clouds.from_wind * (p.y * lean);
        let wide = cloud_noise((place - gone * 0.6) / (there * 0.35), 4u).x;
        let gust = rain_shaft_gust(place);
        // As many threads around the camera as this layer of the pattern has cells, so that it closes without a seam.
        let threads = f32(256u << i) / 6.2831853;
        let beside = (around - across * p.y / there) * threads;
        let thread = cloud_noise(vec2<f32>(beside, (p.y + view.weather.seconds * 9.0) / 18.0), 2u + i).x;
        let thick = smoothstep(0.35, 0.95, wide * 0.65 + gust * 0.6) * (0.5 + thread);
        left *= 1.0 - clamp(RAIN_SHAFT_OPACITY * rain * thick * seen * level, 0.0, 0.9);
        there *= 2.5;
    }
    return 1.0 - left;
}

@fragment
fn fs_fog(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let ndc = at.xy * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    // The sky has depth 0, which is no distance at all, so it is taken as something very far away.
    let nearness = textureLoad(depth, vec2<u32>(at.xy), 0);
    let far = view.inv_view_proj * vec4<f32>(ndc, max(nearness, 1.0e-7), 1.0);
    var p = far.xyz / far.w;
    let away = length(p);
    p *= min(FOG_LONGEST / max(away, 1.0e-4), 1.0);
    var seen = fog_seen(p);
    let way = p / max(length(p), 1.0e-4);
    if nearness == 0.0 && way.y > 0.0 && way.y < 3.0 * FOG_HORIZON_FADE {
        let level = normalize(vec3<f32>(way.x, 0.0, way.z)) * FOG_LONGEST;
        let part = way.y / FOG_HORIZON_FADE;
        seen = mix(seen, fog_seen(level), exp(-part * part));
    }
    var hidden = rain_shafts(way, away);
    if hidden > 0.0 {
        // They have the light of the fog around them, which is the fog behind the distance where they begin. Lamps nearer than that light
        // the fog in front of them. With the light of all the fog a house far away would glow behind the lamps of a street.
        let front = fog_seen(way * RAIN_SHAFT_DISTANCE);
        let around = seen.a - front.a;
        hidden *= smoothstep(1.0e-4, 1.0e-3, around);
        let light = max(seen.rgb - front.rgb, vec3<f32>(0.0));
        let rain = light / max(around, 1.0e-4) * (1.0 - front.a);
        seen = vec4<f32>(min(front.rgb + mix(light, rain, hidden), vec3<f32>(FOG_BRIGHTEST)), 1.0 - (1.0 - seen.a) * (1.0 - hidden));
    }
    return seen;
}
