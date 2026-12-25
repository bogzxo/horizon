// hidden.wgsl: which lamps a tile of 8 x 8 pixels needn't ask, because all of it lies far behind something for them, and whether it
// needs to ask for the sun. Goes after shadow_bits.wgsl and tile_reach.wgsl, into a pass that has the shadow maps.
//
// Each side of a lamp that anybody asks for has a page with its whole view, and shadow/hides.wgsl writes into the table how far that
// page lets light through at least, in cells of 8 x 8 texels. What lies behind that with room to spare lies in the dark in the finer
// pages too. A wall, a floor or a counter does that for whole rooms, and one invocation finds it out for all 64 pixels, with a few
// reads of the table in place of eight pixels that look into the maps.
//
// A side with things that move, or with leaves in the wind, or whose shape is still on its way, says nothing. Then all is as usual.

/// 1 leaves such lamps out, see trial.rs.
const TRIAL_HIDDEN_LAMPS = 0u;
/// The same for the sun, `hidden_sun`.
const TRIAL_HIDDEN_SUN = 0u;
/// The level of a lamp's side that is one page, and where it stands among the side's places in the table.
const WHOLE_LEVEL = 3u; const WHOLE_PLACE = 84u;
/// As shadow/store.wgsl has them: cells a side of a page, and the words of each slot. The first is the page + 1 they are about.
const HIDE_CELLS = 16u; const HIDE_WORDS = 257u;
/// Cells a side that are looked at. What covers more is hardly ever hidden.
const MOST_CELLS = 4u;

/// Whether none of the light of a lamp arrives in the tile.
fn is_hidden_from(i: u32, tile: Extent, leaf: bool) -> bool {
    let first = first_local_view(i);
    let table = shadow_views[6].light;
    if first == 0u || table == 0u { return false; }
    let origin = shadow_views[first].origin;
    // The maps of a lamp on its way are those of another place.
    if any(abs(origin - lights[i].position) > vec3<f32>(1.0e-3)) { return false; }
    let middle = (tile.lo + tile.hi) * 0.5 - origin;
    // A pixel also counts what its neighbours have found, up to three pixels outside of the tile.
    let half = (tile.hi - tile.lo) * 0.5 * 1.75;
    let away = max(abs(middle - half), abs(middle + half));
    let far = length(away);

    // How far from its place a pixel looks: as wide as the search of `lamp_read` gets in the level that is asked for, and above its
    // surface as it does where only the coarsest level has an answer.
    let eye = max(abs(tile.lo), abs(tile.hi));
    let finest = shadow_views[first].texel_m * far;
    let coarsest = finest * f32(1u << WHOLE_LEVEL);
    let asked = 1.5 * max(finest, sun_pixel(eye) * exp2(bitcast<f32>(shadow_table[SHADOW_COARSER])));
    let search = max(lights[i].source_radius * 2.0, SHADOW_SHARP * min(asked, coarsest));
    let above = SHADOW_OFFSET * coarsest + shadow_level_of_detail(eye);
    let reach = search + above;
    // The places of a filter lie in the plane of the surface, so where the light grazes it they come nearer to the lamp.
    let a = tile.normal_lo * (middle - half);
    let b = tile.normal_lo * (middle + half);
    let c = tile.normal_hi * (middle - half);
    let d = tile.normal_hi * (middle + half);
    let facing = clamp(-dot(max(max(a, b), max(c, d)), vec3<f32>(1.0)) / far, 0.15, 1.0);
    let steep = select(sqrt(1.0 - facing * facing) / facing, 1.0 / 0.15, leaf);

    let view = local_view(first, middle);
    let m = shadow_views[view].view_proj;
    let clip = m * vec4<f32>(middle, 1.0);
    let spread = abs(m[0]) * half.x + abs(m[1]) * half.y + abs(m[2]) * half.z;
    let nearest = clip.w - spread.w - reach - search * steep;
    if nearest <= m[3].z { return false; }
    let farthest = clip.w + spread.w + reach;
    let wide = spread.xy + reach * vec2<f32>(length(vec3<f32>(m[0].x, m[1].x, m[2].x)), length(vec3<f32>(m[0].y, m[1].y, m[2].y)));
    let low = min((clip.xy - wide) / nearest, (clip.xy - wide) / farthest);
    let high = max((clip.xy + wide) / nearest, (clip.xy + wide) / farthest);
    // Another side of the lamp would have a say too.
    if any(low <= vec2<f32>(-1.0)) || any(high >= vec2<f32>(1.0)) { return false; }
    // The rows of the page count from the top.
    let lo = vec2<u32>(vec2<f32>(low.x * 0.5 + 0.5, 0.5 - high.y * 0.5) * f32(HIDE_CELLS));
    let hi = vec2<u32>(vec2<f32>(high.x * 0.5 + 0.5, 0.5 - low.y * 0.5) * f32(HIDE_CELLS));
    if any(hi - lo >= vec2<u32>(MOST_CELLS)) { return false; }

    let answer = lamp_answer(view, WHOLE_LEVEL, vec2<u32>(0u));
    if answer == 0u { return false; }
    let words = table + ((answer & 0xffffu) - 1u) * HIDE_WORDS;
    if shadow_table[words] != shadow_views[view].page_table_base + WHOLE_PLACE + 1u { return false; }
    // A depth is the near plane over the distance. The coarse shape may stand a little nearer than the fine one, by a few texels.
    let limit = m[3].z / nearest * (1.0 + 8.0 / f32(SHADOW_PAGE));
    for (var y = lo.y; y <= hi.y; y++) {
        for (var x = lo.x; x <= hi.x; x++) {
            if bitcast<f32>(shadow_table[words + 1u + y * HIDE_CELLS + x]) <= limit { return false; }
        }
    }
    return true;
}

/// The way to the sun that a level was drawn for.
fn sun_depth_row(m: mat4x4<f32>) -> vec3<f32> { return normalize(vec3<f32>(m[0].z, m[1].z, m[2].z)); }

/// The cells of a level of the sun that all of a tile looks through, at most 8 x 8, and the depth of what is nearest to the sun
/// there. `many` is 0 where nobody can say.
struct SunCells { level: u32, lo: vec2<u32>, many: vec2<u32>, limit: f32 }
fn sun_cells(tile: Extent) -> SunCells {
    var cells: SunCells;
    if shadow_views[6].light == 0u || !has_sun_shadow() || tile.lo.x > tile.hi.x { return cells; }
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
    let most = max(dot(normals_hi, vec3<f32>(1.0)), select(-1.0, -dot(normals_lo, vec3<f32>(1.0)), TRIAL_LEAF_BITS != 0u));
    let facing = clamp(-most, 0.15, 1.0);
    let steep = sqrt(1.0 - facing * facing) / facing;

    let m = shadow_views[cells.level].view_proj;
    // While the sun turns, the levels are drawn anew one after the other, and a pixel may read a finer one with the new direction.
    if distance(sun_depth_row(m), sun_depth_row(shadow_views[0].view_proj)) > 1.0e-4 { return cells; }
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
    return bitcast<f32>(shadow_table[words + 1u + inside.y * HIDE_CELLS + inside.x]) <= cells.limit;
}
