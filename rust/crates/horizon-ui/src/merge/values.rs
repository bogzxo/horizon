//! The values both sides changed, by name. Git merges whole lines, so two people who each changed another value of one call have a
//! conflict. Where the lines still have the same shape on both sides, the values can be told apart, and each that only one side
//! changed is taken from that side.

use std::ops::Range;

use super::MergeSide;

/// Longer stretches are read as text, since nobody goes through a table of that many values.
const MOST_TOKENS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A name or a number.
    Word,
    /// Something in quotes.
    Text,
    Space,
    /// The end of a line.
    End,
    Sign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token<'a> {
    text: &'a str,
    kind: Kind,
}

/// A named value that at least one side changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub name: String,
    /// What it was before, what it is on the own side and what on the other one.
    pub before: String,
    pub mine: String,
    pub theirs: String,
}

impl Value {
    pub fn is_changed_by(&self, side: MergeSide) -> bool {
        match side {
            MergeSide::Mine => self.mine != self.before,
            MergeSide::Theirs => self.theirs != self.before,
        }
    }
}

/// What both sides made of the same lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    /// What the values are given to, like `weather.change`.
    pub given_to: Option<String>,
    pub list: Vec<Value>,
    /// The lines with the values of both sides, when no value was changed by both.
    pub merged: Option<Vec<String>>,
}

impl Values {
    /// Reads the three versions of a stretch of lines. `None` when more than named values differ.
    pub fn read(before: &[String], mine: &[String], theirs: &[String]) -> Option<Self> {
        if before.is_empty() || before.len() != mine.len() || before.len() != theirs.len() {
            return None;
        }
        let [was, own, other] = [before, mine, theirs].map(split);
        if was.len() > MOST_TOKENS || was.len() != own.len() || was.len() != other.len() {
            return None;
        }
        let all: Vec<[Token<'_>; 3]> = (0..was.len())
            .map(|at| [was[at], own[at], other[at]])
            .collect();
        let is_changed = |[was, own, other]: &[Token<'_>; 3]| was != own || was != other;
        let is_value = |tokens: &[Token<'_>; 3]| {
            tokens
                .iter()
                .all(|token| matches!(token.kind, Kind::Word | Kind::Text))
        };
        if all
            .iter()
            .any(|tokens| is_changed(tokens) && !is_value(tokens))
        {
            return None;
        }

        // Each value is known by the place of its name, since a name can be there twice.
        let mut found: Vec<Named> = Vec::new();
        for (at, _) in all
            .iter()
            .enumerate()
            .filter(|(_, tokens)| is_changed(tokens))
        {
            let named = Named::of(&was, at)?;
            match found.iter_mut().find(|known| known.name == named.name) {
                Some(known) => known.starts_by(named.value.start),
                None => found.push(named),
            }
        }
        let first = found.first()?;
        let text = |side: &[Token<'_>], named: &Named| said(&side[named.value.clone()]);
        let value = |named: &Named| Value {
            name: was[named.name]
                .text
                .trim_matches(['"', '\'', '`'])
                .to_owned(),
            before: text(&was, named),
            mine: text(&own, named),
            theirs: text(&other, named),
        };
        let list: Vec<Value> = found.iter().map(value).collect();
        // By the letter, since the texts of the table have their spaces drawn together.
        let is_disputed = |named: &Named| {
            let [was, own, other] = [&was, &own, &other].map(|side| &side[named.value.clone()]);
            own != was && other != was && own != other
        };
        let merged = (!found.iter().any(is_disputed)).then(|| {
            let taken = all
                .iter()
                .map(|[was, own, other]| if own == was { other.text } else { own.text });
            taken
                .collect::<String>()
                .split('\n')
                .map(str::to_owned)
                .collect()
        });
        Some(Self {
            given_to: callee(&was, first.name),
            list,
            merged,
        })
    }
}

/// Where the name of a value is and where the value.
struct Named {
    name: usize,
    value: Range<usize>,
}

impl Named {
    /// The value that the token `at` is in, or is a part of, as in `at: vec3(1, 2, 3)`.
    fn of(tokens: &[Token<'_>], at: usize) -> Option<Self> {
        let (mut from, mut inside) = (at, at);
        loop {
            from = begin_of(tokens, from);
            if let Some(named) = Self::in_stretch(tokens, from, inside) {
                return Some(named);
            }
            // Not in this stretch, so in what the bracket around it belongs to.
            inside = opener(tokens, from)?;
            from = inside;
        }
    }

    /// Reads `name: type = value` or `name = value` between `from` and the end of the stretch that `inside` is in.
    fn in_stretch(tokens: &[Token<'_>], from: usize, inside: usize) -> Option<Self> {
        let is = |at: usize, sign: &str| {
            tokens
                .get(at)
                .is_some_and(|token| token.kind == Kind::Sign && token.text == sign)
        };
        // Signs of two letters, such as `==` and `::`, give no value.
        let pairs = ["=", ":", ">", "<", "!", "+", "-", "*", "/"];
        let gives = |at: usize, sign: &str| {
            let is_pair = is(at + 1, "=")
                || is(at + 1, ">")
                || is(at + 1, sign)
                || (at > 0 && pairs.iter().any(|before| is(at - 1, *before)));
            is(at, sign) && !is_pair
        };
        let first = (from..inside).find(|&at| gives(at, ":") || gives(at, "="))?;
        let named = |token: &Token<'_>| {
            matches!(token.kind, Kind::Word | Kind::Text)
                && !token.text.starts_with(|first: char| first.is_ascii_digit())
        };
        let name = (from..first)
            .rev()
            .find(|&at| tokens[at].kind != Kind::Space)
            .filter(|&at| named(&tokens[at]))?;
        let last = (first..inside)
            .rev()
            .find(|&at| gives(at, "="))
            .unwrap_or(first);
        Some(Self {
            name,
            value: last + 1..end_of(tokens, inside),
        })
    }

    /// Takes in a change further to the front, such as that of a type.
    fn starts_by(&mut self, start: usize) {
        self.value.start = self.value.start.min(start);
    }
}

/// Goes back from `at` over whole brackets, to where the stretch between two commas, brackets or lines begins that it is in.
fn begin_of(tokens: &[Token<'_>], at: usize) -> usize {
    let mut depth = 0_usize;
    for before in (0..at).rev() {
        let token = tokens[before];
        match token.text {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" if depth == 0 => return before + 1,
            "(" | "[" | "{" => depth -= 1,
            "," | ";" if depth == 0 => return before + 1,
            _ if token.kind == Kind::End && depth == 0 => return before + 1,
            _ => {}
        }
    }
    0
}

/// The bracket that is open at `at`.
fn opener(tokens: &[Token<'_>], at: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for before in (0..at).rev() {
        match tokens[before].text {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" if depth == 0 => return Some(before),
            "(" | "[" | "{" => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Where the stretch ends that `at` is in.
fn end_of(tokens: &[Token<'_>], at: usize) -> usize {
    let mut depth = 0_usize;
    for (after, token) in tokens.iter().enumerate().skip(at) {
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" if depth == 0 => return after,
            ")" | "]" | "}" => depth -= 1,
            "," | ";" if depth == 0 => return after,
            _ if token.kind == Kind::End && depth == 0 => return after,
            _ => {}
        }
    }
    tokens.len()
}

/// What stands before the round bracket that `at` is in, like `weather.change`.
fn callee(tokens: &[Token<'_>], at: usize) -> Option<String> {
    let open = opener(tokens, at).filter(|&open| tokens[open].text == "(")?;
    let belongs = |token: &Token<'_>| token.kind == Kind::Word || token.text == ".";
    let from = (0..open)
        .rev()
        .take_while(|&before| belongs(&tokens[before]))
        .last()?;
    Some(said(&tokens[from..open])).filter(|name| !name.is_empty())
}

/// The text of some tokens in one row.
fn said(tokens: &[Token<'_>]) -> String {
    let text: String = tokens.iter().map(|token| token.text).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split(lines: &[String]) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            tokens.push(Token {
                text: "\n",
                kind: Kind::End,
            });
        }
        let mut rest = line.as_str();
        while let Some(first) = rest.chars().next() {
            let (kind, length) = measure(rest, first);
            let (text, after) = rest.split_at(length);
            tokens.push(Token { text, kind });
            rest = after;
        }
    }
    tokens
}

/// What `rest` begins with, and how many bytes that has.
fn measure(rest: &str, first: char) -> (Kind, usize) {
    let run =
        |goes_on: &dyn Fn(char) -> bool| rest.find(|letter| !goes_on(letter)).unwrap_or(rest.len());
    let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
    if first.is_whitespace() {
        return (Kind::Space, run(&char::is_whitespace));
    }
    if first.is_ascii_digit() {
        // A point belongs to the number as long as a digit follows, so `1.5` is one and `1..5` isn't.
        let mut length = run(&is_letter);
        while let Some(after) = rest[length..]
            .strip_prefix('.')
            .filter(|after| after.starts_with(|next: char| next.is_ascii_digit()))
        {
            length += 1 + after
                .find(|letter| !is_letter(letter))
                .unwrap_or(after.len());
        }
        return (Kind::Word, length);
    }
    if is_letter(first) {
        return (Kind::Word, run(&is_letter));
    }
    if matches!(first, '"' | '\'' | '`') {
        let mut is_escaped = false;
        for (at, letter) in rest.char_indices().skip(1) {
            match letter {
                _ if is_escaped => is_escaped = false,
                '\\' => is_escaped = true,
                _ if letter == first => return (Kind::Text, at + letter.len_utf8()),
                _ => {}
            }
        }
    }
    (Kind::Sign, first.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(before: &str, mine: &str, theirs: &str) -> Option<Values> {
        let [before, mine, theirs] =
            [before, mine, theirs].map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>());
        Values::read(&before, &mine, &theirs)
    }

    fn table(values: &Values) -> Vec<[&str; 4]> {
        values
            .list
            .iter()
            .map(|value| [&*value.name, &*value.before, &*value.mine, &*value.theirs])
            .collect()
    }

    #[test]
    fn a_value_that_one_side_changed_is_taken_from_it() {
        let values = read(
            "behaviour Gate(depth: f32 = 2.7, time: duration = 2s) {",
            "behaviour Gate(depth: f32 = 2.7, time: duration = 3s) {",
            "behaviour Gate(depth: f32 = 3.2, time: duration = 2s) {",
        );
        let values = values.expect("only values differ");
        assert_eq!(values.given_to.as_deref(), Some("Gate"));
        assert_eq!(
            table(&values),
            [["depth", "2.7", "2.7", "3.2"], ["time", "2s", "3s", "2s"]]
        );
        assert_eq!(
            values.merged.as_deref(),
            Some(&["behaviour Gate(depth: f32 = 3.2, time: duration = 3s) {".to_owned()][..])
        );
        assert!(
            values.list[0].is_changed_by(MergeSide::Theirs)
                && !values.list[0].is_changed_by(MergeSide::Mine)
        );
    }

    #[test]
    fn a_value_that_both_changed_is_for_somebody_to_decide() {
        let values = read(
            "        weather.change(clouds: 0.7, wind: 0.5, time: 6s);",
            "        weather.change(clouds: 0.9, wind: 0.8, time: 6s);",
            "        weather.change(clouds: 0.4, wind: 0.5, time: 10s);",
        );
        let values = values.expect("only values differ");
        assert_eq!(values.given_to.as_deref(), Some("weather.change"));
        let wanted = [
            ["clouds", "0.7", "0.9", "0.4"],
            ["wind", "0.5", "0.8", "0.5"],
            ["time", "6s", "6s", "10s"],
        ];
        assert_eq!(table(&values), wanted);
        assert_eq!(values.merged, None);

        // The same new value on both sides is no dispute.
        let values = read("let a = 1;", "let a = 2;", "let a = 2;").expect("only a value differs");
        assert_eq!(
            values.merged.as_deref(),
            Some(&["let a = 2;".to_owned()][..])
        );
        assert_eq!(
            (values.given_to, table_of_one("let a = 1;", "let a = 2;")),
            (None, ["a", "1", "2", "2"].map(str::to_owned))
        );
    }

    fn table_of_one(before: &str, after: &str) -> [String; 4] {
        let values = read(before, after, after).expect("only a value differs");
        table(&values)[0].map(str::to_owned)
    }

    #[test]
    fn a_part_of_a_value_belongs_to_its_name() {
        // Both moved the same thing, one along x and one along z. That is one place and not two.
        let values = read(
            "at: vec3(1, 2, 3),",
            "at: vec3(5, 2, 3),",
            "at: vec3(1, 2, 9),",
        )
        .expect("only a value differs");
        assert_eq!(
            table(&values),
            [["at", "vec3(1, 2, 3)", "vec3(5, 2, 3)", "vec3(1, 2, 9)"]]
        );
        assert_eq!(values.merged, None);

        // A changed type is a change of the value that has it.
        assert_eq!(
            table_of_one("f(speed: f32 = 2)", "f(speed: f64 = 2)"),
            ["speed", "f32 = 2", "f64 = 2", "f64 = 2"]
        );
        assert_eq!(
            table_of_one("  \"port\": 80,", "  \"port\": 8080,"),
            ["port", "80", "8080", "8080"]
        );
        assert_eq!(
            table_of_one("name = 'it\\'s'", "name = 'mine'"),
            ["name", "'it\\'s'", "'mine'", "'mine'"]
        );
    }

    #[test]
    fn values_in_lines_below_each_other_are_told_apart() {
        let before = "light(\n    power: 4,\n    time: 6s,\n);\nfade(\n    time: 6s,\n);";
        let mine = before.replacen("6s", "7s", 1);
        let theirs = "light(\n    power: 4,\n    time: 6s,\n);\nfade(\n    time: 9s,\n);";
        // Spaces count, although the table draws them together.
        let values = read("a = 'x y'", "a = 'x  y'", "a = 'z'").expect("only a value differs");
        assert_eq!(values.merged, None);
        let values = read(before, &mine, theirs).expect("only values differ");
        // Two of the same name are two values.
        assert_eq!(
            table(&values),
            [["time", "6s", "7s", "6s"], ["time", "6s", "6s", "9s"]]
        );
        assert_eq!(
            values.merged.expect("one each").join("\n"),
            theirs.replacen("6s", "7s", 1)
        );
    }

    #[test]
    fn more_than_values_is_left_as_text() {
        for (before, mine, theirs) in [
            // A word that has no name.
            ("// closes slowly", "// opens slowly", "// closes fast"),
            ("if a == 1 {", "if a == 2 {", "if b == 1 {"),
            ("go(1, 2)", "go(3, 2)", "go(1, 4)"),
            // Another shape.
            ("a = 1", "a = 1 + 2", "a = 3"),
            ("a = 1", "a = -1", "a = 2"),
            ("f(x ? 1 : 2)", "f(x ? 1 : 3)", "f(x ? 1 : 2)"),
            ("a = 1", "a = 1\nb = 2", "a = 3"),
            ("  a = 1", "a = 1", "  a = 2"),
            ("a + b = 1", "a - b = 1", "a + b = 2"),
            ("", "a = 1", "a = 2"),
        ] {
            assert_eq!(read(before, mine, theirs), None, "{before:?}");
        }
    }

    #[test]
    fn everything_is_read_without_losing_a_letter() {
        for line in [
            "  a.b(\"x \\\" y\", 'c, 1.5e3 .. 2.x) // é\u{1f389} `",
            "1..5",
            "3.",
            "\"open",
            "",
        ] {
            let lines = [line.to_owned()];
            assert_eq!(
                split(&lines)
                    .iter()
                    .map(|token| token.text)
                    .collect::<String>(),
                line
            );
        }
        let texts = |line: &str| {
            split(&[line.to_owned()])
                .iter()
                .map(|token| token.text.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts("2.7,800ms"), ["2.7", ",", "800ms"]);
        assert_eq!(texts("1..5"), ["1", ".", ".", "5"]);
    }
}
