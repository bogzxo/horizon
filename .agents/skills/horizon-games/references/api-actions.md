# Actions, keys and hooks

## Actions

Scripts ask for them with `input.axis`, `input.held` and `input.pressed`. The
engine has keys and buttons of a gamepad for these. A `project.hor` can give them
others and can have more of its own, in the same form:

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
| `look_x`, `look_y` | The mouse and the right stick, in 3D |
| `pointer_x`, `pointer_y` | Where the pointer is. `input.pointer()` has both |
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

- Any key of a list is enough, and what the project writes takes the place of all
  the keys the engine has for that action.
- Keys are named by where they are on an American keyboard: `A` to `Z`, `Number0`
  to `Number9`, `F1` to `F25`, `Space`, `Enter`, `Tab`, `Escape`, `Left`, `Right`,
  `Up`, `Down`, `ShiftLeft`, `ControlLeft`, `AltLeft` and so on.
- `Mouse.Left`, `Mouse.Right`, `Mouse.Middle`, `Mouse.Button4` and
  `Mouse.Button5` are the buttons of a mouse.
- `Pad.A`, `Pad.B`, `Pad.X`, `Pad.Y`, `Pad.Start`, `Pad.Back`, `Pad.LeftBumper`,
  `Pad.DPadUp`, `Pad.LeftTrigger`, `Pad.LeftStickUp` and so on are those of a
  gamepad, as an Xbox has them. For a trigger or a stick `input.axis` says how far
  it is pushed, and `input.held` is true from the middle on. `Pad.LeftStick` is the
  left stick pressed down like a button.

## What the engine calls

| In a behaviour | When |
| --- | --- |
| `on ready` | Once, when the entity is in the game |
| `on fixed_tick(dt)` | In every step of the game, sixty times a second unless the scene says otherwise |
| `on tick(dt)` | As often as `on fixed_tick`, after the physics and the animations. For what follows them, such as a camera |
| `on enable`, `on disable` | When the entity or the behaviour is switched on or off |
| `on destroy` | Before it leaves the game, also when the scene changes |
| `on quit` | Before the game ends, for all of them together at most a second |
| `on reload(old)` | After its script was changed in the running game. `old` has the values from before |
| `on change health(old)` | Each time that its variable `health` has got another value. `old` is the one from before. A class can have it too |
