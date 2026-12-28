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
mod host;
mod parts;
mod places;

use horizon_input::{Key, Modifiers};

pub use host::View;
pub use parts::{Field, Parts, Rows};

use crate::details::DetailsEvent;
use crate::lists::{LinePart, Taken};
use crate::menus::MenuEntries;
use crate::{Action, EventCtx};

/// What somebody did with a part of a [`View`].
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The text of a field is another one now.
    Typed(String),
    /// Enter was pressed in a field.
    Entered,
    /// A button was pressed, by its id.
    Pressed(String),
    /// Another line of a list is chosen.
    Chose(Option<usize>),
    /// A line was taken, with a press or with Enter.
    Took(usize, Taken),
    /// The arrow or the point of a line was pressed, or its head.
    Switched(usize),
    /// An icon of a line, counted from the left.
    Tool(usize, usize),
    /// Something else was typed over a line.
    Wrote(usize, String),
    /// Something on a page of details.
    Details(DetailsEvent),
    /// What a widget says that the model brought.
    Own(Action),
}

/// What has the keyboard in a [`View`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Field(&'static str),
    /// The buttons of a part, also those beside a field.
    Bar(&'static str),
    List(&'static str),
    Own(&'static str),
}

/// What a [`ViewModel`] wants of the view around it, which does it with its next update.
#[derive(Debug, Default)]
pub struct Asks(Vec<Ask>);

#[derive(Debug)]
enum Ask {
    Keyboard(&'static str),
    Reveal(&'static str),
    Top(&'static str),
    Write(&'static str, usize, LinePart, String, String),
    Menu(&'static str, usize),
}

impl Asks {
    /// Gives a part the keyboard, a field with all of its text chosen.
    pub fn keyboard(&mut self, part: &'static str) {
        self.0.push(Ask::Keyboard(part));
    }

    /// Brings the chosen line of a list into view.
    pub fn reveal(&mut self, list: &'static str) {
        self.0.push(Ask::Reveal(list));
    }

    /// Scrolls a list to its beginning, for one with other lines than before.
    pub fn top(&mut self, list: &'static str) {
        self.0.push(Ask::Top(list));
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

    /// Opens the menu of a button below it, for one that has several things to choose from. The buttons of a part are counted from
    /// 0. What is in it says [`ViewModel::menu`].
    pub fn menu(&mut self, part: &'static str, button: usize) {
        self.0.push(Ask::Menu(part, button));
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

    /// Another part has the keyboard now, or had it last while the keyboard is elsewhere.
    fn reached(&mut self, _spot: Spot) {}

    /// What goes into a field instead of a text that was pasted. `takes_all` says whether it comes in place of all that was in
    /// it. A field takes the first line of what it gets.
    fn pasted(&mut self, _field: &'static str, _text: &str, _takes_all: bool) -> Option<String> {
        None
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
}
