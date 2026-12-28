//! A canvas with parts on it that can be chosen, moved and sized, such as the screen of a program that somebody arranges.
//!
//! A program says what is on it with a [`BoardPage`], and hears through a [`BoardLink`] what somebody wants. The board changes
//! nothing by itself: a part that was dragged goes back when the program doesn't move it.

mod draw;
mod hands;
mod shape;

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};

use self::hands::Drag;
use self::shape::{Grip, Keys};
pub use self::shape::tenths;
use crate::Ui;
use crate::controls::{Tool, Toolbar};
use crate::look::{Icon, space};

/// How wide the rulers are.
const RULER: f32 = 22.0;
/// The room around the board when all of it is in sight.
const AROUND: f32 = 20.0;
/// How far apart the numbers of a ruler are at least.
const APART: f32 = 60.0;
/// How small and how large the board is drawn.
const ZOOM: [f32; 2] = [0.05, 16.0];
/// The largest it becomes by itself.
const FITS: f32 = 8.0;
/// How much a press on one of the buttons changes it.
const STEP: f32 = 1.25;

const OUT: &str = "board.out";
const WHOLE: &str = "board.whole";
const IN: &str = "board.in";
const FIT: &str = "board.fit";

/// What lies behind the parts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardGround {
    #[default]
    Dark,
    Light,
    /// Squares, which show what can be seen through.
    Checker,
}

/// Something on a [`Board`].
#[derive(Clone, Debug, Default)]
pub struct BoardPart {
    /// What it is called. No other part has this name.
    pub id: String,
    /// Where it is, in the units of the board from its upper left corner.
    pub area: Rect,
    /// The part that it is in, if it isn't on the board itself. That one comes before it.
    pub within: Option<String>,
    /// What kind of a thing it is. It stands in a part without a text.
    pub kind: String,
    pub text: String,
    pub fill: Option<Color>,
    pub outline: Option<Color>,
    pub picture: Option<Image>,
    /// Drawn weakly, for one that wouldn't be seen in the program.
    pub is_faint: bool,
    /// Not drawn, and the pointer goes through it.
    pub is_hidden: bool,
    /// The pointer goes through it.
    pub is_locked: bool,
    /// Why it can't be moved, as a sentence.
    pub stays: String,
    /// Why its size can't be changed.
    pub keeps_its_size: String,
}

/// What is on a [`Board`].
#[derive(Clone, Default)]
pub struct BoardPage {
    /// Whose page it is, such as a path. Another one begins with all of it in sight.
    pub id: String,
    pub size: Vec2,
    /// Those that are behind first.
    pub parts: Vec<BoardPart>,
    /// The chosen ones. The last one is what the program shows the values of.
    pub chosen: Vec<String>,
    /// The program itself, in the units of the board. Without it each part is drawn as what it says about itself.
    pub drawn: Option<Rc<RefCell<Ui>>>,
    pub ground: BoardGround,
    /// The step of the grid, if there is one.
    pub grid: Option<f32>,
    /// Parts keep to the lines of what is beside them.
    pub snaps: bool,
    /// Why nothing can be changed at the moment. The page is drawn weakly as long as there is a reason.
    pub rests: String,
}

/// What somebody wants of a [`Board`].
#[derive(Clone, Debug, PartialEq)]
pub enum BoardEvent {
    /// These are chosen now, all of them.
    Chose(Vec<String>),
    /// A double click, or Enter.
    Opened(String),
    /// The chosen ones go this far. Those that are in another chosen one go along with it and aren't named.
    Moved { ids: Vec<String>, by: Vec2 },
    /// A part has this place and size.
    Sized { id: String, area: Rect },
    /// Something can't be moved or sized, and why.
    Refused(String),
}

/// What is said between a [`Board`] and its program. Both have the same one.
#[derive(Clone, Debug, Default)]
pub struct BoardLink(Rc<Said>);

#[derive(Debug, Default)]
struct Said {
    events: RefCell<Vec<BoardEvent>>,
    zoom: Cell<Option<Zoom>>,
    look: Cell<BoardLook>,
}

/// How somebody looks at a [`Board`], for a program that shows it the same way another time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoardLook {
    /// How many pixels a unit is. Without it all of the board is in sight, however large the window is.
    pub zoom: Option<f32>,
    /// How far the board is from the middle, in pixels.
    pub pan: Vec2,
}

/// How large a board is asked to be drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zoom {
    /// All of it in sight, however large the window is.
    Fit,
    /// A pixel for each unit.
    Whole,
    By(f32),
    As(BoardLook),
}

impl BoardLink {
    /// What happened since the last time.
    #[must_use]
    pub fn take(&self) -> Vec<BoardEvent> {
        self.0.events.take()
    }

    pub fn zoom_in(&self) {
        self.0.zoom.set(Some(Zoom::By(STEP)));
    }

    pub fn zoom_out(&self) {
        self.0.zoom.set(Some(Zoom::By(1.0 / STEP)));
    }

    /// All of it in sight.
    pub fn fit(&self) {
        self.0.zoom.set(Some(Zoom::Fit));
    }

    /// How it is looked at now.
    #[must_use]
    pub fn look(&self) -> BoardLook {
        self.0.look.get()
    }

    /// Looks at it like this from the next page on, also when that is the first one.
    pub fn look_as(&self, look: BoardLook) {
        self.0.zoom.set(Some(Zoom::As(look)));
        self.0.look.set(look);
    }

    fn say(&self, event: BoardEvent) {
        self.0.events.borrow_mut().push(event);
    }
}

/// Where the board is on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sight {
    /// Its upper left corner.
    origin: Vec2,
    /// How many pixels a unit is.
    zoom: f32,
}

impl Sight {
    fn on_screen(self, area: Rect) -> Rect {
        Rect::from_min_size(self.origin + area.min() * self.zoom, area.size() * self.zoom)
    }

    fn on_board(self, point: Vec2) -> Vec2 {
        (point - self.origin) / self.zoom
    }
}

/// The canvas. A press chooses, a drag moves what is chosen or pulls at its edges, and one that begins on nothing chooses all
/// it goes over. The wheel moves the board, with Ctrl it changes how large it is.
///
/// It says [`Action::Changed`](crate::Action::Changed) whenever its [`BoardLink`] has something to say.
pub struct Board {
    link: BoardLink,
    page: BoardPage,
    /// Without one all of the board is in sight.
    zoom: Option<f32>,
    /// How far it is from the middle.
    pan: Vec2,
    drag: Option<Drag>,
    /// The part under the pointer.
    over: Option<String>,
    /// The edges of the chosen part under the pointer.
    grip: Grip,
    keys: Keys,
    /// When a part was pressed last, and which one.
    pressed: Option<(f64, String)>,
    zooms: RefCell<Toolbar>,
    /// What the buttons say at the moment: the size in percent, and whether it follows the window.
    said: Cell<(u32, bool)>,
    /// Where it was drawn last.
    bounds: Cell<Rect>,
}

impl Board {
    #[must_use]
    pub fn new(link: BoardLink) -> Self {
        Self {
            link,
            page: BoardPage::default(),
            zoom: None,
            pan: Vec2::ZERO,
            drag: None,
            over: None,
            grip: Grip::WHOLE,
            keys: Keys::default(),
            pressed: None,
            zooms: RefCell::new(Toolbar::default().floating()),
            said: Cell::default(),
            bounds: Cell::default(),
        }
    }

    /// Shows this. What somebody holds stays held as long as it is still there.
    pub fn show(&mut self, page: BoardPage) {
        if page.id != self.page.id {
            (self.zoom, self.pan, self.drag) = (None, Vec2::ZERO, None);
        }
        self.page = page;
        let is_there = |id: &str| self.page.parts.iter().any(|part| part.id == id);
        if self.over.as_deref().is_some_and(|over| !is_there(over)) {
            self.over = None;
        }
        if self.drag.as_ref().is_some_and(|drag| !drag.ids().iter().all(|id| is_there(id))) {
            self.drag = None;
        }
        if let Some(zoom) = self.link.0.zoom.take() {
            self.zoom_to(self.bounds.get(), zoom);
        }
        self.tell_look();
    }

    fn tell_look(&self) {
        self.link.0.look.set(BoardLook { zoom: self.zoom, pan: self.pan });
    }

    #[must_use]
    pub fn page(&self) -> &BoardPage {
        &self.page
    }

    fn part(&self, id: &str) -> Option<&BoardPart> {
        self.page.parts.iter().find(|part| part.id == id)
    }

    /// The parts that something is in, from the inside.
    fn around<'a>(&'a self, part: &'a BoardPart) -> impl Iterator<Item = &'a BoardPart> {
        // As many steps as there are parts, or one that is in itself would never end.
        let up = |part: &&'a BoardPart| self.part(part.within.as_deref()?);
        std::iter::successors(Some(part), up).skip(1).take(self.page.parts.len())
    }

    /// Whether it is chosen, or in something that is.
    fn goes_along(&self, part: &BoardPart, with: &[String]) -> bool {
        let is_one = |part: &BoardPart| with.contains(&part.id);
        is_one(part) || self.around(part).any(is_one)
    }

    /// The part in front at a point of the board.
    fn part_at(&self, point: Vec2) -> Option<&BoardPart> {
        let is_there = |part: &&BoardPart| {
            !part.is_hidden && !part.is_locked && part.area.contains(point) && !self.around(part).any(|part| part.is_hidden)
        };
        self.page.parts.iter().rev().find(is_there)
    }

    /// The chosen part that can be pulled at, which is the only one.
    fn single(&self) -> Option<&BoardPart> {
        match &*self.page.chosen {
            [only] => self.part(only).filter(|part| !part.is_hidden),
            _ => None,
        }
    }

    /// The room within the rulers.
    fn room(bounds: Rect) -> Rect {
        let size = (bounds.size() - Vec2::splat(RULER)).max(Vec2::ZERO);
        Rect::from_min_size(bounds.min() + Vec2::splat(RULER), size)
    }

    fn exact_sight(&self, bounds: Rect) -> Sight {
        let room = Self::room(bounds);
        let size = self.page.size.max(Vec2::ONE);
        let zoom = self.zoom.unwrap_or_else(|| {
            let fits = (room.size() - Vec2::splat(AROUND * 2.0)).max(Vec2::ONE) / size;
            fits.min_element().clamp(ZOOM[0], FITS)
        });
        let origin = room.center() - size * zoom * 0.5 + self.pan;
        Sight { origin, zoom }
    }

    /// Where it is drawn: on whole pixels, so that its edge is one line and not two weak ones.
    fn sight(&self, bounds: Rect) -> Sight {
        let sight = self.exact_sight(bounds);
        Sight { origin: sight.origin.round(), ..sight }
    }

    /// Draws it larger by a factor while what is at `point` stays there.
    fn zoom_at(&mut self, bounds: Rect, point: Vec2, by: f32) {
        let before = self.exact_sight(bounds);
        let zoom = (before.zoom * by).clamp(ZOOM[0], ZOOM[1]);
        self.zoom = Some(zoom);
        let stays = point - before.on_board(point) * zoom;
        self.pan += stays - self.exact_sight(bounds).origin;
    }

    fn zoom_to(&mut self, bounds: Rect, zoom: Zoom) {
        match zoom {
            Zoom::Fit => (self.zoom, self.pan) = (None, Vec2::ZERO),
            Zoom::Whole => {
                let by = 1.0 / self.sight(bounds).zoom;
                self.zoom_at(bounds, Self::room(bounds).center(), by);
            }
            Zoom::By(by) => self.zoom_at(bounds, Self::room(bounds).center(), by),
            Zoom::As(look) => {
                self.zoom = look.zoom.filter(|zoom| zoom.is_finite()).map(|zoom| zoom.clamp(ZOOM[0], ZOOM[1]));
                self.pan = if look.pan.is_finite() { look.pan } else { Vec2::ZERO };
            }
        }
    }

    /// Knows where it is, and has the buttons at the lower right say how large it is there.
    fn is_at(&self, bounds: Rect) {
        const SHARES: &[&str] = &["1600 %"];
        self.bounds.set(bounds);
        let says = ((self.sight(bounds).zoom * 100.0).round() as u32, self.zoom.is_none());
        if self.said.replace(says) == says {
            return;
        }
        let share = format!("{} %", says.0);
        self.zooms.borrow_mut().set_tools(vec![
            Tool::new(OUT, "").with_icon(Some(Icon::DASH)).with_tip("Smaller"),
            Tool::new(WHOLE, share).among(SHARES).with_tip("A pixel for each unit"),
            Tool::new(IN, "").with_icon(Some(Icon::ADD)).with_tip("Larger"),
            Tool::new(FIT, "Fit").apart().chosen(says.1).with_tip("All of it in sight, also when the window changes"),
        ]);
    }

    /// Where they are. Without room for them there are none.
    fn zoom_area(&self, bounds: Rect, font: &Font) -> Option<Rect> {
        use crate::Widget;
        let room = Self::room(bounds);
        let size = self.zooms.borrow().measure(font, room.size());
        let at = room.max() - size - Vec2::splat(space::GAP);
        (at.x > room.x && at.y > room.y).then(|| Rect::from_min_size(at.floor(), size))
    }
}
