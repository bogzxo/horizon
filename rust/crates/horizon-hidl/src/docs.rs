//! Documentation comments.
//!
//! A comment that starts with `@doc` (or `@comment`) documents the declaration, key or function under it, or the one
//! at the start of the line it ends. More than one in a row are one documentation, a plain comment between them and
//! what they document is fine and a blank line isn't. [`read_docs`] lists every documented name of a file without
//! running it, which is what an editor indexing a workspace wants.

use std::collections::{HashMap, HashSet};

use crate::{
    Error,
    lexer::{Comment, Tok, Token, is_keyword, lex},
    preprocess,
};

/// A documented name of a file, what it says about itself and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocEntry {
    pub name: String,
    pub doc: String,
    pub line: usize,
    pub column: usize,
}

/// Which lines of a file have documentation, code, or only a comment on them, to find what documents what.
pub(crate) struct Lines {
    docs: HashMap<u32, String>,
    code: HashSet<u32>,
    comments: HashSet<u32>,
}

impl Lines {
    /// `None` when no comment is documentation, which is nearly every file and needs nothing worked out.
    pub fn of(tokens: &[Token], comments: &[Comment]) -> Option<Lines> {
        let mut docs: HashMap<u32, String> = HashMap::new();
        for comment in comments {
            if let Some(doc) = &comment.doc {
                docs.entry(comment.line)
                    .and_modify(|had| {
                        had.push(' ');
                        had.push_str(doc);
                    })
                    .or_insert_with(|| doc.clone());
            }
        }
        if docs.is_empty() {
            return None;
        }
        Some(Lines {
            docs,
            comments: comments.iter().map(|c| c.line).collect(),
            code: tokens
                .iter()
                .filter(|t| t.tok != Tok::Eof)
                .map(|t| t.pos.line)
                .collect(),
        })
    }

    /// The documentation of what is on a line: the doc comments over it (plain comments between are fine, a blank
    /// line or a line of code ends it) and the one at the end of it.
    pub fn for_line(&self, line: u32) -> Option<String> {
        let mut found: Vec<&str> = Vec::new();
        let mut above = line;
        while above > 1 {
            above -= 1;
            if self.code.contains(&above) {
                break;
            }
            if let Some(doc) = self.docs.get(&above) {
                found.insert(0, doc);
            } else if !self.comments.contains(&above) {
                break;
            }
        }
        if self.code.contains(&line)
            && let Some(trailing) = self.docs.get(&line)
        {
            found.push(trailing);
        }
        if found.is_empty() {
            None
        } else {
            Some(found.join(" "))
        }
    }
}

/// Every documented name of a source text: a `let`, a `const`, a `func`, or a key of an object, by the tokens alone.
/// Directives are applied with nothing defined first, so what is in a branch that is left out has no entries.
pub fn read_docs(source: &str) -> Result<Vec<DocEntry>, Error> {
    let processed = preprocess::process(source, &mut std::collections::BTreeMap::new())?;
    let lexed = lex(&processed, 1, 1, true)?;
    let Some(lines) = Lines::of(&lexed.tokens, &lexed.comments) else {
        return Ok(Vec::new());
    };
    let tokens = &lexed.tokens;
    let mut found = Vec::new();
    let mut add = |token: &Token, name: &str, doc: String| {
        found.push(DocEntry {
            name: name.to_string(),
            doc,
            line: token.pos.line as usize,
            column: token.pos.column as usize,
        });
    };
    for i in 0..tokens.len().saturating_sub(1) {
        let (token, next) = (&tokens[i], &tokens[i + 1]);
        let word = |t: &Token| match &t.tok {
            Tok::Word(w) => Some(w.clone()),
            _ => None,
        };
        let is_let = matches!(&token.tok, Tok::Word(w) if w == "let" || w == "const");
        // let { a, b } = thing, every name of it documented by what is over the let
        if is_let && matches!(next.tok, Tok::Sym("{" | "[")) {
            let close = if next.tok == Tok::Sym("{") { "}" } else { "]" };
            if let Some(over) = lines.for_line(token.pos.line) {
                for declared in &tokens[i + 2..] {
                    if declared.tok == Tok::Sym(close) || declared.tok == Tok::Eof {
                        break;
                    }
                    if let Some(name) = word(declared).filter(|n| !is_keyword(n)) {
                        add(declared, &name, over.clone());
                    }
                }
            }
            continue;
        }
        let named = match &token.tok {
            Tok::Word(w) if w == "let" || w == "const" || w == "func" => {
                word(next).filter(|n| !is_keyword(n)).map(|n| (next, n))
            }
            Tok::Word(w)
                if next.tok == Tok::Sym(":")
                    && (i == 0 || !matches!(&tokens[i - 1].tok, Tok::Sym("?") | Tok::Word(_))) =>
            {
                Some((token, w.clone()))
            }
            _ => None,
        };
        if let Some((at, name)) = named
            && let Some(doc) = lines.for_line(at.pos.line)
        {
            add(at, &name, doc);
        }
    }
    Ok(found)
}
