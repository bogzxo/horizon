//! The game reads the scenes and prefabs of a project, and `hidl check` and the editor say beforehand what is wrong with
//! them. Whatever the game refuses, the check has to tell first. The same documents go to both here, and every
//! document that only the game refuses is printed.
#![cfg(not(target_arch = "wasm32"))]

use horizon::{
    assets2d::{Assets2D, DocumentV2, PrefabSpec, Registry, SceneAssets},
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, ProjectFiles, ScriptProject, TickInput, scene_problems},
    scene::World,
};
use hidl_compiler::gameplay::schema::{D2, D3, EngineSchema};
use hidl_services::{Analysis, analysis::Severity};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    sync::Arc,
};

const MAIN: &str = "scenes/main.scene.hor";
const PROJECT: &str = "project {
    name: \"Agree\", namespace: Agree, version: 0.1.0, entry_scene: \"scenes/main.scene.hor\",
    layers: [world, actors], tags: [guest],
}";

#[derive(Clone)]
struct Files(BTreeMap<String, Vec<u8>>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

/// A project with these files beside its `project.hor`.
struct Project {
    analysis: Analysis,
    files: Files,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let files = [("project.hor", PROJECT)].iter().chain(files).map(|(path, text)| (path.to_string(), text.to_string()));
        let mut analysis = Analysis::new();
        analysis.set_has_all_assets(true).unwrap();
        let mut project = Self { analysis, files: Files(BTreeMap::new()) };
        for (path, text) in files {
            project.set(&path, &text);
        }
        project.analysis.set_package_roots(&[""]).unwrap();
        project
    }

    fn set(&mut self, path: &str, text: &str) {
        self.files.0.insert(path.to_owned(), text.as_bytes().to_vec());
        self.analysis.set_file(path, text).unwrap();
    }

    /// The errors of the check in one file, with the lines they are in, from 0.
    fn told(&self, path: &str) -> Vec<(usize, String)> {
        let found = self.analysis.diagnostics(path).unwrap().iter().filter(|found| found.severity == Severity::Error);
        found.map(|found| (found.location.range.start.line as usize, format!("{} {}", found.code, found.message))).collect()
    }

    fn assets(&self) -> SceneAssets {
        let source = MemorySource::from_entries(self.files.0.clone()).unwrap();
        SceneAssets::new(&Assets2D::new(Arc::new(ContentStore::new(Arc::new(source)))), MAIN)
    }

    /// What the game says against the scene, with the name of the entity where it knows one.
    fn refused(&self) -> Vec<(Option<String>, String)> {
        let assets = self.assets();
        let scene = match assets.scene_spec(MAIN) {
            Ok(scene) => scene,
            Err(why) => return vec![(None, why.to_string())],
        };
        let mut host = GameplayHost::for_project(ScriptProject::scan(&self.files), Some(assets.clone()))
            .unwrap_or_else(|error| panic!("{error}"));
        let mut world = World::new();
        world.resources.insert(assets.clone());
        let report = scene.apply_with(&mut world, host.registry(), Some(&assets));
        let named = |problem: String| (problem.split_once(": ").map(|(name, _)| name.to_owned()), problem);
        let mut said: Vec<_> = scene_problems(&report).into_iter().map(named).collect();
        if said.is_empty()
            && let Err(fault) = host.step(&mut world, 1.0 / 60.0, &TickInput::default())
        {
            let entity = fault.entity.and_then(|id| Some(world.entity(id)?.name.to_string()));
            said.push((entity, fault.to_string()));
        }
        said
    }
}

/// Puts every line into an entity of its own in one scene. What the check says nothing about goes to the game, and
/// what that refuses comes back.
fn only_the_game_refuses(project: &mut Project, header: &str, lines: &[String]) -> Vec<String> {
    let scene = |left: &[usize]| {
        let entities = left.iter().map(|&at| format!("entity E{at} {{ {} }}\n", lines[at]));
        format!("{header}\n{}", entities.collect::<String>())
    };
    let all: Vec<_> = (0..lines.len()).collect();
    project.set(MAIN, &scene(&all));
    let told: BTreeSet<_> = project.told(MAIN).into_iter().filter_map(|(line, _)| line.checked_sub(1)).collect();
    // Most of what is tried here is wrong. A check that tells nothing would leave everything to the game.
    assert!(told.len() * 2 > lines.len(), "{} of {} are told", told.len(), lines.len());
    let mut left: Vec<_> = all.into_iter().filter(|at| !told.contains(at)).collect();
    let mut wrong = vec![];
    loop {
        project.set(MAIN, &scene(&left));
        let said = project.refused();
        if said.is_empty() {
            return wrong;
        }
        let count = left.len();
        for (entity, why) in said {
            // A document as a whole is refused by its line.
            let line = || why.split(':').find_map(|part| part.trim().parse::<usize>().ok())?.checked_sub(2);
            let at = entity.and_then(|name| name.strip_prefix('E')?.parse().ok());
            let at = at.or_else(|| line().and_then(|line| left.get(line).copied()));
            if let Some(at) = at.filter(|at| left.contains(at)) {
                left.retain(|other| *other != at);
                wrong.push(format!("`{}`: {why}", lines[at]));
            }
        }
        assert!(left.len() < count, "The game refuses the scene, and not for one of its entities: {:?}", project.refused());
    }
}

/// One value of each kind there is, right for some fields and wrong for the others.
const VALUES: &[&str] = &[
    "true", "0", "7", "-1", "1.5", "300", "5_000_000_000", "0xff8800", "0xff8800ff", "\"\"", "\"some words\"",
    "\"assets/nope.png\"", "nope", "up", "\"up\"", "world", "all", "guest", "prefabs.coin", "Way.up", "(1, 2)", "(1, 2, 3)",
    "(1, 2, 3, 4)", "[]", "[1, 2]", "[1, 2.5]", "[1, \"a\"]", "[\"a\", \"b\"]", "[up, nope]", "[world, 2]", "[guest]",
    "[(1, 2), (3, 4)]", "[[1], [2]]", "{}", "{ a: 1 }", "{ a: 1.5 }", "{ a: up }", "{ a: \"x\" }", "{ a: { b: 1 } }",
    "{ a: [1] }", "null", "45deg", "500ms", "2s", "4fr", "8px", "50%", "[45deg]", "[2s]",
];

fn of_the_engine(schemas: &[&EngineSchema], keys: &[&str]) -> Vec<String> {
    // One that the engine doesn't have yet is named by `the_table_and_the_registry_have_the_same_components`.
    let registry = Registry::standard();
    let components = schemas.iter().flat_map(|schema| schema.components).filter(|component| registry.is_registered(component.name));
    let fields = components.flat_map(|component| {
        // What a component is nothing without is given, so that the other fields are tried as well.
        let needed: Vec<_> = component.members.iter().filter(|member| member.needed).map(|member| member.name).collect();
        let fields = component.members.iter().filter(|member| !member.default.is_empty());
        fields.map(move |field| {
            let others = needed.iter().filter(|&&name| name != field.name);
            let others: String = others.map(|name| format!("{name}: \"assets/map.tmx\", ")).collect();
            (component.name, field.name, others)
        })
    });
    let fields = fields.flat_map(|(component, field, others)| {
        VALUES.iter().map(move |value| format!("{component} part {{ {others}{field}: {value} }}"))
    });
    let keys = keys.iter().flat_map(|key| VALUES.iter().map(move |value| format!("{key}: {value}")));
    fields.chain(keys).collect()
}

const COIN_2D: (&str, &str) = ("prefabs/coin.prefab.hor", "prefab 2d\nentity Coin { }");
const COIN_3D: (&str, &str) = ("prefabs/coin.prefab.hor", "prefab 3d\nentity Coin { }");
const MAP: (&str, &str) = ("assets/map.tmx", "<map version=\"1.10\" orientation=\"orthogonal\" width=\"1\" height=\"1\" \
    tilewidth=\"8\" tileheight=\"8\"><layer id=\"1\" name=\"a\" width=\"1\" height=\"1\"><data encoding=\"csv\">0</data></layer></map>");

fn is_fine(wrong: Vec<String>) {
    assert!(wrong.is_empty(), "The game refuses {} that the check says nothing about:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_check_tells_every_value_that_a_component_of_the_2d_engine_refuses() {
    let keys = ["position", "rotation", "scale", "size", "origin", "z_offset", "inherit_parent", "tags", "layer", "enabled", "spatial", "locked"];
    let mut project = Project::new(&[COIN_2D, MAP]);
    project.analysis.set_asset_file(MAP.0, true).unwrap();
    is_fine(only_the_game_refuses(&mut project, "scene 2d", &of_the_engine(&[&D2], &keys)));
}

#[test]
fn the_check_tells_every_value_that_a_component_of_the_3d_engine_refuses() {
    let keys = ["position", "rotation", "scale", "tags", "layer", "enabled", "spatial", "locked", "loading"];
    let mut project = Project::new(&[COIN_3D]);
    is_fine(only_the_game_refuses(&mut project, "scene 3d", &of_the_engine(&[&D3], &keys)));
}

#[test]
fn the_check_reports_an_unknown_audio_area_reverb_field() {
    let scene = "scene 3d\nentity Room { AudioArea3D area { reverb: { a: 1 } } }\n";
    let project = Project::new(&[(MAIN, scene)]);
    let told = project.told(MAIN);
    assert!(told.iter().any(|(line, message)| *line == 1 && message.contains("AudioArea3D.reverb has no field 'a'")), "{told:?}");
    let refused = project.refused();
    assert!(refused.iter().any(|(_, why)| why.contains("AudioArea3D.reverb.a")), "{refused:?}");
}

#[test]
fn the_check_tells_every_value_that_a_script_refuses() {
    let types = [
        ("int", "0"),
        ("float", "0.0"),
        ("f32", "0.0"),
        ("u8", "0"),
        ("bool", "false"),
        ("text", "\"\""),
        ("vec2", "vec2(0, 0)"),
        ("vec3", "vec3(0, 0, 0)"),
        ("vec4", "vec4(0, 0, 0, 0)"),
        ("angle", "0deg"),
        ("duration", "0s"),
        ("int?", "null"),
        ("text?", "null"),
        ("Way", "Way.up"),
        ("Way?", "null"),
        ("Trip", "Trip.up"),
        ("Pack", "Pack { a: 1 }"),
        ("Pack?", "null"),
        ("list<int>", "[]"),
        ("list<float>", "[]"),
        ("list<text>", "[]"),
        ("list<vec2>", "[]"),
        ("list<Way>", "[]"),
        ("list<list<float>>", "[]"),
        ("list<duration>", "[]"),
        ("list<Pack>", "[]"),
        ("map<text, int>", "{}"),
        ("map<text, float>", "{}"),
        ("map<text, Way>", "{}"),
        ("map<text, list<int>>", "{}"),
        ("dynamic", "null"),
    ];
    let mut script = "namespace Agree;\nenum Way { up, nope }\nunion Trip { up, far(steps: int) }\nstruct Pack { a: int = 0 }\n".to_owned();
    let mut lines = vec![];
    for (at, (ty, first)) in types.iter().enumerate() {
        script += &format!("component Data{at} {{ value: {ty} = {first} }}\n");
        script += &format!("behaviour Mind{at}(value: {ty} = {first}) {{ on ready {{ println(this.value); }} }}\n");
        for value in VALUES.iter().chain(&["far"]) {
            lines.push(format!("Data{at} part {{ value: {value} }}"));
            lines.push(format!("Mind{at} part {{ value: {value} }}"));
        }
    }
    let mut project = Project::new(&[COIN_2D, ("scripts/data.hor", &script)]);
    assert_eq!(project.told("scripts/data.hor"), []);
    is_fine(only_the_game_refuses(&mut project, "scene 2d", &lines));
}

/// A game with something of everything in its documents.
fn right() -> Project {
    let script = "namespace Agree;
        enum Way { up, nope }
        component Purse { coins: int = 0, seen: list<text> = [] }
        behaviour Guest(speed: float = 3, way: Way = Way.up, stops: list<vec2> = [], prices: map<text, float> = {}) {
            expects { purse: Purse }
            on ready { println($\"{me.name} {me.purse.coins} {this.stops.length}\"); }
        }";
    let hero = "prefab 2d\nnamespace Agree;\nentity Hero {
    tags: [guest], layer: actors, size: (16, 24),
    RigidBody2D body { mass: 2, mask: [world, actors] },
    Purse purse { coins: 2, seen: [\"a\", \"b\"] },
    Guest mind { speed: 4.5, way: nope, stops: [(1, 2), (3, 4)], prices: { bread: 2, wine: 3.5 } },
    entity Hand { position: (4, 0), rotation: 45deg, entity Ring { Light2D glow { color: 0xffcc88 } } },
}";
    let main = "scene 2d\nsettings { gravity: (0, -900), tick_rate: 60 }
entity Ada: prefabs.hero {
    position: (10, 0), purse.coins: 5, Hand.Ring.glow.enabled: false, remove body,
    entity Hat { Text2D sign { text: \"Hi\", size: 12 } },
}
entity \"Bo B\": \"prefabs/hero.prefab.hor\" { Hand.position: (1, 1), mind.way: up }
entity Bob: prefabs.coin { enabled: false }";
    Project::new(&[COIN_2D, ("scripts/guest.hor", script), ("prefabs/hero.prefab.hor", hero), (MAIN, main)])
}

const DOCUMENTS: [&str; 2] = [MAIN, "prefabs/hero.prefab.hor"];

fn text_of(project: &Project, path: &str) -> String {
    String::from_utf8(project.files.0[path].clone()).unwrap()
}

/// Whether one of the documents has an error, wherever it is told.
fn is_told(project: &Project) -> bool {
    DOCUMENTS.iter().any(|path| !project.told(path).is_empty())
}

#[test]
fn both_take_a_right_game() {
    let project = right();
    for path in ["scripts/guest.hor", MAIN, "prefabs/hero.prefab.hor"] {
        assert_eq!(project.told(path), [], "{path}");
    }
    assert_eq!(project.refused(), []);
}

#[test]
fn the_check_tells_what_the_game_refuses_wherever_a_word_of_a_scene_is_wrong() {
    with_a_wrong_word(DOCUMENTS[0]);
}

#[test]
fn the_check_tells_what_the_game_refuses_wherever_a_word_of_a_prefab_is_wrong() {
    with_a_wrong_word(DOCUMENTS[1]);
}

/// Every word of a right document is left out, written twice, put behind the next one, and written as something else.
fn with_a_wrong_word(path: &str) {
    let mut project = right();
    let mut wrong = vec![];
    let text = text_of(&project, path);
    let words: Vec<_> = hidl_syntax::lex(&text, Default::default()).tokens;
    let words: Vec<_> = words.iter().map(|word| word.span).filter(|span| span.end > span.start).collect();
    let mut broken = BTreeSet::new();
    for (at, span) in words.iter().enumerate() {
        let (before, word, behind) = (&text[..span.start], &text[span.start..span.end], &text[span.end..]);
        broken.insert(format!("{before}{behind}"));
        broken.insert(format!("{before}{word} {word}{behind}"));
        for other in ["7", "-2.5", "\"x\"", "x", "null", "()", "[]", "{}", ",", "45deg", "remove", "entity"] {
            broken.insert(format!("{before}{other}{behind}"));
        }
        if let Some(next) = words.get(at + 1) {
            let (between, next_word) = (&text[span.end..next.start], &text[next.start..next.end]);
            broken.insert(format!("{before}{next_word}{between}{word}{}", &text[next.end..]));
        }
    }
    println!("{} documents", broken.len());
    assert!(broken.len() > 500);
    for broken in broken {
        project.set(path, &broken);
        if !is_told(&project) {
            let said = project.refused();
            wrong.extend(said.first().map(|(_, why)| format!("{why}\n    {}", broken.replace('\n', "\n    "))));
        }
    }
    is_fine(wrong);
}

/// What somebody writes who knows another way or has forgotten something, each in a project of its own.
#[test]
fn both_refuse_what_is_no_scene_and_no_prefab() {
    let scenes = [
        "",
        "entity A {}",
        "scene\nentity A {}",
        "scene 4d\nentity A {}",
        "scene 2d {\n    entity A {}\n}",
        "scene 2d\nnonsense",
        "scene 2d\nentity A {}\nentity A {}",
        "scene 2d\nentity A {}\nsettings { gravity: (0, -9) }",
        "scene 2d\nentity A {}\nprefab 2d\nentity B {}",
        "scene 2d\nentity A { position: }",
        "scene 2d\nentity A { position: (0, 1) Sprite2D b {} }",
        "scene 2d\nentity A { position: (0, 1); Sprite2D b {} }",
        "scene 2d\nentity A { position: 1 + 2 }",
        "scene 2d\nentity A { position: vec2(1, 2) }",
        "scene 2d\nentity A { @if(true) position: (1, 2) }",
        "scene 2d\nentity A { Sprite2D {} }",
        "scene 2d\nentity A { Sprite2D b {}, Sprite2D b {} }",
        "scene 2d\nentity A { Sprite2D b {}, entity b {} }",
        "scene 2d\nentity A { Sprite2D b { tint: 0xff0000, tint: 0xff0000 } }",
        "scene 2d\nentity A { b.tint: 0xff0000, Sprite2D b {} }",
        "scene 2d\nentity A { Sprite2D b {}, b.colour: 0xff0000 }",
        "scene 2d\nentity A { Sprite2D b {}, b.tint.r: 1 }",
        "scene 2d\nentity A { remove b }",
        "scene 2d\nentity A { Nothing b {} }",
        "scene 2d\nentity A { Tilemap2D map {} }",
        "scene 2d\nentity A { Transform2D pose {} }",
        "scene 2d\nentity A: prefabs.nobody {}",
        "scene 2d\nentity A: prefabs.coin.gold {}",
        "scene 2d\nentity A: coin {}",
        "scene 2d\nentity A: \"prefabs/nobody.prefab.hor\" {}",
        "scene 2d\nentity A: prefabs.two {}",
        "scene 2d\nentity A: prefabs.round {}",
        "scene 2d\nentity \"\" {}",
    ];
    let two = ("prefabs/two.prefab.hor", "prefab 2d\nentity One {}\nentity Two {}");
    let round = ("prefabs/round.prefab.hor", "prefab 2d\nentity Round: prefabs.round {}");
    let mut wrong = vec![];
    for scene in scenes {
        let project = Project::new(&[COIN_2D, two, round, (MAIN, scene)]);
        let told = [MAIN, two.0, round.0].map(|path| project.told(path));
        // Of the other two the check tells in their own files.
        let is_told = !told[0].is_empty() || scene.contains("prefabs.two") || scene.contains("prefabs.round");
        assert!(told[1..].iter().all(|told| !told.is_empty()), "{told:?}");
        let said = project.refused();
        if said.is_empty() || !is_told {
            wrong.push(format!("the game says {said:?} and the check {told:?} about\n{scene}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));

    let project = Project::new(&[two, (MAIN, "scene 2d\nentity A {}")]);
    let [(line, told)] = &project.told(two.0)[..] else { panic!("{:?}", project.told(two.0)) };
    assert_eq!(*line, 2, "the second entity");
    assert!(told.contains("Two") && told.contains("One"), "{told}");
}

/// Every document below a folder.
fn documents(folder: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = path.to_string_lossy().into_owned();
        if path.is_dir() {
            documents(&path, found);
        } else if (name.ends_with(".scene.hor") || name.ends_with(".prefab.hor"))
            && let Ok(source) = fs::read_to_string(&path)
        {
            found.push((name, source));
        }
    }
}

#[test]
fn the_game_reads_the_documents_of_the_tests_and_the_samples() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![];
    // The examples that HIDL's checker is tested with.
    documents(&root.join("../../hidl/rust/crates/hidl-cli/tests/fixtures/world3d"), &mut found);
    assert_eq!(found.len(), 2);
    documents(&root.join("tests"), &mut found);
    // Not on every machine.
    documents(&root.join("../../hex/samples"), &mut found);
    println!("{} documents", found.len());
    let refused = found.iter().filter_map(|(name, source)| Some(format!("{name}: {}", DocumentV2::parse(source).err()?)));
    let refused: Vec<_> = refused.collect();
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

#[test]
fn a_document_says_whether_it_is_flat() {
    let body = "entity A { position: (0, 1, 0), tags: [x], B b { shape: box, size: (1, 2, 1) } }";
    assert!(DocumentV2::parse(&format!("prefab 3d\n{body}")).unwrap().is_3d());
    let flat = format!("prefab 2d\n{}", body.replace("(0, 1, 0)", "(0, 1)"));
    assert!(!DocumentV2::parse(&flat).unwrap().is_3d());
    let written = PrefabSpec::parse(&flat).unwrap().to_document().unwrap().serialize_v2();
    assert!(written.starts_with("prefab 2d"), "{written}");
}
