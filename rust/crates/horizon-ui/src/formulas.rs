//! Formulas in LaTeX, as sharp as the text around them.
//!
//! [`Formula::new`] gives a formula at a size of text, and [`Formula::paint`] draws it on the baseline of a line. Rich text
//! and Markdown show the ones between dollars by themselves, and [`FormulaView`] shows one in a place of its own.
//! [`at`], [`block`] and [`lines_together`] say where formulas are in Markdown, for a page that splits its text into parts.
//!
//! All of it needs the feature `formulas`, which brings the fonts and the rules of TeX, about 2 MB. Without it dollars stay
//! dollars.

mod dollars;
#[cfg(feature = "formulas")]
mod drawn;
#[cfg(feature = "formulas")]
mod view;

pub use dollars::{Found, at, block, lines_together};
#[cfg(feature = "formulas")]
pub use drawn::Formula;
#[cfg(feature = "formulas")]
pub use horizon_math::Mistake;
#[cfg(feature = "formulas")]
pub use view::FormulaView;

pub(crate) use dollars::find_outside;
#[cfg(not(feature = "formulas"))]
pub(crate) use left_out::{Formula, Mistake};

/// A formula within rich text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latex {
    /// The LaTeX without its marks.
    pub source: String,
    /// It stands on a line of its own, in place of one within a line.
    pub is_display: bool,
}

/// The formula that `text` begins with, if formulas are shown at all.
pub(crate) fn shown_at(text: &str, before: Option<char>) -> Option<Found<'_>> {
    if cfg!(feature = "formulas") && text.starts_with(['$', '\\']) {
        at(text, before)
    } else {
        None
    }
}

/// A formula with lines for itself, if formulas are shown at all.
pub(crate) fn shown_block(lines: &[&str]) -> Option<(String, usize)> {
    if cfg!(feature = "formulas") {
        block(lines)
    } else {
        None
    }
}

/// Whether a formula could go on in lines that aren't there yet, if formulas are shown at all.
pub(crate) fn may_go_on(lines: &[&str]) -> bool {
    cfg!(feature = "formulas") && dollars::may_go_on(lines)
}

/// How many lines are one because of a formula, if formulas are shown at all.
pub(crate) fn shown_together(lines: &[&str]) -> usize {
    if cfg!(feature = "formulas") {
        lines_together(lines)
    } else {
        lines.len().min(1)
    }
}

/// The same names without the feature, where no formula exists.
#[cfg(not(feature = "formulas"))]
mod left_out {
    use std::sync::Arc;

    use glam::Vec2;
    use horizon_core::Color;
    use horizon_graphics::{Draw2D, Font};

    #[derive(Debug)]
    pub enum Formula {}

    #[derive(Debug)]
    pub struct Mistake {
        pub text: String,
    }

    impl Formula {
        pub fn new(_: &Font, latex: &str, _: bool, _: f32) -> Result<Arc<Self>, Mistake> {
            Err(Mistake {
                text: format!("This program can't show the formula {latex}."),
            })
        }
        pub fn within(
            _: &Font,
            latex: &str,
            is_display: bool,
            px: f32,
            _: f32,
        ) -> Result<Arc<Self>, Mistake> {
            Self::new(&Font::mono(), latex, is_display, px)
        }
        pub fn width(&self) -> f32 {
            match *self {}
        }
        pub fn ascent(&self) -> f32 {
            match *self {}
        }
        pub fn descent(&self) -> f32 {
            match *self {}
        }
        pub fn paint<D: Draw2D>(&self, _: &mut D, _: Vec2, _: Color, _: f32) {
            match *self {}
        }
    }
}
