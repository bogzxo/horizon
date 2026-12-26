//! Reads the text of a snippet: places to fill in, variables and what they are changed to.

use std::collections::HashMap;

use super::transform::{Case, Part, Transform};
use super::{SnippetOccurrence, SnippetTabstop};

/// The text that a snippet writes, and where its places are in it.
#[derive(Clone, Debug)]
pub(super) struct Parsed {
    pub text: String,
    pub tabstops: Vec<SnippetTabstop>,
    /// What the places write that repeat another one in a changed form, by their order.
    pub transforms: HashMap<usize, Transform>,
}

/// One place in the order they are written in, which is its index in the list of all.
struct Place {
    stop: u32,
    start: usize,
    length: usize,
    /// What is there before anything is typed, `None` for a place that repeats another one.
    says: Option<String>,
    choices: Option<Vec<String>>,
    transform: Option<Transform>,
}

pub(super) struct Parser<'a> {
    pub snippet: &'a str,
    /// The value of a variable, `None` when there is none with that name.
    pub variables: &'a dyn Fn(&str) -> Option<String>,
    /// What stands before the text in the line the snippet goes into. Its other lines get it too.
    pub indent: &'a str,
    /// One step of indentation in the text, which a tab at the start of a line of the snippet becomes.
    pub step: &'a str,
}

/// Where the reading is and what has been read.
struct Reader<'a> {
    of: &'a Parser<'a>,
    source: &'a str,
    at: usize,
    out: String,
    places: Vec<Place>,
}

impl Parser<'_> {
    pub(super) fn parse(&self) -> Parsed {
        let source = self.snippet.replace("\r\n", "\n").replace('\r', "\n");
        let mut reader = Reader { of: self, source: &source, at: 0, out: String::with_capacity(source.len()), places: Vec::new() };
        reader.segment(false);
        let Reader { mut out, mut places, .. } = reader;

        // The first text and the first choices of a stop count for all of its places.
        let mut first: HashMap<u32, (Option<String>, Option<Vec<String>>)> = HashMap::new();
        for place in &places {
            let (says, choices) = first.entry(place.stop).or_default();
            if says.is_none() {
                says.clone_from(&place.says);
            }
            if choices.is_none() {
                choices.clone_from(&place.choices);
            }
        }
        for at in 0..places.len() {
            let place = &mut places[at];
            if place.says.is_some() {
                continue;
            }
            let Some((Some(says), _)) = first.get(&place.stop) else { continue };
            let says = place.transform.as_ref().map_or_else(|| says.clone(), |transform| transform.apply(says));
            if says.is_empty() {
                continue;
            }
            let start = place.start;
            place.length = says.len();
            out.insert_str(start, &says);
            for (other, place) in places.iter_mut().enumerate() {
                if place.start > start || place.start == start && other > at {
                    place.start += says.len();
                }
            }
            places[at].says = Some(says);
        }

        let end = places.len();
        let mut stops: HashMap<u32, Vec<SnippetOccurrence>> = HashMap::new();
        let mut transforms = HashMap::new();
        for (order, place) in places.into_iter().enumerate() {
            let occurrence = SnippetOccurrence { start_offset: place.start, length: place.length, order };
            stops.entry(place.stop).or_default().push(occurrence);
            if let Some(transform) = place.transform {
                transforms.insert(order, transform);
            }
        }
        // Without a last place it is the end.
        stops.entry(0).or_insert_with(|| vec![SnippetOccurrence { start_offset: out.len(), length: 0, order: end }]);
        let mut tabstops: Vec<SnippetTabstop> = stops
            .into_iter()
            .map(|(index, occurrences)| {
                let choices = first.remove(&index).and_then(|(_, choices)| choices);
                SnippetTabstop { index, occurrences, choices }
            })
            .collect();
        tabstops.sort_by_key(|stop| stop.index.checked_sub(1).unwrap_or(u32::MAX));
        Parsed { text: out, tabstops, transforms }
    }
}

impl Reader<'_> {
    fn next(&self) -> Option<char> {
        self.source[self.at..].chars().next()
    }

    /// Goes past `what` if it is next.
    fn takes(&mut self, what: char) -> bool {
        let is_next = self.next() == Some(what);
        if is_next {
            self.at += what.len_utf8();
        }
        is_next
    }

    fn take(&mut self) -> Option<char> {
        let next = self.next()?;
        self.at += next.len_utf8();
        Some(next)
    }

    fn take_while(&mut self, fits: impl Fn(char) -> bool) -> &str {
        let rest = &self.source[self.at..];
        let length = rest.find(|ch| !fits(ch)).unwrap_or(rest.len());
        self.at += length;
        &rest[..length]
    }

    /// The text up to the end, or up to the brace that closes it.
    fn segment(&mut self, in_braces: bool) {
        while let Some(next) = self.take() {
            match next {
                '}' if in_braces => return,
                '\\' => {
                    let escaped = self.next().filter(|next| matches!(next, '$' | '}' | '\\'));
                    if escaped.is_some() {
                        self.at += 1;
                    }
                    self.out.push(escaped.unwrap_or('\\'));
                }
                '$' => self.dollar(),
                next => self.letter(next),
            }
        }
    }

    fn letter(&mut self, letter: char) {
        let line = self.out.rfind('\n').map_or(0, |at| at + 1);
        if letter == '\t' && self.out[line..].chars().all(char::is_whitespace) {
            self.out.push_str(self.of.step);
            return;
        }
        self.out.push(letter);
        if letter == '\n' {
            self.out.push_str(self.of.indent);
        }
    }

    /// What stands after a `$`.
    fn dollar(&mut self) {
        let start = self.at;
        if self.takes('{') {
            if !self.braces() {
                self.at = start + 1;
                self.out.push_str("${");
            }
            return;
        }
        if let Some(stop) = self.number() {
            self.place(stop, None, None);
            return;
        }
        let name = self.name();
        match (self.of.variables)(&name) {
            Some(value) => self.write(&name, &value),
            None => {
                self.out.push('$');
                self.out.push_str(&name);
            }
        }
    }

    fn number(&mut self) -> Option<u32> {
        let digits = self.take_while(|ch| ch.is_ascii_digit());
        (!digits.is_empty()).then(|| digits.parse().unwrap_or(u32::MAX - 1))
    }

    /// The name of a variable, empty when none begins here.
    fn name(&mut self) -> String {
        if self.next().is_some_and(|ch| ch.is_ascii_digit()) {
            return String::new();
        }
        self.take_while(|ch| ch.is_ascii_alphanumeric() || ch == '_').to_owned()
    }

    /// A place without a text of its own.
    fn place(&mut self, stop: u32, choices: Option<Vec<String>>, transform: Option<Transform>) {
        self.places.push(Place { stop, start: self.out.len(), length: 0, says: None, choices, transform });
    }

    /// What stands after `${`. `false` when it is nothing that a snippet knows.
    fn braces(&mut self) -> bool {
        let Some(stop) = self.number() else { return self.variable() };
        match self.take() {
            None | Some('}') => self.place(stop, None, None),
            Some(':') => {
                let (start, place) = (self.out.len(), self.places.len());
                self.place(stop, None, None);
                self.segment(true);
                self.places[place].length = self.out.len() - start;
                self.places[place].says = Some(self.out[start..].to_owned());
            }
            Some('|') => {
                let choices = self.choices();
                let start = self.out.len();
                let says = choices.first().cloned().unwrap_or_default();
                self.place(stop, Some(choices), None);
                says.chars().for_each(|letter| self.letter(letter));
                let last = self.places.last_mut().expect("the place from before");
                last.length = self.out.len() - start;
                last.says = Some(says);
            }
            Some('/') => match self.transform() {
                Some(transform) => self.place(stop, None, Some(transform)),
                None => return false,
            },
            Some(_) => return false,
        }
        true
    }

    fn variable(&mut self) -> bool {
        let name = self.name();
        if name.is_empty() {
            return false;
        }
        let value = (self.of.variables)(&name).filter(|value| !value.is_empty());
        match self.take() {
            Some('}') => self.write(&name, &value.unwrap_or_default()),
            Some(':') => {
                // The default is read in any case, to find its end.
                let (length, places) = (self.out.len(), self.places.len());
                self.segment(true);
                if let Some(value) = value {
                    self.out.truncate(length);
                    self.places.truncate(places);
                    self.write(&name, &value);
                }
            }
            Some('/') => match self.transform() {
                Some(transform) => self.write(&name, &transform.apply(&value.unwrap_or_default())),
                None => return false,
            },
            _ => return false,
        }
        true
    }

    /// Writes the value of a variable. What was selected has the indentation of its lines already, and they move in by as much as the snippet
    /// puts before the first of them.
    fn write(&mut self, name: &str, value: &str) {
        if name != "TM_SELECTED_TEXT" {
            value.chars().for_each(|letter| self.letter(letter));
            return;
        }
        let (line, before) = self.out.rfind('\n').map_or((0, ""), |at| (at + 1, self.of.indent));
        let line = &self.out[line..];
        let space = &line[..line.len() - line.trim_start().len()];
        let more = format!("\n{}", space.strip_prefix(before).unwrap_or_default());
        self.out.push_str(&value.replace('\n', &more));
    }

    fn choices(&mut self) -> Vec<String> {
        let (mut all, mut one) = (Vec::new(), String::new());
        while let Some(next) = self.take() {
            match next {
                '\\' => {
                    let escaped = self.next().filter(|next| matches!(next, ',' | '|' | '\\' | '}' | '$'));
                    if escaped.is_some() {
                        self.at += 1;
                    }
                    one.push(escaped.unwrap_or('\\'));
                }
                ',' => all.push(std::mem::take(&mut one)),
                '|' => {
                    all.push(one);
                    self.takes('}');
                    return all;
                }
                next => one.push(next),
            }
        }
        if !one.is_empty() {
            all.push(one);
        }
        all
    }

    /// `expression/what is written/options}`, from behind the first slash on.
    fn transform(&mut self) -> Option<Transform> {
        let mut pattern = String::new();
        loop {
            match self.take()? {
                '/' => break,
                '\\' => {
                    let escaped = self.take()?;
                    if escaped != '/' {
                        pattern.push('\\');
                    }
                    pattern.push(escaped);
                }
                next => pattern.push(next),
            }
        }
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            match self.take()? {
                '/' => break,
                '\\' => match self.take()? {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    escaped if escaped.is_alphanumeric() => text.extend(['\\', escaped]),
                    escaped => text.push(escaped),
                },
                '$' => {
                    let start = self.at;
                    if let Some(group) = self.group() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                        parts.push(group);
                    } else {
                        self.at = start;
                        text.push('$');
                    }
                }
                next => text.push(next),
            }
        }
        parts.push(Part::Text(text));
        let options = self.take_while(char::is_alphabetic).to_owned();
        self.takes('}').then(|| Transform::new(&pattern, parts, &options))
    }

    /// A group of the match in what a transform writes, from behind the `$` on.
    fn group(&mut self) -> Option<Part> {
        let plain = |index| Part::Group { index, case: None, yes: None, no: String::new() };
        if !self.takes('{') {
            return self.number().map(|index| plain(index as usize));
        }
        let index = self.number()? as usize;
        if self.takes('}') {
            return Some(plain(index));
        }
        if !self.takes(':') {
            return None;
        }
        let mut said = String::new();
        loop {
            match self.take()? {
                '}' => break,
                '\\' => said.push(self.take()?),
                next => said.push(next),
            }
        }
        let group = |yes: Option<&str>, no: &str| Part::Group { index, case: None, yes: yes.map(str::to_owned), no: no.to_owned() };
        Some(match said.chars().next() {
            Some('/') => Part::Group { index, case: Case::named(&said[1..]), yes: None, no: String::new() },
            Some('+') => group(Some(&said[1..]), ""),
            Some('?') => {
                let (yes, no) = said[1..].split_once(':').unwrap_or((&said[1..], ""));
                group(Some(yes), no)
            }
            Some('-') => group(None, &said[1..]),
            _ => group(None, &said),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(snippet: &str, indent: &str, step: &str) -> Parsed {
        let variables = |name: &str| match name {
            "TM_FILENAME_BASE" => Some("my-first_page".to_owned()),
            "TM_SELECTED_TEXT" => Some("a();\n    if b {\n        c();\n    }".to_owned()),
            "CLIPBOARD" => Some(String::new()),
            _ => None,
        };
        Parser { snippet, variables: &variables, indent, step }.parse()
    }

    fn text(snippet: &str) -> String {
        parse(snippet, "", "\t").text
    }

    #[test]
    fn variables_write_their_value_or_the_default() {
        assert_eq!(text("$TM_FILENAME_BASE.${TM_FILENAME_BASE}"), "my-first_page.my-first_page");
        assert_eq!(text("${CLIPBOARD:nothing}|${CLIPBOARD}|${TM_FILENAME_BASE:nothing}"), "nothing||my-first_page");
        assert_eq!(text("$money ${other} \\$TM_FILENAME_BASE"), "$money  $TM_FILENAME_BASE");
        // A default can have places of its own, which go with it when there is a value.
        let parsed = parse("${CLIPBOARD:${1:a}} ${TM_FILENAME_BASE:${2:b}}", "", "\t");
        assert_eq!(parsed.text, "a my-first_page");
        assert_eq!(parsed.tabstops.iter().map(|stop| stop.index).collect::<Vec<_>>(), [1, 0]);
    }

    #[test]
    fn a_name_is_written_in_another_form() {
        assert_eq!(text("class ${TM_FILENAME_BASE/(.*)/${1:/pascalcase}/} {}"), "class MyFirstPage {}");
        assert_eq!(text("${TM_FILENAME_BASE/[-_]/ /g}"), "my first page");
        assert_eq!(text(r"${TM_FILENAME_BASE/^(.*)$/a\/$1\/b/}"), "a/my-first_page/b");
        assert_eq!(text("${TM_FILENAME_BASE/(first)|(last)/${1:+1st}${2:?2nd:!}/}"), "my-1st!_page");
        assert_eq!(text("${TM_FILENAME_BASE/broken}"), "${TM_FILENAME_BASE/broken}");
        // The place that repeats another one begins with the changed text.
        let parsed = parse("${1:big_name} ${1/(.*)/${1:/upcase}/}", "", "\t");
        assert_eq!(parsed.text, "big_name BIG_NAME");
        assert_eq!(parsed.transforms.len(), 1);
    }

    #[test]
    fn tabs_at_the_start_of_a_line_become_the_steps_of_the_text() {
        assert_eq!(parse("if a:\n\tb\n\t\tc\td", "  ", "    ").text, "if a:\n      b\n          c\td");
    }

    #[test]
    fn what_was_selected_moves_in_with_its_lines() {
        let wrapped = parse("try {\n\t$TM_SELECTED_TEXT\n}", "    ", "    ").text;
        assert_eq!(wrapped, "try {\n        a();\n        if b {\n            c();\n        }\n    }");
        // Without anything before it, its lines stay where they are.
        assert_eq!(parse("${TM_SELECTED_TEXT:$1};", "    ", "    ").text, "a();\n    if b {\n        c();\n    };");
    }
}
