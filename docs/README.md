# Horizon Documentation

Welcome to the Horizon documentation. Whether you are building a 2D/3D game or a GPU-accelerated desktop/mobile application, start with **Start Here** and then follow the track that fits your project.

## Start Here

- **[Getting Started](getting-started.md)** — Prerequisites, NuGet packages, two complete 5-minute starters (`HelloGame` and `HelloDesktopApp`), and running `Horizon.Testing`.
- **[Core Concepts](core-concepts.md)** — The 3-thread architecture, `Scene`/`Entity`/`GameComponent` lifecycle, `AssetScope`, and coordinate systems.

## Track A: Building Games with Horizon

- **[2D Rendering & Cameras](games/2d-rendering-and-cameras.md)** — `Scene2D`, `PrimitiveRenderer`, `SpriteBatch`, Aseprite/atlases, and `Camera2D` pixel snapping.
- **[Input & Audio](games/input-and-audio.md)** — `Keyboard`, `Mouse`, `Touch`, `GamepadInputManager`, `AudioMixer`, buses, `Sound`, and `OggStream`.
- **[Scenes, Tweens & World](games/scenes-tweens-and-world.md)** — `SceneManager` transitions, `Tween`, Tiled `.tmx` maps, `PhysicsWorld`, and CPU/GPU/fluid particles.
- **[Lighting, Effects & Shaders](games/lighting-effects-and-shaders.md)** — `DeferredRenderer2D`, path-traced 2D lighting, post-processing, render scaling, custom `.slang` shaders, and `horizon-shaders`.
- **[3D & Voxels](games/3d-and-voxels.md)** — `Renderer3D`, `Camera3D`, `Mesh3D`, `CollisionWorld3D`, and sparse path-traced `VoxelRenderer`.

## Track B: Building UI & Applications with Horizon.UI (UIX)

- **[Getting Started with UIX](ui/getting-started-with-ui.md)** — `UICompositor`, `UIModule`, `UIComponent`, how retained/diffed painting works, and imperative state management.
- **[Layout & Sizing](ui/layout-and-sizing.md)** — Anchors, pivots, fill, padding, `DesignSize`, all layout containers (`StackPanel`, `GridPanel`, `ScrollPanel`, `VirtualStack`, `TabPanel`, `WindowPanel`), and responsive desktop layouts.
- **[HIDL Layouts (`.hor`)](ui/hidl-layouts.md)** — Writing `#define layout` files, `UILayout.Load`/`Get<T>`, templates (`Populate`/`Bind`), hot reload, and custom C# control registration.
- **[Controls Reference](ui/controls-reference.md)** — Complete catalog of all 42+ built-in UIX controls, popups, dialogs, `CodeEditor`, and `TerminalView`.
- **[Skin Showcase](ui/skins-showcase.md)** — All 8 built-in skins (`flat`, `dead_revolver`, `ink`, `dragon`, `adventure`, `retro_windows`, `kenney`, `scifi`), multi-skin compositors, glossy `surface_styles`, and dynamic palette overrides.
- **[Authoring Skins & Themes](ui/authoring-skins-and-themes.md)** — Step-by-step `.hor` recipes for 9-slice art skins, 10-line procedural `flat` themes, 4-stop glossy split ramps (`UISurfaceStyles`), and unified `syntax`/`terminal` blocks.
- **[Icons, Fonts & Rich Text](ui/icons-fonts-and-rich-text.md)** — Codicons/Devicons (`$(name)`), animated sprite icons, automatic Xbox/PlayStation/Keyboard `icon_sets`, SDF `Inter` fonts, Markdown, and silhouette wrapping.
- **[Styling, Skins & Input](ui/styling-skins-and-input.md)** — Quick overview of skins, motion/springs, pointer capture, focus, `UINavigator`, and `UICommands` shortcuts.
- **[Custom Components & Rendering](ui/custom-components-and-rendering.md)** — Subclassing `UIComponent`, `UIDrawList` painting, `PaintVersion` caching, and embedding live viewports (`Panel.Hole`).
- **[Desktop Applications](ui/desktop-applications.md)** — `RunMode.Application`, low-idle-CPU wakes, custom frameless chrome (`TitleBar`/`MenuBar`), background work without `Dispatcher.Invoke`, and OS integration.

## Track C: Cross-Platform, Cross-Input Flat UI (Standalone UI Renderer)

- **[Overview: UIX as a Cross-Platform UI Renderer](cross-platform-ui/README.md)** — Using `Horizon.UI` + `flat` themes as a native Vulkan UI renderer across Windows, macOS, Linux, Android, and iOS.
- **[The `flat` Skin & Theme System](cross-platform-ui/flat-theme-system.md)** — All 8 built-in `flat` themes, custom app themes (`acrylic`, `aero`, `solstice`), OS system accent, light/dark switching, and accessibility.
- **[Cross-Input UI Design](cross-platform-ui/cross-input-design.md)** — Unifying Mouse, Keyboard, Trackpad gestures, Touch (`TouchSlop`/`LongPressTime`/fling), Pen/Stylus, IME, and Gamepad (`UINavigator`/`OnScreenKeyboard`).
- **[Adaptive Layouts & Multi-Platform Deployment](cross-platform-ui/adaptive-layouts-and-platforms.md)** — Desktop HiDPI vs mobile `MinimumShortEdge`, capability gating (`HexHost` pattern), and a complete cross-platform scene blueprint.

## Production, Platforms & Architecture

- **[Content, Storage & Localisation](guides/content-and-localisation.md)** — `ContentFiles`, single-file NativeAOT asset packing, `PlatformStorage`, and `Localisation`.
- **[Mobile Platforms (Android & iOS)](guides/mobile-platforms.md)** — Multi-head project structure, `HorizonActivity`, `HorizonAppDelegate`, APK/bundle assets, and precompiled `.hzshaders`.
- **[Testing, Profiling & NativeAOT](guides/testing-and-diagnostics.md)** — Headless xUnit testing, live GPU self-checks (`UISelfTest`), `PerformanceOverlay`, `SkylineDebugger`, and AOT/zero-alloc rules.
- **[Real-World Case Studies](guides/case-studies.md)** — Architecture breakdowns of `ThreeBody`, `Fighter2D`, `Hex` & `Dusk`, and `AutoVoxel`.

## Reference

- **[HIDL Language Reference](../Horizon.HIDL/docs/reference.md)** — Complete syntax, standard library, preprocessor, and C# interop spec.
- **[Examples Catalog](reference/examples-catalog.md)** — All 26 `Horizon.Testing` scenes plus standalone samples.
- **[Self-Checks & Contributing](reference/checks-and-contributing.md)** — All 14 automated checks and how to add new examples or checks.
- **[Environment Variables](reference/environment-variables.md)** — Runtime knobs (`HORIZON_*`) for rendering, shaders, audio, screenshots, and profiling.
- **[NuGet Packages](nuget-readme.md)** & **[Publishing Guide](nuget-publishing.md)** — Package matrix and release workflow.

---

*Contributing to the Horizon engine itself? Internal module maps and architecture notes live in [`docs/context/`](context/).*
