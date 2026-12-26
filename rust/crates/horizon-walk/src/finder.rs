//! Ways over a ground.
use glam::Vec3;
use navmesh_rs::crowd::PathCorridor;
use navmesh_rs::detour::{DefaultFilter, NavMeshQuery, STRAIGHTPATH_END, StraightPathPoint};
use navmesh_rs::{Error, Limits, Workspace};
use serde::{Deserialize, Serialize};

use crate::Ground;

/// Pieces of ground that a search looks at before it gives up and gives the way to the nearest place it came to.
const MOST_NODES: usize = 8192;
/// Pieces of ground in one way.
const LONGEST: usize = 1024;
/// Corners of one way.
const MOST_CORNERS: usize = 1024;
/// Metres down to the ground below a place in the air.
const DOWN: f32 = 100.0;
/// Pieces of ground above each other that are looked at below a place.
const FLOORS: usize = 64;
/// How many times its own radius somebody looks ahead for a shorter way.
const AHEAD: f32 = 30.0;

/// A place on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub place: Vec3,
    piece: u64,
}

/// What somebody remembers of the way they are on. It belongs to the ground that it was found on, and stays right while the
/// ground changes: [`Finder::go_on`] says when it leads over something that isn't there any more.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Way {
    /// The pieces of ground from where they are to the end.
    pieces: Vec<u64>,
    at: Vec3,
    end: Vec3,
    whole: bool,
}

impl Way {
    /// Where it ends.
    pub fn end(&self) -> Vec3 {
        self.end
    }

    /// Whether it leads to where it was meant to. Otherwise it ends at the nearest place that can be reached.
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// What comes next on a way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// Where to go now, in a straight line. When it is reached there is another one.
    pub to: Vec3,
    /// Whether that is the end of the way.
    pub is_last: bool,
    /// Where on the ground they are now.
    pub on: Vec3,
}

/// Asks a ground. It is made anew whenever somebody has a question, and one serves all who ask at the same moment.
pub struct Finder<'a> {
    ground: &'a Ground,
    /// For what is close by.
    near: NavMeshQuery<'a>,
    /// For whole ways, once somebody looks for one.
    far: Option<NavMeshQuery<'a>>,
    filter: DefaultFilter,
    ws: Workspace,
    corners: Vec<StraightPathPoint>,
}

impl<'a> Finder<'a> {
    /// `None` when there is no memory for it.
    pub fn new(ground: &'a Ground) -> Option<Self> {
        let near = NavMeshQuery::new(ground.nav(), 64).ok()?;
        let ws = Workspace::with_limits(Limits { max_bytes: 16 << 20, ..Limits::default() });
        Some(Self { ground, near, far: None, filter: DefaultFilter::default(), ws, corners: Vec::new() })
    }

    /// Where somebody at a place stands, or whoever is there in the air would land. When there is no ground below, it is the
    /// nearest place at most `within` metres away.
    pub fn stand(&self, place: Vec3, within: f32) -> Option<Spot> {
        self.below(place).or_else(|| self.nearest(place, within))
    }

    /// The nearest place on the ground at most `within` metres away.
    pub fn nearest(&self, place: Vec3, within: f32) -> Option<Spot> {
        if !(place.is_finite() && within.is_finite() && within >= 0.0) {
            return None;
        }
        // The ground is a little coarser than what is really there.
        let slack = self.ground.figure().step_height + 0.2;
        let half = [within + 0.01, within + slack, within + 0.01];
        let (piece, found, _) = self.near.find_nearest_poly(&place.to_array(), &half, &self.filter).ok()?;
        let found = Vec3::from_array(found);
        let away = found - place;
        let away = away.with_y((away.y.abs() - slack).max(0.0)).length();
        (piece != 0 && away <= within + 0.01).then_some(Spot { place: found, piece })
    }

    fn below(&self, place: Vec3) -> Option<Spot> {
        if !place.is_finite() {
            return None;
        }
        let figure = self.ground.figure();
        // Feet may be a little below the ground they stand on.
        let top = place.y + figure.step_height + 0.2;
        let middle = [place.x, top - DOWN * 0.5, place.z];
        let mut pieces = Vec::new();
        self.near.query_polygons(&middle, &[0.01, DOWN * 0.5, 0.01], &self.filter, &mut pieces, FLOORS).ok()?;
        let on = pieces.into_iter().filter_map(|piece| {
            let (found, over) = self.near.closest_point_on_poly(piece, &place.to_array()).ok()?;
            (over && found[1] <= top).then_some(Spot { place: Vec3::from_array(found), piece })
        });
        // The first of several at the same height, so that it doesn't depend on anything else.
        on.reduce(|best, one| if one.place.y > best.place.y { one } else { best })
    }

    /// Whether the way from one place to another is a straight line over the ground.
    pub fn is_straight(&self, from: Spot, to: Vec3) -> bool {
        let hit = self.near.raycast(from.piece, &from.place.to_array(), &to.to_array(), &self.filter, 256);
        hit.is_ok_and(|(hit, _)| {
            // The line may have gone on a floor above or below.
            hit.t > 1.0 && hit.path.last().is_some_and(|last| {
                let on = self.near.closest_point_on_poly(*last, &to.to_array());
                on.is_ok_and(|(on, _)| (on[1] - to.y).abs() < self.ground.figure().height * 0.5)
            })
        })
    }

    /// Looks for a way. When nothing leads there, it is the way to the nearest place that can be reached, see
    /// [`Way::is_whole`].
    pub fn search(&mut self, from: Spot, to: Spot, way: &mut Way) {
        way.clear();
        if self.far.is_none() {
            self.far = NavMeshQuery::new(self.ground.nav(), MOST_NODES).ok();
        }
        let Some(query) = &mut self.far else { return };
        let (start, end) = (from.place.to_array(), to.place.to_array());
        let found = query.find_path(from.piece, to.piece, &start, &end, &self.filter, &mut way.pieces, LONGEST);
        let Some(last) = way.pieces.last().copied().filter(|_| found.is_ok()) else {
            way.clear();
            return;
        };
        way.whole = last == to.piece;
        way.at = from.place;
        way.end = match way.whole {
            true => to.place,
            false => query.closest_point_on_poly_boundary(last, &end).map_or(from.place, Vec3::from_array),
        };
    }

    /// All corners of a way with its end, without the place where it begins.
    pub fn corners(&mut self, way: &Way) -> Vec<Vec3> {
        self.corners.clear();
        let (at, end) = (way.at.to_array(), way.end.to_array());
        let found = self.near.find_straight_path(&at, &end, &way.pieces, &mut self.corners, MOST_CORNERS, 0);
        if found.is_err() || self.corners.is_empty() {
            return Vec::new();
        }
        // The first is where it begins.
        let corners: Vec<_> = self.corners.iter().skip(1).map(|corner| Vec3::from_array(corner.pos)).collect();
        if corners.is_empty() { vec![way.end] } else { corners }
    }

    /// Says where to go next for somebody who stands `at` a place, and notes how far they are. `None` when the way has gone
    /// from under their feet or they are off it, and have to look for another one.
    pub fn go_on(&mut self, way: &mut Way, at: Vec3) -> Option<Step> {
        self.gone_on(way, at).ok().flatten()
    }

    fn gone_on(&mut self, way: &mut Way, at: Vec3) -> Result<Option<Step>, Error> {
        let is_there = |piece: &u64| self.near.is_valid_poly_ref(*piece, &self.filter);
        if way.pieces.is_empty() || !way.pieces.iter().all(is_there) {
            return Ok(None);
        }
        let figure = *self.ground.figure();
        let mut corridor = PathCorridor::new(&mut self.ws, LONGEST)?;
        corridor.reset(way.pieces[0], way.at.to_array())?;
        corridor.set_corridor(way.end.to_array(), &way.pieces)?;
        corridor.move_position(at.to_array(), &mut self.near, &self.filter)?;
        let on = Vec3::from_array(corridor.position());
        // Something has pushed them away, or they fell.
        let off = on - at;
        if off.with_y(0.0).length() > figure.radius || off.y.abs() > figure.height {
            return Ok(None);
        }
        self.corners.clear();
        // The place where they are counts as one of the three, and so does a corner that they have just reached. Both are left out
        // of what comes back.
        corridor.find_corners(&self.near, &mut self.corners, 3)?;
        if let Some(next) = self.corners.first() {
            corridor.optimize_visibility(next.pos, figure.radius * AHEAD, &mut self.near, &self.filter)?;
        }
        way.pieces.clear();
        way.pieces.extend_from_slice(corridor.path());
        way.at = on;
        let next = self.corners.first();
        let is_last = next.is_none_or(|corner| corner.flags & STRAIGHTPATH_END != 0);
        let to = next.map_or(way.end, |corner| Vec3::from_array(corner.pos));
        Ok(Some(Step { to, is_last, on }))
    }
}

impl Ground {
    /// The nearest place on it at most `within` metres away.
    pub fn nearest(&self, place: Vec3, within: f32) -> Option<Vec3> {
        Finder::new(self)?.nearest(place, within).map(|spot| spot.place)
    }

    /// A way between two places, with its end and without its start. `None` when nothing leads there.
    pub fn path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let mut finder = Finder::new(self)?;
        let within = self.figure().radius * 2.0;
        let (from, to) = (finder.stand(from, within)?, finder.stand(to, within)?);
        let mut way = Way::default();
        finder.search(from, to, &mut way);
        (!way.is_empty() && way.is_whole()).then(|| finder.corners(&way)).filter(|corners| !corners.is_empty())
    }
}
