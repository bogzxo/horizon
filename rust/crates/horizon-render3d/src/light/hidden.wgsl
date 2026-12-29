// hidden.wgsl: whether a tile of 8 x 8 pixels needs to ask for the sun, or all of it lies far behind something. Goes after
// shadow_bits.wgsl and tile_reach.wgsl, into a pass that has the shadow maps.
//
// shadow/hides.wgsl writes into the table how far each page lets light through at least, in cells of 8 x 8 texels. What lies behind
// that with room to spare lies in the dark in the finer pages too. A roof does that for a whole hall, and a tile finds it out with a
// few reads of the table.
//
// The same for lamps cost more than it saved, 0.08 to 0.34 ms in four views of the Bistro on a GeForce RTX 3060.
//
// A page with things that move, or with leaves in the wind, or whose shape is still on its way, says nothing. Then all is as usual.

/// 1 leaves the sun out of such tiles, `hidden_sun` in trial.rs.
const TRIAL_HIDDEN_SUN = 0u;
/// As shadow/store.wgsl has them: cells a side of a page, and the words of each slot. The first is the page + 1 they are about.
const HIDE_CELLS = 16u; const HIDE_WORDS = 257u;

/// The cells of a level of the sun that all of a tile looks through, at most 8 x 8, and the depth of what is nearest to the sun
/// there. `many` is 0 where nobody can say.
struct SunCells { level: u32, lo: vec2<u32>, many: vec2<u32>, limit: f32 }
fn sun_cells(tile: Extent) -> SunCells {
    var cells: SunCells;
    if shadow_views[6].light == 0u || !has_sun_shadow() || tile.lo.x > tile.hi.x { return cells; }
    // While the sun turns, the levels are drawn anew one after the other, and a pixel may read one with another direction than ours.
    if shadow_views[7].light == 0u { return cells; }
    let sun = environment.sun_direction;
    let eye = max(abs(tile.lo), abs(tile.hi));
    let half = (tile.hi - tile.lo) * 0.5 * 1.75;
    // As wide as `sun_look` looks, from the texels that the farthest pixel may ask.
    let slope = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0)) / max(environment.sun_cos_radius, 0.1);
    let search = max(slope * 50.0, SHADOW_SHARP * max(shadow_views[0].texel_m, 2.0 * sun_pixel(eye)));
    // The finest level that has the tile and all it looks at in 7 cells, wherever they begin.
    let across = 2.0 * (length(half) + search);
    let cell = 8.0 * shadow_views[0].texel_m;
    cells.level = u32(clamp(ceil(log2(max(across / (6.0 * cell), 1.0))), 0.0, f32(SUN_LEVELS - 1u)));
    let texel = shadow_views[cells.level].texel_m;
    let above = SHADOW_OFFSET * max(texel, 2.0 * sun_pixel(eye)) + shadow_level_of_detail(eye);

    let normals_lo = min(tile.normal_lo * sun, tile.normal_hi * sun);
    let normals_hi = max(tile.normal_lo * sun, tile.normal_hi * sun);
    // The bits of a leaf may be those of its other side.
    let most = max(dot(normals_hi, vec3<f32>(1.0)), select(-1.0, -dot(normals_lo, vec3<f32>(1.0)), TRIAL_LEAF_BITS != 0u || forest_sun()));
    let facing = clamp(-most, 0.15, 1.0);
    let steep = sqrt(1.0 - facing * facing) / facing;

    let m = shadow_views[cells.level].view_proj;
    let clip = (m * vec4<f32>((tile.lo + tile.hi) * 0.5 - shadow_views[cells.level].origin, 1.0)).xyz;
    let reach = half + search + above;
    let spread = abs(m[0].xyz) * reach.x + abs(m[1].xyz) * reach.y + abs(m[2].xyz) * reach.z;
    if any(abs(clip.xy) + spread.xy >= vec2<f32>(0.999)) { return cells; }
    // Depth grows towards the sun. A coarse shape may stand a few texels nearer to it than the fine one.
    cells.limit = clip.z + spread.z + (search * steep + 4.0 * texel) / SUN_DEPTH_RANGE;
    let first = vec2<u32>(sun_texel(clip + vec3<f32>(-spread.x, spread.y, 0.0))) / (SHADOW_PAGE / HIDE_CELLS);
    let last = vec2<u32>(sun_texel(clip + vec3<f32>(spread.x, -spread.y, 0.0))) / (SHADOW_PAGE / HIDE_CELLS);
    if any(last - first >= vec2<u32>(8u)) { return cells; }
    cells.lo = first;
    cells.many = last - first + 1u;
    return cells;
}
/// Whether the sun may shine through one of these cells. Each pixel of the tile asks about another one.
fn sun_comes_through(cells: SunCells, index: u32) -> bool {
    if cells.many.x == 0u { return true; }
    let at = vec2<u32>(index & 7u, index >> 3u);
    if any(at >= cells.many) { return false; }
    let cell = cells.lo + at;
    let entry = sun_entry(cells.level, cell / HIDE_CELLS);
    let slot = shadow_table[entry];
    if slot == 0u { return true; }
    let words = shadow_views[6].light + (slot - 1u) * HIDE_WORDS;
    if shadow_table[words] != entry + 1u { return true; }
    let inside = cell % HIDE_CELLS;
    return bitcast<f32>(shadow_table[words + 1u + inside.y * HIDE_CELLS + inside.x] & 0x7fffffffu) <= cells.limit;
}
