//! How the controls of Horizon look when no skin has art for them: one table of sizes, distances and times, the colors that
//! come out of a [`Theme`](crate::Theme), and the drawing of what is shown in many places.
//!
//! A control or a panel writes no color and no distance of its own. It takes a number from here and a color from its theme,
//! by what it is for ([`Theme::panel`](crate::Theme::panel), [`Theme::quiet`](crate::Theme::quiet)), so that each theme has all
//! of them and none has to write them down. [`parts`] draws a word on its line, a button, a field, a tab, for a widget that
//! draws itself. The controls of this crate are drawn with the same functions.
//!
//! What the colors mean is the same everywhere. The accent is for what is chosen or active and for the main button of a
//! place. Green is for what runs or makes something run, amber for what is held or needs somebody. A question that runs
//! foreign code or can't be undone has no button in the accent, both of its answers weigh the same.

mod colors;
pub mod files;
mod icons;
pub mod parts;
pub mod tool_rows;
pub mod tabs;

pub use colors::ink_on;
pub use icons::Icon;
pub use parts::{Face, Joins, Variant};

/// Sizes of text, in pixels at 100 %.
pub mod text {
    /// The title of a page, such as the welcome screen.
    pub const PAGE: f32 = 24.0;
    /// The title of a dialog or of a part of a page.
    pub const HEAD: f32 = 17.0;
    /// Names, values and titles. A title is bold.
    pub const NAME: f32 = 14.0;
    /// What stands beside a name.
    pub const SIDE: f32 = 13.0;
    /// Below a thumbnail, on a badge and for a key.
    pub const SMALL: f32 = 12.0;
}

/// Distances between things.
pub mod space {
    pub const HAIR: f32 = 2.0;
    /// Between things that belong together, such as three numbers of one position.
    pub const TIGHT: f32 = 4.0;
    pub const NEAR: f32 = 6.0;
    /// Between an icon and its name, and inside of a field.
    pub const INNER: f32 = 8.0;
    pub const GAP: f32 = 10.0;
    /// Between the edge of a panel and what is in it.
    pub const EDGE: f32 = 14.0;
    /// Between the parts of a page.
    pub const APART: f32 = 24.0;
    /// How much further in the children of a row begin.
    pub const STEP: f32 = 18.0;
}

/// How round a corner is.
pub mod corner {
    /// A field, a row that is chosen, a badge.
    pub const FIELD: f32 = 4.0;
    /// A button, a card, a thumbnail.
    pub const BUTTON: f32 = 6.0;
    /// What floats over the rest: a menu, a dialog, the plate of the tools.
    pub const FLOAT: f32 = 8.0;
}

/// How thick a line is.
pub mod line {
    pub const THIN: f32 = 1.0;
    /// The line under the chosen tab, the ring of the keyboard, the frame of a chosen card.
    pub const MARK: f32 = 2.0;
    /// Where the next letter goes.
    pub const CARET: f32 = 1.5;
}

/// How high the parts are that don't follow the density.
pub mod height {
    /// The title bar, and the bar with the scenes and Play.
    pub const BAR: f32 = 44.0;
    /// The head of a panel, with its title or its tabs.
    pub const HEAD: f32 = 40.0;
    pub const BUTTON: f32 = 30.0;
    pub const CHIP: f32 = 22.0;
    pub const BADGE: f32 = 18.0;
    pub const STATUS: f32 = 26.0;
    /// The head of a dialog that fills a window of its own, with its title and a search.
    pub const DIALOG: f32 = 56.0;
    /// The foot of a dialog, with its buttons.
    pub const FOOT: f32 = 54.0;
    /// The place of an icon in the activity bar, which is a little wider than high.
    pub const RAIL: f32 = 42.0;
    /// The line that is left of the closed panel.
    pub const STRIP: f32 = 36.0;
}

/// How wide the parts are that don't follow what is in them.
pub mod width {
    /// The activity bar.
    pub const RAIL: f32 = 48.0;
    /// A field to type in: at least, and at most for what is in it.
    pub const FIELD: [f32; 2] = [120.0, 320.0];
    /// The search in the head of a dialog: at least, and at most.
    pub const SEARCH: [f32; 2] = [200.0, 360.0];
    /// The field of a number.
    pub const NUMBER: f32 = 96.0;
    /// A few sentences, so that no line of them is too long to read.
    pub const WORDS: f32 = 320.0;
    /// A card with a preview of what is written beside it, where there is room.
    pub const PREVIEW: f32 = 440.0;
    /// The list of everything that can be done or found.
    pub const PALETTE: f32 = 576.0;
}

/// How large an icon is.
pub mod icon {
    pub const USUAL: f32 = 16.0;
    /// The arrow that folds a part, and the one of a field with a list.
    pub const ARROW: f32 = 12.0;
    /// One of the activity bar.
    pub const RAIL: f32 = 22.0;
    /// The mark beside the name of the program.
    pub const MARK: f32 = 80.0;
}

/// The parts of a control.
pub mod control {
    pub const SWITCH: [f32; 2] = [32.0, 18.0];
    /// How far the knob of a switch is away from its edge.
    pub const SWITCH_ROOM: f32 = 2.0;
    pub const TRACK: f32 = 4.0;
    pub const KNOB: f32 = 7.0;
    pub const DOT: f32 = 2.0;
    /// The point of a breakpoint, or of a value that has changed.
    pub const POINT: f32 = 3.5;
    pub const SWATCH: f32 = 16.0;
}

/// A card with a thumbnail and its name below.
pub mod card {
    pub const WIDTH: f32 = 136.0;
    pub const PICTURE: f32 = 92.0;
    /// The side of a small image used to select a value in a Details panel.
    pub const PICTURE_CHOICE: [f32; 2] = [48.0, 56.0];
    pub const WORDS: f32 = 40.0;
    /// The height of the words of a card that has them on it.
    pub const CAPTION: f32 = 62.0;
    /// How much of the height of its thumbnail the icon of a file fills that has no thumbnail of its own.
    pub const SIGN: f32 = 0.5;
}

/// How long a motion takes, in seconds. With less motion in the system's settings it takes no time at all.
pub mod time {
    /// A color under the pointer.
    pub const QUICK: f32 = 0.08;
    /// Something that opens or moves.
    pub const CALM: f32 = 0.15;
}

/// How close the rows of a list stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub const ALL: [Self; 2] = [Self::Comfortable, Self::Compact];

    /// What the settings write.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Compact => "compact",
        }
    }

    #[must_use]
    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|density| density.key() == key)
    }

    /// The height of a row, which the theme carries to everything that draws rows.
    #[must_use]
    pub const fn row(self) -> f32 {
        match self {
            Self::Comfortable => 28.0,
            Self::Compact => 24.0,
        }
    }
}

/// How high rows are, and what is in them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rows {
    /// A line of the Inspector or of the settings.
    pub line: f32,
    /// The field in it.
    pub field: f32,
    /// A row of a tree or a list.
    pub list: f32,
    /// The line with the name of a part.
    pub part: f32,
}

/// What a control is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum State {
    #[default]
    Rest,
    /// Under the pointer.
    Over,
    Pressed,
    /// It can't be used now.
    Off,
}

impl State {
    #[must_use]
    pub const fn over(is_over: bool) -> Self {
        if is_over { Self::Over } else { Self::Rest }
    }

    #[must_use]
    pub const fn unless_off(self, is_off: bool) -> Self {
        if is_off { Self::Off } else { self }
    }
}

/// How far text and fill of something go back that can't be used now.
pub const OFF: f32 = 0.4;
/// The same for the icon of something that is only for those who look for it.
pub const FAINT: f32 = 0.6;

/// What a drawing takes its color from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// What it means.
    Tone(crate::theme::Tone),
    /// The color it would have in code.
    Code(horizon_syntax::SyntaxKind),
    /// The kind of file or component it is about.
    Kind(Family),
}

impl Default for Ink {
    fn default() -> Self {
        Self::Tone(crate::theme::Tone::Neutral)
    }
}

/// What a file or a component is, for the color of its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Script,
    Scene,
    Model,
    Motion,
    Material,
    Sound,
    Weather,
    Other,
}
