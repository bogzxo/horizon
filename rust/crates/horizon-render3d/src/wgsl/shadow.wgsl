// shadow.wgsl: how lit a point is (plan section 7.2). Put it after common.wgsl and types.wgsl, give the pass
// `shadow::sample_bindings()` as its group 3, and call one of
//
//   sun_shadow(position, normal, sun_direction, sun_cos_radius, noise) -> f32
//   local_shadow(light_index, light_position, source_radius, position, normal, noise) -> f32
//
// for the share of a light that arrives, 0 to 1. Positions are camera-relative, normals are of unit length and
// face the viewer, and `noise` is shadow_noise(pixel, frame). A light without shadows, and a point no page is
// known for, is lit. The pages themselves are made by the modules in src/shadow/.
@group(3) @binding(0) var<storage, read> shadow_views: array<GpuShadowView>;
@group(3) @binding(1) var<storage, read> shadow_table: array<u32>;   // slot + 1 a page, then more, see below
@group(3) @binding(2) var shadow_atlas: texture_depth_2d;

// The views are the sun's levels, then the views of local lights. In a sun level `pages_x` also holds where the
// table wraps round: bits 0..8 pages a side, 8..16 and 16..24 the column and row of the window's first page.
// `light` of level 0 is the size of a pixel one metre away, as an f32, and `light` of level 1 is 1 when that
// size is the same at every distance. `light` of level 2 is how far the drawn geometry may be off, like level 0.
// `light` of level 3 is 0 while no plant sways. `light` of level 4 is one over the distance from which on that grows once more
// with the distance, 0 for nowhere.
const SUN_LEVELS = 10u;
const SUN_PAGES = 32u;
const SHADOW_PAGE = 128u;             // texels a side
const SHADOW_LIGHT_BASE = 92160u;     // in the table: the first view of each light, 0 for none
/// In the table: how many levels coarser lamps are asked for because the atlas is full, an f32.
const SHADOW_COARSER = 93184u;
/// In the table, for each page of a local light's view the finest that is there: slot + 1, and its level from bit 16 on.
const SHADOW_ANSWERS = 93185u;
/// In the table, for each slot: where its plants are, slot + 1, and from bit 16 on the number of their field, 0 for none.
const SHADOW_SWAYS = 117761u;
/// In the table, the wind of this frame as floats from -1 to 1, in 128 phases each as `GpuWind` has them: how far a full gust
/// leans stems, how branches swing in a breeze and how they do in a full gust. Then the way it blows along x and z.
const SHADOW_WIND = 121857u;
/// In the table: the gusts of `GpuWind`.
const SHADOW_GUSTS = 122243u;
/// In the table: fields of 16 x 16 cells with two words each. The first has how far the strongest wind moves the stem and the
/// branch there, ten bits each in steps of 1 / 256 m, and the phases of both. The second has where in the gusts the plant
/// stands, in eighths of a cell along x and z, and whether it is a large one, and then the most that a stem and a branch move in
/// the cells around, seven bits each in steps of 1 / 32 m. sways.wgsl fills them.
const SHADOW_FIELDS = 123392u;
const FIELD_CELLS = 16u;
const SHADOW_LOCAL_PAGES = 67584u;    // where local views start in the table
/// Pages a side of a local view's finest level. Each of the three coarser ones has half as many.
const LAMP_PAGES = 8u;
const LAMP_LEVELS = 4u;
const SUN_DEPTH_RANGE = 8192.0;       // metres between depth 0 and depth 1
const SHADOW_OFFSET = 1.5;            // texels along the normal
/// The widest filter, in texels. A wider penumbra is read from a coarser level.
const SHADOW_REACH = 24.0;

const SHADOW_DISK = array<vec2<f32>, 16>(
    vec2<f32>(-0.9420, -0.3991), vec2<f32>(0.9456, -0.7689), vec2<f32>(-0.0942, -0.9294), vec2<f32>(0.3450, 0.2939),
    vec2<f32>(-0.9159, 0.4577), vec2<f32>(-0.8154, -0.8791), vec2<f32>(-0.3828, 0.2768), vec2<f32>(0.9748, 0.7565),
    vec2<f32>(0.4432, -0.9751), vec2<f32>(0.5374, -0.4737), vec2<f32>(-0.2650, -0.4189), vec2<f32>(0.7920, 0.1909),
    vec2<f32>(-0.2419, 0.9971), vec2<f32>(-0.8141, 0.9144), vec2<f32>(0.1998, 0.7864), vec2<f32>(0.1438, -0.1410));

/// The turn of the filter at a pixel, as sine and cosine. With a `frame` that changes, edges crawl in a still picture.
fn shadow_noise(pixel: vec2<u32>, frame: u32) -> vec2<f32> {
    let at = vec2<f32>(pixel) + 5.588238 * f32(frame & 63u);
    let turn = fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
    return vec2<f32>(sin(turn), cos(turn));
}
fn shadow_tap(index: u32, noise: vec2<f32>) -> vec2<f32> {
    var disk = SHADOW_DISK;
    let p = disk[index] * 0.72;       // the corners of the table lie outside the unit circle
    return vec2<f32>(p.x * noise.y - p.y * noise.x, p.x * noise.x + p.y * noise.y);
}
/// A place of the unit disk across `along`, moved along it onto the plane of the receiver. A receiver that
/// the light grazes would send it very far, so there the plane is taken for a little less steep.
fn shadow_spread(tap: vec2<f32>, along: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let side = normalize(cross(along, select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(along.y) < 0.9)));
    let across = side * tap.x + cross(along, side) * tap.y;
    return across - along * dot(normal, across) / min(dot(normal, along), -0.15);
}
fn shadow_texel(entry: u32, texel: vec2<u32>) -> vec2<u32> {
    let columns = textureDimensions(shadow_atlas).x / SHADOW_PAGE;
    let slot = entry - 1u;
    return vec2<u32>(slot % columns, slot / columns) * SHADOW_PAGE + (texel & vec2<u32>(SHADOW_PAGE - 1u));
}

/// How far a point is moved along its normal, so that it isn't in the shadow of its own surface. The map has
/// the surface at its texels, in the light's level of detail, and the point lies on the camera's.
fn shadow_offset(position: vec3<f32>, texel: f32) -> f32 {
    return max(SHADOW_OFFSET * texel, 0.5 * texel + shadow_level_of_detail(position));
}

fn sun_clip(level: u32, position: vec3<f32>) -> vec3<f32> {
    return (shadow_views[level].view_proj * vec4<f32>(position - shadow_views[level].origin, 1.0)).xyz;
}
fn sun_texel(clip: vec3<f32>) -> vec2<f32> {
    return (clip.xy * vec2<f32>(0.5, -0.5) + 0.5) * f32(SUN_PAGES * SHADOW_PAGE);
}
/// The table's place for a page, counted from the corner of a level's window.
fn sun_entry(level: u32, page: vec2<u32>) -> u32 {
    let first = (vec2<u32>(shadow_views[level].pages_x) >> vec2<u32>(8u, 16u)) & vec2<u32>(255u);
    let at = (page + first) & vec2<u32>(SUN_PAGES - 1u);
    return shadow_views[level].page_table_base + at.y * SUN_PAGES + at.x;
}
/// Metres across a pixel at a point.
fn sun_pixel(position: vec3<f32>) -> f32 {
    return bitcast<f32>(shadow_views[0].light) * select(length(position), 1.0, shadow_views[1].light == 1u);
}
/// The level whose pages are drawn for a point: the first with texels as large as a pixel, whose window holds
/// the point and the smallest filter around it.
fn sun_level(position: vec3<f32>) -> u32 {
    let texels = sun_pixel(position) / shadow_views[0].texel_m;
    var level = u32(clamp(ceil(log2(max(texels, 1.0))), 0.0, f32(SUN_LEVELS - 1u)));
    while level < SUN_LEVELS - 1u && any(abs(sun_clip(level, position).xy) > vec2<f32>(0.996)) { level++; }
    return level;
}
/// Whether to look for the shadows of plants that sway. The code for them alone makes lighting a tenth slower, so where none sways
/// there is none of it.
override SHADOW_PLANTS: bool = false;
/// Parts of the light that are missing, for whoever wants to know what each of them costs: the sum of some `LEFT_*`. `leave_out`
/// in trial.rs.
override LEAVE_OUT: u32 = 0u;
const LEFT_SUN_SHADOW = 1u; const LEFT_LAMP_SHADOWS = 2u; const LEFT_LAMPS = 4u; const LEFT_PROBES = 8u; const LEFT_OCCLUSION = 16u;
const LEFT_OTHER_LAMPS = 32u; const LEFT_NEIGHBOURS = 64u; const LEFT_GLOSS = 128u; const LEFT_AMBIENT = 256u; const LEFT_LAYERS = 512u;
const LEFT_ALL = 1024u;
fn is_left_out(part: u32) -> bool { return (LEAVE_OUT & part) != 0u; }
/// Whether `shadow_reads` counts what is read of the shadow maps, see counted.wgsl.
override COUNTS_READS: bool = false;
var<private> shadow_reads: u32 = 0u;
fn shadow_wind(at: u32) -> f32 { return bitcast<f32>(shadow_table[SHADOW_WIND + at]); }
/// The gust in a cell, from 0 to 1, and the sine of how far it turns aside.
fn shadow_gust_in(cell: vec2<u32>, slow: bool) -> vec2<f32> {
    let word = shadow_table[SHADOW_GUSTS + (cell.y & 31u) * 32u + (cell.x & 31u)];
    return vec2<f32>(f32(select(word & 2047u, (word >> 22u) * 2u, slow)) / 2047.0, (f32((word >> 11u) & 2047u) - 1023.0) / 1023.0);
}
/// What `gust_at` of wind.wgsl gives the plant that a word of a field is about.
fn shadow_gust(word: u32) -> vec2<f32> {
    let at = vec2<u32>(word, word >> 8u) & vec2<u32>(255u);
    if ((word >> 16u) & 1u) != 0u { return shadow_gust_in((at + 4u) >> vec2<u32>(3u), true); }
    let cell = at >> vec2<u32>(3u);
    let f = vec2<f32>(at & vec2<u32>(7u)) / 8.0;
    return mix(mix(shadow_gust_in(cell, false), shadow_gust_in(cell + vec2<u32>(1u, 0u), false), f.x),
               mix(shadow_gust_in(cell + vec2<u32>(0u, 1u), false), shadow_gust_in(cell + vec2<u32>(1u), false), f.x), f.y);
}
/// Within how much of the way that the wind moves a plant it throws no shadow, `plant_self` in trial.rs.
const TRIAL_PLANT_SELF = 0.75;
/// Where a surface turns away from a light, things in front of it count as farther away, but not by more than this.
const STEEPEST = 0.25;
/// How far the wind has moved the plants around a texel of a page, in metres. The mean of four cells, or neighbouring cells
/// would tear a shadow apart. 0 where no plant is near. In `w` the most that this wind moves them by at any moment.
fn sway_push(sways: u32, texel: vec2<f32>) -> vec4<f32> {
    let inside = texel - floor(texel / f32(SHADOW_PAGE)) * f32(SHADOW_PAGE);
    let at = inside * (f32(FIELD_CELLS) / f32(SHADOW_PAGE)) - 0.5;
    let part = fract(at);
    var sum = vec3<f32>(0.0);
    var most = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let side = vec2<u32>(i & 1u, i >> 1u);
        let cell = vec2<u32>(clamp(vec2<i32>(floor(at)) + vec2<i32>(side), vec2<i32>(0), vec2<i32>(i32(FIELD_CELLS) - 1)));
        let word = SHADOW_FIELDS + (((sways >> 16u) * FIELD_CELLS + cell.y) * FIELD_CELLS + cell.x) * 2u;
        let has = shadow_table[word];
        if (has & 0xfffffu) == 0u { continue; }
        let stands = shadow_table[word + 1u];
        let gust = shadow_gust(stands);
        let kind = ((stands >> 16u) & 1u) * 64u;
        let shares = select(1.0 - part, part, side == vec2<u32>(1u));
        let stem = f32(has & 1023u) / 256.0;
        let branch = f32((has >> 10u) & 1023u) / 256.0;
        let phase = kind + (has >> 26u);
        let later = kind + (((has >> 26u) + 16u) & 63u);
        let along = stem * gust.x * shadow_wind(kind + ((has >> 20u) & 63u))
            + branch * mix(shadow_wind(128u + phase), shadow_wind(256u + phase), gust.x);
        let across = branch * mix(shadow_wind(128u + later), shadow_wind(256u + later), gust.x) * 0.5;
        let ahead = sqrt(max(1.0 - gust.y * gust.y, 0.0));
        // Two moments a quarter of a swing apart say how wide a branch swings, whenever one looks.
        let calm = length(vec2<f32>(shadow_wind(128u + phase), shadow_wind(128u + later)));
        let widest = vec2<f32>(vec2<u32>(stands >> 17u, stands >> 24u) & vec2<u32>(127u)) / 32.0;
        most = max(most, widest.x * gust.x + widest.y * mix(calm, 1.0, gust.x));
        sum += shares.x * shares.y * vec3<f32>(along * ahead - across * gust.y, across, along * gust.y + across * ahead);
    }
    let way = vec2<f32>(shadow_wind(384u), shadow_wind(385u));
    return vec4<f32>(sum.x * way.x - sum.z * way.y, sum.y, sum.x * way.y + sum.z * way.x, most);
}
/// Where the plants of the page at a place of a level are, as `SHADOW_SWAYS` has it.
fn sun_sways(level: u32, clip: vec3<f32>) -> u32 {
    if any(abs(clip.xy) >= vec2<f32>(1.0)) { return 0u; }
    let entry = shadow_table[sun_entry(level, vec2<u32>(sun_texel(clip)) / SHADOW_PAGE)];
    if entry == 0u { return 0u; }
    return shadow_table[SHADOW_SWAYS + entry - 1u];
}
/// Which page of a filter around a texel to ask, of the four at its corners. A filter is never wider than a page.
fn sway_corner(texel: vec2<f32>, reach: f32, side: f32, corner: u32) -> vec2<u32> {
    let way = select(vec2<f32>(-reach), vec2<f32>(reach), vec2<bool>((corner & 1u) != 0u, corner > 1u));
    return vec2<u32>(clamp(texel + way, vec2<f32>(0.0), vec2<f32>(side - 1.0))) / SHADOW_PAGE;
}
fn sway_near(texel: vec2<f32>, page: vec2<u32>) -> vec2<f32> {
    let low = vec2<f32>(page * SHADOW_PAGE);
    return clamp(texel, low, low + f32(SHADOW_PAGE) - 1.0);
}
/// How far the wind has moved the plants that throw their shadow on a point, in metres, and 1 more than it moves them by at the
/// most, or 0 where there are none within `radius`. It is asked for once at a point, and all places of a filter take it. The field is read twice, because
/// the plant over a point stands in another cell than the point.
fn sun_push(first: u32, position: vec3<f32>, radius: f32) -> vec4<f32> {
    if !SHADOW_PLANTS || shadow_views[3].light == 0u { return vec4<f32>(0.0); }
    for (var level = first; level < SUN_LEVELS; level++) {
        let clip = sun_clip(level, position);
        if any(abs(clip.xy) >= vec2<f32>(1.0)) { continue; }
        let texel = sun_texel(clip);
        let own = vec2<u32>(texel) / SHADOW_PAGE;
        let entry = shadow_table[sun_entry(level, own)];
        if entry == 0u { continue; }
        var sways = shadow_table[SHADOW_SWAYS + entry - 1u];
        var at = texel;
        for (var corner = 0u; corner < 4u; corner++) {
            if sways != 0u { break; }
            let page = sway_corner(texel, radius / shadow_views[level].texel_m, f32(SUN_PAGES * SHADOW_PAGE), corner);
            if all(page == own) { continue; }
            let beside = shadow_table[sun_entry(level, page)];
            if beside != 0u { sways = shadow_table[SHADOW_SWAYS + beside - 1u]; at = sway_near(texel, page); }
        }
        if sways == 0u { return vec4<f32>(0.0); }
        let push = sway_push(sways, at);
        let place = sun_moved(level, clip, push.xyz);
        let next = sun_sways(level, place);
        if next == 0u { return vec4<f32>(push.xyz, 1.0 + push.w); }
        let again = sway_push(next, sun_texel(place));
        return vec4<f32>(again.xyz, 1.0 + max(push.w, again.w));
    }
    return vec4<f32>(0.0);
}
/// Where the plants over a place stand upright, which is how the atlas has them.
fn sun_moved(level: u32, clip: vec3<f32>, push: vec3<f32>) -> vec3<f32> {
    return clip - (shadow_views[level].view_proj * vec4<f32>(push, 0.0)).xyz;
}
/// Whether a plant is so near in front of a surface that it may be the surface itself. The atlas has it upright, and the field only
/// knows about how far the wind has moved it there. Where the two differ from what the surface has moved by, it lies behind its own
/// picture, by that way over the cosine of the light at the most, and would shade itself in patches. `push` is what `sun_push` or
/// `lamp_push` gives.
fn may_be_itself(gap: f32, facing: f32, push: vec4<f32>) -> bool {
    return gap * max(facing, STEEPEST) <= (push.w - 1.0) * TRIAL_PLANT_SELF;
}
/// The depth of the plants over a place of a level, or 0 for none.
fn sun_plants(level: u32, clip: vec3<f32>, normal: vec3<f32>, push: vec4<f32>) -> f32 {
    let place = sun_moved(level, clip, push.xyz);
    let sways = sun_sways(level, place);
    if sways == 0u { return 0.0; }
    if COUNTS_READS { shadow_reads += 1u; }
    let depth = textureLoad(shadow_atlas, shadow_texel(sways & 0xffffu, vec2<u32>(sun_texel(place))), 0);
    if depth == 0.0 { return 0.0; }
    // Depth grows towards the sun, by 1 over its whole range.
    let m = shadow_views[level].view_proj;
    let facing = dot(normal, vec3<f32>(m[0].z, m[1].z, m[2].z)) * SUN_DEPTH_RANGE;
    if may_be_itself((depth - place.z) * SUN_DEPTH_RANGE, facing, push) { return 0.0; }
    return depth + clip.z - place.z;
}
/// Metres by which something is nearer to the sun than the point, 0 or less for nothing. Where a level has no
/// page the next coarser one answers, with an offset that fits its texels. Texels are up to two pixels large, and
/// the offset is always the one for two: if it went with the level, edges would jump where the levels meet. `push` is what
/// `sun_push` gives.
fn sun_gap(first: u32, position: vec3<f32>, normal: vec3<f32>, push: vec4<f32>) -> f32 {
    for (var level = first; level < SUN_LEVELS; level++) {
        let texel_m = max(shadow_views[level].texel_m, 2.0 * sun_pixel(position));
        let clip = sun_clip(level, position + normal * shadow_offset(position, texel_m));
        if any(abs(clip.xy) >= vec2<f32>(1.0)) { continue; }
        let texel = vec2<u32>(sun_texel(clip));
        let entry = shadow_table[sun_entry(level, texel / SHADOW_PAGE)];
        if entry == 0u { continue; }
        if COUNTS_READS { shadow_reads += 1u; }
        var depth = textureLoad(shadow_atlas, shadow_texel(entry, texel), 0);
        if SHADOW_PLANTS && push.w != 0.0 { depth = max(depth, sun_plants(level, clip, normal, push)); }
        return (depth - clip.z) * SUN_DEPTH_RANGE;
    }
    return 0.0;
}
fn has_sun_shadow() -> bool { return arrayLength(&shadow_views) >= SUN_LEVELS && shadow_views[0].texel_m > 0.0; }
/// The coarsest of `level` and the level where a filter of `radius` metres stays within its reach.
fn sun_filter_level(level: u32, radius: f32) -> u32 {
    let steps = ceil(log2(max(radius / (SHADOW_REACH * shadow_views[0].texel_m), 1.0)));
    return min(max(level, u32(steps)), SUN_LEVELS - 1u);
}

/// Whether the sun's centre reaches a point, with one read and no filter.
fn sun_lit(position: vec3<f32>, normal: vec3<f32>) -> bool {
    if !has_sun_shadow() { return true; }
    let level = sun_level(position);
    return sun_gap(level, position, normal, sun_push(level, position, 0.0)) <= 0.0;
}
fn sun_shadow(position: vec3<f32>, normal: vec3<f32>, direction: vec3<f32>, cos_radius: f32, noise: vec2<f32>) -> f32 {
    if !has_sun_shadow() { return 1.0; }
    if dot(normal, direction) >= 0.0 { return 0.0; }
    let level = sun_level(position);
    let sharp = SHADOW_OFFSET * shadow_views[level].texel_m;
    let slope = sqrt(max(1.0 - cos_radius * cos_radius, 0.0)) / max(cos_radius, 0.1);
    // Things up to 50 m away soften the edge. The search is as wide as the penumbra those would have.
    let search = max(slope * 50.0, sharp);
    let coarse = sun_filter_level(level, search);
    let push = sun_push(level, position, search);
    var gaps = 0.0;
    var blockers = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let gap = sun_gap(coarse, position + shadow_spread(shadow_tap(i * 2u + 1u, noise), direction, normal) * search, normal, push);
        if gap > 0.0 { gaps += gap; blockers += 1.0; }
    }
    // The coarse level may miss something thin close by, which the fine one has.
    let near = sun_gap(level, position, normal, push);
    if near > 0.0 { gaps += near; blockers += 1.0; }
    let axis = max(max(abs(direction.x), abs(direction.y)), abs(direction.z));
    let radius = clamp(slope * gaps / max(blockers, 1.0) / axis, sharp, search);
    let filtered = sun_filter_level(level, radius);
    var lit = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let at = position + shadow_spread(shadow_tap(i, noise), direction, normal) * radius;
        lit += select(0.0, 1.0, sun_gap(filtered, at, normal, push) <= 0.0);
    }
    return lit / 16.0;
}

/// How many levels above the finest the texels of a lamp's view are as large as a pixel, for a point this far from the
/// lamp. Not rounded.
fn lamp_level(position: vec3<f32>, texel: f32) -> f32 {
    return log2(max(sun_pixel(position), 1e-9) / max(texel, 1e-9)) + bitcast<f32>(shadow_table[SHADOW_COARSER]);
}
fn lamp_level_near(level: f32) -> u32 { return u32(clamp(floor(level + 0.5), 0.0, f32(LAMP_LEVELS - 1u))); }
/// What answers for a page of a view at a level, 0 for nothing.
fn lamp_answer(view: u32, level: u32, page: vec2<u32>) -> u32 {
    let start = (0x54504000u >> (level * 8u)) & 255u;
    return shadow_table[SHADOW_ANSWERS + shadow_views[view].page_table_base - SHADOW_LOCAL_PAGES + start + page.y * (LAMP_PAGES >> level) + page.x];
}
/// `sun_push` for a lamp, as it moves the shadow at the point: the nearer a plant is to the lamp, the farther that is.
/// `from_light` is the point relative to the lamp.
fn lamp_push(first: u32, wanted: u32, from_light: vec3<f32>, radius: f32) -> vec4<f32> {
    if !SHADOW_PLANTS || shadow_views[3].light == 0u { return vec4<f32>(0.0); }
    let view = local_view(first, from_light);
    let m = shadow_views[view].view_proj;
    let clip = m * vec4<f32>(from_light, 1.0);
    if clip.w <= clip.z || any(abs(clip.xy) >= vec2<f32>(clip.w)) { return vec4<f32>(0.0); }
    let place = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
    let answer = lamp_answer(view, wanted, vec2<u32>(place * f32(LAMP_PAGES >> wanted)));
    if answer == 0u { return vec4<f32>(0.0); }
    let level = answer >> 16u;
    let texels = f32((LAMP_PAGES >> level) * SHADOW_PAGE);
    var at = place * texels;
    let own = vec2<u32>(at) / SHADOW_PAGE;
    var sways = shadow_table[SHADOW_SWAYS + (answer & 0xffffu) - 1u];
    for (var corner = 0u; corner < 4u; corner++) {
        if sways != 0u { break; }
        let page = sway_corner(place * texels, radius / (shadow_views[first].texel_m * f32(1u << level) * clip.w), texels, corner);
        if all(page == own) { continue; }
        let beside = lamp_answer(view, level, page);
        if beside != 0u && beside >> 16u == level { sways = shadow_table[SHADOW_SWAYS + (beside & 0xffffu) - 1u]; at = sway_near(at, page); }
    }
    if sways == 0u { return vec4<f32>(0.0); }
    var push = vec4<f32>(0.0);
    for (var round = 0u; round < 2u; round++) {
        // For a lamp the field has how far that is at a distance of 4 m.
        push = sway_push(sways, at) * clip.w * 0.25;
        let next = lamp_moved(view, level, from_light, push.xyz);
        if next.sways == 0u { break; }
        sways = next.sways;
        at = next.texel;
    }
    return vec4<f32>(push.xyz, 1.0 + push.w);
}
/// Where the plants before a point stand upright: the texel, and what `SHADOW_SWAYS` has for its page.
struct LampPlants { texel: vec2<f32>, sways: u32 }
fn lamp_moved(view: u32, level: u32, from_light: vec3<f32>, push: vec3<f32>) -> LampPlants {
    let texels = f32((LAMP_PAGES >> level) * SHADOW_PAGE);
    let clip = shadow_views[view].view_proj * vec4<f32>(from_light - push, 1.0);
    if clip.w <= clip.z || any(abs(clip.xy) >= vec2<f32>(clip.w)) { return LampPlants(vec2<f32>(0.0), 0u); }
    let at = min((clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * texels, vec2<f32>(texels - 1.0));
    let answer = lamp_answer(view, level, vec2<u32>(at) / SHADOW_PAGE);
    if answer == 0u || answer >> 16u != level { return LampPlants(at, 0u); }
    return LampPlants(at, shadow_table[SHADOW_SWAYS + (answer & 0xffffu) - 1u]);
}
/// The depth at a place of a view, from 0 to 1 each way, of what `answer` names. `from_light` is the point that is asked for,
/// `normal` that of its surface and `push` what `lamp_push` gives.
fn lamp_depth(answer: u32, place: vec2<f32>, view: u32, from_light: vec3<f32>, normal: vec3<f32>, push: vec4<f32>) -> f32 {
    let texels = f32((LAMP_PAGES >> (answer >> 16u)) * SHADOW_PAGE);
    let depth = textureLoad(shadow_atlas, shadow_texel(answer & 0xffffu, vec2<u32>(min(place * texels, vec2<f32>(texels - 1.0)))), 0);
    if COUNTS_READS { shadow_reads += 1u; }
    if !SHADOW_PLANTS || push.w == 0.0 { return depth; }
    let plants = lamp_moved(view, answer >> 16u, from_light, push.xyz);
    if plants.sways == 0u { return depth; }
    if COUNTS_READS { shadow_reads += 1u; }
    let upright = textureLoad(shadow_atlas, shadow_texel(plants.sways & 0xffffu, vec2<u32>(plants.texel)), 0);
    if upright <= depth { return depth; }
    // A depth is the near plane over the distance along the axis of the view, and the ray is longer than that.
    let m = shadow_views[view].view_proj;
    let w = (m * vec4<f32>(from_light, 1.0)).w;
    let far = max(length(from_light), 1.0e-6);
    if may_be_itself((w - m[3].z / upright) * far / max(w, 1.0e-6), -dot(normal, from_light) / far, push) { return depth; }
    return upright;
}

/// Which of the six faces +X, -X, +Y, -Y, +Z, -Z a direction leaves a light through.
fn cube_face(d: vec3<f32>) -> u32 {
    let a = abs(d);
    if a.x >= a.y && a.x >= a.z { return select(0u, 1u, d.x < 0.0); }
    if a.y >= a.z { return select(2u, 3u, d.y < 0.0); }
    return select(4u, 5u, d.z < 0.0);
}
/// The view of a light that sees a point. `first` is the light's first view.
fn local_view(first: u32, from_light: vec3<f32>) -> u32 {
    if shadow_views[first].kind == 2u { return first + cube_face(from_light); }
    return first;
}
/// Metres by which something is nearer to the light, and the distance of that thing.
fn local_gap(first: u32, position: vec3<f32>, normal: vec3<f32>, push: vec4<f32>) -> vec2<f32> {
    let from_light = position - shadow_views[first].origin;
    let texel = shadow_views[first].texel_m * length(from_light);
    var level = lamp_level_near(lamp_level(position, texel));
    // Where a coarser page answers, its larger texels need a larger offset. So there the point is looked up again.
    for (var round = 0u; round < 2u; round++) {
        let moved = from_light + normal * shadow_offset(position, texel * f32(1u << level));
        let view = local_view(first, moved);
        let clip = shadow_views[view].view_proj * vec4<f32>(moved, 1.0);
        if clip.w <= clip.z || any(abs(clip.xy) >= vec2<f32>(clip.w)) { break; }
        let place = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        let answer = lamp_answer(view, level, vec2<u32>(place * f32(LAMP_PAGES >> level)));
        if answer == 0u { break; }
        if answer >> 16u == level || round == 1u {
            let nearest = clip.z / max(lamp_depth(answer, place, view, moved, normal, push), 1e-9);
            return vec2<f32>(clip.w - nearest, nearest);
        }
        level = answer >> 16u;
    }
    return vec2<f32>(0.0);
}
/// The first shadow view of a light, 0 for none.
fn first_local_view(light: u32) -> u32 {
    if arrayLength(&shadow_table) <= SHADOW_LIGHT_BASE + light { return 0u; }
    return shadow_table[SHADOW_LIGHT_BASE + light];
}
/// Whether a light's centre reaches a point, with one read and no filter.
fn local_lit(light: u32, position: vec3<f32>, normal: vec3<f32>) -> bool {
    let first = first_local_view(light);
    if first == 0u { return true; }
    let from_light = position - shadow_views[first].origin;
    let level = lamp_level_near(lamp_level(position, shadow_views[first].texel_m * length(from_light)));
    return local_gap(first, position, normal, lamp_push(first, level, from_light, 0.0)).x <= 0.0;
}
fn local_shadow(light: u32, light_position: vec3<f32>, source_radius: f32, position: vec3<f32>, normal: vec3<f32>, noise: vec2<f32>) -> f32 {
    let first = first_local_view(light);
    if first == 0u { return 1.0; }
    let from_light = position - light_position;
    let distance = length(from_light);
    let along = from_light / max(distance, 1e-6);
    if dot(normal, along) >= 0.0 { return 0.0; }
    let finest = shadow_views[first].texel_m * distance;
    let level = lamp_level_near(lamp_level(position, finest));
    let texel = finest * f32(1u << level);
    let sharp = SHADOW_OFFSET * texel;
    let widest = SHADOW_REACH * texel;
    let search = clamp(source_radius * 2.0, sharp, widest);
    let push = lamp_push(first, level, position - shadow_views[first].origin, search);
    var nearest = 0.0;
    var blockers = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let found = local_gap(first, position + shadow_spread(shadow_tap(i * 2u + 1u, noise), along, normal) * search, normal, push);
        if found.x > 0.0 { nearest += found.x / found.y; blockers += 1.0; }
    }
    let middle = local_gap(first, position, normal, push);
    if middle.x > 0.0 { nearest += middle.x / middle.y; blockers += 1.0; }
    let radius = clamp(source_radius * nearest / max(blockers, 1.0), sharp, widest);
    var lit = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let at = position + shadow_spread(shadow_tap(i, noise), along, normal) * radius;
        lit += select(0.0, 1.0, local_gap(first, at, normal, push).x <= 0.0);
    }
    return lit / 16.0;
}

// The reads of cs_shadow_bits.

/// What `lamp_slots` holds for a light: its slot, `LAMP_OPEN` for one without shadows, or `LAMP_ALONE` when all slots are
/// taken where it shines. The sun has the last slot. A slot has two bits, how many of `LAMP_READS` reads the light passes.
const LAMP_SUN = 31u;
const LAMP_READS = 3u;
const LAMP_OPEN = 32u;
const LAMP_ALONE = 33u;
/// The slots from here on are the bits of the second word, `more_slots` in trial.rs. The two bits after them say something of the
/// tile, see tile_bits.wgsl.
const LAMP_MORE = 64u;
/// The tile has a lamp with a slot in the second word.
const TILE_HAS_MORE = 0x40000000u;
/// Not all pixels of the tile have the same bits, or this one is the sky and has none.
const TILE_HAS_EDGE = 0x80000000u;
/// The narrowest filter here, in texels. The pixels it is shared with make it wider.
const SHADOW_SHARP = 1.5;

/// How far the drawn geometry may be off at a point.
fn shadow_level_of_detail(position: vec3<f32>) -> f32 {
    let distance = select(length(position), 1.0, shadow_views[1].light == 1u);
    return bitcast<f32>(shadow_views[2].light) * distance * max(distance * bitcast<f32>(shadow_views[4].light), 1.0);
}
/// The normal, or where it is turned away from the light the nearest one that isn't.
fn shadow_facing(normal: vec3<f32>, along: vec3<f32>) -> vec3<f32> {
    let away = dot(normal, along) + 0.05;
    return select(normal, normalize(normal - along * away), away > 0.0);
}

/// `local_gap` of `from`, a point relative to the light: as the part of the distance to what is nearer than the point, 0 for
/// nothing.
fn local_ratio(first: u32, from_light: vec3<f32>, normal: vec3<f32>, texel: f32, far_off: f32, wanted: u32, push: vec4<f32>) -> f32 {
    var level = wanted;
    for (var round = 0u; round < 2u; round++) {
        let wide = texel * f32(1u << level);
        let p = from_light + normal * max(SHADOW_OFFSET * wide, 0.5 * wide + far_off);
        var view = first;
        var across: vec2<f32>;                                       // right and up, as `FACES` in local.rs has them
        var w: f32;
        if shadow_views[first].kind == 2u {
            let a = abs(p);
            if a.x >= a.y && a.x >= a.z {
                w = a.x;
                across = vec2<f32>(select(p.z, -p.z, p.x < 0.0), p.y);
                view += select(0u, 1u, p.x < 0.0);
            } else if a.y >= a.z {
                w = a.y;
                across = vec2<f32>(p.x, select(p.z, -p.z, p.y < 0.0));
                view += select(2u, 3u, p.y < 0.0);
            } else {
                w = a.z;
                across = vec2<f32>(select(-p.x, p.x, p.z < 0.0), p.y);
                view += select(4u, 5u, p.z < 0.0);
            }
        } else {
            let clip = shadow_views[first].view_proj * vec4<f32>(p, 1.0);
            w = clip.w;
            across = clip.xy;
        }
        let near = shadow_views[first].view_proj[3].z;
        if w <= near || any(abs(across) >= vec2<f32>(w)) { return 0.0; }
        let place = across / w * vec2<f32>(0.5, -0.5) + 0.5;
        let answer = lamp_answer(view, level, vec2<u32>(place * f32(LAMP_PAGES >> level)));
        if answer == 0u { return 0.0; }
        if answer >> 16u == level || round == 1u {
            // The stored depth is `near` over the distance.
            return max(lamp_depth(answer, place, view, p, normal, push) * w / near - 1.0, 0.0);
        }
        level = answer >> 16u;
    }
    return 0.0;
}

/// The level a light's shadow is asked at for a point this far from it, where a pixel is `pixel` metres large.
fn local_level(first: u32, distance: f32, pixel: f32) -> u32 {
    let finest = shadow_views[first].texel_m * distance;
    return lamp_level_near(log2(max(pixel, 1e-9) / max(finest, 1e-9)) + bitcast<f32>(shadow_table[SHADOW_COARSER]));
}
/// How far above the surface `local_ratio` asks there, in metres.
fn local_lift(first: u32, distance: f32, far_off: f32, pixel: f32) -> f32 {
    let texel = shadow_views[first].texel_m * distance * f32(1u << local_level(first, distance, pixel));
    return max(SHADOW_OFFSET * texel, 0.5 * texel + far_off);
}

/// Three places of the filter for the other side of a leaf, turned by the noise of the pixel.
fn leaf_places(noise: vec2<f32>) -> array<vec2<f32>, 3> {
    return array<vec2<f32>, 3>(shadow_tap(1u, noise), shadow_tap(6u, noise), shadow_tap(12u, noise));
}

/// Whether a light with its shadow views from `first` on reaches a point, with one read of the filter. `pixel` is the size of
/// a pixel there, in metres.
fn local_tap(first: u32, source_radius: f32, from_light: vec3<f32>, distance: f32, along: vec3<f32>, shading: vec3<f32>,
    far_off: f32, pixel: f32, places: array<vec2<f32>, 3>) -> bool {
    if first == 0u { return true; }
    let normal = shadow_facing(shading, along);
    let finest = shadow_views[first].texel_m * distance;
    let level = local_level(first, distance, pixel);
    let sharp = SHADOW_SHARP * finest * f32(1u << level);
    let widest = SHADOW_REACH * finest * f32(1u << level);
    let search = clamp(source_radius * 2.0, sharp, widest);
    let push = lamp_push(first, level, from_light, search);
    var radius = sharp;
    // A lamp smaller than the narrowest filter has no soft edge to look for.
    if source_radius > sharp {
        let beside = from_light + shadow_spread(places[1], along, normal) * search;
        let ratio = local_ratio(first, beside, normal, finest, far_off, level, push);
        radius = clamp(source_radius * ratio, sharp, widest);
    }
    let at = from_light + shadow_spread(places[0], along, normal) * radius;
    return local_ratio(first, at, normal, finest, far_off, level, push) <= 0.0;
}

/// The same with `LAMP_READS` reads, and how many of them the light passes. The looks for what throws the shadow share what
/// they find, as in `sun_taps`.
fn local_taps(first: u32, source_radius: f32, from_light: vec3<f32>, distance: f32, along: vec3<f32>, shading: vec3<f32>,
    far_off: f32, pixel: f32, places: array<vec2<f32>, 3>) -> u32 {
    if first == 0u { return LAMP_READS; }
    var taps = places;
    let normal = shadow_facing(shading, along);
    let finest = shadow_views[first].texel_m * distance;
    let level = local_level(first, distance, pixel);
    let texel = finest * f32(1u << level);
    let widest = SHADOW_REACH * texel;
    let search = clamp(source_radius * 2.0, SHADOW_SHARP * texel, widest);
    let push = lamp_push(first, level, from_light, search);
    var sum = local_ratio(first, from_light, normal, finest, far_off, level, push);
    var found = select(0u, 1u, sum > 0.0);
    for (var i = 0u; i < LAMP_READS; i++) {
        let at = from_light + shadow_spread(taps[i], along, normal) * search;
        let ratio = local_ratio(first, at, normal, finest, far_off, level, push);
        sum += ratio;
        found += select(0u, 1u, ratio > 0.0);
    }
    if found == 0u { return LAMP_READS; }
    let radius = clamp(source_radius * sum / f32(found), SHADOW_SHARP * texel, widest);
    if found > LAMP_READS && radius * 4.0 > search { return 0u; }
    var lit = 0u;
    for (var i = 0u; i < LAMP_READS; i++) {
        let at = from_light + shadow_spread(taps[i], along, normal) * radius;
        lit += select(0u, 1u, local_ratio(first, at, normal, finest, far_off, level, push) <= 0.0);
    }
    return lit;
}

/// Whether the sun reaches a point, asked at `LAMP_READS` places of the filter, and how many of them it reaches. They look for
/// what throws the shadow together and all take the width it gives. With a search each, those that found nothing drew a hard
/// edge into the middle of a soft one. Where nothing is found, or something everywhere and the filter is about as wide as the
/// search, the answer is known without the reads.
fn sun_taps(position: vec3<f32>, shading: vec3<f32>, direction: vec3<f32>, cos_radius: f32, places: array<vec2<f32>, 3>) -> u32 {
    if !has_sun_shadow() { return LAMP_READS; }
    var taps = places;
    let normal = shadow_facing(shading, direction);
    let level = sun_level(position);
    let sharp = SHADOW_SHARP * shadow_views[level].texel_m;
    let slope = sqrt(max(1.0 - cos_radius * cos_radius, 0.0)) / max(cos_radius, 0.1);
    // Things up to 50 m away soften the edge. The search is as wide as the penumbra those would have.
    let search = max(slope * 50.0, sharp);
    let search_level = sun_filter_level(level, search);
    let push = sun_push(level, position, search);
    var gaps = max(sun_gap(level, position, normal, push), 0.0);
    var found = select(0u, 1u, gaps > 0.0);
    for (var i = 0u; i < LAMP_READS; i++) {
        let gap = max(sun_gap(search_level, position + shadow_spread(taps[i], direction, normal) * search, normal, push), 0.0);
        gaps += gap;
        found += select(0u, 1u, gap > 0.0);
    }
    if found == 0u { return LAMP_READS; }
    let axis = max(max(abs(direction.x), abs(direction.y)), abs(direction.z));
    let radius = clamp(slope * gaps / f32(found) / axis, sharp, search);
    if found > LAMP_READS && radius * 4.0 > search { return 0u; }
    let edge_level = sun_filter_level(level, radius);
    var lit = 0u;
    for (var i = 0u; i < LAMP_READS; i++) {
        let at = position + shadow_spread(taps[i], direction, normal) * radius;
        lit += select(0u, 1u, sun_gap(edge_level, at, normal, push) <= 0.0);
    }
    return lit;
}
