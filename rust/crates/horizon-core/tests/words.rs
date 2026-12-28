//! No text for a person has a word of the list in `old_words.txt`. Hex and HIDL have the same test with the same list.
use std::path::{Path, PathBuf};

/// What no user reads: the names of passes and resources of the card, the switches for measuring, the tools of agents, a catalog of the commands of
/// other programs in their words, and a key of the cache.
const NOT_SHOWN: [&str; 7] = [
    "crates/horizon-agent/",
    "crates/horizon-graphics/src/effects/",
    "crates/horizon-lighting/",
    "crates/horizon-render3d/",
    "crates/horizon-terminal/src/intellisense/catalog.rs",
    "src/assets3d/cache.rs",
    "src/bin/horizon_player/driver.rs",
];

/// The texts of a Rust source with their lines, without those of comments, of tests, and of what only stops the program.
fn texts(source: &str) -> Vec<(usize, String)> {
    let (sign, mut at) = (source.as_bytes(), 0);
    let (mut found, mut since) = (Vec::new(), 0);
    // Whether the statement is one that stops the program.
    let mut stops = false;
    // The line of the last text, and how far lines are counted.
    let (mut line, mut counted) = (1, 0);
    // Where a string begins that isn't one with a prefix, and where it ends.
    let end_of = |from: usize| -> usize {
        let mut at = from + 1;
        while at < sign.len() && sign[at] != b'"' {
            at += 1 + usize::from(sign[at] == b'\\');
        }
        at
    };
    let raw_end = |from: usize| -> Option<(usize, usize)> {
        let hashes = sign[from + 1..].iter().take_while(|sign| **sign == b'#').count();
        let begins = from + 1 + hashes;
        let is_raw = sign.get(begins) == Some(&b'"') && (from == 0 || !(sign[from - 1].is_ascii_alphanumeric() || sign[from - 1] == b'_'));
        is_raw.then(|| {
            (
                begins,
                source[begins + 1..]
                    .find(&format!("\"{}", "#".repeat(hashes)))
                    .map_or(source.len(), |end| begins + 1 + end),
            )
        })
    };
    // How deep the code of a test is that is left out, once its item has begun.
    let mut test: Option<usize> = None;
    while at < sign.len() {
        let rest = &source.as_bytes()[at..];
        if rest.starts_with(b"//") {
            at += rest.iter().position(|sign| *sign == b'\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with(b"/*") {
            at += source[at..].find("*/").map_or(rest.len(), |end| end + 2);
            continue;
        }
        if test.is_none() && (rest.starts_with(b"#[cfg(test)]") || rest.starts_with(b"#[test]")) {
            (test, at) = (Some(0), at + 7);
            continue;
        }
        let text = match sign[at] {
            b'"' => Some((at, end_of(at))),
            b'r' => raw_end(at),
            _ => None,
        };
        if let Some((begins, ends)) = text {
            let before = &source[since..begins];
            stops |= ["expect(", "panic!(", "assert", "unreachable!("]
                .iter()
                .any(|word| before.contains(word));
            if test.is_none() && !stops && sign.get(ends) == Some(&b'"') {
                line += source[counted..begins].matches('\n').count();
                counted = begins;
                found.push((line, source[begins + 1..ends].to_owned()));
            }
            (at, since) = (ends + 1, (ends + 1).min(sign.len()));
            continue;
        }
        match sign[at] {
            // A character, but not a lifetime.
            b'\'' if rest.get(1) == Some(&b'\\') => at += 3 + source[at + 3..].find('\'').unwrap_or(0),
            b'\'' if source[at + 1..].chars().nth(1) == Some('\'') => at += 1 + source[at + 1..].chars().next().map_or(0, char::len_utf8),
            b'{' => (since, stops, test) = (at, false, test.map(|deep| deep + 1)),
            b'}' => (since, stops, test) = (at, false, test.and_then(|deep| (deep > 1).then(|| deep - 1))),
            b';' => (since, stops, test) = (at, false, test.filter(|deep| *deep > 0)),
            _ => {}
        }
        at += 1;
    }
    found
}

/// The words of the list that a text has, each only as a whole word. The names of values between braces don't count.
fn old_words<'a>(text: &str, words: &[&'a str]) -> Vec<&'a str> {
    let said: String = text
        .split('{')
        .enumerate()
        .map(|(index, part)| {
            if index == 0 {
                part
            } else {
                part.split_once('}').map_or(part, |(_, rest)| rest)
            }
        })
        .collect();
    let lower = said.replace(['\n', '\\'], " ").to_lowercase();
    let is_word = |sign: Option<char>| sign.is_some_and(char::is_alphanumeric);
    let has = |word: &str| {
        lower
            .match_indices(word)
            .any(|(at, _)| !is_word(lower[..at].chars().next_back()) && !is_word(lower[at + word.len()..].chars().next()))
    };
    words.iter().copied().filter(|word| has(word)).collect()
}

/// Every source outside of the folders with tests.
fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if path.is_dir() {
            if !["tests", "benches", "target"].contains(&name.as_str()) {
                sources(&path, found);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            found.push(path);
        }
    }
}

#[test]
fn no_text_has_an_old_word() {
    let words: Vec<_> = include_str!("old_words.txt")
        .lines()
        .filter(|word| !word.is_empty() && !word.starts_with('#'))
        .collect();
    let mut files = Vec::new();
    let root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for folder in ["src", "crates"] {
        sources(&root.join(folder), &mut files);
    }
    let (mut looked_at, mut wrong) = (0, Vec::new());
    for file in files {
        let place = file.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        if NOT_SHOWN.iter().any(|not| place.starts_with(not)) {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        for (line, text) in texts(&source).into_iter().filter(|(_, text)| text.contains(' ')) {
            looked_at += 1;
            let old = old_words(&text, &words);
            if !old.is_empty() {
                wrong.push(format!("{place}:{line}: {}: {text}", old.join(", ")));
            }
        }
    }
    assert!(looked_at > 1000, "only {looked_at} texts were found");
    assert!(
        wrong.is_empty(),
        "say it in the usual technical words, see old_words.txt:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_texts_of_a_source_are_found() {
    let source = r###"
/// "a comment" and it's one
fn one<'a>(x: &'a str) -> char { let y = '"'; let z = '\''; say("Whatever \"it\" is"); y }
fn two() { say(r#"raw "one""#); x.expect("nobody"); say("the {mistake} here"); }
#[cfg(test)]
mod tests { fn three() { say("nobody"); } }
fn four() { say("Can't find it"); }
"###;
    let found: Vec<_> = texts(source);
    let texts = ["Whatever \\\"it\\\" is", "raw \"one\"", "the {mistake} here", "Can't find it"];
    assert_eq!(found, [3, 4, 4, 7].into_iter().zip(texts.map(str::to_owned)).collect::<Vec<_>>());
    let words = ["whatever", "mistake", "one"];
    assert_eq!(
        found.iter().map(|(_, text)| old_words(text, &words)).collect::<Vec<_>>(),
        [vec!["whatever"], vec!["one"], vec![], vec![]]
    );
}
