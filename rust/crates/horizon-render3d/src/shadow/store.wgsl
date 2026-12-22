// store.wgsl: what the shadow pages keep on the GPU, and lists of one run. Goes after views.wgsl. A pass has only
// the bindings it uses.
struct Slot {                         // a page of the atlas
    page: u32,                        // virtual page + 1, 0 for none
    used: u32,                        // the last frame somebody wanted it
    priority: u32,
    state: u32,                       // SLOT_ bits, and from bit 8 on its bucket in the order of eviction
}
struct CasterBox { center: vec3<f32>, pad0: u32, extent: vec3<f32>, pad1: u32 }
struct Caster { center: vec3<f32>, key: u32, extent: vec3<f32>, key2: u32 }   // both keys 0: throws no shadow

@group(3) @binding(16) var<storage, read_write> state: array<atomic<u32>, 512>;
@group(3) @binding(17) var<storage, read_write> masks: array<atomic<u32>, 10240>;
@group(3) @binding(18) var<storage, read_write> slots: array<Slot>;
@group(3) @binding(19) var<storage, read_write> orders: array<u32>;
/// `shadow_table` of shadow.wgsl. A page is in it only while what the atlas holds is right.
@group(3) @binding(20) var<storage, read_write> pages: array<u32>;
const ANSWERS = 66561u;               // in `pages`, `SHADOW_ANSWERS` of shadow.wgsl
@group(3) @binding(21) var<storage, read_write> pairs: array<u32>;
@group(3) @binding(22) var<storage, read_write> boxes: array<CasterBox>;
@group(3) @binding(23) var<storage, read_write> casters: array<Caster>;
@group(3) @binding(24) var<storage, read_write> args: array<vec4<u32>>;

// Words of `state`. The first two, S_COARSER, S_ROUGH and S_CALM last from frame to frame, S_BOXES is cleared once a frame, and
// the rest is cleared for each camera.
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
const S_CALM = 504u;                  // times in a row that a camera had nothing to draw and nothing to wait for

// Masks, a bit a virtual page.
const MASK = 2048u;                   // words
const M_WANTED = 0u;                  // by a pixel
const M_ABOVE = 2048u;                // to stand in for a finer page
const M_TOUCHED = 4096u;              // by something that moved
const M_RESIDENT = 6144u;
const M_DRAWN = 8192u;

const SLOT_STALE = 1u;                // has to be drawn before anything reads it
const SLOT_ROUGH = 2u;                // drawn while finer geometry was missing
const SLOT_DRAWN = 4u;                // in the last run
const MOST_SLOTS = 4096u;
const O_SLOTS = 0u; const O_ASKED = 4096u; const O_DRAWN = 8192u; const O_BUSY = 12288u;   // parts of `orders`
const PRIORITIES = 24u; const BUCKETS = 32u;
const BOX_CAP = 16384u;

// Four lists of (visible cluster, slot): opaque, masked, then both for clusters that reach far out of the page.
const SMALL_PAIRS = 524288u; const OTHER_PAIRS = 131072u;
fn pairs_from(bin: u32) -> u32 { return select(SMALL_PAIRS + (bin - 1u) * OTHER_PAIRS, 0u, bin == 0u); }
fn pairs_cap(bin: u32) -> u32 { return select(OTHER_PAIRS, SMALL_PAIRS, bin == 0u); }
// Behind them in the same buffer, the triangles of the clusters that reach far, four lists as well: opaque, masked,
// then both for triangles that reach far themselves and have to be cut. The upper bits of a word are the number of
// the pair, counted from FAR_PAIRS, and the lower 7 that of the triangle.
const FAR_PAIRS = 655360u;
const FIRST_TRIANGLE = 917504u; const LIST_TRIANGLES = 262144u;
fn triangles_from(list: u32) -> u32 { return FIRST_TRIANGLE + list * LIST_TRIANGLES; }

// Dispatches and draws in `args`.
const A_TOUCH = 0u; const A_INSTANCES = 1u; const A_CLUSTERS = 2u; const A_EXPAND = 3u;
const A_TRIANGLES = 4u; const A_CLEAR = 5u;
const A_DRAWS = 6u;                   // the first two bins, then the lists of triangles
