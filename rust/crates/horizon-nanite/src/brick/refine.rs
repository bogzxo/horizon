//! Optional cuts after the ordinary cost test. The gap numbers always refer to that original sequence.

use super::*;
use crate::BrickOptions;

pub(super) fn apply(
    source: &Arc<Source>,
    cooked: &NaniteMesh,
    levels: &mut Vec<Level>,
    choices: BrickOptions,
    workers: Workers,
) -> Result<(), CookError> {
    let Some(finest) = levels.last().map(|level| level.cell) else { return Ok(()) };
    let origin = Vec3::from(cooked.header.bounds_min);
    let longest = (Vec3::from(cooked.header.bounds_max) - origin).max_element();
    let insert = |levels: &mut Vec<Level>, at: usize, cell: f32| -> Result<(), CookError> {
        let bricks = voxelise(source, origin, cell, workers)?;
        if !bricks.is_empty() {
            levels.insert(at, Level { cell, origin, bricks });
        }
        Ok(())
    };
    // Work backwards so inserts never move the next pair. Leave room between successive fades.
    let mm = f32::from(choices.fine_mm) * 0.001;
    let original = levels.len();
    if mm > longest / FINEST && mm * 1.25 <= finest {
        insert(levels, original, mm)?;
    }
    for gap in 0..(original - 1).min(8) {
        if choices.gaps & (1 << gap) == 0 {
            continue;
        }
        let at = original - 1 - gap;
        let cell = (levels[at - 1].cell * levels[at].cell).sqrt();
        insert(levels, at, cell)?;
    }
    if choices.offsets {
        for level in levels {
            pack(source, level, workers)?;
        }
    }
    Ok(())
}

/// A side length is shared by all the occupied cells in an octant. Moving boundaries by two cells
/// keeps them together. An odd shift would make some leaves thicker and some twigs thinner.
fn shifted(source: impl Iterator<Item = (IVec3, Full)>, offset: IVec3) -> FxHashMap<IVec3, Full> {
    let mut result = FxHashMap::<IVec3, Full>::default();
    for (at, full) in source {
        let mut cells = full.cells;
        while cells != 0 {
            let index = cells.trailing_zeros();
            cells &= cells - 1;
            let p = cell_at(at, index) + offset;
            let local = p & 3;
            let bit = (local.x + 4 * local.y + 16 * local.z) as u32;
            let to = result.entry(p >> 2).or_default();
            to.cells |= 1 << bit;
            to.sides |= ((full.sides >> (4 * octant(index))) & 15) << (4 * octant(bit));
        }
    }
    result
}

fn pack(source: &Arc<Source>, level: &mut Level, workers: Workers) -> Result<(), CookError> {
    let mut best = None;
    let mut count = level.bricks.len();
    if count < 2 {
        return Ok(());
    }
    for i in 1..8 {
        let offset = IVec3::new(i & 1, i >> 1 & 1, i >> 2) * 2;
        let moved = shifted(level.bricks.iter().map(|b| (b.at, b.full)), offset);
        if moved.len() < count {
            count = moved.len();
            best = Some((offset, moved));
        }
    }
    let Some((offset, moved)) = best else { return Ok(()) };
    let origin = level.origin - offset.as_vec3() * level.cell;
    // The covered cells are fixed. Sample materials and wind on the new grouping, keeping Morton order.
    let found = gather_all(source, origin, level.cell, workers)?;
    let mut places: Vec<_> = moved.keys().copied().collect();
    if !places.iter().all(|p| found.get(p).is_some_and(|b| b.sum.area > 0.0 && !b.pieces.is_empty())) {
        return Ok(());
    }
    places.sort_by_key(|at| morton(at.as_dvec3()));
    let chosen = places.iter().map(|at| moved[at]).collect();
    let bricks = shade_cells(source, &found, &places, chosen);
    if bricks.len() == count {
        level.origin = origin;
        level.bricks = bricks;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_octants_keep_every_cell_and_side() {
        let data = [
            (IVec3::ZERO, Full { cells: u64::MAX, sides: 0x0123_4567 }),
            (IVec3::X, Full { cells: 0x8421_0021_0110_1001, sides: 0xfedc_ba98 }),
        ];
        let cells = |data: &[(IVec3, Full)], offset: IVec3| {
            data.iter()
                .flat_map(|&(at, full)| full.each().map(move |(i, side)| ((cell_at(at, i) - offset).to_array(), side)))
                .collect::<BTreeMap<_, _>>()
        };
        for i in 0..8 {
            let offset = IVec3::new(i & 1, i >> 1 & 1, i >> 2) * 2;
            let moved: Vec<_> = shifted(data.into_iter(), offset).into_iter().collect();
            assert_eq!(cells(&data, IVec3::ZERO), cells(&moved, offset));
        }
        let two = [(IVec3::ZERO, Full { cells: 8, sides: 0 }), (IVec3::X, Full { cells: 1, sides: 0 })];
        assert_eq!(shifted(two.into_iter(), 2 * IVec3::X).len(), 1);
    }
}
