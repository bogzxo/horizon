//! The same cell cut for an authored scene, a player and an editor preview.
//! A section indexes complete entity trees. Only terrain may be divided,
//! at the boundaries of pieces shared by the mesher and physics.
use super::{CELL, Cell, CellSource, Detail, Loader, View};
use crate::assets2d::{ComponentSpec, EntitySpec, Registry, SceneAssets, SceneSpec, SpawnReport};
use crate::scene::{EntityId, Transform3D, World};
use crate::terrain::{Area, PIECE};
use glam::{Affine3, IVec2, Vec2, Vec3, Vec3Swizzles};
use horizon_hidl::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub use super::Node as Key;
pub use crate::assets2d::Loading;
pub use crate::hidl::uses::{ScriptUses, Spot};

mod branches;
mod models;
mod proxy;
mod runtime;
#[cfg(test)]
mod tests;
pub(crate) use proxy::Display;
pub(crate) use proxy::Stand;
pub use proxy::Surfaces;
mod profile;
pub(in crate::scene3d::streaming) use profile::read as crown;
pub use proxy::{
    Proxies, cook_cells, cook_cells_with_grids, cook_cells_with_models, cook_proxies,
    cook_with_heights, cook_with_models, height_grids, show_proxies, terrain_grid,
};
pub use runtime::{
    CellStatus, LoadId, Proxy, State, Stats, apply, cells, load_around, preparing, ready, show_sections,
    stats, update,
};
pub(crate) use runtime::visible_sections;
pub(crate) use runtime::{Folders, Runtime, Sections, VisibleSections, path_cells_cover, path_cells_version, provide, remaining, section, waiting_for_ground};

#[derive(Clone, Debug)]
pub enum Why {
    Set,
    RunsScript { component: String },
    Named { name: String, spot: Spot },
    Tag { tag: String, spot: Spot },
    Kind { kind: String, spot: Spot },
    Component { component: String },
    Field { entity: String, component: String },
    Contains { child: String },
    Within { parent: String },
    SmallScene,
    Still,
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub loading: Loading,
    pub why: Why,
    pub cell: Option<Key>,
}

#[derive(Clone, Debug)]
pub struct CellInfo {
    pub key: Key,
    pub min: Vec2,
    pub max: Vec2,
    pub count: usize,
    pub grid: u32,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub streamed: bool,
    pub distance: f32,
    pub cells: Vec<CellInfo>,
    keys: HashMap<Vec<usize>, Vec<Key>>,
    decisions: HashMap<Vec<usize>, Decision>,
    entries: BTreeMap<Key, Vec<Entry>>,
    bounds: Bounds,
    open: HashSet<usize>,
}

impl Plan {
    /// Whether what is below this root is in cells of its own, one entity at a time, while the root itself stays loaded.
    pub fn opens(&self, root: usize) -> bool {
        self.open.contains(&root)
    }

    pub fn keys(&self, path: &[usize]) -> &[Key] {
        if !self.decisions.contains_key(path) {
            return &[];
        }
        self.keys
            .get(path.get(..2).unwrap_or(path))
            .or_else(|| self.keys.get(&path[..1]))
            .map_or(&[], Vec::as_slice)
    }

    pub fn decision(&self, path: &[usize]) -> Option<&Decision> {
        self.decisions.get(path)
    }

    /// Terrain patches owned by a leaf, in the height grid of the named entity.
    pub fn sections(&self, path: &[usize], key: Key) -> impl Iterator<Item = Area> + '_ {
        let root = path.first().copied();
        let child = path.get(1).copied();
        let valid = path.len() <= 2;
        self.entries.get(&key).into_iter().flatten().filter_map(move |entry| {
            if valid && Some(entry.group.root) == root && entry.group.child == child {
                entry.section
            } else {
                None
            }
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Group {
    root: usize,
    child: Option<usize>,
}

impl Group {
    fn entity(self, scene: &SceneSpec) -> &EntitySpec {
        let root = &scene.entities[self.root];
        self.child.map_or(root, |i| &root.children[i])
    }

    fn parent(self, scene: &SceneSpec) -> Affine3 {
        self.child
            .map_or(Affine3::IDENTITY, |_| matrix(&scene.entities[self.root]))
    }

    fn path(self) -> Vec<usize> {
        std::iter::once(self.root).chain(self.child).collect()
    }
}

fn is_area(e: &EntitySpec) -> bool {
    e.components.iter().any(|c| c.type_name == "Area3D")
}

/// The roots whose children go into cells by themselves: an area, and a scattered group that could be unloaded itself. If a script
/// looks for the group, or something moves it, it stays together.
fn open(scene: &SceneSpec, uses: &ScriptUses, names: &HashMap<String, Why>) -> HashSet<usize> {
    let is_scattered = |e: &EntitySpec| e.components.iter().any(|c| c.type_name == "Scatter3D");
    let opens = |e: &EntitySpec| is_area(e) || is_scattered(e) && keep_alone(e, uses, names).is_none();
    scene.entities.iter().enumerate().filter(|(_, e)| opens(e)).map(|(root, _)| root).collect()
}

fn groups(scene: &SceneSpec, opens: impl Fn(usize) -> bool) -> impl Iterator<Item = Group> {
    scene.entities.iter().enumerate().flat_map(move |(root, e)| {
        let children = if opens(root) { e.children.len() } else { 0 };
        std::iter::once(Group { root, child: None }).chain((0..children).map(move |i| Group {
            root,
            child: Some(i),
        }))
    })
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    group: Group,
    section: Option<Area>,
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: Vec2,
    max: Vec2,
}

impl Bounds {
    fn point(p: Vec2) -> Self {
        Self { min: p, max: p }
    }

    fn include(&mut self, other: Bounds) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    fn transformed(m: Affine3, size: Vec3) -> Self {
        let r = (m.matrix3.x_axis.abs() * size.x.abs()
            + m.matrix3.y_axis.abs() * size.y.abs()
            + m.matrix3.z_axis.abs() * size.z.abs())
        .xz()
            * 0.5;
        let c = m.translation.xz();
        Self {
            min: c - r,
            max: c + r,
        }
    }

    fn key(&self) -> Key {
        // A large object has a single leaf owner too. Its full bounds
        // participate in distance and collision queries. Higher levels
        // identify only groups of complete siblings.
        let p = ((self.min + self.max) / (2.0 * CELL)).floor().as_ivec2();
        Key {
            x: p.x,
            z: p.y,
            level: 0,
        }
    }
}

fn field<'a>(c: &'a ComponentSpec, name: &str) -> Option<&'a Value> {
    c.properties
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

fn number(c: &ComponentSpec, name: &str, default: f32) -> f32 {
    match field(c, name) {
        Some(Value::Number(n) | Value::Measure(n, _)) if (*n as f32).is_finite() => *n as f32,
        _ => default,
    }
}

fn size(c: &ComponentSpec) -> Vec3 {
    if let Some(Value::Vector(v)) = field(c, "size") {
        match v.as_slice() {
            &[x, z] => return Vec3::new(x, 0., z),
            &[x, y, z] => return Vec3::new(x, y, z),
            _ => {}
        }
    }
    match c.type_name.as_str() {
        "OmniLight3D" | "SpotLight3D" | "ReflectionProbe3D" => {
            Vec3::splat(2.0 * number(c, "range", 10.0))
        }
        "Terrain3D" => Vec3::splat(20.0),
        "PlantField3D" => Vec3::splat(10.0),
        "FogVolume3D" => Vec3::new(10., 4., 10.),
        "AudioArea3D" => Vec3::splat(6.0),
        _ => Vec3::splat(2. * number(c, "radius", 0.5)),
    }
}

fn matrix(root: &EntitySpec) -> Affine3 {
    let Some(t) = &root.transform3d else {
        return Affine3::IDENTITY;
    };
    Affine3::from_scale_rotation_translation(
        t.scale.unwrap_or(Vec3::ONE),
        Transform3D::rotation_from_euler(t.rotation.unwrap_or(Vec3::ZERO)),
        t.position.unwrap_or(Vec3::ZERO),
    )
}

fn extent(entity: &EntitySpec, parent: Affine3) -> Bounds {
    let m = parent * matrix(entity);
    let mut b = Bounds::point(m.translation.xz());
    for c in &entity.components {
        let mut bounds = Bounds::transformed(m, size(c));
        if c.type_name == "AudioArea3D" {
            let fade = Vec2::splat(number(c, "fade", 1.0).max(0.0));
            bounds.min -= fade;
            bounds.max += fade;
        }
        b.include(bounds);
        if c.type_name == "Path3D"
            && let Some(Value::Array(points)) = field(c, "points")
        {
            let radius = number(c, "width", 4.0) * 0.5 * m.matrix3.x_axis.length();
            for point in points {
                if let Value::Vector(lanes) = point
                    && let &[x, y, z] = lanes.as_slice()
                {
                    let point = m.transform_point3(Vec3::new(x, y, z)).xz();
                    b.include(Bounds { min: point - radius, max: point + radius });
                }
            }
        }
    }
    for child in &entity.children {
        b.include(extent(child, m));
    }
    b
}

fn keep(e: &EntitySpec, uses: &ScriptUses, names: &HashMap<String, Why>) -> Option<Why> {
    keep_alone(e, uses, names).or_else(|| {
        let child = e.children.iter().find(|child| keep(child, uses, names).is_some())?;
        Some(Why::Contains {
            child: child.name.clone(),
        })
    })
}

/// The same without what is below it.
fn keep_alone(e: &EntitySpec, uses: &ScriptUses, names: &HashMap<String, Why>) -> Option<Why> {
    if e.loading == Loading::Always {
        return Some(Why::Set);
    }

    {
        if let Some(spot) = uses.entity(&e.name) {
            return Some(Why::Named {
                name: e.name.clone(),
                spot: spot.clone(),
            });
        }
        for tag in &e.tags {
            if let Some(spot) = uses.tag(tag) {
                return Some(Why::Tag {
                    tag: tag.clone(),
                    spot: spot.clone(),
                });
            }
        }
    }
    if let Some(why) = names.get(&e.name) {
        return Some(why.clone());
    }
    for c in &e.components {
        let name = &c.type_name;

        {
            if uses.is_script(name) {
                return Some(Why::RunsScript {
                    component: name.clone(),
                });
            }
            if let Some(spot) = uses.kind(name) {
                return Some(Why::Kind {
                    kind: name.clone(),
                    spot: spot.clone(),
                });
            }
        }
        // Unknown types can own state or name another entity. Only known
        // immutable components may leave the world during play.
        match name.as_str() {
            "Mesh3D" | "Material3D" | "PrototypeBlock3D" | "Collider3D" | "BlockCollider3D"
            | "OmniLight3D" | "SpotLight3D" | "ReflectionProbe3D" | "LightProbeVolume3D"
            | "PlantField3D" | "PlantKind3D" | "Terrain3D" | "TerrainLayer3D" | "TerrainEditLayer3D" | "Scatter3D" | "Streaming3D"
            | "FogVolume3D" | "Hair3D" | "Garment3D" => {}
            "AudioArea3D" if !e.nowhere => {}
            "AudioSource3D"
                if !e.nowhere && matches!(field(c, "spatialize"), Some(Value::Bool(true))) => {}
            "Water3D"
                if size(c).xz().abs().max_element() <= CELL
                    && !matches!(
                        field(c, "shape").and_then(Value::as_str),
                        Some("disc" | "Disc")
                    ) => {}
            _ => {
                return Some(Why::Component {
                    component: name.clone(),
                });
            }
        }
    }
    None
}

fn references(e: &EntitySpec, uses: &ScriptUses, names: &mut HashMap<String, Why>) {
    fn collect(v: &Value, names: &mut HashMap<String, Why>, owner: &Why) {
        match v {
            Value::String(s) => {
                names.entry(s.clone()).or_insert_with(|| owner.clone());
            }
            Value::Array(a) => a.iter().for_each(|v| collect(v, names, owner)),
            Value::Object(o) => o.iter().for_each(|(_, v)| collect(v, names, owner)),
            _ => {}
        }
    }
    for c in &e.components {
        if uses.is_script(&c.type_name) {
            for (_, v) in &c.properties {
                collect(
                    v,
                    names,
                    &Why::Field {
                        entity: e.name.clone(),
                        component: c.type_name.clone(),
                    },
                );
            }
        }
    }
    for child in &e.children {
        references(child, uses, names);
    }
}

fn record(plan: &mut Plan, path: &mut Vec<usize>, e: &EntitySpec, decision: Decision) {
    for (i, child) in e.children.iter().enumerate() {
        path.push(i);
        record(
            plan,
            path,
            child,
            Decision {
                why: Why::Within {
                    parent: e.name.clone(),
                },
                ..decision.clone()
            },
        );
        path.pop();
    }
    plan.decisions.insert(path.clone(), decision);
}

/// Partition only at whole terrain pieces. Their original local coordinates
/// keep a shared corner at the same height and UV on both sides.
fn sections(e: &EntitySpec) -> Option<(Area, f32)> {
    let t = e.components.iter().find(|c| c.type_name == "Terrain3D")?;
    if !e.children.is_empty()
        || e.components.iter().any(|c| {
            !matches!(
                c.type_name.as_str(),
                "Terrain3D" | "TerrainLayer3D" | "TerrainEditLayer3D" | "Streaming3D"
            )
        })
        || field(t, "heights")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    {
        return None;
    }
    let cell = crate::terrain::Heights::new(number(t, "cell", 0.5)).cell();
    Some((Area::of_size(size(t).xz().abs(), cell), cell))
}

pub fn plan(scene: &SceneSpec, uses: &ScriptUses) -> Plan {
    let mut out = Plan {
        keys: HashMap::new(),
        streamed: false,
        distance: 512.0,
        cells: vec![],
        decisions: HashMap::new(),
        entries: BTreeMap::new(),
        bounds: Bounds {
            min: Vec2::splat(f32::INFINITY),
            max: Vec2::splat(f32::NEG_INFINITY),
        },
        open: HashSet::new(),
    };
    let mut names = HashMap::new();
    for e in &scene.entities {
        references(e, uses, &mut names);
        for c in &e.components {
            if c.type_name == "Streaming3D" {
                let distance = number(c, "distance", 0.);
                if distance > 0. {
                    out.distance = distance.max(64.0);
                }
            }
        }
    }
    let bounds: Vec<_> = scene
        .entities
        .iter()
        .map(|e| extent(e, Affine3::IDENTITY))
        .collect();
    for b in &bounds {
        out.bounds.include(*b);
    }
    out.streamed = scene.is_3d() && (out.bounds.max - out.bounds.min).max_element() > 1024.0;
    out.open = open(scene, uses, &names);
    let opened = out.open.clone();
    let mut covered = BTreeMap::new();
    for group in groups(scene, |root| opened.contains(&root)) {
        let e = group.entity(scene);
        let mut path = group.path();
        let parent = group.parent(scene);
        if group.child.is_none() && opened.contains(&group.root) {
            out.decisions.insert(
                path,
                Decision {
                    loading: Loading::Always,
                    why: if out.streamed {
                        Why::Component {
                            component: if is_area(e) { "Area3D" } else { "Scatter3D" }.into(),
                        }
                    } else {
                        Why::SmallScene
                    },
                    cell: None,
                },
            );
            continue;
        }
        let b = if group.child.is_none() {
            bounds[group.root]
        } else {
            extent(e, parent)
        };
        let why = if out.streamed {
            keep(e, uses, &names)
        } else {
            Some(Why::SmallScene)
        };
        let mut decision = Decision {
            loading: Loading::Always,
            why: why.clone().unwrap_or(Why::Still),
            cell: None,
        };
        if why.is_none() {
            decision.loading = Loading::Near;
            if e.loading == Loading::Near {
                decision.why = Why::Set;
            }
            let keys = out.keys.entry(path.clone()).or_default();
            let mut insert = |key: Key, bounds: Bounds, section| {
                covered
                    .entry(key)
                    .or_insert_with(|| Bounds {
                        min: key.min(),
                        max: key.min() + key.size(),
                    })
                    .include(bounds);
                out.entries
                    .entry(key)
                    .or_default()
                    .push(Entry { group, section });
                if keys.last() != Some(&key) {
                    keys.push(key);
                }
                decision.cell.get_or_insert(key);
            };
            if let Some((area, cell)) = sections(e) {
                let m = parent * matrix(e);
                // Group in local space first so a rotated patch cannot own the
                // same triangle as another patch with an overlapping world AABB.
                let width = Bounds::transformed(m, Vec3::new(1., 0., 1.));
                let metres = (width.max - width.min).max_element() * cell * PIECE as f32;
                let side = ((CELL / metres).floor() as i32).clamp(1, 1024) * PIECE;
                let mut parts = BTreeMap::<Key, Vec<(Area, Bounds)>>::new();
                for square in Area::new(area.min, area.max - 1).squares(side) {
                    let patch = Area::new(square * side, square * side + side + 1).overlap(&area);
                    let centre = (patch.min + patch.max - 1).as_vec2() * (cell * 0.5);
                    let local_size = (patch.size() - 1).as_vec2() * cell;
                    let mut local = m;
                    local.translation = m.transform_point3(Vec3::new(centre.x, 0., centre.y));
                    let bb = Bounds::transformed(local, Vec3::new(local_size.x, 0., local_size.y));
                    parts.entry(bb.key()).or_default().push((patch, bb));
                }
                for (key, patches) in parts {
                    for (patch, bb) in patches {
                        insert(key, bb, Some(patch));
                    }
                }
            } else {
                insert(b.key(), b, None);
            }
        }
        record(&mut out, &mut path, e, decision);
    }
    out.cells = covered
        .into_iter()
        .map(|(key, b)| CellInfo {
            key,
            min: b.min,
            max: b.max,
            grid: key.size() as u32,
            count: out.entries[&key]
                .iter()
                .map(|item| item.group.entity(scene).count())
                .sum(),
        })
        .collect();
    out
}
