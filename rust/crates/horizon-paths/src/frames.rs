use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::PathError;

/// A station on a path, in a right-handed frame with Y up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub center: Vec3,
    pub distance: f32,
    pub tangent: Vec3,
    pub right: Vec3,
}

impl Frame {
    pub fn up(self) -> Vec3 {
        self.right.cross(self.tangent)
    }

    pub(crate) fn rotation(self) -> Quat {
        Quat::from_mat3(&Mat3::from_cols(self.tangent, self.up(), self.right))
    }

    /// Interpolate a distance inside the interval between these stations.
    pub(crate) fn between(self, next: Self, distance: f32) -> Self {
        if distance == self.distance {
            return self;
        }
        if distance == next.distance {
            return next;
        }
        let fraction = (distance - self.distance) / (next.distance - self.distance);
        let turn = self.rotation().slerp(next.rotation(), fraction);
        Self {
            center: self.center.lerp(next.center, fraction),
            distance,
            tangent: turn * Vec3::X,
            right: turn * Vec3::Z,
        }
    }
}

/// Frames at increasing arc lengths. A closed path includes its starting station at both ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Frames(Vec<Frame>);

impl Frames {
    /// Construct a rotation-minimizing frame by double reflection. Set `upright` to keep each
    /// frame level, including on slopes.
    pub fn new(points: &[Vec3], upright: bool) -> Result<Self, PathError> {
        if points.iter().any(|point| !point.is_finite()) {
            return Err(PathError::InvalidPath);
        }
        let mut points = points.to_vec();
        points.dedup_by(|a, b| a.distance_squared(*b) <= 1e-10);
        let last = points
            .len()
            .checked_sub(1)
            .filter(|last| *last > 0)
            .ok_or(PathError::InvalidPath)?;
        let closed = last > 2 && points[0].distance_squared(points[last]) <= 1e-10;
        if closed {
            points[last] = points[0];
        }

        let mut frames: Vec<Frame> = Vec::with_capacity(points.len());
        for (index, center) in points.iter().copied().enumerate() {
            let before = if closed && index == 0 {
                last - 1
            } else {
                index.saturating_sub(1)
            };
            let after = if closed && index == last {
                1
            } else {
                (index + 1).min(last)
            };
            let direction = |segment: Vec3| {
                (if upright {
                    segment.with_y(0.0)
                } else {
                    segment
                })
                .normalize_or_zero()
            };
            let into = direction(center - points[before]);
            let out = direction(points[after] - center);
            let previous = frames.last().copied();
            let tangent = (into + out)
                .try_normalize()
                .or_else(|| out.try_normalize())
                .or_else(|| previous.map(|frame| frame.tangent))
                .unwrap_or(Vec3::X);
            let distance =
                previous.map_or(0.0, |frame| frame.distance + frame.center.distance(center));
            if !distance.is_finite() || previous.is_some_and(|frame| distance <= frame.distance) {
                return Err(PathError::InvalidPath);
            }

            let level = tangent.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::Z);
            let right = match previous {
                Some(frame) if !upright => transport(frame, center, tangent),
                _ => level,
            };
            frames.push(Frame {
                center,
                distance,
                tangent,
                right,
            });
        }

        // Distribute the residual roll around a closed loop so the rings at the seam coincide.
        if closed && !upright {
            let first = frames[0];
            let end = frames[last];
            let angle = first
                .tangent
                .dot(end.right.cross(first.right))
                .atan2(end.right.dot(first.right));
            for frame in &mut frames[1..=last] {
                frame.right =
                    Quat::from_axis_angle(frame.tangent, angle * frame.distance / end.distance)
                        * frame.right;
            }
            frames[last].right = first.right;
        }
        Ok(Self(frames))
    }

    pub fn stations(&self) -> &[Frame] {
        &self.0
    }

    pub fn length(&self) -> f32 {
        self.0.last().unwrap().distance
    }

    pub fn at(&self, distance: f32) -> Frame {
        let distance = distance.clamp(0.0, self.length());
        let next = self
            .0
            .partition_point(|frame| frame.distance < distance)
            .clamp(1, self.0.len() - 1);
        self.0[next - 1].between(self.0[next], distance)
    }

    /// Restrict the frames to an interval, cutting at interpolated stations when necessary.
    pub fn section(&self, start: f32, end: f32) -> Result<Vec<Frame>, PathError> {
        if !(0.0 <= start && start < end && end <= self.length()) {
            return Err(PathError::InvalidInterval);
        }
        let first = self.0.partition_point(|frame| frame.distance <= start);
        let last = self.0.partition_point(|frame| frame.distance < end);
        Ok(std::iter::once(self.at(start))
            .chain(self.0[first..last].iter().copied())
            .chain(std::iter::once(self.at(end)))
            .collect())
    }
}

fn transport(previous: Frame, center: Vec3, tangent: Vec3) -> Vec3 {
    let across = (center - previous.center).normalize();
    let right = reflect(previous.right, across);
    let projected = reflect(previous.tangent, across);
    let right = (tangent - projected)
        .try_normalize()
        .map_or(right, |normal| reflect(right, normal));
    // Re-orthogonalize to prevent roundoff accumulating over long paths.
    (right - tangent * right.dot(tangent)).normalize()
}

fn reflect(vector: Vec3, unit_normal: Vec3) -> Vec3 {
    vector - 2.0 * vector.dot(unit_normal) * unit_normal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_curve_transports_right_without_flipping() {
        let points: Vec<_> = (0..=32)
            .map(|index| std::f32::consts::PI * index as f32 / 32.0)
            .map(|angle| Vec3::new(angle.sin(), -angle.cos(), 0.0))
            .collect();
        let frames = Frames::new(&points, false).unwrap();
        for frame in frames.stations() {
            assert!(frame.right.distance(Vec3::Z) < 1e-5);
            assert!(frame.up().dot(frame.tangent).abs() < 1e-5);
        }
    }

    #[test]
    fn closed_frames_have_matching_seams() {
        let points = [Vec3::ZERO, Vec3::X, Vec3::ONE, Vec3::Z * 2.0, Vec3::ZERO];
        let frames = Frames::new(&points, false).unwrap();
        let first = frames.at(0.0);
        let last = frames.at(frames.length());
        assert!(first.tangent.distance(last.tangent) < 1e-5);
        assert!(first.right.distance(last.right) < 1e-5);
    }
}
