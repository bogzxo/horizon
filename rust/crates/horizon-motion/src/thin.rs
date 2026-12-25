//! Takes the keys out of a track that say no more than those beside them.

use glam::{Quat, Vec3};
use horizon_mesh3d::rig::{Between, Keys};

/// Keys that one is left out between at most, so that a long clip doesn't take forever.
const LONGEST: usize = 90;

/// A straight way between the keys that are left goes past all others within `near`.
fn thin<T: Copy>(times: &[f32], values: &[T], near: impl Fn(T, T, f32, T) -> bool) -> Keys<T> {
    let mut keys = Keys { between: Between::Linear, times: vec![], values: vec![] };
    let count = times.len().min(values.len());
    // One that stands still needs only its first.
    let still = count > 0 && values[..count].iter().all(|value| near(values[0], values[0], 0.0, *value));
    let count = if still { 1 } else { count };
    let mut at = 0;
    while at < count {
        keys.times.push(times[at]);
        keys.values.push(values[at]);
        let fits = |last: usize| {
            (at + 1..last).all(|middle| {
                let share = (times[middle] - times[at]) / (times[last] - times[at]);
                near(values[at], values[last], share, values[middle])
            })
        };
        let mut next = at + 1;
        while next + 1 < count && next - at < LONGEST && fits(next + 1) {
            next += 1;
        }
        at = next;
    }
    keys
}

pub fn thin_turns(times: &[f32], turns: &[Quat], radians: f32) -> Keys<Quat> {
    thin(times, turns, |a, b, share, middle| a.slerp(b, share).angle_between(middle) <= radians)
}

pub fn thin_places(times: &[f32], places: &[Vec3], metres: f32) -> Keys<Vec3> {
    thin(times, places, |a, b, share, middle| a.lerp(b, share).distance_squared(middle) <= metres * metres)
}
