# Icons, Controller Prompts, SDF Fonts & Rich Text

UIX's skin system unifies vector icons (Codicons/Devicons), animated sprite icons, automatic controller prompt swapping, SDF typography, and rich Markdown text inside `Label` and control headers.

---

## 1. Vector Symbols (`UISymbols`: Codicons & Devicons)

Every skin—including `flat`—has access to built-in SDF vector symbols from Codicons (`Assets/fonts/codicons/`) and lazily loaded Devicons (`Assets/fonts/devicon/`):

- **Inline in text:** Use `$(name)` in any `Label`, `StatusBar` item, or `TreeView` row:
  ```csharp
  statusBar.Add("$(git-branch) development");
  ```
- **On controls:** Set `Button.Icon = "save"`, `MenuItem.Icon = "folder-opened"`, `Badge.Icon = "check"`, `TitleBar.Icon = "notebook"`, or place a standalone `Symbol` control (`compositor.symbol({ icon: "gear" })`).

---

## 2. Skin Sprite Icons & Animated Inline Glyphs

Art skins define named sprite icons under `icons:` in `skin.hor` and reference them inline with `[icon:name]`:

```js
icons: {
    heart: "heart",
    // Normalize icons of different pixel heights to one line-height scale
    up:    { sprite: "arrow_up",   height: 8 },
    down:  { sprite: "arrow_down", height: 8 },
    mouse_left: { sprite: "mouse_left", height: 28 },
    pad_a: "xbox_a",
    pad_b: "xbox_b"
}
```

- Any sprite whose definition in `sprites.hor` has multiple `Frames` and `FrameTime` **animates directly inside the line of text** (e.g., blinking button prompts).
- Keyboard keys are available automatically by sprite name (`[icon:key_w]`, `[icon:key_space]`).

---

## 3. Automatic Cross-Controller Prompt Swapping (`icon_sets`)

Write your game's hint text once using canonical Xbox-style names (`[icon:pad_a]`, `[icon:pad_x]`, `[icon:pad_lb]`), and define alternate mappings under `icon_sets:` in `skin.hor`:

```js
icon_sets: {
    playstation: {
        pad_a: "ps_cross",
        pad_b: "ps_circle",
        pad_x: "ps_square",
        pad_y: "ps_triangle",
        pad_lb: "ps_l1",
        pad_rb: "ps_r1"
    },
    keyboard: {
        pad_a: "key_enter",
        pad_b: "key_esc"
    }
}
```

Prefix a `Label`'s text with `[icons:playstation]` or `[icons:keyboard]` at runtime, and UIX swaps every `[icon:pad_*]` glyph automatically:

```csharp
string prefix = activeDevice switch
{
    InputDeviceKind.PlayStation => "[icons:playstation]",
    InputDeviceKind.Keyboard    => "[icons:keyboard]",
    _                           => ""
};

hintLabel.Text = $"{prefix}[icon:pad_a] Confirm   [icon:pad_b] Back";
```

---

## 4. SDF Fonts & Semantic Text Roles (`UIFont`)

UIX renders TrueType/OpenType fonts (`.ttf`, `.otf`, `.ttc`) through `DistanceFieldFont` (SDF cached as `.hfont` next to the shader cache) with optional dual-source subpixel anti-aliasing, kerning, bold, and italic—as well as classic bitmap `.fnt` pixel fonts (`klaxon_mono.fnt`).

In `skin.hor`, configure the base font and semantic `text_sizes` (`UITextRole`: `Caption`, `Body`, `Heading`, `Title`):

```js
font: { dir: "Assets/fonts/inter/", file: "inter.ttf", size: 96 },
text_scale: 0.15,
text_sizes: { caption: 0.13, heading: 0.19, title: 0.24 }
```

Because `Inter` is baked at 96 pixels per em, it stays razor-sharp across 100%–300% HiDPI scaling and user zoom levels without regenerating textures per font size.

---

## 5. Rich Text, Markdown & Magazine Wrapping (`Label`)

`Label` supports inline formatting tags, Markdown, clickable links, and silhouette wrapping:

| Feature | Syntax / Property |
|---|---|
| Bold / Italic | `[b]bold[/b]`, `[i]italic[/i]` |
| Color & Size | `[color=#ffaa00]warning[/color]`, `[size=1.25]big[/size]` |
| Inline Icons & Symbols | `[icon:pad_a]`, `[icons:playstation]`, `$(info)` |
| Markdown | Enable Markdown rendering on `Label` (`UIRichText`) for headings, code spans, lists, and clickable links |
| Silhouette Wrapping | Assign `Label.WrapAround = UIWrapShape.FromPixels(...)` to flow bio/story text cleanly around an animated character portrait (used in `Fighter2D`) |

![check-ui-text demonstrating rich tags, Markdown, and inline icons](../guide/images/check-ui-text.png)

## Related Examples

- `dotnet run -- ui-skin` (`UISkinExample.cs`) — Live `[icons:playstation]` / `[icons:keyboard]` switching and animated icons
- `dotnet run -- check-ui-text` (`UITextCheck.cs`) — Rich tags, Markdown wrapping, and link click hit-testing
