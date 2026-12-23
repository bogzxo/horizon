// tiles.wgsl (glass): the tiles of 8 x 8 pixels where a layer shows. The first three words are the arguments of a dispatch.
struct GlassTiles { groups: u32, rows: u32, layers: u32, count: u32, places: array<u32> }

/// Tiles in a column of the dispatch. In one row, a large view would have more than a dispatch may have.
const GLASS_ROWS = 8u;

fn place_of_tile(bits: u32) -> vec2<u32> { return vec2<u32>(bits & 0xffffu, bits >> 16u); }
