//! Apply changes to instance ranges without rebuilding the list of instances.
use super::*;
use crate::render3d::shadow::{SUN_SPACING, SunGround};
use crate::render3d::material::{Crown, CrownTable};
use crate::render3d::{nanite::NaniteMesh, water::Water};
use crate::scene3d::streaming::Change;
use crate::scene3d::streaming::ground::{ActiveGround, Tile};
use crate::scene3d::streaming::{CELL, Cell, Detail, Loader, Node, Placement, Streaming3D, View};
use glam::Vec2;
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

mod outcrops;
mod litter;
mod stands;
use outcrops::{Outcrop, RangeView};

struct Prepared {
    heights: Vec<(f32, u32)>,
    tile: Option<Arc<Tile>>,
    /// The template of each instance.
    models: Vec<u16>,
    outcrops: Vec<Outcrop>,
    meshes: Vec<Arc<NaniteMesh>>,
    waters: Vec<Arc<Water>>,
    trees: u64,
    surface_trees: u64,
    bushes: u64,
    triangles: u64,
    instances: Vec<GpuInstance>,
}

fn prepare(cell: Cell, templates: &[(GpuInstance, u64)]) -> Prepared {
    let heights = crate::scene3d::streaming::visibility::heights(&cell);
    let mut triangles = 0;
    let mut outcrops = Vec::new();
    let mut models: Vec<_> = cell.terrain.iter().chain(&cell.plants).map(|p| p.template as u16).collect();
    let mut instances: Vec<_> = cell
        .terrain
        .into_iter()
        .chain(cell.plants)
        .enumerate()
        .map(|(i, p)| {
            let (template, n) = templates[p.template];
            if template.user & (OUTCROP | VEGETATION_RING) == OUTCROP {
                outcrops.push(Outcrop::new(i, p.transform));
            }
            triangles += n;
            instance(template, p)
        })
        .collect();
    let mut meshes = Vec::new();
    if let Some(tile) = &cell.tile {
        let mesh = tile.cook().expect("valid finite streamed terrain");
        triangles += mesh.header.source_triangles;
        let place = Placement { template: tile.template, transform: Affine3::IDENTITY, tint: u32::MAX };
        models.push(tile.template as u16);
        let mut terrain = instance(templates[tile.template].0, place);
        terrain.user |= STREAMED_TERRAIN;
        instances.push(terrain);
        meshes.push(mesh);
    }
    if let Some((place, mesh)) = cell.proxy {
        triangles += mesh.header.source_triangles;
        models.push(place.template as u16);
        let mut proxy = instance(templates[place.template].0, place);
        // Positions in this mesh are already in world space. Its vertices
        // sample the gust map directly, unlike a mesh rooted at one foot.
        proxy.user |= CANOPY_SURFACE;
        instances.push(proxy);
        meshes.push(mesh);
    }
    Prepared {
        heights,
        tile: cell.tile,
        models,
        outcrops,
        meshes,
        waters: cell.waters,
        trees: cell.trees,
        surface_trees: cell.surface_trees,
        bushes: cell.bushes,
        triangles,
        instances,
    }
}

struct Upload {
    change: Change<Prepared>,
    staged: Vec<(Node, Loaded)>,
    done: usize,
}

struct Loaded {
    heights: Vec<(f32, u32)>,
    tile: Option<Arc<Tile>>,
    /// The template of each instance.
    models: Vec<u16>,
    outcrops: Vec<Outcrop>,
    meshes: Vec<MeshHandle>,
    waters: Vec<Arc<Water>>,
    mesh_bytes: usize,
    groups: Vec<u32>,
    slots: Vec<u32>,
    /// Indices whose templates have `INSTANCE_NO_SHADOW`, cleared while hidden during upload.
    no_shadow: Vec<usize>,
    kind: Detail,
    trees: u64,
    surface_trees: u64,
    bushes: u64,
    count: usize,
    triangles: u64,
    generation: u64,
}

struct Fade {
    outgoing: Vec<Loaded>,
    incoming: Vec<(Node, u64)>,
    // Nonpositive ages keep the old set untouched and all newly
    // staged instances invisible to the camera and the shadow atlas.
    age: i32,
}

// Use the same clock for every child of a split and for every part of
// a tree. Adjacent cells should not all change their first texel on the
// same draw. Use the enclosing node to keep a reverse crossing stable.
fn first_age(key: Node) -> i32 {
    let mut h = (key.x as u32).wrapping_mul(0x9e37_79b1) ^ (key.z as u32).wrapping_mul(0x85eb_ca77) ^ u32::from(key.level);
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    -(((h ^ (h >> 15)) % 6) as i32)
}

// Bit 0 belongs to the material. Bit 10 says that the tint carries baked occlusion.
const BAKED_AO: u32 = 1 << 10;
const STREAMED_TERRAIN: u32 = 1 << 11;
// Bits 12 and 13 identify the streamed vegetation level for culling diagnostics.
const VEGETATION_SHIFT: u32 = 12;
const CANOPY_SURFACE: u32 = 1 << 14;
const OUTCROP: u32 = 1 << 15;
const VEGETATION_RING: u32 = 3 << VEGETATION_SHIFT;
// Stones belong to the cover ring. Solid scans keep ring zero so both
// the sun and the camera can distinguish them during and after a fade.
const COVER_STONE: u32 = OUTCROP | (1 << VEGETATION_SHIFT);
const KEEP_ON_FADE: u32 = 1 | BAKED_AO | STREAMED_TERRAIN | CANOPY_SURFACE | OUTCROP | (3 << VEGETATION_SHIFT);

impl Loaded {
    fn slot(&self, i: usize) -> usize {
        if self.groups.is_empty() { self.slots[i] as usize } else { self.groups[i / 64] as usize + i % 64 }
    }

    /// Gives each instance the material run that its template has now, `runs`. A texture that arrives moves the run of its model,
    /// and another model gets the place of the old one, so nothing may keep what it had when the cell was prepared.
    fn follow_runs(&self, renderer: &mut Extractor3D, runs: &[u32]) {
        for (i, &template) in self.models.iter().enumerate() {
            let slot = self.slot(i);
            let mut instance = renderer.instances[slot];
            let base = runs[usize::from(template)];
            if instance.material_base != base {
                instance.material_base = base;
                renderer.write(slot, instance);
            }
        }
    }

    fn fade(&self, renderer: &mut Extractor3D, age: u32, incoming: bool) {
        for i in 0..self.count {
            let at = self.slot(i);
            let mut instance = renderer.instances[at];
            if incoming {
                instance.flags |= INSTANCE_VISIBLE;
                if !self.no_shadow.is_empty() && self.no_shadow.binary_search(&i).is_ok() {
                    instance.flags |= INSTANCE_NO_SHADOW;
                }
                let cliff = instance.user & (OUTCROP | VEGETATION_RING) == OUTCROP;
                if instance.user & STREAMED_TERRAIN == 0 && !cliff {
                    let ring = if self.surface_trees > 0 && i + 1 == self.count && self.meshes.len() > 1 { 2 } else { self.kind.ring() };
                    instance.user = (instance.user & !VEGETATION_RING) | ((1 + ring as u32) << VEGETATION_SHIFT);
                }
            }
            fade_instance(&mut instance, age, incoming);
            renderer.write(at, instance);
        }
    }
}

fn fade_instance(instance: &mut GpuInstance, age: u32, incoming: bool) {
    let masked = if instance.user & 0xffff0000 == 0x53540000 {
        instance.user & 512 != 0
    } else {
        instance.flags & INSTANCE_FORCE_MASKED != 0
    };
    if age >= 6 {
        instance.user &= KEEP_ON_FADE;
        if !masked {
            instance.flags &= !INSTANCE_FORCE_MASKED;
        }
    } else {
        instance.flags |= INSTANCE_FORCE_MASKED;
        instance.user =
            0x53540000 | (age << 1) | (u32::from(incoming) << 8) | (u32::from(masked) << 9) | (instance.user & KEEP_ON_FADE);
    }
}

// The same tree can be a mesh on its own or one of several in a group.
// Work in each mesh's coordinate system. Placement rotation, scale and
// translation are applied later, exactly as they are to the leaf normals.
fn crown_table(config: &Streaming3D, models: &[(GpuInstance, u64)]) -> Option<Arc<CrownTable>> {
    let mut profiles = BTreeMap::new();
    for group in config.source.plant_groups() {
        let mut trees = Vec::with_capacity(group.members.len());
        for member in &group.members {
            let shape = &member.crown;
            let centre = if shape.pointed { 0.56 } else { 0.68 };
            let tree = Crown {
                centre: Vec3::Y * (shape.height * centre),
                radius: shape.radius,
                depth: shape.height * (1.0 - centre),
                color: shape.color,
            };
            if let Some((model, _)) = models.get(member.template) {
                profiles.entry(model.mesh).or_insert_with(|| vec![tree]);
            }
            trees.push(Crown {
                centre: Vec3::from(member.offset) + tree.centre * member.scale,
                radius: tree.radius * member.scale,
                depth: tree.depth * member.scale,
                ..tree
            });
        }
        if let Some((model, _)) = group.template.and_then(|merged| models.get(merged)) {
            profiles.insert(model.mesh, trees);
        }
    }
    (!profiles.is_empty()).then(|| Arc::new(CrownTable::new(profiles)))
}

pub(super) struct Resident {
    pub(super) crowns: Option<Arc<CrownTable>>,
    pub(super) sun_ground: Option<Arc<SunGround>>,
    active: ActiveGround,
    grass: BTreeMap<Node, Arc<Tile>>,
    earths: BTreeMap<usize, Arc<[Earth]>>,
    waters: Vec<(Arc<Water>, usize)>,
    mesh_bytes: usize,
    loader: Option<Loader<Prepared>>,
    pending: VecDeque<Change<Prepared>>,
    current: Option<Upload>,
    world: u64,
    templates: Vec<usize>,
    /// Where the material run of each template was last.
    runs: Vec<u32>,
    has_outcrops: bool,
    litter: litter::Patch,
    cells: HashMap<Node, Loaded>,
    count: [u64; 3],
    bushes: [u64; 3],
    world_bushes: u64,
    instances: usize,
    triangles: u64,
    integrated: u64,
    generation: u64,
    fading: VecDeque<Fade>,
    last: Option<Vec2>,
    request: Option<View>,
    camera: Option<Camera>,
    rock_view: Option<RangeView>,
    log: Option<BufWriter<std::fs::File>>,
}

impl Resident {
    pub(super) fn has_grass(&self) -> bool {
        !self.grass.is_empty()
    }

    pub(super) fn grass(&self) -> impl Iterator<Item = GrassField> + '_ {
        self.grass.values().filter_map(|tile| {
            // Extra space keeps the set stable across small camera steps.
            if self.last.is_some_and(|eye| tile.key.distance(eye) > crate::render3d::grass::TUFT_REACH + CELL) {
                return None;
            }
            let field = tile.grass.as_ref()?;
            Some(GrassField { earths: self.earths[&tile.template].clone(), ..field.clone() })
        })
    }
    pub(super) fn waters(&self) -> impl Iterator<Item = Water> + '_ {
        self.waters.iter().map(|(water, _)| water.as_ref().clone())
    }
    pub fn loading(&self) -> bool {
        self.count.iter().sum::<u64>() != self.world || self.bushes.iter().sum::<u64>() != self.world_bushes
    }

    /// Whether cells are still made, taken over or faded.
    pub fn is_settling(&self) -> bool {
        let is_at_work = self.loader.as_ref().is_some_and(Loader::is_at_work);
        is_at_work || !self.pending.is_empty() || self.current.is_some() || !self.fading.is_empty()
    }

    /// Whether the ground around the camera has never been there. Beyond the edge of the world there is none, and then it is over as
    /// soon as everything else has come.
    pub fn awaits_first(&self) -> bool {
        self.camera.is_none() && self.loading()
    }

    fn new(config: &Streaming3D) -> Self {
        let log = std::env::var_os("HORIZON_STREAM_LOG").and_then(|file| {
            let mut out = BufWriter::new(std::fs::File::create(file).ok()?);
            writeln!(out,"frame,x,y,z,world,singles,grouped,proxy,cells,instances,slots,missing64,cell_us,source_triangles,fading,world_bushes,loaded_bushes,distant_bushes,integrations,cell_mesh_page_bytes,grass_cells,water_bodies,pending_changes,staged_cells,textures_loading,textures_busy,texture_bytes,ground_albedos").ok()?;
            Some(out)
        });
        Self {
            sun_ground: None,
            crowns: None,
            active: config.active.clone(),
            grass: BTreeMap::new(),
            earths: BTreeMap::new(),
            waters: vec![],
            mesh_bytes: 0,
            loader: None,
            pending: VecDeque::new(),
            current: None,
            world: config.source.count(),
            templates: vec![],
            runs: vec![],
            has_outcrops: false,
            litter: litter::Patch::default(),
            cells: HashMap::new(),
            count: [0; 3],
            bushes: [0; 3],
            world_bushes: config.source.bushes(),
            instances: 0,
            triangles: 0,
            integrated: 0,
            generation: 0,
            fading: VecDeque::new(),
            last: None,
            request: None,
            camera: None,
            rock_view: None,
            log,
        }
    }

    fn request(&mut self, eye: Vec2, vegetation: crate::render3d::vegetation::Vegetation) {
        let delta = eye - self.last.replace(eye).unwrap_or(eye);
        let lead = if delta.length() < 64.0 { (delta * 24.0).clamp_length_max(128.0) } else { Vec2::ZERO };
        let view = View { eye, ahead: eye + lead, vegetation };
        if self.loader.as_ref().is_some_and(Loader::edited)
            || self
                .request
                .is_none_or(|v| v.vegetation != vegetation || v.eye.distance(eye) >= 12.0 || v.ahead.distance(view.ahead) >= 48.0)
        {
            let Some(loader) = &self.loader else { return };
            loader.update(view);
            self.request = Some(view);
        }
    }

    fn missing(&self, eye: Vec2) -> usize {
        let lower = ((eye - 64.0) / CELL).floor().as_ivec2();
        let upper = ((eye + 64.0) / CELL).floor().as_ivec2();
        let mut missing = 0;
        for x in lower.x..=upper.x {
            for z in lower.y..=upper.y {
                let key = Node { x, z, level: 0 };
                if key.distance(eye) <= 64.0 && !self.cells.get(&key).is_some_and(|c| c.kind == Detail::Trees) {
                    missing += 1;
                }
            }
        }
        missing
    }

    fn follow_runs(&mut self, renderer: &mut Extractor3D) {
        self.runs.resize(self.templates.len(), 0);
        let mut moved = false;
        for (run, &at) in self.runs.iter_mut().zip(&self.templates) {
            let now = &renderer.instances[at];
            // A model that is read again has no materials for some frames. Until then the last ones are kept.
            if now.flags != 0 && *run != now.material_base {
                (*run, moved) = (now.material_base, true);
            }
        }
        if moved {
            for entry in self.cells.values().chain(self.fading.iter().flat_map(|fade| &fade.outgoing)) {
                entry.follow_runs(renderer, &self.runs);
            }
        }
    }

    fn remove(&mut self, key: Node) -> Loaded {
        let old = self.cells.remove(&key).expect("a node is retired once");
        if let Some(tile) = &old.tile {
            self.world = self.world.saturating_add_signed(-tile.population_change[0]);
            self.world_bushes = self.world_bushes.saturating_add_signed(-tile.population_change[1]);
        }
        self.count[old.kind.ring()] -= old.trees - old.surface_trees;
        self.count[2] -= old.surface_trees;
        let shrub_ring = if old.kind.undergrowth() { old.kind.ring() } else { 2 };
        self.bushes[shrub_ring] -= old.bushes;
        self.grass.remove(&key);
        for water in &old.waters {
            if let Some((_, count)) = self.waters.iter_mut().find(|(w, _)| Arc::ptr_eq(w, water)) {
                *count -= 1;
            }
        }
        self.waters.retain(|(_, count)| *count != 0);
        self.mesh_bytes -= old.mesh_bytes;
        self.instances -= old.count;
        self.triangles -= old.triangles;
        old
    }

    fn advance(&mut self, renderer: &mut Extractor3D, deadline: Instant) {
        for _ in 0..self.fading.len() {
            if Instant::now() >= deadline {
                break;
            }
            let Some(mut fade) = self.fading.pop_front() else {
                break;
            };

            fade.age += 1;
            if fade.age <= 0 {
                self.fading.push_back(fade);
                continue;
            }
            let age = fade.age as u32;
            for (key, generation) in &fade.incoming {
                if let Some(cell) = self.cells.get(key)
                    && cell.generation == *generation
                {
                    cell.fade(renderer, age, true);
                }
            }
            if fade.age >= 6 {
                for old in fade.outgoing {
                    Self::release(renderer, old);
                }
            } else {
                for old in &fade.outgoing {
                    old.fade(renderer, age, false);
                }
                self.fading.push_back(fade);
            }
        }
    }

    fn release(renderer: &mut Extractor3D, old: Loaded) {
        for mesh in old.meshes {
            renderer.meshes.release_streamed(mesh);
        }
        renderer.give_back(old.groups);
        for i in old.slots {
            renderer.write(i as usize, GpuInstance::zeroed());
            renderer.free.push(i);
        }
    }

    // Upload only one group at a time. Its predecessor survives until the last group is present.
    fn upload(&mut self, renderer: &mut Extractor3D, deadline: Instant) {
        self.upload_until(renderer, crate::render3d::trial::CASTER_FADE.on(), || Instant::now() < deadline);
    }

    fn upload_until(&mut self, renderer: &mut Extractor3D, stagger: bool, mut within_budget: impl FnMut() -> bool) {
        self.follow_runs(renderer);
        'upload: while within_budget() {
            if self.current.is_none() {
                if self.pending.is_empty() {
                    let Some(loader) = &mut self.loader else {
                        break;
                    };
                    let Some(batch) = loader.take() else {
                        break;
                    };
                    self.pending = batch.into();
                }
                let Some(change) = self.pending.pop_front() else {
                    break;
                };
                self.current = Some(Upload { change, staged: vec![], done: 0 });
            }
            let upload = self.current.as_mut().unwrap();
            if let Some((key, kind, cell)) = upload.change.add.last_mut() {
                let count = cell.instances.len();
                if upload.done == 0 {
                    let mut meshes = Vec::with_capacity(cell.meshes.len());
                    let first_mesh = count - cell.meshes.len();
                    for (offset, asset) in cell.meshes.iter().enumerate() {
                        let Some(handle) = renderer.meshes.streamed(asset.clone()) else {
                            for acquired in meshes {
                                renderer.meshes.release_streamed(acquired);
                            }
                            break 'upload;
                        };
                        cell.instances[first_mesh + offset].mesh = handle.0;
                        meshes.push(handle);
                    }
                    self.generation += 1;
                    upload.staged.push((
                        *key,
                        Loaded {
                            heights: std::mem::take(&mut cell.heights),
                            tile: cell.tile.take(),
                            models: std::mem::take(&mut cell.models),
                            outcrops: std::mem::take(&mut cell.outcrops),
                            meshes,
                            waters: std::mem::take(&mut cell.waters),
                            mesh_bytes: cell.meshes.iter().map(|m| m.page_data.len() * 4).sum(),
                            groups: vec![],
                            slots: vec![],
                            no_shadow: vec![],
                            kind: *kind,
                            trees: cell.trees,
                            surface_trees: cell.surface_trees,
                            bushes: cell.bushes,
                            count,
                            triangles: cell.triangles,
                            generation: self.generation,
                        },
                    ));
                }
                let entry = &mut upload.staged.last_mut().unwrap().1;
                let first = if count >= 32 {
                    let first = renderer.group();
                    entry.groups.push(first);
                    first as usize
                } else {
                    0
                };
                let stop = (upload.done + 64).min(count);
                for (offset, &gpu) in cell.instances[upload.done..stop].iter().enumerate() {
                    let slot = if count < 32 {
                        let at = renderer.vacant();
                        entry.slots.push(at as u32);
                        at
                    } else {
                        first + offset
                    };
                    // A partial upload must never expose a trunk before its ground, and hidden must stay (0, 0).
                    if gpu.flags & INSTANCE_NO_SHADOW != 0 {
                        entry.no_shadow.push(upload.done + offset);
                    }
                    renderer.write(
                        slot,
                        GpuInstance { flags: gpu.flags & !(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW), ..gpu },
                    );
                }
                upload.done = stop;
                if stop == count {
                    upload.change.add.pop();
                    upload.done = 0;
                }
                continue;
            }
            // A reversal while the new cell is still hidden must not
            // hand off from that invisible set. Keep the replacement
            // staged until its predecessor is fully visible.
            if stagger
                && !upload.change.remove.is_empty()
                && self.fading.iter().any(|f| f.incoming.iter().any(|(key, _)| upload.change.remove.contains(key)))
            {
                break;
            }
            let upload = self.current.take().unwrap();
            let blend = !upload.change.remove.is_empty() && upload.staged.len() <= 4 && upload.change.remove.len() <= 4;
            let age = if blend && stagger && !upload.staged.is_empty() {
                let nodes = upload.staged.iter().map(|(key, _)| key).chain(&upload.change.remove);
                first_age(*nodes.max_by_key(|key| key.level).unwrap())
            } else {
                1
            };
            let mut fade = Fade { incoming: vec![], outgoing: vec![], age };
            self.active.replace(
                &upload.change.remove,
                upload.staged.iter().filter_map(|(_, entry)| {
                    let tile = entry.tile.as_ref()?;
                    let owner = renderer.slots[self.templates[tile.template]].as_ref()?.component.owner;
                    Some((owner, tile.clone()))
                }),
            );
            for key in upload.change.remove {
                let old = self.remove(key);
                if blend {
                    if age > 0 {
                        old.fade(renderer, 1, false);
                    }
                    fade.outgoing.push(old);
                } else {
                    Self::release(renderer, old);
                }
            }
            for (key, mut entry) in upload.staged {
                // A split or a merge replaces the same rectangle. Do not expose
                // a new shadow until all the replacement meshes are in place.
                let heights = std::mem::take(&mut entry.heights);
                if key.level <= 6 && (!heights.is_empty() || self.sun_ground.is_some()) {
                    let step = CELL as usize / SUN_SPACING;
                    let origin = glam::IVec2::new(key.x, key.z) * step as i32;
                    let width = step << key.level;
                    if heights.is_empty() || heights.len() == width * width {
                        self.sun_ground.get_or_insert_with(Arc::default).write_surface(origin, width, &heights);
                    }
                }
                entry.follow_runs(renderer, &self.runs);
                if blend {
                    if age > 0 {
                        entry.fade(renderer, 1, true);
                    }
                    fade.incoming.push((key, entry.generation));
                }
                if !blend {
                    entry.fade(renderer, 6, true);
                }
                if let Some(tile) = &entry.tile
                    && tile.grass.is_some()
                {
                    self.earths.entry(tile.template).or_insert_with(|| Arc::new([]));
                    self.grass.insert(key, tile.clone());
                }
                for water in &entry.waters {
                    if let Some((_, count)) = self.waters.iter_mut().find(|(w, _)| Arc::ptr_eq(w, water)) {
                        *count += 1;
                    } else {
                        self.waters.push((water.clone(), 1));
                    }
                }
                self.mesh_bytes += entry.mesh_bytes;
                if let Some(tile) = &entry.tile {
                    self.world = self.world.saturating_add_signed(tile.population_change[0]);
                    self.world_bushes = self.world_bushes.saturating_add_signed(tile.population_change[1]);
                }
                self.count[entry.kind.ring()] += entry.trees - entry.surface_trees;
                self.count[2] += entry.surface_trees;
                let shrub_ring = if entry.kind.undergrowth() { entry.kind.ring() } else { 2 };
                self.bushes[shrub_ring] += entry.bushes;
                self.instances += entry.count;
                self.triangles += entry.triangles;
                self.integrated += 1;
                self.cells.insert(key, entry);
            }
            if blend {
                self.fading.push_back(fade);
            }
        }
    }

    #[cfg(test)]
    fn install(&mut self, renderer: &mut Extractor3D, key: Node, kind: Detail, cell: Cell) {
        let template = renderer.instances[self.templates[0]];
        let data = prepare(cell, &[(template, 100)]);
        self.pending.push_back(Change { remove: vec![], add: vec![(key, kind, data)] });
        self.upload(renderer, Instant::now() + Duration::from_secs(1));
    }
}

fn instance(template: GpuInstance, place: Placement) -> GpuInstance {
    let m = place.transform;
    let rows = m.matrix3.transpose();
    let t = m.translation;
    let world = [rows.x_axis.extend(t.x), rows.y_axis.extend(t.y), rows.z_axis.extend(t.z)].map(Into::into);
    let user = template.user | if (place.tint >> 24) < 255 && place.tint != 0 { BAKED_AO } else { 0 };
    let mut flags = template.flags;
    if flags & INSTANCE_SWAYS != 0 {
        // The template may stand kilometres away. Its wind phase and
        // orientation are those of the actual root after placement.
        flags &= !((63 << INSTANCE_PHASE_SHIFT) | (63 << INSTANCE_TURN_SHIFT));
        flags |= phase(t.into()) << INSTANCE_PHASE_SHIFT | turn(&m) << INSTANCE_TURN_SHIFT;
    }
    GpuInstance { world, prev_world: world, max_scale: largest_scale(&m) * template.max_scale, tint: place.tint, user, flags, ..template }
}

struct SurfaceSlot {
    mesh: Arc<NaniteMesh>,
    handle: MeshHandle,
    instance: usize,
    age: u32,
}

#[derive(Default)]
pub(super) struct Proxies {
    forest: stands::Forest,
    revision: u64,
    slots: HashMap<(Node, bool), SurfaceSlot>,
    material: Option<RunId>,
    changing: bool,
}

impl Proxies {
    pub fn is_changing(&self) -> bool {
        self.changing
    }
}

impl Extractor3D {
    fn sync_proxies(&mut self, world: &World, camera: Option<Camera>) {
        use crate::scene3d::streaming::authored::{Display, Runtime};
        let display = world.resources.get::<Display>();
        let revision = display.map_or(0, |d| d.revision);
        let mut proxies = std::mem::take(&mut self.proxies);
        let live = world.resources.contains::<Runtime>();
        let loading = live && self.is_loading_models();
        let moved = proxies.forest.sync(self, world, camera, loading);
        if revision == proxies.revision && !proxies.changing && !moved {
            self.proxies = proxies;
            return;
        }
        let mut changing = false;
        proxies.slots.retain(|key, slot| {
            let at = slot.instance;
            let wanted = display.and_then(|d| d.meshes.get(&key.0)).and_then(|pair| pair.get(key.1));
            let coverage = if key.1 { proxies.forest.coverage(key.0) } else { 0 };
            if coverage < 6 && wanted.is_some_and(|mesh| Arc::ptr_eq(mesh, &slot.mesh)) {
                if slot.age > 0 || coverage > 0 {
                    let mut instance = self.instances[at];
                    fade_instance(&mut instance, if coverage == 0 { 6 } else { coverage }, false);
                    self.write(at, instance);
                    slot.age = coverage;
                }
                return true;
            }
            // Attaching the entities starts their requests. Retain the surface
            // until their models arrive, then fade it as in a seeded cell.
            // Editor removals and direct replacements take effect immediately.
            if live && wanted.is_none() && slot.age < 6 {
                changing = true;
                if !loading || slot.age > 0 {
                    let mut instance = self.instances[at];
                    fade_instance(&mut instance, slot.age, false);
                    self.write(at, instance);
                    slot.age += 1;
                }
                return true;
            }
            self.meshes.release_streamed(slot.handle);
            self.write(at, GpuInstance::zeroed());
            self.free.push(at as u32);
            false
        });
        proxies.revision = revision;
        if let Some(display) = display {
            for (key, mesh) in display.meshes.iter().flat_map(|(&node, pair)| {
                [false, true].into_iter().filter_map(move |canopy| pair.get(canopy).map(|mesh| ((node, canopy), mesh)))
            }) {
                let coverage = if key.1 { proxies.forest.coverage(key.0) } else { 0 };
                if coverage >= 6 || proxies.slots.contains_key(&key) {
                    continue;
                }
                let Some(handle) = self.meshes.streamed(mesh.clone()) else {
                    changing = true;
                    break;
                };
                let run = *proxies.material.get_or_insert_with(|| self.materials.acquire(std::iter::once(GpuMaterial::default())));
                let template = GpuInstance {
                    mesh: handle.0,
                    material_base: self.materials.base(run),
                    user: if key.1 { CANOPY_SURFACE } else { 0 },
                    flags: INSTANCE_VISIBLE,
                    max_scale: 1.,
                    ..GpuInstance::zeroed()
                };
                let at = self.vacant();
                let tint = if key.1 { crate::scene3d::streaming::visibility::tint(u32::MAX, 0.) } else { u32::MAX };
                let mut placed = instance(template, Placement { template: 0, transform: Affine3::IDENTITY, tint });
                if coverage > 0 {
                    fade_instance(&mut placed, coverage, false);
                }
                self.write(at, placed);
                proxies.slots.insert(key, SurfaceSlot { mesh: mesh.clone(), handle, instance: at, age: coverage });
            }
        }
        if proxies.slots.is_empty() && let Some(run) = proxies.material.take() {
            self.materials.release(run);
        }
        proxies.changing = changing;
        self.proxies = proxies;
    }

    pub(super) fn stream_cells(
        &mut self,
        world: &World,
        own: Option<(EntityId, Camera)>,
        views: &[ViewRequest3D],
        look: Option<&Environment3D>,
    ) -> Option<(EntityId, Camera)> {
        self.sync_proxies(world, views.first().and_then(|v| v.camera).or(own.map(|(_, camera)| camera)));
        let Some(config) = world.resources.get::<Streaming3D>() else {
            if let Some(mut resident) = self.cells.take() {
                self.give_back(std::mem::take(&mut resident.litter.groups));
                let keys: Vec<_> = resident.cells.keys().copied().collect();
                for key in keys {
                    Resident::release(self, resident.remove(key));
                }
                if let Some(upload) = resident.current {
                    for (_, entry) in upload.staged {
                        Resident::release(self, entry);
                    }
                }
                for fade in resident.fading {
                    for old in fade.outgoing {
                        Resident::release(self, old);
                    }
                }
            }
            return own;
        };
        let camera = views.first().and_then(|v| v.camera).or(own.map(|(_, camera)| camera))?;
        let p = camera.position;
        let eye = Vec2::new(p.x, p.z);
        let start = Instant::now();
        let mut r = self.cells.take().unwrap_or_else(|| Box::new(Resident::new(config)));

        if r.templates.is_empty() {
            let mut slots = HashMap::new();
            for (i, slot) in self.slots.iter().enumerate() {
                if let Some(slot) = slot
                    && self.instances[i].flags & INSTANCE_VISIBLE != 0
                    && let Some(entity) = world.entity(slot.component.owner)
                {
                    slots.insert(entity.name.as_str(), i);
                }
            }
            if let Some(templates) = config.names.iter().map(|name| slots.get(name.as_str()).copied()).collect::<Option<Vec<_>>>() {
                let mut models: Vec<_> = templates
                    .iter()
                    .map(|&i| {
                        let triangles = self.slots[i]
                            .as_ref()
                            .and_then(|s| s.mesh)
                            .and_then(|m| self.meshes.get(m).1)
                            .map_or(0, |m| m.mesh.header().source_triangles);
                        (self.instances[i], triangles)
                    })
                    .collect();
                if crate::render3d::trial::BRICK_COUNTS.on() {
                    for (template, (model, _)) in models.iter().enumerate() {
                        eprintln!("Brick template {template} {}", model.mesh);
                    }
                }
                for &index in config.source.rock_templates() {
                    if let Some((template, _)) = models.get_mut(index) {
                        template.user |= COVER_STONE;
                    }
                }
                let cliffs = config.source.cliff_templates();
                r.has_outcrops = !cliffs.is_empty();
                for &index in &cliffs {
                    if let Some((template, _)) = models.get_mut(index) {
                        template.user |= OUTCROP;
                    }
                }
                r.crowns = crown_table(config, &models);
                r.loader =
                    Some(Loader::for_ground(config.source.clone(), config.active.clone(), move |cell| prepare(cell, &models)));
                r.templates = templates;
            }
        }
        if !r.templates.is_empty() {
            // The template owns the texture reference for every placement of the same mesh.
            for &at in &r.templates {
                if let Some(sight) = &mut self.sights[at] {
                    sight.low = p - Vec3::splat(10.0);
                    sight.high = p + Vec3::splat(10.0);
                }
            }
            let amount = views.first().map_or(1.0, |request| {
                quality_of(request, look).and_then(Quality3D::settings).map_or(request.settings.foliage, |s| s.foliage)
            });
            let mut vegetation = crate::render3d::vegetation::Vegetation::for_foliage(amount);
            if let (Some(view), Projection3D::Perspective { fov }) = (views.first(), camera.projection) {
                vegetation = vegetation.projected(view.extent[1], fov);
            }
            r.request(eye, vegetation);
            let changing = !r.fading.is_empty();
            let before = r.integrated;
            r.advance(self, start + Duration::from_micros(370));
            r.upload(self, start + Duration::from_micros(760));
            if r.has_outcrops {
                let active_eye = if r.missing(eye) == 0 { p } else { r.camera.map_or(p, |old| old.position) };
                r.expose(self, active_eye, amount, changing || before != r.integrated);
            }
            let (seed, pieces) = config.source.floor_pieces();
            if !pieces.is_empty() {
                let active_eye = if r.missing(eye) == 0 { p } else { r.camera.map_or(p, |old| old.position) };
                r.scatter_litter(self, active_eye, seed, pieces);
            }
            for (&template, earths) in &mut r.earths {
                let Some(slot) = &self.slots[r.templates[template]] else { continue };
                let layers = [0, 1, 2, 3].map(|part| self.earth(world, slot.component.owner, part));
                if earths.as_ref() != layers {
                    *earths = layers.into();
                }
            }
        }
        let missing = r.missing(eye);
        if missing == 0 {
            r.camera = Some(camera);
        }
        let us = start.elapsed().as_micros();
        if let Some(log) = &mut r.log {
            let table = &self.materials;
            let albedos = r
                .templates
                .iter()
                .filter_map(|&at| self.slots[at].as_ref().filter(|slot| slot.ground.is_some())?.materials)
                .flat_map(|run| (0..4).filter_map(move |part| table.earth(run, part)))
                .map(|id| table.materials[id as usize].base_color_map)
                .filter(|&handle| handle != 0)
                .collect::<std::collections::BTreeSet<_>>();
            let _ = writeln!(
                log,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                self.walks,
                p.x,
                p.y,
                p.z,
                r.world,
                r.count[0],
                r.count[1],
                r.count[2],
                r.cells.len(),
                r.instances,
                self.instances.len(),
                missing,
                us,
                r.triangles,
                r.fading.len(),
                r.world_bushes,
                r.bushes[0] + r.bushes[1],
                r.bushes[2],
                r.integrated,
                r.mesh_bytes,
                r.grass.len(),
                r.waters.len(),
                r.pending.len(),
                r.current.as_ref().map_or(0, |u| u.staged.len()),
                self.textures.loading(),
                u8::from(self.textures.is_busy()),
                self.textures.held(),
                albedos.len()
            );
        }
        let result = own.map(|(id, now)| (id, r.camera.unwrap_or(now)));
        self.cells = Some(r);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::streaming::CellSource;

    #[test]
    fn a_streamed_tree_turns_the_wind_into_its_own_axes() {
        let mut template = GpuInstance::zeroed();
        template.flags = INSTANCE_VISIBLE | INSTANCE_SWAYS | INSTANCE_SLOW | (63 << INSTANCE_PHASE_SHIFT) | (63 << INSTANCE_TURN_SHIFT);
        let mut transform = Affine3::IDENTITY;
        transform.translation = Vec3::new(-36.25, 20.0, 6.0);
        transform.matrix3 = glam::Mat3::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let tree = instance(template, Placement { template: 0, transform, tint: u32::MAX });
        assert_eq!((tree.flags >> INSTANCE_PHASE_SHIFT) & 63, phase([-36.25, 20.0, 6.0]));
        assert_eq!((tree.flags >> INSTANCE_TURN_SHIFT) & 63, 48);
        assert_ne!(tree.flags & INSTANCE_SLOW, 0);
    }

    struct Example;

    impl CellSource for Example {
        fn roots(&self) -> Vec<Node> {
            vec![]
        }
        fn count(&self) -> u64 {
            193
        }
        fn load(&self, _: Node, kind: Detail) -> Cell {
            let place = Placement { template: 0, transform: Affine3::IDENTITY, tint: u32::MAX };
            let count = if kind == Detail::Trees { 193 } else { 2 };
            Cell { plants: vec![place; count], trees: self.count(), ..Cell::default() }
        }
    }

    #[test]
    fn a_partial_upload_keeps_the_previous_cell_and_a_shared_river_is_drawn_once() {
        let config = Streaming3D { active: Default::default(), names: vec!["mesh".into()], source: Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let template = renderer.another();
        renderer.instances[template].flags = INSTANCE_VISIBLE;
        r.templates.push(template);
        let key = Node { x: -1, z: 0, level: 0 };
        r.install(&mut renderer, key, Detail::Canopy, Example.load(key, Detail::Canopy));
        let world = crate::scene3d::streaming::World::new(12, 4831);
        let river = Arc::new(Water::default());
        let tile = Arc::new(Tile::new(key, Detail::Trees, 0, &world));
        let mut cell = Cell { tile: Some(tile), waters: vec![river.clone()], ..Example.load(key, Detail::Trees) };
        cell.plants[1].template = 1;
        let mut cliff = renderer.instances[template];
        cliff.user |= OUTCROP;
        r.templates.push(template);
        let mut prepared = prepare(cell, &[(renderer.instances[template], 100), (cliff, 100)]);
        prepared.instances[0].user |= COVER_STONE;
        let pages = prepared.meshes[0].page_data.len() * 4;
        let groups = prepared.instances.len().div_ceil(64);
        r.pending.push_back(Change { remove: vec![key], add: vec![(key, Detail::Trees, prepared)] });
        let visible = |renderer: &Extractor3D| renderer.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0).count() - 1;
        for _ in 0..groups {
            let mut once = true;
            r.upload_until(&mut renderer, false, || std::mem::take(&mut once));
            assert_eq!(r.cells[&key].kind, Detail::Canopy);
            assert_eq!((visible(&renderer), r.grass().count(), r.waters().count(), r.mesh_bytes), (2, 0, 0, 0));
        }
        renderer.instances[template].material_base = 17;
        r.upload_until(&mut renderer, false, || true);
        let slot = r.cells[&key].slot(193);
        let level = |i: usize, renderer: &Extractor3D| (renderer.instances[i].user >> VEGETATION_SHIFT) & 3;
        assert_eq!(level(slot, &renderer), 0);
        assert_eq!(level(r.cells[&key].slot(1), &renderer), 0);
        assert_eq!(level(r.cells[&key].slot(0), &renderer), 1);
        assert_ne!(renderer.instances[r.cells[&key].slot(0)].user & OUTCROP, 0);
        assert_eq!(level(r.fading.front().unwrap().outgoing[0].slot(0), &renderer), 3);
        assert_eq!(renderer.instances[slot].material_base, 17);
        assert_ne!(renderer.instances[slot].user & STREAMED_TERRAIN, 0);
        renderer.instances[template].material_base = 51;
        r.follow_runs(&mut renderer);
        assert_eq!(renderer.instances[slot].material_base, 51);
        // Plants too, those of the cell that goes included.
        for slot in [r.cells[&key].slot(0), r.cells[&key].slot(1), r.fading.front().unwrap().outgoing[0].slot(0)] {
            assert_eq!(renderer.instances[slot].material_base, 51);
        }
        assert_eq!((visible(&renderer), r.grass().count(), r.waters().count(), r.mesh_bytes), (196, 1, 1, pages));
        for _ in 0..5 {
            r.advance(&mut renderer, Instant::now() + Duration::from_secs(1));
        }
        assert_eq!(visible(&renderer), 194);
        assert_eq!(level(r.cells[&key].slot(1), &renderer), 0);
        assert_ne!(renderer.instances[r.cells[&key].slot(1)].user & OUTCROP, 0);
        assert_eq!(level(r.cells[&key].slot(0), &renderer), 1);
        assert_ne!(renderer.instances[r.cells[&key].slot(0)].user & OUTCROP, 0);
        assert_ne!(renderer.instances[slot].user & STREAMED_TERRAIN, 0);
        let neighbour = Node { x: 0, ..key };
        r.install(&mut renderer, neighbour, Detail::Groups, Cell { waters: vec![river], ..Example.load(neighbour, Detail::Groups) });
        assert_eq!(r.waters().count(), 1);
        let old = r.remove(key);
        let handle = old.meshes[0];
        Resident::release(&mut renderer, old);
        assert_eq!((r.grass().count(), r.waters().count(), r.mesh_bytes), (0, 1, 0));
        Resident::release(&mut renderer, r.remove(neighbour));
        assert_eq!(r.waters().count(), 0);
        let tile = Arc::new(Tile::new(key, Detail::Groups, 0, &world));
        r.install(&mut renderer, key, Detail::Groups, Cell { tile: Some(tile), ..Cell::default() });
        assert_eq!(r.cells[&key].meshes[0], handle);
        assert_eq!(r.grass().count(), 1);
        r.last = Some(Vec2::splat(1024.0));
        assert_eq!(r.grass().count(), 0);
    }

    #[test]
    fn a_placed_plant_keeps_its_own_material_when_a_texture_arrives_late() {
        let config = Streaming3D { active: Default::default(), names: vec!["mesh".into()], source: Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let of = |red: f32| std::iter::once(GpuMaterial { base_color: [red, 0.0, 0.0, 1.0], ..Default::default() });
        let red_at = |renderer: &Extractor3D, at: usize| {
            let base = renderer.instances[at].material_base as usize;
            renderer.materials.materials[renderer.materials.instance_materials[base] as usize].base_color[0]
        };
        let template = renderer.another();
        let bare = renderer.materials.acquire(of(0.1));
        renderer.instances[template].flags = INSTANCE_VISIBLE;
        renderer.instances[template].material_base = renderer.materials.base(bare);
        r.templates.push(template);
        let [here, coming] = [0, 1].map(|x| Node { x, z: 0, level: 0 });
        r.install(&mut renderer, here, Detail::Trees, Example.load(here, Detail::Trees));
        let late = prepare(Example.load(coming, Detail::Trees), &[(renderer.instances[template], 100)]);

        // With its texture the fern has another run, and the bark of a trunk gets the place of the first.
        let dressed = renderer.materials.acquire(of(0.2));
        renderer.materials.release(bare);
        let bark = renderer.materials.acquire(of(0.9));
        assert_eq!(renderer.instances[template].material_base, renderer.materials.base(bark));
        renderer.instances[template].material_base = renderer.materials.base(dressed);
        r.pending.push_back(Change { remove: vec![], add: vec![(coming, Detail::Trees, late)] });
        r.upload_until(&mut renderer, false, || true);
        let slots: Vec<_> = [here, coming].iter().flat_map(|key| (0..193).map(|i| r.cells[key].slot(i))).collect();
        assert!(slots.iter().all(|&at| red_at(&renderer, at) == 0.2), "every fern is a fern");

        // While its model is read again there is nothing to follow.
        renderer.instances[template] = GpuInstance::zeroed();
        r.upload_until(&mut renderer, false, || true);
        assert!(slots.iter().all(|&at| red_at(&renderer, at) == 0.2), "it keeps what it had");
    }

    #[test]
    fn staggered_cells_start_hidden_and_exchange_all_parts_together() {
        let config = Streaming3D { active: Default::default(), names: vec!["mesh".into()], source: Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let template = renderer.another();
        renderer.instances[template].flags = INSTANCE_VISIBLE;
        r.templates.push(template);
        let mut offsets = [false; 6];
        for x in -24..24 {
            let key = Node { x, z: -7, level: 0 };
            let delay = (-first_age(key)) as usize;
            offsets[delay] = true;
            r.install(&mut renderer, key, Detail::Groups, Example.load(key, Detail::Groups));
            let old = r.cells[&key].slot(0);
            let incoming = prepare(Example.load(key, Detail::Trees), &[(renderer.instances[template], 100)]);
            r.pending.push_back(Change { remove: vec![key], add: vec![(key, Detail::Trees, incoming)] });
            r.upload_until(&mut renderer, true, || true);
            let first = r.cells[&key].slot(0);
            let last = r.cells[&key].slot(192);
            for _ in 0..=delay {
                assert_ne!(renderer.instances[old].flags & INSTANCE_VISIBLE, 0);
                assert_eq!(renderer.instances[first].flags & INSTANCE_VISIBLE, 0);
                assert_eq!(renderer.instances[last].flags & INSTANCE_VISIBLE, 0);
                r.advance(&mut renderer, Instant::now() + Duration::from_secs(1));
            }
            for age in 1..6 {
                for slot in [old, first, last] {
                    let instance = renderer.instances[slot];
                    assert_ne!(instance.flags & INSTANCE_VISIBLE, 0);
                    assert_eq!((instance.user >> 1) & 7, age);
                    assert_eq!(instance.user & 256 != 0, slot != old);
                }
                r.advance(&mut renderer, Instant::now() + Duration::from_secs(1));
            }
            assert!(r.fading.is_empty());
            assert_eq!(renderer.instances[old].flags & INSTANCE_VISIBLE, 0);
            assert_ne!(renderer.instances[first].flags & INSTANCE_VISIBLE, 0);
        }
        assert_eq!(offsets, [true; 6]);
    }

    #[test]
    fn crossing_an_edge_a_hundred_times_reuses_slots_after_fade() {
        let config = Streaming3D { active: Default::default(), names: vec!["mesh".into()], source: Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let template = renderer.another();
        renderer.instances[template].flags = INSTANCE_VISIBLE;
        r.templates.push(template);

        let key = Node { x: 0, z: 0, level: 0 };
        r.install(&mut renderer, key, Detail::Trees, Example.load(key, Detail::Trees));
        let mut baseline = None;
        for i in 0..=100 {
            let kind = if i % 2 == 0 { Detail::Canopy } else { Detail::Trees };
            let old = r.remove(key);
            r.install(&mut renderer, key, kind, Example.load(key, kind));
            r.fading.push_back(Fade { outgoing: vec![old], incoming: vec![(key, r.generation)], age: 0 });
            for _ in 0..6 {
                r.advance(&mut renderer, Instant::now() + Duration::from_secs(1));
            }
            assert!(r.fading.is_empty());
            assert_eq!(r.count.iter().sum::<u64>(), 193);
            assert_eq!(r.instances, renderer.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0).count() - 1);
            assert_eq!(r.triangles, r.instances as u64 * 100);
            if i % 2 == 0 {
                let usage = (renderer.instances.len(), renderer.instances.capacity(), renderer.free.len(), renderer.free_groups.len());
                assert_eq!(usage, *baseline.get_or_insert(usage));
            }
        }
    }

    #[test]
    fn hidden_staged_no_shadow_instances_stay_zero_until_revealed() {
        let config = Streaming3D { active: Default::default(), names: vec!["mesh".into()], source: Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let template = renderer.another();
        renderer.instances[template].flags = INSTANCE_VISIBLE | INSTANCE_NO_SHADOW;
        r.templates.push(template);

        let key = Node { x: 0, z: 0, level: 0 };
        let data = prepare(Example.load(key, Detail::Trees), &[(renderer.instances[template], 100)]);
        assert!(data.instances.len() > 64, "need more than one upload chunk");
        r.pending.push_back(Change { remove: vec![], add: vec![(key, Detail::Trees, data)] });
        // One pass takes one group of instances.
        let mut first = true;
        r.upload_until(&mut renderer, false, || std::mem::take(&mut first));
        assert!(r.current.is_some(), "expected partial upload");
        for (i, instance) in renderer.instances.iter().enumerate() {
            if i == template {
                continue;
            }
            assert_eq!(
                instance.flags & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW),
                0,
                "staged hidden instance {i} must not cast a shadow"
            );
            assert!(!instance_casts_shadow(instance.flags));
        }
        r.upload(&mut renderer, Instant::now() + Duration::from_secs(1));
        let entry = &r.cells[&key];
        for i in 0..entry.count {
            let flags = renderer.instances[entry.slot(i)].flags;
            assert_eq!(flags & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW), INSTANCE_VISIBLE | INSTANCE_NO_SHADOW);
            assert!(!instance_casts_shadow(flags));
        }
    }
}
