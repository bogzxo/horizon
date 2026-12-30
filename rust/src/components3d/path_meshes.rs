//! Fences, walls, hedges and rows of lamps along a path. The models stand below the entity while the
//! scene runs or is edited, and no document has them, so a path that changes takes them along.

use std::sync::Arc;

use glam::{Affine3, Mat3, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::shapes::attach;
use super::terrain::Grounds;
use super::{AssetPath, Collider3D, Mesh3D, MeshShapes3D, TerrainHeights3D, place};
use crate::nature::{Line, Path3D};
use crate::scene::{Component, Context, EntityId, SeenChanges, Spatial, Transform3D, World};

/// The most models that one fence has.
const MOST: usize = 4_000;
/// Places that differ by less, in metres or shares, are the same.
const SAME: f32 = 1.0e-4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathSide3D {
    /// On the path itself.
    #[default]
    Center,
    /// Beside it, as somebody sees it who goes along.
    Left,
    Right,
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathMeshFit3D {
    #[default]
    Repeat,
    Bend,
}

/// A model that is repeated along the [`Path3D`] of the same entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathMesh3D {
    /// One section or post, which is repeated.
    pub model: AssetPath,
    /// On the path itself, or beside it as somebody sees it who goes along.
    pub side: PathSide3D,
    /// Metres from the edge of the path. It has no meaning on the path itself.
    pub edge_distance: f32,
    /// Metres from one model to the next. With 0 they are joined, each as long as the model.
    pub spacing: f32,
    /// Metres above the ground, or below it.
    pub ground_offset: f32,
    /// Whether each goes up and down with the ground, or stays level.
    pub follow_slope: bool,
    /// Whether one can run into it.
    pub collision: bool,
    /// Repeat places instances. Bend deforms a static model along the path.
    #[serde(default)]
    pub fit: PathMeshFit3D,
    /// Optional model at the start of an open path.
    #[serde(default)]
    pub start_model: AssetPath,
    /// Optional model at the end of an open path.
    #[serde(default)]
    pub end_model: AssetPath,
    /// Optional model at each control point.
    #[serde(default)]
    pub at_points: AssetPath,
}

impl Default for PathMesh3D {
    fn default() -> Self {
        Self {
            model: AssetPath::default(),
            side: PathSide3D::Center,
            edge_distance: 0.5,
            spacing: 0.0,
            ground_offset: 0.0,
            follow_slope: true,
            collision: true,
            fit: PathMeshFit3D::Repeat,
            start_model: AssetPath::default(),
            end_model: AssetPath::default(),
            at_points: AssetPath::default(),
        }
    }
}

impl Component for PathMesh3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        attach(ctx);
        ctx.resources.get_or_default::<PathMeshes>();
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// One of the models of a fence.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct PathPart3D;

impl Component for PathPart3D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// The fences of a world, and what they were laid by.
#[derive(Default)]
pub(crate) struct PathMeshes {
    seen: SeenChanges,
    all: Vec<EntityId>,
    /// The slots of them and of what they hang on.
    slots: Vec<usize>,
    /// The version of the heights, and how many of the models had a known size.
    laid: (u64, usize, u64),
    /// Whether the size of a model isn't known yet.
    waits: bool,
}

impl PathMeshes {
    /// Whether a fence may have to stand somewhere else.
    fn look(&mut self, world: &World) -> bool {
        let is_fence = |entity: &crate::scene::Entity| entity.components::<PathMesh3D>().next().is_some();
        let mut is_new = false;
        match world.changes_since(&mut self.seen) {
            None => {
                self.all = world.iter().filter(|(_, entity)| is_fence(entity)).map(|(id, _)| id).collect();
                is_new = !self.all.is_empty();
            }
            Some(changes) => {
                for slot in changes {
                    is_new |= self.slots.contains(&slot);
                    if let Some((id, entity)) = world.entity_in(slot)
                        && is_fence(entity)
                        && !self.all.contains(&id)
                    {
                        self.all.push(id);
                        is_new = true;
                    }
                }
            }
        }
        if is_new {
            self.all.retain(|id| world.contains(*id));
            let above = |id: &EntityId| std::iter::successors(Some(*id), |id| world.parent_of(*id).flatten());
            self.slots = self.all.iter().flat_map(above).map(EntityId::index).collect();
            self.slots.sort_unstable();
            self.slots.dedup();
        }
        let heights = world.resources.get::<TerrainHeights3D>().map_or(0, TerrainHeights3D::version);
        let models = || {
            self.all.iter().filter_map(|id| world.entity(*id))
                .flat_map(|entity| entity.enabled_components::<PathMesh3D>())
                .flat_map(PathMesh3D::repeated_assets)
        };
        let known = models().filter(|model| size_of(world, model).is_some()).count();
        self.waits = known < models().count();
        let before = std::mem::replace(&mut self.laid, (heights, known, super::paths::geometry_version(world)));
        !self.all.is_empty() && (is_new || before != self.laid)
    }
}

/// The lowest and the highest corner of a model, once somebody has cooked it.
fn size_of(world: &World, model: &AssetPath) -> Option<[Vec3; 2]> {
    world.resources.get::<MeshShapes3D>()?.bounds(model)
}

/// Lets the fences stand in the world of an editor, which has no ticks and starts no component. Call it before each frame. Returns
/// whether the size of a model isn't known yet, which [`provide_collisions`](crate::assets3d::CookService::provide_collisions) tells.
pub fn show_path_meshes(world: &mut World) -> bool {
    world.resources.get_or_default::<PathMeshes>();
    update(world);
    world.resources.get::<PathMeshes>().is_some_and(|fences| fences.waits)
}

/// Whether an offset model path folds back on itself at a tight turn.
pub fn tight_path_meshes(world: &World, id: EntityId) -> bool {
    let Some(line) = Path3D::line(world, id) else { return false };
    world.entity(id).is_some_and(|entity| entity.enabled_components::<PathMesh3D>()
        .filter(|mesh| !mesh.model.is_empty()).any(|mesh| {
            mesh.sides().iter().any(|&side| {
                side != 0.0 && beside(&line, side, mesh.edge_distance).len() < line.cuts().len()
            })
        }))
}

/// Lets the models of every fence stand where they belong. It costs what has changed. Returns whether anything is new.
pub(crate) fn update(world: &mut World) -> bool {
    let Some(mut fences) = world.resources.get_mut::<PathMeshes>().map(std::mem::take) else { return false };
    let mut is_new = false;
    if fences.look(world) {
        let _slow = crate::core::diagnostics::SlowRender::scope("fences", "lay");
        let grounds = Grounds::of(world);
        for id in &fences.all {
            is_new |= lay(world, *id, &grounds);
        }
    }
    *world.resources.get_or_default::<PathMeshes>() = fences;
    is_new
}

fn lay(world: &mut World, id: EntityId, grounds: &Grounds) -> bool {
    let pieces = Path3D::line(world, id).map_or_else(Vec::new, |line| {
        world.entity(id).into_iter().flat_map(|entity| entity.enabled_components::<PathMesh3D>())
            .flat_map(|mesh| mesh.instances(&line, grounds, super::paths::repeat_spans(world, id, mesh), |asset| size_of(world, asset)))
            .collect()
    });
    let mut existing = world.children_of(id).unwrap_or_default().iter().copied()
        .filter(|child| world.get::<PathPart3D>(*child).is_some()).collect::<Vec<_>>().into_iter();
    let mut is_new = false;
    for (index, piece) in pieces.into_iter().enumerate() {
        let part = match existing.next() {
            Some(part) => part,
            None => {
                let Ok(part) = world.spawn_child(id, format!("Path Model {}", index + 1)) else { return is_new };
                world.set_spatial(part, Spatial::D3(Transform3D::default()));
                world.add(part, PathPart3D);
                is_new = true;
                part
            }
        };
        if world.world_matrix(part).is_none_or(|now| !now.abs_diff_eq(piece.place, SAME)) {
            world.set_world_matrix(part, piece.place);
            world.snap(part);
            is_new = true;
        }
        if world.get::<Mesh3D>(part) != Some(&piece.mesh) {
            match world.get_mut::<Mesh3D>(part) {
                Some(old) => *old = piece.mesh,
                None => _ = world.add(part, piece.mesh),
            }
            is_new = true;
        }
        if world.get::<Collider3D>(part) != piece.collider.as_ref() {
            let old = world.entity(part).and_then(|entity| entity.component_infos().find(|info| info.type_id == std::any::TypeId::of::<Collider3D>()));
            match (old.map(|info| info.id), piece.collider) {
                (Some(old), Some(new)) => _ = world.component_mut::<Collider3D>(old).map(|old| *old = new),
                (Some(old), None) => _ = world.remove(old),
                (None, Some(new)) => _ = world.add(part, new),
                (None, None) => {}
            }
            is_new = true;
        }
    }
    for part in existing {
        world.destroy(part);
        is_new = true;
    }
    is_new
}

struct Instance {
    place: Affine3,
    mesh: Mesh3D,
    collider: Option<Collider3D>,
}

impl PathMesh3D {
    fn repeated_assets(&self) -> impl Iterator<Item = &AssetPath> {
        (self.fit == PathMeshFit3D::Repeat).then_some(&self.model).into_iter()
            .chain([&self.start_model, &self.end_model, &self.at_points])
            .filter(|asset| !asset.is_empty())
    }

    pub(super) fn sides(&self) -> &'static [f32] {
        match self.side {
            PathSide3D::Center => &[0.0],
            PathSide3D::Left => &[-1.0],
            PathSide3D::Right => &[1.0],
            PathSide3D::Both => &[-1.0, 1.0],
        }
    }

    fn instances(&self, line: &Arc<Line>, grounds: &Grounds, spans: Option<Vec<(f32, Vec<Vec3>)>>, bounds: impl Fn(&AssetPath) -> Option<[Vec3; 2]>) -> Vec<Instance> {
        let mut instances = Vec::new();
        let stand = |at: Vec3| grounds.height_at(at);
        let mut add = |asset: &AssetPath, pose: Affine3, bounds: Option<[Vec3; 2]>| {
            if instances.len() >= MOST {
                return;
            }
            let mesh = Mesh3D { asset: asset.clone(), ..Mesh3D::default() };
            let collider = bounds.filter(|_| self.collision).map(|[low, high]| Collider3D {
                size: (high - low).max(Vec3::splat(0.02)),
                offset: (low + high) * 0.5,
                ..Collider3D::default()
            });
            instances.push(Instance { place: pose, mesh, collider });
        };
        if self.fit == PathMeshFit3D::Repeat && !self.model.is_empty() {
            let size = bounds(&self.model);
            let fallback = [Vec3::splat(-0.5), Vec3::splat(0.5)];
            let bounds = size.unwrap_or(fallback);
            let places = match spans {
                Some(spans) => self.places_on(spans, bounds, |at| at),
                None => self.places(line, bounds, stand),
            };
            for pose in places.into_iter().take(size.map_or(1, |_| MOST)) {
                add(&self.model, pose, size);
            }
        }
        let controls: Vec<_> = line.control_cuts().collect();
        let closed = controls.first().map(|cut| cut.at) == controls.last().map(|cut| cut.at);
        let last = controls.len() - usize::from(closed);
        for (asset, cuts) in [
            (&self.start_model, &controls[..usize::from(!closed)]),
            (&self.end_model, &controls[last - usize::from(!closed)..last]),
            (&self.at_points, &controls[..last]),
        ] {
            if asset.is_empty() {
                continue;
            }
            let size = bounds(asset);
            for &cut in cuts {
                for &side in self.sides() {
                    let at = side_point(cut, side, self.edge_distance);
                    let at = at.with_y(stand(at).unwrap_or(at.y) + self.ground_offset);
                    let along = Vec3::new(cut.along.x, 0.0, cut.along.y) * if side < 0.0 { -1.0 } else { 1.0 };
                    let turn = turn(along, true).unwrap_or(Mat3::IDENTITY);
                    add(asset, Affine3::from_translation(at) * Affine3::from_mat3(turn), size);
                }
            }
        }
        instances
    }

    /// Where the models stand in the world. `size` is the box round one, and `ground` gives the height of the ground.
    fn places(&self, line: &Arc<Line>, bounds: [Vec3; 2], ground: impl Fn(Vec3) -> Option<f32>) -> Vec<Affine3> {
        let spans = self.sides().iter().map(|&side| (side, beside(line, side, self.edge_distance)));
        self.places_on(spans, bounds, |at| at.with_y(ground(at).unwrap_or(at.y) + self.ground_offset))
    }

    fn places_on(&self, spans: impl IntoIterator<Item = (f32, Vec<Vec3>)>, [low, high]: [Vec3; 2], stand: impl Fn(Vec3) -> Vec3) -> Vec<Affine3> {
        let size = high - low;
        // It goes along the longer side of the model.
        let is_along_x = size.x >= size.z;
        let (start, long) = if is_along_x { (low.x, size.x) } else { (low.z, size.z) };
        let is_joined = !(self.spacing > 0.0);
        let step = if is_joined { long } else { self.spacing };
        let numbers = [step, start, self.edge_distance, self.ground_offset];
        if !(step > 0.01) || numbers.iter().any(|number| !number.is_finite()) {
            return vec![];
        }
        let mut all = vec![];
        for (side, span) in spans {
            let posts: Vec<Vec3> = posts(&span, step, is_joined).into_iter().map(&stand).collect();
            // Those on the left look the other way, so that both sides of a road see the same side of the model.
            let turned = if side < 0.0 { -1.0 } else { 1.0 };
            if is_joined {
                for pair in posts.windows(2) {
                    let (from, to) = if turned > 0.0 { (pair[0], pair[1]) } else { (pair[1], pair[0]) };
                    let (from, to) = if self.follow_slope { (from, to) } else { (from.with_y(from.y.min(to.y)), to.with_y(from.y.min(to.y))) };
                    let way = to - from;
                    let Some(turn) = turn(way, is_along_x) else { continue };
                    let stretch = way.length() / long;
                    let scale = if is_along_x { Vec3::new(stretch, 1.0, 1.0) } else { Vec3::new(1.0, 1.0, stretch) };
                    let place = Affine3::from_translation(from - way.normalize() * start * stretch) * Affine3::from_mat3(turn * Mat3::from_diagonal(scale));
                    all.push(place);
                }
            } else {
                for (number, at) in posts.iter().enumerate() {
                    let way = (posts[(number + 1).min(posts.len() - 1)] - posts[number.saturating_sub(1)]) * turned;
                    let way = if self.follow_slope { way } else { way.with_y(0.0) };
                    let turn = turn(way, is_along_x).unwrap_or(Mat3::IDENTITY);
                    all.push(Affine3::from_translation(*at) * Affine3::from_mat3(turn));
                }
            }
        }
        all.truncate(MOST);
        all
    }
}

/// The line beside the middle of another one. `side` is -1 for the left, 1 for the right and 0 for the middle itself.
fn beside(line: &Line, side: f32, away: f32) -> Vec<Vec3> {
    beside_cuts(line.cuts(), side, away)
}

pub(super) fn beside_cuts(cuts: &[crate::nature::Cut], side: f32, away: f32) -> Vec<Vec3> {
    let mut way: Vec<Vec3> = vec![];
    let mut along = Vec2::ZERO;
    for cut in cuts {
        let at = side_point(cut, side, away);
        // On the inside of a tight bend it would go back and forth.
        if side != 0.0 && way.last().is_some_and(|last| Vec2::new(at.x - last.x, at.z - last.z).dot(cut.along + along) <= 0.0) {
            continue;
        }
        along = cut.along;
        way.push(at);
    }
    way
}

fn side_point(cut: &crate::nature::Cut, side: f32, away: f32) -> Vec3 {
    let right = Vec2::new(-cut.along.y, cut.along.x) * side * (cut.half + away);
    cut.at + Vec3::new(right.x, 0.0, right.y)
}

/// Places on a line that are about `step` metres apart, seen from above, the first at its beginning and the last at its end. Single ones
/// are exactly that far apart, and stand as far from one end as from the other.
fn posts(way: &[Vec3], step: f32, is_joined: bool) -> Vec<Vec3> {
    let flat = |a: Vec3, b: Vec3| Vec2::new(b.x - a.x, b.z - a.z).length();
    let mut gone = Vec::with_capacity(way.len());
    let mut length = 0.0;
    for (number, at) in way.iter().enumerate() {
        length += if number == 0 { 0.0 } else { flat(way[number - 1], *at) };
        gone.push(length);
    }
    if way.len() < 2 || !(length > step * 0.25) {
        return vec![];
    }
    let (count, first, step) = if is_joined {
        let count = ((length / step).round() as usize).clamp(1, MOST);
        (count, 0.0, length / count as f32)
    } else {
        let count = ((length / step + SAME) as usize).min(MOST);
        (count, (length - count as f32 * step) * 0.5, step)
    };
    let at = |metres: f32| {
        let next = gone.partition_point(|gone| *gone < metres).clamp(1, way.len() - 1);
        let part = ((metres - gone[next - 1]) / (gone[next] - gone[next - 1]).max(1.0e-9)).clamp(0.0, 1.0);
        way[next - 1].lerp(way[next], part)
    };
    let mut all: Vec<Vec3> = (0..=count).map(|number| at(first + number as f32 * step)).collect();
    // Round a closed way the last single one would stand in the first or too close to it.
    let is_round = flat(way[0], way[way.len() - 1]) < SAME;
    if is_round && !is_joined && all.len() > 1 && flat(all[0], all[all.len() - 1]) < step * 0.5 {
        all.pop();
    }
    all
}

/// Turns the x or the z of a model along `way`, with its head up.
fn turn(way: Vec3, is_along_x: bool) -> Option<Mat3> {
    let way = way.try_normalize()?;
    let across = if is_along_x { way.cross(Vec3::Y) } else { Vec3::Y.cross(way) }.try_normalize()?;
    Some(if is_along_x { Mat3::from_cols(way, across.cross(way), across) } else { Mat3::from_cols(across, way.cross(across), way) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A section of a fence that is 2 m long from its origin.
    const SECTION: [Vec3; 2] = [Vec3::new(0.0, 0.0, -0.05), Vec3::new(2.0, 1.0, 0.05)];

    fn line(points: Vec<Vec3>, width: f32) -> Arc<Line> {
        Arc::new(Line::of(&Path3D { points, width, ..Default::default() }, Affine3::IDENTITY).unwrap())
    }

    fn straight() -> Arc<Line> {
        line(vec![Vec3::ZERO, Vec3::X * 21.0], 4.0)
    }

    #[test]
    fn the_sections_join_without_a_gap_and_go_up_with_the_ground() {
        let hill = |at: Vec3| Some((at.x * 0.3).sin() * 2.0);
        let places = PathMesh3D::default().places(&straight(), SECTION, hill);
        assert_eq!(places.len(), 11, "21 m are 11 sections, each a little shorter than the model");
        let ends = |place: &Affine3| [Vec3::ZERO, Vec3::X * 2.0].map(|end| place.transform_point3(end));
        for pair in places.windows(2) {
            assert!(ends(&pair[0])[1].distance(ends(&pair[1])[0]) < 1.0e-3);
        }
        for place in &places {
            let [from, to] = ends(place);
            assert!((from.y - hill(from).unwrap()).abs() < 1.0e-3 && (to.y - hill(to).unwrap()).abs() < 1.0e-3);
            assert!(place.transform_vector3(Vec3::Y).y > 0.8 && place.matrix3.determinant() > 0.0);
        }
        assert!(ends(&places[0])[0].length() < 1.0e-3 && (ends(&places[10])[1].x - 21.0).abs() < 1.0e-3);

        let level = PathMesh3D { follow_slope: false, ..PathMesh3D::default() }.places(&straight(), SECTION, hill);
        assert!(level.iter().all(|place| place.transform_vector3(Vec3::X).y.abs() < 1.0e-4));
    }

    #[test]
    fn it_stands_beside_the_path_on_the_side_that_was_asked_for() {
        let across = |side| {
            let fence = PathMesh3D { side, edge_distance: 0.5, ..PathMesh3D::default() };
            fence.places(&straight(), SECTION, |_| None).iter().map(|place| place.translation.z).collect::<Vec<_>>()
        };
        // To the right of somebody who goes towards +x is +z.
        assert!(across(PathSide3D::Right).iter().all(|z| (z - 2.5).abs() < 1.0e-3));
        assert!(across(PathSide3D::Left).iter().all(|z| (z + 2.5).abs() < 1.0e-3));
        assert_eq!(across(PathSide3D::Both).len(), 22);

        // A model whose long side is z goes along the path too, and lamps keep their distance and their shape.
        let deep = [Vec3::new(-0.05, 0.0, -1.0), Vec3::new(0.05, 1.0, 1.0)];
        let places = PathMesh3D::default().places(&straight(), deep, |_| None);
        assert!(places.iter().all(|place| place.transform_vector3(Vec3::Z).normalize().x > 0.999));
        let lamps = PathMesh3D { spacing: 5.0, ..PathMesh3D::default() }.places(&straight(), [Vec3::splat(-0.1), Vec3::splat(0.1)], |_| None);
        let at: Vec<f32> = lamps.iter().map(|place| place.translation.x).collect();
        assert_eq!(at.len(), 5);
        assert!(at.iter().zip([0.5, 5.5, 10.5, 15.5, 20.5]).all(|(a, b)| (a - b).abs() < 1.0e-3), "{at:?}");
        assert!(lamps.iter().all(|place| (place.matrix3.determinant() - 1.0).abs() < 1.0e-4));
    }

    #[test]
    fn odd_numbers_give_no_fence_and_no_crash() {
        for spacing in [f32::NAN, f32::INFINITY, 1.0e9] {
            assert!(PathMesh3D { spacing, ..PathMesh3D::default() }.places(&straight(), SECTION, |_| None).len() < 13);
        }
        assert!(PathMesh3D::default().places(&straight(), [Vec3::ZERO; 2], |_| None).is_empty());
        let bend = line(vec![Vec3::ZERO, Vec3::X * 6.0, Vec3::new(6.0, 0.0, 1.0), Vec3::Z], 8.0);
        let places = PathMesh3D { side: PathSide3D::Both, ..PathMesh3D::default() }.places(&bend, SECTION, |_| None);
        assert!(!places.is_empty() && places.iter().all(|place| place.is_finite()));
    }

    #[test]
    fn two_path_meshes_can_share_one_path_and_place_models_at_points() {
        let mut world = World::new();
        let id = world.spawn("Street");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        world.add(id, Path3D { points: vec![Vec3::ZERO, Vec3::X * 10.0, Vec3::X * 20.0], ..Default::default() });
        world.add(id, PathMesh3D { model: AssetPath::new("curb.glb"), ..Default::default() });
        world.add(id, PathMesh3D { at_points: AssetPath::new("pole.glb"), ..Default::default() });
        show_path_meshes(&mut world);
        let counts = |asset: &str| world.children_of(id).unwrap().iter()
            .filter(|child| world.get::<Mesh3D>(**child).is_some_and(|mesh| mesh.asset.as_str() == asset)).count();
        assert_eq!(counts("curb.glb"), 1);
        assert_eq!(counts("pole.glb"), 3);
    }

    #[test]
    fn a_point_that_moves_takes_the_models_along_and_none_stays_behind() {
        let mut world = World::new();
        let fence = world.spawn("Fence");
        world.set_spatial(fence, Spatial::D3(Transform3D::default()));
        world.add(fence, Path3D { points: vec![Vec3::ZERO, Vec3::X * 20.0], ..Default::default() });
        world.add(fence, PathMesh3D { model: AssetPath::new("fence.glb"), ..PathMesh3D::default() });
        assert!(!update(&mut world), "no component has started");
        assert!(show_path_meshes(&mut world), "an editor starts none, and has to show it all the same");
        assert_eq!(world.children_of(fence).unwrap().len(), 1, "one stands there until its size is known");

        world.resources.get_or_default::<MeshShapes3D>().know_bounds(&AssetPath::new("fence.glb"), SECTION);
        assert!(update(&mut world));
        let along = |world: &World| {
            let parts = world.children_of(fence).unwrap().iter();
            parts.map(|part| world.world_matrix(*part).unwrap().translation).collect::<Vec<_>>()
        };
        let there = along(&world);
        assert_eq!(there.len(), 10);
        assert!(there.iter().zip(0..).all(|(at, number)| (at.x - number as f32 * 2.0).abs() < 1.0e-3), "{there:?}");
        assert!(!show_path_meshes(&mut world));
        update(&mut world);
        assert!(!update(&mut world), "nothing is new");

        world.get_mut::<Path3D>(fence).unwrap().points[1] = Vec3::Z * 8.0;
        assert!(update(&mut world));
        let parts = world.children_of(fence).unwrap().to_vec();
        assert_eq!(parts.len(), 4);
        let there = along(&world);
        assert!(there.iter().zip(0..).all(|(at, number)| at.x.abs() < 1.0e-3 && (at.z - number as f32 * 2.0).abs() < 1.0e-3), "{there:?}");
        assert!(world.query::<Collider3D>().all(|(_, collider)| collider.size == SECTION[1] - SECTION[0]));

        world.get_mut::<PathMesh3D>(fence).unwrap().model = AssetPath::default();
        assert!(update(&mut world));
        assert!(world.children_of(fence).unwrap().is_empty());
    }
}
