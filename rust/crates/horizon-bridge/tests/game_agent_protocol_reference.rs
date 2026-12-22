//! Reference coverage for C# `GameAgentProtocolTests` gaps (evidence-driven).
//! No JSON-library behavior tests, no mocks of protocol code, no network/shell.

use std::sync::{Arc, Mutex};

use horizon_bridge::game_agent::{self, error_codes};
use horizon_bridge::json::{Map, Value, json};
use horizon_bridge::{
    Bridge2DSession, BridgeMessage, GameAgent, GameAgentCommand, GameAgentSceneStatus,
    GameAgentTarget, MemoryLink, decode_frame, encode_frame,
};

const NOW: i64 = 1_800_000_000_000;

struct RefAgent {
    commands: Vec<GameAgentCommand>,
    ran: Arc<Mutex<Vec<String>>>,
    status: Option<GameAgentSceneStatus>,
    fail_blank: bool,
}

fn obj(value: Value) -> Map<String, Value> { value.as_object().cloned().expect("object") }
fn target(paused: bool, generation: Option<i64>) -> GameAgentTarget<'static> {
    GameAgentTarget { scene_name: "Main", generation, paused, now_unix_ms: Some(NOW) }
}
fn req(command: &str, input: Value, generation: Option<i64>) -> Value {
    game_agent::request(9, command, &obj(input), generation, NOW)
}
impl GameAgent for RefAgent {
    fn commands(&self) -> &[GameAgentCommand] { &self.commands }
    fn scene_status(&self) -> Option<GameAgentSceneStatus> { self.status.clone() }
    fn execute(&mut self, command: &str, _input: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        self.ran.lock().unwrap().push(command.to_owned());
        if self.fail_blank { return Err("   ".into()); }
        Ok(obj(json!({"executed": command})))
    }
}
fn make_agent(status: Option<GameAgentSceneStatus>, fail_blank: bool) -> (RefAgent, Arc<Mutex<Vec<String>>>) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let schema = obj(json!({"type":"object","required":["id"],"additionalProperties":false,"properties":{"id":{"type":"string"}}}));
    (RefAgent {
        commands: vec![
            GameAgentCommand::new("state", "Read state").read_only(),
            GameAgentCommand::new("select", "Select").input_schema(schema),
        ],
        ran: Arc::clone(&ran), status, fail_blank,
    }, ran)
}
fn fails(reply: &Value, code: &str) {
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["errorCode"], code, "{reply}");
    let msg = reply["error"].as_str().unwrap_or("");
    assert!(!msg.trim().is_empty(), "error message must be non-empty: {reply}");
}
fn send(tool: &mut MemoryLink, request: Value) {
    tool.send(&BridgeMessage::Other(request)).unwrap();
}
fn result_of(tool: &mut MemoryLink) -> Value {
    match tool.try_read_message().unwrap().unwrap() {
        BridgeMessage::Other(v) => v,
        other => panic!("expected game_agent_result, got {other:?}"),
    }
}

#[test]
fn describe_status_transitions_and_clone_independence() {
    let (mut agent, _) = make_agent(Some(GameAgentSceneStatus { id: "studio".into(), changing: true, last_error: None }), false);
    let t = target(false, Some(5));
    let d1 = game_agent::dispatch(Some(&mut agent), &t, &req("describe", json!({}), None), 1);
    assert_eq!(d1["sceneStatus"]["changing"], true);
    let mut d1obj = d1.as_object().cloned().unwrap();
    if let Some(Value::Array(cmds)) = d1obj.get_mut("commands") {
        if let Some(Value::Object(c)) = cmds.get_mut(1) { c.insert("inputSchema".into(), json!({"mutated":true})); }
    }
    agent.status = Some(GameAgentSceneStatus { id: "studio".into(), changing: false, last_error: Some("removed".into()) });
    let d2 = game_agent::dispatch(Some(&mut agent), &t, &req("describe", json!({}), None), 2);
    assert_eq!(d2["sceneStatus"]["changing"], false);
    assert_eq!(d2["sceneStatus"]["lastError"], "removed");
    let schema = &d2["commands"][1]["inputSchema"];
    assert_eq!(schema["required"], json!(["id"]));
    assert!(schema.get("mutated").is_none());
}

#[test]
fn request_clones_input_and_preserves_wire_shape() {
    let mut input = obj(json!({"id":"courtyard","nested":{"x":1}}));
    let request = game_agent::request(7, "select", &input, Some(3), NOW);
    input.insert("id".into(), json!("mutated"));
    input.get_mut("nested").unwrap().as_object_mut().unwrap().insert("x".into(), json!(99));
    assert_eq!(request["type"], game_agent::REQUEST_TYPE);
    assert_eq!(request["requestId"], 7);
    assert_eq!(request["command"], "select");
    assert_eq!(request["generation"], 3);
    assert_eq!(request["input"]["id"], "courtyard");
    assert_eq!(request["input"]["nested"]["x"], 1);
    assert_eq!(request["expires"], NOW + game_agent::DEFAULT_EXPIRY_MS);
}

#[test]
fn null_request_malformed_expires_and_generation_are_rejected() {
    let (mut agent, ran) = make_agent(None, false);
    let t = target(false, Some(5));
    fails(&game_agent::dispatch(Some(&mut agent), &t, &Value::Null, 1), error_codes::INVALID_INPUT);

    for bad in [Value::Null, json!("9"), json!(true), json!({}), json!([])] {
        let mut r = req("state", json!({}), None);
        r.as_object_mut().unwrap().insert("expires".into(), bad);
        fails(&game_agent::dispatch(Some(&mut agent), &t, &r, 2), error_codes::INVALID_INPUT);
    }
    for bad in [json!(9.5), json!("9"), json!(true), json!([9]), json!({"value":9})] {
        let mut r = req("select", json!({"id":"x"}), Some(5));
        r.as_object_mut().unwrap().insert("generation".into(), bad);
        fails(&game_agent::dispatch(Some(&mut agent), &t, &r, 3), error_codes::INVALID_INPUT);
    }
    let mut missing_expires = req("state", json!({}), None);
    missing_expires.as_object_mut().unwrap().remove("expires");
    fails(&game_agent::dispatch(Some(&mut agent), &t, &missing_expires, 4), error_codes::INVALID_INPUT);
    assert!(ran.lock().unwrap().is_empty());
}

#[test]
fn stale_describe_and_null_or_wrong_type_rejected() {
    let (mut agent, ran) = make_agent(None, false);
    let t = target(false, Some(5));
    let mut stale = req("describe", json!({}), Some(4));
    fails(&game_agent::dispatch(Some(&mut agent), &t, &stale, 1), error_codes::STALE_GENERATION);
    stale["generation"] = json!(5);
    stale["type"] = Value::Null;
    fails(&game_agent::dispatch(Some(&mut agent), &t, &stale, 2), error_codes::INVALID_INPUT);
    stale["type"] = json!("control");
    fails(&game_agent::dispatch(Some(&mut agent), &t, &stale, 3), error_codes::INVALID_INPUT);
    assert!(ran.lock().unwrap().is_empty());
}

#[test]
fn blank_handler_error_message_is_normalized() {
    let (mut agent, ran) = make_agent(None, true);
    let t = target(false, Some(5));
    let reply = game_agent::dispatch(Some(&mut agent), &t, &req("select", json!({"id":"x"}), Some(5)), 1);
    fails(&reply, error_codes::HANDLER_ERROR);
    assert_eq!(reply["error"], "The game agent request failed.");
    assert_eq!(ran.lock().unwrap().as_slice(), ["select"]);
}

#[test]
fn session_wire_roundtrip_and_state_boundaries() {
    let (game, mut tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    let (agent, ran) = make_agent(Some(GameAgentSceneStatus { id: "Main".into(), changing: false, last_error: None }), false);
    session.set_game_agent(Box::new(agent));
    session.set_scene("Main", Some(1));
    session.set_unix_clock(|| NOW);

    // wire roundtrip: encode frame -> decode frame -> send through bridge
    let request = req("state", json!({}), None);
    let frame = encode_frame(&request).unwrap();
    let parsed = decode_frame(&frame).unwrap();
    send(&mut tool, parsed);
    session.dispatch().unwrap();
    let result = result_of(&mut tool);
    assert_eq!(result["ok"], true);
    assert_eq!(result["requestId"], 9);
    assert_eq!(ran.lock().unwrap().as_slice(), ["state"]);

    // stale after scene/generation change
    session.set_scene("Main", Some(2));
    send(&mut tool, req("select", json!({"id":"x"}), Some(1)));
    session.dispatch().unwrap();
    fails(&result_of(&mut tool), error_codes::STALE_GENERATION);

    // paused boundary
    session.set_paused(true);
    session.set_scene("Main", Some(3));
    send(&mut tool, req("select", json!({"id":"x"}), Some(3)));
    session.dispatch().unwrap();
    fails(&result_of(&mut tool), error_codes::PAUSED);
    assert_eq!(ran.lock().unwrap().as_slice(), ["state"]); // no new execution
}