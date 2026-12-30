//! Formulas in LaTeX, laid out by the rules of TeX. [`layout`] takes the source and gives glyphs, rectangles and outlines
//! with their places, or a [`Mistake`] with the part of the source it is about. Nothing here draws, and no type of the
//! library that does the layout is visible outside.
//!
//! All measures are in em, so that one formula fits every size of text. The origin is at the left end of the baseline,
//! y goes down, and what stands above the baseline has a negative y.
//!
//! ```
//! use horizon_math::{Style, layout};
//!
//! let formula = layout(r"\frac{a}{b}", Style::Inline, &|_| None).unwrap();
//! assert!(formula.ascent > 0.5 && formula.descent > 0.2);
//!
//! let mistake = layout(r"\frac{a}{b", Style::Inline, &|_| None).unwrap_err();
//! assert_eq!(mistake.range, 8..9);
//! ```
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;

use horizon_core::{Color, Rect};
use ratex_font::FontId;
use ratex_layout::{
    FallbackGlyphMetrics, LayoutOptions, layout_with_fallback_metrics, to_display_list,
    validate_layout,
};
use ratex_types::{Color as RatexColor, DisplayItem, DisplayList, MathStyle, PathCommand};

mod face;
mod mistake;

pub use face::Face;
pub use horizon_core::{OutlineStep, Vec2};
pub use mistake::Mistake;

/// Longer sources aren't read. A page of formulas has a few thousand letters.
const LONGEST_SOURCE: usize = 64 * 1024;
/// The stack for a formula with parts within parts. The library goes 32 levels deep, and without optimization that takes
/// more than the one megabyte that the main thread of a program on Windows has. Only what is used of it takes memory.
const STACK: usize = 32 * 1024 * 1024;
/// How wide the stroke of an outline without a filling is, in em.
const STROKE: f32 = 0.04;
/// A dashed line of more dashes is drawn in one piece.
const MOST_DASHES: f64 = 4096.;
/// Stands for the color of the text while the layout runs. No source can name it.
const INK: RatexColor = RatexColor::new(-1., -1., -1., 1.);

/// How much room a formula takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// Within a line of text, `$…$`. Fractions are small and limits stand beside their sign.
    Inline,
    /// In a place of its own, `$$…$$`.
    Display,
}

/// The size of a letter in em, as the font of the text draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LetterSize {
    pub width: f32,
    /// How far it goes above the baseline.
    pub ascent: f32,
    /// How far it goes below the baseline.
    pub descent: f32,
}

/// A formula with the places of all its parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    pub width: f32,
    /// How far it goes above the baseline.
    pub ascent: f32,
    /// How far it goes below the baseline.
    pub descent: f32,
    /// In the order in which they are drawn.
    pub parts: Box<[Part]>,
    /// Letters that neither the fonts of formulas nor the caller has, each one once.
    pub missing: Box<[char]>,
}

impl Formula {
    pub fn height(&self) -> f32 {
        self.ascent + self.descent
    }
}

/// Something to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// `None` is the color of the text around the formula.
    pub color: Option<Color>,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A glyph of the fonts that come with this crate. `at` is the left end of its baseline, `size` its em.
    Glyph {
        face: Face,
        letter: char,
        at: Vec2,
        size: f32,
    },
    /// A letter that those fonts lack. The caller draws it in the font whose size it gave.
    Letter { letter: char, at: Vec2, size: f32 },
    /// The bar of a fraction, a line of a table, a frame or the area behind something.
    Rect(Rect),
    /// A stretched arrow, brace or root.
    Outline {
        steps: Box<[OutlineStep]>,
        stroke: Option<f32>,
    },
}

/// Lays out `source`, which is the LaTeX without its dollars. `letters` tells the size of a letter that the fonts of
/// formulas lack, such as a Chinese one in `\text{…}`, and `None` if the caller has none either.
pub fn layout(
    source: &str,
    style: Style,
    letters: &dyn Fn(char) -> Option<LetterSize>,
) -> Result<Formula, Mistake> {
    if source.len() > LONGEST_SOURCE {
        return Err(Mistake::of_all(
            source,
            "This formula is too long to be laid out.",
        ));
    }
    let unusual: BTreeSet<char> = source.chars().filter(|letter| !letter.is_ascii()).collect();
    let sizes: HashMap<char, FallbackGlyphMetrics> = unusual
        .into_iter()
        .filter_map(|letter| {
            let size = letters(letter)?;
            let metrics = FallbackGlyphMetrics {
                width: size.width.into(),
                height: size.ascent.into(),
                depth: size.descent.into(),
            };
            Some((letter, metrics))
        })
        .collect();
    // Without a brace or a command nothing is nested, and most formulas in a text are a single letter.
    let list = if source.contains(['{', '\\']) {
        with_a_deep_stack(source, style, sizes)
    } else {
        caught(source, style, sizes)
    }?;
    Ok(in_parts(&list, source, letters))
}

/// A formula for the thread that [`with_a_deep_stack`] keeps.
struct Work {
    source: String,
    style: Style,
    sizes: HashMap<char, FallbackGlyphMetrics>,
    tell: mpsc::Sender<Result<DisplayList, Mistake>>,
}

/// Lays a formula out on a thread that has [`STACK`] and waits for it. One thread is kept for all formulas, as to start
/// one takes longer than most of them, and several milliseconds while the processor is busy.
fn with_a_deep_stack(
    source: &str,
    style: Style,
    sizes: HashMap<char, FallbackGlyphMetrics>,
) -> Result<DisplayList, Mistake> {
    static KEPT: Mutex<Option<mpsc::Sender<Work>>> = Mutex::new(None);
    let kept = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() {
            let (give, taken) = mpsc::channel::<Work>();
            let run = move || {
                for work in taken {
                    // Nobody waits any more if this fails, and then there is nobody to tell.
                    let _ = work.tell.send(caught(&work.source, work.style, work.sizes));
                }
            };
            let thread = thread::Builder::new()
                .name("formulas".to_owned())
                .stack_size(STACK)
                .spawn(run);
            *kept = thread.is_ok().then_some(give);
        }
        kept.clone()
    };
    let (tell, told) = mpsc::channel();
    let work = Work {
        source: source.to_owned(),
        style,
        sizes,
        tell,
    };
    kept.and_then(|kept| kept.send(work).ok())
        .and_then(|()| told.recv().ok())
        .unwrap_or_else(|| {
            Err(Mistake::of_all(
                source,
                "There isn't enough memory to lay out this formula.",
            ))
        })
}

/// A page shouldn't go down with a formula, whatever a fault in the library does with it.
fn caught(
    source: &str,
    style: Style,
    sizes: HashMap<char, FallbackGlyphMetrics>,
) -> Result<DisplayList, Mistake> {
    catch_unwind(AssertUnwindSafe(|| laid_out(source, style, sizes))).unwrap_or_else(|_| {
        Err(Mistake::of_all(
            source,
            "This formula couldn't be laid out because of a fault in the program.",
        ))
    })
}

fn laid_out(
    source: &str,
    style: Style,
    sizes: HashMap<char, FallbackGlyphMetrics>,
) -> Result<DisplayList, Mistake> {
    if let Some(mistake) = mistake::without_bracket(source) {
        return Err(mistake);
    }
    let nodes = ratex_parser::parse(&without_labels(source)).map_err(|error| {
        mistake::explain(
            source,
            &error.message,
            error.loc.map(|loc| loc.start..loc.end),
        )
    })?;
    let options = LayoutOptions {
        style: match style {
            Style::Inline => MathStyle::Text,
            Style::Display => MathStyle::Display,
        },
        color: INK,
        ..LayoutOptions::default()
    };
    let tree = layout_with_fallback_metrics(&nodes, &options, Arc::new(sizes));
    let too_large = || Mistake::of_all(source, "This formula is too large to be laid out.");
    validate_layout(&tree).map_err(|_| too_large())?;
    let list = to_display_list(&tree);
    if ![list.width, list.height, list.depth]
        .iter()
        .all(|size| size.is_finite() && size.abs() < 1e6)
    {
        return Err(too_large());
    }
    Ok(list)
}

/// The source with spaces in place of every `\label{…}`. Notebooks have them for references, which nothing here
/// resolves, and they never show. Everything else stays at its place.
fn without_labels(source: &str) -> Cow<'_, str> {
    let mut source = Cow::Borrowed(source);
    let mut from = 0;
    while let Some(start) = source[from..].find(r"\label{").map(|at| from + at) {
        let Some(end) = source[start..].find('}').map(|at| start + at + 1) else {
            break;
        };
        // A line that ends right before a label is `\\label`.
        let escaped = source[..start]
            .bytes()
            .rev()
            .take_while(|byte| *byte == b'\\')
            .count()
            % 2
            == 1;
        if !escaped {
            source
                .to_mut()
                .replace_range(start..end, &" ".repeat(end - start));
        }
        from = end;
    }
    source
}

fn in_parts(
    list: &DisplayList,
    source: &str,
    letters: &dyn Fn(char) -> Option<LetterSize>,
) -> Formula {
    // The frame of `\boxed` is always black there, and it should have the color of the text. Whoever writes black
    // in the source gets it.
    let names_black = source.contains("black") || source.contains("#000");
    let color_of = |color: RatexColor| {
        let ink = color == INK || (color == RatexColor::BLACK && !names_black);
        (!ink).then(|| Color::rgba(color.r, color.g, color.b, color.a))
    };
    let at = |x: f64, y: f64| Vec2::new(x as f32, (y - list.height) as f32);
    let mut parts = Vec::with_capacity(list.items.len());
    let mut missing = BTreeSet::new();
    for item in &list.items {
        match item {
            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                color,
            } => {
                let letter = match FontId::parse(font) {
                    Some(font) => ratex_font::katex_ttf_glyph_char(font, *char_code),
                    None => char::from_u32(*char_code).unwrap_or(char::REPLACEMENT_CHARACTER),
                };
                if letter.is_whitespace() {
                    continue;
                }
                let (at, size) = (at(*x, *y), *scale as f32);
                let shape = if let Some(face) = Face::with(font, letter) {
                    Shape::Glyph {
                        face,
                        letter,
                        at,
                        size,
                    }
                } else {
                    if letters(letter).is_none() {
                        missing.insert(letter);
                    }
                    Shape::Letter { letter, at, size }
                };
                parts.push(Part {
                    color: color_of(*color),
                    shape,
                });
            }
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                color,
                dashed,
            } => {
                let top = y - thickness / 2.;
                let color = color_of(*color);
                let mut line = |x: f64, width: f64| {
                    push_rect(&mut parts, at(x, top), width, *thickness, color)
                };
                let period = 8. * thickness;
                if *dashed && period > 0. && width / period <= MOST_DASHES {
                    let count = (width / period).ceil() as u32;
                    for dash in 0..count {
                        let start = f64::from(dash) * period;
                        line(x + start, (period / 2.).min(width - start));
                    }
                } else {
                    line(*x, *width);
                }
            }
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color,
            } => {
                push_rect(&mut parts, at(*x, *y), *width, *height, color_of(*color));
            }
            DisplayItem::Path {
                x,
                y,
                commands,
                fill,
                color,
            } => {
                let color = color_of(*color);
                let steps = steps(commands, |to_x, to_y| at(x + to_x, y + to_y));
                if *fill {
                    // Each piece by itself, because an arrow is made of pieces that lie over each other and run
                    // around in different directions, which would cut holes into it.
                    for piece in pieces(&steps) {
                        parts.push(Part {
                            color,
                            shape: Shape::Outline {
                                steps: piece.into(),
                                stroke: None,
                            },
                        });
                    }
                } else if steps.len() > 1 {
                    parts.push(Part {
                        color,
                        shape: Shape::Outline {
                            steps: steps.into(),
                            stroke: Some(STROKE),
                        },
                    });
                }
            }
        }
    }
    Formula {
        width: list.width as f32,
        ascent: list.height as f32,
        descent: list.depth as f32,
        parts: parts.into(),
        missing: missing.into_iter().collect(),
    }
}

fn push_rect(parts: &mut Vec<Part>, at: Vec2, width: f64, height: f64, color: Option<Color>) {
    if width > 0. && height > 0. {
        let size = Vec2::new(width as f32, height as f32);
        parts.push(Part {
            color,
            shape: Shape::Rect(Rect::from_min_size(at, size)),
        });
    }
}

fn steps(commands: &[PathCommand], at: impl Fn(f64, f64) -> Vec2) -> Vec<OutlineStep> {
    commands
        .iter()
        .map(|command| match *command {
            PathCommand::MoveTo { x, y } => OutlineStep::Move(at(x, y)),
            PathCommand::LineTo { x, y } => OutlineStep::Line(at(x, y)),
            PathCommand::QuadTo { x1, y1, x, y } => OutlineStep::Quad {
                control: at(x1, y1),
                to: at(x, y),
            },
            PathCommand::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => OutlineStep::Cubic {
                from_control: at(x1, y1),
                to_control: at(x2, y2),
                to: at(x, y),
            },
            PathCommand::Close => OutlineStep::Close,
        })
        .collect()
}

/// The parts of an outline that begin with a move of their own and have more than that.
fn pieces(steps: &[OutlineStep]) -> impl Iterator<Item = &[OutlineStep]> {
    let mut rest = steps;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .iter()
            .skip(1)
            .position(|step| matches!(step, OutlineStep::Move(_)))
            .map_or(rest.len(), |at| at + 1);
        let (piece, others) = rest.split_at(end);
        rest = others;
        Some(piece)
    })
    .filter(|piece| piece.len() > 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: char) -> Option<LetterSize> {
        None
    }

    fn glyphs(formula: &Formula) -> Vec<(char, Vec2, f32)> {
        formula
            .parts
            .iter()
            .filter_map(|part| match part.shape {
                Shape::Glyph {
                    letter, at, size, ..
                } => Some((letter, at, size)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_letter_stands_on_the_baseline() {
        let formula = layout("x", Style::Inline, &none).unwrap();
        assert_eq!(glyphs(&formula), [('x', Vec2::ZERO, 1.)]);
        assert!((formula.width - 0.5715).abs() < 0.001, "{}", formula.width);
        assert!((formula.ascent - 0.4306).abs() < 0.001 && formula.descent.abs() < 0.001);
        assert_eq!(formula.parts[0].color, None);
        assert!(formula.missing.is_empty());
    }

    #[test]
    fn an_exponent_is_smaller_and_higher() {
        let formula = layout("x^2", Style::Inline, &none).unwrap();
        let glyphs = glyphs(&formula);
        assert_eq!(glyphs.len(), 2);
        assert!(
            glyphs[1].1.y < -0.3 && glyphs[1].1.x > 0.5 && (glyphs[1].2 - 0.7).abs() < 0.001,
            "{glyphs:?}"
        );
    }

    #[test]
    fn a_fraction_has_its_bar_between_both() {
        for (style, small) in [(Style::Inline, true), (Style::Display, false)] {
            let formula = layout(r"\frac{a}{b}", style, &none).unwrap();
            let glyphs = glyphs(&formula);
            let bar = formula.parts.iter().find_map(|part| match part.shape {
                Shape::Rect(rect) => Some(rect),
                _ => None,
            });
            let bar = bar.expect("a bar");
            assert!(
                glyphs[0].1.y < bar.y && glyphs[1].1.y > bar.bottom(),
                "{glyphs:?} {bar:?}"
            );
            assert!((bar.height - 0.04).abs() < 0.001);
            assert_eq!(glyphs[0].2 < 1., small);
            assert!(bar.y > -formula.ascent && bar.bottom() < formula.descent);
        }
    }

    #[test]
    fn what_has_no_color_takes_that_of_the_text() {
        let formula = layout(r"\boxed{a} \textcolor{red}{b}", Style::Inline, &none).unwrap();
        let red = Some(Color::rgb(1., 0., 0.));
        for part in &formula.parts {
            let is_b = matches!(part.shape, Shape::Glyph { letter: 'b', .. });
            assert_eq!(part.color, if is_b { red } else { None }, "{part:?}");
        }
        let formula = layout(r"\colorbox{black}{\color{white}a}", Style::Inline, &none).unwrap();
        assert_eq!(formula.parts[0].color, Some(Color::rgb(0., 0., 0.)));
        assert_eq!(formula.parts[1].color, Some(Color::rgb(1., 1., 1.)));
    }

    #[test]
    fn a_letter_of_another_font_gets_the_room_it_needs() {
        let size = |letter: char| {
            (letter == '字').then_some(LetterSize {
                width: 1.25,
                ascent: 0.9,
                descent: 0.1,
            })
        };
        let formula = layout(r"\text{字字д}x", Style::Inline, &size).unwrap();
        let letters: Vec<_> = formula
            .parts
            .iter()
            .filter_map(|part| match part.shape {
                Shape::Letter { letter, at, .. } => Some((letter, at.x)),
                _ => None,
            })
            .collect();
        assert_eq!(letters, [('字', 0.), ('字', 1.25), ('д', 2.5)]);
        assert_eq!(*formula.missing, ['д']);
        assert!((formula.ascent - 0.9).abs() < 0.001, "{}", formula.ascent);
    }

    #[test]
    fn letters_with_marks_are_made_of_two() {
        let formula = layout(r"\text{Größe}", Style::Inline, &none).unwrap();
        assert!(formula.missing.is_empty(), "{:?}", formula.missing);
        assert!(
            formula
                .parts
                .iter()
                .all(|part| matches!(part.shape, Shape::Glyph { .. }))
        );
    }

    #[test]
    fn a_label_does_not_show() {
        let with = layout(r"a = b \label{eq:first}", Style::Display, &none).unwrap();
        assert_eq!(
            glyphs(&with),
            glyphs(&layout("a = b", Style::Display, &none).unwrap())
        );
        assert_eq!(without_labels(r"a \\label{b}"), r"a \\label{b}");
        assert_eq!(
            without_labels(r"\label{ä}x\label{b"),
            r"          x\label{b"
        );
        // The place of a mistake behind it is still right.
        assert_eq!(
            layout(r"\label{ä}\foo", Style::Display, &none)
                .unwrap_err()
                .range,
            10..14
        );
    }

    #[test]
    fn a_dashed_line_is_cut_in_pieces() {
        let formula = layout(
            r"\begin{array}{c} a \\ \hdashline b \end{array}",
            Style::Display,
            &none,
        )
        .unwrap();
        let dashes: Vec<Rect> = formula
            .parts
            .iter()
            .filter_map(|part| match part.shape {
                Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert!(dashes.len() > 2, "{dashes:?}");
        assert!(dashes.windows(2).all(|pair| pair[1].x > pair[0].right()));
    }

    #[test]
    fn an_arrow_that_stretches_has_an_outline() {
        let formula = layout(r"\xrightarrow{\text{a long word}}", Style::Display, &none).unwrap();
        let outlines = formula
            .parts
            .iter()
            .filter(|part| matches!(part.shape, Shape::Outline { stroke: None, .. }));
        assert!(outlines.count() > 0, "{:?}", formula.parts);
    }

    #[test]
    fn every_piece_of_an_outline_begins_with_its_move() {
        let (a, b) = (Vec2::ZERO, Vec2::ONE);
        let steps = [
            OutlineStep::Move(a),
            OutlineStep::Line(b),
            OutlineStep::Close,
            OutlineStep::Move(a),
            OutlineStep::Move(b),
            OutlineStep::Line(a),
        ];
        let pieces: Vec<_> = pieces(&steps).collect();
        assert_eq!(pieces, [&steps[..3], &steps[4..]]);
    }

    #[test]
    fn an_empty_formula_takes_no_room() {
        let formula = layout("  ", Style::Inline, &none).unwrap();
        assert!(formula.parts.is_empty() && formula.width == 0.);
    }
}
