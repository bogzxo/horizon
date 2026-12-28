//! What a view is made of.

use std::rc::Rc;

use horizon_graphics::Font;

use crate::Widget;
use crate::controls::{TextBox, Tool, Toolbar};
use crate::details::{Details, Page};
use crate::lists::{LineList, LineSource};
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
    /// It is for searching, with an icon that says so and a cross that ends it.
    pub finds: bool,
    /// What is in it can't be used.
    pub is_wrong: bool,
    /// The buttons behind it.
    pub tools: Vec<Tool>,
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

/// The lines of a list.
pub struct Rows {
    pub(super) source: Rc<dyn LineSource>,
    pub(super) chosen: Option<usize>,
    pub(super) empty: String,
    pub(super) is_apart: bool,
    pub(super) is_ruled: bool,
}

impl Rows {
    pub fn new(source: Rc<dyn LineSource>) -> Self {
        Self {
            source,
            chosen: None,
            empty: String::new(),
            is_apart: false,
            is_ruled: false,
        }
    }

    #[must_use]
    pub const fn chosen(mut self, at: Option<usize>) -> Self {
        self.chosen = at;
        self
    }

    /// What it says without a line.
    #[must_use]
    pub fn empty(mut self, says: impl Into<String>) -> Self {
        self.empty = says.into();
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

/// A widget in a part.
pub(super) enum Hosted {
    Field(Box<TextBox>, Recall),
    Bar(Toolbar),
    List(Box<LineList>),
    Details(Box<Details>),
    Own(Box<dyn Widget>),
}

impl Hosted {
    pub(super) fn widget(&self) -> &dyn Widget {
        match self {
            Self::Field(field, _) => &**field,
            Self::Bar(bar) => bar,
            Self::List(list) => &**list,
            Self::Details(details) => &**details,
            Self::Own(own) => &**own,
        }
    }

    pub(super) fn widget_mut(&mut self) -> &mut dyn Widget {
        match self {
            Self::Field(field, _) => &mut **field,
            Self::Bar(bar) => bar,
            Self::List(list) => &mut **list,
            Self::Details(details) => &mut **details,
            Self::Own(own) => &mut **own,
        }
    }

    pub(super) const fn spot(&self, part: &'static str) -> Spot {
        match self {
            Self::Field(..) => Spot::Field(part),
            Self::Bar(_) => Spot::Bar(part),
            Self::List(_) => Spot::List(part),
            Self::Details(_) | Self::Own(_) => Spot::Own(part),
        }
    }
}

/// What a part is, with what it says beside its widgets.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Head(String),
    Field {
        label: String,
        is_code: bool,
        recalls: Option<Recalled>,
    },
    Tools,
    Words(String, Tone),
    Card(String),
    List,
    Details,
    /// What comes after it stands at the right, and what is before it has at most so much of the width.
    Beside(f32),
    /// Quiet words at the bottom over the whole width, with a line above them.
    Foot(String),
    /// A thin line.
    Rule,
    /// As high as it says, or with the room that is left.
    Own(Option<f32>),
}

pub(super) struct Part {
    pub(super) name: &'static str,
    pub(super) kind: Kind,
    /// At most two, the main one and its buttons.
    pub(super) hosted: Vec<Hosted>,
}

/// Where a [`ViewModel`](super::ViewModel) puts its parts, from top to bottom.
pub struct Parts<'a> {
    /// What was there before, for what a part keeps.
    pub(super) old: Vec<Part>,
    pub(super) new: Vec<Part>,
    pub(super) theme: Option<&'a Theme>,
    pub(super) code: &'a Font,
    pub(super) goes_round: bool,
    pub(super) has_ground: bool,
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
        let same = |part: &Part| {
            part.name == name && std::mem::discriminant(&part.kind) == std::mem::discriminant(&kind)
        };
        let hosted = match self.old.iter().position(same) {
            Some(at) => self.old.swap_remove(at).hosted,
            None => {
                let mut hosted = make();
                if let Some(theme) = self.theme {
                    hosted
                        .iter_mut()
                        .for_each(|hosted| hosted.widget_mut().theme_changed(theme));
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
        let part = self.put(name, Kind::Head(title.into()), || {
            vec![Hosted::Bar(Toolbar::default())]
        });
        Self::bar(part, tools);
    }

    /// A field to type in. [`Said::Typed`](super::Said::Typed) has each other text of it.
    pub fn field(&mut self, name: &'static str, of: Field) {
        let kind = Kind::Field {
            label: of.label.to_owned(),
            is_code: of.is_code,
            recalls: of.recalls,
        };
        let part = self.put(name, kind, || {
            let mut field = if of.finds {
                TextBox::search(of.hint)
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

    /// Buttons, and quiet words between them, which go on in another row where there is no room.
    pub fn tools(&mut self, name: &'static str, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Tools, || vec![Hosted::Bar(Toolbar::default())]);
        Self::bar(part, tools);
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

    /// A thin line over the whole width, between what is above it and what is below.
    pub fn rule(&mut self, name: &'static str) {
        self.put(name, Kind::Rule, Vec::new);
    }

    /// A list, which has the room that is left. Several share it.
    pub fn list(&mut self, name: &'static str, rows: Rows) {
        let code = self.code.clone();
        let part = self.put(name, Kind::List, || {
            let mut list = LineList::new("");
            list.set_code_font(code);
            vec![Hosted::List(Box::new(list))]
        });
        if let Some(Hosted::List(list)) = part.hosted.first_mut() {
            list.set_heads(rows.is_apart, rows.is_ruled);
            list.set_source(rows.source);
            list.set_empty(rows.empty);
            if list.chosen() != rows.chosen {
                list.mark(rows.chosen);
            }
        }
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

    /// The bottom of a window, over its whole width: quiet words and the buttons that are for all of it. It is the last part.
    pub fn foot(&mut self, name: &'static str, says: impl Into<String>, tools: Vec<Tool>) {
        let part = self.put(name, Kind::Foot(says.into()), || {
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
        if let Some(Hosted::Own(own)) = part.hosted.first_mut() {
            let own: &mut dyn std::any::Any = &mut **own;
            if let Some(own) = own.downcast_mut::<W>() {
                change(own);
            }
        }
    }

    /// It has no ground of its own and stands on what is behind it, such as in a panel that has other pages too.
    pub const fn without_ground(&mut self) {
        self.has_ground = false;
    }

    /// Tab goes round the fields while one of them has the keyboard, and to the buttons after the list.
    pub const fn tab_goes_round_the_fields(&mut self) {
        self.goes_round = true;
    }
}
