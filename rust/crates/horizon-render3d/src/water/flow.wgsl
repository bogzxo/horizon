// flow.wgsl (water): how the surface of a river leans, and where it is white. Goes after river.wgsl and before water.wgsl.
//
// Ripples go along with the water, faster in the middle than at the bank, and would be drawn out more and more. So two layers of them
// take turns, after Vlachos, "Water Flow in Portal 2": each goes along for a while, and begins anew while only the other one is seen.
/// Which piece of which river a pixel shows, see stream.wgsl. One texel in a world without rivers.
@group(0) @binding(35) var river_map: texture_2d<u32>;

const NO_CUT = 0xffffffffu;
/// `PERIOD` in river.rs.
const PERIOD = 1.6;
const TRIAL_RIVER_CURRENT = 0u;

// A continuous field without a tile boundary. Adjacent sections share
// both the bed distance and the signed fraction of the channel width.
fn river_field(at: vec2<f32>) -> f32 {
    let cell = bitcast<vec2<u32>>(vec2<i32>(floor(at)));
    let pair = cell * vec2<u32>(0x9e3779b1u, 0x85ebca77u);
    var h = vec4<u32>(pair.x + pair.y) + vec4<u32>(0u, 0x9e3779b1u, 0x85ebca77u, 0x24234428u);
    h = (h ^ (h >> vec4<u32>(16u))) * 0x7feb352du;
    h = (h ^ (h >> vec4<u32>(15u))) * 0x846ca68bu;
    let corners = vec4<f32>(h >> vec4<u32>(8u)) * (2.0 / 16777216.0) - 1.0;
    let f = fract(at);
    let t = f * f * (3.0 - 2.0 * f);
    let rows = mix(corners.xz, corners.yw, t.x);
    return mix(rows.x, rows.y, t.y);
}

// Velocity peaks towards the outer bank and approaches zero at both
// edges. Only the upstream turn feeds the returning water on the inside.
fn lane_speed(r: Reach) -> f32 {
    let side = sign(r.aside) * r.bank;
    let turn = clamp(1.6 * r.bend + 0.6 * r.wake, -1.0, 1.0);
    return r.speed * (1.0 + 0.26 * abs(turn) - side * turn);
}

// Advect for 25.6 seconds at a time so the velocity gradient can stretch
// the streaks without winding them up forever. Give each new field a
// different origin. Both layers are continuous across the river clock.
fn carried_field(r: Reach, lane: f32, phase: f32) -> vec2<f32> {
    let age = fract(phase) - 0.5;
    let path = r.gone - 25.6 * age * r.speed;
    let seed = floor(phase) % 64.0;
    let origin = vec2<f32>(41.7, 13.1) * seed;
    // Each lobe is about ten times longer than it is wide. Nothing
    // thresholds these samples: they are weights, not foam contours.
    let broad = river_field(vec2<f32>(path / 98.0, lane * 0.10) + origin);
    let fine = river_field(vec2<f32>(path / 46.0, lane * 0.22 + 0.28 * broad) + origin.yx + 0.31);
    return vec2<f32>(broad, fine);
}

// Change the direction and variance of the ripples across a stream.
// Current by itself never produces white water.
fn current_at(w: Water, r: Reach, wide: f32) -> vec4<f32> {
    let half_width = max(abs(r.aside) + r.rest, 0.1);
    let side = r.aside / half_width;
    let phase = (w.drifts.y + w.drifts.x) / 16.0;
    let wake = clamp(2.8 * r.wake, -1.0, 1.0);
    let lee = max(0.0, side * wake);
    let meander = river_field(vec2<f32>(r.gone / 87.0, side * 1.8));
    let drift = r.gone * 0.11 + meander - phase * 6.283185;
    let roll = sin(drift + 3.0 * side);
    // Angle and lateral scale vary smoothly through bends. Keep the
    // address in metres on open water, compress it through a narrow cut.
    let span = mix(7.0, 28.0, smoothstep(5.0, 38.0, half_width));
    let lane = span * (side - 0.22 * wake * side * side) + 1.7 * meander + 1.9 * lee * roll;
    let weight = smoothstep(0.0, 1.0, abs(2.0 * fract(phase) - 1.0));
    let field = mix(carried_field(r, lane, phase), carried_field(r, lane, phase + 0.5), weight);
    let small = field.y * (1.0 - smoothstep(0.025, 0.10, wide / half_width));
    let fast = smoothstep(0.0, 1.5, abs(r.speed));
    let moving = smoothstep(0.0, 0.45, abs(r.fast)) * smoothstep(0.0, 0.38, 1.0 - r.bank);
    let seen = r.own * (1.0 - smoothstep(0.18, FALL.x, abs(r.slope))) * (1.0 - smoothstep(0.08, 0.45, wide / half_width));
    let strength = moving * (0.48 + fast * 0.52);
    let tilt = vec2<f32>(0.014 * small + 0.009 * field.x, 0.047 * field.x + 0.026 * small + 0.019 * lee * roll);
    let ripples = 0.28 + strength * (0.31 + 0.23 * field.x + 0.13 * small);
    return vec4<f32>(tilt * strength * seen, mix(1.0, ripples, seen), seen);
}

fn table_at(w: Water, place: vec2<f32>, metres: f32, wide: f32) -> vec4<f32> {
    return textureSampleLevel(wave_tables, around_and_around, place / metres, w.table + 1u, log2(max(wide * POINTS / metres, 1.0)));
}

/// White water is torn already, so what makes a river wilder does less there.
fn torn_by(w: Water) -> f32 { return min(w.turbulence, 1.4); }

/// The river counterpart of `slope_at` in water.wgsl, without rings and rain.
fn stream_at(w: Water, r: Reach, wide: f32) -> Slope {
    var s: Slope;
    let place = vec2<f32>(r.gone, r.aside);
    // Turn the two ripple layers separately about the channel axis.
    // Their frequencies are deliberately incommensurate. Give stronger
    // weight to one or the other in broad moving patches.
    let gain = select(0.0, r.own * (1.0 - smoothstep(0.18, FALL.x, abs(r.slope))), TRIAL_RIVER_CURRENT != 0u);
    // Keep each basis fixed along the river. Turning the entire length
    // coordinate at a confluence would stretch the waves near the shore.
    let turn_1 = select(TURN_1, normalize(vec2<f32>(0.89, 0.46)), TRIAL_RIVER_CURRENT != 0u);
    let turn_2 = select(TURN_2, normalize(vec2<f32>(0.36, -0.93)), TRIAL_RIVER_CURRENT != 0u);
    let back_1 = vec2<f32>(turn_1.x, -turn_1.y);
    let back_2 = vec2<f32>(turn_2.x, -turn_2.y);
    let scale = w.lengths.xy * select(vec2<f32>(1.0), vec2<f32>(0.77, 1.34), TRIAL_RIVER_CURRENT != 0u);
    // How steep ripples usually are. Still water has some from the air, and fast water many.
    let fast = abs(r.fast);
    let steep = ((0.025 + 0.05 * min(fast, 2.5)) * w.turbulence + 0.22 * r.white * torn_by(w)) / max(w.slope, 1.0e-4);
    var by = vec2<f32>(0.0);
    var lost = 0.0;
    var evens = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let at = fract(w.drifts.x + 0.5 * f32(i));
        let share = 1.0 - abs(2.0 * at - 1.0);
        let jump = fract(select(w.drifts.z, w.drifts.y, i == 0u) * vec2<f32>(0.618034, 0.381966));
        let with_it = vec2<f32>(place.x - r.speed * (at - 0.5) * PERIOD, place.y);
        let first = table_at(w, turned(with_it, turn_1) + jump * scale.x, scale.x, wide);
        let second = table_at(w, turned(with_it, turn_2) + jump.yx * scale.y, scale.y, wide);
        var balance = 0.0;
        if gain > 0.0 { balance = gain * river_field(with_it / vec2<f32>(23.0, 8.0) + jump) * 0.52; }
        by += (turned(first.xy, back_1) * (1.0 + balance) + turned(second.xy, back_2) * (0.7 - balance)) * share;
        lost += (max(first.z - dot(first.xy, first.xy), 0.0) + max(second.z - dot(second.xy, second.xy), 0.0) * 0.5) * share;
        s.foam += (first.x + second.y) * share;
        s.bend += (first.w * w.metres / scale.x + 0.7 * second.w * w.metres / scale.y) * share;
        evens += share * share;
    }
    // Two halves of different ripples are flatter than one of them.
    let even = steep / sqrt(evens);
    by *= even;
    s.bend *= even;
    s.foam /= max(w.slope, 1.0e-4) * sqrt(evens);
    // What the ground does to the surface stands still.
    let stands = table_at(w, standing_place(r.gone, r.aside) * w.metres, w.metres, wide * w.metres / 2.0);
    let stiff = (0.045 * min(fast, 2.5) * w.turbulence + 0.2 * r.white * torn_by(w)) / max(w.slope, 1.0e-4);
    let resolved = 1.0 - gain * smoothstep(0.012, 0.070, wide);
    by += stands.xy * (stiff * resolved);
    s.spread = lost * steep * steep + max(stands.z - dot(stands.xy, stands.xy), 0.0) * stiff * stiff;
    s.spread += dot(stands.xy, stands.xy) * stiff * stiff * (1.0 - resolved * resolved);
    s.bend += stands.w * stiff * resolved;
    s.by = into_world(r, by);
    return s;
}

/// The slope of a river that leans by `by` along its way and aside from it, over a surface that goes down itself.
fn into_world(r: Reach, by: vec2<f32>) -> vec2<f32> {
    // The two angles add up along the way. To the side a steep surface leans as much as a level one.
    let along = (r.slope + by.x) / max(1.0 - r.slope * by.x, 0.2);
    return r.along * along + vec2<f32>(-r.along.y, r.along.x) * by.y * sqrt(1.0 + r.slope * r.slope);
}

/// The sheet of a fall: how much of it is white, how much light that sends back, how its strands lean, and how much of it is still
/// there at its sides.
struct Sheet { white: f32, tone: f32, by: vec2<f32>, whole: f32 }

/// What a pattern `metres` wide has there that begins anew every `seconds`.
fn strands_at(w: Water, r: Reach, metres: f32, seconds: f32, layer: u32, wide: f32) -> vec4<f32> {
    let place = vec2<f32>(r.aside / metres, (r.since - waters.clock) / seconds);
    return textureSampleLevel(wave_tables, around_and_around, place, w.table + layer, log2(max(wide * POINTS / metres, 1.0)));
}

/// Seconds after which each of the patterns of a fall begins anew. They go into `ROUND` in river.rs without a rest, and share no shorter
/// time than that. With 3.2, 1.6 and 0.64 the whole fall was the same again every 3.2 seconds, and one saw it go round.
const CURTAINS = 64.0 / 17.0;
const STRANDS = 64.0 / 37.0;
const THREADS = 64.0 / 97.0;

/// Water gets faster as it falls, which draws out what is in it and tears it into strands. The pattern goes by the second in which the
/// water of a place began its way, so it falls along with the water and gets longer by itself where that gets faster.
fn sheet_at(w: Water, r: Reach, wide: f32) -> Sheet {
    let high = max(w.highest, 1.0e-3);
    // The lip parts the water always at the same places.
    let lip = textureSampleLevel(wave_tables, around_and_around, vec2<f32>(r.aside / 2.9 + 0.13, r.gone / 11.0), w.table, 0.0).y;
    let curtains = strands_at(w, r, 3.1, CURTAINS, 0u, wide).y;
    let strands = strands_at(w, r, 1.1, STRANDS, 0u, wide).y;
    let threads = strands_at(w, r, 0.43, THREADS, 0u, wide).y;
    let thick = 0.5 + (0.6 * lip + 0.5 * curtains + 0.5 * strands + 0.35 * threads) / high * (0.6 + 0.4 * r.white);
    let leans = strands_at(w, r, 1.1, STRANDS, 1u, wide).xy + 0.8 * strands_at(w, r, 0.43, THREADS, 1u, wide).xy;
    var s: Sheet;
    // Thin places let one see what is behind them.
    s.white = r.white * smoothstep(0.28, 0.74, thick + 0.1 * r.white);
    // Light gets lost between the strands, and comes back from where they are thick.
    s.tone = mix(0.42, 1.0, smoothstep(0.25, 1.05, thick));
    s.by = vec2<f32>(0.2 * leans.y, 0.5 * leans.x) * torn_by(w) / max(w.slope, 1.0e-4);
    s.whole = smoothstep(0.0, 0.35, r.rest + 0.3 * torn_by(w) * (thick - 0.5));
    return s;
}

/// A shape in the river that stands still, `metres` large. Its parts are about from -1 to 1 and mostly small.
fn eddies_at(w: Water, r: Reach, metres: f32, wide: f32) -> vec2<f32> {
    let place = vec2<f32>(r.gone * 0.6, r.aside) / metres;
    return textureSampleLevel(wave_tables, around_and_around, place, w.table, log2(max(wide * POINTS / metres, 1.0))).yx / max(w.highest, 1.0e-3);
}

/// How much a river washes against its bank and against stones, from 0 to 1. A calm one does nowhere, and others here and there.
fn washes_at(w: Water, r: Reach, wide: f32) -> f32 {
    return mix(1.0, smoothstep(1.1, 2.2, (abs(r.fast) + 0.9 * eddies_at(w, r, 4.3, wide).x) * w.turbulence), r.own);
}

/// How white the water is that comes from upstream, where it has met something that stands out of it. Four looks at the depth of
/// the frame, which eddies move to and fro, so that the foam frays out. What isn't in view leaves none.
fn wake_at(w: Water, r: Reach, p: vec3<f32>, wide: f32) -> f32 {
    let fast = abs(r.fast);
    if fast * w.turbulence < 0.25 { return 0.0; }
    let way = vec3<f32>(r.along.x, r.slope, r.along.y) * sign(r.fast);
    let aside = vec3<f32>(-r.along.y, 0.0, r.along.x);
    let step = 0.3 * clamp(fast, 0.5, 2.5);
    let eddies = eddies_at(w, r, 1.3, wide) * torn_by(w);
    var most = 0.0;
    for (var i = 0u; i < 4u; i++) {
        // The first look goes a little the other way, where the water heaps up before the thing.
        let far = (f32(i) + 0.5 + 0.8 * eddies.x) * step - 0.12;
        let at = p - way * far + aside * eddies.y * (0.05 + 0.3 * abs(far));
        let clip = view.view_proj * vec4<f32>(at, 1.0);
        if clip.w <= view.near { continue; }
        let there = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        if any(there <= vec2<f32>(0.0)) || any(there >= vec2<f32>(1.0)) { continue; }
        let texel = vec2<u32>(there * view.viewport.xy);
        let found = textureLoad(depth, texel, 0);
        if found <= textureLoad(water_depth, texel, 0) { continue; }
        let thing = place_of(vec2<f32>(texel) + 0.5, found);
        // Something far before the water only covers it.
        if distance(thing.xz, at.xz) > 0.3 + 0.1 * abs(far) || thing.y > at.y + 1.5 { continue; }
        most = max(most, 1.0 - max(far, 0.0) / (4.0 * step));
    }
    return most * smoothstep(0.25, 1.2, fast * w.turbulence);
}

/// The most metres a second that foam is carried along with. Below a fall the water slows down so much within a few metres that a pattern
/// which went with it would be drawn out into long strokes.
const FOAM_CARRIED = 2.2;

/// How much of the river is white here, from 0 to 1. Foam lies in patches with holes. Where there is less of it the holes grow, and
/// farther down only flecks are left, each in the middle of a patch.
fn white_at(w: Water, r: Reach, p: vec3<f32>, wide: f32) -> f32 {
    let white = max(r.white, 0.8 * wake_at(w, r, p, wide));
    if white <= 0.02 { return 0.0; }
    // Foam holds together, so the slow water at the bank holds it back less than the rest.
    let carried = clamp(r.fast, -FOAM_CARRIED, FOAM_CARRIED) * (1.0 - 0.5 * r.bank * r.bank);
    var patches = 0.0;
    var holes = 0.0;
    var evens = 0.0;
    var bubbles = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let at = fract(w.drifts.x + 0.5 * f32(i));
        let share = 1.0 - abs(2.0 * at - 1.0);
        let jump = fract(select(w.drifts.z, w.drifts.y, i == 0u) * vec2<f32>(0.754878, 0.569840));
        let with_it = vec2<f32>((r.gone - carried * (at - 0.5) * PERIOD) * 0.8, r.aside);
        patches += foam_at(w, with_it, 2.7, jump, wide) * share;
        holes += (foam_at(w, turned(with_it, TURN_1), 1.15, jump.yx, wide) + 0.6 * foam_at(w, turned(with_it, TURN_2), 0.41, jump, wide)) * share;
        bubbles += foam_at(w, turned(with_it, TURN_1), 0.17, jump, wide) * share;
        evens += share * share;
    }
    let even = 1.0 / sqrt(evens);
    // How much of the water is under foam around here. The middle of a patch has the most.
    // Little of it is gone sooner than much of it, so it thins out within a few metres of the foot of a fall.
    let few = 1.0 - smoothstep(0.15, 0.75, white);
    let dense = white * sqrt(white) * (1.0 + 0.9 * patches * even * (1.0 - 0.6 * white));
    let gathered = 1.7 * white * smoothstep(-0.3, 0.5, patches * even);
    let covered = clamp(mix(dense, gathered, few), 0.0, 1.0);
    // 1 on the threads of a net and 0 in the middle of its holes, or 1 in the middle of a fleck. Each value comes about as often as another.
    let thread = 1.0 - tanh(abs(holes) * even * 2.1);
    let fleck = 0.5 + 0.5 * tanh(holes * even * 2.2);
    // Foam is thickest inside and thins out to a film of bubbles at its rim, where the smallest pattern tears it once more. Dense foam
    // has no rim, and stays whole.
    let inside = mix(thread, fleck, 0.7 * few) - (1.0 - covered);
    let rim = inside + 0.3 * clamp(bubbles * even, -1.0, 1.0) * (1.0 - smoothstep(0.15, 0.7, abs(inside)));
    let whole = covered * covered;
    let torn = smoothstep(mix(-0.1, -0.4, whole), mix(0.5, 0.14, whole), rim) * smoothstep(0.02, 0.12, covered);
    // From afar one sees no holes, but how much there is.
    return mix(torn, covered * covered, smoothstep(0.08, 0.4, wide));
}

/// A pattern of foam, `metres` large, about from -1 to 1 and mostly small.
fn foam_at(w: Water, place: vec2<f32>, metres: f32, jump: vec2<f32>, wide: f32) -> f32 {
    return textureSampleLevel(wave_tables, around_and_around, place / metres + jump, w.table, log2(max(wide * POINTS / metres, 1.0))).y / max(w.highest, 1.0e-3);
}
