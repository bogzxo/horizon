//! Comment-preserving source documents and prefab expansion for declarative scenes.
use std::collections::HashSet;

use horizon_hidl::{SyntaxToken, TokenKind, Unit, Value, lex_lenient};

use super::registry::Registry;
use super::documents::{EntitySpec, MAX_DEPTH, MAX_ENTITIES, PrefabSpec, SCENE_3D, SceneSpec};

type Fields = Vec<(String, Value)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Scene,
    Prefab,
}

/// A parsed v2 document. Saving preserves comments, field order and authored prefab
/// references while formatting indentation and spacing.
#[derive(Clone, Debug)]
pub struct DocumentV2 {
    kind: DocumentKind,
    in_3d: bool,
    source: String,
    namespace: String,
    settings: Fields,
    roots: Vec<Node>,
}

#[derive(Clone, Debug)]
struct Node {
    name: String,
    base: Option<String>,
    edits: Vec<Edit>,
}

/// Where a change of something inside an entity stands, and what is wrong with its value if it is one of the known names.
#[derive(Clone, Debug)]
struct Written {
    place: String,
    quoted: Option<String>,
}

#[derive(Clone, Debug)]
enum Edit {
    Field(String, Value, Written),
    Component {
        kind: String,
        name: String,
        fields: Fields,
        /// The fields that are a name in quotes, with what is wrong if it is one of the known names. Only of a
        /// component the engine doesn't know, for whoever knows it.
        quoted: Vec<(String, String)>,
    },
    Remove(String),
    Child(Node),
}

#[cfg(feature = "scripting")]
use hidl_compiler::world::{EngineFields, quoted_name};

/// Without scripts there is no table of what documents can say, so nothing is refused that the registry reads.
#[cfg(not(feature = "scripting"))]
#[derive(Clone, Copy)]
struct EngineFields;

#[cfg(not(feature = "scripting"))]
impl EngineFields {
    fn of_component(_: bool, _: &str) -> Result<Option<Self>, String> {
        Ok(None)
    }

    fn of_entity(_: bool) -> Self {
        Self
    }

    fn takes_names(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
}

#[cfg(not(feature = "scripting"))]
fn quoted_name(_: &str) -> Option<String> {
    None
}

fn format_source(source: &str) -> String {
    let mut formatted = String::with_capacity(source.len());
    let mut depth: usize = 0;
    let mut inline_depth: usize = 0;
    let mut end = 0;
    let mut line_break = false;
    let mut space_after = false;
    let mut previous = TokenKind::EndOfFile;
    for token in lex_lenient(source) {
        let kind = token.kind;
        if kind == TokenKind::EndOfFile {
            break;
        }
        let raw = &source[token.index..token.index + token.length];
        let original_gap = &source[end..token.index];
        let inline_comment = kind == TokenKind::Comment && !original_gap.contains('\n');
        if kind == TokenKind::CloseCurly {
            depth = depth.saturating_sub(1);
        }
        let line_keyword = inline_depth == 0
            && kind == TokenKind::Identifier
            && matches!(raw, "entity" | "settings" | "namespace" | "remove");
        let break_here = original_gap.contains('\n')
            || (!inline_comment && (line_break || line_keyword || kind == TokenKind::CloseCurly));
        let first = formatted.is_empty();
        if break_here && !first {
            formatted.push('\n');
        }
        if break_here || first {
            for _ in 0..depth {
                formatted.push_str("    ");
            }
        } else {
            let stick = matches!(
                kind,
                TokenKind::Dot
                    | TokenKind::Comma
                    | TokenKind::Semicolon
                    | TokenKind::CloseSquare
                    | TokenKind::CloseParenthesis
            ) || previous == TokenKind::Dot;
            if !stick
                && (inline_comment
                    || space_after
                    || kind == TokenKind::OpenCurly
                    || !original_gap.is_empty())
            {
                formatted.push(' ');
            }
        }
        formatted.push_str(raw);
        space_after = matches!(kind, TokenKind::Colon | TokenKind::Comma);
        match kind {
            TokenKind::OpenCurly => depth += 1,
            TokenKind::OpenParenthesis | TokenKind::OpenSquare => inline_depth += 1,
            TokenKind::CloseParenthesis | TokenKind::CloseSquare => {
                inline_depth = inline_depth.saturating_sub(1)
            }
            _ => {}
        }
        line_break = match kind {
            TokenKind::OpenCurly | TokenKind::Semicolon => true,
            TokenKind::CloseCurly => true,
            TokenKind::Comma => inline_depth == 0,
            TokenKind::Comment => raw.starts_with("//"),
            _ => false,
        };
        if matches!(kind, TokenKind::Comma | TokenKind::Semicolon)
            && break_here
            && previous == TokenKind::CloseCurly
        {
            // Keep a separator next to the closing brace of an object value.
            let separator = formatted.pop().unwrap();
            formatted.truncate(formatted.trim_end().len());
            formatted.push(separator);
        }
        end = token.index + token.length;
        previous = kind;
    }
    formatted.push('\n');
    formatted
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<SyntaxToken>,
    at: usize,
    budget: usize,
    in_3d: bool,
    /// The fields of the last component that are a name in quotes.
    quoted: Vec<(String, String)>,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        let tokens = lex_lenient(source).into_iter().filter(|t| t.kind != TokenKind::Comment);
        Self { source, tokens: tokens.collect(), at: 0, budget: MAX_ENTITIES, in_3d: false, quoted: Vec::new() }
    }

    fn token(&self) -> &SyntaxToken {
        &self.tokens[self.at]
    }

    fn raw(&self) -> &str {
        let t = self.token();
        &self.source[t.index..t.index + t.length]
    }

    fn error(&self, message: impl std::fmt::Display) -> String {
        format!("{}: {message}", self.place(self.at))
    }

    fn place(&self, at: usize) -> String {
        format!("{}:{}", self.tokens[at].line, self.tokens[at].column)
    }

    /// The first known name in quotes from `start` to here, and what is wrong with it.
    fn quoted(&self, start: usize) -> Option<(usize, String)> {
        let mut texts = (start..self.at).filter(|&at| self.tokens[at].kind == TokenKind::TextLiteral);
        texts.find_map(|at| Some((at, quoted_name(&self.tokens[at].text)?)))
    }

    /// The value of a field, which has no quotes if it is one of the known names.
    fn value_of(&mut self, field: &str, of: Option<EngineFields>, depth: usize) -> Result<Value, String> {
        let (name, start) = (self.at.saturating_sub(2), self.at);
        let named = of.map_or(Ok(false), |of| of.takes_names(field));
        let named = named.map_err(|error| format!("{}: {error}", self.place(name)))?;
        let value = self.value(depth)?;
        match named.then(|| self.quoted(start)).flatten() {
            Some((at, error)) => Err(format!("{}: {error}", self.place(at))),
            None => Ok(value),
        }
    }

    fn take(&mut self, raw: &str) -> bool {
        if self.raw() == raw && self.token().kind != TokenKind::TextLiteral {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, raw: &str) -> Result<(), String> {
        self.take(raw)
            .then_some(())
            .ok_or_else(|| self.error(format!("expected '{raw}'")))
    }

    /// The end of an entry between brackets. `true` if the bracket closes here.
    fn ends_entry(&mut self, close: &str) -> Result<bool, String> {
        if self.take(",") {
            return Ok(self.take(close));
        }
        if self.take(close) {
            return Ok(true);
        }
        // The comma belongs to the end of the line before.
        let last = &self.tokens[self.at.saturating_sub(1)];
        let written = last.text.chars().count().max(last.length);
        let place = format!("{}:{}", last.line, last.column + written);
        Err(match self.raw() {
            ";" => self.error("expected ',' and not ';'"),
            "" => format!("{place}: expected '{close}'"),
            next => format!("{place}: expected ',' before '{next}'"),
        })
    }

    fn name(&mut self) -> Result<String, String> {
        let token = self.token();
        if token.kind != TokenKind::TextLiteral
            && !self
                .raw()
                .starts_with(|c: char| c.is_alphabetic() || c == '_')
        {
            return Err(self.error("expected a name"));
        }
        let name = token.text.clone();
        if name.is_empty() {
            return Err(self.error("empty name"));
        }
        self.at += 1;
        Ok(name)
    }

    fn path(&mut self) -> Result<String, String> {
        let mut path = self.name()?;
        while self.take(".") {
            path.push('.');
            path.push_str(&self.name()?);
        }
        Ok(path)
    }

    /// What stands behind `remove`: a component or a child of the entity it is written in, and nothing further down.
    fn removed(&mut self) -> Result<String, String> {
        let start = self.at;
        let mut inside = Vec::new();
        let mut name = self.name()?;
        while self.take(".") {
            inside.push(std::mem::replace(&mut name, self.name()?));
        }
        if inside.is_empty() {
            return Ok(name);
        }
        let mut nested = format!("remove {},", name_literal(&name));
        for entity in inside.iter().rev() {
            nested = format!("entity {} {{ {nested} }}", name_literal(entity));
        }
        Err(format!("{}: `remove` takes one name. Write `{nested}`.", self.place(start)))
    }

    fn fields(&mut self, depth: usize, of: Option<EngineFields>) -> Result<Fields, String> {
        self.expect("{")?;
        let mut fields = Fields::new();
        let mut done = self.take("}");
        while !done {
            let name = self.name()?;
            if fields.iter().any(|(key, _)| *key == name) {
                return Err(self.error(format!("duplicate field '{name}'")));
            }
            self.expect(":")?;
            let start = self.at;
            let value = self.value_of(&name, of, depth + 1)?;
            if depth == 0
                && of.is_none()
                && let Some((_, error)) = self.quoted(start)
            {
                self.quoted.push((name.clone(), error));
            }
            fields.push((name, value));
            done = self.ends_entry("}")?;
        }
        Ok(fields)
    }

    /// The unit that stands right behind a number which ends at `end`.
    fn unit_at(&self, end: usize) -> Option<Unit> {
        (self.token().index == end).then(|| Unit::of(self.raw())).flatten()
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.error("value nesting limit reached"));
        }
        if self.raw() == "{" {
            return Ok(Value::Object(self.fields(depth, None)?));
        }
        if self.take("[") {
            let mut values = Vec::new();
            while !self.take("]") {
                values.push(self.value(depth + 1)?);
                if !self.take(",") {
                    self.expect("]")?;
                    break;
                }
            }
            return Ok(Value::Array(values));
        }
        if self.raw() == "vec" && self.tokens.get(self.at + 1).is_some_and(|next| next.text == "(") {
            return Err(self.error("a vector is written without 'vec', as (1, 2)"));
        }
        if self.take("(") {
            let mut values = Vec::new();
            loop {
                let n = self
                    .value(depth + 1)?
                    .as_f64()
                    .filter(|n| (*n as f32).is_finite())
                    .ok_or_else(|| self.error("expected a finite vector coordinate"))?;
                values.push(n as f32);
                if !self.take(",") {
                    break;
                }
                if values.len() == 4 {
                    return Err(self.error("a vector holds at most four coordinates"));
                }
            }
            self.expect(")")?;
            return Ok(Value::Vector(values));
        }
        if self.take("true") {
            return Ok(Value::Bool(true));
        }
        if self.take("false") {
            return Ok(Value::Bool(false));
        }
        if self.take("null") {
            return Ok(Value::Null);
        }
        let negative = self.take("-");
        if self.token().kind == TokenKind::Number {
            let start = self.token().index;
            let mut end = start + self.token().length;
            self.at += 1;
            if self.source[start..].starts_with("0x") && self.token().index == end {
                end += self.token().length;
                self.at += 1;
                let n = u32::from_str_radix(&self.source[start + 2..end], 16)
                    .map_err(|_| self.error("invalid hexadecimal literal"))?;
                return Ok(Value::Number(if negative {
                    -f64::from(n)
                } else {
                    f64::from(n)
                }));
            }
            // Without a space between, as in `90deg`.
            let mut unit = self.unit_at(end);
            if unit.is_none() && self.token().index == end && self.raw().starts_with(['e', 'E']) {
                end += self.token().length;
                self.at += 1;
                if self
                    .source
                    .as_bytes()
                    .get(end - 1)
                    .is_some_and(|c| matches!(c, b'e' | b'E'))
                    && self.token().index == end
                    && matches!(self.raw(), "+" | "-")
                {
                    end += self.token().length;
                    self.at += 1;
                }
                if self.token().kind == TokenKind::Number && self.token().index == end {
                    end += self.token().length;
                    self.at += 1;
                }
                unit = self.unit_at(end);
            }
            let n = self.source[start..end]
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| self.error("invalid numeric literal"))?;
            let n = if negative { -n } else { n };
            return Ok(match unit {
                Some(unit) => {
                    self.at += 1;
                    Value::Measure(n, unit)
                }
                None => Value::Number(n),
            });
        }
        if negative {
            return Err(self.error("expected a number"));
        }
        if self.token().kind == TokenKind::TextLiteral {
            if !self.raw().ends_with('"') || self.raw().len() < 2 {
                return Err(self.error("unterminated string"));
            }
            let text = self.token().text.clone();
            self.at += 1;
            return Ok(Value::String(text));
        }
        self.path().map(Value::String)
    }

    fn node(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH || self.budget == 0 {
            return Err(self.error("entity nesting or count limit reached"));
        }
        self.budget -= 1;
        let name = self.name()?;
        let base = self.take(":").then(|| self.path()).transpose()?;
        self.expect("{")?;
        let mut edits = Vec::new();
        let mut siblings = HashSet::new();
        let mut instances = HashSet::new();
        let mut done = self.take("}");
        while !done {
            if self.take("entity") {
                let child = self.node(depth + 1)?;
                if !siblings.insert(child.name.clone()) {
                    return Err(self.error(format!("duplicate sibling '{}'", child.name)));
                }
                edits.push(Edit::Child(child));
            } else if self.take("remove") {
                edits.push(Edit::Remove(self.removed()?));
            } else {
                let start = self.at;
                let field = self.path()?;
                if self.take(":") {
                    not_of_an_entity(&field).map_err(|error| format!("{}: {error}", self.place(start)))?;
                    let (inside, value_at) = (field.contains('.'), self.at);
                    let of = (!inside).then(|| EngineFields::of_entity(self.in_3d));
                    let value = self.value_of(&field, of, 0)?;
                    let quoted = if inside { self.quoted(value_at).map(|(_, error)| error) } else { None };
                    edits.push(Edit::Field(field, value, Written { place: self.place(start), quoted }));
                } else {
                    let of = EngineFields::of_component(self.in_3d, &field);
                    let of = of.map_err(|error| format!("{}: {error}", self.place(start)))?;
                    let name = self.name()?;
                    self.quoted.clear();
                    if !instances.insert(name.clone()) {
                        return Err(self.error(format!("duplicate component instance '{name}'")));
                    }
                    edits.push(Edit::Component {
                        kind: field,
                        name,
                        fields: self.fields(0, of)?,
                        quoted: std::mem::take(&mut self.quoted),
                    });
                }
            }
            done = self.ends_entry("}")?;
        }
        Ok(Node { name, base, edits })
    }
}

/// Reads what an editor sends for a component, a line for each `name: value`.
#[cfg(any(feature = "tools", feature = "scripting"))]
pub fn parse_fields(source: &str) -> Result<Fields, String> {
    let mut parser = Parser::new(source);
    let mut fields = Fields::new();
    while parser.token().kind != TokenKind::EndOfFile {
        let name = parser.name()?;
        parser.expect(":")?;
        put(&mut fields, name, parser.value(1)?);
        let line = parser.tokens[parser.at - 1].line;
        if !parser.take(",") && parser.token().kind != TokenKind::EndOfFile && parser.token().line == line {
            return Err(parser.error("expected ',' or a new line"));
        }
    }
    Ok(fields)
}

impl DocumentV2 {
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut parser = Parser::new(source);
        let kind = if parser.take("scene") {
            DocumentKind::Scene
        } else {
            if !parser.take("prefab") {
                return Err(parser.error("a document starts with 'scene 2d', 'scene 3d', 'prefab 2d' or 'prefab 3d'"));
            }
            DocumentKind::Prefab
        };
        let in_3d = parser.take("3");
        parser.in_3d = in_3d;
        if !(in_3d || parser.take("2")) || !parser.take("d") {
            let word = if kind == DocumentKind::Scene { "scene" } else { "prefab" };
            return Err(parser.error(format!("expected '{word} 2d' or '{word} 3d'")));
        }
        let wrapped = parser.take("{");
        let namespace = if parser.take("namespace") {
            let namespace = parser.path()?;
            parser.expect(";")?;
            namespace
        } else {
            String::new()
        };
        let settings = if parser.take("settings") {
            parser.fields(0, None)?
        } else {
            Fields::new()
        };
        let mut roots = Vec::new();
        let mut names = HashSet::new();
        while parser.take("entity") {
            let root = parser.node(0)?;
            if !names.insert(root.name.clone()) {
                return Err(parser.error(format!("duplicate root '{}'", root.name)));
            }
            roots.push(root);
        }
        if wrapped {
            parser.expect("}")?;
        }
        if parser.token().kind != TokenKind::EndOfFile {
            return Err(parser.error("expected an entity"));
        }
        if kind == DocumentKind::Prefab && roots.len() != 1 {
            return Err("a prefab requires exactly one root entity".into());
        }
        Ok(Self {
            kind,
            in_3d,
            source: source.to_owned(),
            namespace,
            settings,
            roots,
        })
    }

    pub fn kind(&self) -> DocumentKind {
        self.kind
    }

    /// Whether it starts with `scene 3d` or `prefab 3d`.
    pub fn is_3d(&self) -> bool {
        self.in_3d
    }

    pub fn serialize_v2(&self) -> String {
        format_source(&self.source)
    }

    pub(super) fn expand<F>(
        &self,
        path: &str,
        load: F,
    ) -> Result<(String, Fields, Vec<EntitySpec>), String>
    where
        F: FnMut(&str, &str) -> Result<(String, DocumentV2), String>,
    {
        let roots = self.entities(path, load, &mut None)?;
        let name = if !self.namespace.is_empty() {
            self.namespace.clone()
        } else if path.is_empty() {
            roots
                .first()
                .map_or_else(String::new, |entity| entity.name.clone())
        } else {
            path.rsplit('/')
                .next()
                .unwrap_or(path)
                .split('.')
                .next()
                .unwrap_or(path)
                .to_owned()
        };
        Ok((name, self.settings.clone(), roots))
    }

    /// All entities with what their prefabs give them. With a list in `without` a prefab that can't be read is no error:
    /// what uses it stands there with what it has itself, and the list says why.
    pub(super) fn entities<F>(
        &self,
        path: &str,
        load: F,
        without: &mut Option<Vec<String>>,
    ) -> Result<Vec<EntitySpec>, String>
    where
        F: FnMut(&str, &str) -> Result<(String, DocumentV2), String>,
    {
        let (in_3d, stack) = (self.in_3d, vec![path.to_owned()]);
        let mut resolver = Resolver { in_3d, stack, budget: MAX_ENTITIES, load, without };
        let mut entity_budget = MAX_ENTITIES;
        let entity = |node| {
            let resolved = resolver.node(node, path, None, 0)?;
            EntitySpec::parse(&resolved.into_value(self.in_3d), 0, &mut entity_budget)
        };
        self.roots.iter().map(entity).collect()
    }

    pub(super) fn scene<F>(&self, path: &str, load: F) -> Result<SceneSpec, String>
    where
        F: FnMut(&str, &str) -> Result<(String, DocumentV2), String>,
    {
        if self.kind != DocumentKind::Scene {
            return Err("expected a scene document".into());
        }
        let (name, properties, entities) = self.expand(path, load)?;
        Ok(SceneSpec {
            name,
            scene_type: if self.in_3d { SCENE_3D } else { "Scene2D" }.into(),
            properties,
            entities,
        })
    }

    pub(super) fn prefab<F>(&self, path: &str, load: F) -> Result<PrefabSpec, String>
    where
        F: FnMut(&str, &str) -> Result<(String, DocumentV2), String>,
    {
        if self.kind != DocumentKind::Prefab {
            return Err("expected a prefab document".into());
        }
        let (name, _, mut roots) = self.expand(path, load)?;
        Ok(PrefabSpec {
            name,
            root: roots.remove(0),
        })
    }
}

#[derive(Default)]
struct Resolved {
    name: String,
    fields: Fields,
    components: Vec<(String, String, Fields)>,
    /// Component, field, and what is wrong with the quotes around its value.
    quoted: Vec<(String, String, String)>,
    children: Vec<Self>,
}

fn put(fields: &mut Fields, key: String, value: Value) {
    if let Some((_, old)) = fields.iter_mut().find(|(name, _)| *name == key) {
        *old = value;
    } else {
        fields.push((key, value));
    }
}

/// The engine before this one had entities of a type, which took properties of their own.
fn not_of_an_entity(field: &str) -> Result<(), String> {
    if !matches!(field, "type" | "properties") {
        return Ok(());
    }
    Err(format!(
        "an entity has no '{field}'. Give it a component, 'Sprite2D look {{ }}', or make it from a prefab, 'entity Coin: prefabs.coin {{ }}'"
    ))
}

fn put_path(fields: &mut Fields, path: &[&str], value: Value) -> Result<(), String> {
    if let [key] = path {
        put(fields, (*key).into(), value);
        return Ok(());
    }
    let key = path[0];
    if !fields.iter().any(|(name, _)| name == key) {
        fields.push((key.into(), Value::Object(Vec::new())));
    }
    let Some((_, Value::Object(child))) = fields.iter_mut().find(|(name, _)| name == key) else {
        return Err(format!("'{key}' is not an object"));
    };
    put_path(child, &path[1..], value)
}

impl Resolved {
    fn child_mut(&mut self, name: &str) -> Option<&mut Self> {
        self.children.iter_mut().find(|child| child.name == name)
    }

    fn set(&mut self, path: &[&str], value: Value, quoted: Option<&str>, in_3d: bool) -> Result<(), String> {
        let refused = |of: Option<EngineFields>, name: &str| {
            let named = of.map_or(Ok(false), |of| of.takes_names(name))?;
            quoted.filter(|_| named).map_or(Ok(()), |error| Err(error.to_owned()))
        };
        if let [key] = path {
            not_of_an_entity(key)?;
            refused(Some(EngineFields::of_entity(in_3d)), key)?;
            super::documents::check_pose(key, &value, in_3d)?;
            return put_path(&mut self.fields, &[*key], value);
        }
        if let Some(child) = self.child_mut(path[0]) {
            return child.set(&path[1..], value, quoted, in_3d);
        }
        if let Some((_, kind, fields)) = self
            .components
            .iter_mut()
            .find(|(name, _, _)| name == path[0])
        {
            let of = EngineFields::of_component(in_3d, kind)?;
            refused(of, path[1])?;
            self.quoted.retain(|(component, field, _)| component != path[0] || field != path[1]);
            if let Some(error) = quoted.filter(|_| of.is_none()) {
                self.quoted.push((path[0].to_owned(), path[1].to_owned(), error.to_owned()));
            }
            return put_path(fields, &path[1..], value);
        }
        Err(format!("unknown override target '{}'", path.join(".")))
    }

    fn remove(&mut self, name: &str) -> Result<(), String> {
        if let Some(i) = self.components.iter().position(|(instance, _, _)| instance == name) {
            self.components.remove(i);
        } else if let Some(i) = self.children.iter().position(|child| child.name == name) {
            self.children.remove(i);
        } else {
            return Err(format!("unknown remove target '{name}'"));
        }
        Ok(())
    }

    fn into_value(self, in_3d: bool) -> Value {
        let own_pose = if in_3d { "Transform3D" } else { "Transform2D" };
        let mut entity = vec![("name".into(), Value::String(self.name))];
        let mut transform = Fields::new();
        let mut properties = Fields::new();
        for (key, value) in self.fields {
            match key.as_str() {
                "tags" | "layer" | "enabled" | "spatial" => entity.push((key, value)),
                // Only the view of an editor asks for it.
                "locked" => {}
                "at" => put(&mut transform, "pos".into(), value),
                "rotation" | "size" | "scale" | "origin" | "z_offset" => {
                    put(&mut transform, key, value)
                }
                _ => properties.push((key, value)),
            }
        }
        let mut components = Vec::new();
        for (instance, kind, fields) in self.components {
            let quoted = self.quoted.iter().filter(|(component, ..)| *component == instance);
            let quoted: Fields = quoted.map(|(_, field, error)| (field.clone(), Value::String(error.clone()))).collect();
            if kind.strip_prefix("Horizon.Engine.").unwrap_or(&kind) == own_pose {
                for (key, value) in fields {
                    let key = if key == "at" { "pos".into() } else { key };
                    put(&mut transform, key, value);
                }
            } else {
                components.push(Value::Object(vec![
                    ("type".into(), Value::String(kind)),
                    ("name".into(), Value::String(instance)),
                    ("properties".into(), Value::Object(fields)),
                    ("quoted".into(), Value::Object(quoted)),
                ]));
            }
        }
        // Every entity of a 3D document is in 3D, also where it leaves its pose out.
        let nowhere = entity.iter().any(|(key, value)| key == "spatial" && value.as_str() == Some("none"));
        if !transform.is_empty() || (in_3d && !nowhere) {
            let key = if in_3d { "transform_3d" } else { "transform_2d" };
            entity.push((key.into(), Value::Object(transform)));
        }
        entity.push(("properties".into(), Value::Object(properties)));
        entity.push(("components".into(), Value::Array(components)));
        entity.push((
            "children".into(),
            Value::Array(self.children.into_iter().map(|child| child.into_value(in_3d)).collect()),
        ));
        Value::Object(entity)
    }
}

struct Resolver<'a, F> {
    in_3d: bool,
    stack: Vec<String>,
    budget: usize,
    load: F,
    /// See [`DocumentV2::entities`].
    without: &'a mut Option<Vec<String>>,
}

impl<F> Resolver<'_, F>
where
    F: FnMut(&str, &str) -> Result<(String, DocumentV2), String>,
{
    fn node(
        &mut self,
        node: &Node,
        path: &str,
        inherited: Option<Resolved>,
        depth: usize,
    ) -> Result<Resolved, String> {
        if depth > MAX_DEPTH || self.stack.len() > MAX_DEPTH || self.budget == 0 {
            return Err("expanded prefab depth or entity count limit reached".into());
        }
        self.budget -= 1;
        // What is written for the parts of a prefab has no place without it.
        let mut is_whole = true;
        let mut result = match &node.base {
            Some(base) => match (self.prefab(base, path, depth), &mut *self.without) {
                (Ok(prefab), _) => prefab,
                (Err(why), Some(without)) => {
                    is_whole = false;
                    if !without.contains(&why) {
                        without.push(why);
                    }
                    Resolved::default()
                }
                (Err(why), None) => return Err(why),
            },
            None => inherited.unwrap_or_default(),
        };
        result.name.clone_from(&node.name);
        for edit in &node.edits {
            match edit {
                Edit::Field(key, value, Written { place, quoted }) => {
                    let path = key.split('.').collect::<Vec<_>>();
                    let set = result.set(&path, value.clone(), quoted.as_deref(), self.in_3d);
                    if is_whole {
                        set.map_err(|error| format!("{place}: {error}"))?;
                    }
                }
                Edit::Remove(key) => {
                    let removed = result.remove(key);
                    if is_whole {
                        removed?;
                    }
                }
                Edit::Component { kind, name, fields, quoted } => {
                    let given = |field: &String| fields.iter().any(|(key, _)| key == field);
                    result.quoted.retain(|(component, field, _)| component != name || !given(field));
                    let quoted = quoted.iter().map(|(field, error)| (name.clone(), field.clone(), error.clone()));
                    result.quoted.extend(quoted);
                    if let Some((_, inherited, properties)) =
                        result.components.iter_mut().find(|(id, _, _)| id == name)
                    {
                        if inherited != kind {
                            return Err(format!(
                                "component '{name}' already has type '{inherited}'"
                            ));
                        }
                        for (key, value) in fields {
                            put(properties, key.clone(), value.clone());
                        }
                    } else {
                        result
                            .components
                            .push((name.clone(), kind.clone(), fields.clone()));
                    }
                }
                Edit::Child(child) => {
                    if let Some(index) = result
                        .children
                        .iter()
                        .position(|entry| entry.name == child.name)
                    {
                        let inherited = result.children.remove(index);
                        result
                            .children
                            .insert(index, self.node(child, path, Some(inherited), depth + 1)?);
                    } else {
                        result
                            .children
                            .push(self.node(child, path, None, depth + 1)?);
                    }
                }
            }
        }
        Ok(result)
    }

    /// What the prefab `base` gives an entity of the document `owner`.
    fn prefab(&mut self, base: &str, owner: &str, depth: usize) -> Result<Resolved, String> {
        let (path, prefab) = (self.load)(owner, base)?;
        if self.stack.contains(&path) {
            return Err(format!("prefab cycle: {} -> {path}", self.stack.join(" -> ")));
        }
        if prefab.kind != DocumentKind::Prefab {
            return Err(format!("'{path}' is not a prefab"));
        }
        if prefab.in_3d != self.in_3d {
            let kind = |in_3d| if in_3d { "3D" } else { "2D" };
            let owner = if owner.is_empty() { "this document" } else { owner };
            return Err(format!(
                "'{owner}' is {} and its prefab '{path}' is {}. They have to be the same",
                kind(self.in_3d),
                kind(prefab.in_3d)
            ));
        }
        self.stack.push(path.clone());
        let result = self.node(&prefab.roots[0], &path, None, depth + 1);
        self.stack.pop();
        result
    }
}

pub(super) fn no_prefab(_: &str, name: &str) -> Result<(String, DocumentV2), String> {
    Err(format!(
        "cannot resolve prefab '{name}' without an asset store"
    ))
}

fn write_field(out: &mut String, indent: &str, key: &str, value: &Value) {
    use std::fmt::Write;
    let _ = writeln!(out, "{indent}{}: {},", name_literal(key), horizon_hidl::write_value(value));
}

/// As [`write_field`], for a value that is one of the known names, which has no quotes.
fn write_name(out: &mut String, indent: &str, key: &str, value: &Value) {
    use std::fmt::Write;
    match value {
        Value::String(name) => {
            let _ = writeln!(out, "{indent}{}: {},", name_literal(key), name_literal(name));
        }
        Value::Array(names) if !names.is_empty() => {
            let names: Vec<_> = names.iter().map(|name| match name {
                Value::String(name) => name_literal(name),
                other => horizon_hidl::write_value(other),
            }).collect();
            let _ = writeln!(out, "{indent}{}: [{}],", name_literal(key), names.join(", "));
        }
        _ => write_field(out, indent, key, value),
    }
}

/// `SortingLayer` as documents and scripts write it, `sorting_layer`.
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn name_literal(name: &str) -> String {
    let mut chars = name.chars();
    if chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
    {
        name.to_owned()
    } else {
        horizon_hidl::write_value(&Value::String(name.to_owned()))
    }
}

fn write_node(out: &mut String, entity: &EntitySpec, depth: usize, in_3d: bool, registry: &Registry) {
    use std::fmt::Write;
    let indent = "    ".repeat(depth);
    let inner = format!("{indent}    ");
    let _ = writeln!(out, "{indent}entity {} {{", name_literal(&entity.name));
    let object = entity.to_object().to_value();
    if let Value::Object(fields) = object {
        for (key, value) in fields {
            match (key.as_str(), value) {
                // A 2D pose, of an entity a script made, means nothing in a 3D document.
                ("transform_2d", _) if in_3d => {}
                ("transform_2d" | "transform_3d", Value::Object(fields)) => {
                    for (key, value) in fields {
                        match key.as_str() {
                            "pos" => write_field(out, &inner, "at", &value),
                            "origin" => write_name(out, &inner, "origin", &value),
                            _ => write_field(out, &inner, &key, &value),
                        }
                    }
                }
                ("properties", Value::Object(fields)) => {
                    fields.iter().for_each(|(key, value)| write_field(out, &inner, key, value));
                }
                ("enabled", Value::Bool(true)) | ("name" | "components" | "children", _) => {}
                ("tags" | "layer" | "spatial", value) => write_name(out, &inner, &key, &value),
                (_, value) => write_field(out, &inner, &key, &value),
            }
        }
    }
    for (index, component) in entity.components.iter().enumerate() {
        let ty = registry.written_name(&component.type_name);
        let name = match component.name.as_str() {
            "" => format!("component_{index}"),
            name => name_literal(name),
        };
        let _ = writeln!(out, "{inner}{} {name} {{", name_literal(ty));
        for (key, value) in &component.properties {
            let write = if registry.takes_names(&component.type_name, key) { write_name } else { write_field };
            // The fields of a script keep their names as they are.
            let own = registry.is_registered(&component.type_name);
            let key = if own { &snake(key) } else { key };
            write(out, &format!("{inner}    "), key, value);
        }
        let _ = writeln!(out, "{inner}}},");
    }
    for child in &entity.children {
        write_node(out, child, depth + 1, in_3d, registry);
    }
    let _ = writeln!(out, "{indent}}}{}", if depth == 0 { "" } else { "," });
}

impl SceneSpec {
    /// The scene as a document, without expanding other documents.
    pub fn to_document(&self) -> Result<DocumentV2, String> {
        use std::fmt::Write;
        let in_3d = self.is_3d();
        let mut source = String::from(if in_3d { "scene 3d\n" } else { "scene 2d\n" });
        if !self.name.is_empty() {
            let _ = writeln!(source, "namespace {};", name_literal(&self.name));
        }
        if !self.properties.is_empty() {
            source.push_str("settings {\n");
            for (key, value) in &self.properties {
                write_field(&mut source, "    ", key, value);
            }
            source.push_str("}\n");
        }
        let registry = Registry::standard();
        for entity in &self.entities {
            write_node(&mut source, entity, 0, in_3d, &registry);
        }
        DocumentV2::parse(&source)
    }
}

impl PrefabSpec {
    /// The prefab as a document.
    pub fn to_document(&self) -> Result<DocumentV2, String> {
        use std::fmt::Write;
        let in_3d = self.root.has_3d();
        let mut source = String::from(if in_3d { "prefab 3d\n" } else { "prefab 2d\n" });
        if !self.name.is_empty() {
            let _ = writeln!(source, "namespace {};", name_literal(&self.name));
        }
        write_node(&mut source, &self.root, 0, in_3d, &Registry::standard());
        DocumentV2::parse(&source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_nested_variants_and_keeps_comments_on_save() {
        let text = "// street\nscene 2d\nnamespace example;\nsettings { gravity: (0,-980), clear: 0x14131b, tick_rate: 60 }\nentity Actor: variant { Visual.skin.tint: 0xffffff, entity Visual { remove old } }";
        let doc = DocumentV2::parse(text).unwrap();
        let spec = doc.scene("level.scene.hor", |_, name| {
            let source = match name {
                "variant" => "prefab 2d entity Variant: base { Visual.skin.tint: 0x121212 }",
                "base" => "prefab 2d entity Base { entity Visual { Sprite2D skin { tint: 0x111111 }, Text2D old { text: \"\" } } }",
                _ => return Err(name.into()),
            };
            Ok((name.into(), DocumentV2::parse(source)?))
        }).unwrap();
        assert_eq!(spec.name, "example");
        assert_eq!(spec.properties[1].1.as_f64(), Some(0x14131b as f64));
        let visual = &spec.entities[0].children[0];
        assert_eq!(visual.components.len(), 1);
        assert_eq!(
            visual.components[0].properties[0].1.as_f64(),
            Some(0xffffff as f64)
        );
        let saved = doc.serialize_v2();
        assert!(saved.starts_with("// street\nscene 2d\n"));
        assert!(saved.contains("Visual.skin.tint: 0xffffff"));
        assert_eq!(DocumentV2::parse(&saved).unwrap().serialize_v2(), saved);
    }

    #[test]
    fn remove_takes_one_name_and_says_how_to_write_what_is_further_down() {
        let error = |text: &str| DocumentV2::parse(text).err().unwrap();
        assert_eq!(
            error("scene 2d\nentity Actor: variant {\n    remove Arm.hand,\n}"),
            "3:12: `remove` takes one name. Write `entity Arm { remove hand, }`."
        );
        let deeper = error("scene 2d entity Actor: variant { remove Arm.Lower.hand }");
        assert!(deeper.contains("`entity Arm { entity Lower { remove hand, } }`"), "{deeper}");
        assert!(DocumentV2::parse("scene 2d entity Actor: variant { entity Arm { remove hand, }, remove leg }").is_ok());
    }

    #[test]
    fn refuses_duplicates_and_prefab_cycles() {
        assert!(DocumentV2::parse("scene 2d entity x {} entity x {}").is_err());
        assert!(DocumentV2::parse("scene 2d entity x { Text2D a {}, Text2D a {} }").is_err());
        for not_a_dimension in ["scene", "scene 4d", "scene 3", "scene 3dx", "prefab 4d entity a {}", "prefab entity a {}", "scene 2d; entity a {}"] {
            assert!(DocumentV2::parse(not_a_dimension).is_err(), "{not_a_dimension}");
        }
        assert!(!DocumentV2::parse("prefab 2d entity a {}").unwrap().is_3d());
        let doc = DocumentV2::parse("prefab 2d entity a: loop {}").unwrap();
        assert!(
            doc.prefab("loop", |_, _| Ok(("loop".into(), doc.clone())))
                .unwrap_err()
                .contains("cycle")
        );
    }

    #[test]
    fn the_padlock_of_the_editor_means_nothing_to_a_game() {
        for dimension in ["2d", "3d"] {
            let doc = DocumentV2::parse(&format!("scene {dimension} entity a {{ locked: true }}")).unwrap();
            let scene = doc.scene("", no_prefab).unwrap();
            assert!(scene.entities[0].properties.is_empty());
        }
    }

    #[test]
    #[cfg(feature = "scripting")]
    fn names_are_written_as_the_check_wants_them() {
        let prefab = |body: &str| format!("prefab 2d entity Base {{ {body} }}");
        let base = prefab("tags: [hero], Sprite2D look { blend_mode: additive }, entity Arm {}");
        for (body, says) in [
            ("tags: [hero], layer: 2, Sprite2D look { asset: \"a.png\", blend_mode: additive, sorting_layer: 3 }", ""),
            ("Horizon.Engine.Sprite2D look { tint: 0 }, Mine own { Speed: 1, kind: \"fast\" }", ""),
            ("tags: [\"two words\"], Text2D words { text: \"center\" }", ""),
            ("tags: [\"hero\"]", "1:30: One of the known names is written without quotes, `hero`."),
            ("Tags: [hero]", "1:23: 'Tags' is called 'tags'"),
            ("sprite2d look {}", "1:23: 'sprite2d' is called 'Sprite2D'"),
            ("Sprite2D look { BlendMode: additive }", "'BlendMode' is called 'blend_mode'"),
            ("Sprite2D look { color: 0 }", "'color' is called 'tint'"),
            ("Sprite2D look { blend_mode: \"additive\" }", "without quotes, `additive`"),
            ("RigidBody2D body { mask: [1, \"hero\"] }", "without quotes, `hero`"),
            ("look.blend_mode: multiply, Arm.tags: [hero]", ""),
            ("look.blend_mode: \"multiply\"", "1:24: One of the known names"),
            ("look.BlendMode: multiply", "1:24: 'BlendMode' is called"),
            ("Arm.tags: [\"hero\"]", "1:24: One of the known names"),
            ("Arm.position: (1, 1)", "1:24: 'position' is called 'at'"),
        ] {
            let document = if body.contains("Arm.") || body.starts_with("look.") {
                format!("scene 2d entity a: b {{ {body} }}")
            } else {
                format!("scene 2d entity abc {{ {body} }}")
            };
            let load = |_: &str, _: &str| Ok(("b".into(), DocumentV2::parse(&base)?));
            match DocumentV2::parse(&document).and_then(|document| document.scene("a", load)) {
                Ok(_) => assert_eq!(says, "", "{body}"),
                Err(error) => assert!(!says.is_empty() && error.contains(says), "{body}: {error}"),
            }
        }
    }

    #[test]
    fn the_form_of_the_old_engine_is_refused() {
        for old in ["let scene = { name: \"a\", entities: [] };", "#define scene\nlet prefab = {};", ""] {
            assert!(DocumentV2::parse(old).unwrap_err().contains("a document starts with 'scene 2d'"), "{old}");
        }
    }

    #[test]
    fn an_entity_has_no_type() {
        let base = "prefab 2d entity Base { entity Arm {}, Mine own {} }";
        let load = |_: &str, _: &str| Ok(("b".into(), DocumentV2::parse(base)?));
        for (body, says) in [
            ("type: Sprite2D", "1:24: an entity has no 'type'. Give it a component"),
            ("properties: { tint: 0 }", "1:24: an entity has no 'properties'. Give it a component"),
            ("Arm.type: Sprite2D", "1:24: an entity has no 'type'"),
            ("entity Arm { type: Sprite2D }", "1:37: an entity has no 'type'"),
            // What a script calls its own fields is its business.
            ("own.type: 1, Mine more { type: 2, properties: 3 }", ""),
        ] {
            let read = DocumentV2::parse(&format!("scene 2d entity a: b {{ {body} }}"));
            match read.and_then(|document| document.scene("a", load)) {
                Ok(_) => assert_eq!(says, "", "{body}"),
                Err(error) => assert!(!says.is_empty() && error.contains(says), "{body}: {error}"),
            }
        }
    }

    /// A field nothing knows is reported, and saving keeps it where it was.
    #[test]
    fn what_an_entity_has_no_use_for_is_reported_and_kept() {
        let scene = SceneSpec::parse("scene 2d entity a { spatial: none, sped: 3 }").unwrap();
        let report = scene.apply(&mut horizon_scene::World::new(), &Registry::standard());
        assert_eq!(report.unknown_properties, ["a: sped"]);
        let text = scene.to_document().unwrap().serialize_v2();
        assert!(text.contains("\n    sped: 3,\n") && text.contains("\n    spatial: none,\n"), "{text}");
    }

    #[test]
    fn an_entry_ends_with_a_comma() {
        for (body, says) in [
            ("at: (0, 0) size: (1, 1)", "1:31: expected ',' before 'size'"),
            ("at: (0, 0); size: (1, 1)", "and not ';'"),
            ("Sprite2D a { visible: true tint: 0 }", "before 'tint'"),
            ("entity b {} entity c {}", "before 'entity'"),
            ("at: vec(0, 0)", "without 'vec'"),
            ("position: (0, 0)", "1:21: 'position' is called 'at'"),
            ("tags: [hero]", ""),
            ("tags: [hero], Sprite2D a { visible: true, }, entity b {},", ""),
        ] {
            let read = DocumentV2::parse(&format!("scene 2d entity a {{ {body} }}"));
            match read {
                Ok(_) => assert_eq!(says, "", "{body}"),
                Err(error) => assert!(!says.is_empty() && error.contains(says), "{body} {error}"),
            }
        }
    }

    /// The document of section 9.1 of the Horizon 3D plan.
    const CITADEL: &str = r#"scene 3d
settings {
  gravity: (0, -9.81, 0),
  tick_rate: 60,
}

entity World {
  WorldEnvironment3D environment {
    sky: atmosphere,
    sky_intensity: 1,
    gi: probes,
    gi_intensity: 1,
    ambient: 0x202632,
    fog_density: 0.012,
    fog_height: 2,
    fog_falloff: 0.25,
    fog_anisotropy: 0.6,
    exposure: auto,
    tonemap: agx,
    bloom: true,
    bloom_intensity: 0.25,
  },
}

entity Sun {
  rotation: (-38, 32, 0),
  DirectionalLight3D light {
    color: 0xfff1dc,
    illuminance: 90000,
    angular_size: 0.53deg,
    cast_shadows: true,
  },
}

entity Hall {
  entity Floor {
    at: (0, -0.1, 0),
    PrototypeBlock3D block { shape: box, size: (24, 0.2, 16), material: "slate" },
  },
  entity SouthWall {
    at: (0, 2, 8),
    PrototypeBlock3D block {
      shape: doorway_wall,
      size: (24, 4, 0.3),
      opening: (0, 0, 2.2, 3),
      material: "putty",
    },
  },
  entity Stairs {
    at: (-8, 0, -4),
    PrototypeBlock3D block { shape: linear_stairs, size: (3, 2.4, 4.2), steps: 14, material: "orange" },
  },
  entity Lantern {
    at: (4, 3.2, 1),
    OmniLight3D light { color: 0xffb46b, intensity: 900, range: 9, source_radius: 0.08, cast_shadows: true },
  },
  entity Spot {
    at: (-4, 3.6, 0),
    rotation: (-90, 0, 0),
    SpotLight3D light { color: 0xdfe9ff, intensity: 2400, range: 12, inner_angle: 18deg, outer_angle: 32deg },
  },
  entity Reflections {
    at: (0, 2, 0),
    ReflectionProbe3D probe { size: (24, 4, 16), blend: 1, refresh: once },
  },
}

entity Statue {
  at: (0, 0, 14),
  rotation: (0, 180, 0),
  scale: (1.2, 1.2, 1.2),
  NaniteMesh3D mesh {
    asset: "assets/models/guardian.glb",
    cast_shadows: true,
    lod_bias: 0,
  },
  Material3D bronze {
    slot: "Armour",
    base_color: 0xb08050,
    metallic: 1,
    roughness: 0.35,
    normal_map: "assets/textures/bronze_n.png",
  },
  Collider3D hull { shape: mesh },
}

entity Crate {
  at: (3, 1, 2),
  PrototypeBlock3D block { shape: box, size: (0.8, 0.8, 0.8), material: "blue", collide: false },
  RigidBody3D body { mass: 25, friction: 0.6, restitution: 0.1 },
  Collider3D hull { shape: box, size: (0.8, 0.8, 0.8) },
}

entity Fountain {
  at: (0, 0.4, 26),
  AudioSource3D water {
    audio: "assets/audio/fountain.ogg",
    loop: true,
    volume: 0.8,
    min_distance: 2,
    max_distance: 24,
  },
}

entity Overview {
  at: (0, 14, 30),
  rotation: (-28, 0, 0),
  Camera3D camera { fov: 55deg, near: 0.05, active: false },
}

entity Hero : prefabs.character_controller_3d {
  at: (0, 0.1, 4),
  controller.sprint_speed: 8,
}

entity Hud {
  CanvasLayer layer { layout: "layouts/hud.layout.hor", order: 10 },
}
"#;

    const HERO: &str = "prefab 3d
entity Character {
  scale: (1, 1, 1),
  CharacterBody3D body { step_height: 0.35 },
  Script controller { sprint_speed: 6 },
  entity Head { at: (0, 1.6, 0), Camera3D camera { fov: 70deg } },
}";

    fn loads(source: &'static str) -> impl Fn(&str, &str) -> Result<(String, DocumentV2), String> {
        move |_, name| Ok((format!("{}.prefab.hor", name.replace('.', "/")), DocumentV2::parse(source)?))
    }

    #[test]
    fn citadel_scene_parses() {
        use glam::Vec3;
        use horizon_scene::{Spatial, Transform3D, World};

        let doc = DocumentV2::parse(CITADEL).unwrap();
        assert!(doc.is_3d());
        let saved = doc.serialize_v2();
        assert!(saved.starts_with("scene 3d\nsettings {\n"), "{saved}");
        assert_eq!(DocumentV2::parse(&saved).unwrap().serialize_v2(), saved);

        let spec = doc.scene("scenes/citadel.scene.hor", loads(HERO)).unwrap();
        assert!(spec.is_3d());
        assert_eq!(spec.properties[0], ("gravity".into(), Value::Vector(vec![0.0, -9.81, 0.0])));
        let names: Vec<_> = spec.entities.iter().map(|entity| entity.name.as_str()).collect();
        assert_eq!(names, ["World", "Sun", "Hall", "Statue", "Crate", "Fountain", "Overview", "Hero", "Hud"]);
        assert_eq!(spec.entity_count(), 16);
        let entity = |name: &str| spec.entities.iter().find(|entity| entity.name == name).unwrap();
        let wall = &entity("Hall").children[1].components[0];
        assert_eq!((wall.type_name.as_str(), wall.name.as_str()), ("PrototypeBlock3D", "block"));
        assert_eq!(wall.properties[0].1.as_str(), Some("doorway_wall"));
        assert_eq!(wall.properties[2].1, Value::Vector(vec![0.0, 0.0, 2.2, 3.0]));
        let hero = entity("Hero");
        assert_eq!(hero.components[1].properties, [("sprint_speed".into(), Value::Number(8.0))]);
        assert_eq!(entity("Hud").components[0].type_name, "CanvasLayer");

        // Every entity is in 3D, with or without a pose of its own, and those of the prefab too.
        let mut world = World::new();
        let registry = crate::assets2d::Registry::standard();
        spec.apply(&mut world, &registry);
        assert_eq!(world.len(), 16);
        assert!(world.iter().all(|(_, entity)| matches!(entity.spatial(), Spatial::D3(_))));
        let pose = |name: &str| *world.entity(world.find(name).unwrap()).unwrap().transform3d().unwrap();
        assert_eq!(pose("World"), Transform3D::default());
        assert_eq!(pose("Statue").position, Vec3::new(0.0, 0.0, 14.0));
        assert_eq!(pose("Statue").scale, Vec3::splat(1.2));
        assert!((pose("Spot").rotation * -Vec3::Z).abs_diff_eq(-Vec3::Y, 1e-6), "the spot shines down");
        let head = world.world_matrix(world.find("Head").unwrap()).unwrap();
        assert!(head.translation.abs_diff_eq(Vec3::new(0.0, 1.7, 4.0), 1e-6));

        // Read again over the running scene, only what the document places is put back.
        let moved = Transform3D::at(Vec3::splat(5.0));
        for name in ["Crate", "Hall"] {
            world.set_spatial(world.find(name).unwrap(), Spatial::D3(moved));
        }
        spec.apply(&mut world, &registry);
        let pose = |name: &str| *world.entity(world.find(name).unwrap()).unwrap().transform3d().unwrap();
        assert_eq!((pose("Crate").position, pose("Hall")), (Vec3::new(3.0, 1.0, 2.0), moved));
    }

    #[test]
    fn a_scene_can_be_shown_without_a_prefab_that_is_broken() {
        let source = "scene 3d entity Floor { PrototypeBlock3D block {} } \
                      entity Player : prefabs.player { at: (1, 2, 3), nodes.Pivot.at: (0, 1, 0), Sprite2D hat {} }";
        let doc = DocumentV2::parse(source).unwrap();
        let broken = |_: &str, _: &str| Err::<(String, DocumentV2), _>("the prefab is broken".to_owned());
        assert_eq!(doc.scene("a", broken).unwrap_err(), "the prefab is broken");
        let mut without = Some(vec![]);
        let entities = doc.entities("a", broken, &mut without).unwrap();
        assert_eq!(without.unwrap(), ["the prefab is broken"]);
        let names: Vec<_> = entities.iter().map(|entity| (&*entity.name, entity.components.len(), entity.children.len())).collect();
        assert_eq!(names, [("Floor", 1, 0), ("Player", 1, 0)]);
    }

    #[test]
    fn prefab_dimension_mismatch_names_both_files() {
        let flat = "prefab 2d entity Coin { CanvasLayer hud {} }";
        let solid = "prefab 3d entity Coin { CanvasLayer hud {} }";
        for (scene, wrong, right) in [("scene 3d", flat, solid), ("scene 2d", solid, flat)] {
            let doc = DocumentV2::parse(&format!("{scene} entity A : prefabs.coin {{}}")).unwrap();
            let error = doc.scene("scenes/level.scene.hor", loads(wrong)).unwrap_err();
            assert!(error.contains("scenes/level.scene.hor") && error.contains("prefabs/coin.prefab.hor"), "{error}");
            assert!(error.contains("3D") && error.contains("2D"), "{error}");
            doc.scene("scenes/level.scene.hor", loads(right)).unwrap();
        }
        // Also when the wrong one is only reached through another prefab, which is then the one to name.
        let doc = DocumentV2::parse("scene 3d entity A : outer {}").unwrap();
        let error = doc
            .scene("scenes/level.scene.hor", |_, name| {
                let source = if name == "outer" { "prefab 3d entity O : inner {}" } else { flat };
                Ok((format!("{name}.prefab.hor"), DocumentV2::parse(source)?))
            })
            .unwrap_err();
        assert!(error.contains("outer.prefab.hor") && error.contains("inner.prefab.hor"), "{error}");
    }

    #[test]
    fn a_3d_entity_takes_three_numbers_and_has_no_size() {
        let read = |fields: &str| SceneSpec::parse(&format!("scene 3d entity Box {{ {fields} }}"));
        for (fields, says) in [
            ("at: (1, 2)", "three numbers"),
            ("rotation: 90", "'rotation'"),
            ("scale: (1, 2, 3, 4)", "three numbers"),
            ("size: (1, 2, 3)", "'size'"),
            ("z_offset: 1", "'z_offset'"),
        ] {
            let error = read(fields).unwrap_err();
            // A value that can't be is found where it is written, and a name that isn't there in the entity.
            assert!((error.starts_with("1:") || error.contains("'Box'")) && error.contains(says), "{error}");
        }
        let spec = read("Transform3D pose { at: (1, 2, 3), scale: (2, 2, 2) }").unwrap();
        assert!(spec.entities[0].components.is_empty());
        assert_eq!(spec.entities[0].transform3d.unwrap().position, Some(glam::Vec3::new(1.0, 2.0, 3.0)));
        assert!(read("position: (1, 2, 3)").unwrap_err().contains("called 'at'"));
        assert_eq!(read("spatial: none").unwrap().entities[0].transform3d, None);
    }
}
