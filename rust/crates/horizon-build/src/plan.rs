use glam::{Affine3A, Mat3, Quat, Vec2, Vec3};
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

use crate::mesh::{self, FLOOR, INNER, OUTER, Shapes, area, edges, inside, point};
use crate::{Roof, RoofFault, roof};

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
    #[error("height, thickness or floor count is out of range")]
    Dimensions,
    #[error("the plan has more than 256 walls or 512 openings")]
    Limit,
    #[error("inner wall {0} must have distinct endpoints inside the outline")]
    InnerWall(usize),
    #[error("the plan must leave space between its walls")]
    NoRoom,
    #[error("stairwell {0} must be inside a slab above the ground floor")]
    Stairwell(usize),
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

struct Layout {
    walls: Shapes,
    footprint: Shapes,
    rooms: Shapes,
}

impl FloorPlan {
    pub fn build(&self) -> Result<Building, PlanError> {
        self.build_inner(false)
    }

    /// A unified solid for breaking a building into chunks or turning it into editable faces.
    pub fn solid(&self) -> Result<TriMesh, PlanError> {
        Ok(self.build_inner(true)?.mesh)
    }

    fn build_inner(&self, join: bool) -> Result<Building, PlanError> {
        let layout = self.layout()?;
        let room_list = room_list(&layout.rooms, self.floors);
        let mut mesh = mesh::building_mesh();
        let mut pieces = Vec::new();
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
            let mut walls = mesh::building_mesh();
            mesh::extrude(&mut walls, &layout.walls, bottom, top, INNER, |mid| {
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
            pieces.push(walls);
            let slab = self.slab(&layout, floor)?;
            let mut slab_mesh = mesh::building_mesh();
            mesh::extrude(
                &mut slab_mesh,
                &slab,
                bottom - self.slab_depth() - if join { CLEARANCE } else { 0.0 },
                bottom + if join { CLEARANCE } else { 0.0 },
                FLOOR,
                |_| FLOOR,
            );
            pieces.push(slab_mesh);
        }
        let (roof, roof_fault) = roof::build(
            self.roof,
            &outline,
            &layout.footprint[0],
            self.height * self.floors as f32,
            self.slab_depth(),
            self.thickness * 0.6,
        );
        pieces.push(roof);
        if join {
            let mut parts = pieces.into_iter().filter(|mesh| !mesh.is_empty());
            let base = parts.next().ok_or(PlanError::NoRoom)?;
            let operands = parts
                .map(|mesh| CsgOperand {
                    name: "floor or roof".into(),
                    operation: CsgOperation::Union,
                    mesh,
                    transform: Affine3A::IDENTITY,
                })
                .collect::<Vec<_>>();
            mesh = csg::combine(&base, &operands)?;
        } else {
            for piece in pieces {
                mesh::append(&mut mesh, piece);
            }
        }
        Ok(Building {
            mesh,
            rooms: room_list,
            openings,
            roof_fault,
        })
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
            || opening.sill + opening.size.y > self.clear_height(opening.floor) + CLEARANCE
        {
            return Err(OpeningFault::Size);
        }
        let min = past_start.max(CLEARANCE);
        let max = (opening.along + half).min(length - CLEARANCE);
        let height = opening
            .size
            .y
            .min(self.clear_height(opening.floor) - opening.sill - CLEARANCE);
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
        if !(0.1..=100.0).contains(&self.height)
            || !(0.005..=20.0).contains(&self.thickness)
            || !(1..=MAX_FLOORS).contains(&self.floors)
            || !(1.0..=80.0).contains(&self.roof.pitch)
            || !(0.0..=20.0).contains(&self.roof.overhang)
        {
            return Err(PlanError::Dimensions);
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

    fn slab(&self, layout: &Layout, floor: u32) -> Result<Shapes, PlanError> {
        let mut slab = layout.footprint.clone();
        for (index, hole) in self.stairwells.iter().enumerate() {
            if hole.floor == 0 || hole.floor >= self.floors {
                return Err(PlanError::Stairwell(index));
            }
            if hole.floor != floor {
                continue;
            }
            if !simple(&hole.corners)
                || !hole
                    .corners
                    .iter()
                    .all(|&p| inside(&layout.footprint[0][0], p))
            {
                return Err(PlanError::Stairwell(index));
            }
            let cutter = vec![vec![hole.corners.map(|p| p.to_array()).to_vec()]];
            slab = overlay(&slab, &cutter, OverlayRule::Difference);
        }
        Ok(slab)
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
        let solid = plan.solid().unwrap();
        let polygons = crate::PolygonMesh::from_triangles(&solid).unwrap();
        polygons.validate().unwrap();
        assert!(polygons.faces.iter().any(|face| polygons.materials[face.material as usize] == "Roof"));
    }

    #[test]
    fn a_two_storey_plan_with_openings_and_a_roof_cooks_within_three_tenths() {
        let mut plan = plan();
        plan.roof.style = RoofStyle::Gable;
        plan.openings.extend([
            Opening { wall: 0, along: 2.0, size: Vec2::new(1.0, 2.0), sill: 0.0, floor: 0 },
            Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 0 },
            Opening { wall: 0, along: 4.5, size: Vec2::new(1.0, 0.9), sill: 0.8, floor: 1 },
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
        eprintln!("Two-storey L-shaped plan in {middle_ms:.2} ms (median)");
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
