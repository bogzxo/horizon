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
        if tab.is_close_hovered {
            canvas.rounded_rect(close, corner::FIELD, t.filled());
        }
        parts::sign(
            canvas,
            close,
            Icon::CLOSE,
            icon::USUAL,
            if tab.is_close_hovered {
                t.ink()
            } else {
                t.quiet()
            },
        );
    } else if tab.is_unsaved {
        parts::dot(canvas, t, close.center());
    }
    if tab.is_active {
        canvas.fill_rect(
            Rect::new(area.x, area.bottom() - line::MARK, area.width, line::MARK),
            t.accent.with_alpha(1.0),
        );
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
        canvas.fill_rect(
            Rect::new(area.x, area.bottom() - line::MARK, area.width, line::MARK),
            t.accent.with_alpha(1.0),
        );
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
        for face in [FILES, WORDS, USUAL] {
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
