//! The colours written in a style sheet, each with its place, and the text of another colour in the same notation.

use csscolorparser::Color;

use crate::HidlSwatch;

/// The end of a longer line, where its swatches stand, is far out of view. Packed style sheets have such lines.
const LINE_MOST: usize = 2_000;

/// The notations with parentheses.
const FUNCTIONS: [&str; 11] =
    ["rgb", "rgba", "hsl", "hsla", "hwb", "hwba", "lab", "lch", "oklab", "oklch", "color"];

/// Every colour of a CSS, SCSS or Less text that can be told without computing anything, in the order of the text.
#[must_use]
pub fn extract_css_swatches_lines(lines: &[&str]) -> Vec<HidlSwatch> {
    let mut found = Vec::new();
    // The first colour of the statement that is being read. Before a `{` it was the name of a selector.
    let mut statement = 0;
    // Whether a value may stand here, so that a selector's or a property's name is no colour.
    let mut value = false;
    let mut comment = false;
    for (line, &text) in lines.iter().enumerate() {
        let mut at = 0;
        while let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
            if comment {
                let Some(end) = rest.find("*/") else { break };
                comment = false;
                at += end + 2;
                continue;
            }
            let first = rest.as_bytes()[0];
            let mut color = None;
            let length = match first {
                b'/' if rest.starts_with("/*") => {
                    comment = true;
                    2
                }
                b'/' if rest.starts_with("//") => break,
                b'"' | b'\'' => quoted(rest, first),
                b'{' => {
                    found.truncate(statement);
                    value = false;
                    1
                }
                b';' | b'}' => {
                    statement = found.len();
                    value = false;
                    1
                }
                b':' | b'(' => {
                    value = true;
                    1
                }
                // `@include button(red)`
                b'@' => {
                    value = true;
                    1 + word(&rest[1..])
                }
                // SCSS puts a value into a name with `#{…}`.
                b'#' if rest.starts_with("#{") => rest.find('}').map_or(rest.len(), |end| end + 1),
                b'#' => {
                    let length = 1 + word(&rest[1..]);
                    color = Some(length);
                    length
                }
                b'$' | b'.' | b'%' | b'&' => 1 + word(&rest[1..]),
                _ => {
                    let length = word(rest);
                    let name = &rest[..length];
                    let is = |other: &str| name.eq_ignore_ascii_case(other);
                    match rest.as_bytes().get(length) {
                        Some(b'(') if is("url") => closing(rest),
                        Some(b'(') if FUNCTIONS.into_iter().any(is) => {
                            let whole = closing(rest);
                            if csscolorparser::parse(&rest[..whole]).is_ok() {
                                color = Some(whole);
                                whole
                            } else {
                                // `rgba(#fff, 0.5)` in SCSS has a colour in it all the same.
                                length
                            }
                        }
                        Some(b':' | b'(') => length,
                        _ => {
                            let letters = name.bytes().all(|sign| sign.is_ascii_alphabetic());
                            // `add` is no `#aadddd`, and what can't be seen has no swatch.
                            let digits = name.bytes().all(|sign| sign.is_ascii_hexdigit());
                            color = (letters && !digits && !is("transparent")).then_some(length);
                            length.max(rest.chars().next().map_or(1, char::len_utf8))
                        }
                    }
                }
            };
            if let Some(length) = color.filter(|_| value && text.len() <= LINE_MOST)
                && let Ok(color) = csscolorparser::parse(&rest[..length])
            {
                let color = color.clamp().to_array();
                found.push(HidlSwatch { line, column: at, length, color });
            }
            at += length;
        }
    }
    found
}

/// `color` in the notation of `old`, a colour that is written in a style sheet.
#[must_use]
pub fn css_color_like(old: &str, color: [f32; 4]) -> String {
    let Some((function, _)) = old.split_once('(') else {
        return hex_like(old, &Color::from(color).clamp().to_css_hex().to_string());
    };
    let alpha = (color[3].clamp(0.0, 1.0) * 100.0).round() / 100.0;
    let color = Color { a: 1.0, ..Color::from(color) }.clamp();
    let new = match function.trim().to_ascii_lowercase().as_str() {
        "rgb" | "rgba" => color.to_css_rgb().to_string(),
        "hsl" | "hsla" => color.to_css_hsl().to_string(),
        "hwb" | "hwba" => color.to_css_hwb().to_string(),
        "lab" => color.to_css_lab().to_string(),
        "lch" => color.to_css_lch().to_string(),
        "oklab" => color.to_css_oklab().to_string(),
        "oklch" => color.to_css_oklch().to_string(),
        _ => color.to_css_color_srgb().to_string(),
    };
    let (name, channels) = new.trim_end_matches(')').split_once('(').unwrap_or((&new, ""));
    // The older form, with commas, has a name of its own for a colour that can be seen through.
    match (old.contains(','), alpha < 1.0) {
        (false, false) => new,
        (false, true) => format!("{name}({channels} / {alpha})"),
        (true, false) => format!("{name}({})", channels.replace(' ', ", ")),
        (true, true) => format!("{name}a({}, {alpha})", channels.replace(' ', ", ")),
    }
}

/// `#rrggbb` as short and in the letters of `old`, which may be a name.
fn hex_like(old: &str, new: &str) -> String {
    let short = old.starts_with('#') && old.len() <= 5;
    let digits = &new.as_bytes()[1..];
    let mut text = if short && digits.chunks(2).all(|pair| pair[0] == pair[1]) {
        std::iter::once('#').chain(digits.iter().step_by(2).map(|&digit| char::from(digit))).collect()
    } else {
        new.to_owned()
    };
    if old.starts_with('#') && old.bytes().any(|sign| sign.is_ascii_uppercase()) {
        text.make_ascii_uppercase();
    }
    text
}

/// The length of the name or number that `rest` begins with.
fn word(rest: &str) -> usize {
    let part = |sign: char| sign.is_alphanumeric() || matches!(sign, '-' | '_') || !sign.is_ascii();
    rest.find(|sign| !part(sign)).unwrap_or(rest.len())
}

/// The length of the quoted text that `rest` begins with, to the end of the line when nothing closes it.
fn quoted(rest: &str, quote: u8) -> usize {
    let bytes = rest.as_bytes();
    let mut at = 1;
    while at < bytes.len() && bytes[at] != quote {
        at += if bytes[at] == b'\\' { 2 } else { 1 };
    }
    // A backslash may stand before a letter of several bytes.
    let mut end = (at + 1).min(bytes.len());
    while !rest.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// Up to the parenthesis that closes the first one of `rest`, or the end of the line.
fn closing(rest: &str) -> usize {
    let mut depth = 0;
    for (at, sign) in rest.bytes().enumerate() {
        match sign {
            b'(' => depth += 1,
            b')' if depth == 1 => return at + 1,
            b')' => depth -= 1,
            _ => {}
        }
    }
    rest.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(text: &str) -> Vec<&str> {
        let lines: Vec<&str> = text.lines().collect();
        let found = extract_css_swatches_lines(&lines);
        found.iter().map(|at| &lines[at.line][at.column..at.column + at.length]).collect()
    }

    #[test]
    fn colours_are_found_in_values_and_nowhere_else() {
        let text = "#add, a:hover #face { color: tomato; }\n\
                    .red { /* red: #fff; */ --sea: #2f6f8f; border: 1px solid RGB(1, 2, 3) }\n\
                    p { background: url(red#fff.png) #FFF8; content: \"red \\\" #000\"; color: var(--red) }\n\
                    p { background: linear-gradient(#fff,\n    hsl(120deg 50% 40% / 0.5), oklch(0.7 0.1 200)); }\n\
                    $red: rgba(#abc, 0.5); // blue: #000\n\
                    @include button(navy, $blue, 10px);\n\
                    .a#{$red} { color: transparent; width: add; margin: -red }\n\
                    p { color: größe; background: rgb(var(--a)) red";
        let expected = [
            "tomato", "#2f6f8f", "RGB(1, 2, 3)", "#FFF8", "#fff", "hsl(120deg 50% 40% / 0.5)", "oklch(0.7 0.1 200)", "#abc",
            "navy", "red",
        ];
        assert_eq!(colors(text), expected);
        let long = format!("p {{ color: red; {} }}\np {{ color: blue }}", " ".repeat(LINE_MOST));
        assert_eq!(colors(&long), ["blue"]);
    }

    #[test]
    fn another_colour_keeps_the_notation() {
        let half = [1.0, 0.0, 0.0, 0.5];
        let red = [1.0, 0.0, 0.0, 1.0];
        for (old, color, new) in [
            ("#0f0", red, "#f00"),
            ("#0f08", [0.2, 0.4, 0.6, 1.0], "#369"),
            ("#0f0", [0.21, 0.4, 0.6, 1.0], "#366699"),
            ("#00FF00", [0.0, 0.0, 1.0, 1.0], "#0000FF"),
            ("#00ff00", half, "#ff000080"),
            ("tomato", red, "#ff0000"),
            ("rgb(1, 2, 3)", red, "rgb(255, 0, 0)"),
            ("rgb(1, 2, 3)", half, "rgba(255, 0, 0, 0.5)"),
            ("rgba(1, 2, 3, 0.2)", red, "rgb(255, 0, 0)"),
            ("rgb(1 2 3)", half, "rgb(255 0 0 / 0.5)"),
            ("hsl(120, 50%, 40%)", red, "hsl(0, 100%, 50%)"),
        ] {
            assert_eq!(css_color_like(old, color), new, "{old}");
        }
        for old in ["hwb(1 2% 3%)", "lab(50 1 2)", "lch(50 1 2)", "oklab(0.5 0.1 0.1)", "oklch(0.7 0.1 200)", "color(srgb 1 0 0)"] {
            let new = css_color_like(old, red);
            assert_eq!(new.split('(').next(), old.split('(').next());
            let read = csscolorparser::parse(&new).expect("a colour").to_array();
            assert!(read.iter().zip(red).all(|(a, b)| (a - b).abs() < 0.01), "{new} is {read:?}");
        }
    }

    #[test]
    fn no_text_stops_it() {
        // Quotes, comments and letters of several bytes that end where nothing expects it.
        for text in ["'\\ä", "\"", "/*", "a: rgb(", "a: url(", "#", "a:#ä", "a: 'x\\", "@", "$", "a: é", "}", "a:\u{1f3fd}red"] {
            colors(text);
            colors(&format!("a:{text}\n{text}"));
        }
    }
}
