//! Brushes that change hair: they comb, smooth and cut the guides of a [`HairStyle`], and the strands go along. Hex, tools of agents and
//! games use the same ones.
//!
//! All places are on the figure at rest, in meters. A guide keeps its root and the length of each of its pieces, and stays out of the head.

use std::sync::Arc;

use glam::{Quat, Vec3};

use super::Groom;
use super::field::HeadField;
use super::style::{GuideMark, HairRing, HairShade, HairStyle, LONGEST, MOST_PARTING_POINTS, MOST_PARTINGS, MOST_RINGS, Parting};

/// Meters that guides keep from the head, because strands stand around them. One that is nearer in the file may stay as near.
const APART: f32 = 0.003;
/// How often the lengths and the head are looked at in turn.
const ROUNDS: usize = 4;
/// A brush takes steps of so much of its radius, so that it doesn't jump over hair.
const STEP: f32 = 0.25;
const MOST_STEPS: usize = 64;
/// Allow rounding in the scalp distance and segment solver.
const SMOOTH_SLOP: f32 = 0.00002;
/// Meters from the pointer at which hair is still picked, and how much further away a guide may be for each meter that it is nearer to it.
const REACH: f32 = 0.012;
const RATHER: f32 = 3.0;
/// The most a parting may raise the hair above its old shape near the scalp, in meters.
const PARTING_LIFT: f32 = 0.003;
/// Distance from the picked strand within which a tie can gather the bundle.
const TIE_REACH: f32 = 0.06;

/// A ball that somebody moves over the hair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// In meters.
    pub radius: f32,
    /// How far hair goes along, from 0 to 1.
    pub strength: f32,
    /// The share of the radius on which it gets weaker toward its edge, from 0 to 1.
    pub falloff: f32,
    /// Whether the other side of the head gets the same stroke.
    pub is_mirrored: bool,
    /// Whether bending keeps the length each guide segment had when the stroke began.
    pub keeps_length: bool,
    /// How much the ends of a cut may vary between strands, from 0 to 1.
    pub uneven_ends: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self { radius: 0.03, strength: 1.0, falloff: 0.6, is_mirrored: true, keeps_length: true, uneven_ends: 0.0 }
    }
}

impl Brush {
    fn is_one(&self) -> bool {
        self.radius > 0.0 && [self.radius, self.strength, self.falloff].iter().all(|value| value.is_finite())
    }

    /// How much of a stroke arrives so far from the middle.
    fn weight(&self, away: f32) -> f32 {
        let (share, falloff) = (away / self.radius, self.falloff.clamp(0.0, 1.0));
        if share >= 1.0 {
            return 0.0;
        }
        let left = ((1.0 - share) / falloff.max(1.0e-3)).min(1.0);
        left * left * (3.0 - 2.0 * left) * self.strength.clamp(0.0, 1.0)
    }

    /// A stroke, and the one on the other side of the head.
    fn sides(&self, from: Vec3, to: Vec3) -> impl Iterator<Item = (Vec3, Vec3)> + Clone {
        let mirrored = |place: Vec3| place.with_x(-place.x);
        std::iter::once((from, to)).chain(self.is_mirrored.then(|| (mirrored(from), mirrored(to))))
    }
}

/// A map painted into each guide.
#[derive(Clone, Copy)]
pub enum GuideMap {
    Density,
    Frizz,
    Wave,
    Clump,
}

impl GuideMap {
    pub fn value(self, mark: &mut GuideMark) -> &mut u8 {
        match self {
            Self::Density => &mut mark.density,
            Self::Frizz => &mut mark.frizz,
            Self::Wave => &mut mark.wave,
            Self::Clump => &mut mark.clump,
        }
    }

    pub fn amount(self, mut mark: GuideMark) -> u8 {
        *self.value(&mut mark)
    }
}

/// Hair under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picked {
    pub guide: u32,
    /// Where on the guide, from 0 at the root to 1.
    pub at: f32,
    pub place: Vec3,
}

/// The brushes for the hair of one groom.
#[derive(Debug)]
pub struct Brushes {
    groom: Arc<Groom>,
    head: Arc<HeadField>,
    /// Meters that each guide point has to stay away from the head.
    apart: Vec<f32>,
    /// The deepest scalp contact per guide in the underlying groom.
    skin_contacts: Vec<f32>,
}

#[derive(Clone, Copy, Default)]
struct SmoothHeight {
    distance: f32,
    lift: f32,
}

impl Brushes {
    pub fn new(groom: Arc<Groom>, head: Arc<HeadField>) -> Self {
        let apart = (0..groom.guide_places.len()).map(|at| head.distance(groom.guide_place(at)).clamp(0.0, APART)).collect();
        let mut places = vec![Vec3::ZERO; groom.points as usize];
        let skin_contacts = (0..groom.guides() as usize).map(|guide| {
            let count = places.len();
            for (point, place) in places.iter_mut().enumerate() {
                *place = groom.guide_place(guide * count + point);
            }
            guide_contact(&places, &GuideMark::default(), &head).map_or(0.0, |(_, _, depth)| depth)
        }).collect();
        Self { groom, head, apart, skin_contacts }
    }

    /// Moves the hair under the brush from one place to another. Says whether anything has changed.
    pub fn comb(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        self.comb_from(style, None, brush, from, to)
    }

    pub fn comb_from(&self, style: &mut HairStyle, before: Option<&HairStyle>, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        let steps = steps(brush, from, to);
        let way = |(from, to): (Vec3, Vec3)| (to - from) / steps as f32;
        self.bend(style, before, brush, [from, to], false, |step, side, mark, points, moves| {
            let drag = way(side);
            let middle = side.0 + drag * (step as f32 + 0.5);
            let last = last_point(mark, points.len());
            let mut weight = 0.0f32;
            for (at, (point, more)) in points.iter().zip(moves.iter_mut()).enumerate().skip(1) {
                // Whatever hangs from the hair under the brush goes along with it.
                if at <= last {
                    weight = weight.max(brush.weight(point.distance(middle)));
                }
                *more += drag * weight;
            }
            if let Some((tip, end)) = grown_tip(points, mark) {
                let extra = brush.weight(nearest(tip, end, middle, middle).2);
                let last = points.len() - 1;
                let additional = drag * (extra - weight).max(0.0);
                moves[last - 1] += additional * 0.5;
                moves[last] += additional;
            }
        })
    }

    /// Takes bends out of the hair under the brush.
    pub fn smooth(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        self.smooth_from(style, None, brush, from, to)
    }

    pub fn smooth_from(&self, style: &mut HairStyle, before: Option<&HairStyle>, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        let steps = steps(brush, from, to);
        self.bend(style, before, brush, [from, to], true, |step, (from, to), mark, points, moves| {
            let middle = from.lerp(to, (step as f32 + 0.5) / steps as f32);
            let grown = grown_tip(points, mark).map_or(0.0, |(tip, end)| brush.weight(nearest(tip, end, middle, middle).2));
            let last = last_point(mark, points.len()).min(points.len() - 2);
            for at in 1..=last {
                let weight = brush.weight(points[at].distance(middle)).max(if at == last { grown } else { 0.0 });
                moves[at] += ((points[at - 1] + points[at + 1]) * 0.5 - points[at]) * (0.5 * weight);
            }
        })
    }

    /// Cuts all hair that the brush goes through, there where it comes nearest to the middle of the brush.
    pub fn cut(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        self.cut_in(style, brush, from, to, Vec3::ZERO)
    }

    /// Cuts through the whole thickness of the hair inside a viewport stroke.
    pub fn cut_through(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3, ahead: Vec3) -> bool {
        let Some(ahead) = ahead.try_normalize() else { return false };
        self.cut_in(style, brush, from, to, ahead)
    }

    fn cut_in(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3, ahead: Vec3) -> bool {
        let long = self.groom.points as usize;
        if !self.takes(style, from, to) || !brush.is_one() {
            return false;
        }
        let uneven = (255.0 * brush.uneven_ends.clamp(0.0, 1.0)).round() as u8;
        let mut is_changed = false;
        for (side, (from, to)) in brush.sides(from, to).enumerate() {
            let ahead = if side == 0 { ahead } else { ahead.with_x(-ahead.x) };
            let project = |place: Vec3| {
                let relative = place - from;
                relative - ahead * relative.dot(ahead)
            };
            let swept = project(to);
            for (points, mark) in style.places.chunks_exact(long).zip(&mut style.marks) {
                let mut best = (brush.radius, mark.length);
                // Keep checking the original guide after a cut so repeat passes do not shorten it further.
                let original = points.windows(2).enumerate()
                    .map(|(at, pair)| (pair[0], pair[1], at as f32 / (long - 1) as f32, 1.0 / (long - 1) as f32));
                let extended = grown_tip(points, mark).map(|(tip, end)| (tip, end, 1.0, mark.length - 1.0));
                for (first, last, at, share) in original.chain(extended) {
                    let (on, _, away) = nearest(project(first), project(last), Vec3::ZERO, swept);
                    if away < best.0 {
                        best = (away, at + on * share);
                    }
                }
                if best.1 < mark.length {
                    mark.length = best.1;
                    mark.uneven_ends = uneven;
                    is_changed = true;
                }
            }
        }
        is_changed
    }

    /// Adds length along the guide's existing course and then along its last segment.
    pub fn grow(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        self.resize(style, brush, from, to, true)
    }

    pub fn resize(&self, style: &mut HairStyle, brush: &Brush, from: Vec3, to: Vec3, grows: bool) -> bool {
        let travel = from.distance(to);
        if !self.takes(style, from, to) || !brush.is_one() || travel == 0.0 || !travel.is_finite() {
            return false;
        }
        let long = self.groom.points as usize;
        let steps = steps(brush, from, to);
        let span = travel / steps as f32 * if grows { 1.0 } else { -1.0 };
        let mut changed = false;
        for (points, mark) in style.places.chunks_exact(long).zip(&mut style.marks) {
            if (grows && mark.length >= LONGEST) || mark.density == 0 || weight_on_guide(points, mark, brush, from, to) == 0.0 {
                continue;
            }
            let meters = points.windows(2).map(|pair| pair[0].distance(pair[1])).sum::<f32>();
            if meters <= 1.0e-5 {
                continue;
            }
            for at in 0..steps {
                let middle = from.lerp(to, (at as f32 + 0.5) / steps as f32);
                let weight = weight_on_guide(points, mark, brush, middle, middle);
                if weight > 0.0 {
                    let wanted = (mark.length + span * weight / meters).clamp(0.0, LONGEST);
                    let length = if grows { self.growth_that_fits(points, mark.length, wanted) } else { wanted };
                    changed |= length != mark.length;
                    mark.length = length;
                }
            }
        }
        changed
    }

    fn growth_that_fits(&self, points: &[Vec3], old: f32, wanted: f32) -> f32 {
        if wanted <= 1.0 {
            return wanted;
        }
        let tip = points[points.len() - 1];
        let way = (tip - points[points.len() - 2]) * (points.len() - 1) as f32;
        let start = old.max(1.0);
        let steps = ((wanted - start) * way.length() / APART).ceil().clamp(1.0, MOST_STEPS as f32) as usize;
        let mut last = start;
        for at in 1..=steps {
            let length = start + (wanted - start) * (at as f32 / steps as f32);
            if self.head.distance(tip + way * (length - 1.0)) < 0.0 {
                break;
            }
            last = length;
        }
        last.max(old)
    }

    /// Paints a guide map. Fractions of a byte carry from one move to the next in the same stroke.
    pub fn paint_map(
        &self, style: &mut HairStyle, brush: &Brush, [from, to]: [Vec3; 2],
        map: GuideMap, increases: bool, fractions: &mut [f32],
    ) -> bool {
        let travel = from.distance(to);
        if !self.takes(style, from, to) || !brush.is_one() || !travel.is_finite() || travel == 0.0 || fractions.len() != style.marks.len() {
            return false;
        }
        let steps = steps(brush, from, to);
        let rate = travel / (steps as f32 * brush.radius) * if increases { 40.0 } else { -40.0 };
        let mut changed = false;
        for ((points, mark), fraction) in style.places.chunks_exact(self.groom.points as usize).zip(&mut style.marks).zip(fractions) {
            if self.map_weight(map, points, mark, brush, from, to) == 0.0 {
                continue;
            }
            let weight = (0..steps).map(|at| {
                let middle = from.lerp(to, (at as f32 + 0.5) / steps as f32);
                self.map_weight(map, points, mark, brush, middle, middle)
            }).sum::<f32>();
            let channel = map.value(mark);
            let wanted = (f32::from(*channel) + *fraction + rate * weight).clamp(0.0, 255.0);
            let rounded = wanted.round();
            *fraction = wanted - rounded;
            let next = rounded as u8;
            changed |= next != *channel;
            *channel = next;
        }
        changed
    }

    fn map_weight(&self, map: GuideMap, points: &[Vec3], mark: &GuideMark, brush: &Brush, from: Vec3, to: Vec3) -> f32 {
        match map {
            GuideMap::Density => brush.sides(from, to)
                .map(|(from, to)| brush.weight(nearest(points[0], points[0], from, to).2))
                .fold(0.0, f32::max),
            _ => weight_on_guide(points, mark, brush, from, to),
        }
    }

    /// Moves a guide control point while keeping the roots and segment lengths from the start of the drag.
    pub fn handle(&self, style: &mut HairStyle, before: &HairStyle, brush: &Brush, guide: u32, point: usize, target: Vec3) -> bool {
        let long = self.groom.points as usize;
        if point == 0 || point >= long || !style.fits(&self.groom) || !before.fits(&self.groom) || !brush.is_one() || !target.is_finite() {
            return false;
        }
        let Some(&center) = before.places.get(guide as usize * long + point) else { return false };
        let delta = target - center;
        let other = center.with_x(-center.x);
        let mut changed = false;
        let mut candidate = vec![Vec3::ZERO; long];
        for (index, (points, start)) in style.places.chunks_exact_mut(long).zip(before.places.chunks_exact(long)).enumerate() {
            let weight = if index == guide as usize { 1.0 } else { brush.weight(start[point].distance(center)) };
            let mirror = if brush.is_mirrored { brush.weight(start[point].distance(other)) } else { 0.0 };
            if weight == 0.0 && mirror == 0.0 {
                continue;
            }
            let shift = if weight >= mirror { delta * weight } else { delta.with_x(-delta.x) * mirror };
            candidate.copy_from_slice(start);
            if shift.length_squared() >= 1.0e-12 {
                self.move_handle(index, &mut candidate, point, shift, None);
            }
            if &*points != candidate.as_slice() {
                points.copy_from_slice(&candidate);
                changed = true;
            }
        }
        changed
    }

    fn move_handle(&self, guide: usize, points: &mut [Vec3], at: usize, shift: Vec3, releases_after: Option<f32>) {
        let first = guide * points.len();
        let length = lengths(points);
        let apart = &self.apart[first..first + points.len()];
        let (root, before) = (points[0], points[at]);
        let target = self.head.pushed(before + shift, apart[at]);
        let reach = length[..at].iter().sum();
        let target = root + (target - root).clamp_length_max(reach);
        for _ in 0..(ROUNDS * 3) {
            points[at] = target;
            for point in (0..at).rev() {
                let way = (points[point] - points[point + 1]).normalize_or(Vec3::NEG_Y);
                points[point] = points[point + 1] + way * length[point];
            }
            points[0] = root;
            for point in 1..=at {
                let wanted = self.head.pushed(points[point], apart[point]);
                let way = (wanted - points[point - 1]).normalize_or(Vec3::Y);
                points[point] = points[point - 1] + way * length[point - 1];
            }
            if points[at].distance_squared(target) < 1.0e-8 {
                break;
            }
        }
        let moved = points[at] - before;
        let mut along = 0.0;
        for point in at + 1..points.len() {
            along += length[point - 1];
            let share = releases_after.map_or(1.0, |reach| {
                let t = (along / reach).clamp(0.0, 1.0);
                1.0 - t * t * (3.0 - 2.0 * t)
            });
            let wanted = self.head.pushed(points[point] + moved * share, apart[point]);
            let way = (wanted - points[point - 1]).normalize_or(Vec3::Y);
            points[point] = points[point - 1] + way * length[point - 1];
        }
    }

    /// The hair that a ray meets first.
    pub fn pick(&self, style: &HairStyle, from: Vec3, way: Vec3) -> Option<Picked> {
        let long = self.groom.points as usize;
        if !self.takes(style, from, way) || way == Vec3::ZERO {
            return None;
        }
        let way = way.normalize();
        // Hair is never further away than its own box from the middle of that, seen from where the ray begins.
        let far = from.distance((self.groom.low + self.groom.high) * 0.5) + self.groom.low.distance(self.groom.high) * 4.0;
        let mut best: Option<(f32, Picked)> = None;
        for (guide, (points, mark)) in style.places.chunks_exact(long).zip(&style.marks).enumerate() {
            if mark.density == 0 {
                continue;
            }
            let visible = mark.length * (long - 1) as f32;
            let original = points.windows(2).enumerate().take(last_point(mark, long)).map(|(at, pair)| {
                let share = (visible - at as f32).clamp(0.0, 1.0);
                (pair[0], pair[0].lerp(pair[1], share), at as f32 / (long - 1) as f32, share / (long - 1) as f32)
            });
            let extended = grown_tip(points, mark).map(|(tip, end)| (tip, end, 1.0, mark.length - 1.0));
            for (first, end, at, share) in original.chain(extended) {
                let beside = first - from;
                if (beside - way * beside.dot(way)).length() > REACH + first.distance(end) {
                    continue;
                }
                let (on, along, away) = nearest(first, end, from, from + way * far);
                let score = along * far + away * RATHER;
                if away < REACH && best.is_none_or(|(least, _)| score < least) {
                    let at = at + on * share;
                    best = Some((score, Picked { guide: guide as u32, at, place: first.lerp(end, on) }));
                }
            }
        }
        best.map(|(_, picked)| picked)
    }

    fn takes(&self, style: &HairStyle, from: Vec3, to: Vec3) -> bool {
        style.fits(&self.groom) && from.is_finite() && to.is_finite()
    }

    /// Goes with the brush in steps. `push` adds up for each step and side how far the points of a guide are moved, and then the guide gets
    /// its lengths back and leaves the head.
    fn bend(
        &self,
        style: &mut HairStyle,
        before: Option<&HairStyle>,
        brush: &Brush,
        [from, to]: [Vec3; 2],
        smooth: bool,
        push: impl Fn(usize, (Vec3, Vec3), &GuideMark, &[Vec3], &mut [Vec3]) + Sync,
    ) -> bool {
        if !self.takes(style, from, to) || !brush.is_one() {
            return false;
        }
        let long = self.groom.points as usize;
        let (steps, sides) = (steps(brush, from, to), brush.sides(from, to));
        let mut is_changed = false;
        let marks = &style.marks;
        let pad = Vec3::splat(brush.radius);
        let areas: Vec<_> = sides.clone().map(|(a, b)| (a.min(b) - pad, a.max(b) + pad)).collect();
        // Only nearby guides need brush steps. Keep the pointer path on this thread so every move need not start a job per core.
        let mut moves = vec![Vec3::ZERO; long];
        let mut heights = smooth.then(|| vec![SmoothHeight::default(); long]);
        for (guide, points) in style.places.chunks_exact_mut(long).enumerate() {
            let mark = &marks[guide];
            let extent = points.iter().copied().chain(grown_tip(points, mark).map(|(_, end)| end));
            let (low, high) = extent.fold((Vec3::MAX, Vec3::MIN), |(low, high), point| (low.min(point), high.max(point)));
            if !areas.iter().any(|(a, b)| low.cmple(*b).all() && high.cmpge(*a).all()) {
                continue;
            }
            let first = guide * long;
            let start = before.and_then(|before| before.places.get(first..first + long));
            let mut length = None;
            let mut limit = None;
            for step in 0..steps {
                moves.fill(Vec3::ZERO);
                sides.clone().for_each(|side| push(step, side, mark, points, &mut moves));
                if moves.iter().all(|more| *more == Vec3::ZERO) {
                    continue;
                }
                if brush.keeps_length && length.is_none() {
                    length = Some(lengths(start.unwrap_or(points)));
                }
                let smooth = heights.as_mut().map(|heights| {
                    let (normal, top) = *limit.get_or_insert_with(|| self.smooth_limit(start.unwrap_or(points)));
                    self.smooth_heights(points, &self.apart[first..first + long], normal, top, heights);
                    (normal, heights.as_slice())
                });
                points.iter_mut().zip(&moves).for_each(|(point, more)| *point += *more);
                if let Some(length) = &length {
                    self.hold(guide, points, length, smooth);
                } else {
                    for (point, place) in points.iter_mut().enumerate().skip(1) {
                        *place = self.fit_height(*place, self.apart[first + point], smooth.map(|(normal, heights)| (normal, heights[point])));
                    }
                }
                is_changed = true;
            }
        }
        is_changed
    }

    fn smooth_limit(&self, points: &[Vec3]) -> (Vec3, SmoothHeight) {
        let normal = self.head.out(points[0]);
        let distance = points.iter().map(|&place| self.head.distance(place)).fold(0.0, f32::max);
        let lift = points.iter().map(|&place| place.dot(normal)).fold(f32::NEG_INFINITY, f32::max);
        (normal, SmoothHeight { distance, lift })
    }

    fn smooth_heights(&self, points: &[Vec3], apart: &[f32], normal: Vec3, top: SmoothHeight, heights: &mut [SmoothHeight]) {
        for (at, height) in heights.iter_mut().enumerate().skip(1) {
            let adjacent = &points[at - 1..=(at + 1).min(points.len() - 1)];
            let distance = adjacent.iter().map(|&place| self.head.distance(place)).fold(0.0, f32::max);
            let lift = adjacent.iter().map(|&place| place.dot(normal)).fold(f32::NEG_INFINITY, f32::max);
            *height = SmoothHeight { distance: top.distance.min(distance).max(apart[at]), lift: top.lift.min(lift) };
        }
    }

    fn fit_height(&self, mut place: Vec3, least: f32, limit: Option<(Vec3, SmoothHeight)>) -> Vec3 {
        if let Some((normal, limit)) = limit {
            let mut away = self.head.distance(place);
            if away >= HeadField::DISTANCE_LIMIT - SMOOTH_SLOP {
                // The distance field saturates outside its band. Keep the lift there along the root normal.
                let excess = place.dot(normal) - limit.lift;
                if excess > 0.0 {
                    place -= normal * excess;
                    away = self.head.distance(place);
                }
            }
            let excess = away - limit.distance;
            if excess > SMOOTH_SLOP {
                place -= self.head.out(place) * excess;
            }
        }
        self.head.pushed(place, least)
    }

    /// Correct the small change in height that remains after restoring the segment length.
    fn fit_smoothed_segment(&self, from: Vec3, mut way: Vec3, length: f32, least: f32, cap: (Vec3, SmoothHeight)) -> Vec3 {
        if length == 0.0 {
            return from;
        }
        for _ in 0..ROUNDS {
            let place = from + way * length;
            let correction = self.fit_height(place, least, Some(cap)) - place;
            let distance = correction.length();
            if distance <= SMOOTH_SLOP {
                return place;
            }
            let axis = correction / distance;
            let along = way.dot(axis);
            let across = (way - axis * along).normalize_or(axis.any_orthonormal_vector());
            let wanted = (along + distance / length).clamp(-1.0, 1.0);
            way = axis * wanted + across * (1.0 - wanted * wanted).sqrt();
        }
        from + way * length
    }

    /// Move the guides away from a line on the scalp, with the roots pinned.
    pub fn part(&self, style: &mut HairStyle, before: &HairStyle, number: usize, line: Parting) -> bool {
        if !style.fits(&self.groom) || !before.fits(&self.groom) || number > before.partings.len() || number >= MOST_PARTINGS
            || line.points.len() < 2 || !line.points.iter().all(|point| point.is_finite())
            || !line.reach.is_finite() || line.reach <= 0.0
        {
            return false;
        }
        let used: usize = before.partings.iter().enumerate().filter(|(at, _)| *at != number).map(|(_, own)| own.points.len()).sum();
        if line.points.len() + used > MOST_PARTING_POINTS || style.partings.get(number) == Some(&line) {
            return false;
        }
        let old_line = before.partings.get(number);
        let current_line = style.partings.get(number).cloned();
        let count = self.groom.points as usize;
        let mut candidate = vec![Vec3::ZERO; count];
        let mut applied = false;
        for (guide, (points, rest)) in style.places.chunks_exact_mut(count).zip(before.places.chunks_exact(count)).enumerate() {
            let root = rest[0];
            let shape = |line: &Parting| part_at(root, line);
            let (towards, old) = (shape(&line), old_line.and_then(shape));
            if towards.is_none() && old.is_none() {
                if current_line.as_ref().and_then(shape).is_some() {
                    points.copy_from_slice(rest);
                    style.marks[guide] = before.marks[guide];
                }
                continue;
            }
            let fallback = (root - (self.groom.high + self.groom.low) * 0.5).normalize_or(Vec3::Y);
            let normal = self.head.out(root).normalize_or(fallback);
            let bend = |path: Option<(Vec3, Vec3, f32)>| path.and_then(|(skips, along, weight)| {
                let side = normal.cross(along).try_normalize()?;
                let sign = if skips.dot(side) < 0.0 { -1 } else { 1 };
                Some((sign, side * f32::from(sign), weight))
            });
            let (old, next) = (bend(old), bend(towards));
            points.copy_from_slice(rest);
            let tangent = rest.windows(2).find_map(|ends| {
                let step = ends[1] - ends[0];
                (step - normal * step.dot(normal)).try_normalize()
            });
            if let Some(tangent) = tangent {
                let angle = |a: Vec3, b: Vec3| normal.dot(a.cross(b)).atan2(a.dot(b));
                let undo = old.map_or(0.0, |(_, way, weight)| {
                    let share = weight * 0.8;
                    (-angle(tangent, way) * share / (1.0 - share)).clamp(-2.5, 2.5)
                });
                let original = Quat::from_axis_angle(normal, undo) * tangent;
                let turn = next.map_or(0.0, |(_, way, weight)| angle(original, way) * weight * 0.8);
                let taper = line.reach.max(old_line.map_or(0.0, |line| line.reach)) * 1.5;
                for strength in [1.0, 0.5, 0.25, 0.125] {
                    if lay_parting(&self.head, rest, &mut candidate, normal, (turn + undo) * strength, taper) {
                        points.copy_from_slice(&candidate);
                        break;
                    }
                }
            }
            let mark = &mut style.marks[guide];
            (mark.side, mark.away, mark.away_share) = next.map_or((0, [128, 255], 0), |(side, way, weight)| {
                (side, oct_direction(way), (weight * 255.0).round() as u8)
            });
            applied |= next.is_some();
        }
        if number < style.partings.len() {
            style.partings[number] = line;
        } else if applied {
            style.partings.push(line);
        }
        number < style.partings.len()
    }

    /// Center a new tie across the nearby bundle and start with an opening narrower than the bundle.
    pub fn new_ring(&self, style: &HairStyle, middle: Vec3, axis: Vec3) -> HairRing {
        let probe = HairRing { middle, axis, radius: TIE_REACH };
        let count = self.groom.points as usize;
        let crossings: Vec<_> = style.places.chunks_exact(count).zip(&style.marks).filter_map(|(points, mark)| {
            if mark.ring != 0 || mark.density == 0 || mark.length <= 0.0 {
                return None;
            }
            let cross = ring_crossing(points, mark, probe)? * (count - 1) as f32;
            let segment = (cross as usize).min(count - 2);
            let (first, last) = (points[segment], points[segment + 1]);
            ((last - first).normalize_or_zero().dot(axis).abs() >= 0.25)
                .then(|| first.lerp(last, cross - segment as f32))
        }).collect();
        let center = if crossings.is_empty() {
            middle
        } else {
            crossings.iter().copied().sum::<Vec3>() / crossings.len() as f32
        };
        let extent = crossings.iter().map(|place| place.distance(center)).fold(0.0, f32::max);
        HairRing { middle: center, axis, radius: (extent * 0.5).clamp(0.008, 0.024) }
    }

    /// Gather the guides beside a tie into its opening. A change must retain every guide already tied there.
    pub fn tie(&self, style: &mut HairStyle, before: &HairStyle, number: usize, mut ring: HairRing) -> bool {
        if !style.fits(&self.groom) || !before.fits(&self.groom) || number > before.rings.len() || number >= MOST_RINGS
            || !ring.middle.is_finite() || !ring.axis.is_finite() || !ring.radius.is_finite() || ring.radius <= 0.0
        {
            return false;
        }
        let Some(axis) = ring.axis.try_normalize() else { return false };
        ring.axis = axis;
        if style.rings.get(number) == Some(&ring) {
            return false;
        }
        let label = (number + 1) as u8;
        let count = self.groom.points as usize;
        let mut gathered = vec![];
        for (guide, (points, mark)) in before.places.chunks_exact(count).zip(&before.marks).enumerate() {
            let tied = style.marks[guide].ring == label;
            if !tied && (mark.ring != 0 || mark.density == 0 || mark.length <= 0.0) {
                continue;
            }
            let last = last_point(mark, count).saturating_sub(1);
            let nearest = (1..=last).min_by(|&a, &b| {
                points[a].distance_squared(ring.middle).total_cmp(&points[b].distance_squared(ring.middle))
            });
            let Some(at) = nearest else {
                if tied { return false; }
                continue;
            };
            let beside = points[at] - ring.middle;
            if !tied && (beside.length() > TIE_REACH || (points[at + 1] - points[at - 1]).normalize_or_zero().dot(axis).abs() < 0.25) {
                continue;
            }
            let mut next = points.to_vec();
            let crossing = ring_crossing(points, mark, ring).or_else(|| {
                let radial = beside - axis * beside.dot(axis);
                let into = ring.middle + radial.clamp_length_max(ring.radius * 0.72);
                self.move_handle(guide, &mut next, at, into - points[at], Some(0.095));
                let old = guide_contact(points, mark, &self.head).map_or(0.0, |(_, _, depth)| depth);
                let contact = guide_contact(&next, mark, &self.head).map_or(0.0, |(_, _, depth)| depth);
                if contact < old - 0.0005 {
                    return None;
                }
                ring_crossing(&next, mark, ring)
            });
            if let Some(share) = crossing {
                gathered.push((guide, next, (share * 255.0).round() as u8));
            } else if tied {
                return false;
            }
        }
        if gathered.is_empty() {
            return false;
        }
        for (guide, points, at) in gathered {
            style.places[guide * count..(guide + 1) * count].copy_from_slice(&points);
            (style.marks[guide].ring, style.marks[guide].ring_at) = (label, at);
        }
        if number == style.rings.len() {
            style.rings.push(ring);
        } else {
            style.rings[number] = ring;
        }
        true
    }

    pub fn keep_above_scalp(&self, place: Vec3) -> Vec3 {
        self.head.pushed(place, 0.0)
    }

    pub fn scalp_normal(&self, root: Vec3) -> Vec3 {
        self.head.out(root)
    }

    /// One contact per visible guide, in model space. Scalp roots lie on the skin by design.
    pub fn contacts(&self, style: &HairStyle, surface: Option<&HeadField>) -> Vec<(u32, f32, Vec3)> {
        let long = self.groom.points as usize;
        style.places.chunks_exact(long).zip(&style.marks).enumerate().filter_map(|(guide, (points, mark))| {
            let (at, place, _) = self.worsened_contact(guide, points, mark, surface)?;
            Some((guide as u32, at, place))
        }).collect()
    }

    fn worsened_contact(&self, guide: usize, points: &[Vec3], mark: &GuideMark, surface: Option<&HeadField>) -> Option<(f32, Vec3, f32)> {
        let contact = guide_contact(points, mark, surface.unwrap_or(&self.head))?;
        (surface.is_some() || contact.2 < self.skin_contacts[guide] - 0.0005).then_some(contact)
    }

    /// Tries to bend just the intersecting guides out of the surface, retaining their roots and segment lengths.
    pub fn clear_contacts(&self, style: &mut HairStyle, surface: Option<&HeadField>) -> bool {
        let against = surface.unwrap_or(&self.head);
        let long = self.groom.points as usize;
        let mut changed = false;
        let mut candidate = vec![Vec3::ZERO; long];
        for (guide, (points, mark)) in style.places.chunks_exact_mut(long).zip(&style.marks).enumerate() {
            let Some((_, _, depth)) = self.worsened_contact(guide, points, mark, surface) else { continue };
            candidate.copy_from_slice(points);
            let length = lengths(points);
            for _ in 0..ROUNDS {
                if let Some((at, place, _)) = guide_contact(&candidate, mark, against) {
                    let nearest = ((at * (long - 1) as f32).round() as usize).clamp(1, long - 1);
                    let mut move_by = against.pushed(place, APART) - place;
                    let out = move_by.normalize_or(Vec3::Y);
                    let segment = (candidate[nearest] - candidate[nearest - 1]).normalize_or_zero();
                    if segment.dot(out) < -0.98 {
                        // A straight outward push can leave a segment pointing directly into the surface.
                        let (side, _) = out.any_orthonormal_pair();
                        move_by += side * length[nearest - 1] * 0.6;
                    }
                    for (index, point) in candidate.iter_mut().enumerate().skip(1) {
                        let weight = 1.0 / (1 + nearest.abs_diff(index)) as f32;
                        *point += move_by * weight;
                    }
                }
                self.hold(guide, &mut candidate, &length, None);
                if let Some(against) = surface {
                    for at in 1..long {
                        let wanted = against.pushed(candidate[at], APART);
                        let way = (wanted - candidate[at - 1]).normalize_or(Vec3::Y);
                        candidate[at] = candidate[at - 1] + length[at - 1] * way;
                    }
                }
            }
            let changed_depth = guide_contact(&candidate, mark, against).map_or(0.0, |(_, _, depth)| depth);
            let old_head = guide_contact(points, mark, &self.head).map_or(0.0, |(_, _, depth)| depth);
            let new_head = guide_contact(&candidate, mark, &self.head).map_or(0.0, |(_, _, depth)| depth);
            if changed_depth > depth + 0.0005 && new_head >= old_head.min(0.0) - 0.0005 {
                points.copy_from_slice(&candidate);
                changed = true;
            }
        }
        changed
    }

    /// Gives the pieces of a guide their lengths back, from the root on, and keeps it out of the head.
    fn hold(&self, guide: usize, points: &mut [Vec3], length: &[f32], smooth: Option<(Vec3, &[SmoothHeight])>) {
        let first = guide * points.len();
        for round in 0..ROUNDS {
            let mut way = Vec3::Y;
            for at in 1..points.len() {
                let cap = smooth.map(|(normal, heights)| (normal, heights[at]));
                let wanted = self.fit_height(points[at], self.apart[first + at], cap);
                way = (wanted - points[at - 1]).normalize_or(way);
                points[at] = if let Some(cap) = cap.filter(|_| round + 1 == ROUNDS) {
                    self.fit_smoothed_segment(points[at - 1], way, length[at - 1], self.apart[first + at], cap)
                } else {
                    points[at - 1] + way * length[at - 1]
                };
            }
        }
    }
}

fn ring_crossing(points: &[Vec3], mark: &GuideMark, ring: HairRing) -> Option<f32> {
    let last = (points.len() - 1) as f32;
    let visible = mark.length * last;
    points.windows(2).enumerate().take(visible.ceil() as usize).find_map(|(index, ends)| {
        let reach = (visible - index as f32).clamp(0.0, 1.0);
        let from = ends[0] - ring.middle;
        let to = ends[1] - ring.middle;
        let (left, right) = (from.dot(ring.axis), to.dot(ring.axis));
        if (right - left).abs() < 1.0e-6 {
            return None;
        }
        let crossing = left / (left - right);
        ((0.0..=reach).contains(&crossing) && from.lerp(to, crossing).length_squared() <= ring.radius * ring.radius)
            .then_some((index as f32 + crossing) / last)
    })
}

fn part_at(root: Vec3, line: &Parting) -> Option<(Vec3, Vec3, f32)> {
    line.points.windows(2).filter_map(|ends| {
        let tangent = ends[1] - ends[0];
        let along = tangent.try_normalize()?;
        let fraction = ((root - ends[0]).dot(tangent) / tangent.length_squared()).clamp(0.0, 1.0);
        let across = root - ends[0].lerp(ends[1], fraction);
        let weight = 1.0 - across.length() / line.reach;
        (weight > 0.0).then_some((across, along, weight * weight))
    }).max_by(|a, b| a.2.total_cmp(&b.2))
}

/// Turn each segment around the scalp normal. Its lift and length are fixed, and the old tangents return down the strand.
fn lay_parting(head: &HeadField, rest: &[Vec3], candidate: &mut [Vec3], normal: Vec3, turn: f32, taper: f32) -> bool {
    candidate[0] = rest[0];
    let mut walked = 0.0;
    for index in 1..rest.len() {
        let step = rest[index] - rest[index - 1];
        let fade = (1.0_f32 - walked / taper).max(0.0);
        let place = candidate[index - 1] + Quat::from_axis_angle(normal, turn * fade * fade) * step;
        let before = head.distance(rest[index]);
        let after = head.distance(place);
        if after > before + PARTING_LIFT || after < before.min(0.0) - 0.0008 {
            return false;
        }
        candidate[index] = place;
        walked += step.length();
    }
    true
}

fn oct_direction(way: Vec3) -> [u8; 2] {
    let folded = way / way.abs().element_sum();
    let [mut x, mut y] = [folded.x, folded.y];
    if folded.z < 0.0 {
        (x, y) = ((1.0 - y.abs()) * x.signum(), (1.0 - x.abs()) * y.signum());
    }
    [x, y].map(|value| ((value * 0.5 + 0.5) * 255.0).round() as u8)
}

fn lengths(points: &[Vec3]) -> Vec<f32> {
    points.windows(2).map(|pair| pair[0].distance(pair[1])).collect()
}

/// The straight extension from the last control of a guide that has been grown.
fn grown_tip(points: &[Vec3], mark: &GuideMark) -> Option<(Vec3, Vec3)> {
    if mark.length <= 1.0 {
        return None;
    }
    let tip = points[points.len() - 1];
    let way = tip - points[points.len() - 2];
    Some((tip, tip + way * ((mark.length - 1.0) * (points.len() - 1) as f32)))
}

/// The deepest visible contact below the narrow band where the voxel field rounds the surface.
fn guide_contact(points: &[Vec3], mark: &GuideMark, surface: &HeadField) -> Option<(f32, Vec3, f32)> {
    if mark.density == 0 || mark.length <= 0.0 {
        return None;
    }
    let last = (points.len() - 1) as f32;
    let end = mark.length * last;
    let mut contact = None;
    for (index, segment) in points.windows(2).enumerate().take(end.ceil() as usize) {
        let share = (end - index as f32).clamp(0.0, 1.0);
        for step in [share * 0.5, share] {
            let at = (index as f32 + step) / last;
            // The attachment point and its first millimetres belong to the skin.
            if index == 0 && segment[0].distance(segment[1]) * step < APART {
                continue;
            }
            let place = segment[0].lerp(segment[1], step);
            let depth = surface.distance(place);
            if depth < -APART && contact.is_none_or(|(_, _, deepest)| depth < deepest) {
                contact = Some((at, place, depth));
            }
        }
    }
    if end > last {
        let extra = points[points.len() - 1] - points[points.len() - 2];
        let reach = end - last;
        for over in [reach * 0.5, reach] {
            let place = points[points.len() - 1] + extra * over;
            let depth = surface.distance(place);
            if depth < -APART && contact.is_none_or(|(_, _, deepest)| depth < deepest) {
                contact = Some(((last + over) / last, place, depth));
            }
        }
    }
    contact
}

/// The strongest part of a stroke that touches the visible portion of a guide.
fn weight_on_guide(points: &[Vec3], mark: &GuideMark, brush: &Brush, from: Vec3, to: Vec3) -> f32 {
    let high = points.len() - 1;
    let shown = mark.length * high as f32;
    let grown = grown_tip(points, mark);
    let distance = |from, to| {
        let mut nearest_distance = nearest(points[0], points[0], from, to).2;
        for (at, ends) in points.windows(2).enumerate().take(last_point(mark, points.len())) {
            let end = ends[0].lerp(ends[1], (shown - at as f32).clamp(0.0, 1.0));
            nearest_distance = nearest_distance.min(nearest(ends[0], end, from, to).2);
        }
        if let Some((tip, extra)) = grown {
            nearest_distance = nearest_distance.min(nearest(tip, extra, from, to).2);
        }
        nearest_distance
    };
    let nearest_distance = brush.sides(from, to).map(|(from, to)| distance(from, to)).fold(f32::INFINITY, f32::min);
    brush.weight(nearest_distance)
}

fn steps(brush: &Brush, from: Vec3, to: Vec3) -> usize {
    ((from.distance(to) / (brush.radius * STEP).max(1.0e-4)).ceil() as usize).clamp(1, MOST_STEPS)
}

/// The last point of a guide that isn't cut off.
fn last_point(mark: &GuideMark, points: usize) -> usize {
    ((mark.length.min(1.0) * (points - 1) as f32).ceil() as usize).min(points - 1)
}

/// Where two lines from `a` to `b` and from `c` to `d` come nearest to each other, as a share of each, and how near.
fn nearest(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> (f32, f32, f32) {
    let share = |from: Vec3, to: Vec3, place: Vec3| {
        let way = to - from;
        ((place - from).dot(way) / way.length_squared().max(1.0e-12)).clamp(0.0, 1.0)
    };
    let (ab, cd, ac) = (b - a, d - c, c - a);
    let (e, f, g) = (ab.length_squared(), cd.length_squared(), ab.dot(cd));
    // Where the endless lines are nearest, and then what is left of that between the ends.
    let square = e * f - g * g;
    let on = if square > 1.0e-6 * e * f { ((ab.dot(ac) * f - cd.dot(ac) * g) / square).clamp(0.0, 1.0) } else { 0.0 };
    let other = share(c, d, a + ab * on);
    let on = share(a, b, c + cd * other);
    (on, other, (a + ab * on).distance(c + cd * other))
}

/// One step of Undo: the guides that a stroke has changed, as they were before it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    guides: Vec<(u32, GuideMark)>,
    places: Vec<Vec3>,
    partings: Option<Vec<Parting>>,
    rings: Option<Vec<HairRing>>,
    shade: Option<Arc<HairShade>>,
}

impl Stroke {
    /// The indices of the guides whose points or settings changed.
    pub fn changed_guides(&self) -> impl Iterator<Item = usize> + '_ {
        self.guides.iter().map(|&(guide, _)| guide as usize)
    }

    /// What differs between two styles of the same groom, or nothing if no guide does.
    pub fn new(before: &HairStyle, after: &HairStyle) -> Option<Self> {
        let count = before.marks.len();
        if count == 0 || (count, before.places.len()) != (after.marks.len(), after.places.len()) {
            return None;
        }
        let long = before.places.len() / count;
        let (then, now) = (before.places.chunks_exact(long), after.places.chunks_exact(long));
        let is_changed: Vec<_> = then.zip(now).zip(before.marks.iter().zip(&after.marks)).map(|((then, now), (mark, new))| then != now || mark != new).collect();
        let guides: Vec<_> = (0..count).filter(|guide| is_changed[*guide]).map(|guide| (guide as u32, before.marks[guide])).collect();
        let places = guides.iter().flat_map(|(guide, _)| &before.places[*guide as usize * long..][..long]).copied().collect();
        let partings = (before.partings != after.partings).then(|| before.partings.clone());
        let rings = (before.rings != after.rings).then(|| before.rings.clone());
        (!guides.is_empty() || partings.is_some() || rings.is_some())
            .then(|| Self { guides, places, partings, rings, shade: before.shade.clone() })
    }

    /// Exchanges what is in the stroke with what is in the style. The first time that takes the stroke back, and the next time it is there
    /// again.
    pub fn swap(&mut self, style: &mut HairStyle) {
        let long = self.places.len() / self.guides.len().max(1);
        for ((guide, mark), places) in self.guides.iter_mut().zip(self.places.chunks_exact_mut(long.max(1))) {
            let guide = *guide as usize;
            if let (Some(own), Some(now)) = (style.marks.get_mut(guide), style.places.get_mut(guide * long..(guide + 1) * long)) {
                std::mem::swap(own, mark);
                now.swap_with_slice(places);
            }
        }
        if let Some(partings) = &mut self.partings {
            std::mem::swap(partings, &mut style.partings);
        }
        if let Some(rings) = &mut self.rings {
            std::mem::swap(rings, &mut style.rings);
        }
        std::mem::swap(&mut style.shade, &mut self.shade);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Shading;
    use super::super::tests::beside_guides;
    use super::*;
    use crate::raster::hardware::rig::Random;

    /// A closed ball whose fronts show outward.
    fn ball(radius: f32) -> Vec<[Vec3; 3]> {
        let at = |i: usize, j: usize| {
            let (tilt, turn) = (i as f32 / 40.0 * std::f32::consts::PI, j as f32 / 80.0 * std::f32::consts::TAU);
            Vec3::new(tilt.sin() * turn.cos(), tilt.cos(), tilt.sin() * turn.sin()) * radius
        };
        let quads = (0..40).flat_map(|i| (0..80).map(move |j| (i, j)));
        quads.flat_map(|(i, j)| [[at(i, j), at(i, j + 1), at(i + 1, j)], [at(i + 1, j), at(i, j + 1), at(i + 1, j + 1)]]).filter(|[a, b, c]| (b - a).cross(c - a).length() > 1.0e-9).collect()
    }

    fn hairy() -> (Arc<Groom>, Arc<HeadField>, Brushes) {
        let groom = Arc::new(beside_guides(900, 16));
        let head = Arc::new(HeadField::new(&groom, &ball(0.1)));
        (groom.clone(), head.clone(), Brushes::new(groom, head))
    }

    #[test]
    fn a_field_knows_how_far_the_head_is() {
        let (_, head, _) = hairy();
        for at in -24..14 {
            let away = at as f32 * 0.004 + 0.0013;
            for way in [Vec3::X, Vec3::NEG_Y, Vec3::new(1.0, 2.0, -3.0).normalize()] {
                let place = way * (0.1 + away);
                // The ball has flat sides, and between cells the distance is a mean.
                if away < 0.011 {
                    assert!((head.distance(place) - away).abs() < 0.0012, "{} and not {away}", head.distance(place));
                } else {
                    assert!(head.distance(place) > 0.011);
                }
                let out = head.pushed(place, 0.003);
                assert!(head.distance(out) > 0.0025, "{place} is pushed to {out}");
                assert!(away < 0.0035 || out == place, "{place} was far enough away");
            }
        }
        assert!(head.distance(Vec3::splat(9.0)) > 0.01 && head.distance(Vec3::splat(f32::NAN)) > 0.01);
    }

    #[test]
    fn four_smooth_strokes_do_not_raise_hair_above_the_crown() {
        let mut groom = beside_guides(2, 8);
        groom.low = Vec3::splat(-0.14);
        groom.high = Vec3::splat(0.14);
        let ring = [0.0041, 0.0061, 0.0038, 0.0075, 0.0062, 0.0040, 0.0057, 0.0066];
        let contact = [0.0002, 0.0031, -0.0012, 0.0068, 0.0046, 0.0050, 0.0056, 0.0070];
        let guides = [(-1.0, ring), (1.0, contact)].into_iter().flat_map(|(side, profile)| {
            profile.into_iter().enumerate().map(move |(at, lift)| {
                let turn = 0.035_f32 + at as f32 * 0.050;
                Vec3::new(side * turn.sin(), turn.cos(), 0.0) * (0.1 + lift)
            })
        });
        groom.guide_places = guides.map(|place| {
            let packed = (place - groom.low) / (groom.high - groom.low) * 65535.0;
            packed.to_array().map(|value| value.round() as u16)
        }).collect();
        groom.places.clone_from(&groom.guide_places);
        for (guide, follows) in groom.follows.iter_mut().enumerate() {
            follows.guides = [guide as u16; 3];
        }
        let groom = Arc::new(groom);
        let head = Arc::new(HeadField::new(&groom, &ball(0.1)));
        let brushes = Brushes::new(groom.clone(), head.clone());
        let mut style = HairStyle::new(&groom);
        style.partings.push(Parting { points: vec![Vec3::new(0.0, 0.1, -0.024), Vec3::new(0.0, 0.1, 0.024)], reach: 0.05 });
        let brush = Brush { radius: 0.04, is_mirrored: false, ..Brush::default() };
        let start = style.clone();
        assert!(head.distance(start.places[10]) < 0.0);
        let roughness = |points: &[Vec3]| points.windows(3).map(|points| {
            let a = (points[1] - points[0]).normalize();
            let b = (points[2] - points[1]).normalize();
            a.dot(b).clamp(-1.0, 1.0).acos()
        }).sum::<f32>();
        let mut better = [0, 0];
        for _ in 0..4 {
            let before = style.clone();
            brushes.smooth_from(&mut style, Some(&before), &brush, Vec3::new(-0.024, 0.106, 0.0), Vec3::new(0.024, 0.106, 0.0));
            for (at, (old, next)) in before.places.chunks_exact(8).zip(style.places.chunks_exact(8)).enumerate() {
                better[at] += usize::from(roughness(next) < roughness(old));
            }
        }
        assert!(better.into_iter().all(|count| count >= 3), "fewer than three strokes smoothed a guide: {better:?}");
        let strands = super::super::style::follow(&groom, &style);
        let before = super::super::style::follow(&groom, &start);
        for (after, before) in strands.chunks_exact(8).zip(before.chunks_exact(8)) {
            let highest = before.iter().map(|&point| head.distance(point)).fold(0.0, f32::max);
            assert_eq!(after[0], before[0]);
            for &point in &after[1..] {
                let away = head.distance(point);
                assert!(away >= -SMOOTH_SLOP && away <= highest + 4.0 * SMOOTH_SLOP, "{away} at {point}, highest was {highest}");
            }
            assert!(roughness(after) < roughness(before) * 0.5, "the guide still has most of its bends");
        }
        for (after, before) in style.places.chunks_exact(8).zip(start.places.chunks_exact(8)) {
            assert!(lengths(after).into_iter().zip(lengths(before)).all(|(a, b)| (a - b).abs() < 1.0e-6));
        }
    }

    #[test]
    fn smooth_takes_out_a_sharp_kink_beside_the_head() {
        let mut groom = beside_guides(1, 8);
        groom.low = Vec3::splat(-0.14);
        groom.high = Vec3::splat(0.14);
        let points = [
            [-0.030, 0.106, 0.000], [-0.025, 0.106, 0.000], [-0.020, 0.106, 0.000], [-0.015, 0.106, 0.000],
            [-0.015, 0.106, 0.005], [-0.015, 0.106, 0.010], [-0.015, 0.106, 0.015], [-0.015, 0.106, 0.020],
        ];
        groom.guide_places = points.into_iter().map(Vec3::from).map(|place| {
            let packed = (place - groom.low) / (groom.high - groom.low) * 65535.0;
            packed.to_array().map(|value| value.round() as u16)
        }).collect();
        groom.places.clone_from(&groom.guide_places);
        let groom = Arc::new(groom);
        let head = Arc::new(HeadField::new(&groom, &ball(0.1)));
        let brushes = Brushes::new(groom.clone(), head);
        let mut style = HairStyle::new(&groom);
        let largest_turn = |points: &[Vec3]| points.windows(3).map(|points| {
            let a = (points[1] - points[0]).normalize();
            let b = (points[2] - points[1]).normalize();
            a.dot(b)
        }).fold(1.0, f32::min);
        assert!(largest_turn(&style.places).abs() < 0.01);
        let brush = Brush { is_mirrored: false, ..Brush::default() };
        for _ in 0..4 {
            let before = largest_turn(&style.places);
            brushes.smooth(&mut style, &brush, Vec3::new(-0.015, 0.106, 0.0), Vec3::new(-0.015, 0.106, 0.008));
            assert!(largest_turn(&style.places) > before, "the sharpest bend did not ease");
        }
        let bend = largest_turn(&style.places);
        assert!(bend > 0.25, "the sharpest bend still has cosine {bend}");
    }

    #[test]
    fn combed_hair_keeps_its_length_and_stays_out_of_the_head() {
        let groom = Arc::new(beside_guides(900, 16));
        let head = Arc::new(HeadField::new(&groom, &ball(0.1)));
        let long = groom.points as usize;
        let plain = HairStyle::new(&groom);
        // Comb and Smooth bend each guide independently. Give each job a third of the original guides and the
        // same head field, then reassemble the full style before checking the stroke and its serialized history.
        let guides_per_job = (groom.guides() as usize).div_ceil(3);
        let points_per_job = guides_per_job * long;
        let mut jobs: Vec<_> = groom.guide_places.chunks(points_per_job).map(|guide_places| {
            let part = Arc::new(Groom {
                points: groom.points, low: groom.low, high: groom.high, guide_places: guide_places.to_vec(),
                ..Groom::default()
            });
            let style = HairStyle::new(&part);
            (Brushes::new(part, head.clone()), style)
        }).collect();
        let (mut style, mut random) = (plain.clone(), Random(3));
        let mut strokes = vec![];
        let mut file = Groom { style: None, ..(*groom).clone() };
        let mut written = |style: &HairStyle| {
            file.style = Some(Arc::new(style.clone()));
            file.write()
        };
        for number in 0..1000 {
            let mut place = || random.rotation() * Vec3::Y * 0.13;
            let (from, to) = (place(), place());
            let brush = Brush { is_mirrored: number % 2 == 0, radius: 0.02 + (number % 5) as f32 * 0.01, ..Brush::default() };
            let before = style.clone();
            let to = from.lerp(to, 0.3);
            let is_changed = std::thread::scope(|scope| {
                let parts = style.places.chunks_mut(points_per_job).zip(style.marks.chunks_mut(guides_per_job));
                let running: Vec<_> = jobs.iter_mut().zip(parts).map(|((brushes, part), (places, marks))| {
                    let brush = &brush;
                    scope.spawn(move || {
                        part.places.copy_from_slice(places);
                        part.marks.copy_from_slice(marks);
                        let changed = if number % 4 == 3 {
                            brushes.smooth(part, brush, from, to)
                        } else {
                            brushes.comb(part, brush, from, to)
                        };
                        places.copy_from_slice(&part.places);
                        marks.copy_from_slice(&part.marks);
                        assert!(part.partings.is_empty() && part.rings.is_empty() && part.shade.is_none());
                        changed
                    })
                }).collect();
                running.into_iter().fold(false, |changed, job| job.join().unwrap() | changed)
            });
            let mut stroke = Stroke::new(&before, &style);
            assert_eq!(stroke.is_some(), is_changed);
            if let Some(stroke) = &mut stroke
                && number % 50 == 0
            {
                // Undo gives the same file as before, byte for byte, and Redo the one after it.
                let after = style.clone();
                stroke.swap(&mut style);
                assert!(style == before && written(&style) == written(&before));
                stroke.swap(&mut style);
                assert!(style == after);
                stroke.swap(&mut style);
                stroke.swap(&mut style);
            }
            strokes.extend(stroke);
        }
        assert!(strokes.len() > 900, "{} strokes have changed something", strokes.len());
        let mut deepest = f32::MAX;
        for (at, place) in style.places.iter().enumerate() {
            if at % long == 0 {
                assert_eq!(*place, plain.places[at], "a root has moved");
                continue;
            }
            let (now, then) = (place.distance(style.places[at - 1]), plain.places[at].distance(plain.places[at - 1]));
            assert!((now - then).abs() < then * 0.001, "{now} m and not {then}");
            deepest = deepest.min(head.distance(*place));
        }
        println!("the nearest point is {:.2} mm away from the head", deepest * 1000.0);
        assert!(deepest > 0.0, "{deepest}");
        strokes.iter_mut().rev().for_each(|stroke| stroke.swap(&mut style));
        assert!(style == plain, "all strokes are taken back, and something is left");
    }

    #[test]
    fn hair_goes_where_it_is_combed_and_the_other_side_too() {
        let (groom, _, brushes) = hairy();
        let long = groom.points as usize;
        let plain = HairStyle::new(&groom);
        let tips = |style: &HairStyle, side: f32| {
            let near: Vec<_> = (0..style.marks.len()).filter(|guide| plain.places[(guide + 1) * long - 1].distance(Vec3::new(side * 0.17, 0.0, 0.0)) < 0.04).collect();
            assert!(near.len() > 5);
            near.iter().map(|guide| style.places[(guide + 1) * long - 1] - plain.places[(guide + 1) * long - 1]).sum::<Vec3>() / near.len() as f32
        };
        let (from, to) = (Vec3::new(0.15, 0.0, -0.02), Vec3::new(0.15, 0.0, 0.05));
        for is_mirrored in [false, true] {
            let mut style = plain.clone();
            assert!(brushes.comb(&mut style, &Brush { is_mirrored, radius: 0.04, ..Brush::default() }, from, to));
            let (right, left) = (tips(&style, 1.0), tips(&style, -1.0));
            assert!(right.z > 0.02 && right.z > right.x.abs(), "{right}");
            assert!(if is_mirrored { left.z > 0.02 } else { left == Vec3::ZERO }, "{left}");
        }
        // Nothing happens with a brush that is none, in the air, or for another groom.
        let mut style = plain.clone();
        for wrong in [Brush { radius: 0.0, ..Brush::default() }, Brush { strength: f32::NAN, ..Brush::default() }, Brush { strength: 0.0, ..Brush::default() }] {
            assert!(!brushes.comb(&mut style, &wrong, from, to));
        }
        assert!(!brushes.comb(&mut style, &Brush::default(), Vec3::ONE, Vec3::ONE * 1.1) && !brushes.comb(&mut style, &Brush::default(), Vec3::NAN, to));
        assert!(!brushes.cut(&mut style, &Brush::default(), Vec3::ONE, Vec3::ONE * 1.1));
        assert!(style == plain);
        assert!(!brushes.comb(&mut HairStyle::default(), &Brush::default(), from, to));
    }

    #[test]
    fn a_cut_goes_through_all_hair_at_one_place() {
        let (groom, head, _) = hairy();
        let mut groom = (*groom).clone();
        // The general follow fixture assigns every strand two extra, randomly placed guides. A physical cut
        // test needs local binding so a cut on one side cannot shorten strands attached on the opposite side.
        for (strand, follow) in groom.follows.iter_mut().enumerate() {
            follow.guides = [strand as u16; 3];
            follow.shares = [0; 2];
        }
        let groom = Arc::new(groom);
        let brushes = Brushes::new(groom.clone(), head.clone());
        let plain = HairStyle::new(&groom);
        let mut style = plain.clone();
        let brush = Brush { radius: 0.02, is_mirrored: false, ..Brush::default() };
        // Along the right side, 4 cm from the skin and so in the middle of the hair.
        let (from, to) = (Vec3::new(0.14, 0.0, -0.04), Vec3::new(0.14, 0.0, 0.04));
        assert!(brushes.cut(&mut style, &brush, from, to));
        let cut: Vec<_> = (0..style.marks.len()).filter(|guide| style.marks[*guide].length < 1.0).collect();
        assert!(cut.len() > 10 && cut.iter().all(|guide| (0.2..0.8).contains(&style.marks[*guide].length)), "{} guides", cut.len());
        assert_eq!(style.places, plain.places);
        // The same cut again changes nothing, and hair that is gone isn't picked.
        let once = style.clone();
        assert!(!brushes.cut(&mut style, &brush, from, to) && style == once);
        let ray = |style: &HairStyle| brushes.pick(style, Vec3::new(1.0, 0.0, 0.0), Vec3::NEG_X * 7.0).unwrap();
        let (before, after) = (ray(&plain), ray(&style));
        assert!(before.place.x > 0.165 && (0.12..0.155).contains(&after.place.x), "{before:?} {after:?}");
        assert!(brushes.pick(&plain, Vec3::X, Vec3::Y).is_none() && brushes.pick(&plain, Vec3::X, Vec3::ZERO).is_none());

        // More light arrives at what is left, and hair on the other side has the values of the file.
        let shading = Shading::new(groom.clone(), head);
        let same = shading.shade(&plain).unwrap();
        assert!(same.openness == groom.openness && same.normals == groom.normals, "hair that nobody has changed has another shade");
        let mut open = Arc::unwrap_or_clone(groom.clone());
        open.openness.fill(100);
        let shading = Shading::new(Arc::new(open), shading.head().clone());
        let shade = shading.shade(&style).unwrap();
        let long = groom.points as usize;
        let near: Vec<_> = (0..shade.openness.len()).filter(|at| groom.place(*at).distance(Vec3::new(0.125, 0.0, 0.0)) < 0.02 && at % long < 6).collect();
        let mean = near.iter().map(|at| f32::from(shade.openness[*at])).sum::<f32>() / near.len() as f32;
        println!("{mean} in place of 100 at {} points", near.len());
        // The fixture supplies 17 points inside this sample.
        assert!(near.len() >= 16 && mean > 100.5, "{mean}");
        let far = (0..shade.openness.len()).filter(|at| groom.place(*at).x < -0.05);
        let changed = far.clone().filter(|&at| shade.openness[at] != 100 || shade.normals[at] != groom.normals[at]).count();
        let far = far.count();
        assert!(far > 1000 && changed == 0, "{changed} of {far} far samples changed");
        assert!(shading.shade(&HairStyle::default()).is_none());
    }
}
