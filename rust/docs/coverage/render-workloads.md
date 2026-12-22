# Render workloads: reusable against rebuilt, retained against immediate

What this is: repeatable, deterministic comparisons of **the same rendered result produced in more than one way** on the real Horizon types (`Canvas`, `DrawList`, `UiCompositor`, `CodeEditor`). Each comparison has a parity test that runs in the ordinary suite and an opt-in timing workload that prints raw samples. **No timing has been run. No speed is claimed anywhere in this file.** The numbers a run produces belong to that run, that machine and that load.

Files include `tests/render_workloads.rs` (the integration target, auto-discovered, no manifest edit), `tests/render_workloads/{support,batches,compositor,editor}.rs`, `scripts/measure-render-workloads.ps1`, this file.

## What exists already, so nothing here duplicates it

* No render or UI timing evidence exists in the Rust tree. The workloads that do (`horizon-tilemap/tests/resolve_paths_workload.rs`, `horizon-physics2d/src/workloads.rs`) are for tile resolution and physics; this follows their pattern (opt-in, checksums prove the work, `HORIZON_WORKLOAD_*` knobs) and adds balanced order and raw samples.
* `tests/ui_allocations.rs` counts allocations for diagnostics widgets (feature `allocation-counts`); not a render comparison.
* `docs/coverage/ui.md` lists retained against immediate paint as "needs comparison" (rows for `UIInBetween`, retained draw list). The existing tests (`window_contracts.rs`, `runtime.rs`) assert repaint counts for single cases, not equivalence over a sequence of changes, and no cost.
* The C# side has no benchmark for these paths (`grep Stopwatch` finds frame tracing and pacing only). The C# behaviour they are held to is read from source: `Horizon.UI/Drawing/UIDrawList.cs` (`SameAs`: a UI that did not change paints an equal list and the second is not drawn; runs of two images and the skin), `UIDrawList.Frames.cs` and `UIInBetween.cs` (frames of a tick reused between ticks, stationary frames bypass per quad resolution), `Horizon.Tests/UI/PaintReuseTests.cs`.

## The comparisons

### 1. Reusable against rebuilt 2D batches (`batches.rs`)

A list of rows as a UI paints them (background, an icon from one of two images, a text label, a badge on every third row), written once against `Draw2D` so it paints into a `Canvas` directly or records into a `DrawList`. The scene uses no polygons or polylines.

| Candidate (static list, 2000 rows) | What a frame does |
| --- | --- |
| `direct_each_frame` | clear the canvas, paint the rows |
| `replay_recorded` | clear, replay a list recorded once |
| `append_baked` | clear, append the `Baked` form of that list |
| `append_prebuilt_canvas` | clear, `Canvas::append` a canvas painted once (the "UI did not change" path) |

| Candidate (scrolling list, a sample is one pass down in `inner` steps) | What a frame does |
| --- | --- |
| `direct_each_frame` | paint with the scroll in the transform |
| `rerecord_and_replay_each_frame` | record a new list, replay it |
| `replay_recorded_translated` | replay a list recorded once with `Replay::translated` |

Parity (ordinary tests): every candidate's canvas has the same command and image snapshot digest and the same counts (`quads`, `batches`, `mesh_vertices`), for the static list and for four scroll offsets. Also asserted: the clip leaves only the rows in sight in the canvas, so a replay of 2000 rows is a frame of the visible ones.

### 2. Adjacent texture batching (`batches.rs`)

8192 non-overlapping sprites in a 64 column grid, drawn as `interleaved_two_images` (A, B, A, B), `grouped_two_images` (all A then all B) and `one_image_atlas` (a source rectangle of one image). Because the sprites do not overlap, order cannot change a pixel, so the three show the same picture. Asserted counts (ordinary test, 512 sprites): interleaved = one batch per sprite, grouped = 2, atlas = 1. Overlapping sprites of two images stay one batch each (draw order is never changed), asserted as well. This is the Rust form of the C# run rule (two images fit in a run; a third starts another). The timing is the cost of building the canvas, not of drawing it.

### 3. Retained against immediate compositor (`compositor.rs`)

8 `UiModule`s of 40 labels and a button every fourth row, in a `vstack`. A frame is the change, `update`, then the painting:

| Candidate | Painting |
| --- | --- |
| `update_only` | none; the share of `update` and the change, to be subtracted by eye |
| `immediate_draw` | `UiCompositor::draw` into one canvas |
| `retained_layers` | `draw_retained`, the per module canvases handed over unmerged |
| `retained_append` | `draw_retained`, then all layers `Canvas::append`ed into one canvas |

Three scenarios: `Nothing` (the UI stands still), `OneModule` (a label of the first module gets new text) and `EveryModule`. Each candidate has its own fixture built the same way and warmed once, so the first frame is not a cold start. Parity (ordinary tests, 4 modules, a 7 step sequence of the three changes): the appended retained layers have the same quads, mesh vertices and canvas hash as the immediate canvas after every step; `repainted` is 0, 1 and the module count as the change is nothing, one or every module; a changed label shows in the retained output. What is not timed: drawing the canvases on a GPU (the engine draws retained layers one after another), and hit testing.

### 4. Long document, scrolling and editing (`editor.rs`)

`CodeEditor` over 20,000 generated lines of code-like text (some lines wider than the 900 by 600 window), with and without word wrap, painted through `Widget::paint` with the real mono font and default theme.

* Scrolling: `warm_editor_scrolled` (one editor, three wheel lines a frame, caches kept) against `new_editor_each_frame` (a new editor for the same text scrolled to the same place). A sample is one pass of `inner` frames from the top.
* Editing and invalidation: an `x` typed on an even frame and removed on an odd one, at lines spread over the document (mostly outside the window, as a find and replace or a language server does), then the frame painted. `edit_warm_editor` (`apply_edit`: wrap counts, folds and highlights are updated by version), `set_text_each_frame` (`set_text` of the whole text, then the scroll put back, because `set_text` resets it) and `new_editor_each_frame`.

Parity (ordinary tests, 400 lines): a warm editor scrolled in steps has the same canvas hash and counts as a new editor scrolled to the same place, wrapped and not, over 12 steps; after ten edits the three ways have equal document text, counts and canvas hash; an even cycle of edits returns to the original text.

## Timing, and how it is kept honest

* Ordinary tests never time anything: `cargo test -p horizon --test render_workloads`.
* The eight timing tests are `#[ignore]` and refuse a debug build. They need `--release` and say so.
* Warmups are whole samples. Order is balanced: each round runs every candidate once, in a rotation by round and reversed on alternate passes, so over `2n` rounds each candidate has each place and each neighbour equally often. Rounds are rounded up to a multiple of `2n`; the request and what ran are printed.
* A sample is `inner` frames; the printed unit is nanoseconds per frame. A candidate whose frames differ (scroll, edits) cycles through exactly `inner` frames, so every sample ends on the same frame, and the counts of that frame must be equal in every sample or the run stops.
* Printed: counts of work (quads, batches, mesh vertices, repaints), **every raw sample in collection order**, min, median, p90, p99 and max, and the median over the first candidate's median as a plain ratio of this run. With fewer than 100 samples the p99 is the maximum. JSON per workload goes to `HORIZON_WORKLOAD_OUT` (keep it on C:).
* No assertion on a time anywhere.

## Run (only after the time is agreed)

```
scripts\measure-render-workloads.ps1 -Build                  # compile the release test binary only
scripts\measure-render-workloads.ps1 -Filter time_compositor -Rounds 16
scripts\measure-render-workloads.ps1                         # all eight, 16 rounds, 3 warmups
```

The script keeps the target directory and output on C:, writes `run.txt` (CPU, power plan, how many other cargo, rustc and rust-analyzer processes were running, git head and the number of dirty files) next to `console.txt` and the JSON. The editor workloads on 20,000 lines take minutes in release; `HORIZON_WORKLOAD_INNER`, `_ROUNDS` and `_WARMUPS` shrink them. Release builds of the root crate are long; run `-Build` first.

## Limits, stated

* CPU side only. GPU draw cost, upload, glass and post effects are not in these frames.
* The immediate and retained compositors are compared on a fixed fixture; a fixture with glass, popups, scroll panels or interpolating modules would change the repaint counts and is not here.
* The editor's cache internals are not visible, so the "invalidation" is the observable cost of an edit and the equality of what it paints, not a count of cache rebuilds.
* The scrolling list candidates replay all rows and rely on the canvas dropping what the clip hides; a virtualised list that records only visible rows is a different comparison and is not made.
* A generated document is not a real source file; its line lengths are a mix, not a measured distribution.
* Image pixels are left out of canvas parity (shared glyph atlas); the images are the same `Arc`s in every candidate.

## Frozen failure analysis, 20 December 2026

The first frozen run failed five render comparisons in both configurations and a repeat-draw comparison with defaults. Derived Debug output sampled a mutable font atlas while other tests were drawing. One comparison saw three different pixel hashes for the same 512 by 512 image. Canvas::render_snapshots now numbers image bindings by first use and reads each shared texture once per comparison. The snapshot includes the pixel digest and sampling metadata, ordered batches, material images, clipping, masks, fades, geometry, quad runs and glass markers. Each new comparison observes fresh pixels. Scratch allocation and lock state are excluded. A negative regression mutates the same texture and independently varies clipping, quad position and run key.

Two additional differences were real. At scroll 13.5 translated replay moved the viewport to y = -13.5. A fixed outer clip now encloses translated contents in both the comparison and timing candidates. The first warm edit put the minimap marker at y = 11.381546 while rebuilding put it at 4. TextDocument::apply_text_edit moves the caret to the end of the replacement. New documents and set_text reset it to zero. The two reconstructed candidates now restore the expected caret for each single-character insertion and deletion. Retained repaint rules and keyboard handling are unchanged.

Both scoped commands passed 19 tests and left eight timing cases ignored. Evidence is in rw-all2.log and rw-default-final.log under the host-lifecycle subdirectory of the C Cargo target.

```powershell
cargo test --locked -p horizon --all-features --test render_workloads
cargo test --locked -p horizon --test render_workloads -- --test-threads=1
```
