//! Changes of a text by what stands there, as a model gives them.

use serde::Deserialize;

/// `old` becomes `new`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Replacement {
    pub old: String,
    pub new: String,
}

/// How alike two lines are, from 0 to 1, by the words they share.
fn alike(a: &str, b: &str) -> f32 {
    let words = |text: &str| text.split(|it: char| !it.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let (a, mut b) = (words(a), words(b));
    let most = a.len().max(b.len());
    if most == 0 {
        return 0.0;
    }
    let shared = a.iter().filter(|word| b.iter().position(|it| it == *word).map(|at| b.swap_remove(at)).is_some()).count();
    shared as f32 / most as f32
}

/// Why `old` isn't in the text, with the line that comes closest.
fn not_there(text: &str, old: &str, number: usize) -> String {
    let which = if number == 0 { "The old text".to_owned() } else { format!("The old text of edit {}", number + 1) };
    let first = old.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    if let Some((at, _)) = text.lines().enumerate().find(|(_, line)| !first.trim().is_empty() && line.trim() == first.trim()) {
        return format!("{which} isn't in the file as it is given. Its first line is line {}, so compare the spaces and the lines after it. Nothing was changed.", at + 1);
    }
    let closest = text.lines().enumerate().map(|(at, line)| (alike(line, first), at, line)).max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    match closest {
        Some((share, at, line)) if share > 0.4 => format!("{which} isn't in the file. Line {} comes closest: {}. Nothing was changed.", at + 1, line.trim()),
        _ => format!("{which} isn't in the file. Read it again, it may have changed. Nothing was changed."),
    }
}

/// The text with all edits made, one after the other, and the lines they are on now (from 1). Each old text has to be
/// there exactly once.
pub fn replace(text: &str, edits: &[Replacement]) -> Result<(String, Vec<usize>), String> {
    if edits.is_empty() {
        return Err("Give edits with old and new text, or content for a new file.".to_owned());
    }
    let mut made = text.to_owned();
    let mut places: Vec<usize> = Vec::new();
    for (number, edit) in edits.iter().enumerate() {
        let (old, new) = (edit.old.replace("\r\n", "\n"), edit.new.replace("\r\n", "\n"));
        if old.is_empty() {
            return Err("An old text is empty. To add lines, give a line that is there as old, and as new the same line with yours. Nothing was changed.".to_owned());
        }
        if old == new {
            return Err(format!("Edit {} changes nothing, old and new are the same.", number + 1));
        }
        let mut found = made.match_indices(&old).map(|(at, _)| at);
        let Some(at) = found.next() else {
            return Err(not_there(&made, &old, number));
        };
        let others = found.count();
        if others > 0 {
            let lines: Vec<String> = made.match_indices(&old).take(5).map(|(at, _)| (made[..at].matches('\n').count() + 1).to_string()).collect();
            return Err(format!("The old text is there {} times, in lines {}. Give more of what stands around the one you mean. Nothing was changed.", others + 1, lines.join(", ")));
        }
        let grown = new.len() as isize - old.len() as isize;
        for place in &mut places {
            if *place > at {
                *place = place.saturating_add_signed(grown);
            }
        }
        places.push(at);
        made.replace_range(at..at + old.len(), &new);
    }
    let line_of = |at: usize| made[..at.min(made.len())].matches('\n').count() + 1;
    let mut lines: Vec<usize> = places.into_iter().map(line_of).collect();
    lines.sort_unstable();
    lines.dedup();
    Ok((made, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> Replacement {
        Replacement { old: old.to_owned(), new: new.to_owned() }
    }

    #[test]
    fn edits_are_made_in_order_and_say_where_they_are() {
        let (text, lines) = replace("one\ntwo\nthree\n", &[edit("three", "3"), edit("one", "1\n1b")]).expect("made");
        assert_eq!((text.as_str(), lines), ("1\n1b\ntwo\n3\n", vec![1, 4]));
        assert_eq!(replace("a\nb\n", &[edit("a\r\nb", "c")]).expect("made").0, "c\n");
    }

    #[test]
    fn what_cannot_be_meant_changes_nothing_and_says_what_to_do() {
        let why = |text: &str, edits: &[Replacement]| replace(text, edits).expect_err("refused");
        assert!(why("x = 1\ny\nx = 1\n", &[edit("x = 1", "x = 2")]).contains("2 times, in lines 1, 3"));
        assert!(why("let left = coins;\n", &[edit("let left = coin;", "")]).contains("Line 1 comes closest: let left = coins;"));
        assert!(why("  open()\nclose()\n", &[edit("open()\n  close()", "")]).contains("first line is line 1"));
        assert!(why("a", &[edit("", "b")]).contains("empty"));
        assert!(why("a", &[]).contains("Give edits"));
        assert!(why("a b", &[edit("a", "c"), edit("z", "y")]).contains("edit 2"));
    }
}
