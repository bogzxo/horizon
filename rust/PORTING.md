# Porting guide: Horizon 2D C# to Rust

How the C# engine (`Horizon/`) and UI toolkit (`Horizon.UI/`) map onto this workspace, with the Rust API to reach for. This is an inventory, not a parity claim: a mapped name means the Rust API exists in the checkout, not that every C# behavior is covered or tested. Anything not listed is not ported.

Setup, commands and Wasm packaging are in [README.md](README.md). Conventions are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Crate map

| C# area | Rust crate (re-exported by `horizon` as) | Main types |
| --- | --- | --- |
| `Core/` value types, `Origin`, `Util` | `horizon-core` (`core`) | `Rect`, `Insets`, `Origin`, `Color`, `math` |
| `Core/Threading` | `horizon-core::threading` | `SimulationLoop`, `SnapshotClock`, `Snapshot<T>`, `SnapshotBuffer<T>`, `WorkScheduler`, `FixedStepAccumulator` |
| `Core/Tweening`, `Core/Timing`, `Horizon.UI/Animation` | `horizon-tween` (`tween`, feature `effects`) | `Tween`, `TweenContext`, `Easing`, `TimerScheduler`, `FixedStepClock`, `UISpring` |
| `Engine/GameEngine`, `Scenes/` | `horizon` (root) | `GameEngine`, `EngineConfig`, `Scene`, `SceneContext`, `SceneCommands`, `Frame` |
| `Engine/GameObject`, `Core/Entity`, `Components/` | `horizon-scene` (`scene`) | `World`, `EntityId`, `Component`, `Transform2D`, `Resources` |
| `Engine/Cameras` | `horizon-camera` (`camera`) | `Camera2D`, `Camera2DController`, `Camera2DFramer`, `Camera2DSnapshot` |
| `Input/` | `horizon-input` (`input`) | `InputState`, `InputEvent`, `Key`, `MouseButton`, gamepad mapping |
| `Graphics/`, `Rendering/2D/Primitives`, `Text` | `horizon-graphics` (`graphics`) | `Canvas`, `Font`, `Image`, `BlendMode` |
| `Rendering/2D/Spriting` | `horizon-atlas` (`atlas`, feature `assets`) | `AtlasBuilder`, `SpriteDefinition`, `SpriteSheetDefinition`, Aseprite import |
| `Rendering/2D/Tiling` | `horizon-tilemap` (`tilemap`, feature `assets`) | `TileMapObject`, `TileMapPathfinder`, `TileMapRooms`, `TileDrawOptions` |
| `Rendering/2D/Lighting` | `horizon-lighting` (`lighting`, feature `effects`) | `Lighting2D`, `Light2D` |
| `Rendering/2D/Particles` | `horizon-particles` (`particles`, feature `gameplay`) | `Emitter`, `CpuParticleSimulator`, `ParticleStyle` |
| `Physics/2D` | `horizon-physics2d` (`physics2d`, feature `gameplay`) | `PhysicsWorld`, `PhysicsBody`, `BodyHandle`, `ColliderShape`, `CharacterController2D` |
| `Content/` | `horizon-content` (`content`, feature `assets`) | `ContentStore`, `ContentSource`, `DiskSource`, `MemorySource`, `OverlaySource`, `AssetCache`, `AssetScope`, `Localization` |
| `Audio/` | `horizon-audio` (`audio`, feature `audio`) | `AudioMixer`, `AudioBus`, `Sound`, `AudioListener2D`, `AudioSource2D`, `decode_wav`, `decode_ogg` |
| `HidlData.cs`, HIDL scripting | `horizon-hidl` (`hidl`, feature `assets`) | `Value`, `parse`, `Runtime` |
| `Horizon.UI/Layout` | `horizon-layout` (`layout`) | `Style`, `Fill`, `Direction`, `Layout`, `measure`, `arrange`, `place` |
| `Horizon.UI` controls, containers, compositor | `horizon-ui` (`ui`) | `Ui`, `WidgetId`, `Widget`, `Action`, `Theme` |
| Text editing core (`UITextDocument`) | `horizon-text` (`text`) | `TextDocument` |
| Syntax highlighting (`Horizon.UI/Scripting`) | `horizon-syntax` (`syntax`, feature `editor`) | highlighter |
| Dock panels | `horizon-docking` (`docking`, feature `editor`) | dock layout state |
| Terminal, `Core/Processes` | `horizon-terminal` (`terminal`, feature `editor`) | terminal emulator core |
| Bridge, tooling | `horizon-bridge`, `horizon-tooling` (feature `tools`) | frame transport, developer primitives |

`use horizon::prelude::*;` brings in `GameEngine`, `EngineConfig`, `WindowConfig`, `RunMode`, `Scene`, `SceneContext`, `SceneBelow`, `SceneTransition`, `Frame`, `Camera2D`, `Color`, `Rect`, `Insets`, `Origin`, `Canvas`, `Font`, `Image`, `InputEvent`, `InputState`, `Key`, `MouseButton`, `Component`, `EntityId`, `Transform2D`, `World`, and the common `glam` types.

## Pattern map

| C# pattern | Rust |
| --- | --- |
| `class Game : Scene` with `Initialize`, `UpdateState(dt)`, `OnLeft`, `OnReturned`, `Persistent` | `impl Scene for Game` with `initialize`, `update`, `fixed_update`, `on_shown`, `on_suspended`, `on_resumed`, `on_left`, `on_returned`, `persistent`, `draw`, `close_requested`, `file_dropped` |
| `new GameEngine(config).Run()` | `GameEngine::new(EngineConfig::new(title, w, h)).run(scene)?` (event-driven app: `.application()`) |
| `SceneManager.Push/Pop/Set`, `SceneBelow`, `SceneTransition` | `ctx.go_to(scene)`, `ctx.open(scene, SceneBelow)`, `ctx.return_to_previous()`, `ctx.commands.replace(scene, Some(SceneTransition::fade(0.3)))`, `commands.reset_to`, `commands.restore::<T>()` |
| Exit / close veto | `ctx.exit()`, `commands.close()`, `commands.veto_close()` |
| Request redraw in an app that sleeps | `ctx.request_redraw()`, `commands.request_redraw_after(Duration)`, `request_frames(n)`, `request_smooth()` |
| Window actions (title, fullscreen, drag, cursor, clipboard, IME) | `commands.set_title`, `set_fullscreen`, `set_minimized`, `set_maximized`, `drag_window`, `begin_resize`, `set_cursor`, `copy_text`, `set_ime` |
| `GameObject` tree, `Entity`, `GameComponent` | `World::spawn(name)`, `spawn_child`, `world.add(entity, component)`; `impl Component` with `initialize`, `update`, `fixed_update`, `draw`, `message`, `removed` |
| `TransformComponent2D` | `Transform2D` on every entity, passed as `ctx.transform` to a component |
| Services shared across scenes | `ctx.resources` (`Resources::insert/get/get_mut/get_or_default`) |
| Deferred entity changes | `Commands::destroy`, `add`, `remove`, `send`, `defer` |
| `Interpolate`, snapshot blending | `Blendable` trait; `horizon_core::math::{lerp, lerp_degrees, lerp_radians, lerp_packed_color, hold}`; `Snapshot<T>::try_blend` |
| Fixed step / substep runner | `FixedStepAccumulator`, `IntervalRunnerFixedStep`, `IntervalRunnerSubstep`, tween's `FixedStepClock` |
| `TimerScheduler.After/Every`, coroutines | `horizon_tween::TimerScheduler`, `TimerHandle`, `CoroutineHandle`, `CoroutineStep` |
| `WorkScheduler.Start(key, ...)` | `WorkScheduler::new(n).start(key, title, work, done, cancellable)`, then `pump()` each frame to run completion callbacks. On Wasm the work itself also runs from `pump()` |
| `Tween`, `TweenContext`, `Easing` | `horizon_tween::{Tween, TweenContext, Easing, LoopMode, TweenSequenceBuilder}` |
| `InputManager` key / mouse polling | `ctx.input` is an `InputState`: `down(Key)`, `pressed(Key)`, `released(Key)`, `button(MouseButton)`, `axis(neg, pos)`, `direction(l, r, d, u)`, `mouse_in(world_to_screen)`, `contacts()` |
| `Camera2D` world and screen mapping | `Camera2D::new(view_size)`, `world_to_screen(world, viewport)`, `screen_to_world`, `zoom_at`, `bounds()`, `contains_world` |
| `Color`, `Rect`, `Origin`, UI edges | `Color::rgba8/rgb8/from_hex/lerp/over`, `Rect::new/inset/intersection/union`, `Origin::point(rect)`, `Insets` |
| Sprite batch / primitive drawing | `Canvas`: `fill_rect`, `rounded_rect`, `stroke_rect`, `gradient`, `shadow`, `circle`, `line`, `polyline`, `image`, `sprite`, `nine_slice`, `fill_polygon`, `text(font, text, at, px, color)`; scoped state with `transformed`, `blended`, `clipped` |
| Fonts | `Font::inter()`, `Font::mono()`, `Font::icons()`, `font.measure(text, px)` |
| 2D lights | `Lighting2D::new(ambient)`, `add_light(Light2D {..})`, `add_occluder(rect)`, `sample(point)` |
| `PhysicsWorld`, bodies, joints, queries | `horizon_physics2d::PhysicsWorld`, `BodyHandle`, joints, `RaycastHit2D`; scene glue in `physics2d::scene_integration` |
| `IContentFiles`, `AssetManager`, `AssetScope` | `ContentStore` over `ContentSource` implementations, `AssetCache`, `AssetScope` |
| HIDL data and scripts | `horizon_hidl::parse(source) -> Result<Value, Error>`; `Runtime` for programs |

### Scene example

```rust
use horizon::prelude::*;

struct Level { player: Vec2, camera: Camera2D }

impl Scene for Level {
    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        let dir = ctx.input.direction(Key::A, Key::D, Key::S, Key::W);
        self.player += dir * 200. * dt;
        self.camera.position = self.player;
        if ctx.input.pressed(Key::Escape) {
            ctx.return_to_previous();
        }
    }
    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        let view = self.camera.transform(ctx.viewport);
        frame.transformed(view, |c| c.circle(self.player, 16., Color::WHITE));
    }
}
```

### Component example

```rust
use horizon::prelude::*;
use horizon::scene::Context;

struct Spin { speed: f32 }

impl Component for Spin {
    fn update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        // ctx.transform is this entity's Transform2D
        let _ = (&ctx.transform, self.speed * dt);
    }
}

// let id = world.spawn("spinner"); world.add(id, Spin { speed: 1.0 });
```

## UI mapping

| C# (`Horizon.UI`) | Rust |
| --- | --- |
| `UIModule`, compositor | `Ui::new()`; per frame `ctx.update_ui(&mut ui, dt)` in `update` and `frame.draw_ui(&mut ui)` in `draw` |
| `UIComponent` tree | `ui.add(widget) -> WidgetId`, `ui.add_child(parent, widget)`, `ui.remove`, `ui.reparent`, `ui.roots()`, `ui.children(id)` |
| Look up by name | `ui.set_name(id, "name")`, `ui.find("name")` |
| Typed access | `ui.get::<Button>(id)`, `ui.get_mut::<Label>(id)` |
| Events (`Click`, `Changed`) | `ui.drain_actions()` yields `(WidgetId, Action)`: `Pressed`, `Changed`, `Submitted(String)`, `Selected(usize)`, `Command(u64)`, `Custom(String)`. `ctx.apply_ui_action(&action)` handles `"window.close"`, `"window.minimize"`, `"window.maximize"`, `"window.drag"` |
| Visibility, enabled, modal, z | `set_visible`, `set_enabled`, `set_modal`, `set_z`; `focused()`, `hovered()`, `captured()`, `set_focus` |
| `UILayout`, `UIRect`, `UIFit`, `Origin` | `horizon_layout::Style { size, min, max, position, padding, anchor, pivot, fill, layout, .. }`, set with `ui.set_style(id, style)` or edited with `ui.style_mut(id)`. `Layout::{Overlay, Stack { direction, spacing, stretch }, Grid { columns, spacing }, Wrap { spacing }}` |
| HIDL layouts and scripted screens | `ui.load_layout(source) -> Result<_, String>`, `load_layout_with_resolver` for includes |
| Custom component | `impl Widget` (`measure`, `paint`, optional `event`, `tick`, `focusable`, `overlay_bounds`, `paint_overlay`, `clips_children`, ...) |
| Theme and skinning | `horizon_ui::Theme`, modules `skin`, `design` |

Widgets by module:

| Module | Widgets |
| --- | --- |
| `controls` | `Label`, `Button`, `TextBox`, `CheckBox`, `RadioButton`, `Toggle`, `Slider`, `NumericBox`, `ProgressBar`, `Spacer` |
| `choices` | `ListBox` and related selection controls |
| `containers`, `panels` | panels, stacks, scroll, tabs, `Panel`, `TitleBar`, `StatusBar` |
| `menus`, `commands` | `MenuBar`, `CommandRegistry`, `MenuBarModel`, key bindings |
| `lists`, `tree`, `tree_widget` | lists, tables, `TreeView` equivalents |
| `editor`, `editor_services`, `multibuffer`, `snippets` | `CodeEditor` and services |
| `dialogs`, `pickers`, `file_browser`, `forms`, `settings` | dialogs, color and file pickers, forms, settings pages |
| `dock_widget`, `terminal_widget`, `display`, `motion`, `rich_text`, `work_cards`, `diagnostics` | docking, terminal, display and animation helpers |

### UI example

```rust
use horizon::layout::Style;
use horizon::prelude::*;
use horizon::ui::{Action, Ui, controls::{Button, Label}};

let mut ui = Ui::new();
let title = ui.add(Label::new("Hello"));
ui.set_style(title, Style {
    position: vec2(24., 24.),
    anchor: Origin::TopLeft,
    pivot: Some(Origin::TopLeft),
    ..Default::default()
});
let ok = ui.add(Button::new("OK"));

// update: ctx.update_ui(&mut ui, dt);
// for (id, action) in ui.drain_actions().collect::<Vec<_>>() {
//     if id == ok && matches!(action, Action::Pressed) { ... }
// }
// draw:   frame.draw_ui(&mut ui);
```

`examples/hello_desktop_app.rs` loads the C# sample's `notes.layout.hor` and wires named controls; `examples/hello_game.rs` mixes a lit world scene with UI.

## Browser notes

- Wasm builds run single threaded. `horizon_core::threading::WorkScheduler` queues work for `pump()` instead of spawning, `horizon_core::MonotonicClock` and `Stopwatch` read `performance.now()` through `web_time`, and blocking waits on `WorkItem` are native-only.
- Background results should wake a sleeping app through `horizon::WakeHandle` (see `hello_desktop_app`).
- `web/build.ps1` packages an example; the page needs a WebGPU-capable browser and there is no fallback renderer.

## Known compile state

Measured with `cargo check --workspace --lib --keep-going --message-format short`, once natively and once with `--target wasm32-unknown-unknown`. Both runs gave the same result and one failing crate, so dependents of `horizon-graphics` were not reached and are unchecked.

`crates/horizon-graphics/src/effects.rs` and `effects/`:

- `error[E0583]: file not found for module` for `crt`, `frame_scaler`, `glass`, `tint_vignette`
- `bloom.rs`: `couldn't read ... bloom_threshold.wgsl`, `bloom_upsample.wgsl`, `bloom_mix.wgsl` (files missing)
- `blur.rs`, `bloom.rs`: `error[E0432]: unresolved import super::FullscreenPass`
- `blur.rs`, `bloom.rs`, `effects.rs`: `error[E0425]: cannot find function blit`
- `blur.rs`, `bloom.rs`: eight `error: usage of an unsafe block` (the workspace forbids `unsafe_code`)
- Result: `could not compile horizon-graphics (lib) due to 20 previous errors`

This reads as post-processing effects mid-port. Crates that depend on `horizon-graphics` (`horizon-ui`, `horizon-lighting`, `horizon-particles`, `horizon`, and others) cannot be confirmed until it builds, so the signatures above were taken from source, not from a clean build.

## Still partial or unverified

- Post-processing effects in `horizon-graphics` (bloom, blur, CRT, glass, vignette, frame scaler) do not build yet.
- Deferred 2D renderer and path-traced 2D lighting (`DeferredRenderer2D`, `PathTracedLighting2D`) are not mapped; `horizon-lighting` covers CPU light, occluder and shadow queries plus a WebGPU pass.
- Secondary windows exist as `horizon::secondary`; behavior beyond what the examples use is unchecked.
- Windowing details from `Core/Windowing` (display settings, frame pacer, motion lease) are only covered in part by `EngineConfig`, `FramePacing` and `SceneCommands`.
- Process and platform helpers (`Core/Platform`, `Core/Processes` child processes, pseudo terminals) are not mapped beyond `horizon-terminal`.
- Diagnostics (`AllocationLog`, `FrameTrace`, `SlowRender`, `StartupTrace`) have no Rust equivalent.
- Localisation, asset finalizers and the C# `IAssetFactory` model are covered by `Localization`, `AssetCache` and `AssetScope` in shape only.
- No claim is made that C# tests (`Horizon.Tests`) have been ported or pass; testing is a separate pass after porting.
