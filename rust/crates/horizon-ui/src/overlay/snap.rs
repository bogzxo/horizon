//! What a pulled thing lands on: the sides and middles of its neighbours, a corner, or the grid.

use glam::{Vec2, Vec3};

use super::Sight;

/// The lowest and the highest corner of a box along the axes of the scene. A flat one is 0 thick.
pub type Span = (Vec3, Vec3);

/// A line of a box across an axis: one of its two sides, or the middle between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Low,
    Middle,
    High,
}

impl Line {
    const ALL: [Self; 3] = [Self::Low, Self::Middle, Self::High];

    fn of(self, (low, high): Span, axis: usize) -> f32 {
        match self {
            Self::Low => low[axis],
            Self::Middle => (low[axis] + high[axis]) * 0.5,
            Self::High => high[axis],
        }
    }
}

/// Two lines that have met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meeting {
    /// How far it goes along the axis for that.
    pub by: f32,
    /// Where the line of the neighbour is.
    pub at: f32,
    /// Which neighbour that is.
    pub other: usize,
}

/// What is pulled and what stands there, as it was when the pull began.
///
/// It counts along three axes. A flat scene uses the first two of them.
#[derive(Clone, Debug)]
pub struct Snap {
    own: Span,
    others: Vec<Span>,
    /// What it is in, whose lines count wherever it is.
    around: Option<Span>,
    reach: f32,
    mixes: bool,
}

impl Snap {
    #[must_use]
    pub fn new(own: Span, others: Vec<Span>) -> Self {
        Self { own, others, around: None, reach: f32::INFINITY, mixes: false }
    }

    /// Only what is at most `reach` beside it in the other directions is a neighbour, so that nothing keeps to the side of a
    /// house at the other end of a town.
    #[must_use]
    pub const fn within(mut self, reach: f32) -> Self {
        self.reach = reach;
        self
    }

    /// The middle of one also keeps to a side of another. That is right for a layout, where everything is a line of the page. In a
    /// room it would put half of a cupboard into the wall. Only the middle of what it is [`inside`](Self::inside) of is for middles,
    /// or a side that is pulled across a page would hang there.
    #[must_use]
    pub const fn mixed(mut self) -> Self {
        self.mixes = true;
        self
    }

    /// It is in this one, and keeps to its sides and its middle too. In a [`Meeting`] its number is the one after the last neighbour.
    #[must_use]
    pub const fn inside(mut self, around: Span) -> Self {
        self.around = Some(around);
        self
    }

    #[must_use]
    pub const fn own(&self) -> Span {
        self.own
    }

    /// The one with this number in a [`Meeting`].
    #[must_use]
    pub fn other(&self, number: usize) -> Option<Span> {
        self.others.get(number).copied().or(self.around.filter(|_| number == self.others.len()))
    }

    /// Those it is near to when it is moved by `by`, looking along `axis`.
    fn near(&self, axis: usize, by: Vec3) -> impl Iterator<Item = (usize, Span)> {
        let (low, high) = (self.own.0 + by, self.own.1 + by);
        let is_beside = move |at: usize, other: &Span| at == axis || (other.0[at] < high[at] + self.reach && other.1[at] > low[at] - self.reach);
        let beside = self.others.iter().copied().enumerate().filter(move |(_, other)| (0..3).all(|at| is_beside(at, other)));
        beside.chain(self.around.map(|around| (self.others.len(), around)))
    }

    /// The line of a neighbour that is nearest to one of its own `lines` when it is moved by `by`, if that is at most `within` away.
    /// `by` of the answer is how far all of it goes along `axis` then.
    #[must_use]
    pub fn meet(&self, axis: usize, lines: &[Line], by: Vec3, within: f32) -> Option<Meeting> {
        let own = |line: Line| line.of(self.own, axis) + by[axis];
        let is_a_pair = |other: usize, own: Line, their: Line| {
            let mixes = self.mixes && (their != Line::Middle || other < self.others.len());
            mixes || (own == Line::Middle) == (their == Line::Middle)
        };
        let ways = self.near(axis, by).flat_map(|(other, span)| {
            let pairs = lines.iter().flat_map(|own| Line::ALL.map(|their| (*own, their)));
            pairs.filter(move |(own, their)| is_a_pair(other, *own, *their)).map(move |(line, their)| {
                let at = their.of(span, axis);
                (at - own(line), Meeting { by: by[axis] + at - own(line), at, other })
            })
        });
        let near = ways.filter(|(shift, _)| shift.abs() <= within);
        near.min_by(|a, b| a.0.abs().total_cmp(&b.0.abs())).map(|(_, meeting)| meeting)
    }

    /// The side of a neighbour across `axis` that is at most `within` from `at`, for one side of it that is pulled there alone.
    #[must_use]
    pub fn side(&self, axis: usize, at: f32, within: f32) -> Option<Meeting> {
        let sides = self.near(axis, Vec3::ZERO).flat_map(|(other, span)| {
            [Line::Low, Line::High].map(|line| Meeting { by: line.of(span, axis) - at, at: line.of(span, axis), other })
        });
        sides.filter(|side| side.by.abs() <= within).min_by(|a, b| a.by.abs().total_cmp(&b.by.abs()))
    }

    /// How far it goes along `axis` when the pointer asks for `by`: to a line of a neighbour or of the grid, whichever is nearer.
    /// `at` is what lands on the grid, such as its origin. Without a grid only the neighbours hold it.
    #[must_use]
    pub fn settle(&self, axis: usize, by: Vec3, at: f32, grid: Option<f32>, within: f32) -> (f32, Option<Meeting>) {
        let on_grid = stepped(at + by[axis], grid) - at;
        let meeting = self.meet(axis, &Line::ALL, by, within);
        let is_nearer = |to: f32| grid.is_none() || (to - by[axis]).abs() <= (on_grid - by[axis]).abs();
        match meeting.filter(|meeting| is_nearer(meeting.by)) {
            Some(meeting) => (meeting.by, Some(meeting)),
            None => (on_grid, None),
        }
    }

    /// The line across `axis` where two have met, drawn along another axis: from the first to the last side of both.
    #[must_use]
    pub fn guide(&self, axis: usize, along: usize, meeting: &Meeting, by: Vec3) -> Option<(Vec3, Vec3)> {
        let (low, high) = self.other(meeting.other)?;
        let (own_low, own_high) = (self.own.0 + by, self.own.1 + by);
        let mut ends = [(own_low + own_high) * 0.5; 2];
        for (end, to) in ends.iter_mut().zip([low[along].min(own_low[along]), high[along].max(own_high[along])]) {
            (end[axis], end[along]) = (meeting.at, to);
        }
        Some((ends[0], ends[1]))
    }
}

/// A number on the next whole step, or as it is without one.
#[must_use]
pub fn stepped(value: f32, step: Option<f32>) -> f32 {
    step.filter(|step| *step > 0.0).map_or(value, |step| (value / step).round() * step)
}

/// The eight corners of a box.
#[must_use]
pub fn corners_of((low, high): Span) -> [Vec3; 8] {
    std::array::from_fn(|corner| {
        let side = |bit: usize| if corner >> bit & 1 == 1 { high[bit] } else { low[bit] };
        Vec3::new(side(0), side(1), side(2))
    })
}

/// The corner next to a point of the window, within `reach` pixels. Of several in the same spot it is the one in front.
#[must_use]
pub fn corner_at(sight: &impl Sight, corners: impl IntoIterator<Item = Vec3>, point: Vec2, reach: f32) -> Option<Vec3> {
    let seen = corners.into_iter().filter_map(|corner| {
        let away = sight.on_screen(corner)?.distance(point);
        // Two pixels are one spot.
        (away <= reach).then_some(((away * 0.5) as u32, sight.depth(corner), corner))
    });
    seen.min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).map(|(.., corner)| corner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::FlatSight;

    fn block(x: f32, y: f32, wide: f32, high: f32) -> Span {
        (Vec3::new(x, y, 0.0), Vec3::new(x + wide, y + high, 0.0))
    }

    /// A block of 10 by 10 at the origin, beside one of 20 by 20.
    fn beside() -> Snap {
        Snap::new(block(0.0, 0.0, 10.0, 10.0), vec![block(30.0, 0.0, 20.0, 20.0)])
    }

    #[test]
    fn it_stops_beside_a_neighbour_and_with_its_middle_at_the_middle() {
        let snap = beside();
        let to = |x: f32| snap.meet(0, &Line::ALL, Vec3::X * x, 2.0);
        let beside = to(18.5).expect("its right side is near the left one of the other");
        assert_eq!((beside.by, beside.at, beside.other), (20.0, 30.0, 0));
        assert_eq!(to(34.0).map(|meeting| meeting.at), Some(40.0));
        assert_eq!(to(10.0), None);
    }

    #[test]
    fn a_middle_keeps_to_a_side_only_where_somebody_asked_for_it() {
        // Its middle is at 5, so it would be at the left side of the other after 25.
        assert_eq!(beside().meet(0, &Line::ALL, Vec3::X * 25.0, 2.0), None);
        let mixed = beside().mixed();
        assert_eq!(mixed.meet(0, &Line::ALL, Vec3::X * 25.5, 2.0).map(|meeting| meeting.by), Some(25.0));
    }

    #[test]
    fn a_pulled_side_only_looks_for_itself() {
        let snap = beside();
        assert_eq!(snap.meet(0, &[Line::High], Vec3::X * 19.0, 2.0).map(|meeting| meeting.at), Some(30.0));
        assert_eq!(snap.meet(0, &[Line::Low], Vec3::X * 19.0, 2.0), None);
    }

    #[test]
    fn a_side_that_is_pulled_alone_stops_at_the_nearer_side_and_not_at_a_middle() {
        let snap = beside();
        let to = |at: f32| snap.side(0, at, 2.0);
        assert_eq!(to(29.0), Some(Meeting { by: 1.0, at: 30.0, other: 0 }));
        assert_eq!(to(51.5).map(|side| side.at), Some(50.0));
        assert_eq!(to(40.5), None, "the middle of the other is at 40");
        assert_eq!(to(27.0), None);
        let far = Snap::new(block(0.0, 0.0, 10.0, 10.0), vec![block(30.0, 500.0, 20.0, 20.0)]).within(2.0);
        assert_eq!(far.side(0, 29.0, 2.0), None);
    }

    #[test]
    fn what_is_far_aside_is_no_neighbour() {
        let own = block(0.0, 0.0, 10.0, 10.0);
        let far = Snap::new(own, vec![block(30.0, 500.0, 20.0, 20.0)]);
        assert!(far.meet(0, &Line::ALL, Vec3::X * 19.0, 2.0).is_some());
        assert!(far.within(2.0).meet(0, &Line::ALL, Vec3::X * 19.0, 2.0).is_none());
    }

    #[test]
    fn what_it_is_in_holds_it_too() {
        let snap = beside().inside(block(-100.0, -100.0, 400.0, 400.0));
        let left = snap.meet(0, &Line::ALL, Vec3::X * -99.0, 2.0).expect("the left side of the page");
        assert_eq!((left.by, left.other), (-100.0, 1));
        assert_eq!(snap.other(1), Some(block(-100.0, -100.0, 400.0, 400.0)));
        assert_eq!(snap.other(2), None);
    }

    #[test]
    fn the_nearer_one_of_a_neighbour_and_the_grid_holds_it() {
        let snap = beside();
        assert_eq!(snap.settle(0, Vec3::X * 19.0, 0.0, Some(8.0), 2.0).0, 20.0);
        let (by, meeting) = snap.settle(0, Vec3::X * 18.1, 0.0, Some(18.0), 2.0);
        assert_eq!((by, meeting), (18.0, None));
        assert_eq!(snap.settle(0, Vec3::X * 12.3, 0.0, None, 2.0).0, 12.3);
    }

    #[test]
    fn a_guide_reaches_over_both() {
        let snap = beside();
        let by = Vec3::new(20.0, 40.0, 0.0);
        let meeting = snap.meet(0, &Line::ALL, by, 1.0).expect("they touch at 30");
        assert_eq!(snap.guide(0, 1, &meeting, by), Some((Vec3::new(30.0, 0.0, 0.0), Vec3::new(30.0, 50.0, 0.0))));
    }

    #[test]
    fn the_corner_in_front_is_meant() {
        let sight = FlatSight { origin: Vec2::ZERO, zoom: 10.0, is_up: false };
        let corners = [Vec3::new(1.0, 1.0, -5.0), Vec3::new(1.0, 1.0, 0.0), Vec3::new(9.0, 9.0, 0.0)];
        assert_eq!(corner_at(&sight, corners, Vec2::new(12.0, 10.0), 18.0), Some(corners[1]));
        assert_eq!(corner_at(&sight, corners, Vec2::new(50.0, 50.0), 18.0), None);
        assert_eq!(corners_of(block(0.0, 0.0, 2.0, 3.0))[3], Vec3::new(2.0, 3.0, 0.0));
    }
}
