//! Path components as transient mesh sections, shared by playback, the viewport and publishing.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use glam::{Quat, Vec2, Vec3, Vec3Swizzles};
use horizon_paths::{
    FrameMode, Frames, JunctionShape, PathError, RoadEdge, SECTION_LENGTH, SURFACE_RISE,
    TRIANGLE_LIMIT, Tube, edge_at,
};

use crate::assets3d::{AssetPath, MadeMesh};
use crate::nature::{Cut, Line, Path3D, PathCorners3D, River3D, Water3D, Waters};
use crate::scene::{Entity, EntityId, SeenChanges, World};

use super::path_meshes::beside_cuts;
use super::roads::{Grader, LaidRoads, laid_roads, road_network};
use super::sections::{MadeSection, SectionFamily, show_sections};
use super::terrain::Grounds;
use super::{PathMesh3D, PathMeshFit3D, Road3D, TerrainHeights3D, Tube3D};

mod curbs;

const MAX_SECTIONS: usize = 4096;
const MAX_SAG_CUTS: usize = 4096;
const SHALLOW: &str = "A crossing angle below 20 degrees leaves the roads separate";

#[derive(Default)]
pub(crate) struct PathGeometry {
    seen: SeenChanges,
    paths: BTreeSet<EntityId>,
    watched: HashSet<usize>,
    heights: u64,
    junctions: Junctions,
    sections: BTreeMap<EntityId, Vec<MadeSection>>,
    roads: BTreeMap<EntityId, RoadBuild>,
    version: u64,
    visible: (u64, Option<u64>),
}

#[derive(Default)]
pub(crate) struct PathCells {
    areas: Option<Vec<[Vec2; 2]>>,
    version: u64,
}

/// Limit generated sections to the cells currently represented by an editor viewport.
pub fn limit_path_sections(world: &mut World, mut areas: Option<Vec<[Vec2; 2]>>) {
    let state = world.resources.get_or_default::<PathCells>();
    if let Some(areas) = &mut areas {
        areas.sort_by(|a, b| a[0].x.total_cmp(&b[0].x).then(a[0].y.total_cmp(&b[0].y)));
    }
    if state.areas != areas {
        state.areas = areas;
        state.version += 1;
    }
}

impl PathGeometry {
    fn changed(&mut self, world: &World) -> bool {
        let version = world
            .resources
            .get::<TerrainHeights3D>()
            .map_or(0, TerrainHeights3D::version);
        let changes = world.changes_since(&mut self.seen);
        let mut changed = std::mem::replace(&mut self.heights, version) != version;
        if let Some(changes) = changes {
            for slot in changes {
                changed |= self.watched.contains(&slot);
                if let Some((id, entity)) = world.entity_in(slot) {
                    changed |= makes_sections(entity) && self.paths.insert(id);
                    changed |= !self.paths.is_empty() && has_water(entity);
                }
            }
        } else {
            self.paths.extend(
                world
                    .iter()
                    .filter(|(_, entity)| makes_sections(entity))
                    .map(|(id, _)| id),
            );
            changed = true;
        }
        changed
    }
}

fn makes_sections(entity: &Entity) -> bool {
    entity
        .components::<Road3D>()
        .any(|road| !road.surface.is_empty())
        || entity.components::<Tube3D>().next().is_some()
        || entity.components::<PathMesh3D>().any(is_bent)
}

fn is_bent(mesh: &PathMesh3D) -> bool {
    mesh.fit == PathMeshFit3D::Bend && !mesh.model.is_empty()
}

pub fn has_path_geometry(world: &World) -> bool {
    world.resources.get::<PathGeometry>().map_or_else(
        || world.iter().any(|(_, entity)| makes_sections(entity)),
        |geometry| !geometry.paths.is_empty(),
    )
}

pub fn road_junctions(world: &World, id: EntityId) -> &[EntityId] {
    world
        .resources
        .get::<PathGeometry>()
        .and_then(|state| state.junctions.joined.get(&id))
        .map_or(&[], Vec::as_slice)
}

/// Problems that stopped or limited the geometry of this path.
pub fn path_issues(world: &World, id: EntityId) -> &[String] {
    world
        .resources
        .get::<PathGeometry>()
        .and_then(|state| state.junctions.faults.get(&id))
        .map_or(&[], Vec::as_slice)
}

fn has_water(entity: &Entity) -> bool {
    entity.components::<Water3D>().next().is_some()
        || entity.components::<River3D>().next().is_some()
}

/// Refresh generated sections after authoring changes or when terrain heights arrive.
pub fn show_path_geometry(world: &mut World) -> bool {
    let mut state = std::mem::take(world.resources.get_or_default::<PathGeometry>());
    let mut changed = false;
    let revisions = (
        world
            .resources
            .get::<PathCells>()
            .map_or(0, |cells| cells.version),
        native_path_cells(world),
    );
    let visibility = std::mem::replace(&mut state.visible, revisions) != revisions;
    let geometry = state.changed(world) && !state.paths.is_empty();
    if geometry {
        let sculpted = Grounds::sculpted(world);
        let ground = Grounds::of(world);
        let mut waters = Waters::default();
        let water: Vec<_> = world
            .iter()
            .filter(|(id, entity)| world.hierarchy_enabled(*id) && has_water(entity))
            .map(|(id, _)| id)
            .collect();
        waters.settle(world, &water, None);
        let (roads, mut junctions) = plan_roads(world, &state.paths, &sculpted, &waters);
        state.sections = state
            .paths
            .iter()
            .map(|&id| {
                (
                    id,
                    sections_for(world, id, roads.get(&id), &ground, &mut junctions),
                )
            })
            .collect();
        for (&id, faults) in &junctions.faults {
            let previous = state.junctions.faults.get(&id);
            if let Some(entity) = world.entity(id) {
                for fault in faults
                    .iter()
                    .filter(|fault| previous.is_none_or(|old| !old.contains(fault)))
                {
                    crate::core::log_warning!("{}: {fault}.", entity.name);
                }
            }
        }
        state.junctions = junctions;
        let ancestors =
            |id: EntityId| std::iter::successors(Some(id), |id| world.parent_of(*id).flatten());
        state.roads = roads;
        state.version += 1;
        state.watched.clear();
        state.watched.extend(
            state
                .paths
                .iter()
                .copied()
                .chain(water)
                .flat_map(ancestors)
                .map(EntityId::index),
        );
    }
    if geometry || visibility {
        for (&id, sections) in &state.sections {
            let visible: Vec<_> = sections
                .iter()
                .enumerate()
                .filter(|(_, part)| section_visible(world, part))
                .collect();
            changed |= show_sections(world, id, SectionFamily::Path, visible);
        }
        state
            .paths
            .retain(|id| world.entity(*id).is_some_and(makes_sections));
        state.sections.retain(|id, _| state.paths.contains(id));
    }
    world.resources.insert(state);
    changed
}

#[cfg(not(target_arch = "wasm32"))]
fn native_path_cells(world: &World) -> Option<u64> {
    crate::scene3d::streaming::authored::path_cells_version(world)
}

#[cfg(target_arch = "wasm32")]
fn native_path_cells(_: &World) -> Option<u64> {
    None
}

fn section_visible(world: &World, section: &MadeSection) -> bool {
    let bounds = || {
        let mut low = Vec2::splat(f32::INFINITY);
        let mut high = Vec2::splat(f32::NEG_INFINITY);
        let mut include = |point: Vec3, radius: f32| {
            let point = (point + section.anchor).xz();
            low = low.min(point - radius);
            high = high.max(point + radius);
        };
        match &section.recipe {
            MadeMesh::Road { edges, .. } => edges.iter().for_each(|edge| {
                include(edge.left, 0.0);
                include(edge.right, 0.0);
            }),
            MadeMesh::Tube { frames, tube } => frames
                .iter()
                .for_each(|frame| include(frame.center, tube.radius)),
            MadeMesh::Bent { frames, .. } => {
                frames.iter().for_each(|frame| include(frame.center, 0.0))
            }
            MadeMesh::Junction { shapes, .. } => shapes
                .iter()
                .flat_map(|shape| &shape.contours)
                .flatten()
                .for_each(|&point| include(point, 0.0)),
            _ => unreachable!("Only path geometry is stored here"),
        }
        [low, high]
    };
    if let Some(areas) = world
        .resources
        .get::<PathCells>()
        .and_then(|cells| cells.areas.as_ref())
    {
        let [low, high] = bounds();
        return areas
            .iter()
            .any(|[min, max]| min.cmple(high).all() && low.cmple(*max).all());
    }
    #[cfg(not(target_arch = "wasm32"))]
    if native_path_cells(world).is_some() {
        return crate::scene3d::streaming::authored::path_cells_cover(world, bounds());
    }
    true
}

struct RoadBuild {
    road: Road3D,
    cuts: Vec<Cut>,
    edges: Vec<RoadEdge>,
    mouths: Vec<Range<f32>>,
    patches: Vec<Vec<JunctionShape>>,
    curbs: Vec<curbs::Run>,
}

#[derive(Default)]
struct Junctions {
    joined: BTreeMap<EntityId, Vec<EntityId>>,
    faults: BTreeMap<EntityId, Vec<String>>,
}

impl Junctions {
    fn fault(&mut self, id: EntityId, fault: String) {
        let faults = self.faults.entry(id).or_default();
        if !faults.contains(&fault) {
            faults.push(fault);
        }
    }
}

fn plan_roads(
    world: &World,
    paths: &BTreeSet<EntityId>,
    sculpted: &Grounds,
    waters: &Waters,
) -> (BTreeMap<EntityId, RoadBuild>, Junctions) {
    let graders: Vec<_> = paths
        .iter()
        .filter_map(|&id| {
            let entity = world.entity(id).filter(|_| world.hierarchy_enabled(id))?;
            let road = entity.enabled_components::<Road3D>().next()?;
            let line = Path3D::line(world, id)?;
            Some((id, Grader::new(line, road.clone(), waters)))
        })
        .collect();
    let all: Vec<_> = graders.iter().map(|(_, grade)| grade).collect();
    let network = road_network(&all);
    let LaidRoads {
        profiles,
        edges,
        junctions,
        warnings,
        shallow,
    } = laid_roads(&all, &network, |at| sculpted.height_at(at), true);
    let mut plans: Vec<_> = graders
        .iter()
        .zip(profiles)
        .map(|((_, grade), (cuts, _))| RoadBuild {
            road: grade.road.clone(),
            cuts,
            edges: Vec::new(),
            mouths: Vec::new(),
            patches: Vec::new(),
            curbs: Vec::new(),
        })
        .collect();
    let curb_meshes: Vec<Vec<_>> = graders
        .iter()
        .map(|(id, _)| {
            world
                .entity(*id)
                .unwrap()
                .enabled_components::<PathMesh3D>()
                .filter(|mesh| !mesh.model.is_empty() && !mesh.sides().contains(&0.0))
                .filter(|mesh| mesh.edge_distance.is_finite() && mesh.ground_offset.is_finite())
                .collect()
        })
        .collect();
    let has_curbs = curb_meshes.iter().any(|meshes| !meshes.is_empty());
    let mut links = Junctions::default();
    for (road, warning) in warnings {
        links.fault(graders[road].0, warning);
    }
    for road in shallow {
        links.fault(graders[road].0, SHALLOW.into());
    }
    for junction in junctions {
        let roads: BTreeSet<_> = junction.ranges.iter().map(|(road, _)| *road).collect();
        let Some(shapes) = junction.shapes(&edges) else {
            for road in roads {
                links.fault(
                    graders[road].0,
                    "The junction outline could not be joined".into(),
                );
            }
            continue;
        };
        if has_curbs {
            curbs::route(&junction, &edges, &shapes, &curb_meshes, &mut plans);
        }
        plans[junction.winner].patches.push(shapes);
        for (road, range) in junction.ranges {
            plans[road].mouths.push(range);
        }
        for &road in &roads {
            let id = graders[road].0;
            let neighbours = links.joined.entry(id).or_default();
            neighbours.extend(
                roads
                    .iter()
                    .filter(|&&other| other != road)
                    .map(|&other| graders[other].0),
            );
            neighbours.sort_unstable();
            neighbours.dedup();
        }
    }
    let plans = graders
        .into_iter()
        .zip(plans.into_iter().zip(edges))
        .map(|((id, _), (mut plan, edges))| {
            plan.edges = edges;
            plan.mouths
                .sort_by(|left, right| left.start.total_cmp(&right.start));
            (id, plan)
        })
        .collect();
    (plans, links)
}

fn sections_for(
    world: &World,
    id: EntityId,
    road: Option<&RoadBuild>,
    ground: &Grounds,
    issues: &mut Junctions,
) -> Vec<MadeSection> {
    let Some(entity) = world.entity(id).filter(|_| world.hierarchy_enabled(id)) else {
        return Vec::new();
    };
    let Some(line) = Path3D::line(world, id) else {
        issues.fault(id, "The path needs at least two distinct points".into());
        return Vec::new();
    };
    if let Err(why) = check_sections(line.length()) {
        issues.fault(id, why.to_string());
        return Vec::new();
    }
    let mut sections = Vec::new();
    if let Some(road) = road.filter(|road| !road.edges.is_empty()) {
        match check_sections(road.edges.last().unwrap().distance) {
            Ok(()) => sections.extend(road_sections(road)),
            Err(why) => issues.fault(id, format!("Road surface: {why}")),
        }
        sections.extend(junction_sections(road));
    }
    let corners = entity
        .enabled_components::<Path3D>()
        .next()
        .unwrap()
        .corners;
    let mut limit = TRIANGLE_LIMIT.saturating_sub(triangles(&sections));
    for tube in entity.enabled_components::<Tube3D>() {
        match tube_sections(tube, &line, corners, ground) {
            Ok(made) if triangles(&made) <= limit => {
                limit -= triangles(&made);
                sections.extend(made);
            }
            Ok(_) => issues.fault(id, format!("Tube: {}", PathError::TriangleLimit)),
            Err(why) => issues.fault(id, format!("Tube: {why}")),
        }
    }
    let mut bent = Vec::new();
    for mesh in entity
        .enabled_components::<PathMesh3D>()
        .filter(|mesh| is_bent(mesh))
    {
        match bent_sections(mesh, &line, road, ground) {
            Ok(made) => bent.extend(made),
            Err(why) => issues.fault(
                id,
                format!(
                    "Bend of {}: {why}. Use Repeat to lay it without bending",
                    mesh.model.as_str()
                ),
            ),
        }
    }
    let budget = limit / bent.len().max(1);
    for section in &mut bent {
        if let MadeMesh::Bent {
            triangle_budget, ..
        } = &mut section.recipe
        {
            *triangle_budget = budget;
        }
    }
    sections.extend(bent);
    sections
}

fn triangles(sections: &[MadeSection]) -> usize {
    sections.iter().map(|section| match &section.recipe {
        MadeMesh::Road { edges, .. } => (edges.len() - 1) * 6,
        MadeMesh::Tube { frames, tube } => {
            ((frames.len() - 1) * 2 + tube.caps.into_iter().filter(|cap| *cap).count())
                * tube.sides as usize
        }
        MadeMesh::Junction { shapes, .. } => shapes.iter().flat_map(|shape| &shape.contours)
            .map(|contour| contour.len() * 3).sum(),
        _ => 0,
    }).sum()
}

fn check_sections(length: f32) -> Result<(), PathError> {
    if !length.is_finite() || length <= 0.0 {
        return Err(PathError::InvalidPath);
    }
    if (length / SECTION_LENGTH).ceil() > MAX_SECTIONS as f32 {
        return Err(PathError::SectionLimit(MAX_SECTIONS));
    }
    Ok(())
}

fn intervals(length: f32) -> impl Iterator<Item = Range<f32>> {
    let count = (length / SECTION_LENGTH).ceil() as usize;
    let count = if count <= MAX_SECTIONS { count } else { 0 };
    (0..count).map(move |index| {
        index as f32 * SECTION_LENGTH..((index + 1) as f32 * SECTION_LENGTH).min(length)
    })
}

fn material(path: &AssetPath) -> Vec<(String, AssetPath)> {
    if path.is_empty() {
        Vec::new()
    } else {
        vec![("Surface".into(), path.clone())]
    }
}

fn road_intervals(length: f32, mouths: &[Range<f32>]) -> impl Iterator<Item = Range<f32>> + '_ {
    std::iter::once(0.0)
        .chain(mouths.iter().map(|mouth| mouth.end))
        .zip(
            mouths
                .iter()
                .map(|mouth| mouth.start)
                .chain(std::iter::once(length)),
        )
        .filter(|(start, end)| start < end)
        .map(|(start, end)| start..end)
}

fn slice_road(edges: &[RoadEdge], interval: Range<f32>) -> impl Iterator<Item = RoadEdge> + '_ {
    let first = edges.partition_point(|edge| edge.distance <= interval.start);
    let last = edges.partition_point(|edge| edge.distance < interval.end);
    std::iter::once(edge_at(edges, interval.start))
        .chain(edges[first..last].iter().copied())
        .chain(std::iter::once(edge_at(edges, interval.end)))
}

fn road_sections(road: &RoadBuild) -> Vec<MadeSection> {
    let length = road.edges.last().unwrap().distance;
    road_intervals(length, &road.mouths)
        .flat_map(|keep| {
            intervals(keep.end).filter_map(move |part| {
                (part.end > keep.start).then_some(part.start.max(keep.start)..part.end)
            })
        })
        .map(|interval| {
            let mut edges = slice_road(&road.edges, interval).peekable();
            let from = *edges.peek().unwrap();
            let anchor = (from.left + from.right) * 0.5;
            let edges = edges
                .map(|edge| RoadEdge {
                    left: edge.left - anchor,
                    right: edge.right - anchor,
                    ..edge
                })
                .collect();
            MadeSection {
                anchor,
                recipe: MadeMesh::Road {
                    edges,
                    surface_length: road.road.surface_length,
                },
                materials: material(&road.road.surface),
                collision: true,
            }
        })
        .collect()
}

fn junction_sections(road: &RoadBuild) -> impl Iterator<Item = MadeSection> + '_ {
    let surface = if road.road.junction_surface.is_empty() {
        &road.road.surface
    } else {
        &road.road.junction_surface
    };
    road.patches.iter().filter_map(move |shapes| {
        let anchor = *shapes.first()?.contours.first()?.first()?;
        let mut shapes = shapes.clone();
        for shape in &mut shapes {
            for point in shape
                .contours
                .iter_mut()
                .flatten()
                .chain(shape.openings.iter_mut().flatten())
            {
                *point -= anchor;
            }
        }
        Some(MadeSection {
            anchor,
            recipe: MadeMesh::Junction {
                shapes,
                surface_length: road.road.surface_length,
            },
            materials: material(surface),
            collision: true,
        })
    })
}

fn bent_sections(
    mesh: &PathMesh3D,
    line: &Line,
    road: Option<&RoadBuild>,
    ground: &Grounds,
) -> Result<Vec<MadeSection>, PathError> {
    if !mesh.edge_distance.is_finite() || !mesh.ground_offset.is_finite() {
        return Err(PathError::InvalidPath);
    }
    let mut sections = Vec::new();
    for &side in mesh.sides() {
        let mut spans = if let Some(road) = road.filter(|road| !road.mouths.is_empty()) {
            road_mesh_spans(road, mesh, side)
        } else {
            let mut points = beside_cuts(
                road.map_or_else(|| line.cuts(), |road| road.cuts.as_slice()),
                side,
                mesh.edge_distance,
            );
            for point in &mut points {
                let y = match road {
                    Some(road) if !road.road.surface.is_empty() => point.y + SURFACE_RISE,
                    Some(_) => point.y,
                    None => ground.height_at(*point).unwrap_or(point.y),
                };
                point.y = y + mesh.ground_offset;
            }
            vec![points]
        };
        for span in &mut spans {
            if side < 0.0 {
                span.reverse();
            }
        }
        for span in spans {
            bend_span(mesh, &span, &mut sections)?;
        }
    }
    Ok(sections)
}

pub(super) fn geometry_version(world: &World) -> u64 {
    world
        .resources
        .get::<PathGeometry>()
        .map_or(0, |state| state.version)
}

pub(super) fn repeat_spans(
    world: &World,
    id: EntityId,
    mesh: &PathMesh3D,
) -> Option<Vec<(f32, Vec<Vec3>)>> {
    let road = world.resources.get::<PathGeometry>()?.roads.get(&id)?;
    if road.mouths.is_empty() {
        return None;
    }
    Some(
        mesh.sides()
            .iter()
            .flat_map(|&side| {
                road_mesh_spans(road, mesh, side)
                    .into_iter()
                    .map(move |span| (side, span))
            })
            .collect(),
    )
}

fn road_mesh_spans(road: &RoadBuild, mesh: &PathMesh3D, side: f32) -> Vec<Vec<Vec3>> {
    let length = road.edges.last().unwrap().distance;
    let mut spans: Vec<_> = road_intervals(length, &road.mouths)
        .map(|interval| {
            slice_road(&road.edges, interval)
                .map(|edge| {
                    let across = (edge.right - edge.left).normalize_or_zero() * mesh.edge_distance;
                    let middle = (edge.right + edge.left) * 0.5;
                    let at = if side < 0.0 {
                        edge.left - across
                    } else if side > 0.0 {
                        edge.right + across
                    } else {
                        middle
                    };
                    at + Vec3::Y * mesh.ground_offset
                })
                .collect::<Vec<_>>()
        })
        .collect();
    spans.extend(
        road.curbs
            .iter()
            .filter(|run| run.side == side && run.mesh == *mesh)
            .map(|run| run.points.clone()),
    );
    spans
}

fn bend_span(
    mesh: &PathMesh3D,
    points: &[Vec3],
    sections: &mut Vec<MadeSection>,
) -> Result<(), PathError> {
    let mode = if mesh.follow_slope {
        FrameMode::Level
    } else {
        FrameMode::Upright
    };
    let frames = Frames::new(points, mode)?;
    let length = frames.length();
    check_sections(length)?;
    for interval in intervals(length) {
        let mut frames = frames.section(interval.start, interval.end)?;
        let anchor = frames[0].center;
        for frame in &mut frames {
            frame.center -= anchor;
        }
        sections.push(MadeSection {
            anchor,
            recipe: MadeMesh::Bent {
                model: mesh.model.clone(),
                frames,
                length,
                triangle_budget: 0,
            },
            materials: Vec::new(),
            collision: mesh.collision,
        });
    }
    Ok(())
}

fn tube_sections(
    tube: &Tube3D,
    line: &Line,
    corners: PathCorners3D,
    ground: &Grounds,
) -> Result<Vec<MadeSection>, PathError> {
    if !(tube.radius > 0.0
        && tube.radius.is_finite()
        && tube.spacing.is_finite()
        && tube.height.is_finite()
        && tube.sag.is_finite()
        && tube.bend_radius.is_finite())
    {
        return Err(PathError::InvalidTube);
    }
    let height = |cut: &Cut| {
        let y = if tube.follows_terrain {
            ground.height_at(cut.at).unwrap_or(cut.at.y)
        } else {
            cut.at.y
        };
        cut.at.with_y(y + tube.height)
    };
    let (points, closed) = tube_centers(tube, line, corners, height);
    let center = Frames::new(&points, FrameMode::Transport)?;
    let center = center.stations();
    let sides = tube.sides.clamp(3, 32);
    let count = tube.count.clamp(1, 32);
    let mut sections = Vec::new();
    let mut triangles = 0;
    for index in 0..count {
        let offset = (index as f32 - (count - 1) as f32 * 0.5) * tube.spacing;
        let points: Vec<_> = center
            .iter()
            .map(|frame| {
                let right = frame
                    .tangent
                    .cross(Vec3::Y)
                    .try_normalize()
                    .unwrap_or(frame.right);
                frame.center + right * offset
            })
            .collect();
        let frames = Frames::new(&points, FrameMode::Transport)?;
        let length = frames.length();
        check_sections(length)?;
        for interval in intervals(length) {
            let mut frames = frames.section(interval.start, interval.end)?;
            let anchor = frames[0].center;
            let caps = [
                !closed && interval.start == 0.0,
                !closed && interval.end == length,
            ];
            triangles += ((frames.len() - 1) * 2 + caps.into_iter().filter(|cap| *cap).count())
                * sides as usize;
            if triangles > TRIANGLE_LIMIT {
                return Err(PathError::TriangleLimit);
            }
            for frame in &mut frames {
                frame.center -= anchor;
            }
            sections.push(MadeSection {
                anchor,
                recipe: MadeMesh::Tube {
                    frames,
                    tube: Tube {
                        radius: tube.radius,
                        sides,
                        caps,
                    },
                },
                materials: material(&tube.material),
                collision: tube.collision,
            });
        }
    }
    Ok(sections)
}

fn tube_centers(
    tube: &Tube3D,
    line: &Line,
    corners: PathCorners3D,
    height: impl Fn(&Cut) -> Vec3,
) -> (Vec<Vec3>, bool) {
    let supports: Vec<_> = line.control_cuts().map(&height).collect();
    let closed = supports.first() == supports.last();
    let sag = tube.sag.clamp(0.0, 0.3);
    let points = if sag > 0.0 {
        let step = (line.length() / MAX_SAG_CUTS as f32).max(0.5);
        let mut points = vec![supports[0]];
        for pair in supports.windows(2) {
            let span = pair[0].distance(pair[1]);
            let count = ((span / step).ceil() as usize).clamp(1, MAX_SAG_CUTS);
            for index in 1..count {
                let t = index as f32 / count as f32;
                points
                    .push(pair[0].lerp(pair[1], t) - Vec3::Y * (4.0 * sag * span * t * (1.0 - t)));
            }
            points.push(pair[1]);
        }
        points
    } else if corners == PathCorners3D::Sharp
        && tube.bend_radius > 0.0
        && tube.bend_radius.is_finite()
    {
        rounded(&supports, tube.bend_radius, closed)
    } else {
        line.cuts().iter().map(height).collect()
    };
    (points, closed)
}

fn rounded(points: &[Vec3], radius: f32, closed: bool) -> Vec<Vec3> {
    let last = points.len() - 1;
    let count = if closed { last } else { points.len() };
    let mut rounded = Vec::new();
    for (index, &point) in points[..count].iter().enumerate() {
        if !closed && (index == 0 || index == last) {
            rounded.push(point);
            continue;
        }
        let from = point - points[(index + count - 1) % count];
        let to = points[(index + 1) % count] - point;
        let (Some(into), Some(out)) = (from.try_normalize(), to.try_normalize()) else {
            rounded.push(point);
            continue;
        };
        let Some(normal) = into.cross(out).try_normalize() else {
            rounded.push(point);
            continue;
        };
        let angle = into.angle_between(out);
        let tangent = (angle * 0.5).tan();
        let inset = (radius * tangent).min(from.length().min(to.length()) * 0.5);
        let start = point - into * inset;
        let center = start + normal.cross(into) * (inset / tangent);
        let segments = (angle.to_degrees() / 5.0).ceil() as u32;
        for index in 0..=segments {
            let angle = angle * index as f32 / segments as f32;
            rounded.push(center + Quat::from_axis_angle(normal, angle) * (start - center));
        }
    }
    if closed {
        rounded.push(rounded[0]);
    }
    rounded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::sections::MadeSection3D;
    use crate::scene::{Spatial, Transform3D};

    #[test]
    fn dragging_a_kilometre_road_keeps_its_earlier_sections() {
        let mut world = World::new();
        let id = world.spawn("Road");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        world.add(id, Path3D {
            points: vec![Vec3::ZERO, Vec3::X * 960.0, Vec3::X * 1000.0],
            corners: PathCorners3D::Sharp,
            ..Default::default()
        });
        world.add(id, Road3D {
            follows_terrain: false,
            surface: AssetPath::new("asphalt.material.hor"),
            ..Default::default()
        });
        assert!(show_path_geometry(&mut world));
        let ids = world.children_of(id).unwrap().to_vec();
        assert_eq!(ids.len(), 16);
        let first = world.get::<MadeSection3D>(ids[0]).unwrap().recipe.clone();
        let last = world.get::<MadeSection3D>(*ids.last().unwrap()).unwrap().recipe.clone();
        let mut timings = [0.0_f64; 7];
        for (step, timing) in timings.iter_mut().enumerate() {
            world.get_mut::<Path3D>(id).unwrap().points[2].z = 2.0 + step as f32 * 0.25;
            let began = std::time::Instant::now();
            assert!(show_path_geometry(&mut world));
            *timing = began.elapsed().as_secs_f64() * 1000.0;
        }
        timings.sort_by(f64::total_cmp);
        let middle_ms = timings[timings.len() / 2];
        eprintln!("1 km road geometry edit in {middle_ms:.2} ms (median)");
        assert!(middle_ms < 8.0, "geometry must leave half a 60 Hz frame for the rest of the editor");
        assert_eq!(world.children_of(id).unwrap(), ids);
        assert_eq!(world.get::<MadeSection3D>(ids[0]).unwrap().recipe, first);
        assert_ne!(world.get::<MadeSection3D>(*ids.last().unwrap()).unwrap().recipe, last);
    }

    /// Ten roads of 100 metres that cross each other, the first with its end `aside` of where it would be.
    fn crossing_roads(uneven: bool, aside: f32) -> (World, Vec<EntityId>) {
        let mut world = World::new();
        let terrain = world.spawn("Village terrain");
        let height_file = AssetPath::new("terrain/village");
        let ground = super::super::Terrain3D { size: Vec2::splat(128.0), cell: 1.0, heights: height_file.clone(), ..Default::default() };
        let area = ground.area().unwrap();
        world.add(terrain, ground);
        let mut heights = crate::terrain::Heights::new(1.0);
        let points: Vec<_> = (area.min.y..area.max.y).flat_map(|z| {
            (area.min.x..area.max.x).map(move |x| {
                let (x, z) = (x as f32, z as f32);
                if uneven { 2.0 + (x * 0.16).sin() * 0.65 + (z * 0.21).cos() * 0.48 + x * 0.015 } else { 2.0 }
            })
        }).collect();
        heights.write(area, &points);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&height_file, &heights, None);
        let mut roads = Vec::new();
        for along in [Vec3::X, Vec3::Z] {
            for offset in [-40.0, -20.0, 0.0, 20.0, 40.0] {
                let across = (Vec3::new(1.0, 0.0, 1.0) - along) * offset;
                let id = world.spawn("Village road");
                world.set_spatial(id, Spatial::D3(Transform3D::default()));
                world.add(id, Path3D { points: vec![across - along * 50.0, across + along * 50.0], ..Default::default() });
                world.add(id, Road3D { surface: AssetPath::new("asphalt.material.hor"), ..Default::default() });
                roads.push(id);
            }
        }
        world.get_mut::<Path3D>(roads[0]).unwrap().points[1].z += aside;
        assert!(show_path_geometry(&mut world));
        (world, roads)
    }

    #[test]
    fn a_dragged_road_updates_the_junctions_in_a_kilometre_of_roads() {
        let made = |world: &World, road: EntityId| {
            let mut parts: Vec<_> = world.children_of(road).unwrap().iter()
                .map(|&id| world.get::<MadeSection3D>(id).unwrap())
                .map(|part| (part.number, part.recipe.clone()))
                .collect();
            parts.sort_by_key(|(number, _)| *number);
            parts
        };
        for uneven in [false, true] {
            let (mut world, roads) = crossing_roads(uneven, 0.0);
            let before: Vec<_> = roads.iter().map(|&road| made(&world, road)).collect();
            for _ in 0..4 {
                world.get_mut::<Path3D>(roads[0]).unwrap().points[1].z += 0.25;
                assert!(show_path_geometry(&mut world));
            }
            assert_eq!(road_junctions(&world, roads[0]), &roads[5..], "uneven {uneven}");
            assert!(made(&world, roads[0]) != before[0], "the dragged road stayed as it was, uneven {uneven}");
            for across in 5..10 {
                assert!(made(&world, roads[across]) != before[across], "road {across} kept its old junction, uneven {uneven}");
            }
            let (fresh, same) = crossing_roads(uneven, 1.0);
            for (number, (&road, &other)) in roads.iter().zip(&same).enumerate() {
                assert!(made(&world, road) == made(&fresh, other), "road {number} isn't what a new one would be, uneven {uneven}");
            }
        }
    }

    fn dragging_crossing_roads(uneven: bool) -> f64 {
        let (mut world, roads) = crossing_roads(uneven, 0.0);
        let dragged = roads[0];
        let mut timings = [0.0_f64; 7];
        for (step, timing) in timings.iter_mut().enumerate() {
            world.get_mut::<Path3D>(dragged).unwrap().points[1].z += 0.2 + step as f32 * 0.01;
            let began = std::time::Instant::now();
            assert!(show_path_geometry(&mut world));
            *timing = began.elapsed().as_secs_f64() * 1000.0;
        }
        timings.sort_by(f64::total_cmp);
        timings[timings.len() / 2]
    }

    #[test]
    fn dragging_a_road_takes_under_8_ms_in_a_kilometre_of_roads() {
        let level = dragging_crossing_roads(false);
        let uneven = dragging_crossing_roads(true);
        eprintln!("Ten crossing roads totalling 1 km on level ground in {level:.2} ms per edit (median)");
        eprintln!("Ten crossing roads totalling 1 km on uneven ground in {uneven:.2} ms per edit (median)");
        assert!(level < 8.0, "geometry must leave half a 60 Hz frame for the rest of the editor");
    }

    fn road_with_curbs(
        world: &mut World,
        from: Vec3,
        to: Vec3,
        radius: f32,
        side: super::super::PathSide3D,
    ) -> EntityId {
        let id = world.spawn("Road");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        world.add(
            id,
            Path3D {
                points: vec![from, to],
                width: 4.0,
                ..Default::default()
            },
        );
        world.add(
            id,
            Road3D {
                surface: AssetPath::new("asphalt.material.hor"),
                follows_terrain: false,
                corner_radius: radius,
                ..Default::default()
            },
        );
        world.add(
            id,
            PathMesh3D {
                model: AssetPath::new("curb.obj"),
                fit: PathMeshFit3D::Bend,
                side,
                edge_distance: 0.08,
                ground_offset: 0.02,
                ..Default::default()
            },
        );
        id
    }

    #[test]
    fn curb_corners_at_a_slanted_crossing_and_a_t_join_the_straight_strips() {
        let mut world = World::new();
        let both = super::super::PathSide3D::Both;
        let roads = [
            road_with_curbs(&mut world, -Vec3::X * 25.0, Vec3::X * 48.0, 4.0, both),
            road_with_curbs(
                &mut world,
                Vec3::new(-25.0, 0.0, -25.0),
                Vec3::new(25.0, 0.0, 25.0),
                4.0,
                both,
            ),
            road_with_curbs(
                &mut world,
                Vec3::new(25.0, 0.0, -24.0),
                Vec3::new(25.0, 0.0, -0.5),
                4.0,
                both,
            ),
        ];
        show_path_geometry(&mut world);
        let data = world.resources.get::<PathGeometry>().unwrap();
        let mut straight_ends = Vec::new();
        let mut corner_ends = Vec::new();
        for id in roads {
            let road = &data.roads[&id];
            let mesh = world.get::<PathMesh3D>(id).unwrap();
            let count = road_intervals(road.edges.last().unwrap().distance, &road.mouths).count();
            for &side in mesh.sides() {
                for (i, span) in road_mesh_spans(road, mesh, side).into_iter().enumerate() {
                    let ends = [span[0], *span.last().unwrap()];
                    if i < count {
                        straight_ends.extend(ends);
                    } else {
                        corner_ends.extend(ends);
                    }
                }
            }
        }
        assert_eq!(corner_ends.len(), 14);
        for point in corner_ends {
            assert!(
                straight_ends.iter().any(|end| end.distance(point) < 0.002),
                "No road-side seam at {point}"
            );
        }
    }

    #[test]
    fn a_three_road_island_has_a_closed_curb_only_when_all_inside_edges_have_it() {
        use super::super::PathSide3D;
        let p = [Vec3::ZERO, Vec3::X * 13.5, Vec3::new(6.75, 0.0, 11.691_343)];
        for radius in [2.0, 4.0] {
            for missing in [false, true] {
                let mut world = World::new();
                for i in 0..3 {
                    let (a, b) = (p[i], p[(i + 1) % 3]);
                    let along = (b - a).normalize();
                    let side = if i == 0 && missing {
                        PathSide3D::Left
                    } else {
                        PathSide3D::Both
                    };
                    road_with_curbs(&mut world, a - along * 16.0, b + along * 16.0, radius, side);
                }
                show_path_geometry(&mut world);
                let data = world.resources.get::<PathGeometry>().unwrap();
                let count = data
                    .roads
                    .values()
                    .flat_map(|road| &road.curbs)
                    .filter(|curb| {
                        curb.points.len() > 4 && curb.points.first() == curb.points.last()
                    })
                    .count();
                assert_eq!(
                    count,
                    usize::from(!missing),
                    "radius {radius}, curb missing {missing}"
                );
                if missing {
                    let island: Vec<_> = data.roads.values()
                        .flat_map(|road| road.patches.iter().flatten())
                        .filter_map(|shape| shape.contours.get(1)).flatten().collect();
                    let survives = data.roads.values().filter(|road| road.curbs.iter().any(|curb| {
                        curb.points.first() != curb.points.last() && curb.points.iter()
                            .any(|point| island.iter().any(|boundary| point.distance(**boundary) < 0.15))
                    })).count();
                    assert_eq!(survives, 2, "both remaining roads keep their island curbs");
                }
            }
        }
    }

    #[test]
    fn a_road_and_two_cables_reuse_sections_when_the_path_changes() {
        let mut world = World::new();
        let id = world.spawn("Road and cables");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        world.add(
            id,
            Path3D {
                points: vec![Vec3::ZERO, Vec3::X * 130.0],
                ..Default::default()
            },
        );
        world.add(
            id,
            Road3D {
                follows_terrain: false,
                surface: AssetPath::new("asphalt.material.hor"),
                ..Default::default()
            },
        );
        let cable = world
            .add(
                id,
                Tube3D {
                    height: 4.0,
                    count: 2,
                    collision: false,
                    ..Default::default()
                },
            )
            .unwrap();

        assert!(show_path_geometry(&mut world));
        let ids = world.children_of(id).unwrap().to_vec();
        assert_eq!(ids.len(), 9);
        assert!(!show_path_geometry(&mut world));
        let recipes = |world: &World| {
            ids.iter()
                .map(|id| world.get::<MadeSection3D>(*id).unwrap().recipe.clone())
                .collect::<Vec<_>>()
        };
        let original = recipes(&world);
        world.get_mut::<Path3D>(id).unwrap().points[1] = Vec3::Z * 130.0;
        assert!(show_path_geometry(&mut world));
        assert_eq!(world.children_of(id).unwrap(), ids);
        for (before, after) in original.iter().zip(recipes(&world)) {
            assert_ne!(before, &after);
        }

        limit_path_sections(
            &mut world,
            Some(vec![[Vec2::splat(-12.0), Vec2::new(12.0, 60.0)]]),
        );
        assert!(show_path_geometry(&mut world));
        let active = world.children_of(id).unwrap().to_vec();
        assert_eq!(active.len(), 3);
        assert!(active.iter().all(|id| ids.contains(id)));
        limit_path_sections(&mut world, None);
        assert!(show_path_geometry(&mut world));
        assert_eq!(world.children_of(id).unwrap().len(), 9);

        world.remove(cable);
        assert!(show_path_geometry(&mut world));
        assert_eq!(world.children_of(id).unwrap().len(), 3);
    }
}
