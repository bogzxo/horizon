# Change log

What a game or a program has to change when it takes a new version of the engine.

## Release 5.2.2, 31 December 2026

### New

- `horizon_core::allow_many_open_files()` raises the limit of open files on macOS and Linux, up to 10,240. `horizon-player` calls it when it starts. A program of your own calls it before it opens anything.

### Fixed

- A cooked model is freed when nothing uses it any more, and its open file with it. Before, every publish kept the files of all its models open until the program ended.
- Models no longer keep a file open each. On macOS and Linux the 128 files that were read last stay open, on Windows up to 4,096, and all models of a pack read through one file.

## Release 5.2, 31 December 2026

### What a game or a program has to change

- **`.groom` files have version 2.** Each strand names three guides, and a file can hold a changed style. Files of version 1 are refused, and the figure shows its hair cards; make them again with `make_groom.py`. In Rust, `Groom::guides` is now `Groom::follows`, and `Hair` has a `style`.
- **The fields of `Material3D` are in groups:** `maps`, `emission`, `coat`, `glass` and the new ones below. `tile_size` in meters replaces `triplanar`.
- **`Fence3D` is now `PathMesh3D`**, and `FenceSide3D` is `PathSide3D`. Scenes with the old name are refused, and Convert All in Project doesn't rename it. The fields keep their names.
- **Painted edits of a `Landscape3D` have a new format.** Files of 5.1 are named in a warning and not loaded.
- **`SecondaryWindowRegistry` and `DesktopServices::refresh_monitors_in_loop` take a `WindowLoop`** in place of winit's `ActiveEventLoop`. `WindowLoop::here(events)` makes one.

### New

- **3D debug drawing.** A `DebugDraw3D` world resource displays colored triangles and lines after tone mapping. It keeps drawings on the GPU, supports temporary lines, and can hide or fade the parts behind scene geometry.
- **Horizon UI** supports labels anchored to scene points and lists whose height is limited to a given number of rows.
- **Fixed-update catch-up has a time budget.** Set `fixed_update_budget_share` in `project.hor` to the portion of the frame interval available for fixed ticks. The default is 50 percent. If the budget runs out, the game drops the remaining catch-up ticks and simulation runs slower than real time. The default also applies to existing projects. Set it to 0 to disable the budget.
- **Paths carry roads, curved models, and tubes.** `Road3D::surface` gives the road a mesh and connects crossing roads at junctions. `PathMesh3D::fit` can bend a static model around corners. `Tube3D` makes cables, ropes and pipes. Scene streaming counts the extent of the path's control points.
- **Hair follows its guides.** `HairStyle` holds where the guides of a groom are now, the length of each, density, clumps, waves and frizz per guide, partings and hair ties. Strands move once per change, so hair with a style costs as much per frame as hair without. A parting turns the guides away from a line on the scalp, and a hair tie gathers the guides near it.
- **Materials come from files.** `Materials3D` holds the `.material.hor` files of a project, and `Material3D::material` names one. Fields that are set in the component override those of the file.
- **More of a surface.** `Material3D` has height maps with parallax, detail textures, a second material as a layer, fabric with weave, uneven yarn and fuzz, sheer fabric, skin and brushed metal. Occlusion, roughness and metallic can be textures of their own.
- **Materials wear.** `MaterialWear3D` is a list of effects: scratches, scuffs, worn edges, creases, cracks, stains, dust, rust and peeling paint, each with three presets. They are baked into three textures that repeat, so any number of effects costs one read of each. `amount` says how worn an object is and changes no texture.
- **Moss, lichen and ivy grow on models.** A `Growth3D` beside a `Mesh3D` covers walls, tops and undersides with the material of a file, and places plants where the cover is dense. With `climbs`, the plants follow the surface up from their `roots`. Glass, leaves, the ground and unlit materials stay bare. Imported slots and materials with name words beginning or ending in `door` or `glass` also stay bare. `Indoor` and `outdoor` are ordinary names. The model file is not changed. An editor paints more or less of it with `Growths3D::paint` and stores the result with `GrowthFile3D`.
- **Editors can show materials and clothes.** `Materials3D::fields` gives each field of a material file with its value, the value of its base and whether the file sets it, and `hidl::documents::set_preset_field` changes or removes one in the text. `ThumbnailScene::of_garment` and `of_material` draw thumbnails without the GPU. `Extractor3D::garment_at` says which garment a pick hit.
- **Figures wear clothes.** A `Garment3D` beside the `Mesh3D` and `Animator3D` of a figure draws a model that follows the bones of the figure by their names. A `.garment.hor` file names the model, the slot, the material and how much the garment holds the soft motion of the body. `components3d::wear` and `take_off` change the clothes while a game runs, and scripts do so with an `Outfit3D`.
- **Games can use full screen from project and script.** `fullscreen: true` in `project.hor` starts a game in full screen, and `set_fullscreen(on)` and `is_fullscreen()` switch and read it while the game runs. In Rust, `SceneCommands::is_fullscreen` returns the state of the window, whoever changed it, and `TickInput::fullscreen` gives it to the scripts of a tick.
- **Hair can be combed and cut.** `hair3d::HairEdit` opens a groom with its model and takes strokes of a brush (`Comb`, `Smooth`, `Cut`, `Grow`, `Thicken`, `ThinOut`, `Clump`, `Wave`, `Frizz`), with mirroring, picking, Undo and the finished `.groom` file. Hair keeps its length and stays out of the head. The normals and the light between the strands are calculated in the background after each stroke. It needs no window, so scripts and agents use it too.
- **One figure can have hair of its own.** The resource `HairStyles3D` gives a figure another style than its file, for example after a haircut in the game.
- **Paths can have sharp corners.** `corners: sharp` in a `Path3D` joins its points with straight lines.
- **Games can run on three threads on Windows and Linux.** With `HORIZON_THREADS=3`, `horizon-player` uses one thread each for the window, the simulation and the renderer. The window responds while a scene loads, and the game keeps running while the window is dragged or resized. Without `simulate_ahead`, simulation and rendering still take turns. Games in Rust use `on_game_thread` in place of `GameEngine::run`. With `2`, the renderer stays with the simulation. The player defaults to one thread.
- **Buildings come from floor plans.** A `FloorPlan3D` uses a sharp closed path, interior walls and child openings. It produces rooms, floor slabs and a roof, as well as collision.
- **Blocks keep editable polygon faces.** A `BlockMesh3D` draws the corners and faces in its shape file. Plans and edited blocks cook for publishing and can be used with `Breakable3D`.
- **Regions can be cut out of models.** A `Cut3D` removes a sphere, box or stroke from the model or block of its entity. The edge can follow the courses of a brick wall. The result is stored as a model, so a cut costs nothing in the game.
- **Ruins.** A `Ruin3D` holds the recipe with which an editor damages a building. The result is stored in files too.
- **Terrain has edit layers.** Up to eight `TerrainEditLayer3D` hold height differences on top of the sculpted terrain, each with a strength. Scripts can switch them on and off. Terrain also has thermal erosion and reads and writes heights as EXR.
- **Sounds for areas.** `AudioArea3D` plays a sound within a box or an ellipsoid, with a fade and reverb.
- **Soft motion can be switched off.** `soft_motion` in `project.hor` sets it for all animated characters, and the graphics settings of a game change it while it runs. The default is on.
- **Shape keys of glTF models.** The clips of a model move its shape keys, and a script sets a weight with `set_shape_weight`. A scene can't store a weight yet. A model can have up to 128 shape keys. If they can't be used, it is imported without them, and a warning names the reason.

### Faster

- **Shadows:** a part of a shadow map in which something moves keeps the depth of what stands still. Before, everything in it was drawn again.
- **Loading:** a scene shows its first frame before all of its models are loaded, and a covered window draws less.
- **Animated characters:** parts of a character that aren't visible are left out, and distant parts are drawn with less detail. Models with bones are cooked again once.

### Fixed

- Rain that the wind carries no longer falls inside houses.
- A lamp in front of a window no longer draws a white bar across the glass.
- A lamp no longer shines through its own housing for a frame when many things move at once.
- In films, a frame that has to be drawn again no longer changes its edges or loses its motion blur.
- When many things break at once, the oldest dust fades out. Before, it vanished between two frames.
- A breakable model no longer disappears for a moment when it breaks before its details are loaded.

## Release 5.1.1, 30 December 2026

- Films wait until light probes and shader pipelines are ready, however long that takes, as long as they make progress.
- Strand hair is there from the first frame of a film or game. Figures that enter a film later load their hair before the next frame. Before, a game could wait 10 seconds longer on the loading screen and then show hair cards.

## Release 5.1, 30 December 2026

### What a game or a program has to change

- **Passes and hooks of the 2D pipeline are `Send`,** because the renderer can have a thread of its own: `PostPass2D`, `BeforeResolveHook`, `ParticleRenderHook2D` and what `add_graphics_effect` takes. State they share with the game goes into an `Arc` in place of an `Rc`.
- **Characters have secondary motion by default.** Every `Mesh3D` with an `Animator3D` and a known skeleton moves a little beyond its clips. A `SoftMotion3D` with `amount: 0` turns it off.
- **New lakes and rivers look like the water of the generated landscape.** Without values of their own `Water3D` and `River3D` have `visibility: 1.25` and `color: (0.063, 0.103, 0.089, 1)`, where they had 5 and 3 meters and a light turquoise. A scene that wants the clear turquoise water back writes `color: (0.19, 0.44, 0.41, 1)` and its `visibility`.

### New

- **A game can simulate the next frame while the last one is rendered.** `EngineConfig::simulate_ahead`, or `simulate_ahead: true` in `project.hor`, moves the renderer of a game on Windows and Linux to a thread of its own. This can raise the frame rate of games limited by the CPU, as a frame then takes as long as the longer of the two parts. What the player does shows up to one frame later. `SceneCommands::set_simulate_ahead` switches it off and on while the game runs. On macOS the renderer has its own thread already, and the setting decides whether the simulation waits for it. The default is `false`, and nothing changes for a game without it.
- **Rivers in every scene show their current.** Bands of ripples travel down a `River3D` as fast as its water, slower at the banks and around bends, where only rivers of the generated landscape had them. The edges of sunlight and of reflections on water are smoother in every scene as well.
- **Large 3D scenes are loaded in cells.** A scene wider than 1,024 m loads the cells of 128 m around the camera, and each cell further away is one merged mesh. Whatever moves, runs a script or is named by one stays loaded. `loading: always` and `loading: near` on an entity decide it by hand, and a `Streaming3D` sets the distance. `await world.load_around(place)` loads a place before something goes there.
- **A scene can contain other scenes.** `Area3D area { scene: "scenes/Harbor.scene.hor" }` on an entity at the root of a scene puts the entities of that file below it. The file still opens and plays alone.
- **Models can be cooked before a scene shows them.** `CookService::cook_ahead` takes a list, such as the one of `scene3d::wanted_ahead`, and works on it with at most half of the cores. A scene that needs a model goes first. The colliders of models with more than 2,048 triangles are kept beside the cooked model, so they are computed once.
- **Roads and fences follow a path.** `Road3D` levels and paints every `Terrain3D` below the `Path3D` of its entity, and `Fence3D` repeats a model along one. The sculpted terrain itself stays as it is, so the ground is as before without them.
- **Terrains have openings.** `TerrainHole3D` takes the ground and its collisions away in a rectangle or a disc. `Heights::set_holes` does the same for whoever makes a terrain by hand, and `Heights::is_hole` asks for one.
- **A layer of a terrain lies between two heights** with `altitude_min` and `altitude_max`, as it does from a slope on with `slope_min`.
- **`terrain` has landforms, steps, rain and height maps.** `Heights::stamp` adds a mountain, ridge, plateau, crater or dunes, `Shape::Terrace` and `Shape::Erode` make steps and valleys, and `HeightMap` reads and writes PNG and raw files with 16 bits.
- **`scatter` finds places for many things at once,** in an area, along a line, around a point or on a shore, and says why it left some out. `Scatter3D` keeps the recipe in a scene.
- **`Shores3D` has the waters of a world as numbers:** the edge of each lake and river, the height of the surface and the ground below it.
- **`Metrics::cells` says how much of a large scene is loaded,** with the memory and the time it takes.
- **Imported models break, open and flat ones included.** `Breakable3D::repair` welds a model, closes its holes and gives flat parts a `thickness`, `pattern` and `center` choose where the cuts go, `anchored` keeps chunks in place and `lifetime` removes loose ones. Models are cut on all worker threads, without a limit of triangles. `assets3d::bake_chunks` writes the chunks to a GLB file that `baked` loads, and `assets3d::bake_rubble` writes them as they lie as one static mesh. Chunks that hardly move come to rest within seconds.
- **`mesh3d::export::glb`** writes a mesh with its materials, images and joints as a GLB file.
- **A mesh can cast a shadow without being drawn.** `Mesh3D::cast_shadows` is a `CastShadows3D` in place of a `bool`: `On`, `Off` or `Only`. With `Only`, cameras, reflections and light probes leave it out, as the body of a first-person player needs it. An instance of the renderer that is hidden has to clear `INSTANCE_NO_SHADOW` along with `INSTANCE_VISIBLE`.
- **Figures have strands of hair.** `Hair3D hair { groom: "models/figure.groom" }` beside the `Mesh3D` and `Animator3D` of a figure draws up to 30,000 strands in place of its hair cards, with the qualities `cinematic`, `quality` and `balanced` and up to about 30 m from the camera. The strands follow the bones of the head and the ponytail. `color`, `tip_color`, `gloss`, `density`, `length`, `thickness`, `tip_thickness`, `clumping`, `wave`, `wave_length`, `frizz`, `root_darkness` and `variation` set how they look, and `fringe`, `crown`, `sides`, `nape` and `tail` have a `density` and a `length` of their own. All of them can change while the game runs. `color` is the color of the finished hair in white light. The hair cards and the hair painted on the scalp take it too. Strands move with the wind of the scene. `render3d::hair::Groom` reads and writes `.groom` files. `performance` and browsers keep the cards.
- **Characters have secondary motion.** They lean into starts and stops, bend their knees on landing and breathe, and soft tissue, hair and skirts move along. `SoftMotion3D` sets how much, for the whole figure and for each part.
- **Games on macOS:** the pointer is locked for a camera that follows the mouse, the audio system is started, and a game can use full screen, minimize, maximize and gamepads with rumble.
- **Fog in one place.** `FogVolume3D` is a box or a sphere of fog that the sun, lamps and shadows light like the fog of the scene. `fog.shafts` of the `Environment3D` sets the strength of light shafts, from 0 to 2.
- **A landscape from a seed.** `Landscape3D` generates hills, rivers, forest and meadows and loads them in cells around the camera. Its biome is a prefab with a `TreeStand3D` for each group of trees, a `GroundCover3D` for each plant or stone, and one `Terrain3D` with its layers.
- **`horizon_ui::region_map::RegionMap`** shows land in regions from above, such as the cells of a scene, and says which region was pressed and which rectangle was drawn. It is behind the feature `tool-controls`.
- **Several programs in one debug session.** `DebugSession::start_together` starts each `BesideProgram` with a debugger of its own next to the first one, and `launch_beside` adds one later. All threads, breakpoints and output are in the one session.
- **A debugger that already listens.** If the only argument of an adapter is `ADAPTER_LISTENS` with a port, the session connects to that port and starts no process. The debugger inside the Java language server works this way.
- Paths with a drive go to the debugger with backslashes, so breakpoints of netcoredbg hold however the folder was opened. Delve has as long as it needs to build the program.
- `LaunchOptions` can hold `request`, so a session can attach to a program instead of starting it.
- `LanguageServer::has_loaded` says whether a server such as the Eclipse JDT Language Server has read its projects.
- `TerminalTabs::set_on_line` and `ProblemReader::set_on_line` give a program each line that is written in a terminal.

### Fixed

- **Textures and models get their full detail while the camera stands still.** Before, some stayed blurred or coarse until the camera moved.
- **A model that breaks stays whole on screen until its chunks can be drawn.** Before, it could be missing for a moment.

## Release 18

### What a game or a program has to change

- **The controls have a new look, and it comes from one table.** `horizon_ui::look` holds the sizes of text, distances, corners, heights, icons and times of motion, and `Theme` has methods for colors by what they are for, such as `card()`, `quiet()`, `chosen()` and `go()`. Text of a control is 14 pixels high where it was about 12, so look once at places that were tight. A layout in HIDL needs no other names.
- **`Button` has one look at a time, a `Variant`.** `button.primary = true` is `button.set_variant(Variant::Primary)`, `set_danger` and `set_flat` are `Variant::Danger` and `Variant::Ghost`, and `ButtonVariant` is called `look::Variant`. A button with nothing but an icon is `Button::icon_tool`. It gives a little under a press only with `set_animated(true)`.
- **`Select`, `MotionButton`, `PaneHeader` and `Keycaps` are gone.** `Dropdown` is the list that opens, a `Button` with `set_animated` the one that moves, `look::parts::head` draws the head of a panel, and `Keycap` and `look::parts::keys` draw keys.
- **Notices are in `horizon_ui::notices`.** `NotificationFeed` moved there from `work_cards`, and the `text` and `detail` of a card are now `words`, with a title, a place and a reason. `ToastStack` did the same with less and is gone. `CodePreview` is in `horizon_ui::code_preview`, `WorkCards` and `ListBoxView`, which nothing used, are gone.
- **The skin Flat no longer says how round, high and wide things are.** Those come from the table, and its usual text is 14 pixels high in place of 12. A theme or a skin made from it that says `corner_radius`, `row_height` and so on is followed as before.
- **`Theme` lost names that said how a color looks and not what it is for.** `floating()` is `popup()`, `raised()` is `filled()`, `sunken()` is `field()`, `ground()` is `window()`, `hairline()` is `line()`, `accent_tint()` and `accent_text()` are `chosen()` and `chosen_ink()`, `readable_muted()`, `text_dim()` and `text_faint()` are `quiet()`, and `axis_x()` is `axis(0)`. `paint_elevation` is `look::parts::lifted`, and `type_scale()` is `look::text`.
- **There is one `ContextMenu`,** with the submenus, the keys and the wheel of the menu bar. `open_at` takes a `Vec2`, and `open_beside` opens it beneath a place, or above it where there is no room.
- **`Splitter` is the line between two panes, and nothing else.** `Splitter::new(axis, ratio)` in place of a splitter with a `handle_thickness`. It lies over both panes and leaves them the pointer, `first_rect` and `second_rect` say where they are, and `Action::Changed` that the line was moved.
- **`Breadcrumbs` is in `horizon_ui::controls`** and no longer in `layout_script`. `compositor.breadcrumbs` in a layout stays as it is.
- **`ArtPicker` shows `lists::Card`s** in place of `ArtEntry`. `set_entries`, `entries` and `filtered_indices` are `set_cards`, `cards` and `shown`, and `selected_entry` is `chosen`. The arrow keys choose as they go, said with `Action::Changed`.
- **`TextBox::search(hint)`** is a field to search in, in place of `with_clear_on_escape`.
- **`PtyTerminalProcess::spawn`, `TerminalWidget::spawn_process` and `LanguageServer::start` return at once** and give no `Result` any more, since a thread of their own starts the program. A terminal whose program can't be started says so on its screen, with `ACTION_TRANSPORT_ERROR`, and ends with `host::NOT_STARTED`. A language server says it with `failure()`.
- **`CommandPalette` is in `horizon_ui::palette`** and no longer in `menus`. It is made from `Choice`s as before, says `Submitted` with the id of the row that was taken and `Selected` with the row somebody went to. `ChooserState` is gone, and `query`, `rows` and `chosen` of the palette say what it held.
- **The minimap of a terminal is off until somebody switches it on,** in `TerminalSettings` as well. Its columns are kept free from the start then, so the terminal no longer gets another size when the minimap comes up after two screens.
- `terminal_widget::DIVIDER` is 1 pixel in place of 4. The line between two panes can still be taken 3 pixels to each side of it. The pane that has the keyboard has no frame any more, its caret shows it.
- `TerminalPalette::from_theme` takes the ground of the window and the colors that the theme has for good, bad, waiting and code, so a terminal is no lighter than the text beside it.
- The cross of a tab in a `TabStrip` says `Action::Custom("tab-closed:<index>")`, as closing it with the keyboard does, in place of `Action::Changed`.
- `SettingsTexts` lost the words of the two filters above the list, which are gone. `differs_one`, `differs_many`, `section_one` and `section_many` are what the head of a section says.
- The ink on the accent is the one the theme writes where it reads, else white or nearly black, whichever reads better. On a middle blue that is now the dark one.
- **`ImageView` and `ImageFit` are in `horizon_ui::image_view`,** and the zoom of an image is a value of its own. `interactive`, `min_zoom`, `max_zoom` and `pan` are gone. `ImageView::with_zoom()` makes an image one to look at closely, and `set_image` takes the place of the field `image`.
- **`icon_frame` is in `horizon::graphics`** and no longer in `horizon::desktop`.
- **`LoadingScreen::color` and `image` are `None` unless a game sets them,** and then the screen shows the mark of Horizon. `color` is an `Option<Color>`. `show_progress`, `ScreenProgress` and `DEFAULT_IMAGE` are gone, the progress is always there.
- **The engine ships one skin, Flat, in eight themes.** The skins with art and their two bitmap fonts are gone. A game that wants a skin with art brings its own. `Horizon.Testing/Assets/examples/skins/blocks` is a small one to look at, and its `sprites.hor` explains everything a sheet can say.
- For programs in Rust, `SkinPicker::with_default_presets` offers Flat alone. Give `SkinPicker::new` the skins of your game.

### New

- **A loading screen with the mark of Horizon,** a sun that rises over water as far as the loading is, with the name of the game and what is being done, such as "Compiling shaders, 34 of 112". It is there while a 3D scene waits for its first whole frame, in a published game, at F5 and in the viewport of Hex, and fades out over that frame. The progress never goes back, and the times of the last start make that of the next one more even. A game can have its own image or color in place of it, or none, with `loading_image`, `loading_color` and `loading_screen: false` in `project.hor`. The mark, its script and its numbers are in `mark/`.
- **3D scenes no longer end the program on Linux where Mesa draws on the CPU.** The player and `horizon-app` limit its vectors to 128 bits and leave out the optimizer of LLVM, unless `LP_NATIVE_VECTOR_WIDTH` or `GALLIVM_PERF` is set, and draw without mesh shaders there. A program of your own calls `graphics::cpu_vulkan::limit_vector_width()` in the first line of `main`, before it starts a thread.
- **`PlatformDialogs::begin_request` shows a file dialog without stopping the window.** On Windows and macOS the answer is in the slot when it returns. On Linux the dialog runs beside the window, the answer comes later, and the `wake` that was given is called then. A provider of your own says with `keeps_window_alive` which of the two it is. `PlatformDialogOutcome::Unavailable` is the answer of a Linux without xdg-desktop-portal and zenity.
- **A game can talk to a server over web sockets**, with `ws.connect` in its scripts. The part for it is in every published game and makes the player 2.3 MB larger. Only `uses: [net]` in `project.hor` opens it. Without that line a script that names `ws` is refused before the game starts, and the message says what to write. What comes over the network is there at the start of a tick, so a game that goes back in time in the editor hears the same again.
- **Controls say what they are, as data.** `Ui::access_tree` gives the role, the name and the value of each control that can be seen, for tests now and for screen readers later. A widget of your own says it with `Widget::access_node`, and `Ui::set_access_name` names one that can't know what it is called.
- **Terminals in tabs for a tool.** `horizon_ui::terminal_tabs::TerminalTabs` finds the shells of the machine, starts them so that they say where their commands begin and end, splits a tab, runs tasks in tabs of their own, reads problems out of what compilers write, and keeps its commands on the keys of a `keys.hor`. A dot and a few words in the row of tabs say how each terminal stands, such as "runs 14 min" or "ended with 101". A command can run again at every save. It is behind the feature `tool-controls`, which is off for a game, so a game doesn't pay for it. The page `terminals` of the gallery shows it.
- **A workbench for programs with documents.** `horizon_ui::workbench::Workbench` has panels at its sides around a middle that shows documents, in one group of tabs or in two. It leads the pointer and the keyboard to the panel they belong to, gives the whole window to one panel, and says as `TabDone` which tab was chosen, closed, moved or pulled out and where it was let go. It is behind the feature `tool-controls` too, and the page `documents` of the gallery shows it.
- `panels::WindowFrame` is a frame of tinted glass with slanted light on it for a window of your own, under everything else in it, and the same frame without the glass. `FrameLook::caption` is how a `TitleBar` is written over it.
- `Widget::keep_drag` tells a widget that the pointer is about to be taken away without anybody having asked for it, for example since the window lost the keyboard. A line between two panels stays where it was dragged to then, and only Escape puts it back.
- **A terminal shows each command as a block:** a line at its left in green, blue or red for passed, running or failed, when it began and how long it took at its right, and a plate with what can be done with it under the pointer. `TerminalWidget::set_time` gives it the clock, and `state_of`, `newest_command` and `began_at` say the same as data.
- **A tab can have a dot** in a color that says how it stands (`TabItem::with_dot`), and `TabStrip::set_tabs` changes the tabs without losing how far the row is scrolled.
- **A palette can have rows of several kinds.** `CommandPalette::of_a_host` shows the `PaletteRow`s that its program finds, below their heads, each with an icon, quiet words and its keys, and the letters that were typed stand out. It can work out a calculation, ask for a text, keep its height while the rows change, and say at its foot which keys do what.
- **An image to look at closely:** `ImageView::with_zoom()` zooms with the wheel at the pointer, moves by dragging and with the arrow keys, turns by quarters, shows single pixels with hard edges and lines between them, and says which pixel and color is under the pointer. `Zoom` does the same for a control that shows several images.
- **An image with all that is known about it,** and two versions of one, are in `horizon_ui::image_tools`, for tools (feature `tool-controls`). `ImageInspector` says the pixel, the color, the size and what your program knows about the file. An HDR image gets buttons and keys for its exposure, the tone maps of the engine, false colors, stripes over what a screen can't show, and a comparison with an ordinary screen. `ImagePairView` shows two versions beside each other, over each other, or with the pixels that differ marked.
- **The icon of a program at any size:** `AppIconView` takes the drawing from an icon file that fits, on whole pixels, so its lines stay sharp.
- `Image` has `pixel`, `with_filter` and `quarter_turned`.
- **Formulas in LaTeX,** behind the feature `formulas` of `horizon-ui`. `RichText`, `MarkdownDoc` and `MarkdownView` draw what stands between dollars, by the rules of GitHub, on the baseline and in the color of the text. `FormulaView` shows one in a place of its own with a button that copies it, and `Formula` lays one out for a program that draws it itself. A mistake shows the source and says what is wrong. Without the feature nothing of it is in a program.
- **Lines that aren't shown:** `CodeEditor::set_hidden_lines` leaves lines out of the view, such as the marks between the cells of a notebook. They stay in the text. The caret and the search go around them, a selection stays between two of them, and no edit takes one out.
- `Font::from_outlines` makes a font out of paths, `Font::exact` keeps sizes between whole pixels, and a glyph larger than a page of the atlas is drawn as well.
- **Icons of Horizon's own.** 42 drawn icons for what a scene has, such as terrain, water, a light or a collider, are in the font `horizon_icons`. `Button::set_icon` and `icon` in a layout take their names as well as those of the Codicons, and a name that is no icon is now a mistake with its line.
- **More kinds of buttons.** One that makes something run is green (`Variant::Go`), one can show its keys and an arrow for a list, two can be one piece, and a small note can stand behind the word.
- **A notice can ask.** `NoticeCard` has a title, a place, a reason and up to a few buttons that all weigh the same. With `that_asks` Enter presses the careful one, for a question of trust, and `most_lines` says how long its reason may be.
- **A widget can have a menu inside of it.** An `InnerMenu` is opened with `MenuEntries`, where each entry stands for a value of your own, and gives that value back when it is picked. An entry can have a dot in a color in place of an icon (`MenuItemModel::dot`).
- **A table can be typed in.** With `set_editable` a `TableView` chooses cells in place of rows: ranges with the pointer or Shift, copying and pasting as text with tabs between, so it goes to a spreadsheet and back, and names of columns too. `take_edits` says what was typed. `set_row_numbers` puts numbers at the left, `set_menu` gives it a menu, and `set_read_only` leaves choosing and copying.
- **`Toolbar`** is a row of buttons in one widget, on a plate over a scene or without a ground in a bar. It goes on in a second row where there is no room, and the arrow keys go through it. A `Tool` can have a look of its own (`with_variant`), a color for its icon and the keys it is on, and `apart` puts a thin line before it.
- The line between two panes can be moved with the arrow keys, a double click puts it in the middle, and it stops where one of the panes would get too small.
- **Breadcrumbs keep their end.** Where a path is longer than its place, an ellipsis stands for the first names, so one always sees where one is. That holds for the dialog that opens a file too. The arrow keys go along them, and `say` puts a word at the right end of the row.
- **`LineList`** is a list of single lines, each with an icon, a name, something said of it at the right and a button that comes up under the pointer. A `Collapsible` can have a thin line over its head (`with_rule`), for several of them in a row.
- The lines of a `LineList` can open to others below them, be the name of a group, and be code with a part of it marked. `Action::Command` says that one is to open or to close.
- **A line of a `LineList` can hold a value,** in the font of code at its right end, with what it was before and a color for what it means, a quiet note behind its name, a point that is on or off, and icons that come up under the pointer. `edit` lets somebody type over the name or the value where it stands.
- **A `LineList` can have columns** after the names (`set_columns`, `ListLine::cells`), whose titles stand above the lines while these go past. A cell has words, short names on a ground of their own and a tooltip. `LineSign::Disc` is an icon on a disc in a color that somebody gave it.
- A line of a `LineList` can have the icon of a file (`LineSign`), short names on a tinted ground before its own, such as the branches at a commit, and room at its left for a drawing over the list, for which `in_sight` has the places. `with_heads_apart` gives the names of groups some room, for the parts of a whole panel. The list goes with Home and End too.
- **`time_graph::TimeGraph`** draws numbers over time below a scale in seconds, with a hand that is dragged or moved with the arrow keys, marks for what happened, and places the hand goes to one after the other.
- `look::parts::code` writes a line of code in the colors of its language, for a card or a list. `EventCtx::take_actions` gives a widget what a widget inside of it has said.
- **`log_view::LogView`** shows what a program writes, line by line and as long as it goes on. Its text is marked and copied, long lines are broken, files and addresses in it are links if you say from which folders, and with a prompt somebody types at its end and gets back what was typed before. `grow` adds to its last line while a program is still writing it.
- `TextBox::bare` is a field without a ground and a frame, for a widget that has its own. `look::Ink` names a color by what it says, by what it is in code or by its kind of file, for data that is kept without a theme.
- **`PeekView`** is made for a room between the lines of a `CodeEditor`: a line that says what is shown, the code of a place, which can be typed in, and beside it the places to choose from, in groups or as a tree. `take_answers` says what is wanted of them.
- **`NoticeBar`** is one line over what it is about, such as a file whose compiler is missing: a sentence, what can be done, a cross, and a light at its foot while that is under way.
- **A grid of cards.** `CardGrid` shows projects, models or images as cards with a thumbnail, a name and a line below it, as large as a slider says, down to the rows of a list. It is scrolled with the wheel or a finger, and goes with the arrow keys, Enter and a double click. `CardLayout` and `CardFace` are for a widget that draws its own.
- **A field to search in** has a magnifying glass, and a cross that empties it.
- **Numbers have units.** `horizon_ui::units::Unit` says how a number is shown and typed: a share in percent, a length in metres, centimetres or millimetres, a time of day as on a clock. `NumericBox::with_unit` takes one, and `with_slider` puts a slider before the number.
- For editors, `components3d::field_measure` says what a field of a 3D component counts and how far a slider for it goes, next to `field_help`.
- For editors, **thumbnails of models** are in `assets3d::thumbnails`. `ModelThumbnails` makes those of a project in the background from the files as they are, keeps them in a folder of the program and makes one anew when a file of the model changes. It needs no renderer.
- `EmptyState` says what a panel is for while there is nothing in it, with one button to begin. `look::files` says what a file is by its name and draws its icon.
- **A view of a tool is one widget.** Behind the feature `tool-controls`, `view::View` shows a `ViewModel`, which names its parts from top to bottom: a head with buttons, fields to type in, words, a question, lists. The view places and draws them, leads the keyboard, the pointer and the menus to the right part, and tells the model what somebody did. The page `tool-views` of the gallery has two of them.
- **The parts of a window for chats,** behind the same feature, in `horizon_ui::chat`. `ChatList` is a list of chats in groups, where a chat can belong to another one, stands below it and folds away when nothing goes on there, with a search and names that can be typed over. `ChatTitle` is the line above a chat with the way back to those it belongs to, and `ChatWork` shows as cards what others do for it. They get plain rows and words and say what the person wants. `ChatTranscript` has what was said, with formats, code, steps that unfold and questions with buttons. It only lays out what is in view and what has changed, so a thousand messages open as fast as ten. `ChatComposer` is the field for the next message with names, files and choices, and `ChatView` is the whole window. The page `chat-views` of the gallery shows them.
- **A line of a `LineList` can have a second row** (`second`), a height of its own (`high`) and a dot as its sign, and `with_wide_grounds` lights a chosen one from edge to edge.
- **`details::Details` is a page about one thing,** such as an extension, a tool or the program itself: a title with an image and buttons, words, sections, rows with a value, a switch, a number or a choice, commands to copy, code and how far something is. The page is data, and the control places it, leads the keyboard through it and says all of it aloud.
- **A view of a tool can have two columns and a foot.** `Parts::beside` puts what follows at the right of what was before, `details` is a page of `Details` with the room that is left, and `foot` is the bottom of a window with its buttons. A line of a list can be the quiet name of a group (`is_label`), which the arrow keys go past.
- A `Tool` can be a switch with words (`Tool::switch`), a value that opens a list (`Tool::opens`) and a link (`Tool::link`). A `FloatingCard` whose two sizes are the same has no edges to pull.
- **A list can have any number of lines.** A `LineList` takes a `LineSource` in place of its lines and asks it for those in sight, so a hundred thousand of them are as quick as ten. A line can also have a number, a bold name, a double click, colors in its code and what comes in place of the marked part. `line` gives one of the lines, and `lines` is gone.
- **What an editor is made of comes with `tool-controls`.** `CompareView` shows two versions of a text with what can be done about every change, and `MergeView` makes one text of two changed ones and asks only for what both sides changed. `TimePanel` drags the time of a run back and forth, `CodeLayer` lays places to press and a card with an answer over code, and `ValueTip` is the card with the value of a name. A trait gives each of them its data and is told what somebody did. The pages `tool-texts` and `tool-run` of the gallery show them. A finished game has none of it.
- **More for lists.** Something can stand below the chosen line, such as why a test failed, with places it leads to and buttons (`Rows::below`). Lines can be dragged (`ViewModel::carries` and `lands`), typed over, chosen several at a time, and have a graph, dots, labels and a mark in a color. `TextArea` is a field of several lines, `ShareBar` a bar of parts in their colors, and `RowButton` a row that says what holds and opens where another can be chosen.
- **A 3D scene in a control.** `horizon::scene_view::SceneView` shows a world that you lend it for a frame, with its own camera and ways to steer it, and small views from other cameras in its corners. It turns with the arrow keys too.
- **Handles over a view** are in `horizon_ui::overlay`, for a scene in 3D, one in 2D and a board alike: arrows, rings, planes and knobs to pull at, lines that hold what is pulled, a number that is typed meanwhile, and shapes that say when they are under the pointer.
- **A pane is a control with a `Ui` of its own.** A window that draws its middle itself puts a `pane::UiPane` for each of the parts around it. What a pane draws is kept until something in it changes.
- **A view can show a grid of cards.** `Parts::cards` takes a `CardSource`, which is asked only for the cards in sight, so a folder of a hundred thousand files is as quick as one of ten. A card has a badge that can be pressed, a sign in place of a thumbnail, and can be dragged out of the view.
- **Parts of a view can stand in one line.** `Parts::along` puts what follows beside what was before it, `along_in` says from which to which width, and `slider` is a value between two ends. A `Toolbar` can have tabs (`Tool::tab`) with other tools behind them.
- **`log_view::LogFeed`** keeps the last lines that programs have written, each with how bad it is. Parts of a line come one after the other, several programs may write at once, and a `LogView` takes from it what is new and shows only the errors if asked to.
- **`time_lanes::TimeLanes` shows where the time of a frame went,** a lane for each thread and a stretch for each piece of work, with lines at the times that matter. **`sprite_sheet::SpriteSheetView`** plays the frames of a sheet beside the sheet, where the first and the last one are chosen. Both come with `tool-controls`.
- For programs in Rust, **a window icon can have a drawing for each size.** `WindowIconSource::Ico` takes a Windows icon file, and each window shows the drawing that fits the scale of its display. Second windows have the icon of the first one. `WindowIconSource::load` is told the width in pixels.
- **The tabs of a `TabStrip` can look another way.** `set_face` takes a `TabFace` with how tall and wide a tab is, where it is closed and how it is painted, and the strip keeps pressing, dragging, closing and scrolling. `look::tabs` has one for files, one for words and the usual one. A `TabItem` can say that something in it isn't saved.
- A `TitleBar` can do without the hairline along its lower edge (`hairline`).
- **A program for a terminal can be worked out on the thread that starts it.** `spawn_by` and `spawn_process_by` take a function in place of a `TerminalProcessConfig`, which may look for the program and write files.
- **`settings::SettingsPage` can be a window of its own.** It has a head with whom the settings are for (`set_scopes`), a foot that says whether they are kept (`set_foot`, `say_in_foot`), and links below its sections. Each section says how many of its settings differ from the default. A row can have buttons and a mark behind its name, and `order_parts` says which part stands first.
- **A setting is shown as people say it.** `UiSetting::shown(100.0, "%")` shows and takes a share as percent, `choice_colors` makes a small card with its color for each choice, and `depends_on_value` lets a row belong to one choice of another setting.
- **Settings go to another computer.** `SettingsPage::values_to_take_along` gives what somebody changed, without passwords and without rows that `stays_here`, and `changes_by` says what such values would change before anything is done.
- **`Dialog::with_facts` lists names with what belongs to them** below the text of a question. A long list scrolls and the buttons stay in sight.
- **`Font::set_ui` puts another font in place of Inter** for everything that asks for `Font::ui()`. A `Ui` takes it with its next theme, unless its `font` was set to one of its own.
- **`CodeEditor::set_line_spacing`** says how far lines are apart, and the caret and the view stay where they are.
- **`EmptyState` can have several buttons.** `with_button` adds one, `Action::Selected` says which was pressed, `button_places` where they are, and `paint_at` asks how each looks. In a low panel it goes without its icon.
- **`FloatingCard` is a card that floats over a view** and stays open while somebody works in what is below it, such as a preview. Its child is its content, `note` is a line below that, and its edges at the left and below make it larger. It leaves the keyboard where it is.
- **`StepsCard` leads through something in steps,** such as a first lesson: what is done, what is due with a sentence on how, and a button.
- **`PublishForm` is the form to publish a game or a program with:** where it goes, what is in it, and what keeps it from being made.
- **`PickList` is the list that opens at a button or a field:** signs, checks and thumbnails before the names, headings, buttons at the end of a row, and up to three columns. It opens where there is room and says how many entries have none.
- **`Rail` is the column of icons that switches the views of a window.** It is one control for the keyboard and a screen reader, in place of a button for each icon, and `Shape::Rail` of `Button` is gone.
- **A line of a `CodeEditor` can stand for the head of an excerpt.** `set_line_heads` gives the file, what it is and the number of its first line, so that parts of many files are read and edited as one text.
- **`SegmentedControl` can change its choices** with `set_items`, show only their icons with `set_compact`, and has a name for a screen reader. `TableView::as_page` is a table that is the whole of a document.
- **Menus, questions, the settings and `ProjectForm` say what they are** to a screen reader and to `Ui::access_tree`, with every row, its value and its keys.
- **`shortcuts::ShortcutsPage`** shows which keys a program's commands have, where they count and whose they are. It finds a command by its keys, takes new ones as they are pressed, and asks before they are taken from another command. What is wanted comes out of `take_events`, and the program keeps it.
- `FloatingWindow::with_own_head` leaves the whole card to its contents, for a page that has a head of its own.
- A `Toolbar` can have words that are no button (`Tool::words`) and a choice of a few that are one piece (`Tool::choice`). A tab can have a quiet word behind its name (`TabItem::with_note`), in a color for what it means (`note_tone`).
- `units::at_a_glance` shortens the numbers in a value to what fits beside code. `CodeEditor::line_values_between` says where the values behind a line are.
- **A debugger can run in the folder of the program.** `DebugSession::start` and `start_debug_adapter` take a folder, which the debugger of HIDL needs, since it runs the program itself and the program looks for its files from there.
- A game without a window that is measured from outside tells the time of the GPU in 2D too, and how many draw calls a frame has.
- **An open `Dropdown` closes when somebody presses beside it** or goes on with Tab. It used to stay open until it was pressed again.
- **Git Bash loses a letter less often after its terminal got another size.** It lost the first key after that nearly every time in our tests, so that `true` ran as `rue`. A `TerminalWidget` now gives it one to lose at its prompt, as soon as it knows from `set_shell_command` that it is such a shell. It still happens now and then.
- **Ctrl+click in a text leads to a definition or an address also right after another click there.** Within 0.4 s it was taken for a double click, which chose the word.
- **One scroll bar everywhere,** only a thumb that gets stronger under the pointer: lists, trees, text, the editor, the terminal and what a layout scrolls.
- Trees, tables, forms, docked panels, floating windows and the keyboard on the screen take their colors, corners and icons from the same table as the buttons. A tree shows the names of Horizon's own icons as well.
- `Extractor3D::work_to_load` says how much work the meshes are that a scene still waits for, for a bar that shows how far it is.
- `assets3d::flatten` puts the parts of an imported model together into one mesh, as the cook does it, for a tool that wants to show a model without cooking it.
- **A game waits for the pieces of what can break** before its first tick, as it does for models. On a busy computer `shatter()` in the first ticks broke nothing, and the test of a scene with a `Breakable3D` failed.
- **A run without a window waits for the models of a scene without a `Camera3D`.** Before, a test of such a scene ran for thousands of ticks without them.
- **What `on ready` gives to a body of a spawned prefab counts.** A velocity of a `RigidBody3D` or a `CharacterBody3D` and an impulse for a `RigidBody2D` were lost there without a word, because the body is only made after it. A ragdoll keeps an impulse too until its model is loaded. Nothing has to wait with `await 1fr` for it.
- **A game in 3D says when `dxcompiler.dll` is missing.** On DX12 it showed an empty window, and `--render` wrote empty images and ended well. Both end with an error that names the file and its folder now.

### Known faults

- Git Bash can still lose the first key after its terminal got another size, at its prompt and in a program such as vim that runs in it. It happens in a console of Windows without Horizon too.

## Release 17, 27 December 2026

### What a game has to change

- **A river digs its bed into the terrain below it.** `River3D` has `carves_terrain`, which is on at first, and `bank_width` for the metres over which the land goes down to the water. The files of the terrain keep their heights, and the bed goes along when the river is moved. For a river in a bed that was made by hand, set `carves_terrain: false`.

### New

- **Waterfalls look like falling water.** Where a river goes down steeply its water gets faster, tears into strands that fall along with it, and lets one see the rock behind. Drops, spray and mist come up at its foot by themselves.
- **The ground beside a river is wet** where the water washes over it, and more so beside a fast one.
- **A meadow isn't the same everywhere.** With `patch_size` a `PlantField3D` has patches of tall green grass and shorter, drier grass between them. `patch_height` and `patch_color` say how much.
- **Plants stand in groups.** `patch_size` of a `PlantKind3D` is how far one group is from the next, and `patch_cover` how much of the ground lies in them.
- **Rock comes by itself where the ground is steep.** `slope_min` of a `TerrainLayer3D` lays it on ground of the base that is steeper than that. What is painted stays on top, and steps sound like the rock too. A `PlantKind3D` has `slope_min` as well.
- **New plants aren't seen as cubes.** A model of a plant that comes into the scene first loads the level of detail that it needs where it stands, and then its plants come up within a quarter of a second. Before, each of them stood there as a few large cubes until its pages had come.
- **A painted layer of a terrain is never white.** While its colors are still being loaded for the first time, the ground shows the layer below it.
- **A river can be calm or wild.** `turbulence` of a `River3D` is 1 for a usual brook, as before. At 0 the water is a smooth sheet, and at 3 it has high ripples and breaks where it hardly goes down. What floats sways in wild water. It can change while a game runs.
- **A tool can paint plants while somebody looks on.** `Plants3D::paint` shows them before the scene has the text, and only what lies under the brush grows anew. `PlantPaint::set` and `PlantPaint::mow` change many cells at a time.
- **GPU time of each pass:** with `HORIZON_TIME_STEPS=on` a frame log gets a second table beside it, `.passes.csv`.
- **Culling can be looked at.** `pipeline3d.debug_view = culling` draws what isn't rendered as well, in a color and a line pattern for each reason: outside the view frustum, occluded, backfacing, or smaller than a pixel. With `HORIZON_COUNT_CULLING=on` a frame log gets a table `.culling.csv`, which says for each frame how many objects and clusters were tested, culled for which reason and drawn. `HORIZON_CULLING=off` and `HORIZON_FREEZE_CULLING=3` turn culling off, or freeze it at 3 seconds, for a comparison.
- For programs in Rust, **a 3D view can move into a window of its own.** `SecondaryWindowRequest::with_renderer_3d` takes the renderer of the first window along, with its meshes, textures and pipelines, and brings it back when the window closes. `with_bounds` opens a window where it was the last time, or wholly on a display that is there if that one is gone.

### Better

- **A scene with many lamps takes less frame time.** At 1080p on an RTX 3060 a street in the evening takes 10.6 ms in place of 16.9, and a restaurant 11.6 in place of 12.8. A meadow and a wood in the wind take the same as before.
- **No flat band under the horizon.** Where the ground of a scene ends, the sky below the horizon goes on in the color of the haze, the height fog runs out upwards over some five degrees, and clouds no longer hang below the horizon. Light and reflections stay as they were.
- **What you see gets its light first, and frames stay short meanwhile.** The light probes take at most 4 ms a frame where the computer can do it, and each frame draws at least as many of their faces as in a scene whose light is finished. While a street with many lamps finds its light at its first start, it runs at 118 to 140 frames a second in place of 45 to 48. The light begins with the surfaces in view, so other rooms can take longer than before.
- **A door that shuts keeps the daylight out.** Until now some of it stayed in the room, also at the next start. Something that moves close to a wall no longer lets daylight into a closed room either. Where something that never stands still has switched off a light probe, the probe comes back as soon as its place is free. Because light files made so far can hold such daylight, the light of every scene with probes is found once more at its first start with this release.
- **A room seen from the street starts as dark as it is.** It no longer shines with the light of the sky for its first seconds.
- **The loading screen of a very large scene ends sooner.** Where the memory for geometry is full, or a file can't be read, it used to wait ten seconds for what could never come. Now it ends about a second after nothing more can come, and the log says so. A slow disk is waited for as before. It also stays until the scene has become as fine as it gets, so plants are no longer seen as cubes that shrink.
- **A scene that a script sets up is whole when the loading screen goes.** Many scripts put the camera into its place in the first step of the game. That step is now made behind the loading screen, which waits for what is seen from there. Sounds, cutscenes and layouts that begin in it start when the screen is gone, and no keys are read in it.
- **Small things have shadows under lamps.** Plates and cutlery darken what lies close beneath them, and a lamp no longer shines through a table top onto the chair below. It takes what GTAO knows of the place, so a view without `gtao` looks as before.
- **Leaves with lamps behind them take less frame time.** The light that comes through a leaf takes its shadow from what the pixels around it share, as all other light of lamps does. A street with trees gains most in the evening.
- **Every `debug_view` shows what its name says.** Until now `lod`, `overdraw`, `normals`, `roughness_metallic` and `lighting` drew the same as `clusters`, and freezing culling did nothing.
- For programs in Rust, **a second window doesn't slow the first one down.** The window that somebody works in waits for its display and draws first. The others draw without waiting, at most 60 to 119 frames a second, always a whole part of the rate of their display. Before, all of them waited, one after the other.
- **The first plant or lamp in a running scene doesn't stop it.** Shaders for the shadows are compiled beside the window now, and until they are there a slower one draws the same. Until now a scene that got its first plant could stand still for some ten seconds after an update of the engine or of the graphics driver.
- **Shadows go along with a sun that moves.** Their edges move in every frame, also when a cutscene lets hours pass in seconds. Before, they stood still for a while and then jumped.
- **A figure no longer flickers under many lamps.** What moves may take half as much again as `shadow_work_limit`, so a figure doesn't have its shadow of the frame before on its own back.

### Known faults

- Where walls are only a few centimetres thick and the sun shines on them from outside, daylight can still show along the edges of a dark room, as in release 16.
- While a large thing keeps moving in a closed room with light probes, daylight can show right beside it, as in release 16. It is gone when the thing is.
- When a door or a shutter closes in a room with light probes, it can take more than 40 seconds until the room is as dark as it will be.
- In a large scene the last tenth of the bounced light comes about 5 seconds later than in release 16, in the street after 36 to 40 seconds in place of 31 to 34. The finished light is the same, and a small room takes as long as before. On a computer that is busy with something else the light can come later too, because a frame draws fewer faces of the probes then than release 16 did. The loading screen waits 15 seconds for it at most.
- The very first start of a 3D scene can take up to four seconds longer than in release 16, because the graphics driver has more shaders to compile. That comes once for each computer and version.
- At the very first start of a 3D scene the window can still freeze for a few seconds at a time, longer when the computer is busy with something else.
- A very large level can still take a minute and many gigabytes of memory to load.
- In a browser a landscape with many plants loads slowly. A small valley with a river took between 23 and 27 seconds on an RTX 3060, about as long as with release 16, and then ran at 35 to 38 frames a second.
- In a browser the terrain can have a hole below a river that a script adds or moves while the game runs, because a page can't make new ground. With `carves_terrain: false` it stays whole.
- A figure that falls forwards doesn't catch itself with its arms, light crates don't move when a figure bumps into them, and one that sprints still doesn't trip over a kerb reliably, although the reference says so about `can_trip`.

## Release 16, 27 December 2026

### What a game has to change

- **The fields of `Environment3D` stand in groups,** `fog: { density: 0.02 }` in place of `fog_density: 0.02`, and the component `Weather` has become its groups `wind` and `weather`. [The change log of HIDL](https://github.com/bogzxo/hidl/blob/master/CHANGELOG.md) has a table with all of them.
- **Clouds and rain make the colors duller and cooler.** `grading.storm_response` says how much, 0.5 at first. With 0 a scene looks as before.
- **A `River3D` shows its own water.** A model of the water that a scene has in the same place is taken out.
- **Snapshots and recordings of a running game** from older builds can't be read. Scene files are not affected by that.
- For programs in Rust: `Environment3D` has a struct for each group, such as `EnvironmentFog3D`. `Weather` of the engine stays beside it, and a scene file writes both as one component.

### New

- **Time of day:** with `time_of_day` a scene has the sun, the moon and the stars of that hour, and with `day_length` the day passes by itself.
- **Presets of the environment** are files such as `environments/storm.environment.hor`. `environment.blend_to(environments.storm, 20s)` goes over to one, also in the middle of another blend.
- **`EnvironmentVolume3D`** gives one place the fog, the exposure, the bloom and the color grading of a preset. Each view gets what is around its own camera. With several views at once, the density of the fog is that of the first.
- **Sculpted terrain:** a `Terrain3D` with `heights` is a surface of its own, drawn in pieces and collided with, and needs no mesh beside it. The heights are files with one square of 128 m each, and a file that changes while the game runs changes the terrain.
- **Rivers are drawn.** `River3D` shows its water along its `Path3D` from bank to bank, with ripples that go along with the current, foam where it is steep, and a soft end in a lake.
- **Frames without a window:** `horizon-player --render <folder> --size 3840x2160 --fps 30 --frames 300` draws a game into PNG files and writes its sound beside them. A scene that begins and a camera that cuts wait until models, textures, shadows and light probes are there. If something never arrives, the film goes on and says how many frames lack something.

### Better

- **A scene with light probes begins with the light of its room.** Until its own light has been found, the surfaces take an estimate from the probes that really see them. The loading screen waits for the light around the camera, for 15 seconds at most.
- **Large levels need less memory for their colliders.** A model with `shape: mesh` has one collision mesh for all scales from 0.25 to 4 that are the same on every axis.
- The letters of a tooltip are sharp on a dense screen.
- **Shallow water shows more of its ground.** This changes the look of every `Water3D` with a shore, and deep water stays as it was.

### Known faults

- At the very first start of a scene a room that is seen from the street through its window can be up to three and a half times too bright for 4 to 8 seconds.
- At the very first start of a scene with light probes, frames take longer for some seconds after the loading screen, until its light has been found. From the second start on they don't.
- In a closed dark room with light probes a little daylight can show for a few seconds where something moves close to a wall.
- In a closed room with thin walls a bright line can still show below the ceiling when it is bright outside.
- Where a river falls down a step its water is flat and white.
- At the very first start of a 3D scene the window can still freeze for a few seconds at a time, longer when the computer is busy with something else.
- A very large level can still take a minute and many gigabytes of memory to load.
- In a browser a landscape with many plants loads slowly. A small valley with a river took 24 seconds, and 48 while the computer was busy with something else.
- A figure that falls forwards doesn't catch itself with its arms, light crates don't move when a figure bumps into them, and one that sprints still doesn't trip over a kerb reliably, although the reference says so about `can_trip`.

## Release 15, 26 December 2026

### What a game has to change

- **A layout says `if` where it said `when`.** A game whose layouts have a `when` is refused until they are changed. [The change log of HIDL](https://github.com/bogzxo/hidl/blob/master/CHANGELOG.md) shows the new form and all the words that are new for scripts.
- **All models are cooked again once,** and with them every texture with holes, such as leaves and fences. It happens at the first start of each 3D project and takes several minutes where there are many trees. The loading screen says that models are being prepared.
- **A material with `unlit: true` has the colour that it says, by day and at night.** It was exposed like a lit one before, so it was nearly black in the sun. Whoever made such a colour much brighter to see it by day takes that back.
- **`bloom` of an `Environment3D` no longer makes the whole image brighter.** The light around what glows is taken from what glows.
- **Snapshots and recordings of a running game** from older builds can't be read. Scene files are not affected by that.
- For programs in Rust: a program that runs its own loop asks `host.is_skipping()` after each tick. As long as it is true, a cutscene is being skipped, and the ticks follow each other without being drawn.

### New

- **Things break.** A block or a model with a `Breakable3D` comes apart where it is hit, and what nothing holds any more falls a moment later. Stone breaks into lumps, wood into splinters and glass into shards, with dust that rolls along the ground. The chunks lie in the same world as the rain, the water and the wind. `physics3d.explode` is an explosion.
- **Figures walk by themselves.** A `Locomotion3D` picks the clips that go with how fast and where the body really moves, whatever the model calls them. A figure that is pushed sways, catches itself with a few steps or falls, and the limb that was hit gives way. It carries out orders such as `walk_to`, `turn_to` and `look_at`.
- **Figures find their path in 3D.** A `NavMesh3D` makes the ground out of what stands still, with stairs, slopes and water that is too deep. When a wall breaks or a door opens, only the part around it is made again. Whoever has a `NavMeshAgent3D` goes there and makes way for others.
- **Cutscenes.** The view goes softly from one camera to another in 2D and in 3D, a camera can follow somebody with its look, and bars lie above and below. A player who skips a cutscene sees a short black, and the game stands where the cutscene would have left it.
- **A camera has a lens:** focal length, depth of field with an aperture, motion blur, vignette, chromatic aberration and dirt that catches what glows. **A scene has its colours:** lift, gamma, gain, saturation, contrast and a LUT from a `.cube` file. How fast the exposure follows can be set, and `tonemap` has `reinhard` too. A scene that asks for none of it looks as before.
- **A clip has events.** They stand with a name and a time in the list beside the model, and scripts hear of each.
- **Scripts have `async func`, `once`, `when` and `on change`.** What a paused task began stands still with it, and going back in time leads into the middle of all of them.
- **The player runs a test in a scene** without a window and as fast as the computer can. `hidl test` starts it.
- Fonts without an italic face get one with sharp outlines.

### Better

- **Far trees keep their thin twigs,** and their crowns are no longer thicker than the leaves are. Leaves and fences no longer get thinner with the distance.
- **Somebody who is pushed over no longer falls like a board.** Knees and hips give way, the hips slide down from the knees, and legs grip again once somebody lies. `buckle_strength` of a `Ragdoll3D` says how much. Hands and feet stay above the ground when somebody gets up.
- Toes stay where they are while the heel goes up, also with clips that were made for a longer or shorter foot.
- A film with a fixed frame time waits for its scene in real time, so it no longer begins with models missing.
- Very long lines with tabs end where they should in text fields.
- In a `code_editor`, code folds by indentation, headings, tables and regions, a search can go over the end of a line, and Up and Down bring back earlier searches.

### Known faults

- At the very first start of a scene with light probes a room can be too dark for 20 to 40 seconds, until its light has been found. From the second start on it is right from the first frame.
- At the very first start of a 3D scene the window can stand still for a few seconds at a time, longer when the computer is busy with something else.
- In a closed room with thin walls a bright line can show below the ceiling when it is bright outside.
- A large level whose cliffs have colliders with `shape: mesh` in many sizes can take a minute and many gigabytes of memory to load.
- A figure that falls forwards doesn't catch itself with its arms, and light crates don't move when a figure bumps into them.
- A figure that sprints doesn't trip over a kerb reliably yet, although the reference says so about `can_trip`. That comes with release 16.

## Release 14.2, 26 December 2026

- Code with an arrow, three dots in one character, a no-break space or another character of several bytes no longer ends the program that colours it. A game can have such code in a `code_editor` or in the code block of a label with `markdown: true`.
- The completion at the prompt of a terminal no longer ends the program when a variable such as `$café` is typed.

## Release 14.1, 26 December 2026

- A paste into a terminal no longer carries control characters. A game has nothing to change.

## Release 14, 26 December 2026

### What a game has to change

- **Components and fields have the names that other engines use.** `NaniteMesh3D` is `Mesh3D`, `Ground3D` is `Terrain3D`, `made_of` is `surface`, and the place of an entity is its `position`. [The change log of HIDL](https://github.com/bogzxo/hidl/blob/master/CHANGELOG.md) has the whole table. Nothing reads the old names any more, and `hidl check` names the new word when it finds an old one.
- **A river takes its line from a `Path3D` beside it.** `points`, `widths` and `width` moved there from `River3D`, and `closed` is new.
- **An entity has several tags:** `tags: [player, hero]` in place of `tag: player`.
- **The place of an entity stands in the entity alone.** A `Transform2D` or a `Transform3D` component in a scene is refused. An entity in 2D that doesn't move with its parent has `inherit_parent: false`.
- **A scene that the check refuses is refused by the game too,** in the same words and at the same line. Both read documents with the same reader now. A prefab is called by its file alone, as in `prefabs.coin`, in whatever folder it lies.
- **What stands in a list or a map of a scene has the type of the field.** What can't become that type is refused when the scene opens. The seed of 2D particles is a number, as in 3D.
- **Saved states are called snapshots,** in `project.hor` and in the player's option `--snapshots`.
- **The player ends with 1 after a script fault,** also in a run without a window, so that a build server notices.
- **Snapshots and recordings of a running game** from older builds can't be read. Scene files are not affected by that.
- A ragdoll reaches for the ground with its arms. Set `brace_strength: 0` for a character who is dead.

### New

- **`Path3D`** is a curve through a scene for rivers, patrols and platforms. A script asks it for the place so many metres from its start, for the way back and for its length.
- **One bone mapping** for clips, foot IK, look-at IK, hand IK and ragdolls. It goes by the names of the bones and by their place where the names say nothing, also for characters on four legs. Where it is wrong, a file such as `giant.rig.hor` beside `giant.glb` says it right for all of them at once, and changes the colliders and joint limits of a ragdoll.
- A game can begin from a marker, and a script asks for every component of a kind.
- Functions that wait can run beside each other, and a script waits for all of them, for the first or for a limited time.
- The player has the option `--watch`, which takes over scripts, images, sounds, layouts and models that are saved while a game is played.
- When the GPU refuses the frames of a game, the window says so in place of staying black.

### Better

- Rain stays on the surface of a lake and leaves its bed dry.
- What lies below the surface of water is seen once. A block just below it no longer has a second edge, and a post in shallow water has no gap of deep water behind it.
- Ragdolls get up sooner and don't hang in their old pose while they fall. Nobody who gets up swings an arm faster than a person does.
- A flash at night lights the ground.
- Wet stone glitters less, and the rings in puddles run across a street that is seen at a low angle.
- The shadows of plants that sway no longer jump for a moment.
- Light probes no longer keep the darkness of a frame that the GPU refused. A project that has it already loses it when its folder `.hex/cache/nanite` is deleted. Its models are prepared again after that.
- The loading screen counts by work and not by models, and says when shaders are compiled at the first start.
- A film with a fixed frame time waits until its scene is whole.
- In text fields, tabs reach to the next tab stop, long code in a sentence wraps, and snippets know their variables and transforms.

### Known faults

- In a small room with light probes, the wall that gets its light last can be nearly black for up to half a minute after the first start.

## Release 13.1, 26 December 2026

A repair of `Water3D`. A game has nothing to change.

### Better

- Foam no longer covers boots, posts and walls in shallow water.
- A character no longer leaves a lighter outline of themselves in the water behind them.
- Foam no longer stands behind the top edge of a wall in deep water.

### Known faults

- A block just below the surface shows a second edge above itself. Release 14 repairs that.

## Release 13, 26 December 2026

### What a game has to change

- **The wind belongs to the weather.** `wind_strength` and `wind_direction` are gone from the environment of a world. Add a `Weather` to the scene and set `wind`, `wind_direction` and `gusts` there. Plants, particles and bodies all take their wind from it, and without it nothing moves.
- **A body weighs what its size and its material make it.** Until now a body without a mass weighed one kilogram, however large it was. Its mass and its friction now come from its shape, from `made_of` and from how hollow it is. A `mass` or a `friction` in the scene still counts first. Give `null` to go back to what the engine works out.
- **The `ground` of a `StepSound3D` is one of the names that `made_of` knows**, such as `gravel` or `wood`, or `any` for all others. Any other word is refused.
- **A new player character pushes with 600 newtons** in place of 40, so that it can move things that weigh what they should. Set `push_force` if a game counts on the weaker push.
- **0 is refused for the numbers that the quality preset decides** for finer or coarser meshes. Leave them out, or give `null`.
- **The terminal has no plugins of its own any more.** An extension of Hex can do what they did.
- **A file of settings or keys is data.** Calls and sums in it no longer run. An entry with a mistake is left out, with its line in the message, and all others count.
- **Recordings and snapshots of a running game** from older builds may take another course or can't be read. Scene files are not affected.

At the first start of each project the models are read again once. Plants that sway in the wind are cooked again too, because far trees now sway like near ones. With large trees that takes several minutes. The loading screen waits for it and says that models are being prepared.

### New

- **Weather:** the component `Weather` has wind with gusts, rain, snow, mist, clouds, thunder and lightning. A storm comes with a shelf cloud and rain shafts. Rain makes a wetness layer and puddles, roofs keep it off, and everything dries again. Wind and rain are heard, and rain sounds like what it falls on.
- **Water:** `Water3D` is a pool, a lake or the sea, with waves that follow the wind, rings and splashes. `River3D` is a river along a spline, and what floats goes with its current. Bodies float by their weight and shape. Under water everything sounds dull.
- **Materials for physics and sound:** `made_of` on colliders, materials, blocks and painted layers decides weight, friction, how much rain soaks in and the sound of steps.
- **Tracks:** steps press down grass and snow.
- Bodies feel the wind, and wet floors are slippery.
- `pipeline3d.soft_flashes` softens lightning for players whom flashes harm.
- `@design` in a layout says for which screen it is made and how it fits another one.

### Better

- Light probes give light on DirectX 12 again.
- Water is rendered in a scene without weather too.
- Avatars from VRM files are lit. They were black by day.
- Far trees sway in the wind, and trees stay bent between two gusts of a gale.
- Auto exposure follows a clearing sky without steps, and small warm highlights keep their color while the camera moves.
- Hands stay on the ground while a character gets up from a ragdoll.
- A mirrored mesh collider has its outside on the outside.
- A mistake in one entry of a settings file no longer costs all others.

### Known faults

- Foam colors things that stand upright in shallow water white. Release 13.1 repairs that.

## Before release 13

### `CharacterBody2D` moves at the speed it says, and falls

**The speed of a `CharacterBody2D` is now in units per second, and the scene's gravity pulls it.**

Until now a body with a script moved about twice as far as its `velocity` said, and it did not fall: it sank by a steady 16 units per second at a gravity of 980. Now a body with a velocity of 100 moves 100 units in a second, and gravity adds to `velocity.y` every tick.

A game made before this needs the following changes:

- **Double every horizontal speed** that a script gives to `me.body.velocity`, and with it the accelerations, frictions and thresholds that belong to it. In a top-down game, double the vertical speeds too. The game then plays at the pace it had.
- **Do not double jump speeds.** A jump of speed `v` under gravity `g` is `v * v / (2 * g)` high. 420 at 980 gives 90 units (87 in steps of a sixtieth of a second).
- **Take out gravity that a script adds by itself**, or set `gravity_scale: 0` on the body.
- **Set `gravity_scale: 0`** on a body that is meant to float in a scene with gravity.
- **Do not write `velocity.y` every tick** unless you mean to stop the fall. Read it and give it back, as in `me.body.velocity = (vx, me.body.velocity.y)`.
- **Set `sensor: true`** on colliders that are only there to be noticed, such as coins and keys. Any other collider stops the body.

Also new:

- A round collider is round for these bodies. Before, it was a box.
- The collision layers of the body and of what it meets are respected. They are set from Rust (`filter`), not yet from a scene file.
- Snapshots of a running game made before this version can't be read any more. Scene files are not affected.
