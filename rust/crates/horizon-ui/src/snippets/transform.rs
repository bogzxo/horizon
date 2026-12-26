//! A change of what a variable or another place says, `${TM_FILENAME_BASE/(.*)/${1:/pascalcase}/}`.

use regex::{Captures, Regex, RegexBuilder};

/// Written with a regular expression as VS Code does it. One that can't be read changes nothing.
#[derive(Clone, Debug)]
pub(super) struct Transform {
    regex: Option<Regex>,
    parts: Vec<Part>,
    /// Every match and not only the first.
    every: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Part {
    Text(String),
    /// What a group of the match says, or `yes` in its place, or `no` when it says nothing.
    Group { index: usize, case: Option<Case>, yes: Option<String>, no: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Case {
    Upper,
    Lower,
    Capital,
    Pascal,
    Camel,
    Snake,
    Kebab,
}

impl Case {
    pub(super) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "upcase" => Self::Upper,
            "downcase" => Self::Lower,
            "capitalize" => Self::Capital,
            "pascalcase" => Self::Pascal,
            "camelcase" => Self::Camel,
            "snakecase" => Self::Snake,
            "kebabcase" => Self::Kebab,
            _ => return None,
        })
    }

    fn of(self, text: &str) -> String {
        match self {
            Self::Upper => text.to_uppercase(),
            Self::Lower => text.to_lowercase(),
            Self::Capital => with_first(text, true),
            // The letters after the first of a word stay as they are, so `XMLFile` is one word that needs no change.
            Self::Pascal | Self::Camel => {
                let words = text.split(|ch: char| !ch.is_alphanumeric()).filter(|word| !word.is_empty());
                let cased = words.enumerate().map(|(at, word)| with_first(word, at > 0 || self == Self::Pascal));
                cased.collect()
            }
            Self::Snake => apart(text, '_'),
            Self::Kebab => apart(text, '-'),
        }
    }
}

fn with_first(text: &str, upper: bool) -> String {
    let mut letters = text.chars();
    let Some(first) = letters.next() else { return String::new() };
    let first: String = if upper { first.to_uppercase().collect() } else { first.to_lowercase().collect() };
    first + letters.as_str()
}

/// `parseXMLFile` as `parse_xml_file`.
fn apart(text: &str, between: char) -> String {
    let letters: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 4);
    for (at, &letter) in letters.iter().enumerate() {
        if !letter.is_alphanumeric() {
            if !out.is_empty() && !out.ends_with(between) {
                out.push(between);
            }
            continue;
        }
        let before = at.checked_sub(1).map(|at| letters[at]);
        let starts_word = letter.is_uppercase()
            && before.is_some_and(|before| {
                before.is_lowercase()
                    || before.is_alphanumeric() && letters.get(at + 1).is_some_and(|next| next.is_lowercase())
            });
        if starts_word {
            out.push(between);
        }
        out.extend(letter.to_lowercase());
    }
    out.truncate(out.trim_end_matches(between).len());
    out
}

impl Transform {
    pub(super) fn new(pattern: &str, parts: Vec<Part>, options: &str) -> Self {
        let has = |option| options.contains(option);
        let regex = RegexBuilder::new(pattern)
            .case_insensitive(has('i'))
            .multi_line(has('m'))
            .dot_matches_new_line(has('s'))
            .build()
            .ok();
        Self { regex, parts, every: has('g') }
    }

    pub(super) fn apply(&self, text: &str) -> String {
        let Some(regex) = &self.regex else { return text.to_owned() };
        let mut out = String::with_capacity(text.len());
        let mut end = 0;
        let mut matches = 0;
        for found in regex.captures_iter(text).take(if self.every { usize::MAX } else { 1 }) {
            let Some(whole) = found.get(0) else { continue };
            out.push_str(&text[end..whole.start()]);
            self.write(&mut out, Some(&found));
            end = whole.end();
            matches += 1;
        }
        // Without a match only something written for that case counts.
        let has_no = |part: &Part| matches!(part, Part::Group { no, .. } if !no.is_empty());
        if matches == 0 && self.parts.iter().any(has_no) {
            self.write(&mut out, None);
            return out;
        }
        out + &text[end..]
    }

    fn write(&self, out: &mut String, found: Option<&Captures>) {
        for part in &self.parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Group { index, case, yes, no } => {
                    let said = found.and_then(|found| found.get(*index)).map_or("", |group| group.as_str());
                    match (said, yes, case) {
                        ("", ..) => out.push_str(no),
                        (_, Some(yes), _) => out.push_str(yes),
                        (_, None, Some(case)) => out.push_str(&case.of(said)),
                        (_, None, None) => out.push_str(said),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_change_their_case_as_in_vs_code() {
        let all = |text: &str| {
            [Case::Upper, Case::Lower, Case::Capital, Case::Pascal, Case::Camel, Case::Snake, Case::Kebab].map(|case| case.of(text))
        };
        assert_eq!(all("bar-foo baz"), ["BAR-FOO BAZ", "bar-foo baz", "Bar-foo baz", "BarFooBaz", "barFooBaz", "bar_foo_baz", "bar-foo-baz"]);
        assert_eq!(all("parseXMLFile")[3..], ["ParseXMLFile", "parseXMLFile", "parse_xml_file", "parse-xml-file"]);
        assert_eq!(all("_größe_")[3..], ["Größe", "größe", "größe", "größe"]);
        assert_eq!(all(""), [""; 7]);
    }

    #[test]
    fn what_is_found_is_replaced_once_or_everywhere() {
        let group = |index, case| Part::Group { index, case, yes: None, no: String::new() };
        let first = Transform::new("(^|_)([a-z])", vec![group(2, Some(Case::Upper))], "");
        let every = Transform::new("(^|_)([a-z])", vec![group(2, Some(Case::Upper))], "g");
        assert_eq!((first.apply("a_big_one"), every.apply("a_big_one")), ("A_big_one".into(), "ABigOne".into()));
        // The end of the name goes.
        assert_eq!(Transform::new(r"(.*)\..+$", vec![group(1, None)], "").apply("main.test.rs"), "main.test");
        assert_eq!(Transform::new("(", vec![], "").apply("as it is"), "as it is", "that is no expression");
    }

    #[test]
    fn a_group_can_stand_for_other_words() {
        let or = |yes: Option<&str>, no: &str| Part::Group { index: 1, case: None, yes: yes.map(str::to_owned), no: no.to_owned() };
        let transform = Transform::new("^(async )?.*$", vec![or(Some("waits"), "goes on")], "");
        assert_eq!((transform.apply("async run"), transform.apply("run")), ("waits".into(), "goes on".into()));
        let nothing_found = Transform::new("^(x)$", vec![or(None, "none")], "");
        assert_eq!(nothing_found.apply("abc"), "none");
    }
}
