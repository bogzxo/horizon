# Self-Checks & Contributing

`Horizon.Testing` includes **14 automated GPU/UI self-checks** (plus Android's `check-device`) that drive themselves, assert invariants via `TestChecks`, verify zero GPU object leaks between scene swaps (`ObjectManager.Snapshot()` / `ReleaseSince()`), and exit with the failure count.

```powershell
cd Horizon.Testing
dotnet run -- --checks                # Run all 14 cataloged checks
dotnet run -- check-ui-layout         # Run a single check
```

---

## Cataloged Self-Checks (`Horizon.Testing/Host/TestCatalog.cs`)

| ID | Class | What It Verifies |
|---|---|---|
| `check-tilemap` | `TileMapChecks` | `.tmx` loading (`town`, `endless`, `slanted`), flips, animations, parallax, foreground, object templates, invalid map rejection |
| `check-physics` | `PhysicsCheck` | Gravity, terminal speed, restitution, `CharacterController2D` walls/slabs/jumping, `ApplyRadialImpulse`, fluid leveling |
| `check-ui` | `UIBasicsCheck` | Scripted pointer over C# vs `scripted_panel.hor`, disabled buttons, `IsPointerOverUI`, module scaling |
| `check-ui-layout` | `UILayoutCheck` | `GridPanel`, `ScrollPanel`, `NumberBox`, `Selector`, `DesignSize`, template layouts (`item.hor`, `menu.hor`, `broken.hor`) |
| `check-ui-controls` | `UIControlsCheck` | `Dropdown`, `Slider` bounds/steps, `ColorPicker`, staggered `intro` animations |
| `check-ui-navigation` | `UINavigationCheck` | `UINavigator`, `ListBox`, `Tab` focus, `Ctrl+V` paste, `Tooltip`, `UIDialog`, z-order |
| `check-ui-skins` | `UISkinsCheck` | Loads all 9 built-in skins under `Assets/uix` across every theme, verifying required regions, icons, and containment |
| `check-ui-parts` | `UIPartsCheck` | Drag-edge resizing, zero-alloc `Readout`/`Graph`/`Meter`/`SegmentBar`, `ArtPicker`, `SkinPicker`, `PerformanceOverlay` |
| `check-ui-text` | `UITextCheck` | Rich tags (`[b]`, `[i]`, `[color]`, `[size]`, `[icon]`), Markdown wrapping, link click hit-testing |
| `check-ui-apple` | `AppleUiCheck` | `UISpring`/`UISpring2D` velocity preservation, `UICorners.Concentric`, `TitleBar` proxy icon/center accessory, `TabStrip` drag reorder & tear-off, `UIDialog.ShowSheet` + `Shake()` |
| `check-surface` | `SurfaceCheck` | 3× surface detach/reattach + mid-detach resize, verifying persistent `GraphicsDevice` and render-target survival |
| `check-render-scale` | `RenderScaleCheck` | 0.75/0.5/native scaling with `CAS`/`Bilinear`/`Nearest`, native vs scaled UI, `CasReference` pixel checks |
| `check-render-scale-quality` | `RenderScaleQualityCheck` | Side-by-side `Native`/`CAS`/`GSR 1`/`FSR 1`/`Bilinear` across 0.75/0.5/720p on lit cellar + world/native UI |
| `check-crt-resolution` | `RenderScaleQualityCheck(crt: true)` | `CrtEffect` logical pixel size & beam energy preservation across scale, zoom, and aspect changes |

On Android (`Horizon.Testing.Android`), `TestPlatform.Android.cs` also registers **`check-device`** (`DeviceChecksScene`), testing platform session, display state, APK content hashing, storage transactions, audio callbacks, surface lifecycle, and GPU device availability.

---

## Adding an Example or Self-Check

1. Create a `Scene` (or `Scene2D`) under `Horizon.Testing/Examples/<Level>/` or `Horizon.Testing/Checks/`.
2. Optionally implement `ITestControls` to populate the `F1` on-screen controls card, and `ISelfCheck` (with `TestChecks` and `UISelfTest`) for automated checks.
3. Register a `TestDefinition` entry in `Horizon.Testing/Host/TestCatalog.cs`.
4. Keep art, maps, and `.hor` layouts as files under `Horizon.Testing/Assets/examples/` rather than generating textures procedurally at scene startup.

---

## Engine Contributor Maps

If you are modifying the Horizon engine itself, internal subsystem maps and architectural invariants live in [`docs/context/`](../context/):

- [`engine-core.md`](../context/engine-core.md)
- [`engine-rendering.md`](../context/engine-rendering.md)
- [`ui-framework.md`](../context/ui-framework.md)
- [`engine-platforms-tooling-tests.md`](../context/engine-platforms-tooling-tests.md)
- [`performance-and-architecture-audit.md`](../context/performance-and-architecture-audit.md)
