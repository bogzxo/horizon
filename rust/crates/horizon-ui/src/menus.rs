use crate::commands::{
    Choice, ChooserSearchResults, ChooserState, MenuBarController, MenuBarModel, MenuItemModel,
    MenuKey, MenuKeyResult, MenuModel, MenuPanelState, MenuPlacement, Rect as UiRect,
    ShortcutRegistry, ShortcutResolve, match_spans, place_popup,
};
use crate::display::{codicon_char, draw_codicon};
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
    const ROW: f32 = 28.0;
    const PX: f32 = 13.0;
    const RADIUS: f32 = 8.0;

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
                    .map_or(0.0, |s| 24.0 + font.measure(s, Self::PX).x);
                label_x + font.measure(&entry.label, Self::PX).x + shortcut + ROW_PAD_R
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
        scale: f32,
    ) {
        let bounds = self.bounds(viewport, font);
        if bounds.is_empty() {
            return;
        }
        crate::theme::paint_elevation(
            canvas,
            bounds,
            Self::RADIUS,
            theme.floating(),
            crate::theme::Elevation::E3,
            theme,
        );
        canvas.stroke_rect(bounds, Self::RADIUS, 1.0, theme.hairline_strong());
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
                    canvas.line(
                        Vec2::new(row.x + 4.0, y),
                        Vec2::new(row.right() - 4.0, y),
                        1.0,
                        theme.hairline_strong(),
                    );
                }
                if self.hot == Some(index) && entry.enabled {
                    paint_popup_highlight(canvas, row, theme, entry.danger);
                }
                let ink = if !entry.enabled {
                    theme.muted
                } else if entry.danger {
                    theme.danger
                } else {
                    theme.text
                };
                if let Some(icon) = entry.icon.as_deref() {
                    draw_menu_item_icon(canvas, font, icon, false, row, Self::PX, ink, scale);
                }
                let ty = optical_text_y(font, Self::PX, row);
                let mut label_right = row.right() - ROW_PAD_R;
                if let Some(shortcut) = &entry.shortcut {
                    let x = (label_right - font.measure(shortcut, Self::PX).x).max(row.x + label_x);
                    canvas.text(font, shortcut, Vec2::new(x, ty), Self::PX, theme.muted);
                    label_right = x - 12.0;
                }
                let x = row.x + label_x;
                if label_right > x {
                    canvas.clipped(Rect::new(x, row.y, label_right - x, row.height), |canvas| {
                        canvas.text(font, &entry.label, Vec2::new(x, ty), Self::PX, ink);
                    });
                }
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
            && (item.checked || (!item.icon.is_empty() && codicon_char(&item.icon).is_some()))
    })
}

fn shortcut_segments(shortcut: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for chord in shortcut.split_whitespace() {
        for part in chord.split('+') {
            if !part.is_empty() {
                out.push(part);
            }
        }
    }
    out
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
const POPUP_PAD: f32 = 6.0;
/// Maximum fraction of viewport height a menu popup may occupy before scrolling.
const MAX_POPUP_HEIGHT_FRAC: f32 = 0.70;
/// Narrowest a dropdown gets.
const POPUP_MIN_WIDTH: f32 = 230.0;
/// A row pill's left padding before its icon, and its right padding after the shortcut or chevron.
const ROW_PAD_L: f32 = 10.0;
const ROW_PAD_R: f32 = 14.0;
/// Where a label starts in a row pill, with and without an icon column (14px icon, 10px gap).
const TEXT_X_ICON: f32 = 36.0;
const TEXT_X_PLAIN: f32 = 12.0;
/// Least room between the longest label and its right-aligned shortcut, and before a submenu chevron.
const SHORTCUT_GAP: f32 = 40.0;
const SUBMENU_GAP: f32 = 24.0;
/// Height of a separator's slot, and how far its line is inset from the pill edges (10px from the popup's).
const SEPARATOR_SLOT: f32 = 12.0;
const SEPARATOR_INSET: f32 = 4.0;

fn measure_shortcut_width(font: &Font, shortcut: &str, _font_px: f32) -> f32 {
    if shortcut.is_empty() {
        return 0.0;
    }
    let shortcut = crate::display::shortcut_shown(shortcut, cfg!(target_os = "macos"));
    let px = crate::theme::TypeScale::DEFAULT.caption.size;
    (font.measure(&shortcut, px).x + 12.0).max(20.0)
}

fn draw_shortcut_pills(
    c: &mut Canvas,
    font: &Font,
    shortcut: &str,
    row: Rect,
    _font_px: f32,
    theme: &crate::Theme,
) {
    if shortcut.is_empty() {
        return;
    }
    let w = measure_shortcut_width(font, shortcut, 0.0);
    let origin = Vec2::new(
        (row.right() - w - 8.0).round(),
        (row.y + (row.height - 20.0) * 0.5).round(),
    );
    let shown = crate::display::shortcut_shown(shortcut, cfg!(target_os = "macos"));
    crate::controls::paint_keycap(c, font, &shown, origin, theme);
}

fn draw_menu_item_icon(
    c: &mut Canvas,
    font: &Font,
    icon_name: &str,
    checked: bool,
    row: Rect,
    font_px: f32,
    color: Color,
    scale: f32,
) {
    let icon_rect = Rect::new(
        row.x + ROW_PAD_L,
        row.y + (row.height - 14.0) * 0.5,
        14.0,
        14.0,
    );
    if checked {
        if let Some(ch) = codicon_char("check") {
            draw_codicon(c, ch, icon_rect, color, scale);
        } else {
            let ty = row.y + (row.height - font.line_height(font_px)) * 0.5;
            c.text(
                font,
                "✓",
                Vec2::new(row.x + ROW_PAD_L + 1.0, ty),
                font_px,
                color,
            );
        }
    } else if !icon_name.is_empty() {
        if let Some(ch) = codicon_char(icon_name) {
            draw_codicon(c, ch, icon_rect, color, scale);
        }
    }
}

fn draw_submenu_chevron(
    c: &mut Canvas,
    font: &Font,
    row: Rect,
    font_px: f32,
    color: Color,
    scale: f32,
) {
    let rect = Rect::new(
        row.right() - 8.0 - 12.0,
        row.y + (row.height - 12.0) * 0.5,
        12.0,
        12.0,
    );
    if let Some(ch) = codicon_char("chevron-right") {
        draw_codicon(c, ch, rect, color, scale);
    } else {
        let ty = row.y + (row.height - font.line_height(font_px)) * 0.5;
        c.text(font, "›", Vec2::new(row.right() - 18.0, ty), font_px, color);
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
    scale: f32,
) {
    let reserve_icon = menu_has_icon_column(menu);
    let _ = shortcut_segments;
    for (i, item) in menu.items.iter().enumerate() {
        if !menu.is_item_shown(i) {
            continue;
        }
        let Some(row) = rows.get(i).copied() else {
            continue;
        };
        if item.is_separator {
            let y = (row.y + row.height * 0.5).round();
            c.line(
                Vec2::new(row.x + SEPARATOR_INSET, y),
                Vec2::new(row.right() - SEPARATOR_INSET, y),
                1.0,
                if theme.is_dark() {
                    Color::rgba(1.0, 1.0, 1.0, 0.07)
                } else {
                    theme.border
                },
            );
            continue;
        }
        if keyed == Some(i) {
            paint_popup_highlight(c, row, theme, item.is_destructive);
        }
        let icon_color = if !item.enabled {
            theme.muted.with_alpha(0.55)
        } else if item.is_destructive {
            theme.danger
        } else {
            theme.muted
        };
        if reserve_icon {
            draw_menu_item_icon(
                c,
                font,
                &item.icon,
                item.checked,
                row,
                font_px,
                icon_color,
                scale,
            );
        }
        let text_x = if reserve_icon {
            row.x + TEXT_X_ICON
        } else {
            row.x + TEXT_X_PLAIN
        };
        let color = if !item.enabled {
            theme.muted
        } else if item.is_destructive {
            theme.danger
        } else {
            theme.text
        };
        let label = menu_text(&item.label);
        let ty = optical_text_y(font, font_px, row);
        c.text(font, &label, Vec2::new(text_x, ty), font_px, color);
        if item.submenu.is_some() {
            draw_submenu_chevron(c, font, row, font_px, theme.muted, scale);
        } else if !item.shortcut.is_empty() {
            draw_shortcut_pills(c, font, &item.shortcut, row, font_px, theme);
        }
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
    pad_x: f32,
    font_px: f32,
    text_scale: f32,
    open_panel: MenuPanelState,
    hovered_title: Option<usize>,
    popup_bounds: Vec<Rect>, // root + nested submenu bounds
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
        self.font_px = 14.0 * scale;
        self.row_h = 28.0 * scale;
        self.pad_x = 13.0 * scale;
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
            pad_x: 13.0,
            font_px: 14.0,
            text_scale: 1.0,
            open_panel: MenuPanelState::root(),
            hovered_title: None,
            popup_bounds: Vec::new(),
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

    /// Intrinsic width needed to show all visible menu titles (no folding).
    pub fn ideal_width(&self, font: &Font) -> f32 {
        let mut w = 0.0f32;
        for menu in &self.controller.model.menus {
            if !menu.visible {
                continue;
            }
            let title = menu_text(&menu.title);
            w += (font.measure(&title, self.font_px).x + self.pad_x * 2.0).max(40.0);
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
                (font.measure(&title, self.font_px).x + self.pad_x * 2.0).max(40.0)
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
            let w = font.measure(title, self.font_px).x + self.pad_x * 2.0;
            let remaining = visible.len() - idx - 1;
            let reserve = if remaining > 0 { overflow_w } else { 0.0 };
            if x + w + reserve > bounds.right() && !out.is_empty() {
                break;
            }
            let r = Rect::new(x, bounds.y, w.max(40.0), bounds.height.max(self.row_h));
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

    fn open_root_menu(&self) -> Option<&MenuModel> {
        let open = self.controller.state.open?;
        self.controller.model.menus.get(open)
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
        let row_h = crate::theme::ThemeMetrics::MENU_ROW_H * self.text_scale;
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
                SUBMENU_GAP + 12.0 + ROW_PAD_R
            } else if !item.shortcut.is_empty() {
                SHORTCUT_GAP
                    + ROW_PAD_R
                    + measure_shortcut_width(&self.popup_font, &item.shortcut, font_px)
            } else {
                ROW_PAD_R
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

    fn menu_at_level<'a>(&'a self, root: &'a MenuModel, level: usize) -> &'a MenuModel {
        let mut cur = root;
        for &idx in self.open_panel.active_path.iter().take(level) {
            if let Some(item) = cur.items.get(idx) {
                if let Some(sub) = &item.submenu {
                    cur = sub;
                    continue;
                }
            }
            break;
        }
        cur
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
        let w = font.measure(&hint.text, 13.0).x + 24.0;
        let h = 28.0;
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
                paint.scale,
            );
        });
    }
}

/// What a popup menu sits on: the skin's `menu` style with the `menu_gutter` ramp in the 24 pixel strip along its left
/// (C# `MenuPanel.Paint`) when the skin has one, else `Elevation::E2` floating surface with `radius = 12`.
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
    crate::theme::paint_elevation(
        c,
        rect,
        crate::theme::ThemeMetrics::RADIUS_LG,
        theme.floating(),
        crate::theme::Elevation::E2,
        theme,
    );
}

fn paint_popup_highlight(c: &mut Canvas, row: Rect, theme: &crate::Theme, destructive: bool) {
    let tint = if destructive {
        theme.danger
    } else {
        theme.accent
    };
    c.rounded_rect(row, 5.0, tint.with_alpha(0.20));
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
            w += (font.measure(&title, self.font_px).x + self.pad_x * 2.0).max(40.0);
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
            c.fill_rect(ctx.bounds, ctx.theme.surface);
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
                    paint_popup_highlight(c, r, ctx.theme, false);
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
                ctx.theme.text,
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
            let ink = if hint.missed {
                ctx.theme.danger
            } else {
                ctx.theme.text
            };
            let c = &mut *ctx.canvas;
            c.shadow(rect, 6.0, 8.0, Color::BLACK.with_alpha(0.3 * alpha));
            c.rounded_rect(rect, 6.0, ctx.theme.elevated.with_alpha(alpha));
            c.stroke_rect(
                rect,
                6.0,
                1.0,
                ctx.theme.border.with_alpha(ctx.theme.border.a * alpha),
            );
            c.text(
                ctx.font,
                &hint.text,
                Vec2::new(
                    rect.x + 12.0,
                    rect.y + (rect.height - ctx.font.line_height(13.0)) * 0.5,
                ),
                13.0,
                ink.with_alpha(alpha),
            );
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
    title: String,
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
    #[allow(dead_code)]
    const DEFAULT_FOOTER: &'static str =
        "↑↓ to select · Enter or click to run · Esc or click outside to close";

    pub fn new(title: impl Into<String>, items: Vec<Choice>) -> Self {
        Self {
            title: title.into(),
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
                let radius = crate::theme::ThemeMetrics::RADIUS_XL;
                crate::theme::paint_elevation(
                    c,
                    b,
                    radius,
                    theme.floating(),
                    crate::theme::Elevation::E3,
                    theme,
                );

                // 48px header zone: 4px + 40px input + 4px hairline divider.
                let input = Rect::new(b.x + 8.0, b.y + 4.0, b.width - 16.0, 40.0);
                let q = if self.query.is_empty() {
                    self.placeholder.as_str()
                } else {
                    self.query.as_str()
                };
                let q_color = if self.query.is_empty() {
                    theme.text_dim()
                } else {
                    theme.text
                };
                let q_px = theme.type_scale().subtitle.size;
                c.text(
                    font,
                    q,
                    Vec2::new(input.x + 10.0, optical_text_y(font, q_px, input)),
                    q_px,
                    q_color,
                );
                if let Some(chord) = &self.chord_preview {
                    let w = measure_shortcut_width(font, chord, 0.0);
                    crate::controls::paint_keycap(
                        c,
                        font,
                        chord,
                        Vec2::new(
                            (input.right() - w - 8.0).round(),
                            (input.y + (input.height - 20.0) * 0.5).round(),
                        ),
                        theme,
                    );
                }
                c.fill_rect(
                    Rect::new(b.x + 1.0, b.y + 47.0, (b.width - 2.0).max(0.0), 1.0),
                    theme.hairline(),
                );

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
                        c.rounded_rect(pill, 6.0, theme.accent_tint());
                        let label = format!("= {res}");
                        c.text(
                            &font.semibold(),
                            &label,
                            Vec2::new(pill.x + 10.0, optical_text_y(font, 14.0, pill)),
                            14.0,
                            theme.text,
                        );
                        let badge = "Enter to copy";
                        let bw = font.measure(badge, 12.0).x;
                        c.text(
                            font,
                            badge,
                            Vec2::new(pill.right() - bw - 10.0, optical_text_y(font, 12.0, pill)),
                            12.0,
                            theme.accent_text(),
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
                            c.rounded_rect(pill, 6.0, theme.accent.with_alpha(0.20));
                        }
                        let x = pill.x + 10.0;
                        if choice.header {
                            c.text(
                                font,
                                &choice.text,
                                Vec2::new(x, optical_text_y(font, 12.0, pill)),
                                12.0,
                                theme.text_dim(),
                            );
                            continue;
                        }
                        let label = choice.display_text();
                        let disabled = self.disabled.contains(&choice.id);
                        let spans = match_spans(&label, &self.chooser.query);
                        let ty = optical_text_y(font, 13.5, pill);
                        let match_ink = if selected && theme.is_dark() {
                            Color::rgb8(0xFF, 0xFF, 0xFF)
                        } else if selected {
                            theme.text
                        } else {
                            theme.accent_text()
                        };
                        if let Some(sep) = label.find(": ") {
                            let prefix_end = sep + 2;
                            let prefix = &label[..prefix_end];
                            let name = &label[prefix_end..];
                            c.text(font, prefix, Vec2::new(x, ty), 13.5, theme.text_dim());
                            // Use shaped caret offset so the trailing space after ": " is never trimmed.
                            let name_x = x + font.offset_of(&label, prefix_end, 13.5);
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
                                13.5,
                                if disabled { theme.text_dim() } else { theme.text },
                                match_ink,
                                &name_spans,
                            );
                        } else {
                            draw_highlighted_text(
                                c,
                                &semibold,
                                &label,
                                Vec2::new(x, ty),
                                13.5,
                                if disabled { theme.text_dim() } else { theme.text },
                                match_ink,
                                &spans,
                            );
                        }
                        if !choice.detail.is_empty() {
                            let detail_x = pill.right() - 10.0 - font.measure(&choice.detail, 12.0).x;
                            c.text(
                                font,
                                &choice.detail,
                                Vec2::new(detail_x.max(x + 120.0), optical_text_y(font, 12.0, pill)),
                                12.0,
                                theme.text_dim(),
                            );
                        } else if !choice.keys.is_empty() {
                            let keys = &choice.keys;
                            let kw = measure_shortcut_width(font, keys, 0.0);
                            crate::controls::paint_keycap(
                                c,
                                font,
                                keys,
                                Vec2::new(
                                    (pill.right() - kw - 8.0).max(x + 120.0).round(),
                                    (pill.y + (pill.height - 20.0) * 0.5).round(),
                                ),
                                theme,
                            );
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
            assert_eq!(
                MenuBarController::mnemonic_of(authored),
                Some(letter),
                "{authored}"
            );
        }
    }

    #[test]
    fn command_palette_calculator_evaluates_math() {
        let mut p = CommandPalette::new("Quick Open", vec![]);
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
            "Commands",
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

/// Context popup menu widget (standalone).
pub struct ContextMenu {
    popup_font: Font,
    menu: MenuModel,
    panel: MenuPanelState,
    open: bool,
    anchor: Rect,
    age: f32,
    scroll: f32,
    /// Whether it was up at the last tick, how far it has gone since it was put away, and the row that was lit.
    was_open: bool,
    exit_age: f32,
    lit: std::cell::Cell<Option<usize>>,
}

impl ContextMenu {
    pub fn new(menu: MenuModel) -> Self {
        Self {
            menu,
            popup_font: Font::inter(),
            panel: MenuPanelState::root(),
            open: false,
            anchor: Rect::new(0.0, 0.0, 0.0, 0.0),
            age: POPUP_TIME,
            scroll: 0.0,
            was_open: false,
            exit_age: POPUP_EXIT_TIME,
            lit: std::cell::Cell::new(None),
        }
    }

    pub fn set_menu(&mut self, menu: MenuModel) {
        self.menu = menu;
    }

    pub fn open_at(&mut self, x: f32, y: f32) {
        self.anchor = Rect::new(x, y, 0.0, 0.0);
        self.open = true;
        self.age = if Appearance::motion_speed() > 0.0 {
            0.0
        } else {
            POPUP_TIME
        };
        self.panel.reset();
        self.panel.key_first(&self.menu);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.panel.reset();
    }
    pub fn is_open(&self) -> bool {
        self.open
    }

    fn layout(&self, viewport: Rect) -> (Rect, Vec<Rect>) {
        let mut w = POPUP_MIN_WIDTH;
        let mut h = POPUP_PAD * 2.0;
        let row_h = crate::theme::ThemeMetrics::MENU_ROW_H;
        let font_px = 13.0f32;
        let reserve_icon = menu_has_icon_column(&self.menu);
        let extra_left = if reserve_icon {
            TEXT_X_ICON
        } else {
            TEXT_X_PLAIN
        } + POPUP_PAD * 2.0;
        for (i, item) in self.menu.items.iter().enumerate() {
            if !self.menu.is_item_shown(i) {
                continue;
            }
            if item.is_separator {
                h += SEPARATOR_SLOT;
                continue;
            }
            let label = menu_text(&item.label);
            let sc_w = if item.submenu.is_some() {
                SUBMENU_GAP + 12.0 + ROW_PAD_R
            } else if !item.shortcut.is_empty() {
                SHORTCUT_GAP
                    + ROW_PAD_R
                    + measure_shortcut_width(&self.popup_font, &item.shortcut, font_px)
            } else {
                ROW_PAD_R
            };
            w = w.max(self.popup_font.measure(&label, font_px).x + extra_left + sc_w);
            h += row_h;
        }
        let max_h = (viewport.height * MAX_POPUP_HEIGHT_FRAC).max(row_h);
        let shown_h = h.min(max_h);
        let max_scroll = (h - shown_h).max(0.0);
        let scroll = self.scroll.clamp(0.0, max_scroll);
        let placed = place_popup(
            MenuPlacement::AtPoint,
            w.min(440.0),
            shown_h,
            to_ui_rect(self.anchor),
            UiRect::default(),
            to_ui_rect(viewport),
            4.0,
        );
        let rect = clamp_rect_to_viewport(from_ui_rect(placed), viewport);
        let mut rows = Vec::new();
        let mut y = rect.y + POPUP_PAD - scroll;
        for (i, item) in self.menu.items.iter().enumerate() {
            if !self.menu.is_item_shown(i) {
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
}

impl Widget for ContextMenu {
    fn prepare_measure(&mut self, font: &Font) -> bool {
        if self.popup_font.id() == font.id() {
            return false;
        }
        self.popup_font = font.clone();
        true
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, available.y)
    }
    fn paint(&self, _ctx: &mut Paint<'_>) {}
    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.open && self.age < POPUP_TIME {
            self.age = (self.age + dt.max(0.0)).min(POPUP_TIME);
            ctx.redraw();
        }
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
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open {
            return;
        }
        let (rect, rows) = self.layout(ctx.viewport);
        match &event.event {
            InputEvent::Scroll(scroll) => {
                let step = -menu_scroll(scroll, ctx.viewport);
                if step.abs() > 0.01 {
                    self.scroll = (self.scroll + step).max(0.0);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(p) if p.phase == Phase::Down => {
                if rect_contains(rect, p.position) {
                    for (idx, row) in rows.iter().enumerate() {
                        if self.menu.is_item_shown(idx) && rect_contains(*row, p.position) {
                            let item = &self.menu.items[idx];
                            if !item.is_separator && item.enabled {
                                if let Some(id) = item.id {
                                    ctx.emit(Action::Command(id));
                                    self.close();
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                            }
                        }
                    }
                    ctx.consume();
                } else {
                    self.close();
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Key { key, down, .. } if *down => {
                if let Some(k) = key_to_menu_key(*key) {
                    let res = self.panel.move_key(&self.menu, k);
                    if let MenuKeyResult::Picked(id) = res {
                        ctx.emit(Action::Command(id));
                        self.close();
                    }
                    if matches!(res, MenuKeyResult::Close) {
                        self.close();
                    }
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }
    fn overlay_bounds(&self, _bounds: Rect, viewport: Rect) -> Option<Rect> {
        if !self.open && self.exit_age >= POPUP_EXIT_TIME {
            return None;
        }
        Some(self.layout(viewport).0)
    }
    /// Only an open menu takes the pointer, one on its way out does not.
    fn overlay_hit_bounds(&self, _bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.open.then(|| self.layout(viewport).0)
    }
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.open.then_some(Cursor::Pointer)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let going = !self.open;
        if going && self.exit_age >= POPUP_EXIT_TIME {
            return;
        }
        let (rect, rows) = self.layout(ctx.viewport);
        let (alpha, scale, dy) = if going {
            let (a, d) = popup_exit(self.exit_age);
            (a, 1.0, d)
        } else {
            popup_entrance(self.age)
        };
        let mid = rect.center();
        let xform = glam::Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            mid * (1.0 - scale) + Vec2::new(0.0, dy),
        );
        ctx.canvas.transformed(xform, |c| {
            c.with_opacity(alpha, |c| {
                paint_popup_surface(c, rect, ctx.theme);
                let inner = rect.inset(horizon_core::Insets::new(0.0, POPUP_PAD, 0.0, POPUP_PAD));
                c.clipped(inner, |c| {
                    if !going {
                        self.lit.set(self.panel.keyed.first().copied().flatten());
                    }
                    let keyed = self.lit.get();
                    draw_menu_rows(
                        c, ctx.font, ctx.theme, &self.menu, &rows, keyed, 13.0, ctx.scale,
                    );
                });
            })
        });
    }
    fn focusable(&self) -> bool {
        true
    }
}
