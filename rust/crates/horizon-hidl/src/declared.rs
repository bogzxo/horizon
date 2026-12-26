//! Files of data such as `keys.hor` and `settings.hor`, read without running anything.
//!
//! [`read_declarations`] takes `let keys = { … };` with texts, numbers, lists and objects written out. A call, a sum,
//! an `if` or a function is a mistake that says its place. The reader is the one of the language itself,
//! `hidl_syntax::data`, so such a file means here what `hidl check` and an editor say it means.
//!
//! [`read_some_declarations`] gives what can be read of a file that has a mistake. It is for whoever has to start with
//! the file. Whoever writes a file needs all of it, or something would be lost.

use hidl_syntax::{
    Span,
    data::{Entry, Item, Value as Written, read_declared},
};

use crate::{DataError, Unit, Value, data::position};

/// Every `let` of a file of data with its value, such as `[("keys", …)]`.
///
/// `name` is the one the file is about, and nothing else may stand beside it. A file without it may have several
/// others, and only who reads the file knows whether that is right. A file with nothing in it has none. The lines with
/// `#define` that a file may begin with say nothing.
///
/// # Errors
/// The first thing in the file that isn't data, with its place. Nothing of such a file is given.
pub fn read_declarations(name: &str, text: &str) -> Result<Vec<(String, Value)>, DataError> {
    match read_some_declarations(name, text) {
        (_, Some(first)) => Err(first),
        (declared, None) => Ok(declared),
    }
}

/// [`read_declarations`] for a file that may have mistakes: what can be read of it, and the first mistake if there is
/// one.
///
/// What isn't data costs its own entry. Behind a wrong bracket or comma nothing is taken, since it could stand in the
/// wrong object. Of a key that stands twice the later one counts, and two objects of one name are put together.
pub fn read_some_declarations(name: &str, text: &str) -> (Vec<(String, Value)>, Option<DataError>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (data, wrong) = read_declared(text, name);
    let mut wrong: Vec<DataError> = wrong.into_iter().map(|one| at(text, one.span, one.message)).collect();
    let declared = data.map_or_else(Vec::new, |data| {
        let entries = object(text, &data.entries, &mut wrong);
        // A file without the object around them has its parts beside each other.
        match data.kind_span.text(text) == Some(name) {
            true => vec![(name.to_owned(), Value::Object(entries))],
            false => entries,
        }
    });
    (declared, wrong.into_iter().min_by_key(|one| (one.line, one.column)))
}

fn at(text: &str, span: Span, message: String) -> DataError {
    let (line, column) = position(text, span.start);
    let length = span.text(text).and_then(|part| part.lines().next()).map_or(1, |part| part.chars().count().max(1));
    DataError { message, line, column, length }
}

/// The entries that can be read. A mistake in another one is put with the `wrong` ones.
fn object(text: &str, entries: &[Entry], wrong: &mut Vec<DataError>) -> Vec<(String, Value)> {
    let mut read = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(value) = value(text, &entry.item, wrong) {
            put(&mut read, entry.key.to_string(), value);
        }
    }
    read
}

/// Where `key` stands already, that it stands twice has been said. Nothing of either is lost where both can count.
fn put(entries: &mut Vec<(String, Value)>, key: String, value: Value) {
    match (entries.iter_mut().find(|(known, _)| *known == key).map(|(_, before)| before), value) {
        (Some(Value::Object(before)), Value::Object(more)) => more.into_iter().for_each(|(key, value)| put(before, key, value)),
        (Some(before), value) => *before = value,
        (None, value) => entries.push((key, value)),
    }
}

/// A list that lacks one of its values would say something else, so it is read as a whole or not at all.
fn list(text: &str, items: &[Item], wrong: &mut Vec<DataError>) -> Option<Vec<Value>> {
    let read: Vec<Value> = items.iter().filter_map(|item| value(text, item, wrong)).collect();
    (read.len() == items.len()).then_some(read)
}

fn value(text: &str, item: &Item, mistakes: &mut Vec<DataError>) -> Option<Value> {
    let mut wrong = |message: String| {
        mistakes.push(at(text, item.span, message));
        None
    };
    Some(match &item.value {
        Written::Null => Value::Null,
        Written::Bool(is) => Value::Bool(*is),
        Written::Text(written) => Value::String(written.clone()),
        Written::Number(number) if number.unit.is_empty() => Value::Number(number.value()),
        Written::Number(number) => match Unit::of(number.unit) {
            Some(unit) => Value::Measure(number.value(), unit),
            None => return wrong(format!("There is no unit '{}'", number.unit)),
        },
        Written::Vector(items) => {
            let number = |item: &Item| match item.value {
                Written::Number(number) if number.unit.is_empty() => Some(number.value() as f32),
                _ => None,
            };
            match items.iter().map(number).collect::<Option<Vec<f32>>>() {
                Some(numbers) if (2..=4).contains(&numbers.len()) => Value::Vector(numbers),
                _ => return wrong("A vector is made of two to four numbers".to_owned()),
            }
        }
        Written::List(items) => Value::Array(list(text, items, mistakes)?),
        Written::Block(entries) => Value::Object(object(text, entries, mistakes)),
        Written::Name(name) => return wrong(format!("A text stands in quotes, \"{name}\"")),
    })
}
