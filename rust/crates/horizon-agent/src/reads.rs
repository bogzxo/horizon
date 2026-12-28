//! Whether a line of HIDL only reads values, so that it goes no further than looking at the game that somebody plays.

/// Whether nothing in `code` can call, change or make something: names, numbers and plain text with dots, brackets and
/// operators between them, or a list of such. Whatever isn't known here counts as more than reading.
#[must_use]
pub fn only_reads(code: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Last {
        Nothing,
        Name,
        Value,
        /// A bracket that closes.
        Closed,
        Sign(char),
    }
    let is_word = |letter: char| letter.is_alphanumeric() || letter == '_';
    let mut rest = code.trim();
    let mut last = Last::Nothing;
    if rest.is_empty() {
        return false;
    }
    while let Some(letter) = rest.chars().next() {
        let after_value = matches!(last, Last::Name | Last::Value | Last::Closed);
        let mut length = letter.len_utf8();
        if is_word(letter) {
            // Two words beside each other are a statement, such as `await scene`.
            if after_value {
                return false;
            }
            length = rest.find(|letter| !is_word(letter)).unwrap_or(rest.len());
            if letter.is_ascii_digit() {
                let fraction = rest[length..].strip_prefix('.').filter(|rest| rest.starts_with(|letter: char| letter.is_ascii_digit()));
                length += fraction.map_or(0, |rest| 1 + rest.find(|letter| !is_word(letter)).unwrap_or(rest.len()));
            }
            last = if letter.is_ascii_digit() { Last::Value } else { Last::Name };
        } else {
            match letter {
                ' ' | '\t' | '\n' | '\r' => {
                    rest = &rest[length..];
                    continue;
                }
                '"' => {
                    let Some(end) = rest[1..].find('"') else { return false };
                    // With a brace or a `\` it isn't only text.
                    if after_value || rest[1..=end].contains(['{', '\\']) {
                        return false;
                    }
                    length = end + 2;
                    last = Last::Value;
                }
                // Behind a name it is a call.
                '(' if after_value => return false,
                '(' | '[' | ',' | '.' | '?' | ':' | '*' | '/' | '%' => last = Last::Sign(letter),
                ')' | ']' => last = Last::Closed,
                '+' | '-' if last == Last::Sign(letter) => return false,
                '+' | '-' => last = Last::Sign(letter),
                // The end of `<<=` and `>>=`.
                '<' | '>' if last == Last::Sign(letter) => return false,
                '=' | '!' | '<' | '>' if rest[1..].starts_with('=') => {
                    length = 2;
                    last = Last::Sign('=');
                    // `<<=` and the like change something.
                    if rest[2..].starts_with(['=', '>']) {
                        return false;
                    }
                }
                '!' if !after_value => last = Last::Sign('!'),
                '<' | '>' => last = Last::Sign(letter),
                '&' | '|' if rest[1..].starts_with(letter) => {
                    length = 2;
                    last = Last::Sign(letter);
                }
                _ => return false,
            }
            // `+=`, `??=` and the like.
            if matches!(last, Last::Sign(sign) if sign != '=' && sign != '(' && sign != '[' && sign != ',') && rest[length..].starts_with('=') && !rest[length..].starts_with("==") {
                return false;
            }
        }
        rest = &rest[length..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_and_everything_else_is_more() {
        for code in [
            "scene.Office.office.gold",
            "[scene.Office.office.ticks, scene.Ada.crew.paid]",
            "hits[2].damage * 1.5 + 0.25",
            "scene.Hero.position.x >= 3 && !(a == b) || c != -1",
            "name == \"Ada (cook)\"",
            "a ?? 0",
            "speed > 2 ? 1 : 0",
            " coins ",
        ] {
            assert!(only_reads(code), "{code}");
        }
        for code in [
            "",
            "coins = 3",
            "coins += 1",
            "coins ??= 1",
            "coins++",
            "--coins",
            "heal(3)",
            "scene.find(\"Hero\")",
            "makers[0](1)",
            "(heal)(3)",
            "await scene",
            "destroy hero",
            "a; b",
            "x => x",
            "{ a }",
            "$\"{heal(3)}\"",
            "\"{heal(3)}\"",
            "\"open",
            "a >>= 1",
            "a <<= 1",
            "@scene a",
            "heal\n(3)",
        ] {
            assert!(!only_reads(code), "{code}");
        }
    }
}
