//! Joining clusters into groups of up to 8 (plan section 4.1), by meshoptimizer's partitioner.
#![cfg(not(target_arch = "wasm32"))]

use crate::cluster::{Face, Surface, adapter};

pub(crate) const MAX_GROUP: usize = 8;
/// The partitioner aims for a size and may go over it by a third, which makes 8.
const TARGET: usize = 6;

/// Splits clusters into groups of at most [`MAX_GROUP`] that share as many vertices as possible and lie
/// close together. Gives lists of places in `clusters`.
pub(crate) fn group(surface: &Surface, clusters: &[&[Face]]) -> Vec<Vec<u32>> {
    if clusters.len() <= MAX_GROUP {
        return vec![(0..clusters.len() as u32).collect()];
    }
    let indices: Vec<u32> = clusters.iter().flat_map(|c| c.iter()).flat_map(|f| surface.welded(f)).collect();
    let counts: Vec<u32> = clusters.iter().map(|c| c.len() as u32 * 3).collect();
    let mut group_of = vec![0; clusters.len()];
    let count =
        meshopt::partition_clusters_with_positions(&mut group_of, &indices, &counts, &adapter(&surface.places), TARGET);
    let mut groups = vec![vec![]; count];
    for (cluster, group) in (0u32..).zip(group_of) {
        groups[group as usize].push(cluster);
    }
    groups
}
