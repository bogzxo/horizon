//! Where in the source things were written, for an editor that changes a value in the file it came from.
//!
//! A runtime made [`with_source_map`](crate::Runtime::with_source_map) keeps, for what a program declared, where
//! each name, each key of an object and each item of a list was written, the span of the value after it, whether
//! that value was a plain literal an editor can write over, and the `@doc` comment above it. Includes record the
//! file they came from. Spreading copies the places (`{ ...base, a: 1 }` keeps where `base`'s keys were).
//!
//! Objects and lists are found by identity, not by what they hold, so an object the script has since copied is a new
//! object with no places except those spreading carried over. Places of a list are by position when it was made:
//! a list changed afterwards (`push`, `remove`) keeps the places of the items it had, in the order it had them.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

use crate::{
    ast::{Site, Span},
    value::{Items, Table, V},
};

/// A stretch of the source, 1-based lines and columns, the end just past the last character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceSpan {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

impl From<Span> for SourceSpan {
    fn from(s: Span) -> Self {
        SourceSpan {
            line: s.line as usize,
            column: s.column as usize,
            end_line: s.end_line as usize,
            end_column: s.end_column as usize,
        }
    }
}

/// Where something was written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceLocation {
    /// The file it is in: the name the runtime has (`with_source_name`), or the path an `include` resolved to.
    pub file: Option<String>,
    /// The name (a variable's, an object's key), or the first token of a list item.
    pub span: SourceSpan,
    /// The value written for it, where there is one written (`{ name }` has none).
    pub value: SourceSpan,
    /// Whether the value is a plain literal (a number, a text, a boolean, null, a vector of them) that can be
    /// replaced by writing another one.
    pub literal: bool,
    /// The `@doc` (or `@comment`) text above it.
    pub doc: Option<String>,
}

/// One step into a value, for [`Runtime::locate`](crate::Runtime::locate).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(String),
    Index(usize),
}

pub(crate) type Place = Rc<SourceLocation>;

/// Compacts the tables once this many are kept, then again when they have doubled.
const PRUNE_FROM: usize = 1024;

#[derive(Default)]
pub(crate) struct SourceMap {
    declarations: HashMap<String, Place>,
    objects: HashMap<usize, (Weak<RefCell<Table>>, HashMap<String, Place>)>,
    lists: HashMap<usize, (Weak<RefCell<Items>>, Vec<Option<Place>>)>,
    prune_at: usize,
}

impl SourceMap {
    pub fn new() -> Self {
        SourceMap {
            prune_at: PRUNE_FROM,
            ..SourceMap::default()
        }
    }

    pub fn clear(&mut self) {
        *self = SourceMap::new();
    }

    /// The place for something a `Site` says, in `file`.
    pub fn place(&self, file: Option<&str>, name: Span, site: &Site) -> Place {
        Rc::new(SourceLocation {
            file: file.map(str::to_string),
            span: name.into(),
            value: site.value.into(),
            literal: site.literal,
            doc: site.doc.clone(),
        })
    }

    pub fn declare(&mut self, name: &str, place: Place) {
        self.declarations.insert(name.to_string(), place);
    }

    pub fn declaration(&self, name: &str) -> Option<&Place> {
        self.declarations.get(name)
    }

    pub fn record_object(&mut self, object: &Rc<RefCell<Table>>, places: HashMap<String, Place>) {
        self.prune();
        if places.is_empty() {
            return;
        }
        self.objects
            .insert(Rc::as_ptr(object) as usize, (Rc::downgrade(object), places));
    }

    pub fn record_list(&mut self, list: &Rc<RefCell<Items>>, places: Vec<Option<Place>>) {
        self.prune();
        if places.iter().all(Option::is_none) {
            return;
        }
        self.lists
            .insert(Rc::as_ptr(list) as usize, (Rc::downgrade(list), places));
    }

    pub fn object_places(&self, object: &Rc<RefCell<Table>>) -> Option<&HashMap<String, Place>> {
        self.objects
            .get(&(Rc::as_ptr(object) as usize))
            .map(|(_, places)| places)
    }

    pub fn list_places(&self, list: &Rc<RefCell<Items>>) -> Option<&Vec<Option<Place>>> {
        self.lists
            .get(&(Rc::as_ptr(list) as usize))
            .map(|(_, places)| places)
    }

    /// Where the thing at the end of `path` in `value` was written. The weak handles keep an object's allocation
    /// (not what it held) until pruned, so an address found here is never another object's.
    pub fn locate(&self, root: &V, path: &[Step]) -> Option<Place> {
        let mut current = root.clone();
        let mut found = None;
        for step in path {
            match (&current, step) {
                (V::Obj(object), Step::Key(key)) => {
                    found = self.object_places(object)?.get(key).cloned();
                    let next = object.borrow().get(key)?.clone();
                    current = next;
                }
                (V::List(list), Step::Index(index)) => {
                    found = self.list_places(list)?.get(*index).cloned().flatten();
                    let next = list.borrow().get(*index)?.clone();
                    current = next;
                }
                _ => return None,
            }
        }
        found
    }

    /// Lets go of what is no longer there, so a program that makes objects forever doesn't grow this forever.
    fn prune(&mut self) {
        if self.objects.len() + self.lists.len() < self.prune_at {
            return;
        }
        self.objects.retain(|_, (weak, _)| weak.strong_count() > 0);
        self.lists.retain(|_, (weak, _)| weak.strong_count() > 0);
        self.prune_at = (self.objects.len() + self.lists.len()).max(PRUNE_FROM) * 2;
    }
}

/// What went wrong and where, with how many characters the offending token covers, for an editor to underline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The message, without the `in 'file':` an include puts in front of an [`Error`](crate::Error)'s.
    pub message: String,
    /// The file it was in, the innermost one: an included file, or the runtime's source name.
    pub file: Option<String>,
    pub line: usize,
    pub column: usize,
    /// At least 1.
    pub length: usize,
}

/// The diagnostic for an error in `file`, whose text is `text`.
pub(crate) fn diagnostic_of(error: &crate::Error, file: Option<String>, text: &str) -> Diagnostic {
    let message = match &file {
        Some(file) => error
            .message
            .strip_prefix(&format!("in '{file}': "))
            .unwrap_or(&error.message),
        None => &error.message,
    };
    Diagnostic {
        message: message.to_string(),
        file,
        line: error.line,
        column: error.column,
        length: token_length(text, error.line, error.column),
    }
}

/// How many characters the token that starts at `column` of `line` takes, from the text it was found in.
pub(crate) fn token_length(text: &str, line: usize, column: usize) -> usize {
    let Some(row) = line.checked_sub(1).and_then(|l| text.lines().nth(l)) else {
        return 1;
    };
    let chars: Vec<char> = row.chars().collect();
    let Some(start) = column.checked_sub(1).filter(|c| *c < chars.len()) else {
        return 1;
    };
    let c = chars[start];
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let end = if word(c) {
        let mut end = start;
        while end < chars.len() && (word(chars[end]) || (c.is_ascii_digit() && chars[end] == '.')) {
            end += 1;
        }
        end
    } else if c == '"' || c == '\'' || c == '`' {
        let mut end = start + 1;
        while end < chars.len() && chars[end] != c {
            end += if chars[end] == '\\' { 2 } else { 1 };
        }
        (end + 1).min(chars.len())
    } else if c.is_whitespace() {
        start + 1
    } else {
        // An operator of two characters (==, =>, ??, ...) is one token
        let pair: String = chars[start..(start + 2).min(chars.len())].iter().collect();
        if matches!(
            pair.as_str(),
            "==" | "!="
                | "<="
                | ">="
                | "&&"
                | "||"
                | "??"
                | "?."
                | "=>"
                | "+="
                | "-="
                | "*="
                | "/="
                | "..."
        ) {
            start + 2
        } else {
            start + 1
        }
    };
    (end - start).max(1)
}
