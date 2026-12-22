//! How well what was typed goes with a name, and which of the name's letters it is. The matching is
//! `nucleo-matcher`'s, which finds the best place for the letters rather than the first.
use std::cell::RefCell;

use nucleo_matcher::{Config, Matcher, Utf32Str, chars};

/// More than any difference in how the letters lie, so a name that begins as typed comes first.
const BEGINS: i64 = 400;
const EXACT: i64 = 200;
const SAME_CASE: i64 = 60;

struct Tools {
    matcher: Matcher,
    name: Vec<char>,
    typed: Vec<char>,
    found: Vec<u32>,
}

thread_local! {
    static TOOLS: RefCell<Tools> = RefCell::new(Tools {
        matcher: {
            let mut config = Config::DEFAULT;
            config.prefer_prefix = true;
            Matcher::new(config)
        },
        name: Vec::new(),
        typed: Vec::new(),
        found: Vec::new(),
    });
}

/// As the matcher wants what was typed: small letters without their accents, which then stand for either.
fn folded(typed: &str) -> String {
    typed
        .chars()
        .flat_map(char::to_lowercase)
        .map(chars::normalize)
        .collect()
}

/// How well `typed` goes with `name`, more is better, `None` when its letters aren't in it in this order. The
/// case of the letters doesn't matter for that, but the same case is better.
#[must_use]
pub fn fuzzy_score(name: &str, typed: &str) -> Option<i64> {
    if typed.is_empty() {
        return Some(0);
    }
    let folded = folded(typed);
    let score = TOOLS.with_borrow_mut(|tools| {
        let name = Utf32Str::new(name, &mut tools.name);
        tools
            .matcher
            .fuzzy_match(name, Utf32Str::new(&folded, &mut tools.typed))
    })?;
    let mut score = i64::from(score);
    if name.starts_with(typed) {
        score += BEGINS + SAME_CASE;
    } else {
        let mut letters = name
            .chars()
            .flat_map(char::to_lowercase)
            .map(chars::normalize);
        if folded.chars().all(|letter| letters.next() == Some(letter)) {
            score += BEGINS;
        }
    }
    if name.chars().count() == typed.chars().count() {
        score += EXACT;
    }
    Some(score)
}

/// The letters of `name` that `typed` stands for, as runs of bytes. Empty when it doesn't go with it.
#[must_use]
pub fn fuzzy_runs(name: &str, typed: &str) -> Vec<(usize, usize)> {
    if typed.is_empty() {
        return Vec::new();
    }
    let folded = folded(typed);
    TOOLS.with_borrow_mut(|tools| {
        tools.found.clear();
        let letters = Utf32Str::new(name, &mut tools.name);
        // The matcher counts what a reader sees as one letter, which is a character in every name of a program.
        if letters.len() != name.chars().count() {
            return Vec::new();
        }
        let typed = Utf32Str::new(&folded, &mut tools.typed);
        if tools
            .matcher
            .fuzzy_indices(letters, typed, &mut tools.found)
            .is_none()
        {
            return Vec::new();
        }
        tools.found.sort_unstable();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut found = tools.found.iter().copied().peekable();
        for (index, (at, letter)) in name.char_indices().enumerate() {
            if found.next_if_eq(&(index as u32)).is_none() {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.1 == at => run.1 += letter.len_utf8(),
                _ => runs.push((at, at + letter.len_utf8())),
            }
        }
        runs
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(names: &[&'a str], typed: &str) -> Vec<&'a str> {
        let mut names: Vec<_> = names
            .iter()
            .filter_map(|name| Some((fuzzy_score(name, typed)?, *name)))
            .collect();
        names.sort_by_key(|(score, _)| -score);
        names.into_iter().map(|(_, name)| name).collect()
    }

    #[test]
    fn a_name_that_begins_as_typed_comes_first() {
        assert_eq!(
            best(&["max_health", "health", "heal"], "heal"),
            ["heal", "health", "max_health"]
        );
        assert_eq!(
            best(&["the_ear", "Hear", "hear"], "hear"),
            ["hear", "Hear", "the_ear"]
        );
    }

    #[test]
    fn the_beginnings_of_words_count_more_than_letters_inside() {
        assert_eq!(
            best(&["jumble_affair", "jump_buffer_frames"], "jbf")[0],
            "jump_buffer_frames"
        );
        assert_eq!(best(&["getProperties", "gapInPage"], "gip")[0], "gapInPage");
        assert!(best(&["speed"], "sx").is_empty());
    }

    #[test]
    fn runs_are_the_letters_that_were_typed() {
        assert_eq!(
            fuzzy_runs("jump_buffer_frames", "jbf"),
            [(0, 1), (5, 6), (12, 13)]
        );
        assert_eq!(fuzzy_runs("größe", "öße"), [(2, 7)]);
        assert!(fuzzy_runs("speed", "x").is_empty());
    }
}
