# Authoring Skins, Flat Themes & Surface Styles

UIX skins and themes are written in `.hor` (HIDL). Because HIDL supports variables, functions, and loops, you can avoid copy-pasting colors or repetitive per-state rules.

---

## Part 1: Authoring a 9-Slice Art Skin (`skin.hor` + `sprites.hor`)

Most game skins inherit from `dead_revolver/skin.hor` using `inherit:` so they automatically get all gamepad, keyboard, and mouse icon definitions and standard region fallbacks.

```js
// Assets/uix/my_rpg/skin.hor
let parchment = vec(0.96, 0.92, 0.82, 1.0);
let bark      = vec(0.24, 0.16, 0.09, 1.0);

let skin = {
    inherit: "../dead_revolver/skin.hor",
    title: "My RPG",
    sprites: "sprites.hor",
    theme: "day",

    font: { dir: "Assets/fonts/cascadia_mono/", file: "cascadia_mono.ttf", size: 55 },
    art_scale: 3,                 // 3x nearest-neighbor for pixel art (use 0.5 + smooth: true for HD art)
    smooth: false,
    text_scale: 0.4,
    text_color: bark,
    control_text_color: bark,
    panel_color: parchment,
    control_color: vec(0.75, 0.55, 0.32, 1.0),
    field_color: parchment,
    border_color: vec(0.42, 0.28, 0.14, 1.0),
    accent_color: vec(0.80, 0.32, 0.24, 1.0),

    button_padding: vec(18, 12),
    progress_inset: vec(6, 6, 6, 9),
    progress_fill_over_frame: true,
    toggle_size: 28,
    spacing: 12,

    // Map component roles to sprite names (with optional tint or text_color overrides)
    regions: {
        progress_frame: "bar_frame",
        progress_fill: "bar_fill",
        toggle_on: "check_on",
        toggle_off: "check_off",
        slider_handle: "slider_knob",
        textbox: "field_frame",
        textbox_focused: "field_frame_focus",
        selection: { sprite: "selector", tint: vec(0.80, 0.32, 0.24, 1.0) }
    },

    // Optional theme variants sharing the same sprites
    themes: {
        day:   { panel_color: parchment },
        night: { panel_color: vec(0.12, 0.14, 0.22, 0.94), text_color: vec(0.92, 0.94, 0.98, 1.0) }
    }
};
```

### Programmable Regions with HIDL Functions

Because skins are evaluated by HIDL, you can generate repetitive state overrides cleanly (as `kenney/skin.hor` and `scifi/skin.hor` do when light button themes need dark text):

```js
let slate = vec(0.2, 0.22, 0.3, 1.0);

func dark_button_text() {
    let regions = {};
    for (name in ["button", "button_pill", "tab_left", "tab_right"]) {
        for (state in ["", "_hover", "_pressed"])
            regions[name + state] = { sprite: name + state, text_color: slate };
    }
    return regions;
}
```

### Pixel Art vs High-DPI Filtered Art

- **Pixel art (`dead_revolver`, `adventure`, `ink`):** Set `art_scale: 2` or `3` and leave `smooth: false` (nearest-neighbor).
- **High-resolution art (`scifi`):** Author sprites at 2× resolution, set `art_scale: 0.5`, and set `smooth: true` (bilinear filtering) so curves stay crisp on high-DPI displays.

---

## Part 2: Authoring a Procedural `flat` Theme in 10 Lines

Place a `.hor` file in `Assets/uix/flat/themes/<name>.hor`. Supply just 4 core colors (`background`, `surface`, `text_color`, `accent_color`), and `UIPalette.Derive` computes `Control`, `Field`, `Border`, `Hover`, `Highlight`, `Selection`, and WCAG-contrast-checked `DimText` automatically:

```js
// Assets/uix/flat/themes/ocean.hor
let theme = {
    title: "Ocean",
    background: vec(0.06, 0.09, 0.14, 1.0),
    surface: vec(0.10, 0.14, 0.21, 1.0),
    text_color: vec(0.90, 0.94, 0.98, 1.0),
    accent_color: "system",      // Follows OS accent color via UISkin.SetSystemAccent
    corner_radius: 6,
    popup_radius: 10,
    row_height: 28
};
```

Override any individual semantic token (`control_color`, `control_text_color`, `dim_text_color`, `border_color`, `track_color`, `hover_color`, `selection_color`, `highlight_color`, `link_color`, `error_color`, `warning_color`, `success_color`, `bar_text_color`, `disabled_tint`) whenever you want exact control.

---

## Part 3: Glossy Gradients & Split Ramps (`surface_styles`)

Flat themes can include a `surface_styles` block (`UISurfaceStyles`). For each configured `(role, state)` pair, UIX bakes a 1×128 vertical color ramp into the skin atlas and renders it with crisp shader corners and optional inner/outer borders—no PNGs needed.

- **Up to 32 roles** (`button`, `caption_button`, `caption_close`, `selection`, `menu`, `menu_gutter`, `command_strip`, `status`, `textbox`, `scroll_track`, `scroll_thumb`, `tab`, `tooltip`, `progress_frame`, `progress_fill`, `progress_sheen`, `frame_basic`, etc.).
- **8 `UISurfaceState` keys:** `normal`, `hover`, `pressed`, `default`, `disabled`, `selected`, `selected_unfocused`, `inactive`.
- **Two ramp modes:**
  - **Linear gradient:** specify `top` and `bottom` (plus optional `border`, `inner`, `radius`).
  - **4-stop glossy split ramp (Aero/Aqua style):** specify `top`, `upper` (just above midpoint), `lower` (just below midpoint), and `bottom`.

```js
surface_styles: {
    // Classic 4-stop glossy split-ramp button (from aero.hor)
    button: {
        normal: {
            radius: 3,
            top:    vec(0.996, 0.996, 0.996, 1.0),
            upper:  vec(0.941, 0.949, 0.953, 1.0),
            lower:  vec(0.875, 0.890, 0.902, 1.0),
            bottom: vec(0.941, 0.949, 0.957, 1.0),
            border: vec(0.439, 0.475, 0.510, 1.0),
            inner:  vec(1.0,   1.0,   1.0,   1.0)
        },
        hover: {
            radius: 3,
            top:    vec(0.984, 0.996, 1.0,   1.0),
            upper:  vec(0.890, 0.961, 0.988, 1.0),
            lower:  vec(0.800, 0.914, 0.973, 1.0),
            bottom: vec(0.914, 0.973, 0.992, 1.0),
            border: vec(0.243, 0.565, 0.737, 1.0),
            inner:  vec(0.980, 0.996, 1.0,   1.0)
        }
    },
    // Simple 2-stop vertical gradient for a status strip
    status: {
        normal: { top: vec(0.97, 0.98, 0.99, 1.0), bottom: vec(0.90, 0.92, 0.95, 1.0) }
    }
}
```

---

## Part 4: Unified `syntax` & `terminal` Blocks

Include `syntax` and `terminal` blocks inside your `flat` theme so `CodeEditor`, `CodeView`, and `TerminalView` restyle automatically alongside buttons and panels:

```js
syntax: {
    name: vec(0.88, 0.93, 0.94, 1.0),
    keyword: vec(0.55, 0.75, 1.0, 1.0),
    type: vec(0.40, 0.85, 0.75, 1.0),
    call: vec(1.0, 0.62, 0.40, 1.0),
    text: vec(0.65, 0.88, 0.60, 1.0),
    number: vec(1.0, 0.60, 0.55, 1.0),
    comment: vec(0.48, 0.60, 0.66, 1.0),
    line_number: vec(0.44, 0.55, 0.62, 1.0)
},
terminal: {
    black: vec(0.10, 0.15, 0.22, 1.0),
    red: vec(0.85, 0.35, 0.38, 1.0),
    green: vec(0.45, 0.82, 0.55, 1.0),
    yellow: vec(0.95, 0.78, 0.40, 1.0),
    blue: vec(0.38, 0.68, 0.98, 1.0),
    magenta: vec(0.78, 0.55, 0.92, 1.0),
    cyan: vec(0.35, 0.82, 0.86, 1.0),
    white: vec(0.88, 0.91, 0.95, 1.0)
    // Optional bright_black .. bright_white
}
```
