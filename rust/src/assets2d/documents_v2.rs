//! Comment-preserving source documents and prefab expansion for declarative scenes.
use std::{borrow::Cow, fmt};

use horizon_hidl::{
    TokenKind, Value,
    documents::{self, Item, Span, Written},
    lex_lenient,
};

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

/// A line and a column, both counted from 1.
#[derive(Clone, Copy, Debug)]
struct Place {
    line: usize,
    column: usize,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Each with the place where it stands.
#[derive(Clone, Debug)]
enum Edit {
    Field {
        /// `["body", "mass"]` for `body.mass`.
        path: Vec<String>,
        value: Value,
        place: Place,
        /// What is wrong with the quotes in the value if it is one of the known names. Only of a field of something
        /// inside the entity, which nobody knows before its prefab is read.
        quoted: Option<String>,
    },
    Component {
        kind: String,
        name: String,
        fields: Fields,
        place: Place,
        /// The fields that are a name in quotes, with what is wrong if it is one of the known names. Only of a
        /// component the engine doesn't know, for whoever knows it.
        quoted: Vec<(String, String)>,
    },
    Remove(String, Place),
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

    fn group(&self, _: &str) -> Option<Self> {
        None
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

/// The first known name in quotes, and what is wrong with it.
fn quoted(item: &Item) -> Option<(Span, String)> {
    match &item.value {
        Written::Text(text) => Some((item.span, quoted_name(text)?)),
        Written::List(items) => items.iter().find_map(quoted),
        Written::Block(entries) => entries.iter().find_map(|entry| quoted(&entry.item)),
        _ => None,
    }
}

/// Makes nodes of what the language has read, and refuses names that the engine has another one for.
struct Reader<'a> {
    source: &'a str,
    /// Where each line starts.
    lines: Vec<usize>,
    in_3d: bool,
}

impl Reader<'_> {
    fn place(&self, span: Span) -> Place {
        let line = self.lines.partition_point(|&start| start <= span.start);
        let before = &self.source[self.lines[line - 1]..span.start];
        Place { line, column: before.chars().count() + 1 }
    }

    fn wrong(&self, span: Span, message: impl fmt::Display) -> String {
        format!("{}: {message}", self.place(span))
    }

    fn value(&self, item: &Item) -> Result<Value, String> {
        documents::value(self.source, item).map_err(with_place)
    }

    /// The value of the field `name` at `span`, which has no quotes if it is one of the known names.
    fn value_of(&self, name: &str, span: Span, item: &Item, of: Option<EngineFields>) -> Result<Value, String> {
        let named = of.map_or(Ok(false), |of| of.takes_names(name)).map_err(|error| self.wrong(span, error))?;
        match named.then(|| quoted(item)).flatten() {
            Some((span, error)) => Err(self.wrong(span, error)),
            None => self.value(item),
        }
    }

    fn node(&self, entity: &documents::Entity) -> Result<Node, String> {
        Ok(Node {
            name: entity.name.text.to_string(),
            base: entity.base.as_ref().map(|base| self.base(base)),
            edits: entity.edits.iter().map(|edit| self.edit(edit)).collect::<Result<_, _>>()?,
        })
    }

    /// `prefabs.coin`, or the path of a file, which ends with `.hor`.
    fn base(&self, base: &documents::Name) -> String {
        let is_file = self.source[base.span.start..].starts_with('"') && !base.text.ends_with(".hor");
        if is_file { format!("{}.prefab.hor", base.text.replace('.', "/")) } else { base.text.to_string() }
    }

    fn edit(&self, edit: &documents::Edit) -> Result<Edit, String> {
        Ok(match edit {
            documents::Edit::Field(path, item) => {
                let span = path[0].span;
                let (of, quoted) = match &path[..] {
                    [only] => {
                        not_of_an_entity(&only.text).map_err(|error| self.wrong(span, error))?;
                        (Some(EngineFields::of_entity(self.in_3d)), None)
                    }
                    _ => (None, quoted(item).map(|(_, error)| error)),
                };
                let value = self.value_of(&path[0].text, span, item, of)?;
                let path = path.iter().map(|name| name.text.to_string()).collect();
                Edit::Field { path, value, place: self.place(span), quoted }
            }
            documents::Edit::Component { kind, name, fields } => {
                let of = EngineFields::of_component(self.in_3d, &kind.text).map_err(|error| self.wrong(kind.span, error))?;
                let value = |field: &documents::Entry| {
                    let value = self.value_of(&field.key, field.key_span, &field.item, of)?;
                    Ok::<_, String>((field.key.to_string(), value))
                };
                let unknown = fields.iter().filter(|_| of.is_none());
                Edit::Component {
                    kind: kind.text.to_string(),
                    name: name.text.to_string(),
                    fields: fields.iter().map(value).collect::<Result<_, _>>()?,
                    place: self.place(kind.span),
                    quoted: unknown.filter_map(|field| Some((field.key.to_string(), quoted(&field.item)?.1))).collect(),
                }
            }
            documents::Edit::Remove(name) => Edit::Remove(name.text.to_string(), self.place(name.span)),
            documents::Edit::Child(child) => Edit::Child(self.node(child)?),
        })
    }
}

fn with_place(error: horizon_hidl::DataError) -> String {
    format!("{}:{}: {error}", error.line, error.column)
}

/// Reads what an editor sends for a component, a line for each `name: value`.
#[cfg(any(feature = "tools", feature = "scripting"))]
pub fn parse_fields(source: &str) -> Result<Fields, String> {
    documents::read_fields(source).map_err(with_place)
}

impl DocumentV2 {
    /// Reads a scene or a prefab as `hidl check` does, so that both refuse the same ones.
    pub fn parse(source: &str) -> Result<Self, String> {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let document = documents::read(source).map_err(with_place)?;
        let after_breaks = source.match_indices('\n').map(|(at, _)| at + 1);
        let reader = Reader { source, lines: std::iter::once(0).chain(after_breaks).collect(), in_3d: document.is_3d };
        let setting = |entry: &documents::Entry| Ok::<_, String>((entry.key.to_string(), reader.value(&entry.item)?));
        Ok(Self {
            kind: if document.is_prefab { DocumentKind::Prefab } else { DocumentKind::Scene },
            in_3d: document.is_3d,
            source: source.to_owned(),
            namespace: document.namespace.into_owned(),
            settings: document.settings.iter().map(setting).collect::<Result<_, _>>()?,
            roots: document.entities.iter().map(|entity| reader.node(entity)).collect::<Result<_, _>>()?,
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
            let mut entity = resolver.entity(node, path, &mut entity_budget)?;
            match (resolver.area(&mut entity, path, &mut entity_budget), &mut *resolver.without) {
                (Err(why), Some(without)) => without.push(why),
                (Err(why), None) => return Err(why),
                (Ok(()), _) => {}
            }
            Ok(entity)
        };
        self.roots.iter().map(entity).collect()
    }

    pub(crate) fn scene<F>(&self, path: &str, load: F) -> Result<SceneSpec, String>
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

/// As [`put`], where an object is a group of fields: what the new one doesn't name stays as it was.
fn put_in_group(fields: &mut Fields, key: String, value: Value) {
    let old = fields.iter_mut().find_map(|(name, old)| match old {
        Value::Object(old) if *name == key => Some(old),
        _ => None,
    });
    match (old, value) {
        (Some(old), Value::Object(new)) => new.into_iter().for_each(|(name, value)| put(old, name, value)),
        (_, value) => put(fields, key, value),
    }
}

/// Whether an object in a component is a group of its fields. In a script's own it is a value.
fn has_groups(in_3d: bool, kind: &str) -> bool {
    cfg!(not(feature = "scripting")) || EngineFields::of_component(in_3d, kind).is_ok_and(|of| of.is_some())
}

/// The engine before this one had entities of a type, which took properties of their own.
fn not_of_an_entity(field: &str) -> Result<(), String> {
    if !matches!(field, "type" | "properties") {
        return Ok(());
    }
    Err(format!(
        "an entity has no '{field}'. Add a component ('Sprite2D look {{ }}') or create it from a prefab ('entity Coin: prefabs.coin {{ }}')"
    ))
}

fn put_path(fields: &mut Fields, path: &[String], value: Value) -> Result<(), String> {
    if let [key] = path {
        put(fields, key.clone(), value);
        return Ok(());
    }
    let key = &path[0];
    if !fields.iter().any(|(name, _)| name == key) {
        fields.push((key.clone(), Value::Object(Vec::new())));
    }
    let Some((_, Value::Object(child))) = fields.iter_mut().find(|(name, _)| name == key) else {
        return Err(format!("'{key}' isn't an object"));
    };
    put_path(child, &path[1..], value)
}

impl Resolved {
    fn child_mut(&mut self, name: &str) -> Option<&mut Self> {
        self.children.iter_mut().find(|child| child.name == name)
    }

    fn set(&mut self, path: &[String], value: Value, quoted: Option<&str>, in_3d: bool) -> Result<(), String> {
        let refused = |of: Option<EngineFields>, name: &str| {
            let named = of.map_or(Ok(false), |of| of.takes_names(name))?;
            quoted.filter(|_| named).map_or(Ok(()), |error| Err(error.to_owned()))
        };
        if let [key] = path {
            not_of_an_entity(key)?;
            refused(Some(EngineFields::of_entity(in_3d)), key)?;
            super::documents::check_pose(key, &value, in_3d)?;
            return put_path(&mut self.fields, path, value);
        }
        if let Some(child) = self.child_mut(&path[0]) {
            return child.set(&path[1..], value, quoted, in_3d);
        }
        if let Some((_, kind, fields)) = self
            .components
            .iter_mut()
            .find(|(name, _, _)| *name == path[0])
        {
            let of = EngineFields::of_component(in_3d, kind)?;
            refused(of, &path[1])?;
            // The whole group would lose what the line doesn't name, and the check refuses it too.
            if let ([component, field], Value::Object(new)) = (path, &value)
                && of.is_some_and(|of| of.group(field).is_some())
            {
                let inside = new.first().map_or("name", |(name, _)| name);
                return Err(format!("a line changes one value of a group, as in '{component}.{field}.{inside}: …'"));
            }
            self.quoted.retain(|(component, field, _)| *component != path[0] || *field != path[1]);
            if let Some(error) = quoted.filter(|_| of.is_none()) {
                self.quoted.push((path[0].clone(), path[1].clone(), error.to_owned()));
            }
            return put_path(fields, &path[1..], value);
        }
        Err(format!("override target '{}' not found", path.join(".")))
    }

    fn remove(&mut self, name: &str) -> Result<(), String> {
        if let Some(i) = self.components.iter().position(|(instance, _, _)| instance == name) {
            self.components.remove(i);
        } else if let Some(i) = self.children.iter().position(|child| child.name == name) {
            self.children.remove(i);
        } else {
            return Err(format!("remove target '{name}' not found"));
        }
        Ok(())
    }

    fn into_value(self, in_3d: bool) -> Value {
        let mut entity = vec![("name".into(), Value::String(self.name))];
        let mut transform = Fields::new();
        let mut properties = Fields::new();
        for (key, value) in self.fields {
            match key.as_str() {
                "tags" | "layer" | "enabled" | "spatial" => entity.push((key, value)),
                "loading" if in_3d => entity.push((key, value)),
                // Only the view of an editor asks for it.
                "locked" => {}
                "position" | "rotation" | "size" | "scale" | "origin" | "z_offset" | "inherit_parent" => {
                    put(&mut transform, key, value)
                }
                _ => properties.push((key, value)),
            }
        }
        let mut components = Vec::new();
        for (instance, kind, fields) in self.components {
            let quoted = self.quoted.iter().filter(|(component, ..)| *component == instance);
            let quoted: Fields = quoted.map(|(_, field, error)| (field.clone(), Value::String(error.clone()))).collect();
            components.push(Value::Object(vec![
                ("type".into(), Value::String(kind)),
                ("name".into(), Value::String(instance)),
                ("properties".into(), Value::Object(fields)),
                ("quoted".into(), Value::Object(quoted)),
            ]));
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
            return Err("the expanded prefab exceeds the limit for depth or entity count".into());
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
                Edit::Field { path, value, place, quoted } => {
                    let set = result.set(path, value.clone(), quoted.as_deref(), self.in_3d);
                    if is_whole {
                        set.map_err(|error| format!("{place}: {error}"))?;
                    }
                }
                Edit::Remove(key, place) => {
                    let removed = result.remove(key);
                    if is_whole {
                        removed.map_err(|error| format!("{place}: {error}"))?;
                    }
                }
                Edit::Component { kind, name, fields, place, quoted } => {
                    let given = |field: &String| fields.iter().any(|(key, _)| key == field);
                    result.quoted.retain(|(component, field, _)| component != name || !given(field));
                    let quoted = quoted.iter().map(|(field, error)| (name.clone(), field.clone(), error.clone()));
                    result.quoted.extend(quoted);
                    if let Some((_, inherited, properties)) =
                        result.components.iter_mut().find(|(id, _, _)| id == name)
                    {
                        if inherited != kind {
                            return Err(format!(
                                "{place}: component '{name}' is already defined with type '{inherited}'"
                            ));
                        }
                        let put = if has_groups(self.in_3d, kind) { put_in_group } else { put };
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

    fn entity(&mut self, node: &Node, path: &str, budget: &mut usize) -> Result<EntitySpec, String> {
        let resolved = self.node(node, path, None, 0)?;
        EntitySpec::parse(&resolved.into_value(self.in_3d), 0, budget)
    }

    /// Puts what is in the scene of an [area](crate::components3d::Area3D) below the entity that has it.
    fn area(&mut self, entity: &mut EntitySpec, owner: &str, budget: &mut usize) -> Result<(), String> {
        let name = &entity.name;
        if entity.children.iter().any(has_area) {
            return Err(format!("An entity below '{name}' has an Area3D. Only an entity at the root of the scene can have one"));
        }
        let Some(scene) = area_of(entity) else { return Ok(()) };
        let (path, document) = (self.load)(owner, scene)?;
        if document.kind != DocumentKind::Scene || !document.in_3d {
            return Err(format!("Area3D of '{name}': '{path}' isn't a 3D scene"));
        }
        if self.stack.contains(&path) {
            return Err(format!("Area3D of '{name}': '{path}' is the scene itself"));
        }
        self.stack.push(path.clone());
        let made: Result<Vec<_>, _> = document.roots.iter().map(|node| self.entity(node, &path, budget)).collect();
        self.stack.pop();
        for inner in made? {
            if has_area(&inner) {
                return Err(format!("Area3D of '{name}': '{}' in '{path}' has an Area3D itself. An area can't contain another one", inner.name));
            }
            // What the scene has itself of one name comes first.
            if !is_for_a_whole_scene(&inner) && !entity.children.iter().any(|child| child.name == inner.name) {
                entity.children.push(inner);
            }
        }
        Ok(())
    }

    /// What the prefab `base` gives an entity of the document `owner`.
    fn prefab(&mut self, base: &str, owner: &str, depth: usize) -> Result<Resolved, String> {
        let (path, prefab) = (self.load)(owner, base)?;
        if self.stack.contains(&path) {
            return Err(format!("circular prefab reference: {} -> {path}", self.stack.join(" -> ")));
        }
        if prefab.kind != DocumentKind::Prefab {
            return Err(format!("'{path}' isn't a prefab"));
        }
        if prefab.in_3d != self.in_3d {
            let kind = |in_3d| if in_3d { "3D" } else { "2D" };
            let owner = if owner.is_empty() { "this document" } else { owner };
            return Err(format!(
                "'{owner}' is {}, but its prefab '{path}' is {}. Both must be 2D or both 3D",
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

fn has_area(entity: &EntitySpec) -> bool {
    entity.components.iter().any(|component| component.type_name == "Area3D") || entity.children.iter().any(has_area)
}

/// The scene file that the area of an entity names.
fn area_of(entity: &EntitySpec) -> Option<&str> {
    let area = entity.components.iter().find(|component| component.type_name == "Area3D")?;
    let (_, scene) = area.properties.iter().find(|(name, _)| name == "scene")?;
    scene.as_str().filter(|scene| !scene.is_empty())
}

/// What a scene has once. The one with the areas has its own, and that of an area is there for when it is opened alone.
fn is_for_a_whole_scene(entity: &EntitySpec) -> bool {
    let once = ["Camera3D", "DirectionalLight3D", "Environment3D", "Streaming3D"];
    entity.components.iter().any(|component| once.contains(&&*component.type_name))
}

pub(super) fn no_prefab(_: &str, name: &str) -> Result<(String, DocumentV2), String> {
    Err(format!(
        "can't resolve prefab '{name}' without an asset store"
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
                            "origin" => write_name(out, &inner, "origin", &value),
                            _ => write_field(out, &inner, &key, &value),
                        }
                    }
                }
                ("properties", Value::Object(fields)) => {
                    fields.iter().for_each(|(key, value)| write_field(out, &inner, key, value));
                }
                ("enabled", Value::Bool(true)) | ("name" | "components" | "children", _) => {}
                ("tags" | "layer" | "spatial" | "loading", value) => write_name(out, &inner, &key, &value),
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
        let ty: Vec<_> = ty.split('.').map(name_literal).collect();
        let _ = writeln!(out, "{inner}{} {name} {{", ty.join("."));
        // The fields of a script keep their names as they are, and an object in it is a value.
        let own = registry.is_registered(&component.type_name);
        let one = |out: &mut String, indent: &str, group: Option<&str>, key: &str, value: &Value| {
            let whole = group.map_or(Cow::Borrowed(key), |group| Cow::Owned(format!("{group}.{key}")));
            let write = if registry.takes_names(&component.type_name, &whole) { write_name } else { write_field };
            let key = if own { Cow::Owned(snake(key)) } else { Cow::Borrowed(key) };
            write(out, indent, &key, value);
        };
        for (key, value) in &component.properties {
            match value {
                Value::Object(fields) if own && !fields.is_empty() => {
                    let _ = writeln!(out, "{inner}    {key}: {{");
                    fields.iter().for_each(|(field, value)| one(out, &format!("{inner}        "), Some(key), field, value));
                    let _ = writeln!(out, "{inner}    }},");
                }
                _ => one(out, &format!("{inner}    "), None, key, value),
            }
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

    /// What an instance doesn't name in a group stays as the prefab has it, in each of the ways to say it.
    #[cfg(feature = "nanite")]
    #[test]
    fn an_instance_changes_one_value_of_a_group() {
        let of = |instance: &str| {
            let text = format!("scene 3d entity Sky: sky {{ {instance} }}");
            let spec = DocumentV2::parse(&text).unwrap().scene("level.scene.hor", |_, name| {
                let source = "prefab 3d entity Sky { Environment3D around { fog: { density: 0.25, height: 3 }, quality: balanced } }";
                Ok((name.into(), DocumentV2::parse(source)?))
            });
            let mut fields = spec.unwrap().entities.remove(0).components.remove(0).properties;
            let Value::Object(fog) = fields.remove(0).1 else { panic!("a group") };
            fog.into_iter().map(|(name, value)| (name, value.as_f64().unwrap())).collect::<Vec<_>>()
        };
        let expected = |density, height| vec![("density".to_owned(), density), ("height".to_owned(), height)];
        assert_eq!(of(""), expected(0.25, 3.0));
        assert_eq!(of("Environment3D around { fog: { density: 0.5 } }"), expected(0.5, 3.0));
        assert_eq!(of("around.fog.density: 1"), expected(1.0, 3.0));
        let whole = DocumentV2::parse("scene 3d entity Sky: sky { around.fog: { density: 1 } }").unwrap();
        let source = "prefab 3d entity Sky { Environment3D around { fog: { density: 0.25, height: 3 } } }";
        let error = whole.scene("level.scene.hor", |_, name| Ok((name.into(), DocumentV2::parse(source)?))).err().unwrap();
        assert!(error.contains("one value of a group, as in 'around.fog.density: …'"), "{error}");
    }

    /// What the language refuses is tested where its reader is. Here it is only that a game says it with the place.
    #[test]
    fn what_the_check_refuses_a_game_refuses() {
        let error = |text: &str| DocumentV2::parse(text).err().unwrap();
        assert_eq!(
            error("prefab 2d\nentity Coin { }\nentity Shine { }"),
            "3:8: A prefab can only have one root entity. Move 'Shine' into the braces of 'Coin'"
        );
        assert!(error("scene 2d\nentity A: prefabs.b {\n    remove Arm.hand,\n}").starts_with("3:"));
        assert!(DocumentV2::parse("scene 2d entity Actor: variant { entity Arm { remove hand, }, remove leg }").is_ok());
        assert!(DocumentV2::parse("scene 2d entity x {} entity x {}").is_err());
        assert!(DocumentV2::parse("scene 2d entity x { Text2D a {}, Text2D a {} }").is_err());
        assert!(DocumentV2::parse("scene 2d { entity x {} }").is_err());
        for not_a_dimension in ["scene", "scene 4d", "scene 3", "scene 3dx", "prefab 4d entity a {}", "prefab entity a {}", "scene 2d; entity a {}"] {
            assert!(DocumentV2::parse(not_a_dimension).is_err(), "{not_a_dimension}");
        }
    }

    #[test]
    fn a_line_finds_what_a_name_with_a_dot_in_it_has() {
        let base = "prefab 2d entity Base { Mine \"part 1.5\" { speed: 1 } }";
        let load = |_: &str, _: &str| Ok(("b".into(), DocumentV2::parse(base)?));
        let doc = DocumentV2::parse("scene 2d entity a: b { \"part 1.5\".speed: 2 }").unwrap();
        let scene = doc.scene("a", load).unwrap();
        assert_eq!(scene.entities[0].components[0].properties, [("speed".into(), Value::Number(2.0))]);
        assert_eq!(DocumentV2::parse("scene 2d\nnamespace \"my hall\";").unwrap().scene("", no_prefab).unwrap().name, "my hall");
    }

    #[test]
    fn refuses_prefab_cycles() {
        assert!(!DocumentV2::parse("prefab 2d entity a {}").unwrap().is_3d());
        let doc = DocumentV2::parse("prefab 2d entity a: loop {}").unwrap();
        assert!(
            doc.prefab("loop", |_, _| Ok(("loop".into(), doc.clone())))
                .unwrap_err()
                .contains("circular")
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
            ("tags: [\"hero\"]", "1:30: Fixed names have no quotes: `hero`."),
            ("Tags: [hero]", "1:23: Use 'tags' instead of 'Tags'"),
            ("sprite2d look {}", "1:23: Use 'Sprite2D' instead of 'sprite2d'"),
            ("Sprite2D look { BlendMode: additive }", "Use 'blend_mode' instead of 'BlendMode'"),
            ("Sprite2D look { color: 0 }", "Use 'tint' instead of 'color'"),
            ("Sprite2D look { blend_mode: \"additive\" }", "Fixed names have no quotes: `additive`"),
            ("RigidBody2D body { mask: [1, \"hero\"] }", "Fixed names have no quotes: `hero`"),
            ("look.blend_mode: multiply, Arm.tags: [hero]", ""),
            ("look.blend_mode: \"multiply\"", "1:24: Fixed names have no quotes"),
            ("look.BlendMode: multiply", "1:24: Use 'blend_mode' instead of 'BlendMode'"),
            ("Arm.tags: [\"hero\"]", "1:24: Fixed names have no quotes"),
            ("Arm.at: (1, 1)", "1:24: Use 'position' instead of 'at'"),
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
        assert!(DocumentV2::parse("#define scene\nlet prefab = {};").is_err());
        for old in ["let scene = { name: \"a\", entities: [] };", ""] {
            let error = DocumentV2::parse(old).unwrap_err();
            assert!(error.starts_with("1:1: A document must start with 'scene 2d'"), "{old}: {error}");
        }
    }

    #[test]
    fn an_entity_has_no_type() {
        let base = "prefab 2d entity Base { entity Arm {}, Mine own {} }";
        let load = |_: &str, _: &str| Ok(("b".into(), DocumentV2::parse(base)?));
        for (body, says) in [
            ("type: Sprite2D", "1:24: an entity has no 'type'. Add a component"),
            ("properties: { tint: 0 }", "1:24: an entity has no 'properties'. Add a component"),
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
            ("position: (0, 0) size: (1, 1)", "1:37: Expected ','"),
            ("position: (0, 0); size: (1, 1)", "1:37: "),
            ("Sprite2D a { visible: true tint: 0 }", "1:47: Expected ','"),
            ("entity b {} entity c {}", "1:32: Expected ','"),
            ("position: vec(0, 0)", "1:31: "),
            ("at: (0, 0)", "1:21: Use 'position' instead of 'at'"),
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
  Environment3D environment {
    sky: { mode: atmosphere, intensity: 1 },
    gi: { mode: probes, intensity: 1, ambient_color: 0x202632 },
    fog: { density: 0.012, height: 2, falloff: 0.25, anisotropy: 0.6 },
    exposure: { mode: auto },
    bloom: { intensity: 0.25 },
    grading: { tonemap: agx },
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
    position: (0, -0.1, 0),
    PrototypeBlock3D block { shape: box, size: (24, 0.2, 16), material: "slate" },
  },
  entity SouthWall {
    position: (0, 2, 8),
    PrototypeBlock3D block {
      shape: doorway_wall,
      size: (24, 4, 0.3),
      opening: (0, 0, 2.2, 3),
      material: "putty",
    },
  },
  entity Stairs {
    position: (-8, 0, -4),
    PrototypeBlock3D block { shape: linear_stairs, size: (3, 2.4, 4.2), steps: 14, material: "orange" },
  },
  entity Lantern {
    position: (4, 3.2, 1),
    OmniLight3D light { color: 0xffb46b, intensity: 900, range: 9, source_radius: 0.08, cast_shadows: true },
  },
  entity Spot {
    position: (-4, 3.6, 0),
    rotation: (-90, 0, 0),
    SpotLight3D light { color: 0xdfe9ff, intensity: 2400, range: 12, inner_angle: 18deg, outer_angle: 32deg },
  },
  entity Reflections {
    position: (0, 2, 0),
    ReflectionProbe3D probe { size: (24, 4, 16), blend: 1, refresh: once },
  },
}

entity Statue {
  position: (0, 0, 14),
  rotation: (0, 180, 0),
  scale: (1.2, 1.2, 1.2),
  Mesh3D mesh {
    asset: "assets/models/guardian.glb",
    cast_shadows: on,
    lod_bias: 0,
  },
  Material3D bronze {
    slot: "Armour",
    base_color: 0xb08050,
    metallic: 1,
    roughness: 0.35,
    maps: { normal: "assets/textures/bronze_n.png" },
  },
  Collider3D hull { shape: mesh },
}

entity Crate {
  position: (3, 1, 2),
  PrototypeBlock3D block { shape: box, size: (0.8, 0.8, 0.8), material: "blue", collision: false },
  RigidBody3D body { mass: 25, friction: 0.6, restitution: 0.1 },
  Collider3D hull { shape: box, size: (0.8, 0.8, 0.8) },
}

entity Fountain {
  position: (0, 0.4, 26),
  AudioSource3D water {
    audio: "assets/audio/fountain.ogg",
    loop: true,
    volume: 0.8,
    min_distance: 2,
    max_distance: 24,
  },
}

entity Overview {
  position: (0, 14, 30),
  rotation: (-28, 0, 0),
  Camera3D camera { fov: 55deg, near: 0.05, active: false },
}

entity Hero : prefabs.character_controller_3d {
  position: (0, 0.1, 4),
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
  entity Head { position: (0, 1.6, 0), Camera3D camera { fov: 70deg } },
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
    fn the_colour_behind_a_scene_is_written_like_every_other() {
        use horizon_core::Color;

        let clear = |settings: &str| {
            let doc = DocumentV2::parse(&format!("scene 2d\nsettings {{ {settings} }}")).unwrap();
            doc.scene("scenes/level.scene.hor", loads(HERO)).unwrap().clear_color()
        };
        assert_eq!(clear("tick_rate: 60"), Ok(None));
        assert_eq!(clear("clear: 0xff8000"), Ok(Some(Color::rgb8(255, 128, 0))));
        assert_eq!(clear("clear: (0.25, 0.5, 1)"), Ok(Some(Color::rgba(0.25, 0.5, 1.0, 1.0))));
        assert!(clear("clear: (0.25, 0.5)").unwrap_err().starts_with("clear: "));
    }

    #[test]
    fn an_area_has_what_is_in_its_scene() {
        let read = |main: &str, harbor: &str| {
            let load = |_: &str, name: &str| match name {
                "Harbor.scene.hor" => Ok((name.to_owned(), DocumentV2::parse(harbor)?)),
                _ => Err(format!("no {name}")),
            };
            DocumentV2::parse(main).unwrap().scene("Main.scene.hor", load).map(|scene| scene.entities)
        };
        let main = "scene 3d
entity Harbor { position: (500, 0, 0), Area3D area { scene: \"Harbor.scene.hor\" }, entity Crane { position: (1, 0, 0) } }";
        let harbor = "scene 3d
entity Eye { Camera3D camera {} }
entity Sun { DirectionalLight3D light {} }
entity Quay { position: (4, 0, 0), entity Bollard {} }
entity Crane { position: (9, 0, 0) }";
        let entities = read(main, harbor).unwrap();
        let [area] = &entities[..] else { panic!("{entities:?}") };
        let names: Vec<_> = area.children.iter().map(|child| (&*child.name, child.transform3d.unwrap().position.unwrap().x)).collect();
        assert_eq!(names, [("Crane", 1.0), ("Quay", 4.0)]);
        let wrong = |main: &str, harbor: &str| read(main, harbor).unwrap_err();
        assert!(wrong(main, main).ends_with("An area can't contain another one"));
        assert!(wrong(main, "scene 2d entity A {}").ends_with("isn't a 3D scene"));
        assert!(wrong("scene 3d entity A { entity B { Area3D area { scene: \"Harbor.scene.hor\" } } }", harbor).contains("at the root of the scene"));
    }

    #[test]
    fn a_scene_can_be_shown_without_a_prefab_that_is_broken() {
        let source = "scene 3d entity Floor { PrototypeBlock3D block {} } \
                      entity Player : prefabs.player { position: (1, 2, 3), nodes.Pivot.position: (0, 1, 0), Sprite2D hat {} }";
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
            ("position: (1, 2)", "three numbers"),
            ("rotation: 90", "'rotation'"),
            ("scale: (1, 2, 3, 4)", "three numbers"),
            ("size: (1, 2, 3)", "'size'"),
            ("z_offset: 1", "'z_offset'"),
        ] {
            let error = read(fields).unwrap_err();
            // A value that can't be is found where it is written, and a name that isn't there in the entity.
            assert!((error.starts_with("1:") || error.contains("'Box'")) && error.contains(says), "{error}");
        }
        let spec = read("position: (1, 2, 3), scale: (2, 2, 2)").unwrap();
        assert!(spec.entities[0].components.is_empty());
        assert_eq!(spec.entities[0].transform3d.unwrap().position, Some(glam::Vec3::new(1.0, 2.0, 3.0)));
        assert!(read("at: (1, 2, 3)").unwrap_err().contains("Use 'position' instead of 'at'"));
        assert_eq!(read("spatial: none").unwrap().entities[0].transform3d, None);
    }
}
