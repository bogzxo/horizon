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

use std::ops::Range;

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

/// Applies edits from source spans in one pass, keeping the bytes between them.
///
/// # Errors
/// The edits overlap or have a range outside the source or between the bytes of a character.
pub fn patch_source<T: AsRef<str>>(source: &str, mut edits: Vec<(Range<usize>, T)>) -> Result<String, &'static str> {
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    if edits.windows(2).any(|pair| pair[1].0.end > pair[0].0.start) {
        return Err("Conflicting edits at the same position");
    }
    if edits.iter().any(|(range, _)| source.get(range.clone()).is_none()) {
        return Err("An edit is outside the source");
    }
    let added: usize = edits.iter().map(|(_, text)| text.as_ref().len()).sum();
    let mut text = String::with_capacity(source.len() + added);
    let mut kept = 0;
    for (range, new) in edits.into_iter().rev() {
        text.push_str(&source[kept..range.start]);
        text.push_str(new.as_ref());
        kept = range.end;
    }
    text.push_str(&source[kept..]);
    Ok(text)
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
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (name, base, source) = preset_source(kind, text)?;
    let read = data::read(&source).map_err(|wrong| first(&source, wrong))?;
    let field = |entry: &Entry| Ok((entry.key.to_string(), value(&source, &entry.item)?));
    let fields = read.entries.iter().map(field).collect::<Result<_, DataError>>()?;
    Ok(Preset { name, base, fields })
}

/// The preset without its name or base. Its data still has the byte positions of the original.
fn preset_source(kind: PresetKind, text: &str) -> Result<(String, Option<String>, String), DataError> {
    use TokenKind::{Colon, Comment, Dot, Identifier, OpenCurly};
    let example = kind.example();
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
    Ok((name.text.clone(), base, data))
}

/// The text of a preset with another value for a field, `roughness` or `fog.density`, or without that field if there is no value. All
/// else stays as it is written, comments too. `value` is written as in HIDL, `0.5` or `"materials/moss.material.hor"`.
///
/// # Errors
/// The first thing in the text, or in what would come out, that is wrong.
pub fn set_preset_field(kind: PresetKind, text: &str, name: &str, value: Option<&str>) -> Result<String, DataError> {
    edit_preset(kind, text, |text, block| Some(change::field(text, block, name, value, true))).map(|new| new.unwrap_or_else(|| text.to_owned()))
}

/// Changes a field of one block in a preset list. Returns no text if the list or item is absent from this file.
///
/// # Errors
/// The first mistake in the preset or the edited text.
pub fn set_preset_list_field(kind: PresetKind, text: &str, list: &str, index: usize, name: &str, value: Option<&str>) -> Result<Option<String>, DataError> {
    edit_preset(kind, text, |text, root| {
        let (_, items) = preset_list(root, list)?;
        Some(change::field(text, change::Block::of(items.get(index)?)?, name, value, false))
    })
}

/// A change to the items of a preset list, in their written order.
pub enum PresetListEdit<'a> {
    Append(&'a str),
    Remove(usize),
    /// The new index is measured after taking the item out.
    Move { from: usize, to: usize },
}

/// Edits a list in place. Returns no text if this preset has no list of its own, or the index does not fit.
///
/// # Errors
/// The first mistake in the preset or the edited text.
pub fn edit_preset_list(kind: PresetKind, text: &str, name: &str, edit: PresetListEdit<'_>) -> Result<Option<String>, DataError> {
    edit_preset(kind, text, |text, root| {
        let (span, items) = preset_list(root, name)?;
        change::list(text, span, items, edit)
    })
}

fn preset_list<'a, 'src>(root: change::Block<'a, 'src>, name: &str) -> Option<(Span, &'a [Item<'src>])> {
    let (group, list) = name.split_once('.').unwrap_or(("", name));
    let block = if group.is_empty() { root } else { change::Block::of(root.field(group)?)? };
    let list = block.field(list)?;
    let Written::List(items) = &list.value else { return None };
    Some((list.span, items))
}

fn edit_preset(
    kind: PresetKind, original: &str, edit: impl FnOnce(&str, change::Block<'_, '_>) -> Option<String>,
) -> Result<Option<String>, DataError> {
    let text = original.strip_prefix('\u{feff}').unwrap_or(original);
    let (_, _, source) = preset_source(kind, text)?;
    let read = data::read(&source).map_err(|wrong| first(&source, wrong))?;
    for entry in &read.entries {
        value(&source, &entry.item)?;
    }
    let root = change::Block::new(read.span, &read.entries);
    let new = edit(text, root).map(|new| [&original[..original.len() - text.len()], &new].concat());
    if let Some(new) = &new {
        read_preset(kind, new)?;
    }
    Ok(new)
}

/// Changes a field of the object in `let declaration = { … };` and leaves the rest of the source in place.
///
/// # Errors
/// The first mistake in the declaration or the edited text.
pub fn set_declared_field(declaration: &str, original: &str, name: &str, value: &str) -> Result<String, DataError> {
    edit_declared_field(declaration, original, name, Some(value))
}

/// Removes a field from a declaration and preserves the rest of the source.
///
/// # Errors
/// The first mistake in the declaration or the edited text.
pub fn clear_declared_field(declaration: &str, original: &str, name: &str) -> Result<String, DataError> {
    edit_declared_field(declaration, original, name, None)
}

fn edit_declared_field(declaration: &str, original: &str, name: &str, value: Option<&str>) -> Result<String, DataError> {
    let text = original.strip_prefix('\u{feff}').unwrap_or(original);
    let (read, wrong) = data::read_declared(text, declaration);
    if !wrong.is_empty() {
        return Err(first(text, wrong));
    }
    let Some(read) = read.filter(|read| read.kind_span.text(text) == Some(declaration)) else {
        return Err(at(text, Span::default(), format!("Expected `let {declaration} = {{ … }};`")));
    };
    let root = change::Block::new(read.span, &read.entries);
    let new = change::field(text, root, name, value, false);
    crate::read_declarations(declaration, &new)?;
    Ok([&original[..original.len() - text.len()], &new].concat())
}

/// Changes to the text of a block that can be read.
mod change {
    use super::{Entry, Item, PresetListEdit, Span, TokenKind, Written, lex_lenient, patch_source};
    use std::ops::Range;

    /// A block from its `{` to its `}`, with what is in it.
    #[derive(Clone, Copy)]
    pub(super) struct Block<'a, 'src> {
        open: usize,
        close: usize,
        entries: &'a [Entry<'src>],
    }

    impl<'a, 'src> Block<'a, 'src> {
        pub(super) fn new(span: Span, entries: &'a [Entry<'src>]) -> Self {
            Self { open: span.start, close: span.end - 1, entries }
        }

        pub(super) fn of(item: &'a Item<'src>) -> Option<Self> {
            let Written::Block(entries) = &item.value else { return None };
            Some(Self::new(item.span, entries))
        }

        fn entry(self, key: &str) -> Option<&'a Entry<'src>> {
            self.entries.iter().rev().find(|entry| entry.key == key)
        }

        pub(super) fn field(self, key: &str) -> Option<&'a Item<'src>> {
            self.entry(key).map(|entry| &entry.item)
        }

        fn comma_after(self, text: &str, span: Span) -> Option<Range<usize>> {
            let end = self.entries.iter().find(|entry| entry.key_span.start > span.end).map_or(self.close, |next| next.key_span.start);
            comma_in(text, span.end..end)
        }
    }

    pub(super) fn field(text: &str, top: Block<'_, '_>, name: &str, value: Option<&str>, is_file: bool) -> String {
        let (group, field) = name.split_once('.').unwrap_or(("", name));
        let group_at = (!group.is_empty()).then(|| top.entry(group)).flatten();
        let within = if group.is_empty() { Some(top) } else { group_at.and_then(|entry| Block::of(&entry.item)) };
        let there = within.and_then(|block| block.entry(field));
        if let (Some(entry), Some(value)) = (there, value) {
            let range = entry.item.span.start..entry.item.span.end;
            return patch_source(text, vec![(range, value)]).expect("a parsed field has an editable span");
        }
        let mut new = text.to_owned();
        if let Some(block) = within {
            match (there, value) {
                // Keep a group that still has a comment in it.
                (Some(entry), None) => match group_at {
                    Some(group) if block.entries.len() == 1 && !has_comment(&text[block.open..=block.close]) => take_field_out(&mut new, top, group),
                    _ => take_field_out(&mut new, block, entry),
                },
                (None, Some(value)) => put_in(&mut new, block, &format!("{field}: {value}"), group.is_empty() && is_file),
                _ => {}
            }
        } else if let Some(value) = value {
            let value = format!("{{ {field}: {value} }}");
            if let Some(entry) = group_at {
                new.replace_range(entry.item.span.start..entry.item.span.end, &value);
            } else {
                put_in(&mut new, top, &format!("{group}: {value}"), true);
            }
        }
        new
    }

    fn has_comment(text: &str) -> bool {
        lex_lenient(text).into_iter().any(|token| token.kind == TokenKind::Comment)
    }

    fn comma_in(text: &str, span: Range<usize>) -> Option<Range<usize>> {
        let tail = &text[span.clone()];
        let token = lex_lenient(tail).into_iter().find(|token| token.kind != TokenKind::Comment)?;
        (&tail[token.range()] == ",").then(|| span.start + token.index..span.start + token.range().end)
    }

    pub(super) fn list(text: &str, span: Span, items: &[Item<'_>], edit: PresetListEdit<'_>) -> Option<String> {
        let mut new = text.to_owned();
        let close = span.end - 1;
        match edit {
            PresetListEdit::Append(item) => {
                let last = items.last().map(|item| item.span);
                put_after(&mut new, span.start, close, last, item, false);
            }
            PresetListEdit::Remove(at) => {
                let item = items.get(at)?.span;
                let end = items.get(at + 1).map_or(close, |next| next.span.start);
                let comma = comma_in(text, item.end..end);
                take_out(&mut new, item, comma);
            }
            PresetListEdit::Move { from, to } => {
                items.get(from)?;
                items.get(to)?;
                let mut order: Vec<_> = items.iter().map(|item| item.span).collect();
                let moved = order.remove(from);
                order.insert(to, moved);
                let edits = items.iter().zip(order).filter(|(item, source)| item.span != *source).map(|(item, source)| {
                    (item.span.start..item.span.end, &text[source.start..source.end])
                }).collect();
                new = patch_source(text, edits).ok()?;
            }
        }
        Some(new)
    }

    /// Behind the last entry: in a line of its own if the block has more than one, and always in the block of the file.
    fn put_in(text: &mut String, block: Block<'_, '_>, entry: &str, is_file: bool) {
        let last = block.entries.last().map(|entry| Span { start: entry.key_span.start, end: entry.item.span.end });
        put_after(text, block.open, block.close, last, entry, is_file);
    }

    fn put_after(text: &mut String, open: usize, close: usize, last: Option<Span>, entry: &str, is_file: bool) {
        let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let start_of = |at: usize| text[..at].rfind('\n').map_or(0, |end| end + 1);
        let blanks = |at: usize| text[start_of(at)..].chars().take_while(|letter| matches!(letter, ' ' | '\t')).collect::<String>();
        let last_comma = last.and_then(|last| comma_in(text, last.end..close));
        let comma = last.filter(|_| last_comma.is_none()).map(|last| last.end);
        if !is_file && !text[open..close].contains('\n') {
            match last {
                Some(last) => text.insert_str(last_comma.map_or(last.end, |comma| comma.end), &format!("{} {entry}", if comma.is_some() { "," } else { "" })),
                None if text[open + 1..close].trim().is_empty() => text.replace_range(open + 1..close, &format!(" {entry} ")),
                None => text.insert_str(close, &format!("{entry} ")),
            }
            return;
        }
        let has_own_line = |at: usize| text[start_of(at)..at].trim().is_empty();
        let step = last.filter(|last| has_own_line(last.start)).map_or_else(|| blanks(open) + "    ", |last| blanks(last.start));
        if has_own_line(close) {
            let end = start_of(close);
            text.insert_str(end, &format!("{step}{entry},{line}"));
        } else {
            let (end, before) = (text[..close].trim_end().len(), blanks(open));
            text.replace_range(end..close, &format!("{line}{step}{entry},{line}{before}"));
        }
        if let Some(at) = comma {
            text.insert(at, ',');
        }
    }

    /// With its comma, and with its line if nothing else is on it.
    fn take_field_out(text: &mut String, block: Block<'_, '_>, entry: &Entry<'_>) {
        let comma = block.comma_after(text, entry.item.span);
        take_out(text, Span { start: entry.key_span.start, end: entry.item.span.end }, comma);
    }

    fn take_out(text: &mut String, item: Span, comma: Option<Range<usize>>) {
        let start = item.start;
        let end = comma.as_ref().map_or(item.end, |comma| comma.end);
        let start_of_line = text[..start].rfind('\n').map_or(0, |at| at + 1);
        let rest = text[end..].find('\n').map(|at| end + at + 1);
        if let Some(comma) = comma.filter(|comma| has_comment(&text[item.end..comma.start])) {
            text.replace_range(comma, "");
            text.replace_range(start..item.end, "");
            return;
        }
        match rest {
            Some(next) if text[start_of_line..start].trim().is_empty() && text[end..next].trim().is_empty() => text.replace_range(start_of_line..next, ""),
            _ => {
                let blanks = if text[start_of_line..start].trim().is_empty() { 0 } else { text[end..].chars().take_while(|letter| *letter == ' ').count() };
                text.replace_range(start..end + blanks, "");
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
        assert_eq!(set(text, "roughness", None), text.replace("roughness: 0.2,", ""));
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
    fn source_edits_keep_comments_order_and_line_endings() {
        let garment = "\u{feff}// wool\r\nlet garment = {\r\n\tmodel: \"coat.glb\",\r\n\tsupport: { arms: 0.250, /* fit */ chest: 1 },\r\n\r\n\tslot: \"outer\"\r\n};\r\n";
        assert_eq!(set_declared_field("garment", garment, "support.arms", "0.5").unwrap(), garment.replace("0.250", "0.5"));
        let material = "material Worn {\n  // Keep the list in this order.\n  wear: { effects: [\n    { opacity: 0.20, /* dirt */ effect: dust },\n    { amount: 0.300, effect: scratches }, // sleeve\n  ] },\n  roughness: 0.8,\n}\n";
        let edit = |at, field, value| set_preset_list_field(PresetKind::Material, material, "wear.effects", at, field, value).unwrap();
        assert_eq!(edit(1, "amount", Some("0.75")).unwrap(), material.replace("0.300", "0.75"));
        assert_eq!(edit(0, "opacity", None).unwrap(), material.replace("opacity: 0.20, ", ""));
        assert_eq!(edit(2, "amount", Some("0.75")), None);

        let list = |edit| edit_preset_list(PresetKind::Material, material, "wear.effects", edit).unwrap().unwrap();
        let added = list(PresetListEdit::Append("{ effect: stains }"));
        assert_eq!(added, material.replace(" // sleeve\n", " // sleeve\n    { effect: stains },\n"));
        assert_eq!(list(PresetListEdit::Remove(0)), material.replace("    { opacity: 0.20, /* dirt */ effect: dust },\n", ""));
        let moved = list(PresetListEdit::Move { from: 1, to: 0 });
        assert_eq!(moved, material.replace("{ opacity: 0.20, /* dirt */ effect: dust },\n    { amount: 0.300, effect: scratches }",
            "{ amount: 0.300, effect: scratches },\n    { opacity: 0.20, /* dirt */ effect: dust }"));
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
