//! Documentation that is looked up by a name: chapters in Markdown, whose headings and tables say what each thing is.

use crate::answer::{Lines, short};

/// The most characters of one entry. A chapter that is longer shows its beginning and what else is in it.
const MOST_ENTRY: usize = 6_000;
/// How many entries of the same name are written out, such as `me` of a game in 2D and in 3D.
const MOST_ENTRIES: usize = 4;
/// How many places are told that have only some of the words.
const FEW: usize = 5;
/// The most characters of the section that a search adds to the places it found.
const MOST_BESIDE: usize = 3_000;
/// As that, where no place has all of the words, so that the section may be about something else.
const MOST_NEAREST: usize = 1_000;
/// The most characters of a place that was found.
const MOST_PLACE: usize = 220;
/// A shorter word only counts where it stands alone. `int` is in `point`, `print` and `into`.
const SHORT_WORD: usize = 3;

/// A heading and what stands below it, up to the next one.
#[derive(Debug)]
struct Section {
    /// The chapter and the headings above it.
    above: Vec<String>,
    level: usize,
    title: String,
    /// The lines below it, without the sections in it.
    text: Vec<String>,
}

/// A line of a table that says what one thing is.
#[derive(Debug)]
struct Row {
    section: usize,
    /// The names in its first cell, `cutscene.play` as well as `play`.
    names: Vec<String>,
    line: usize,
}

/// Several chapters, read once.
#[derive(Debug, Default)]
pub struct Docs {
    sections: Vec<Section>,
    rows: Vec<Row>,
}

/// A name without what surrounds it in a text, in small letters: `` `Play(task: Task)` `` is `play`.
fn plain(name: &str) -> String {
    let name = name.trim().trim_matches('`').trim_start_matches('@');
    let end = name.find(['(', ' ', ':', '<', '?']).filter(|end| *end > 0).unwrap_or(name.len());
    name[..end].to_lowercase()
}

/// What stands between backticks.
fn quoted(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

/// The cells of a line of a table, whose `\|` is no border.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim().trim_start_matches('|').replace("\\|", "\u{1}");
    let line = line.trim_end().strip_suffix('|').unwrap_or(&line).to_owned();
    line.split('|').map(|cell| cell.trim().replace('\u{1}', "|")).collect()
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.starts_with('|') && line.contains("--") && line.chars().all(|letter| "|-: ".contains(letter))
}

/// A word without its ending, so that `division` finds `divide` and `rounding` finds `rounds`.
fn stem(word: &str) -> &str {
    let without = |ending: &&str| word.strip_suffix(*ending).filter(|rest| rest.chars().count() > SHORT_WORD);
    ["ations", "ation", "sions", "sion", "ings", "ing", "ions", "ion", "ed", "es", "s", "e"].iter().find_map(without).unwrap_or(word)
}

/// Whether a text has a word, which is written in small letters. A short one has to stand there by itself or as a part of a name,
/// as `map` does in `TileMap`.
fn has_word(text: &str, word: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if word.chars().count() > SHORT_WORD || !word.chars().all(char::is_alphanumeric) {
        return lower.contains(stem(word));
    }
    let begins = |at: usize| match (text[..at].chars().next_back(), text[at..].chars().next()) {
        (Some(before), Some(first)) => {
            let is_part = before.is_lowercase() && first.is_uppercase() || before.is_ascii_digit() != first.is_ascii_digit();
            !before.is_alphanumeric() || !first.is_alphanumeric() || is_part
        }
        _ => true,
    };
    lower.match_indices(word).any(|(at, _)| {
        let end = at + word.len();
        let end = if lower[end..].starts_with('s') { [end, end + 1] } else { [end; 2] };
        begins(at) && end.into_iter().any(begins)
    })
}

/// The paragraphs of a section, each on one line, and each line of a table or a piece of code by itself.
fn paragraphs(text: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let (mut in_code, mut goes_on) = (false, false);
    for line in text {
        let line = line.trim();
        if line.starts_with("```") {
            (in_code, goes_on) = (!in_code, false);
            continue;
        }
        let is_alone = in_code || line.starts_with('|');
        if line.is_empty() || is_rule(line) {
            goes_on = false;
        } else if let Some(last) = all.last_mut().filter(|_| goes_on && !is_alone && !line.starts_with("- ")) {
            last.push(' ');
            last.push_str(line);
        } else {
            all.push(line.to_owned());
            goes_on = !is_alone;
        }
    }
    all
}

/// Where the sentences of a paragraph begin.
fn sentences(text: &str) -> impl Iterator<Item = usize> {
    std::iter::once(0).chain(text.match_indices(". ").map(|(at, _)| at + 2))
}

/// How far two names are apart, by letters that are added, left out or changed.
#[must_use]
pub fn apart(one: &str, other: &str) -> usize {
    let other: Vec<char> = other.chars().collect();
    let mut row: Vec<usize> = (0..=other.len()).collect();
    for (at, letter) in one.chars().enumerate() {
        let mut corner = row[0];
        row[0] = at + 1;
        for (to, wanted) in other.iter().enumerate() {
            let changed = corner + usize::from(letter != *wanted);
            corner = row[to + 1];
            row[to + 1] = changed.min(corner + 1).min(row[to] + 1);
        }
    }
    row[other.len()]
}

impl Docs {
    /// Reads chapters, each with its name.
    #[must_use]
    pub fn read(chapters: &[(&str, &str)]) -> Self {
        let mut docs = Self::default();
        for (chapter, text) in chapters {
            docs.read_chapter(chapter, text);
        }
        docs.find_rows();
        docs
    }

    fn read_chapter(&mut self, chapter: &str, text: &str) {
        let mut above: Vec<(usize, String)> = vec![(0, chapter.to_owned())];
        let mut in_code = false;
        self.sections.push(Section { above: Vec::new(), level: 0, title: chapter.to_owned(), text: Vec::new() });
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
            }
            let level = line.bytes().take_while(|letter| *letter == b'#').count();
            if !in_code && (1..=6).contains(&level) && line[level..].starts_with(' ') {
                let title = line[level..].trim().to_owned();
                above.retain(|(other, _)| *other < level);
                let titles = above.iter().map(|(_, title)| title.clone()).collect();
                above.push((level, title.clone()));
                self.sections.push(Section { above: titles, level, title, text: Vec::new() });
            } else if let Some(section) = self.sections.last_mut() {
                section.text.push(line.to_owned());
            }
        }
    }

    fn find_rows(&mut self) {
        for (at, section) in self.sections.iter().enumerate() {
            let owner = plain(section.title.trim_matches('`'));
            for (line, text) in section.text.iter().enumerate() {
                if !text.trim_start().starts_with('|') || is_rule(text) || section.text.get(line + 1).is_some_and(|next| is_rule(next)) {
                    continue;
                }
                let Some(first) = cells(text).into_iter().next() else { continue };
                let mut names: Vec<String> = quoted(&first).map(plain).collect();
                // The error codes stand there without backticks.
                if names.is_empty() && !first.is_empty() && !first.contains(' ') {
                    names.push(plain(&first));
                }
                let owned: Vec<String> = names.iter().map(|name| format!("{owner}.{name}")).collect();
                let last: Vec<String> = names.iter().filter_map(|name| Some(name.rsplit_once('.')?.1.to_owned())).collect();
                names.extend(owned);
                names.extend(last);
                if !names.is_empty() {
                    self.rows.push(Row { section: at, names, line });
                }
            }
        }
    }

    /// The headings above a section and its own.
    fn way(&self, at: usize) -> String {
        let section = &self.sections[at];
        section.above.iter().chain([&section.title]).map(|title| title.replace('`', "")).collect::<Vec<_>>().join(" > ")
    }

    /// A section with those in it, or the beginning and the names of the rest.
    fn whole(&self, at: usize) -> String {
        let level = self.sections[at].level;
        let mut out = format!("{}\n{}", self.way(at), self.sections[at].text.join("\n").trim());
        let inner = self.sections.iter().skip(at + 1).take_while(|section| section.level > level);
        let mut left = Vec::new();
        for section in inner {
            let text = section.text.join("\n");
            if left.is_empty() && out.len() + text.len() < MOST_ENTRY {
                out.push_str(&format!("\n\n{} {}\n{}", "#".repeat(section.level), section.title, text.trim()));
            } else {
                left.push(section.title.replace('`', ""));
            }
        }
        if !left.is_empty() {
            out.push_str(&format!("\n\nAlso in it, by their names: {}", left.join(", ")));
        }
        out
    }

    /// One line of a table, with the headline of the table and where it stands.
    fn line(&self, row: &Row) -> String {
        let section = &self.sections[row.section];
        let rule = section.text[..row.line].iter().rposition(|line| is_rule(line));
        let head = rule.and_then(|rule| section.text.get(rule.checked_sub(1)?)).map(|head| cells(head)).unwrap_or_default();
        let mut out = format!("{}\n", self.way(row.section));
        for (at, cell) in cells(&section.text[row.line]).iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            match head.get(at).filter(|title| at > 0 && !title.is_empty()) {
                Some(title) => out.push_str(&format!("{title}: {cell}\n")),
                None => out.push_str(&format!("{cell}\n")),
            }
        }
        out.trim_end().to_owned()
    }

    /// What is written about a name: a section of that name, or a line of a table.
    pub fn find(&self, name: &str) -> Result<String, String> {
        let wanted = plain(name);
        if wanted.is_empty() {
            return Ok(self.contents());
        }
        let titled = |section: &Section| {
            let is_name = section.title.starts_with('`') && plain(&section.title) == wanted;
            is_name || section.title.replace('`', "").eq_ignore_ascii_case(name.trim())
        };
        let mut found: Vec<String> =
            (0..self.sections.len()).filter(|at| titled(&self.sections[*at])).map(|at| self.whole(at)).collect();
        // `Sprite3D.color` is that field, `color` alone all fields of that name.
        let rows: Vec<&Row> = self.rows.iter().filter(|row| row.names.contains(&wanted)).collect();
        if found.is_empty() && rows.len() > MOST_ENTRIES {
            let mut lines = Lines::new(40);
            lines.note(&format!("{name} is in several places. Ask for one, such as Name.{wanted}:"));
            for row in rows {
                lines.push(&short(&format!("{}: {}", self.way(row.section), self.sections[row.section].text[row.line].trim_matches(['|', ' '])), 200));
            }
            return Ok(lines.finish("Give the name in front of it too."));
        }
        found.extend(rows.into_iter().map(|row| self.line(row)));
        if found.is_empty() {
            return Err(self.not_found(name, &wanted));
        }
        let more = found.len().saturating_sub(MOST_ENTRIES);
        found.truncate(MOST_ENTRIES);
        let mut out = found.join("\n\n");
        if more > 0 {
            out.push_str(&format!("\n\n... {more} more places with this name."));
        }
        Ok(out)
    }

    fn not_found(&self, name: &str, wanted: &str) -> String {
        let last = wanted.rsplit('.').next().unwrap_or(wanted);
        let titles = self.sections.iter().filter(|section| section.level > 0).map(|section| plain(&section.title));
        let mut near: Vec<(usize, String)> = Vec::new();
        for known in titles.chain(self.rows.iter().flat_map(|row| row.names.iter().cloned())) {
            let distance = if known.contains(wanted) || known == last { 0 } else { apart(&known, wanted) };
            if distance <= wanted.chars().count() / 3 && !near.iter().any(|(_, other)| *other == known) {
                near.push((distance, known));
            }
        }
        near.sort();
        near.truncate(8);
        if near.is_empty() {
            return format!("There is nothing about {name}. Look for words with search.");
        }
        let near: Vec<String> = near.into_iter().map(|(_, name)| self.as_written(&name).unwrap_or(name)).collect();
        format!("There is nothing about {name}. Near it: {}.", near.join(", "))
    }

    /// A name with its capital letters, as a title or the first cell of a table has it.
    fn as_written(&self, name: &str) -> Option<String> {
        let last = name.rsplit('.').next().unwrap_or(name);
        let titles = self.sections.iter().map(|section| section.title.as_str());
        let cells = self.rows.iter().map(|row| self.sections[row.section].text[row.line].as_str());
        let word = titles.chain(cells).flat_map(quoted).find(|word| [name, last].contains(&plain(word).as_str()))?;
        let word = word.trim_start_matches('@');
        let written = word.get(..plain(word).len()).unwrap_or(word);
        Some(match name.rsplit_once('.') {
            Some((of, _)) if !written.contains('.') => format!("{of}.{written}"),
            _ => written.to_owned(),
        })
    }

    /// The places that have all of the words, those with the words in their name first. Where none has all of them, those that
    /// have the most, and what each of them lacks.
    #[must_use]
    pub fn search(&self, words: &str, limit: usize) -> String {
        let mut words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        words.sort();
        words.dedup();
        if words.is_empty() {
            return self.contents();
        }
        // By paragraph which of the words are in it or in the headings above it, and how many times a word stands in either.
        let mut found: Vec<(Vec<bool>, usize, usize, String)> = Vec::new();
        let mut lines = 0;
        let which = |text: &str| words.iter().map(|word| has_word(text, word)).collect::<Vec<_>>();
        for (at, section) in self.sections.iter().enumerate() {
            let way = self.way(at);
            let titled = which(&way);
            for text in paragraphs(&section.text) {
                lines += 1;
                let there = which(&text);
                if there.contains(&true) {
                    let count = there.iter().chain(&titled).filter(|is| **is).count();
                    let has = there.iter().zip(&titled).map(|(here, above)| *here || *above).collect();
                    // From the sentence on that has the most of it.
                    let of = |from: usize| which(text[from..].split(". ").next().unwrap_or_default()).into_iter().filter(|is| *is).count();
                    let from = sentences(&text).map(|from| (of(from), std::cmp::Reverse(from))).max().map_or(0, |(_, from)| from.0);
                    found.push((has, count, at, format!("{way}: {}", short(text[from..].trim_matches(['|', ' ']), MOST_PLACE))));
                }
            }
        }
        let (mut all, mut some): (Vec<_>, Vec<_>) = found.into_iter().partition(|(has, ..)| !has.contains(&false));
        let mut out = Lines::new(limit);
        if !all.is_empty() {
            all.sort_by_key(|(_, count, ..)| std::cmp::Reverse(*count));
            for (.., line) in &all {
                out.push(line);
            }
            return out.finish("Use more words, or ask for a name.") + &self.beside(all[0].2, MOST_BESIDE);
        }
        // A word that stands in few lines says more than one that is everywhere, such as `a`.
        let worth: Vec<f32> = (0..words.len()).map(|at| ((lines + 1) as f32 / (some.iter().filter(|(has, ..)| has[at]).count() + 1) as f32).ln()).collect();
        let value = |has: &[bool]| has.iter().zip(&worth).filter(|(has, _)| **has).map(|(_, worth)| worth).sum::<f32>();
        some.sort_by(|(a, more, ..), (b, less, ..)| value(b).total_cmp(&value(a)).then(less.cmp(more)));
        let nowhere: Vec<&str> = (0..words.len()).filter(|at| !some.iter().any(|(has, ..)| has[*at])).map(|at| words[at].as_str()).collect();
        let Some(best) = some.first().map(|(has, ..)| value(has)) else {
            return format!("None of these words is in the documentation: {}. Try others, or ask without words for what is in it.", words.join(", "));
        };
        out.note("No place has all of these words. The nearest, and what each of them lacks:");
        for (has, .., line) in some.iter().take_while(|(has, ..)| value(has) >= best * 0.7).take(FEW) {
            let lacks: Vec<&str> = (0..words.len()).filter(|at| !has[*at]).map(|at| words[at].as_str()).collect();
            out.push(&format!("{line} (without {})", lacks.join(", ")));
        }
        if !nowhere.is_empty() {
            out.note(&format!("Nowhere in it: {}.", nowhere.join(", ")));
        }
        out.finish("Use other words, or ask for a name.") + &self.nearest(&words)
    }

    /// The section that has the most of `words`.
    fn nearest(&self, words: &[String]) -> String {
        let has: Vec<Vec<bool>> = (0..self.sections.len()).map(|at| {
            let text = format!("{}\n{}", self.way(at), self.sections[at].text.join("\n"));
            words.iter().map(|word| has_word(&text, word)).collect()
        }).collect();
        let worth: Vec<f32> = (0..words.len()).map(|at| ((has.len() + 1) as f32 / (has.iter().filter(|has| has[at]).count() + 1) as f32).ln()).collect();
        let value = |at: usize| has[at].iter().zip(&worth).filter(|(has, _)| **has).map(|(_, worth)| worth).sum::<f32>();
        let length = |at: usize| self.sections[at].text.iter().map(String::len).sum::<usize>();
        let filled = (0..has.len()).filter(|at| self.sections[*at].text.iter().any(|line| !line.trim().is_empty()));
        // Of two that have the same the shorter one is more about it.
        let best = filled.max_by(|a, b| value(*a).total_cmp(&value(*b)).then(length(*b).cmp(&length(*a))));
        best.map_or_else(String::new, |best| self.beside(best, MOST_NEAREST))
    }

    /// A section below what a search has found, so that nobody has to ask for it by its name afterwards.
    fn beside(&self, at: usize, most: usize) -> String {
        let whole = self.whole(at);
        let text = match whole.char_indices().nth(most) {
            Some((end, _)) => format!("{}\n... Ask for `{}` to read all of it.", whole[..end].rsplit_once('\n').map_or(&whole[..end], |(lines, _)| lines), self.sections[at].title.replace('`', "")),
            None => whole,
        };
        format!("\n\nWhat has the most of it:\n{text}")
    }

    /// The chapters and what is in them.
    #[must_use]
    pub fn contents(&self) -> String {
        let mut out = String::from("Ask for one of these by its name:");
        for section in &self.sections {
            match section.level {
                0 => out.push_str(&format!("\n\n{}: ", section.title)),
                1 => {}
                2 => out.push_str(&format!("{}; ", section.title.replace('`', ""))),
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAMES: &str = "# What the engine gives\n\n## 3D: names in a script\n\n### `cutscene`\n\nScenes that play by themselves.\n\n| | Type | |\n| --- | --- | --- |\n| `play(task: Task, skip?: action): Task<bool>` | | Takes the controls from the player. |\n| `playing` | bool | Whether one plays now. |\n\n## 3D: components\n\n### `OmniLight3D`\n\nShines in every direction.\n\n| | Type | Without it | |\n| --- | --- | --- | --- |\n| `color` | color | `0xffffff` | The color of its light. |\n| `mode` | text | `auto` | `auto` \\| `baked`. |\n\n### `SpotLight3D`\n\n| | Type | Without it | |\n| --- | --- | --- | --- |\n| `color` | color | `0xffffff` | The color of its cone. |\n";
    const CODES: &str = "# Codes\n\n```hor\n# no heading\n```\n\n| Code | What is wrong |\n| --- | --- |\n| T019 | A text where a number belongs |\n";

    fn docs() -> Docs {
        Docs::read(&[("Engine", GAMES), ("Codes", CODES)])
    }

    #[test]
    fn a_name_finds_its_section_and_a_field_its_line() {
        let docs = docs();
        let light = docs.find("omnilight3d").expect("a component");
        assert!(light.starts_with("Engine > What the engine gives > 3D: components > OmniLight3D\nShines in every direction."), "{light}");
        assert!(light.contains("`mode`") && !light.contains("cone"));
        assert_eq!(
            docs.find("OmniLight3D.mode").expect("a field"),
            "Engine > What the engine gives > 3D: components > OmniLight3D\n`mode`\nType: text\nWithout it: `auto`\n`auto` | `baked`."
        );
        let play = docs.find("cutscene.play()").expect("a function");
        assert!(play.contains("`play(task: Task, skip?: action): Task<bool>`") && play.contains("Takes the controls"), "{play}");
        assert!(docs.find("T019").expect("a code").ends_with("T019\nWhat is wrong: A text where a number belongs"));
        // The field of two lights.
        let both = docs.find("color").expect("fields");
        assert!(both.contains("The color of its light.") && both.contains("The color of its cone."));
    }

    #[test]
    fn a_wrong_name_says_what_is_near_it() {
        let docs = docs();
        let why = docs.find("OmniLigt3D").expect_err("a typing error");
        assert!(why.contains("Near it: OmniLight3D"), "{why}");
        assert!(docs.find("quaternion_of_doom").expect_err("nothing").contains("search"));
        assert_eq!(apart("kitten", "sitting"), 3);
    }

    #[test]
    fn a_word_is_found_with_another_ending_and_a_short_one_only_by_itself() {
        let has = |text: &str, words: [&str; 3]| words.map(|word| has_word(text, word));
        assert_eq!(has("Two whole numbers divide to one, and it rounds nothing", ["division", "rounding", "number"]), [true; 3]);
        assert_eq!(has("prints a point into it", ["int", "poi", "prin"]), [false, false, true]);
        assert_eq!(has("an `int` or TileMap, Sprite2D and maps", ["int", "map", "2d"]), [true; 3]);
        assert_eq!(has("a / b, größer", ["/", "b", "größer"]), [true; 3]);
    }

    #[test]
    fn a_sentence_is_found_over_the_end_of_a_line_and_shown_from_its_beginning() {
        let text = "## Numbers\n\nA number has no sign at first, which is said here at some length and for no reason. Two whole numbers\ndivide to a whole number, as in C. An `int` goes\ninto a float.\n\n- one\n- two\n";
        let docs = Docs::read(&[("Typing", text)]);
        let said = docs.search("whole number division int", 5);
        assert_eq!(said.lines().next(), Some("Typing > Numbers: Two whole numbers divide to a whole number, as in C. An `int` goes into a float."), "{said}");
        assert_eq!(paragraphs(&docs.sections[1].text)[1..], ["- one", "- two"]);
    }

    #[test]
    fn words_are_looked_for_in_the_lines_and_the_headings_above() {
        let docs = docs();
        let hits = docs.search("light color", 5);
        assert_eq!(hits.lines().next(), Some("Engine > What the engine gives > 3D: components > OmniLight3D: `color` | color | `0xffffff` | The color of its light."), "{hits}");
        assert!(hits.contains("\n\nWhat has the most of it:\nEngine > What the engine gives > 3D: components > OmniLight3D\nShines in every direction."), "{hits}");
        assert!(docs.search("quaternion doom", 5).starts_with("None of these words"));
        // Not all of them are in one place, so it says what there is.
        let near = docs.search("how does the player get the controls in a cutscene", 5);
        let mut lines = near.lines();
        assert!(lines.next().is_some_and(|line| line.starts_with("No place has all")), "{near}");
        assert!(lines.next().is_some_and(|line| line.contains("Takes the controls from the player") && line.contains("(without ") && line.contains("how")), "{near}");
        assert!(near.contains("Nowhere in it: does, get, how."), "{near}");
        assert!(near.len() < 2 * MOST_NEAREST, "{near}");
        assert!(docs.find("").expect("the contents").contains("3D: components"));
        assert!(!docs.contents().contains("no heading"));
    }
}
