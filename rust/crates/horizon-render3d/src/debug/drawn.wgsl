// drawn.wgsl: the arguments for a draw of all clusters that a frame has drawn.
@group(0) @binding(0) var<storage, read> counters: array<u32, 64>;
@group(0) @binding(1) var<storage, read_write> args: array<u32, 4>;
@compute @workgroup_size(1)
fn cs_drawn() { args = array<u32, 4>(MAX_TRIANGLES * 3u, min(counters[C_VISIBLE], VISIBLE_CAP), 0u, 0u); }
