//! Scripts that are saved while their game runs. What the game holds stays, and what the new text adds is there.
#![cfg(feature = "scripting")]

use std::{fs, sync::Arc};

use horizon::{
    assets2d::{Assets2D, SceneAssets, SpawnContext, SpawnReport},
    content::{ContentStore, DiskSource},
    gameplay::{DirFiles, GameplayHost, ReplayChange, ScriptBinding, ScriptProject, ScriptSource, TickInput},
    hidl::Value,
    scene::{EntityId, World},
};

const DT: f32 = 1.0 / 60.0;
const GAME: &str = r#"component Health {
    max: int = 120,
    current: int = 100
}
behaviour Walker(speed: int = 2) {
    var count: int = 0;
    var late: int = 0;
    on ready {
        await 5fr;
        this.late = this.count;
    }
    on fixed_tick(dt) {
        this.count += 1;
    }
    func double(): int { return this.count * 2; }
}
"#;

struct Game {
    host: GameplayHost,
    world: World,
    hero: EntityId,
}

impl Game {
    fn new(scripts: &[(&str, &str)]) -> Self {
        let sources = scripts.iter().map(|(path, text)| ScriptSource::new(*path, *text)).collect();
        let host = GameplayHost::new(sources, None, Vec::new()).unwrap();
        let mut world = World::new();
        let hero = world.spawn("Hero");
        world.add(hero, ScriptBinding::new("Health", vec![("current".into(), Value::Number(85.0))])).unwrap();
        world.add(hero, ScriptBinding::new("Walker", vec![("speed".into(), Value::Number(7.0))])).unwrap();
        world.initialize_all();
        Self { host, world, hero }
    }
    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.host.step(&mut self.world, DT, &TickInput::default()).unwrap();
        }
    }
    fn save(&mut self, scripts: &[(&str, &str)]) -> Result<(), String> {
        let edits: Vec<_> = scripts.iter().map(|(path, text)| ScriptSource::new(*path, *text)).collect();
        self.host.reload_scripts(&mut self.world, &edits).map(drop).map_err(|e| e.to_string())
    }
    /// Saves scripts as an editor does, which compile while the game goes on.
    fn save_beside(&mut self, scripts: &[(&str, &str)]) -> u64 {
        let edits: Vec<_> = scripts.iter().map(|(path, text)| ScriptSource::new(*path, *text)).collect();
        self.host.save_scripts(&edits).unwrap()
    }
    /// Lets `n` answers come without a tick, and says for which saves, with what is wrong.
    fn answers(&mut self, n: usize) -> Vec<(u64, Option<String>)> {
        let begun = std::time::Instant::now();
        let mut said = Vec::new();
        while said.len() < n {
            assert!(begun.elapsed().as_secs() < 60, "{said:?}");
            self.host.finish_reloads(&mut self.world);
            let done = self.host.take_reloaded().into_iter();
            said.extend(done.map(|done| (done.save, done.result.err().map(|why| why.to_string()))));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!self.host.is_reloading());
        said
    }
    fn number(&self, script: &str, field: &str) -> f64 {
        match self.host.script_field(self.hero, script, field) {
            Some(Value::Number(n)) => n,
            other => panic!("{script}.{field} is {other:?}"),
        }
    }
    fn walker(&self, field: &str) -> f64 {
        self.number("walker", field)
    }
}

/// A game after three ticks and the edit that replaces the one text by the other, and three more ticks.
fn after(edits: &[(&str, &str)]) -> Game {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let mut text = GAME.to_owned();
    for (old, new) in edits {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        text = text.replace(old, new);
    }
    game.save(&[("Game.hor", &text)]).unwrap();
    game.steps(3);
    assert_eq!(game.walker("count"), 6.0, "{edits:?}");
    assert_eq!(game.number("health", "current"), 85.0, "{edits:?}");
    game
}
const COUNTS: &str = "this.count += 1;";
const FIELD: &str = "var late: int = 0;";

#[test]
fn a_new_field_starts_with_its_value() {
    let game =
        after(&[(FIELD, "var late: int = 0; var extra: int = 5;"), (COUNTS, "this.count += 1; this.extra += 1;")]);
    assert_eq!(game.walker("extra"), 8.0);
}

#[test]
fn a_new_parameter_has_its_default() {
    let game = after(&[("speed: int = 2", "speed: int = 2, reach: int = 9")]);
    assert_eq!((game.walker("reach"), game.walker("speed")), (9.0, 7.0));
}

#[test]
fn a_new_method_can_be_called() {
    let game = after(&[
        ("func double()", "func triple(): int { return this.count * 3; }\n    func double()"),
        (COUNTS, "this.count += 1; this.late = this.triple();"),
    ]);
    assert_eq!(game.walker("late"), 18.0);
}

#[test]
fn a_new_hook_runs() {
    let mut game = after(&[("func double()", "on tick(dt) { println(\"tick\"); }\n    func double()")]);
    assert_eq!(game.host.take_output(), "tick\n".repeat(3));
}

#[test]
fn a_hook_may_come_to_use_a_parameter() {
    let game = after(&[(COUNTS, "this.count += 1; this.late = speed;")]);
    assert_eq!(game.walker("late"), 7.0);
}

#[test]
fn a_routine_that_waits_goes_on() {
    let game = after(&[(FIELD, "var late: int = 0; var extra: int = 5;")]);
    assert_eq!(game.walker("late"), 5.0);
}

/// The routine goes by the numbers of the classes, and a new class leaves those as they are.
#[test]
fn a_routine_goes_on_beside_a_new_class() {
    let mut game = after(&[("component Health {", "class Extra { var x: int = 1; }\ncomponent Health {")]);
    assert_eq!(game.walker("late"), 5.0);
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn a_routine_that_can_not_go_on_leaves_the_game_running() {
    // The struct is gone, and nobody knows whether the routine would still make one.
    let mut game = Game::new(&[("Game.hor", &format!("struct Extra {{ x: int }}\n{GAME}"))]);
    game.steps(3);
    game.save(&[("Game.hor", GAME)]).unwrap();
    game.steps(3);
    assert_eq!((game.walker("count"), game.walker("late")), (6.0, 0.0));
    let said = game.host.take_output();
    assert!(said.contains("has ended") && said.contains("V009"), "{said}");
}

#[test]
fn a_field_of_another_type_keeps_what_fits() {
    let mut game = after(&[(FIELD, "var late: int = 0; var extra: int = 5;")]);
    let with = |field: &str| GAME.replace(FIELD, &format!("var late: int = 0; {field}"));
    game.save(&[("Game.hor", &with("var extra: f32 = 0.5;"))]).unwrap();
    assert_eq!(game.walker("extra"), 5.0);
    game.save(&[("Game.hor", &with("var extra: text = \"new\";"))]).unwrap();
    assert_eq!(game.host.script_field(game.hero, "walker", "extra"), Some(Value::String("new".into())));
}

#[test]
fn a_component_gets_its_new_fields() {
    let game = after(&[("max: int = 120", "max: f32 = 1.5, armor: int = 4")]);
    assert_eq!((game.number("health", "max"), game.number("health", "armor")), (120.0, 4.0));
}

#[test]
fn a_field_that_went_and_came_back_is_new() {
    let mut game = after(&[(FIELD, "var late: int = 0; var extra: int = 5;")]);
    game.save(&[("Game.hor", GAME)]).unwrap();
    assert!(game.host.script_field(game.hero, "walker", "extra").is_none());
    let text = GAME.replace(FIELD, "var late: int = 0; var extra: int = 6;");
    game.save(&[("Game.hor", &text)]).unwrap();
    assert_eq!(game.walker("extra"), 6.0);
}

#[test]
fn a_lambda_may_come_to_use_more() {
    let with = |body: &str| {
        GAME.replace(COUNTS, &format!("this.count += 1; let f = () => {body}; let g = () => 1; this.late = f() + g();"))
    };
    let mut game = Game::new(&[("Game.hor", &with("1"))]);
    game.steps(3);
    game.save(&[("Game.hor", &with("this.count"))]).unwrap();
    game.steps(1);
    assert_eq!(game.walker("late"), 5.0);
}

#[test]
fn several_scripts_are_saved_at_once_and_new_ones_join() {
    let mut game = Game::new(&[("Game.hor", GAME), ("Other.hor", "func one(): int { return 1; }\n")]);
    game.steps(3);
    let uses = format!(
        "import {{ one }} from \"./Other.hor\"; import {{ two }} from \"./New.hor\";\n{}",
        GAME.replace(COUNTS, "this.count += one() + two();")
    );
    let scripts = [
        ("Game.hor", &*uses),
        ("Other.hor", "func one(): int { return 10; }\n"),
        ("New.hor", "var two_is: int = 2;\nfunc two(): int { return two_is; }\nbehaviour Late() { }\n"),
    ];
    game.save(&scripts).unwrap();
    game.steps(1);
    assert_eq!(game.walker("count"), 15.0);
}

#[test]
fn a_mistake_is_told_with_its_line_and_the_game_goes_on() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    let mut said = vec![];
    for wrong in ["this.count += \"x\";", "this.count += nope;", "this.count += ;", "let a: int = \"b\";"] {
        game.steps(1);
        said.push(game.save(&[("Game.hor", &GAME.replace(COUNTS, wrong))]).expect_err(wrong));
    }
    println!("{}", said.join("\n"));
    for why in &said {
        assert!(why.contains("Game.hor:13: ") && !why.contains("Site"), "{why}");
    }
    game.steps(1);
    assert_eq!(game.walker("count"), 5.0);
}

#[test]
fn a_new_field_that_fails_is_told() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    game.host.take_output();
    game.save(&[("Game.hor", &GAME.replace(FIELD, "var late: int = 0; var extra: int = 5 / (speed - 7);"))]).unwrap();
    let said = game.host.take_output();
    println!("{said}");
    assert!(said.contains("Game.hor:7"), "{said}");
    // It is 0 until then, so a hook that calculates with it goes on.
    let uses = GAME
        .replace(FIELD, "var late: int = 0; var extra: int = 5 / (speed - 7);")
        .replace(COUNTS, "this.count += 1 + this.extra;");
    game.save(&[("Game.hor", &uses)]).unwrap();
    game.steps(1);
    assert_eq!((game.walker("count"), game.walker("extra")), (4.0, 0.0));
}

/// How often a script made a value, and an object of a class that no scene knows.
const COUNTED: &str = r#"var made: int = 0;
func next(): int { made += 1; return made; }
class Purse {
public:
    var gold: int = 5;
}
component Health {
    max: int = 120,
    current: int = 100
}
behaviour Walker(speed: int = 2) {
    var count: int = next();
    var purse: Purse = Purse();
    var gold: int = 0;
    var before: int = 0;
    on fixed_tick(dt) {
        this.count += 10;
        this.speed += 1;
        this.gold = this.purse.gold;
        this.before = made;
    }
}
"#;

#[test]
fn only_what_is_new_is_calculated() {
    let mut game = Game::new(&[("Game.hor", COUNTED)]);
    game.steps(3);
    assert_eq!((game.walker("count"), game.walker("speed"), game.walker("before")), (31.0, 10.0, 1.0));
    let text = COUNTED
        .replace("var gold: int = 5;", "var gold: int = 5;\n    var silver: int = this.gold * 100 + next();")
        .replace(
            "var gold: int = 0;",
            "var gold: int = 0;\n    var half: int = this.count - 1;\n    var given: int = speed;",
        )
        .replace("this.purse.gold;", "this.purse.silver;");
    // One that goes at the same time changes nothing about it.
    let text = text
        .replace("Purse = Purse();", "Purse = Purse();\n    var more: int = next();")
        .replace("    var gold: int = 0;\n", "");
    let text = text.replace("this.gold = this.purse.silver;", "this.before = this.purse.silver;");
    game.save(&[("Game.hor", &text)]).unwrap();
    assert_eq!(game.host.take_output(), "");
    // From what the hero has now, and not from what it started with.
    assert_eq!((game.walker("half"), game.walker("given")), (30.0, 10.0));
    game.steps(1);
    assert_eq!((game.walker("count"), game.walker("before"), game.walker("more")), (41.0, 3.0, 3.0));
    assert!(game.host.script_field(game.hero, "walker", "gold").is_none());
}

/// What can't change while a game runs has no value of its own to keep, so a new number in a script counts at once.
#[test]
fn a_new_number_in_a_const_or_a_let_counts_at_once() {
    let text = format!("public const PACE: int = 1;\nlet stride: int = 1;\nlet twice: int = stride * 2;\n{COUNTED}")
        .replace("this.gold = this.purse.gold;", "this.gold = PACE * 100 + stride * 10 + twice;");
    let mut game = Game::new(&[("Game.hor", &text)]);
    game.steps(2);
    assert_eq!((game.walker("gold"), game.walker("before")), (112.0, 1.0));
    let text = text.replace("PACE: int = 1", "PACE: int = 2").replace("stride: int = 1", "stride: int = 3");
    game.save(&[("Game.hor", &text)]).unwrap();
    game.steps(1);
    // `made` is a `var` and goes on.
    assert_eq!((game.walker("gold"), game.walker("before")), (236.0, 1.0));
}

/// A number in the brackets of a script is what one tries while the game runs, and nobody wants to start it anew for that.
#[test]
fn a_new_default_counts_where_nobody_set_the_field() {
    let text = GAME.replace("speed: int = 2", "speed: int = 2, jump: f32 = 4.2, turn: angle = 90deg, high: bool = false");
    let mut game = Game::new(&[("Game.hor", &text)]);
    game.steps(3);
    assert_eq!((game.walker("speed"), game.walker("jump") as f32), (7.0, 4.2));
    let new = text.replace("speed: int = 2", "speed: int = 3").replace("4.2", "6.5").replace("90deg", "45deg");
    let new = new.replace("max: int = 120", "max: int = 150").replace("current: int = 100", "current: int = 110");
    game.save(&[("Game.hor", &new.replace("high: bool = false", "high: bool = true"))]).unwrap();
    // The scene gives the hero its speed and what is left of its health, and those stay.
    assert_eq!((game.walker("speed"), game.number("health", "current")), (7.0, 85.0));
    assert_eq!((game.walker("jump"), game.number("health", "max")), (6.5, 150.0));
    assert_eq!(game.host.script_field(game.hero, "walker", "high"), Some(Value::Bool(true)));
    let turn = game.host.script_field(game.hero, "walker", "turn");
    assert!(format!("{turn:?}").contains("45"), "{turn:?}");

    // What the game has made of a field stays too.
    let grows = new.replace(COUNTS, "this.count += 1; this.jump += 1;");
    game.save(&[("Game.hor", &grows)]).unwrap();
    game.steps(2);
    game.save(&[("Game.hor", &grows.replace("6.5", "9.5"))]).unwrap();
    assert_eq!(game.walker("jump"), 8.5);
}

#[test]
fn a_start_value_that_failed_is_made_when_it_is_corrected() {
    let mut game = Game::new(&[("Game.hor", COUNTED)]);
    game.steps(3);
    let with = |value: &str| {
        COUNTED.replace("var gold: int = 0;", &format!("var gold: int = 0;\n    var part: int = {value};"))
    };
    game.save(&[("Game.hor", &with("60 / (this.gold - 5)"))]).unwrap();
    let said = game.host.take_output();
    assert!(said.contains("Game.hor:15"), "{said}");
    game.steps(1);
    game.save(&[("Game.hor", &with("60 / (this.gold - 3)"))]).unwrap();
    assert_eq!(game.host.take_output(), "");
    assert_eq!((game.walker("part"), game.walker("count")), (30.0, 41.0));
}

#[test]
fn a_field_that_changes_its_type_under_a_routine_leaves_the_game_running() {
    let uses = [
        ("bool", "false", "if this.late { println(\"yes\"); }", Value::Bool(false)),
        ("text", "\"no\"", "let t: text = this.late;", Value::String("no".into())),
        ("vec2", "vec2(1, 2)", "let x = this.late.x + 1;", Value::Vector(vec![1.0, 2.0])),
    ];
    for (ty, value, used, now) in uses {
        let mut game = Game::new(&[("Game.hor", GAME)]);
        game.steps(3);
        // The routine still writes `count`, a number, when it goes on.
        let field = format!("var early: int = 1; var late: {ty} = {value};");
        let text = GAME.replace(FIELD, &field).replace("this.late = this.count;", "");
        game.save(&[("Game.hor", &text.replace(COUNTS, &format!("this.count += 1; {used}")))]).unwrap();
        game.steps(4);
        let said = game.host.take_output();
        assert!(said.contains("Game.hor:10") && said.contains(&format!("'late' of Walker is {ty}, not int")), "{said}");
        assert_eq!(said.lines().count(), 1, "{said}");
        assert_eq!(game.host.script_field(game.hero, "walker", "late"), Some(now));
        assert_eq!(game.walker("count"), 7.0);
    }
}

/// Whoever asks for the field without knowing the type gets another reason than one that knows it.
#[test]
fn a_field_that_goes_under_a_routine_leaves_the_game_running() {
    for read in ["let late = this.late;", "let own: dynamic = this; let late = own.late;"] {
        let old = GAME.replace("this.late = this.count;", read);
        let mut game = Game::new(&[("Game.hor", &old)]);
        game.steps(3);
        game.save(&[("Game.hor", &old.replace(FIELD, "").replace(read, ""))]).unwrap();
        game.steps(4);
        let said = game.host.take_output();
        assert!(said.contains("a routine that waited while its script was changed has ended") && said.contains("late"), "{said}");
        assert_eq!(said.lines().count(), 1, "{said}");
        assert_eq!(game.walker("count"), 7.0);
    }
}

#[test]
fn every_game_throws_its_dice_differently_and_a_rewound_one_the_same_way() {
    let dice = |seed: &str| {
        let mut game = Game::new(&[(
            "Game.hor",
            &GAME
                .replace("this.late = this.count;", "")
                .replace(COUNTS, "this.late = random.int(1, 1000000000);")
                .replace("on ready {", &format!("on ready {{ {seed}")),
        )]);
        game.host.record_history(60);
        game.steps(8);
        game
    };
    let throws = |game: &mut Game| {
        let one = |game: &mut Game| {
            game.steps(1);
            game.walker("late")
        };
        [(); 4].map(|()| one(game))
    };
    let mut game = dice("");
    let there = game.host.tick();
    let first = throws(&mut game);
    game.host.rewind_to_tick(&mut game.world, there).unwrap();
    assert_eq!(throws(&mut game), first, "after going back");
    assert_ne!(throws(&mut dice("")), first, "in a new game");
    let known = throws(&mut dice("random.seed(7);"));
    assert_eq!(throws(&mut dice("random.seed(7);")), known, "with a seed of its own");
}

/// A scene and a prefab that somebody makes while the game runs are there for the scripts that are saved after that.
#[test]
fn documents_made_while_the_game_runs_are_known() {
    let root = std::env::temp_dir().join(format!("horizon-new-documents-{}", std::process::id()));
    let write = |path: &str, text: &str| {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    };
    let script = |tick: &str| format!("behaviour Guide {{ var n = 0; on fixed_tick(dt) {{ n += 1; {tick} }} }}");
    write("project.hor", "project { name: \"New\", namespace: New, version: 1.0.0, typing: strict }");
    write("scenes/first.scene.hor", "scene 2d\nentity Hero { Guide guide { } }\n");
    write("prefabs/Guest.prefab.hor", "prefab 2d\nentity Guest { }\n");
    write("scripts/Guide.hor", &script("if n == 1 { spawn(prefabs.guest, at: vec2(1, 2)); }"));

    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let assets = SceneAssets::new(&Assets2D::new(Arc::new(store)), "new documents");
    let mut host = GameplayHost::for_project(ScriptProject::scan(&DirFiles(root.clone())), Some(assets.clone())).unwrap();
    host.record_history(64);
    let mut world = World::new();
    assets.scene_spec("scenes/first.scene.hor").unwrap().apply(&mut world, host.registry());
    world.initialize_all();
    let step = |host: &mut GameplayHost, world: &mut World| host.step(world, DT, &TickInput::default()).map_err(|e| e.to_string());
    let save = |host: &mut GameplayHost, world: &mut World, text: &str| {
        host.reload_scripts(world, &[ScriptSource::new("scripts/Guide.hor", text)]).map(drop).map_err(|e| e.to_string())
    };
    for _ in 0..3 {
        step(&mut host, &mut world).unwrap();
    }
    assert!(world.find("Guest").is_some());

    write("scenes/deep/cave.scene.hor", "scene 2d\nentity Rock { }\n");
    write("prefabs/Bat.prefab.hor", "prefab 2d\nentity Bat { }\n");
    write("build/old.scene.hor", "scene 2d\n");
    let new = script("if n == 6 { spawn(prefabs.bat, at: vec2(1, 2)); change_scene(scenes.cave); }");
    save(&mut host, &mut world, &new).unwrap();
    for round in 0..2 {
        while host.tick() < 6 {
            step(&mut host, &mut world).unwrap();
        }
        assert!(world.find("Bat").is_some(), "round {round}");
        assert_eq!(host.take_scene().map(|change| change.path).as_deref(), Some("scenes/deep/cave.scene.hor"));
        // The scripts of that moment are the ones before, and saving them makes all of it known again.
        host.rewind_to_tick(&mut world, 2).unwrap();
        save(&mut host, &mut world, &format!("{new} // {round}")).unwrap();
    }
    // What a build made is none of the project.
    save(&mut host, &mut world, &script("if n == 3 { change_scene(scenes.old); }")).unwrap();
    let fault = step(&mut host, &mut world).unwrap_err();
    assert!(fault.contains("scenes has no member 'old'"), "{fault}");
    fs::remove_dir_all(&root).unwrap();
}

/// Sets fields of a script on the hero as an editor does.
fn set(game: &mut Game, script: &str, fields: &str) -> Vec<String> {
    let (mut ctx, mut report) = (SpawnContext::new(None), SpawnReport::default());
    let fields = horizon::assets2d::parse_fields(fields).unwrap();
    let registry = game.host.registry();
    registry.update_or_add_component(&mut game.world, game.hero, &mut ctx, script, &fields, &mut report);
    report.unknown_properties
}

#[test]
fn a_script_that_runs_takes_the_values_of_an_editor() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    assert!(set(&mut game, "Walker", "speed: 9").is_empty());
    assert!(set(&mut game, "Health", "current: 40").is_empty());
    game.steps(3);
    // It is the same script as before and not another one beside it.
    assert_eq!((game.walker("speed"), game.walker("count")), (9.0, 6.0));
    assert_eq!((game.number("health", "current"), game.number("health", "max")), (40.0, 120.0));
    assert_eq!(game.world.query::<ScriptBinding>().count(), 2);
    // What it can't take is told, and it goes on.
    assert_eq!(set(&mut game, "Walker", "sped: 9").len(), 1);
    game.host.take_output();
    set(&mut game, "Walker", "speed: \"fast\"");
    game.steps(1);
    assert_eq!(game.walker("count"), 7.0);
    assert!(game.host.take_output().contains("Walker.speed"));
}

#[test]
fn a_script_that_an_editor_takes_away_ends() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let entity = game.world.entity(game.hero).unwrap();
    let of_walker = |id: &_| game.world.component::<ScriptBinding>(*id).is_some_and(|b| b.type_name == "Walker");
    let walker = entity.component_ids().find(of_walker).unwrap();
    game.world.remove(walker);
    game.steps(3);
    assert_eq!(game.walker("count"), 3.0, "it counts no more");
    // One that comes back begins anew.
    assert!(set(&mut game, "Walker", "speed: 4").is_empty());
    game.steps(2);
    assert_eq!((game.walker("count"), game.walker("speed")), (2.0, 4.0));
}

/// The script that counts in steps of `step`.
fn counts(step: i32) -> String {
    GAME.replace(COUNTS, &format!("this.count += {step};"))
}

/// Enough functions that compiling them takes longer than some ticks.
fn large() -> String {
    let one = |at: usize| format!("func f{at}(a: int, b: int): int {{ var c = a * {at}; for i in 0..b {{ c += i * a; }} return c; }}\n");
    (0..3000).map(one).collect()
}

#[test]
fn the_game_goes_on_while_saved_scripts_compile() {
    let large = large();
    let mut game = Game::new(&[("Game.hor", GAME), ("Large.hor", &large)]);
    game.steps(3);
    let save = game.save_beside(&[("Game.hor", &counts(100)), ("Large.hor", &format!("{large}func last(): int {{ return 1; }}\n"))]);
    let mut before = 0_i32;
    let done = loop {
        if let Some(done) = game.host.take_reloaded().pop() {
            break done;
        }
        assert!(before < 1_000_000, "it never comes");
        before += 1;
        game.steps(1);
    };
    assert_eq!((done.save, &*done.paths), (save, &["Game.hor".to_owned(), "Large.hor".to_owned()][..]));
    done.result.unwrap();
    // The new one ran in the last of these ticks, and the old one in all others.
    assert!(before > 1, "the first tick has waited for it");
    assert_eq!(game.walker("count"), f64::from(3 + before - 1 + 100));
    assert!(!game.host.is_reloading());
}

#[test]
fn a_game_that_is_paused_takes_what_is_saved() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let save = game.save_beside(&[("Game.hor", &GAME.replace(FIELD, "var late: int = 0; var extra: int = 5;"))]);
    assert_eq!(game.answers(1), [(save, None)]);
    assert_eq!((game.walker("count"), game.walker("extra")), (3.0, 5.0));
}

#[test]
fn of_scripts_that_are_saved_quickly_the_last_stays_and_all_are_answered() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let saves = [10, 20, 30].map(|step| game.save_beside(&[("Game.hor", &counts(step))]));
    assert_eq!(game.answers(3), saves.map(|save| (save, None)));
    game.steps(1);
    assert_eq!(game.walker("count"), 33.0);

    // The first one compiles at once and the other two together behind it. A person needs to read one answer for those.
    let [first, second, third] = [10, 20, 30].map(|step| game.save_beside(&[("Game.hor", &counts(step))]));
    let (begun, mut said) = (std::time::Instant::now(), vec![]);
    while said.len() < 3 {
        assert!(begun.elapsed().as_secs() < 60, "{said:?}");
        game.host.finish_reloads(&mut game.world);
        said.extend(game.host.take_reloaded().into_iter().map(|done| (done.save, done.is_last)));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(said, [(first, true), (second, false), (third, true)]);
}

#[test]
fn a_script_that_is_refused_waits_for_what_it_needs() {
    let mut game = Game::new(&[("Game.hor", GAME), ("Other.hor", "func one(): int { return 1; }\n")]);
    game.steps(3);
    let uses = format!("import {{ ten }} from \"./Other.hor\";\n{}", GAME.replace(COUNTS, "this.count += ten();"));
    let first = game.save_beside(&[("Game.hor", &uses)]);
    let [(save, Some(why))] = &game.answers(1)[..] else { panic!("it can't compile") };
    assert_eq!(*save, first);
    assert!(why.contains("ten"), "{why}");
    game.steps(1);
    assert_eq!(game.walker("count"), 4.0, "the old one runs on");
    let second = game.save_beside(&[("Other.hor", "func ten(): int { return 10; }\n")]);
    assert_eq!(game.answers(1), [(second, None)]);
    game.steps(1);
    assert_eq!(game.walker("count"), 14.0);
}

/// Its file may be gone by now. It is tried again with each save, and stops none that is right without it.
#[test]
fn a_script_that_is_refused_stops_no_other() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let first = game.save_beside(&[("New.hor", "behaviour {")]);
    assert!(matches!(game.answers(1)[..], [(save, Some(_))] if save == first));
    for (step, count) in [(10, 13.0), (20, 33.0)] {
        let save = game.save_beside(&[("Game.hor", &counts(step))]);
        assert_eq!(game.answers(1), [(save, None)]);
        game.steps(1);
        assert_eq!(game.walker("count"), count);
    }
    assert!(game.host.sources().iter().all(|source| source.path != "New.hor"));
    let save = game.save_beside(&[("New.hor", "func one(): int { return 1; }\n")]);
    assert_eq!(game.answers(1), [(save, None)]);
    assert!(game.host.sources().iter().any(|source| source.path == "New.hor"));
}

/// The new scripts have taken their place before their `on reload(old)` runs.
#[test]
fn a_failing_on_reload_is_told_of_scripts_that_run() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.steps(3);
    let zero = "on reload(old) {\n        this.late = 10 / (this.count - this.count);\n    }\n    on ready {";
    let fails = GAME.replace("on ready {", zero);
    let save = game.save_beside(&[("Game.hor", &fails)]);
    let begun = std::time::Instant::now();
    let done = loop {
        assert!(begun.elapsed().as_secs() < 60, "it never comes");
        game.host.finish_reloads(&mut game.world);
        if let Some(done) = game.host.take_reloaded().pop() {
            break done;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!((done.save, &done.paths[..]), (save, &["Game.hor".to_owned()][..]));
    assert!(done.is_taken && done.result.is_err(), "{done:?}");
    assert_eq!(game.host.sources()[0].text, fails);
}

#[test]
fn saved_scripts_arrive_although_others_came_in_between() {
    let mut game = Game::new(&[("Game.hor", GAME), ("Other.hor", "func one(): int { return 1; }\n")]);
    game.steps(3);
    let save = game.save_beside(&[("Game.hor", &counts(10))]);
    game.save(&[("Other.hor", "func one(): int { return 1; }\nfunc two(): int { return 2; }\n")]).unwrap();
    assert_eq!(game.answers(1), [(save, None)]);
    game.steps(1);
    assert_eq!(game.walker("count"), 13.0);
    assert!(game.host.sources().iter().any(|source| source.text.contains("func two")));
}

/// A tick that runs only to see what would have been, or once more, is no place for new scripts. They arrive where the
/// game is afterwards.
#[test]
fn scripts_that_are_saved_wait_while_the_game_looks_back() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.host.record_history(16);
    game.steps(6);
    let save = game.save_beside(&[("Game.hor", &counts(10))]);
    // By now they are compiled, and the first tick that may would take them.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let change = ReplayChange::default();
    game.host.preview_replay(&mut game.world, DT, game.hero, 2, &change).unwrap();
    game.host.replay_from_tick(&mut game.world, DT, game.hero, 2, &change).unwrap();
    assert_eq!(game.walker("count"), 6.0);
    game.host.rewind_to_tick(&mut game.world, 4).unwrap();
    assert!(game.host.take_reloaded().is_empty());
    assert!(game.host.is_reloading());
    assert_eq!(game.answers(1), [(save, None)]);
    assert_eq!(game.walker("count"), 4.0);
    game.steps(1);
    assert_eq!(game.walker("count"), 14.0);
}

/// What the history has after the tick was made by the scripts before.
#[test]
fn a_step_forward_goes_on_with_a_saved_script() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.host.record_history(16);
    game.steps(6);
    game.host.rewind_to_tick(&mut game.world, 4).unwrap();
    game.save(&[("Game.hor", &counts(10))]).unwrap();
    let forward = |game: &mut Game| {
        game.host.step_forward(&mut game.world, DT, &TickInput::default()).unwrap();
        game.walker("count")
    };
    assert_eq!([(); 2].map(|()| forward(&mut game)), [14.0, 24.0]);
    // And going back to where it was saved doesn't take it away.
    game.host.rewind_to_tick(&mut game.world, 4).unwrap();
    game.steps(1);
    assert_eq!(game.walker("count"), 14.0);
}

/// What would have been with other scripts changes nothing in the game, so its history stays.
#[test]
fn a_preview_with_other_scripts_leaves_the_history() {
    let mut game = Game::new(&[("Game.hor", GAME)]);
    game.host.record_history(16);
    game.steps(10);
    game.host.rewind_to_tick(&mut game.world, 5).unwrap();
    let change = ReplayChange { scripts: vec![ScriptSource::new("Game.hor", counts(10))], ..ReplayChange::default() };
    game.host.preview_replay(&mut game.world, DT, game.hero, 3, &change).unwrap();
    game.host.step_forward(&mut game.world, DT, &TickInput::default()).unwrap();
    assert_eq!(game.walker("count"), 6.0);
    game.host.rewind_to_tick(&mut game.world, 9).unwrap();
    assert_eq!(game.walker("count"), 9.0);
}

#[test]
fn a_saved_script_repairs_a_game_that_stands_at_a_fault() {
    let fails = GAME.replace(COUNTS, "this.count += 1; this.late = 10 / (4 - this.count);");
    let mut game = Game::new(&[("Game.hor", &fails)]);
    game.host.record_history(16);
    game.steps(3);
    assert!(game.host.step(&mut game.world, DT, &TickInput::default()).is_err());
    let wrong = game.save_beside(&[("Game.hor", "behaviour {")]);
    assert!(matches!(&game.answers(1)[..], [(save, Some(_))] if *save == wrong));
    assert!(game.host.fault().is_some(), "it still stands there");
    let save = game.save_beside(&[("Game.hor", GAME)]);
    assert_eq!(game.answers(1), [(save, None)]);
    assert!(game.host.fault().is_none());
    game.steps(1);
    assert_eq!(game.walker("count"), 4.0);
}

/// For people: how long the game stands still for a script that is saved, and when the new one runs. With
/// `cargo test --release --test gameplay_reload -- --ignored --nocapture what_a_save_costs`.
#[test]
#[ignore = "it measures, and needs a quiet computer"]
fn what_a_save_costs() {
    let large = large();
    for (what, more) in [("small game", ""), ("3000 functions more", &*large)] {
        let mut game = Game::new(&[("Game.hor", GAME), ("Large.hor", more)]);
        game.steps(300);
        let mut plain = std::time::Duration::ZERO;
        for _ in 0..200 {
            let begun = std::time::Instant::now();
            game.steps(1);
            plain = plain.max(begun.elapsed());
        }
        let (mut arrives, mut longest) = (Vec::new(), Vec::new());
        for step in 0..12 {
            let saved = std::time::Instant::now();
            game.save_beside(&[("Game.hor", &counts(step))]);
            let mut worst = saved.elapsed();
            while game.host.take_reloaded().is_empty() {
                let begun = std::time::Instant::now();
                game.steps(1);
                worst = worst.max(begun.elapsed());
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            arrives.push(saved.elapsed());
            longest.push(worst);
        }
        arrives.sort();
        longest.sort();
        let ms = |time: std::time::Duration| time.as_secs_f64() * 1000.0;
        println!(
            "{what}: runs after {:.1} ms (at most {:.1}), the longest tick meanwhile {:.2} ms (at most {:.2}), without a save {:.2} ms",
            ms(arrives[6]), ms(arrives[11]), ms(longest[6]), ms(longest[11]), ms(plain)
        );
    }
}
