//! Controls to look at an image closely: [`ImageInspector`] for one, with what is known about it in the corners and the light of
//! an HDR image, and [`ImagePairView`] for two versions of one, to see what changed. Both say which buttons there are for a
//! toolbar over them, and an [`ImageTool`] is one of these.
//!
//! Both zoom and move an image as an [`ImageView`](crate::image_view::ImageView) does. Neither reads a file, so an image can come
//! from anywhere, and what is known about its file is a text that the program gives.

use glam::Vec2;
use horizon_core::{Color, Origin, Rect};
use horizon_graphics::{Canvas, Font};

use crate::Theme;
use crate::look::{line, parts, space, text};

pub mod hdr;
mod inspector;
mod pair;
mod tools;

pub use inspector::{ImageInspector, Overlay};
pub use pair::{ImagePair, ImagePairView, ImageVersion, PairMode};
pub use tools::ImageTool;

/// How far what is said about an image stays away from the corner.
const EDGE: f32 = space::EDGE;
/// How near the pointer has to be to a line between two images to take hold of it.
const REACH: f32 = space::GAP;
/// The size of the handle on that line.
const HANDLE: Vec2 = Vec2::new(space::APART - space::TIGHT, 32.0);

/// Where a plate for `lines` is in the corner of `room`.
fn plate_for(font: &Font, room: Rect, lines: &[&str], corner: Origin) -> Rect {
    let wide = lines.iter().map(|line| font.measure(line, text::SMALL).x).fold(0.0, f32::max);
    let high = font.line_height(text::SMALL) * lines.len() as f32;
    let most = (room.size() - Vec2::splat(EDGE * 2.0)).max(Vec2::ZERO);
    let size = Vec2::new(wide + space::GAP * 2.0, high + space::INNER * 2.0).ceil().min(most);
    let is_right = matches!(corner, Origin::TopRight | Origin::BottomRight);
    let is_low = matches!(corner, Origin::BottomLeft | Origin::BottomRight);
    let left = if is_right { room.right() - EDGE - size.x } else { room.x + EDGE };
    let top = if is_low { room.bottom() - EDGE - size.y } else { room.y + EDGE };
    Rect::from_min_size(Vec2::new(left, top), size)
}

/// Says `lines` on a plate in a corner of `room`.
fn say_in_corner(canvas: &mut Canvas, t: &Theme, font: &Font, room: Rect, lines: &[&str], corner: Origin) {
    let plate = plate_for(font, room, lines, corner);
    if plate.width <= space::GAP * 2.0 {
        return;
    }
    parts::plate(canvas, t, plate);
    let high = font.line_height(text::SMALL);
    let wide = plate.width - space::GAP * 2.0;
    canvas.clipped(plate, |canvas| {
        for (index, line) in lines.iter().enumerate() {
            let top = plate.y + space::INNER + high * index as f32;
            let place = Rect::new(plate.x + space::GAP, top, wide, high);
            parts::word(canvas, font, place, line, text::SMALL, t.ink());
        }
    });
}

/// The line with a handle at `x`, between two images that are over each other in `image`.
fn paint_split(canvas: &mut Canvas, t: &Theme, image: Rect, x: f32) {
    // White with dark edges is seen on any image.
    let line = Rect::new(x - line::MARK * 0.5, image.y, line::MARK, image.height);
    canvas.fill_rect(Rect::new(line.x - line::THIN, line.y, line.width + line::THIN * 2.0, line.height), Color::BLACK.with_alpha(0.4));
    canvas.fill_rect(line, Color::WHITE);
    parts::plate(canvas, t, Rect::from_center_size(Vec2::new(x, image.center().y), HANDLE));
}
