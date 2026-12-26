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
    declared::{at, value as value_of},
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Unit;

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
        assert!(error.message.contains("Put it below 'Coin'"), "{error}");
        let error = read("scene 2d\nentity Coin { position: }\nentity Coin { }").unwrap_err();
        assert_eq!(error.line, 2);
    }
}
