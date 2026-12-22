# Language and debug tooling coverage

Map of the C# `Horizon.Tooling` to the Rust `horizon-tooling` crate and the `horizon-ui` tooling service, with the differences and what is left to the host or to other owners. The initial source review ran no tests. Its sources were compiled only (`cargo check` with test sources, native and `wasm32-unknown-unknown`).

## Focused protocol and editor follow-up, 2026-12-20

Eleven selected native tests passed in the horizon-tooling library with locked offline Cargo. The selection covers ContentLengthFramingTests, codec and correlation, document sync shapes and LanguageServerTests completion ordering. The accented JSON body is 13 UTF-8 bytes for 11 characters. The supplementary character in the writer regression distinguishes byte count, UTF-16 code units and scalar count. The production LanguageClient queues open and completion during initialize. The regression examines the actual outgoing request, replies by ID and checks sorting, snippet expansion, replacement coordinates, dot context and incomplete results. This portable test supplies protocol responses in process. The separate editor example exercised installed csharp-ls and netcoredbg. See editor-tools.md.

LanguageUi cancels superseded navigation per source document and checks the source and open destinations against request revisions. Closing or changing an action origin invalidates the offered action, including actions targeting only another file. Completion freshness also accounts for secondary carets and read-only state. File operations are opt-in. Each document retains its own undo history.

The wasm32-unknown-unknown library and test sources passed cargo check. This is compilation evidence only. The focused run excluded TCP tests.

## Workspace edits and history

The C# LanguageServer.Edits.cs implementation rejects resource operations. Rust preserves that default and adds an opt-in capability. Set ClientOptions::allow_resource_operations before initialization to advertise file operations. Separately, grant the server specific names with LanguageUi::grant_memory or, on native targets only, grant_directory. Absent entries are never implicitly authorized. A granted None reserves a possible destination. Reconnecting revokes grants. The browser has no implicit filesystem access. The example never grants these capabilities.

WorkspaceStep records documentChanges sequence. Text edits for each document use the negotiated column encoding and refer to the pre-edit text. A repeated text document, mixed changes and documentChanges, unsupported recursive deletion, open resource target, unverifiable closed version or invalid range fails the batch. Create and rename honor overwrite before ignoreIfExists. Delete honors ignoreIfNotExists. The open-buffer history uses the editor's own undo steps and selection snapshots. LanguageUi::undo_workspace and redo_workspace check every participating document's current revision, step identity and writability. The latest 100 multi-buffer groups are retained per server. Mixing in a file transaction clears grouped history. Disk changes have no user-facing undo.

The native grant is for private, exclusively controlled flat scratch directories on filesystems with hard links. It supports regular writable UTF-8 files with consistent line endings. It rejects path separators in granted leaves, symlinks and Windows reparse points. No server-provided path is joined to a directory. Publication stages new bytes and journals originals in the same directory, restores them on handled failure and retains backups if rollback itself fails. This is content-level replacement. It does not preserve file IDs or custom metadata, guarantee crash recovery or protect against an adversary concurrently replacing directories. The host must exclude other writers. The grant checks for external byte changes before publication.

The protocol session records the open revision at workspace/applyEdit receipt, including when the request supplies no version. This prevents a later UI sync from validating an old request against a newer buffer. The response is sent after application. In the native follow-up, 61 editor_tools_workflows tests passed and the two live cases stayed ignored. Two additional horizon-ui file tests passed, including a forced error after publishing two files, recovery of the prior names and bytes, stale content rejection and successful publication. Windows did not exercise the Unix-only symlink fixture. The focused logs are history1, history2 and files1 under manual-next/owner1edits in the C target directory.

## Initial source review

The regression sources are `horizon-ui/tests/tooling_reference.rs` (this pass) and `horizon-ui/tests/tooling_transport.rs` (transport, reconnect, stale edits, pause race). Both drive the sans-IO clients with the messages a server or adapter would send.

## Defaults

Nothing is done for a server or an adapter that the host did not ask for.

* Adapter requests (`runInTerminal`, `startDebugging`) are refused as not done, as `DebugAdapterConnection.cs` does, unless the host called `route_reverse_requests` before launch. Only then does `initialize` advertise `supportsRunInTerminalRequest` or `supportsStartDebuggingRequest`. A routed request waits for the host. The crate never starts a program for the adapter. `DebugReverseRequest::run_in_terminal` only reads and validates the arguments.
* `workspace/didChangeWatchedFiles` is sent only when the host calls `files_changed` (`LanguageUi::files_changed`, `ToolingService::files_changed`).
* `workspace/applyEdit` from a server is applied only when `ClientOptions::allow_workspace_edits` says so, and then through the all-or-nothing preflight of `LanguageUi::apply_workspace_edit`.
* Data and instruction breakpoints, memory, disassembly, goto and run-to are only asked when the adapter said it can, and only while the program is stopped.

## Language server

| C# | Rust | Notes |
|---|---|---|
| `LanguageServer.Watchers.cs` (`Watches`, `Registered`, `Unregistered`, `WatcherOf`) | `lsp_session.rs` `LanguageSession::{watches, watches_files, files_changed}` | A server that registered nothing readable is told of every change. A watcher that cannot be read (no pattern, a base that is not a file) is dropped. Paths, patterns and bases compare ignoring case. Kinds are a bitmask, default 7. A file open in the server is not told of, except for its deletion. |
| `LanguageServer.FilesChanged` | `LanguageClient::files_changed`, `LanguageServer::files_changed`, `LanguageBackend::files_changed`, `LanguageUi::files_changed` | The host decides what to watch and when to call it. |
| `LanguageServer.Edits.cs` `ApplyAsked` | `lsp_session.rs` `workspace/applyEdit`, `LanguageUi::apply_workspace_edit` | Without an explicit grant, resource operations are rejected whole, conflicting versions for one document are rejected, stale versions are rejected, closed files fail or are reported by policy, nothing is changed unless everything can be. The C# also has no file creation, rename or deletion. |
| Completion replacement ranges (`CompletionNativeRangeTests`, `LanguageServer.cs` `ParseCompletion`) | `convert::{completion_list, completion_replace_range}`, `EditorServices::set_completion_replace_ranges` | Each item keeps its own range when it gave one that is on the caret line and holds the caret. The list is set first and the ranges after it, because setting a list clears them. The ranges are in step with the visible items: an item dropped for additional edits that do not fit the text is dropped from items, edits and ranges together. An item with no range of its own replaces the word before the caret. |
| Reconnect | `LanguageUi::reconnect`, `ToolingService::restart_language` | The host chooses the policy and the moment. The followed documents are opened again with their current text and what the old server answered is retired. |

### Differences

* `completion_replace_range` (the common range) is now used only when every item gave the same range. Before, an item with no range inherited the range of its siblings. The C# gives each item its own, and the item without one replaces the word.
* The Rust `watches` ignores case on every platform, like the C# `Regex` with `IgnoreCase`. The C# normalizes with `Path.GetFullPath`, the Rust takes the path as the host gives it (no file system on wasm).

## Debug adapter

All of it is in `horizon-tooling/src/dap_session.rs` and `dap_session/native.rs`, shown by `DebugUi` in `horizon-ui/src/tooling/debug.rs`, and by `DebugSession` for a native process.

| C# | Rust |
|---|---|
| `DebugSession.DataBreakpoints.cs` | `DebugClient::{data_breakpoint_info, add_data_breakpoint, enable_data_breakpoint, remove_data_breakpoint, enable_data_breakpoints, clear_data_breakpoints, data_breakpoints}`, answers `DataBreakpointInfo` and `DataBreakpointsSet`. An offer carries the session, the stop and the thread it came from and is refused when the program has moved on or the access type was not offered. Changes to a family are sent one at a time, each from what the one before left. |
| `DebugSession.InstructionBreakpoints.cs` | `add/enable/remove/enable_all/clear_instruction_breakpoint(s)`, `instruction_breakpoints`, `same_instruction_address` (hex addresses compare as numbers, other references by case-insensitive text). An instruction can be made a breakpoint only while the program is stopped where it was disassembled. |
| `DebugSession.Disassembly.cs` | `disassemble` (1 to 256 instructions), answer `Disassembly`. Entries without an address or text are left out. `step_instruction_over` and `step_instruction_in` send `granularity: instruction` only if `supportsSteppingGranularity`. |
| `DebugSession.Memory.cs` | `read_memory` (1 to 4096 bytes, offset within 2^53 - 1). The block is checked: an address, the base64 no longer than the request allows and strictly valid, no more bytes than asked for, unreadable bytes not negative. Anything else is `Failed`. |
| `DebugSession.Goto.cs` | `prepare_goto`, `goto_target`, answers `GotoTargets` and `Moved`. Only targets on the asked line are offered. A newer question or any stop retires an older offer. |
| `DebugSession.RunTo.cs` and the run target merge in `SetBreakpointsNow` | `run_to`, answer `RunToStarted`. The run's breakpoint replaces any at the line in what is sent, the host's own set is kept and put back when it stops wherever, fails, or the session ends. Other ways to go on wait while it is placed. A breakpoint the debugger does not verify fails the run (`Failed`) and nothing goes on. |
| `DebugAdapterConnection.cs` reverse requests | `route_reverse_requests`, `take_reverse_requests`, `answer_reverse_request`, `answer_run_in_terminal`. Up to 64 wait. Arguments of `runInTerminal` are checked (a working directory, 1 to 1024 text arguments of at most 32 KiB without NUL, variable names without `=` or NUL). |
| Pause race, cancel, transport lifecycle (`DebugSessionPauseRaceTests`) | Already covered by `tooling_transport.rs` and the `Kind` stamps (epoch, selection). The new requests join the cancellable and the oldest-first evictable kinds, and the session end answers each as nothing or false. |

### Differences

* Serialization of data and instruction changes is a queue in the state machine, where the C# uses semaphores.
* Reverse requests are opt-in. The C# always answers them as not done.
* `DebugUi` reports reverse requests by polling `take_reverse_request` and not as a `DebugUiEvent`, so hosts that match `DebugUiEvent` exhaustively keep compiling.
* Source-reference breakpoint sets (`DebugSourceBreakpointSet`) are not ported.

## Integration gaps (editor example, `editor-tools.md`)

Which of the example's missing APIs have a C# counterpart in `Horizon.Tooling`, and what was done.

| Gap | C# counterpart | Rust |
|---|---|---|
| Cancel everything, pending state | None as one call: the C# editor cancels the requests it made (`LanguageServer.Ask` tokens). A host-side convenience. | `LanguageUi::{pending, pending_count, is_pending, cancel_all, synced_version}` and `DebugUi::{pending, pending_count, is_pending, cancel_all}`. A late answer to a cancelled request changes nothing. |
| Build a `ToolingCodeAction` | `LanguageServerAction` is a public record. | `LanguageUi::code_action(&CodeAction)` binds an action to this server session and the documents' synced versions. After `reconnect` it is stale. The private session and snapshot stay private so an action cannot be forged for another session. |
| Relaunch, executing line | `DebugSession` is one-shot, the editor starts a new one and reads the stop frame. | `DebugUi::{relaunch, reattach}` (the host supplies the new backend, the old one is ended), `has_ended`, `failure` (also before the first pump), `executing`, `executing_line(document)` returning `ExecutingLine`. The editor marks the line, this crate only says which. |
| Servers by extension | `LanguageServers.cs`: `Registration`, `Register`, `RegistrationFor`, `ArgumentsIn`, `SettingsIn`, the per registration, root and solution key. | `horizon_tooling::{ServerRegistry, ServerRegistration, server_key}` hold the data and answer which registration a file wants. `ToolingService::{enable_language_for, enable_registered_language, disable_language_for, language_for, language_for_mut, server_of, routed_servers, take_routed_event}` route documents by extension. The default server (`enable_language`) gets the files no routed server claimed. |
| Browser transport | `JsonRpcConnection.cs` and `DebugAdapterConnection.cs` own a process stream. | `MessageLink<M>` (send, receive, is_closed), `ClientLanguage::with_link`, `ClientDebug::with_link`. `poll` moves messages over the link, a closed link ends the session once. The host writes the WebSocket or worker port side. No process or network is started by this crate. |

### Differences

* Not ported: starting a process for a registration, `IsAvailable`, `Running`, `Stop`, `StopUnder`, `StopAll`, `SolutionIn` (reads the disk), `StartIsolated`. These are application orchestration and stay with the host (later Hex). The host passes `{solution}` to `arguments_in`, and `settings_in` only substitutes `{root}` (no `Path.GetFullPath` normalization, there is no file system on wasm).
* Routed servers' events do not go into `ToolingEvent`, because tickets are per server and would collide. They come from `take_routed_event`, tagged with the server name. Requests to a routed server go through `language_for_mut(name)`. `ToolingService::{apply_code_action, apply_workspace_edit, typed}` act on the default server only.
* A document claimed by a routed server is not given to the default one. Taking the routed server away gives its files to the default server.

### Usage for the example owner

```rust
// servers by extension, the host starts them (nothing here does)
let mut registry = ServerRegistry::new();
registry.register(ServerRegistration::new("pyright", "pyright-langserver", "python", [".py"])
    .with_arguments(["--stdio"]));
// when the host has a backend for it:
let ui = service.enable_registered_language(registry.get("pyright").unwrap(), backend);
service.attach("/w/a.py")?;                 // goes to pyright
while let Some((name, event)) = service.take_routed_event() { /* by server name */ }

// a browser: the host owns the socket
let backend = ClientLanguage::start(options).with_link(Box::new(my_websocket_link));
service.enable_language(Box::new(backend));

// cancel what is waiting, mark where the program is
language.cancel_all();
if let Some(line) = debug.executing_line(doc) { /* mark the line */ }
debug.relaunch(new_backend, LaunchOptions::new(program, folder), &mut editors);
```

## Handoffs

* `rust/docs/coverage/ui.md` (Terminal and language tooling, the language and debug rows) still lists per-item completion ranges, data and instruction breakpoints, disassembly, memory, run-to, goto and reverse terminal requests as open. That file is not this owner's.
* The editor hook `set_completion_replace_ranges` is called by `LanguageUi` after the list is set. A host that sets completions itself must call it the same way.
* A host that wants `runInTerminal` owns starting the program (terminal widget, process spawn) and answers with `answer_run_in_terminal`. The terminal owner can provide the spawn.
* Real adapter and server interoperability: netcoredbg and csharp-ls were run (see Phase 1 runtime fixes). lldb-dap, debugpy and pyright were not run. Memory, disassembly and goto response shapes follow the DAP specification and the C# reads.
* Automatic restart of a stopped server or adapter is host policy. `LanguageUi::pump` emits `LanguageEvent::Stopped`.
* `cargo check -p horizon-ui` for `wasm32-unknown-unknown` needs the other crates and files of the workspace to build there, which are other owners'.
* `editor-tools.md` (missing APIs 1, 2, 3, 5 and 6) can now be updated by its owner from the table above.

## Phase 1 runtime fixes

Baseline: `cargo test --workspace --all-features --no-fail-fast` failed 88 tests, 3 of them in this scope (rows in `target/astra-integration/native-baseline/all-failures.tsv`). All 3 pass now.

### Fixes

| Test | Cause | Change |
| --- | --- | --- |
| `tooling_transport::incremental_change_uses_old_text_and_negotiated_columns` (left 3, right 5) | The fixture text had lost its astral character (the literal was `a??`), so no encoding could differ. | Fixture restored to `a\u{1F600}Z` / `a\u{1F600}x` (6 places). Evidence: the test expects columns 5, 3 and 2 for utf-8, utf-16 and utf-32 and caret character 6, which is one astral character after `a` (4 bytes, 2 UTF-16 units, 1 scalar). The assertions are unchanged. |
| `tooling_transport::reconnect_opens_current_text_and_rejects_cancelled_completions` | Same corrupted fixture, the completion at character 6 was never asked. | Same restoration. |
| `tooling_reference::a_language_client_over_a_host_link_starts_and_stops_with_the_link` (`ui.is_ready()`) | A defect. `LanguageUi::pump` read readiness before polling the backend, so the answer to `initialize` was seen one pump later and open documents were opened one pump later. | `pump` now tracks state again after the poll and opens documents in the same pump when the server became ready (`horizon-ui/src/tooling/language.rs`). A failed server is not opened. |

The astral fixtures and the host-link test are the regression tests for these.

### Request errors (`propagateErrors`)

C# asks `prepareRename`, `codeAction/resolve`, `workspace/executeCommand`, `initialize`, all call hierarchy requests (`AskCallHierarchy`) and all type hierarchy requests with `propagateErrors: true`. Rust left out the hierarchy ones, so a server's refusal looked like "nothing found". `RequestKind::propagates_errors` now includes `Hierarchy` (prepare call and type hierarchy, supertypes, subtypes) and `Calls` (incoming and outgoing). `Definition` and the other navigation requests, and `Rename`, stay silent as in C#.

Regression tests (`tooling_reference.rs`): `hierarchy_and_call_requests_that_the_server_refuses_fail_with_its_error` (all six methods), `hierarchy_and_call_requests_that_succeed_answer_with_their_items`, `a_refused_definition_stays_empty_and_a_refused_prepare_rename_fails`.

### Test race in horizon-tooling

`tests::native_connection_tests::jsonrpc_connection_request_response_and_dispose` failed once under the load of a parallel workspace build. The test server closed its socket 50 ms after answering, and on a slow machine the connection saw that close before the test set its closed handler. The server now keeps its end open until the test has disposed (a channel, 30 s upper bound). The assertions are unchanged. This is a test timing fix, not a library change.

### Real csharp-ls verification

`native_language_server_lifecycle` (still `#[ignore]`, opt-in by `HORIZON_LSP` and `HORIZON_LSP_FILE`) no longer starts a server named `rust`. The language id comes from the extension of `HORIZON_LSP_FILE` (`.cs` is `csharp`). The test checks:

1. `initialize` is answered, the server negotiated a position encoding, and it offers hover and completion.
2. `open` gives a document version, a `change` raises it.
3. `hover` on `Greeter.Greet` (override the text with `HORIZON_LSP_NEEDLE`) is answered with content naming `Greet`.
4. `complete` after the dot offers `Greet`.
5. `close` removes the document, `dispose` leaves the client not ready.

The project is the disposable one under `rust/target/transport-verification/hello` (`Program.cs` now has a `Greeter` class for a hover to land on). No user program or attachment is used. Result: passed twice with csharp-ls from `%USERPROFILE%\.dotnet\tools\csharp-ls.exe`, 8.5 s each, no server process left.

```powershell
$env:HORIZON_LSP="$env:USERPROFILE\.dotnet\tools\csharp-ls.exe"
$env:HORIZON_LSP_FILE="<rust>\target\transport-verification\hello\Program.cs"
# plus DOTNET_CLI_HOME, NUGET_PACKAGES under target\transport-verification as in transport-verification.md
cargo test -p horizon-ui --test tooling_transport -- --ignored --exact native_language_server_lifecycle --nocapture --test-threads=1
```

`transport-verification.md` was updated with a dated note, the first run's log provenance is kept.

### Framing (UTF-8 Content-Length)

Evidence (real API): `crates/horizon-tooling/src/tests.rs` `messages_are_read_whole_however_the_bytes_come` reads framed messages in arbitrary chunks (1/2/3/7/100000-byte trickles), including multibyte UTF-8 bodies (`h\u{e9}\u{e9}` = 11 chars / 13 bytes, 4-byte scalar `\u{1F600}` = 11 chars / 14 bytes) and asserts `Content-Length` is byte-based. `end_of_stream_in_message_is_end` covers malformed truncation (body cut mid-message, header cut). `message_is_written_with_byte_length_and_read_back` and `multibyte_content_length_uses_utf8_bytes` exercise real `ContentLengthWriter`/`encode_framed_message` + `ContentLengthReader`/`read_message` roundtrips with UTF-8 byte-length headers (not char/UTF-16 counts).

Scoped confirmation (this pass, shared env): `cargo test --locked -p horizon-tooling --lib -- --skip jsonrpc --skip lsp --skip dap --skip native_connection` => 7 passed, 0 failed. `cargo check --locked -p horizon-tooling --target wasm32-unknown-unknown --tests` => pass.

### Counts and commands

Shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`.

| Command | Result |
| --- | --- |
| `cargo test -p horizon-ui --test tooling_reference` | 25 passed |
| `cargo test -p horizon-ui --test tooling_transport` | 7 passed, 2 ignored (opt-in real transport tests) |
| `cargo test -p horizon-tooling` | 14 passed, three runs in a row |
| `cargo check -p horizon-tooling -p horizon-ui --lib --tests --target wasm32-unknown-unknown` | passed (`horizon-ui` lib and tests, 2 m 25 s) |

Remaining failures in this scope: none. The 3 `editor_tools_workflows` baseline failures belong to the editor example owner, who reports 54 of 54 passing now.
