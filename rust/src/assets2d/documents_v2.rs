//! Comment-preserving source documents and prefab expansion for declarative scenes.
use std::collections::HashSet;

use horizon_hidl::{SyntaxToken, TokenKind, Value, lex_lenient};

use super::builtins::SCENE_NODE;
use super::documents::{EntitySpec, MAX_DEPTH, MAX_ENTITIES, PrefabSpec, SceneSpec};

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

#[derive(Clone, Debug)]
enum Edit {
    Field(String, Value),
    Component {
        kind: String,
        name: String,
        fields: Fields,
    },
    Remove(String),
    Child(Node),
}

pub(super) fn kind(text: &str) -> Option<DocumentKind> {
    let tokens = lex_lenient(text);
    let mut words = tokens.iter().filter(|t| t.kind != TokenKind::Comment);
    let first = words.next()?;
    match first.text.as_str() {
        "scene" => Some(DocumentKind::Scene),
        "prefab" => Some(DocumentKind::Prefab),
        _ => None,
    }
}

/// Migrates legacy data into v2 and keeps its comments ahead of the formatted document.
pub fn migrate_v1_to_v2(source: &str, kind: DocumentKind) -> Result<String, String> {
    if super::documents_v2::kind(source).is_some() {
        let doc = DocumentV2::parse(source)?;
        return if doc.kind() == kind {
            Ok(doc.serialize_v2())
        } else {
            Err("unexpected document kind".into())
        };
    }
    let document = match kind {
        DocumentKind::Scene => SceneSpec::parse(source)?.migrate_v2()?,
        DocumentKind::Prefab => PrefabSpec::parse(source)?.migrate_v2()?,
    };
    let mut result = String::new();
    for token in lex_lenient(source)
        .into_iter()
        .filter(|token| token.kind == TokenKind::Comment)
    {
        result.push_str(&source[token.index..token.index + token.length]);
        result.push('\n');
    }
    result.push_str(&document.serialize_v2());
    Ok(result)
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
}

impl Parser<'_> {
    fn token(&self) -> &SyntaxToken {
        &self.tokens[self.at]
    }

    fn raw(&self) -> &str {
        let t = self.token();
        &self.source[t.index..t.index + t.length]
    }

    fn error(&self, message: impl std::fmt::Display) -> String {
        format!("{}:{}: {message}", self.token().line, self.token().column)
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

    fn fields(&mut self, depth: usize) -> Result<Fields, String> {
        self.expect("{")?;
        let mut fields = Fields::new();
        while !self.take("}") {
            let name = self.name()?;
            if fields.iter().any(|(key, _)| *key == name) {
                return Err(self.error(format!("duplicate field '{name}'")));
            }
            self.expect(":")?;
            fields.push((name, self.value(depth + 1)?));
            self.take(",");
            self.take(";");
        }
        Ok(fields)
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.error("value nesting limit reached"));
        }
        if self.raw() == "{" {
            return Ok(Value::Object(self.fields(depth)?));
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
        let vector = self.take("vec");
        if vector || self.raw() == "(" {
            self.expect("(")?;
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
            if self.token().index == end && self.raw().starts_with(['e', 'E']) {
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
            }
            let n = self.source[start..end]
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| self.error("invalid numeric literal"))?;
            return Ok(Value::Number(if negative { -n } else { n }));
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
        while !self.take("}") {
            if self.take("entity") {
                let child = self.node(depth + 1)?;
                if !siblings.insert(child.name.clone()) {
                    return Err(self.error(format!("duplicate sibling '{}'", child.name)));
                }
                edits.push(Edit::Child(child));
            } else if self.take("remove") {
                edits.push(Edit::Remove(self.path()?));
            } else {
                let field = self.path()?;
                if self.take(":") {
                    edits.push(Edit::Field(field, self.value(0)?));
                } else {
                    let name = self.name()?;
                    if !instances.insert(name.clone()) {
                        return Err(self.error(format!("duplicate component instance '{name}'")));
                    }
                    edits.push(Edit::Component {
                        kind: field,
                        name,
                        fields: self.fields(0)?,
                    });
                }
            }
            self.take(",");
            self.take(";");
        }
        Ok(Node { name, base, edits })
    }
}

/// Reads `name: value` lines as the block of a component has them.
#[cfg(feature = "tools")]
pub(crate) fn parse_fields(source: &str) -> Result<Fields, String> {
    let document = DocumentV2::parse(&format!("scene 2d\nsettings {{\n{source}\n}}\n"))?;
    if document.roots.is_empty() {
        Ok(document.settings)
    } else {
        Err("only fields can be set".into())
    }
}

impl DocumentV2 {
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut parser = Parser {
            source,
            tokens: lex_lenient(source)
                .into_iter()
                .filter(|t| t.kind != TokenKind::Comment)
                .collect(),
            at: 0,
            budget: MAX_ENTITIES,
        };
        let kind = if parser.take("scene") {
            let dimension = parser.token().index;
            if parser.source[dimension..].starts_with("3d") {
                return Err(parser.error("scene 3d is reserved"));
            }
            parser.expect("2")?;
            parser.expect("d")?;
            DocumentKind::Scene
        } else {
            parser.expect("prefab")?;
            DocumentKind::Prefab
        };
        parser.take(";");
        let wrapped = parser.take("{");
        let namespace = if parser.take("namespace") {
            let namespace = parser.path()?;
            parser.expect(";")?;
            namespace
        } else {
            String::new()
        };
        let settings = if parser.take("settings") {
            parser.fields(0)?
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
            source: source.to_owned(),
            namespace,
            settings,
            roots,
        })
    }

    pub fn kind(&self) -> DocumentKind {
        self.kind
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
        let mut resolver = Resolver {
            stack: vec![path.to_owned()],
            budget: MAX_ENTITIES,
            load,
        };
        let mut entity_budget = MAX_ENTITIES;
        let roots = self
            .roots
            .iter()
            .map(|node| {
                let resolved = resolver.node(node, path, None, 0)?;
                EntitySpec::parse(&resolved.into_value(), 0, &mut entity_budget)
            })
            .collect::<Result<Vec<_>, String>>()?;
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
            scene_type: "Scene2D".into(),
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
    children: Vec<Self>,
}

fn put(fields: &mut Fields, key: String, value: Value) {
    if let Some((_, old)) = fields.iter_mut().find(|(name, _)| *name == key) {
        *old = value;
    } else {
        fields.push((key, value));
    }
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

    fn set(&mut self, path: &[&str], value: Value) -> Result<(), String> {
        if let [key] = path {
            return put_path(&mut self.fields, &[*key], value);
        }
        if let Some(child) = self.child_mut(path[0]) {
            return child.set(&path[1..], value);
        }
        if let Some((_, _, fields)) = self
            .components
            .iter_mut()
            .find(|(name, _, _)| name == path[0])
        {
            return put_path(fields, &path[1..], value);
        }
        Err(format!("unknown override target '{}'", path.join(".")))
    }

    fn remove(&mut self, path: &[&str]) -> Result<(), String> {
        if let [name] = path {
            if let Some(i) = self
                .components
                .iter()
                .position(|(instance, _, _)| instance == name)
            {
                self.components.remove(i);
                return Ok(());
            }
            if let Some(i) = self.children.iter().position(|child| child.name == *name) {
                self.children.remove(i);
                return Ok(());
            }
        } else if let Some(child) = self.child_mut(path[0]) {
            return child.remove(&path[1..]);
        }
        Err(format!("unknown remove target '{}'", path.join(".")))
    }

    fn into_value(self) -> Value {
        let mut entity = vec![
            ("name".into(), Value::String(self.name)),
            ("type".into(), Value::String(SCENE_NODE.into())),
        ];
        let mut transform = Fields::new();
        let mut properties = Fields::new();
        for (key, value) in self.fields {
            match key.as_str() {
                "tag" | "layer" | "enabled" | "spatial" => entity.push((key, value)),
                "type" => put(&mut entity, key, value),
                "properties" => {
                    if let Value::Object(fields) = value {
                        for (key, value) in fields {
                            put(&mut properties, key, value);
                        }
                    }
                }
                "at" => put(&mut transform, "pos".into(), value),
                "rotation" | "size" | "scale" | "origin" | "z_offset" => {
                    put(&mut transform, key, value)
                }
                _ => properties.push((key, value)),
            }
        }
        let mut components = Vec::new();
        for (instance, kind, fields) in self.components {
            if kind.eq_ignore_ascii_case("Transform2D") || kind == "Horizon.Engine.Transform2D" {
                for (key, value) in fields {
                    let key = if key == "at" || key == "position" {
                        "pos".into()
                    } else {
                        key
                    };
                    put(&mut transform, key, value);
                }
            } else {
                components.push(Value::Object(vec![
                    ("type".into(), Value::String(kind)),
                    ("name".into(), Value::String(instance)),
                    ("properties".into(), Value::Object(fields)),
                ]));
            }
        }
        if !transform.is_empty() {
            entity.push(("transform_2d".into(), Value::Object(transform)));
        }
        entity.push(("properties".into(), Value::Object(properties)));
        entity.push(("components".into(), Value::Array(components)));
        entity.push((
            "children".into(),
            Value::Array(self.children.into_iter().map(Self::into_value).collect()),
        ));
        Value::Object(entity)
    }
}

struct Resolver<F> {
    stack: Vec<String>,
    budget: usize,
    load: F,
}

impl<F> Resolver<F>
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
        let mut result = if let Some(base) = &node.base {
            let (path, prefab) = (self.load)(path, base)?;
            if self.stack.contains(&path) {
                return Err(format!(
                    "prefab cycle: {} -> {path}",
                    self.stack.join(" -> ")
                ));
            }
            if prefab.kind != DocumentKind::Prefab {
                return Err(format!("'{path}' is not a prefab"));
            }
            self.stack.push(path.clone());
            let result = self.node(&prefab.roots[0], &path, None, depth + 1);
            self.stack.pop();
            result?
        } else {
            inherited.unwrap_or_default()
        };
        result.name.clone_from(&node.name);
        for edit in &node.edits {
            match edit {
                Edit::Field(key, value) => {
                    result.set(&key.split('.').collect::<Vec<_>>(), value.clone())?
                }
                Edit::Remove(key) => result.remove(&key.split('.').collect::<Vec<_>>())?,
                Edit::Component { kind, name, fields } => {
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
}

pub(super) fn no_prefab(_: &str, name: &str) -> Result<(String, DocumentV2), String> {
    Err(format!(
        "cannot resolve prefab '{name}' without an asset store"
    ))
}

fn write_field(out: &mut String, indent: &str, key: &str, value: &Value) {
    use std::fmt::Write;
    let _ = writeln!(
        out,
        "{indent}{}: {},",
        name_literal(key),
        horizon_hidl::write_value(value)
    );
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

fn write_node(out: &mut String, entity: &EntitySpec, depth: usize) {
    use std::fmt::Write;
    let indent = "    ".repeat(depth);
    let inner = format!("{indent}    ");
    let _ = writeln!(out, "{indent}entity {} {{", name_literal(&entity.name));
    let object = entity.to_object().to_value();
    if let Value::Object(fields) = object {
        for (key, value) in fields {
            match (key.as_str(), value) {
                ("transform_2d", Value::Object(fields)) => {
                    for (key, value) in fields {
                        write_field(out, &inner, if key == "pos" { "at" } else { &key }, &value);
                    }
                }
                ("properties", Value::Object(fields)) => {
                    write_field(out, &inner, "properties", &Value::Object(fields));
                }
                ("name" | "components" | "children", _) => {}
                (_, value) => write_field(out, &inner, &key, &value),
            }
        }
    }
    for (index, component) in entity.components.iter().enumerate() {
        let _ = writeln!(
            out,
            "{inner}{} component_{index} {{",
            name_literal(&component.type_name)
        );
        for (key, value) in &component.properties {
            write_field(out, &format!("{inner}    "), key, value);
        }
        let _ = writeln!(out, "{inner}}}");
    }
    for child in &entity.children {
        write_node(out, child, depth + 1);
    }
    let _ = writeln!(out, "{indent}}}");
}

impl SceneSpec {
    /// Converts a legacy scene into an editable v2 document without expanding other documents.
    pub fn migrate_v2(&self) -> Result<DocumentV2, String> {
        use std::fmt::Write;
        let mut source = String::from("scene 2d\n");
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
        for entity in &self.entities {
            write_node(&mut source, entity, 0);
        }
        DocumentV2::parse(&source)
    }
}

impl PrefabSpec {
    /// Converts a legacy prefab into an editable v2 document.
    pub fn migrate_v2(&self) -> Result<DocumentV2, String> {
        use std::fmt::Write;
        let mut source = String::from("prefab\n");
        if !self.name.is_empty() {
            let _ = writeln!(source, "namespace {};", name_literal(&self.name));
        }
        write_node(&mut source, &self.root, 0);
        DocumentV2::parse(&source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_nested_variants_and_keeps_comments_on_save() {
        let text = "// street\nscene 2d\nnamespace example;\nsettings { gravity: (0,-980), clear: 0x14131b, tick_rate: 60 }\nentity Actor: variant { Visual.skin.tint: 0xffffff, remove Visual.old }";
        let doc = DocumentV2::parse(text).unwrap();
        let spec = doc.scene("level.scene.hor", |_, name| {
            let source = match name {
                "variant" => "prefab entity Variant: base { Visual.skin.tint: 0x121212 }",
                "base" => "prefab entity Base { entity Visual { Sprite2D skin { tint: 0x111111 } Text2D old { text: \"\" } } }",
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
    fn refuses_duplicates_and_prefab_cycles() {
        assert!(DocumentV2::parse("scene 2d entity x {} entity x {}").is_err());
        assert!(DocumentV2::parse("scene 2d entity x { Text2D a {} Text2D a {} }").is_err());
        assert!(
            DocumentV2::parse("scene 3d")
                .unwrap_err()
                .contains("reserved")
        );
        let doc = DocumentV2::parse("prefab entity a: loop {}").unwrap();
        assert!(
            doc.prefab("loop", |_, _| Ok(("loop".into(), doc.clone())))
                .unwrap_err()
                .contains("cycle")
        );
    }
}
