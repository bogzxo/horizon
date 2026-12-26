//! A layout as it is written, `layout` and then `stack page { ... }`, and what it comes to with the values of the
//! moment.
//!
//! A [`LayoutDocument`] is read once. [`LayoutDocument::evaluate`] asks a [`LayoutScope`] for what only the running game
//! knows, such as `scene.Hero.stats.coins`, and gives a [`LayoutTree`], in which every value is known. The game and the
//! preview of an editor both go this way and build the tree with the same [`LayoutView`](super::LayoutView), so a
//! layout looks the same in both. An expression can only read, so a layout never changes the game it is shown over.

use std::collections::HashMap;
use std::sync::Arc;

use hidl_syntax::layouts::{self, Part, Property};
use hidl_syntax::{Ast, NodeId, NodeKind as N, ParseOptions, Span, TokenKind as K};
use horizon_core::{Rect, Vec2};
use horizon_hidl::Value;

use crate::compositor::UiFit;

/// Deepest nesting of parts, of includes and of an expression.
const MAX_DEPTH: usize = 64;
/// Most parts a `for` or a whole layout makes.
const MAX_PARTS: usize = 20_000;

/// A value while an expression is worked out. It keeps apart what the language does, so `7 / 2` is `3` here as well.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Null,
    Bool(bool),
    Int(i64),
    F32(f32),
    F64(f64),
    Text(String),
    Vector(Vec<f32>),
    List(Vec<Reading>),
    Object(Vec<(String, Reading)>),
    /// One of a few known names, written plainly.
    Word(String),
    /// Something of the scope's own, such as an entity. Only the scope can say what is in it.
    Handle(usize),
}

/// What a layout can read besides what it says itself.
pub trait LayoutScope {
    /// The value of a whole path as it is written, before any of it is looked up. The preview answers here.
    fn known(&self, path: &str) -> Option<Reading> {
        let _ = path;
        None
    }
    /// A name that is always there, such as `scene`.
    fn root(&self, name: &str) -> Option<Reading> {
        let _ = name;
        None
    }
    /// A member of a [`Reading::Handle`]. The error says what is there instead.
    fn member(&self, of: usize, name: &str) -> Result<Reading, String> {
        let _ = of;
        Err(format!("'{name}' is not there"))
    }
    /// The entities with a tag, `world.query(coin)`.
    fn query(&self, tag: &str) -> Option<Reading> {
        let _ = tag;
        None
    }
    /// Told of every value a path leads to, so that a later evaluation can go without the game.
    fn read(&self, path: &str, value: &Reading) {
        let _ = (path, value);
    }
    /// The layout an `include` names, from the folder of the first one.
    fn file(&self, path: &str) -> Result<Arc<LayoutDocument>, String> {
        Err(format!("'{path}' can't be read here"))
    }
    /// Whether there is no game to ask. What isn't known is then shown by its name and is no problem.
    fn stands_in(&self) -> bool {
        false
    }
}

/// A layout without a game: what `@preview { }` says, and the names of everything else.
pub struct Preview<'a> {
    pub document: &'a LayoutDocument,
    pub files: &'a dyn Fn(&str) -> Result<Arc<LayoutDocument>, String>,
}

impl LayoutScope for Preview<'_> {
    fn known(&self, path: &str) -> Option<Reading> {
        self.document.samples.get(path).cloned()
    }
    fn file(&self, path: &str) -> Result<Arc<LayoutDocument>, String> {
        (self.files)(path)
    }
    fn stands_in(&self) -> bool {
        true
    }
}

/// One part of a layout with every value known.
#[derive(Clone, Debug, PartialEq)]
pub struct TreePart {
    /// Which one it is among those next to it. The same from one evaluation to the next.
    pub key: String,
    pub kind: String,
    pub name: Option<String>,
    pub properties: Vec<(String, Value)>,
    /// Properties whose value could not be found out this time.
    pub unknown: Vec<String>,
    pub children: Vec<TreePart>,
    /// The line and the column it is written at, 1-based. Those of the `include` for what comes from another file.
    pub at: (usize, usize),
}

impl TreePart {
    fn written_at(&mut self, at: (usize, usize)) {
        self.at = at;
        self.children.iter_mut().for_each(|child| child.written_at(at));
    }

    pub fn property(&self, name: &str) -> Option<&Value> {
        self.properties.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }
}

/// The screen a layout is made for, `@design { size: (1600, 900), fit: stretch }`. On another one it is scaled as a whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Design {
    pub size: Vec2,
    pub fit: UiFit,
}

impl Design {
    /// How big a unit of the layout is on `screen`, and the room it has there, in its own units.
    pub fn on(&self, screen: Rect) -> (f32, Rect) {
        if screen.is_empty() {
            return (1.0, screen);
        }
        let scale = (screen.width / self.size.x).min(screen.height / self.size.y).max(0.01);
        let seen = Rect::from_corners(screen.min() / scale, screen.max() / scale);
        let room = match self.fit {
            UiFit::Contain => Rect::from_min_size(seen.center() - self.size * 0.5, self.size),
            UiFit::Stretch => seen,
        };
        (scale, room)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutTree {
    /// Without one the layout has as much room as the screen has points.
    pub design: Option<Design>,
    pub root: TreePart,
    /// What could not be read, each with its line.
    pub problems: Vec<String>,
}

/// Why there is no value.
enum Stop {
    /// The layout is wrong and nothing of it can be shown.
    Wrong(Span, String),
    /// The game doesn't have it, now.
    Away(Span, String),
}

type Out<T> = Result<T, Stop>;

fn wrong<T>(at: Span, message: impl Into<String>) -> Out<T> {
    Err(Stop::Wrong(at, message.into()))
}

fn away<T>(at: Span, message: impl Into<String>) -> Out<T> {
    Err(Stop::Away(at, message.into()))
}

/// A layout that was read and has no mistakes in how it is written.
#[derive(Debug)]
pub struct LayoutDocument {
    ast: Arc<Ast>,
    root: NodeId,
    styles: HashMap<String, NodeId>,
    samples: HashMap<String, Reading>,
    design: Option<Design>,
}

/// Whether a text is a layout in this form. Scripts of tools that make widgets with `compositor` calls are not.
pub fn is_layout_document(source: &str) -> bool {
    let mut rest = source.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(comment) = rest.strip_prefix("//") {
            rest = comment.split_once('\n').map_or("", |(_, rest)| rest).trim_start();
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, rest)| rest).trim_start();
        } else {
            break;
        }
    }
    rest.strip_prefix("layout").is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

impl LayoutDocument {
    /// The screen the layout says it is made for.
    pub fn design(&self) -> Option<Design> {
        self.design
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        if !is_layout_document(source) {
            return Err(format!("1:1: {}", layouts::NO_HEADER));
        }
        let parsed = hidl_syntax::parse(source, ParseOptions::default());
        if let Some(error) = parsed.errors.first() {
            return Err(format!("{}: {}", place(source, error.span.start), error.message));
        }
        let ast = parsed.ast;
        let (mut root, mut styles, mut annotations) = (None, HashMap::new(), vec![]);
        for &id in &ast.nodes[ast.root].children {
            let node = &ast.nodes[id];
            match node.kind {
                N::Header | N::Namespace => {}
                N::Annotation => annotations.push(id),
                N::Layout => {
                    for &child in &node.children {
                        match ast.nodes[child].kind {
                            N::Annotation => annotations.push(child),
                            N::Construction => root = Some(child),
                            _ => {}
                        }
                    }
                }
                N::Style => {
                    if let (Some(name), Some(&body)) = (node.name, node.children.last()) {
                        styles.insert(name.text(source).unwrap_or_default().to_owned(), body);
                    }
                }
                _ => {
                    let at = place(source, node.span.start);
                    return Err(format!("{at}: Only styles, '@preview', '@design' and one part belong at the top of a layout"));
                }
            }
        }
        let Some(root) = root else {
            return Err(format!("{}: The layout has no part, such as 'stack page {{ }}'", place(source, source.len())));
        };
        if let Some(mistake) = layouts::check(&ast).first() {
            return Err(format!("{}: {}", place(source, mistake.span.start), mistake.message));
        }
        let mut document = Self { ast, root, styles, samples: HashMap::new(), design: None };
        for id in annotations {
            let node = &document.ast.nodes[id];
            let name = node.name.and_then(|name| name.text(source)).unwrap_or_default();
            let entries = match node.children.last() {
                Some(&body) if name == "preview" => document.written(body, None),
                Some(&body) if name == "design" => document.written(body, Some(layouts::design())),
                _ => wrong(node.span, format!("A layout has no '@{name}', only '@preview' and '@design'")),
            };
            let entries = entries.map_err(|stop| document.say(&stop))?;
            if name == "design" {
                document.design = Some(design(&entries).map_err(|error| format!("{}: {error}", place(source, node.span.start)))?);
            } else {
                document.samples.extend(entries);
            }
        }
        Ok(document)
    }

    /// The layout with the values `scope` has now. `Err` if the layout itself is wrong.
    pub fn evaluate(&self, scope: &dyn LayoutScope) -> Result<LayoutTree, String> {
        let mut problems = vec![];
        let root = self.root_part(scope, String::new(), &mut problems, 0, "")?;
        Ok(LayoutTree { design: self.design, root, problems })
    }

    /// The layout as an editor shows it without a game.
    pub fn preview(&self, files: &dyn Fn(&str) -> Result<Arc<LayoutDocument>, String>) -> Result<LayoutTree, String> {
        self.evaluate(&Preview { document: self, files })
    }

    /// Whether it shows anything that only the game knows.
    pub fn reads_the_game(&self) -> bool {
        self.ast
            .nodes
            .iter()
            .any(|node| node.kind == N::Name && matches!(node.span.text(self.ast.source()), Some("scene" | "world")))
    }

    fn root_part(
        &self,
        scope: &dyn LayoutScope,
        key: String,
        problems: &mut Vec<String>,
        files: usize,
        folder: &str,
    ) -> Result<TreePart, String> {
        let mut eval = Eval { doc: self, scope, locals: vec![], problems, parts: 0, files, folder };
        let part = eval.part(self.root, key, 0);
        part.map_err(|stop| self.say(&stop))
    }

    fn say(&self, stop: &Stop) -> String {
        let (Stop::Wrong(at, message) | Stop::Away(at, message)) = stop;
        format!("{}: {message}", place(self.ast.source(), at.start))
    }

    /// The entries between the braces of an annotation, which nothing of the game is in.
    fn written(&self, body: NodeId, of: Option<&'static Part>) -> Out<Vec<(String, Reading)>> {
        let nothing = |_: &str| Err(String::new());
        let scope = Preview { document: self, files: &nothing };
        let mut problems = vec![];
        let mut eval =
            Eval { doc: self, scope: &scope, locals: vec![], problems: &mut problems, parts: 0, files: 0, folder: "" };
        eval.entries(body, of)
    }
}

fn design(entries: &[(String, Reading)]) -> Result<Design, String> {
    let entry = |name: &str| entries.iter().find(|(own, _)| own == name).map(|(_, value)| value);
    let size = match entry("size") {
        Some(Reading::Vector(size)) if size.len() == 2 => Vec2::new(size[0], size[1]),
        _ => return Err(layouts::NO_DESIGN.into()),
    };
    if !size.is_finite() || size.min_element() <= 0.0 {
        return Err("The screen a layout is made for is bigger than 0 both ways".into());
    }
    let fit = match entry("fit") {
        None => UiFit::Contain,
        Some(Reading::Word(fit) | Reading::Text(fit)) if fit == "contain" => UiFit::Contain,
        Some(Reading::Word(fit) | Reading::Text(fit)) if fit == "stretch" => UiFit::Stretch,
        Some(_) => return Err("'fit' is contain or stretch".into()),
    };
    Ok(Design { size, fit })
}

/// `line:column`, both 1-based.
fn place(source: &str, byte: usize) -> String {
    let (line, column) = line_and_column(source, byte);
    format!("{line}:{column}")
}

fn line_and_column(source: &str, byte: usize) -> (usize, usize) {
    let before = &source[..byte.min(source.len())];
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (before.matches('\n').count() + 1, column)
}

struct Eval<'a> {
    doc: &'a LayoutDocument,
    scope: &'a dyn LayoutScope,
    /// The names of the `for`s around it, the nearest last.
    locals: Vec<(String, Reading)>,
    problems: &'a mut Vec<String>,
    parts: usize,
    files: usize,
    /// Where this layout is, seen from the first one, with its `/`.
    folder: &'a str,
}

/// What the body of a part comes to, before the part is made.
#[derive(Default)]
struct Body {
    properties: Vec<(String, Value)>,
    unknown: Vec<String>,
    children: Vec<TreePart>,
}

impl Body {
    /// What is written later counts.
    fn set(&mut self, name: &str, value: Option<Value>) {
        self.properties.retain(|(key, _)| key != name);
        self.unknown.retain(|key| key != name);
        match value {
            Some(value) => self.properties.push((name.to_owned(), value)),
            None => self.unknown.push(name.to_owned()),
        }
    }
}

impl<'a> Eval<'a> {
    fn text(&self, id: NodeId) -> &'a str {
        self.doc.ast.nodes[id].span.text(self.doc.ast.source()).unwrap_or_default()
    }

    fn span(&self, id: NodeId) -> Span {
        self.doc.ast.nodes[id].span
    }

    fn name(&self, id: NodeId) -> &'a str {
        let name = self.doc.ast.nodes[id].name;
        name.and_then(|name| name.text(self.doc.ast.source())).unwrap_or_default()
    }

    /// The name in front of the `:`, with its dots.
    fn entry_name(&self, id: NodeId) -> String {
        let children = &self.doc.ast.nodes[id].children;
        match children.first() {
            Some(&path) if self.doc.ast.nodes[path].kind == N::Path => self.text(path).to_owned(),
            _ => hidl_syntax::spoken(self.name(id)).into_owned(),
        }
    }

    fn part(&mut self, id: NodeId, key: String, depth: usize) -> Out<TreePart> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        self.parts += 1;
        if depth > MAX_DEPTH || self.parts > MAX_PARTS {
            return wrong(node.span, "The layout has too many parts");
        }
        let (Some(&callee), Some(&body)) = (node.children.first(), node.children.last()) else {
            return wrong(node.span, "Expected a part, such as 'label { }'");
        };
        let kind = self.text(callee);
        let known = layouts::find(kind).or_else(|error| wrong(self.span(callee), error))?;
        let mut made = Body::default();
        for &style in &node.children[1..node.children.len() - 1] {
            self.style(style, known, &mut made, depth)?;
        }
        self.body(body, "", known, &mut made, depth)?;
        let at = line_and_column(doc.ast.source(), node.span.start);
        let name = node.name.and_then(|name| name.text(doc.ast.source())).map(str::to_owned);
        if kind == "include" {
            return self.include(id, key, name, made);
        }
        let (properties, unknown, children) = (made.properties, made.unknown, made.children);
        Ok(TreePart { key, kind: kind.to_owned(), name, properties, unknown, children, at })
    }

    /// The part another layout is, with what is written here on top of its own.
    fn include(&mut self, id: NodeId, key: String, name: Option<String>, made: Body) -> Out<TreePart> {
        let at = self.span(id);
        let Some((_, Value::String(file))) = made.properties.iter().find(|(key, _)| key == "file") else {
            return wrong(at, "'include' needs its 'file'");
        };
        if self.files >= 16 {
            return wrong(at, format!("'{file}' includes itself"));
        }
        let file = format!("{}{file}", self.folder);
        let folder = file.rfind('/').map_or("", |end| &file[..=end]);
        let document = self.scope.file(&file).or_else(|error| wrong(at, format!("'{file}': {error}")))?;
        let part = document.root_part(self.scope, key, self.problems, self.files + 1, folder);
        let mut part = part.or_else(|error| wrong(at, format!("{file}:{error}")))?;
        for (key, value) in made.properties.into_iter().filter(|(key, _)| key != "file") {
            part.properties.retain(|(own, _)| *own != key);
            part.properties.push((key, value));
        }
        part.written_at(line_and_column(self.doc.ast.source(), at.start));
        part.children.extend(made.children);
        part.name = name.or(part.name);
        Ok(part)
    }

    fn style(&mut self, id: NodeId, kind: &'static Part, made: &mut Body, depth: usize) -> Out<()> {
        let name = self.text(id);
        let Some(&body) = self.doc.styles.get(name) else {
            return wrong(self.span(id), format!("There is no style '{name}'"));
        };
        if depth > MAX_DEPTH {
            return wrong(self.span(id), format!("The style '{name}' contains itself"));
        }
        self.body(body, "", kind, made, depth + 1)
    }

    /// `key` tells the parts of one round of a `for` from those of the next.
    fn body(&mut self, body: NodeId, key: &str, kind: &'static Part, made: &mut Body, depth: usize) -> Out<()> {
        let doc = self.doc;
        for (index, &id) in doc.ast.nodes[body].children.iter().enumerate() {
            self.entry(id, format!("{key}{index}"), kind, made, depth)?;
        }
        Ok(())
    }

    fn entry(&mut self, id: NodeId, key: String, kind: &'static Part, made: &mut Body, depth: usize) -> Out<()> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        match node.kind {
            N::Annotation => {}
            N::Property | N::Computed => {
                let name = self.entry_name(id);
                let Some(&value) = node.children.last() else { return Ok(()) };
                self.property(kind, &name, node.span, value, made)?;
            }
            N::Flag => {
                let name = self.name(id);
                match self.knows(kind, name, node.span)?.ty {
                    "bool" => made.set(name, Some(Value::Bool(true))),
                    _ => return wrong(node.span, format!("'{name}' needs a value, as in '{name}: ...'")),
                }
            }
            N::Construction => {
                let part = self.part(id, key, depth + 1)?;
                made.children.push(part);
            }
            N::Spread => {
                if let Some(&style) = node.children.first() {
                    self.style(style, kind, made, depth)?;
                }
            }
            N::When => {
                let (Some(&condition), Some(&body)) = (node.children.first(), node.children.last()) else {
                    return Ok(());
                };
                if self.holds(condition)? == Some(true) {
                    self.body(body, &format!("{key}."), kind, made, depth + 1)?;
                }
            }
            N::If => {
                let Some(&condition) = node.children.first() else { return Ok(()) };
                let branch = match self.holds(condition)? {
                    Some(true) => node.children.get(1),
                    Some(false) => node.children.get(2),
                    None => None,
                };
                if let Some(&branch) = branch {
                    let which = if node.children.get(1) == Some(&branch) { "then" } else { "else" };
                    self.entry(branch, format!("{key}.{which}"), kind, made, depth)?;
                }
            }
            N::Body => self.body(id, &format!("{key}."), kind, made, depth)?,
            N::For => self.repeat(id, &key, kind, made, depth)?,
            N::Handler => {
                return wrong(node.span, layouts::NO_HANDLER);
            }
            N::Binding => return wrong(node.span, layouts::NO_BINDING),
            _ => match kind.primary() {
                Some(property) => self.property(kind, property.name, node.span, id, made)?,
                None => {
                    let message = format!("Write the name of the property of '{}' in front", kind.name);
                    return wrong(node.span, message);
                }
            },
        }
        Ok(())
    }

    fn repeat(&mut self, id: NodeId, key: &str, kind: &'static Part, made: &mut Body, depth: usize) -> Out<()> {
        let children = &self.doc.ast.nodes[id].children;
        let [pattern, .., over, what] = children[..] else { return Ok(()) };
        let items = match self.eval(over, None) {
            Ok(Reading::List(items)) => items,
            Ok(Reading::Null) => vec![],
            Ok(_) => return wrong(self.span(over), format!("'{}' is no list", self.text(over))),
            Err(stop) => return self.note(stop).map(|()| ()),
        };
        let mut names = self.doc.ast.tokens_in(self.span(pattern)).iter().filter(|token| token.kind == K::Word);
        let mut name = || names.next().and_then(|token| token.span.text(self.doc.ast.source())).unwrap_or_default();
        let (item_name, index_name) = (name().to_owned(), name().to_owned());
        for (index, item) in items.into_iter().enumerate() {
            let held = self.locals.len();
            self.locals.push((item_name.clone(), item));
            if !index_name.is_empty() {
                self.locals.push((index_name.clone(), Reading::Int(index as i64)));
            }
            let entry = self.entry(what, format!("{key}[{index}]"), kind, made, depth);
            self.locals.truncate(held);
            entry?;
        }
        Ok(())
    }

    /// Lets go of what the game doesn't have, after noting it.
    fn note(&mut self, stop: Stop) -> Out<()> {
        if let Stop::Wrong(..) = stop {
            return Err(stop);
        }
        if !self.scope.stands_in() {
            let problem = self.doc.say(&stop);
            if !self.problems.contains(&problem) {
                self.problems.push(problem);
            }
        }
        Ok(())
    }

    /// Whether a condition is true, `None` if nobody knows.
    fn holds(&mut self, id: NodeId) -> Out<Option<bool>> {
        match self.eval(id, None) {
            Ok(Reading::Bool(holds)) => Ok(Some(holds)),
            Ok(_) => wrong(self.span(id), format!("'{}' is neither true nor false", self.text(id))),
            Err(stop) => self.note(stop).map(|()| None),
        }
    }

    fn knows(&self, kind: &'static Part, name: &str, at: Span) -> Out<&'static Property> {
        kind.named(name).or_else(|error| wrong(at, error))
    }

    fn property(&mut self, kind: &'static Part, name: &str, at: Span, value: NodeId, made: &mut Body) -> Out<()> {
        let property = self.knows(kind, name, at)?;
        if self.doc.ast.nodes[value].kind == N::Construction {
            return wrong(at, format!("'{name}' takes a value and no part"));
        }
        let read = self.eval(value, Some(property)).and_then(|read| self.written(read, property, value));
        match read {
            Ok(value) => made.set(name, Some(value)),
            Err(stop) => {
                self.note(stop)?;
                // Without a game a text shows what will be there.
                let stands_in = self.scope.stands_in() && property.ty == "text" && property.words.is_empty();
                made.set(name, stands_in.then(|| Value::String(self.stand_in(value))));
            }
        }
        Ok(())
    }

    /// What a value of the game is shown as where there is no game.
    fn stand_in(&self, value: NodeId) -> String {
        let text = self.text(value);
        let last = text.rsplit(|c: char| !c.is_alphanumeric() && c != '_').find(|word| !word.is_empty());
        format!("{{{}}}", last.unwrap_or(text))
    }

    /// A value as the widgets take it, checked against what the property is.
    fn written(&self, value: Reading, property: &Property, id: NodeId) -> Out<Value> {
        let (at, name) = (self.span(id), property.name);
        if property.ty == "color" {
            return match &value {
                Reading::Int(hex @ 0..=0xff_ffff) => Ok(color(*hex as u32, false)),
                Reading::Vector(lanes) if lanes.len() >= 3 && self.doc.ast.nodes[id].kind != N::Tuple => {
                    Ok(Value::Vector(lanes.clone()))
                }
                _ => wrong(at, property.no_color()),
            };
        }
        if !property.words.is_empty() {
            return match &value {
                Reading::Text(text) if property.words.contains(&text.as_str()) => {
                    wrong(at, format!("Write {text} without the quotes"))
                }
                Reading::Word(word) => {
                    property.takes(word).or_else(|error| wrong(at, error))?;
                    Ok(Value::String(word.clone()))
                }
                _ => wrong(at, format!("'{name}' is one of {}", property.words.join(", "))),
            };
        }
        if let (Reading::Word(word), false) = (&value, property.ty == "text") {
            return wrong(at, format!("Nothing here is called '{word}'"));
        }
        if property.ty == "text" {
            return match format(&value) {
                Some(text) => Ok(Value::String(text)),
                None => wrong(at, format!("'{}' is no text", self.text(id))),
            };
        }
        self.plain(value, at)
    }

    fn plain(&self, value: Reading, at: Span) -> Out<Value> {
        Ok(match value {
            Reading::Null => Value::Null,
            Reading::Bool(value) => Value::Bool(value),
            Reading::Int(value) => Value::Number(value as f64),
            Reading::F32(value) => Value::Number(f64::from(value)),
            Reading::F64(value) => Value::Number(value),
            Reading::Text(text) | Reading::Word(text) => Value::String(text),
            Reading::Vector(lanes) => Value::Vector(lanes),
            Reading::List(items) => {
                Value::Array(items.into_iter().map(|item| self.plain(item, at)).collect::<Out<_>>()?)
            }
            Reading::Object(entries) => Value::Object(
                entries.into_iter().map(|(name, item)| Ok((name, self.plain(item, at)?))).collect::<Out<_>>()?,
            ),
            Reading::Handle(_) => return wrong(at, "That is an entity, name one of its values"),
        })
    }

    /// `of` is what the entries are properties of, which decides what a plain name in them means.
    fn entries(&mut self, body: NodeId, of: Option<&'static Part>) -> Out<Vec<(String, Reading)>> {
        let doc = self.doc;
        let mut entries = vec![];
        for &id in &doc.ast.nodes[body].children {
            let node = &doc.ast.nodes[id];
            match (node.kind, node.children.last()) {
                (N::Property, Some(&value)) => {
                    let name = self.entry_name(id);
                    let value = self.eval(value, of.and_then(|part| part.property(&name)))?;
                    entries.push((name, value));
                }
                (N::Flag, _) => entries.push((self.name(id).to_owned(), Reading::Bool(true))),
                _ => return wrong(node.span, "Expected 'name: value'"),
            }
        }
        Ok(entries)
    }

    /// `property` is the one the value is for, which decides what a plain name and a hex number mean.
    fn eval(&mut self, id: NodeId, property: Option<&Property>) -> Out<Reading> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        let path = matches!(node.kind, N::Member | N::Name | N::Call | N::Index).then(|| self.text(id));
        if let Some(known) = path.and_then(|path| self.scope.known(path)) {
            return Ok(known);
        }
        let read = self.work_out(id, property)?;
        if let Some(path) = path.filter(|path| path.starts_with("scene.") || path.starts_with("world.")) {
            self.scope.read(path, &read);
        }
        Ok(read)
    }

    fn work_out(&mut self, id: NodeId, property: Option<&Property>) -> Out<Reading> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        let at = node.span;
        let children = &node.children;
        let operator = node.operator.and_then(|op| op.text(doc.ast.source())).unwrap_or_default();
        match node.kind {
            N::Literal => self.literal(id, property),
            N::Interpolation => self.template(id),
            N::Location => Ok(Reading::Text(format!("@{}", self.text(id).trim_start_matches('$')))),
            N::Group => self.eval(children[0], property),
            N::Name => {
                let name = self.text(id);
                if let Some((_, value)) = self.locals.iter().rev().find(|(local, _)| local == name) {
                    return Ok(value.clone());
                }
                if let Some(value) = self.scope.root(name) {
                    return Ok(value);
                }
                if matches!(name, "scene" | "world") {
                    return away(at, format!("There is no '{name}' here"));
                }
                match property {
                    Some(_) => Ok(Reading::Word(name.to_owned())),
                    None => wrong(at, format!("Nothing here is called '{name}'")),
                }
            }
            N::Member => {
                let name = self.name(id);
                let of = self.eval(children[0], None)?;
                self.member(&of, name, id)
            }
            N::Index => match (self.eval(children[0], None)?, self.eval(children[1], None)?) {
                (Reading::List(items), Reading::Int(index)) => {
                    let item = usize::try_from(index).ok().and_then(|index| items.get(index));
                    item.cloned().map_or_else(|| away(at, format!("There is no item {index}")), Ok)
                }
                (Reading::Object(entries), Reading::Text(name)) => {
                    let entry = entries.into_iter().find(|(key, _)| *key == name);
                    entry.map_or_else(|| away(at, format!("There is no '{name}'")), |(_, value)| Ok(value))
                }
                _ => wrong(at, format!("'{}' is no list", self.text(children[0]))),
            },
            N::Unary => match (operator, self.eval(children[0], None)?) {
                ("!", Reading::Bool(value)) => Ok(Reading::Bool(!value)),
                ("-", Reading::Int(value)) => Ok(Reading::Int(value.wrapping_neg())),
                ("-", Reading::F32(value)) => Ok(Reading::F32(-value)),
                ("-", Reading::F64(value)) => Ok(Reading::F64(-value)),
                ("-", Reading::Vector(lanes)) => Ok(Reading::Vector(lanes.iter().map(|lane| -lane).collect())),
                _ => wrong(at, format!("'{operator}' doesn't go with '{}'", self.text(children[0]))),
            },
            N::Conditional | N::If => match self.eval(children[0], None)? {
                Reading::Bool(true) => self.arm(children[1], property),
                Reading::Bool(false) if children.len() > 2 => self.arm(children[2], property),
                Reading::Bool(false) => wrong(at, "An 'if' for a value needs its 'else'"),
                _ => wrong(at, format!("'{}' is neither true nor false", self.text(children[0]))),
            },
            N::CompareChain => {
                let operators: Vec<_> = doc.ast.operators(id).collect();
                let mut left = self.eval(children[0], None)?;
                for (index, operator) in operators.iter().enumerate() {
                    let right = self.eval(children[index + 1], None)?;
                    let operator = operator.text(doc.ast.source()).unwrap_or_default();
                    if self.binary(operator, &left, &right, at)? != Reading::Bool(true) {
                        return Ok(Reading::Bool(false));
                    }
                    left = right;
                }
                Ok(Reading::Bool(true))
            }
            N::Binary => {
                if operator == "??" {
                    return match self.eval(children[0], None) {
                        Ok(Reading::Null) | Err(Stop::Away(..)) => self.eval(children[1], property),
                        other => other,
                    };
                }
                let left = self.side(children[0], operator)?;
                match (operator, &left) {
                    ("&&", Reading::Bool(false)) | ("||", Reading::Bool(true)) => Ok(left),
                    ("&&" | "||", Reading::Bool(_)) => match self.eval(children[1], None)? {
                        right @ Reading::Bool(_) => Ok(right),
                        _ => wrong(at, format!("'{}' is neither true nor false", self.text(children[1]))),
                    },
                    _ => {
                        let right = self.side(children[1], operator)?;
                        self.binary(operator, &left, &right, at)
                    }
                }
            }
            N::Tuple => {
                let mut lanes = vec![];
                for &child in children {
                    match number(&self.eval(child, None)?) {
                        Some(lane) => lanes.push(lane as f32),
                        None => return wrong(self.span(child), format!("'{}' is no number", self.text(child))),
                    }
                }
                Ok(Reading::Vector(lanes))
            }
            N::List => Ok(Reading::List(children.iter().map(|&child| self.eval(child, property)).collect::<Out<_>>()?)),
            N::Object => Ok(Reading::Object(self.entries(*children.last().unwrap_or(&id), None)?)),
            N::Call => self.call(id),
            _ => wrong(at, format!("A layout can't work out '{}'", self.text(id))),
        }
    }

    /// One side of an operator. In `scene.Hero.mind.mood == angry` a plain name is the case of an enum.
    fn side(&mut self, id: NodeId, operator: &str) -> Out<Reading> {
        let name = self.text(id);
        let is_case = matches!(operator, "==" | "!=")
            && self.doc.ast.nodes[id].kind == N::Name
            && !matches!(name, "scene" | "world")
            && !self.locals.iter().any(|(local, _)| local == name)
            && self.scope.known(name).is_none()
            && self.scope.root(name).is_none();
        if is_case { Ok(Reading::Word(name.to_owned())) } else { self.eval(id, None) }
    }

    /// The value of a branch, `{ 0xff0000 }` of an `if` or what stands behind the `?`.
    fn arm(&mut self, id: NodeId, property: Option<&Property>) -> Out<Reading> {
        let node = &self.doc.ast.nodes[id];
        match (node.kind, &node.children[..]) {
            (N::Block | N::Tail | N::Statement, &[only]) => self.arm(only, property),
            (N::Block, _) => wrong(node.span, "A layout can't run code, give one value"),
            _ => self.eval(id, property),
        }
    }

    fn member(&mut self, of: &Reading, name: &str, id: NodeId) -> Out<Reading> {
        let at = self.span(id);
        let lane = |lanes: &[f32]| "xyzw".find(name).filter(|_| name.len() == 1).and_then(|i| lanes.get(i).copied());
        match of {
            Reading::Handle(handle) => self.scope.member(*handle, name).or_else(|error| away(at, error)),
            Reading::List(items) if name == "length" => Ok(Reading::Int(items.len() as i64)),
            Reading::Text(text) if name == "length" => Ok(Reading::Int(text.chars().count() as i64)),
            Reading::Object(entries) => match entries.iter().find(|(key, _)| key == name) {
                Some((_, value)) => Ok(value.clone()),
                None => away(at, format!("There is no '{name}'")),
            },
            Reading::Vector(lanes) if lane(lanes).is_some() => Ok(Reading::F32(lane(lanes).unwrap_or_default())),
            Reading::Null => away(at, format!("There is no '{name}', what it is asked of is null")),
            _ => wrong(at, format!("'{name}' is not a member of that")),
        }
    }

    fn call(&mut self, id: NodeId) -> Out<Reading> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        let callee = self.text(node.children[0]);
        let mut arguments = vec![];
        for &argument in &node.children[1..] {
            let inner = &doc.ast.nodes[argument];
            arguments.push(if inner.kind == N::Argument {
                *inner.children.last().unwrap_or(&argument)
            } else {
                argument
            });
        }
        if callee == "world.query" {
            let [tag] = arguments[..] else { return wrong(node.span, "'world.query' takes one tag") };
            let tag = self.text(tag).trim_start_matches("tags.");
            return self.scope.query(tag).map_or_else(|| away(node.span, "There is no 'world' here"), Ok);
        }
        let mut read = vec![];
        for &argument in &arguments {
            read.push(self.eval(argument, None)?);
        }
        let numbers: Option<Vec<f64>> = read.iter().map(number).collect();
        let Some(numbers) = numbers else {
            return wrong(node.span, format!("'{callee}' takes numbers"));
        };
        let ints = read.iter().all(|value| matches!(value, Reading::Int(_)));
        let narrow = read.iter().any(|value| matches!(value, Reading::F32(_)));
        // As the functions of a script, whole numbers stay whole.
        let result = |value: f64, whole: bool| {
            if ints && whole {
                Reading::Int(value as i64)
            } else if narrow {
                Reading::F32(value as f32)
            } else {
                Reading::F64(value)
            }
        };
        Ok(match (callee.trim_start_matches("math."), &numbers[..]) {
            ("abs", &[x]) => result(x.abs(), true),
            ("floor", &[x]) => result(x.floor(), true),
            ("ceil", &[x]) => result(x.ceil(), true),
            ("round", &[x]) => result(x.round(), true),
            ("trunc", &[x]) => result(x.trunc(), true),
            ("sign", &[x]) => result(if x == 0.0 { 0.0 } else { x.signum() }, true),
            ("sqrt", &[x]) => result(x.sqrt(), false),
            ("min", &[a, b]) => result(a.min(b), true),
            ("max", &[a, b]) => result(a.max(b), true),
            ("clamp", &[x, low, high]) => result(x.clamp(low.min(high), low.max(high)), true),
            ("lerp", &[a, b, t]) => result(a + (b - a) * t, false),
            (name, _) if layouts::FUNCTIONS.contains(&name) => {
                return wrong(node.span, format!("'{name}' takes another number of values"));
            }
            (name, _) => return wrong(node.span, layouts::no_function(name)),
        })
    }

    fn binary(&self, operator: &str, left: &Reading, right: &Reading, at: Span) -> Out<Reading> {
        use Reading::{Bool, F32, F64, Int, Text, Vector};
        let misfit = || format!("'{operator}' doesn't go with these values");
        if let ("==" | "!=", false) = (operator, number(left).is_some() && number(right).is_some()) {
            // `state == attack` compares with the name of a case.
            let same = match (left, right) {
                (Reading::Word(a) | Text(a), Reading::Word(b) | Text(b)) => a == b,
                _ => left == right,
            };
            return Ok(Bool(same == (operator == "==")));
        }
        let order = match (left, right) {
            (Int(a), Int(b)) => Some(a.cmp(b)),
            (Text(a), Text(b)) => Some(a.cmp(b)),
            _ => number(left).zip(number(right)).and_then(|(a, b)| a.partial_cmp(&b)),
        };
        if matches!(operator, "==" | "!=" | "<" | "<=" | ">" | ">=") {
            let Some(order) = order else {
                return if number(left).is_some() && number(right).is_some() {
                    Ok(Bool(operator == "!="))
                } else {
                    wrong(at, misfit())
                };
            };
            return Ok(Bool(match operator {
                "==" => order.is_eq(),
                "!=" => order.is_ne(),
                "<" => order.is_lt(),
                "<=" => order.is_le(),
                ">" => order.is_gt(),
                _ => order.is_ge(),
            }));
        }
        let calculate = |a: f64, b: f64| match operator {
            "+" => Some(a + b),
            "-" => Some(a - b),
            "*" => Some(a * b),
            "/" => Some(a / b),
            "%" => Some(a % b),
            _ => None,
        };
        let result = match (left, right) {
            (Text(a), Text(b)) if operator == "+" => Some(Text(format!("{a}{b}"))),
            (Int(_), Int(0)) if matches!(operator, "/" | "%") => return away(at, "Divided by zero"),
            (Int(a), Int(b)) => match operator {
                "+" => Some(Int(a.wrapping_add(*b))),
                "-" => Some(Int(a.wrapping_sub(*b))),
                "*" => Some(Int(a.wrapping_mul(*b))),
                "/" => Some(Int(a.wrapping_div(*b))),
                "%" => Some(Int(a.wrapping_rem(*b))),
                _ => None,
            },
            (Vector(a), Vector(b)) if a.len() == b.len() => {
                let lanes =
                    a.iter().zip(b).map(|(a, b)| calculate(f64::from(*a), f64::from(*b)).map(|lane| lane as f32));
                lanes.collect::<Option<Vec<_>>>().map(Vector)
            }
            (Vector(a), b) if matches!(operator, "*" | "/") => number(b).and_then(|b| {
                let lanes = a.iter().map(|a| calculate(f64::from(*a), b).map(|lane| lane as f32));
                lanes.collect::<Option<Vec<_>>>().map(Vector)
            }),
            (F32(a), b) | (b, F32(a)) if number(b).is_some() => {
                // In 32 bit, as the language does it, so that a number reads the same as in a script.
                let (a, b) = match left {
                    F32(_) => (*a, number(b).unwrap_or_default() as f32),
                    _ => (number(b).unwrap_or_default() as f32, *a),
                };
                match operator {
                    "+" => Some(F32(a + b)),
                    "-" => Some(F32(a - b)),
                    "*" => Some(F32(a * b)),
                    "/" => Some(F32(a / b)),
                    "%" => Some(F32(a % b)),
                    _ => None,
                }
            }
            _ => number(left).zip(number(right)).and_then(|(a, b)| calculate(a, b)).map(F64),
        };
        result.map_or_else(|| wrong(at, misfit()), Ok)
    }

    fn template(&mut self, id: NodeId) -> Out<Reading> {
        let doc = self.doc;
        let node = &doc.ast.nodes[id];
        let mut out = String::new();
        let mut holes = node.children.iter();
        let mut skip = 0;
        for token in doc.ast.tokens_in(node.span) {
            if token.span.start < skip {
                continue;
            }
            match token.kind {
                K::Text => {
                    let raw = token.span.text(doc.ast.source()).unwrap_or_default();
                    let raw = raw.replace("{{", "{").replace("}}", "}");
                    match hidl_syntax::unquote(&format!("\"{raw}\"")) {
                        Some(text) => out.push_str(&text),
                        None => return wrong(token.span, "That is no text"),
                    }
                }
                K::HoleStart => {
                    let Some(&hole) = holes.next() else { return wrong(token.span, "Expected a value") };
                    let node = &doc.ast.nodes[hole];
                    skip = node.span.end;
                    let value = node.children[0];
                    match self.eval(value, None) {
                        Ok(read) => match format(&read) {
                            Some(text) => out.push_str(&text),
                            None => return wrong(node.span, format!("'{}' is no text", self.text(value))),
                        },
                        Err(Stop::Away(..)) if self.scope.stands_in() => {
                            out.push_str(&self.stand_in(value));
                        }
                        Err(stop) => return Err(stop),
                    }
                }
                _ => {}
            }
        }
        Ok(Reading::Text(out))
    }

    fn literal(&self, id: NodeId, property: Option<&Property>) -> Out<Reading> {
        let (at, text) = (self.span(id), self.text(id));
        let kind = self.doc.ast.tokens_in(at).iter().find(|token| !token.kind.is_trivia()).map(|token| token.kind);
        let digits = text.replace('_', "");
        let bad = || format!("A layout has no use for '{text}'");
        let read = match kind {
            Some(K::Word) => match text {
                "true" => Some(Reading::Bool(true)),
                "false" => Some(Reading::Bool(false)),
                "null" => Some(Reading::Null),
                _ => None,
            },
            Some(K::String) => hidl_syntax::unquote(text).map(Reading::Text),
            Some(K::Decimal) => digits.parse().ok().map(Reading::Int),
            Some(K::Real) => digits.parse().ok().map(Reading::F64),
            Some(K::Hex) => {
                let hex = digits[2..].to_owned();
                match (property.is_some_and(|property| property.ty == "color"), hex.len()) {
                    (true, 8) => u32::from_str_radix(&hex, 16).ok().map(|hex| match color(hex, true) {
                        Value::Vector(lanes) => Reading::Vector(lanes),
                        _ => Reading::Null,
                    }),
                    (true, len) if len != 6 => return wrong(at, "A colour has six digits, or eight to see through it"),
                    _ => i64::from_str_radix(&hex, 16).ok().map(Reading::Int),
                }
            }
            Some(K::Measure) => digits.strip_suffix("px").and_then(|n| n.parse().ok()).map(Reading::F64),
            Some(K::Size) => text
                .split_once(['x', 'X'])
                .and_then(|(width, height)| Some(Reading::Vector(vec![width.parse().ok()?, height.parse().ok()?]))),
            _ => None,
        };
        read.map_or_else(|| wrong(at, bad()), Ok)
    }
}

fn number(value: &Reading) -> Option<f64> {
    match value {
        Reading::Int(value) => Some(*value as f64),
        Reading::F32(value) => Some(f64::from(*value)),
        Reading::F64(value) => Some(*value),
        _ => None,
    }
}

/// A value in a text, as `$"{value}"` of a script writes it.
fn format(value: &Reading) -> Option<String> {
    let float = |value: f64, text: String| match value {
        f64::INFINITY => "Infinity".to_owned(),
        f64::NEG_INFINITY => "-Infinity".to_owned(),
        _ => text,
    };
    Some(match value {
        Reading::Null => "null".to_owned(),
        Reading::Bool(value) => value.to_string(),
        Reading::Int(value) => value.to_string(),
        Reading::F32(value) => float(f64::from(*value), value.to_string()),
        Reading::F64(value) => float(*value, value.to_string()),
        // The name of a case.
        Reading::Text(text) | Reading::Word(text) => text.clone(),
        _ => return None,
    })
}

fn color(hex: u32, alpha: bool) -> Value {
    let hex = if alpha { hex } else { hex << 8 | 0xff };
    Value::Vector(hex.to_be_bytes().iter().map(|byte| f32::from(*byte) / 255.0).collect())
}
