# Examples Catalog

Horizon ships with **26 interactive examples** in `Horizon.Testing` (run via `dotnet run -- <id>`) plus **4 standalone sample projects**.

---

## Standalone Sample Projects

| Project | Path | What It Demonstrates |
|---|---|---|
| **HelloGame** | [`samples/HelloGame`](../../samples/HelloGame) | Minimal 2D game: `Scene2D`, `Light2D`, `Shapes.Describe`, WASD movement, UIX score HUD |
| **HelloDesktopApp** | [`samples/HelloDesktopApp`](../../samples/HelloDesktopApp) | Minimal desktop app: `RunMode.Application`, `CustomFrame`, `TitleBar`/`MenuBar`, `.hor` layout, `ListBox`, safe background `Task.Run` + `Wake()` |
| **AcrylicBank** | [`samples/AcrylicBank`](../../samples/AcrylicBank) | Banking desktop mockup: Hex-editable `bank.hor`, `WindowsBackdrop` (Acrylic/Mica/MicaAlt), `Readout`/`SegmentBar`/`Graph`, `Table`, async wire transfer |
| **SalesDashboard** | [`samples/SalesDashboard`](../../samples/SalesDashboard) | Revenue analytics dashboard: Hex-editable `dashboard.hor`, `TabStrip`, `Graph`/`Meter`/`SegmentBar`, searchable `Table`, `RequestTickIn` live feed, Acrylic & Aero Glass themes |
| **SystemMonitor** | [`samples/SystemMonitor`](../../samples/SystemMonitor) | System telemetry utility: Hex-editable `monitor.hor`, 2 Hz `RequestTickIn` .NET metrics, `TreeView`, `Collapsible`, glossy Aero `surface_styles`, `WindowsBackdrop` diagnostics |
| **ThreeBody** | [`samples/ThreeBody`](../../samples/ThreeBody) | N-body gravity simulator on NuGet packages, `PrimitiveRenderer`, `BloomEffect`, UIX HUD, headless `--verify` |
| **AutoVoxel** | [`AutoVoxel`](../../AutoVoxel) | Full 3D path-traced voxel game (`VoxelTree`, `VoxelRenderer`, `CollisionWorld3D`, `Camera3D`, UIX menus) |

---

## `Horizon.Testing` Examples (26 Scenes)

Run from `horizon/Horizon.Testing/`: `dotnet run` (selector) or `dotnet run -- <id>`.

### Level 1: First Steps (`Horizon.Testing/Examples/FirstSteps/`)

| ID (Aliases) | Class | Key APIs Demonstrated |
|---|---|---|
| `quickstart` | `QuickStartExample` | `Scene2D(lit: true, fancy: true)`, `Light2D`, `OcclusionMap2D`, `Shapes.Describe` |
| `sprites` | `SpritesExample` | `SpriteBatch`, `Sprite`, `SpriteSheet.FromTexture`, `SpriteSheetDefinition`, `TextureAtlas`, `SpriteTweens` |
| `shapes` (`primitives`) | `ShapesExample` | `PrimitiveRenderer`, `ShapeList`, `Mesh2D`, custom `Technique` & `.slang` shader |
| `input` (`keyboard-mouse`) | `KeyboardMouseExample` | `Keyboard`, `Mouse`, `Camera.ScreenToWorld`, scroll zoom |
| `gamepads` | `GamepadExample` | `GamepadInputManager`, `DefaultBindings`, virtual `KeyboardGamepad`, `.hor` bindings |
| `camera` | `CameraExample` | `Camera2D` smooth follow, `PixelSnap`, `PixelSnapAnchor`, `Camera.Snap()`, `Bounds`, minimap |
| `entities` | `EntitiesExample` | `Entity`, `GameObject`, `GameComponent`, live tree inspector, `Enabled`, `Destroy`, interval runners |

### Level 2: Making a Game (`Horizon.Testing/Examples/Game/`)

| ID (Aliases) | Class | Key APIs Demonstrated |
|---|---|---|
| `tweens` | `TweenExample` | `Tween.To`, `Tween.Sequence`, `Easing`, `TweenContext` |
| `transitions` | `TransitionsExample` | `SceneManager`, `FadeTransition`, `BlurTransition`, `RotTransition`, `Preload`, `Persistent` |
| `tilemap` | `TileMapExample` | `TileMap.Load` (`.tmx`), `Foreground`, parallax, animated tiles, `DispatchObjects`, `BuildColliders` |
| `particles` | `ParticleExample` | `ParticleRenderer2D`: `CpuParticleSimulator2D` vs `ComputeParticleSimulator2D` |
| `meshes` (`3d`, `models`) | `MeshesExample` | `Renderer3D`, `Mesh3D`, `Vertex3D`, `Camera3D`, `TransformComponent3D` |
| `fluid` | `FluidExample` | `PhysicsWorld`, `PhysicsFluidParticleSimulator2D`, `PhysicsParticleSimulator2D`, rigid bodies |
| `ui` | `UIBasicsExample` | `UICompositor`, HUD anchoring, C# vs `scripted_panel.hor`, `IsPointerOverUI`, `Scale` |
| `ui-layouts` (`ui-screens`, `ui-layout`) | `UILayoutsExample` | `settings.hor`, `compositor.design` (`Contain`/`Stretch`), `TabPanel`, `Group`, `UILayout.Bind`, `ContextMenu` |
| `ui-controls` (`ui-navigation`, `keyboard`) | `UIControlsExample` | Full control gallery (`gallery.hor`), `UILayout.Populate`, `UIDialog`, `Tooltip`, `OnScreenKeyboard`, `UINavigator` |
| `ui-skin` (`ui-pack`) | `UISkinExample` | `UISkins`, live theme switching, Dead Revolver art, `[icons:*]`, animated `Image` |
| `touch-input` (`touch`, `mouse-keyboard`) | `TouchInputExample` | `Touch`, `Mouse`, `Keyboard`, `UIPointer`, `ScrollPanel`, hold-for-context-menu |

### Level 3: Light & Effects (`Horizon.Testing/Examples/Lighting/`)

| ID (Aliases) | Class | Key APIs Demonstrated |
|---|---|---|
| `lighting` (`renderer2d`) | `LightingExample` | `DeferredRenderer2D`, `Light2D`, `TileMap.CreateOcclusion()`, `Sprite.CastsShadows`, `_normal`/`_specular`/`_ao`, `AmbientOcclusion2D` |
| `pathtraced` (`pathtraced-buffer`, `pathtraced-pan`) | `LightingExample(pathTraced: true)` | `LightingMode.PathTraced`, `PathTracedLighting2D` radiance cascades, emissives |
| `post` | `PostProcessExample` | Nested `Renderer2D`, `BlurEffect`, `CrtEffect`, UI inside vs outside post-processing |

### Level 4: Showcases (`Horizon.Testing/Examples/Showcase/`)

| ID (Aliases) | Class | Key APIs Demonstrated |
|---|---|---|
| `town` | `TownExample` | Lit `TileMap`, `PhysicsWorld`, `CharacterController2D`, rain particles, `BloomEffect`, `CrtEffect`, `town_hud.hor` |
| `dungeon` (`crawler`) | `DungeonExample` | Path-traced dungeon, emissive tiles, `MaxCascades`/`Accumulation`, `ApplyRadialImpulse`, `dungeon_hud.hor` |
| `village` (`town-doors`, `hometown`) | `VillageExample` | Seamless indoor/outdoor `TileMapRooms` & `TileMapDoor`, day/night cycle, `Fog`/`GlowSpread`, `TileMapPathfinder` NPCs |

### Level 5: Internals (`Horizon.Testing/Examples/Internals/`)

| ID | Class | Key APIs Demonstrated |
|---|---|---|
| `pacing` | `PacingExample` | `SnapshotClock` interpolation smoothness, `UICompositor.FrameRateLimit`, `UICursor`, `PresentationMode` |
| `terminal` | `TerminalExample` | Live shell via `TerminalView`, `TerminalScreen`, `PseudoTerminal` (Desktop & Android API 34+) |
