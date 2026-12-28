//! Port of `Horizon.Testing/Host/TestCatalog.cs` and `Host/TestDefinition.cs`: every example and check the host
//! offers, simplest first, with the ids they are started by on the command line.
//!
//! Unimplemented cases and excluded renderer paths are tracked in docs/coverage/reference.md.

/// How far along an example is, which is the order the selector lists them in (C# `TestLevel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// A window, something drawn in it, something read off the keyboard. Day one.
    FirstSteps,
    /// What a game is put together from: maps, scenes, particles, physics, menus.
    MakingAGame,
    /// Lights, shadows and what goes over the finished picture.
    LightAndEffects,
    /// The lot in one scene, the way a game would have it.
    AllTogether,
    /// The guts, for when you want to know why something moves the way it does.
    UnderTheHood,
    /// Not examples. Scenes that drive themselves and say whether the engine still does what it did.
    Checks,
}

impl Level {
    pub const ALL: [Self; 6] = [
        Self::FirstSteps,
        Self::MakingAGame,
        Self::LightAndEffects,
        Self::AllTogether,
        Self::UnderTheHood,
        Self::Checks,
    ];

    /// What a level is called on screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::FirstSteps => "Getting Started",
            Self::MakingAGame => "Making a game",
            Self::LightAndEffects => "Light and effects",
            Self::AllTogether => "All together",
            Self::UnderTheHood => "Under the hood",
            Self::Checks => "Checks",
        }
    }

    /// What a level is about, in a line under its name.
    pub fn blurb(self) -> &'static str {
        match self {
            Self::FirstSteps => "A window, something drawn in it, something read off the keyboard.",
            Self::MakingAGame => "Maps, scenes, particles, physics and menus.",
            Self::LightAndEffects => {
                "Lamps, shadows, bounced light and the glass over the picture."
            }
            Self::AllTogether => "The lot in one scene, the way a game has it.",
            Self::UnderTheHood => "Why things move the way they do.",
            Self::Checks => {
                "Not lessons. They drive themselves and say whether the engine still works."
            }
        }
    }
}

/// Which scene an entry starts. The host builds it from this and the options, a fresh one every time, so leaving
/// an example throws its scene away and coming back to it starts from scratch (C# `TestDefinition.Create`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneKind {
    Village,
    Dungeon,
    Street,
    CheckApple,
    CheckDialogs,
    CheckMenus,
    CheckNewProject,
    CheckParts,
    Lighting,
    Post,
    Scale,
    Quickstart,
    Sprites,
    Shapes,
    Input,
    Camera,
    UiBasics,
    UiLayouts,
    UiControls,
    ToolViews,
    ChatViews,
    ToolCanvas,
    ToolCards,
    ToolStart,
    ToolTexts,
    ToolImages,
    ToolOverlay,
    ToolPanes,
    ToolDock,
    ToolRun,
    SceneView,
    Pads,
    Tracks,
    Tour,
    Hive,
    Town,
    Sparks,
    Skins,
    Touch,
    Shell,
    Terminals,
    Documents,
    CheckSurface,
    CheckScale,
    CheckQuality,
    CheckCrt,
    CheckMap,
    CheckPhysics,
    CheckParticles,
    CheckPipeline,
    CheckText,
    CheckSkins,
    Fluid,
    Pacing,
    CheckUi,
    CheckUiLayout,
    CheckUiControls,
    CheckUiNavigation,
}

/// One entry of the selector (C# `TestDefinition`).
#[derive(Clone, Copy, Debug)]
pub struct TestDef {
    /// What you pass on the command line to start straight in it, `gallery2d ui-controls`.
    pub id: &'static str,
    pub level: Level,
    /// What its row says.
    pub name: &'static str,
    /// A sentence or two about what there is to see, shown next to the list when it is picked.
    pub summary: &'static str,
    /// The parts of the engine it is about, by the names they go by in code, so they can be searched for.
    pub shows: &'static [&'static str],
    /// Where its Rust is, from `examples/gallery2d/`.
    pub source: &'static str,
    /// The C# file it is a port of, from `Horizon.Testing/`.
    pub cs_ref: &'static str,
    pub kind: SceneKind,
    /// The other names it answers to on the command line.
    pub aliases: &'static [&'static str],
    /// Why it cannot run on the platform this is built for, `None` when it can. Its row still shows in the
    /// selector and starting it puts up a screen that says why, so nothing quietly goes missing from the list.
    pub unsupported: Option<&'static str>,
    /// Where it comes in the list, counted from 1. The checks have no number, they are not a lesson.
    pub number: usize,
}

const NO_ALIASES: &[&str] = &[];

const fn entry(
    id: &'static str,
    level: Level,
    name: &'static str,
    summary: &'static str,
    shows: &'static [&'static str],
    source: &'static str,
    cs_ref: &'static str,
    kind: SceneKind,
    aliases: &'static [&'static str],
) -> TestDef {
    TestDef {
        id,
        level,
        name,
        summary,
        shows,
        source,
        cs_ref,
        kind,
        aliases,
        unsupported: None,
        number: 0,
    }
}

const TESTS: &[TestDef] = &[
    /* First steps */
    entry(
        "quickstart",
        Level::FirstSteps,
        "Quick start",
        "The least a scene can be. Scene2D hands over a world, a camera and a UI, and a few lines put a bouncing ball with a lamp on it in there.",
        &["Scene2D", "Scene2DApp", "Lighting2D", "Canvas"],
        "examples2d.rs",
        "Examples/FirstSteps/QuickStartExample.cs",
        SceneKind::Quickstart,
        NO_ALIASES,
    ),
    entry(
        "sprites",
        Level::FirstSteps,
        "Sprites and animation",
        "A blob off a sprite sheet with named animations, scenery out of an atlas, and every trick a sprite can do, flipping, tints, origins, the ready made tweens.",
        &[
            "Canvas::image",
            "SpriteSheet",
            "Atlas",
            "props.hor",
            "tween",
        ],
        "sprites.rs",
        "Examples/FirstSteps/SpritesExample.cs",
        SceneKind::Sprites,
        NO_ALIASES,
    ),
    entry(
        "shapes",
        Level::FirstSteps,
        "Editing",
        "Flat coloured shapes with no texture anywhere. Lines, boxes and discs in one draw call, debug overlays over bouncing balls and a bar graph.",
        &[
            "Canvas::rect",
            "Canvas::circle",
            "Canvas::line",
            "Canvas::triangle",
        ],
        "examples2d.rs",
        "Examples/FirstSteps/ShapesExample.cs",
        SceneKind::Shapes,
        &["primitives"],
    ),
    entry(
        "input",
        Level::FirstSteps,
        "Keyboard and mouse",
        "Keys that light up while they are held, a ring chasing the pointer through the world, click ripples, the wheel, and a log of what happened.",
        &[
            "InputState",
            "Key",
            "MouseButton",
            "Scene2DContext::screen_to_world",
        ],
        "examples2d.rs",
        "Examples/FirstSteps/KeyboardMouseExample.cs",
        SceneKind::Input,
        &["keyboard-mouse"],
    ),
    entry(
        "camera",
        Level::FirstSteps,
        "Cameras",
        "A camera chasing a little bloke round an island. Following, zooming, pixel snapping, hard cuts and a minimap through a camera of its own.",
        &[
            "Camera2D",
            "Camera2D::follow",
            "pixel snap",
            "Scene2DContext::world_to_screen",
        ],
        "examples2d.rs",
        "Examples/FirstSteps/CameraExample.cs",
        SceneKind::Camera,
        NO_ALIASES,
    ),
    entry(
        "entities",
        Level::FirstSteps,
        "Entities and threads",
        "Drag a hive, hatch bugs with Space and inspect its child entities as they expire.",
        &["World"],
        "workbench.rs",
        "Examples/FirstSteps/EntitiesExample.cs",
        SceneKind::Hive,
        NO_ALIASES,
    ),
    entry(
        "gamepads",
        Level::FirstSteps,
        "Gamepads",
        "Physical pads and a virtual WASD pad with J, K, L and chord bindings.",
        &["Gamepad"],
        "lessons.rs",
        "Examples/FirstSteps/GamepadExample.cs",
        SceneKind::Pads,
        NO_ALIASES,
    ),
    /* Making a game */
    entry(
        "ui",
        Level::MakingAGame,
        "A HUD and a panel",
        "Bars pinned to the corners of the screen, a panel out of a layout file and a panel built in code, side by side.",
        &[
            "Ui",
            "UiCompositor",
            "UiModule",
            "ProgressBar",
            "LayoutView",
        ],
        "examples2d.rs",
        "Examples/Game/UIBasicsExample.cs",
        SceneKind::UiBasics,
        NO_ALIASES,
    ),
    entry(
        "ui-layouts",
        Level::MakingAGame,
        "Menus out of layout files",
        "A whole menu screen that lives in a file, settings.layout.hor, with the game only saying what things do. Tabs, a grid filled from a template, a bobbing HUD group and right click menus.",
        &["UiLayout", "TabPanel", "Selector", "ContextMenu", "UiFit"],
        "ui_layouts.rs",
        "Examples/Game/UILayoutsExample.cs",
        SceneKind::UiLayouts,
        &["ui-screens", "ui-layout"],
    ),
    entry(
        "ui-controls",
        Level::MakingAGame,
        "Every control",
        "One of everything the UI has, a page at a time, out of gallery.layout.hor: dropdown, selector, slider, number box, colour picker, lists, text boxes, tooltips, dialogs and menus.",
        &[
            "Dropdown",
            "Slider",
            "NumericBox",
            "ColorPicker",
            "ListBox",
            "ScrollPanel",
            "TextBox",
            "Dialog",
        ],
        "ui_controls.rs",
        "Examples/Game/UIControlsExample.cs",
        SceneKind::UiControls,
        &["ui-navigation", "keyboard"],
    ),
    entry(
        "tool-views",
        Level::MakingAGame,
        "The views of a tool",
        "What an editor or a level tool is made of: a head with buttons, a field that filters, and a list of a hundred thousand names that is as quick as one of ten.",
        &["View", "ViewModel", "LineList", "LineSource", "Toolbar"],
        "tool_views.rs",
        "",
        SceneKind::ToolViews,
        &["ui-tools", "line-list"],
    ),
    entry(
        "chat-views",
        Level::MakingAGame,
        "A window for chats",
        "A list of chats in which some belong to others, messages with steps, tables and questions, a composer with choices, and cards of what others do.",
        &["ChatView", "ChatList", "ChatTranscript", "ChatComposer", "ChatSide", "ChatWork"],
        "chat_views.rs",
        "",
        SceneKind::ChatViews,
        &["chats", "chat-list", "composer"],
    ),
    entry(
        "tool-canvas",
        Level::MakingAGame,
        "A tool with a canvas",
        "A room that somebody furnishes: a canvas whose parts are chosen, moved and sized, with their list at one side and their values at the other.",
        &["Board", "BoardPage", "BoardLink", "View", "Details"],
        "tool_canvas.rs",
        "",
        SceneKind::ToolCanvas,
        &["board", "canvas-editor"],
    ),
    entry(
        "tool-cards",
        Level::MakingAGame,
        "Cards and forms of a tool",
        "What stands beside the views of a tool: the form to publish with, steps, a card that floats over a view, a color picker, and a view with nothing in it yet.",
        &["PublishForm", "StepsCard", "FloatingCard", "ColorPicker", "EmptyState"],
        "tool_cards.rs",
        "",
        SceneKind::ToolCards,
        &["publish-form", "empty-state"],
    ),
    entry(
        "tool-start",
        Level::MakingAGame,
        "The start page of a tool",
        "What a tool shows while nothing is open: what can be done, and cards for what somebody worked on last.",
        &["StartView", "StartPage", "StartCard"],
        "tool_start.rs",
        "",
        SceneKind::ToolStart,
        &["start-page", "recent-projects"],
    ),
    entry(
        "tool-texts",
        Level::MakingAGame,
        "Versions of a text",
        "Two versions of a text beside each other with a button for every change, and a merge of two changed ones that asks only for the values both sides changed.",
        &["CompareView", "CompareModel", "MergeView", "MergeModel"],
        "tool_texts.rs",
        "",
        SceneKind::ToolTexts,
        &["compare", "merge"],
    ),
    entry(
        "tool-images",
        Level::MakingAGame,
        "Images from close by",
        "A sky whose sun is forty times as bright as white, with an exposure and a tone map to look into it, and two versions of a small image with what changed.",
        &["ImageInspector", "ImagePairView", "HdrBuffer", "ImageView", "Zoom"],
        "tool_images.rs",
        "",
        SceneKind::ToolImages,
        &["image", "hdr", "compare"],
    ),
    entry(
        "tool-overlay",
        Level::MakingAGame,
        "Things to pull at",
        "A plan of a room. Its furniture is moved with arrows and corners, keeps to its neighbours and to a grid, and goes exactly as far as somebody types meanwhile.",
        &["Handles", "Pull", "Snap", "Editing", "FlatSight"],
        "tool_overlay.rs",
        "",
        SceneKind::ToolOverlay,
        &["overlay", "handles", "snap"],
    ),
    entry(
        "tool-panes",
        Level::MakingAGame,
        "Panes of an editor",
        "A night sky with a list of its stars, which is a control inside the one that draws the sky. A star is dragged from the list into the sky.",
        &["UiPane", "Panes", "View", "Landing"],
        "tool_panes.rs",
        "",
        SceneKind::ToolPanes,
        &["pane", "drag"],
    ),
    entry(
        "tool-dock",
        Level::MakingAGame,
        "The files of a game",
        "A hundred thousand files as cards with a search and a slider in the line of the pages, ten thousand places in a table, a sheet whose frames are taken with the pointer, a log that goes on while it is read, and the times of a frame.",
        &["View", "CardSource", "LineCell", "SpriteSheetView", "LogFeed", "TimeLanes"],
        "tool_dock.rs",
        "",
        SceneKind::ToolDock,
        &["cards", "table", "columns", "log", "profiler", "sprite sheet"],
    ),
    entry(
        "tool-run",
        Level::MakingAGame,
        "The parts of a debugger",
        "Tests with a reason below the one that failed, the values of a run over its code, why a value is what it is, and the time to drag back and forth.",
        &["CodeLayer", "ValueTip", "TimePanel", "TimeGraph", "ShareBar"],
        "tool_run.rs",
        "",
        SceneKind::ToolRun,
        &["debugger", "time-travel"],
    ),
    entry(
        "scene-view",
        Level::MakingAGame,
        "A viewport in 3D as a control",
        "A small yard to turn around and to zoom, with a map of it from above. A click marks what is under the pointer and says what it is.",
        &["SceneView", "Steering", "SecondaryView", "OwnLayer"],
        "scene_view.rs",
        "",
        SceneKind::SceneView,
        &["viewport", "3d"],
    ),
    entry(
        "tilemap",
        Level::MakingAGame,
        "Tile maps",
        "Pan the street with arrows, edit crates, toggle boxes with B or switch to the check map with M.",
        &["TileMap"],
        "workbench.rs",
        "Examples/Game/TileMapExample.cs",
        SceneKind::Town,
        NO_ALIASES,
    ),
    entry(
        "particles",
        Level::MakingAGame,
        "Particles",
        "Click for explosions or hold right for fountains. F pairs CPU and GPU bursts, G toggles gravity.",
        &["CpuParticleSimulator", "GpuParticleSimulator"],
        "workbench.rs",
        "Examples/Game/ParticleExample.cs",
        SceneKind::Sparks,
        NO_ALIASES,
    ),
    entry(
        "ui-skin",
        Level::MakingAGame,
        "Skins and themes",
        "Press S for another pack or T for the next theme. Select a sprite from the art picker.",
        &["Skin"],
        "workbench.rs",
        "Examples/Game/UISkinExample.cs",
        SceneKind::Skins,
        NO_ALIASES,
    ),
    entry(
        "touch-input",
        Level::MakingAGame,
        "Touch, mouse and keyboard",
        "Tap, drag, edit text and watch contacts and pressure.",
        &["InputState"],
        "workbench.rs",
        "Examples/Game/TouchInputExample.cs",
        SceneKind::Touch,
        NO_ALIASES,
    ),
    entry(
        "fluid",
        Level::MakingAGame,
        "Physics and fluid",
        "Pour water and sand into connected basins, drop a crate and send a shockwave through the rain.",
        &["PhysicsWorld", "FluidParticleGroup"],
        "fluid.rs",
        "Examples/Game/FluidExample.cs",
        SceneKind::Fluid,
        NO_ALIASES,
    ),
    entry(
        "tweens",
        Level::MakingAGame,
        "Tweens",
        "Follow ten eased markers and inspect sequence, delay and loop observations.",
        &["Tween"],
        "lessons.rs",
        "Examples/Game/TweenExample.cs",
        SceneKind::Tracks,
        NO_ALIASES,
    ),
    entry(
        "transitions",
        Level::MakingAGame,
        "Scenes and transitions",
        "Travel through Home, Night and Workshop with fades, blur, rot or hard cuts.",
        &["Transition2D"],
        "lessons.rs",
        "Examples/Game/TransitionsExample.cs",
        SceneKind::Tour,
        NO_ALIASES,
    ),
    entry(
        "lighting",
        Level::LightAndEffects,
        "Lighting",
        "Pin lights in the cellar and fire flashes.",
        &["TileMapComponent", "Presentation2D"],
        "worlds.rs",
        "Examples/Lighting/LightingExample.cs",
        SceneKind::Lighting,
        NO_ALIASES,
    ),
    entry(
        "post",
        Level::LightAndEffects,
        "Post-processing",
        "Pan across the street with blur, warp and a CRT.",
        &["TileMapComponent", "Presentation2D"],
        "worlds.rs",
        "Examples/Lighting/PostProcessExample.cs",
        SceneKind::Post,
        NO_ALIASES,
    ),
    entry(
        "render-scale",
        Level::LightAndEffects,
        "Render Scale",
        "Change the world resolution under native UI.",
        &["TileMapComponent", "Presentation2D"],
        "worlds.rs",
        "Checks/RenderScaleCheck.cs",
        SceneKind::Scale,
        NO_ALIASES,
    ),
    entry(
        "town",
        Level::AllTogether,
        "A night in town",
        "Walk and jump through the street with a lantern, rain, signs and shelter.",
        &["TileMapComponent", "CharacterController2D", "Lighting2D"],
        "town.rs",
        "Examples/Showcase/TownExample.cs",
        SceneKind::Street,
        NO_ALIASES,
    ),
    entry(
        "dungeon",
        Level::AllTogether,
        "Down in the dark",
        "Find three crystals and open the gate with your lantern and sparks.",
        &["PhysicsWorld2D", "SceneSpec", "Light2D"],
        "dungeon.rs",
        "Examples/Showcase/DungeonExample.cs",
        SceneKind::Dungeon,
        NO_ALIASES,
    ),
    entry(
        "village",
        Level::AllTogether,
        "A day in the village",
        "Walk through doors, talk to villagers and watch the sky change.",
        &["TileMapRooms", "TileMapPathfinder", "Lighting2D"],
        "village.rs",
        "Examples/Showcase/VillageExample.cs",
        SceneKind::Village,
        NO_ALIASES,
    ),
    /* Under the hood */
    entry(
        "pacing",
        Level::UnderTheHood,
        "Frame pacing",
        "Sprite loads and scrolling at a requested frame pacing, with the cost of every frame on screen.",
        &[
            "FramePacing",
            "Scene2DContext::request_redraw",
            "aseprite",
            "FixedStepAccumulator",
        ],
        "pacing.rs",
        "Examples/Internals/PacingExample.cs",
        SceneKind::Pacing,
        NO_ALIASES,
    ),
    entry(
        "terminal",
        Level::UnderTheHood,
        "A terminal",
        "Use the native shell or the browser HIDL interpreter in a VT pane.",
        &["TerminalWidget"],
        "workbench.rs",
        "Examples/Internals/TerminalExample.cs",
        SceneKind::Shell,
        NO_ALIASES,
    ),
    entry(
        "terminals",
        Level::UnderTheHood,
        "Terminals in tabs",
        "Commands that passed, failed and run, split panes and the row of tabs that says how each terminal stands. F4 changes between dark and light.",
        &["TerminalTabs", "TerminalSplits", "TerminalWidget"],
        "terminals.rs",
        "",
        SceneKind::Terminals,
        NO_ALIASES,
    ),
    entry(
        "documents",
        Level::UnderTheHood,
        "A workbench for documents",
        "Panels at the side and below, and texts in one group of tabs or in two. Pull a tab to the right half for a second group. F4 changes between dark and light, F5 puts the frame of a window around it.",
        &["Workbench", "WindowFrame", "DockHost", "TabStripView", "CodeEditor"],
        "documents.rs",
        "",
        SceneKind::Documents,
        NO_ALIASES,
    ),
    /* Checks */
    entry(
        "check-crt-resolution",
        Level::Checks,
        "CRT resolution",
        "Compare resolved and undersampled scanlines with and without warp.",
        &["capture_pixels", "Presentation2D"],
        "pictures.rs",
        "Checks/RenderScaleQualityCheck.Crt.cs",
        SceneKind::CheckCrt,
        NO_ALIASES,
    ),
    entry(
        "check-render-scale-quality",
        Level::Checks,
        "Render scale quality",
        "Measure brightness, UI stability and scene detail in window readbacks.",
        &["capture_pixels", "Presentation2D"],
        "pictures.rs",
        "Checks/RenderScaleQualityCheck.cs",
        SceneKind::CheckQuality,
        NO_ALIASES,
    ),
    entry(
        "check-render-scale",
        Level::Checks,
        "Render Scale",
        "Cycle native, CAS, nearest, bilinear and automatic scene scales.",
        &["capture_pixels", "Presentation2D"],
        "pictures.rs",
        "Checks/RenderScaleCheck.cs",
        SceneKind::CheckScale,
        NO_ALIASES,
    ),
    entry(
        "check-ui-dialogs",
        Level::Checks,
        "Dialogs",
        "Questions: one with something to save, one that can't be undone, a command that would run, and more than there is room for.",
        &["Dialog", "DialogChoice"],
        "checks/ui_dialogs.rs",
        "",
        SceneKind::CheckDialogs,
        NO_ALIASES,
    ),
    entry(
        "check-ui-menus",
        Level::Checks,
        "Menus",
        "A menu bar, a narrow one and the menu of a right click with every state of a row, by keyboard alone and with the pointer.",
        &["MenuBar", "ContextMenu", "MenuEntries"],
        "checks/ui_menus.rs",
        "",
        SceneKind::CheckMenus,
        NO_ALIASES,
    ),
    entry(
        "check-ui-new-project",
        Level::Checks,
        "New Project",
        "The window for a new project: languages, what to make of one, a tool that isn't there, a folder that is taken, a download, how far it is and that it didn't work.",
        &["ProjectForm", "ProjectLanguage", "ProjectType"],
        "checks/ui_new_project.rs",
        "",
        SceneKind::CheckNewProject,
        NO_ALIASES,
    ),
    entry(
        "check-ui-parts",
        Level::Checks,
        "UI parts",
        "Resize a panel over a button, format numbers and resize graph history.",
        &["Readout", "Graph", "SegmentBar"],
        "checks/ui_parts.rs",
        "Checks/UIPartsCheck.cs",
        SceneKind::CheckParts,
        NO_ALIASES,
    ),
    entry(
        "check-ui-apple",
        Level::Checks,
        "Springs, drawers and sheets",
        "Reverse a drawer mid-slide, open a sheet and watch a shake settle.",
        &["UISpring", "Dialog"],
        "checks/apple.rs",
        "Checks/AppleUiCheck.cs",
        SceneKind::CheckApple,
        NO_ALIASES,
    ),
    entry(
        "check-surface",
        Level::Checks,
        "Surface",
        "Detach, resize and reattach three times, reading the window and offscreen target.",
        &["capture_pixels", "SurfaceCommand"],
        "surface.rs",
        "Checks/SurfaceCheck.cs",
        SceneKind::CheckSurface,
        NO_ALIASES,
    ),
    entry(
        "check-tilemap",
        Level::Checks,
        "Tile maps",
        "Read the town, endless and slanted Tiled fixtures and check layer and tile behavior.",
        &["TileMap"],
        "probes.rs",
        "Checks/TileMapChecks.cs",
        SceneKind::CheckMap,
        NO_ALIASES,
    ),
    entry(
        "check-physics",
        Level::Checks,
        "Physics",
        "Drop a body, let it settle and throw it with an impulse.",
        &["PhysicsWorld"],
        "physics.rs",
        "Checks/PhysicsCheck.cs",
        SceneKind::CheckPhysics,
        NO_ALIASES,
    ),
    entry(
        "check-particles",
        Level::Checks,
        "Particles",
        "Verify CPU spawn and capacity, GPU burst counts and expiry.",
        &["CpuParticleSimulator", "GpuParticleSimulator"],
        "gpu.rs",
        "Checks/ParticlesCheck.cs",
        SceneKind::CheckParticles,
        NO_ALIASES,
    ),
    entry(
        "check-render-pipeline-2d",
        Level::Checks,
        "2D render paths",
        "Compare fast and lit window images and verify path selection.",
        &["RenderPipeline2D"],
        "pictures.rs",
        "Checks/RenderPipeline2DCheck.cs",
        SceneKind::CheckPipeline,
        NO_ALIASES,
    ),
    entry(
        "check-ui-text",
        Level::Checks,
        "Styled text and markdown",
        "Check tags, headings, bullets, selection and link hit testing.",
        &["RichText"],
        "checks/ui_text.rs",
        "Checks/UITextCheck.cs",
        SceneKind::CheckText,
        NO_ALIASES,
    ),
    entry(
        "check-ui-skins",
        Level::Checks,
        "Skins and themes",
        "Load skin packs and their themes, check art and click the same button in each.",
        &["Skin"],
        "checks/ui_skins.rs",
        "Checks/UISkinsCheck.cs",
        SceneKind::CheckSkins,
        NO_ALIASES,
    ),
    entry(
        "check-ui",
        Level::Checks,
        "UI, the basics",
        "A HUD, a panel built by a layout script and a panel built in code, with a scripted pointer working through the controls: clicks, a press dragged off a button, a slider, a toggle, a disabled button and a scaled module.",
        &["Ui", "UiCompositor", "load_layout", "Script"],
        "checks/ui_basics.rs",
        "Checks/UIBasicsCheck.cs",
        SceneKind::CheckUi,
        &["ui-selftest"],
    ),
    entry(
        "check-ui-layout",
        Level::Checks,
        "UI, layout",
        "A grid, a scroll panel, a number box and a selector, scaling the whole UI, and a layout file with a template filled in, failing and loaded twice.",
        &[
            "Layout::Grid",
            "ScrollPanel",
            "UiLayout::populate",
            "UiCompositor::scale",
        ],
        "checks/ui_layout.rs",
        "Checks/UILayoutCheck.cs",
        SceneKind::CheckUiLayout,
        &["ui-layout-selftest"],
    ),
    entry(
        "check-ui-controls",
        Level::Checks,
        "UI, controls",
        "Every control of the gallery driven by a scripted pointer and keyboard: dropdowns, sliders, lists, text boxes, colour picker, dialogs, menus and tooltips.",
        &[
            "Dropdown",
            "Slider",
            "ListBox",
            "TextBox",
            "ColorPicker",
            "Dialog",
            "ContextMenu",
        ],
        "checks/ui_controls_check.rs",
        "Checks/UIControlsCheck.cs",
        SceneKind::CheckUiControls,
        &["ui-controls-selftest"],
    ),
    entry(
        "check-ui-navigation",
        Level::Checks,
        "UI, navigation",
        "Walking the controls with the keyboard: tab order, arrows by where the controls are, activating, leaving a text box, and what a modal dialog keeps focus on.",
        &[
            "FocusNavigator",
            "NavDirection",
            "Ui::focus_next",
            "Ui::set_modal",
        ],
        "checks/ui_navigation.rs",
        "Checks/UINavigationCheck.cs",
        SceneKind::CheckUiNavigation,
        &["ui-navigation-selftest"],
    ),
];

/// Every entry, numbered in the order they are written down, the checks aside.
pub fn tests() -> Vec<TestDef> {
    let mut number = 0;
    TESTS
        .iter()
        .map(|test| {
            let mut test = *test;
            if test.level != Level::Checks {
                number += 1;
                test.number = number;
            }
            test
        })
        .collect()
}

/// Finds an example by its id, or by one of the ids it also goes by, whatever the case.
pub fn find(tests: &[TestDef], id: &str) -> Option<usize> {
    tests
        .iter()
        .position(|t| t.id.eq_ignore_ascii_case(id))
        .or_else(|| {
            tests
                .iter()
                .position(|t| t.aliases.iter().any(|a| a.eq_ignore_ascii_case(id)))
        })
}

/// The checks that can run here, the ones a run of every check goes through.
pub fn runnable_checks(tests: &[TestDef]) -> Vec<usize> {
    tests
        .iter()
        .enumerate()
        .filter(|(_, t)| t.level == Level::Checks && t.unsupported.is_none())
        .map(|(i, _)| i)
        .collect()
}

/// How to start an entry straight away, for the details beside the list.
pub fn how_to_start(id: &str) -> String {
    format!("cargo run --example gallery2d -- --scene {id}")
}
