//! wgsl-check: static WGSL syntax + type check for the Rust port, using Naga.
//!
//! Compiler front end only: parses every WGSL source with `naga::front::wgsl`
//! and runs `naga::valid::Validator` (full flags). Nothing touches a GPU,
//! wgpu, or any shader pipeline, so this is NOT GPU / driver validation.
//!
//! Sources are discovered, not listed, by lexing every `.rs` under the root:
//!   * `include_str!("x.wgsl")` / `wgpu::include_wgsl!("x.wgsl")`  (file sources)
//!   * string literals containing `@vertex` / `@fragment` / `@compute` (inline
//!     `const X: &str = r#"..."#`), reported at their real `.rs` line numbers
//!   * `*.wgsl` files nobody includes (reported as unreferenced, still checked)
//! Then cross-checks `entry_point: Some("..")` literals against the module's
//! entry points (name + stage) and vertex -> fragment location interfaces for
//! each `vertex:` / `fragment:` pair named in the same Rust file.
//! `ShaderSource::Wgsl(..)` sites that cannot be traced (format!/concat!/`+`,
//! or entry points taken from variables) are listed as "dynamic".
//!
//! Usage: wgsl-check [ROOT] [-v|--verbose] [--caps all|baseline] [--strict]
//!   ROOT        rust workspace dir (default: two levels above this tool)
//!   -v          print every entry point, binding and IO location
//!   --caps all  validate with every Naga capability (default: baseline,
//!               i.e. none; a shader needing more is reported as such)
//!   --strict    dynamic / unreferenced warnings also fail the run
//! Exit: 0 clean; 1 shader errors, BOM-only files, missing/unreadable shader or Rust
//! files, cross-check errors (or warnings with --strict); 2 usage / bad root.
//! Build/run: `%USERPROFILE%\.cargo\bin\cargo run --release` (no install needed)
//! from this directory (target dir is ../../target/wgsl-check, see .cargo/config.toml).

mod analysis;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{Binding, Module, ShaderStage, TypeInner};

// ---------------------------------------------------------------- lexer ----

#[derive(Clone, Debug, PartialEq)]
enum Tk {
    Ident(String),
    Str(String, usize), // unescaped value, byte offset of content start
    Punct(char),
}

#[derive(Clone, Debug)]
struct Token {
    tk: Tk,
    line: u32,
    #[allow(dead_code)]
    col: u32,
}

/// Minimal Rust lexer: skips comments, handles (raw/byte) strings, chars, lifetimes.
fn lex(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut i = 0;
    let (mut line, mut line_start) = (1u32, 0usize);
    let mut out = Vec::new();
    let col_of = |i: usize, ls: usize| (i - ls) as u32 + 1;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\n' => {
                line += 1;
                i += 1;
                line_start = i;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 0;
                while i < b.len() {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if b[i] == b'\n' {
                            line += 1;
                            line_start = i + 1;
                        }
                        i += 1;
                    }
                }
            }
            b'"' => {
                let (tl, tc) = (line, col_of(i, line_start));
                i = lex_string(src, i, &mut line, &mut line_start, &mut out, tl, tc);
            }
            b'\'' => {
                if b.get(i + 1) == Some(&b'\\') {
                    i += 3; // quote, backslash, escaped char
                    while i < b.len() && b[i] != b'\'' {
                        i += 1;
                    }
                    i += 1;
                } else if let Some(ch) = src[i + 1..].chars().next() {
                    let n = ch.len_utf8();
                    if b.get(i + 1 + n) == Some(&b'\'') {
                        i += n + 2; // 'x'
                    } else {
                        i += 1; // lifetime tick; the ident after it is dropped below
                        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                            i += 1;
                        }
                    }
                } else {
                    i += 1;
                }
            }
            _ if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                // raw / byte string prefixes
                if c == b'r' || c == b'b' {
                    let mut j = i;
                    if b[j] == b'b' {
                        j += 1;
                    }
                    if b.get(j) == Some(&b'r') {
                        let mut k = j + 1;
                        let mut hashes = 0;
                        while b.get(k) == Some(&b'#') {
                            hashes += 1;
                            k += 1;
                        }
                        if b.get(k) == Some(&b'"') {
                            let (tl, tc) = (line, col_of(i, line_start));
                            let start = k + 1;
                            let close = format!("\"{}", "#".repeat(hashes));
                            let end = src[start..]
                                .find(&close)
                                .map(|p| start + p)
                                .unwrap_or(b.len());
                            out.push(Token {
                                tk: Tk::Str(src[start..end].to_string(), start),
                                line: tl,
                                col: tc,
                            });
                            for (n, ch) in src[i..end].bytes().enumerate() {
                                if ch == b'\n' {
                                    line += 1;
                                    line_start = i + n + 1;
                                }
                            }
                            i = (end + close.len()).min(b.len());
                            continue;
                        }
                    } else if c == b'b' && b.get(j) == Some(&b'"') {
                        let (tl, tc) = (line, col_of(i, line_start));
                        i = lex_string(src, j, &mut line, &mut line_start, &mut out, tl, tc);
                        continue;
                    }
                }
                let s = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80)
                {
                    i += 1;
                }
                out.push(Token {
                    tk: Tk::Ident(src[s..i].to_string()),
                    line,
                    col: col_of(s, line_start),
                });
            }
            _ if c.is_ascii_digit() => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
            }
            _ => {
                out.push(Token {
                    tk: Tk::Punct(c as char),
                    line,
                    col: col_of(i, line_start),
                });
                i += 1;
            }
        }
    }
    out
}

/// Lex a normal `"..."` string starting at the opening quote `q`.
fn lex_string(
    src: &str,
    q: usize,
    line: &mut u32,
    line_start: &mut usize,
    out: &mut Vec<Token>,
    tl: u32,
    tc: u32,
) -> usize {
    let b = src.as_bytes();
    let mut i = q + 1;
    let mut val = Vec::new();
    while i < b.len() && b[i] != b'"' {
        if b[i] == b'\\' {
            match b.get(i + 1) {
                Some(b'n') => val.push(b'\n'),
                Some(b't') => val.push(b'\t'),
                Some(b'r') => val.push(b'\r'),
                Some(b'0') => val.push(0),
                Some(b'\n') => {
                    *line += 1;
                    i += 2;
                    *line_start = i;
                    while i < b.len()
                        && (b[i] == b' ' || b[i] == b'\t' || b[i] == b'\r' || b[i] == b'\n')
                    {
                        if b[i] == b'\n' {
                            *line += 1;
                            *line_start = i + 1;
                        }
                        i += 1;
                    }
                    continue;
                }
                Some(&o) => val.push(o),
                None => {}
            }
            i += 2;
            continue;
        }
        if b[i] == b'\n' {
            *line += 1;
            *line_start = i + 1;
        }
        val.push(b[i]);
        i += 1;
    }
    out.push(Token {
        tk: Tk::Str(String::from_utf8_lossy(&val).into_owned(), q + 1),
        line: tl,
        col: tc,
    });
    i + 1
}

// ------------------------------------------------------------ discovery ----

struct Shader {
    /// Display path, `/`-separated, relative to the root.
    path: String,
    /// Const name for inline shaders.
    name: Option<String>,
    /// Source with leading padding so naga lines/cols equal the `.rs` file's.
    text: String,
    /// `.rs` files that define (inline) or include (file) this shader.
    owners: Vec<PathBuf>,
    /// Crate dir owning the definition (nearest Cargo.toml).
    crate_dir: PathBuf,
    #[allow(dead_code)]
    inline: bool,
}

impl Shader {
    fn label(&self) -> String {
        match &self.name {
            Some(n) => format!("{} ({n})", self.path),
            None => self.path.clone(),
        }
    }
}

struct EntryLit {
    file: PathBuf,
    /// Index of the file in the lexed list, and the token index of `entry_point`.
    fi: usize,
    site: usize,
    line: u32,
    /// Token range of the value expression with a `Some( .. )` wrapper removed.
    expr_range: (usize, usize),
    expr: String, // textual form for messages
    stage: Option<ShaderStage>,
    /// `entry_point: None`, which names nothing.
    none: bool,
    /// Every way the expression reaches this field, see `analysis::flows`.
    flows: Vec<analysis::Flow>,
}

#[derive(Default)]
struct Warnings {
    /// Hard failures: a shader source that should exist but is missing or unreadable.
    problems: Vec<String>,
    dynamic: Vec<String>,
    unreferenced: Vec<String>,
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn walk(dir: &Path, skip: &Path, rs: &mut Vec<PathBuf>, wgsl: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if matches!(name.as_str(), "target" | ".git" | "node_modules") || p == skip {
                continue;
            }
            walk(&p, skip, rs, wgsl);
        } else {
            match p.extension().and_then(|x| x.to_str()) {
                Some("rs") => rs.push(p),
                Some("wgsl") => wgsl.push(p),
                _ => {}
            }
        }
    }
}

fn crate_of(root: &Path, file: &Path, cache: &mut HashMap<PathBuf, PathBuf>) -> PathBuf {
    let dir = file.parent().unwrap_or(root).to_path_buf();
    if let Some(c) = cache.get(&dir) {
        return c.clone();
    }
    let mut d = dir.clone();
    let found = loop {
        if d.join("Cargo.toml").is_file() {
            break d.clone();
        }
        if d == root || !d.pop() {
            break root.to_path_buf();
        }
    };
    cache.insert(dir, found.clone());
    found
}

fn has_stage_attr(s: &str) -> bool {
    ["@vertex", "@fragment", "@compute"]
        .iter()
        .any(|a| s.contains(a))
}

fn pad(src: &str, content_start: usize, line: u32, text: &str) -> String {
    let col0 = content_start - src[..content_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let mut s = "\n".repeat(line as usize - 1);
    s.push_str(&" ".repeat(col0));
    s.push_str(text);
    s
}

struct Discovery {
    shaders: Vec<Shader>,
    entries: Vec<EntryLit>,
    /// (rs file) -> shaders usable from that file, by index
    file_shaders: BTreeMap<PathBuf, BTreeSet<usize>>,
    warnings: Warnings,
    sites: usize,
    /// WGSL-looking literals not bound to a const/static (test fixtures, docs): not checked.
    ignored: Vec<String>,
    /// `include_str!` files proved not to be shaders: (display path, evidence).
    nonshader: Vec<(String, String)>,
    /// crate dir -> every string literal in it (entry point names passed by variable).
    crate_strings: HashMap<PathBuf, BTreeSet<String>>,
    /// rs file -> (a, b, line) for `"a", "b"` adjacent literal pairs.
    adjacent: HashMap<PathBuf, Vec<(String, String, u32)>>,
}

/// Records the file `include_str!`/`include_wgsl!` names, as written in `f`. A `.wgsl` file (or any
/// `include_wgsl!`) is a shader. Any other file is read: one with a stage attribute is checked as a
/// shader too, and one without is recorded as a non-shader with that evidence. A file that cannot
/// be found or read leaves the question open, which is a warning.
#[allow(clippy::too_many_arguments)]
fn register_include(
    d: &mut Discovery,
    by_file: &mut HashMap<PathBuf, usize>,
    root: &Path,
    f: &Path,
    krate: &Path,
    line: u32,
    m: &str,
    p: &str,
) {
    let target = f.parent().unwrap_or(root).join(p);
    let Ok(target) = target.canonicalize() else {
        if p.ends_with(".wgsl") || m == "include_wgsl" {
            d.warnings.problems.push(format!(
                "{}:{line}: `{m}!` names missing shader file `{p}`",
                rel(root, f)
            ));
        } else {
            d.warnings.dynamic.push(format!(
                "{}:{line}: `{m}!` names `{p}`, which does not exist, so whether it is a shader is unknown",
                rel(root, f)
            ));
        }
        return;
    };
    let target = PathBuf::from(target.to_string_lossy().trim_start_matches(r"\\?\"));
    let named_wgsl = target.extension().is_some_and(|e| e == "wgsl") || m == "include_wgsl";
    if !by_file.contains_key(&target) {
        let text = match std::fs::read_to_string(&target) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!(
                    "{}:{line}: `{}` is unreadable ({e})",
                    rel(root, f),
                    rel(root, &target)
                );
                if named_wgsl {
                    d.warnings.problems.push(msg);
                } else {
                    d.warnings.dynamic.push(format!(
                        "{msg}, so whether it is a shader is unknown"
                    ));
                }
                return;
            }
        };
        if !named_wgsl && !has_stage_attr(&text) {
            let ext = target
                .extension()
                .map_or("no extension".to_string(), |e| format!(".{}", e.to_string_lossy()));
            let shown = rel(root, &target);
            if !d.nonshader.iter().any(|(p, _)| *p == shown) {
                d.nonshader.push((
                    shown,
                    format!("{ext}, read, no @vertex/@fragment/@compute in it"),
                ));
            }
            return;
        }
        d.shaders.push(Shader {
            path: rel(root, &target),
            name: None,
            text,
            owners: vec![],
            crate_dir: krate.to_path_buf(),
            inline: false,
        });
        by_file.insert(target.clone(), d.shaders.len() - 1);
    }
    let idx = by_file[&target];
    d.shaders[idx].owners.push(f.to_path_buf());
    d.file_shaders.entry(f.to_path_buf()).or_default().insert(idx);
}

fn discover(root: &Path, skip: &Path) -> Result<Discovery, String> {
    let (mut rs, mut wgsl) = (Vec::new(), Vec::new());
    walk(root, skip, &mut rs, &mut wgsl);
    let mut d = Discovery {
        shaders: Vec::new(),
        entries: Vec::new(),
        file_shaders: BTreeMap::new(),
        warnings: Warnings::default(),
        sites: 0,
        ignored: Vec::new(),
        nonshader: Vec::new(),
        crate_strings: HashMap::new(),
        adjacent: HashMap::new(),
    };
    let mut cache = HashMap::new();
    let mut by_file: HashMap<PathBuf, usize> = HashMap::new();
    let mut idents: HashMap<(PathBuf, String), usize> = HashMap::new(); // (crate, ident) -> count
    let mut lexed = Vec::new();
    let mut defs: Vec<(usize, PathBuf)> = Vec::new(); // inline shader idx, const crate

    for f in &rs {
        // Other agents edit this tree concurrently: a vanished/unreadable file is a warning.
        let src = match std::fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                d.warnings.problems.push(format!(
                    "{}: unreadable, so any shaders in it were not scanned ({e})",
                    rel(root, f)
                ));
                continue;
            }
        };
        let toks = lex(&src);
        let krate = crate_of(root, f, &mut cache);
        for t in &toks {
            if let Tk::Ident(n) = &t.tk {
                *idents.entry((krate.clone(), n.clone())).or_default() += 1;
            }
        }
        for (i, t) in toks.iter().enumerate() {
            if let Tk::Str(v, _) = &t.tk {
                if v.len() < 64 && !v.contains(char::is_whitespace) {
                    d.crate_strings
                        .entry(krate.clone())
                        .or_default()
                        .insert(v.clone());
                    if let (Some(Tk::Punct(',')), Some(Tk::Str(w, _))) = (
                        toks.get(i + 1).map(|t| &t.tk),
                        toks.get(i + 2).map(|t| &t.tk),
                    ) {
                        d.adjacent.entry(f.clone()).or_default().push((
                            v.clone(),
                            w.clone(),
                            t.line,
                        ));
                    }
                }
            }
            match &t.tk {
                Tk::Str(val, start) if has_stage_attr(val) => {
                    // const/static name: look back a few tokens
                    let mut name = None;
                    for k in (i.saturating_sub(10)..i).rev() {
                        if matches!(&toks[k].tk, Tk::Ident(w) if w == "const" || w == "static") {
                            if let Some(Tk::Ident(n)) = toks.get(k + 1).map(|t| &t.tk) {
                                name = Some(n.clone());
                            }
                            break;
                        }
                    }
                    let Some(name) = name else {
                        d.ignored.push(format!("{}:{}", rel(root, f), t.line));
                        continue;
                    };
                    let idx = d.shaders.len();
                    d.shaders.push(Shader {
                        path: rel(root, f),
                        name: Some(name),
                        text: pad(&src, *start, t.line, val),
                        owners: vec![f.clone()],
                        crate_dir: krate.clone(),
                        inline: true,
                    });
                    d.file_shaders.entry(f.clone()).or_default().insert(idx);
                    defs.push((idx, krate.clone()));
                }
                Tk::Ident(m) if (m == "include_str" || m == "include_wgsl") => {
                    let is = |k: usize, c: char| matches!(toks.get(k).map(|t| &t.tk), Some(Tk::Punct(p)) if *p == c);
                    if !(is(i + 1, '!') && is(i + 2, '(')) {
                        continue;
                    }
                    match toks.get(i + 3).map(|t| &t.tk) {
                        Some(Tk::Str(p, _)) if is(i + 4, ')') => {
                            register_include(&mut d, &mut by_file, root, f, &krate, t.line, m, p);
                        }
                        _ => {
                            let close = analysis::matching(&toks, i + 2).unwrap_or(toks.len() - 1);
                            match analysis::eval_include(&toks, i + 3, close) {
                                analysis::IncludeArg::Paths(paths) => {
                                    for p in &paths {
                                        register_include(
                                            &mut d, &mut by_file, root, f, &krate, t.line, m, p,
                                        );
                                    }
                                }
                                analysis::IncludeArg::Unresolved(why) => {
                                    d.warnings.dynamic.push(format!(
                                        "{}:{}: `{m}!` argument cannot be resolved ({why}); whether it is a shader is unknown",
                                        rel(root, f),
                                        t.line
                                    ))
                                }
                            }
                        }
                    }
                }
                Tk::Ident(w) if w == "ShaderSource" => {
                    // ShaderSource :: Wgsl ( arg )
                    let seq: Vec<&Tk> = toks[i + 1..].iter().take(5).map(|t| &t.tk).collect();
                    if let [Tk::Punct(':'), Tk::Punct(':'), Tk::Ident(v), Tk::Punct('(')] =
                        seq[..seq.len().min(4)]
                    {
                        if v != "Wgsl" {
                            continue;
                        }
                        d.sites += 1;
                        let (mut depth, mut k) = (1, i + 5);
                        let mut arg = Vec::new();
                        while k < toks.len() {
                            match &toks[k].tk {
                                Tk::Punct('(') => depth += 1,
                                Tk::Punct(')') => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                            arg.push(&toks[k].tk);
                            k += 1;
                        }
                        let dynamic = arg.iter().any(|t| {
                            matches!(t, Tk::Ident(n) if matches!(n.as_str(), "format" | "concat" | "replace" | "push_str" | "join"))
                                || matches!(t, Tk::Punct('+'))
                        });
                        if dynamic {
                            d.warnings.dynamic.push(format!(
                                "{}:{}: ShaderSource::Wgsl argument is assembled at runtime; cannot check",
                                rel(root, f),
                                t.line
                            ));
                        }
                    }
                }
                Tk::Ident(w) if w == "entry_point" => {
                    if !matches!(toks.get(i + 1).map(|t| &t.tk), Some(Tk::Punct(':'))) {
                        continue;
                    }
                    // The value runs to the `,` or closing delimiter of the enclosing struct.
                    let (mut depth, mut end) = (0i32, toks.len());
                    for (k, tk) in toks.iter().enumerate().skip(i + 2) {
                        match &tk.tk {
                            Tk::Punct('(' | '[' | '{') => depth += 1,
                            Tk::Punct(')' | ']' | '}') if depth == 0 => {
                                end = k;
                                break;
                            }
                            Tk::Punct(')' | ']' | '}') => depth -= 1,
                            Tk::Punct(',') if depth == 0 => {
                                end = k;
                                break;
                            }
                            _ => {}
                        }
                    }
                    let mut range = (i + 2, end);
                    let wrapped = matches!(toks.get(range.0).map(|t| &t.tk), Some(Tk::Ident(s)) if s == "Some")
                        && matches!(toks.get(range.0 + 1).map(|t| &t.tk), Some(Tk::Punct('(')))
                        && analysis::matching(&toks, range.0 + 1) == Some(end - 1);
                    if wrapped {
                        range = (range.0 + 2, end - 1);
                    }
                    let none = !wrapped
                        && range.1 == range.0 + 1
                        && matches!(&toks[range.0].tk, Tk::Ident(s) if s == "None");
                    let expr = match (range.1 - range.0, toks.get(range.0).map(|t| &t.tk)) {
                        (1, Some(Tk::Str(v, _))) => format!("\"{v}\""),
                        (1, Some(Tk::Ident(v))) => v.clone(),
                        _ => format!("<expression at line {}>", toks[range.0].line),
                    };
                    let expr = if wrapped { format!("Some({expr})") } else { expr };
                    let mut stage = None;
                    for k in (i.saturating_sub(30)..i).rev() {
                        match &toks[k].tk {
                            Tk::Ident(w)
                                if (w == "vertex" || w == "fragment" || w == "compute")
                                    && matches!(
                                        toks.get(k + 1).map(|t| &t.tk),
                                        Some(Tk::Punct(':'))
                                    ) =>
                            {
                                stage = Some(match w.as_str() {
                                    "vertex" => ShaderStage::Vertex,
                                    "fragment" => ShaderStage::Fragment,
                                    _ => ShaderStage::Compute,
                                });
                                break;
                            }
                            Tk::Ident(w) if w == "ComputePipelineDescriptor" => {
                                stage = Some(ShaderStage::Compute);
                                break;
                            }
                            _ => {}
                        }
                    }
                    d.entries.push(EntryLit {
                        file: f.clone(),
                        fi: lexed.len(),
                        site: i,
                        line: t.line,
                        expr_range: range,
                        expr,
                        stage,
                        none,
                        flows: Vec::new(),
                    });
                }
                _ => {}
            }
        }
        lexed.push((f.clone(), krate, toks));
    }

    // Unreferenced .wgsl files: still checked.
    for w in &wgsl {
        let w = PathBuf::from(
            w.canonicalize()
                .unwrap_or(w.clone())
                .to_string_lossy()
                .trim_start_matches(r"\\?\"),
        );
        if !by_file.contains_key(&w) {
            let Ok(text) = std::fs::read_to_string(&w) else {
                d.warnings.problems.push(format!(
                    "{}: shader file is unreadable, not checked",
                    rel(root, &w)
                ));
                continue;
            };
            d.warnings.unreferenced.push(format!(
                "{}: no Rust include_str!/include_wgsl! references this file",
                rel(root, &w)
            ));
            d.shaders.push(Shader {
                path: rel(root, &w),
                name: None,
                text,
                owners: vec![],
                crate_dir: crate_of(root, &w, &mut cache),
                inline: false,
            });
        }
    }

    // Inline consts used from other files of the same crate (e.g. `pub(crate) const COPY_WGSL`).
    for (idx, krate) in &defs {
        let Some(name) = d.shaders[*idx].name.clone() else {
            continue;
        };
        if name.starts_with("inline@") {
            continue;
        }
        let uses = idents
            .get(&(krate.clone(), name.clone()))
            .copied()
            .unwrap_or(0);
        if uses <= 1 {
            d.warnings.unreferenced.push(format!(
                "{}: const `{name}` is never used",
                d.shaders[*idx].label()
            ));
        }
        for (f, k, toks) in &lexed {
            if k == krate
                && toks
                    .iter()
                    .any(|t| matches!(&t.tk, Tk::Ident(n) if *n == name))
            {
                d.file_shaders.entry(f.clone()).or_default().insert(*idx);
            }
        }
    }

    // Trace every `entry_point` value to its literals and the module it is used with.
    let mut const_by_crate: HashMap<PathBuf, HashMap<String, usize>> = HashMap::new();
    for (idx, krate) in &defs {
        if let Some(name) = &d.shaders[*idx].name {
            const_by_crate
                .entry(krate.clone())
                .or_default()
                .insert(name.clone(), *idx);
        }
    }
    let no_consts = HashMap::new();
    let mut per_file = Vec::new();
    for (f, krate, toks) in &lexed {
        let fns = analysis::fn_table(toks);
        let dir = f.parent().unwrap_or(root).to_path_buf();
        let bindings = analysis::module_bindings(
            toks,
            |p| {
                let t = dir.join(p).canonicalize().ok()?;
                let t = PathBuf::from(t.to_string_lossy().trim_start_matches(r"\\?\"));
                by_file.get(&t).copied()
            },
            const_by_crate.get(krate).unwrap_or(&no_consts),
        );
        per_file.push((fns, bindings));
    }
    for e in &mut d.entries {
        if e.none {
            continue;
        }
        let toks = &lexed[e.fi].2;
        let (fns, bindings) = &per_file[e.fi];
        let module = analysis::module_field(toks, e.site);
        e.flows = analysis::flows(toks, fns, e.expr_range, e.site, module.as_deref(), bindings);
    }
    Ok(d)
}

// ------------------------------------------------------------- checking ----

fn ty_name(m: &Module, ty: naga::Handle<naga::Type>) -> String {
    let t = &m.types[ty];
    let sc = |s: &naga::Scalar| {
        use naga::ScalarKind::*;
        let k = match s.kind {
            Float => "f",
            Sint => "i",
            Uint => "u",
            Bool => return "bool".to_string(),
            _ => "?",
        };
        format!("{k}{}", s.width as u32 * 8)
    };
    match &t.inner {
        TypeInner::Scalar(s) => sc(s),
        TypeInner::Vector { size, scalar } => format!("vec{}<{}>", *size as u32, sc(scalar)),
        TypeInner::Matrix {
            columns,
            rows,
            scalar,
        } => format!("mat{}x{}<{}>", *columns as u32, *rows as u32, sc(scalar)),
        TypeInner::Array { base, .. } => format!("array<{}>", ty_name(m, *base)),
        TypeInner::Struct { .. } => t.name.clone().unwrap_or_else(|| "struct".into()),
        TypeInner::Image {
            dim,
            arrayed,
            class,
        } => {
            format!(
                "texture({dim:?}{},{class:?})",
                if *arrayed { ",array" } else { "" }
            )
        }
        TypeInner::Sampler { comparison } => if *comparison {
            "sampler_comparison"
        } else {
            "sampler"
        }
        .into(),
        other => format!("{other:?}").chars().take(30).collect(),
    }
}

/// Flatten an entry point's IO to (location, type) pairs plus builtin names.
fn io_of(
    m: &Module,
    ty: naga::Handle<naga::Type>,
    binding: &Option<Binding>,
    out: &mut Vec<(Option<u32>, String, naga::Handle<naga::Type>)>,
) {
    match binding {
        Some(Binding::Location { location, .. }) => out.push((Some(*location), ty_name(m, ty), ty)),
        Some(Binding::BuiltIn(b)) => out.push((None, format!("@builtin({b:?})"), ty)),
        None => {
            if let TypeInner::Struct { members, .. } = &m.types[ty].inner {
                for mem in members {
                    io_of(m, mem.ty, &mem.binding, out);
                }
            }
        }
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

struct Outcome {
    parsed: Option<Module>,
    info: Option<naga::valid::ModuleInfo>,
    errors: Vec<String>,
    /// Source began with a BOM (already counted in `errors`); the rest was still checked.
    bom: bool,
}

impl Outcome {
    /// Errors other than the recoverable BOM.
    fn real_errors(&self) -> usize {
        self.errors.len() - usize::from(self.bom)
    }
}

fn check_shader(s: &Shader, caps: Capabilities) -> Outcome {
    let mut o = Outcome {
        parsed: None,
        info: None,
        errors: vec![],
        bom: false,
    };
    let path = s.path.as_str();
    // Naga rejects a leading U+FEFF, so include_str!/include_wgsl! of such a file fails at
    // runtime. Report it, then keep checking the rest with the BOM blanked out.
    let blanked;
    let text: &str = if s.text.starts_with('\u{feff}') {
        o.bom = true;
        o.errors.push(format!(
            "{path}:1:1: error[encoding]: file starts with a UTF-8 BOM (U+FEFF); Naga's WGSL parser rejects it, remove the BOM"
        ));
        blanked = format!(" {}", &s.text['\u{feff}'.len_utf8()..]);
        &blanked
    } else {
        &s.text
    };
    let module = match naga::front::wgsl::parse_str(text) {
        Ok(m) => m,
        Err(e) => {
            let loc = e
                .location(text)
                .map(|l| format!("{}:{}:{}", path, l.line_number, l.line_position))
                .unwrap_or_else(|| path.to_string());
            o.errors.push(format!(
                "{loc}: error[wgsl]: {}\n{}",
                e.message(),
                indent(&e.emit_to_string_with_path(text, path))
            ));
            return o;
        }
    };
    let mut v = Validator::new(ValidationFlags::all(), caps);
    match v.validate(&module) {
        Ok(info) => o.info = Some(info),
        Err(e) => {
            let loc = e
                .location(text)
                .map(|l| format!("{}:{}:{}", path, l.line_number, l.line_position))
                .unwrap_or_else(|| path.to_string());
            let mut note = String::new();
            if caps != Capabilities::all()
                && Validator::new(ValidationFlags::all(), Capabilities::all())
                    .validate(&module)
                    .is_ok()
            {
                note = " (valid only with extra device capabilities)".to_string();
            }
            o.errors.push(format!(
                "{loc}: error[validate]: {}{note}\n{}",
                first_line(&e.as_inner().to_string()),
                indent(&e.emit_to_string_with_path(text, path))
            ));
        }
    }
    if module.entry_points.is_empty() {
        o.errors.push(format!(
            "{path}: error[interface]: module has no entry points"
        ));
    }
    o.parsed = Some(module);
    o
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn describe(o: &Outcome, verbose: bool) -> String {
    let Some(m) = &o.parsed else {
        return String::new();
    };
    let mut out = String::new();
    let eps: Vec<String> = m
        .entry_points
        .iter()
        .map(|e| format!("{}:{:?}", e.name, e.stage))
        .collect();
    let _ = write!(out, "[{}]", eps.join(" "));
    if !verbose {
        return out;
    }
    for (i, ep) in m.entry_points.iter().enumerate() {
        let _ = write!(out, "\n      {:?} `{}`", ep.stage, ep.name);
        if ep.stage == ShaderStage::Compute {
            let _ = write!(out, " workgroup_size{:?}", ep.workgroup_size);
        }
        let mut ins = Vec::new();
        for a in &ep.function.arguments {
            io_of(m, a.ty, &a.binding, &mut ins);
        }
        let mut outs = Vec::new();
        if let Some(r) = &ep.function.result {
            io_of(m, r.ty, &r.binding, &mut outs);
        }
        let fmt = |v: &[(Option<u32>, String, _)]| {
            v.iter()
                .map(|(l, n, _)| {
                    l.map(|l| format!("@location({l}) {n}"))
                        .unwrap_or_else(|| n.clone())
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = write!(
            out,
            "\n        in : {}\n        out: {}",
            fmt(&ins),
            fmt(&outs)
        );
        if let Some(info) = &o.info {
            let fi = info.get_entry_point(i);
            for (h, g) in m.global_variables.iter() {
                if let Some(b) = &g.binding {
                    if !fi[h].is_empty() {
                        let _ = write!(
                            out,
                            "\n        @group({}) @binding({}) {:?} {}: {}",
                            b.group,
                            b.binding,
                            g.space,
                            g.name.as_deref().unwrap_or("_"),
                            ty_name(m, g.ty)
                        );
                    }
                }
            }
        }
    }
    out
}

fn main() -> ExitCode {
    let mut root: Option<PathBuf> = None;
    let (mut verbose, mut strict, mut all_caps) = (false, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-v" | "--verbose" => verbose = true,
            "--strict" => strict = true,
            "--caps" => match args.next().as_deref() {
                Some("all") => all_caps = true,
                Some("baseline") => all_caps = false,
                _ => return usage("--caps takes `all` or `baseline`"),
            },
            "-h" | "--help" => return usage(""),
            _ if a.starts_with('-') => return usage(&format!("unknown option {a}")),
            _ => root = Some(PathBuf::from(a)),
        }
    }
    let tool_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = root.unwrap_or_else(|| tool_dir.join("../..").to_path_buf());
    let Ok(root) = root.canonicalize() else {
        return usage(&format!("root not found: {}", root.display()));
    };
    let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
    let skip = PathBuf::from(
        tool_dir
            .canonicalize()
            .map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string())
            .unwrap_or_default(),
    );

    let d = match discover(&root, &skip) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("wgsl-check: {e}");
            return ExitCode::from(2);
        }
    };
    let caps = if all_caps {
        Capabilities::all()
    } else {
        Capabilities::empty()
    };
    println!(
        "wgsl-check (naga 31.0.1, caps={}): {} WGSL sources under {}",
        if all_caps { "all" } else { "baseline" },
        d.shaders.len(),
        root.display()
    );

    for p in &d.warnings.problems {
        println!("FAIL  {p}");
    }
    let mut outcomes = Vec::new();
    let (mut clean, mut bom_only, mut failed, mut eps) = (0, 0, 0, 0);
    for s in &d.shaders {
        let o = check_shader(s, caps);
        eps += o.parsed.as_ref().map_or(0, |m| m.entry_points.len());
        if o.errors.is_empty() {
            clean += 1;
            println!("ok    {} {}", s.label(), describe(&o, verbose));
        } else {
            if o.real_errors() == 0 {
                bom_only += 1;
                println!(
                    "FAIL  {} (BOM only: checks clean once the BOM is removed) {}",
                    s.label(),
                    describe(&o, verbose)
                );
            } else {
                failed += 1;
                println!("FAIL  {}", s.label());
            }
            for e in &o.errors {
                println!("{e}");
            }
        }
        outcomes.push(o);
    }

    // entry-point / interface cross-check against Rust call sites
    println!("\nEntry point cross-check (Rust entry_point literals vs module entry points):");
    let mut cross_errors = 0;
    let mut n_pairs = 0;
    let mut warn: Vec<String> = Vec::new();
    let mut by_file: BTreeMap<&PathBuf, Vec<&EntryLit>> = BTreeMap::new();
    for e in &d.entries {
        by_file.entry(&e.file).or_default().push(e);
    }
    let empty = BTreeSet::new();
    let mut names_checked = 0usize;
    for (file, lits) in &by_file {
        let cands: Vec<usize> = d
            .file_shaders
            .get(*file)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        for e in lits {
            if e.none {
                continue;
            }
            let at = format!("{}:{}", rel(&root, &e.file), e.line);
            let stage_text = e.stage.map_or("stage ?".to_string(), |s| format!("{s:?}"));
            if e.flows.is_empty() {
                warn.push(format!(
                    "{at}: entry_point {} ({stage_text}) cannot be traced to any string literal, so no shader entry was checked for it",
                    e.expr
                ));
                continue;
            }
            for flow in &e.flows {
                // A traced module is checked exactly: every shader it can be must have the entry.
                // Without a traced module the shaders the file uses are the candidates, any one will do.
                let exact = flow.shaders.is_some();
                let targets: Vec<usize> = match &flow.shaders {
                    Some(set) => set.iter().copied().collect(),
                    None => cands.clone(),
                };
                for name in &flow.names {
                    names_checked += 1;
                    let mut ok = 0;
                    let mut unparsed = 0;
                    let mut wrong_stage = Vec::new();
                    let mut lacking = Vec::new();
                    for &i in &targets {
                        let Some(m) = &outcomes[i].parsed else {
                            unparsed += 1;
                            continue;
                        };
                        let named: Vec<_> =
                            m.entry_points.iter().filter(|p| &p.name == name).collect();
                        if named.iter().any(|p| e.stage.is_none_or(|s| s == p.stage)) {
                            ok += 1;
                        } else {
                            if !named.is_empty() {
                                wrong_stage.extend(named.iter().map(|p| p.stage));
                            }
                            lacking.push(d.shaders[i].label());
                        }
                    }
                    let passed = if exact { lacking.is_empty() } else { ok > 0 };
                    if passed && (ok > 0 || exact && unparsed == 0) {
                        continue;
                    }
                    if unparsed > 0 && !passed {
                        warn.push(format!(
                            "{at}: entry_point name \"{name}\" not verified: a shader of this module failed to parse"
                        ));
                        continue;
                    }
                    if targets.is_empty() {
                        warn.push(format!(
                            "{at}: entry_point name \"{name}\" has no shader this file uses to be checked against"
                        ));
                        continue;
                    }
                    cross_errors += 1;
                    println!(
                        "FAIL  {at}: entry_point \"{name}\" ({stage_text}) is not an entry point of {}{}",
                        lacking.join(", "),
                        if wrong_stage.is_empty() {
                            String::new()
                        } else {
                            format!("; it exists only as {wrong_stage:?}")
                        }
                    );
                }
            }
        }
    }

    // Vertex -> fragment location interface, per module. A single vertex entry point pairs with
    // every fragment entry point the crate names; with several, adjacent `"vs", "fs"` literals pair.
    let mut unnamed = Vec::new();
    for (i, o) in outcomes.iter().enumerate() {
        let Some(m) = &o.parsed else { continue };
        let strings = d
            .crate_strings
            .get(&d.shaders[i].crate_dir)
            .unwrap_or(&empty);
        for ep in &m.entry_points {
            if !strings.contains(&ep.name) {
                unnamed.push(format!(
                    "{}: entry point `{}` ({:?}) is not named by any string literal in its crate",
                    d.shaders[i].label(),
                    ep.name,
                    ep.stage
                ));
            }
        }
        let named_of = |st: ShaderStage| -> Vec<&naga::EntryPoint> {
            m.entry_points
                .iter()
                .filter(|p| p.stage == st && strings.contains(&p.name))
                .collect()
        };
        let (vs, fs) = (
            named_of(ShaderStage::Vertex),
            named_of(ShaderStage::Fragment),
        );
        let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
        if vs.len() == 1 {
            for f in &fs {
                pairs.insert((vs[0].name.clone(), f.name.clone()));
            }
        } else {
            for file in &d.shaders[i].owners {
                for (a, b, _) in d.adjacent.get(file).into_iter().flatten() {
                    if vs.iter().any(|v| &v.name == a) && fs.iter().any(|f| &f.name == b) {
                        pairs.insert((a.clone(), b.clone()));
                    }
                }
            }
        }
        for (vn, fnn) in &pairs {
            let ve = vs.iter().find(|p| &p.name == vn).unwrap();
            let fe = fs.iter().find(|p| &p.name == fnn).unwrap();
            let mut vo = Vec::new();
            if let Some(r) = &ve.function.result {
                io_of(m, r.ty, &r.binding, &mut vo);
            }
            let mut fi = Vec::new();
            for a in &fe.function.arguments {
                io_of(m, a.ty, &a.binding, &mut fi);
            }
            for (loc, tn, ty) in fi.iter().filter(|x| x.0.is_some()) {
                let loc = loc.unwrap();
                match vo.iter().find(|x| x.0 == Some(loc)) {
                    None => {
                        cross_errors += 1;
                        println!(
                            "FAIL  {}: fragment `{fnn}` reads @location({loc}) {tn} that vertex `{vn}` does not write",
                            d.shaders[i].label()
                        );
                    }
                    Some((_, vtn, vty)) if m.types[*vty].inner != m.types[*ty].inner => {
                        cross_errors += 1;
                        println!(
                            "FAIL  {}: @location({loc}) mismatch: vertex `{vn}` writes {vtn}, fragment `{fnn}` reads {tn}",
                            d.shaders[i].label()
                        );
                    }
                    _ => {}
                }
            }
            n_pairs += 1;
        }
    }
    if cross_errors == 0 {
        println!(
            "ok    {} entry_point sites traced, {names_checked} names verified against their shader and stage; {} vertex->fragment IO pairs consistent",
            d.entries.len(),
            n_pairs
        );
    }
    if verbose {
        for (p, why) in &d.nonshader {
            println!("note  {p}: include_str! file is not a shader ({why})");
        }
        for s in &d.ignored {
            println!(
                "note  {s}: WGSL-looking string literal not bound to a const/static (test fixture?); not checked"
            );
        }
    }

    println!("\nWarnings:");
    let mut nwarn = 0;
    for w in d
        .warnings
        .dynamic
        .iter()
        .chain(&warn)
        .chain(&unnamed)
        .chain(&d.warnings.unreferenced)
    {
        println!("warn  {w}");
        nwarn += 1;
    }
    if nwarn == 0 {
        println!("none");
    }

    let problems = d.warnings.problems.len();
    println!("\nSummary:");
    println!("  sources discovered        : {}", d.shaders.len());
    println!(
        "  fully clean               : {clean}  (parse, type-check and validate with no diagnostics)"
    );
    println!(
        "  BOM only                  : {bom_only}  (fail as shipped; clean once the leading BOM is removed)"
    );
    println!(
        "  failed                    : {failed}  (syntax / type / validation / interface errors)"
    );
    println!(
        "  missing or unreadable     : {problems}  (shader files or Rust files that could not be read)"
    );
    println!("  entry points (all sources): {eps}");
    println!("  ShaderSource::Wgsl sites  : {}", d.sites);
    println!(
        "  non-shader includes       : {}  (include_str! files read and shown to hold no shader)",
        d.nonshader.len()
    );
    println!("  cross-check errors        : {cross_errors}");
    println!("  warnings                  : {nwarn}");
    println!(
        "  ignored literals          : {}  (WGSL-looking strings not bound to a const)",
        d.ignored.len()
    );
    println!(
        "Note: static Naga syntax/type validation only; this is not GPU or driver shader validation."
    );
    if failed > 0 || bom_only > 0 || problems > 0 || cross_errors > 0 || (strict && nwarn > 0) {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn usage(msg: &str) -> ExitCode {
    if !msg.is_empty() {
        eprintln!("wgsl-check: {msg}");
    }
    eprintln!("usage: wgsl-check [ROOT] [-v|--verbose] [--caps all|baseline] [--strict]");
    if msg.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
