use glam::{Affine3A, DVec2, Mat3, Quat, Vec2, Vec3};
use horizon_blockout3d::{
    BlockShape, BlockSpec,
    csg::{self, CsgOperand, CsgOperation},
};
use horizon_mesh3d::TriMesh;
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::overlay::FloatOverlay,
    mesh::float::{
        stroke::offset::StrokeOffset,
        style::{LineCap, LineJoin, StrokeStyle},
    },
};

use crate::mesh::{self, FLOOR, INNER, OUTER, Shapes, WallFrame, area, edges, inside, point};
use crate::{EditError, PolygonMesh, Roof, RoofFault, RoofStyle, roof};

const CLEARANCE: f32 = 0.001;
const MAX_WALLS: usize = 256;
const MAX_OPENINGS: usize = 512;
pub const MAX_FLOORS: u32 = 64;

/// Local X and Z in metres. The first vertex is not repeated at the end.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloorPlan {
    pub outline: Vec<Vec2>,
    pub inner_walls: Vec<[Vec2; 2]>,
    pub height: f32,
    pub thickness: f32,
    pub floors: u32,
    pub openings: Vec<Opening>,
    pub stairwells: Vec<Stairwell>,
    pub roof: Roof,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Opening {
    pub wall: u32,
    pub along: f32,
    pub size: Vec2,
    pub sill: f32,
    pub floor: u32,
}

/// Remove this rectangle from the slab below the given floor. Corners are in winding order.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stairwell {
    pub floor: u32,
    pub corners: [Vec2; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub name: String,
    pub floor: u32,
    pub area: f32,
    pub outline: Vec<Vec2>,
    pub holes: Vec<Vec<Vec2>>,
}

/// Position the origin of the model at the center of the lower edge of the hole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpeningPlacement {
    pub position: Vec3,
    pub rotation: Quat,
    pub size: Vec2,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum OpeningFault {
    #[error("this wall is missing")]
    Wall,
    #[error("this floor is missing")]
    Floor,
    #[error("the opening does not fit on this wall")]
    Size,
    #[error("the opening could not cut through the wall")]
    Cut,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PlanError {
    #[error("the outline must be a closed polygon without crossing edges")]
    Outline,
    #[error("height must be from 0.1 to 100 m")]
    Height,
    #[error("thickness must be from 0.005 to 20 m")]
    Thickness,
    #[error("floors must be from 1 to {MAX_FLOORS}")]
    Floors,
    #[error("roof_pitch must be from 1 to 80 degrees")]
    RoofPitch,
    #[error("roof_overhang must be from 0 to 20 m")]
    RoofOverhang,
    #[error("roof_thickness must be from 0.01 to 2 m")]
    RoofThickness,
    #[error("the plan has more than 256 walls or 512 openings")]
    Limit,
    #[error("inner wall {0} must have distinct endpoints inside the outline")]
    InnerWall(usize),
    #[error("the plan must leave space between its walls")]
    NoRoom,
    #[error(transparent)]
    Solid(#[from] csg::CsgError),
}

pub struct Building {
    pub mesh: TriMesh,
    pub rooms: Vec<Room>,
    /// In the same order as the openings in the plan, including the ones with faults.
    pub openings: Vec<Result<OpeningPlacement, OpeningFault>>,
    pub roof_fault: Option<RoofFault>,
}

/// Closed pieces to edit independently, in the frame of the plan's first wall.
pub struct EditableBuilding {
    pub origin: Vec2,
    /// Rotation about local Y, in radians, for placing the pieces below the house.
    pub yaw: f32,
    pub storeys: Vec<PolygonMesh>,
    pub roof: Option<PolygonMesh>,
}

#[derive(Debug, thiserror::Error)]
pub enum PlanEditError {
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error("Floor {floor}: {why}")]
    Storey { floor: u32, why: EditError },
    #[error("Roof: {0}")]
    Roof(EditError),
}

struct BuildingParts {
    storeys: Vec<[TriMesh; 2]>,
    roof: TriMesh,
    openings: Vec<Result<OpeningPlacement, OpeningFault>>,
    roof_fault: Option<RoofFault>,
}

fn union_piece(mesh: TriMesh) -> CsgOperand {
    CsgOperand {
        name: "floor or roof".into(),
        operation: CsgOperation::Union,
        mesh,
        transform: Affine3A::IDENTITY,
    }
}

struct Layout {
    walls: Shapes,
    footprint: Shapes,
    rooms: Shapes,
}

impl FloorPlan {
    pub fn build(&self) -> Result<Building, PlanError> {
        let (frame, local) = self.along_first_wall()?;
        let mut building = local.build_inner(false, &frame)?;
        frame.mesh(&mut building.mesh);
        for room in &mut building.rooms {
            for point in room.outline.iter_mut().chain(room.holes.iter_mut().flatten()) {
                *point = frame.point(*point);
            }
        }
        let turn = Quat::from_rotation_y(-(frame.axis.y.atan2(frame.axis.x) as f32));
        for opening in building.openings.iter_mut().filter_map(|opening| opening.as_mut().ok()) {
            opening.position = frame.position(opening.position);
            opening.rotation = turn * opening.rotation;
        }
        Ok(building)
    }

    /// A unified solid for collision and for breaking a building into chunks.
    pub fn solid(&self) -> Result<TriMesh, PlanError> {
        let (frame, local) = self.along_first_wall()?;
        let mut mesh = local.build_inner(true, &frame)?.mesh;
        frame.mesh(&mut mesh);
        Ok(mesh)
    }

    /// A closed block for each storey and the roof. Intersections between the
    /// roof and the wall tops do not affect the topology of either block.
    pub fn editable_parts(&self) -> Result<EditableBuilding, PlanEditError> {
        let (frame, local) = self.along_first_wall()?;
        let layout = local.layout()?;
        let pieces = local.build_parts(&layout, true, &frame);
        let storeys = pieces.storeys.into_iter().enumerate().map(|(index, [walls, slab])| {
            let mut floor = csg::combine(&walls, &[union_piece(slab)]).map_err(PlanError::from)?;
            for point in &mut floor.positions {
                point.y -= index as f32 * self.height;
            }
            PolygonMesh::from_triangles(&floor)
                .map_err(|why| PlanEditError::Storey { floor: index as u32, why })
        }).collect::<Result<Vec<_>, _>>()?;
        let roof = if pieces.roof.is_empty() {
            None
        } else {
            let mut roof = pieces.roof;
            for point in &mut roof.positions {
                point.y -= self.height * self.floors as f32;
            }
            Some(PolygonMesh::from_triangles(&roof).map_err(PlanEditError::Roof)?)
        };
        Ok(EditableBuilding {
            origin: frame.origin.as_vec2(),
            yaw: -(frame.axis.y.atan2(frame.axis.x) as f32),
            storeys,
            roof,
        })
    }

    fn along_first_wall(&self) -> Result<(WallFrame, Self), PlanError> {
        let [first, second, ..] = self.outline.as_slice() else { return Err(PlanError::Outline) };
        let origin = first.as_dvec2();
        let axis = (second.as_dvec2() - origin).try_normalize().ok_or(PlanError::Outline)?;
        let inverse = DVec2::new(axis.x, -axis.y);
        let mut local = self.clone();
        let mut points: Vec<_> = local.outline.iter_mut().chain(local.inner_walls.iter_mut().flatten())
            .chain(local.stairwells.iter_mut().flat_map(|hole| &mut hole.corners)).collect();
        let scale = points.iter().map(|p| p.abs().max_element()).fold(0.0, f32::max);
        for point in &mut points {
            **point = inverse.rotate(point.as_dvec2() - origin).as_vec2();
        }
        // Coordinates that differ by the uncertainty of the input are on the
        // same line. Keep them together when the Boolean kernel snaps its grid.
        let precision = mesh::input_precision(scale).min(CLEARANCE * 0.5);
        for dimension in 0..2 {
            points.sort_unstable_by(|a, b| a[dimension].total_cmp(&b[dimension]));
            let mut line = f32::NEG_INFINITY;
            for point in &mut points {
                if point[dimension] - line <= precision {
                    point[dimension] = line;
                } else {
                    line = point[dimension];
                }
            }
        }
        Ok((WallFrame { origin, axis }, local))
    }

    fn build_inner(&self, join: bool, frame: &WallFrame) -> Result<Building, PlanError> {
        let layout = self.layout()?;
        let parts = self.build_parts(&layout, join, frame);
        let pieces = parts.storeys.into_iter().flatten().chain([parts.roof]);
        let mut mesh = mesh::building_mesh();
        if join {
            let mut pieces = pieces.filter(|mesh| !mesh.is_empty());
            let base = pieces.next().ok_or(PlanError::NoRoom)?;
            mesh = csg::combine(&base, &pieces.map(union_piece).collect::<Vec<_>>())?;
        } else {
            for piece in pieces {
                mesh::append(&mut mesh, piece);
            }
        }
        Ok(Building {
            mesh,
            rooms: room_list(&layout.rooms, self.floors),
            openings: parts.openings,
            roof_fault: parts.roof_fault,
        })
    }

    fn build_parts(&self, layout: &Layout, join: bool, frame: &WallFrame) -> BuildingParts {
        let mut storeys = Vec::with_capacity(self.floors as usize);
        let mut openings = self
            .openings
            .iter()
            .map(|opening| self.place_opening(*opening))
            .collect::<Vec<_>>();
        let outline = self
            .outline
            .iter()
            .map(|p| p.to_array())
            .collect::<Vec<_>>();
        for floor in 0..self.floors {
            let bottom = floor as f32 * self.height;
            let top = bottom + self.clear_height(floor);
            // Join inside the floor slab so the actual floor stays level through a doorway.
            let wall_bottom = if join { bottom - CLEARANCE * 0.5 } else { bottom };
            let mut walls = mesh::building_mesh();
            mesh::extrude(&mut walls, &layout.walls, wall_bottom, top, INNER, frame, |mid, _| {
                if inside(&outline, mid) { INNER } else { OUTER }
            });
            let cutters = self
                .openings
                .iter()
                .zip(&openings)
                .enumerate()
                .filter_map(|(index, (opening, placement))| {
                    let placement = placement.as_ref().ok()?;
                    (opening.floor == floor).then(|| (index, self.cutter(*placement)))
                })
                .collect::<Vec<_>>();
            let batch = cutters
                .iter()
                .map(|(_, cutter)| cutter.clone())
                .collect::<Vec<_>>();
            match csg::combine(&walls, &batch) {
                Ok(cut) => walls = cut,
                Err(_) => {
                    for (index, cutter) in cutters {
                        match csg::combine(&walls, &[cutter]) {
                            Ok(cut) => walls = cut,
                            Err(_) => openings[index] = Err(OpeningFault::Cut),
                        }
                    }
                }
            }
            let slab = self.slab(layout, floor);
            let mut slab_mesh = mesh::building_mesh();
            mesh::extrude(
                &mut slab_mesh,
                &slab,
                bottom - self.slab_depth() - if join { CLEARANCE } else { 0.0 },
                bottom,
                FLOOR,
                frame,
                |_, exterior| if exterior { OUTER } else { FLOOR },
            );
            storeys.push([walls, slab_mesh]);
        }
        let (roof, roof_fault) = roof::build(
            self.roof,
            &outline,
            &layout.footprint[0],
            self.height * self.floors as f32,
            self.slab_depth(),
            self.roof_overlap(),
            frame,
        );
        BuildingParts { storeys, roof, openings, roof_fault }
    }

    pub fn rooms(&self) -> Result<Vec<Room>, PlanError> {
        Ok(room_list(&self.layout()?.rooms, self.floors))
    }

    pub fn wall(&self, index: u32) -> Option<[Vec2; 2]> {
        let index = index as usize;
        let count = self.outline.len();
        if index < count {
            Some([self.outline[index], self.outline[(index + 1) % count]])
        } else {
            self.inner_walls.get(index - count).copied()
        }
    }

    pub fn place_opening(&self, opening: Opening) -> Result<OpeningPlacement, OpeningFault> {
        let [a, b] = self.wall(opening.wall).ok_or(OpeningFault::Wall)?;
        if opening.floor >= self.floors {
            return Err(OpeningFault::Floor);
        }
        let clear_height = self.opening_height(opening.floor);
        let length = a.distance(b);
        let half = opening.size.x * 0.5;
        let past_start = opening.along - half;
        let before_end = length - opening.along - half;
        if !opening.size.is_finite()
            || !opening.along.is_finite()
            || !opening.sill.is_finite()
            || opening.size.min_element() <= 2.0 * CLEARANCE
            || opening.sill < 0.0
            || past_start < -CLEARANCE
            || before_end < -CLEARANCE
            || opening.sill + opening.size.y > clear_height + CLEARANCE
        {
            return Err(OpeningFault::Size);
        }
        let min = past_start.max(CLEARANCE);
        let max = (opening.along + half).min(length - CLEARANCE);
        let height = opening.size.y.min(clear_height - opening.sill - CLEARANCE);
        if max - min < CLEARANCE || height < CLEARANCE {
            return Err(OpeningFault::Size);
        }
        let along = (b - a) / length;
        let middle = a + along * ((min + max) * 0.5);
        let x = Vec3::new(along.x, 0.0, along.y);
        let rotation = Quat::from_mat3(&Mat3::from_cols(x, Vec3::Y, x.cross(Vec3::Y)));
        Ok(OpeningPlacement {
            position: point(
                middle.to_array(),
                opening.floor as f32 * self.height + opening.sill,
            ),
            rotation,
            size: Vec2::new(max - min, height),
        })
    }

    pub fn slab_depth(&self) -> f32 {
        self.thickness.min(self.height * 0.2)
    }

    fn clear_height(&self, floor: u32) -> f32 {
        if floor + 1 == self.floors && self.roof.style == crate::RoofStyle::None {
            self.height
        } else {
            self.height - self.slab_depth()
        }
    }

    fn roof_overlap(&self) -> f32 {
        self.thickness * 0.6
    }

    fn opening_height(&self, floor: u32) -> f32 {
        if floor + 1 == self.floors && self.roof.style != RoofStyle::None {
            let bottom = floor as f32 * self.height;
            roof::base_height(
                self.floors as f32 * self.height,
                self.slab_depth(),
                self.roof_overlap(),
            ) - bottom
        } else {
            self.clear_height(floor)
        }
    }

    fn cutter(&self, placement: OpeningPlacement) -> CsgOperand {
        let mut mesh = BlockSpec {
            shape: BlockShape::Box,
            size: Vec3::new(
                placement.size.x,
                placement.size.y + CLEARANCE,
                self.thickness + 0.02,
            ),
        }
        .mesh();
        for slot in &mut mesh.slots {
            slot.name = "Inner".into();
        }
        // A door must pass through the bottom of the wall. The slab still provides its threshold.
        let center = placement.position + Vec3::Y * (placement.size.y - CLEARANCE) * 0.5;
        CsgOperand {
            name: "opening".into(),
            operation: CsgOperation::Subtract,
            mesh,
            transform: Affine3A::from_rotation_translation(placement.rotation, center),
        }
    }

    fn layout(&self) -> Result<Layout, PlanError> {
        if self.outline.len() + self.inner_walls.len() > MAX_WALLS
            || self.openings.len() > MAX_OPENINGS
        {
            return Err(PlanError::Limit);
        }
        for (in_range, why) in [
            ((0.1..=100.0).contains(&self.height), PlanError::Height),
            (
                (0.005..=20.0).contains(&self.thickness),
                PlanError::Thickness,
            ),
            ((1..=MAX_FLOORS).contains(&self.floors), PlanError::Floors),
            (
                (1.0..=80.0).contains(&self.roof.pitch),
                PlanError::RoofPitch,
            ),
            (
                (0.0..=20.0).contains(&self.roof.overhang),
                PlanError::RoofOverhang,
            ),
            (
                (0.01..=2.0).contains(&self.roof.thickness),
                PlanError::RoofThickness,
            ),
        ] {
            if !in_range {
                return Err(why);
            }
        }
        let outline = self
            .outline
            .iter()
            .map(|p| p.to_array())
            .collect::<Vec<_>>();
        if !simple(&self.outline) || area(&outline).abs() < CLEARANCE {
            return Err(PlanError::Outline);
        }
        let style =
            StrokeStyle::new(self.thickness).line_join(LineJoin::Miter(35_f32.to_radians()));
        let wall_band = outline.stroke(style, true);
        let footprint = overlay(&vec![vec![outline.clone()]], &wall_band, OverlayRule::Union);
        let mut bands = wall_band;
        for (index, wall) in self.inner_walls.iter().enumerate() {
            if !valid_wall(&outline, *wall) {
                return Err(PlanError::InnerWall(index));
            }
            let style = StrokeStyle::new(self.thickness)
                .start_cap(LineCap::Square)
                .end_cap(LineCap::Square);
            bands.extend(wall.map(|p| p.to_array()).stroke(style, false));
        }
        let walls = overlay(
            &overlay(&bands, &Vec::new(), OverlayRule::Subject),
            &footprint,
            OverlayRule::Intersect,
        );
        let rooms = overlay(&vec![vec![outline]], &walls, OverlayRule::Difference);
        if rooms.is_empty() {
            return Err(PlanError::NoRoom);
        }
        Ok(Layout {
            walls,
            footprint,
            rooms,
        })
    }

    fn slab(&self, layout: &Layout, floor: u32) -> Shapes {
        let mut slab = layout.footprint.clone();
        if floor == 0 {
            return slab;
        }
        for hole in self
            .stairwells
            .iter()
            .filter(|hole| hole.floor == floor && simple(&hole.corners))
        {
            let cutter = vec![vec![hole.corners.map(|p| p.to_array()).to_vec()]];
            slab = overlay(&slab, &cutter, OverlayRule::Difference);
        }
        slab
    }
}

fn overlay(subject: &Shapes, clip: &Shapes, rule: OverlayRule) -> Shapes {
    let oriented = |shapes: &Shapes| {
        let mut result = shapes.clone();
        for shape in &mut result {
            for (index, contour) in shape.iter_mut().enumerate() {
                if (area(contour) > 0.0) != (index == 0) {
                    contour.reverse();
                }
            }
        }
        result
    };
    FloatOverlay::with_subj_and_clip(&oriented(subject), &oriented(clip))
        .overlay(rule, FillRule::NonZero)
}

fn simple(contour: &[Vec2]) -> bool {
    if contour.len() < 3
        || contour
            .iter()
            .any(|v| !v.is_finite() || v.abs().max_element() > 10_000.0)
    {
        return false;
    }
    let sides = edges(contour).collect::<Vec<_>>();
    sides.iter().enumerate().all(|(i, &(&a, &b))| {
        let c = *sides[(i + 1) % sides.len()].1;
        let back = (a - b).normalize_or_zero();
        let forward = (c - b).normalize_or_zero();
        a.distance(b) > CLEARANCE
            && back.dot(forward) < 0.99999
            && sides
                .iter()
                .enumerate()
                .skip(i + 2)
                .filter(|&(j, _)| i != 0 || j + 1 != sides.len())
                .all(|(_, &(&c, &d))| !intersect(a, b, c, d))
    })
}

fn intersect(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let gap = a.min(b).max(c.min(d)) - a.max(b).min(c.max(d));
    if gap.max_element() > CLEARANCE {
        return false;
    }
    let side = |a: Vec2, b: Vec2, p: Vec2| (b - a).perp_dot(p - a);
    side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0
}

fn valid_wall(outline: &[[f32; 2]], [a, b]: [Vec2; 2]) -> bool {
    if !a.is_finite()
        || !b.is_finite()
        || a.distance(b) <= CLEARANCE
        || !inside(outline, a.lerp(b, 0.5))
    {
        return false;
    }
    edges(outline).all(|(&c, &d)| {
        let c = Vec2::from_array(c);
        let d = Vec2::from_array(d);
        let edge = d - c;
        let on = |at: Vec2| {
            let distance = (at - c).dot(edge) / edge.length_squared();
            c.lerp(d, distance.clamp(0.0, 1.0)).distance(at) <= CLEARANCE
        };
        on(a) || on(b) || !intersect(a, b, c, d)
    }) && [a, b].into_iter().all(|at| {
        inside(outline, at)
            || edges(outline).any(|(&p, &q)| {
                let p = Vec2::from_array(p);
                let q = Vec2::from_array(q);
                let t = (at - p).dot(q - p) / p.distance_squared(q);
                p.lerp(q, t.clamp(0.0, 1.0)).distance(at) <= CLEARANCE
            })
    })
}

fn room_list(shapes: &Shapes, floors: u32) -> Vec<Room> {
    let mut shapes = shapes.iter().collect::<Vec<_>>();
    let corner = |shape: &mesh::Shape| {
        shape[0]
            .iter()
            .copied()
            .min_by(order_point)
            .unwrap_or_default()
    };
    fn order_point(a: &[f32; 2], b: &[f32; 2]) -> std::cmp::Ordering {
        a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1]))
    }
    shapes.sort_by(|a, b| order_point(&corner(a), &corner(b)));
    let mut rooms = Vec::new();
    for floor in 0..floors {
        for (index, shape) in shapes.iter().enumerate() {
            let [outer, holes @ ..] = shape.as_slice() else {
                continue;
            };
            let area = area(outer).abs() - holes.iter().map(|hole| area(hole).abs()).sum::<f32>();
            let points =
                |ring: &Vec<[f32; 2]>| ring.iter().copied().map(Vec2::from_array).collect();
            rooms.push(Room {
                name: format!("Room {}", index + 1),
                floor,
                area,
                outline: points(outer),
                holes: holes.iter().map(points).collect(),
            });
        }
    }
    rooms
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RoofStyle;
    use glam::Vec3Swizzles;

    fn plan() -> FloorPlan {
        let outline = [
            [0.0, 0.0],
            [8.0, 0.0],
            [8.0, 4.0],
            [5.0, 4.0],
            [5.0, 7.0],
            [0.0, 7.0],
        ]
        .map(Vec2::from_array)
        .to_vec();
        FloorPlan {
            outline,
            inner_walls: vec![[Vec2::new(3.0, 0.0), Vec2::new(3.0, 7.0)]],
            height: 3.0,
            thickness: 0.2,
            floors: 2,
            openings: Vec::new(),
            stairwells: Vec::new(),
            roof: Roof {
                style: RoofStyle::None,
                ..Roof::default()
            },
        }
    }

    #[test]
    fn l_shaped_house_has_two_rooms_per_floor_with_wall_thickness_taken_out() {
        let plan = plan();
        let building = plan.build().unwrap();
        building.mesh.validate().unwrap();
        assert_eq!(building.rooms.len(), 4);
        let [left, right, ..] = building.rooms.as_slice() else {
            unreachable!()
        };
        assert!((left.area - 2.8 * 6.8).abs() < 0.01, "{}", left.area);
        assert!((left.area + right.area - 42.68).abs() < 0.02);
        assert_eq!(building.rooms[2].floor, 1);
        assert_eq!(building.rooms[2].name, left.name);
    }

    #[test]
    fn a_door_has_no_triangles_across_the_hole_and_moves_with_the_wall() {
        let mut plan = plan();
        plan.openings.push(Opening {
            wall: 0,
            along: 2.0,
            size: Vec2::new(1.0, 2.0),
            sill: 0.0,
            floor: 0,
        });
        let building = plan.build().unwrap();
        let door = building.openings[0].as_ref().unwrap().position;
        assert_eq!(door, Vec3::new(2.0, 0.0, 0.0));
        assert!(building.mesh.indices.iter().all(|triangle| {
            let [a, b, c] = triangle.map(|i| building.mesh.positions[i as usize]);
            let p = Vec3::new(2.0, 1.0, 0.0);
            if (b - a).cross(c - a).z.abs() < 1e-6 || [a, b, c].iter().any(|q| q.z.abs() > 0.11) {
                return true;
            }
            let point = |q: Vec3| Vec2::new(q.x, q.y);
            [a, b, c]
                .iter()
                .cycle()
                .zip([b, c, a].iter())
                .any(|(&a, &b)| {
                    let t = (point(b) - point(a)).perp_dot(point(p) - point(a));
                    t < -1e-5
                })
                && [a, b, c]
                    .iter()
                    .cycle()
                    .zip([b, c, a].iter())
                    .any(|(&a, &b)| {
                        let t = (point(b) - point(a)).perp_dot(point(p) - point(a));
                        t > 1e-5
                    })
        }));
        plan.outline[0].y -= 1.0;
        plan.outline[1].y -= 1.0;
        assert_eq!(
            plan.place_opening(plan.openings[0]).unwrap().position,
            door - Vec3::Z
        );
    }

    #[test]
    fn only_the_part_of_a_stairwell_over_a_slab_is_cut() {
        let mut plan = plan();
        let well = |lo: Vec2, hi: Vec2| Stairwell {
            floor: 1,
            corners: [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)],
        };
        let inside_well = well(Vec2::new(1.0, 1.0), Vec2::new(2.0, 3.0));
        let outside_well = well(Vec2::splat(30.0), Vec2::splat(34.0));
        let partial_well = well(Vec2::new(-1.0, 4.0), Vec2::new(0.7, 5.0));
        plan.stairwells = vec![inside_well, outside_well, partial_well];
        let layout = plan.layout().unwrap();
        let over_floor = |shapes: &Shapes, point| {
            shapes.iter().any(|shape| {
                inside(&shape[0], point) && !shape[1..].iter().any(|hole| inside(hole, point))
            })
        };
        let slab = plan.slab(&layout, 1);
        assert!(!over_floor(&slab, Vec2::new(1.5, 2.0)));
        assert!(!over_floor(&slab, Vec2::new(0.3, 4.5)));
        assert!(over_floor(&slab, Vec2::new(1.0, 4.5)));
        assert!(over_floor(&plan.slab(&layout, 0), Vec2::new(1.5, 2.0)));
        plan.stairwells.remove(1);
        let size = |shapes: &Shapes| {
            shapes
                .iter()
                .flat_map(|shape| shape.iter())
                .map(|contour| area(contour))
                .sum::<f32>()
        };
        assert!((size(&slab) - size(&plan.slab(&layout, 1))).abs() < 0.001);
        plan.build().unwrap().mesh.validate().unwrap();
    }

    #[test]
    fn the_highest_top_floor_opening_clears_the_roof() {
        let mut plan = plan();
        plan.roof.style = RoofStyle::Gable;
        let floor = plan.floors - 1;
        let height = plan.opening_height(floor);
        let opening = Opening {
            wall: 0,
            along: 2.0,
            size: Vec2::new(1.0, height),
            sill: 0.0,
            floor,
        };
        assert!(
            plan.place_opening(Opening {
                size: Vec2::new(1.0, height + 0.02),
                ..opening
            })
            .is_err()
        );
        plan.openings.push(opening);
        let building = plan.build().unwrap();
        let placed = building.openings[0].as_ref().unwrap();
        let ray = Vec2::new(placed.position.x, placed.position.y + placed.size.y - 0.005);
        let hits_front_wall = |[a, b, c]: [Vec3; 3]| {
            let flat = |p: Vec3| Vec2::new(p.x, p.y);
            let (u, v, travel) = (flat(b - a), flat(c - a), ray - flat(a));
            let dots = u.perp_dot(v);
            if dots.abs() < 1e-7 {
                return false;
            }
            let (s, t) = (travel.perp_dot(v) / dots, u.perp_dot(travel) / dots);
            let z = a.z + s * (b.z - a.z) + t * (c.z - a.z);
            s >= 0.0 && t >= 0.0 && s + t <= 1.0 && z.abs() <= 1.0
        };
        assert!(!building.mesh.indices.iter().any(|triangle| {
            hits_front_wall(triangle.map(|i| building.mesh.positions[i as usize]))
        }));
    }

    #[test]
    fn hip_roofs_on_square_and_oblong_plans_are_closed_solids() {
        let mut plan = plan();
        plan.roof.style = RoofStyle::Hip;
        plan.inner_walls.clear();
        for length in [5.0, 9.0] {
            plan.outline = vec![
                Vec2::ZERO,
                Vec2::X * length,
                Vec2::new(length, 5.0),
                Vec2::Y * 5.0,
            ];
            let building = plan.build().unwrap();
            assert_eq!(building.roof_fault, None);
            let solid = plan.solid().unwrap();
            let faces = crate::PolygonMesh::from_triangles(&solid).unwrap();
            faces.validate().unwrap();
        }
    }

    #[test]
    fn the_gable_follows_the_wall_plane_and_the_roof_overhang_has_its_own_depth() {
        let mut plan = plan();
        plan.inner_walls.clear();
        plan.outline = vec![Vec2::ZERO, Vec2::new(8.0, 0.0), Vec2::new(8.0, 4.0), Vec2::new(0.0, 4.0)];
        let height = plan.height * plan.floors as f32;
        assert_eq!(plan.roof.thickness, 0.18);
        for style in [RoofStyle::Flat, RoofStyle::Gable, RoofStyle::Hip] {
            plan.roof.style = style;
            let building = plan.build().unwrap();
            assert_eq!(building.roof_fault, None, "{style:?}");
            let mesh = &building.mesh;
            let mut hits: Vec<_> = mesh.indices.iter().zip(&mesh.triangle_slots).filter_map(|(triangle, &slot)| {
                let [a, b, c] = triangle.map(|i| mesh.positions[i as usize]);
                let (u, v, ray) = ((b - a).xz(), (c - a).xz(), Vec2::new(3.19, -0.31) - a.xz());
                let area = u.perp_dot(v);
                if area.abs() < 1e-7 {
                    return None;
                }
                let (s, t) = (ray.perp_dot(v) / area, u.perp_dot(ray) / area);
                (s >= 0.0 && t >= 0.0 && s + t <= 1.0).then(|| {
                    (a.y + s * (b.y - a.y) + t * (c.y - a.y), mesh.slots[slot as usize].name.as_str())
                })
            }).collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let [(underside, "Trim"), (top, "Roof")] = hits.as_slice() else {
                panic!("{style:?} eave has these surfaces: {hits:?}");
            };
            assert!((top - underside - plan.roof.thickness).abs() < 0.001, "{style:?}: {hits:?}");
            let solid = plan.solid().unwrap();
            if style == RoofStyle::Gable {
                let mut gable_faces = 0;
                for (triangle, &slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
                    let [a, b, c] = triangle.map(|i| mesh.positions[i as usize]);
                    if mesh.slots[slot as usize].name == "Outer" && a.y.max(b.y).max(c.y) > height + 0.4 {
                        let on_end = |x: f32| [a, b, c].iter().all(|p| (p.x - x).abs() < 0.001);
                        assert!(on_end(-0.1) || on_end(8.1), "gable wall off the wall plane: {a:?}, {b:?}, {c:?}");
                        gable_faces += 1;
                    }
                }
                assert!(gable_faces >= 2);
            }
            solid.validate().unwrap();
            let editable = plan.editable_parts().unwrap_or_else(|why| panic!("{style:?}: {why}"));
            editable.roof.unwrap().validate().unwrap();
        }
    }

    #[test]
    fn pitched_roof_rows_keep_their_spacing_through_valleys_at_every_yaw() {
        for degrees in [0.0f32, 17.0, 45.0, 90.0] {
            let mut plan = plan();
            plan.roof.style = RoofStyle::Gable;
            let turn = Vec2::from_angle(degrees.to_radians());
            for point in plan.outline.iter_mut().chain(plan.inner_walls.iter_mut().flatten()) {
                *point = turn.rotate(*point);
            }
            let building = plan.build().unwrap();
            assert_eq!(building.roof_fault, None, "{degrees} degrees");
            let mesh = &building.mesh;
            let eave = plan.height * plan.floors as f32 + plan.slab_depth();
            let rise = plan.roof.pitch.to_radians().sin();
            let mut triangles = 0;
            for (triangle, &slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
                if mesh.slots[slot as usize].name != "Roof" {
                    continue;
                }
                triangles += 1;
                for &index in triangle {
                    let index = index as usize;
                    let expected = (mesh.positions[index].y - eave) / rise;
                    assert!((mesh.uvs[index].y - expected).abs() < 0.001, "{degrees} degrees");
                }
            }
            assert!(triangles > 4, "both arms of the L have slate");
        }
    }

    #[test]
    fn invalid_opening_keeps_its_index_and_other_openings_keep_working() {
        let mut plan = plan();
        let door = Opening {
            wall: 0,
            along: 2.0,
            size: Vec2::new(1.0, 2.0),
            sill: 0.0,
            floor: 0,
        };
        plan.openings.extend([Opening { wall: 12, ..door }, door]);
        let building = plan.build().unwrap();
        assert_eq!(building.openings[0], Err(OpeningFault::Wall));
        assert!(building.openings[1].is_ok());
    }

    #[test]
    fn the_whole_house_becomes_an_editable_closed_mesh() {
        let mut plan = plan();
        plan.roof.style = RoofStyle::Gable;
        plan.openings.push(Opening {
            wall: 0,
            along: 2.0,
            size: Vec2::new(1.0, 2.0),
            sill: 0.0,
            floor: 0,
        });
        plan.solid().unwrap().validate().unwrap();
        let editable = plan.editable_parts().unwrap();
        assert_eq!(editable.storeys.len(), plan.floors as usize);
        for floor in &editable.storeys {
            floor.validate().unwrap();
            assert!(!floor.faces.iter().any(|face| floor.materials[face.material as usize] == "Roof"));
        }
        let roof = editable.roof.unwrap();
        roof.validate().unwrap();
        assert!(roof.faces.iter().any(|face| roof.materials[face.material as usize] == "Roof"));
    }

    #[test]
    fn a_door_threshold_and_its_floor_share_one_plane_in_the_solid() {
        let mut plan = plan();
        plan.openings.push(Opening {
            wall: 0, along: 2.0, size: Vec2::new(1.0, 2.0), sill: 0.0, floor: 0,
        });
        let solid = plan.solid().unwrap();
        let floor = |xz: Vec2| {
            solid.indices.iter().filter_map(|indices| {
                let [a, b, c] = indices.map(|i| solid.positions[i as usize]);
                let (u, v, hit) = ((b - a).xz(), (c - a).xz(), xz - a.xz());
                let area = u.perp_dot(v);
                if area.abs() < 1e-8 {
                    return None;
                }
                let (s, t) = (hit.perp_dot(v) / area, u.perp_dot(hit) / area);
                let height = a.y + s * (b.y - a.y) + t * (c.y - a.y);
                (s >= 0.0 && t >= 0.0 && s + t <= 1.0 && height < 0.1).then_some(height)
            }).reduce(f32::max)
        };
        assert_eq!(floor(Vec2::new(2.01, -0.031)), Some(0.0));
        assert_eq!(floor(Vec2::new(2.01, 0.27)), Some(0.0));
    }

    fn slanted_plans() -> impl Iterator<Item = (&'static str, Vec2, FloorPlan, Option<RoofFault>)> {
        [Vec2::ZERO, Vec2::splat(60.0), Vec2::splat(2_000.0)].into_iter().flat_map(|offset| {
            let turned = [("17-degree L plan", 17.0_f32), ("45-degree L plan", 45.0)]
                .into_iter().map(move |(name, degrees)| {
                    let mut plan = plan();
                    let turn = Vec2::from_angle(degrees.to_radians());
                    for point in plan.outline.iter_mut().chain(plan.inner_walls.iter_mut().flatten()) {
                        *point = turn.rotate(*point) + offset;
                    }
                    plan.roof.style = RoofStyle::Gable;
                    plan.openings.extend([
                        Opening { wall: 0, along: 2.0, size: Vec2::new(1.0, 2.0), sill: 0.0, floor: 0 },
                        Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 0 },
                        Opening { wall: 2, along: 1.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 1 },
                    ]);
                    (name, offset, plan, None)
                });

            let mut chamfered = plan();
            chamfered.outline = [[0.0, 0.0], [8.0, 0.0], [8.0, 4.0], [6.0, 6.0], [0.0, 6.0]]
                .map(|point| Vec2::from_array(point) + offset).to_vec();
            chamfered.inner_walls.clear();
            chamfered.roof.style = RoofStyle::Gable;
            chamfered.openings.push(Opening {
                wall: 2, along: 1.45, size: Vec2::new(1.2, 1.0), sill: 0.85, floor: 1,
            });

            let mut partition = plan();
            partition.outline = [[0.0, 0.0], [8.0, 0.0], [8.0, 6.0], [0.0, 6.0]]
                .map(|point| Vec2::from_array(point) + offset).to_vec();
            partition.inner_walls = vec![[Vec2::new(2.0, 0.0) + offset, Vec2::new(8.0, 3.464) + offset]];
            partition.roof.style = RoofStyle::Gable;
            partition.openings.push(Opening {
                wall: 4, along: 3.2, size: Vec2::new(1.15, 2.0), sill: 0.0, floor: 0,
            });

            let mut slanted_first = chamfered.clone();
            slanted_first.outline.rotate_left(2);
            slanted_first.openings[0].wall = 0;

            turned.chain([
                ("chamfered exterior", offset, chamfered, Some(RoofFault::Angles)),
                ("slanted first wall", offset, slanted_first, Some(RoofFault::Angles)),
                ("30-degree partition", offset, partition, None),
            ])
        })
    }

    #[test]
    fn slanted_walls_keep_their_openings_and_collision() {
        for (name, offset, plan, roof_fault) in slanted_plans() {
            let built = plan.build().unwrap_or_else(|why| panic!("building for {name} at {offset}: {why}"));
            assert_eq!(built.roof_fault, roof_fault, "{name} at {offset}");
            assert!(built.mesh.triangle_slots.contains(&mesh::ROOF), "{name} at {offset} has a roof");
            let solid = plan.solid().unwrap_or_else(|why| panic!("solid for {name} at {offset}: {why}"));
            solid.validate().unwrap();
            let hits = |center: Vec3, normal: Vec3| {
                let start = center - normal;
                let step = normal * 2.0;
                solid.indices.iter().any(|triangle| {
                    let points = triangle.map(|i| solid.positions[i as usize]);
                    let [a, b, c] = points;
                    let plane = (b - a).cross(c - a).normalize_or_zero();
                    let toward = step.dot(plane);
                    if toward.abs() < 1e-6 {
                        return false;
                    }
                    let along = (a - start).dot(plane) / toward;
                    let hit = start + step * along;
                    (0.0..=1.0).contains(&along)
                        && mesh::edges(&points).all(|(&u, &v)| (v - u).cross(hit - u).dot(plane) >= -1e-6)
                })
            };
            for opening in built.openings {
                let placed = opening.unwrap_or_else(|why| panic!("opening for {name} at {offset}: {why:?}"));
                let center = placed.position + Vec3::Y * (placed.size.y * 0.5);
                let normal = placed.rotation * Vec3::Z * 0.3;
                let beside = placed.rotation * Vec3::X * (placed.size.x * 0.5 + 0.12);
                assert!(!hits(center, normal), "opening is blocked for {name} at {offset}");
                assert!(hits(center + beside, normal), "wall is missing for {name} at {offset}");
            }
        }
    }

    #[test]
    fn slanted_walls_only_convert_to_valid_editable_faces() {
        for (name, offset, plan, _) in slanted_plans() {
            match plan.editable_parts() {
                Ok(parts) => {
                    for part in parts.storeys.iter().chain(parts.roof.iter()) {
                        part.validate().unwrap();
                    }
                }
                Err(PlanEditError::Roof(why @ (EditError::Intersection | EditError::Face))
                    | PlanEditError::Storey { why: why @ (EditError::Intersection | EditError::Face), .. }) => {
                    // The rendered surface and collision are still valid. Keep the source plan
                    // if the stricter polygon editor can't represent its faces safely.
                    let must_convert = (name == "17-degree L plan" && offset == Vec2::splat(60.0))
                        || (name == "30-degree partition" && offset == Vec2::ZERO);
                    assert!(!must_convert, "{name} at {offset} used to convert: {why}");
                    eprintln!("{name} at {offset} keeps its floor plan: {why}");
                }
                Err(why) => panic!("unexpected result converting {name} at {offset}: {why}"),
            }
        }
    }

    #[test]
    fn moving_the_first_corner_keeps_the_floor_texture_in_the_plan_frame() {
        let tiled = |building: Building| {
            let mesh = building.mesh;
            mesh.indices.iter().zip(&mesh.triangle_slots)
                .filter(|(_, slot)| **slot == FLOOR)
                .flat_map(|(triangle, _)| triangle)
                .map(|&index| index as usize)
                .filter(|&i| mesh.normals[i].y.abs() > 0.9)
                .map(|i| (mesh.positions[i], mesh.uvs[i]))
                .collect::<Vec<_>>()
        };
        let mut plan = plan();
        plan.inner_walls.clear();
        let before = tiled(plan.build().unwrap());
        plan.outline[0] = Vec2::new(0.5, 0.25);
        let after = tiled(plan.build().unwrap());
        assert!(before.iter().chain(&after).all(|(p, uv)| uv.abs_diff_eq(p.xz(), 1e-5)));
        let shared = before.iter().filter_map(|(p, uv)| {
            after.iter().find(|(new, _)| new.abs_diff_eq(*p, 1e-4)).map(|(_, new_uv)| (uv, new_uv))
        }).collect::<Vec<_>>();
        assert!(!shared.is_empty(), "some floor corners are unchanged");
        assert!(shared.into_iter().all(|(uv, new_uv)| uv.abs_diff_eq(*new_uv, 1e-4)));
    }

    #[test]
    fn a_three_storey_plan_with_openings_and_a_roof_cooks_within_three_tenths() {
        let mut plan = plan();
        plan.floors = 3;
        plan.roof.style = RoofStyle::Gable;
        plan.openings.extend([
            Opening { wall: 0, along: 2.0, size: Vec2::new(1.0, 2.0), sill: 0.0, floor: 0 },
            Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 0 },
            Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 1 },
            Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 2 },
        ]);
        let mut timings = [0.0_f64; 5];
        for timing in &mut timings {
            let began = std::time::Instant::now();
            let building = plan.build().unwrap();
            *timing = began.elapsed().as_secs_f64() * 1000.0;
            assert!(building.openings.iter().all(Result::is_ok));
            assert!(building.roof_fault.is_none());
        }
        timings.sort_by(f64::total_cmp);
        let middle_ms = timings[timings.len() / 2];
        eprintln!("Three-storey L-shaped plan in {middle_ms:.2} ms (median)");
        assert!(middle_ms < 300.0);
    }

    #[test]
    fn pitched_roof_covers_both_arms_and_non_orthogonal_plan_has_a_flat_fallback() {
        let mut plan = plan();
        plan.roof.style = RoofStyle::Gable;
        let house = plan.build().unwrap();
        assert_eq!(house.roof_fault, None);
        let (_, high) = house.mesh.bounds().unwrap();
        assert!(high.y > 7.0);
        plan.outline[3].x -= 0.5;
        let house = plan.build().unwrap();
        assert_eq!(house.roof_fault, Some(RoofFault::Angles));
        let (_, high) = house.mesh.bounds().unwrap();
        assert!(high.y < 6.5);
    }
}
