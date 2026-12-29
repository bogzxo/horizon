//! A formula with all its glyphs placed, and how it's drawn.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use glam::Vec2;
use horizon_core::{Color, OutlineStep, Rect};
use horizon_graphics::{Draw2D, Font, PositionedGlyph, TextLayout};
use horizon_math::{Face, LetterSize, Mistake, Shape, Style};

/// How large a formula is beside its text. Its letters are lower than those of the fonts that interfaces have, and with
/// this they are about as high. KaTeX does the same.
const BESIDE_TEXT: f32 = 1.21;
/// How high an `x` is in the fonts of formulas, in em.
const HEIGHT_OF_X: f32 = 0.431;
/// How far a formula shrinks to fit its room before it's cut off.
const SMALLEST: f32 = 0.6;
/// The size that letters are measured at.
const MEASURED: f32 = 100.0;
/// So many formulas are remembered, and twice as many while a page is read.
const MOST_KEPT: usize = 1024;
/// How many sizes of one formula are remembered.
const MOST_SIZES: usize = 4;
/// Bars of up to so many pixels are kept to whole ones.
const THIN: f32 = 4.0;

/// A formula at one size, ready to be drawn. It costs nothing to ask for the same one again.
#[derive(Debug)]
pub struct Formula {
    size: Vec2,
    ascent: f32,
    bars: Box<[(Rect, Option<Color>)]>,
    texts: Box<[Text]>,
    lines: Box<[Line]>,
    /// The layouts of `texts` for the density they were drawn at last.
    on_pixels: Mutex<Option<(u32, Layouts)>>,
}

type Layouts = Arc<[Arc<TextLayout>]>;

/// Glyphs of one font, one size and one color.
#[derive(Debug)]
struct Text {
    font: Font,
    layout: Arc<TextLayout>,
    px: f32,
    color: Option<Color>,
}

/// An outline without a filling, such as the stroke through what cancels out.
#[derive(Debug)]
struct Line {
    points: Box<[Vec2]>,
    width: f32,
    color: Option<Color>,
}

impl Formula {
    /// Lays `latex` out for text of `px`, with `font` for letters that the fonts of formulas don't have.
    pub fn new(font: &Font, latex: &str, is_display: bool, px: f32) -> Result<Arc<Self>, Mistake> {
        Ok(laid_out(font, latex, is_display)?.at(px * BESIDE_TEXT))
    }

    /// The same, and smaller if it would be wider than `room`.
    pub fn within(
        font: &Font,
        latex: &str,
        is_display: bool,
        px: f32,
        room: f32,
    ) -> Result<Arc<Self>, Mistake> {
        let laid_out = laid_out(font, latex, is_display)?;
        let em = px * BESIDE_TEXT;
        let wide = laid_out.formula.width * em;
        let share = if wide > room {
            (room / wide).max(SMALLEST)
        } else {
            1.0
        };
        Ok(laid_out.at(em * share))
    }

    pub fn width(&self) -> f32 {
        self.size.x
    }

    /// How far it goes above the baseline.
    pub fn ascent(&self) -> f32 {
        self.ascent
    }

    /// How far it goes below the baseline.
    pub fn descent(&self) -> f32 {
        self.size.y - self.ascent
    }

    /// Draws it with the left end of its baseline at `at`. What has no color of its own is drawn in `ink`. `density` is the
    /// pixels of the display to one here, as for [`Draw2D::draw_text`].
    pub fn paint<D: Draw2D>(&self, canvas: &mut D, at: Vec2, ink: Color, density: f32) {
        let color = |own: Option<Color>| own.map_or(ink, |own| own.with_alpha(own.a * ink.a));
        for (bar, own) in &self.bars {
            canvas.fill_rect(on_whole_pixels(*bar, density).translate(at), color(*own));
        }
        for (text, layout) in self.texts.iter().zip(self.layouts(density).iter()) {
            canvas.draw_shared_text(&text.font, layout, at, text.px, density, color(text.color));
        }
        for line in &self.lines {
            let points: Vec<Vec2> = line.points.iter().map(|point| *point + at).collect();
            canvas.polyline(&points, line.width, color(line.color));
        }
    }

    /// The glyphs with baselines that are whole pixels away from the one of the formula. The canvas puts every baseline on
    /// a pixel by itself, so without this an exponent would jump up and down by a pixel while the page scrolls.
    fn layouts(&self, density: f32) -> Layouts {
        let mut last = self
            .on_pixels
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((bits, layouts)) = &*last
            && *bits == density.to_bits()
        {
            return layouts.clone();
        }
        let on_pixels = |text: &Text| {
            let mut layout = text.layout.clone();
            for glyph in &mut Arc::make_mut(&mut layout).glyphs {
                glyph.baseline.y = whole(glyph.baseline.y, density);
            }
            layout
        };
        let layouts: Layouts = self.texts.iter().map(on_pixels).collect();
        *last = Some((density.to_bits(), layouts.clone()));
        layouts
    }
}

/// The nearest whole pixel of the display.
fn whole(at: f32, density: f32) -> f32 {
    (at * density).round() / density
}

/// A thin bar with a thickness of whole pixels and at least one. The canvas puts both edges of a rectangle on pixels, which
/// would make one bar of a formula twice as thick as the next. It's also whole pixels away from the baseline, as the glyphs
/// are.
fn on_whole_pixels(bar: Rect, density: f32) -> Rect {
    let thin = |at: f32, thick: f32| {
        let pixels = whole(thick, density).max(1.0 / density);
        (whole(at + (thick - pixels) * 0.5, density), pixels)
    };
    let mut bar = bar;
    if bar.height * density <= THIN && bar.height <= bar.width {
        (bar.y, bar.height) = thin(bar.y, bar.height);
    } else if bar.width * density <= THIN {
        (bar.x, bar.width) = thin(bar.x, bar.width);
    }
    bar
}

/// A formula as it comes out of the layout, in em, with the sizes it was drawn at.
struct LaidOut {
    formula: horizon_math::Formula,
    /// The font of the text, for letters. While it's here no other font can get its number.
    font: Font,
    /// How large its letters are in a formula.
    letters: f32,
    /// All outlines of the formula that are filled, as glyphs.
    outlines: Option<Font>,
    sizes: Mutex<Vec<(u32, Arc<Formula>)>>,
}

type Answer = Result<Arc<LaidOut>, Mistake>;

/// The formulas of one font and one style, by their LaTeX.
type Kept = HashMap<(usize, bool), HashMap<Box<str>, Answer>>;

/// What was asked for lately. The older half is dropped as a whole when the newer one is full.
#[derive(Default)]
struct Memory {
    new: Kept,
    count: usize,
    old: Kept,
}

impl Memory {
    fn get(&mut self, key: (usize, bool), latex: &str) -> Option<Answer> {
        if let Some(answer) = self.new.get(&key).and_then(|kept| kept.get(latex)) {
            return Some(answer.clone());
        }
        let answer = self.old.get(&key)?.get(latex)?.clone();
        self.keep(key, latex, answer.clone());
        Some(answer)
    }

    fn keep(&mut self, key: (usize, bool), latex: &str, answer: Answer) {
        if self.count >= MOST_KEPT {
            self.old = std::mem::take(&mut self.new);
            self.count = 0;
        }
        if self
            .new
            .entry(key)
            .or_default()
            .insert(latex.into(), answer)
            .is_none()
        {
            self.count += 1;
        }
    }
}

fn laid_out(font: &Font, latex: &str, is_display: bool) -> Answer {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    let memory = || {
        MEMORY
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let key = (font.id(), is_display);
    // Not one expression, or the lock would still be held while the formula is laid out.
    let known = memory().get(key, latex);
    if let Some(answer) = known {
        return answer;
    }
    let answer = LaidOut::new(font, latex, is_display).map(Arc::new);
    memory().keep(key, latex, answer.clone());
    answer
}

impl LaidOut {
    fn new(font: &Font, latex: &str, is_display: bool) -> Result<Self, Mistake> {
        let high = font
            .ink_of('x', MEASURED)
            .map_or(HEIGHT_OF_X, |x| -x.y / MEASURED);
        let letters = (HEIGHT_OF_X / high.max(0.1)).min(1.0);
        let style = if is_display {
            Style::Display
        } else {
            Style::Inline
        };
        let formula = horizon_math::layout(latex, style, &|letter| size_of(font, letter, letters))?;
        let outlines: Vec<Box<[OutlineStep]>> = formula
            .parts
            .iter()
            .filter_map(|part| match &part.shape {
                Shape::Outline {
                    steps,
                    stroke: None,
                } => Some(steps.clone()),
                _ => None,
            })
            .collect();
        Ok(Self {
            formula,
            font: font.clone(),
            letters,
            outlines: (!outlines.is_empty()).then(|| Font::from_outlines(outlines)),
            sizes: Mutex::default(),
        })
    }

    /// The formula with an em of `em` pixels.
    fn at(&self, em: f32) -> Arc<Formula> {
        let mut sizes = self.sizes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = sizes.iter().position(|(bits, _)| *bits == em.to_bits()) {
            sizes[at..].rotate_left(1);
        } else {
            if sizes.len() == MOST_SIZES {
                sizes.remove(0);
            }
            sizes.push((em.to_bits(), Arc::new(self.placed(em))));
        }
        sizes[sizes.len() - 1].1.clone()
    }

    fn placed(&self, em: f32) -> Formula {
        let size = Vec2::new(self.formula.width, self.formula.height()) * em;
        let mut bars = Vec::new();
        let mut lines = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut put = |source: Source,
                       px: f32,
                       color: Option<Color>,
                       (font, index): (u16, u16),
                       baseline: Vec2| {
            let glyph = PositionedGlyph {
                index,
                cluster: 0,
                baseline,
                advance: 0.0,
                font,
                line: 0,
                rtl: false,
            };
            match groups
                .iter_mut()
                .find(|group| group.source == source && group.px == px && group.color == color)
            {
                Some(group) => group.glyphs.push(glyph),
                None => groups.push(Group {
                    source,
                    px,
                    color,
                    glyphs: vec![glyph],
                }),
            }
        };
        let mut outline = 0;
        for part in &self.formula.parts {
            match &part.shape {
                Shape::Glyph {
                    face,
                    letter,
                    at,
                    size,
                } => {
                    if let Some(glyph) = font_of(*face).glyph_of(*letter) {
                        put(Source::Face(*face), size * em, part.color, glyph, *at * em);
                    }
                }
                Shape::Letter { letter, at, size } => {
                    let px = size * em * self.letters;
                    let mut bytes = [0; 4];
                    // Shaped, because a letter may only be in the emoji font of the system, which is found that way.
                    for glyph in &self.font.layout(letter.encode_utf8(&mut bytes), px).glyphs {
                        put(
                            Source::Text,
                            px,
                            part.color,
                            (glyph.font, glyph.index),
                            *at * em,
                        );
                    }
                }
                Shape::Rect(rect) => bars.push((rect.scale(em), part.color)),
                Shape::Outline { stroke: None, .. } => {
                    put(Source::Outlines, em, part.color, (0, outline), Vec2::ZERO);
                    outline = outline.saturating_add(1);
                }
                Shape::Outline {
                    steps,
                    stroke: Some(width),
                } => {
                    let points = points(steps).into_iter().map(|point| point * em).collect();
                    lines.push(Line {
                        points,
                        width: (width * em).max(1.0),
                        color: part.color,
                    });
                }
            }
        }
        let texts = groups.into_iter().filter_map(|group| {
            let font = match group.source {
                Source::Face(face) => font_of(face).clone(),
                Source::Text => self.font.exact(),
                Source::Outlines => self.outlines.clone()?,
            };
            let layout = TextLayout {
                size,
                glyphs: group.glyphs,
                line_height: size.y,
                ..TextLayout::default()
            };
            Some(Text {
                font,
                layout: Arc::new(layout),
                px: group.px,
                color: group.color,
            })
        });
        Formula {
            size,
            ascent: self.formula.ascent * em,
            texts: texts.collect(),
            bars: bars.into(),
            lines: lines.into(),
            on_pixels: Mutex::default(),
        }
    }
}

/// Where a glyph comes from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Face(Face),
    /// The font of the text.
    Text,
    /// The outlines of the formula itself.
    Outlines,
}

struct Group {
    source: Source,
    px: f32,
    color: Option<Color>,
    glyphs: Vec<PositionedGlyph>,
}

/// A font of formulas. One that no formula has used isn't read.
fn font_of(face: Face) -> &'static Font {
    static FONTS: OnceLock<Vec<OnceLock<Font>>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| Face::all().map(|_| OnceLock::new()).collect());
    fonts[face as usize].get_or_init(|| {
        Font::from_program(face.bytes())
            .expect("a font that comes with the program")
            .exact()
    })
}

/// How much room a letter of the font of the text takes in a formula, where it has `share` of its size.
fn size_of(font: &Font, letter: char, share: f32) -> Option<LetterSize> {
    if !font.has_glyph(letter) {
        return None;
    }
    let mut bytes = [0; 4];
    let width = font.measure(letter.encode_utf8(&mut bytes), MEASURED).x;
    // An emoji is a picture without an outline, and takes about the height of a line.
    let ink =
        font.ink_of(letter, MEASURED)
            .unwrap_or(Rect::new(0.0, -0.8 * MEASURED, width, MEASURED));
    let em = |length: f32| length / MEASURED * share;
    Some(LetterSize {
        width: em(width),
        ascent: em(-ink.y).max(0.0),
        descent: em(ink.bottom()).max(0.0),
    })
}

/// An outline as a chain of points. Only strokes are drawn this way, and they are straight or parts of a circle.
fn points(steps: &[OutlineStep]) -> Vec<Vec2> {
    const PIECES: u32 = 12;
    let mut points: Vec<Vec2> = Vec::with_capacity(steps.len());
    for step in steps {
        let from = points.last().copied().unwrap_or_default();
        let mut curve = |on: &dyn Fn(f32) -> Vec2| {
            points.extend((1..=PIECES).map(|at| on(at as f32 / PIECES as f32)))
        };
        match *step {
            OutlineStep::Move(to) | OutlineStep::Line(to) => points.push(to),
            OutlineStep::Quad { control, to } => {
                curve(&|t| from.lerp(control, t).lerp(control.lerp(to, t), t));
            }
            OutlineStep::Cubic {
                from_control,
                to_control,
                to,
            } => curve(&|t| {
                let (a, b, c) = (
                    from.lerp(from_control, t),
                    from_control.lerp(to_control, t),
                    to_control.lerp(to, t),
                );
                a.lerp(b, t).lerp(b.lerp(c, t), t)
            }),
            OutlineStep::Close => points.extend(points.first().copied()),
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use horizon_graphics::DrawList;

    use super::*;

    fn formula(latex: &str) -> Arc<Formula> {
        Formula::new(&Font::ui(), latex, false, 14.0).unwrap()
    }

    #[test]
    fn a_formula_stands_on_the_baseline_and_is_as_high_as_its_text() {
        let x = formula("x");
        assert!(x.descent().abs() < 0.01 && x.width() > 5.0);
        let text = -Font::ui().ink_of('x', 14.0).unwrap().y;
        assert!(
            (x.ascent() - text).abs() < 0.7,
            "{} beside {text}",
            x.ascent()
        );
        let fraction = formula(r"\frac{a}{b}");
        assert!(fraction.ascent() > x.ascent() && fraction.descent() > 3.0);
        assert_eq!(fraction.bars.len(), 1);
    }

    #[test]
    fn the_same_formula_is_laid_out_once() {
        let (a, b) = (formula("a^2 + b^2"), formula("a^2 + b^2"));
        assert!(Arc::ptr_eq(&a, &b));
        let other = Formula::new(&Font::ui(), "a^2 + b^2", false, 28.0).unwrap();
        assert!((other.width() - a.width() * 2.0).abs() < 0.01);
        assert!(
            Arc::ptr_eq(&a, &formula("a^2 + b^2")),
            "another size doesn't push it out"
        );
    }

    #[test]
    fn many_formulas_are_forgotten_again() {
        let mut memory = Memory::default();
        let mistake = || Err(horizon_math::layout("{", Style::Inline, &|_| None).unwrap_err());
        for at in 0..MOST_KEPT * 3 {
            memory.keep((0, false), &at.to_string(), mistake());
            assert!(
                memory.get((0, false), "0").is_some(),
                "one that is asked for again and again stays"
            );
        }
        let kept = |kept: &Kept| kept.values().map(HashMap::len).sum::<usize>();
        assert!(kept(&memory.new) + kept(&memory.old) <= MOST_KEPT * 2);
        assert!(memory.get((0, false), "5").is_none());
        assert!(memory.get((0, true), "0").is_none() && memory.get((1, false), "0").is_none());
    }

    #[test]
    fn glyphs_of_one_kind_are_drawn_at_once() {
        // Two sizes of the slanted letters, and one of the upright signs.
        assert_eq!(formula("x^a + y^b").texts.len(), 3);
        let red = formula(r"x + \textcolor{red}{x}");
        assert_eq!(
            red.texts
                .iter()
                .filter(|text| text.color == Some(Color::rgb(1.0, 0.0, 0.0)))
                .count(),
            1
        );
    }

    #[test]
    fn a_wide_brace_is_a_glyph_of_the_formula() {
        let brace = formula(r"\overbrace{a + b + c + d}^{n}");
        let outlines = brace
            .texts
            .iter()
            .find(|text| text.px == 14.0 * BESIDE_TEXT && text.font.ink_of('a', 1.0).is_none());
        assert!(
            outlines.is_some_and(|text| !text.layout.glyphs.is_empty()),
            "{brace:?}"
        );
    }

    #[test]
    fn letters_that_formulas_lack_come_from_the_text() {
        let word = formula(r"\text{жук}");
        assert!(word.width() > 10.0);
        let text = &word.texts[0];
        assert_eq!((word.texts.len(), text.layout.glyphs.len()), (1, 3));
        assert!(
            text.px < 14.0 * BESIDE_TEXT && text.px > 11.0,
            "{}",
            text.px
        );
        assert!(
            text.layout
                .glyphs
                .is_sorted_by(|a, b| a.baseline.x < b.baseline.x)
        );
    }

    #[test]
    fn a_formula_shrinks_to_its_room_but_not_to_nothing() {
        let (font, latex) = (Font::ui(), "a + b + c + d + e + f + g");
        let free = formula(latex);
        let same = Formula::within(&font, latex, false, 14.0, free.width() + 1.0).unwrap();
        assert!(Arc::ptr_eq(&free, &same));
        let tight = Formula::within(&font, latex, false, 14.0, free.width() * 0.8).unwrap();
        assert!((tight.width() - free.width() * 0.8).abs() < 0.1);
        let least = Formula::within(&font, latex, false, 14.0, 1.0).unwrap();
        assert!((least.width() - free.width() * SMALLEST).abs() < 0.1);
    }

    #[test]
    fn thin_bars_are_whole_pixels() {
        for (thick, density, pixels) in [
            (0.3, 1.0, 1.0),
            (0.68, 1.0, 1.0),
            (0.68, 2.0, 1.0),
            (1.12, 2.0, 2.0),
            (3.0, 1.0, 3.0),
        ] {
            let bar = on_whole_pixels(Rect::new(3.0, 7.3, 40.0, thick), density);
            assert!(
                (bar.height * density - pixels).abs() < 0.001,
                "{thick} at {density}: {bar:?}"
            );
            assert!(
                (bar.center().y - (7.3 + thick * 0.5)).abs() < 0.501 / density && bar.width == 40.0
            );
            assert!((bar.y * density).fract().abs() < 0.001, "{bar:?}");
            let upright = on_whole_pixels(Rect::new(7.3, 3.0, thick, 40.0), density);
            assert!((upright.width * density - pixels).abs() < 0.001 && upright.height == 40.0);
        }
        let area = Rect::new(1.0, 2.0, 30.0, 9.5);
        assert_eq!(on_whole_pixels(area, 1.0), area);
    }

    #[test]
    fn baselines_are_whole_pixels_apart() {
        let formula = formula(r"x^2 + \frac{a_i}{b}");
        for density in [1.0, 1.25, 2.0] {
            let layouts = formula.layouts(density);
            for (layout, text) in layouts.iter().zip(&formula.texts) {
                for (glyph, exact) in layout.glyphs.iter().zip(&text.layout.glyphs) {
                    let pixels = glyph.baseline.y * density;
                    assert!((pixels - pixels.round()).abs() < 0.001);
                    assert!((glyph.baseline.y - exact.baseline.y).abs() * density < 0.501);
                    assert_eq!(
                        (glyph.baseline.x, glyph.index),
                        (exact.baseline.x, exact.index)
                    );
                }
            }
            assert!(Arc::ptr_eq(&layouts, &formula.layouts(density)));
        }
    }

    #[test]
    fn a_formula_draws_all_its_parts() {
        let all = formula(r"\cancel{x} + \frac{1}{2}");
        assert!(!all.lines.is_empty() && !all.bars.is_empty() && !all.texts.is_empty());
        let list =
            DrawList::record(|list| all.paint(list, Vec2::new(10.0, 20.0), Color::WHITE, 1.0));
        assert_eq!(
            list.len(),
            all.lines.len() + all.bars.len() + all.texts.len()
        );
    }
}
