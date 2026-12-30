// counted.wgsl: how much work the light of a pixel is, for `light_counts` in trial.rs. Goes in front of
// tile_bits.wgsl, which calls `count_pixel` once it knows a pixel. What lighting.wgsl reads of the shadow maps by itself is read
// here once more and thrown away, so a frame that counts takes longer than others.
/// For each `COUNTED_*` how many pixels had 0, 1, 2 and so on, and in the last place all with that many or more.
@group(0) @binding(14) var<storage, read_write> counted: array<atomic<u32>>;
const COUNTED_PLACES = 512u;
/// Lamps in the list of the pixel, lamps whose light arrives if nothing is in the way, reads of the shadow maps for the bits, and
/// the same while lighting shades. Then lamps whose shadow a pixel wants to know, those of them for which 4 x 4 pixels all say the same,
/// and those for which the whole tile does. What nobody disagrees about could be kept for the next frames.
const COUNTED_LISTED = 0u; const COUNTED_REACHING = 1u; const COUNTED_READS = 2u; const COUNTED_READS_LATER = 3u;
const COUNTED_ASKING = 4u; const COUNTED_CALM = 5u; const COUNTED_CALM_TILE = 6u;
/// Lamps for which a pixel has to look for plants that sway, first in their view and then around the page, and the same for the sun.
const COUNTED_PLANT_VIEWS = 7u; const COUNTED_PLANT_PAGES = 8u; const COUNTED_PLANT_SUN = 9u;

/// How many lamps the list of the tile has that the pixel goes over.
var<private> tile_listed: u32 = 0u;

fn count_one(what: u32, many: u32) { atomicAdd(&counted[what * COUNTED_PLACES + min(many, COUNTED_PLACES - 1u)], 1u); }

/// Call it where all reads for the bits of the pixel are done.
fn count_pixel(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>) {
    count_one(COUNTED_READS, shadow_reads);
    count_one(COUNTED_PLANT_VIEWS, plant_asks.x);
    count_one(COUNTED_PLANT_PAGES, plant_asks.y);
    count_one(COUNTED_PLANT_SUN, plant_asks.z);
    shadow_reads = 0u;
    let leaf = is_leaf(pixel) && !is_left_out(LEFT_LAYERS);
    let noise = shadow_noise(pixel, 0u);
    let sun = environment.sun_direction;
    if TRIAL_LEAF_BITS == 0u && !forest_sun() && leaf && (environment.flags & 4u) != 0u && any(environment.sun_color > vec3<f32>(0.0)) && dot(normal, sun) > 0.0
        && !is_left_out(LEFT_SUN_SHADOW) {
        _ = sun_shadow(position, -normal, sun, environment.sun_cos_radius, noise);
    }
    var reaching = 0u;
    let words = select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS));
    let first = froxel_of(position) * 32u;
    for (var word = 0u; word < words; word++) {
        var here = light_masks[first + word];
        while here != 0u {
            let i = word * 32u + firstTrailingBit(here);
            here &= here - 1u;
            let from_light = position - lights[i].position;
            let distance = max(length(from_light), 1.0e-6);
            let along = from_light / distance;
            if distance >= lights[i].range || (lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer) { continue; }
            let behind = dot(normal, along) > 0.0;
            if behind && !leaf { continue; }
            reaching += 1u;
            let slot = lamp_slots[i];
            let has_bits = slot != LAMP_ALONE && (!behind || TRIAL_LEAF_LAMPS != 0u);
            if is_left_out(LEFT_LAMP_SHADOWS) || slot == LAMP_OPEN || has_bits { continue; }
            _ = local_shadow(i, lights[i].position, lights[i].source_radius, position, select(normal, -normal, behind), noise);
        }
    }
    count_one(COUNTED_LISTED, tile_listed);
    count_one(COUNTED_REACHING, reaching);
    count_one(COUNTED_READS_LATER, shadow_reads);
}
