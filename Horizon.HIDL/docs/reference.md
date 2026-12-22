# HIDL Language Reference

**HIDL** (`Horizon.HIDL`) is the embedded scripting and data language used across Horizon for UI layouts, skins, themes, localisation, game data (such as `Fighter2D` moves and behaviors), and editor configuration (such as `Hex` settings, keybindings, sessions, and extensions).

HIDL is AOT-safe and designed for two roles at once:

1. **Structured data with expressions** — config, skins, and game tables that evaluate to an object read by C#.
2. **Lightweight scripts** — UI handlers, layout builders, and gameplay hooks executed repeatedly at runtime.

For a shorter overview see [`README.md`](../README.md). For planned language work see `docs/plan.md`.

---

## 1. File Structure & Comments

A HIDL file is a sequence of statements. Semicolons are optional—use them consistently or omit them consistently within a file.

```js
// Single-line comment
/* Multi-line
   comment */

let speed = 3
let doubled = speed * 2
```

A file evaluates to its last expression, and every top-level declaration is exposed in `runtime.UserScope` for the host to inspect.

---

## 2. Value Types

HIDL has eight runtime value types, reported by `typeof(x)`:

| Type | Examples | `typeof(x)` |
|---|---|---|
| Number | `3`, `1.5`, `.5` | `"number"` |
| Text | `"hello"`, `` `hi {name}` `` | `"text"` |
| Boolean | `true`, `false` | `"boolean"` |
| Null | `null` | `"null"` |
| List | `[1, 2, 3]` | `"list"` |
| Object | `{ hp: 100, name: "Ryu" }` | `"object"` |
| Vector | `vec(1, 2)` up to `vec(1, 2, 3, 4)` | `"vector"` |
| Function | `func(x) { return x * 2; }`, `x => x * 2` | `"function"` |

- **Numbers:** 32-bit floats (`7 / 2` is `3.5`). Only ASCII digits `0`–`9` with at most one decimal point are accepted (no hex literals or scientific notation).
- **Truthiness:** Everything is truthy except `null`, `false`, `0`, `""`, and `[]`.
- **Equality (`==` / `!=`):** Value equality for numbers, texts, booleans, and vectors; reference equality for lists, objects, and functions.

---

## 3. Variables, Scoping & Destructuring

- `let` declares a mutable variable (defaults to `null` if omitted).
- `const` declares a read-only binding.
- `=` reassigns an existing `let` binding. Compound assignments (`+=`, `-=`, `*=`, `/=`, `%=`) are supported.
- `delete` removes a variable, object key, or list element.

```js
let health = 100
const MAX_HEALTH = 100
health -= 10
let uninitialized      // null
delete uninitialized
```

### Destructuring

`let` and `const` support object, list, and vector destructuring (names only—no aliasing or inline defaults). Missing keys or out-of-range indices bind to `null`:

```js
let move = { damage: 8, startup: 4, recovery: 12 }
let { damage, startup } = move                 // damage = 8, startup = 4
let [x, y] = vec(10, 20)                       // x = 10, y = 20
let [first, second, third] = ["jab", "kick"]   // third = null
```

### Reserved Keywords & Scoping

Reserved words cannot be variable names: `let`, `const`, `func`, `if`, `else`, `while`, `do`, `for`, `in`, `return`, `break`, `continue`, `delete`, `vec`, `true`, `false`, `null`. Any keyword *is* valid as an object property key (`{ for: 1 }`, `move.in`).

Name lookup walks lexical scopes outward to the global standard library. Each `func` body and each loop iteration gets its own block scope.

---

## 4. Operators

Listed from lowest precedence to highest:

| Category | Operators | Notes |
|---|---|---|
| Assignment | `=` `+=` `-=` `*=` `/=` `%=` | Right-associative |
| Conditional | `a ? b : c` | Right-associative |
| Nullish coalescing | `a ?? b` | Returns `a` unless `a` is `null` (short-circuits `b`); looser than `\|\|` |
| Logical OR | `\|\|` (or `\|`) | Short-circuiting |
| Logical AND | `&&` (or `&`) | Short-circuiting |
| Equality | `==` `!=` | Value equality for primitives/vectors, reference for containers |
| Comparison & Membership | `<` `>` `<=` `>=` `in` | `in` tests key in object, item in list (`==`), or substring in text |
| Additive | `+` `-` | `+` concatenates when either operand is text |
| Multiplicative | `*` `/` `%` | Supports component-wise vector math & scalar broadcast |
| Unary | `!` `-` `+` | |
| Member, Index & Call | `a.b` `a?.b` `a[b]` `a?.[b]` `a(b)` `a?.(b)` | Chainable in any order |

### `in` Operator

`in` has the same precedence as `<`. Wrap with parentheses when negating:

```js
let jab = { damage: 5 }
let hurts = "damage" in jab                    // true
let blank = " " in [" ", "\t", "\n"]           // true
let missing = !("startup" in jab)              // true
let shouts = "!" in "KO!"                      // true
```

Nothing is ever `in null` (returns `false`).

### Optional Chaining (`?.`, `?.[ ]`, `?.( )`)

```js
let state = { drag: null, on_drop: null }
let start = state.drag?.[0]                    // null
state.on_drop?.(start)                         // no-op when null
```

---

## 5. Strings & Templates

Double-quoted strings support `\"`, `\\`, `\n`, `\t`, `\r`, `\0`, and 4-digit hex Unicode escapes (`\u001b`).

Backtick template strings interpolate `{expr}` inline (escape a literal brace with `\{`):

```js
let name = "Ryu"
let health = 100
let line = `{name} has {health - 30} left`     // "Ryu has 70 left"
let literal = `a literal \{ brace`
```

### String Properties & Methods

| Member | Behavior |
|---|---|
| `length`, `count` | Character count |
| `upper()`, `lower()`, `trim()`, `trim_start()`, `trim_end()` | Case and whitespace transforms |
| `contains(x)`, `starts_with(x)`, `ends_with(x)` | Substring checks (`boolean`) |
| `index_of(x)`, `last_index_of(x)` | First/last index, or `-1` |
| `count_of(x)` | Non-overlapping occurrence count |
| `replace(a, b)` | Replaces all occurrences of `a` with `b` |
| `split(sep)` | Splits (default `","`), trims pieces, drops empty entries |
| `lines()`, `chars()` | Splits into lines (preserving empty lines) or single-char strings |
| `substring(from, to)` | Slice (`to` defaults to end) |
| `pad_left(n, c)`, `pad_right(n, c)` | Pads to length `n` with `c` (default `" "`) |
| `repeat(n)` | Repeats the string `n` times |
| `is_digit()`, `is_letter()`, `is_upper()`, `is_lower()`, `is_space()`, `is_word()` | True if non-empty and all characters match (`is_word`: letters, digits, `_`) |

```js
let digits = "jab2".chars().filter(c => c.is_digit()).join("")   // "2"
```

---

## 6. Lists

Lists support trailing commas, spread syntax (`...`), negative indexing from the end, and element deletion via `delete list[i]`. Out-of-bounds indexing throws an error rather than returning `null`.

```js
let moves = ["jab", "kick", "throw",]
let more = [...moves, "taunt"]
let last = moves[-1]                           // "throw"
delete moves[1]                                // ["jab", "throw"]
```

### List Properties & Methods

| Member | Behavior |
|---|---|
| `count`, `length`, `first`, `last` | Size and boundary elements |
| `push(x)`, `pop()`, `insert(i, x)`, `remove(x)`, `remove_at(i)`, `clear()` | In-place mutation |
| `contains(x)`, `index_of(x)`, `last_index_of(x)` | Lookup by `==` |
| `join(sep)` | Joins items into a string (default `", "`) |
| `reverse()`, `sort()`, `sort(f)` | In-place ordering (`sort(f)` sorts by key selector `f`) |
| `copy()`, `slice(from, to)` | Returns a new list |
| `map(f)`, `filter(f)`, `any(f)`, `all(f)`, `each(f)` | Higher-order transforms and predicates |
| `find(f)`, `find_index(f)` | First match (`null` / `-1` if none) |
| `reduce(f, start)` | Left fold `f(acc, item)` (starts from first element if `start` omitted) |
| `sum()`, `sum(f)` | Sums numbers or selector results |
| `unique()` | Deduplicates preserving first-seen order |
| `flat()` | Flattens nested lists by one level |

---

## 7. Objects

Objects map string keys to values. Keys can be identifiers, quoted strings, or computed `[expr]` keys. Shorthand properties (`{ health }`), object spread (`{ ...base, damage: 12 }`), and `delete obj.key` / `delete obj[expr]` are supported.

```js
let stance = "crouch"
let jab = { damage: 5, startup: 3 }
let heavy = { ...jab, damage: 12, [stance]: "sweep" }

let copy = { ...heavy }
delete copy.startup
```

Reading a missing key returns `null`. Reading a property of `null` throws unless using `?.`:

```js
let cancel = move.phases?.raise?.cancel ?? 0
```

### Deep Merging (`merge`)

`merge(a, b, ...)` recursively merges objects without mutating any input; later keys win:

```js
let shared = { jab: { damage: 5, startup: 3 }, kick: { damage: 8 } }
let moves = merge(shared, { jab: { damage: 6 } })
// { jab: { damage: 6, startup: 3 }, kick: { damage: 8 } }
```

Use `keys(obj)`, `values(obj)`, `entries(obj)`, `has(obj, key)`, and `len(obj)` to inspect objects.

---

## 8. Vectors (`vec`)

`vec(...)` constructs a 2-, 3-, or 4-component float vector. A single argument splats to a vec2 (`vec(8)` == `vec(8, 8)`), and nested vectors flatten into components (`vec(pos, 1)` creates a vec3).

```js
let pos = vec(10, 20)
let color = vec(1, 0.5, 0.2, 1)
let x = pos.x                    // x, y, z, w or r, g, b, a
let moved = pos + vec(5, 0) * 2  // vec(20, 20)
pos.y = 0                        // value semantics
```

In Hex, `vec(...)` colors display an inline clickable color swatch.

---

## 9. Control Flow

HIDL supports `if` / `else if` / `else`, `while`, `do ... while`, `for (... in ...)`, `break`, `continue`, and `return` (top-level `return` exits the file). Single-statement bodies do not require braces.

```js
if (health <= 0) return "KO"
else if (health < 30) return "danger"

for (move in moves) print(move)               // list items
for (key in ryu) print(key)                   // object keys
for (c in "abc") print(c)                     // characters
for (n in range(5)) { /* 0..4 */ }

// Two-variable form: (key, value) for objects, (index, item) for lists/strings
for (key, value in ryu) print(key, value)
for (i, move in moves) print(i, move)
```

`if` and loop blocks also evaluate as expressions returning their last value:

```js
let label = if (health > 50) { "healthy" } else { "hurt" }
```

---

## 10. Functions & Arrows

Functions are first-class closures declared with `func` or arrow syntax (`=>`). Both produce the exact same runtime value.

```js
func add(a, b) {
    return a + b
}

let triple = x => x * 3
let sum = (a, b) => a + b
let seven = () => 7
let wrap = x => ({ x })          // wrap object literals in () after =>
let adder = n => x => x + n
```

### Default Parameters & Arity

Parameters can specify default expressions evaluated at call time (left-to-right) when an argument is omitted or `null`. Missing arguments without defaults become `null`; extra arguments are ignored.

```js
func box(at, size = vec(16), color = "white") {
    return { at, size, color }
}
let wide = (w, h = w * 2) => vec(w, h)
```

- Redeclaring a `func` with the same name replaces it.
- There is no implicit `this` binding; pass state explicitly.

---

## 11. Includes & Preprocessor Directives

### `include(path)`

`include("other.hor")` executes a file relative to the current file and returns an object of its top-level declarations. Included files are cached per content text, and circular includes are detected and rejected.

```js
let shared = include("shared_moves.hor")
let moves = merge(shared.moves, { jab: { damage: 6 } })
```

### Preprocessor (`#define`, `#if`, `#ifdef`, `#ifndef`)

Lines starting with `#` are evaluated before parsing. Excluded lines are replaced with blank lines so error line numbers remain exact.

```c
#define layout
#define version 3
#undef version
#if layout
#elif !debug
#else
#endif
```

- The first `#define` identifies the file's role for tooling (e.g., `#define layout` opens Hex's layout designer).
- Scripts can query definitions at runtime with `defined("debug")` and `definition("version")` (returns `null` if undefined).

---

## 12. Documentation Comments (`@doc`)

Prefix a comment with `@doc` (or `@comment`) directly above or at the end of a declaration/property (consecutive `@doc` lines merge; a blank line breaks the attachment):

```js
// @doc Startup frames before the jab becomes active
let jab_startup = 3

let jab = {
    damage: 5,   // @doc Base damage on a clean hit
}
```

Hex and the HIDL language server (`Hex --lsp`) surface `@doc` comments in hover tooltips, completions, and outlines.

---

## 13. Standard Library

### Global Functions

| Function | Behavior |
|---|---|
| `print(...)` | Writes space-separated arguments to `runtime.Output` and returns the formatted string |
| `text(...)` | Converts a value to text or concatenates multiple arguments |
| `number(x, fallback?)` | Parses text/boolean to number, returning `null` or `fallback` on failure |
| `format(num, digits?)` | Formats a number with fixed decimal places (default `2`) |
| `format(template, ...)` | Substitutes `{0}`, `{1}`, ... or `{name}` when passed a single object |
| `typeof(x)`, `len(x)` | Runtime type name and length of text/list/object |
| `keys(o)`, `values(o)`, `entries(o)` | Object keys, values, or `[key, value]` pairs |
| `has(o, k)` | Same as `k in o` |
| `range(n)` / `range(a, b, step?)` | Generates a numeric list (`0..n-1` or `a..b-1`) |
| `merge(a, b, ...)` | Non-mutating deep object merge |
| `include(path)` | Loads and evaluates another `.hor` file |
| `defined(n)`, `definition(n)` | Queries preprocessor / host definitions |
| `error(message)` | Aborts execution with a custom error |
| `to_text(x)` | Serializes a value back to valid HIDL source |
| `version` | Language version string (`"0.1.0"`) |

### `math` Module

Functions operate component-wise on `vec` values wherever applicable:

| Member | Behavior |
|---|---|
| `math.pi`, `math.tau`, `math.e` | Mathematical constants |
| `abs`, `floor`, `ceil`, `sqrt`, `sign`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`, `log` | Unary math functions (number or vector) |
| `math.atan2(y, x)`, `math.pow(a, b)` | Two-argument math functions |
| `math.round(x, digits?)` | Rounds half away from zero |
| `math.min(...)`, `math.max(...)`, `math.clamp(x, lo, hi)`, `math.lerp(a, b, t)` | Bounds and interpolation |
| `math.to_radians(x)`, `math.to_degrees(x)` | Angle conversion |
| `math.length(v)`, `math.distance(a, b)`, `math.normalize(v)`, `math.dot(a, b)` | Vector math |
| `math.random()`, `math.random(n)`, `math.random(a, b)` | Random float (`0..1`, `0..n`, `a..b`; integer when both bounds are integers) |
| `math.chance(p)`, `math.pick(list)` / `math.pick(a, b, ...)` | Probability check and random element choice |

---

## 14. Error Reporting & Runtime Safety

- **Accurate locations:** Parse and runtime errors report exact file, line, and column across nested `include` calls without redundant wrapping.
- **Did-you-mean diagnostics:** Calling or indexing an undeclared identifier, or calling a misspelled list/string method, suggests the closest declared symbol.
- **Execution guards (safe for live-as-you-type evaluation):**
  - Maximum call stack depth: **256**
  - Maximum loop iterations: **1,000,000**
  - Cooperative cancellation via `Interpreter.Cancellation`

---

## 15. C# Host Interop (`Horizon.HIDL`)

```csharp
using Horizon.HIDL;
using Horizon.HIDL.Runtime;

var runtime = new HIDLRuntime();
runtime.Define("debug");                     // Visible to #if and defined()
runtime.Output = line => Console.WriteLine(line);

runtime.GlobalScope.Declare("fight", Natives.Object(
    ("frame", Natives.Property(() => new NumberValue(frame))),
    ("hit", Natives.Function("hit", args =>
    {
        Hit(args.Number(0));
        return Values.Null;
    }))), isConst: true);

IRuntimeValue result = runtime.RunFile("Assets/fighters/ryu.hor");
IRuntimeValue moves  = runtime.UserScope.Lookup("moves");
runtime.Invoke(handler, new NumberValue(3));
```

### Key Host APIs

- **Execution & Parsing:** `Run(text)` / `RunFile(path)` (throws on error), `Evaluate(text)` (REPL-friendly result/error tuple), `HIDLRuntime.Parse` / `ParseAll` (error-recovering AST parse for editors), `IncludeReader` (custom asset/pack include loader), `Sources` (`HIDLSourceMap` mapping runtime values back to source spans across includes and spreads).
- **Serialization:** `HIDLWriter.Write(value, trailingCommas: true)` and `HIDLDocument` (full file serialization preserving comments, `#define` headers, and trailing commas for clean single-line git diffs).
- **Opt-in .NET Reflection (`HIDLInterop.Declare`):** Exposes a `dotnet` object to load assemblies and instantiate types via reflection. Disabled by default for security and because NativeAOT builds cannot dynamically load assemblies.

---

## 16. Editor Tooling (Hex & VS Code)

**Hex** provides full IDE support for HIDL using the same lexer/parser as the runtime: syntax highlighting, multi-error diagnostics, `@doc` hovers and completions, Go to Definition (`F12`) and Peek Definition (`Alt+F12`) across includes, parameter inlay hints, inline `let` value previews on run, clickable `vec` color swatches, art previews, and the `#define layout` visual designer.

Other editors can connect via `Hex --lsp`, and VS Code syntax highlighting is in `editors/vscode`.

---

## 17. Roadmap Notes

- **Shapes (`docs/shapes.md`):** Planned schema declarations for data validation, defaults, hovers, and completions. Until Shapes ship, rely on `?.`, `??`, and `@doc` comments to guard against typos in data files.
- **VM / Runtime rewrite (`docs/plan.md`):** Slot/frame-based bytecode VM and line-by-line editor lexer are designed in `docs/plan.md` for when profiling warrants them.
