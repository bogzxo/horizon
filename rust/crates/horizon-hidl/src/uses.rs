//! What the scripts and layouts of a project name in its scenes: `scene.Hero`, `world.query(tags.lamp)` and
//! `world.all(SpawnPoint)`.
//!
//! A large scene is loaded in cells around the camera, and what a script can ask for has to be there wherever the camera is.
//! So this rather says yes once too often. It goes by the words of a file and not by their meaning: a `scene` that is handed on
//! stands for all entities, and a tag that is worked out for all tags.

use std::collections::{HashMap, HashSet};

use hidl_syntax::{ParseOptions, Token, TokenKind};

/// A line of a script or a layout, the first one being 1.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    pub file: String,
    pub line: u32,
}

/// Names that are asked for, or all there are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Asked {
    names: HashMap<String, Spot>,
    all: Option<Spot>,
}

impl Asked {
    fn name(&mut self, name: &str, spot: impl FnOnce() -> Spot) {
        if !self.names.contains_key(name) {
            self.names.insert(name.to_owned(), spot());
        }
    }

    fn find(&self, name: &str) -> Option<&Spot> {
        self.names.get(name).or(self.all.as_ref())
    }
}

/// What the files of a project name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptUses {
    entities: Asked,
    tags: Asked,
    kinds: Asked,
    /// The components and behaviours that the scripts declare.
    declared: HashSet<String>,
}

impl ScriptUses {
    /// Reads the files, each with its path in the project and its text. Scripts and layouts both name entities. A file with
    /// mistakes in it is read as far as it goes.
    pub fn of<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut uses = Self::default();
        for (path, text) in files {
            // Most files name nothing, and data such as a scene can be long.
            if ["scene", "world", "component", "behaviour"].iter().any(|word| text.contains(word)) {
                File::new(path, text).read(&mut uses);
            }
        }
        uses
    }

    /// The same for scripts and the layouts that a scene shows. `shown` are the paths of its layouts, as the scene has them.
    /// Those that a script puts in their place and those that a layout includes are found by their names. `read` gives the text
    /// of a file.
    pub fn with_layouts<'a>(
        scripts: impl IntoIterator<Item = (&'a str, &'a str)>,
        shown: impl IntoIterator<Item = String>,
        read: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let scripts: Vec<_> = scripts.into_iter().collect();
        let mut wanted: Vec<String> = shown.into_iter().collect();
        wanted.extend(scripts.iter().flat_map(|(_, text)| layouts_in(text)));
        let (mut layouts, mut seen) = (Vec::new(), HashSet::new());
        while let Some(path) = wanted.pop() {
            if !seen.insert(path.clone()) {
                continue;
            }
            let Some(text) = read(&path) else { continue };
            // An include goes by the folder of the layout that the scene names.
            let folder = path.rfind('/').map_or("", |end| &path[..=end]);
            wanted.extend(layouts_in(&text).map(|file| format!("{folder}{file}")));
            layouts.push((path, text));
        }
        // In the same order in every run, since the first one that names something is told.
        layouts.sort_unstable();
        Self::of(scripts.into_iter().chain(layouts.iter().map(|(path, text)| (&**path, &**text))))
    }

    /// Where `scene.Name` stands for an entity at the top of the scene.
    pub fn entity(&self, name: &str) -> Option<&Spot> {
        self.entities.find(name)
    }

    /// Where `world.query` asks for this tag.
    pub fn tag(&self, tag: &str) -> Option<&Spot> {
        self.tags.find(tag)
    }

    /// Where `world.all` asks for this component.
    pub fn kind(&self, component: &str) -> Option<&Spot> {
        self.kinds.find(last_part(component))
    }

    /// Whether a script declares this component or behaviour.
    pub fn is_script(&self, component: &str) -> bool {
        self.declared.contains(last_part(component))
    }
}

/// The layouts whose files a text names in quotes.
fn layouts_in(text: &str) -> impl Iterator<Item = String> {
    let ends = text.match_indices(".layout.hor\"").map(|(at, end)| (at, at + end.len() - 1));
    ends.filter_map(|(at, end)| Some(text[text[..at].rfind('"')? + 1..end].to_owned()))
}

/// The name of a type without its namespace.
fn last_part(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

struct File<'a> {
    path: &'a str,
    text: &'a str,
    /// Without spaces and comments.
    tokens: Vec<Token>,
    /// Where each line begins.
    lines: Vec<usize>,
}

impl<'a> File<'a> {
    fn new(path: &'a str, text: &'a str) -> Self {
        let lines = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        Self { path, text, tokens: hidl_syntax::parse(text, ParseOptions::default()).ast.tokens.clone(), lines }
    }

    fn word(&self, at: usize) -> &'a str {
        self.tokens.get(at).and_then(|token| token.span.text(self.text)).unwrap_or_default()
    }

    fn is_word(&self, at: usize) -> bool {
        self.tokens.get(at).is_some_and(|token| token.kind == TokenKind::Word)
    }

    /// What stands before a token, nothing before the first one.
    fn before(&self, at: usize) -> &'a str {
        at.checked_sub(1).map_or("", |at| self.word(at))
    }

    fn spot(&self, at: usize) -> Spot {
        let start = self.tokens[at].span.start;
        Spot { file: self.path.to_owned(), line: self.lines.partition_point(|line| *line <= start) as u32 }
    }

    /// Whether the file has a variable or a parameter of this name, which then isn't the engine's.
    fn declares(&self, name: &str) -> bool {
        (0..self.tokens.len()).any(|at| self.word(at) == name && (matches!(self.before(at), "let" | "var" | "const" | "for") || self.is_parameter(at)))
    }

    /// Whether the word is a parameter of a function, and not the name in front of an argument.
    fn is_parameter(&self, at: usize) -> bool {
        if !matches!(self.before(at), "(" | ",") {
            return false;
        }
        let mut depth = 0;
        let open = (0..at).rev().find(|at| {
            depth += match self.word(*at) {
                ")" | "]" | "}" => 1,
                "(" | "[" | "{" => -1,
                _ => 0,
            };
            depth < 0
        });
        let Some(open) = open.filter(|open| self.word(*open) == "(") else { return false };
        let is_function = matches!(self.before(open), "func" | "on") || open >= 2 && matches!(self.word(open - 2), "func" | "on");
        let mut depth = 0;
        let close = (open..self.tokens.len()).find(|at| {
            depth += match self.word(*at) {
                "(" => 1,
                ")" => -1,
                _ => 0,
            };
            depth == 0
        });
        is_function || close.is_some_and(|close| self.word(close + 1) == "=>")
    }

    fn read(&self, uses: &mut ScriptUses) {
        let own_scene = self.declares("scene");
        let own_world = self.declares("world");
        for at in (0..self.tokens.len()).filter(|at| self.is_word(*at)) {
            let member = matches!(self.before(at), "." | "?.");
            match self.word(at) {
                "component" | "behaviour" if self.is_word(at + 1) && !member => {
                    uses.declared.insert(self.word(at + 1).to_owned());
                }
                "scene" if !member => self.scene(at, own_scene, &mut uses.entities),
                "world" if !member => self.world(at, own_world, uses),
                _ => {}
            }
        }
    }

    fn scene(&self, at: usize, is_own: bool, entities: &mut Asked) {
        match self.word(at + 1) {
            "." | "?." if self.is_word(at + 2) => entities.name(self.word(at + 2), || self.spot(at)),
            "[" if self.text_at(at + 2).is_some() && self.word(at + 3) == "]" => {
                entities.name(&self.text_at(at + 2).unwrap_or_default(), || self.spot(at));
            }
            _ if is_own || self.is_named(at) => {}
            _ => _ = entities.all.get_or_insert_with(|| self.spot(at)),
        }
    }

    fn world(&self, at: usize, is_own: bool, uses: &mut ScriptUses) {
        let which = match (self.word(at + 1), self.word(at + 2)) {
            ("." | "?.", "query") => &mut uses.tags,
            ("." | "?.", "all") => &mut uses.kinds,
            ("." | "?.", _) => return,
            _ if is_own || self.is_named(at) => return,
            _ => {
                uses.tags.all.get_or_insert_with(|| self.spot(at));
                uses.kinds.all.get_or_insert_with(|| self.spot(at));
                return;
            }
        };
        match self.asked(at + 3) {
            Some(name) => which.name(&name, || self.spot(at)),
            None => _ = which.all.get_or_insert_with(|| self.spot(at)),
        }
    }

    /// The one name between the brackets of a call that begin at `at`, `None` for anything that is worked out.
    fn asked(&self, at: usize) -> Option<String> {
        let first = at + 1;
        if self.word(at) != "(" {
            return None;
        }
        let end = (first..self.tokens.len()).take_while(|at| self.word(*at) != ")").count() + first;
        // `query(tag: tags.lamp)` says the name of the parameter too.
        let first = if self.is_word(first) && self.word(first + 1) == ":" { first + 2 } else { first };
        if end == first + 1
            && let Some(text) = self.text_at(first)
        {
            return Some(text);
        }
        let is_path = first < end && (first..end).all(|at| if (at - first).is_multiple_of(2) { self.is_word(at) } else { self.word(at) == "." });
        let name = self.word(end.checked_sub(1)?);
        // `tags.lamp` and `Game.SpawnPoint` name one, and so does a word alone unless it is a variable of the file.
        let is_name = is_path && (end - first) % 2 == 1 && if end == first + 1 { !self.declares(name) } else { self.word(first) != "this" && !self.declares(self.word(first)) };
        is_name.then(|| name.to_owned())
    }

    fn text_at(&self, at: usize) -> Option<String> {
        self.tokens.get(at).filter(|token| token.kind == TokenKind::String)?;
        hidl_syntax::unquote(self.word(at))
    }

    /// Whether the word names something here and isn't read, as in `new { scene: 3 }`, `@scene(…)` and `scene 3d`.
    fn is_named(&self, at: usize) -> bool {
        self.word(at + 1) == ":" && matches!(self.before(at), "{" | "," | "(")
            || self.before(at) == "@"
            || matches!(self.word(at + 1), "2d" | "3d")
            || matches!(self.before(at), "class" | "struct" | "func" | "component" | "behaviour" | "namespace" | "import" | "using")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(text: &str) -> ScriptUses {
        ScriptUses::of([("scripts/Gate.hor", text)])
    }

    #[test]
    fn a_script_names_entities_tags_and_kinds() {
        let uses = uses(
            "behaviour Gate {\n    on update(dt: float) {\n        let hero = scene.Hero;\n        for lamp in world.query(tags.lamp) { lamp.enabled = false; }\n        let points = world.all(SpawnPoint);\n    }\n}\ncomponent SpawnPoint { slot: 1 }\n",
        );
        assert_eq!(uses.entity("Hero"), Some(&Spot { file: "scripts/Gate.hor".into(), line: 3 }));
        assert_eq!(uses.tag("lamp").map(|spot| spot.line), Some(4));
        assert_eq!(uses.kind("Game.SpawnPoint").map(|spot| spot.line), Some(5));
        assert!(uses.is_script("Gate") && uses.is_script("SpawnPoint") && !uses.is_script("Mesh3D"));
        assert_eq!((uses.entity("Villain"), uses.tag("enemy"), uses.kind("Gate")), (None, None, None));
    }

    #[test]
    fn a_layout_names_entities_too_also_inside_of_text() {
        let uses = ScriptUses::of([("layouts/hud.layout.hor", "label speed { text: $\"{round(scene.Car.telemetry.speed)} km/h\" }")]);
        assert!(uses.entity("Car").is_some() && uses.entity("Truck").is_none());
    }

    #[test]
    fn the_layouts_of_a_scene_are_found_with_what_they_include() {
        let files = [
            ("layouts/hud.layout.hor", "label a { text: scene.Car.name }\ninclude parts { file: \"parts.layout.hor\" }\ninclude gone { file: \"gone.layout.hor\" }"),
            ("layouts/parts.layout.hor", "label b { text: scene.Boat.name }\ninclude again { file: \"hud.layout.hor\" }"),
            ("layouts/map.layout.hor", "label c { text: scene.Plane.name }"),
            ("layouts/other.layout.hor", "label d { text: scene.Train.name }"),
        ];
        let read = |path: &str| files.iter().find(|(known, _)| *known == path).map(|(_, text)| text.to_string());
        let script = "func a() { hud.layout = \"layouts/map.layout.hor\"; }";
        let uses = ScriptUses::with_layouts([("scripts/Map.hor", script)], ["layouts/hud.layout.hor".to_owned()], read);
        assert!(uses.entity("Car").is_some() && uses.entity("Boat").is_some() && uses.entity("Plane").is_some());
        assert!(uses.entity("Train").is_none());
    }

    #[test]
    fn a_scene_or_a_tag_that_is_handed_on_stands_for_all() {
        assert!(uses("func a() { look_at(scene); }").entity("Hero").is_some());
        assert!(uses("func a() { let w = world; }").tag("lamp").is_some());
        assert!(uses("func a(which: tag) { let all = world.query(which); }").tag("lamp").is_some());
        assert!(uses("func a() { let all = world.query(night ? tags.lamp : tags.sun); }").tag("moon").is_some());
        let one = uses("func a() { let all = world.query(lamp); }");
        assert!(one.tag("lamp").is_some() && one.tag("sun").is_none());
    }

    #[test]
    fn a_word_that_is_something_else_names_nothing() {
        for text in [
            "@scene(scenes.Yard) test \"a\" { }",
            "func a() { change_scene(scene: scenes.Yard); }",
            "func a(scene: text) { print(scene); }",
            "// scene is what the comment is about\nfunc a() { print(\"scene world\"); }",
            "func a() { let scene = 3; print(scene); this.scene = 4; }",
            "scene 3d\nentity Hero { }",
        ] {
            assert_eq!(uses(text).entity("Hero"), None, "{text}");
        }
    }
}
