//! The `.hmesh` file (plan section 4.6).
//!
//! ```text
//! 0        HMeshHeader
//! 144      GpuClusterHeader[]
//!          GpuBvhNode[]
//!          HMeshPage[], and right behind it the u32[] of page parents
//!          collision    u32 positions, u32 triangles, u32 slots, u32 colours, f32x3[], u32x3[], u8[], u8x4[]
//!          sdf          u32x3 size, f32 voxel, f32x3 origin, f32 range, i8[]
//!          strings      a slot: u32 raster class, f32 metres of a texture, u32 length, UTF-8 padded to 4 bytes
//!                       the source: u32 length, UTF-8 padded to 4 bytes
//!          BLAKE3 of every byte before it
//! 4096-aligned          pages, 128 KiB each
//! ```
//!
//! Every section starts on 16 bytes, right behind the one before it, and gaps are zero. So a mesh has one
//! encoding only, and a reader can work out where each section has to be before it believes the file.
//!
//! A file may come from anywhere. Nothing is allocated before it is known to fit in the bytes that are
//! there, and every number that is later used as an index, here or on the GPU, is checked once here.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use bincode::Options;
use bytemuck::{AnyBitPattern, NoUninit, Pod, Zeroable};

use crate::gpu::{
    BVH_LEAF, CLUSTER_BRICKS, GpuBvhNode, GpuClusterHeader, HMeshHeader, HMeshPage, MAX_TRIANGLES, MAX_VERTICES, NONE,
    PAGE_BYTES,
};
use crate::gpu::{CLUSTER_BONES, CLUSTER_COLORS, CLUSTER_ONE_SLOT, CLUSTER_SWAYS, PLACE_SHIFT};
use crate::mesh3d::RasterClass;
use crate::mesh3d::rig::Rig;
use crate::page::is_root;
use crate::payload::{
    BRICK_TRIANGLES, BRICK_WORDS, ClusterReader, SHAPE_COUNT_SHIFT, bone_layout, bones_of, has_shapes,
    shape_rows_are_sound, vertex_layout, words_of,
};
use crate::{
    Coarsest, CollisionMesh, CookedSlot, HMESH_MAGIC, HMESH_VERSION, HMeshError, MAX_BVH_LEVELS, MeshAsset, NaniteMesh,
    ROOT_ERROR, SdfVolume, rooms,
};

pub(crate) const HEADER_BYTES: usize = size_of::<HMeshHeader>();
/// Pages start on this, so that a reader can bypass the file cache.
pub const PAGE_ALIGNMENT: u64 = 4096;
const DIGEST_BYTES: usize = 32;
/// Voxels along one side of a distance field.
const MAX_SDF_SIDE: u32 = 64;
/// Clusters of a leaf are numbered in 26 bits.
const MAX_CLUSTERS: u32 = 1 << 26;
/// A slot is a byte in a triangle.
const MAX_SLOTS: u32 = 256;

/// Everything of a mesh but its pages.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tables {
    pub header: HMeshHeader,
    pub clusters: Vec<GpuClusterHeader>,
    pub bvh: Vec<GpuBvhNode>,
    pub pages: Vec<HMeshPage>,
    pub page_parents: Vec<u32>,
    pub collision: CollisionMesh,
    pub sdf: SdfVolume,
    pub slots: Vec<CookedSlot>,
    pub source: String,
    pub rig: Option<Arc<Rig>>,
}

pub(crate) fn write(mesh: &NaniteMesh, out: &mut impl io::Write) -> io::Result<()> {
    let refuse =
        |e: HMeshError| io::Error::new(io::ErrorKind::InvalidInput, format!("the mesh cannot be written: {e}"));
    let counts = [
        (mesh.header.cluster_count as usize, mesh.clusters.len(), "cluster count"),
        (mesh.header.bvh_node_count as usize, mesh.bvh.len(), "BVH node count"),
        (mesh.header.page_count as usize, mesh.pages.len(), "page count"),
        (mesh.header.material_slot_count as usize, mesh.slots.len(), "slot count"),
        (parent_count(&mesh.pages) as usize, mesh.page_parents.len(), "page parents"),
        (mesh.pages.len() * PAGE_BYTES, mesh.page_data.len() * 4, "page data"),
        (sdf_voxels(mesh.sdf.size), mesh.sdf.distances.len(), "distance field"),
    ];
    if let Some((_, _, section)) = counts.into_iter().find(|(named, held, _)| named != held) {
        return Err(refuse(damaged(section, "the header doesn't match the mesh")));
    }
    // Whatever is written has to be readable. That is cheaper to find out now than in a player's hands.
    check(&mesh.header, &mesh.clusters, &mesh.bvh, &mesh.pages, &mesh.page_parents).map_err(refuse)?;

    let mut file = vec![0; HEADER_BYTES];
    let mut header = HMeshHeader { magic: HMESH_MAGIC, version: HMESH_VERSION, ..mesh.header };
    header.clusters_offset = start_section(&mut file);
    push(&mut file, &mesh.clusters);
    header.bvh_offset = start_section(&mut file);
    push(&mut file, &mesh.bvh);
    header.page_index_offset = start_section(&mut file);
    let index_at = file.len();
    push(&mut file, &mesh.pages);
    push(&mut file, &mesh.page_parents);

    header.collision_offset = start_section(&mut file);
    let collision = &mesh.collision;
    let counts = [collision.positions.len(), collision.indices.len(), collision.slots.len(), collision.colors.len()];
    push(&mut file, &counts.map(|count| count as u32));
    push(&mut file, &collision.positions);
    push(&mut file, &collision.indices);
    push(&mut file, &collision.slots);
    push(&mut file, &collision.colors);

    header.sdf_offset = start_section(&mut file);
    push(&mut file, &mesh.sdf.size);
    push(&mut file, &[mesh.sdf.voxel]);
    push(&mut file, &mesh.sdf.origin);
    push(&mut file, &[mesh.sdf.range]);
    push(&mut file, &mesh.sdf.distances);

    header.strings_offset = start_section(&mut file);
    for slot in &mesh.slots {
        push(&mut file, &[slot.raster as u32, slot.texture_metres.to_bits()]);
        push_text(&mut file, &slot.name);
    }
    push_text(&mut file, &mesh.source);
    if bones_of(mesh.header.flags) as usize != mesh.rig.as_ref().map_or(0, |rig| rig.bones.len()) {
        return Err(refuse(damaged("bones", "the header refers to missing bones")));
    }
    if let Some(rig) = &mesh.rig {
        let mut bytes = bincode::serialize(rig.as_ref()).map_err(io::Error::other)?;
        // A mesh without any has the same file as before there were some.
        if !rig.soft.regions.is_empty() {
            bytes.extend(SOFT);
            bytes.extend(bincode::serialize(&rig.soft).map_err(io::Error::other)?);
        }
        if !rig.zones.is_empty() {
            bytes.extend(ZONES);
            bytes.extend(bincode::serialize(&rig.zones).map_err(io::Error::other)?);
        }
        if !rig.rooms.is_empty() {
            bytes.extend(ROOMS);
            bytes.extend((rig.rooms.len() as u32).to_le_bytes());
            bytes.extend(bytemuck::cast_slice::<_, u8>(&rig.rooms));
        }
        if !rig.morphs.is_empty() {
            bytes.extend(MORPHS);
            bytes.extend(bincode::serialize(&rig.morphs).map_err(io::Error::other)?);
        }
        bytes.extend(&rig.beside);
        push(&mut file, &[bytes.len() as u32]);
        file.extend(&bytes);
        file.resize(file.len().next_multiple_of(4), 0);
    }

    let tables_end = (file.len() + DIGEST_BYTES) as u64;
    header.pages_offset = tables_end.next_multiple_of(PAGE_ALIGNMENT);
    header.file_bytes = header.pages_offset + (mesh.pages.len() * PAGE_BYTES) as u64;
    for (page, record) in mesh.pages.iter().enumerate() {
        let placed = HMeshPage { offset: page_offset(&header, page as u32), ..*record };
        let at = index_at + page * size_of::<HMeshPage>();
        file[at..at + size_of::<HMeshPage>()].copy_from_slice(bytemuck::bytes_of(&placed));
    }
    file[..HEADER_BYTES].copy_from_slice(bytemuck::bytes_of(&header));
    let digest = blake3::hash(&file);
    file.extend_from_slice(digest.as_bytes());
    file.resize(header.pages_offset as usize, 0);
    read_tables(&file, header.file_bytes).map_err(refuse)?;
    out.write_all(&file)?;
    // The engine's targets are little-endian, and `gpu.rs` is uploaded as it is, so words are bytes here.
    out.write_all(bytemuck::cast_slice(&mesh.page_data))
}

pub(crate) fn read(bytes: &[u8]) -> Result<NaniteMesh, HMeshError> {
    let tables = read_tables(bytes, bytes.len() as u64)?;
    let Tables { header, clusters, bvh, pages, page_parents, collision, sdf, slots, source, rig } = tables;
    let data = &bytes[header.pages_offset as usize..];
    for (page, (record, bytes)) in pages.iter().zip(data.as_chunks::<PAGE_BYTES>().0).enumerate() {
        if !hash_matches(record, bytes) {
            return Err(HMeshError::PageHash { page: page as u32 });
        }
    }
    let mesh = NaniteMesh {
        header,
        clusters,
        bvh,
        pages,
        page_parents,
        page_data: data.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect(),
        collision,
        sdf,
        slots,
        source,
        rig,
    };
    let targets = target_count(&mesh);
    for (id, header) in mesh.clusters.iter().enumerate() {
        check_payload(mesh.cluster_words(id as u32), header, mesh.header.material_slot_count, targets)
            .map_err(|what| damaged("pages", format!("cluster {id} {what}")))?;
    }
    Ok(mesh)
}

/// Whether the tables of a mesh lead only to places that are there. The renderer asks this of every mesh it takes,
/// also of those that never were in a file, because its shaders look nothing up twice.
pub fn check_tables(asset: &dyn MeshAsset) -> Result<(), HMeshError> {
    if has_shapes(asset.header().flags) != (target_count(asset) != 0) {
        return Err(damaged("shape keys", "names do not match the mesh layout"));
    }
    check(asset.header(), asset.clusters(), asset.bvh(), asset.pages(), asset.page_parents())
}

fn target_count(asset: &dyn MeshAsset) -> usize {
    asset.rig().map_or(0, |rig| rig.morphs.len())
}

/// Whether a page's 128 KiB are the ones that were cooked, and its triangles use only what their clusters have.
/// The tables have to be checked already.
pub fn page_is_sound(asset: &dyn MeshAsset, page: u32, bytes: &[u8]) -> bool {
    let Some(record) = asset.pages().get(page as usize).filter(|_| bytes.len() == PAGE_BYTES) else { return false };
    if !hash_matches(record, bytes) {
        return false;
    }
    let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    let own = record.first_cluster as usize..record.first_cluster as usize + record.cluster_count as usize;
    let targets = target_count(asset);
    asset.clusters()[own].iter().all(|cluster| {
        let words = words.get(cluster.data_offset as usize..).unwrap_or_default();
        check_payload(words, cluster, asset.header().material_slot_count, targets).is_ok()
    })
}

/// The same for the coarsest level that [`MeshAsset::coarsest`] gives, except for the hash, which is that of a whole
/// page. Whoever reads the page checks it.
pub fn coarsest_is_sound(asset: &dyn MeshAsset, coarsest: Coarsest<'_>) -> bool {
    let targets = target_count(asset);
    asset.clusters().iter().filter(|cluster| is_root(cluster)).all(|cluster| {
        let at = cluster.data_offset.checked_sub(coarsest.start).map(|at| at as usize);
        let words = at.and_then(|at| coarsest.words.get(at..at + words_of(cluster)));
        words.is_some_and(|words| check_payload(words, cluster, asset.header().material_slot_count, targets).is_ok())
    })
}

/// Whether a page's 128 KiB are the ones that were cooked.
pub fn hash_matches(record: &HMeshPage, bytes: &[u8]) -> bool {
    *blake3::hash(bytes).as_bytes() == record.digest
}

/// Where a page starts in the file.
fn page_offset(header: &HMeshHeader, page: u32) -> u64 {
    header.pages_offset + u64::from(page) * PAGE_BYTES as u64
}

/// The first 144 bytes. Checks what is needed to know how many bytes the tables take.
pub(crate) fn read_header(bytes: &[u8], file_bytes: u64) -> Result<HMeshHeader, HMeshError> {
    const SECTION: &str = "header";
    if bytes.get(..8).is_none_or(|magic| *magic != HMESH_MAGIC) {
        return Err(HMeshError::Magic);
    }
    let bytes = bytes.get(..HEADER_BYTES).ok_or(HMeshError::Truncated { section: SECTION })?;
    let header: HMeshHeader = bytemuck::pod_read_unaligned(bytes);
    if header.version != HMESH_VERSION {
        return Err(HMeshError::Version { found: header.version });
    }
    if file_bytes < header.file_bytes {
        return Err(HMeshError::Truncated { section: "pages" });
    }
    let pages = u64::from(header.page_count) * PAGE_BYTES as u64;
    let start = header.pages_offset;
    if header.file_bytes != file_bytes
        || start.checked_add(pages) != Some(file_bytes)
        || start < (HEADER_BYTES + DIGEST_BYTES) as u64
        || !start.is_multiple_of(PAGE_ALIGNMENT)
    {
        return Err(damaged(SECTION, "the declared sizes don't match the file size"));
    }
    Ok(header)
}

/// Reads and checks everything in front of the pages. `bytes` starts with the file and holds at least all
/// of that, `file_bytes` is the size of the whole file.
pub(crate) fn read_tables(bytes: &[u8], file_bytes: u64) -> Result<Tables, HMeshError> {
    let header = read_header(bytes, file_bytes)?;
    let head = usize::try_from(header.pages_offset).ok().and_then(|end| bytes.get(..end));
    let mut from = Sections { bytes: head.ok_or(HMeshError::Truncated { section: "tables" })?, at: HEADER_BYTES };

    from.start(header.clusters_offset, "clusters")?;
    let clusters: Vec<GpuClusterHeader> = from.array(header.cluster_count, "clusters")?;
    from.start(header.bvh_offset, "hierarchy")?;
    let bvh: Vec<GpuBvhNode> = from.array(header.bvh_node_count, "hierarchy")?;
    from.start(header.page_index_offset, "page index")?;
    let pages: Vec<HMeshPage> = from.array(header.page_count, "page index")?;
    let page_parents = from.array(parent_count(&pages), "page index")?;
    if let Some(page) = pages.iter().enumerate().position(|(i, p)| p.offset != page_offset(&header, i as u32)) {
        return Err(damaged("page index", format!("page {page} has a wrong position")));
    }

    from.start(header.collision_offset, "collision mesh")?;
    let collision = read_collision(&mut from)?;
    from.start(header.sdf_offset, "distance field")?;
    let sdf = read_sdf(&mut from)?;
    from.start(header.strings_offset, "names")?;
    if header.material_slot_count > MAX_SLOTS {
        return Err(damaged("names", format!("{} material slots exceed the maximum of {MAX_SLOTS}", header.material_slot_count)));
    }
    let mut slots = Vec::with_capacity(header.material_slot_count as usize);
    for _ in 0..header.material_slot_count {
        let raster = match from.word("names")? {
            0 => RasterClass::Opaque,
            1 => RasterClass::Masked,
            2 => RasterClass::Outlined,
            other => return Err(damaged("names", format!("unknown raster class {other}"))),
        };
        let texture_metres = f32::from_bits(from.word("names")?);
        if !(0.0..f32::INFINITY).contains(&texture_metres) {
            return Err(damaged("names", format!("a texture covers {texture_metres} m")));
        }
        slots.push(CookedSlot { name: from.text("names")?, raster, texture_metres });
    }
    let source = from.text("names")?;
    let bones = bones_of(header.flags);
    let shapes = has_shapes(header.flags);
    let rig = (bones != 0 || shapes).then(|| read_rig(&mut from, bones, header.cluster_count)).transpose()?;
    if shapes != rig.as_ref().is_some_and(|rig| !rig.morphs.is_empty()) {
        return Err(damaged("shape keys", "names do not match the mesh layout"));
    }

    let written = &from.bytes[..from.at];
    if from.take(DIGEST_BYTES, "names")? != blake3::hash(written).as_bytes() {
        return Err(damaged("tables", "hash mismatch"));
    }
    if from.at.next_multiple_of(PAGE_ALIGNMENT as usize) != from.bytes.len() || from.rest().iter().any(|b| *b != 0) {
        return Err(damaged("header", "unexpected data between the tables and the pages"));
    }
    check(&header, &clusters, &bvh, &pages, &page_parents)?;
    Ok(Tables { header, clusters, bvh, pages, page_parents, collision, sdf, slots, source, rig })
}

/// Stands in front of the soft parts of a body, behind its bones.
const SOFT: &[u8] = b"soft body 1\0";
/// Stands in front of the zones of a body, behind its soft parts.
const ZONES: &[u8] = b"body zones 2";
/// Stands in front of the number of entries and the table of [`rooms`], behind the zones.
const ROOMS: &[u8] = b"bone rooms 2";
/// Names, defaults and bounds of the shape keys, behind the pose rooms.
const MORPHS: &[u8] = b"shape keys 1";

fn read_rig(from: &mut Sections, bones: u32, clusters: u32) -> Result<Arc<Rig>, HMeshError> {
    const SECTION: &str = "bones";
    let length = from.word(SECTION)? as usize;
    let mut bytes = from.take(length, SECTION)?;
    // Without a limit a damaged length inside would ask for more memory than there is.
    let options = bincode::DefaultOptions::new().with_fixint_encoding().with_limit(length as u64);
    let mut rig: Rig = options.deserialize_from(&mut bytes).map_err(|e| damaged(SECTION, e.to_string()))?;
    if let Some(mut soft) = bytes.strip_prefix(SOFT) {
        rig.soft = options.deserialize_from(&mut soft).map_err(|e| damaged(SECTION, e.to_string()))?;
        bytes = soft;
    }
    if let Some(mut zones) = bytes.strip_prefix(ZONES) {
        rig.zones = options.deserialize_from(&mut zones).map_err(|e| damaged(SECTION, e.to_string()))?;
        bytes = zones;
    }
    if let Some((count, rest)) = bytes.strip_prefix(ROOMS).and_then(|rest| rest.split_first_chunk::<4>()) {
        let size = (u32::from_le_bytes(*count) as usize).checked_mul(size_of::<[f32; 4]>());
        let table = size.and_then(|size| rest.get(..size)).ok_or_else(|| damaged(SECTION, "their boxes are incomplete"))?;
        rig.rooms = table.as_chunks::<16>().0.iter().map(|entry| bytemuck::pod_read_unaligned(entry)).collect();
        bytes = &rest[table.len()..];
    }
    if let Some(mut morphs) = bytes.strip_prefix(MORPHS) {
        const SHAPES: &str = "shape keys";
        let count = morphs.first_chunk::<8>().map(|bytes| u64::from_le_bytes(*bytes))
            .ok_or_else(|| damaged(SHAPES, "the count is incomplete"))?;
        if count > crate::mesh3d::morph::MAX_TARGETS as u64 {
            return Err(damaged(SHAPES, "too many shape keys"));
        }
        rig.morphs = options.deserialize_from(&mut morphs).map_err(|e| damaged(SHAPES, e.to_string()))?;
        bytes = morphs;
    }
    // Whatever comes after the rig is not for this crate to judge.
    rig.beside = bytes.to_vec();
    from.take(length.next_multiple_of(4) - length, SECTION)?;
    if rig.bones.len() != bones as usize || !rig.is_sound() || !rooms::is_sound(&rig.rooms, clusters as usize, bones as usize) {
        return Err(damaged(SECTION, "they do not fit together"));
    }
    Ok(Arc::new(rig))
}

fn read_collision(from: &mut Sections) -> Result<CollisionMesh, HMeshError> {
    const SECTION: &str = "collision mesh";
    let [positions, triangles, slots, colors]: [u32; 4] = from.one(SECTION)?;
    if ![0, triangles].contains(&slots) || ![0, positions].contains(&colors) {
        return Err(damaged(SECTION, "materials or colors don't match the triangles"));
    }
    let mesh = CollisionMesh {
        positions: from.array(positions, SECTION)?.into(),
        indices: from.array(triangles, SECTION)?.into(),
        slots: from.array(slots, SECTION)?.into(),
        colors: from.array(colors, SECTION)?.into(),
    };
    if !mesh.positions.iter().flatten().all(|v| v.is_finite()) {
        return Err(damaged(SECTION, "a position isn't finite"));
    }
    if mesh.indices.iter().flatten().any(|v| *v >= positions) {
        return Err(damaged(SECTION, "a triangle refers to a missing vertex"));
    }
    Ok(mesh)
}

fn read_sdf(from: &mut Sections) -> Result<SdfVolume, HMeshError> {
    const SECTION: &str = "distance field";
    let head: [[u32; 4]; 2] = from.one(SECTION)?;
    let [[x, y, z, voxel], [ox, oy, oz, range]] = head;
    let size = [x, y, z];
    if size.iter().any(|side| *side > MAX_SDF_SIDE) {
        return Err(damaged(SECTION, format!("{size:?} voxels exceed the limit")));
    }
    let [voxel, range] = [voxel, range].map(f32::from_bits);
    let origin = [ox, oy, oz].map(f32::from_bits);
    let voxels = sdf_voxels(size);
    let usable = |v: f32| v.is_finite() && v > 0.0;
    if voxels > 0 && !(usable(voxel) && usable(range) && origin.iter().all(|v| v.is_finite())) {
        return Err(damaged(SECTION, "invalid scale"));
    }
    Ok(SdfVolume { size, origin, voxel, range, distances: from.array(voxels as u32, SECTION)? })
}

/// The parts of the tables that lead from one to the other. Everything a shader or the streamer uses as a
/// place in a buffer goes through here.
fn check(
    header: &HMeshHeader,
    clusters: &[GpuClusterHeader],
    bvh: &[GpuBvhNode],
    pages: &[HMeshPage],
    page_parents: &[u32],
) -> Result<(), HMeshError> {
    let bounds = [header.grid_origin, header.bounds_min, header.bounds_max];
    let sane = bounds.iter().flatten().all(|v| v.is_finite())
        && (0..3).all(|axis| header.bounds_min[axis] <= header.bounds_max[axis])
        && header.grid_step.is_finite()
        && header.grid_step > 0.0;
    if !sane {
        return Err(damaged("header", "invalid grid or bounds"));
    }
    if clusters.is_empty() || bvh.is_empty() || pages.is_empty() || clusters.len() >= MAX_CLUSTERS as usize {
        return Err(damaged("header", "no clusters, or too many"));
    }
    check_pages(clusters.len(), pages, page_parents)?;
    check_clusters(clusters, pages, page_parents, has_shapes(header.flags))?;
    check_bvh(bvh, clusters.len())
}

fn check_pages(clusters: usize, pages: &[HMeshPage], page_parents: &[u32]) -> Result<(), HMeshError> {
    const SECTION: &str = "page index";
    let mut next_cluster = 0u64;
    let mut next_parent = 0;
    for (id, page) in pages.iter().enumerate() {
        if u64::from(page.first_cluster) != next_cluster {
            return Err(damaged(SECTION, format!("the clusters of page {id} aren't contiguous")));
        }
        next_cluster += u64::from(page.cluster_count);
        if page.bytes as usize > PAGE_BYTES || !page.bytes.is_multiple_of(4) {
            return Err(damaged(SECTION, format!("page {id} has {} bytes", page.bytes)));
        }
        // Each entry belongs to one page. Shared ones would let a small file name very many.
        let own = parents_of(page);
        if own.start != next_parent {
            return Err(damaged(SECTION, format!("the parents of page {id} aren't contiguous")));
        }
        next_parent = own.end;
        let parents = page_parents.get(own).filter(|parents| parents.is_sorted_by(|a, b| a < b));
        // Coarse pages come first. That is what makes loading in rising order always find the parents.
        if parents.is_none_or(|parents| parents.iter().any(|p| *p as usize >= id)) {
            return Err(damaged(
                SECTION,
                format!("page {id} depends on later or unordered pages"),
            ));
        }
    }
    if next_cluster != clusters as u64 {
        return Err(damaged(SECTION, "some clusters aren't in any page"));
    }
    Ok(())
}

fn check_clusters(clusters: &[GpuClusterHeader], pages: &[HMeshPage], page_parents: &[u32], shapes: bool) -> Result<(), HMeshError> {
    for (page_id, page) in pages.iter().enumerate() {
        let page_id = page_id as u32;
        for id in page.first_cluster..page.first_cluster + page.cluster_count {
            let c = &clusters[id as usize];
            let wrong = |what: &str| Err(damaged("clusters", format!("cluster {id} {what}")));
            if c.page != page_id {
                return wrong("isn't in the page that lists it");
            }
            let [vertices, triangles, ..] = c.counts;
            let colors = c.layout_bits & CLUSTER_COLORS != 0;
            let known = match bones_of(c.layout_bits) {
                0 => vertex_layout(colors, c.layout_bits & CLUSTER_SWAYS != 0),
                bones => bone_layout(colors, bones) & (255 | CLUSTER_COLORS | CLUSTER_BONES),
            };
            if u32::from(vertices) > MAX_VERTICES
                || u32::from(triangles) > MAX_TRIANGLES
                || c.layout_bits & (255 | CLUSTER_COLORS | CLUSTER_SWAYS | CLUSTER_BONES) != known
            {
                return wrong("has an unknown layout");
            }
            let place_bits = c.layout_bits >> PLACE_SHIFT;
            if place_bits != 0 && c.layout_bits & CLUSTER_BRICKS != 0 || place_bits == 0 && c.layout_bits & CLUSTER_ONE_SLOT != 0 {
                return wrong("has an unknown layout");
            }
            let bricks = usize::from(vertices) / 4;
            let whole = usize::from(vertices) == bricks * 4 && usize::from(triangles) == bricks * BRICK_TRIANGLES;
            if c.layout_bits & CLUSTER_BRICKS != 0 && !whole {
                return wrong("has incomplete bricks");
            }
            if has_shapes(c.layout_bits)
                && (!shapes || c.layout_bits & CLUSTER_BRICKS != 0 || c.group >> SHAPE_COUNT_SHIFT == 0 || !is_root(c))
            {
                return wrong("has an invalid shape layout");
            }
            if (u64::from(c.data_offset) + words_of(c) as u64) * 4 > u64::from(page.bytes) {
                return wrong("exceeds its page");
            }
            let spheres = [c.lod_sphere, c.parent_sphere];
            let sizes = [c.lod_sphere[3], c.parent_sphere[3], c.self_error, c.cull_radius];
            let finite = spheres.iter().flatten().chain(&c.cull_center).chain(&c.half_extent).all(|v| v.is_finite());
            // The order of the errors is what keeps the cut free of cracks. It also refuses NaN.
            let ordered = c.self_error < c.parent_error && c.parent_error <= ROOT_ERROR;
            if !finite || !ordered || !sizes.iter().chain(&c.half_extent).all(|v| *v >= 0.0) {
                return wrong("has invalid bounds or errors");
            }
            // The streamer promises that a page never arrives before its parents, and it knows them from
            // this list only. A page that holds both sides of a group needs no entry.
            let listed = |child: &HMeshPage| page_parents[parents_of(child)].binary_search(&page_id).is_ok();
            if c.child_page != NONE && c.child_page != page_id && !pages.get(c.child_page as usize).is_some_and(listed)
            {
                return wrong("is simplified from a page that its own page doesn't depend on");
            }
        }
    }
    Ok(())
}

/// The hierarchy has to be a tree of at most ten levels, so a walk through it ends.
fn check_bvh(bvh: &[GpuBvhNode], clusters: usize) -> Result<(), HMeshError> {
    let wrong = |node: usize, what: &str| Err(damaged("hierarchy", format!("node {node} {what}")));
    let mut parent = vec![NONE; bvh.len()];
    for (id, node) in bvh.iter().enumerate() {
        for child in node.children.iter().filter(|c| c.child != NONE) {
            let sizes = child.half_extent.iter().chain([&child.max_parent_error, &child.lod_sphere[3]]);
            if !child.center.iter().chain(&child.lod_sphere).all(|v| v.is_finite())
                || !sizes.clone().all(|v| *v >= 0.0 && v.is_finite())
            {
                return wrong(id, "has invalid bounds");
            }
            if child.child & BVH_LEAF != 0 {
                let last = (child.child & (MAX_CLUSTERS - 1)) + (child.child >> 26 & 31);
                if last as usize >= clusters {
                    return wrong(id, "refers to a missing cluster");
                }
                continue;
            }
            match parent.get_mut(child.child as usize) {
                Some(parent) if *parent == NONE && child.child != 0 => *parent = id as u32,
                _ => return wrong(id, "refers to a missing node or a node with a parent"),
            }
        }
    }
    // Nodes in a ring have parents too, but never reach node 0. The limit on levels finds them as well.
    for id in 0..bvh.len() {
        let mut up = id;
        let mut levels = 1;
        while up != 0 {
            levels += 1;
            if parent[up] == NONE || levels > MAX_BVH_LEVELS {
                return wrong(id, "is more than ten levels below the root");
            }
            up = parent[up] as usize;
        }
    }
    Ok(())
}

/// The indices inside a cluster. The header has been checked already.
fn check_payload(words: &[u32], header: &GpuClusterHeader, slots: u32, targets: usize) -> Result<(), &'static str> {
    let cluster = ClusterReader::new(words, header).ok_or("exceeds its page")?;
    if !cluster.has_places() {
        return Err("has a vertex outside the grid of its mesh");
    }
    let bones = bones_of(header.layout_bits);
    let wrong = |vertex| cluster.influence(vertex).is_some_and(|i| i.bones.iter().any(|b| u32::from(*b) >= bones));
    if (0..cluster.vertex_count()).any(wrong) {
        return Err("has a vertex with a missing bone");
    }
    if has_shapes(header.layout_bits) && !shape_rows_are_sound(words, header, targets) {
        return Err("has invalid shape deltas");
    }
    for triangle in (0..cluster.triangle_count()).map(|t| cluster.triangle(t)) {
        if triangle.vertices.iter().any(|v| usize::from(*v) >= cluster.vertex_count()) {
            return Err("has a triangle with a missing vertex");
        }
        if u32::from(triangle.material_slot) >= slots {
            return Err("has a triangle with a missing material slot");
        }
    }
    if header.layout_bits & CLUSTER_BRICKS != 0 {
        let end = words_of(header);
        let bricks = words.get(end - cluster.triangle_count() / BRICK_TRIANGLES * BRICK_WORDS..end).unwrap_or_default();
        let is_there = |brick: &[u32; BRICK_WORDS]| (0..4).all(|at| brick[3] >> (16 + at * 4) & 15 < slots);
        let limit = |at: usize| u32::from(cluster.triangle(at * BRICK_TRIANGLES).material_slot) < 16;
        if (0..).zip(bricks.as_chunks::<BRICK_WORDS>().0).any(|(at, brick)| limit(at) && !is_there(brick)) {
            return Err("has a brick with a missing material slot");
        }
    }
    Ok(())
}

/// Entries the pages use of the list of parents.
fn parent_count(pages: &[HMeshPage]) -> u32 {
    pages.iter().map(|p| p.first_parent.saturating_add(p.parent_count)).max().unwrap_or(0)
}

/// A page's own part of the list of parents.
pub fn parents_of(page: &HMeshPage) -> Range<usize> {
    page.first_parent as usize..page.first_parent as usize + page.parent_count as usize
}

fn sdf_voxels(size: [u32; 3]) -> usize {
    size.iter().fold(1usize, |all, side| all.saturating_mul(*side as usize))
}

fn damaged(section: &'static str, message: impl Into<String>) -> HMeshError {
    HMeshError::Damaged { section, message: message.into() }
}

fn start_section(file: &mut Vec<u8>) -> u64 {
    file.resize(file.len().next_multiple_of(16), 0);
    file.len() as u64
}

fn push<T: NoUninit>(file: &mut Vec<u8>, items: &[T]) {
    file.extend_from_slice(bytemuck::cast_slice(items));
}

fn push_text(file: &mut Vec<u8>, text: &str) {
    push(file, &[text.len() as u32]);
    file.extend_from_slice(text.as_bytes());
    file.resize(file.len().next_multiple_of(4), 0);
}

/// Walks through the sections in order.
struct Sections<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Sections<'a> {
    /// The header says where a section starts, but there is only one place where it can.
    fn start(&mut self, offset: u64, section: &'static str) -> Result<(), HMeshError> {
        let gap = self.at.next_multiple_of(16) - self.at;
        let gap = self.take(gap, section)?;
        if self.at as u64 != offset || gap.iter().any(|b| *b != 0) {
            return Err(damaged(section, "isn't contiguous"));
        }
        Ok(())
    }
    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at..]
    }
    fn take(&mut self, bytes: usize, section: &'static str) -> Result<&'a [u8], HMeshError> {
        let taken = self.rest().get(..bytes).ok_or(HMeshError::Truncated { section })?;
        self.at += bytes;
        Ok(taken)
    }
    fn one<T: AnyBitPattern>(&mut self, section: &'static str) -> Result<T, HMeshError> {
        self.take(size_of::<T>(), section).map(bytemuck::pod_read_unaligned)
    }
    fn word(&mut self, section: &'static str) -> Result<u32, HMeshError> {
        self.one(section)
    }
    /// Takes the bytes before it allocates, so a wrong count costs nothing.
    fn array<T: Pod + Zeroable>(&mut self, count: u32, section: &'static str) -> Result<Vec<T>, HMeshError> {
        let size = (count as usize).checked_mul(size_of::<T>()).ok_or(HMeshError::Truncated { section })?;
        let bytes = self.take(size, section)?;
        let mut items = vec![T::zeroed(); count as usize];
        bytemuck::cast_slice_mut(&mut items).copy_from_slice(bytes);
        Ok(items)
    }
    fn text(&mut self, section: &'static str) -> Result<String, HMeshError> {
        let length = self.word(section)? as usize;
        let bytes = self.take(length, section)?;
        let text = std::str::from_utf8(bytes).map_err(|_| damaged(section, "a name isn't UTF-8"))?;
        self.take(length.next_multiple_of(4) - length, section)?;
        Ok(text.into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fixtures::three_levels;
    use crate::payload::cluster_words;

    pub(crate) fn file() -> Vec<u8> {
        let mut bytes = vec![];
        full_mesh().write(&mut bytes).unwrap();
        bytes
    }

    /// The fixture has no distance field.
    fn full_mesh() -> NaniteMesh {
        let mut mesh = three_levels();
        mesh.sdf = SdfVolume {
            size: [3, 1, 2],
            origin: [-1.0, 0.0, 0.5],
            voxel: 0.25,
            range: 1.0,
            distances: vec![-3, 0, 5, 127, -127, 1],
        };
        mesh.slots[1].raster = RasterClass::Masked;
        mesh
    }

    /// Makes the hash of changed tables right again, so that the checks behind it are reached.
    /// `at` is where the hash stands in an untouched file.
    fn seal(bytes: &mut [u8], at: usize) {
        let digest = blake3::hash(&bytes[..at]);
        bytes[at..at + DIGEST_BYTES].copy_from_slice(digest.as_bytes());
    }

    fn digest_at(bytes: &[u8]) -> usize {
        let header: HMeshHeader = bytemuck::pod_read_unaligned(&bytes[..HEADER_BYTES]);
        (HEADER_BYTES..header.pages_offset as usize - DIGEST_BYTES)
            .step_by(4)
            .rev()
            .find(|at| bytes[*at..at + DIGEST_BYTES] == *blake3::hash(&bytes[..*at]).as_bytes())
            .unwrap()
    }

    /// xorshift64*
    pub(crate) struct Random(pub u64);
    impl Random {
        pub fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        pub fn below(&mut self, end: usize) -> usize {
            (self.next() >> 32) as usize % end
        }
    }

    #[test]
    fn a_mesh_reads_back_as_it_was_written() {
        let mesh = full_mesh();
        let bytes = file();
        let read = NaniteMesh::read(&bytes).unwrap();
        assert!(read.header.pages_offset.is_multiple_of(4096));
        assert_eq!(read.header.file_bytes, bytes.len() as u64);
        for (i, page) in read.pages.iter().enumerate() {
            assert_eq!(bytes[page.offset as usize..][..4], mesh.page_words(i as u32)[0].to_le_bytes());
        }
        // Only the places in the file are new.
        let mut plain = read.clone();
        plain.header = mesh.header;
        plain.pages.iter_mut().for_each(|p| p.offset = 0);
        assert_eq!(plain, mesh);
        let mut again = vec![];
        read.write(&mut again).unwrap();
        assert!(again == bytes, "writing what was read gives the same file");
    }

    #[test]
    fn a_mesh_that_could_not_be_read_is_not_written() {
        let refused = |change: fn(&mut NaniteMesh)| {
            let mut mesh = three_levels();
            change(&mut mesh);
            let mut out = vec![];
            assert_eq!(mesh.write(&mut out).unwrap_err().kind(), io::ErrorKind::InvalidInput);
            assert!(out.is_empty());
        };
        refused(|m| m.header.cluster_count += 1);
        refused(|m| m.page_parents.push(0));
        refused(|m| m.bvh[1].children[0].child = 0);
        refused(|m| m.clusters[0].child_page = 2);
        refused(|m| (m.pages[2].first_parent, m.pages[2].parent_count) = (0, 2));
        refused(|m| m.page_parents[0] = 1);
        refused(|m| Arc::make_mut(&mut m.collision.indices)[0][0] = u32::MAX);
        refused(|m| m.clusters[0].parent_error = f32::NAN);
    }

    #[test]
    fn each_kind_of_damage_has_its_error() {
        let bytes = file();
        assert!(matches!(NaniteMesh::read(&[]), Err(HMeshError::Magic)));
        assert!(matches!(NaniteMesh::read(&bytes[..100]), Err(HMeshError::Truncated { section: "header" })));
        assert!(matches!(NaniteMesh::read(&bytes[..bytes.len() - 1]), Err(HMeshError::Truncated { section: "pages" })));
        let changed = |at: usize| {
            let mut bytes = bytes.clone();
            bytes[at] ^= 1;
            NaniteMesh::read(&bytes)
        };
        // A file from before the pages were hashed with BLAKE3.
        let mut old = bytes.clone();
        old[8..12].copy_from_slice(&1u32.to_le_bytes());
        let refused = NaniteMesh::read(&old).unwrap_err();
        assert_eq!(refused.to_string(), "the file has version 1, but this build requires version 3");
        assert!(matches!(changed(200), Err(HMeshError::Damaged { section: "tables", .. })));
        assert!(matches!(changed(bytes.len() - 5), Err(HMeshError::PageHash { page: 3 })));
    }

    /// The shaders look up what a page says without asking again. So a page whose hash is right, but whose triangles
    /// name what isn't there, may not reach them.
    #[test]
    fn a_page_that_names_what_is_not_there_is_not_sound() {
        let whole = three_levels();
        let bytes_of = |mesh: &NaniteMesh| mesh.page_words(0).iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        assert!(page_is_sound(&whole, 0, &bytes_of(&whole)));
        assert!(!page_is_sound(&whole, 99, &bytes_of(&whole)));
        assert!(!page_is_sound(&whole, 0, &bytes_of(&whole)[4..]));
        let first = whole.clusters.iter().find(|c| c.page == 0).unwrap();
        let [vertices, triangles, ..] = first.counts.map(usize::from);
        let last_triangle =
            first.data_offset as usize + cluster_words(vertices, triangles, first.layout_bits & 255) - 1;
        for wrong in [vertices as u32, whole.header.material_slot_count << 18] {
            let mut mesh = whole.clone();
            mesh.page_data[last_triangle] = wrong;
            let bytes = bytes_of(&mesh);
            assert!(!page_is_sound(&mesh, 0, &bytes), "the hash is another one");
            mesh.pages[0].digest = *blake3::hash(&bytes).as_bytes();
            assert!(!page_is_sound(&mesh, 0, &bytes), "{wrong:#x}");
        }
    }

    #[test]
    fn the_tables_of_a_mesh_in_memory_are_checked_too() {
        let whole = three_levels();
        assert!(check_tables(&whole).is_ok());
        let refused = |change: fn(&mut NaniteMesh)| {
            let mut mesh = whole.clone();
            change(&mut mesh);
            assert!(check_tables(&mesh).is_err());
        };
        refused(|m| m.clusters[0].counts[0] = 65);
        refused(|m| m.clusters[0].page = 9);
        refused(|m| m.clusters[0].data_offset = PAGE_BYTES as u32 / 4 - 1);
        refused(|m| m.bvh[0].children[0].child = 77);
        // Its counts are not those of whole bricks.
        refused(|m| (m.clusters[0].layout_bits, m.clusters[0].counts) = (2 | CLUSTER_BRICKS, [5, 6, 0, 0]));
    }

    #[test]
    fn a_hierarchy_that_runs_in_a_ring_is_refused() {
        let mut bvh = three_levels().bvh;
        bvh.push(bvh[1]);
        bvh.push(bvh[1]);
        bvh[2].children[0].child = 3;
        bvh[3].children[0].child = 2;
        assert!(check_bvh(&bvh, 14).is_err());
    }

    /// Damaged files give an error or a mesh that is safe to use, and never a panic. Two files in three are
    /// sealed again, so they get past the hash.
    #[test]
    fn hmesh_fuzz_never_panics() {
        let whole = file();
        let tables = digest_at(&whole);
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let numbers = [
            0,
            1,
            2,
            63,
            64,
            255,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_fffe,
            u32::MAX,
            f32::NAN.to_bits(),
            f32::INFINITY.to_bits(),
        ];
        let (mut refused, mut read) = (0, 0);
        for round in 0..6_000 {
            // The pages are most of the file, and hashing them most of the time. Tables alone are enough
            // for all but a few rounds.
            let with_pages = round % 40 == 0;
            let end = if with_pages { whole.len() } else { tables.next_multiple_of(4096) };
            let mut bytes = whole[..end].to_vec();
            for _ in 0..1 + random.below(3) {
                // Half of the hits go to the header and the small sections, or nearly all would be clusters.
                let span = if random.below(2) == 0 { HEADER_BYTES } else { tables };
                let at = random.below(span / 4) * 4;
                match random.below(3) {
                    0 => bytes[at + random.below(4)] ^= 1 << random.below(8),
                    1 => bytes[at..at + 4].copy_from_slice(&numbers[random.below(numbers.len())].to_le_bytes()),
                    _ => bytes[at..at + 4].copy_from_slice(&(random.next() as u32).to_le_bytes()),
                }
            }
            if random.below(3) != 0 {
                seal(&mut bytes, tables);
            }
            if random.below(8) == 0 {
                bytes.truncate(random.below(bytes.len()));
            }
            let result = if with_pages {
                NaniteMesh::read(&bytes).map(|mesh| assert!(crate::bvh_levels(&mesh.bvh) <= MAX_BVH_LEVELS))
            } else {
                read_tables(&bytes, whole.len() as u64).map(drop)
            };
            if result.is_ok() { read += 1 } else { refused += 1 }
        }
        println!("{refused} refused, {read} read");
        assert!(refused > 1_000 && read > 100, "both ways are tested");
        for length in (0..tables + 64).step_by(7) {
            assert!(NaniteMesh::read(&whole[..length]).is_err());
        }
    }

    /// The hash of a page can be right and its words still wrong, when somebody made the file so.
    #[test]
    fn indices_inside_a_page_are_checked() {
        let whole = file();
        let mesh = NaniteMesh::read(&whole).unwrap();
        let header = mesh.clusters[0];
        let last = header.data_offset as usize + cluster_words(header.counts[0].into(), header.counts[1].into(), 2) - 1;
        for word in [63, 200 << 18] {
            let mut broken = mesh.clone();
            broken.page_data[last] = word;
            let bytes: &[u8] = bytemuck::cast_slice(&broken.page_data[..PAGE_BYTES / 4]);
            broken.pages[0].digest = blake3::hash(bytes).into();
            let mut out = vec![];
            broken.write(&mut out).unwrap();
            assert!(matches!(NaniteMesh::read(&out), Err(HMeshError::Damaged { section: "pages", .. })), "{word}");
        }
    }
}
