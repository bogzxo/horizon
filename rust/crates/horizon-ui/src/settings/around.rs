//! What stands around the rows of the settings page: its head with the scopes and the search, the program's own links below the
//! sections down the left, and its foot.
use super::page::{Chrome, Focus, SettingsEvent, SettingsPage};
use super::said::resolved;
use crate::Paint;
use crate::look::parts::{self, Face};
use crate::look::{Icon, State, Variant, corner, height, icon, line, space, text, width};
use crate::theme::Tone;
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Key, Modifiers};

/// How high the foot is.
const FOOT: f32 = height::BAR;
/// How wide a scope is at least and at most, whatever it is called.
const SCOPE: [f32; 2] = [72.0, 150.0];
/// Where the words of the search begin, behind its icon.
const SEARCH_WORDS: f32 = icon::USUAL + space::INNER * 2.0;

/// Something of the program's own to press, below the sections or in the foot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageButton {
    pub text: String,
    pub icon: Option<Icon>,
    /// What it says while the pointer rests on it.
    pub tip: String,
}

impl PageButton {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn with_tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }
}

/// What the program puts around the rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Around {
    /// Whom the settings are for, if there is a choice, and which of them is chosen.
    pub scopes: Vec<String>,
    pub scope: usize,
    pub links: Vec<PageButton>,
    /// What the foot says at its left, and what of it is told by its color.
    pub says: String,
    pub tone: Tone,
    pub foot: Vec<PageButton>,
}

/// Where the parts of the head are.
pub(super) struct Head {
    pub area: Rect,
    pub title: Rect,
    pub scopes: Option<Rect>,
    pub close: Option<Rect>,
    /// The search, if there is room for it.
    pub search: Option<Rect>,
}

impl SettingsPage {
    /// Whom the settings are for, such as a person and a project, as names beside the title, and which of them is chosen. None or
    /// one name shows nothing. A press tells [`SettingsEvent::Scope`], and the program changes what the page shows.
    pub fn set_scopes(&mut self, names: Vec<String>, chosen: usize) {
        self.around.scopes = if names.len() > 1 { names } else { Vec::new() };
        self.around.scope = chosen.min(self.around.scopes.len().saturating_sub(1));
    }

    #[must_use]
    pub fn scopes(&self) -> (&[String], usize) {
        (&self.around.scopes, self.around.scope)
    }

    /// Links to something of the program's own below the sections. A press tells [`SettingsEvent::Link`].
    pub fn set_links(&mut self, links: Vec<PageButton>) {
        self.around.links = links;
    }

    /// A foot that says something at its left and has buttons at its right. A press tells [`SettingsEvent::Foot`].
    pub fn set_foot(&mut self, says: impl Into<String>, buttons: Vec<PageButton>) {
        self.around.says = says.into();
        self.around.tone = Tone::Neutral;
        self.around.foot = buttons;
    }

    /// What the foot says, without a change of its buttons. Words that aren't neutral, such as that the file couldn't be
    /// written, have the color of their tone.
    pub fn say_in_foot(&mut self, says: &str, tone: Tone) {
        self.around.tone = tone;
        if self.around.says != says {
            says.clone_into(&mut self.around.says);
        }
    }

    /// What the foot says now.
    #[must_use]
    pub fn foot_says(&self) -> (&str, Tone) {
        (&self.around.says, self.around.tone)
    }

    fn title_px(&self) -> f32 {
        self.body_px() * text::HEAD / text::NAME
    }

    /// The head of a page with a cross or with scopes.
    pub(super) fn head(&self, page: Rect) -> Option<Head> {
        if !self.show_close && self.around.scopes.is_empty() {
            return None;
        }
        let z = self.zoom;
        let area = Rect::new(page.x, page.y, page.width, height::DIALOG * z);
        let in_middle = |x: f32, wide: f32, high: f32| Rect::new(x, area.center().y - high * 0.5, wide, high);
        let edge = (space::EDGE + space::NEAR) * z;
        let side = height::BUTTON * z;
        let close = self
            .show_close
            .then(|| in_middle(area.right() - space::EDGE * z - side, side, side));
        let end = close.map_or(area.right() - edge, |close| close.x - space::GAP * z);
        let begin = area.x + edge;
        let wide = parts::bold().measure(&resolved(&self.title), self.title_px()).x.ceil() + 1.0;
        let title = in_middle(begin, wide.min((end - begin).max(0.0)), side);
        let scopes = (!self.around.scopes.is_empty()).then(|| {
            let one = self
                .around
                .scopes
                .iter()
                .map(|name| Font::ui().measure(name, self.body_px()).x + space::EDGE * 2.0 * z)
                .fold(SCOPE[0] * z, f32::max)
                .min(SCOPE[1] * z);
            let x = title.right() + edge;
            in_middle(x, (one * self.around.scopes.len() as f32).min((end - x).max(0.0)), side)
        });
        let from = scopes.unwrap_or(title).right() + space::APART * z;
        // Without that much room the search has a line of its own.
        let [least, most] = width::SEARCH.map(|wide| wide * z);
        let room = (end - from).min(most);
        let search = (room >= least).then(|| in_middle(end - room, room, side));
        Some(Head {
            area,
            title,
            scopes,
            close,
            search,
        })
    }

    /// The foot, if the program has something for it.
    pub(super) fn foot(&self, page: Rect) -> Option<Rect> {
        let high = FOOT * self.zoom;
        let is_there = !self.around.says.is_empty() || !self.around.foot.is_empty();
        (is_there && page.height > high * 4.0).then(|| Rect::new(page.x, page.bottom() - high, page.width, high))
    }

    /// Where a button of the foot is on a page with these bounds.
    #[must_use]
    pub fn foot_button(&self, page: Rect, which: usize) -> Option<Rect> {
        self.foot_buttons(self.foot(page)?).get(which).copied()
    }

    /// The buttons of the foot from the left to the right.
    pub(super) fn foot_buttons(&self, foot: Rect) -> Vec<Rect> {
        let z = self.zoom;
        let high = height::BUTTON * z;
        let mut x = foot.right() - (space::EDGE + space::NEAR) * z;
        let mut places: Vec<_> = self
            .around
            .foot
            .iter()
            .rev()
            .map(|button| {
                let wide = parts::button_width(&Font::ui(), self.face(button), Variant::Secondary);
                x -= wide;
                let place = Rect::new(x, foot.center().y - high * 0.5, wide, high);
                x -= space::GAP * z;
                place
            })
            .collect();
        places.reverse();
        places
    }

    fn face<'a>(&self, button: &'a PageButton) -> Face<'a> {
        let face = Face::text(&button.text).at(self.body_px());
        match button.icon {
            Some(icon) => face.with_icon(icon),
            None => face,
        }
    }

    /// The room of the links below the sections of a page this high.
    pub(super) fn links_height(&self) -> f32 {
        match self.around.links.len() {
            0 => 0.0,
            links => links as f32 * self.nav_item_height() + space::INNER * 2.0 * self.zoom,
        }
    }

    pub(super) fn link_rects(&self, links: Rect) -> Vec<Rect> {
        let high = self.nav_item_height();
        let y = links.y + space::INNER * self.zoom;
        (0..self.around.links.len())
            .map(|at| Rect::new(links.x, y + at as f32 * high, links.width, high))
            .collect()
    }

    pub(super) fn scope_rects(&self, scopes: Rect) -> Vec<Rect> {
        let wide = scopes.width / self.around.scopes.len().max(1) as f32;
        (0..self.around.scopes.len())
            .map(|at| Rect::new(scopes.x + at as f32 * wide, scopes.y, wide, scopes.height))
            .collect()
    }

    /// The words that are typed into the search: where they begin, and the room for them.
    pub(super) fn search_words(&self, search: Rect) -> Rect {
        let z = self.zoom;
        let (filter, clear) = self.search_buttons(search);
        let end = clear.unwrap_or(filter).x;
        let x = search.x + SEARCH_WORDS * z;
        let found = self.found_beside(search).map_or(0.0, |(_, wide)| wide);
        Rect::new(x, search.y, (end - x - found).max(1.0), search.height)
    }

    /// How many were found, as long as there is room for it beside the words, and how wide that is.
    pub(super) fn found_beside(&self, search: Rect) -> Option<(String, f32)> {
        let whole = self.found_text();
        if whole.is_empty() {
            return None;
        }
        let wide = |said: &str| Font::ui().measure(said, self.help_px()).x + space::EDGE * self.zoom;
        let said = if wide(&whole) > search.width * 0.35 {
            self.found_count.to_string()
        } else {
            whole
        };
        let room = wide(&said);
        Some((said, room))
    }

    /// What of the head, the links and the foot is at a point.
    pub(super) fn around_at(&self, page: Rect, at: Vec2) -> Option<Chrome> {
        let among = |places: Vec<Rect>| places.iter().position(|place| place.contains(at));
        if let Some(head) = self.head(page) {
            if head.close.is_some_and(|close| close.contains(at)) {
                return Some(Chrome::Close);
            }
            if let Some(scope) = head.scopes.and_then(|scopes| among(self.scope_rects(scopes))) {
                return Some(Chrome::Scope(scope));
            }
        }
        if let Some(foot) = self.foot(page).filter(|foot| foot.contains(at)) {
            return among(self.foot_buttons(foot)).map(Chrome::Foot);
        }
        self.frame(page)
            .links
            .and_then(|links| among(self.link_rects(links)))
            .map(Chrome::Link)
    }

    /// What the program explains of its own buttons, and the full name of a scope whose label is shortened.
    pub(super) fn around_tip(&self, chrome: &Chrome, font: &Font, page: Rect) -> String {
        let of = |buttons: &[PageButton], at: usize| buttons.get(at).map(|button| button.tip.clone()).unwrap_or_default();
        match chrome {
            Chrome::Scope(at) => self.scope_tip(*at, font, page),
            Chrome::Link(at) => of(&self.around.links, *at),
            Chrome::Foot(at) => of(&self.around.foot, *at),
            _ => String::new(),
        }
    }

    fn scope_tip(&self, at: usize, font: &Font, page: Rect) -> String {
        let Some(name) = self.around.scopes.get(at) else {
            return String::new();
        };
        let Some(place) = self
            .head(page)
            .and_then(|head| head.scopes)
            .and_then(|scopes| self.scope_rects(scopes).into_iter().nth(at))
        else {
            return String::new();
        };
        let px = self.body_px();
        let pad = parts::segment_padding(place.width, px);
        let room = (place.width - pad * 2.0).max(0.0);
        if font.measure(name, px).x > room {
            name.clone()
        } else {
            String::new()
        }
    }

    pub(super) fn choose_scope(&mut self, at: usize) {
        if at < self.around.scopes.len() && at != self.around.scope {
            self.around.scope = at;
            self.events.push(SettingsEvent::Scope(at));
        }
    }

    /// The keyboard goes from the last row to the foot. False without one.
    pub(super) fn focus_foot(&mut self) -> bool {
        if self.around.foot.is_empty() {
            return false;
        }
        self.commit_editor();
        self.dropdown = None;
        self.focus = Focus::Around(Chrome::Foot(0));
        true
    }

    /// The keyboard goes from the search to the scopes. False without them.
    pub(super) fn focus_scopes(&mut self) -> bool {
        if self.around.scopes.is_empty() {
            return false;
        }
        self.focus = Focus::Around(Chrome::Scope(self.around.scope));
        true
    }

    /// The keys of the scopes and the buttons of the foot: Left and Right go along them, and a scope is chosen by that. Enter and
    /// Space press a button, Tab goes on.
    pub(super) fn around_key(&mut self, here: &Chrome, key: Key, mods: Modifiers) -> bool {
        let step = |at: usize, of: usize| match key {
            Key::Left | Key::Up => at.saturating_sub(1),
            _ => (at + 1).min(of.saturating_sub(1)),
        };
        match (key, here) {
            (Key::Escape, _) => return self.escape(),
            (Key::Left | Key::Right | Key::Up | Key::Down, Chrome::Scope(at)) => {
                let to = step(*at, self.around.scopes.len());
                self.choose_scope(to);
                self.focus = Focus::Around(Chrome::Scope(to));
            }
            (Key::Left | Key::Right, Chrome::Foot(at)) => {
                self.focus = Focus::Around(Chrome::Foot(step(*at, self.around.foot.len())));
            }
            (Key::Up, Chrome::Foot(_)) => self.focus_last_row(),
            (Key::Enter | Key::Space, Chrome::Foot(at)) => self.events.push(SettingsEvent::Foot(*at)),
            (Key::Tab, Chrome::Scope(_)) if !mods.shift => self.focus_search(),
            (Key::Tab, Chrome::Foot(0)) if mods.shift => self.focus_last_row(),
            (Key::Tab, Chrome::Foot(at)) if mods.shift => self.focus = Focus::Around(Chrome::Foot(at - 1)),
            (Key::Tab, Chrome::Foot(at)) if at + 1 < self.around.foot.len() => {
                self.focus = Focus::Around(Chrome::Foot(at + 1));
            }
            _ => return false,
        }
        true
    }

    fn focus_last_row(&mut self) {
        match self.stops_showing().last().copied() {
            Some(stop) => self.focus_stop_from(stop, true),
            None => self.focus_search(),
        }
    }

    /// The head, the links and the foot. The search is painted by the page, which has it without a head too.
    pub(super) fn paint_around(&self, ctx: &mut Paint<'_>) {
        let (font, theme, page) = (ctx.font, ctx.theme, ctx.bounds);
        let z = self.zoom;
        let px = self.body_px();
        let has_keys = |chrome: &Chrome| ctx.focused && matches!(&self.focus, Focus::Around(at) if at == chrome);
        let over = |chrome: &Chrome| self.hover_chrome.as_ref() == Some(chrome);
        let canvas = &mut *ctx.canvas;
        let ring = |canvas: &mut horizon_graphics::Canvas, area: Rect| {
            canvas.stroke_rect(area, theme.radius(corner::BUTTON), line::THIN, theme.accent);
        };
        if let Some(head) = self.head(page) {
            parts::word(
                canvas,
                parts::bold(),
                head.title,
                &resolved(&self.title),
                self.title_px(),
                theme.ink(),
            );
            if let Some(scopes) = head.scopes {
                let names: Vec<&str> = self.around.scopes.iter().map(String::as_str).collect();
                let pointed = (0..names.len()).find(|at| over(&Chrome::Scope(*at)));
                parts::segments_at(canvas, font, theme, scopes, &names, [Some(self.around.scope), pointed], px);
                if (0..names.len()).any(|at| has_keys(&Chrome::Scope(at))) {
                    ring(canvas, scopes);
                }
            }
            if let Some(close) = head.close {
                let face = Face::icon(Icon::CLOSE).at(px);
                parts::button(
                    canvas,
                    font,
                    theme,
                    close,
                    face,
                    Variant::Ghost,
                    State::over(over(&Chrome::Close)),
                );
            }
            parts::rule(canvas, theme, head.area.x, head.area.bottom() - line::THIN, head.area.width);
        }
        if let Some(links) = self.frame(page).links {
            parts::rule(canvas, theme, links.x, links.y, links.width);
            for (at, (link, place)) in self.around.links.iter().zip(self.link_rects(links)).enumerate() {
                let chrome = Chrome::Link(at);
                let is_over = over(&chrome);
                parts::row(canvas, theme, place, false, f32::from(is_over));
                let ink = if is_over { theme.ink() } else { theme.quiet() };
                let mut x = place.x + space::EDGE * z;
                if let Some(icon) = link.icon {
                    let side = icon::USUAL * z;
                    parts::sign(canvas, Rect::new(x, place.y, side, place.height), icon, side, ink);
                    x += side + space::INNER * z;
                }
                let room = Rect::new(x, place.y, (place.right() - x - space::NEAR * z).max(0.0), place.height);
                parts::word(canvas, font, room, &link.text, px, ink);
                if has_keys(&chrome) {
                    ring(canvas, place);
                }
            }
        }
        if let Some(foot) = self.foot(page) {
            parts::rule(canvas, theme, foot.x, foot.y, foot.width);
            let places = self.foot_buttons(foot);
            let x = foot.x + (space::EDGE + space::NEAR) * z;
            let end = places.first().map_or(foot.right(), |place| place.x) - space::GAP * z;
            let room = Rect::new(x, foot.y, (end - x).max(0.0), foot.height);
            let ink = match self.around.tone {
                Tone::Neutral => theme.quiet(),
                tone => theme.ink_of(tone),
            };
            parts::word(canvas, font, room, &self.around.says, self.help_px(), ink);
            for (at, (button, place)) in self.around.foot.iter().zip(places).enumerate() {
                let chrome = Chrome::Foot(at);
                let state = State::over(over(&chrome));
                parts::button(canvas, font, theme, place, self.face(button), Variant::Secondary, state);
                if has_keys(&chrome) {
                    ring(canvas, place);
                }
            }
        }
    }
}
