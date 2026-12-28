//! Find low routes to separated basins on the world grid. Work backwards from
//! outlets so every accepted branch ends at a known level.
use super::{CELL, ground::Land, plants::noise};
use glam::Vec2;
use std::{cmp::Reverse, collections::BinaryHeap};

pub(super) struct Basin {
    pub center: Vec2,
    pub level: f32,
    pub radius: f32,
    pub rivers: Vec<Vec<Vec2>>,
}

/// At this size there is room for at least one outlet inside the margin.
pub(super) fn has_basins(side: i32) -> bool {
    side >= 16
}

pub(super) fn route(land: &Land, side: i32, seed: u32) -> Vec<Basin> {
    if !has_basins(side) {
        return vec![];
    }
    // Bound the routing grid even when the configured world spans hundreds of kilometres.
    let n = side.min(512) as usize;
    let step = CELL * side as f32 / n as f32;
    let point = |i: usize| (Vec2::new((i % n) as f32, (i / n) as f32) - Vec2::splat((n - 1) as f32 * 0.5)) * step;
    let heights: Vec<_> = (0..n * n).map(|i| land.height(point(i))).collect();
    let mut candidates: Vec<_> = (0..n * n).filter(|&i| point(i).abs().max_element() < (n as f32 * 0.5 - 3.0) * step).collect();
    // Start with a valley near the centre, then fill the wider drainage area.
    let cost = |i: usize| heights[i] + 0.024 * point(i).length();
    candidates.sort_unstable_by(|&a, &b| cost(a).total_cmp(&cost(b)).then(a.cmp(&b)));
    let mut sinks = Vec::new();
    let want = (n * n / 6300).clamp(1, 16).max(usize::from(n >= 80) * 2);
    for i in candidates {
        if sinks.iter().all(|&j| point(i).distance(point(j)) > (side as f32 * CELL * 0.35).min(6400.0)) {
            sinks.push(i);
            if sinks.len() == want {
                break;
            }
        }
    }
    let mut levels = vec![f32::INFINITY; n * n];
    let mut distance = vec![u64::MAX; n * n];
    let mut downstream = vec![0; n * n];
    let mut catchment = vec![0; n * n];
    let mut length = vec![0.0; n * n];
    let mut frontier = BinaryHeap::new();
    for (id, &sink) in sinks.iter().enumerate() {
        levels[sink] = heights[sink] + 6.0;
        distance[sink] = 0;
        catchment[sink] = id;
        downstream[sink] = sink;
        frontier.push(Reverse((0u64, sink)));
    }
    while let Some(Reverse((cost, at))) = frontier.pop() {
        if cost != distance[at] {
            continue;
        }
        for z in (at / n).saturating_sub(1)..=(at / n + 1).min(n - 1) {
            for x in (at % n).saturating_sub(1)..=(at % n + 1).min(n - 1) {
                let next = z * n + x;
                if next == at {
                    continue;
                }
                let metres = point(at).distance(point(next));
                let level = heights[next].max(levels[at] + metres * 0.0006);
                // Avoid divides and routes that would require a large dam.
                let uphill = level - heights[next];
                let climb = level - levels[at];
                let score = cost + (metres + uphill * uphill * 1.3 + climb * climb * 0.24) as u64;
                if score < distance[next] {
                    distance[next] = score;
                    levels[next] = level;
                    downstream[next] = at;
                    catchment[next] = catchment[at];
                    length[next] = length[at] + metres;
                    frontier.push(Reverse((score, next)));
                }
            }
        }
    }
    let mut basins = Vec::new();
    for (id, &sink) in sinks.iter().enumerate() {
        let center = point(sink);
        let radius = (180.0 + 260.0 * noise(center, 633.0, seed ^ 94)).min(step * n as f32 * 0.1);
        let mut basin = Basin { center, level: levels[sink], radius, rivers: vec![] };
        let mut starts: Vec<_> = (0..n * n).filter(|&i| catchment[i] == id && length[i] > radius * 2.0).collect();
        let merit = |i: usize| length[i].min(14000.0) - 0.12 * distance[i] as f32;
        starts.sort_unstable_by(|&a, &b| merit(b).total_cmp(&merit(a)).then(a.cmp(&b)));
        let mut used = std::collections::HashSet::new();
        for start in starts {
            let mut i = start;
            let mut indices = vec![];
            while i != sink && !used.contains(&i) {
                indices.push(i);
                i = downstream[i];
            }
            if point(i).distance(center) > radius * 0.5 || indices.len() < 5 {
                continue;
            }
            used.extend(indices.iter().copied().filter(|&i| point(i).distance(center) > radius * 0.5));
            let mut path: Vec<_> = indices.into_iter().map(point).collect();
            path.push(center);
            // Cut corners twice. Add a smaller bend in world coordinates, independent of tile boundaries.
            for _ in 0..2 {
                let mut rounded = vec![path[0]];
                for pair in path.windows(2) {
                    rounded.push(pair[0].lerp(pair[1], 0.25));
                    rounded.push(pair[0].lerp(pair[1], 0.75));
                }
                rounded.push(center);
                path = rounded;
            }
            for p in &mut path {
                let wiggle = Vec2::new(noise(*p, 177.0, seed ^ 7), noise(*p, 168.0, seed ^ 8)) - Vec2::splat(0.5);
                *p += wiggle * 44.0 * (p.distance(center) / radius).min(1.0);
            }
            basin.rivers.push(path);
            if basin.rivers.len() == 3 {
                break;
            }
        }
        basins.push(basin);
    }
    basins
}
