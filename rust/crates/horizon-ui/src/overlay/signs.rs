//! The icons of what has no look of its own in a scene, such as a light, a camera or a marker.

use std::rc::Rc;

use glam::{UVec2, Vec2, Vec3};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::Sight;
use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, line, parts, space, text};

/// Half of an icon with its disc.
const HALF: f32 = 11.0;
/// One icon for each square of this side, so that ten thousand cost no more than a few hundred.
const CELL: f32 = 28.0;
/// How strong the icon is of what something stands in front of.
const HIDDEN: f32 = 0.38;
/// The disc of something that has only a name, and how long the arms of the cross on it are.
const PLAIN: Color = Color::rgb8(47, 45, 62);
const ARM: f32 = HALF * 0.42;

/// Where something is that may get an icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SignPlace {
    pub id: u32,
    pub at: Vec3,
    /// It is shown even where another one is nearer.
    pub is_chosen: bool,
}

/// An icon over a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub name: Rc<str>,
    /// `None` draws a cross, for something that has only a name.
    pub icon: Option<Icon>,
    pub color: Color,
    /// Its name stands beside it. It does so too while it is chosen or under the pointer.
    pub is_named: bool,
    /// Something stands in front of it.
    pub is_hidden: bool,
    /// A click goes through it.
    pub is_locked: bool,
}

/// One that is in sight.
#[derive(Clone, Debug)]
struct Shown {
    place: SignPlace,
    point: Vec2,
    depth: f32,
    sign: Sign,
}

impl Shown {
    fn disc(&self) -> Rect {
        Rect::from_center_size(self.point, Vec2::splat(HALF * 2.0))
    }

    const fn can_press(&self) -> bool {
        // The handles of what is chosen are where its icon is.
        !self.sign.is_locked && !self.place.is_chosen
    }
}

/// The icons over a scene. At most one stands in each square of the viewport, the nearest one, and all that are chosen.
#[derive(Clone, Debug, Default)]
pub struct Signs {
    /// The farthest first, so that each one covers those behind it.
    list: Vec<Shown>,
    /// The nearest one in each square, kept so that nothing is allocated for them in each frame.
    cells: Vec<Option<(f32, Vec2, SignPlace)>>,
    kept: Vec<(f32, Vec2, SignPlace)>,
}

impl Signs {
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// Takes those of `places` that are in sight. `sign` is asked only for them, with the id and how far away it is.
    pub fn fill(&mut self, sight: &impl Sight, area: Rect, places: impl IntoIterator<Item = SignPlace>, mut sign: impl FnMut(u32, f32) -> Sign) {
        let size = (area.size() / CELL).ceil().as_uvec2().max(UVec2::ONE);
        self.cells.clear();
        self.cells.resize((size.x * size.y) as usize, None);
        self.kept.clear();
        let room = area.expand(HALF);
        for place in places {
            let Some(point) = sight.on_screen(place.at).filter(|point| room.contains(*point)) else { continue };
            let found = (sight.depth(place.at), point, place);
            if place.is_chosen {
                self.kept.push(found);
                continue;
            }
            let cell = ((point - area.min()) / CELL).max(Vec2::ZERO).as_uvec2().min(size - 1);
            let held = &mut self.cells[(cell.y * size.x + cell.x) as usize];
            if held.is_none_or(|(depth, ..)| found.0 < depth) {
                *held = Some(found);
            }
        }
        self.kept.extend(self.cells.iter().flatten());
        self.kept.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.list.clear();
        let shown = self.kept.iter().map(|(depth, point, place)| Shown { place: *place, point: *point, depth: *depth, sign: sign(place.id, *depth) });
        self.list.extend(shown);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The nearest first, with where they are in the window. A program asks its renderer in this order what is hidden.
    pub fn nearest(&self) -> impl DoubleEndedIterator<Item = (u32, Vec2)> {
        self.list.iter().rev().map(|shown| (shown.place.id, shown.point))
    }

    #[must_use]
    pub fn bounds(&self, id: u32) -> Option<Rect> {
        self.list.iter().find(|shown| shown.place.id == id).map(Shown::disc)
    }

    /// Which one a click means.
    #[must_use]
    pub fn at(&self, point: Vec2) -> Option<u32> {
        self.list.iter().rev().find(|shown| shown.can_press() && shown.disc().contains(point)).map(|shown| shown.place.id)
    }

    /// `pointer` is where it is, if it is over the scene.
    pub fn paint(&self, canvas: &mut Canvas, font: &Font, pointer: Option<Vec2>) {
        for shown in &self.list {
            let (sign, disc) = (&shown.sign, shown.disc());
            let is_marked = shown.place.is_chosen || pointer.is_some_and(|point| disc.contains(point));
            let strength = if sign.is_hidden && !shown.place.is_chosen { HIDDEN } else { 1.0 };
            paint_sign(canvas, disc, sign, strength, is_marked);
            if sign.is_named || is_marked {
                let place = Rect::new(disc.right() + space::TIGHT, disc.y, f32::MAX, disc.height);
                // Readable over a bright floor as well as over a dark one.
                let shade = place.translate(Vec2::splat(line::THIN));
                parts::word(canvas, font, shade, &sign.name, text::SMALL, Color::BLACK.with_alpha(0.7 * strength));
                parts::word(canvas, font, place, &sign.name, text::SMALL, Color::WHITE.with_alpha(strength));
            }
        }
    }

    /// What a screen reader says of them, the nearest first.
    #[must_use]
    pub fn access(&self) -> Vec<AccessNode> {
        let node = |shown: &Shown| AccessNode::new(Role::Button, &*shown.sign.name, shown.disc()).selected(shown.place.is_chosen);
        self.list.iter().rev().map(node).collect()
    }
}

fn paint_sign(canvas: &mut Canvas, disc: Rect, sign: &Sign, strength: f32, is_marked: bool) {
    let (middle, half) = (disc.center(), HALF);
    canvas.circle(middle, half + line::THIN, Color::BLACK.with_alpha(0.55 * strength));
    if is_marked {
        canvas.circle(middle, half + line::MARK, Color::WHITE.with_alpha(0.9));
    }
    let ink = sign.color.with_alpha(sign.color.a * strength);
    match sign.icon {
        Some(icon) => parts::disc(canvas, disc, icon, ink),
        None => {
            canvas.circle(middle, half, PLAIN.with_alpha(strength));
            for arm in [Vec2::X, Vec2::Y] {
                canvas.line(middle - arm * ARM, middle + arm * ARM, line::MARK, ink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::FlatSight;

    const SIGHT: FlatSight = FlatSight { origin: Vec2::ZERO, zoom: 1.0, is_up: false };
    const AREA: Rect = Rect::new(0.0, 0.0, 280.0, 280.0);

    fn place(id: u32, x: f32, y: f32, near: f32) -> SignPlace {
        SignPlace { id, at: Vec3::new(x, y, near), is_chosen: false }
    }

    fn sign(name: &str) -> Sign {
        Sign { name: name.into(), icon: Some(Icon::MARKER), color: Color::WHITE, is_named: false, is_hidden: false, is_locked: false }
    }

    fn filled(places: &[SignPlace]) -> Signs {
        let mut signs = Signs::default();
        signs.fill(&SIGHT, AREA, places.iter().copied(), |id, _| sign(&id.to_string()));
        signs
    }

    #[test]
    fn the_nearest_one_stands_in_each_square() {
        let signs = filled(&[place(1, 10.0, 10.0, 0.1), place(2, 12.0, 12.0, 0.5), place(3, 15.0, 9.0, 0.2), place(4, 100.0, 10.0, 0.0)]);
        assert_eq!(signs.nearest().map(|(id, _)| id).collect::<Vec<_>>(), [2, 4]);
        assert_eq!((signs.at(Vec2::splat(11.0)), signs.at(Vec2::new(60.0, 10.0))), (Some(2), None));
    }

    #[test]
    fn a_chosen_one_is_there_too_and_leaves_its_place_to_the_handles() {
        let chosen = SignPlace { is_chosen: true, ..place(1, 10.0, 10.0, 0.9) };
        let signs = filled(&[chosen, place(2, 12.0, 12.0, 0.5)]);
        assert_eq!(signs.access().len(), 2);
        assert_eq!(signs.at(Vec2::splat(11.0)), Some(2));
    }

    #[test]
    fn only_what_is_in_sight_is_asked_for() {
        let places: Vec<_> = (0..10_000).map(|id| place(id, (id % 100) as f32 * 50.0, (id / 100) as f32 * 50.0, 0.0)).collect();
        let (mut signs, mut asked) = (Signs::default(), 0);
        signs.fill(&SIGHT, AREA, places, |_, _| {
            asked += 1;
            sign("one")
        });
        assert_eq!(asked, 36, "six in a row, and as many rows");
    }

    #[test]
    fn a_locked_one_is_seen_and_not_pressed() {
        let mut signs = Signs::default();
        signs.fill(&SIGHT, AREA, [place(1, 10.0, 10.0, 0.0)], |_, _| Sign { is_locked: true, ..sign("one") });
        assert!(!signs.is_empty() && signs.at(Vec2::splat(10.0)).is_none());
    }
}
