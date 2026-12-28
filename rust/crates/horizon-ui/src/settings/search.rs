//! The search over a settings page: what a typed query means, which settings it leaves and in which order
//! (`SettingsPage.Search` and `SettingsPage.Rank`).
use super::model::{UiSetting, part_of};

/// The word in a search that leaves only the settings that aren't what they come as.
pub const MODIFIED: &str = "@modified";
/// The word in a search that leaves only the settings people change the most, in their order.
pub const COMMON: &str = "@common";
/// What a word starts with to leave only the setting of the key after it (`@id:wrap_code`).
pub const ID: &str = "@id:";
/// What a word starts with to leave only the sections whose name has the word after it (`@section:git`).
pub const SECTION: &str = "@section:";

// Where a word was found in a row, best first. A word in its name's start, at the start of a word of its name, or
// anywhere in it, then its key, its keywords, one of its choices, its sentence or the line of a choice, its section
const TITLE_START: i32 = 70;
const TITLE_WORD: i32 = 60;
const IN_TITLE: i32 = 55;
const IN_KEY: i32 = 40;
const IN_KEYWORDS: i32 = 30;
const IN_CHOICE: i32 = 20;
const IN_HELP: i32 = 10;
const IN_SECTION: i32 = 5;
// The same found only once the word and the name, key or keywords are run together (tabsize in Tab size)
const SQUASHED_TITLE: i32 = 50;
const SQUASHED_KEY: i32 = 35;
const SQUASHED_KEYWORDS: i32 = 25;
/// What a row of the part the page is for has over the rest.
const HOME: i32 = 10;

/// What a typed search means.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub words: Vec<String>,
    pub only_modified: bool,
    pub only_common: bool,
    pub ids: Vec<String>,
    pub sections: Vec<String>,
    /// Whether anything but spaces is typed.
    pub searching: bool,
}

impl Query {
    /// What's typed split into its words, whether `@modified` and `@common` are among them, the keys of any `@id:` in
    /// it and the words of any `@section:`, those taken out of the words.
    pub fn parse(typed: &str) -> Self {
        let mut query = Self {
            searching: !typed.trim().is_empty(),
            ..Self::default()
        };
        for word in typed.split(' ').filter(|w| !w.is_empty()) {
            let lower = word.to_lowercase();
            if lower == MODIFIED {
                query.only_modified = true;
            } else if lower == COMMON {
                query.only_common = true;
            } else if lower.starts_with(ID) {
                // @id: with nothing after it yet narrows nothing
                if word.len() > ID.len() {
                    query.ids.push(word[ID.len()..].to_owned());
                }
            } else if lower.starts_with(SECTION) {
                if word.len() > SECTION.len() {
                    query.sections.push(word[SECTION.len()..].to_owned());
                }
            } else {
                query.words.push(undotted(word));
            }
        }
        query
    }

    /// Whether a section is one the query asks for.
    pub fn in_section(&self, group: &str) -> bool {
        self.sections.is_empty() || self.sections.iter().any(|word| contains_ci(group, word))
    }

    /// Whether a setting is left by the query, `modified` being whether it differs from its default and `common`
    /// whether it is among the commonly used ones.
    pub fn leaves(&self, setting: &UiSetting, modified: bool, common: bool) -> bool {
        if self.only_modified && !modified || self.only_common && !common {
            return false;
        }
        if !self.ids.is_empty()
            && !self
                .ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&setting.key))
        {
            return false;
        }
        if !self.in_section(&setting.group) {
            return false;
        }
        let squashed = if self.words.len() > 1 {
            compact(&self.words.concat())
        } else {
            String::new()
        };
        self.words.iter().all(|word| matches(setting, word))
            || (!squashed.is_empty() && squashed_matches(setting, &squashed))
    }
}

/// A word that's one of VS Code's ids (`editor.tabSize`, `files.associations`) as the name after its last dot, the
/// part the rows here go by. Anything else as it is, `*.orig` and `1.5` among them, the dot has to have letters
/// either side.
pub fn undotted(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    match chars.iter().rposition(|c| *c == '.') {
        Some(dot)
            if dot > 0
                && dot < chars.len() - 1
                && chars[dot - 1].is_alphabetic()
                && chars[dot + 1].is_alphabetic() =>
        {
            chars[dot + 1..].iter().collect()
        }
        _ => word.to_owned(),
    }
}

/// A text in lower case with everything but its letters and digits taken out, "Tab size" and tab_size both tabsize.
pub fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn contains_ci(text: &str, word: &str) -> bool {
    text.to_lowercase().contains(&word.to_lowercase())
}

fn squashed_matches(setting: &UiSetting, squashed: &str) -> bool {
    compact(&setting.title).contains(squashed)
        || compact(&setting.key).contains(squashed)
        || compact(&setting.keywords).contains(squashed)
}

fn choice_matches(setting: &UiSetting, word: &str) -> bool {
    setting.choices.iter().enumerate().any(|(at, choice)| {
        contains_ci(choice, word)
            || contains_ci(&setting.label_at(Some(at), choice), word)
            || contains_ci(setting.help_at(Some(at)), word)
    })
}

/// Whether a word is in a setting's name, key, sentence, section or one of its choices, as it's written or as the
/// dropdown says it, or in the line that says what one of them does. Its keywords count as well, and a word run
/// together finds a name or key with spaces or underscores in it.
pub fn matches(setting: &UiSetting, word: &str) -> bool {
    if contains_ci(&setting.title, word)
        || contains_ci(&setting.key, word)
        || contains_ci(&setting.help, word)
        || contains_ci(&setting.group, word)
        || contains_ci(&setting.keywords, word)
        || choice_matches(setting, word)
    {
        return true;
    }
    // Only a word with a letter or a digit in it, a lone dash would be nothing and found everything
    let compact = compact(word);
    !compact.is_empty() && squashed_matches(setting, &compact)
}

// The choice a word is in, as it's written or as its dropdown says it
fn choice_label_of(setting: &UiSetting, word: &str) -> Option<String> {
    setting.choices.iter().enumerate().find_map(|(at, choice)| {
        let label = setting.label_at(Some(at), choice);
        (contains_ci(&label, word) || contains_ci(choice, word)).then_some(label)
    })
}

/// How well a word typed in the search goes with a setting, 0 for not at all. Its name's start is best, then a word
/// of its name, anywhere in its name, its key, its keywords, one of its choices, its sentence and its section last.
pub fn score_word(setting: &UiSetting, word: &str) -> i32 {
    let title = setting.title.to_lowercase();
    let needle = word.to_lowercase();
    if title.starts_with(&needle) {
        return TITLE_START;
    }
    if let Some(at) = title.find(&needle)
        && at > 0
    {
        let before = title[..at].chars().next_back().unwrap_or(' ');
        return if before.is_alphanumeric() {
            IN_TITLE
        } else {
            TITLE_WORD
        };
    }
    // Run together it still counts, tabsize in Tab size and tab_size
    let compact_word = compact(word);
    let squashed = !compact_word.is_empty();
    if squashed && compact(&setting.title).contains(&compact_word) {
        return SQUASHED_TITLE;
    }
    if contains_ci(&setting.key, word) {
        return IN_KEY;
    }
    if squashed && compact(&setting.key).contains(&compact_word) {
        return SQUASHED_KEY;
    }
    if contains_ci(&setting.keywords, word) {
        return IN_KEYWORDS;
    }
    if squashed && compact(&setting.keywords).contains(&compact_word) {
        return SQUASHED_KEYWORDS;
    }
    if choice_label_of(setting, word).is_some() {
        return IN_CHOICE;
    }
    if contains_ci(&setting.help, word) || choice_matches(setting, word) {
        return IN_HELP;
    }
    if contains_ci(&setting.group, word) {
        IN_SECTION
    } else {
        0
    }
}

/// Where every word typed is at least: 2 in what the setting is called, 1 in another word for it or one of its choices, and 0
/// in what explains it.
fn tier(setting: &UiSetting, words: &[String]) -> i32 {
    let whole = compact(&words.concat());
    if !whole.is_empty() && compact(&setting.title).contains(&whole) {
        return 2;
    }
    let of = |word: &String| match score_word(setting, word) {
        SQUASHED_TITLE.. => 2,
        IN_CHOICE.. => 1,
        _ => 0,
    };
    words.iter().map(of).min().unwrap_or(0)
}

/// A row's rank on a page by where the words are, a row of the part it's for before the rest.
pub fn row_rank(setting: &UiSetting, words: &[String], home: Option<&str>, general: &str) -> i32 {
    let is_home = home.is_some_and(|home| part_of(&setting.group, general) == home);
    tier(setting, words) + if is_home { HOME } else { 0 }
}

// The keyword a word is in, the one it runs together when it's none of them alone, the word itself when it spans a few
fn keyword_of(setting: &UiSetting, word: &str) -> String {
    let compact_word = compact(word);
    setting
        .keywords
        .split(' ')
        .filter(|k| !k.is_empty())
        .find(|keyword| {
            contains_ci(keyword, word)
                || (!compact_word.is_empty() && compact(keyword).contains(&compact_word))
        })
        .map_or_else(|| word.to_owned(), str::to_owned)
}

/// What a row was found by when no word typed is in its name, key or sentence, the keyword or the choice it was
/// (wordwrap for Wrap code), each once. `None` when every word is somewhere the row shows.
pub fn found_by(setting: &UiSetting, words: &[String]) -> Option<String> {
    let mut found: Vec<String> = Vec::new();
    for word in words {
        let by = match score_word(setting, word) {
            IN_KEYWORDS | SQUASHED_KEYWORDS => Some(keyword_of(setting, word)),
            IN_CHOICE => choice_label_of(setting, word),
            _ => None,
        };
        if let Some(by) = by
            && !found.iter().any(|f| f.eq_ignore_ascii_case(&by))
        {
            found.push(by);
        }
    }
    (!found.is_empty()).then(|| found.join(", "))
}

/// One setting the search leaves, with its rank.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    /// The index into the settings it was given.
    pub index: usize,
    pub rank: i32,
}

/// The sections in the order of the column down the left, those with a setting that is called so before those that only explain
/// something with the word, and the same for the rows inside each. `rows` is every setting that is showing with its section and
/// its rank, in the order they were made in; `sections` is the sections in that order.
pub fn rank(
    sections: &[String],
    rows: &[(usize, &str, i32)],
    searching_words: bool,
) -> (Vec<String>, Vec<Ranked>) {
    let mut order: Vec<(usize, &String)> = sections.iter().enumerate().collect();
    let best = |group: &str| {
        rows.iter()
            .filter(|(_, g, _)| *g == group)
            .map(|(_, _, s)| *s)
            .max()
            .unwrap_or(-1)
    };
    if searching_words {
        order.sort_by(|a, b| best(b.1).cmp(&best(a.1)).then(a.0.cmp(&b.0)));
    }
    let mut ranked_rows = Vec::with_capacity(rows.len());
    for (_, group) in &order {
        let mut inside: Vec<(usize, &(usize, &str, i32))> = rows
            .iter()
            .enumerate()
            .filter(|(_, (_, g, _))| g == group)
            .collect();
        if searching_words {
            inside.sort_by(|a, b| b.1.2.cmp(&a.1.2).then(a.0.cmp(&b.0)));
        }
        ranked_rows.extend(inside.into_iter().map(|(_, (index, _, rank))| Ranked {
            index: *index,
            rank: *rank,
        }));
    }
    (
        order.into_iter().map(|(_, g)| g.clone()).collect(),
        ranked_rows,
    )
}

/// Where each of the words typed is in a text, as byte ranges to light up in the accent colour, overlapping ones
/// merged. Case is ignored.
pub fn highlight_ranges(text: &str, words: &[String]) -> Vec<std::ops::Range<usize>> {
    let lower: String = text.to_lowercase();
    // Only when lowercasing kept every byte in place can the ranges be used on the text
    if lower.len() != text.len() {
        return Vec::new();
    }
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for word in words.iter().filter(|w| !w.is_empty()) {
        let needle = word.to_lowercase();
        let mut from = 0;
        while let Some(at) = lower[from..].find(&needle) {
            let start = from + at;
            let end = start + needle.len();
            if text.is_char_boundary(start) && text.is_char_boundary(end) {
                ranges.push(start..end);
            }
            from = end.max(start + 1);
            if from >= lower.len() {
                break;
            }
        }
    }
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}
