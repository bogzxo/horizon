//! From a triangle mesh to a [`NaniteMesh`]: the steps of plan section 4.1 in order. The distance field
//! comes from [`sdf::build`](crate::sdf::build), which slot 4A fills.
//!
//! Cooking stands on meshoptimizer, which is C++, so it is there on native targets only. The browser
//! loads meshes that are cooked already.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::cook;

#[cfg(target_arch = "wasm32")]
pub(crate) fn cook(
    mesh: &horizon_mesh3d::TriMesh,
    _: &crate::CookOptions,
    _: &dyn crate::Jobs,
) -> Result<crate::NaniteMesh, crate::CookError> {
    mesh.validate()?;
    Err(crate::CookError::NotBuilt)
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use bytemuck::Zeroable;
    use glam::Vec3;
    use horizon_mesh3d::TriMesh;

    use crate::bvh::{self, Item, enclose_boxes};
    use crate::cluster::{Face, Surface, morton, weld};
    use crate::dag::{self, Dag, collect, grid_place};
    use crate::gpu::{
        CLUSTER_BONES, CLUSTER_COLORS, CLUSTER_MASKED, GpuBvhChild, GpuClusterHeader, HMeshHeader, HMeshPage,
        MIXED_ZONES, NONE, PAGE_WORDS, bvh_leaf,
    };
    use crate::group::MAX_GROUP;
    use crate::payload::{
        PayloadTriangle, PayloadVertex, SHAPE_COUNT_SHIFT, SHAPES_BIT, bone_layout, cluster_words,
        packed_layout, read_sway_word, shape_columns, shape_words, vertex_layout, write_cluster,
    };
    use horizon_mesh3d::morph::Binding;
    use horizon_mesh3d::rig::{BodyZone, Joint, Placement, Rig};
    use crate::{CollisionMesh, CookError, CookOptions, CookedSlot, HMESH_MAGIC, HMESH_VERSION, Jobs, NaniteMesh, rooms, sdf};

    /// The hierarchy has 26 bits for a cluster's number.
    const MAX_CLUSTERS: usize = 1 << 26;
    /// From so many triangles on a thread by itself looks at the materials.
    const LARGE: usize = 1 << 16;
    const CLUSTERS_PER_JOB: usize = 512;

    pub(crate) fn cook(mesh: &TriMesh, options: &CookOptions, jobs: &dyn Jobs) -> Result<NaniteMesh, CookError> {
        mesh.validate()?;
        if mesh.indices.len() < LARGE {
            return Ok(NaniteMesh { slots: cooked_slots(mesh), ..cook_shape(mesh, options, jobs)? });
        }
        std::thread::scope(|scope| {
            // It has to sort all triangles, and nothing else needs it.
            let slots = scope.spawn(|| cooked_slots(mesh));
            let cooked = cook_shape(mesh, options, jobs)?;
            let slots = slots.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            Ok(NaniteMesh { slots, ..cooked })
        })
    }

    /// All but the slots.
    fn cook_shape(mesh: &TriMesh, options: &CookOptions, jobs: &dyn Jobs) -> Result<NaniteMesh, CookError> {
        let (mut surface, faces) = weld(mesh, options, jobs)?;
        let mut sway = 0;
        let bones = mesh.rig.as_ref().filter(|_| !mesh.influences.is_empty()).map(|rig| measured(rig, &surface));
        // What has bones is no plant.
        let plant = options.plant.filter(|_| bones.is_none() && mesh.morphs.is_empty());
        if let Some(plant) = plant {
            let (whole, words, leaf) = crate::wind::weigh(surface, &faces, plant.kind, jobs)?;
            surface = whole;
            let height = (surface.room[1].y - surface.room[0].y).max(20.0);
            // How far the strongest gust of a storm carries the top, the end of a branch and the tip of a large leaf.
            let far = match plant.kind {
                crate::PlantKind::Grass => [0.6 * height, 0.0, 0.06 * height],
                crate::PlantKind::Bush => [0.25 * height, 0.1 * height, 0.35 * leaf],
                crate::PlantKind::Tree => [0.08 * height, 0.05 * height, 0.35 * leaf],
            }
            .map(|far| far * f64::from(plant.sway()));
            let steps = far.into_iter().fold(1.0, f64::max).log2().ceil();
            let [stem, branch, leaf] = far.map(|far| far / steps.exp2());
            let part = |weight: u32, share: f64| (f64::from(weight) * share).round() as u32;
            let scaled = |word: u32| {
                let of = read_sway_word(word);
                let (stem, branch, leaf) = (part(of.stem, stem), part(of.branch, branch), part(of.leaf, leaf));
                crate::payload::sway_word(crate::payload::SwayWord { stem, branch, leaf, ..of })
            };
            surface.sways = words.into_iter().map(scaled).collect();
            sway = crate::sway_bits(steps as u32, surface.step);
        }
        let words = vertex_layout(mesh.colors.is_some(), plant.is_some());
        let (words, moves) = match &bones {
            Some(rig) => (bone_layout(mesh.colors.is_some(), rig.bones.len() as u32), 0),
            None => (words, sway),
        };
        jobs.reached(0.05);
        let (surface, dag) = dag::build(surface, faces, options, jobs)?;
        if dag.nodes.len() >= MAX_CLUSTERS {
            return Err(CookError::TooLarge { what: format!("{} clusters", dag.nodes.len()) });
        }
        jobs.reached(0.9);
        let dag = Arc::new(dag);
        jobs.reaches(0.95);
        let (collision, packed) = beside(&surface, &dag, options, jobs)?;
        let sdf = sdf::build(mesh, options.sdf_resolution, jobs);
        let layout = lay_out(&surface, &dag, words & 255, packed)?;
        let bvh = bvh::build(items(&surface, &dag, &layout))?;
        let (mut clusters, mut pages, page_parents) = tables(&surface, &dag, &layout, words | moves);
        let rig = bones.map(|mut rig| {
            let order: Vec<u32> = layout.sets.iter().flat_map(|set| &set.nodes).copied().collect();
            rig.rooms = rooms::measure(&rig, &surface, &dag, &order);
            for (at, cluster) in clusters.iter_mut().enumerate() {
                cluster.counts[3] = rooms::zones_of(&rig.rooms, at).single().map_or(MIXED_ZONES, BodyZone::number);
            }
            rig
        });
        let rig = rig.or_else(|| mesh.rig.as_deref().filter(|_| !mesh.morphs.is_empty()).cloned());
        let rig = shape_bounds(rig, mesh, &surface)?.map(Arc::new);
        jobs.reached(0.96);
        jobs.reaches(1.0);
        let page_data = write_pages(surface.clone(), dag, layout, words, &mut pages, jobs)?;

        // As `Surface::decoded`, which never puts a place that is further along an axis before one that is less far.
        let [lo, hi] = surface.room.map(|corner| surface.origin + corner.as_vec3() * surface.step);
        Ok(NaniteMesh {
            header: HMeshHeader {
                magic: HMESH_MAGIC,
                version: HMESH_VERSION,
                grid_origin: surface.origin.into(),
                grid_step: surface.step,
                bounds_min: lo.into(),
                bounds_max: hi.into(),
                cluster_count: clusters.len() as u32,
                bvh_node_count: bvh.len() as u32,
                page_count: pages.len() as u32,
                material_slot_count: mesh.slots.len() as u32,
                flags: if words & CLUSTER_BONES != 0 { words & !(255 | CLUSTER_COLORS) } else { sway }
                    | if mesh.morphs.is_empty() { 0 } else { SHAPES_BIT },
                source_triangles: mesh.indices.len() as u64,
                ..Zeroable::zeroed()
            },
            clusters,
            bvh,
            pages,
            page_parents,
            page_data,
            collision,
            sdf,
            slots: vec![],
            source: String::new(),
            rig,
        })
    }

    fn shape_bounds(rig: Option<Rig>, mesh: &TriMesh, surface: &Surface) -> Result<Option<Rig>, CookError> {
        if mesh.morphs.is_empty() {
            return Ok(rig);
        }
        let mut rig = rig.unwrap_or_default();
        if rig.morphs.is_empty() {
            if rig.joints.is_empty() {
                rig.joints.push(Joint { name: "Mesh".into(), parent: None, rest: Placement::IDENTITY });
            }
            rig.morphs.extend(mesh.morphs.iter().map(|target| Binding {
                node: 0,
                source: target.name.clone(),
                name: target.name.clone(),
                weight: target.weight,
                reach: 0.0,
                room: None,
            }));
        }
        if rig.morphs.len() != mesh.morphs.len() {
            return Err(horizon_mesh3d::MeshError::BadShapeKey { name: mesh.morphs[0].name.clone() }.into());
        }
        if let Some((_, target)) = rig.morphs.iter().zip(&mesh.morphs).find(|(binding, target)| binding.name != target.name) {
            return Err(horizon_mesh3d::MeshError::BadShapeKey { name: target.name.clone() }.into());
        }
        for (vertex, deltas) in surface.morphs.iter().enumerate().filter(|(_, deltas)| !deltas.is_empty()) {
            let base = surface.decoded(vertex as u32);
            for &[target, x, y, z, ..] in deltas {
                let steps = glam::DVec3::from_array([x, y, z].map(|part| f64::from(part as i32)));
                let reach = (steps.length() * f64::from(surface.step)) as f32;
                let binding = &mut rig.morphs[target as usize];
                if !reach.next_up().is_finite() {
                    return Err(horizon_mesh3d::MeshError::BadShapeKey { name: binding.name.clone() }.into());
                }
                if reach > 0.0 {
                    binding.reach = binding.reach.max(reach.next_up());
                }
                binding.room = Some(binding.room.map_or([base; 2], |[lo, hi]| [lo.min(base), hi.max(base)]));
            }
        }
        Ok(Some(rig))
    }

    /// The rig with the box round the vertices of each bone.
    fn measured(rig: &Rig, surface: &Surface) -> Rig {
        let mut rig = rig.clone();
        for bone in &mut rig.bones {
            (bone.low, bone.high) = (Vec3::MAX, Vec3::MIN);
        }
        for (vertex, words) in (0..).zip(surface.vertices.iter().map(|v| v.bones.map(u32::to_le_bytes))) {
            let at = surface.decoded(vertex);
            for (bone, _) in words[0].iter().zip(words[1]).filter(|(_, weight)| *weight > 0) {
                if let Some(bone) = rig.bones.get_mut(usize::from(*bone)) {
                    (bone.low, bone.high) = (bone.low.min(at), bone.high.max(at));
                }
            }
        }
        // JSON and most other formats have no infinity.
        for bone in rig.bones.iter_mut().filter(|bone| !bone.low.cmple(bone.high).all()) {
            (bone.low, bone.high) = (Vec3::ONE, Vec3::ZERO);
        }
        rig
    }

    fn cooked_slots(mesh: &TriMesh) -> Vec<CookedSlot> {
        // Of each slot, the triangles' stretch and area.
        let mut stretch: Vec<Vec<(f32, f32)>> = vec![vec![]; mesh.slots.len()];
        for (triangle, corners) in mesh.indices.iter().enumerate() {
            let uv = corners.map(|corner| mesh.uvs.get(corner as usize).copied().unwrap_or_default());
            let [a, b, c] = corners.map(|corner| mesh.positions[corner as usize]);
            let area = (b - a).cross(c - a).length();
            let texture = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs();
            let slot = mesh.triangle_slots.get(triangle).map_or(0, |slot| usize::from(*slot));
            // A triangle in one point of the texture shows one texel whatever the size.
            if area > 0.0 && texture > area * 1e-9 {
                stretch[slot].push(((area / texture).sqrt(), area));
            }
        }
        let metres = |mut stretch: Vec<(f32, f32)>| {
            stretch.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            let mut rest = stretch.iter().map(|(_, area)| f64::from(*area)).sum::<f64>() * 0.05;
            let at = stretch.iter().find(|(_, area)| {
                rest -= f64::from(*area);
                rest <= 0.0
            });
            at.map_or(0.0, |(stretch, _)| *stretch)
        };
        let slots = mesh.slots.iter().zip(stretch);
        slots
            .map(|(s, stretch)| CookedSlot { name: s.name.clone(), raster: s.raster, texture_metres: metres(stretch) })
            .collect()
    }

    /// Clusters that stand next to each other and share one leaf of the hierarchy: the children of a group,
    /// or roots that came from the same one.
    struct Set {
        nodes: Vec<u32>,
        first: u32,
        page: u32,
        /// How late in the reduction they were replaced. Roots come last.
        round: u32,
    }

    struct Layout {
        sets: Vec<Set>,
        /// By node: its set, and where in its page its words start.
        set_of: Vec<u32>,
        offset: Vec<u32>,
        /// By node: what [`packed_layout`] says.
        packed: Vec<u32>,
        /// By node: the number of records in its sparse shape rows. Empty on ordinary meshes.
        shapes: Vec<u32>,
        /// By page: words used.
        page_words: Vec<u32>,
    }

    /// What can be made of a finished mesh side by side: the triangles for physics, and by node what [`packed_layout`]
    /// says.
    fn beside(
        surface: &Arc<Surface>,
        dag: &Arc<Dag>,
        options: &CookOptions,
        jobs: &dyn Jobs,
    ) -> Result<(CollisionMesh, Vec<u32>), CookError> {
        enum Part {
            Collision(CollisionMesh),
            Packed(Vec<u32>),
        }
        let (own, nodes, error) = (surface.clone(), dag.clone(), options.collision_error);
        let count = if options.packed { dag.nodes.len().div_ceil(CLUSTERS_PER_JOB) } else { 0 };
        let parts = collect(jobs, 1 + count, move |job| {
            let Some(job) = job.checked_sub(1) else { return Part::Collision(self::collision(&own, &nodes, error)) };
            let entry = |v: u32| &own.vertices[v as usize];
            let packed = |faces: &[Face]| {
                let grids = vertices_of(faces).into_iter().map(|v| entry(v).grid);
                // There are no more slots than a triangle of the source can name, which is 256.
                packed_layout(grids, faces.iter().map(|f| entry(f[0]).slot as u8))
            };
            let some = nodes.nodes.iter().skip(job * CLUSTERS_PER_JOB).take(CLUSTERS_PER_JOB);
            Part::Packed(some.map(|n| packed(&n.faces)).collect())
        })?;
        let (mut collision, mut packed) = (CollisionMesh::default(), Vec::with_capacity(dag.nodes.len()));
        for part in parts {
            match part {
                Part::Collision(mesh) => collision = mesh,
                Part::Packed(some) => packed.extend(some),
            }
        }
        packed.resize(dag.nodes.len(), 0);
        Ok((collision, packed))
    }

    /// Puts the sets in order, coarsest first, and fills page after page with them. A set is never split,
    /// because a group is refined as a whole, and for that all of it has to be there. `packed` goes by node.
    fn lay_out(surface: &Surface, dag: &Dag, attributes: u32, packed: Vec<u32>) -> Result<Layout, CookError> {
        let mut by_origin: BTreeMap<(bool, u32), Vec<u32>> = BTreeMap::new();
        for root in &dag.roots {
            let from = dag.nodes[*root as usize].from;
            by_origin.entry((from.is_none(), from.unwrap_or(*root))).or_default().push(*root);
        }
        let set = |nodes: Vec<u32>, round| Set { nodes, first: 0, page: 0, round };
        let mut sets: Vec<Set> = by_origin
            .values()
            .flat_map(|roots| roots.chunks(MAX_GROUP))
            .map(|roots| set(roots.to_vec(), u32::MAX))
            .collect();
        let mut groups: Vec<_> = dag.groups.iter().collect();
        groups.sort_by_key(|g| std::cmp::Reverse(g.round));
        sets.extend(groups.into_iter().map(|g| set(g.children.clone(), g.round)));

        let shapes = if surface.morphs.is_empty() {
            vec![]
        } else {
            dag.nodes.iter().map(|node| {
                vertices_of(&node.faces).into_iter().map(|v| surface.shapes_at(v).len() as u32).sum()
            }).collect()
        };
        let nothing = vec![0; dag.nodes.len()];
        let mut layout = Layout { sets, set_of: nothing.clone(), offset: nothing, packed, shapes, page_words: vec![0] };
        let mut clusters = 0;
        for (id, set) in layout.sets.iter_mut().enumerate() {
            let sizes: Vec<u32> = set
                .nodes
                .iter()
                .map(|n| {
                    let at = *n as usize;
                    let node = &dag.nodes[at];
                    let bits = attributes | layout.packed[at];
                    let shapes = layout.shapes.get(at).copied().unwrap_or(0);
                    (cluster_words(node.vertices, node.faces.len(), bits) + shape_words(node.vertices, shapes as usize)) as u32
                })
                .collect();
            let total = sizes.iter().sum::<u32>();
            if total > PAGE_WORDS || id >= 1 << SHAPE_COUNT_SHIFT
                && set.nodes.iter().any(|id| layout.shapes.get(*id as usize).is_some_and(|n| *n != 0))
            {
                return Err(CookError::TooLarge { what: "cluster group with shape keys".into() });
            }
            let mut used = layout.page_words.pop().unwrap_or(0);
            if used + total > PAGE_WORDS {
                layout.page_words.push(used);
                used = 0;
            }
            (set.first, set.page) = (clusters, layout.page_words.len() as u32);
            clusters += set.nodes.len() as u32;
            for (node, size) in set.nodes.iter().zip(sizes) {
                layout.set_of[*node as usize] = id as u32;
                layout.offset[*node as usize] = used;
                used += size;
            }
            layout.page_words.push(used);
        }
        Ok(layout)
    }

    /// A cluster's vertices in the order its faces use them.
    fn vertices_of(faces: &[Face]) -> Vec<u32> {
        let mut vertices = Vec::with_capacity(64);
        for corner in faces.iter().flatten() {
            if !vertices.contains(corner) {
                vertices.push(*corner);
            }
        }
        vertices
    }

    fn items(surface: &Surface, dag: &Dag, layout: &Layout) -> Vec<Item> {
        let item = |set: &Set| {
            let nodes = || set.nodes.iter().map(|n| &dag.nodes[*n as usize]);
            let (center, half_extent) = enclose_boxes(nodes().map(|n| {
                let (center, half) =
                    (Vec3::from(n.bounds.center).as_dvec3(), Vec3::from(n.bounds.half_extent).as_dvec3());
                (center - half, center + half)
            }));
            // The same for all of them, bit for bit, so asking the leaf is asking the clusters.
            let first = &dag.nodes[set.nodes[0] as usize];
            Item {
                bounds: GpuBvhChild {
                    center,
                    half_extent,
                    max_parent_error: first.parent_error,
                    lod_sphere: first.parent_sphere,
                    child: bvh_leaf(set.first, set.nodes.len() as u32),
                },
                round: set.round,
                morton: morton(grid_place(surface, center)),
            }
        };
        layout.sets.iter().map(item).collect()
    }

    fn tables(
        surface: &Surface,
        dag: &Dag,
        layout: &Layout,
        bits: u32,
    ) -> (Vec<GpuClusterHeader>, Vec<HMeshPage>, Vec<u32>) {
        let strength = |faces: &[Face]| {
            let words = faces.iter().flatten().filter_map(|v| surface.sways.get(*v as usize));
            words.map(|w| read_sway_word(*w).strength()).max().unwrap_or(0)
        };
        let page_of = |node: u32| layout.sets[layout.set_of[node as usize] as usize].page;
        let mut clusters = Vec::with_capacity(dag.nodes.len());
        let mut pages: Vec<HMeshPage> = vec![];
        let mut page_parents: Vec<u32> = vec![];
        let mut set_number = 0;
        for sets in layout.sets.chunk_by(|a, b| a.page == b.page) {
            let page = pages.len() as u32;
            let first_cluster = clusters.len() as u32;
            let mut parents = vec![];
            let mut level = 0;
            for set in sets {
                for node in &set.nodes {
                    let n = &dag.nodes[*node as usize];
                    let shapes = layout.shapes.get(*node as usize).copied().unwrap_or(0);
                    level = level.max(n.level);
                    parents.extend(n.into.iter().flat_map(|g| &dag.groups[*g as usize].parents).map(|p| page_of(*p)));
                    clusters.push(GpuClusterHeader {
                        lod_sphere: n.lod_sphere,
                        parent_sphere: n.parent_sphere,
                        cull_center: n.bounds.center,
                        self_error: n.self_error,
                        half_extent: n.bounds.half_extent,
                        parent_error: n.parent_error,
                        cull_radius: n.bounds.radius,
                        cone: n.bounds.cone,
                        page,
                        child_page: n.from.map_or(NONE, |g| page_of(dag.groups[g as usize].children[0])),
                        data_offset: layout.offset[*node as usize],
                        counts: [n.vertices as u8, n.faces.len() as u8, n.level, strength(&n.faces)],
                        group: set_number | shapes << SHAPE_COUNT_SHIFT,
                        layout_bits: bits | layout.packed[*node as usize]
                            | if n.masked { CLUSTER_MASKED } else { 0 }
                            | if shapes != 0 { SHAPES_BIT } else { 0 },
                    });
                }
                set_number += 1;
            }
            // A page that also holds the parents of its own clusters depends on nothing for them.
            parents.retain(|p| *p != page);
            parents.sort_unstable();
            parents.dedup();
            pages.push(HMeshPage {
                bytes: layout.page_words[page as usize] * 4,
                first_cluster,
                cluster_count: clusters.len() as u32 - first_cluster,
                first_parent: page_parents.len() as u32,
                parent_count: parents.len() as u32,
                lod_level: level.into(),
                ..Zeroable::zeroed()
            });
            page_parents.extend(parents);
        }
        (clusters, pages, page_parents)
    }

    /// Writes the words of every page and fills in the hashes. Pages are independent of each other. `bits` say what
    /// vertices have.
    fn write_pages(
        surface: Arc<Surface>,
        dag: Arc<Dag>,
        layout: Layout,
        bits: u32,
        pages: &mut [HMeshPage],
        jobs: &dyn Jobs,
    ) -> Result<Vec<u32>, CookError> {
        let mut contents: Vec<Vec<u32>> = vec![vec![]; pages.len()];
        for set in &layout.sets {
            contents[set.page as usize].extend(&set.nodes);
        }
        let written = collect(jobs, pages.len(), move |page| {
            let mut words = Vec::with_capacity(PAGE_WORDS as usize);
            for node in &contents[page] {
                let at = *node as usize;
                let shape = layout.shapes.get(at).is_some_and(|count| *count != 0);
                write_node(&surface, &dag.nodes[at].faces, bits | layout.packed[at], shape, &mut words);
            }
            words.resize(PAGE_WORDS as usize, 0);
            let mut bytes = Vec::with_capacity(words.len() * 4);
            words.iter().for_each(|w| bytes.extend(w.to_le_bytes()));
            let digest: [u8; 32] = blake3::hash(&bytes).into();
            (words, digest)
        })?;
        let mut data = Vec::with_capacity(pages.len() * PAGE_WORDS as usize);
        for (page, (words, digest)) in pages.iter_mut().zip(written) {
            page.digest = digest;
            data.extend(words);
        }
        Ok(data)
    }

    fn write_node(surface: &Surface, faces: &[Face], bits: u32, shape: bool, words: &mut Vec<u32>) {
        let corners = vertices_of(faces);
        let entry = |v: &u32| &surface.vertices[*v as usize];
        let vertices: Vec<PayloadVertex> = corners
            .iter()
            .map(entry)
            .map(|v| PayloadVertex { grid: v.grid, normal: v.normal(), uv: v.uv(), color: v.color })
            .collect();
        let last: Vec<u32> = if bits & CLUSTER_BONES != 0 {
            corners.iter().map(entry).flat_map(|v| v.bones).collect()
        } else {
            corners.iter().filter_map(|v| surface.sways.get(*v as usize)).copied().collect()
        };
        let place = |corner: u32| corners.iter().position(|v| *v == corner).unwrap_or(0) as u8;
        let triangles: Vec<PayloadTriangle> = faces
            .iter()
            // There are no more slots than a triangle of the source can name, which is 256.
            .map(|f| PayloadTriangle { vertices: f.map(place), material_slot: entry(&f[0]).slot as u8 })
            .collect();
        write_cluster(surface.origin.into(), surface.step, &vertices, &triangles, bits, &last, words);
        if shape {
            let mut first = 0;
            for &corner in &corners {
                let row = surface.shapes_at(corner);
                let count = row.len() as u32;
                words.push(first | (count << 16) | (shape_columns(row) << 24));
                first += count;
            }
            for corner in corners {
                words.extend(surface.shapes_at(corner).iter().flatten().copied());
            }
        }
    }

    /// The surface at one fixed error everywhere. It is a cut like any other, so it has no cracks.
    fn collision(surface: &Surface, dag: &Dag, error: f32) -> CollisionMesh {
        let error = error.max(0.0);
        let mut places = vec![NONE; surface.vertices.len()];
        let (mut positions, mut indices, mut slots, mut colors) = (vec![], vec![], vec![], vec![]);
        for node in dag.nodes.iter().filter(|n| n.self_error <= error && error < n.parent_error) {
            for face in node.faces.iter() {
                if surface.masked.len() > 1 {
                    // There are no more slots than a triangle of the source can name, which is 256.
                    slots.push(surface.slot(face) as u8);
                }
                indices.push(surface.welded(face).map(|p| {
                    let place = &mut places[p as usize];
                    if *place == NONE {
                        *place = positions.len() as u32;
                        positions.push(surface.decoded(p).into());
                        if surface.colors {
                            colors.push(surface.vertices[p as usize].color);
                        }
                    }
                    *place
                }));
            }
        }
        CollisionMesh { positions: positions.into(), indices: indices.into(), slots: slots.into(), colors: colors.into() }
    }
}

/// Meshes that every test of the cooker goes through.
#[cfg(test)]
pub(crate) mod shapes {
    use std::collections::HashMap;

    use glam::{Vec2, Vec3};
    use horizon_mesh3d::{MaterialSlot, RasterClass, TriMesh};

    /// The same numbers on every run.
    pub(crate) struct Random(pub u64);
    impl Random {
        pub fn unit(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        pub fn vector(&mut self) -> Vec3 {
            Vec3::new(self.unit(), self.unit(), self.unit()) * 2.0 - 1.0
        }
    }

    pub(crate) struct Shape {
        pub name: &'static str,
        pub mesh: TriMesh,
        /// Every edge has two faces.
        pub closed: bool,
    }

    /// An empty mesh with two slots, the second one masked.
    fn empty() -> TriMesh {
        let masked = MaterialSlot { name: "Leaves".into(), raster: RasterClass::Masked };
        TriMesh { slots: vec![MaterialSlot::opaque("Stone"), masked], ..TriMesh::default() }
    }

    pub(crate) fn append(into: &mut TriMesh, other: &TriMesh, offset: Vec3) {
        let base = into.positions.len() as u32;
        into.positions.extend(other.positions.iter().map(|p| *p + offset));
        into.normals.extend(&other.normals);
        into.uvs.extend(&other.uvs);
        into.indices.extend(other.indices.iter().map(|f| f.map(|v| v + base)));
        into.triangle_slots.extend(&other.triangle_slots);
    }

    /// `wide` by `deep` quads over `at(u, v)`. The first and last row or column have the same positions
    /// where `at` says so, but UVs of their own, so a closed shape has a UV seam.
    pub(crate) fn patch(wide: u32, deep: u32, at: impl Fn(u32, u32) -> Vec3) -> TriMesh {
        let mut mesh = empty();
        for v in 0..=deep {
            for u in 0..=wide {
                mesh.positions.push(at(u, v));
                mesh.uvs.push(Vec2::new(u as f32 / wide as f32, v as f32 / deep as f32) * 4.0);
            }
        }
        for v in 0..deep {
            for u in 0..wide {
                let a = v * (wide + 1) + u;
                let (b, c, d) = (a + 1, a + wide + 1, a + wide + 2);
                mesh.indices.extend([[a, b, d], [a, d, c]]);
            }
        }
        mesh.triangle_slots = vec![0; mesh.indices.len()];
        smooth(&mut mesh);
        mesh
    }

    /// One normal a position, so only the UVs split vertices.
    fn smooth(mesh: &mut TriMesh) {
        let key = |p: Vec3| (p + 0.0).to_array().map(f32::to_bits);
        let mut sums: HashMap<[u32; 3], Vec3> = HashMap::new();
        for face in &mesh.indices {
            let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
            [a, b, c].iter().for_each(|p| *sums.entry(key(*p)).or_default() += (b - a).cross(c - a));
        }
        mesh.normals = mesh.positions.iter().map(|p| sums[&key(*p)].try_normalize().unwrap_or(Vec3::Y)).collect();
    }

    /// Every face gets three vertices of its own and its own normal.
    pub(crate) fn flat(mesh: &TriMesh) -> TriMesh {
        let mut out = TriMesh { triangle_slots: mesh.triangle_slots.clone(), slots: mesh.slots.clone(), ..empty() };
        for face in &mesh.indices {
            let [a, b, c] = face.map(|v| mesh.positions[v as usize]);
            let first = out.positions.len() as u32;
            out.positions.extend([a, b, c]);
            out.normals.extend([(b - a).cross(c - a).try_normalize().unwrap_or(Vec3::Y); 3]);
            out.uvs.extend(face.map(|v| mesh.uvs[v as usize]));
            out.indices.push([first, first + 1, first + 2]);
        }
        out
    }

    fn turn(step: u32, steps: u32) -> (f32, f32) {
        // The last step is the first one again, to the last bit.
        ((step % steps) as f32 / steps as f32 * std::f32::consts::TAU).sin_cos()
    }

    pub(crate) fn sphere(wide: u32, deep: u32, radius: impl Fn(Vec3) -> f32) -> TriMesh {
        patch(wide, deep, |u, v| {
            let direction = if v == 0 || v == deep {
                Vec3::Y * if v == 0 { 1.0 } else { -1.0 }
            } else {
                let (sin, cos) = (v as f32 / deep as f32 * std::f32::consts::PI).sin_cos();
                let (x, z) = turn(u, wide);
                Vec3::new(x * sin, cos, z * sin)
            };
            direction * radius(direction)
        })
    }

    pub(crate) fn torus(wide: u32, deep: u32, thick: impl Fn(Vec3) -> f32) -> TriMesh {
        patch(wide, deep, |u, v| {
            let ((sin, cos), (up, out)) = (turn(u, wide), turn(v, deep));
            let ring = Vec3::new(sin, 0.0, cos);
            let around = ring * out + Vec3::Y * up;
            ring * 3.0 + around * thick(ring * 3.0 + around)
        })
    }

    pub(crate) fn bumps(at: Vec3) -> f32 {
        let wave = |p: Vec3| (p.x * 3.1).sin() * (p.y * 2.7 + 1.0).sin() * (p.z * 3.7 + 2.0).sin();
        wave(at) * 0.15 + wave(at * 3.0) * 0.05 + wave(at * 9.0) * 0.012
    }

    /// A box with hard edges, and a chart in the UVs for each side.
    pub(crate) fn cube(steps: u32, half: f32) -> TriMesh {
        let mut mesh = empty();
        for side in 0..6 {
            let sign = if side % 2 == 0 { 1.0 } else { -1.0 };
            let at = |u: u32, v: u32| {
                let line = |s: u32| (s as f32 / steps as f32 * 2.0 - 1.0) * half;
                let mut p = [0.0; 3];
                p[side / 2] = sign * half;
                p[(side / 2 + 1) % 3] = line(u) * sign;
                p[(side / 2 + 2) % 3] = line(v);
                Vec3::from(p)
            };
            append(&mut mesh, &patch(steps, steps, at), Vec3::ZERO);
        }
        mesh
    }

    /// The faces of `mesh` that are left when those with `drop` are gone.
    fn without(mut mesh: TriMesh, drop: impl Fn(Vec3) -> bool) -> TriMesh {
        let kept: Vec<_> = mesh
            .indices
            .iter()
            .copied()
            .filter(|f| !drop(f.map(|v| mesh.positions[v as usize]).iter().sum::<Vec3>() / 3.0))
            .collect();
        mesh.triangle_slots.truncate(kept.len());
        mesh.indices = kept;
        mesh
    }

    /// The twelve the acceptance tests name, eight of them closed.
    pub(crate) fn twelve() -> Vec<Shape> {
        let sheet = |steps: u32| {
            patch(steps, steps, |u, v| {
                let p = Vec3::new(u as f32 * 0.1, 0.0, v as f32 * -0.1);
                p + Vec3::Y * bumps(p) * 2.0
            })
        };

        let mut random = Random(7);
        let mut shells = empty();
        for i in 0..400 {
            let at = random.vector() * Vec3::new(20.0, 2.0, 20.0);
            let size = 0.1 + random.unit() * 0.4;
            let one = if i % 2 == 0 { cube(1, size) } else { sphere(10, 6, |_| size) };
            append(&mut shells, &one, at);
        }

        // Three sheets that meet in one line, so its edges have three faces.
        let mut fins = empty();
        for blade in 0..3 {
            let (sin, cos) = turn(blade, 3);
            let out = Vec3::new(sin, cos, 0.0);
            let one = patch(40, 40, |u, v| out * u as f32 * 0.05 + Vec3::Z * v as f32 * 0.05);
            append(&mut fins, &one, Vec3::ZERO);
        }

        let mut double = sheet(60);
        double.indices.extend(double.indices.clone().iter().map(|[a, b, c]| [*a, *c, *b]));
        double.triangle_slots = vec![0; double.indices.len()];

        let mut striped = torus(120, 48, |_| 1.0);
        for (i, slot) in striped.triangle_slots.iter_mut().enumerate() {
            *slot = u8::from(i / 2 % 120 / 15 % 2 == 1);
        }

        let shape = |name, closed, mesh| Shape { name, mesh, closed };
        vec![
            shape("box", true, cube(1, 0.5)),
            shape("smooth sphere", true, sphere(96, 64, |_| 1.0)),
            shape("torus", true, torus(128, 64, |_| 1.0)),
            shape("rock", true, sphere(160, 100, |d| 1.0 + bumps(d * 2.0))),
            shape("hard-edged cube", true, cube(32, 1.0)),
            shape("flat-shaded torus", true, flat(&torus(96, 48, |_| 1.0))),
            shape("400 shells", true, shells),
            shape("two materials", true, striped),
            shape("terrain", false, sheet(100)),
            shape("sheet with holes", false, without(sheet(90), |p| (p.x * 1.5).sin() * (p.z * 1.5).sin() > 0.75)),
            shape("three fins", false, fins),
            shape("double sheet", false, double),
        ]
    }

    /// Meshes that are wrong in some way, or hardly there.
    pub(crate) fn broken() -> Vec<Shape> {
        let mut random = Random(11);
        let one = |a: Vec3, b: Vec3, c: Vec3| {
            let mut mesh = empty();
            mesh.positions = vec![a, b, c];
            (mesh.normals, mesh.uvs) = (vec![Vec3::Z; 3], vec![Vec2::ZERO; 3]);
            (mesh.indices, mesh.triangle_slots) = (vec![[0, 1, 2]], vec![0]);
            mesh
        };
        let mut soup = empty();
        for _ in 0..3000 {
            let at = random.vector() * 2.0;
            append(&mut soup, &one(random.vector(), random.vector(), random.vector()), at);
        }

        // Points on straight lines, pairs of equal corners, and faces that use a vertex twice.
        let mut thin = sphere(48, 24, |_| 1.0);
        for i in 0..400u32 {
            let [a, b, _] = thin.indices[i as usize * 5];
            thin.indices.extend([[a, a, b], [a, b, a]]);
            append(&mut thin, &one(Vec3::X * i as f32, Vec3::X * (i + 1) as f32, Vec3::X * (i + 3) as f32), Vec3::Y);
        }
        thin.triangle_slots.resize(thin.indices.len(), 0);

        // A face without an area closes the gap between one long edge and two short ones.
        let mut closed_by_nothing = cube(2, 1.0);
        let corner = closed_by_nothing.positions.len() as u32;
        let [a, b] = [Vec3::new(1.0, -1.0, 4.0), Vec3::new(1.0, 1.0, 4.0)];
        let ends = [a, b, (a + b) / 2.0, Vec3::new(3.0, 0.0, 4.0), Vec3::new(-1.0, 0.0, 4.0)];
        closed_by_nothing.positions.extend(ends);
        closed_by_nothing.normals.extend([Vec3::Z; 5]);
        closed_by_nothing.uvs.extend([Vec2::ZERO; 5]);
        closed_by_nothing.indices.extend([[0, 3, 1], [0, 1, 2], [0, 2, 4], [2, 1, 4]].map(|f| f.map(|v| v + corner)));
        closed_by_nothing.triangle_slots.resize(closed_by_nothing.indices.len(), 0);

        let mut repeated = torus(48, 24, |_| 1.0);
        let again = repeated.clone();
        append(&mut repeated, &again, Vec3::ZERO);

        let mut book = empty();
        for page in 0..700 {
            let (sin, cos) = turn(page, 700);
            append(&mut book, &one(Vec3::ZERO, Vec3::new(sin, 0.0, cos), Vec3::Y), Vec3::ZERO);
        }

        let mut numbers = sphere(40, 20, |_| 1.0);
        for i in 0..numbers.positions.len() {
            match i % 5 {
                0 => numbers.normals[i] = Vec3::ZERO,
                1 => numbers.normals[i] = Vec3::splat(f32::NAN),
                2 => numbers.uvs[i] = Vec2::new(f32::INFINITY, f32::NAN),
                3 => numbers.uvs[i] = Vec2::splat(f32::MAX),
                _ => {}
            }
        }

        let mobius = patch(120, 8, |u, v| {
            let (sin, cos) = turn(u, 120);
            let half = (u % 120) as f32 / 120.0 * std::f32::consts::PI;
            let across = if u == 120 { 4.0 - v as f32 } else { v as f32 - 4.0 } * 0.1;
            let ring = Vec3::new(sin, 0.0, cos);
            ring * 2.0 + (ring * half.cos() + Vec3::Y * half.sin()) * across
        });

        let mut far = sphere(60, 30, |_| 0.5);
        far.positions.iter_mut().for_each(|p| *p += Vec3::new(9000.0, -4000.0, 7000.0));

        let shape = |name, mesh| Shape { name, mesh, closed: false };
        vec![
            shape("one triangle", one(Vec3::ZERO, Vec3::X, Vec3::Y)),
            shape("one huge triangle", one(Vec3::ZERO, Vec3::X * 1.0e9, Vec3::Y * 1.0e9)),
            shape("triangle soup", soup),
            shape("zero-area triangles", thin),
            shape("a seam closed by a zero-area triangle", closed_by_nothing),
            shape("everything twice", repeated),
            shape("a book of 700 pages", book),
            shape("attributes that are not numbers", numbers),
            shape("Moebius strip", mobius),
            shape("nine kilometres out", far),
            shape("random faces over a few points", {
                let mut mesh = sphere(12, 8, |_| 1.0);
                let count = mesh.positions.len() as f32;
                let mut pick = || (random.unit() * count) as u32;
                mesh.indices = (0..4000).map(|_| [pick(), pick(), pick()]).collect();
                mesh.triangle_slots = vec![0; 4000];
                mesh
            }),
        ]
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::sync::{Arc, Mutex, OnceLock};

    use glam::{Affine3A, DVec3, Quat, Vec2, Vec3};
    use horizon_core::threading::WorkScheduler;
    use horizon_mesh3d::rig::{
        Between, Bone, Clip, Influence, Joint, Keys, Placement, Rig, SoftBody, SoftPart, SoftRegion, Track,
    };
    use horizon_mesh3d::{RasterClass, TriMesh};

    use super::shapes::{Random, Shape, broken, bumps, torus, twelve};
    use crate::gpu::{CLUSTER_MASKED, GpuClusterHeader, NONE, ROOM_SHIFT, SWAY_SHIFT};
    use crate::payload::ClusterReader;
    use crate::rooms::{self, List};
    use crate::{
        CookError, CookOptions, Jobs, NaniteMesh, PageSource, PlantKind, ROOT_ERROR, SerialJobs, bvh_levels, cook,
    };

    pub(crate) fn cooked() -> &'static [(Shape, NaniteMesh)] {
        static ALL: OnceLock<Vec<(Shape, NaniteMesh)>> = OnceLock::new();
        ALL.get_or_init(|| {
            let jobs = WorkScheduler::new(4);
            twelve()
                .into_iter()
                .map(|s| (cook(&s.mesh, &CookOptions::default(), &jobs), s))
                .map(|(m, s)| (s, m.unwrap()))
                .collect()
        })
    }

    fn report(name: &str, mesh: &NaniteMesh) {
        let triangles = |of: &dyn Fn(&&GpuClusterHeader) -> bool| {
            mesh.clusters.iter().filter(of).map(|c| u32::from(c.counts[1])).sum::<u32>()
        };
        let roots = mesh.clusters.iter().filter(|c| c.parent_error == ROOT_ERROR).count();
        let top = triangles(&|c| c.parent_error == ROOT_ERROR);
        let leaves = triangles(&|c| c.child_page == NONE);
        let levels = mesh.clusters.iter().map(|c| c.counts[2]).max().unwrap_or(0) + 1;
        let error =
            mesh.clusters.iter().filter(|c| c.parent_error == ROOT_ERROR).map(|c| c.self_error).fold(0.0, f32::max);
        println!(
            "{name:<40} {leaves:>7} to {top:>5} triangles ({:>5.1} %), {roots:>3} roots, {levels:>2} levels, {:>4} clusters, root error {:>8.4} m, {} BVH levels",
            f64::from(top) / f64::from(leaves) * 100.0,
            mesh.clusters.len(),
            error,
            bvh_levels(&mesh.bvh),
        );
    }

    #[test]
    fn errors_are_strictly_monotone() {
        for (shape, mesh) in cooked() {
            report(shape.name, mesh);
            check_tables(shape.name, mesh);
        }
    }

    /// What the streamer, the shaders and the cut rely on.
    fn check_tables(name: &str, mesh: &NaniteMesh) {
        let sphere = |s: [f32; 4]| (Vec3::new(s[0], s[1], s[2]).as_dvec3(), f64::from(s[3]));
        let mut sets: BTreeMap<u32, Vec<&GpuClusterHeader>> = BTreeMap::new();
        for (i, c) in mesh.clusters.iter().enumerate() {
            assert!(c.parent_error > c.self_error, "{name}: cluster {i}");
            assert!(c.parent_error == ROOT_ERROR || c.parent_error >= c.self_error + mesh.header.grid_step * 0.99);
            let ((a, r), (b, s)) = (sphere(c.lod_sphere), sphere(c.parent_sphere));
            assert!(a.distance(b) + r <= s, "{name}: the parent's sphere holds that of cluster {i}");
            assert_eq!(c.child_page == NONE, c.self_error == 0.0, "{name}: only leaves have no error");
            sets.entry(c.group).or_default().push(c);

            let cluster = ClusterReader::new(mesh.cluster_words(i as u32), c).unwrap();
            assert!(c.counts[0] >= 3 && c.counts[0] <= 64 && (1..=124).contains(&c.counts[1]));
            let (center, half) = (Vec3::from(c.cull_center), Vec3::from(c.half_extent));
            for v in 0..cluster.vertex_count() {
                let d = cluster.position(v) - center;
                assert!(
                    d.abs().cmple(half).all() && d.length() <= c.cull_radius,
                    "{name}: cluster {i} holds its vertices"
                );
            }
            let masked = c.layout_bits & CLUSTER_MASKED != 0;
            let axis = Vec3::new(c.cone[0] as f32, c.cone[1] as f32, c.cone[2] as f32).normalize_or_zero();
            let sine = f32::from(c.cone[3]) / 127.0;
            for t in 0..cluster.triangle_count() {
                let face = cluster.triangle(t);
                assert_eq!(mesh.slots[face.material_slot as usize].raster == RasterClass::Masked, masked);
                let [a, b, c] = face.vertices.map(|v| cluster.position(v as usize));
                let normal = (b - a).cross(c - a).normalize_or_zero();
                assert!(
                    sine >= 1.0 || normal == Vec3::ZERO || normal.dot(axis) >= (1.0 - sine * sine).sqrt() - 1e-4,
                    "{name}"
                );
            }
        }
        for set in sets.values() {
            assert!(set.iter().all(|c| (c.parent_sphere, c.parent_error, c.page)
                == (set[0].parent_sphere, set[0].parent_error, set[0].page)));
            if set[0].parent_error == ROOT_ERROR {
                continue;
            }
            // Parents hold the same twenty bytes as their children, and arrive no later.
            let page = mesh.pages[set[0].page as usize];
            let above = &mesh.page_parents[page.first_parent as usize..][..page.parent_count as usize];
            let parents: Vec<_> = mesh
                .clusters
                .iter()
                .filter(|p| {
                    p.child_page == set[0].page
                        && (p.lod_sphere, p.self_error) == (set[0].parent_sphere, set[0].parent_error)
                })
                .collect();
            assert!(!parents.is_empty(), "{name}: something replaces every group");
            assert!(parents.iter().all(|p| p.page == set[0].page || above.contains(&p.page)), "{name}");
        }
        for (i, page) in mesh.pages.iter().enumerate() {
            let above = &mesh.page_parents[page.first_parent as usize..][..page.parent_count as usize];
            assert!(above.iter().all(|p| (*p as usize) < i), "{name}: coarse pages come first");
        }
        assert!(mesh.clusters[0].parent_error == ROOT_ERROR);
        let leaves: u32 = mesh.clusters.iter().filter(|c| c.child_page == NONE).map(|c| u32::from(c.counts[1])).sum();
        assert!(u64::from(leaves) <= mesh.header.source_triangles);
    }

    /// 6,000 leaves of two triangles all through a ball, on a trunk that isn't masked.
    fn plant() -> TriMesh {
        let mut random = Random(5);
        let mut mesh = torus(48, 12, |_| 0.05);
        let mut leaves = 0;
        while leaves < 6000 {
            let at = random.vector();
            if at.length() > 1.0 {
                continue;
            }
            let [u, v] = [random.vector(), random.vector()].map(|v| v.normalize_or(Vec3::X) * 0.05);
            let first = mesh.positions.len() as u32;
            mesh.positions.extend([at - u - v, at + u - v, at + u + v, at - u + v].map(|p| p * 2.0));
            mesh.normals.extend([u.cross(v).normalize_or(Vec3::Y); 4]);
            mesh.uvs.extend([Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]);
            mesh.indices.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
            mesh.triangle_slots.extend([1, 1]);
            leaves += 1;
        }
        mesh
    }

    #[test]
    fn a_plant_gets_fewer_leaves_and_stays_as_dense() {
        let jobs = WorkScheduler::new(4);
        let mesh = cook(&plant(), &CookOptions::default(), &jobs).unwrap();
        report("plant", &mesh);
        check_tables("plant", &mesh);
        assert!(mesh == cook(&plant(), &CookOptions::default(), &SerialJobs).unwrap(), "the same on every run");
        let (lo, hi) = (Vec3::from(mesh.header.bounds_min), Vec3::from(mesh.header.bounds_max));
        for (i, header) in mesh.clusters.iter().enumerate() {
            let cluster = ClusterReader::new(mesh.cluster_words(i as u32), header).unwrap();
            let inside = |p: Vec3| p.cmpge(lo).all() && p.cmple(hi).all();
            assert!((0..cluster.vertex_count()).all(|v| inside(cluster.position(v))), "no level is wider");
        }
        // How many triangles of leaves a cut has, and how large they are together.
        let leaves = |error: f32| {
            let (mut count, mut area) = (0, 0.0);
            for i in mesh.cut_ortho(1.0 / error, &|_| true) {
                let header = &mesh.clusters[i as usize];
                let cluster = ClusterReader::new(mesh.cluster_words(i), header).unwrap();
                if header.layout_bits & CLUSTER_MASKED == 0 {
                    continue;
                }
                for face in (0..cluster.triangle_count()).map(|t| cluster.triangle(t)) {
                    let [a, b, c] = face.vertices.map(|v| cluster.position(v as usize));
                    (count, area) = (count + 1, area + f64::from((b - a).cross(c - a).length()));
                }
            }
            (count, area)
        };
        let all = leaves(1e-6);
        assert_eq!(all.0, 12_000);
        let mut before = all.0;
        for (error, most) in [(0.1, 5_000), (0.15, 2_500), (0.2, 1_000)] {
            let (count, area) = leaves(error);
            println!("{error} m: {count} triangles of leaves with {:.0} % of the area", area / all.1 * 100.0);
            assert!(count <= most && count < before, "{count} triangles at an error of {error} m");
            assert!((0.95..1.05).contains(&(area / all.1)), "{area} of {} at an error of {error} m", all.1);
            before = count;
        }
    }

    /// Coarser levels take leaves away and let others grow, and still no seam may open in the wind.
    #[test]
    fn all_levels_of_a_plant_sway_alike() {
        let options = CookOptions { plant: Some(PlantKind::Tree.into()), ..CookOptions::default() };
        let mesh = cook(&plant(), &options, &WorkScheduler::new(4)).unwrap();
        let mut words = HashMap::new();
        for (id, header) in mesh.clusters.iter().enumerate() {
            let cluster = ClusterReader::new(mesh.cluster_words(id as u32), header).unwrap();
            for v in 0..cluster.vertex_count() {
                let (at, word) = (cluster.position(v).to_array().map(f32::to_bits), cluster.sway(v).unwrap());
                assert_eq!(*words.entry(at).or_insert(word), word, "cluster {id}, level {}", header.counts[2]);
            }
            // The culling reads these for a whole mesh and the vertex shaders for a cluster.
            assert_eq!(header.layout_bits & mesh.header.flags, mesh.header.flags);
        }
        assert!(mesh.clusters.iter().any(|c| c.counts[2] > 3) && words.values().any(|w| *w != 0));
        assert_eq!(crate::gpu_mesh(&mesh.header, 0, 0).flags, mesh.header.flags);
        let (steps, room) = (mesh.header.flags >> SWAY_SHIFT & 31, mesh.header.flags >> ROOM_SHIFT & 31);
        let metres = mesh.header.grid_step * (1u32 << steps) as f32;
        let height = mesh.header.bounds_max[1] - mesh.header.bounds_min[1];
        // The top of a tree goes the farthest, a twelfth of the height, and that is rounded up to a power of two.
        assert!((height * 0.079..height * 0.161).contains(&metres), "{metres} m of {height}");
        assert!(metres <= 2f32.powi(room as i32 - 16) && metres > 2f32.powi(room as i32 - 18));
    }

    /// The wood of a tree often shows both sides like its leaves, but it does not stand for any of them.
    #[test]
    fn two_sided_wood_does_not_grow_for_the_leaves_that_go() {
        let mut plant = plant();
        plant.slots[0].raster = RasterClass::Masked;
        let mesh = cook(&plant, &CookOptions::default(), &WorkScheduler::new(4)).unwrap();
        let areas = |error: f32| {
            let mut areas = [0.0f64; 2];
            for i in mesh.cut_ortho(1.0 / error, &|_| true) {
                let cluster = ClusterReader::new(mesh.cluster_words(i), &mesh.clusters[i as usize]).unwrap();
                for face in (0..cluster.triangle_count()).map(|t| cluster.triangle(t)) {
                    let [a, b, c] = face.vertices.map(|v| cluster.position(v as usize));
                    areas[face.material_slot as usize] += f64::from((b - a).cross(c - a).length());
                }
            }
            areas
        };
        let [wood, leaves] = areas(1e-6);
        for error in [0.05, 0.1, 0.15, 0.2] {
            let now = areas(error);
            println!(
                "{error} m: {:.0} % of the wood, {:.0} % of the leaves",
                now[0] / wood * 100.0,
                now[1] / leaves * 100.0
            );
            assert!(now[0] <= wood * 1.05, "the wood grew to {} of {wood}", now[0]);
            assert!((0.95..1.05).contains(&(now[1] / leaves)), "{} of {leaves}", now[1]);
        }
    }

    #[test]
    fn broken_meshes_cook() {
        let jobs = WorkScheduler::new(4);
        for Shape { name, mesh, .. } in broken() {
            let cooked = cook(&mesh, &CookOptions::default(), &jobs).unwrap_or_else(|e| panic!("{name}: {e}"));
            report(name, &cooked);
            check_tables(name, &cooked);
        }
    }

    #[test]
    fn a_mesh_with_nothing_to_show_is_an_error() {
        let [mut line, mut huge] = [broken().remove(0).mesh, broken().remove(0).mesh];
        line.positions[2] = Vec3::X * 2.0;
        assert_eq!(cook(&line, &CookOptions::default(), &SerialJobs), Err(CookError::Empty));
        // Smaller than one step of the finest grid.
        line.positions = vec![Vec3::ZERO, Vec3::X * 1e-6, Vec3::Y * 1e-6];
        assert_eq!(cook(&line, &CookOptions::default(), &SerialJobs), Err(CookError::Empty));
        line.indices.clear();
        line.triangle_slots.clear();
        assert_eq!(cook(&line, &CookOptions::default(), &SerialJobs), Err(CookError::Empty));
        huge.positions[1] = Vec3::X * f32::MAX;
        assert!(matches!(cook(&huge, &CookOptions::default(), &SerialJobs), Err(CookError::TooLarge { .. })));
    }

    #[test]
    fn jobs_that_give_up_cancel_the_cook() {
        struct Lazy;
        impl Jobs for Lazy {
            fn run(&self, _: usize, _: Arc<dyn Fn(usize) + Send + Sync>) {}
        }
        assert_eq!(cook(&torus(8, 8, |_| 1.0), &CookOptions::default(), &Lazy), Err(CookError::Cancelled));
    }

    /// Whatever ends in one cluster goes on to a dozen triangles. Nothing changes before that, no material gets lost, and the
    /// errors hold.
    #[test]
    fn a_small_mesh_ends_in_a_dozen_triangles() {
        let two = |mut mesh: TriMesh| {
            mesh.slots = vec![Default::default(); 2];
            let high = |face: &[u32; 3]| face.iter().all(|v| mesh.positions[*v as usize].y > 0.0);
            mesh.triangle_slots = mesh.indices.iter().map(|face| u8::from(high(face))).collect();
            mesh
        };
        let ball = |rings| horizon_mesh3d::primitives::sphere(1.0, rings);
        let small = [("ball", ball(8)), ("large ball", ball(48)), ("two materials", two(ball(24)))];
        let all = twelve().into_iter().chain(broken()).map(|shape| (shape.name.to_string(), shape.mesh));
        let count = |mesh: &NaniteMesh, cut: &[u32]| {
            cut.iter().map(|c| u32::from(mesh.clusters[*c as usize].counts[1])).sum::<u32>()
        };
        for (name, source) in small.map(|(name, mesh)| (name.to_string(), mesh)).into_iter().chain(all) {
            let cook = |last_triangles| {
                cook(&source, &CookOptions { last_triangles, ..CookOptions::default() }, &WorkScheduler::new(4)).unwrap()
            };
            let [before, now] = [false, true].map(cook);
            check_tables(&name, &now);
            crate::format::check_tables(&now).unwrap();
            assert!(cook(true) == now, "{name}: two cooks differ");
            let roots = |mesh: &NaniteMesh| {
                let ids = 0..mesh.clusters.len() as u32;
                ids.filter(|c| mesh.clusters[*c as usize].parent_error == ROOT_ERROR).collect::<Vec<_>>()
            };
            let (old, new) = (roots(&before), roots(&now));
            let [first, end] = [(&before, &old), (&now, &new)].map(|(mesh, roots)| count(mesh, roots));
            let slots = |mesh: &NaniteMesh, roots: &[u32]| {
                let of = |c: &u32| {
                    let cluster = ClusterReader::new(mesh.cluster_words(*c), &mesh.clusters[*c as usize]).unwrap();
                    (0..cluster.triangle_count()).map(|t| cluster.triangle(t).material_slot).collect::<Vec<_>>()
                };
                roots.iter().flat_map(of).collect::<std::collections::BTreeSet<_>>()
            };
            assert_eq!(slots(&before, &old), slots(&now, &new), "{name}: a material is gone");
            println!("{name}: {} roots, {first} triangles, now {end}", old.len());
            if old.len() > 1 {
                assert!(before == now, "{name}");
                continue;
            }
            assert!(end <= first, "{name}");
            let error = |mesh: &NaniteMesh, roots: &[u32]| mesh.clusters[roots[0] as usize].self_error;
            let known = error(&before, &old);
            for step in -8..=0 {
                let scale = 1.0 / (known.max(1e-6) * (step as f32).exp2());
                let [a, b] = [&before, &now].map(|mesh| count(mesh, &mesh.cut_ortho(scale, &|_| true)));
                assert!(b <= a && (step == 0 || a == b), "{name}: {a} and {b} triangles at 2^{step} of the last error");
            }
            if name == "ball" || name == "large ball" {
                assert!((4..=16).contains(&end), "{name}: {end} triangles are left");
                let (from, to) = (Measure::source(&source), Measure::cut(&now, &new));
                let mut random = Random(5);
                let far = to.farthest_from(&from, 2000, &mut random).max(from.farthest_from(&to, 2000, &mut random));
                assert!(f64::from(error(&now, &new)) >= far, "{name}: {far} m off");
            }
        }
    }

    /// Pieces that lie side by side are all there at every level, down to the roots, and none of them is much smaller there.
    #[test]
    fn a_mesh_of_pieces_never_loses_one() {
        const ACROSS: usize = 8;
        let mut source = TriMesh::default();
        source.slots = vec![Default::default()];
        let mut random = Random(3);
        for number in 0..ACROSS * ACROSS {
            let radius = 0.1 + 0.35 * random.unit();
            let ball = horizon_mesh3d::primitives::sphere(radius, 20);
            let at = Vec3::new((number % ACROSS) as f32, 0.0, (number / ACROSS) as f32);
            let first = source.positions.len() as u32;
            source.positions.extend(ball.positions.iter().map(|place| *place + at));
            source.normals.extend(&ball.normals);
            source.uvs.extend(&ball.uvs);
            source.indices.extend(ball.indices.iter().map(|face| face.map(|v| v + first)));
            source.triangle_slots.extend(ball.indices.iter().map(|_| 0));
        }
        let cook = |whole_shells| {
            cook(&source, &CookOptions { whole_shells, ..CookOptions::default() }, &WorkScheduler::new(4)).unwrap()
        };
        // How much of each piece there is in a cut.
        let bulks = |mesh: &NaniteMesh, cut: &[u32]| {
            let mut bulks = [0.0; ACROSS * ACROSS];
            for id in cut {
                let cluster = ClusterReader::new(mesh.cluster_words(*id), &mesh.clusters[*id as usize]).unwrap();
                for triangle in (0..cluster.triangle_count()).map(|t| cluster.triangle(t)) {
                    let corners = triangle.vertices.map(|v| cluster.position(v.into()));
                    let near = ((corners[0] + corners[1] + corners[2]) / 3.0).round();
                    let [a, b, c] = corners.map(|corner| corner - near);
                    bulks[near.z as usize * ACROSS + near.x as usize] += a.dot(b.cross(c)) / 6.0;
                }
            }
            bulks
        };
        let roots = |mesh: &NaniteMesh| {
            let ids = 0..mesh.clusters.len() as u32;
            ids.filter(|c| mesh.clusters[*c as usize].parent_error == ROOT_ERROR).collect::<Vec<_>>()
        };
        let [before, now] = [false, true].map(cook);
        check_tables("pieces", &now);
        crate::format::check_tables(&now).unwrap();
        assert!(cook(true) == now, "two cooks differ");
        let gone = bulks(&before, &roots(&before)).iter().filter(|bulk| **bulk <= 0.0).count();
        assert!(gone > 0, "nothing gets lost without it either, so this says nothing");
        let whole = bulks(&now, &now.cut_ortho(f32::MAX, &|_| true));
        let cuts = (0..12).map(|step| now.cut_ortho(1.0 / (0.0005 * f64::from(step).exp2() as f32), &|_| true));
        for cut in cuts.chain([roots(&now)]) {
            let least = bulks(&now, &cut).iter().zip(&whole).map(|(bulk, whole)| bulk / whole).fold(f32::INFINITY, f32::min);
            println!("{} clusters, the smallest piece is {least} of what it was", cut.len());
            assert!(least > 0.4);
        }
        let count: u32 = roots(&now).iter().map(|c| u32::from(now.clusters[*c as usize].counts[1])).sum();
        println!("{gone} pieces were gone, now the roots have {count} triangles");
        assert!(count as usize <= ACROSS * ACROSS * 48, "{count} triangles are always there");
    }

    /// A loading screen shows it, and one that stands still for a minute looks like a crash.
    #[test]
    fn a_cook_says_how_far_it_is_in_small_steps() {
        #[derive(Default)]
        struct Told {
            /// How far it is, and up to where the next jobs take it.
            shares: Mutex<(f32, f32)>,
            largest: Mutex<f32>,
        }
        impl Told {
            fn goes_to(&self, share: f32, steps: usize) {
                let mut shares = self.shares.lock().unwrap();
                // Where a round begins is worked out in two ways, and the last digit may differ.
                assert!(share >= shares.0 - 1.0e-6, "from {} back to {share}", shares.0);
                let mut largest = self.largest.lock().unwrap();
                *largest = largest.max((share - shares.0) / steps as f32);
                shares.0 = share;
            }
        }
        impl Jobs for Told {
            fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
                SerialJobs.run(count, job);
                let to = std::mem::take(&mut self.shares.lock().unwrap().1);
                if to > 0.0 && count > 0 {
                    self.goes_to(to, count);
                }
            }
            fn reached(&self, share: f32) {
                self.goes_to(share, 1);
            }
            fn reaches(&self, share: f32) {
                self.shares.lock().unwrap().1 = share;
            }
        }
        let told = Told::default();
        cook(&torus(256, 128, |_| 1.0), &CookOptions::default(), &told).unwrap();
        let (end, largest) = (told.shares.lock().unwrap().0, *told.largest.lock().unwrap());
        assert!(end == 1.0 && largest < 0.06, "it ends at {end}, and the largest step is {largest}");
    }

    /// The same triangles at the same places, in the same clusters, in less room.
    #[test]
    fn a_packed_mesh_is_the_same_mesh() {
        let shapes = twelve().into_iter().chain(broken()).map(|s| (s.name.to_string(), s.mesh));
        for (name, mesh) in shapes.chain([("plant".to_string(), plant())]) {
            let plain = cook(&mesh, &CookOptions::default(), &WorkScheduler::new(4)).unwrap();
            let packed = cook(&mesh, &CookOptions { packed: true, ..CookOptions::default() }, &WorkScheduler::new(4)).unwrap();
            check_tables(&name, &packed);
            crate::format::check_tables(&packed).unwrap();
            assert_eq!(plain.clusters.len(), packed.clusters.len(), "{name}");
            assert!(packed.pages.len() <= plain.pages.len(), "{name}");
            let read = |mesh: &NaniteMesh| {
                let clusters = (0u32..).zip(&mesh.clusters);
                clusters
                    .map(|(id, header)| {
                        let cluster = ClusterReader::new(mesh.cluster_words(id), header).unwrap();
                        assert!(cluster.has_places());
                        let vertices = (0..cluster.vertex_count()).map(|v| (cluster.grid(v), cluster.uv(v), cluster.normal(v)));
                        let triangles = (0..cluster.triangle_count()).map(|t| cluster.triangle(t));
                        (vertices.collect::<Vec<_>>(), triangles.collect::<Vec<_>>())
                    })
                    .collect::<Vec<_>>()
            };
            assert!(read(&plain) == read(&packed), "{name}");
            let words = |mesh: &NaniteMesh| mesh.pages.iter().map(|page| page.bytes).sum::<u32>();
            assert!(words(&packed) <= words(&plain), "{name}");
            let mut file = vec![];
            packed.write(&mut file).unwrap();
            let mut again = NaniteMesh::read(&file).unwrap();
            // Only the places in the file are new.
            again.header = packed.header;
            again.pages.iter_mut().for_each(|page| page.offset = 0);
            assert!(again == packed, "{name}");
        }
    }

    #[test]
    fn sparse_shape_keys_round_trip_with_their_original_triangles() {
        use horizon_mesh3d::morph::{Delta, Target};
        use crate::payload::{SHAPE_WORDS, cluster_words, has_shapes, shape_rows_are_sound, words_of};

        let mesh = TriMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            uvs: vec![Vec2::ZERO; 3],
            indices: vec![[0, 1, 2]],
            triangle_slots: vec![0],
            slots: vec![horizon_mesh3d::MaterialSlot::opaque("Shape")],
            morphs: vec![
                Target { name: "Lift".into(), weight: -0.25, vertices: vec![(0, Delta {
                    position: -Vec3::Z * 0.25,
                    ..Default::default()
                })] },
                Target { name: "Turn".into(), weight: 0.0, vertices: vec![(0, Delta {
                    normal: Vec3::Y,
                    tangent: Vec3::Z,
                    ..Default::default()
                })] },
            ],
            ..TriMesh::default()
        };
        for packed in [false, true] {
            let mesh = cook(&mesh, &CookOptions { packed, ..CookOptions::default() }, &SerialJobs).unwrap();
            let mut file = Vec::new();
            mesh.write(&mut file).unwrap();
            let read = NaniteMesh::read(&file).unwrap();
            assert_eq!(read.rig, mesh.rig);
            let rig = read.rig.as_ref().unwrap();
            assert_eq!(rig.morphs[0].weight, -0.25);
            assert!(rig.morphs[0].reach >= 0.25);
            assert!(rig.bones.is_empty());

            let header = &read.clusters[0];
            assert!(has_shapes(header.layout_bits));
            assert!(crate::page::is_root(header));
            let mut words = read.cluster_words(0)[..words_of(header)].to_vec();
            assert!(shape_rows_are_sound(&words, header, rig.morphs.len()));
            let start = cluster_words(3, 1, header.layout_bits);
            let directory = &words[start..start + 3];
            assert_eq!(directory.iter().map(|entry| (entry >> 16) & 255).sum::<u32>(), 2);
            let first = start + directory.len();
            assert_eq!(words[first + 3] as i32 as f32 * read.header.grid_step, -0.25);
            assert_eq!(words[first + SHAPE_WORDS + 5], 1.0f32.to_bits());
            assert_eq!(words[first + SHAPE_WORDS + 9], 1.0f32.to_bits());
            words[first] = 2;
            assert!(!shape_rows_are_sound(&words, header, rig.morphs.len()));
        }
    }

    #[test]
    fn sparse_shape_keys_pack_many_overlapping_targets() {
        use horizon_mesh3d::morph::{Delta, MAX_TARGETS, Target};

        let mut mesh = torus(12, 8, |_| 0.5);
        mesh.morphs = (0..MAX_TARGETS).map(|key| Target {
            name: format!("Shape {key}"),
            weight: 0.0,
            vertices: (0..mesh.positions.len() as u32).map(|vertex| (vertex, Delta {
                position: Vec3::X * 0.01,
                ..Delta::default()
            })).collect(),
        }).collect();
        let mesh = cook(&mesh, &CookOptions { packed: true, ..Default::default() }, &SerialJobs).unwrap();
        assert!(mesh.pages.len() > 1);
        assert!(mesh.pages.iter().all(|page| page.bytes <= crate::gpu::PAGE_BYTES as u32));
        let mut bytes = Vec::new();
        mesh.write(&mut bytes).unwrap();
        assert_eq!(NaniteMesh::read(&bytes).unwrap().rig.as_ref().unwrap().morphs.len(), MAX_TARGETS);
    }

    /// A plate is flat at rest, so two triangles are as good as thousands there. A key that lifts its middle needs more.
    #[test]
    fn coarser_levels_know_what_the_shape_keys_do() {
        use horizon_mesh3d::morph::{Delta, Target};

        const SIDE: u32 = 48;
        let at = |i: u32| Vec3::new((i % (SIDE + 1)) as f32, 0.0, (i / (SIDE + 1)) as f32) / SIDE as f32;
        let lift = |p: Vec3| 0.4 * (-(p - Vec3::new(0.5, 0.0, 0.5)).length_squared() / 0.02).exp();
        let count = (SIDE + 1) * (SIDE + 1);
        let corner = |x: u32, z: u32| z * (SIDE + 1) + x;
        let square = |(x, z)| {
            let [a, b, c, d] = [corner(x, z), corner(x, z + 1), corner(x + 1, z), corner(x + 1, z + 1)];
            [[a, b, c], [c, b, d]]
        };
        let indices: Vec<[u32; 3]> = (0..SIDE).flat_map(|z| (0..SIDE).map(move |x| (x, z))).flat_map(square).collect();
        let mesh = TriMesh {
            positions: (0..count).map(at).collect(),
            normals: vec![Vec3::Y; count as usize],
            uvs: vec![Vec2::ZERO; count as usize],
            triangle_slots: vec![0; indices.len()],
            indices,
            slots: vec![horizon_mesh3d::MaterialSlot::opaque("Plate")],
            morphs: vec![Target {
                name: "Lift".into(),
                weight: 0.0,
                vertices: (0..count).map(|v| (v, Delta { position: Vec3::Y * lift(at(v)), ..Delta::default() })).collect(),
            }],
            ..TriMesh::default()
        };
        let (surface, faces) = crate::cluster::weld(&mesh, &CookOptions::default(), &SerialJobs).unwrap();
        let (surface, dag) = crate::dag::build(surface, faces, &CookOptions::default(), &SerialJobs).unwrap();
        let (mut coarser, mut worst) = (0, 0.0f32);
        for node in dag.nodes.iter().filter(|node| node.level > 0) {
            coarser += 1;
            let mut off = 0.0f32;
            for face in node.faces.iter() {
                let [a, b, c] = face.map(|v| surface.decoded(v));
                let area = (b - a).cross(c - a).y;
                for p in (0..count).map(at) {
                    let share = |from: Vec3, to: Vec3| (to - from).cross(p - from).y / area;
                    let shares = [share(b, c), share(c, a), share(a, b)];
                    if shares.iter().all(|share| *share >= 0.0) {
                        let lifted: f32 = shares.iter().zip([a, b, c]).map(|(share, corner)| share * lift(corner)).sum();
                        off = off.max((lifted - lift(p)).abs());
                    }
                }
            }
            assert!(off <= node.self_error + 1.0e-3, "level {} is off by {off} and says {}", node.level, node.self_error);
            worst = worst.max(off);
        }
        assert!(coarser > 5 && worst > 0.05, "{coarser} coarser clusters, off by {worst} at most");
    }

    #[test]
    fn cook_is_byte_identical() {
        for shape in twelve().into_iter().chain(broken()) {
            let serial = cook(&shape.mesh, &CookOptions::default(), &SerialJobs).unwrap();
            for workers in [1, 2, 8] {
                let other = cook(&shape.mesh, &CookOptions::default(), &WorkScheduler::new(workers)).unwrap();
                // Compared as bytes, because a comparison of floats would let -0 pass for 0.
                assert_eq!(
                    bytemuck::cast_slice::<_, u8>(&serial.clusters),
                    bytemuck::cast_slice::<_, u8>(&other.clusters)
                );
                assert_eq!(bytemuck::cast_slice::<_, u8>(&serial.bvh), bytemuck::cast_slice::<_, u8>(&other.bvh));
                assert_eq!(bytemuck::cast_slice::<_, u8>(&serial.pages), bytemuck::cast_slice::<_, u8>(&other.pages));
                assert!(serial == other, "{} with {workers} workers", shape.name);
            }
        }
    }

    /// The box comes from the grid. This is what it stands for.
    #[test]
    fn the_box_is_the_one_round_every_vertex() {
        for (shape, mesh) in cooked() {
            let (surface, faces) = crate::cluster::weld(&shape.mesh, &CookOptions::default(), &SerialJobs).unwrap();
            let all = || faces.iter().flatten().map(|v| surface.decoded(*v));
            let (lo, hi) = all().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), at| (lo.min(at), hi.max(at)));
            let bits = |v: [f32; 3]| v.map(f32::to_bits);
            assert_eq!(bits(mesh.header.bounds_min), bits(lo.into()), "{}", shape.name);
            assert_eq!(bits(mesh.header.bounds_max), bits(hi.into()), "{}", shape.name);
        }
    }

    /// The mean over some clusters, in percent: of triangles, of vertices, and of whichever of the two is
    /// nearer to its limit.
    fn fill(clusters: &[&GpuClusterHeader]) -> [f64; 3] {
        let fills = clusters.iter().map(|c| [f64::from(c.counts[1]) / 124.0, f64::from(c.counts[0]) / 64.0]);
        let sum = fills.fold([0.0; 3], |sum, [t, v]| [sum[0] + t, sum[1] + v, sum[2] + t.max(v)]);
        sum.map(|v| v / clusters.len() as f64 * 100.0)
    }

    /// Not of the 124 triangles alone, because that can't be reached with 64 vertices. A patch of a smooth
    /// surface with `F` triangles and `B` border edges has `1 + F/2 + B/2` vertices, so they are used up at
    /// about 100 triangles, which is 81 %. A cluster is full when either limit is.
    #[test]
    fn fill_is_at_least_85_percent_of_the_nearer_limit() {
        let mut every = vec![];
        for (shape, mesh) in cooked().iter().filter(|(s, _)| s.closed) {
            println!("{:<20} all    {:>5.1?}", shape.name, fill(&mesh.clusters.iter().collect::<Vec<_>>()));
            every.extend(&mesh.clusters);
        }
        let [triangles, vertices, nearer] = fill(&every);
        println!("together: {triangles:.1} % of triangles, {vertices:.1} % of vertices, {nearer:.1} % of the nearer");
        assert!(nearer >= 85.0, "{nearer:.1} %");
    }

    /// The GPU pays for all 124 triangles of a cluster, so their share must not get worse unnoticed.
    /// Flat shading and small shells need more vertices for each triangle and are left out.
    #[test]
    fn leaves_of_smooth_meshes_hold_at_least_70_percent_of_the_triangles() {
        for name in ["smooth sphere", "torus", "rock", "hard-edged cube"] {
            let (_, mesh) = cooked().iter().find(|(s, _)| s.name == name).unwrap();
            let leaves: Vec<_> = mesh.clusters.iter().filter(|c| c.child_page == NONE).collect();
            let [triangles, ..] = fill(&leaves);
            println!("{name:<20} leaves {triangles:.1} % of 124 triangles");
            assert!(triangles >= 70.0, "{name}: {triangles:.1} %");
        }
    }

    /// A surface as parry3d looks things up on it, with the attributes that the cooker keeps.
    struct Measure {
        mesh: parry3d::shape::TriMesh,
        corners: Vec<[Corner; 3]>,
        origin: DVec3,
        /// It is the one with the 400 shells.
        shells: bool,
    }

    #[derive(Clone, Copy)]
    struct Corner {
        at: DVec3,
        normal: Vec3,
        uv: Vec2,
    }

    fn between(corners: &[Corner; 3], [a, b, c]: [f32; 3]) -> Corner {
        let [x, y, z] = corners;
        Corner {
            at: x.at * f64::from(a) + y.at * f64::from(b) + z.at * f64::from(c),
            normal: (x.normal * a + y.normal * b + z.normal * c).normalize_or_zero(),
            uv: x.uv * a + y.uv * b + z.uv * c,
        }
    }

    impl Measure {
        fn new(corners: Vec<[Corner; 3]>) -> Self {
            let origin = corners[0][0].at;
            let places = corners.iter().flatten().map(|c| (c.at - origin).as_vec3().to_array().into()).collect();
            let faces = (0..corners.len() as u32).map(|f| [f * 3, f * 3 + 1, f * 3 + 2]).collect();
            Self { mesh: parry3d::shape::TriMesh::new(places, faces).unwrap(), corners, origin, shells: false }
        }
        fn source(mesh: &TriMesh) -> Self {
            let corner = |v: u32| {
                let v = v as usize;
                Corner {
                    at: mesh.positions[v].as_dvec3(),
                    normal: mesh.normals[v].normalize_or_zero(),
                    uv: mesh.uvs[v],
                }
            };
            Self::new(mesh.indices.iter().map(|f| f.map(corner)).collect())
        }
        fn cut(mesh: &NaniteMesh, cut: &[u32]) -> Self {
            let mut corners = vec![];
            for i in cut {
                let cluster = ClusterReader::new(mesh.cluster_words(*i), &mesh.clusters[*i as usize]).unwrap();
                let corner = |v: u8| {
                    let v = v as usize;
                    let (normal, uv) = (cluster.normal(v), cluster.uv(v));
                    Corner { at: cluster.position(v).as_dvec3(), normal, uv }
                };
                corners.extend((0..cluster.triangle_count()).map(|t| cluster.triangle(t).vertices.map(corner)));
            }
            Self::new(corners)
        }
        /// The nearest place on the surface.
        fn nearest(&self, at: DVec3) -> Corner {
            let point = (at - self.origin).as_vec3().to_array().into();
            let shape = parry3d::shape::CompositeShapeRef(&self.mesh);
            let (face, _, place) = shape.project_local_point_and_get_location(point, f32::MAX, false).unwrap();
            between(&self.corners[face as usize], place.barycentric_coordinates().unwrap())
        }
        /// A place anywhere on a random face, and that face.
        fn any(&self, random: &mut Random) -> (Corner, usize) {
            let face = (random.unit() * self.corners.len() as f32) as usize;
            let (mut a, mut b) = (random.unit(), random.unit());
            if a + b > 1.0 {
                (a, b) = (1.0 - a, 1.0 - b);
            }
            (between(&self.corners[face], [a, b, 1.0 - a - b]), face)
        }
        /// The farthest that random places and vertices of this surface are from another one.
        fn farthest_from(&self, other: &Self, samples: usize, random: &mut Random) -> f64 {
            let away = |(at, face): (DVec3, usize)| other.nearest(at).at.distance(at).min(self.size(face));
            let any = |_| {
                let (place, face) = self.any(random);
                away((place.at, face))
            };
            let places = (0..samples).map(any).fold(0.0, f64::max);
            let vertices = (0..self.corners.len()).step_by(self.corners.len().div_ceil(samples));
            vertices.map(|f| away((self.corners[f][0].at, f))).fold(places, f64::max)
        }
        /// A shell that vanishes counts with its size, not with the way to the next one.
        fn size(&self, face: usize) -> f64 {
            if !self.shells {
                return f64::MAX;
            }
            // Cubes of 12 faces take turns with spheres of 120.
            let pair = face / 132 * 132;
            let shell = if face - pair < 12 { pair..pair + 12 } else { pair + 12..pair + 132 };
            let corners = || self.corners[shell.clone()].iter().flatten().map(|c| c.at);
            let lo = corners().fold(DVec3::MAX, DVec3::min);
            lo.distance(corners().fold(DVec3::MIN, DVec3::max))
        }
    }

    /// The errors are what the choice of a level rests on, so they are held against the real distance
    /// between the source and cuts of one error everywhere, in both directions.
    #[test]
    fn errors_are_no_less_than_the_measured_distance() {
        let samples = if cfg!(debug_assertions) { 500 } else { 5000 };
        let mut ratios = vec![];
        let mut under = vec![];
        for (shape, mesh) in cooked() {
            let mut random = Random(5);
            let mut source = Measure::source(&shape.mesh);
            source.shells = shape.name == "400 shells";
            let mut errors: Vec<f32> = mesh.clusters.iter().map(|c| c.self_error).filter(|e| *e > 0.0).collect();
            errors.sort_by(f32::total_cmp);
            errors.dedup();
            for share in [0.0, 0.25, 0.5, 0.7, 0.85, 0.95, 1.0] {
                let Some(at) = errors.get((errors.len().saturating_sub(1) as f32 * share) as usize) else {
                    continue;
                };
                let drawn = |i: &u32| {
                    let c = &mesh.clusters[*i as usize];
                    c.self_error <= *at && *at < c.parent_error
                };
                let cut: Vec<u32> = (0..mesh.clusters.len() as u32).filter(drawn).collect();
                let cut = Measure::cut(mesh, &cut);
                let out = cut.farthest_from(&source, samples, &mut random);
                let back = source.farthest_from(&cut, samples, &mut random);
                let ratio = f64::from(*at) / out.max(back);
                println!("{:<20} error {at:>8.4}  out {out:>8.4}  back {back:>8.4}  ratio {ratio:>6.2}", shape.name);
                if ratio < 1.0 {
                    under.push((shape.name, *at, ratio));
                }
                if out.max(back) > 0.0005 {
                    ratios.push(ratio);
                }
            }
        }
        ratios.sort_by(f64::total_cmp);
        println!(
            "{} cuts, median ratio {:.2}, worst {:.2}",
            ratios.len(),
            ratios[ratios.len() / 2],
            ratios[ratios.len() - 1]
        );
        assert!(under.is_empty(), "{under:?}");
        // Every bit of room in the errors is paid for with triangles in every frame.
        assert!(ratios[ratios.len() / 2] <= 1.5);
    }

    /// What a screen of 1080 lines shows at a threshold of one pixel, from several distances.
    fn at_one_pixel(name: &str, source: &TriMesh, mesh: &NaniteMesh) {
        let samples = if cfg!(debug_assertions) { 100 } else { 2000 };
        let (lo, hi) = (Vec3::from(mesh.header.bounds_min), Vec3::from(mesh.header.bounds_max));
        let mut measure = Measure::source(source);
        measure.shells = name == "400 shells";
        for far in [1.5, 3.0, 10.0, 30.0] {
            let mut random = Random(9);
            let mut triangles = 0;
            let (mut distances, mut normals, mut uvs) = (vec![], vec![], vec![]);
            let views = 4;
            for _ in 0..views {
                let mut direction = random.vector().normalize();
                direction.y = direction.y.abs();
                let camera = (lo + hi) * 0.5 + direction * (hi - lo).length() * 0.5 * far;
                let cut = mesh.cut(camera, 0.1, SCREEN, &|_| true);
                let cut = Measure::cut(mesh, &cut);
                triangles += cut.corners.len();
                for _ in 0..samples {
                    let (place, face) = measure.any(&mut random);
                    let drawn = cut.nearest(place.at);
                    let pixels = f64::from(SCREEN) / place.at.distance(camera.as_dvec3());
                    let away = drawn.at.distance(place.at).min(measure.size(face)) * pixels;
                    assert!(away <= 1.0, "{name}: {away} pixels");
                    distances.push(away);
                    // A pixel shows the mean of what lies in it, so that is what is compared.
                    let (mut before, mut after) = (Vec3::ZERO, Vec3::ZERO);
                    for _ in 0..12 {
                        let near = place.at + random.vector().as_dvec3() * 0.5 / pixels;
                        before += measure.nearest(near).normal;
                        after += cut.nearest(near).normal;
                    }
                    normals.push(f64::from(before.angle_between(after).to_degrees()));
                    // How far the texture has slid over the surface: the way on the source that changes the
                    // UVs as much.
                    let [a, b, c] = measure.corners[face];
                    let (right, down) = (b.uv - a.uv, c.uv - a.uv);
                    let (by, area) = (drawn.uv - place.uv, right.perp_dot(down));
                    if area != 0.0 {
                        let (s, t) = (by.perp_dot(down) / area, right.perp_dot(by) / area);
                        let way = (b.at - a.at) * f64::from(s) + (c.at - a.at) * f64::from(t);
                        uvs.push(way.length() * pixels);
                    }
                }
            }
            let at = |values: &mut Vec<f64>| {
                values.sort_by(f64::total_cmp);
                [0.5, 0.95, 0.99].map(|share| values[(values.len() as f64 * share) as usize])
            };
            println!(
                "{name:<14} {far:>4} radii: {:>7} triangles, off by {:.2?} pixels, normals {:.1?} degrees, UVs {:.2?} pixels",
                triangles / views,
                at(&mut distances),
                at(&mut normals),
                at(&mut uvs),
            );
        }
    }
    const SCREEN: f32 = 935.0;

    #[test]
    fn a_pixel_threshold_is_within_a_pixel_of_the_source() {
        for (shape, mesh) in cooked() {
            at_one_pixel(shape.name, &shape.mesh, mesh);
        }
    }

    #[test]
    fn collision_is_the_surface_at_its_error() {
        for (shape, mesh) in cooked() {
            assert!(!mesh.collision.indices.is_empty(), "{}", shape.name);
            assert!(mesh.collision.indices.len() as u64 <= mesh.header.source_triangles);
            assert!(mesh.collision.indices.iter().flatten().all(|v| (*v as usize) < mesh.collision.positions.len()));
            let (slots, colors) = (&mesh.collision.slots, &mesh.collision.colors);
            let one = shape.mesh.slots.len() < 2;
            assert_eq!(slots.len(), if one { 0 } else { mesh.collision.indices.len() }, "{}", shape.name);
            assert!(slots.iter().all(|slot| usize::from(*slot) < shape.mesh.slots.len()), "{}", shape.name);
            let bare = shape.mesh.colors.is_none();
            assert_eq!(colors.len(), if bare { 0 } else { mesh.collision.positions.len() }, "{}", shape.name);
            if shape.closed {
                let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
                for [a, b, c] in mesh.collision.indices.iter() {
                    for (a, b) in [(a, b), (b, c), (c, a)] {
                        *edges.entry((*a.min(b), *a.max(b))).or_default() += if a < b { 1 } else { 1000 };
                    }
                }
                assert!(edges.values().all(|uses| *uses == 1001), "{}", shape.name);
            }
        }
    }

    #[test]
    fn pages_match_their_hashes() {
        let (_, mesh) = &cooked()[3];
        let mut bytes = vec![0; crate::gpu::PAGE_BYTES];
        for (i, page) in mesh.pages.iter().enumerate() {
            mesh.read_page(i as u32, &mut bytes).unwrap();
            assert_eq!(*blake3::hash(&bytes).as_bytes(), page.digest);
        }
    }

    #[test]
    fn cooked_meshes_read_back_from_their_files() {
        for (shape, mesh) in cooked() {
            let mut file = vec![];
            mesh.write(&mut file).unwrap();
            let mut read = NaniteMesh::read(&file).unwrap_or_else(|e| panic!("{}: {e}", shape.name));
            // Only the places in the file are new.
            read.header = mesh.header;
            read.pages.iter_mut().for_each(|p| p.offset = 0);
            assert!(read == *mesh, "{}", shape.name);
        }
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "a time only means something with --release")]
    fn cook_time_of_a_million_triangles() {
        let mesh = torus(1000, 500, |p| 1.0 + bumps(p));
        assert_eq!(mesh.indices.len(), 1_000_000);
        for workers in [8, 1] {
            let start = std::time::Instant::now();
            let cooked = cook(&mesh, &CookOptions::default(), &WorkScheduler::new(workers)).unwrap();
            println!("1,000,000 triangles with {workers} workers: {:.2} s", start.elapsed().as_secs_f64());
            report("million", &cooked);
            if workers == 8 {
                at_one_pixel("million", &mesh, &cooked);
            }
        }
    }

    /// A column 4 m high whose four bones lie in a row, each vertex between two of them.
    fn column() -> TriMesh {
        let mut mesh = horizon_mesh3d::primitives::sphere(1.0, 96);
        mesh.positions.iter_mut().for_each(|p| p.y *= 2.0);
        horizon_mesh3d::weld::fill_normals(&mut mesh);
        let influence = |p: &Vec3| {
            let along = (p.y + 1.5).clamp(0.0, 3.0);
            let bone = along.floor().min(2.0);
            Influence::of([(bone as u8, 1.0 - (along - bone)), (bone as u8 + 1, along - bone)]).unwrap()
        };
        mesh.influences = mesh.positions.iter().map(influence).collect();
        let at = |bone: u32| Vec3::Y * if bone == 0 { -1.5 } else { 1.0 };
        let joint = |bone: u32| Joint {
            name: format!("{bone}"),
            parent: bone.checked_sub(1),
            rest: Placement { translation: at(bone), ..Placement::IDENTITY },
        };
        let bone = |bone: u32| Bone {
            joint: bone,
            bind: Affine3A::from_translation(Vec3::Y * (1.5 - bone as f32)),
            low: Vec3::ZERO,
            high: Vec3::ZERO,
        };
        let (joints, bones) = ((0..4).map(joint).collect(), (0..4).map(bone).collect());
        mesh.rig = Some(Arc::new(Rig { joints, bones, ..Default::default() }));
        mesh
    }

    /// Every vertex of every level is in the box that a pose gets, however its bones turn, stretch and move.
    #[test]
    fn grown_bounds_hold_every_pose() {
        let mesh = cook(&column(), &CookOptions::default(), &SerialJobs).unwrap();
        let rig = mesh.rig.as_ref().unwrap();
        let mut random = crate::format::tests::Random(77);
        let mut number = |from: f32, to: f32| from + (to - from) * random.below(1 << 20) as f32 / (1 << 20) as f32;
        let mut tightest = f32::MAX;
        for _ in 0..200 {
            let mut pose = rig.rest();
            for joint in &mut pose {
                let axis = Vec3::new(number(-1.0, 1.0), number(-1.0, 1.0), number(-1.0, 1.0)).normalize_or(Vec3::X);
                joint.rotation = Quat::from_axis_angle(axis, number(-3.0, 3.0));
                joint.scale = Vec3::new(number(-0.5, 1.5), number(0.2, 1.5), number(0.2, 1.5));
                joint.translation += Vec3::new(number(-1.0, 1.0), number(-1.0, 1.0), number(-1.0, 1.0));
            }
            let bones = rig.bones_of(&rig.joints_of(&pose));
            let (low, high) = rig.bounds_of(&bones);
            let mut seen = (Vec3::MAX, Vec3::MIN);
            for (at, header) in (0u32..).zip(&mesh.clusters) {
                let cluster = ClusterReader::new(mesh.cluster_words(at), header).unwrap();
                for vertex in 0..cluster.vertex_count() {
                    let (point, influence) = (cluster.position(vertex), cluster.influence(vertex).unwrap());
                    assert_eq!(influence.weights.iter().map(|w| u32::from(*w)).sum::<u32>(), 255);
                    let parts = influence.bones.iter().zip(influence.weights);
                    let place: Vec3 = parts
                        .map(|(bone, weight)| bones[*bone as usize].transform_point3(point) * (f32::from(weight) / 255.0))
                        .sum();
                    assert!((low - 1e-4).cmple(place).all() && place.cmple(high + 1e-4).all(), "{place} {low} {high}");
                    seen = (seen.0.min(place), seen.1.max(place));
                }
            }
            tightest = tightest.min(((high - low) / (seen.1 - seen.0)).max_element());
        }
        println!("the tightest box is {tightest:.2} times as long as what is in it");
        assert!(tightest < 1.5);
    }

    /// The bones of the column bent, twisted, stretched and moved at random.
    fn some_pose(rig: &Rig, number: &mut impl FnMut(f32, f32) -> f32) -> Vec<Affine3A> {
        let mut pose = rig.rest();
        for joint in &mut pose {
            let axis = Vec3::new(number(-1.0, 1.0), number(-1.0, 1.0), number(-1.0, 1.0)).normalize_or(Vec3::X);
            joint.rotation = Quat::from_axis_angle(axis, number(-1.5, 1.5));
            joint.scale = Vec3::splat(number(0.7, 1.3));
        }
        rig.bones_of(&rig.joints_of(&pose))
    }

    /// Each cluster stays in the box that follows its bones, and the box of each group holds its clusters and the groups below it.
    #[test]
    fn boxes_of_clusters_follow_the_bones() {
        let mesh = cook(&column(), &CookOptions::default(), &SerialJobs).unwrap();
        let rig = mesh.rig.as_ref().unwrap();
        let table = &rig.rooms;
        assert!(rooms::is_sound(table, mesh.clusters.len(), rig.bones.len()) && rooms::headers_of(table) > 0);
        let mut random = crate::format::tests::Random(78);
        let mut number = |from: f32, to: f32| from + (to - from) * random.below(1 << 20) as f32 / (1 << 20) as f32;
        let mut shares = vec![];
        for _ in 0..32 {
            let bones = some_pose(rig, &mut number);
            let whole = rig.bounds_of(&bones);
            let inside = |(low, high): (Vec3, Vec3), (from, to): (Vec3, Vec3), slack: f32| {
                (from - slack).cmple(low).all() && high.cmple(to + slack).all()
            };
            for (at, header) in (0u32..).zip(&mesh.clusters) {
                assert_eq!(header.counts[3], crate::gpu::MIXED_ZONES);
                let joined = |list| rooms::joined(table, at as usize, list, &bones);
                let own = joined(List::Own).unwrap();
                let cluster = ClusterReader::new(mesh.cluster_words(at), header).unwrap();
                for vertex in 0..cluster.vertex_count() {
                    let (point, influence) = (cluster.position(vertex), cluster.influence(vertex).unwrap());
                    let parts = influence.bones.iter().zip(influence.weights);
                    let place: Vec3 = parts
                        .map(|(bone, weight)| bones[*bone as usize].transform_point3(point) * (f32::from(weight) / 255.0))
                        .sum();
                    assert!(inside((place, place), own, 0.0), "cluster {at}: {place} {own:?}");
                }
                let (from, into) = (joined(List::From), joined(List::Into));
                assert_eq!(from.is_some(), header.child_page != NONE, "cluster {at}");
                assert_eq!(into.is_some(), header.parent_error < crate::ROOT_ERROR, "cluster {at}");
                assert!(into.is_none_or(|into| inside(own, into, 0.0)), "cluster {at}");
                assert!(from.zip(into).is_none_or(|(from, into)| inside(from, into, 0.0)), "cluster {at}");
                if header.child_page == NONE {
                    shares.push((own.1 - own.0).length() / (whole.1 - whole.0).length());
                }
            }
        }
        let mean = shares.iter().sum::<f32>() / shares.len() as f32;
        println!("a cluster's box is {:.0} % as long as that of the whole", mean * 100.0);
        assert!(mean < 0.5, "{mean}");
    }

    /// Though each group is judged by where its own bones are, no change between levels leaves a hole.
    #[test]
    fn a_cut_by_the_bones_is_watertight() {
        let mesh = cook(&column(), &CookOptions::default(), &SerialJobs).unwrap();
        let rig = mesh.rig.as_ref().unwrap();
        let mut random = crate::format::tests::Random(79);
        let mut number = |from: f32, to: f32| from + (to - from) * random.below(1 << 20) as f32 / (1 << 20) as f32;
        let (mut fewer, mut all) = (0, 0);
        for pose in 0..32 {
            let bones = some_pose(rig, &mut number);
            let (low, high) = rig.bounds_of(&bones);
            let radius = (high - low).length() * 0.5;
            for step in 0..32 {
                let away = 60f32.powf(step as f32 / 31.0);
                let way = Vec3::new(number(-1.0, 1.0), number(-0.5, 0.5), number(-1.0, 1.0)).normalize_or(Vec3::Z);
                let camera = (low + high) * 0.5 + way * (away + radius * 0.5);
                let sphere = (camera.distance((low + high) * 0.5) - radius).max(0.05);
                // 1080 lines and a threshold of a pixel.
                let coarse = |error: f32, nearest: f32| error * 935.0 > nearest;
                let refined = |cluster: u32, list: List, error: f32| {
                    let away = rooms::distance(&rig.rooms, cluster as usize, list, &bones, glam::Mat4::IDENTITY, camera);
                    coarse(error, sphere.max(away))
                };
                let cut = mesh.cut_by(&refined, &|_| true);
                let open = crate::reference::tests::edges(&mesh, &cut).values().filter(|uses| **uses != [1, 1]).count();
                assert_eq!(open, 0, "pose {pose}, {away} m");
                let triangles = |cut: &[u32]| cut.iter().map(|c| u32::from(mesh.clusters[*c as usize].counts[1])).sum::<u32>();
                fewer += triangles(&cut);
                all += triangles(&mesh.cut_by(&|_, _, error| coarse(error, sphere), &|_| true));
            }
        }
        println!("{fewer} triangles in 1024 views, {all} by the sphere of the whole");
        assert!(fewer < all);
    }

    #[test]
    fn a_file_keeps_the_boxes_that_follow_the_bones() {
        let mut mesh = cook(&column(), &CookOptions::default(), &SerialJobs).unwrap();
        for beside in [vec![], b"what a rig has beside it".to_vec()] {
            Arc::make_mut(mesh.rig.as_mut().unwrap()).beside = beside;
            let mut file = vec![];
            mesh.write(&mut file).unwrap();
            assert!(NaniteMesh::read(&file).unwrap().rig == mesh.rig);
        }
        let last = mesh.rig.as_ref().unwrap().rooms.len() - 1;
        Arc::make_mut(mesh.rig.as_mut().unwrap()).rooms[last][3] = (200 << 12) as f32;
        assert!(mesh.write(&mut vec![]).is_err(), "a box for a bone that isn't there");
    }

    /// Coarser levels keep the weights of the vertices they keep, or a joint would open or jump when the level changes.
    #[test]
    fn every_level_goes_with_the_bones_of_the_finest() {
        let mesh = cook(&column(), &CookOptions::default(), &SerialJobs).unwrap();
        assert!(mesh.clusters.iter().map(|c| c.counts[2]).max() >= Some(2));
        for (at, header) in (0u32..).zip(&mesh.clusters) {
            let cluster = ClusterReader::new(mesh.cluster_words(at), header).unwrap();
            for vertex in 0..cluster.vertex_count() {
                let influence = cluster.influence(vertex).unwrap();
                let seen: f32 =
                    influence.bones.iter().zip(influence.weights).map(|(b, w)| f32::from(*b) * f32::from(w) / 255.0).sum();
                let wanted = (cluster.position(vertex).y + 1.5).clamp(0.0, 3.0);
                assert!((seen - wanted).abs() < 0.02, "level {}: {seen} and not {wanted}", header.counts[2]);
            }
        }
    }

    #[test]
    fn a_mesh_with_bones_reads_back_from_its_file() {
        let mut source = column();
        let rig = Arc::make_mut(source.rig.as_mut().unwrap());
        let keys = Keys { between: Between::Step, times: vec![0.0, 0.5], values: vec![Vec3::ZERO, Vec3::X] };
        rig.clips = vec![Clip { name: "Walk".into(), seconds: 0.5, tracks: vec![(2, Track::Translation(keys))] }];
        rig.beside = vec![7, 0, 9];
        let region = SoftRegion {
            part: SoftPart::Belly,
            is_left: None,
            joint: 1,
            middle: Vec3::Y,
            beside: Some((0, Vec3::X)),
            out: Vec3::Z,
            down: Vec3::NEG_Y,
            reach: 0.1,
            volume: 0.001,
            full: 0.5,
            bones: vec![3],
        };
        rig.soft = SoftBody { tall: 1.7, waist: 0.1, regions: vec![region] };
        let mesh = cook(&source, &CookOptions::default(), &SerialJobs).unwrap();
        let mut bytes = vec![];
        mesh.write(&mut bytes).unwrap();
        let read = NaniteMesh::read(&bytes).unwrap();
        assert_eq!(read.rig, mesh.rig);
        assert_eq!(read.rig.unwrap().clips[0].name, "Walk");
        assert_eq!(read.page_data, mesh.page_data);
        // Cooked twice, it is the same file.
        let mut again = vec![];
        cook(&source, &CookOptions::default(), &SerialJobs).unwrap().write(&mut again).unwrap();
        assert!(bytes == again);
    }
}
