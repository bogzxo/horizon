use std::io::{self, Cursor, Read};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use serde_json::json;

use crate::framing::{ContentLengthReader, ContentLengthWriter};
use crate::jsonrpc::{JsonRpcCodec, JsonRpcId, JsonRpcMessage, ResponseCorrelator};
use crate::lsp::{
    Diagnostic, LspNotification, LspPosition, LspRange, PublishDiagnosticsParams,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    VersionedTextDocumentIdentifier,
};

struct Trickle {
    bytes: Vec<u8>,
    at: usize,
    most: usize,
}

impl Trickle {
    fn new(bytes: Vec<u8>, most: usize) -> Self {
        Self {
            bytes,
            at: 0,
            most: most.max(1),
        }
    }
}

impl Read for Trickle {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.bytes.len().saturating_sub(self.at);
        if remaining == 0 {
            return Ok(0);
        }
        let n = remaining.min(buf.len()).min(self.most);
        buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

fn body(reader: &mut ContentLengthReader<impl Read>, over_blank_lines_first: bool) -> String {
    let len = reader
        .read_headers(over_blank_lines_first)
        .unwrap()
        .unwrap();
    let bytes = reader.read_body(len as usize).unwrap().unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn messages_are_read_whole_however_the_bytes_come() {
    // Sizes that split a character between its bytes in every place: 1 splits all, 2 and 3 and 7 the
    // two and four byte ones at different offsets
    for most in [1usize, 2, 3, 7, 100000] {
        let big = "x".repeat(40_000);
        // `{"b":"h\u{e9}\u{e9}"}` is 11 characters and 13 bytes, which the header counts. The last message
        // has a character of four bytes, 14 bytes for 11 characters.
        let b = "{\"b\":\"h\u{e9}\u{e9}\"}";
        let d = "{\"d\":\"a\u{1F600}b\"}";
        assert_eq!((b.chars().count(), b.len()), (11, 13));
        assert_eq!((d.chars().count(), d.len()), (11, 14));
        let text = format!(
            "Content-Length: 7\r\n\r\n{{\"a\":1}}content-length:   13  \r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{b}Content-Length: {}\n\n{{\"c\":\"{}\"}}Content-Length: 2\r\r\n\r\n{{}}Content-Length: 14\r\n\r\n{d}",
            big.len() + 8,
            big
        );
        let mut reader = ContentLengthReader::new(Trickle::new(text.into_bytes(), most));
        assert_eq!(body(&mut reader, false), "{\"a\":1}");
        assert_eq!(body(&mut reader, false), b);
        assert_eq!(body(&mut reader, false), format!("{{\"c\":\"{}\"}}", big));
        assert_eq!(body(&mut reader, false), "{}");
        assert_eq!(body(&mut reader, false), d);
        assert_eq!(reader.read_headers(false).unwrap(), None);
    }
}

#[test]
fn no_length_and_leading_blank_lines_match_csharp_behavior() {
    let mut reader = ContentLengthReader::new(Trickle::new(b"X-Other: 1\r\n\r\n".to_vec(), 3));
    assert_eq!(reader.read_headers(false).unwrap(), Some(-1));

    let mut reader = ContentLengthReader::new(Trickle::new(
        b"\r\n\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        3,
    ));
    assert_eq!(body(&mut reader, true), "{}");
}

#[test]
fn end_of_stream_in_message_is_end() {
    let mut reader = ContentLengthReader::new(Trickle::new(
        b"Content-Length: 10\r\n\r\n{\"a\"".to_vec(),
        4,
    ));
    assert_eq!(reader.read_headers(false).unwrap(), Some(10));
    assert!(reader.read_body(10).unwrap().is_none());

    let mut reader = ContentLengthReader::new(Trickle::new(b"Content-Len".to_vec(), 4));
    assert_eq!(reader.read_headers(false).unwrap(), None);
}

#[test]
fn message_is_written_with_byte_length_and_read_back() {
    let mut out = Cursor::new(Vec::new());
    let mut writer = ContentLengthWriter::new(&mut out);
    writer.make(&json!({"text": "h\u{e9}llo"})).unwrap();
    writer.write().unwrap();
    writer.make(&json!({"n": 2})).unwrap();
    writer.write().unwrap();
    let bytes = out.into_inner();
    let written = String::from_utf8(bytes.clone()).unwrap();
    let first_body_start = written.find("\r\n\r\n").unwrap() + 4;
    let second_header_start =
        written[first_body_start..].find("Content-Length:").unwrap() + first_body_start;
    let first_body = &written[first_body_start..second_header_start];
    // The length is of bytes: the body has a character of two
    assert!(first_body.chars().count() < first_body.len());
    let expected = format!("Content-Length: {}\r\n\r\n", first_body.as_bytes().len());
    assert!(written.starts_with(&expected));
    assert!(written.ends_with("Content-Length: 7\r\n\r\n{\"n\":2}"));

    let mut reader = ContentLengthReader::new(Cursor::new(bytes));
    let a = body(&mut reader, false);
    let b = body(&mut reader, false);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&a).unwrap()["text"],
        "h\u{e9}llo"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&b).unwrap()["n"],
        2
    );
}

#[test]
fn content_length_header_edge_cases() {
    let cases = [
        ("cOnTeNt-LeNgTh:\t 0 \r\n\r\n", Some(0i64)),
        ("Content-Length:   42\t\r\n\r\n", Some(42)),
        ("Content-Length: -5\r\n\r\n", Some(-1)),
        ("Content-Length: 12abc\r\n\r\n", Some(-1)),
        ("Content-Length: 99999999999999999999\r\n\r\n", Some(-1)),
        ("Content-Length:   \r\n\r\n", Some(-1)),
        (
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
            Some(-1),
        ),
    ];
    for (raw, expected) in cases {
        let mut reader = ContentLengthReader::new(Cursor::new(raw.as_bytes().to_vec()));
        assert_eq!(
            reader.read_headers(false).unwrap(),
            expected,
            "case: {raw:?}"
        );
    }
}

#[test]
fn zero_length_body_and_leading_blank_lines() {
    let bytes = b"\r\n\nContent-Length: 0\r\n\r\nContent-Length: 2\r\n\r\n{}".to_vec();
    let mut reader = ContentLengthReader::new(Cursor::new(bytes));
    assert_eq!(reader.read_headers(true).unwrap(), Some(0));
    let empty = reader.read_body(0).unwrap().unwrap();
    assert!(empty.is_empty());
    assert_eq!(reader.read_headers(false).unwrap(), Some(2));
    let body = reader.read_body(2).unwrap().unwrap();
    assert_eq!(std::str::from_utf8(body).unwrap(), "{}");
}

#[test]
fn jsonrpc_message_roundtrip_and_correlation() {
    let mut corr = ResponseCorrelator::new();
    let id = corr.next_id();
    corr.register(id.clone(), "workspace/symbol");
    assert_eq!(corr.pending_len(), 1);
    let req = JsonRpcMessage::Request {
        id: id.clone(),
        method: "workspace/symbol".into(),
        params: Some(json!({"query":"a"})),
    };
    let value = req.to_value();
    let parsed = JsonRpcMessage::from_value(value).unwrap();
    match parsed {
        JsonRpcMessage::Request {
            id: rid,
            method,
            params,
        } => {
            assert_eq!(rid, id);
            assert_eq!(method, "workspace/symbol");
            assert_eq!(params.unwrap()["query"], "a");
        }
        _ => panic!("expected request"),
    }
    assert_eq!(corr.complete(&id).as_deref(), Some("workspace/symbol"));
    assert_eq!(corr.pending_len(), 0);

    let resp = JsonRpcMessage::Response {
        id: JsonRpcId::I64(7),
        result: Some(json!({"ok":true})),
        error: None,
    };
    let parsed = JsonRpcMessage::from_value(resp.to_value()).unwrap();
    match parsed {
        JsonRpcMessage::Response { id, result, error } => {
            assert_eq!(id, JsonRpcId::I64(7));
            assert_eq!(result.unwrap()["ok"], true);
            assert!(error.is_none());
        }
        _ => panic!("expected response"),
    }
}

#[test]
fn lsp_sync_and_diagnostics_shapes() {
    let open = LspNotification::did_open(TextDocumentItem::new(
        "file:///tmp/a.rs",
        "rust",
        1,
        "fn main() {}",
    ));
    assert_eq!(open.0, "textDocument/didOpen");
    assert_eq!(open.1["textDocument"]["version"], 1);

    let change = LspNotification::did_change(
        VersionedTextDocumentIdentifier::new("file:///tmp/a.rs", 2),
        vec![TextDocumentContentChangeEvent::incremental(
            LspRange::new(LspPosition::new(0, 0), LspPosition::new(0, 2)),
            "pub",
        )],
    );
    assert_eq!(change.0, "textDocument/didChange");
    assert_eq!(change.1["contentChanges"][0]["range"]["start"]["line"], 0);

    let close = LspNotification::did_close(TextDocumentIdentifier::new("file:///tmp/a.rs"));
    assert_eq!(close.0, "textDocument/didClose");

    let diag = Diagnostic::new(
        LspRange::new(LspPosition::new(1, 2), LspPosition::new(1, 5)),
        "oops",
    );
    let params = PublishDiagnosticsParams::new("file:///tmp/a.rs", vec![diag]);
    let (method, payload) = LspNotification::publish_diagnostics(params);
    assert_eq!(method, "textDocument/publishDiagnostics");
    assert_eq!(payload["diagnostics"][0]["message"], "oops");
    assert_eq!(payload["diagnostics"][0]["range"]["start"]["line"], 1);
}

#[test]
fn jsonrpc_codec_roundtrip() {
    let mut bytes = Cursor::new(Vec::new());
    {
        let mut codec = JsonRpcCodec::new(Cursor::new(Vec::<u8>::new()), &mut bytes);
        codec
            .write_request(
                JsonRpcId::I64(1),
                "initialize",
                Some(json!({"capabilities":{}})),
            )
            .unwrap();
        codec
            .write_notification("initialized", Some(json!({})))
            .unwrap();
    }
    let bytes = bytes.into_inner();
    let mut codec = JsonRpcCodec::new(Cursor::new(bytes), Cursor::new(Vec::new()));
    let msg1 = codec.read_message().unwrap().unwrap();
    let msg2 = codec.read_message().unwrap().unwrap();
    match msg1 {
        JsonRpcMessage::Request { id, method, .. } => {
            assert_eq!(id, JsonRpcId::I64(1));
            assert_eq!(method, "initialize");
        }
        _ => panic!("expected request"),
    }
    match msg2 {
        JsonRpcMessage::Notification { method, .. } => assert_eq!(method, "initialized"),
        _ => panic!("expected notification"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native_connection_tests {
    use super::*;
    use crate::dap::DapConnection;
    use crate::jsonrpc::JsonRpcConnection;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let t = thread::spawn(move || TcpStream::connect(addr).unwrap());
        let a = listener.accept().unwrap().0;
        let b = t.join().unwrap();
        a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (a, b)
    }

    #[test]
    fn jsonrpc_connection_request_response_and_dispose() {
        let (server, client) = tcp_pair();
        let (mut server_read, mut server_write) = (server.try_clone().unwrap(), server);
        // The server keeps its end open until the test has disposed, so a slow machine cannot see the peer close
        // the connection before the closed handler is set.
        let (release, released) = std::sync::mpsc::channel::<()>();
        let server_thread = thread::spawn(move || {
            // Read one request, send response.
            let mut reader = ContentLengthReader::new(&mut server_read);
            let msg = reader.read_message(false).unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_slice(&msg).unwrap();
            let id = value["id"].as_i64().unwrap();
            assert_eq!(value["method"], "ping");
            let mut writer = ContentLengthWriter::new(&mut server_write);
            writer
                .write_message(&json!({"jsonrpc":"2.0","id":id,"result":{"ok":true}}))
                .unwrap();
            let _ = released.recv_timeout(Duration::from_secs(30));
        });

        let conn = JsonRpcConnection::new(client.try_clone().unwrap(), client);
        let result = conn.request("ping", Some(json!({"x":1}))).unwrap();
        assert_eq!(result["ok"], true);

        let closed = Arc::new(AtomicUsize::new(0));
        let closed2 = closed.clone();
        conn.on_closed(move |_| {
            closed2.fetch_add(1, Ordering::SeqCst);
        });
        conn.dispose();
        conn.dispose();
        assert!(conn.is_closed());
        // closed callback may have fired once
        for _ in 0..20 {
            if closed.load(Ordering::SeqCst) == 1 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        let err = conn.request("after", None).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("gone") || msg.contains("Closed") || msg.contains("closed"));
        release.send(()).unwrap();
        server_thread.join().unwrap();
    }

    #[test]
    fn jsonrpc_connection_fails_pending_on_dispose() {
        let (server, client) = tcp_pair();
        // Server reads but never responds.
        let mut server_read = server.try_clone().unwrap();
        let _server_thread = thread::spawn(move || {
            let mut reader = ContentLengthReader::new(&mut server_read);
            let _ = reader.read_message(false);
            // keep socket alive until test ends
            thread::sleep(Duration::from_millis(500));
        });
        let conn = Arc::new(JsonRpcConnection::new(client.try_clone().unwrap(), client));
        let conn_for_req = conn.clone();
        let handle = thread::spawn(move || conn_for_req.request("never", None));
        thread::sleep(Duration::from_millis(50));
        conn.dispose();
        let res = handle.join().unwrap();
        assert!(res.is_err());
        assert!(conn.is_closed());
    }

    #[test]
    fn dap_connection_request_response() {
        let (server, client) = tcp_pair();
        let (mut server_read, mut server_write) = (server.try_clone().unwrap(), server);
        let server_thread = thread::spawn(move || {
            let mut reader = ContentLengthReader::new(&mut server_read);
            // initialize request
            let msg = reader.read_message(true).unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_slice(&msg).unwrap();
            assert_eq!(value["command"], "initialize");
            let seq = value["seq"].as_i64().unwrap();
            let mut writer = ContentLengthWriter::new(&mut server_write);
            writer
                .write_message(&json!({
                    "seq": 1,
                    "type": "response",
                    "request_seq": seq,
                    "command": "initialize",
                    "success": true,
                    "body": {"supportsConfigurationDoneRequest": true}
                }))
                .unwrap();
        });

        let conn = DapConnection::new(client.try_clone().unwrap(), client);
        let result = conn
            .request("initialize", Some(json!({"adapterID":"coreclr"})))
            .unwrap()
            .unwrap();
        assert_eq!(result["supportsConfigurationDoneRequest"], true);
        conn.dispose();
        assert!(conn.is_closed());
        server_thread.join().unwrap();
    }
}

#[test]
fn what_is_asked_while_a_server_starts_is_answered_when_it_is_there() {
    use crate::{Answer, ClientOptions, LanguageClient};
    let path = "/workspace/a.txt";
    let mut client = LanguageClient::new(ClientOptions::new("fake", "fake", "/workspace"));
    client.start();
    let JsonRpcMessage::Request { id, .. } = client.drain_outbox().pop().unwrap() else {
        panic!("initialize")
    };
    client.open(path, "a\n");
    let definition = client.definition(path, 0, 1).expect("asked");
    let implementation = client.implementation(path, 0, 1).expect("asked");
    let hover = client.hover(path, 0, 1).expect("asked");
    client.cancel(hover);
    assert!(client.drain_outbox().is_empty());
    client.take_replies();
    client.receive(JsonRpcMessage::Response {
        id,
        result: Some(json!({"capabilities":{"textDocumentSync":1,"definitionProvider":true}})),
        error: None,
    });
    let sent = client.drain_outbox();
    let sent: Vec<_> = sent
        .iter()
        .filter_map(|message| match message {
            JsonRpcMessage::Request { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [JsonRpcId::I64(definition)]);
    // The server does not look for implementations, and says so by itself only when it is asked.
    let replies = client.take_replies();
    let failed = |reply: &&crate::Reply| matches!(reply.answer, Answer::Failed(_));
    let failed: Vec<_> = replies
        .iter()
        .filter(failed)
        .map(|reply| reply.id)
        .collect();
    assert_eq!(failed, [implementation]);
    assert!(client.implementation(path, 0, 1).is_none());
}

#[test]
fn language_server_completion_queues_behind_open_preserves_order_ranges_and_trigger() {
    use crate::{ClientOptions, CompletionTrigger, LanguageClient};
    let path = "/workspace/complete.fake";
    let mut client = LanguageClient::new(ClientOptions::new("fake", "fake", "/workspace"));
    client.start();
    let JsonRpcMessage::Request { id, .. } = client.drain_outbox().pop().unwrap() else {
        panic!("initialize")
    };
    client.open(path, "a\n");
    let mut ticket = client.complete(path, 0, 1, 0, CompletionTrigger::Invoked, 0);
    assert!(client.drain_outbox().is_empty());
    client.receive(JsonRpcMessage::Response {
        id,
        result: Some(json!({"capabilities":{"textDocumentSync":1}})),
        error: None,
    });
    for start in 0..=2 {
        if start != 0 {
            ticket = client.complete(
                path,
                0,
                start,
                start,
                if start == 2 {
                    CompletionTrigger::Character('.')
                } else {
                    CompletionTrigger::Invoked
                },
                start as u64,
            );
        }
        let sent = client.drain_outbox();
        let index=sent.iter().position(|m|matches!(m,JsonRpcMessage::Request{method,..} if method=="textDocument/completion")).unwrap();
        if start == 0 {
            assert!(sent[..index].iter().any(|m|matches!(m,JsonRpcMessage::Notification{method,..} if method=="textDocument/didOpen")));
        }
        let JsonRpcMessage::Request { id, params, .. } = &sent[index] else {
            unreachable!()
        };
        let params = params.as_ref().unwrap();
        assert_eq!(params["position"]["character"], start.max(1));
        let result = if start == 2 {
            assert_eq!(params["context"]["triggerCharacter"], ".");
            json!({"isIncomplete":true,"items":[{"label":"member","kind":5}]})
        } else {
            json!([
                {"label":"zeta","sortText":"3"},
                {"label":"alpha","sortText":"1","detail":"the first","kind":3},
                {"label":"call","sortText":"2","kind":2,"insertText":"call(\u{24}{1:x}, $0)","insertTextFormat":2},
                {"label":"edited","sortText":"4","textEdit":{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"newText":"edited!"}}
            ])
        };
        client.receive(JsonRpcMessage::Response {
            id: id.clone(),
            result: Some(result),
            error: None,
        });
        let offered = client
            .take_replies()
            .into_iter()
            .find(|r| r.id == ticket)
            .unwrap()
            .answer
            .completions()
            .unwrap();
        assert_eq!(offered.incomplete, start == 2);
        let items = offered.items;
        if start == 2 {
            assert_eq!(items.len(), 1);
            assert_eq!(
                (
                    items[0].text.as_str(),
                    items[0].detail.as_str(),
                    items[0].kind
                ),
                ("member", "field", "field")
            );
        } else {
            assert_eq!(
                items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
                ["alpha", "call", "zeta", "edited"]
            );
            assert_eq!(
                (items[0].detail.as_str(), items[0].kind),
                ("the first", "function")
            );
            assert_eq!(
                (items[1].insert_text.as_deref(), items[1].kind),
                (Some("call(x, )"), "method")
            );
            assert_eq!(items[3].insert_text.as_deref(), Some("edited!"));
            assert_eq!(
                items[3].replacement_start,
                (start == 1).then_some(LspPosition::new(0, 0))
            );
            assert_eq!(
                items[3].replacement_end,
                (start == 1).then_some(LspPosition::new(0, 1))
            );
        }
    }
}

#[test]
fn multibyte_content_length_uses_utf8_bytes() {
    let message = json!({"text": "h\u{00E9}llo \u{1F30D}"});
    let encoded = crate::framing::encode_framed_message(&message).unwrap();
    let encoded_text = String::from_utf8(encoded.clone()).unwrap();
    let body = serde_json::to_vec(&message).unwrap();
    assert!(encoded_text.starts_with(&format!("Content-Length: {}\r\n\r\n", body.len())));
    let payload = std::str::from_utf8(&body).unwrap();
    assert_ne!(body.len(), payload.chars().count());
    assert_ne!(body.len(), payload.encode_utf16().count());
    assert_ne!(payload.chars().count(), payload.encode_utf16().count());

    let mut reader = ContentLengthReader::new(Cursor::new(encoded));
    let decoded = reader.read_message(false).unwrap().unwrap();
    let decoded_value: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
    assert_eq!(decoded_value["text"], message["text"]);
}
