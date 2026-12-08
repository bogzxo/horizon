# Real-World Case Studies

Four real projects show how Horizon and `Horizon.UI` scale from a 300-line NuGet sample to full shipping games and desktop applications.

---

## 1. ThreeBody — Minimal NuGet Game (`horizon/samples/ThreeBody`)

![ThreeBody N-body gravity simulator](../guide/images/threebody.png)

- **Stack:** Standalone `.csproj` referencing `bogzxo.Horizon.Engine`, `bogzxo.Horizon.Platform.Desktop`, and `bogzxo.Horizon.UI`.
- **Architecture:** Pure C# double-precision Mikkola–Aarseth regularized N-body integrator (`NBodySystem`) decoupled from rendering, paired with `Scene2D`, `PrimitiveRenderer` (`Shapes.Describe`), `BloomEffect`, and a minimal UIX HUD (`Hud` + `NameLabels`).
- **Takeaway:** Shows how cleanly you can keep deterministic simulation math separate from Horizon—even running `--verify` headlessly without opening a window.

---

## 2. Fighter2D — Cross-Platform 2D Fighting Game (`Fighter2D/`)

- **Stack:** Shared `Fighter2D.Game` (`net11.0`) + Desktop NativeAOT head (`Fighter2D`) + Android head (`Fighter2D.Android`) + headless `Fighter2D.Tests`.
- **Engine patterns:**
  - `DeferredRenderer2D` with `TileMap`, `OcclusionMap2D`, `SpriteBatch`, `Light2D` stage & player fill lights, `BloomEffect` → `BlurEffect` → `CrtEffect`, and `RenderComposition.NativeOverlay` so UI stays sharp at native resolution.
  - Worker-thread `FightingStage.Load` and `TextureAtlas` (`Trim = true`, `PacksOnWorker = true`, HSV `Recolour` for alternate palettes) warmed during character select.
  - Three particle simulators in one scene (`PhysicsFluidParticleSimulator2D`, `PhysicsParticleSimulator2D` colliding with fighter `OutlinePhysicsFixture`s, and `ComputeParticleSimulator2D` impact sparks).
  - `GamepadInputManager` with `AddKeyboardGamepad` for combat, while menus read raw gamepad buttons to prevent rebind softlocks.
- **UIX patterns:** `.hor` layouts for all menus/HUDs, `module.Register<FightButton>("button")` custom `Paint` widgets that keep `.hor` files editable in Hex, `Readout` for zero-alloc timers/combo counters, and `UIWrapShape.FromPixels` for bio text wrapping around character silhouettes.
- **Testing:** `FakeFighter` implements `IFighter` to run deterministic combat frame-data tests in `xUnit` using real `.hor` move tables and `.ase` frame counts.

---

## 3. Hex & Dusk — Native Desktop IDE & Terminal (`hex/`, `dusk/`)

![Hex code editor, explorer, and terminal](../guide/images/hex-editor.webp)

- **Stack:** Modular desktop `WinExe` (`PublishAot=true`) + Android tablet head (`Hex.Android`) + standalone `Hex.Installer`, using `Horizon`, `Horizon.UI`, `Horizon.HIDL`, `Horizon.Terminal`, and `Horizon.Tooling`.
- **Engine patterns:**
  - `RunMode.Application` (`ApplicationBehaviour.All`), `Gamepads = false`, `CustomFrame = true`, `ScaleToDisplay = true`, `WindowManager.RequestTickIn` / `RequestSmooth` / `Wake()`, and `HexResident` background `Sleep()`/`Resume()`.
  - Strict 3-thread isolation: `WorkScheduler` + `ConcurrentQueue` for LSP, DAP, Git, file search, and PTY terminal output (`ArrayPool<byte>` with bounded backpressure); off-thread image decode → `WindowManager.Exclusive` `Texture.FromPixels` → UI apply.
- **UIX patterns:**
  - Dual `UICompositor`s in `DawnScene`: editor chrome in `flat` skin above a live layout-designer stage punched through `Panel.Hole`.
  - `.hor` layouts for static chrome/shells (`TitleBar`, `MenuBar`, `StatusBar`, `TabStrip`, `TabPanel`) combined with pure C# for dynamic `TreeView`, `VirtualStack` chat feeds, and `SettingsWindow`.
  - Zero-allocation `FitChrome()` layout caching, `UIDrawList` slice caching in `CodeEditor` and `TerminalView`, and `UICommands` keyboard chords (`"Ctrl+K Z"`).

---

## 4. AutoVoxel — Path-Traced 3D Voxel Engine (`horizon/AutoVoxel/`)

- **Stack:** Direct project reference to `Horizon`, `Horizon.Platform.Desktop`, and `Horizon.UI` (`TieredPGO=true`, `ServerGarbageCollection=false`).
- **Architecture:** `VoxelTree` sparse 64-tree streaming worlds up to 8K, `VoxelRenderer` GPU compute path tracer (indirect bounce, temporal denoising, TAA, auto-exposure, bloom), `CollisionWorld3D` + `CharacterController3D`, UIX menus/hotbar, and automated `--tour <folder>` screenshot runs.
