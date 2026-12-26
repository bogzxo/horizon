//! A whole `.hor` file written out, the way every program that keeps a file of HIDL writes it.
//!
//! [`HidlDocument`] is the comments at the top of a file, its `#define`s and its declarations; [`HidlObject`] is an
//! object whose keys can have a comment over them, and objects of the same kind inside it. What goes over several
//! lines has a comma after its last item as well, so a key added at the end of an object is one new line in a diff
//! and not two. Short lists of plain values go on one line.
//!
//! [`write_styled`] is the writer these use. It is the C# `HIDLWriter`, where [`crate::write_value`] is the plainer
//! text this crate has always written (a comma after every entry, every list a line an item) and stays so.

use crate::{
    Error, Value,
    writer::{append_text, format_number, is_identifier},
};

const INDENT: &str = "    ";
/// How long a list may be on one line before it goes one item a line.
const SHORT_LIST: usize = 72;
/// Deeper than any data anyone would write by hand, so getting here means a value that contains itself.
const MAX_DEPTH: usize = 4_096;

/// A value as source text, with a comma after the last item of every object and list that goes over several lines
/// when `trailing_commas` says so, and a short list of plain values on a line. `None` when the value is nested past
/// what is written (64 levels).
pub fn write_styled(value: &Value, trailing_commas: bool) -> Option<String> {
    let mut out = String::new();
    append(&mut out, value, 0, trailing_commas)?;
    Some(out)
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str(INDENT);
    }
}

fn append_key(out: &mut String, key: &str) {
    if is_identifier(key) {
        out.push_str(key);
    } else {
        append_text(out, key);
    }
}

fn append(out: &mut String, value: &Value, depth: usize, trailing: bool) -> Option<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&format_number(*n)),
        Value::Measure(n, _) if !n.is_finite() => out.push_str("null"),
        Value::Measure(n, unit) => {
            out.push_str(&format_number(*n));
            out.push_str(unit.ending());
        }
        Value::String(s) => append_text(out, s),
        Value::Vector(v) => append_vector(out, v),
        Value::Object(entries) => {
            if depth >= MAX_DEPTH {
                return None;
            }
            let entries: Vec<&(String, Value)> = entries
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Function(_)))
                .collect();
            if entries.is_empty() {
                out.push_str("{}");
                return Some(());
            }
            out.push_str("{\n");
            for (key, item) in entries {
                indent(out, depth + 1);
                append_key(out, key);
                out.push_str(": ");
                append(out, item, depth + 1, trailing)?;
                out.push_str(",\n");
            }
            // Commas go between properties, and after the last one too only when asked, so the last loses its own
            if !trailing {
                out.truncate(out.len() - 2);
                out.push('\n');
            }
            indent(out, depth);
            out.push('}');
        }
        Value::Array(items) => {
            if depth >= MAX_DEPTH {
                return None;
            }
            let items: Vec<&Value> = items
                .iter()
                .filter(|i| !matches!(i, Value::Function(_)))
                .collect();
            if items.is_empty() {
                out.push_str("[]");
                return Some(());
            }
            if items
                .iter()
                .all(|i| !matches!(i, Value::Object(_) | Value::Array(_)))
            {
                let mut line = String::from("[");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        line.push_str(", ");
                    }
                    append(&mut line, item, depth + 1, trailing)?;
                }
                line.push(']');
                if line.chars().count() <= SHORT_LIST {
                    out.push_str(&line);
                    return Some(());
                }
            }
            out.push_str("[\n");
            for item in items {
                indent(out, depth + 1);
                append(out, item, depth + 1, trailing)?;
                out.push_str(",\n");
            }
            if !trailing {
                out.truncate(out.len() - 2);
                out.push('\n');
            }
            indent(out, depth);
            out.push(']');
        }
        Value::Function(f) => {
            out.push_str("func");
            if let Some(name) = &f.name {
                out.push(' ');
                out.push_str(name);
            }
            out.push('(');
            out.push_str(&f.params.join(", "));
            out.push_str(") { /*...*/ }");
        }
    }
    Some(())
}

fn append_vector(out: &mut String, components: &[f32]) {
    out.push('(');
    for (i, n) in components.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format_number(shortest(*n)));
    }
    out.push(')');
}

/// A single-precision number as the double that prints the way the single does (0.1, not 0.10000000149011612).
pub(crate) fn shortest(n: f32) -> f64 {
    format!("{n}").parse().unwrap_or_else(|_| f64::from(n))
}

/// What a key of a [`HidlObject`] holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A plain value, its comments (it has none) written as it is.
    Value(Value),
    /// An object with comments over its keys.
    Object(HidlObject),
    /// A list of objects with comments.
    Objects(Vec<HidlObject>),
}

impl Item {
    /// The plain value, the comments gone.
    pub fn to_value(&self) -> Value {
        match self {
            Item::Value(v) => v.clone(),
            Item::Object(o) => o.to_value(),
            Item::Objects(items) => Value::Array(items.iter().map(HidlObject::to_value).collect()),
        }
    }

    fn append(&self, out: &mut String, depth: usize) -> Option<()> {
        match self {
            Item::Value(v) => append(out, v, depth, true),
            Item::Object(o) => o.append(out, depth),
            Item::Objects(items) => {
                if depth >= MAX_DEPTH {
                    return None;
                }
                if items.is_empty() {
                    out.push_str("[]");
                    return Some(());
                }
                out.push_str("[\n");
                for item in items {
                    indent(out, depth + 1);
                    item.append(out, depth + 1)?;
                    out.push_str(",\n");
                }
                indent(out, depth);
                out.push(']');
                Some(())
            }
        }
    }
}

macro_rules! item_from {
    ($($ty:ty => |$v:ident| $body:expr),* $(,)?) => {
        $(impl From<$ty> for Item {
            fn from($v: $ty) -> Item {
                $body
            }
        })*
    };
}

item_from! {
    Value => |v| Item::Value(v),
    HidlObject => |v| Item::Object(v),
    Vec<HidlObject> => |v| Item::Objects(v),
    &str => |v| Item::Value(Value::String(v.to_string())),
    String => |v| Item::Value(Value::String(v)),
    f32 => |v| Item::Value(Value::Number(shortest(v))),
    f64 => |v| Item::Value(Value::Number(v)),
    i32 => |v| Item::Value(Value::Number(f64::from(v))),
    bool => |v| Item::Value(Value::Bool(v)),
    Vec<String> => |v| Item::Value(Value::Array(v.into_iter().map(Value::String).collect::<Vec<_>>().into())),
}

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Key {
        key: String,
        item: Item,
        comment: Option<String>,
    },
    /// A comment on a line of its own with no key under it.
    Note(String),
}

/// An object written in the order its keys were added, any of them with a comment over it, and objects of the same
/// kind inside it. Turned into a plain [`Value::Object`] with [`to_value`](HidlObject::to_value) for a program that
/// wants the values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HidlObject {
    entries: Vec<Entry>,
}

impl HidlObject {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many keys it has (a note is not one).
    pub fn len(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e, Entry::Key { .. }))
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A key and its value. Adding a key again replaces it (and moves it to the end, as C# does).
    pub fn add(self, key: &str, value: impl Into<Item>) -> Self {
        self.put(key, value.into(), None)
    }

    /// A key and its value with a comment over it, a line of the text a line of comment.
    pub fn add_noted(self, key: &str, value: impl Into<Item>, comment: &str) -> Self {
        self.put(key, value.into(), Some(comment.to_string()))
    }

    /// A comment on a line of its own with no key under it, an example to copy in a file that starts empty.
    pub fn note(mut self, comment: &str) -> Self {
        self.entries.push(Entry::Note(comment.to_string()));
        self
    }

    pub(crate) fn put(mut self, key: &str, item: Item, comment: Option<String>) -> Self {
        self.entries
            .retain(|e| !matches!(e, Entry::Key { key: k, .. } if k == key));
        self.entries.push(Entry::Key {
            key: key.to_string(),
            item,
            comment: comment.filter(|c| !c.is_empty()),
        });
        self
    }

    /// The plain object, the comments gone.
    pub fn to_value(&self) -> Value {
        Value::Object(
            self.entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Key { key, item, .. } => Some((key.clone(), item.to_value())),
                    Entry::Note(_) => None,
                })
                .collect(),
        )
    }

    fn append(&self, out: &mut String, depth: usize) -> Option<()> {
        if depth >= MAX_DEPTH {
            return None;
        }
        if self.entries.is_empty() {
            out.push_str("{}");
            return Some(());
        }
        out.push_str("{\n");
        for entry in &self.entries {
            match entry {
                Entry::Note(comment) => append_comment(out, comment, depth + 1),
                Entry::Key { key, item, comment } => {
                    if let Some(comment) = comment {
                        append_comment(out, comment, depth + 1);
                    }
                    indent(out, depth + 1);
                    append_key(out, key);
                    out.push_str(": ");
                    item.append(out, depth + 1)?;
                    // A comma after every key, the last too, so a key added or taken away is a line of its own
                    out.push_str(",\n");
                }
            }
        }
        indent(out, depth);
        out.push('}');
        Some(())
    }
}

fn append_comment(out: &mut String, comment: &str, depth: usize) {
    for line in comment.replace("\r\n", "\n").split('\n') {
        indent(out, depth);
        out.push_str("// ");
        out.push_str(line);
        out.push('\n');
    }
}

struct Declaration {
    name: String,
    item: Item,
    comment: Option<String>,
    constant: bool,
}

/// A whole `.hor` file: the comments at its top, its defines, and its declarations.
///
/// ```
/// use horizon_hidl::{HidlDocument, HidlObject};
/// let text = HidlDocument::new()
///     .comment("The terminal's settings.")
///     .define("dusk", None)
///     .declare(
///         "settings",
///         HidlObject::new().add_noted("theme", "horizon", "Which theme."),
///         None,
///     )
///     .write()
///     .unwrap();
/// assert!(text.starts_with("// The terminal's settings.\n#define dusk\n\nlet settings = {\n"));
/// ```
#[derive(Default)]
pub struct HidlDocument {
    comments: Vec<String>,
    defines: Vec<(String, Option<String>)>,
    declarations: Vec<Declaration>,
}

impl HidlDocument {
    pub fn new() -> Self {
        Self::default()
    }

    /// Comment lines at the top of the file, a line of the text a line of comment.
    pub fn comment(mut self, text: &str) -> Self {
        self.comments
            .extend(text.replace("\r\n", "\n").split('\n').map(str::to_string));
        self
    }

    /// A `#define` under the comments, how a file says what it is (`#define layout`, `#define dusk`).
    pub fn define(mut self, name: &str, value: Option<&str>) -> Self {
        self.defines
            .push((name.to_string(), value.map(str::to_string)));
        self
    }

    /// A `let` declaration of a value or an object with comments over its keys.
    pub fn declare(self, name: &str, value: impl Into<Item>, comment: Option<&str>) -> Self {
        self.declaration(name, value.into(), comment, false)
    }

    /// A `const` declaration.
    pub fn declare_const(self, name: &str, value: impl Into<Item>, comment: Option<&str>) -> Self {
        self.declaration(name, value.into(), comment, true)
    }

    fn declaration(
        mut self,
        name: &str,
        item: Item,
        comment: Option<&str>,
        constant: bool,
    ) -> Self {
        self.declarations.push(Declaration {
            name: name.to_string(),
            item,
            comment: comment.map(str::to_string),
            constant,
        });
        self
    }

    /// The file's text. An error when a declaration's name isn't one a variable can have, or a value is nested
    /// deeper than is written.
    pub fn write(&self) -> Result<String, Error> {
        let mut out = String::new();
        for line in &self.comments {
            out.push_str("//");
            if !line.is_empty() {
                out.push(' ');
            }
            out.push_str(line);
            out.push('\n');
        }
        for (name, value) in &self.defines {
            out.push_str("#define ");
            out.push_str(name);
            if let Some(value) = value {
                out.push(' ');
                out.push_str(value);
            }
            out.push('\n');
        }
        if !self.comments.is_empty() || !self.defines.is_empty() {
            out.push('\n');
        }
        for (i, declaration) in self.declarations.iter().enumerate() {
            if !is_identifier(&declaration.name) {
                return Err(Error::new(
                    format!("'{}' isn't a name a variable can have.", declaration.name),
                    0,
                    0,
                ));
            }
            if i > 0 {
                out.push('\n');
            }
            if let Some(comment) = &declaration.comment {
                append_comment(&mut out, comment, 0);
            }
            out.push_str(if declaration.constant {
                "const "
            } else {
                "let "
            });
            out.push_str(&declaration.name);
            out.push_str(" = ");
            if declaration.item.append(&mut out, 0).is_none() {
                return Err(Error::new(
                    format!("'{}' is nested too deeply to be written.", declaration.name),
                    0,
                    0,
                ));
            }
            out.push_str(";\n");
        }
        Ok(out)
    }
}
