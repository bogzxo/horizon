//! Which of many new things comes first in the list of instances.
//!
//! The renderer looks at instances in groups of 64 by their numbers, each group with one box around it, and leaves a whole group out
//! when the box is somewhere else. That only helps where neighbours in the list are neighbours in the world. A model with its parts
//! is like that by itself. A meadow whose grass was strewn by chance isn't: every group reaches from one end to the other, and each
//! page of a shadow asks all of it.

use glam::Vec3;

/// So many new things at once are put in order. With fewer there is little to gain.
pub(super) const MANY: usize = 1024;

/// The same things, so that those that stand close to each other mostly follow one another.
pub(super) fn by_place<T: Copy>(things: &[(Vec3, T)]) -> Vec<T> {
    let places = || things.iter().map(|(at, _)| *at).filter(|at| at.is_finite());
    let (lo, hi) = places().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), at| (lo.min(at), hi.max(at)));
    // One size of cell for all three axes, or a flat meadow would be sorted by its height as well.
    let cells = ((1 << 21) - 1) as f32 / (hi - lo).max_element().max(1e-3);
    let mut order: Vec<(u64, T)> = things.iter().map(|(at, thing)| (along((*at - lo) * cells), *thing)).collect();
    order.sort_by_key(|(key, _)| *key);
    order.into_iter().map(|(_, thing)| thing).collect()
}

/// The place on Morton's curve of a cell, 21 bits an axis. What is no number becomes 0.
fn along(cell: Vec3) -> u64 {
    let apart = |v: f32| {
        let mut v = u64::from((v as u32).min((1 << 21) - 1));
        for (shift, mask) in [
            (32, 0x001f_0000_0000_ffff),
            (16, 0x001f_0000_ff00_00ff),
            (8, 0x100f_00f0_0f00_f00f),
            (4, 0x10c3_0c30_c30c_30c3),
            (2, 0x1249_2492_4924_9249),
        ] {
            v = (v | v << shift) & mask;
        }
        v
    };
    apart(cell.x) | apart(cell.y) << 1 | apart(cell.z) << 2
}

#[test]
fn neighbours_follow_one_another() {
    let mut seed = 7u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32
    };
    let mut things: Vec<(Vec3, usize)> =
        (0..16_384).map(|at| (Vec3::new(random() * 200.0 - 100.0, random() * 2.0, random() * 200.0 - 100.0), at)).collect();
    let side = |order: &[usize]| {
        let boxes = order.chunks(64).map(|group| {
            let places = || group.iter().map(|at| things[*at].0);
            let size = places().fold(Vec3::MIN, Vec3::max) - places().fold(Vec3::MAX, Vec3::min);
            size.max_element()
        });
        boxes.sum::<f32>() / order.len().div_ceil(64) as f32
    };
    let (before, now) = (side(&(0..things.len()).collect::<Vec<_>>()), side(&by_place(&things)));
    println!("groups are {before:.1} m wide by chance and {now:.1} m in order");
    // Sixty-four of them fill 12.5 m each way at best. Where a group goes over an edge of the curve it is wider, some of them by far.
    assert!(before > 180.0 && now < 30.0);
    // Nothing gets lost, not even what stands nowhere.
    things[5].0 = Vec3::NAN;
    things[6].0 = Vec3::INFINITY;
    let mut all = by_place(&things);
    all.sort_unstable();
    assert!(all.into_iter().eq(0..things.len()));
}
