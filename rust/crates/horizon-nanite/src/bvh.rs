//! The 8-wide hierarchy over groups (plan section 4.5).
#![cfg(not(target_arch = "wasm32"))]

use bytemuck::Zeroable;
use glam::{DVec3, Vec3};

use crate::dag::{above, enclose};
use crate::gpu::{GpuBvhChild, GpuBvhNode, NONE};
use crate::{CookError, MAX_BVH_LEVELS};

const WIDTH: usize = 8;
/// An inner node says it has a slightly larger error than anything below it. Its sphere holds the
/// spheres below, but a shader's distance to it is rounded, and a group must never be lost to that.
const INNER_ERROR: f32 = 1.0001;

/// One leaf of the hierarchy: the clusters of one group.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Item {
    /// `child` is filled in, and the sphere and the error are the group's own, bit for bit.
    pub bounds: GpuBvhChild,
    /// Items with the same number have errors of about the same size. The smallest number is the finest.
    pub round: u32,
    pub morton: u64,
}

/// Node 0 is the root. Nodes stand in the order of their levels.
pub(crate) fn build(mut items: Vec<Item>) -> Result<Vec<GpuBvhNode>, CookError> {
    if items.len() > WIDTH.pow(MAX_BVH_LEVELS) {
        return Err(CookError::TooLarge { what: format!("a hierarchy over {} groups", items.len()) });
    }
    items.sort_by_key(|item| (std::cmp::Reverse(item.round), item.morton, item.bounds.child));
    let empty = GpuBvhNode { children: [GpuBvhChild { child: NONE, ..Zeroable::zeroed() }; WIDTH] };
    let mut nodes = vec![empty];
    let mut level = vec![(0, 0..items.len())];
    for left in (0..MAX_BVH_LEVELS).rev() {
        let mut below = vec![];
        for (node, range) in level {
            for (slot, part) in split(&items, range, WIDTH.pow(left)).into_iter().enumerate() {
                nodes[node].children[slot] = if part.len() == 1 {
                    items[part.start].bounds
                } else {
                    nodes.push(empty);
                    below.push((nodes.len() - 1, part.clone()));
                    GpuBvhChild { child: nodes.len() as u32 - 1, ..around(&items[part]) }
                };
            }
        }
        if below.is_empty() {
            break;
        }
        level = below;
    }
    Ok(nodes)
}

/// Up to eight parts of a range, none with more than `most` items.
fn split(items: &[Item], range: std::ops::Range<usize>, most: usize) -> Vec<std::ops::Range<usize>> {
    let mut parts = vec![range.clone()];
    while parts.len() < WIDTH {
        let largest = (0..parts.len()).max_by_key(|p| (parts[*p].len(), std::cmp::Reverse(*p)));
        let Some(largest) = largest.filter(|p| parts[*p].len() > 1) else { break };
        let part = parts[largest].clone();
        let at = part.start + best_split(&items[part.clone()]);
        parts[largest] = part.start..at;
        parts.insert(largest + 1, at..part.end);
    }
    if parts.iter().any(|p| p.len() > most) {
        // Too lopsided to end within the levels that are left. Equal parts always do.
        let size = range.len().div_ceil(WIDTH);
        parts = range.clone().step_by(size).map(|at| at..(at + size).min(range.end)).collect();
    }
    parts
}

/// Where to cut a run of two or more items in two. The finest level comes off first, so a coarse group
/// with its large error never keeps fine ones from being skipped. Within a level the surface area decides.
fn best_split(items: &[Item]) -> usize {
    let finest = items[items.len() - 1].round;
    if items[0].round != finest {
        return items.partition_point(|item| item.round != finest);
    }
    let half_area = |lo: DVec3, hi: DVec3| {
        let size = hi - lo;
        size.x * size.y + size.y * size.z + size.z * size.x
    };
    let sweep = |order: &mut dyn Iterator<Item = &Item>| {
        let (mut lo, mut hi) = (DVec3::MAX, DVec3::MIN);
        let mut areas = vec![];
        for item in order {
            let (a, b) = corners(&item.bounds);
            (lo, hi) = (lo.min(a), hi.max(b));
            areas.push(half_area(lo, hi));
        }
        areas
    };
    let left = sweep(&mut items.iter());
    let right = sweep(&mut items.iter().rev());
    let count = items.len();
    let cost = |at: usize| left[at - 1] * at as f64 + right[count - at - 1] * (count - at) as f64;
    let middle = |at: usize| at.abs_diff(count / 2);
    (1..count).min_by(|a, b| cost(*a).total_cmp(&cost(*b)).then(middle(*a).cmp(&middle(*b)))).unwrap_or(1)
}

fn corners(bounds: &GpuBvhChild) -> (DVec3, DVec3) {
    let (center, half) = (Vec3::from(bounds.center).as_dvec3(), Vec3::from(bounds.half_extent).as_dvec3());
    (center - half, center + half)
}

/// A box, a sphere and an error that hold those of all the items. `child` is left at [`NONE`].
fn around(items: &[Item]) -> GpuBvhChild {
    let boxes = || items.iter().map(|i| corners(&i.bounds));
    let (center, half_extent) = enclose_boxes(boxes());
    GpuBvhChild {
        center,
        half_extent,
        lod_sphere: enclose(&items.iter().map(|i| i.bounds.lod_sphere).collect::<Vec<_>>()),
        max_parent_error: items.iter().map(|i| i.bounds.max_parent_error).fold(0.0, f32::max) * INNER_ERROR,
        child: NONE,
    }
}

/// The centre and half extent of a box around boxes, rounded outwards.
pub(crate) fn enclose_boxes(boxes: impl Iterator<Item = (DVec3, DVec3)>) -> ([f32; 3], [f32; 3]) {
    let (lo, hi) = boxes.fold((DVec3::MAX, DVec3::MIN), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)));
    let center = ((lo + hi) * 0.5).as_vec3();
    let half = (hi - center.as_dvec3()).max(center.as_dvec3() - lo);
    // A few units in the last place more, for whoever adds the two up in `f32`.
    let pad = (half + center.as_dvec3().abs()) * f64::from(f32::EPSILON) * 2.0;
    (center.into(), (half + pad).to_array().map(above))
}
