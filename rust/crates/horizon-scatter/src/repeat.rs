use glam::{Affine3A, Quat, Vec3};

/// How copies of something follow each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    /// Each one this far from the one before, in metres.
    Line { step: Vec3 },
    /// Around a point, turned with it. `sweep` is how far round they go, in radians. Those of a whole circle don't meet the
    /// first one again, and those of a part of it end where the sweep does.
    Ring { center: Vec3, axis: Vec3, sweep: f32 },
}

impl Repeat {
    /// How each copy is moved from the original in the world, which itself is counted in `count` and isn't among them.
    #[must_use]
    pub fn copies(self, count: usize) -> Vec<Affine3A> {
        let place = |at: usize| match self {
            Self::Line { step } => Affine3A::from_translation(step * at as f32),
            Self::Ring { center, axis, sweep } => {
                let is_whole = sweep.abs() >= std::f32::consts::TAU - 1e-3;
                let gaps = if is_whole { count } else { count - 1 };
                let turn = Quat::from_axis_angle(axis.normalize_or(Vec3::Y), sweep * at as f32 / gaps as f32);
                Affine3A::from_translation(center) * Affine3A::from_quat(turn) * Affine3A::from_translation(-center)
            }
        };
        (1..count).map(place).collect()
    }
}

/// What turns the world into its mirror image at a plane through `at`.
#[must_use]
pub fn mirrored(at: Vec3, normal: Vec3) -> Affine3A {
    let normal = normal.normalize_or(Vec3::X);
    let turns = |axis: Vec3| axis - normal * (2.0 * axis.dot(normal));
    let matrix = glam::Mat3::from_cols(turns(Vec3::X), turns(Vec3::Y), turns(Vec3::Z));
    Affine3A::from_mat3_translation(matrix, normal * (2.0 * at.dot(normal)))
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, TAU};

    use super::*;

    fn goes(repeat: Repeat, count: usize, from: Vec3) -> Vec<Vec3> {
        repeat.copies(count).into_iter().map(|by| by.transform_point3(from)).collect()
    }

    fn is_near(found: &[Vec3], wanted: &[Vec3]) -> bool {
        found.len() == wanted.len() && found.iter().zip(wanted).all(|(a, b)| a.distance(*b) < 1e-4)
    }

    #[test]
    fn a_row_goes_on_by_the_same_step() {
        let row = goes(Repeat::Line { step: Vec3::new(2.0, 0.0, 1.0) }, 3, Vec3::Y);
        assert!(is_near(&row, &[Vec3::new(2.0, 1.0, 1.0), Vec3::new(4.0, 1.0, 2.0)]), "{row:?}");
        assert!(goes(Repeat::Line { step: Vec3::X }, 1, Vec3::Y).is_empty() && goes(Repeat::Line { step: Vec3::X }, 0, Vec3::Y).is_empty());
    }

    /// Four in a whole circle are a quarter apart, and so are three in a half of it.
    #[test]
    fn a_ring_is_closed_and_a_part_of_it_has_two_ends() {
        let ring = |sweep, count| goes(Repeat::Ring { center: Vec3::X, axis: Vec3::Y, sweep }, count, Vec3::X * 3.0);
        let [quarter, half, three] = [Vec3::new(1.0, 0.0, -2.0), Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 2.0)];
        assert!(is_near(&ring(TAU, 4), &[quarter, half, three]), "{:?}", ring(TAU, 4));
        assert!(is_near(&ring(TAU * 0.5, 3), &[quarter, half]), "{:?}", ring(TAU * 0.5, 3));
        // They look to the middle as the first one does.
        let turned = Repeat::Ring { center: Vec3::ZERO, axis: Vec3::Y, sweep: FRAC_PI_2 }.copies(2)[0].transform_vector3(Vec3::X);
        assert!(turned.distance(Vec3::NEG_Z) < 1e-5, "{turned}");
    }

    #[test]
    fn a_mirror_twice_is_none() {
        let mirror = mirrored(Vec3::new(2.0, 5.0, 0.0), Vec3::X);
        assert!(mirror.transform_point3(Vec3::new(3.0, 1.0, 4.0)).distance(Vec3::new(1.0, 1.0, 4.0)) < 1e-5);
        assert!(mirror.matrix3.determinant() < 0.0 && (mirror * mirror).abs_diff_eq(Affine3A::IDENTITY, 1e-5));
    }
}
