# Horizon 2D syntax colouring source coverage

## Evidence and scope

This note covers `crates/horizon-syntax` and resolves blocker 6 of `phase1.md` at source level. In C#, every language except HIDL is coloured by VS Code's TextMate grammars, which TextMateSharp runs on Oniguruma (`Horizon.UI/Horizon.UI.csproj`, `Scripting/CodeLanguages*.cs`, `Scripting/TextMateHighlighter.cs`, `Scripting/SyntaxScopes.cs`). Before this pass the Rust crate registered three grammars (D, TOML, HIDL) and coloured the other 15 `Language` variants with hand lexers, and its regex engine refused recursion, conditionals and unbounded lookbehind.

Nothing here has been executed. No test, example, benchmark or app was run, only `rustfmt` and `cargo check`. Every expected value in the new tests was derived from the grammar JSON, the scope table in `scopes.rs` and the C# fixtures, so a first run may show wrong expectations as well as wrong code.

### Checks

From `horizon/rust` with `%USERPROFILE%\.cargo\bin` first on PATH, after scoped `rustfmt --edition 2024 --config skip_children=true` of `bundled.rs`, `json.rs`, `lib.rs`, `registry.rs`, `textmate.rs`, `textmate_regex.rs`, `tm_engine.rs`, `unicode_props.rs` and `tests/reference_highlight.rs`:

    cargo check -p horizon-syntax --lib --tests
    cargo check -p horizon-syntax --lib --tests --target wasm32-unknown-unknown
    cargo check -p horizon-syntax --lib --tests --target aarch64-linux-android
    cargo check -p horizon-syntax --lib --tests --target aarch64-apple-ios
    cargo check -p horizon-syntax --lib --no-default-features
    cargo check -p horizon-ui -p horizon-terminal

All six finished with no errors. The only warning is `function kinds is never used` at `lib.rs:3457`, in the test module of the hand lexers, which this pass did not touch. `cargo check` does not link, so the Android and iOS runs say nothing about linking.

## C# to Rust

| C# source | Rust implementation | Status |
| --- | --- | --- |
| `Horizon.UI.csproj` (TextMateSharp.Grammars 2.0.4, Oniguruma), the grammar files it carries | `grammars/vscode/<package>/` (51 packages, 78 grammar files, copied byte for byte), `grammars/NOTICE.md`, `src/bundled.rs` (generated `include_str!` table) | Same grammars. TextMateSharp.Grammars and VS Code's extensions are MIT licensed; the notice file keeps their copyright lines, the upstream commit and the licence text of every package. The JavaScript regexp grammar `source.js.regexp` is not in the DLL either, so includes of it stay unresolved in both. |
| `CodeLanguages.cs` (`ForLanguageId`, `LanguageIdOf`, `Languages`, `KnownExtensions`, overrides, `Version`) | `registry.rs`: `language_for_id`, `language_id_of_scope`, `languages`, `known_extensions`, `set_override`, `version` | Same rules. Ids and aliases come from each package's `contributes.languages`; D, Slang, TOML and HIDL are the special cases C# has. |
| `CodeLanguages.Files.cs` (`byName`, `byOwnExtension`, `ownExtensions`, `byInterpreter`, backup suffixes, `files.associations`) | `registry.rs`: `by_name`, `by_own_extension`, `by_interpreter`, `without_backup_suffix`, `set_associations`, `resolve_hit` | Same tables and order: override, association, name, extension, whole name when a suffix was stripped, interpreter only when there is no extension. The `#!` line is read the way C# reads it (version digits trimmed, `env` flags skipped). |
| `CodeLanguages.Mending.cs` (unnamed `<!--` and `<%--` rules of `text.xml`) | `registry.rs`: `mend_xml_comments` | Same. |
| `TextMateHighlighter.cs` (`Read`, `ReadLine`, `ReadUpTo`, pieces, span emission, bracket depth) | `textmate.rs` (`TextMateHighlighter`), `tm_engine.rs` (`Engine`, `Sink`, `Run`) | Same span rules: tokens trimmed of white space, kind taken from the whole scope stack, brackets coloured by depth outside strings and comments, neighbours of one kind merged, lines over 8,192 bytes read in pieces of about 2,048 bytes cut after `, ; ) ] }` or white space. |
| TextMateSharp's tokenizer (vscode-textmate) | `tm_engine.rs` | A port of the algorithm: rule stack with `\G` and `\A` anchors, `begin/end`, `begin/while`, `applyEndPatternLast`, captures with nested `patterns`, `$n` and `${n:/upcase}` names, `contentName`, `$self`, `$base`, `#name`, `scope` and `scope#name` includes, repositories local to a rule, grammar `injections` and the `injectTo` grammars of other packages with `L:` and `R:` priorities, and the no-progress guards that end a line. |
| Oniguruma | `textmate_regex.rs`, `unicode_props.rs` | A backtracking VM with the Oniguruma syntax the packaged grammars use. See Regex below. |
| `SyntaxScopes.cs` | `scopes.rs` | Unchanged in this pass. |
| `Horizon.Tests/UI/TextMateHighlighterTests.cs`, `CodeLanguagesFilesTests.cs` | `tests/reference_highlight.rs` | Ported, see Tests. |

## Changes

* `registry.rs` no longer holds a list of grammars. A catalogue is read once from the packages' `package.json` files (languages, aliases, extensions, file names, grammar scopes, `injectTo`). Grammars are parsed on first use and shared by every registry; a compiled engine per root scope is cached per registry. `textmate_for_file`, `textmate_for_scope`, `textmate_for_language` and `textmate_for_language_id` build a highlighter whose includes and injections resolve through the registry, so a Markdown fence is coloured by the grammar of its language and an HTML `<style>` or `<script>` by CSS and JavaScript.
* `detect` still answers `Option<Language>` through a table from grammar scope to the 18 `Language` variants. Languages without a variant (Go, Ruby, Dockerfile, Makefile, YAML and so on) give `None` there and resolve through `scope_for_file`, `language_for_file` and `textmate_for_file`.
* The cargo feature `bundled-grammars` (on by default) packages the 6.5 MB of grammar JSON. Without it only D, TOML and HIDL, which Horizon owns, remain.
* `textmate.rs`: `RuleStackState` carries the open rules, so two states are equal when the same rules are open with the same `end` or `while` pattern and the same innermost scopes, as vscode-textmate defines it. `read_incremental` stops where the new state of a line equals the old one. `LineTokens` and `tokenize_line_checked` tell a caller when a line ran out of its step budget.
* `textmate_regex.rs` was rewritten. It handles what the old engine refused: subroutine calls and recursion (`\g<name>`, depth 128), unbounded lookbehind, absent operators, atomic groups, possessive quantifiers, `\K`, `\G`, `\A`, `\R`, `\X`, `\h`, `\Q..\E`, named groups, back references, scoped `(?imx)` options, POSIX classes and `\p{..}` properties. Counted repeats use registers and are not unrolled.
* `json.rs` is a small zero dependency JSON reader (BOM, surrogate pairs, depth limit 512) used for grammars and package files.

## Intentional differences

* **Regex.** Execution is bounded by a step budget (300,000 steps per search, 3,000,000 per line), a stack of 400,000 entries and a nesting limit of 160. Running out of budget ends the line and is reported through `truncated_lines`; it is never read as "no match". C# has no such limit and can stall on a pathological line.
* **Unicode properties.** `unicode_props.rs` has range tables for the general categories, the POSIX classes and the scripts the grammars use (Latin, Greek, Cyrillic, Arabic, Hebrew, Thai, Devanagari, Han, Hiragana, Katakana, Hangul). They approximate the Unicode data Oniguruma ships and do not follow Unicode releases. Case folding is simple, not full.
* **Refused constructs.** Conditionals `(?(1)..|..)` and `\p{..}` names outside the table give an explicit compile error. The pattern is skipped, the rest of the grammar works, and it is listed by `unsupported_patterns` and `check_patterns` with its rule scope and the reason. No packaged grammar contains a conditional; the unknown property names are unchecked at run time. The absent operator `(?~..)` takes the first match, not Oniguruma's full semantics.
* **`disabled`.** The flag is read and ignored, as vscode-textmate ignores it.
* **Compile on first use.** A pattern is compiled the first time it is searched for, not when the grammar loads; `check_patterns` compiles all of them. C# compiles eagerly.
* **API shape.** `TextMateHighlighter::unsupported_patterns` returns a `Vec` (it was a slice); `LanguageRegistry::registered_grammar` returns `Option<Arc<TextMateGrammar>>` (it was a reference); `TextMateHighlighter::new` builds a lone grammar whose includes resolve to nothing, use the registry for the real behaviour.
* **File names from packages.** After the C# tables, a file name that a grammar package lists under `filenames` also selects its language. C# does not read them.
* **`firstLine`.** Packages' `firstLine` patterns are not used; the C# interpreter table decides, as in C#.
* **Language order.** C# takes the first language whose extension list holds an extension, in the order of its package list. Rust takes the first in alphabetical order of package folders. The packaged languages that have a grammar share no extension, so the order cannot change an answer today.
* **HTML.** The HTML language id maps to `text.html.derivative`, as in C#. `Language::Html.textmate_scope()` is the same scope (the old table said `text.html.basic`).

## Fallbacks that remain

* No grammar exists in the packages for Terraform and HCL (`.tf`, `.tfvars`, `.hcl`), Svelte, Vue, dotenv, CMake and WGSL. `.svelte` and `.vue` fall back to HTML and `.env` to `properties` (the INI grammar) as the C# tables say; `.tf`, `.hcl`, CMake and WGSL files stay plain text for TextMate. WGSL keeps its hand lexer through `Highlighter`.
* The hand lexers (`Highlighter`, `Language` in `lib.rs`) are kept for the API that uses them (semantic overlay, fences, TODO extraction, HIDL art and swatches). They are no longer the colouring path of the registry.
* An include that names a grammar absent from the packages (`source.js.regexp`) resolves to nothing.

## Editor hooks (registry hookup landed in the editor, 2026-12-20)

The editor now takes its grammar from the registry. This is read from source. It compiled in the integrated static gate of 2026-12-20 13:39 (`target/astra-integration/frozen-verify`, a compile gate only); nothing has run.

* `horizon-ui/src/editor.rs`: `CodeEditor::new` builds a `LanguageRegistry` and starts from `registry.textmate_for_language(Language::Rust)`. The registry is a field of the editor (`registry()` and `registry_mut()` expose it), and `registry_version` is kept so a registered grammar or extension is noticed.
* `horizon-ui/src/editor/languages.rs` holds the selection. `Selection` is `Builtin(Language)`, `File { path, interpreter }`, `Scope(String)`, `Plain` or `Manual`. `set_language` selects a built-in language; `set_language_id` takes any id or alias the registry knows (`language_for_id`), `PLAIN_TEXT`, or a custom grammar scope, and returns false for an unknown id without changing the selection; `set_file_path` follows file associations through `registry.detect(path, first_line)` and `registry.scope_for_file(path, first_line)` and re-selects when a `#!` first line changes the interpreter. `refresh_selection` then calls `registry.textmate_for_scope(scope)`, so Go, Ruby, YAML and the rest get a grammar when a file path is given. `set_textmate_grammar_json` registers a caller's grammar with `register_tmlanguage_json` and selects its scope.
* The closed `Language` enum is still kept beside the grammar. It supplies comment markers (`apply_language_comments`) and the hand-lexer `Highlighter` used for the semantic overlay and as a fallback, and a file whose scope has no `Language` falls back to `Language::Rust` for those helpers. So a language outside the enum is coloured by TextMate but edits with Rust's comment rules unless the selection says otherwise.
* A language picker can use `languages()` (ordered by name, with ids and extensions), `language_for_id`, `language_id_of_scope` and `known_extensions`; an override takes any id or alias those return, or `PLAIN_TEXT`.
* Painting should read `LineTokens::truncated` or `TextMateHighlighter::truncated_lines()` and show that a line was left unfinished, and may list `unsupported_patterns()` in a diagnostics panel. Neither is read in `editor.rs` or `editor/` yet (a source search finds no use), so a truncated line is coloured as far as the engine got and says nothing.
* `Cargo.toml` of dependants may set `default-features = false` on `horizon-syntax` where 6.5 MB of grammar data is too much (the web build, for one); only D, TOML and HIDL are then available.

## Tests added

`crates/horizon-syntax/tests/reference_highlight.rs` gained 43 tests (87 in the file), type-checked only:

* the C# fixtures of `TextMateHighlighterTests`: C#, Python, JSON, Slang, Markdown, XML comments, C# control keywords, a block comment carried over lines and read alone from its state, C block comment state, the scope to kind table, bracket holding, and the long JSON line (700 objects) read in pieces;
* one fixture each for Rust (with nested block comments), JavaScript, TypeScript, CSS, HTML with embedded CSS and JavaScript, a Markdown fence in Rust, shell, YAML, diff, INI and Go (a language with no `Language` variant);
* a table of 44 paths and the grammar scope each resolves to, and a check that each has a highlighter;
* incremental reads against whole reads (the result of `read_incremental` must equal a fresh `read_lines`) for C# block comments opened and closed, a Python triple quoted string, an HTML script and a Markdown fence, and a check that an edit leaves the later untouched lines shared;
* the `CodeLanguagesFilesTests` cases by scope: backup suffixes, names (Dockerfile, Makefile, Jenkinsfile, `.env.local`, `.gitignore`), nearest grammar (Svelte, Vue, `.rej`, `.patch`, Terraform), interpreters (bash, zsh, python3.11, node, deno, ruby, perl, php, lua, pwsh, Rscript), id and alias lookup, scope to id, the language list and known extensions;
* registration of a caller's grammar and extension, a lone grammar against a registry grammar for the same Markdown fence, every packaged grammar parsing and building, all patterns of the reference languages compiling with none refused, and a grammar with a conditional that is reported while the rest of it still colours.

Unit tests in the crate: 19 in `textmate_regex.rs` (literals, classes, anchors, `\G`, groups, back references, lookaround, atomic and possessive, `\K`, empty loops, counters, recursion, the absent operator, properties, escapes, errors, budget exhaustion on `(a+)+$`, unbounded recursion, back reference substitution), 2 each in `unicode_props.rs`, `json.rs` and `tm_engine.rs`.

## Phase 1 runtime fixes (2026-12-20)

The native baseline (`cargo test --workspace --all-features --no-fail-fast`) failed 10 tests in `tests/reference_highlight.rs`. All 10 now pass.

### Defects fixed in the crate

* **HIDL colouring (7 tests).** The Rust highlighter coloured HIDL with a hand-written token scanner and had no equivalent of the C# overlay, so it could not tell a name being declared from one being used, treated the kind after `compositor.` as a plain property, and did not follow templates with code in them. `src/hidl_lex.rs` is now a port of C# `Horizon.UI/Scripting/HidlHighlighter.cs`: the line scanner (`scan_line`, `scan_directive`, `scan_string`, `classify_word`), the lenient lexer, `HIDLDeclarations` (declared names, arrow parameters, function parameters, loop names) and the overlay that places Declaration, Call, Property, Type, Builtin and Name kinds over the scanner's spans, including the windowed overlay for incremental reads (`FindWindowStart` and `FindWindowEnd`, with the same safe-boundary rule). Line state carries a template stack, so `LineState` gained the public field `template_parents: Vec<i16>`. `LineState::is_plain` also requires it to be empty. Code that builds a `LineState` with a struct literal needs `..Default::default()`; no such code exists outside this crate.
* **Refused patterns in the Markdown grammar (1 test, `the_patterns_of_the_reference_languages_all_compile`).** Two Oniguruma rules were missing from `src/textmate_regex.rs`. `\x{...}` takes code points up to 0x7fffffff, so `[\x{7f}-\x{7fffffff}]` is valid; values that are not a Rust `char` end a range at the last character. `\p` and `\P` that are not followed by `{` are the letters `p` and `P`; the `log` grammar injected into Markdown uses `[\s\d\p]`. After the fix no pattern of the reference languages is refused. Two unit tests cover both rules.

### Fixture changes, with evidence

Both corrections keep or strengthen what the test asserts.

* `diff_marks_the_lines_that_went_and_the_lines_that_came`: the old fixture expected the whole line to be one kind. The packaged grammar (`grammars/vscode/diff/syntaxes/diff.tmLanguage.json`) scopes the mark character as `punctuation.definition.deleted.diff` or `.inserted.diff` and the rest of the line as `markup.deleted.diff` or `markup.inserted.diff`. With the scope table in `src/scopes.rs` that is Punctuation then Number for a removed line and Punctuation then Text for an added line. The test now asserts the mark and the text of each line separately.
* `hidl_incremental_preserves_untouched_lines_and_matches_the_whole_read`: the swatch counts were 3 and 4. The fixture has two `color:` vectors, and the edit adds a `tint:` vector, so by the C# `ReadSwatch` rule (a vector given to a colour-like name, or an unnamed 3 or 4 part vector in 0..1) the counts are 2 and 3. The art assertion compared a value to itself; it now asserts 3 art items and that the art before and after the incremental read are equal. The C# shrink check (`Pass4DocumentAndScriptingTests`: one swatch and two art items after the text shrinks to three lines) was added.
* The module header of `tests/reference_highlight.rs` no longer lists known gaps. `read_with_grammar` also asserts that no fixture line is truncated.

### Truncation

No line of any fixture is truncated (`truncated_lines()` is empty in every grammar fixture, and `a_long_line_is_read_in_pieces...` asserts it for a long line). Nothing in the engine's step budget was changed.

### Results

* `cargo test -p horizon-syntax`: unit 40 passed, 0 failed; `reference_highlight` 87 passed, 0 failed, 0 ignored; doc-tests 0. No assertion was removed and no `#[ignore]` was added.
* `cargo check -p horizon-syntax --lib --tests --target wasm32-unknown-unknown`: passes.
* `cargo check -p horizon-ui -p horizon-terminal`: passes.
* Warning that remains: `kinds` in the unit tests of `src/lib.rs` is unused (the helper pre-dates this work).

Reproduce (PowerShell, shared target on C: because D: is short of space):

```
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'; $env:CARGO_INCREMENTAL = '0'
cd horizon\rust
cargo test -p horizon-syntax
cargo check -p horizon-syntax --lib --tests --target wasm32-unknown-unknown
cargo check -p horizon-ui -p horizon-terminal
```

### Remaining

* The old HIDL branches in `scan_code_token` (`src/lib.rs`) are no longer reached, because `highlight_line_raw` sends HIDL to `hidl_lex::scan_line`. They are left in place and can be deleted.
* HIDL swatches and art still come from `extract_hidl_swatches` and `extract_hidl_art` in `src/hidl.rs`, not from the by-products of the overlay as in C#. Results match the C# tests.
* Unicode property tables in `src/unicode_props.rs` are approximate.
* `cargo clippy` was not run.

## Remaining blockers and runtime checks

* **First run done.** The regex engine, the tokenizer and every test have run (see "Phase 1 runtime fixes"). Fixtures for languages other than C#, Python, JSON, Slang, Markdown and XML are still new values, not C# values.
* **Cost.** Building the engine of a language that includes many others (HTML, Markdown, PHP) parses several grammars the first time, and the HTML grammar has very large regexes. Neither parse time nor compile time nor memory has been measured; a startup or first-open cost on the main thread is possible.
* **Oniguruma parity** is checked by reasoning only. A run of `the_patterns_of_the_reference_languages_all_compile` and `every_packaged_grammar_parses_and_builds` is the first real evidence, and a comparison of token scopes with TextMateSharp on a larger corpus would be the next.
* **Editor wiring** is in source and compiled (above) and has not run. Remaining: a first run of the selection paths (`set_language_id`, `set_file_path`, interpreter change, `set_textmate_grammar_json`), the `Language::Rust` fallback for helper state when a grammar has no `Language`, and showing truncated lines and unsupported patterns.
* **Lint.** `cargo clippy` was not run.

## Language override API (2026-12-20)

Source-level follow-up for the registry override contract (pair 14): set_override/override_of normalize path keys (case-insensitive, slash-normalized), so overrides read back regardless of casing/slashes and same-named files in different directories remain independent. language_for_file*/scope_for_file* honor overrides; *_without_override (and raw detect) stay independent. PLAIN_TEXT disables highlighting while keeping raw detection available; set_override(path, None) removes the override.

Scoped check (not run during 16:08:00–16:14:00 SAST window): cargo test -p horizon-syntax --test reference_highlight override_is_case_insensitive_independent_and_plain_text_beats_detection -- --nocapture passed (1/1). cargo check -p horizon-syntax --lib --tests --target wasm32-unknown-unknown passed. No unrelated files changed.

## Phase 1 `syntaxMore` runtime verification and fixes (2026-12-20)

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `--locked`. Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\syntaxMore\`.

### Defects fixed in `crates/horizon-syntax/src/hidl_lex.rs`

* **Template literal braces inside embedded strings/comments/nested templates (`tokenize`, `hidl_lex.rs:750-820`).** Previously `tokenize` tracked a single raw brace count inside backtick templates without respecting `"..."` strings, `//` and `/* ... */` comments, or nested backtick templates. A literal like ``let s = `a {x + "{"} b`;`` leaked brace depth past the closing backtick and swallowed the rest of the file as `Ty::Other`, suppressing overlay colouring for subsequent `let`, `func`, and `compositor.*` lines. Replaced with a `Vec<usize>` per-template brace stack that skips strings (with `\` escapes, ending on `"` or `\n`), line comments, block comments, and nested templates when inside `{...}`.
* **Inline comments erased scanner declarations/types during overlay (`kind_of`, `hidl_lex.rs:1079-1111`).** `scan_line` preserves `Prev::DeclarationKeyword` across inline `/* ... */` comments and `declared`/`parameters`/`loop_names` already skip `Ty::Comment`, but `kind_of` read raw `tokens[i - 1]`/`tokens[i + 1]`. Consequently, `let /* note */ speed = 3;` was coloured `Declaration` by the scanner and overwritten back to `Name` by the overlay. `kind_of` now uses `back()`/`skip()` to ignore intervening comments. (C# `HidlHighlighter.cs:1032` still uses raw `Before(tokens, i, 1)`.)

### Tests added and executed

* `crates/horizon-syntax/tests/reference_highlight.rs` (+6 tests, 97 total):
  * `hidl_overlay_handles_template_braces_in_strings_comments_and_nested_templates`
  * `hidl_overlay_skips_inline_comments_without_erasing_declarations_or_types`
  * `lua_is_coloured` (note: packaged VS Code Lua grammar `grammars/vscode/lua/syntaxes/lua.tmLanguage.json:18` scopes `function` as `keyword.control.lua` → `SyntaxKind::Control`, matching VS Code/TextMateSharp)
  * `powershell_is_coloured`
  * `long_json_line_with_utf8_emoji_at_piece_boundaries_reads_progressively_and_incrementally` (>50 KB single-line JSON with 4-byte UTF-8 emoji across 2048-byte piece boundaries, `read_up_to` budget and char-boundary check, and `read_incremental` edit)
  * `invalid_grammar_registration_fails_cleanly_without_replacing_existing_grammar`
* `crates/horizon-ui/tests/grammar_selection.rs` (new file, 5 public `CodeEditor` integration tests):
  * `path_and_language_id_switching_refreshes_grammar_and_preserves_on_unknown_id` (Lua, PowerShell alias `ps1`, shebang `pwsh` → `python3`, `C#`, TOML, unknown id preserves prior selection, `plaintext`, `Language::Rust`)
  * `registry_override_refreshes_editor_spans_after_path_selection`
  * `invalid_grammar_json_recovers_and_unsupported_pattern_is_reported`
  * `catastrophic_regex_line_is_bounded_and_clears_when_fixed`
  * `hidl_path_selects_source_hidl_grammar_and_colours_literals`

### Command results

| Command | Result | Log |
| :--- | :--- | :--- |
| `cargo test --locked -p horizon-syntax` (baseline) | `40 passed; 0 failed` unit, `91 passed; 0 failed` `reference_highlight`, `0` doc-tests, exit `0` | `manual-next/syntaxMore/baseline-syntax.log` |
| `cargo test --locked -p horizon-syntax` (after fixes) | `40 passed; 0 failed` unit, `97 passed; 0 failed` `reference_highlight`, `0` doc-tests, exit `0` | `manual-next/syntaxMore/syntax-native.log` |
| `cargo test --locked -p horizon-ui --test grammar_selection` | `5 passed; 0 failed; 0 ignored`, exit `0` | `manual-next/syntaxMore/ui-grammar-selection.log` |
| `cargo check --locked -p horizon-syntax --lib --tests --target wasm32-unknown-unknown` | exit `0` | `manual-next/syntaxMore/syntax-wasm-check.log` |
| `cargo check --locked -p horizon-syntax --lib --no-default-features --target wasm32-unknown-unknown` | exit `0` | `manual-next/syntaxMore/syntax-wasm-no-default-features.log` |
| `rustfmt --check --edition 2024 --config skip_children=true ...` | exit `0` | `manual-next/syntaxMore/rustfmt-check.log` |

Mapping CSV: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\syntaxMore.csv` (19 `read+executed` rows, exact header matching `docs/coverage/crosswalk/manual-mappings.csv`).

### Editor wiring handoffs (not edited here)

* `crates/horizon-ui/src/editor/languages.rs:103-105` + `crates/horizon-ui/src/editor.rs:764`: opening `.hor` / selecting `hidl` sets `self.textmate = registry.textmate_for_scope("source.hidl")`, so `CodeEditor::line_spans` returns raw `source.hidl` TextMate spans instead of the `hidl_lex` scanner+overlay (`self.shared_highlight`). Note: `editor.rs:2490-2496` already draws a warning stripe for `self.truncated_lines` (updating the earlier note above), while `unsupported_patterns()` is still only exposed via `editor.textmate_highlighter()`.
* `crates/horizon-ui/src/editor/languages.rs:108,142`: for scopes outside the closed `Language` enum (Lua, PowerShell, Go, YAML, etc.) and `Selection::Plain`, `self.language` falls back to `Language::Rust` and `self.highlighter` is initialized as `Highlighter::new(Language::Rust)`.

### Remaining gaps

* No exact Oniguruma parity claim beyond passing the packaged grammar parse/compile suites and reference fixtures; Unicode property tables in `src/unicode_props.rs` remain approximate, and conditional groups `(?(1)..|..)` are explicitly refused and reported.
* `TextMateHighlighter::read_up_to` returns `(Vec<SyntaxSpan>, RuleStackState, usize)` without a truncation flag (public API preserved; use `tokenize_line_checked` for `LineTokens::truncated`).
* Pre-existing dead-code warning `function kinds is never used` at `crates/horizon-syntax/src/lib.rs:3520` left untouched.
* `hidl_lex` swatches/art extraction stays in `src/hidl.rs` rather than as overlay side-outputs.
* Cross-suite corpus comparison against TextMateSharp and startup/first-open cost measurements remain out of scope for this pass.
