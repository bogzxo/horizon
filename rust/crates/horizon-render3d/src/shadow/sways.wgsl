// sways.wgsl: plants that the wind moves. They are drawn upright into pages of their own at the end of the atlas, and
// whoever reads a shadow looks up the place where the wind has them from. How far that is stands in a field of 16 x 16
// cells for each of these pages, which is worked out once a frame. So the wind never has a page drawn again. Goes after common.wgsl, geometry.wgsl,
// views.wgsl and store.wgsl.
//
// A field is made from the corners of the clusters in its page, in cells that hold those nearest to the light.
@group(3) @binding(27) var<storage, read_write> fields: array<atomic<u32>>;
const CELLS = 16u; const CELL_WORDS = 6u;          // the nearest, sums of stem and branch, how many, phases, and where it stands
const FIELD = CELLS * CELLS;
/// Once a field is made the first two words of a cell have what the wind of each frame is applied to. In the first is how far the
/// strongest wind moves the stem and the branch there, ten bits each in steps of 1 / 256 m, and the phases of both. In the second is
/// where in the gusts the plant stands, in eighths of a cell along x and z, and whether it is a large one, and then the most that a
/// stem and a branch move in the cells around, seven bits each in steps of 1 / 32 m.
/// Corners up to a metre behind the nearest one count, in steps of 1 / 256 m.
const BEHIND = 256u;
/// What lies in the page itself comes before what is only moved into it.
const INSIDE = 1u << 24u;
/// The most a full weight can move something, in steps of 1 / 256 m. For a lamp the steps are 1 / 1024 of the distance to it, so
/// nobody who reads the field has to know how far from the lamp the plant is.
const MOST_PUSH = 1023.0;
/// Frames for which a page that nobody wants keeps its place when hardly any are left. The jitter wants some pages in one frame of
/// eight only. They are on show all the time, and with their place gone for a moment their plants would stand upright from then on.
const SWAY_HOLD = 8u;
/// Hardly any are left below this part of all places.
const SWAY_SPARE = 8u;

fn is_drawn_still(page: u32) -> bool { return ((atomicLoad(&masks[M_STILL + page / 32u]) >> (page % 32u)) & 1u) != 0u; }
fn wants_place(slot: u32) -> bool { return ((atomicLoad(&state[S_SWAYS + slot / 32u]) >> (slot % 32u)) & 1u) != 0u; }

/// 1 gives places to plants in a fixed order, 0 to whoever comes first, `plant_order` in trial.rs.
const TRIAL_PLANT_ORDER = 1u;
fn has_plants(slot: u32) -> bool { return ((atomicLoad(&state[S_PLANTED + slot / 32u]) >> (slot % 32u)) & 1u) != 0u; }
/// Whether a page with plants is on show, or was some frames ago.
fn is_planted(slot: u32) -> bool {
    return slots[slot].page != 0u && has_plants(slot) && shadows.frame - slots[slot].used <= SWAY_HOLD;
}
/// Where a page stands in the order in which plants get places, from what is large and near on the screen to what is small and
/// far away. It depends on the page and the camera alone, so two equal runs give the same places away. The pages of one view of a
/// lamp stay together, or a part of its shadow would sway and the rest wouldn't. Those of the sun go outwards from the camera, and only
/// their own camera knows where it is. The others take what it has noted, so that all of them give the places to the same pages.
fn plant_key(slot: u32) -> u32 {
    let page = slots[slot].page - 1u;
    let view = view_of(page);
    if view == NOT_A_PAGE { return min(slots[SWAY_OF + slot].priority, PLANT_KEYS - 1u); }
    let key = (shadows.plant_keys[view / 8u][view / 2u % 4u] >> (view % 2u * 16u)) & (PLANT_KEYS - 1u);
    if view >= SUN_VIEWS { return key; }
    let out = vec2<f32>(place_of(view, page).xy) - 15.5;
    return key + min(u32(length(out) * 1.45), 31u);
}
fn gets_place(slot: u32) -> bool { return TRIAL_PLANT_ORDER == 0u || plant_key(slot) < atomicLoad(&state[S_PLANT_CUT]); }
/// Whether pages that should have a place find none.
fn is_short() -> bool { return atomicLoad(&state[S_PLANT_WANT]) + atomicLoad(&state[S_PLANT_HELD]) > shadows.plants; }

/// Counts the pages with plants by their place in the order.
@compute @workgroup_size(64)
fn cs_sway_rank(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x == 0u { atomicStore(&state[S_PLANT_WANT], 0u); }
    if id.x >= shadows.slots || slots[id.x].page == 0u { return; }
    let bit = 1u << (id.x % 32u);
    if wants_place(id.x) { atomicOr(&state[S_PLANTED + id.x / 32u], bit); }
    else if (slots[id.x].state & SLOT_DRAWN) != 0u && is_drawn_still(slots[id.x].page - 1u) { atomicAnd(&state[S_PLANTED + id.x / 32u], ~bit); }
    if slots[SWAY_OF + id.x].page != 0u { atomicAdd(&state[S_PLANT_HELD], 1u); }
    slots[SWAY_OF + id.x].priority = plant_key(id.x);
    if is_planted(id.x) { atomicAdd(&state[S_PLANT_KEYS + plant_key(id.x)], 1u); }
}
/// Finds the keys whose pages all fit. One that doesn't fit as a whole gets no place at all, as nothing says who of it would.
@compute @workgroup_size(1)
fn cs_sway_cut() {
    var sum = 0u;
    var cut = 0u;
    for (var key = 0u; key < PLANT_KEYS; key++) {
        sum += atomicLoad(&state[S_PLANT_KEYS + key]);
        if sum > shadows.plants { break; }
        cut = key + 1u;
    }
    atomicStore(&state[S_PLANT_CUT], cut);
}
@compute @workgroup_size(64)
fn cs_sway_want(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < shadows.slots && slots[SWAY_OF + id.x].page == 0u && is_planted(id.x) && gets_place(id.x) { atomicAdd(&state[S_PLANT_WANT], 1u); }
}

/// Lists the places that are free: those whose page is gone or was drawn without plants. When hardly any were left, also
/// those of pages that nobody has wanted for some frames.
@compute @workgroup_size(64)
fn cs_sway_free(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shadows.plants { return; }
    let place = shadows.slots + id.x;
    if slots[place].page != 0u {
        let owner = slots[place].page - 1u;
        let page = slots[owner].page;
        let mine = slots[SWAY_OF + owner].page == place + 1u;
        let replacing = page != 0u && (slots[owner].state & SLOT_DRAWN) != 0u && is_drawn_still(page - 1u);
        var keep = mine && page != 0u && slots[SWAY_OF + owner].used == page && (!replacing || wants_place(owner));
        let short = atomicLoad(&state[S_SWAY_SHORT]) + 1u >= shadows.frame || (TRIAL_PLANT_ORDER != 0u && is_short());
        if keep && short && shadows.frame - slots[owner].used > SWAY_HOLD {
            keep = false;
            pages[page - 1u] = 0u;
            trace_page(TRACE_WIND_POOL, page - 1u);
            slots[owner].state |= SLOT_STALE | SLOT_FRESH;
        }
        // Its turn is over. It goes on swaying until it is drawn once more, and from then on it stands upright. Without a need for
        // its place that can wait, so that a camera on its way doesn't have pages drawn for nothing.
        if keep && TRIAL_PLANT_ORDER != 0u && is_planted(owner) && !gets_place(owner) {
            if (slots[owner].state & SLOT_DRAWN) != 0u { keep = !replacing; }
            else if is_short() || shadows.frame % 64u == 0u { slots[owner].state |= SLOT_STALE | SLOT_FRESH; }
            atomicStore(&state[S_CALM], 0u);
        }
        if keep { return; }
        if mine { slots[SWAY_OF + owner].page = 0u; pages[SWAY_TABLE + owner] = 0u; }
        slots[place].page = 0u;
    }
    orders[O_SWAY_FREE + atomicAdd(&state[S_SWAY_FREE], 1u)] = id.x;
}

/// Gives a place to each slot whose plants are drawn in this frame.
@compute @workgroup_size(64)
fn cs_sway_give(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x == 0u { slots[SWAY_COUNT].page = min(atomicLoad(&state[S_SWAY_PAIRS]), sway_capacity()); }
    if id.x >= shadows.slots { return; }
    if !wants_place(id.x) || (slots[id.x].state & SLOT_DRAWN) == 0u {
        // Its plants stand upright, and there is a place for them by now.
        if TRIAL_PLANT_ORDER != 0u && slots[SWAY_OF + id.x].page == 0u && is_planted(id.x) && gets_place(id.x) {
            if !is_short() { slots[id.x].state |= SLOT_STALE | SLOT_FRESH; }
            atomicStore(&state[S_CALM], 0u);
        }
        return;
    }
    var place = slots[SWAY_OF + id.x].page;
    if place == 0u && !gets_place(id.x) {
        atomicOr(&state[S_UPRIGHT + id.x / 32u], 1u << (id.x % 32u));
        atomicOr(&state[S_MIXED + id.x / 32u], 1u << (id.x % 32u));
        slots[id.x].state &= ~SLOT_KEPT;
        return;
    }
    if place == 0u {
        let at = atomicAdd(&state[S_SWAY_TAKEN], 1u);
        let free = atomicLoad(&state[S_SWAY_FREE]);
        // Said before the last one is gone, so that the next frame finds some.
        if at + shadows.plants / SWAY_SPARE >= free { atomicStore(&state[S_SWAY_SHORT], shadows.frame); }
        if at >= free {
            // They stand upright among what is still. What is kept under the movers lacks them, so it can't be used. Known
            // from now on, they are drawn there too when the page is drawn next, and after that it can be kept.
            atomicOr(&state[S_UPRIGHT + id.x / 32u], 1u << (id.x % 32u));
            atomicOr(&state[S_MIXED + id.x / 32u], 1u << (id.x % 32u));
            slots[id.x].state &= ~SLOT_KEPT;
            return;
        }
        place = shadows.slots + orders[O_SWAY_FREE + at] + 1u;
    }
    slots[SWAY_OF + id.x] = Slot(place, slots[id.x].page, slots[SWAY_OF + id.x].priority, 0u);
    slots[place - 1u] = Slot(id.x + 1u, shadows.frame, 0u, 0u);
    pages[SWAY_TABLE + id.x] = place | ((place - 1u - shadows.slots) << 16u);
}

/// Whether the plants of a place are drawn in this run. All cameras of a frame have the same number for it, and so have the faces of a cube.
/// What one of them has filled the next one has to leave alone, as it only knows the clusters of its own pages. The page says which run it
/// was, because cs_slots takes SLOT_DRAWN from all of them when a run begins.
fn is_new(place: u32) -> bool {
    let at = shadows.slots + place;
    if place >= shadows.plants || slots[at].page == 0u || slots[at].used != shadows.frame { return false; }
    return (slots[slots[at].page - 1u].state & SLOT_DRAWN) != 0u;
}

@compute @workgroup_size(256)
fn cs_field_clear(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if !is_new(group.x) { return; }
    for (var word = 0u; word < CELL_WORDS; word++) { atomicStore(&fields[(group.x * FIELD + local) * CELL_WORDS + word], 0u); }
}

/// A corner of a cluster in the field of a page.
struct Leaning { cell: u32, near: u32, stem: u32, branch: u32, phases: u32, stands: u32 }
fn leaning(at: u32, vertex: u32) -> Leaning {
    let nothing = Leaning(NONE, 0u, 0u, 0u, 0u, 0u);
    if at >= slots[SWAY_COUNT].page { return nothing; }
    let pair = pairs[SWAY_PAIRS + at];
    let slot = pair >> PAIR_SLOT;
    let place = slots[SWAY_OF + slot].page;
    if place == 0u || (slots[slot].state & SLOT_DRAWN) == 0u { return nothing; }
    let item = visible_clusters[pair & 0x7ffffu];
    if vertex >= vertex_count(item.cluster) { return nothing; }
    let data = cluster_data(item.cluster);
    let instance = item.instance & ((1u << VIEW_SHIFT) - 1u);
    let page = slots[slot].page - 1u;
    let view = view_of(page);
    let window = place_of(view, page);
    let world = to_world(instances[instance].world, position(item.cluster, data, vertex));
    let clip = page_views[view].view_proj * vec4<f32>(world - page_views[view].origin, 1.0);
    let sun = page_views[view].kind == 0u;
    if !sun && clip.w <= clip.z { return nothing; }
    let texel = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * f32(window.z * PAGE) - vec2<f32>(window.xy * PAGE);
    let cell = clamp(vec2<i32>(floor(texel * (f32(CELLS) / f32(PAGE)))), vec2<i32>(0), vec2<i32>(i32(CELLS) - 1));
    let inside = all(texel >= vec2<f32>(0.0)) && all(texel < vec2<f32>(f32(PAGE)));
    let metres = select(8191.0 - clip.w, clip.z * 8192.0, sun);
    // The last word a vertex has, see `sway_steps` of wind.wgsl.
    let word = geometry_heap[attributes_at(item.cluster, data) + (vertex + 1u) * attribute_words(item.cluster) - 1u];
    let step = bitcast<f32>(geometry_heap[data + 3u]) * instances[instance].max_scale;
    let full = step * f32(1u << ((headers[item.cluster].layout_bits >> SWAY_SHIFT) & 31u)) * select(1024.0 / clip.w, 256.0, sun) / 127.0;
    let phase = instances[instance].flags >> INSTANCE_PHASE_SHIFT;
    // As `gust_at` of gusts.wgsl counts, in eighths of a cell.
    let foot = vec2<f32>(instances[instance].world[0].w, instances[instance].world[2].w);
    let eighths = vec2<u32>(vec2<i32>(floor(foot * shadows.gust_cells * 0.125))) & vec2<u32>(255u);
    let stands = eighths.x | (eighths.y << 8u) | select(0u, 1u << 16u, (instances[instance].flags & INSTANCE_SLOW) != 0u);
    return Leaning((place - 1u - shadows.slots) * FIELD + u32(cell.y) * CELLS + u32(cell.x),
        u32(clamp(metres, 0.0, 16383.0) * 256.0) + select(1u, INSIDE, inside),
        u32(min(f32(word & 127u) * full, MOST_PUSH)), u32(min(f32((word >> 7u) & 127u) * full, MOST_PUSH)),
        (phase & 63u) | (((phase + (word >> 20u)) & 63u) << 6u), stands);
}

@compute @workgroup_size(64)
fn cs_field_tops(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let found = leaning(group.y * ROW + group.x, local);
    if found.cell != NONE { atomicMax(&fields[found.cell * CELL_WORDS], found.near); }
}
@compute @workgroup_size(64)
fn cs_field_sums(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let found = leaning(group.y * ROW + group.x, local);
    if found.cell == NONE { return; }
    let at = found.cell * CELL_WORDS;
    if found.near + BEHIND < atomicLoad(&fields[at]) { return; }
    atomicAdd(&fields[at + 1u], found.stem);
    atomicAdd(&fields[at + 2u], found.branch);
    atomicAdd(&fields[at + 3u], 1u);
    atomicMax(&fields[at + 4u], (found.branch << 12u) | found.phases);
    atomicMax(&fields[at + 5u], (found.branch << 17u) | found.stands);
}

/// Stem, branch and 1 of a cell, or 0 for one without plants, and its phases and where it stands.
var<workgroup> cells: array<vec3<f32>, 256>;
var<workgroup> phases: array<vec2<u32>, 256>;
var<workgroup> goes: bool;

/// The means, spread over the cells around, because a plant also throws its shadow where it only is when it leans.
@compute @workgroup_size(256)
fn cs_field_spread(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    // All of them read the same slot, but a browser only believes it from one that tells the others.
    if local == 0u { goes = is_new(group.x); }
    if !workgroupUniformLoad(&goes) { return; }
    let at = (group.x * FIELD + local) * CELL_WORDS;
    let count = atomicLoad(&fields[at + 3u]);
    var mine = vec3<f32>(0.0);
    var phase = vec2<u32>(atomicLoad(&fields[at + 4u]) & 0xfffu, atomicLoad(&fields[at + 5u]) & 0x1ffffu);
    if count != 0u { mine = vec3<f32>(f32(atomicLoad(&fields[at + 1u])) / f32(count), f32(atomicLoad(&fields[at + 2u])) / f32(count), 1.0); }
    cells[local] = mine;
    phases[local] = phase;
    let x = i32(local % CELLS);
    let y = i32(local / CELLS);
    for (var round = 0u; round < CELLS; round++) {
        workgroupBarrier();
        if mine.z == 0.0 {
            var sum = vec3<f32>(0.0);
            for (var i = 0; i < 9; i++) {
                let beside = vec2<i32>(x + i % 3 - 1, y + i / 3 - 1);
                if any(beside < vec2<i32>(0)) || any(beside >= vec2<i32>(i32(CELLS))) { continue; }
                let other = cells[beside.y * i32(CELLS) + beside.x];
                if other.z != 0.0 { phase = phases[beside.y * i32(CELLS) + beside.x]; }
                sum += other;
            }
            if sum.z != 0.0 { mine = sum / sum.z; }
        }
        workgroupBarrier();
        cells[local] = mine;
        phases[local] = phase;
    }
    workgroupBarrier();
    // A large triangle has its corners some cells away, and moves in between them as far as one of those.
    var most = vec2<f32>(0.0);
    for (var i = 0; i < 49; i++) {
        let beside = vec2<i32>(x + i % 7 - 3, y + i / 7 - 3);
        if any(beside < vec2<i32>(0)) || any(beside >= vec2<i32>(i32(CELLS))) { continue; }
        most = max(most, cells[beside.y * i32(CELLS) + beside.x].xy);
    }
    let wide = vec2<u32>(min(ceil(most / 8.0), vec2<f32>(127.0)));
    atomicStore(&fields[at], u32(mine.x + 0.5) | (u32(mine.y + 0.5) << 10u) | (phase.x << 20u));
    atomicStore(&fields[at + 1u], phase.y | (wide.x << 17u) | (wide.y << 24u));
}

/// The wind of this frame in `pages`, as floats from -1 to 1, in 128 phases each as `GpuWind` has them: how far a full gust leans stems,
/// how branches swing in a breeze and how they do in a full gust. Then the way it blows along x and z, and the gusts of `GpuWind`.
const WIND_AT = 121857u; const GUSTS_AT = 122243u;
fn wind_now(at: u32) -> f32 { return bitcast<f32>(pages[WIND_AT + at]); }
/// The gust in a cell, from 0 to 1, and the sine of how far it turns aside.
fn gust_in(cell: vec2<u32>, slow: bool) -> vec2<f32> {
    let word = pages[GUSTS_AT + (cell.y & 31u) * 32u + (cell.x & 31u)];
    return vec2<f32>(f32(select(word & 2047u, (word >> 22u) * 2u, slow)) / 2047.0, (f32((word >> 11u) & 2047u) - 1023.0) / 1023.0);
}
/// What `gust_at` of gusts.wgsl gives the plant that the second word of a cell is about.
fn gust_of(word: u32) -> vec2<f32> {
    let at = vec2<u32>(word, word >> 8u) & vec2<u32>(255u);
    if ((word >> 16u) & 1u) != 0u { return gust_in((at + 4u) >> vec2<u32>(3u), true); }
    let cell = at >> vec2<u32>(3u);
    let f = vec2<f32>(at & vec2<u32>(7u)) / 8.0;
    return mix(mix(gust_in(cell, false), gust_in(cell + vec2<u32>(1u, 0u), false), f.x),
               mix(gust_in(cell + vec2<u32>(0u, 1u), false), gust_in(cell + vec2<u32>(1u), false), f.x), f.y);
}
/// How far the wind has moved the plants of a cell, in metres, and the most that it moves those around by at any moment.
fn push_of(has: u32, stands: u32) -> vec4<f32> {
    let gust = gust_of(stands);
    let kind = ((stands >> 16u) & 1u) * 64u;
    let stem = f32(has & 1023u) / 256.0;
    let branch = f32((has >> 10u) & 1023u) / 256.0;
    let phase = kind + (has >> 26u);
    let later = kind + (((has >> 26u) + 16u) & 63u);
    let along = stem * gust.x * wind_now(kind + ((has >> 20u) & 63u)) + branch * mix(wind_now(128u + phase), wind_now(256u + phase), gust.x);
    let across = branch * mix(wind_now(128u + later), wind_now(256u + later), gust.x) * 0.5;
    let ahead = sqrt(max(1.0 - gust.y * gust.y, 0.0));
    // Two moments a quarter of a swing apart say how wide a branch swings, whenever one looks.
    let calm = length(vec2<f32>(wind_now(128u + phase), wind_now(128u + later)));
    let widest = vec2<f32>(vec2<u32>(stands >> 17u, stands >> 24u) & vec2<u32>(127u)) / 32.0;
    let sum = vec3<f32>(along * ahead - across * gust.y, across, along * gust.y + across * ahead);
    let way = vec2<f32>(wind_now(384u), wind_now(385u));
    return vec4<f32>(sum.x * way.x - sum.z * way.y, sum.y, sum.x * way.y + sum.z * way.x, widest.x * gust.x + widest.y * mix(calm, 1.0, gust.x));
}

/// The page of a group + 1, or 0 for a place without one.
var<workgroup> sways_in: u32;

/// How far the wind of this frame moves the plants in each cell, as whoever reads a shadow wants to know it: `SHADOW_FIELDS` of
/// shadow.wgsl. It also runs while the pages rest, because the wind doesn't.
@compute @workgroup_size(256)
fn cs_sway_push(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        sways_in = 0u;
        if group.x < shadows.plants && slots[shadows.slots + group.x].page != 0u { sways_in = slots[slots[shadows.slots + group.x].page - 1u].page; }
    }
    let known = workgroupUniformLoad(&sways_in);
    if known == 0u { return; }
    let page = known - 1u;
    let of_cell = (group.x * FIELD + local) * CELL_WORDS;
    let has = atomicLoad(&fields[of_cell]);
    var words = vec2<u32>(0u);
    if (has & 0xfffffu) != 0u {
        let push = push_of(has, atomicLoad(&fields[of_cell + 1u]));
        var way = push.xyz / 8.0;
        if page >= LOCAL_PAGES { way = vec3<f32>(lamp_shift(page, vec2<u32>(local % CELLS, local / CELLS), push.xyz) / 2048.0, 0.0); }
        words = vec2<u32>(pack2x16snorm(way.xy), pack2x16snorm(vec2<f32>(way.z, push.w / 8.0)));
    }
    let word = SWAY_FIELDS + (group.x * FIELD + local) * 2u;
    pages[word] = words.x;
    pages[word + 1u] = words.y;
}
/// How far that is in the page of a lamp, in texels against the wind. The field has the way at a distance of 4 m, and it grows with the
/// distance, so for all points on a ray of the lamp it is the same.
fn lamp_shift(page: u32, cell: vec2<u32>, push: vec3<f32>) -> vec2<f32> {
    let view = view_of(page);
    let window = place_of(view, page);
    let texels = f32(window.z * PAGE);
    let texel = vec2<f32>(window.xy * PAGE) + (vec2<f32>(cell) + 0.5) * f32(PAGE / CELLS);
    let place = (texel / texels - 0.5) * vec2<f32>(2.0, -2.0);
    let by = page_views[view].view_proj * vec4<f32>(push * 0.25, 0.0);
    return ((place - by.xy) / max(1.0 - by.w, 0.1) - place) * vec2<f32>(0.5, -0.5) * texels;
}
