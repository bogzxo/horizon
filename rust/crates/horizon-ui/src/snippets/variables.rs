//! What the variables of a snippet stand for. The names are those of VS Code, so its snippets mean the same here.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::Path;

use horizon_text::{TextDocument, TextPosition};

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// A time as the clock of the computer shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnippetTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    pub day: u32,
    /// Days since Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Seconds since 1970.
    pub unix: i64,
    /// How many minutes the clock is ahead of UTC.
    pub ahead: i32,
}

/// What a snippet can write that isn't in the text it goes into. A variable without a value writes its default or nothing.
#[derive(Clone, Debug, Default)]
pub struct SnippetContext {
    pub file_path: Option<String>,
    /// The folder that is open.
    pub workspace: Option<String>,
    pub clipboard: Option<String>,
    /// Looked at when a snippet is written.
    pub now: Option<fn() -> SnippetTime>,
}

/// The text around the place that a snippet goes to.
pub(super) struct Place {
    pub selected: String,
    line: String,
    word: String,
    line_index: usize,
    /// Which of the carets it is, from the top.
    index: usize,
    line_comment: String,
    block_comment: (String, String),
}

impl Place {
    /// At a caret of `doc`, the one with this `index`. `selected` is what the snippet can put something around.
    pub(super) fn of(doc: &TextDocument, caret: TextPosition, selected: String, index: usize) -> Self {
        let line = doc.line_at(caret.line);
        let (from, to) = doc.word_at(caret);
        let (open, close) = doc.block_comment();
        Self {
            selected,
            line: line.to_owned(),
            word: line[from..to].to_owned(),
            line_index: caret.line,
            index,
            line_comment: doc.line_comment().to_owned(),
            block_comment: (open.to_owned(), close.to_owned()),
        }
    }
}

/// The value of a variable, `None` for a name that is none.
pub(super) fn value_of(name: &str, context: &SnippetContext, place: &Place) -> Option<String> {
    if let Some(what) = name.strip_prefix("CURRENT_") {
        let write = |time: SnippetTime| part_of_time(what, time);
        // Whether it is a name at all is known without a clock.
        part_of_time(what, SnippetTime { month: 1, ..SnippetTime::default() })?;
        return Some(context.now.and_then(|now| write(now())).unwrap_or_default());
    }
    let file = context.file_path.as_deref().map(Path::new);
    let folder = context.workspace.as_deref().map(Path::new);
    let written = |path: Option<&Path>| path.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    let named = |name: Option<&std::ffi::OsStr>| name.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Some(match name {
        "TM_SELECTED_TEXT" => place.selected.clone(),
        "TM_CURRENT_LINE" => place.line.clone(),
        "TM_CURRENT_WORD" => place.word.clone(),
        "TM_LINE_INDEX" => place.line_index.to_string(),
        "TM_LINE_NUMBER" => (place.line_index + 1).to_string(),
        "TM_FILENAME" => named(file.and_then(Path::file_name)),
        "TM_FILENAME_BASE" => named(file.and_then(Path::file_stem)),
        "TM_DIRECTORY" => written(file.and_then(Path::parent)),
        "TM_FILEPATH" => written(file),
        "RELATIVE_FILEPATH" => {
            let inside = file.zip(folder).and_then(|(file, folder)| file.strip_prefix(folder).ok());
            written(inside.or(file))
        }
        "WORKSPACE_NAME" => named(folder.and_then(Path::file_name)),
        "WORKSPACE_FOLDER" => written(folder),
        "CLIPBOARD" => context.clipboard.clone().unwrap_or_default(),
        "CURSOR_INDEX" => place.index.to_string(),
        "CURSOR_NUMBER" => (place.index + 1).to_string(),
        "LINE_COMMENT" => place.line_comment.clone(),
        "BLOCK_COMMENT_START" => place.block_comment.0.clone(),
        "BLOCK_COMMENT_END" => place.block_comment.1.clone(),
        "RANDOM" => format!("{:06}", random() % 1_000_000),
        "RANDOM_HEX" => format!("{:06x}", random() & 0xff_ffff),
        "UUID" => uuid(random(), random()),
        _ => return None,
    })
}

/// The part of a time that `CURRENT_` and `what` ask for.
fn part_of_time(what: &str, time: SnippetTime) -> Option<String> {
    let month = MONTHS.get(time.month.wrapping_sub(1) as usize)?;
    let day = DAYS.get(time.weekday as usize)?;
    Some(match what {
        "YEAR" => format!("{:04}", time.year),
        "YEAR_SHORT" => format!("{:02}", time.year.rem_euclid(100)),
        "MONTH" => format!("{:02}", time.month),
        "MONTH_NAME" => (*month).to_owned(),
        "MONTH_NAME_SHORT" => month[..3].to_owned(),
        "DATE" => format!("{:02}", time.day),
        "DAY_NAME" => (*day).to_owned(),
        "DAY_NAME_SHORT" => day[..3].to_owned(),
        "HOUR" => format!("{:02}", time.hour),
        "MINUTE" => format!("{:02}", time.minute),
        "SECOND" => format!("{:02}", time.second),
        "SECONDS_UNIX" => time.unix.to_string(),
        "TIMEZONE_OFFSET" => {
            let sign = if time.ahead < 0 { '-' } else { '+' };
            format!("{sign}{:02}:{:02}", time.ahead.abs() / 60, time.ahead.abs() % 60)
        }
        _ => return None,
    })
}

/// Another number each time. The standard library takes the keys of its maps from the system.
fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// A random UUID, version 4.
fn uuid(high: u64, low: u64) -> String {
    let high = high & !0xf000 | 0x4000;
    let low = low & !(0b11u64 << 62) | 0b10u64 << 62;
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", high >> 32, high >> 16 & 0xffff, high & 0xffff, low >> 48, low & 0xffff_ffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(name: &str) -> Option<String> {
        let mut doc = TextDocument::from_text("one\n  let sum = 1;\n");
        doc.set_line_comment("//");
        doc.move_to(TextPosition::new(1, 7), false);
        let context = SnippetContext {
            file_path: Some("work/hex/src/main.test.rs".into()),
            workspace: Some("work/hex".into()),
            clipboard: None,
            now: Some(|| SnippetTime {
                year: 2026,
                month: 3,
                day: 9,
                weekday: 1,
                hour: 7,
                minute: 5,
                second: 0,
                unix: 1_773_036_300,
                ahead: -150,
            }),
        };
        value_of(name, &context, &Place::of(&doc, doc.caret(), String::new(), 0))
    }

    #[test]
    fn the_variables_of_vs_code_have_their_values() {
        for (name, expected) in [
            ("TM_CURRENT_LINE", "  let sum = 1;"),
            ("TM_CURRENT_WORD", "sum"),
            ("TM_LINE_INDEX", "1"),
            ("TM_LINE_NUMBER", "2"),
            ("TM_FILENAME", "main.test.rs"),
            ("TM_FILENAME_BASE", "main.test"),
            ("TM_DIRECTORY", "work/hex/src"),
            ("WORKSPACE_NAME", "hex"),
            ("CLIPBOARD", ""),
            ("LINE_COMMENT", "//"),
            ("CURRENT_YEAR", "2026"),
            ("CURRENT_YEAR_SHORT", "26"),
            ("CURRENT_MONTH", "03"),
            ("CURRENT_MONTH_NAME", "March"),
            ("CURRENT_MONTH_NAME_SHORT", "Mar"),
            ("CURRENT_DATE", "09"),
            ("CURRENT_DAY_NAME", "Monday"),
            ("CURRENT_HOUR", "07"),
            ("CURRENT_SECONDS_UNIX", "1773036300"),
            ("CURRENT_TIMEZONE_OFFSET", "-02:30"),
        ] {
            assert_eq!(value(name).as_deref(), Some(expected), "{name}");
        }
        let inside = value("RELATIVE_FILEPATH").map(|path| path.replace('\\', "/"));
        assert_eq!(inside.as_deref(), Some("src/main.test.rs"));
        assert_eq!(value("CURRENT_MOOD"), None);
        assert_eq!(value("name"), None);
    }

    /// It wrote the year 1970.
    #[test]
    fn without_a_clock_a_date_writes_nothing() {
        let place = Place::of(&TextDocument::new(), TextPosition::default(), String::new(), 0);
        let written = |name| value_of(name, &SnippetContext::default(), &place);
        assert_eq!((written("CURRENT_YEAR").as_deref(), written("CURRENT_MOOD")), (Some(""), None));
    }

    #[test]
    fn random_values_have_their_form() {
        let (number, hex, id) = (value("RANDOM").unwrap(), value("RANDOM_HEX").unwrap(), value("UUID").unwrap());
        assert!(number.len() == 6 && number.bytes().all(|byte| byte.is_ascii_digit()), "{number}");
        assert!(hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()), "{hex}");
        assert_ne!(value("UUID").as_ref(), Some(&id));
        assert_eq!(uuid(0, 0), "00000000-0000-4000-8000-000000000000");
        assert_eq!(uuid(u64::MAX, u64::MAX), "ffffffff-ffff-4fff-bfff-ffffffffffff");
    }
}
