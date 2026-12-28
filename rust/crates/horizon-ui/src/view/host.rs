//! The widget around a model: it gives the parts what happens and tells the model what came of it.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::parts::{Hosted, Kind, Part, Parts};
use super::places::Place;
use super::{Ask, Said, Spot, ViewModel};
use crate::accessibility::AccessNode;
use crate::details::Details;
use crate::lists::LineList;
use crate::menus::{InnerMenu, MenuAnswer};
use crate::theme::Theme;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Widget};

/// How often a model may ask for something because of what it asked for before.
const MOST_ROUNDS: usize = 4;
/// The least room a view asks for.
const LEAST: Vec2 = Vec2::new(220.0, 160.0);

/// A [`ViewModel`] as a widget. Whatever the model can do can be done with the view, which shows what came of it with its next
/// update.
pub struct View<M: ViewModel> {
    model: M,
    pub(super) parts: Vec<Part>,
    pub(super) laid: RefCell<Option<(Rect, Rc<Vec<Place>>)>>,
    pub(super) code: Font,
    pub(super) pointer: Option<Vec2>,
    theme: Option<Theme>,
    goes_round: bool,
    pub(super) has_ground: bool,
    has_keyboard: Option<Spot>,
    /// The field that had the keyboard last, where the arrow up leads from a list.
    last_field: Option<Spot>,
    /// What was pressed and has the pointer until it is let go.
    held: Option<Spot>,
    menu: Option<InnerMenu<M::Pick>>,
    /// The button whose menu the model wants.
    wants_menu: Option<(&'static str, usize)>,
    /// The model may be another one than the parts show.
    is_stale: bool,
    /// It had the keyboard when it was last asked to do something.
    pub(super) is_active: bool,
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
    fn deref_mut(&mut self) -> &mut M {
        self.is_stale = true;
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
            goes_round: false,
            has_ground: true,
            has_keyboard: None,
            last_field: None,
            held: None,
            menu: None,
            wants_menu: None,
            is_stale: true,
            is_active: false,
        };
        view.settle();
        view
    }

    /// The font of code, in fields and in lists.
    pub fn set_code_font(&mut self, font: &Font) {
        self.code = font.clone();
        for part in &mut self.parts {
            for hosted in &mut part.hosted {
                match hosted {
                    Hosted::List(list) => list.set_code_font(font.clone()),
                    Hosted::Details(details) => details.set_code_font(font),
                    _ => {}
                }
            }
        }
    }

    /// A list by its name, for what the model doesn't know, such as where a line is.
    pub fn list(&self, name: &str) -> Option<&LineList> {
        let part = self.parts.iter().find(|part| part.name == name)?;
        part.hosted.iter().find_map(|hosted| match hosted {
            Hosted::List(list) => Some(&**list),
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

    /// The words of a part, for a test or for who describes the view.
    pub fn says(&self, name: &str) -> &str {
        let part = self.parts.iter().find(|part| part.name == name);
        match part.map(|part| &part.kind) {
            Some(
                Kind::Words(said, _) | Kind::Card(said) | Kind::Head(said) | Kind::Foot(said),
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
        let mut parts = Parts {
            old: std::mem::take(&mut self.parts),
            new: Vec::new(),
            theme: self.theme.as_ref(),
            code: &self.code,
            goes_round: false,
            has_ground: true,
        };
        self.model.build(&mut parts);
        let (new, goes_round, has_ground) = (parts.new, parts.goes_round, parts.has_ground);
        (self.parts, self.goes_round, self.has_ground) = (new, goes_round, has_ground);
        self.laid.take();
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
            Ask::Reveal(name) => {
                if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(name)) {
                    list.reveal();
                }
            }
            Ask::Top(name) => {
                if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(name)) {
                    list.scroll_to_top();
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
    ) {
        self.menu = InnerMenu::open_at(self.model.menu(name, at), corner);
        ctx.redraw();
    }

    /// Shows what came of an event or of a tick.
    fn show(&mut self, ctx: &mut EventCtx) {
        if self.settle() {
            ctx.redraw();
        }
        if let Some((name, at)) = self.wants_menu.take()
            && let Some(button) = self.button_place(ctx.bounds, name, at)
        {
            self.open_menu(ctx, name, Some(at), Vec2::new(button.x, button.bottom()));
        }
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
        self.menu = None;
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

    fn hosted_mut(&mut self, spot: Spot) -> Option<&mut Hosted> {
        self.parts.iter_mut().find_map(|part| {
            let name = part.name;
            part.hosted
                .iter_mut()
                .find(|hosted| hosted.spot(name) == spot)
        })
    }

    fn hosted(&self, spot: Spot) -> Option<&Hosted> {
        self.parts.iter().find_map(|part| {
            part.hosted
                .iter()
                .find(|hosted| hosted.spot(part.name) == spot)
        })
    }

    /// Everything that can have the keyboard, in the order of Tab.
    fn stops(&self) -> Vec<Spot> {
        let all = self.parts.iter().flat_map(|part| {
            let can = part
                .hosted
                .iter()
                .filter(|hosted| hosted.widget().focusable());
            can.map(|hosted| hosted.spot(part.name))
        });
        let mut all: Vec<Spot> = all.collect();
        if self.goes_round {
            // The buttons come last, as there is a key for each of those beside a field.
            all.sort_by_key(|spot| match spot {
                Spot::Field(_) => 0,
                Spot::List(_) | Spot::Own(_) => 1,
                Spot::Bar(_) => 2,
            });
        }
        all
    }

    /// What has the keyboard while the view has it: what had it last, else the first field, else a list.
    pub fn spot(&self) -> Option<Spot> {
        if let Some(spot) = self
            .has_keyboard
            .filter(|spot| self.hosted(*spot).is_some())
        {
            return Some(spot);
        }
        let stops = self.stops();
        let is_field = |spot: &&Spot| matches!(spot, Spot::Field(_));
        let is_list = |spot: &&Spot| matches!(spot, Spot::List(_));
        let first = stops
            .iter()
            .find(is_field)
            .or_else(|| stops.iter().find(is_list));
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
    fn under(&self, bounds: Rect, point: Vec2) -> Option<(Spot, Rect)> {
        let places = self.places(bounds);
        self.parts
            .iter()
            .zip(places.iter())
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
                child.hovered =
                    ctx.hovered && self.pointer.is_some_and(|point| area.contains(point));
                child.font = if is_code && matches!(hosted, Hosted::Field(..)) {
                    self.code.clone()
                } else {
                    Font::ui()
                };
                let before = match hosted {
                    Hosted::List(list) => list.chosen(),
                    _ => None,
                };
                each(hosted.widget_mut(), &mut child);
                let actions = child.take_actions();
                is_taken |= ctx.absorb(child);
                if let Hosted::List(list) = hosted
                    && list.chosen() != before
                {
                    heard.push((part.name, Said::Chose(list.chosen())));
                }
                if let Hosted::Details(details) = hosted {
                    let wants = details.take_events().into_iter();
                    heard.extend(wants.map(|event| (part.name, Said::Details(event))));
                }
                heard.extend(
                    actions
                        .into_iter()
                        .filter_map(|action| Some((part.name, said(hosted, action)?))),
                );
            }
        }
        for (part, said) in heard {
            self.hear(ctx, part, said);
        }
        is_taken
    }

    fn hear(&mut self, ctx: &mut EventCtx, part: &'static str, said: Said) {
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
                    .is_some_and(|list| list.chosen().unwrap_or(0) == 0);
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
                let area = self.place_of(ctx.bounds, spot);
                let line = self.list(name).zip(area).and_then(|(list, area)| {
                    let at = list.chosen()?;
                    let line = list.place(area, at);
                    area.contains(line.center()).then_some((at, line))
                });
                let Some((at, line)) = line.filter(|_| key == Key::Menu || mods.shift) else {
                    return false;
                };
                let corner = Vec2::new(line.x + line.width * 0.3, line.bottom());
                self.open_menu(ctx, name, Some(at), corner);
            }
            _ => return false,
        }
        true
    }

    fn press_key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) {
        let Some(spot) = self.spot() else { return };
        let is_writing = match self.hosted(spot) {
            Some(Hosted::List(list)) => list.is_editing(),
            Some(Hosted::Field(field, _)) => field.has_composition(),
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
            Some((_, area, Hosted::List(list))) => list.at(area, point),
            Some((_, area, Hosted::Bar(bar))) => bar.tool_at(area, &Font::ui(), point),
            // These have a menu of their own, see `context_menu_at`.
            Some((spot, _, Hosted::Field(..) | Hosted::Details(_) | Hosted::Own(_))) => {
                return self.reach(spot);
            }
            None => None,
        };
        let places = self.places(ctx.bounds);
        let part = self
            .parts
            .iter()
            .zip(places.iter())
            .find(|(_, place)| place.whole.contains(point));
        let Some(name) = part.map(|(part, _)| part.name) else {
            return;
        };
        ctx.focus();
        ctx.consume();
        if let Some((spot @ Spot::List(_), _)) = under {
            self.reach(spot);
            if let Some(Hosted::List(list)) = self.hosted_mut(spot)
                && at.is_some()
                && list.chosen() != at
            {
                list.mark(at);
                self.hear(ctx, name, Said::Chose(at));
                self.settle();
            }
        }
        self.open_menu(ctx, name, at, point);
    }

    fn press(&mut self, ctx: &mut EventCtx, point: Vec2, button: MouseButton, event: &Event) {
        if button == MouseButton::Right {
            self.ask_for_menu(ctx, point);
        }
        let under = self.under(ctx.bounds, point);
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
        if let Some((spot, _)) = under {
            self.run(
                ctx,
                |other, _| other == spot,
                |widget, child| widget.event(child, event),
            );
        }
    }
}

/// What an action of a widget says of its part.
fn said(hosted: &Hosted, action: Action) -> Option<Said> {
    Some(match (hosted, action) {
        (Hosted::Field(field, _), Action::Changed) => Said::Typed(field.text().to_owned()),
        (Hosted::Field(..), Action::Submitted(_)) => Said::Entered,
        (Hosted::Bar(_), Action::Custom(id)) => Said::Pressed(id),
        (Hosted::List(list), action) => match action {
            Action::Selected(at) => Said::Took(at, list.taken()),
            Action::Command(at) => Said::Switched(at as usize),
            Action::Submitted(text) => Said::Wrote(list.edited()?, text),
            Action::Custom(_) => {
                let (at, which) = LineList::tool(&action)?;
                Said::Tool(at, which)
            }
            _ => return None,
        },
        (Hosted::Own(_), action) => Said::Own(action),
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

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available.max(LEAST)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_all(ctx);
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
        if !bounds.contains(point) {
            return None;
        }
        if let Some(Spot::Field(_)) = self.held {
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
        let (spot, area) = self.under(bounds, point)?;
        let hosted = self.hosted(spot)?;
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
            Some((hosted @ (Hosted::Field(..) | Hosted::Own(_)), area)) => {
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
        self.is_stale |= self.model.passed(ctx, dt);
        if self.settle() {
            ctx.redraw();
        }
        self.run(ctx, |_, _| true, |widget, child| widget.tick(child, dt));
        if let Some(menu) = &mut self.menu {
            menu.tick(ctx, dt);
        }
        self.show(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        // Somebody may have changed the model since the last frame.
        if self.settle() {
            ctx.redraw();
        }
        if self.menu_takes(ctx, event) {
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
            InputEvent::Scroll(_) => {
                let to = self.under(ctx.bounds, event.mouse).map(|(spot, _)| spot);
                self.run(
                    ctx,
                    |spot, _| Some(spot) == to,
                    |widget, child| widget.event(child, event),
                );
            }
            InputEvent::Focus(_) => {
                self.run(ctx, |_, _| true, |widget, child| widget.event(child, event));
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
    }
}

impl<M: ViewModel> View<M> {
    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2, event: &Event) {
        self.pointer = Some(point);
        let held = self.held;
        // Each of them says for itself whether the pointer came or went.
        self.run(
            ctx,
            |spot, _| held.is_none_or(|held| held == spot),
            |widget, child| widget.event(child, event),
        );
    }
}
