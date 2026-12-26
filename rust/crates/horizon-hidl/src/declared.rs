//! Files of data such as `keys.hor` and `settings.hor`, read without running anything.
//!
//! [`read_declarations`] takes `let keys = { … };` with texts, numbers, lists and objects written out. A call, a sum,
//! an `if` or a function is a mistake that says its place. The reader is the one of the language itself,
//! `hidl_syntax::data`, so such a file means here what `hidl check` and an editor say it means.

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
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (data, wrong) = read_declared(text, name);
    if let Some(first) = wrong.iter().min_by_key(|one| one.span.start) {
        return Err(at(text, first.span, first.message.clone()));
    }
    let Some(data) = data else { return Ok(Vec::new()) };
    let entries = object(text, &data.entries, false)?;
    // A file without the object around them has its parts beside each other.
    match data.kind_span.text(text) == Some(name) {
        true => Ok(vec![(name.to_owned(), Value::Object(entries))]),
        false => Ok(entries),
    }
}

/// `message` with the place of `span`.
pub(crate) fn at(text: &str, span: Span, message: String) -> DataError {
    let (line, column) = position(text, span.start);
    let length = span.text(text).and_then(|part| part.lines().next()).map_or(1, |part| part.chars().count().max(1));
    DataError { message, line, column, length }
}

fn object(text: &str, entries: &[Entry], has_names: bool) -> Result<Vec<(String, Value)>, DataError> {
    entries.iter().map(|entry| Ok((entry.key.to_string(), value(text, &entry.item, has_names)?))).collect()
}

/// `has_names` says that a name such as `ranged` can stand for a value and is a text then.
pub(crate) fn value(text: &str, item: &Item, has_names: bool) -> Result<Value, DataError> {
    let wrong = |message: String| Err(at(text, item.span, message));
    Ok(match &item.value {
        Written::Null => Value::Null,
        Written::Bool(is) => Value::Bool(*is),
        Written::Text(written) => Value::String(written.clone()),
        Written::Number(number) if !number.value().is_finite() => return wrong("This number is too large".to_owned()),
        Written::Number(number) if number.unit.is_empty() => Value::Number(number.value()),
        Written::Number(number) => match Unit::of(number.unit) {
            Some(unit) => Value::Measure(number.value(), unit),
            None => return wrong(format!("There is no unit '{}'", number.unit)),
        },
        Written::Vector(items) => {
            let number = |item: &Item| match item.value {
                Written::Number(number) if number.unit.is_empty() => Some(number.value() as f32).filter(|number| number.is_finite()),
                _ => None,
            };
            match items.iter().map(number).collect::<Option<Vec<f32>>>() {
                Some(numbers) if (2..=4).contains(&numbers.len()) => Value::Vector(numbers),
                _ => return wrong("A vector is made of two to four numbers".to_owned()),
            }
        }
        Written::List(items) => Value::Array(items.iter().map(|item| value(text, item, has_names)).collect::<Result<_, _>>()?),
        Written::Block(entries) => Value::Object(object(text, entries, has_names)?),
        Written::Name(name) if has_names => Value::String((*name).to_owned()),
        Written::Name(name) => return wrong(format!("A text stands in quotes, \"{name}\"")),
    })
}
