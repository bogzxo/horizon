# Testing, Profiling & NativeAOT

Horizon is built to be testable headlessly in `xUnit` without opening a Vulkan window, verifiable visually with scripted live GPU self-checks, and publishable with .NET NativeAOT.

---

## 1. Headless Unit Testing (`xUnit` — No GPU Required)

You can test gameplay logic, physics, HIDL scripts, and `Horizon.UI` layout/painting directly in standard `dotnet test` suites (the same patterns used across the 290+ tests in `Horizon.Tests/` and `Fighter2D.Tests/`):

### Testing UIX Layout & Painting Headlessly

`UIComponent`, `UIModule`, `UIDrawList`, `FormPanel`, and `UILayout` never touch the GPU:

```csharp
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;
using Xunit;

public class MyUiTests
{
    [Fact]
    public void StackPanel_Measures_Children()
    {
        var skin = new UISkin();
        var stack = new StackPanel { Spacing = 8 };
        stack.Add(new Button("OK") { Size = new(120, 36) });
        stack.Add(new Button("Cancel") { Size = new(120, 36) });

        var desired = stack.Measure(skin);
        Assert.True(desired.Y >= 80.0f);
    }
}
```

### Other Headless Test Patterns

- **Physics:** Construct `PhysicsWorld`, `PhysicsBodyComponent2D`, and `CharacterController2D` directly and step `UpdatePhysics(1f / 60f)`.
- **Input & Gamepads:** Create `new InputManager { ReadsGamepads = false }`, add virtual controllers with `AddVirtualGamepad(...)`, and feed `GamepadSnapshot` or `InputEvent.KeyChange(...)`.
- **Content & HIDL:** Swap `ContentFiles.Source` to an `IndexedContent` in-memory provider and execute scripts directly via `new HIDLRuntime().Run(...)`.
- **Decoupled Gameplay (from `Fighter2D.Tests`):** Put combat/game state behind thin interfaces (`IFighter`, `IFighterBody`) so deterministic xUnit tests can load real `.hor` data and `.ase` frame counts without creating a `Sprite` or Vulkan window.

---

## 2. Live GPU & Interactive UI Self-Checks (`ISelfCheck` & `UISelfTest`)

For integration tests that need a real Vulkan window—verifying shaders, render scaling, input routing, or full UI flows—implement `ISelfCheck` on a `Scene` and drive the UI from the simulation thread with `UISelfTest`:

```csharp
// Attach scripted pointer to a UICompositor:
var test = new UISelfTest(checks);
compositor.PointerSource = () => test.Pointer;

test.Click(button)
    .Wait(0.1f)
    .Check("counter incremented", () => count == 1);
```

For unattended CI runs and visual regression captures, combine:

- `HORIZON_INPUT_SCRIPT=script.txt` — replay timed gamepad inputs (`2.0 tap A`, `8 quit`).
- `HORIZON_SCREENSHOT=out.png@3` — capture a screenshot 3 seconds after launch.

---

## 3. Profiling & Debugging Tools

| Tool | How to Enable | What It Shows |
|---|---|---|
| `PerformanceOverlay` | Add `PerformanceOverlay` entity to `GameEngine` (`F3` in `Horizon.Testing`) | Live FPS, tick rate, GPU frame time (`GpuScope`), memory, and rolling `Graph` bars. |
| `SkylineDebugger` | Debug builds only (`F10` in `Horizon.Testing`, stripped in Release) | Live scene tree, component inspector, loaded `ContentView`, and metrics. |
| `HORIZON_LOG_LOOPS=5` | Environment variable | Logs platform, render, and simulation loop rates/durations every 5 seconds. |
| `HORIZON_LOG_ALLOCATIONS=5` | Environment variable | Logs per-thread managed allocations by type every 5 seconds. |
| `HORIZON_VULKAN_VALIDATION=on` | Environment variable (default ON in Debug, OFF in Release) | Vulkan validation layers. |

---

## 4. Zero-Allocation Hot Paths & NativeAOT Guidelines

Horizon is AOT-compatible (`IsAotCompatible=true`, `PublishAot=true`) and designed for zero steady-state garbage collection pauses:

1. **Avoid allocations in `UpdateState`, `UpdatePhysics`, `Capture`, and `Paint`:**
   - Do not use LINQ or `foreach` over `IReadOnlyList<T>` interfaces on hot paths; use indexed `for` loops.
   - Use `Readout` instead of string interpolation for changing numeric HUDs.
   - Cache formatted strings and `UIFont.Measure` results when inputs haven't changed.
2. **Avoid reflection-based JSON / activation under `PublishAot=true`:**
   - Prefer `System.Text.Json.Nodes` (`JsonNode`, `JsonObject`, `JsonArray`) or System.Text.Json source generators over reflection `JsonSerializer.Deserialize<T>`.
   - Use `SetScene<T>()` or `SetScene(new MyScene())` instead of `ChangeInstance(Type)` (or register factories with `SceneManager.RegisterScene<T>`).
   - If you use Tiled maps (`DotTiled`) under NativeAOT, add `<TrimmerRootAssembly Include="DotTiled" />` to your `.csproj`.
3. **GC tuning for games:** Consider `<ServerGarbageCollection>false</ServerGarbageCollection>` and `<TieredPGO>true</TieredPGO>` (used by `AutoVoxel`) for low-latency frame pacing.
