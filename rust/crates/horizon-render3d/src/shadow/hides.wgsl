// hides.wgsl: how far each page that was just drawn lets light through at least, in cells of 8 x 8 texels. The next finer
// level needs nothing that lies wholly behind that, see expand.wgsl. Goes after common.wgsl, views.wgsl and store.wgsl.
@group(1) @binding(8) var drawn_atlas: texture_depth_2d;
const TRIAL_SUN_FLAT = 0u;

fn has_bit(first: u32, slot: u32) -> bool { return ((atomicLoad(&state[first + slot / 32u]) >> (slot % 32u)) & 1u) != 0u; }

@compute @workgroup_size(256)
fn cs_hides(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) cell: u32) {
    let at = group.y * ROW + group.x;
    if at >= atomicLoad(&state[S_DRAWN]) { return; }
    let slot = orders[O_DRAWN + at] & 4095u;
    // A mover is gone soon, a plant leans aside, and coarse stand-ins for geometry may be wider than what comes.
    if (slots[slot].state & SLOT_DRAWN) == 0u || has_bit(S_MIXED, slot) || has_bit(S_ROUGH, slot) || has_bit(S_SWAYS, slot) { return; }
    let corner = (vec2<u32>(slot % shadows.columns, slot / shadows.columns) * HIDE_CELLS + vec2<u32>(cell % HIDE_CELLS, cell / HIDE_CELLS)) * 8u;
    // Depth is reversed, so the farthest is the least.
    var farthest = 1.0;
    var nearest = 0.0;
    for (var i = 0u; i < 64u; i++) {
        let depth = textureLoad(drawn_atlas, corner + vec2<u32>(i & 7u, i >> 3u), 0);
        farthest = min(farthest, depth);
        if TRIAL_SUN_FLAT != 0u { nearest = max(nearest, depth); }
    }
    let words = hides_at(slot);
    // Depth lies in [0,1]. Its sign bit certifies that every texel in
    // the cell has this very depth, including uniform empty cells.
    let same = TRIAL_SUN_FLAT != 0u && nearest == farthest;
    pages[words + 1u + cell] = bitcast<u32>(farthest) | select(0u, 0x80000000u, same);
    // Says for which page this holds. cs_slots takes it back as soon as the page isn't right any more.
    if cell == 0u { pages[words] = slots[slot].page; }
}
