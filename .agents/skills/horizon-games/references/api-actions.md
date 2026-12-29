# Actions, keys and hooks

## Actions

Query built-in input actions with `input.axis`, `input.held`, and `input.pressed`. Override defaults or add custom actions in `project.hor`:

```hor fragment
project {
    // …
    actions: {
        open_map: [M, Pad.Y],
        zoom: { minus: [Q], plus: [E] },
    },
}
```

| Action | Keys |
| --- | --- |
| `move_x`, `steer` | `{ minus: [A, Left, Pad.LeftStickLeft, Pad.DPadLeft], plus: [D, Right, Pad.LeftStickRight, Pad.DPadRight] }` |
| `move_y` | `{ minus: [S, Down, Pad.LeftStickDown, Pad.DPadDown], plus: [W, Up, Pad.LeftStickUp, Pad.DPadUp] }` |
| `look_x`, `look_y` | Mouse delta and right stick, in 3D |
| `pointer_x`, `pointer_y` | Pointer coordinates (`input.pointer()` returns both) |
| `jump` | `[Space, W, Up, Z, K, Pad.A]`, in 3D `[Space, Pad.A]` |
| `sprint` | `[ShiftLeft, ShiftRight, Pad.LeftStick]`, in 3D |
| `run` | `[ShiftLeft, ShiftRight, X, J, Pad.B]` |
| `crouch` | `[ControlLeft, C, Pad.B]`, in 3D |
| `dash` | `[Space, ShiftLeft, ShiftRight, Pad.B]` |
| `fire`, `shoot` | `[J, Z, ControlLeft, Mouse.Left, Pad.X, Pad.RightTrigger]` |
| `attack` | `[J, Z, K, X, Mouse.Left, Pad.X]` |
| `interact` | `[E, Enter, F, Mouse.Right, Pad.Y]` |
| `throttle`, `accelerate` | `[W, Up, Pad.RightTrigger]` |
| `brake` | `[S, Down, Pad.LeftTrigger]` |
| `turbo` | `[Space, ShiftLeft, ShiftRight, Z, X, Pad.A]` |
| `toggle_view` | `[V, Pad.RightStick]`, in 3D |
| `sunset_toggle` | `[Tab, T]` |
| `render_toggle` | `[P]` |
| `quit` | `[Escape, Pad.Back]` |

- Any binding in an action's list activates it. Redefining an action in `project.hor` replaces all default bindings for that action.
- Keyboard keys use US layout positions: `A`–`Z`, `Number0`–`Number9`, `F1`–`F25`, `Space`, `Enter`, `Tab`, `Escape`, `Left`, `Right`, `Up`, `Down`, `ShiftLeft`, `ControlLeft`, `AltLeft`, etc.
- Mouse buttons: `Mouse.Left`, `Mouse.Right`, `Mouse.Middle`, `Mouse.Button4`, `Mouse.Button5`.
- Gamepad controls use Xbox naming (`Pad.A`, `Pad.B`, `Pad.X`, `Pad.Y`, `Pad.Start`, `Pad.Back`, `Pad.LeftBumper`, `Pad.DPadUp`, `Pad.LeftTrigger`, `Pad.LeftStickUp`, `Pad.LeftStick` for stick press). Analog sticks and triggers report magnitude via `input.axis` and become `input.held` past 50%.

## Lifecycle hooks

| Hook | When called |
| --- | --- |
| `on ready` | Once when the entity enters the active scene. |
| `on fixed_tick(dt)` | Every fixed simulation step (default 60 Hz, configurable via scene `tick_rate`). |
| `on tick(dt)` | Every step after physics and animation updates (for followers such as cameras). |
| `on enable`, `on disable` | When the entity or behaviour is enabled or disabled. |
| `on destroy` | Before the entity is destroyed or the scene unloads. |
| `on quit` | Before process exit (shared 1 s budget across all `on quit` hooks). |
| `on reload(old)` | After hot-reloading the script; `old` holds the previous state. |
| `on change field(old)` | After an assignment changes `field` (`!=`); also supported on classes. |
