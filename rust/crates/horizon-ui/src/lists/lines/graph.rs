//! The lines of a graph beside a list, such as the branches of a repository beside its commits.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Canvas;

use crate::Theme;
use crate::look::{Family, Ink, line, space};
use crate::theme::Tone;

/// From one lane to the next.
const STEP: f32 = 14.0;
/// More lanes than this would leave the names no room. The others end at the edge.
const MOST: usize = 5;
const POINT: f32 = 4.0;
/// The one that stands out is larger.
const LARGE: f32 = 5.5;
const BEND_STEPS: usize = 14;

/// The color of a line of a graph by its number. Two that follow each other are never alike.
pub const fn lane_ink(index: usize) -> Ink {
    const INKS: [Ink; 6] = [
        Ink::Tone(Tone::Info),
        Ink::Kind(Family::Script),
        Ink::Kind(Family::Motion),
        Ink::Kind(Family::Material),
        Ink::Kind(Family::Sound),
        Ink::Kind(Family::Scene),
    ];
    INKS[index % INKS.len()]
}

/// What leads from the middle of a line of the list to the middle of the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lead {
    /// The lanes, counted from the left.
    pub from: usize,
    pub to: usize,
    /// See [`lane_ink`].
    pub color: usize,
}

/// The part of a graph that is beside one line of a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineGraph {
    /// How many lanes the whole graph has. It decides where the names begin, so it is the same on every line.
    pub lanes: usize,
    /// The lane of the point that stands for the line, and its color.
    pub lane: usize,
    pub color: usize,
    /// The point stands out, such as the commit that is checked out.
    pub is_large: bool,
    /// It is a ring, such as a merge.
    pub is_ring: bool,
    pub leads: Vec<Lead>,
}

impl LineGraph {
    /// The room that it takes at the left of the names.
    pub(super) fn width(&self) -> f32 {
        self.lanes.clamp(1, MOST) as f32 * STEP + space::NEAR
    }
}

fn x_of(place: Rect, lane: usize) -> f32 {
    place.x + space::INNER + space::NEAR + lane as f32 * STEP
}

/// Paints the graph beside the lines in `area`. `lines` are those of them that have a part of it, with their places, from the top
/// down, and the one above the first one in sight, as what leads from there ends in sight.
pub(super) fn paint(canvas: &mut Canvas, t: &Theme, area: Rect, lines: &[(Rc<LineGraph>, Rect)]) {
    let (Some((graph, first)), Some((_, last))) = (lines.first(), lines.last()) else {
        return;
    };
    // What leads on from the last one leads nowhere.
    let bottom = last.bottom().min(area.bottom());
    let room = space::INNER + graph.width();
    canvas.clipped(
        Rect::new(first.x, area.y, room, (bottom - area.y).max(0.0)),
        |canvas| {
            for (graph, place) in lines {
                let from = place.center().y;
                for lead in &graph.leads {
                    let ways = [x_of(*place, lead.from), x_of(*place, lead.to)];
                    bend(
                        canvas,
                        ways,
                        [from, from + place.height],
                        t.ink_by(lane_ink(lead.color)),
                    );
                }
            }
            for (graph, place) in lines {
                let center = Vec2::new(x_of(*place, graph.lane), place.center().y);
                let radius = if graph.is_large { LARGE } else { POINT };
                canvas.circle(center, radius, t.ink_by(lane_ink(graph.color)));
                if graph.is_ring {
                    canvas.circle(center, radius - line::MARK, t.panel());
                }
            }
        },
    );
}

/// A line from the middle of a row to the middle of the next one, which leaves and arrives straight.
fn bend(canvas: &mut Canvas, [from, to]: [f32; 2], [top, bottom]: [f32; 2], color: Color) {
    let (start, end) = (Vec2::new(from, top), Vec2::new(to, bottom));
    if from == to {
        canvas.line(start, end, line::MARK, color);
        return;
    }
    let bow = Vec2::new(0.0, (bottom - top) * 0.55);
    let points: Vec<Vec2> = (0..=BEND_STEPS)
        .map(|step| {
            let t = step as f32 / BEND_STEPS as f32;
            let u = 1.0 - t;
            u * u * u * start
                + 3.0 * u * u * t * (start + bow)
                + 3.0 * u * t * t * (end - bow)
                + t * t * t * end
        })
        .collect();
    canvas.polyline(&points, line::MARK, color);
}
