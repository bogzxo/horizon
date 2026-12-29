// grass.wgsl: grass that nobody stores (plan of the plants, section 4.2). A map says how much of it grows where and how
// high the ground is, and the numbers of a square metre and of a blade say everything else about that blade.
//
//   cs_grass_earths     the mean colour of each material that the field stands on
//   cs_grass            the square metres around the camera that are in view, as bundles of 32 blades by their detail
//   vs_grass_ground     the ground they stand on, as far as it is covered by what has fallen, and their shade beside them
//   vs_grass, fs_grass  the blades, straight into the G-buffer and the depth
//
// With the distance blades go one by one, always the ones with the highest numbers, and those that stay grow wider.
// So the ground stays covered alike, and nothing jumps. Towards its reach grass turns into the ground that it stands on, and
// ground that doesn't give it a colour has the colour of the grass from there on, up to a few times that far.
// Some of the blades are broad leaves close to the ground, or one would look through a meadow down to its floor.
// Put it after common.wgsl, types.wgsl, geometry.wgsl, gusts.wgsl, wind.wgsl, resolve.wgsl, whose motion and maps it uses, and drift.wgsl,
// and dry.wgsl or wet.wgsl of this folder after it.
struct Field {
    origin: vec2<f32>,                // of sample 0, in world space
    spacing: f32,                     // metres between two samples
    low: f32, range: f32,             // height = low + sample * range
    blade_height: f32, blade_width: f32,
    blades: f32,                      // on a square metre with full density and an amount of 1
    size: vec2<u32>,                  // samples each way
    reach: f32,                       // metres from the camera to the last blade
    full: f32,                        // metres up to which every blade is there
    root: vec3<f32>,                  // colours
    slant: f32,                       // metres that sunlight goes through for each metre down
    tip: vec4<f32>,                   // and in w the `amount` near by, which is more than that further away
    own: vec2<f32>,                   // how much of these colours there is at the root and at the tip. The rest is the ground's
    earths: u32,                      // materials that it stands on, 0 if nobody knows
    amount: f32,                      // what the settings want of the blades, which may be more than 1
    start: vec2<i32>,                 // the first square metre that is looked at, and how many each way
    squares: vec2<u32>,
    rooms: vec4<u32>,                 // where the bundles of each detail begin in the list, and where the last ones end
    soft: vec4<f32>,                  // metres in which it ends at its low and high x and its low and high z
    sun: vec4<f32>,                   // the way to the sun, and how much of their shade the blades throw on what stands beside them
    made: vec4<f32>,                  // how many of eight blades are leaves, what `cover` gets for the amount, the reach of the tint, and 1 if blades are kept
    eye: vec4<f32>,                   // from where distances count to the camera, 0 unless there is no perspective, and how much of a meadow stays behind the last blade
    patches: vec4<f32>,               // patches to a metre, 0 for none, how much shorter and drier it is, and streamed tuft spacing
    bands: vec4<f32>,                 // metres to the last blade and to the last tuft of each scale
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> field: Field;
/// Height in the low 16 bits, density in the next 8, and cut or cut and tree density in the last byte.
/// The streamed triangle diagonals follow. A byte per sample then selects the material if known.
@group(0) @binding(2) var<storage, read> samples: array<u32>;
@group(0) @binding(3) var<storage, read_write> draws: array<atomic<u32>, 15>;
@group(0) @binding(4) var<storage, read_write> bundles_out: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read> bundles: array<vec2<u32>>;
@group(0) @binding(6) var depth: texture_depth_2d;
/// The mean colour of each, how much it drifts, and `EARTH_STEP` times whether it gives its colour, as in `Standing`. Below 0 if
/// its picture hasn't arrived.
@group(0) @binding(7) var<storage, read> earth_colors: array<vec4<f32>>;
/// The number of a material, the tint of the instance that wears it, and `Gives` of mod.rs: whether grass on it takes its colour.
struct Standing { material: u32, tint: u32, gives: u32 }
@group(0) @binding(8) var<storage, read> earths: array<Standing>;
@group(0) @binding(9) var<storage, read_write> earth_colors_out: array<vec4<f32>>;
/// Which detail `cs_grass_blades` is about, and from which ring of groups on and before which one `cs_grass` looks.
@group(0) @binding(11) var<uniform> part: vec4<u32>;
// For `cs_grass_blades`, which works out each blade once, and for the vertices that read what it found.
/// Blades one after the other, those of all fields in one list.
@group(0) @binding(12) var<storage, read> kept_blades: array<Packed>;
@group(0) @binding(13) var<storage, read_write> kept_out: array<Packed>;
/// Arguments of three draws of kept blades, and of three of bundles for which there was no room.
@group(0) @binding(14) var<storage, read_write> kept_draws: array<atomic<u32>, 30>;
/// In the room of each detail: from its start on where the blades of a bundle are and how many, and from its end backwards the
/// bundles for which there was no room.
@group(0) @binding(15) var<storage, read_write> lists_out: array<vec2<u32>>;
/// How many blades are kept.
@group(0) @binding(16) var<storage, read_write> taken: atomic<u32>;

/// 0 and 1 for bent strips, 2 for straight blades and 3 for distant grass fans.
override DETAIL: u32 = 0u;
const BUNDLE = 32u;
/// What of the ground under grass is drawn: 0 mixes its colour in, and 1 says what it is made of, which is either the one
/// or the other. 2 does both, see ground_once.wgsl.
override PART: u32 = 0u;
/// Metres from which on blades have fewer bends.
const BENDS = vec2<f32>(4.0, 20.0);
const EARTH_STEP = 4.0;
const GIVES_UNLESS_GREY = 1.0; const GIVES_ALWAYS = 2.0;

struct Ground { height: f32, density: f32, tall: f32, stand: f32, normal: vec3<f32> }
fn sample_at(at: vec2<i32>) -> vec4<f32> {
    let p = vec2<u32>(clamp(at, vec2<i32>(0), vec2<i32>(field.size) - 1));
    let s = samples[p.y * field.size.x + p.x];
    // Authored fields store an eight-bit cut. Streamed fields share that
    // byte between the cut and the density of the trees above the root.
    var cut = f32(s >> 24u) / 255.0;
    var stand = 0.0;
    if field.patches.w > 0.0 {
        cut = f32((s >> 24u) & 15u) / 15.0;
        stand = f32(s >> 28u) / 15.0;
    }
    return vec4<f32>(field.low + f32(s & 0xffffu) / 65535.0 * field.range, f32((s >> 16u) & 255u) / 255.0, 1.0 - cut, stand);
}
/// How much grass a place has that is so steep, by the height of its normal: all of it up to 45 degrees and none from 60 on.
fn grows(up: f32) -> f32 { return smoothstep(0.5, 0.707, up); }
/// The ground at a place of the world. Outside of the map nothing grows.
fn ground(place: vec2<f32>) -> Ground {
    let at = (place - field.origin) / field.spacing;
    if any(at < vec2<f32>(0.0)) || any(at > vec2<f32>(field.size - 1u)) { return Ground(0.0, 0.0, 1.0, 0.0, vec3<f32>(0.0, 1.0, 0.0)); }
    let cell = vec2<i32>(floor(at));
    let f = at - vec2<f32>(cell);
    let a = sample_at(cell); let b = sample_at(cell + vec2<i32>(1, 0));
    let c = sample_at(cell + vec2<i32>(0, 1)); let d = sample_at(cell + vec2<i32>(1, 1));
    var s = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
    var slope = vec2<f32>(mix(b.x - a.x, d.x - c.x, f.y), mix(c.x - a.x, d.x - b.x, f.x)) / field.spacing;
    // A streamed field shares the terrain diagonal even if height quantization
    // would select a different one. Density and blade length stay bilinear.
    if field.patches.w > 0.0 {
        let index = u32(cell.y) * field.size.x + u32(cell.x);
        let mask = samples[field.size.x * field.size.y + (index >> 5u)];
        let rising = (mask & (1u << (index & 31u))) != 0u;
        var rise = vec2<f32>(b.x - a.x, c.x - a.x);
        var base = a.x;
        var offset = f;
        if rising {
            rise = select(vec2<f32>(d.x - c.x, c.x - a.x), vec2<f32>(b.x - a.x, d.x - b.x), f.x >= f.y);
        } else if f.x + f.y > 1.0 {
            rise = vec2<f32>(d.x - c.x, d.x - b.x);
            base = d.x;
            offset = f - 1.0;
        }
        s.x = base + dot(rise, offset);
        // Sparse sites lose roots before they lose the height of the stand.
        var cut_weight = 0.15;
        if TRIAL_FOREST_FLOOR != 0u {
            let canopy = smoothstep(0.10, 0.65, s.w);
            let grass_edge = smoothstep(0.03, 0.48, s.y);
            s.y = mix(s.y, min(1.0, s.y * 1.68 + 0.10 * smoothstep(0.0, 0.06, s.y)), canopy);
            s.z *= mix(0.38, 1.0, grass_edge);
            cut_weight += 0.69 * canopy;
        }
        s.z = 1.0 - cut_weight * (1.0 - s.z);
        if TRIAL_FOREST_FLOOR != 0u {
            s.z *= mix(0.35, 1.0, smoothstep(0.02, 0.38, s.y));
        }
        slope = rise / field.spacing;
    }
    var inner = 1.0;
    if field.patches.w == 0.0 { inner = inside(place); }
    let normal = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
    // Between a sample at the foot of a wall and one on top of it the map only knows a steep slope, and nothing grows in the air.
    return Ground(s.x, s.y * inner * grows(normal.y), s.z * mix(0.4, 1.0, inner) * tall_in(place), s.w, normal);
}
/// Where the grass of a meadow grows well, from 0 to 1 and 0.5 on average: in patches as large as `field.patches` says, with smaller
/// ones along their edges.
fn thrives(place: vec2<f32>, layer: u32) -> f32 {
    let at = place * field.patches.x;
    return smoothstep(0.25, 0.75, 0.68 * noise(at, layer) + 0.32 * noise(at * 2.9 + 17.0, layer));
}
/// How tall grass is at a place because of these patches, as a share of what it grows to.
fn tall_in(place: vec2<f32>) -> f32 {
    if field.patches.x <= 0.0 { return 1.0; }
    if field.patches.w > 0.0 {
        let stand = 0.77 * tall_meadow(place) + 0.23 * hills(aslant(place) * vec2<f32>(1.9, 0.75));
        return mix(0.78, 1.10, smoothstep(0.13, 0.84, stand));
    }
    return 1.0 - field.patches.y * (1.0 - thrives(place, 98u));
}
/// How dry a meadow is at a place, from 0 to 1 and 0.5 on average. Short grass is mostly the drier one, but not everywhere.
fn dry_in(place: vec2<f32>) -> f32 { return clamp(mix(1.0 - thrives(place, 98u), thrives(place, 99u), 0.45), 0.0, 1.0); }
/// What the colour of a meadow is multiplied by at a place: greener than it is on average, or yellower and lighter.
fn hue_in(place: vec2<f32>) -> vec3<f32> {
    // The streamed meadow already took its hue from the material.
    if field.patches.w > 0.0 || field.patches.x <= 0.0 || field.patches.z <= 0.0 { return vec3<f32>(1.0); }
    return mix(vec3<f32>(1.0), mix(LUSH, 2.0 - LUSH, dry_in(place)), field.patches.z);
}
/// The other end lies as far on the other side of 1, so a meadow with patches is as light as one without.
const LUSH = vec3<f32>(0.62, 0.92, 0.85);
/// 0 at the edge of the field and 1 where it is whole. It doesn't end in a line.
fn inside(place: vec2<f32>) -> f32 {
    let low = place - field.origin;
    let high = vec2<f32>(field.size - 1u) * field.spacing - low;
    let away = vec4<f32>(low.x, high.x, low.y, high.y) / max(field.soft, vec4<f32>(1.0e-3));
    let nearest = min(min(away.x, away.y), min(away.z, away.w));
    if nearest >= 1.0 { return 1.0; }
    return smoothstep(0.0, 1.0, 1.5 * nearest - 0.5 * hills(place * 1.3));
}

/// The colour of the ground at a place, how much of it is known, and how much of it the grass on it takes.
struct Earth { color: vec3<f32>, known: f32, gives: f32 }
/// Grass on concrete or gravel stays green, or it would look like straw.
fn gives_color(color: vec3<f32>, kind: f32) -> f32 {
    let most = max(max(color.r, color.g), color.b);
    let least = min(min(color.r, color.g), color.b);
    let colorful = smoothstep(0.15, 0.35, 1.0 - least / max(most, 1.0e-4));
    return select(select(0.0, colorful, kind == GIVES_UNLESS_GREY), 1.0, kind == GIVES_ALWAYS);
}
/// `covers` is how many metres of the ground a pixel has.
fn earth_at(place: vec3<f32>, covers: f32, density: f32) -> Earth {
    if field.earths == 0u { return Earth(vec3<f32>(0.0), 0.0, 0.0); }
    let change = drift(drift_at(place), covers);
    let last = vec2<f32>(field.size - 1u);
    let at = clamp((place.xz - field.origin) / field.spacing, vec2<f32>(0.0), last);
    let cell = floor(at);
    let f = at - cell;
    var sum = vec4<f32>(0.0);
    var gives = 0.0;
    let n = field.size.x * field.size.y;
    let under_start = n + select(0u, (n + 31u) >> 5u, field.patches.w > 0.0);
    for (var i = 0u; i < 4u; i++) {
        let side = vec2<f32>(f32(i & 1u), f32(i >> 1u));
        let p = vec2<u32>(min(cell + side, last));
        let index = p.y * field.size.x + p.x;
        let number = (samples[under_start + (index >> 2u)] >> ((index & 3u) * 8u)) & 255u;
        if number >= field.earths { continue; }
        let found = earth_colors[number];
        if found.a < 0.0 { continue; }
        let much = mix(1.0 - f, f, side);
        let kind = floor(found.a / EARTH_STEP);
        sum += much.x * much.y * vec4<f32>(found.rgb * max(1.0 + (found.a - kind * EARTH_STEP) * change, vec3<f32>(0.0)), 1.0);
        gives += much.x * much.y * gives_color(found.rgb, kind);
    }
    var color = sum.rgb / max(sum.a, 1.0e-4);
    if field.patches.w > 0.0 {
        color *= meadow_color(place.xz, covers, density);
    }
    return Earth(color, sum.a, gives);
}
/// The mean of the picture that a material has, times its colour.
@compute @workgroup_size(16)
fn cs_grass_earths(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= field.earths { return; }
    let earth = earths[id.x];
    // Nobody has found what lies there.
    if earth.material >= arrayLength(&materials) {
        earth_colors_out[id.x] = vec4<f32>(0.0, 0.0, 0.0, -1.0);
        return;
    }
    let material = materials[earth.material];
    let map = material.base_color_map;
    // The last level of a picture may have more than one texel.
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < 16u; i++) {
        let uv = (vec2<f32>(f32(i & 3u), f32(i >> 2u)) + 0.5) * 0.25;
        sum += sample_map(COLOR_MAP, map, uv, vec2<f32>(0.25, 0.0), vec2<f32>(0.0, 0.25), vec4<f32>(1.0)).rgb;
    }
    let tint = select(unpack4x8unorm(earth.tint).rgb, vec3<f32>(1.0), earth.tint == 0u);
    let waits = (map & 0x8000u) != 0u && !has_map(map);
    earth_colors_out[id.x] = vec4<f32>(sum / 16.0 * material.base_color.rgb * tint, select(clamp(material.reserved.z, 0.0, 0.9 * EARTH_STEP) + f32(earth.gives) * EARTH_STEP, -1.0, waits));
}

/// Metres that something counts as away which is here for the camera. Without perspective its place says nothing about that.
fn away_from(here: vec3<f32>) -> f32 { return length(here + field.eye.xyz); }
/// How large a pixel is there.
fn pixel_at(distance: f32) -> f32 {
    let whole = view.viewport.y * length(vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y));
    return 2.0 * select(distance, 1.0, (view.flags & VIEW_ORTHO) != 0u) / whole;
}
/// How much of what makes it grass is gone at a distance: its shade, its own colour and the way it bends the light.
fn settled(distance: f32) -> f32 { return smoothstep(0.4, 0.9, distance / field.reach); }
/// From a few metres on a blade is smaller than what the eye tells apart, and a meadow becomes a surface: each blade has more of
/// the ground's normal and less shade of its own.
fn settles_on_ground(distance: f32, steep: f32) -> f32 {
    if field.patches.w == 0.0 { return settled(distance); }
    return max(settled(distance), 1.0 - resolved_grass(distance, steep));
}

fn softened(distance: f32) -> f32 { return max(0.6 * smoothstep(3.0, 30.0, distance), settled(distance)); }
/// The colours at the root and at the tip of grass on such ground, and that of the ground where it gives one. `even` is what
/// the ground's has to be multiplied by, so that a meadow of many blades is as light as the ground.
///
/// `follows` is how much a meadow becomes the ground from afar. One whose colour somebody has chosen stays as it is on any ground.
fn follows(earth: Earth) -> f32 { return earth.gives * clamp((1.0 - field.own.y) / 0.7, 0.0, 1.0); }
struct Colors { low: vec3<f32>, high: vec3<f32>, bare: vec3<f32> }
const TRIAL_FOREST_FLOOR = 0u;

// Retain variations from the soil and the blade, but a short living
// shoot under trees is green even when the bed beneath it is dry litter.
fn wood_blade(color: vec3<f32>, stand: f32) -> vec3<f32> {
    if TRIAL_FOREST_FLOOR == 0u || field.patches.w <= 0.0 { return color; }
    let shade = smoothstep(0.12, 0.52, stand);
    let value = dot(color, vec3<f32>(0.21, 0.72, 0.07));
    return mix(color, value * vec3<f32>(0.49, 0.69, 0.23), shade);
}

fn colors_on(earth: Earth, even: vec3<f32>) -> Colors {
    let own = mix(vec2<f32>(1.0), field.own, earth.gives);
    let low = mix(earth.color * even, field.root, own.x);
    let high = mix(earth.color * even, field.tip.rgb, own.y);
    return Colors(low, high, mix(mix(low, high, 0.6), earth.color, follows(earth)));
}
/// The colours in the patches of a meadow. What the ground gives has them too, so they go on behind the last blade.
fn hued(colors: Colors, place: vec2<f32>) -> Colors {
    let hue = hue_in(place);
    return Colors(colors.low * hue, colors.high * hue, colors.bare * hue);
}
/// How many blades there are at a distance, as a share of `field.blades`. It ends at 0, so the last blades go before the grass does.
/// More than all of them are only near by, because further away they hide each other anyway.
const FALL = 1.25;
fn amount_at(distance: f32) -> f32 {
    return mix(field.tip.w, min(field.amount, 1.0), smoothstep(field.full, select(2.0, 4.0, field.amount > 1.0) * field.full, distance));
}
const TRIAL_GRASS_PIXELS = 1u;
const TRIAL_WOOD_LIGHT = 0u;
// Keep the same roots as the field thins. The bundle count uses the
// nearest possible foot, so this factor must never increase with range.
fn resolved_roots(distance: f32) -> f32 {
    if TRIAL_GRASS_PIXELS == 0u || field.patches.w == 0.0 { return 1.0; }
    let span = pixel_at(distance) / max(0.0001, field.blade_width);
    return 1.0 - 0.54 * smoothstep(0.87, 2.35, span);
}

fn kept(distance: f32) -> f32 {
    let share = amount_at(distance) * pow(min(field.full / max(distance, 0.01), 1.0), FALL);
    return share * (1.0 - smoothstep(0.8, 1.0, distance / field.reach)) * resolved_roots(distance);
}
/// Square metres of blade over a square metre of ground. Those that stay grow wider, so it is the same at every distance.
fn cover(here: Ground, distance: f32) -> f32 {
    // With more blades near by there is as much more of it there as `made` has for an amount.
    var more = 1.0;
    if field.tip.w > field.amount { more = pow(amount_at(distance) / field.amount, 0.25); }
    // The four shoots share a root. Shorter outer shoots and gaps
    // between them let more light through than four upright blades.
    let area = select(1.0, 2.8, field.patches.w > 0.0);
    return area * here.density * here.tall * field.blades * field.made.y * more * field.blade_width * field.blade_height * 0.75;
}

// A blade sees the same sky gaps as the soil, plus the diffuse light
// returned by the leaves between it and the sky. Apply the blade's own
// occlusion afterwards, so that its tip stays brighter than its root.
fn blade_sky(stand: f32) -> f32 {
    let sky = stand_sky(stand);
    if TRIAL_WOOD_LIGHT == 0u || field.patches.w == 0.0 || (view.flags & VIEW_LANDSCAPE_SKY) == 0u { return sky; }
    return mix(sky, sqrt(sky), 0.44 * stand);
}
/// What a square metre of blade takes of what goes straight through it: of the sun, of the sky, and of what the eye sees.
const TAKEN = vec3<f32>(0.5, 1.2, 0.5);
/// How the light falls off in grass: `x + y * exp(-..)` for the sun, and the same with `z` and `w` for the sky.
///
/// No blade throws a shadow of its own, so this is all that they take from each other and from the ground. But the colour of
/// ground is that of its picture with all the shade between its own blades, and so are colours that somebody has chosen. So the
/// light of what the eye sees is 1 on average, and only spread anew: the tips have more of it than the ground and the depth less.
/// How much of the depth is seen depends on how steep one looks into it. `depth` is the blade over a square metre in all, `steep`
/// the cosine to the normal of the ground, and `soft` is 1 where there is no more shade to be seen.
fn shade_in(depth: f32, steep: f32, soft: f32, sky: f32) -> vec4<f32> {
    let seen = TAKEN.z / max(steep, 0.05);
    let lost = vec2<f32>(TAKEN.x * field.slant, TAKEN.y);
    let bottom = exp(-(seen + lost) * depth);
    let mean = seen / (seen + lost) * (1.0 - bottom) + bottom;
    // Under a low sun the tips would be white otherwise.
    let strong = min(vec2<f32>(1.0 - soft), 0.8 * mean / max(1.0 - mean, vec2<f32>(1.0e-3)));
    let by = strong / mean;
    return vec4<f32>(1.0 - strong.x, by.x, vec2<f32>(1.0 - strong.y, by.y) * sky);
}
/// The light under so much blade. `x` darkens the colour, which is for sun and sky, `y` is the share of the sky on top of that,
/// and `z` is what is left of the sun's mirror image. Under a low sun `x` stays above that, or nothing would be left for the sky.
fn light_under(blade: f32, shade: vec4<f32>) -> vec3<f32> {
    let left = exp(-vec2<f32>(TAKEN.x * field.slant, TAKEN.y) * blade);
    let sun = shade.x + shade.y * left.x;
    let sky = shade.z + shade.w * left.y;
    let both = max(sun, 0.5 * sky);
    return vec3<f32>(both, min(sky / both, 1.0), mix(left.x, 1.0, shade.x));
}
/// The last parameter of a leaf, see shade.wgsl: its class, and how much of what it mirrors is lost in the shade.
fn leaf_with(sun: f32) -> f32 { return f32(FOLIAGE | (u32((1.0 - sun) * 15.0 + 0.5) << 4u)) / 255.0; }
/// What a meadow mirrors of the sky and the sun where a pixel has many blades. Upright ones hide the most of that from each other, and
/// level ground does not. So without this a slope became pale where the last blades are, and nearly white against the sun.
const MIRRORS = 0.25;
fn mirrors_at(distance: f32) -> f32 { return mix(1.0, MIRRORS, smoothstep(4.0, 25.0, distance) * field.eye.w); }
/// How much darker a meadow is than its ground because one sees into it. More blades hide more of what lies in the light, and what is
/// left is greener. Measured on the same hill with blades and without, for 0.6, 1 and 2 times the blades.
fn deep(here: Ground) -> vec3<f32> {
    return vec3<f32>(0.945, 0.955, 0.89) - vec3<f32>(0.127, 0.117, 0.183) * min(field.amount * here.density, 2.5);
}
/// What grows close to the ground between the blades. Each kind has patches of its own, and they run into each other.
const CLOVER = 0u; const PLANTAIN = 1u; const LYING = 2u;
struct Leaf {
    kind: u32,
    long: f32, wide: f32,             // metres
    high: f32,                        // of its highest place
    tilt: f32,
}
fn leaf_of(root: vec2<f32>, a: vec3<f32>, b: vec3<f32>, tall: f32) -> Leaf {
    let where_ = noise(root * 0.8, 88u) + 0.35 * (b.z - 0.5);
    let size = 0.75 + 0.5 * b.x;
    var leaf = Leaf(CLOVER, 0.055 * size, 0.055 * size, 0.02 + 0.05 * b.y, 0.6 * (b.z - 0.5));
    if where_ > 0.45 { leaf = Leaf(PLANTAIN, 0.13 * size, 0.04 * size, 0.02 + 0.035 * b.y, 0.0); }
    if where_ > 0.66 { leaf = Leaf(LYING, 0.2 * size, 0.011 * size, 0.008 + 0.03 * b.y, 0.0); }
    // On a lawn they are as small as its blades.
    let small = min(tall / 0.25, 1.0);
    leaf.long *= small; leaf.wide *= mix(small, 1.0, 0.3); leaf.high *= small;
    return leaf;
}
/// Where the middle of a leaf goes, along its way and up. A leaf of clover hangs on a stalk that nobody sees, one of a
/// plantain comes out of the ground and bends down again, and an old blade lies there.
fn leaf_curve(leaf: Leaf, t: f32) -> vec2<f32> {
    if leaf.kind == CLOVER { return vec2<f32>(leaf.long * (t - 0.5), leaf.high + leaf.tilt * leaf.long * (t - 0.5) - 0.5 * leaf.long * (t - 0.5) * (t - 0.5)); }
    if leaf.kind == PLANTAIN { return vec2<f32>(leaf.long * t, leaf.high * t * (3.2 - 2.6 * t)); }
    return vec2<f32>(leaf.long * (t - 0.5), leaf.high * (0.3 + 2.0 * t * (1.0 - t)));
}
/// How wide a leaf is along its way. That of clover has a lobe on each side and one ahead.
fn leaf_width(kind: u32, t: f32) -> f32 {
    if kind == CLOVER {
        if field.patches.w > 0.0 { return 0.55 + 0.45 * sin(3.1415927 * t); }
        if DETAIL == 0u { return select(select(select(select(0.18, 1.0, t > 0.1), 0.5, t > 0.3), 0.66, t > 0.5), 0.5, t > 0.7); }
        return select(0.6, 0.95, t > 0.1 && t < 0.5);
    }
    if kind == PLANTAIN {
        if field.patches.w > 0.0 { return 0.62 + 0.38 * sin(3.1415927 * t); }
        if DETAIL == 2u { return 0.9; }
        return 0.12 + 0.88 * sin(3.1415927 * pow(t, 0.8));
    }
    return 1.0 - 0.7 * t * t;
}
fn blades_of(share: f32) -> u32 { return u32(ceil(share * field.blades)); }

/// The numbers from 0 to `many`, those next to `middle` first and then to both sides of it.
fn outwards(at: i32, middle: i32, many: i32) -> i32 {
    let m = clamp(middle, 0, many - 1);
    let both = min(m, many - 1 - m);
    if at <= 2 * both { return m + select(-(at / 2), (at + 1) / 2, (at & 1) == 1); }
    return select(many - 1 - at, at, m == both);
}

/// The card finishes the groups of a dispatch in any order it likes, and that is the order of the list. So there is a dispatch for
/// each of a few rings around the camera, the nearest one first. Blades that are drawn later are hidden by those before them.
@compute @workgroup_size(8, 8)
fn cs_grass(@builtin(global_invocation_id) id: vec3<u32>) {
    let ring = max(id.x, id.y) / 8u;
    if ring < part.y || ring >= part.z || any(id.xy >= field.squares) { return; }
    let eye = vec2<i32>(floor(view.camera_pos.xz - field.eye.xz)) - field.start;
    let many = vec2<i32>(field.squares);
    let square = field.start + vec2<i32>(outwards(i32(id.x), eye.x, many.x), outwards(i32(id.y), eye.y, many.y));
    let corner = vec2<f32>(square);
    let first = (corner - field.origin) / field.spacing;
    let last = (corner + 1.0 - field.origin) / field.spacing;
    if any(last < vec2<f32>(0.0)) || any(first > vec2<f32>(field.size - 1u)) { return; }
    // The samples under the square and around it.
    var low = 1.0e9; var high = -1.0e9; var density = 0.0;
    let steps = min(vec2<i32>(ceil(last)) - vec2<i32>(floor(first)), vec2<i32>(8));
    for (var y = 0; y <= steps.y; y++) {
        for (var x = 0; x <= steps.x; x++) {
            let s = sample_at(vec2<i32>(floor(first)) + vec2<i32>(x, y));
            low = min(low, s.x); high = max(high, s.x); density = max(density, s.y);
        }
    }
    if density <= 0.0 { return; }
    let tall = field.blade_height * 1.5;
    let middle = vec3<f32>(corner.x + 0.5, 0.5 * (low + high + tall), corner.y + 0.5) - view.camera_pos;
    // Blades lean over the edge of their square by up to their height, and the wind carries them further.
    let over = tall * select(1.0, 1.5, max(view.detail.z, view.detail.w) > 0.0);
    let extent = vec3<f32>(0.5 + over, 0.5 * (high - low + tall), 0.5 + over);
    for (var i = 0u; i < 5u; i++) {
        let plane = view.planes[i];
        if dot(plane.xyz, middle) + plane.w < -dot(abs(plane.xyz), extent) { return; }
    }
    let nearest = length(max(abs(middle + field.eye.xyz) - extent, vec3<f32>(0.0)));
    if nearest >= field.reach { return; }
    // Its roots are all in the square and on the ground, however far the blades lean out of it.
    let below = vec3<f32>(middle.x, 0.5 * (low + high) - view.camera_pos.y, middle.z);
    let root = length(max(abs(below + field.eye.xyz) - vec3<f32>(0.5, 0.5 * (high - low), 0.5), vec3<f32>(0.0)));
    let count = (blades_of(kept(root)) + BUNDLE - 1u) / BUNDLE;
    if count == 0u { return; }
    // In a meadow every shoot has finished folding at its root's
    // distance. The lower bound lets a square change strips only then.
    let range = select(nearest, root, field.patches.w > 0.0);
    let detail = select(select(2u, 1u, range < BENDS.y), 0u, range < BENDS.x);
    let place = atomicAdd(&draws[detail * 5u + 1u], count);
    if place + count > field.rooms[detail + 1u] - field.rooms[detail] {
        atomicSub(&draws[detail * 5u + 1u], count);
        return;
    }
    let packed = (u32(square.x) & 0xffffu) | (u32(square.y) << 16u);
    for (var i = 0u; i < count; i++) { bundles_out[field.rooms[detail] + place + i] = vec2<u32>(packed, i); }
}

struct Blade {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,     // camera-relative
    @location(1) normal: vec3<f32>,
    @location(2) up: f32,                 // 0 at the root and 1 at the tip
    @location(3) @interpolate(flat) settled: f32,
    @location(4) under: f32,              // square metres of blade above here, over a square metre
    @location(5) blown: vec3<f32>,        // from here to where the wind had it in the last frame
    @location(6) @interpolate(flat) low: vec3<f32>,     // the colour at the root and at the tip
    @location(7) @interpolate(flat) high: vec3<f32>,
    @location(8) @interpolate(flat) shade: vec4<f32>,
    @location(9) rib: vec2<f32>,          // signed distance from the midrib and width at this bend
}
/// How far the wind has carried a tip off. It bends the blade and doesn't make it longer, so the tip comes down.
fn tip_in_wind(root: vec2<f32>, phase: u32, height: f32, before: bool) -> vec3<f32> {
    let off = carried(root, phase, 0.6 * height, 0.1 * height, before);
    return off - vec3<f32>(0.0, 0.5 * dot(off, off) / max(height, 1.0e-4), 0.0);
}

/// What is the same for all corners of a blade. `BLADE` stands beside the kinds of `Leaf`, and nothing grows where it is `GONE`.
const BLADE = 3u; const GONE = 4u; const SEED_HEAD = 5u;
struct Grown {
    kind: u32,
    foot: vec3<f32>,                  // camera-relative
    normal: vec3<f32>,                // of the ground
    turn: f32,                        // of its way, in whole turns
    long: f32, high: f32, wide: f32,  // metres. Of a blade how far its tip leans, how tall it is and half its width at the root
    tilt: f32,
    tall: f32,                        // how tall the grass is here
    cover: f32,
    blown: vec3<f32>,                 // how far the wind has carried off its tip, now and in the last frame
    blown_before: vec3<f32>,
    low: vec3<f32>, light: vec3<f32>, // its colours at the root and at the tip
    shade: vec4<f32>,
}
fn gone() -> Grown {
    let o = vec3<f32>(0.0);
    return Grown(GONE, o, o, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, o, o, o, o, vec4<f32>(0.0));
}
fn square_of(bundle: vec2<u32>) -> vec2<i32> { return vec2<i32>(bitcast<i32>(bundle.x << 16u) >> 16u, bitcast<i32>(bundle.x) >> 16u); }

/// One of the blades of a bundle.
fn blade_of(bundle: vec2<u32>, of_bundle: u32) -> Grown {
    let square = square_of(bundle);
    let number = bundle.y * BUNDLE + of_bundle;
    let seed = vec2<u32>(square);
    var a = chances(vec3<u32>(seed, number * 2u));
    let b = chances(vec3<u32>(seed, number * 2u + 1u));
    // Of each eight blades some are leaves, so a field has as large a share of them at every distance.
    let streamed = field.patches.w > 0.0;
    let is_leaf = f32((number + select(0u, 4u, streamed)) & 7u) < field.made.x;
    if is_leaf && !streamed {
        // Those of the same eight are near each other, and those of a plantain come out of one root.
        let plant = chances(vec3<u32>(seed, (number >> 3u) + 0x10000u));
        let rosette = noise((vec2<f32>(square) + plant.xy) * 0.8, 88u) > 0.45;
        a = vec3<f32>(select(a.xy, plant.xy, rosette), select(a.z, plant.z, rosette));
    }
    let root = vec2<f32>(square) + a.xy;
    // The blade is at least as far away as its root is on a map, so one that would be gone there needs no ground.
    let turn_of = (f32(number) + 0.5) / field.blades;
    if turn_of >= kept(length(root - view.camera_pos.xz + field.eye.xz)) { return gone(); }
    let ground_here = ground(root);
    let foot = vec3<f32>(root.x, ground_here.height, root.y) - view.camera_pos;
    let distance = away_from(foot);
    // The blade shrinks into the ground as its turn comes.
    let share = kept(distance);
    let alive = clamp((share - turn_of) / (0.15 * share + 1.0e-6), 0.0, 1.0);
    if alive <= 0.0 || a.z >= ground_here.density || ground_here.tall < 0.02 { return gone(); }

    // Let patches a few hand spans across share a gap between roots.
    // Per-root jitter breaks up the margin without moving it with the eye.
    let woodland = streamed && TRIAL_FOREST_FLOOR != 0u && ground_here.stand > 0.12;
    var shade = 0.0;
    if woodland {
        shade = smoothstep(0.12, 0.52, ground_here.stand);
        let colony = noise(root * 1.65, 721u);
        let edge = smoothstep(0.02, 0.33, colony + 0.24 * (b.y - 0.5) - 0.15 * shade);
        if a.z > ground_here.density * (0.35 + 0.65 * edge) { return gone(); }
    }
    var it = gone();
    it.foot = foot;
    it.normal = ground_here.normal;
    it.tall = field.blade_height * ground_here.tall;
    if woodland { it.tall *= 0.64 + 0.68 * smoothstep(0.08, 0.73, noise(root * 1.65, 721u)); }
    it.cover = cover(ground_here, distance);
    let steep = abs(dot(normalize(foot), ground_here.normal));
    let far = settles_on_ground(distance, steep);
    let earth = earth_at(foot + view.camera_pos, pixel_at(distance) / max(steep, 0.05), ground_here.density);
    var colors = rained_on(hued(colors_on(earth, EVEN), root), earth.gives, foot + view.camera_pos, ground_here.normal);
    if streamed {
        colors.bare *= stand_mean(ground_here.density);
        colors.low = wood_blade(colors.low, ground_here.stand);
        colors.high = wood_blade(colors.high, ground_here.stand);
        colors.bare = wood_blade(colors.bare, ground_here.stand);
    }
    it.shade = shade_in(it.cover, steep, max(softened(distance), far), blade_sky(ground_here.stand));
    // Woodland already has broad leaves in the understory meshes.
    if is_leaf && !woodland {
        let leaf = leaf_of(root, a, b, it.tall);
        it.kind = leaf.kind;
        it.long = leaf.long * alive;
        it.high = leaf.high * alive;
        it.wide = leaf.wide * alive * pow(clamp(share, 0.02, 1.0), -0.5);
        if streamed { it.wide = min(it.wide, 0.085 * alive); }
        it.tilt = leaf.tilt;
        // The leaves of one root go to all sides.
        it.turn = select(b.y, a.x * 7.0 + f32(number & 7u) / max(field.made.x, 1.0) + 0.12 * b.y, leaf.kind == PLANTAIN);
        // Little wind comes down here.
        let phase = u32(b.x * 64.0);
        it.blown = tip_in_wind(root, phase, 0.5 * leaf.high, false);
        it.blown_before = tip_in_wind(root, phase, 0.5 * leaf.high, true);
        var tone = vec3<f32>(0.72, 1.0, 0.85);
        if leaf.kind == PLANTAIN { tone = vec3<f32>(0.95, 1.12, 0.7); }
        if leaf.kind == LYING { tone = mix(vec3<f32>(1.0), DRY * vec3<f32>(1.35, 1.1, 1.1), 0.3 + 0.7 * b.z); }
        let base = mix(colors.low, colors.high, 0.75) * tone * (0.75 + 0.45 * b.x);
        it.low = mix(base * 0.8, colors.bare, far);
        it.light = mix(base * 1.1, colors.bare, far);
        return it;
    }
    it.kind = BLADE;
    // Clumps of a third of a metre have a height and a way to lean of their own, or a meadow looks mown.
    let clump = tuft_seed(vec2<i32>(floor(root * 3.0)));
    it.high = field.blade_height * (0.55 + 0.5 * b.x + 0.45 * clump.x) * alive * mix(0.5, 1.0, ground_here.density) * ground_here.tall;
    // Fine shoots grow between older clumps and a few long dry stems
    // protrude above the stand. The choice is fixed to each root.
    let is_short = streamed && fract(17.0 * b.y + 3.0 * b.x) < 0.12 + 0.11 * clump.y;
    if streamed {
        it.high = it.tall * alive * (0.86 + 0.20 * b.x + 0.17 * clump.x);
        if is_short { it.high *= select(0.81, 0.44 + 0.33 * b.z, TRIAL_FOREST_FLOOR != 0u); }
    }
    if streamed && !is_short && b.z > 1.0 - 0.30 * (0.022 + 0.062 * clump.y) && ground_here.tall > 0.48 {
        it.kind = SEED_HEAD;
        it.high *= 1.28 + 0.47 * clump.z;
    }
    it.turn = select(b.y + clump.y * 0.6, clump.y + 0.19 * (b.y - 0.5), streamed);
    it.long = it.high * (0.2 + 0.6 * b.z * clump.z);
    if it.kind == SEED_HEAD { it.long *= 0.38; }
    // Those that stay cover for the ones that have gone, and none is thinner than about a pixel.
    it.wide = max(field.blade_width * pow(clamp(share, 0.02, 1.0), -0.75), pixel_at(distance) * 0.9) * 0.5;
    if streamed {
        // At grazing angles a single wide triangle would cover a whole tuft.
        // The power above already widens strips by three quarters
        // of the change in density. Let the width limit follow part
        // of that change too, while keeping individual tips narrow.
        let fraction = resolved_roots(distance);
        let limit = (0.014 + 0.43 * pixel_at(distance)) * inverseSqrt(fraction);
        it.wide = min(it.wide, limit) * sqrt(alive);
        it.wide *= projected_width(distance, steep);
        if is_short { it.wide *= 0.85; }
        if TRIAL_FOREST_FLOOR != 0u { it.wide *= 1.0 - 0.22 * smoothstep(0.18, 0.72, ground_here.stand); }
    }
    // A gust goes over the meadow. Each clump sways by itself in it.
    let phase = u32(clump.z * 64.0) + u32(b.x * 10.0);
    it.blown = tip_in_wind(root, phase, it.high, false);
    it.blown_before = tip_in_wind(root, phase, it.high, true);
    // Some clumps, some patches of a few metres and here and there a blade are yellower.
    let patches = 0.5 + 0.5 * sin(root.x * 0.9 + 2.0 * sin(root.y * 0.6));
    var dry = min(0.45 * clump.y + 0.35 * patches + select(0.0, 0.6, b.z > 0.94), 1.0);
    if streamed && TRIAL_FOREST_FLOOR != 0u {
        dry *= 1.0 - smoothstep(0.09, 0.45, ground_here.stand);
    }
    let look = mix(vec3<f32>(1.0), DRY, dry) * (0.75 + 0.35 * clump.x + 0.2 * (b.x - 0.5));
    it.low = mix(colors.low * look, colors.bare, far);
    it.light = mix(colors.high * look, colors.bare, far);
    if streamed {
        let tips = select(vec3<f32>(0.81, 0.87, 0.87), vec3<f32>(0.54, 0.78, 0.63), is_short);
        it.low *= mix(vec3<f32>(0.68, 0.76, 0.71), vec3<f32>(1.0), far);
        it.light *= mix(tips, vec3<f32>(1.0), far);
    }
    if woodland {
        let near = shade * (1.0 - far);
        let warmth = 0.68 * clump.x + 0.32 * b.x;
        let tip = mix(vec3<f32>(1.12, 1.27, 0.78), vec3<f32>(1.78, 1.58, 0.65), warmth);
        it.low *= mix(vec3<f32>(1.0), vec3<f32>(0.66, 0.69, 0.43), near);
        it.light *= mix(vec3<f32>(1.0), tip, near);
        it.wide *= 1.0 - 0.27 * near;
    }
    if it.kind == SEED_HEAD {
        it.light = mix(vec3<f32>(0.36, 0.242, 0.071) * look, it.light, max(far, smoothstep(6.0, 28.0, distance)));
    }
    return it;
}

/// A `Grown` in 64 bytes. Its lengths have 11 bits, so of a blade half a metre tall a corner is a tenth of a millimetre off.
struct Packed { words: array<vec4<u32>, 4> }
fn packed(it: Grown) -> Packed {
    let turn = u32(fract(it.turn) * 65536.0) & 0xffffu;
    // No grass grows where the ground is steeper than 60 degrees, so its normal goes up.
    return Packed(array<vec4<u32>, 4>(
        vec4<u32>(bitcast<vec3<u32>>(it.foot), it.kind | (turn << 16u)),
        vec4<u32>(pack2x16snorm(it.normal.xz), pack2x16float(vec2<f32>(it.long, it.high)), pack2x16float(vec2<f32>(it.wide, it.tilt)), pack2x16float(vec2<f32>(it.tall, it.cover))),
        vec4<u32>(pack2x16float(it.blown.xy), pack2x16float(vec2<f32>(it.blown.z, it.blown_before.x)), pack2x16float(it.blown_before.yz), pack2x16float(it.low.rg)),
        vec4<u32>(pack2x16float(vec2<f32>(it.low.b, it.light.r)), pack2x16float(it.light.gb), pack2x16float(it.shade.xy), pack2x16float(it.shade.zw)),
    ));
}
fn unpacked(it: Packed) -> Grown {
    let a = it.words[0]; let b = it.words[1]; let c = it.words[2]; let d = it.words[3];
    let flat_ = unpack2x16snorm(b.x);
    let length_ = unpack2x16float(b.y); let width = unpack2x16float(b.z); let grass = unpack2x16float(b.w);
    let blown = unpack2x16float(c.x); let both = unpack2x16float(c.y); let low = unpack2x16float(d.x);
    return Grown(
        a.w & 7u, bitcast<vec3<f32>>(a.xyz), vec3<f32>(flat_.x, sqrt(max(1.0 - dot(flat_, flat_), 0.0)), flat_.y), f32(a.w >> 16u) / 65536.0,
        length_.x, length_.y, width.x, width.y, grass.x, grass.y,
        vec3<f32>(blown, both.x), vec3<f32>(both.y, unpack2x16float(c.z)),
        vec3<f32>(unpack2x16float(c.w), low.x), vec3<f32>(low.y, unpack2x16float(d.y)),
        vec4<f32>(unpack2x16float(d.z), unpack2x16float(d.w)),
    );
}

/// A bit for each blade that is kept.
var<workgroup> living: atomic<u32>;
var<workgroup> place_of: u32;
/// Works out each blade of a bundle once, for all of its corners. What is gone or out of the picture isn't kept.
@compute @workgroup_size(32)
fn cs_grass_blades(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let room = field.rooms[part.x];
    let bundle = bundles[room + group.x];
    let it = blade_of(bundle, index);
    var seen = it.kind != GONE;
    if seen {
        // How far it reaches from its foot. A leaf lies along ground of up to 60 degrees, and none is narrower than about a pixel.
        let reach = 1.3 * it.high + 2.0 * it.long + max(it.wide, pixel_at(away_from(it.foot))) + length(it.blown);
        for (var i = 0u; i < 5u; i++) { seen = seen && dot(view.planes[i].xyz, it.foot) + view.planes[i].w >= -reach; }
    }
    if seen { atomicOr(&living, 1u << index); }
    workgroupBarrier();
    let all = atomicLoad(&living);
    if index == 0u {
        let many = countOneBits(all);
        var first = NONE;
        if many > 0u {
            let next = atomicAdd(&taken, many);
            if next + many <= arrayLength(&kept_out) {
                first = next;
                lists_out[room + atomicAdd(&kept_draws[part.x * 5u + 1u], 1u)] = vec2<u32>(next, many);
            } else {
                lists_out[field.rooms[part.x + 1u] - 1u - atomicAdd(&kept_draws[part.x * 5u + 16u], 1u)] = bundle;
            }
        }
        place_of = first;
    }
    let first = workgroupUniformLoad(&place_of);
    // They keep their order, so that two at the same depth are drawn the same way round in each frame.
    if seen && first != NONE { kept_out[first + countOneBits(all & ((1u << index) - 1u))] = packed(it); }
}

/// Use a function because Metal rejects a struct constant.
fn nowhere() -> Blade {
    return Blade(vec4<f32>(2.0, 2.0, 0.0, 1.0), vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), 0.0, 0.0, 0.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec4<f32>(0.0), vec2<f32>(0.0));
}
/// Of a blade: how many times it bends, and how many corners it has.
fn bends_of() -> u32 {
    let bends = select(select(0u, 2u, DETAIL == 1u), 4u, DETAIL == 0u);
    let meadow = select(select(0u, 1u, DETAIL == 1u), 5u, DETAIL == 0u);
    return select(bends, meadow, field.patches.w > 0.0);
}

// The projected area of a standing blade increases at grazing angles.
// In an aerial view that would put a ring around the point beneath the
// eye. Divide by the projected length, allowing for the lean of the tip.
fn projected_width(distance: f32, steep: f32) -> f32 {
    let above = smoothstep(4.0, 16.0, distance * steep);
    let projected = sqrt(1.16 - min(1.0, steep * steep));
    return mix(1.0, 0.4 * steep / projected, above);
}

// The same four tall shoots are present at every bend count. A turn relative
// to the root keeps the fan irregular and fixed to the world in motion.
fn shoot_of(root: Grown, blade: u32) -> Grown {
    if field.patches.w == 0.0 || blade == 0u { return root; }
    var it = root;
    let n = f32(blade);
    let h = fract(13.7 * root.turn + 0.618 * n);
    let size = 0.69 + 0.30 * h;
    it.turn += n * 0.236 + 0.09 * h;
    if it.kind == SEED_HEAD {
        it.kind = BLADE;
        it.high *= 0.68;
        it.long *= 1.9;
        it.light = mix(it.light, it.low * 2.0, 0.71);
    }
    it.high *= size;
    it.long *= 0.89 + 0.51 * (1.0 - h);
    it.wide *= 0.88 + 0.21 * h;
    it.light *= vec3<f32>(0.77 + 0.47 * h, 0.86 + 0.28 * h, 1.08 - 0.25 * h);
    it.blown *= size;
    it.blown_before *= size;
    return it;
}

// See SHOOTS in mod.rs. The short growth disappears before the
// nearest strip ends. Its foot rests on the tangent plane of the root.
fn shoots_at_root() -> u32 {
    return select(1u, select(4u, 6u, DETAIL == 0u), field.patches.w > 0.0);
}

fn shoot_corner(root: Grown, blade: u32, step: u32) -> Blade {
    if blade < 4u { return corner_of(shoot_of(root, blade), step); }
    let distance = away_from(root.foot);
    if distance >= 2.599 { return nowhere(); }
    let growth = 1.0 - smoothstep(1.45, 2.6, distance);
    let seed = fract(vec3<f32>(13.7, 47.9, 5.3) * root.turn + f32(blade) * vec3<f32>(0.47, 0.31, 0.61));
    let offset = (seed.xy - 0.5) * 0.21;
    var it = root;
    it.foot += vec3<f32>(offset.x, -dot(root.normal.xz, offset) / max(root.normal.y, 0.1), offset.y);
    it.turn = seed.z;
    it.blown *= 0.09 * growth;
    it.blown_before *= 0.09 * growth;
    it.kind = BLADE;
    it.high = root.tall * (0.11 + 0.23 * seed.y) * growth;
    it.long = it.high * (0.32 + 0.63 * seed.x);
    it.wide = (0.004 + 0.004 * seed.z) * growth;
    it.light = mix(root.low, root.light, 0.58);
    if TRIAL_FOREST_FLOOR == 0u && seed.x < 0.28 {
        it.kind = LYING;
        it.long = (0.09 + 0.14 * seed.z) * growth;
        it.high = (0.009 + 0.018 * seed.y) * growth;
        it.wide = (0.008 + 0.008 * seed.z) * growth;
        it.light = vec3<f32>(0.16, 0.093, 0.032) * (0.7 + 0.5 * seed.y);
        it.low = it.light * 0.68;
    }
    return corner_of(it, step);
}

// Two diverging fans stand for a clump. At each step they cover a wider
// patch. Their roots stay on the terrain triangle as the camera moves.
fn tuft_corner(vertex: u32, tier: u32) -> Blade {
    let step_size = field.patches.w * f32(1u << tier);
    let spacing = select(step_size, ceil(step_size), tier == 2u);
    let width = max(1u, u32(ceil(f32(field.size.x - 1u) * field.spacing / spacing)));
    let index = vertex / 6u;
    let cell = vec2<u32>(index % width, index / width);
    let seed = vec2<u32>(vec2<i32>(floor(field.origin / spacing))) + cell;
    let a = chances(vec3<u32>(seed, 132u + tier));
    let root = field.origin + spacing * (vec2<f32>(cell) + 0.04 + 0.92 * a.xy);
    let start = field.bands[tier];
    let end = field.bands[tier + 1u];
    let delta = root - view.camera_pos.xz + field.eye.xz;
    if dot(delta, delta) >= end * end { return nowhere(); }
    let here = ground(root);
    if a.z >= here.density * min(field.amount, 1.0) { return nowhere(); }
    let foot = vec3<f32>(root.x, here.height, root.y) - view.camera_pos;
    let distance = away_from(foot);
    // The same fade on adjacent scales keeps the mean area covered.
    let fade = smoothstep(0.75 * start, start, distance) - smoothstep(0.75 * end, end, distance);
    if fade <= 0.0 { return nowhere(); }
    let side = select(-1.0, 1.0, vertex % 6u >= 3u);
    let b = chances(vec3<u32>(seed, 197u + tier));
    let tip = vertex % 3u == 2u;
    let t = select(0.0, 1.0, tip);
    let edge = select(-1.0, 1.0, vertex % 3u == 1u);
    // Turn the fan across the wind. A random turn remains in calm air.
    let along = vec2<f32>(way_at(0u, 0, false)) / 1023.0;
    let angle = 6.2831853 * b.x + side * 0.47;
    let across = normalize(vec2<f32>(cos(angle), sin(angle)) + 0.54 * vec2<f32>(-along.y, along.x));
    let bend = vec2<f32>(-across.y, across.x);
    let growth = sqrt(fade);
    // The ground carries the mass. Only narrow wisps project beyond it.
    // Widening these in proportion to the area would leave dark wedges.
    let steep = abs(dot(normalize(foot), here.normal));
    // At a crest the far clumps project against the sky. Keep their
    // silhouettes even at a grazing angle, where the mass lies edge on.
    let rim = (1.0 - smoothstep(0.13, 0.53, steep)) * smoothstep(87.0, 248.0, distance);
    let width_scale = mix(projected_width(distance, steep), 0.86, rim);
    let spread = min((0.18 + 0.11 * rim) * spacing, 1.6 * pixel_at(distance)) * growth * width_scale;
    let height = field.blade_height * here.tall * growth * (0.79 + 0.42 * b.y + side * 0.12 + 0.55 * rim);
    let base = across * spread * (0.5 * edge + 0.24 * side);
    let lean = across * (0.36 * side) + bend * (0.58 * b.y - 0.29);
    let offset = mix(base, lean * height, t);
    let rise = -dot(here.normal.xz, offset) / max(here.normal.y, 0.5);
    var wind = vec3<f32>(0.0);
    var motion = vec3<f32>(0.0);
    if tip {
        // Nearby fans bend with the same gust. Their tips flutter apart.
        let phase = u32(6.0 * b.x);
        wind = tip_in_wind(root, phase, height, false);
        motion = tip_in_wind(root, phase, height, true) - wind;
    }
    let position = foot + vec3<f32>(offset.x, rise + mix(-0.06 * height, height, t), offset.y) + wind;
    let normal = normalize(here.normal + vec3<f32>(bend.x, 0.0, bend.y) * (0.29 * side) + 0.42 * wind);
    var mean = mix(field.root, field.tip.rgb, 0.6);
    if field.earths > 0u && earth_colors[0].a >= 0.0 { mean = earth_colors[0].rgb; }
    let tint = mean * meadow_color(root, pixel_at(distance), here.density) * stand_mean(here.density);
    let colors = rained_on(Colors(tint, tint, tint), 1.0, foot + view.camera_pos, here.normal);
    // The exposed tips match the lit grass. The roots sit in the same
    // dark gaps as the relief of the surface behind the last clump.
    let color = wood_blade(colors.bare, here.stand) * (0.88 + 0.19 * b.z);
    return Blade(view.view_proj * vec4<f32>(position, 1.0), position, normal, t, 1.0, 0.0, motion,
        0.74 * color, 1.06 * color, vec4<f32>(1.0, 0.0, blade_sky(here.stand), 0.0), vec2<f32>(0.0));
}

/// A corner of a blade that is worked out for it alone.
@vertex
fn vs_grass(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Blade {
    if DETAIL == 3u { return tuft_corner(vertex, instance); }
    let corners = bends_of() * 2u + 3u;
    // Where blades are kept these are the bundles for which there was no room.
    let is_left = field.made.w > 0.0;
    let detail = min(DETAIL, 2u);
    let at = select(field.rooms[detail] + instance, field.rooms[detail + 1u] - 1u - instance, is_left);
    let blade = vertex / corners;
    let shoots = shoots_at_root();
    var it = blade_of(bundles[at], blade / shoots);
    if it.kind == GONE { return nowhere(); }
    // A bundle may find room in one frame and none in the next, and nobody may see that.
    if is_left { it = unpacked(packed(it)); }
    return shoot_corner(it, blade % shoots, vertex % corners);
}
/// A corner of a blade that is kept.
@vertex
fn vs_grass_kept(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Blade {
    let corners = bends_of() * 2u + 3u;
    let found = bundles[field.rooms[DETAIL] + instance];
    let blade = vertex / corners;
    let shoots = shoots_at_root();
    let number = blade / shoots;
    if number >= found.y { return nowhere(); }
    return shoot_corner(unpacked(kept_blades[found.x + number]), blade % shoots, vertex % corners);
}

// Collapse pairs of corners onto the *same* root and knee as the next
// strip. That leaves zero-area triangles between the surviving ones.
// Position, width, normal, wind and shade all use the resulting parameter.
// The two short shoots have already gone by the time the square changes.
fn meadow_bend(it: Grown, t: f32, distance: f32) -> f32 {
    let phase = fract(it.turn * 13.7);
    // A stalk keeps a knot on the spindle even with only one bend.
    let knee = select(0.5, 0.74, it.kind == SEED_HEAD);
    if DETAIL == 0u {
        let fold = smoothstep(2.15 + 0.65 * phase, BENDS.x - 0.55 * (1.0 - phase), distance);
        return mix(t, select(0.0, knee, t > 0.25), fold);
    }
    return knee * (1.0 - smoothstep(12.0 + 3.0 * phase, BENDS.y - 2.0 * (1.0 - phase), distance));
}

fn corner_of(it: Grown, step: u32) -> Blade {
    // Two corners a bend, and one at the tip. `corners` of mod.rs makes triangles of them.
    let bends = bends_of();
    let last = bends * 2u + 2u;
    let level = step / 2u;
    var t = f32(level) / f32(bends + 1u);
    if step >= last { t = 1.0; }
    let edge = select(1.0, -1.0, (step & 1u) == 0u) * select(1.0, 0.0, step >= last);
    let angle = it.turn * 6.2831853;
    let facing = vec3<f32>(cos(angle), 0.0, sin(angle));
    let side = vec3<f32>(-facing.z, 0.0, facing.x);
    let distance = away_from(it.foot);
    let eye = normalize(it.foot);
    let far = settles_on_ground(distance, abs(dot(eye, it.normal)));
    let soft = max(softened(distance), far);
    let meadow = field.patches.w > 0.0;
    if meadow && level > 0u && step < last {
        t = meadow_bend(it, t, distance);
    }
    if it.kind < BLADE { return corner_of_leaf(it, t, edge, facing, side, distance, eye, far, soft); }

    // A quadratic curve from the root over a knee to the tip.
    let knee = vec3<f32>(0.0, it.high * 0.75, 0.0) + facing * it.long * 0.15;
    let tip = vec3<f32>(0.0, it.high - it.long * 0.25, 0.0) + facing * it.long + it.blown;
    let curve = knee * 2.0 * t * (1.0 - t) + tip * t * t;
    let along = normalize(knee * 2.0 * (1.0 - 2.0 * t) + tip * 2.0 * t);
    // At arm's length each part of a fan resolves into a narrow leaf.
    // Keep its full projected area once the four shoots blend together.
    let near = select(0.0, 1.0 - smoothstep(0.36, 1.76, distance), meadow);
    var wide = it.wide * (1.0 - 0.6 * t * t);
    if it.kind == SEED_HEAD {
        // A thin stalk with a spindle of pale seeds at its last bend.
        wide = it.wide * mix(0.16, 0.64, smoothstep(0.58, 0.8, t));
    }
    wide *= 1.0 - near * (0.56 + 0.15 * t);
    // Seen from the edge a blade turns its face a little, so that it never becomes a line.
    let thin = abs(dot(normalize(cross(side, vec3<f32>(0.0, 1.0, 0.0))), eye));
    let across = normalize(side + normalize(cross(vec3<f32>(0.0, 1.0, 0.0), eye) + 1.0e-5) * sign(dot(side, cross(vec3<f32>(0.0, 1.0, 0.0), eye)) + 1.0e-5) * 0.7 * (1.0 - thin));
    // A little of it is in the ground, or the end of one that leans would be seen.
    let sunk = vec3<f32>(0.0, 0.06 * it.high * max(0.0, 1.0 - 6.0 * t), 0.0);
    let twist = near * t * (1.7 * fract(it.turn * 9.13) - 0.85);
    let ribbon = normalize(across + facing * twist);
    let position = it.foot + curve - sunk + ribbon * (edge * wide);
    // The blade is curved across too, and its light is mostly that of the ground it stands on.
    let own = normalize(cross(ribbon, along));
    let front = own * select(1.0, -1.0, dot(own, eye) > 0.0);
    let normal = normalize((front + ribbon * (edge * (0.5 + 0.33 * near))) * (1.0 - soft) + it.normal);
    let rib = select(vec2<f32>(0.0), vec2<f32>(edge, abs(edge)), meadow && it.kind == BLADE);
    // A short blade stands deep between the others up to its tip.
    let under = it.cover * max(1.0 - t * it.high / it.tall, 0.0);
    return Blade(view.view_proj * vec4<f32>(position, 1.0), position, normal, t, far, under,
        (it.blown_before - it.blown) * t * t, it.low, it.light, it.shade, rib);
}
/// The same of a leaf close to the ground.
fn corner_of_leaf(it: Grown, t: f32, edge: f32, facing: vec3<f32>, side: vec3<f32>, distance: f32, eye: vec3<f32>, far: f32, soft: f32) -> Blade {
    let leaf = Leaf(it.kind, it.long, it.wide, it.high, it.tilt);
    // They lie along the ground, however steep it is.
    let up_along = -dot(it.normal.xz, facing.xz) / it.normal.y;
    let up_across = -dot(it.normal.xz, side.xz) / it.normal.y;
    let at = leaf_curve(leaf, t);
    let next = leaf_curve(leaf, t + 0.05) - leaf_curve(leaf, t - 0.05);
    let along = normalize(facing * next.x + vec3<f32>(0.0, next.y + up_along * next.x, 0.0));
    let across = normalize(side + vec3<f32>(0.0, up_across, 0.0));
    let wide = max(it.wide * leaf_width(it.kind, t), pixel_at(distance) * 0.9 * (1.0 - t)) * 0.5;
    let sway = select(select(0.0, t * t, it.kind == PLANTAIN), 1.0, it.kind == CLOVER);
    let position = it.foot + facing * at.x + vec3<f32>(0.0, at.y + up_along * at.x, 0.0) + across * (edge * wide) + it.blown * sway;
    let own = normalize(cross(across, along));
    let front = own * select(1.0, -1.0, own.y < 0.0);
    // The sides of a leaf are up and its middle is a furrow, apart from an old blade.
    let furrow = select(-0.35, 0.3, it.kind == LYING);
    let normal = normalize((front + across * (edge * furrow)) * (1.0 - soft) + it.normal * 0.6);
    let under = it.cover * clamp(1.0 - at.y / it.tall, 0.0, 1.0);
    return Blade(view.view_proj * vec4<f32>(position, 1.0), position, normal, t, far, under,
        (it.blown_before - it.blown) * sway, it.low, it.light, it.shade, vec2<f32>(0.0));
}

@vertex
fn vs_grass_ground(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
struct Fallen { @location(0) color: vec4<f32>, @location(1) params: vec4<f32> }
/// Even noise between 0 and 1, by a random number for each whole place.
fn noise(at: vec2<f32>, layer: u32) -> f32 {
    let cell = floor(at);
    let f = at - cell;
    let s = f * f * (3.0 - 2.0 * f);
    let i = vec2<i32>(cell);
    let a = chances(vec3<u32>(vec2<u32>(i), layer)).x;
    let b = chances(vec3<u32>(vec2<u32>(i + vec2<i32>(1, 0)), layer)).x;
    let c = chances(vec3<u32>(vec2<u32>(i + vec2<i32>(0, 1)), layer)).x;
    let d = chances(vec3<u32>(vec2<u32>(i + vec2<i32>(1, 1)), layer)).x;
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}
/// Old blades that lie one way, about half a centimetre wide.
fn strands(place: vec2<f32>, way: vec2<f32>, layer: u32) -> f32 {
    return noise(vec2<f32>(dot(place, way) * 16.0, dot(place, vec2<f32>(-way.y, way.x)) * 170.0), layer);
}
/// Tufts from afar, of a few pixels each, so that a meadow behind the last blade isn't as smooth as paint. `covers` is how many
/// metres of the ground a pixel has. Larger ones take over bit by bit, so that nothing jumps when somebody comes closer.
fn tufts(place: vec2<f32>, covers: f32) -> f32 {
    let level = log2(max(3.0 * covers, 0.15));
    let size = exp2(floor(level));
    return mix(noise(place / size, 97u), noise(place / (2.0 * size), 97u), fract(level));
}
/// What is left of the sun beside grass and on things that stand in it, 1 without the switch `grass_shade`. No blade is drawn into a
/// shadow map. So a few steps go towards the sun, and each adds the blade that stands there. `fine` is 1 where a blade is larger
/// than a pixel. There the shade is in streaks, as from single blades.
fn left_beside(at: vec3<f32>, fine: f32) -> f32 {
    let to_sun = field.sun.xyz;
    if field.sun.w <= 0.0 || to_sun.y <= 0.02 { return 1.0; }
    // From here on the light is above the tallest blades of level ground. Under a low sun that would be far away.
    let tall = 1.2 * field.blade_height;
    let way = min(tall / to_sun.y, 6.0 * tall);
    var blade = 0.0;
    for (var i = 0u; i < 6u; i++) {
        let p = at + to_sun * (way * (f32(i) + 0.5) / 6.0);
        let here = ground(p.xz);
        if here.density <= 0.0 { continue; }
        // Most of a blade is near its root, see `cover`.
        let height = field.blade_height * here.tall * mix(0.5, 1.0, here.density);
        let up = (p.y - here.height) / height;
        if up < -0.5 || up >= 1.0 { continue; }
        blade += cover(here, away_from(p - view.camera_pos)) / height * 2.0 * (1.0 - max(up, 0.0)) * way / 6.0;
    }
    if blade <= 0.0 { return 1.0; }
    let across = normalize(vec2<f32>(-to_sun.z, to_sun.x) + vec2<f32>(1.0e-6, 0.0));
    var streaks = 0.5;
    if fine > 0.0 { streaks = noise(vec2<f32>(dot(at.xz, across) * 45.0, dot(at.xz, vec2<f32>(across.y, -across.x)) * 4.0 + at.y * 4.0), 96u); }
    let left = exp(-TAKEN.x * blade * mix(1.0, 2.0 * streaks, 0.8 * fine));
    // The sky is still there, so it never gets darker than this.
    return mix(1.0, max(left, 0.35), field.sun.w);
}
/// The colour of what lies there and how much of it is mixed in, and what it is made of, which is 0 where most is still the ground.
struct Lies { color: vec4<f32>, params: vec4<f32> }
fn made_of(light: vec3<f32>, distance: f32) -> vec4<f32> {
    return vec4<f32>(film(1.0), light.y, 0.0, leaf_with(light.z * mirrors_at(distance)));
}
/// Where grass is dense, old blades cover the ground, and little light comes down to them. Between them stays what was there.
/// The normal is that of the ground.
fn fallen_at(at: vec4<f32>) -> Lies {
    let z = textureLoad(depth, vec2<u32>(at.xy), 0);
    let there = view.inv_view_proj * vec4<f32>(at.xy * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), max(z, 1.0e-9), 1.0);
    let p = there.xyz / there.w;
    // The side of a step or of a wall has the right height somewhere, but nothing lies on it.
    let faces = cross(dpdx(p), dpdy(p));
    let level = grows(abs(faces.y) / max(length(faces), 1.0e-12));
    if z <= 0.0 || (level <= 0.0 && (PART == 1u || field.sun.w <= 0.0)) { discard; }
    let distance = away_from(p);
    let far = distance / field.reach;
    if far >= field.made.z { discard; }
    let place = p.xz + view.camera_pos.xz;
    let here = ground(place);
    // Strands that are smaller than a pixel would flicker.
    let pixel = pixel_at(distance);
    let fine = 1.0 - smoothstep(0.002, 0.006, pixel);
    // How much of it lies here: between the blades, and not on a stone or a table that stands among them.
    var there_is = 0.0; var much = 0.0; var lying = 0.5;
    let above = abs(p.y + view.camera_pos.y - here.height) / (0.4 * field.blade_height);
    if level > 0.0 && here.density > 0.0 && above < 1.0 {
        much = level * cover(here, distance) * (1.0 - smoothstep(0.5, 1.0, above));
        let hidden = (1.0 - exp(-2.5 * much) - 0.12) / 0.88;
        // With less than an eighth there is never the half that the second part asks for.
        if hidden > select(0.0, 0.125, PART == 1u) {
            if fine > 0.0 {
                // None of them is straight. Those on top hide the darker ones under them, or the two would look woven.
                let bent = place + 0.09 * vec2<f32>(noise(place * 4.0, 94u), noise(place * 4.0, 95u));
                let top = strands(bent, vec2<f32>(0.9, 0.436), 92u);
                let below = strands(bent, vec2<f32>(0.42, 0.907), 93u);
                lying = mix(0.5, mix(0.65 * below, top, smoothstep(0.4, 0.55, top)), fine);
            }
            // Where the grass ends the strands end one by one. From further away there are only patches of them, which have no edge.
            var limit = 0.5;
            if pixel < 0.1 { limit = mix(0.02 + 0.96 * mix(noise(place * 11.0, 91u), 1.0 - lying, 0.5), 0.5, smoothstep(0.03, 0.1, pixel)); }
            let soft = mix(0.35, 0.08, fine);
            there_is = smoothstep(limit - soft, limit + soft, hidden) * smoothstep(0.0, 0.25, hidden);
        }
    }
    let steep = abs(dot(normalize(p), here.normal));
    let earth = earth_at(p + view.camera_pos, pixel / max(steep, 0.05), here.density);
    // Where the blades end, the ground keeps their colour for a while, or a slope behind a green meadow would be brown. That is
    // so for ground that gives them its colour too: only its mean is in them, and its picture would show where they end.
    let meadow = field.eye.w;
    let keeps = mix(1.0 - follows(earth), 1.0, meadow) * step(1.001, field.made.z);
    let ends = smoothstep(mix(1.0, max(0.7 * field.made.z, 1.0), meadow), max(field.made.z, 1.001), far);
    if TRIAL_FOREST_FLOOR != 0u && field.patches.w > 0.0 {
        there_is *= smoothstep(0.22, 0.68, here.density) * (1.0 - 0.87 * smoothstep(0.09, 0.54, here.stand));
    }
    there_is *= mix(1.0, keeps * (1.0 - ends), smoothstep(0.8, 1.0, far));
    if PART == 1u {
        if there_is <= 0.5 { discard; }
        // The alpha of the colour is how much of a metal it is.
        let light = light_under(much, shade_in(cover(here, distance), steep, softened(distance), stand_sky(here.stand)));
        return Lies(vec4<f32>(0.0), made_of(light, distance));
    }
    // The strands have their shade already. What is seen of the ground between them gets it here.
    var beside = 1.0;
    let near = 1.0 - settled(distance);
    if there_is < 1.0 && field.sun.w > 0.0 && near > 0.0 {
        // The side that is turned away from the sun is dark by itself.
        let out = faces / max(length(faces), 1.0e-12) * select(1.0, -1.0, dot(faces, p) > 0.0);
        let turned = smoothstep(0.0, 0.2, dot(out, field.sun.xyz));
        if turned > 0.0 { beside = mix(1.0, left_beside(p + view.camera_pos, fine), turned * near); }
    }
    let whole = 1.0 - (1.0 - there_is) * sqrt(beside);
    if whole <= 0.0 { discard; }
    if there_is <= 0.0 { return Lies(vec4<f32>(0.0, 0.0, 0.0, whole), vec4<f32>(0.0)); }
    let bright = 0.55 + 0.8 * lying;
    let gone = settled(distance);
    let light = light_under(much, shade_in(cover(here, distance), steep, softened(distance), stand_sky(here.stand)));
    let colors = rained_on(hued(colors_on(earth, 1.0 / DRY), place), earth.gives, p + view.camera_pos, here.normal);
    var color = mix(mix(colors.low, colors.high, 0.3) * DRY * bright, colors.bare, gone) * light.x;
    if meadow > 0.0 && gone > 0.0 {
        let depth = deep(here);
        color *= mix(vec3<f32>(1.0), depth * (0.88 + 0.24 * tufts(place, pixel / sqrt(max(steep, 0.05)))), meadow * gone);
    }
    color = wood_blade(color, here.stand);
    let mixed_in = vec4<f32>(sqrt(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0))) * (there_is / whole), whole);
    if PART == 2u && there_is > 0.5 { return Lies(mixed_in, made_of(light, distance)); }
    return Lies(mixed_in, vec4<f32>(0.0));
}
@fragment
fn fs_grass_ground(@builtin(position) at: vec4<f32>) -> Fallen {
    let it = fallen_at(at);
    return Fallen(it.color, it.params);
}

/// The class of leaves in shade.wgsl, and how much of the light behind a blade comes out in front.
const FOLIAGE = 5u;
const THROUGH = 0.5;
/// What the colour of a dry blade is to that of a green one.
const DRY = vec3<f32>(1.45, 1.05, 0.8);
/// Blades on average are this much darker and yellower than their colour, by `DRY` and the shade of each.
const EVEN = 1.0 / (0.925 * vec3<f32>(1.19, 1.02, 0.915));
struct Written {
    @location(0) color: vec4<f32>,
    @location(1) normal: u32,
    @location(2) params: vec4<f32>,
    @location(3) emissive: vec4<f32>,
    @location(4) motion: u32,
}
@fragment
fn fs_grass(in: Blade) -> Written {
    let n = normalize(in.normal);
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    let light = light_under(in.under, in.shade);
    // The two halves catch the light differently. Filter the pale ridge
    // along their fold as the tip narrows to a single pixel.
    let width = fwidth(in.rib.x);
    var fold = 1.0;
    if in.rib.y > 0.001 && width < 0.46 * in.rib.y {
        let u = in.rib.x / in.rib.y;
        let pixel = width / in.rib.y;
        let raised = 1.0 - smoothstep(0.018, 0.092 + pixel, abs(u));
        let rim = smoothstep(0.82, 1.0, abs(u));
        let halves = 0.13 * clamp(u * 7.0, -1.0, 1.0);
        fold += (1.0 - smoothstep(0.06, 0.46, pixel)) * (0.26 * raised + 0.12 * rim + halves - 0.027);
    }
    let color = clamp(mix(in.low, in.high, in.up) * (light.x * fold), vec3<f32>(0.0), vec3<f32>(1.0));
    var out: Written;
    // The layout of shade.wgsl. A blade is a leaf and lets light through, or a meadow against the sun would be black.
    out.color = vec4<f32>(sqrt(color), 0.0);
    out.normal = pack2x16snorm(select(folded, p, n.z >= 0.0));
    // The blades around it stand before the bright sky near the horizon, which is most of what an upright blade mirrors.
    // Far ones that stand against the sun were a pale band before the ground behind them, so with a meadow that goes on they keep less.
    let away = away_from(in.position);
    var clear = mix(mix(0.6, 1.0, in.settled), mix(0.6, 0.4, smoothstep(8.0, 30.0, away)), field.eye.w);
    if field.patches.w > 0.0 { clear *= 0.42; }
    var through = THROUGH * (1.0 - in.settled);
    if TRIAL_WOOD_LIGHT != 0u && field.patches.w > 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
        // Transmit some of the diffuse light on the reverse side even
        // where many stems share a pixel under the trees.
        let sheltered = 1.0 - smoothstep(0.06, 0.30, light.y);
        through = mix(through, mix(0.44, 0.72, in.up), sheltered);
    }
    out.params = vec4<f32>(film(mix(0.6, 0.9, in.settled)), light.y, through, leaf_with(light.z * light.z * clear * mirrors_at(away)));
    out.emissive = vec4<f32>(0.0);
    let before = in.position + in.blown + view.camera_pos - view.prev_camera_pos;
    out.motion = pack2x16float(motion_from(vec4<f32>(before, 1.0), vec4<f32>(in.position, 1.0)));
    return out;
}
