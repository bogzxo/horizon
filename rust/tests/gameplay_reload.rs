//! Scripts that are saved while their game runs. What the game holds stays, and what the new text adds is there.
#![cfg(feature = "scripting")]

use horizon::{
    gameplay::{GameplayHost, ScriptBinding, ScriptSource, TickInput},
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
        await wait(5fr);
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
    game.steps(1);
    assert_eq!(game.walker("count"), 4.0);
}
