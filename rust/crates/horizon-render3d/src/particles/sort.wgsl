// sort.wgsl: puts particles into the order in which they are drawn, the furthest first, by a network that compares the same
// places whatever is in them (Batcher 1968). Blocks of 512 are sorted at once, and what goes beyond them in passes of
// their own.
struct Sorting { reach: u32, first: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<uniform> sorting: Sorting;
@group(0) @binding(1) var<storage, read_write> order: array<vec2<u32>>;

const BLOCK = 512u;
var<workgroup> block: array<vec2<u32>, 512>;

/// The two places that pair `t` compares when groups of `reach` are put together. In the first step the second half is read
/// backwards, so that both halves can run the same way.
fn pair(t: u32, reach: u32, first: bool) -> vec2<u32> {
    let half = reach / 2u;
    let start = t / half * reach;
    let within = t % half;
    return vec2<u32>(start + within, select(start + within + half, start + reach - 1u - within, first));
}
fn swap_in_block(t: u32, reach: u32, first: bool) {
    let at = pair(t, reach, first);
    let a = block[at.x];
    let b = block[at.y];
    if a.x < b.x { block[at.x] = b; block[at.y] = a; }
}

/// `first` is 1 for a block that nobody has sorted yet, and 0 for one whose two halves only have to go together.
@compute @workgroup_size(256)
fn cs_particles_sort_block(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    let start = group.x * BLOCK;
    let whole = sorting.first;
    block[t * 2u] = order[start + t * 2u];
    block[t * 2u + 1u] = order[start + t * 2u + 1u];
    workgroupBarrier();
    for (var top = 1u; top <= 9u; top++) {
        // What is put together already only runs through the last round, without its first step.
        if whole == 0u && top < 9u { continue; }
        for (var step = top; step >= 1u; step--) {
            swap_in_block(t, 1u << step, whole == 1u && step == top);
            workgroupBarrier();
        }
    }
    order[start + t * 2u] = block[t * 2u];
    order[start + t * 2u + 1u] = block[t * 2u + 1u];
}

/// One step over more than a block.
@compute @workgroup_size(256)
fn cs_particles_sort_step(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = pair(id.x, sorting.reach, sorting.first == 1u);
    let a = order[at.x];
    let b = order[at.y];
    if a.x < b.x { order[at.x] = b; order[at.y] = a; }
}
