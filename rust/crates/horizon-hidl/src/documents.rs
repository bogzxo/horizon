//! Scenes and prefabs, as the language itself reads them.
//!
//! The reader is `hidl_syntax::documents`, which `hidl check` and an editor use as well. So a document that is right for
//! them is one that a game can read.

pub use hidl_syntax::{
    Span,
    data::{Entry, Item, Value as Written},
    documents::{Document, Edit, Entity, Name},
    files::is_left_out,
};

use crate::{
    DataError, Value,
    TokenKind,
    declared::{at, value as value_of},
    lex_lenient,
};
use hidl_syntax::{Diagnostic, data};

/// What a scene or a prefab says.
///
/// # Errors
/// The first thing in it that is wrong, with its place.
pub fn read(text: &str) -> Result<Document<'_>, DataError> {
    hidl_syntax::documents::read(text).map_err(|wrong| first(text, wrong))
}

fn first(text: &str, wrong: Vec<Diagnostic>) -> DataError {
    let first = wrong.into_iter().min_by_key(|one| one.span.start);
    let (span, message) = first.map_or_else(Default::default, |one| (one.span, one.message));
    at(text, span, message)
}

/// A value of the document in `text`. A name such as `ranged` is a text, because only who knows the field can say what it
/// means.
///
/// # Errors
/// If it is one that no game has, with its place.
pub fn value(text: &str, item: &Item) -> Result<Value, DataError> {
    value_of(text, item, true)
}

/// Reads what an editor sends of a component, a line for each `name: value`. Such a line needs no comma at its end.
///
/// # Errors
/// The first thing in it that is no field, with its place.
pub fn read_fields(fields: &str) -> Result<Vec<(String, Value)>, DataError> {
    // As a file with data it has a line above.
    const ABOVE: &str = "fields {\n";
    let mut text = format!("{ABOVE}{fields}\n}}");
    if let Err(wrong) = data::read(&text) {
        let ends_line = |at: usize| text[at..].trim_start_matches([' ', '\t', '\r']).starts_with('\n');
        let is_left_out = |one: &&Diagnostic| one.insert == Some(",") && ends_line(one.span.start);
        let mut commas: Vec<_> = wrong.iter().filter(is_left_out).map(|one| one.span.start).collect();
        commas.sort_unstable();
        commas.into_iter().rev().for_each(|at| text.insert(at, ','));
    }
    let read = data::read(&text).map_err(|wrong| first(&text, wrong));
    let fields = read.and_then(|data| data.entries.iter().map(|entry| Ok((entry.key.to_string(), value(&text, &entry.item)?))).collect());
    fields.map_err(|error: DataError| DataError { line: error.line.saturating_sub(1).max(1), ..error })
}

pub use hidl_syntax::presets::Kind as PresetKind;

/// What a file of a [`PresetKind`] holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    /// `overcast` if it builds on `environments.overcast`, or on `materials.overcast` in a material.
    pub base: Option<String>,
    /// In the order of the file. A group is an object.
    pub fields: Vec<(String, Value)>,
}

/// Reads `environment Storm: environments.overcast { fog: { density: 0.05 }, }` or
/// `material Wet: materials.brick { roughness: 0.2, }`. Only whoever has the component knows whether it has the fields.
///
/// # Errors
/// The first thing in it that is wrong, with its place.
pub fn read_preset(kind: PresetKind, text: &str) -> Result<Preset, DataError> {
    use TokenKind::{Colon, Comment, Dot, Identifier, OpenCurly};
    let example = kind.example();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let tokens: Vec<_> = lex_lenient(text).into_iter().filter(|token| token.kind != Comment).collect();
    let has_base = tokens.get(2).is_some_and(|token| token.kind == Colon);
    let mut next = 0;
    let mut expect = |kind, word: Option<&str>, wanted: &str| {
        let token = tokens.get(next).or(tokens.last()).filter(|token| token.kind != kind || word.is_some_and(|word| word != token.text));
        next += 1;
        let Some(wrong) = token else { return Ok(&tokens[next - 1]) };
        let span = Span { start: wrong.index, end: wrong.index + wrong.length };
        Err(at(text, span, format!("Expected {wanted}, for example `{example}`")))
    };
    let first_word = expect(Identifier, Some(kind.word()), &format!("`{}`", kind.word()))?;
    let name = expect(Identifier, None, &format!("a name after `{}`", kind.word()))?;
    let mut base = None;
    if has_base {
        expect(Colon, None, "`:`")?;
        expect(Identifier, Some(kind.list()), &format!("`{}.` with the name of the one that this one builds on", kind.list()))?;
        expect(Dot, None, "`.`")?;
        base = Some(expect(Identifier, None, &format!("a name after `{}.`", kind.list()))?.text.clone());
    }
    let block = expect(OpenCurly, None, "`{`")?;
    // A file with data has only a word above its block. Blanks in place of the name leave everything else where it was.
    let mut data = text.to_owned();
    let header = first_word.range().end..block.index;
    let blanks: String = text[header.clone()].bytes().map(|byte| if byte == b'\n' { '\n' } else { ' ' }).collect();
    data.replace_range(header, &blanks);
    let read = data::read(&data).map_err(|wrong| first(&data, wrong))?;
    let field = |entry: &Entry| Ok((entry.key.to_string(), value(&data, &entry.item)?));
    let fields = read.entries.iter().map(field).collect::<Result<_, DataError>>()?;
    Ok(Preset { name: name.text.clone(), base, fields })
}

/// The text of a preset with another value for a field, `roughness` or `fog.density`, or without that field if there is no value. All
/// else stays as it is written, comments too. `value` is written as in HIDL, `0.5` or `"materials/moss.material.hor"`.
///
/// # Errors
/// The first thing in the text, or in what would come out, that is wrong.
pub fn set_preset_field(kind: PresetKind, text: &str, name: &str, value: Option<&str>) -> Result<String, DataError> {
    read_preset(kind, text)?;
    let new = change::field(text, name, value);
    read_preset(kind, &new)?;
    Ok(new)
}

/// Changes to the text of a block that can be read.
mod change {
    use super::{TokenKind, lex_lenient};
    use std::ops::Range;

    /// An entry of a block.
    struct Entry {
        key: String,
        whole: Range<usize>,
        value: Range<usize>,
        /// Behind its comma.
        comma: Option<usize>,
    }

    /// A block from its `{` to its `}`, with what is in it.
    struct Block {
        open: usize,
        close: usize,
        entries: Vec<Entry>,
    }

    /// The first block of the text from a place on.
    fn block(text: &str, from: usize) -> Option<Block> {
        let tokens = lex_lenient(text).into_iter().filter(|token| token.kind != TokenKind::Comment && token.index >= from);
        let mut tokens = tokens.skip_while(|token| &text[token.range()] != "{").peekable();
        let open = tokens.next()?.index;
        let mut entries = vec![];
        loop {
            let key = tokens.next()?;
            if &text[key.range()] == "}" {
                return Some(Block { open, close: key.index, entries });
            }
            tokens.next_if(|colon| &text[colon.range()] == ":");
            let (mut deep, mut value, mut comma) = (0, None::<Range<usize>>, None);
            while let Some(token) = tokens.peek() {
                let word = &text[token.range()];
                match word {
                    "," if deep == 0 => {
                        comma = Some(token.range().end);
                        tokens.next();
                        break;
                    }
                    "}" if deep == 0 => break,
                    "{" | "[" | "(" => deep += 1,
                    "}" | "]" | ")" => deep -= 1,
                    _ => {}
                }
                value = Some(value.map_or(token.range(), |value| value.start..token.range().end));
                tokens.next();
            }
            let value = value?;
            entries.push(Entry { key: text[key.range()].trim_matches('"').to_owned(), whole: key.index..value.end, value, comma });
        }
    }

    pub fn field(text: &str, name: &str, value: Option<&str>) -> String {
        let mut new = text.to_owned();
        let Some(top) = block(text, 0) else { return new };
        let (group, field) = name.split_once('.').unwrap_or(("", name));
        let (group_at, inside) = match top.entries.iter().find(|entry| !group.is_empty() && entry.key == group) {
            Some(entry) => {
                let inside = text[entry.value.clone()].starts_with('{').then(|| block(text, entry.value.start)).flatten();
                (Some(entry), inside)
            }
            None => (None, None),
        };
        let is_grouped = !group.is_empty();
        let within = if is_grouped { inside.as_ref() } else { Some(&top) };
        let there = within.and_then(|block| block.entries.iter().find(|entry| entry.key == field));
        match (there, value) {
            (Some(entry), Some(value)) => new.replace_range(entry.value.clone(), value),
            // A group goes with its last field.
            (Some(entry), None) => match (group_at, within) {
                (Some(group), Some(block)) if block.entries.len() == 1 => take_out(&mut new, group),
                _ => take_out(&mut new, entry),
            },
            (None, None) => {}
            (None, Some(value)) => match within {
                Some(block) => put_in(&mut new, block, &format!("{field}: {value}"), !is_grouped),
                None => match group_at {
                    Some(entry) => new.replace_range(entry.value.clone(), &format!("{{ {field}: {value} }}")),
                    None => put_in(&mut new, &top, &format!("{group}: {{ {field}: {value} }}"), true),
                },
            },
        }
        new
    }

    /// Behind the last entry: in a line of its own if the block has more than one, and always in the block of the file.
    fn put_in(text: &mut String, block: &Block, entry: &str, is_file: bool) {
        let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let start_of = |at: usize| text[..at].rfind('\n').map_or(0, |end| end + 1);
        let blanks = |at: usize| text[start_of(at)..].chars().take_while(|letter| matches!(letter, ' ' | '\t')).collect::<String>();
        let last = block.entries.last();
        let comma = last.filter(|last| last.comma.is_none()).map(|last| last.whole.end);
        if !is_file && !text[block.open..block.close].contains('\n') {
            match last {
                Some(last) => text.insert_str(last.comma.unwrap_or(last.whole.end), &format!("{} {entry}", if comma.is_some() { "," } else { "" })),
                None => text.replace_range(block.open + 1..block.close, &format!(" {entry} ")),
            }
            return;
        }
        let has_own_line = |at: usize| text[start_of(at)..at].trim().is_empty();
        let step = last.filter(|last| has_own_line(last.whole.start)).map_or_else(|| blanks(block.open) + "    ", |last| blanks(last.whole.start));
        if has_own_line(block.close) {
            let end = start_of(block.close);
            text.insert_str(end, &format!("{step}{entry},{line}"));
        } else {
            let (end, before) = (text[..block.close].trim_end().len(), blanks(block.open));
            text.replace_range(end..block.close, &format!("{line}{step}{entry},{line}{before}"));
        }
        if let Some(at) = comma {
            text.insert(at, ',');
        }
    }

    /// With its comma, and with its line if nothing else is on it.
    fn take_out(text: &mut String, entry: &Entry) {
        let end = entry.comma.unwrap_or(entry.whole.end);
        let start_of_line = text[..entry.whole.start].rfind('\n').map_or(0, |at| at + 1);
        let rest = text[end..].find('\n').map(|at| end + at + 1);
        let is_blank = |text: &str| text.trim().is_empty() || text.trim_start().starts_with("//");
        match rest {
            Some(next) if text[start_of_line..entry.whole.start].trim().is_empty() && is_blank(&text[end..next]) => text.replace_range(start_of_line..next, ""),
            _ => {
                let blanks = text[end..].chars().take_while(|letter| *letter == ' ').count();
                text.replace_range(entry.whole.start..end + blanks, "");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Unit;

    #[test]
    fn a_preset_of_the_environment_has_a_name_a_base_and_fields() {
        let text = "// Rain.\nenvironment Storm /* the big one */ : environments.overcast\n{\n    fog: { density: 0.05, color: (1, 0, 0) },\n    time_of_day: 18.5,\n}\n";
        let read = read_preset(PresetKind::Environment, text).unwrap();
        assert_eq!((read.name.as_str(), read.base.as_deref()), ("Storm", Some("overcast")));
        let fog = vec![("density".to_owned(), Value::Number(0.05)), ("color".to_owned(), Value::Vector(vec![1.0, 0.0, 0.0]))];
        assert_eq!(read.fields, [("fog".to_owned(), Value::Object(fog)), ("time_of_day".to_owned(), Value::Number(18.5))]);
        let read = read_preset(PresetKind::Environment, "\u{feff}environment Noon { }").unwrap();
        assert_eq!((read.name.as_str(), read.base, read.fields.len()), ("Noon", None, 0));
    }

    #[test]
    fn a_material_is_read_like_a_preset() {
        let read = read_preset(PresetKind::Material, "material Wet: materials.brick { roughness: 0.2, coat: { strength: 1 }, }").unwrap();
        assert_eq!((read.name.as_str(), read.base.as_deref(), read.fields.len()), ("Wet", Some("brick"), 2));
        let why = |text| read_preset(PresetKind::Material, text).unwrap_err().to_string();
        assert!(why("environment Wet { }").contains("`material`"), "{}", why("environment Wet { }"));
        assert!(why("material Wet: environments.rain { }").contains("`materials.`"));
    }

    #[test]
    fn a_field_changes_and_all_else_stays_as_it_is_written() {
        let set = |text: &str, name: &str, value: Option<&str>| set_preset_field(PresetKind::Material, text, name, value).unwrap();
        let text = "// Wet.\nmaterial Wet: materials.brick {\n    roughness: 0.2, // smooth\n    coat: { strength: 1 },\n    maps: {\n        normal: \"a,b.png\",\n    }\n}\n";
        assert_eq!(set(text, "roughness", Some("0.5")), text.replace("0.2", "0.5"));
        assert_eq!(set(text, "coat.strength", Some("0.3")), text.replace("strength: 1", "strength: 0.3"));
        assert_eq!(set(text, "coat.roughness", Some("0.1")), text.replace("strength: 1 }", "strength: 1, roughness: 0.1 }"));
        assert_eq!(set(text, "maps.height", Some("\"h.png\"")), text.replace("b.png\",\n", "b.png\",\n        height: \"h.png\",\n"));
        assert_eq!(set(text, "metallic", Some("1")), text.replace("    }\n}", "    },\n    metallic: 1,\n}"));
        assert_eq!(set(text, "fabric.fuzz", Some("0.4")), text.replace("    }\n}", "    },\n    fabric: { fuzz: 0.4 },\n}"));
        // Out again. A group goes with its last field.
        assert_eq!(set(text, "roughness", None), text.replace("    roughness: 0.2, // smooth\n", ""));
        assert_eq!(set(text, "coat.strength", None), text.replace("    coat: { strength: 1 },\n", ""));
        assert_eq!(set(text, "unlit", None), text);
        assert_eq!(set("material Dry { }", "unlit", Some("true")), "material Dry {\n    unlit: true,\n}");
        assert_eq!(set("material Dry { unlit: true, roughness: 1 }", "unlit", None), "material Dry { roughness: 1 }");
        let lines = "material Dry {\r\n    unlit: true\r\n}\r\n";
        assert_eq!(set(lines, "roughness", Some("1")), "material Dry {\r\n    unlit: true,\r\n    roughness: 1,\r\n}\r\n");
        let null_group = "material Dry { coat: null, detail: { strength: 1 } }";
        assert_eq!(set(null_group, "coat.strength", Some("0.4")), null_group.replace("null", "{ strength: 0.4 }"));
        assert_eq!(set(null_group, "coat.strength", None), null_group);
        let list = "material Old { wear: { effects: [{ effect: rust, amount: 0.5 }, { effect: dust }], amount: 1 } }";
        assert_eq!(set(list, "wear.amount", Some("0.5")), list.replace("amount: 1 }", "amount: 0.5 }"));
        assert_eq!(set(list, "wear.effects", Some("[]")), "material Old { wear: { effects: [], amount: 1 } }");
        for (text, value) in [("material Dry {", "1"), ("material Dry { }", "}")] {
            assert!(set_preset_field(PresetKind::Material, text, "roughness", Some(value)).is_err());
        }
    }

    #[test]
    fn a_wrong_preset_says_where() {
        let wrong = [
            ("", (1, 1)),
            ("scene 3d\n", (1, 1)),
            ("environment { }", (1, 13)),
            ("environment Storm fog: 1", (1, 19)),
            ("environment Storm: overcast { }", (1, 20)),
            ("environment Storm: environments { }", (1, 33)),
            ("environment Storm: environments.", (1, 33)),
            ("// Rain.\nenvironment Storm: environments.overcast {\n    fog: { density: },\n}", (3, 21)),
        ];
        for (text, place) in wrong {
            let error = read_preset(PresetKind::Environment, text).expect_err(text);
            assert_eq!((error.line, error.column), place, "{text}: {error}");
        }
    }

    #[test]
    fn an_editor_sends_a_line_for_each_field() {
        let fields = read_fields("position: (1, 2)\nmode: ranged\nname: \"a, b\", wait: 90deg\nparts: [1,\n2]\nmore: { a: null, b: -3 }").unwrap();
        let text = |text: &str| Value::String(text.to_owned());
        assert_eq!(
            fields,
            [
                ("position".to_owned(), Value::Vector(vec![1.0, 2.0])),
                ("mode".to_owned(), text("ranged")),
                ("name".to_owned(), text("a, b")),
                ("wait".to_owned(), Value::Measure(90.0, Unit::Degrees)),
                ("parts".to_owned(), Value::Array(vec![Value::Number(1.0), Value::Number(2.0)])),
                ("more".to_owned(), Value::Object(vec![("a".to_owned(), Value::Null), ("b".to_owned(), Value::Number(-3.0))])),
            ]
        );
        assert_eq!(read_fields("").unwrap(), []);
        for (wrong, line) in [("a: 1 b: 2", 1), ("a: 1\nb 2", 2), ("a: 1\n\nb: (1, 2, 3, 4, 5)", 3), ("a: 1e999", 1), ("a: 1 }", 1), ("a: [1", 1)] {
            let error = read_fields(wrong).expect_err(wrong);
            assert!(error.line >= line && error.line <= wrong.lines().count() + 1, "{wrong}: {error:?}");
        }
    }

    #[test]
    fn a_document_is_wrong_at_its_first_mistake() {
        let error = read("prefab 2d\nentity Coin { }\nentity Shine { }").unwrap_err();
        assert_eq!((error.line, error.column, error.length), (3, 8, 5));
        assert!(error.message.contains("into the braces of 'Coin'"), "{error}");
        let error = read("scene 2d\nentity Coin { position: }\nentity Coin { }").unwrap_err();
        assert_eq!(error.line, 2);
    }
}
