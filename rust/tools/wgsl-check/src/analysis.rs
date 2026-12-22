//! Token-level analysis for wgsl-check: what an `include_str!` argument can name, and which string
//! literals can reach an `entry_point` field, paired with the shader module they are used with.
//!
//! Everything here works on the lexed tokens of one Rust file. It does not expand macros beyond
//! one `macro_rules!` level and does not follow data across files, and where it cannot say, it
//! says so (an empty result or `Unresolved`) so the caller reports instead of assuming.

use std::collections::{BTreeSet, HashMap};

use crate::{Tk, Token};

fn is_open(t: &Tk) -> bool {
    matches!(t, Tk::Punct('(' | '[' | '{'))
}

fn is_close(t: &Tk) -> bool {
    matches!(t, Tk::Punct(')' | ']' | '}'))
}

/// Index of the delimiter closing the one at `open`.
pub fn matching(toks: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, t) in toks.iter().enumerate().skip(open) {
        if is_open(&t.tk) {
            depth += 1;
        } else if is_close(&t.tk) {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

/// Splits `start..end` at commas that are not inside a delimiter. A trailing comma adds nothing.
pub fn split_top(toks: &[Token], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut depth, mut s) = (0i32, start);
    for k in start..end {
        match &toks[k].tk {
            t if is_open(t) => depth += 1,
            t if is_close(t) => depth -= 1,
            Tk::Punct(',') if depth == 0 => {
                out.push((s, k));
                s = k + 1;
            }
            _ => {}
        }
    }
    if s < end {
        out.push((s, end));
    }
    out
}

fn ident<'a>(toks: &'a [Token], k: usize) -> Option<&'a str> {
    match toks.get(k).map(|t| &t.tk) {
        Some(Tk::Ident(s)) => Some(s),
        _ => None,
    }
}

fn punct(toks: &[Token], k: usize, c: char) -> bool {
    matches!(toks.get(k).map(|t| &t.tk), Some(Tk::Punct(p)) if *p == c)
}

// ------------------------------------------------------- include_str! ----

/// What the argument of an `include_str!` can name.
#[derive(Debug, PartialEq)]
pub enum IncludeArg {
    /// Every path (relative to the including file) the expansions of the macro name.
    Paths(Vec<String>),
    /// The argument cannot be evaluated; the text says why.
    Unresolved(String),
}

enum Piece {
    Lit(String),
    Param(String),
}

/// Evaluates the argument tokens `start..end` of an `include_str!(..)` that is not one plain string
/// literal: a `concat!` of literals, and of parameters of the enclosing `macro_rules!` arm, whose
/// value comes from every invocation of that macro in the same file.
pub fn eval_include(toks: &[Token], start: usize, end: usize) -> IncludeArg {
    let unresolved = |why: &str| IncludeArg::Unresolved(why.to_string());
    if !(ident(toks, start) == Some("concat")
        && punct(toks, start + 1, '!')
        && punct(toks, start + 2, '(')
        && matching(toks, start + 2) == Some(end - 1))
    {
        return unresolved("the argument is neither a string literal nor a `concat!` of literals");
    }
    let mut pieces = Vec::new();
    for (a, b) in split_top(toks, start + 3, end - 1) {
        match (toks.get(a).map(|t| &t.tk), b - a) {
            (Some(Tk::Str(s, _)), 1) => pieces.push(Piece::Lit(s.clone())),
            (Some(Tk::Punct('$')), 2) if ident(toks, a + 1).is_some() => {
                pieces.push(Piece::Param(ident(toks, a + 1).unwrap().to_string()))
            }
            _ => {
                return unresolved(
                    "the `concat!` has a piece that is neither a literal nor a macro parameter",
                );
            }
        }
    }
    if !pieces.iter().any(|p| matches!(p, Piece::Param(_))) {
        let path: String = pieces
            .iter()
            .map(|p| match p {
                Piece::Lit(s) => s.as_str(),
                Piece::Param(_) => "",
            })
            .collect();
        return IncludeArg::Paths(vec![path]);
    }

    // Parameters: find the macro_rules! arm this tokens sit in.
    let Some((name, def, matcher, arms)) = enclosing_macro_arm(toks, start) else {
        return unresolved("the argument uses `$param` outside a `macro_rules!` in this file");
    };
    let mut params = Vec::new();
    let mut k = matcher.0;
    while k < matcher.1 {
        if punct(toks, k, '$') {
            match (ident(toks, k + 1), punct(toks, k + 2, ':'), ident(toks, k + 3)) {
                (Some(p), true, Some(_)) => params.push(p.to_string()),
                _ => return unresolved("the macro matcher uses repetition, which is not followed"),
            }
            k += 4;
        } else {
            k += 1;
        }
    }
    let mut paths = Vec::new();
    let mut calls = 0;
    for k in 0..toks.len() {
        if k >= def.0 && k <= def.1 {
            continue;
        }
        if ident(toks, k) != Some(name.as_str())
            || !punct(toks, k + 1, '!')
            || !toks.get(k + 2).is_some_and(|t| is_open(&t.tk))
        {
            continue;
        }
        let Some(close) = matching(toks, k + 2) else {
            continue;
        };
        let args = split_top(toks, k + 3, close);
        if args.len() != params.len() {
            if arms > 1 {
                continue; // another arm of the macro
            }
            return unresolved("a call of the macro passes a different number of arguments");
        }
        calls += 1;
        let mut path = String::new();
        for piece in &pieces {
            match piece {
                Piece::Lit(s) => path.push_str(s),
                Piece::Param(p) => {
                    let Some(at) = params.iter().position(|q| q == p) else {
                        return unresolved("the argument names a parameter the macro lacks");
                    };
                    let (a, b) = args[at];
                    match toks.get(a).map(|t| &t.tk) {
                        Some(Tk::Str(s, _)) if b - a == 1 => path.push_str(s),
                        _ => {
                            return unresolved(&format!(
                                "line {}: a call of the macro passes something other than a string literal",
                                toks[a].line
                            ));
                        }
                    }
                }
            }
        }
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    if calls == 0 {
        return unresolved(&format!("macro `{name}` is never invoked in this file"));
    }
    IncludeArg::Paths(paths)
}

/// The `macro_rules!` whose arm body holds token `at`: (name, definition range, matcher range, arm count).
fn enclosing_macro_arm(
    toks: &[Token],
    at: usize,
) -> Option<(String, (usize, usize), (usize, usize), usize)> {
    for k in 0..toks.len() {
        if ident(toks, k) != Some("macro_rules") || !punct(toks, k + 1, '!') {
            continue;
        }
        let Some(name) = ident(toks, k + 2) else {
            continue;
        };
        let open = k + 3;
        let Some(close) = matching(toks, open) else {
            continue;
        };
        if at <= open || at >= close {
            continue;
        }
        let (mut j, mut arms, mut found) = (open + 1, 0, None);
        while j < close {
            if !toks.get(j).is_some_and(|t| is_open(&t.tk)) {
                j += 1;
                continue;
            }
            let Some(m_end) = matching(toks, j) else { break };
            if !(punct(toks, m_end + 1, '=') && punct(toks, m_end + 2, '>')) {
                break;
            }
            let b_open = m_end + 3;
            let Some(b_end) = matching(toks, b_open) else {
                break;
            };
            arms += 1;
            if at > b_open && at < b_end {
                found = Some((j + 1, m_end));
            }
            j = b_end + 1;
        }
        return found.map(|m| (name.to_string(), (k, close), m, arms));
    }
    None
}

// ----------------------------------------------------- entry point flow ----

/// One way a value reaches an `entry_point` field: the string literals it can be, and the shaders
/// of the module it is used with (`None` when the module cannot be traced).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    pub names: Vec<String>,
    pub shaders: Option<BTreeSet<usize>>,
}

pub struct FnInfo {
    pub name: String,
    /// One entry per argument a caller passes (`self` excluded); empty for a pattern parameter.
    pub params: Vec<String>,
    pub body: (usize, usize),
}

/// Every `fn` of the file that has a body.
pub fn fn_table(toks: &[Token]) -> Vec<FnInfo> {
    let mut out = Vec::new();
    for k in 0..toks.len() {
        if ident(toks, k) != Some("fn") {
            continue;
        }
        let Some(name) = ident(toks, k + 1) else {
            continue;
        };
        let mut j = k + 2;
        if punct(toks, j, '<') {
            let mut depth = 0;
            while j < toks.len() {
                if punct(toks, j, '<') {
                    depth += 1;
                } else if punct(toks, j, '>') {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                j += 1;
            }
        }
        if !punct(toks, j, '(') {
            continue;
        }
        let Some(close) = matching(toks, j) else {
            continue;
        };
        let mut params = Vec::new();
        for (a, b) in split_top(toks, j + 1, close) {
            let Some(colon) = (a..b).find(|&c| punct(toks, c, ':')) else {
                continue; // self
            };
            let name = (a..colon)
                .filter_map(|c| ident(toks, c))
                .find(|n| !matches!(*n, "mut" | "ref"));
            params.push(name.unwrap_or("").to_string());
        }
        let mut b = close + 1;
        while b < toks.len() && !punct(toks, b, '{') && !punct(toks, b, ';') {
            b += 1;
        }
        if !punct(toks, b, '{') {
            continue;
        }
        let Some(end) = matching(toks, b) else {
            continue;
        };
        out.push(FnInfo {
            name: name.to_string(),
            params,
            body: (b, end),
        });
    }
    out
}

fn enclosing(fns: &[FnInfo], at: usize) -> Option<&FnInfo> {
    fns.iter()
        .filter(|f| f.body.0 < at && at < f.body.1)
        .min_by_key(|f| f.body.1 - f.body.0)
}

/// A call of `name`: the token index and the argument ranges.
fn calls_of(toks: &[Token], name: &str) -> Vec<(usize, Vec<(usize, usize)>)> {
    let mut out = Vec::new();
    for k in 0..toks.len() {
        if ident(toks, k) != Some(name) || !punct(toks, k + 1, '(') {
            continue;
        }
        if k > 0 && ident(toks, k - 1) == Some("fn") {
            continue;
        }
        if let Some(close) = matching(toks, k + 1) {
            out.push((k, split_top(toks, k + 2, close)));
        }
    }
    out
}

struct Ctx {
    args: HashMap<String, (usize, usize)>,
}

/// A `let` binding: its pattern names (by tuple position, or one name), the value, its position.
struct Binding {
    names: Vec<String>,
    tuple: bool,
    value: (usize, usize),
    at: usize,
}

/// The last `let` of `name` in `body` before token `before`.
fn find_let(toks: &[Token], body: (usize, usize), name: &str, before: usize) -> Option<Binding> {
    let mut best = None;
    for k in body.0..before.min(body.1) {
        if ident(toks, k) != Some("let") {
            continue;
        }
        // The first top-level `=` that is not part of `==`, `=>`, `<=`, ..
        let (mut depth, mut eq) = (0i32, None);
        for j in k + 1..body.1 {
            match &toks[j].tk {
                t if is_open(t) => depth += 1,
                t if is_close(t) => depth -= 1,
                Tk::Punct(';') if depth == 0 => break,
                Tk::Punct('=')
                    if depth == 0 && !punct(toks, j + 1, '=') && !punct(toks, j + 1, '>') =>
                {
                    eq = Some(j);
                    break;
                }
                _ => {}
            }
        }
        let Some(eq) = eq else { continue };
        let (mut depth, mut end) = (0i32, body.1);
        for j in eq + 1..body.1 {
            match &toks[j].tk {
                t if is_open(t) => depth += 1,
                t if is_close(t) => depth -= 1,
                Tk::Punct(';') if depth == 0 => {
                    end = j;
                    break;
                }
                _ => {}
            }
        }
        let pat_end = (k + 1..eq)
            .find(|&j| punct(toks, j, ':') && !punct(toks, j + 1, ':'))
            .unwrap_or(eq);
        let (names, tuple) = if punct(toks, k + 1, '(') {
            let close = matching(toks, k + 1).unwrap_or(pat_end);
            let names = split_top(toks, k + 2, close)
                .into_iter()
                .map(|(a, b)| {
                    (a..b)
                        .filter_map(|c| ident(toks, c))
                        .find(|n| *n != "mut")
                        .unwrap_or("_")
                        .to_string()
                })
                .collect();
            (names, true)
        } else {
            let n = (k + 1..pat_end)
                .filter_map(|c| ident(toks, c))
                .find(|n| *n != "mut")
                .unwrap_or("_");
            (vec![n.to_string()], false)
        };
        if names.iter().any(|n| n == name) {
            best = Some(Binding {
                names,
                tuple,
                value: (eq + 1, end),
                at: k,
            });
        }
    }
    best
}

/// Whether the token at `k` stands where an expression's value is: first in its range, after a
/// `{` or an arm's `=>`, or the argument of `Some(`/`Ok(`; and is last, or before `}` `,` `)` `;`.
fn value_position(toks: &[Token], (a, b): (usize, usize), k: usize) -> bool {
    let before = k == a
        || match &toks[k - 1].tk {
            Tk::Punct('{') => true,
            Tk::Punct('>') => k >= 2 && punct(toks, k - 2, '='),
            Tk::Punct('(') => k >= 2 && matches!(ident(toks, k - 2), Some("Some" | "Ok")),
            _ => false,
        };
    let after = k + 1 >= b || matches!(&toks[k + 1].tk, Tk::Punct('}' | ',' | ')' | ';'));
    before && after
}

/// The element ranges at `index` of every tuple a `match`/tuple expression yields: the value itself
/// when it is one tuple, and the tuple right after each `=>`.
fn tuple_elements(toks: &[Token], (a, b): (usize, usize), index: usize) -> Vec<(usize, usize)> {
    let mut groups = Vec::new();
    if punct(toks, a, '(') && matching(toks, a) == Some(b - 1) {
        groups.push(a);
    }
    for k in a + 1..b {
        if punct(toks, k, '>') && punct(toks, k - 1, '=') && punct(toks, k + 1, '(') {
            groups.push(k + 1);
        }
    }
    groups
        .into_iter()
        .filter_map(|g| {
            let close = matching(toks, g)?;
            split_top(toks, g + 1, close).get(index).copied()
        })
        .collect()
}

/// The string literals the expression `range` can evaluate to, following identifiers that stand in
/// value position through parameters (`ctx`) and earlier `let`s of the function.
fn candidates(
    toks: &[Token],
    fns: &[FnInfo],
    ctx: &Ctx,
    body: Option<(usize, usize)>,
    range: (usize, usize),
    before: usize,
    depth: usize,
    out: &mut Vec<String>,
) {
    if depth > 6 {
        return;
    }
    for k in range.0..range.1 {
        match &toks[k].tk {
            Tk::Str(s, _) if value_position(toks, range, k) && !out.contains(s) => {
                out.push(s.clone())
            }
            Tk::Ident(x) if value_position(toks, range, k) => {
                if let Some(&arg) = ctx.args.get(x) {
                    // The caller's expression, in the caller's own function.
                    let call_body = enclosing(fns, arg.0).map(|f| f.body);
                    let empty = Ctx {
                        args: HashMap::new(),
                    };
                    candidates(toks, fns, &empty, call_body, arg, arg.0, depth + 1, out);
                } else if let Some(body) = body
                    && let Some(b) = find_let(toks, body, x, before)
                {
                    if b.tuple {
                        let pos = b.names.iter().position(|n| n == x).unwrap_or(0);
                        for el in tuple_elements(toks, b.value, pos) {
                            candidates(toks, fns, ctx, Some(body), el, b.at, depth + 1, out);
                        }
                    } else {
                        candidates(toks, fns, ctx, Some(body), b.value, b.at, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The shaders `module` can be when an entry point is named with it.
fn module_shaders(
    toks: &[Token],
    ctx: &Ctx,
    module: &str,
    bindings: &HashMap<String, BTreeSet<usize>>,
) -> Option<BTreeSet<usize>> {
    let name = if let Some(&(a, b)) = ctx.args.get(module) {
        let rest: Vec<&str> = (a..b)
            .filter(|&k| !matches!(&toks[k].tk, Tk::Punct('&' | '*')) && ident(toks, k) != Some("mut"))
            .filter_map(|k| ident(toks, k))
            .collect();
        let only = (a..b)
            .filter(|&k| !matches!(&toks[k].tk, Tk::Punct('&' | '*')) && ident(toks, k) != Some("mut"))
            .count();
        if rest.len() == 1 && only == 1 {
            rest[0].to_string()
        } else {
            return None;
        }
    } else {
        module.to_string()
    };
    bindings.get(&name).filter(|s| !s.is_empty()).cloned()
}

/// The name of the `module` field of the descriptor an `entry_point` at `site` belongs to.
pub fn module_field(toks: &[Token], site: usize) -> Option<String> {
    for k in (site.saturating_sub(24)..site).rev() {
        match &toks[k].tk {
            Tk::Punct('{') => return None,
            Tk::Ident(w) if w == "module" => {
                if punct(toks, k + 1, ',') || punct(toks, k + 1, '}') {
                    return Some("module".into());
                }
                if punct(toks, k + 1, ':') {
                    let mut j = k + 2;
                    while matches!(&toks.get(j)?.tk, Tk::Punct('&' | '*')) || ident(toks, j) == Some("mut") {
                        j += 1;
                    }
                    let name = ident(toks, j)?;
                    return matches!(&toks.get(j + 1)?.tk, Tk::Punct(',' | '}' | ')'))
                        .then(|| name.to_string());
                }
            }
            _ => {}
        }
    }
    None
}

/// Traces the expression of an `entry_point` field (`expr`, token range) at token `site` to its
/// string literals and, for each way it is reached, the shaders of the module it is used with.
///
/// A name that is a parameter of the enclosing function is read from every call of that function
/// in the file, together with the module argument of the same call, so a name is paired with the
/// module it is really used with. Names a `let` of the function binds are followed, including
/// one position of a tuple pattern against each tuple arm of a `match`.
pub fn flows(
    toks: &[Token],
    fns: &[FnInfo],
    expr: (usize, usize),
    site: usize,
    module: Option<&str>,
    bindings: &HashMap<String, BTreeSet<usize>>,
) -> Vec<Flow> {
    let enc = enclosing(fns, site);
    let uses_param = enc.is_some_and(|f| {
        module.is_some_and(|m| f.params.iter().any(|p| p == m))
            || (expr.0..expr.1).any(|k| ident(toks, k).is_some_and(|x| f.params.iter().any(|p| p == x)))
    });
    let mut ctxs = Vec::new();
    if let (true, Some(f)) = (uses_param, enc) {
        for (_, args) in calls_of(toks, &f.name) {
            if args.len() == f.params.len() {
                ctxs.push(Ctx {
                    args: f
                        .params
                        .iter()
                        .cloned()
                        .zip(args.iter().copied())
                        .collect(),
                });
            }
        }
    }
    if ctxs.is_empty() {
        ctxs.push(Ctx {
            args: HashMap::new(),
        });
    }
    let mut out: Vec<Flow> = Vec::new();
    for ctx in &ctxs {
        let mut names = Vec::new();
        candidates(
            toks,
            fns,
            ctx,
            enc.map(|f| f.body),
            expr,
            site,
            0,
            &mut names,
        );
        if names.is_empty() {
            continue;
        }
        let shaders = module.and_then(|m| module_shaders(toks, ctx, m, bindings));
        let flow = Flow { names, shaders };
        if !out.contains(&flow) {
            out.push(flow);
        }
    }
    out
}

/// Shader indexes named by each `let NAME = ... ;` of a file, through `include_wgsl!`/`include_str!`
/// of a path (`path_shader`) or a const naming an inline shader (`const_shader`).
pub fn module_bindings(
    toks: &[Token],
    mut path_shader: impl FnMut(&str) -> Option<usize>,
    const_shader: &HashMap<String, usize>,
) -> HashMap<String, BTreeSet<usize>> {
    let mut out: HashMap<String, BTreeSet<usize>> = HashMap::new();
    for k in 0..toks.len() {
        if ident(toks, k) != Some("let") {
            continue;
        }
        let mut j = k + 1;
        if ident(toks, j) == Some("mut") {
            j += 1;
        }
        let Some(name) = ident(toks, j) else { continue };
        let (mut depth, mut end) = (0i32, toks.len());
        for (e, t) in toks.iter().enumerate().skip(j) {
            match &t.tk {
                t if is_open(t) => depth += 1,
                t if is_close(t) => depth -= 1,
                Tk::Punct(';') if depth <= 0 => {
                    end = e;
                    break;
                }
                _ => {}
            }
            if depth < 0 {
                end = e;
                break;
            }
        }
        for e in j..end {
            match &toks[e].tk {
                Tk::Ident(m)
                    if matches!(m.as_str(), "include_wgsl" | "include_str")
                        && punct(toks, e + 1, '!')
                        && punct(toks, e + 2, '(') =>
                {
                    if let Some(Tk::Str(p, _)) = toks.get(e + 3).map(|t| &t.tk)
                        && let Some(i) = path_shader(p)
                    {
                        out.entry(name.to_string()).or_default().insert(i);
                    }
                }
                Tk::Ident(c) => {
                    if let Some(&i) = const_shader.get(c) {
                        out.entry(name.to_string()).or_default().insert(i);
                    }
                }
                _ => {}
            }
        }
    }
    out
}
