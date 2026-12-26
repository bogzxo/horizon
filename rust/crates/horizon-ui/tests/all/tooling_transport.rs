//! Protocol-driven sources for LanguageServerCompletionRangeTests, Pass5ToolingTests,
//! DebugSessionBreakpointTests and DebugSessionPauseRaceTests.
use horizon_text::{TextDocument, TextEdit, TextPosition};
use horizon_tooling::{lsp_features::parse_workspace_edit, *};
use horizon_ui::{
    editor::CodeEditor,
    multibuffer::{MultibufferExcerpt, UiMultibuffer, shared_document},
    tooling::*,
};
use serde_json::{Value, json};
use std::collections::HashMap;

fn language() -> Box<dyn LanguageBackend> {
    Box::new(ClientLanguage::start(ClientOptions::new(
        "rust",
        "rust",
        "/workspace",
    )))
}
fn handshake(ui: &mut LanguageUi, encoding: &str) {
    let client = ui.backend_mut().protocol_client().unwrap();
    let JsonRpcMessage::Request { id, method, .. } = client.drain_outbox().pop().unwrap() else {
        panic!("expected initialize")
    };
    assert_eq!(method, "initialize");
    client.receive(JsonRpcMessage::Response{id,result:Some(json!({"capabilities":{"positionEncoding":encoding,"textDocumentSync":2,"completionProvider":{}}})),error:None});
}
#[test]
fn incremental_change_uses_old_text_and_negotiated_columns() {
    for (kind, start) in [("utf-8", 5), ("utf-16", 3), ("utf-32", 2)] {
        let mut sync = DocumentSync::new();
        sync.set_sync_from_capabilities(Some(
            &json!({"positionEncoding":kind,"textDocumentSync":2}),
        ));
        sync.open_lines("file:///a", "rust", vec!["a\u{1F600}Z".into()]);
        let (_, msg) = sync
            .change_lines("file:///a", vec!["a\u{1F600}x".into()])
            .unwrap();
        let range = &msg["contentChanges"][0]["range"];
        assert_eq!(range["start"]["character"], start);
        assert_eq!(range["end"]["character"], start + 1);
        sync.change("file:///a", "b\r\na\u{1F600}Y".into()).unwrap();
        let (_, msg) = sync.change("file:///a", "b\r\na\u{1F600}Q".into()).unwrap();
        assert_eq!(
            msg["contentChanges"][0]["range"]["start"],
            json!({"line":1,"character":start})
        );
    }
}
#[test]
fn reconnect_opens_current_text_and_rejects_cancelled_completions() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("a\u{1F600}x"))]);
    let p = TextPosition::new(0, 6);
    editors.get_mut(&id).unwrap().document_mut().set_caret(p, p);
    let mut ui = LanguageUi::new(language(), Default::default());
    ui.attach(id, "/workspace/a.rs").unwrap();
    handshake(&mut ui, "utf-8");
    ui.pump(1, &mut editors);
    let old = ui
        .complete(id, &mut editors, CompletionTrigger::Invoked)
        .unwrap();
    assert!(ui.cancel(old));
    let ticket = ui
        .complete(id, &mut editors, CompletionTrigger::Invoked)
        .unwrap();
    let client = ui.backend_mut().protocol_client().unwrap();
    let out = client.drain_outbox();
    assert!(
        out.iter().any(
            |m| matches!(m,JsonRpcMessage::Notification{method,..} if method=="$/cancelRequest")
        )
    );
    assert!(out.iter().any(|m|matches!(m,JsonRpcMessage::Request{method,params:Some(p),..} if method=="textDocument/completion" && p["position"]["character"]==6)));
    for (id, label) in [(ticket, "xyz"), (old, "stale")] {
        client.receive(JsonRpcMessage::Response {
            id: id.into(),
            result: Some(json!([{"label":label}])),
            error: None,
        });
    }
    ui.pump(2, &mut editors);
    assert_eq!(editors[&id].services().completions().len(), 1);
    ui.backend_mut()
        .protocol_client()
        .unwrap()
        .closed(Some("pipe closed"));
    ui.pump(3, &mut editors);
    assert!(!ui.is_ready());
    ui.reconnect(language(), &mut editors);
    assert!(editors[&id].services().completions().is_empty());
    handshake(&mut ui, "utf-32");
    ui.pump(4, &mut editors);
    assert!(ui.backend_mut().protocol_client().unwrap().drain_outbox().iter().any(|m|matches!(m,JsonRpcMessage::Notification{method,params:Some(p)} if method=="textDocument/didOpen" && p["textDocument"]["text"]=="a\u{1F600}x")));
}
#[test]
fn reject_entire_workspace_edit_if_one_document_is_stale_malformed_or_read_only() {
    let (a, b) = (DocumentId(1), DocumentId(2));
    let mut editors = HashMap::from([(a, CodeEditor::new("a")), (b, CodeEditor::new("b"))]);
    let mut ui = LanguageUi::new(language(), Default::default());
    ui.attach(a, "/workspace/a.rs").unwrap();
    ui.attach(b, "/workspace/b.rs").unwrap();
    handshake(&mut ui, "utf-16");
    ui.pump(0, &mut editors);
    let replace = json!({"newText":"X","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}});
    let mut change = json!({"documentChanges":[{"textDocument":{"uri":"file:///workspace/a.rs"},"edits":[replace]},{"textDocument":{"uri":"file:///workspace/b.rs","version":999},"edits":[replace]}]});
    assert!(
        ui.apply_workspace_edit(&parse_workspace_edit(&change), &mut editors, None)
            .is_err()
    );
    change["documentChanges"][1]["textDocument"]["version"] = Value::Null;
    editors.get_mut(&b).unwrap().read_only = true;
    assert!(
        ui.apply_workspace_edit(&parse_workspace_edit(&change), &mut editors, None)
            .is_err()
    );
    editors.get_mut(&b).unwrap().read_only = false;
    change["documentChanges"][1]["edits"] = json!([{}]);
    assert!(
        ui.apply_workspace_edit(&parse_workspace_edit(&change), &mut editors, None)
            .is_err()
    );
    assert_eq!(editors[&a].document().line_at(0), "a");
    change["documentChanges"][1]["edits"] = json!([replace]);
    ui.apply_workspace_edit(&parse_workspace_edit(&change), &mut editors, None)
        .unwrap();
    assert_eq!(editors[&a].document().line_at(0), "X");
    assert_eq!(editors[&b].document().line_at(0), "X");
}
#[test]
fn opposite_external_edits_preserve_the_excerpt_between_them() {
    let doc = shared_document(TextDocument::from_text("a\nb\nc\nd\ne"));
    let mut multi = UiMultibuffer::new();
    multi.add_excerpt(MultibufferExcerpt::new(doc.clone(), "c", None, 2, 2));
    let pos = |line| TextPosition::new(line, 0);
    assert!(doc.borrow_mut().apply_edits(&[
        TextEdit {
            start: pos(0),
            end: pos(0),
            text: "new\n".into()
        },
        TextEdit {
            start: pos(3),
            end: pos(4),
            text: String::new()
        }
    ]));
    assert!(multi.sync());
    assert_eq!(multi.excerpt(0).unwrap().start_line, 3);
    assert!(!multi.sync());
}
fn answer(client: &mut DebugClient, request: &DapMessage, body: Value) {
    client.receive(DapMessage::response(
        100 + request.seq,
        request.seq,
        request.command.clone().unwrap(),
        true,
        Some(body),
        None,
    ));
}
fn request(client: &mut DebugClient, command: &str) -> DapMessage {
    client
        .drain_outbox()
        .into_iter()
        .find(|m| m.command.as_deref() == Some(command))
        .unwrap_or_else(|| panic!("missing {command}"))
}
#[test]
fn pause_race_and_frame_handles_follow_the_current_stop() {
    let id = DocumentId(1);
    let mut editors = HashMap::from([(id, CodeEditor::new("a\nb"))]);
    editors
        .get_mut(&id)
        .unwrap()
        .services_mut()
        .toggle_breakpoint(1);
    let mut ui = DebugUi::new(
        Box::new(ClientDebug::new(DebugClient::new())),
        ToolingConfig {
            inspect_on_stop: false,
            ..Default::default()
        },
    );
    ui.attach(id, "/workspace/a.rs").unwrap();
    ui.launch(
        LaunchOptions::new("/workspace/app", "/workspace"),
        &mut editors,
    );
    let c = ui.backend_mut().protocol_client().unwrap();
    let init = request(c, "initialize");
    answer(
        c,
        &init,
        json!({"supportsConfigurationDoneRequest":true,"supportsCancelRequest":true}),
    );
    let launch = request(c, "launch");
    c.receive(DapMessage::event(2, "initialized", None));
    for message in c.drain_outbox() {
        if message.command.as_deref() == Some("setBreakpoints") {
            assert_eq!(
                message.arguments.as_ref().unwrap()["breakpoints"][0]["line"],
                2
            );
            answer(
                c,
                &message,
                json!({"breakpoints":[{"verified":true,"line":2}]}),
            );
        } else {
            answer(c, &message, json!({}));
        }
    }
    answer(c, &launch, json!({}));
    ui.pump(10, &mut editors);
    ui.command(DebugCommand::Pause);
    let c = ui.backend_mut().protocol_client().unwrap();
    let threads = request(c, "threads");
    c.receive(DapMessage::event(
        3,
        "continued",
        Some(json!({"threadId":41})),
    ));
    answer(c, &threads, json!({"threads":[{"id":41,"name":"main"}]}));
    let pause = request(c, "pause");
    assert_eq!(pause.arguments.as_ref().unwrap()["threadId"], 41);
    answer(c, &pause, json!({}));
    c.receive(DapMessage::event(
        4,
        "stopped",
        Some(json!({"reason":"breakpoint","threadId":41})),
    ));
    let stack = request(c, "stackTrace");
    answer(
        c,
        &stack,
        json!({"stackFrames":[{"id":7,"name":"main","line":2,"column":1,"source":{"path":"/workspace/a.rs"}}]}),
    );
    ui.pump(20, &mut editors);
    assert_eq!(ui.view().stopped.as_ref().unwrap().frames[0].id, 7);
    ui.scopes(7).unwrap();
    let c = ui.backend_mut().protocol_client().unwrap();
    let scopes = request(c, "scopes");
    answer(
        c,
        &scopes,
        json!({"scopes":[{"name":"Local","variablesReference":42,"expensive":false}]}),
    );
    ui.pump(30, &mut editors);
    assert_eq!(ui.view().scopes.len(), 1);
    let active = ui.variables(42, false).unwrap();
    let c = ui.backend_mut().protocol_client().unwrap();
    let request_now = request(c, "variables");
    answer(
        c,
        &request_now,
        json!({"variables":[{"name":"x","value":"1","variablesReference":0}]}),
    );
    ui.pump(31, &mut editors);
    let mut delivered = false;
    while let Some(event) = ui.take_event() {
        if let DebugUiEvent::Answer {
            ticket,
            answer: DebugAnswer::Variables(values),
        } = event
        {
            delivered = ticket == active
                && values
                    .first()
                    .is_some_and(|v| v.name == "x" && v.value == "1");
        }
    }
    assert!(delivered);
    let retired = ui.variables(42, false).unwrap();
    let old = request(ui.backend_mut().protocol_client().unwrap(), "variables");
    assert!(ui.cancel(retired));
    let c = ui.backend_mut().protocol_client().unwrap();
    assert_eq!(
        request(c, "cancel").arguments.unwrap()["requestId"],
        old.seq
    );
    answer(c, &old, json!({"variables":[]}));
    ui.variables(42, false).unwrap();
    let c = ui.backend_mut().protocol_client().unwrap();
    let variables = request(c, "variables");
    c.receive(DapMessage::event(
        5,
        "continued",
        Some(json!({"threadId":41})),
    ));
    answer(
        c,
        &variables,
        json!({"variables":[{"name":"x","value":"2","variablesReference":0}]}),
    );
    ui.pump(40, &mut editors);
    assert!(ui.view().stopped.is_none() && ui.view().scopes.is_empty());
    let c = ui.backend_mut().protocol_client().unwrap();
    c.receive(DapMessage::event(
        6,
        "stopped",
        Some(json!({"reason":"pause","threadId":41})),
    ));
    let stack = request(c, "stackTrace");
    answer(
        c,
        &stack,
        json!({"stackFrames":[{"id":8,"name":"main","line":2,"column":1}]}),
    );
    ui.pump(41, &mut editors);
    ui.command(DebugCommand::StepOver);
    let next = request(ui.backend_mut().protocol_client().unwrap(), "next");
    assert_eq!(next.arguments.unwrap()["threadId"], 41);
    while let Some(event) = ui.take_event() {
        assert!(!matches!(
            event,
            DebugUiEvent::Answer {
                answer: DebugAnswer::Variables(_),
                ..
            }
        ));
    }
}

/// The language a source file is, by its extension, for the ids an LSP client opens documents with.
#[cfg(not(target_arch = "wasm32"))]
fn language_of(file: &str) -> (&'static str, &'static str) {
    match std::path::Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
    {
        Some("cs") => ("csharp", "csharp"),
        Some("rs") => ("rust", "rust"),
        Some("py") => ("python", "python"),
        Some("ts") => ("typescript", "typescript"),
        other => panic!("HORIZON_LSP_FILE has no known language: {other:?}"),
    }
}

/// Starts a real stdio server on a disposable project and checks the negotiated document lifecycle and a real answer.
/// `HORIZON_LSP_FILE` is a file of the project, `HORIZON_LSP_NEEDLE` (default `Greeter.Greet`) text in it, the
/// name at its end is hovered and completed after the dot.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires HORIZON_LSP pointing at an installed stdio server and HORIZON_LSP_FILE in a disposable project"]
fn native_language_server_lifecycle() {
    use std::time::Duration;
    let file = std::env::var("HORIZON_LSP_FILE").unwrap();
    let needle = std::env::var("HORIZON_LSP_NEEDLE").unwrap_or_else(|_| "Greeter.Greet".into());
    let root = std::path::Path::new(&file)
        .parent()
        .unwrap()
        .to_str()
        .unwrap();
    let (name, id) = language_of(&file);
    let server = LanguageServer::start(
        ClientOptions::new(name, id, root),
        &std::env::var("HORIZON_LSP").unwrap(),
        &[],
    )
    .unwrap();
    assert!(
        server.wait_ready(Duration::from_secs(30)),
        "the server never answered initialize"
    );
    let encoding = server.position_encoding();
    assert!(matches!(
        encoding,
        PositionEncodingKind::Utf8 | PositionEncodingKind::Utf16 | PositionEncodingKind::Utf32
    ));
    assert!(server.offers("hoverProvider"), "no hover offered");
    assert!(server.offers("completionProvider"), "no completion offered");

    let text = std::fs::read_to_string(&file).unwrap();
    server.open(&file, &text);
    let opened = server.document_version(&file).expect("document opened");

    // The line of the needle and the columns of the dot and of the name after it, the text is ASCII so every
    // negotiated encoding counts the same.
    let (line, row) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains(&needle))
        .expect("the needle is in the file");
    let at = row.find(&needle).unwrap();
    let dot = at + needle.rfind('.').expect("needle is `Type.Member`");
    let (line, dot) = (line as u32, dot as u32);

    // An edit that changes nothing in meaning is a new version of the document, seen by the server.
    let edited = format!("{text}\n");
    server.change(&file, &edited);
    assert!(server.document_version(&file).unwrap() > opened);
    server.change(&file, &text);

    // Hover on the member is answered with text that names it.
    let hover = server
        .hover(&file, line, dot + 2)
        .expect("hover was offered")
        .wait(Duration::from_secs(30))
        .expect("hover answered in time")
        .hover()
        .expect("hover has content");
    assert!(
        hover.contains(&needle[needle.rfind('.').unwrap() + 1..]),
        "hover does not name the member: {hover}"
    );

    // Completion after the dot offers the member of the type.
    let items = server
        .complete(&file, line, dot + 1, dot + 1, CompletionTrigger::Invoked)
        .wait(Duration::from_secs(30))
        .expect("completion answered in time")
        .completions()
        .expect("completion has items")
        .items;
    let member = &needle[needle.rfind('.').unwrap() + 1..];
    assert!(
        items.iter().any(|i| i.text == member),
        "completion does not offer {member}"
    );

    server.close(&file);
    assert!(server.document_version(&file).is_none());
    server.dispose();
    assert!(!server.is_ready());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires HORIZON_DAP pointing at a CoreCLR stdio adapter and HORIZON_DEBUGGEE pointing at a disposable local program"]
fn native_debug_adapter_lifecycle() {
    use std::time::Duration;
    let app = std::env::var("HORIZON_DEBUGGEE").unwrap();
    let dir = std::path::Path::new(&app)
        .parent()
        .unwrap()
        .to_str()
        .unwrap();
    let adapter = DebugSession::start(
        &std::env::var("HORIZON_DAP").unwrap(),
        &["--interpreter=vscode".into()],
        true,
    )
    .unwrap();
    adapter.launch(LaunchOptions::new(&app, dir), vec![]);
    assert!(adapter.wait_started(Duration::from_secs(20)));
    adapter.stop();
    adapter.dispose();
    assert_eq!(adapter.state(), DebugState::Ended);
}

#[test]
fn shutdown_during_initialize_never_reopens_or_loses_pending_requests() {
    let mut c = LanguageClient::new(ClientOptions::new("rust", "rust", "/workspace"));
    let init = c.start();
    c.drain_outbox();
    let request = c.complete("/workspace/a.rs", 0, 0, 0, CompletionTrigger::Invoked, 0);
    let end = c.shutdown().unwrap();
    c.receive(JsonRpcMessage::Response {
        id: init.into(),
        result: Some(json!({"capabilities":{}})),
        error: None,
    });
    assert_eq!(c.state(), ClientState::ShuttingDown);
    let out = c.drain_outbox();
    assert!(
        out.iter()
            .any(|m| matches!(m,JsonRpcMessage::Request{method,..} if method=="shutdown"))
    );
    assert!(!out.iter().any(
        |m| matches!(m,JsonRpcMessage::Request{method,..} if method=="textDocument/completion")
    ));
    c.receive(JsonRpcMessage::Response {
        id: end.into(),
        result: Some(Value::Null),
        error: None,
    });
    assert_eq!(c.state(), ClientState::Stopped);
    assert!(
        c.take_replies()
            .iter()
            .any(|r| r.id == request && matches!(r.answer, Answer::Failed(_)))
    );
    assert!(
        c.drain_outbox()
            .iter()
            .any(|m| matches!(m,JsonRpcMessage::Notification{method,..} if method=="exit"))
    );
}
#[test]
fn external_writer_at_caret_invalidates_both_prediction_and_ghost() {
    let mut editor = CodeEditor::new("x");
    let p = editor.document().caret();
    let edit = |s: &str| TextEdit {
        start: p,
        end: p,
        text: s.into(),
    };
    assert!(editor.set_prediction(vec![edit("predicted")], None));
    assert!(editor.apply_shared_edits(&[edit("actual")]));
    assert!(editor.prediction_text().is_none());
    assert!(editor.services().inline_completion().is_none());
}
