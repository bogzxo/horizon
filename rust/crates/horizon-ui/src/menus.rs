mod access;
mod context;
mod pick;

pub use context::{ContextMenu, InnerMenu, MenuAnswer, MenuEntries};
pub use pick::{PickList, PickPart, PickPlaces, PickRow, PickSign};

use crate::accessibility::AccessNode;
use crate::commands::{
    Choice, ChooserSearchResults, ChooserState, MenuBarController, MenuBarModel, MenuItemModel,
    MenuKey, MenuKeyResult, MenuModel, MenuPlacement, Rect as UiRect, ShortcutRegistry,
    ShortcutResolve, match_spans, place_popup, shown_label,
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
            let color = Color::rgb8(red, green, blue);
            c.circle(place.center(), DOT, color.with_alpha(strength));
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

fn is_printable_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| !c.is_control())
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
        let Some(popup) = stack.iter().rev().find(|popup| rect_contains(popup.rect, pos)) else {
            self.pull = None;
            return;
        };
        let strip = popup.strips().find(|(strip, _)| rect_contains(*strip, pos));
        self.pull = strip.map(|(_, way)| (popup.level, way));
        let Some(row) = popup.row_at(pos) else {
            ctx.redraw();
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
        ctx.focus();
        ctx.capture();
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

/// Standalone command palette / chooser widget.
pub struct CommandPalette {
    open: bool,
    changed: bool,
    pending: Option<u64>,
    pick_when_ready: bool,
    hint: String,
    placeholder: String,
    prefix_items: std::collections::HashMap<char, Vec<Choice>>,
    saved_base: Option<Vec<Choice>>,
    disabled: std::collections::HashSet<String>,
    query: String,
    chooser: ChooserState,
    row_h: f32,
    preferred_width: f32,
    max_visible: usize,
    focused_input: bool,
    chord_preview: Option<String>,
    open_age: f32,
    /// Whether it was up at the last tick, and how far it has gone since it was put away.
    was_open: bool,
    exit_age: f32,
}

impl CommandPalette {
    /// Recommended top inset below viewport top edge when hosting the palette.
    pub const PREFERRED_TOP: f32 = 96.0;
    const OPEN_TIME: f32 = 0.16;
    const DEFAULT_PLACEHOLDER: &'static str = "Type a command...";

    pub fn new(items: Vec<Choice>) -> Self {
        Self {
            query: String::new(),
            chooser: ChooserState::new(items),
            open: true,
            changed: false,
            pending: None,
            pick_when_ready: false,
            hint: String::new(),
            placeholder: Self::DEFAULT_PLACEHOLDER.to_owned(),
            prefix_items: Default::default(),
            saved_base: None,
            disabled: Default::default(),
            row_h: 36.0,
            preferred_width: 640.0,
            max_visible: 10,
            focused_input: true,
            chord_preview: None,
            open_age: 0.0,
            was_open: false,
            exit_age: POPUP_EXIT_TIME,
        }
    }

    #[must_use]
    pub fn with_row_height(mut self, height: f32) -> Self {
        self.set_row_height(height);
        self
    }

    pub fn set_row_height(&mut self, height: f32) {
        if height.is_finite() && height >= 20.0 {
            self.row_h = height;
            self.changed = true;
        }
    }

    #[must_use]
    pub fn with_width(mut self, width: f32) -> Self {
        self.set_width(width);
        self
    }

    pub fn set_width(&mut self, width: f32) {
        if width.is_finite() && width >= 280.0 {
            self.preferred_width = width;
            self.changed = true;
        }
    }

    /// Sets the placeholder text shown in the palette input box while empty.
    pub fn set_placeholder(&mut self, text: impl Into<String>) {
        self.placeholder = text.into();
        self.changed = true;
    }

    /// The rows that fit to what is typed, in their order.
    pub fn shown(&self) -> impl Iterator<Item = &Choice> {
        self.chooser.filtered_items()
    }

    /// Current placeholder text shown in the palette input box.
    #[must_use]
    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    /// Evaluates the Spotlight inline calculator when the query begins with `=`.
    #[must_use]
    pub fn calculator_result(&self) -> Option<String> {
        let expr = self.query.trim_start().strip_prefix('=')?;
        let val = eval_math(expr)?;
        Some(format_calc_result(val))
    }

    fn open_motion(&self) -> (f32, f32, f32) {
        if !self.open {
            // Going: faded out and slid back 6px, quicker than it came.
            let (alpha, drop) = popup_exit(self.exit_age);
            return (1.0, drop, alpha);
        }
        if Appearance::motion_speed() <= 0.0 || self.open_age >= Self::OPEN_TIME {
            return (1.0, 0.0, 1.0);
        }
        let t = (self.open_age / Self::OPEN_TIME).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        let scale = 0.97 + 0.03 * ease;
        let drop = -6.0 * (1.0 - ease);
        let alpha = ease;
        (scale, drop, alpha)
    }

    pub fn set_items(&mut self, items: Vec<Choice>) {
        self.update_base(items, None);
    }

    /// Refresh the base provider without disturbing an active prefix or a typed filter.
    pub fn update_base(&mut self, items: Vec<Choice>, hint: Option<String>) {
        if !self.open {
            return;
        }
        if let Some(hint) = hint {
            self.hint = hint;
        }
        if let Some(base) = self.saved_base.as_mut() {
            *base = items;
        } else {
            self.pick_when_ready = false;
            self.pending = None;
            self.chooser.set_items(items);
            self.ensure_selection();
        }
        self.changed = true;
    }

    pub fn hint(&self) -> &str {
        &self.hint
    }

    pub fn set_prefix_items(&mut self, prefix: char, items: Vec<Choice>) {
        if prefix == '\0' || !self.open {
            return;
        }
        self.prefix_items.insert(prefix, items);
        if self.query.starts_with(prefix) {
            self.chooser.active_prefix = '\0';
            self.refresh_query();
        }
    }

    pub fn set_choice_enabled(&mut self, id: &str, enabled: bool) {
        if enabled {
            self.disabled.remove(id);
        } else {
            self.disabled.insert(id.into());
        }
        self.ensure_selection();
        self.changed = true;
    }

    fn ensure_selection(&mut self) {
        if self.selected().is_none() {
            let selected = if self.pending.is_some() {
                None
            } else {
                self.chooser
                    .filtered_items()
                    .position(|c| !c.header && !self.disabled.contains(&c.id))
            };
            self.chooser.selected = selected;
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
        self.changed = true;
        self.pick_when_ready = false;
        self.pending = None;
        self.chooser.selected = None;
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        if !self.open {
            return;
        }
        self.query = query.into();
        self.refresh_query();
    }

    fn refresh_query(&mut self) {
        self.changed = true;
        self.pick_when_ready = false;
        self.pending = None;
        let prefix = self
            .query
            .chars()
            .next()
            .filter(|p| self.prefix_items.contains_key(p));
        if prefix.unwrap_or('\0') != self.chooser.active_prefix {
            if let Some(p) = prefix {
                if self.saved_base.is_none() {
                    self.saved_base = Some(self.chooser.items().to_vec());
                }
                self.chooser.set_items(self.prefix_items[&p].clone());
            } else if let Some(base) = self.saved_base.take() {
                self.chooser.set_items(base);
            }
            self.chooser.active_prefix = prefix.unwrap_or('\0');
        }
        self.chooser
            .set_query(&self.query[prefix.map_or(0, char::len_utf8)..]);
        self.ensure_selection();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> Option<&Choice> {
        if !self.open || self.pending.is_some() {
            return None;
        }
        self.chooser
            .selected_choice()
            .filter(|c| !c.header && !self.disabled.contains(&c.id))
    }

    pub fn set_chord_preview(&mut self, text: Option<String>) {
        self.chord_preview = text;
    }

    pub fn set_recent_items(&mut self, items: impl IntoIterator<Item = String>) {
        self.chooser.set_recent_items(items);
    }

    pub fn recent_items(&self) -> &[String] {
        self.chooser.recent_items()
    }

    pub fn set_recent_remember_callback(&mut self, cb: Option<fn(&str)>) {
        self.chooser.set_recent_remember_callback(cb);
    }

    /// Starts async search (generation-tagged). Host should fetch/filter off-UI/browser thread as appropriate.
    pub fn begin_search(&mut self, query: impl Into<String>) -> u64 {
        if !self.open {
            return 0;
        }
        self.set_query(query);
        let generation = self.chooser.begin_search(self.query.clone());
        self.pending = Some(generation);
        self.changed = true;
        self.chooser.selected = None;
        generation
    }

    /// Applies async results; stale generation/query is rejected.
    pub fn apply_search_results(&mut self, results: ChooserSearchResults) -> bool {
        if !self.open || self.pending != Some(results.generation) {
            return false;
        }
        let applied = self.chooser.apply_search_results(results);
        if applied {
            self.pending = None;
            self.changed = true;
            self.ensure_selection();
            if self.chooser.active_prefix != '\0' {
                self.chooser
                    .set_query(&self.query[self.chooser.active_prefix.len_utf8()..]);
                self.ensure_selection();
            }
        }
        applied
    }

    fn move_choice(&mut self, delta: isize) {
        if self.pending.is_some() {
            return;
        }
        let Some(current) = self.chooser.selected else {
            return;
        };
        let count = self.chooser.filtered_items().count();
        let target = current
            .saturating_add_signed(delta)
            .min(count.saturating_sub(1));
        // Prefer the next selectable row beyond a page boundary, falling back
        // to the nearest one in the page when the list ends in disabled rows.
        let mut best = None;
        for (i, item) in self.chooser.filtered_items().enumerate() {
            if item.header || self.disabled.contains(&item.id) {
                continue;
            }
            if delta > 0 && i > current {
                best = Some(i);
                if i >= target {
                    break;
                }
            } else if delta < 0 && i < current {
                if i <= target || best.is_none() {
                    best = Some(i);
                }
            }
        }
        if let Some(index) = best {
            self.chooser.selected = Some(index);
        }
    }

    fn first_row(&self, list: Rect) -> usize {
        let room = ((list.height / self.row_h).floor() as usize).max(1);
        self.chooser
            .selected
            .unwrap_or_default()
            .saturating_sub(room - 1)
    }

    fn visible_rows(&self) -> usize {
        let calc = usize::from(self.calculator_result().is_some());
        let n = self.chooser.filtered_items().count() + calc;
        n.clamp(1, self.max_visible)
    }

    /// The part of its place that it fills: as tall as its rows, whatever room it was given.
    fn panel(&self, bounds: Rect) -> Rect {
        let height = 56.0 + self.visible_rows() as f32 * self.row_h;
        Rect::new(bounds.x, bounds.y, bounds.width, height.min(bounds.height))
    }

    fn list_rect(&self, bounds: Rect) -> Rect {
        let top = bounds.y + 48.0;
        let h = self.visible_rows() as f32 * self.row_h;
        let footer = 8.0;
        Rect::new(
            bounds.x + 8.0,
            top,
            bounds.width - 16.0,
            h.min((bounds.bottom() - top - footer).max(0.)),
        )
    }

    fn row_rect(&self, list: Rect, row: usize) -> Rect {
        Rect::new(
            list.x,
            list.y + row as f32 * self.row_h,
            list.width,
            self.row_h,
        )
    }

    fn pick_calculator(&mut self, ctx: &mut EventCtx) -> bool {
        let Some(result) = self.calculator_result() else {
            return false;
        };
        ctx.consume();
        ctx.copy_text(result.clone());
        ctx.emit(Action::Submitted(format!("calc:{result}")));
        self.close();
        ctx.redraw();
        true
    }

    fn pick_selected(&mut self, ctx: &mut EventCtx) {
        if self.query.trim_start().starts_with('=') && self.pick_calculator(ctx) {
            return;
        }
        ctx.consume();
        if self.pending.is_some() {
            self.pick_when_ready = true;
            return;
        }
        if self.selected().is_none() {
            return;
        }
        if let Some(choice) = self.chooser.take_selected() {
            if let Some(id) = parse_command_id(&choice.id) {
                ctx.emit(Action::Command(id));
            }
            ctx.emit(Action::Selected(self.chooser.selected.unwrap_or(0)));
            ctx.emit(Action::Submitted(choice.id));
            self.close();
            ctx.redraw();
        }
    }
}

fn format_calc_result(val: f64) -> String {
    let val = if val == 0.0 { 0.0 } else { val };
    if val.fract().abs() < 1e-10 && val.abs() < 1e15 {
        format!("{}", val.round() as i64)
    } else {
        let s = format!("{val:.8}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Safe recursive-descent arithmetic evaluator for Spotlight `= expr` queries.
fn eval_math(input: &str) -> Option<f64> {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }

        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }

        fn parse_expr(&mut self) -> Option<f64> {
            let mut left = self.parse_term()?;
            loop {
                match self.peek() {
                    Some(b'+') => {
                        self.pos += 1;
                        left += self.parse_term()?;
                    }
                    Some(b'-') => {
                        self.pos += 1;
                        left -= self.parse_term()?;
                    }
                    _ => break,
                }
            }
            Some(left)
        }

        fn parse_term(&mut self) -> Option<f64> {
            let mut left = self.parse_power()?;
            loop {
                match self.peek() {
                    Some(b'*') => {
                        self.pos += 1;
                        left *= self.parse_power()?;
                    }
                    Some(b'/') => {
                        self.pos += 1;
                        let r = self.parse_power()?;
                        if r == 0.0 {
                            return None;
                        }
                        left /= r;
                    }
                    Some(b'%') => {
                        self.pos += 1;
                        let r = self.parse_power()?;
                        if r == 0.0 {
                            return None;
                        }
                        left %= r;
                    }
                    _ => break,
                }
            }
            Some(left)
        }

        fn parse_power(&mut self) -> Option<f64> {
            let base = self.parse_unary()?;
            if self.peek() == Some(b'^') {
                self.pos += 1;
                let exp = self.parse_power()?;
                let res = base.powf(exp);
                res.is_finite().then_some(res)
            } else {
                Some(base)
            }
        }

        fn parse_unary(&mut self) -> Option<f64> {
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    self.parse_unary()
                }
                Some(b'-') => {
                    self.pos += 1;
                    Some(-self.parse_unary()?)
                }
                _ => self.parse_primary(),
            }
        }

        fn parse_primary(&mut self) -> Option<f64> {
            match self.peek()? {
                b'(' => {
                    self.pos += 1;
                    let val = self.parse_expr()?;
                    if self.peek() != Some(b')') {
                        return None;
                    }
                    self.pos += 1;
                    Some(val)
                }
                b'0'..=b'9' | b'.' => {
                    let start = self.pos;
                    while self.pos < self.bytes.len()
                        && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
                    {
                        self.pos += 1;
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                    slice.parse::<f64>().ok().filter(|v| v.is_finite())
                }
                b'a'..=b'z' | b'A'..=b'Z' => {
                    let start = self.pos;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic()
                    {
                        self.pos += 1;
                    }
                    let ident = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                    match ident.to_ascii_lowercase().as_str() {
                        "pi" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
    }

    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parser = Parser {
        bytes: trimmed.as_bytes(),
        pos: 0,
    };
    let val = parser.parse_expr()?;
    parser.skip_ws();
    (parser.pos == parser.bytes.len() && val.is_finite()).then_some(val)
}

fn parse_command_id(id: &str) -> Option<u64> {
    // Allow callers to encode command IDs as plain numeric strings.
    id.parse::<u64>().ok()
}

impl Widget for CommandPalette {
    fn visual_outset(&self) -> f32 {
        crate::theme::Elevation::E3.outset()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.open {
            return None;
        }
        let input = Rect::new(bounds.x + 8.0, bounds.y + 4.0, bounds.width - 16.0, 40.0);
        if rect_contains(input, point) {
            return Some(Cursor::Text);
        }
        if rect_contains(self.list_rect(bounds), point) {
            return Some(Cursor::Pointer);
        }
        None
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.was_open && !self.open {
            self.exit_age = if Appearance::motion_speed() > 0.0 {
                0.0
            } else {
                POPUP_EXIT_TIME
            };
        }
        self.was_open = self.open;
        if !self.open && self.exit_age < POPUP_EXIT_TIME {
            self.exit_age = (self.exit_age + dt.max(0.0)).min(POPUP_EXIT_TIME);
            ctx.redraw();
        }
        if self.open && self.open_age < Self::OPEN_TIME {
            if Appearance::motion_speed() <= 0.0 {
                self.open_age = Self::OPEN_TIME;
            } else {
                self.open_age = (self.open_age + dt.max(0.0)).min(Self::OPEN_TIME);
                if self.open_age < Self::OPEN_TIME {
                    ctx.redraw_after(0.016);
                }
            }
            ctx.redraw();
        }
        // An async provider has no EventCtx. Finish the pending Enter once,
        // on the UI thread, after the matching generation has been installed.
        if self.pending.is_none() && std::mem::take(&mut self.pick_when_ready) {
            self.pick_selected(ctx);
        }
    }

    fn prepare_measure(&mut self, _font: &Font) -> bool {
        std::mem::take(&mut self.changed)
    }
    fn subtree_interactive(&self) -> bool {
        self.open
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let h = 56.0 + self.visible_rows() as f32 * self.row_h;
        let w = self.preferred_width.min(available.x.max(320.0)).max(320.0);
        Vec2::new(w, h.min(available.y.max(120.0)))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.open && self.exit_age >= POPUP_EXIT_TIME {
            return;
        }
        let (scale, drop, alpha) = self.open_motion();
        if alpha <= 0.0 {
            return;
        }
        let b = self.panel(ctx.bounds);
        let middle = b.center();
        let matrix = glam::Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            middle * (1.0 - scale) + Vec2::new(0.0, drop),
        );
        let theme = ctx.theme;
        let font = ctx.font;
        let calc = self.calculator_result();
        ctx.canvas.transformed(matrix, |c| {
            c.with_opacity(alpha, |c| {
                let radius = theme.popup_radius(corner::FLOAT);
                crate::look::parts::lifted(c, theme, b, radius, theme.popup(), crate::theme::Elevation::E3);

                // 48px header zone: 4px + 40px input + 4px hairline divider.
                let input = Rect::new(b.x + 8.0, b.y + 4.0, b.width - 16.0, 40.0);
                let q = if self.query.is_empty() {
                    self.placeholder.as_str()
                } else {
                    self.query.as_str()
                };
                let q_color = if self.query.is_empty() {
                    theme.quiet()
                } else {
                    theme.ink()
                };
                let q_px = text::NAME;
                c.text(
                    font,
                    q,
                    Vec2::new(input.x + 10.0, optical_text_y(font, q_px, input)),
                    q_px,
                    q_color,
                );
                if let Some(chord) = &self.chord_preview {
                    parts::keys(c, font, theme, input.right() - space::INNER, input.center().y, chord);
                }
                parts::rule(c, theme, b.x + line::THIN, b.y + 47.0, (b.width - line::THIN * 2.0).max(0.0));

                let list = self.list_rect(b);
                if self.pending.is_some() && calc.is_none() {
                    return;
                }
                let first = self.first_row(list);
                let calc_rows = usize::from(calc.is_some());
                c.clipped(list, |c| {
                    if let Some(ref res) = calc {
                        let rr = self.row_rect(list, 0);
                        let pill = Rect::new(rr.x + 6.0, rr.y + 2.0, (rr.width - 12.0).max(0.0), (rr.height - 4.0).max(0.0));
                        parts::row(c, theme, pill, true, 0.0);
                        let label = format!("= {res}");
                        c.text(
                            &font.semibold(),
                            &label,
                            Vec2::new(pill.x + 10.0, optical_text_y(font, text::NAME, pill)),
                            text::NAME,
                            theme.ink(),
                        );
                        let badge = "Enter to copy";
                        let bw = font.measure(badge, text::SMALL).x;
                        c.text(
                            font,
                            badge,
                            Vec2::new(pill.right() - bw - 10.0, optical_text_y(font, text::SMALL, pill)),
                            text::SMALL,
                            theme.chosen_ink(),
                        );
                    }
                    if self.pending.is_some() {
                        return;
                    }
                    let max_items = self.max_visible.saturating_sub(calc_rows);
                    let semibold = font.semibold();
                    for (row, choice) in self
                        .chooser
                        .filtered_items()
                        .skip(first)
                        .take(max_items)
                        .enumerate()
                    {
                        let rr = self.row_rect(list, row + calc_rows);
                        let pill = Rect::new(
                            rr.x + 6.0,
                            rr.y + 2.0,
                            (rr.width - 12.0).max(0.0),
                            (rr.height - 4.0).max(0.0),
                        );
                        let selected = calc.is_none() && self.chooser.selected == Some(first + row);
                        if selected {
                            parts::row(c, theme, pill, true, 0.0);
                        }
                        let x = pill.x + 10.0;
                        if choice.header {
                            c.text(
                                font,
                                &choice.text,
                                Vec2::new(x, optical_text_y(font, text::SMALL, pill)),
                                text::SMALL,
                                theme.quiet(),
                            );
                            continue;
                        }
                        let label = choice.display_text();
                        let disabled = self.disabled.contains(&choice.id);
                        let spans = match_spans(&label, &self.chooser.query);
                        let ty = optical_text_y(font, text::NAME, pill);
                        let match_ink = if selected { theme.ink() } else { theme.chosen_ink() };
                        if let Some(sep) = label.find(": ") {
                            let prefix_end = sep + 2;
                            let prefix = &label[..prefix_end];
                            let name = &label[prefix_end..];
                            c.text(font, prefix, Vec2::new(x, ty), text::NAME, theme.quiet());
                            // Use shaped caret offset so the trailing space after ": " is never trimmed.
                            let name_x = x + font.offset_of(&label, prefix_end, text::NAME);
                            let name_spans: Vec<(usize, usize)> = spans
                                .iter()
                                .filter_map(|&(s, l)| {
                                    let e = s + l;
                                    if e <= prefix_end {
                                        None
                                    } else {
                                        let ns = s.saturating_sub(prefix_end);
                                        Some((ns, e - prefix_end - ns))
                                    }
                                })
                                .collect();
                            draw_highlighted_text(
                                c,
                                &semibold,
                                name,
                                Vec2::new(name_x, ty),
                                text::NAME,
                                if disabled { theme.quiet() } else { theme.ink() },
                                match_ink,
                                &name_spans,
                            );
                        } else {
                            draw_highlighted_text(
                                c,
                                &semibold,
                                &label,
                                Vec2::new(x, ty),
                                text::NAME,
                                if disabled { theme.quiet() } else { theme.ink() },
                                match_ink,
                                &spans,
                            );
                        }
                        if !choice.detail.is_empty() {
                            let detail_x = pill.right() - 10.0 - font.measure(&choice.detail, text::SMALL).x;
                            c.text(
                                font,
                                &choice.detail,
                                Vec2::new(detail_x.max(x + 120.0), optical_text_y(font, text::SMALL, pill)),
                                text::SMALL,
                                theme.quiet(),
                            );
                        } else if !choice.keys.is_empty() {
                            let right = (pill.right() - space::INNER).max(x + 120.0 + parts::keys_width(font, &choice.keys));
                            parts::keys(c, font, theme, right, pill.center().y, &choice.keys);
                        }
                    }
                });
            });
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Text(text) => {
                if self.focused_input && is_printable_text(text) {
                    self.query.push_str(text);
                    self.refresh_query();
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key { key, down, .. } if *down => match key {
                Key::Backspace => {
                    if !self.query.is_empty() {
                        self.query.pop();
                        self.refresh_query();
                        ctx.emit(Action::Changed);
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                Key::Down => {
                    self.move_choice(1);
                    ctx.consume();
                    ctx.redraw();
                }
                Key::Up => {
                    self.move_choice(-1);
                    ctx.consume();
                    ctx.redraw();
                }
                Key::PageDown => {
                    self.move_choice(self.max_visible as isize - 1);
                    ctx.consume();
                    ctx.redraw();
                }
                Key::PageUp => {
                    self.move_choice(1 - self.max_visible as isize);
                    ctx.consume();
                    ctx.redraw();
                }
                Key::Enter | Key::KeypadEnter => {
                    self.pick_selected(ctx);
                }
                Key::Escape => {
                    self.close();
                    ctx.emit(Action::Custom("close".into()));
                    ctx.consume();
                    ctx.redraw();
                }
                _ => {}
            },
            InputEvent::Pointer(p) if p.phase == Phase::Down => {
                let list = self.list_rect(ctx.bounds);
                if rect_contains(list, p.position) {
                    let row = ((p.position.y - list.y) / self.row_h).floor() as isize;
                    if row == 0 && self.calculator_result().is_some() {
                        self.pick_calculator(ctx);
                        return;
                    }
                    let calc_rows = isize::from(self.calculator_result().is_some());
                    let row = row - calc_rows;
                    if row >= 0 {
                        let row = self.first_row(list) + row as usize;
                        if row < self.chooser.filtered_items().count() {
                            if self.pending.is_some()
                                || self
                                    .chooser
                                    .filtered_items()
                                    .nth(row)
                                    .is_none_or(|c| c.header || self.disabled.contains(&c.id))
                            {
                                ctx.consume();
                                return;
                            }
                            self.chooser.selected = Some(row);
                            self.pick_selected(ctx);
                            return;
                        }
                    }
                }
                let input = Rect::new(
                    ctx.bounds.x + 8.0,
                    ctx.bounds.y + 8.0,
                    ctx.bounds.width - 16.0,
                    28.0,
                );
                if rect_contains(input, p.position) {
                    self.focused_input = true;
                    ctx.focus();
                    ctx.consume();
                    ctx.redraw();
                } else if !rect_contains(self.panel(ctx.bounds), p.position) {
                    self.close();
                    ctx.emit(Action::Custom("dismiss".into()));
                    ctx.consume();
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.open
    }
}

fn draw_highlighted_text(
    canvas: &mut horizon_graphics::Canvas,
    font: &Font,
    text: &str,
    at: Vec2,
    px: f32,
    normal: horizon_core::Color,
    accent: horizon_core::Color,
    spans: &[(usize, usize)],
) {
    if spans.is_empty() {
        canvas.text(font, text, at, px, normal);
        return;
    }
    // Shape once so trailing spaces and kerning match the full string to the subpixel.
    let layout = font.layout_shared(text, px, &horizon_graphics::TextOptions::default());
    let mut i = 0usize;
    let bytes = text.as_bytes();
    let mut span_idx = 0usize;
    while i < bytes.len() {
        let mut in_span = false;
        while span_idx < spans.len() && spans[span_idx].0 + spans[span_idx].1 <= i {
            span_idx += 1;
        }
        if span_idx < spans.len() {
            let (s, l) = spans[span_idx];
            if i >= s && i < s + l {
                in_span = true;
            }
        }
        // consume until span boundary
        let mut j = i + 1;
        while j < bytes.len() && !text.is_char_boundary(j) {
            j += 1;
        }
        // extend run while same highlight state
        while j < bytes.len() {
            let mut next_in_span = false;
            let mut si = 0usize;
            while si < spans.len() {
                let (s, l) = spans[si];
                if j >= s && j < s + l {
                    next_in_span = true;
                    break;
                }
                si += 1;
            }
            if next_in_span != in_span {
                break;
            }
            let mut jj = j + 1;
            while jj < bytes.len() && !text.is_char_boundary(jj) {
                jj += 1;
            }
            j = jj;
        }
        let part = &text[i..j];
        let color = if in_span { accent } else { normal };
        let run_x = at.x + layout.caret(i).position.x;
        canvas.text(font, part, Vec2::new(run_x, at.y), px, color);
        i = j;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Choice;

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
    fn command_palette_calculator_evaluates_math() {
        let mut p = CommandPalette::new(vec![]);
        p.set_placeholder("Search files, symbols & lines...");
        assert_eq!(p.placeholder(), "Search files, symbols & lines...");
        p.set_query("= (1440 - 280) / 2");
        assert_eq!(p.calculator_result().as_deref(), Some("580"));
        p.set_query("= 2^10 + 48");
        assert_eq!(p.calculator_result().as_deref(), Some("1072"));
        p.set_query("= -3 * 2.5");
        assert_eq!(p.calculator_result().as_deref(), Some("-7.5"));
        p.set_query("= 1 / 0");
        assert_eq!(p.calculator_result(), None);
        p.set_query("hello");
        assert_eq!(p.calculator_result(), None);
    }

    #[test]
    fn command_palette_filters_and_highlights() {
        let mut p = CommandPalette::new(
            vec![
                Choice::from_legacy_written("File: Save   (Ctrl+S)"),
                Choice::from_legacy_written("Edit: Find   (Ctrl+F)"),
            ],
        );
        p.set_query("sa");
        let sel = p.selected().unwrap();
        assert!(sel.display_text().to_lowercase().contains("sa"));
        let spans = match_spans(&sel.display_text(), "sa");
        assert!(!spans.is_empty());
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
