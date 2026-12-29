//! Read the coarsest cut once per distinct asset. Waiting for the normal
//! cook ticket keeps source imports off the streaming worker.
use super::*;
use crate::assets3d::{AssetPath, CookTicket, MeshSource};
use crate::render3d::nanite::{
    gpu::{CLUSTER_BRICKS, PAGE_WORDS},
    page::is_root,
    payload::ClusterReader,
};
use crate::scene3d::{MeshState3D, Meshes3D, ReadyMesh3D};
use std::sync::OnceLock;

pub(super) struct Requests {
    library: Meshes3D,
    waiting: Vec<(String, CookTicket)>,
}

impl Requests {
    pub fn new(scene: &SceneSpec, entries: &BTreeMap<Key, Vec<Entry>>, library: &Meshes3D) -> Self {
        fn paths(e: &EntitySpec, files: &mut HashSet<String>) {
            for c in &e.components {
                if matches!(c.type_name.as_str(), "Mesh3D" | "PlantKind3D")
                    && let Some(name) = field(c, "asset").and_then(Value::as_str)
                    && !name.is_empty()
                {
                    files.insert(name.to_owned());
                }
            }
            for child in &e.children {
                paths(child, files);
            }
        }
        let mut files = HashSet::new();
        for entry in entries.values().flatten() {
            paths(entry.group.entity(scene), &mut files);
        }
        let mut service = library.lock();
        let waiting = files
            .into_iter()
            .map(|path| {
                let ticket = service.request(MeshSource::File(AssetPath::new(&path)), None);
                (path, ticket)
            })
            .collect();
        Self {
            library: library.clone(),
            waiting,
        }
    }

    pub fn poll(&mut self, models: &mut Models) -> bool {
        let mut service = self.library.lock();
        self.waiting.retain(|(path, ticket)| {
            match service.state(*ticket) {
                MeshState3D::Waiting => return true,
                MeshState3D::Ready(ready) => models.add(path.clone(), ready),
                MeshState3D::Failed(why) => {
                    crate::core::log_warning!("Missing proxy of {path}. {why}")
                }
            }
            service.release(*ticket);
            false
        });
        self.waiting.is_empty()
    }
}

impl Drop for Requests {
    fn drop(&mut self) {
        if !self.waiting.is_empty() {
            let mut service = self.library.lock();
            for (_, ticket) in self.waiting.drain(..) {
                service.release(ticket);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Models(HashMap<String, Model>);

struct Model {
    ready: ReadyMesh3D,
    outline: OnceLock<Outline>,
    crown: OnceLock<super::super::CrownProfile>,
}

impl Models {
    pub fn add(&mut self, path: String, ready: ReadyMesh3D) {
        self.0.insert(
            path,
            Model {
                ready,
                outline: OnceLock::new(),
                crown: OnceLock::new(),
            },
        );
    }

    pub fn crown(&self, c: &ComponentSpec) -> Option<&super::super::CrownProfile> {
        let model = self.0.get(field(c, "asset")?.as_str()?)?;
        Some(
            model
                .crown
                .get_or_init(|| super::profile::read(&model.ready)),
        )
    }

    pub fn get(&self, c: &ComponentSpec) -> Option<&Outline> {
        let Model { ready, outline, .. } = self.0.get(field(c, "asset")?.as_str()?)?;
        Some(outline.get_or_init(|| Outline::read(ready)))
    }
}

#[derive(Default)]
pub(super) struct Outline {
    pub vertices: Vec<(Vec3, Vec3, [u8; 4])>,
    pub triangles: Vec<[u32; 3]>,
}

impl Outline {
    fn read(ready: &ReadyMesh3D) -> Self {
        let mesh = &ready.mesh;
        let mut out = Self::default();
        let span = mesh.coarsest();
        let mut page = None;
        let mut buffer = Vec::new();
        for cluster in mesh
            .clusters()
            .iter()
            .filter(|c| is_root(c) && c.layout_bits & CLUSTER_BRICKS == 0)
        {
            let words = if let Some(cut) = span {
                cut.words
                    .get(cluster.data_offset.saturating_sub(cut.start) as usize..)
            } else {
                if page != Some(cluster.page) {
                    buffer.resize(PAGE_WORDS as usize, 0u32);
                    if mesh
                        .read_page(cluster.page, bytemuck::cast_slice_mut(&mut buffer))
                        .is_err()
                    {
                        continue;
                    }
                    page = Some(cluster.page);
                }
                buffer.get(cluster.data_offset as usize..)
            };
            let Some(reader) = words.and_then(|w| ClusterReader::new(w, cluster)) else {
                continue;
            };
            if !reader.has_places() {
                continue;
            }
            let mut indices = HashMap::new();
            for i in 0..reader.triangle_count() {
                let face = reader.triangle(i);
                let tint = ready
                    .materials
                    .get(face.material_slot as usize)
                    .and_then(Option::as_ref)
                    .map_or(Vec3::splat(0.45), |m| m.base_color.truncate());
                let tri = face.vertices.map(|index| {
                    *indices
                        .entry((index, face.material_slot))
                        .or_insert_with(|| {
                            let j = index as usize;
                            let rgb = reader.color(j).unwrap_or([255; 4]);
                            let color = [
                                (rgb[0] as f32 * tint.x) as u8,
                                (rgb[1] as f32 * tint.y) as u8,
                                (rgb[2] as f32 * tint.z) as u8,
                                255,
                            ];
                            let n = out.vertices.len() as u32;
                            out.vertices
                                .push((reader.position(j), reader.normal(j), color));
                            n
                        })
                });
                out.triangles.push(tri);
            }
        }
        out
    }
}
