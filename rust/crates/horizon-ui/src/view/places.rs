//! Where the parts of a view are, and how they are drawn.

use std::ops::Range;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::parts::{Ground, Hosted, Kind, Part, Side};
use super::{Spot, View, ViewModel};
use crate::controls::ShareBar;
use crate::look::{Icon, corner, height, icon, line, parts, space, text};
use crate::theme::{Elevation, Tone};
use crate::{Paint, Widget};

/// The words before the fields.
const LABEL: f32 = 44.0;
/// A field gets at least this much, however many buttons are beside it.
const FIELD: f32 = 40.0;
/// A text of several lines takes no more of the height than this. What is below keeps the larger part.
const AREA_SHARE: f32 = 0.4;

/// Where a part is.
#[derive(Clone, Debug, Default)]
pub(super) struct Place {
    pub(super) whole: Rect,
    /// The place of each of its widgets.
    pub(super) hosted: Vec<Rect>,
    /// The lines of its words, and where the first one begins.
    lines: Vec<Range<usize>>,
    words: Vec2,
    /// The last line has more than there is room for.
    is_cut: bool,
    /// 0 for what lies at the bottom, and more for each thing that is open over that.
    pub(super) layer: usize,
}

/// The layer that the pointer reaches at a point.
pub(super) fn layer_at(parts: &[Part], places: &[Place], point: Vec2) -> usize {
    let overs = parts.iter().zip(places).filter(|(part, _)| matches!(part.kind, Kind::Over { .. }));
    let here = overs.filter(|(_, place)| place.whole.contains(point));
    here.map(|(_, place)| place.layer).max().unwrap_or(0)
}

fn high() -> f32 {
    Font::ui().line_height(text::SIDE).ceil()
}

/// The room between two parts.
fn gap(above: Option<&Kind>, below: &Kind) -> f32 {
    match (above, below) {
        (_, Kind::Beside(_) | Kind::Foot { .. } | Kind::Details) => 0.0,
        (Some(Kind::Rule), Kind::List { .. }) => space::NEAR,
        (Some(Kind::Rule), _) | (Some(_), Kind::Rule) => space::GAP,
        (None, Kind::Tools) | (Some(_), Kind::Tools) | (Some(Kind::Tools), Kind::List { .. }) => {
            space::HAIR
        }
        (None | Some(Kind::Head(..)), Kind::List { .. } | Kind::ShortList(_) | Kind::Own(_) | Kind::Head(..)) => 0.0,
        (None | Some(Kind::Head(..)), Kind::Cards) => space::NEAR,
        (Some(Kind::Head(..)), Kind::Row | Kind::Message(..) | Kind::Buttons) => 0.0,
        (Some(Kind::Message(..)), Kind::Buttons) => space::INNER,
        (None, _) | (Some(Kind::List { .. }), Kind::Notice { .. }) => space::INNER,
        (Some(Kind::Field { .. }), Kind::Field { .. })
        | (Some(Kind::Actions | Kind::Row), Kind::Actions) => space::NEAR,
        (Some(Kind::Head(..)), _) => space::TIGHT,
        (Some(Kind::Words(..) | Kind::Row | Kind::Area { .. }), Kind::Words(..))
        | (Some(Kind::Row | Kind::Words(..)), Kind::Area { .. }) => space::TIGHT,
        (Some(Kind::Shares), Kind::Field { .. }) => space::TIGHT,
        _ => space::GAP,
    }
}

fn bar_of(part: &Part) -> Option<&crate::controls::Toolbar> {
    part.hosted.iter().find_map(|hosted| match hosted {
        Hosted::Bar(bar) => Some(bar),
        _ => None,
    })
}

/// How large the buttons of a part are where they have `wide`.
fn bar_size(part: &Part, wide: f32) -> Vec2 {
    match bar_of(part) {
        Some(bar) if !bar.tools().is_empty() => {
            bar.measure(&Font::ui(), Vec2::new(wide, height::BUTTON))
        }
        _ => Vec2::ZERO,
    }
}

/// A bar at the right end of a line, in its middle. The line ends before it then.
fn at_end(part: &Part, line: &mut Rect) -> Rect {
    let size = bar_size(part, f32::INFINITY);
    let bar = Rect::new(
        line.right() - size.x,
        line.center().y - size.y * 0.5,
        size.x,
        size.y,
    );
    line.width = (line.width - size.x).max(0.0);
    bar
}

/// Where a part is that begins at `y`, and how high it is. One that has the room that is left has `rest`, and a notice is no higher
/// than that. `keyboard` is what has the keyboard.
fn place(part: &Part, bounds: Rect, y: f32, rest: f32, keyboard: Option<Spot>) -> Place {
    let inner = Rect::new(
        bounds.x + space::EDGE,
        y,
        (bounds.width - space::EDGE * 2.0).max(0.0),
        0.0,
    );
    let mut lines = Vec::new();
    let (whole, hosted) = match &part.kind {
        Kind::Head(..) => {
            let whole = Rect::new(bounds.x, y, bounds.width, height::HEAD);
            let mut line = Rect::new(
                whole.x,
                y,
                (whole.width - space::NEAR).max(0.0),
                whole.height,
            );
            (whole, vec![at_end(part, &mut line)])
        }
        Kind::Field { label, least, .. } => {
            let before = if label.is_empty() { 0.0 } else { LABEL };
            let mut line = Rect::new(inner.x, y, inner.width, height::BUTTON);
            let mut whole = Rect::new(bounds.x, y, bounds.width, line.height);
            let mut bar = at_end(part, &mut line);
            if bar.width > 0.0 {
                line.width -= space::TIGHT;
                if line.width - before < *least {
                    line.width = inner.width;
                    let size = bar_size(part, inner.width);
                    let below = line.bottom() + space::TIGHT;
                    bar = Rect::new(inner.right() - size.x, below, size.x, size.y);
                    whole.height = bar.bottom() - y;
                }
            }
            line.x += before;
            line.width = (line.width - before).max(FIELD);
            (whole, vec![line, bar])
        }
        Kind::Tools => {
            let wide = (bounds.width - space::NEAR * 2.0).max(0.0);
            let whole = Rect::new(bounds.x + space::NEAR, y, wide, bar_size(part, wide).y);
            (whole, vec![whole])
        }
        Kind::Area { .. } => {
            let most = bounds.height * AREA_SHARE;
            let high = match part.hosted.first() {
                Some(Hosted::Area(area, _)) => area.height(inner.width, most),
                _ => 0.0,
            };
            let whole = Rect::new(inner.x, y, inner.width, high);
            (whole, vec![whole])
        }
        Kind::Row => {
            let (high, reach) = match part.hosted.first() {
                Some(Hosted::Row(row)) => (row.height(), row.reach()),
                _ => (0.0, 0.0),
            };
            let whole = Rect::new(inner.x - reach, y, inner.width + reach * 2.0, high);
            (whole, vec![whole])
        }
        Kind::Actions => {
            let whole = Rect::new(inner.x, y, inner.width, height::BUTTON);
            (whole, vec![whole])
        }
        Kind::Buttons => {
            let whole = Rect::new(inner.x, y, inner.width, bar_size(part, inner.width).y);
            (whole, vec![whole])
        }
        Kind::Message(said, most) => return message(said, *most, inner),
        Kind::Notice { .. } => {
            let wide = (bounds.width - space::INNER * 2.0).max(0.0);
            let high = match part.hosted.first() {
                Some(Hosted::Notice(card)) => {
                    let has_keyboard = keyboard == Some(Spot::Notice(part.name));
                    card.height(&Font::ui(), wide, has_keyboard).min(rest)
                }
                _ => 0.0,
            };
            let card = Rect::new(bounds.x + space::INNER, y, wide, high);
            // There is some room below it too.
            (
                Rect::new(bounds.x, y, bounds.width, high + space::INNER),
                vec![card],
            )
        }
        Kind::Words(said, _) => return words(part, said, inner),
        Kind::Card(said) => {
            let room = (inner.width - space::GAP * 2.0).max(0.0);
            lines = Font::ui().wrap(said, text::SIDE, room);
            let words = lines.len() as f32 * high();
            let size = bar_size(part, room);
            let whole = Rect::new(inner.x, y, inner.width, words + size.y + space::GAP * 3.0);
            let bar = Rect::new(
                whole.x + space::GAP,
                whole.bottom() - space::GAP - size.y,
                room,
                size.y,
            );
            (whole, vec![bar])
        }
        Kind::List { is_compact } => {
            let height = match part.hosted.first() {
                Some(Hosted::List(list)) if *is_compact => list.height_with(usize::MAX).min(bounds.height * 0.75),
                _ => rest,
            };
            let whole = Rect::new(bounds.x, y, bounds.width, height);
            (whole, vec![whole])
        }
        Kind::Details => {
            let whole = Rect::new(bounds.x, y, bounds.width, rest);
            (whole, vec![whole])
        }
        Kind::ShortList(most) => {
            let high = match part.hosted.first() {
                Some(Hosted::List(list)) => list.height_with(*most),
                _ => 0.0,
            };
            let whole = Rect::new(bounds.x, y, bounds.width, high.min(bounds.height * AREA_SHARE));
            (whole, vec![whole])
        }
        Kind::Cards => {
            let whole = Rect::new(inner.x, y, inner.width, rest);
            (whole, vec![whole])
        }
        // It only says how what is around it stands.
        Kind::Along(_) => (Rect::new(bounds.x, y, 0.0, 0.0), Vec::new()),
        Kind::Slider(_) => {
            let whole = Rect::new(bounds.x, y, bounds.width, height::BUTTON);
            (whole, vec![whole])
        }
        // The line before the next column.
        Kind::Beside(_) | Kind::Aside(_) => {
            let whole = Rect::new(bounds.right(), bounds.y, line::THIN, bounds.height);
            (whole, Vec::new())
        }
        Kind::Below => {
            let whole = Rect::new(bounds.x, y, bounds.width, line::THIN);
            (whole, Vec::new())
        }
        Kind::Over { .. } => (bounds, Vec::new()),
        Kind::Foot { is_low, .. } => {
            let whole = Rect::new(bounds.x, y, bounds.width, foot_height(*is_low));
            let mut line = whole;
            line.width = (whole.width - foot_edge(*is_low)).max(0.0);
            (whole, vec![at_end(part, &mut line)])
        }
        Kind::Rule => {
            let whole = Rect::new(bounds.x, y, bounds.width, line::THIN);
            (whole, Vec::new())
        }
        Kind::Shares => {
            let whole = Rect::new(inner.x, y, inner.width, ShareBar::HEIGHT);
            (whole, vec![whole])
        }
        Kind::Own(high) => {
            let whole = Rect::new(bounds.x, y, bounds.width, high.unwrap_or(rest));
            (whole, vec![whole])
        }
    };
    let words = whole.min();
    Place {
        whole,
        hosted,
        lines,
        words,
        ..Place::default()
    }
}

const fn foot_height(is_low: bool) -> f32 {
    if is_low { height::BUTTON } else { height::FOOT }
}

/// What stands before words that say how something is.
const fn sign_of(tone: Tone) -> Option<Icon> {
    match tone {
        Tone::Danger => Some(Icon::ERROR),
        Tone::Warning => Some(Icon::WARNING),
        Tone::Success => Some(Icon::CHECK),
        Tone::Info => Some(Icon::INFO),
        Tone::Neutral | Tone::Accent => None,
    }
}

/// How far what is in a foot stays from the edge.
const fn foot_edge(is_low: bool) -> f32 {
    if is_low { space::EDGE } else { space::STEP }
}

fn message_line() -> f32 {
    Font::ui().line_height(text::NAME).round()
}

/// A message in at most so many lines, the last of which has all the rest then.
fn message(said: &str, most: usize, inner: Rect) -> Place {
    let mut lines = Font::ui().wrap(said, text::NAME, inner.width);
    let is_cut = lines.len() > most;
    lines.truncate(most);
    if let Some(last) = lines.last_mut().filter(|_| is_cut) {
        last.end = said.len();
    }
    let high = lines.len() as f32 * message_line();
    Place {
        whole: Rect::new(inner.x, inner.y, inner.width, high),
        words: inner.min(),
        lines,
        is_cut,
        ..Place::default()
    }
}

/// Words with their buttons, in the middle beside each other. `inner` is as wide as both may be together.
fn words(part: &Part, said: &str, inner: Rect) -> Place {
    let size = bar_size(part, f32::INFINITY);
    let beside = inner.width - space::GAP - size.x;
    // Words that would have less room than their buttons stand above them.
    let is_beside = size.x > 0.0 && beside >= size.x;
    let room = if is_beside { beside } else { inner.width };
    let lines = Font::ui().wrap(said, text::SIDE, room);
    let words = lines.len() as f32 * high();
    let mut whole = Rect::new(inner.x, inner.y, inner.width, words);
    let mut corner = inner.min();
    let mut bar = Rect::new(inner.x, inner.y, 0.0, 0.0);
    if is_beside {
        whole.height = words.max(size.y);
        corner.y += ((whole.height - words) * 0.5).round();
        let widths = lines
            .iter()
            .map(|line| Font::ui().measure(&said[line.clone()], text::SIDE).x);
        let from = inner.x + widths.fold(0.0, f32::max) + space::GAP;
        let last = inner.right() - size.x;
        // Buttons that nearly reach the edge would look as if they missed it.
        let x = if last - from < size.x { last } else { from };
        bar = Rect::new(x, whole.center().y - size.y * 0.5, size.x, size.y);
    } else if size.x > 0.0 {
        let size = bar_size(part, inner.width);
        bar = Rect::new(inner.x, whole.bottom() + space::TIGHT, inner.width, size.y);
        whole.height += space::TIGHT + size.y;
    }
    Place {
        whole,
        hosted: vec![bar],
        lines,
        words: corner,
        ..Place::default()
    }
}

const fn takes_the_rest(kind: &Kind) -> bool {
    matches!(kind, Kind::List { is_compact: false } | Kind::Cards | Kind::Details | Kind::Own(None))
}

/// The most of the width that a column at a side has.
const LEFT: f32 = 0.42;
/// How much of what is below it something that opens over the rest leaves in sight at least.
const BESIDE: f32 = 40.0;

/// The room of the bar above the columns, in which its buttons stand in the middle.
const BAR: f32 = (height::HEAD - height::BUTTON) * 0.5;

/// Between the edge of a plate and its buttons.
const PLATE: f32 = space::HAIR + line::THIN;

/// The places of all parts: the bar over the whole width, the columns below it, what is open over them, and the foot.
fn places(parts: &[Part], ground: Ground, bounds: Rect, keyboard: Option<Spot>) -> Vec<Place> {
    if ground == Ground::Plate {
        // Buttons keep some room to the edges of a panel, which is another one on a plate.
        let corner = bounds.min() + Vec2::new(PLATE - space::NEAR, PLATE - space::HAIR);
        let size = Vec2::new(bounds.width - (PLATE - space::NEAR) * 2.0, bounds.height);
        return column(parts, ground, Rect::from_min_size(corner, size), keyboard);
    }
    let foot = parts.last().filter(|part| matches!(part.kind, Kind::Foot { .. }));
    let mut rest = &parts[..parts.len() - usize::from(foot.is_some())];
    let mut area = bounds;
    let low = foot.is_some_and(|foot| matches!(foot.kind, Kind::Foot { is_low: true, .. }));
    if foot.is_some() {
        area.height = (bounds.height - foot_height(low)).max(0.0);
    }
    let mut all = Vec::with_capacity(parts.len());
    if let Some(at) = rest.iter().position(|part| part.kind == Kind::Below) {
        // The names of pages reach from edge to edge.
        let has_tabs = rest[..at].iter().filter_map(bar_of).any(crate::controls::Toolbar::has_tabs);
        let room = if has_tabs { 0.0 } else { BAR };
        // Buttons begin a hair below an edge by themselves.
        let from = area.y + room - space::HAIR;
        all = column(&rest[..at], ground, Rect::new(area.x, from, area.width, 0.0), keyboard);
        let ends = all.iter().map(|place| place.whole.bottom() + room);
        let y = ends.fold(area.y, f32::max);
        all.push(place(&rest[at], area, y, 0.0, keyboard));
        let y = y + line::THIN;
        area = Rect::new(area.x, y, area.width, (area.bottom() - y).max(0.0));
        rest = &rest[at + 1..];
    }
    let is_over = |part: &Part| matches!(part.kind, Kind::Over { .. });
    let (columns, mut overs) = rest.split_at(rest.iter().position(is_over).unwrap_or(rest.len()));
    all.extend(beside_each_other(columns, ground, area, keyboard));
    let mut layer = 0;
    while let Some((marker, after)) = overs.split_first() {
        let end = after.iter().position(is_over).unwrap_or(after.len());
        let whole = match marker.kind {
            Kind::Over { side, wide } => {
                let wide = wide.min(area.width - BESIDE).max(0.0);
                let x = if side == Side::Left { area.x } else { area.right() - wide };
                Rect::new(x, area.y, wide, area.height)
            }
            _ => area,
        };
        layer += 1;
        let its = std::iter::once(place(marker, whole, whole.y, 0.0, keyboard));
        let its = its.chain(column(&after[..end], ground, whole, keyboard));
        all.extend(its.map(|place| Place { layer, ..place }));
        overs = &after[end..];
    }
    all.extend(foot.map(|foot| place(foot, bounds, area.bottom(), 0.0, keyboard)));
    all
}

/// The places of up to three columns.
fn beside_each_other(parts: &[Part], ground: Ground, mut area: Rect, keyboard: Option<Spot>) -> Vec<Place> {
    let narrow = |wide: f32| wide.min(area.width * LEFT).round();
    let beside = parts.iter().enumerate().find_map(|(at, part)| match part.kind {
        Kind::Beside(wide) => Some((at, narrow(wide))),
        _ => None,
    });
    let aside = parts.iter().enumerate().find_map(|(at, part)| match part.kind {
        Kind::Aside(wide) => Some((at, narrow(wide))),
        _ => None,
    });
    let mut all = Vec::with_capacity(parts.len());
    let mut from = 0;
    if let Some((at, wide)) = beside {
        let left = Rect::new(area.x, area.y, wide, area.height);
        all = column(&parts[..at], ground, left, keyboard);
        all.push(place(&parts[at], left, left.y, 0.0, keyboard));
        let x = left.right() + line::THIN;
        area = Rect::new(x, area.y, (area.right() - x).max(0.0), area.height);
        from = at + 1;
    }
    let Some((at, wide)) = aside else {
        all.extend(column(&parts[from..], ground, area, keyboard));
        return all;
    };
    let middle = Rect::new(area.x, area.y, (area.width - wide - line::THIN).max(0.0), area.height);
    all.extend(column(&parts[from..at], ground, middle, keyboard));
    all.push(place(&parts[at], middle, middle.y, 0.0, keyboard));
    let right = Rect::new(middle.right() + line::THIN, area.y, wide, area.height);
    all.extend(column(&parts[at + 1..], ground, right, keyboard));
    all
}

/// The room below the last part. A list goes down to the edge.
fn foot(last: Option<&Kind>) -> f32 {
    match last {
        Some(kind) if !takes_the_rest(kind) => space::INNER,
        _ => 0.0,
    }
}

/// The parts that stand in one line, with the marker between each two of them. Most are alone in theirs.
fn lines_of(parts: &[Part]) -> Vec<&[Part]> {
    let mut lines = Vec::with_capacity(parts.len());
    let mut from = 0;
    while from < parts.len() {
        let mut end = from + 1;
        while matches!(parts.get(end), Some(Part { kind: Kind::Along(_), .. })) {
            end = (end + 2).min(parts.len());
        }
        lines.push(&parts[from..end]);
        from = end;
    }
    lines
}

/// The room at each side of a part that it keeps by itself.
const fn keeps(kind: &Kind) -> f32 {
    match kind {
        Kind::Field { .. } | Kind::Buttons | Kind::Area { .. } | Kind::Words(..) => space::EDGE,
        Kind::Tools => space::NEAR,
        _ => 0.0,
    }
}

/// The places of parts that stand beside each other, all of them in the middle of the line.
fn in_line(parts: &[Part], bounds: Rect, y: f32, keyboard: Option<Spot>) -> Vec<Place> {
    let own = |part: &Part| bar_size(part, f32::INFINITY).x;
    // The widths of each, at least and at most.
    let mut wide: Vec<[f32; 2]> = Vec::with_capacity(parts.len());
    for (at, part) in parts.iter().enumerate() {
        let before = at.checked_sub(1).map(|before| &parts[before].kind);
        wide.push(match (&part.kind, before) {
            (Kind::Along(_), _) => [space::GAP; 2],
            (_, Some(Kind::Along(Some(between)))) => *between,
            _ => [own(part); 2],
        });
    }
    let edge = parts.first().map_or(0.0, |first| space::NEAR.max(keeps(&first.kind)));
    let room = bounds.width - edge - space::EDGE;
    let mut left = (room - wide.iter().map(|[least, _]| least).sum::<f32>()).max(0.0);
    for [least, most] in wide.iter_mut().rev() {
        let more = (*most - *least).clamp(0.0, left);
        *least += more;
        left -= more;
    }
    // What nobody takes is between the first one and the others, which end where the line does.
    if let Some([gap, _]) = wide.get_mut(1) {
        *gap += left;
    }
    let mut x = bounds.x + edge;
    let mut places = Vec::with_capacity(parts.len());
    for (part, [wide, _]) in parts.iter().zip(wide) {
        let room = keeps(&part.kind);
        let own = Rect::new(x - room, bounds.y, wide + room * 2.0, bounds.height);
        places.push(place(part, own, y, 0.0, keyboard));
        x += wide;
    }
    let high = places.iter().map(|place| place.whole.height).fold(0.0, f32::max);
    for place in &mut places {
        let down = Vec2::new(0.0, ((high - place.whole.height) * 0.5).round());
        place.whole = place.whole.translate(down);
        place.words += down;
        for hosted in &mut place.hosted {
            *hosted = hosted.translate(down);
        }
    }
    places
}

/// The places of parts that stand below each other.
fn column(parts: &[Part], ground: Ground, bounds: Rect, keyboard: Option<Spot>) -> Vec<Place> {
    if parts.iter().any(|part| matches!(part.kind, Kind::Along(_))) {
        return column_of_lines(parts, ground, bounds, keyboard);
    }
    let gaps: Vec<f32> = (0..parts.len())
        .map(|at| {
            gap(
                at.checked_sub(1).map(|above| &parts[above].kind),
                &parts[at].kind,
            )
        })
        .collect();
    let takers = parts
        .iter()
        .filter(|part| takes_the_rest(&part.kind))
        .count();
    let is_notice = |part: &&Part| matches!(part.kind, Kind::Notice { .. });
    let high = |part: &Part, rest: f32| place(part, bounds, 0.0, rest, keyboard).whole.height;
    let fixed = parts
        .iter()
        .filter(|part| !takes_the_rest(&part.kind) && !is_notice(part));
    let taken: f32 = fixed.map(|part| high(part, 0.0)).sum();
    let foot = foot(parts.last().map(|part| &part.kind));
    let left = bounds.height - taken - gaps.iter().sum::<f32>() - foot;
    // A notice may take all that is left, as there is something to answer first.
    let for_notice = (left - space::INNER).max(0.0);
    let notices: f32 = parts
        .iter()
        .filter(is_notice)
        .map(|part| high(part, for_notice))
        .sum();
    let share = ((left - notices) / takers.max(1) as f32).max(0.0);
    let is_last = |part: &Part| parts.last().is_some_and(|last| std::ptr::eq(last, part));
    let mut y = bounds.y;
    parts
        .iter()
        .zip(gaps)
        .map(|(part, gap)| {
            let rest = match part.hosted.first() {
                _ if is_notice(&part) => for_notice,
                // A card over the rest has an edge of its own there.
                Some(Hosted::List(list)) if ground == Ground::Popup && is_last(part) => list.ends_whole(share),
                _ => share,
            };
            let place = place(part, bounds, y + gap, rest, keyboard);
            y = place.whole.bottom();
            place
        })
        .collect()
}

/// The same where some of them stand beside each other. What is above and below such a line is a column of its own.
fn column_of_lines(parts: &[Part], ground: Ground, bounds: Rect, keyboard: Option<Spot>) -> Vec<Place> {
    let lines = lines_of(parts);
    let mut all = Vec::with_capacity(parts.len());
    let mut y = bounds.y;
    let mut above: Option<&Kind> = None;
    let mut from = 0;
    for line in lines {
        let at = from;
        from += line.len();
        if line.len() == 1 {
            continue;
        }
        // What stands above it has no more room than it needs.
        let before = all.len();
        if before < at {
            all.extend(column(&parts[before..at], ground, Rect::new(bounds.x, y, bounds.width, 0.0), keyboard));
            y = all.last().map_or(y, |last: &Place| last.whole.bottom());
            above = parts.get(at.wrapping_sub(1)).map(|part| &part.kind);
        }
        y += gap(above, &line[0].kind);
        let places = in_line(line, bounds, y, keyboard);
        y = places.iter().map(|place| place.whole.bottom()).fold(y, f32::max);
        all.extend(places);
        above = Some(&line[0].kind);
    }
    let rest = &parts[all.len()..];
    if !rest.is_empty() {
        let area = Rect::new(bounds.x, y, bounds.width, (bounds.bottom() - y).max(0.0));
        all.extend(column(rest, ground, area, keyboard));
    }
    all
}

#[cfg(test)]
mod short_list_tests {
    use super::*;
    use crate::lists::{LineSource, ListLine};
    use crate::view::{Parts, Rows};

    struct Count(usize);

    impl LineSource for Count {
        fn count(&self) -> usize { self.0 }
        fn line(&self, at: usize) -> ListLine {
            ListLine { name: format!("Row {at}"), ..ListLine::default() }
        }
    }

    #[test]
    fn a_short_list_reserves_its_rows_and_leaves_the_rest_to_the_main_list() {
        let font = Font::mono();
        let bounds = Rect::new(0.0, 0.0, 250.0, 450.0);
        for count in [1, 3, 15] {
            let mut parts = Parts { old: vec![], new: vec![], theme: None, scale: None, code: &font, goes_round: false, ground: Ground::Panel };
            parts.list("main", Rows::new(Rc::new(Count(25))));
            parts.list("sets", Rows::new(Rc::new(Count(count))).at_most(3));
            let heights = places(&parts.new, Ground::Panel, bounds, None);
            let [main, short] = heights.as_slice() else { panic!("two lists") };
            let Some(Hosted::List(list)) = parts.new[1].hosted.first() else { panic!("a list") };
            assert_eq!(short.whole.height, list.height_with(3));
            assert_eq!(main.whole.bottom() + space::GAP, short.whole.y);
            assert_eq!(short.whole.bottom(), bounds.bottom() - space::INNER);
        }
    }
}

/// Words in the lines they were broken into.
fn write(canvas: &mut Canvas, said: &str, lines: &[Range<usize>], corner: Vec2, ink: Color) {
    for (at, range) in lines.iter().enumerate() {
        let corner = corner + Vec2::new(0.0, at as f32 * high());
        canvas.text(&Font::ui(), &said[range.clone()], corner, text::SIDE, ink);
    }
}

impl<M: ViewModel> View<M> {
    /// Where the parts are in `bounds`. It is worked out once until something changes.
    pub(super) fn places(&self, bounds: Rect) -> Rc<Vec<Place>> {
        let mut laid = self.laid.borrow_mut();
        if let Some((of, places)) = &*laid
            && *of == bounds
        {
            return Rc::clone(places);
        }
        let places = Rc::new(places(&self.parts, self.ground, bounds, self.spot()));
        *laid = Some((bounds, Rc::clone(&places)));
        places
    }

    /// How high it has to be for all of its parts at this width, with at most so many lines of a list. For who gives it a place
    /// over something else.
    pub fn height_with(&self, wide: f32, most: usize) -> f32 {
        let places = places(&self.parts, self.ground, Rect::new(0.0, 0.0, wide, 0.0), self.spot());
        let lines = self.parts.iter().map(|part| {
            let rows = match part.kind { Kind::ShortList(limit) => most.min(limit), _ => most };
            part.hosted.iter().map(|hosted| match hosted {
                Hosted::List(list) => list.height_with(rows),
                _ => 0.0,
            }).sum::<f32>()
        });
        places.last().map_or(0.0, |last| last.whole.bottom()) + lines.sum::<f32>() + space::INNER
    }

    /// How large a view [on a plate](super::Parts::on_a_plate) is with all of its buttons, which go on in another row where they would be
    /// wider than `most`.
    pub fn plate_size(&self, most: f32) -> Vec2 {
        let rows = self.parts.iter().map(|part| bar_size(part, most - PLATE * 2.0));
        let size = rows.fold(Vec2::ZERO, |all, one| Vec2::new(all.x.max(one.x), all.y + one.y));
        size + Vec2::splat(PLATE * 2.0)
    }

    /// Where the widget of a part is, for what a program shows beside it.
    pub fn place_of(&self, bounds: Rect, spot: Spot) -> Option<Rect> {
        let places = self.places(bounds);
        self.parts
            .iter()
            .zip(places.iter())
            .find_map(|(part, place)| {
                let at = part
                    .hosted
                    .iter()
                    .position(|hosted| hosted.spot(part.name) == spot)?;
                place.hosted.get(at).copied()
            })
    }

    /// The part under the pointer with a button that is there only then.
    pub(super) fn shy_part(&self, bounds: Rect, point: Option<Vec2>) -> Option<&'static str> {
        let (point, places) = (point?, self.places(bounds));
        let layer = layer_at(&self.parts, &places, point);
        let mut parts = self.parts.iter().zip(places.iter()).filter(|(_, place)| place.layer == layer);
        let is_shy = |hosted: &Hosted| matches!(hosted, Hosted::Bar(bar) if bar.tools().iter().any(|tool| tool.is_shy));
        let (part, _) = parts
            .find(|(part, place)| place.whole.contains(point) && part.hosted.iter().any(is_shy))?;
        Some(part.name)
    }

    /// All of a message that is cut at a place.
    pub(super) fn message_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let places = self.places(bounds);
        let layer = layer_at(&self.parts, &places, point);
        self.parts
            .iter()
            .zip(places.iter())
            .filter(|(_, place)| place.layer == layer)
            .find_map(|(part, place)| match &part.kind {
                Kind::Message(said, _) if place.is_cut && place.whole.contains(point) => {
                    Some(said.clone())
                }
                _ => None,
            })
    }

    pub(super) fn paint_all(&self, ctx: &mut Paint<'_>, fraction: f32) {
        if self.is_stale {
            // The program changed the model after this frame's tick, so the parts are still those of before.
            ctx.redraw_after(0.0);
        }
        let (t, bounds) = (ctx.theme, ctx.bounds);
        match self.ground {
            Ground::Panel => ctx.canvas.fill_rect(bounds, t.panel()),
            Ground::Popup => parts::popup(ctx.canvas, t, bounds),
            Ground::Plate => parts::plate(ctx.canvas, t, bounds),
            Ground::Behind => {}
        }
        let places = self.places(bounds);
        let layer = self.pointer.map_or(0, |point| layer_at(&self.parts, &places, point));
        let has_keyboard = self.spot();
        let font = Font::ui();
        for (part, place) in self.parts.iter().zip(places.iter()) {
            self.paint_words(ctx, part, place);
            for (hosted, &area) in part.hosted.iter().zip(&place.hosted) {
                let is_code = matches!(part.kind, Kind::Field { is_code: true, .. });
                let is_field = matches!(hosted, Hosted::Field(..));
                let is_bar = matches!(hosted, Hosted::Bar(_));
                // The buttons of a head are for all of it.
                let over = if is_bar { place.whole } else { area };
                let has_menu = is_bar && self.menu_of == Some(part.name);
                let is_over = place.layer == layer && self.pointer.is_some_and(|point| over.contains(point));
                let mut child = Paint {
                    canvas: &mut *ctx.canvas,
                    font: if is_code && is_field {
                        &self.code
                    } else {
                        &font
                    },
                    bounds: area,
                    hovered: (ctx.hovered && is_over) || has_menu,
                    focused: ctx.focused && has_keyboard == Some(hosted.spot(part.name)),
                    ..*ctx
                };
                hosted.widget().paint_between(&mut child, fraction);
            }
        }
    }

    fn paint_words(&self, ctx: &mut Paint<'_>, part: &Part, place: &Place) {
        let t = ctx.theme;
        match &part.kind {
            Kind::Head(title, tone) => {
                let end = place
                    .hosted
                    .first()
                    .map_or(place.whole.right(), |bar| bar.x);
                let ink = tone.map_or(t.ink(), |tone| t.ink_of(tone));
                parts::head_in(ctx.canvas, place.whole, title, end - space::INNER, ink);
            }
            Kind::Field { label, .. } if !label.is_empty() => {
                let x = place.whole.x + space::EDGE;
                let area = Rect::new(x, place.whole.y, LABEL, height::BUTTON);
                parts::word(ctx.canvas, &Font::ui(), area, label, text::SIDE, t.quiet());
            }
            Kind::Words(said, tone) => {
                write(ctx.canvas, said, &place.lines, place.words, t.ink_of(*tone));
            }
            Kind::Message(said, _) => {
                let high = message_line();
                for (at, line) in place.lines.iter().enumerate() {
                    let y = place.words.y + at as f32 * high;
                    let area = Rect::new(place.words.x, y, place.whole.width, high);
                    let line = said[line.clone()].trim().replace('\n', " ");
                    parts::word(ctx.canvas, &Font::ui(), area, &line, text::NAME, t.ink());
                }
            }
            Kind::Card(said) => {
                ctx.canvas
                    .rounded_rect(place.whole, t.radius(corner::BUTTON), t.card());
                let corner = place.whole.min() + Vec2::splat(space::GAP);
                write(ctx.canvas, said, &place.lines, corner, t.ink());
            }
            Kind::Beside(_) | Kind::Aside(_) | Kind::Below => {
                ctx.canvas.fill_rect(place.whole, t.line());
            }
            Kind::Over { side, .. } => {
                let (whole, all) = (place.whole, ctx.bounds);
                // Its shadow falls on what it lies over, and not on the bar above it.
                let room = Rect::new(all.x, whole.y, all.width, whole.height);
                ctx.canvas.clipped(room, |canvas| {
                    parts::shadow(canvas, t, whole, 0.0, Elevation::E2);
                    canvas.fill_rect(whole, t.popup());
                    let edge = if *side == Side::Left { whole.right() } else { whole.x - line::THIN };
                    canvas.fill_rect(Rect::new(edge, whole.y, line::THIN, whole.height), t.line());
                });
            }
            Kind::Foot { says, tone, is_low } => {
                let whole = place.whole;
                parts::rule(ctx.canvas, t, whole.x, whole.y, whole.width);
                let end = place.hosted.first().map_or(whole.right(), |bar| bar.x);
                let mut x = whole.x + foot_edge(*is_low);
                let mut ink = t.quiet();
                if let Some(sign) = sign_of(*tone) {
                    let place = Rect::new(x, whole.y, icon::USUAL, whole.height);
                    parts::sign(ctx.canvas, place, sign, icon::USUAL, t.ink_of(*tone));
                    x = place.right() + space::INNER;
                    ink = t.ink();
                }
                let wide = (end - space::EDGE - x).max(0.0);
                let area = Rect::new(x, whole.y, wide, whole.height);
                parts::word(ctx.canvas, &Font::ui(), area, says, text::SIDE, ink);
            }
            Kind::Rule => {
                parts::rule(
                    ctx.canvas,
                    t,
                    place.whole.x,
                    place.whole.y,
                    place.whole.width,
                );
            }
            _ => {}
        }
    }
}
