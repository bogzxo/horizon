// on_tiles.wgsl (glass): the pixel of an invocation in a pass that runs over the tiles. Goes after tiles.wgsl.
@group(0) @binding(10) var<storage, read> glass_tiles: GlassTiles;

/// Off every image where the list has no more tiles.
fn pixel_of(group: vec3<u32>, local: vec3<u32>) -> vec2<u32> {
    let at = group.x * GLASS_ROWS + group.y;
    if at >= glass_tiles.count { return vec2<u32>(0xffffffffu); }
    return place_of_tile(glass_tiles.places[at]) * 8u + local.xy;
}
