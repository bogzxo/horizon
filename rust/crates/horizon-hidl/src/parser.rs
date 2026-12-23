//! The parser: tokens to a [`Stmt`] tree, with the grammar and the operator precedence of the C# parser.
//!
//! From loosest to tightest: assignment, `?:`, `??`, `||` `|`, `&&` `&`, `==` `!=`, `< > <= >= in`, `+ -`, `* / %`,
//! unary `! - +`, then calls, members and indexes. `if`, `while` and `do` can be values; `for` is a statement.

use std::sync::Arc;

use crate::{
    Error,
    ast::{ArrayItem, Expr, FnDef, ObjectEntry, Pos, Site, Span, Stmt},
    docs::Lines,
    lexer::{Tok, Token, is_keyword, lex, tokenize, unescape},
    stack,
};

/// The longest run of operators of one kind (`a + b + c + ...`, `a.b.c.d`) that is read. Longer is no program a person
/// wrote, and the tree it makes is as deep as it is long, which is deep to walk and to free.
const MAX_CHAIN: usize = 1000;

type PResult<T> = Result<T, Error>;

/// What a parse is asked to do besides parsing.
#[derive(Clone, Copy)]
pub(crate) struct ParseOptions {
    /// Keep where things were written and what documents them (for a source map).
    pub track: bool,
    /// How much stack the parse may use.
    pub stack_budget: usize,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions {
            track: false,
            stack_budget: stack::DEFAULT_STACK_BUDGET,
        }
    }
}

/// Parses a whole (already preprocessed) program.
pub(crate) fn parse_program(source: &str, options: ParseOptions) -> PResult<Vec<Stmt>> {
    let lexed = lex(source, 1, 1, options.track)?;
    let lines = if options.track {
        Lines::of(&lexed.tokens, &lexed.comments)
    } else {
        None
    };
    let mut parser = Parser::new(lexed.tokens, stack::mark(), options.stack_budget);
    parser.tracking = options.track;
    parser.lines = lines;
    let mut body = Vec::new();
    while !parser.at_eof() {
        if let Some(stmt) = parser.statement()? {
            body.push(stmt);
        }
    }
    Ok(body)
}

/// The most mistakes [`parse_program_all`] collects before it gives up.
const MOST_ERRORS: usize = 50;

/// Parses a program and goes on after every mistake, handing back what did parse and every mistake, for an editor.
/// A text that can't be lexed at all (a string never closed) is the one mistake.
pub(crate) fn parse_program_all(source: &str, options: ParseOptions) -> (Vec<Stmt>, Vec<Error>) {
    let lexed = match lex(source, 1, 1, options.track) {
        Ok(lexed) => lexed,
        Err(e) => return (Vec::new(), vec![e]),
    };
    let lines = if options.track {
        Lines::of(&lexed.tokens, &lexed.comments)
    } else {
        None
    };
    let mut parser = Parser::new(lexed.tokens, stack::mark(), options.stack_budget);
    parser.tracking = options.track;
    parser.lines = lines;
    let mut body = Vec::new();
    let mut errors = Vec::new();
    while !parser.at_eof() {
        let from = parser.at;
        match parser.statement() {
            Ok(Some(stmt)) => body.push(stmt),
            Ok(None) => {}
            Err(e) => {
                errors.push(e);
                if errors.len() >= MOST_ERRORS {
                    break;
                }
                parser.recover(from);
            }
        }
    }
    (body, errors)
}

struct Parser {
    toks: Vec<Token>,
    at: usize,
    base: usize,
    budget: usize,
    /// Where the last token taken ended.
    prev_end: Pos,
    tracking: bool,
    lines: Option<Lines>,
}

impl Parser {
    fn new(toks: Vec<Token>, base: usize, budget: usize) -> Self {
        Parser {
            toks,
            at: 0,
            base,
            budget,
            prev_end: Pos::default(),
            tracking: false,
            lines: None,
        }
    }

    /// Stops a parse that has gone further down the stack than it may.
    fn guard(&self) -> PResult<()> {
        if stack::used(self.base) > self.budget {
            let pos = self.pos();
            return Err(Error::new(
                format!("This is nested too deeply to read (line {}).", pos.line),
                pos.line,
                pos.column,
            ));
        }
        Ok(())
    }

    fn chain_check(&self, links: usize) -> PResult<()> {
        if links > MAX_CHAIN {
            let pos = self.pos();
            return Err(Error::new(
                format!(
                    "More than {MAX_CHAIN} of these in a row, split it up (line {}).",
                    pos.line
                ),
                pos.line,
                pos.column,
            ));
        }
        Ok(())
    }

    fn span_between(&self, from: Pos) -> Span {
        Span {
            line: from.line,
            column: from.column,
            end_line: self.prev_end.line,
            end_column: self.prev_end.column,
        }
    }

    fn span_of(token: &Token) -> Span {
        Span {
            line: token.pos.line,
            column: token.pos.column,
            end_line: token.end.line,
            end_column: token.end.column,
        }
    }

    fn doc_for(&self, line: u32) -> Option<String> {
        self.lines.as_ref().and_then(|lines| lines.for_line(line))
    }

    fn peek(&self) -> &Token {
        &self.toks[self.at.min(self.toks.len() - 1)]
    }

    fn peek_n(&self, n: usize) -> &Token {
        &self.toks[(self.at + n).min(self.toks.len() - 1)]
    }

    fn pos(&self) -> Pos {
        self.peek().pos
    }

    fn at_eof(&self) -> bool {
        self.peek().tok == Tok::Eof
    }

    /// Skips to where the next statement starts after a mistake: past a `;` or up to a `let`, `const` or `func name`
    /// that isn't inside of any brackets. Always at least a token on from where the statement started.
    fn recover(&mut self, from: usize) {
        if self.at <= from {
            self.advance();
        }
        let mut depth = 0usize;
        while !self.at_eof() {
            let starts = matches!(&self.peek().tok, Tok::Word(w) if w == "let" || w == "const")
                || (self.is_word("func") && matches!(self.peek_n(1).tok, Tok::Word(_)));
            if depth == 0 && starts {
                return;
            }
            let token = self.advance();
            match token.tok {
                Tok::Sym("(" | "[" | "{") => depth += 1,
                Tok::Sym(")" | "]" | "}") => depth = depth.saturating_sub(1),
                Tok::Sym(";") if depth == 0 => return,
                _ => {}
            }
        }
    }

    fn advance(&mut self) -> Token {
        let token = self.peek().clone();
        if self.at < self.toks.len() - 1 {
            self.at += 1;
            self.prev_end = token.end;
        }
        token
    }

    fn is_sym(&self, sym: &str) -> bool {
        matches!(&self.peek().tok, Tok::Sym(s) if *s == sym)
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(&self.peek().tok, Tok::Word(w) if w == word)
    }

    fn is_sym_at(&self, n: usize, sym: &str) -> bool {
        matches!(&self.peek_n(n).tok, Tok::Sym(s) if *s == sym)
    }

    fn eat_sym(&mut self, sym: &str) -> bool {
        let found = self.is_sym(sym);
        if found {
            self.advance();
        }
        found
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        if found {
            self.advance();
        }
        found
    }

    fn describe(tok: &Tok) -> String {
        match tok {
            Tok::Eof => "the end of the file".to_string(),
            Tok::Word(w) => format!("'{w}'"),
            Tok::Number(n) => format!("'{}'", crate::value::fmt_num(*n)),
            Tok::Text(t) => format!("\"{t}\""),
            Tok::Template(_) => "a template".to_string(),
            Tok::Sym(s) => format!("'{s}'"),
        }
    }

    fn unexpected(&self, expected: &str) -> Error {
        let token = self.peek();
        Error::new(
            format!(
                "Expected {expected} but found {} at line {}, column {}.",
                Self::describe(&token.tok),
                token.pos.line,
                token.pos.column
            ),
            token.pos.line,
            token.pos.column,
        )
    }

    fn expect_sym(&mut self, sym: &str, what: &str) -> PResult<()> {
        if self.eat_sym(sym) {
            Ok(())
        } else {
            Err(self.unexpected(what))
        }
    }

    fn expect_word(&mut self, word: &str) -> PResult<()> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("'{word}'")))
        }
    }

    /// A name a variable can have, not one of the language's own words.
    fn name(&mut self, what: &str) -> PResult<(String, Pos)> {
        let pos = self.pos();
        match &self.peek().tok {
            Tok::Word(w) if !is_keyword(w) => {
                let w = w.clone();
                self.advance();
                Ok((w, pos))
            }
            Tok::Word(w) => Err(Error::new(
                format!(
                    "'{w}' is a word of the language, a variable can't be called that (line {}).",
                    pos.line
                ),
                pos.line,
                pos.column,
            )),
            _ => Err(self.unexpected(what)),
        }
    }

    // ------------------------------------------------------------ statements

    fn statement(&mut self) -> PResult<Option<Stmt>> {
        self.guard()?;
        if self.eat_sym(";") {
            return Ok(None);
        }
        let pos = self.pos();
        let stmt = match &self.peek().tok {
            Tok::Word(w) => match w.as_str() {
                "let" | "const" => Some(self.declaration()?),
                "delete" => Some(self.delete()?),
                "return" => Some(self.return_stmt()?),
                "break" => {
                    self.advance();
                    Some(Stmt::Break)
                }
                "continue" => {
                    self.advance();
                    Some(Stmt::Continue)
                }
                "for" => Some(self.for_stmt()?),
                "if" => {
                    let (cond, then_body, else_body) = self.if_parts()?;
                    Some(Stmt::If {
                        cond,
                        then_body,
                        else_body,
                    })
                }
                "while" => Some(self.while_stmt()?),
                "do" => Some(self.do_while_stmt()?),
                "func" if matches!(&self.peek_n(1).tok, Tok::Word(n) if !is_keyword(n)) => {
                    let name = self.peek_n(1).clone();
                    let def = self.function_def(true)?;
                    let decl = Stmt::FnDecl(def);
                    Some(if self.tracking {
                        let site = Site {
                            names: vec![(
                                match &name.tok {
                                    Tok::Word(w) => w.clone(),
                                    _ => String::new(),
                                },
                                Self::span_of(&name),
                            )],
                            doc: self.doc_for(name.pos.line),
                            ..Site::default()
                        };
                        Stmt::Declared(Box::new(site), Box::new(decl))
                    } else {
                        decl
                    })
                }
                _ => None,
            },
            _ => None,
        };
        let stmt = match stmt {
            Some(stmt) => Stmt::At(pos, Box::new(stmt)),
            None => Stmt::ExprStmt(self.expression()?),
        };
        self.eat_sym(";");
        Ok(Some(stmt))
    }

    fn declaration(&mut self) -> PResult<Stmt> {
        let keyword = self.advance();
        let constant = keyword.tok == Tok::Word("const".into());
        if self.is_sym("{") || self.is_sym("[") {
            return self.destructuring(constant, keyword.pos.line);
        }
        let name_token = self.peek().clone();
        let (name, pos) = self.name("the name of the variable")?;
        if !self.eat_sym("=") {
            if constant {
                return Err(Error::new(
                    format!("The constant '{name}' needs a value (line {}).", pos.line),
                    pos.line,
                    pos.column,
                ));
            }
            let site = self.tracking.then(|| Site {
                names: vec![(name.clone(), Self::span_of(&name_token))],
                doc: self.doc_for(name_token.pos.line),
                ..Site::default()
            });
            return Ok(Self::declared(
                site,
                Stmt::Let {
                    name,
                    value: None,
                    constant: false,
                },
            ));
        }
        let first = self.pos();
        let value = self.expression()?;
        let site = self.tracking.then(|| Site {
            names: vec![(name.clone(), Self::span_of(&name_token))],
            value: self.span_between(first),
            literal: is_literal(&value),
            doc: self.doc_for(name_token.pos.line),
        });
        Ok(Self::declared(
            site,
            Stmt::Let {
                name,
                value: Some(value),
                constant,
            },
        ))
    }

    fn declared(site: Option<Site>, stmt: Stmt) -> Stmt {
        match site {
            Some(site) => Stmt::Declared(Box::new(site), Box::new(stmt)),
            None => stmt,
        }
    }

    /// `let { a, b } = thing` and `let [a, b] = list`, names only, a trailing comma is fine.
    fn destructuring(&mut self, constant: bool, keyword_line: u32) -> PResult<Stmt> {
        let list = self.advance().tok == Tok::Sym("[");
        let close = if list { "]" } else { "}" };
        let mut names = Vec::new();
        let mut spans = Vec::new();
        while !self.is_sym(close) {
            let what = if list {
                "the name of an item"
            } else {
                "the name of a key"
            };
            let token = self.peek().clone();
            let name = self.name(what)?.0;
            spans.push((name.clone(), Self::span_of(&token)));
            names.push(name);
            if !self.eat_sym(",") && !self.is_sym(close) {
                return Err(self.unexpected(&format!("',' or '{close}' between the names")));
            }
        }
        let closing = self.pos();
        self.advance();
        if names.is_empty() {
            return Err(Error::new(
                format!(
                    "There are no names to declare in there (line {}).",
                    closing.line
                ),
                closing.line,
                closing.column,
            ));
        }
        self.expect_sym("=", "'=' and what to take the names out of")?;
        let first = self.pos();
        let value = self.expression()?;
        let site = self.tracking.then(|| Site {
            names: spans,
            value: self.span_between(first),
            literal: false,
            doc: self.doc_for(keyword_line),
        });
        Ok(Self::declared(
            site,
            Stmt::Destructure {
                names,
                value,
                list,
                constant,
            },
        ))
    }

    fn delete(&mut self) -> PResult<Stmt> {
        let keyword = self.advance().pos;
        let plain = matches!(&self.peek().tok, Tok::Word(w) if !is_keyword(w));
        if plain && !(self.is_sym_at(1, ".") || self.is_sym_at(1, "[") || self.is_sym_at(1, "?.")) {
            let (name, _) = self.name("the name of the variable to delete")?;
            return Ok(Stmt::Delete(name));
        }
        if !plain {
            return Err(self.unexpected("the name of the variable, or the key, to delete"));
        }
        let target = self.call_member()?;
        let inner = match &target {
            Expr::At(_, inner) => &**inner,
            other => other,
        };
        if !matches!(inner, Expr::Member { .. } | Expr::Index { .. }) {
            return Err(Error::new(
                format!(
                    "delete takes a variable, a key of an object or an item of a list (line {}).",
                    keyword.line
                ),
                keyword.line,
                keyword.column,
            ));
        }
        Ok(Stmt::DeleteMember(target))
    }

    fn return_stmt(&mut self) -> PResult<Stmt> {
        self.advance();
        if self.is_sym(";") || self.is_sym("}") || self.at_eof() || self.is_word("else") {
            return Ok(Stmt::Return(None));
        }
        Ok(Stmt::Return(Some(self.expression()?)))
    }

    fn for_stmt(&mut self) -> PResult<Stmt> {
        self.advance();
        self.expect_sym("(", "'('")?;
        if self.is_word("let") || self.is_word("const") {
            self.advance();
        }
        let (mut var, _) = self.name("the name of the loop variable")?;
        let mut key = None;
        if self.eat_sym(",") {
            key = Some(var);
            var = self.name("the name of the second loop variable")?.0;
        }
        self.expect_word("in")?;
        let source = self.expression()?;
        self.expect_sym(")", "')'")?;
        let body = self.body()?;
        Ok(Stmt::ForIn {
            key,
            var,
            source,
            body,
        })
    }

    fn block(&mut self) -> PResult<Vec<Stmt>> {
        self.expect_sym("{", "'{'")?;
        let mut body = Vec::new();
        while !self.is_sym("}") {
            if self.at_eof() {
                return Err(self.unexpected("'}' to close the block"));
            }
            if let Some(stmt) = self.statement()? {
                body.push(stmt);
            }
        }
        self.advance();
        Ok(body)
    }

    fn body(&mut self) -> PResult<Vec<Stmt>> {
        if self.is_sym("{") {
            return self.block();
        }
        if self.at_eof() || self.is_sym(";") || self.is_sym("}") {
            return Err(self.unexpected("'{' or a statement"));
        }
        Ok(self.statement()?.into_iter().collect())
    }

    fn if_parts(&mut self) -> PResult<(Expr, Vec<Stmt>, Option<Vec<Stmt>>)> {
        self.guard()?;
        self.advance();
        self.expect_sym("(", "'('")?;
        let cond = self.expression()?;
        self.expect_sym(")", "')'")?;
        let then_body = self.body()?;
        let mut else_body = None;
        if self.eat_word("else") {
            // else if is an if inside of the else
            else_body = Some(if self.is_word("if") {
                let (cond, then_body, else_body) = self.if_parts()?;
                vec![Stmt::If {
                    cond,
                    then_body,
                    else_body,
                }]
            } else {
                self.body()?
            });
        }
        Ok((cond, then_body, else_body))
    }

    fn while_stmt(&mut self) -> PResult<Stmt> {
        self.advance();
        self.expect_sym("(", "'('")?;
        let cond = self.expression()?;
        self.expect_sym(")", "')'")?;
        Ok(Stmt::While {
            cond,
            body: self.body()?,
        })
    }

    fn do_while_stmt(&mut self) -> PResult<Stmt> {
        self.advance();
        let body = self.body()?;
        self.expect_word("while")?;
        self.expect_sym("(", "'('")?;
        let cond = self.expression()?;
        self.expect_sym(")", "')'")?;
        Ok(Stmt::DoWhile { body, cond })
    }

    // ------------------------------------------------------------ functions

    /// `func name(...) { }` (`named`) or `func (...) { }`, the `func` word still to be taken.
    fn function_def(&mut self, named: bool) -> PResult<Arc<FnDef>> {
        self.expect_word("func")?;
        let name = if named {
            Some(self.name("the name of the function")?.0)
        } else {
            None
        };
        let (params, defaults) = self.parameters()?;
        let body = self.block()?;
        Ok(Arc::new(FnDef {
            name,
            params,
            defaults,
            body,
        }))
    }

    /// `(a, b = 2, c)`, the names and what each is when it isn't handed over.
    fn parameters(&mut self) -> PResult<(Vec<String>, Vec<Option<Expr>>)> {
        self.expect_sym("(", "'('")?;
        let mut params = Vec::new();
        let mut defaults = Vec::new();
        while !self.is_sym(")") {
            params.push(self.name("the name of a parameter")?.0);
            defaults.push(if self.eat_sym("=") {
                Some(self.conditional()?)
            } else {
                None
            });
            if !self.eat_sym(",") {
                break;
            }
        }
        self.expect_sym(")", "')'")?;
        Ok((params, defaults))
    }

    /// Whether the `(` here opens the parameters of an arrow function.
    fn arrow_ahead(&self) -> bool {
        let mut depth = 0;
        let mut at = self.at;
        while at < self.toks.len() {
            match &self.toks[at].tok {
                Tok::Sym("(") => depth += 1,
                Tok::Sym(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.toks.get(at + 1).map(|t| &t.tok),
                            Some(Tok::Sym("=>"))
                        );
                    }
                }
                Tok::Eof | Tok::Sym(";" | "{") => return false,
                _ => {}
            }
            at += 1;
        }
        false
    }

    fn arrow(&mut self) -> PResult<Expr> {
        let (params, defaults) = if matches!(self.peek().tok, Tok::Word(_)) {
            (vec![self.name("the name of a parameter")?.0], vec![None])
        } else {
            self.parameters()?
        };
        self.expect_sym("=>", "'=>'")?;
        let body = if self.is_sym("{") {
            self.block()?
        } else {
            vec![Stmt::Return(Some(self.assignment()?))]
        };
        Ok(Expr::Fn(Arc::new(FnDef {
            name: None,
            params,
            defaults,
            body,
        })))
    }

    // ------------------------------------------------------------ expressions

    fn expression(&mut self) -> PResult<Expr> {
        self.assignment()
    }

    fn located(pos: Pos, expr: Expr) -> Expr {
        Expr::At(pos, Box::new(expr))
    }

    fn assignment(&mut self) -> PResult<Expr> {
        self.guard()?;
        let left = self.conditional()?;
        let pos = self.pos();
        let op = match &self.peek().tok {
            Tok::Sym(s @ ("=" | "+=" | "-=" | "*=" | "/=" | "%=")) => *s,
            _ => return Ok(left),
        };
        self.advance();
        let value = self.assignment()?;
        Ok(Self::located(
            pos,
            Expr::Assign {
                target: Box::new(left),
                op: op.to_string(),
                value: Box::new(value),
            },
        ))
    }

    fn conditional(&mut self) -> PResult<Expr> {
        let cond = self.nullish()?;
        let pos = self.pos();
        if !self.eat_sym("?") {
            return Ok(cond);
        }
        let then = self.assignment()?;
        self.expect_sym(":", "':' between the two sides of the ?")?;
        let otherwise = self.assignment()?;
        Ok(Self::located(
            pos,
            Expr::Conditional {
                cond: Box::new(cond),
                then: Box::new(then),
                otherwise: Box::new(otherwise),
            },
        ))
    }

    /// Reads `next (op next)*` for the operators in `ops`, each of them left to right.
    fn binary_level(
        &mut self,
        ops: &[&str],
        word_ops: &[&str],
        next: fn(&mut Parser) -> PResult<Expr>,
    ) -> PResult<Expr> {
        let mut left = next(self)?;
        let mut links = 0;
        loop {
            let pos = self.pos();
            let op = match &self.peek().tok {
                Tok::Sym(s) if ops.contains(s) => (*s).to_string(),
                Tok::Word(w) if word_ops.contains(&w.as_str()) => w.clone(),
                _ => return Ok(left),
            };
            self.advance();
            links += 1;
            self.chain_check(links)?;
            let right = next(self)?;
            left = Self::located(
                pos,
                Expr::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            );
        }
    }

    fn nullish(&mut self) -> PResult<Expr> {
        self.binary_level(&["??"], &[], Parser::or)
    }
    fn or(&mut self) -> PResult<Expr> {
        self.binary_level(&["||", "|"], &[], Parser::and)
    }
    fn and(&mut self) -> PResult<Expr> {
        self.binary_level(&["&&", "&"], &[], Parser::equality)
    }
    fn equality(&mut self) -> PResult<Expr> {
        self.binary_level(&["==", "!="], &[], Parser::comparison)
    }
    fn comparison(&mut self) -> PResult<Expr> {
        self.binary_level(&["<", ">", "<=", ">="], &["in"], Parser::additive)
    }
    fn additive(&mut self) -> PResult<Expr> {
        self.binary_level(&["+", "-"], &[], Parser::multiplicative)
    }
    fn multiplicative(&mut self) -> PResult<Expr> {
        self.binary_level(&["*", "/", "%"], &[], Parser::unary)
    }

    fn unary(&mut self) -> PResult<Expr> {
        self.guard()?;
        let pos = self.pos();
        if let Tok::Sym(s @ ("!" | "-" | "+")) = &self.peek().tok {
            let op = (*s).to_string();
            self.advance();
            let expr = self.unary()?;
            return Ok(Self::located(
                pos,
                Expr::Unary {
                    op,
                    expr: Box::new(expr),
                },
            ));
        }
        self.call_member()
    }

    fn call_member(&mut self) -> PResult<Expr> {
        let mut expr = self.primary()?;
        let mut links = 0;
        loop {
            let pos = self.pos();
            links += 1;
            self.chain_check(links)?;
            if self.is_sym(".") || self.is_sym("?.") {
                let optional = self.advance().tok == Tok::Sym("?.");
                if optional && self.is_sym("[") {
                    self.advance();
                    let index = self.expression()?;
                    self.expect_sym("]", "']'")?;
                    expr = Self::located(
                        pos,
                        Expr::OptionalIndex {
                            object: Box::new(expr),
                            index: Box::new(index),
                        },
                    );
                } else if optional && self.is_sym("(") {
                    let args = self.arguments()?;
                    expr = Self::located(
                        pos,
                        Expr::OptionalCall {
                            callee: Box::new(expr),
                            args,
                        },
                    );
                } else {
                    let name_pos = self.pos();
                    let Tok::Word(name) = self.peek().tok.clone() else {
                        return Err(self.unexpected("a name after the dot"));
                    };
                    self.advance();
                    expr = Self::located(
                        name_pos,
                        Expr::Member {
                            object: Box::new(expr),
                            name,
                            optional,
                        },
                    );
                }
            } else if self.is_sym("[") {
                self.advance();
                let index = self.expression()?;
                self.expect_sym("]", "']'")?;
                expr = Self::located(
                    pos,
                    Expr::Index {
                        object: Box::new(expr),
                        index: Box::new(index),
                    },
                );
            } else if self.is_sym("(") {
                let args = self.arguments()?;
                expr = Self::located(
                    pos,
                    Expr::Call {
                        callee: Box::new(expr),
                        args,
                    },
                );
            } else {
                return Ok(expr);
            }
        }
    }

    fn arguments(&mut self) -> PResult<Vec<Expr>> {
        self.expect_sym("(", "'('")?;
        let mut args = Vec::new();
        while !self.is_sym(")") {
            args.push(self.expression()?);
            if !self.eat_sym(",") && !self.is_sym(")") {
                return Err(self.unexpected("',' or ')' in the arguments"));
            }
        }
        self.advance();
        Ok(args)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let token = self.peek().clone();
        match token.tok {
            Tok::Number(n) => {
                self.advance();
                Ok(Expr::Number(n))
            }
            Tok::Text(text) => {
                self.advance();
                Ok(Expr::String(text))
            }
            Tok::Template(raw) => {
                self.advance();
                Self::template(&raw, token.pos, self.base, self.budget)
            }
            Tok::Sym("(") if self.arrow_ahead() => self.arrow(),
            Tok::Sym("(") => {
                self.advance();
                let inner = self.expression()?;
                if !self.is_sym(",") {
                    self.expect_sym(")", "')'")?;
                    return Ok(inner);
                }
                // `(1, 2)` is a vector.
                let mut lanes = vec![inner];
                while self.eat_sym(",") && !self.is_sym(")") {
                    lanes.push(self.expression()?);
                }
                self.expect_sym(")", "')'")?;
                Self::vector_of(token.pos, lanes)
            }
            Tok::Sym("{") => self.object_literal(token.pos),
            Tok::Sym("[") => self.list_literal(token.pos),
            Tok::Word(word) => match word.as_str() {
                "true" => {
                    self.advance();
                    Ok(Expr::Bool(true))
                }
                "false" => {
                    self.advance();
                    Ok(Expr::Bool(false))
                }
                "null" => {
                    self.advance();
                    Ok(Expr::Null)
                }
                "func" => Ok(Expr::Fn(self.function_def(false)?)),
                "vec" => self.vector(token.pos),
                "if" => {
                    let (cond, then_body, else_body) = self.if_parts()?;
                    Ok(Expr::IfExpr {
                        cond: Box::new(cond),
                        then_body,
                        else_body,
                    })
                }
                "while" => Ok(Expr::Loop(Box::new(self.while_stmt()?))),
                "do" => Ok(Expr::Loop(Box::new(self.do_while_stmt()?))),
                w if is_keyword(w) => Err(self.unexpected("a value")),
                _ if self.is_sym_at(1, "=>") => self.arrow(),
                _ => {
                    self.advance();
                    Ok(Expr::Ident(word))
                }
            },
            _ => Err(self.unexpected("a value")),
        }
    }

    fn vector(&mut self, pos: Pos) -> PResult<Expr> {
        self.advance();
        let components = self.arguments()?;
        Self::vector_of(pos, components)
    }

    fn vector_of(pos: Pos, components: Vec<Expr>) -> PResult<Expr> {
        if !(1..=4).contains(&components.len()) {
            return Err(Error::new(
                format!(
                    "A vector has 1 to 4 numbers, not {} (line {}).",
                    components.len(),
                    pos.line
                ),
                pos.line,
                pos.column,
            ));
        }
        Ok(Self::located(pos, Expr::Vector(components)))
    }

    fn object_literal(&mut self, pos: Pos) -> PResult<Expr> {
        self.advance();
        let mut entries = Vec::new();
        while !self.is_sym("}") {
            if self.at_eof() {
                return Err(self.unexpected("'}' to close the object"));
            }
            if self.eat_sym("...") {
                entries.push(ObjectEntry::Spread(self.expression()?));
            } else if self.is_sym("[") {
                let open = self.advance();
                let key = self.expression()?;
                self.expect_sym("]", "']' after the key")?;
                let close_end = self.prev_end;
                self.expect_sym(":", "':' after the key")?;
                let first = self.pos();
                let value = self.expression()?;
                let site = self.tracking.then(|| Site {
                    names: Vec::new(),
                    value: self.span_between(first),
                    literal: is_literal(&value),
                    doc: self.doc_for(open.pos.line),
                });
                let _ = close_end;
                entries.push(Self::sited_entry(
                    site,
                    ObjectEntry::Computed { key, value },
                ));
            } else {
                let token = self.peek().clone();
                let key = match &token.tok {
                    Tok::Text(t) => t.clone(),
                    Tok::Word(w) => w.clone(),
                    _ => return Err(self.unexpected("the name of a property")),
                };
                self.advance();
                let (value, value_span, literal) = if self.eat_sym(":") {
                    let first = self.pos();
                    let value = self.expression()?;
                    let span = self.span_between(first);
                    let literal = is_literal(&value);
                    (value, span, literal)
                } else {
                    // { name } is { name: name }
                    (Expr::Ident(key.clone()), Span::default(), false)
                };
                let site = self.tracking.then(|| Site {
                    names: vec![(key.clone(), Self::span_of(&token))],
                    value: value_span,
                    literal,
                    doc: self.doc_for(token.pos.line),
                });
                entries.push(Self::sited_entry(site, ObjectEntry::Prop { key, value }));
            }
            if !self.eat_sym(",") && !self.is_sym("}") {
                return Err(self.unexpected("',' or '}' after the property"));
            }
        }
        self.advance();
        Ok(Self::located(pos, Expr::Object(entries)))
    }

    fn sited_entry(site: Option<Site>, entry: ObjectEntry) -> ObjectEntry {
        match site {
            Some(site) => ObjectEntry::Sited(Box::new(site), Box::new(entry)),
            None => entry,
        }
    }

    fn list_literal(&mut self, pos: Pos) -> PResult<Expr> {
        self.advance();
        let mut items = Vec::new();
        while !self.is_sym("]") {
            if self.at_eof() {
                return Err(self.unexpected("']' to close the list"));
            }
            let first = self.peek().clone();
            let item = if self.eat_sym("...") {
                ArrayItem::Spread(self.expression()?)
            } else {
                ArrayItem::Expr(self.expression()?)
            };
            items.push(if self.tracking && matches!(item, ArrayItem::Expr(_)) {
                let literal = matches!(&item, ArrayItem::Expr(e) if is_literal(e));
                let site = Site {
                    names: vec![(String::new(), Self::span_of(&first))],
                    value: self.span_between(first.pos),
                    literal,
                    doc: None,
                };
                ArrayItem::Sited(Box::new(site), Box::new(item))
            } else {
                item
            });
            if !self.eat_sym(",") && !self.is_sym("]") {
                return Err(self.unexpected("',' or ']' after the item"));
            }
        }
        self.advance();
        Ok(Self::located(pos, Expr::Array(items)))
    }

    /// A template, its text pieces unescaped and each `{expression}` hole parsed where it is in the file.
    fn template(raw: &str, at: Pos, base: usize, budget: usize) -> PResult<Expr> {
        let chars: Vec<char> = raw.chars().collect();
        let mut parts = Vec::new();
        let mut holes = Vec::new();
        // Where the text after the backtick starts, counted the way the lexer does
        let (mut line, mut column) = (at.line, at.column + 1);
        let mut i = 0;
        let mut from = 0;
        let advance = |mut i: usize, to: usize, line: &mut u32, column: &mut u32| -> usize {
            while i < to {
                if chars[i] == '\n' {
                    *line += 1;
                    *column = 1;
                } else {
                    *column += 1;
                }
                i += 1;
            }
            i
        };
        while i < chars.len() {
            if chars[i] == '\\' {
                i = advance(i, (i + 2).min(chars.len()), &mut line, &mut column);
                continue;
            }
            if chars[i] != '{' {
                i = advance(i, i + 1, &mut line, &mut column);
                continue;
            }
            parts.push(unescape(&chars[from..i].iter().collect::<String>()));
            i = advance(i, i + 1, &mut line, &mut column);
            let start = i;
            let (start_line, start_column) = (line, column);
            let mut depth = 0;
            while i < chars.len() && (chars[i] != '}' || depth > 0) {
                if chars[i] == '{' {
                    depth += 1;
                } else if chars[i] == '}' {
                    depth -= 1;
                }
                i = advance(i, i + 1, &mut line, &mut column);
            }
            if i >= chars.len() {
                return Err(Error::new(
                    format!("A {{ in the template at line {} is never closed.", at.line),
                    at.line,
                    at.column,
                ));
            }
            let inside: String = chars[start..i].iter().collect();
            let mut parser =
                Parser::new(tokenize(&inside, start_line, start_column)?, base, budget);
            holes.push(parser.expression()?);
            if !parser.at_eof() {
                return Err(parser.unexpected("'}' to end the expression in the template"));
            }
            i = advance(i, i + 1, &mut line, &mut column);
            from = i;
        }
        parts.push(unescape(&chars[from..].iter().collect::<String>()));
        Ok(Self::located(at, Expr::Template(parts, holes)))
    }
}

/// Whether an expression is written out as a value an editor could change in place.
fn is_literal(expr: &Expr) -> bool {
    match expr {
        Expr::At(_, inner) => is_literal(inner),
        Expr::Null | Expr::Bool(_) | Expr::Number(_) | Expr::String(_) => true,
        Expr::Unary { op, expr } => (op == "-" || op == "+") && matches!(**expr, Expr::Number(_)),
        Expr::Vector(components) => components.iter().all(is_literal),
        _ => false,
    }
}
