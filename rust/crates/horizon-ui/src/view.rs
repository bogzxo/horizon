//! A view of a tool as one widget, such as the search in all files or the changes of a repository: a head, fields, buttons, words
//! and long lists below each other.
//!
//! What there is to show is a [`ViewModel`]. It names its parts and what is in them with [`ViewModel::build`], as often as
//! something changes, and hears in [`ViewModel::heard`] what somebody did with one of them. The [`View`] places the parts, draws
//! them, and gives them the pointer, the keyboard, tooltips, menus and the wheel. A part keeps its caret, its place in a list and
//! what is typed for as long as there is one with its name.
//!
//! ```ignore
//! const NAMES: &str = "names";
//! const FILTER: &str = "filter";
//!
//! impl ViewModel for Names {
//!     type Pick = ();
//!
//!     fn build(&self, parts: &mut Parts) {
//!         parts.head("head", "Names", Vec::new());
//!         parts.field(FILTER, Field { hint: "Filter", ..Field::new(&self.filter) });
//!         parts.list(NAMES, Rows::new(Rc::clone(&self.rows)).chosen(self.chosen).empty("Nobody"));
//!     }
//!
//!     fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
//!         match (part, said) {
//!             (FILTER, Said::Typed(text)) => self.show(text),
//!             (NAMES, Said::Chose(at)) => self.chosen = at,
//!             _ => {}
//!         }
//!     }
//!
//!     fn asks(&mut self) -> &mut Asks {
//!         &mut self.asks
//!     }
//! }
//! ```

mod access;
mod carry;
mod host;
mod parts;
mod places;

use glam::Vec2;
use horizon_input::{Key, Modifiers};

pub use carry::Held;
pub use host::View;
pub use parts::{Area, Cards, Field, Parts, Rows, Side};

use crate::details::DetailsEvent;
use crate::lists::{Landing, LinePart, Taken};
use crate::log_view::TerminalLink;
use crate::menus::MenuEntries;
use crate::notices::Pressed;
use crate::{Action, EventCtx};

/// What somebody did with a part of a [`View`].
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The text of a field is another one now.
    Typed(String),
    /// Enter was pressed in a field.
    Entered,
    /// A button was pressed, by its id. A row has none.
    Pressed(String),
    /// Another line of a list is chosen.
    Chose(Option<usize>),
    /// A line was taken, with a press or with Enter.
    Took(usize, Taken),
    /// The arrow or the point of a line was pressed, or its head.
    Switched(usize),
    /// An icon of a line, counted from the left, or the badge of a card.
    Tool(usize, usize),
    /// The button at the end of a line, see [`Rows::offer`].
    Offered(usize),
    /// A text below the chosen line that leads somewhere, counted from the first text there. A button there is
    /// [`Self::Pressed`].
    Linked(usize),
    /// The pointer is on another card, or on none.
    Pointed(Option<usize>),
    /// A slider has another value, from 0 to 1.
    Slid(f32),
    /// A file or an address in a log was pressed.
    Leads(TerminalLink),
    /// Somebody types over a line, and this is the text so far. [`Rows::wrong`] says what is wrong with it.
    Writing(String),
    /// Something else was typed over a line.
    Wrote(usize, String),
    /// Something on a page of details.
    Details(DetailsEvent),
    /// Nobody types over a line any more, and it stays as it was.
    GaveUp,
    /// Up was pressed at the beginning of a text of several lines, or Down at its end, where the model brings back older texts with
    /// that. After Up the caret goes to the beginning of the text that is there then, so that the same key goes on.
    Left { is_up: bool },
    /// A line goes with the pointer from here on, see [`ViewModel::carries`]. What the press before did wasn't meant, and the model
    /// takes it back.
    Lifted(usize),
    /// What was dragged was let go over a line, or below the last one, and lands where the model said. With `copies` it stays where
    /// it was, too. The keys that were held say more for a list that asks for it.
    Dropped { over: Option<usize>, lands: Landing, copies: bool, keys: Modifiers },
    /// It was let go outside of the view, at this point. Whoever has the view knows what is there, see [`View::held`].
    DroppedOutside(Vec2, Modifiers),
    /// A choice of a notice was pressed, or it was closed. A press elsewhere closes one that asks.
    Answered(Pressed),
    /// What a widget says that the model brought.
    Own(Action),
    /// A press on what lies below something that is [`over`](Parts::over) it. The press goes on to where it was.
    Beside,
}

/// What has the keyboard in a [`View`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Field(&'static str),
    /// A text of several lines.
    Area(&'static str),
    Row(&'static str),
    /// The buttons of a part, also those beside a field.
    Bar(&'static str),
    List(&'static str),
    Notice(&'static str),
    Own(&'static str),
}

/// What a [`ViewModel`] wants of the view around it, which does it with its next update.
#[derive(Debug, Default)]
pub struct Asks(Vec<Ask>);

#[derive(Debug)]
enum Ask {
    Keyboard(&'static str),
    Within(&'static str, String),
    Reveal(&'static str),
    RevealAround(&'static str),
    Top(&'static str),
    Scroll(&'static str, f32),
    Write(&'static str, usize, LinePart, String, String),
    Menu(&'static str, usize),
}

impl Asks {
    /// Gives a part the keyboard, a field with all of its text chosen.
    pub fn keyboard(&mut self, part: &'static str) {
        self.0.push(Ask::Keyboard(part));
    }

    /// Gives it to one control of a page of details, by the id of its row or button.
    pub fn keyboard_in(&mut self, details: &'static str, id: impl Into<String>) {
        self.0.push(Ask::Within(details, id.into()));
    }

    /// Brings the chosen line of a list into view.
    pub fn reveal(&mut self, list: &'static str) {
        self.0.push(Ask::Reveal(list));
    }

    /// The same with what is around it, in the middle of the list if it was out of sight.
    pub fn reveal_around(&mut self, list: &'static str) {
        self.0.push(Ask::RevealAround(list));
    }

    /// Scrolls a list to its beginning, for one with other lines than before.
    pub fn top(&mut self, list: &'static str) {
        self.0.push(Ask::Top(list));
    }

    /// Lets so many lines of a list go past, upwards with a negative number, while another part keeps the keyboard.
    pub fn scroll(&mut self, list: &'static str, lines: f32) {
        self.0.push(Ask::Scroll(list, lines));
    }

    /// Lets somebody type over a line, which begins with `text`. `hint` is there while nothing is.
    pub fn write(
        &mut self,
        list: &'static str,
        at: usize,
        part: LinePart,
        text: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.0
            .push(Ask::Write(list, at, part, text.into(), hint.into()));
    }

    fn writes_in(&self, list: &str) -> bool {
        let is_it = |ask: &Ask| matches!(ask, Ask::Write(name, ..) if *name == list);
        self.0.iter().any(is_it)
    }

    /// Opens the menu of a button or of a line below it, for one that has several things to choose from. They are counted from 0.
    /// What is in it says [`ViewModel::menu`].
    pub fn menu(&mut self, part: &'static str, at: usize) {
        self.0.push(Ask::Menu(part, at));
    }
}

/// What a [`View`] shows and does.
pub trait ViewModel: 'static {
    /// What the entries of its menus stand for, `()` for one without a menu.
    type Pick: Clone + 'static;

    /// Names the parts from top to bottom. It is asked again after everything that was heard, and after everything that
    /// somebody changed in the model from outside, so it only passes on what is there already.
    fn build(&self, parts: &mut Parts);

    fn heard(&mut self, part: &'static str, said: Said, ctx: &mut EventCtx);

    /// What it wants of the view.
    fn asks(&mut self) -> &mut Asks;

    /// A key that was pressed, before the part with the keyboard has it. True when it did something.
    fn key(&mut self, _spot: Spot, _key: Key, _mods: Modifiers, _ctx: &mut EventCtx) -> bool {
        false
    }

    /// It has this size from now on, before it is drawn with it. True when there is something else to show then, such as a list less
    /// in a narrow view.
    fn sized(&mut self, _size: Vec2) -> bool {
        false
    }

    /// Another part has the keyboard now, or had it last while the keyboard is elsewhere.
    fn reached(&mut self, _spot: Spot) {}

    /// The caret of a text of several lines is in another line now, counted from 0.
    fn caret_went(&mut self, _area: &'static str, _line: usize) {}

    /// What goes into a field instead of a text that was pasted. `takes_all` says whether it comes in place of all that was in
    /// it. A field takes the first line of what it gets.
    fn pasted(&mut self, _field: &'static str, _text: &str, _takes_all: bool) -> Option<String> {
        None
    }

    /// What goes with the pointer when somebody drags a line, in a few words. `None` for a line that stays where it is.
    fn carries(&self, _list: &'static str, _line: usize) -> Option<String> {
        None
    }

    /// Where that lands when it is let go over a line, or below the last one. `None` where nothing would come of it. With `copies`
    /// the key for a copy is held.
    fn lands(&self, _list: &'static str, _over: Option<usize>, _copies: bool) -> Option<Landing> {
        None
    }

    /// The same for a list whose lines have an order, where something lands before or after a line too. It also says how far down in
    /// the line it is held, from 0 to 1.
    fn lands_at(&self, list: &'static str, over: Option<(usize, f32)>, copies: bool) -> Option<Landing> {
        self.lands(list, over.map(|(line, _)| line), copies)
    }

    /// What a right click offers on a part, on a line of a list or on a button, both by their number. The key for menus asks for
    /// the chosen line. A field has a menu of its own.
    fn menu(&self, _part: &'static str, _at: Option<usize>) -> MenuEntries<Self::Pick> {
        MenuEntries::new()
    }

    /// An entry of a menu was picked.
    fn picked(&mut self, _pick: Self::Pick, _ctx: &mut EventCtx) {}

    /// What a tooltip says about a line of a list, instead of its name where that is cut.
    fn tip(&self, _list: &'static str, _line: usize) -> Option<String> {
        None
    }

    /// Time went by. True when there is something else to show.
    fn passed(&mut self, _ctx: &mut EventCtx, _dt: f32) -> bool {
        false
    }

    /// Somebody pressed beside it, which a view that stands over the rest is told. True when that is for nothing else then.
    fn pressed_beside(&mut self, _ctx: &mut EventCtx) -> bool {
        false
    }
}
