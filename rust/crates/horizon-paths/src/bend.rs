use glam::{Vec2, Vec3, Vec3Swizzles, Vec4};
use horizon_mesh3d::TriMesh;
use serde::{Deserialize, Serialize};

use crate::{Frame, PathError, TRIANGLE_LIMIT};

const MAX_TURN: f32 = 5.0_f32.to_radians();

/// The positive axis of a model that points along the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelAxis {
    X,
    Z,
}

impl ModelAxis {
    fn coordinates(self, value: Vec3) -> Vec3 {
        match self {
            Self::X => value,
            Self::Z => Vec3::new(value.z, value.y, -value.x),
        }
    }
}

/// Map one complete repeat of a model to these distances, in meters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bend {
    pub axis: ModelAxis,
    pub start: f32,
    pub end: f32,
}

/// Fill a section of the path with an integral number of model repeats along the whole path.
pub fn bend_repeated(
    model: &TriMesh,
    frames: &[Frame],
    length: f32,
    triangle_budget: usize,
) -> Result<TriMesh, PathError> {
    let (low, high) = model.bounds().ok_or(PathError::InvalidModel)?;
    let span = high - low;
    let (axis, span) = if span.x >= span.z {
        (ModelAxis::X, span.x)
    } else {
        (ModelAxis::Z, span.z)
    };
    if !span.is_finite() || span < 0.01 || !length.is_finite() || length <= 0.0 || frames.len() < 2
    {
        return Err(PathError::InvalidModel);
    }
    let count = (length / span).round().max(1.0) as usize;
    if count > TRIANGLE_LIMIT {
        return Err(PathError::TriangleLimit);
    }
    let width = length / count as f32;
    let from = frames[0].distance;
    let to = frames.last().unwrap().distance;
    let first = ((from / width).floor() as usize).saturating_sub(1);
    let last = ((to / width).ceil() as usize + 1).min(count);
    let mut result = TriMesh {
        slots: model.slots.clone(),
        ..TriMesh::default()
    };
    for repeat in first..last {
        let start = repeat as f32 * width;
        let end = if repeat + 1 == count {
            length
        } else {
            (repeat + 1) as f32 * width
        };
        if end < from || start > to {
            continue;
        }
        let part = bend(model, frames, Bend { axis, start, end })?;
        if result.indices.len() + part.indices.len() > triangle_budget {
            return Err(PathError::TriangleLimit);
        }
        let offset = result.positions.len() as u32;
        result.positions.extend(part.positions);
        result.normals.extend(part.normals);
        result.uvs.extend(part.uvs);
        result.indices.extend(
            part.indices
                .into_iter()
                .map(|face| face.map(|index| index + offset)),
        );
        result.triangle_slots.extend(part.triangle_slots);
        if let Some(colors) = part.colors {
            result.colors.get_or_insert_default().extend(colors);
        }
    }
    Ok(result)
}

/// Bend and clip one repeat to the section covered by `frames`.
///
/// Clipping at each station keeps triangles from bridging across bends. Additional stations
/// bound the rotation across a triangle to five degrees.
pub fn bend(model: &TriMesh, frames: &[Frame], settings: Bend) -> Result<TriMesh, PathError> {
    model.validate()?;
    if model.is_empty() || model.rig.is_some() || !model.influences.is_empty() {
        return Err(PathError::InvalidModel);
    }
    if frames.len() < 2
        || !(settings.start.is_finite()
            && settings.end.is_finite()
            && settings.start < settings.end)
    {
        return Err(PathError::InvalidInterval);
    }
    let coordinates = |value: Vec3| settings.axis.coordinates(value);
    let (low, high) = model.bounds().ok_or(PathError::InvalidModel)?;
    let low = coordinates(low).x;
    let span = coordinates(high).x - low;
    if !span.is_finite() || span <= 1e-5 {
        return Err(PathError::InvalidModel);
    }
    let scale = (settings.end - settings.start) / span;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(PathError::InvalidInterval);
    }
    let frames = subdivide(frames);
    let mut mesh = TriMesh {
        slots: model.slots.clone(),
        colors: model.colors.as_ref().map(|_| Vec::new()),
        ..TriMesh::default()
    };
    let vertex = |index: u32| {
        let index = index as usize;
        let position = coordinates(model.positions[index]);
        let normal = coordinates(model.normals[index]);
        Corner {
            distance: (settings.start + (position.x - low) * scale).min(settings.end),
            offset: position.yz(),
            normal: normal.with_x(normal.x / scale),
            uv: model.uvs[index],
            color: model.colors.as_ref().map_or(Vec4::ZERO, |colors| {
                Vec4::from_array(colors[index].map(f32::from))
            }),
        }
    };

    for (&triangle, &slot) in model.indices.iter().zip(&model.triangle_slots) {
        let corners = triangle.map(vertex);
        let low = corners
            .iter()
            .map(|corner| corner.distance)
            .fold(f32::INFINITY, f32::min);
        let high = corners
            .iter()
            .map(|corner| corner.distance)
            .fold(f32::NEG_INFINITY, f32::max);
        let first = frames
            .partition_point(|frame| frame.distance <= low)
            .saturating_sub(1);
        if low == high {
            // Give flat faces at a seam to the following section, and end caps to the preceding one.
            let end_cap = low == settings.end;
            let interval = if end_cap {
                frames
                    .partition_point(|frame| frame.distance < low)
                    .checked_sub(1)
            } else {
                Some(first)
            };
            if let Some(index) = interval
                && let Some(pair) = frames.get(index..index + 2)
                && (pair[0].distance..=pair[1].distance).contains(&low)
            {
                append(&mut mesh, &corners, [pair[0], pair[1]], slot)?;
            }
            continue;
        }
        for pair in frames[first..].windows(2) {
            if pair[0].distance >= high {
                break;
            }
            let mut clipped = [Corner::default(); 6];
            let count = clip(&corners, pair[0].distance, pair[1].distance, &mut clipped);
            if count < 3 {
                continue;
            }
            append(&mut mesh, &clipped[..count], [pair[0], pair[1]], slot)?;
        }
    }
    Ok(mesh)
}

fn subdivide(frames: &[Frame]) -> Vec<Frame> {
    let mut refined = vec![frames[0]];
    for pair in frames.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        let pieces = (from.rotation().angle_between(to.rotation()) / MAX_TURN).ceil() as u32;
        for index in 1..pieces {
            let distance =
                from.distance + (to.distance - from.distance) * (index as f32 / pieces as f32);
            if distance > refined.last().unwrap().distance && distance < to.distance {
                refined.push(from.between(to, distance));
            }
        }
        refined.push(to);
    }
    refined
}

#[derive(Clone, Copy, Default)]
struct Corner {
    distance: f32,
    offset: Vec2,
    normal: Vec3,
    uv: Vec2,
    color: Vec4,
}

impl Corner {
    fn crossing(self, other: Self, distance: f32) -> Self {
        let (a, b) = if self.distance <= other.distance {
            (self, other)
        } else {
            (other, self)
        };
        let part = (distance - a.distance) / (b.distance - a.distance);
        Self {
            distance,
            offset: a.offset.lerp(b.offset, part),
            normal: a.normal.lerp(b.normal, part),
            uv: a.uv.lerp(b.uv, part),
            color: a.color.lerp(b.color, part),
        }
    }
}

fn clip(input: &[Corner; 3], low: f32, high: f32, output: &mut [Corner; 6]) -> usize {
    let mut count = 0;
    for (&a, &b) in input.iter().zip(input.iter().cycle().skip(1)) {
        if (low..=high).contains(&a.distance) {
            output[count] = a;
            count += 1;
        }
        let planes = if a.distance < b.distance {
            [low, high]
        } else {
            [high, low]
        };
        for distance in planes {
            if a.distance.min(b.distance) < distance && distance < a.distance.max(b.distance) {
                output[count] = a.crossing(b, distance);
                count += 1;
            }
        }
    }
    count
}

fn append(
    mesh: &mut TriMesh,
    corners: &[Corner],
    frames: [Frame; 2],
    slot: u8,
) -> Result<(), PathError> {
    let base = mesh.positions.len() as u32;
    for corner in corners {
        let frame = frames[0].between(frames[1], corner.distance);
        let up = frame.up();
        mesh.positions
            .push(frame.center + up * corner.offset.x + frame.right * corner.offset.y);
        mesh.normals.push(
            (frame.tangent * corner.normal.x
                + up * corner.normal.y
                + frame.right * corner.normal.z)
                .normalize_or_zero(),
        );
        mesh.uvs.push(corner.uv);
        if let Some(colors) = &mut mesh.colors {
            colors.push(corner.color.to_array().map(|channel| channel.round() as u8));
        }
    }
    let before = mesh.indices.len();
    let p = |index| mesh.positions[index as usize];
    for index in base + 1..base + corners.len() as u32 - 1 {
        if (p(index) - p(base))
            .cross(p(index + 1) - p(base))
            .length_squared()
            > 1e-18
        {
            if mesh.indices.len() == TRIANGLE_LIMIT {
                return Err(PathError::TriangleLimit);
            }
            mesh.indices.push([base, index, index + 1]);
            mesh.triangle_slots.push(slot);
        }
    }
    if mesh.indices.len() == before {
        mesh.positions.truncate(base as usize);
        mesh.normals.truncate(base as usize);
        mesh.uvs.truncate(base as usize);
        if let Some(colors) = &mut mesh.colors {
            colors.truncate(base as usize);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use glam::Vec2;
    use horizon_mesh3d::MaterialSlot;

    use super::*;
    use crate::Frames;

    #[test]
    fn model_is_split_and_normals_follow_the_frame() {
        let model = TriMesh {
            positions: vec![Vec3::ZERO, Vec3::X + Vec3::Y, Vec3::X],
            normals: vec![Vec3::Z; 3],
            uvs: vec![Vec2::ZERO, Vec2::ONE, Vec2::X],
            indices: vec![[0, 2, 1]],
            triangle_slots: vec![0],
            slots: vec![MaterialSlot::opaque("Curb")],
            ..TriMesh::default()
        };
        let frames = Frames::new(
            &[Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Z],
            crate::FrameMode::Upright,
        )
        .unwrap();
        let settings = Bend {
            axis: ModelAxis::X,
            start: 0.0,
            end: 2.0,
        };
        let bent = bend(&model, frames.stations(), settings).unwrap();
        bent.validate().unwrap();
        assert!(bent.indices.len() > 18);
        assert!(bent.positions.iter().any(|p| p.distance(Vec3::ONE) < 1e-5));
        assert!(
            bent.positions
                .iter()
                .zip(&bent.normals)
                .any(|(p, n)| p.z > 0.99 && n.distance(-Vec3::X) < 1e-5)
        );
        assert!(bent.uvs.contains(&Vec2::ONE));
        assert_eq!(bent.slots, model.slots);

        let left = bend(&model, &frames.section(0.0, 0.5).unwrap(), settings).unwrap();
        let right = bend(&model, &frames.section(0.5, 2.0).unwrap(), settings).unwrap();
        for point in left.positions.iter().filter(|point| point.x == 0.5) {
            assert!(
                right
                    .positions
                    .iter()
                    .any(|candidate| candidate.distance(*point) < 1e-6)
            );
        }
        assert!(left.positions.iter().any(|p| p.x == 0.5));
    }
}
