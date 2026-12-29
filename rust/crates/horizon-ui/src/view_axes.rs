//! The axes of a space in the corner of a viewport, as somebody sees them who looks into it. Their ends are buttons that look from there.

use horizon_core::{Quat, Rect, Vec2, Vec3};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{corner, ink_on, line, parts, space, text};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// The side of the square that they take.
pub const SIDE: f32 = (ARM + DISC) * 2.0;
/// From the middle to the middle of an end, and how large that is.
const ARM: f32 = space::APART + space::HAIR;
const DISC: f32 = space::INNER;

const LETTERS: [&str; 3] = ["X", "Y", "Z"];
/// The names of the sides that the ends look from, in the order of [`End::number`].
pub const SIDES: [&str; 6] = ["Right", "Left", "Top", "Bottom", "Front", "Back"];

/// One end of an axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct End {
    /// 0, 1 or 2 for X, Y or Z.
    pub axis: usize,
    /// The end that the axis points to, which has the letter.
    pub is_ahead: bool,
    /// Its middle.
    pub at: Vec2,
    /// How far it comes towards whoever looks, from -1 to 1.
    near: f32,
}

impl End {
    /// Which of the six it is: the two of X, then those of Y and of Z, each time the one ahead first.
    #[must_use]
    pub const fn number(&self) -> usize {
        self.axis * 2 + !self.is_ahead as usize
    }

    /// The side that one looks from there, such as `Right`.
    #[must_use]
    pub const fn side(&self) -> &'static str {
        SIDES[self.number()]
    }

    #[must_use]
    pub fn area(&self) -> Rect {
        Rect::from_min_size(self.at - Vec2::splat(DISC), Vec2::splat(DISC * 2.0))
    }
}

/// The six ends in `area`, the farthest first, so that each one covers those before it. `turn` is how whoever looks is turned in the
/// space, where ahead is -Z and up is Y.
#[must_use]
pub fn ends(area: Rect, turn: Quat) -> [End; 6] {
    let seen = turn.inverse();
    let mut ends = std::array::from_fn(|at| {
        let (axis, is_ahead) = (at / 2, at % 2 == 0);
        let way = seen
            * if is_ahead {
                Vec3::AXES[axis]
            } else {
                -Vec3::AXES[axis]
            };
        End {
            axis,
            is_ahead,
            at: area.center() + Vec2::new(way.x, -way.y) * ARM,
            near: way.z,
        }
    });
    ends.sort_by(|a: &End, b| a.near.total_cmp(&b.near));
    ends
}

/// The axes as a control. It reports [`Action::Selected`] with the [`number`](End::number) of the end that was pressed. The ends
/// behind the axes are there while the pointer or the keyboard is.
#[derive(Clone, Copy, Debug)]
pub struct ViewAxes {
    pub turn: Quat,
    /// Where the pointer is, while it is over them.
    pub over: Option<Vec2>,
    /// The end that has the keyboard, by its number.
    at: usize,
}

impl ViewAxes {
    #[must_use]
    pub const fn new(turn: Quat) -> Self {
        Self {
            turn,
            over: None,
            at: 0,
        }
    }

    /// The end at a point, the nearest one where two of them are.
    #[must_use]
    pub fn end_at(&self, area: Rect, point: Vec2) -> Option<End> {
        ends(area, self.turn)
            .into_iter()
            .rfind(|end| end.at.distance(point) <= DISC)
    }
}

impl Widget for ViewAxes {
    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.end_at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let mut ends = ends(bounds, self.turn);
        ends.sort_by_key(End::number);
        let button = |end: End| AccessNode::new(Role::Button, end.side(), end.area());
        Some(AccessNode::new(Role::Toolbar, "Look from", bounds).with_children(ends.map(button)))
    }

    fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
        Vec2::splat(SIDE)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let area = ctx.bounds;
        let theme = ctx.theme;
        let over = self
            .over
            .filter(|point| area.center().distance(*point) <= SIDE * 0.5);
        let hot = over.and_then(|point| self.end_at(area, point));
        let is_open = over.is_some() || ctx.focus_visible();
        if is_open {
            ctx.canvas.circle(area.center(), SIDE * 0.5, theme.plate());
        }
        for end in ends(area, self.turn) {
            let color = theme.axis(end.axis);
            let is_hot = hot.is_some_and(|hot| hot.number() == end.number());
            let fill = if is_hot {
                color.lerp(theme.ink(), 0.3)
            } else {
                color
            };
            if end.is_ahead {
                ctx.canvas.line(area.center(), end.at, line::MARK, color);
                ctx.canvas.circle(end.at, DISC, fill);
                parts::word_in_middle(
                    ctx.canvas,
                    parts::bold(),
                    end.area(),
                    LETTERS[end.axis],
                    text::SMALL,
                    ink_on(fill),
                );
            } else if is_open {
                ctx.canvas.circle(end.at, DISC, theme.plate());
                ctx.canvas.stroke_rect(end.area(), DISC, line::CARET, fill);
            }
            if ctx.focus_visible() && end.number() == self.at {
                parts::ring(ctx.canvas, theme, end.area(), corner::FLOAT);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = ctx
                    .bounds
                    .contains(pointer.position)
                    .then_some(pointer.position);
                if over != self.over {
                    self.over = over;
                    ctx.redraw();
                }
                if pointer.phase == Phase::Down
                    && pointer.button == MouseButton::Left
                    && let Some(end) = self.end_at(ctx.bounds, pointer.position)
                {
                    self.at = end.number();
                    ctx.emit(Action::Selected(self.at));
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                match key {
                    Key::Right | Key::Down => self.at = (self.at + 1) % SIDES.len(),
                    Key::Left | Key::Up => self.at = (self.at + SIDES.len() - 1) % SIDES.len(),
                    Key::Enter | Key::KeypadEnter | Key::Space => {
                        ctx.emit(Action::Selected(self.at))
                    }
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    const AREA: Rect = Rect::new(100.0, 50.0, SIDE, SIDE);

    fn end(turn: Quat, side: &str) -> End {
        ends(AREA, turn)
            .into_iter()
            .find(|end| end.side() == side)
            .unwrap()
    }

    #[test]
    fn the_axes_lie_as_they_are_seen() {
        let middle = AREA.center();
        // From the front X goes to the right, Y goes up, and Z comes towards whoever looks.
        let front = Quat::IDENTITY;
        assert!((end(front, "Right").at - middle - Vec2::new(ARM, 0.0)).length() < 1e-3);
        assert!((end(front, "Top").at - middle - Vec2::new(0.0, -ARM)).length() < 1e-3);
        assert_eq!(ends(AREA, front)[5].side(), "Front");
        assert_eq!(ends(AREA, front)[0].side(), "Back");
        // From the right it is X that comes, and Z goes to the left.
        let right = Quat::from_rotation_y(FRAC_PI_2);
        assert_eq!(ends(AREA, right)[5].side(), "Right");
        assert!((end(right, "Front").at - middle - Vec2::new(-ARM, 0.0)).length() < 1e-3);
    }

    #[test]
    fn a_press_takes_the_end_in_front() {
        let axes = ViewAxes::new(Quat::IDENTITY);
        assert_eq!(
            axes.end_at(AREA, AREA.center()).map(|end| end.side()),
            Some("Front")
        );
        assert_eq!(axes.end_at(AREA, AREA.min()), None);
        let node = axes.access_node(AREA).expect("it says what it is");
        assert_eq!(
            node.children
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            SIDES
        );
    }
}
