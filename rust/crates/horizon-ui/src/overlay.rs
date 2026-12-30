//! What a viewport draws over its scene, and what the pointer takes hold of there.
//!
//! A scene in 3D, one in 2D and a board for layouts all need the same things: handles to pull at, lines that hold what is
//! pulled, a number that can be typed meanwhile, and shapes for what the scene itself doesn't show. None of it knows a
//! renderer. A [`Sight`] says where a place of the scene is on the screen, and the rest works with points of the screen.
//!
//! - [`Shapes`] are lines, areas, boxes, capsules and bones in the space of the scene. They draw themselves and say which of
//!   them are under the pointer, [`Clicks`] goes on to the one behind with each further click.
//! - [`Handles`] are what a tool lets the pointer pull at.
//! - [`Snap`] knows the sides and middles of what stands around something, and the grid.
//! - [`Pull`] is a press on a handle that may become a drag, with its keys and a number that is typed.
//! - [`Signs`] are the icons of what has no look of its own, one in each square of the viewport.
//! - [`SceneOverlay`] is all of it for one viewport, with plates of words and the axes in the corner. It draws itself in one call.
//! - [`frame`], [`guide`], [`note`], [`note_beside`] and [`spot`] are what a drag shows.
//!
//! What a pull means stays with the program: that a door doesn't leave its wall, or that a point of a path lies on the ground.

mod handles;
mod marks;
mod pull;
mod scene;
mod shapes;
mod sight;
mod signs;
mod snap;

pub use handles::{Handle, HandleForm, Handles, Knob, Tip};
pub use marks::{frame, guide, note, note_beside, paint_cells, spot};
pub use pull::{Pull, PullKeys, PullStep};
pub use scene::{AWAY, Notice, OnScene, Plate, PlateCorner, PlateSign, SceneLabel, SceneOverlay, paint_reference};
pub use shapes::{Clicks, Form, Shape, Shapes};
pub use sight::{FlatSight, Sight, line_meets, plane_meets};
pub use signs::{Sign, SignPlace, Signs};
pub use snap::{Line, Meeting, Snap, Span, corner_at, corners_of, stepped};

use glam::Vec2;
use horizon_core::Color;

/// The quieter ink for a guide or a second boundary.
pub fn secondary_ink(color: Color) -> Color {
    color.with_alpha(color.a * 0.55)
}

/// How near the pointer has to be to a handle or a line, in logical pixels.
const NEAR: f32 = 8.0;

/// How far a point is from a line between two others.
fn away_from_line(point: Vec2, from: Vec2, to: Vec2) -> f32 {
    point.distance(from.lerp(to, share_of_line(point, from, to)))
}

/// Where on the way between two points another one is nearest to it, from 0 to 1.
fn share_of_line(point: Vec2, from: Vec2, to: Vec2) -> f32 {
    let along = to - from;
    ((point - from).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0)
}

/// Whether a point is inside of an area without dents, whichever way its corners go round.
fn is_inside(corners: &[Vec2], point: Vec2) -> bool {
    let mut side = 0.0_f32;
    corners.len() > 2
        && corners.iter().zip(corners.iter().cycle().skip(1)).all(|(from, to)| {
            let turn = (*to - *from).perp_dot(point - *from);
            let is_same = side * turn >= 0.0;
            if turn != 0.0 {
                side = turn;
            }
            is_same
        })
}
