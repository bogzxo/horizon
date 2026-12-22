//! Which copies of a repeating image layer a view needs, `TileMap.ComputeImageRange` and
//! `TileMap.CanKeepImageBounds` of the C# map.

use glam::Vec2;

use crate::map::TileMap;

/// An inclusive range of image copies along each axis, copy 0 sitting at the layer's corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageRange {
    pub first_x: i32,
    pub last_x: i32,
    pub first_y: i32,
    pub last_y: i32,
}

impl ImageRange {
    /// The same range with one more copy on each side of the axes that repeat, so panning and camera
    /// shake across a tile boundary stay inside what was built.
    pub fn padded(self, repeat_x: bool, repeat_y: bool) -> Self {
        Self {
            first_x: self.first_x - i32::from(repeat_x),
            last_x: self.last_x + i32::from(repeat_x),
            first_y: self.first_y - i32::from(repeat_y),
            last_y: self.last_y + i32::from(repeat_y),
        }
    }

    /// How many copies the range holds.
    pub fn count(self) -> i64 {
        i64::from(self.last_x - self.first_x + 1) * i64::from(self.last_y - self.first_y + 1)
    }
}

impl TileMap {
    /// The copies of an image `size` big whose bottom left corner is `corner`, that a view from
    /// `view_min` to `view_max` touches. An axis that doesn't repeat is just copy 0.
    pub fn compute_image_range(
        view_min: Vec2,
        view_max: Vec2,
        corner: Vec2,
        size: Vec2,
        repeat_x: bool,
        repeat_y: bool,
    ) -> ImageRange {
        let mut range = ImageRange::default();
        if repeat_x {
            range.first_x = ((view_min.x - corner.x) / size.x).floor() as i32;
            range.last_x = ((view_max.x - corner.x) / size.x).floor() as i32;
        }
        if repeat_y {
            range.first_y = ((view_min.y - corner.y) / size.y).floor() as i32;
            range.last_y = ((view_max.y - corner.y) / size.y).floor() as i32;
        }
        range
    }

    /// Whether the copies that were built still cover what is needed without being much more than
    /// is needed (a zoom in leaves a lot of them over).
    pub fn can_keep_image_bounds(cached: ImageRange, needed: ImageRange) -> bool {
        if needed.first_x < cached.first_x
            || needed.last_x > cached.last_x
            || needed.first_y < cached.first_y
            || needed.last_y > cached.last_y
        {
            return false;
        }
        let cached_count = cached.count();
        let needed_count = needed.count();
        cached_count <= (needed_count * 4).max(needed_count + 16)
    }
}
