# Input & Audio

Horizon drains all input events once per simulation tick in `Engine.Input` (`InputManager`) and mixes audio in software across three buses in `Engine.Audio` (`AudioDevice` / `AudioMixer`).

---

## Keyboard, Mouse & Touch

Access input inside `UpdateState(float dt)` via `Engine.Input`:

```csharp
using System.Numerics;
using Horizon.Input;

public override void UpdateState(float dt)
{
    base.UpdateState(dt);

    var kb = Engine.Input.Keyboard;
    var mouse = Engine.Input.Mouse;

    // Digital axis (-1, 0, +1)
    var move = new Vector2(kb.Axis(Key.A, Key.D), kb.Axis(Key.S, Key.W));

    // Edge-triggered press / release (sub-tick taps are preserved for 1 tick)
    if (kb.WasPressed(Key.Space))
        Jump();

    // Platform-aware primary modifier (Cmd on macOS, Ctrl on Windows/Linux)
    if (kb.Primary && kb.WasPressed(Key.S))
        Save();

    // Gate world clicks when the pointer is over UIX
    if (mouse.WasPressed(MouseButton.Left) && !UI.IsPointerOverUI)
    {
        Vector2 worldPos = Camera.ScreenToWorld(mouse.Position);
        FireToward(worldPos);
    }
}
```

### Key Input APIs

| Device | Key Members |
|---|---|
| `Keyboard` | `IsDown(Key)`, `WasPressed(Key)`, `WasReleased(Key)`, `AnyPressed`, `Primary` (`Cmd` on macOS, `Ctrl` elsewhere), `Axis(neg, pos)`, `Tap(chord)` |
| `Mouse` | `Position` (Y-down window coords), `Delta`, `LivePosition` (lock-free latest OS coords for low-latency cursors/3D look), `IsDown`/`WasPressed`/`WasReleased`, `Captured` (lock cursor for FPS look), `Scroll`/`ScrollNotches`, trackpad gestures (`Magnify`, `Swipe`, `RotationDelta`, `ForceClicked`), pen (`PenTilt`, `PenPressure`) |
| `Touch` | Multi-touch contacts for mobile and touch screens |

---

## Gamepads & Action Bindings (`GamepadInputManager`)

`Engine.Input.Gamepads` (`GamepadInputManager`) provides action-based bindings, multi-button combos, HIDL `.hor` binding persistence, and virtual keyboard-as-gamepad support so single-player or local-multiplayer games can share one input path across keyboard and controllers.

```csharp
using Horizon.Input;

var pads = Engine.Input.Gamepads;

// Define default action bindings
pads.DefaultBindings = new GamepadBindings
{
    // Map named actions to buttons, axes, or chords
};

// Expose the keyboard as a virtual gamepad so combat code only reads GamepadInput
pads.AddKeyboardGamepad(Engine.Input.Keyboard, CreateKeyboardBindings());

// In UpdateState:
foreach (var pad in pads.Gamepads)
{
    if (pad.IsDown("jump"))
        Jump(pad);
}
```

> **Production Pattern (from `Fighter2D`):** Keep menu navigation bound to raw `GamepadInput` buttons (`DPad*`, `LeftStick*`, `A`/`Start`, `B`/`Back`) rather than rebindable gameplay actions. That way, a player who misconfigures their combat bindings can never softlock the options or rebinding menu.

> **Desktop App Note:** In `GameEngineConfiguration`, set `Gamepads = false` for non-game desktop tools (like `Hex`). This avoids probing broken controller drivers during startup. Virtual gamepads and `HORIZON_INPUT_SCRIPT` playback still work with `Gamepads = false`.

---

## Audio (`AudioDevice`, `AudioMixer`, `Sound`, `OggStream`)

Horizon runs a 48 kHz stereo float software mixer (`AudioMixer`, up to 48 simultaneous voices, SIMD-accelerated) backed by SDL Audio on Desktop, AAudio on Android, and `AVAudioEngine` on iOS.

### Three Audio Buses

Every sound or music stream routes through one of three `AudioBus` channels:

- `AudioBus.Music`
- `AudioBus.Effects`
- `AudioBus.Interface`

Adjust bus volumes at runtime (for example, from an options screen):

```csharp
var mixer = Engine.Audio.Mixer;
mixer.SetBusVolume(AudioBus.Music, 0.7f);
mixer.SetBusVolume(AudioBus.Effects, 1.0f);
mixer.SetBusVolume(AudioBus.Interface, 0.85f);
```

### Playing Sound Effects (`Sound`)

`Sound.Load(path)` loads 16-bit PCM `.wav` or decoded `.ogg` files. Use `MaxPlaying` (default `3`) to prevent loud stacking of repeated effects like footsteps or rapid hits:

```csharp
using Horizon.Audio;

// Load once and reuse
var hitSound = Sound.Load("Assets/audio/hit.wav");
hitSound.MaxPlaying = 2;

// Play with slight pitch variation and stereo panning (-1 = left, +1 = right)
float pitch = 0.95f + random.NextSingle() * 0.1f;
float pan = Math.Clamp(worldX / 500.0f, -1.0f, 1.0f);

Engine.Audio.Mixer.Play(hitSound, AudioBus.Effects, volume: 0.9f, pitch: pitch, pan: pan);
```

### Streaming Music (`OggStream`)

Stream longer `.ogg` tracks from disk without decoding the entire file into RAM:

```csharp
var mixer = Engine.Audio.Mixer;

// Start background music with a 1.0 second fade-in
mixer.PlayMusic(new OggStream("Assets/audio/stage_theme.ogg"), fadeSeconds: 1.0f, volume: 0.8f);

// Fade out when leaving the stage
mixer.StopMusic(fadeSeconds: 0.5f);
```

Looping ambient effects can use `mixer.Play(..., loop: true)` and stop smoothly via `mixer.Stop(handle, fadeSeconds)`.

---

## Common Pitfalls

- **`RunMode.Application` skips audio startup:** Desktop apps running in `RunMode.Application` do not open an OS audio device. `Engine.Audio.Mixer` remains callable as a safe no-op.
- **Disabling audio in CI or headless runs:** Set `HORIZON_AUDIO=off` in the environment to disable OS audio output cleanly without changing game code.
- **Asynchronous audio initialization:** On startup, `GameEngine` opens `AudioDevice` on a background thread so slow OS audio drivers never block the first rendered frame.

## Related Examples

- `dotnet run -- input` (`KeyboardMouseExample.cs`) — `Keyboard`, `Mouse`, `ScreenToWorld`, scroll zoom
- `dotnet run -- gamepads` (`GamepadExample.cs`) — `GamepadInputManager`, virtual `KeyboardGamepad`, `.hor` binding save/load
- `dotnet run -- touch-input` (`TouchInputExample.cs`) — `Touch`, `Mouse`, `UIPointer`, long-press context menus
