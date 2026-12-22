//! The commands a scene offers an editor over the bridge: `GameAgent.cs`
//! (`IGameAgent`, `GameAgentCommand`, `GameAgentErrorCodes`, `GameAgentProtocol`).
//!
//! A `game_agent` request names a command and carries a JSON input. It is checked the way
//! `GameAgentProtocol.Dispatch` checks it (size and depth limits, expiry, a generation that
//! names the scene the editor looked at, the command's schema) before the scene is asked to do
//! anything, and the answer is a `game_agent_result` message. There is no type lookup and no
//! script evaluation, only the commands the scene lists.
//!
//! Everything here is plain data and functions, safe on every target. The clock is given by the
//! caller because a browser has none to read here.

use serde_json::{Map, Value};

/// Type of the request message (`GameAgentProtocol.RequestType`).
pub const REQUEST_TYPE: &str = "game_agent";
/// Type of the answer (`GameAgentProtocol.ResultType`).
pub const RESULT_TYPE: &str = "game_agent_result";
/// How long a request made by [`request`] stays valid, in milliseconds.
pub const DEFAULT_EXPIRY_MS: i64 = 4000;
/// Longest command name, in UTF-16 units as in C#.
pub const MAX_COMMAND_NAME_LENGTH: usize = 64;
/// Largest request, as the editor's JSON writer would write it.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Deepest nesting of an input and of a schema.
pub const MAX_INPUT_DEPTH: usize = 16;
/// Most values in a request.
pub const MAX_INPUT_NODES: usize = 1024;

/// Stable machine-readable codes in `errorCode` (`GameAgentErrorCodes`).
pub mod error_codes {
    pub const EXPIRED: &str = "expired";
    pub const INVALID_INPUT: &str = "invalid_input";
    pub const REQUEST_TOO_LARGE: &str = "request_too_large";
    pub const MISSING_GENERATION: &str = "missing_generation";
    pub const STALE_GENERATION: &str = "stale_generation";
    pub const UNKNOWN_COMMAND: &str = "unknown_command";
    pub const PAUSED: &str = "paused";
    pub const HANDLER_ERROR: &str = "handler_error";
}

/// One command a scene offers (`GameAgentCommand`).
#[derive(Debug, Clone, PartialEq)]
pub struct GameAgentCommand {
    pub name: String,
    pub description: String,
    /// A short signature such as `target: [x,y,z]`, shown by `describe`.
    pub arguments: String,
    /// A command that does not change the scene may run without a generation and while paused.
    pub read_only: bool,
    /// A JSON Schema subset the input is checked against before the command runs.
    pub input_schema: Option<Map<String, Value>>,
}

impl GameAgentCommand {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            arguments: String::new(),
            read_only: false,
            input_schema: None,
        }
    }
    pub fn arguments(mut self, arguments: impl Into<String>) -> Self {
        self.arguments = arguments.into();
        self
    }
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    pub fn input_schema(mut self, schema: Map<String, Value>) -> Self {
        self.input_schema = Some(schema);
        self
    }
}

/// Which scene is active and why a queued replacement failed (`GameAgentSceneStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameAgentSceneStatus {
    pub id: String,
    pub changing: bool,
    pub last_error: Option<String>,
}

/// A scene that offers commands to the editor (`IGameAgent`). Handlers run where the session
/// is polled. Check the whole input before changing anything.
pub trait GameAgent {
    fn commands(&self) -> &[GameAgentCommand];
    /// Catalog-aware games say which selection is active.
    fn scene_status(&self) -> Option<GameAgentSceneStatus> {
        None
    }
    /// Runs a command the scene listed. An `Err` becomes a `handler_error` answer with its text.
    fn execute(
        &mut self,
        command: &str,
        input: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String>;
}

/// What a request is checked against (`IBridgeTarget`).
#[derive(Debug, Clone, Copy)]
pub struct GameAgentTarget<'a> {
    pub scene_name: &'a str,
    /// Changes whenever the active scene is replaced. `None` when the game does not know.
    pub generation: Option<i64>,
    pub paused: bool,
    /// The time now, Unix milliseconds. `None` skips the expiry check, for a host with no clock.
    pub now_unix_ms: Option<i64>,
}

/// Builds a request as the editor does (`GameAgentProtocol.Request`).
pub fn request(
    request_id: i64,
    command: &str,
    input: &Map<String, Value>,
    generation: Option<i64>,
    now_unix_ms: i64,
) -> Value {
    serde_json::json!({
        "type": REQUEST_TYPE,
        "requestId": request_id,
        "command": command,
        "input": Value::Object(input.clone()),
        "generation": generation,
        "expires": now_unix_ms.saturating_add(DEFAULT_EXPIRY_MS),
    })
}

/// A failed answer with the fields every answer has.
pub fn failure_reply(
    target: &GameAgentTarget<'_>,
    request_id: i64,
    error_code: &str,
    message: &str,
) -> Value {
    let mut reply = base_reply(target, request_id);
    fail(&mut reply, error_code, message)
}

fn base_reply(target: &GameAgentTarget<'_>, request_id: i64) -> Map<String, Value> {
    let mut reply = Map::new();
    reply.insert("type".into(), RESULT_TYPE.into());
    reply.insert("requestId".into(), request_id.into());
    reply.insert(
        "generation".into(),
        target.generation.map_or(Value::Null, Value::from),
    );
    reply.insert("scene".into(), target.scene_name.into());
    reply.insert("ok".into(), false.into());
    reply
}

fn fail(reply: &mut Map<String, Value>, error_code: &str, message: &str) -> Value {
    reply.insert("errorCode".into(), error_code.into());
    let message = if message.trim().is_empty() {
        "The game agent request failed."
    } else {
        message
    };
    reply.insert("error".into(), message.into());
    Value::Object(std::mem::take(reply))
}

/// Checks a `game_agent` request and answers it (`GameAgentProtocol.Dispatch`).
///
/// `request_id` is the request's own `requestId`, a request without one is not answered by the
/// caller. With no agent, `describe` lists no commands and every other command is unknown.
pub fn dispatch(
    agent: Option<&mut dyn GameAgent>,
    target: &GameAgentTarget<'_>,
    request: &Value,
    request_id: i64,
) -> Value {
    let mut reply = base_reply(target, request_id);

    let Some(obj) = request.as_object() else {
        return fail(
            &mut reply,
            error_codes::INVALID_INPUT,
            "Request must be a JSON object.",
        );
    };
    if let Some((code, message)) = validate_request_limits(request) {
        return fail(&mut reply, code, &message);
    }
    if let Some(type_node) = obj.get("type") {
        if strict_string(type_node) != Some(REQUEST_TYPE) {
            return fail(
                &mut reply,
                error_codes::INVALID_INPUT,
                &format!("Request type must be '{REQUEST_TYPE}'."),
            );
        }
    }
    let Some(expiry) = obj.get("expires").and_then(strict_i64) else {
        return fail(
            &mut reply,
            error_codes::INVALID_INPUT,
            "Request expires must be an integer Unix timestamp in milliseconds.",
        );
    };
    if target.now_unix_ms.is_some_and(|now| expiry <= now) {
        return fail(
            &mut reply,
            error_codes::EXPIRED,
            "The request expired before the game update. Read the current state and retry.",
        );
    }
    let command = match obj.get("command").and_then(strict_string) {
        Some(command) if is_valid_command_name(command) => command,
        _ => {
            return fail(
                &mut reply,
                error_codes::INVALID_INPUT,
                &format!(
                    "Supply a valid command name (1 to {MAX_COMMAND_NAME_LENGTH} non-whitespace characters)."
                ),
            );
        }
    };
    let Some(input) = obj.get("input").and_then(Value::as_object) else {
        return fail(
            &mut reply,
            error_codes::INVALID_INPUT,
            "Supply an input object.",
        );
    };
    let has_generation = obj.get("generation").is_some_and(|v| !v.is_null());
    if has_generation {
        let Some(expected) = obj.get("generation").and_then(strict_i64) else {
            return fail(
                &mut reply,
                error_codes::INVALID_INPUT,
                "Generation must be an integer.",
            );
        };
        if Some(expected) != target.generation {
            return fail(
                &mut reply,
                error_codes::STALE_GENERATION,
                "The active scene changed. Call describe again.",
            );
        }
    }

    if command == "describe" {
        if !input.is_empty() {
            return fail(
                &mut reply,
                error_codes::INVALID_INPUT,
                "describe takes no input.",
            );
        }
        let mut commands = Vec::new();
        if let Some(agent) = agent.as_deref() {
            for item in agent.commands() {
                let mut entry = Map::new();
                entry.insert("name".into(), item.name.clone().into());
                entry.insert("description".into(), item.description.clone().into());
                entry.insert("input".into(), item.arguments.clone().into());
                entry.insert("readOnly".into(), item.read_only.into());
                if let Some(schema) = &item.input_schema {
                    entry.insert("inputSchema".into(), Value::Object(schema.clone()));
                }
                commands.push(Value::Object(entry));
            }
            if let Some(status) = agent.scene_status() {
                let mut entry = Map::new();
                entry.insert("id".into(), status.id.into());
                entry.insert("changing".into(), status.changing.into());
                entry.insert(
                    "lastError".into(),
                    status.last_error.map_or(Value::Null, Value::from),
                );
                reply.insert("sceneStatus".into(), Value::Object(entry));
            }
        }
        reply.insert("commands".into(), Value::Array(commands));
    } else {
        let descriptor = agent
            .as_deref()
            .and_then(|a| a.commands().iter().find(|item| item.name == command))
            .map(|item| (item.read_only, item.input_schema.clone()));
        let (Some(agent), Some((read_only, schema))) = (agent, descriptor) else {
            return fail(
                &mut reply,
                error_codes::UNKNOWN_COMMAND,
                "Unknown command for this scene. Call describe.",
            );
        };
        if !read_only && (target.generation.is_none() || !has_generation) {
            return fail(
                &mut reply,
                error_codes::MISSING_GENERATION,
                "Supply the generation returned by describe before changing a scene.",
            );
        }
        if !read_only && target.paused {
            return fail(
                &mut reply,
                error_codes::PAUSED,
                "Resume the game before changing its state.",
            );
        }
        if let Some(schema) = &schema {
            if let Some(error) = validate_schema(&Value::Object(input.clone()), schema, "input", 0)
            {
                return fail(&mut reply, error_codes::INVALID_INPUT, &error);
            }
        }
        match agent.execute(command, input) {
            Ok(result) => {
                reply.insert("result".into(), Value::Object(result));
            }
            Err(message) => return fail(&mut reply, error_codes::HANDLER_ERROR, &message),
        }
    }

    reply.insert("ok".into(), true.into());
    Value::Object(reply)
}

/// A command name is 1 to 64 UTF-16 units with no whitespace or control character.
fn is_valid_command_name(command: &str) -> bool {
    let length = command.encode_utf16().count();
    length != 0
        && length <= MAX_COMMAND_NAME_LENGTH
        && !command.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The size, node and depth limits (`ValidateRequestLimits`). The byte count is checked in two
/// steps as there: a cheap lower bound while walking, then the size of the written JSON.
fn validate_request_limits(request: &Value) -> Option<(&'static str, String)> {
    let too_large = || {
        (
            error_codes::REQUEST_TOO_LARGE,
            format!("Request exceeds maximum size ({MAX_REQUEST_BYTES} bytes)."),
        )
    };
    let too_many = || {
        (
            error_codes::REQUEST_TOO_LARGE,
            format!("Request exceeds maximum node count ({MAX_INPUT_NODES})."),
        )
    };
    let mut stack: Vec<(&Value, usize)> = vec![(request, 0)];
    let mut nodes = 0usize;
    let mut lower_bound = 0usize;

    while let Some((node, depth)) = stack.pop() {
        nodes += 1;
        if nodes > MAX_INPUT_NODES {
            return Some(too_many());
        }
        if depth > MAX_INPUT_DEPTH + 1 {
            return Some((
                error_codes::REQUEST_TOO_LARGE,
                format!("Request exceeds maximum nesting depth ({MAX_INPUT_DEPTH})."),
            ));
        }
        match node {
            Value::Object(map) => {
                lower_bound += 2;
                if lower_bound > MAX_REQUEST_BYTES {
                    return Some(too_large());
                }
                for (key, value) in map {
                    lower_bound += utf16_len(key) + 3;
                    if lower_bound > MAX_REQUEST_BYTES {
                        return Some(too_large());
                    }
                    if value.is_null() {
                        nodes += 1;
                        if nodes > MAX_INPUT_NODES {
                            return Some(too_many());
                        }
                        lower_bound += 4;
                    } else {
                        stack.push((value, depth + 1));
                    }
                }
            }
            Value::Array(items) => {
                lower_bound += 2;
                if lower_bound > MAX_REQUEST_BYTES {
                    return Some(too_large());
                }
                for item in items {
                    if item.is_null() {
                        nodes += 1;
                        if nodes > MAX_INPUT_NODES {
                            return Some(too_many());
                        }
                        lower_bound += 4;
                        if lower_bound > MAX_REQUEST_BYTES {
                            return Some(too_large());
                        }
                    } else {
                        stack.push((item, depth + 1));
                    }
                }
            }
            other => {
                lower_bound += match other {
                    Value::String(text) => utf16_len(text) + 2,
                    _ => 1,
                };
                if lower_bound > MAX_REQUEST_BYTES {
                    return Some(too_large());
                }
            }
        }
    }

    if written_len(request) > MAX_REQUEST_BYTES {
        return Some(too_large());
    }
    None
}

/// The number of bytes `Utf8JsonWriter` writes for a value with its default encoder: every
/// character outside printable ASCII, and `" < > & ' + \``, is written as a six-byte `\uXXXX`
/// per UTF-16 unit, `\\ \n \r \t \b \f` as two. Number text is the one serde_json writes, which
/// can differ from the text that was sent (`1e2`).
fn written_len(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => n.to_string().len(),
        Value::String(text) => 2 + escaped_len(text),
        Value::Array(items) => {
            let commas = items.len().saturating_sub(1);
            2 + commas + items.iter().map(written_len).sum::<usize>()
        }
        Value::Object(map) => {
            let commas = map.len().saturating_sub(1);
            2 + commas
                + map
                    .iter()
                    .map(|(key, value)| 2 + escaped_len(key) + 1 + written_len(value))
                    .sum::<usize>()
        }
    }
}

fn escaped_len(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let units = c.len_utf16();
            match c {
                '"' | '<' | '>' | '&' | '\'' | '+' | '`' => 6,
                '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                ' '..='~' => 1,
                _ => 6 * units,
            }
        })
        .sum()
}

fn strict_string(node: &Value) -> Option<&str> {
    node.as_str()
}

fn strict_bool(node: &Value) -> Option<bool> {
    node.as_bool()
}

/// A number written as a whole number that fits 64 bits. `5.0` and `1e2` are not (`TryGetInt64`
/// of a `JsonElement`).
fn strict_i64(node: &Value) -> Option<i64> {
    match node {
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn finite_f64(node: &Value) -> Option<f64> {
    match node {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        _ => None,
    }
}

fn matches_schema_type(node: &Value, schema_type: &str) -> bool {
    match schema_type {
        "null" => node.is_null(),
        "boolean" => strict_bool(node).is_some(),
        "integer" => strict_i64(node).is_some(),
        "number" => finite_f64(node).is_some(),
        "string" => strict_string(node).is_some(),
        "array" => node.is_array(),
        "object" => node.is_object(),
        _ => true,
    }
}

/// `JsonNode.DeepEquals`: numbers are equal when their values are, objects when their members
/// are, whatever the order.
fn deep_equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => x == y,
            _ => x.as_f64() == y.as_f64(),
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| deep_equals(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| deep_equals(v, w)))
        }
        _ => a == b,
    }
}

/// The JSON Schema subset a command's input is checked against (`ValidateSchema`): `type`
/// (one or a list), `enum`, string `minLength`/`maxLength`, number `minimum`/`maximum`/
/// `exclusiveMinimum`/`exclusiveMaximum`, array `minItems`/`maxItems`/`items`, object
/// `minProperties`/`required`/`properties`/`additionalProperties`. The first problem is
/// reported. Members are visited in key order here, in the order they were written in C#.
pub fn validate_schema(
    value: &Value,
    schema: &Map<String, Value>,
    path: &str,
    depth: usize,
) -> Option<String> {
    if depth > MAX_INPUT_DEPTH {
        return Some(format!(
            "{path} exceeds maximum nesting depth ({MAX_INPUT_DEPTH})."
        ));
    }

    if let Some(type_node) = schema.get("type").filter(|v| !v.is_null()) {
        if let Some(expected) = strict_string(type_node) {
            if !matches_schema_type(value, expected) {
                return Some(format!("{path} must be of type '{expected}'."));
            }
        } else if let Some(allowed) = type_node.as_array() {
            let matched = allowed
                .iter()
                .any(|c| strict_string(c).is_some_and(|c| matches_schema_type(value, c)));
            if !matched {
                return Some(format!("{path} does not match any allowed schema type."));
            }
        }
    }

    if let Some(Value::Array(values)) = schema.get("enum") {
        if !values.iter().any(|candidate| deep_equals(value, candidate)) {
            return Some(format!("{path} must be one of the allowed values."));
        }
    }

    if let Some(text) = strict_string(value) {
        let length = utf16_len(text) as i64;
        if let Some(min) = schema.get("minLength").and_then(strict_i64) {
            if length < min {
                return Some(format!("{path} must be at least {min} characters."));
            }
        }
        if let Some(max) = schema.get("maxLength").and_then(strict_i64) {
            if length > max {
                return Some(format!("{path} must be at most {max} characters."));
            }
        }
    } else if let Some(number) = finite_f64(value) {
        let whole = strict_i64(value);
        // One bound: whole numbers against whole bounds exactly, anything else as doubles
        let breaks =
            |key: &str, whole_breaks: fn(i64, i64) -> bool, text: &str| -> Option<String> {
                let bound = schema.get(key)?;
                if let (Some(v), Some(b)) = (whole, strict_i64(bound)) {
                    return whole_breaks(v, b).then(|| format!("{path} must be {text} {b}."));
                }
                let b = finite_f64(bound)?;
                let double_breaks = match key {
                    "minimum" => number < b,
                    "maximum" => number > b,
                    "exclusiveMinimum" => number <= b,
                    _ => number >= b,
                };
                double_breaks.then(|| format!("{path} must be {text} {b}."))
            };
        if let Some(error) = breaks("minimum", |v, b| v < b, ">=")
            .or_else(|| breaks("maximum", |v, b| v > b, "<="))
            .or_else(|| breaks("exclusiveMinimum", |v, b| v <= b, ">"))
            .or_else(|| breaks("exclusiveMaximum", |v, b| v >= b, "<"))
        {
            return Some(error);
        }
    } else if let Some(array) = value.as_array() {
        let count = array.len() as i64;
        if let Some(min) = schema.get("minItems").and_then(strict_i64) {
            if count < min {
                return Some(format!("{path} must contain at least {min} items."));
            }
        }
        if let Some(max) = schema.get("maxItems").and_then(strict_i64) {
            if count > max {
                return Some(format!("{path} must contain at most {max} items."));
            }
        }
        if let Some(item_schema) = schema.get("items").and_then(Value::as_object) {
            for (i, item) in array.iter().enumerate() {
                if let Some(error) =
                    validate_schema(item, item_schema, &format!("{path}[{i}]"), depth + 1)
                {
                    return Some(error);
                }
            }
        }
    } else if let Some(object) = value.as_object() {
        if let Some(min) = schema.get("minProperties").and_then(strict_i64) {
            if (object.len() as i64) < min {
                return Some(format!("{path} needs at least {min} properties."));
            }
        }
        if let Some(Value::Array(required)) = schema.get("required") {
            for name in required.iter().filter_map(strict_string) {
                if !object.contains_key(name) {
                    return Some(format!("Missing required property '{name}' at {path}."));
                }
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        if let Some(additional) = schema.get("additionalProperties") {
            match strict_bool(additional) {
                Some(false) => {
                    for key in object.keys() {
                        if !properties.is_some_and(|p| p.contains_key(key)) {
                            return Some(format!("Unexpected property '{key}' at {path}."));
                        }
                    }
                }
                Some(true) => {}
                None => {
                    if let Some(additional_schema) = additional.as_object() {
                        for (key, member) in object {
                            if !properties.is_some_and(|p| p.contains_key(key)) {
                                if let Some(error) = validate_schema(
                                    member,
                                    additional_schema,
                                    &format!("{path}.{key}"),
                                    depth + 1,
                                ) {
                                    return Some(error);
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(properties) = properties {
            for (key, property_schema) in properties {
                if let (Some(property_schema), Some(member)) =
                    (property_schema.as_object(), object.get(key))
                {
                    if let Some(error) = validate_schema(
                        member,
                        property_schema,
                        &format!("{path}.{key}"),
                        depth + 1,
                    ) {
                        return Some(error);
                    }
                }
            }
        }
    }
    None
}
