// store.wgsl: what the shadow pages keep on the GPU, and lists of one run. Goes after views.wgsl. A pass has only
// the bindings it uses.
struct Slot {                         // a page of the atlas
    page: u32,                        // virtual page + 1, 0 for none
    used: u32,                        // the last frame somebody wanted it
    priority: u32,                    // the lower 8 bits, then 12 for its place under the movers + 1, 0 for none,
                                      // and 12 for the frame in which a pixel last wanted it
    state: u32,                       // SLOT_ bits, from bit 8 on its bucket in the order of eviction, and from
}                                     // bit 16 on for how many frames it has waited to be drawn
fn bucket_in(state: u32) -> u32 { return (state >> 8u) & 255u; }
fn priority_in(slot: Slot) -> u32 { return slot.priority & 255u; }
fn under_in(slot: Slot) -> u32 { return (slot.priority >> 8u) & 0xfffu; }
const NOT_UNDER = 0xfff000ffu;
struct CasterBox { center: vec3<f32>, kind: u32, extent: vec3<f32>, reason: u32 }
const BOX_STILL = 1u;                 // of something in the still part of pages that came or left
const BOX_MOVER = 2u;                 // where a mover is or was
const BOX_SETTLED = 4u;               // of a mover that belongs to the still part from now on
const BOX_PART = 8u;                  // around a part of a mesh, as its finest level is
const BOX_STEPS = 16u;                // from this bit on which steps of casters.wgsl the move has filled
struct Group {
    lo: vec3<f32>, changed: atomic<u32>,          // bit 0 for any change, and from bit 1 on the kinds of box
    hi: vec3<f32>, full: u32,                     // GROUP_ bits, 0 without a caster
}
const GROUP_FULL = 1u; const GROUP_MOVES = 2u;
/// Both keys 0: throws no shadow. `world` is where it stood when it last counted as moved, `number` that of its pose then, and `owed` has a
/// byte for each step of casters.wgsl.
struct Caster { center: vec3<f32>, key: u32, extent: vec3<f32>, key2: u32, world: mat3x4<f32>, owed: vec4<u32>, number: u32 }

@group(3) @binding(16) var<storage, read_write> state: array<atomic<u32>, 14593>;
@group(3) @binding(17) var<storage, read_write> masks: array<atomic<u32>>;
@group(3) @binding(18) var<storage, read_write> slots: array<Slot>;
@group(3) @binding(19) var<storage, read_write> orders: array<u32>;
/// `shadow_table` of shadow.wgsl. A page is in it only while what the atlas holds is right.
@group(3) @binding(20) var<storage, read_write> pages: array<u32>;
const LIGHT_BASE = 92160u;            // in `pages`, `SHADOW_LIGHT_BASE` of shadow.wgsl
const ANSWERS = 93185u;               // in `pages`, `SHADOW_ANSWERS` of shadow.wgsl
const SWAY_TABLE = 117761u;           // in `pages`, `SHADOW_SWAYS` of shadow.wgsl
const DEPTH_SHIFT = 123392u;          // f32 per slot, added to depth drawn with a previous origin
const SWAY_FIELDS = 127488u;           // in `pages`, `SHADOW_FIELDS` of shadow.wgsl
/// Behind the fields, with FLAG_HIDES: for each slot the page + 1 for which the rest holds, or 0, and then the farthest depth
/// in each of 16 x 16 cells.
const HIDE_CELLS = 16u; const HIDE_WORDS = 257u;
fn hides_at(slot: u32) -> u32 { return SWAY_FIELDS + 512u * shadows.plants + slot * HIDE_WORDS; }
@group(3) @binding(21) var<storage, read_write> pairs: array<u32>;
@group(3) @binding(22) var<storage, read_write> boxes: array<CasterBox>;
@group(3) @binding(23) var<storage, read_write> casters: array<Caster>;
@group(3) @binding(25) var<storage, read_write> groups: array<Group>;
@group(3) @binding(24) var<storage, read_write> args: array<vec4<u32>>;
/// For each instance the frame in which it last moved, + 1, or 0 for one that belongs to the still part of pages.
@group(3) @binding(26) var<storage, read_write> moves: array<u32>;

// Words of `state`. The first two, S_COARSER, S_ROUGH, S_MIXED, S_CALM, S_HURRY, S_SHOWN and the last three last from frame to frame, S_BOXES and S_JOINED are cleared once
// a frame, and the rest is cleared for each camera.
const S_BUDGET = 0u; const S_OVERFLOW = 1u; const S_BOXES = 2u;
const S_DRAWN = 3u; const S_BUSY = 4u; const S_REQUESTS = 5u; const S_USED = 6u;
const S_COARSER = 7u;                 // how many levels coarser lamps are asked for, an f32
const S_ROUGH = 8u;                   // a bit for each slot drawn while finer geometry was missing
const S_SLOT_COUNT = 136u; const S_SLOT_NEXT = 168u;         // + bucket
const S_ASK_COUNT = 200u; const S_ASK_NEXT = 224u;           // + priority
const S_AIM_BITS = 248u;              // a bit for each aim with a page to draw
const AIM_WORDS = 33u;
const S_PAIRS = 284u;                 // + bin
const S_TRIANGLES = 288u;             // + list
const S_UNREST = 292u;                // not 0 when the next frame may have something to do
const S_GROUPS = 293u;                // groups of instances to look at
const S_REBASE = 294u;                // a draw will replace a page from an older depth range
const S_RANK_COUNT = 300u; const S_RANK_NEXT = 332u;         // + rank
const S_JOINED = 505u;                // boxes around groups, instead of S_BOXES when those were too many
const S_CALM = 504u;                  // times in a row that a camera had nothing to draw and nothing to wait for
const S_HURRY = 506u;                 // the even part of a frame when the last hurry began
const S_SEEN = 507u;                  // clusters that the culling run has listed
const S_LOST_VIEWS = 508u;           // a bit per sun view and one for local lights
const S_FIT = 509u;                  // pages that fit the busiest list at its last measured demand
const S_ISOLATE = 510u;              // failed single slot + 1, served before any other page
const S_MIXED = 512u;                 // a bit for each slot with a mover in what the atlas holds
const S_SETTLED = 640u;               // movers that came to rest in this frame
const S_UNDER_PAIRS = 644u;           // + bin, from the end of the same lists on
const S_UNDER_TRIANGLES = 648u;       // + list
const S_UNDER_FREE = 652u; const S_UNDER_TAKEN = 653u;       // places under the movers
const S_UNDER_SHORT = 654u;           // not 0 when there were too few
const S_SHORT = 655u;                 // pairs of clusters with few triangles
const S_KIND_WORK = 656u; const S_KIND_PAGES = 672u;         // + kind, of what is still in pages known by now
const S_RANK_WORK = 688u; const S_RANK_WORK_NEXT = 720u;     // + rank
const S_SHOWN = 760u;                 // a bit for the first view of a lamp's next views once they are on show
const S_LATE = 752u;                  // a bit for each view of a lamp with a page that has nothing to show and has to wait, once a frame
const S_SWAY_FREE = 768u; const S_SWAY_TAKEN = 769u;         // places for plants
const S_SWAY_PAIRS = 770u;
const S_SWAY_SHORT = 771u;            // the last frame with hardly any place left, which lasts
const S_INSIDE = 772u;                // pairs whose cluster stays inside the page
const S_SHORT_INSIDE = 773u;          // those of them with few triangles, from the end of SHORT_PAIRS on
const S_SWAYS = 776u;                 // a bit for each slot with plants that are drawn in this frame
const S_UPRIGHT = 14465u;             // a bit for each slot whose plants found no place, which lasts until its page is another or new
/// 1 keeps plants that found no place with what is still under the movers, `upright_plants` in trial.rs.
const TRIAL_UPRIGHT_PLANTS = 1u;
/// Whether the plants of a slot stand upright among what is still. They are drawn like everything else there.
fn is_upright(slot: u32) -> bool {
    return TRIAL_UPRIGHT_PLANTS != 0u && ((atomicLoad(&state[S_UPRIGHT + slot / 32u]) >> (slot % 32u)) & 1u) != 0u;
}
/// Two words for each slot: the work of what is still + 1, 0 when it isn't known, and that of the movers.
const S_WORK = 1024u;
// High bit for a dropped pair, low bits for coarser caster selection on an isolated retry.
const S_RETRY = 9216u;
const LOST_PAIR = 0x80000000u;
/// The first key of `plant_key` that gets no place, how many pages below it have none, and how many places are held.
const S_PLANT_CUT = 774u; const S_PLANT_WANT = 775u; const S_PLANT_HELD = 14464u;
const S_PLANTED = 13312u;             // a bit for each slot whose page has plants, with a place or without
const S_PLANT_KEYS = 13440u;          // + key, how many of these pages there are
const PLANT_KEYS = 1024u;
fn lost_pair(slot: u32) { atomicOr(&state[S_RETRY + slot], LOST_PAIR); }
/// Work is counted in pairs of a cluster and a page. A page costs this many by itself, and a pair that reaches far more.
const WORK_PAGE = 4u; const WORK_FAR = 3u;
/// The most work in a frame of a scene that has just opened. The lists of pairs have room for about twice as many.
const HURRY_WORK = 300000u;
/// A hurry of ten frames begins in the first of them, or in the second when the first drew all it could without a limit.
const HURRY_BEGINS = 9u;
/// The guess for a page when no page of its level is known.
const WORK_GUESS = 100u;

// Masks, a bit a virtual page.
const MASK = 2880u;                   // words
const M_WANTED = 0u;                  // by a pixel
const M_ABOVE = 2880u;                // to stand in for a finer page
const M_TOUCHED = 5760u;              // by a change of what is still
const M_STIRRED = 8640u;              // by a mover
const M_SETTLED = 11520u;             // by a mover that came to rest
const M_RESIDENT = 14400u;
const M_STRIPS = 25920u;
const M_RETRY = 25964u;
const M_DRAWN = 17280u;               // these three are `draw_mask`
const M_STILL = 20160u;
const M_UNDER = 23040u;

// Native page trace. The extra masks exist only when recording was requested.
const TRACE_BASE = 25976u;
const TRACE_RIGID = 0u;
const TRACE_BONE = 1u;
const TRACE_PLANT = 2u;
const TRACE_DEBRIS = 3u;
const TRACE_LIGHT = 4u;
const TRACE_EVICTED = 5u;
const TRACE_ASSIGNED = 6u;
const TRACE_LEVEL = 7u;
const TRACE_ROUGH = 8u;
const TRACE_RETRY = 9u;
const TRACE_GROUP = 10u;
const TRACE_WIND_POOL = 11u;

fn trace_page(reason: u32, page: u32) {
    if (shadows.flags & FLAG_TRACE) != 0u {
        atomicOr(&masks[TRACE_BASE + reason * MASK + page / 32u], 1u << (page % 32u));
    }
}

// Between collection and the next eviction pass the bucket is unused.
const REPLACES = 256u;                // the slot still has a complete shadow
const SLOT_STALE = 1u;                // has to be drawn before anything reads it
const SLOT_ROUGH = 2u;                // drawn while finer geometry was missing
const SLOT_DRAWN = 4u;                // in the last run
const SLOT_FRESH = 8u;                // stale, and what is still has to be drawn too
const SLOT_MIXED = 16u;               // the atlas holds a mover in it
const SLOT_KEPT = 32u;                // its place under the movers holds what is still
const SLOT_STIRRED = 64u;             // stale because of a mover
const SLOT_TURN = 128u;               // rough, and drawn again when it is wanted next
const MOST_SLOTS = 4096u;
/// Behind the slots of the atlas come those under the movers: `used`, and in `priority` the slot it is for + 1.
const UNDER_SLOTS = 4096u;
/// Behind those, for each slot of the atlas its place for plants + 1 in `page`, and in `used` what `page` of the slot was
/// then, and in `priority` its key in the order of the plants, for cameras that don't have the page. The places themselves are at the
/// end of the atlas, from `shadows.slots` on. There `page` is the slot it is for + 1, and `used` the frame in which the plants were
/// drawn. Nobody uses the other words of either.
const SWAY_OF = 6144u;
const SWAY_COUNT = 10240u;            // in its `page` how many pairs have plants
// How a page is drawn, from bit 12 on of its entry at O_DRAWN.
const DRAW_WHOLE = 0u;                // all of it into the atlas
const DRAW_OVER = 1u;                 // what is still is copied from under the movers
const DRAW_BUILD = 2u;                // what is still is drawn there first
const DRAW_FILL = 3u;                 // the atlas has only what is still, so that is copied there first
const O_SLOTS = 0u; const O_ASKED = 4096u; const O_DRAWN = 8192u; const O_BUSY = 12288u;   // parts of `orders`
const PRIORITIES = 24u; const BUCKETS = 32u;
const RANKS = 32u;
const BOX_CAP = 16384u;
fn boxes_known() -> u32 {
    let moved = atomicLoad(&state[S_BOXES]);
    return select(moved, min(atomicLoad(&state[S_JOINED]), BOX_CAP), moved > BOX_CAP);
}
/// Whether a box lies wholly further along a lamp's view than its range. The depth of the pages goes by the same measure,
/// so it doesn't matter which boxes of a thing are asked. Far cheaper than looking at the corners.
fn out_of_range(view: u32, center: vec3<f32>, extent: vec3<f32>) -> bool {
    if page_views[view].kind == 0u { return false; }
    let m = page_views[view].view_proj;
    let along = vec3<f32>(m[0].w, m[1].w, m[2].w);
    return dot(along, center - page_views[view].origin) - dot(abs(along), extent) > page_views[view].range * 1.0001;
}
/// Pages this camera may draw in this frame.
// Charge lists in units of a sway pair. The masked and far lists
// have a quarter as many places as the sway list.
const TRIAL_SUN_PAIR_BUDGET = 0u;
// A separate, explicit work limit retains its original units.
fn paired_budget() -> bool {
    return TRIAL_SUN_PAIR_BUDGET != 0u && (shadows.fixed_budget == 1u || shadows.fixed_budget == 2u) &&
        shadows.page_limit != 0u && shadows.work_limit > 524288u;
}
// New pages inherit their level's mean cost. Leave room for a run
// of pages crossing a denser stand before their own counts arrive.
fn pair_budget() -> u32 { return max(1u, min(SMALL_PAIRS, sway_capacity()) * 13u / 20u); }
fn page_budget() -> u32 { return min(atomicLoad(&state[S_BUDGET]), shadows.page_limit); }

// Instances are looked at in groups of 64. A list in `orders` has the aim, and from bit 0 on the group.
const GROUP = 64u; const GROUP_SHIFT = 14u;
const O_GROUPS = 13323u; const GROUP_CAP = 262144u;
const O_FREE = 275467u;               // places under the movers
const O_SWAY_FREE = 277515u;          // places for plants

// Four lists of (visible cluster, slot): opaque, masked, then both for clusters that reach far out of the page. What
// is drawn under the movers has bit 31 and fills each list from its end.
const SMALL_PAIRS = 524288u; const OTHER_PAIRS = 131072u;
fn pairs_from(bin: u32) -> u32 { return select(SMALL_PAIRS + (bin - 1u) * OTHER_PAIRS, 0u, bin == 0u); }
/// Opaque pairs that fit when it isn't 0, see trial.rs.
const TRIAL_PAIR_ROOM = 0u;
fn pairs_cap(bin: u32) -> u32 {
    if TRIAL_PAIR_ROOM != 0u && bin == 0u { return min(TRIAL_PAIR_ROOM, SMALL_PAIRS); }
    return select(OTHER_PAIRS, SMALL_PAIRS, bin == 0u);
}
const PAIR_SLOT = 19u; const PAIR_UNDER = 0x80000000u;
// Behind them in the same buffer, the triangles of the clusters that reach far, four lists as well: opaque, masked,
// then both for triangles that reach far themselves and have to be cut. The upper bits of a word are the number of
// the pair, counted from FAR_PAIRS, and the lower 7 that of the triangle.
const FAR_PAIRS = 655360u;
const FIRST_TRIANGLE = 917504u; const LIST_TRIANGLES = 262144u;
// And behind those the pairs with plants that sway, which are in the lists above too unless they only lean into the page.
const SWAY_PAIRS = 1966080u; fn sway_capacity() -> u32 { return shadows.levels[0].sway_capacity; }
// Last come the opaque pairs whose clusters have few triangles, when they are drawn by themselves. A draw has the same number of
// corners for each of its pairs, 372 for the largest cluster there can be, and a brick or two of a far plant need 12.
const SHORT_PAIRS = 2490368u; const SHORT_PAIRS_CAP = 524288u;
const SHORT_TRIANGLES = 32u;
// And the opaque pairs that no pixel has to be thrown away for, because the cluster lies wholly inside the page. They are drawn
// without a fragment shader, and the lists above don't have them.
const INSIDE_PAIRS = 3014656u; const INSIDE_PAIRS_CAP = 524288u;
fn triangles_from(list: u32) -> u32 { return FIRST_TRIANGLE + list * LIST_TRIANGLES; }

// Dispatches and draws in `args`.
const A_TOUCH = 0u; const A_INSTANCES = 1u; const A_CLUSTERS = 2u; const A_EXPAND = 3u;
const A_TRIANGLES = 4u; const A_GROUPS = 5u; const A_CLEAR = 6u;
const A_DRAWS = 7u;                   // the first two bins, then the lists of triangles
const A_UNDER_DRAWS = 13u;            // the same under the movers
const A_SWAYS = 19u; const A_HIDES = 20u; const A_SHORT = 21u;
const A_INSIDE = 22u; const A_SHORT_INSIDE = 23u;
