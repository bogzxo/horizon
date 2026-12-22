//! Syntax tree of a HIDL program.
//!
//! The tree is public because [`crate::FunctionValue`] carries the body of a script function out to the host. Nodes
//! that can fail at run time are wrapped in `At` so an error says where in the source it happened.

use std::sync::Arc;

/// A place in the source, 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: u32,
    pub column: u32,
}

/// A stretch of source, from where it starts to one past where it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// Where something that declares or holds a value was written, kept on the tree when a source map was asked for.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Site {
    /// The names a declaration makes and where each is written, or the key of an entry.
    pub names: Vec<(String, Span)>,
    /// What the value is written as.
    pub value: Span,
    /// Whether the value is a literal (a number, a text, a vector of numbers, ...), which an editor can change in place.
    pub literal: bool,
    /// The documentation comment over it.
    pub doc: Option<String>,
}

/// What a function is made of. Shared (`Arc`) so that making a closure never copies the body.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    pub name: Option<String>,
    pub params: Vec<String>,
    /// One entry per parameter, the expression it takes when it isn't handed over (or is handed `null`).
    pub defaults: Vec<Option<Expr>>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Ident(String),
    Object(Vec<ObjectEntry>),
    Array(Vec<ArrayItem>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// `f?.(x)`, null when `f` is.
    OptionalCall {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Member {
        object: Box<Expr>,
        name: String,
        optional: bool,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    /// `a?.[i]`, null when `a` is.
    OptionalIndex {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: String,
        expr: Box<Expr>,
    },
    Binary {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `op` is `=` or a compound operator (`+=`, `-=`, `*=`, `/=`, `%=`).
    Assign {
        target: Box<Expr>,
        op: String,
        value: Box<Expr>,
    },
    /// `condition ? then : otherwise`
    Conditional {
        cond: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    IfExpr {
        cond: Box<Expr>,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
    },
    Block(Vec<Stmt>),
    /// A loop used as a value (`let last = while (...) { ... }`), its value is the last turn's.
    Loop(Box<Stmt>),
    Fn(Arc<FnDef>),
    /// `vec(...)`, two to four numbers once vectors in it are spread out.
    Vector(Vec<Expr>),
    /// Text pieces and the holes between them, `parts.len() == holes.len() + 1`.
    Template(Vec<String>, Vec<Expr>),
    /// The node inside, and where it was written.
    At(Pos, Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ObjectEntry {
    /// An entry and where it was written.
    Sited(Box<Site>, Box<ObjectEntry>),
    Prop {
        key: String,
        value: Expr,
    },
    /// `[name]: value`, the key worked out when the object is made.
    Computed {
        key: Expr,
        value: Expr,
    },
    Spread(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArrayItem {
    /// An item and where it was written.
    Sited(Box<Site>, Box<ArrayItem>),
    Expr(Expr),
    Spread(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        name: String,
        value: Option<Expr>,
        constant: bool,
    },
    /// `let { a, b } = thing` (`list == false`) or `let [a, b] = list`.
    Destructure {
        names: Vec<String>,
        value: Expr,
        list: bool,
        constant: bool,
    },
    ExprStmt(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
    /// `delete name`
    Delete(String),
    /// `delete thing.key` and `delete list[i]`, the member or index expression.
    DeleteMember(Expr),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    DoWhile {
        body: Vec<Stmt>,
        cond: Expr,
    },
    ForIn {
        key: Option<String>,
        var: String,
        source: Expr,
        body: Vec<Stmt>,
    },
    Block(Vec<Stmt>),
    FnDecl(Arc<FnDef>),
    /// The statement inside, and where it was written.
    At(Pos, Box<Stmt>),
    /// A declaration and where its names were written.
    Declared(Box<Site>, Box<Stmt>),
}
