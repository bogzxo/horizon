# Content and localisation contracts (`crates/horizon-content`): C# regression sources

Scope: the portable content and localisation regression sources that `phase1.md` section 5 found thin (`Content`: C# 29
tests, Rust 9). One new Rust source, `crates/horizon-content/tests/content_contracts.rs` (81 tests), written against the
public API of the Rust crate, and the four production gaps its first audit found, which are closed (see "Production
changes"). No `Cargo.toml` was changed, no test dependency was added. HIDL (`horizon-hidl`, the language repository
`hidl`), the root facade, other crates and the 3D and Hex projects are untouched.

Status date: 2026-12-20. This file was written without running anything; the first run was the integrated baseline and
the checks at the end are the current results (see "Baseline confirmed" and "Checks"). The behaviours the tests assert
were each confirmed by reading the Rust source that produces them, and the expectations that come from C# by reading
the C# source and its tests.

## Method

Read every C# test of `Horizon.Tests/Content` (`ContentSourceTests`, `ContentRetentionTests`, `MemoryContent`,
`ContentDecodeTests`, `PackagedAssetsTests`), the C# production contracts they pin (`IndexedContent`, `OverlayContent`,
`DiskContent`, `ContentFiles`, `FoundContent`, `AssetScope`, `AssetManager` scope retention, `ContentScripts`,
`Localisation`), and every module of `horizon-content` (`source`, `memory`, `overlay`, `disk`, `paths`, `assets`,
`state`, `watch`, `primed`, `fetch`, `scripts`, `localization`, `error`) plus the HIDL include resolution
(`horizon-hidl` `interp.rs`) the scripts go through.

Not repeated here: the 6 unit tests of `paths.rs` (rooted and canonical detection, relative normalisation, patterns,
absolute normalisation, `lexical_absolute`), the 3 of `localization.rs` (nested and joined texts, `available` and
`find_near` on one source, the error cases as `is_err`), and `horizon-tilemap/tests/reference_content.rs`. Where a case
overlaps, the new test asserts something more (the exact error, an overlay, a second source).

The tests use `ContentStore::new(..)` instances, never `ContentStore::global()`, so they do not share state with each
other or with the rest of the workspace. The only file system use is reading two files of this crate
(`Cargo.toml` and `src/lib.rs`) through `CARGO_MANIFEST_DIR`; the disk-root tests only build paths as strings under that
folder and never touch them. Two small test-local `ContentSource` implementations stand in for what C# gets from the disk
or a stream: `TrickleSource` (one byte per read, the C# `MemoryContent.Trickle`) and `StampedSource` (a package whose
write times the test sets, which is what a real disk changes by itself). They implement the public trait; they are not a
mock of the crate.

## C# test to Rust test

| C# source | Rust tests (`content_contracts.rs`) |
|---|---|
| `ContentSourceTests`: package path normalisation (`\`, `.`, `..`, `//`, empty) | `a_package_path_is_normalised_whatever_way_it_is_written`, `a_file_is_added_under_the_path_the_package_keeps_it_by` |
| `ContentSourceTests`: a path cannot leave the package, rooted paths, `Exists("../..")`, `DirectoryExists("..")`, `EnumerateFiles("..")` | `a_path_cannot_leave_the_package`, `a_rooted_path_is_no_package_path_unless_the_package_answers_for_a_disk_folder` |
| `ContentSourceTests`: case sensitive everywhere, missing file is not found | `paths_are_case_sensitive_on_every_host`, `a_missing_file_is_not_found_and_says_which` |
| `ContentSourceTests`: files vs folders, missing folders, `GetLastWriteTimeUtc` of a package | `files_and_folders_are_told_apart_and_missing_ones_are_empty` |
| `ContentSourceTests`: listings by folder, pattern (`*.hor`, `moves.*`, `*.*`), recursion, directories, root | `listings_follow_the_folder_the_pattern_and_whether_they_recurse` |
| `ContentSourceTests`: a package answers for the absolute paths of its disk root, listing returns disk paths | `a_package_answers_for_the_absolute_paths_of_the_folder_it_stands_for` |
| `ContentSourceTests`: reading helpers with trickle streams, BOM, lines, seekable stream | `reading_helpers_cope_with_streams_that_trickle`, `text_is_read_by_its_byte_order_mark`, `lines_end_at_either_newline_and_do_not_end_with_an_empty_one` |
| `ContentSourceTests`: loose files win over packed, resolve to disk vs package, no shared cache key | `an_overlay_needs_a_source`, `loose_files_win_over_packed_ones_and_the_rest_come_from_the_package`, `a_loose_file_resolves_to_the_disk_and_a_packed_one_to_the_package` |
| `ContentSourceTests`: an overlay lists a file that is loose and packed once (also by absolute path, also directories) | `an_overlay_lists_a_file_that_is_loose_and_packed_once` |
| `ContentSourceTests`: `DiskContent` keeps relative paths relative and absolute ones absolute | `a_disk_keeps_relative_listings_relative_and_absolute_ones_absolute` |
| `ContentSourceTests`: a cache key changes with the source but the path does not | `a_cache_key_changes_with_the_source_but_the_path_doesnt`, `a_cache_key_can_carry_the_write_time_of_the_file`, `found_content_that_was_made_by_hand_has_no_source_to_read`, `a_store_reads_through_whatever_source_is_installed` |
| `ContentRetentionTests`: an absolute alias still opens the same file after resolving an overlay | `an_absolute_alias_still_opens_the_same_file_after_resolving_an_overlay` |
| `AssetScope` / `AssetManager.Own`, `Retain`, `Release` (what a scene frees and what stays) | `releasing_a_scope_frees_what_only_it_used`, `an_entered_scope_owns_what_is_made_in_it`, `a_global_entry_is_nobodys_even_inside_a_scope`, `a_released_scope_owns_nothing_that_is_made_after` |
| Finalizers of a scope (no C# test, the Rust scope adds `on_release`/`finalize`) | `finalizers_run_newest_first_once_and_a_failing_one_does_not_stop_the_rest` |
| Decoded caches keyed by `ContentFiles.CacheKey`, invalidated on `NotifyReloaded` | `a_named_asset_is_loaded_once_and_a_failed_load_leaves_nothing`, `storing_again_replaces_the_value_and_keeps_every_owner`, `invalidating_by_key_prefix_and_path_drops_every_version_of_a_file`, `a_reload_notice_drops_what_was_cached_for_the_path_it_names`, `a_reload_subscription_does_not_keep_the_cache_or_the_store_alive`, `listeners_hear_every_notice_in_the_order_they_subscribed` |
| Reload by write time (`GetLastWriteTimeUtc` in cache keys, the editor reload loop) | `a_watcher_reports_a_file_that_changed_appeared_or_went`, `watching_a_path_again_keeps_what_was_remembered_and_the_limit_holds`, `a_watcher_only_looks_once_the_interval_has_passed`, `a_source_without_write_times_never_reports_a_change`, `a_change_that_is_seen_drops_what_was_cached_for_the_file` |
| Pending and failed sources (no C# counterpart: the browser build only) | `a_file_that_is_being_fetched_is_pending_until_its_bytes_arrive`, `priming_says_whether_it_added_replaced_or_changed_nothing`, `a_failed_fetch_says_why_until_the_file_arrives`, `a_source_that_holds_a_limit_of_bytes_says_which_file_did_not_fit`, `a_primed_source_is_shared_by_its_clones_and_takes_package_paths_only`, `an_overlay_says_how_far_a_file_has_come_by_the_best_of_its_sources` |
| Fetching (native transport only, see below) | module `fetching`: `a_fetched_file_arrives_in_the_source_it_is_read_from`, `a_fetch_that_fails_leaves_the_reason_in_the_source`, `a_fetch_names_a_file_of_the_package_or_fails_before_it_starts`, `a_file_larger_than_the_limit_is_refused`, `fetching_a_list_reports_what_was_stored_unchanged_and_failed`, `a_manifest_that_lists_too_many_files_is_refused_whole`, `a_future_that_is_dropped_before_it_runs_leaves_nothing_pending`, `a_spawned_fetch_marks_its_files_pending_and_reports_when_it_is_done`, `a_file_that_was_replaced_tells_the_store_so_that_caches_let_go_of_it` |
| `ContentDecodeTests.ScriptsIncludeFilesNextToTheIncludedFileInsideThePackage` | `scripts_include_files_next_to_the_included_file_inside_the_package` (the same three files and the answer 42, plus the includes in the order they were read), `a_script_is_found_whichever_way_its_path_is_written`, `an_include_that_climbs_out_of_the_scripts_folder_is_found_and_listed_once`, `an_include_that_is_missing_fails_the_script` |
| Script includes of files that are pending or failed, cycles, overlays | `a_script_that_is_missing_is_not_found_and_one_that_is_arriving_is_pending`, `an_include_that_is_arriving_makes_the_script_pending_so_it_can_be_run_again`, `an_include_that_failed_to_arrive_is_an_error_of_the_script_with_the_reason`, `includes_that_go_round_in_a_circle_fail_instead_of_running_for_ever`, `a_loose_script_replaces_the_packed_one_and_its_includes_come_from_the_same_overlay` |
| `ContentDecodeTests.LanguagesAreListedAndReadOutOfThePackage` and `Localisation.Load`, `Available`, `FindNear`, `Read` | `languages_are_listed_and_read_out_of_the_package`, `a_language_that_is_not_there_or_does_not_read_leaves_the_loaded_one_alone`, `a_language_file_that_is_not_a_script_or_has_a_bad_line_says_so`, `a_language_file_cannot_call_back_into_the_host`, `languages_are_read_through_an_overlay_where_a_loose_file_wins_and_is_listed_once`, `languages_are_listed_by_their_files_stem_in_a_folder_that_may_not_exist`, `the_localisation_folder_is_found_next_to_a_layout_or_some_folders_above_it` |
| `Localisation.Read` includes, `Load` leaving the texts, `Changed`, `Languages`, `In` | `a_language_file_includes_files_the_way_c_sharp_reads_them`, `a_language_that_is_pending_or_has_a_pending_include_leaves_the_loaded_one_and_loads_later`, `reading_a_file_of_texts_keeps_the_kind_of_failure`, `listeners_hear_a_language_load_and_only_a_load_that_worked`, `a_listener_goes_with_the_texts_it_was_added_to`, `the_languages_of_the_folder_that_was_loaded_are_listed`, `what_a_key_says_in_another_language_is_read_once_without_loading_it`, `a_language_that_is_still_being_fetched_is_asked_for_again_until_it_arrives` |
| Include resolution over a source | `includes_over_a_source_say_what_they_read_and_what_is_still_arriving` |
| `OverlayContent.GetLastWriteTimeUtc` (`Owner`), a path that is no path | `an_overlay_gives_the_write_time_of_the_source_that_owns_the_path`, `an_overlay_asked_about_a_path_that_is_no_path_answers_like_for_a_missing_one` |
| `PrimedSource` and paths that are no package paths | `a_primed_source_treats_a_path_that_is_no_package_path_the_same_way_everywhere` |

## Behaviour pinned that is not in a C# test

These come from the C# production code rather than a C# test, and from the Rust API where C# has no counterpart:

- Scope retention follows `AssetManager.Own`, `Retain` and `Release`: an unnamed asset goes with the scope that made it,
  a named one goes when no scope uses it any more, and one that anybody asked for outside of any scope (or while a
  global scope was entered) is kept for good. The Rust cache has no unnamed assets, so the pinned/owned split is what
  is tested. A released scope enters as no scope (`AssetScope.Enter`).
- `AssetScope::on_release`/`finalize` have no C# counterpart (the C# disposers live in `ObjectManager`). They are
  tested for the contract their documentation states: newest first, once, a panicking finalizer does not stop the others,
  one added late runs at once.
- `ReloadWatcher`, `PrimedSource` and `FetchSource` are Rust additions for the browser and editor builds. They are
  tested against their own documentation, with the two ends that matter to other crates: what an `OverlaySource`
  reports for them and what the cache does when a reload is noticed.

## What has no Rust counterpart, and why

| C# source | Reason |
|---|---|
| `ContentRetentionTests` (Aseprite, `UISprite`, `TextureAtlas` pending, `SpriteSheetDefinition`), `ContentDecodeTests` readers (PNG, sprite image cache, Aseprite, Tiled map with tilesets and templates, BMFont, shader includes and programs, sounds), `PackagedAssetsTests` | They test decoders and the shipped asset set, which live in other crates (`horizon-atlas`, `horizon-tilemap`, `horizon-audio`, ...) and have their own tests (the tilemap one already reads tilesets across package folders). A content-crate test would have to depend on them. Nothing in this crate is left to port from them. |
| The once-per-key missing-text log of `Localisation.Missing` | Logging is the caller's: `get` hands back the key, `has` says whether there is a text. |
| Cancelling a fetch, a source that is cancelled while pending | The crate has no cancellation API. The only supported behaviours are tested: a fetch future that is dropped before it is polled marks nothing, and a path that cannot be fetched fails before it starts. On the native transport a fetch finishes in one poll, so there is no pending window to cancel in. A fetch that is dropped after it has started could only exist on the browser transport, which cannot be driven without a browser. |
| `FetchSource` over HTTP, `spawn_fetch` as a browser task | wasm32 only. The wasm32 build compiles the tests, the `fetching` module is excluded from it (`cfg(not(target_arch = "wasm32"))`). |

## Production changes (closing the findings of the first audit)

All in `crates/horizon-content/src`, additive: every public item keeps its name, signature and behaviour for callers that
used it (nothing in the workspace outside the crate calls anything changed, `horizon-atlas` and `horizon-tilemap` were
re-checked).

1. **Localisation through a source, with includes and kept errors** (`localization.rs`, `scripts.rs`, `source.rs`).
   - A language file now runs with `include` reading from the same `ContentSource`, the way `Localisation.Read` does: the
     text is evaluated with no file, so an include is a path from the root of the source and the includes of an included
     file are next to it. (That is the C# rule, checked in `HIDLRuntime.Include`: `BaseDirectory` is `null` for
     `Evaluate`. It is not "next to the language file"; an include of a sibling must name its folder.)
   - New `Localization::load` and `read_file_checked` keep the kind of failure as a `ContentError`: `NotFound` (naming the
     file) for a language that is not in the folder, `Pending` for a file, or a file it includes, that is still being
     fetched, `Io` for one that failed to arrive, `InvalidData` for one that is no language. `load_from_source` and
     `read_file` are the same calls with the error as the text they always gave ("There is no ... there is no ...",
     "`<file>` has to declare an object called strings.", and so on), so callers are unaffected. A failed load of any
     kind leaves the texts, the language and the folder as they were, and tells no listener.
   - New `SourceIncludeResolver` (`new`, `in_folder`, `resolve`, `includes`, `take_blocked`, `into_includes`) is
     `IncludeResolver` over any source, not only a store; both share one implementation. New
     `source::explain_missing(&dyn ContentSource, path, error)` is what `ContentStore::explain_missing` now calls.
     `parse_localization_hor` (text only, no source) keeps its behaviour and has no includes.
2. **`Changed`, `Languages` and `In`** (`localization.rs`).
   - `on_changed(Arc<dyn Fn() + Send + Sync>) -> ListenerId` and `off_changed(id) -> bool` are `Localisation.Changed`:
     called after a successful load, in the order added, on the loading thread. The subscriptions belong to the
     `Localization`: dropping it drops the listeners (and what they hold), and a clone starts with none.
   - `languages(&dyn ContentSource)` is `Localisation.Languages`: the languages of the folder that was loaded, empty with
     none loaded.
   - `in_language(&ContentStore, language, key)` is `Localisation.In`: the loaded language answers from its texts,
     another one is read once from the store's installed source and remembered by the cache key of its file, until the
     next load or a different installed source. One that does not read is remembered as no use. One that is not there,
     or is still being fetched (it or an include of it), is not remembered, so asking again finds it when it arrives.
     (It takes the store, not a source, because the cache key is what ties a read to an installed source.)
3. **Overlay folder times** (`overlay.rs`): `OverlaySource::last_write_time_utc` asks the owner of the path (the first
   source with the file *or the folder*), as `OverlayContent.GetLastWriteTimeUtc` does, so a folder only a later source
   has no longer reports nothing. For a file the answer is the same as before.
4. **One reading of a path in `PrimedSource`** (`primed.rs`): `mark_pending`, `prime`, `mark_failed`, `forget`,
   `load_state` and the error of `open_read` all go through `key_of`, so a path that is no package path (rooted, or
   leaving the package) is never noted, forgotten or looked up as another file: `mark_failed` ignores it, `forget` says
   `false`, `load_state` says `Missing`, `open_read` gives `InvalidPath` (it gave `NotFound`, or the state of the file the
   path looked like once its root was dropped). `explain_missing` passes that error through. `mark_failed` still returns
   nothing, so existing callers compile; a caller that wants the refusal has `mark_pending`.

Not a finding, checked: the Rust overlay answers a rooted path with its absolute form without asking the sources, which
looks like a difference. C# `OverlayContent.ResolvePath` does the same (`Path.GetFullPath(path)` for a rooted path).

Open, by design: `Localization::in_language` and the C# `In` read the other languages lazily and on the thread that asks;
nothing watches the folder for a changed file (a reload notice through `ContentStore::notify_reloaded` does not clear
the remembered languages, a `load` does, as in C#).

## Baseline confirmed (2026-12-20)

`target/astra-integration/native-baseline/all.log` (`cargo test --workspace --all-features --no-fail-fast`, before the
changes below) ran this crate: 9 unit tests ok, `content_contracts` 81 passed 0 failed, 0 doc tests. Nothing of
`horizon-content` is in `all-failures.tsv`. The "Nothing was run" note this file ended with was stale and is gone.
The 81 tests are unchanged and still pass after the changes below.

## Installed localization, asset scopes and browser content (Phase 1 verification, 2026-12-20)

Scope: `crates/horizon-content`, the root `tests/content_workflows.rs`, this file. Reading came first; what the code
does with a real game's files is in `content_workflows.rs`, what a cache or a language does when it is called back into
is in `crates/horizon-content/tests/content_reentrancy.rs`, the shared-language API is in `tests/locale_snapshot.rs`.

### Can a language be installed and used in a real workflow?

* **Installed:** yes. With the `assets` feature `GameEngine::new` puts an empty `Localization` in `engine.resources`;
  a game fills it (`engine.resources.get_mut::<Localization>()`, `load(&*assets.store().source(), "ui/localisation",
  "en-gb")`), and the real `Fighter2D/Assets/ui/localisation/en-gb.hor` loads, substitutes (`app.window_title` with a
  version, `common.player` with a number), resolves `@key`, `@@key` and a missing key, and is still there after frames
  (`the_language_of_the_game_installs_on_the_engine_and_reads_back`).
* **Every key the real game asks for exists:** `every_key_the_fighter_layouts_and_code_ask_for_is_in_the_language`
  reads each `"@key"` of `Fighter2D/Assets/ui/layouts/*.hor` and each `Localisation.Get/Format/Has("key")` of the C#
  code (313 literal keys, and the 14 `"prefix" + something` keys, which need a key that starts that way) against
  the real `en-gb.hor`. None is missing.
* **Used by the UI:** not by anything in this scope. Before this work nothing outside `horizon-content` read the
  resource (no `resolve` in `horizon-ui`, `horizon-layout`, `horizon-text`); the engine and UI owners were told and
  are wiring it (`crates/horizon-ui/src/localization.rs`, `engine.rs`), which is what the snapshot API below is for.
* **Reload is the game's to wire:** `Assets2D::pump` only reloads documents loaded through `Assets2D` (scenes,
  prefabs, images, ...), a language is read by `Localization::load` and so is not watched by it. A game watches the file
  with `ReloadWatcher` (`poll_and_notify`) and loads again on the notice, which
  `a_language_that_changes_on_disk_is_noticed_and_loaded_again_without_disturbing_readers` does with a loose file
  appearing over the packed one, changing, breaking, and going.
* **Fallback is the game's too, as in C#:** `Localisation` has no fallback language; a key a language lacks is the key.
  `Localization::in_language` gives the shipped language's text for it
  (`a_loose_language_shadows_the_packed_one_and_a_partial_one_falls_back_to_the_other`). A loose file replaces the packed
  file of the same name as a whole, what it lacks is gone (the same as C#'s overlay).

### Production changes

1. **`AssetCache` dropped assets under its own lock** (`assets.rs`). `insert` over an existing key, `invalidate`,
   `invalidate_prefix`, `invalidate_path`, `release_scope` and `clear` dropped the replaced or removed assets while the
   map's mutex was held, so an asset whose `Drop` asks the cache it was in (`len`, `contains`, `get`) waited for the
   lock it was dropped under and the thread hung (`an_asset_that_asks_the_cache_when_it_is_dropped_does_not_wait_for_it`
   hung for 10 s before the change, and `finishes` failed it). They are taken out under the lock and dropped after it.
2. **`AssetCache::reload` took a scene's asset out of the scene** (`assets.rs`). It was `insert`, which pins an asset
   stored with no scope entered, so a reload by a watcher or an editor, which has no scope, made a scene-owned asset
   permanent and `release_scope` kept it (the documented behaviour is "replaces the value while keeping scope/pin
   metadata"). It now replaces the value, keeps who owns it, adds a scope that is given or entered as one more owner, and
   owns an asset that was never cached like `insert` (`a_reload_changes_the_value_and_not_who_owns_it`,
   `a_reload_in_an_entered_scope_adds_that_scope_as_an_owner`).
3. **A shared, immutable language** (`localization.rs`, requested by the engine and UI owners): the texts, language and
   folder are one `Arc` catalog, so `Localization::clone` is O(1) (it copied every text); `generation()` (0, then one
   more per load that worked, none for one that failed); `snapshot() -> LocaleSnapshot` (O(1); `Clone + Send + Sync`;
   `get`, `has`, `format`, `resolve_text`, `resolve_cow`, `resolve`, `keys`, `count`, `language`, `folder`, `generation`
   and `same_source`, which is pointer identity of the catalog, so two catalogs loaded apart at the same generation are not
   the same); `Localization::resolve_text<'a>(&'a self, &'a str) -> &'a str` (the allocation-free resolve;
   `resolve_cow` now calls it and is always borrowed). The old API is unchanged. C# `Resolve` needs no dynamic string, so
   `format` stays a separate call.

Checked and fine: listeners of `Localization::on_changed` and `ContentStore::on_reloaded` are copied out of their lock
before they are called, so one may subscribe or leave while it is being told (the notice in progress is the list as it
was); `AssetScope::finalize` runs finalizers outside its lock, a finalizer may add another (runs at once), finalize
again (0) or release the scope in the cache again (0 freed); a scene's finalizer that asks `Assets2D::cached_count`
sees the scope already released.

### Tests added

| File | Tests |
|---|---|
| `crates/horizon-content/tests/content_reentrancy.rs` | 6: drop of an asset that asks its cache, reload keeps owners (2), finalizer reentrancy, reload-listener subscribe/leave while notified, language listeners in order and leaving |
| `crates/horizon-content/tests/locale_snapshot.rs` | 11: thread sharing, empty snapshot, generation on loads that work and fail, immutability, clones and `same_source`, equal generation with different sources, replaced resource, borrowed resolution (pointer equality), empty and escaped text (`""`, `@`, `@@`, `@@x`, `@@@x`), `format`, a 20,000-text language |
| `crates/horizon-content/tests/content_overlay_disk.rs` | 5: the C# `LooseFilesWinOver...` and `AnOverlayListsAFile...Once` on a real folder made for the test (loose-only read, `resolve_path` loose/packed/rooted, store cache keys, listings once, nested and disk-only folders, a loose file removed) |
| `tests/content_workflows.rs` (root, native only: disk, temp files, Fighter2D's real assets) | 9: engine install with the real language, every key asked for exists, loose-over-packed and fallback, language reload on disk, scene document reload through `Assets2D::pump`, scene replacement frees assets and runs finalizers once (reentrant), assets shared by two scenes, a scene releasing itself, a browser-style `PrimedSource` that is pending, arrives, or fails |

The workflow file writes only to a folder of its own under the temp dir (`horizon-content-workflows-<pid>-<name>`),
removes the files it made one by one, and gives its loose files write times in the future so two writes in one moment
are two changes to a watcher.

Not covered here and why: `FetchSource` (wasm only: there is no `fetch` natively, its contract tests are the native
`fetching` module and the wasm compile check); a real browser run; the UI's use of `@key` (another owner).

## Differences that are by design (not findings)

- C# `DateTime.MinValue` for a missing write time is `None` here (`last_write_time_utc`), and a stamped file's cache key
  has the write time in nanoseconds since the epoch appended (`cache_key_with_mtime`).
- C# throws `FileNotFoundException`/`ArgumentException`; Rust returns an `io::Error` whose payload is a `ContentError`
  (`ContentError::of`). `NotFound` is `ErrorKind::NotFound`, a bad path is `InvalidInput`, `Pending` is `WouldBlock`.
- `MemorySource::resolve_path` of a path that cannot be resolved hands it back as written (C# `ResolvePath` throws), so a
  cache key is never made for it that matches a file. Asserted in `a_path_cannot_leave_the_package`.
- `DiskSource` and the overlay return host separators for listings of a relative folder (the C# `DiskContent` does the
  same); the tests compare listings by slash-normalised names where a disk is involved.
- C# `Available` orders with the culture comparer; Rust sorts by bytes. For the file names of a language folder the order
  is the same unless they differ by case only.

## Checks

Shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`.

```text
cargo test -p horizon-content                                   (2026-12-20)
  unit 9 ok, content_contracts 81 ok, content_reentrancy 6 ok, locale_snapshot 11 ok, doc-tests 0: 107 passed, 0 failed
cargo test -p horizon-content --test content_overlay_disk       : 5 passed, 0 failed (crosswalk-review pairs 3 and 4)
cargo check -p horizon-content --lib --tests --target wasm32-unknown-unknown   : Finished, no warnings
cargo test --test content_workflows                            (root crate, native)
  BLOCKED (2026-12-20, HorizonNativePhase1): did not compile; unrelated concurrent horizon-input error (read_text_line missing in crates/horizon-input/src/script.rs) before content_workflows ran. No content/atlas files changed.
rustfmt --edition 2024 --config skip_children=true  (the files of crates/horizon-content and tests/content_workflows.rs)
```

Before the fixes, `content_reentrancy` failed two of its six tests (`an_asset_that_asks_the_cache_when_it_is_dropped_does_not_wait_for_it`:
the cache was locked while the asset dropped, and `a_reload_changes_the_value_and_not_who_owns_it`: `release_scope`
freed 0 where the scene still owned the asset), which is how the two production issues above were confirmed.

Not run: the wasm test binaries (a wasm check compiles them; threads in `content_reentrancy` and the disk in `content_workflows`
are native only, the latter is `cfg`'d out on wasm32), any benchmark, app or GPU work.

## 2026-12-20 source-identity cache fix & content pipeline follow-up

### Production changes

1. **`ContentSource::source_id(&self) -> u64`** (`crates/horizon-content/src/source.rs`, `memory.rs`, `disk.rs`, `overlay.rs`, `primed.rs`):
   - Added `pub fn next_source_id() -> u64` (process-wide monotonic non-zero `AtomicU64`) and defaulted `ContentSource::source_id(&self) -> u64 { 0 }` (100% backwards-compatible for custom implementations).
   - `MemorySource` (reusing its existing ID), `DiskSource` (including `Default`), and `OverlaySource` allocate unique non-zero IDs; `PrimedSource` delegates to its shared inner `MemorySource` so clones share identity while distinct instances differ.
2. **`SoundCache::load_from_source` source-key isolation fix** (`crates/horizon-audio/src/content.rs`):
   - Previously keyed `AssetCache` solely by `resolved` path, so two distinct `ContentSource` instances sharing `"sounds/hit.wav"` collided and returned the first source's cached sound.
   - Now keys by `format!("src:{source_id}|{resolved}")` when `source_id != 0` (preserving `AssetCache::invalidate_path` matching via `|{path}`), matching C# `ContentDecodeTests.ASoundIsReadOutOfThePackageAndItsCacheKnowsWhichSource`.

### Tests added

| File | Tests | What is covered |
| --- | ---: | --- |
| `crates/horizon-audio/tests/content_cache_identity.rs` (`--features content`) | 3 | `load_from_source` and `load_from_store` source isolation (`100` vs `20000` at `sounds/hit.wav`), same-source reuse + `release_scope`, `attach_reload` + `store.notify_reloaded` invalidation |
| `tests/content_pipeline_reference.rs` (`--features assets`; portable + native disk) | 9 | `portable` (5, Wasm-compatible): missing/pending/failed via `ContentStore::explain_missing` + failed-refresh/oversized-prime preservation, overlay best `LoadState` + distinct `source_id`, `AssetCache` shared scopes + reload ownership + failed reload preserving prior `Arc`, `AssetScope::finalize` newest-first with panicking finalizer, pending other language not negatively cached. `native_disk` (4, isolated temp dirs + real `Fighter2D/Assets`): loose-vs-packed disk overlay precedence/dedup/mtime key/removal restore, `ReloadWatcher` hot reload + corrupt file preserving v1 catalog/snapshot, packaged `Fighter2D` bytes round-trip through `MemorySource`, loose `fr-fr.hor` overlaid on real `en-gb.hor` via `in_language` |

### Verification (`--locked`, C target, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`)

Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\contentMore\`; crosswalk CSV at `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\contentMore.csv`.

| Command | Result | Log |
| --- | --- | --- |
| `cargo test --locked -p horizon-content --no-fail-fast` | **PASS** — `lib` 9, `content_contracts` 81, `content_overlay_disk` 5, `content_reentrancy` 6, `locale_snapshot` 11, doctest 0 (**112/0/0**, exit 0, 0 warnings) | `horizon-content-native.log` |
| `cargo test --locked -p horizon-audio --features content --test content_cache_identity --no-fail-fast` | **PASS** — **3/0/0** (exit 0, 0 warnings) | `audio-content-cache-identity.log` |
| `cargo test --locked -p horizon --test content_pipeline_reference --no-fail-fast` | **PASS** — **9/0/0** (exit 0; unused `ContentSource` import in `native_disk` removed afterward) | `root-content-pipeline-reference.log` |
| `cargo check --locked -p horizon-content --lib --tests --target wasm32-unknown-unknown` | **PASS** (exit 0, 0 warnings) | `wasm-horizon-content.log` |
| `cargo check --locked -p horizon-audio --features content --test content_cache_identity --target wasm32-unknown-unknown` | **PASS** (exit 0, 0 warnings) | `wasm-audio-content-cache-identity.log` |
| `cargo check --locked -p horizon --test content_pipeline_reference --target wasm32-unknown-unknown` | **PASS** (exit 0, 0 warnings in owned test; pre-existing warnings in `horizon`/`horizon-ui`) | `wasm-root-content-pipeline-reference.log` |

### Remaining gaps & IO differences

- Browser `FetchSource` HTTP transport and in-flight cancellation remain Wasm-runtime-only (no explicit cancellation token API; future dropped before polling marks nothing, and native fetch completes in one poll).
- `PackagedAssetsTests.EveryShippedFileReadsOutOfAPackageInMemory` covers decoders across `horizon-atlas`, `horizon-tilemap`, fonts, and shaders — `content_pipeline_reference` covers byte round-trip through `MemorySource` only; decoder parity remains owned by those crates.
- `DiskSource` follows host case sensitivity and path separators; `MemorySource` is case-sensitive on every host; `OverlaySource` deduplicates case-insensitively on Windows to match C# `OverlayContent.Distinct`.
- Custom third-party `ContentSource` impls that do not override `source_id()` return `0` and fall back to resolved-path keying in `SoundCache::load_from_source`.
- No browser route, GPU, audio device, or `src/loading` edits ran in this pass.
