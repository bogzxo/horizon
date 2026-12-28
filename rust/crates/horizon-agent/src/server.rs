//! Offers the tools to another program by the Model Context Protocol, over standard input and output.

use std::io;
use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Map, Value};
use tokio::sync::RwLock;

use crate::catalog::{self, Does};
use crate::{Answer, Cancel, Hello, Part};

/// Runs a tool by its name. It may take its time.
pub type Caller = dyn Fn(&str, Map<String, Value>, &Cancel) -> Answer + Send + Sync;

/// What is offered: the tools of a project, and who runs them.
#[derive(Clone)]
pub struct Offer {
    tools: Arc<Vec<Tool>>,
    version: String,
    instructions: String,
    call: Arc<Caller>,
    /// Held by itself while something is changed and shared by all other calls, in the order in which they come. So a change
    /// and the tests for it can be asked for in one message.
    order: Arc<RwLock<()>>,
}

impl Offer {
    /// The tools that fit what is open where they run.
    pub fn new(there: &Hello, call: Arc<Caller>) -> Self {
        let tools = catalog::offered(there.game).filter(|tool| there.tools.contains(&tool.name)).map(|tool| {
            let looks = tool.does(&Map::new()) == Does::Look;
            Tool::new(tool.name.clone(), tool.description.clone(), Arc::new(tool.input.clone()))
                .with_annotations(ToolAnnotations::new().read_only(looks).open_world(false))
        });
        let instructions = [catalog::instructions(), &there.about].join("\n\n").trim_end().to_owned();
        Self { tools: Arc::new(tools.collect()), version: there.version.clone(), instructions, call, order: Arc::default() }
    }

    /// Answers until the other program closes the connection.
    pub fn serve_stdio(self) -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let ended = runtime.block_on(async {
            let service = self.serve(rmcp::transport::stdio()).await.map_err(io::Error::other)?;
            service.waiting().await.map(drop).map_err(io::Error::other)
        });
        // A thread may still wait for input that never comes.
        runtime.shutdown_background();
        ended
    }
}

fn result_of(answer: Answer) -> CallToolResult {
    let content = answer.parts.into_iter().map(|part| match part {
        Part::Text(text) => ContentBlock::text(text),
        Part::Image { mime, data } => ContentBlock::image(data, mime),
    });
    let content = content.collect();
    if answer.failed { CallToolResult::error(content) } else { CallToolResult::success(content) }
}

impl ServerHandler for Offer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("hex", self.version.clone()))
            .with_instructions(self.instructions.clone())
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.to_vec()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let (call, name) = (Arc::clone(&self.call), request.name.into_owned());
        let arguments = request.arguments.unwrap_or_default();
        let cancel = Cancel::default();
        let wanted = cancel.clone();
        let changes = catalog::find(&name).is_some_and(|tool| tool.does(&arguments) == Does::Change);
        let order = Arc::clone(&self.order);
        let made = async move {
            // Both hold until the call is through, also when nobody waits for its answer any more.
            let (alone, beside) = if changes { (Some(order.write_owned().await), None) } else { (None, Some(order.read_owned().await)) };
            tokio::task::spawn_blocking(move || {
                let _held = (alone, beside);
                call(&name, arguments, &wanted)
            })
            .await
        };
        let answer = tokio::select! {
            made = made => made.unwrap_or_else(|_| Answer::error("The tool broke off. That is a fault of Hex.")),
            () = context.ct.cancelled() => {
                cancel.stop();
                Answer::error("Stopped.")
            }
        };
        Ok(CallToolResponse::Complete(result_of(answer)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// What a program that wants the tools says and hears, line by line.
    #[test]
    fn a_program_hears_of_the_tools_and_calls_one() {
        let call: Arc<Caller> = Arc::new(|name, arguments, _| match name {
            "search" => Answer::text(format!("{} is there", arguments["pattern"])).with_image("image/png", b"abc"),
            _ => Answer::error("There is no such tool."),
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        runtime.block_on(async {
            let (here, there) = tokio::io::duplex(1 << 20);
            let tools = vec!["search".to_owned(), "edit_file".to_owned(), "play".to_owned()];
            let offer = Offer::new(&Hello { open: true, game: false, version: "5.0".to_owned(), tools, about: "It has one file.".to_owned() }, call);
            let served = tokio::spawn(async move { offer.serve(tokio::io::split(there)).await.expect("a greeting").waiting().await });
            let (read, mut write) = tokio::io::split(here);
            let mut lines = BufReader::new(read).lines();
            let mut ask = async |message: Value| {
                write.write_all(format!("{message}\n").as_bytes()).await.expect("written");
                if message.get("id").is_none() {
                    return Value::Null;
                }
                serde_json::from_str(&lines.next_line().await.expect("read").expect("an answer")).expect("JSON")
            };
            let greeting = ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } }))
            .await;
            assert_eq!(greeting.pointer("/result/serverInfo/name"), Some(&json!("hex")));
            assert!(greeting.pointer("/result/instructions").and_then(Value::as_str).is_some_and(|text| text.contains("file:line") && text.ends_with("It has one file.")));
            ask(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
            let listed = ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
            assert_eq!(listed.pointer("/result/tools").and_then(Value::as_array).map(Vec::len), Some(2), "a project without a game has nothing to play");
            assert_eq!(listed.pointer("/result/tools/0/annotations/readOnlyHint"), Some(&json!(true)));
            let call = |id: u32, name: &str| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": { "pattern": "x" } } });
            let found = ask(call(3, "search")).await;
            assert_eq!(found.pointer("/result/content/0/text"), Some(&json!("\"x\" is there")));
            assert_eq!(found.pointer("/result/content/1/data"), Some(&json!("YWJj")));
            assert_eq!(ask(call(4, "nothing")).await.pointer("/result/isError"), Some(&json!(true)));
            drop(write);
            drop(lines);
            let _ = served.await;
        });
    }

    /// A test that is asked for together with a change sees the change, however long that takes.
    #[test]
    fn calls_of_one_message_are_done_in_their_order_where_something_changes() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let notes = Arc::clone(&seen);
        let call: Arc<Caller> = Arc::new(move |name, _, _| {
            let note = |word: &str| notes.lock().expect("a list").push(format!("{name} {word}"));
            note("begins");
            // The change takes its time, and each of the other two waits until the other one runs as well.
            let until = std::time::Instant::now() + std::time::Duration::from_secs(if name == "edit_file" { 0 } else { 20 });
            std::thread::sleep(std::time::Duration::from_millis(80));
            while std::time::Instant::now() < until && notes.lock().expect("a list").iter().filter(|note| note.ends_with("begins")).count() < 3 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            note("ends");
            Answer::text("done")
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        runtime.block_on(async {
            let (here, there) = tokio::io::duplex(1 << 20);
            let tools = ["read_file", "edit_file", "run_tests"].map(str::to_owned).to_vec();
            let offer = Offer::new(&Hello { open: true, tools, ..Hello::default() }, call);
            let served = tokio::spawn(async move { offer.serve(tokio::io::split(there)).await.expect("a greeting").waiting().await });
            let (read, mut write) = tokio::io::split(here);
            let mut lines = BufReader::new(read).lines();
            let hello = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } });
            write.write_all(format!("{hello}\n").as_bytes()).await.expect("written");
            lines.next_line().await.expect("read").expect("a greeting");
            let mut all = format!("{}\n", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
            for (id, name) in [(1, "edit_file"), (2, "run_tests"), (3, "read_file")] {
                all.push_str(&format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": { "path": "a" } } })));
            }
            write.write_all(all.as_bytes()).await.expect("written");
            for _ in 0..3 {
                lines.next_line().await.expect("read").expect("an answer");
            }
            drop(write);
            drop(lines);
            let _ = served.await;
        });
        let seen = seen.lock().expect("a list").clone();
        assert_eq!(seen[..2], ["edit_file begins", "edit_file ends"], "{seen:?}");
        assert!(seen[2].ends_with("begins") && seen[3].ends_with("begins"), "the other two run beside each other: {seen:?}");
    }
}
