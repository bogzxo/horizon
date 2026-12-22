# Localization in the retained UI

## Using a catalog

With Horizon's assets feature, the engine installs an empty `Localization` in its shared resources. A scene can replace the language with a successful load from a content source. For example, given a `source` implementing `ContentSource` and the files `languages/en-gb.hor` and `languages/fr-fr.hor`, the following loads English and then French.

```rust
use horizon::content::localization::Localization;

let language = engine.resources.get_mut::<Localization>().unwrap();
language.load(&source, "languages", "en-gb")?;
// Later, when the player chooses French
engine.resources.get_mut::<Localization>().unwrap()
    .load(&source, "languages", "fr-fr")?;
```

Use `Label::new("@main_menu.quit")` in code or `let quit = compositor.label({ text: "@main_menu.quit" });` in a layout. The engine supplies the current language during scene initialization and ticks. The updates through `SceneContext::update_ui` and `update_compositor` read the latest snapshot. Drawing gets a fresh scope after loading and updates so a scene still visible under another scene can switch language even when its own update is suspended. A detached UI window follows the game catalog on the host event loop. Independent secondary scenes retain their own resources.

Standalone users can pass `Some(language.snapshot())` to `Ui::set_locale` or `UiCompositor::set_locale` after each successful load. Pass `None` to inherit. The same types accept `set_strings(Some(own.snapshot()))` for a dictionary searched before the game language. A nested UI inherits its enclosing language and strings unless it explicitly supplies its own. The standalone snapshot APIs are also available from `horizon_ui::localization` when the root assets feature is off.

## Lookup and invalidation

- C# `Horizon/Content/Localisation.cs` and `Horizon.UI/UICompositor.cs` define lookup. A leading `@` marks a nonempty key. A lone `@` stays literal, `@@name` displays `@name`, and a missing `@name` stays visible. Lookup is one pass. Use `language.format("main_menu.welcome", &[("name", &"Ryu"), ("count", &3)])` explicitly for named substitutions.
- A custom widget can call `crate::localization::with_text(&self.caption, |shown| ...)` inside horizon-ui or borrow from `let locale = horizon::ui::localization::current();` with `locale.resolve_text(&self.caption)`. Resolve consistently for measurement, drawing and interaction. Keep the original key. A text field's value, editor document or terminal stream is user data and stays literal.
- The active scope uses thread-local storage restored on scope exit, including unwinding. Widget callbacks never hold a borrow of that storage. Snapshots share immutable catalogs. Identity and generation determine whether to clear cached measurements and invalidate the painted generation. Retained module checks run after the locale is synchronized. This also invalidates a fixed-size caption whose glyphs change but whose bounds do not.
- A failed load leaves the prior catalog intact. Content listeners can subscribe using `Localization::on_changed`. A snapshot does not subscribe to subsequent mutations. A standalone application owns its wake and update schedule.

## Docked and native captions

A dock pane keeps the authored title in `DockPaneView`. The dock paints it with the current UI dictionary. `PopoutRunner::pump` resolves that same source when it creates the window and on subsequent pumps. A change queues a native title update only when the displayed text differs. A raw secondary window request or direct title command still takes literal text.

A scene that uses game strings can pump normally during update. When a standalone UI has its own language or UI-specific dictionary, scope the pump to that UI immediately after updating it.

```rust
ctx.update_ui(&mut ui, dt);
let dock = ui.get::<DockHost>(dock_id).unwrap();
let notices = ui.with_locale(|| runner.pump(dock, Some(&queue)));
```

The secondary UI receives the game catalog from the host. Overrides explicitly set on the pane travel with it. An override on the enclosing dock UI alone does not become a pane override when the pane leaves that tree.

## Wrapped content

Fixed axes include style padding and widget chrome. Children and wrapped labels measure within constrained outer dimensions less both insets. Auto axes count both insets before applying the minimum or maximum. During arrangement the child offer also excludes padding. For overlay groups only, a centered child with an absent or centered pivot adds twice the absolute offset to its desired extent, following `Group.cs`. Panels ignore the offset for sizing.

## Evidence and boundaries

The public tests in `tests/ui_localization.rs` load the English and French HIDL dictionaries authored by `Horizon.Tests/Core/LocalisationTests.cs` from a memory content source. They exercise production loading, scene updates, text shaping and canvas recording. The screenshot-free assertions count glyph quads and inspect arranged widths. They do not compare GPU rasterization, run a browser or open OS windows. The transfer case moves a real `Ui` between two engines via `UiScene::take_ui`. The separate Windows run below covers a live popout.

### Windows popout, 2026-12-20

With the default features including assets, `tests/host_lifecycle.rs` embeds a retained compositor in the live editor pane. It switches catalogs after the secondary has reused a cached layer. The game changes language without reauthoring the label, pinned help, or dock title. A second popout after a pointer tear-off reverses the switch. Each popout must report native focus and retain editor keyboard focus. Closing must restore the selected pane, keyboard target, updated document, translated caption and layout.

For reproduction, follow the fresh directory and scoped executable steps in [native-host.md](native-host.md) with Vulkan. In a shared desktop session hold the named Windows mutex `Local\HorizonPhase1LiveDesktop` for the executable only. The test drives its own scene input. To independently check the caption, observe only visible windows belonging to the executable's main thread. Verify the same foreground secondary handle changes title during each cycle. The Rust assertions inspect the UI state. They do not read Win32 title text or compare rendered pixels against a reference.

The scoped Windows Vulkan run on the RTX 3060 at scale 1 passed. The retained layer recorded zero repaints immediately before each switch and one on the translated frame. The English and French label widths were 38.49 and 103.95 logical pixels. Pinned tooltip widths were 73.85 and 154.89. An external read-only observer saw the first focused window change from `Editor` to `Editeur de texte` and the second from `Editeur de texte` to `Editor`. Focus returned to the primary after both closes. The run also decoded the nonuniform 640 ? 420 primary capture after restore. Evidence under the log root below includes `lang-build.log`, `lang/report.txt`, `lang/windows.log` and `lang/restored.png`. These observations cover Vulkan on Windows at one scale. They do not establish language switching on other backends or monitors.

Tooltip source accessors keep authored strings. The compositor resolves the shown text before wrapping and positioning each time it paints, including pinned keyboard help and a lifted touch hold. The tooltip display query also returns the resolved text. Resolution does not rewrite script properties. Widget-specific behavior is tested separately by the owners of the individual control families.

Checks use the shared C drive Cargo target. Logs are under `%LOCALAPPDATA%\HorizonNativePhase1\host-lifecycle`. The native minimal check initially hit a temporary settings helper name conflict, fixed in the settings module by its owner.

| Command | Result | Log |
| --- | --- | --- |
| `cargo test -p horizon --test ui_localization` | 10 passed including constrained wrapping, Group versus Panel, and nested WindowPanel title action hover with single and escaped keys | `wrap5.log` |
| `cargo test -p horizon --test ui_localization` | 7 passed including the escaped nested scripted label and tooltip cases | `locale-escape.log` |
| `cargo check -p horizon --test ui_localization --target wasm32-unknown-unknown` | Passed with warnings | `locale-escape-wasm.log` |
| `cargo check -p horizon --lib --no-default-features` | Passed with warnings | `locale-min-retry.log` |
| `cargo check -p horizon --lib --no-default-features --target wasm32-unknown-unknown` | Passed with warnings before the final standalone hover accessor change | `locale-wasm-min.log` |
