//! Protocol-driven sources for the C# `Horizon.Tooling` behaviour that is not about transport:
//! `LanguageServer.Watchers.cs`, `CompletionNativeRangeTests`, `DebugSession.{DataBreakpoints,
//! InstructionBreakpoints,Disassembly,Memory,Goto,RunTo}.cs` and the adapter's own requests that
//! `DebugAdapterConnection.cs` answers as not done. Nothing here starts a process: both clients are
//! driven by the messages a server or an adapter would send. See `docs/coverage/tooling.md`.
use horizon_text::TextPosition;
use horizon_tooling::lsp_features::parse_workspace_edit;
use horizon_tooling::*;
use horizon_ui::{editor::CodeEditor, tooling::*};
use serde_json::{Value, json};
use std::collections::HashMap;

// -- language: watchers ------------------------------------------------------------------------

fn registration(watchers: Value) -> JsonRpcMessage {
    JsonRpcMessage::Request {
        id: 1.into(),
        method: "client/registerCapability".into(),
        params: Some(json!({"registrations":[{
            "id":"w1","method":"workspace/didChangeWatchedFiles",
            "registerOptions":{"watchers":watchers}
        }]})),
    }
}

fn started_client() -> LanguageClient {
    let mut client = LanguageClient::new(ClientOptions::new("rust", "rust", "/workspace"));
    client.start();
    let JsonRpcMessage::Request { id, .. } = client.drain_outbox().pop().unwrap() else {
        panic!("expected initialize")
    };
    client.receive(JsonRpcMessage::Response {
        id,
        result: Some(json!({"capabilities":{"textDocumentSync":2}})),
        error: None,
    });
    client
}

#[test]
fn a_server_that_registered_nothing_is_told_of_every_change() {
    // LanguageServer.Watchers.cs: "One that never asked is told of everything, as before."
    let client = started_client();
    assert!(
        client
            .session()
            .watches("/workspace/a.txt", FileChange::Changed)
    );
    assert!(!client.session().watches_files());
}

#[test]
fn watchers_follow_kinds_folders_and_ignore_case() {
    let mut client = started_client();
    client.receive(registration(json!([
        {"globPattern":"**/*.{cs,csproj}","kind":3},
        {"globPattern":{"baseUri":"file:///workspace/Docs","pattern":"*.md"}},
        // a folder that is not a file is let go of, as the C# does
        {"globPattern":{"baseUri":"https://example.com/x","pattern":"*.zzz"}}
    ])));
    let session = client.session();
    assert!(session.watches_files());
    assert!(session.watches("/workspace/src/Program.CS", FileChange::Changed));
    assert!(session.watches("/workspace/App.csproj", FileChange::Created));
    // kind 3 is created and changed, not deleted
    assert!(!session.watches("/workspace/src/Program.cs", FileChange::Deleted));
    assert!(session.watches("/workspace/docs/readme.md", FileChange::Deleted));
    assert!(!session.watches("/workspace/other/readme.md", FileChange::Changed));
    assert!(!session.watches("/workspace/a.zzz", FileChange::Changed));
}

#[test]
fn unregistering_goes_back_to_everything_and_open_files_are_not_told_twice() {
    let mut client = started_client();
    client.receive(registration(json!([{"globPattern":"**/*.cs"}])));
    assert!(
        !client
            .session()
            .watches("/workspace/a.txt", FileChange::Changed)
    );
    client.receive(JsonRpcMessage::Request {
        id: 2.into(),
        method: "client/unregisterCapability".into(),
        params: Some(
            json!({"unregisterations":[{"id":"w1","method":"workspace/didChangeWatchedFiles"}]}),
        ),
    });
    assert!(
        client
            .session()
            .watches("/workspace/a.txt", FileChange::Changed)
    );

    // A file open in the server is the client's: only a deletion of it is said
    client.drain_outbox();
    client.open_lines("/workspace/open.cs", vec!["x".into()]);
    client.drain_outbox();
    client.files_changed(&[
        ("/workspace/open.cs".into(), FileChange::Changed),
        ("/workspace/closed.cs".into(), FileChange::Changed),
        ("/workspace/open.cs".into(), FileChange::Deleted),
    ]);
    let said: Vec<Value> = client
        .drain_outbox()
        .into_iter()
        .filter_map(|m| match m {
            JsonRpcMessage::Notification { method, params }
                if method == "workspace/didChangeWatchedFiles" =>
            {
                params
            }
            _ => None,
        })
        .collect();
    assert_eq!(said.len(), 1);
    let changes = said[0]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["uri"], "file:///workspace/closed.cs");
    assert_eq!(changes[0]["type"], 2);
    assert_eq!(changes[1]["type"], 3);
}

// -- language: per-item completion ranges (CompletionNativeRangeTests) -------------------------------

fn complete_with(
    source: &str,
    caret: usize,
    items: Value,
) -> (HashMap<DocumentId, CodeEditor>, DocumentId) {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new(source))]);
    let at = TextPosition::new(0, caret);
    editors
        .get_mut(&id)
        .unwrap()
        .document_mut()
        .set_caret(at, at);
    let mut ui = LanguageUi::new(
        Box::new(ClientLanguage::start(ClientOptions::new(
            "cpp",
            "cpp",
            "/workspace",
        ))),
        Default::default(),
    );
    ui.attach(id, "/workspace/a.cpp").unwrap();
    {
        let client = ui.backend_mut().protocol_client().unwrap();
        let JsonRpcMessage::Request { id, .. } = client.drain_outbox().pop().unwrap() else {
            panic!("expected initialize")
        };
        client.receive(JsonRpcMessage::Response {
            id,
            result: Some(json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":2,"completionProvider":{}}})),
            error: None,
        });
    }
    ui.pump(1, &mut editors);
    let ticket = ui
        .complete(id, &mut editors, CompletionTrigger::Invoked)
        .unwrap();
    let client = ui.backend_mut().protocol_client().unwrap();
    client.receive(JsonRpcMessage::Response {
        id: ticket.into(),
        result: Some(items),
        error: None,
    });
    ui.pump(2, &mut editors);
    (editors, id)
}

#[test]
fn an_item_replaces_the_range_it_gave_and_the_others_the_word() {
    // #include "widgets/answer-va" with the caret before the closing quote: the first item replaces the
    // punctuation and the quote, the second has no range of its own
    let source = "#include \"widgets/answer-va\"";
    let caret = source.len() - 1;
    let start = source.find("answer-").unwrap();
    let (mut editors, id) = complete_with(
        source,
        caret,
        json!([
            {"label":"answer-value.h\"","textEdit":{
                "newText":"answer-value.h\"",
                "range":{"start":{"line":0,"character":start},"end":{"line":0,"character":source.len()}}}},
            {"label":"va_list"}
        ]),
    );
    let editor = editors.get_mut(&id).unwrap();
    assert_eq!(editor.services().completions().len(), 2);
    assert!(editor.accept_completion_at(0));
    assert_eq!(
        editor.document().line_at(0),
        "#include \"widgets/answer-value.h\""
    );
}

#[test]
fn an_item_whose_range_is_on_another_line_or_misses_the_caret_is_left_out() {
    let source = "some-name";
    let (editors, id) = complete_with(
        source,
        source.len(),
        json!([
            // ends before the caret: it would leave the typed text behind
            {"label":"a","textEdit":{"newText":"a","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":4}}}},
            // another line
            {"label":"b","textEdit":{"newText":"b","range":{"start":{"line":3,"character":0},"end":{"line":3,"character":1}}}},
            {"label":"kept"}
        ]),
    );
    let shown: Vec<&str> = editors[&id]
        .services()
        .completions()
        .iter()
        .map(|item| item.label.as_str())
        .collect();
    assert_eq!(shown, ["kept"]);
}

// -- debug: the native side of a program -----------------------------------------------------------------

fn reply(client: &mut DebugClient, request: &DapMessage, body: Value) {
    client.receive(DapMessage::response(
        1000 + request.seq,
        request.seq,
        request.command.clone().unwrap(),
        true,
        Some(body),
        None,
    ));
}

fn refuse(client: &mut DebugClient, request: &DapMessage, why: &str) {
    client.receive(DapMessage::response(
        1000 + request.seq,
        request.seq,
        request.command.clone().unwrap(),
        false,
        None,
        Some(why.to_owned()),
    ));
}

// Answers the request of a command that is waiting to go out
fn reply_next(client: &mut DebugClient, command: &str, body: Value) {
    let sent = find(&client.drain_outbox(), command);
    reply(client, &sent, body);
}

fn refuse_next(client: &mut DebugClient, command: &str, why: &str) {
    let sent = find(&client.drain_outbox(), command);
    refuse(client, &sent, why);
}

fn find(messages: &[DapMessage], command: &str) -> DapMessage {
    messages
        .iter()
        .find(|m| m.command.as_deref() == Some(command))
        .unwrap_or_else(|| panic!("missing {command}"))
        .clone()
}

// A session that is stopped at line 3 of /w/a.rs in thread 1, for an adapter with these capabilities
fn stopped(capabilities: Value, routed: &[&str]) -> DebugClient {
    let mut client = DebugClient::new();
    client.route_reverse_requests(routed.iter().copied());
    client.launch(LaunchOptions::new("/w/app", "/w"), Vec::new(), 0);
    let init = find(&client.drain_outbox(), "initialize");
    reply(&mut client, &init, capabilities);
    client.receive(DapMessage::event(1, "initialized", None));
    for message in client.drain_outbox() {
        reply(&mut client, &message, json!({}));
    }
    client.receive(DapMessage::event(
        2,
        "stopped",
        Some(json!({"reason":"step","threadId":1})),
    ));
    let stack = find(&client.drain_outbox(), "stackTrace");
    reply(
        &mut client,
        &stack,
        json!({"stackFrames":[{"id":7,"name":"main","line":3,"column":1,"source":{"path":"/w/a.rs"}}]}),
    );
    assert_eq!(client.state(), DebugState::Stopped);
    while client.take_event().is_some() {}
    client
}

fn answer_of(client: &mut DebugClient, id: DebugRequestId) -> DebugAnswer {
    client
        .take_replies()
        .into_iter()
        .find(|reply| reply.id == id)
        .unwrap_or_else(|| panic!("request {id} not answered"))
        .answer
}

#[test]
fn a_data_breakpoint_is_offered_by_the_adapter_and_placed_while_stopped() {
    let mut client = stopped(json!({"supportsDataBreakpoints":true}), &[]);
    let ask = client.data_breakpoint_info(5, "x", 7);
    let sent = find(&client.drain_outbox(), "dataBreakpointInfo");
    assert_eq!(sent.arguments.as_ref().unwrap()["variablesReference"], 5);
    reply(
        &mut client,
        &sent,
        json!({"dataId":"d1","description":"x","accessTypes":["write","readWrite"]}),
    );
    let DebugAnswer::DataBreakpointInfo(Some(info)) = answer_of(&mut client, ask) else {
        panic!("offered")
    };
    assert_eq!(info.data_id.as_deref(), Some("d1"));

    // an access type the adapter did not list is not asked for
    let refused = client.add_data_breakpoint(&info, "read");
    assert!(client.drain_outbox().is_empty());
    assert_eq!(
        answer_of(&mut client, refused),
        DebugAnswer::DataBreakpointsSet(false)
    );

    let added = client.add_data_breakpoint(&info, "write");
    let set = find(&client.drain_outbox(), "setDataBreakpoints");
    assert_eq!(
        set.arguments.as_ref().unwrap()["breakpoints"],
        json!([{"dataId":"d1","accessType":"write"}])
    );
    reply(
        &mut client,
        &set,
        json!({"breakpoints":[{"id":3,"verified":true}]}),
    );
    assert_eq!(
        answer_of(&mut client, added),
        DebugAnswer::DataBreakpointsSet(true)
    );
    assert!(client.data_breakpoints()[0].verified);

    // what it stopped on is not judged by a condition: a hit of its own id stops
    client.continue_execution();
    let go = find(&client.drain_outbox(), "continue");
    reply(&mut client, &go, json!({}));
    client.receive(DapMessage::event(
        9,
        "stopped",
        Some(json!({"reason":"data breakpoint","threadId":1,"hitBreakpointIds":[3]})),
    ));
    reply_next(
        &mut client,
        "stackTrace",
        json!({"stackFrames":[{"id":8,"name":"main","line":4,"column":1,"source":{"path":"/w/a.rs"}}]}),
    );
    assert_eq!(client.state(), DebugState::Stopped);

    // an offer from before the program went on is stale
    let stale = client.add_data_breakpoint(&info, "write");
    assert!(client.drain_outbox().is_empty());
    assert_eq!(
        answer_of(&mut client, stale),
        DebugAnswer::DataBreakpointsSet(false)
    );
}

#[test]
fn changes_to_data_breakpoints_are_placed_one_request_at_a_time_and_end_with_the_session() {
    let mut client = stopped(json!({"supportsDataBreakpoints":true}), &[]);
    let ask = client.data_breakpoint_info(5, "x", 7);
    reply_next(
        &mut client,
        "dataBreakpointInfo",
        json!({"dataId":"d1","description":"x","accessTypes":["write"]}),
    );
    let DebugAnswer::DataBreakpointInfo(Some(info)) = answer_of(&mut client, ask) else {
        panic!("offered")
    };
    let first = client.add_data_breakpoint(&info, "write");
    let second = client.enable_data_breakpoint("d1", false);
    // the second waits for the first
    let sent = client.drain_outbox();
    assert_eq!(
        sent.iter()
            .filter(|m| m.command.as_deref() == Some("setDataBreakpoints"))
            .count(),
        1
    );
    reply(
        &mut client,
        &find(&sent, "setDataBreakpoints"),
        json!({"breakpoints":[{"id":3,"verified":true}]}),
    );
    assert_eq!(
        answer_of(&mut client, first),
        DebugAnswer::DataBreakpointsSet(true)
    );
    let next = find(&client.drain_outbox(), "setDataBreakpoints");
    assert_eq!(next.arguments.as_ref().unwrap()["breakpoints"], json!([]));
    client.closed(Some("gone"));
    assert_eq!(
        answer_of(&mut client, second),
        DebugAnswer::DataBreakpointsSet(false)
    );
}

#[test]
fn disassembly_offers_instructions_that_become_breakpoints_while_stopped_there() {
    let mut client = stopped(
        json!({"supportsDisassembleRequest":true,"supportsInstructionBreakpoints":true}),
        &[],
    );
    let ask = client.disassemble("0x1000", 2);
    let sent = find(&client.drain_outbox(), "disassemble");
    assert_eq!(sent.arguments.as_ref().unwrap()["instructionCount"], 2);
    reply(
        &mut client,
        &sent,
        json!({"instructions":[
            {"address":"0x1000","instruction":"push rbp","instructionBytes":"55"},
            {"address":"0x1001","instruction":"mov rbp, rsp","symbol":"main"},
            {"instruction":"no address"}
        ]}),
    );
    let DebugAnswer::Disassembly(Some(list)) = answer_of(&mut client, ask) else {
        panic!("disassembled")
    };
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].symbol.as_deref(), Some("main"));

    let added = client.add_instruction_breakpoint(&list[1]);
    let set = find(&client.drain_outbox(), "setInstructionBreakpoints");
    assert_eq!(
        set.arguments.as_ref().unwrap()["breakpoints"],
        json!([{"instructionReference":"0x1001"}])
    );
    reply(
        &mut client,
        &set,
        json!({"breakpoints":[{"id":4,"verified":true}]}),
    );
    assert_eq!(
        answer_of(&mut client, added),
        DebugAnswer::InstructionBreakpointsSet(true)
    );
    // the same address in another spelling is the same breakpoint
    let again = client.remove_instruction_breakpoint("0X001001");
    let set = find(&client.drain_outbox(), "setInstructionBreakpoints");
    assert_eq!(set.arguments.as_ref().unwrap()["breakpoints"], json!([]));
    reply(&mut client, &set, json!({"breakpoints":[]}));
    assert_eq!(
        answer_of(&mut client, again),
        DebugAnswer::InstructionBreakpointsSet(true)
    );
    assert_eq!(client.instruction_breakpoints().len(), 0);
}

#[test]
fn memory_is_checked_before_the_host_sees_it() {
    let mut client = stopped(json!({"supportsReadMemoryRequest":true}), &[]);
    let too_many = client.read_memory("0x10", 0, 5000);
    assert!(client.drain_outbox().is_empty());
    assert_eq!(answer_of(&mut client, too_many), DebugAnswer::Memory(None));

    let ask = client.read_memory("0x10", 0, 3);
    let sent = find(&client.drain_outbox(), "readMemory");
    reply(
        &mut client,
        &sent,
        json!({"address":"0x10","data":"AQID","unreadableBytes":0}),
    );
    let DebugAnswer::Memory(Some(block)) = answer_of(&mut client, ask) else {
        panic!("read")
    };
    assert_eq!(block.data, vec![1, 2, 3]);

    for (data, count) in [("AQI", 3), ("A*ID", 3), ("AQIDBA==", 3)] {
        let ask = client.read_memory("0x10", 0, count);
        let sent = find(&client.drain_outbox(), "readMemory");
        reply(&mut client, &sent, json!({"address":"0x10","data":data}));
        assert!(
            matches!(answer_of(&mut client, ask), DebugAnswer::Failed(_)),
            "{data}"
        );
    }
}

#[test]
fn goto_moves_only_to_a_target_of_the_latest_question_at_the_same_stop() {
    let mut client = stopped(json!({"supportsGotoTargetsRequest":true}), &[]);
    let ask = client.prepare_goto("/w/a.rs", 4);
    let sent = find(&client.drain_outbox(), "gotoTargets");
    assert_eq!(sent.arguments.as_ref().unwrap()["line"], 5);
    reply(
        &mut client,
        &sent,
        json!({"targets":[
            {"id":11,"label":"line 5","line":5,"column":3},
            {"id":12,"label":"elsewhere","line":9}
        ]}),
    );
    let DebugAnswer::GotoTargets(Some(found)) = answer_of(&mut client, ask) else {
        panic!("offered")
    };
    // targets of another line are not offered
    assert_eq!(found.targets.len(), 1);
    assert_eq!(found.targets[0].column, 2);

    // a newer question retires this one
    let newer = client.prepare_goto("/w/a.rs", 4);
    let moved = client.goto_target(&found, 11);
    let sent_now = client.drain_outbox();
    assert!(
        sent_now
            .iter()
            .all(|m| m.command.as_deref() != Some("goto"))
    );
    assert_eq!(answer_of(&mut client, moved), DebugAnswer::Moved(false));
    let sent = find(&sent_now, "gotoTargets");
    reply(
        &mut client,
        &sent,
        json!({"targets":[{"id":11,"label":"line 5","line":5,"column":1}]}),
    );
    let DebugAnswer::GotoTargets(Some(found)) = answer_of(&mut client, newer) else {
        panic!("offered")
    };
    let moved = client.goto_target(&found, 11);
    let sent = find(&client.drain_outbox(), "goto");
    assert_eq!(
        sent.arguments.as_ref().unwrap(),
        &json!({"threadId":1,"targetId":11})
    );
    reply(&mut client, &sent, json!({}));
    assert_eq!(answer_of(&mut client, moved), DebugAnswer::Moved(true));
}

#[test]
fn run_to_places_a_breakpoint_for_one_run_and_puts_the_files_own_back() {
    let mut client = stopped(json!({}), &[]);
    client.set_breakpoints(
        "/w/a.rs",
        vec![DebugBreakpoint::at(1), DebugBreakpoint::at(6)],
    );
    let own = find(&client.drain_outbox(), "setBreakpoints");
    reply(
        &mut client,
        &own,
        json!({"breakpoints":[{"id":1,"verified":true,"line":2},{"id":2,"verified":true,"line":7}]}),
    );

    let ask = client.run_to("/w/a.rs", 6);
    let sent = find(&client.drain_outbox(), "setBreakpoints");
    // the one at the line is the plain one, the other stays
    assert_eq!(
        sent.arguments.as_ref().unwrap()["breakpoints"],
        json!([{"line":2},{"line":7}])
    );
    // other ways on wait while it is placed
    client.continue_execution();
    assert!(client.drain_outbox().is_empty());
    reply(
        &mut client,
        &sent,
        json!({"breakpoints":[{"id":5,"verified":true,"line":2},{"id":6,"verified":true,"line":7}]}),
    );
    assert_eq!(answer_of(&mut client, ask), DebugAnswer::RunToStarted(true));
    let go = find(&client.drain_outbox(), "continue");
    reply(&mut client, &go, json!({}));

    // wherever it stops, the file's breakpoints are as they were asked for
    client.receive(DapMessage::event(
        20,
        "stopped",
        Some(json!({"reason":"breakpoint","threadId":1})),
    ));
    reply_next(
        &mut client,
        "stackTrace",
        json!({"stackFrames":[{"id":9,"name":"main","line":7,"column":1,"source":{"path":"/w/a.rs"}}]}),
    );
    let restored = find(&client.drain_outbox(), "setBreakpoints");
    assert_eq!(
        restored.arguments.as_ref().unwrap()["breakpoints"],
        json!([{"line":2},{"line":7}])
    );
    assert_eq!(client.state(), DebugState::Stopped);
}

#[test]
fn run_to_fails_when_the_debugger_cannot_place_the_breakpoint() {
    let mut client = stopped(json!({}), &[]);
    let ask = client.run_to("/w/a.rs", 9);
    let sent = find(&client.drain_outbox(), "setBreakpoints");
    reply(
        &mut client,
        &sent,
        json!({"breakpoints":[{"verified":false}]}),
    );
    assert!(matches!(
        answer_of(&mut client, ask),
        DebugAnswer::Failed(_)
    ));
    // the file goes back to what it was, nothing went on
    let restored = find(&client.drain_outbox(), "setBreakpoints");
    assert_eq!(
        restored.arguments.as_ref().unwrap()["breakpoints"],
        json!([])
    );
    assert_eq!(client.state(), DebugState::Stopped);
    // and a rejected request does the same
    let ask = client.run_to("/w/a.rs", 9);
    refuse_next(&mut client, "setBreakpoints", "no");
    assert!(matches!(
        answer_of(&mut client, ask),
        DebugAnswer::Failed(_)
    ));
}

#[test]
fn stepping_by_instruction_is_only_done_where_the_adapter_steps_by_granularity() {
    let mut client = stopped(json!({"supportsSteppingGranularity":true}), &[]);
    client.step_instruction_over();
    let sent = find(&client.drain_outbox(), "next");
    assert_eq!(
        sent.arguments.as_ref().unwrap()["granularity"],
        "instruction"
    );
    let mut plain = stopped(json!({}), &[]);
    plain.step_instruction_in();
    assert!(plain.drain_outbox().is_empty());
}

#[test]
fn the_adapters_own_requests_are_refused_unless_the_host_routed_them() {
    // Not routed: answered as not done, the way DebugAdapterConnection.cs does, and not advertised
    let mut client = DebugClient::new();
    client.launch(LaunchOptions::new("/w/app", "/w"), Vec::new(), 0);
    let init = find(&client.drain_outbox(), "initialize");
    let arguments = init.arguments.as_ref().unwrap();
    assert!(arguments.get("supportsRunInTerminalRequest").is_none());
    client.receive(DapMessage {
        arguments: Some(json!({"cwd":"/w","args":["/w/app"]})),
        ..DapMessage::request(50, "runInTerminal", None)
    });
    let refusal = find(&client.drain_outbox(), "runInTerminal");
    assert_eq!(refusal.success, Some(false));
    assert_eq!(refusal.request_seq, Some(50));
    assert!(client.take_reverse_requests().is_empty());

    // Routed: advertised, waits for the host, and the host answers it
    let mut client = DebugClient::new();
    client.route_reverse_requests(["runInTerminal", "somethingElse"]);
    assert!(client.routes_reverse_request("runInTerminal"));
    assert!(!client.routes_reverse_request("somethingElse"));
    client.launch(LaunchOptions::new("/w/app", "/w"), Vec::new(), 0);
    let init = find(&client.drain_outbox(), "initialize");
    assert_eq!(
        init.arguments.as_ref().unwrap()["supportsRunInTerminalRequest"],
        true
    );
    client.receive(DapMessage {
        arguments: Some(json!({
            "kind":"integrated","title":"app","cwd":"/w",
            "args":["/w/app","--x"],"env":{"A":"1","B":null}
        })),
        ..DapMessage::request(51, "runInTerminal", None)
    });
    assert!(client.drain_outbox().is_empty());
    let waiting = client.take_reverse_requests();
    assert_eq!(waiting.len(), 1);
    let terminal = waiting[0].run_in_terminal().unwrap();
    assert_eq!(terminal.arguments, ["/w/app", "--x"]);
    assert_eq!(
        terminal.environment,
        [
            ("A".to_owned(), Some("1".to_owned())),
            ("B".to_owned(), None)
        ]
    );
    assert!(client.answer_run_in_terminal(
        51,
        Ok(RunInTerminalOutcome {
            process_id: Some(77),
            shell_process_id: None
        })
    ));
    let answered = find(&client.drain_outbox(), "runInTerminal");
    assert_eq!(answered.success, Some(true));
    assert_eq!(answered.body.as_ref().unwrap()["processId"], 77);
    // answered once
    assert!(!client.answer_run_in_terminal(51, Err("again".into())));
}

#[test]
fn a_run_in_terminal_that_is_not_a_command_line_is_refused_before_the_host_sees_it() {
    for arguments in [
        json!({"cwd":"/w","args":[]}),
        json!({"cwd":"/w\u{0}","args":["x"]}),
        json!({"cwd":"/w","args":["a\u{0}b"]}),
        json!({"cwd":"/w","args":[1]}),
        json!({"cwd":"/w","args":["x"],"env":{"A=B":"1"}}),
        json!({"cwd":"/w","args":["x"],"env":{"A":3}}),
    ] {
        let request = DebugReverseRequest {
            seq: 1,
            command: "runInTerminal".into(),
            arguments,
        };
        assert!(request.run_in_terminal().is_err(), "{request:?}");
    }
    // Some debuggers leave the folder to the host.
    let request = DebugReverseRequest {
        seq: 1,
        command: "runInTerminal".into(),
        arguments: json!({"cwd":"","args":["x"]}),
    };
    assert_eq!(request.run_in_terminal().map(|run| run.working_directory), Ok(String::new()));
}

// -- servers by extension (LanguageServers.cs) --------------------------------------------------------

#[test]
fn a_registry_says_which_server_lints_a_file_and_starts_nothing() {
    let mut registry = ServerRegistry::new();
    registry.register(
        ServerRegistration::new("csharp-ls", "csharp-ls", "csharp", [".cs", ".csx"])
            .with_arguments(["--solution", "{solution}", "--stdio"]),
    );
    let typescript =
        ServerRegistration::new("tsserver", "tsc", "typescript", [".ts", ".tsx", ".js"])
            .with_language_ids([(".js", "javascript"), (".tsx", "typescriptreact")])
            .with_settings(json!({"imports":["{root}/lib"]}));
    assert!(registry.register(typescript).is_none());
    assert_eq!(
        registry.registration_for("/w/Program.CS").unwrap().name,
        "csharp-ls"
    );
    assert!(registry.registration_for("/w/readme").is_none());
    assert!(registry.registration_for("/w/.hidden/file").is_none());
    let ts = registry.get("tsserver").unwrap();
    assert_eq!(ts.language_id_for("/w/a.tsx"), "typescriptreact");
    assert_eq!(ts.language_id_for("/w/a.ts"), "typescript");
    assert_eq!(
        ts.settings_in("/w/proj/").unwrap(),
        json!({"imports":["/w/proj/lib"]})
    );
    // A name registered again is replaced and handed back, for the host to stop what it started
    let again = ServerRegistration::new("csharp-ls", "csharp-ls2", "csharp", [".cs"]);
    assert_eq!(registry.register(again).unwrap().command, "csharp-ls");
    assert_eq!(registry.registered().len(), 2);
    assert!(registry.update_settings("tsserver", None));
    assert!(!registry.update_settings("nobody", None));

    // {solution}: with none, its argument and the flag before it are left out
    let csharp = ServerRegistration::new("c", "c", "csharp", [".cs"]).with_arguments([
        "--solution",
        "{solution}",
        "--stdio",
    ]);
    assert_eq!(
        csharp.arguments_in(Some("/w/App.sln")),
        ["--solution", "/w/App.sln", "--stdio"]
    );
    assert_eq!(csharp.arguments_in(None), ["--stdio"]);
    assert_ne!(
        server_key("c", "/w", None, &[], None),
        server_key("c", "/other", None, &[], None)
    );
    assert_eq!(
        server_key("c", "/w/", None, &[], None),
        server_key("c", "/w", None, &[], None)
    );
}

fn answer_initialize(ui: &mut LanguageUi) {
    let client = ui.backend_mut().protocol_client().unwrap();
    let initialize = client
        .drain_outbox()
        .into_iter()
        .find_map(|m| match m {
            JsonRpcMessage::Request { id, method, .. } if method == "initialize" => Some(id),
            _ => None,
        })
        .expect("initialize");
    client.receive(JsonRpcMessage::Response {
        id: initialize,
        result: Some(json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":2,"completionProvider":{},"hoverProvider":true}})),
        error: None,
    });
}

fn opened_paths(client: &mut LanguageClient) -> Vec<String> {
    client
        .drain_outbox()
        .into_iter()
        .filter_map(|m| match m {
            JsonRpcMessage::Notification {
                method,
                params: Some(p),
            } if method == "textDocument/didOpen" => {
                p["textDocument"]["uri"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

fn started_language() -> Box<dyn LanguageBackend> {
    Box::new(ClientLanguage::start(ClientOptions::new("x", "x", "/w")))
}

#[test]
fn a_service_gives_each_file_to_the_server_that_claimed_its_extension() {
    let mut service = ToolingService::new(ToolingConfig::default());
    service.enable_language(started_language());
    service.enable_language_for("python", vec![".py".into()], started_language());
    let rust = service.attach("/w/a.rs").unwrap();
    let python = service.attach("/w/b.py").unwrap();
    assert_eq!(service.server_of("/w/B.PY"), Some("python"));
    assert_eq!(service.server_of("/w/a.rs"), None);
    let mut editors = HashMap::from([(rust, CodeEditor::new("a")), (python, CodeEditor::new("b"))]);
    answer_initialize(service.language_mut().unwrap());
    answer_initialize(service.language_for_mut("python").unwrap());
    service.pump(1, &mut editors);
    let default_opened = opened_paths(
        service
            .language_mut()
            .unwrap()
            .backend_mut()
            .protocol_client()
            .unwrap(),
    );
    let python_opened = opened_paths(
        service
            .language_for_mut("python")
            .unwrap()
            .backend_mut()
            .protocol_client()
            .unwrap(),
    );
    assert_eq!(default_opened, ["file:///w/a.rs"]);
    assert_eq!(python_opened, ["file:///w/b.py"]);

    // Taking the routed server away gives its files to the default one
    service.disable_language_for("python");
    assert!(service.language_for("python").is_none());
    service.pump(2, &mut editors);
    let reopened = opened_paths(
        service
            .language_mut()
            .unwrap()
            .backend_mut()
            .protocol_client()
            .unwrap(),
    );
    assert_eq!(reopened, ["file:///w/b.py"]);
}

// -- what is waiting, cancelling it all, building a code action ---------------------------------------------

#[test]
fn everything_waiting_is_listed_and_cancelled_together() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("abc"))]);
    let at = TextPosition::new(0, 3);
    editors
        .get_mut(&id)
        .unwrap()
        .document_mut()
        .set_caret(at, at);
    let mut ui = LanguageUi::new(started_language(), Default::default());
    ui.attach(id, "/w/a.x").unwrap();
    answer_initialize(&mut ui);
    ui.pump(1, &mut editors);
    assert_eq!(ui.synced_version(id).is_some(), true);
    let completion = ui
        .complete(id, &mut editors, CompletionTrigger::Invoked)
        .unwrap();
    let hover = ui.hover(id, &mut editors, at).unwrap();
    assert_eq!(ui.pending_count(), 2);
    assert!(ui.is_pending(completion) && ui.is_pending(hover));
    assert_eq!(ui.pending(), [completion.min(hover), completion.max(hover)]);
    assert_eq!(ui.cancel_all(), 2);
    assert_eq!(ui.pending_count(), 0);
    // A late answer to one of them changes nothing
    let client = ui.backend_mut().protocol_client().unwrap();
    client.receive(JsonRpcMessage::Response {
        id: completion.into(),
        result: Some(json!([{"label":"late"}])),
        error: None,
    });
    ui.pump(2, &mut editors);
    assert!(editors[&id].services().completions().is_empty());
}

#[test]
fn a_code_action_can_be_built_and_is_stale_after_a_reconnect() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("a"))]);
    let mut ui = LanguageUi::new(started_language(), Default::default());
    ui.attach(id, "/w/a.x").unwrap();
    answer_initialize(&mut ui);
    ui.pump(1, &mut editors);
    let edit = parse_workspace_edit(&json!({"changes":{"file:///w/a.x":[
        {"newText":"X","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}}]}}));
    let action = CodeAction {
        title: "Fix".into(),
        preferred: true,
        edit,
        command: None,
        kind: "quickfix".into(),
        resolve_item: None,
    };
    let built = ui.code_action(&action);
    assert!(built.is_local());
    assert_eq!(built.files[0].document, Some(id));
    // One that changes a file that is not open is closed
    let elsewhere = ui.code_action(&CodeAction {
        edit: parse_workspace_edit(&json!({"changes":{"file:///w/z.x":[
            {"newText":"X","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}}}]}})),
        ..action.clone()
    });
    // Windows writes the path its way, which is the right way there
    let closed: Vec<_> = elsewhere.closed_files().iter().map(std::path::PathBuf::from).collect();
    assert_eq!(closed, [std::path::PathBuf::from("/w/z.x")]);
    assert!(!elsewhere.is_local());

    ui.reconnect(started_language(), &mut editors);
    assert!(ui.apply_code_action(&built, &mut editors).is_err());
    assert_eq!(editors[&id].document().line_at(0), "a");
    answer_initialize(&mut ui);
    ui.pump(2, &mut editors);
    let fresh = ui.code_action(&action);
    ui.apply_code_action(&fresh, &mut editors).unwrap();
    assert_eq!(editors[&id].document().line_at(0), "X");
}

// -- the debug session: where it is, starting again -------------------------------------------------------------

#[test]
fn the_executing_line_follows_the_stop_and_a_relaunch_starts_clean() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("a\nb\nc"))]);
    let mut ui = DebugUi::new(
        Box::new(ClientDebug::new(DebugClient::new())),
        ToolingConfig {
            inspect_on_stop: false,
            ..Default::default()
        },
    );
    ui.attach(id, "/w/a.rs").unwrap();
    assert!(!ui.has_ended());
    ui.launch(LaunchOptions::new("/w/app", "/w"), &mut editors);
    let c = ui.backend_mut().protocol_client().unwrap();
    let init = find(&c.drain_outbox(), "initialize");
    reply(c, &init, json!({"supportsConfigurationDoneRequest":true}));
    c.receive(DapMessage::event(1, "initialized", None));
    for message in c.drain_outbox() {
        reply(c, &message, json!({}));
    }
    c.receive(DapMessage::event(
        2,
        "stopped",
        Some(json!({"reason":"step","threadId":1})),
    ));
    let stack = find(&c.drain_outbox(), "stackTrace");
    reply(
        c,
        &stack,
        json!({"stackFrames":[{"id":7,"name":"main","line":2,"column":1,"source":{"path":"/w/a.rs"}}]}),
    );
    ui.pump(10, &mut editors);
    let at = ui.executing().unwrap();
    assert_eq!(
        (at.document, at.line, at.frame, at.thread),
        (Some(id), 1, 7, 1)
    );
    assert_eq!(ui.executing_line(id), Some(1));
    assert_eq!(ui.executing_line(DocumentId(9)), None);

    let waiting = ui.variables(42, false).unwrap();
    assert!(ui.is_pending(waiting));
    assert_eq!(ui.cancel_all(), 1);
    assert!(ui.pending().is_empty());

    ui.relaunch(
        Box::new(ClientDebug::new(DebugClient::new())),
        LaunchOptions::new("/w/app", "/w"),
        &mut editors,
    );
    assert!(ui.executing().is_none());
    assert_eq!(ui.view().state, Some(DebugState::Starting));
    let c = ui.backend_mut().protocol_client().unwrap();
    assert!(
        c.drain_outbox()
            .iter()
            .any(|m| m.command.as_deref() == Some("initialize"))
    );
    assert!(ui.failure().is_none());
}

// -- a transport the host supplies (the browser) ------------------------------------------------------------------

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

struct Wire<M> {
    sent: Vec<M>,
    arrived: VecDeque<M>,
    closed: bool,
}

impl<M> Wire<M> {
    fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            sent: Vec::new(),
            arrived: VecDeque::new(),
            closed: false,
        }))
    }
}

struct Pipe<M>(Rc<RefCell<Wire<M>>>);

impl<M> MessageLink<M> for Pipe<M> {
    fn send(&mut self, message: M) -> bool {
        let mut wire = self.0.borrow_mut();
        !wire.closed && {
            wire.sent.push(message);
            true
        }
    }
    fn receive(&mut self) -> Option<M> {
        self.0.borrow_mut().arrived.pop_front()
    }
    fn is_closed(&self) -> bool {
        self.0.borrow().closed
    }
}

#[test]
fn a_language_client_over_a_host_link_starts_and_stops_with_the_link() {
    let wire = Wire::<JsonRpcMessage>::new();
    let backend = ClientLanguage::start(ClientOptions::new("x", "x", "/w"))
        .with_link(Box::new(Pipe(Rc::clone(&wire))));
    let mut ui = LanguageUi::new(Box::new(backend), Default::default());
    let mut editors: HashMap<DocumentId, CodeEditor> = HashMap::new();
    ui.pump(1, &mut editors);
    let id = wire
        .borrow()
        .sent
        .iter()
        .find_map(|m| match m {
            JsonRpcMessage::Request { id, method, .. } if method == "initialize" => {
                Some(id.clone())
            }
            _ => None,
        })
        .expect("initialize went over the link");
    wire.borrow_mut()
        .arrived
        .push_back(JsonRpcMessage::Response {
            id,
            result: Some(json!({"capabilities":{"textDocumentSync":2}})),
            error: None,
        });
    ui.pump(2, &mut editors);
    assert!(ui.is_ready());
    wire.borrow_mut().closed = true;
    ui.pump(3, &mut editors);
    assert!(!ui.is_ready());
}

#[test]
fn a_debug_client_over_a_host_link_sends_what_it_wants_sent() {
    let wire = Wire::<DapMessage>::new();
    let mut editors: HashMap<DocumentId, CodeEditor> = HashMap::new();
    let mut ui = DebugUi::new(
        Box::new(ClientDebug::new(DebugClient::new()).with_link(Box::new(Pipe(Rc::clone(&wire))))),
        Default::default(),
    );
    ui.launch(LaunchOptions::new("/w/app", "/w"), &mut editors);
    ui.pump(1, &mut editors);
    let init = wire
        .borrow()
        .sent
        .iter()
        .find(|m| m.command.as_deref() == Some("initialize"))
        .cloned()
        .expect("initialize went over the link");
    wire.borrow_mut().arrived.push_back(DapMessage::response(
        50,
        init.seq,
        "initialize",
        true,
        Some(json!({})),
        None,
    ));
    ui.pump(2, &mut editors);
    assert!(
        wire.borrow()
            .sent
            .iter()
            .any(|m| m.command.as_deref() == Some("launch"))
    );
    wire.borrow_mut().closed = true;
    ui.pump(3, &mut editors);
    assert!(ui.has_ended());
    assert!(ui.failure().is_some() || ui.has_ended());
}

// -- language: which errors reach the caller ------------------------------------------------------

// A ready client of a server that offers hierarchies, definitions and renames.
fn client_with_hierarchies() -> LanguageClient {
    let mut client = LanguageClient::new(ClientOptions::new("rust", "rust", "/workspace"));
    client.start();
    let JsonRpcMessage::Request { id, .. } = client.drain_outbox().pop().unwrap() else {
        panic!("expected initialize")
    };
    client.receive(JsonRpcMessage::Response {
        id,
        result: Some(json!({"capabilities":{
            "textDocumentSync":2,
            "definitionProvider":true,
            "renameProvider":{"prepareProvider":true},
            "callHierarchyProvider":true,
            "typeHierarchyProvider":true
        }})),
        error: None,
    });
    // What initialize answered is not what the tests read.
    client.take_replies();
    client
}

// Answers the one request in the outbox with this, and returns the method that was asked and the answer read.
fn answer_last(
    client: &mut LanguageClient,
    result: Option<Value>,
    error: Option<RemoteError>,
) -> (String, Answer) {
    let sent = client.drain_outbox();
    let Some(JsonRpcMessage::Request { id, method, .. }) = sent
        .into_iter()
        .rev()
        .find(|m| matches!(m, JsonRpcMessage::Request { .. }))
    else {
        panic!("nothing was asked")
    };
    client.receive(JsonRpcMessage::Response { id, result, error });
    let mut replies = client.take_replies();
    assert_eq!(replies.len(), 1, "{method} has one reply");
    (method, replies.pop().unwrap().answer)
}

fn refusal() -> RemoteError {
    RemoteError {
        code: -32803,
        message: "the server refuses".into(),
        data: None,
    }
}

fn hierarchy_item() -> HierarchyItem {
    let item = json!({
        "name":"run","kind":12,"uri":"file:///workspace/a.rs",
        "range":{"start":{"line":1,"character":0},"end":{"line":3,"character":1}},
        "selectionRange":{"start":{"line":1,"character":3},"end":{"line":1,"character":6}}
    });
    lsp_navigation::parse_hierarchy_items(&json!([item]))
        .pop()
        .unwrap()
}

#[test]
fn hierarchy_and_call_requests_that_the_server_refuses_fail_with_its_error() {
    let item = hierarchy_item();
    let asks: Vec<(&str, Box<dyn Fn(&mut LanguageClient)>)> = vec![
        (
            "textDocument/prepareCallHierarchy",
            Box::new(|c| {
                c.prepare_call_hierarchy("/workspace/a.rs", 1, 3).unwrap();
            }),
        ),
        ("callHierarchy/incomingCalls", {
            let item = item.clone();
            Box::new(move |c| {
                c.incoming_calls(&item).unwrap();
            })
        }),
        ("callHierarchy/outgoingCalls", {
            let item = item.clone();
            Box::new(move |c| {
                c.outgoing_calls(&item).unwrap();
            })
        }),
        (
            "textDocument/prepareTypeHierarchy",
            Box::new(|c| {
                c.prepare_type_hierarchy("/workspace/a.rs", 1, 3).unwrap();
            }),
        ),
        ("typeHierarchy/supertypes", {
            let item = item.clone();
            Box::new(move |c| {
                c.supertypes(&item).unwrap();
            })
        }),
        ("typeHierarchy/subtypes", {
            let item = item.clone();
            Box::new(move |c| {
                c.subtypes(&item).unwrap();
            })
        }),
    ];
    for (method, ask) in asks {
        let mut client = client_with_hierarchies();
        ask(&mut client);
        let (asked, answer) = answer_last(&mut client, None, Some(refusal()));
        assert_eq!(asked, method);
        match answer {
            Answer::Failed(RequestError::Remote(error)) => {
                assert_eq!(error.code, -32803, "{method}");
                assert_eq!(error.message, "the server refuses", "{method}");
            }
            other => panic!("{method} answered {other:?}"),
        }
    }
}

#[test]
fn hierarchy_and_call_requests_that_succeed_answer_with_their_items() {
    let item = hierarchy_item();
    let mut client = client_with_hierarchies();
    client
        .prepare_call_hierarchy("/workspace/a.rs", 1, 3)
        .unwrap();
    let (_, answer) = answer_last(&mut client, Some(json!([item.raw.clone()])), None);
    let Answer::Hierarchy(items) = answer else {
        panic!("expected items")
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "run");

    client.incoming_calls(&item).unwrap();
    let call = json!([{"from":item.raw.clone(),"fromRanges":[
        {"start":{"line":2,"character":4},"end":{"line":2,"character":7}}]}]);
    let (_, answer) = answer_last(&mut client, Some(call), None);
    assert!(matches!(answer, Answer::Calls(calls) if calls.len() == 1));

    client.supertypes(&item).unwrap();
    let (_, answer) = answer_last(&mut client, Some(json!([item.raw.clone()])), None);
    assert!(matches!(answer, Answer::Hierarchy(items) if items.len() == 1));

    // Nothing to say is an empty answer, not a failure.
    client
        .prepare_type_hierarchy("/workspace/a.rs", 1, 3)
        .unwrap();
    let (_, answer) = answer_last(&mut client, Some(Value::Null), None);
    assert!(matches!(answer, Answer::Hierarchy(items) if items.is_empty()));
}

#[test]
fn a_refused_definition_stays_empty_and_a_refused_prepare_rename_fails() {
    let mut client = client_with_hierarchies();
    client.definition("/workspace/a.rs", 1, 3).unwrap();
    let (method, answer) = answer_last(&mut client, None, Some(refusal()));
    assert_eq!(method, "textDocument/definition");
    assert!(matches!(answer, Answer::Places(places) if places.is_empty()));

    client.prepare_rename("/workspace/a.rs", 1, 3).unwrap();
    let (method, answer) = answer_last(&mut client, None, Some(refusal()));
    assert_eq!(method, "textDocument/prepareRename");
    assert!(matches!(
        answer,
        Answer::Failed(RequestError::Remote(error)) if error.message == "the server refuses"
    ));

    // The rename itself stays silent, as it does in C#.
    client.rename("/workspace/a.rs", 1, 3, "other").unwrap();
    let (method, answer) = answer_last(&mut client, None, Some(refusal()));
    assert_eq!(method, "textDocument/rename");
    assert!(matches!(answer, Answer::Rename(None)));
}

// -- navigation asks as the C# editor does ---------------------------------------------------------------

#[test]
fn references_are_asked_with_the_declaration_among_them() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("fn a() {}"))]);
    let mut ui = LanguageUi::new(started_language(), Default::default());
    ui.attach(id, "/w/a.rs").unwrap();
    let client = ui.backend_mut().protocol_client().unwrap();
    let JsonRpcMessage::Request { id: initialize, .. } = client.drain_outbox().pop().unwrap()
    else {
        panic!("expected initialize")
    };
    client.receive(JsonRpcMessage::Response {
        id: initialize,
        result: Some(json!({"capabilities":{"textDocumentSync":2,"referencesProvider":true}})),
        error: None,
    });
    ui.pump(1, &mut editors);
    ui.navigate(
        id,
        &mut editors,
        TextPosition::new(0, 3),
        NavigationKind::References,
    )
    .unwrap();
    ui.pump(2, &mut editors);
    let asked = ui
        .backend_mut()
        .protocol_client()
        .unwrap()
        .drain_outbox()
        .into_iter()
        .find_map(|m| match m {
            JsonRpcMessage::Request { method, params, .. }
                if method == "textDocument/references" =>
            {
                params
            }
            _ => None,
        })
        .expect("references were asked");
    assert_eq!(asked["context"]["includeDeclaration"], true);
}

#[test]
fn workspace_edit_versions_distinguish_closed_policy_from_stale_open_and_roll_back_on_invalid() {
    let open = DocumentId(1);
    let other = DocumentId(2);
    let mut editors = HashMap::from([
        (open, CodeEditor::new("hello")),
        (other, CodeEditor::new("world")),
    ]);

    let mut ui = LanguageUi::new(
        started_language(),
        ToolingConfig {
            closed_files: horizon_ui::tooling::ClosedFiles::Report,
            ..Default::default()
        },
    );
    ui.attach(open, "/w/open.x").unwrap();
    ui.attach(other, "/w/other.x").unwrap();
    answer_initialize(&mut ui);
    ui.pump(1, &mut editors);

    // Closed file with a version constraint: version can't be validated for a closed doc.
    // Policy is Report, so the open edit applies and closed file is reported (not stale).
    let open_synced = ui.synced_version(open).unwrap() as i32;
    let versioned_closed = parse_workspace_edit(&json!({
        "documentChanges": [
            {
                "textDocument": {"uri":"file:///w/open.x","version": open_synced},
                "edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}},"newText":"HELLO"}]
            },
            {
                "textDocument": {"uri":"file:///w/closed.x","version": 7},
                "edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"x"}]
            }
        ]
    }));
    let applied = ui
        .apply_workspace_edit(&versioned_closed, &mut editors, None)
        .unwrap();
    assert_eq!(applied.documents, vec![open]);
    assert_eq!(applied.elsewhere.len(), 1);
    assert_eq!(std::path::Path::new(&applied.elsewhere[0].0), std::path::Path::new("/w/closed.x"));
    assert_eq!(editors[&open].document().line_at(0), "HELLO");

    // Same shape but reject policy: closed file makes the whole edit fail, no mutation.
    let mut reject_ui = LanguageUi::new(
        started_language(),
        ToolingConfig {
            closed_files: horizon_ui::tooling::ClosedFiles::Reject,
            ..Default::default()
        },
    );
    let open2 = DocumentId(1);
    let mut editors2 = HashMap::from([(open2, CodeEditor::new("hello"))]);
    reject_ui.attach(open2, "/w/open.x").unwrap();
    answer_initialize(&mut reject_ui);
    reject_ui.pump(1, &mut editors2);
    let open2_synced = reject_ui.synced_version(open2).unwrap() as i32;
    let rejected = parse_workspace_edit(&json!({
        "documentChanges": [
            {
                "textDocument": {"uri":"file:///w/open.x","version": open2_synced},
                "edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}},"newText":"HELLO"}]
            },
            {
                "textDocument": {"uri":"file:///w/closed.x","version": 7},
                "edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"x"}]
            }
        ]
    }));
    let err = reject_ui
        .apply_workspace_edit(&rejected, &mut editors2, None)
        .unwrap_err();
    assert!(matches!(err, WorkspaceEditError::Closed { .. }));
    assert_eq!(editors2[&open2].document().line_at(0), "hello");

    // Stale open file version: reject and do not mutate.
    let stale = parse_workspace_edit(&json!({
        "documentChanges": [
            {
                "textDocument": {"uri":"file:///w/open.x","version": 999},
                "edits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}},"newText":"NOPE"}]
            }
        ]
    }));
    let err = ui
        .apply_workspace_edit(&stale, &mut editors, None)
        .unwrap_err();
    assert!(matches!(err, WorkspaceEditError::Stale { .. }));
    assert_eq!(editors[&open].document().line_at(0), "HELLO");

    // Invalid UTF-16 (inside surrogate pair) must fail before mutating any open file.
    editors
        .get_mut(&other)
        .unwrap()
        .document_mut()
        .set_text("😀x".to_owned());
    let invalid_utf16 = parse_workspace_edit(&json!({
        "changes": {
            "file:///w/open.x": [
                {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"newText":"Z"}
            ],
            "file:///w/other.x": [
                {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"newText":"Z"}
            ]
        }
    }));
    let before_open = editors[&open].document().line_at(0).to_owned();
    let before_other = editors[&other].document().line_at(0).to_owned();
    let err = ui
        .apply_workspace_edit(&invalid_utf16, &mut editors, None)
        .unwrap_err();
    assert!(matches!(err, WorkspaceEditError::Invalid { .. }));
    assert_eq!(editors[&open].document().line_at(0), before_open);
    assert_eq!(editors[&other].document().line_at(0), before_other);
}

#[test]
fn debug_scope_view_clears_stale_scopes_on_frame_change_request_and_continue() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("a\nb\nc"))]);
    let mut ui = DebugUi::new(
        Box::new(ClientDebug::new(DebugClient::new())),
        ToolingConfig {
            inspect_on_stop: false,
            ..Default::default()
        },
    );
    ui.attach(id, "/w/a.rs").unwrap();
    ui.launch(LaunchOptions::new("/w/app", "/w"), &mut editors);
    let c = ui.backend_mut().protocol_client().unwrap();
    let init = find(&c.drain_outbox(), "initialize");
    reply(c, &init, json!({"supportsConfigurationDoneRequest":true}));
    c.receive(DapMessage::event(1, "initialized", None));
    for message in c.drain_outbox() {
        reply(c, &message, json!({}));
    }
    c.receive(DapMessage::event(
        2,
        "stopped",
        Some(json!({"reason":"breakpoint","threadId":1})),
    ));
    let stack = find(&c.drain_outbox(), "stackTrace");
    reply(
        c,
        &stack,
        json!({"stackFrames":[{"id":7,"name":"main","line":2,"column":1,"source":{"path":"/w/a.rs"}}]}),
    );
    ui.pump(10, &mut editors);

    let _scope_req = ui.scopes(7).unwrap();
    {
        let c = ui.backend_mut().protocol_client().unwrap();
        let scopes_msg = find(&c.drain_outbox(), "scopes");
        reply(
            c,
            &scopes_msg,
            json!({"scopes":[{"name":"Locals","variablesReference":42,"expensive":false}]}),
        );
    }
    ui.pump(11, &mut editors);
    assert_eq!(ui.view().scopes.len(), 1);
    assert_eq!(ui.view().scopes[0].name, "Locals");

    // Requesting scopes for another frame must not leave stale scopes visible.
    let _pending = ui.scopes(8).unwrap();
    assert!(ui.view().scopes.is_empty());

    // Simulate continue: stale scopes must be cleared.
    {
        let c = ui.backend_mut().protocol_client().unwrap();
        let scope_req2 = c
            .drain_outbox()
            .into_iter()
            .find(|m| m.command.as_deref() == Some("scopes"))
            .expect("second scopes request");
        reply(
            c,
            &scope_req2,
            json!({"scopes":[{"name":"Old","variablesReference":99,"expensive":false}]}),
        );
    }
    ui.pump(12, &mut editors);
    assert_eq!(ui.view().scopes.len(), 1);
    {
        let c = ui.backend_mut().protocol_client().unwrap();
        c.receive(DapMessage::event(
            3,
            "continued",
            Some(json!({"threadId":1})),
        ));
    }
    ui.pump(13, &mut editors);
    assert!(ui.view().scopes.is_empty());
}
