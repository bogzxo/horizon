//! The TextMate tokenizer: the algorithm of `vscode-textmate` (which TextMateSharp ports) over the Oniguruma compatible
//! regex engine in `textmate_regex`.
//!
//! A [`Engine`] is one root grammar compiled into an arena of rules. Compiling follows `RuleFactory`: `$self`, `$base`,
//! `#name`, `scope` and `scope#name` includes (across grammars, which a [`GrammarSource`] supplies), repositories local to
//! a rule, includes that resolve to nothing leaving a rule with missing patterns that is dropped when it has none left,
//! and injections (`injections` of the root grammar and the grammars whose `injectTo` names it, selected by scope selectors
//! with `L:`/`R:` priority). Regexes are compiled the first time they are searched for, and one that the engine refuses is
//! reported through [`Engine::unsupported`], the rule it belongs to then never matches.
//!
//! A line is tokenized the way `_tokenizeString` does: the text has a newline on the end, `\G` is allowed only where the
//! last `begin` ended (or at the start of a line a `begin` consumed the end of), `\A` only at the very start of the first
//! line, `while` rules are checked at the start of a line, a rule that pushes or pops without advancing ends the line,
//! captures can be retokenized by their own patterns, and names take `$1` and `${1:/upcase}`.
//!
//! Where this differs from `vscode-textmate`: execution is bounded by step budgets instead of a clock, and a line that
//! runs out of budget is left in the scope it had reached, which the caller is told about; a regex match is reused for a
//! later search of the same line when it is still the first match, which does not change a result; the `disabled` key
//! (which `vscode-textmate` never reads) is ignored.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use crate::scopes::SyntaxScopes;
use crate::textmate::{
    CaptureRule, GrammarRule, OpenRules, TextMateGrammar, UnsupportedPattern,
};
use crate::textmate_regex::{
    Exhausted, Match, MatchContext, Regex, has_back_references, resolve_back_references,
};
use crate::{SyntaxKind, SyntaxSpan, bracket_kind};

/// How many steps one regex search may take.
pub(crate) const SEARCH_STEPS: u64 = 300_000;
/// How many steps one line (or one piece of a long line) may take in all.
pub(crate) const LINE_STEPS: u64 = 3_000_000;
/// How many rules may be open at once.
const MAX_FRAMES: usize = 256;
/// How many dynamic (back reference) regexes are kept.
const MAX_DYNAMIC_REGEXES: usize = 256;

/// Where a grammar's includes and injections come from.
pub(crate) trait GrammarSource: Send + Sync {
    /// The grammar with this scope name.
    fn grammar(&self, scope: &str) -> Option<Arc<TextMateGrammar>>;
    /// The scope names of the grammars that inject into `target` (their `injectTo` names it).
    fn injectors(&self, target: &str) -> Vec<String>;
}

/// A source of one grammar, for a grammar that is not part of a registry.
pub(crate) struct SingleSource(pub(crate) Arc<TextMateGrammar>);

impl GrammarSource for SingleSource {
    fn grammar(&self, scope: &str) -> Option<Arc<TextMateGrammar>> {
        (self.0.scope_name == scope).then(|| Arc::clone(&self.0))
    }

    fn injectors(&self, _target: &str) -> Vec<String> {
        Vec::new()
    }
}

/* ------------------------------------------------------------------ scope lists */

/// The scopes a token has, as a list that shares its tail with the list it grew from.
#[derive(Debug)]
pub(crate) struct ScopeNode {
    name: Arc<str>,
    parent: ScopeList,
    depth: u32,
    resolved: OnceLock<(SyntaxKind, bool)>,
}

pub(crate) type ScopeList = Option<Arc<ScopeNode>>;

fn push_scopes(list: &ScopeList, scopes: &str) -> ScopeList {
    let mut cur = list.clone();
    for part in scopes.split_whitespace() {
        let depth = cur.as_ref().map_or(0, |n| n.depth) + 1;
        cur = Some(Arc::new(ScopeNode {
            name: Arc::from(part),
            parent: cur,
            depth,
            resolved: OnceLock::new(),
        }));
    }
    cur
}

fn scope_names(list: &ScopeList) -> Vec<&str> {
    let mut out = Vec::new();
    let mut cur = list.as_deref();
    while let Some(n) = cur {
        out.push(&*n.name);
        cur = n.parent.as_deref();
    }
    out.reverse();
    out
}

fn scopes_equal(a: &ScopeList, b: &ScopeList) -> bool {
    let (mut x, mut y) = (a.as_ref(), b.as_ref());
    loop {
        match (x, y) {
            (None, None) => return true,
            (Some(p), Some(q)) => {
                if Arc::ptr_eq(p, q) {
                    return true;
                }
                if p.name != q.name {
                    return false;
                }
                x = p.parent.as_ref();
                y = q.parent.as_ref();
            }
            _ => return false,
        }
    }
}

/// The kind and bracket flag of a scope list, as `TextMateHighlighter.ResolveScopes` does.
fn resolve_scopes(list: &ScopeList) -> (SyntaxKind, bool) {
    let Some(node) = list else {
        return (SyntaxKind::Name, true);
    };
    *node.resolved.get_or_init(|| {
        if node.depth <= 1 {
            return (SyntaxKind::Name, true);
        }
        let names = scope_names(list);
        (
            SyntaxScopes::kind_of(&names),
            SyntaxScopes::holds_brackets(&names),
        )
    })
}

/* ------------------------------------------------------------------ frames */

/// One open rule, as kept between lines.
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    rule: u32,
    end_rule: Option<Arc<str>>,
    name_scopes: ScopeList,
    content_scopes: ScopeList,
    begin_captured_eol: bool,
}

/// A frame and where it was entered, which only means something within one line.
#[derive(Clone, Debug)]
struct Work {
    frame: Frame,
    enter_pos: i64,
    anchor_pos: i64,
}

impl Work {
    fn fresh(frame: &Frame) -> Self {
        Self {
            frame: frame.clone(),
            enter_pos: -1,
            anchor_pos: -1,
        }
    }
}

pub(crate) fn frames_equal(a: &[Frame], b: &[Frame]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.rule == y.rule && x.end_rule == y.end_rule)
        && match (a.last(), b.last()) {
            (Some(x), Some(y)) => scopes_equal(&x.content_scopes, &y.content_scopes),
            _ => true,
        }
}

/// Whether either state can stand for the other without anything read from it later being different.
pub(crate) fn frames_same(a: &[Frame], b: &[Frame]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.rule == y.rule
                && x.begin_captured_eol == y.begin_captured_eol
                && x.end_rule == y.end_rule
                && scopes_equal(&x.name_scopes, &y.name_scopes)
                && scopes_equal(&x.content_scopes, &y.content_scopes)
        })
}

/// What the public fields of a state say, from the frames behind it.
pub(crate) fn describe_frames(
    frames: &[Frame],
    root: &str,
) -> (Vec<String>, Option<String>, Option<String>) {
    let Some(top) = frames.last() else {
        return (vec![root.to_owned()], None, None);
    };
    let scopes = scope_names(&top.content_scopes)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let end = top.end_rule.as_deref().map(str::to_owned);
    let end_scope = top
        .name_scopes
        .as_ref()
        .map(|n| n.name.to_string())
        .or_else(|| top.content_scopes.as_ref().map(|n| n.name.to_string()));
    (scopes, end, end_scope)
}

/* ------------------------------------------------------------------ rules */

#[derive(Clone, Debug)]
struct Template {
    raw: String,
    dynamic: bool,
}

impl Template {
    fn new(raw: &str) -> Option<Self> {
        (!raw.is_empty()).then(|| Self {
            raw: raw.to_owned(),
            dynamic: has_capture_refs(raw),
        })
    }

    /// The name with `$1` and `${1:/upcase}` replaced by what the match captured.
    fn expand<'a>(&'a self, text: &str, caps: &[Option<(usize, usize)>]) -> Cow<'a, str> {
        if !self.dynamic {
            return Cow::Borrowed(&self.raw);
        }
        let b = self.raw.as_bytes();
        let mut out = String::with_capacity(self.raw.len() + 8);
        let mut i = 0;
        let mut last = 0;
        while i < b.len() {
            if b[i] != b'$' {
                i += 1;
                continue;
            }
            let (digits_at, braced) = if b.get(i + 1) == Some(&b'{') {
                (i + 2, true)
            } else {
                (i + 1, false)
            };
            let mut j = digits_at;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j == digits_at {
                i += 1;
                continue;
            }
            let index: usize = self.raw[digits_at..j].parse().unwrap_or(usize::MAX);
            let mut command = None;
            let mut end = j;
            if braced {
                let rest = &self.raw[j..];
                if let Some(r) = rest.strip_prefix(":/downcase}") {
                    command = Some(false);
                    end = self.raw.len() - r.len();
                } else if let Some(r) = rest.strip_prefix(":/upcase}") {
                    command = Some(true);
                    end = self.raw.len() - r.len();
                } else {
                    i += 1;
                    continue;
                }
            }
            out.push_str(&self.raw[last..i]);
            match caps.get(index).copied().flatten() {
                Some((s, e)) => {
                    let piece = text[s..e].trim_start_matches('.');
                    match command {
                        Some(true) => out.push_str(&piece.to_uppercase()),
                        Some(false) => out.push_str(&piece.to_lowercase()),
                        None => out.push_str(piece),
                    }
                }
                None => out.push_str(&self.raw[i..end]),
            }
            last = end;
            i = end;
        }
        out.push_str(&self.raw[last..]);
        Cow::Owned(out)
    }
}

/// Whether a name has `$1` or `${1:/upcase}` in it (`CAPTURING_REGEX_SOURCE`).
fn has_capture_refs(raw: &str) -> bool {
    let b = raw.as_bytes();
    (0..b.len()).any(|i| {
        b[i] == b'$'
            && match b.get(i + 1) {
                Some(d) if d.is_ascii_digit() => true,
                Some(b'{') => {
                    let mut j = i + 2;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    j > i + 2
                        && (raw[j..].starts_with(":/downcase}")
                            || raw[j..].starts_with(":/upcase}"))
                }
                _ => false,
            }
    })
}

#[derive(Debug)]
struct Capture {
    name: Option<Template>,
    content_name: Option<Template>,
    retokenize: Option<u32>,
}

#[derive(Debug)]
struct EndSpec {
    source: String,
    back_refs: bool,
    slot: Option<u32>,
}

#[derive(Debug)]
enum Kind {
    Container,
    Match {
        slot: u32,
    },
    BeginEnd {
        begin: u32,
        end: Option<EndSpec>,
        end_last: bool,
    },
    BeginWhile {
        begin: u32,
        cond: Option<EndSpec>,
    },
}

#[derive(Debug)]
struct Rule {
    kind: Kind,
    name: Option<Template>,
    content_name: Option<Template>,
    /// The captures of a match, or the begin captures.
    captures: Vec<Option<Capture>>,
    /// The end captures, or the while captures.
    end_captures: Vec<Option<Capture>>,
    children: Vec<u32>,
    has_missing: bool,
    flat: OnceLock<Vec<u32>>,
}

impl Rule {
    fn container() -> Self {
        Self {
            kind: Kind::Container,
            name: None,
            content_name: None,
            captures: Vec::new(),
            end_captures: Vec::new(),
            children: Vec::new(),
            has_missing: false,
            flat: OnceLock::new(),
        }
    }
}

#[derive(Debug)]
struct Slot {
    source: String,
    scope: Option<String>,
    regex: OnceLock<Option<Regex>>,
}

/* ------------------------------------------------------------------ scope selectors */

#[derive(Clone, Debug)]
enum Selector {
    Names(Vec<String>),
    Not(Box<Selector>),
    And(Vec<Selector>),
    Or(Vec<Selector>),
}

#[derive(Clone, Debug)]
struct Matcher {
    selector: Selector,
    priority: i32,
}

fn scope_matches(scope: &str, wanted: &str) -> bool {
    scope == wanted
        || (scope.len() > wanted.len()
            && scope.starts_with(wanted)
            && scope.as_bytes()[wanted.len()] == b'.')
}

impl Selector {
    fn eval(&self, scopes: &[&str]) -> bool {
        match self {
            Selector::Names(ids) => {
                if scopes.len() < ids.len() {
                    return false;
                }
                let mut last = 0;
                ids.iter().all(|id| {
                    for (i, s) in scopes.iter().enumerate().skip(last) {
                        if scope_matches(s, id) {
                            last = i + 1;
                            return true;
                        }
                    }
                    false
                })
            }
            Selector::Not(s) => !s.eval(scopes),
            Selector::And(v) => v.iter().all(|s| s.eval(scopes)),
            Selector::Or(v) => v.iter().any(|s| s.eval(scopes)),
        }
    }
}

fn selector_tokens(src: &str) -> Vec<String> {
    let chars: Vec<char> = src.chars().collect();
    let ident_start = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (c == 'L' || c == 'R') && chars.get(i + 1) == Some(&':') {
            out.push(format!("{c}:"));
            i += 2;
        } else if ident_start(c) {
            let start = i;
            i += 1;
            while i < chars.len() && (ident_start(chars[i]) || chars[i] == '-') {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        } else if matches!(c, ',' | '|' | '-' | '(' | ')') {
            out.push(c.to_string());
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

struct SelectorParser {
    tokens: Vec<String>,
    at: usize,
}

impl SelectorParser {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).map(String::as_str)
    }

    fn is_ident(token: &str) -> bool {
        token
            .chars()
            .any(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))
            && token
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
    }

    fn operand(&mut self) -> Option<Selector> {
        match self.peek()? {
            "-" => {
                self.at += 1;
                let inner = self.operand()?;
                Some(Selector::Not(Box::new(inner)))
            }
            "(" => {
                self.at += 1;
                let inner = self.inner();
                if self.peek() == Some(")") {
                    self.at += 1;
                }
                Some(inner)
            }
            t if Self::is_ident(t) => {
                let mut ids = Vec::new();
                while let Some(t) = self.peek() {
                    if !Self::is_ident(t) {
                        break;
                    }
                    ids.push(t.to_owned());
                    self.at += 1;
                }
                Some(Selector::Names(ids))
            }
            _ => None,
        }
    }

    fn conjunction(&mut self) -> Selector {
        let mut all = Vec::new();
        while let Some(m) = self.operand() {
            all.push(m);
        }
        Selector::And(all)
    }

    fn inner(&mut self) -> Selector {
        let mut any = Vec::new();
        loop {
            let start = self.at;
            let c = self.conjunction();
            if self.at == start && !matches!(self.peek(), Some("|" | ",")) {
                break;
            }
            any.push(c);
            if matches!(self.peek(), Some("|" | ",")) {
                while matches!(self.peek(), Some("|" | ",")) {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
        Selector::Or(any)
    }
}

fn parse_selectors(src: &str) -> Vec<Matcher> {
    let mut p = SelectorParser {
        tokens: selector_tokens(src),
        at: 0,
    };
    let mut out = Vec::new();
    while p.peek().is_some() {
        let mut priority = 0;
        match p.peek() {
            Some("L:") => {
                priority = -1;
                p.at += 1;
            }
            Some("R:") => {
                priority = 1;
                p.at += 1;
            }
            _ => {}
        }
        let selector = p.conjunction();
        out.push(Matcher { selector, priority });
        if p.peek() == Some(",") {
            p.at += 1;
        } else {
            break;
        }
    }
    out
}

#[derive(Debug)]
struct Injection {
    matcher: Matcher,
    rule: u32,
}

/* ------------------------------------------------------------------ building */

struct Repo<'a> {
    map: &'a HashMap<String, Vec<GrammarRule>>,
    parent: Option<&'a Repo<'a>>,
}

impl<'a> Repo<'a> {
    fn find(&self, name: &str) -> Option<&'a Vec<GrammarRule>> {
        match self.map.get(name) {
            Some(v) => Some(v),
            None => self.parent.and_then(|p| p.find(name)),
        }
    }
}

struct Builder<'s> {
    source: &'s dyn GrammarSource,
    rules: Vec<Rule>,
    slots: Vec<Slot>,
    slot_by_source: HashMap<String, u32>,
    by_ptr: HashMap<usize, u32>,
    self_ids: HashMap<String, u32>,
    loaded: HashMap<String, Option<Arc<TextMateGrammar>>>,
    base: u32,
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|x| !x.is_empty())
}

fn pick<'a>(primary: &'a [CaptureRule], fallback: &'a [CaptureRule]) -> &'a [CaptureRule] {
    if primary.is_empty() {
        fallback
    } else {
        primary
    }
}

impl<'s> Builder<'s> {
    fn alloc(&mut self) -> u32 {
        self.rules.push(Rule::container());
        (self.rules.len() - 1) as u32
    }

    fn slot(&mut self, source: &str, scope: &Option<String>) -> u32 {
        if let Some(&s) = self.slot_by_source.get(source) {
            return s;
        }
        self.slots.push(Slot {
            source: source.to_owned(),
            scope: scope.clone(),
            regex: OnceLock::new(),
        });
        let id = (self.slots.len() - 1) as u32;
        self.slot_by_source.insert(source.to_owned(), id);
        id
    }

    fn load(&mut self, scope: &str) -> Option<Arc<TextMateGrammar>> {
        if let Some(g) = self.loaded.get(scope) {
            return g.clone();
        }
        let g = self.source.grammar(scope);
        self.loaded.insert(scope.to_owned(), g.clone());
        g
    }

    /// The rule that stands for a grammar's own patterns (`$self`).
    fn self_rule(&mut self, g: &Arc<TextMateGrammar>) -> u32 {
        if let Some(&id) = self.self_ids.get(&g.scope_name) {
            return id;
        }
        let id = self.alloc();
        self.self_ids.insert(g.scope_name.clone(), id);
        let repo = Repo {
            map: &g.repository,
            parent: None,
        };
        let (children, has_missing) = self.compile_patterns(&g.patterns, g, &repo);
        let rule = &mut self.rules[id as usize];
        rule.children = children;
        rule.has_missing = has_missing;
        id
    }

    fn compile_captures(
        &mut self,
        list: &[CaptureRule],
        g: &Arc<TextMateGrammar>,
        repo: &Repo<'_>,
    ) -> Vec<Option<Capture>> {
        let Some(max) = list.iter().map(|c| c.index).max() else {
            return Vec::new();
        };
        let mut out: Vec<Option<Capture>> = (0..=max).map(|_| None).collect();
        for c in list {
            let retokenize = if c.patterns.is_empty() {
                None
            } else {
                let id = self.alloc();
                let (children, has_missing) = self.compile_patterns(&c.patterns, g, repo);
                let rule = &mut self.rules[id as usize];
                rule.children = children;
                rule.has_missing = has_missing;
                Some(id)
            };
            out[c.index] = Some(Capture {
                name: c.scope.as_deref().and_then(Template::new),
                content_name: c.content_scope.as_deref().and_then(Template::new),
                retokenize,
            });
        }
        out
    }

    fn end_spec(&mut self, src: Option<&str>, scope: &Option<String>) -> Option<EndSpec> {
        let source = src.filter(|s| !s.is_empty())?;
        let back_refs = has_back_references(source);
        let slot = (!back_refs).then(|| self.slot(source, scope));
        Some(EndSpec {
            source: source.to_owned(),
            back_refs,
            slot,
        })
    }

    fn compile_rule(
        &mut self,
        raw: &GrammarRule,
        g: &Arc<TextMateGrammar>,
        repo: &Repo<'_>,
    ) -> u32 {
        let key = std::ptr::from_ref(raw) as usize;
        if let Some(&id) = self.by_ptr.get(&key) {
            return id;
        }
        let id = self.alloc();
        self.by_ptr.insert(key, id);
        let local;
        let repo = if raw.repository.is_empty() {
            repo
        } else {
            local = Repo {
                map: &raw.repository,
                parent: Some(repo),
            };
            &local
        };

        let name = raw.scope.as_deref().and_then(Template::new);
        let content_name = raw.content_scope.as_deref().and_then(Template::new);
        let mut rule = Rule::container();
        rule.name = name;
        rule.content_name = content_name;

        if let Some(m) = non_empty(&raw.match_pattern) {
            let slot = self.slot(m, &raw.scope);
            rule.kind = Kind::Match { slot };
            rule.captures = self.compile_captures(&raw.capture_rules, g, repo);
        } else if let Some(b) = non_empty(&raw.begin_pattern) {
            let begin = self.slot(b, &raw.scope);
            rule.captures =
                self.compile_captures(pick(&raw.begin_captures, &raw.capture_rules), g, repo);
            if let Some(w) = non_empty(&raw.while_pattern) {
                let cond = self.end_spec(Some(w), &raw.scope);
                rule.end_captures =
                    self.compile_captures(pick(&raw.while_captures, &raw.capture_rules), g, repo);
                rule.kind = Kind::BeginWhile { begin, cond };
            } else {
                let end = self.end_spec(raw.end_pattern.as_deref(), &raw.scope);
                rule.end_captures =
                    self.compile_captures(pick(&raw.end_captures, &raw.capture_rules), g, repo);
                rule.kind = Kind::BeginEnd {
                    begin,
                    end,
                    end_last: raw.apply_end_pattern_last,
                };
            }
            let (children, missing) = self.compile_patterns(&raw.patterns, g, repo);
            rule.children = children;
            rule.has_missing = missing;
        } else {
            // A rule with only patterns (or only an include): its patterns stand where it is included.
            let (mut children, mut missing) = self.compile_patterns(&raw.patterns, g, repo);
            if raw.patterns.is_empty()
                && let Some(inc) = raw.include.as_deref()
            {
                match self.resolve_include(inc, g, repo) {
                    Some(ids) => children.extend(ids),
                    None => missing = true,
                }
            }
            rule.children = children;
            rule.has_missing = missing;
        }
        self.rules[id as usize] = rule;
        id
    }

    fn compile_patterns(
        &mut self,
        list: &[GrammarRule],
        g: &Arc<TextMateGrammar>,
        repo: &Repo<'_>,
    ) -> (Vec<u32>, bool) {
        let mut out = Vec::with_capacity(list.len());
        let mut missing = false;
        for raw in list {
            if let Some(inc) = raw.include.as_deref() {
                match self.resolve_include(inc, g, repo) {
                    Some(ids) => out.extend(ids),
                    None => missing = true,
                }
            } else {
                out.push(self.compile_rule(raw, g, repo));
            }
        }
        (out, missing)
    }

    fn resolve_include(
        &mut self,
        inc: &str,
        g: &Arc<TextMateGrammar>,
        repo: &Repo<'_>,
    ) -> Option<Vec<u32>> {
        if inc == "$base" {
            return Some(vec![self.base]);
        }
        if inc == "$self" {
            return Some(vec![self.self_rule(g)]);
        }
        if let Some(name) = inc.strip_prefix('#') {
            let rules = repo.find(name)?;
            return Some(
                rules
                    .iter()
                    .map(|r| self.compile_rule(r, g, repo))
                    .collect(),
            );
        }
        match inc.split_once('#') {
            Some((scope, name)) => {
                let ext = self.load(scope)?;
                let ext_repo = Repo {
                    map: &ext.repository,
                    parent: None,
                };
                let rules = ext_repo.find(name)?;
                Some(
                    rules
                        .iter()
                        .map(|r| self.compile_rule(r, &ext, &ext_repo))
                        .collect(),
                )
            }
            None => {
                let ext = self.load(inc)?;
                Some(vec![self.self_rule(&ext)])
            }
        }
    }
}

/// One root grammar, ready to tokenize lines.
#[derive(Debug)]
pub(crate) struct Engine {
    root_scope: String,
    root_grammar: Arc<TextMateGrammar>,
    rules: Vec<Rule>,
    slots: Vec<Slot>,
    root: u32,
    injections: Vec<Injection>,
    unsupported: Mutex<Vec<UnsupportedPattern>>,
    dynamic: Mutex<HashMap<String, Option<Arc<Regex>>>>,
}

impl Engine {
    pub(crate) fn build(root: &Arc<TextMateGrammar>, source: &dyn GrammarSource) -> Self {
        let mut b = Builder {
            source,
            rules: Vec::new(),
            slots: Vec::new(),
            slot_by_source: HashMap::new(),
            by_ptr: HashMap::new(),
            self_ids: HashMap::new(),
            loaded: HashMap::new(),
            base: 0,
        };
        b.loaded
            .insert(root.scope_name.clone(), Some(Arc::clone(root)));
        // `$base` is the root grammar's own patterns, which `self_rule` registers first.
        b.base = b.alloc();
        b.self_ids.insert(root.scope_name.clone(), b.base);
        {
            let repo = Repo {
                map: &root.repository,
                parent: None,
            };
            let (children, missing) = b.compile_patterns(&root.patterns, root, &repo);
            let rule = &mut b.rules[b.base as usize];
            rule.children = children;
            rule.has_missing = missing;
        }

        let mut injections = Vec::new();
        {
            let repo = Repo {
                map: &root.repository,
                parent: None,
            };
            for (selector, raw) in &root.injections {
                let rule = b.compile_rule(raw, root, &repo);
                for matcher in parse_selectors(selector) {
                    injections.push(Injection { matcher, rule });
                }
            }
        }
        for scope in source.injectors(&root.scope_name) {
            let Some(g) = b.load(&scope) else { continue };
            let Some(selector) = g.injection_selector.clone() else {
                continue;
            };
            let rule = b.self_rule(&g);
            for matcher in parse_selectors(&selector) {
                injections.push(Injection { matcher, rule });
            }
        }
        injections.sort_by_key(|i| i.matcher.priority);

        Self {
            root_scope: root.scope_name.clone(),
            root_grammar: Arc::clone(root),
            rules: b.rules,
            slots: b.slots,
            root: b.base,
            injections,
            unsupported: Mutex::new(Vec::new()),
            dynamic: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn root_scope(&self) -> &str {
        &self.root_scope
    }

    pub(crate) fn root_grammar(&self) -> &Arc<TextMateGrammar> {
        &self.root_grammar
    }

    /// How many regexes the grammar holds.
    pub(crate) fn pattern_count(&self) -> usize {
        self.slots.len()
    }

    fn slot_regex(&self, id: u32) -> Option<&Regex> {
        let slot = &self.slots[id as usize];
        slot.regex
            .get_or_init(|| match Regex::new(&slot.source) {
                Ok(r) => Some(r),
                Err(e) => {
                    if let Ok(mut list) = self.unsupported.lock() {
                        list.push(UnsupportedPattern {
                            rule_scope: slot.scope.clone(),
                            pattern: slot.source.clone(),
                            reason: e.message,
                        });
                    }
                    None
                }
            })
            .as_ref()
    }

    fn dynamic_regex(&self, source: &str) -> Option<Arc<Regex>> {
        let mut cache = self.dynamic.lock().ok()?;
        if let Some(hit) = cache.get(source) {
            return hit.clone();
        }
        let compiled = match Regex::new(source) {
            Ok(r) => Some(Arc::new(r)),
            Err(e) => {
                if let Ok(mut list) = self.unsupported.lock() {
                    list.push(UnsupportedPattern {
                        rule_scope: None,
                        pattern: source.to_owned(),
                        reason: e.message,
                    });
                }
                None
            }
        };
        if cache.len() >= MAX_DYNAMIC_REGEXES {
            cache.clear();
        }
        cache.insert(source.to_owned(), compiled.clone());
        compiled
    }

    /// The patterns the regexes refused so far.
    pub(crate) fn unsupported(&self) -> Vec<UnsupportedPattern> {
        self.unsupported
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default()
    }

    /// Compiles every regex of the grammar and returns the ones the engine refuses.
    pub(crate) fn check_all(&self) -> Vec<UnsupportedPattern> {
        for id in 0..self.slots.len() {
            let _ = self.slot_regex(id as u32);
        }
        self.unsupported()
    }

    fn flat(&self, id: u32) -> &[u32] {
        self.rules[id as usize].flat.get_or_init(|| {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            seen.insert(id);
            self.collect(id, &mut out, &mut seen);
            out
        })
    }

    fn collect(&self, id: u32, out: &mut Vec<u32>, seen: &mut HashSet<u32>) {
        for &c in &self.rules[id as usize].children {
            let r = &self.rules[c as usize];
            match r.kind {
                Kind::Container => {
                    if seen.insert(c) {
                        self.collect(c, out, seen);
                    }
                }
                Kind::Match { .. } => out.push(c),
                _ => {
                    if !(r.has_missing && r.children.is_empty()) {
                        out.push(c);
                    }
                }
            }
        }
    }

    fn entry_slot(&self, id: u32) -> Option<u32> {
        match &self.rules[id as usize].kind {
            Kind::Match { slot } => Some(*slot),
            Kind::BeginEnd { begin, .. } | Kind::BeginWhile { begin, .. } => Some(*begin),
            Kind::Container => None,
        }
    }

    fn root_frame(&self) -> Frame {
        let scopes = push_scopes(&None, &self.root_scope);
        Frame {
            rule: self.root,
            end_rule: None,
            name_scopes: scopes.clone(),
            content_scopes: scopes,
            begin_captured_eol: false,
        }
    }

    /// Tokenizes one line, or a piece of a long one, from `start`. `offset` is where the piece begins in its line, `first`
    /// the index in `spans` the piece's own spans begin at. Returns the state after it and whether the budget ran out.
    pub(crate) fn tokenize_piece(
        &self,
        piece: &str,
        start: &OpenRules,
        offset: usize,
        spans: &mut Vec<SyntaxSpan>,
    ) -> (OpenRules, bool) {
        let mut stack: Vec<Work> = if start.frames().is_empty() {
            vec![Work::fresh(&self.root_frame())]
        } else {
            start.frames().iter().map(Work::fresh).collect()
        };
        let mut text = String::with_capacity(piece.len() + 1);
        text.push_str(piece);
        text.push('\n');
        let first = spans.len();
        let mut depth = start.bracket_depth;
        let is_first = !start.past_doc_start;
        let mut exhausted = false;
        {
            let mut run = Run {
                eng: self,
                sink: Sink {
                    line: piece,
                    offset,
                    spans,
                    first,
                    depth: &mut depth,
                    last_end: 0,
                },
                steps: LINE_STEPS,
                cache: Found::for_line(self.slots.len()),
            };
            if run
                .tokenize_string(&text, is_first, 0, &mut stack, true, true)
                .is_err()
            {
                exhausted = true;
                let scopes = stack
                    .last()
                    .map(|w| w.frame.content_scopes.clone())
                    .unwrap_or_default();
                run.sink.produce(&scopes, piece.len());
            }
        }
        let frames = (stack.len() > 1)
            .then(|| Arc::new(stack.into_iter().map(|w| w.frame).collect::<Box<[Frame]>>()));
        let state = OpenRules {
            bracket_depth: depth,
            frames,
            past_doc_start: true,
            hidl: None,
        };
        (state, exhausted)
    }
}

/* ------------------------------------------------------------------ spans */

struct Sink<'a> {
    line: &'a str,
    offset: usize,
    spans: &'a mut Vec<SyntaxSpan>,
    first: usize,
    depth: &'a mut i32,
    last_end: usize,
}

impl Sink<'_> {
    fn produce(&mut self, scopes: &ScopeList, end: usize) {
        let end = end.min(self.line.len());
        if self.last_end >= end {
            return;
        }
        let from = self.last_end;
        self.last_end = end;
        self.emit(from, end, scopes);
    }

    fn trimmed(&self, mut from: usize, mut to: usize) -> Option<(usize, usize)> {
        while from < to {
            let Some(ch) = self.line[from..to].chars().next() else {
                break;
            };
            if !ch.is_whitespace() {
                break;
            }
            from += ch.len_utf8();
        }
        while to > from {
            let Some(ch) = self.line[from..to].chars().next_back() else {
                break;
            };
            if !ch.is_whitespace() {
                break;
            }
            to -= ch.len_utf8();
        }
        (to > from).then_some((from, to))
    }

    fn add(&mut self, from: usize, to: usize, kind: SyntaxKind) {
        let (from, to) = (from + self.offset, to + self.offset);
        if self.spans.len() > self.first
            && !kind.is_bracket()
            && let Some(last) = self.spans.last_mut()
            && last.kind == kind
        {
            last.length = to - last.start;
            return;
        }
        self.spans.push(SyntaxSpan::new(from, to - from, kind));
    }

    fn add_run(&mut self, from: usize, to: usize, kind: SyntaxKind) {
        if let Some((f, t)) = self.trimmed(from, to) {
            self.add(f, t, kind);
        }
    }

    fn emit(&mut self, from: usize, to: usize, scopes: &ScopeList) {
        let Some((from, to)) = self.trimmed(from, to) else {
            return;
        };
        let (kind, holds_brackets) = resolve_scopes(scopes);
        let seg = &self.line[from..to];
        if !holds_brackets
            || !seg
                .bytes()
                .any(|b| matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}'))
        {
            self.add(from, to, kind);
            return;
        }
        let mut run_start = from;
        for (rel, ch) in seg.char_indices() {
            let at = from + rel;
            let opens = matches!(ch, '(' | '[' | '{');
            let closes = matches!(ch, ')' | ']' | '}');
            if !opens && !closes {
                continue;
            }
            self.add_run(run_start, at, kind);
            if opens {
                let k = bracket_kind(*self.depth);
                *self.depth += 1;
                self.add(at, at + 1, k);
            } else {
                *self.depth = (*self.depth - 1).max(0);
                let k = bracket_kind(*self.depth);
                self.add(at, at + 1, k);
            }
            run_start = at + ch.len_utf8();
        }
        self.add_run(run_start, to, kind);
    }
}

/* ------------------------------------------------------------------ tokenizing */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    End,
    Rule(u32),
}

struct Hit {
    target: Target,
    m: Arc<Match>,
}

struct CacheEntry {
    from: usize,
    allow_a: bool,
    result: Option<Arc<Match>>,
}

/// What each pattern of the grammar found in the line being read, by its slot. The list goes from
/// line to line, since making one for each costs more than most lines take to read.
#[derive(Default)]
struct Found {
    entries: Vec<Option<CacheEntry>>,
    used: Vec<u32>,
}

thread_local! {
    static FOUND: Cell<Found> = Cell::default();
}

impl Found {
    fn for_line(slots: usize) -> Self {
        let mut found = FOUND.take();
        if found.entries.len() < slots {
            found.entries.resize_with(slots, || None);
        }
        found
    }
    fn keep(&mut self, slot: u32, entry: CacheEntry) {
        if self.entries[slot as usize].replace(entry).is_none() {
            self.used.push(slot);
        }
    }
}

impl Drop for Run<'_, '_> {
    fn drop(&mut self) {
        let mut found = std::mem::take(&mut self.cache);
        for slot in found.used.drain(..) {
            found.entries[slot as usize] = None;
        }
        let _ = FOUND.try_with(|cell| cell.set(found));
    }
}

enum EndRef<'a> {
    Static(u32),
    Dynamic(&'a str),
}

struct Run<'e, 'a> {
    eng: &'e Engine,
    sink: Sink<'a>,
    steps: u64,
    cache: Found,
}

impl Run<'_, '_> {
    fn search(
        &mut self,
        re: &Regex,
        key: Option<u32>,
        text: &str,
        from: usize,
        g_pos: Option<usize>,
        allow_a: bool,
        cacheable: bool,
    ) -> Result<Option<Arc<Match>>, Exhausted> {
        let use_cache = cacheable && !re.uses_g();
        if use_cache
            && let Some(k) = key
            && let Some(e) = &self.cache.entries[k as usize]
            && e.allow_a == allow_a
            && from >= e.from
            && e.result.as_ref().is_none_or(|m| m.start >= from)
        {
            return Ok(e.result.clone());
        }
        let ctx = MatchContext {
            text,
            g_pos,
            allow_a,
        };
        let mut budget = self.steps.min(SEARCH_STEPS);
        let before = budget;
        let r = re.find(&ctx, from, &mut budget);
        self.steps -= before - budget;
        let found = r?.map(Arc::new);
        if use_cache && let Some(k) = key {
            self.cache.keep(
                k,
                CacheEntry {
                    from,
                    allow_a,
                    result: found.clone(),
                },
            );
        }
        Ok(found)
    }

    /// The earliest match among a rule's patterns and its end (ties go to the one listed first), as `OnigScanner` does.
    #[allow(clippy::too_many_arguments)]
    fn scan(
        &mut self,
        text: &str,
        patterns: &[u32],
        end: Option<EndRef<'_>>,
        end_last: bool,
        from: usize,
        g_pos: Option<usize>,
        allow_a: bool,
        cacheable: bool,
    ) -> Result<Option<Hit>, Exhausted> {
        let eng = self.eng;
        let mut best: Option<(usize, Hit)> = None;
        // The end goes first unless it is applied last, the patterns follow in order. A match at `from` can not be
        // beaten, and a tie goes to the one listed first, so the search stops there.
        let order = if end_last {
            [true, false]
        } else {
            [false, true]
        };
        'parts: for patterns_part in order {
            if !patterns_part {
                let found = match &end {
                    Some(EndRef::Static(slot)) => match eng.slot_regex(*slot) {
                        Some(re) => {
                            self.search(re, Some(*slot), text, from, g_pos, allow_a, cacheable)?
                        }
                        None => None,
                    },
                    Some(EndRef::Dynamic(src)) => match eng.dynamic_regex(src) {
                        Some(re) => self.search(&re, None, text, from, g_pos, allow_a, false)?,
                        None => None,
                    },
                    None => None,
                };
                if let Some(m) = found
                    && best.as_ref().is_none_or(|(s, _)| m.start < *s)
                {
                    let start = m.start;
                    best = Some((
                        start,
                        Hit {
                            target: Target::End,
                            m,
                        },
                    ));
                    if start == from {
                        break 'parts;
                    }
                }
                continue;
            }
            for &id in patterns {
                let Some(slot) = eng.entry_slot(id) else {
                    continue;
                };
                let Some(re) = eng.slot_regex(slot) else {
                    continue;
                };
                let found = self.search(re, Some(slot), text, from, g_pos, allow_a, cacheable)?;
                if let Some(m) = found
                    && best.as_ref().is_none_or(|(s, _)| m.start < *s)
                {
                    let start = m.start;
                    best = Some((
                        start,
                        Hit {
                            target: Target::Rule(id),
                            m,
                        },
                    ));
                    if start == from {
                        break 'parts;
                    }
                }
            }
        }
        Ok(best.map(|(_, h)| h))
    }

    fn match_rule(
        &mut self,
        text: &str,
        is_first: bool,
        line_pos: usize,
        top: &Work,
        anchor: i64,
        cacheable: bool,
    ) -> Result<Option<Hit>, Exhausted> {
        let eng = self.eng;
        let rule = &eng.rules[top.frame.rule as usize];
        let g_pos = (anchor == line_pos as i64).then_some(line_pos);
        let patterns = eng.flat(top.frame.rule);
        let (end, end_last) = match &rule.kind {
            Kind::BeginEnd { end, end_last, .. } => {
                let r = match (&top.frame.end_rule, end) {
                    (Some(resolved), _) => Some(EndRef::Dynamic(resolved)),
                    (None, Some(spec)) => match spec.slot {
                        Some(slot) => Some(EndRef::Static(slot)),
                        None => Some(EndRef::Dynamic(&spec.source)),
                    },
                    (None, None) => None,
                };
                (r, *end_last)
            }
            _ => (None, false),
        };
        self.scan(
            text, patterns, end, end_last, line_pos, g_pos, is_first, cacheable,
        )
    }

    fn match_injections(
        &mut self,
        text: &str,
        is_first: bool,
        line_pos: usize,
        top: &Work,
        anchor: i64,
        cacheable: bool,
    ) -> Result<Option<(Hit, i32)>, Exhausted> {
        let eng = self.eng;
        let scopes = scope_names(&top.frame.content_scopes);
        let g_pos = (anchor == line_pos as i64).then_some(line_pos);
        let mut best: Option<(Hit, i32)> = None;
        for inj in &eng.injections {
            if !inj.matcher.selector.eval(&scopes) {
                continue;
            }
            let patterns = eng.flat(inj.rule);
            let Some(hit) = self.scan(
                text, patterns, None, false, line_pos, g_pos, is_first, cacheable,
            )?
            else {
                continue;
            };
            if best.as_ref().is_some_and(|(b, _)| hit.m.start >= b.m.start) {
                continue;
            }
            let at_pos = hit.m.start == line_pos;
            best = Some((hit, inj.matcher.priority));
            if at_pos {
                break;
            }
        }
        Ok(best)
    }

    fn match_rule_or_injections(
        &mut self,
        text: &str,
        is_first: bool,
        line_pos: usize,
        top: &Work,
        anchor: i64,
        cacheable: bool,
    ) -> Result<Option<Hit>, Exhausted> {
        let normal = self.match_rule(text, is_first, line_pos, top, anchor, cacheable)?;
        if self.eng.injections.is_empty() {
            return Ok(normal);
        }
        let Some((inj, priority)) =
            self.match_injections(text, is_first, line_pos, top, anchor, cacheable)?
        else {
            return Ok(normal);
        };
        let Some(normal) = normal else {
            return Ok(Some(inj));
        };
        if inj.m.start < normal.m.start || (priority == -1 && inj.m.start == normal.m.start) {
            Ok(Some(inj))
        } else {
            Ok(Some(normal))
        }
    }

    fn produce_top(&mut self, stack: &[Work], end: usize) {
        if let Some(top) = stack.last() {
            self.sink.produce(&top.frame.content_scopes, end);
        }
    }

    /// The captures of a match as the rule says to scope them, retokenized by their own patterns where they have some.
    fn handle_captures(
        &mut self,
        text: &str,
        is_first: bool,
        top: &Work,
        captures: &[Option<Capture>],
        m: &Match,
    ) -> Result<(), Exhausted> {
        if captures.is_empty() {
            return Ok(());
        }
        let len = captures.len().min(m.captures.len());
        let max_end = m.captures[0].map_or(0, |c| c.1);
        let mut local: Vec<(ScopeList, usize)> = Vec::new();
        for i in 0..len {
            let Some(rule) = &captures[i] else { continue };
            let Some((start, end)) = m.captures[i] else {
                continue;
            };
            if end == start {
                continue;
            }
            if start > max_end {
                break;
            }
            while let Some((scopes, end_pos)) = local.last() {
                if *end_pos > start {
                    break;
                }
                let (scopes, end_pos) = (scopes.clone(), *end_pos);
                self.sink.produce(&scopes, end_pos);
                local.pop();
            }
            match local.last() {
                Some((scopes, _)) => {
                    let scopes = scopes.clone();
                    self.sink.produce(&scopes, start);
                }
                None => self.sink.produce(&top.frame.content_scopes, start),
            }
            if let Some(rule_id) = rule.retokenize {
                let name = rule.name.as_ref().map(|t| t.expand(text, &m.captures));
                let name_scopes = match &name {
                    Some(n) => push_scopes(&top.frame.content_scopes, n),
                    None => top.frame.content_scopes.clone(),
                };
                let content = rule
                    .content_name
                    .as_ref()
                    .map(|t| t.expand(text, &m.captures));
                let content_scopes = match &content {
                    Some(n) => push_scopes(&name_scopes, n),
                    None => name_scopes.clone(),
                };
                let mut sub = vec![
                    top.clone(),
                    Work {
                        frame: Frame {
                            rule: rule_id,
                            end_rule: None,
                            name_scopes,
                            content_scopes,
                            begin_captured_eol: false,
                        },
                        enter_pos: start as i64,
                        anchor_pos: -1,
                    },
                ];
                self.tokenize_string(
                    &text[..end],
                    is_first && start == 0,
                    start,
                    &mut sub,
                    false,
                    false,
                )?;
                continue;
            }
            if let Some(name) = rule.name.as_ref().map(|t| t.expand(text, &m.captures)) {
                let base = match local.last() {
                    Some((s, _)) => s.clone(),
                    None => top.frame.content_scopes.clone(),
                };
                local.push((push_scopes(&base, &name), end));
            }
        }
        while let Some((scopes, end_pos)) = local.pop() {
            self.sink.produce(&scopes, end_pos);
        }
        Ok(())
    }

    /// Checks the `while` conditions of the open rules at the start of a line, closing the ones that no longer hold.
    fn check_while(
        &mut self,
        text: &str,
        mut is_first: bool,
        mut line_pos: usize,
        stack: &mut Vec<Work>,
        cacheable: bool,
    ) -> Result<(usize, bool, i64), Exhausted> {
        let eng = self.eng;
        let mut anchor: i64 = if stack.last().is_some_and(|w| w.frame.begin_captured_eol) {
            0
        } else {
            -1
        };
        let whiles: Vec<usize> = stack
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                matches!(
                    eng.rules[w.frame.rule as usize].kind,
                    Kind::BeginWhile { .. }
                )
            })
            .map(|(i, _)| i)
            .collect();
        for idx in whiles {
            let frame = stack[idx].frame.clone();
            let rule = &eng.rules[frame.rule as usize];
            let Kind::BeginWhile { cond, .. } = &rule.kind else {
                continue;
            };
            let end_ref = match (&frame.end_rule, cond) {
                (Some(resolved), _) => Some(EndRef::Dynamic(resolved)),
                (None, Some(spec)) => match spec.slot {
                    Some(slot) => Some(EndRef::Static(slot)),
                    None => Some(EndRef::Dynamic(&spec.source)),
                },
                (None, None) => None,
            };
            let g_pos = (anchor == line_pos as i64).then_some(line_pos);
            let hit = match end_ref {
                None => None,
                Some(r) => self.scan(
                    text,
                    &[],
                    Some(r),
                    false,
                    line_pos,
                    g_pos,
                    is_first,
                    cacheable,
                )?,
            };
            let Some(hit) = hit else {
                stack.truncate(idx);
                break;
            };
            let (start, end) = (hit.m.start, hit.m.end);
            let at = stack[idx].clone();
            self.sink.produce(&at.frame.content_scopes, start);
            self.handle_captures(text, is_first, &at, &rule.end_captures, &hit.m)?;
            self.sink.produce(&at.frame.content_scopes, end);
            anchor = end as i64;
            if end > line_pos {
                line_pos = end;
                is_first = false;
            }
        }
        Ok((line_pos, is_first, anchor))
    }

    /// `_tokenizeString`: the text from `line_pos` on, `stack` as it stands at the start and as it is left.
    fn tokenize_string(
        &mut self,
        text: &str,
        mut is_first: bool,
        mut line_pos: usize,
        stack: &mut Vec<Work>,
        check_while: bool,
        cacheable: bool,
    ) -> Result<(), Exhausted> {
        let eng = self.eng;
        let line_len = text.len();
        let mut anchor: i64 = -1;
        if check_while {
            let (lp, first, a) = self.check_while(text, is_first, line_pos, stack, cacheable)?;
            line_pos = lp;
            is_first = first;
            anchor = a;
        }
        loop {
            if self.steps == 0 {
                return Err(Exhausted);
            }
            let Some(top) = stack.last().cloned() else {
                return Ok(());
            };
            let Some(hit) =
                self.match_rule_or_injections(text, is_first, line_pos, &top, anchor, cacheable)?
            else {
                self.produce_top(stack, line_len);
                return Ok(());
            };
            let m = hit.m;
            let (m_start, m_end) = (m.start, m.end);
            let has_advanced = m_end > line_pos;

            match hit.target {
                Target::End => {
                    let rule = &eng.rules[top.frame.rule as usize];
                    self.produce_top(stack, m_start);
                    if let Some(w) = stack.last_mut() {
                        w.frame.content_scopes = w.frame.name_scopes.clone();
                    }
                    let at = stack.last().cloned().unwrap_or(top);
                    self.handle_captures(text, is_first, &at, &rule.end_captures, &m)?;
                    self.produce_top(stack, m_end);
                    let Some(popped) = stack.pop() else {
                        return Ok(());
                    };
                    anchor = popped.anchor_pos;
                    if !has_advanced && popped.enter_pos == line_pos as i64 {
                        // The grammar pushed and popped a rule without advancing; stay in the state it was in.
                        stack.push(popped);
                        self.produce_top(stack, line_len);
                        return Ok(());
                    }
                    if stack.is_empty() {
                        stack.push(Work::fresh(&eng.root_frame()));
                    }
                }
                Target::Rule(rule_id) => {
                    let rule = &eng.rules[rule_id as usize];
                    self.produce_top(stack, m_start);
                    let name = rule.name.as_ref().map(|t| t.expand(text, &m.captures));
                    let name_scopes = match &name {
                        Some(n) => push_scopes(&top.frame.content_scopes, n),
                        None => top.frame.content_scopes.clone(),
                    };
                    if stack.len() >= MAX_FRAMES {
                        self.produce_top(stack, line_len);
                        return Err(Exhausted);
                    }
                    stack.push(Work {
                        frame: Frame {
                            rule: rule_id,
                            end_rule: None,
                            name_scopes: name_scopes.clone(),
                            content_scopes: name_scopes,
                            begin_captured_eol: m_end == line_len,
                        },
                        enter_pos: line_pos as i64,
                        anchor_pos: anchor,
                    });
                    let pushed = stack.last().cloned().unwrap_or(top);
                    match &rule.kind {
                        Kind::BeginEnd { end, .. } | Kind::BeginWhile { cond: end, .. } => {
                            self.handle_captures(text, is_first, &pushed, &rule.captures, &m)?;
                            self.produce_top(stack, m_end);
                            anchor = m_end as i64;
                            let content = rule
                                .content_name
                                .as_ref()
                                .map(|t| t.expand(text, &m.captures));
                            if let Some(w) = stack.last_mut() {
                                if let Some(c) = &content {
                                    w.frame.content_scopes = push_scopes(&w.frame.name_scopes, c);
                                }
                                if let Some(spec) = end
                                    && spec.back_refs
                                {
                                    w.frame.end_rule = Some(Arc::from(resolve_back_references(
                                        &spec.source,
                                        text,
                                        &m.captures,
                                    )));
                                }
                            }
                            if !has_advanced && same_rule_as_ancestor(stack) {
                                stack.pop();
                                self.produce_top(stack, line_len);
                                return Ok(());
                            }
                        }
                        _ => {
                            self.handle_captures(text, is_first, &pushed, &rule.captures, &m)?;
                            self.produce_top(stack, m_end);
                            stack.pop();
                            if !has_advanced {
                                if stack.len() > 1 {
                                    stack.pop();
                                }
                                self.produce_top(stack, line_len);
                                return Ok(());
                            }
                        }
                    }
                }
            }
            if m_end > line_pos {
                line_pos = m_end;
                is_first = false;
            }
        }
    }
}

/// `hasSameRuleAs`: whether the rule on top was already open, entered at the same place.
fn same_rule_as_ancestor(stack: &[Work]) -> bool {
    let Some(top) = stack.last() else {
        return false;
    };
    stack[..stack.len() - 1]
        .iter()
        .rev()
        .take_while(|w| w.enter_pos == top.enter_pos)
        .any(|w| w.frame.rule == top.frame.rule)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_selectors_follow_vscode_textmate() {
        let m = &parse_selectors(
            "text.html.php - (meta.embedded | meta.tag), L:source.js - comment",
        )[..];
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].priority, 0);
        assert_eq!(m[1].priority, -1);
        assert!(m[0].selector.eval(&["text.html.php", "meta.block"]));
        assert!(
            !m[0]
                .selector
                .eval(&["text.html.php", "meta.embedded.block.php"])
        );
        assert!(!m[0].selector.eval(&["source.js"]));
        assert!(m[1].selector.eval(&["source.js", "string.quoted"]));
        assert!(!m[1].selector.eval(&["source.js", "comment.block"]));
        // Identifiers match in order, a scope matches by dotted prefix.
        let ordered = &parse_selectors("a b")[0].selector;
        assert!(ordered.eval(&["a.x", "b"]));
        assert!(!ordered.eval(&["b", "a"]));
        assert!(
            !parse_selectors("meta.tag")[0]
                .selector
                .eval(&["meta.tagged"])
        );
    }

    #[test]
    fn names_take_captures_and_commands() {
        let t = Template::new("meta.$1.${2:/upcase}.${3:/downcase}.$4").unwrap();
        let text = "Ab.cD";
        let caps = [Some((0, 5)), Some((0, 2)), Some((3, 5)), Some((0, 2)), None];
        assert_eq!(t.expand(text, &caps), "meta.Ab.CD.ab.$4");
        assert!(!Template::new("keyword.control").unwrap().dynamic);
        assert!(Template::new("a.$1").unwrap().dynamic);
        assert!(Template::new("").is_none());
        // Leading dots of a capture are removed so a selector stays valid.
        let dotted = Template::new("x.$1").unwrap();
        assert_eq!(dotted.expand("..y", &[Some((0, 3)), Some((0, 3))]), "x.y");
    }
}
