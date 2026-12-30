//! What a view is made of.

use std::rc::Rc;

use horizon_graphics::Font;

use crate::Widget;
use crate::controls::{RowButton, RowFace, ShareBar, Slider, TextArea, TextBox, Tool, Toolbar};
use crate::details::{Details, Page};
use crate::lists::{CardGrid, CardSource, Landing, LineBelow, LineColumn, LineList, LineSource};
use crate::notices::NoticeCard;
use crate::recalled::{Recall, Recalled};
use crate::theme::{Theme, Tone};
use crate::view::Spot;

/// The longest text that a field takes.
const LONGEST: usize = 1 << 20;

/// A field to type in, with what stands beside it.
#[derive(Clone, Debug, Default)]
pub struct Field<'a> {
    /// What is in it. The model has the text, the field shows it.
    pub text: &'a str,
    /// What it says while nothing is in it.
    pub hint: &'a str,
    /// Before it, in a column with the labels of the other fields.
    pub label: &'a str,
    /// In the font of code.
    pub is_code: bool,
    /// What is in it can't be used.
    pub is_wrong: bool,
    /// One to search in, with a sign before it and a cross that empties it.
    pub is_search: bool,
    /// The buttons behind it.
    pub tools: Vec<Tool>,
    /// How wide it is at least. Where its buttons leave less, they stand in a line of their own below it.
    pub least: f32,
    /// What the arrow keys up and down bring back.
    pub recalls: Option<Recalled>,
}

impl<'a> Field<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

/// A text of several lines, in a field that grows with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Area<'a> {
    pub text: &'a str,
    /// Whose text it is, such as a path. With another one the field begins anew, and what is changed otherwise can be undone.
    pub of: &'a str,
    /// What it says while nothing is in it.
    pub hint: &'a str,
    /// In the font of code.
    pub is_code: bool,
    pub is_read_only: bool,
    /// [`Said::Left`](super::Said::Left) is wanted, for older texts.
    pub recalls: bool,
}

/// The lines of a list.
pub struct Rows {
    pub(super) source: Rc<dyn LineSource>,
    pub(super) chosen: Option<usize>,
    pub(super) below: Option<LineBelow>,
    pub(super) empty: String,
    pub(super) is_apart: bool,
    pub(super) is_ruled: bool,
    pub(super) is_several: bool,
    pub(super) landing: Option<Landing>,
    pub(super) wrong: Option<String>,
    pub(super) offers: Option<&'static str>,
    pub(super) columns: (&'static str, Vec<LineColumn>),
    pub(super) is_compact: bool,
    pub(super) at_most: Option<usize>,
}

impl Rows {
    pub fn new(source: Rc<dyn LineSource>) -> Self {
        Self {
            source,
            chosen: None,
            below: None,
            empty: String::new(),
            is_apart: false,
            is_ruled: false,
            is_several: false,
            landing: None,
            wrong: None,
            offers: None,
            columns: ("", Vec::new()),
            is_compact: false,
            at_most: None,
        }
    }

    /// Reserve only enough height for this many rows. The remaining rows can be scrolled into view.
    #[must_use]
    pub const fn at_most(mut self, count: usize) -> Self {
        self.at_most = Some(count);
        self
    }

    /// Columns after the names with what [`ListLine::cells`](crate::lists::ListLine::cells) has for them. `names` is the title of the
    /// names, and each of the others has a title and its share of the width.
    #[must_use]
    pub fn columns(mut self, names: &'static str, columns: &[(&str, f32)]) -> Self {
        self.columns = (names, columns.iter().map(|(title, share)| LineColumn::new(*title, *share)).collect());
        self
    }

    #[must_use]
    pub const fn chosen(mut self, at: Option<usize>) -> Self {
        self.chosen = at;
        self
    }

    /// Takes the height of its own rows before the remaining space is shared.
    #[must_use]
    pub const fn compact(mut self) -> Self {
        self.is_compact = true;
        self
    }

    /// What stands below the chosen line, such as why a test failed and what can be done about it.
    #[must_use]
    pub fn below(mut self, below: Option<LineBelow>) -> Self {
        self.below = below;
        self
    }

    /// What it says without a line.
    #[must_use]
    pub fn empty(mut self, says: impl Into<String>) -> Self {
        self.empty = says.into();
        self
    }

    /// Several lines can be chosen, those with [`ListLine::is_selected`](crate::lists::ListLine::is_selected). `chosen` is where the
    /// keyboard is then. More come with [`Taken::Also`](crate::lists::Taken::Also) and [`Taken::UpTo`](crate::lists::Taken::UpTo).
    #[must_use]
    pub const fn several(mut self) -> Self {
        self.is_several = true;
        self
    }

    /// Where something from elsewhere would land, such as files that another program holds over the window.
    #[must_use]
    pub const fn landing(mut self, landing: Option<Landing>) -> Self {
        self.landing = landing;
        self
    }

    /// What is wrong with what somebody types over a line, see [`Said::Writing`](super::Said::Writing).
    #[must_use]
    pub fn wrong(mut self, says: Option<String>) -> Self {
        self.wrong = says;
        self
    }

    /// What can be done with the line under the pointer, as a button at its end. It should be in the menu of the line as well, for the
    /// keyboard.
    #[must_use]
    pub const fn offer(mut self, says: &'static str) -> Self {
        self.offers = Some(says);
        self
    }

    /// The heads stand apart, with a line above each, for the parts of a whole panel.
    #[must_use]
    pub const fn heads_apart(mut self) -> Self {
        self.is_apart = true;
        self.is_ruled = true;
        self
    }
}

/// Cards beside and below each other, or as the rows of a list.
pub struct Cards {
    pub(super) source: Rc<dyn CardSource>,
    pub(super) chosen: Option<usize>,
    pub(super) size: f32,
    pub(super) empty: String,
}

impl Cards {
    pub fn new(source: Rc<dyn CardSource>) -> Self {
        Self { source, chosen: None, size: crate::lists::CardLayout::USUAL, empty: String::new() }
    }

    #[must_use]
    pub const fn chosen(mut self, at: Option<usize>) -> Self {
        self.chosen = at;
        self
    }

    /// How large they are, from 0, where they are the rows of a list, to 1.
    #[must_use]
    pub const fn sized(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// What it says without a card.
    #[must_use]
    pub fn empty(mut self, says: impl Into<String>) -> Self {
        self.empty = says.into();
        self
    }
}

/// A widget in a part.
pub(super) enum Hosted {
    Field(Box<TextBox>, Recall),
    /// With the line that has the caret, as the model knows it.
    Area(Box<TextArea>, usize),
    Row(RowButton),
    Bar(Toolbar),
    List(Box<LineList>),
    Cards(Box<CardGrid>),
    Details(Box<Details>),
    Notice(Box<NoticeCard>),
    Own(Box<dyn Widget>),
}

impl Hosted {
    pub(super) fn widget(&self) -> &dyn Widget {
        match self {
            Self::Field(field, _) => &**field,
            Self::Area(area, _) => &**area,
            Self::Row(row) => row,
            Self::Bar(bar) => bar,
            Self::List(list) => &**list,
            Self::Cards(cards) => &**cards,
            Self::Details(details) => &**details,
            Self::Notice(notice) => &**notice,
            Self::Own(own) => &**own,
        }
    }

    pub(super) fn widget_mut(&mut self) -> &mut dyn Widget {
        match self {
            Self::Field(field, _) => &mut **field,
            Self::Area(area, _) => &mut **area,
            Self::Row(row) => row,
            Self::Bar(bar) => bar,
            Self::List(list) => &mut **list,
            Self::Cards(cards) => &mut **cards,
            Self::Details(details) => &mut **details,
            Self::Notice(notice) => &mut **notice,
            Self::Own(own) => &mut **own,
        }
    }

    pub(super) const fn spot(&self, part: &'static str) -> Spot {
        match self {
            Self::Field(..) => Spot::Field(part),
            Self::Area(..) => Spot::Area(part),
            Self::Row(_) => Spot::Row(part),
            Self::Bar(_) => Spot::Bar(part),
            Self::List(_) | Self::Cards(_) => Spot::List(part),
            Self::Notice(_) => Spot::Notice(part),
            Self::Details(_) | Self::Own(_) => Spot::Own(part),
        }
    }
}

/// What a part is, with what it says beside its widgets.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Head(String, Option<Tone>),
    Field {
        label: String,
        least: f32,
        is_code: bool,
        recalls: Option<Recalled>,
    },
    Area {
        is_code: bool,
        recalls: bool,
    },
    Row,
    Tools,
    /// Buttons over the whole width.
    Actions,
    /// Buttons with a ground of their own.
    Buttons,
    Words(String, Tone),
    /// With the most lines that it has.
    Message(String, usize),
    Card(String),
    List { is_compact: bool },
    ShortList(usize),
    Cards,
    Details,
    /// What comes after it stands in the line of what is before it. It has the width that it takes by itself, or one between
    /// these two.
    Along(Option<[f32; 2]>),
    /// A slider, with what it is for.
    Slider(String),
    /// What comes after it stands at the right, and what is before it has at most so much of the width.
    Beside(f32),
    /// What was before it is a bar over the whole width.
    Below,
    /// What comes after it stands at the right of the rest, and has at most so much of the width.
    Aside(f32),
    /// What comes after it lies over the rest at one of its sides, as wide as this.
    Over {
        side: Side,
        wide: f32,
    },
    /// Words at the bottom over the whole width, with a line above them. A low one is that of a view and not of a window.
    Foot {
        says: String,
        tone: Tone,
        is_low: bool,
    },
    /// A thin line.
    Rule,
    Notice {
        serial: u64,
        asks: bool,
    },
    Shares,
    /// As high as it says, or with the room that is left.
    Own(Option<f32>),
}

impl Kind {
    /// Whether a part of this kind goes on with the widgets of one that was `before`.
    fn goes_on(&self, before: &Self) -> bool {
        match (self, before) {
            (Self::Notice { serial, .. }, Self::Notice { serial: before, .. }) => serial == before,
            _ => std::mem::discriminant(self) == std::mem::discriminant(before),
        }
    }
}

/// Where something opens over the rest of a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

pub(super) struct Part {
    pub(super) name: &'static str,
    pub(super) kind: Kind,
    /// At most two, the main one and its buttons.
    pub(super) hosted: Vec<Hosted>,
}

/// What a view stands on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Ground {
    #[default]
    Panel,
    /// What is behind it.
    Behind,
    /// The ground of what opens over the rest.
    Popup,
    /// A plate over a scene or a picture, as large as [`View::plate_size`](super::View::plate_size) says.
    Plate,
}

/// Where a [`ViewModel`](super::ViewModel) puts its parts, from top to bottom.
pub struct Parts<'a> {
    /// What was there before, for what a part keeps.
    pub(super) old: Vec<Part>,
    pub(super) new: Vec<Part>,
    pub(super) theme: Option<&'a Theme>,
    /// See [`Widget::scale_changed`].
    pub(super) scale: Option<(f32, f32)>,
    pub(super) code: &'a Font,
    pub(super) goes_round: bool,
    pub(super) ground: Ground,
}

impl Parts<'_> {
    /// Takes the widgets that the part had before, or makes new ones.
    fn put(
        &mut self,
        name: &'static str,
        kind: Kind,
        make: impl FnOnce() -> Vec<Hosted>,
    ) -> &mut Part {
        debug_assert!(
            self.new.iter().all(|part| part.name != name),
            "two parts are called {name}"
        );
        let same = |part: &Part| part.name == name && kind.goes_on(&part.kind);
        let hosted = match self.old.iter().position(same) {
            Some(at) => self.old.swap_remove(at).hosted,
            None => {
                let mut hosted = make();
                for widget in hosted.iter_mut().map(Hosted::widget_mut) {
                    if let Some(theme) = self.theme {
                        widget.theme_changed(theme);
                    }
                    if let Some((ui, display)) = self.scale {
                        widget.scale_changed(ui, display);
                    }
                }
                hosted
            }
        };
        self.new.push(Part { name, kind, hosted });
        let last = self.new.len() - 1;
        &mut self.new[last]
    }

    fn bar(part: &mut Part, tools: Vec<Tool>) {
        for hosted in &mut part.hosted {
            if let Hosted::Bar(bar) = hosted {
                bar.set_tools(tools);
                return;
            }
        }
    }

    /// The title of the view, with buttons at the right.
    pub fn head(&mut self, name: &'static str, title: impl Into<String>, tools: Vec<Tool>) {
        self.head_in(name, title, None, tools);
    }

    /// The same with a title that says how something is, such as a program that stands still, and has the ink of that.
    pub fn head_in(
        &mut self,
        name: &'static str,
        title: impl Into<String>,
        tone: Option<Tone>,
        tools: Vec<Tool>,
    ) {
        let part = self.put(name, Kind::Head(title.into(), tone), || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// A field to type in. [`Said::Typed`](super::Said::Typed) has each other text of it.
    pub fn field(&mut self, name: &'static str, of: Field) {
        let kind = Kind::Field {
            label: of.label.to_owned(),
            least: of.least,
            is_code: of.is_code,
            recalls: of.recalls,
        };
        let part = self.put(name, kind, || {
            let mut field = if of.is_search {
                TextBox::search("")
            } else {
                TextBox::new("")
            };
            field.set_max_length(LONGEST);
            vec![
                Hosted::Field(Box::new(field), Recall::default()),
                Hosted::Bar(Toolbar::default()),
            ]
        });
        if let Some(Hosted::Field(field, _)) = part.hosted.first_mut() {
            if field.text() != of.text {
                field.set_text(of.text);
                field.select(usize::MAX, usize::MAX);
            }
            if field.placeholder != of.hint {
                field.set_placeholder(of.hint);
            }
            field.set_wrong(of.is_wrong);
        }
        Self::bar(part, of.tools);
    }

    /// A text of several lines. [`Said::Typed`](super::Said::Typed) has each other text of it.
    pub fn area(&mut self, name: &'static str, of: Area) {
        let kind = Kind::Area {
            is_code: of.is_code,
            recalls: of.recalls,
        };
        let code = self.code.clone();
        let part = self.put(name, kind, || {
            let mut area = TextArea::default();
            if of.is_code {
                area.set_font(code);
            }
            vec![Hosted::Area(Box::new(area), 0)]
        });
        if let Some(Hosted::Area(area, _)) = part.hosted.first_mut() {
            area.show(of.text, of.of);
            area.set_read_only(of.is_read_only);
            if area.hint != of.hint {
                of.hint.clone_into(&mut area.hint);
            }
        }
    }

    /// One thing over the whole width with what is said of it, such as the branch of a repository. A press on one that is live is
    /// [`Said::Pressed`](super::Said::Pressed).
    pub fn row(&mut self, name: &'static str, face: RowFace) {
        let part = self.put(name, Kind::Row, || vec![Hosted::Row(RowButton::default())]);
        if let Some(Hosted::Row(row)) = part.hosted.first_mut() {
            row.set_face(face);
        }
    }

    /// The main button of the view and what belongs to it, over the whole width. The first one has the room that the others leave.
    pub fn actions(&mut self, name: &'static str, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Actions, || {
            vec![Hosted::Bar(Toolbar::default().filling())]
        });
        Self::bar(part, tools);
    }

    /// Buttons, and quiet words between them, which go on in another row where there is no room.
    pub fn tools(&mut self, name: &'static str, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Tools, || vec![Hosted::Bar(Toolbar::default())]);
        Self::bar(part, tools);
    }

    /// Buttons that each have a ground, which go on in another row where there is no room.
    pub fn buttons(&mut self, name: &'static str, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Buttons, || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// What somebody has to read, such as the error that a program stopped at, as large and as dark as the names in a list. Of
    /// one with more than `most` lines the tooltip has all.
    pub fn message(&mut self, name: &'static str, says: impl Into<String>, most: usize) {
        self.put(name, Kind::Message(says.into(), most.max(1)), Vec::new);
    }

    /// Words over the whole width, in as many lines as they need. The usual tone is quiet.
    pub fn words(&mut self, name: &'static str, says: impl Into<String>, tone: Tone) {
        self.words_with(name, says, tone, Vec::new());
    }

    /// The same with buttons behind them, for what can be done about it. The words go on in another line before these.
    pub fn words_with(
        &mut self,
        name: &'static str,
        says: impl Into<String>,
        tone: Tone,
        tools: Vec<Tool>,
    ) {
        let part = self.put(name, Kind::Words(says.into(), tone), || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// Words on a ground of their own with buttons below them, for a question.
    pub fn card(&mut self, name: &'static str, says: impl Into<String>, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Card(says.into()), || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// A card for what went wrong or has to be answered, below a list. It stays as it is until `serial` is another one. One that
    /// `asks` has the keyboard at once and keeps it, and a press elsewhere closes it. [`Said::Answered`](super::Said::Answered)
    /// has what was pressed on it.
    pub fn notice(
        &mut self,
        name: &'static str,
        serial: u64,
        asks: bool,
        make: impl FnOnce() -> NoticeCard,
    ) {
        self.put(name, Kind::Notice { serial, asks }, || {
            vec![Hosted::Notice(Box::new(make()))]
        });
    }

    /// A thin line over the whole width, between what is above it and what is below.
    pub fn rule(&mut self, name: &'static str) {
        self.put(name, Kind::Rule, Vec::new);
    }

    /// What a whole is made of, such as how many tests passed and how many failed.
    pub fn shares(&mut self, name: &'static str, bar: ShareBar) {
        let part = self.put(name, Kind::Shares, || {
            vec![Hosted::Own(Box::new(ShareBar::default()))]
        });
        Self::change(part, |shown: &mut ShareBar| *shown = bar);
    }

    /// A list, which has the room that is left. Several share it.
    pub fn list(&mut self, name: &'static str, rows: Rows) {
        let code = self.code.clone();
        let kind = rows.at_most.map_or(Kind::List { is_compact: rows.is_compact }, Kind::ShortList);
        let part = self.put(name, kind, || {
            let mut list = LineList::new("");
            list.set_code_font(code);
            vec![Hosted::List(Box::new(list))]
        });
        if let Some(Hosted::List(list)) = part.hosted.first_mut() {
            list.set_heads(rows.is_apart, rows.is_ruled);
            list.set_offer(rows.offers);
            list.set_empty(rows.empty);
            list.set_several(rows.is_several);
            list.set_landing(rows.landing);
            list.set_columns(rows.columns.0, &rows.columns.1);
            list.show(rows.source, rows.chosen, rows.below);
            list.set_wrong(rows.wrong);
        }
    }

    /// Cards, which have the room that is left. [`Said::Chose`](super::Said::Chose) has another one that is chosen,
    /// [`Said::Took`](super::Said::Took) one that was pressed twice or taken with Enter, and [`Said::Tool`](super::Said::Tool)
    /// one whose badge was pressed. [`Said::Pointed`](super::Said::Pointed) says which one the pointer is on.
    pub fn cards(&mut self, name: &'static str, cards: Cards) {
        let part = self.put(name, Kind::Cards, || {
            vec![Hosted::Cards(Box::new(CardGrid::new("")))]
        });
        if let Some(Hosted::Cards(grid)) = part.hosted.first_mut() {
            grid.show(cards.source, cards.chosen, cards.size, cards.empty);
        }
    }

    /// A value from 0 to 1, for a bar. `tip` is what it is for, and [`Said::Slid`](super::Said::Slid) has each other value.
    pub fn slider(&mut self, name: &'static str, value: f32, tip: impl Into<String>) {
        let part = self.put(name, Kind::Slider(tip.into()), || {
            vec![Hosted::Own(Box::new(Slider::new(0.0, 1.0, value)))]
        });
        Self::change(part, |slider: &mut Slider| slider.value = value.clamp(0.0, 1.0));
    }

    /// The part after this one stands at the right of the one before it, in the same line, as wide as its buttons are.
    /// The first part of a line is at its left end, and the others are at its right end.
    pub fn along(&mut self) {
        self.new.push(Part { name: "", kind: Kind::Along(None), hosted: Vec::new() });
    }

    /// The same for a part without a width of its own, such as a field, which has at least `least` and at most `most`. The last one
    /// of a line is the first to get more than the least.
    pub fn along_in(&mut self, least: f32, most: f32) {
        self.new.push(Part { name: "", kind: Kind::Along(Some([least, most])), hosted: Vec::new() });
    }

    /// What there is to know about one thing, which has the room that is left and scrolls. [`Said::Details`](super::Said::Details)
    /// has what somebody wants of it.
    pub fn details(&mut self, name: &'static str, page: Page) {
        let code = self.code.clone();
        let part = self.put(name, Kind::Details, || {
            let mut details = Details::new();
            details.set_code_font(&code);
            vec![Hosted::Details(Box::new(details))]
        });
        if let Some(Hosted::Details(details)) = part.hosted.first_mut() {
            details.show(page);
        }
    }

    /// The parts after this one stand beside those before it, with a line between them. What is at the left has `wide`, or less
    /// where that would be too much of the view.
    pub fn beside(&mut self, wide: f32) {
        self.put("beside", Kind::Beside(wide), Vec::new);
    }

    /// The parts before this one are a bar over the whole width, with a line below it, and the columns begin there.
    pub fn below(&mut self) {
        self.put("below", Kind::Below, Vec::new);
    }

    /// The parts after this one stand at the right of those before it, with a line between them. They have `wide`, or less where
    /// that would be too much of the view.
    pub fn aside(&mut self, wide: f32) {
        self.put("aside", Kind::Aside(wide), Vec::new);
    }

    /// The parts after this one lie over the rest at one side, for a list that somebody asked for where the view has no room for
    /// it. It says [`Said::Beside`](super::Said::Beside) after a press on what is below it. The foot can come after it.
    pub fn over(&mut self, name: &'static str, side: Side, wide: f32) {
        self.put(name, Kind::Over { side, wide }, Vec::new);
    }

    /// The bottom of a window, over its whole width: quiet words and the buttons that are for all of it. It is the last part.
    pub fn foot(&mut self, name: &'static str, says: impl Into<String>, tools: Vec<Tool>) {
        self.bottom(name, says.into(), Tone::Neutral, false, tools);
    }

    /// The line at the bottom of a view that says how it stands with what is shown, with what can be done about it. It is the last
    /// part. With a tone other than the neutral one it has the sign of that before it.
    pub fn status(&mut self, name: &'static str, says: impl Into<String>, tone: Tone, tools: Vec<Tool>) {
        self.bottom(name, says.into(), tone, true, tools);
    }

    fn bottom(&mut self, name: &'static str, says: String, tone: Tone, is_low: bool, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Foot { says, tone, is_low }, || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// A widget of the model's own, such as a graph. `high` is how much room it has, without one it is what is left.
    pub fn own<W: Widget>(
        &mut self,
        name: &'static str,
        high: Option<f32>,
        make: impl FnOnce() -> W,
        change: impl FnOnce(&mut W),
    ) {
        let part = self.put(name, Kind::Own(high), || {
            vec![Hosted::Own(Box::new(make()))]
        });
        Self::change(part, change);
    }

    fn change<W: Widget>(part: &mut Part, change: impl FnOnce(&mut W)) {
        if let Some(Hosted::Own(own)) = part.hosted.first_mut() {
            let own: &mut dyn std::any::Any = &mut **own;
            if let Some(own) = own.downcast_mut::<W>() {
                change(own);
            }
        }
    }

    /// It has no ground of its own and stands on what is behind it, such as in a panel that has other pages too.
    pub const fn without_ground(&mut self) {
        self.ground = Ground::Behind;
    }

    /// It opens over the rest, as a dialog does.
    pub const fn stands_over_the_rest(&mut self) {
        self.ground = Ground::Popup;
    }

    /// It is a row of buttons on a plate over a scene or a picture. [`View::plate_size`](super::View::plate_size) says how large it is.
    pub const fn on_a_plate(&mut self) {
        self.ground = Ground::Plate;
    }

    /// Tab goes round the fields while one of them has the keyboard, and to the buttons after the list.
    pub const fn tab_goes_round_the_fields(&mut self) {
        self.goes_round = true;
    }
}
