//! Each page brings its wind weights. Reduce them once before publishing
//! the page, including on reload. The file and CPU grouping stay intact.
use super::*;
#[cfg(test)]
mod tests;
use horizon_nanite::payload::ClusterReader;

pub(super) fn pack(c: &mut GpuClusterHeader, page: &[u32]) {
    if c.layout_bits & CLUSTER_SWAYS == 0 { return; }
    c.counts[3] = 0;
    let Some(data) = page.get(c.data_offset as usize..) else { return };
    let Some(reader) = ClusterReader::new(data, c) else { return };
    let power = (c.layout_bits >> SWAY_SHIFT & 31).min(27);
    let metres = 2f32.powi((c.layout_bits >> ROOM_SHIFT & 31) as i32 - 16);
    let unit = f32::from_bits(data[3]) * (1u32 << power) as f32 / metres;
    if !(0.0..=1.0).contains(&unit) || reader.vertex_count() == 0 { return; }
    let (mut lo, mut hi, mut limb, mut leaf) = (127, 0, 0, 0);
    for i in 0..reader.vertex_count() {
        let word = reader.last_word(i);
        lo = lo.min(word & 127);
        hi = hi.max(word & 127);
        limb = limb.max(word >> 7 & 127);
        leaf = leaf.max(word >> 14 & 63);
    }
    // Only the CPU needs the group number. A zero high byte selects
    // the original conservative bounds for absent or external payloads.
    if c.layout_bits & CLUSTER_BRICKS != 0 {
        // Older files clip the outer cells to the mesh. Include their
        // full lattice boxes, including the free space used by flutter.
        let at = horizon_nanite::payload::cluster_words(reader.vertex_count(), reader.triangle_count(), c.layout_bits);
        let Some(lattice) = data.get(at..at + 4 + reader.vertex_count() / 4 * 5) else { return };
        let cell = f32::from_bits(lattice[3]);
        for brick in lattice[4..].chunks_exact(5) {
            let origin = [brick[2] & 2047, brick[2] >> 11 & 2047, brick[2] >> 22];
            for axis in 0..3 {
                let mid = f32::from_bits(lattice[axis]) + (4 * origin[axis] + 2) as f32 * cell;
                c.half_extent[axis] = c.half_extent[axis].max((mid - c.cull_center[axis]).abs() + 2.0 * cell);
            }
        }
    }
    c.group = lo | hi << 7 | limb << 14 | leaf << 21;
    c.counts[3] = 1 + (unit * 128.0).floor() as u8;
}

pub(super) fn upload(gpu: &Gpu, scene: &SceneResources, mesh: &mut Mesh, page: u32, block: &[u8], scratch: &mut Vec<GpuClusterHeader>) {
    if mesh.asset.header().flags & CLUSTER_SWAYS == 0 { return; }
    let record = &mesh.asset.pages()[(page - mesh.pages.start) as usize];
    let first = record.first_cluster;
    let clusters = &mesh.asset.clusters()[first as usize..(first + record.cluster_count) as usize];
    let Ok(words) = bytemuck::try_cast_slice::<u8, u32>(block) else { return };
    scratch.clear();
    for mut c in clusters.iter().copied() {
        if is_root(&c) && matches!(mesh.coarsest, Coarsest::Shared { .. }) {
            let Some(root) = mesh.asset.coarsest() else { return };
            c.page = mesh.pages.end;
            c.data_offset -= root.start;
            pack(&mut c, root.words);
        } else {
            c.page += mesh.pages.start;
            pack(&mut c, words);
        }
        if c.child_page != NONE { c.child_page += mesh.pages.start; }
        scratch.push(c);
    }
    if let Some(p) = &mut mesh.parents {
        p.add((page - mesh.pages.start) as usize, first as usize, scratch);
    }
    write_items(gpu, &scene.headers, mesh.headers.start + first, scratch);
}
