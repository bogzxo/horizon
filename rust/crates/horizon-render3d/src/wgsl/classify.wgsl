// classify.wgsl: sorts 8 x 8 tiles by the shader classes of their pixels (plan section 6.2).
//
// `class_tiles` starts with dispatch arguments for each class, as (TILE_ROW, rows, 1, tiles), and then has a
// list of tiles a class, packed as x | y << 16. A row is TILE_ROW workgroups, because one long row would pass
// the limit of 65,535 workgroups in 4K. A class shader leaves where its place is past the number of tiles.
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(2) @binding(0) var<storage, read> materials: array<GpuMaterial>;
@group(2) @binding(1) var<storage, read> instance_materials: array<u32>;
@group(2) @binding(2) var<storage, read_write> class_tiles: array<atomic<u32>>;
const CLASSES = 16u;
const TILE_ROW = 64u;
var<workgroup> tile_classes: atomic<u32>;

@compute @workgroup_size(8, 8)
fn cs_classify(@builtin(workgroup_id) tile: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>,
               @builtin(local_invocation_index) local: u32) {
    if all(id.xy < textureDimensions(visibility)) {
        let v = textureLoad(visibility, id.xy, 0).xy;
        if v.x != 0u {
            let item = visible_clusters[v.x - 1u];
            let slot = triangle(item.cluster, cluster_data(item.cluster), v.y).material_slot;
            let material = instance_materials[instances[item.instance].material_base + slot];
            atomicOr(&tile_classes, 1u << (materials[material].shader_class & 15u));
        }
    }
    workgroupBarrier();
    if local < CLASSES && ((atomicLoad(&tile_classes) >> local) & 1u) != 0u {
        let capacity = (arrayLength(&class_tiles) - CLASSES * 4u) / CLASSES;
        let at = atomicAdd(&class_tiles[local * 4u + 3u], 1u);
        if at % TILE_ROW == 0u { atomicAdd(&class_tiles[local * 4u + 1u], 1u); }
        atomicStore(&class_tiles[CLASSES * 4u + local * capacity + at], tile.x | (tile.y << 16u));
    }
}
