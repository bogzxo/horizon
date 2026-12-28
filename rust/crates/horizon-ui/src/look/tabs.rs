//! The tabs of a row: flat, as high as the row, with a line below the one in front.

use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::files::kind_of;
use super::parts;
use super::{Icon, OFF, State, corner, height, icon, line, space, text};
use crate::lists::{TabFace, TabShown, middle_cut};
use crate::theme::Theme;

/// Tabs of files. The icon of a tab is the name of its file, for its kind.
pub const FILES: TabFace = TabFace {
    height: height::HEAD,
    gap: 0.0,
    grows: false,
    width: file_width,
    close: file_close,
    paint: paint_file,
};

/// Tabs that are only a word.
pub const WORDS: TabFace = TabFace {
    height: height::HEAD,
    gap: space::GAP,
    grows: false,
    width: word_width,
    close: |_| Rect::ZERO,
    paint: paint_word,
};

/// Tabs of what runs, such as terminals: a dot for how it stands, its name, and a few quiet words that say it.
pub const STATES: TabFace = TabFace {
    height: height::BAR,
    gap: 0.0,
    grows: false,
    width: state_width,
    close: file_close,
    paint: paint_state,
};

/// Tabs of anything: a title, an icon by its name where it has one, a cross where it can be closed. This is what a strip has that
/// nobody gave another look.
pub const USUAL: TabFace = TabFace {
    height: height::STRIP,
    gap: space::HAIR,
    grows: true,
    width: usual_width,
    close: usual_close,
    paint: paint_usual,
};

/// How wide the dot of a state is.
const DOT: f32 = 7.0;

/// The narrowest one, so that a short title can be hit as well.
const LEAST: f32 = 72.0;

/// Where a tab is closed, and what a file that isn't saved has a dot in.
const CLOSE: f32 = icon::USUAL + space::TIGHT;

fn file_width(font: &Font, tab: &TabShown<'_>) -> f32 {
    let mut name = font.measure(tab.label, text::NAME).x.ceil();
    if !tab.note.is_empty() {
        name += space::INNER + font.measure(tab.note, text::SIDE).x.ceil();
    }
    space::EDGE + icon::USUAL + space::INNER + name + space::NEAR + CLOSE + space::NEAR
}

fn file_close(tab: Rect) -> Rect {
    Rect::new(
        tab.right() - space::NEAR - CLOSE,
        tab.center().y - CLOSE * 0.5,
        CLOSE,
        CLOSE,
    )
}

fn paint_file(canvas: &mut Canvas, font: &Font, t: &Theme, tab: &TabShown<'_>) {
    let area = tab.area;
    let ink = if tab.is_active || tab.is_hovered {
        t.ink()
    } else {
        t.quiet()
    };
    let (kind, _) = kind_of(tab.icon.as_ref());
    let sign = Rect::new(area.x + space::EDGE, area.y, icon::USUAL, area.height);
    let color = kind.color(t);
    kind.paint(
        canvas,
        sign,
        icon::USUAL,
        if tab.is_active || tab.is_hovered {
            color
        } else {
            color.with_alpha(color.a * 0.8)
        },
    );
    let (x, close) = (sign.right() + space::INNER, file_close(area));
    let name = Rect::new(x, area.y, (close.x - space::NEAR - x).max(0.0), area.height);
    // The next file takes this tab over.
    let slanted = tab.is_slanted.then(|| font.slanted());
    let end = parts::word(
        canvas,
        slanted.as_ref().unwrap_or(font),
        name,
        tab.label,
        text::NAME,
        ink,
    );
    if !tab.note.is_empty() {
        let x = end + space::INNER;
        let rest = Rect::new(x, name.y, (name.right() - x).max(0.0), name.height);
        parts::word(canvas, font, rest, tab.note, text::SIDE, t.quiet());
    }
    let shows_cross = tab.is_closable
        && (tab.is_close_hovered || !tab.is_unsaved && (tab.is_active || tab.is_hovered));
    if shows_cross {
        paint_cross(canvas, t, close, tab.is_close_hovered);
    } else if tab.is_unsaved {
        parts::dot(canvas, t, close.center());
    }
    if tab.is_active {
        paint_front(canvas, t, area);
    }
}

fn paint_cross(canvas: &mut Canvas, t: &Theme, place: Rect, is_hovered: bool) {
    if is_hovered {
        canvas.rounded_rect(place, corner::FIELD, t.filled());
    }
    let ink = if is_hovered { t.ink() } else { t.quiet() };
    parts::sign(canvas, place, Icon::CLOSE, icon::USUAL, ink);
}

/// The line below the tab in front.
fn paint_front(canvas: &mut Canvas, t: &Theme, tab: Rect) {
    let line = Rect::new(tab.x, tab.bottom() - line::MARK, tab.width, line::MARK);
    canvas.fill_rect(line, t.accent.with_alpha(1.0));
}

/// How much of a tab with a state is taken by all but its words.
fn state_sides(tab: &TabShown<'_>) -> [f32; 2] {
    let dot = tab.dot.map_or(0.0, |_| DOT + space::GAP);
    let cross = if tab.is_closable { space::NEAR * 2.0 + CLOSE } else { space::EDGE };
    [space::EDGE + dot, cross]
}

fn state_width(font: &Font, tab: &TabShown<'_>) -> f32 {
    let [left, right] = state_sides(tab);
    let note = if tab.note.is_empty() { 0.0 } else { space::GAP + font.measure(tab.note, text::SIDE).x.ceil() };
    left + font.measure(tab.label, text::NAME).x.ceil() + note + right
}

fn paint_state(canvas: &mut Canvas, font: &Font, t: &Theme, tab: &TabShown<'_>) {
    let area = tab.area;
    let [left, right] = state_sides(tab);
    if let Some(tone) = tab.dot {
        let middle = area.center().y;
        let dot = Rect::new(area.x + space::EDGE, middle - DOT * 0.5, DOT, DOT);
        canvas.rounded_rect(dot, DOT * 0.5, t.ink_of(tone));
    }
    let ink = if tab.is_active || tab.is_hovered { t.ink() } else { t.quiet() };
    let room = (area.width - left - right).max(0.0);
    let note = if tab.note.is_empty() { 0.0 } else { font.measure(tab.note, text::SIDE).x.ceil() + space::GAP };
    // A long name gives way to the words behind it, which change. Its start and its end say more than its middle.
    let title = middle_cut(font, tab.label, text::NAME, (room - note).max(0.0) + line::THIN);
    let name = Rect::new(area.x + left, area.y, room + line::THIN, area.height);
    let end = parts::word(canvas, font, name, &title, text::NAME, ink);
    if note > 0.0 {
        let x = end + space::GAP;
        let rest = Rect::new(x, area.y, (name.right() - x).max(0.0), area.height);
        parts::word(canvas, font, rest, tab.note, text::SIDE, t.ink_of(tab.note_tone));
    }
    if tab.is_closable && (tab.is_close_hovered || tab.is_active || tab.is_hovered) {
        paint_cross(canvas, t, file_close(area), tab.is_close_hovered);
    }
    if tab.is_active {
        paint_front(canvas, t, area);
    }
}

fn word_width(font: &Font, tab: &TabShown<'_>) -> f32 {
    let name = parts::tab_width(tab.label);
    if tab.note.is_empty() {
        return name;
    }
    name + space::TIGHT + font.measure(tab.note, text::NAME).x.ceil()
}

fn paint_word(canvas: &mut Canvas, font: &Font, t: &Theme, tab: &TabShown<'_>) {
    let state = State::over(tab.is_hovered);
    if tab.note.is_empty() {
        parts::tab(
            canvas,
            font,
            t,
            tab.area,
            tab.label,
            tab.is_active,
            true,
            state,
        );
        return;
    }
    // The note begins where the name ends, also while the name is in bold.
    let name = Rect {
        width: parts::tab_width(tab.label),
        ..tab.area
    };
    parts::tab(canvas, font, t, name, tab.label, tab.is_active, true, state);
    let x = name.right() + space::TIGHT;
    let rest = Rect::new(x, name.y, (tab.area.right() - x).max(0.0), name.height);
    let ink = t.ink_of(tab.note_tone);
    parts::word(canvas, font, rest, tab.note, text::NAME, ink);
}

/// Where the title of a usual tab begins and how far from the right end it has to stop.
fn usual_sides(tab: &TabShown<'_>) -> [f32; 2] {
    let has_icon = !tab.icon.is_empty() && Icon::named(tab.icon).is_some();
    let left = if has_icon {
        space::GAP + icon::USUAL + space::NEAR
    } else {
        space::GAP
    };
    let right = if tab.is_closable {
        space::NEAR * 2.0 + CLOSE
    } else {
        space::GAP
    };
    [left, right].map(|room| room * tab.scale)
}

fn usual_width(font: &Font, tab: &TabShown<'_>) -> f32 {
    let [left, right] = usual_sides(tab);
    (left + font.measure(tab.label, text::NAME * tab.scale).x + right)
        .ceil()
        .max(LEAST * tab.scale)
}

fn usual_close(tab: Rect) -> Rect {
    let scale = tab.height / height::STRIP;
    let side = CLOSE * scale;
    Rect::new(
        tab.right() - space::NEAR * scale - side,
        tab.center().y - side * 0.5,
        side,
        side,
    )
}

fn paint_usual(canvas: &mut Canvas, font: &Font, t: &Theme, tab: &TabShown<'_>) {
    let (area, scale) = (tab.area, tab.scale);
    let [left, right] = usual_sides(tab);
    let is_lit = !tab.is_disabled && (tab.is_active || tab.is_hovered);
    let ink = if is_lit { t.ink() } else { t.quiet() };
    let ink = if tab.is_disabled {
        ink.with_alpha(ink.a * OFF)
    } else {
        ink
    };
    if let Some(sign) = Icon::named(tab.icon).filter(|_| !tab.icon.is_empty()) {
        let place = Rect::new(
            area.x + space::GAP * scale,
            area.y,
            icon::USUAL * scale,
            area.height,
        );
        parts::sign(canvas, place, sign, icon::USUAL * scale, ink);
    }
    let px = text::NAME * scale;
    let room = Rect::new(
        area.x + left,
        area.y,
        (area.width - left - right).max(0.0),
        area.height,
    );
    let slanted = tab.is_slanted.then(|| font.slanted());
    let font = slanted.as_ref().unwrap_or(font);
    // The start of a title and its end say more than its middle.
    let title = middle_cut(font, tab.label, px, room.width + line::THIN);
    let used = font.measure(&title, px).x;
    let x = room.x
        + if tab.is_closable {
            0.0
        } else {
            ((room.width - used) * 0.5).max(0.0)
        };
    parts::word(
        canvas,
        font,
        Rect::new(x, room.y, used + line::THIN, room.height),
        &title,
        px,
        ink,
    );
    if tab.is_closable {
        let close = usual_close(area);
        if tab.is_close_hovered {
            canvas.rounded_rect(close, corner::FIELD, t.filled());
        }
        if tab.is_unsaved && !tab.is_close_hovered {
            parts::dot(canvas, t, close.center());
        } else {
            parts::sign(
                canvas,
                close,
                Icon::CLOSE,
                icon::USUAL * scale,
                if tab.is_close_hovered {
                    t.ink()
                } else {
                    t.quiet()
                },
            );
        }
    }
    if tab.is_active {
        paint_front(canvas, t, area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Tone;

    #[test]
    fn a_chosen_tab_is_as_wide_as_one_that_is_not() {
        let font = Font::ui();
        let shown = |is_active| TabShown {
            area: Rect::ZERO,
            label: "Gate.hor",
            note: "",
            note_tone: Tone::Neutral,
            dot: Some(Tone::Success),
            icon: "Gate.hor",
            is_active,
            is_closable: true,
            is_disabled: false,
            is_slanted: false,
            is_unsaved: false,
            is_hovered: false,
            is_close_hovered: false,
            scale: 1.0,
        };
        for face in [FILES, WORDS, STATES, USUAL] {
            assert_eq!(
                (face.width)(&font, &shown(true)),
                (face.width)(&font, &shown(false))
            );
            let room = (face.width)(&font, &shown(true));
            let area = Rect::new(0.0, 0.0, room, face.height);
            let close = (face.close)(area);
            assert!(
                close.is_empty() || area.contains(close.min()) && area.contains(close.max()),
                "{close:?}"
            );
        }
        assert!(
            parts::bold().measure("Gate.hor", text::NAME).x <= (WORDS.width)(&font, &shown(true))
        );
    }
}
