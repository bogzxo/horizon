// changed_lamps.wgsl: cs_changed_lamps, which finds the lamps whose shadows may be others than in the frame before. No tile
// goes on with older bits of such a lamp, see past_bits.wgsl. Goes after shadow.wgsl and turns.wgsl.
//
// A page of a shadow map stays as it is until something in it moves, and the pages that were drawn for this frame are known. So a lamp
// around which nothing moves has the same shadow as before, and that is not a guess.
@group(0) @binding(0) var<uniform> turns: Turns;
/// `draw_mask` of shadow/views.wgsl, which begins with a bit for each page that was drawn.
@group(0) @binding(1) var<uniform> draw_mask: array<vec4<u32>, 2160>;
/// The first view of each lamp in the frame before. One that has moved gets others. Behind them comes twice, for this frame and for
/// the one before, what all lamps depend on.
@group(0) @binding(2) var<storage, read_write> views_before: array<u32>;
@group(0) @binding(3) var<storage, read_write> changed: array<u32>;
const FOR_ALL = 5u;

var<workgroup> found: atomic<u32>;

/// Whether a page of one view of a lamp is new, or has a plant that sways.
fn is_new(view: u32) -> bool {
    if turns.pages_new != 0u {
        let first = shadow_views[view].page_table_base / 32u;
        for (var word = first; word < first + SHADOW_LOCAL_STRIDE / 32u; word++) {
            if draw_mask[word >> 2u][word & 3u] != 0u { return true; }
        }
    }
    if turns.plants == 0u { return false; }
    for (var page = 0u; page < SHADOW_LOCAL_STRIDE; page++) {
        let answer = shadow_table[SHADOW_ANSWERS + (view - SHADOW_LOCAL_VIEWS) * SHADOW_LOCAL_STRIDE + page] & 0xffffu;
        if answer != 0u && shadow_table[SHADOW_SWAYS + answer - 1u] != 0u { return true; }
    }
    return false;
}

/// How coarse the pages are that lamps are asked for, and how large a pixel is. With another of these every pixel may read another level.
fn for_all(number: u32) -> u32 {
    switch number {
        case 0u: { return shadow_table[SHADOW_COARSER]; }
        case 1u: { return shadow_views[0].light; }
        case 2u: { return shadow_views[1].light; }
        case 3u: { return shadow_views[2].light; }
        default: { return shadow_views[4].light; }
    }
}
fn all_are_other() -> bool {
    let before = arrayLength(&views_before) - 2u * FOR_ALL + (turns.now ^ 1u) * FOR_ALL;
    var other = false;
    for (var number = 0u; number < FOR_ALL; number++) { other = other || views_before[before + number] != for_all(number); }
    return other;
}

/// A group does the 32 lamps of a word.
@compute @workgroup_size(32)
fn cs_changed_lamps(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let i = group.x * 32u + index;
    if i < FOR_ALL { views_before[arrayLength(&views_before) - 2u * FOR_ALL + turns.now * FOR_ALL + i] = for_all(i); }
    if i < turns.lamps {
        let first = shadow_table[SHADOW_LIGHT_BASE + i];
        var other = is_marked(i) || first != views_before[i] || all_are_other();
        views_before[i] = first;
        if first != 0u {
            let last = first + select(1u, 6u, shadow_views[first].kind == 2u);
            for (var view = first; view < last && !other; view++) { other = is_new(view); }
        }
        if other { atomicOr(&found, 1u << index); }
    }
    workgroupBarrier();
    if index == 0u { changed[group.x] = atomicLoad(&found); }
}
