# HIDL compatibility runtime (`crates/horizon-hidl`): C# parity, v1 semantics

Scope: the v1 language of `Horizon.HIDL` (C#) as the Horizon 2D and UI Rust port runs it. Not the new HIDL language
repository (`hidl`): numbers stay v1 (`f64` here, `float` in C#), no number semantics were changed.

Status date: 2026-12-20. Nothing below was run: no tests, samples or benchmarks, by instruction. "Checked" means
`cargo check` only, results at the end.

## Method

Read every C# runtime test of `Horizon.Tests/Scripting` (`HidlTests`, `HidlLibraryTests`, `HidlShorthandTests`,
`HidlSourceTests`, `HidlDocTests`, `HidlPreprocessorTests`, `HidlDataTests`, `HIDLSerializerTests`,
`HidlInteropTests`, and `HidlHighlighterTests`/`HidlHighlighterPerfTests` for scope), the C# runtime
(`Horizon.HIDL/HIDLRuntime.cs`, `Library/Natives.cs`, `Runtime/HIDLSourceMap.cs`, `HIDLDocument.cs`, `HIDLWriter.cs`,
`Parsing/Parser.cs` recovery, `Preprocessing/HIDLPreprocessor.cs`) and `Horizon/HidlData.cs`, compared them with the
live Rust and ported what a Rust consumer can use. The tests were not run: each Rust regression below was written
against what the C# test asserts, and the paths that differed were checked against the Rust source by reading. A
regression that fails when it is first run is a real finding, not a known one.

## Rust regression sources (`crates/horizon-hidl/tests/`)

| Rust file | C# source | What it covers |
|---|---|---|
| `language.rs` | `HidlTests.cs` | operators, vectors, variables and constants, scoping, functions and closures, loops, objects and lists, library calls, `print`, includes with cycle and missing file, parse and runtime errors, `evaluate`, the writer round trip |
| `library.rs` | `HidlLibraryTests.cs` | text and list methods, methods as values, `format`, `entries`, "Did you mean" messages |
| `shorthand.rs` | `HidlShorthandTests.cs` | arrows, braceless bodies, `in`, two-name `for`, computed keys, `delete`, defaults, destructuring, `?.[]` and `?.()`, `\u` escapes, number spellings |
| `source.rs` | `HidlSourceTests.cs`, `HidlDocTests.cs`, `HidlPreprocessorTests.cs` | error lines, include diagnostics, `parse_all` recovery, source map (keys, items, declarations, spread, value spans, literal flag), `@doc`/`@comment`, `read_docs`, directives and line numbers, recursion/cancel/deep-nesting guards, `merge`, `??`/`?.`, templates, keyword keys |
| `host_objects.rs` | `HidlTests.HostObjectsThroughNatives` | live host objects: getters, setters, read-only properties, functions, nested objects, spread/handoff snapshots, `define_function`, `define_value`, `define_property`, `reset` |
| `data.rs` | `HidlDataTests.cs` (native half) | strict literal declaration reader/writer: native round trip, comments/trailing commas/quoted keys, 29 rejected forms with positions, duplicate-key range, depth 64, numeric range |
| `json.rs` | `HidlDataTests.cs` (JSON half) and `HidlData.Serialize` | compact layout, `from_json_literal`, `serialize`/`deserialize` (layout, `-0`, refusals, number range); `from_json`/`to_json`: sibling and nested duplicate keys (also by escape), exact digits (`i64`/`u64` limits, 28 decimals, `1.79e308`, `5e-324`, `-0.0`), exponent table, exponent limit ±4096, nesting 64/65, native range checks vs exact JSON, `.5`/`007` spellings, rejected declarations (incl. single quotes), invalid JSON inputs with positions in characters, BOM, UTF-8 bytes with the position of the first bad byte, written output format |
| `lenient.rs` | `HidlTests.cs` lexing tests | `lex_lenient`: never fails, other-script digits, token index/length, operators (longest wins, `?.5`, `...`), bracket kinds, keywords, directives, doc comments, templates, numbers, half-written file with `parse_all` |
| `live_hosts.rs` | `UISprite`, `UIScriptedLayout` natives taking `IHostValue` | live callbacks, live functions, nested host values in lists and objects, identity, `get_live`, `call_live`, `set_live`, `HostMember::Live`, `host_with` downcast, plain callbacks keep `data()`/description |
| `host_values.rs` | `UISprite`, `UISpriteMask`, `UIScriptedLayout` (`IHostValue`) | `HostValue` members, function members, host value returned by a function, `typeof`, `in`, `has`, destructuring, identity, set refusal text, script function stored on a host value and called later, text handed to host callbacks |
| `serializer.rs` | `HIDLSerializerTests.cs` | `HidlDocument`/`HidlObject` comments, defines, notes and round trip; `write_styled` trailing commas on multiline only (plus short-list function omission); `hidl_data!`/`hidl_enum!` snake_case round trip, ignored field, populate leaves missing keys untouched, `snake_case` cases |
| `real_files.rs` | none (new) | every `.hor` of the repository goes through `parse_all` with no error |
| doc tests | `HIDLSerializerTests.cs` (partly) | `hidl_data!` round trip, `HostObject`, `HidlDocument` (4 passed) |

`tests/common/mod.rs` is the shared runner.

## Behavior covered and where it lives

| Behavior | C# | Rust |
|---|---|---|
| Lexer, parser, scoping, closures, loops, spread, destructuring, defaults, arrows, templates, `in`, `delete`, `?.`/`??` | `Lexing/`, `Parsing/`, `Runtime/HIDLInterpreter.cs` | `lexer.rs`, `parser.rs`, `interp.rs`, `value.rs` |
| Builtin catalogue (core 18 functions incl. `reset`, math, text, list) | `Library/*.cs` | `library/*.rs` (names checked against `docs/coverage/engine.md` list) |
| Includes, cycle check, virtual resolver, include cache, defines per file | `HIDLRuntime.Include` | `interp.rs` `include`, `Runtime::run_with_resolver` |
| Preprocessor, blank-line preservation, `Read`/`IsLayout` | `HIDLPreprocessor.cs` | `preprocess.rs`, `read_defines`, `is_layout` |
| Source map: keys, items, declarations, spread copies, value span, `Literal`, `Doc`, file | `HIDLSourceMap.cs` | `source_map.rs`, `Runtime::with_source_map/declaration/locate` |
| Docs | `HIDLDocs.cs` | `docs.rs`, `read_docs` |
| Diagnostics with file and token length | `ParseException.Length`, include file prefix | `Runtime::last_diagnostic`, `Diagnostic` |
| Editor parse with recovery (50 errors, sync to `let`/`const`/`func name`/`;`) | `Parser.Recover`, `ParseAll` | `parser::parse_program_all`, `parse_all` |
| `Evaluate`, `ToText` | `HIDLRuntime.cs` | `Runtime::evaluate`, `Runtime::to_text` |
| `reset()` | `CoreLibrary` | `library/globals.rs`, `Runtime::reset` |
| Host objects/properties/functions | `Natives.cs`, `NativeValue` | `host.rs` (`HostObject`), `value.rs` (`Prop`, `live`), `Runtime::define_*` |
| Serializer, `HIDLDocument`, `HIDLObject`, `HIDLWriter` styling | `HIDLSerializer.cs`, `HIDLDocument.cs`, `HIDLWriter.cs` | `interop.rs`, `document.rs` |
| Strict data declaration | `HidlData.Read/Write` | `data.rs` (`read_data`, `write_data`, `read_data_bytes`) |
| JSON bridge | `HidlData.FromJson/ToJson` | `data.rs` (`from_json`, `to_json`, `_bytes`), `json.rs` (own strict reader) |
| Lenient lexing and tokens for editors | `Lexer.Tokenize(.., lenient: true)`, `Token`, `TokenType`, `Lexer.IsKeyword` | `syntax.rs` (`lex_lenient`, `SyntaxToken`, `TokenKind`, `is_keyword`) |
| `IHostValue` as the .NET UI uses it (`TypeName`, `Get`, `Set`, member functions, nested host values) | `Runtime/Values/HostValue.cs`, `HIDLInterpreter` (member read/write, `in`, `has`, `typeof`, destructuring) | `host.rs` (`HostValue`, `HostMember`, `HostData`, `HostRef`, `host_ref`), `interp.rs`, `Runtime::define_host` |
| Guards: call depth 256, loop 1,000,000 turns, `for` 50,000,000, include depth 64, cancel | interpreter limits | `interp.rs` (same numbers) |
| Guards C# lacks: stack budget in parser and evaluator, 1000-link chains, merge/export/import/write depth caps, queued drop of deeply nested values | none (the .NET stack is 1 MiB and recursion limited to 256 calls) | `stack.rs`, `release.rs`, `parser.rs`, `value.rs`, `library/globals.rs`, `writer.rs`, `document.rs` |

## Intentional differences

1. **Numbers are `f64`.** v1 kept; output is formatted to the same six places. `read_data` still rejects what does not fit a C# `float` (not finite, or non-zero literals that underflow to 0), but the value kept is the `f64`.
2. **Stack guards.** A script nested past the stack budget (384 KiB default, `with_stack_budget`) is an error. C# would overflow the process; Rust on wasm has a 1 MiB shadow stack.
3. **Deep value drop.** Containers hand children to a queue beyond 24 levels, so dropping `x = [x]` a million times does not recurse.
4. **Properties are values at the moment.** A `HostObject` property read, a spread, `values`, `entries`, `for` and a handoff to the host all call the getter; C# unwraps `NativeValue` at the same places. A getter or setter that errors reports `name: message`.
5. **Host objects are listed, not reflected.** `HostObject` replaces `Natives.Object`; a host's own type implements `HostValue` (the `IHostValue`) by hand. `HIDLInterop` (`dotnet.*`, reflection over any .NET type) has no Rust equivalent, a Rust type answers for the members it names and no others.
   * `HostValue::get` and the functions it hands out are `&mut self` / `Fn`: state a function changes lives behind a `Cell` or `RefCell`, as the host value it belongs to does. A script that re-enters the same host value from inside a function of it gets a `RefCell` borrow panic only if the host holds the borrow across the call; the crate never does.
   * A host value reaches *plain* host callbacks, `Runtime::get`, `evaluate` and `call` results as `Value::String(describe())` (or `data()` when the type gives it): `Value` is plain data and cannot carry one. The live API below hands the object itself.
   * Live handles: a callback that needs identity or nested host values uses `Runtime::run_live`/`run_live_with_resolver`/`call_live`/`define_live_function`, `HostMember::Live` or `HostValue::set_live`, which take and return `HostData` (`Value`, `Host(HostRef)`, and `List`/`Object` when a host value is somewhere inside; a list or object without one stays a plain `Value`). `same_host` (identity) and `host_with::<T>` (the cast of `args.Host<UISprite>(0)`, `HostValue: Any`) work on the handle. Plain callbacks and `Runtime::get`/`run` keep their signatures; a host value there is its `HostValue::data()` (new, default `None`) or the text of `describe()` as before. `HostData` and `HostMember` are `Live`/`List`/`Object`-extended and `HostData` is `#[non_exhaustive]`; `HostValue` now requires `Any` (any `'static` type already was one).
   * A `HostMember::Function` is a value in a script (`let f = sprite.frames`), compared by identity, and called like any function; it cannot be handed to `Runtime::call`.
6. **Natives take `&[Value]`.** C# `Arguments` helpers (`Number(0)`, `Text(1)`) are not exposed; library builtins keep the C# error text (`argument 1 has to be a number, not text`), host functions return their own `Err(String)`.
7. **`write_value` keeps its style.** The crate's original writer (comma after every entry, one item a line) is what consumers expect. `write_styled` and `HidlDocument` are the C# `HIDLWriter`/`HIDLDocument` style (short lists on one line).
8. **Single-quoted text** is accepted by the Rust lexer (the language extension), C# has `"…"` and backticks only. `read_data`, `to_json` and the byte variants refuse it with `A text is written in double quotes.` as C# data does; scripts still accept it.
9. **JSON bridge details.**
   * The JSON reader is the crate's own (`json.rs`, about 300 lines). **Correction to the earlier report:** the workspace does have `serde_json = "1"` (`horizon-bridge`, `horizon-docking`, `horizon-tooling`, `horizon-ui`, each in its own manifest, none in `[workspace.dependencies]`, none with `arbitrary_precision` or `preserve_order`). It is kept local for three reasons checked against those manifests and the C# semantics: (1) exact digits need `serde_json`'s `arbitrary_precision`, a feature that Cargo turns on for every crate in the build that uses `serde_json`, changing `Number` for `horizon-ui`, bridge, docking and tooling; (2) `serde_json::Map` keeps the last of two equal keys without saying, and its recursion limit is 128 not 64, so a custom `Visitor` doing the duplicate and depth checks (and `preserve_order` for key order, another unifying feature) would be needed anyway, which is what `json.rs` is without the dependency; (3) `horizon-hidl` has no dependencies and builds for `wasm32` for everything that parses `.hor`. A caller that has `serde_json` takes `to_json`'s text and reads it with its own settings. It follows `System.Text.Json` defaults: no comments, no trailing commas, depth 64 (65 nested lists fail), a UTF-8 byte order mark skipped, a duplicate key refused after its escapes are decoded, a lone surrogate escape refused (C# refuses both when it reads the string, not while parsing; the result is the same).
   * `to_json` writes a text with the escapes JSON needs and everything else as it is. `System.Text.Json`'s default writer also escapes every non-ASCII character and `<`, `>`, `&`, `'`, `+` as `\uXXXX` and writes `"` as `\u0022`; the Rust output is the same data, shorter, and reads back identically. A caller that needs C#'s spelling byte for byte has to escape afterwards.
   * `to_json` normalises `.5` to `0.5` and `007` to `7` as C# does, a `vec(...)` becomes a list of numbers (one component twice), and numbers keep every digit as written.
   * `DataError` carries `line`, `column`, `length` in characters; C# wraps a `ParseException` (`InvalidDataException.InnerException`). A JSON error is `Invalid JSON data. <what> Line L, column C.`.
   * C# `Serialize<T>` over a `JsonTypeInfo` is `serialize(name, &T, compact)` / `deserialize::<T>(name, text)` over `ToHidl`/`FromHidl` (no reflection, no JSON metadata). `serialize` lays the value out as `HidlData` does (one entry a line, trailing commas, `compact`: lists of up to four numbers and flat objects that are list items on one line); `from_json_compact` is the same layout for JSON text, `from_json_literal` the C# `FromJson(..)["let value = ".Length..^2]` helper. Differences: a `Value::Vector` stays `vec(..)` where C# writes the JSON array its converter makes; numbers are `f64` text (shortest round trip, `-0` keeps its sign), where C# writes the JSON text of the `float`/`double` it has; `deserialize` reads numbers without the `float` range check (as `ToJsonUtf8` does) into `f64`, so an integer past 2^53 is not exact (use `to_json` and a JSON reader for those). A `ToHidl` with nothing to write is an error.
   * The `_bytes` variants add a check C# gets from `string`: invalid UTF-8 is an error at the first bad byte.
10. **Errors from includes** keep `in 'path': ` at the front of the message and also fill `Diagnostic.file`.

## Residual gaps (not covered)

* `HidlInteropTests` (the .NET reflection bridge `dotnet.*`): a reflection feature of .NET with no Rust meaning. What a script reaches on the host is what a `HostValue`/`HostObject`/`define_function` names.
* `HidlData.Serialize<T>` (source-generated System.Text.Json metadata): see difference 9.
* `HidlHighlighter*Tests`: the Rust highlighter is `horizon-syntax`; `lex_lenient` is the token source it (or any editor) can use, the colouring rules are not in this crate.
* `Lexer.Tokenize` strict/lenient as one function with a flag, the pooled names and the thread-local buffers: not needed, the lexers are separate (`lexer.rs` for the parser, `syntax.rs` for editors) and `lex_lenient` allocates its tokens.
* `HIDLRuntime.GenerateValue`, `Save`, `RunFile` (file reading is the host's, via `run_with_resolver`).
* `HIDLSerializerTests`: covered by `tests/serializer.rs` (6 passed) via `HidlDocument`, `HidlObject`, `write_styled`, `hidl_data!`, `hidl_enum!`, and `snake_case`. Reflection-only C# details (attributes, automatic discovery of fields vs properties, `HidlIgnore`) have no Rust meaning; unlisted macro fields are omitted.
* A list's source places are by position at construction; C# has the same, but a `sort` of a list keeps the old order of places.
* `read_data` keeps the Rust lexer's rules where C# reads with `Lexer.Tokenize`: a bare `#` line is refused by the lexer at its own position (`Unexpected character '#'.`), not as a `Directive` token. Same refusal, different message.
* `lex_lenient` follows the C# lexer where it and the parser's lexer differ (`a.5` is `a` and the number `.5`; the parser's lexer reads `a`, `.`, `5` and the parser refuses it), because an editor colours what C# colours.
* Token `index`/`length` are bytes (UTF-16 units in C#); a caller that needs UTF-16 offsets for an LSP converts from `line`/`column`.

## Shared dependencies to report

* `horizon-ui` `layout_script.rs` uses `Runtime::set_handle_properties` and `HANDLE_KEY` (added by another author in `interp.rs`/`lib.rs`); kept and compatible with `HostObject`: a tagged handle object is intercepted before a `V::Prop` member would be read.
* `horizon-content`, `horizon-atlas`, `horizon-ui` consume `parse`, `run_with_host(_and_resolver)`, `write_value`, `Runtime`: no signature changed. New variants exist in the public `Stmt`/`ObjectEntry`/`ArrayItem` (`Declared`, `Sited`) only when a runtime was made `with_source_map`.
* `horizon-ui --all-features` could not be checked at the end: `horizon-graphics/src/effects.rs` has `mod gaussian;` with no file (not this crate).

## Check results (2026-12-20)

```
cargo check -p horizon-hidl --lib --tests --all-features                                  Finished, no warnings
cargo check -p horizon-hidl --lib --tests --all-features --target wasm32-unknown-unknown  Finished, no warnings
rustfmt --edition 2024 --config skip_children=true <each file of crates/horizon-hidl>     ok
cargo check -p horizon-ui --lib --all-features                                             blocked: horizon-graphics/src/effects.rs uses `Cell` without importing it (not this crate)
```

Not run: any test, doc test, benchmark, sample or app.

## Integrated baseline run: six failures fixed (2026-12-20)

Baseline: `cargo test --workspace --all-features --no-fail-fast` (`target/astra-integration/native-baseline/all.log`) failed
six tests of `horizon-hidl`; these were the first real runs of the regressions written against the C# tests. All six were
defects in the runtime, not in the tests: no test was changed, weakened or ignored.

| Test | Cause | Fix (C# reference) |
|---|---|---|
| `language::print_goes_to_output` | `text_of` of a list went through `write_value`, the multi-line source writer | `value.rs` `text_of`: a list is `[a, b]`, its items as `Values.Text` shows them (`ListValue.ToString`) |
| `library::entries_are_pairs`, `library::lists_do_more`, `shorthand::delete_takes_a_key_or_an_item_out` | same | same; a vector is `vec(x, y)` (`VectorValues.ToString`, components as `Values.Text`) |
| `language::to_text_in_scripts` | script `to_text(value)` used the plain writer | `library/globals.rs`: `write_styled`, the C# `HIDLWriter.Write` that `HIDLRuntime` binds `to_text` to (short lists on a line); `write_value` only when nested past the writer's depth |
| `library::a_misspelt_name_says_so` | a bare undeclared name failed with "Unknown function 'x': <host reason>" | `interp.rs` `host_call`: "There is no 'x' to call, nothing of that name was declared and the host had no answer: <host reason>" plus the "Did you mean" (C# `HIDLInterpreter` call of an undeclared name); the host's reason is kept |

New narrow regressions (`tests/library.rs`): `a_list_as_text_is_its_items_as_text_in_brackets` (empty list, text/bool/null/nested/vector
items, `+` with a text, a template hole), `to_text_writes_a_value_as_the_source_that_declares_it`,
`a_name_nobody_declared_keeps_the_reason_the_host_gave`.

### Object text and zero-argument `to_text()` (follow-up, 2026-12-20)

The last two differences recorded above are closed. Display and source serialization stay two things: what `text()`, a
template hole and `+` with a text show is C# `Values.Text`/`ToString`; what `to_text` writes is `HIDLWriter.Write`, source
that reads back.

* **Object text** (`value.rs` `text_of` and its `show`): C# `ObjectValue.ToString` is `{`, a line `  key: value,` for each
  member in declaration order, `}`, each line ended with a newline. `{a: 1, b: "x"}` is `"{\n  a: 1,\n  b: x,\n}\n"`, `{}` is
  `"{\n}\n"`. A member is shown by its own `ToString`, so an object in an object is not indented again
  (`"{\n  o: {\n  n: 1,\n}\n,\n}\n"`), and a direct boolean member is the CLR's `True`/`False`. A list shows its items
  with `Values.Text`, so an object in a list is `"[{\n  a: 1,\n}\n, 2]"` and a boolean in a list is `true`.
* **Zero-argument `to_text()`**: C# `ToText()` is `HIDLWriter.Write(UserScope)`, the same as `Runtime::to_text`. Both now call one
  helper, `Core::user_text` (`interp.rs`): declarations in declared order as `let`/`const name = <write_styled>;`, functions,
  names that are not names and non-finite numbers left out. The script call used the plain writer and a separate loop before;
  the unused `writer::write_declaration` it needed is gone (crate private).

Differences kept on purpose: a newline is always `\n` (C# `AppendLine` uses the platform's, which would make a script's text
differ by machine); a function shows as `func name` as in `Values.Text` (C# prints the CLR type name of a function object in an
object member, a leak of the implementation); a value that holds itself cannot be shown in C# (stack overflow), here it is cut:
nesting deeper than 64 levels is `...` and the text of a list or object is cut at 1 MiB and ends in `...`, which also keeps a value
that holds itself twice over bounded. A value nested past 64 levels without holding itself is cut the same way.

New regressions (`tests/library.rs`): `an_object_as_text_is_the_block_object_value_to_string_makes` (exact output, empty object,
declared order, `+` and template hole), `an_object_inside_another_or_inside_a_list_is_not_indented_again`,
`text_of_a_value_that_holds_itself_stops` (list, branching list, object), `a_deep_value_that_does_not_hold_itself_is_shown_to_the_depth_that_is_kept`,
`a_script_to_text_with_no_argument_is_what_the_runtime_writes_of_its_declarations` (equals `Runtime::to_text()`, reads back).
No existing test expected the old object text.

### Results (shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1` for the wasm check, jobs 3, incremental off)

```text
cargo test -p horizon-hidl --all-features --no-fail-fast   (after the follow-up, shared target, jobs 3, incremental off)
  all 13 test binaries and the doc-tests: ok, 0 failed (language 42, library 15, shorthand 17, source 21, json 22,
  data 6, host_objects 9, host_values 6, lenient 10, live_hosts 7, real_files 1, doc-tests 4)
cargo check -p horizon-hidl --lib --all-features   : no warnings (the unused write_declaration is removed)
rustfmt --edition 2024 --config skip_children=true <touched files>   : ok
cargo check -p horizon-hidl --lib --tests --all-features --target wasm32-unknown-unknown   : Finished, no warnings
```

Remaining failures of this crate: none. The other baseline rows (`horizon`, `horizon-syntax`) are not this crate's.

## Preprocessor, serializer, and `-0.0` parity pass (2026-12-20, owner13)

Focused pass on `crates/horizon-hidl` (this crate only; separate `hidl/` repository untouched; zero dependencies):

- **`src/document.rs` (`write_styled`)**: moved `Value::Function(_)` filtering before the empty-list and `SHORT_LIST` inline check, so a short list containing a function (e.g. `[1, func cb() {}]`) omits the function instead of printing it inline. Regression: `tests/serializer.rs::write_styled_omits_functions_in_short_lists`.
- **`src/writer.rs` (`format_number`)**: preserved negative zero (`-0.0` -> `"-0"`, matching `data.rs::number_text`, `from_json`, and C# `HidlData.Write`). Caught by adding the C# `HidlDataTests.Native_values_round_trip_and_parse_with_the_language` line 47 sign-bit check to `tests/data.rs`.
- **`src/preprocess.rs` and `tests/source.rs` (`crosswalk-review.md` pair #8)**: added direct `preprocess::process` unit tests asserting the exact 12-line output of `HidlPreprocessorTests.Only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were` (`lines[2] == "let x = 1;"`, `lines[4] == lines[6] == lines[9] == ""`, `lines[11] == "let z = 0;"`), CRLF nested branches + `#undef` + inline `#` colour preservation, and invalid/unclosed directive line numbers. Strengthened `tests/source.rs::only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were` to assert `x == 1`, `y` absent (`None`), `z == 0`, and indented directives.
- **`tests/serializer.rs` (new)**: ported all 5 tests of `Horizon.Tests/Scripting/HIDLSerializerTests.cs` plus the short-list function regression (6 tests).
- **Inventory correction**: see [`scripting.md`](scripting.md) — `docs/coverage/opt-in-inventory.md` line 57 references `horizon-scripting` / `nethost` / NativeAOT prerequisites, which do not exist anywhere in `horizon/rust`.

### Check results (2026-12-20, owner13, C target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`)

| Command | Result | Log |
|---|---|---|
| `cargo test --locked -p horizon-hidl` | exit 0 — **169 passed, 0 failed, 0 ignored**: lib 3, `data` 6, `host_objects` 9, `host_values` 6, `json` 22, `language` 42, `lenient` 10, `library` 15, `live_hosts` 7, `real_files` 1, `serializer` 6, `shorthand` 17, `source` 21, doc-tests 4 | `manual-next/owner13/horizon-hidl-native-tests.log` |
| `cargo check --locked -p horizon-hidl --lib --tests --target wasm32-unknown-unknown` | exit 0 — 0 warnings | `manual-next/owner13/horizon-hidl-wasm-check.log` |
| `rustfmt --check --edition 2024 --config skip_children=true crates/horizon-hidl/src/{document,preprocess,writer}.rs crates/horizon-hidl/tests/{source,data,serializer}.rs` | exit 0 | `manual-next/owner13/horizon-hidl-rustfmt-check.log` |

