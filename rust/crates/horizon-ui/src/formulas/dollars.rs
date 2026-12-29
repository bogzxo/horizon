//! Where formulas stand in a text. The dollars go by the rules of GitHub, so that `$5 and $10` stays an amount of money.
//! Notebooks and language models write `\(…\)`, `\[…\]` and whole environments as well.

/// A formula at the beginning of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found<'a> {
    /// The LaTeX without its marks.
    pub latex: &'a str,
    /// How many bytes it takes with them.
    pub length: usize,
    /// It has a place of its own, in place of one within a line.
    pub is_display: bool,
}

/// Environments that make a formula without any marks around them.
const ENVIRONMENTS: [&str; 5] = ["equation", "align", "gather", "alignat", "CD"];
/// A formula within a line ends at most this many lines further down.
const MOST_LINES_INLINE: usize = 8;
/// One in a place of its own ends at most this many lines further down.
const MOST_LINES_DISPLAY: usize = 400;

/// The formula that `text` begins with. `before` is the letter before it, because a dollar after a letter is money or a
/// variable.
#[must_use]
pub fn at(text: &str, before: Option<char>) -> Option<Found<'_>> {
    let between = |open: &str, close: &str, is_display: bool| {
        let rest = text.strip_prefix(open)?;
        let latex = &rest[..end_of(rest, close)?];
        let length = open.len() + latex.len() + close.len();
        (!latex.trim().is_empty()).then_some(Found {
            latex,
            length,
            is_display,
        })
    };
    match text.as_bytes().first()? {
        b'$' if icon_length(text).is_some() => None,
        b'$' if text.starts_with("$$") => {
            between("$$", "$$", true).filter(|_| !text.starts_with("$$$"))
        }
        b'$' if before.is_some_and(|letter| letter.is_alphanumeric() || letter == '$') => None,
        b'$' if text.starts_with("$`") => between("$`", "`$", false),
        b'$' => between("$", "$", false).filter(|found| {
            let behind = text[found.length..].chars().next();
            !found.latex.starts_with(char::is_whitespace)
                && !found.latex.ends_with(char::is_whitespace)
                && !has_blank_line(found.latex)
                && !behind.is_some_and(|letter| letter.is_alphanumeric() || letter == '$')
        }),
        // Markdown writes the second backslash, and without it these are brackets that stay brackets. So what is between
        // them has to look like a formula.
        b'\\' => [
            (r"\(", r"\)", false),
            (r"\\(", r"\\)", false),
            (r"\[", r"\]", true),
            (r"\\[", r"\\]", true),
        ]
        .into_iter()
        .find_map(|(open, close, is_display)| between(open, close, is_display))
        .filter(|found| is_like_a_formula(found.latex, found.is_display))
        .or_else(|| environment(text)),
        _ => None,
    }
}

/// How many of `lines` belong together from the first on, because a formula begins in one of them and ends in another. It
/// is 1 when none does.
#[must_use]
pub fn lines_together(lines: &[&str]) -> usize {
    let Some(first) = lines.first() else {
        return 0;
    };
    if !first.contains(['$', '\\']) {
        return 1;
    }
    let mut joined = (*first).to_owned();
    let mut count = 1;
    while let Some((start, is_display)) = left_open(&joined) {
        let most = if is_display {
            MOST_LINES_DISPLAY
        } else {
            MOST_LINES_INLINE
        };
        let mut longer = joined[start..].to_owned();
        let before = joined[..start].chars().next_back();
        let mut end = count;
        let is_closed = loop {
            let Some(line) = lines
                .get(end)
                .filter(|line| end - count < most && (is_display || !line.trim().is_empty()))
            else {
                break false;
            };
            longer.push('\n');
            longer.push_str(line);
            end += 1;
            // Only a line with a mark in it can close one.
            let closes = line.contains('$')
                || line.contains(r"\]")
                || line.contains(r"\)")
                || line.contains(r"\end{");
            if closes && let Some(found) = at(&longer, before) {
                break found.is_display || is_like_a_formula(found.latex, true);
            }
        };
        if !is_closed {
            break;
        }
        joined.replace_range(start.., &longer);
        count = end;
    }
    count
}

/// Whether a formula begins in the first of `lines`, or in one that belongs to it, and could still end in a line that comes after
/// all of them. For a text that is shown while it is written.
#[must_use]
pub fn may_go_on(lines: &[&str]) -> bool {
    let (first, rest) = lines.split_at(lines_together(lines));
    match left_open(&first.join("\n")) {
        Some((_, true)) => rest.len() < MOST_LINES_DISPLAY,
        Some((_, false)) => rest.len() < MOST_LINES_INLINE && rest.iter().all(|line| !line.trim().is_empty()),
        None => false,
    }
}

/// The LaTeX of a formula that has the first of `lines` for itself, or several from it on, and how many it has. A comma or a
/// full stop behind it is left out.
#[must_use]
pub fn block(lines: &[&str]) -> Option<(String, usize)> {
    let first = lines.first()?.trim_start();
    if !["$$", r"\[", r"\\[", r"\begin{"]
        .iter()
        .any(|mark| first.starts_with(mark))
    {
        return None;
    }
    let count = lines_together(lines);
    let joined = lines[..count].join("\n");
    let joined = joined.trim();
    let found = at(joined, None).filter(|found| found.is_display)?;
    let behind = joined[found.length..].trim();
    matches!(behind, "" | "." | ",").then(|| (found.latex.to_owned(), count))
}

/// Where in `text` a formula begins that doesn't end in it, and whether it has a place of its own.
fn left_open(text: &str) -> Option<(usize, bool)> {
    let mut at_byte = 0;
    let mut before = None;
    while let Some(letter) = text[at_byte..].chars().next() {
        let rest = &text[at_byte..];
        if let Some(length) = skipped(rest, before) {
            before = rest[..length].chars().next_back();
            at_byte += length;
            continue;
        }
        match letter {
            '$' if rest.starts_with("$$") => {
                return (!rest.starts_with("$$$")).then_some((at_byte, true));
            }
            '$' if rest[1..].starts_with(|next: char| !next.is_whitespace())
                && !before.is_some_and(char::is_alphanumeric) =>
            {
                return Some((at_byte, false));
            }
            '\\' => {
                if rest.starts_with(r"\[")
                    || rest.starts_with(r"\\[")
                    || environment_of(rest).is_some()
                {
                    return Some((at_byte, true));
                }
                if rest.starts_with(r"\(") || rest.starts_with(r"\\(") {
                    return Some((at_byte, false));
                }
                // What is escaped begins nothing.
                let escaped = rest[1..].chars().next().map_or(0, char::len_utf8);
                at_byte += escaped;
            }
            _ => {}
        }
        before = Some(letter);
        at_byte += letter.len_utf8();
    }
    None
}

/// Where `mark` stands in `text`, but not in a formula, in code or after a backslash. For the marks of bold and slanted
/// text, which formulas are full of.
#[must_use]
pub fn find_outside(text: &str, mark: &str) -> Option<usize> {
    let mut at_byte = 0;
    let mut before = None;
    while let Some(letter) = text[at_byte..].chars().next() {
        let rest = &text[at_byte..];
        if rest.starts_with(mark) {
            return Some(at_byte);
        }
        let length = skipped(rest, before).unwrap_or_else(|| {
            let escaped = if letter == '\\' {
                rest[1..].chars().next().map_or(0, char::len_utf8)
            } else {
                0
            };
            letter.len_utf8() + escaped
        });
        before = rest[..length].chars().next_back();
        at_byte += length;
    }
    None
}

/// The length of a `$(name)` that `text` begins with, if there is such an icon. `$(x)$` is a formula all the same.
fn icon_length(text: &str) -> Option<usize> {
    crate::rich_text::icon_at(text)
        .filter(|name| name.len() > 1)
        .map(|name| name.len() + 3)
}

/// The length of the formula, the icon or the code that `text` begins with.
fn skipped(text: &str, before: Option<char>) -> Option<usize> {
    if let Some(length) = at(text, before)
        .map(|found| found.length)
        .or_else(|| icon_length(text))
    {
        return Some(length);
    }
    text.starts_with('`')
        .then(|| crate::rich_text::code_length(text))
        .flatten()
}

/// Where `close` stands in `text` and no backslash takes its meaning away.
fn end_of(text: &str, close: &str) -> Option<usize> {
    let mut at_byte = 0;
    while let Some(letter) = text[at_byte..].chars().next() {
        let rest = &text[at_byte..];
        if rest.starts_with(close) {
            return Some(at_byte);
        }
        at_byte += letter.len_utf8();
        if letter == '\\' {
            at_byte += text[at_byte..].chars().next().map_or(0, char::len_utf8);
        }
    }
    None
}

fn has_blank_line(text: &str) -> bool {
    text.split('\n').skip(1).any(|line| line.trim().is_empty())
}

fn is_like_a_formula(latex: &str, needs_a_sign: bool) -> bool {
    let latex = latex.trim();
    let is_a_letter = latex.chars().count() == 1 && latex.starts_with(char::is_alphanumeric);
    latex.contains(['\\', '^', '_', '=', '+', '<', '>', '{']) || (is_a_letter && !needs_a_sign)
}

/// The name of the environment that `text` begins with, if it makes a formula of its own.
fn environment_of(text: &str) -> Option<&str> {
    let name = text.strip_prefix(r"\begin{")?.split_once('}')?.0;
    ENVIRONMENTS
        .contains(&name.trim_end_matches('*'))
        .then_some(name)
}

fn environment(text: &str) -> Option<Found<'_>> {
    let end = format!(r"\end{{{}}}", environment_of(text)?);
    let length = text.find(&end)? + end.len();
    Some(Found {
        latex: &text[..length],
        length,
        is_display: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formulas of a text, one in a place of its own with a star.
    fn all(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        let mut before = None;
        while let Some(letter) = rest.chars().next() {
            let mut length = letter.len_utf8();
            if let Some(formula) = at(rest, before) {
                found.push(format!(
                    "{}{}",
                    if formula.is_display { "*" } else { "" },
                    formula.latex
                ));
                length = formula.length;
            } else if letter == '\\' {
                length += rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            before = rest[..length].chars().next_back();
            rest = &rest[length..];
        }
        found
    }

    #[test]
    fn dollars_go_by_the_rules_of_github() {
        assert_eq!(
            all("This sentence uses `$` and $\\sqrt{3x-1}+(1+x)^2$."),
            ["\\sqrt{3x-1}+(1+x)^2"]
        );
        assert_eq!(all("with $`\\sqrt{3}`$ in it"), ["\\sqrt{3}"]);
        assert_eq!(all("$$\\left( a \\right)$$"), ["*\\left( a \\right)"]);
        assert_eq!(all("$x$, ($y$) and \"$z$\""), ["x", "y", "z"]);
        assert_eq!(all(r"$a \$ b$"), [r"a \$ b"]);
        assert_eq!(
            all("$x$-axis and $n$th"),
            ["x"],
            "a letter follows the second"
        );
    }

    #[test]
    fn money_and_variables_stay_text() {
        for text in [
            "$5 and $10",
            "$20,000 and USD$30,000",
            "from $5/$10 to $7",
            "between $5-$6.",
            "$HOME/$USER and $PATH:$PWD",
            "US$ 5 or 6$ each",
            "a lone $ sign",
            r"\$x\$",
            "$$",
            "$$$",
            "$ x $",
            "",
        ] {
            assert_eq!(all(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn an_icon_is_no_formula() {
        assert_eq!(all(r"$(check) [$\alpha$] and $(x)$"), [r"\alpha", "(x)"]);
        assert_eq!(lines_together(&["$(file_media) of $a", "+ b$"]), 2);
        assert_eq!(
            lines_together(&["$(circle_large) one", "$(circle_large) for 6$"]),
            1
        );
    }

    #[test]
    fn brackets_need_something_like_a_formula() {
        assert_eq!(all(r"\(x\) and \(a^2\)"), ["x", "a^2"]);
        assert_eq!(all(r"\\(a_1\\)"), ["a_1"]);
        assert_eq!(all(r"\[ E = mc^2 \]"), ["* E = mc^2 "]);
        assert_eq!(all(r"\(optional\) \[x\] \[ \] \[link\]\(there\)"), [""; 0]);
    }

    #[test]
    fn an_environment_needs_no_marks() {
        let text = "\\begin{align*}\na &= b\n\\end{align*} then";
        let found = at(text, None).unwrap();
        assert!(
            found.is_display
                && found.latex.ends_with(r"\end{align*}")
                && found.latex.starts_with(r"\begin")
        );
        assert_eq!(&text[found.length..], " then");
        assert_eq!(at(r"\begin{itemize} \end{itemize}", None), None);
    }

    #[test]
    fn lines_of_one_formula_belong_together() {
        let together = |text: &str| lines_together(&text.split('\n').collect::<Vec<_>>());
        assert_eq!(together("a\nb"), 1);
        assert_eq!(together("$$\na\n\n+ b\n$$\nafter"), 5);
        assert_eq!(together("text $$a\nb$$ and $$c\nd$$\nafter"), 3);
        assert_eq!(together("so $a +\nb$ is\nmore"), 2);
        assert_eq!(together("\\begin{align}\na\n\\end{align}\nafter"), 3);
        assert_eq!(together("\\[\na = b\n\\]"), 3);
        // Nothing closes these.
        assert_eq!(together("$$\na\nb"), 1);
        assert_eq!(together("costs $5\nor 6$ more"), 1);
        assert_eq!(together("so $a +\n\nb$"), 1);
        assert_eq!(together("the variable $PATH\nand $HOME"), 1);
        assert_eq!(together("`$$`\n$$"), 1);
        assert_eq!(lines_together(&[]), 0);
    }

    #[test]
    fn a_block_has_its_lines_for_itself() {
        let of = |text: &str| block(&text.split('\n').collect::<Vec<_>>());
        assert_eq!(of("$$a$$"), Some(("a".to_owned(), 1)));
        assert_eq!(of("  $$\n  a\n  $$.\nb"), Some(("\n  a\n  ".to_owned(), 3)));
        assert_eq!(of("\\[ a = b \\]"), Some((" a = b ".to_owned(), 1)));
        assert_eq!(
            of("\\begin{align}a\\end{align}").map(|(latex, _)| latex.len()),
            Some(25)
        );
        for text in [
            "$$a$$ and more",
            "$a$",
            "so $$a$$",
            "$$\na",
            "\\[x\\] done",
            "",
        ] {
            assert_eq!(of(text), None, "{text}");
        }
    }

    #[test]
    fn marks_within_formulas_are_passed_over() {
        assert_eq!(find_outside("a $x_1$ b_c", "_"), Some(9));
        assert_eq!(find_outside("a `_` $_$", "_"), None);
        assert_eq!(find_outside(r"a \* b*", "*"), Some(6));
        assert_eq!(find_outside("a ** b", "**"), Some(2));
    }
}
