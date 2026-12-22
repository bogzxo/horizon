# Game agent protocol (evidence)

Scope (owned): `crates/horizon-bridge/src/game_agent.rs`, `crates/horizon-bridge/tests/game_agent_protocol_reference.rs`, this doc. No `windows_pipe.rs`/client/session/other tests edited.

## Reconciled evidence
- C# reference: `Horizon.Tests/Bridge/GameAgentProtocolTests.cs` (23 methods).
- Existing Rust: `crates/horizon-bridge/src/game_agent.rs`, `crates/horizon-bridge/tests/game_agent.rs` (dispatch/request/schema/session coverage), session dispatch in `crates/horizon-bridge/src/session.rs`.
- Crosswalk: `docs/coverage/crosswalk-hdr-bridge.md` (game-agent rows).

## Gaps addressed (reference tests added)
`tests/game_agent_protocol_reference.rs` adds evidence for:
- describe scene-status transitions over repeated calls + returned-schema clone independence (mutating returned copy does not affect next describe).
- `request()` deep-clones input and preserves wire shape (`type/requestId/command/input/generation/expires`).
- null request object rejected (`invalid_input`).
- malformed/missing `expires` and non-integer generation forms rejected (including `null/string/bool/object/array/decimal`).
- stale describe generation rejected; null/wrong request `type` rejected.
- blank handler error message normalized to non-empty `handler_error` (`"The game agent request failed."` path).
- session wire roundtrip (`encode_frame` -> `decode_frame` -> session dispatch) and state boundaries (stale after generation change, paused mutating rejected, no handler run).

## Behavior confirmed by existing code/tests (not duplicated)
- strict command name (UTF-16 length/whitespace/control), describe-no-input, no-agent describe empty/unknown-command, read-only while paused/no generation, missing/stale generation, paused mutating rejection, unknown command, handler error, expiry before handler, size/depth/node limits, schema validation before execute, session dispatch.

## Concrete remaining gaps / not representable in typed Rust
- C# null handler return / ArgumentNullException constructor compatibility: Rust API uses `Result<Map,String>` + builder; no null JsonNode return path. Not a protocol-format change.
- C# in-memory non-finite JSON numbers (NaN/Infinity) / parsed huge-integer JSON edge: `serde_json::Number`/Rust parsing cannot represent non-finite JSON numbers; size/strict-integer checks remain.
- No explicit parsed-network roundtrip over real socket/pipe here (MemoryLink/frame roundtrip covered); windows pipe transport untouched.
- No exhaustive single "all failure paths" aggregate test; failures covered across focused cases.

## Checks
- `cargo test -p horizon-bridge --locked` (CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1): passed after fixing test API (mark_started absent). New ref test: 6 passed; crate suites finished ok (doc-test 1 ignored)..
- `cargo test -p horizon-bridge --all-features --locked` (same target): failed to compile due unrelated `crates/horizon-bridge/src/windows_pipe.rs` missing `try_reserve_slot/release_slot/release_slot_once` (not owned; no edit).
- `cargo check -p horizon-bridge --all-features --locked --target wasm32-unknown-unknown` (same target): `Finished dev profile` (success; stderr contained PowerShell native-stderr noise/lock wait line).

No protocol format/public wire shape changes.