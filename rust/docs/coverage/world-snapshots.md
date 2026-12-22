# World snapshot and restore (`horizon-scene`)

Generic, opt-in, deterministic same-world tick-boundary snapshots for `horizon_scene::World`, independent of any scripting language or app layer (for HIDL v1 WP4.2 and similar hosts).

## Public API (`crates/horizon-scene/src/snapshot.rs`, re-exported from `horizon_scene`)

- `SnapshotCodecs`:
  - `SnapshotCodecs::new() -> Self`
  - `component<T: Component>(&mut self, tag: impl Into<String>, encode: impl Fn(&T) -> Result<Vec<u8>, String> + 'static, decode: impl Fn(&[u8]) -> Result<T, String> + 'static) -> Result<&mut Self, SnapshotError>`
  - `resource<T: Any>(&mut self, tag: impl Into<String>, encode: impl Fn(&T) -> Result<Vec<u8>, String> + 'static, decode: impl Fn(&[u8]) -> Result<T, String> + 'static) -> Result<&mut Self, SnapshotError>`
  - Accepts plain function pointers or closures capturing external context (e.g. VM state). Rejects empty tags, tags over `MAX_TAG_BYTES` (256), duplicate tags, and duplicate `TypeId`s.
- `WorldSnapshot` (`Clone + Debug + PartialEq + Eq`):
  - `as_bytes(&self) -> &[u8]`
  - `into_bytes(self) -> Vec<u8>`
  - `from_bytes(bytes: Vec<u8>) -> Result<Self, SnapshotError>` (validates magic, version, and total byte bound; full validation happens in `World::restore`)
- `World`:
  - `snapshot(&self, codecs: &SnapshotCodecs) -> Result<WorldSnapshot, SnapshotError>`
  - `restore(&mut self, snapshot: &WorldSnapshot, codecs: &SnapshotCodecs) -> Result<(), SnapshotError>`
- `SnapshotError`:
  - `ActivePass`
  - `PendingCommands { deferred, after_fixed }`
  - `InvalidCodecTag { kind, tag }`
  - `DuplicateCodecTag { kind, tag }`
  - `DuplicateCodecType { kind, type_name }`
  - `UnknownComponent { entity, component, type_name }`
  - `UnknownResource { type_id }`
  - `MissingCodec { kind, tag }`
  - `CodecEncode { kind, tag, message }`
  - `CodecDecode { kind, tag, message }`
  - `WorldMismatch { expected, found }` (additive variant for early same-world enforcement)
  - `CorruptData(String)`
- Bounds: `MAX_TAG_BYTES = 256`, `MAX_COLLECTION_LEN = 1_000_000`, `MAX_PAYLOAD_BYTES = 64 MiB`, `MAX_SNAPSHOT_BYTES = 256 MiB`.

## Same-world guarantee & cross-process import limitations

- `World::restore` checks `snapshot.identity == self.identity.0` immediately after header parsing and before decoding any component or resource payloads. Restoring into a different live `World` fails atomically with `SnapshotError::WorldMismatch { expected, found }`, and `self.identity` is never overwritten. Two simultaneously live worlds can never alias each other's `EntityId` or `ComponentId` handles.
- **Cross-process import limitation**: `WorldIdentity(u64)` is allocated sequentially from a process-local `AtomicU64` starting at `1`. A snapshot taken in a different process (or after restarting the process) carries that original `WorldIdentity` and will fail with `WorldMismatch` unless restored into a `World` with the matching identity. Supporting cross-process import would require a separate explicit constructor/import API (and ID-remapping contract for any external handles held by callers) rather than silently rebinding `World::restore`.

## Wire format (`HZWSNAP1`, version `1`)

Little-endian, length-prefixed, exact-bit `f32::to_bits()`, no unsafe reflection, no new dependencies:
1. Header: magic `b"HZWSNAP1"` (8 bytes), version `u32` (`1`).
2. World metadata: `identity: u64`, `pass: u32`, `next: u64`, `order_dirty: bool`.
3. `slots` in index order: `generation`, `visited`, `prev` and `curr` `TransformSample`, occupancy flag, and for occupied slots: `name`, `tag`, `enabled`, `visible`, `active`, `shown`, `transform`, `resolved`, `parent`, `children` (exact order), and `components` (`id`, `enabled`, `initialized`, `active`, codec `tag`, payload bytes).
4. `free` list in exact pop order.
5. `roots` in exact order.
6. Live uninitialized `waiting` queue in exact initialization order (stale entries left by prior `remove`/`move_component` are skipped).
7. `resources` sorted strictly ascending by codec `tag` (hash-seed independent).

## Safety, allocation bounds, and `catch_unwind` review

- **Bounded decoding (no OOM from malformed lengths)**: `Reader::checked_len` validates `count <= MAX_COLLECTION_LEN` and `count * min_entry_bytes <= remaining_bytes` before every `Vec::with_capacity` / `HashSet::with_capacity` allocation. Strings and payloads verify `len <= remaining_bytes` inside `take` before allocating.
- **Iterative hierarchy validation**: parent/child/root/cycle/reachability checks use an explicit `Vec` stack and `seen_entities` set (each entity pushed at most once), avoiding recursion stack overflow.
- **Quiescence & re-entrancy**: rejects active passes (`ActivePass`) from `with_resource`, `Commands::defer`, `Commands::after_fixed`, `initialize_all`, `advance`, `fixed_update`, and `send`, and rejects non-empty deferred/`after_fixed` command queues (`PendingCommands`).
- **Review of `catch_unwind` on the scheduler path**:
  - `with_pass` wraps `initialize_all`, `advance`, `fixed_update`, `send`, and `with_resource` (the exact entry points that pass `&mut World` to user code or `Commands`) so `active_depth` is decremented on panic unwind and subsequent `snapshot`/`restore` calls recover cleanly.
  - `advance` now calls `initialize_all_inner` directly instead of nesting a second `with_pass` inside `advance`.
  - No `unsafe` is allowed in this workspace (`unsafe_code = "forbid"`), and a Rust RAII drop guard holding `&mut self.active_depth` would conflict with borrowing `&mut self` for callbacks. On unwind targets Rust's `catch_unwind` follows the same pattern already used in `World::with_resource` and `Drop for World`; no unmeasured runtime performance claim is made here.
- **Atomic restore with zero side effects**: decodes and validates everything into temporary containers before swapping into `self`, and drops replaced storage directly without running `World::clear()` — so no `initialize`, `active_changed`, or `removed` callbacks run on either failed or successful restore.
- **No opaque tokens**: every live component and resource must have a registered codec; unknown `Box<dyn Any>` resources or unregistered components fail cleanly. Keep raw `horizon_input::InputState` external between ticks.
- **C# counterpart**: C# has no `WorldSnapshot` / `World::restore` equivalent, so `manual-next/worldRestore.csv` maps no fabricated C# rows (see handoff note).

## Verification (2026-12-20)

Standardized environment: `CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'`, `CARGO_BUILD_JOBS='2'`, `CARGO_INCREMENTAL='0'`, `--locked`, one cargo job at a time. `horizon-scene` defines no optional features, so `--all-features` exercises the same feature set. Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\worldRestore\`:

| Command | Result | Log |
| --- | --- | --- |
| `cargo test --locked -p horizon-scene --test world_snapshots` | **9 passed; 0 failed** (`EXIT_CODE=0`, zero warnings) | `world_snapshots.log` |
| `cargo test --locked -p horizon-scene --lib` | **78 passed; 0 failed** (`EXIT_CODE=0`, zero warnings) | `horizon_scene_lib.log` |
| `cargo check --locked -p horizon-scene --all-features --tests --target wasm32-unknown-unknown` | clean (`EXIT_CODE=0`, zero warnings) | `wasm_check_horizon_scene_all_features.log` |

Crosswalk note: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\worldRestore.csv` uses the exact `docs/coverage/crosswalk/manual-mappings.csv` header with zero fabricated C# rows (C# has no `WorldSnapshot` / `World::restore` counterpart).
