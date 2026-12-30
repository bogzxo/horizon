//! The widget around a model: it gives the parts what happens and tells the model what came of it.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::carry::Carry;
use super::parts::{Ground, Hosted, Kind, Part, Parts};
use super::places::{Place, layer_at};
use super::{Ask, Said, Spot, ViewModel};
use crate::accessibility::AccessNode;
use crate::costs;
use crate::details::Details;
use crate::controls::Slider;
use crate::lists::{CardGrid, LineList, Taken};
use crate::log_view::LogView;
use crate::menus::{InnerMenu, MenuAnswer};
use crate::notices::Pressed;
use crate::theme::Theme;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Widget};

/// How often a model may ask for something because of what it asked for before.
const MOST_ROUNDS: usize = 4;
/// The least room a view asks for.
const LEAST: Vec2 = Vec2::new(220.0, 160.0);

/// A [`ViewModel`] as a widget. Whatever the model can do can be done with the view, which shows what came of it with its next
/// update.
pub struct View<M: ViewModel> {
    pub(super) model: M,
    pub(super) parts: Vec<Part>,
    pub(super) laid: RefCell<Option<(Rect, Rc<Vec<Place>>)>>,
    pub(super) code: Font,
    pub(super) pointer: Option<Vec2>,
    theme: Option<Theme>,
    scale: Option<(f32, f32)>,
    goes_round: bool,
    pub(super) ground: Ground,
    has_keyboard: Option<Spot>,
    /// The one that was told so.
    told: Option<Spot>,
    /// The field that had the keyboard last, where the arrow up leads from a list.
    last_field: Option<Spot>,
    /// What was pressed and has the pointer until it is let go.
    pub(super) held: Option<Spot>,
    pub(super) menu: Option<InnerMenu<M::Pick>>,
    /// The part that the menu is about.
    pub(super) menu_of: Option<&'static str>,
    /// The line that goes with the pointer.
    pub(super) carry: Option<Carry>,
    /// The button whose menu the model wants.
    wants_menu: Option<(&'static str, usize)>,
    /// The model may be another one than the parts show.
    pub(super) is_stale: bool,
    /// Who borrowed it last, while it is counted who asks for frames.
    stale_by: Option<&'static Location<'static>>,
    /// It had the keyboard when it was last asked to do something.
    pub(super) is_active: bool,
    /// How large it was at last.
    size: Vec2,
}

impl<M: ViewModel + Default> Default for View<M> {
    fn default() -> Self {
        Self::of(M::default())
    }
}

impl<M: ViewModel + Default> View<M> {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<M: ViewModel> Deref for View<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: ViewModel> DerefMut for View<M> {
    #[track_caller]
    fn deref_mut(&mut self) -> &mut M {
        self.is_stale = true;
        if costs::is_on() {
            self.stale_by = Some(Location::caller());
        }
        &mut self.model
    }
}

impl<M: ViewModel> View<M> {
    pub fn of(model: M) -> Self {
        let mut view = Self {
            model,
            parts: Vec::new(),
            laid: RefCell::default(),
            code: Font::mono(),
            pointer: None,
            theme: None,
            scale: None,
            goes_round: false,
            ground: Ground::Panel,
            has_keyboard: None,
            told: None,
            last_field: None,
            held: None,
            menu: None,
            menu_of: None,
            carry: None,
            wants_menu: None,
            is_stale: true,
            stale_by: None,
            is_active: false,
            size: Vec2::ZERO,
        };
        view.settle();
        view
    }

    /// The font of code, in fields and in lists.
    pub fn set_code_font(&mut self, font: &Font) {
        self.code = font.clone();
        for part in &mut self.parts {
            for hosted in &mut part.hosted {
                match (hosted, &part.kind) {
                    (Hosted::List(list), _) => list.set_code_font(font.clone()),
                    (Hosted::Details(details), _) => details.set_code_font(font),
                    (Hosted::Area(area, _), Kind::Area { is_code: true, .. }) => {
                        area.set_font(font.clone());
                    }
                    _ => {}
                }
            }
        }
        self.laid.take();
    }

    /// A list by its name, for what the model doesn't know, such as where a line is.
    pub fn list(&self, name: &str) -> Option<&LineList> {
        let part = self.parts.iter().find(|part| part.name == name)?;
        part.hosted.iter().find_map(|hosted| match hosted {
            Hosted::List(list) => Some(&**list),
            _ => None,
        })
    }

    /// The cards of a part, for what the model doesn't know, such as where one is.
    pub fn cards(&self, name: &str) -> Option<&CardGrid> {
        let part = self.parts.iter().find(|part| part.name == name)?;
        part.hosted.iter().find_map(|hosted| match hosted {
            Hosted::Cards(cards) => Some(&**cards),
            _ => None,
        })
    }

    /// A page of details by the name of its part.
    pub fn details(&self, name: &str) -> Option<&Details> {
        let part = self.parts.iter().find(|part| part.name == name)?;
        part.hosted.iter().find_map(|hosted| match hosted {
            Hosted::Details(details) => Some(&**details),
            _ => None,
        })
    }

    /// A notice by its name, for a test or for who describes the view.
    pub fn notice(&self, name: &'static str) -> Option<&crate::notices::NoticeCard> {
        match self.hosted(Spot::Notice(name))? {
            Hosted::Notice(card) => Some(&**card),
            _ => None,
        }
    }

    /// The model's own widget of a part, for a test or for who describes the view.
    pub fn own<W: Widget>(&self, name: &'static str) -> Option<&W> {
        match self.hosted(Spot::Own(name))? {
            Hosted::Own(own) => {
                let own: &dyn std::any::Any = &**own;
                own.downcast_ref()
            }
            _ => None,
        }
    }

    /// What a row says, by its name.
    pub fn row(&self, name: &'static str) -> Option<&crate::controls::RowFace> {
        match self.hosted(Spot::Row(name))? {
            Hosted::Row(row) => Some(row.face()),
            _ => None,
        }
    }

    /// The words of a part, for a test or for who describes the view.
    pub fn says(&self, name: &str) -> &str {
        let part = self.parts.iter().find(|part| part.name == name);
        match part.map(|part| &part.kind) {
            Some(
                Kind::Words(said, _)
                | Kind::Message(said, _)
                | Kind::Card(said)
                | Kind::Head(said, _)
                | Kind::Foot { says: said, .. },
            ) => said,
            _ => "",
        }
    }

    /// The names of the buttons of a part, for a test or for who describes the view.
    pub fn buttons(&self, name: &str) -> &[crate::controls::Tool] {
        let part = self.parts.iter().find(|part| part.name == name);
        let mut hosted = part.into_iter().flat_map(|part| &part.hosted);
        hosted
            .find_map(|hosted| match hosted {
                Hosted::Bar(bar) => Some(bar.tools()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Where a button of a part is, for what a program shows beside it.
    pub fn button_place(&self, bounds: Rect, name: &'static str, at: usize) -> Option<Rect> {
        let area = self.place_of(bounds, Spot::Bar(name))?;
        match self.hosted(Spot::Bar(name))? {
            Hosted::Bar(bar) => bar.place_of(area, &Font::ui(), at),
            _ => None,
        }
    }

    /// Shows what the model has now, and does what it asked for. True when anything may look different.
    pub(super) fn settle(&mut self) -> bool {
        let mut has_changed = false;
        // What it asked for may change what it has to show.
        for _ in 0..MOST_ROUNDS {
            let is_stale = std::mem::take(&mut self.is_stale);
            if is_stale {
                self.build();
            }
            let asks = std::mem::take(&mut self.model.asks().0);
            if !is_stale && asks.is_empty() {
                break;
            }
            has_changed = true;
            for ask in asks {
                self.answer(ask);
            }
        }
        has_changed
    }

    fn build(&mut self) {
        let asked = self.asked();
        let mut parts = Parts {
            old: std::mem::take(&mut self.parts),
            new: Vec::new(),
            theme: self.theme.as_ref(),
            scale: self.scale,
            code: &self.code,
            goes_round: false,
            ground: Ground::Panel,
        };
        self.model.build(&mut parts);
        let (new, goes_round, ground) = (parts.new, parts.goes_round, parts.ground);
        (self.parts, self.goes_round, self.ground) = (new, goes_round, ground);
        self.laid.take();
        let asks = self.asked();
        if let Some((spot, _)) = asks.filter(|_| asks != asked) {
            self.reach(spot);
        } else if matches!(self.has_keyboard, Some(Spot::Notice(_)))
            && self.spot() != self.has_keyboard
        {
            // It was answered, and what it was about is mostly in the list.
            self.has_keyboard = self
                .stops()
                .into_iter()
                .find(|spot| matches!(spot, Spot::List(_)));
        }
        for part in &mut self.parts {
            let name = part.name;
            for hosted in &mut part.hosted {
                if let Hosted::Area(area, known) = hosted
                    && area.caret_line() != *known
                {
                    *known = area.caret_line();
                    self.model.caret_went(name, *known);
                    self.is_stale = true;
                }
            }
        }
    }

    /// The notice that has to be answered before anything else, and which one it is.
    fn asked(&self) -> Option<(Spot, u64)> {
        self.parts.iter().find_map(|part| match part.kind {
            Kind::Notice { serial, asks: true } => Some((Spot::Notice(part.name), serial)),
            _ => None,
        })
    }

    fn answer(&mut self, ask: Ask) {
        match ask {
            Ask::Keyboard(name) => {
                let part = self.parts.iter().find(|part| part.name == name);
                let first = part.and_then(|part| part.hosted.first());
                if let Some(spot) = first.map(|hosted| hosted.spot(name)) {
                    self.go(spot, false);
                }
            }
            Ask::Within(name, id) => {
                let spot = Spot::Own(name);
                self.reach(spot);
                if let Some(Hosted::Details(details)) = self.hosted_mut(spot) {
                    details.go_to(&id);
                }
            }
            Ask::Reveal(name) => match self.hosted_mut(Spot::List(name)) {
                Some(Hosted::List(list)) => list.reveal(),
                Some(Hosted::Cards(cards)) => cards.reveal(),
                _ => {}
            },
            Ask::RevealAround(name) => match self.hosted_mut(Spot::List(name)) {
                Some(Hosted::List(list)) => list.reveal_around(),
                Some(Hosted::Cards(cards)) => cards.reveal(),
                _ => {}
            },
            Ask::Top(name) => match self.hosted_mut(Spot::List(name)) {
                Some(Hosted::List(list)) => list.scroll_to_top(),
                Some(Hosted::Cards(cards)) => cards.scroll_to_top(),
                _ => {}
            },
            Ask::Scroll(name, lines) => {
                if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(name)) {
                    list.scroll_lines(lines);
                }
            }
            Ask::Write(name, at, part, text, hint) => {
                if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(name)) {
                    list.edit(at, part, &text, &hint);
                    self.reach(Spot::List(name));
                }
            }
            Ask::Menu(name, at) => self.wants_menu = Some((name, at)),
        }
    }

    /// Opens a menu with its corner at a point, if there is anything in it.
    fn open_menu(
        &mut self,
        ctx: &mut EventCtx,
        name: &'static str,
        at: Option<usize>,
        corner: Vec2,
    ) -> bool {
        self.menu = InnerMenu::open_at(self.model.menu(name, at), corner);
        self.menu_of = self.menu.is_some().then_some(name);
        ctx.redraw();
        self.menu.is_some()
    }

    /// Shows what came of an event or of a tick.
    fn show(&mut self, ctx: &mut EventCtx) {
        if self.settle() {
            ctx.redraw();
        }
        if let Some((name, at)) = self.wants_menu.take() {
            let button = self.button_place(ctx.bounds, name, at);
            let button = button.map(|button| Vec2::new(button.x, button.bottom()));
            if let Some(corner) = button.or_else(|| self.below_line(ctx.bounds, name, at)) {
                self.open_menu(ctx, name, Some(at), corner);
            }
        }
    }

    /// Where the menu of a line opens, if the line can be seen.
    fn below_line(&self, bounds: Rect, name: &'static str, at: usize) -> Option<Vec2> {
        let area = self.place_of(bounds, Spot::List(name))?;
        let line = match self.hosted(Spot::List(name))? {
            Hosted::Cards(cards) => cards.place(area, at)?,
            Hosted::List(list) => list.place(area, at),
            _ => return None,
        };
        let corner = Vec2::new(line.x + line.width * 0.3, line.bottom());
        area.contains(line.center()).then_some(corner)
    }

    /// Gives an open menu an event. False when the view goes on with it.
    fn menu_takes(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        let answer = menu.event(ctx, event);
        if matches!(answer, MenuAnswer::Open) {
            return true;
        }
        (self.menu, self.menu_of) = (None, None);
        ctx.redraw();
        match answer {
            MenuAnswer::Picked(pick) => {
                self.is_stale = true;
                self.model.picked(pick, ctx);
                true
            }
            MenuAnswer::Passed => false,
            MenuAnswer::Open | MenuAnswer::Closed => true,
        }
    }

    // --- Who has the keyboard ---

    pub(super) fn hosted_mut(&mut self, spot: Spot) -> Option<&mut Hosted> {
        self.parts.iter_mut().find_map(|part| {
            let name = part.name;
            part.hosted
                .iter_mut()
                .find(|hosted| hosted.spot(name) == spot)
        })
    }

    pub(super) fn hosted(&self, spot: Spot) -> Option<&Hosted> {
        self.parts.iter().find_map(|part| {
            part.hosted
                .iter()
                .find(|hosted| hosted.spot(part.name) == spot)
        })
    }

    /// Everything that can have the keyboard, in the order of Tab.
    fn stops(&self) -> Vec<Spot> {
        let all = self.parts.iter().flat_map(|part| {
            let can = part.hosted.iter().filter(|hosted| match hosted {
                Hosted::List(list) => list.count() > 0,
                Hosted::Cards(cards) => cards.count() > 0,
                hosted => hosted.widget().focusable(),
            });
            can.map(|hosted| hosted.spot(part.name))
        });
        let mut all: Vec<Spot> = all.collect();
        if self.goes_round {
            // The buttons come last, as there is a key for each of those beside a field.
            all.sort_by_key(|spot| match spot {
                Spot::Field(_) | Spot::Area(_) => 0,
                Spot::Row(_) | Spot::List(_) | Spot::Own(_) => 1,
                Spot::Bar(_) | Spot::Notice(_) => 2,
            });
        }
        all
    }

    /// What has the keyboard while the view has it: what had it last, else the first text to type in, a
    /// list, a notice, or a widget of its own such as an image. Buttons are for who goes to them.
    pub fn spot(&self) -> Option<Spot> {
        if let Some(spot) = self
            .has_keyboard
            .filter(|spot| self.hosted(*spot).is_some())
        {
            return Some(spot);
        }
        let stops = self.stops();
        let is_typed = |spot: &&Spot| matches!(spot, Spot::Field(_) | Spot::Area(_));
        let is_list = |spot: &&Spot| matches!(spot, Spot::List(_));
        let is_notice = |spot: &&Spot| matches!(spot, Spot::Notice(_));
        let is_own = |spot: &&Spot| matches!(spot, Spot::Own(_));
        let first = stops
            .iter()
            .find(is_typed)
            .or_else(|| stops.iter().find(is_list));
        let first = first.or_else(|| stops.iter().find(is_notice));
        let first = first.or_else(|| stops.iter().find(is_own));
        first.or(stops.first()).copied()
    }

    fn reach(&mut self, spot: Spot) {
        if matches!(spot, Spot::Field(_)) {
            self.last_field = Some(spot);
        }
        if self.has_keyboard.replace(spot) != Some(spot) {
            self.model.reached(spot);
            self.is_stale = true;
        }
    }

    fn go(&mut self, spot: Spot, is_back: bool) {
        self.reach(spot);
        if let Some(hosted) = self.hosted_mut(spot) {
            hosted.widget_mut().focus_entered(is_back);
        }
    }

    /// Where Tab goes from `spot`. `None` is out of the view.
    fn next(&self, spot: Spot, is_back: bool) -> Option<Spot> {
        let mut stops = self.stops();
        let goes_round = self.goes_round && matches!(spot, Spot::Field(_));
        if goes_round {
            stops.retain(|spot| matches!(spot, Spot::Field(_)));
        }
        let at = stops.iter().position(|stop| *stop == spot)?;
        let last = stops.len() - 1;
        let next = match (is_back, at) {
            (true, 0) => goes_round.then_some(last)?,
            (true, at) => at - 1,
            (false, at) if at == last => goes_round.then_some(0)?,
            (false, at) => at + 1,
        };
        Some(stops[next])
    }

    // --- What happens ---

    /// The page of details that has a list open.
    fn open_page(&self) -> Option<(Spot, &Details)> {
        self.parts.iter().find_map(|part| {
            part.hosted.iter().find_map(|hosted| match hosted {
                Hosted::Details(details) if details.has_menu() => {
                    Some((hosted.spot(part.name), &**details))
                }
                _ => None,
            })
        })
    }

    /// The widget at a place, and where it is.
    pub(super) fn under(&self, bounds: Rect, point: Vec2) -> Option<(Spot, Rect)> {
        let places = self.places(bounds);
        let layer = layer_at(&self.parts, &places, point);
        self.parts
            .iter()
            .zip(places.iter())
            .filter(|(_, place)| place.layer == layer)
            .find_map(|(part, place)| {
                let at = place.hosted.iter().position(|area| area.contains(point))?;
                Some((part.hosted.get(at)?.spot(part.name), place.hosted[at]))
            })
    }

    /// Runs the widgets that `wants` names, each with a context of its own, and tells the model what they say.
    fn run(
        &mut self,
        ctx: &mut EventCtx,
        wants: impl Fn(Spot, Rect) -> bool,
        mut each: impl FnMut(&mut dyn Widget, &mut EventCtx),
    ) -> bool {
        let places = self.places(ctx.bounds);
        let keyboard = self.spot();
        let layer = self.pointer.map_or(0, |point| layer_at(&self.parts, &places, point));
        let (mut heard, mut is_taken) = (Vec::new(), false);
        for (part, place) in self.parts.iter_mut().zip(places.iter()) {
            let is_code = matches!(part.kind, Kind::Field { is_code: true, .. });
            for (hosted, &area) in part.hosted.iter_mut().zip(&place.hosted) {
                let spot = hosted.spot(part.name);
                if !wants(spot, area) {
                    continue;
                }
                let mut child = ctx.nested(area);
                child.focused = ctx.focused && keyboard == Some(spot);
                child.hovered = ctx.hovered
                    && place.layer == layer
                    && self.pointer.is_some_and(|point| area.contains(point));
                child.font = if is_code && matches!(hosted, Hosted::Field(..)) {
                    self.code.clone()
                } else {
                    Font::ui()
                };
                let (before, was_writing) = match hosted {
                    Hosted::List(list) => (list.chosen(), list.is_editing()),
                    Hosted::Cards(cards) => (cards.chosen(), false),
                    _ => (None, false),
                };
                let was_on = match hosted {
                    Hosted::Cards(cards) => cards.pointed(area),
                    _ => None,
                };
                each(hosted.widget_mut(), &mut child);
                let actions = child.take_actions();
                is_taken |= ctx.absorb(child);
                // Who chooses more lines goes on with those that are chosen.
                let is_more = |list: &LineList| {
                    let is_taken = |action: &Action| matches!(action, Action::Selected(_));
                    matches!(list.taken(), Taken::Also | Taken::UpTo)
                        && actions.iter().any(is_taken)
                };
                if let Hosted::List(list) = hosted
                    && list.chosen() != before
                    && !is_more(list)
                {
                    heard.push((part.name, Said::Chose(list.chosen())));
                }
                if let Hosted::Cards(cards) = hosted {
                    if cards.chosen() != before {
                        heard.push((part.name, Said::Chose(cards.chosen())));
                    }
                    let is_on = cards.pointed(area);
                    if is_on != was_on {
                        heard.push((part.name, Said::Pointed(is_on)));
                    }
                }
                if let Hosted::Details(details) = hosted {
                    let wants = details.take_events().into_iter();
                    heard.extend(wants.map(|event| (part.name, Said::Details(event))));
                }
                let is_written = actions
                    .iter()
                    .any(|action| matches!(action, Action::Submitted(_)));
                heard.extend(
                    actions
                        .into_iter()
                        .filter_map(|action| Some((part.name, said(hosted, action)?))),
                );
                if let Hosted::List(list) = hosted
                    && was_writing
                    && !is_written
                    && !list.is_editing()
                {
                    heard.push((part.name, Said::GaveUp));
                }
            }
        }
        for (part, said) in heard {
            // Who types over another line already has given up nothing that the model has to know.
            if said != Said::GaveUp || !self.model.asks().writes_in(part) {
                self.hear(ctx, part, said);
            }
        }
        // The caret may be in another line, or a card higher with the keyboard.
        self.is_stale |=
            self.parts
                .iter()
                .flat_map(|part| &part.hosted)
                .any(|hosted| match hosted {
                    Hosted::Area(area, known) => area.caret_line() != *known,
                    _ => false,
                });
        is_taken
    }

    /// Tells the part that had the keyboard and the one that has it now, which end what is only half typed.
    fn tell(&mut self, ctx: &mut EventCtx, event: &Event) {
        let now = self.spot();
        if self.told == now {
            return;
        }
        let before = std::mem::replace(&mut self.told, now);
        if !ctx.focused {
            return;
        }
        for (spot, has_it) in [(before, false), (now, true)] {
            let told = Event {
                event: InputEvent::Focus(has_it),
                ..event.clone()
            };
            self.run(
                ctx,
                |other, _| Some(other) == spot,
                |widget, child| widget.event(child, &told),
            );
        }
    }

    pub(super) fn hear(&mut self, ctx: &mut EventCtx, part: &'static str, said: Said) {
        self.is_stale = true;
        if matches!(said, Said::Entered | Said::Took(..) | Said::Pressed(_)) {
            // What is in the fields counts now, so the arrow keys begin with the newest one again.
            for hosted in self.parts.iter_mut().flat_map(|part| &mut part.hosted) {
                if let Hosted::Field(_, recall) = hosted {
                    *recall = Default::default();
                }
            }
        }
        self.model.heard(part, said, ctx);
        ctx.redraw();
    }

    /// Shows what a field had in it before, or after that. False when there is nothing else.
    fn recall(&mut self, ctx: &mut EventCtx, spot: Spot, is_older: bool) -> bool {
        let Spot::Field(name) = spot else {
            return false;
        };
        let kind = self
            .parts
            .iter()
            .find(|part| part.name == name)
            .map(|part| &part.kind);
        let Some(Kind::Field {
            recalls: Some(texts),
            ..
        }) = kind
        else {
            return false;
        };
        let texts = *texts;
        let Some(Hosted::Field(field, recall)) = self.hosted_mut(spot) else {
            return false;
        };
        let Some(earlier) = recall.step(texts, field.text(), is_older) else {
            return false;
        };
        field.set_text(earlier.as_str());
        field.select(usize::MAX, usize::MAX);
        self.hear(ctx, name, Said::Typed(earlier));
        true
    }

    /// Up at the beginning of a text of several lines, or Down at its end.
    fn leave_area(&mut self, ctx: &mut EventCtx, spot: Spot, key: Key, event: &Event) -> bool {
        let kind = self
            .parts
            .iter()
            .find(|part| spot == Spot::Area(part.name))
            .map(|part| &part.kind);
        let recalls = matches!(kind, Some(Kind::Area { recalls: true, .. }));
        let (Spot::Area(name), Some(Hosted::Area(area, _))) = (spot, self.hosted(spot)) else {
            return false;
        };
        if !recalls || !area.leaves_with(key, event.modifiers) {
            return false;
        }
        let is_up = key == Key::Up;
        self.hear(ctx, name, Said::Left { is_up });
        self.settle();
        if let Some(Hosted::Area(area, _)) = self.hosted_mut(spot).filter(|_| is_up) {
            area.go_to_start();
            self.is_stale = true;
        }
        true
    }

    /// The keys that lead from one part to another.
    fn goes_with(&mut self, ctx: &mut EventCtx, spot: Spot, key: Key, event: &Event) -> bool {
        let mods = event.modifiers;
        match key {
            Key::Tab if !mods.primary() && !mods.alt => {
                // A page of details has stops of its own.
                if let Some(Hosted::Details(details)) = self.hosted_mut(spot)
                    && details.step(mods.shift)
                {
                    return true;
                }
                let Some(next) = self.next(spot, mods.shift) else {
                    return false;
                };
                self.go(next, mods.shift);
            }
            Key::Up | Key::Down if matches!(spot, Spot::Area(_)) => {
                return self.leave_area(ctx, spot, key, event);
            }
            Key::Up | Key::Down if matches!(spot, Spot::Field(_)) => {
                if self.recall(ctx, spot, key == Key::Up) {
                    return true;
                }
                let is_list = |spot: &&Spot| matches!(spot, Spot::List(_));
                let list = self.stops().iter().find(is_list).copied();
                let Some(list) = list.filter(|_| key == Key::Down) else {
                    return false;
                };
                self.go(list, false);
                let Spot::List(name) = list else { return true };
                // It begins with the line that is chosen already.
                let first = self
                    .list(name)
                    .filter(|list| list.chosen().is_none() && list.count() > 0);
                if first.is_some() {
                    self.run(
                        ctx,
                        |spot, _| spot == list,
                        |widget, child| widget.event(child, event),
                    );
                }
            }
            Key::Up => {
                let Spot::List(name) = spot else { return false };
                let is_first = self
                    .list(name)
                    .is_some_and(|list| !list.is_below() && list.chosen().unwrap_or(0) == 0);
                let Some(field) = self.last_field.or_else(|| {
                    let is_field = |spot: &&Spot| matches!(spot, Spot::Field(_));
                    self.stops().iter().find(is_field).copied()
                }) else {
                    return false;
                };
                if !is_first || self.hosted(field).is_none() {
                    return false;
                }
                self.go(field, false);
            }
            Key::Menu | Key::F10 => {
                // The menu of a line opens at the line.
                let Spot::List(name) = spot else { return false };
                let chosen = match self.hosted(spot) {
                    Some(Hosted::List(list)) => list.chosen(),
                    Some(Hosted::Cards(cards)) => cards.chosen(),
                    _ => None,
                };
                let line = chosen.and_then(|at| Some((at, self.below_line(ctx.bounds, name, at)?)));
                let Some((at, corner)) = line.filter(|_| key == Key::Menu || mods.shift) else {
                    return false;
                };
                return self.open_menu(ctx, name, Some(at), corner);
            }
            _ => return false,
        }
        true
    }

    fn press_key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) {
        if let Some((asked, _)) = self.asked() {
            self.reach(asked);
            self.run(
                ctx,
                |spot, _| spot == asked,
                |widget, child| widget.event(child, event),
            );
            return;
        }
        let Some(spot) = self.spot() else { return };
        let is_writing = match self.hosted(spot) {
            Some(Hosted::List(list)) => list.is_editing(),
            Some(Hosted::Field(field, _)) => field.has_composition(),
            // The list or the card with colors over a page has every key.
            Some(Hosted::Details(details)) => details.has_menu(),
            _ => false,
        };
        if !is_writing {
            let does = self.model.key(spot, key, event.modifiers, ctx);
            // Also where it says no it may have changed something.
            self.is_stale = true;
            if does || self.goes_with(ctx, spot, key, event) {
                ctx.consume();
                ctx.redraw();
                return;
            }
        }
        self.run(
            ctx,
            |other, _| other == spot,
            |widget, child| widget.event(child, event),
        );
    }

    fn paste(&mut self, ctx: &mut EventCtx, text: &str, event: &Event) {
        let Some(spot) = self.spot() else { return };
        let mut event = event.clone();
        if let (Spot::Field(name), Some(Hosted::Field(field, _))) = (spot, self.hosted(spot)) {
            let all = field.text().is_empty()
                || field.selection().is_some_and(|(from, to)| {
                    from == 0 && to == crate::controls::grapheme_len(field.text())
                });
            if let Some(instead) = self.model.pasted(name, text, all) {
                event.event = InputEvent::Paste(instead);
                self.is_stale = true;
            }
        }
        self.run(
            ctx,
            |other, _| other == spot,
            |widget, child| widget.event(child, &event),
        );
    }

    /// A press with the right button. What stands under it is chosen first, as the menu is about that.
    fn ask_for_menu(&mut self, ctx: &mut EventCtx, point: Vec2) {
        let under = self.under(ctx.bounds, point);
        let hosted = under.and_then(|(spot, area)| Some((spot, area, self.hosted(spot)?)));
        let at = match hosted {
            Some((_, area, Hosted::List(list))) => list.owner_at(area, point),
            Some((_, area, Hosted::Cards(cards))) => cards.card_at(area, point),
            Some((_, area, Hosted::Bar(bar))) => bar.tool_at(area, &Font::ui(), point),
            // The model may have a menu for a widget of its own, such as for what it shows instead of a list.
            Some((Spot::Own(name), _, _)) if !self.model.menu(name, None).is_empty() => None,
            // These have a menu of their own, see `context_menu_at`.
            Some((
                spot,
                _,
                Hosted::Field(..) | Hosted::Area(..) | Hosted::Details(_) | Hosted::Own(_),
            )) => {
                return self.reach(spot);
            }
            Some((_, _, Hosted::Row(_) | Hosted::Notice(_))) | None => None,
        };
        let places = self.places(ctx.bounds);
        let layer = layer_at(&self.parts, &places, point);
        let part = self
            .parts
            .iter()
            .zip(places.iter())
            .find(|(_, place)| place.layer == layer && place.whole.contains(point));
        let Some(name) = part.map(|(part, _)| part.name) else {
            return;
        };
        ctx.focus();
        if let Some((spot @ Spot::List(_), _)) = under {
            self.reach(spot);
            if let Some(Hosted::List(list)) = self.hosted_mut(spot)
                && let Some(line) = at
                && list.chosen() != at
                && !list.line(line).is_selected
            {
                list.mark(at);
                self.hear(ctx, name, Said::Chose(at));
                self.settle();
            }
            if let Some(Hosted::Cards(cards)) = self.hosted_mut(spot)
                && at.is_some()
                && cards.chosen() != at
            {
                cards.choose(at);
                self.hear(ctx, name, Said::Chose(at));
                self.settle();
            }
        }
        // Without one of the model's the program may have a menu for what was chosen just now.
        if self.open_menu(ctx, name, at, point) {
            ctx.consume();
        }
    }

    /// A press on what lies below something that is open over it is told to that one. The bar above it and the foot below it aren't
    /// covered by it.
    fn leave_over(&mut self, ctx: &mut EventCtx, point: Vec2) {
        let places = self.places(ctx.bounds);
        if layer_at(&self.parts, &places, point) > 0 {
            return;
        }
        let is_level = |place: &Place| (place.whole.y..place.whole.bottom()).contains(&point.y);
        let overs = self.parts.iter().zip(places.iter()).filter(|(part, place)| {
            matches!(part.kind, Kind::Over { .. }) && is_level(place)
        });
        let overs: Vec<&'static str> = overs.map(|(part, _)| part.name).collect();
        for name in overs {
            self.hear(ctx, name, Said::Beside);
        }
        self.settle();
    }

    fn press(&mut self, ctx: &mut EventCtx, point: Vec2, button: MouseButton, event: &Event) {
        if let Some((asked @ Spot::Notice(name), _)) = self.asked()
            && self.under(ctx.bounds, point).map(|(spot, _)| spot) != Some(asked)
        {
            // Whoever goes on with something else doesn't want it.
            self.hear(ctx, name, Said::Answered(Pressed::Closed));
            self.settle();
        }
        self.leave_over(ctx, point);
        let under = self.under(ctx.bounds, point);
        if button == MouseButton::Right {
            if let Some((spot, _)) = under
                && matches!(self.hosted(spot), Some(Hosted::Own(_)))
            {
                // It chooses what is under the pointer first, as the menu is about that.
                self.run(
                    ctx,
                    |other, _| other == spot,
                    |widget, child| widget.event(child, event),
                );
                self.settle();
                return self.ask_for_menu(ctx, point);
            }
            self.ask_for_menu(ctx, point);
        }
        if button == MouseButton::Left {
            ctx.focus();
            ctx.consume();
            self.held = under.map(|(spot, _)| spot);
            if let Some((spot, _)) = under
                && let Some(hosted) = self.hosted(spot)
                && hosted.widget().focusable()
                && !hosted.widget().leaves_focus()
            {
                self.reach(spot);
                ctx.redraw();
            }
        }
        let from = self.could_carry(ctx.bounds, point, button, event);
        if let Some((spot, _)) = under {
            self.run(
                ctx,
                |other, _| other == spot,
                |widget, child| widget.event(child, event),
            );
        }
        self.hold(ctx, from);
    }
}

/// What an action of a widget says of its part.
fn said(hosted: &Hosted, action: Action) -> Option<Said> {
    Some(match (hosted, action) {
        (Hosted::Field(field, _), Action::Changed) => Said::Typed(field.text().to_owned()),
        (Hosted::Area(area, _), Action::Changed) => Said::Typed(area.text().to_owned()),
        (Hosted::Row(_), Action::Pressed) => Said::Pressed(String::new()),
        (Hosted::Notice(_), action) => Said::Answered(Pressed::of(&action)?),
        (Hosted::Field(..), Action::Submitted(_)) => Said::Entered,
        (Hosted::Bar(_), Action::Custom(id)) => Said::Pressed(id),
        (Hosted::List(list), action) => match action {
            Action::Selected(at) => Said::Took(at, list.taken()),
            Action::Command(at) => Said::Switched(at as usize),
            Action::Changed => Said::Writing(list.typed_text()?.to_owned()),
            Action::Submitted(text) => Said::Wrote(list.edited()?, text),
            Action::Custom(_) => {
                if let Some(which) = LineList::link(&action) {
                    return Some(Said::Linked(which));
                }
                if let Some(id) = LineList::button(&action) {
                    return Some(Said::Pressed(id.to_owned()));
                }
                if let Some(at) = LineList::offered(&action) {
                    return Some(Said::Offered(at));
                }
                let (at, which) = LineList::tool(&action)?;
                Said::Tool(at, which)
            }
            _ => return None,
        },
        (Hosted::Cards(cards), Action::Submitted(_)) => Said::Took(cards.chosen()?, cards.taken()),
        (Hosted::Cards(_), Action::Command(at)) => Said::Tool(at as usize, 0),
        (Hosted::Own(own), action) => {
            let own: &dyn std::any::Any = &**own;
            if let (Some(slider), Action::Changed) = (own.downcast_ref::<Slider>(), &action) {
                return Some(Said::Slid(slider.value));
            }
            if let (Some(log), Action::Selected(_)) = (own.downcast_ref::<LogView>(), &action) {
                return Some(Said::Leads(log.link()?.clone()));
            }
            Said::Own(action)
        }
        _ => return None,
    })
}

impl<M: ViewModel> Widget for View<M> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.said_aloud(bounds))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.theme = Some(theme.clone());
        for part in &mut self.parts {
            for hosted in &mut part.hosted {
                hosted.widget_mut().theme_changed(theme);
            }
        }
        self.laid.take();
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.scale = Some((ui_scale, display_scale));
        for hosted in self.parts.iter_mut().flat_map(|part| &mut part.hosted) {
            hosted.widget_mut().scale_changed(ui_scale, display_scale);
        }
        self.laid.take();
    }

    fn prepare_measure(&mut self, _font: &Font) -> bool {
        let hosted = self.parts.iter_mut().flat_map(|part| &mut part.hosted);
        // Each of them has something to get ready, whatever the others say.
        hosted.fold(false, |has_new, hosted| {
            hosted.widget_mut().prepare_measure(&Font::ui()) | has_new
        })
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available.max(LEAST)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_all(ctx, 1.0);
    }

    fn interpolating(&self) -> bool {
        let mut hosted = self.parts.iter().flat_map(|part| &part.hosted);
        hosted.any(|hosted| hosted.widget().interpolating())
    }

    fn paint_between(&self, ctx: &mut Paint<'_>, fraction: f32) {
        self.paint_all(ctx, fraction);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, reverse: bool) {
        self.settle();
        let stops = self.stops();
        // It begins with what had the keyboard last, and from behind with its end.
        let spot = if reverse {
            stops.last().copied()
        } else {
            self.spot()
        };
        if let Some(spot) = spot {
            self.go(spot, reverse);
        }
    }

    fn wants_tab(&self) -> bool {
        self.stops().len() > 1
    }

    fn accepts_text(&self) -> bool {
        let hosted = self.spot().and_then(|spot| self.hosted(spot));
        hosted.is_some_and(|hosted| hosted.widget().accepts_text())
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let under = self.under(bounds, point).filter(|_| self.menu.is_none());
        let hosted = under.and_then(|(spot, area)| Some((self.hosted(spot)?, area)));
        hosted.map_or((false, false), |(hosted, area)| {
            hosted.widget().can_autoscroll_at(area, point)
        })
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        let Some((spot, area)) = self.under(bounds, anchor) else {
            return false;
        };
        let hosted = self.hosted_mut(spot);
        hosted.is_some_and(|hosted| hosted.widget_mut().autoscroll_at(area, anchor, delta_px))
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some((_, details)) = self.open_page() {
            return details.cursor(bounds, point);
        }
        if !bounds.contains(point) {
            return None;
        }
        if let Some(Spot::Field(_) | Spot::Area(_)) = self.held {
            return Some(Cursor::Text);
        }
        let under = self.under(bounds, point);
        let cursor = under.and_then(|(spot, area)| match self.hosted(spot)? {
            Hosted::Bar(bar) => bar
                .is_live_at(area, &Font::ui(), point)
                .then_some(Cursor::Pointer),
            hosted => hosted.widget().cursor(area, point),
        });
        Some(cursor.unwrap_or_default())
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if let Some((_, details)) = self.open_page() {
            return details.tooltip_at(bounds, point);
        }
        let Some((spot, area)) = self.under(bounds, point) else {
            return self.message_at(bounds, point);
        };
        let hosted = self.hosted(spot)?;
        if let Spot::Own(name) = spot
            && let Some(Kind::Slider(tip)) = self.parts.iter().find(|part| part.name == name).map(|part| &part.kind)
        {
            return Some(tip.clone()).filter(|tip| !tip.is_empty());
        }
        let Hosted::List(list) = hosted else {
            return hosted.widget().tooltip_at(area, point);
        };
        if let Some(of_icon) = list.tool_tip_at(area, point) {
            return Some(of_icon);
        }
        let Spot::List(name) = spot else { return None };
        let of_line = list.at(area, point).and_then(|at| self.model.tip(name, at));
        of_line.or_else(|| list.tooltip_at(area, point))
    }

    /// The menus of fields and of the model's own widgets. Those of the model are [`InnerMenu`]s.
    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        let under = self.under(bounds, point).filter(|_| self.menu.is_none());
        let hosted = under.and_then(|(spot, area)| Some((self.hosted(spot)?, area)));
        match hosted {
            Some((hosted @ (Hosted::Field(..) | Hosted::Area(..) | Hosted::Own(_)), area)) => {
                hosted.widget().context_menu_at(area, point)
            }
            _ => Vec::new(),
        }
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        // The press that opened the menu gave its widget the keyboard.
        let Some(spot) = self.spot() else {
            return false;
        };
        let mut does = false;
        self.run(
            ctx,
            |other, _| other == spot,
            |widget, child| does = widget.on_context_menu_action(id, child),
        );
        self.show(ctx);
        does
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        match &self.menu {
            Some(menu) => menu.bounds(viewport),
            None => self.open_page()?.1.overlay_bounds(bounds, viewport),
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if let Some(menu) = &self.menu {
            menu.paint(ctx);
        } else if let Some((_, details)) = self.open_page() {
            details.paint_overlay(ctx);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.is_active = ctx.focused;
        if self.size != ctx.bounds.size() {
            self.size = ctx.bounds.size();
            self.is_stale |= self.model.sized(self.size);
        }
        self.is_stale |= self.model.passed(ctx, dt);
        let stale_by = self.stale_by.take();
        if self.settle() {
            if let Some(place) = stale_by {
                costs::asked_at(place, 0.0);
            }
            ctx.redraw();
        }
        self.run(ctx, |_, _| true, |widget, child| widget.tick(child, dt));
        if let Some(menu) = &mut self.menu {
            menu.tick(ctx, dt);
        }
        self.carry_on(ctx, dt);
        self.show(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // Somebody may have changed the model since the last frame.
        if self.settle() {
            ctx.redraw();
        }
        if self.menu_takes(ctx, event) || self.carry_takes(ctx, event) {
            return self.show(ctx);
        }
        // A list that is open on a page has everything first, wherever the pointer is.
        if let Some(spot) = self.open_page().map(|(spot, _)| spot) {
            if let InputEvent::MouseMotion(point) = &event.event {
                self.pointer = Some(*point);
            }
            self.run(
                ctx,
                |other, _| other == spot,
                |widget, child| widget.event(child, event),
            );
            return self.show(ctx);
        }
        match &event.event {
            InputEvent::MouseMotion(point) => self.moved(ctx, *point, event),
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Move => self.moved(ctx, pointer.position, event),
                Phase::Down if ctx.bounds.contains(pointer.position) => {
                    self.press(ctx, pointer.position, pointer.button, event);
                }
                Phase::Down if self.model.pressed_beside(ctx) => {
                    self.is_stale = true;
                    ctx.consume();
                }
                Phase::Up | Phase::Cancel => {
                    let under = self
                        .under(ctx.bounds, pointer.position)
                        .map(|(spot, _)| spot);
                    let to = self.held.take().or(under);
                    self.run(
                        ctx,
                        |spot, _| Some(spot) == to,
                        |widget, child| widget.event(child, event),
                    );
                }
                _ => {}
            },
            InputEvent::Scroll(_) => self.scroll(ctx, event),
            InputEvent::Focus(_) => {
                self.told = self.spot();
                let to = self.told;
                self.run(
                    ctx,
                    |spot, _| Some(spot) == to,
                    |widget, child| widget.event(child, event),
                );
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => self.press_key(ctx, *key, event),
            InputEvent::Paste(text) if ctx.focused => self.paste(ctx, text, event),
            _ if ctx.focused => {
                let to = self.spot();
                self.run(
                    ctx,
                    |spot, _| Some(spot) == to,
                    |widget, child| widget.event(child, event),
                );
            }
            _ => {}
        }
        self.show(ctx);
        self.tell(ctx, event);
    }
}

impl<M: ViewModel> View<M> {
    /// The wheel turns what is under the pointer. Over a part that has nothing to turn it is the list, where there is one.
    fn scroll(&mut self, ctx: &mut EventCtx, event: &Event) {
        let under = self.under(ctx.bounds, event.mouse);
        let turns = under.filter(|(spot, area)| {
            let hosted = self.hosted(*spot);
            hosted.is_some_and(|hosted| hosted.widget().accepts_scroll_in(*area))
        });
        if let Some((to, _)) = turns {
            self.run(
                ctx,
                |spot, _| spot == to,
                |widget, child| widget.event(child, event),
            );
            return;
        }
        let lists = self
            .parts
            .iter()
            .filter(|part| matches!(part.kind, Kind::List { .. } | Kind::Cards));
        let mut lists = lists.map(|part| Spot::List(part.name));
        let (Some(list), None) = (lists.next(), lists.next()) else {
            return;
        };
        let Some(area) = self.place_of(ctx.bounds, list) else {
            return;
        };
        let event = Event {
            mouse: area.center(),
            ..event.clone()
        };
        self.run(
            ctx,
            |spot, _| spot == list,
            |widget, child| widget.event(child, &event),
        );
    }

    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2, event: &Event) {
        let before = self.pointer.replace(point);
        if self.shy_part(ctx.bounds, before) != self.shy_part(ctx.bounds, self.pointer) {
            ctx.redraw();
        }
        let held = self.held;
        let covered = self.covered(ctx.bounds, point);
        // Each of them says for itself whether the pointer came or went.
        self.run(
            ctx,
            |spot, _| held.map_or(!covered.contains(&spot), |held| held == spot),
            |widget, child| widget.event(child, event),
        );
        if held.is_some() || covered.is_empty() {
            return;
        }
        // For what lies below something else there the pointer is nowhere.
        let nowhere = Vec2::splat(f32::MIN);
        let mut gone = event.clone();
        gone.mouse = nowhere;
        match &mut gone.event {
            InputEvent::MouseMotion(point) => *point = nowhere,
            InputEvent::Pointer(pointer) => pointer.position = nowhere,
            _ => {}
        }
        self.run(
            ctx,
            |spot, _| covered.contains(&spot),
            |widget, child| widget.event(child, &gone),
        );
    }

    /// The widgets that something else lies over at a point.
    fn covered(&self, bounds: Rect, point: Vec2) -> Vec<Spot> {
        let places = self.places(bounds);
        let layer = layer_at(&self.parts, &places, point);
        let below = self.parts.iter().zip(places.iter()).filter(|(_, place)| place.layer < layer);
        let hosted = below.flat_map(|(part, _)| part.hosted.iter().map(|hosted| hosted.spot(part.name)));
        hosted.collect()
    }
}
