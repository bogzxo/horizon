# Terminal output colours and problem matchers (the Rust core)

This is the Rust port of the two terminal features the crosswalk listed as priority 1 and missing or partial
(`F-TERM-OUTPUT-RULES`, `F-TERM-PROBLEMS` in [crosswalk/judgments.csv](crosswalk/judgments.csv)). It is the core only:
the parts that decide what is coloured and what is a problem. Nothing paints, nothing is registered and nothing reads a
pty yet; the terminal owner wires the consumers.

## Where it is

| File | What |
| --- | --- |
| `crates/horizon-terminal/src/output_rules.rs` | `TerminalOutputHighlighter`, the colouring half of `TerminalView.Output` |
| `crates/horizon-terminal/src/output_rules/pattern.rs` | The pattern engine both modules use (below) |
| `crates/horizon-terminal/src/problems.rs` | `TerminalProblemMatcher`, `TerminalProblemReader` and its wrap repair (`TerminalProblems.cs`, `TerminalProblems.Wraps.cs`) |
| `crates/horizon-terminal/src/problems/links.rs` | `TerminalLinks`, files with their line and column, and URLs |
| `crates/horizon-terminal/tests/output_rules.rs` | The C# `TerminalOutputTests`, plus precedence, alternate screen, existing colours, rule changes |
| `crates/horizon-terminal/tests/problem_matchers.rs` | The C# `TerminalLinksAndProblemsTests` and `TerminalProblemWrapsTests`, plus more matchers and pieces |

## To wire it (terminal owner)

Add `pub mod output_rules; pub mod problems;` to `crates/horizon-terminal/src/lib.rs`. No Cargo change: the crate has no
regex dependency, so the patterns run on the small engine in `output_rules/pattern.rs`.

Output colours:

1. Keep one `OutputHighlighter` (its `new()` has the 12 shipped rules; `add` takes a plugin's rule and replaces one of
   the same name) and one `OutputColouring` per view.
2. Each tick call `colouring.update(&terminal, Some(&highlighter), first_row_on_screen)`, where the second argument is
   the index of the first row on screen in the terminal's rows (scrollback first), the C# `RowOffset()`. Rows are
   worked again only when their text changed or the rules did. On the alternate screen, or with `None`, every code reads
   as 0.
3. In the paint, for each cell take `colouring.code_at(row_index, column)` and `output_ink(code, &cell.style)`. `Keep`
   is the cell's own ink (the program set a foreground colour, or the cell is inverse, or there is no code),
   `Ansi(1..=6)` is the palette's red to cyan, `Dim` is the ink mixed toward the background by `DIM_MIX`. A code with
   `UNDERLINE` set underlines the cell.

Problems:

1. Make one `ProblemReader` per terminal with `ProblemReader::shipped()` (or `new` with the shipped matchers and a
   plugin's added), call `set_columns(terminal.cols())` on every resize, and optionally
   `set_exists(Some(Box::new(|path| ...)))` so a path that Windows' console broke at the edge is put back together.
2. Feed it the raw bytes the pty gives, before they go to the screen: `for problem in reader.feed(bytes)`. The problems
   come back in the order they were completed. It keeps a half line until the line ends.
3. For files and links on a line of text: `problems::links::find(line, folder, exists)` and `links::at(line, column, ...)`,
   with the folder from the terminal's working directory. `from` and `to` are character columns.

## What was ported, and the differences

Ported with the C# semantics, tested against the C# expectations: all 12 shipped output rules, their order (later rules
go over earlier ones), the plugin colour names, replacing a rule of the same name, the version that goes up when the
rules change, not colouring the alternate screen, leaving a program's own colours alone, the 11 shipped problem matchers
with their two-line forms (Rust, Python, .NET exception), D's column from the caret line under the code, the prompt
marks (OSC 133) taking out what was typed at a prompt, lines drawn over each other (a carriage return, or the cursor put
at the start of a row), a line that reached the edge held back and joined to the next one that writes its last letter
again, and the path put back together from the line before.

Differences, on purpose:

- **No regex crate.** `output_rules/pattern.rs` reads the part of .NET regex syntax these patterns use (classes, groups,
  named groups, alternation, greedy and lazy quantifiers, anchors, `\b`, lookahead and lookbehind, `\xHH` and `\uHHHH`).
  `\G`, backreferences, possessive and atomic groups and inline options are not supported and are an error. A pattern
  runs on a step budget, so one that backtracks without end finds nothing instead of stopping a frame (the C# rules
  have a 20 millisecond timeout and no budget for matchers).
- **Characters, not UTF-16 units.** Every position is a `char` index, which is a cell for a row without wide letters.
  A letter outside the basic plane counts as one where C# counts two. Wide letters leave their second cell as `W`, as the
  C# view does.
- **`feed` returns the problems** and has no callback; the reader keeps no screen state of its own.
- **Two-line matcher state** is kept per matcher index, where C# keeps it per matcher object.
- **A file link needs `exists`.** On a build for the browser there is no file system, and the default `exists` finds
  nothing, so the host passes its own.

## Not done here

- Painting, the registration in `lib.rs`, a `TerminalView` that owns the highlighter, plugin loading that calls
  `OutputHighlighter::add`, and the problem list a consumer shows. These are the terminal owner's.
- The C# `TerminalFiles` hosting around the problems is Hex and Dusk specific and stays out of scope in the crosswalk.

## Evidence

The tests are listed in the order of their C# classes in `tests/output_rules.rs` and `tests/problem_matchers.rs`. The
results of the last native run and the browser compile check are in the hand-over message; the crosswalk is not
regenerated by this change and will show these two features as `missing-portable` until its judgments are updated and
the script is rerun, once the modules are registered and the probes hit.
