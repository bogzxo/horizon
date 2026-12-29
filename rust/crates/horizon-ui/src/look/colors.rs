//! The colors of a theme by what they are for, worked out of the few it writes down.

use horizon_core::Color;

use super::{Density, Family, Ink, Rows, line, space};
use crate::rich_text::syntax_color;
use crate::theme::{
    READABLE_CONTRAST, Theme, Tone, composite, contrast_ratio, ensure_contrast, opaque_over_black,
    towards,
};

/// What a line or a mark needs against its ground, less than a text.
const SEEN_CONTRAST: f32 = 3.0;

/// White or black, whichever reads better on `fill`. Black has a touch of the fill in it where it still reads well then.
#[must_use]
pub fn ink_on(fill: Color) -> Color {
    let fill = opaque_over_black(fill);
    let on_fill = |ink: Color| contrast_ratio(ink, fill);
    let soft = towards(fill, Color::BLACK, 0.86);
    if on_fill(soft) >= on_fill(Color::WHITE).max(READABLE_CONTRAST) {
        soft
    } else if on_fill(Color::WHITE) >= READABLE_CONTRAST {
        Color::WHITE
    } else {
        // On a fill of middle brightness only one of the two pure ones reads.
        Color::BLACK
    }
}

/// A color of the theme's strength for a kind, so that it reads on a card of a dark and of a light theme.
fn tinted(theme: &Theme, hue: f32, saturation: f32) -> Color {
    let value = if theme.is_dark() { 0.95 } else { 0.55 };
    ensure_contrast(
        Color::from_hsva(hue, saturation, value, 1.0),
        theme.card(),
        READABLE_CONTRAST,
    )
}

impl Theme {
    /// The title bar and the line of status.
    #[must_use]
    pub fn bar(&self) -> Color {
        towards(
            self.surface.with_alpha(1.0),
            self.background.with_alpha(1.0),
            0.45,
        )
        .with_alpha(self.surface.a)
    }

    /// A panel.
    #[must_use]
    pub fn panel(&self) -> Color {
        self.surface
    }

    /// What stands out of a panel a little: a card, a row under the pointer.
    #[must_use]
    pub fn card(&self) -> Color {
        towards(self.surface.with_alpha(1.0), self.filled(), 0.52).with_alpha(1.0)
    }

    /// A button that is filled.
    #[must_use]
    pub fn filled(&self) -> Color {
        let [ground, stands_out] = [self.surface, self.elevated].map(|color| color.with_alpha(1.0));
        if !self.is_dark() {
            // Paper has nothing brighter than itself, so a button on it is darker.
            return towards(ground, self.text.with_alpha(1.0), 0.09);
        }
        let is_brighter = stands_out.luminance() > ground.luminance();
        if is_brighter && contrast_ratio(stands_out, ground) >= 1.2 {
            stands_out
        } else {
            self.raised().with_alpha(1.0)
        }
    }

    /// The same under the pointer.
    #[must_use]
    pub fn filled_over(&self) -> Color {
        towards(self.filled(), self.text.with_alpha(1.0), 0.09)
    }

    /// What floats over the rest. Not quite opaque over a scene.
    #[must_use]
    pub fn plate(&self) -> Color {
        self.surface.with_alpha(0.95)
    }

    /// What opens over the rest, such as a menu or a dialog. Opaque, because there is text below it.
    #[must_use]
    pub fn popup(&self) -> Color {
        self.surface.with_alpha(1.0)
    }

    /// The line between two panels or two parts.
    #[must_use]
    pub fn line(&self) -> Color {
        // A line of a theme is often white with little strength, and one over another would be brighter where they cross.
        let ground = opaque_over_black(self.surface);
        composite(
            if self.border.a > 0.0 {
                self.border
            } else {
                self.text.with_alpha(0.09)
            },
            ground,
        )
    }

    /// The line around a field that shows a value nobody has set.
    #[must_use]
    pub fn faint_line(&self) -> Color {
        self.text.with_alpha(0.06)
    }

    /// The line around something that would not be seen without it, such as a box to tick. Three to one against a panel.
    #[must_use]
    pub fn edge(&self) -> Color {
        ensure_contrast(self.line(), opaque_over_black(self.surface), 3.0)
    }

    /// Text.
    #[must_use]
    pub fn ink(&self) -> Color {
        self.text
    }

    /// What stands beside the main thing. It reads on a panel as well as on a card.
    #[must_use]
    pub fn quiet(&self) -> Color {
        ensure_contrast(
            composite(self.muted, opaque_over_black(self.surface)),
            self.card(),
            READABLE_CONTRAST,
        )
    }

    /// The fill behind what is chosen, clear enough for any ground.
    #[must_use]
    pub fn chosen(&self) -> Color {
        self.accent
            .with_alpha(if self.is_dark() { 0.15 } else { 0.13 })
    }

    /// The text and the icon on it.
    #[must_use]
    pub fn chosen_ink(&self) -> Color {
        let [hue, saturation, value, _] = self.accent.to_hsva();
        let ink = if self.is_dark() {
            Color::from_hsva(hue, saturation * 0.62, value.max(1.0), 1.0)
        } else {
            Color::from_hsva(hue, saturation, value * 0.72, 1.0)
        };
        ensure_contrast(
            ink,
            composite(self.chosen(), self.card()),
            READABLE_CONTRAST,
        )
    }

    /// What runs, and the button that makes it run.
    #[must_use]
    pub fn go(&self) -> Color {
        self.success.with_alpha(1.0)
    }

    /// What is held or waits for somebody.
    #[must_use]
    pub fn held(&self) -> Color {
        ensure_contrast(
            self.warning().with_alpha(1.0),
            self.card(),
            READABLE_CONTRAST,
        )
    }

    /// Something went wrong.
    #[must_use]
    pub fn wrong(&self) -> Color {
        ensure_contrast(self.danger.with_alpha(1.0), self.card(), READABLE_CONTRAST)
    }

    /// The ink of a small text that is about this.
    #[must_use]
    pub fn ink_of(&self, tone: Tone) -> Color {
        match tone {
            Tone::Neutral => self.quiet(),
            Tone::Accent => self.chosen_ink(),
            Tone::Success => self.go(),
            Tone::Warning => self.held(),
            Tone::Danger => self.wrong(),
            Tone::Info => {
                ensure_contrast(self.info().with_alpha(1.0), self.card(), READABLE_CONTRAST)
            }
        }
    }

    /// The color of something that a program names by what it is.
    #[must_use]
    pub fn ink_by(&self, ink: Ink) -> Color {
        match ink {
            Ink::Tone(tone) => self.ink_of(tone),
            Ink::Code(kind) => syntax_color(self, kind),
            Ink::Kind(family) => self.kind(family),
        }
    }

    /// The knob of a slider or of a switch.
    #[must_use]
    pub fn knob(&self) -> Color {
        if self.is_dark() {
            towards(self.accent.with_alpha(1.0), Color::WHITE, 0.92)
        } else {
            Color::WHITE
        }
    }

    /// The ring around what has the keyboard.
    #[must_use]
    pub fn ring(&self) -> Color {
        ensure_contrast(
            self.accent.with_alpha(1.0),
            opaque_over_black(self.surface),
            READABLE_CONTRAST,
        )
    }

    /// The shadow below what floats.
    #[must_use]
    pub fn shade(&self) -> Color {
        Color::BLACK.with_alpha(if self.is_dark() { 0.4 } else { 0.18 })
    }

    /// The colors of the three axes, the same in the Inspector and at the handles in the view.
    #[must_use]
    pub fn axis(&self, axis: usize) -> Color {
        let [hue, saturation] = [[357.0, 0.56], [136.0, 0.44], [213.0, 0.59]][axis.min(2)];
        let value = if self.is_dark() {
            [0.9, 0.76, 0.9][axis.min(2)]
        } else {
            0.7
        };
        // They are lines and points, which have to be seen on the brightest ground of a light theme.
        let color = Color::from_hsva(hue, saturation, value, 1.0);
        ensure_contrast(color, self.surface.with_alpha(1.0), SEEN_CONTRAST)
    }

    /// The color of the icon of a kind, for a card without a thumbnail.
    #[must_use]
    pub fn kind(&self, kind: Family) -> Color {
        let [hue, saturation] = match kind {
            Family::Script => [265.0, 0.42],
            Family::Scene => [145.0, 0.4],
            Family::Model => [213.0, 0.4],
            Family::Motion => [180.0, 0.4],
            Family::Material => [340.0, 0.42],
            Family::Sound => [48.0, 0.52],
            Family::Weather => [205.0, 0.5],
            Family::Other => return self.quiet(),
        };
        tinted(self, hue, saturation)
    }

    /// How high the rows of a list and of a form are.
    #[must_use]
    pub fn rows(&self) -> Rows {
        let line = self.row_height(Density::Comfortable.row());
        // A tree has a pixel less than a line of fields, as its rows have no box to keep apart.
        Rows {
            line,
            field: line - space::TIGHT,
            list: line - line::THIN,
            part: line + space::TIGHT,
        }
    }
}
