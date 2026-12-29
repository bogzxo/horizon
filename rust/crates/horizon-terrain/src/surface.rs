//! A part of the terrain by itself, for whoever draws it or lets things fall on it.

use std::collections::BTreeSet;
use std::sync::Arc;

use glam::{IVec2, Vec2, Vec3};

use crate::{Area, Heights, diagonal};

/// The heights of some corners, and of those one further on every side, by which the light on the edge goes. It shares nothing with
/// the terrain, so it stays as it was when a brush goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    cell: f32,
    area: Area,
    /// Row after row, with the corners beyond the area. After them the numbers of the cells without ground, in order.
    heights: Arc<[f32]>,
}

/// What is drawn of some cells: a corner for each corner of the grid, row after row, and two triangles for each cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    /// In metres from the middle of the terrain.
    pub positions: Vec<Vec3>,
    /// By corner. They go by the ground on all sides, so two parts beside each other agree about the light on their edge.
    pub normals: Vec<Vec3>,
    /// Counter-clockwise from above.
    pub triangles: Vec<[u32; 3]>,
}

impl Heights {
    pub fn part(&self, area: Area) -> Part {
        let mut heights = Vec::new();
        self.read(area.grown(1), &mut heights);
        // The cells of the area, which has one corner more than cells along each side.
        let cells = (area.min.y..area.max.y - 1).flat_map(|z| (area.min.x..area.max.x - 1).map(move |x| IVec2::new(x, z)));
        heights.extend(cells.enumerate().filter(|(_, cell)| self.is_hole(*cell)).map(|(number, _)| number as f32));
        Part { cell: self.cell(), area, heights: heights.into() }
    }
}

impl Part {
    /// Sample the normal halo as well as the visible surface without allocating full terrain tiles.
    pub fn sample(area: Area, cell: f32, mut height: impl FnMut(Vec2) -> f32) -> Self {
        assert!(cell > 0.0 && cell.is_finite());
        let halo = area.grown(1);
        let mut values = Vec::with_capacity(halo.count());
        for z in halo.min.y..halo.max.y {
            for x in halo.min.x..halo.max.x {
                values.push(height(IVec2::new(x, z).as_vec2() * cell));
            }
        }
        Self { area, cell, heights: values.into() }
    }

    /// Row, column and local coordinates in a cell, including the far boundary.
    pub fn cell_at(&self, point: Vec2) -> Option<(usize, usize, Vec2)> {
        let p = point / self.cell;
        let low = self.area.min.as_vec2();
        let high = low + (self.area.size() - IVec2::ONE).as_vec2();
        if !p.is_finite() || p.cmplt(low).any() || p.cmpgt(high).any() || high.cmple(low).any() {
            return None;
        }
        // Subtracting a distant tile origin before taking the fraction loses
        // precision near the world axes. Use the world cell for interpolation.
        let base = p.floor().min(high - 1.0);
        let local = (base - low).as_uvec2();
        Some((local.y as usize, local.x as usize, (point - base * self.cell) / self.cell))
    }

    /// Interpolate the same diagonal used by the surface and the height field collider.
    pub fn surface_at(&self, point: Vec2) -> Option<(f32, Vec2)> {
        let (z, x, f) = self.cell_at(point)?;
        let corners = [self.at(z, x), self.at(z, x + 1), self.at(z + 1, x), self.at(z + 1, x + 1)];
        let (height, slope) = crate::on_cell(corners, f);
        Some((height, slope / self.cell))
    }

    pub fn cell(&self) -> f32 {
        self.cell
    }

    pub fn area(&self) -> Area {
        self.area
    }

    /// Only the heights of [`numbers`](Self::numbers).
    pub fn heights(&self) -> &[f32] {
        &self.heights[..self.area.grown(1).count()]
    }

    /// The cells without ground, by row and column from the first corner of the area on.
    pub fn holes(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let wide = (self.area.size().x as usize).saturating_sub(1).max(1);
        self.heights[self.area.grown(1).count()..].iter().map(move |number| (*number as usize / wide, *number as usize % wide))
    }

    /// The numbers behind it, for a hash. The heights come first and then what says where there is no ground.
    pub fn numbers(&self) -> &[f32] {
        &self.heights
    }

    fn wide(&self) -> usize {
        self.area.size().x as usize + 2
    }

    /// A height by its row along z and its column along x, from the first corner of the area on.
    pub fn at(&self, row: usize, column: usize) -> f32 {
        self.heights[(row + 1) * self.wide() + column + 1]
    }

    /// Whether the diagonal of a cell goes from its first corner to its last one, see [`diagonal`].
    pub fn is_rising(&self, row: usize, column: usize) -> bool {
        diagonal(self.at(row, column), self.at(row + 1, column + 1), self.at(row, column + 1), self.at(row + 1, column))
    }

    /// The same triangles that [`Heights::height_at`], [`Heights::ray`] and the height field of physics go by.
    pub fn surface(&self) -> Surface {
        let (size, wide, cell) = (self.area.size().as_uvec2(), self.wide(), self.cell);
        let corners = self.area.count();
        let holes: BTreeSet<(usize, usize)> = self.holes().collect();
        let mut surface = Surface {
            positions: Vec::with_capacity(corners),
            normals: Vec::with_capacity(corners),
            triangles: Vec::with_capacity(2 * corners),
        };
        for (row, column) in (0..size.y).flat_map(|row| (0..size.x).map(move |column| (row, column))) {
            let here = (row as usize + 1) * wide + column as usize + 1;
            let place = (self.area.min + IVec2::new(column as i32, row as i32)).as_vec2() * cell;
            let around = |back: usize, on: usize| self.heights[here + on] - self.heights[here - back];
            let rise = Vec2::new(around(1, 1), around(wide, wide));
            surface.positions.push(Vec3::new(place.x, self.heights[here], place.y));
            surface.normals.push(Vec3::new(-rise.x, 2.0 * cell, -rise.y).normalize());
            if row + 1 < size.y && column + 1 < size.x && !holes.contains(&(row as usize, column as usize)) {
                let first = row * size.x + column;
                let [a, b, c, d] = [first, first + 1, first + size.x, first + size.x + 1];
                let rising = self.is_rising(row as usize, column as usize);
                surface.triangles.extend(if rising { [[a, d, b], [a, c, d]] } else { [[a, c, b], [c, d, b]] });
            }
        }
        surface
    }
}
