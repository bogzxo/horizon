//! Low resolution terrain and the outer surfaces of still scenery. The
//! editor and the player share both the cooker and the list of visible keys.
use super::*;
use crate::components3d::{AssetPath, TerrainHeights3D};
use crate::render3d::nanite::{
    self, CookOptions, NaniteMesh, SerialJobs,
    mesh3d::{MaterialSlot, TriMesh},
};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) type HeightsByPath = HashMap<String, crate::terrain::Heights>;

pub(super) fn heights(scene: &SceneSpec, files: Option<&TerrainHeights3D>) -> HeightsByPath {
    let mut result = HashMap::new();
    let Some(files) = files else { return result };
    for c in scene
        .entities
        .iter()
        .flat_map(|e| &e.components)
        .filter(|c| c.type_name == "Terrain3D")
    {
        if let Some(name) = field(c, "heights").and_then(Value::as_str)
            && !result.contains_key(name)
            && let Some(grid) = files.get(&AssetPath::new(name))
        {
            result.insert(name.to_string(), grid.clone());
        }
    }
    result
}

#[derive(Default, Clone)]
pub struct Proxies(HashMap<Key, Arc<NaniteMesh>>);

pub fn cook_proxies(scene: &SceneSpec, plan: &Plan) -> Proxies {
    cook_with_heights(scene, plan, None)
}

pub fn cook_with_heights(
    scene: &SceneSpec,
    plan: &Plan,
    files: Option<&TerrainHeights3D>,
) -> Proxies {
    let heights = heights(scene, files);
    Proxies(
        plan.entries
            .iter()
            .filter_map(|(&key, entries)| Some((key, merge(scene, entries, &heights)?)))
            .collect(),
    )
}

#[derive(Default)]
pub(crate) struct Display {
    pub meshes: HashMap<Key, Arc<NaniteMesh>>,
    pub bytes: u64,
    pub revision: u64,
}

impl Display {
    pub(super) fn set(&mut self, key: Key, mesh: Option<Arc<NaniteMesh>>) {
        match (self.meshes.get(&key), &mesh) {
            (None, None) => return,
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return,
            _ => {}
        }
        if let Some(old) = self.meshes.remove(&key) {
            self.bytes -= old.page_data.len() as u64 * 4;
        }
        if let Some(mesh) = mesh {
            self.bytes += mesh.page_data.len() as u64 * 4;
            self.meshes.insert(key, mesh);
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.revision = NEXT.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn show_proxies(world: &mut World, proxies: &Proxies, keys: &[Key]) {
    let display = world.resources.get_or_default::<Display>();
    let wanted: HashSet<_> = keys.iter().copied().collect();
    let remove: Vec<_> = display
        .meshes
        .keys()
        .copied()
        .filter(|k| !wanted.contains(k))
        .collect();
    for key in remove {
        display.set(key, None);
    }
    for key in wanted {
        display.set(key, proxies.0.get(&key).cloned());
    }
}

fn color(c: &ComponentSpec, fallback: [u8; 4]) -> [u8; 4] {
    if let Some(Value::Vector(v)) = field(c, "base_color")
        && let [r, g, b, ..] = v[..]
    {
        return [(r * 255.) as u8, (g * 255.) as u8, (b * 255.) as u8, 255];
    }
    fallback
}

struct Surface {
    mesh: TriMesh,
    colors: Vec<[u8; 4]>,
}

impl Surface {
    fn vertex(&mut self, m: Affine3, p: Vec3, n: Vec3, rgb: [u8; 4]) -> u32 {
        let index = self.mesh.positions.len() as u32;
        self.mesh.positions.push(m.transform_point3(p));
        self.mesh.normals.push(
            (m.matrix3.inverse().transpose() * n)
                .try_normalize()
                .unwrap_or(Vec3::Y),
        );
        self.mesh.uvs.push(p.xz());
        self.colors.push(rgb);
        index
    }

    fn ground(&mut self, m: Affine3, area: Area, h: &crate::terrain::Heights, rgb: [u8; 4]) {
        let step = (8. / h.cell()).round().clamp(1., PIECE as f32) as i32;
        let count = (area.size() - 1 + step - 1) / step;
        let stride = count.x as u32 + 1;
        for z in 0..=count.y {
            for x in 0..=count.x {
                let p = (area.min + IVec2::new(x, z) * step)
                    .min(area.max - 1)
                    .as_vec2()
                    * h.cell();
                let slope = |d: Vec2| h.height_at(p - d) - h.height_at(p + d);
                let n = Vec3::new(slope(Vec2::X), 2., slope(Vec2::Y));
                let i = self.vertex(m, Vec3::new(p.x, h.height_at(p), p.y), n, rgb);
                if x > 0 && z > 0 {
                    self.mesh
                        .indices
                        .extend([[i - stride - 1, i - 1, i - stride], [i - stride, i - 1, i]]);
                }
            }
        }
    }

    fn block(&mut self, m: Affine3, size: Vec3, rgb: [u8; 4]) {
        for (n, u, v) in [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (Vec3::Z, Vec3::X, Vec3::Y),
        ] {
            for sign in [-1., 1.] {
                let normal = n * sign;
                let [a, b, c, d] = [
                    normal - u * sign - v,
                    normal + u * sign - v,
                    normal + u * sign + v,
                    normal - u * sign + v,
                ]
                .map(|corner| self.vertex(m, corner * size * 0.5, normal, rgb));
                self.mesh.indices.extend([[a, b, c], [a, c, d]]);
            }
        }
    }

    fn add(
        &mut self,
        e: &EntitySpec,
        parent: Affine3,
        section: Option<Area>,
        files: &HeightsByPath,
    ) {
        if !e.enabled || e.nowhere {
            return;
        }
        let m = parent * matrix(e);
        let material = e
            .components
            .iter()
            .find(|c| matches!(c.type_name.as_str(), "TerrainLayer3D" | "Material3D"));
        for c in &e.components {
            match c.type_name.as_str() {
                "Terrain3D" => {
                    let cell = number(c, "cell", 0.5);
                    let h = field(c, "heights")
                        .and_then(Value::as_str)
                        .and_then(|path| files.get(path))
                        .map_or_else(
                            || crate::terrain::Heights::new(cell),
                            |grid| grid.clone().with_cell(cell),
                        );
                    let area =
                        section.unwrap_or_else(|| Area::of_size(size(c).xz().abs(), h.cell()));
                    let grass = [46, 68, 23, 255];
                    self.ground(m, area, &h, material.map_or(grass, |c| color(c, grass)));
                }
                "PrototypeBlock3D" => {
                    let stone = [108, 103, 93, 255];
                    self.block(m, size(c), material.map_or(stone, |c| color(c, stone)));
                }
                _ => {}
            }
        }
        for child in &e.children {
            self.add(child, m, None, files);
        }
    }
}

pub(super) fn merge(
    scene: &SceneSpec,
    entries: &[Entry],
    heights: &HeightsByPath,
) -> Option<Arc<NaniteMesh>> {
    let mut surface = Surface {
        mesh: TriMesh {
            slots: vec![MaterialSlot::opaque("Distant ground")],
            ..Default::default()
        },
        colors: Vec::new(),
    };
    for entry in entries {
        surface.add(
            &scene.entities[entry.root],
            Affine3::IDENTITY,
            entry.section,
            heights,
        );
    }
    let mut mesh = surface.mesh;
    if mesh.indices.is_empty() {
        return None;
    }
    mesh.colors = Some(surface.colors);
    mesh.triangle_slots.resize(mesh.indices.len(), 0);
    let options = CookOptions {
        finest_only: true,
        sdf_resolution: 0,
        ..Default::default()
    };
    nanite::cook(&mesh, &options, &SerialJobs)
        .ok()
        .map(Arc::new)
}
