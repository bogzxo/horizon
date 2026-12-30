// views.wgsl: what every pass that makes shadow pages knows. Goes after common.wgsl.
//
// A "virtual page" is a place in the page table. The first 6 x 11 x 1,024 are the sun's, for six cameras with
// ten levels of 32 x 32 pages each. A level's window moves with its camera, and the table wraps round, so a page
// keeps its place for as long as it is inside. The eleventh table of a camera is the spare one: when the sun moves, the
// next version of one level at a time is drawn there over a few frames, and then the two tables change places. Then come 256 views of local lights with 96 places each: 8 x 8
// pages, then from 64 on the same view with half the texels each way as 4 x 4, from 80 on as 2 x 2, and at 84 as one
// page. Every set of virtual pages is a mask of 2,880 words, and in the sun's part a word is one row.
//
// Pages are drawn for "aims": a level of the sun, or a level of a local light's view. The first 267 aims have the
// numbers of the views, the finest level of local ones, and after them come 256 for each coarser level.
//
// Things that moved a short time ago are "movers". A page they touch has its still part in a second, smaller atlas,
// "under" the movers. So when they move on, it is copied from there and only the movers are drawn again.
const TRIAL_CASTER_FADE = 0u;

// The two sides of a cell exchange must agree on the phase even when
// one is a grove and the other consists of individual trees. Leave
// terrain, rocks and authored instance data alone.
fn caster_phase(flags: u32, user: u32) -> u32 {
    if TRIAL_CASTER_FADE == 0u || (user & 0xffff8800u) != 0x53540000u ||
        (user & 0x3000u) == 0u || (flags & (INSTANCE_PART | INSTANCE_WHOLE)) != 0u { return 0u; }
    return user & 0x10eu;
}

struct PageView {                     // 112 bytes
    view_proj: mat4x4<f32>,           // relative to `origin` -> clip
    origin: vec3<f32>, lod_scale: f32,                       // in world space
    base: u32, side: u32,             // the first virtual page, pages a side
    wrap: vec2<u32>,                  // the column and row in the table of the window's first page
    kind: u32,                        // 0 sun, 1 local
    near: f32, range: f32,
    light: u32,                       // local light number, or f32 change in sun depth since the last frame
}
struct SunLevel {                     // 32 bytes
    moved: vec2<i32>,                 // pages the window went since the last frame
    inside: vec2<i32>,                // this window's first page, counted from twice that of the next level
    turned: u32,                      // 1 when the next level was drawn for another direction of the sun
    fixed_plants: u32, sway_capacity: u32, plant_scale: f32,
}
/// `candela` is below 0 in the second entry of a lamp that has moved, for the views that follow it. `source_radius` is below 0
/// for a lamp that is on its way somewhere.
struct MarkLight { position: vec3<f32>, range: f32, first: u32, count: u32, candela: f32, source_radius: f32 }
struct Shadows {
    frame: u32, slots: u32, columns: u32, rows: u32,         // of the atlas, in pages
    camera: u32, view_count: u32, light_count: u32, flags: u32,
    instance_count: u32, page_capacity: u32, moved_count: u32, range_count: u32,
    group_count: u32, page_limit: u32, under_columns: u32, under_rows: u32,   // of the atlas under the movers
    work_limit: u32, mark_step: u32, mark_at: vec2<u32>,       // which pixels say what pages they want
    spare_level: u32, spare_left: u32,                         // the level in the spare table, NO_LEVEL for none, and frames until it is used
    stamp: u32,                       // the renderer's number of this frame. `frame` stands still while the passes rest
    finish_in: u32,                   // frames until all pages have to be drawn, whatever the limits say, 0 for no hurry
    next_view: u32, next_count: u32,  // the views of a lamp that has moved and comes first
    plants: u32,                      // places for plants behind the slots
    gust_cells: f32,                  // how many 64ths of a cell of the gusts a metre has
    near_at: vec2<u32>,               // the first group of cs_mark_near
    moving_coarser: f32,              // levels that lamps on their way are drawn coarser
    fixed_budget: u32,                // 0 ordinary, 1 streamed with a cap, 2 streamed without a cap, 3 strict cap
    later: array<vec4<u32>, 2>,       // a bit for each view of a lamp that has moved and whose turn has not come
    levels: array<SunLevel, 11>,      // of the spare one `inside` is where the window of the next finer level begins in it
    view_of_table: array<vec4<u32>, 3>,
    views: array<vec4<u32>, 67>,      // the views in use, `view_count` numbers
    stale: array<vec4<u32>, 3>,       // a bit for each view that has to be drawn again as a whole
    ranges: array<vec4<u32>, 128>,    // instances that may have changed: two of (first, how many come before)
    lights: array<MarkLight, 256>,
    eye_scale: vec4<f32>,             // camera position and pixels per allowed metre at unit depth
    eye_limits: vec4<f32>,            // near plane, falloff, reach of the camera cut, debris cutoff (negative for orthographic)
    plant_keys: array<vec4<u32>, 34>, // 16 bits for each view, see `plant_key`. The smaller it is, the sooner its plants get a place
}
@group(0) @binding(0) var<uniform> page_views: array<PageView, 267>;
@group(0) @binding(1) var<uniform> shadows: Shadows;
/// Three masks with a bit a page: those drawn in this frame, those that want what is still, and those that want it in
/// the atlas under the movers.
@group(0) @binding(3) var<uniform> draw_mask: array<vec4<u32>, 2174>;
const DRAWN_ANY = 0u; const DRAWN_STILL = 720u; const DRAWN_UNDER = 1440u;

const FLAG_STRIPS = 128u;
const FLAG_SUN = 1u;
/// What is new in this frame counts as a mover from the start.
const FLAG_NEW_MOVE = 2u;
/// There may be movers, so the atlas under them is in use.
const FLAG_MOVERS = 4u;
/// Something may sway in the wind.
const FLAG_PLANTS = 8u;
/// Pages say what hides behind them, see hides.wgsl.
const FLAG_HIDES = 16u;
/// Pages were drawn from coarser shapes than they may be now, so all are drawn again. The old ones stay on show until then.
const FLAG_FINER = 32u;
/// What hides behind pages, as FLAG_HIDES has them say, is left out of finer ones.
const FLAG_LEAVES_HIDDEN = 64u;
/// How far plants reach out of their boxes, in parts of what a full weight moves. A stem and a branch hardly ever have all
/// of theirs at once.
const SWAY_REACH = 1.25;
fn sway_room_of(layout_bits: u32) -> f32 { return exp2(f32((layout_bits >> ROOM_SHIFT) & 31u) - 16.0) * SWAY_REACH; }

// Sun pages hold upright geometry. Only their displacement field reaches
// beyond that box. It uses the two weights in sways.wgsl, never leaf flutter.
// Bound every gust for the lifetime of the page, including a turn of the wind.
const TRIAL_SUN_SWAY_BOUNDS = 0u;
// A gust moves a point within a sphere. Adding its radius on all three
// axes and rotating the box twice inflates it. Use the least local pad
// that still covers the sphere on both orthographic axes of the sun.
fn projected_reach(aim: u32, tree: GpuInstance, reach: f32) -> f32 {
    if TRIAL_SUN_SWAY_BOUNDS < 2u { return reach; }
    let m = page_views[aim].view_proj;
    let x = abs(vec3<f32>(m[0].x, m[1].x, m[2].x));
    let y = abs(vec3<f32>(m[0].y, m[1].y, m[2].y));
    let span = to_world_extent(tree.world, vec3<f32>(1.0));
    let radius = reach * tree.max_scale;
    let need = max(length(x) / max(dot(x, span), 1.0e-20), length(y) / max(dot(y, span), 1.0e-20));
    return min(reach, radius * need * 1.0001);
}

fn field_reach(bits: u32, weights: u32, code: u32) -> f32 {
    let full = sway_room_of(bits);
    if code == 0u { return full; }
    let stem = f32((weights >> 7u) & 127u);
    let branch = f32((weights >> 14u) & 127u);
    // Each transverse component is at most half the branch swing.
    // sqrt(1 + 0.5² + 0.5²) < 1.225. The grid code rounds upwards.
    let weight = (stem + 1.225 * branch) / 127.0;
    return min(full, full * f32(code) * weight / (128.0 * SWAY_REACH));
}
/// From this bit of `flags` on: for how many frames a page keeps its place after a pixel wanted it.
const HOLD_SHIFT = 8u;
const FLAG_TRACE = 1u << 31u;
const PAGE = 128u;
const LEVELS = 10u; const LEVEL_PAGES = 1024u; const CAMERA_PAGES = 11264u;
/// The view of the spare table, and how many views come before those of lamps.
const SPARE = 10u; const SUN_VIEWS = 11u; const NO_LEVEL = 0xffffffffu;
const LOCAL_PAGES = 67584u; const LOCAL_STRIDE = 96u; const WHOLE = 84u;
const LOCAL_VIEWS = 256u;
/// Levels of a local view, and pages a side of the finest one.
const LOCAL_LEVELS = 4u; const LOCAL_SIDE = 8u;
const NOT_A_PAGE = 0xffffffffu;
/// Where the view's number starts in the `instance` of work items and visible clusters.
const VIEW_SHIFT = 20u;
/// The bit of a mover in there. Between the two is the aim.
const MOVER = 0x80000000u;
fn aim_in(instance: u32) -> u32 { return (instance & ~MOVER) >> VIEW_SHIFT; }
/// Workgroups in a row of a dispatch, whose sides must not pass 65,535.
const ROW = 32768u;

/// The number of an invocation in a dispatch of rows with 64 invocations a group.
fn number(group: vec3<u32>, local: u32) -> u32 { return (group.y * ROW + group.x) * 64u + local; }
fn is_drawn(mask: u32, page: u32) -> bool { return ((draw_mask[mask + page / 128u][page / 32u % 4u] >> (page % 32u)) & 1u) != 0u; }

fn wind_in_page(aim: u32) -> bool {
    if (shadows.flags & FLAG_PLANTS) == 0u { return false; }
    if aim >= SUN_VIEWS { return true; }
    return shadows.levels[aim].fixed_plants == 0u;
}
fn view_of_aim(aim: u32) -> u32 { return select(SUN_VIEWS + (aim - SUN_VIEWS) % LOCAL_VIEWS, aim, aim < SUN_VIEWS); }
/// 0 is the finest. The sun's levels are views of their own.
fn level_of_aim(aim: u32) -> u32 { return select((aim - SUN_VIEWS) / LOCAL_VIEWS, 0u, aim < SUN_VIEWS); }
fn aim_at(view: u32, level: u32) -> u32 { return view + level * LOCAL_VIEWS; }
/// Pages a side.
fn side_of(aim: u32) -> u32 { return select(LOCAL_SIDE >> level_of_aim(aim), 32u, aim < SUN_VIEWS); }
/// The first page of a level, counted from the view's first: 0, 64, 80 and 84.
fn level_start(level: u32) -> u32 { return (0x54504000u >> (level * 8u)) & 255u; }
fn local_level_of(at: u32) -> u32 { return u32(at >= 64u) + u32(at >= 80u) + u32(at >= 84u); }
/// The aim a virtual page is drawn for. `view` is the view it belongs to.
fn aim_of(view: u32, page: u32) -> u32 {
    if view < SUN_VIEWS { return view; }
    return aim_at(view, local_level_of(page - page_views[view].base));
}

/// The view a virtual page belongs to, or NOT_A_PAGE when it is another camera's.
fn view_of(page: u32) -> u32 {
    if page >= LOCAL_PAGES { return SUN_VIEWS + (page - LOCAL_PAGES) / LOCAL_STRIDE; }
    if page / CAMERA_PAGES != shadows.camera { return NOT_A_PAGE; }
    let table = page % CAMERA_PAGES / LEVEL_PAGES;
    return shadows.view_of_table[table / 4u][table % 4u];
}
/// The place of a page in its view: column, row and pages a side, which is 1 for the page with the whole view.
fn place_of(view: u32, page: u32) -> vec3<u32> {
    let at = page - page_views[view].base;
    if page_views[view].kind == 0u {
        return vec3<u32>((vec2<u32>(at % 32u, at / 32u) - page_views[view].wrap) & vec2<u32>(31u), 32u);
    }
    let level = local_level_of(at);
    let side = LOCAL_SIDE >> level;
    let inside = at - level_start(level);
    return vec3<u32>(inside % side, inside / side, side);
}
fn page_at(aim: u32, place: vec2<u32>) -> u32 {
    let view = view_of_aim(aim);
    if page_views[view].kind == 0u {
        let at = (place + page_views[view].wrap) & vec2<u32>(31u);
        return page_views[view].base + at.y * 32u + at.x;
    }
    let level = level_of_aim(aim);
    return page_views[view].base + level_start(level) + place.y * (LOCAL_SIDE >> level) + place.x;
}
/// The word of a mask that holds row `row` of an aim, and the bits of the columns from `lo` to `hi` in it.
fn row_bits(aim: u32, row: u32, lo: u32, hi: u32) -> vec2<u32> {
    let view = view_of_aim(aim);
    let span = (0xffffffffu >> (31u - (hi - lo))) << lo;
    let word = page_views[view].base / 32u;
    if page_views[view].kind == 0u {
        let wrap = page_views[view].wrap;
        return vec2<u32>(word + ((row + wrap.y) & 31u), (span << wrap.x) | (span >> ((32u - wrap.x) & 31u)));
    }
    let level = level_of_aim(aim);
    let start = level_start(level) + row * (LOCAL_SIDE >> level);
    return vec2<u32>(word + start / 32u, span << (start % 32u));
}

/// The pages of an aim that a box may touch. `any` is false for none.
struct Touched { lo: vec2<u32>, hi: vec2<u32>, any: bool }
/// From the box's texels in the view. One texel more on each side pays for rounding.
fn touched(aim: u32, lo: vec2<f32>, hi: vec2<f32>) -> Touched {
    let side = f32(side_of(aim) * PAGE);
    if any(hi + 1.0 < vec2<f32>(0.0)) || any(lo - 1.0 >= vec2<f32>(side)) { return Touched(vec2<u32>(0u), vec2<u32>(0u), false); }
    let last = vec2<f32>(side - 1.0);
    return Touched(vec2<u32>(clamp(lo - 1.0, vec2<f32>(0.0), last)) / PAGE, vec2<u32>(clamp(hi + 1.0, vec2<f32>(0.0), last)) / PAGE, true);
}
/// Active rows and columns reject whole groups, instances and nodes before visiting any page.
fn meets_strip(aim: u32, mask: u32, found: Touched) -> bool {
    let axes = draw_mask[2160u + aim];
    let span = (vec2<u32>(0xffffffffu) >> (vec2<u32>(31u) - (found.hi - found.lo))) << found.lo;
    let active_axes = select(axes.xy, axes.zw, mask == DRAWN_STILL) & span;
    if any(active_axes == vec2<u32>(0u)) { return false; }
    // The two projections can overlap the box at different pages. Test exact rows as well.
    let wrap = page_views[aim].wrap;
    let columns = (active_axes.x << wrap.x) | (active_axes.x >> ((32u - wrap.x) & 31u));
    let start = page_views[aim].base / 32u;
    var rows = active_axes.y;
    while rows != 0u {
        let word = start + ((firstTrailingBit(rows) + wrap.y) & 31u);
        rows &= rows - 1u;
        if (draw_mask[mask + word / 4u][word % 4u] & columns) != 0u { return true; }
    }
    return false;
}

fn all_of(aim: u32) -> Touched { return Touched(vec2<u32>(0u), vec2<u32>(side_of(aim) - 1u), true); }

/// Solid scans are outcrops outside every vegetation ring. A scan has
/// its origin on the wall. Include its radius when testing the reach so
/// that a large face crossing the limit still has one cut on all pages.
fn eye_cut(aim: u32, model: GpuInstance) -> bool {
    if aim >= SUN_VIEWS || (model.flags & (INSTANCE_WHOLE | INSTANCE_PART)) != 0u ||
        (model.user & 0xf800u) != 0x8000u || shadows.eye_limits.z <= 0.0 { return false; }
    let tag = model.user >> 16u;
    if tag != 0u && tag != 0x5354u { return false; }
    let p = vec3<f32>(model.world[0].w, model.world[1].w, model.world[2].w);
    return distance(p, shadows.eye_scale.xyz) <= shadows.eye_limits.z + model.max_scale;
}

/// Pages with half the texels each way are drawn from geometry with twice the error.
fn lod_scale_of(aim: u32, flags: u32, user: u32) -> f32 {
    var shift = level_of_aim(aim);
    var scale = page_views[view_of_aim(aim)].lod_scale;
    if aim < SUN_VIEWS {
        shift = draw_mask[2171u + aim / 4u][aim % 4u];
        // Only the streamed individual and group rings. A part or a
        // whole uses the same word for a distance or an instance number.
        let ring = (user >> 12u) & 3u;
        if (ring == 1u || ring == 2u) && (user & 0xc800u) == 0u &&
           (flags & (INSTANCE_PART | INSTANCE_WHOLE | INSTANCE_LEAVES)) == INSTANCE_LEAVES {
            scale *= shadows.levels[aim].plant_scale;
        }
    }
    return scale / f32(1u << shift);
}

/// Texels of an aim, y down. `beside` is true when the box reaches behind the light, so the rest is unknown. A box
/// that is wholly beside or behind what the view sees has no texels at all.
struct Footprint { lo: vec2<f32>, hi: vec2<f32>, nearest: f32, beside: bool }
fn footprint(aim: u32, center: vec3<f32>, extent: vec3<f32>) -> Footprint {
    let view = view_of_aim(aim);
    let m = page_views[view].view_proj;
    let texels = f32(side_of(aim) * PAGE);
    let middle = m * vec4<f32>(center - page_views[view].origin, 1.0);
    if page_views[view].kind == 0u {
        let reach = abs(m[0].xyz) * extent.x + abs(m[1].xyz) * extent.y + abs(m[2].xyz) * extent.z;
        let at = (middle.xy * vec2<f32>(0.5, -0.5) + 0.5) * texels;
        let half = reach.xy * 0.5 * texels;
        return Footprint(at - half, at + half, middle.z + reach.z, false);
    }
    let nothing = Footprint(vec2<f32>(1e30), vec2<f32>(-1e30), 0.0, false);
    var out = nothing;
    // How far even the nearest corner lies beyond the right, left, upper and lower side, and whether all are behind the
    // light. As four bools joined by `&` this made FXC drop the loop, and no box had texels in a lamp's view.
    var beyond = vec4<f32>(1e30);
    var behind = true;
    for (var i = 0u; i < 8u; i++) {
        let corner = extent * (vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u)) * 2.0 - 1.0);
        let clip = middle + m * vec4<f32>(corner, 0.0);
        beyond = min(beyond, vec4<f32>(clip.x, -clip.x, clip.y, -clip.y) - clip.w);
        if clip.w <= clip.z { out.beside = true; continue; }
        behind = false;
        let at = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * texels;
        out.lo = min(out.lo, at);
        out.hi = max(out.hi, at);
        out.nearest = max(out.nearest, clip.z / clip.w);
    }
    if behind || any(beyond > vec4<f32>(0.0)) { return nothing; }
    return out;
}
