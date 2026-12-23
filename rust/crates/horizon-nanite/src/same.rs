//! Finds what is equal among very many things.
#![cfg(not(target_arch = "wasm32"))]

use std::array::from_fn;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;

use rustc_hash::FxBuildHasher;

use crate::dag::collect;
use crate::{CookError, Jobs};

/// So many keys are sorted into shares by one job.
const PIECE: usize = 1 << 16;
/// Equal keys are always in the same share, so each share can be searched by itself.
const SHARES: usize = 64;

/// For each key the number of the first one that is equal to it, which is its own if there is none before.
pub(crate) fn firsts<const N: usize>(keys: Vec<[u32; N]>, jobs: &dyn Jobs) -> Result<Vec<u32>, CookError> {
    let table = |count| HashMap::with_capacity_and_hasher(count, FxBuildHasher);
    if keys.len() <= PIECE {
        let mut first = table(keys.len());
        return Ok(keys.into_iter().zip(0..).map(|(key, i)| *first.entry(key).or_insert(i)).collect());
    }
    let count = keys.len();
    let keys = Arc::new(keys);
    let own = keys.clone();
    let shares = collect(jobs, count.div_ceil(PIECE), move |piece| {
        let mut shares: [Vec<u32>; SHARES] = from_fn(|_| Vec::with_capacity(PIECE / SHARES * 5 / 4));
        for (i, key) in own.iter().enumerate().skip(piece * PIECE).take(PIECE) {
            // The table takes its places from the lowest bits and the highest.
            shares[(FxBuildHasher.hash_one(key) >> 40) as usize % SHARES].push(i as u32);
        }
        shares
    })?;
    let later = collect(jobs, SHARES, move |share| {
        let numbers = || shares.iter().map(|piece| &piece[share]);
        let mut first = table(numbers().map(Vec::len).sum());
        let known = numbers().flatten().map(|i| (*i, *first.entry(keys[*i as usize]).or_insert(*i)));
        known.filter(|(i, first)| i != first).collect::<Vec<_>>()
    })?;
    let mut firsts: Vec<u32> = (0..count as u32).collect();
    later.into_iter().flatten().for_each(|(i, first)| firsts[i as usize] = first);
    Ok(firsts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SerialJobs;

    #[test]
    fn every_key_finds_the_first_that_is_equal() {
        for count in [0, 1, PIECE, PIECE + 1, 3 * PIECE + 17] {
            // Each key comes up about four times, far apart and close together.
            let keys: Vec<[u32; 2]> = (0..count as u32)
                .map(|i| i.wrapping_mul(0x9e37_79b9) % (count as u32 / 4 + 1))
                .map(|key| [key, key / 7])
                .collect();
            let mut first = HashMap::new();
            let wanted: Vec<u32> = keys.iter().zip(0..).map(|(key, i)| *first.entry(*key).or_insert(i)).collect();
            assert!(firsts(keys, &SerialJobs).unwrap() == wanted, "{count} keys");
        }
    }
}
