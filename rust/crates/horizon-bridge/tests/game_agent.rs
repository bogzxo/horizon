//! The `game_agent` request and its `game_agent_result` answer: the checks of
//! `GameAgentProtocol.Dispatch` in the order C# makes them, then a session answering over a
//! link. The expected texts are the ones in `GameAgent.cs`.

use std::sync::{Arc, Mutex};

use horizon_bridge::game_agent::{self, error_codes, validate_schema};
use horizon_bridge::json::{Map, Value, json};
use horizon_bridge::{
    Bridge2DSession, BridgeMessage, GameAgent, GameAgentCommand, GameAgentSceneStatus,
    GameAgentTarget, MemoryLink, StateMessage,
};

const NOW: i64 = 1_800_000_000_000;

struct Agent {
    commands: Vec<GameAgentCommand>,
    ran: Arc<Mutex<Vec<String>>>,
    status: Option<GameAgentSceneStatus>,
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn agent() -> (Agent, Arc<Mutex<Vec<String>>>) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let move_schema = object(json!({
        "type": "object",
        "required": ["target"],
        "additionalProperties": false,
        "properties": {
            "target": {"type": "array", "minItems": 3, "maxItems": 3, "items": {"type": "number"}},
            "speed": {"type": "number", "minimum": 0, "exclusiveMaximum": 100},
            "mode": {"type": "string", "enum": ["walk", "run"]},
        },
    }));
    (
        Agent {
            commands: vec![
                GameAgentCommand::new("get_position", "Where the player is")
                    .arguments("")
                    .read_only(),
                GameAgentCommand::new("move", "Moves the player")
                    .arguments("target: [x,y,z]")
                    .input_schema(move_schema),
                GameAgentCommand::new("explode", "Always fails"),
            ],
            ran: Arc::clone(&ran),
            status: Some(GameAgentSceneStatus {
                id: "Main".into(),
                changing: false,
                last_error: None,
            }),
        },
        ran,
    )
}

impl GameAgent for Agent {
    fn commands(&self) -> &[GameAgentCommand] {
        &self.commands
    }
    fn scene_status(&self) -> Option<GameAgentSceneStatus> {
        self.status.clone()
    }
    fn execute(
        &mut self,
        command: &str,
        input: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        self.ran.lock().unwrap().push(command.to_owned());
        match command {
            "get_position" => Ok(object(json!({"x": 1, "y": 2}))),
            "move" => Ok(object(json!({"moved": input["target"].clone()}))),
            _ => Err("it blew up".into()),
        }
    }
}

fn target(paused: bool) -> GameAgentTarget<'static> {
    GameAgentTarget {
        scene_name: "Main",
        generation: Some(5),
        paused,
        now_unix_ms: Some(NOW),
    }
}

fn ask(request: Value) -> (Value, Vec<String>) {
    ask_with(request, false)
}

fn ask_with(request: Value, paused: bool) -> (Value, Vec<String>) {
    let (mut agent, ran) = agent();
    let reply = game_agent::dispatch(Some(&mut agent), &target(paused), &request, 9);
    let ran = ran.lock().unwrap().clone();
    (reply, ran)
}

fn req(command: &str, input: Value, generation: Option<i64>) -> Value {
    game_agent::request(9, command, &object(input), generation, NOW)
}

fn fails_with(reply: &Value, code: &str) {
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["errorCode"], code, "{reply}");
    assert!(!reply["error"].as_str().unwrap().is_empty());
}

#[test]
fn a_request_has_the_shape_the_editor_writes() {
    let request = req("move", json!({"a": 1}), Some(5));
    assert_eq!(request["type"], "game_agent");
    assert_eq!(request["requestId"], 9);
    assert_eq!(request["command"], "move");
    assert_eq!(request["input"], json!({"a": 1}));
    assert_eq!(request["generation"], 5);
    assert_eq!(request["expires"], NOW + 4000);
    // a request without a generation says so with null
    assert!(req("describe", json!({}), None)["generation"].is_null());
}

#[test]
fn every_answer_names_the_request_the_generation_and_the_scene() {
    let (reply, _) = ask(req("describe", json!({}), None));
    assert_eq!(reply["type"], "game_agent_result");
    assert_eq!(reply["requestId"], 9);
    assert_eq!(reply["generation"], 5);
    assert_eq!(reply["scene"], "Main");
    assert_eq!(reply["ok"], true);
}

#[test]
fn describe_lists_the_commands_and_the_scene_status() {
    let (reply, ran) = ask(req("describe", json!({}), None));
    let commands = reply["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 3);
    assert_eq!(commands[0]["name"], "get_position");
    assert_eq!(commands[0]["readOnly"], true);
    assert_eq!(commands[0]["input"], "");
    assert!(commands[0].get("inputSchema").is_none());
    assert_eq!(commands[1]["input"], "target: [x,y,z]");
    assert_eq!(commands[1]["readOnly"], false);
    assert_eq!(commands[1]["inputSchema"]["required"], json!(["target"]));
    assert_eq!(
        reply["sceneStatus"],
        json!({"id": "Main", "changing": false, "lastError": null})
    );
    assert!(ran.is_empty(), "describe runs nothing");
}

#[test]
fn describe_takes_no_input_and_no_agent_lists_nothing() {
    let (reply, _) = ask(req("describe", json!({"x": 1}), None));
    fails_with(&reply, error_codes::INVALID_INPUT);
    assert_eq!(reply["error"], "describe takes no input.");

    let none = game_agent::dispatch(None, &target(false), &req("describe", json!({}), None), 9);
    assert_eq!(none["ok"], true);
    assert_eq!(none["commands"], json!([]));
    assert!(none.get("sceneStatus").is_none());
    let unknown = game_agent::dispatch(None, &target(false), &req("move", json!({}), Some(5)), 9);
    fails_with(&unknown, error_codes::UNKNOWN_COMMAND);
}

#[test]
fn a_read_only_command_runs_without_a_generation_and_while_paused() {
    let (reply, ran) = ask_with(req("get_position", json!({}), None), true);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["result"], json!({"x": 1, "y": 2}));
    assert_eq!(ran, ["get_position"]);
}

#[test]
fn a_command_that_changes_the_scene_needs_the_generation_and_a_running_game() {
    let input = json!({"target": [1, 2, 3]});
    let (reply, ran) = ask(req("move", input.clone(), None));
    fails_with(&reply, error_codes::MISSING_GENERATION);
    assert_eq!(
        reply["error"],
        "Supply the generation returned by describe before changing a scene."
    );
    let (reply, _) = ask(req("move", input.clone(), Some(4)));
    fails_with(&reply, error_codes::STALE_GENERATION);
    assert_eq!(
        reply["error"],
        "The active scene changed. Call describe again."
    );
    let (reply, _) = ask_with(req("move", input.clone(), Some(5)), true);
    fails_with(&reply, error_codes::PAUSED);
    assert!(ran.is_empty());
    let (reply, ran) = ask(req("move", input, Some(5)));
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["result"], json!({"moved": [1, 2, 3]}));
    assert_eq!(ran, ["move"]);
}

#[test]
fn an_unknown_generation_is_stale_even_for_a_read_only_command() {
    let unknown_scene = GameAgentTarget {
        generation: None,
        ..target(false)
    };
    let (mut agent, _) = agent();
    let reply = game_agent::dispatch(
        Some(&mut agent),
        &unknown_scene,
        &req("get_position", json!({}), Some(5)),
        9,
    );
    fails_with(&reply, error_codes::STALE_GENERATION);
    assert!(reply["generation"].is_null());
    // and a change needs a generation the game has
    let reply = game_agent::dispatch(
        Some(&mut agent),
        &unknown_scene,
        &req("move", json!({"target": [1, 2, 3]}), None),
        9,
    );
    fails_with(&reply, error_codes::MISSING_GENERATION);
}

#[test]
fn an_unknown_command_names_describe() {
    let (reply, _) = ask(req("nothing", json!({}), Some(5)));
    fails_with(&reply, error_codes::UNKNOWN_COMMAND);
    assert_eq!(
        reply["error"],
        "Unknown command for this scene. Call describe."
    );
}

#[test]
fn a_handler_that_fails_gives_its_text_and_nothing_else_changes() {
    let (reply, ran) = ask(req("explode", json!({}), Some(5)));
    fails_with(&reply, error_codes::HANDLER_ERROR);
    assert_eq!(reply["error"], "it blew up");
    assert!(reply.get("result").is_none());
    assert_eq!(ran, ["explode"]);
}

#[test]
fn an_expired_request_is_refused_before_anything_else_is_looked_at() {
    let mut request = req("move", json!({"target": [1, 2, 3]}), Some(5));
    request["expires"] = json!(NOW);
    let (reply, ran) = ask(request.clone());
    fails_with(&reply, error_codes::EXPIRED);
    assert!(ran.is_empty());
    request["expires"] = json!(NOW + 1);
    assert_eq!(ask(request).0["ok"], true);
}

#[test]
fn a_host_with_no_clock_does_not_check_expiry() {
    let (mut agent, _) = agent();
    let mut request = req("get_position", json!({}), None);
    request["expires"] = json!(1);
    let no_clock = GameAgentTarget {
        now_unix_ms: None,
        ..target(false)
    };
    assert_eq!(
        game_agent::dispatch(Some(&mut agent), &no_clock, &request, 9)["ok"],
        true
    );
}

#[test]
fn expires_must_be_a_whole_number() {
    for expires in [
        json!(1.5),
        json!("1"),
        json!(null),
        json!(4000.0),
        json!(true),
    ] {
        let mut request = req("get_position", json!({}), None);
        request["expires"] = expires.clone();
        let (reply, _) = ask(request);
        fails_with(&reply, error_codes::INVALID_INPUT);
        assert_eq!(
            reply["error"], "Request expires must be an integer Unix timestamp in milliseconds.",
            "{expires}"
        );
    }
    let mut request = req("get_position", json!({}), None);
    request.as_object_mut().unwrap().remove("expires");
    fails_with(&ask(request).0, error_codes::INVALID_INPUT);
}

#[test]
fn the_type_command_input_and_generation_are_checked_strictly() {
    let bad = |edit: &dyn Fn(&mut Value)| {
        let mut request = req("get_position", json!({}), None);
        edit(&mut request);
        ask(request).0
    };
    let wrong_type = bad(&|r| r["type"] = json!("other"));
    fails_with(&wrong_type, error_codes::INVALID_INPUT);
    assert_eq!(wrong_type["error"], "Request type must be 'game_agent'.");
    fails_with(
        &bad(&|r| r["type"] = json!(null)),
        error_codes::INVALID_INPUT,
    );
    // a request that says no type at all is taken as one, as C# does
    assert_eq!(
        bad(&|r| {
            r.as_object_mut().unwrap().remove("type");
        })["ok"],
        true
    );

    for command in [
        json!(""),
        json!(5),
        json!("two words"),
        json!("tab\t"),
        json!("x".repeat(65)),
        json!("ctl\u{1}"),
    ] {
        let reply = bad(&|r| r["command"] = command.clone());
        fails_with(&reply, error_codes::INVALID_INPUT);
        assert_eq!(
            reply["error"], "Supply a valid command name (1 to 64 non-whitespace characters).",
            "{command}"
        );
    }
    assert_eq!(
        bad(&|r| r["command"] = json!("x".repeat(64)))["errorCode"],
        "unknown_command"
    );

    for input in [json!([]), json!("x"), json!(null)] {
        let reply = bad(&|r| r["input"] = input.clone());
        fails_with(&reply, error_codes::INVALID_INPUT);
        assert_eq!(reply["error"], "Supply an input object.");
    }
    for generation in [json!(5.5), json!("5"), json!(true), json!(5.0)] {
        let reply = bad(&|r| r["generation"] = generation.clone());
        fails_with(&reply, error_codes::INVALID_INPUT);
        assert_eq!(
            reply["error"], "Generation must be an integer.",
            "{generation}"
        );
    }
    // null means no generation
    assert_eq!(bad(&|r| r["generation"] = json!(null))["ok"], true);
}

#[test]
fn a_command_name_counts_utf16_units() {
    // 33 astral characters are 66 UTF-16 units, over the 64 allowed
    let name: String = std::iter::repeat_n('\u{1F600}', 33).collect();
    let (reply, _) = ask(req(&name, json!({}), Some(5)));
    fails_with(&reply, error_codes::INVALID_INPUT);
    let name: String = std::iter::repeat_n('\u{1F600}', 32).collect();
    let (reply, _) = ask(req(&name, json!({}), Some(5)));
    fails_with(&reply, error_codes::UNKNOWN_COMMAND);
}

#[test]
fn nested_input_over_the_limits_is_too_large() {
    // depth: the request is level 0, the input level 1, the limit is 16 levels of input
    let mut deep = json!(1);
    for _ in 0..30 {
        deep = json!([deep]);
    }
    let (reply, ran) = ask(req("get_position", json!({"deep": deep}), None));
    fails_with(&reply, error_codes::REQUEST_TOO_LARGE);
    assert_eq!(
        reply["error"],
        "Request exceeds maximum nesting depth (16)."
    );
    assert!(ran.is_empty());

    let items: Vec<Value> = (0..1100).map(Value::from).collect();
    let (reply, _) = ask(req("get_position", json!({"items": items}), None));
    fails_with(&reply, error_codes::REQUEST_TOO_LARGE);
    assert_eq!(reply["error"], "Request exceeds maximum node count (1024).");

    let (reply, _) = ask(req(
        "get_position",
        json!({"text": "x".repeat(70_000)}),
        None,
    ));
    fails_with(&reply, error_codes::REQUEST_TOO_LARGE);
    assert_eq!(
        reply["error"],
        "Request exceeds maximum size (65536 bytes)."
    );
}

#[test]
fn the_size_limit_counts_what_the_editor_writes_not_what_it_sent() {
    // 12,000 quotes are 12,000 characters in the text but six bytes each when written, 72,000
    let escaped = "\"".repeat(12_000);
    let (reply, _) = ask(req("get_position", json!({"text": escaped}), None));
    fails_with(&reply, error_codes::REQUEST_TOO_LARGE);
    // the same number of plain characters is small enough
    let plain = "a".repeat(12_000);
    assert_eq!(
        ask(req("get_position", json!({"text": plain}), None)).0["ok"],
        true
    );
}

#[test]
fn the_schema_of_a_command_checks_the_input_before_it_runs() {
    let cases = [
        (json!({}), "Missing required property 'target' at input."),
        (
            json!({"target": [1, 2]}),
            "input.target must contain at least 3 items.",
        ),
        (
            json!({"target": [1, 2, 3, 4]}),
            "input.target must contain at most 3 items.",
        ),
        (
            json!({"target": [1, "b", 3]}),
            "input.target[1] must be of type 'number'.",
        ),
        (
            json!({"target": [1, 2, 3], "speed": -1}),
            "input.speed must be >= 0.",
        ),
        (
            json!({"target": [1, 2, 3], "speed": 100}),
            "input.speed must be < 100.",
        ),
        (
            json!({"target": [1, 2, 3], "mode": "fly"}),
            "input.mode must be one of the allowed values.",
        ),
        (
            json!({"target": [1, 2, 3], "extra": 1}),
            "Unexpected property 'extra' at input.",
        ),
    ];
    for (input, message) in cases {
        let (reply, ran) = ask(req("move", input.clone(), Some(5)));
        fails_with(&reply, error_codes::INVALID_INPUT);
        assert_eq!(reply["error"], message, "{input}");
        assert!(ran.is_empty());
    }
    let (reply, _) = ask(req(
        "move",
        json!({"target": [1, 2, 3], "speed": 12.5, "mode": "run"}),
        Some(5),
    ));
    assert_eq!(reply["ok"], true);
}

fn check(value: Value, schema: Value) -> Option<String> {
    validate_schema(&value, &object(schema), "v", 0)
}

#[test]
fn schema_types_are_strict() {
    assert_eq!(
        check(json!(5.0), json!({"type": "integer"})).as_deref(),
        Some("v must be of type 'integer'.")
    );
    assert_eq!(check(json!(5), json!({"type": "integer"})), None);
    assert_eq!(check(json!(5), json!({"type": "number"})), None);
    assert_eq!(
        check(json!("5"), json!({"type": "number"})).as_deref(),
        Some("v must be of type 'number'.")
    );
    assert_eq!(check(json!(null), json!({"type": "null"})), None);
    assert_eq!(
        check(json!(1), json!({"type": "boolean"})).as_deref(),
        Some("v must be of type 'boolean'.")
    );
    assert_eq!(check(json!([]), json!({"type": "array"})), None);
    assert_eq!(check(json!({}), json!({"type": "object"})), None);
    assert_eq!(
        check(json!(1), json!({"type": "whatever"})),
        None,
        "an unknown type matches"
    );
    assert_eq!(
        check(json!(1), json!({"type": ["string", "integer"]})),
        None
    );
    assert_eq!(
        check(json!(true), json!({"type": ["string", "integer"]})).as_deref(),
        Some("v does not match any allowed schema type.")
    );
}

#[test]
fn schema_strings_and_numbers_have_bounds() {
    let text = json!({"minLength": 2, "maxLength": 3});
    assert_eq!(
        check(json!("a"), text.clone()).as_deref(),
        Some("v must be at least 2 characters.")
    );
    assert_eq!(
        check(json!("abcd"), text.clone()).as_deref(),
        Some("v must be at most 3 characters.")
    );
    assert_eq!(check(json!("abc"), text.clone()), None);
    // length is in UTF-16 units, one astral character is two
    assert_eq!(
        check(json!("\u{1F600}\u{1F600}"), text).as_deref(),
        Some("v must be at most 3 characters.")
    );

    assert_eq!(
        check(json!(1.5), json!({"minimum": 2})).as_deref(),
        Some("v must be >= 2.")
    );
    assert_eq!(check(json!(2), json!({"minimum": 1.5})), None);
    assert_eq!(
        check(json!(1), json!({"minimum": 1.5})).as_deref(),
        Some("v must be >= 1.5.")
    );
    assert_eq!(
        check(json!(3), json!({"exclusiveMinimum": 3})).as_deref(),
        Some("v must be > 3.")
    );
    assert_eq!(
        check(json!(3), json!({"maximum": 3, "exclusiveMaximum": 4})),
        None
    );
    assert_eq!(
        check(json!(4), json!({"maximum": 3})).as_deref(),
        Some("v must be <= 3.")
    );
}

#[test]
fn schema_enum_equality_is_by_value() {
    assert_eq!(check(json!(1), json!({"enum": [1.0, 2]})), None);
    assert_eq!(
        check(
            json!({"a": [1, 2], "b": 3}),
            json!({"enum": [{"b": 3, "a": [1, 2]}]})
        ),
        None
    );
    assert!(check(json!("x"), json!({"enum": ["y"]})).is_some());
}

#[test]
fn schema_objects_check_members_and_extra_members() {
    let schema = json!({
        "minProperties": 1,
        "properties": {"a": {"type": "integer"}},
        "additionalProperties": {"type": "string"},
    });
    assert_eq!(
        check(json!({}), schema.clone()).as_deref(),
        Some("v needs at least 1 properties.")
    );
    assert_eq!(check(json!({"a": 1, "b": "x"}), schema.clone()), None);
    assert_eq!(
        check(json!({"a": 1, "b": 2}), schema.clone()).as_deref(),
        Some("v.b must be of type 'string'.")
    );
    assert_eq!(
        check(json!({"a": "no"}), schema).as_deref(),
        Some("v.a must be of type 'integer'.")
    );
}

#[test]
fn a_schema_nested_past_the_limit_is_refused() {
    let mut value = json!(1);
    let mut schema = json!({"type": "integer"});
    for _ in 0..20 {
        value = json!([value]);
        schema = json!({"type": "array", "items": schema});
    }
    let error = check(value, schema).expect("too deep");
    assert!(
        error.contains("exceeds maximum nesting depth (16)"),
        "{error}"
    );
}

// A session over a link

fn session() -> (Bridge2DSession, MemoryLink, Arc<Mutex<Vec<String>>>) {
    let (game, tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    session.set_unix_clock(|| NOW);
    let (agent, ran) = agent();
    session.set_game_agent(Box::new(agent));
    (session, tool, ran)
}

fn result_of(tool: &mut MemoryLink) -> Value {
    match tool.try_read_message().unwrap() {
        Some(BridgeMessage::Other(value)) => value,
        other => panic!("{other:?}"),
    }
}

fn state(paused: bool, generation: Option<i64>) -> StateMessage {
    StateMessage {
        paused,
        time_scale: 1.0,
        scene_name: "Main".into(),
        muted: false,
        scene_generation: generation,
        agent_command_count: Some(3),
    }
}

fn send(tool: &mut MemoryLink, request: Value) {
    tool.send(&BridgeMessage::Other(request)).unwrap();
}

#[test]
fn a_session_answers_describe_and_runs_commands_for_the_scene_it_was_told() {
    let (mut session, mut tool, ran) = session();
    session.send_state(state(false, Some(5))).unwrap();
    tool.try_read_message().unwrap();

    send(&mut tool, req("describe", json!({}), None));
    session.dispatch().unwrap();
    let reply = result_of(&mut tool);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["generation"], 5);
    assert_eq!(reply["commands"].as_array().unwrap().len(), 3);

    send(
        &mut tool,
        req("move", json!({"target": [1, 2, 3]}), Some(5)),
    );
    session.dispatch().unwrap();
    assert_eq!(result_of(&mut tool)["result"], json!({"moved": [1, 2, 3]}));
    assert_eq!(*ran.lock().unwrap(), ["move"]);
}

#[test]
fn a_new_scene_makes_the_old_generation_stale() {
    let (mut session, mut tool, _) = session();
    session.set_scene("Main", Some(5));
    session.set_scene("Level2", Some(6));
    send(
        &mut tool,
        req("move", json!({"target": [1, 2, 3]}), Some(5)),
    );
    session.dispatch().unwrap();
    let reply = result_of(&mut tool);
    fails_with(&reply, error_codes::STALE_GENERATION);
    assert_eq!(reply["scene"], "Level2");
    assert_eq!(reply["generation"], 6);
}

#[test]
fn a_paused_game_refuses_changes_and_a_resume_lets_them_through() {
    let (mut session, mut tool, _) = session();
    session.send_state(state(true, Some(5))).unwrap();
    tool.try_read_message().unwrap();
    assert!(session.paused());
    send(
        &mut tool,
        req("move", json!({"target": [1, 2, 3]}), Some(5)),
    );
    session.dispatch().unwrap();
    fails_with(&result_of(&mut tool), error_codes::PAUSED);

    session.set_paused(false);
    send(
        &mut tool,
        req("move", json!({"target": [1, 2, 3]}), Some(5)),
    );
    session.dispatch().unwrap();
    assert_eq!(result_of(&mut tool)["ok"], true);
}

#[test]
fn a_request_with_no_request_id_is_not_answered_and_others_are() {
    let (mut session, mut tool, _) = session();
    let mut request = req("describe", json!({}), None);
    request.as_object_mut().unwrap().remove("requestId");
    send(&mut tool, request);
    // the id may be written as a double, C# reads it with TryGetInt64
    let mut request = req("describe", json!({}), None);
    request["requestId"] = json!(12.0);
    send(&mut tool, request);
    let handled = session.dispatch().unwrap();
    assert_eq!(handled.len(), 1);
    assert_eq!(result_of(&mut tool)["requestId"], 12);
    assert!(tool.try_read_message().unwrap().is_none());
}

#[test]
fn a_session_without_an_agent_describes_nothing() {
    let (game, mut tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    session.set_unix_clock(|| NOW);
    assert!(!session.has_game_agent());
    send(&mut tool, req("describe", json!({}), None));
    session.dispatch().unwrap();
    assert_eq!(result_of(&mut tool)["commands"], json!([]));
    session.set_game_agent(Box::new(agent().0));
    assert!(session.has_game_agent());
    session.clear_game_agent();
    assert!(!session.has_game_agent());
}

#[test]
fn a_result_too_large_for_a_frame_is_answered_with_a_failure_not_a_dead_connection() {
    struct Big;
    impl GameAgent for Big {
        fn commands(&self) -> &[GameAgentCommand] {
            static COMMANDS: std::sync::OnceLock<Vec<GameAgentCommand>> =
                std::sync::OnceLock::new();
            COMMANDS.get_or_init(|| vec![GameAgentCommand::new("big", "").read_only()])
        }
        fn execute(
            &mut self,
            _: &str,
            _: &Map<String, Value>,
        ) -> Result<Map<String, Value>, String> {
            Ok(object(
                json!({"blob": "x".repeat(horizon_bridge::MAX_FRAME_BYTES)}),
            ))
        }
    }
    let (game, mut tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    session.set_unix_clock(|| NOW);
    session.set_game_agent(Box::new(Big));
    send(&mut tool, req("big", json!({}), None));
    session.dispatch().unwrap();
    let reply = result_of(&mut tool);
    fails_with(&reply, error_codes::HANDLER_ERROR);
    assert!(session.is_connected());
}

#[test]
fn a_stop_from_the_tool_or_a_refused_hello_is_remembered_until_reconnect() {
    let (mut session, mut tool, _) = session();
    assert!(!session.stop_requested());
    tool.send(&BridgeMessage::HelloAck(horizon_bridge::HelloAck {
        protocol_version: 1,
        accepted: false,
        width: None,
        height: None,
        scale: None,
        transport: None,
        hdr: None,
    }))
    .unwrap();
    session.poll().unwrap();
    assert!(session.stop_requested());

    let (game, _tool2) = MemoryLink::pair();
    session
        .reconnect(
            game,
            &horizon_bridge::HelloMessage {
                protocol_version: 1,
                pid: 1,
                process_name: "G".into(),
                scene_name: "S".into(),
                width: 1,
                height: 1,
                external_memory_kind: None,
                hdr: None,
                debugger: None,
                word: None,
            },
        )
        .unwrap();
    assert!(!session.stop_requested());
}

fn drain_states(tool: &mut MemoryLink) -> Vec<StateMessage> {
    let mut states = Vec::new();
    while let Some(message) = tool.try_read_message().unwrap() {
        if let BridgeMessage::State(state) = message {
            states.push(state);
        }
    }
    states
}

fn frame(session: &mut Bridge2DSession) {
    session
        .publish_cpu_frame(2, 2, &[0u8; 16], 1, 16.0, 60.0)
        .unwrap();
}

#[test]
fn a_scene_change_is_announced_with_the_next_frame_once() {
    let (mut session, mut tool, _) = session();
    // nothing is announced before the game said its state once
    session.set_scene("Main", Some(5));
    frame(&mut session);
    assert!(drain_states(&mut tool).is_empty());

    session.send_state(state(false, Some(5))).unwrap();
    assert_eq!(drain_states(&mut tool)[0].agent_command_count, Some(3));
    frame(&mut session);
    assert!(
        drain_states(&mut tool).is_empty(),
        "nothing changed, nothing is said"
    );

    session.set_scene("Level2", Some(6));
    frame(&mut session);
    let states = drain_states(&mut tool);
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].scene_name, "Level2");
    assert_eq!(states[0].scene_generation, Some(6));
    assert_eq!(
        states[0].agent_command_count,
        Some(3),
        "the agent's command count"
    );
    assert_eq!(
        states[0].time_scale, 1.0,
        "the rest of the state is the last one sent"
    );
    frame(&mut session);
    assert!(drain_states(&mut tool).is_empty());

    // the command count follows the agent: no agent, no count (`AgentCommandCount` is null in
    // `HorizonBridgeAgent.cs` when the scene has none), and that is said once, not every frame
    session.clear_game_agent();
    frame(&mut session);
    let states = drain_states(&mut tool);
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].agent_command_count, None);
    frame(&mut session);
    assert!(drain_states(&mut tool).is_empty());
}

#[test]
fn a_host_without_an_agent_is_not_told_its_state_again_with_every_frame() {
    // `GameEngine` sends a generation and no count, and sets no agent
    let (mut session, mut tool, _) = session();
    session.clear_game_agent();
    session
        .send_state(StateMessage {
            agent_command_count: None,
            ..state(false, Some(5))
        })
        .unwrap();
    drain_states(&mut tool);
    for _ in 0..3 {
        frame(&mut session);
    }
    assert!(drain_states(&mut tool).is_empty());
}

#[test]
fn a_scene_with_no_generation_reports_no_command_count() {
    let (mut session, mut tool, _) = session();
    session
        .send_state(StateMessage {
            agent_command_count: None,
            ..state(false, None)
        })
        .unwrap();
    drain_states(&mut tool);
    frame(&mut session);
    assert!(drain_states(&mut tool).is_empty());
}

#[test]
fn a_new_connection_is_told_the_scene_with_its_first_frame() {
    let (mut session, _old, _) = session();
    session.send_state(state(false, Some(5))).unwrap();
    let (game, mut tool) = MemoryLink::pair();
    session
        .reconnect(
            game,
            &horizon_bridge::HelloMessage {
                protocol_version: 1,
                pid: 1,
                process_name: "G".into(),
                scene_name: "Main".into(),
                width: 1,
                height: 1,
                external_memory_kind: None,
                hdr: None,
                debugger: None,
                word: None,
            },
        )
        .unwrap();
    frame(&mut session);
    let states = drain_states(&mut tool);
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].scene_generation, Some(5));
}
