use glam::{Affine3A, Vec2, Vec3, Vec3Swizzles};
use horizon_blockout3d::csg::{self, CsgOperand, CsgOperation};
use horizon_mesh3d::TriMesh;
use i_overlay::mesh::float::{
    outline::offset::OutlineOffset,
    style::{LineJoin, OutlineStyle},
};

use crate::mesh::{self, OUTER, ROOF, Shape, TRIM, edges, face, inside, point};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RoofStyle {
    None,
    #[default]
    Flat,
    Gable,
    Hip,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Roof {
    pub style: RoofStyle,
    pub pitch: f32,
    pub overhang: f32,
    /// Vertical depth at the edge of the roof, in metres.
    #[serde(default = "default_thickness")]
    pub thickness: f32,
}

const fn default_thickness() -> f32 {
    0.18
}

impl Default for Roof {
    fn default() -> Self {
        Self {
            style: RoofStyle::Flat,
            pitch: 35.0,
            overhang: 0.4,
            thickness: default_thickness(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoofFault {
    #[error("a pitched roof needs right angles in the outline")]
    Angles,
    #[error("the roof has too many intersecting sections")]
    Complexity,
    #[error("the roof sections could not be joined")]
    Join,
}

const EPS: f32 = 0.001;
const MAX_SECTIONS: usize = 32;

pub(crate) fn base_height(height: f32, thickness: f32, overlap: f32) -> f32 {
    height - thickness - overlap
}

/// The base of the roof overlaps the highest walls. Returns a flat roof and a diagnostic if a
/// pitched roof cannot be made.
pub(crate) fn build(
    spec: Roof,
    outline: &[[f32; 2]],
    footprint: &Shape,
    height: f32,
    thickness: f32,
    overlap: f32,
    texture: &mesh::WallFrame,
) -> (TriMesh, Option<RoofFault>) {
    if spec.style == RoofStyle::None {
        return (mesh::building_mesh(), None);
    }
    let base = base_height(height, thickness, overlap);
    let eave = (height + thickness).max(base + spec.thickness + 3.0 * EPS);
    let flat = |fault| {
        let offset =
            |distance| OutlineStyle::new(distance).line_join(LineJoin::Miter(35_f32.to_radians()));
        let mut roof = mesh::building_mesh();
        mesh::extrude(
            &mut roof,
            &footprint.outline(&offset(spec.overhang.max(EPS))),
            base,
            eave,
            ROOF,
            texture,
            |_, _| TRIM,
        );
        for (triangle, slot) in roof.indices.iter().zip(&mut roof.triangle_slots) {
            if roof.normals[triangle[0] as usize].y < 0.0 {
                *slot = TRIM;
            }
        }
        let mut below = mesh::building_mesh();
        mesh::extrude(
            &mut below,
            &footprint.outline(&offset(spec.overhang.max(EPS) + 2.0 * EPS)),
            base - 2.0 * EPS,
            eave - spec.thickness,
            TRIM,
            texture,
            |_, _| TRIM,
        );
        match recess_eaves(&roof, &below, footprint, texture) {
            Ok(roof) => (roof, fault),
            Err(_) => (roof, Some(RoofFault::Join)),
        }
    };
    if spec.style == RoofStyle::Flat {
        return flat(None);
    }

    let Some((frame, local)) = axes(outline) else {
        return flat(Some(RoofFault::Angles));
    };
    let Some(rects) = rectangles(&local) else {
        return flat(Some(RoofFault::Complexity));
    };
    let pitch = spec.pitch.to_radians().tan();
    let margin = spec.overhang + overlap;
    // Stagger overlapping bottoms for the union without lowering any into openings.
    let stagger = EPS.min(overlap * 0.5 / MAX_SECTIONS as f32);
    if rects.is_empty() {
        return flat(Some(RoofFault::Angles));
    }
    let pitched = || {
        let margin = Vec2::splat(margin);
        let mut sections = rects.iter().enumerate().map(|(index, &(low, high))| {
            let roof = Section {
                low: low - margin,
                high: high + margin,
                base: base + index as f32 * stagger,
                eave,
                pitch,
            };
            roof.mesh(spec.style, frame, texture, ROOF)
        });
        let first = sections.next().expect("one or more sections");
        let others: Vec<_> = sections
            .map(|mesh| operand("roof section", CsgOperation::Union, mesh))
            .collect();
        let roof = csg::combine(&first, &others)?;
        // Both surfaces use the same edge and ridge positions in plan. A second
        // envelope can leave sliver faces where its boundary crosses the first.
        let mut below = roof.clone();
        for point in &mut below.positions {
            point.y -= spec.thickness;
        }
        below.triangle_slots.fill(TRIM);
        recess_eaves(&roof, &below, footprint, texture)
    };
    match pitched() {
        Ok(mesh) => (mesh, None),
        Err(_) => flat(Some(RoofFault::Join)),
    }
}

fn operand(name: &str, operation: CsgOperation, mesh: TriMesh) -> CsgOperand {
    CsgOperand {
        name: name.into(),
        operation,
        mesh,
        transform: Affine3A::IDENTITY,
    }
}

/// Remove the volume below the overhang outside the wall plane. The footprint that protects the
/// space inside the wall supplies the exposed gable faces and uses the exterior wall material.
fn recess_eaves(
    roof: &TriMesh,
    below: &TriMesh,
    footprint: &Shape,
    texture: &mesh::WallFrame,
) -> Result<TriMesh, csg::CsgError> {
    let (low, high) = below
        .positions
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), vertex| {
            (low.min(vertex.y), high.max(vertex.y))
        });
    let mut walls = mesh::building_mesh();
    mesh::extrude(
        &mut walls,
        &vec![footprint.clone()],
        low - 1.0,
        high + 1.0,
        OUTER,
        texture,
        |_, _| OUTER,
    );
    let outside = match csg::combine(
        below,
        &[operand(
            "roof inside the walls",
            CsgOperation::Subtract,
            walls,
        )],
    ) {
        Ok(outside) => outside,
        Err(csg::CsgError::NothingLeft { .. }) => return Ok(roof.clone()),
        Err(why) => return Err(why),
    };
    csg::combine(
        roof,
        &[operand(
            "space under the overhang",
            CsgOperation::Subtract,
            outside,
        )],
    )
}

#[derive(Clone, Copy)]
struct Frame {
    x: Vec2,
    y: Vec2,
}

fn axes(outline: &[[f32; 2]]) -> Option<(Frame, Vec<[f32; 2]>)> {
    let a = Vec2::from_array(outline[0]);
    let b = Vec2::from_array(outline[1]);
    let x = (b - a).try_normalize()?;
    let frame = Frame {
        x,
        y: Vec2::new(-x.y, x.x),
    };
    let local = outline
        .iter()
        .map(|&p| {
            let p = Vec2::from_array(p);
            [p.dot(frame.x), p.dot(frame.y)]
        })
        .collect::<Vec<_>>();
    let orthogonal = edges(&local).all(|(&a, &b)| {
        (Vec2::from_array(a) - Vec2::from_array(b))
            .abs()
            .min_element()
            < EPS
    });
    orthogonal.then_some((frame, local))
}

/// The maximal rectangles cover the plan and overlap at its corners. The pitched solids can then
/// be joined without an artificial vertical gable where two rectangles meet inside the house.
fn rectangles(outline: &[[f32; 2]]) -> Option<Vec<(Vec2, Vec2)>> {
    let coordinate = |axis: usize| {
        let mut values = outline.iter().map(|p| p[axis]).collect::<Vec<_>>();
        values.sort_by(f32::total_cmp);
        values.dedup_by(|a, b| (*a - *b).abs() < EPS);
        values
    };
    let xs = coordinate(0);
    let ys = coordinate(1);
    let rows = ys
        .windows(2)
        .map(|ys| {
            xs.windows(2)
                .map(|xs| {
                    inside(
                        outline,
                        Vec2::new((xs[0] + xs[1]) * 0.5, (ys[0] + ys[1]) * 0.5),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    let mut rectangles = Vec::new();
    for top in 0..rows.len() {
        let mut common = vec![true; xs.len() - 1];
        for bottom in top..rows.len() {
            for (there, full) in common.iter_mut().zip(&rows[bottom]) {
                *there &= *full;
            }
            if !common.contains(&true) {
                break;
            }
            let mut left = 0;
            while left < common.len() {
                if !common[left] {
                    left += 1;
                    continue;
                }
                let right = common[left..]
                    .iter()
                    .position(|full| !full)
                    .map_or(common.len(), |gap| left + gap);
                let fits = |row: &[bool]| row[left..right].iter().all(|&full| full);
                let above = top > 0 && fits(&rows[top - 1]);
                let below = bottom + 1 < rows.len() && fits(&rows[bottom + 1]);
                if !above && !below {
                    rectangles.push((
                        Vec2::new(xs[left], ys[top]),
                        Vec2::new(xs[right], ys[bottom + 1]),
                    ));
                    if rectangles.len() > MAX_SECTIONS {
                        return None;
                    }
                }
                left = right;
            }
        }
    }
    Some(rectangles)
}

struct Section {
    low: Vec2,
    high: Vec2,
    base: f32,
    eave: f32,
    pitch: f32,
}

impl Section {
    fn mesh(
        &self,
        style: RoofStyle,
        frame: Frame,
        texture: &mesh::WallFrame,
        top_slot: u8,
    ) -> TriMesh {
        let size = self.high - self.low;
        let ridge_x = size.x >= size.y;
        let width = size.min_element();
        let center = (self.low + self.high) * 0.5;
        let inset = if style == RoofStyle::Hip {
            width * 0.5
        } else {
            0.0
        };
        let ridge = if ridge_x {
            [
                Vec2::new(self.low.x + inset, center.y),
                Vec2::new(self.high.x - inset, center.y),
            ]
        } else {
            [
                Vec2::new(center.x, self.low.y + inset),
                Vec2::new(center.x, self.high.y - inset),
            ]
        };
        let on_frame = |p: Vec2, y| point((frame.x * p.x + frame.y * p.y).to_array(), y);
        let corners = [
            self.low,
            Vec2::new(self.high.x, self.low.y),
            self.high,
            Vec2::new(self.low.x, self.high.y),
        ];
        let bottom = corners.map(|p| on_frame(p, self.base));
        let eaves = corners.map(|p| on_frame(p, self.eave));
        let ridge = ridge.map(|p| on_frame(p, self.eave + width * 0.5 * self.pitch));
        let face_center = on_frame(center, self.base + (self.eave - self.base) * 0.5);
        let mut mesh = mesh::building_mesh();
        roof_face(&mut mesh, &bottom, face_center, TRIM, self.eave, texture);
        for i in 0..4 {
            let j = (i + 1) % 4;
            let (first, second) = match (ridge_x, i) {
                (true, 0) | (false, 1) => (0, 1),
                (true, 2) | (false, 3) => (1, 0),
                (_, 0) | (true, 3) => (0, 0),
                _ => (1, 1),
            };
            roof_face(
                &mut mesh,
                &[bottom[i], bottom[j], eaves[j], eaves[i]],
                face_center,
                TRIM,
                self.eave,
                texture,
            );
            let mut slope = vec![eaves[i], eaves[j], ridge[second]];
            if ridge[first].distance_squared(ridge[second]) > EPS * EPS {
                slope.push(ridge[first]);
            }
            let slot = if style == RoofStyle::Gable && first == second {
                TRIM
            } else {
                top_slot
            };
            roof_face(&mut mesh, &slope, face_center, slot, self.eave, texture);
        }
        mesh
    }
}

fn roof_face(
    mesh: &mut TriMesh,
    points: &[Vec3],
    inside: Vec3,
    slot: u8,
    eave: f32,
    texture: &mesh::WallFrame,
) {
    let normal = (points[1] - points[0])
        .cross(points[2] - points[0])
        .normalize_or_zero();
    let normal = if normal.dot(points[0] - inside) < 0.0 {
        -normal
    } else {
        normal
    };
    let surface = texture.vector(normal);
    let u = Vec3::Y.cross(surface).try_normalize().unwrap_or(Vec3::X);
    let v = surface.cross(u);
    let rise = surface.xz().length();
    face(
        mesh,
        points,
        normal,
        |p| {
            let at = texture.position(p);
            // At a ridge or valley both slopes put the same height on the same row of tiles.
            let across = if slot == ROOF && rise > EPS {
                (p.y - eave) / rise
            } else {
                at.dot(v)
            };
            Vec2::new(at.dot(u), across)
        },
        (2..points.len() as u32).map(|i| [0, i - 1, i]),
        slot,
    );
}
