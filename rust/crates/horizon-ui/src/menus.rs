mod context;

pub use context::{ContextMenu, InnerMenu, MenuAnswer, MenuEntries};

use crate::commands::{
    MenuBarController, MenuBarModel, MenuItemModel, MenuKey, MenuKeyResult, MenuModel,
    MenuPanelState, MenuPlacement, Rect as UiRect, ShortcutRegistry, ShortcutResolve, place_popup,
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
    pub icon: Option<String>,
    pub enabled: bool,
    pub danger: bool,
    pub separator_before: bool,
}

impl ContextMenuEntry {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            icon: None,
            enabled: true,
            danger: false,
            separator_before: false,
        }
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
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

    pub fn with_danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn with_separator_before(mut self, separator_before: bool) -> Self {
        self.separator_before = separator_before;
        self
    }
}

pub(crate) struct ContextPopup {
    pub owner: crate::WidgetId,
    pub anchor: Vec2,
    pub entries: Vec<ContextMenuEntry>,
    pub hot: Option<usize>,
    pub pressed: Option<usize>,
    pub first: usize,
}

impl ContextPopup {
    const ROW: f32 = MENU_ROW;
    const PX: f32 = text::NAME;

    pub fn visible_rows(&self, viewport: Rect) -> usize {
        (((viewport.height - 2.0 * POPUP_PAD) / Self::ROW).floor() as usize)
            .clamp(1, self.entries.len())
    }

    pub fn bounds(&self, viewport: Rect, font: &Font) -> Rect {
        let icons = self.entries.iter().any(|entry| entry.icon.is_some());
        let label_x = if icons { TEXT_X_ICON } else { TEXT_X_PLAIN };
        let width = self
            .entries
            .iter()
            .map(|entry| {
                let shortcut = entry
                    .shortcut
                    .as_deref()
                    .map_or(0.0, |keys| space::APART + parts::keys_width(font, keys));
                label_x + font.measure(&entry.label, Self::PX).x + shortcut + ROW_PAD
            })
            .fold(150.0, f32::max);
        let w = (width + 2.0 * POPUP_PAD).min(viewport.width);
        let h =
            (self.visible_rows(viewport) as f32 * Self::ROW + 2.0 * POPUP_PAD).min(viewport.height);
        Rect::new(
            self.anchor.x.clamp(viewport.x, viewport.right() - w),
            self.anchor.y.clamp(viewport.y, viewport.bottom() - h),
            w,
            h,
        )
    }

    fn rows_rect(&self, bounds: Rect) -> Rect {
        let inset = POPUP_PAD.min(bounds.width * 0.25).min(bounds.height * 0.25);
        Rect::new(
            bounds.x + inset,
            bounds.y + inset,
            bounds.width - inset * 2.0,
            bounds.height - inset * 2.0,
        )
    }

    pub fn row_at(&self, bounds: Rect, point: Vec2, count: usize) -> Option<usize> {
        let rows = self.rows_rect(bounds);
        if !rows.contains(point) {
            return None;
        }
        let row = ((point.y - rows.y) / Self::ROW) as usize;
        (row < count).then_some(self.first + row)
    }

    pub fn step(&mut self, backwards: bool, count: usize) {
        let total = self.entries.len();
        let current = self.hot.unwrap_or(if backwards { 0 } else { total - 1 });
        self.hot = (1..=total)
            .map(|offset| {
                if backwards {
                    (current + total - offset) % total
                } else {
                    (current + offset) % total
                }
            })
            .find(|&i| self.entries[i].enabled);
        if let Some(hot) = self.hot {
            self.first = self.first.min(hot).max((hot + 1).saturating_sub(count));
        }
    }

    pub fn paint(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &crate::Theme,
        viewport: Rect,
    ) {
        let bounds = self.bounds(viewport, font);
        if bounds.is_empty() {
            return;
        }
        paint_popup_surface(canvas, bounds, theme);
        let rows = self.rows_rect(bounds);
        let icons = self.entries.iter().any(|entry| entry.icon.is_some());
        let label_x = if icons { TEXT_X_ICON } else { TEXT_X_PLAIN };
        canvas.clipped(rows, |canvas| {
            for (index, entry) in self
                .entries
                .iter()
                .enumerate()
                .skip(self.first)
                .take(self.visible_rows(viewport))
            {
                let y = rows.y + (index - self.first) as f32 * Self::ROW;
                let row = Rect::new(rows.x, y, rows.width, Self::ROW);
                if entry.separator_before && index != self.first {
                    parts::rule(canvas, theme, row.x + SEPARATOR_INSET, y, row.width - SEPARATOR_INSET * 2.0);
                }
                let says = MenuRow {
                    sign: entry.icon.as_deref().and_then(Icon::named),
                    dot: None,
                    label: &entry.label,
                    keys: entry.shortcut.as_deref().unwrap_or_default(),
                    why: "",
                    opens: false,
                    is_enabled: entry.enabled,
                    is_risky: entry.danger,
                    is_lit: self.hot == Some(index) && entry.enabled,
                };
                says.paint(canvas, font, theme, row, label_x, Self::PX);
            }
        });
    }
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
    crate::localization::with_text(authored, |shown| {
        let mut parts = shown.split("&&").map(|part| part.replace('&', ""));
        let mut text = parts.next().unwrap_or_default();
        for part in parts {
            text.push('&');
            text.push_str(&part);
        }
        text
    })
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
/// Maximum fraction of viewport height a menu popup may occupy before scrolling.
const MAX_POPUP_HEIGHT_FRAC: f32 = 0.70;
/// Narrowest a dropdown gets.
const POPUP_MIN_WIDTH: f32 = 230.0;
/// How high a row is.
const MENU_ROW: f32 = 28.0;
/// The room at both ends of a row.
const ROW_PAD: f32 = space::INNER;
/// Where a label starts in a row, with and without a column of icons.
const TEXT_X_ICON: f32 = ROW_PAD + icon::USUAL + space::INNER;
const TEXT_X_PLAIN: f32 = ROW_PAD + space::HAIR;
/// Least room between the longest label and its right-aligned shortcut, and before a submenu chevron.
const SHORTCUT_GAP: f32 = 40.0;
const SUBMENU_GAP: f32 = 24.0;
/// The height of the line between two parts of a menu with the room around it, and how far it stays from the ends of a row.
const SEPARATOR_SLOT: f32 = space::INNER + line::THIN;
const SEPARATOR_INSET: f32 = 4.0;
/// Half as wide as the dot of a menu of colors.
const DOT: f32 = 5.0;

fn measure_shortcut_width(font: &Font, shortcut: &str, _font_px: f32) -> f32 {
    if shortcut.is_empty() {
        return 0.0;
    }
    let shown = crate::display::shortcut_shown(shortcut, cfg!(target_os = "macos"));
    parts::keys_width(font, &shown)
}

/// What one row of a menu shows: an icon or a check, what it does, and at the right its keys or the arrow of the menu that it
/// opens.
struct MenuRow<'a> {
    sign: Option<Icon>,
    /// A dot of a color, and whether it is on.
    dot: Option<([u8; 3], bool)>,
    label: &'a str,
    keys: &'a str,
    /// In place of the keys, why it is off.
    why: &'a str,
    opens: bool,
    is_enabled: bool,
    /// It destroys something.
    is_risky: bool,
    /// The pointer or the keyboard is on it.
    is_lit: bool,
}

impl MenuRow<'_> {
    fn paint(&self, c: &mut Canvas, font: &Font, t: &crate::Theme, row: Rect, text_x: f32, px: f32) {
        if self.is_lit {
            let fill = if self.is_risky { t.danger.with_alpha(0.18) } else { t.filled() };
            c.rounded_rect(row, t.radius(corner::FIELD), fill);
        }
        let strength = if self.is_enabled { 1.0 } else { OFF };
        let ink = if self.is_risky { t.wrong() } else { t.ink() };
        let quiet = if self.is_risky { ink } else { t.quiet() };
        let [ink, quiet] = [ink, quiet].map(|ink| ink.with_alpha(ink.a * strength));
        let place = Rect::new(row.x + ROW_PAD, row.y, icon::USUAL, row.height);
        if let Some(([red, green, blue], is_on)) = self.dot {
            if is_on {
                c.circle(place.center(), DOT + line::MARK, ink);
                c.circle(place.center(), DOT + line::THIN, t.popup());
            }
            let color = Color::rgb8(red, green, blue);
            c.circle(place.center(), DOT, color.with_alpha(strength));
        } else if let Some(sign) = self.sign {
            parts::sign(c, place, sign, icon::USUAL, quiet);
        }
        let mut end = row.right() - ROW_PAD;
        if self.opens {
            end -= icon::ARROW;
            parts::sign(c, Rect::new(end, row.y, icon::ARROW, row.height), Icon::RIGHT, icon::ARROW, quiet);
        } else if !self.why.is_empty() {
            let place = Rect::new(row.x, row.y, end - row.x, row.height);
            end = parts::word_at_end(c, font, place, self.why, text::SIDE, t.quiet());
        } else if !self.keys.is_empty() {
            end = parts::keys(c, font, t, end, row.center().y, self.keys).x;
        }
        let x = row.x + text_x;
        parts::word(c, font, Rect::new(x, row.y, (end - space::INNER - x).max(0.0), row.height), self.label, px, ink);
    }
}

fn draw_menu_rows(
    c: &mut Canvas,
    font: &Font,
    theme: &crate::Theme,
    menu: &MenuModel,
    rows: &[Rect],
    keyed: Option<usize>,
    font_px: f32,
) {
    let text_x = if menu_has_icon_column(menu) { TEXT_X_ICON } else { TEXT_X_PLAIN };
    for (i, item) in menu.items.iter().enumerate() {
        if !menu.is_item_shown(i) {
            continue;
        }
        let Some(row) = rows.get(i).copied() else {
            continue;
        };
        if item.is_separator {
            let y = (row.y + row.height * 0.5).floor();
            parts::rule(c, theme, row.x + SEPARATOR_INSET, y, row.width - SEPARATOR_INSET * 2.0);
            continue;
        }
        let says = MenuRow {
            sign: if item.checked { Some(Icon::CHECK) } else { Icon::named(&item.icon).filter(|_| !item.icon.is_empty()) },
            dot: item.dot.map(|color| (color, item.checked)),
            label: &menu_text(&item.label),
            keys: &crate::display::shortcut_shown(&item.shortcut, cfg!(target_os = "macos")),
            why: if keyed == Some(i) && !item.enabled { &item.why } else { "" },
            opens: item.submenu.is_some(),
            is_enabled: item.enabled,
            is_risky: item.is_destructive,
            is_lit: keyed == Some(i),
        };
        says.paint(c, font, theme, row, text_x, font_px);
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
    open_panel: MenuPanelState,
    hovered_title: Option<usize>,
    text_focus: bool,
    chord_hint: Option<ChordHint>,
    last_shortcut: Option<(u64, Key)>,
    /// Which menu the entrance animation is of, and how far along it is (seconds).
    popup_open: Option<usize>,
    popup_age: f32,
    /// Vertical scroll offset for tall popups exceeding 70% viewport height.
    popup_scroll: f32,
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
    stack: Vec<(MenuModel, Rect, Vec<Rect>, usize)>,
    keyed: Vec<Option<usize>>,
}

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
            open_panel: MenuPanelState::root(),
            hovered_title: None,
            text_focus: false,
            chord_hint: None,
            last_shortcut: None,
            popup_open: None,
            popup_age: POPUP_TIME,
            popup_scroll: 0.0,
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

    /// Intrinsic width needed to show all visible menu titles (no folding).
    pub fn ideal_width(&self, font: &Font) -> f32 {
        let mut w = 0.0f32;
        for menu in &self.controller.model.menus {
            if !menu.visible {
                continue;
            }
            let title = menu_text(&menu.title);
            w += Self::title_width(font, &title, self.font_px);
        }
        w
    }

    /// Number of visible top-level menus (max fold = all visible menus can collapse into overflow).
    pub fn max_fold_count(&self) -> usize {
        self.controller
            .model
            .menus
            .iter()
            .filter(|m| m.visible)
            .count()
    }

    /// How many visible menus would be folded (hidden into overflow) for `available_width`.
    pub fn folded_count_for_width(&self, font: &Font, available_width: f32) -> usize {
        let visible: Vec<f32> = self
            .controller
            .model
            .menus
            .iter()
            .filter(|m| m.visible)
            .map(|m| {
                let title = menu_text(&m.title);
                Self::title_width(font, &title, self.font_px)
            })
            .collect();
        if visible.is_empty() {
            return 0;
        }
        let overflow_w = 34.0f32;
        let mut x = 0.0f32;
        let mut shown = 0usize;
        for (idx, w) in visible.iter().enumerate() {
            let remaining = visible.len() - idx - 1;
            let reserve = if remaining > 0 { overflow_w } else { 0.0 };
            if x + *w + reserve > available_width && shown > 0 {
                break;
            }
            x += *w;
            shown += 1;
        }
        visible.len().saturating_sub(shown)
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
        self.open_panel = MenuPanelState::root();
        self.chord_hint = None;
        self.last_shortcut = None;
    }
    pub fn shortcuts_mut(&mut self) -> &mut ShortcutRegistry {
        &mut self.shortcuts
    }

    fn localized_mnemonic(&self, letter: char) -> Option<usize> {
        let menus = &self.controller.model.menus;
        let start = self.controller.state.open.map_or(0, |i| i + 1);
        (0..menus.len())
            .map(|i| (i + start) % menus.len())
            .find(|&i| {
                let menu = &menus[i];
                menu.is_visible()
                    && crate::localization::with_text(&menu.title, |title| {
                        MenuBarController::mnemonic_of(title) == Some(letter.to_ascii_lowercase())
                    })
            })
    }

    pub fn open_menu(&mut self, index: usize) -> bool {
        let ok = self.controller.open_with_keys(index);
        if ok {
            self.open_panel = self.controller.panel.clone();
        }
        ok
    }

    /// Opens a menu for the pointer: no row is lit until the pointer is over one or a key moves the highlight
    /// (the keyboard's [`open_menu`](Self::open_menu) lights the first).
    fn open_menu_pointer(&mut self, index: usize) -> bool {
        let ok = self.controller.open(index);
        if ok {
            self.controller.panel.reset();
            self.open_panel = self.controller.panel.clone();
        }
        ok
    }

    fn title_rects(&self, bounds: Rect, font: &Font) -> Vec<(usize, Rect)> {
        if let Some(place) = self.stands_at {
            return vec![(0, place)];
        }
        let mut out = Vec::new();
        let mut x = bounds.x;
        let overflow_w = 34.0;
        let visible: Vec<(usize, String)> = self
            .controller
            .model
            .menus
            .iter()
            .enumerate()
            .filter(|(_, m)| m.visible)
            .map(|(i, m)| (i, menu_text(&m.title)))
            .collect();
        let mut used = 0usize;
        for (idx, (i, title)) in visible.iter().enumerate() {
            let w = Self::title_width(font, title, self.font_px);
            let remaining = visible.len() - idx - 1;
            let reserve = if remaining > 0 { overflow_w } else { 0.0 };
            if x + w + reserve > bounds.right() && !out.is_empty() {
                break;
            }
            let r = Rect::new(x, bounds.y, w, bounds.height.max(self.row_h));
            out.push((*i, r));
            x = r.right();
            used += 1;
            if x > bounds.right() {
                break;
            }
        }
        if used < visible.len() {
            let r = Rect::new(
                (bounds.right() - overflow_w).max(x),
                bounds.y,
                overflow_w,
                bounds.height.max(self.row_h),
            );
            out.push((usize::MAX, r)); // overflow sentinel
        }
        out
    }

    fn layout_popup_for_menu(
        &self,
        menu: &MenuModel,
        anchor: Rect,
        viewport: Rect,
        placement: MenuPlacement,
        parent: Rect,
    ) -> (Rect, Vec<Rect>) {
        let mut w: f32 = POPUP_MIN_WIDTH;
        let mut h: f32 = POPUP_PAD * 2.0;
        let row_h = MENU_ROW * self.text_scale;
        let font_px = self.font_px;
        let reserve_icon = menu_has_icon_column(menu);
        let extra_left = if reserve_icon {
            TEXT_X_ICON
        } else {
            TEXT_X_PLAIN
        } + POPUP_PAD * 2.0;
        for (i, item) in menu.items.iter().enumerate() {
            if !menu.is_item_shown(i) {
                continue;
            }
            if item.is_separator {
                h += SEPARATOR_SLOT;
                continue;
            }
            let label = menu_text(&item.label);
            let sc_w = if item.submenu.is_some() {
                SUBMENU_GAP + icon::ARROW + ROW_PAD
            } else {
                // The menu doesn't become wider when the reason comes up.
                let keys = measure_shortcut_width(&self.popup_font, &item.shortcut, font_px);
                let why = self.popup_font.measure(&item.why, text::SIDE).x;
                let more = keys.max(why);
                ROW_PAD + if more > 0.0 { SHORTCUT_GAP + more } else { 0.0 }
            };
            w = w.max(self.popup_font.measure(&label, font_px).x + extra_left + sc_w);
            h += row_h;
        }
        let max_h = (viewport.height * MAX_POPUP_HEIGHT_FRAC).max(row_h);
        let shown_h = h.min(max_h);
        let max_scroll = (h - shown_h).max(0.0);
        let scroll = self.popup_scroll.clamp(0.0, max_scroll);
        let placement = if matches!(placement, MenuPlacement::Below)
            && anchor.bottom() + shown_h > viewport.bottom() - 4.0
        {
            MenuPlacement::Above
        } else {
            placement
        };
        let placed = place_popup(
            placement,
            w.min(440.0),
            shown_h,
            to_ui_rect(anchor),
            to_ui_rect(parent),
            to_ui_rect(viewport),
            4.0,
        );
        let rect = clamp_rect_to_viewport(from_ui_rect(placed), viewport);
        let mut rows = Vec::new();
        let mut y = rect.y + POPUP_PAD - scroll;
        for (i, item) in menu.items.iter().enumerate() {
            if !menu.is_item_shown(i) {
                rows.push(Rect::ZERO);
                continue;
            }
            let rh = if item.is_separator {
                SEPARATOR_SLOT
            } else {
                row_h
            };
            rows.push(Rect::new(
                rect.x + POPUP_PAD,
                y,
                rect.width - POPUP_PAD * 2.0,
                rh,
            ));
            y += rh;
        }
        (rect, rows)
    }

    fn compute_popup_stack(
        &self,
        bounds: Rect,
        viewport: Rect,
        font: &Font,
    ) -> Vec<(MenuModel, Rect, Vec<Rect>, usize)> {
        let mut out = Vec::new();
        let Some(open_idx) = self.controller.state.open else {
            return out;
        };
        let Some(root) = self.controller.model.menus.get(open_idx) else {
            return out;
        };
        let titles = self.title_rects(bounds, font);
        let anchor = titles
            .iter()
            .find(|(i, _)| *i == open_idx)
            .map(|(_, r)| *r)
            .unwrap_or(Rect::new(bounds.x, bounds.bottom(), 120.0, bounds.height));
        let (root_rect, root_rows) = self.layout_popup_for_menu(
            root,
            anchor,
            viewport,
            MenuPlacement::Below,
            Rect::default(),
        );
        out.push((root.clone(), root_rect, root_rows.clone(), 0));

        // Walk active submenu path.
        let mut cur_menu = root.clone();
        let mut cur_rect = root_rect;
        let mut cur_rows = root_rows.clone();
        for (level, &sub_idx) in self.open_panel.active_path.iter().enumerate() {
            let Some(item) = cur_menu.items.get(sub_idx) else {
                break;
            };
            let Some(sub) = item.submenu.clone() else {
                break;
            };
            let anchor_row = cur_rows.get(sub_idx).copied().unwrap_or(Rect::new(
                cur_rect.right(),
                cur_rect.y,
                1.0,
                24.0 * self.text_scale,
            ));
            let (sub_rect, sub_rows) = self.layout_popup_for_menu(
                &sub,
                anchor_row,
                viewport,
                MenuPlacement::BesideItem,
                cur_rect,
            );
            out.push((sub.clone(), sub_rect, sub_rows.clone(), level + 1));
            cur_menu = sub;
            cur_rect = sub_rect;
            cur_rows = sub_rows;
        }
        let _ = bounds;
        out
    }

    fn set_keyed(&mut self, level: usize, idx: Option<usize>) {
        while self.open_panel.keyed.len() <= level {
            self.open_panel.keyed.push(None);
        }
        self.open_panel.keyed[level] = idx;
        self.open_panel.keyed.truncate(level + 1);
        self.open_panel.active_path.truncate(level);
        self.controller.panel = self.open_panel.clone();
    }

    /// Moves the highlight to the row of the open popups the pointer is over, and opens the
    /// submenu of that row, the way the keyboard does. Rows that can't be picked are skipped.
    fn hover_popup_row(&mut self, bounds: Rect, viewport: Rect, pos: Vec2, ctx: &mut EventCtx) {
        let stack = self.compute_popup_stack(bounds, viewport, &ctx.font);
        // The topmost popup the pointer is in
        let Some((menu, _, rows, level)) = stack
            .iter()
            .rev()
            .find(|(_, rect, _, _)| rect_contains(*rect, pos))
        else {
            return;
        };
        let Some(index) = rows.iter().enumerate().find_map(|(i, row)| {
            let item = menu.items.get(i)?;
            (menu.is_item_shown(i) && !item.is_separator && rect_contains(*row, pos)).then_some(i)
        }) else {
            return;
        };
        let keyed = self.open_panel.keyed.get(*level).copied().flatten();
        let deeper = self.open_panel.active_path.len() > *level;
        if keyed == Some(index) && (deeper || menu.items[index].submenu.is_none()) {
            return;
        }
        self.set_keyed(*level, Some(index));
        if menu.items[index].enabled && menu.items[index].submenu.is_some() {
            self.pick_item(menu, index, ctx);
        }
        ctx.redraw();
    }

    fn pick_item(&mut self, menu: &MenuModel, item_index: usize, ctx: &mut EventCtx) {
        let Some(item) = menu.items.get(item_index) else {
            return;
        };
        if item.is_separator || !item.enabled {
            return;
        }
        if let Some(sub) = &item.submenu {
            // Open nested submenu.
            let level = self.open_panel.active_path.len();
            self.open_panel.active_path.truncate(level);
            self.open_panel.active_path.push(item_index);
            while self.open_panel.keyed.len() <= level + 1 {
                self.open_panel.keyed.push(None);
            }
            self.open_panel.keyed[level] = Some(item_index);
            // select first enabled child
            let mut first = None;
            for (i, it) in sub.items.iter().enumerate() {
                if sub.is_item_shown(i)
                    && !it.is_separator
                    && it.enabled
                    && (it.id.is_some() || it.submenu.is_some())
                {
                    first = Some(i);
                    break;
                }
            }
            self.open_panel.keyed[level + 1] = first;
            self.controller.panel = self.open_panel.clone();
            ctx.redraw();
            return;
        }
        if let Some(id) = item.id {
            ctx.emit(Action::Command(id));
            self.controller.close();
            self.open_panel.reset();
            ctx.release();
            ctx.redraw();
        }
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

    fn draw_menu_panel(
        &self,
        paint: &mut Paint<'_>,
        menu: &MenuModel,
        rect: Rect,
        rows: &[Rect],
        keyed: Option<usize>,
    ) {
        let c = &mut *paint.canvas;
        let theme = paint.theme;
        paint_popup_surface(c, rect, theme);
        let inner = rect.inset(horizon_core::Insets::new(0.0, POPUP_PAD, 0.0, POPUP_PAD));
        c.clipped(inner, |c| {
            draw_menu_rows(
                c,
                paint.font,
                theme,
                menu,
                rows,
                keyed,
                self.font_px,
            );
        });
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
        let mut w = 0.0f32;
        for menu in &self.controller.model.menus {
            if !menu.visible {
                continue;
            }
            let title = menu_text(&menu.title);
            w += Self::title_width(font, &title, self.font_px);
        }
        let max_w = if available.x.is_finite() && available.x > 0.0 {
            available.x
        } else {
            w
        };
        Vec2::new(w.min(max_w), self.row_h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let c = &mut *ctx.canvas;
        if !self.transparent_background {
            c.fill_rect(ctx.bounds, ctx.theme.panel());
        }
        // No full-width bottom border line under the menu titles (unified titlebar chrome).
        let titles = self.title_rects(ctx.bounds, ctx.font);
        for (i, full) in titles {
            // C#: a compact 24px pill centred in the bar, 2px apart, never the whole bar height.
            let pill_h = 24.0f32.min(full.height);
            let r = Rect::new(
                full.x + 1.0,
                (full.y + (full.height - pill_h) * 0.5).round(),
                (full.width - 2.0).max(0.0),
                pill_h,
            );
            let active = self.controller.state.open == Some(i)
                || (ctx.hovered && self.hovered_title == Some(i));
            if active {
                // The open menu's title is the picked one, the one under the pointer lights up
                let state = if self.controller.state.open == Some(i) {
                    SurfaceState::Selected
                } else {
                    SurfaceState::Hover
                };
                if !(has_style("selection")
                    && paint_style_on(c, "selection", state, r, Color::WHITE, None, false))
                {
                    c.rounded_rect(r, ctx.theme.radius(corner::FIELD), ctx.theme.filled());
                }
            }
            let title = if i == usize::MAX {
                "…".to_string()
            } else {
                self.controller
                    .model
                    .menus
                    .get(i)
                    .map(|m| menu_text(&m.title))
                    .unwrap_or_default()
            };
            let tw = ctx.font.measure(&title, self.font_px).x;
            c.text(
                ctx.font,
                &title,
                Vec2::new(
                    (r.x + (r.width - tw) * 0.5).round(),
                    optical_text_y(ctx.font, self.font_px, r),
                ),
                self.font_px,
                ctx.theme.ink(),
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        let viewport = ctx.viewport;
        match &event.event {
            InputEvent::Scroll(scroll) if self.controller.state.is_open() => {
                let step = -menu_scroll(scroll, viewport);
                if step.abs() > 0.01 {
                    self.popup_scroll = (self.popup_scroll + step).max(0.0);
                    ctx.consume();
                    ctx.redraw();
                }
                return;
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
                        if let Some(i) = self.hovered_title {
                            if self.controller.state.open != Some(i) {
                                let _ = self.open_menu_pointer(i);
                                ctx.redraw();
                            }
                        }
                        self.hover_popup_row(bounds, viewport, pos, ctx);
                    }
                }
                if p.phase == Phase::Down {
                    let titles = self.title_rects(bounds, &ctx.font);
                    if let Some((i, _)) = titles.into_iter().find(|(_, r)| rect_contains(*r, pos)) {
                        if i == usize::MAX {
                            if let Some(last) =
                                self.controller.model.menus.iter().rposition(|m| m.visible)
                            {
                                let _ = self.open_menu_pointer(last);
                            }
                        } else if self.controller.state.open == Some(i) {
                            self.controller.close();
                            self.open_panel.reset();
                        } else {
                            let _ = self.open_menu_pointer(i);
                        }
                        ctx.focus();
                        if self.is_open() {
                            ctx.capture();
                        } else {
                            ctx.release();
                        }
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }

                    // Click inside open popup stack.
                    if self.controller.state.is_open() {
                        let stack = self.compute_popup_stack(bounds, viewport, &ctx.font);
                        for (menu, rect, rows, level) in stack.iter().rev() {
                            if rect_contains(*rect, pos) {
                                for (idx, row) in rows.iter().enumerate() {
                                    if menu.is_item_shown(idx) && rect_contains(*row, pos) {
                                        // update keyed path to this level.
                                        while self.open_panel.keyed.len() <= *level {
                                            self.open_panel.keyed.push(None);
                                        }
                                        self.open_panel.keyed[*level] = Some(idx);
                                        self.open_panel.active_path.truncate(*level);
                                        self.controller.panel = self.open_panel.clone();
                                        self.pick_item(menu, idx, ctx);
                                        ctx.consume();
                                        return;
                                    }
                                }
                                ctx.consume();
                                return;
                            }
                        }
                        // click-out dismissal
                        self.controller.close();
                        self.open_panel.reset();
                        self.hovered_title = None;
                        ctx.release();
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                if p.phase == Phase::Cancel && self.hovered_title.take().is_some() {
                    ctx.redraw();
                }
            }
            InputEvent::Key { key, down, .. } if *down => {
                // Shortcut/chord handling (global-ish within focused widget).
                if self.handle_shortcut(event, ctx) {
                    return;
                }
                // Alt+letter mnemonic opens menu directly.
                if event.modifiers.alt {
                    if let Some(menu_key) = key_to_menu_key(*key) {
                        if let MenuKey::Letter(ch) = menu_key {
                            if let Some(index) = self.localized_mnemonic(ch) {
                                let _ = self.open_menu(index);
                                ctx.focus();
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                        }
                    }
                }
                if !self.controller.state.is_open() && !self.controller.state.armed {
                    // Alt arms menu bar.
                    if matches!(key, Key::AltLeft | Key::AltRight) {
                        if self.controller.arm() {
                            ctx.focus();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    return;
                }
                if let Some(menu_key) = key_to_menu_key(*key) {
                    let before_open = self.controller.state.open;
                    let (result, picked) = self.controller.on_key(menu_key);
                    self.open_panel = self.controller.panel.clone();
                    if let Some(id) = picked {
                        ctx.emit(Action::Command(id));
                    }
                    if before_open.is_some() && !self.is_open() {
                        ctx.release();
                    }
                    if result != MenuKeyResult::None || before_open != self.controller.state.open {
                        ctx.consume();
                        ctx.redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn shortcut(&mut self, ctx: &mut EventCtx, event: &Event) {
        let _ = self.route_shortcut(ctx, event);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let open = self.controller.state.open;
        if open != self.popup_open {
            self.popup_scroll = 0.0;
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
            for (_, r, _, _) in &going.stack {
                out = Some(union_rect(out, *r));
            }
        }
        out
    }

    /// Only what is up takes the pointer, a popup on its way out does not.
    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let font = self.popup_font.clone();
        let stack = self.compute_popup_stack(bounds, viewport, &font);
        let mut out: Option<Rect> = self.hint_rect(viewport, &font);
        for (_, r, _, _) in stack {
            out = Some(match out {
                Some(acc) => {
                    let min_x = acc.x.min(r.x);
                    let min_y = acc.y.min(r.y);
                    let max_x = acc.right().max(r.right());
                    let max_y = acc.bottom().max(r.bottom());
                    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
                }
                None => r,
            });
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
            keyed: self.open_panel.keyed.clone(),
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
        for (menu, rect, rows, level) in &snapshot.stack {
            let keyed = snapshot.keyed.get(*level).copied().flatten();
            let mid = rect.center();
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
                        self.draw_menu_panel(&mut p, menu, *rect, rows, keyed);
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
            assert_eq!(
                MenuBarController::mnemonic_of(authored),
                Some(letter),
                "{authored}"
            );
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
