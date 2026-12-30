//! Many formulas at once. `formulas.txt` is the list RaTeX compares itself with KaTeX by, `katex_widths.txt` has the
//! widths in em that KaTeX 0.19.4 gives some of them in a browser.
use std::time::{Duration, Instant};

use horizon_math::{Formula, LetterSize, Mistake, OutlineStep, Shape, Style, layout};

const FORMULAS: &str = include_str!("formulas.txt");
const WIDTHS: &str = include_str!("katex_widths.txt");

fn set(source: &str, style: Style) -> Result<Formula, Mistake> {
    layout(source, style, &|_| {
        Some(LetterSize {
            width: 1.,
            ascent: 0.8,
            descent: 0.2,
        })
    })
}

fn is_sound(formula: &Formula) -> bool {
    let fine = |place: horizon_math::Vec2| place.is_finite() && place.abs().max_element() < 1e6;
    [formula.width, formula.ascent, formula.descent]
        .iter()
        .all(|size| size.is_finite())
        && formula.parts.iter().all(|part| match &part.shape {
            Shape::Glyph {
                face,
                letter,
                at,
                size,
            } => face.has(*letter) && fine(*at) && *size > 0.,
            Shape::Letter { at, size, .. } => fine(*at) && *size > 0.,
            Shape::Rect(rect) => fine(rect.min()) && fine(rect.max()) && !rect.is_empty(),
            Shape::Outline { steps, .. } => {
                matches!(steps.first(), Some(OutlineStep::Move(_)))
                    && steps.iter().all(|step| match *step {
                        OutlineStep::Move(to) | OutlineStep::Line(to) => fine(to),
                        OutlineStep::Quad { control, to } => fine(control) && fine(to),
                        OutlineStep::Cubic {
                            from_control,
                            to_control,
                            to,
                        } => fine(from_control) && fine(to_control) && fine(to),
                        OutlineStep::Close => true,
                    })
            }
        })
}

#[test]
fn every_formula_of_the_list_is_laid_out() {
    let mut refused = Vec::new();
    for source in FORMULAS.lines() {
        for style in [Style::Inline, Style::Display] {
            match set(source, style) {
                Ok(formula) => assert!(is_sound(&formula), "{source}\n{formula:?}"),
                Err(mistake) => refused.push(format!("{source}  {mistake}")),
            }
        }
    }
    // The chemistry isn't built in, and a formula loads no images.
    let left_out = [r"\ce{", r"\pu{", r"\includegraphics"];
    refused.retain(|line| !left_out.iter().any(|command| line.contains(command)));
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

/// Somebody types a formula letter by letter, and most of the time it isn't finished.
#[test]
fn a_formula_that_is_cut_off_is_laid_out_or_says_why() {
    let mut longest = (Duration::ZERO, "");
    for source in FORMULAS.lines().step_by(5) {
        for (end, _) in source.char_indices() {
            let source = &source[..end];
            let start = Instant::now();
            match set(source, Style::Display) {
                Ok(formula) => assert!(is_sound(&formula), "{source}\n{formula:?}"),
                Err(mistake) => {
                    assert!(
                        source.get(mistake.range.clone()).is_some(),
                        "{source}  {mistake:?}"
                    );
                    assert!(!mistake.text.contains("fault in the program"), "{source}");
                }
            }
            longest = longest.max((start.elapsed(), source));
        }
    }
    assert!(longest.0 < Duration::from_secs(2), "{longest:?}");
}

/// The widths of KaTeX to a hundredth of an em, but for those where RaTeX is known to do something else.
#[test]
fn formulas_are_as_wide_as_with_katex() {
    // How much wider they are here, in em.
    let known = [
        (r"\sqrt[3]{x^2+y^2}", 0.33),
        (
            r"\begin{cases} x & x > 0 \\ 0 & \text{otherwise} \end{cases}",
            -0.12,
        ),
        (r"\boxed{E = mc^2}", 0.08),
        (r"\dots \cdots \vdots \ddots", 0.17),
        (
            r"\begin{array}{c|c} a & b \\ \hline c & d \end{array}",
            -0.06,
        ),
        (r"\tag{1} x", 0.57),
        (r"2\frac{1}{3}", 0.17),
        (r"\boldsymbol{\nabla}", -0.13),
    ];
    let mut wrong = Vec::new();
    for line in WIDTHS.lines() {
        let (width, source) = line.split_once('\t').expect("a width and a formula");
        let expected: f32 = width.parse().expect("a number");
        let differs = known
            .iter()
            .find(|(known, _)| *known == source)
            .map_or(0., |(_, by)| *by);
        let found = set(source, Style::Display)
            .unwrap_or_else(|mistake| panic!("{source}  {mistake}"))
            .width;
        if (found - expected - differs).abs() > 0.011 {
            wrong.push(format!("{source}  {found} in place of {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// They share a thread, and each gets its own answer.
#[test]
fn several_threads_lay_out_formulas_at_once() {
    std::thread::scope(|scope| {
        for number in 1..=4 {
            scope.spawn(move || {
                let source = format!(r"\frac{{{}}}{{2}}", "x".repeat(number));
                let alone = set(&source, Style::Display).expect("a fraction");
                for _ in 0..50 {
                    assert_eq!(set(&source, Style::Display).as_ref(), Ok(&alone));
                }
                assert!(set(r"\frac{a", Style::Display).is_err());
            });
        }
    });
}

/// A window on Windows has one megabyte of stack, and part of it is taken when a page is laid out.
#[test]
fn deep_and_long_formulas_need_little_stack() {
    let nested = |depth: usize| {
        format!(
            "{}x{}",
            r"\sqrt{\frac{1}{".repeat(depth),
            "}}".repeat(depth)
        )
    };
    let sources = [
        nested(8),
        // As deep as the library goes, and one more.
        nested(16),
        nested(17),
        nested(500),
        "{".repeat(20_000) + &"}".repeat(20_000),
        "x+".repeat(3_000) + "y",
        r"\left(".repeat(400) + &r"\right)".repeat(400),
        r"\def\a{\a\a}\a".to_owned(),
        r"\def\a#1{\sqrt{\frac{1}{#1}}}".to_owned() + &r"\a{".repeat(16) + "x" + &"}".repeat(16),
        r"\def\a#1{#1#1}".to_owned() + &r"\a{".repeat(30) + "x" + &"}".repeat(30),
        "x".repeat(100_000),
    ];
    let run = move || {
        for source in &sources {
            match set(source, Style::Display) {
                Ok(formula) => assert!(is_sound(&formula)),
                Err(mistake) => assert!(
                    !mistake.text.contains("fault in the program"),
                    "{:.60}",
                    source
                ),
            }
        }
        assert!(set(&sources[0], Style::Display).is_ok());
    };
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(run)
        .expect("a thread")
        .join()
        .expect("no fault");
}
