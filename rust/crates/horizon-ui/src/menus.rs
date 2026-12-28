mod access;
mod context;
mod pick;

pub use context::{ContextMenu, InnerMenu, MenuAnswer, MenuEntries};
pub use pick::{PickList, PickPart, PickPlaces, PickRow, PickSign};

use crate::accessibility::AccessNode;
use crate::commands::{
    MenuBarController, MenuBarModel, MenuItemModel, MenuKey, MenuKeyResult, MenuModel,
    MenuPlacement, Rect as UiRect, ShortcutRegistry, ShortcutResolve, place_popup, shown_label,
};
use crate::look::{Icon, OFF, corner, height, icon, line, parts, space, text};
use crate::skin::{SurfaceState, has_style, paint_style_on};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Widget};
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, Phase, PointerKind};

/// One action in a widget's context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextMenuEntry {
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    /// A word at its end where it has no keys, for how things stand.
    pub end: String,
    pub icon: Option<String>,
    pub enabled: bool,
    /// Why it can't be used now, said in place of the keys while it is lit.
    pub why: String,
    pub danger: bool,
    pub separator_before: bool,
    /// What is in the menu that it opens. One with entries does nothing itself.
    pub entries: Vec<ContextMenuEntry>,
}

impl ContextMenuEntry {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            end: String::new(),
            icon: None,
            enabled: true,
            why: String::new(),
            danger: false,
            separator_before: false,
            entries: Vec::new(),
        }
    }

    /// One that opens a menu of its own.
    pub fn menu(label: impl Into<String>, entries: Vec<ContextMenuEntry>) -> Self {
        Self {
            entries,
            ..Self::new("", label)
        }
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn with_end(mut self, end: impl Into<String>) -> Self {
        self.end = end.into();
        self
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Off unless `is_on`, for a reason of a few words.
    pub fn off_unless(mut self, is_on: bool, why: impl Into<String>) -> Self {
        if !is_on {
            self.enabled = false;
            self.why = why.into();
        }
        self
    }

    pub fn with_danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn with_separator_before(mut self, separator_before: bool) -> Self {
        self.separator_before = separator_before;
        self
    }
}

/// The menu of a widget while it is up, see [`Widget::context_menu_at`].
pub(crate) struct ContextPopup {
    pub owner: crate::WidgetId,
    pub menu: InnerMenu<String>,
}

/// The same entries as the rows of a menu, each with its id.
pub(crate) fn rows_of(entries: Vec<ContextMenuEntry>) -> MenuEntries<String> {
    let mut rows = MenuEntries::new();
    for entry in entries {
        if entry.separator_before {
            rows.add_separator();
        }
        let row = if entry.entries.is_empty() {
            rows.add(entry.label, entry.id)
        } else {
            rows.add_menu(entry.label, rows_of(entry.entries))
        };
        row.shortcut = entry.shortcut.unwrap_or_default();
        row.end = entry.end;
        row.icon = entry.icon.unwrap_or_default();
        row.enabled = entry.enabled;
        row.why = entry.why;
        row.is_destructive = entry.danger;
    }
    rows
}

pub(crate) fn clipboard_entries(
    selection: bool,
    editable: bool,
    copyable: bool,
) -> Vec<ContextMenuEntry> {
    let modifier = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    [
        ("cut", "Cut", 'X', editable && selection, false),
        ("copy", "Copy", 'C', copyable && selection, false),
        ("paste", "Paste", 'V', editable, false),
        ("select-all", "Select All", 'A', true, true),
    ]
    .into_iter()
    .map(|(id, label, key, enabled, separator)| {
        ContextMenuEntry::new(id, label)
            .with_shortcut(format!("{modifier}+{key}"))
            .with_enabled(enabled)
            .with_separator_before(separator)
    })
    .collect()
}

pub(crate) fn clipboard_menu_event(id: &str, point: Vec2, copied: Option<&str>) -> Option<Event> {
    use horizon_input::Modifiers;
    let key = match id {
        "cut" => Key::X,
        "copy" => Key::C,
        "select-all" => Key::A,
        "paste" => {
            let text =
                crate::platform::clipboard::read_text().or_else(|| copied.map(str::to_owned))?;
            return Some(Event {
                time: 0.0,
                event: InputEvent::Paste(text),
                modifiers: Modifiers::default(),
                mouse: point,
            });
        }
        _ => return None,
    };
    Some(Event {
        time: 0.0,
        event: InputEvent::key(key, true),
        modifiers: Modifiers {
            control: !cfg!(target_os = "macos"),
            super_key: cfg!(target_os = "macos"),
            ..Modifiers::default()
        },
        mouse: point,
    })
}

/// What a menu shows: one `&` marks the letter that chooses, two are one that is shown.
fn menu_text(authored: &str) -> String {
    shown_label(authored).0
}

fn union_rect(acc: Option<Rect>, r: Rect) -> Rect {
    match acc {
        Some(acc) => {
            let min_x = acc.x.min(r.x);
            let min_y = acc.y.min(r.y);
            Rect::new(
                min_x,
                min_y,
                acc.right().max(r.right()) - min_x,
                acc.bottom().max(r.bottom()) - min_y,
            )
        }
        None => r,
    }
}

/// How far a scroll moves a menu, 32 points for each notch of a wheel.
fn menu_scroll(scroll: &horizon_input::Scroll, viewport: Rect) -> f32 {
    match scroll.unit {
        horizon_input::ScrollUnit::Lines => scroll.delta.y * 32.0,
        _ => scroll.pixels(viewport.size()).y,
    }
}

fn rect_contains(r: Rect, p: Vec2) -> bool {
    p.x >= r.x && p.x <= r.right() && p.y >= r.y && p.y <= r.bottom()
}

fn clamp_rect_to_viewport(r: Rect, viewport: Rect) -> Rect {
    let margin = 4.0f32;
    let min_x = viewport.x + margin;
    let min_y = viewport.y + margin;
    let max_x = (viewport.right() - margin).max(min_x);
    let max_y = (viewport.bottom() - margin).max(min_y);
    let avail_w = (max_x - min_x).max(0.0);
    let avail_h = (max_y - min_y).max(0.0);
    let w = r.width.min(avail_w).max(0.0);
    let h = r.height.min(avail_h).max(0.0);
    let mut x = r.x;
    let mut y = r.y;
    if x + w > max_x {
        x = max_x - w;
    }
    if y + h > max_y {
        y = max_y - h;
    }
    if x < min_x {
        x = min_x;
    }
    if y < min_y {
        y = min_y;
    }
    Rect::new(x, y, w, h)
}

fn menu_has_icon_column(menu: &MenuModel) -> bool {
    menu.items.iter().enumerate().any(|(i, item)| {
        menu.is_item_shown(i)
            && !item.is_separator
            && (item.checked || item.dot.is_some() || (!item.icon.is_empty() && Icon::named(&item.icon).is_some()))
    })
}

/// Optically centers text vertically inside `rect` using the font's ascent/descent cap-height
/// midpoint rather than raw `line_height` (which biases labels 1-2px too low due to descenders).
fn optical_text_y(font: &Font, px: f32, rect: Rect) -> f32 {
    let asc = font.ascent(px);
    let cap = asc * 0.72;
    let baseline = rect.y + (rect.height + cap) * 0.5;
    (baseline - asc).round()
}

/// Outer padding of a popup around its inner row pills, top, bottom and sides.
const POPUP_PAD: f32 = space::TIGHT;
/// How far a popup stays from the edges of the window.
const POPUP_MARGIN: f32 = 4.0;
/// Narrowest and widest a menu gets, and the narrowest of one inside of another.
const POPUP_WIDTH: [f32; 2] = [216.0, 440.0];
const INNER_MIN_WIDTH: f32 = 150.0;
/// How high a row is, and a line that only says what the rows below it are about.
const MENU_ROW: f32 = 28.0;
const HEAD_ROW: f32 = 26.0;
/// The room at both ends of a row.
const ROW_PAD: f32 = space::GAP;
/// Where a label starts in a row, with and without a column of icons.
const TEXT_X_ICON: f32 = ROW_PAD + icon::USUAL + space::NEAR;
const TEXT_X_PLAIN: f32 = ROW_PAD;
/// Least room between a label and what stands at the end of its row.
const END_GAP: f32 = space::APART;
/// The height of the line between two parts of a menu with the room around it, and how far it stays from the ends of a row.
const SEPARATOR_SLOT: f32 = space::TIGHT * 2.0 + line::THIN;
const SEPARATOR_INSET: f32 = space::NEAR;
/// Half as wide as the dot of a menu of colors.
const DOT: f32 = 5.0;
/// How high the strip is that says there is more above or below, and how fast the menu goes there with the pointer on it.
const MORE_STRIP: f32 = 20.0;
const MORE_SPEED: f32 = 480.0;
/// The ground of a row under the pointer that can't be used now.
const OFF_LIT: f32 = 0.05;
/// The ground of a row under the pointer that destroys something.
const RISKY_LIT: f32 = 0.17;

/// The strokes of some keys as they are shown, each with a ground of its own.
fn strokes(shortcut: &str) -> Vec<String> {
    let shown = crate::display::shortcut_shown(shortcut, cfg!(target_os = "macos"));
    shown.split(' ').filter(|stroke| !stroke.is_empty()).map(str::to_owned).collect()
}

/// How wide the end of a row is without the gap before it, with its keys or a word and with the arrow of a menu.
fn end_width(font: &Font, item: &MenuItemModel, px: f32) -> f32 {
    let end = if item.shortcut.is_empty() {
        font.measure(&item.end, side(px)).x
    } else {
        let wide = |stroke: &String| parts::keys_width(font, stroke) + space::TIGHT;
        strokes(&item.shortcut).iter().map(wide).sum::<f32>() - space::TIGHT
    };
    let why = if item.enabled { 0.0 } else { font.measure(&item.why, side(px)).x };
    let arrow = match (item.submenu.is_some(), end > 0.0) {
        (true, true) => icon::ARROW + space::TIGHT,
        (true, false) => icon::ARROW,
        (false, _) => 0.0,
    };
    (end + arrow).max(why)
}

/// The size of the words at the end of a row whose label is `px` high.
fn side(px: f32) -> f32 {
    text::SIDE * px / text::NAME
}

/// A row of a menu while it is painted.
struct MenuRow<'a> {
    item: &'a MenuItemModel,
    /// The pointer or the keyboard is on it.
    is_lit: bool,
    /// Where the letter is that picks it, if the letters are shown.
    letter: Option<usize>,
}

impl MenuRow<'_> {
    fn paint(&self, c: &mut Canvas, font: &Font, t: &crate::Theme, row: Rect, text_x: f32, px: f32) {
        let item = self.item;
        let is_risky = item.is_destructive && item.enabled && self.is_lit;
        if self.is_lit {
            let fill = match (item.enabled, item.is_destructive) {
                (false, _) => t.ink().with_alpha(OFF_LIT),
                (true, true) => t.danger.with_alpha(RISKY_LIT),
                (true, false) => t.chosen(),
            };
            c.rounded_rect(row, t.radius(corner::FIELD), fill);
        }
        let strength = if item.enabled { 1.0 } else { OFF };
        let ink = if is_risky { t.wrong() } else { t.ink() };
        let quiet = if is_risky { ink } else { t.quiet() };
        let [ink, faint] = [ink, quiet].map(|ink| ink.with_alpha(ink.a * strength));
        let place = Rect::new(row.x + ROW_PAD, row.y, icon::USUAL, row.height);
        if let Some([red, green, blue]) = item.dot {
            if item.checked {
                c.circle(place.center(), DOT + line::MARK, ink);
                c.circle(place.center(), DOT + line::THIN, t.popup());
            }
            let color = Color::rgb8(red, green, blue).with_alpha(strength);
            match Icon::named(&item.icon).filter(|_| !item.icon.is_empty()) {
                Some(sign) => parts::disc(c, place, sign, color),
                None => c.circle(place.center(), DOT, color),
            }
        } else if item.checked {
            parts::sign(c, place, Icon::CHECK, icon::USUAL, t.accent.with_alpha(strength));
        } else if let Some(sign) = Icon::named(&item.icon).filter(|_| !item.icon.is_empty()) {
            parts::sign(c, place, sign, icon::USUAL, faint);
        }

        let mut end = row.right() - ROW_PAD;
        if self.is_lit && !item.enabled && !item.why.is_empty() {
            let area = Rect::new(row.x, row.y, end - row.x, row.height);
            end = parts::word_at_end(c, font, area, &item.why, side(px), quiet);
        } else {
            let mut room = 0.0;
            if item.submenu.is_some() {
                end -= icon::ARROW;
                let arrow = Rect::new(end, row.y, icon::ARROW, row.height);
                parts::sign(c, arrow, Icon::RIGHT, icon::ARROW, faint);
                room = space::TIGHT;
            }
            if !item.shortcut.is_empty() {
                for stroke in strokes(&item.shortcut).iter().rev() {
                    end = parts::keys(c, font, t, end - room, row.center().y, stroke).x;
                    room = space::TIGHT;
                }
            } else if !item.end.is_empty() {
                let its = if is_risky { ink } else { t.ink_of(item.end_tone) };
                let area = Rect::new(row.x, row.y, end - room - row.x, row.height);
                end = parts::word_at_end(c, font, area, &item.end, side(px), its.with_alpha(its.a * strength));
            }
        }

        let label = menu_text(&item.label);
        let x = row.x + text_x;
        let room = Rect::new(x, row.y, (end - space::INNER - x).max(0.0), row.height);
        let until = parts::word(c, font, room, &label, px, ink);
        if let Some(at) = self.letter {
            underline(c, font, &label, at, px, Vec2::new(x, row.center().y), until, ink);
        }
    }
}

/// The line under the letter that stands `at` a place of a label, unless the label ends before it.
#[allow(clippy::too_many_arguments)]
fn underline(c: &mut Canvas, font: &Font, label: &str, at: usize, px: f32, left_middle: Vec2, until: f32, ink: Color) {
    let Some(letter) = label.get(at..).and_then(|rest| rest.chars().next()) else {
        return;
    };
    let from = left_middle.x + font.offset_of(label, at, px);
    let wide = font.measure(letter.encode_utf8(&mut [0; 4]), px).x;
    if from + wide <= until + 0.5 {
        let base = left_middle.y - font.line_height(px) * 0.5 + font.ascent(px);
        c.fill_rect(Rect::new(from, (base + space::HAIR).round(), wide, line::THIN), ink);
    }
}

fn draw_menu_rows(
    c: &mut Canvas,
    font: &Font,
    theme: &crate::Theme,
    popup: &Popup,
    keyed: Option<usize>,
    shows_letters: bool,
    font_px: f32,
) {
    let menu = &popup.menu;
    let text_x = if menu_has_icon_column(menu) { TEXT_X_ICON } else { TEXT_X_PLAIN };
    let letters = if shows_letters { menu.letters() } else { Vec::new() };
    for (i, item) in menu.items.iter().enumerate() {
        if !menu.is_item_shown(i) {
            continue;
        }
        let Some(row) = popup.rows.get(i).copied() else {
            continue;
        };
        if item.is_separator {
            let y = (row.y + row.height * 0.5).floor();
            parts::rule(c, theme, row.x + SEPARATOR_INSET, y, row.width - SEPARATOR_INSET * 2.0);
        } else if item.is_head {
            let area = Rect::new(row.x + text_x, row.y, row.width - text_x - ROW_PAD, row.height);
            parts::word(c, font, area, &menu_text(&item.label), side(font_px), theme.quiet());
        } else {
            let says = MenuRow {
                item,
                is_lit: keyed == Some(i),
                letter: letters.get(i).copied().flatten().map(|letter| letter.at),
            };
            says.paint(c, font, theme, row, text_x, font_px);
        }
    }
}

/// One of the menus that are open, the first one or one inside of it, and where it is.
#[derive(Clone, Debug)]
struct Popup {
    menu: MenuModel,
    rect: Rect,
    rows: Vec<Rect>,
    level: usize,
    /// How much of it is out of view above and below.
    hidden: [f32; 2],
}

impl Popup {
    /// The strips at its top and its bottom that say there is more, with the way they go.
    fn strips(&self) -> impl Iterator<Item = (Rect, f32)> {
        let rect = self.rect;
        let strip = move |y: f32| Rect::new(rect.x, y, rect.width, MORE_STRIP);
        let [above, below] = self.hidden.map(|hidden| hidden > 0.5);
        let up = above.then(|| (strip(rect.y), -1.0));
        let down = below.then(|| (strip(rect.bottom() - MORE_STRIP), 1.0));
        up.into_iter().chain(down)
    }

    /// The row at a place, one that can be picked or that opens something.
    fn row_at(&self, place: Vec2) -> Option<usize> {
        if self.strips().any(|(strip, _)| rect_contains(strip, place)) {
            return None;
        }
        let is_it = |at: &usize| self.menu.items[*at].is_row() && rect_contains(self.rows[*at], place);
        (0..self.menu.items.len().min(self.rows.len())).find(is_it)
    }
}

fn to_ui_rect(r: Rect) -> UiRect {
    // Command placement uses Y-up. Reflect the entire interval, including the frame.
    UiRect::new(r.x, -r.bottom(), r.right(), -r.y)
}

fn from_ui_rect(r: UiRect) -> Rect {
    Rect::new(
        r.min_x,
        -r.max_y,
        (r.max_x - r.min_x).max(0.0),
        (r.max_y - r.min_y).max(0.0),
    )
}

fn key_to_menu_key(key: Key) -> Option<MenuKey> {
    match key {
        Key::Up => Some(MenuKey::Up),
        Key::Down => Some(MenuKey::Down),
        Key::Left => Some(MenuKey::Left),
        Key::Right => Some(MenuKey::Right),
        Key::Home | Key::PageUp => Some(MenuKey::Home),
        Key::End | Key::PageDown => Some(MenuKey::End),
        Key::Enter | Key::KeypadEnter | Key::Space => Some(MenuKey::Enter),
        Key::Escape => Some(MenuKey::Escape),
        Key::A => Some(MenuKey::Letter('a')),
        Key::B => Some(MenuKey::Letter('b')),
        Key::C => Some(MenuKey::Letter('c')),
        Key::D => Some(MenuKey::Letter('d')),
        Key::E => Some(MenuKey::Letter('e')),
        Key::F => Some(MenuKey::Letter('f')),
        Key::G => Some(MenuKey::Letter('g')),
        Key::H => Some(MenuKey::Letter('h')),
        Key::I => Some(MenuKey::Letter('i')),
        Key::J => Some(MenuKey::Letter('j')),
        Key::K => Some(MenuKey::Letter('k')),
        Key::L => Some(MenuKey::Letter('l')),
        Key::M => Some(MenuKey::Letter('m')),
        Key::N => Some(MenuKey::Letter('n')),
        Key::O => Some(MenuKey::Letter('o')),
        Key::P => Some(MenuKey::Letter('p')),
        Key::Q => Some(MenuKey::Letter('q')),
        Key::R => Some(MenuKey::Letter('r')),
        Key::S => Some(MenuKey::Letter('s')),
        Key::T => Some(MenuKey::Letter('t')),
        Key::U => Some(MenuKey::Letter('u')),
        Key::V => Some(MenuKey::Letter('v')),
        Key::W => Some(MenuKey::Letter('w')),
        Key::X => Some(MenuKey::Letter('x')),
        Key::Y => Some(MenuKey::Letter('y')),
        Key::Z => Some(MenuKey::Letter('z')),
        _ => None,
    }
}

/// Simple menu-bar widget with popup menus and nested submenus.
pub struct MenuBar {
    popup_font: Font,
    controller: MenuBarController,
    shortcuts: ShortcutRegistry,
    row_h: f32,
    font_px: f32,
    text_scale: f32,
    hovered_title: Option<usize>,
    /// All menus are in one button, however much room there is.
    is_compact: bool,
    /// Alt with a letter opens a menu. Off where such keys mean something else, as in a terminal.
    takes_letters: bool,
    text_focus: bool,
    chord_hint: Option<ChordHint>,
    last_shortcut: Option<(u64, Key)>,
    /// Which menu the entrance animation is of, and how far along it is (seconds).
    popup_open: Option<usize>,
    popup_age: f32,
    /// How far down each menu is that is higher than the window, the first one and those inside of it.
    popup_scroll: Vec<f32>,
    /// The pointer is on a strip with more behind it: of which menu, and the way it goes.
    pull: Option<(usize, f32)>,
    /// Where the pointer was before, to see where it is going.
    last_pointer: Option<Vec2>,
    /// The pointer crosses other rows on its way to the menu inside: where it is, and how long that menu waits for it.
    on_the_way: Option<(Vec2, f32)>,
    /// What was painted last, and what is going (with how far it has gone) after the menu was put away.
    last_painted: std::cell::RefCell<Option<MenuSnapshot>>,
    closing: Option<MenuSnapshot>,
    closing_age: f32,
    /// When true, skips filling the bar background so an embedded titlebar menu never covers chrome.
    transparent_background: bool,
    /// The place the first menu comes up at, for a [`ContextMenu`], which has no title.
    stands_at: Option<Rect>,
}

/// How long a dropdown takes to fade and scale in (`MotionTokens::FAST`).
const POPUP_TIME: f32 = crate::motion::MotionTokens::DEFAULT.fast;

/// How long a popup takes to go, quicker than it comes (C# `UIDrawList.EXIT_TIME`).
const POPUP_EXIT_TIME: f32 = 0.12;

/// Opacity and vertical offset of a popup `age` seconds into its exit: faded out and slid 6px back up the way it came.
fn popup_exit(age: f32) -> (f32, f32) {
    let t = (age / POPUP_EXIT_TIME).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    (1.0 - eased, -6.0 * eased)
}

/// The popups of a menu as they were last painted, kept to paint them going once they are put away.
#[derive(Clone, Debug)]
struct MenuSnapshot {
    stack: Vec<Popup>,
    keyed: Vec<Option<usize>>,
    shows_letters: bool,
}

/// How long a menu that is open waits for the pointer that is on its way to it, in seconds.
const WAIT_FOR_POINTER: f32 = 0.3;

/// Whether the pointer goes from one place to another toward a menu that stands beside: inside of the triangle between where it
/// was and the near edge of that menu.
fn goes_toward(from: Vec2, to: Vec2, menu: Rect) -> bool {
    let near = if menu.x >= from.x { menu.x } else { menu.right() };
    let [way, whole] = [to.x - from.x, near - from.x];
    if way == 0.0 || way.signum() != whole.signum() || whole.abs() < 1.0 {
        return false;
    }
    let along = (way / whole).min(1.0);
    let [top, bottom] = [menu.y, menu.bottom()].map(|edge| from.y + (edge - from.y) * along);
    (top - 1.0..=bottom + 1.0).contains(&to.y)
}

/// How wide the button is for the menus there is no room for.
const MORE_WIDTH: f32 = 34.0;
/// With room for fewer titles than this, all menus go into that button.
const FEWEST_TITLES: usize = 3;

/// Opacity, scale, and vertical offset of a popup `age` seconds into its entrance (`0.96 -> 1.0` over `140ms`).
fn popup_entrance(age: f32) -> (f32, f32, f32) {
    let t = (age / POPUP_TIME).clamp(0.0, 1.0);
    let e = crate::motion::ease_enter(t);
    (e, 0.96 + 0.04 * e, -(1.0 - e) * 4.0)
}

/// What the shortcut overlay says while a chord waits for its second key, or after it missed.
#[derive(Clone, Debug)]
struct ChordHint {
    text: String,
    missed: bool,
    age: f32,
}

impl ChordHint {
    /// How long a chord waits for its second key before the overlay gives up on it.
    const WAIT: f32 = 2.0;
    /// How long the overlay says a chord was no command's.
    const MISSED: f32 = 1.5;
}

/// Whether a key types a character when no modifier but shift is down, so a shortcut on it
/// would swallow what a text control is being typed.
fn types_text(key: Key) -> bool {
    !matches!(
        key,
        Key::Escape
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Insert
            | Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
            | Key::Menu
            | Key::Unknown
    ) && !key.is_modifier()
}

impl MenuBar {
    /// Make the bar's text, its rows and the rows of its menus bigger or smaller by a factor of the
    /// default (1.0). Zero, a negative or a number that is not finite is the default again.
    pub fn set_text_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.text_scale = scale;
        self.font_px = text::NAME * scale;
        self.row_h = 28.0 * scale;
    }

    /// The factor of the default text size the bar is set to.
    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Whether one of its menus is open.
    pub fn is_open(&self) -> bool {
        self.controller.state.is_open()
    }

    /// Skip painting the bar's background fill (e.g. when embedded inside a `TitleBar`).
    #[must_use]
    pub fn with_transparent_background(mut self, transparent: bool) -> Self {
        self.transparent_background = transparent;
        self
    }

    /// Set whether to skip painting the bar's background fill.
    pub fn set_transparent_background(&mut self, transparent: bool) {
        self.transparent_background = transparent;
    }

    /// Whether the bar skips painting its background fill.
    #[must_use]
    pub fn is_transparent_background(&self) -> bool {
        self.transparent_background
    }

    pub fn new() -> Self {
        Self {
            popup_font: Font::inter(),
            controller: MenuBarController::new(MenuBarModel::default()),
            shortcuts: ShortcutRegistry::new(),
            row_h: 28.0,
            font_px: text::NAME,
            text_scale: 1.0,
            hovered_title: None,
            is_compact: false,
            takes_letters: true,
            text_focus: false,
            chord_hint: None,
            last_shortcut: None,
            popup_open: None,
            popup_age: POPUP_TIME,
            popup_scroll: Vec::new(),
            pull: None,
            last_pointer: None,
            on_the_way: None,
            last_painted: std::cell::RefCell::new(None),
            closing: None,
            closing_age: POPUP_EXIT_TIME,
            transparent_background: false,
            stands_at: None,
        }
    }

    pub fn add_menu(&mut self, menu: MenuModel) {
        self.controller.model.menus.push(menu);
    }

    /// All menus at once. One that is open stays open, with what it says now.
    pub fn set_menus(&mut self, menus: Vec<MenuModel>) {
        let fold = self.controller.model.fold;
        self.controller.set_model(MenuBarModel { menus, fold });
    }

    /// The menus from the left, with or without room for their titles.
    #[must_use]
    pub fn menus(&self) -> &[MenuModel] {
        &self.controller.model.menus
    }

    /// Puts all menus into one button, however much room there is.
    pub fn set_compact(&mut self, is_compact: bool) {
        self.is_compact = is_compact;
    }

    #[must_use]
    pub const fn is_compact(&self) -> bool {
        self.is_compact
    }

    /// Whether Alt with a letter opens a menu, which it does unless this is turned off. Alt alone always goes to the bar.
    pub fn set_takes_letters(&mut self, takes_letters: bool) {
        self.takes_letters = takes_letters;
    }

    /// Puts away what is open.
    pub fn close(&mut self) {
        self.controller.close();
        self.on_the_way = None;
        self.pull = None;
    }

    pub fn add_menu_title(&mut self, title: impl Into<String>) -> usize {
        self.controller.model.menus.push(MenuModel::new(title));
        self.controller.model.menus.len() - 1
    }

    pub fn add_item_action(
        &mut self,
        menu_index: usize,
        label: impl Into<String>,
        command_id: u64,
        shortcut: impl Into<String>,
    ) -> bool {
        let Some(menu) = self.controller.model.menus.get_mut(menu_index) else {
            return false;
        };
        let mut item = MenuItemModel::action(command_id, label);
        item.shortcut = shortcut.into();
        menu.add_item(item);
        true
    }

    pub fn add_separator(&mut self, menu_index: usize) -> bool {
        let Some(menu) = self.controller.model.menus.get_mut(menu_index) else {
            return false;
        };
        menu.add_separator();
        true
    }

    pub fn add_check_item(
        &mut self,
        menu_index: usize,
        label: impl Into<String>,
        command_id: u64,
        checked: bool,
        shortcut: impl Into<String>,
    ) -> bool {
        let Some(menu) = self.controller.model.menus.get_mut(menu_index) else {
            return false;
        };
        let mut item = MenuItemModel::action(command_id, label);
        item.checked = checked;
        item.shortcut = shortcut.into();
        menu.add_item(item);
        true
    }

    pub fn add_nested_menu(&mut self, menu_index: usize, submenu: MenuModel) -> bool {
        let Some(menu) = self.controller.model.menus.get_mut(menu_index) else {
            return false;
        };
        menu.add_item(MenuItemModel::submenu(submenu.title.clone(), submenu));
        true
    }

    pub fn menu_mut(&mut self, index: usize) -> Option<&mut MenuModel> {
        self.controller.model.menus.get_mut(index)
    }

    /// How wide a title written `px` pixels high is on the bar.
    #[must_use]
    pub fn title_width(font: &Font, title: &str, px: f32) -> f32 {
        font.measure(title, px).x + space::INNER * 2.0 * px / text::NAME
    }

    /// The visible menus with the width of their titles, from the left.
    fn title_widths(&self, font: &Font) -> Vec<(usize, f32)> {
        let model = &self.controller.model;
        let width = |menu: usize| Self::title_width(font, &menu_text(&model.menus[menu].title), self.font_px);
        model.visible_menus().into_iter().map(|menu| (menu, width(menu))).collect()
    }

    /// Intrinsic width needed to show all visible menu titles (no folding).
    pub fn ideal_width(&self, font: &Font) -> f32 {
        if self.is_compact {
            return MORE_WIDTH;
        }
        self.title_widths(font).iter().map(|(_, width)| width).sum()
    }

    /// How much of `room` the bar takes: up to the last title that fits and the button for the other menus.
    #[must_use]
    pub fn width_in(&self, font: &Font, room: f32) -> f32 {
        match self.fold_in(font, room) {
            Some(fold) => self.title_widths(font).iter().take(fold).map(|(_, width)| width).sum::<f32>() + MORE_WIDTH,
            None => self.ideal_width(font),
        }
    }

    /// How many menus have a title with `room` for all of them, `None` if it is enough for every one.
    fn fold_in(&self, font: &Font, room: f32) -> Option<usize> {
        if self.is_compact {
            return Some(0);
        }
        let widths = self.title_widths(font);
        if self.stands_at.is_some() || widths.iter().map(|(_, width)| width).sum::<f32>() <= room + 0.5 {
            return None;
        }
        let mut used = MORE_WIDTH;
        let fits = widths.iter().take_while(|(_, width)| {
            used += width;
            used <= room
        });
        Some(fits.count()).map(|fits| if fits < FEWEST_TITLES { 0 } else { fits })
    }

    /// Number of visible top-level menus (max fold = all visible menus can collapse into overflow).
    pub fn max_fold_count(&self) -> usize {
        self.controller.model.visible_menus().len()
    }

    /// How many visible menus would be folded (hidden into overflow) for `available_width`.
    pub fn folded_count_for_width(&self, font: &Font, available_width: f32) -> usize {
        let fold = self.fold_in(font, available_width);
        fold.map_or(0, |fold| self.max_fold_count() - fold)
    }

    /// Install both the live availability snapshot and its keyboard bindings.
    pub fn set_commands(
        &mut self,
        registry: &crate::commands::CommandRegistry,
        enabled: impl FnMut(u64) -> bool,
        checked: impl FnMut(u64) -> bool,
        visible: impl FnMut(u64) -> bool,
    ) {
        self.controller =
            MenuBarController::new(registry.build_menu_bar(enabled, checked, visible));
        self.shortcuts = registry.shortcuts().clone();
        self.shortcuts.clear_pending();
        self.chord_hint = None;
        self.last_shortcut = None;
    }
    pub fn shortcuts_mut(&mut self) -> &mut ShortcutRegistry {
        &mut self.shortcuts
    }

    /// Opens a menu for the keyboard, with its first row lit and the letters shown.
    pub fn open_menu(&mut self, index: usize) -> bool {
        self.popup_scroll.clear();
        self.controller.open_with_keys(index)
    }

    /// Opens a menu for the pointer: no row is lit until the pointer is over one or a key moves the highlight
    /// (the keyboard's [`open_menu`](Self::open_menu) lights the first).
    fn open_menu_pointer(&mut self, index: usize) -> bool {
        self.popup_scroll.clear();
        self.controller.open(index)
    }

    fn title_rects(&self, bounds: Rect, font: &Font) -> Vec<(usize, Rect)> {
        if let Some(place) = self.stands_at {
            return vec![(0, place)];
        }
        let mut x = bounds.x;
        let mut place = |menu: usize, width: f32| {
            let title = Rect::new(x, bounds.y, width, bounds.height.max(self.row_h));
            x = title.right();
            (menu, title)
        };
        let widths = self.title_widths(font);
        let fold = self.fold_in(font, bounds.width);
        let titles = widths.into_iter().take(fold.unwrap_or(usize::MAX));
        let mut titles: Vec<_> = titles.map(|(menu, width)| place(menu, width)).collect();
        if fold.is_some() {
            titles.push(place(self.controller.model.more(), MORE_WIDTH));
        }
        titles
    }

    fn layout_popup(&self, menu: MenuModel, anchor: Rect, viewport: Rect, level: usize, parent: Rect) -> Popup {
        let scaled = |high: f32| high * self.text_scale;
        let text_x = if menu_has_icon_column(&menu) { TEXT_X_ICON } else { TEXT_X_PLAIN };
        let mut w = if level == 0 { POPUP_WIDTH[0] } else { INNER_MIN_WIDTH };
        let mut heights = Vec::with_capacity(menu.items.len());
        for (i, item) in menu.items.iter().enumerate() {
            heights.push(if !menu.is_item_shown(i) {
                0.0
            } else if item.is_separator {
                SEPARATOR_SLOT
            } else {
                let px = if item.is_head { side(self.font_px) } else { self.font_px };
                let label = self.popup_font.measure(&menu_text(&item.label), px).x;
                let end = end_width(&self.popup_font, item, self.font_px);
                let end = if end > 0.0 { END_GAP + end } else { 0.0 };
                w = w.max(text_x + label + end + ROW_PAD + POPUP_PAD * 2.0);
                scaled(if item.is_head { HEAD_ROW } else { MENU_ROW })
            });
        }
        let h = heights.iter().sum::<f32>() + POPUP_PAD * 2.0;

        let whole = viewport.height - POPUP_MARGIN * 2.0;
        let below = viewport.bottom() - POPUP_MARGIN - anchor.bottom();
        let above = anchor.y - viewport.y - POPUP_MARGIN;
        let (placement, room) = if level > 0 {
            (MenuPlacement::BesideItem, whole)
        } else if h <= below {
            (MenuPlacement::Below, whole)
        } else if anchor.height <= 0.0 {
            // At a point there is nothing it could cover.
            (MenuPlacement::Above, whole)
        } else if above > below {
            (MenuPlacement::Above, above)
        } else {
            (MenuPlacement::Below, below)
        };
        let shown_h = h.min(room.max(scaled(MENU_ROW) + MORE_STRIP * 2.0));
        let placed = place_popup(
            placement,
            w.min(POPUP_WIDTH[1]),
            shown_h,
            to_ui_rect(anchor),
            to_ui_rect(parent),
            to_ui_rect(viewport),
            POPUP_MARGIN,
        );
        let rect = clamp_rect_to_viewport(from_ui_rect(placed), viewport);
        let outside = (h - rect.height).max(0.0);
        let scroll = self.popup_scroll.get(level).copied().unwrap_or(0.0).clamp(0.0, outside);
        let mut y = rect.y + POPUP_PAD - scroll;
        let row = |height: f32| {
            let row = Rect::new(rect.x + POPUP_PAD, y, rect.width - POPUP_PAD * 2.0, height);
            y += height;
            if height > 0.0 { row } else { Rect::ZERO }
        };
        Popup {
            rows: heights.into_iter().map(row).collect(),
            menu,
            rect,
            level,
            hidden: [scroll, outside - scroll],
        }
    }

    fn compute_popup_stack(&self, bounds: Rect, viewport: Rect, font: &Font) -> Vec<Popup> {
        let mut out: Vec<Popup> = Vec::new();
        let Some(open) = self.controller.state.open else {
            return out;
        };
        let Some(root) = self.controller.model.menu(open) else {
            return out;
        };
        let titles = self.title_rects(bounds, font);
        let anchor = titles
            .iter()
            .find(|(i, _)| *i == open)
            .map(|(_, r)| *r)
            .unwrap_or(Rect::new(bounds.x, bounds.bottom(), 120.0, bounds.height));
        out.push(self.layout_popup(root.into_owned(), anchor, viewport, 0, Rect::default()));
        for &row in &self.controller.panel.active_path {
            let outer = &out[out.len() - 1];
            let Some(inner) = outer.menu.items.get(row).and_then(|item| item.submenu.clone()) else {
                break;
            };
            let inner = self.layout_popup(inner, outer.rows[row], viewport, out.len(), outer.rect);
            out.push(inner);
        }
        out
    }

    /// Moves the highlight to the row of the open popups the pointer is over, and opens the menu of that row. One that is
    /// open already stays for a moment while the pointer is on its way to it across the rows between.
    fn hover_popup_row(&mut self, pos: Vec2, ctx: &mut EventCtx) {
        let from = self.last_pointer.replace(pos);
        self.on_the_way = None;
        let stack = self.compute_popup_stack(ctx.bounds, ctx.viewport, &ctx.font);
        let under = stack.iter().rev().find(|popup| rect_contains(popup.rect, pos));
        let pull = under.and_then(|popup| {
            let (_, way) = popup.strips().find(|(strip, _)| rect_contains(*strip, pos))?;
            Some((popup.level, way))
        });
        if std::mem::replace(&mut self.pull, pull) != pull {
            ctx.redraw();
        }
        let Some((popup, row)) = under.and_then(|popup| Some((popup, popup.row_at(pos)?))) else {
            return;
        };
        let panel = &self.controller.panel;
        let keyed = panel.keyed.get(popup.level).copied().flatten();
        let inner = stack.get(popup.level + 1);
        if keyed == Some(row) && (inner.is_some() || popup.menu.items[row].submenu.is_none()) {
            return;
        }
        if let (Some(from), Some(inner)) = (from, inner)
            && goes_toward(from, pos, inner.rect)
        {
            self.on_the_way = Some((pos, WAIT_FOR_POINTER));
            ctx.redraw();
            return;
        }
        self.light(popup, row);
        ctx.redraw();
    }

    /// Lights a row of an open menu and opens the menu that it has.
    fn light(&mut self, popup: &Popup, row: usize) {
        let panel = &mut self.controller.panel;
        panel.active_path.truncate(popup.level);
        panel.keyed.truncate(popup.level);
        panel.keyed.resize(popup.level, None);
        let item = &popup.menu.items[row];
        if item.enabled && item.submenu.is_some() {
            self.popup_scroll.truncate(popup.level + 1);
            panel.enter(row);
        } else {
            panel.keyed.push(Some(row));
        }
    }

    /// Moves a menu that is higher than the window. Says whether it did.
    fn scroll_popup(&mut self, stack: &[Popup], level: usize, by: f32) -> bool {
        let Some(popup) = stack.get(level) else {
            return false;
        };
        let [above, below] = popup.hidden;
        let to = (above + by).clamp(0.0, above + below);
        if self.popup_scroll.len() <= level {
            self.popup_scroll.resize(level + 1, 0.0);
        }
        self.popup_scroll[level] = to;
        (to - above).abs() > 0.01
    }

    /// Brings the row the keyboard is on into view.
    fn show_keyed(&mut self, ctx: &EventCtx) {
        let stack = self.compute_popup_stack(ctx.bounds, ctx.viewport, &ctx.font);
        let Some(popup) = stack.last() else {
            return;
        };
        let keyed = self.controller.panel.keyed.get(popup.level).copied().flatten();
        let Some(row) = keyed.and_then(|row| popup.rows.get(row)) else {
            return;
        };
        let above = row.y - (popup.rect.y + MORE_STRIP);
        let below = row.bottom() - (popup.rect.bottom() - MORE_STRIP);
        let by = if above < 0.0 { above } else { below.max(0.0) };
        self.scroll_popup(&stack, popup.level, by);
    }

    /// Takes a press on a row of an open menu.
    fn pick(&mut self, popup: &Popup, row: usize, ctx: &mut EventCtx) {
        self.light(popup, row);
        let item = &popup.menu.items[row];
        if item.can_pick()
            && let Some(id) = item.id
        {
            ctx.emit(Action::Command(id));
            self.leave(ctx);
        }
        ctx.redraw();
    }

    /// Closes the menus, and gives the keyboard back to who had it before.
    fn leave(&mut self, ctx: &mut EventCtx) {
        self.close();
        ctx.release();
        if self.stands_at.is_none() {
            ctx.hand_back_focus();
        }
        ctx.redraw();
    }

    /// Alt alone goes to the bar and back, and with a letter it opens a menu.
    fn handle_alt(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let InputEvent::Key { key, down, repeat } = event.event else {
            return false;
        };
        let state = &self.controller.state;
        if key == Key::AltLeft && !down {
            if state.armed || state.is_open() {
                self.leave(ctx);
            } else if self.controller.arm() {
                ctx.focus();
                ctx.redraw();
            }
            return true;
        }
        let held = event.modifiers;
        if !down || repeat || !held.alt || held.control || held.shift || held.super_key {
            return false;
        }
        let Some(MenuKey::Letter(letter)) = key_to_menu_key(key).filter(|_| self.takes_letters) else {
            return false;
        };
        let Some(menu) = self.controller.menu_for_letter(letter) else {
            return false;
        };
        self.open_menu(menu);
        // The pointer isn't captured. No button is held that would let go of it again, and Escape would only do that.
        ctx.focus();
        ctx.redraw();
        true
    }

    /// Tells the bar whether a text control has the keyboard. While one does, only the shortcuts
    /// bound to work while typing go off, the way C# keeps `Ctrl+Z` for the text box.
    pub fn set_text_focus(&mut self, typing: bool) {
        self.text_focus = typing;
    }

    /// The first key of a chord the bar waits for the second of, as the menus write it.
    #[must_use]
    pub fn pending_chord(&self) -> Option<String> {
        self.shortcuts
            .pending()
            .map(crate::commands::format_key_stroke)
    }

    /// Resolves a key press against the menu shortcuts for the host, whatever has the keyboard,
    /// once per press. Returns whether the bar took it, in which case the event is consumed.
    /// Typed text isn't taken: a key that types a character without Ctrl or Alt only matches
    /// shortcuts bound to work while typing. Repeats of a held key do nothing.
    pub fn route_shortcut(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        self.handle_shortcut(event, ctx)
    }

    fn handle_shortcut(&mut self, e: &Event, ctx: &mut EventCtx) -> bool {
        let InputEvent::Key { key, down, repeat } = e.event else {
            return false;
        };
        if !down || repeat || key.is_modifier() {
            return false;
        }
        // The press already went off through the host's shortcut pass, don't go off twice
        let stamp = (e.time.to_bits(), key);
        if self.last_shortcut == Some(stamp) {
            return false;
        }
        let mods = e.modifiers;
        let stroke = crate::commands::KeyStroke::pressed(key, mods);
        let typed = !stroke.control && !stroke.alt && !stroke.raw_control && types_text(key);
        let typing = self.text_focus || ctx.text_focus || typed;
        // A plain typed key can't start a chord or be a shortcut unless it says so; the registry
        // enforces that with `typing`, and a pending chord still reads its second key
        let resolve = self.shortcuts.resolve(stroke, typing, e.time, |id| {
            self.controller.model.can_pick(id)
        });
        let handled = match resolve {
            ShortcutResolve::Command(id) => {
                self.chord_hint = None;
                ctx.emit(Action::Command(id));
                true
            }
            ShortcutResolve::Pending(first) => {
                self.chord_hint = Some(ChordHint {
                    text: format!("{} …", crate::commands::format_key_stroke(first)),
                    missed: false,
                    age: 0.0,
                });
                true
            }
            ShortcutResolve::ChordMissed { first, second } => {
                self.chord_hint = Some(ChordHint {
                    text: format!(
                        "{} {} is not a command",
                        crate::commands::format_key_stroke(first),
                        crate::commands::format_key_stroke(second)
                    ),
                    missed: true,
                    age: 0.0,
                });
                true
            }
            ShortcutResolve::None => {
                // Escape (or a key that ends a wait) puts the overlay away
                self.chord_hint = self.chord_hint.take().filter(|h| h.missed);
                false
            }
        };
        if handled {
            self.last_shortcut = Some(stamp);
            ctx.consume();
            ctx.redraw();
        }
        handled
    }

    /// Where the shortcut overlay is, along the bottom middle of `viewport`.
    fn hint_rect(&self, viewport: Rect, font: &Font) -> Option<Rect> {
        let hint = self.chord_hint.as_ref()?;
        let w = font.measure(&hint.text, text::NAME).x + space::EDGE * 2.0;
        let h = height::BUTTON;
        Some(Rect::new(
            viewport.x + (viewport.width - w) * 0.5,
            viewport.bottom() - h - 24.0,
            w,
            h,
        ))
    }

    fn draw_popup(&self, paint: &mut Paint<'_>, popup: &Popup, keyed: Option<usize>, shows_letters: bool) {
        let c = &mut *paint.canvas;
        let theme = paint.theme;
        paint_popup_surface(c, popup.rect, theme);
        let inner = popup.rect.inset(horizon_core::Insets::new(0.0, POPUP_PAD, 0.0, POPUP_PAD));
        c.clipped(inner, |c| {
            draw_menu_rows(c, paint.font, theme, popup, keyed, shows_letters, self.font_px);
        });
        for (strip, way) in popup.strips() {
            let is_lit = self.pull == Some((popup.level, way));
            let ink = if is_lit { theme.ink() } else { theme.quiet() };
            let sign = if way < 0.0 { Icon::UP } else { Icon::DOWN };
            let ground = strip.inset(horizon_core::Insets::all(line::THIN));
            c.rounded_rect(ground, theme.popup_radius(corner::FLOAT) - line::THIN, theme.popup());
            parts::sign(c, strip, sign, icon::ARROW, ink);
        }
    }
}

/// What a popup menu sits on: the skin's `menu` style with the `menu_gutter` ramp in the 24 pixel strip along its left
/// (C# `MenuPanel.Paint`) when the skin has one, else what everything has that opens over the rest.
fn paint_popup_surface(c: &mut Canvas, rect: Rect, theme: &crate::Theme) {
    if has_style("menu")
        && paint_style_on(
            c,
            "menu",
            SurfaceState::Normal,
            rect,
            Color::WHITE,
            None,
            false,
        )
    {
        let inset = Rect::new(
            rect.x + 2.0,
            rect.y + 2.0,
            (rect.width - 4.0).max(0.0),
            (rect.height - 4.0).max(0.0),
        );
        let divider = (inset.x + 24.0).min(inset.right());
        let gutter = Rect::new(inset.x, inset.y, divider - inset.x, inset.height);
        paint_style_on(
            c,
            "menu_gutter",
            SurfaceState::Normal,
            gutter,
            Color::WHITE,
            None,
            true,
        );
        return;
    }
    parts::popup(c, theme, rect);
}

impl Default for MenuBar {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for MenuBar {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.bar_node(bounds))
    }

    fn prepare_measure(&mut self, font: &Font) -> bool {
        if self.popup_font.id() == font.id() {
            return false;
        }
        self.popup_font = font.clone();
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.controller.state.open.is_some() || bounds.contains(point) {
            return Some(Cursor::Pointer);
        }
        None
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let ideal = self.ideal_width(font);
        let has_room = !available.x.is_finite() || available.x <= 0.0 || available.x >= ideal;
        Vec2::new(if has_room { ideal } else { available.x }, self.row_h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let c = &mut *ctx.canvas;
        if !self.transparent_background {
            c.fill_rect(ctx.bounds, ctx.theme.panel());
        }
        // No full-width bottom border line under the menu titles (unified titlebar chrome).
        let state = &self.controller.state;
        let more = self.controller.model.more();
        let by_keyboard = state.armed || (state.is_open() && self.controller.panel.shows_letters);
        let letters = if by_keyboard { self.controller.model.title_letters() } else { Vec::new() };
        for (i, full) in self.title_rects(ctx.bounds, ctx.font) {
            // C#: a compact 24px pill centred in the bar, 2px apart, never the whole bar height.
            let pill_h = 24.0f32.min(full.height);
            let r = Rect::new(
                full.x + 1.0,
                (full.y + (full.height - pill_h) * 0.5).round(),
                (full.width - 2.0).max(0.0),
                pill_h,
            );
            let is_open = state.open == Some(i);
            let is_keyed = by_keyboard && (is_open || (state.armed && state.hot == i));
            let radius = ctx.theme.radius(corner::FIELD);
            if is_open || is_keyed || (ctx.hovered && self.hovered_title == Some(i)) {
                // The open menu's title is the picked one, the one under the pointer lights up
                let look = if is_open { SurfaceState::Selected } else { SurfaceState::Hover };
                if !(has_style("selection")
                    && paint_style_on(c, "selection", look, r, Color::WHITE, None, false))
                {
                    c.rounded_rect(r, radius, ctx.theme.filled());
                }
            }
            if is_keyed {
                parts::ring(c, ctx.theme, r, radius);
            }
            let ink = ctx.theme.ink();
            if i == more {
                if self.is_compact || self.controller.model.fold == Some(0) {
                    parts::codicon(c, r, "menu", icon::USUAL, ink);
                } else {
                    parts::sign(c, r, Icon::MORE, icon::USUAL, ink);
                }
                continue;
            }
            let title = menu_text(&self.controller.model.menus[i].title);
            let tw = ctx.font.measure(&title, self.font_px).x;
            let at = Vec2::new(
                (r.x + (r.width - tw) * 0.5).round(),
                optical_text_y(ctx.font, self.font_px, r),
            );
            c.text(ctx.font, &title, at, self.font_px, ink);
            let letter = letters.iter().find(|(menu, _)| *menu == i).and_then(|(_, letter)| *letter);
            if let Some(letter) = letter {
                let middle = at.y + ctx.font.line_height(self.font_px) * 0.5;
                underline(c, ctx.font, &title, letter.at, self.font_px, Vec2::new(at.x, middle), at.x + tw, ink);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        let viewport = ctx.viewport;
        self.controller.set_fold(self.fold_in(&ctx.font, bounds.width));
        match &event.event {
            InputEvent::Scroll(scroll) if self.controller.state.is_open() => {
                let step = -menu_scroll(scroll, viewport);
                let stack = self.compute_popup_stack(bounds, viewport, &ctx.font);
                let under = stack.iter().rev().find(|popup| rect_contains(popup.rect, event.mouse));
                let level = under.map_or(stack.len().saturating_sub(1), |popup| popup.level);
                if self.scroll_popup(&stack, level, step) {
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Pointer(p) => {
                if p.kind != PointerKind::Mouse
                    && p.kind != PointerKind::Pen
                    && p.kind != PointerKind::Touch
                {
                    return;
                }
                let pos = p.position;
                if p.phase == Phase::Move {
                    let titles = self.title_rects(bounds, &ctx.font);
                    self.hovered_title = titles
                        .iter()
                        .find(|(_, r)| rect_contains(*r, pos))
                        .map(|(i, _)| *i);
                    if self.controller.state.is_open() {
                        if let Some(i) = self.hovered_title
                            && self.controller.state.open != Some(i)
                        {
                            let _ = self.open_menu_pointer(i);
                            ctx.redraw();
                        }
                        self.hover_popup_row(pos, ctx);
                    }
                }
                if p.phase == Phase::Down {
                    let titles = self.title_rects(bounds, &ctx.font);
                    if let Some((i, _)) = titles.into_iter().find(|(_, r)| rect_contains(*r, pos)) {
                        ctx.consume();
                        if self.controller.state.open == Some(i) {
                            self.leave(ctx);
                        } else if self.open_menu_pointer(i) {
                            self.last_pointer = Some(pos);
                            ctx.focus();
                            ctx.capture();
                        }
                        ctx.redraw();
                        return;
                    }
                    if self.controller.state.is_open() {
                        ctx.consume();
                        let stack = self.compute_popup_stack(bounds, viewport, &ctx.font);
                        match stack.iter().rev().find(|popup| rect_contains(popup.rect, pos)) {
                            Some(popup) => {
                                if let Some(row) = popup.row_at(pos) {
                                    self.pick(popup, row, ctx);
                                }
                            }
                            None => {
                                self.hovered_title = None;
                                self.leave(ctx);
                            }
                        }
                    }
                }
                if p.phase == Phase::Cancel && self.hovered_title.take().is_some() {
                    ctx.redraw();
                }
            }
            // Another window is in front, or something else has the keyboard now.
            InputEvent::Focus(false) if self.controller.state.is_open() || self.controller.state.armed => {
                self.close();
                ctx.release();
                ctx.redraw();
            }
            InputEvent::Key { key, down: true, .. } => {
                // Shortcut/chord handling (global-ish within focused widget).
                if self.handle_shortcut(event, ctx) {
                    return;
                }
                let was_open = self.controller.state.open;
                if was_open.is_none() && !self.controller.state.armed {
                    return;
                }
                let Some(menu_key) = key_to_menu_key(*key) else {
                    return;
                };
                self.on_the_way = None;
                let depth = self.controller.panel.active_path.len();
                let (result, picked) = self.controller.on_key(menu_key);
                if let Some(id) = picked {
                    ctx.emit(Action::Command(id));
                }
                let state = &self.controller.state;
                if state.open != was_open {
                    self.popup_scroll.clear();
                }
                self.popup_scroll.truncate(depth.max(self.controller.panel.active_path.len()) + 1);
                if state.is_open() {
                    self.show_keyed(ctx);
                } else if !state.armed {
                    self.leave(ctx);
                }
                if result != MenuKeyResult::None || was_open != self.controller.state.open {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn shortcut(&mut self, ctx: &mut EventCtx, event: &Event) {
        if self.route_shortcut(ctx, event) || self.stands_at.is_some() {
            return;
        }
        self.controller.set_fold(self.fold_in(&ctx.font, ctx.bounds.width));
        if self.handle_alt(ctx, event) {
            ctx.consume();
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.controller.set_fold(self.fold_in(&ctx.font, ctx.bounds.width));
        let open = self.controller.state.open;
        if let Some((level, way)) = self.pull.filter(|_| open.is_some()) {
            let stack = self.compute_popup_stack(ctx.bounds, ctx.viewport, &ctx.font);
            if !self.scroll_popup(&stack, level, way * MORE_SPEED * dt.max(0.0)) && dt > 0.0 {
                self.pull = None;
            }
            ctx.redraw();
        }
        if let Some((place, left)) = &mut self.on_the_way {
            *left -= dt.max(0.0);
            if *left <= 0.0 {
                let place = *place;
                // It has stayed on the row it crossed.
                self.last_pointer = None;
                self.hover_popup_row(place, ctx);
            }
            ctx.redraw();
        }
        if open != self.popup_open {
            if self.popup_open.is_some() && Appearance::motion_speed() > 0.0 {
                self.closing = self.last_painted.borrow_mut().take();
                self.closing_age = 0.0;
            }
            if open.is_none() && !ctx.hovered && self.hovered_title.take().is_some() {
                ctx.redraw();
            }
            self.popup_open = open;
            self.popup_age = if open.is_some() && Appearance::motion_speed() > 0.0 {
                0.0
            } else {
                POPUP_TIME
            };
        }
        if !ctx.hovered && open.is_none() && self.hovered_title.take().is_some() {
            ctx.redraw();
        }
        if self.popup_age < POPUP_TIME {
            self.popup_age = (self.popup_age + dt.max(0.0)).min(POPUP_TIME);
            ctx.redraw();
        }
        if self.closing.is_some() {
            self.closing_age += dt.max(0.0);
            if self.closing_age >= POPUP_EXIT_TIME {
                self.closing = None;
            }
            ctx.redraw();
        }
        let Some(hint) = self.chord_hint.as_mut() else {
            return;
        };
        hint.age += dt.max(0.0);
        let limit = if hint.missed {
            ChordHint::MISSED
        } else {
            ChordHint::WAIT
        };
        if hint.age >= limit {
            if !hint.missed {
                // Nobody pressed the second key in time
                self.shortcuts.clear_pending();
            }
            self.chord_hint = None;
        }
        ctx.redraw();
    }

    fn focusable(&self) -> bool {
        true
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let mut out = self.overlay_hit_bounds(bounds, viewport);
        if let Some(going) = &self.closing {
            for popup in &going.stack {
                out = Some(union_rect(out, popup.rect));
            }
        }
        out
    }

    /// Only what is up takes the pointer, a popup on its way out does not.
    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let font = self.popup_font.clone();
        let stack = self.compute_popup_stack(bounds, viewport, &font);
        let mut out: Option<Rect> = self.hint_rect(viewport, &font);
        for popup in stack {
            out = Some(union_rect(out, popup.rect));
        }
        out
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if let Some(rect) = self.hint_rect(ctx.viewport, ctx.font)
            && let Some(hint) = &self.chord_hint
        {
            // Fades out over the last of its time
            let left = if hint.missed {
                ChordHint::MISSED - hint.age
            } else {
                ChordHint::WAIT - hint.age
            };
            let alpha = (left / 0.3).clamp(0.0, 1.0);
            let (font, theme) = (ctx.font, ctx.theme);
            let ink = if hint.missed { theme.wrong() } else { theme.ink() };
            ctx.canvas.with_opacity(alpha, |c| {
                parts::popup(c, theme, rect);
                parts::word_in_middle(c, font, rect, &hint.text, text::NAME, ink);
            });
        }
        if let Some(going) = &self.closing {
            let (alpha, dy) = popup_exit(self.closing_age);
            self.paint_snapshot(ctx, going, alpha, 1.0, dy);
        }
        let stack = self.compute_popup_stack(ctx.bounds, ctx.viewport, ctx.font);
        if stack.is_empty() {
            return;
        }
        let snapshot = MenuSnapshot {
            keyed: self.controller.panel.keyed.clone(),
            shows_letters: self.controller.panel.shows_letters,
            stack,
        };
        let (alpha, scale, dy) = popup_entrance(self.popup_age);
        self.paint_snapshot(ctx, &snapshot, alpha, scale, dy);
        *self.last_painted.borrow_mut() = Some(snapshot);
    }
}

impl MenuBar {
    /// Paints the popups of a snapshot with opacity, scale, and vertical slide.
    fn paint_snapshot(
        &self,
        ctx: &mut Paint<'_>,
        snapshot: &MenuSnapshot,
        alpha: f32,
        scale: f32,
        dy: f32,
    ) {
        for popup in &snapshot.stack {
            let keyed = snapshot.keyed.get(popup.level).copied().flatten();
            let mid = popup.rect.center();
            let xform = glam::Affine2::from_scale_angle_translation(
                Vec2::splat(scale),
                0.0,
                mid * (1.0 - scale) + Vec2::new(0.0, dy),
            );
            ctx.canvas.clipped(ctx.viewport, |c| {
                c.transformed(xform, |c| {
                    c.with_opacity(alpha, |c| {
                        let mut p = Paint {
                            canvas: c,
                            font: ctx.font,
                            theme: ctx.theme,
                            bounds: ctx.bounds,
                            viewport: ctx.viewport,
                            scale: ctx.scale,
                            focused: ctx.focused,
                            hovered: ctx.hovered,
                            pressed: ctx.pressed,
                            enabled: ctx.enabled,
                        };
                        self.draw_popup(&mut p, popup, keyed, snapshot.shows_letters);
                    })
                })
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_ampersand_marks_a_letter_and_two_are_shown() {
        for (authored, shown, letter) in [
            ("&File", "File", 'f'),
            ("Save &As", "Save As", 'a'),
            ("Borrow with &&mut", "Borrow with &mut", 'b'),
            ("A && &B", "A & B", 'b'),
        ] {
            assert_eq!(menu_text(authored), shown);
            let mut menu = MenuModel::new("");
            menu.add_item(MenuItemModel::action(1, authored));
            assert_eq!(menu.letters()[0].map(|its| its.letter), Some(letter), "{authored}");
        }
    }

    #[test]
    fn menubar_builds_items() {
        let mut bar = MenuBar::new();
        let file = bar.add_menu_title("&File");
        assert!(bar.add_item_action(file, "New", 1, "Ctrl+N"));
        assert!(bar.add_separator(file));
        assert!(bar.add_check_item(file, "Show Grid", 2, true, ""));
        assert_eq!(bar.controller.model.menus.len(), 1);
        assert_eq!(bar.controller.model.menus[0].items.len(), 3);
    }
}
