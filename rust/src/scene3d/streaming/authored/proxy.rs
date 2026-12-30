//! Low resolution terrain and the outer surfaces of still scenery. The
//! editor and the player share both the cooker and the list of visible keys.
use super::*;
use crate::components3d::{AssetPath, MAX_TERRAIN_EDIT_LAYERS, TerrainHeights3D, TerrainStack};
use crate::render3d::nanite::{
    self, CookOptions, NaniteMesh, SerialJobs,
    mesh3d::{MaterialSlot, TriMesh},
};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) type HeightsByPath = HashMap<String, crate::terrain::Heights>;

/// Snapshot only grids used by the scene before sending a cook to a worker.
pub fn height_grids(
    scene: &SceneSpec,
    files: &TerrainHeights3D,
) -> HashMap<String, crate::terrain::Heights> {
    heights(scene, Some(files))
}

pub(super) fn heights(scene: &SceneSpec, files: Option<&TerrainHeights3D>) -> HeightsByPath {
    let mut result = HashMap::new();
    let Some(files) = files else { return result };
    for entity in groups(scene, |root| is_area(&scene.entities[root])).map(|group| group.entity(scene)) {
        for terrain in entity.components.iter().filter(|c| c.type_name == "Terrain3D") {
            let Some(path) = field(terrain, "heights").and_then(Value::as_str) else { continue };
            let stack = terrain_stack(entity, path);
            let key = stack.as_ref().map_or_else(|| AssetPath::new(path), TerrainStack::key);
            if result.contains_key(key.as_str()) { continue; }
            let grid = files.get(&key).cloned().or_else(|| {
                stack?.compose(number(terrain, "cell", 0.5), |path| files.sculpted_grid(path))
            });
            if let Some(grid) = grid {
                result.insert(key.as_str().to_owned(), grid);
            }
        }
    }
    result
}

fn terrain_stack(entity: &EntitySpec, path: &str) -> Option<TerrainStack> {
    let layers: Vec<_> = entity.components.iter().filter(|c| c.type_name == "TerrainEditLayer3D")
        .filter(|layer| !matches!(field(layer, "enabled"), Some(Value::Bool(false))))
        .take(MAX_TERRAIN_EDIT_LAYERS).filter_map(|layer| {
            let path = field(layer, "heights")?.as_str()?;
            let strength = number(layer, "strength", 1.0).clamp(0.0, 1.0);
            let visible = !matches!(field(layer, "visible"), Some(Value::Bool(false)));
            (visible && !path.is_empty() && strength > 0.0).then(|| (AssetPath::new(path), strength))
        }).collect();
    (!path.is_empty() && !layers.is_empty()).then(|| TerrainStack::new(AssetPath::new(path), layers))
}

/// Looks up an entity's terrain in a snapshot made by [`height_grids`].
pub fn terrain_grid<'a>(entity: &EntitySpec, files: &'a HeightsByPath) -> Option<&'a crate::terrain::Heights> {
    let terrain = entity.components.iter().find(|c| c.type_name == "Terrain3D")?;
    grid_for(entity, terrain, files)
}

fn grid_for<'a>(entity: &EntitySpec, terrain: &ComponentSpec, files: &'a HeightsByPath) -> Option<&'a crate::terrain::Heights> {
    let path = field(terrain, "heights")?.as_str()?;
    match terrain_stack(entity, path) {
        Some(stack) => files.get(stack.key().as_str()),
        None => files.get(path),
    }
}

#[derive(Default, Clone)]
pub struct Proxies(HashMap<Key, Surfaces>);

/// The lattice already supplied these samples for the canopy. Keep them
/// together by asset to avoid one transform and asset path per instance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Root {
    pub position: Vec3,
    pub scale: f32,
    pub yaw: f32,
    pub own: f32,
}

#[derive(Debug)]
pub(crate) struct Stand {
    pub asset: String,
    pub diameter: f32,
    pub roots: Vec<Root>,
}

fn ground_at(p: Vec2, ground: Option<&(Affine3, crate::terrain::Heights)>, base: f32) -> f32 {
    ground.map_or(base, |(transform, grid)| {
        let local = transform
            .inverse()
            .transform_point3(Vec3::new(p.x, 0., p.y));
        transform
            .transform_point3(Vec3::new(local.x, grid.height_at(local.xz()), local.z))
            .y
    })
}

/// The canopy has its own lighting and vertex alpha, even over bare terrain.
#[derive(Clone, Debug, Default)]
pub struct Surfaces {
    pub ground: Option<Arc<NaniteMesh>>,
    pub canopy: Option<Arc<NaniteMesh>>,
    pub(crate) stands: Arc<[Stand]>,
}

impl Surfaces {
    pub fn get(&self, canopy: bool) -> Option<&Arc<NaniteMesh>> {
        if canopy {
            self.canopy.as_ref()
        } else {
            self.ground.as_ref()
        }
    }

    pub fn bytes(&self) -> u64 {
        self.ground
            .iter()
            .chain(&self.canopy)
            .map(|m| m.page_data.len() as u64 * 4)
            .sum()
    }
}

impl Proxies {
    /// Release cooked branches outside the editor's current view.
    pub fn keep(&mut self, is_wanted: impl Fn(Key) -> bool) {
        self.0.retain(|key, _| is_wanted(*key));
    }

    /// Entries with no geometry are tombstones for older versions of that cell.
    pub fn take(&mut self, newer: Self) {
        self.0.extend(newer.0);
    }
}

pub fn cook_proxies(scene: &SceneSpec, plan: &Plan) -> Proxies {
    cook_with_heights(scene, plan, None)
}

pub fn cook_with_heights(
    scene: &SceneSpec,
    plan: &Plan,
    files: Option<&TerrainHeights3D>,
) -> Proxies {
    cook_with_models(scene, plan, files, &HashMap::new())
}

pub fn cook_with_models(
    scene: &SceneSpec,
    plan: &Plan,
    files: Option<&TerrainHeights3D>,
    assets: &HashMap<String, crate::scene3d::ReadyMesh3D>,
) -> Proxies {
    cook_cells_with_models(
        scene,
        plan,
        &plan.entries.keys().copied().collect::<Vec<_>>(),
        files,
        &|| true,
        assets,
    )
}

pub fn cook_cells(
    scene: &SceneSpec,
    plan: &Plan,
    keys: &[Key],
    files: Option<&TerrainHeights3D>,
    go_on: &dyn Fn() -> bool,
) -> Proxies {
    cook_cells_with_models(scene, plan, keys, files, go_on, &HashMap::new())
}

pub fn cook_cells_with_models(
    scene: &SceneSpec,
    plan: &Plan,
    keys: &[Key],
    files: Option<&TerrainHeights3D>,
    go_on: &dyn Fn() -> bool,
    assets: &HashMap<String, crate::scene3d::ReadyMesh3D>,
) -> Proxies {
    cook_cells_with_grids(scene, plan, keys, &heights(scene, files), go_on, assets)
}

/// Cook a chosen set of branches without borrowing the editor world.
pub fn cook_cells_with_grids(
    scene: &SceneSpec,
    plan: &Plan,
    keys: &[Key],
    heights: &HashMap<String, crate::terrain::Heights>,
    go_on: &dyn Fn() -> bool,
    assets: &HashMap<String, crate::scene3d::ReadyMesh3D>,
) -> Proxies {
    let mut models = models::Models::default();
    for (path, asset) in assets {
        models.add(path.clone(), asset.clone());
    }
    Proxies(
        keys.iter()
            .take_while(|_| go_on())
            .map(|&key| {
                let mesh = if key.level == 0 {
                    plan.entries
                        .get(&key)
                        .map(|entries| merge_at(scene, entries, heights, &models, 0))
                        .unwrap_or_default()
                } else if key.level <= 3
                    && branches::leaves(key).all(|k| plan.entries.contains_key(&k))
                {
                    merge_at(
                        scene,
                        &branches::joined(&plan.entries, key),
                        heights,
                        &models,
                        key.level,
                    )
                } else {
                    Surfaces::default()
                };
                (key, mesh)
            })
            .collect(),
    )
}

#[derive(Default)]
pub(crate) struct Display {
    pub meshes: HashMap<Key, Surfaces>,
    pub bytes: u64,
    pub revision: u64,
}

impl Display {
    pub(super) fn set(&mut self, key: Key, mesh: Surfaces) {
        let old = self.meshes.get(&key);
        if old.map_or(mesh.stands.is_empty(), |p| {
            Arc::ptr_eq(&p.stands, &mesh.stands) || (p.stands.is_empty() && mesh.stands.is_empty())
        }) && [false, true].into_iter().all(|canopy| {
            match (old.and_then(|pair| pair.get(canopy)), mesh.get(canopy)) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
        }) {
            return;
        }
        if let Some(old) = self.meshes.remove(&key) {
            self.bytes -= old.bytes();
        }
        if mesh.ground.is_some() || mesh.canopy.is_some() || !mesh.stands.is_empty() {
            self.bytes += mesh.bytes();
            self.meshes.insert(key, mesh);
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.revision = NEXT.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn show_proxies(world: &mut World, proxies: &Proxies, keys: &[Key]) {
    let display = world.resources.get_or_default::<Display>();
    let revision = display.revision;
    let wanted: HashSet<_> = keys.iter().copied().collect();
    let remove: Vec<_> = display
        .meshes
        .keys()
        .copied()
        .filter(|k| !wanted.contains(k))
        .collect();
    for key in remove {
        display.set(key, Surfaces::default());
    }
    for key in wanted {
        display.set(key, proxies.0.get(&key).cloned().unwrap_or_default());
    }
    if display.revision != revision {
        world.note_given();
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
    stands: Vec<Stand>,
    stride: f32,
    patches: BTreeMap<(Key, u32), super::super::canopy::Field>,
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
        let step = (8. * self.stride / h.cell())
            .round()
            .clamp(1., PIECE as f32) as i32;
        let count = (area.size() - 1 + step - 1) / step;
        let sample = |surface: &mut Self, grid: Vec2| {
            let p = grid * h.cell();
            let slope = |d: Vec2| h.height_at(p - d) - h.height_at(p + d);
            let n = Vec3::new(slope(Vec2::X), 2., slope(Vec2::Y));
            surface.vertex(m, Vec3::new(p.x, h.height_at(p), p.y), n, rgb)
        };
        let stride = count.x as u32 + 1;
        let first = self.mesh.positions.len() as u32;
        for z in 0..=count.y {
            for x in 0..=count.x {
                let grid = (area.min + IVec2::new(x, z) * step).min(area.max - 1);
                sample(self, grid.as_vec2());
            }
        }
        for z in 0..count.y {
            for x in 0..count.x {
                let i = first + z as u32 * stride + x as u32;
                let [a, b, c, d] = [i, i + stride, i + stride + 1, i + 1];
                if step == 1 || (x > 0 && z > 0 && x + 1 < count.x && z + 1 < count.y) {
                    self.mesh.indices.extend([[a, b, d], [d, b, c]]);
                    continue;
                }
                // A neighbour can already be resident at full resolution.
                // Keep its exact edge samples and fan just the outer quads.
                let lo = area.min + IVec2::new(x, z) * step;
                let hi = (lo + step).min(area.max - 1);
                let centre = sample(self, (lo + hi).as_vec2() * 0.5);
                let left = IVec2::new(lo.x, hi.y);
                let right = IVec2::new(hi.x, lo.y);
                for (start, end, from, to, edge) in [
                    (a, b, lo, left, x == 0),
                    (b, c, left, hi, z + 1 == count.y),
                    (c, d, hi, right, x + 1 == count.x),
                    (d, a, right, lo, z == 0),
                ] {
                    let mut prev = start;
                    if edge {
                        let delta = to - from;
                        for j in 1..delta.abs().max_element() {
                            let next = sample(self, (from + delta.signum() * j).as_vec2());
                            self.mesh.indices.push([centre, prev, next]);
                            prev = next;
                        }
                    }
                    self.mesh.indices.push([centre, prev, end]);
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

    fn stand(
        &mut self,
        e: &EntitySpec,
        m: Affine3,
        field_spec: &ComponentSpec,
        models: &models::Models,
        ground: Option<&(Affine3, crate::terrain::Heights)>,
    ) {
        use super::super::canopy::Field;
        use crate::components3d::PlantKind3D;
        let middle = m.translation.xz();
        let whole = size(field_spec).xz().abs();
        let stride = self.stride;
        let base = if ground.is_some() {
            0
        } else {
            m.translation.y.to_bits()
        };
        for (i, c) in e
            .components
            .iter()
            .enumerate()
            .filter(|(_, c)| c.type_name == "PlantKind3D")
        {
            let Some(profile) = models.crown(c) else {
                continue;
            };
            let Some(asset) = field(c, "asset").and_then(Value::as_str) else {
                continue;
            };
            let look = PlantKind3D {
                asset: AssetPath::new(asset),
                density: number(c, "density", 1.),
                spacing: number(c, "spacing", 0.6),
                scale: number(c, "scale", 1.),
                scale_spread: number(c, "scale_spread", 0.25),
                weight: number(c, "weight", 0.5),
                patch_size: number(c, "patch_size", 0.),
                patch_cover: number(c, "patch_cover", 0.4),
                painted: field(c, "painted")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                ..Default::default()
            };
            if profile.height * look.scale < 1. {
                continue;
            }
            let twin = e.components[..i]
                .iter()
                .filter(|prev| {
                    prev.type_name == "PlantKind3D" && field(prev, "asset") == field(c, "asset")
                })
                .count();
            let mut crown = profile.clone();
            crown.radius /= stride;
            let offset = number(c, "ground_offset", 0.);
            let mut roots = Vec::new();
            look.crowns(middle, whole, twin as u32, |p, scale, yaw, own| {
                let y = ground_at(p, ground, m.translation.y) + offset;
                roots.push(Root {
                    position: Vec3::new(p.x, y, p.y),
                    scale,
                    yaw,
                    own,
                });
                let p = p / stride;
                let q = (p / CELL).floor().as_ivec2();
                let key = Key {
                    x: q.x,
                    z: q.y,
                    level: 0,
                };
                self.patches
                    .entry((key, base))
                    .or_insert_with(|| Field::new(key))
                    .cover(p, scale, yaw, &crown, u32::MAX);
            });
            if !roots.is_empty() {
                self.stands.push(Stand {
                    asset: asset.to_owned(),
                    diameter: 2. * profile.radius * look.scale,
                    roots,
                });
            }
        }
    }

    fn finish_stands(
        &mut self,
        ground: Option<&(Affine3, crate::terrain::Heights)>,
    ) -> Option<Arc<NaniteMesh>> {
        let mut mesh = TriMesh {
            slots: vec![MaterialSlot::opaque("Canopy")],
            ..Default::default()
        };
        let mut colors = Vec::new();
        for ((_, base), patch) in std::mem::take(&mut self.patches) {
            patch.surface(&mut mesh, &mut colors, self.stride, |p| {
                ground_at(p, ground, f32::from_bits(base))
            });
        }
        for n in &mut mesh.normals {
            *n = n.try_normalize().unwrap_or(Vec3::Y);
        }
        cook_surface(mesh, colors)
    }

    fn add(
        &mut self,
        e: &EntitySpec,
        parent: Affine3,
        section: Option<Area>,
        files: &HeightsByPath,
        models: &models::Models,
        ground: Option<&(Affine3, crate::terrain::Heights)>,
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
                "PlantField3D" => self.stand(e, m, c, models, ground),
                "Terrain3D" => {
                    let cell = number(c, "cell", 0.5);
                    let h = grid_for(e, c, files)
                        .map_or_else(
                            || crate::terrain::Heights::new(cell),
                            |grid| grid.clone().with_cell(cell),
                        );
                    let area =
                        section.unwrap_or_else(|| Area::of_size(size(c).xz().abs(), h.cell()));
                    let grass = [46, 68, 23, 255];
                    self.ground(m, area, &h, material.map_or(grass, |c| color(c, grass)));
                }
                "Mesh3D"
                    if !matches!(field(c, "visible"), Some(Value::Bool(false)))
                        && field(c, "cast_shadows").and_then(Value::as_str) != Some("only") =>
                {
                    if let Some(outline) = models.get(c) {
                        let base = self.mesh.positions.len() as u32;
                        for &(p, n, rgb) in &outline.vertices {
                            self.vertex(m, p, n, material.map_or(rgb, |c| color(c, rgb)));
                        }
                        self.mesh
                            .indices
                            .extend(outline.triangles.iter().map(|face| face.map(|i| i + base)));
                    }
                }
                "PrototypeBlock3D" => {
                    let stone = [108, 103, 93, 255];
                    self.block(m, size(c), material.map_or(stone, |c| color(c, stone)));
                }
                _ => {}
            }
        }
        for child in &e.children {
            self.add(child, m, None, files, models, ground);
        }
    }
}

pub(super) fn merge_at(
    scene: &SceneSpec,
    entries: &[Entry],
    heights: &HeightsByPath,
    models: &models::Models,
    level: u8,
) -> Surfaces {
    let mut surface = Surface {
        stride: (1 << level) as f32,
        patches: BTreeMap::new(),
        stands: Vec::new(),
        mesh: TriMesh {
            slots: vec![MaterialSlot::opaque("Distant ground")],
            ..Default::default()
        },
        colors: Vec::new(),
    };
    let ground = entries.iter().find_map(|entry| {
        let owner = entry.group.entity(scene);
        let c = owner
            .components
            .iter()
            .find(|c| c.type_name == "Terrain3D")?;
        let grid = grid_for(owner, c, heights)?;
        Some((
            entry.group.parent(scene) * matrix(owner),
            grid.clone().with_cell(number(c, "cell", 0.5)),
        ))
    });
    for entry in entries {
        surface.add(
            entry.group.entity(scene),
            entry.group.parent(scene),
            entry.section,
            heights,
            models,
            ground.as_ref(),
        );
    }
    Surfaces {
        canopy: surface.finish_stands(ground.as_ref()),
        ground: cook_surface(surface.mesh, surface.colors),
        stands: surface.stands.into(),
    }
}

fn cook_surface(mut mesh: TriMesh, colors: Vec<[u8; 4]>) -> Option<Arc<NaniteMesh>> {
    if mesh.indices.is_empty() {
        return None;
    }
    mesh.colors = Some(colors);
    mesh.triangle_slots.resize(mesh.indices.len(), 0);
    let options = CookOptions {
        finest_only: true,
        sdf_resolution: 0,
        ..Default::default()
    };
    crate::assets3d::cell_mesh(
        || mesh_key(&mesh),
        || {
            let mut cooked = nanite::cook(&mesh, &options, &SerialJobs).ok()?;
            // Only the near entities own collision. A distant surface is
            // drawn as one mesh and never queried by the physics world.
            cooked.collision = Default::default();
            Some(cooked)
        },
    )
    .map(Arc::new)
}

// Key the actual worker input. Edits to a terrain border, material,
// placement or imported model invalidate only the affected cells.
fn mesh_key(mesh: &TriMesh) -> crate::assets3d::CookId {
    let mut hash = blake3::Hasher::new();
    hash.update(b"Horizon authored surface 2");
    hash.update(&nanite::BUILDER_VERSION.to_le_bytes());
    for bytes in [
        bytemuck::cast_slice(&mesh.positions),
        bytemuck::cast_slice(&mesh.normals),
        bytemuck::cast_slice(&mesh.uvs),
        bytemuck::cast_slice(&mesh.indices),
        bytemuck::cast_slice(mesh.colors.as_deref().unwrap_or_default()),
    ] {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    crate::assets3d::CookId(hash.finalize().into())
}

#[cfg(test)]
#[test]
fn proxy_edges_match_full_resolution_even_on_a_partial_piece() {
    let mut shape = Surface {
        stride: 1.,
        patches: BTreeMap::new(),
        stands: Vec::new(),
        mesh: TriMesh::default(),
        colors: Vec::new(),
    };
    let heights = crate::terrain::Heights::new(2.);
    let lo = IVec2::new(-64, -16);
    let hi = IVec2::new(-1, 19);
    shape.ground(Affine3::IDENTITY, Area::new(lo, hi + 1), &heights, [255; 4]);
    let grid: HashSet<_> = shape
        .mesh
        .positions
        .iter()
        .map(|p| (p.xz() / 2.).as_ivec2())
        .collect();
    for x in lo.x..=hi.x {
        for z in [lo.y, hi.y] {
            assert!(grid.contains(&IVec2::new(x, z)));
        }
    }
    for z in lo.y..=hi.y {
        for x in [lo.x, hi.x] {
            assert!(grid.contains(&IVec2::new(x, z)));
        }
    }
    let mut area = 0.;
    for triangle in &shape.mesh.indices {
        let [a, b, c] = triangle.map(|i| shape.mesh.positions[i as usize]);
        let twice = (b - a).cross(c - a).y;
        assert!(twice > 0.);
        area += twice / 2.;
    }
    assert_eq!(area, ((hi.x - lo.x) * (hi.y - lo.y)) as f32 * 4.);
}

#[cfg(test)]
#[test]
fn proxy_cache_key_tracks_visible_changes() {
    let mut mesh = TriMesh {
        positions: vec![Vec3::ZERO, Vec3::Z, Vec3::X],
        colors: Some(vec![[128, 130, 140, 255]; 3]),
        indices: vec![[0, 1, 2]],
        ..Default::default()
    };
    let first = mesh_key(&mesh);
    assert_eq!(first, mesh_key(&mesh));
    mesh.colors.as_mut().unwrap()[0][2] += 1;
    let painted = mesh_key(&mesh);
    assert_ne!(first, painted);
    mesh.positions[0].y += 0.25;
    assert_ne!(painted, mesh_key(&mesh));
}
