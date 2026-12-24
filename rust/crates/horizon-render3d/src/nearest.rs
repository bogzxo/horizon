//! Who counts where a scene has more of something than the renderer has places for: those that are nearest to a camera.

use glam::Vec3;

/// The distance to the nearest of the cameras, or 0 if there is none.
pub fn to_nearest(eyes: &[Vec3], distance: impl Fn(Vec3) -> f32) -> f32 {
    eyes.iter().map(|eye| distance(*eye)).reduce(f32::min).unwrap_or(0.0)
}

/// The numbers from 0 to `count`, as they are if there is a place for each. With more than `most` the nearest come first.
/// `away` says how far one is, and whether it has a place already. That keeps it against one that is only a little nearer,
/// so that nothing comes and goes while a camera stands between the two.
pub fn first(count: usize, most: usize, away: impl Fn(usize) -> (f32, bool)) -> Vec<usize> {
    let mut all: Vec<usize> = (0..count).collect();
    if count > most {
        let far = |at: &usize| {
            let (metres, has) = away(*at);
            if has { metres * 0.8 - 1.0 } else { metres }
        };
        // Equal ones stay as they are.
        all.sort_by_cached_key(|at| ordered(far(at)));
    }
    all
}

/// A number whose order is that of the distances. One that is no number comes last.
fn ordered(metres: f32) -> i32 {
    if metres.is_nan() { i32::MAX } else { (metres.clamp(-1.0e6, 1.0e6) * 1024.0) as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_come_first_when_there_are_too_many() {
        let at = [9.0, 1.0, f32::NAN, 5.0, 4.0];
        assert_eq!(first(5, 5, |i| (at[i], false)), [0, 1, 2, 3, 4]);
        assert_eq!(first(5, 2, |i| (at[i], false)), [1, 4, 3, 0, 2]);
        // The one at 5 m was there first.
        assert_eq!(first(5, 2, |i| (at[i], i == 3)), [1, 3, 4, 0, 2]);
        assert_eq!(first(3, 2, |_| (0.0, false)), [0, 1, 2]);
        assert_eq!((to_nearest(&[], |_| 7.0), to_nearest(&[Vec3::ZERO, Vec3::X], |eye| 3.0 - eye.x)), (0.0, 2.0));
    }
}
