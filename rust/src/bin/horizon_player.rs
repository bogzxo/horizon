#[cfg(windows)]
#[path = "horizon_player/output.rs"]
mod output;

use std::{
    cell::{Cell, RefCell},
    env,
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
};

use horizon::{
    EngineConfig, GameEngine, LocalBridge,
    assets2d::{Assets2D, Registry, SceneAssets, SceneSpec, project_layers, standard_snapshot_codecs},
    bridge::{self, BridgeMessage, HelloMessage},
    content::{ContentStore, DiskSource},
    core::Color,
    hidl::Value,
    scene::{World, WorldSnapshot},
    scene2d::{Scene2D, Scene2DApp, Scene2DContext},
};

#[cfg(feature = "scripting")]
use horizon::{
    camera::{ActiveCamera2D, Camera2D},
    core::Rect,
    gameplay::{
        DirFiles, FieldOverride, GameplayHost, InputBinder, Pack, ProjectFiles, ReplayChange,
        ScriptFault, ScriptProject, ScriptSource, ScriptTier, TickInput, TimeTravelStatus,
        TrailPose, Went, build_native_image_for, native_entry, native_image, parse_manifest_actions,
    },
    glam::{Affine2, Vec2},
    scene::EntityId,
    scene2d::{EditorCamera2D, Pick, Pick2D},
};

const USAGE: &str = "Usage: horizon-player [--project DIR] [--scene PATH] [--pack FILE.hpak] [--bridge ENDPOINT] [--headless-ticks N] [--verify-replay N] [--vm | --no-aot] [--wait-for-debugger] [--emit-hni FILE]\n  --vm, --no-aot  run the scripts on the bytecode VM, not from the game's NativeAOT image\n  --wait-for-debugger  with --bridge, let no tick begin before a debugger said where to stop, for up to 10 s\n  --emit-hni      write a NativeAOT image of the scripts for this processor and exit; the game\n                  takes it from __hpak__/native/<arch>.hni";

#[derive(Clone)]
struct Options {
    project: Option<PathBuf>,
    pack: Option<PathBuf>,
    scene: Option<String>,
    bridge: Option<String>,
    headless_ticks: Option<u32>,
    verify_replay: Option<u32>,
    /// Leave the NativeAOT image of the game alone.
    #[cfg(feature = "scripting")]
    vm: bool,
    #[cfg(feature = "scripting")]
    wait_for_debugger: bool,
    #[cfg(feature = "scripting")]
    emit_hni: Option<PathBuf>,
}

fn options() -> Result<Option<Options>, String> {
    let mut project = None;
    let mut pack = None;
    let mut scene = None;
    let mut bridge = None;
    let mut headless_ticks = None;
    let mut verify_replay = None;
    #[cfg(feature = "scripting")]
    let (mut vm, mut wait_for_debugger, mut emit_hni) = (false, false, None);
    let mut args = env::args_os().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--help" || argument == "-h" {
            return Ok(None);
        }
        #[cfg(feature = "scripting")]
        if argument == "--vm" || argument == "--no-aot" {
            vm = true;
            continue;
        }
        #[cfg(feature = "scripting")]
        if argument == "--wait-for-debugger" {
            wait_for_debugger = true;
            continue;
        }
        let key = argument.to_str().ok_or("argument name must be UTF-8")?;
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {key}"))?;
        if key == "--project" {
            project = Some(PathBuf::from(value));
            continue;
        }
        if key == "--pack" {
            pack = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(feature = "scripting")]
        if key == "--emit-hni" {
            emit_hni = Some(PathBuf::from(value));
            continue;
        }
        let value = value
            .into_string()
            .map_err(|_| format!("{key} value must be UTF-8"))?;
        match key {
            "--scene" => scene = Some(value),
            "--bridge" => bridge = Some(value),
            "--headless-ticks" => {
                headless_ticks = Some(value.parse().map_err(|_| "invalid headless tick count")?)
            }
            "--verify-replay" => {
                verify_replay = Some(value.parse().map_err(|_| "invalid replay tick count")?)
            }
            _ => return Err(format!("unknown argument {key}")),
        }
    }
    if verify_replay.is_some() && headless_ticks.is_none() {
        return Err("--verify-replay requires --headless-ticks".into());
    }
    if project.is_some() && pack.is_some() {
        return Err("pass either --project or --pack, not both".into());
    }
    if project.is_none() && pack.is_none() {
        #[cfg(feature = "scripting")]
        {
            if let Some(found) = Pack::beside_executable() {
                pack = Some(found);
            } else {
                return Err(
                    "missing --project or --pack (and no game.hpak beside executable)".into(),
                );
            }
        }
        #[cfg(not(feature = "scripting"))]
        {
            return Err("missing --project".into());
        }
    }
    Ok(Some(Options {
        project,
        pack,
        scene,
        bridge,
        headless_ticks,
        verify_replay,
        #[cfg(feature = "scripting")]
        vm,
        #[cfg(feature = "scripting")]
        wait_for_debugger,
        #[cfg(feature = "scripting")]
        emit_hni,
    }))
}

/// The cooked models of a 3D game stay in the file until they are unpacked.
#[cfg(feature = "scripting")]
fn open_pack(path: &std::path::Path) -> std::io::Result<Pack> {
    #[cfg(feature = "nanite")]
    let stays = |name: &str| name.starts_with(horizon::assets3d::CACHE_DIRECTORY);
    #[cfg(not(feature = "nanite"))]
    let stays = |_: &str| false;
    Pack::open_leaving(path, stays)
}

/// Where the meshes and maps of a pack with 3D scenes are cooked from: a folder in the user's cache that gets the
/// models the pack holds. Its name says what is in them, so a new version of the game has another one, and a
/// second start finds everything cooked. Nothing for a pack without 3D.
#[cfg(all(feature = "nanite", feature = "scripting"))]
fn unpack_models(pack: &Pack, games: &std::path::Path) -> std::io::Result<Option<PathBuf>> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use horizon::assets3d::{CACHE_DIRECTORY, PACKED_INDEX};
    const KINDS: [&str; 11] = ["glb", "gltf", "bin", "obj", "mtl", "hmesh", "png", "jpg", "jpeg", "webp", "hlight"];
    let starts_3d = |path: &String| {
        let text = String::from_utf8_lossy(pack.get(path).unwrap_or_default());
        let line = text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("//"));
        line.is_some_and(|line| matches!(line.split_whitespace().collect::<Vec<_>>()[..], ["scene" | "prefab", "3d", ..]))
    };
    let mut files = pack.list();
    if !files.iter().any(|path| path.ends_with(".hor") && starts_3d(path)) {
        return Ok(None);
    }
    let is_cooked = |path: &str| path.starts_with(CACHE_DIRECTORY);
    let is_model = |path: &str| path.rsplit_once('.').is_some_and(|(_, kind)| KINDS.contains(&&*kind.to_ascii_lowercase()));
    files.retain(|path| is_cooked(path) || is_model(path));
    let mut name = blake3::Hasher::new();
    let mut index = None;
    for path in &files {
        // A cooked file is called by what is in it, and reading gigabytes at every start takes seconds.
        let named = is_cooked(path) && !path.ends_with(PACKED_INDEX);
        let bytes = if named { Vec::new() } else { pack.read(path)? };
        name.update(&(path.len() as u64).to_le_bytes()).update(path.as_bytes());
        name.update(&(bytes.len() as u64).to_le_bytes()).update(&bytes);
        if path.ends_with(PACKED_INDEX) {
            index = Some((path, bytes));
        }
    }
    let folder = games.join(&*name.finalize().to_hex());
    let whole = folder.join(".whole");
    if !whole.exists() {
        // Checking what is read is the most work, so several files are done at once.
        let (next, workers) = (AtomicUsize::new(0), std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
        let unpack = || {
            while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                let file = folder.join(path);
                std::fs::create_dir_all(file.parent().unwrap_or(&folder))?;
                pack.unpack(path, &file)?;
            }
            Ok::<_, std::io::Error>(())
        };
        std::thread::scope(|scope| {
            let running: Vec<_> = (0..workers).map(|_| scope.spawn(unpack)).collect();
            running.into_iter().try_for_each(|thread| thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
        })?;
        // Written last, so that a start that was cut short is made again.
        std::fs::create_dir_all(&folder)?;
        std::fs::write(whole, "")?;
    }
    // The other cooked files say themselves when they are damaged. Without this one nobody would know of them.
    if let Some((path, bytes)) = index
        && std::fs::read(folder.join(path)).ok().as_ref() != Some(&bytes)
    {
        std::fs::write(folder.join(path), bytes)?;
    }
    Ok(Some(folder))
}

/// Writes one of the files again that [`unpack_models`] has put into `folder`. Whoever still reads the old one can.
#[cfg(all(feature = "nanite", feature = "scripting"))]
fn unpack_again(pack: &std::path::Path, folder: &std::path::Path, file: &std::path::Path) -> bool {
    let Ok(name) = file.strip_prefix(folder) else { return false };
    let name = name.to_string_lossy().replace('\\', "/");
    let new = file.with_extension("tmp");
    let done = open_pack(pack).and_then(|pack| pack.unpack(&name, &new)).and_then(|()| std::fs::rename(&new, file));
    if done.is_err() {
        _ = std::fs::remove_file(&new);
    }
    done.is_ok()
}

/// Extracts `entry_scene: "..."` from a `project.hor` manifest if present.
#[cfg(feature = "scripting")]
fn entry_scene_from_manifest(files: &dyn ProjectFiles) -> Option<String> {
    let bytes = files.read("project.hor").ok()?;
    let text = String::from_utf8(bytes).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("entry_scene") else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        let value = rest.trim().trim_end_matches(',').trim();
        let unquoted = value.strip_prefix('"').and_then(|s| s.strip_suffix('"'))?;
        if !unquoted.is_empty() {
            return Some(unquoted.to_owned());
        }
    }
    None
}

#[cfg(feature = "scripting")]
fn status_json(status: &TimeTravelStatus) -> bridge::json::Value {
    bridge::json::json!({
        "tick": status.tick,
        "paused": status.paused,
        "range": status.range.map(|(lo, hi)| [lo, hi]),
        "fault": status.fault.as_ref().map(|f| bridge::json::json!({
            "tick": f.tick,
            "typeName": f.type_name,
            "hook": f.hook,
            "path": f.path,
            "line": f.line,
            "message": f.message,
        })),
    })
}

#[cfg(feature = "scripting")]
fn parse_sources(args: &bridge::json::Value) -> Result<Vec<ScriptSource>, String> {
    let items = args
        .get("sources")
        .and_then(bridge::json::Value::as_array)
        .ok_or("missing 'sources' array")?;
    let mut sources = Vec::with_capacity(items.len());
    for item in items {
        let path = item
            .get("path")
            .and_then(bridge::json::Value::as_str)
            .ok_or("source entry missing 'path'")?;
        let text = item
            .get("text")
            .and_then(bridge::json::Value::as_str)
            .ok_or("source entry missing 'text'")?;
        sources.push(ScriptSource::new(path, text));
    }
    Ok(sources)
}

/// Entity ids on the wire, as the authoring messages give them.
#[cfg(feature = "scripting")]
fn wire_id(id: EntityId) -> u64 {
    (u64::from(id.generation()) << 32) | id.index() as u64
}

#[cfg(feature = "scripting")]
fn script_value(value: &bridge::json::Value) -> Value {
    use bridge::json::Value as Json;
    match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or(0.0)),
        Json::String(s) => Value::String(s.as_str().into()),
        Json::Array(items) => Value::Array(items.iter().map(script_value).collect()),
        Json::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), script_value(value)))
                .collect(),
        ),
    }
}

/// The names that lead to an entity of the scene, also to one that an editor has put there while the game ran.
#[cfg(feature = "scripting")]
fn scene_path<'a>(host: &'a GameplayHost, world: &'a World, id: EntityId) -> Option<&'a str> {
    let added = || world.resources.get::<horizon::AddedToScene>()?.0.get(&id).map(String::as_str);
    host.scene_path(id).or_else(added)
}

/// The entity `args.entity` names: its id, or its name or scene path.
#[cfg(feature = "scripting")]
fn entity_argument(
    host: &GameplayHost,
    world: &World,
    args: &bridge::json::Value,
) -> Result<EntityId, String> {
    let wanted = args.get("entity").ok_or("missing 'entity'")?;
    let found = match wanted.as_u64() {
        Some(id) => world.iter().map(|(e, _)| e).find(|&e| wire_id(e) == id),
        None => {
            let name = wanted.as_str().ok_or("'entity' must be an id or a name")?;
            world
                .iter()
                .map(|(e, _)| e)
                .find(|&e| scene_path(host, world, e) == Some(name))
                .or_else(|| world.find(name))
        }
    };
    found.ok_or_else(|| format!("unknown entity {wanted}"))
}

#[cfg(feature = "scripting")]
fn trail_json(trail: &[TrailPose]) -> bridge::json::Value {
    trail
        .iter()
        .map(|pose| {
            bridge::json::json!({
                "tick": pose.tick,
                "x": pose.position.x,
                "y": pose.position.y,
                "rotation": pose.rotation,
                "space": pose.space.map(|space| space.position.to_array()),
            })
        })
        .collect::<Vec<_>>()
        .into()
}

#[cfg(feature = "scripting")]
fn replay_change(args: &bridge::json::Value) -> Result<ReplayChange, String> {
    let scripts = match args.get("sources") {
        Some(_) => parse_sources(args)?,
        None => Vec::new(),
    };
    let fields = args
        .get("overrides")
        .and_then(bridge::json::Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|item| {
            let text = |key: &str| {
                item.get(key)
                    .and_then(bridge::json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("override missing '{key}'"))
            };
            Ok(FieldOverride {
                instance: text("instance")?,
                field: text("field")?,
                value: script_value(item.get("value").ok_or("override missing 'value'")?),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(ReplayChange { scripts, fields })
}

/// What is at a point of the game view: `x`, `y` in its pixels, or `world_x`, `world_y`.
#[cfg(feature = "scripting")]
fn pick_at(
    host: &mut GameplayHost,
    world: &mut World,
    viewport: Rect,
    dt: f32,
    args: &bridge::json::Value,
) -> Result<bridge::json::Value, String> {
    let number = |key: &str| args.get(key).and_then(bridge::json::Value::as_f64);
    let point = match (
        number("world_x"),
        number("world_y"),
        number("x"),
        number("y"),
    ) {
        (Some(x), Some(y), _, _) => Vec2::new(x as f32, y as f32),
        (_, _, Some(x), Some(y)) => {
            let default = Camera2D::new(viewport.size());
            let camera = match world.resources.get::<EditorCamera2D>() {
                Some(editor) => editor.apply_to(default),
                None => world
                    .resources
                    .get::<ActiveCamera2D>()
                    .map_or(default, |active| active.camera),
            };
            camera.screen_to_world(Vec2::new(x as f32, y as f32), viewport)
        }
        _ => return Err("pick_at needs 'world_x' and 'world_y', or 'x' and 'y'".into()),
    };
    if args.get("pause").and_then(bridge::json::Value::as_bool) == Some(true) {
        host.pause();
    }
    let picked = Pick2D::extract(world, Affine2::IDENTITY)
        .pick_point(point)
        .into_iter()
        .next();
    let entity = picked.and_then(|id| {
        let name = world.entity(id)?.name.clone();
        let writer = host.last_pose_writer(world, dt, id).map(|w| {
            bridge::json::json!({
                "path": w.path,
                "line": w.line,
                "hook": w.hook,
                "tick": w.tick,
            })
        });
        Some(bridge::json::json!({
            "entityId": wire_id(id),
            "entityName": name,
            "scenePath": scene_path(host, world, id),
            "prefab": host.declared_prefab(id),
            "lastPoseWriter": writer,
        }))
    });
    Ok(bridge::json::json!({
        "status": status_json(&host.time_travel_status()),
        "world": [point.x, point.y],
        "picked": entity,
    }))
}

#[cfg(feature = "scripting")]
fn handle_time_travel(
    host: &mut GameplayHost,
    world: &mut World,
    dt: f32,
    viewport: Rect,
    op: &str,
    args: &bridge::json::Value,
) -> Result<bridge::json::Value, String> {
    match op {
        "pick_at" => pick_at(host, world, viewport, dt, args),
        "entities" => {
            let entities: Vec<bridge::json::Value> = world
                .iter()
                .map(|(id, entity)| {
                    bridge::json::json!({
                        "entityId": wire_id(id),
                        "name": entity.name,
                        "parentId": entity.parent().map(wire_id),
                        "scenePath": scene_path(host, world, id),
                    })
                })
                .collect();
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "entities": entities,
            }))
        }
        "entity_trail" => {
            let entity = entity_argument(host, world, args)?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "entityId": wire_id(entity),
                "trail": trail_json(&host.entity_trail(entity)),
            }))
        }
        "preview_replay" | "replay_from_tick" => {
            let entity = entity_argument(host, world, args)?;
            let from = args
                .get("tick")
                .and_then(bridge::json::Value::as_u64)
                .ok_or("missing 'tick'")?;
            let change = replay_change(args)?;
            let run = if op == "preview_replay" {
                host.preview_replay(world, dt, entity, from, &change)
            } else {
                host.replay_from_tick(world, dt, entity, from, &change)
            }
            .map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "entityId": wire_id(entity),
                "fromTick": run.from_tick,
                "toTick": run.to_tick,
                "before": trail_json(&run.before),
                "after": trail_json(&run.after),
                "fault": run.fault.as_ref().map(|f| bridge::json::json!({
                    "tick": f.tick,
                    "path": f.path,
                    "line": f.line,
                    "message": f.message,
                })),
            }))
        }
        // What the history ribbon draws: the ticks with a key press and the pinned values now.
        "ribbon" => {
            let after = args
                .get("after")
                .and_then(bridge::json::Value::as_u64)
                .unwrap_or(0);
            let values: bridge::json::Map<String, bridge::json::Value> = args
                .get("names")
                .and_then(bridge::json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(bridge::json::Value::as_str)
                .filter_map(|name| Some((name.to_owned(), host.named_value(name)?.into())))
                .collect();
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "pressed": host.pressed_ticks(after),
                "values": values,
            }))
        }
        "status" => Ok(status_json(&host.time_travel_status())),
        "pause" => {
            host.pause();
            Ok(status_json(&host.time_travel_status()))
        }
        "resume" => {
            host.resume();
            Ok(status_json(&host.time_travel_status()))
        }
        "step" => {
            host.step_forward(world, dt, &TickInput::default())
                .map_err(|e| e.to_string())?;
            Ok(status_json(&host.time_travel_status()))
        }
        "step_back" => {
            let ticks = args
                .get("ticks")
                .and_then(bridge::json::Value::as_u64)
                .unwrap_or(1);
            host.step_back(world, ticks).map_err(|e| e.to_string())?;
            Ok(status_json(&host.time_travel_status()))
        }
        "rewind_to_tick" => {
            let tick = args
                .get("tick")
                .and_then(bridge::json::Value::as_u64)
                .ok_or("missing 'tick'")?;
            host.rewind_to_tick(world, tick)
                .map_err(|e| e.to_string())?;
            Ok(status_json(&host.time_travel_status()))
        }
        "heatmap" => {
            let lines: Vec<bridge::json::Value> = host
                .heatmap()
                .into_iter()
                .map(|l| {
                    bridge::json::json!({
                        "path": l.path,
                        "line": l.line,
                        "executions": l.executions,
                        "allocations": l.allocations,
                    })
                })
                .collect();
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "lines": lines,
            }))
        }
        "reload_scripts" => {
            let sources = parse_sources(args)?;
            let report = host
                .reload_scripts(world, &sources)
                .map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "report": {
                    "migrated": report.migrated,
                    "retained": report.retained,
                    "reloadHooks": report.reload_hooks,
                    "behaviours": report.behaviours,
                }
            }))
        }
        "fix_and_resume" => {
            let sources = parse_sources(args)?;
            let report = host
                .fix_and_resume(world, dt, &sources)
                .map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "report": {
                    "migrated": report.migrated,
                    "retained": report.retained,
                    "reloadHooks": report.reload_hooks,
                    "behaviours": report.behaviours,
                }
            }))
        }
        other => Err(format!("unknown time_travel op '{other}'")),
    }
}

fn manifest_name(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("name:") {
            let val = rest.trim().trim_end_matches(',').trim();
            let unquoted = val
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(val)
                .trim();
            if !unquoted.is_empty() {
                return Some(unquoted.to_owned());
            }
        }
    }
    None
}

fn clean_window_title(project_name: Option<&str>, scene_name: &str) -> String {
    fn strip_verbatim(s: &str) -> &str {
        s.strip_prefix(r"\\?\").unwrap_or(s).trim()
    }
    if let Some(name) = project_name.map(strip_verbatim).filter(|s| !s.is_empty()) {
        return name.to_owned();
    }
    let scene = strip_verbatim(scene_name);
    if !scene.is_empty() {
        return scene.to_owned();
    }
    "Horizon Player".to_owned()
}

/// How long a game waits for the debugger it was started for.
#[cfg(feature = "scripting")]
const DEBUGGER_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

struct Player {
    title: String,
    assets: SceneAssets,
    scene: Arc<SceneSpec>,
    /// For a game without scripts, whose host has one of its own.
    registry: Registry,
    #[cfg(feature = "scripting")]
    gameplay: Option<Rc<RefCell<GameplayHost>>>,
    #[cfg(feature = "scripting")]
    input_binder: Option<InputBinder>,
    #[cfg(feature = "scripting")]
    last_fault: Rc<RefCell<Option<ScriptFault>>>,
    /// Whether the scripts have the mouse locked. It is free while one of them is stopped.
    #[cfg(feature = "scripting")]
    has_mouse: bool,
    /// Whether the scripts did the half of a tick that comes before the world's step.
    #[cfg(feature = "scripting")]
    mid_tick: bool,
    result: Rc<RefCell<Result<(), String>>>,
    fixed_ticks: Rc<Cell<u32>>,
}

#[cfg(feature = "scripting")]
impl Player {
    fn fault(&self, fault: ScriptFault) {
        eprintln!("horizon-player: script fault: {fault}");
        *self.last_fault.borrow_mut() = Some(fault);
    }

    /// Goes on with the tick a debugger stopped in. Returns whether a new one may begin.
    fn go_on(&mut self, host: &mut GameplayHost, ctx: &mut Scene2DContext<'_>) -> bool {
        let went = host.go_on(ctx.world);
        if self.has_mouse && !host.is_stopped() {
            ctx.commands.grab_pointer(true);
        }
        match went {
            Ok(Went::Stopped) => self.hold(ctx),
            Ok(Went::ToWorld) => {
                self.mid_tick = true;
                self.fixed_ticks.set(self.fixed_ticks.get().saturating_add(1));
            }
            Ok(Went::ToEnd) => {
                self.tick_done(host, ctx);
                return true;
            }
            Err(fault) => self.fault(fault),
        }
        false
    }

    /// A debugger stopped a script. The player draws on and answers it, and nothing in the game moves.
    fn hold(&self, ctx: &mut Scene2DContext<'_>) {
        ctx.commands.hold_step();
        if self.has_mouse {
            ctx.commands.grab_pointer(false);
        }
    }

    fn tick_done(&mut self, host: &mut GameplayHost, ctx: &mut Scene2DContext<'_>) {
        let printed = host.take_output();
        if !printed.is_empty() {
            print!("{printed}");
        }
        #[cfg(feature = "nanite")]
        {
            if let Some(on) = host.take_mouse_capture() {
                self.has_mouse = on;
                ctx.commands.grab_pointer(on);
            }
            let look = host.pipeline3d();
            let resources = &mut ctx.world.resources;
            if resources.get::<horizon::gameplay::Pipeline3D>().copied().unwrap_or_default() != look {
                resources.insert(look);
            }
            let sounds = host.take_sounds();
            if !sounds.is_empty() {
                let requests = ctx.world.resources.get_or_default::<horizon::sound3d::SoundRequests3D>();
                for sound in sounds {
                    if sound.play { requests.play(sound.entity) } else { requests.stop(sound.entity) }
                }
            }
        }
        #[cfg(not(feature = "nanite"))]
        let _ = ctx;
    }
}

impl Scene2DApp for Player {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        if !self.title.is_empty() {
            ctx.commands.set_title(self.title.clone());
        }
        ctx.world.resources.insert(self.assets.clone());
        #[cfg(feature = "scripting")]
        let host = self.gameplay.as_ref().map(|host| host.borrow());
        #[cfg(feature = "scripting")]
        let registry = host.as_ref().map_or(&self.registry, |host| host.registry());
        #[cfg(not(feature = "scripting"))]
        let registry = &self.registry;
        let report = self.scene.apply_with(ctx.world, registry, Some(&self.assets));
        #[cfg(feature = "gameplay")]
        if let Some(Value::Vector(xy)) = setting(&self.scene, "gravity")
            && let [x, y] = xy.as_slice()
        {
            ctx.world
                .resources
                .get_or_default::<horizon::physics2d::PhysicsWorld2D>()
                .world
                .set_gravity(horizon::glam::Vec2::new(*x, *y));
        }
        #[cfg(all(feature = "nanite", feature = "scripting"))]
        horizon::gameplay::set_scene_gravity(ctx.world, &self.scene);
        if !report.is_clean() {
            let error = format!("scene application failed: {report:?}");
            eprintln!("horizon-player: {error}");
            *self.result.borrow_mut() = Err(error);
            ctx.commands.exit();
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(binder) = &mut self.input_binder {
            binder.observe(ctx.input);
        }
    }

    fn fixed_update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone() {
            let mut host = gameplay.borrow_mut();
            if host.awaits_debugger() {
                return ctx.commands.hold_step();
            }
            if host.is_stopped() && !self.go_on(&mut host, ctx) {
                return;
            }
            if host.time_travel_status().paused || host.fault().is_some() {
                return;
            }
            let input = match &mut self.input_binder {
                Some(binder) => binder.take_tick_input_for(ctx.input, dt),
                None => TickInput::default(),
            };
            if let Err(fault) = host.begin_tick(ctx.world, &input) {
                return self.fault(fault);
            }
            if let Err(fault) = host.fixed_tick(ctx.world, dt, &input) {
                return self.fault(fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.mid_tick = true;
        }
        self.fixed_ticks
            .set(self.fixed_ticks.get().saturating_add(1));
    }

    fn fixed_step_done(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone()
            && std::mem::take(&mut self.mid_tick)
        {
            let mut host = gameplay.borrow_mut();
            if let Err(fault) = host.end_tick(ctx.world, dt) {
                self.fault(fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.tick_done(&mut host, ctx);
        }
    }
}

fn setting<'a>(scene: &'a SceneSpec, name: &str) -> Option<&'a Value> {
    scene
        .properties
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// Holds the game at its first moment until its models are there. Nothing collides with a model before that, and ticks
/// without a window go by so quickly that a character would fall through the ground.
#[cfg(feature = "nanite")]
fn wait_for_models(engine: &mut GameEngine) {
    use std::time::{Duration, Instant};
    // For a large level that is cooked for the first time.
    const LONGEST: Duration = Duration::from_secs(900);
    let began = Instant::now();
    let paused = std::mem::replace(&mut engine.scenes.paused, true);
    loop {
        // A frame asks for the models it would show.
        engine.tick(0.0);
        if !engine.is_loading_models() || engine.exiting() {
            break;
        }
        if began.elapsed() > LONGEST {
            eprintln!("horizon-player: after {} s models are still missing, the game starts without them", LONGEST.as_secs());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.scenes.paused = paused;
}

fn replay(
    world: &mut World,
    scope: SceneAssets,
    #[cfg(feature = "scripting")] gameplay: Option<&Rc<RefCell<GameplayHost>>>,
    ticks: u32,
    dt: f32,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "scripting")]
    if let Some(gameplay) = gameplay {
        let mut host = gameplay.borrow_mut();
        host.record_history((ticks as usize).saturating_add(4));
        let start = host.tick();
        host.begin_tick(world, &TickInput::default())
            .map_err(|f| f.to_string())?;
        for _ in 0..ticks {
            host.step(world, dt, &TickInput::default())
                .map_err(|f| f.to_string())?;
        }
        // Compare the entire `WORLD` (HZWSNAP1) snapshot + `VM` heap/coroutine state image
        // byte-for-byte. (Cumulative VM line execution counters keep incrementing across re-runs
        // because `Vm::restore` does not zero profiler counters.) The first counter record has no
        // line break before it, so it is cut off separately.
        let state_bytes =
            |host: &GameplayHost, world: &World| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
                let full = host.state_digest(world)?;
                let mut cut = full
                    .windows(6)
                    .position(|w| w == b"\nline ")
                    .unwrap_or(full.len());
                let head = &full[..cut];
                let digits = head.iter().rev().take_while(|b| b.is_ascii_digit()).count();
                if digits > 0 && head[..head.len() - digits].ends_with(b" allocs") {
                    cut = head.windows(5).rposition(|w| w == b"line ").unwrap_or(cut);
                }
                Ok(full[..cut].to_vec())
            };
        let expected = state_bytes(&host, world)?;
        host.rewind_to_tick(world, start)?;
        for _ in 0..ticks {
            host.step(world, dt, &TickInput::default())
                .map_err(|f| f.to_string())?;
        }
        let actual = state_bytes(&host, world)?;
        if expected != actual {
            let at = expected
                .iter()
                .zip(actual.iter())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| expected.len().min(actual.len()));
            let slice = |buf: &[u8]| {
                let s = at.saturating_sub(24);
                let e = (at + 48).min(buf.len());
                String::from_utf8_lossy(&buf[s..e]).into_owned()
            };
            return Err(format!(
                "replay snapshot differs at byte {at} (len {} vs {}):\n  expected: {:?}\n  actual:   {:?}",
                expected.len(),
                actual.len(),
                slice(&expected),
                slice(&actual),
            )
            .into());
        }
        println!(
            "replay verified over {ticks} ticks ({} identical world+vm bytes)",
            actual.len()
        );
        return Ok(());
    }
    let codecs = standard_snapshot_codecs(Some(scope))?;
    let initial = world.snapshot(&codecs)?;
    let advance = |world: &mut World| -> Result<WorldSnapshot, Box<dyn std::error::Error>> {
        for _ in 0..ticks {
            world.fixed_update(dt);
            world.capture_transforms();
        }
        Ok(world.snapshot(&codecs)?)
    };
    let expected = advance(world)?;
    world.restore(&initial, &codecs)?;
    let actual = advance(world)?;
    if expected.as_bytes() != actual.as_bytes() {
        return Err("replay snapshot differs from the first run".into());
    }
    println!(
        "replay verified over {ticks} ticks ({} identical snapshot bytes)",
        actual.as_bytes().len()
    );
    Ok(())
}

struct Loaded {
    engine: GameEngine,
    game: Scene2D<Player>,
    scope: SceneAssets,
    #[cfg(feature = "scripting")]
    gameplay: Option<Rc<RefCell<GameplayHost>>>,
    result: Rc<RefCell<Result<(), String>>>,
    fixed_ticks: Rc<Cell<u32>>,
    dt: f32,
}

fn load(options: &Options) -> Result<Loaded, Box<dyn std::error::Error>> {
    #[cfg(feature = "nanite")]
    #[cfg_attr(not(feature = "scripting"), expect(unused_mut))]
    let mut models = options.project.clone();
    // The IDE behind a bridge reloads scripts and counts their lines, which only the VM can.
    #[cfg(feature = "scripting")]
    let wants_native = !options.vm && options.bridge.is_none();
    #[cfg(feature = "scripting")]
    let (content_source, path, script_project, manifest_actions, pack_name, image): (
        Arc<dyn horizon::content::ContentSource>,
        String,
        ScriptProject,
        Vec<String>,
        Option<String>,
        Option<Vec<u8>>,
    ) = if let Some(pack_path) = &options.pack {
        let pack = open_pack(pack_path)?;
        let path = options
            .scene
            .clone()
            .or_else(|| pack.entry_scene())
            .or_else(|| entry_scene_from_manifest(&pack))
            .ok_or("pack does not specify an entry_scene (pass --scene)")?;
        let actions = pack
            .read("project.hor")
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|t| parse_manifest_actions(&t))
            .unwrap_or_default();
        let scripts = ScriptProject::scan(&pack);
        #[cfg(feature = "nanite")]
        {
            // Without a folder of the user's the game still starts, with its sky and lights.
            if let Ok(cache) = horizon::desktop::PlatformPaths::cache("Horizon") {
                models = unpack_models(&pack, &cache.join("games"))?;
            }
        }
        let source = pack.source().content();
        let name = pack.name();
        let image = wants_native.then(|| native_image(&pack)).flatten();
        (source, path, scripts, actions, name, image)
    } else {
        let project = options
            .project
            .as_ref()
            .ok_or("missing --project")?
            .canonicalize()?;
        let files = DirFiles(project.clone());
        let path = if let Some(scene) = &options.scene {
            let scene_path = project.join(scene).canonicalize()?;
            let relative = scene_path
                .strip_prefix(&project)
                .map_err(|_| "scene path must be inside the project")?;
            relative
                .to_str()
                .ok_or("scene path must be UTF-8")?
                .replace('\\', "/")
        } else {
            entry_scene_from_manifest(&files)
                .ok_or("missing --scene (and project.hor has no entry_scene)")?
        };
        let manifest_text = files
            .read("project.hor")
            .ok()
            .and_then(|b| String::from_utf8(b).ok());
        let actions = manifest_text
            .as_deref()
            .map(parse_manifest_actions)
            .unwrap_or_default();
        let project_name = manifest_text.as_deref().and_then(manifest_name);
        let scripts = ScriptProject::scan(&files);
        let image = wants_native.then(|| native_image(&files)).flatten();
        let source: Arc<dyn horizon::content::ContentSource> =
            Arc::new(DiskSource::with_root(project));
        (source, path, scripts, actions, project_name, image)
    };
    #[cfg(not(feature = "scripting"))]
    let (content_source, path, pack_name): (
        Arc<dyn horizon::content::ContentSource>,
        String,
        Option<String>,
    ) = {
        let project = options
            .project
            .as_ref()
            .ok_or("missing --project")?
            .canonicalize()?;
        let scene = options.scene.as_ref().ok_or("missing --scene")?;
        let scene_path = project.join(scene).canonicalize()?;
        let relative = scene_path
            .strip_prefix(&project)
            .map_err(|_| "scene path must be inside the project")?;
        let path = relative
            .to_str()
            .ok_or("scene path must be UTF-8")?
            .replace('\\', "/");
        (Arc::new(DiskSource::with_root(project)), path, None)
    };

    let mut registry = Registry::standard();
    if let Ok(mut manifest) = content_source.open_read("project.hor") {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut manifest, &mut text)?;
        registry.set_layers(project_layers(&text));
    }
    let assets = Assets2D::new(Arc::new(ContentStore::new(content_source)));
    let scope = SceneAssets::new(&assets, &path);
    let scene = scope.scene_spec(&path)?;
    #[cfg(feature = "scripting")]
    let is_3d = script_project.is_3d;
    #[cfg(feature = "scripting")]
    let gameplay = if !script_project.scripts.is_empty() {
        let scripts_scope = Some(scope.clone());
        let mut host = match &image {
            Some(image) => GameplayHost::for_project_with_image(script_project, scripts_scope, image)?,
            None => GameplayHost::for_project(script_project, scripts_scope)?,
        };
        if let Some((why, image)) = host.rebuilt_image() {
            eprintln!("horizon-player: NativeAOT image made again: {why}");
            // A pack is as it was cooked, a project folder keeps the new one for the next start.
            if options.pack.is_none()
                && let Some(project) = &options.project
                && let Err(error) = std::fs::write(project.join(native_entry()), image)
            {
                eprintln!("horizon-player: the new image is not kept: {error}");
            }
        }
        if let ScriptTier::Declined(why) = host.tier() {
            eprintln!("horizon-player: NativeAOT image not used: {why}");
        }
        if options.bridge.is_some() {
            host.record_history(256);
            host.await_debugger(options.wait_for_debugger);
        } else if options.headless_ticks.is_none() {
            // Nobody is there who could mend a script, so a player goes on playing.
            host.go_on_after_faults();
        }
        Some(Rc::new(RefCell::new(host)))
    } else {
        None
    };

    let title = clean_window_title(pack_name.as_deref(), scene.name.as_str());
    let mut config = EngineConfig::new(&title, 1280, 720);
    if let Some(tick_rate) = setting(&scene, "tick_rate").and_then(Value::as_f64) {
        if !(1.0..=1000.0).contains(&tick_rate) || tick_rate.fract() != 0.0 {
            return Err("tick_rate must be an integer between 1 and 1000".into());
        }
        config.physics_hz = tick_rate as u32;
    }
    if let Some(clear) = setting(&scene, "clear").and_then(Value::as_f64) {
        if !(0.0..=16_777_215.0).contains(&clear) || clear.fract() != 0.0 {
            return Err("clear must be an RGB color from 0x000000 to 0xffffff".into());
        }
        let clear = clear as u32;
        config.clear_color = Color::rgb8((clear >> 16) as u8, (clear >> 8) as u8, clear as u8);
    }
    let dt = 1.0 / config.physics_hz as f32;
    if options.headless_ticks.is_some() {
        config.max_catch_up = 1;
        config.max_delta = dt.next_up();
    }
    let mut engine = GameEngine::new(config.clone());
    // Without it a 3D scene has its sky and lights and nothing else.
    #[cfg(feature = "nanite")]
    if let Some(models) = &models {
        use horizon::{assets3d::CookService, core::threading::WorkScheduler, scene3d::Meshes3D};
        let work = WorkScheduler::new(4);
        #[cfg(feature = "scripting")]
        let service = if let Some(pack) = options.pack.clone() {
            let folder = models.clone();
            CookService::of_game(models, work, move |file| unpack_again(&pack, &folder, file))
        } else {
            CookService::new(models, work)
        };
        #[cfg(not(feature = "scripting"))]
        let service = CookService::new(models, work);
        engine.resources.insert(Meshes3D::new(service));
    }
    #[cfg(feature = "nanite")]
    if options.headless_ticks.is_none() {
        engine.resources.insert(horizon::scene3d::StartWithRenderer3D::default());
    }
    #[cfg(feature = "audio")]
    if options.headless_ticks.is_none() {
        use horizon::sound::{AudioConfig, GameEngineAudioExt};
        engine.install_audio(AudioConfig::auto());
    }
    if let Some(endpoint) = &options.bridge {
        let mut link = bridge::spawn_io_pump(bridge::connect_endpoint(endpoint)?)?;
        end_with_the_editor(link.clone());
        let hello = link.send(&BridgeMessage::Hello(HelloMessage {
            protocol_version: bridge::PROTOCOL_VERSION,
            pid: std::process::id() as i32,
            process_name: "horizon-player".into(),
            scene_name: title.clone(),
            width: config.window.size[0] as i32,
            height: config.window.size[1] as i32,
            external_memory_kind: None,
            hdr: None,
            debugger: Some("hidl".into()),
        }));
        if let Err(e) = hello {
            eprintln!("horizon-player: the editor left while the game loaded: {e}");
        }
        let local = LocalBridge::new(link).with_authoring();
        #[cfg(feature = "scripting")]
        let local = if let Some(host_rc) = gameplay.clone() {
            let lent = host_rc.clone();
            let local = local.with_registry(move |work| work(lent.borrow().registry()));
            let (scripts, root) = (host_rc.clone(), options.project.clone());
            let root = root.and_then(|root| Some(root.canonicalize().ok()?.to_str()?.trim_start_matches(r"\\?\").to_owned()));
            let mut began = None;
            let local = local.with_debugger(move |engine, message| {
                let mut host = scripts.borrow_mut();
                if host.awaits_debugger() {
                    let waited = began.get_or_insert_with(std::time::Instant::now).elapsed();
                    match DEBUGGER_LIMIT.checked_sub(waited) {
                        // No frame comes by itself while the game stands still.
                        Some(rest) => engine.scenes.commands.request_redraw_after(rest),
                        None => {
                            let limit = DEBUGGER_LIMIT.as_secs();
                            eprintln!("horizon-player: no debugger came within {limit} s, the game starts without waiting");
                            host.await_debugger(false);
                        }
                    }
                }
                if let Some(message) = message {
                    host.debug_message(root.as_deref(), message);
                }
                let goes_on = match host.is_stopped() {
                    true => host.may_go_on(),
                    false => !host.awaits_debugger(),
                };
                if goes_on {
                    engine.scenes.release();
                }
                host.take_debug_messages()
            });
            local.with_time_travel(move |engine, op, args| {
                let viewport = engine.viewport();
                let world = engine.scenes.world_mut().ok_or("no active scene")?;
                let mut host = host_rc.borrow_mut();
                let reply = handle_time_travel(&mut host, world, dt, viewport, op, args);
                engine.scenes.commands.request_frame();
                reply
            })
        } else {
            local
        };
        engine.resources.insert(local);
    }
    let result = Rc::new(RefCell::new(Ok(())));
    let fixed_ticks = Rc::new(Cell::new(0));
    #[cfg(feature = "scripting")]
    let last_fault = Rc::new(RefCell::new(None));
    let game = Scene2D::new(
        Player {
            title: title.clone(),
            assets: scope.clone(),
            scene: scene.clone(),
            registry,
            #[cfg(feature = "scripting")]
            gameplay: gameplay.clone(),
            #[cfg(feature = "scripting")]
            input_binder: options
                .headless_ticks
                .is_none()
                .then(|| InputBinder::new(manifest_actions))
                .map(|binder| if is_3d { binder.in_3d() } else { binder }),
            #[cfg(feature = "scripting")]
            last_fault,
            #[cfg(feature = "scripting")]
            has_mouse: false,
            #[cfg(feature = "scripting")]
            mid_tick: false,
            result: result.clone(),
            fixed_ticks: fixed_ticks.clone(),
        },
        &config,
    )
    .with_render_extraction();
    Ok(Loaded {
        engine,
        game,
        scope,
        #[cfg(feature = "scripting")]
        gameplay,
        result,
        fixed_ticks,
        dt,
    })
}

/// The game of an editor that crashed or was ended has nobody who could stop it. A thread looks, because
/// the game may be paused, wait for a debugger or hang in a script. A debugger that leaves keeps the link.
fn end_with_the_editor(link: bridge::MemoryLink) {
    std::thread::spawn(move || {
        while !link.is_closed() {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        std::process::exit(0);
    });
}

/// Writes the NativeAOT image of a game's scripts.
#[cfg(feature = "scripting")]
fn emit_hni(options: &Options, output: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let started = std::time::Instant::now();
    let project = match (&options.pack, &options.project) {
        (Some(pack), _) => ScriptProject::scan(&open_pack(pack)?),
        (None, Some(project)) => ScriptProject::scan(&DirFiles(project.canonicalize()?)),
        (None, None) => return Err("missing --project or --pack".into()),
    };
    if project.scripts.is_empty() {
        return Err("the game has no scripts".into());
    }
    let build = build_native_image_for(&project)?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, &build.image)?;
    println!(
        "wrote NativeAOT image {} ({} bytes, {} of {} functions native, {:.1} ms)",
        output.display(),
        build.image.len(),
        build.native_count(),
        build.functions.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    Ok(())
}

fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "scripting")]
    if let Some(output) = &options.emit_hni {
        return emit_hni(&options, output);
    }
    #[cfg(target_os = "macos")]
    if options.headless_ticks.is_none() {
        let window = EngineConfig::new("Horizon Player", 1280, 720).window;
        horizon::run_stock_player(window, move |extent, scale| {
            let Loaded {
                mut engine,
                game,
                result,
                ..
            } = load(&options).map_err(|error| error.to_string())?;
            engine.resize(extent, scale);
            engine.start(game);
            result.borrow().clone()?;
            Ok(engine)
        })?;
        return Ok(());
    }
    let Loaded {
        mut engine,
        game,
        scope,
        #[cfg(feature = "scripting")]
        gameplay,
        result,
        fixed_ticks,
        dt,
    } = load(&options)?;
    if let Some(ticks) = options.headless_ticks {
        engine.start(game);
        result.borrow().clone()?;
        #[cfg(feature = "nanite")]
        wait_for_models(&mut engine);
        for _ in 0..ticks {
            if engine.exiting() {
                break;
            }
            engine.tick(dt.next_up());
        }
        let world = engine.scenes.world_mut().ok_or("scene did not start")?;
        let completed = fixed_ticks.get();
        #[cfg(feature = "scripting")]
        let script_summary = gameplay
            .as_ref()
            .map(|h| format!(" ({} script instances)", h.borrow().instance_count()))
            .unwrap_or_default();
        #[cfg(feature = "scripting")]
        if let Some(host) = &gameplay {
            println!("scripts: {}", host.borrow().tier());
        }
        #[cfg(not(feature = "scripting"))]
        let script_summary = String::new();
        println!(
            "loaded {} entities{script_summary} and ran {completed} headless ticks",
            world.iter().count()
        );
        if completed != ticks && options.verify_replay.is_some() {
            return Err(
                format!("replay needs {ticks} initial ticks, completed {completed}").into(),
            );
        }
        if let Some(ticks) = options.verify_replay {
            replay(
                world,
                scope,
                #[cfg(feature = "scripting")]
                gameplay.as_ref(),
                ticks,
                dt,
            )?;
        }
    } else {
        engine.run(game)?;
        result.borrow().clone()?;
    }
    Ok(())
}

/// A published game that somebody started by hand. Nobody reads there what it prints: its console closes with it, or
/// there is none. A test, a script and Hex read what it prints and get no window.
fn started_by_hand(options: &Options, unseen: bool) -> bool {
    use std::io::IsTerminal;
    if options.pack.is_none() || options.bridge.is_some() || options.headless_ticks.is_some() {
        return false;
    }
    opened_from_desktop(unseen) || std::io::stderr().is_terminal()
}

/// Nothing of what the program prints can be seen anywhere.
fn opened_from_desktop(unseen: bool) -> bool {
    // What the Finder opens belongs to launchd.
    #[cfg(target_os = "macos")]
    if std::os::unix::process::parent_id() == 1 {
        return true;
    }
    unseen
}

/// Tells in a window of the system why the game ended.
fn tell(title: &str, why: &str, log: Option<&std::path::Path>) {
    use horizon::ui::platform::PlatformDialogs;
    PlatformDialogs::register_native();
    PlatformDialogs::show_error(title, &for_the_player(why, log));
}

/// The reason, what helps against it, and where to read more.
fn for_the_player(why: &str, log: Option<&std::path::Path>) -> String {
    let mut said = why.to_owned();
    if let Some(first) = said.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    #[cfg(feature = "scripting")]
    if why.starts_with(Pack::DAMAGED) {
        said += ".\n\nCopy or download the whole game again.";
    }
    if let Some(log) = log {
        said += &format!("\n\nWhat the game printed is in {}", log.display());
    }
    said
}

fn main() -> ExitCode {
    #[cfg(windows)]
    let output::Output { log, unseen } = output::open();
    #[cfg(not(windows))]
    let (log, unseen): (Option<PathBuf>, bool) = (None, false);
    let log = log.as_deref();
    let mut by_hand = false;
    let result = match options() {
        Ok(Some(options)) => {
            by_hand = started_by_hand(&options, unseen);
            // The fault itself was printed when it happened.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(options))) {
                Ok(result) => result,
                Err(fault) => {
                    if by_hand {
                        tell("The game had to stop", "Something in the game went wrong.", log);
                    }
                    std::panic::resume_unwind(fault);
                }
            }
        }
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            // Only the program was copied and not the file beside it. Who opened it can't do anything with the usage.
            #[cfg(feature = "scripting")]
            if env::args_os().len() == 1 && opened_from_desktop(unseen) {
                tell("The game can't run", &format!("{} (game.hpak is missing)", Pack::DAMAGED), log);
            }
            Err(format!("{error}\n{USAGE}").into())
        }
    };
    match result {
        Ok(()) => {
            if log.is_some() {
                println!("horizon-player: ended");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("horizon-player: {error}");
            if by_hand {
                tell("The game can't run", &error.to_string(), log);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, feature = "scripting"))]
mod tests {
    use super::*;

    #[test]
    fn the_window_says_what_helps_against_a_damaged_game() {
        let why = Pack::from_bytes(b"hello").unwrap_err().to_string();
        let said = for_the_player(&why, Some("Dash.log".as_ref()));
        let paragraphs: Vec<_> = said.split("\n\n").collect();
        assert_eq!(paragraphs, [
            "The game's files are damaged or incomplete (truncated index).",
            "Copy or download the whole game again.",
            "What the game printed is in Dash.log",
        ]);
        // Another fault doesn't get better with a new copy.
        assert_eq!(for_the_player("no graphics card was found", None), "No graphics card was found");
    }
}
