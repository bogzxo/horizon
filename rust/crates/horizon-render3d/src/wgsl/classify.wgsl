// classify.wgsl: sorts 8 x 8 tiles by the shader classes of their pixels (plan section 6.2).
//
// `class_tiles` starts with dispatch arguments for each class, as (TILE_ROW, rows, 1, tiles), and then has a
// list of tiles a class, packed as x | y << 16. A row is TILE_ROW workgroups, because one long row would pass
// the limit of 65,535 workgroups in 4K. A class shader leaves where its place is past the number of tiles.
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(2) @binding(2) var<storage, read_write> class_tiles: array<atomic<u32>>;
const CLASSES = 16u;
const TILE_ROW = 64u;
/// Whether tiles in which nothing standard has bricks, wind, bones, colours at its vertices or a material from three sides
/// go to a list and a shorter shader of their own, see trial.rs.
const TRIAL_PLAIN_TILES = 0u;
const PLAIN_TILES = 8u;
const TRIAL_PLANT_TILES = 1u;
/// In `tile_classes`, a standard pixel that has one of these.
const NOT_PLAIN = 0x10000u;
var<workgroup> tile_classes: atomic<u32>;

/// Whether a pixel of the same tile to the left or above shows the same triangle, which then has said everything about this one.
fn is_known(pixel: vec2<u32>, visible: vec2<u32>) -> bool {
    if (pixel.x & 7u) != 0u && all(textureLoad(visibility, pixel - vec2<u32>(1u, 0u), 0).xy == visible) { return true; }
    return (pixel.y & 7u) != 0u && all(textureLoad(visibility, pixel - vec2<u32>(0u, 1u), 0).xy == visible);
}

/// Adds the classes that a pixel shows to those of its tile.
fn add_classes(pixel: vec2<u32>, visible: vec2<u32>) {
    if visible.x == 0u || is_known(pixel, visible) { return; }
    let item = visible_clusters[visible.x - 1u];
    let data = cluster_data(item.cluster);
    let own = triangle(item.cluster, data, visible.y);
    let base = instances[item.instance].material_base;
    let material = instance_materials[base + own.material_slot];
    let shader = materials[material].shader_class & 15u;
    var bits = 1u << shader;
    if TRIAL_PLAIN_TILES != 0u && shader == 0u {
        let has = headers[item.cluster].layout_bits;
        let plain = (has & (CLUSTER_BRICKS | CLUSTER_SWAYS | CLUSTER_BONES)) == 0u && (has & 255u) == 2u
            && !uses_shapes(item.cluster, item.instance, false) && !uses_shapes(item.cluster, item.instance, true)
            && (materials[material].flags & 2u) == 0u;                          // MATERIAL_TRIPLANAR
        bits |= select(NOT_PLAIN, 0u, plain);
    }
    if has_bricks(item.cluster) {
        // Large slots cannot vary within one brick. For packed slots
        // avoid fetching the same material through all four corners.
        if TRIAL_PLANT_TILES == 0u || own.material_slot < 16u {
            let look = brick_look(item.cluster, data, own.vertices.x);
            var seen = 1u << (own.material_slot & 15u);
            for (var i = 0u; i < 4u; i++) {
                let slot = slot_in(look, i, own.material_slot);
                let flag = 1u << (slot & 15u);
                if TRIAL_PLANT_TILES == 0u || (seen & flag) == 0u {
                    bits |= 1u << (materials[instance_materials[base + slot]].shader_class & 15u);
                    seen |= flag;
                }
            }
        }
    }
    atomicOr(&tile_classes, bits);
}
/// Puts the tile on the lists of its classes, one invocation for each, once all its pixels have been looked at.
fn list_tile(tile: vec2<u32>, local: u32) {
    var classes = atomicLoad(&tile_classes);
    // Both use the same surface and weather functions. Keep the
    // per-pixel class in the G-buffer, just share the tile dispatch.
    if TRIAL_PLANT_TILES != 0u && (classes & (1u << 5u)) != 0u {
        classes = (classes & ~(1u << 5u)) | 1u | NOT_PLAIN;
    }
    if TRIAL_PLAIN_TILES != 0u && (classes & (NOT_PLAIN | 1u)) == 1u { classes ^= 1u | (1u << PLAIN_TILES); }
    if local < CLASSES && ((classes >> local) & 1u) != 0u {
        let capacity = (arrayLength(&class_tiles) - CLASSES * 4u) / CLASSES;
        let at = atomicAdd(&class_tiles[local * 4u + 3u], 1u);
        if at % TILE_ROW == 0u { atomicAdd(&class_tiles[local * 4u + 1u], 1u); }
        atomicStore(&class_tiles[CLASSES * 4u + local * capacity + at], tile.x | (tile.y << 16u));
    }
}

@compute @workgroup_size(8, 8)
fn cs_classify(@builtin(workgroup_id) tile: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>,
               @builtin(local_invocation_index) local: u32) {
    if all(id.xy < textureDimensions(visibility)) { add_classes(id.xy, textureLoad(visibility, id.xy, 0).xy); }
    workgroupBarrier();
    list_tile(tile.xy, local);
}
