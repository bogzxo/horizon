// tile_work.wgsl: how the buffer is laid out in which sort_tiles.wgsl leaves what each tile of 8 x 8 pixels needs, for
// sorted_bits.wgsl. Whoever includes it declares `tile_work`, the one to write and the other to read.
//
// First come the arguments of eight dispatches, as (TILE_ROW, rows, 1, tiles), one for each kind of work, and then a list of tiles for
// each kind, packed as x | y << 16. Between the two is a word for every tile that only `show_turns` fills, see debug/waits.wgsl. A row
// is TILE_ROW workgroups, as in classify.wgsl. Behind the lists every tile has a record:
// a bit for each lamp that it asks for, two words with the slots that several of these lamps have, one with `TILE_HAS_*`,
// and two with the slots whose bits it takes from the frame before.
//
// A tile is in one list or in none. One with only sky is in none, unless tiles take turns, because the next frame has to know that
// nothing was there.
const TILE_ROW = 64u;
/// The number of a list has these bits. Tiles of list 0 ask for nothing.
const WORK_SUN = 1u;
const WORK_LAMPS = 2u;
/// The tile goes on with bits of the frame before, see past_bits.wgsl. With `WORK_LAMPS` it asks for some of its lamps and not for others.
const WORK_PAST = 4u;
const WORK_KINDS = 8u;
const WORK_HEAD = 32u;

/// How many tiles there are each way.
fn tiles_each_way() -> vec2<u32> { return (textureDimensions(depth) + 7u) / 8u; }
fn list_at(kind: u32) -> u32 {
    let tiles = tiles_each_way();
    return WORK_HEAD + (kind + 1u) * tiles.x * tiles.y;
}
/// Where the word of a tile for the map is.
fn map_at(tile: vec2<u32>) -> u32 { return WORK_HEAD + tile.y * tiles_each_way().x + tile.x; }
/// The words that say something about each light, here and in the masks.
fn light_words() -> u32 { return select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS)); }
/// Where the record of a tile begins.
fn record_at(tile: vec2<u32>) -> u32 {
    return list_at(WORK_KINDS) + (tile.y * tiles_each_way().x + tile.x) * (light_words() + 5u);
}
