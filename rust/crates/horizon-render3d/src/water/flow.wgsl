// flow.wgsl (water): how the surface of a river leans, and where it is white. Goes after river.wgsl and before water.wgsl.
//
// Ripples go along with the water, faster in the middle than at the bank, and would be drawn out more and more. So two layers of them
// take turns, after Vlachos, "Water Flow in Portal 2": each goes along for a while, and begins anew while only the other one is seen.
/// Which piece of which river a pixel shows, see stream.wgsl. One texel in a world without rivers.
@group(0) @binding(35) var river_map: texture_2d<u32>;

const NO_CUT = 0xffffffffu;
/// `PERIOD` in river.rs.
const PERIOD = 1.6;
const TRIAL_RIVER_CURRENT = 1u;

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

/// The same field on a ring of `around` cells along x, so a pattern that goes on along x for good comes back to where it began without a
/// seam. A shift of x by `around` changes nothing.
fn river_ring(at: vec2<f32>, around: f32) -> f32 {
    let x = at.x - around * floor(at.x / around);
    // Rounding can make it the whole ring.
    let along = select(x, 0.0, x >= around);
    let left = u32(along);
    let right = select(left + 1u, 0u, left + 1u >= u32(around));
    let row = bitcast<u32>(i32(floor(at.y))) * 0x85ebca77u;
    let columns = vec2<u32>(left, right) * 0x9e3779b1u;
    var h = vec4<u32>(columns, columns) + vec4<u32>(row, row, row + 0x85ebca77u, row + 0x85ebca77u);
    h = (h ^ (h >> vec4<u32>(16u))) * 0x7feb352du;
    h = (h ^ (h >> vec4<u32>(15u))) * 0x846ca68bu;
    let corners = vec4<f32>(h >> vec4<u32>(8u)) * (2.0 / 16777216.0) - 1.0;
    let f = vec2<f32>(along - f32(left), fract(at.y));
    let t = f * f * (3.0 - 2.0 * f);
    let rows = mix(corners.xz, corners.yw, t.x);
    return mix(rows.x, rows.y, t.y);
}

/// What the current does to the surface at a place: how it leans along and across the channel, how much of the short waves is there,
/// how rough it is below them, where water breaks, and how much air it has taken in.
struct Current { lean: vec2<f32>, gain: f32, rough: f32, breaks: f32, air: f32 }

/// Seconds after which what the lanes have pulled apart begins anew, and metres of the pattern that go by in a second.
const SHEARS = 12.8;
const CARRIED = 2.2;
/// Metres that the pattern has gone when `turns` in river.rs begins anew, after 1024 times `PERIOD`. Each size of the bands has a whole
/// number of cells in them, so none of them jumps then.
const AROUND = 1024.0 * PERIOD * CARRIED;
const LANES_AROUND = 77.0;
const BROAD_AROUND = 43.0;
const BUSY_AROUND = 28.0;
const MIDDLE_AROUND = 124.0;
const SMALL_AROUND = 396.0;

/// Three sizes of bands that lie along the flow, and how busy the water is around there. The pattern hangs on the second at which the
/// water of a place began its way, so it goes along with it for good, gets longer where the river is fast and shorter where it is slow.
/// Only by how much a lane is faster or slower than the middle depends on `age`, which goes back again and again.
fn bands_at(r: Reach, path: f32, lane: f32, broad: f32) -> vec2<f32> {
    let middle = river_ring(vec2<f32>(path * (MIDDLE_AROUND / AROUND) - lane / 23.0, lane / 5.3 + 0.8 * broad) + 20.5, MIDDLE_AROUND);
    let small = river_ring(vec2<f32>(path * (SMALL_AROUND / AROUND) + lane / 11.0, lane / 2.6 + 0.7 * middle) + 45.5, SMALL_AROUND);
    return vec2<f32>(middle, small);
}

/// How rough the ripples of a placed river are, from 1 for white water down to `CALM` for one that hardly goes down. Fast water is torn, and
/// the rest slides along smoothly, so that the sky and the bank lie in it.
const CALM = 0.30;
fn roughened(w: Water, r: Reach) -> f32 {
    if open_water() { return 1.0; }
    let torn = max(r.white, smoothstep(0.03, 0.14, -r.slope * min(w.turbulence, 2.5)));
    return mix(CALM, 1.0, clamp(torn, 0.0, 1.0));
}

/// How fast the lane of a place is, as a share of the speed in the middle.
fn lane_share(r: Reach) -> f32 { return r.share; }

/// Water that wells up from the bed: a smooth disc that grows while it drifts, with a rim where it slides under the water around it.
/// The slope along and across, and how much of the disc is there.
fn boil_at(r: Reach, phase: f32, wide: f32) -> vec3<f32> {
    let path = r.gone - 12.8 * (fract(phase) - 0.5) * r.speed;
    let cell = vec2<f32>(19.0, 13.0);
    let at = vec2<f32>(path, r.aside) / cell + vec2<f32>(5.3, 0.41) * (floor(phase) % 64.0);
    var h = bitcast<vec2<u32>>(vec2<i32>(floor(at)));
    h = (h.xy * 0x9e3779b1u) ^ (h.yx * 0x85ebca77u) ^ vec2<u32>(0x51u, 0x3c6ef372u);
    h = (h ^ (h >> vec2<u32>(15u))) * 0x846ca68bu;
    h = h ^ (h >> vec2<u32>(16u));
    let chance = vec4<f32>(vec4<u32>(h.x & 65535u, h.x >> 16u, h.y & 65535u, h.y >> 16u)) / 65536.0;
    if chance.w > 0.62 { return vec3<f32>(0.0); }
    // The phase goes up to 128, which makes whole turns of this.
    let age = fract(phase * 1.703125 + chance.z);
    let away = (fract(at) - 0.5 - (chance.xy - 0.5) * 0.36) * cell;
    let far = length(away);
    let reach = (1.4 + 2.4 * chance.x) * (0.25 + 0.75 * sqrt(age));
    let edge = far / reach;
    let lasts = smoothstep(0.0, 0.12, age) * (1.0 - smoothstep(0.55, 1.0, age));
    let rim = exp(-18.0 * (edge - 1.0) * (edge - 1.0)) * (1.0 - smoothstep(0.3, 1.2, wide));
    return vec3<f32>(away / max(far, 0.05) * (rim * 0.10), 1.0 - smoothstep(0.25, 1.05, edge)) * lasts;
}

/// Waves that stand still where the water runs down fast. In water of speed v the one that stands has a length of 2 pi v^2 / g. The bed
/// decides where, so they come in trains behind the same stones all the time. The slope along and across, and how close to a crest.
fn standing_at(r: Reach, wild: f32, wide: f32) -> vec4<f32> {
    let length_m = clamp(0.6405 * r.speed * r.speed, 1.3, 9.0);
    let train = smoothstep(-0.05, 0.55, river_field(vec2<f32>(r.gone / 17.0, r.aside / 6.1) + 2.3));
    let bent = 1.5 * river_field(vec2<f32>(r.gone / 17.0, r.aside / 8.3) + 11.7);
    var by = vec2<f32>(0.0);
    var crest = 0.0;
    for (var i = 0u; i < 3u; i++) {
        // Fixed lengths, as one that follows the speed would tear its own phase. Those near to the right one stand out.
        let metres = array<f32, 3>(1.9, 3.7, 6.9)[i];
        let ratio = log2(metres / length_m);
        let fits = exp(-1.1 * ratio * ratio) * (1.0 - smoothstep(0.05, 0.18, wide / metres));
        let side = array<f32, 3>(0.46, -0.31, 0.17)[i];
        let turn = 6.2831853 / metres * (r.gone + side * r.aside) + bent * (1.0 + 0.4 * f32(i));
        let s = sin(turn);
        let slope = cos(turn) * (0.72 + 0.45 * s) * fits;
        by += vec2<f32>(slope, slope * side);
        crest += s * fits;
    }
    let strong = wild * train;
    return vec4<f32>(by * (0.34 * strong), smoothstep(0.30, 1.10, crest) * strong, strong);
}

/// Bands of rough and smooth water carry the current for the eye, and slopes a few metres wide. Foam needs a cause: a drop, the outer
/// bank of a bend or a narrow place.
fn current_at(w: Water, r: Reach, wide: f32) -> Current {
    let half_width = max(abs(r.aside) + r.rest, 0.1);
    let phase = (w.drifts.y + w.drifts.x) / 8.0;
    let part = abs(2.0 * fract(phase) - 1.0);
    let weight = smoothstep(0.0, 1.0, part);
    // Both are the same pattern, one with its lanes pulled apart for longer than the other. In the middle nothing is seen of the change,
    // and towards the banks the two have less and less in common, so their mean gets flatter there.
    let seconds = (w.drifts.y + w.drifts.x) * PERIOD;
    // What the lanes pull apart is little beside the broad shapes, so these are looked up once for both.
    let path = CARRIED * (r.since - seconds);
    let pulled = CARRIED * SHEARS * (1.0 - lane_share(r));
    // The lanes of a brook are as much narrower as it is itself, or a single one would fill it from bank to bank.
    let finer = select(clamp(8.0 / half_width, 1.0, 3.5), 1.0, open_water());
    let lane = r.aside * finer + 6.5 * river_ring(vec2<f32>(path * (LANES_AROUND / AROUND), r.aside / 19.0) + 13.19, LANES_AROUND);
    var bands = vec4<f32>(river_ring(vec2<f32>(path * (BROAD_AROUND / AROUND) + lane / 71.0, lane / 12.7) + 41.73, BROAD_AROUND), 0.0, 0.0,
        river_ring(vec2<f32>(path * (BUSY_AROUND / AROUND), r.aside / 27.0) + 61.13, BUSY_AROUND));
    if wide < 4.0 {
        let one = bands_at(r, path + pulled * (fract(phase) - 0.5), lane, bands.x);
        let two = bands_at(r, path + pulled * (fract(phase + 0.5) - 0.5), lane, bands.x);
        let apart = 0.5 * abs(pulled) / vec2<f32>(29.0, 9.1);
        let both = mix(one, two, weight) * inverseSqrt(1.0 - 2.0 * weight * (1.0 - weight) * (1.0 - exp(-3.0 * apart * apart)));
        bands.y = both.x * (1.0 - smoothstep(1.2, 4.0, wide));
        bands.z = both.y * (1.0 - smoothstep(0.6, 2.0, wide));
    }
    let fast = abs(r.speed);
    let wild = min(w.turbulence, 2.5);
    let left = r.air;
    let energy = max(smoothstep(0.05, 2.4, fast * (0.45 + 0.7 * wild)), 0.8 * left);
    let shore = smoothstep(0.0, 0.30, 1.0 - r.bank);
    let busy = 0.35 + 0.65 * smoothstep(-0.45, 0.35, bands.w);
    let band = (0.95 * bands.x + 0.62 * bands.y + 0.40 * bands.z) * busy;
    let steep = smoothstep(0.05, 0.20, -r.slope * wild) * energy * shore;
    var stands = vec4<f32>(0.0);
    if steep > 0.0 { stands = standing_at(r, steep, wide); }
    var boil = vec3<f32>(0.0);
    if wide < 1.2 { boil = boil_at(r, phase + select(0.0, 0.5, weight > 0.5), wide) * (smoothstep(0.1, 0.5, abs(2.0 * weight - 1.0)) * energy * shore); }
    var c: Current;
    c.lean = vec2<f32>(0.020 * bands.y + 0.026 * bands.z, 0.050 * bands.x + 0.046 * bands.y + 0.030 * bands.z) * (energy * shore * busy)
        + stands.xy + boil.xy;
    let moving = energy * (0.25 + 0.75 * shore);
    c.gain = (0.24 + 0.62 * moving) * exp(1.75 * band * moving) * (1.0 - 0.45 * boil.z) + 0.35 * steep;
    // Close by the ripples themselves are seen, and only from afar what they do together.
    c.rough = (0.010 * moving * smoothstep(-0.15, 0.75, band) * (1.0 - boil.z) + 0.012 * steep) * smoothstep(0.06, 0.7, wide);
    let narrow = 1.0 - smoothstep(12.0, 26.0, half_width);
    // Torn by the bands of this moment, so it comes and goes while it drifts. Several crests beside each other break as one patch, and a
    // single small one doesn't at all.
    let patches = smoothstep(0.30, 1.05, 0.9 * bands.y + 0.5 * bands.z + 0.35 * bands.w);
    let causes = stands.w * (0.55 + 0.6 * stands.z) + max(r.foam, 0.20 * energy * narrow * shore);
    c.breaks = clamp(causes * patches, 0.0, 1.0) * smoothstep(0.35, 1.0, w.turbulence);
    // Bubbles below the surface make it lighter, soft at the edges and long after the foam above them is gone.
    // Between the bands the water keeps its deep colour, and the farther it has come the fewer of them are left.
    let clouds = smoothstep(0.14, 1.10, band + 0.35 * bands.x + 0.45 * (left - 0.55));
    c.air = clamp((0.62 * left + 0.5 * r.white) * shore * clouds + 0.45 * c.breaks, 0.0, 1.0);
    return c;
}

fn table_at(w: Water, place: vec2<f32>, metres: f32, wide: f32) -> vec4<f32> {
    return textureSampleLevel(wave_tables, around_and_around, place / metres, w.table + 1u, log2(max(wide * POINTS / metres, 1.0)));
}

/// White water is torn already, so what makes a river wilder does less there.
fn torn_by(w: Water) -> f32 { return min(w.turbulence, 1.4); }

/// How much shorter a way along a placed river counts for its ripples than one across it.
const DRAWN_OUT = 0.4;

/// The river counterpart of `slope_at` in water.wgsl, without rings and rain.
fn stream_at(w: Water, r: Reach, wide: f32) -> Slope {
    var s: Slope;
    // The current draws ripples out along its way, and what is longer leans less there.
    let drawn = select(DRAWN_OUT, 1.0, open_water());
    let place = vec2<f32>(r.gone * drawn, r.aside);
    let back_1 = vec2<f32>(TURN_1.x, -TURN_1.y);
    let back_2 = vec2<f32>(TURN_2.x, -TURN_2.y);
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
        let with_it = vec2<f32>(place.x - drawn * r.speed * (at - 0.5) * PERIOD, place.y);
        let first = table_at(w, turned(with_it, TURN_1) + jump * w.lengths.x, w.lengths.x, wide);
        let second = table_at(w, turned(with_it, TURN_2) + jump.yx * w.lengths.y, w.lengths.y, wide);
        by += (turned(first.xy, back_1) + turned(second.xy, back_2) * 0.7) * share;
        lost += (max(first.z - dot(first.xy, first.xy), 0.0) + max(second.z - dot(second.xy, second.xy), 0.0) * 0.5) * share;
        s.foam += (first.x + second.y) * share;
        s.bend += (first.w * w.metres / w.lengths.x + 0.7 * second.w * w.metres / w.lengths.y) * share;
        evens += share * share;
    }
    // Two halves of different ripples are flatter than one of them.
    let even = steep / sqrt(evens);
    by *= even * vec2<f32>(drawn, 1.0);
    s.bend *= even * 0.5 * (1.0 + drawn * drawn);
    s.foam /= max(w.slope, 1.0e-4) * sqrt(evens);
    // What the ground does to the surface stands still.
    let stands = table_at(w, standing_place(r.gone, r.aside) * w.metres, w.metres, wide * w.metres / 2.0);
    let stiff = (0.045 * min(fast, 2.5) * w.turbulence + 0.2 * r.white * torn_by(w)) / max(w.slope, 1.0e-4);
    by += stands.xy * stiff;
    s.spread = lost * steep * steep + max(stands.z - dot(stands.xy, stands.xy), 0.0) * stiff * stiff;
    s.bend += stands.w * stiff;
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
