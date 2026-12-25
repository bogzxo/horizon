// tile_work.wgsl: how the buffer is laid out in which sort_tiles.wgsl leaves what each tile of 8 x 8 pixels needs, for
// sorted_bits.wgsl. Whoever includes it declares `tile_work`, the one to write and the other to read.
//
// First come the arguments of four dispatches, as (TILE_ROW, rows, 1, tiles), one for each kind of work, and then a list of tiles for
// each kind, packed as x | y << 16. A row is TILE_ROW workgroups, as in classify.wgsl. Behind the lists every tile has a record:
// a bit for each lamp that it asks for, two words with the slots that several of these lamps have, and one with `TILE_HAS_*`.
//
// A tile is in one list or in none. One with only sky is in none.
const TILE_ROW = 64u;
/// The number of a list has these bits. Tiles of list 0 ask for nothing.
const WORK_SUN = 1u;
const WORK_LAMPS = 2u;
const WORK_KINDS = 4u;
const WORK_HEAD = 16u;

/// How many tiles there are each way.
fn tiles_each_way() -> vec2<u32> { return (textureDimensions(depth) + 7u) / 8u; }
fn list_at(kind: u32) -> u32 {
    let tiles = tiles_each_way();
    return WORK_HEAD + kind * tiles.x * tiles.y;
}
/// The words that say something about each light, here and in the masks.
fn light_words() -> u32 { return select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS)); }
/// Where the record of a tile begins.
fn record_at(tile: vec2<u32>) -> u32 {
    return list_at(WORK_KINDS) + (tile.y * tiles_each_way().x + tile.x) * (light_words() + 3u);
}
